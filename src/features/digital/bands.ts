// The last hour by band, quiet transmit offsets, the session so far, and needed stations that got away.
import type { Config } from '../../config.js';
import type { Log } from '../../db.js';
import { awardScope, stateOf, usState } from '../../extras.js';
import { gridToLatLon, pathTo } from '../../geo.js';
import { liveStation } from '../../stations.js';
import { resolveCall } from '../dxcc.js';
import { BAND_ORDER, splitCall } from '../spots.js';
import { is60m } from '../../rules60.js';
import { periodS, signalHz, type Instance } from '../wsjtx.js';
import { awardWeight } from './rank.js';
import { whyFor, workedOnBand } from './awards.js';
import { flush } from './messages.js';
import { decodeAt } from './strip.js';

const HOUR = 3600_000;
const order = (b: string) => { const i = BAND_ORDER.indexOf(b.toUpperCase()); return i < 0 ? 99 : i; };

export interface BandNow { band: string; hearYou: number; youHear: number; far: string | null; text: string }
export function bandsNow(cfg: Config, log: Log, me: string, now = Date.now()): BandNow[] {
  const st = liveStation(cfg.stations), home = st ? gridToLatLon(st.grid) : null;
  const by = new Map<string, { hear: Set<string>; heard: number; far: { mi: number; call: string } | null }>();
  const at = (b: string) => { const k = b.toUpperCase(); let x = by.get(k); if (!x) by.set(k, (x = { hear: new Set(), heard: 0, far: null })); return x; };
  for (const r of log.db.prepare("SELECT DISTINCT rx_call, rx_grid, band FROM psk_reports WHERE call = ? AND at >= ? AND band != ''").all(me, Math.floor((now - HOUR) / 1000)) as { rx_call: string; rx_grid: string; band: string }[]) {
    const x = at(r.band);
    x.hear.add(r.rx_call);
    const p = home ? gridToLatLon(r.rx_grid) : null;
    const mi = p ? Math.round(pathTo(home!, p).km * 0.621371) : 0;
    if (mi > (x.far?.mi ?? 0)) x.far = { mi, call: r.rx_call };
  }
  for (const r of log.db.prepare('SELECT band, COUNT(DISTINCT call) n FROM perf_rx WHERE at >= ? GROUP BY +band').all(now - HOUR) as { band: string; n: number }[]) at(r.band).heard = r.n;
  return [...by].sort((a, b) => order(a[0]) - order(b[0])).map(([band, x]) => {
    const far = x.far ? `${x.far.mi.toLocaleString('en-US')} miles (${x.far.call})` : null;
    return { band, hearYou: x.hear.size, youHear: x.heard, far, text: `${x.hear.size} hear you, you hear ${x.heard}${far ? `, farthest ${far}` : ''}` };
  });
}

/** The flat part of the audio passband, and the gap past which a wider one is no better. */
const SPAN_LO = 400, SPAN_HI = 2600, ENOUGH_HZ = 200;
/**
 * How far up to go: 2400 Hz, and past it only where something was heard. Higher up nobody decoded may mean nothing
 * (WSJT-X decodes no further than its Wide Graph shows: one that ended at 2475 Hz made 2550 look clear, 2026-12-11).
 */
const SURE_HZ = 2400;
const heardTo = (inst: Instance) => Math.min(SPAN_HI, inst.decodes.reduce((m, d) => (d.isNew && !d.offAir && !d.lowConfidence ? Math.max(m, d.df) : m), SURE_HZ));
/**
 * Clear offsets to transmit on: the widest gaps between what was decoded lately. Decodes from the periods we
 * transmit in (odd or even) are the ones we would cover, so when there are enough of those only they count.
 */
export function quietSpots(inst: Instance, now = Date.now()): { df: number; text: string }[] {
  return spots(inst, now).out;
}
/** Near enough clear to stay where we are. */
const STAY_HZ = 50;
/**
 * Where to move our signal before a CQ: the clearest spot, or null to stay (clear enough already, or too little heard
 * to say). `slot`: the odd (1) or even (0) periods it will go out in, when that is known.
 */
export function cqSpot(inst: Instance, now = Date.now(), slot?: number): number | null {
  return moveTo(inst, now, slot);
}
/**
 * The same before answering a station: what counts is the slot we answer in, which is the one they do not transmit in,
 * and their own frequency is taken, because others call them there. 60 m keeps its spot (the segment has edges).
 */
export function answerSpot(inst: Instance, d: { timeMs: number; df: number }, now = Date.now()): number | null {
  const st = inst.status;
  if (!st || is60m(st.dialHz)) return null;
  return moveTo(inst, now, 1 - parityOf(d.timeMs, periodS(st) * 1000), d.df);
}
const parityOf = (ms: number, P: number) => Math.round((ms % 86400_000) / P) % 2;
function moveTo(inst: Instance, now: number, slot?: number, also?: number): number | null {
  const st = inst.status;
  if (!st || (st.mode !== 'FT8' && st.mode !== 'FT4') || st.specialOp) return null;
  const { out, clear } = spots(inst, now, slot, also);
  if (!out.length || !clear) return null;
  return st.txDf >= 200 && st.txDf <= heardTo(inst) && clear(st.txDf) >= STAY_HZ ? null : out[0]!.df;
}
/** `slot`: the odd (1) or even (0) periods we will transmit in, else those of our last transmission. `also`: a frequency to keep off. */
function spots(inst: Instance, now: number, slot?: number, also?: number): { out: { df: number; text: string }[]; clear?: (f: number) => number } {
  const st = inst.status;
  if (!st) return { out: [] };
  const P = periodS(st) * 1000, w = Math.ceil(signalHz(st.mode, st.subMode, st.trPeriod)), band = inst.decodes.at(-1)?.band;
  const recent = inst.decodes.filter((d) => d.isNew && !d.offAir && d.band === band && now - decodeAt(d.utc, now) < 20 * P && (!inst.bandSince || d.at >= inst.bandSince));
  const parity = (utc: string) => parityOf(decodeAt(utc, now), P);
  const mine = inst.sent?.at(-1), ours = slot ?? (mine ? parity(mine.utc) : undefined);
  const own = ours === undefined ? [] : recent.filter((d) => parity(d.utc) === ours);
  const ds = own.length >= 8 ? own : recent;
  if (ds.length < 8) return { out: [] };
  const used = [...new Set([...ds.map((d) => d.df), ...(also === undefined ? [] : [also])])];
  // clear Hz on the nearer side of a signal `w` wide that starts at f (negative: it would sit on somebody)
  const clear = (f: number) => used.reduce((m, u) => Math.min(m, u >= f ? u - (f + w) : f - (u + w)), ENOUGH_HZ);
  const all: { df: number; gap: number }[] = [];
  const hi = heardTo(inst);
  for (let f = SPAN_LO; f + w <= hi; f += 10) { const gap = clear(f); if (gap >= 15) all.push({ df: f, gap }); }
  all.sort((a, b) => b.gap - a.gap || Math.abs(a.df - 1500) - Math.abs(b.df - 1500));
  const out: typeof all = [];
  for (const c of all) { if (out.every((o) => Math.abs(o.df - c.df) >= 150)) out.push(c); if (out.length === 3) break; }
  return { clear, out: out.map((c) => ({ df: c.df, text: (c.gap >= ENOUGH_HZ ? 'nobody heard within 200 Hz' : `${c.gap} Hz clear on each side`) + (ds === own ? '' : ', going by the other slot') })) };
}

const IDLE_MS = 2 * HOUR;
export interface Session { since: string; qsos: number; perHour: number; called: number; unanswered: number; newOnes: number }
/** The session under way: it began after the last 2 hours with no transmission and no contact. Null when there is none. */
export function sessionNow(log: Log, now = Date.now()): Session | null {
  const { home, scope } = awardScope(log.stationList);
  const from = now - 3 * 86400_000;
  const ts = [
    ...(log.db.prepare('SELECT start t FROM perf_tx WHERE start >= ? AND start <= ?').all(from, now) as { t: number }[]).map((r) => r.t),
    ...(log.db.prepare('SELECT ts FROM qsos WHERE station = ? AND ts >= ?').all(home ?? '', new Date(from).toISOString()) as { ts: string }[]).map((r) => Date.parse(r.ts)).filter((t) => t <= now),
  ].sort((a, b) => b - a);
  if (!ts.length || now - ts[0]! > IDLE_MS) return null;
  let since = ts[0]!;
  for (const t of ts) { if (since - t > IDLE_MS) break; since = t; }
  const iso = new Date(since).toISOString().replace(/\.\d+Z/, 'Z');
  const q = log.db.prepare("SELECT call, station, fields FROM qsos WHERE ts >= ? AND coalesce(json_extract(fields, '$.APP_W1GIV_BUSTED'), '') != 'Y' ORDER BY ts").all(iso) as { call: string; station: string; fields: string }[];
  const qsos = q.filter((r) => r.station === home);
  // stations, not tries: one called three times is one station
  const t = log.db.prepare('SELECT COUNT(*) n, coalesce(SUM(a), 0) a FROM (SELECT MAX(answered) a FROM digital_tries WHERE id >= ? AND cold = 1 GROUP BY call)').get(since) as { n: number; a: number };
  // measured to now while operating, to the last activity once it has stopped; no rate from under 10 minutes
  const newest = ts[0]!;
  const end = now - newest <= 5 * 60_000 ? now : newest;
  const perHour = end - since < 10 * 60_000 ? 0 : Math.round((qsos.length / ((end - since) / HOUR)) * 10) / 10;
  return { since: new Date(since).toISOString(), qsos: qsos.length, perHour,
    called: t.n, unanswered: t.n - t.a, newOnes: newIn(log, qsos, iso, scope) };
}

const counted = new WeakMap<Log, { key: string; n: number }>();
/** Countries and states first worked since `iso`. */
function newIn(log: Log, qsos: { call: string; fields: string }[], iso: string, scope: ReturnType<typeof awardScope>['scope']): number {
  if (!qsos.length) return 0;
  const key = `${iso}|${qsos.map((q) => q.call).join()}`, c = counted.get(log);
  if (c?.key === key) return c.n;
  const keys = (r: { call: string; fields: string }) => {
    const f = JSON.parse(r.fields) as Record<string, string>;
    const d = Number(f.DXCC) || resolveCall(log, r.call)?.dxcc || 0;
    const us = [291, 6, 110].includes(d);
    const state = us ? usState(f.STATE) ?? stateOf(log, r.call, { dxcc: d, grid: f.GRIDSQUARE }).state : null;
    return { d: d ? `d${d}` : null, s: state ? `s${state}` : null };
  };
  const had = new Set<string>();
  for (const [ids, k] of [[scope.dxcc.stations, 'd'], [scope.was.stations, 's']] as const) {
    if (!ids.length) continue;
    const rows = log.db.prepare(`SELECT call, fields FROM qsos WHERE ts < ? AND station IN (${ids.map(() => '?').join()}) AND coalesce(json_extract(fields, '$.APP_W1GIV_BUSTED'), '') != 'Y'`).all(iso, ...ids) as { call: string; fields: string }[];
    for (const r of rows) { const v = keys(r)[k]; if (v) had.add(v); }
  }
  const fresh = new Set<string>();
  for (const r of qsos) { const k = keys(r); for (const v of [k.d, k.s]) if (v && !had.has(v)) fresh.add(v); }
  counted.set(log, { key, n: fresh.size });
  return fresh.size;
}

export interface ReviewItem { call: string; entity: string; why: string; band: string; times: number; hears: string | null; usually: string | null; last: string }
/** Needed stations decoded at least twice since `days` ago and still not worked on that band. */
export function review(log: Log, me: string, days: number, now = Date.now()): { from: string; items: ReviewItem[] } {
  flush(log);
  const from = now - days * 86400_000;
  const rows = log.db.prepare('SELECT call, band, COUNT(DISTINCT at) n, MAX(at) last FROM digital_messages WHERE at >= ? AND call IS NOT NULL GROUP BY call, band HAVING n >= 2').all(from) as { call: string; band: string; n: number; last: number }[];
  const items: (ReviewItem & { w: number })[] = [];
  const heard = log.db.prepare('SELECT snr, MAX(at) at FROM psk_reports WHERE call = ? AND rx_call = ? AND at >= ? AND upper(band) = ?');
  for (const r of rows) {
    if (splitCall(r.call).base === splitCall(me).base || workedOnBand(log, r.call, r.band)) continue;
    const why = whyFor(log, r.call, r.band, null).filter((x) => x.kind !== 'call');
    if (!why.length) continue;
    items.push({ call: r.call, entity: resolveCall(log, r.call)?.entity ?? '', why: why[0]!.text, band: r.band, times: r.n, hears: null, usually: null, last: new Date(r.last).toISOString(), w: awardWeight(why) });
  }
  items.sort((a, b) => b.w - a.w || b.times - a.times);
  // one line per country or state on a band, not one per station
  const seen = new Set<string>(), one = items.filter((i) => { const k = `${i.why}|${i.band}`; return !seen.has(k) && !!seen.add(k); });
  items.length = 0; items.push(...one);
  return { from: new Date(from).toISOString(), items: items.slice(0, 100).map(({ w: _, ...i }) => {
    const h = heard.get(me, i.call, Math.floor(from / 1000), i.band) as { snr: number | null; at: number | null } | undefined;
    return { ...i, hears: h?.at ? `heard you${h.snr === null ? '' : ` at ${h.snr}`}` : null, usually: usualHours(log, i.call, i.band, now) };
  }) };
}

/** The hours (UTC) a station has been decoded in on three days or more: "13 to 15 UTC". Null while that is too thin. */
export function usualHours(log: Log, call: string, band: string, now = Date.now()): string | null {
  const rows = log.db.prepare('SELECT DISTINCT at / 3600000 AS h FROM digital_messages WHERE call = ? AND at >= ? AND band = ?').all(call, now - 90 * 86400_000, band) as { h: number }[];
  const days: Set<number>[] = Array.from({ length: 24 }, () => new Set());
  for (const r of rows) days[r.h % 24]!.add(Math.floor(r.h / 24));
  const on = days.map((d) => d.size >= 3);
  if (!on.some(Boolean)) return null;
  if (on.every(Boolean)) return 'at any hour';
  const spans: string[] = [];
  for (let h = 0; h < 24; h++) {
    if (!on[h] || on[(h + 23) % 24]) continue;
    let e = h; while (on[(e + 1) % 24]) e++;
    const p = (x: number) => String(x % 24).padStart(2, '0');
    spans.push(`${p(h)} to ${p(e + 1)}`);
  }
  return `${spans.join(', ')} UTC`;
}
