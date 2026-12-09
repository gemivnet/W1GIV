// Antenna helpers: Touchstone .s1p sweeps (NanoVNA exports), and the wspr.live band codes and endpoint the Performance
// page polls (the old WSPR A/B tests are gone: antenna variants on the Performance page compare setups on the air).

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
  // Thinning must not lose the dip: the lowest SWR point (the resonance) always stays
  let low = 0;
  for (let i = 1; i < out.length; i++) if (out[i]![1] < out[low]![1]) low = i;
  return out.filter((_, i) => i % step === 0 || i === out.length - 1 || i === low);
}

const round = (v: number, d: number) => Math.round(v * 10 ** d) / 10 ** d;

/** wspr.live band codes (the `band` column), keyed by our band labels. */
export const WSPR_BANDS: Record<string, number> = {
  '160 M': 1, '80 M': 3, '60 M': 5, '40 M': 7, '30 M': 10, '20 M': 14, '17 M': 18, '15 M': 21, '12 M': 24, '10 M': 28, '6 M': 50, '2 M': 144,
};

/** wspr.live's public ClickHouse endpoint. */
export const WSPR_URL = () => process.env.RIGS_WSPR_URL || 'https://db1.wspr.live/';
