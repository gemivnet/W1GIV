// Display helpers shared by the screens.
import type { LotwStatus, Qso } from './api';

export const n = (x: number) => x.toLocaleString('en-US');
export const date = (iso: string) => iso.slice(0, 10);
export const utc = (iso: string) => iso.slice(11, 16);
/** "20M" to "20 m", "70CM" to "70 cm". */
export const band = (b: string) => b.replace(/^(\d+(?:\.\d+)?)(C?M)$/i, (_, x: string, u: string) => `${x}${u.toLowerCase()}`);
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
/** What a state at a log service comes down to: the icon in the lists (components/StatusIcon.tsx). */
export type StateKind = 'confirmed' | 'matched' | 'there' | 'sent' | 'waiting' | 'off' | 'problem';
export interface ServiceState { label: string; kind: StateKind; cls: string; title: string }
export function lotw(q: Qso): ServiceState {
  if (q.lotw.confirmed) return { label: 'Confirmed', kind: 'confirmed', cls: 'ss-tag ss-good', title: `${q.call} confirmed it${q.lotw.confirmedOn ? ` ${q.lotw.confirmedOn}` : ''}` };
  const m: Record<LotwStatus, ServiceState> = {
    new: { label: 'To upload', kind: 'waiting', cls: 'ss-tag ss-warn', title: 'Goes to LoTW with the next upload' },
    uploaded: { label: 'Uploaded', kind: 'sent', cls: 'ss-tag ss-info', title: 'Sent, not seen in LoTW yet' },
    in_lotw: { label: 'In LoTW', kind: 'there', cls: 'ss-tag ss-info', title: `${q.call} has not confirmed it` },
    not_for_upload: { label: 'Held', kind: 'off', cls: 'ss-tag', title: q.lotw.problem ?? 'Not sent to LoTW' },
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
