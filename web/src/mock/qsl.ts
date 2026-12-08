// ═══ MOCK DATA ═══ Invented: not from the log, a feed or a radio. Every screen that renders it shows <Mock />.
// Delete what a real API replaces; web/src/sources.ts lists what is real and what is mock, panel by panel.
// Sample data for the QSL Cards screen: paper, bureau and scan tracking has no backend yet.
export interface CardRow {
  call: string; qso: string; route: 'Direct' | 'Bureau'; ret: string; addr: string;
  /** Chip class for the address/state column ('' = plain text). */
  ac: string; why: string;
  /** Detail panel values. */
  country: string; back: string; via: string; postage: string; verified: string;
}

const card = (call: string, qso: string, route: CardRow['route'], ret: string, addr: string, ac: string, why: string, country: string, back: string, via = 'Direct to the station', postage = route === 'Direct' ? '$1.70 intl stamp' : 'Bureau, no postage', verified = addr === 'Verified' ? 'From QRZ, verified 2 days ago' : addr === 'n/a' ? 'Not needed for bureau' : 'Needs a fresh lookup'): CardRow =>
  ({ call, qso, route, ret, addr, ac, why, country, back, via, postage, verified });

const OK = 'chip ok', W = 'chip warn';

export const TO_SEND: CardRow[] = [
  card('3B8FA', 'Dec 07 · 20 m CW', 'Direct', 'SAE + 2 IRC', 'Verified', OK, 'New DXCC', 'Mauritius', '3B8FA · 2026-12-07 · 14.025 CW · 599', 'QSL manager'),
  card('TI2CC', 'Oct 03 · 40 m SSB', 'Direct', 'Reply card', 'Verified', OK, 'Asked for card', 'Costa Rica', 'TI2CC · 2026-10-03 · 7.165 SSB · 57'),
  card('CO8LY', 'Dec 08 · 40 m CW', 'Direct', '$2 green stamp', 'Stale · 2024', W, 'Card collector', 'Cuba', 'CO8LY · 2026-12-08 · 7.012 CW · 579'),
  card('ZS6CCY', 'Dec 05 · 10 m SSB', 'Direct', 'SAE + 1 IRC', 'Missing', W, 'New DXCC', 'South Africa', 'ZS6CCY · 2026-12-05 · 28.480 SSB · 59'),
  card('W0AAE', 'Nov 14 · 20 m CW', 'Bureau', '', 'n/a', '', 'KWM-2A contact', 'United States', 'W0AAE · 2026-11-14 · 14.040 CW · 589'),
  card('G3SXW', 'Dec 01 · 15 m SSB', 'Bureau', '', 'n/a', '', 'Received his card', 'England', 'G3SXW · 2026-12-01 · 21.295 SSB · 59'),
  card('JA7QVI', 'Nov 30 · 30 m FT8', 'Bureau', '', 'n/a', '', 'Requested', 'Japan', 'JA7QVI · 2026-11-30 · 10.136 FT8 · -12'),
];

export const AWAITING: CardRow[] = [
  card('VK9NT', 'Sep 05 · 20 m CW', 'Direct', 'Sent Sep 06', '94 days', W, 'New DXCC', 'Norfolk Island', 'VK9NT · 2026-09-05 · 14.023 CW · 559'),
  card('FO5QB', 'Oct 11 · 15 m SSB', 'Direct', 'Sent Oct 13', '56 days', '', 'New DXCC', 'French Polynesia', 'FO5QB · 2026-10-11 · 21.260 SSB · 55'),
  card('EA6UN', 'Oct 20 · 40 m CW', 'Bureau', 'Sent Oct 24', '45 days', '', 'Band fill', 'Balearic Islands', 'EA6UN · 2026-10-20 · 7.018 CW · 579'),
  card('HK0NA', 'Nov 02 · 17 m FT8', 'Direct', 'Sent Nov 04', '34 days', '', 'New DXCC', 'Malpelo Island', 'HK0NA · 2026-11-02 · 18.100 FT8 · -08'),
];

export const RECEIVED: CardRow[] = [
  card('EA8TL', 'Dec 08 · 20 m USB', 'Direct', 'Nov 28', 'Scanned', OK, 'Matched', 'Canary Islands', 'EA8TL · 2026-12-08 · 14.215 SSB · 59'),
  card('PY2ZX', 'Dec 08 · 40 m SSB', 'Bureau', 'Nov 21', 'Scanned', OK, 'Matched', 'Brazil', 'PY2ZX · 2026-12-08 · 7.180 SSB · 57'),
  card('OH0Z', 'Aug 14 · 20 m CW', 'Direct', 'Oct 30', 'Scanned', OK, 'New DXCC', 'Aland Islands', 'OH0Z · 2026-08-14 · 14.021 CW · 599'),
];

export const SCANS = [
  { call: 'EA8TL', match: 'Matches Dec 08 · 20 m USB', act: 'Confirm' },
  { call: 'PY2ZX', match: 'Matches Dec 08 · 40 m SSB', act: 'Confirm' },
  { call: 'DL1???', match: 'Call unreadable, pick QSO', act: 'Match' },
];

export const PAPER_STATS = [
  { lbl: 'TO SEND', val: '7', sub: '4 direct · 3 bureau' },
  { lbl: 'POSTAGE OUT', val: '$86.40', sub: 'Stamps, IRCs, green stamps' },
];
