// Which of the stations on the band are worth a sound, and which sound. Kept free of React so it can be tested.
import { periodStart, type WInstance, type WsjtxReply } from '../../api/wsjtx';
import type { CallAdvice } from '../../api/digital';
import { awardChips, bare, newGrid, passes, rowAction, rowCtx, seeking, workedHere, type Filters } from './logic';

/** big: a new DXCC entity, CQ zone or state. small: anything else new. */
export interface NewStation { call: string; key: string; kind: 'big' | 'small'; why: string }
export interface NewOptions {
  filters: Filters; awards: WsjtxReply['awards']; advice: { calls: Record<string, CallAdvice> } | null;
  /** The station we are in a contact with. */ busy: string | null; stalled: string | null;
  /** When the page opened (ms): what was there before is not news. */ opened: number;
  now: number; hidden: boolean;
}
const BIG = new Set(['entity', 'zone', 'state']);

/**
 * The new stations of the last four periods (what the list shows) that a click would call, one entry each; one busy
 * with someone else says nothing until it is free. With a filter for new ones on: whatever it lets through. With none
 * on: only a big one, however unlikely. During a contact of ours only big ones; the rest come up after it, if they are
 * still there.
 */
export function newStations(inst: WInstance, o: NewOptions): NewStation[] {
  if (!inst.online) return [];
  const ctx = rowCtx(inst, o.now, o.stalled), seek = seeking(o.filters), maxAge = Math.max(o.hidden ? 90_000 : 0, 4 * (inst.periodS ?? 15) * 1000);
  const out = new Map<string, NewStation>();
  for (const d of inst.decodes) {
    const call = bare(d.call);
    // a low-confidence decode may be a station that is not there; a real one is decoded again
    if (!d.call || d.toMe || d.isNew === false || d.wspr || d.lowConfidence || d.notForMe || call === o.busy || call === ctx.me || workedHere(d)) continue;
    if (Date.parse(d.at) < Math.max(o.opened, inst.bandSince ? Date.parse(inst.bandSince) : 0) || o.now - periodStart(d.utc, o.now) > maxAge) continue;
    if (inst.logged.some((l) => l.id && bare(l.call) === call && (!d.band || l.band.toUpperCase() === d.band.toUpperCase()))) continue;
    const a = o.advice?.calls[d.call];
    if (o.advice && !a) continue; // too new for the server's word, which comes within seconds
    const chips = a ? [] : awardChips(d, inst.who?.[d.call]?.state, o.awards);
    const big = a ? a.why.some((w) => BIG.has(w.kind)) : d.needed === 'entity' || chips.some((c) => c.text.startsWith('New '));
    // a station busy with someone else stays quiet until it can be called (a click on it would only queue it)
    const act = rowAction(d, ctx);
    if (!act || act === 'queue' || !passes(d, o.filters, { inst, awards: o.awards, advice: o.advice })) continue;
    // with nothing looked for, a new DXCC, CQ zone or state still sounds, however unlikely (the owner, 2026-12-15:
    // "I really need them so I will try")
    if (!seek && !big) continue;
    if (o.busy && !big) continue;
    const grid = newGrid(a, o.filters);
    // an unconfirmed grid alone lets a row through Looking for but rings nothing (the owner, 2026-12-14)
    const reasons = a?.why.filter((w) => w.kind !== 'call' && w.kind !== 'entity-band' && !w.weak && (w.kind !== 'grid-band-confirm' || o.filters.looking === 'gridconfirm')) ?? [];
    if (!grid && reasons.length && reasons.every((w) => w.kind === 'grid-confirm' || w.kind === 'grid-band-confirm')) continue;
    const why = reasons[0]?.text ?? (grid ? `New grid: ${grid}` : chips[0]?.text ?? 'New DXCC');
    out.set(call, { call: d.call, key: `${call}|${d.band ?? ''}`, kind: big ? 'big' : 'small', why });
  }
  return [...out.values()];
}
