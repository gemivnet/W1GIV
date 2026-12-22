// Contest logging: a session per contest entry, QSOs that also go into the main log (tagged CONTEST_ID, so they
// upload to LoTW like any other), dupes, points, multipliers and rates worked out from the session's QSOs on every
// read (so an edit or a delete rescores everything), a band map from the live spots, and a Cabrillo export.
import type { Config, Station as StationProfile } from '../config.js';
import { idHighSchema, isSent, Log, nextIdSql, useId } from '../db.js';
import { inTx } from '../dbsafe.js';
import { clock, contests } from '../extras.js';
import { bandFromFreq, core } from '../qso.js';
import { assignStation, liveStation, newQsoProblems } from '../stations.js';
import { positionOf } from './profiles.js';
import { CONTESTS, CABRILLO_NAME, autoNames, contestDef, cabrilloName, defForTitle, exchangeProblems, famForTitle, modeProblem, modesOf, sectionOfState, US_STATES, zoneHint, type ContestDef, type Fam, type Field, type Q, type Station } from './contest/defs.js';
import { resolveCall } from './dxcc.js';
import { currentSpots } from './spots.js';
import { Reply, type Ctx, type Feature } from './types.js';
import { kickUploads } from '../kick.js';

export interface Session {
  id: number; def: string; title: string; cabrillo: string; station: string; callsign: string;
  sent: Record<string, string>; category: Record<string, string>; startedAt: string; endedAt: string | null;
  /** When the contest itself runs (from the calendar), or null when not known. `to` is the first moment after it. */
  from: string | null; to: string | null;
}
export interface ContestQso {
  id: number; n: number; ts: string; call: string; band: string; mode: string; fam: Fam; freq: number | null;
  sent: Record<string, string>; rcvd: Record<string, string>; points: number; mults: string[]; newMults: string[]; dupe: boolean; qsoId: number | null;
  /** What looks wrong with the exchange (a state that is not one): it was logged as copied. */
  problems: string[];
  /** Why this QSO scores nothing at all and is left out of the Cabrillo claim, or null. */
  out: string | null;
  /** Set when logging had something to say (a back-dated mobile QSO took the profile's grid). */
  note?: string;
}

interface SessionRow { id: number; def: string; title: string; cabrillo: string; station: string; callsign: string; sent: string; category: string; started_at: string; ended_at: string | null; from_at: string | null; to_at: string | null }
interface QsoRow { id: number; session: number; ts: string; call: string; band: string; mode: string; freq: number | null; sent: string; rcvd: string; qso_id: number | null; created_main: number }

class Bad extends Error {}
/** Refused once: sent again with `force` it is logged as it is. */
class Ask extends Bad {}

export const famOf = (mode: string): Fam => {
  const m = mode.toUpperCase();
  return m === 'CW' ? 'CW' : ['SSB', 'USB', 'LSB', 'AM', 'FM', 'PH', 'PHONE'].includes(m) ? 'PH' : 'DG';
};
/** Control characters and line separators would break or add lines in a Cabrillo file: each becomes a space. */
export const oneLine = (s: string): string => s.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, ' ');
const up = (s: unknown) => oneLine(String(s ?? '')).trim().toUpperCase();
const json = <T>(s: string): T => JSON.parse(s) as T;

const toSession = (r: SessionRow): Session => ({
  id: r.id, def: r.def, title: r.title, cabrillo: r.cabrillo, station: r.station, callsign: r.callsign,
  sent: json(r.sent), category: json(r.category), startedAt: r.started_at, endedAt: r.ended_at, from: r.from_at ?? null, to: r.to_at ?? null,
});

/** Columns added after the first release. */
const HAS_WINDOW = new WeakSet<Log>();
function ensureColumns(log: Log): void {
  if (HAS_WINDOW.has(log)) return;
  const cols = (log.db.prepare('PRAGMA table_info(contest_sessions)').all() as { name: string }[]).map((c) => c.name);
  for (const c of ['from_at', 'to_at']) if (!cols.includes(c)) log.db.exec(`ALTER TABLE contest_sessions ADD COLUMN ${c} TEXT`);
  HAS_WINDOW.add(log);
}

export function getSession(log: Log, id: number): Session | undefined {
  ensureColumns(log);
  const r = log.db.prepare('SELECT * FROM contest_sessions WHERE id = ?').get(id) as unknown as SessionRow | undefined;
  return r && toSession(r);
}
export function listSessions(log: Log): (Session & { qsos: number })[] {
  ensureColumns(log);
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
  const r = log.db.prepare(`INSERT INTO contest_sessions (id, def, title, cabrillo, station, callsign, sent, category, started_at, created_at)
    VALUES (${nextIdSql('contest_sessions')}, ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(d.id, String(b.title ?? d.name).slice(0, 100), cabrilloName(d, fam, customName(b.cabrillo), clock()),
    st.id, st.callsign.toUpperCase(), JSON.stringify(cleanFields(d.sent.filter((x) => x.kind !== 'serial' && x.kind !== 'rst'), b.sent)),
    JSON.stringify(category(b.category)), now, now);
  return getSession(log, useId(log.db, 'contest_sessions', Number(r.lastInsertRowid)))!;
}

/** The start and end of a session's contest, from the calendar: its run that the session is in or just ahead of. */
export function setWindow(log: Log, s: Session, list: { title: string; when?: string; start?: string; end?: string }[]): Session {
  if (s.from) return s;
  const at = Date.parse(s.startedAt);
  const c = list.filter((x) => x.title === s.title && x.start && x.end && Date.parse(x.end) > at && Date.parse(x.start) - at < 6 * 86_400_000)
    .sort((a, b) => a.start!.localeCompare(b.start!));
  // one run in several parts ("and"), or several runs a week (CWT), is kept open: which part a log is for is the operator's to say
  if (c.length !== 1 || /\band\b/i.test(c[0]!.when ?? '')) return s;
  // the calendar writes the last minute (2359Z)
  const end = new Date(Date.parse(c[0]!.end!) + (/:59:/.test(c[0]!.end!) ? 60_000 : 0)).toISOString();
  ensureColumns(log);
  log.db.prepare('UPDATE contest_sessions SET from_at = ?, to_at = ? WHERE id = ? AND started_at = ?').run(c[0]!.start!, end, s.id, s.startedAt);
  return getSession(log, s.id) ?? s;
}
/** The session with its contest's times, once the calendar has them. Asked at most every 10 minutes and never waited on long: this runs on each read. */
const ASKED = new WeakMap<Log, Map<string, number>>();
const askKey = (s: Session) => `${s.id} ${s.startedAt}`;
async function windowed(log: Log, s: Session): Promise<Session> {
  if (s.from || s.endedAt) return s;
  const asked = ASKED.get(log) ?? new Map<string, number>();
  ASKED.set(log, asked);
  if (Date.now() - (asked.get(askKey(s)) ?? 0) < 600_000) return s;
  asked.set(askKey(s), Date.now());
  const got = contests().then((l) => setWindow(log, s, l), () => s);
  return Promise.race([got, new Promise<Session>((r) => { setTimeout(() => r(s), 2000).unref(); })]).catch(() => s);
}
/** Why a time is outside the contest, or null. */
const outside = (s: Session, ts: string): string | null => (s.from && ts < s.from ? `the contest starts at ${stamp(s.from)}` : s.to && ts >= s.to ? `the contest ended at ${stamp(s.to)}` : null);
const stamp = (iso: string) => `${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`;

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
  return Object.fromEntries(CATEGORY_KEYS.map((k) => [k, oneLine(String(o[k] ?? '')).trim().slice(0, 80)]).filter(([, x]) => x));
}

export function updateSession(log: Log, id: number, b: Record<string, unknown>): Session {
  ensureColumns(log); // it remembers what it did, so never inside a transaction that can be rolled back
  return inTx(log.db, () => changeSession(log, id, b));
}
function changeSession(log: Log, id: number, b: Record<string, unknown>): Session {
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
    b.title !== undefined ? String(b.title ?? '').slice(0, 100) : s.title, name,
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

/** Our own side: the grid too, for the contests scored by distance. */
const meOf = (log: Log, d: ContestDef, s: Session): Station => ({ ...stationOf(log, s.callsign, zoneKeys(d, s.sent)), grid: s.sent.grid });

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
const GONE = 'deleted or marked busted in the logbook';
export function scored(log: Log, s: Session): ContestQso[] {
  const d = contestDef(s.def)!;
  const me = meOf(log, d, s);
  // a QSO deleted in the logbook (or marked busted there) no longer counts; its row stays, so it can be put back with Fix
  // (a row put back, or kept by a merge, is found by its call, band and time)
  const rows = log.db.prepare(`SELECT c.*, (m.id IS NOT NULL AND json_extract(m.fields, '$.APP_W1GIV_BUSTED') IS NULL) AS kept FROM contest_qsos c
    LEFT JOIN qsos m ON m.id = COALESCE(c.qso_id, (SELECT x.id FROM qsos x WHERE x.call = c.call AND x.band = c.band AND ABS(strftime('%s', x.ts) - strftime('%s', c.ts)) <= 120 LIMIT 1)) WHERE c.session = ? ORDER BY c.ts, c.id`).all(s.id) as unknown as (QsoRow & { kept: number })[];
  const seen = new Set<string>(), have = new Set<string>();
  return rows.map((r, i) => {
    const fam = famOf(r.mode);
    const rcvd = json<Record<string, string>>(r.rcvd);
    const q: Q = { call: r.call, band: r.band, fam, rcvd, them: stationOf(log, r.call, zoneKeys(d, rcvd)), ts: r.ts, freq: r.freq };
    const out = !r.kept ? GONE : outside(s, r.ts) ?? (d.bands.includes(r.band) ? null : `${r.band} is not a band of this contest`) ?? modeProblem(d, r.mode, fam);
    const k = dupeKey(d, { ...q, sent: json(r.sent) });
    const dupe = !out && seen.has(k);
    if (!out) seen.add(k);
    const mults = dupe || out ? [] : (d.mults?.(q, me) ?? []);
    const newMults = mults.filter((m) => !have.has(m));
    for (const m of mults) have.add(m);
    return { id: r.id, n: i + 1, ts: r.ts, call: r.call, band: r.band, mode: r.mode, fam, freq: r.freq, sent: json(r.sent), rcvd, points: dupe || out ? 0 : d.points(q, { ...me, grid: json<Record<string, string>>(r.sent).grid ?? me.grid }), mults, newMults, dupe, qsoId: r.qso_id, out,
      problems: out === GONE ? [] : exchangeProblems(d, q) };
  });
}

export function stats(d: ContestDef, list: ContestQso[], now = clock().getTime()) {
  const points = list.reduce((a, q) => a + q.points, 0);
  const mults = new Set(list.flatMap((q) => q.mults)).size;
  const since = (min: number) => list.filter((q) => now - Date.parse(q.ts) <= min * 60_000 && !q.dupe && !q.out).length;
  // QSOs per clock hour, the last 12 hours (UTC), oldest first
  const hour = Math.floor(now / 3600_000);
  const hourly = Array.from({ length: 12 }, (_, i) => {
    const h = hour - 11 + i;
    return { hour: new Date(h * 3600_000).toISOString().slice(11, 13), qsos: list.filter((q) => Math.floor(Date.parse(q.ts) / 3600_000) === h && !q.out).length };
  });
  return { qsos: list.filter((q) => !q.dupe && !q.out).length, dupes: list.filter((q) => q.dupe).length, points, mults, score: d.mults ? points * mults : points, rate10: since(10) * 6, rate60: since(60), hourly };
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
    nextSerial: nextSerial(list, serialUsed(log, s.id)),
    needed: d.multList ? d.multList.filter((m) => !worked.has(m)) : null,
    qsos: list.reverse(),
  };
}

/** The next serial to send: one past the highest sent so far (a deleted QSO's number is never sent again). */
function nextSerial(list: { sent: Record<string, string> }[], used: number, d?: ContestDef): number {
  return Math.max(highestSerial(list, d), used, list.length) + 1;
}
function highestSerial(list: { sent: Record<string, string> }[], d?: ContestDef): number {
  let max = 0;
  for (const q of list) for (const [k, v] of Object.entries(q.sent)) {
    if ((d ? d.sent.some((fl) => fl.key === k && fl.kind === 'serial') : k === 'nr') && /^\d+$/.test(v)) max = Math.max(max, Number(v));
  }
  return max;
}
// The highest serial a session ever gave out is kept, so deleting or fixing that QSO does not free its number.
const serialKey = (session: number) => `contest.serial.${session}`;
const serialUsed = (log: Log, session: number): number => Number(log.getState(serialKey(session))) || 0;
function useSerials(log: Log, s: Session, sent: Record<string, string>[]): void {
  const max = highestSerial(sent.map((x) => ({ sent: x })), contestDef(s.def));
  if (max > serialUsed(log, s.id) && Number.isSafeInteger(max)) log.setState(serialKey(s.id), String(max));
}

export const defJson = (d: ContestDef) => ({
  id: d.id, name: d.name, cabrillo: d.cabrillo, bands: d.bands, fams: d.fams, sent: d.sent, rcvd: d.rcvd, dupe: d.dupe,
  multName: d.multName ?? null, hasMultList: !!d.multList, note: d.note ?? null,
  modes: modesOf(d), generic: d.id === 'GENERIC',
});

/** Before logging: is this a dupe, would it add multipliers, and what did this call send last time (call history). */
export function check(log: Log, s: Session, call: string, band: string, mode: string, typed: Record<string, string> = {}, freq: number | null = null) {
  const d = contestDef(s.def)!;
  const c = up(call);
  const fam = famOf(mode);
  const list = scored(log, s);
  const dupe = list.find((q) => !q.dupe && !q.out && dupeOf(d, { call: c, band, fam, sent: s.sent }, q)) ?? null;
  const me = meOf(log, d, s);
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
  const copied = cleanFields(d.rcvd, typed);
  const q: Q = { call: c, band, fam, rcvd: { ...prefill, ...copied }, them: stationOf(log, c, zoneKeys(d, copied)), freq };
  const wrongMode = modeProblem(d, up(mode), fam);
  const would = dupe || wrongMode ? [] : (d.mults?.(q, me) ?? []).filter((m) => !have.has(m));
  return {
    call: c, dupe, worked: list.filter((q) => q.call === c).map((q) => ({ band: q.band, mode: q.mode, ts: q.ts, dupe: q.dupe })),
    newMults: would.map(multLabel), entity: r?.entity ?? null, cont: r?.cont ?? null, prefill, hints,
    points: dupe || wrongMode ? 0 : d.points(q, me),
    problems: [...(wrongMode ? [wrongMode] : []), ...exchangeProblems(d, { ...q, rcvd: copied })],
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

/** How far a QSO's time may be ahead of the server's clock. */
const CLOCK_SLACK_MS = 10 * 60_000;

function qsoInput(d: ContestDef, s: Session, b: Record<string, unknown>, nextSerial: number, log?: Log, keepMode?: string) {
  const call = up(b.call).replace(/\s/g, '');
  if (!/^[A-Z0-9/]{3,20}$/.test(call) || !/\d/.test(call)) throw new Bad('enter a callsign');
  const freq = b.freq === undefined || b.freq === null || b.freq === '' ? null : Number(b.freq);
  if (freq !== null && !(freq > 100 && freq < 300_000_000)) throw new Bad('freq is in kHz');
  const band = b.band ? up(b.band) : freq ? bandFromFreq(String(freq / 1000)) : undefined;
  if (!band) throw new Bad('send a band or a frequency');
  const mode = up(b.mode || 'CW');
  if (!MODE_RE.test(mode)) throw new Bad(mode === 'DIGI' ? 'DIGI is not an ADIF mode; log the mode used (RTTY, FT8, PSK31, JS8, ...)' : `mode ${mode} is not one this log takes`);
  // a QSO already logged in a mode that does not count can still have its call fixed; nothing new goes in
  const wrong = modeProblem(d, mode, famOf(mode));
  if (wrong && mode !== keepMode) throw new Bad(`${wrong}. Log it outside the contest`);
  if (!d.bands.includes(band)) throw new Bad(`${band} is not a ${d.name} band (${d.bands.join(', ')})`);
  const ts = b.ts ? utcTime(b.ts) : clock();
  if (Number.isNaN(ts.getTime())) throw new Bad('ts is not a time');
  if (ts.getTime() > clock().getTime() + CLOCK_SLACK_MS) throw new Bad(`${stamp(ts.toISOString())} is in the future: check the date, the time and the PC clock`);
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
  const them = log ? stationOf(log, call, zoneKeys(d, rcvd)) : { call };
  const q: Q = { call, band, fam: famOf(mode), rcvd, them, freq };
  const need = d.need?.(q);
  if (need) missing.push(need);
  if (b.force !== true) {
    if (missing.length) throw new Ask(`missing ${missing.join(', ')}`);
    const late = outside(s, ts.toISOString()) ?? (b.ts && log ? farFrom(log, s, ts.toISOString()) : null) ?? (s.endedAt && ts.toISOString() > s.endedAt ? 'you ended this contest log' : null);
    if (late) throw new Ask(`${late}, so this QSO would not belong to it`);
    const odd = exchangeProblems(d, q);
    if (odd.length) throw new Ask(odd.join('; '));
  }
  return { call, band, mode, freq, ts: ts.toISOString(), sent, rcvd };
}

export function logQso(cfg: Config, log: Log, s: Session, b: Record<string, unknown>) {
  // from reading the serials to storing the row: nothing else writes in between
  const { id, note, created } = inTx(log.db, () => storeQso(cfg, log, getSession(log, s.id) ?? s, b));
  if (created) kickUploads(cfg, log); // only for what is really in the log: after the commit
  const out = scored(log, getSession(log, s.id)!).find((x) => x.id === id)!;
  return note ? { ...out, note } : out;
}
function storeQso(cfg: Config, log: Log, s: Session, b: Record<string, unknown>): { id: number; note?: string; created: boolean } {
  const d = contestDef(s.def)!;
  const rows = (log.db.prepare('SELECT sent FROM contest_qsos WHERE session = ?').all(s.id) as { sent: string }[]).map((r) => ({ sent: json<Record<string, string>>(r.sent) }));
  const q0 = qsoInput(d, s, b, nextSerial(rows, serialUsed(log, s.id), d), log);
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
  const r = log.db.prepare(`INSERT INTO contest_qsos (id, session, ts, call, band, mode, freq, sent, rcvd, qso_id, created_main) VALUES (${nextIdSql('contest_qsos')}, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
    .run(s.id, q.ts, q.call, q.band, q.mode, q.freq, JSON.stringify(q.sent), JSON.stringify(q.rcvd), added?.id ?? null, added?.created ? 1 : 0);
  useSerials(log, s, [q.sent]);
  return { id: useId(log.db, 'contest_qsos', Number(r.lastInsertRowid)), note: at.note, created: !!added?.created };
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

const unsent = (log: Log, id: number | null) => { const r = id ? log.qso(id) : undefined; return !!r && !isSent(r); };

/**
 * Remove the main-log copy if this log made it, nothing else holds it (no other contest row, no other source merged
 * into it) and it has not gone to LoTW; otherwise only let go of it. Returns whether the row was deleted.
 */
function dropMain(log: Log, row: QsoRow): boolean {
  if (!row.qso_id || !row.created_main) return false;
  if (shared(log, row)) { detach(log, row); return false; }
  if (!unsent(log, row.qso_id) || log.qso(row.qso_id)!.source !== 'contest') return false;
  log.drop(row.qso_id); // its paper card with it
  return true;
}

export function deleteQso(log: Log, s: Session, qid: number): { deleted: number; mainLog: string } {
  return inTx(log.db, () => removeQso(log, s, qid));
}
function removeQso(log: Log, s: Session, qid: number): { deleted: number; mainLog: string } {
  const row = log.db.prepare('SELECT * FROM contest_qsos WHERE id = ? AND session = ?').get(qid, s.id) as unknown as QsoRow | undefined;
  if (!row) throw new Bad('no such QSO in this session');
  useSerials(log, s, [json(row.sent)]);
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
  const mainLog = inTx(log.db, () => changeQso(cfg, log, s, qid, b));
  return { qso: scored(log, s).find((x) => x.id === qid)!, mainLog };
}
function changeQso(cfg: Config, log: Log, s: Session, qid: number, b: Record<string, unknown>): string {
  const d = contestDef(s.def)!;
  const row = log.db.prepare('SELECT * FROM contest_qsos WHERE id = ? AND session = ?').get(qid, s.id) as unknown as QsoRow | undefined;
  if (!row) throw new Bad('no such QSO in this session');
  const old = json<Record<string, string>>(row.sent);
  const q = qsoInput(d, s, { call: row.call, band: row.band, mode: row.mode, freq: row.freq, ts: row.ts, rcvd: json(row.rcvd), ...b, sent: { ...old, ...(b.sent as object | undefined) }, force: true }, 0, log, row.mode);
  const far = b.ts && b.force !== true && q.ts !== row.ts ? farFrom(log, s, q.ts, qid, row.ts) : null;
  if (far) throw new Ask(`${far}: check the date`);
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
  const add = () => log.addQso(rec, 'contest');
  if (!main) {
    const a = add();
    qsoId = a?.id ?? null; created = a?.created ? 1 : 0;
    mainLog = 'added';
  } else if (row.created_main && !shared(log, row) && unsent(log, main.id)) {
    const links = log.links(main.id); // a paper card stays with the contact
    // what the contest did not write (a comment, a name, the power, what a lookup filled in) stays with it
    const oldRec = adifFor(d, s, { ...st, here: hereAt(log, st, row.ts).here }, { ...row, sent: old, rcvd: json(row.rcvd) });
    const kept = keptFields(JSON.parse(main.fields) as Record<string, string>, oldRec, rec, q.call !== row.call);
    const full = { ...kept, ...rec, ...fixedSince(JSON.parse(main.fields) as Record<string, string>, oldRec, rec, q.call !== row.call) };
    dropMain(log, row);
    const into = core(full) && log.findMatch(core(full)!, assignStation(full, cfg.stations));
    if (into && links.cards.length && hasCard(log, into.id)) throw new Bad(`not changed: both this QSO and the one it would join (${into.call}, QSO ${into.id} in the logbook) have a paper QSL card. Delete one of the two cards first`);
    const a = log.addQso(full, 'contest');
    qsoId = a?.id ?? null; created = a?.created ? 1 : 0;
    if (a) {
      log.relink(a.id, { ...links, contest: [], lotw: [], imports: [] });
      if (!a.created) log.keepText(a.id, kept);
    }
    log.event('contest', true, `contest QSO ${row.call} corrected${q.call !== row.call ? ` to ${q.call}` : ''}: main-log QSO ${main.id} written again as ${a?.id}`, { id: main.id, row: main, links });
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
  useSerials(log, s, [old, q.sent]);
  return mainLog;
}

/** Fields of a main-log record that describe the other station: they do not move to a corrected call. */
const THEIRS = new Set(['ADDRESS', 'ADDRESS_INTL', 'AGE', 'ARRL_SECT', 'CHECK', 'CLASS', 'CNTY', 'CONT', 'CONTACTED_OP', 'COUNTRY', 'COUNTRY_INTL', 'CQZ', 'DARC_DOK',
  'DISTANCE', 'DXCC', 'EMAIL', 'EQ_CALL', 'FISTS', 'GRIDSQUARE', 'IOTA', 'IOTA_ISLAND_ID', 'ITUZ', 'LAT', 'LON', 'NAME', 'NAME_INTL', 'PFX', 'POTA_REF', 'PRECEDENCE',
  'QSL_VIA', 'QTH', 'QTH_INTL', 'RIG', 'RIG_INTL', 'RX_PWR', 'SIG', 'SIG_INFO', 'SKCC', 'SOTA_REF', 'SRX', 'SRX_STRING', 'STATE', 'TEN_TEN', 'USACA_COUNTIES', 'VUCC_GRIDS', 'WEB', 'WWFF_REF',
  'QSL_SENT', 'QSLSDATE', 'QSL_SENT_VIA', 'QSL_RCVD', 'QSLRDATE', 'QSL_RCVD_VIA', 'EQSL_QSL_SENT', 'EQSL_QSLSDATE', 'EQSL_QSL_RCVD', 'EQSL_QSLRDATE',
  'LOTW_QSL_SENT', 'LOTW_QSLSDATE', 'LOTW_QSL_RCVD', 'LOTW_QSLRDATE', 'CREDIT_GRANTED', 'CREDIT_SUBMITTED', 'AWARD_GRANTED', 'AWARD_SUBMITTED']);
/**
 * What a rewritten main-log record keeps of the old one. A field the new record has wins; one the contest wrote from
 * the old row and no longer writes is gone; anything else stays, except what described a call that was corrected.
 */
function keptFields(was: Record<string, string>, wrote: Record<string, string>, now: Record<string, string>, newCall: boolean): Record<string, string> {
  // what only fitted the old mode, band or time goes with it
  const at = (r: Record<string, string>) => `${r.QSO_DATE} ${r.TIME_ON}`;
  const stale = (k: string) => (k === 'SUBMODE' && now.MODE !== was.MODE) || (['FREQ', 'FREQ_RX', 'BAND_RX'].includes(k) && now.BAND !== up(was.BAND))
    || (['QSO_DATE_OFF', 'TIME_OFF'].includes(k) && at(now) !== at(was));
  return Object.fromEntries(Object.entries(was).filter(([k, v]) => !(k in now) && wrote[k] !== v && !(newCall && THEIRS.has(k)) && !stale(k)));
}
/** What the contest wrote, was corrected on the QSO page since (a name, a county), and this contest fix does not touch. */
const CONTEST_OWN = new Set(['CALL', 'QSO_DATE', 'TIME_ON', 'BAND', 'FREQ', 'MODE', 'SUBMODE', 'CONTEST_ID', 'STATION_CALLSIGN', 'STX', 'STX_STRING', 'SRX', 'SRX_STRING']);
function fixedSince(was: Record<string, string>, wrote: Record<string, string>, now: Record<string, string>, newCall: boolean): Record<string, string> {
  return Object.fromEntries(Object.entries(was).filter(([k, v]) => wrote[k] !== undefined && wrote[k] !== v && now[k] === wrote[k]
    && !CONTEST_OWN.has(k) && !k.startsWith('MY_') && !(newCall && THEIRS.has(k))));
}
const hasCard = (log: Log, qsoId: number): boolean => log.links(qsoId).cards.length > 0;

/** How far from the rest of its contest log a typed date may be without a second look. */
const FAR_MS = 7 * 86_400_000;
/**
 * A typed time that looks like a wrong date: the contest's own times are not known (they are checked when they are),
 * and it is more than a week from every other QSO in this log. `also` is the time the QSO had before a fix.
 */
function farFrom(log: Log, s: Session, ts: string, but = 0, also?: string): string | null {
  if (s.from) return null;
  const others = (log.db.prepare('SELECT ts FROM contest_qsos WHERE session = ? AND id != ?').all(s.id, but) as { ts: string }[]).map((r) => r.ts);
  if (also) others.push(also);
  const t = Date.parse(ts);
  return others.length && others.every((x) => Math.abs(Date.parse(x) - t) > FAR_MS) ? `${stamp(ts)} is more than a week from the other QSOs in this contest log` : null;
}

/** Spots on one band, marked Dupe (worked), Mult (would add one) or New, by frequency. */
export function bandMap(log: Log, s: Session, band: string) {
  const d = contestDef(s.def)!;
  const list = scored(log, s);
  const have = new Set(list.flatMap((q) => q.mults));
  const me = meOf(log, d, s);
  const worked = list.filter((q) => !q.dupe && !q.out);
  const byCall = new Map<string, { call: string; freq: number; mode: string; tag: 'Dupe' | 'Mult' | 'New'; time: string }>();
  for (const sp of currentSpots()) {
    if (sp.band !== band || sp.call === s.callsign) continue;
    if (byCall.has(sp.call)) continue;
    const fam = famOf(sp.mode || 'CW');
    if (sp.mode && modeProblem(d, sp.mode.toUpperCase(), fam)) continue; // FT8 in a CW and phone contest
    const them = stationOf(log, sp.call);
    const dupe = worked.some((w) => dupeOf(d, { call: sp.call, band, fam, sent: s.sent }, w));
    // what they will send is not known yet: a US station's state shows as a new multiplier only once it is copied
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
  const counted = list.filter((q) => !q.out);
  const fam = sessionFam(s, counted.map((q) => q.fam));
  const catMode = fam === 'CW' ? 'CW' : fam === 'PH' ? 'SSB' : fam === 'DG' ? (counted.length && counted.every((q) => q.mode.toUpperCase() === 'RTTY') ? 'RTTY' : 'DIGI') : 'MIXED';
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
    // X-QSO: in the log, not claimed (outside the contest, a mode that does not count)
    if (q.out === GONE) continue;
    lines.push(`${q.out ? 'X-QSO' : 'QSO'}: ${fq.padStart(5)} ${CAB_MODE(q.mode)} ${t.toISOString().slice(0, 10)} ${t.toISOString().slice(11, 16).replace(':', '')} ${s.callsign.padEnd(13)} ${ex(d.sent, q.sent)} ${q.call.padEnd(13)} ${ex(d.rcvd, q.rcvd)}`.trimEnd());
  }
  lines.push('END-OF-LOG:');
  return lines.map(oneLine).join('\r\n') + '\r\n';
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
const typedOf = (v: string | null): Record<string, string> => { try { return v ? (JSON.parse(v) as Record<string, string>) : {}; } catch { return {}; } };
const obj = async (c: Ctx) => { const b = await c.body(); return (b && typeof b === 'object' ? b : {}) as Record<string, unknown>; };
const wrap = (fn: (c: Ctx) => unknown) => async (c: Ctx) => {
  try { return await fn(c); } catch (e) { if (e instanceof Bad) return new Reply(422, { error: e.message, ...(e instanceof Ask ? { confirm: true } : {}) }); throw e; }
};
const S = (rest = '') => new RegExp(`^/api/contest/sessions/(?<id>\\d+)${rest}$`);

export const contest: Feature = {
  name: 'contest',
  schema: `
CREATE TABLE IF NOT EXISTS contest_sessions (
  id INTEGER PRIMARY KEY, def TEXT NOT NULL, title TEXT NOT NULL, cabrillo TEXT NOT NULL, station TEXT NOT NULL, callsign TEXT NOT NULL,
  sent TEXT NOT NULL, category TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT, created_at TEXT NOT NULL, from_at TEXT, to_at TEXT
);
CREATE TABLE IF NOT EXISTS contest_qsos (
  id INTEGER PRIMARY KEY, session INTEGER NOT NULL REFERENCES contest_sessions(id) ON DELETE CASCADE, ts TEXT NOT NULL, call TEXT NOT NULL,
  band TEXT NOT NULL, mode TEXT NOT NULL, freq REAL, sent TEXT NOT NULL, rcvd TEXT NOT NULL, qso_id INTEGER, created_main INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS contest_qsos_session ON contest_qsos(session, ts);
CREATE INDEX IF NOT EXISTS contest_qsos_call ON contest_qsos(call);
${idHighSchema('contest_sessions')}
${idHighSchema('contest_qsos')}`,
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
    { method: 'POST', path: '/api/contest/sessions', handle: wrap(async (c) => windowed(c.log, createSession(c.cfg, c.log, await obj(c)))) },
    { method: 'GET', path: S(), handle: wrap(async (c) => sessionView(c.log, await windowed(c.log, idOf(c)))) },
    { method: 'PUT', path: S(), handle: wrap(async (c) => updateSession(c.log, idOf(c).id, await obj(c))) },
    {
      method: 'DELETE', path: S(), handle: wrap((c) => {
        const s = idOf(c);
        inTx(c.log.db, () => {
          c.log.db.prepare('DELETE FROM contest_qsos WHERE session = ?').run(s.id);
          c.log.db.prepare('DELETE FROM contest_sessions WHERE id = ?').run(s.id);
          c.log.db.prepare('DELETE FROM state WHERE k = ?').run(serialKey(s.id));
        });
        ASKED.get(c.log)?.delete(askKey(s));
        return { deleted: s.id, note: 'the main logbook keeps its copies of these QSOs' };
      }),
    },
    { method: 'POST', path: S('/qsos'), handle: wrap(async (c) => logQso(c.cfg, c.log, idOf(c), await obj(c))) },
    { method: 'PUT', path: S('/qsos/(?<qid>\\d+)'), handle: wrap(async (c) => editQso(c.cfg, c.log, idOf(c), Number(c.params.qid), await obj(c))) },
    { method: 'DELETE', path: S('/qsos/(?<qid>\\d+)'), handle: wrap((c) => deleteQso(c.log, idOf(c), Number(c.params.qid))) },
    { method: 'GET', path: S('/check'), handle: wrap((c) => check(c.log, idOf(c), c.url.searchParams.get('call') ?? '', up(c.url.searchParams.get('band')), c.url.searchParams.get('mode') ?? 'CW', typedOf(c.url.searchParams.get('rcvd')), Number(c.url.searchParams.get('freq')) || null)) },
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
