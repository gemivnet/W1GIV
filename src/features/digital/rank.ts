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
const WEIGHT: Record<Why['kind'], number> = { entity: 20, state: 16, zone: 15, grid: 14, 'entity-confirm': 11, 'state-confirm': 10, 'grid-confirm': 8, 'entity-band': 7, 'grid-band-confirm': 5, call: 0 };
/** Below this nobody stands out. */
const FLOOR = 0.2;
/** Calls in a day that led nowhere, after which a station is no longer suggested (two runs of two). */
const GIVE_UP = 4;

export const awardWeight = (why: Why[]) => Math.max(0, ...why.map((w) => (w.weak ? 0 : WEIGHT[w.kind])));
export function likelihood(c: Pick<Candidate, 'hears' | 'missed' | 'callsUs' | 'chance'>): number {
  return c.callsUs ? 0.97 : c.chance ?? (c.hears?.strength ?? 0.05) * 0.6 ** Math.min(c.missed / 2, 5);
}
/** A new DXCC entity, CQ zone or state: always worth the try, however unlikely (the owner, 2026-12-15, about a new
 *  DXCC and state at 20%: "I really need them so I will try"). */
export const mustWork = (why: Why[]) => why.some((w) => !w.weak && (w.kind === 'entity' || w.kind === 'zone' || w.kind === 'state'));
// "can probably hear us": a report from them or a neighbour, or a learned chance of 40% or more (the owner, 2026-12-15:
// calls given 50%+ with no report were answered 52% of the time); a must-work goes first without it
const real = (c: Pick<Candidate, 'hears' | 'callsUs' | 'chance' | 'why'>) => c.callsUs || c.hears?.kind === 'them' || c.hears?.kind === 'neighbor' || (c.chance ?? 0) >= 0.4 || mustWork(c.why);
/** 0 to 100, in the order `best` picks: an award with real evidence above anything without. */
export function score(c: Omit<Candidate, 'call' | 'seq'>): number {
  const w = awardWeight(c.why), p = likelihood(c);
  if (c.callsUs) return 98 + (w ? 2 : 0);
  // a new DXCC, zone or state above everything but a caller (85 to 95; nothing else reaches 82), the likelier first
  if (mustWork(c.why)) return Math.round(85 + 10 * p * 0.6 ** (c.missed / 2));
  // calls that led nowhere wear the award down too, or a hopeless one would stay on top for good
  return Math.round(w && real(c) ? 40 * p + (30 + w) * 0.6 ** (c.missed / 2) : 60 * p);
}
export function pickBest(cs: Candidate[]): { call: string; seq: number; reason: string } | null {
  const ok = cs.filter((c) => (likelihood(c) >= FLOOR || mustWork(c.why)) && (real(c) || c.missed === 0) && (c.callsUs || c.missed < GIVE_UP));
  const top = ok.sort((a, b) => score(b) - score(a) || likelihood(b) - likelihood(a) || b.seq - a.seq)[0];
  return top ? { call: top.call, seq: top.seq, reason: reason(top) } : null;
}
/** Why it is the one: the award, and evidence that they hear us only when it is evidence (a report from them or a
 *  neighbour); receivers near them and our copy of them prove nothing, so they are not quoted (2026-12-15 audit). */
export function reason(c: Candidate): string {
  const w = c.why.find((x) => WEIGHT[x.kind] > 0 && !x.weak);
  const how = c.callsUs ? 'calling you' : c.hears && (c.hears.kind === 'them' || c.hears.kind === 'neighbor') ? c.hears.text : '';
  const s = [w?.text ?? '', how].filter(Boolean).join(', ');
  return s ? s[0]!.toUpperCase() + s.slice(1) : 'Calling CQ';
}

/**
 * How much a station is worth calling now, one word the page colours and sorts by (the owner's choice, 2026-12-15):
 * must (a new DXCC, CQ zone or state, or a grid being looked for), worth (an unconfirmed one, or nothing new but a
 * good chance), plain, skip (worked on this band, under 25% with nothing big, or missed twice today). Measured on his
 * calls: 50%+ answered 62%, 25 to 45% 36%, under 25% 10%.
 */
export type Tier = 'must' | 'worth' | 'plain' | 'skip';
export function tierOf(c: { why: Why[]; chance?: number; missed: number; callsUs: boolean; workedOnBand: boolean }): Tier {
  const big = c.why.some((w) => w.big && !w.weak);
  if (c.callsUs) return big ? 'must' : 'worth';
  if (c.workedOnBand) return 'skip';
  if (big) return 'must';
  if (c.missed >= 2 || (c.chance !== undefined && c.chance < 0.25)) return 'skip';
  // a grid unconfirmed on this band only counts when it is looked for (advice() leaves it out otherwise)
  if (c.why.some((w) => !w.weak && !w.big && w.kind !== 'call')) return 'worth';
  return c.chance !== undefined && c.chance >= 0.5 ? 'worth' : 'plain';
}
