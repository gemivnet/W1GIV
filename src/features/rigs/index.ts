// Rigs, antennas, the memory channel library and the antenna lab.
//
// Inventory is the operator's own data in the database (nothing about his gear lives in code). Rigs with
// control = rigctld are read live from hamlib's rigctld over TCP (usually on a Raspberry Pi in the shack, see pi/),
// polled about once a second only while someone is watching.
//
//   GET    /api/rigs                         inventory (with logging presets and QSO counts)
//   POST   /api/rigs                         add a rig
//   PUT    /api/rigs/:id                     change a rig (any subset of fields)
//   DELETE /api/rigs/:id
//   POST   /api/rigs/:id/activate            make it the active rig (one at a time)
//   GET    /api/rigs/active                  the active rig
//   POST   /api/rigs/import                  seed: a list of rigs, or { antennas, rigs, memories }; upserts by name
//   GET    /api/rigs/:id/state               live state (id may be "active"); keeps polling ~5 s after the last call
//   GET    /api/rigs/:id/stream              the same as server-sent events, polled while connected
//   GET    /api/rigs/stream                  every rig's state, as server-sent events ({ [id]: state })
//   POST   /api/rigs/:id/set                 { freq?: Hz, mode?: "USB", passband?: Hz, power?: W } via rigctld
//   POST   /api/rigs/:id/morse               { text } keys CW through the radio, { stop: true } stops it
//   GET    /api/rigs/antennas, POST, PUT/DELETE /api/rigs/antennas/:id
//   GET    /api/rigs/memories, POST, PUT/DELETE /api/rigs/memories/:id
//   POST   /api/rigs/memories/:id/radios     { rig, channel?, name?, settings? } put the entry on a radio's channel
//                                            (channel a number or the radio's label, "A23"); refused when the radio's
//                                            profile says it cannot hold it
//   PUT    /api/rigs/memories/:id/radios/:rig { channel?, name?, settings? } move it, rename the channel, change settings
//   DELETE /api/rigs/memories/:id/radios/:rig
//   PUT    /api/rigs/memories/:id/verified   { state: "" | "rx" | "txrx", rig? } the operator's own mark
//   POST   /api/rigs/memories/plan           { rig, group } put a whole Category on a radio's free channels
//   POST   /api/rigs/memories/import         CHIRP CSV body (?group= ?rig=)
//   GET    /api/rigs/memories.csv            CHIRP CSV export (?rig= for one radio's channel plan, ?group=)
//   GET    /api/rigs/sweeps?antenna=         NanoVNA sweeps; POST /api/rigs/antennas/:id/sweeps (.s1p body, ?name=)
//   GET    /api/rigs/sweeps/:id.s1p, DELETE /api/rigs/sweeps/:id
import { rustOwns } from '../../owns.js';
import { rollback, inSnapshot } from '../../dbsafe.js';
import { bandMaxPower } from './power.js';
import { check60, is60m, radioWatts, RULE_60, SEGMENT_60, spanOf, where60 } from '../../rules60.js';
import type { Feature, Route, Ctx } from '../types.js';
import { Reply } from '../types.js';
import type { Log } from '../../db.js';
import type { Config } from '../../config.js';
import { unreadableClass } from '../../privileges.js';
import { classAllows, ClassError, operatorClass, outsideClass } from './license.js';
import { RigWatcher, RigctldClient, RigctldError, first, parseAddress, UNSUPPORTED, type Reply as RigReply, type RigState, type RigTarget } from './rigctld.js';
import { isRxOnly, noTransmit, parseChirp, writeChirp, RX_ONLY_NOTE, TONE_MODES, DUPLEXES, POLARITIES, CROSS_MODES, SKIPS, DTCS_CODES, type MemoryInput, MAX_HZ } from './chirp.js';
import { readProfile, parseStoredProfile, UNREADABLE_TX, ProfileError, fitFor, shortName, channelLabel, channelFromLabel, bankIndex, readChannelSettings, levelWatts, wattsLevel, homePoint, fromHome, type RigProfile } from './fit.js';
import { bandFromFreq } from '../../qso.js';
import { parseS1p } from './lab.js';
import { clock } from '../../extras.js';
import { VBANK_SCHEMA, VBankError, VBankMissing, listVBanks, saveVBank, deleteVBank, reorderVBank, vbankChannelFor, settleVBank, seedVBanks, layoutVBanks, vbankLookup } from './vbanks.js';

const SCHEMA = `
CREATE TABLE IF NOT EXISTS rigs_antennas (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  type TEXT NOT NULL DEFAULT '',
  bands TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL DEFAULT 'up' CHECK (status IN ('up', 'stored', 'planned', 'retired')),
  notes TEXT NOT NULL DEFAULT '',
  sort INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rigs_rigs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  maker TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT 'transceiver' CHECK (kind IN ('transceiver', 'receiver', 'accessory')),
  bands TEXT NOT NULL DEFAULT '[]',
  modes TEXT NOT NULL DEFAULT '[]',
  max_power REAL,
  control TEXT NOT NULL DEFAULT 'manual' CHECK (control IN ('rigctld', 'manual', 'none')),
  rigctld TEXT NOT NULL DEFAULT '',
  hamlib_model INTEGER,
  civ TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  channels INTEGER,
  coverage TEXT NOT NULL DEFAULT '',
  profile TEXT NOT NULL DEFAULT '{}',
  hardware TEXT NOT NULL DEFAULT '',
  firmware TEXT NOT NULL DEFAULT '',
  firmware_date TEXT NOT NULL DEFAULT '',
  bootloader TEXT NOT NULL DEFAULT '',
  serial TEXT NOT NULL DEFAULT '',
  cable TEXT NOT NULL DEFAULT '',
  service_notes TEXT NOT NULL DEFAULT '',
  active INTEGER NOT NULL DEFAULT 0,
  sort INTEGER NOT NULL DEFAULT 0,
  preset_antenna INTEGER REFERENCES rigs_antennas(id) ON DELETE SET NULL,
  preset_power REAL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rigs_memories (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  freq_hz INTEGER NOT NULL,
  mode TEXT NOT NULL DEFAULT 'FM',
  offset_hz INTEGER NOT NULL DEFAULT 0,
  tone_mode TEXT NOT NULL DEFAULT '',
  tone REAL,
  grp TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rigs_memory_slots (
  memory_id INTEGER NOT NULL REFERENCES rigs_memories(id) ON DELETE CASCADE,
  rig_id INTEGER NOT NULL REFERENCES rigs_rigs(id) ON DELETE CASCADE,
  channel INTEGER NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  settings TEXT NOT NULL DEFAULT '{}',
  PRIMARY KEY (rig_id, channel),
  UNIQUE (rig_id, memory_id)
);
CREATE TABLE IF NOT EXISTS rigs_sweeps (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  antenna_id INTEGER NOT NULL REFERENCES rigs_antennas(id) ON DELETE CASCADE,
  taken TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  filename TEXT NOT NULL DEFAULT '',
  points TEXT NOT NULL,
  raw TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
-- Retired: the WSPR A/B tests (on-air comparisons are antenna variants on the Performance page). The table stays so
-- an old database keeps its rows; nothing reads or writes it.
CREATE TABLE IF NOT EXISTS rigs_abtests (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  a INTEGER NOT NULL REFERENCES rigs_antennas(id) ON DELETE CASCADE,
  b INTEGER NOT NULL REFERENCES rigs_antennas(id) ON DELETE CASCADE,
  band TEXT NOT NULL,
  method TEXT NOT NULL CHECK (method IN ('sequential', 'alternating')),
  start TEXT NOT NULL,
  days INTEGER NOT NULL,
  callsign TEXT NOT NULL,
  result TEXT,
  result_at TEXT,
  error TEXT,
  created_at TEXT NOT NULL
);
`;

// ---------- types and validation ----------

export const RIG_KINDS = ['transceiver', 'receiver', 'accessory'] as const;
export const CONTROLS = ['rigctld', 'manual', 'none'] as const;
export const ANT_STATUS = ['up', 'stored', 'planned', 'retired'] as const;

export interface RigJson {
  id: number; name: string; maker: string; model: string; kind: string; bands: string[]; modes: string[];
  maxPower: number | null; control: string; rigctld: string; hamlibModel: number | null; civ: string; notes: string;
  channels: number | null; active: boolean; sort: number;
  /** What the radio receives, in MHz ranges ("0.03-199.999, 400-470"); '' = not known (nothing is filtered). */
  coverage: string;
  /** What its memory channels can hold (see fit.ts); empty fields = not known. */
  profile: RigProfile;
  /** For reference: board or revision, firmware name and version, when it was flashed, bootloader, serial number, the
   * programming cable and port, and service notes. Shown on the Rigs page, never used to decide anything. */
  hardware: string; firmware: string; firmwareDate: string; bootloader: string; serial: string; cable: string; serviceNotes: string;
  preset: { antennaId: number | null; antenna: string | null; power: number | null };
  qsos: { count: number; last: string | null };
}

class Bad extends Error {}
/** Refused only because the radio is on the air: worth trying again in a moment. */
class OnAir extends Bad {}
const now = () => new Date().toISOString();
const str = (v: unknown, max = 500) => (v === undefined || v === null ? '' : String(v).trim().slice(0, max));
const num = (v: unknown): number | null => {
  if (v === undefined || v === null || v === '') return null;
  const n = Number(v);
  if (!Number.isFinite(n)) throw new Bad(`not a number: ${String(v)}`);
  return n;
};
const list = (v: unknown): string[] => {
  if (v === undefined || v === null || v === '') return [];
  const a = Array.isArray(v) ? v : String(v).split(/[,;]/);
  return [...new Set(a.map((x) => String(x).trim()).filter(Boolean))].slice(0, 60);
};
const oneOf = <T extends string>(v: unknown, opts: readonly T[], dflt: T, what: string): T => {
  if (v === undefined || v === null || v === '') return dflt;
  const s = String(v).trim().toLowerCase() as T;
  if (!opts.includes(s)) throw new Bad(`${what} must be one of ${opts.join(', ')}`);
  return s;
};
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === 'object' && !Array.isArray(v) ? v as Record<string, unknown> : {});
const parseJsonBody = async (ctx: Ctx): Promise<unknown> => {
  const b = await ctx.body();
  if (typeof b !== 'string') return b;
  try { return JSON.parse(b || 'null'); } catch { throw new Bad('expected a JSON body'); }
};
/** A name is text: a number, a list or an object is refused rather than turned into one. */
const nameText = (v: unknown, max: number) => {
  if (v !== undefined && v !== null && typeof v !== 'string') throw new Bad('name must be text');
  return str(v, max);
};
/** Frequencies arrive in Hz; a number under 100000 is taken as MHz (146.52). */
const hz = (v: unknown, what: string): number => {
  const n = num(v);
  if (n === null || n <= 0) throw new Bad(`${what} is required`);
  const f = Math.round(n < 1e5 ? n * 1e6 : n);
  // 7074 (kHz) would read as 7 GHz and 144174 as 144 kHz: ask instead of tuning somewhere else
  if (f > 1.4e9 && n < 1e5 && n > 1400) throw new Bad(`${what}: ${n} is outside 100 kHz to 10 GHz, or is in kHz: give MHz or Hz`);
  if (n >= 1e5 && n < 1e6 && bandFromFreq(String(n / 1e3))) throw new Bad(`${what}: ${n} is outside 100 kHz to 10 GHz, or is in kHz: give MHz or Hz`);
  if (!(f >= 1 && f <= MAX_HZ)) throw new Bad(`${what}: ${n} is not a radio frequency (up to 300 GHz)`);
  return f;
};

interface RigRow {
  id: number; name: string; maker: string; model: string; kind: string; bands: string; modes: string; max_power: number | null;
  control: string; rigctld: string; hamlib_model: number | null; civ: string; notes: string; channels: number | null; active: number;
  sort: number; preset_antenna: number | null; preset_power: number | null; antenna_name?: string | null; coverage: string; profile: string;
  hardware: string; firmware: string; firmware_date: string; bootloader: string; serial: string; cable: string; service_notes: string;
}

/** Columns added after the first release, with their definitions: an older database gets them on first use. */
const LATER_COLUMNS: [string, string, string][] = [
  ['rigs_rigs', 'coverage', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'profile', "TEXT NOT NULL DEFAULT '{}'"],
  ['rigs_rigs', 'hardware', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'firmware', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'firmware_date', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'bootloader', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'serial', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'cable', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_rigs', 'service_notes', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'ctone', 'REAL'],
  ['rigs_memories', 'dtcs', 'INTEGER'],
  ['rigs_memories', 'rx_dtcs', 'INTEGER'],
  ['rigs_memories', 'dtcs_polarity', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'cross_mode', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'duplex', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'data_mode', 'INTEGER NOT NULL DEFAULT 0'],
  ['rigs_memories', 'filter', 'INTEGER'],
  ['rigs_memories', 'tstep', 'REAL'],
  ['rigs_memories', 'skip', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'dv_code', 'INTEGER'],
  ['rigs_memories', 'urcall', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'rpt1call', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'rpt2call', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'lat', 'REAL'],
  ['rigs_memories', 'lon', 'REAL'],
  ['rigs_memories', 'site', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'verified', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memories', 'verified_rig', 'INTEGER'],
  ['rigs_memories', 'verified_at', 'TEXT'],
  ['rigs_memory_slots', 'name', "TEXT NOT NULL DEFAULT ''"],
  ['rigs_memory_slots', 'settings', "TEXT NOT NULL DEFAULT '{}'"],
];
/** Adds the later columns to an older database (safe to call any number of times), then moves what entries saved
 * before them kept in their notes into the fields: a DCS code ("CHIRP tone mode DTCS 023 NN") and receive only
 * ("RX only (CHIRP Duplex off)"). The notes text is taken out once the field holds it. */
const migrated = new WeakSet<object>();
function ensureRigColumns(log: Log): void {
  if (migrated.has(log.db)) return;
  migrated.add(log.db);
  const added: string[] = [];
  for (const [table, col, def] of LATER_COLUMNS) {
    const cols = (log.db.prepare(`PRAGMA table_info(${table})`).all() as { name: string }[]).map((c) => c.name);
    if (cols.length && !cols.includes(col)) { log.db.exec(`ALTER TABLE ${table} ADD COLUMN ${col} ${def}`); added.push(`${table}.${col}`); }
  }
  if (!added.includes('rigs_memories.duplex')) return;
  const rows = log.db.prepare("SELECT id, notes, CAST(offset_hz AS REAL) AS offset_hz FROM rigs_memories WHERE notes LIKE '%CHIRP tone mode%' OR notes LIKE 'RX only (CHIRP Duplex off)%' OR offset_hz != 0").all() as { id: number; notes: string; offset_hz: number }[];
  const upd = log.db.prepare('UPDATE rigs_memories SET notes = ?, duplex = ?, tone_mode = CASE WHEN ? != \'\' THEN ? ELSE tone_mode END, dtcs = COALESCE(?, dtcs), rx_dtcs = COALESCE(?, rx_dtcs), dtcs_polarity = CASE WHEN ? != \'\' THEN ? ELSE dtcs_polarity END, cross_mode = CASE WHEN ? != \'\' THEN ? ELSE cross_mode END WHERE id = ?');
  for (const r of rows) {
    let notes = r.notes;
    let duplex = r.offset_hz > 0 ? '+' : r.offset_hz < 0 ? '-' : '';
    if (notes.startsWith(RX_ONLY_NOTE)) { duplex = 'off'; notes = notes.slice(RX_ONLY_NOTE.length).replace(/^;\s*/, ''); }
    let tm = '', code: number | null = null, pol = '', cross = '';
    const d = notes.match(/CHIRP tone mode DTCS (\d{3})(?: ([NR]{2}))?(?:;\s*)?/);
    const c = notes.match(/CHIRP tone mode Cross ([^;]+)(?:;\s*)?/);
    if (d && DTCS_CODES.includes(Number(d[1]))) { tm = 'DTCS'; code = Number(d[1]); pol = d[2] ?? 'NN'; notes = notes.replace(d[0], ''); }
    else if (c && (CROSS_MODES as readonly string[]).includes(c[1]!.trim())) { tm = 'Cross'; cross = c[1]!.trim(); notes = notes.replace(c[0], ''); }
    upd.run(notes.replace(/;\s*$/, '').trim(), duplex, tm, tm, code, code, pol, pol, cross, cross, r.id);
  }
}

/**
 * A receive coverage as typed ("0.03-199.999, 400-470", MHz) into Hz ranges. Throws on anything else, so a typo is
 * refused instead of silently filtering everything out.
 */
export function parseCoverage(text: string): [number, number][] {
  const out: [number, number][] = [];
  for (const part of text.split(/[,;]/).map((p) => p.trim()).filter(Boolean)) {
    const m = part.replace(/\s*mhz$/i, '').match(/^(\d+(?:\.\d+)?)\s*(?:-|to|–)\s*(\d+(?:\.\d+)?)$/i);
    const lo = m ? Number(m[1]) : NaN, hi = m ? Number(m[2]) : NaN;
    if (!(lo >= 0 && hi > lo && hi <= 100_000)) throw new Bad(`coverage: "${part}" is not a range in MHz like 0.03-199.999`);
    out.push([Math.round(lo * 1e6), Math.round(hi * 1e6)]);
  }
  return out;
}
/** Whether a radio with this coverage receives `hz`; an empty coverage (not known) receives everything. */
export const covers = (ranges: [number, number][], hz: number): boolean => !ranges.length || ranges.some(([lo, hi]) => hz >= lo && hz <= hi);
export function rigCoverage(log: Log, id: number): [number, number][] {
  ensureRigColumns(log);
  const r = log.db.prepare('SELECT coverage FROM rigs_rigs WHERE id = ?').get(id) as { coverage: string } | undefined;
  try { return parseCoverage(r?.coverage ?? ''); } catch { return []; }
}

/** Why a rigctld address may not be saved, or null when it is fine. The server connects to whatever is saved here, so
 * only shack LAN addresses are allowed: never loopback, the docker networks, link-local or "any" (0.0.0.0). */
export function rigAddressError(a: string): string | null {
  const s = a.trim();
  const v6 = s.match(/^\[([^\]]+)\]:(\d+)$/);
  const v4 = s.match(/^([^:\s[\]]+):(\d+)$/);
  const m = v6 ?? v4;
  if (!m) return 'rigctld address must be host:port, like pi.lan:4532';
  const host = m[1]!.toLowerCase(), port = Number(m[2]);
  if (!(Number.isInteger(port) && port >= 1 && port <= 65535)) return 'the rigctld port must be 1 to 65535';
  const lan = 'use the station computer\'s or shack Pi\'s LAN address (10.x, 192.168.x, or a .lan, .local, .home.arpa or .internal name)';
  if (v6) {
    if (host === '::1' || host === '::' || /^fe[89ab]/.test(host) || host.startsWith('::ffff:')) return `${host} is not a LAN address: ${lan}`;
    if (/^f[cd][0-9a-f]{2}:/.test(host)) return null; // unique local (fc00::/7)
    return `${host} is not a LAN address: ${lan}`;
  }
  const ip = host.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (ip) {
    // the resolver reads a leading zero as octal: 010.0.0.1 is 8.0.0.1, not 10.0.0.1
    if ([ip[1], ip[2], ip[3], ip[4]].some((o) => /^0\d/.test(o!))) return `${host} is not an IP address: write it without leading zeros`;
    const [x, y] = [Number(ip[1]), Number(ip[2])];
    if ([ip[1], ip[2], ip[3], ip[4]].some((o) => Number(o) > 255)) return `${host} is not an IP address`;
    if (x === 127) return `${host} is loopback (this server itself): ${lan}`;
    if (x === 0) return `${host} is not a real address: ${lan}`;
    if (x === 172 && y >= 16 && y <= 31) return `${host} is in 172.16.0.0/12, the docker networks: ${lan}`;
    if (x === 169 && y === 254) return `${host} is link-local: ${lan}`;
    if (x === 10 || (x === 192 && y === 168)) return null;
    return `${host} is not a private LAN address: ${lan}`;
  }
  if (host === 'localhost' || host.endsWith('.localhost')) return `${host} is loopback (this server itself): ${lan}`;
  // .home.arpa (RFC 8375) and .internal (ICANN, 2024) are the standard private names, like .lan and .local
  if (/^[a-z0-9-]+(\.[a-z0-9-]+)*\.(lan|local|home\.arpa|internal)$/.test(host)) return null;
  return `${host} is not a LAN name: ${lan}`;
}

/** The coverage as it is stored: checked, one canonical spelling ("0.03-199.999, 400-470"). */
const normCoverage = (t: string) => parseCoverage(t).map(([lo, hi]) => `${lo / 1e6}-${hi / 1e6}`).join(', ');

const profileOf = (v: unknown, base: RigProfile) => { try { return readProfile(v, base); } catch (e) { if (e instanceof ProfileError) throw new Bad(e.message); throw e; } };
/** The profile to store. One that would not read back the same is refused; a stored one that cannot be read stays as it
 * is unless the request carries a new profile. */
function profileText(sent: unknown, stored: string | undefined): string {
  const had = parseStoredProfile(stored), unreadable = had.tx === UNREADABLE_TX;
  const none = sent === undefined || sent === null;
  if (none && unreadable) return stored!;
  const text = JSON.stringify(none ? had : profileOf(sent, unreadable ? parseStoredProfile(undefined) : had));
  if (!none && JSON.stringify(parseStoredProfile(text)) !== text) throw new Bad('this profile would not read back as sent: shorten its lists (transmit ranges take 300 characters) and make each range at least 1 Hz wide');
  return text;
}

function rigFields(b: Record<string, unknown>, base?: RigRow, opts: { checkAddress?: boolean } = {}) {
  const has = (k: string) => k in b;
  const preset = obj(b.preset);
  const name = has('name') ? nameText(b.name, 120) : base?.name ?? '';
  if (!name) throw new Bad('name is required');
  const control = has('control') ? oneOf(b.control, CONTROLS, 'manual', 'control') : (base?.control ?? 'manual');
  const rigctld = has('rigctld') ? str(b.rigctld, 200) : base?.rigctld ?? '';
  if (rigctld && !parseAddress(rigctld)) throw new Bad('rigctld must be host or host:port');
  if (opts.checkAddress && has('rigctld') && rigctld) { const err = rigAddressError(rigctld); if (err) throw new Bad(err); }
  const hm = has('hamlibModel') ? num(b.hamlibModel) : base?.hamlib_model ?? null;
  return {
    name,
    maker: has('maker') ? str(b.maker, 80) : base?.maker ?? '',
    model: has('model') ? str(b.model, 80) : base?.model ?? '',
    kind: has('kind') ? oneOf(b.kind, RIG_KINDS, 'transceiver', 'kind') : base?.kind ?? 'transceiver',
    bands: JSON.stringify(has('bands') ? list(b.bands) : JSON.parse(base?.bands ?? '[]')),
    modes: JSON.stringify(has('modes') ? list(b.modes).map((m) => m.toUpperCase()) : JSON.parse(base?.modes ?? '[]')),
    max_power: has('maxPower') ? num(b.maxPower) : base?.max_power ?? null,
    control, rigctld,
    hamlib_model: hm === null ? null : Math.trunc(hm),
    civ: has('civ') ? str(b.civ, 200) : base?.civ ?? '',
    notes: has('notes') ? str(b.notes, 4000) : base?.notes ?? '',
    channels: has('channels') ? num(b.channels) : base?.channels ?? null,
    coverage: has('coverage') ? normCoverage(str(b.coverage, 200)) : base?.coverage ?? '',
    hardware: has('hardware') ? str(b.hardware, 120) : base?.hardware ?? '',
    firmware: has('firmware') ? str(b.firmware, 200) : base?.firmware ?? '',
    firmware_date: has('firmwareDate') ? str(b.firmwareDate, 40) : base?.firmware_date ?? '',
    bootloader: has('bootloader') ? str(b.bootloader, 120) : base?.bootloader ?? '',
    serial: has('serial') ? str(b.serial, 80) : base?.serial ?? '',
    cable: has('cable') ? str(b.cable, 300) : base?.cable ?? '',
    service_notes: has('serviceNotes') ? str(b.serviceNotes, 4000) : base?.service_notes ?? '',
    profile: profileText(has('profile') ? b.profile : undefined, base?.profile),
    sort: has('sort') ? Math.trunc(num(b.sort) ?? 0) : base?.sort ?? 0,
    preset_antenna: 'antennaId' in preset ? num(preset.antennaId) : base?.preset_antenna ?? null,
    preset_power: 'power' in preset ? num(preset.power) : base?.preset_power ?? null,
  };
}

// ---------- store ----------

function rigRows(log: Log, where = '', ...args: (string | number)[]): RigRow[] {
  ensureRigColumns(log);
  return log.db.prepare(`SELECT r.*, a.name AS antenna_name FROM rigs_rigs r LEFT JOIN rigs_antennas a ON a.id = r.preset_antenna
    ${where} ORDER BY r.sort, r.id`).all(...args) as unknown as RigRow[];
}

/** QSOs per MY_RIG value in the log (the field or the station default), upper-cased. */
function rigCounts(log: Log): Map<string, { count: number; last: string | null }> {
  const rows = log.db.prepare(`SELECT UPPER(COALESCE(json_extract(fields, '$.MY_RIG'), json_extract(defaults, '$.MY_RIG'))) AS rig,
    COUNT(*) AS n, MAX(ts) AS last FROM qsos GROUP BY 1`).all() as { rig: string | null; n: number; last: string | null }[];
  return new Map(rows.filter((r) => r.rig).map((r) => [r.rig!, { count: r.n, last: r.last }]));
}

function rigJson(r: RigRow, counts?: Map<string, { count: number; last: string | null }>): RigJson {
  const keys = [r.name, r.model, `${r.maker} ${r.model}`].map((s) => s.trim().toUpperCase()).filter(Boolean);
  let count = 0, last: string | null = null;
  for (const k of new Set(keys)) {
    const c = counts?.get(k);
    if (c) { count += c.count; if (!last || (c.last && c.last > last)) last = c.last; }
  }
  return {
    id: r.id, name: r.name, maker: r.maker, model: r.model, kind: r.kind, bands: JSON.parse(r.bands), modes: JSON.parse(r.modes),
    maxPower: r.max_power, control: r.control, rigctld: r.rigctld, hamlibModel: r.hamlib_model, civ: r.civ, notes: r.notes,
    channels: r.channels, active: r.active === 1, sort: r.sort, coverage: r.coverage ?? '', profile: parseStoredProfile(r.profile),
    hardware: r.hardware ?? '', firmware: r.firmware ?? '', firmwareDate: r.firmware_date ?? '', bootloader: r.bootloader ?? '', serial: r.serial ?? '', cable: r.cable ?? '', serviceNotes: r.service_notes ?? '',
    preset: { antennaId: r.preset_antenna, antenna: r.antenna_name ?? null, power: r.preset_power },
    qsos: { count, last },
  };
}

export function listRigs(log: Log): RigJson[] {
  const counts = rigCounts(log);
  return rigRows(log).map((r) => rigJson(r, counts));
}
export function getRig(log: Log, id: number): RigJson | undefined {
  const r = rigRows(log, 'WHERE r.id = ?', id)[0];
  return r && rigJson(r, rigCounts(log));
}
export const activeRigId = (log: Log) => (log.db.prepare('SELECT id FROM rigs_rigs WHERE active = 1 ORDER BY id LIMIT 1').get() as { id: number } | undefined)?.id;

function checkAntenna(log: Log, id: number | null) {
  if (id !== null && !log.db.prepare('SELECT 1 FROM rigs_antennas WHERE id = ?').get(id)) throw new Bad(`no antenna ${id}`);
}

/** Save a rig. `checkAddress` (set by the API routes) refuses rigctld addresses outside the shack LAN. */
export function saveRig(log: Log, b: Record<string, unknown>, id?: number, opts: { checkAddress?: boolean } = {}): RigJson {
  ensureRigColumns(log);
  const base = id === undefined ? undefined : rigRows(log, 'WHERE r.id = ?', id)[0];
  if (id !== undefined && !base) throw new NotFound();
  const f = rigFields(b, base, opts);
  checkAntenna(log, f.preset_antenna);
  const t = now();
  let rid = id;
  if (base) {
    log.db.prepare(`UPDATE rigs_rigs SET name=?, maker=?, model=?, kind=?, bands=?, modes=?, max_power=?, control=?, rigctld=?, hamlib_model=?,
      civ=?, notes=?, channels=?, coverage=?, profile=?, hardware=?, firmware=?, firmware_date=?, bootloader=?, serial=?, cable=?, service_notes=?,
      sort=?, preset_antenna=?, preset_power=?, updated_at=? WHERE id=?`)
      .run(f.name, f.maker, f.model, f.kind, f.bands, f.modes, f.max_power, f.control, f.rigctld, f.hamlib_model, f.civ, f.notes,
        f.channels, f.coverage, f.profile, f.hardware, f.firmware, f.firmware_date, f.bootloader, f.serial, f.cable, f.service_notes, f.sort, f.preset_antenna, f.preset_power, t, id!);
  } else {
    const sort = 'sort' in b ? f.sort : ((log.db.prepare('SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_rigs').get() as { s: number }).s);
    rid = Number(log.db.prepare(`INSERT INTO rigs_rigs (name, maker, model, kind, bands, modes, max_power, control, rigctld, hamlib_model, civ, notes,
      channels, coverage, profile, hardware, firmware, firmware_date, bootloader, serial, cable, service_notes, sort, preset_antenna, preset_power, created_at, updated_at)
      VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`)
      .run(f.name, f.maker, f.model, f.kind, f.bands, f.modes, f.max_power, f.control, f.rigctld, f.hamlib_model, f.civ, f.notes,
        f.channels, f.coverage, f.profile, f.hardware, f.firmware, f.firmware_date, f.bootloader, f.serial, f.cable, f.service_notes, sort, f.preset_antenna, f.preset_power, t, t).lastInsertRowid);
  }
  if (b.active === true) activate(log, rid!);
  return getRig(log, rid!)!;
}

export function activate(log: Log, id: number): void {
  if (!log.db.prepare('SELECT 1 FROM rigs_rigs WHERE id = ?').get(id)) throw new NotFound();
  log.db.exec('SAVEPOINT rigs_activate');
  try {
    log.db.prepare('UPDATE rigs_rigs SET active = 0 WHERE active = 1').run();
    log.db.prepare('UPDATE rigs_rigs SET active = 1 WHERE id = ?').run(id);
    log.db.exec('RELEASE rigs_activate');
  } catch (e) { try { log.db.exec('ROLLBACK TO rigs_activate; RELEASE rigs_activate'); } catch { /* already undone */ } throw e; }
}

class NotFound extends Error { constructor() { super('not found'); } }

interface AntRow { id: number; name: string; type: string; bands: string; status: string; notes: string; sort: number; sweeps?: number }
const antJson = (a: AntRow) => ({ id: a.id, name: a.name, type: a.type, bands: JSON.parse(a.bands) as string[], status: a.status, notes: a.notes, sort: a.sort, sweeps: a.sweeps ?? 0 });
export function listAntennas(log: Log) {
  return (log.db.prepare(`SELECT a.*, (SELECT COUNT(*) FROM rigs_sweeps s WHERE s.antenna_id = a.id) AS sweeps FROM rigs_antennas a ORDER BY a.sort, a.id`)
    .all() as unknown as AntRow[]).map(antJson);
}
const sortOf = (v: unknown) => {
  const n = Math.trunc(num(v) ?? 0);
  if (Math.abs(n) > 1e9) throw new Bad('sort must be from -1000000000 to 1000000000');
  return n;
};
export function saveAntenna(log: Log, b: Record<string, unknown>, id?: number) {
  const base = id === undefined ? undefined : log.db.prepare('SELECT * FROM rigs_antennas WHERE id = ?').get(id) as unknown as AntRow | undefined;
  if (id !== undefined && !base) throw new NotFound();
  const has = (k: string) => k in b;
  const name = has('name') ? nameText(b.name, 120) : base?.name ?? '';
  if (!name) throw new Bad('name is required');
  const type = has('type') ? str(b.type, 120) : base?.type ?? '';
  const bands = JSON.stringify(has('bands') ? list(b.bands) : JSON.parse(base?.bands ?? '[]'));
  const status = has('status') ? oneOf(b.status, ANT_STATUS, 'up', 'status') : base?.status ?? 'up';
  const notes = has('notes') ? str(b.notes, 4000) : base?.notes ?? '';
  const t = now();
  if (base) {
    const sort = has('sort') ? sortOf(b.sort) : base.sort;
    log.db.prepare('UPDATE rigs_antennas SET name=?, type=?, bands=?, status=?, notes=?, sort=?, updated_at=? WHERE id=?').run(name, type, bands, status, notes, sort, t, id!);
  } else {
    const sort = has('sort') ? sortOf(b.sort) : (log.db.prepare('SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_antennas').get() as { s: number }).s;
    id = Number(log.db.prepare('INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
      .run(name, type, bands, status, notes, sort, t, t).lastInsertRowid);
  }
  return listAntennas(log).find((a) => a.id === id)!;
}

interface MemRow {
  id: number; name: string; freq_hz: number; mode: string; offset_hz: number; tone_mode: string; tone: number | null; grp: string; notes: string;
  ctone: number | null; dtcs: number | null; rx_dtcs: number | null; dtcs_polarity: string; cross_mode: string; duplex: string; data_mode: number;
  filter: number | null; tstep: number | null; skip: string; dv_code: number | null; urcall: string; rpt1call: string; rpt2call: string;
  lat: number | null; lon: number | null; site: string; verified: string; verified_rig: number | null; verified_at: string | null;
}
/** Where an entry sits in one radio: its channel, how the radio shows that channel (A23 with banks), the channel name
 * the radio shows, the channel settings, and what the radio's profile says about it. */
export interface ChannelJson {
  rig: number; channel: number; label: string;
  /** The channel name as stored ('' = made from the entry's name when needed). */
  name: string;
  /** What the radio shows: `name`, or the entry's name cut to the radio's name length. */
  shown: string;
  settings: Record<string, string>;
  /** The virtual bank (vbanks.ts) the channel is in, by name; null = none. */
  vbank: string | null;
  /** The radio may receive here but not transmit (outside its transmit ranges, a receiver, or it cannot carry the
   * tone, split or offset transmitting needs). */
  rxOnly: boolean;
  /** The radio's channel holds no tone or DCS for it (its profile has none, or not this tone). */
  noTone: boolean;
  /** Why it no longer fits the radio's profile (changed since it was put there), or null. */
  misfit: string | null;
  warnings: string[];
}
export const VERIFIED = ['', 'rx', 'txrx'] as const;
export interface MemoryJson extends MemoryInput {
  id: number;
  /** The Category (the API's older name is group, kept). */
  category: string;
  lat: number | null; lon: number | null; site: string;
  /** From home (the W1GIV_HOME_LATLON setting, else the home station's grid centre), when the entry has a position. */
  distanceMi: number | null; bearing: number | null;
  /** The operator's own mark: rx = heard it, txrx = worked through it (only where he may transmit). */
  verified: { state: 'rx' | 'txrx'; rig: number | null; at: string } | null;
  /** The scanner's last stop on this frequency with a signal: a suggestion, never a mark. */
  heard: { at: string; rig: number; seconds: number; peakDb: number | null } | null;
  radios: ChannelJson[];
}

const MEM_COLS = ['name', 'freq_hz', 'mode', 'offset_hz', 'tone_mode', 'tone', 'grp', 'notes', 'ctone', 'dtcs', 'rx_dtcs', 'dtcs_polarity', 'cross_mode',
  'duplex', 'data_mode', 'filter', 'tstep', 'skip', 'dv_code', 'urcall', 'rpt1call', 'rpt2call', 'lat', 'lon', 'site'] as const;
type Located = MemoryInput & { lat: number | null; lon: number | null; site: string };
const memValues = (m: Located) => [m.name, m.freq, m.mode, m.offset, m.toneMode, m.tone, m.group, m.notes, m.ctone ?? null, m.dtcs ?? null, m.rxDtcs ?? null,
  m.dtcsPolarity ?? '', m.crossMode ?? '', m.duplex ?? '', m.dataMode ? 1 : 0, m.filter ?? null, m.tstep ?? null, m.skip ?? '', m.dvCode ?? null,
  m.urcall ?? '', m.rpt1call ?? '', m.rpt2call ?? '', m.lat, m.lon, m.site];

interface SlotRow { memory_id: number; rig_id: number; channel: number; name: string; settings: string }
interface FitRigRow { id: number; kind: string; modes: string; coverage: string; profile: string; channels: number | null }
const fitRig = (r: FitRigRow) => {
  let cov: [number, number][] = [];
  try { cov = parseCoverage(r.coverage ?? ''); } catch { /* a stored typo filters nothing */ }
  return { modes: JSON.parse(r.modes) as string[], coverage: cov, profile: parseStoredProfile(r.profile), kind: r.kind };
};
const settingsOf = (j: string): Record<string, string> => { try { const o = JSON.parse(j); return o && typeof o === 'object' && !Array.isArray(o) ? o : {}; } catch { return {}; } };

function memJson(m: MemRow): Omit<MemoryJson, 'radios' | 'distanceMi' | 'bearing' | 'heard'> {
  return {
    id: m.id, name: m.name, freq: m.freq_hz, mode: m.mode, offset: m.offset_hz, toneMode: m.tone_mode, tone: m.tone, group: m.grp, category: m.grp, notes: m.notes,
    ctone: m.ctone, dtcs: m.dtcs, rxDtcs: m.rx_dtcs, dtcsPolarity: m.dtcs_polarity, crossMode: m.cross_mode, duplex: m.duplex, dataMode: m.data_mode === 1,
    filter: m.filter, tstep: m.tstep, skip: m.skip, dvCode: m.dv_code, urcall: m.urcall, rpt1call: m.rpt1call, rpt2call: m.rpt2call,
    lat: m.lat, lon: m.lon, site: m.site,
    verified: m.verified === 'rx' || m.verified === 'txrx' ? { state: m.verified, rig: m.verified_rig, at: m.verified_at ?? '' } : null,
  };
}

/** Every column of the matching library rows. An older version let in numbers past what JavaScript reads as an integer
 * (over 2^53), and one such row failed every read; they are read as near as a number gets, to be seen and deleted. */
function memRows(log: Log, tail: string, ...args: number[]): MemRow[] {
  const st = log.db.prepare(`SELECT * FROM rigs_memories ${tail}`);
  st.setReadBigInts(true);
  return st.all(...args).map((r) => Object.fromEntries(Object.entries(r).map(([k, v]) => [k, typeof v === 'bigint' ? Number(v) : v])) as unknown as MemRow);
}

export function listMemories(log: Log): MemoryJson[] {
  ensureRigColumns(log);
  return inSnapshot(log.db, () => memoryList(log));
}
function memoryList(log: Log): MemoryJson[] {
  const rigsBy = new Map((log.db.prepare('SELECT id, kind, modes, coverage, profile, channels FROM rigs_rigs').all() as unknown as FitRigRow[]).map((r) => [r.id, fitRig(r)]));
  const slots = log.db.prepare('SELECT memory_id, rig_id, channel, name, settings FROM rigs_memory_slots ORDER BY rig_id, channel').all() as unknown as SlotRow[];
  const by = new Map<number, SlotRow[]>();
  for (const s of slots) by.set(s.memory_id, [...(by.get(s.memory_id) ?? []), s]);
  const heard = lastHeard(log);
  const home = homePoint(log);
  const vbankAt = vbankLookup(log);
  return memRows(log, 'ORDER BY grp, freq_hz, id').map((m) => {
    const j = memJson(m);
    const at = m.lat !== null && m.lon !== null ? { lat: m.lat, lon: m.lon } : null;
    const d = fromHome(home, at);
    const radios = (by.get(m.id) ?? []).map((s) => {
      const rig = rigsBy.get(s.rig_id);
      const f = rig ? fitFor(rig, j) : { refuse: null, rxOnly: false, noTone: false, warnings: [] };
      const len = rig?.profile.nameLen ?? null;
      const shown = s.name || (len ? shortName(m.name, len) : m.name);
      return { rig: s.rig_id, channel: s.channel, label: rig ? channelLabel(rig.profile, s.channel) : String(s.channel), name: s.name, shown, settings: settingsOf(s.settings), vbank: vbankAt(s.rig_id, s.channel), rxOnly: f.rxOnly, noTone: f.noTone, misfit: f.refuse, warnings: f.warnings };
    });
    return { ...j, distanceMi: d?.miles ?? null, bearing: d?.bearing ?? null, heard: heard.get(m.freq_hz) ?? null, radios };
  });
}

/** The scanner's latest stop per frequency (its hit log), when the scanner's table exists. */
function lastHeard(log: Log): Map<number, { at: string; rig: number; seconds: number; peakDb: number | null }> {
  const out = new Map<number, { at: string; rig: number; seconds: number; peakDb: number | null }>();
  if (!log.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'scanner_hits'").get()) return out;
  const rows = log.db.prepare('SELECT freq_hz, at, rig, seconds, peak_db FROM scanner_hits h WHERE at = (SELECT MAX(at) FROM scanner_hits WHERE freq_hz = h.freq_hz)').all() as { freq_hz: number; at: string; rig: number; seconds: number; peak_db: number | null }[];
  for (const r of rows) out.set(r.freq_hz, { at: r.at, rig: r.rig, seconds: r.seconds, peakDb: r.peak_db });
  return out;
}

const pick = <T extends string>(v: unknown, opts: readonly T[], what: string, exact = false): T => {
  const t = v === undefined || v === null ? '' : String(v).trim();
  const hit = opts.find((o) => (exact ? o === t : o.toLowerCase() === t.toLowerCase()));
  if (hit === undefined) throw new Bad(`${what} must be one of ${opts.map((o) => o || '(none)').join(', ')}`);
  return hit;
};
const ctcssHz = (v: unknown, what: string): number | null => {
  const n = num(v);
  if (n === null || n === 0) return null;
  if (!(n >= 60 && n <= 260)) throw new Bad(`${what} ${n} is not a CTCSS tone (67.0 to 254.1 Hz)`);
  return Math.round(n * 10) / 10;
};
const dcsCode = (v: unknown, what: string): number | null => {
  if (v === undefined || v === null || v === '') return null;
  const t = String(v).trim().replace(/^D/i, '').replace(/[NI]$/i, '');
  if (!/^\d{1,3}$/.test(t) || !DTCS_CODES.includes(Number(t))) throw new Bad(`${what} ${String(v)} is not a standard DCS code (023 to 754)`);
  return Number(t);
};
const call8 = (v: unknown) => str(v, 8).toUpperCase();
const latLon = (b: Record<string, unknown>, base?: MemRow) => {
  const has = (k: string) => k in b;
  const lat = has('lat') ? num(b.lat) : base?.lat ?? null;
  const lon = has('lon') ? num(b.lon) : base?.lon ?? null;
  if ((lat === null) !== (lon === null)) throw new Bad('lat and lon go together: give both or neither');
  if (lat !== null && !(Math.abs(lat) <= 90 && Math.abs(lon!) <= 180)) throw new Bad('lat must be -90 to 90 and lon -180 to 180');
  return { lat, lon, site: has('site') ? str(b.site, 120) : base?.site ?? '' };
};

function memFields(b: Record<string, unknown>, base?: MemRow): Located {
  const has = (k: string) => k in b;
  const name = has('name') ? nameText(b.name, 120) : base?.name ?? '';
  if (!name) throw new Bad('name is required');
  const tone = has('tone') ? ctcssHz(b.tone, 'tone') : base?.tone ?? null;
  let toneMode: string = has('toneMode') ? pick(b.toneMode, TONE_MODES, 'toneMode') : base?.tone_mode ?? '';
  if (tone && !toneMode) toneMode = 'Tone';
  const offset = has('offset') ? offsetHz(num(b.offset) ?? 0) : base?.offset_hz ?? 0;
  const freq = has('freq') ? hz(b.freq, 'freq') : base?.freq_hz ?? hz(undefined, 'freq');
  // a split may be given as its transmit frequency
  let off = offset;
  if (has('txFreq') && num(b.txFreq) !== null) off = hz(b.txFreq, 'txFreq') - freq;
  let duplex: string = has('duplex') ? pick(b.duplex, DUPLEXES, 'duplex', true) : has('offset') || has('txFreq') ? '' : base?.duplex ?? '';
  if (duplex === '' || duplex === '+' || duplex === '-') duplex = off > 0 ? '+' : off < 0 ? '-' : '';
  if ((duplex === '+' && off < 0) || (duplex === '-' && off > 0)) off = -off;
  // also what a row already holds: saving it again needs a frequency that can be read back
  if (!(freq >= 1 && freq <= MAX_HZ)) throw new Bad(`freq: ${freq} is not a radio frequency (up to 300 GHz)`);
  if (!(Math.abs(off) <= MAX_HZ)) throw new Bad(`offset: ${off} is not a radio frequency offset (up to 300 GHz)`);
  if (duplex === 'split' && !off) throw new Bad('a split needs its transmit frequency (txFreq) or an offset');
  const filter = has('filter') ? num(b.filter) : base?.filter ?? null;
  if (filter !== null && ![1, 2, 3].includes(filter)) throw new Bad('filter must be 1, 2 or 3');
  const tstep = has('tstep') ? num(b.tstep) : base?.tstep ?? null;
  if (tstep !== null && !(tstep > 0 && tstep <= 1000)) throw new Bad('tstep is in kHz, more than 0 and at most 1000');
  const dvCode = has('dvCode') ? num(b.dvCode) : base?.dv_code ?? null;
  if (dvCode !== null && !(Number.isInteger(dvCode) && dvCode >= 0 && dvCode <= 99)) throw new Bad('dvCode must be 0 to 99');
  const dtcs = has('dtcs') ? dcsCode(b.dtcs, 'dtcs') : base?.dtcs ?? null;
  const crossMode = has('crossMode') ? (b.crossMode ? pick(b.crossMode, CROSS_MODES, 'crossMode', true) : '') : base?.cross_mode ?? '';
  if (toneMode === 'DTCS' && dtcs === null) throw new Bad('toneMode DTCS needs a dtcs code');
  if (toneMode === 'Cross' && !crossMode) throw new Bad(`toneMode Cross needs a crossMode (${CROSS_MODES.join(', ')})`);
  const group = has('category') ? str(b.category, 60) : has('group') ? str(b.group, 60) : base?.grp ?? '';
  const m: Located = {
    name, freq,
    mode: (has('mode') ? str(b.mode, 12) : base?.mode ?? 'FM').toUpperCase() || 'FM',
    offset: duplex === 'off' && !off ? 0 : off,
    toneMode, tone: toneMode === 'DTCS' && !tone ? null : tone,
    group, notes: has('notes') ? str(b.notes, 2000) : base?.notes ?? '',
    ctone: has('ctone') ? ctcssHz(b.ctone, 'ctone') : base?.ctone ?? null,
    dtcs, rxDtcs: has('rxDtcs') ? dcsCode(b.rxDtcs, 'rxDtcs') : base?.rx_dtcs ?? null,
    dtcsPolarity: has('dtcsPolarity') ? (b.dtcsPolarity ? pick(String(b.dtcsPolarity).toUpperCase(), POLARITIES, 'dtcsPolarity') : '') : base?.dtcs_polarity ?? '',
    crossMode, duplex,
    dataMode: has('dataMode') ? b.dataMode === true || b.dataMode === 1 || b.dataMode === 'true' : base?.data_mode === 1,
    filter, tstep,
    skip: has('skip') ? pick(String(b.skip ?? '').toUpperCase(), SKIPS, 'skip') : base?.skip ?? '',
    dvCode,
    urcall: has('urcall') ? call8(b.urcall) : base?.urcall ?? '',
    rpt1call: has('rpt1call') ? call8(b.rpt1call) : base?.rpt1call ?? '',
    rpt2call: has('rpt2call') ? call8(b.rpt2call) : base?.rpt2call ?? '',
    ...latLon(b, base),
  };
  const why = memoryProblem(m);
  if (why) throw new Bad(why);
  return m;
}

/** A repeater offset as typed: under 100 is MHz (+0.6, 5), under 100000 kHz (600), else Hz (600000). */
export function offsetHz(v: number): number {
  const a = Math.abs(v);
  return Math.round(a < 100 ? v * 1e6 : a < 100_000 ? v * 1e3 : v);
}

/**
 * Why a memory channel would put the radio somewhere it must not transmit, or null. Receive-only channels (outside
 * the amateur bands, or duplex off) are fine; in a band the transmit frequency (with the offset) must stay in
 * it, and on 60 m the channel must be one the 60 m rules allow (USB dial 1.5 kHz below a channel centre, and so on).
 */
export function memoryProblem(m: { freq: number; mode?: string; offset?: number; notes?: string; duplex?: string }): string | null {
  const band = bandFromFreq(String(m.freq / 1e6));
  if (!band || isRxOnly(m.notes, m.duplex)) return null;
  const tx = m.freq + (m.offset ?? 0);
  // a cross-band split (2 m in, 70 cm out) is fine; a transmit frequency outside every band is not
  if (m.offset && !bandFromFreq(String(tx / 1e6))) return `the transmit frequency ${(tx / 1e6).toFixed(4)} MHz (with the ${(m.offset / 1e6).toFixed(3)} MHz offset) is outside the amateur bands`;
  if (is60m(m.freq) || is60m(tx)) {
    const mode = (m.mode ?? 'FM').toUpperCase();
    const sp = spanOf(tx, mode);
    const why = sp ? check60(sp[0], sp[1], mode, null) : `${mode} is not allowed on 60 m (${RULE_60}).`;
    if (why) return why;
  }
  return null;
}
export function saveMemory(log: Log, b: Record<string, unknown>, id?: number): MemoryJson {
  ensureRigColumns(log);
  const base = id === undefined ? undefined : memRows(log, 'WHERE id = ?', id)[0];
  if (id !== undefined && !base) throw new NotFound();
  const m = memFields(b, base);
  if (base) {
    log.db.prepare(`UPDATE rigs_memories SET ${MEM_COLS.map((c) => `${c}=?`).join(', ')}, updated_at=? WHERE id=?`).run(...memValues(m), now(), id!);
    // a change that no longer fits a radio (a tone it has no room for) is shown on that channel as misfit, not undone
  } else {
    id = insertMemory(log, m);
  }
  return listMemories(log).find((x) => x.id === id)!;
}
function insertMemory(log: Log, m: MemoryInput & Partial<Located>): number {
  ensureRigColumns(log);
  const t = now();
  const row: Located = { ...m, lat: m.lat ?? null, lon: m.lon ?? null, site: m.site ?? '' };
  if (!row.duplex) row.duplex = isRxOnly(row.notes) ? 'off' : row.offset > 0 ? '+' : row.offset < 0 ? '-' : '';
  return Number(log.db.prepare(`INSERT INTO rigs_memories (${MEM_COLS.join(', ')}, created_at, updated_at) VALUES (${MEM_COLS.map(() => '?').join(',')},?,?)`)
    .run(...memValues(row), t, t).lastInsertRowid);
}

/** Mark an entry heard (rx) or worked (txrx) on a radio, or clear the mark (''). Worked only where the operator may
 * transmit: an entry outside the amateur bands, or receive only, can only be heard. */
export function setVerified(log: Log, id: number, b: Record<string, unknown>) {
  ensureRigColumns(log);
  const m = memRows(log, 'WHERE id = ?', id)[0];
  if (!m) throw new NotFound();
  const state = pick(b.state, VERIFIED, 'state');
  const rig = num(b.rig);
  if (rig !== null) {
    const r = log.db.prepare('SELECT kind FROM rigs_rigs WHERE id = ?').get(rig) as { kind: string } | undefined;
    if (!r) throw new Bad(`no rig ${rig}`);
    if (state === 'txrx' && r.kind === 'receiver') throw new Bad('a receiver cannot have worked it: mark it heard');
  }
  if (state === 'txrx' && noTransmit({ freq: m.freq_hz, offset: m.offset_hz, notes: m.notes, duplex: m.duplex })) {
    throw new Bad(`${m.name} is not a frequency you may transmit on: mark it heard`);
  }
  log.db.prepare('UPDATE rigs_memories SET verified = ?, verified_rig = ?, verified_at = ?, updated_at = ? WHERE id = ?')
    .run(state, state ? rig : null, state ? now() : null, now(), id);
  return listMemories(log).find((x) => x.id === id)!;
}

interface RigFitInfo { fit: ReturnType<typeof fitRig>; channels: number | null }
function rigFitInfo(log: Log, rigId: number): RigFitInfo {
  const r = log.db.prepare('SELECT id, kind, modes, coverage, profile, channels FROM rigs_rigs WHERE id = ?').get(rigId) as unknown as FitRigRow | undefined;
  if (!r) throw new Bad(`no rig ${rigId}`);
  return { fit: fitRig(r), channels: r.channels };
}
const settingsFor = (v: unknown, p: RigProfile) => { try { return readChannelSettings(v, p); } catch (e) { if (e instanceof ProfileError) throw new Bad(e.message); throw e; } };

/**
 * Put an entry on a radio's channel (the next free one when none is given). Refused, with the reason, when the radio's
 * profile says it cannot hold it (a frequency it does not receive, a mode or tone its memories lack). A name longer
 * than the radio's channel names gets a short channel name made for it, unique on that radio, which can be edited.
 */
export function assignSlot(log: Log, memoryId: number, rigId: number, channel?: number | null, opts: { name?: string; settings?: unknown } = {}): ChannelJson {
  ensureRigColumns(log);
  const mem = memRows(log, 'WHERE id = ?', memoryId)[0];
  if (!mem) throw new NotFound();
  const { fit, channels } = rigFitInfo(log, rigId);
  const f = fitFor(fit, memJson(mem));
  if (f.refuse) throw new Bad(`${mem.name} does not fit this radio: ${f.refuse}`);
  const have = log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').get(rigId, memoryId) as { channel: number } | undefined;
  const taken = new Set((log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id != ?').all(rigId, memoryId) as { channel: number }[]).map((r) => r.channel));
  let ch = channel ?? have?.channel ?? 1;
  if (channel === undefined || channel === null) { if (!have) while (taken.has(ch)) ch++; }
  else if (!Number.isSafeInteger(ch) || ch < 1) throw new Bad(`channel ${ch} is not a channel number: channels start at 1`);
  else if (taken.has(ch)) throw new Bad(`channel ${channelLabel(fit.profile, ch)} is already used on that radio`);
  if (!(ch >= 1) || (channels && ch > channels)) throw new Bad(`channel ${ch} is outside the radio's ${channels} channels`);
  const p = fit.profile;
  const others = new Set((log.db.prepare("SELECT UPPER(name) n FROM rigs_memory_slots WHERE rig_id = ? AND memory_id != ? AND name != ''").all(rigId, memoryId) as { n: string }[]).map((r) => r.n));
  let name = opts.name !== undefined ? str(opts.name, 64) : '';
  if (name && p.nameLen !== null && name.length > p.nameLen) throw new Bad(`the channel name "${name}" is longer than the ${p.nameLen} characters the radio shows`);
  if (!name && opts.name === undefined) {
    const prev = have ? (log.db.prepare('SELECT name FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').get(rigId, memoryId) as { name: string }).name : '';
    name = prev || (p.nameLen && mem.name.length > p.nameLen ? shortName(mem.name, p.nameLen, others) : '');
  }
  const prevSettings = have ? settingsOf((log.db.prepare('SELECT settings FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').get(rigId, memoryId) as { settings: string }).settings) : {};
  const settings = opts.settings === undefined ? prevSettings : settingsFor(opts.settings, p);
  log.db.prepare('DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').run(rigId, memoryId);
  log.db.prepare('INSERT INTO rigs_memory_slots (memory_id, rig_id, channel, name, settings) VALUES (?, ?, ?, ?, ?)').run(memoryId, rigId, ch, name, JSON.stringify(settings));
  return listMemories(log).find((x) => x.id === memoryId)!.radios.find((r) => r.rig === rigId)!;
}

/**
 * Put every entry of a Category in a radio's channels, on the next free channels, in library order (by frequency).
 * Skipped, with the reason: what the radio does not receive (its coverage), modes or tones its memories lack (its
 * profile, or its modes when no profile), and whatever no longer fits in its channels. Entries already there stay.
 */
export function planGroup(log: Log, rigId: number, group: string) {
  const rig = getRig(log, rigId);
  if (!rig) throw new NotFound();
  const { fit } = rigFitInfo(log, rigId);
  const out = { added: 0, already: 0, outside: [] as string[], mode: [] as string[], full: [] as string[] };
  const entries = listMemories(log).filter((m) => m.group === group);
  if (!entries.length) throw new Bad(`no entries in the category ${group || 'Uncategorized'}`);
  log.db.exec('BEGIN');
  try {
    for (const m of entries) {
      if (m.radios.some((s) => s.rig === rigId)) { out.already++; continue; }
      const f = fitFor(fit, m);
      if (f.refuse) { (/receive/.test(f.refuse) ? out.outside : out.mode).push(m.name); continue; }
      const taken = (log.db.prepare('SELECT COUNT(*) n FROM rigs_memory_slots WHERE rig_id = ?').get(rigId) as { n: number }).n;
      if (rig.channels && taken >= rig.channels) { out.full.push(m.name); continue; }
      assignSlot(log, m.id, rigId);
      out.added++;
    }
    log.db.exec('COMMIT');
  } catch (e) { rollback(log.db); throw e; }
  return out;
}

/**
 * Put an entry at the end of a radio's virtual bank (vbanks.ts): refused, with the reason, when the bank is full or the
 * radio cannot hold it. With makeRoom a full bank first gives up its last unverified entry, which comes back if the
 * new one is refused.
 */
export function assignToVBank(log: Log, memoryId: number, rigId: number, bank: string, opts: { makeRoom?: boolean; name?: string; settings?: unknown } = {}): ChannelJson & { tookOut: { id: number; name: string } | null } {
  log.db.exec('BEGIN');
  try {
    const at = vbankChannelFor(log, rigId, bank, memoryId, opts.makeRoom);
    assignSlot(log, memoryId, rigId, at.channel, { name: opts.name, settings: opts.settings });
    settleVBank(log, at.bank.id);
    log.db.exec('COMMIT');
    return { ...listMemories(log).find((x) => x.id === memoryId)!.radios.find((r) => r.rig === rigId)!, tookOut: at.tookOut };
  } catch (e) { rollback(log.db); throw e; }
}

/** For one entry: every radio that has a virtual bank of this name, whether the bank has room (or which unverified
 * entry would make room) and whether the radio can hold the entry at all. */
export function vbankChoices(log: Log, memoryId: number, name: string) {
  const mem = listMemories(log).find((m) => m.id === memoryId);
  if (!mem) throw new NotFound();
  const banks = listVBanks(log).filter((b) => b.name.toLowerCase() === name.trim().toLowerCase());
  return banks.map((b) => {
    const rig = getRig(log, b.rig)!;
    const f = fitFor(rigFitInfo(log, b.rig).fit, mem);
    const on = mem.radios.find((r) => r.rig === b.rig);
    return { rig: b.rig, rigName: rig.model || rig.name, bank: b, on: on ? on.label : null, refuse: f.refuse, rxOnly: f.rxOnly };
  });
}

/** Import a CHIRP CSV. With a rig, each row keeps its CSV Location as the channel when that is a free channel on the
 * radio (1 and up); rows whose Location cannot be used get the next free channel and are listed in `moved`. */
export function importChirp(log: Log, text: string, opts: { group?: string; rig?: number } = {}) {
  // a rig that is not there refuses the whole import, before a row is kept
  ensureRigColumns(log);
  if (opts.rig !== undefined) rigFitInfo(log, opts.rig);
  const rejected: string[] = [];
  const got = parseChirp(text, rejected);
  const existing = new Set((log.db.prepare('SELECT name, CAST(freq_hz AS REAL) AS freq_hz FROM rigs_memories').all() as { name: string; freq_hz: number }[]).map((r) => `${r.name.toUpperCase()}|${r.freq_hz}`));
  let added = 0, skipped = 0;
  const placed: { id: number; m: MemoryInput }[] = [];
  for (const m of got) {
    const key = `${m.name.toUpperCase()}|${m.freq}`;
    if (existing.has(key)) { skipped++; continue; }
    const why = memoryProblem(m);
    if (why) { rejected.push(`${m.name}: ${why}`); continue; }
    existing.add(key);
    const { location: _loc, power: _power, ...row } = m;
    placed.push({ id: insertMemory(log, { ...row, group: opts.group || m.group }), m });
    added++;
  }
  const moved: { name: string; location: number | null; channel: number }[] = [];
  if (opts.rig !== undefined) {
    // Rows with a usable Location first, so a row without one cannot take a channel another row asked for
    const later: typeof placed = [];
    const { fit } = rigFitInfo(log, opts.rig);
    // CHIRP writes watts ("5.0W"): the radio's nearest level from its profile, or the level itself when the CSV names one
    const settings = (m: MemoryInput) => { const lv = wattsLevel(m.power, fit.profile); try { return lv ? readChannelSettings({ power: lv }, fit.profile) : undefined; } catch { return undefined; } };
    for (const p of placed) {
      const loc = p.m.location;
      if (loc !== undefined && loc >= 1) { try { assignSlot(log, p.id, opts.rig, loc, { settings: settings(p.m) }); continue; } catch (e) { if (!(e instanceof Bad)) throw e; } }
      later.push(p);
    }
    for (const p of later) {
      try {
        const s = assignSlot(log, p.id, opts.rig, null, { settings: settings(p.m) });
        moved.push({ name: p.m.name, location: p.m.location ?? null, channel: s.channel });
      } catch (e) { if (!(e instanceof Bad)) throw e; rejected.push(`${p.m.name}: in the library, not on the radio: ${e.message}`); }
    }
  }
  return { rows: got.length, added, skipped, rejected, moved };
}

export function exportChirp(log: Log, opts: { rig?: number; group?: string } = {}): string {
  let mems = listMemories(log);
  if (opts.group) mems = mems.filter((m) => m.group === opts.group);
  if (opts.rig) {
    // CHIRP's Power column is watts: a channel's level ("HIGH") becomes the watts the radio's profile gives it
    const { profile } = rigFitInfo(log, opts.rig).fit;
    const rows = mems.flatMap((m) => m.radios.filter((r) => r.rig === opts.rig).map((r) => ({
      ...m, name: r.shown, location: r.channel, rxOnly: r.rxOnly, power: levelWatts(r.settings.power, profile.powers),
      // a tone the radio does not have would make CHIRP refuse the row: the channel goes in without it
      ...(r.noTone ? { noTone: true, toneMode: '' as const, tone: null, ctone: null, dtcs: null, rxDtcs: null, crossMode: '' } : {}),
    })));
    const rig = log.db.prepare('SELECT max_power FROM rigs_rigs WHERE id = ?').get(opts.rig) as { max_power: number | null } | undefined;
    return writeChirp(rows.sort((a, b) => a.location - b.location), rig?.max_power);
  }
  return writeChirp(mems.map((m, i) => ({ ...m, location: i + 1 })));
}

/** Seed or update the inventory from JSON: a list of rigs, or { antennas, rigs, memories }. Upserts by name. */
export function importInventory(log: Log, body: unknown, opts: { checkAddress?: boolean } = {}) {
  const doc = Array.isArray(body) ? { rigs: body } : obj(body);
  const out = { antennas: { added: 0, updated: 0 }, rigs: { added: 0, updated: 0 }, memories: { added: 0, skipped: 0, located: 0 } };
  const asList = (v: unknown, what: string) => {
    if (v === undefined) return [];
    if (!Array.isArray(v)) throw new Bad(`${what} must be a list`);
    return v.map(obj);
  };
  const ants = asList(doc.antennas, 'antennas'), rigsIn = asList(doc.rigs, 'rigs'), mems = asList(doc.memories, 'memories');
  if (!ants.length && !rigsIn.length && !mems.length) throw new Bad('nothing to import: send a list of rigs or { antennas, rigs, memories }');
  log.db.exec('BEGIN');
  try {
    for (const a of ants) {
      const hit = log.db.prepare('SELECT id FROM rigs_antennas WHERE LOWER(name) = LOWER(?)').get(nameText(a.name, 500)) as { id: number } | undefined;
      saveAntenna(log, a, hit?.id);
      out.antennas[hit ? 'updated' : 'added']++;
    }
    for (const r of rigsIn) {
      const p = obj(r.preset);
      const b: Record<string, unknown> = { ...r };
      if (typeof p.antenna === 'string' && !('antennaId' in p)) {
        const a = log.db.prepare('SELECT id FROM rigs_antennas WHERE LOWER(name) = LOWER(?)').get(p.antenna.trim()) as { id: number } | undefined;
        if (!a) throw new Bad(`rig ${str(r.name)}: no antenna named ${p.antenna}`);
        b.preset = { ...p, antennaId: a.id };
      }
      const hit = log.db.prepare('SELECT id FROM rigs_rigs WHERE LOWER(name) = LOWER(?)').get(nameText(r.name, 500)) as { id: number } | undefined;
      saveRig(log, b, hit?.id, opts);
      out.rigs[hit ? 'updated' : 'added']++;
    }
    ensureRigColumns(log);
    for (const m of mems) {
      const f = memFields(m);
      const hit = log.db.prepare('SELECT id, lat FROM rigs_memories WHERE LOWER(name) = LOWER(?) AND freq_hz = ?').get(f.name, f.freq) as { id: number; lat: number | null } | undefined;
      if (hit) {
        // an entry already there keeps everything, but takes a position when it has none
        if (hit.lat === null && f.lat !== null) { log.db.prepare('UPDATE rigs_memories SET lat = ?, lon = ?, site = ?, updated_at = ? WHERE id = ?').run(f.lat, f.lon, f.site, now(), hit.id); out.memories.located++; }
        else out.memories.skipped++;
        continue;
      }
      insertMemory(log, f);
      out.memories.added++;
    }
    log.db.exec('COMMIT');
  } catch (e) { rollback(log.db); throw e; }
  return out;
}

// ---------- antenna lab ----------

interface SweepRow { id: number; antenna_id: number; taken: string; label: string; filename: string; points: string; raw?: string }
const sweepJson = (s: SweepRow) => ({ id: s.id, antennaId: s.antenna_id, taken: s.taken, label: s.label, filename: s.filename, points: JSON.parse(s.points) as [number, number][] });
export function listSweeps(log: Log, antenna?: number) {
  const rows = (antenna ? log.db.prepare('SELECT id, antenna_id, taken, label, filename, points FROM rigs_sweeps WHERE antenna_id = ? ORDER BY taken, id').all(antenna)
    : log.db.prepare('SELECT id, antenna_id, taken, label, filename, points FROM rigs_sweeps ORDER BY taken, id').all()) as unknown as SweepRow[];
  return rows.map(sweepJson);
}
export function addSweep(log: Log, antenna: number, text: string, opts: { name?: string; label?: string; taken?: string } = {}) {
  if (!log.db.prepare('SELECT 1 FROM rigs_antennas WHERE id = ?').get(antenna)) throw new NotFound();
  const points = parseS1p(text);
  if (points.length < 2) throw new Bad('no S11 data found: expected a Touchstone .s1p file');
  if (points.some(([mhz]) => !(mhz >= 0 && mhz <= MAX_HZ / 1e6))) throw new Bad('a point of this sweep is not a radio frequency (up to 300 GHz)');
  const taken = opts.taken && /^\d{4}-\d{2}-\d{2}/.test(opts.taken) ? opts.taken : now();
  const label = str(opts.label, 60) || new Date(taken).toLocaleDateString('en-US', { month: 'short', day: '2-digit', timeZone: 'UTC' });
  const id = Number(log.db.prepare('INSERT INTO rigs_sweeps (antenna_id, taken, label, filename, points, raw, created_at) VALUES (?,?,?,?,?,?,?)')
    .run(antenna, taken, label, str(opts.name, 200), JSON.stringify(points), text.slice(0, 2_000_000), now()).lastInsertRowid);
  return listSweeps(log, antenna).find((s) => s.id === id)!;
}


// ---------- live state ----------

const envMs = (k: string, d: number, min: number) => Math.max(min, Number(process.env[k]) || d);
const watchers = new WeakMap<Log, Map<number, RigWatcher>>();

export function target(log: Log, id: number): RigTarget | null {
  const r = log.db.prepare('SELECT id, rigctld, max_power, control, model FROM rigs_rigs WHERE id = ?').get(id) as { id: number; rigctld: string; max_power: number | null; control: string; model: string } | undefined;
  return r ? { id: r.id, address: r.rigctld, maxPower: r.max_power, control: r.control, model: r.model } : null;
}

export function watcher(log: Log, id: number): RigWatcher {
  let m = watchers.get(log);
  if (!m) { m = new Map(); watchers.set(log, m); }
  let w = m.get(id);
  if (!w) {
    const pollMs = envMs('RIGS_POLL_MS', 1000, 250);
    w = new RigWatcher(id, () => target(log, id), { pollMs, timeoutMs: envMs('RIGS_TIMEOUT_MS', 1500, 200), idleMs: 5000, retryMs: Math.max(3000, pollMs * 5) });
    m.set(id, w);
  }
  return w;
}

export function stopWatchers(log: Log): void {
  for (const w of watchers.get(log)?.values() ?? []) w.stop();
  watchers.delete(log);
}

// ---------- one job per rig: the lease ----------
//
// The scanner, the Doppler tracker and the memory read/write jobs each drive the rig for a long time. Interleaved
// they would fight over the VFO (and a memory write could store the scanner's frequency), so each takes the rig's
// lease first; a second job, a manual set or a morse send is refused while one is held.

/** Thrown when another job holds the rig; each feature answers it like its own bad request (422). */
export class RigBusy extends Error {
  constructor(public owner: string) { super(`busy: ${owner} is using this rig; stop it first`); }
}

const leases = new WeakMap<Log, Map<number, { owner: string; token: symbol }>>();
const leaseMap = (log: Log) => { let m = leases.get(log); if (!m) { m = new Map(); leases.set(log, m); } return m; };

/** Who holds the rig (e.g. "the scanner"), or undefined when it is free. */
export const rigHolder = (log: Log, rigId: number): string | undefined => leases.get(log)?.get(rigId)?.owner;

const freed = new WeakMap<Log, Map<number, number>>();
/** Jobs that move the dial; the tuner and a manual tune stay on the band. */
export const DIAL_JOBS = new Set(['the scanner', 'the noise scan', 'the Doppler tracker', 'a memory write', 'a memory read']);
/** Jobs that key the radio, and unkey it, themselves. */
export const KEYING_JOBS = new Set(['the SSTV sender', 'the tune carrier', 'the tuner', 'switching a tune carrier off']);
/** Everyone who holds a rig now. */
export const rigHolders = (log: Log): string[] => [...(leases.get(log)?.values() ?? [])].map((l) => l.owner);
/** When a job last let go of the rig (ms), or -Infinity. The dial may have just come back from somewhere else. */
export const rigFreedAt = (log: Log, rigId: number): number => freed.get(log)?.get(rigId) ?? -Infinity;

/** Take the rig for `owner` ("the scanner"); throws RigBusy if someone else has it. The returned release is idempotent. */
export function acquireRig(log: Log, rigId: number, owner: string): () => void {
  if (rustOwns('radio')) throw new RigBusy('the Rust server');
  const m = leaseMap(log);
  const cur = m.get(rigId);
  if (cur) throw new RigBusy(cur.owner);
  const token = Symbol(owner);
  m.set(rigId, { owner, token });
  return () => {
    if (m.get(rigId)?.token !== token) return;
    m.delete(rigId);
    if (!DIAL_JOBS.has(owner)) return;
    let f = freed.get(log); if (!f) { f = new Map(); freed.set(log, f); }
    f.set(rigId, clock().getTime());
  };
}

/**
 * What the rig layer must ask before it keys or retunes, filled in by the WSJT-X feature (which knows): why
 * transmitting is held (the antenna analyzer is connected), and stopping WSJT-X before the dial moves under it, so it
 * never transmits its next period on a frequency picked for something else.
 */
export const rigHooks = {
  held: (_log: Log): string | null => null,
  quiet: async (_log: Log, _rigId: number): Promise<void> => {},
  /** The operator asked for a power himself. */
  powerSet: (_log: Log, _rigId: number): void => {},
};

/** The commands a job needs; tests pass a fake. */
export interface CommandLink {
  /** `mayGo` is called right before the command is written; when it throws, nothing is sent. */
  command: (cmd: string, mayGo?: () => void) => Promise<RigReply>;
  /** PTT commands that got no answer and may still be carried out. */
  readonly late?: number;
  /** When a PTT command last went to that rigctld from any of our connections. */
  readonly setAt?: number;
  settled?: () => void;
}

/**
 * A connection of the job's own to the rig's rigctld, so the shared watcher closing its client (idle, or a poll
 * error) cannot cut a scan or a memory write in half. Close it when the job ends.
 */
export function jobLink(log: Log, rigId: number): { link: () => Promise<RigctldClient>; close: () => void } {
  let c: RigctldClient | null = null;
  return {
    link: async () => {
      const t = target(log, rigId);
      const a = t && t.control === 'rigctld' ? parseAddress(t.address) : null;
      if (!a) throw new RigctldError('no rigctld address set for this rig');
      if (!c || c.host !== a.host || c.port !== a.port) { c?.close(); c = new RigctldClient(a.host, a.port, envMs('RIGS_TIMEOUT_MS', 1500, 200)); }
      return c;
    },
    close: () => { c?.close(); c = null; },
  };
}

/** The same, to an address rather than a rig. */
export function addressLink(address: string): { link: () => Promise<RigctldClient>; close: () => void } {
  const a = parseAddress(address), c = a && new RigctldClient(a.host, a.port, envMs('RIGS_TIMEOUT_MS', 1500, 200));
  return { link: async () => { if (!c) throw new RigctldError('no rigctld address set for this rig'); return c; }, close: () => c?.close() };
}

/** A rig error that only means "this rig does not do that" (the link is fine). */
const rigSaidNo = (e: unknown): e is RigctldError => e instanceof RigctldError && e.code !== undefined;

/** PTT as the rig reports it ('0' = receiving), or null when it cannot be read. */
export async function readPtt(c: CommandLink): Promise<string | null> {
  try {
    const r = await c.command('t');
    const v = (r.values.PTT ?? first(r)).trim();
    return /^\d$/.test(v) ? v : null;
  } catch { return null; }
}

/**
 * Hamlib answers PTT from memory for 500 ms after a command, and calls its own unkey a success even when the radio did
 * not follow (rig.c, rig_set_ptt and rig_get_ptt, 4.7.1): only a reading later than that comes from the radio.
 */
export const PTT_FRESH_MS = 600;
const later = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

/**
 * Does the radio itself say it is receiving? Read after Hamlib's memory of the last command has run out. A `T 0` that
 * got no answer may be carried out late and fill that memory again, so each of those costs one more reading: it can
 * spoil only one, and once the link is back they run one after the other, so four more are enough. A PTT command from
 * another connection of ours fills the memory too: then the wait begins again. (Another program unkeying over the same
 * rigctld can still fool this; Hamlib gives no way to tell.)
 */
export async function receivingNow(c: CommandLink, wait: (ms: number) => Promise<void> = later): Promise<boolean> {
  for (let n = 0, again = 0; again < 10;) {
    await wait(PTT_FRESH_MS);
    const set = c.setAt;
    if (set !== undefined && performance.now() - set < PTT_FRESH_MS) { again++; continue; }
    if ((await readPtt(c)) !== '0') return false;
    if (c.setAt !== set) { again++; continue; }
    if (n++ >= Math.min(c.late ?? 0, 4)) { c.settled?.(); return true; }
  }
  return false;
}

/** Unkey until the radio itself says it is receiving: up to 3 times, the first at once. False when it did not. */
export async function unkeyConfirmed(c: CommandLink, wait: (ms: number) => Promise<void> = later): Promise<boolean> {
  for (let i = 0; i < 3; i++) {
    await c.command('T 0').catch(() => {}); // refused or lost: what the radio says next decides
    if (await receivingNow(c, wait)) return true;
  }
  return false;
}

/**
 * Wait until the radio says it is receiving, `maxMs` by the clock at most. False when it still transmits or cannot be
 * read; at once when it has no PTT reading at all, and after three tries when the link is gone.
 */
export async function waitReceiving(c: CommandLink, maxMs: number): Promise<boolean> {
  const end = performance.now() + maxMs;
  for (let lost = 0; ;) {
    try {
      const r = await c.command('t');
      lost = 0;
      if ((r.values.PTT ?? first(r)).trim() === '0') return true;
    } catch (e) {
      if (!rigSaidNo(e)) { if (++lost >= 3) return false; } else if (UNSUPPORTED.has(e.code!)) return false;
    }
    if (performance.now() >= end) return false;
    await later(500);
  }
}
/** How long a job that ends waits for the radio to stop transmitting before it leaves the radio as it is. */
export const receiveWait = (): number => envMs('W1GIV_RECEIVE_WAIT_MS', 30_000, 100);

export interface VfoSide { freq: number; mode?: string; passband?: number }
export interface VfoSnapshot {
  /** the selected VFO before the job (VFOA, VFOB, MEM, Main...) */
  vfo?: string;
  split?: { on: boolean; tx: string };
  a: VfoSide & { shift?: string; offset?: number; tone?: string; tsql?: string; ctcss?: string; ctcssSql?: string };
  b?: VfoSide;
}

/**
 * Record what a job is about to change. `vfo` also records the selected VFO and split and reads on VFO A; `b` reads
 * VFO B's frequency and mode too; `memory` adds repeater shift and offset, TONE and TSQL and both CTCSS tones.
 * Reads the rig cannot do are left out. Throws when the frequency cannot be read (nothing could be put back) or the
 * link is gone.
 */
export async function snapshotVfo(c: CommandLink, opts: { vfo?: boolean; b?: boolean; memory?: boolean } = {}): Promise<VfoSnapshot> {
  const soft = async (cmd: string): Promise<RigReply | undefined> => {
    try { return await c.command(cmd); } catch (e) { if (rigSaidNo(e)) return undefined; throw e; }
  };
  const side = async (): Promise<VfoSide> => {
    const fr = await c.command('f');
    const f = Math.round(Number(fr.values.Frequency ?? first(fr)));
    if (!(f > 0)) throw new RigctldError('could not read the rig\'s frequency, so it could not be put back afterwards');
    const out: VfoSide = { freq: f };
    const m = await soft('m');
    if (m) {
      const mode = m.values.Mode ?? m.lines[0]?.trim();
      if (mode) out.mode = mode;
      const pb = Number(m.values.Passband ?? m.lines[1]);
      if (Number.isFinite(pb) && pb >= 0) out.passband = Math.round(pb);
    }
    return out;
  };
  const snap: VfoSnapshot = { a: { freq: 0 } };
  if (opts.vfo || opts.b) {
    const v = await soft('v');
    const vv = v && (v.values.VFO ?? first(v));
    if (vv) snap.vfo = vv;
    const sp = await soft('s');
    if (sp) {
      const on = (sp.values.Split ?? sp.lines[0] ?? '').trim();
      const tx = (sp.values['TX VFO'] ?? sp.lines[1] ?? '').trim();
      if (on === '0' || on === '1') snap.split = { on: on === '1', tx: tx || 'VFOB' };
    }
    await soft('V VFOA');
  }
  snap.a = await side();
  if (opts.memory) {
    const val = async (key: 'shift' | 'tone' | 'tsql' | 'ctcss' | 'ctcssSql', cmd: string) => {
      const r = await soft(cmd);
      const x = r ? first(r) : '';
      if (x !== '') snap.a[key] = x;
    };
    await val('shift', '\\get_rptr_shift');
    const off = await soft('\\get_rptr_offs');
    if (off && first(off) !== '' && Number.isFinite(Number(first(off)))) snap.a.offset = Math.round(Number(first(off)));
    await val('tone', '\\get_func TONE');
    await val('tsql', '\\get_func TSQL');
    await val('ctcss', '\\get_ctcss_tone');
    await val('ctcssSql', '\\get_ctcss_sql');
  }
  if (opts.b && (await soft('V VFOB'))) {
    try { snap.b = await side(); } catch (e) { if (!rigSaidNo(e)) throw e; }
    await soft('V VFOA');
  }
  return snap;
}

/**
 * Put back what snapshotVfo recorded. `splitOff` sends `S 0 VFOA` first (the tracker turned split on). The restore is
 * checked by reading VFO A's frequency back. Never throws: problems come back as warnings with ok = false.
 */
export async function restoreVfo(c: CommandLink, snap: VfoSnapshot, opts: { splitOff?: boolean } = {}): Promise<{ ok: boolean; warnings: string[] }> {
  const warnings: string[] = [];
  let ok = true;
  const soft = async (cmd: string, what: string): Promise<boolean> => {
    try { await c.command(cmd); return true; } catch (e) {
      if (!rigSaidNo(e)) throw e;
      warnings.push(`${what} could not be put back (${e.message})`);
      return false;
    }
  };
  try {
    if (opts.splitOff) await soft('S 0 VFOA', 'split off');
    if (snap.b) {
      if (await soft('V VFOB', 'VFO B')) {
        await soft(`F ${snap.b.freq}`, 'VFO B frequency');
        if (snap.b.mode) await soft(`M ${snap.b.mode} ${snap.b.passband ?? 0}`, 'VFO B mode');
      }
    }
    if (snap.vfo !== undefined || snap.b) await soft('V VFOA', 'VFO A');
    const a = snap.a;
    await soft(`F ${a.freq}`, 'frequency');
    if (a.mode) await soft(`M ${a.mode} ${a.passband ?? 0}`, 'mode');
    if (a.shift !== undefined) await soft(`\\set_rptr_shift ${a.shift}`, 'repeater shift');
    if (a.offset !== undefined) await soft(`\\set_rptr_offs ${a.offset}`, 'repeater offset');
    if (a.ctcss !== undefined && Number(a.ctcss) > 0) await soft(`\\set_ctcss_tone ${a.ctcss}`, 'CTCSS tone');
    if (a.ctcssSql !== undefined && Number(a.ctcssSql) > 0) await soft(`\\set_ctcss_sql ${a.ctcssSql}`, 'CTCSS squelch tone');
    if (a.tone !== undefined) await soft(`\\set_func TONE ${a.tone === '1' ? 1 : 0}`, 'TONE');
    if (a.tsql !== undefined) await soft(`\\set_func TSQL ${a.tsql === '1' ? 1 : 0}`, 'TSQL');
    const back = Math.round(Number(first(await c.command('f'))));
    if (back !== a.freq) { ok = false; warnings.push(`the rig reads ${back} Hz after the restore, not ${a.freq} Hz: check the radio`); }
    if (snap.split && (snap.split.on || !opts.splitOff)) await soft(`S ${snap.split.on ? 1 : 0} ${snap.split.tx}`, 'split');
    if (snap.vfo && snap.vfo !== 'VFOA') await soft(`V ${snap.vfo}`, 'the selected VFO');
  } catch (e) {
    ok = false;
    warnings.push(`the link dropped while putting the rig back (${(e as Error).message}): check the radio`);
  }
  return { ok: ok && !warnings.some((w) => /frequency could not/.test(w)), warnings };
}

/** State without opening a connection, for rigs that are not polled (manual, unconfigured). */
function staticState(log: Log, id: number): RigState | null {
  const t = target(log, id);
  const at = now();
  if (!t) return null;
  if (t.control === 'manual') return { id, status: 'manual', at };
  if (t.control === 'none') return { id, status: 'none', at };
  if (!parseAddress(t.address)) return { id, status: 'unconfigured', at };
  return null;
}

function resolveId(log: Log, raw: string): number {
  if (raw === 'active') {
    const a = activeRigId(log);
    if (!a) throw new NotFound();
    return a;
  }
  const id = Number(raw);
  if (!log.db.prepare('SELECT 1 FROM rigs_rigs WHERE id = ?').get(id)) throw new NotFound();
  return id;
}

export async function rigState(log: Log, id: number): Promise<RigState> {
  return staticState(log, id) ?? await watcher(log, id).touch();
}

function sse(ctx: Ctx, open: (send: (data: unknown) => void) => () => void): void {
  const { req, res } = ctx;
  res.writeHead(200, { 'Content-Type': 'text/event-stream; charset=utf-8', 'Cache-Control': 'no-cache, no-transform', Connection: 'keep-alive', 'X-Accel-Buffering': 'no' });
  res.write('retry: 3000\n\n');
  let last = '';
  const send = (data: unknown) => {
    const s = JSON.stringify(data);
    if (s === last) return;
    last = s;
    res.write(`data: ${s}\n\n`);
  };
  const stop = open(send);
  const ka = setInterval(() => res.write(': keepalive\n\n'), 15_000);
  const done = () => { clearInterval(ka); stop(); };
  req.on('close', done);
  res.on('error', done);
}

/** Stream one rig's state; "active" follows the active rig when it changes. */
function streamOne(ctx: Ctx, log: Log, raw: string): void {
  sse(ctx, (send) => {
    let cur: number | undefined, unsub: (() => void) | undefined;
    const attach = () => {
      const id = raw === 'active' ? activeRigId(log) : Number(raw);
      if (id === cur && cur !== undefined) return;
      unsub?.(); unsub = undefined; cur = id;
      if (!id || !target(log, id)) { send({ id: 0, status: 'none', error: raw === 'active' ? 'no active rig' : 'rig not found', at: now() }); return; }
      const w = watcher(log, id);
      unsub = w.subscribe((s) => send(s)); // the watcher reports manual / unconfigured too, without connecting
    };
    attach();
    const check = setInterval(attach, 2000);
    return () => { clearInterval(check); unsub?.(); };
  });
}

/** Stream every rig's state as one object keyed by id. */
function streamAll(ctx: Ctx, log: Log): void {
  sse(ctx, (send) => {
    const subs = new Map<number, () => void>();
    const tick = () => {
      const ids = (log.db.prepare('SELECT id FROM rigs_rigs').all() as { id: number }[]).map((r) => r.id);
      const out: Record<number, RigState> = {};
      for (const id of ids) {
        const st = staticState(log, id);
        if (st) { subs.get(id)?.(); subs.delete(id); out[id] = { ...st, at: '' }; continue; }
        if (!subs.has(id)) subs.set(id, watcher(log, id).subscribe(() => undefined));
        out[id] = watcher(log, id).state;
      }
      for (const [id, u] of subs) if (!ids.includes(id)) { u(); subs.delete(id); }
      send(out);
    };
    tick();
    const t = setInterval(tick, envMs('RIGS_POLL_MS', 1000, 250) / 2);
    return () => { clearInterval(t); for (const u of subs.values()) u(); };
  });
}

const MODE_RE = /^[A-Z]{2,8}$/;

export const FREQ_MIN = 100_000, FREQ_MAX = 10_000_000_000, PASSBAND_MAX = 20_000;
/** The receive filter for data modes: a radio's own default can be narrower than FT8 is wide. */
export const DATA_HZ = 3000;

function checkBusy(log: Log, id: number): void {
  const h = rigHolder(log, id);
  if (h) throw new RigBusy(h);
}

// ---------- one command sequence per rig at a time ----------
//
// Two browser tabs (or WSJT-X's power trim) setting the same rig must not interleave: each reads the radio, checks the
// rules and sends its commands as one unit, so a check can never be made against a state another request is changing.

const rigLocks = new WeakMap<Log, Map<number, Promise<unknown>>>();
export function withRigLock<T>(log: Log, id: number, fn: () => Promise<T>): Promise<T> {
  let m = rigLocks.get(log);
  if (!m) { m = new Map(); rigLocks.set(log, m); }
  const prev = m.get(id) ?? Promise.resolve();
  const run = prev.then(fn, fn);
  const tail = run.catch(() => undefined);
  m.set(id, tail);
  void tail.then(() => { if (m!.get(id) === tail) m!.delete(id); });
  return run;
}

/** What the radio says right now (not the poller's cache, which can be seconds old or empty after a failed poll). */
export interface LiveRig { freq: number; mode?: string; ptt: string | null; level?: number }
export async function readLive(c: CommandLink): Promise<LiveRig> {
  const fr = await c.command('f');
  const freq = Math.round(Number(fr.values.Frequency ?? first(fr)));
  if (!(freq > 0)) throw new RigctldError('could not read the radio\'s frequency');
  const out: LiveRig = { freq, ptt: await readPtt(c) };
  try { const m = await c.command('m'); const v = (m.values.Mode ?? m.lines[0] ?? '').trim().toUpperCase(); if (v) out.mode = v; } catch (e) { if (!rigSaidNo(e)) throw e; }
  try { const v = Number(first(await c.command('l RFPOWER'))); if (Number.isFinite(v)) out.level = v; } catch (e) { if (!rigSaidNo(e)) throw e; }
  return out;
}

const W = (w: number) => `${Math.round(w * 10) / 10} W`;

/**
 * The 60 m verdict for a radio state about to be set: the power level to put (or keep), or an error. `level` is the
 * level asked for (undefined = keep), `cur` the level the radio has now (undefined = unknown).
 */
function plan60(f: number, m: string | undefined, maxPower: number | null, asked: number | undefined, cur: number | undefined): { level?: number; notice?: string } {
  if (!m) throw new Bad('could not read the radio\'s mode, so the 60 m rules cannot be checked: set the mode with the frequency');
  if (!maxPower) throw new Bad("set this rig's max power first: on 60 m the power has to be checked against the limit");
  const sp = spanOf(f, m);
  const why = sp ? check60(sp[0], sp[1], m, null) : `${m} is not allowed on 60 m (${RULE_60}).`;
  if (why) throw new Bad(why);
  const lim = where60(sp![0], sp![1])!.maxW;
  const limLevel = Math.floor((lim / maxPower) * 1000) / 1000;
  if (asked !== undefined) {
    if (asked * maxPower > lim + 0.05) throw new Bad(`${W(asked * maxPower)} is over the 60 m limit of ${lim} W from the radio here (${RULE_60}).`);
    return { level: asked };
  }
  // compare the raw level, not rounded watts: 9.4 W must not pass as "9 W"
  if (cur === undefined || cur > limLevel + 0.0005) return { level: limLevel, notice: `Power set to ${lim} W: the 60 m limit here.` };
  return {};
}

export async function setRig(log: Log, id: number, b: Record<string, unknown>, onlyOn?: string): Promise<RigState> {
  const t = target(log, id);
  if (!t) throw new NotFound();
  if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
  if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  const freq = b.freq === undefined ? undefined : hz(b.freq, 'freq');
  if (freq !== undefined && !(freq >= FREQ_MIN && freq <= FREQ_MAX)) throw new Bad(`frequency ${freq} Hz is outside 100 kHz to 10 GHz`);
  const mode = b.mode === undefined ? undefined : str(b.mode, 10).toUpperCase();
  // Power in watts, as a share of the band's max power (hamlib RFPOWER 0..1): rigs like the IC-7100 scale that share
  // to each band's own maximum (power.ts).
  let asked: number | undefined;
  if (b.power !== undefined) {
    const w = num(b.power);
    if (!t.maxPower) throw new Bad("set this rig's max power first, so watts can be turned into its power level");
    // the level is a share of this band's maximum (50 W on the IC-7100's 2 m), not the HF figure
    const max = bandMaxPower(t.model ?? '', t.maxPower, freq ?? watcher(log, id).state.freq)!;
    if (w === null || !(w >= 1 && w <= max)) throw new Bad(`power must be 1 to ${max} W on this band`);
    asked = Math.round((w / max) * 1000) / 1000;
  }
  if (freq === undefined && mode === undefined && asked === undefined) throw new Bad('send freq, mode and/or power');
  if (mode !== undefined && !MODE_RE.test(mode)) throw new Bad(`not a hamlib mode: ${mode}`);
  const pb = b.passband === undefined ? (mode && /^PKT[UL]SB$/.test(mode) ? DATA_HZ : 0) : num(b.passband) ?? 0;
  if (!(Number.isInteger(pb) && pb >= 0 && pb <= PASSBAND_MAX)) throw new Bad(`passband must be 0 to ${PASSBAND_MAX} Hz (0 = the rig's default)`);
  checkBusy(log, id);
  const w = watcher(log, id);
  if (freq !== undefined || mode !== undefined) {
    const s = w.state;
    // a nudge inside the same sub-band is fine mid-contact; anything more takes WSJT-X off transmit first
    if (s.freq === undefined || (freq !== undefined && Math.abs(freq - s.freq) > 3000) || (mode !== undefined && mode !== s.mode)) await rigHooks.quiet(log, id);
  }
  const result = await withRigLock(log, id, async () => {
    // the lease for the length of the commands: a tune or a scan cannot start in the middle (and if one holds the
    // rig now, this throws busy)
    const release = acquireRig(log, id, 'a manual tune');
    try {
      const c = await w.link();
      const live = await readLive(c);
      const ptt = live.ptt ?? await readPtt(c);
      if (ptt === null) throw new Bad('could not tell whether the radio is transmitting, so nothing was changed: try again');
      if (ptt !== '0') throw new OnAir('the radio is transmitting: wait until it stops, then change it');
      // a power queued during a transmission was meant for the band it was typed on
      if (onlyOn && bandFromFreq(String(live.freq / 1e6)) !== onlyOn) throw new Bad('the band changed while the power waited for the transmission to end, so it was not set');
      const f = freq ?? live.freq, m = mode ?? live.mode;
      const in60 = is60m(f), was60 = is60m(live.freq);
      let level = asked, notice: string | undefined;
      // US 60 m rules (src/rules60.ts), judged on what the radio really has: refuse a frequency, mode or power they
      // do not allow, and bring the power down to the limit when it is over
      if (in60) ({ level = asked, notice } = plan60(f, m, t.maxPower, asked, live.level));
      // Order: into 60 m the power comes down first, then the mode (still on the old band), then the dial; out of
      // 60 m the dial and mode move first and the power goes up last, so a failure halfway never leaves the radio
      // on 60 m above its limit or in a mode 60 m does not allow.
      const steps: string[] = [];
      // A radio W1GIV put on a memory channel goes back to its VFO first; and a repeater shift never follows the dial
      // into a mode that is not FM: with DUP set the IC-7100 would transmit FT8 offset by it (its [DUP] key has no
      // mode limit in the manual, unlike TONE, which is FM only).
      const leaveMem = freq !== undefined && inMemory(log).has(id);
      if (leaveMem) steps.push('V VFO');
      if (!m || !/^(FM|FMN|WFM|PKTFM|PKTFMN|C4FM|DSTAR)$/.test(m)) {
        const sh = await readShift(c);
        if (sh === '+' || sh === '-') steps.push('\\set_rptr_shift None');
      }
      const pw = level !== undefined && level !== live.level ? `L RFPOWER ${level.toFixed(3)}` : null;
      const fq = freq !== undefined ? `F ${freq}` : null, md = mode !== undefined ? `M ${mode} ${pb}` : null;
      if (in60) steps.push(...[pw, md, fq].filter((x): x is string => !!x));
      else if (was60) steps.push(...[fq, md, pw].filter((x): x is string => !!x));
      else steps.push(...[pw, fq, md].filter((x): x is string => !!x));
      try {
        for (const s of steps) await c.command(s);
        if (leaveMem) inMemory(log).delete(id);
      } catch (e) {
        const fix = await rescue60(c, t.maxPower, live);
        if (fix && e instanceof Error) e.message = `${e.message}; ${fix}`;
        throw e;
      }
      return notice;
    } finally { release(); }
  });
  await w.refresh();
  const out = await w.touch();
  return result ? { ...out, notice: result } : out;
}

/** Rigs W1GIV put on a memory channel (tuneMemory): their next frequency change selects the VFO first. */
const memoryRigs = new WeakMap<Log, Set<number>>();
export function inMemory(log: Log): Set<number> {
  let x = memoryRigs.get(log);
  if (!x) memoryRigs.set(log, (x = new Set()));
  return x;
}

/** The CI-V address in a rig's CI-V note ("CI-V 0x88, 19200 baud", or just "88"), or null. */
export function civAddress(note: string): number | null {
  const m = /0x([0-9a-f]{2})\b/i.exec(note) ?? /^\s*([0-9a-f]{2})\s*$/i.exec(note);
  return m ? parseInt(m[1]!, 16) : null;
}

/** The rig's repeater shift: '+', '-', 'None', or null when it cannot say. */
export async function readShift(c: CommandLink): Promise<string | null> {
  try {
    const r = await c.command('\\get_rptr_shift');
    const v = (r.values['Repeater Shift'] ?? r.lines[0] ?? '').trim();
    return v === '+' || v === '-' || v === 'None' ? v : null;
  } catch { return null; }
}

/**
 * Select one of the rig's memory channels (the Nets page's Tune, when the net's frequency is on the radio), so its
 * shift, offset and tones come with it. Like a tune: WSJT-X comes off transmit first and nothing changes while the
 * radio transmits. On a radio with banks (the IC-7100's A-E of 99) the bank is selected first: CI-V 08 A0 01-05,
 * then 08 0001-0099 (IC-7100 manual, command table). The bank goes out raw: Hamlib 4.7.1's set_bank sends it as two
 * BCD bytes (08 A0 00 02, icom.c BANK_NB_LEN 2), not the one byte the manual gives; its set_mem and V MEM match it.
 */
export async function tuneMemory(log: Log, id: number, b: Record<string, unknown>): Promise<RigState> {
  const t = target(log, id);
  if (!t) throw new NotFound();
  if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
  if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  const r = rigRows(log, 'WHERE r.id = ?', id)[0];
  const p = parseStoredProfile(r?.profile);
  if (p.tx === UNREADABLE_TX) throw new Bad('this radio\'s stored profile cannot be read: save its profile again');
  const ch = typeof b.channel === 'string' && !/^\d+$/.test(b.channel) ? channelFromLabel(p, b.channel) : Number(b.channel);
  if (!ch || !Number.isInteger(ch) || ch < 1 || (r?.channels && ch > r.channels)) throw new Bad('send the channel to select (its number or its label, like A23)');
  // a radio that numbers straight through (the IC-R7100's 000-899) is sent its plain number
  const bank = p.bankInLabel === false ? null : bankIndex(p, ch);
  const num = bank === null ? ch - 1 + (p.numberFrom ?? 1) : ((ch - 1) % p.bankSize!) + (p.numberFrom ?? 1);
  const civ = civAddress(r?.civ ?? '');
  const icom = (r?.hamlib_model ?? 0) >= 3000 && (r?.hamlib_model ?? 0) < 4000;
  if (bank !== null && !(icom && civ !== null)) throw new Bad(icom ? 'set the radio\'s CI-V address (like CI-V 0x88) on the rig first: the bank is selected by CI-V' : 'selecting a bank is only known for Icom radios so far');
  checkBusy(log, id);
  await rigHooks.quiet(log, id);
  const w = watcher(log, id);
  await withRigLock(log, id, async () => {
    const release = acquireRig(log, id, 'a manual tune');
    try {
      const c = await w.link();
      const live = await readLive(c);
      const ptt = live.ptt ?? await readPtt(c);
      if (ptt === null) throw new Bad('could not tell whether the radio is transmitting, so nothing was changed: try again');
      if (ptt !== '0') throw new OnAir('the radio is transmitting: wait until it stops, then change it');
      try { await c.command('V MEM'); } catch (e) {
        if (rigSaidNo(e)) throw new Bad(`the radio did not take memory mode through rigctld (${e.message}), so Tune cannot select a channel on it`);
        throw e;
      }
      inMemory(log).add(id);
      if (bank !== null) {
        const frame = [0xfe, 0xfe, civ!, 0xe0, 0x08, 0xa0, bank + 1, 0xfd];
        const r = await c.command(`\\send_raw ${frame.length + 6} ${frame.map((x) => `x${x.toString(16).toUpperCase().padStart(2, '0')}`).join(';')}`);
        const ans = (r.values['Send raw answer'] ?? r.lines.join(' ')).trim().split(/\s+/).slice(-2).join(' ').toUpperCase();
        if (ans !== 'FB FD') throw new Bad(`the radio did not take bank ${channelLabel(p, ch).replace(/\d+$/, '')} (it answered ${ans || 'nothing'})`);
      }
      await c.command(`\\set_mem ${num}`);
    } finally { release(); }
  });
  await w.refresh();
  return { ...(await w.touch()), notice: `On channel ${channelLabel(p, ch)}.` };
}

/** Repeater shift off (simplex), and the VFO again if W1GIV left the rig on a memory channel. Not while it transmits. */
export async function setSimplex(log: Log, id: number): Promise<void> {
  await withRigLock(log, id, async () => {
    const c = await watcher(log, id).link();
    const ptt = await readPtt(c);
    if (ptt !== '0') throw new OnAir('the radio is transmitting');
    if (inMemory(log).has(id)) { await c.command('V VFO'); inMemory(log).delete(id); }
    await c.command('\\set_rptr_shift None');
  });
}

// The newest power asked for, per rig: an older one still waiting for a transmission to end gives way to it.
const powerAsk = new WeakMap<Log, Map<number, object>>();

/** setRig, but a change of power alone asked for during a transmission waits for it to end instead of being refused. */
export async function setRigWhenClear(log: Log, id: number, b: Record<string, unknown>, o: { waitMs?: number; stepMs?: number } = {}): Promise<RigState> {
  if (b.power === undefined) return setRig(log, id, b);
  const asks = powerAsk.get(log) ?? new Map<number, object>();
  powerAsk.set(log, asks);
  const me = {};
  asks.set(id, me);
  if (b.freq !== undefined || b.mode !== undefined) { const r = await setRig(log, id, b); rigHooks.powerSet(log, id); return r; }
  // under the web proxy's 60 s limit; the page asks again for the modes that transmit longer
  const until = Date.now() + (o.waitMs ?? 45_000);
  let band: string | undefined;
  for (;;) {
    try { const r = await setRig(log, id, b, band); rigHooks.powerSet(log, id); return r; } catch (e) {
      if (!(e instanceof OnAir) || Date.now() >= until) throw e;
    }
    const w = watcher(log, id);
    if (!band) { await w.refresh(); band = bandFromFreq(String((w.state.freq ?? 0) / 1e6)) || undefined; }
    do {
      await new Promise((r) => setTimeout(r, o.stepMs ?? 400));
      if (asks.get(id) !== me) throw new Bad('a newer power setting replaced this one');
      await w.refresh();
    } while (w.state.status === 'online' && w.state.ptt && Date.now() < until);
  }
}

/**
 * After a command failed halfway: if the radio now sits on 60 m somewhere or somehow the rules do not allow, or above
 * the limit, put it right (power down first, then back where it was). Returns what it did, or null.
 */
async function rescue60(c: CommandLink, maxPower: number | null, before: LiveRig): Promise<string | null> {
  try {
    const now = await readLive(c);
    if (!is60m(now.freq)) return null;
    const sp = now.mode ? spanOf(now.freq, now.mode) : null;
    const legal = !!(sp && now.mode && !check60(sp[0], sp[1], now.mode, null));
    const lim = legal ? where60(sp![0], sp![1])!.maxW : radioWatts(SEGMENT_60.erpW);
    const did: string[] = [];
    if (maxPower && (now.level === undefined || now.level * maxPower > lim + 0.05)) {
      await c.command(`L RFPOWER ${(Math.floor((lim / maxPower) * 1000) / 1000).toFixed(3)}`);
      did.push(`power put down to ${lim} W`);
    }
    if (!legal) {
      await c.command(`F ${before.freq}`);
      if (before.mode) await c.command(`M ${before.mode} 0`);
      did.push(`radio put back on ${(before.freq / 1e6).toFixed(4)} MHz`);
    }
    return did.length ? did.join(', ') : null;
  } catch { return 'the radio could not be checked afterwards: look at it before transmitting'; }
}

const morseBusy = new WeakMap<Log, Set<number>>();
/** How often CW was stopped, so a text that was still waiting then never goes out. */
const morseStops = new WeakMap<Log, number>();
/** The server is stopping: no text goes out any more. */
const morseClosed = new WeakSet<Log>();
/** A rigctld that was sent CW and has not taken a stop since: its keyer may still be going (until about `until`). */
interface Keyer { n: number; rig: number; until: number }
const morseOn = new WeakMap<Log, Map<string, Keyer>>();
let texts = 0;
const keyers = (log: Log): Map<string, Keyer> => { let m = morseOn.get(log); if (!m) { m = new Map(); morseOn.set(log, m); } return m; };
/** Marked before the text goes: a lost answer may still have started it. 3 s a character is a text of zeros at 10 words a minute. */
function sentMorse(log: Log, address: string, rig: number, chars: number): void {
  const m = keyers(log), now = performance.now(), was = m.get(address)?.until ?? 0, long = chars * 3000 + 5000;
  // the estimates are long on purpose: they must not add up over a contest
  m.set(address, { n: ++texts, rig, until: Math.max(was, Math.min(Math.max(now, was) + long, now + 2 * long)) });
}
/** Is a radio's keyer likely still sending a text of ours? */
export const morseSending = (log: Log, inMs = 0): boolean => [...keyers(log).values()].some((k) => k.until > performance.now() + inMs);

/**
 * Three tries, then an unkey as the last resort; at once when the radio has no such command. Asked where the text went,
 * whatever the rig's address is now. No unkey while a job that keys (and unkeys) the radio itself has it, nor when
 * `mayUnkey` says something newer is on the air.
 */
async function stopMorse(log: Log, address: string, mayUnkey: () => boolean = () => true): Promise<void> {
  const a = parseAddress(address), on = keyers(log), was = on.get(address);
  if (!a) throw new RigctldError('no rigctld address set for this rig');
  const done = () => { if (on.get(address)?.n === was?.n) on.delete(address); }; // not when another text went out meanwhile
  const c = new RigctldClient(a.host, a.port, envMs('RIGS_TIMEOUT_MS', 1500, 200));
  try {
    for (let i = 1; ; i++) {
      try { await c.command('\\stop_morse'); done(); return; } catch (e) {
        const never = UNSUPPORTED.has((e as RigctldError).code ?? 0);
        if (i >= 3 || never) {
          const may = mayUnkey() && on.get(address)?.n === was?.n && !rigHolders(log).some((o) => KEYING_JOBS.has(o));
          const off = may && await c.command('T 0').then(() => true, () => false);
          if (never && off) done(); // no more can be done on this radio
          throw e;
        }
      }
      await later(300);
    }
  } finally { c.close(); }
}
/**
 * Halt, or the server stops (`closing`): every keyer that may be going is stopped, and a text still waiting is dropped.
 * How many took it, and what went wrong.
 */
export async function stopAllMorse(log: Log, o: { closing?: boolean; mayUnkey?: () => boolean } = {}): Promise<{ stopped: number; bad: string | null }> {
  if (o.closing) morseClosed.add(log);
  morseStops.set(log, (morseStops.get(log) ?? 0) + 1);
  const r = await Promise.allSettled([...keyers(log).keys()].map((a) => stopMorse(log, a, o.mayUnkey)));
  const bad = r.find((x) => x.status === 'rejected') as PromiseRejectedResult | undefined;
  return { stopped: r.filter((x) => x.status === 'fulfilled').length, bad: bad ? `The radio did not take the stop for CW (${(bad.reason as Error).message}), and it may still be sending. Stop it at the radio.` : null };
}

/**
 * Key CW through the radio's own keyer (hamlib send_morse), or stop sending. Text: letters, digits, / ? . , = and
 * spaces. Only in CW, inside the operator's part of an amateur band, and on 60 m only where and as loud as the rules allow.
 */
export async function sendMorse(log: Log, id: number, b: Record<string, unknown>, cfg?: Config): Promise<{ sent: string } | { stopped: true }> {
  const t = target(log, id);
  // Stopping a transmission is always allowed, whoever holds the rig, and waits for no other command: a connection of
  // its own. A text still waiting to go out is dropped.
  if (b.stop === true) {
    morseStops.set(log, (morseStops.get(log) ?? 0) + 1);
    // also where an earlier text went, if the address was changed since
    const at = new Set([...(t?.control === 'rigctld' && t.address ? [t.address] : []), ...[...keyers(log)].filter(([, k]) => k.rig === id).map(([a]) => a)]);
    if (at.size) {
      const bad = (await Promise.allSettled([...at].map((a) => stopMorse(log, a)))).find((r) => r.status === 'rejected');
      if (bad) throw (bad as PromiseRejectedResult).reason;
      return { stopped: true };
    }
  }
  if (!t) throw new NotFound();
  if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
  if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  if (!log.getState('operator.ack')) throw new Bad('accept the operator warning first (Settings, Setup): nothing transmits before that');
  const unread = unreadableClass();
  if (unread) throw new Bad(unread);
  if (morseClosed.has(log)) throw new Bad('the server is stopping');
  const stops = morseStops.get(log) ?? 0;
  const c = await watcher(log, id).link();
  const text = str(b.text, 200).toUpperCase().replace(/\s+/g, ' ').trim();
  if (!text) throw new Bad('send text');
  if (!/^[A-Z0-9/?.,= ]+$/.test(text)) throw new Bad('CW text may only hold letters, digits, spaces and / ? . , =');
  const held = rigHooks.held(log);
  if (held) throw new Bad(`transmitting is held: ${held}`);
  checkBusy(log, id);
  let busy = morseBusy.get(log);
  if (!busy) { busy = new Set(); morseBusy.set(log, busy); }
  if (busy.has(id)) throw new RigBusy('another morse send');
  busy.add(id);
  try {
    await withRigLock(log, id, async () => {
      checkBusy(log, id);
      // Key only inside an amateur band, and only in CW: anything else would put a carrier where it does not belong
      const live = await readLive(c);
      const f = live.freq;
      if (!bandFromFreq(String(f / 1e6))) throw new Bad(`the rig is on ${(f / 1e6).toFixed(4)} MHz, outside the amateur bands: tune into a band before sending CW`);
      const mode = live.mode ?? '';
      if (mode !== 'CW' && mode !== 'CWR') throw new Bad(`the rig is in ${mode || 'an unknown mode'}, not CW: switch it to CW before sending`);
      const band = bandFromFreq(String(f / 1e6));
      let cls: string | undefined;
      try { cls = operatorClass(cfg); } catch (e) { throw e instanceof ClassError ? new Bad(e.message) : e; }
      if ([f - 150, f + 150].some((x) => bandFromFreq(String(x / 1e6)) !== band)) throw new Bad(`${(f / 1e6).toFixed(4)} MHz is too close to the edge of the band for CW`);
      if (!classAllows(cls, f, 150)) throw new Bad(outsideClass(cls, f));
      if (is60m(f)) {
        if (!t.maxPower || live.level === undefined) throw new Bad('on 60 m the power has to be checked, and it could not be read: set this rig\'s max power, or send from the radio');
        const why = check60(f - 150, f + 150, mode, Math.round(live.level * t.maxPower * 10) / 10);
        if (why) throw new Bad(why);
      }
      const stopped = () => (morseStops.get(log) ?? 0) !== stops;
      let wrote = false, err: unknown;
      try {
        // asked again at the moment it is written: it may wait behind a poll while a stop goes past it
        await c.command(`b ${text}`, () => {
          if (stopped()) throw new Bad('not sent: CW was stopped meanwhile');
          wrote = true;
          sentMorse(log, t.address, id, text.length);
        });
      } catch (e) { err = e; }
      // stopped while it was on its way: the stop may have reached the radio first
      if (wrote && stopped()) {
        sentMorse(log, t.address, id, text.length);
        await stopMorse(log, t.address).catch((e: Error) => { throw new RigctldError(`CW was stopped, but the radio did not take the stop (${e.message}), and it may still be sending. Stop it at the radio.`); });
      }
      if (err) throw err;
    });
  } finally { busy.delete(id); }
  return { sent: text };
}

// ---------- routes ----------

const R = (s: string) => new RegExp(`^/api/rigs${s}$`);

function wrap(fn: (ctx: Ctx) => unknown): (ctx: Ctx) => Promise<unknown> {
  return async (ctx) => {
    try { return await fn(ctx); } catch (e) {
      if (e instanceof OnAir) return new Reply(409, { error: e.message });
      if (e instanceof Bad || e instanceof VBankError) return new Reply(400, { error: e.message });
      if (e instanceof VBankMissing) return new Reply(404, { error: 'not found' });
      if (e instanceof RigBusy) return new Reply(422, { error: e.message, busy: e.owner });
      if (e instanceof NotFound) return new Reply(404, { error: 'not found' });
      if (e instanceof RigctldError) return new Reply(503, { error: e.message, offline: e.code === undefined });
      const msg = (e as Error).message;
      if (/CHECK constraint|FOREIGN KEY|UNIQUE constraint/.test(msg)) return new Reply(400, { error: msg });
      throw e;
    }
  };
}

const idOf = (ctx: Ctx, k = 'id') => Number(ctx.params[k]);
/** A channel as sent: a number, or the radio's own label ("A23" on a radio with banks). */
function channelArg(log: Log, rig: number, v: unknown): number | null {
  if (v === undefined || v === null || v === '') return null;
  if (typeof v === 'number') return v;
  const { fit } = rigFitInfo(log, rig);
  const ch = channelFromLabel(fit.profile, String(v));
  if (ch === null) throw new Bad(`${String(v)} is not one of the radio's channels`);
  return ch;
}
const del = (table: string) => (ctx: Ctx) => {
  const r = ctx.log.db.prepare(`DELETE FROM ${table} WHERE id = ?`).run(idOf(ctx));
  if (!r.changes) throw new NotFound();
  return { ok: true };
};

const routes: Route[] = ([
  // antennas, memories, sweeps and tests first: their paths would otherwise look like rig ids to nobody, but keep it obvious
  { method: 'GET', path: '/api/rigs/antennas', handle: (c) => listAntennas(c.log) },
  { method: 'POST', path: '/api/rigs/antennas', handle: async (c) => saveAntenna(c.log, obj(await parseJsonBody(c))) },
  { method: 'PUT', path: R('/antennas/(?<id>\\d+)'), handle: async (c) => saveAntenna(c.log, obj(await parseJsonBody(c)), idOf(c)) },
  { method: 'DELETE', path: R('/antennas/(?<id>\\d+)'), handle: del('rigs_antennas') },
  { method: 'POST', path: R('/antennas/(?<id>\\d+)/sweeps'), handle: async (c) => {
    const b = await c.body();
    const text = typeof b === 'string' ? b : str(obj(b).s1p, 2_000_000);
    const q = c.url.searchParams;
    return addSweep(c.log, idOf(c), text, { name: q.get('name') ?? undefined, label: q.get('label') ?? undefined, taken: q.get('taken') ?? undefined });
  } },
  { method: 'GET', path: '/api/rigs/sweeps', handle: (c) => listSweeps(c.log, Number(c.url.searchParams.get('antenna')) || undefined) },
  { method: 'GET', path: R('/sweeps/(?<id>\\d+)\\.s1p'), handle: (c) => {
    const s = c.log.db.prepare('SELECT raw FROM rigs_sweeps WHERE id = ?').get(idOf(c)) as { raw: string } | undefined;
    if (!s) throw new NotFound();
    return new Reply(200, s.raw, 'text/plain');
  } },
  { method: 'DELETE', path: R('/sweeps/(?<id>\\d+)'), handle: del('rigs_sweeps') },

  { method: 'GET', path: '/api/rigs/memories', handle: (c) => listMemories(c.log) },
  { method: 'POST', path: '/api/rigs/memories', handle: async (c) => saveMemory(c.log, obj(await parseJsonBody(c))) },
  { method: 'PUT', path: R('/memories/(?<id>\\d+)'), handle: async (c) => saveMemory(c.log, obj(await parseJsonBody(c)), idOf(c)) },
  { method: 'DELETE', path: R('/memories/(?<id>\\d+)'), handle: del('rigs_memories') },
  { method: 'POST', path: R('/memories/(?<id>\\d+)/radios'), handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    const rig = num(b.rig);
    if (rig === null) throw new Bad('rig is required');
    if (b.vbank !== undefined && b.vbank !== null && b.vbank !== '') return assignToVBank(c.log, idOf(c), rig, str(b.vbank, 40), { makeRoom: b.makeRoom === true, name: 'name' in b ? nameText(b.name, 64) : undefined, settings: b.settings });
    return assignSlot(c.log, idOf(c), rig, channelArg(c.log, rig, b.channel), { name: 'name' in b ? nameText(b.name, 64) : undefined, settings: b.settings });
  } },
  { method: 'GET', path: R('/memories/(?<id>\\d+)/vbanks'), handle: (c) => vbankChoices(c.log, idOf(c), c.url.searchParams.get('name') ?? '') },
  { method: 'PUT', path: R('/memories/(?<id>\\d+)/radios/(?<rig>\\d+)'), handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    const rig = idOf(c, 'rig');
    if (!c.log.db.prepare('SELECT 1 FROM rigs_memory_slots WHERE memory_id = ? AND rig_id = ?').get(idOf(c), rig)) throw new NotFound();
    return assignSlot(c.log, idOf(c), rig, channelArg(c.log, rig, b.channel), { name: 'name' in b ? nameText(b.name, 64) : undefined, settings: b.settings });
  } },
  { method: 'PUT', path: R('/memories/(?<id>\\d+)/verified'), handle: async (c) => setVerified(c.log, idOf(c), obj(await parseJsonBody(c))) },
  { method: 'DELETE', path: R('/memories/(?<id>\\d+)/radios/(?<rig>\\d+)'), handle: (c) => {
    c.log.db.prepare('DELETE FROM rigs_memory_slots WHERE memory_id = ? AND rig_id = ?').run(idOf(c), idOf(c, 'rig'));
    return { ok: true };
  } },
  { method: 'POST', path: '/api/rigs/memories/plan', handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    const rig = num(b.rig);
    if (rig === null) throw new Bad('rig is required');
    return planGroup(c.log, rig, str(b.group, 60));
  } },
  { method: 'POST', path: '/api/rigs/memories/import', handle: async (c) => {
    const b = await c.body();
    const q = c.url.searchParams;
    const text = typeof b === 'string' ? b : str(obj(b).csv, 5_000_000);
    const rig = q.get('rig');
    if (rig && !(Number(rig) > 0)) throw new Bad(`no rig ${rig}`);
    return importChirp(c.log, text, { group: q.get('group') ?? undefined, rig: rig ? Number(rig) : undefined });
  } },
  { method: 'GET', path: '/api/rigs/memories.csv', handle: (c) => {
    const q = c.url.searchParams;
    const rig = Number(q.get('rig')) || undefined;
    const name = rig ? (getRig(c.log, rig)?.name ?? 'radio').replace(/[^\w.-]+/g, '-') : 'w1giv-memories';
    c.res.setHeader('Content-Disposition', `attachment; filename="${name}.csv"`);
    return new Reply(200, exportChirp(c.log, { rig, group: q.get('group') ?? undefined }), 'text/csv');
  } },

  { method: 'GET', path: '/api/rigs/vbanks', handle: (c) => listVBanks(c.log, Number(c.url.searchParams.get('rig')) || undefined) },
  { method: 'PUT', path: R('/vbanks/(?<id>\\d+)'), handle: async (c) => saveVBank(c.log, obj(await parseJsonBody(c)), { id: idOf(c) }) },
  { method: 'DELETE', path: R('/vbanks/(?<id>\\d+)'), handle: (c) => deleteVBank(c.log, idOf(c)) },
  { method: 'POST', path: R('/vbanks/(?<id>\\d+)/order'), handle: async (c) => reorderVBank(c.log, idOf(c), obj(await parseJsonBody(c)).ids) },
  { method: 'POST', path: R('/(?<id>\\d+)/vbanks'), handle: async (c) => saveVBank(c.log, obj(await parseJsonBody(c)), { rig: idOf(c) }) },
  { method: 'POST', path: R('/(?<id>\\d+)/vbanks/seed'), handle: (c) => seedVBanks(c.log, idOf(c)) },
  { method: 'POST', path: R('/(?<id>\\d+)/vbanks/layout'), handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    return layoutVBanks(c.log, idOf(c), { spare: b.spare === undefined ? undefined : Number(b.spare), apply: b.apply === true });
  } },
  { method: 'GET', path: '/api/rigs', handle: (c) => listRigs(c.log) },
  { method: 'POST', path: '/api/rigs', handle: async (c) => saveRig(c.log, obj(await parseJsonBody(c)), undefined, { checkAddress: true }) },
  { method: 'POST', path: '/api/rigs/import', handle: async (c) => importInventory(c.log, await parseJsonBody(c), { checkAddress: true }) },
  { method: 'GET', path: '/api/rigs/active', handle: (c) => getRig(c.log, resolveId(c.log, 'active')) },
  { method: 'GET', path: '/api/rigs/stream', handle: (c) => streamAll(c, c.log) },
  { method: 'GET', path: R('/(?<id>\\d+)'), handle: (c) => getRig(c.log, resolveId(c.log, c.params.id!)) },
  { method: 'PUT', path: R('/(?<id>\\d+)'), handle: async (c) => saveRig(c.log, obj(await parseJsonBody(c)), idOf(c), { checkAddress: true }) },
  { method: 'DELETE', path: R('/(?<id>\\d+)'), handle: (c) => { const r = del('rigs_rigs')(c); watchers.get(c.log)?.get(idOf(c))?.stop(); return r; } },
  { method: 'POST', path: R('/(?<id>\\d+)/activate'), handle: (c) => { activate(c.log, idOf(c)); return getRig(c.log, idOf(c)); } },
  { method: 'GET', path: R('/(?<id>\\d+|active)/state'), handle: async (c) => rigState(c.log, resolveId(c.log, c.params.id!)) },
  { method: 'GET', path: R('/(?<id>\\d+|active)/stream'), handle: (c) => {
    if (c.params.id !== 'active') resolveId(c.log, c.params.id!);
    streamOne(c, c.log, c.params.id!);
  } },
  { method: 'POST', path: R('/(?<id>\\d+|active)/morse'), handle: async (c) => sendMorse(c.log, resolveId(c.log, c.params.id!), obj(await parseJsonBody(c)), c.cfg) },
  { method: 'POST', path: R('/(?<id>\\d+|active)/set'), handle: async (c) => setRigWhenClear(c.log, resolveId(c.log, c.params.id!), obj(await parseJsonBody(c))) },
  { method: 'POST', path: R('/(?<id>\\d+|active)/memory'), handle: async (c) => tuneMemory(c.log, resolveId(c.log, c.params.id!), obj(await parseJsonBody(c))) },
] as Route[]).map((r) => ({ ...r, handle: wrap(r.handle) }));

export const rigs: Feature = {
  name: 'rigs',
  schema: SCHEMA + VBANK_SCHEMA,
  routes,
  start: (_cfg, log) => () => stopWatchers(log),
};
