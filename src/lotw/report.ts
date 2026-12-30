// Downloading from LoTW: the lotwreport.adi endpoint.
//
// LoTW has no API keys; the report takes the website username and password as query parameters over HTTPS.
// Two incremental queries cover everything:
//   qso_qsl=no  + qso_qsorxsince   every QSO accepted since the last pull (what we, or a past logger, uploaded)
//   qso_qsl=yes + qso_qslsince     every QSL (confirmation) recorded since the last pull
// Each response header carries APP_LoTW_LASTQSORX / APP_LoTW_LASTQSL, the watermark for the next run.
// A bad login returns an HTML page instead of ADIF, which is treated as an error, never as "no QSOs".

import { parseAdif, type AdifFile, type AdifRecord } from '../adif.js';
import { LOG, readBytes, secretFetch } from '../net.js';

export interface ReportQuery {
  kind: 'qsos' | 'qsls';
  /** 'YYYY-MM-DD HH:MM:SS' (LoTW's own format); omitted means everything. */
  since?: string;
}

export interface ReportResult {
  records: AdifRecord[];
  watermark?: string;
  header: AdifRecord;
}

export class LotwAuthError extends Error {}

export async function fetchReport(
  creds: { username: string; password: string; baseUrl: string },
  q: ReportQuery,
  fetchImpl: typeof fetch = fetch,
): Promise<ReportResult> {
  const params = new URLSearchParams({
    login: creds.username,
    password: creds.password,
    qso_query: '1',
    qso_qsl: q.kind === 'qsls' ? 'yes' : 'no',
    qso_qsldetail: 'yes',
    qso_mydetail: 'yes',
    qso_withown: 'yes',
  });
  if (q.kind === 'qsls') params.set('qso_qslsince', q.since ?? '1900-01-01');
  else params.set('qso_qsorxsince', q.since ?? '1900-01-01');
  const res = await secretFetch(`${creds.baseUrl}/lotwuser/lotwreport.adi?${params}`, {
    headers: { 'User-Agent': 'w1giv-station-manager' },
    signal: AbortSignal.timeout(10 * 60 * 1000),
  }, fetchImpl);
  if (!res.ok) throw new Error(`LoTW report HTTP ${res.status}`);
  return parseReport(await readBytes(res, LOG));
}

export function parseReport(body: string | Buffer): ReportResult {
  const text = typeof body === 'string' ? body : body.toString('latin1');
  if (!/<eoh>/i.test(text)) {
    if (/password incorrect|username\/password/i.test(text)) throw new LotwAuthError('LoTW rejected the username/password');
    throw new Error('LoTW returned something that is not an ADIF report');
  }
  const file: AdifFile = parseAdif(body);
  const records = file.records.filter((r) => r.CALL);
  const declared = Number(file.header.APP_LOTW_NUMREC ?? NaN);
  if (Number.isFinite(declared) && declared !== records.length) {
    throw new Error(`LoTW report truncated: header says ${declared} records, got ${records.length}`);
  }
  const watermark = file.header.APP_LOTW_LASTQSL ?? file.header.APP_LOTW_LASTQSORX;
  return { records, watermark: watermark?.trim() || undefined, header: file.header };
}

/** Stable identity of a LoTW record: owner call, worked call, band, mode group, date and time. */
export function lotwKey(r: AdifRecord): string {
  return [
    (r.APP_LOTW_OWNCALL ?? r.STATION_CALLSIGN ?? '').toUpperCase(),
    (r.CALL ?? '').toUpperCase(),
    (r.BAND ?? '').toUpperCase(),
    (r.APP_LOTW_MODEGROUP ?? r.MODE ?? '').toUpperCase(),
    r.QSO_DATE ?? '',
    (r.TIME_ON ?? '').padEnd(6, '0'),
  ].join('|');
}
