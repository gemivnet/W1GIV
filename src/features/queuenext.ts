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
  // our RR73 ends it: it is not sent again, and their 73 is not waited for (2027-01-01)
  return !!inst.wait && !inst.wait.replied && now <= inst.wait.until && !FINAL.test(words(inst.wait.last).at(-1) ?? '');
}
/** A message of ours that ends our contact with `dx`. */
export const ended = (message: string, dx: string): boolean => { const w = words(message); return w.length === 3 && bare(w[0]!) === dx && FINAL.test(w[2]!); };

const EXCHANGE = /^(R?[+-]\d{2}|RR73|RRR)$/;
/** Our message sent only once they have given us a report and we still need theirs: an R-report. */
const THEIRS_IN = /^R[+-]\d{2}$/;
/**
 * The station our transmission under way is part of a contact with: a report, R-report, RR73 or RRR to them. Any Reply,
 * Tx button click or Tx frequency change WSJT-X gets now restarts that transmission with the new message (its source:
 * `if(m_transmitting) m_restart=true`), so on 2026-12-15 a click 0.1 s into our RR73 sent a report to the clicked
 * station in its place: the station of the contact never got its RR73, and the other one got a report too early.
 */
export function sendingTo(inst: Instance): string | null {
  const st = inst.status;
  if (!st?.transmitting) return null;
  const w = words(st.txMessage);
  return w.length === 3 && w[0] !== 'CQ' && EXCHANGE.test(w[2]!) ? bare(w[0]!) : null;
}

/**
 * The station we are partway through a contact with, which an answer to anybody else would cut off: the one our signal
 * is sending a report or RR73 to now, or, with Enable Tx on, the one in the DX Call box when it has sent us a report or
 * R-report in the last two slots (what goes out next is the rest of that contact; the server's own switch to a late
 * answer leaves WSJT-X so, with its Tx message still the CQ before it). Also the one whose late answer the server is
 * waiting for after our last try at an R-report, RR73 or RRR (inst.wait, Enable Tx off): on 2026-12-16 a click in that
 * wait went to another station at once, the RR73 that came next was never answered with our 73, and WSJT-X never logged
 * the contact (N7ILO). The owner: finish first, then next. A plain report they never answered is no contact yet: a CQ
 * run still gives it up for the newest caller.
 */
export function exchangeWith(inst: Instance, now: number): string | null {
  const st = inst.status;
  if (!st) return null;
  if (st.transmitting) return sendingTo(inst);
  const w = inst.wait;
  if (w && !w.replied && now <= w.until && THEIRS_IN.test(words(w.last).at(-1) ?? '')) return bare(w.dx);
  const dx = bare(st.dxCall);
  if (!st.txEnabled || !dx) return null;
  const theirs = inst.addressed.get(`${dx}|${bandOf(st.dialHz)}`), mine = inst.sent?.at(-1);
  if (theirs && mine && Date.parse(mine.at) > theirs.at && ended(mine.message, dx)) return null; // answered with our RR73: over
  return theirs && now - theirs.at < 2 * periodS(st) * 1000 && /^R?[+-]\d{2}$/.test(words(theirs.message).at(-1)!) ? dx : null;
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
