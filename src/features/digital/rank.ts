// Who to call next. The owner's rule: a station that would be new or unconfirmed for an award first, when there is
// real evidence it can hear us; otherwise the likeliest answer. A station calling us comes before everything.
// What counts as evidence was measured on his own calls (2026-12-10 audit): a report from the station itself 57%
// answered; receivers near it 25%, no better than the 32% of all calls; a strong copy of them (-8 or better) about half.
import type { Hears } from './hears.js';
import type { Why } from './awards.js';

export interface Candidate {
  call: string; seq: number; hears: Hears | null; why: Why[]; missed: number;
  /** Their newest message opens a contact with us. */
  callsUs: boolean;
  /** The learned chance of an answer (chance.ts), 0 to 1, when there is one. */ chance?: number;
}
const WEIGHT: Record<Why['kind'], number> = { entity: 20, state: 16, zone: 15, grid: 14, 'entity-confirm': 11, 'state-confirm': 10, 'grid-confirm': 8, 'entity-band': 7, call: 0 };
/** Below this nobody stands out. */
const FLOOR = 0.2;
/** Calls in a day that led nowhere, after which a station is no longer suggested (two runs of two). */
const GIVE_UP = 4;

export const awardWeight = (why: Why[]) => Math.max(0, ...why.map((w) => (w.weak ? 0 : WEIGHT[w.kind])));
export function likelihood(c: Pick<Candidate, 'hears' | 'missed' | 'callsUs' | 'chance'>): number {
  return c.callsUs ? 0.97 : c.chance ?? (c.hears?.strength ?? 0.05) * 0.6 ** Math.min(c.missed / 2, 5);
}
const real = (c: Pick<Candidate, 'hears' | 'callsUs'>) => c.callsUs || c.hears?.kind === 'them' || c.hears?.kind === 'neighbor';
/** 0 to 100, in the order `best` picks: an award with real evidence above anything without. */
export function score(c: Omit<Candidate, 'call' | 'seq'>): number {
  const w = awardWeight(c.why), p = likelihood(c);
  if (c.callsUs) return 98 + (w ? 2 : 0);
  // calls that led nowhere wear the award down too, or a hopeless one would stay on top for good
  return Math.round(w && real(c) ? 40 * p + (30 + w) * 0.6 ** (c.missed / 2) : 60 * p);
}
export function pickBest(cs: Candidate[]): { call: string; seq: number; reason: string } | null {
  const ok = cs.filter((c) => likelihood(c) >= FLOOR && (real(c) || c.missed === 0) && (c.callsUs || c.missed < GIVE_UP));
  const top = ok.sort((a, b) => score(b) - score(a) || likelihood(b) - likelihood(a) || b.seq - a.seq)[0];
  return top ? { call: top.call, seq: top.seq, reason: reason(top) } : null;
}
export function reason(c: Candidate): string {
  const w = c.why.find((x) => WEIGHT[x.kind] > 0 && !x.weak);
  const how = c.callsUs ? 'calling you' : c.hears?.text ?? '';
  const s = [w?.text ?? (c.callsUs ? '' : `${c.why.some((x) => x.kind === 'call') ? 'never contacted, ' : ''}nothing new for awards`), how].filter(Boolean).join(', ');
  return s ? s[0]!.toUpperCase() + s.slice(1) : 'calling CQ';
}
