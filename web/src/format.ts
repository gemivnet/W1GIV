// Display helpers shared by the screens.
import type { LotwStatus, Qso } from './api';

export const n = (x: number) => x.toLocaleString('en-US');
export const date = (iso: string) => iso.slice(0, 10);
export const utc = (iso: string) => iso.slice(11, 16);
/** "20M" to "20 m", "70CM" to "70 cm". */
export const band = (b: string) => b.replace(/^(\d+(?:\.\d+)?)(C?M)$/i, (_, x: string, u: string) => `${x} ${u.toLowerCase()}`);
export const mode = (q: Pick<Qso, 'mode' | 'submode'>) => q.submode || q.mode;
export const freq = (f?: string) => {
  if (!f) return '';
  const mhz = Number(f);
  if (!Number.isFinite(mhz)) return f;
  const [a, b = ''] = mhz.toFixed(6).split('.');
  return `${a}.${b.slice(0, 3)}.${b.slice(3, 6)}`;
};
export const rst = (q: Qso) => {
  const s = q.fields.RST_SENT, r = q.fields.RST_RCVD;
  return s || r ? `${s ?? '?'} / ${r ?? '?'}` : '';
};
export function lotw(q: Qso): { label: string; cls: string } {
  if (q.lotw.confirmed) return { label: 'Confirmed', cls: 'chip ok' };
  const m: Record<LotwStatus, { label: string; cls: string }> = {
    new: { label: 'To upload', cls: 'chip warn' },
    uploaded: { label: 'Uploaded', cls: 'chip info' },
    in_lotw: { label: 'In LoTW', cls: 'chip info' },
    not_for_upload: { label: 'Held', cls: 'chip' },
  };
  return m[q.lotw.status];
}
export function ago(iso?: string | null, now = Date.now()) {
  if (!iso) return 'never';
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  if (s < 90) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400 * 1.5) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} days ago`;
}
