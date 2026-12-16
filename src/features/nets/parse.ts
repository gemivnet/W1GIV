// Pure parsing for the nets feature: CSV, the net directory and hamfest sheets, recurrence rules and time zones.
// No I/O here, so tests can feed it fixture text.
import { createHash } from 'node:crypto';

// ─── CSV ─────────────────────────────────────────────────────────────────────

/** RFC 4180 CSV: quoted fields may hold commas, doubled quotes and newlines. */
export function parseCsv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let quoted = false;
  const s = text.replace(/^\uFEFF/, '');
  for (let i = 0; i < s.length; i++) {
    const c = s[i]!;
    if (quoted) {
      if (c === '"') {
        if (s[i + 1] === '"') { field += '"'; i++; } else quoted = false;
      } else field += c;
    } else if (c === '"') quoted = true;
    else if (c === ',') { row.push(field); field = ''; }
    else if (c === '\n' || c === '\r') {
      if (c === '\r' && s[i + 1] === '\n') i++;
      row.push(field); rows.push(row); row = []; field = '';
    } else field += c;
  }
  if (field !== '' || row.length) { row.push(field); rows.push(row); }
  return rows;
}

const clean = (s: string | undefined) => (s ?? '').replace(/\s+/g, ' ').trim();

// ─── Dates and time zones ────────────────────────────────────────────────────

export const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'];
/** "Sept", "June", "Dec." to 1..12, else 0. */
export function monthNum(s: string): number {
  const t = s.toLowerCase().replace(/\.$/, '');
  if (t.length < 3) return 0;
  const i = MONTHS.indexOf(t.slice(0, 3));
  if (i < 0) return 0;
  const full = ['january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october', 'november', 'december'][i]!;
  return full.startsWith(t) || t === 'sept' ? i + 1 : 0;
}

const pad = (n: number) => String(n).padStart(2, '0');
export const ymd = (y: number, m: number, d: number) => `${y}-${pad(m)}-${pad(d)}`;
const utcOf = (date: string) => Date.UTC(+date.slice(0, 4), +date.slice(5, 7) - 1, +date.slice(8, 10));
export function addDays(date: string, n: number): string {
  const d = new Date(utcOf(date) + n * 86400000);
  return ymd(d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDate());
}
/** 0 = Sunday. */
export const weekday = (date: string) => new Date(utcOf(date)).getUTCDay();
export const daysInMonth = (y: number, m: number) => new Date(Date.UTC(y, m, 0)).getUTCDate();
export const isDate = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(utcOf(s));
export const dayDiff = (a: string, b: string) => Math.round((utcOf(b) - utcOf(a)) / 86400000);

const fmts = new Map<string, Intl.DateTimeFormat>();
function zoneParts(ms: number, zone: string) {
  let f = fmts.get(zone);
  if (!f) {
    f = new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' });
    fmts.set(zone, f);
  }
  const p: Record<string, number> = {};
  for (const x of f.formatToParts(new Date(ms))) if (x.type !== 'literal') p[x.type] = Number(x.value);
  return { y: p.year!, m: p.month!, d: p.day!, h: p.hour! % 24, mi: p.minute!, s: p.second! };
}
/** The calendar date ("YYYY-MM-DD") of an instant in a zone. */
export function localDate(ms: number, zone: string): string {
  const p = zoneParts(ms, zone);
  return ymd(p.y, p.m, p.d);
}
/** The wall-clock time ("HH:MM") of an instant in a zone. */
export function localTime(ms: number, zone: string): string {
  const p = zoneParts(ms, zone);
  return `${pad(p.h)}:${pad(p.mi)}`;
}
function offsetMs(ms: number, zone: string): number {
  const p = zoneParts(ms, zone);
  return Date.UTC(p.y, p.m - 1, p.d, p.h, p.mi, p.s) - Math.floor(ms / 1000) * 1000;
}
/** A wall-clock date and time in a zone to an instant (DST aware; a time skipped by DST moves forward). */
export function zonedInstant(date: string, hhmm: string, zone: string): Date {
  const guess = utcOf(date) + (Number(hhmm.slice(0, 2)) * 60 + Number(hhmm.slice(3, 5))) * 60000;
  const off = offsetMs(guess, zone);
  let t = guess - off;
  const off2 = offsetMs(t, zone);
  // Use the second offset only if it is consistent; otherwise the wall time falls in a DST gap and t (an hour
  // later on the clock) stands.
  if (off2 !== off && offsetMs(guess - off2, zone) === off2) t = guess - off2;
  return new Date(t);
}
export function validZone(zone: string): boolean {
  try { new Intl.DateTimeFormat('en', { timeZone: zone }); return true; } catch { return false; }
}

/** "8:00PM", "7:00 AM", "3PM", "12:00AM", "20:00" to "HH:MM"; undefined when it is not a time. */
export function parseTime(s: string | undefined): string | undefined {
  const t = clean(s).toLowerCase();
  let m = t.match(/^(\d{1,2})(?::(\d{2}))?\s*([ap])\.?\s*m?\.?$/);
  if (m) {
    let h = Number(m[1]);
    const mi = Number(m[2] ?? 0);
    if (h < 1 || h > 12 || mi > 59) return undefined;
    if (m[3] === 'a' && h === 12) h = 0;
    if (m[3] === 'p' && h !== 12) h += 12;
    return `${pad(h)}:${pad(mi)}`;
  }
  m = t.match(/^(\d{1,2}):(\d{2})$/);
  if (m && Number(m[1]) < 24 && Number(m[2]) < 60) return `${pad(Number(m[1]))}:${m[2]}`;
  return undefined;
}
/** The first clock time anywhere in a string ("Fri 3PM Sat 7AM-3PM" gives 15:00). */
export function firstTime(s: string): string | undefined {
  const m = s.match(/(\d{1,2})(?::(\d{2}))?\s*([ap])\.?m/i);
  return m ? parseTime(`${m[1]}:${m[2] ?? '00'}${m[3]}m`) : undefined;
}

// ─── Recurrence ──────────────────────────────────────────────────────────────

/**
 * A schedule in the directory's vocabulary. weekly: on these weekdays (0 = Sunday), optionally only the nth
 * weekdays of the month (1..5, -1 = last) and only in some months (1..12). sets: "1st Mon & 3rd Wed", each with its own
 * days (`days` then has them all). except: "Tue except 2nd", days it does not fall on (no days: any of them). time: a time written inside the rule
 * ("@ 7:00PM"), which wins over the separate time column.
 */
export interface DaySet { days: number[]; nth?: number[] }
export type Rule =
  | { kind: 'weekly'; days: number[]; nth?: number[]; sets?: DaySet[]; except?: DaySet[]; months?: number[]; time?: string }
  | { kind: 'yearly'; month: number; day: number; time?: string }
  | { kind: 'once'; date: string; time?: string }
  | { kind: 'unscheduled' }
  | { kind: 'unparsed'; raw: string };

const DAY_WORDS: Record<string, number> = {
  sun: 0, sunday: 0, sundays: 0, mon: 1, monday: 1, mondays: 1, tue: 2, tues: 2, tuesday: 2, tuesdays: 2,
  wed: 3, weds: 3, wednesday: 3, wednesdays: 3, thu: 4, thur: 4, thurs: 4, thursday: 4, thursdays: 4,
  fri: 5, friday: 5, fridays: 5, sat: 6, saturday: 6, saturdays: 6,
};
const ORDINALS: Record<string, number> = {
  '1st': 1, first: 1, '2nd': 2, second: 2, '3rd': 3, third: 3, '4th': 4, fourth: 4, '5th': 5, fifth: 5, last: -1,
};
const FILLER = new Set(['and', 'of', 'the', 'month', 'every', 'each', 'on', 'nights', 'night', 'evenings', 'evening']);

/** Read a schedule like "Weekdays", "1st 3rd 5th Saturday", "1st Thurs (Oct to Feb) @ 7:00PM", "Dec 26", "?". */
export function parseRule(text: string): Rule {
  const raw = clean(text);
  if (!raw || /^\?+$/.test(raw)) return { kind: 'unscheduled' };
  if (isDate(raw)) return { kind: 'once', date: raw };
  let s = raw.toLowerCase();
  let time: string | undefined;
  s = s.replace(/@\s*([0-9:]+\s*[ap]\.?m\.?|\d{1,2}:\d{2})/, (_, t: string) => { time = parseTime(t); return ' '; });
  let months: number[] | undefined;
  s = s.replace(/\(\s*([a-z.]+)\s*(?:to|-|thru|through)\s*([a-z.]+)\s*\)/, (all, a: string, b: string) => {
    const ma = monthNum(a), mb = monthNum(b);
    if (!ma || !mb) return all;
    months = [];
    for (let m = ma; ; m = (m % 12) + 1) { months.push(m); if (m === mb) break; }
    return ' ';
  });
  if (/[()@]/.test(s)) return { kind: 'unparsed', raw };
  const withTime = <T extends Rule>(r: T): T => (time ? { ...r, time } : r);
  // "Dec 26" every year, "Dec 26, 2026" once.
  const md = s.trim().match(/^([a-z]+)\.?\s+(\d{1,2})(?:,?\s+(\d{4}))?$/);
  if (md && monthNum(md[1]!)) {
    const month = monthNum(md[1]!), day = Number(md[2]);
    if (day < 1 || day > 31) return { kind: 'unparsed', raw };
    return withTime(md[3] ? { kind: 'once', date: ymd(Number(md[3]), month, day) } : { kind: 'yearly', month, day });
  }
  const tokens = s.replace(/[,&/+]/g, ' ').replace(/\s*-\s*/g, ' - ').split(/\s+/).filter(Boolean);
  type Group = { days: Set<number>; nth: Set<number> };
  const sets: Group[] = [], excepts: Group[] = [];
  const at = tokens.findIndex((t) => t === 'except' || t === 'but' || t === 'not');
  const isDay = (t: string) => t in DAY_WORDS || /^(daily|everyday|weekdays?|weekends?)$/.test(t);
  for (const [part, out] of [[at < 0 ? tokens : tokens.slice(0, at), sets], [at < 0 ? [] : tokens.slice(at + 1), excepts]] as const) {
    // "Monday 1st" names the ordinals after the day, "1st Monday" before it: what comes last tells
    const after = part.filter((t) => isDay(t) || t in ORDINALS).at(-1)! in ORDINALS;
    let range = false, last: number | undefined, prev: 'day' | 'nth' | undefined;
    const put = (kind: 'day' | 'nth', xs: number[]) => {
      if (!out.length || (prev && prev !== kind && kind === (after ? 'day' : 'nth'))) out.push({ days: new Set(), nth: new Set() });
      for (const x of xs) out.at(-1)![kind === 'day' ? 'days' : 'nth'].add(x);
      prev = kind;
    };
    for (const t of part) {
      if (t === 'daily' || t === 'everyday') { put('day', [0, 1, 2, 3, 4, 5, 6]); continue; }
      if (t === 'weekdays' || t === 'weekday') { put('day', [1, 2, 3, 4, 5]); continue; }
      if (t === 'weekends' || t === 'weekend') { put('day', [0, 6]); continue; }
      if (t === '-' || t === 'to' || t === 'thru' || t === 'through') { if (last !== undefined) range = true; continue; }
      if (t in ORDINALS) { put('nth', [ORDINALS[t]!]); continue; }
      if (t in DAY_WORDS) {
        const d = DAY_WORDS[t]!, xs: number[] = [];
        for (let x = range && last !== undefined ? last : d; ; x = (x + 1) % 7) { xs.push(x); if (x === d) break; }
        put('day', xs);
        range = false;
        last = d;
        continue;
      }
      if (FILLER.has(t)) continue;
      return { kind: 'unparsed', raw };
    }
  }
  const asc = (x: Set<number>) => [...x].sort((a, b) => a - b);
  const set = (x: Group): DaySet => ({ days: asc(x.days), ...(x.nth.size ? { nth: asc(x.nth) } : {}) });
  for (const x of excepts) if (!x.nth.size) for (const y of sets) for (const d of x.days) y.days.delete(d);
  const some = sets.filter((x) => x.days.size).map(set), except = excepts.filter((x) => x.nth.size).map(set);
  if (!some.length || (at >= 0 && !excepts.length)) return { kind: 'unparsed', raw };
  return withTime({
    kind: 'weekly', ...(some.length > 1 ? { days: asc(new Set(some.flatMap((x) => x.days))), sets: some } : some[0]!),
    ...(except.length ? { except } : {}), ...(months ? { months } : {}),
  });
}

/** Does the rule fall on this calendar date? */
export function ruleOn(rule: Rule, date: string): boolean {
  const y = Number(date.slice(0, 4)), m = Number(date.slice(5, 7)), d = Number(date.slice(8, 10));
  switch (rule.kind) {
    case 'once': return rule.date === date;
    case 'yearly': return rule.month === m && rule.day === d;
    case 'weekly': {
      if (rule.months && !rule.months.includes(m)) return false;
      const n = Math.ceil(d / 7), isLast = d + 7 > daysInMonth(y, m);
      const nth = (s: DaySet) => !s.nth || s.nth.includes(n) || (isLast && s.nth.includes(-1));
      const on = (s: DaySet) => s.days.includes(weekday(date)) && nth(s);
      return (rule.sets ?? [rule]).some(on) && !rule.except?.some((s) => (s.days.length ? on(s) : nth(s)));
    }
    default: return false;
  }
}

/** Can the rule ever fall on this weekday (0 = Sunday)? Used by the directory's day filter. */
export function ruleWeekday(rule: Rule, dow: number): boolean {
  return rule.kind === 'weekly' && rule.days.includes(dow);
}

export interface Occurrence { date: string; time: string | null; start: string | null }

/** Concrete occurrences of a rule between two dates (inclusive), wall-clock times in `zone`. */
export function expand(rule: Rule, time: string | null | undefined, from: string, to: string, zone: string): Occurrence[] {
  if (rule.kind === 'unscheduled' || rule.kind === 'unparsed') return [];
  const at = ('time' in rule && rule.time) || time || null;
  const out: Occurrence[] = [];
  const n = Math.min(dayDiff(from, to), 800);
  for (let i = 0; i <= n; i++) {
    const date = addDays(from, i);
    if (ruleOn(rule, date)) out.push({ date, time: at, start: at ? zonedInstant(date, at, zone).toISOString() : null });
  }
  return out;
}

// ─── Net directory sheet ─────────────────────────────────────────────────────

export interface DirFreq { freq: string; offset: string; pl: string; link: string; location: string; label: string }
export interface DirNet {
  key: string; day: string; time: string; name: string; sponsor: string; location: string; type: string; audio: string;
  freqs: DirFreq[]; info: string; lastChecked: string; rule: Rule; flagged: boolean; row: number;
}
export interface Directory { nets: DirNet[]; updated?: string }

function columns(header: string[], want: Record<string, RegExp>): Record<string, number> {
  const idx: Record<string, number> = {};
  const h = header.map((c) => clean(c).toLowerCase());
  for (const [k, re] of Object.entries(want)) idx[k] = h.findIndex((c) => re.test(c));
  return idx;
}

const DIR_COLS = {
  day: /^day$/, time: /^time/, name: /^name/, sponsor: /^sponsor/, location: /^location/, type: /^type/, audio: /audio/,
  freq: /^freq/, offset: /^offset/, pl: /^(pl|tone|ctcss)/, link: /internet|^link/, info: /site|info/, checked: /checked/,
};

const keyOf = (...parts: string[]) => createHash('sha1').update(parts.map((p) => clean(p).toLowerCase()).join('|')).digest('hex').slice(0, 12);

/**
 * The net directory sheet: a header row (Day, Time, Name...), one row per net, continuation rows (no day, no
 * time) that add frequencies to the net above, blank separators, and notes and history blocks at the bottom.
 */
export function parseDirectory(text: string): Directory {
  const rows = parseCsv(text);
  const hi = rows.findIndex((r) => clean(r[0]).toLowerCase() === 'day' && r.some((c) => /^name/i.test(clean(c))));
  if (hi < 0) throw new Error('no Day / Name header row: not a net directory sheet');
  let updated: string | undefined;
  for (const r of rows.slice(0, hi)) for (const c of r) { const m = clean(c).match(/^updated as of (.+)$/i); if (m) updated = m[1]; }
  const col = columns(rows[hi]!, DIR_COLS);
  const get = (r: string[], k: keyof typeof DIR_COLS) => (col[k]! >= 0 ? clean(r[col[k]!]) : '');
  const nets: DirNet[] = [];
  const seen = new Map<string, number>();
  for (let i = hi + 1; i < rows.length; i++) {
    const r = rows[i]!;
    const day = get(r, 'day'), time = get(r, 'time'), name = get(r, 'name'), freq = get(r, 'freq');
    const rawName = col.name! >= 0 ? (r[col.name!] ?? '') : '';
    // Notes, legends and history: long multi-line text with no frequency.
    if (!freq && (rawName.includes('\n') || rawName.length > 120)) continue;
    const f: DirFreq = { freq, offset: get(r, 'offset'), pl: get(r, 'pl'), link: get(r, 'link'), location: get(r, 'location'), label: '' };
    if (!day && !time) {
      if (!freq) continue;
      const prev = nets[nets.length - 1];
      if (prev) prev.freqs.push({ ...f, label: name });
      continue;
    }
    if (!name && !freq) continue;
    const rule = parseRule(day);
    let key = keyOf(day, time, name, freq);
    const n = seen.get(key) ?? 0;
    seen.set(key, n + 1);
    if (n) key = `${key}-${n}`;
    nets.push({
      key, day, time, name: name || 'Unnamed net', sponsor: get(r, 'sponsor'), location: f.location, type: get(r, 'type'),
      audio: get(r, 'audio'), freqs: freq ? [f] : [], info: get(r, 'info'), lastChecked: get(r, 'checked'), rule,
      flagged: rule.kind === 'unparsed' || (!!time && !parseTime(time)), row: i + 1,
    });
  }
  return { nets, updated };
}

/** Time of a directory net as "HH:MM": from the rule ("@ 7:00PM") or the time column. */
export function netTime(n: Pick<DirNet, 'rule' | 'time'>): string | null {
  return ('time' in n.rule && n.rule.time) || parseTime(n.time) || null;
}

// ─── Hamfest sheet ───────────────────────────────────────────────────────────

export interface Hamfest {
  key: string; state: string; dateText: string; start: string | null; end: string | null; time: string; name: string;
  location: string; address: string; price: string; website: string; comment: string; cancelled: boolean; row: number;
}

const HAM_COLS = { state: /^state/, date: /^date/, time: /^time/, name: /^name/, location: /^location/, address: /^address/, price: /^price/, website: /web|url|site/, comment: /comment|note/ };

/**
 * Hamfest dates as people write them: "Sun Jan 14, 2024", "Sat, Jan 23, 2027", "Sat Feb. 21, 2026",
 * "Fri-Sun May 15-17 2026", "Fri-Sat July 31 & Aug 1, 2026", "Sat/Sun Sept 19-20, 2026".
 */
export function parseHamfestDate(text: string): { start: string; end: string } | null {
  let s = clean(text).toLowerCase().replace(/\./g, ' ').replace(/\s+/g, ' ');
  // Leading weekdays: "sat", "sat,", "fri-sun", "sat/sun".
  s = s.replace(/^((?:sun|mon|tue|wed|thu|fri|sat)[a-z]*\s*[-/&]?\s*)+,?\s*/, '');
  const m = s.match(/^([a-z]+)\s+(\d{1,2})(?:\s*(?:-|&|to|and)\s*(?:([a-z]+)\s+)?(\d{1,2}))?\s*,?\s*(\d{4})$/);
  if (!m) return null;
  const y = Number(m[5]), m1 = monthNum(m[1]!), d1 = Number(m[2]);
  const m2 = m[3] ? monthNum(m[3]) : m1, d2 = m[4] ? Number(m[4]) : d1;
  if (!m1 || !m2 || d1 < 1 || d1 > daysInMonth(y, m1) || d2 < 1 || d2 > daysInMonth(y, m2)) return null;
  const start = ymd(y, m1, d1);
  const end = ymd(m2 < m1 ? y + 1 : y, m2, d2);
  return { start, end: end < start ? start : end };
}

/** Comments like "CANCELED", "No Venue for 2025", "decided to dissolve": cancelled, unless they name another year. */
export function hamfestCancelled(comment: string, year: number | null): boolean {
  if (!/cancel|no venue|dissolv|not (?:being )?held|will not be held/i.test(comment)) return false;
  if (year === null) return true;
  const years = [...comment.matchAll(/\b(20\d\d)\b|'(\d\d)\b/g)].map((x) => (x[1] ? Number(x[1]) : 2000 + Number(x[2])));
  return !years.length || years.includes(year);
}

export function parseHamfests(text: string): Hamfest[] {
  const rows = parseCsv(text);
  const hi = rows.findIndex((r) => r.some((c) => /^date$/i.test(clean(c))) && r.some((c) => /^name$/i.test(clean(c))));
  if (hi < 0) throw new Error('no Date / Name header row: not a hamfest sheet');
  const col = columns(rows[hi]!, HAM_COLS);
  const get = (r: string[], k: keyof typeof HAM_COLS) => (col[k]! >= 0 ? clean(r[col[k]!]) : '');
  const out: Hamfest[] = [];
  const seen = new Map<string, number>();
  for (let i = hi + 1; i < rows.length; i++) {
    const r = rows[i]!;
    const name = get(r, 'name'), dateText = get(r, 'date');
    if (!name || !dateText) continue;
    const d = parseHamfestDate(dateText);
    // Footer notes sit in the same columns; a real row has a state or at least a date that reads as one.
    if (!d && !get(r, 'state')) continue;
    const comment = get(r, 'comment');
    let key = keyOf(dateText, name);
    const n = seen.get(key) ?? 0;
    seen.set(key, n + 1);
    if (n) key = `${key}-${n}`;
    out.push({
      key, state: get(r, 'state'), dateText, start: d?.start ?? null, end: d?.end ?? null, time: get(r, 'time'), name,
      location: get(r, 'location'), address: get(r, 'address'), price: get(r, 'price'), website: get(r, 'website'), comment,
      cancelled: hamfestCancelled(comment, d ? Number(d.start.slice(0, 4)) : null), row: i + 1,
    });
  }
  return out;
}

/** A website cell ("www.x.org", "W9XYZ", "https://...") as a link, or undefined when it is not a URL. */
export function linkOf(s: string): string | undefined {
  const m = s.match(/https?:\/\/\S+/i);
  if (m) return m[0];
  const w = s.trim().match(/^(www\.)?[a-z0-9-]+(\.[a-z0-9-]+)+(\/\S*)?$/i);
  return w ? `https://${s.trim()}` : undefined;
}
