// The best evidence that a station can hear us, on one band. Reports of our own signal (PSK Reporter) and answers
// to us come first, then a report of a station in our grid square, then receivers near theirs. Copying them is only a
// guess. Nothing found is null ("unknown"), never "no".
import type { Log } from '../../db.js';
import { gridToLatLon, pathTo } from '../../geo.js';
import { flush, read } from './messages.js';

export interface Hears { kind: 'them' | 'neighbor' | 'area' | 'weak'; snr: number | null; agoMin: number | null; text: string; strength: number }

const THEM_MS = 60 * 60_000, NEAR_MS = 30 * 60_000;
const AREA_KM = 400;
interface Pt { lat: number; lon: number; at: number; snr: number | null; call: string }
export interface Evidence { band: string; them: Map<string, { at: number; snr: number | null }>; answered: Map<string, { at: number; snr: number | null; called: boolean }>; near: Map<string, { at: number; snr: number | null }>; rx: Pt[]; area: Map<string, { n: number; at: number; snr: number | null } | null> }

const cache = new WeakMap<Log, { key: string; made: number; ev: Evidence }>();

/** Everything known about who hears us on a band; read from the database at most every 8 s. */
export function evidence(log: Log, me: string, band: string, now = Date.now(), maxAge = 8000): Evidence {
  const key = `${me}|${band}`;
  const c = cache.get(log);
  if (c && c.key === key && now >= c.made && now - c.made < maxAge) return c.ev;
  flush(log);
  const B = band.toUpperCase(), s = (ms: number) => Math.floor((now - ms) / 1000);
  const ev: Evidence = { band: B, them: new Map(), answered: new Map(), near: new Map(), rx: [], area: new Map() };
  const pts = new Map<string, Pt>();
  for (const r of log.db.prepare('SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND at >= ? AND upper(band) = ? ORDER BY at').all(me, s(THEM_MS), B) as { rx_call: string; rx_grid: string; snr: number | null; at: number }[]) {
    ev.them.set(r.rx_call, { at: r.at * 1000, snr: r.snr });
    const p = r.at >= s(NEAR_MS) ? gridToLatLon(r.rx_grid) : null;
    if (p) pts.set(r.rx_call, { ...p, at: r.at * 1000, snr: r.snr, call: r.rx_call });
  }
  ev.rx = [...pts.values()];
  for (const r of log.db.prepare('SELECT rx_call, snr, MAX(at) AS at FROM psk_ref_tx WHERE band = ? AND at >= ? GROUP BY rx_call').all(B, s(NEAR_MS)) as { rx_call: string; snr: number; at: number }[])
    ev.near.set(r.rx_call, { at: r.at * 1000, snr: r.snr });
  for (const r of log.db.prepare('SELECT call, at, message FROM digital_messages WHERE to_call = ? AND at >= ? AND band = ? ORDER BY at').all(me, now - THEM_MS, B) as { call: string | null; at: number; message: string }[]) {
    if (!r.call) continue;
    const m = read(r.message, me);
    ev.answered.set(r.call, { at: r.at, snr: m.report !== null ? Number(m.report) : ev.answered.get(r.call)?.snr ?? null, called: m.what === 'grid' || m.what === 'call' });
  }
  cache.set(log, { key, made: now, ev });
  return ev;
}

const ago = (min: number) => (min < 1 ? 'just now' : min < 60 ? `${min} min ago` : `${Math.round(min / 60)} h ago`);
const db = (n: number | null) => (n === null ? '' : ` at ${n > 0 ? '+' : n === 0 ? '' : '-'}${Math.abs(n)}`);

/** Receivers within 250 miles of a grid that reported us in the last 30 minutes. */
function areaOf(ev: Evidence, call: string, grid: string) {
  const g4 = grid.slice(0, 4).toUpperCase();
  let a = ev.area.get(g4);
  if (a === undefined) {
    a = null as { n: number; at: number; snr: number | null } | null;
    const p = gridToLatLon(g4);
    if (p) for (const r of ev.rx) {
      if (Math.abs(r.lat - p.lat) > 4 || pathTo(p, r).km > AREA_KM) continue;
      a = { n: (a?.n ?? 0) + 1, at: Math.max(a?.at ?? 0, r.at), snr: a?.snr === undefined || a.snr === null ? r.snr : r.snr === null ? a.snr : Math.max(a.snr, r.snr) };
    }
    ev.area.set(g4, a);
  }
  return a;
}

/** Copying them well is worth something: measured on his own calls, about half of those at -8 or better answered. */
const copy = (snr: number | null) => (snr === null ? 0.1 : snr >= -8 ? 0.45 : snr >= -15 ? 0.28 : 0.12);
/** `copied`: the strength we last copied them at on this band, when we did. */
export function hearsFor(ev: Evidence, call: string, grid: string | null, copied: number | null, now = Date.now()): Hears | null {
  const min = (at: number) => Math.max(0, Math.round((now - at) / 60_000));
  const rep = ev.them.get(call), ans = ev.answered.get(call);
  const t = rep && (!ans || rep.at >= ans.at) ? rep : ans;
  if (t) {
    const m = min(t.at);
    const snr = t.snr;
    const strength = Math.max(0.5, (m <= 10 ? 0.95 : m <= 30 ? 0.85 : 0.7) - (snr !== null && snr < -20 ? 0.15 : 0));
    return { kind: 'them', snr, agoMin: m, text: t === rep ? `heard you ${ago(m)}${db(snr)}` : `${ans!.called ? 'called' : 'answered'} you ${ago(m)}${snr === null ? '' : `, gave you ${snr < 0 ? '-' : '+'}${String(Math.abs(snr)).padStart(2, '0')}`}`, strength };
  }
  const n = ev.near.get(call);
  if (n) {
    const m = min(n.at);
    return { kind: 'neighbor', snr: n.snr, agoMin: m, text: `heard a station in your grid square ${ago(m)}${db(n.snr)}`, strength: m <= 10 ? 0.6 : 0.5 };
  }
  const a = grid ? areaOf(ev, call, grid) : null;
  if (a) return { kind: 'area', snr: a.snr, agoMin: min(a.at), text: `${a.n === 1 ? 'a station' : `${a.n} stations`} within 250 miles of them heard you, ${a.n === 1 ? '' : 'the latest '}${ago(min(a.at))}`, strength: Math.round(100 * (copy(copied) + 0.05)) / 100 };
  if (copied === null) return null;
  return { kind: 'weak', snr: null, agoMin: null, text: `only a guess: you copy them${db(copied)}`, strength: copy(copied) };
}
