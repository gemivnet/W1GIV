// Who to call next. The owner's rule: a station that would be new or unconfirmed for an award first, when there is
// real evidence it can hear us; otherwise the likeliest answer.
import type { Hears } from './hears.js';
import type { Why } from './awards.js';

export interface Candidate {
  call: string; seq: number; hears: Hears | null; why: Why[]; missed: number;
  /** Their newest message opens a contact with us. */
  callsUs: boolean;
}
const WEIGHT: Record<Why['kind'], number> = { entity: 20, state: 16, zone: 15, grid: 14, 'entity-confirm': 11, 'state-confirm': 10, 'entity-band': 7, call: 0 };
/** Below this nobody stands out. */
const FLOOR = 0.2;

export const awardWeight = (why: Why[]) => Math.max(0, ...why.map((w) => WEIGHT[w.kind]));
export function likelihood(c: Pick<Candidate, 'hears' | 'missed' | 'callsUs'>): number {
  return c.callsUs ? 0.97 : (c.hears?.strength ?? 0.05) * 0.75 ** Math.min(c.missed, 5);
}
const real = (c: Pick<Candidate, 'hears' | 'callsUs'>) => c.callsUs || (!!c.hears && c.hears.kind !== 'weak');
/** 0 to 100, in the order `best` picks: an award with real evidence above anything without. */
export function score(c: Omit<Candidate, 'call' | 'seq'>): number {
  const w = awardWeight(c.why), p = likelihood(c);
  return Math.round(w && real(c) ? 60 + w + 20 * p : 60 * p);
}
export function pickBest(cs: Candidate[]): { call: string; seq: number; reason: string } | null {
  const ok = cs.filter((c) => likelihood(c) >= FLOOR && (real(c) || c.missed === 0));
  const top = ok.sort((a, b) => score(b) - score(a) || likelihood(b) - likelihood(a) || b.seq - a.seq)[0];
  return top ? { call: top.call, seq: top.seq, reason: reason(top) } : null;
}
export function reason(c: Candidate): string {
  const w = c.why.find((x) => WEIGHT[x.kind] > 0);
  const how = c.callsUs ? 'calling you' : c.hears?.text ?? '';
  const s = [w?.text, how].filter(Boolean).join(', ');
  return s ? s[0]!.toUpperCase() + s.slice(1) : 'calling CQ';
}
