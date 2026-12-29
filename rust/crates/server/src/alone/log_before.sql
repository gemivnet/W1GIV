INSERT OR IGNORE INTO state (k, v) SELECT 'qsos.id_high', CAST(COALESCE(MAX(json_extract(detail, '$.id')), 0) AS TEXT)
        FROM events WHERE kind = 'delete' AND json_valid(detail);
      CREATE TRIGGER IF NOT EXISTS qsos_id_high AFTER DELETE ON qsos BEGIN
        UPDATE state SET v = CAST(MAX(CAST(v AS INTEGER), OLD.id) AS TEXT) WHERE k = 'qsos.id_high';
      END;
CREATE INDEX IF NOT EXISTS qsos_station_qrz ON qsos(station, qrz_status);
CREATE INDEX IF NOT EXISTS lotw_records_qso ON lotw_records(qso_id);
