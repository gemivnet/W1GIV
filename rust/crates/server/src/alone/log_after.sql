CREATE TABLE IF NOT EXISTS qrz_deletes (id INTEGER PRIMARY KEY, station TEXT NOT NULL, logid TEXT NOT NULL, at TEXT NOT NULL);
      CREATE TRIGGER IF NOT EXISTS qsos_qrz_deleted AFTER DELETE ON qsos WHEN OLD.qrz_logid IS NOT NULL BEGIN
        INSERT INTO qrz_deletes (station, logid, at) VALUES (OLD.station, OLD.qrz_logid, strftime('%Y-%m-%dT%H:%M:%SZ','now'));
      END;
      CREATE TRIGGER IF NOT EXISTS qsos_qrz_moved AFTER UPDATE OF station ON qsos WHEN OLD.qrz_logid IS NOT NULL AND NEW.station IS NOT OLD.station BEGIN
        INSERT INTO qrz_deletes (station, logid, at) VALUES (OLD.station, OLD.qrz_logid, strftime('%Y-%m-%dT%H:%M:%SZ','now'));
        UPDATE qsos SET qrz_logid = NULL, qrz_status = CASE WHEN qrz_status = 'skip' THEN 'skip' ELSE 'new' END,
          qrz_uploaded_at = NULL, qrz_confirmed_at = NULL, qrz_hash = NULL, qrz_error = NULL WHERE id = NEW.id;
      END;
CREATE TABLE IF NOT EXISTS clublog_qsos (qso_id INTEGER PRIMARY KEY, call TEXT NOT NULL, qsoid TEXT, hash TEXT NOT NULL,
        status TEXT NOT NULL, uploaded_at TEXT, error TEXT, warning TEXT, matched_at TEXT, at TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS clublog_deletes (id INTEGER PRIMARY KEY, qsoid TEXT NOT NULL UNIQUE, call TEXT NOT NULL, at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS hamqth_qsos (qso_id INTEGER PRIMARY KEY, call TEXT NOT NULL, key TEXT, hash TEXT NOT NULL,
        status TEXT NOT NULL, uploaded_at TEXT, error TEXT, matched_at TEXT, checked_at TEXT);
      CREATE INDEX IF NOT EXISTS hamqth_key ON hamqth_qsos (call, key);
      CREATE TABLE IF NOT EXISTS hamqth_nolog (call TEXT PRIMARY KEY, at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS wrl_qsos (qso_id INTEGER PRIMARY KEY, wrl_id TEXT, sent TEXT NOT NULL, status TEXT NOT NULL, uploaded_at TEXT, error TEXT);
      CREATE INDEX IF NOT EXISTS wrl_id ON wrl_qsos (wrl_id);
