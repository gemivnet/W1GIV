// A callsign that opens the side panel (history, what it is needed for, lookup). It is still a link to the station's
// QRZ.com page, so ctrl click, middle click and "open in new tab" go there. Portable and mobile suffixes and prefixes
// (W1AW/M, VE3/W1AW) use the home call's page, since QRZ files each operator under the base call.

import type { CSSProperties, SyntheticEvent } from 'react';
import { callClick } from '../callpanel';

/** The call QRZ files a station under: the longest slash part that looks like a callsign. */
export function baseCall(call: string): string {
  const parts = call.toUpperCase().split('/').filter(Boolean);
  const calls = parts.filter((p) => /\d/.test(p) && /[A-Z]/.test(p) && p.length >= 3);
  return (calls.sort((a, b) => b.length - a.length)[0] ?? parts[0] ?? call).toUpperCase();
}

export const qrzUrl = (call: string) => `https://www.qrz.com/db/${encodeURIComponent(baseCall(call))}`;

/**
 * Clicks and keys do not reach the row underneath: rows open a QSO, and on Digital a row TRANSMITS. Pass `freq` (MHz)
 * and `mode` where the station is being heard, and `grid` as heard, so the panel can offer to work it and say how far.
 */
export function CallLink({ call, className = 'm', style, freq, mode, grid }: { call: string; className?: string; style?: CSSProperties; freq?: number | string; mode?: string; grid?: string | null }) {
  const stop = (e: SyntheticEvent) => e.stopPropagation();
  return (
    <a href={qrzUrl(call)} target="_blank" rel="noreferrer" onClick={(e) => callClick(e, { call, freq, mode, grid })} onAuxClick={stop} onDoubleClick={stop} onKeyDown={stop} onKeyUp={stop}
      className={className} aria-haspopup="dialog" title={`${call}: history, lookup and QRZ`} style={{ color: 'inherit', textDecoration: 'none', fontWeight: 600, ...style }}>
      {call}
    </a>
  );
}
