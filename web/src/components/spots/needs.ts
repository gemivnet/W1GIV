// Words for what a spot would add to the awards (src/features/spots/needs.ts works it out).
import { band } from '../../format';
import type { SpotNeed } from '../../api/spots';

export const AWARD_NAMES = { DXCC: 'DXCC', WAS: 'Worked All States', WAZ: 'Worked All Zones', VUCC: 'VUCC' } as const;
const bandText = (b?: string) => (b ? band(b).replace(' ', '') : '');

/** Chip text: "New DXCC", "New state OH", "Zone 22 not confirmed". */
export function needLabel(n: SpotNeed): string {
  if (n.status === 'new') {
    if (n.award === 'DXCC') return n.band ? `Country new on ${bandText(n.band)}` : 'New DXCC';
    return n.award === 'WAS' ? `New state ${n.key}` : n.award === 'WAZ' ? `New zone ${n.key}` : `New grid ${n.key}`;
  }
  const what = n.award === 'WAZ' ? `Zone ${n.key}` : n.award === 'DXCC' ? 'DXCC' : n.key;
  return `${what} not confirmed${n.award === 'DXCC' && n.band ? ` on ${bandText(n.band)}` : ''}`;
}

/** One line naming the award: "DXCC: Mauritius, worked but not confirmed in LoTW". */
export function needText(n: SpotNeed): string {
  return `${AWARD_NAMES[n.award]}: ${n.name}${n.band ? ` on ${bandText(n.band)}` : ''}, ${n.status === 'new' ? 'never worked' : 'worked but not confirmed in LoTW'}`;
}
