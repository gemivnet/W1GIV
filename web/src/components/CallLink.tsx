// A callsign that opens its QRZ.com page in a new tab. Portable and mobile suffixes and prefixes (W1AW/M, VE3/W1AW)
// open the home call's page, since QRZ files each operator under the base call.

import type { CSSProperties, SyntheticEvent } from 'react';

/** The call QRZ files a station under: the longest slash part that looks like a callsign. */
export function baseCall(call: string): string {
  const parts = call.toUpperCase().split('/').filter(Boolean);
  const calls = parts.filter((p) => /\d/.test(p) && /[A-Z]/.test(p) && p.length >= 3);
  return (calls.sort((a, b) => b.length - a.length)[0] ?? parts[0] ?? call).toUpperCase();
}

export const qrzUrl = (call: string) => `https://www.qrz.com/db/${encodeURIComponent(baseCall(call))}`;

/**
 * The call as a link to QRZ. Clicks and keys do not reach the row underneath (rows often open the QSO), so the link and the
 * row each keep their own job.
 */
export function CallLink({ call, className = 'm', style }: { call: string; className?: string; style?: CSSProperties }) {
  const stop = (e: SyntheticEvent) => e.stopPropagation();
  return (
    <a href={qrzUrl(call)} target="_blank" rel="noreferrer" onClick={stop} onKeyDown={stop} className={className}
      title={`Open ${baseCall(call)} on QRZ.com`} style={{ color: 'inherit', textDecoration: 'none', fontWeight: 600, ...style }}>
      {call}
    </a>
  );
}
