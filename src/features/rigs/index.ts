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
//   POST   /api/rigs/memories/:id/radios     { rig, channel? } put the entry in a radio's channel plan
//   DELETE /api/rigs/memories/:id/radios/:rig
//   POST   /api/rigs/memories/import         CHIRP CSV body (?group= ?rig=)
//   GET    /api/rigs/memories.csv            CHIRP CSV export (?rig= for one radio's channel plan, ?group=)
//   GET    /api/rigs/sweeps?antenna=         NanoVNA sweeps; POST /api/rigs/antennas/:id/sweeps (.s1p body, ?name=)
//   GET    /api/rigs/sweeps/:id.s1p, DELETE /api/rigs/sweeps/:id
//   GET    /api/rigs/abtests, POST, DELETE /api/rigs/abtests/:id, GET /api/rigs/abtests/:id/result (wspr.live)
import { check60, is60m, RULE_60, spanOf, where60 } from '../../rules60.js';
import type { Feature, Route, Ctx } from '../types.js';
import { Reply } from '../types.js';
import type { Log } from '../../db.js';
import type { Config } from '../../config.js';
import { RigWatcher, RigctldClient, RigctldError, first, parseAddress, type Reply as RigReply, type RigState, type RigTarget } from './rigctld.js';
import { parseChirp, writeChirp, type MemoryInput } from './chirp.js';
import { bandFromFreq } from '../../qso.js';
import { WSPR_BANDS, abStats, fetchWsprSpots, parseS1p, type AbMethod, type AbResult } from './lab.js';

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
  preset: { antennaId: number | null; antenna: string | null; power: number | null };
  qsos: { count: number; last: string | null };
}

class Bad extends Error {}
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
/** Frequencies arrive in Hz; a number under 100000 is taken as MHz (146.52). */
const hz = (v: unknown, what: string): number => {
  const n = num(v);
  if (n === null || n <= 0) throw new Bad(`${what} is required`);
  return Math.round(n < 1e5 ? n * 1e6 : n);
};

interface RigRow {
  id: number; name: string; maker: string; model: string; kind: string; bands: string; modes: string; max_power: number | null;
  control: string; rigctld: string; hamlib_model: number | null; civ: string; notes: string; channels: number | null; active: number;
  sort: number; preset_antenna: number | null; preset_power: number | null; antenna_name?: string | null;
}

/** Why a rigctld address may not be saved, or null when it is fine. The server connects to whatever is saved here, so
 * only shack LAN addresses are allowed: never loopback, the docker networks, link-local or "any" (0.0.0.0). */
export function rigAddressError(a: string): string | null {
  const s = a.trim();
  const v6 = s.match(/^\[([^\]]+)\]:(\d+)$/);
  const v4 = s.match(/^([^:\s\[\]]+):(\d+)$/);
  const m = v6 ?? v4;
  if (!m) return 'rigctld address must be host:port, like pi.lan:4532';
  const host = m[1]!.toLowerCase(), port = Number(m[2]);
  if (!(Number.isInteger(port) && port >= 1 && port <= 65535)) return 'the rigctld port must be 1 to 65535';
  const lan = 'use the shack Pi\'s LAN address (10.x, 192.168.x, or a .lan / .local name)';
  if (v6) {
    if (host === '::1' || host === '::' || /^fe[89ab]/.test(host) || host.startsWith('::ffff:')) return `${host} is not a LAN address: ${lan}`;
    if (/^f[cd][0-9a-f]{2}:/.test(host)) return null; // unique local (fc00::/7)
    return `${host} is not a LAN address: ${lan}`;
  }
  const ip = host.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (ip) {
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
  if (/^[a-z0-9-]+(\.[a-z0-9-]+)*\.(lan|local)$/.test(host)) return null;
  return `${host} is not a LAN name: ${lan}`;
}

function rigFields(b: Record<string, unknown>, base?: RigRow, opts: { checkAddress?: boolean } = {}) {
  const has = (k: string) => k in b;
  const preset = obj(b.preset);
  const name = has('name') ? str(b.name, 120) : base?.name ?? '';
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
    sort: has('sort') ? Math.trunc(num(b.sort) ?? 0) : base?.sort ?? 0,
    preset_antenna: 'antennaId' in preset ? num(preset.antennaId) : base?.preset_antenna ?? null,
    preset_power: 'power' in preset ? num(preset.power) : base?.preset_power ?? null,
  };
}

// ---------- store ----------

function rigRows(log: Log, where = '', ...args: (string | number)[]): RigRow[] {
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
    channels: r.channels, active: r.active === 1, sort: r.sort,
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
  const base = id === undefined ? undefined : rigRows(log, 'WHERE r.id = ?', id)[0];
  if (id !== undefined && !base) throw new NotFound();
  const f = rigFields(b, base, opts);
  checkAntenna(log, f.preset_antenna);
  const t = now();
  let rid = id;
  if (base) {
    log.db.prepare(`UPDATE rigs_rigs SET name=?, maker=?, model=?, kind=?, bands=?, modes=?, max_power=?, control=?, rigctld=?, hamlib_model=?,
      civ=?, notes=?, channels=?, sort=?, preset_antenna=?, preset_power=?, updated_at=? WHERE id=?`)
      .run(f.name, f.maker, f.model, f.kind, f.bands, f.modes, f.max_power, f.control, f.rigctld, f.hamlib_model, f.civ, f.notes,
        f.channels, f.sort, f.preset_antenna, f.preset_power, t, id!);
  } else {
    const sort = 'sort' in b ? f.sort : ((log.db.prepare('SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_rigs').get() as { s: number }).s);
    rid = Number(log.db.prepare(`INSERT INTO rigs_rigs (name, maker, model, kind, bands, modes, max_power, control, rigctld, hamlib_model, civ, notes,
      channels, sort, preset_antenna, preset_power, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`)
      .run(f.name, f.maker, f.model, f.kind, f.bands, f.modes, f.max_power, f.control, f.rigctld, f.hamlib_model, f.civ, f.notes,
        f.channels, sort, f.preset_antenna, f.preset_power, t, t).lastInsertRowid);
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
  } catch (e) { log.db.exec('ROLLBACK TO rigs_activate; RELEASE rigs_activate'); throw e; }
}

class NotFound extends Error { constructor() { super('not found'); } }

interface AntRow { id: number; name: string; type: string; bands: string; status: string; notes: string; sort: number; sweeps?: number }
const antJson = (a: AntRow) => ({ id: a.id, name: a.name, type: a.type, bands: JSON.parse(a.bands) as string[], status: a.status, notes: a.notes, sort: a.sort, sweeps: a.sweeps ?? 0 });
export function listAntennas(log: Log) {
  return (log.db.prepare(`SELECT a.*, (SELECT COUNT(*) FROM rigs_sweeps s WHERE s.antenna_id = a.id) AS sweeps FROM rigs_antennas a ORDER BY a.sort, a.id`)
    .all() as unknown as AntRow[]).map(antJson);
}
export function saveAntenna(log: Log, b: Record<string, unknown>, id?: number) {
  const base = id === undefined ? undefined : log.db.prepare('SELECT * FROM rigs_antennas WHERE id = ?').get(id) as unknown as AntRow | undefined;
  if (id !== undefined && !base) throw new NotFound();
  const has = (k: string) => k in b;
  const name = has('name') ? str(b.name, 120) : base?.name ?? '';
  if (!name) throw new Bad('name is required');
  const type = has('type') ? str(b.type, 120) : base?.type ?? '';
  const bands = JSON.stringify(has('bands') ? list(b.bands) : JSON.parse(base?.bands ?? '[]'));
  const status = has('status') ? oneOf(b.status, ANT_STATUS, 'up', 'status') : base?.status ?? 'up';
  const notes = has('notes') ? str(b.notes, 4000) : base?.notes ?? '';
  const t = now();
  if (base) {
    const sort = has('sort') ? Math.trunc(num(b.sort) ?? 0) : base.sort;
    log.db.prepare('UPDATE rigs_antennas SET name=?, type=?, bands=?, status=?, notes=?, sort=?, updated_at=? WHERE id=?').run(name, type, bands, status, notes, sort, t, id!);
  } else {
    const sort = has('sort') ? Math.trunc(num(b.sort) ?? 0) : (log.db.prepare('SELECT COALESCE(MAX(sort), 0) + 1 AS s FROM rigs_antennas').get() as { s: number }).s;
    id = Number(log.db.prepare('INSERT INTO rigs_antennas (name, type, bands, status, notes, sort, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)')
      .run(name, type, bands, status, notes, sort, t, t).lastInsertRowid);
  }
  return listAntennas(log).find((a) => a.id === id)!;
}

interface MemRow { id: number; name: string; freq_hz: number; mode: string; offset_hz: number; tone_mode: string; tone: number | null; grp: string; notes: string }
export interface MemoryJson extends MemoryInput { id: number; radios: { rig: number; channel: number }[] }
export function listMemories(log: Log): MemoryJson[] {
  const slots = log.db.prepare('SELECT memory_id, rig_id, channel FROM rigs_memory_slots ORDER BY rig_id, channel').all() as { memory_id: number; rig_id: number; channel: number }[];
  const by = new Map<number, { rig: number; channel: number }[]>();
  for (const s of slots) by.set(s.memory_id, [...(by.get(s.memory_id) ?? []), { rig: s.rig_id, channel: s.channel }]);
  return (log.db.prepare('SELECT * FROM rigs_memories ORDER BY grp, freq_hz, id').all() as unknown as MemRow[]).map((m) => ({
    id: m.id, name: m.name, freq: m.freq_hz, mode: m.mode, offset: m.offset_hz, toneMode: m.tone_mode, tone: m.tone, group: m.grp, notes: m.notes,
    radios: by.get(m.id) ?? [],
  }));
}
function memFields(b: Record<string, unknown>, base?: MemRow): MemoryInput {
  const has = (k: string) => k in b;
  const name = has('name') ? str(b.name, 120) : base?.name ?? '';
  if (!name) throw new Bad('name is required');
  const tone = has('tone') ? num(b.tone) : base?.tone ?? null;
  let toneMode = has('toneMode') ? str(b.toneMode, 10) : base?.tone_mode ?? '';
  if (toneMode && toneMode !== 'Tone' && toneMode !== 'TSQL') throw new Bad('toneMode must be "", "Tone" or "TSQL"');
  if (tone && !toneMode) toneMode = 'Tone';
  const offset = has('offset') ? num(b.offset) ?? 0 : base?.offset_hz ?? 0;
  return {
    name, freq: has('freq') ? hz(b.freq, 'freq') : base?.freq_hz ?? hz(undefined, 'freq'),
    mode: (has('mode') ? str(b.mode, 12) : base?.mode ?? 'FM').toUpperCase() || 'FM',
    // Offsets under 1000 are MHz (+0.6), like frequencies.
    offset: Math.round(Math.abs(offset) < 1000 ? offset * 1e6 : offset),
    toneMode: tone ? toneMode : '', tone: tone || null,
    group: has('group') ? str(b.group, 60) : base?.grp ?? '',
    notes: has('notes') ? str(b.notes, 2000) : base?.notes ?? '',
  };
}
export function saveMemory(log: Log, b: Record<string, unknown>, id?: number): MemoryJson {
  const base = id === undefined ? undefined : log.db.prepare('SELECT * FROM rigs_memories WHERE id = ?').get(id) as unknown as MemRow | undefined;
  if (id !== undefined && !base) throw new NotFound();
  const m = memFields(b, base);
  const t = now();
  if (base) {
    log.db.prepare('UPDATE rigs_memories SET name=?, freq_hz=?, mode=?, offset_hz=?, tone_mode=?, tone=?, grp=?, notes=?, updated_at=? WHERE id=?')
      .run(m.name, m.freq, m.mode, m.offset, m.toneMode, m.tone, m.group, m.notes, t, id!);
  } else {
    id = insertMemory(log, m);
  }
  return listMemories(log).find((x) => x.id === id)!;
}
function insertMemory(log: Log, m: MemoryInput): number {
  const t = now();
  return Number(log.db.prepare('INSERT INTO rigs_memories (name, freq_hz, mode, offset_hz, tone_mode, tone, grp, notes, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?)')
    .run(m.name, m.freq, m.mode, m.offset, m.toneMode, m.tone, m.group, m.notes, t, t).lastInsertRowid);
}
export function assignSlot(log: Log, memoryId: number, rigId: number, channel?: number | null): { rig: number; channel: number } {
  if (!log.db.prepare('SELECT 1 FROM rigs_memories WHERE id = ?').get(memoryId)) throw new NotFound();
  const rig = log.db.prepare('SELECT channels FROM rigs_rigs WHERE id = ?').get(rigId) as { channels: number | null } | undefined;
  if (!rig) throw new Bad(`no rig ${rigId}`);
  const have = log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').get(rigId, memoryId) as { channel: number } | undefined;
  if (have && (channel === undefined || channel === null || channel === have.channel)) return { rig: rigId, channel: have.channel };
  const taken = new Set((log.db.prepare('SELECT channel FROM rigs_memory_slots WHERE rig_id = ?').all(rigId) as { channel: number }[]).map((r) => r.channel));
  let ch = channel ?? 1;
  if (channel === undefined || channel === null) while (taken.has(ch)) ch++;
  else if (!Number.isInteger(ch) || ch < 1) throw new Bad(`channel ${ch} is not a channel number: channels start at 1`);
  else if (taken.has(ch)) throw new Bad(`channel ${ch} is already used on that radio`);
  if (!(ch >= 1) || (rig.channels && ch > rig.channels)) throw new Bad(`channel ${ch} is outside the radio's ${rig.channels} channels`);
  log.db.prepare('DELETE FROM rigs_memory_slots WHERE rig_id = ? AND memory_id = ?').run(rigId, memoryId);
  log.db.prepare('INSERT INTO rigs_memory_slots (memory_id, rig_id, channel) VALUES (?, ?, ?)').run(memoryId, rigId, ch);
  return { rig: rigId, channel: ch };
}

/** Import a CHIRP CSV. With a rig, each row keeps its CSV Location as the channel when that is a free channel on the
 * radio (1 and up); rows whose Location cannot be used get the next free channel and are listed in `moved`. */
export function importChirp(log: Log, text: string, opts: { group?: string; rig?: number } = {}) {
  const rejected: string[] = [];
  const got = parseChirp(text, rejected);
  const existing = new Set((log.db.prepare('SELECT name, freq_hz FROM rigs_memories').all() as { name: string; freq_hz: number }[]).map((r) => `${r.name.toUpperCase()}|${r.freq_hz}`));
  let added = 0, skipped = 0;
  const placed: { id: number; m: MemoryInput }[] = [];
  for (const m of got) {
    const key = `${m.name.toUpperCase()}|${m.freq}`;
    if (existing.has(key)) { skipped++; continue; }
    existing.add(key);
    const { location: _loc, ...row } = m;
    placed.push({ id: insertMemory(log, { ...row, group: opts.group || m.group }), m });
    added++;
  }
  const moved: { name: string; location: number | null; channel: number }[] = [];
  if (opts.rig) {
    // Rows with a usable Location first, so a row without one cannot take a channel another row asked for
    const later: typeof placed = [];
    for (const p of placed) {
      const loc = p.m.location;
      if (loc !== undefined && loc >= 1) { try { assignSlot(log, p.id, opts.rig, loc); continue; } catch (e) { if (!(e instanceof Bad)) throw e; } }
      later.push(p);
    }
    for (const p of later) {
      const s = assignSlot(log, p.id, opts.rig);
      moved.push({ name: p.m.name, location: p.m.location ?? null, channel: s.channel });
    }
  }
  return { rows: got.length, added, skipped, rejected, moved };
}

export function exportChirp(log: Log, opts: { rig?: number; group?: string } = {}): string {
  let mems = listMemories(log);
  if (opts.group) mems = mems.filter((m) => m.group === opts.group);
  if (opts.rig) {
    const rows = mems.flatMap((m) => m.radios.filter((r) => r.rig === opts.rig).map((r) => ({ ...m, location: r.channel })));
    return writeChirp(rows.sort((a, b) => a.location - b.location));
  }
  return writeChirp(mems.map((m, i) => ({ ...m, location: i + 1 })));
}

/** Seed or update the inventory from JSON: a list of rigs, or { antennas, rigs, memories }. Upserts by name. */
export function importInventory(log: Log, body: unknown, opts: { checkAddress?: boolean } = {}) {
  const doc = Array.isArray(body) ? { rigs: body } : obj(body);
  const out = { antennas: { added: 0, updated: 0 }, rigs: { added: 0, updated: 0 }, memories: { added: 0, skipped: 0 } };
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
      const hit = log.db.prepare('SELECT id FROM rigs_antennas WHERE LOWER(name) = LOWER(?)').get(str(a.name)) as { id: number } | undefined;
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
      const hit = log.db.prepare('SELECT id FROM rigs_rigs WHERE LOWER(name) = LOWER(?)').get(str(r.name)) as { id: number } | undefined;
      saveRig(log, b, hit?.id, opts);
      out.rigs[hit ? 'updated' : 'added']++;
    }
    for (const m of mems) {
      const f = memFields(m);
      if (log.db.prepare('SELECT 1 FROM rigs_memories WHERE LOWER(name) = LOWER(?) AND freq_hz = ?').get(f.name, f.freq)) { out.memories.skipped++; continue; }
      insertMemory(log, f);
      out.memories.added++;
    }
    log.db.exec('COMMIT');
  } catch (e) { log.db.exec('ROLLBACK'); throw e; }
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
  const taken = opts.taken && /^\d{4}-\d{2}-\d{2}/.test(opts.taken) ? opts.taken : now();
  const label = str(opts.label, 60) || new Date(taken).toLocaleDateString('en-US', { month: 'short', day: '2-digit', timeZone: 'UTC' });
  const id = Number(log.db.prepare('INSERT INTO rigs_sweeps (antenna_id, taken, label, filename, points, raw, created_at) VALUES (?,?,?,?,?,?,?)')
    .run(antenna, taken, label, str(opts.name, 200), JSON.stringify(points), text.slice(0, 2_000_000), now()).lastInsertRowid);
  return listSweeps(log, antenna).find((s) => s.id === id)!;
}

interface AbRow { id: number; a: number; b: number; band: string; method: AbMethod; start: string; days: number; callsign: string; result: string | null; result_at: string | null; error: string | null }
const abJson = (t: AbRow) => ({ id: t.id, a: t.a, b: t.b, band: t.band, method: t.method, start: t.start, days: t.days, callsign: t.callsign });

/** The callsign whose WSPR spots count: RIGS_WSPR_CALL, else the live (non-archive) station's call. */
export function wsprCall(cfg: Config): string {
  return (process.env.RIGS_WSPR_CALL || cfg.stations.find((s) => !s.archive)?.callsign || '').trim().toUpperCase();
}

const WSPR_CACHE_MS = 10 * 60_000;
const inflight = new Map<number, Promise<unknown>>();

/** A/B result from wspr.live, cached in the row: refreshed at most every 10 minutes while the test runs, then final. */
export async function abResult(log: Log, id: number, fetchFn: typeof fetch = fetch) {
  const t = log.db.prepare('SELECT * FROM rigs_abtests WHERE id = ?').get(id) as unknown as AbRow | undefined;
  if (!t) throw new NotFound();
  const start = new Date(t.start), end = new Date(start.getTime() + t.days * 86_400_000);
  const n = Date.now();
  const day = Math.min(t.days, Math.max(0, Math.floor((n - start.getTime()) / 86_400_000) + 1));
  const finished = n >= end.getTime();
  const fresh = t.result_at && (finished ? Date.parse(t.result_at) >= end.getTime() : n - Date.parse(t.result_at) < WSPR_CACHE_MS);
  const out = (r: AbRow) => ({ test: abJson(r), day, finished, fetchedAt: r.result_at, error: r.error ?? undefined, result: r.result ? JSON.parse(r.result) as AbResult : null });
  if (fresh || n < start.getTime()) return out(t);
  if (!inflight.has(id)) {
    inflight.set(id, (async () => {
      try {
        const spots = await fetchWsprSpots(t.callsign, WSPR_BANDS[t.band] ?? 14, start, new Date(Math.min(n, end.getTime())), fetchFn);
        const r = abStats(spots, { start: t.start, days: t.days, method: t.method });
        log.db.prepare('UPDATE rigs_abtests SET result = ?, result_at = ?, error = NULL WHERE id = ?').run(JSON.stringify(r), now(), id);
      } catch (e) {
        log.db.prepare('UPDATE rigs_abtests SET error = ?, result_at = ? WHERE id = ?').run(`wspr.live: ${(e as Error).message}`, now(), id);
      }
    })().finally(() => inflight.delete(id)));
  }
  await inflight.get(id);
  return out(log.db.prepare('SELECT * FROM rigs_abtests WHERE id = ?').get(id) as unknown as AbRow);
}

// ---------- live state ----------

const envMs = (k: string, d: number, min: number) => Math.max(min, Number(process.env[k]) || d);
const watchers = new WeakMap<Log, Map<number, RigWatcher>>();

export function target(log: Log, id: number): RigTarget | null {
  const r = log.db.prepare('SELECT id, rigctld, max_power, control FROM rigs_rigs WHERE id = ?').get(id) as { id: number; rigctld: string; max_power: number | null; control: string } | undefined;
  return r ? { id: r.id, address: r.rigctld, maxPower: r.max_power, control: r.control } : null;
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

/** Take the rig for `owner` ("the scanner"); throws RigBusy if someone else has it. The returned release is idempotent. */
export function acquireRig(log: Log, rigId: number, owner: string): () => void {
  const m = leaseMap(log);
  const cur = m.get(rigId);
  if (cur) throw new RigBusy(cur.owner);
  const token = Symbol(owner);
  m.set(rigId, { owner, token });
  return () => { if (m.get(rigId)?.token === token) m.delete(rigId); };
}

/** The commands a job needs; tests pass a fake. */
export interface CommandLink { command: (cmd: string) => Promise<RigReply> }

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

function checkBusy(log: Log, id: number): void {
  const h = rigHolder(log, id);
  if (h) throw new RigBusy(h);
}

export async function setRig(log: Log, id: number, b: Record<string, unknown>): Promise<RigState> {
  const t = target(log, id);
  if (!t) throw new NotFound();
  if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
  if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  const freq = b.freq === undefined ? undefined : hz(b.freq, 'freq');
  if (freq !== undefined && !(freq >= FREQ_MIN && freq <= FREQ_MAX)) throw new Bad(`frequency ${freq} Hz is outside 100 kHz to 10 GHz`);
  const mode = b.mode === undefined ? undefined : str(b.mode, 10).toUpperCase();
  // Power in watts, as a share of the rig's max power (hamlib RFPOWER 0..1). Rigs like the IC-7100 scale that share
  // to each band's own maximum, so on 2 m and 70 cm the watts are the HF figure scaled down; the page says so.
  let level: number | undefined;
  if (b.power !== undefined) {
    const w = num(b.power);
    if (!t.maxPower) throw new Bad("set this rig's max power first, so watts can be turned into its power level");
    if (w === null || !(w >= 1 && w <= t.maxPower)) throw new Bad(`power must be 1 to ${t.maxPower} W`);
    level = Math.round((w / t.maxPower) * 1000) / 1000;
  }
  if (freq === undefined && mode === undefined && level === undefined) throw new Bad('send freq, mode and/or power');
  if (mode !== undefined && !MODE_RE.test(mode)) throw new Bad(`not a hamlib mode: ${mode}`);
  const pb = b.passband === undefined ? 0 : num(b.passband) ?? 0;
  if (!(Number.isInteger(pb) && pb >= 0 && pb <= PASSBAND_MAX)) throw new Bad(`passband must be 0 to ${PASSBAND_MAX} Hz (0 = the rig's default)`);
  checkBusy(log, id);
  const w = watcher(log, id);
  // US 60 m rules (src/rules60.ts): refuse a frequency, mode or power the rules do not allow, and when tuning into
  // 60 m above its power limit, lower the power first, so the radio is never there set too high.
  let notice: string | undefined;
  const now = await w.touch();
  const f = freq ?? now.freq, m = mode ?? now.mode;
  if (f !== undefined && m !== undefined && is60m(f)) {
    const sp = spanOf(f, m);
    const why = sp ? check60(sp[0], sp[1], m, null) : `${m} is not allowed on 60 m (${RULE_60}).`;
    if (why) throw new Bad(why);
    const lim = where60(sp![0], sp![1])!.maxW;
    const asked = b.power === undefined ? null : num(b.power);
    if (asked !== null && asked > lim + 0.05) throw new Bad(`${asked} W is over the 60 m limit of ${lim} W from the radio here (${RULE_60}).`);
    if (asked === null && (now.power === undefined || now.power > lim + 0.05) && t.maxPower) {
      level = Math.floor((lim / t.maxPower) * 1000) / 1000;
      notice = `Power set to ${lim} W: the 60 m limit here.`;
    }
  }
  const c = await w.link();
  if (level !== undefined) await c.command(`L RFPOWER ${level.toFixed(3)}`);
  if (freq !== undefined) await c.command(`F ${freq}`);
  if (mode !== undefined) await c.command(`M ${mode} ${pb}`);
  await w.poll();
  const out = await w.touch();
  return notice ? { ...out, notice } : out;
}

const morseBusy = new WeakMap<Log, Set<number>>();

/** Key CW through the radio's own keyer (hamlib send_morse), or stop sending. Text: letters, digits, / ? . , = and spaces. */
export async function sendMorse(log: Log, id: number, b: Record<string, unknown>): Promise<{ sent: string } | { stopped: true }> {
  const t = target(log, id);
  if (!t) throw new NotFound();
  if (t.control !== 'rigctld') throw new Bad('this rig is not computer controlled');
  if (!parseAddress(t.address)) throw new Bad('set the rigctld address (the shack Pi) for this rig first');
  const c = await watcher(log, id).link();
  // Stopping a transmission is always allowed, whoever holds the rig
  if (b.stop === true) { await c.command('\\stop_morse'); return { stopped: true }; }
  const text = str(b.text, 200).toUpperCase().replace(/\s+/g, ' ').trim();
  if (!text) throw new Bad('send text');
  if (!/^[A-Z0-9/?.,= ]+$/.test(text)) throw new Bad('CW text may only hold letters, digits, spaces and / ? . , =');
  checkBusy(log, id);
  let busy = morseBusy.get(log);
  if (!busy) { busy = new Set(); morseBusy.set(log, busy); }
  if (busy.has(id)) throw new RigBusy('another morse send');
  busy.add(id);
  try {
    // Key only inside an amateur band, and only in CW: anything else would put a carrier where it does not belong
    const f = Math.round(Number(first(await c.command('f'))));
    if (!bandFromFreq(String(f / 1e6))) throw new Bad(`the rig is on ${(f / 1e6).toFixed(4)} MHz, outside the amateur bands: tune into a band before sending CW`);
    const m = await c.command('m');
    const mode = (m.values.Mode ?? m.lines[0] ?? '').trim().toUpperCase();
    if (mode !== 'CW' && mode !== 'CWR') throw new Bad(`the rig is in ${mode || 'an unknown mode'}, not CW: switch it to CW before sending`);
    await c.command(`b ${text}`);
  } finally { busy.delete(id); }
  return { sent: text };
}

// ---------- routes ----------

const R = (s: string) => new RegExp(`^/api/rigs${s}$`);

function wrap(fn: (ctx: Ctx) => unknown): (ctx: Ctx) => Promise<unknown> {
  return async (ctx) => {
    try { return await fn(ctx); } catch (e) {
      if (e instanceof Bad) return new Reply(400, { error: e.message });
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
  { method: 'GET', path: '/api/rigs/abtests', handle: (c) => ({
    callsign: wsprCall(c.cfg),
    tests: (c.log.db.prepare('SELECT * FROM rigs_abtests ORDER BY start DESC, id DESC').all() as unknown as AbRow[]).map(abJson),
  }) },
  { method: 'POST', path: '/api/rigs/abtests', handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    const a = num(b.a), bb = num(b.b);
    if (a === null || bb === null || a === bb) throw new Bad('pick two different antennas (a, b)');
    checkAntenna(c.log, a); checkAntenna(c.log, bb);
    const band = str(b.band, 10).toUpperCase().replace(/^(\d+)\s*M$/, '$1 M');
    if (!(band in WSPR_BANDS)) throw new Bad(`band must be one of ${Object.keys(WSPR_BANDS).join(', ')}`);
    const method = oneOf(b.method, ['sequential', 'alternating'] as const, 'sequential', 'method');
    const days = Math.trunc(num(b.days) ?? 7);
    if (!(days >= 1 && days <= 60)) throw new Bad('days must be 1 to 60');
    const start = b.start ? new Date(String(b.start)) : (() => { const d = new Date(); d.setUTCMinutes(0, 0, 0); return d; })();
    if (Number.isNaN(start.getTime())) throw new Bad('start must be a date');
    const call = wsprCall(c.cfg);
    if (!call) throw new Bad('no callsign: set RIGS_WSPR_CALL or a live station');
    const id = Number(c.log.db.prepare('INSERT INTO rigs_abtests (a, b, band, method, start, days, callsign, created_at) VALUES (?,?,?,?,?,?,?,?)')
      .run(a, bb, band, method, start.toISOString(), days, call, now()).lastInsertRowid);
    return abJson(c.log.db.prepare('SELECT * FROM rigs_abtests WHERE id = ?').get(id) as unknown as AbRow);
  } },
  { method: 'DELETE', path: R('/abtests/(?<id>\\d+)'), handle: del('rigs_abtests') },
  { method: 'GET', path: R('/abtests/(?<id>\\d+)/result'), handle: (c) => abResult(c.log, idOf(c)) },

  { method: 'GET', path: '/api/rigs/memories', handle: (c) => listMemories(c.log) },
  { method: 'POST', path: '/api/rigs/memories', handle: async (c) => saveMemory(c.log, obj(await parseJsonBody(c))) },
  { method: 'PUT', path: R('/memories/(?<id>\\d+)'), handle: async (c) => saveMemory(c.log, obj(await parseJsonBody(c)), idOf(c)) },
  { method: 'DELETE', path: R('/memories/(?<id>\\d+)'), handle: del('rigs_memories') },
  { method: 'POST', path: R('/memories/(?<id>\\d+)/radios'), handle: async (c) => {
    const b = obj(await parseJsonBody(c));
    const rig = num(b.rig);
    if (rig === null) throw new Bad('rig is required');
    return assignSlot(c.log, idOf(c), rig, num(b.channel));
  } },
  { method: 'DELETE', path: R('/memories/(?<id>\\d+)/radios/(?<rig>\\d+)'), handle: (c) => {
    c.log.db.prepare('DELETE FROM rigs_memory_slots WHERE memory_id = ? AND rig_id = ?').run(idOf(c), idOf(c, 'rig'));
    return { ok: true };
  } },
  { method: 'POST', path: '/api/rigs/memories/import', handle: async (c) => {
    const b = await c.body();
    const q = c.url.searchParams;
    const text = typeof b === 'string' ? b : str(obj(b).csv, 5_000_000);
    return importChirp(c.log, text, { group: q.get('group') ?? undefined, rig: Number(q.get('rig')) || undefined });
  } },
  { method: 'GET', path: '/api/rigs/memories.csv', handle: (c) => {
    const q = c.url.searchParams;
    const rig = Number(q.get('rig')) || undefined;
    const name = rig ? (getRig(c.log, rig)?.name ?? 'radio').replace(/[^\w.-]+/g, '-') : 'w1giv-memories';
    c.res.setHeader('Content-Disposition', `attachment; filename="${name}.csv"`);
    return new Reply(200, exportChirp(c.log, { rig, group: q.get('group') ?? undefined }), 'text/csv');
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
  { method: 'POST', path: R('/(?<id>\\d+|active)/morse'), handle: async (c) => sendMorse(c.log, resolveId(c.log, c.params.id!), obj(await parseJsonBody(c))) },
  { method: 'POST', path: R('/(?<id>\\d+|active)/set'), handle: async (c) => setRig(c.log, resolveId(c.log, c.params.id!), obj(await parseJsonBody(c))) },
] as Route[]).map((r) => ({ ...r, handle: wrap(r.handle) }));

export const rigs: Feature = {
  name: 'rigs',
  schema: SCHEMA,
  routes,
  start: (_cfg, log) => () => stopWatchers(log),
};
