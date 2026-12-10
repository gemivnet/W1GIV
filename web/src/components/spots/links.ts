// Where "Work" and "Log" lead: the log form on Operate, filled in from the address.
import { spotTune } from '../../api/rigs';

/** /?call=K9ZZA&freq=14.074&mode=FT8: freq in MHz. What is not known is left out. */
export function logFormUrl(x: { call?: string; hz?: number; mode?: string }): string {
  const q = new URLSearchParams();
  if (x.call) q.set('call', x.call.trim().toUpperCase());
  if (x.hz) q.set('freq', String(Number((x.hz / 1e6).toFixed(6))));
  if (x.mode) q.set('mode', x.mode.trim().toUpperCase());
  const s = q.toString();
  return s ? `/?${s}` : '/';
}

/** A spot (kHz) in the log form, on the dial frequency Tune would set. */
export const spotLogUrl = (s: { call: string; freq: number; mode: string }) => logFormUrl({ call: s.call, hz: spotTune(s.freq, s.mode).freq, mode: s.mode });
