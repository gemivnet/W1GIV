// Calling CQ goes on after each contact, until the operator stops it: what to do next, from what WSJT-X says. The hub
// (wsjtx.ts) does it. It begins only with Call CQ on the site, and only calls again when the contact is over or the
// station gave up: transmit going off for any other reason was somebody's decision, and ends it.
import { bandOf, bare, opensQso, periodS, type DecodeOut, type Instance } from './wsjtx.js';

export interface CqRun {
  text: string; dialHz: number; mode: string; since: number;
  /** When the server last had WSJT-X send something: what went out before that says nothing about now. */ askedAt: number;
  /** What that was. WSJT-X's own txMessage will not do: until the next transmission starts it is still the last one's. */ asked: 'cq' | 'answer';
  /** A station that does not get our answer. */ gaveUp?: string; busy?: boolean;
}
export type CqStep = { do: 'wait' } | { do: 'cq' } | { do: 'answer'; d: DecodeOut } | { do: 'end'; why: string };

const FINAL = /^(RR73|RRR|73)$/;
const WAIT: CqStep = { do: 'wait' };

/** `recent`: in the log on this band a few minutes ago, so a call of theirs is the end of that contact. */
export function cqNext(inst: Instance, run: CqRun, now: number, recent: (call: string, band: string) => boolean): CqStep {
  const st = inst.status;
  if (!st) return WAIT;
  if (now - Date.parse(inst.lastSeen) > 60_000) return { do: 'end', why: 'WSJT-X went quiet' };
  if ((st.dialHz && Math.abs(st.dialHz - run.dialHz) > 100) || st.mode !== run.mode) return { do: 'end', why: 'the radio was tuned somewhere else' };
  if (!st.dialHz || st.transmitting || st.txEnabled) return WAIT;
  const last = inst.lastTx, at = last?.end ?? -Infinity;
  if (!last || at < run.askedAt) return now - run.askedAt > 15_000 ? { do: 'end', why: 'transmit did not come on in WSJT-X' } : WAIT;

  const w = last.message.trim().toUpperCase().split(/\s+/), to = bare(w[0]), kind = w.at(-1)!;
  if (w[0] === 'CQ') return { do: 'end', why: st.txWatchdog ? 'nobody answered for as long as WSJT-X allows' : 'transmit was turned off in WSJT-X' };
  // the slot it began in (a second early is the clocks): its end may have been heard of late
  const P = periodS(st) * 1000, slot = Math.floor((last.start + 1000) / P) * P, band = bandOf(st.dialHz);
  const callers = [...inst.addressed.values()].filter((c) => c.band === band);
  const theirs = callers.filter((c) => bare(c.call) === to).sort((a, b) => b.at - a.at)[0];
  let over: boolean;
  if (kind === '73') over = true;
  else if (kind === 'RR73' || kind === 'RRR') {
    // not before their turn has gone by: they may ask for it again
    over = theirs && theirs.at > at ? FINAL.test(theirs.message.toUpperCase().split(/\s+/).at(-1)!) || now > theirs.at + P
      : now >= slot + 2 * P + 300 && (!st.decoding || now > slot + 2 * P + 2500);
  } else over = run.gaveUp === to || (!!inst.wait && inst.wait.dx === to && !inst.wait.replied && now > inst.wait.until);
  if (!over) return now - at > 6 * P ? { do: 'end', why: `the contact with ${to} stopped halfway` } : WAIT;
  // never a transmission that begins in the middle of our slot: moving the signal takes up to 2 s more, which an FT4
  // slot has no room for
  const phase = ((now - slot) % (2 * P)) / P;
  if (phase >= (P < 10_000 ? 0 : 0.12) && phase <= 0.76) return WAIT;

  // somebody is calling already (they heard us finish): they come before the next CQ
  const next = callers.filter((c) => bare(c.call) !== to && now - c.at < 1.5 * P && opensQso(c.message) && !recent(bare(c.call), band)).sort((a, b) => b.snr - a.snr)[0];
  const d = next && [...inst.decodes].reverse().find((x) => x.toMe && x.call === next.call && x.utc === next.utc && !x.lowConfidence);
  return d ? { do: 'answer', d } : { do: 'cq' };
}
