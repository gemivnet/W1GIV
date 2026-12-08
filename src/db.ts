// The local log: one SQLite file holding every QSO from every source, each tagged with its station location.
//
// qsos          the master log. A contact appears once however many sources reported it (a logger export,
//               an old eQSL dump, LoTW itself); later sources only fill fields the row is missing.
// lotw_records  LoTW's own view of each contact, as last downloaded, linked to its qsos row.
// state         small key/value store (download watermarks).
// events        what the backend did and when (imports, pulls, uploads, errors), newest last.

import { DatabaseSync } from 'node:sqlite';
import { mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AdifRecord } from './adif.js';
import type { Station } from './config.js';
import { core, sameContact, MATCH_WINDOW_MS, type QsoCore } from './qso.js';
import { assignStation, stationDefaults, UNASSIGNED } from './stations.js';

export type LotwStatus = 'new' | 'uploaded' | 'in_lotw' | 'not_for_upload';

export interface QsoFilter {
  station?: string; since?: string; until?: string; lotwStatus?: string; call?: string; notStations?: string[];
  /** Free text: matches the call, or the grid, name, QTH, comment or notes fields. */
  q?: string; band?: string; mode?: string; confirmed?: boolean; sort?: 'time' | 'qsl';
  limit?: number; offset?: number;
}

function qsoWhere(f: QsoFilter): { where: string[]; args: (string | number)[] } {
  const where: string[] = [];
  const args: (string | number)[] = [];
  if (f.station) { where.push('station = ?'); args.push(f.station); }
  if (f.notStations?.length) { where.push(`station NOT IN (${f.notStations.map(() => '?').join(',')})`); args.push(...f.notStations); }
  if (f.since) { where.push('ts >= ?'); args.push(f.since); }
  if (f.until) { where.push('ts <= ?'); args.push(f.until); }
  if (f.lotwStatus) { where.push('lotw_status = ?'); args.push(f.lotwStatus); }
  if (f.call) { where.push('call = ?'); args.push(f.call.toUpperCase()); }
  if (f.band) { where.push('band = ?'); args.push(f.band.toUpperCase()); }
  if (f.mode) { where.push('(mode = ? OR submode = ?)'); args.push(f.mode.toUpperCase(), f.mode.toUpperCase()); }
  if (f.confirmed !== undefined) { where.push('lotw_qsl = ?'); args.push(f.confirmed ? 1 : 0); }
  if (f.q && f.q.trim()) {
    const like = `%${f.q.trim().replace(/[%_\\]/g, (c) => '\\' + c)}%`;
    const fields = ['GRIDSQUARE', 'NAME', 'QTH', 'COMMENT', 'NOTES', 'COUNTRY', 'STATE']
      .map((k) => `json_extract(fields, '$.${k}') LIKE ? ESCAPE '\\'`);
    where.push(`(call LIKE ? ESCAPE '\\' OR ${fields.join(' OR ')})`);
    for (let i = 0; i <= fields.length; i++) args.push(like);
  }
  return { where, args };
}

export interface QsoRow {
  id: number;
  station: string;
  call: string;
  band: string;
  mode: string;
  submode: string;
  mode_group: string;
  ts: string;
  freq: string | null;
  source: string;
  lotw_status: LotwStatus;
  lotw_uploaded_at: string | null;
  lotw_qsl: number;
  lotw_qsl_date: string | null;
  /** ADIF exactly as the sources reported it (merged). Station assignment reads only this. */
  fields: string;
  /** Fields filled from the station profile because no source had them (MY_GRIDSQUARE, MY_RIG, ...). */
  defaults: string;
  created_at: string;
  updated_at: string;
}

const SCHEMA = `
CREATE TABLE IF NOT EXISTS qsos (
  id INTEGER PRIMARY KEY,
  station TEXT NOT NULL,
  call TEXT NOT NULL,
  band TEXT NOT NULL,
  mode TEXT NOT NULL,
  submode TEXT NOT NULL DEFAULT '',
  mode_group TEXT NOT NULL,
  ts TEXT NOT NULL,
  freq TEXT,
  source TEXT NOT NULL,
  lotw_status TEXT NOT NULL DEFAULT 'new',
  lotw_uploaded_at TEXT,
  lotw_qsl INTEGER NOT NULL DEFAULT 0,
  lotw_qsl_date TEXT,
  fields TEXT NOT NULL,
  defaults TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS qsos_call_band_ts ON qsos(call, band, ts);
CREATE INDEX IF NOT EXISTS qsos_station_ts ON qsos(station, ts);
CREATE TABLE IF NOT EXISTS lotw_records (
  key TEXT PRIMARY KEY,
  qso_id INTEGER REFERENCES qsos(id),
  qsl_rcvd TEXT,
  qslrdate TEXT,
  rxqso TEXT,
  rxqsl TEXT,
  fields TEXT NOT NULL,
  seen_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS state (k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY,
  at TEXT NOT NULL,
  kind TEXT NOT NULL,
  ok INTEGER NOT NULL,
  summary TEXT NOT NULL,
  detail TEXT
);
`;

export interface AddResult {
  id: number;
  created: boolean;
  station: string;
}

export class Log {
  readonly db: DatabaseSync;

  constructor(path: string, private stations: Station[]) {
    if (path !== ':memory:') mkdirSync(dirname(path), { recursive: true });
    // A CLI command and the server can share the file: wait for a lock instead of failing at once.
    this.db = new DatabaseSync(path, { timeout: 30_000 });
    this.db.exec('PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;');
    this.db.exec(SCHEMA);
  }

  close(): void {
    this.db.close();
  }

  station(id: string): Station | undefined {
    return this.stations.find((s) => s.id === id);
  }

  get stationList(): Station[] {
    return this.stations;
  }

  /** Add a contact, or merge it into the row that already holds it. Returns null if the record is unusable. */
  addQso(rec: AdifRecord, source: string, opts: { lotwStatus?: LotwStatus } = {}): AddResult | null {
    const c = core(rec);
    if (!c) return null;
    const stationId = assignStation(rec, this.stations);
    const existing = this.findMatch(c, stationId, source === 'lotw');
    const now = new Date().toISOString();
    if (existing) {
      const merged = JSON.parse(existing.fields) as AdifRecord;
      for (const [k, v] of Object.entries(rec)) if (!merged[k]) merged[k] = v;
      const status = opts.lotwStatus === 'in_lotw' ? 'in_lotw' : existing.lotw_status;
      // Defaults only fill what no source said, so they shrink as sources fill in fields.
      const defaults = defaultsFor(merged, this.station(existing.station));
      this.db
        .prepare('UPDATE qsos SET fields = ?, defaults = ?, lotw_status = ?, freq = COALESCE(freq, ?), updated_at = ? WHERE id = ?')
        .run(JSON.stringify(sortKeys(merged)), JSON.stringify(defaults), status, rec.FREQ ?? null, now, existing.id);
      return { id: existing.id, created: false, station: existing.station };
    }
    const st = this.station(stationId);
    const r = this.db
      .prepare(
        `INSERT INTO qsos (station, call, band, mode, submode, mode_group, ts, freq, source, lotw_status, fields,
           defaults, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(stationId, c.call, c.band, c.mode, c.submode, c.modeGroup, c.ts, rec.FREQ ?? null, source,
        statusFor(opts.lotwStatus ?? 'new', st), JSON.stringify(sortKeys(rec)), JSON.stringify(defaultsFor(rec, st)), now, now);
    return { id: Number(r.lastInsertRowid), created: true, station: stationId };
  }

  /**
   * The row already holding this contact, on the SAME station only (a contact never merges across locations, and
   * an assigned record never folds into an unassigned row). LoTW's copy matches the way LoTW pairs QSLs (mode
   * group, 30 minutes); two local logs must agree on the mode, or be within 2 minutes, so an FT8 and an RTTY
   * contact twenty minutes apart stay two QSOs.
   */
  findMatch(c: QsoCore, stationId: string, fromLotw = false): QsoRow | undefined {
    const lo = new Date(Date.parse(c.ts) - MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const hi = new Date(Date.parse(c.ts) + MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const rows = this.db
      .prepare('SELECT * FROM qsos WHERE call = ? AND band = ? AND station = ? AND ts BETWEEN ? AND ? ORDER BY ts')
      .all(c.call, c.band, stationId, lo, hi) as unknown as QsoRow[];
    const hits = rows.filter((r) => {
      if (!sameContact(c, { call: r.call, band: r.band, modeGroup: r.mode_group as QsoCore['modeGroup'], ts: r.ts } as QsoCore)) return false;
      if (fromLotw || r.source === 'lotw') return true;
      const sameMode = r.mode === c.mode && (r.submode || '') === (c.submode || '');
      return sameMode || Math.abs(Date.parse(r.ts) - Date.parse(c.ts)) <= 2 * 60 * 1000;
    });
    hits.sort((a, b) => Math.abs(Date.parse(a.ts) - Date.parse(c.ts)) - Math.abs(Date.parse(b.ts) - Date.parse(c.ts)));
    return hits[0];
  }

  /** Every field of a QSO as served and exported: the station's defaults under what the sources said. */
  static fullFields(r: Pick<QsoRow, 'fields' | 'defaults'>): AdifRecord {
    return { ...(JSON.parse(r.defaults || '{}') as AdifRecord), ...(JSON.parse(r.fields) as AdifRecord) };
  }

  qsos(filter: QsoFilter = {}): QsoRow[] {
    const { where, args } = qsoWhere(filter);
    const order = filter.sort === 'qsl' ? 'lotw_qsl_date DESC, ts DESC' : 'ts DESC';
    const sql = `SELECT * FROM qsos ${where.length ? 'WHERE ' + where.join(' AND ') : ''} ORDER BY ${order}
      LIMIT ? OFFSET ?`;
    args.push(filter.limit ?? -1, filter.offset ?? 0);
    return this.db.prepare(sql).all(...args) as unknown as QsoRow[];
  }

  countQsos(filter: QsoFilter = {}): number {
    const { where, args } = qsoWhere(filter);
    return (this.db.prepare(`SELECT COUNT(*) n FROM qsos ${where.length ? 'WHERE ' + where.join(' AND ') : ''}`).get(...args) as { n: number }).n;
  }

  /** Bands and modes in the log, for filter menus. */
  facets(): { bands: string[]; modes: string[] } {
    const col = (c: string) => (this.db.prepare(`SELECT DISTINCT ${c} v FROM qsos WHERE ${c} != '' ORDER BY ${c}`).all() as { v: string }[]).map((r) => r.v);
    return { bands: col('band'), modes: col('mode') };
  }

  qso(id: number): QsoRow | undefined {
    return this.db.prepare('SELECT * FROM qsos WHERE id = ?').get(id) as unknown as QsoRow | undefined;
  }

  setLotw(id: number, patch: { status?: LotwStatus; uploadedAt?: string; qsl?: boolean; qslDate?: string | null }): void {
    const row = this.qso(id);
    if (!row) return;
    this.db
      .prepare('UPDATE qsos SET lotw_status = ?, lotw_uploaded_at = ?, lotw_qsl = ?, lotw_qsl_date = ?, updated_at = ? WHERE id = ?')
      .run(
        patch.status ?? row.lotw_status,
        patch.uploadedAt ?? row.lotw_uploaded_at,
        patch.qsl === undefined ? row.lotw_qsl : patch.qsl ? 1 : 0,
        patch.qslDate === undefined ? row.lotw_qsl_date : patch.qslDate,
        new Date().toISOString(),
        id,
      );
  }

  upsertLotwRecord(key: string, qsoId: number, rec: AdifRecord): void {
    this.db
      .prepare(
        `INSERT INTO lotw_records (key, qso_id, qsl_rcvd, qslrdate, rxqso, rxqsl, fields, seen_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET qso_id = excluded.qso_id,
           qsl_rcvd = COALESCE(excluded.qsl_rcvd, qsl_rcvd), qslrdate = COALESCE(excluded.qslrdate, qslrdate),
           rxqso = COALESCE(excluded.rxqso, rxqso), rxqsl = COALESCE(excluded.rxqsl, rxqsl),
           fields = excluded.fields, seen_at = excluded.seen_at`,
      )
      .run(key, qsoId, rec.QSL_RCVD ?? null, rec.QSLRDATE ?? null, rec.APP_LOTW_RXQSO ?? null,
        rec.APP_LOTW_RXQSL ?? null, JSON.stringify(sortKeys(rec)), new Date().toISOString());
  }

  getState(k: string): string | undefined {
    const r = this.db.prepare('SELECT v FROM state WHERE k = ?').get(k) as { v: string } | undefined;
    return r?.v;
  }

  setState(k: string, v: string): void {
    this.db.prepare('INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v').run(k, v);
  }

  event(kind: string, ok: boolean, summary: string, detail?: unknown): void {
    this.db
      .prepare('INSERT INTO events (at, kind, ok, summary, detail) VALUES (?, ?, ?, ?, ?)')
      .run(new Date().toISOString(), kind, ok ? 1 : 0, summary, detail === undefined ? null : JSON.stringify(detail));
  }

  events(limit = 50): { id: number; at: string; kind: string; ok: number; summary: string; detail: string | null }[] {
    return this.db.prepare('SELECT * FROM events ORDER BY id DESC LIMIT ?').all(limit) as never;
  }

  /** Per-station counts for the status view. */
  summary(): {
    station: string; total: number; first: string | null; last: string | null; in_lotw: number; confirmed: number;
    to_upload: number; uploaded: number; not_for_upload: number;
  }[] {
    return this.db
      .prepare(
        `SELECT station, COUNT(*) total, MIN(ts) first, MAX(ts) last,
           SUM(lotw_status = 'in_lotw') in_lotw, SUM(lotw_qsl) confirmed,
           SUM(lotw_status = 'new') to_upload, SUM(lotw_status = 'uploaded') uploaded,
           SUM(lotw_status = 'not_for_upload') not_for_upload
         FROM qsos GROUP BY station ORDER BY MAX(ts) DESC`,
      )
      .all() as never;
  }

  /**
   * Re-run station assignment and upload eligibility, e.g. after stations.yaml changed (a station switched to
   * upload or archive, dates corrected). Runs on every server start. Returns how many rows changed.
   */
  reassign(): number {
    let changed = 0;
    const rows = this.db.prepare('SELECT id, station, fields, defaults, lotw_status FROM qsos').all() as unknown as
      Pick<QsoRow, 'id' | 'station' | 'fields' | 'defaults' | 'lotw_status'>[];
    this.db.exec('BEGIN');
    try {
      for (const r of rows) {
        const rec = JSON.parse(r.fields) as AdifRecord;
        const station = assignStation(rec, this.stations);
        const st = this.station(station);
        const status = r.lotw_status === 'new' || r.lotw_status === 'not_for_upload' ? statusFor('new', st) : r.lotw_status;
        const defaults = JSON.stringify(defaultsFor(rec, st));
        if (station === r.station && status === r.lotw_status && defaults === r.defaults) continue;
        this.db.prepare('UPDATE qsos SET station = ?, lotw_status = ?, defaults = ?, updated_at = ? WHERE id = ?')
          .run(station, status, defaults, new Date().toISOString(), r.id);
        changed++;
      }
      this.db.exec('COMMIT');
    } catch (e) {
      this.db.exec('ROLLBACK');
      throw e;
    }
    return changed;
  }

  /** Put QSOs TQSL called uploaded, that LoTW never showed, back in the upload queue. */
  requeueStuck(olderThanHours = 48): number {
    const cutoff = new Date(Date.now() - olderThanHours * 3600 * 1000).toISOString();
    const r = this.db
      .prepare(`UPDATE qsos SET lotw_status = 'new', lotw_uploaded_at = NULL WHERE lotw_status = 'uploaded' AND lotw_uploaded_at < ?`)
      .run(cutoff);
    return Number(r.changes);
  }

  /** Cross-process lock (CLI and server share the database). Returns false if someone else holds it. */
  tryLock(name: string, staleMinutes = 120): boolean {
    this.db.exec('BEGIN IMMEDIATE');
    try {
      const cur = this.getState(`lock.${name}`);
      if (cur) {
        const { at } = JSON.parse(cur) as { at: string };
        if (Date.now() - Date.parse(at) < staleMinutes * 60_000) { this.db.exec('COMMIT'); return false; }
      }
      this.setState(`lock.${name}`, JSON.stringify({ at: new Date().toISOString(), pid: process.pid }));
      this.db.exec('COMMIT');
      return true;
    } catch (e) {
      this.db.exec('ROLLBACK');
      throw e;
    }
  }

  unlock(name: string): void {
    this.db.prepare('DELETE FROM state WHERE k = ?').run(`lock.${name}`);
  }
}

function statusFor(wanted: LotwStatus, st: Station | undefined): LotwStatus {
  if (wanted !== 'new') return wanted;
  return st && st.upload && !st.archive ? 'new' : 'not_for_upload';
}

function defaultsFor(rec: AdifRecord, st: Station | undefined): AdifRecord {
  const out: AdifRecord = {};
  if (st) for (const [k, v] of Object.entries(stationDefaults(st))) if (!rec[k]) out[k] = v;
  return out;
}

function sortKeys(r: AdifRecord): AdifRecord {
  return Object.fromEntries(Object.entries(r).sort(([a], [b]) => a.localeCompare(b)));
}
