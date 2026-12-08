// Antenna lab helpers: Touchstone .s1p sweeps (NanoVNA exports) and WSPR A/B comparisons from wspr.live.

/** Touchstone .s1p reader: [MHz, SWR] points, thinned to at most `max`. */
export function parseS1p(text: string, max = 201): [number, number][] {
  let unit = 1e3, fmt = 'MA'; // Touchstone defaults: GHz, magnitude-angle
  const out: [number, number][] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.split('!')[0]!.trim();
    if (!line) continue;
    if (line.startsWith('#')) {
      for (const w of line.slice(1).trim().toUpperCase().split(/\s+/)) {
        if (w === 'HZ') unit = 1e-6; else if (w === 'KHZ') unit = 1e-3; else if (w === 'MHZ') unit = 1; else if (w === 'GHZ') unit = 1e3;
        if (w === 'RI' || w === 'MA' || w === 'DB') fmt = w;
      }
      continue;
    }
    const [f, a, b] = line.split(/\s+/).map(Number);
    if (!Number.isFinite(f) || !Number.isFinite(a) || !Number.isFinite(b)) continue;
    const g = Math.min(0.999, fmt === 'RI' ? Math.hypot(a!, b!) : fmt === 'DB' ? 10 ** (a! / 20) : a!);
    out.push([round(f! * unit, 6), round((1 + g) / (1 - g), 3)]);
  }
  const step = Math.max(1, Math.ceil(out.length / max));
  return out.filter((_, i) => i % step === 0 || i === out.length - 1);
}

const round = (v: number, d: number) => Math.round(v * 10 ** d) / 10 ** d;

// ---------- WSPR A/B ----------

/** wspr.live band codes (the `band` column), keyed by our band labels. */
export const WSPR_BANDS: Record<string, number> = {
  '160 M': 1, '80 M': 3, '60 M': 5, '40 M': 7, '30 M': 10, '20 M': 14, '17 M': 18, '15 M': 21, '12 M': 24, '10 M': 28, '6 M': 50, '2 M': 144,
};

export type AbMethod = 'sequential' | 'alternating';

export interface WsprSpot { time: string; rx: string; snr: number; power: number; distance: number }

export interface AbTestDef { start: string; days: number; method: AbMethod }

export interface AbResult {
  spots: [number, number];
  reporters: [number, number];
  common: number;
  /** Median over common reporters of (median SNR on A - median SNR on B), power-normalised; null without overlap. */
  snrDelta: number | null;
  bestDx: [number, number];
  /** Same per UTC hour 0..23; null where no reporter heard both in that hour. */
  hourly: (number | null)[];
  first: string | null;
  last: string | null;
}

/**
 * Which antenna a spot belongs to.
 * sequential: whole UTC days from the start, A on day 1, B on day 2, A on day 3 ...
 * alternating: 10-minute blocks of the UTC clock, A on :00-:09, B on :10-:19, A on :20-:29 ...
 */
export function sideOf(t: Date, def: AbTestDef): 0 | 1 {
  if (def.method === 'alternating') return (Math.floor((t.getUTCHours() * 60 + t.getUTCMinutes()) / 10) % 2) as 0 | 1;
  const day = Math.floor((t.getTime() - Date.parse(def.start)) / 86_400_000);
  return (((day % 2) + 2) % 2) as 0 | 1;
}

const median = (v: number[]) => {
  if (!v.length) return NaN;
  const s = [...v].sort((a, b) => a - b), m = s.length >> 1;
  return s.length % 2 ? s[m]! : (s[m - 1]! + s[m]!) / 2;
};

/** Compare the two antennas from the station's own WSPR spots. SNR is normalised by the reported TX power (dBm). */
export function abStats(spots: WsprSpot[], def: AbTestDef): AbResult {
  const start = Date.parse(def.start), end = start + def.days * 86_400_000;
  const per: [Map<string, number[]>, Map<string, number[]>] = [new Map(), new Map()];
  const perHour: [Map<string, number[]>, Map<string, number[]>][] = Array.from({ length: 24 }, () => [new Map(), new Map()]);
  const counts: [number, number] = [0, 0], dx: [number, number] = [0, 0];
  let first: string | null = null, last: string | null = null;
  const push = (m: Map<string, number[]>, k: string, v: number) => { const a = m.get(k); if (a) a.push(v); else m.set(k, [v]); };
  for (const s of spots) {
    const t = new Date(s.time.includes('T') ? s.time : `${s.time.replace(' ', 'T')}Z`);
    const ms = t.getTime();
    if (!(ms >= start && ms < end)) continue;
    const side = sideOf(t, def);
    const v = s.snr - s.power;
    counts[side]++;
    dx[side] = Math.max(dx[side], s.distance);
    push(per[side], s.rx, v);
    push(perHour[t.getUTCHours()]![side], s.rx, v);
    const iso = t.toISOString();
    if (!first || iso < first) first = iso;
    if (!last || iso > last) last = iso;
  }
  const diffs = (a: Map<string, number[]>, b: Map<string, number[]>) =>
    [...a.keys()].filter((k) => b.has(k)).map((k) => median(a.get(k)!) - median(b.get(k)!));
  const all = diffs(per[0], per[1]);
  const r1 = (v: number) => Math.round(v * 10) / 10;
  return {
    spots: counts, reporters: [per[0].size, per[1].size], common: all.length,
    snrDelta: all.length ? r1(median(all)) : null, bestDx: dx,
    hourly: perHour.map(([a, b]) => { const d = diffs(a, b); return d.length ? r1(median(d)) : null; }),
    first, last,
  };
}

/** wspr.live's public ClickHouse endpoint. */
export const WSPR_URL = () => process.env.RIGS_WSPR_URL || 'https://db1.wspr.live/';

/** The station's own spots on one band between two times, from wspr.live. */
export async function fetchWsprSpots(call: string, band: number, from: Date, to: Date, fetchFn: typeof fetch = fetch): Promise<WsprSpot[]> {
  if (!/^[A-Z0-9/]{3,15}$/.test(call)) throw new Error(`not a callsign: ${call}`);
  const ts = (d: Date) => d.toISOString().slice(0, 19).replace('T', ' ');
  const sql = `SELECT time, rx_sign, snr, power, distance FROM wspr.rx WHERE tx_sign = '${call}' AND band = ${Math.trunc(band)}`
    + ` AND time >= '${ts(from)}' AND time < '${ts(to)}' ORDER BY time LIMIT 100000 FORMAT JSONCompact`;
  const url = `${WSPR_URL()}?query=${encodeURIComponent(sql)}`;
  const res = await fetchFn(url, { headers: { 'User-Agent': 'w1giv-station-manager' }, signal: AbortSignal.timeout(60_000) });
  if (!res.ok) throw new Error(`wspr.live answered HTTP ${res.status}`);
  return parseWsprJson(await res.text());
}

export function parseWsprJson(text: string): WsprSpot[] {
  const j = JSON.parse(text) as { data?: unknown[][] };
  return (j.data ?? []).map((r) => ({ time: String(r[0]), rx: String(r[1]), snr: Number(r[2]), power: Number(r[3]), distance: Number(r[4]) }));
}
