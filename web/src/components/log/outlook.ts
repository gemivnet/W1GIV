// What LoTW and QRZ have of a QSO and what happens next, in plain words for the QSO page.
import type { Qso, Station } from '../../api';

/** The day of a QSO in this browser's zone, to compare with a profile's (local) dates. */
const localDay = (iso: string) => new Date(iso).toLocaleDateString('en-CA');

export function lotwOutlook(q: Qso, st: Station | undefined): string {
  if (q.fields.APP_W1GIV_BUSTED === 'Y') return 'Marked busted: it counts for nothing here. If LoTW was sent it, LoTW keeps that copy for good.';
  if (q.lotw.confirmed) return 'Confirmed. Nothing more to do.';
  if (q.lotw.status === 'in_lotw') return `LoTW has it. It confirms by itself when ${q.call} uploads the same contact.`;
  if (q.lotw.status === 'uploaded') return 'Sent, and LoTW has not shown it back yet. If it still has not after 72 hours it is sent again.';
  if (q.lotw.problem) return `It stays off LoTW. ${q.lotw.problem} Edit it to fix that.`;
  if (q.lotw.status === 'not_for_upload') return !st ? 'No station profile matches it, so it never uploads. Fix its date here or the profile on the Stations page.'
    : st.archive ? `${st.name} is an archived station: it never uploads.` : `${st.name} is set not to upload to LoTW.`;
  if (q.lotw.sent) return 'Waiting to be sent again: it was sent before, but LoTW never showed it. LoTW may have it, so a correction here is a new QSO.';
  const day = localDay(q.time);
  if (st && ((st.from && day < st.from) || (st.to && day > st.to))) return `Waiting, but dated outside ${st.name}'s dates, so it stays here until one of them is fixed.`;
  return 'Waiting. It goes up with the nightly sync, or with Upload now in the Logbook. Until then you can still change or delete it freely.';
}

export function qrzOutlook(q: Qso): string {
  const z = q.qrz;
  if (!z) return '';
  if (z.linked === false) return 'This station has no QRZ logbook.';
  switch (z.status) {
    case 'confirmed': return 'Confirmed there too. The Awards page counts it when Confirmed by is set to QRZ or either.';
    case 'uploaded': return 'QRZ has it. A change here replaces its copy with the next sync.';
    case 'error': return `QRZ refused it${z.error ? `: ${z.error}` : ''}. Change it and it is tried again.`;
    case 'skip': return q.fields.APP_W1GIV_BUSTED === 'Y' ? 'Off QRZ, because it is busted.' : 'Made before QRZ logging began, so it stays off QRZ.';
    default: return z.logid ? 'Changed since it went up: QRZ gets the new version with the next sync.' : 'Waiting. It goes with the next QRZ sync.';
  }
}
