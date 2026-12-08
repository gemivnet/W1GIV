// The nightly job: pull from LoTW, fold it into the local log, upload what LoTW is missing, pull again.

import type { Config } from './config.js';
import type { Log } from './db.js';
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
    if (!certs.some((c) => c.call === st.callsign && c.status === 'active')) {
      log.event('upload', true, `${st.id}: ${rows.length} QSOs waiting for an active ${st.callsign} certificate`);
      out.push({ station: st.id, count: rows.length, ok: true, sent: false, meaning: 'waiting for certificate' });
      continue;
    }
    const res = await signAndUpload(cfg, st, rows.map((r) => JSON.parse(r.fields) as AdifRecord));
    const now = new Date().toISOString();
    if (res.ok) for (const r of rows) log.setLotw(r.id, { status: 'uploaded', uploadedAt: now });
    log.event('upload', res.ok, `${st.id}: ${rows.length} QSOs, TQSL ${res.meaning}`, { code: res.code, output: res.output.slice(-4000) });
    out.push({ station: st.id, count: rows.length, ok: res.ok, sent: res.ok && res.code === 0, meaning: res.meaning });
  }
  return out;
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
