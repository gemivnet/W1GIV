// What a station on the air would add to the live station's awards: new (never worked), worked but not confirmed in
// LoTW, or nothing. Reads the same counts as the Awards page (extras.ts awards()), so the two always agree: an archived
// profile's contacts and busted calls never count.
import { noArrlCredit, parkStates, VUCC_GOAL, US_ENTITIES, usState, type AwardProgress } from '../../extras.js';

export interface SpotNeed {
  award: 'DXCC' | 'WAS' | 'WAZ' | 'VUCC';
  /** Entity number, state, CQ zone or 4-character grid. */
  key: string;
  /** In words: "Mauritius", "OH", "zone 39", "EN52". */
  name: string;
  status: 'new' | 'unconfirmed';
  /** Only for this band: a DXCC entity already worked elsewhere, or a VUCC grid. */
  band?: string;
}
export interface SpotFacts { dxcc: number | null; entity: string | null; state: string | null; zone: number | null; grid: string | null; band: string }

/** Never worked, so worth a call. What is worked and only waits for a confirmation is shown, not "needed". */
export const isNeeded = (n: SpotNeed) => n.status === 'new';

const RANK: Record<string, number> = { DXCC: 0, WAS: 1, WAZ: 2, VUCC: 3 };
const rank = (n: SpotNeed) => (n.award === 'DXCC' && n.band ? 20 : 0) + (n.status === 'new' ? 0 : 10) + RANK[n.award]!;

export class AwardNeeds {
  private ent: Map<string, { confirmed: boolean; bands: Set<string>; conf: Set<string> }>;
  private states: Map<string, boolean>;
  private zones: Map<number, boolean>;
  private grids: Map<string, boolean>;

  constructor(a: AwardProgress) {
    const up = (l: string[]) => new Set(l.map((x) => x.toUpperCase()));
    this.ent = new Map(a.dxcc.entities.map((e) => [e.dxcc, { confirmed: e.confirmed, bands: up(e.bands), conf: up(e.confirmedBands) }]));
    this.states = new Map(a.was.states.map((s) => [s.state, s.confirmed]));
    this.zones = new Map(a.waz.zones.map((z) => [z.zone, z.confirmed]));
    this.grids = new Map(Object.entries(a.vucc).flatMap(([b, v]) => v.grids.map((g) => [`${b}|${g.grid}`, g.confirmed] as [string, boolean])));
  }

  /** The awards a contact with this station would move, strongest first. */
  of(x: SpotFacts): SpotNeed[] {
    const out: SpotNeed[] = [];
    const add = (n: Omit<SpotNeed, 'status'>, had: boolean | undefined) => { if (!had) out.push({ ...n, status: had === undefined ? 'new' : 'unconfirmed' }); };
    const band = x.band.toUpperCase();
    const arrl = !noArrlCredit(band);
    if (x.dxcc && arrl) {
      const key = String(x.dxcc), name = x.entity ?? `DXCC ${key}`, e = this.ent.get(key);
      add({ award: 'DXCC', key, name }, e?.confirmed);
      if (e && band) {
        if (!e.bands.has(band)) out.push({ award: 'DXCC', key, name, band, status: 'new' });
        else if (e.confirmed && !e.conf.has(band)) out.push({ award: 'DXCC', key, name, band, status: 'unconfirmed' });
      }
    }
    const state = usState(x.state);
    if (state && arrl && (!x.dxcc || US_ENTITIES.includes(String(x.dxcc)))) add({ award: 'WAS', key: state, name: state }, this.states.get(state));
    if (x.zone) add({ award: 'WAZ', key: String(x.zone), name: `zone ${x.zone}` }, this.zones.get(x.zone));
    if (x.grid && VUCC_GOAL[band]) add({ award: 'VUCC', key: x.grid, name: x.grid, band }, this.grids.get(`${band}|${x.grid}`));
    return out.sort((a, b) => rank(a) - rank(b));
  }
}

/** The state a park is in, from POTA's location ("US-OH"); a park in two states says neither. */
export function parkState(location: string | undefined): string | null {
  const all = parkStates(location);
  return all.length === 1 ? all[0]! : null;
}
