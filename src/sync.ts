// The nightly job: pull from LoTW, fold it into the local log, upload what LoTW is missing, pull again.

import type { Config, Station } from './config.js';
import { Log, type QsoRow } from './db.js';
import { usCqZone } from './features/dxcc.js';
import { usItuZone } from './features/profiles.js';
import { fetchReport, lotwKey, type ReportResult } from './lotw/report.js';
import { signAndUpload, listCertificates } from './lotw/tqsl.js';
import type { AdifRecord } from './adif.js';

export interface PullSummary {
  qsos: number;
  qsls: number;
  newToLog: number;
  newQsls: number;
}

/** Fold one LoTW record into the log. Returns whether it created a log row and whether it is a new QSL. */
export function applyLotwRecord(log: Log, rec: AdifRecord): { created: boolean; newQsl: boolean } | null {
  // LoTW pads some values with its own notes; the length-delimited parser already cut those off.
  const res = log.addQso(rec, 'lotw', { lotwStatus: 'in_lotw' });
  if (!res) return null;
  const before = log.qso(res.id)!;
  const qsl = rec.QSL_RCVD === 'Y';
  log.setLotw(res.id, {
    status: 'in_lotw',
    qsl: qsl || before.lotw_qsl === 1,
    qslDate: qsl ? (rec.QSLRDATE ?? before.lotw_qsl_date) : before.lotw_qsl_date,
  });
  log.upsertLotwRecord(lotwKey(rec), res.id, rec);
  return { created: res.created, newQsl: qsl && before.lotw_qsl !== 1 };
}

export async function pull(cfg: Config, log: Log, fetchImpl: typeof fetch = fetch): Promise<PullSummary> {
  const { username, password, baseUrl } = cfg.lotw;
  if (!username || !password) throw new Error('LOTW_USERNAME / LOTW_PASSWORD are not set');
  const creds = { username, password, baseUrl };
  const sum: PullSummary = { qsos: 0, qsls: 0, newToLog: 0, newQsls: 0 };
  for (const kind of ['qsos', 'qsls'] as const) {
    const stateKey = `lotw.${kind}.since`;
    const since = log.getState(stateKey);
    const r: ReportResult = await fetchReport(creds, { kind, since }, fetchImpl);
    log.db.exec('BEGIN');
    try {
      for (const rec of r.records) {
        const a = applyLotwRecord(log, rec);
        if (!a) continue;
        if (a.created) sum.newToLog++;
        if (a.newQsl) sum.newQsls++;
      }
      if (r.watermark) log.setState(stateKey, r.watermark);
      log.db.exec('COMMIT');
    } catch (e) {
      log.db.exec('ROLLBACK');
      throw e;
    }
    sum[kind] = r.records.length;
  }
  log.event('pull', true, `LoTW: ${sum.qsos} QSOs and ${sum.qsls} QSLs downloaded, ${sum.newToLog} new to the log, ${sum.newQsls} new confirmations`, sum);
  return sum;
}

export interface UploadSummary {
  station: string;
  count: number;
  ok: boolean;
  /** True only when TQSL actually sent QSOs to LoTW. */
  sent: boolean;
  meaning: string;
}

export async function upload(cfg: Config, log: Log, opts: { dryRun?: boolean } = {}): Promise<UploadSummary[]> {
  const out: UploadSummary[] = [];
  const certs = opts.dryRun ? [] : await listCertificates(cfg);
  for (const st of cfg.stations.filter((s) => s.upload)) {
    const rows = log.qsos({ station: st.id, lotwStatus: 'new' }).filter((r) => inRange(r.ts, st.from, st.to));
    if (rows.length === 0) continue;
    if (opts.dryRun) {
      out.push({ station: st.id, count: rows.length, ok: true, sent: false, meaning: 'dry run' });
      continue;
    }
    const cert = certs.find((c) => c.call === st.callsign && c.status === 'active');
    if (!cert) {
      log.event('upload', true, `${st.id}: ${rows.length} QSOs waiting for an active ${st.callsign} certificate`);
      out.push({ station: st.id, count: rows.length, ok: true, sent: false, meaning: 'waiting for certificate' });
      continue;
    }
    // TQSL (-a compliant) silently skips QSOs outside the certificate's QSO dates; keep those queued instead.
    const covered = rows.filter((r) => inRange(r.ts, validDate(cert.qsoFrom), validDate(cert.qsoTo)));
    if (covered.length < rows.length) {
      log.event('upload', false, `${st.id}: ${rows.length - covered.length} QSOs fall outside the certificate's QSO dates (${cert.qsoFrom} to ${cert.qsoTo || 'open'}) and stay queued`);
    }
    if (covered.length === 0) {
      out.push({ station: st.id, count: rows.length, ok: false, sent: false, meaning: 'outside certificate dates' });
      continue;
    }
    rows.splice(0, rows.length, ...covered);
    // A mobile profile signs each grid (and state, county) under its own TQSL location, as rovers do.
    const groups = st.kind === 'mobile' ? mobileGroups(log, st, rows) : [{ loc: st, rows }];
    for (const g of groups) {
      const res = await signAndUpload(cfg, g.loc, g.rows.map((r) => Log.fullFields(r)));
      const now = new Date().toISOString();
      if (res.ok) for (const r of g.rows) log.setLotw(r.id, { status: 'uploaded', uploadedAt: now });
      const label = g.loc === st ? st.id : `${st.id} ${g.loc.grid}`;
      log.event('upload', res.ok, `${label}: ${g.rows.length} QSOs, TQSL ${res.meaning}`, { code: res.code, output: res.output.slice(-4000) });
      out.push({ station: st.id, count: g.rows.length, ok: res.ok, sent: res.code === 0 || res.code === 9, meaning: g.loc === st ? res.meaning : `${g.loc.grid}: ${res.meaning}` });
    }
  }
  return out;
}

function validDate(d?: string): string | undefined {
  return d && /^\d{4}-\d{2}-\d{2}$/.test(d) && !d.startsWith('0000') ? d : undefined;
}

function inRange(ts: string, from?: string, to?: string): boolean {
  const day = ts.slice(0, 10);
  return (!from || day >= from) && (!to || day <= to);
}

/** QSOs TQSL reported as uploaded more than two days ago that LoTW still does not show. */
export function stuckUploads(log: Log): number {
  const cutoff = new Date(Date.now() - 48 * 3600 * 1000).toISOString();
  const r = log.db
    .prepare(`SELECT COUNT(*) n FROM qsos WHERE lotw_status = 'uploaded' AND lotw_uploaded_at < ?`)
    .get(cutoff) as { n: number };
  return r.n;
}

export interface SyncSummary {
  pull: PullSummary;
  uploads: UploadSummary[];
  confirm?: PullSummary;
  stuck: number;
  ok: boolean;
}

export async function sync(cfg: Config, log: Log, opts: { upload?: boolean } = {}): Promise<SyncSummary> {
  try {
    const first = await pull(cfg, log);
    let uploads: UploadSummary[] = [];
    let confirm: PullSummary | undefined;
    const canUpload = opts.upload !== false && Boolean(cfg.tqsl.keyPassword);
    if (canUpload) {
      uploads = await upload(cfg, log);
      // LoTW takes a little while to process an upload; tomorrow's pull will see anything this one misses.
      if (uploads.some((u) => u.sent)) {
        await new Promise((r) => setTimeout(r, 60_000));
        confirm = await pull(cfg, log);
      }
    }
    const stuck = stuckUploads(log);
    if (stuck > 0) log.event('check', false, `${stuck} uploaded QSOs still not in LoTW after 48 hours`);
    const ok = uploads.every((u) => u.ok) && stuck === 0;
    return { pull: first, uploads, confirm, stuck, ok };
  } catch (e) {
    log.event('sync', false, (e as Error).message);
    throw e;
  }
}

/** A mobile profile's queued QSOs by where they were made: one TQSL location per grid, state and county. */
export function mobileGroups(log: Log, st: Station, rows: QsoRow[]): { loc: Station; rows: QsoRow[] }[] {
  const by = new Map<string, { loc: Station; rows: QsoRow[] }>();
  let missing = 0;
  for (const r of rows) {
    const f = Log.fullFields(r);
    const grid = (f.MY_GRIDSQUARE ?? '').trim();
    if (!/^[A-R]{2}\d{2}([A-X]{2})?$/i.test(grid)) { missing++; continue; }
    const state = (f.MY_STATE ?? '').trim().toUpperCase() || undefined;
    const county = (f.MY_CNTY ?? '').replace(/^[A-Z]{2},/i, '').trim() || undefined;
    const g = grid.slice(0, 4).toUpperCase() + grid.slice(4, 6).toLowerCase();
    const key = `${g}|${state ?? ''}|${county ?? ''}`;
    if (!by.has(key)) {
      const name = [st.tqslLocation ?? `${st.callsign} mobile`, g, state, county].filter(Boolean).join(' ');
      by.set(key, { loc: { ...st, grid: g, state, county, cqZone: (state && usCqZone(state)) || st.cqZone, ituZone: (st.dxcc === 291 && usItuZone(g)) || st.ituZone, tqslLocation: name }, rows: [] });
    }
    by.get(key)!.rows.push(r);
  }
  if (missing) log.event('upload', false, `${st.id}: ${missing} mobile QSOs have no MY_GRIDSQUARE and stay queued`);
  return [...by.values()];
}
