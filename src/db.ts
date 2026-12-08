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
  fields: string;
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
    this.db = new DatabaseSync(path);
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
    const existing = this.findMatch(c);
    const now = new Date().toISOString();
    if (existing) {
      const merged = { ...rec, ...(JSON.parse(existing.fields) as AdifRecord) };
      for (const [k, v] of Object.entries(rec)) if (!merged[k]) merged[k] = v;
      const status = opts.lotwStatus === 'in_lotw' ? 'in_lotw' : existing.lotw_status;
      this.db
        .prepare('UPDATE qsos SET fields = ?, lotw_status = ?, freq = COALESCE(freq, ?), updated_at = ? WHERE id = ?')
        .run(JSON.stringify(sortKeys(merged)), status, rec.FREQ ?? null, now, existing.id);
      return { id: existing.id, created: false, station: existing.station };
    }
    const stationId = assignStation(rec, this.stations);
    const st = this.station(stationId);
    const fields: AdifRecord = { ...rec };
    if (st) for (const [k, v] of Object.entries(stationDefaults(st))) if (!fields[k]) fields[k] = v;
    let status: LotwStatus = opts.lotwStatus ?? 'new';
    if (status === 'new' && (!st || !st.upload || stationId === UNASSIGNED)) status = 'not_for_upload';
    const r = this.db
      .prepare(
        `INSERT INTO qsos (station, call, band, mode, submode, mode_group, ts, freq, source, lotw_status, fields,
           created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(stationId, c.call, c.band, c.mode, c.submode, c.modeGroup, c.ts, rec.FREQ ?? null, source, status,
        JSON.stringify(sortKeys(fields)), now, now);
    return { id: Number(r.lastInsertRowid), created: true, station: stationId };
  }

  findMatch(c: QsoCore): QsoRow | undefined {
    const lo = new Date(Date.parse(c.ts) - MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const hi = new Date(Date.parse(c.ts) + MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const rows = this.db
      .prepare('SELECT * FROM qsos WHERE call = ? AND band = ? AND ts BETWEEN ? AND ? ORDER BY ts')
      .all(c.call, c.band, lo, hi) as unknown as QsoRow[];
    const hits = rows.filter((r) =>
      sameContact(c, { call: r.call, band: r.band, modeGroup: r.mode_group as QsoCore['modeGroup'], ts: r.ts } as QsoCore),
    );
    hits.sort((a, b) => Math.abs(Date.parse(a.ts) - Date.parse(c.ts)) - Math.abs(Date.parse(b.ts) - Date.parse(c.ts)));
    return hits[0];
  }

  qsos(filter: { station?: string; since?: string; until?: string; lotwStatus?: string; call?: string; limit?: number; offset?: number } = {}): QsoRow[] {
    const where: string[] = [];
    const args: (string | number)[] = [];
    if (filter.station) { where.push('station = ?'); args.push(filter.station); }
    if (filter.since) { where.push('ts >= ?'); args.push(filter.since); }
    if (filter.until) { where.push('ts <= ?'); args.push(filter.until); }
    if (filter.lotwStatus) { where.push('lotw_status = ?'); args.push(filter.lotwStatus); }
    if (filter.call) { where.push('call = ?'); args.push(filter.call.toUpperCase()); }
    const sql = `SELECT * FROM qsos ${where.length ? 'WHERE ' + where.join(' AND ') : ''} ORDER BY ts DESC
      LIMIT ? OFFSET ?`;
    args.push(filter.limit ?? -1, filter.offset ?? 0);
    return this.db.prepare(sql).all(...args) as unknown as QsoRow[];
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

  /** Re-run station assignment, e.g. after stations.yaml changed. Returns how many rows moved. */
  reassign(): number {
    let moved = 0;
    const rows = this.db.prepare('SELECT id, station, fields, lotw_status FROM qsos').all() as unknown as
      Pick<QsoRow, 'id' | 'station' | 'fields' | 'lotw_status'>[];
    for (const r of rows) {
      const station = assignStation(JSON.parse(r.fields) as AdifRecord, this.stations);
      if (station === r.station) continue;
      const st = this.station(station);
      let status = r.lotw_status;
      if (status === 'new' && (!st || !st.upload)) status = 'not_for_upload';
      if (status === 'not_for_upload' && st?.upload) status = 'new';
      this.db.prepare('UPDATE qsos SET station = ?, lotw_status = ?, updated_at = ? WHERE id = ?')
        .run(station, status, new Date().toISOString(), r.id);
      moved++;
    }
    return moved;
  }
}

function sortKeys(r: AdifRecord): AdifRecord {
  return Object.fromEntries(Object.entries(r).sort(([a], [b]) => a.localeCompare(b)));
}
