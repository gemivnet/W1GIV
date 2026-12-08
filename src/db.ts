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
import { core, sameContact, MATCH_WINDOW_MS, type QsoCore } from './qso.js';
import { assignStation, localDay, stationDefaults, UNASSIGNED } from './stations.js';
import { qrzAdif, qrzFields, qrzHash } from './qrzlog/record.js';

export type LotwStatus = 'new' | 'uploaded' | 'in_lotw' | 'not_for_upload';
export type QrzStatus = 'new' | 'uploaded' | 'confirmed' | 'error' | 'skip';

export interface QsoFilter {
  station?: string; since?: string; until?: string; lotwStatus?: string; call?: string; notStations?: string[];
  qrzStatus?: string;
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
  addQso(rec: AdifRecord, source: string, opts: { lotwStatus?: LotwStatus } = {}): AddResult | null {
    const c = core(rec);
    if (!c) return null;
    const stationId = assignStation(rec, this.stations);
    const existing = this.findMatch(c, stationId, source === 'lotw');
    const now = new Date().toISOString();
    if (existing) {
      const merged = JSON.parse(existing.fields) as AdifRecord;
      // Fill only what is empty: a later re-send that adds fields completes the row, a value that conflicts with
      // what an earlier source said keeps the first one (the row is never rewritten by a second opinion).
      for (const [k, v] of Object.entries(rec)) if (!merged[k]) merged[k] = v;
      const sources = Log.sourcesOf(existing);
      if (!sources.includes(source)) sources.push(source);
      const status = opts.lotwStatus === 'in_lotw' ? 'in_lotw' : existing.lotw_status;
      // Defaults only fill what no source said, so they shrink as sources fill in fields.
      const defaults = defaultsFor(merged, this.station(existing.station));
      this.db
        .prepare('UPDATE qsos SET fields = ?, defaults = ?, lotw_status = ?, freq = COALESCE(freq, ?), sources = ?, updated_at = ? WHERE id = ?')
        .run(JSON.stringify(sortKeys(merged)), JSON.stringify(defaults), status, rec.FREQ ?? null, sources.join(','), now, existing.id);
      this.qrzRefresh([existing.id]);
      return { id: existing.id, created: false, station: existing.station };
    }
    const st = this.station(stationId);
    const r = this.db
      .prepare(
        `INSERT INTO qsos (station, call, band, mode, submode, mode_group, ts, freq, source, sources, lotw_status, fields,
           defaults, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(stationId, c.call, c.band, c.mode, c.submode, c.modeGroup, c.ts, rec.FREQ ?? null, source, source,
        statusFor(opts.lotwStatus ?? 'new', st), JSON.stringify(sortKeys(rec)), JSON.stringify(defaultsFor(rec, st)), now, now);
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
    const hits = rows.filter((r) => {
      if (!sameContact(c, { call: r.call, band: r.band, modeGroup: r.mode_group as QsoCore['modeGroup'], ts: r.ts } as QsoCore)) return false;
      if (fromLotw || r.source === 'lotw') return true;
      const sameMode = modeKey(r.mode, r.submode) === modeKey(c.mode, c.submode);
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
        const defaults = sent && station === r.station ? r.defaults : JSON.stringify(defaultsFor(rec, st));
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

  /** Mark a row as a busted call that was corrected elsewhere in the log (it may already be in LoTW). */
  markBusted(id: number, correctedId: number): void {
    const r = this.qso(id);
    if (!r) return;
    const f = JSON.parse(r.fields) as AdifRecord;
    f.APP_W1GIV_BUSTED = 'Y';
    f.APP_W1GIV_CORRECTED_BY = String(correctedId);
    this.db.prepare('UPDATE qsos SET fields = ?, updated_at = ? WHERE id = ?').run(JSON.stringify(sortKeys(f)), new Date().toISOString(), id);
    this.qrzRefresh([id]);
    this.event('busted', true, `QSO ${id} (${r.call}, ${r.lotw_status}) was a busted call; corrected as QSO ${correctedId}`, { id, correctedId, call: r.call });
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

function statusFor(wanted: LotwStatus, st: Station | undefined): LotwStatus {
  if (wanted !== 'new') return wanted;
  return st && st.upload && !st.archive ? 'new' : 'not_for_upload';
}

function defaultsFor(rec: AdifRecord, st: Station | undefined): AdifRecord {
  const out: AdifRecord = {};
  if (st) for (const [k, v] of Object.entries(stationDefaults(st))) if (!rec[k]) out[k] = v;
  return out;
}

/** Mode as two loggers may write it: USB, LSB and SSB are one. */
function modeKey(mode: string, submode: string): string {
  const m = (mode || '').toUpperCase();
  return m === 'SSB' || m === 'USB' || m === 'LSB' ? 'SSB' : `${m}/${(submode || '').toUpperCase()}`;
}

function sortKeys(r: AdifRecord): AdifRecord {
  return Object.fromEntries(Object.entries(r).sort(([a], [b]) => a.localeCompare(b)));
}
