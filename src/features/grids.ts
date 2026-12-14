// The grid squares contacted, for the Map page (grid squares): one entry per 4-character grid, with its contacts. The contacts
// are the ones that count toward grids for a station (VUCC's rule: profiles within 124 miles), or every station's.
import { awardContacts, type AwardContact, type Via } from '../extras.js';
import type { Log } from '../db.js';
import type { Feature } from './types.js';

export interface GridSquare { grid: string; confirmed: boolean; contacts: { id: number; call: string; band: string; mode: string; at: string; confirmed: boolean }[] }

/** The contacts a grid count uses; station "all" takes every one in the log. */
/** `via`: whose confirmations count (LoTW, QRZ, or either; the map's "Confirmed by"). */
export function gridContacts(log: Log, station?: string, via: Via = 'both'): AwardContact[] {
  if (station !== 'all') return awardContacts(log, station, via).contacts.filter((c) => c.use.vucc);
  const seen = new Map<number, AwardContact>();
  for (const s of [undefined, ...log.stationList.map((x) => x.id)]) for (const c of awardContacts(log, s, via).contacts) if (c.own) seen.set(c.id, c);
  return [...seen.values()];
}

export function gridMap(log: Log, station?: string) {
  const contacts = gridContacts(log, station), by = new Map<string, GridSquare>();
  for (const c of [...contacts].sort((a, b) => b.ts.localeCompare(a.ts))) {
    if (!c.grid) continue;
    const g = by.get(c.grid) ?? { grid: c.grid, confirmed: false, contacts: [] };
    g.confirmed ||= c.qsl;
    g.contacts.push({ id: c.id, call: c.call, band: c.band.toUpperCase(), mode: c.mode, at: c.ts, confirmed: c.qsl });
    by.set(c.grid, g);
  }
  const home = awardContacts(log, station === 'all' ? undefined : station).home;
  return {
    home: log.stationList.find((s) => s.id === home)?.grid.slice(0, 4).toUpperCase() ?? null,
    grids: [...by.values()], total: contacts.length, noGrid: contacts.filter((c) => !c.grid).length,
  };
}

export const grids: Feature = {
  name: 'grids',
  routes: [{ method: 'GET', path: '/api/grids', handle: ({ log, url }) => gridMap(log, url.searchParams.get('station') || undefined) }],
};
