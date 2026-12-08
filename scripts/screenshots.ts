// Regenerates docs/screenshots/*.svg from invented sample data, so the README always shows what the code
// prints today. CI runs this on every push to main and commits the result when it changed.
//
// Today the backend's face is its CLI, so these are terminal captures. When a UI lands, add its pages here.

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { parseStations } from '../src/config.ts';
import { Log } from '../src/db.ts';
import { importAdifText } from '../src/importer.ts';
import { parseReport } from '../src/lotw/report.ts';
import { applyLotwRecord } from '../src/sync.ts';
import { renderStatus, renderQsos } from '../src/render.ts';

const fx = (f: string) => readFileSync(new URL(`../test/fixtures/${f}`, import.meta.url), 'utf8');
const stations = parseStations(fx('stations.yaml'));
const log = new Log(':memory:', stations);
importAdifText(log, fx('logger.adi'), 'import:logger.adi');
for (const r of parseReport(fx('lotw-report.adi')).records) applyLotwRecord(log, r);

const status = {
  stations: log.summary().map((s) => ({ ...s, name: log.station(s.station)?.name ?? s.station })),
  certificates: [{ call: 'N0CALL', dxcc: 291, status: 'active', expires: '2029-06-30', qsoFrom: '2015-01-01' }],
  watermarks: { qsos: '2025-01-03 18:52:10', qsls: '2025-01-04 09:12:44' },
  lastSync: { finished: '2025-01-05T09:30:12.000Z', ok: true },
  events: [],
};

function terminal(title: string, command: string, body: string): string {
  const lines = [`$ ${command}`, ...body.split('\n')];
  const cw = 8.4, lh = 20, pad = 20, top = 44;
  const width = Math.ceil(Math.max(...lines.map((l) => l.length), 60) * cw + pad * 2);
  const height = top + lines.length * lh + pad;
  const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  const text = lines
    .map((l, i) => `<text x="${pad}" y="${top + (i + 1) * lh - 5}" fill="${i === 0 ? '#7EE787' : '#E6EDF3'}" xml:space="preserve">${esc(l)}</text>`)
    .join('\n  ');
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-label="${esc(title)}">
  <rect width="${width}" height="${height}" rx="10" fill="#0D1117"/>
  <circle cx="20" cy="18" r="6" fill="#FF5F57"/><circle cx="40" cy="18" r="6" fill="#FEBC2E"/><circle cx="60" cy="18" r="6" fill="#28C840"/>
  <text x="${width / 2}" y="22" fill="#8B949E" font-family="ui-sans-serif, system-ui, sans-serif" font-size="12" text-anchor="middle">${esc(title)}</text>
  <g font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" font-size="14">
  ${text}
  </g>
</svg>
`;
}

mkdirSync(new URL('../docs/screenshots/', import.meta.url), { recursive: true });
const out = (name: string, svg: string) => writeFileSync(new URL(`../docs/screenshots/${name}`, import.meta.url), svg);
out('status.svg', terminal('w1giv status', 'w1giv status', renderStatus(status as never)));
out('qsos.svg', terminal('w1giv qsos', 'w1giv qsos --limit 6', renderQsos(log.qsos({ limit: 6 }))));
console.log('screenshots written');
