//! SSTV's gallery and the photos to send from. Pictures and photos are kept for ever; only a person deletes a photo.

use super::station::write;
use super::{R, bad, clock_ms, column, db};
use crate::state::AppState;
use rusqlite::{OptionalExtension, types::Value as Sql};
use serde_json::{Map, Value, json};
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;

pub const PHOTO_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/webp", "image/gif"];
pub const PHOTO_MAX: usize = 8 * 1024 * 1024;

/// `GET /api/sstv/images`.
pub fn images(
    app: &AppState,
    dir: Option<&str>,
    limit: Option<&str>,
    before: Option<&str>,
) -> R<Value> {
    let number = |v: Option<&str>| {
        let n = v.map_or(0.0, jsutil::number);
        if n.is_nan() { 0.0 } else { n }
    };
    let limit = match number(limit) {
        0.0 => 24.0,
        n => n,
    }
    .clamp(1.0, 100.0);
    let before = number(before);
    let dir = dir.filter(|d| *d == "rx" || *d == "tx");
    #[allow(clippy::cast_possible_truncation)]
    let limit = limit as i64;
    let c = db(app)?;
    let mut s = c.prepare(
        "SELECT id, at, dir, mode, freq, call, peer, width, height, lines, partial, shift, kind, qso_id, state
         FROM sstv_images WHERE (? IS NULL OR dir = ?) AND (? = 0 OR id < ?) ORDER BY id DESC LIMIT ?",
    )?;
    let mut rows = s.query(rusqlite::params![
        dir,
        dir.unwrap_or(""),
        before,
        before,
        limit
    ])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let col = |i: usize| -> rusqlite::Result<Value> { Ok(column(r.get_ref(i)?)) };
        let partial: Sql = r.get(10)?;
        let partial = !matches!(partial, Sql::Null | Sql::Integer(0));
        let mode = col(3)?;
        let name = mode
            .as_str()
            .and_then(w1giv_core::sstv::modes::mode_by_id)
            .map_or_else(|| mode.clone(), |m| json!(m.name));
        out.push(json!({
            "id": col(0)?,
            "at": col(1)?,
            "dir": col(2)?,
            "mode": mode,
            "name": name,
            "freq": col(4)?,
            "call": col(5)?,
            "to": col(6)?,
            "width": col(7)?,
            "height": col(8)?,
            "lines": col(9)?,
            "partial": partial,
            "shift": col(11)?,
            "kind": col(12)?,
            "qsoId": col(13)?,
            "state": col(14)?,
        }));
    }
    Ok(json!({ "images": out }))
}

fn blob(app: &AppState, sql: &str, id: i64) -> R<Option<(String, Vec<u8>)>> {
    Ok(db(app)?
        .query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

pub fn picture(app: &AppState, id: i64) -> R<Option<Vec<u8>>> {
    Ok(blob(
        app,
        "SELECT 'image/png', png FROM sstv_images WHERE id = ?",
        id,
    )?
    .map(|x| x.1))
}

/// `POST /api/sstv/images/:id/qso`. None: no such picture.
pub fn link_qso(app: &AppState, id: i64, b: &Map<String, Value>) -> R<Option<()>> {
    let qso = b.get("qsoId").map_or(f64::NAN, w1giv_core::rigs::js_number);
    let exists = |sql: &str, id: f64| -> R<bool> {
        Ok(db(app)?
            .query_row(sql, [id], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some())
    };
    if !(qso.fract() == 0.0 && exists("SELECT id FROM qsos WHERE id = ?", qso)?) {
        return bad("qsoId: a QSO in the log");
    }
    #[allow(clippy::cast_possible_truncation)]
    let qso = qso as i64;
    let n = write(app, |c| {
        Ok(c.execute("UPDATE sstv_images SET qso_id = ? WHERE id = ?", [qso, id])?)
    })?;
    Ok((n > 0).then_some(()))
}

pub fn photos(app: &AppState) -> R<Value> {
    let c = db(app)?;
    let mut s = c.prepare(
        "SELECT id, at, name, mime, length(data) AS bytes FROM sstv_photos ORDER BY id DESC",
    )?;
    let mut rows = s.query([])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let col = |i: usize| -> rusqlite::Result<Value> { Ok(column(r.get_ref(i)?)) };
        out.push(json!({ "id": col(0)?, "at": col(1)?, "name": col(2)?, "mime": col(3)?, "bytes": col(4)? }));
    }
    Ok(json!({ "photos": out }))
}

pub fn photo(app: &AppState, id: i64) -> R<Option<(String, Vec<u8>)>> {
    blob(app, "SELECT mime, data FROM sstv_photos WHERE id = ?", id)
}

/// `POST /api/sstv/photos`: the body is the file.
pub fn add_photo(app: &AppState, mime: &str, name: Option<&str>, data: &[u8]) -> R<Value> {
    if data.len() < 32 {
        return bad("the picture is empty");
    }
    let name: String = name
        .unwrap_or("photo")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_ .()-".contains(*c))
        .collect();
    let name = jsutil::slice16(jsutil::trim(&name), 0, 80);
    let name = if name.is_empty() {
        "photo".into()
    } else {
        name
    };
    let at = iso_from_ms(clock_ms(app));
    let id = write(app, |c| {
        c.execute(
            "INSERT INTO sstv_photos (at, name, mime, data) VALUES (?, ?, ?, ?)",
            rusqlite::params![at, name, mime, data],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    Ok(json!({ "id": id, "name": name }))
}

/// `DELETE /api/sstv/photos/:id`: false when there is none.
pub fn delete_photo(app: &AppState, id: i64) -> R<bool> {
    write(app, |c| {
        Ok(c.execute("DELETE FROM sstv_photos WHERE id = ?", [id])? > 0)
    })
}
