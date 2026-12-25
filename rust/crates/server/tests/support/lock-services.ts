// The log services against a fake that remembers every change it was asked for, for the lost-lock tests of both servers
// (test/locks-services.test.ts and rust/crates/server/tests/locks_services.rs). Invented data only.
//   lock-services.ts seed <scenario> <dir>   a log that has been synced once and then changed: w1giv.sqlite, stations.yaml, fake.json
//   lock-services.ts serve                   the fake over HTTP; POST /__reset sets it up, GET /__atoms reads it
//   lock-services.ts marks <db>              what the log says each service holds
import { writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { pathToFileURL } from 'node:url';
import { parseAdif } from '../../../../../src/adif.ts';
import { clublogSync } from '../../../../../src/clublog/sync.ts';
import { parseQrzLogbooks, parseStations, type Config } from '../../../../../src/config.ts';
import { Log } from '../../../../../src/db.ts';
import { applySchemas } from '../../../../../src/features/index.ts';
import { hamqthSync } from '../../../../../src/hamqth/sync.ts';
import { qrzSync } from '../../../../../src/qrzlog/sync.ts';
import { markSchema } from '../../../../../src/schema.ts';
import { wrlSync } from '../../../../../src/wrl/sync.ts';

export type Service = 'qrz' | 'clublog' | 'hamqth' | 'wrl';
export const SCENARIOS = ['qrz', 'clublog', 'hamqth', 'hamqth-whole', 'wrl', 'wrl-file'] as const;
export type Scenario = (typeof SCENARIOS)[number];
export const serviceOf = (s: Scenario): Service => s.split('-')[0] as Service;

export const STATIONS = 'callsign: N0CALL\nstations:\n  - id: home\n    grid: DM79wa\n    from: 2024-01-01\n    dxcc: 291\n  - id: alt\n    grid: DN70ka\n    dxcc: 291\n';
export const KEYS = {
  QRZ_LOGBOOKS: 'home=invented-qrz-key-0001,alt=invented-qrz-key-0002', // gitleaks:allow (invented)
  CLUBLOG_TOKEN: 'invented-clublog-token-0001', // gitleaks:allow (invented)
  HAMQTH_API_KEY: 'invented-hamqth-key-0001', // gitleaks:allow (invented)
  WRL_API_KEY: 'invented-wrl-key-0001', // gitleaks:allow (invented)
};
export const config = () => ({
  stations: parseStations(STATIONS), qrzLogbooks: parseQrzLogbooks(KEYS.QRZ_LOGBOOKS), clublogToken: KEYS.CLUBLOG_TOKEN,
  hamqth: { key: KEYS.HAMQTH_API_KEY }, wrlKey: KEYS.WRL_API_KEY, dataDir: '/nonexistent', stationsPath: '/nonexistent',
} as unknown as Config);

interface Contact { id: string; logbookId: string; call: string; stationCallsign: string; timestamp: string; band: number; mode: string }
export interface Store { n: number; books: { id: string; name: string; isLocked: boolean }[]; contacts: Contact[]; importBook: string }
/** How the far side differs from the usual one, for the rows an ordinary run handles in more than one step. */
export type Quirk = '' | 'hamqth-put-409' | 'hamqth-put-404' | 'clublog-same-id';
const empty = (): Store => ({ n: 0, books: [], contacts: [], importBook: '' });

export class Fake {
  store: Store = empty();
  /** Every change asked for, one line each (a Club Log batch or deletion list: one line per QSO). */
  atoms: string[] = [];
  /** Requests that change something. */
  changes = 0;
  quirk: Quirk = '';
  /** Called as the request number `changes` that changes something arrives, before it is answered. */
  onChange: (n: number) => void = () => {};
  private tried = new Set<string>();

  private change(...atoms: string[]): void { this.atoms.push(...atoms); this.onChange(++this.changes); }

  handle(service: Service, method: string, url: string, body: string, fileUrl: string): { status: number; body: string } {
    const u = new URL(url, 'http://x'), path = u.pathname.replace(/^.*?\/v[12](?=\/)/, '').replace(/^\/wrl(?=\/upload)/, '');
    const json = (v: unknown, status = 200) => ({ status, body: JSON.stringify(v) });
    const text = (b: string) => ({ status: 200, body: b });
    const s = this.store;
    if (service === 'qrz') {
      const f = new URLSearchParams(body), action = f.get('ACTION');
      if (action === 'STATUS') return text('RESULT=OK&CALLSIGN=N0CALL&COUNT=0&CONFIRMED=0');
      if (action === 'FETCH') return text('RESULT=OK&COUNT=0');
      this.change(body);
      if (action === 'DELETE') return text('RESULT=OK&COUNT=1');
      return text(`RESULT=${f.get('OPTION') === 'REPLACE' ? 'REPLACE' : 'OK'}&LOGID=${5000 + ++s.n}`);
    }
    if (service === 'clublog') {
      if (path === '/qso/batch') {
        const qsos = (JSON.parse(body) as { qsos: { call: string; adif: string }[] }).qsos;
        this.change(...qsos.map((q) => `batch ${q.adif}`));
        const id = (adif: string) => (this.quirk === 'clublog-same-id' ? Number(/<CALL:\d+>K(\d)/i.exec(adif)?.[1] ?? 0) * 1000 + Number(/<CALL:\d+>K\d(\w+)/i.exec(adif)?.[1]?.split('').map((c) => c.charCodeAt(0)).join('').slice(-6) ?? 0) : 100000 + ++s.n);
        return json({ results: qsos.map((q) => ({ status: 'created', qsoid: id(q.adif) })) });
      }
      if (path === '/qso/deletions') {
        const ids = (JSON.parse(body) as { qsoids: number[] }).qsoids;
        this.change(...ids.map((i) => `delete ${i}`));
        return json({ deleted: ids.length });
      }
      return json({ matches: [], next_cursor: null });
    }
    if (service === 'hamqth') {
      if (path === '/verify') return json({ log: false });
      if (path === '/log/uploads') { this.change('upload N0CALL'); return json({ id: 77 }); }
      if (path.startsWith('/log/uploads/')) return json({ status: 'done', rejected: { total: 0, records: [] } });
      this.change(`${method} ${u.search} ${body}`);
      if (method === 'PUT') {
        const first = !this.tried.has(body);
        this.tried.add(body);
        if (this.quirk === 'hamqth-put-409' && first) return json({ detail: 'another QSO is in the way' }, 409);
        if (this.quirk === 'hamqth-put-404' && first) return json({ detail: 'no such QSO' }, 404);
      }
      // the POST after a 404 finds it there after all
      if (method === 'POST' && this.quirk === 'hamqth-put-404' && [...this.tried].some((t) => (JSON.parse(t) as { qso: unknown }).qso && JSON.stringify((JSON.parse(t) as { qso: unknown }).qso) === JSON.stringify((JSON.parse(body) as { qso: unknown }).qso))) return json({ detail: 'duplicate' }, 409);
      return method === 'DELETE' ? { status: 204, body: '' } : json({ ok: true });
    }
    // World Radio League
    const data = (d: unknown, status = 200) => json({ data: d, meta: { nextCursor: null } }, status);
    if (path === '/me') return data({ defaultLogbook: null });
    if (path === '/logbooks' && method === 'GET') return data(s.books);
    if (path.startsWith('/imports/')) return data({ status: 'complete' });
    if (path === '/contacts' && method === 'GET') return data(s.contacts.filter((c) => c.logbookId === u.searchParams.get('logbookId')));
    const metres = (band: string) => (/CM$/i.test(band) ? parseFloat(band) / 100 : parseFloat(band));
    this.change(`${method} ${path} ${body}`);
    if (path === '/logbooks') {
      const name = (JSON.parse(body) as { name: string }).name;
      const b = { id: `book-${name}-${++s.n}`, name, isLocked: false };
      s.books.push(b);
      return data(b, 201);
    }
    if (path === '/imports') { s.importBook = (JSON.parse(body) as { logbookId: string }).logbookId; return data({ id: 'imp-1', upload: { url: fileUrl } }, 201); }
    if (path.startsWith('/upload')) {
      for (const r of parseAdif(Buffer.from(body)).records) {
        const t = `${r.QSO_DATE!.replace(/^(\d{4})(\d\d)/, '$1-$2-')}T${r.TIME_ON!.replace(/^(\d\d)(\d\d)/, '$1:$2:')}Z`;
        s.contacts.push({ id: `c-${++s.n}`, logbookId: s.importBook, call: r.CALL!, stationCallsign: r.STATION_CALLSIGN ?? 'N0CALL', timestamp: t, band: metres(r.BAND!), mode: r.MODE! });
      }
      return text('');
    }
    if (method === 'DELETE') return data({ deleted: true });
    const id = method === 'PATCH' ? path.split('/').pop()! : `c-${++s.n}`;
    return data({ id }, method === 'POST' ? 201 : 200);
  }

  /** The same fake as a fetch, for the TypeScript runs. */
  fetch(service: Service): typeof fetch {
    return (async (url: string | URL, init?: RequestInit) => {
      const b = init?.body;
      const r = this.handle(service, init?.method ?? 'GET', String(url), typeof b === 'string' ? b : '', 'https://wrl.invalid/v1/upload/1');
      return new Response(r.status === 204 ? null : r.body, { status: r.status });
    }) as typeof fetch;
  }
}

/** One run of the service, as a sync by hand starts it. */
export async function runSync(service: Service, log: Log, fake: Fake): Promise<{ ok: boolean; error?: string }> {
  const cfg = config(), fetchImpl = fake.fetch(service);
  if (service === 'qrz') {
    const r = await qrzSync(cfg, log, { fetchImpl, delayMs: 0 });
    return { ok: r.ok, error: r.books.map((b) => b.error).filter(Boolean).join('; ') };
  }
  const opts = { fetchImpl, gapMs: 0, manual: true };
  return service === 'clublog' ? clublogSync(cfg, log, opts) : service === 'hamqth' ? hamqthSync(cfg, log, opts) : wrlSync(cfg, log, opts);
}

const TABLES = [
  'SELECT call, station, qrz_status, qrz_logid FROM qsos ORDER BY call',
  'SELECT station, logid FROM qrz_deletes ORDER BY station, logid',
  'SELECT qso_id, call, qsoid, hash, status FROM clublog_qsos ORDER BY qso_id',
  'SELECT qsoid FROM clublog_deletes ORDER BY qsoid',
  'SELECT qso_id, call, key, hash, status FROM hamqth_qsos ORDER BY qso_id',
  'SELECT qso_id, wrl_id, book, sent, status FROM wrl_qsos ORDER BY qso_id',
];
/** What the log says each service holds (no times). */
export function marks(db: DatabaseSync): string {
  return JSON.stringify(TABLES.map((q) => db.prepare(q).all()));
}

const letters = (i: number) => String.fromCharCode(65 + (Math.floor(i / 26) % 26), 65 + (i % 26));
function add(log: Log, from: number, n: number, station: 'home' | 'alt' = 'home'): void {
  for (let i = from; i < from + n; i++) {
    log.addQso({
      CALL: `K${1 + Math.floor(i / 676)}${letters(i)}`, QSO_DATE: '20250301', TIME_ON: `${String(10 + Math.floor(i / 60) % 14).padStart(2, '0')}${String(i % 60).padStart(2, '0')}`,
      BAND: '20M', MODE: 'CW', FREQ: '14.050', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: station === 'home' ? 'DM79wa' : 'DN70ka',
    }, 'test');
  }
}
export function open(path: string): Log {
  const log = new Log(path, parseStations(STATIONS));
  applySchemas(log);
  markSchema(log.db);
  return log;
}

/** A log at `path` that was synced once, then changed: edits, deletions and new QSOs wait. Returns the far side. */
export async function seed(scenario: Scenario, path: string): Promise<Store> {
  process.env.QRZ_FROM = '2025-01-01';
  const service = serviceOf(scenario), fake = new Fake(), log = open(path);
  add(log, 0, 6);
  const first = await runSync(service, log, fake);
  if (!first.ok) throw new Error(`the first sync failed: ${first.error}`);
  const [a, b, c, d] = log.qsoIds().sort((x, y) => x - y);
  log.editQso(a!, { rstSent: '579' });
  log.editQso(b!, { rstSent: '559' });
  log.drop(c!);
  log.drop(d!);
  if (scenario === 'qrz') add(log, 100, 3);
  // two batches of Club Log
  if (scenario === 'clublog') add(log, 100, 105);
  if (scenario === 'hamqth') add(log, 100, 3);
  if (scenario === 'hamqth-whole' || scenario === 'wrl-file') add(log, 100, 205);
  // a profile with no logbook there yet
  if (scenario === 'wrl') { add(log, 100, 2); add(log, 200, 2, 'alt'); }
  log.close();
  return fake.store;
}

function serve(): void {
  let fake = new Fake(), service: Service = 'qrz';
  const server = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const body = Buffer.concat(chunks).toString('utf8'), port = (server.address() as AddressInfo).port;
      if (req.url === '/__reset') {
        const r = JSON.parse(body) as { service: Service; store: Store; quirk?: Quirk; steal?: { at: number; db: string; row: string } };
        fake = new Fake();
        service = r.service; fake.store = r.store; fake.quirk = r.quirk ?? '';
        const steal = r.steal;
        if (steal) fake.onChange = (n) => {
          if (n !== steal.at) return;
          const db = new DatabaseSync(steal.db);
          db.exec('PRAGMA busy_timeout = 5000');
          db.prepare('UPDATE state SET v = ? WHERE k = ?').run(steal.row, `lock.${service}`);
          db.close();
        };
        return res.end('ok');
      }
      // the server in front asks which units are its own
      if (req.url === '/api/internal/owns') return res.end(JSON.stringify({ owns: ['services', 'sync'] }));
      if (req.url === '/__atoms') return res.end(JSON.stringify({ changes: fake.changes, atoms: fake.atoms, store: fake.store }));
      const out = fake.handle(service, req.method!, req.url!, body, `http://127.0.0.1:${port}/wrl/upload/1`);
      res.writeHead(out.status, { 'content-type': out.body.startsWith('{') ? 'application/json' : 'text/plain' });
      res.end(out.status === 204 ? undefined : out.body);
    });
  }).listen(0, '127.0.0.1', () => console.log(JSON.stringify({ port: (server.address() as AddressInfo).port })));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const [cmd, a, b] = process.argv.slice(2);
  if (cmd === 'serve') serve();
  else if (cmd === 'marks') { const db = new DatabaseSync(a!); console.log(marks(db)); db.close(); }
  else if (cmd === 'seed') {
    writeFileSync(join(b!, 'stations.yaml'), STATIONS);
    void seed(a as Scenario, join(b!, 'w1giv.sqlite')).then((store) => writeFileSync(join(b!, 'fake.json'), JSON.stringify(store)));
  } else throw new Error('usage: seed <scenario> <dir> | serve | marks <db>');
}
