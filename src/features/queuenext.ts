// Queue next (2026-12-14, after a station was called in the middle of its QSO with another): a station clicked while our
// contact is under way, or while it is busy with somebody else, is called once both are over. One at a time, the
// newest click wins. The hub (wsjtx.ts) asks queueNext twice a second what to do.
import { bandOf, bare, periodS, type DecodeOut, type Instance } from './wsjtx.js';

export interface Queued {
  /** The row he clicked. */ d: DecodeOut;
  call: string; band: string;
  /** When he clicked (ms). */ at: number;
  /** When the station was first seen busy since then (ms): waited on for BUSY_MS. */ busySince?: number;
  /** Who they were working when the page was last told, so it is told once per partner. */ told?: string;
}
export type QueueStep = { do: 'wait' } | { do: 'busy'; with: string } | { do: 'go'; d: DecodeOut } | { do: 'drop'; why: string };

/** How long a station busy with someone else is waited for, and how long a queued call lasts at all. */
export const BUSY_MS = 180_000, QUEUE_MS = 900_000;
const FINAL = /^(RR73|RRR|73)$/;
const words = (m: string) => m.trim().toUpperCase().split(/\s+/);

/**
 * Who `call` is in a QSO with on `band`: its newest message of the last 2 minutes is a report, R-report or grid to
 * another station ("K2XYZ K1ABC -12"). A CQ, or an RR73, RRR or 73, means it is free, and so does a message to us.
 */
export function workingWith(inst: Instance, call: string, band: string, me: string, now: number): string | null {
  for (let i = inst.decodes.length - 1; i >= 0; i--) {
    const x = inst.decodes[i]!;
    if (x.offAir || x.wspr || x.band !== band || !x.call || bare(x.call) !== call) continue;
    if (now - Date.parse(x.at) > 120_000) return null;
    const w = words(x.message);
    if (w[0] === 'CQ' || w[0] === 'QRZ' || w.length < 3) return null;
    const to = bare(w[0]), last = w.at(-1)!;
    if (to === bare(me) || FINAL.test(last)) return null;
    return /^R?[+-]\d{2}$/.test(last) || (/^[A-R]{2}\d{2}$/.test(last) && last !== 'RR73') ? to : null;
  }
  return null;
}

/**
 * Our own contact is under way: something is about to go out or going out, the server stopped calling and still gives
 * them their two slots to answer late (inst.wait), or we sent RR73 and their turn to ask for it again has not gone by
 * (they may send their R-report once more).
 */
export function contactOn(inst: Instance, now: number): boolean {
  const st = inst.status;
  if (!st) return true;
  if (st.transmitting || st.txEnabled) return true;
  if (inst.wait && !inst.wait.replied && now <= inst.wait.until) return true;
  const last = inst.lastTx;
  if (!last) return false;
  const w = words(last.message), kind = w.at(-1)!;
  if (kind !== 'RR73' && kind !== 'RRR') return false;
  const P = periodS(st) * 1000, slot = Math.floor((last.start + 1000) / P) * P;
  const theirs = inst.addressed.get(`${bare(w[0])}|${bandOf(st.dialHz)}`);
  if (theirs && theirs.at > last.end) return !FINAL.test(words(theirs.message).at(-1)!) && now <= theirs.at + P;
  return now < slot + 2 * P + 300;
}

/** The message to answer now: their newest CQ (or call to us) on the band, else the one he clicked. */
function freshest(inst: Instance, q: Queued): DecodeOut {
  for (let i = inst.decodes.length - 1; i >= 0; i--) {
    const x = inst.decodes[i]!;
    if (x.seq <= q.d.seq) break;
    if (x.offAir || x.lowConfidence || x.band !== q.band || !x.call || bare(x.call) !== q.call) continue;
    if (x.cq || x.toMe) return x;
  }
  return q.d;
}

export function queueNext(inst: Instance, q: Queued, me: string, now: number): QueueStep {
  const st = inst.status;
  if (!st || now - Date.parse(inst.lastSeen) > 60_000) return { do: 'drop', why: 'WSJT-X went quiet' };
  if (st.dialHz && bandOf(st.dialHz) !== q.band) return { do: 'drop', why: 'the radio went to another band' };
  if (now - q.at > QUEUE_MS) return { do: 'drop', why: 'it waited 15 minutes' };
  if (contactOn(inst, now)) return { do: 'wait' };
  const other = workingWith(inst, q.call, q.band, me, now);
  if (other) {
    if (q.busySince !== undefined && now - q.busySince > BUSY_MS) return { do: 'drop', why: `${q.call} was still working ${other} after 3 minutes` };
    return { do: 'busy', with: other };
  }
  return { do: 'go', d: freshest(inst, q) };
}
