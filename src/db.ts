// The local log: one SQLite file holding every QSO from every source, each tagged with its station location.
//
// qsos          the master log. A contact appears once however many sources reported it (a logger export,
//               an old eQSL dump, LoTW itself); later sources only fill fields the row is missing (a field two
//               sources disagree on keeps the first value). `sources` lists every source that reported the row.
// lotw_records  LoTW's own view of each contact, as last downloaded, linked to its qsos row.
// state         small key/value store (download watermarks).
// events        what the backend did and when (imports, pulls, uploads, errors), newest last.
//
// Each qsos row also carries its QRZ Logbook state (src/qrzlog): qrz_status new | uploaded | confirmed | error |
// skip, the QRZ log id, when it went up and was confirmed, the last error, and qrz_hash, the hash of the record as
// last sent. An uploaded row whose record no longer hashes the same (an edit, a merge that filled a field) goes back
// to 'new' with its log id kept, and is sent again with OPTION=REPLACE. Busted calls are 'skip'.

import { DatabaseSync } from 'node:sqlite';
import { mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AdifRecord } from './adif.js';
import type { Station } from './config.js';
import { adifMode, bandEdges, bandFromFreq, core, modeGroup, sameContact, MATCH_WINDOW_MS, type QsoCore } from './qso.js';
import { assignStation, localDay, stationDefaults, UNASSIGNED } from './stations.js';
import { qrzAdif, qrzFields, qrzHash } from './qrzlog/record.js';

export type LotwStatus = 'new' | 'uploaded' | 'in_lotw' | 'not_for_upload';
export type QrzStatus = 'new' | 'uploaded' | 'confirmed' | 'error' | 'skip';

export interface QsoFilter {
  station?: string; since?: string; until?: string; lotwStatus?: string; call?: string; notStations?: string[];
  qrzStatus?: string;
  /** Free text: matches the call, or the grid, name, QTH, comment or notes fields. */
  q?: string; band?: string; mode?: string; confirmed?: boolean; sort?: 'time' | 'qsl';
  /** Only these rows (an export of a selection). */
  ids?: number[];
  limit?: number; offset?: number;
}

/** List order: newest first (two QSOs in one second keep a fixed order, so paging and previous / next agree). */
const orderOf = (f: QsoFilter): string => (f.sort === 'qsl' ? 'lotw_qsl_date DESC, ts DESC, id DESC' : 'ts DESC, id DESC');

/** The Logbook's filters from a query string, as GET /api/qsos reads them. */
export function qsoFilter(q: URLSearchParams, cfg: { stations: Station[]; qrzLogbooks?: Record<string, string> }): QsoFilter {
  const get = (k: string) => q.get(k) || undefined;
  const f: QsoFilter = {
    station: get('station'), since: get('since'), until: get('until'), call: get('call'), lotwStatus: get('lotw'), qrzStatus: get('qrz'),
    q: get('q'), band: get('band'), mode: get('mode'),
    confirmed: q.get('confirmed') === null ? undefined : q.get('confirmed') === 'true' || q.get('confirmed') === '1',
    sort: q.get('sort') === 'qsl' ? 'qsl' : 'time',
    notStations: q.get('archive') === 'false' ? cfg.stations.filter((s) => s.archive).map((s) => s.id) : undefined,
    ids: q.get('ids') ? q.get('ids')!.split(',').map(Number).filter((n) => Number.isInteger(n) && n > 0) : undefined,
  };
  // a QRZ state means a QRZ logbook: rows of stations without one (and unassigned rows) are not "to upload"
  if (f.qrzStatus) f.notStations = [...(f.notStations ?? []), ...cfg.stations.filter((s) => !(cfg.qrzLogbooks ?? {})[s.id]).map((s) => s.id), UNASSIGNED];
  return f;
}

function qsoWhere(f: QsoFilter): { where: string[]; args: (string | number)[] } {
  const where: string[] = [];
  const args: (string | number)[] = [];
  if (f.station) { where.push('station = ?'); args.push(f.station); }
  if (f.ids) { where.push(`id IN (${f.ids.map(() => '?').join(',') || 'NULL'})`); args.push(...f.ids); }
  if (f.notStations?.length) { where.push(`station NOT IN (${f.notStations.map(() => '?').join(',')})`); args.push(...f.notStations); }
  if (f.since) { where.push('ts >= ?'); args.push(f.since); }
  if (f.until) { where.push('ts <= ?'); args.push(f.until); }
  if (f.lotwStatus) { where.push('lotw_status = ?'); args.push(f.lotwStatus); }
  if (f.qrzStatus) { where.push('qrz_status = ?'); args.push(f.qrzStatus); }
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
  /** Every source that reported this contact, comma separated (empty on rows older than the column: `source`). */
  sources: string;
  lotw_status: LotwStatus;
  lotw_uploaded_at: string | null;
  lotw_qsl: number;
  lotw_qsl_date: string | null;
  qrz_status: QrzStatus;
  qrz_logid: string | null;
  qrz_uploaded_at: string | null;
  /** The QSL date QRZ reported (YYYY-MM-DD). */
  qrz_confirmed_at: string | null;
  qrz_error: string | null;
  /** Hash of the record as last sent (or tried), to see edits. */
  qrz_hash: string | null;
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
  sources TEXT NOT NULL DEFAULT '',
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
-- One row per ADIF import (src/importer.ts), and the qsos rows it added, filled in or found already there, so an
-- import can be undone. 'state' is how an added row looked right after the import: one that looks different now has
-- been changed since, and undo leaves it alone. A QSO that is deleted drops out (its id may be used again).
CREATE TABLE IF NOT EXISTS log_imports (
  id INTEGER PRIMARY KEY, at TEXT NOT NULL, source TEXT NOT NULL, records INTEGER NOT NULL, added INTEGER NOT NULL,
  merged INTEGER NOT NULL, skipped INTEGER NOT NULL, by_station TEXT NOT NULL, undone_at TEXT, result TEXT, removed TEXT
);
CREATE TABLE IF NOT EXISTS log_import_rows (
  import_id INTEGER NOT NULL, qso_id INTEGER NOT NULL, kind TEXT NOT NULL, state TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (import_id, qso_id)
);
CREATE INDEX IF NOT EXISTS log_import_rows_qso ON log_import_rows(qso_id);
CREATE TRIGGER IF NOT EXISTS log_import_rows_gone AFTER DELETE ON qsos BEGIN
  DELETE FROM log_import_rows WHERE qso_id = OLD.id;
END;
`;

/** What the QSO page may change (PUT /api/qsos/:id, PUT /api/logentry/:id). Empty strings clear a field. */
export interface QsoEdit {
  call?: string; band?: string; mode?: string; submode?: string; freq?: string;
  /** ISO 8601 UTC start time. */
  time?: string;
  rstSent?: string; rstRcvd?: string; grid?: string; name?: string; qth?: string; comment?: string; notes?: string;
  /** Their state; my power in watts, rig and antenna (empty: back to the station's own). */
  state?: string; power?: string; rig?: string; antenna?: string;
}

export interface AddResult {
  id: number;
  created: boolean;
  /** Merged into a row that was already there, and filled in something that row was missing. */
  filled?: boolean;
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
    const cols = (this.db.prepare('PRAGMA table_info(qsos)').all() as { name: string }[]).map((c) => c.name);
    if (!cols.includes('sources')) this.db.exec("ALTER TABLE qsos ADD COLUMN sources TEXT NOT NULL DEFAULT ''");
    if (!cols.includes('qrz_status')) {
      this.db.exec(`ALTER TABLE qsos ADD COLUMN qrz_status TEXT NOT NULL DEFAULT 'new';
        ALTER TABLE qsos ADD COLUMN qrz_logid TEXT; ALTER TABLE qsos ADD COLUMN qrz_uploaded_at TEXT;
        ALTER TABLE qsos ADD COLUMN qrz_confirmed_at TEXT; ALTER TABLE qsos ADD COLUMN qrz_error TEXT;
        ALTER TABLE qsos ADD COLUMN qrz_hash TEXT;`);
      this.db.exec("UPDATE qsos SET qrz_status = 'skip' WHERE json_extract(fields, '$.APP_W1GIV_BUSTED') = 'Y'");
    }
    this.db.exec('CREATE INDEX IF NOT EXISTS qsos_station_qrz ON qsos(station, qrz_status)');
    this.db.exec('CREATE INDEX IF NOT EXISTS lotw_records_qso ON lotw_records(qso_id)');
    this.qrzRefresh();
    // A QSO QRZ already has that leaves its station (deleted, or moved to another station's book) must come off the
    // old book too: remember its QRZ log id, and the next QRZ run sends DELETE for it.
    this.db.exec(`CREATE TABLE IF NOT EXISTS qrz_deletes (id INTEGER PRIMARY KEY, station TEXT NOT NULL, logid TEXT NOT NULL, at TEXT NOT NULL);
      CREATE TRIGGER IF NOT EXISTS qsos_qrz_deleted AFTER DELETE ON qsos WHEN OLD.qrz_logid IS NOT NULL BEGIN
        INSERT INTO qrz_deletes (station, logid, at) VALUES (OLD.station, OLD.qrz_logid, strftime('%Y-%m-%dT%H:%M:%SZ','now'));
      END;
      CREATE TRIGGER IF NOT EXISTS qsos_qrz_moved AFTER UPDATE OF station ON qsos WHEN OLD.qrz_logid IS NOT NULL AND NEW.station IS NOT OLD.station BEGIN
        INSERT INTO qrz_deletes (station, logid, at) VALUES (OLD.station, OLD.qrz_logid, strftime('%Y-%m-%dT%H:%M:%SZ','now'));
        UPDATE qsos SET qrz_logid = NULL, qrz_status = CASE WHEN qrz_status = 'skip' THEN 'skip' ELSE 'new' END,
          qrz_uploaded_at = NULL, qrz_confirmed_at = NULL, qrz_hash = NULL, qrz_error = NULL WHERE id = NEW.id;
      END;`);
    if (!this.getState('migrate.lotw_wins')) { this.lotwWins(); this.setState('migrate.lotw_wins', new Date().toISOString()); }
  }

  /**
   * Rows merged before LoTW's confirmation fields won: take DXCC, STATE, zones, county and QSL state from the
   * confirming LoTW record, the grid when it names another square. Runs once per database.
   */
  lotwWins(): number {
    const rows = this.db.prepare(`SELECT q.id, q.fields, (SELECT l.fields FROM lotw_records l WHERE l.qso_id = q.id AND l.qsl_rcvd = 'Y'
      ORDER BY l.seen_at DESC LIMIT 1) qslf FROM qsos q WHERE q.lotw_qsl = 1`).all() as { id: number; fields: string; qslf: string | null }[];
    let n = 0;
    for (const r of rows) {
      if (!r.qslf) continue;
      const f = JSON.parse(r.fields) as AdifRecord;
      const before = JSON.stringify(sortKeys(f));
      applyLotwQsl(f, JSON.parse(r.qslf) as AdifRecord);
      const after = JSON.stringify(sortKeys(f));
      if (after === before) continue;
      this.db.prepare('UPDATE qsos SET fields = ?, updated_at = ? WHERE id = ?').run(after, new Date().toISOString(), r.id);
      this.qrzRefresh([r.id]);
      n++;
    }
    return n;
  }

  /**
   * The first day QSOs go to QRZ (QRZ_FROM, YYYY-MM-DD): older ones stay home. The owner chose "today onward" when
   * the books were made (2026-12-08).
   */
  qrzFrom: string = /^\d{4}-\d{2}-\d{2}$/.test(process.env.QRZ_FROM ?? '') ? process.env.QRZ_FROM! : '2026-12-08';

  /** What reassign() did last: rows changed, and rows already sent to LoTW that it left on their station. */
  lastReassign: { changed: number; held: number } = { changed: 0, held: 0 };

  /** Every source that reported a row. */
  static sourcesOf(r: Pick<QsoRow, 'source' | 'sources'>): string[] {
    const list = (r.sources || '').split(',').filter(Boolean);
    return list.length ? list : [r.source];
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
  addQso(rec: AdifRecord, source: string, opts: { lotwStatus?: LotwStatus; noMerge?: boolean } = {}): AddResult | null {
    const c = core(rec);
    if (!c) return null;
    const stationId = assignStation(rec, this.stations);
    const existing = opts.noMerge ? undefined : this.findMatch(c, stationId, source === 'lotw');
    const now = new Date().toISOString();
    if (existing) {
      const merged = JSON.parse(existing.fields) as AdifRecord;
      // Fill only what is empty: a later re-send that adds fields completes the row, a value that conflicts with
      // what an earlier source said keeps the first one (the row is never rewritten by a second opinion).
      for (const [k, v] of Object.entries(rec)) if (!merged[k]) merged[k] = v;
      // ...except a LoTW confirmation: what the other station certified (entity, state, zone, grid) wins.
      if (source === 'lotw' && rec.QSL_RCVD === 'Y') applyLotwQsl(merged, rec);
      const sources = Log.sourcesOf(existing);
      if (!sources.includes(source)) sources.push(source);
      const status = opts.lotwStatus === 'in_lotw' ? 'in_lotw' : existing.lotw_status;
      // Defaults only fill what no source said, so they shrink as sources fill in fields.
      const defaults = keepStamped(existing.defaults, defaultsFor(merged, this.station(existing.station), this.db), merged);
      this.db
        .prepare('UPDATE qsos SET fields = ?, defaults = ?, lotw_status = ?, freq = COALESCE(freq, ?), sources = ?, updated_at = ? WHERE id = ?')
        .run(JSON.stringify(sortKeys(merged)), JSON.stringify(defaults), status, rec.FREQ ?? null, sources.join(','), now, existing.id);
      this.qrzRefresh([existing.id]);
      return { id: existing.id, created: false, station: existing.station, filled: JSON.stringify(sortKeys(merged)) !== existing.fields };
    }
    const st = this.station(stationId);
    const r = this.db
      .prepare(
        `INSERT INTO qsos (station, call, band, mode, submode, mode_group, ts, freq, source, sources, lotw_status, fields,
           defaults, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(stationId, c.call, c.band, c.mode, c.submode, c.modeGroup, c.ts, rec.FREQ ?? null, source, source,
        statusFor(opts.lotwStatus ?? 'new', st), JSON.stringify(sortKeys(rec)), JSON.stringify(defaultsFor(rec, st, this.db)), now, now);
    this.qrzRefresh([Number(r.lastInsertRowid)]);
    return { id: Number(r.lastInsertRowid), created: true, station: stationId };
  }

  /**
   * The row already holding this contact, on the SAME station only (a contact never merges across locations, and
   * an assigned record never folds into an unassigned row). LoTW's copy matches the way LoTW pairs QSLs (mode
   * group, 30 minutes); two local logs must agree on the mode, or be within 2 minutes, so an FT8 and an RTTY
   * contact twenty minutes apart stay two QSOs. SSB, USB and LSB are one mode here (a logger writing MODE=USB and
   * one writing MODE=SSB SUBMODE=USB logged the same contact).
   */
  findMatch(c: QsoCore, stationId: string, fromLotw = false): QsoRow | undefined {
    const lo = new Date(Date.parse(c.ts) - MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const hi = new Date(Date.parse(c.ts) + MATCH_WINDOW_MS).toISOString().replace('.000Z', 'Z');
    const rows = this.db
      .prepare('SELECT * FROM qsos WHERE call = ? AND band = ? AND station = ? AND ts BETWEEN ? AND ? ORDER BY ts')
      .all(c.call, c.band, stationId, lo, hi) as unknown as QsoRow[];
    return alike(c, rows, fromLotw)[0];
  }

  /**
   * QSOs already in the log that a contact typed by hand is probably the same as: findMatch's rule, but on every
   * station (a wrong date or grid may have put one of the two elsewhere). Nearest in time first.
   */
  probableDuplicates(c: QsoCore): QsoRow[] {
    const at = (ms: number) => new Date(Date.parse(c.ts) + ms).toISOString().replace('.000Z', 'Z');
    return alike(c, this.db.prepare('SELECT * FROM qsos WHERE call = ? AND band = ? AND ts BETWEEN ? AND ? ORDER BY ts')
      .all(c.call, c.band, at(-MATCH_WINDOW_MS), at(MATCH_WINDOW_MS)) as unknown as QsoRow[], false);
  }

  /** The fields a new QSO would take from its station (rig, the antenna for its band), before it is saved. */
  defaultsOf(rec: AdifRecord, stationId: string): AdifRecord {
    return defaultsFor(rec, this.station(stationId), this.db);
  }

  /** Every field of a QSO as served and exported: the station's defaults under what the sources said. */
  static fullFields(r: Pick<QsoRow, 'fields' | 'defaults'>): AdifRecord {
    return { ...(JSON.parse(r.defaults || '{}') as AdifRecord), ...(JSON.parse(r.fields) as AdifRecord) };
  }

  qsos(filter: QsoFilter = {}): QsoRow[] {
    const { where, args } = qsoWhere(filter);
    const order = orderOf(filter);
    const sql = `SELECT * FROM qsos ${where.length ? 'WHERE ' + where.join(' AND ') : ''} ORDER BY ${order}
      LIMIT ? OFFSET ?`;
    args.push(filter.limit ?? -1, filter.offset ?? 0);
    return this.db.prepare(sql).all(...args) as unknown as QsoRow[];
  }

  /** Every matching id, in list order (paging left out). */
  qsoIds(filter: QsoFilter = {}): number[] {
    const { where, args } = qsoWhere(filter);
    return (this.db.prepare(`SELECT id FROM qsos ${where.length ? 'WHERE ' + where.join(' AND ') : ''} ORDER BY ${orderOf(filter)}`).all(...args) as { id: number }[]).map((r) => r.id);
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

  event(kind: string, ok: boolean, summary: string, detail?: unknown): number {
    return Number(this.db
      .prepare('INSERT INTO events (at, kind, ok, summary, detail) VALUES (?, ?, ?, ?, ?)')
      .run(new Date().toISOString(), kind, ok ? 1 : 0, summary, detail === undefined ? null : JSON.stringify(detail)).lastInsertRowid);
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
   *
   * A row already sent to LoTW (uploaded, in_lotw) keeps its station: LoTW has it under that location, so a later
   * profile change never moves it away (it may still move off `unassigned`). Those rows are counted in
   * lastReassign.held and an event says how many. Its `defaults` (the profile fields it was exported with) are
   * only recomputed while the row is still unsent. A row queued for upload on a station that has since been
   * archived keeps its queue when it is dated on or before the station's `to` (moved house: the last QSOs from the
   * old place still go to LoTW); later ones are held as not_for_upload.
   */
  reassign(): number {
    let changed = 0;
    const held: { id: number; station: string; now: string }[] = [];
    const rows = this.db.prepare('SELECT id, station, ts, fields, defaults, lotw_status FROM qsos').all() as unknown as
      Pick<QsoRow, 'id' | 'station' | 'ts' | 'fields' | 'defaults' | 'lotw_status'>[];
    this.db.exec('BEGIN');
    try {
      for (const r of rows) {
        const rec = JSON.parse(r.fields) as AdifRecord;
        const sent = r.lotw_status === 'uploaded' || r.lotw_status === 'in_lotw';
        let station = assignStation(rec, this.stations);
        if (sent && station !== r.station && r.station !== UNASSIGNED) {
          held.push({ id: r.id, station: r.station, now: station });
          station = r.station;
        }
        const st = this.station(station);
        let status: LotwStatus = r.lotw_status;
        if (!sent) {
          const keepQueue = r.lotw_status === 'new' && station === r.station && st?.archive && (!st.to || localDay(r.ts) <= st.to);
          status = keepQueue ? 'new' : statusFor('new', st);
        }
        // the rig and antenna stamped when the QSO was logged stay: a later profile change is not history
        const defaults = sent && station === r.station ? r.defaults
          : JSON.stringify(station === r.station ? keepStamped(r.defaults, defaultsFor(rec, st, this.db), rec) : defaultsFor(rec, st, this.db));
        if (station === r.station && status === r.lotw_status && defaults === r.defaults) continue;
        this.db.prepare('UPDATE qsos SET station = ?, lotw_status = ?, defaults = ?, updated_at = ? WHERE id = ?')
          .run(station, status, defaults, new Date().toISOString(), r.id);
        changed++;
      }
      const before = Number(this.getState('reassign.held') ?? 0);
      if (held.length !== before) {
        this.setState('reassign.held', String(held.length));
        if (held.length) {
          this.event('reassign', false, `${held.length} QSOs already sent to LoTW stay on the station they were sent from, though the profiles now place them elsewhere`,
            { held: held.slice(0, 50) });
        }
      }
      this.db.exec('COMMIT');
    } catch (e) {
      this.db.exec('ROLLBACK');
      throw e;
    }
    this.lastReassign = { changed, held: held.length };
    return changed;
  }

  /**
   * Mark a row as a busted call (it may already be in LoTW, which keeps what was sent): it stops counting for
   * awards, and QRZ's copy comes off the book. `correctedId`: the row that holds the corrected contact.
   */
  markBusted(id: number, correctedId?: number): void {
    const r = this.qso(id);
    if (!r) return;
    const f = JSON.parse(r.fields) as AdifRecord;
    f.APP_W1GIV_BUSTED = 'Y';
    if (correctedId) f.APP_W1GIV_CORRECTED_BY = String(correctedId);
    this.db.prepare('UPDATE qsos SET fields = ?, updated_at = ? WHERE id = ?').run(JSON.stringify(sortKeys(f)), new Date().toISOString(), id);
    // QRZ already has the wrong call: take it off the book (the next QRZ run sends DELETE)
    if (r.qrz_logid) {
      this.db.prepare("INSERT INTO qrz_deletes (station, logid, at) VALUES (?, ?, strftime('%Y-%m-%dT%H:%M:%SZ','now'))").run(r.station, r.qrz_logid);
      this.db.prepare('UPDATE qsos SET qrz_logid = NULL, qrz_hash = NULL, qrz_uploaded_at = NULL, qrz_confirmed_at = NULL, qrz_error = NULL WHERE id = ?').run(id);
    }
    this.qrzRefresh([id]);
    this.event('busted', true, `QSO ${id} (${r.call}, ${r.lotw_status}) was a busted call${correctedId ? `; corrected as QSO ${correctedId}` : ''}`, { id, correctedId, call: r.call });
  }

  /**
   * Change a QSO from the QSO page. A QSO LoTW has not seen changes in place (QRZ gets the new version). One already
   * sent to LoTW whose call, band, mode or time changes keeps what LoTW has: the corrected contact is added as a new
   * QSO (so it uploads) and the old one is marked busted. Name, QTH, grid, reports and notes always change in place.
   */
  editQso(id: number, e: QsoEdit): { id: number; busted?: number } {
    const r = this.qso(id);
    if (!r) throw new Error('no such QSO');
    const f = JSON.parse(r.fields) as AdifRecord;
    if (f.APP_W1GIV_BUSTED === 'Y') throw new Error('this QSO is marked busted; edit the corrected one');
    const set = (k: string, v: string | undefined) => { if (v === undefined) return; const t = v.trim(); if (t) f[k] = t; else delete f[k]; };
    set('RST_SENT', e.rstSent); set('RST_RCVD', e.rstRcvd); set('NAME', e.name); set('QTH', e.qth);
    set('COMMENT', e.comment); set('NOTES', e.notes); set('MY_RIG', e.rig); set('MY_ANTENNA', e.antenna);
    if (e.power !== undefined) set('TX_PWR', watts(e.power));
    if (e.state !== undefined) { const t = e.state.trim(); if (t && !/^[A-Z0-9]{1,3}$/i.test(t)) throw new Error('state: the two letter code'); set('STATE', t.toUpperCase()); }
    if (e.grid !== undefined) { const g = e.grid.trim(); if (g && !/^[A-R]{2}\d{2}([A-X]{2}(\d{2})?)?$/i.test(g)) throw new Error('grid: a 4, 6 or 8 character locator'); set('GRIDSQUARE', g); }
    const next = { ...f };
    if (e.call !== undefined) { const c = e.call.trim().toUpperCase(); if (!isCall(c)) throw new Error('call: not a callsign'); next.CALL = c; }
    if (e.band !== undefined) next.BAND = e.band.trim().toUpperCase();
    if (e.mode !== undefined) {
      // FT4 or USB typed as the mode is a submode in ADIF (MFSK, SSB)
      const m = adifMode(e.mode, e.submode);
      next.MODE = m.MODE;
      if (m.SUBMODE) next.SUBMODE = m.SUBMODE; else delete next.SUBMODE;
    } else if (e.submode !== undefined) { const m = e.submode.trim().toUpperCase(); if (m) next.SUBMODE = m; else delete next.SUBMODE; }
    if (e.freq !== undefined) {
      const fr = e.freq.trim();
      if (fr && !(Number(fr) > 0)) throw new Error('freq: MHz');
      if (fr) next.FREQ = fr; else delete next.FREQ;
      // a frequency and a band that disagree would go to LoTW as a QSO nobody can match
      const on = bandFromFreq(fr);
      if (fr && !on) throw new Error(`freq: ${fr} MHz is not on an amateur band`);
      if (on && e.band === undefined) next.BAND = on;
      else if (on && next.BAND !== on) throw new Error(`freq: ${fr} MHz is not on ${next.BAND}`);
    }
    if (e.time !== undefined) {
      const t = new Date(e.time);
      if (Number.isNaN(t.getTime())) throw new Error('time: not a date');
      if (t.getTime() > Date.now() + FUTURE_MS && t.toISOString().slice(0, 19) !== r.ts.slice(0, 19)) throw new Error('time: that is in the future (the time is UTC)');
      const iso = t.toISOString();
      next.QSO_DATE = iso.slice(0, 10).replace(/-/g, '');
      next.TIME_ON = iso.slice(11, 19).replace(/:/g, '');
    }
    // a new band without a new frequency: the old frequency is on the wrong band
    if (e.freq === undefined && next.FREQ && next.BAND !== r.band) {
      const edges = bandEdges(next.BAND ?? '');
      if (edges && (Number(next.FREQ) < edges[0] || Number(next.FREQ) > edges[1])) delete next.FREQ;
    }
    // a new call: the old call's entity and places are someone else's
    if (next.CALL !== r.call) {
      for (const k of CALL_FIELDS) delete next[k];
      if (e.state?.trim()) next.STATE = e.state.trim().toUpperCase();
    }
    const c = core(next);
    if (!c) throw new Error('call, band, date and time are needed');
    if (!bandEdges(c.band)) throw new Error(`band: ${c.band} is not an amateur band`);
    const coreChanged = c.call !== r.call || c.band !== r.band || c.mode !== r.mode || c.submode !== (r.submode || '') || c.ts !== r.ts;
    const sent = isSent(r);
    const now = new Date().toISOString();
    // A new time may be another station's day: never onto an archive or nowhere, and never left where it was made up
    let station = r.station;
    if (c.ts !== r.ts) {
      const to = assignStation(next, this.stations), st = this.station(to);
      if (to !== r.station) {
        if (!st) throw new Error('time: no station profile covers that date');
        if (st.archive) throw new Error(`time: that date belongs to ${st.name}, an archived station`);
        station = to;
      }
      const inDates = (x: Station | undefined, ts: string) => !x || ((!x.from || localDay(ts) >= x.from) && (!x.to || localDay(ts) <= x.to));
      if (st && !inDates(st, c.ts) && (to !== r.station || inDates(st, r.ts))) throw new Error(`time: ${st.name} is dated ${st.from ?? 'the start'} to ${st.to ?? 'now'}`);
    }
    if (coreChanged && sent) {
      // the old call's entity, state and LoTW notes belong to the old record
      const fresh: AdifRecord = {};
      for (const [k, v] of Object.entries(next)) {
        if (/^APP_(LOTW|W1GIV)_/.test(k) || ['QSL_RCVD', 'QSLRDATE'].includes(k)) continue;
        fresh[k] = v;
      }
      const a = this.addQso(fresh, 'edit', { noMerge: true });
      if (!a) throw new Error('the corrected QSO is not usable');
      this.markBusted(id, a.id);
      return { id: a.id, busted: id };
    }
    const st = this.station(station);
    let defaults = JSON.parse(r.defaults || '{}') as AdifRecord;
    if (station !== r.station) defaults = defaultsFor(next, st, this.db);
    else if (c.band !== r.band && defaults.MY_ANTENNA) {
      // the antenna came from the station for the old band
      const a = antennaForBand(this.db, st?.antenna ?? defaults.MY_ANTENNA, c.band);
      if (a === null) delete defaults.MY_ANTENNA; else defaults.MY_ANTENNA = a;
    }
    this.db.prepare(`UPDATE qsos SET station = ?, lotw_status = ?, defaults = ?, call = ?, band = ?, mode = ?, submode = ?, mode_group = ?, ts = ?, freq = ?, fields = ?, updated_at = ? WHERE id = ?`)
      .run(station, station === r.station ? r.lotw_status : statusFor('new', st), JSON.stringify(defaults),
        c.call, c.band, c.mode, c.submode, modeGroup(c.mode, c.submode), c.ts, next.FREQ ?? null, JSON.stringify(sortKeys(next)), now, id);
    this.qrzRefresh([id]);
    this.event('edit', true, `QSO ${id} (${r.call}) changed${coreChanged ? `: now ${c.call} ${c.band} ${c.mode} ${c.ts}` : ''}`, { id });
    return { id };
  }

  /**
   * Delete a QSO from the QSO page. One LoTW has not seen goes (its paper-card record with it; QRZ's copy comes off
   * the book through the delete trigger). One already sent to LoTW cannot be taken back there, so it is marked
   * busted instead: it stops counting and leaves QRZ.
   */
  deleteQso(id: number): { deleted: boolean; busted: boolean; undo?: number } {
    const r = this.qso(id);
    if (!r) throw new Error('no such QSO');
    if (isSent(r)) { this.markBusted(id); return { deleted: false, busted: true }; }
    let undo = 0;
    this.db.exec('BEGIN');
    try {
      this.drop(id);
      undo = this.event('delete', true, `QSO ${id} (${r.call} ${r.band} ${r.mode} ${r.ts}) deleted`, { id, call: r.call, fields: JSON.parse(r.fields) as AdifRecord });
      this.db.exec('COMMIT');
    } catch (err) {
      this.db.exec('ROLLBACK');
      throw err;
    }
    return { deleted: true, busted: false, undo };
  }

  /**
   * Take one QSO out of the log and off everything that points at it (the caller holds the transaction). Refuses one
   * that was sent to LoTW: that can only be marked busted.
   */
  drop(id: number): void {
    const r = this.qso(id);
    if (!r) return;
    if (isSent(r)) throw new Error(`QSO ${id} was sent to LoTW`);
    const has = (t: string) => !!this.db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?").get(t);
    if (has('qsl_cards')) {
      if (has('qsl_scans')) this.db.prepare('UPDATE qsl_scans SET card_id = NULL WHERE card_id IN (SELECT id FROM qsl_cards WHERE qso_id = ?)').run(id);
      this.db.prepare('DELETE FROM qsl_cards WHERE qso_id = ?').run(id);
    }
    if (has('contest_qsos')) this.db.prepare('UPDATE contest_qsos SET qso_id = NULL, created_main = 0 WHERE qso_id = ?').run(id);
    this.db.prepare('DELETE FROM lotw_records WHERE qso_id = ?').run(id);
    this.db.prepare('DELETE FROM qsos WHERE id = ?').run(id);
  }

  /** Put back a QSO deleted from the QSO page, from the record its delete event kept. Once only. */
  restoreQso(eventId: number): number {
    const ev = this.db.prepare("SELECT detail FROM events WHERE id = ? AND kind = 'delete'").get(eventId) as { detail: string | null } | undefined;
    const d = ev?.detail ? JSON.parse(ev.detail) as { id: number; call: string; fields?: AdifRecord; restored?: number } : undefined;
    if (!d?.fields) throw new Error('that deleted QSO was not kept');
    if (d.restored) throw new Error('that QSO was already put back');
    const a = this.addQso(d.fields, 'restore', { noMerge: true });
    if (!a) throw new Error('the deleted record is not usable');
    this.db.prepare('UPDATE events SET detail = ? WHERE id = ?').run(JSON.stringify({ ...d, restored: a.id }), eventId);
    this.event('restore', true, `QSO ${a.id} (${d.call}) put back after a delete`, { id: a.id });
    return a.id;
  }

  /**
   * Bring QRZ state in line with the rows (all rows, or the ids given): busted calls become 'skip' (and an
   * un-busted row 'new' again); a row sent (or tried) whose record no longer hashes the same goes back to 'new',
   * keeping its log id so the upload replaces QRZ's copy. Returns how many rows changed.
   */
  qrzRefresh(ids?: number[]): number {
    let changed = 0;
    const scope = ids ? ` AND id IN (${ids.map(() => '?').join(',') || 'NULL'})` : '';
    const args = ids ?? [];
    // Not for QRZ: busted calls, and QSOs dated before qrzFrom that QRZ never got (QRZ takes today onward only)
    const out = `(json_extract(fields, '$.APP_W1GIV_BUSTED') = 'Y' OR (ts < '${this.qrzFrom}' AND qrz_logid IS NULL))`;
    changed += Number(this.db.prepare(`UPDATE qsos SET qrz_status = 'skip' WHERE qrz_status != 'skip' AND ${out}${scope}`).run(...args).changes);
    changed += Number(this.db.prepare(`UPDATE qsos SET qrz_status = 'new' WHERE qrz_status = 'skip' AND NOT ${out}${scope}`).run(...args).changes);
    const rows = this.db.prepare(`SELECT id, station, call, band, mode, fields, defaults, qrz_hash FROM qsos
      WHERE qrz_status IN ('uploaded', 'confirmed', 'error') AND qrz_hash IS NOT NULL${scope}`).all(...args) as unknown as
      (Pick<QsoRow, 'id' | 'station' | 'call' | 'band' | 'mode' | 'fields' | 'defaults' | 'qrz_hash'>)[];
    const reset = this.db.prepare("UPDATE qsos SET qrz_status = 'new', qrz_error = NULL WHERE id = ?");
    for (const r of rows) {
      const st = this.station(r.station);
      if (!st) continue;
      if (qrzHash(qrzAdif(qrzFields(r, st.callsign))) !== r.qrz_hash) { reset.run(r.id); changed++; }
    }
    return changed;
  }

  setQrz(id: number, patch: { status: QrzStatus; logid?: string | null; uploadedAt?: string; confirmedAt?: string | null; error?: string | null; hash?: string }): void {
    const row = this.qso(id);
    if (!row) return;
    this.db.prepare('UPDATE qsos SET qrz_status = ?, qrz_logid = ?, qrz_uploaded_at = ?, qrz_confirmed_at = ?, qrz_error = ?, qrz_hash = ? WHERE id = ?')
      .run(
        patch.status,
        patch.logid === undefined ? row.qrz_logid : patch.logid,
        patch.uploadedAt ?? row.qrz_uploaded_at,
        patch.confirmedAt === undefined ? row.qrz_confirmed_at : patch.confirmedAt,
        patch.error === undefined ? row.qrz_error : patch.error,
        patch.hash ?? row.qrz_hash,
        id,
      );
  }

  /** Per-station QRZ counts. */
  qrzSummary(): { station: string; total: number; new: number; uploaded: number; confirmed: number; error: number; skip: number }[] {
    return this.db.prepare(`SELECT station, COUNT(*) total, SUM(qrz_status = 'new') new, SUM(qrz_status = 'uploaded') uploaded,
        SUM(qrz_status = 'confirmed') confirmed, SUM(qrz_status = 'error') error, SUM(qrz_status = 'skip') skip
      FROM qsos GROUP BY station`).all() as never;
  }

  /** Put QSOs TQSL called uploaded, that LoTW never showed, back in the upload queue. */
  requeueStuck(olderThanHours = 72): number {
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

/** LoTW has it, or was sent it: what LoTW holds can never be taken back. */
export const isSent = (r: Pick<QsoRow, 'lotw_status' | 'lotw_uploaded_at'>): boolean => !!r.lotw_uploaded_at || r.lotw_status === 'uploaded' || r.lotw_status === 'in_lotw';

/** A QSO may be dated this far ahead of the server's clock (another clock running fast), no more. */
export const FUTURE_MS = 10 * 60_000;

/** A callsign as it may be logged: W1AW, W1AW/M, VP2E/W1AW. */
export const isCall = (c: string): boolean => /^[A-Z0-9/]{3,20}$/.test(c) && /\d/.test(c) && /[A-Z]/.test(c) && !/^\/|\/\/|\/$/.test(c);

/** Power as typed ("100", "100 W"): watts for TX_PWR, '' for none. Throws when it is not a power. */
export function watts(text: string): string {
  const t = text.trim().replace(/\s*w(atts?)?$/i, '').replace(',', '.');
  if (!t) return '';
  if (!/^\d+(\.\d+)?$/.test(t) || !(Number(t) > 0) || Number(t) > 2000) throw new Error('power: watts, for example 100');
  return String(Number(t));
}

/** The rows that are the same contact as c, nearest in time first (see Log.findMatch). */
function alike(c: QsoCore, rows: QsoRow[], fromLotw: boolean): QsoRow[] {
  const off = (r: QsoRow) => Math.abs(Date.parse(r.ts) - Date.parse(c.ts));
  return rows.filter((r) => {
    if (!sameContact(c, { call: r.call, band: r.band, modeGroup: r.mode_group as QsoCore['modeGroup'], ts: r.ts } as QsoCore)) return false;
    if (fromLotw || r.source === 'lotw') return true;
    return modeKey(r.mode, r.submode) === modeKey(c.mode, c.submode) || off(r) <= 2 * 60 * 1000;
  }).sort((a, b) => off(a) - off(b));
}

/** Fields that describe the other station by its call. */
const CALL_FIELDS = ['DXCC', 'COUNTRY', 'STATE', 'CQZ', 'ITUZ', 'CNTY', 'PFX', 'CONT', 'IOTA'];

function statusFor(wanted: LotwStatus, st: Station | undefined): LotwStatus {
  if (wanted !== 'new') return wanted;
  return st && st.upload && !st.archive ? 'new' : 'not_for_upload';
}

function defaultsFor(rec: AdifRecord, st: Station | undefined, db?: DatabaseSync): AdifRecord {
  const out: AdifRecord = {};
  if (st) for (const [k, v] of Object.entries(stationDefaults(st))) if (!rec[k]) out[k] = v;
  if (out.MY_ANTENNA && db) {
    const a = antennaForBand(db, out.MY_ANTENNA, rec.BAND ?? '');
    if (a === null) delete out.MY_ANTENNA; else out.MY_ANTENNA = a;
  }
  return out;
}

/**
 * The antenna a QSO on `band` was made on: the station's own when it covers the band (or its bands are unknown),
 * else the one antenna in the inventory that is up and covers it (a 2 m vertical beside an HF wire), else null:
 * better no antenna than the wrong one.
 */
export function antennaForBand(db: DatabaseSync, station: string, band: string): string | null {
  if (!band) return station;
  let rows: { name: string; bands: string; status: string }[];
  try { rows = db.prepare('SELECT name, bands, status FROM rigs_antennas ORDER BY sort, id').all() as typeof rows; } catch { return station; }
  const bands = (r: { bands: string }) => { try { return (JSON.parse(r.bands) as string[]).map((b) => b.toUpperCase()); } catch { return []; } };
  const b = band.toUpperCase();
  const own = rows.find((r) => r.name === station);
  if (!own || !bands(own).length || bands(own).includes(b)) return station;
  const other = rows.filter((r) => r.status === 'up' && bands(r).includes(b));
  return other.length === 1 ? other[0]!.name : null;
}

/** Mode as two loggers may write it: USB, LSB and SSB are one. */
function modeKey(mode: string, submode: string): string {
  const m = (mode || '').toUpperCase();
  return m === 'SSB' || m === 'USB' || m === 'LSB' ? 'SSB' : `${m}/${(submode || '').toUpperCase()}`;
}

/** Fields a LoTW confirmation (QSL_RCVD=Y) decides: what the other station certified. */
const LOTW_WINS = ['DXCC', 'COUNTRY', 'STATE', 'CQZ', 'ITUZ', 'CNTY', 'QSL_RCVD', 'QSLRDATE'];

/** Put a LoTW confirmation's certified fields over a merged record (the grid only when it names another square). */
export function applyLotwQsl(merged: AdifRecord, qsl: AdifRecord): void {
  for (const k of LOTW_WINS) { const v = qsl[k]?.trim(); if (v) merged[k] = v; }
  const g = qsl.GRIDSQUARE?.trim();
  if (g && (!merged.GRIDSQUARE || merged.GRIDSQUARE.slice(0, 4).toUpperCase() !== g.slice(0, 4).toUpperCase())) merged.GRIDSQUARE = g;
}

/** Fields stamped from the profile when the QSO was logged; they never follow a later profile change. */
const STAMPED = ['MY_RIG', 'MY_ANTENNA'];
function keepStamped(oldDefaults: string | null | undefined, fresh: AdifRecord, rec: AdifRecord): AdifRecord {
  const old = JSON.parse(oldDefaults || '{}') as AdifRecord;
  const stamped = Object.keys(old).length > 0;
  const out = { ...fresh };
  for (const k of STAMPED) {
    if (rec[k]) delete out[k];
    else if (old[k]) out[k] = old[k];
    else if (stamped) delete out[k];
  }
  return out;
}

function sortKeys(r: AdifRecord): AdifRecord {
  return Object.fromEntries(Object.entries(r).sort(([a], [b]) => a.localeCompare(b)));
}
