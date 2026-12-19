// The Logbook's filters: their place in the URL, and what they ask the server. The QSO page reads the same ones to
// step through the list it was opened from.
import type { QueryParams } from '../../api';

/** "20M" as 20m. */
export const bandName = (b: string) => b.toLowerCase();

/** The server's query for a Logbook URL's search part ("view=upload&q=K9ZZA"). */
export function listParams(search: string): QueryParams {
  const q = new URLSearchParams(search);
  const get = (k: string) => q.get(k) ?? '';
  const view = get('view');
  const month = new Date(); month.setUTCDate(1); month.setUTCHours(0, 0, 0, 0);
  return {
    station: get('station'), band: get('band'), mode: get('mode'), q: get('q').trim(),
    confirmed: view === 'unconfirmed' ? false : get('confirmed') === '' ? undefined : get('confirmed') === 'yes',
    lotw: view === 'upload' ? 'new' : undefined,
    qrz: get('qrz') || undefined,
    clublog: get('clublog') || undefined,
    hamqth: get('hamqth') || undefined,
    wrl: get('wrl') || undefined,
    since: view === 'month' ? month.toISOString() : undefined,
    archive: get('archive') === '0' ? false : undefined,
  };
}

/** A Logbook URL's search part without the bits that are not the list (a delete to undo, the open form). */
export function listSearch(search: string): string {
  const q = new URLSearchParams(search);
  for (const k of ['undo', 'add']) q.delete(k);
  return q.toString();
}

/** The address of a QSO opened from that list. */
export const qsoUrl = (id: number, search: string) => `/qso/${id}${search ? `?list=${encodeURIComponent(search)}` : ''}`;
