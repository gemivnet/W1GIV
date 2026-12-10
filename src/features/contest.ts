// Contest logging: a session per contest entry, QSOs that also go into the main log (tagged CONTEST_ID, so they
// upload to LoTW like any other), dupes, points, multipliers and rates worked out from the session's QSOs on every
// read (so an edit or a delete rescores everything), a band map from the live spots, and a Cabrillo export.
import type { Config, Station as StationProfile } from '../config.js';
import { Log } from '../db.js';
import { clock, contests } from '../extras.js';
import { bandFromFreq } from '../qso.js';
import { liveStation, newQsoProblems } from '../stations.js';
import { positionOf } from './profiles.js';
import { CONTESTS, CABRILLO_NAME, autoNames, contestDef, cabrilloName, defForTitle, famForTitle, sectionOfState, US_STATES, zoneHint, type ContestDef, type Fam, type Field, type Q, type Station } from './contest/defs.js';
import { resolveCall } from './dxcc.js';
import { currentSpots } from './spots.js';
import { Reply, type Ctx, type Feature } from './types.js';
import { kickQrz } from '../qrzlog/sync.js';

export interface Session {
  id: number; def: string; title: string; cabrillo: string; station: string; callsign: string;
  sent: Record<string, string>; category: Record<string, string>; startedAt: string; endedAt: string | null;
}
export interface ContestQso {
  id: number; n: number; ts: string; call: string; band: string; mode: string; fam: Fam; freq: number | null;
  sent: Record<string, string>; rcvd: Record<string, string>; points: number; mults: string[]; newMults: string[]; dupe: boolean; qsoId: number | null;
  /** Set when logging had something to say (a back-dated mobile QSO took the profile's grid). */
  note?: string;
}

interface SessionRow { id: number; def: string; title: string; cabrillo: string; station: string; callsign: string; sent: string; category: string; started_at: string; ended_at: string | null }
interface QsoRow { id: number; session: number; ts: string; call: string; band: string; mode: string; freq: number | null; sent: string; rcvd: string; qso_id: number | null; created_main: number }

class Bad extends Error {}

export const famOf = (mode: string): Fam => {
  const m = mode.toUpperCase();
  return m === 'CW' ? 'CW' : ['SSB', 'USB', 'LSB', 'AM', 'FM', 'PH', 'PHONE'].includes(m) ? 'PH' : 'DG';
};
const up = (s: unknown) => String(s ?? '').trim().toUpperCase();
const json = <T>(s: string): T => JSON.parse(s) as T;

const toSession = (r: SessionRow): Session => ({
  id: r.id, def: r.def, title: r.title, cabrillo: r.cabrillo, station: r.station, callsign: r.callsign,
  sent: json(r.sent), category: json(r.category), startedAt: r.started_at, endedAt: r.ended_at,
});

export function getSession(log: Log, id: number): Session | undefined {
  const r = log.db.prepare('SELECT * FROM contest_sessions WHERE id = ?').get(id) as unknown as SessionRow | undefined;
  return r && toSession(r);
}
export function listSessions(log: Log): (Session & { qsos: number })[] {
  return (log.db.prepare('SELECT s.*, (SELECT COUNT(*) FROM contest_qsos q WHERE q.session = s.id) AS n FROM contest_sessions s ORDER BY started_at DESC').all() as unknown as (SessionRow & { n: number })[])
    .map((r) => ({ ...toSession(r), qsos: r.n }));
}

const cleanFields = (fields: Field[], v: unknown): Record<string, string> => {
  const o = (v && typeof v === 'object' ? v : {}) as Record<string, unknown>;
  return Object.fromEntries(fields.map((fl) => [fl.key, up(o[fl.key]).slice(0, 20)]).filter(([, x]) => x !== ''));
};

export function createSession(cfg: Config, log: Log, b: Record<string, unknown>): Session {
  const d = contestDef(String(b.def ?? ''));
  if (!d) throw new Bad(`unknown contest: ${String(b.def)}; one of ${CONTESTS.map((c) => c.id).join(', ')}`);
  const st = liveStation(cfg.stations);
  if (!st) throw new Bad('no live station profile to log from');
  const fam = famOfCategory(b.category);
  const now = new Date().toISOString();
  const r = log.db.prepare(`INSERT INTO contest_sessions (def, title, cabrillo, station, callsign, sent, category, started_at, created_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(d.id, String(b.title ?? d.name).slice(0, 100), cabrilloName(d, fam, customName(b.cabrillo), clock()),
    st.id, st.callsign.toUpperCase(), JSON.stringify(cleanFields(d.sent.filter((x) => x.kind !== 'serial' && x.kind !== 'rst'), b.sent)),
    JSON.stringify(category(b.category)), now, now);
  return getSession(log, Number(r.lastInsertRowid))!;
}

const famOfCategory = (cat: unknown): Fam | 'MIXED' => {
  const m = up((cat as Record<string, unknown> | undefined)?.mode);
  return (['CW', 'PH', 'DG'].includes(m) ? m : 'MIXED') as Fam | 'MIXED';
};
/** A typed Cabrillo CONTEST name, checked; empty means the automatic one. */
function customName(v: unknown): string | undefined {
  const n = up(v);
  if (!n) return undefined;
  if (!CABRILLO_NAME.test(n)) throw new Bad('the Cabrillo contest name is letters, digits and hyphens, at most 32 characters (like OH-QSO-PARTY)');
  return n;
}
/** The QSOs' mode when they all share one, else the category's (Mixed when none is set). */
function sessionFam(s: Session, fams: Fam[]): Fam | 'MIXED' {
  const set = new Set(fams);
  if (set.size === 1) return [...set][0]!;
  return famOfCategory(s.category);
}
/** The automatic CONTEST name for the session as it stands (a typed one is kept as typed). */
function contestName(log: Log, s: Session, d: ContestDef, extra?: Fam): string {
  if (!autoNames(d).has(s.cabrillo)) return s.cabrillo;
  const fams = (log.db.prepare('SELECT mode FROM contest_qsos WHERE session = ?').all(s.id) as { mode: string }[]).map((r) => famOf(r.mode));
  if (extra) fams.push(extra);
  return cabrilloName(d, sessionFam(s, fams), undefined, new Date(s.startedAt));
}

const CATEGORY_KEYS = ['operator', 'band', 'mode', 'power', 'assisted', 'station', 'transmitter', 'overlay', 'location', 'club', 'operators', 'name', 'email', 'address'];
function category(v: unknown): Record<string, string> {
  const o = (v && typeof v === 'object' ? v : {}) as Record<string, unknown>;
  return Object.fromEntries(CATEGORY_KEYS.map((k) => [k, String(o[k] ?? '').trim().slice(0, 80)]).filter(([, x]) => x));
}

export function updateSession(log: Log, id: number, b: Record<string, unknown>): Session {
  const s = getSession(log, id);
  if (!s) throw new Bad('no such contest session');
  const d = contestDef(s.def)!;
  const sent = b.sent !== undefined ? cleanFields(d.sent.filter((x) => x.kind !== 'serial' && x.kind !== 'rst'), b.sent) : s.sent;
  const cat = b.category !== undefined ? category(b.category) : s.category;
  const ended = b.end === true ? new Date().toISOString() : b.end === false ? null : s.endedAt;
  // A typed name stays; '' goes back to the automatic one, which follows the category and the QSOs' mode.
  let name = s.cabrillo;
  if (b.cabrillo !== undefined) name = customName(b.cabrillo) ?? d.cabrillo;
  if (autoNames(d).has(name)) name = contestName(log, { ...s, category: cat, cabrillo: d.cabrillo }, d);
  log.db.prepare('UPDATE contest_sessions SET title = ?, cabrillo = ?, sent = ?, category = ?, ended_at = ? WHERE id = ?').run(
    b.title !== undefined ? String(b.title).slice(0, 100) : s.title, name,
    JSON.stringify(sent), JSON.stringify(cat), ended, id);
  return getSession(log, id)!;
}

/** USA and Canada span several CQ and ITU zones; the country file has one per entity, so never fill theirs in. */
const NO_CTY_ZONE = new Set([291, 1]);

/** The two stations as the rules see them: entity, continent and zones from the DXCC resolver. */
function stationOf(log: Log, call: string, zones: { cqz?: string; ituz?: string } = {}): Station {
  const r = resolveCall(log, call);
  const n = (x?: string) => (x && /^\d+$/.test(x) ? Number(x) : undefined);
  // cty gives all of the USA one zone (5/8) and most of Canada too: only the exchange knows theirs
  const own = r && !NO_CTY_ZONE.has(r.dxcc);
  return { call, dxcc: r?.dxcc, cont: r?.cont, cqz: n(zones.cqz) ?? (own ? r.cqz : undefined), ituz: n(zones.ituz) ?? (own ? r.ituz : undefined) };
}
const zoneKeys = (d: ContestDef, x: Record<string, string>) => ({
  cqz: d.rcvd.concat(d.sent).find((fl) => fl.kind === 'cqzone' && x[fl.key]) ? x[d.rcvd.concat(d.sent).find((fl) => fl.kind === 'cqzone')!.key] : undefined,
  ituz: d.rcvd.concat(d.sent).find((fl) => fl.kind === 'ituzone' && x[fl.key]) ? x[d.rcvd.concat(d.sent).find((fl) => fl.kind === 'ituzone')!.key] : undefined,
});

type DupeQ = { call: string; band: string; fam: Fam; sent?: Record<string, string>; rcvd?: Record<string, string> };
function baseKey(d: ContestDef, q: DupeQ): string {
  const c = q.call.toUpperCase();
  return d.dupe === 'once' ? c : d.dupe === 'band' ? `${c}|${q.band}` : d.dupe === 'mode' ? `${c}|${q.fam}` : `${c}|${q.band}|${q.fam}`;
}
/** The dupe key: call, band and/or mode per the rules, plus a rover's grids or a mobile's county where they count. */
function dupeKey(d: ContestDef, q: DupeQ): string {
  const extra = d.dupeExtra?.(q.sent ?? {}, q.rcvd ?? {});
  return extra ? `${baseKey(d, q)}|${extra.join('|')}` : baseKey(d, q);
}
/** Before the exchange is known (check, band map): a dupe of `q` if the known parts of the extra key agree. */
function dupeOf(d: ContestDef, q: DupeQ, worked: ContestQso): boolean {
  if (baseKey(d, q) !== baseKey(d, worked)) return false;
  if (!d.dupeExtra) return true;
  const a = d.dupeExtra(q.sent ?? {}, q.rcvd ?? {}), b = d.dupeExtra(worked.sent, worked.rcvd);
  return a.every((x, i) => !x || !b[i] || x === b[i]);
}

/** Every QSO of a session scored in time order: dupes get no points and no multipliers. */
export function scored(log: Log, s: Session): ContestQso[] {
  const d = contestDef(s.def)!;
  const me = stationOf(log, s.callsign, zoneKeys(d, s.sent));
  const rows = log.db.prepare('SELECT * FROM contest_qsos WHERE session = ? ORDER BY ts, id').all(s.id) as unknown as QsoRow[];
  const seen = new Set<string>(), have = new Set<string>();
  return rows.map((r, i) => {
    const fam = famOf(r.mode);
    const rcvd = json<Record<string, string>>(r.rcvd);
    const q: Q = { call: r.call, band: r.band, fam, rcvd, them: stationOf(log, r.call, zoneKeys(d, rcvd)), ts: r.ts };
    const k = dupeKey(d, { ...q, sent: json(r.sent) });
    const dupe = seen.has(k);
    seen.add(k);
    const mults = dupe ? [] : (d.mults?.(q, me) ?? []);
    const newMults = mults.filter((m) => !have.has(m));
    for (const m of mults) have.add(m);
    return { id: r.id, n: i + 1, ts: r.ts, call: r.call, band: r.band, mode: r.mode, fam, freq: r.freq, sent: json(r.sent), rcvd, points: dupe ? 0 : d.points(q, me), mults, newMults, dupe, qsoId: r.qso_id };
  });
}

export function stats(d: ContestDef, list: ContestQso[], now = clock().getTime()) {
  const points = list.reduce((a, q) => a + q.points, 0);
  const mults = new Set(list.flatMap((q) => q.mults)).size;
  const since = (min: number) => list.filter((q) => now - Date.parse(q.ts) <= min * 60_000 && !q.dupe).length;
  // QSOs per clock hour, the last 12 hours (UTC), oldest first
  const hour = Math.floor(now / 3600_000);
  const hourly = Array.from({ length: 12 }, (_, i) => {
    const h = hour - 11 + i;
    return { hour: new Date(h * 3600_000).toISOString().slice(11, 13), qsos: list.filter((q) => Math.floor(Date.parse(q.ts) / 3600_000) === h).length };
  });
  return { qsos: list.filter((q) => !q.dupe).length, dupes: list.filter((q) => q.dupe).length, points, mults, score: d.mults ? points * mults : points, rate10: since(10) * 6, rate60: since(60), hourly };
}

/** A multiplier key as a short label: "20M:Z5" -> "Z5", "CW:IL" -> "IL", "P:K1" -> "K1". */
const multLabel = (m: string) => m.replace(/^[^:]*:/, '');

export function sessionView(log: Log, s: Session) {
  const d = contestDef(s.def)!;
  const list = scored(log, s);
  const worked = new Set(list.flatMap((q) => q.mults).map(multLabel));
  return {
    session: s,
    def: defJson(d),
    stats: stats(d, list),
    nextSerial: nextSerial(list),
    needed: d.multList ? d.multList.filter((m) => !worked.has(m)) : null,
    qsos: list.reverse(),
  };
}

/** The next serial to send: one past the highest sent so far (a deleted QSO's number is never sent again). */
function nextSerial(list: { sent: Record<string, string> }[], d?: ContestDef): number {
  let max = 0;
  for (const q of list) for (const [k, v] of Object.entries(q.sent)) {
    if ((d ? d.sent.some((fl) => fl.key === k && fl.kind === 'serial') : k === 'nr') && /^\d+$/.test(v)) max = Math.max(max, Number(v));
  }
  return Math.max(max, list.length) + 1;
}

export const defJson = (d: ContestDef) => ({
  id: d.id, name: d.name, cabrillo: d.cabrillo, bands: d.bands, fams: d.fams, sent: d.sent, rcvd: d.rcvd, dupe: d.dupe,
  multName: d.multName ?? null, hasMultList: !!d.multList, note: d.note ?? null,
});

/** Before logging: is this a dupe, would it add multipliers, and what did this call send last time (call history). */
export function check(log: Log, s: Session, call: string, band: string, mode: string) {
  const d = contestDef(s.def)!;
  const c = up(call);
  const fam = famOf(mode);
  const list = scored(log, s);
  const dupe = list.find((q) => !q.dupe && dupeOf(d, { call: c, band, fam, sent: s.sent }, q)) ?? null;
  const me = stationOf(log, s.callsign, zoneKeys(d, s.sent));
  const them = stationOf(log, c);
  const r = resolveCall(log, c);
  // Call history: the exchange this call sent in an earlier session of the same contest
  const hist = log.db.prepare(`SELECT q.rcvd FROM contest_qsos q JOIN contest_sessions s ON s.id = q.session WHERE s.def = ? AND q.call = ? ORDER BY q.ts DESC LIMIT 1`).get(d.id, c) as { rcvd: string } | undefined;
  const prefill: Record<string, string> = {};
  for (const fl of d.rcvd) {
    if (fl.kind === 'rst') continue;
    if (fl.kind === 'serial') continue;
    const h = hist ? json<Record<string, string>>(hist.rcvd)[fl.key] : undefined;
    if (h) prefill[fl.key] = h;
    else if (fl.kind === 'cqzone' && r && !NO_CTY_ZONE.has(r.dxcc)) prefill[fl.key] = String(r.cqz);
    else if (fl.kind === 'ituzone' && r && !NO_CTY_ZONE.has(r.dxcc)) prefill[fl.key] = String(r.ituz);
  }
  // USA and Canada: a guess from the call area, for the placeholder only (the operator types what they send)
  const hints: Record<string, string> = {};
  const zh = r ? zoneHint(c, r.dxcc) : undefined;
  if (zh) for (const fl of d.rcvd) if (!prefill[fl.key] && (fl.kind === 'cqzone' || fl.kind === 'ituzone')) hints[fl.key] = String(fl.kind === 'cqzone' ? zh.cqz : zh.ituz);
  const have = new Set(list.flatMap((q) => q.mults));
  const would = dupe ? [] : (d.mults?.({ call: c, band, fam, rcvd: prefill, them }, me) ?? []).filter((m) => !have.has(m));
  return {
    call: c, dupe, worked: list.filter((q) => q.call === c).map((q) => ({ band: q.band, mode: q.mode, ts: q.ts, dupe: q.dupe })),
    newMults: would.map(multLabel), entity: r?.entity ?? null, cont: r?.cont ?? null, prefill, hints,
    points: dupe ? 0 : d.points({ call: c, band, fam, rcvd: prefill, them }, me),
  };
}

/** ADIF MODE and SUBMODE for a mode as typed (ADIF 3 enumerations: FT4 and JS8 are MFSK submodes, PSK31 a PSK one). */
export function adifMode(mode: string): Record<string, string> {
  const m = mode.toUpperCase();
  if (m === 'USB' || m === 'LSB') return { MODE: 'SSB', SUBMODE: m };
  if (m === 'FT4' || m === 'JS8') return { MODE: 'MFSK', SUBMODE: m };
  if (m === 'PSK31') return { MODE: 'PSK', SUBMODE: 'PSK31' };
  return { MODE: m };
}

/** The state of a state QSO party, from its Cabrillo name (OH-QSO-PARTY, OHQP), for ADIF CNTY "OH,County". */
function partyState(s: Session): string | undefined {
  const m = up(s.cabrillo).match(/^([A-Z]{2})[- ]?(QSO-?PARTY|QP)$/);
  return m && US_STATES.includes(m[1]!) ? m[1] : undefined;
}

/** The main-log record for a contest QSO (ADIF fields the exchange carries are filled in too). */
export function adifFor(d: ContestDef, s: Session, st: StationProfile & { here?: { grid: string; state?: string; county?: string } }, q: { ts: string; call: string; band: string; mode: string; freq: number | null; sent: Record<string, string>; rcvd: Record<string, string> }): Record<string, string> {
  const t = new Date(q.ts);
  const rec: Record<string, string> = {
    CALL: q.call, QSO_DATE: t.toISOString().slice(0, 10).replace(/-/g, ''), TIME_ON: t.toISOString().slice(11, 19).replace(/:/g, ''),
    BAND: q.band, ...adifMode(q.mode), STATION_CALLSIGN: s.callsign, MY_GRIDSQUARE: st.here?.grid ?? st.grid, CONTEST_ID: s.cabrillo,
  };
  if (st.kind === 'mobile' && st.here?.state) rec.MY_STATE = st.here.state;
  if (st.kind === 'mobile' && st.here?.county) rec.MY_CNTY = st.here.state ? `${st.here.state},${st.here.county}` : st.here.county;
  if (q.freq) rec.FREQ = (q.freq / 1000).toFixed(6);
  const exch = (fields: Field[], x: Record<string, string>) => fields.map((fl) => x[fl.key]).filter(Boolean).join(' ');
  for (const [side, fields, x] of [['S', d.sent, q.sent], ['R', d.rcvd, q.rcvd]] as const) {
    for (const fl of fields) {
      const v = x[fl.key];
      if (!v) continue;
      if (fl.kind === 'rst') rec[side === 'S' ? 'RST_SENT' : 'RST_RCVD'] = v;
      if (fl.kind === 'serial') rec[side === 'S' ? 'STX' : 'SRX'] = v;
      if (side === 'R') {
        if (fl.kind === 'grid') rec.GRIDSQUARE = v;
        if (fl.kind === 'cqzone' && /^\d+$/.test(v)) rec.CQZ = String(Number(v));
        if (fl.kind === 'ituzone' && /^\d+$/.test(v)) rec.ITUZ = String(Number(v));
        if (fl.kind === 'section') rec.ARRL_SECT = v;
        if ((fl.kind === 'state' || fl.kind === 'loc') && US_STATES.includes(v)) rec.STATE = v;
        if (fl.kind === 'name') rec.NAME = v;
        if (fl.kind === 'class') rec.CLASS = v;
        if (fl.kind === 'check') rec.CHECK = v;
        if (fl.kind === 'prec') rec.PRECEDENCE = v;
        if (fl.kind === 'county') {
          // ADIF CNTY for the USA is "ST,County"
          const st0 = v.includes(',') ? v.split(',')[0]!.trim() : partyState(s);
          if (st0) { rec.CNTY = v.includes(',') ? v : `${st0},${v}`; rec.STATE ??= st0; }
        }
      }
    }
  }
  rec.STX_STRING = exch(d.sent, q.sent);
  rec.SRX_STRING = exch(d.rcvd, q.rcvd);
  return rec;
}

// No DIGI: it is not an ADIF mode, and LoTW would refuse it. Log the mode actually used.
const MODE_RE = /^(CW|SSB|USB|LSB|AM|FM|RTTY|FT8|FT4|PSK31|JS8|MFSK)$/;

/** A time from the client: one without a zone is UTC (contest and log times are always UTC), never server local. */
export function utcTime(v: unknown): Date {
  let t = String(v).trim();
  if (/^\d{4}-\d{2}-\d{2}[ T]\d{1,2}:\d{2}(:\d{2}(\.\d+)?)?$/.test(t)) t = `${t.replace(' ', 'T')}Z`;
  return new Date(t);
}

function qsoInput(d: ContestDef, s: Session, b: Record<string, unknown>, nextSerial: number, log?: Log) {
  const call = up(b.call).replace(/\s/g, '');
  if (!/^[A-Z0-9/]{3,20}$/.test(call) || !/\d/.test(call)) throw new Bad('enter a callsign');
  const freq = b.freq === undefined || b.freq === null || b.freq === '' ? null : Number(b.freq);
  if (freq !== null && !(freq > 100 && freq < 300_000_000)) throw new Bad('freq is in kHz');
  const band = b.band ? up(b.band) : freq ? bandFromFreq(String(freq / 1000)) : undefined;
  if (!band) throw new Bad('send a band or a frequency');
  const mode = up(b.mode || 'CW');
  if (!MODE_RE.test(mode)) throw new Bad(mode === 'DIGI' ? 'DIGI is not an ADIF mode; log the mode used (RTTY, FT8, PSK31, JS8, ...)' : `mode ${mode} is not one this log takes`);
  if (d.noModes?.includes(mode)) throw new Bad(`${mode} does not count in ${d.name}`);
  if (!d.bands.includes(band)) throw new Bad(`${band} is not a ${d.name} band (${d.bands.join(', ')})`);
  const ts = b.ts ? utcTime(b.ts) : new Date();
  if (Number.isNaN(ts.getTime())) throw new Bad('ts is not a time');
  const sent: Record<string, string> = { ...s.sent };
  const bs = (b.sent && typeof b.sent === 'object' ? b.sent : {}) as Record<string, unknown>;
  for (const fl of d.sent) {
    // a field sent with the QSO overrides the session's (a rover's grid as it moves)
    if (fl.kind !== 'rst' && fl.kind !== 'serial' && up(bs[fl.key])) sent[fl.key] = up(bs[fl.key]).slice(0, 20);
    if (fl.kind === 'rst') sent[fl.key] = up((b.sent as Record<string, unknown> | undefined)?.[fl.key]) || (famOf(mode) === 'PH' ? '59' : '599');
    if (fl.kind === 'serial') sent[fl.key] = up((b.sent as Record<string, unknown> | undefined)?.[fl.key]) || String(nextSerial);
  }
  const rcvd = cleanFields(d.rcvd, b.rcvd);
  for (const fl of d.rcvd) if (fl.kind === 'rst' && !rcvd[fl.key]) rcvd[fl.key] = famOf(mode) === 'PH' ? '59' : '599';
  // A zone left empty is the callsign's zone (what the operator would copy anyway; a different one is typed in).
  // Not for the USA and Canada, whose zone follows the state or province: there it must be copied.
  const r = log ? resolveCall(log, call) : null;
  for (const fl of d.rcvd) {
    if (rcvd[fl.key] || !r || NO_CTY_ZONE.has(r.dxcc)) continue;
    if (fl.kind === 'cqzone') rcvd[fl.key] = String(r.cqz);
    if (fl.kind === 'ituzone') rcvd[fl.key] = String(r.ituz);
  }
  const missing = d.rcvd.filter((fl) => !fl.optional && !rcvd[fl.key]).map((fl) => fl.label);
  if (missing.length && b.force !== true) throw new Bad(`missing ${missing.join(', ')}`);
  return { call, band, mode, freq, ts: ts.toISOString(), sent, rcvd };
}

export function logQso(cfg: Config, log: Log, s: Session, b: Record<string, unknown>) {
  const d = contestDef(s.def)!;
  const rows = (log.db.prepare('SELECT sent FROM contest_qsos WHERE session = ?').all(s.id) as { sent: string }[]).map((r) => ({ sent: json<Record<string, string>>(r.sent) }));
  const q0 = qsoInput(d, s, b, nextSerial(rows, d), log);
  // The automatic CONTEST name follows the mode actually worked (ARRL-SS-SSB for a phone weekend)
  const name = contestName(log, s, d, famOf(q0.mode));
  if (name !== s.cabrillo) { log.db.prepare('UPDATE contest_sessions SET cabrillo = ? WHERE id = ?').run(name, s.id); s = { ...s, cabrillo: name }; }
  const q = q0;
  const st = cfg.stations.find((x) => x.id === s.station);
  if (!st) throw new Bad(`station ${s.station} is no longer in stations.yaml`);
  const at = hereAt(log, st, q.ts);
  const rec = adifFor(d, s, { ...st, here: at.here }, q);
  const problems = newQsoProblems(cfg, [rec]);
  if (problems.length) throw new Bad(problems[0]!.reason);
  const added = log.addQso(rec, 'contest');
  if (added?.created) kickQrz(cfg, log);
  const r = log.db.prepare(`INSERT INTO contest_qsos (session, ts, call, band, mode, freq, sent, rcvd, qso_id, created_main) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
    .run(s.id, q.ts, q.call, q.band, q.mode, q.freq, JSON.stringify(q.sent), JSON.stringify(q.rcvd), added?.id ?? null, added?.created ? 1 : 0);
  const out = scored(log, s).find((x) => x.id === Number(r.lastInsertRowid))!;
  return at.note ? { ...out, note: at.note } : out;
}

/** How far back a QSO may be logged and still take the mobile's current position. */
const NOW_WINDOW_MS = 15 * 60_000;

/**
 * Where a QSO at `ts` was made from. A mobile's current position only fits a QSO made just now; one logged more
 * than 15 minutes back gets the profile's own grid (the position then is not known), and a note says so.
 */
function hereAt(log: Log, st: StationProfile, ts: string): { here: { grid: string; state?: string; county?: string }; note?: string } {
  if (st.kind !== 'mobile') return { here: positionOf(log, st) };
  if (clock().getTime() - Date.parse(ts) <= NOW_WINDOW_MS) return { here: positionOf(log, st) };
  return {
    here: { grid: st.grid, state: st.state, county: st.county },
    note: `logged more than 15 minutes back: MY_GRIDSQUARE is the profile's ${st.grid}, not the current position; correct it in the log if you were elsewhere`,
  };
}

/** Does anything besides this contest row hold the main-log row (another contest row, another source)? */
function shared(log: Log, row: QsoRow): boolean {
  if (!row.qso_id) return false;
  const other = log.db.prepare('SELECT 1 FROM contest_qsos WHERE qso_id = ? AND id != ?').get(row.qso_id, row.id);
  const main = log.qso(row.qso_id);
  return !!other || (!!main && Log.sourcesOf(main).some((x) => x !== 'contest'));
}

/** Let go of the main-log row: another contest row that references it takes over as its maker. */
function detach(log: Log, row: QsoRow): void {
  if (!row.qso_id || !row.created_main) return;
  log.db.prepare('UPDATE contest_qsos SET created_main = 1 WHERE id = (SELECT id FROM contest_qsos WHERE qso_id = ? AND id != ? ORDER BY id LIMIT 1)').run(row.qso_id, row.id);
}

const unsent = (log: Log, id: number | null) => !!id && !!log.db.prepare("SELECT 1 FROM qsos WHERE id = ? AND lotw_uploaded_at IS NULL AND lotw_status IN ('new', 'not_for_upload')").get(id);

/**
 * Remove the main-log copy if this log made it, nothing else holds it (no other contest row, no other source merged
 * into it) and it has not gone to LoTW; otherwise only let go of it. Returns whether the row was deleted.
 */
function dropMain(log: Log, row: QsoRow): boolean {
  if (!row.qso_id || !row.created_main) return false;
  if (shared(log, row)) { detach(log, row); return false; }
  const r = log.db.prepare("DELETE FROM qsos WHERE id = ? AND source = 'contest' AND lotw_status IN ('new', 'not_for_upload') AND lotw_uploaded_at IS NULL").run(row.qso_id);
  return Number(r.changes) > 0;
}

export function deleteQso(log: Log, s: Session, qid: number): { deleted: number; mainLog: string } {
  const row = log.db.prepare('SELECT * FROM contest_qsos WHERE id = ? AND session = ?').get(qid, s.id) as unknown as QsoRow | undefined;
  if (!row) throw new Bad('no such QSO in this session');
  const gone = dropMain(log, row);
  log.db.prepare('DELETE FROM contest_qsos WHERE id = ?').run(qid);
  const mainLog = !row.qso_id ? 'none' : gone ? 'deleted' : unsent(log, row.qso_id) ? 'kept: another log holds this QSO' : 'kept: already uploaded to LoTW';
  return { deleted: qid, mainLog };
}

const MY_KEYS = ['MY_GRIDSQUARE', 'MY_STATE', 'MY_CNTY'] as const;

/**
 * Fix a QSO (a busted call or exchange). The contest row changes; the main log follows:
 * - its copy is still local and only this contest row holds it: rewritten;
 * - another log or contest row holds it too: left for them, the corrected QSO is added (when the call, band, mode
 *   or time changed) and this row lets go of the old one;
 * - it was already uploaded: a corrected call, band, mode or time is added as a new QSO (so it uploads), and the old
 *   one is marked APP_W1GIV_BUSTED=Y with an event (LoTW keeps what was sent; only a matching QSO confirms);
 * - only the exchange changed on an uploaded or shared row: unchanged (LoTW does not carry the exchange).
 * Where the QSO was made from (MY_GRIDSQUARE, MY_STATE, MY_CNTY) stays as first logged, never the current position.
 */
export function editQso(cfg: Config, log: Log, s: Session, qid: number, b: Record<string, unknown>) {
  const d = contestDef(s.def)!;
  const row = log.db.prepare('SELECT * FROM contest_qsos WHERE id = ? AND session = ?').get(qid, s.id) as unknown as QsoRow | undefined;
  if (!row) throw new Bad('no such QSO in this session');
  const old = json<Record<string, string>>(row.sent);
  const q = qsoInput(d, s, { call: row.call, band: row.band, mode: row.mode, freq: row.freq, ts: row.ts, rcvd: json(row.rcvd), ...b, sent: { ...old, ...(b.sent as object | undefined) }, force: true }, 0);
  const st = cfg.stations.find((x) => x.id === s.station);
  if (!st) throw new Bad(`station ${s.station} is no longer in stations.yaml`);
  const main = row.qso_id ? log.qso(row.qso_id) : undefined;
  const rec = adifFor(d, s, { ...st, here: hereAt(log, st, q.ts).here }, q);
  if (main) {
    const mf = JSON.parse(main.fields) as Record<string, string>;
    for (const k of MY_KEYS) { if (mf[k]) rec[k] = mf[k]; else delete rec[k]; }
  }
  const coreChanged = !main || q.call !== row.call || q.band !== row.band || q.mode !== row.mode || q.ts !== row.ts;
  let qsoId = row.qso_id, created = row.created_main, mainLog: string;
  const add = () => { const a = log.addQso(rec, 'contest'); return a; };
  if (!main) {
    const a = add();
    qsoId = a?.id ?? null; created = a?.created ? 1 : 0;
    mainLog = 'added';
  } else if (row.created_main && !shared(log, row) && unsent(log, main.id)) {
    dropMain(log, row);
    const a = add();
    qsoId = a?.id ?? null; created = a?.created ? 1 : 0;
    mainLog = 'rewritten';
  } else if (!coreChanged) {
    mainLog = unsent(log, main.id) ? 'unchanged: another log holds this QSO' : 'unchanged: already uploaded (LoTW does not carry the exchange)';
  } else {
    const wasOurs = !!row.created_main && !shared(log, row);
    const sentAlready = !unsent(log, main.id);
    const a = add();
    if (a && a.id !== main.id) {
      detach(log, row);
      qsoId = a.id; created = a.created ? 1 : 0;
      if (sentAlready && wasOurs) {
        log.markBusted(main.id, a.id);
        mainLog = 'corrected: added as a new QSO for LoTW; the uploaded one is marked APP_W1GIV_BUSTED';
      } else {
        log.event('contest', true, `contest QSO ${row.call} corrected to ${q.call}; the main-log QSO ${main.id} is kept because another log has it`);
        mainLog = 'corrected: added as a new QSO; the old main-log row is kept because another log has it';
      }
    } else mainLog = 'unchanged: the corrected QSO is the same main-log contact';
  }
  log.db.prepare('UPDATE contest_qsos SET ts = ?, call = ?, band = ?, mode = ?, freq = ?, sent = ?, rcvd = ?, qso_id = ?, created_main = ? WHERE id = ?')
    .run(q.ts, q.call, q.band, q.mode, q.freq, JSON.stringify(q.sent), JSON.stringify(q.rcvd), qsoId, created, qid);
  return { qso: scored(log, s).find((x) => x.id === qid)!, mainLog };
}

/** Spots on one band, marked Dupe (worked), Mult (would add one) or New, by frequency. */
export function bandMap(log: Log, s: Session, band: string) {
  const d = contestDef(s.def)!;
  const list = scored(log, s);
  const have = new Set(list.flatMap((q) => q.mults));
  const me = stationOf(log, s.callsign, zoneKeys(d, s.sent));
  const worked = list.filter((q) => !q.dupe);
  const byCall = new Map<string, { call: string; freq: number; mode: string; tag: 'Dupe' | 'Mult' | 'New'; time: string }>();
  for (const sp of currentSpots()) {
    if (sp.band !== band || sp.call === s.callsign) continue;
    if (byCall.has(sp.call)) continue;
    const fam = famOf(sp.mode || 'CW');
    const them = stationOf(log, sp.call);
    const dupe = worked.some((w) => dupeOf(d, { call: sp.call, band, fam, sent: s.sent }, w));
    const mult = !dupe && (d.mults?.({ call: sp.call, band, fam, rcvd: {}, them }, me) ?? []).some((m) => !have.has(m));
    byCall.set(sp.call, { call: sp.call, freq: sp.freq, mode: sp.mode, tag: dupe ? 'Dupe' : mult ? 'Mult' : 'New', time: sp.time });
  }
  return [...byCall.values()].sort((a, b) => a.freq - b.freq).slice(0, 40);
}

const CAB_MODE = (mode: string) => { const f = famOf(mode); return f === 'CW' ? 'CW' : f === 'PH' ? (mode.toUpperCase() === 'FM' ? 'FM' : 'PH') : mode.toUpperCase() === 'RTTY' ? 'RY' : 'DG'; };
const CAB_BAND: Record<string, string> = { '6M': '50', '4M': '70', '2M': '144', '1.25M': '222', '70CM': '432', '33CM': '902', '23CM': '1.2G', '13CM': '2.3G', '9CM': '3.4G', '6CM': '5.7G', '3CM': '10G' };
/** HF band designators for a QSO with no frequency (https://wwrof.org/cabrillo/cabrillo-qso-data/: "1800 or actual
 * frequency in kHz", 3500, 7000, 14000, 21000, 28000). The WARC and 60 m bands have none there; their lower edge is
 * written, which is a frequency in the band. */
const CAB_HF: Record<string, string> = { '160M': '1800', '80M': '3500', '60M': '5330', '40M': '7000', '30M': '10100', '20M': '14000', '17M': '18068', '15M': '21000', '12M': '24890', '10M': '28000' };

/**
 * Cabrillo LOCATION when the operator set none. WWROF Cabrillo v3: "required for IARU-HF and for all ARRL and CQ
 * contests"; USA and Canada give the ARRL section, others DX. The ARRL DX contest takes the state or province sent.
 */
function cabrilloLocation(log: Log, d: ContestDef, s: Session, st: StationProfile | undefined): string | undefined {
  const r = resolveCall(log, s.callsign);
  const dxcc = r?.dxcc ?? st?.dxcc;
  if (dxcc !== undefined && !NO_CTY_ZONE.has(dxcc)) return 'DX';
  const sentOf = (kind: Field['kind']) => { const fl = d.sent.find((x) => x.kind === kind); return fl ? s.sent[fl.key] : undefined; };
  if (d.id === 'ARRL-DX') return sentOf('state') || st?.state;
  return sentOf('section') || sectionOfState(st?.state) || sectionOfState(sentOf('loc') || sentOf('state'));
}

/** Cabrillo 3.0 for the session. Category lines come from the session; QSOs in time order, dupes included (checkers expect them). */
export function cabrillo(log: Log, s: Session, st: StationProfile | undefined): string {
  const d = contestDef(s.def)!;
  const list = scored(log, s);
  const st0 = stats(d, list);
  const c = s.category;
  const fam = sessionFam(s, list.map((q) => q.fam));
  const catMode = fam === 'CW' ? 'CW' : fam === 'PH' ? 'SSB' : fam === 'DG' ? (list.length && list.every((q) => q.mode.toUpperCase() === 'RTTY') ? 'RTTY' : 'DIGI') : 'MIXED';
  const location = (c.location || cabrilloLocation(log, d, s, st) || '').toUpperCase();
  const lines = [
    'START-OF-LOG: 3.0', `CONTEST: ${contestName(log, s, d)}`, `CALLSIGN: ${s.callsign}`,
    `CATEGORY-OPERATOR: ${(c.operator || 'SINGLE-OP').toUpperCase()}`, `CATEGORY-BAND: ${(c.band || 'ALL').toUpperCase()}`,
    `CATEGORY-MODE: ${catMode}`, `CATEGORY-POWER: ${(c.power || 'LOW').toUpperCase()}`,
    `CATEGORY-ASSISTED: ${(c.assisted || 'NON-ASSISTED').toUpperCase()}`, `CATEGORY-STATION: ${(c.station || (st?.kind === 'mobile' ? 'MOBILE' : st?.kind === 'portable' ? 'PORTABLE' : 'FIXED')).toUpperCase()}`,
    `CATEGORY-TRANSMITTER: ${(c.transmitter || 'ONE').toUpperCase()}`,
    ...(c.overlay ? [`CATEGORY-OVERLAY: ${c.overlay.toUpperCase()}`] : []),
    ...(location ? [`LOCATION: ${location}`] : []),
    ...(st ? [`GRID-LOCATOR: ${st.grid.slice(0, 6).toUpperCase()}`] : []),
    `CLAIMED-SCORE: ${st0.score}`,
    ...(c.club ? [`CLUB: ${c.club}`] : []), ...(c.operators ? [`OPERATORS: ${c.operators.toUpperCase()}`] : []),
    ...(c.name ? [`NAME: ${c.name}`] : []), ...(c.email ? [`EMAIL: ${c.email}`] : []), ...(c.address ? [`ADDRESS: ${c.address}`] : []),
    'CREATED-BY: w1giv',
  ];
  const ex = (fields: Field[], x: Record<string, string>) => fields.map((fl) => (x[fl.key] || fl.blank || '-').padEnd(fl.kind === 'rst' ? 3 : 4)).join(' ');
  for (const q of list) {
    const t = new Date(q.ts);
    const fq = CAB_BAND[q.band] ?? (q.freq ? String(Math.round(q.freq)) : CAB_HF[q.band] ?? '0');
    lines.push(`QSO: ${fq.padStart(5)} ${CAB_MODE(q.mode)} ${t.toISOString().slice(0, 10)} ${t.toISOString().slice(11, 16).replace(':', '')} ${s.callsign.padEnd(13)} ${ex(d.sent, q.sent)} ${q.call.padEnd(13)} ${ex(d.rcvd, q.rcvd)}`.trimEnd());
  }
  lines.push('END-OF-LOG:');
  return lines.join('\r\n') + '\r\n';
}

/** Major contests on now or starting within a day, with the definition that fits each. */
export async function suggestions(): Promise<{ title: string; start?: string; end?: string; def: string; mode?: Fam; sessions: number }[]> {
  const now = clock().getTime();
  const list = await contests();
  // A weekly test run several times a day (CWT) is one suggestion, the next session first, with how many there are
  const out = new Map<string, { title: string; start?: string; end?: string; def: string; mode?: Fam; sessions: number }>();
  for (const c of list) {
    if (!(c.major && c.start && Date.parse(c.start) - now < 86_400_000 && (!c.end || Date.parse(c.end) > now))) continue;
    const had = out.get(c.title);
    if (had) { had.sessions++; continue; }
    const d = defForTitle(c.title);
    // the mode the title names, else the only one the rules allow (CWT is CW)
    const mode = famForTitle(c.title) ?? (d?.fams.length === 1 ? d.fams[0] : undefined);
    out.set(c.title, { title: c.title, start: c.start, end: c.end, def: d?.id ?? 'GENERIC', ...(mode ? { mode } : {}), sessions: 1 });
  }
  return [...out.values()];
}

const idOf = (c: Ctx) => {
  const s = getSession(c.log, Number(c.params.id));
  if (!s) throw new Bad('no such contest session');
  return s;
};
const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(422, { error: e.message }); throw e; }
};
const S = (rest = '') => new RegExp(`^/api/contest/sessions/(?<id>\\d+)${rest}$`);

export const contest: Feature = {
  name: 'contest',
  schema: `
CREATE TABLE IF NOT EXISTS contest_sessions (
  id INTEGER PRIMARY KEY, def TEXT NOT NULL, title TEXT NOT NULL, cabrillo TEXT NOT NULL, station TEXT NOT NULL, callsign TEXT NOT NULL,
  sent TEXT NOT NULL, category TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT, created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS contest_qsos (
  id INTEGER PRIMARY KEY, session INTEGER NOT NULL REFERENCES contest_sessions(id) ON DELETE CASCADE, ts TEXT NOT NULL, call TEXT NOT NULL,
  band TEXT NOT NULL, mode TEXT NOT NULL, freq REAL, sent TEXT NOT NULL, rcvd TEXT NOT NULL, qso_id INTEGER, created_main INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS contest_qsos_session ON contest_qsos(session, ts);
CREATE INDEX IF NOT EXISTS contest_qsos_call ON contest_qsos(call);`,
  routes: [
    { method: 'GET', path: '/api/contest/defs', handle: () => CONTESTS.map(defJson) },
    { method: 'GET', path: '/api/contest/suggest', handle: wrap(() => suggestions().catch(() => [])) },
    {
      // Which rules and mode fit a contest's title, for starting a log from a calendar row
      method: 'GET', path: '/api/contest/match',
      handle: ({ url }) => {
        const title = (url.searchParams.get('title') ?? '').trim().slice(0, 120);
        const d = title ? defForTitle(title) : undefined;
        const mode = famForTitle(title) ?? (d?.fams.length === 1 ? d.fams[0] : undefined);
        return { title, def: d?.id ?? 'GENERIC', ...(mode ? { mode } : {}) };
      },
    },
    { method: 'GET', path: '/api/contest/sessions', handle: ({ log }) => listSessions(log) },
    { method: 'POST', path: '/api/contest/sessions', handle: wrap(async (c) => createSession(c.cfg, c.log, await obj(c))) },
    { method: 'GET', path: S(), handle: wrap((c) => sessionView(c.log, idOf(c))) },
    { method: 'PUT', path: S(), handle: wrap(async (c) => updateSession(c.log, idOf(c).id, await obj(c))) },
    {
      method: 'DELETE', path: S(), handle: wrap((c) => {
        const s = idOf(c);
        c.log.db.prepare('DELETE FROM contest_qsos WHERE session = ?').run(s.id);
        c.log.db.prepare('DELETE FROM contest_sessions WHERE id = ?').run(s.id);
        return { deleted: s.id, note: 'the main logbook keeps its copies of these QSOs' };
      }),
    },
    { method: 'POST', path: S('/qsos'), handle: wrap(async (c) => logQso(c.cfg, c.log, idOf(c), await obj(c))) },
    { method: 'PUT', path: S('/qsos/(?<qid>\\d+)'), handle: wrap(async (c) => editQso(c.cfg, c.log, idOf(c), Number(c.params.qid), await obj(c))) },
    { method: 'DELETE', path: S('/qsos/(?<qid>\\d+)'), handle: wrap((c) => deleteQso(c.log, idOf(c), Number(c.params.qid))) },
    { method: 'GET', path: S('/check'), handle: wrap((c) => check(c.log, idOf(c), c.url.searchParams.get('call') ?? '', up(c.url.searchParams.get('band')), c.url.searchParams.get('mode') ?? 'CW')) },
    { method: 'GET', path: S('/bandmap'), handle: wrap((c) => bandMap(c.log, idOf(c), up(c.url.searchParams.get('band')))) },
    {
      method: 'GET', path: S('/cabrillo'), handle: wrap((c) => {
        const s = idOf(c);
        c.res.setHeader('Content-Disposition', `attachment; filename="${s.callsign.replace(/\//g, '-')}-${s.cabrillo}.log"`);
        return new Reply(200, cabrillo(c.log, s, c.cfg.stations.find((x) => x.id === s.station)), 'text/plain');
      }),
    },
  ],
};
