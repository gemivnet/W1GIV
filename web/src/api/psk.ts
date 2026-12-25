// PSK Reporter reception reports of our call, through the server (src/features/psk.ts).
export interface PskReceiver {
  call: string; grid: string; lat: number | null; lon: number | null; km: number | null; bearing: number | null;
  band: string; mode: string; freq: number; snr: number | null; best: number | null; reports: number; at: string; country: string;
}
export interface PskBand { band: string; receivers: number; best: number | null; median: number | null; farthestKm: number | null; farthest: string | null }
export interface PskView {
  enabled: boolean; call: string; from: { grid: string; lat: number | null; lon: number | null } | null; minutes: number;
  okAt: string | null; error: string | null; nextAt: string | null;
  receivers: PskReceiver[]; bands: PskBand[]; trend: { at: string; receivers: number; median: number | null }[];
  summary: { receivers: number; reports: number; median: number | null; best: number | null; farthestKm: number | null };
}
export async function getPsk(o: { minutes?: number; band?: string; mode?: string } = {}): Promise<PskView> {
  const q = new URLSearchParams();
  if (o.minutes) q.set('minutes', String(o.minutes));
  if (o.band) q.set('band', o.band);
  if (o.mode) q.set('mode', o.mode);
  const res = await fetch(`/api/psk?${q}`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json() as Promise<PskView>;
}
/** SNR as one blue scale, weak (light) to strong (dark): the map's dots and the legend. */
export const SNR_STEPS: [number, string, string][] = [[-99, 'var(--snr-1)', 'below -20'], [-20, 'var(--snr-2)', '-20 to -15'], [-15, 'var(--snr-3)', '-15 to -10'], [-10, 'var(--snr-4)', '-10 to 0'], [0, 'var(--snr-5)', 'above 0']];
export const snrColor = (snr: number | null) => (snr === null ? 'var(--line-strong)' : [...SNR_STEPS].reverse().find(([lo]) => snr > lo || lo === -99)![1]);
export const fmtSnr = (s: number | null) => (s === null ? '–' : `${s > 0 ? '+' : ''}${s} dB`);

/** Our own reports to PSK Reporter: the server sends what WSJT-X decodes (src/features/pskupload.ts). */
export interface PskUpload { on: boolean; queued: number; sent: number; lastSentAt: string | null; lastError: string | null }
export async function getPskUpload(): Promise<PskUpload> {
  const res = await fetch('/api/psk/upload');
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json() as Promise<PskUpload>;
}
export async function setPskUpload(on: boolean): Promise<PskUpload> {
  const res = await fetch('/api/psk/upload', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ on }) });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json() as Promise<PskUpload>;
}

/** Spot our own signal on the DX cluster (once per band per 15 minutes). result: echo = the cluster showed it. */
export interface SelfSpot { sent: string; result: 'echo' | 'refused' | 'quiet'; reply: string[] }
export async function spotMe(freq: number, mode: string): Promise<SelfSpot> {
  const res = await fetch('/api/spots/self', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ freq, mode }) });
  const j = await res.json().catch(() => ({})) as SelfSpot & { error?: string };
  if (!res.ok) throw new Error(j.error ?? `HTTP ${res.status}`);
  return j;
}
