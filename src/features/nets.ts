// Nets & skeds: the area net directory and hamfest list (two published CSV sheets, fetched at most daily), the
// owner's own nets and skeds, follows, check-ins, and a calendar that expands every schedule into occurrences.
//
// Env: W1GIV_NET_DIRECTORY_CSV and W1GIV_HAMFEST_CSV (a URL, or a file path for offline use). Sheet times are
// read in W1GIV_DIRECTORY_TZ (default: the server's TZ); the calendar and your own nets use TZ (default UTC).
import { rollback } from '../dbsafe.js';
import { readFileSync } from 'node:fs';
import type { Log } from '../db.js';
import { clock, contests, type Contest } from '../extras.js';
import { bandFromFreq } from '../qso.js';
import { Reply, type Feature } from './types.js';
import { allPasses, observerFor } from './sats.js';
import {
  addDays, dayDiff, expand, firstTime, isDate, linkOf, localDate, localTime, netTime, parseDirectory, parseHamfests, parseRule, parseTime,
  ruleWeekday, validZone, weekday, type DirFreq, type DirNet, type Hamfest, type Rule,
} from './nets/parse.js';
import { FEED, readText, safeFetch } from '../net.js';

const DAY_MS = 86400000;
const UA = 'w1giv-station-manager';

const zoneFrom = (v: string | undefined, fallback = 'Etc/UTC') => (v && validZone(v) ? v : fallback);
/** Zone of the calendar and of the owner's own nets: the server's TZ, else UTC. */
export const calendarZone = () => zoneFrom(process.env.TZ);
/** Zone the directory and hamfest sheets are written in: W1GIV_DIRECTORY_TZ, else the server's own zone. */
export const directoryZone = () => zoneFrom(process.env.W1GIV_DIRECTORY_TZ, calendarZone());

const SCHEMA = `
CREATE TABLE IF NOT EXISTS nets_directory (
  key TEXT PRIMARY KEY, row INTEGER NOT NULL, day TEXT NOT NULL, time TEXT NOT NULL, name TEXT NOT NULL,
  sponsor TEXT NOT NULL, location TEXT NOT NULL, type TEXT NOT NULL, audio TEXT NOT NULL, freqs TEXT NOT NULL,
  info TEXT NOT NULL, last_checked TEXT NOT NULL, rule TEXT NOT NULL, flagged INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS nets_hamfests (
  key TEXT PRIMARY KEY, row INTEGER NOT NULL, state TEXT NOT NULL, date_text TEXT NOT NULL, start TEXT, end TEXT,
  time TEXT NOT NULL, name TEXT NOT NULL, location TEXT NOT NULL, address TEXT NOT NULL, price TEXT NOT NULL,
  website TEXT NOT NULL, comment TEXT NOT NULL, cancelled INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS nets_sources (
  source TEXT PRIMARY KEY, attempted_at TEXT, ok_at TEXT, error TEXT, rows INTEGER, updated TEXT
);
CREATE TABLE IF NOT EXISTS nets_mine (
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL DEFAULT 'net', name TEXT NOT NULL, freq TEXT NOT NULL DEFAULT '',
  mode TEXT NOT NULL DEFAULT '', tone TEXT NOT NULL DEFAULT '', recurrence TEXT NOT NULL, time TEXT NOT NULL DEFAULT '',
  duration_min INTEGER, ncs TEXT NOT NULL DEFAULT '', reminder_min INTEGER, notes TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT '', following INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS nets_follows (key TEXT PRIMARY KEY, name TEXT NOT NULL, followed_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS nets_checkins (
  id INTEGER PRIMARY KEY, at TEXT NOT NULL, source TEXT NOT NULL, ref TEXT NOT NULL, name TEXT NOT NULL,
  occurrence TEXT NOT NULL, heard TEXT NOT NULL DEFAULT '', notes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS nets_checkins_ref ON nets_checkins (source, ref, occurrence);
`;

// ─── Fetching the sheets ─────────────────────────────────────────────────────

type SourceName = 'directory' | 'hamfests';
const ENV: Record<SourceName, string> = { directory: 'W1GIV_NET_DIRECTORY_CSV', hamfests: 'W1GIV_HAMFEST_CSV' };

export interface SourceState { configured: boolean; attemptedAt: string | null; okAt: string | null; error: string | null; rows: number | null; updated: string | null }

export function sourceState(log: Log, source: SourceName): SourceState {
  const r = log.db.prepare('SELECT * FROM nets_sources WHERE source = ?').get(source) as Record<string, string | number | null> | undefined;
  return {
    configured: !!process.env[ENV[source]],
    attemptedAt: (r?.attempted_at as string) ?? null, okAt: (r?.ok_at as string) ?? null, error: (r?.error as string) ?? null,
    rows: (r?.rows as number) ?? null, updated: (r?.updated as string) ?? null,
  };
}

/** Due when the last good copy is a day old; after a failure, try again after 3 hours, never more often. */
export function due(s: Pick<SourceState, 'attemptedAt' | 'okAt' | 'error'>, now: Date): boolean {
  const t = now.getTime();
  if (!s.attemptedAt) return true;
  if (s.okAt && t - Date.parse(s.okAt) < DAY_MS) return false;
  return t - Date.parse(s.attemptedAt) >= (s.error ? 3 * 3600000 : DAY_MS);
}

async function readSource(where: string, fetchImpl: typeof fetch): Promise<string> {
  if (!/^https?:\/\//i.test(where)) return readFileSync(where, 'utf8');
  const res = await safeFetch(where, { headers: { 'User-Agent': UA, Accept: 'text/csv' }, signal: AbortSignal.timeout(30_000) }, fetchImpl);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  if ((res.headers.get('content-type') ?? '').includes('text/html')) throw new Error('got a web page, not CSV (is the sheet still published?)');
  return readText(res, FEED);
}

export function storeDirectory(log: Log, text: string, now = new Date()): number {
  const { nets, updated } = parseDirectory(text);
  if (!nets.length) throw new Error('no nets found in the sheet');
  const db = log.db;
  const ins = db.prepare(`INSERT INTO nets_directory (key, row, day, time, name, sponsor, location, type, audio, freqs, info, last_checked, rule, flagged)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  db.exec('BEGIN');
  try {
    db.exec('DELETE FROM nets_directory');
    for (const n of nets) ins.run(n.key, n.row, n.day, n.time, n.name, n.sponsor, n.location, n.type, n.audio, JSON.stringify(n.freqs), n.info, n.lastChecked, JSON.stringify(n.rule), n.flagged ? 1 : 0);
    // A followed net whose row changed (new time, new frequency) keeps its follow when its name is still unique.
    const keys = new Set(nets.map((n) => n.key));
    for (const f of db.prepare('SELECT key, name FROM nets_follows').all() as { key: string; name: string }[]) {
      if (keys.has(f.key)) continue;
      const same = nets.filter((n) => n.name.toLowerCase() === f.name.toLowerCase());
      if (same.length === 1 && !db.prepare('SELECT 1 FROM nets_follows WHERE key = ?').get(same[0]!.key)) {
        db.prepare('UPDATE nets_follows SET key = ? WHERE key = ?').run(same[0]!.key, f.key);
        db.prepare("UPDATE nets_checkins SET ref = ? WHERE source = 'directory' AND ref = ?").run(same[0]!.key, f.key);
      }
    }
    markOk(log, 'directory', nets.length, updated ?? null, now);
    db.exec('COMMIT');
  } catch (e) { rollback(db); throw e; }
  return nets.length;
}

export function storeHamfests(log: Log, text: string, now = new Date()): number {
  const list = parseHamfests(text);
  if (!list.length) throw new Error('no hamfests found in the sheet');
  const db = log.db;
  const ins = db.prepare(`INSERT INTO nets_hamfests (key, row, state, date_text, start, end, time, name, location, address, price, website, comment, cancelled)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`);
  db.exec('BEGIN');
  try {
    db.exec('DELETE FROM nets_hamfests');
    for (const h of list) ins.run(h.key, h.row, h.state, h.dateText, h.start, h.end, h.time, h.name, h.location, h.address, h.price, h.website, h.comment, h.cancelled ? 1 : 0);
    markOk(log, 'hamfests', list.length, null, now);
    db.exec('COMMIT');
  } catch (e) { rollback(db); throw e; }
  return list.length;
}

function markOk(log: Log, source: SourceName, rows: number, updated: string | null, now: Date) {
  const at = now.toISOString();
  log.db.prepare(`INSERT INTO nets_sources (source, attempted_at, ok_at, error, rows, updated) VALUES (?, ?, ?, NULL, ?, ?)
    ON CONFLICT(source) DO UPDATE SET attempted_at = excluded.attempted_at, ok_at = excluded.ok_at, error = NULL, rows = excluded.rows, updated = excluded.updated`)
    .run(source, at, at, rows, updated);
}

function markFailed(log: Log, source: SourceName, error: string, now: Date) {
  log.db.prepare(`INSERT INTO nets_sources (source, attempted_at, error) VALUES (?, ?, ?)
    ON CONFLICT(source) DO UPDATE SET attempted_at = excluded.attempted_at, error = excluded.error`).run(source, now.toISOString(), error);
}

/** Fetch one sheet if it is due (or `force`); a failure keeps the last good copy and records the error. */
export async function refresh(log: Log, source: SourceName, opts: { force?: boolean; fetchImpl?: typeof fetch; now?: Date } = {}): Promise<void> {
  const where = process.env[ENV[source]];
  if (!where) return;
  const now = opts.now ?? new Date();
  if (!opts.force && !due(sourceState(log, source), now)) return;
  try {
    const text = await readSource(where, opts.fetchImpl ?? fetch);
    if (source === 'directory') storeDirectory(log, text, now); else storeHamfests(log, text, now);
  } catch (e) {
    markFailed(log, source, (e as Error).message, now);
  }
}

// ─── Reading back ────────────────────────────────────────────────────────────

interface DirRow { key: string; row: number; day: string; time: string; name: string; sponsor: string; location: string; type: string; audio: string; freqs: string; info: string; last_checked: string; rule: string; flagged: number }

function dirNet(r: DirRow): DirNet {
  return {
    key: r.key, row: r.row, day: r.day, time: r.time, name: r.name, sponsor: r.sponsor, location: r.location, type: r.type, audio: r.audio,
    freqs: JSON.parse(r.freqs) as DirFreq[], info: r.info, lastChecked: r.last_checked, rule: JSON.parse(r.rule) as Rule, flagged: !!r.flagged,
  };
}

/** "146.940" "-" "107.2" as "146.940- · 107.2 Hz"; a mode in the PL column ("SSB", "CW") stays as is. */
export function freqText(f: Pick<DirFreq, 'freq' | 'offset' | 'pl'>): string {
  let head = f.freq.trim();
  const off = f.offset.trim();
  if (off === '-' || off === '+') head += off;
  else if (off) head += ` ${off}`;
  const parts = [head];
  const pl = f.pl.trim();
  if (/^\d+(\.\d+)?$/.test(pl)) parts.push(`${pl} Hz`);
  else if (/^(smplx|simplex)$/i.test(pl)) parts.push('simplex');
  else if (pl) parts.push(pl);
  return parts.join(' · ');
}

export interface DirectoryEntry {
  key: string; name: string; day: string; time: string; at: string | null; sponsor: string; location: string; type: string;
  freqs: (DirFreq & { text: string; band?: string })[]; bands: string[]; info: string; links: string[]; lastChecked: string;
  schedule: Rule['kind']; flagged: boolean; following: boolean;
}

function entry(n: DirNet, followed: Set<string>): DirectoryEntry {
  const freqs = n.freqs.map((f) => ({ ...f, text: freqText(f), band: bandFromFreq(f.freq.trim()) }));
  const links = [...new Set([n.info, ...n.freqs.map((f) => f.link)].map((s) => linkOf(s)).filter((s): s is string => !!s))];
  return {
    key: n.key, name: n.name, day: n.day, time: n.time, at: netTime(n), sponsor: n.sponsor, location: n.location, type: n.type,
    freqs, bands: [...new Set(freqs.map((f) => f.band).filter((b): b is string => !!b))], info: n.info, links, lastChecked: n.lastChecked,
    schedule: n.rule.kind, flagged: n.flagged, following: followed.has(n.key),
  };
}

const followedKeys = (log: Log) => new Set((log.db.prepare('SELECT key FROM nets_follows').all() as { key: string }[]).map((r) => r.key));
const allNets = (log: Log) => (log.db.prepare('SELECT * FROM nets_directory ORDER BY row').all() as unknown as DirRow[]).map(dirNet);

const DOWS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'];

/** The whole directory, searchable: q (name, sponsor, location, type, frequency), day (mon..sun or 0..6), band ("2m"). */
export function directory(log: Log, opts: { q?: string; day?: string; band?: string } = {}): DirectoryEntry[] {
  const followed = followedKeys(log);
  let list = allNets(log).map((n) => ({ n, e: entry(n, followed) }));
  const q = opts.q?.trim().toLowerCase();
  if (q) list = list.filter(({ e }) => [e.name, e.sponsor, e.location, e.type, e.day, e.info, ...e.freqs.map((f) => `${f.freq} ${f.label} ${f.location}`)].join(' ').toLowerCase().includes(q));
  if (opts.day) {
    const d = /^\d$/.test(opts.day) ? Number(opts.day) : DOWS.indexOf(opts.day.toLowerCase().slice(0, 3));
    if (d >= 0) list = list.filter(({ n }) => ruleWeekday(n.rule, d));
  }
  if (opts.band) {
    const b = opts.band.toLowerCase();
    list = list.filter(({ e }) => e.bands.some((x) => x.toLowerCase() === b));
  }
  return list.map(({ e }) => e);
}

interface HamRow { key: string; row: number; state: string; date_text: string; start: string | null; end: string | null; time: string; name: string; location: string; address: string; price: string; website: string; comment: string; cancelled: number }
export type HamfestEntry = Omit<Hamfest, 'row'> & { link?: string };

export function hamfests(log: Log, opts: { upcoming?: boolean; today?: string } = {}): HamfestEntry[] {
  const rows = log.db.prepare('SELECT * FROM nets_hamfests ORDER BY start IS NULL, start, row').all() as unknown as HamRow[];
  const today = opts.today ?? localDate(clock().getTime(), directoryZone());
  return rows
    .filter((r) => !opts.upcoming || (r.end !== null && r.end >= today))
    .map((r) => ({
      key: r.key, state: r.state, dateText: r.date_text, start: r.start, end: r.end, time: r.time, name: r.name, location: r.location,
      address: r.address, price: r.price, website: r.website, link: linkOf(r.website), comment: r.comment, cancelled: !!r.cancelled,
    }));
}

// ─── The owner's nets and skeds ──────────────────────────────────────────────

export interface MyNet {
  id: number; kind: 'net' | 'sked'; name: string; freq: string; mode: string; tone: string; recurrence: string; time: string;
  durationMin: number | null; ncs: string; reminderMin: number | null; notes: string; status: string; following: boolean;
  createdAt: string; updatedAt: string; rule: Rule['kind'];
}

interface MineRow { id: number; kind: string; name: string; freq: string; mode: string; tone: string; recurrence: string; time: string; duration_min: number | null; ncs: string; reminder_min: number | null; notes: string; status: string; following: number; created_at: string; updated_at: string }

const myNet = (r: MineRow): MyNet => ({
  id: r.id, kind: r.kind === 'sked' ? 'sked' : 'net', name: r.name, freq: r.freq, mode: r.mode, tone: r.tone, recurrence: r.recurrence,
  time: r.time, durationMin: r.duration_min, ncs: r.ncs, reminderMin: r.reminder_min, notes: r.notes, status: r.status,
  following: !!r.following, createdAt: r.created_at, updatedAt: r.updated_at, rule: parseRule(r.recurrence).kind,
});

export const mine = (log: Log): MyNet[] => (log.db.prepare('SELECT * FROM nets_mine ORDER BY kind, name').all() as unknown as MineRow[]).map(myNet);
const mineOne = (log: Log, id: number) => {
  const r = log.db.prepare('SELECT * FROM nets_mine WHERE id = ?').get(id) as MineRow | undefined;
  return r ? myNet(r) : undefined;
};

type MineValues = Omit<MyNet, 'id' | 'createdAt' | 'updatedAt' | 'rule'>;
const str = (v: unknown, max = 500) => (v === undefined || v === null ? '' : String(v).trim().slice(0, max));
const intOrNull = (v: unknown) => (v === undefined || v === null || v === '' ? null : Number.isFinite(Number(v)) && Number(v) >= 0 ? Math.round(Number(v)) : NaN);

/** Validate a create/update body (an update only changes the fields it sends); returns the values or the problems. */
export function mineValues(b: Record<string, unknown>, prev?: MyNet): { values?: MineValues; problems?: string[] } {
  const pick = <K extends keyof MyNet>(k: K, fallback: unknown): unknown => (k in b ? b[k] : prev ? prev[k] : fallback);
  const problems: string[] = [];
  const kind = str(pick('kind', 'net'));
  if (kind !== 'net' && kind !== 'sked') problems.push('kind must be net or sked');
  const name = str(pick('name', ''), 120);
  if (!name) problems.push('name is required');
  const recurrence = str(pick('recurrence', ''), 120);
  if (!recurrence) problems.push('recurrence is required (e.g. "Tuesday", "1st & 3rd Sunday", or a date for a sked)');
  else if (parseRule(recurrence).kind === 'unparsed') problems.push(`recurrence "${recurrence}" is not understood`);
  const rawTime = str(pick('time', ''), 20);
  const time = rawTime ? parseTime(rawTime) : '';
  if (time === undefined) problems.push(`time "${rawTime}" is not a time (use 20:00 or 8:00PM)`);
  const durationMin = intOrNull(pick('durationMin', null));
  const reminderMin = intOrNull(pick('reminderMin', null));
  if (Number.isNaN(durationMin)) problems.push('durationMin must be a whole number of minutes');
  if (Number.isNaN(reminderMin)) problems.push('reminderMin must be a whole number of minutes');
  const status = str(pick('status', ''), 20).toLowerCase();
  if (status && !['proposed', 'confirmed', 'cancelled'].includes(status)) problems.push('status must be proposed, confirmed or cancelled');
  if (problems.length) return { problems };
  const following = pick('following', true);
  return {
    values: {
      kind: kind as 'net' | 'sked', name, freq: str(pick('freq', ''), 60), mode: str(pick('mode', ''), 30), tone: str(pick('tone', ''), 30),
      recurrence, time: time ?? '', durationMin, ncs: str(pick('ncs', ''), 60).toUpperCase(), reminderMin, notes: str(pick('notes', ''), 2000),
      status, following: following !== false && following !== 'false' && following !== 0,
    },
  };
}

function saveMine(log: Log, v: MineValues, id?: number): MyNet {
  const now = clock().toISOString();
  const args = [v.kind, v.name, v.freq, v.mode, v.tone, v.recurrence, v.time, v.durationMin, v.ncs, v.reminderMin, v.notes, v.status, v.following ? 1 : 0, now] as const;
  if (id === undefined) {
    const r = log.db.prepare(`INSERT INTO nets_mine (kind, name, freq, mode, tone, recurrence, time, duration_min, ncs, reminder_min, notes, status, following, updated_at, created_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(...args, now);
    return mineOne(log, Number(r.lastInsertRowid))!;
  }
  log.db.prepare(`UPDATE nets_mine SET kind = ?, name = ?, freq = ?, mode = ?, tone = ?, recurrence = ?, time = ?, duration_min = ?, ncs = ?,
    reminder_min = ?, notes = ?, status = ?, following = ?, updated_at = ? WHERE id = ?`).run(...args, id);
  return mineOne(log, id)!;
}

// ─── Check-ins ───────────────────────────────────────────────────────────────

export interface Checkin { id: number; at: string; source: string; ref: string; name: string; occurrence: string; heard: string; notes: string }

/** Record a check-in for one occurrence; a second call for the same occurrence adds the heard list and notes to it. */
export function checkIn(log: Log, b: Record<string, unknown>, now = clock()): Checkin | { problems: string[] } {
  const source = str(b.source), ref = str(b.ref), occurrence = str(b.occurrence, 40) || now.toISOString();
  const problems: string[] = [];
  if (source !== 'directory' && source !== 'mine') problems.push('source must be directory or mine');
  if (!ref) problems.push('ref is required');
  let name = str(b.name, 200);
  if (source === 'directory' && ref) {
    const r = log.db.prepare('SELECT name FROM nets_directory WHERE key = ?').get(ref) as { name: string } | undefined;
    if (!r) problems.push('no such directory net');
    name = r?.name ?? name;
  }
  if (source === 'mine' && ref) {
    const r = mineOne(log, Number(ref));
    if (!r) problems.push('no such net');
    name = r?.name ?? name;
  }
  if (problems.length) return { problems };
  const heard = str(b.heard, 20000), notes = str(b.notes, 2000);
  const prev = log.db.prepare('SELECT * FROM nets_checkins WHERE source = ? AND ref = ? AND occurrence = ? ORDER BY id DESC LIMIT 1').get(source, ref, occurrence) as Checkin | undefined;
  if (prev) {
    log.db.prepare('UPDATE nets_checkins SET heard = ?, notes = ? WHERE id = ?').run(heard || prev.heard, notes || prev.notes, prev.id);
    return log.db.prepare('SELECT * FROM nets_checkins WHERE id = ?').get(prev.id) as unknown as Checkin;
  }
  const r = log.db.prepare('INSERT INTO nets_checkins (at, source, ref, name, occurrence, heard, notes) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .run(now.toISOString(), source, ref, name, occurrence, heard, notes);
  return log.db.prepare('SELECT * FROM nets_checkins WHERE id = ?').get(Number(r.lastInsertRowid)) as unknown as Checkin;
}

// ─── Calendar ────────────────────────────────────────────────────────────────

export type Kind = 'net' | 'sked' | 'contest' | 'hamfest' | 'sat';
export interface CalEvent {
  id: string; kind: Kind; source: 'directory' | 'mine' | 'contest' | 'hamfest' | 'sats'; ref: string; title: string;
  /** Local date and time in the calendar zone; endDate for events spanning days. time null = all day / untimed. */
  date: string; endDate?: string; time: string | null; endTime?: string | null;
  start: string | null; end: string | null;
  /** The key a check-in for this occurrence is stored under. */
  occurrence: string;
  freq?: string; freqs?: string[]; mode?: string; tone?: string; ncs?: string; reminderMin?: number | null; notes?: string;
  status?: string; sponsor?: string; location?: string; address?: string; type?: string; info?: string; links?: string[];
  price?: string; timeText?: string; cancelled?: boolean; schedule?: string;
  /** a net you follow, or one of your own */ following?: boolean;
  checkins?: { count: number; of: number; last: string | null };
  checkedIn?: Checkin | null;
}

interface Series { source: 'directory' | 'mine'; ref: string; kind: 'net' | 'sked'; title: string; rule: Rule; time: string | null; zone: string; durationMin: number | null; since: string; base: Partial<CalEvent> }

/** Followed nets and your own nets and skeds; with `all`, every directory net that has a time too (Up next). */
function series(log: Log, all = false): Series[] {
  const out: Series[] = [];
  const follows = new Map((log.db.prepare('SELECT key, followed_at FROM nets_follows').all() as { key: string; followed_at: string }[]).map((r) => [r.key, r.followed_at]));
  const followed = new Set(follows.keys());
  for (const n of allNets(log)) {
    if (!followed.has(n.key) && !(all && netTime(n))) continue;
    const e = entry(n, followed);
    out.push({
      source: 'directory', ref: n.key, kind: 'net', title: n.name, rule: n.rule, time: netTime(n), zone: directoryZone(), durationMin: null, since: follows.get(n.key) ?? '',
      base: { following: e.following, freq: e.freqs[0]?.text, freqs: e.freqs.map((f) => (f.label ? `${f.text} (${f.label})` : f.text)), sponsor: n.sponsor, location: n.location, type: n.type, info: n.info, links: e.links, schedule: n.day },
    });
  }
  for (const m of mine(log)) {
    if (!m.following) continue;
    out.push({
      source: 'mine', ref: String(m.id), kind: m.kind, title: m.name, rule: parseRule(m.recurrence), time: m.time || null, zone: calendarZone(), durationMin: m.durationMin, since: m.createdAt,
      base: { following: true, freq: m.freq, mode: m.mode, tone: m.tone, ncs: m.ncs, reminderMin: m.reminderMin, notes: m.notes, status: m.status, schedule: m.recurrence },
    });
  }
  return out;
}

/** One series' occurrences between two calendar-zone dates, as calendar events. */
function seriesEvents(s: Series, from: string, to: string, zone: string): CalEvent[] {
  // Expand a day wider in the series' own zone, then keep what lands inside the range in the calendar zone.
  return expand(s.rule, s.time, addDays(from, -1), addDays(to, 1), s.zone).flatMap((o) => {
    const date = o.start ? localDate(Date.parse(o.start), zone) : o.date;
    if (date < from || date > to) return [];
    const time = o.start ? localTime(Date.parse(o.start), zone) : null;
    const end = o.start && s.durationMin ? new Date(Date.parse(o.start) + s.durationMin * 60000).toISOString() : null;
    const occurrence = o.start ?? o.date;
    return [{ ...s.base, id: `${s.source}:${s.ref}:${occurrence}`, kind: s.kind, source: s.source, ref: s.ref, title: s.title, date, time, start: o.start, end, occurrence } as CalEvent];
  });
}

const checkinsFor = (log: Log, source: string, ref: string) =>
  log.db.prepare('SELECT * FROM nets_checkins WHERE source = ? AND ref = ? ORDER BY at').all(source, ref) as unknown as Checkin[];

/**
 * "14 of last 16": check-ins among the last 16 past occurrences (looking back up to 26 weeks), counting only
 * occurrences since the net was added or followed (or since the first check-in, if that is earlier).
 */
function checkinStats(s: Series, list: Checkin[], now: Date, zone: string) {
  const today = localDate(now.getTime(), zone);
  const sinceIso = [s.since, ...list.map((c) => c.occurrence), ...list.map((c) => c.at)].sort()[0]!;
  const sinceDay = localDate(Date.parse(sinceIso), zone);
  const past = seriesEvents(s, addDays(today, -182), today, zone)
    .filter((e) => e.date >= sinceDay && (e.start ? Date.parse(e.start) <= now.getTime() : e.date <= today)).slice(-16);
  const occ = new Set(list.map((c) => c.occurrence));
  return { count: past.filter((e) => occ.has(e.occurrence)).length, of: past.length, last: list.length ? list[list.length - 1]!.at : null };
}

function contestEvents(items: Contest[], from: string, to: string, zone: string): CalEvent[] {
  return items.flatMap((c) => {
    if (!c.start) return [];
    const s = Date.parse(c.start), e = c.end ? Date.parse(c.end) : s;
    const date = localDate(s, zone), endDate = localDate(Math.max(s, e - 1), zone);
    if (endDate < from || date > to) return [];
    return [{
      id: `contest:${c.title}:${c.start}`, kind: 'contest', source: 'contest', ref: c.link || c.title, title: c.title, date,
      endDate: endDate !== date ? endDate : undefined, time: localTime(s, zone), endTime: c.end ? localTime(e, zone) : null,
      start: c.start, end: c.end ?? null, occurrence: c.start, links: c.link ? [c.link] : [], timeText: c.when,
    } satisfies CalEvent];
  });
}

function hamfestEvents(list: HamfestEntry[], from: string, to: string): CalEvent[] {
  return list.flatMap((h) => {
    if (!h.start || !h.end || h.end < from || h.start > to) return [];
    const time = firstTime(h.time) ?? null;
    return [{
      id: `hamfest:${h.key}`, kind: 'hamfest', source: 'hamfest', ref: h.key, title: h.name, date: h.start, endDate: h.end !== h.start ? h.end : undefined,
      time, start: null, end: null, occurrence: h.start, location: h.location, address: h.address, price: h.price, timeText: h.time,
      links: h.link ? [h.link] : [], cancelled: h.cancelled, info: h.comment, schedule: h.dateText,
    } satisfies CalEvent];
  });
}

const order = (e: CalEvent) => `${e.date} ${e.time ?? '  '} ${e.kind === 'hamfest' || e.kind === 'contest' ? 0 : 1} ${e.title}`;

export interface Calendar { from: string; to: string; today: string; zone: string; events: CalEvent[]; contestsError?: string; directory: SourceState; hamfests: SourceState }

/** Followed directory nets, the owner's nets and skeds, hamfests and contests between two dates, as occurrences. */
/** The parts of a satellite pass the calendar shows (the sats feature supplies them). */
export interface SatPassLite { id: string; norad: number; sat: string; kind: string; mode: string; aos: string; los: string; maxEl: number; aosAz: number; losAz: number; active?: boolean }
/** Good passes only: satellites on the curated active list (FM or linear) that climb to 30 degrees or more. */
export const goodPass = (p: SatPassLite) => p.maxEl >= 30 && p.active !== false && (p.kind === 'FM' || p.kind === 'Linear');

/**
 * The passes the calendar shows. By default only the ones with a reminder set on the Satellites page: every good
 * pass of every active satellite is 15 or more a day, which buries the nets. passes=good adds all good passes.
 */
export function calendarPasses(log: Log, all: () => SatPassLite[], mode: string | null): SatPassLite[] {
  let picked: { norad: number; aos: string }[] = [];
  try { picked = log.db.prepare('SELECT norad, aos FROM reminders_sats').all() as { norad: number; aos: string }[]; } catch { /* no reminders table */ }
  if (mode !== 'good' && !picked.length) return [];
  const near = (p: SatPassLite) => picked.some((r) => r.norad === p.norad && Math.abs(Date.parse(r.aos) - Date.parse(p.aos)) < 120_000);
  return all().filter((p) => (mode === 'good' && goodPass(p)) || near(p));
}

export async function calendar(log: Log, opts: { from?: string; to?: string; view?: string; contestFeed?: () => Promise<Contest[]>; passes?: () => SatPassLite[] } = {}): Promise<Calendar> {
  const zone = calendarZone();
  const now = clock();
  const today = localDate(now.getTime(), zone);
  let from = opts.from && isDate(opts.from) ? opts.from : undefined;
  let to = opts.to && isDate(opts.to) ? opts.to : undefined;
  if (!from) {
    if (opts.view === 'month') { from = `${today.slice(0, 8)}01`; to ??= addDays(`${addDays(from, 40).slice(0, 8)}01`, -1); }
    else from = addDays(today, -((weekday(today) + 6) % 7));
  }
  to ??= addDays(from, 6);
  if (to < from) [from, to] = [to, from];
  if (dayDiff(from, to) > 400) to = addDays(from, 400);

  const events: CalEvent[] = [];
  for (const s of series(log)) {
    const list = checkinsFor(log, s.source, s.ref);
    const byOcc = new Map(list.map((c) => [c.occurrence, c]));
    const stats = s.kind === 'net' ? checkinStats(s, list, now, zone) : undefined;
    for (const e of seriesEvents(s, from, to, zone)) events.push({ ...e, checkins: stats, checkedIn: byOcc.get(e.occurrence) ?? null });
  }
  events.push(...hamfestEvents(hamfests(log), from, to));
  let contestsError: string | undefined;
  try {
    events.push(...contestEvents((await (opts.contestFeed ?? contests)()).filter((c) => c.major), from, to, zone));
  } catch (e) { contestsError = (e as Error).message; }
  if (opts.passes) {
    for (const p of opts.passes()) {
      const s = Date.parse(p.aos), e = Date.parse(p.los);
      const date = localDate(s, zone);
      if (date < from || date > to) continue;
      events.push({
        id: `sat:${p.id}`, kind: 'sat', source: 'sats', ref: String(p.norad), title: `${p.sat} pass`, date,
        time: localTime(s, zone), endTime: localTime(e, zone), start: p.aos, end: p.los, occurrence: p.aos,
        mode: p.mode, timeText: `Max ${Math.round(p.maxEl)}°, AOS az ${Math.round(p.aosAz)}°, LOS az ${Math.round(p.losAz)}°`, links: [],
      });
    }
  }
  events.sort((a, b) => order(a).localeCompare(order(b)));
  return { from, to, today, zone, events, contestsError, directory: sourceState(log, 'directory'), hamfests: sourceState(log, 'hamfests') };
}

/**
 * The next followed nets and skeds from now (14 days ahead), soonest first. One that started under 30 min ago counts.
 * With `all` (the Nets page's Up next): every directory net with a time as well, followed or not, each once (two days).
 */
export function upNext(log: Log, limit = 3, all = false): CalEvent[] {
  const zone = calendarZone();
  const now = clock();
  const today = localDate(now.getTime(), zone);
  const out: CalEvent[] = [];
  for (const s of series(log, all)) {
    for (const e of seriesEvents(s, today, addDays(today, all ? 2 : 14), zone)) {
      if (e.start ? Date.parse(e.start) >= now.getTime() - 30 * 60000 : e.date > today) out.push(e);
    }
  }
  out.sort((a, b) => (a.start ?? `${a.date}T23:59`).localeCompare(b.start ?? `${b.date}T23:59`));
  // Up next lists each net once, at its next time (a daily net would fill it otherwise)
  const seen = new Set<string>();
  const list = all ? out.filter((e) => !seen.has(`${e.source}:${e.ref}`) && !!seen.add(`${e.source}:${e.ref}`)) : out;
  return list.slice(0, Math.max(1, Math.min(limit, 50)));
}

// ─── Feature ─────────────────────────────────────────────────────────────────

const bad = (problems: string[]) => new Reply(422, { error: problems.join('; '), problems });
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === 'object' && !Array.isArray(v) ? v as Record<string, unknown> : {});

export const nets: Feature = {
  name: 'nets',
  schema: SCHEMA,
  routes: [
    { method: 'GET', path: '/api/nets/calendar', handle: ({ cfg, log, url }) => calendar(log, {
      from: url.searchParams.get('from') ?? undefined, to: url.searchParams.get('to') ?? undefined, view: url.searchParams.get('view') ?? undefined,
      // passes are predicted 72 h ahead: orbital elements get less accurate beyond that
      passes: () => calendarPasses(log, () => { const o = observerFor(cfg); return o ? allPasses(log, o.obs, 72, clock().getTime()) : []; }, url.searchParams.get('passes')),
    }) },
    { method: 'GET', path: '/api/nets/next', handle: ({ log, url }) => upNext(log, Number(url.searchParams.get('limit') ?? 3) || 3, url.searchParams.get('all') === '1') },
    {
      method: 'GET', path: '/api/nets/directory', handle: ({ log, url }) => {
        const p = url.searchParams;
        return { nets: directory(log, { q: p.get('q') ?? undefined, day: p.get('day') ?? undefined, band: p.get('band') ?? undefined }), source: sourceState(log, 'directory') };
      },
    },
    {
      method: 'POST', path: /^\/api\/nets\/directory\/(?<key>[\w-]+)\/follow$/, handle: ({ log, params }) => {
        const r = log.db.prepare('SELECT name FROM nets_directory WHERE key = ?').get(params.key!) as { name: string } | undefined;
        if (!r) return new Reply(404, { error: 'no such directory net' });
        log.db.prepare('INSERT INTO nets_follows (key, name, followed_at) VALUES (?, ?, ?) ON CONFLICT(key) DO NOTHING').run(params.key!, r.name, clock().toISOString());
        return { key: params.key, following: true };
      },
    },
    {
      method: 'DELETE', path: /^\/api\/nets\/directory\/(?<key>[\w-]+)\/follow$/, handle: ({ log, params }) => {
        log.db.prepare('DELETE FROM nets_follows WHERE key = ?').run(params.key!);
        return { key: params.key, following: false };
      },
    },
    { method: 'GET', path: '/api/nets/mine', handle: ({ log }) => mine(log) },
    {
      method: 'POST', path: '/api/nets/mine', handle: async ({ log, body }) => {
        const { values, problems } = mineValues(obj(await body()));
        return problems ? bad(problems) : saveMine(log, values!);
      },
    },
    {
      method: 'PUT', path: /^\/api\/nets\/mine\/(?<id>\d+)$/, handle: async ({ log, params, body }) => {
        const prev = mineOne(log, Number(params.id));
        if (!prev) return new Reply(404, { error: 'no such net' });
        const { values, problems } = mineValues(obj(await body()), prev);
        return problems ? bad(problems) : saveMine(log, values!, prev.id);
      },
    },
    {
      method: 'DELETE', path: /^\/api\/nets\/mine\/(?<id>\d+)$/, handle: ({ log, params }) => {
        const r = log.db.prepare('DELETE FROM nets_mine WHERE id = ?').run(Number(params.id));
        return r.changes ? { deleted: Number(params.id) } : new Reply(404, { error: 'no such net' });
      },
    },
    {
      method: 'GET', path: '/api/nets/checkins', handle: ({ log, url }) => {
        const p = url.searchParams;
        const limit = Math.min(Number(p.get('limit') ?? 100) || 100, 1000);
        if (p.get('source') && p.get('ref')) return log.db.prepare('SELECT * FROM nets_checkins WHERE source = ? AND ref = ? ORDER BY at DESC LIMIT ?').all(p.get('source')!, p.get('ref')!, limit);
        return log.db.prepare('SELECT * FROM nets_checkins ORDER BY at DESC LIMIT ?').all(limit);
      },
    },
    {
      method: 'POST', path: '/api/nets/checkins', handle: async ({ log, body }) => {
        const r = checkIn(log, obj(await body()));
        return 'problems' in r ? bad(r.problems) : r;
      },
    },
    {
      method: 'GET', path: '/api/hamfests', handle: ({ log, url }) => {
        const up = url.searchParams.get('upcoming');
        return { hamfests: hamfests(log, { upcoming: up === '1' || up === 'true' }), source: sourceState(log, 'hamfests') };
      },
    },
  ],
  start(_cfg, log) {
    if (!process.env.W1GIV_NET_DIRECTORY_CSV && !process.env.W1GIV_HAMFEST_CSV) return;
    const tick = () => { void refresh(log, 'directory').then(() => refresh(log, 'hamfests')).catch((e: Error) => console.error(`nets: ${e.message}`)); };
    tick();
    const t = setInterval(tick, 30 * 60000);
    t.unref();
    return () => clearInterval(t);
  },
};
