// Sample data for the Awards screen: awards the backend cannot count yet (VUCC, WAZ) and contacts by rig.
export interface SampleTile { name: string; conf: number; worked: number; goal: number; next: string }

export const SAMPLE_TILES: SampleTile[] = [
  { name: 'VUCC · 6 M', conf: 38, worked: 51, goal: 100, next: '13 grids awaiting confirmation' },
  { name: 'WAZ', conf: 31, worked: 34, goal: 40, next: 'Zones 22, 23, 26 never worked' },
];

export const SAMPLE_RIGS: [string, number][] = [
  ['IC-7100', 1204], ['IC-735', 182], ['IC-275H', 96], ['IC-475H', 41], ['TS-520S', 37], ['KWM-2A', 12], ['IC-1275A', 8],
];
