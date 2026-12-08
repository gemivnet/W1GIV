// ═══ MOCK DATA ═══ Invented: not from the log, a feed or a radio. Every screen that renders it shows <Mock />.
// Delete what a real API replaces; web/src/sources.ts lists what is real and what is mock, panel by panel.
// Planned station profiles from the design canvas. None of these exist in stations.yaml yet.
export interface PlannedProfile { n: string; call: string; grid: string; loc: string; zones: string; lotw: string; note: string }

export const PLANNED: PlannedProfile[] = [
  { n: 'Portable', call: 'W1GIV/P', grid: 'Set per outing', loc: 'From GPS or typed', zones: 'Auto from grid', lotw: 'New location per outing', note: 'Logs offline and syncs when the laptop sees the server again.' },
  { n: 'Mobile', call: 'W1GIV/M', grid: 'Tracked per QSO', loc: 'Phone GPS', zones: 'Auto from grid', lotw: 'Grid stamped per QSO', note: 'Grid and county update as you drive, so each QSO keeps where it actually happened.' },
  { n: 'Aeronautical mobile', call: 'W1GIV/AM', grid: 'From aircraft GPS', loc: 'RV-12iS', zones: 'Auto from position', lotw: 'Excluded from fixed-location awards', note: 'Position comes from the flight track. Altitude and tail number are saved with each QSO.' },
];
