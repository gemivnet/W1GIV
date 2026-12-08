// Plain-text views for the CLI (and the README screenshots).

import type { QsoRow } from './db.js';
import type { statusReport } from './server.js';

type Status = Awaited<ReturnType<typeof statusReport>>;

function table(head: string[], rows: (string | number)[][]): string {
  const cells = [head, ...rows.map((r) => r.map(String))];
  const w = head.map((_, i) => Math.max(...cells.map((r) => (r[i] ?? '').length)));
  const line = (r: string[]) => r.map((c, i) => (i === 0 ? c.padEnd(w[i]!) : c.padStart(w[i]!))).join('  ');
  return [line(head), w.map((n) => '─'.repeat(n)).join('  '), ...cells.slice(1).map(line)].join('\n');
}

export function renderStatus(s: Status): string {
  const out: string[] = [];
  out.push(table(
    ['Station', 'QSOs', 'First', 'Last', 'In LoTW', 'Confirmed', 'To upload', 'Held'],
    s.stations.map((x) => [
      `${x.station} (${x.name})`, x.total, (x.first ?? '').slice(0, 10), (x.last ?? '').slice(0, 10),
      x.in_lotw, x.confirmed, x.to_upload + x.uploaded, x.not_for_upload,
    ]),
  ));
  out.push('');
  if (Array.isArray(s.certificates)) {
    out.push(s.certificates.length === 0 ? 'Certificate: none installed'
      : s.certificates.map((c) => `Certificate: ${c.call} ${c.status}${c.expires ? `, expires ${c.expires}` : ''}${c.qsoFrom ? `, QSOs from ${c.qsoFrom}` : ''}`).join('\n'));
  } else out.push(`Certificate: ${s.certificates.error}`);
  out.push(`LoTW watermarks: QSOs since ${s.watermarks.qsos ?? 'never'}, QSLs since ${s.watermarks.qsls ?? 'never'}`);
  if (s.lastSync) out.push(`Last sync: ${s.lastSync.finished} ${s.lastSync.ok ? 'ok' : `FAILED ${s.lastSync.error ?? ''}`}`);
  return out.join('\n');
}

const LOTW_LABEL: Record<string, string> = {
  new: 'to upload', uploaded: 'uploaded', in_lotw: 'in LoTW', not_for_upload: 'held (archive or unassigned)',
};

export function renderQsos(rows: QsoRow[]): string {
  return table(
    ['Time (UTC)', 'Call', 'Band', 'Mode', 'Station', 'LoTW'],
    rows.map((r) => [
      r.ts.replace('T', ' ').slice(0, 16), r.call, r.band, r.submode || r.mode, r.station,
      r.lotw_qsl ? 'confirmed' : LOTW_LABEL[r.lotw_status] ?? r.lotw_status,
    ]),
  );
}
