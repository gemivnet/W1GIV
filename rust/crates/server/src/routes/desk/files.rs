//! Card scans and pictures of electronic cards, in `<data>/qsl-files`. A file is kept exactly as it came (rotating and
//! cropping are stored beside it), its name on disk is its number, and nothing from the upload is part of a path.
//! Deleting hides it (undo for 30 days); the file stays on disk. A paper picture matched to a contact marks their card
//! received; an electronic card is only kept with the contact and never counts as paper or as a confirmation.

use super::actions::{Body, arrived, call_of, his_day, unreceive, when};
use super::data::{World, iso, load, shared};
use crate::db::{self};
use crate::respond::Reply;
use crate::routes::feature::{Cx, Done, R, bad, ok};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use w1giv_core::adif::iso_ms;
use w1giv_core::qsl_card::guess;

pub const MAX_FILE: usize = 20 * 1024 * 1024;
const UNDO_DAYS: i64 = 30;

pub fn dir(cx: &Cx) -> PathBuf {
    cx.app.data_dir.join("qsl-files")
}

#[derive(Clone)]
pub struct File {
    pub id: i64,
    pub file: String,
    pub thumb: String,
    pub mime: String,
    pub kind: String,
    pub source: String,
    pub call: String,
    pub qso_id: Option<i64>,
    pub pair_id: Option<i64>,
    pub rotate: i64,
    pub crop: String,
    pub name: String,
    pub note: String,
    pub size: i64,
    pub uploaded_at: String,
    pub deleted_at: Option<String>,
    /// The date their card had arrived when this picture was deleted.
    pub rcvd_before: Option<String>,
}

fn file(r: &Row) -> rusqlite::Result<File> {
    Ok(File {
        id: r.get("id")?,
        file: r.get("file")?,
        thumb: r.get("thumb")?,
        mime: r.get("mime")?,
        kind: r.get("kind")?,
        source: r.get("source")?,
        call: r.get("call")?,
        qso_id: r.get("qso_id")?,
        pair_id: r.get("pair_id")?,
        rotate: r.get("rotate")?,
        crop: r.get("crop")?,
        name: r.get("name")?,
        note: r.get("note")?,
        size: r.get("size")?,
        uploaded_at: r.get("uploaded_at")?,
        deleted_at: r.get("deleted_at")?,
        rcvd_before: r.get("rcvd_before")?,
    })
}

pub fn row(cx: &Cx, id: i64) -> R<Option<File>> {
    Ok(cx
        .c()
        .query_row("SELECT * FROM qsl_files WHERE id = ?", [id], file)
        .optional()?)
}

/// Every row that reads; a damaged one is passed over.
pub fn all(cx: &Cx) -> R<Vec<File>> {
    let mut st = cx.c().prepare("SELECT * FROM qsl_files ORDER BY id DESC")?;
    let out = st.query_map([], file)?.filter_map(Result::ok).collect();
    Ok(out)
}

/// The type by its first bytes.
pub fn sniff(b: &[u8]) -> Option<(&'static str, &'static str)> {
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("image/jpeg", "jpg"))
    } else if b.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some(("image/png", "png"))
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else if b.starts_with(b"%PDF-") {
        Some(("application/pdf", "pdf"))
    } else {
        None
    }
}

fn heic(b: &[u8]) -> bool {
    b.len() > 12
        && &b[4..8] == b"ftyp"
        && matches!(
            &b[8..12],
            b"heic" | b"heix" | b"heif" | b"mif1" | b"msf1" | b"hevc"
        )
}

fn paper(kind: &str) -> bool {
    matches!(kind, "front" | "back")
}

/// A picture changed, moved or went: each receipt it stood for passes to another paper picture of the same card, or
/// is taken back.
fn recheck(cx: &Cx, w: &mut World, file_id: i64) -> R<()> {
    let stood: Vec<(i64, i64)> = cx
        .c()
        .prepare("SELECT card_id, qso_id FROM qsl_receipts WHERE file_id = ?")?
        .query_map([file_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .filter_map(Result::ok)
        .collect();
    if stood.is_empty() {
        return Ok(());
    }
    let files = all(cx)?;
    for (card, their) in stood {
        let mut on: Vec<i64> = w
            .cards
            .iter()
            .find(|c| c.id == card)
            .map(|c| c.qsos().collect())
            .unwrap_or_default();
        on.push(their);
        let holds = |f: &&File| {
            f.deleted_at.is_none() && paper(&f.kind) && f.qso_id.is_some_and(|q| on.contains(&q))
        };
        let next = files
            .iter()
            .filter(holds)
            .find(|f| f.id == file_id)
            .or_else(|| files.iter().find(holds));
        match next {
            Some(f) => {
                cx.c().execute(
                    "UPDATE qsl_receipts SET file_id = ?, qso_id = ? WHERE card_id = ?",
                    params![f.id, f.qso_id, card],
                )?;
            }
            None => unreceive(cx, w, card)?,
        }
    }
    Ok(())
}

fn contact_brief(w: &World, id: i64) -> Option<Value> {
    let q = w.q(id)?;
    Some(
        json!({ "id": q.row.id, "ts": q.row.ts, "band": q.row.band, "mode": q.mode, "call": q.base }),
    )
}

/// The saved crop; Err when one is saved and cannot be read (it is left as it is until he saves another).
fn crop_of(saved: &str) -> Result<Value, ()> {
    if saved.is_empty() {
        return Ok(Value::Null);
    }
    match w1giv_core::jsutil::from_js::<Value>(saved) {
        Ok(v) if ["x", "y", "w", "h"].iter().all(|k| v[*k].is_number()) => Ok(v),
        _ => Err(()),
    }
}

pub fn json_of(w: &World, f: &File) -> Value {
    let crop = crop_of(&f.crop);
    // a picture whose contact was deleted waits to be matched again
    let q = f.qso_id.and_then(|id| w.q(id));
    let candidates: Vec<Value> = if q.is_none() && !f.call.is_empty() {
        w.contacts(&f.call, false)
            .iter()
            .take(12)
            .filter_map(|q| contact_brief(w, q.row.id))
            .collect()
    } else {
        vec![]
    };
    json!({
        "id": f.id.to_string(), "call": f.call, "kind": f.kind, "source": f.source, "mime": f.mime,
        "name": f.name, "note": f.note, "size": f.size, "uploadedAt": f.uploaded_at, "qsoId": q.map(|q| q.row.id),
        "contact": f.qso_id.and_then(|id| contact_brief(w, id)), "pairId": f.pair_id.map(|p| p.to_string()),
        "original": w.originals.contains(&f.id).then(|| format!("/api/qsl/desk/file/{}/original", f.id)),
        "rotate": f.rotate, "cropDamaged": crop.is_err(), "crop": crop.unwrap_or(Value::Null),
        "candidates": candidates, "legacy": false, "hasThumb": !f.thumb.is_empty(),
        "state": q.and_then(|q| q.state.clone()), "country": q.map(|q| q.entity.clone()),
        "year": q.map(|q| q.row.ts.chars().take(4).collect::<String>())
            .unwrap_or_else(|| f.uploaded_at.chars().take(4).collect()),
        "url": format!("/api/qsl/desk/file/{}/raw", f.id),
        "thumbUrl": format!("/api/qsl/desk/file/{}/{}", f.id, if f.thumb.is_empty() { "raw" } else { "thumb" }),
    })
}

/// The pictures the old page took (`qsl_scans`): paper, read only here.
fn legacy(cx: &Cx, w: &World) -> R<Vec<Value>> {
    if !db::has_table(cx.c(), "qsl_scans") {
        return Ok(vec![]);
    }
    let mut st = cx.c().prepare(
        "SELECT id, mime, call, note, uploaded_at, card_id FROM qsl_scans ORDER BY id DESC",
    )?;
    let rows: Vec<(i64, String, String, String, String, Option<i64>)> = st
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .filter_map(Result::ok)
        .collect();
    Ok(rows
        .into_iter()
        .map(|(id, mime, call, note, at, card)| {
            let q = card
                .and_then(|c| w.cards.iter().find(|x| x.id == c))
                .and_then(|c| w.q(c.qso_id));
            let url = format!("/api/qsl/scans/{id}/image");
            json!({
                "id": format!("scan-{id}"), "call": q.map(|q| q.base.clone()).unwrap_or(call), "kind": "front",
                "source": "", "mime": mime, "name": "", "note": note, "size": 0, "uploadedAt": at,
                "qsoId": q.map(|q| q.row.id), "contact": q.and_then(|q| contact_brief(w, q.row.id)),
                "pairId": null, "rotate": 0, "crop": null, "candidates": [], "legacy": true, "hasThumb": false,
                "state": q.and_then(|q| q.state.clone()), "country": q.map(|q| q.entity.clone()),
                "year": q.map(|q| q.row.ts.chars().take(4).collect::<String>()).unwrap_or_default(),
                "url": url, "thumbUrl": url,
            })
        })
        .collect())
}

pub struct Filter {
    pub q: String,
    pub kind: String,
    pub state: String,
    pub country: String,
    pub year: String,
}

pub fn list(cx: &Cx, f: &Filter) -> R<Reply> {
    let w = shared(cx)?;
    let files = all(cx)?;
    let mut out: Vec<Value> = files
        .iter()
        .filter(|x| x.deleted_at.is_none())
        .map(|x| json_of(&w, x))
        .collect();
    out.extend(legacy(cx, &w)?);
    let want = f.q.trim().to_uppercase();
    let has = |v: &Value, needle: &str| {
        v.as_str()
            .is_some_and(|s| s.to_uppercase().contains(needle))
    };
    let total = out.len();
    out.retain(|v| {
        (want.is_empty()
            || has(&v["call"], &want)
            || has(&v["name"], &want)
            || has(&v["country"], &want))
            && match f.kind.as_str() {
                "paper" => v["kind"] == "front" || v["kind"] == "back",
                "digital" => v["kind"] == "digital",
                "unmatched" => v["qsoId"].is_null() || v["kind"] == "unsorted",
                _ => true,
            }
            && (f.state.is_empty() || v["state"].as_str() == Some(f.state.as_str()))
            && (f.country.is_empty() || v["country"].as_str() == Some(f.country.as_str()))
            && (f.year.is_empty() || v["year"].as_str() == Some(f.year.as_str()))
    });
    let limit = cx.clock - UNDO_DAYS * 86_400_000;
    let deleted: Vec<Value> = files
        .iter()
        .filter(|x| {
            x.deleted_at
                .as_deref()
                .and_then(iso_ms)
                .is_some_and(|t| t > limit)
        })
        .map(|x| json_of(&w, x))
        .collect();
    let unmatched = files
        .iter()
        .filter(|x| {
            x.deleted_at.is_none()
                && (x.qso_id.is_none_or(|q| w.q(q).is_none()) || x.kind == "unsorted")
        })
        .count();
    Ok(ok(
        json!({ "files": out, "total": total, "deleted": deleted, "unmatched": unmatched }),
    ))
}

pub struct Upload {
    pub name: String,
    pub kind: String,
    pub source: String,
    pub call: String,
    pub pair: Option<i64>,
    pub qso: Option<i64>,
}

/// The contact a picture belongs to when there is no doubt: the card waiting with this station, else its only contact.
fn sure_contact(w: &World, call: &str) -> Option<i64> {
    let waiting = w
        .cards_of(call)
        .filter(|c| matches!(c.state(), "mailed" | "write" | "written" | "owed"))
        .max_by_key(|c| c.sent_at.clone())
        .map(|c| c.qso_id);
    waiting.or_else(|| match w.contacts(call, false).as_slice() {
        [one] => Some(one.row.id),
        _ => None,
    })
}

/// What can be done with an upload before the log is touched: checked, hashed and written under a passing name.
pub struct Ready {
    mime: &'static str,
    ext: &'static str,
    hash: String,
    size: i64,
    pub temp: PathBuf,
}

/// An upload cut off by the server stopping leaves its passing file behind.
pub fn sweep(data_dir: &std::path::Path) {
    let Ok(all) = std::fs::read_dir(data_dir.join("qsl-files")) else {
        return;
    };
    for e in all.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|t| t.as_secs() > 3600);
        if old && e.file_name().to_string_lossy().starts_with(".new-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn take(folder: &std::path::Path, bytes: &[u8]) -> Result<Ready, &'static str> {
    if bytes.len() > MAX_FILE {
        return Err("a file is 20 MB at most");
    }
    if heic(bytes) {
        return Err(
            "this is a HEIC picture and this browser could not turn it into JPEG: save it as JPEG and add that",
        );
    }
    let Some((mime, ext)) = sniff(bytes) else {
        return Err("that is not a JPEG, PNG, WebP or PDF file");
    };
    if bytes.len() < 100 {
        return Err("that file is too small to be a picture");
    }
    let hash: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = folder.join(format!(".new-{}-{n}", std::process::id()));
    if std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&temp, bytes))
        .is_err()
    {
        let _ = std::fs::remove_file(&temp);
        return Err("the file could not be saved: is the server's disk full?");
    }
    Ok(Ready {
        mime,
        ext,
        hash,
        size: bytes.len() as i64,
        temp,
    })
}

pub fn upload(cx: &Cx, w: &mut World, u: &Upload, ready: &Ready) -> R<Done> {
    let Ready {
        mime,
        ext,
        hash,
        size,
        temp,
    } = ready;
    let same: Option<i64> = cx
        .c()
        .query_row(
            "SELECT id FROM qsl_files WHERE sha256 = ? AND deleted_at IS NULL",
            [hash],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = same {
        return Ok(Done::Read(Box::new(move |cx| {
            let w = load(cx)?;
            let f = row(cx, id)?;
            Ok(ok(
                json!({ "file": f.map(|f| json_of(&w, &f)), "duplicate": true }),
            ))
        })));
    }
    let name: String = u
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(150)
        .collect();
    let g = guess(&name, &w.my_call);
    let digital_source = if u.source.is_empty() {
        g.source
    } else {
        &u.source
    };
    let kind = match u.kind.as_str() {
        "front" | "back" | "digital" => u.kind.clone(),
        "" if !g.source.is_empty() => "digital".into(),
        "" if !g.side.is_empty() => g.side.into(),
        // a name that says neither marks nothing until he says what it is
        "" => "unsorted".into(),
        _ => return bad("kind is front, back or digital"),
    };
    let source = if kind == "digital" {
        match digital_source {
            "email" | "eqsl" => digital_source.to_string(),
            _ => "other".into(),
        }
    } else {
        String::new()
    };
    let mut call = if u.call.is_empty() {
        g.calls
            .iter()
            .find(|c| w.by_base.contains_key(&crate::routes::lookup::home_call(c)))
            .or(g.calls.first())
            .map(|c| crate::routes::lookup::home_call(c))
            .unwrap_or_default()
    } else {
        call_of(Some(&Value::String(u.call.clone())))?
    };
    // the other side of the same card
    let now = iso(cx.clock);
    let recent = iso(cx.clock - 3_600_000);
    let opposite = match kind.as_str() {
        "front" => Some("back"),
        "back" => Some("front"),
        _ => None,
    };
    let partner: Option<File> = match (u.pair, opposite) {
        (Some(p), Some(_)) => row(cx, p)?
            .filter(|f| f.deleted_at.is_none() && f.pair_id.is_none() && f.kind != "digital"),
        (None, Some(side)) => {
            let open: Vec<File> = all(cx)?
                .into_iter()
                .filter(|f| {
                    f.deleted_at.is_none()
                        && f.pair_id.is_none()
                        && f.kind == side
                        && f.uploaded_at >= recent
                })
                .collect();
            let numbered = |stem: &str| {
                stem.split(' ')
                    .any(|w| w.bytes().all(|b| b.is_ascii_digit()))
            };
            // "front 2" goes with "back 2"; without numbers, the same station will do
            open.iter()
                .find(|f| !g.stem.is_empty() && guess(&f.name, &w.my_call).stem == g.stem)
                .or_else(|| {
                    open.iter().find(|f| {
                        !call.is_empty()
                            && f.call == call
                            && !numbered(&g.stem)
                            && !numbered(&guess(&f.name, &w.my_call).stem)
                    })
                })
                .cloned()
        }
        _ => None,
    };
    if call.is_empty()
        && let Some(p) = &partner
    {
        call = p.call.clone();
    }
    let qso = match u.qso {
        Some(q) => match w.q(q) {
            Some(found) => {
                call = found.base.clone();
                Some(q)
            }
            None => return bad("no such contact"),
        },
        None => partner
            .as_ref()
            .and_then(|p| p.qso_id)
            .or_else(|| sure_contact(w, &call)),
    };
    cx.c().execute(
        "INSERT INTO qsl_files (file, mime, kind, source, call, qso_id, name, size, sha256, uploaded_at) VALUES ('', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![mime, kind, source, call, qso, name, size, hash, now],
    )?;
    let id = cx.c().last_insert_rowid();
    let disk = format!("{id}.{ext}");
    let path = dir(cx).join(&disk);
    if std::fs::rename(temp, &path).is_err() {
        return bad("the file could not be saved: is the server's disk full?");
    }
    cx.written.borrow_mut().push(path);
    cx.c().execute(
        "UPDATE qsl_files SET file = ? WHERE id = ?",
        params![disk, id],
    )?;
    if let Some(p) = &partner {
        cx.c()
            .execute("UPDATE qsl_files SET pair_id = ? WHERE id = ?", [p.id, id])?;
        cx.c()
            .execute("UPDATE qsl_files SET pair_id = ? WHERE id = ?", [id, p.id])?;
        // the first side learns who and which contact from the second
        cx.c().execute(
            "UPDATE qsl_files SET call = CASE WHEN call = '' THEN ? ELSE call END, qso_id = COALESCE(qso_id, ?) WHERE id = ?",
            params![call, qso, p.id],
        )?;
    }
    let mut cleared = false;
    let mut received = false;
    if paper(&kind)
        && let Some(q) = qso
    {
        cleared = arrived(cx, w, q, None, false, Some(id))?.1;
        received = true;
    }
    Ok(Done::Read(Box::new(move |cx| {
        let w = load(cx)?;
        let f = row(cx, id)?;
        Ok(ok(json!({
            "file": f.map(|f| json_of(&w, &f)), "duplicate": false, "received": received, "markCleared": cleared,
        })))
    })))
}

pub fn edit(cx: &Cx, w: &mut World, id: i64, b: &Body) -> R<Done> {
    let Some(mut f) = row(cx, id)?.filter(|f| f.deleted_at.is_none()) else {
        return bad("no such file");
    };
    let before = (f.qso_id, f.kind.clone());
    if let Some(k) = b.get("kind").and_then(Value::as_str) {
        match k {
            "front" | "back" => f.source = String::new(),
            "digital" if f.source.is_empty() => f.source = "other".into(),
            "digital" => {}
            _ => return bad("kind is front, back or digital"),
        }
        f.kind = k.into();
    }
    if let Some(s) = b.get("source").and_then(Value::as_str) {
        match s {
            "email" | "eqsl" | "other" if f.kind == "digital" => f.source = s.into(),
            _ => return bad("source is email, eqsl or other, for an electronic card"),
        }
    }
    if let Some(c) = b.get("call") {
        let text = c.as_str().unwrap_or("").trim();
        let call = if text.is_empty() {
            String::new()
        } else {
            call_of(Some(c))?
        };
        if call != f.call {
            f.call = call;
            f.qso_id = None;
        }
    }
    match b.get("qsoId") {
        Some(Value::Null) => f.qso_id = None,
        Some(v) => {
            let Some(q) = v.as_i64().and_then(|n| w.q(n)) else {
                return bad("no such contact");
            };
            f.qso_id = Some(q.row.id);
            f.call = q.base.clone();
        }
        None => {}
    }
    if let Some(r) = b.get("rotate") {
        match r.as_i64() {
            Some(n @ (0 | 90 | 180 | 270)) => f.rotate = n,
            _ => return bad("rotate is 0, 90, 180 or 270"),
        }
    }
    if let Some(c) = b.get("crop") {
        if c.is_null() {
            f.crop = String::new();
        } else {
            let n = |k: &str| {
                c.get(k)
                    .and_then(Value::as_f64)
                    .filter(|n| (0.0..=1.0).contains(n))
            };
            let (Some(x), Some(y), Some(width), Some(height)) = (n("x"), n("y"), n("w"), n("h"))
            else {
                return bad("crop is x, y, w and h, each from 0 to 1");
            };
            if width < 0.05 || height < 0.05 || x + width > 1.0001 || y + height > 1.0001 {
                return bad("that crop is outside the picture");
            }
            f.crop = json!({ "x": x, "y": y, "w": width, "h": height }).to_string();
        }
    }
    if let Some(n) = b.get("note").and_then(Value::as_str) {
        f.note = n.chars().filter(|c| *c != '\0').take(300).collect();
    }
    if b.get("pairId").is_some_and(Value::is_null) {
        cx.c().execute(
            "UPDATE qsl_files SET pair_id = NULL WHERE id = ? OR pair_id = ?",
            [id, id],
        )?;
        f.pair_id = None;
    } else if let Some(p) = b
        .get("pairId")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
    {
        let other =
            row(cx, p)?.filter(|o| o.deleted_at.is_none() && o.pair_id.is_none() && o.id != id);
        if other.is_none() || f.pair_id.is_some() {
            return bad("those two cannot be paired");
        }
        cx.c()
            .execute("UPDATE qsl_files SET pair_id = ? WHERE id = ?", [id, p])?;
        f.pair_id = Some(p);
    }
    cx.c().execute(
        "UPDATE qsl_files SET kind = ?, source = ?, call = ?, qso_id = ?, pair_id = ?, rotate = ?, crop = ?, note = ? WHERE id = ?",
        params![f.kind, f.source, f.call, f.qso_id, f.pair_id, f.rotate, f.crop, f.note, id],
    )?;
    // the other side goes with it: when it has no contact of its own, or was on the same one
    if let Some(p) = f.pair_id
        && before.0 != f.qso_id
    {
        cx.c().execute(
            "UPDATE qsl_files SET qso_id = ?1, call = ?2 WHERE id = ?3 AND (qso_id IS NULL OR qso_id IS ?4)",
            params![f.qso_id, f.call, p, before.0],
        )?;
        recheck(cx, w, p)?;
    }
    recheck(cx, w, id)?;
    let date = match b.get("rcvdAt").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Some(when(cx, b.get("rcvdAt"))?),
        _ => None,
    };
    let (mut cleared, mut received) = (false, false);
    let newly = f.qso_id.is_some() && paper(&f.kind) && (before.0 != f.qso_id || !paper(&before.1));
    if let Some(q) = f
        .qso_id
        .filter(|_| paper(&f.kind) && (newly || date.is_some()))
    {
        cleared = arrived(cx, w, q, date.as_deref(), false, Some(id))?.1;
        received = true;
    }
    Ok(Done::Read(Box::new(move |cx| {
        let w = load(cx)?;
        let f = row(cx, id)?;
        Ok(ok(
            json!({ "file": f.map(|f| json_of(&w, &f)), "received": received, "markCleared": cleared }),
        ))
    })))
}

/// The HEIC the browser turned into the picture stored: kept beside it, as it came.
pub fn original(cx: &Cx, id: i64, bytes: &[u8]) -> R<Reply> {
    let Some(f) = row(cx, id)? else {
        return bad("no such file");
    };
    if bytes.len() > MAX_FILE || !heic(bytes) {
        return bad("an original is a HEIC picture of 20 MB at most");
    }
    let path = dir(cx).join(format!("{}.heic", f.id));
    if !path.exists()
        && std::fs::create_dir_all(dir(cx))
            .and_then(|()| std::fs::write(&path, bytes))
            .is_err()
    {
        return bad("the original could not be saved: is the server's disk full?");
    }
    Ok(ok(json!({ "id": id.to_string() })))
}

/// The browser's small copy of a picture.
pub fn thumb(cx: &Cx, id: i64, bytes: &[u8]) -> R<Reply> {
    let Some(f) = row(cx, id)? else {
        return bad("no such file");
    };
    if bytes.len() > 500_000 || sniff(bytes).is_none_or(|t| t.0 != "image/jpeg") {
        return bad("a thumbnail is a small JPEG");
    }
    let disk = format!("{}.thumb.jpg", f.id);
    let path = dir(cx).join(&disk);
    if std::fs::create_dir_all(dir(cx))
        .and_then(|()| std::fs::write(&path, bytes))
        .is_err()
    {
        return bad("the thumbnail could not be saved");
    }
    cx.c().execute(
        "UPDATE qsl_files SET thumb = ? WHERE id = ?",
        params![disk, id],
    )?;
    Ok(ok(json!({ "id": id.to_string() })))
}

pub fn delete(cx: &Cx, w: &mut World, id: i64) -> R<Reply> {
    let changed = cx.c().execute(
        "UPDATE qsl_files SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL",
        params![iso(cx.clock), id],
    )?;
    if changed == 0 {
        return bad("no such file");
    }
    cx.c().execute(
        "UPDATE qsl_files SET pair_id = NULL WHERE pair_id = ?",
        [id],
    )?;
    // the date he may have set goes with the picture, for undo
    let card = w
        .receipts
        .iter()
        .find_map(|(card, _)| {
            let stood = cx.c().query_row(
                "SELECT 1 FROM qsl_receipts WHERE card_id = ? AND file_id = ?",
                [*card, id],
                |_| Ok(()),
            );
            stood.is_ok().then_some(*card)
        })
        .and_then(|card| w.cards.iter().find(|c| c.id == card))
        .or_else(|| {
            let q = row(cx, id).ok()??.qso_id?;
            w.card_of.get(&q).map(|i| &w.cards[*i])
        });
    cx.c().execute(
        "UPDATE qsl_files SET rcvd_before = ? WHERE id = ?",
        params![card.and_then(|c| c.rcvd_at.clone()), id],
    )?;
    recheck(cx, w, id)?;
    Ok(ok(json!({ "deleted": id.to_string() })))
}

pub fn restore(cx: &Cx, w: &mut World, id: i64) -> R<Reply> {
    let Some(f) = row(cx, id)? else {
        return bad("no such file");
    };
    let limit = cx.clock - UNDO_DAYS * 86_400_000;
    match f.deleted_at.as_deref().and_then(iso_ms) {
        Some(t) if t > limit => {}
        Some(_) => return bad("that was deleted more than 30 days ago"),
        None => return bad("that file is not deleted"),
    }
    cx.c()
        .execute("UPDATE qsl_files SET deleted_at = NULL WHERE id = ?", [id])?;
    if let Some(p) = f.pair_id {
        cx.c().execute("UPDATE qsl_files SET pair_id = ? WHERE id = ? AND pair_id IS NULL AND deleted_at IS NULL", [id, p])?;
    }
    // the picture is back, and so is what it said: a date the card has is never written over, else the one it had
    // when the picture went, else the day it was added
    if paper(&f.kind)
        && let Some(q) = f.qso_id.filter(|q| w.q(*q).is_some())
    {
        let has = w
            .card_of
            .get(&q)
            .is_some_and(|i| w.cards[*i].rcvd_at.is_some());
        let when = (!has).then(|| {
            f.rcvd_before
                .clone()
                .unwrap_or_else(|| his_day(cx, &f.uploaded_at))
        });
        arrived(cx, w, q, when.as_deref(), false, Some(id))?;
    }
    Ok(ok(json!({ "restored": id.to_string() })))
}

/// The file itself (or its thumbnail), never run by the browser as a page of this site.
pub fn serve(cx: &Cx, id: i64, tail: &str) -> R<Reply> {
    let small = tail == "/thumb";
    let gone = |m: &str| Ok(Reply::json(404, &json!({ "error": m })));
    let Some(f) = row(cx, id)? else {
        return gone("no such file");
    };
    let (disk, mime) = if tail == "/original" {
        (format!("{}.heic", f.id), "image/heic".to_string())
    } else if small && !f.thumb.is_empty() {
        (f.thumb.clone(), "image/jpeg".to_string())
    } else {
        (f.file.clone(), f.mime.clone())
    };
    // the name on disk is made here; a row that says otherwise is damaged
    if disk.is_empty()
        || !disk.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
        || disk.starts_with('.')
    {
        return gone("scan file missing");
    }
    let Ok(body) = std::fs::read(dir(cx).join(&disk)) else {
        return gone("scan file missing");
    };
    let download = match mime.as_str() {
        "application/pdf" => Some("pdf"),
        "image/heic" => Some("heic"),
        _ => None,
    };
    let mime = match mime.as_str() {
        "image/jpeg" | "image/png" | "image/webp" | "image/heic" | "application/pdf" => mime,
        _ => "application/octet-stream".into(),
    };
    let mut headers: Vec<(String, String)> = vec![
        ("cache-control".into(), "private, max-age=86400".into()),
        (
            "content-security-policy".into(),
            "default-src 'none'; sandbox".into(),
        ),
    ];
    if let Some(ext) = download {
        headers.push((
            "content-disposition".into(),
            format!("attachment; filename=\"qsl-{}.{ext}\"", f.id),
        ));
    }
    Ok(Reply {
        status: 200,
        headers,
        content_type: mime,
        body,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_old_passing_files_are_swept() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("qsl-files");
        std::fs::create_dir_all(&folder).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for (name, aged) in [(".new-1-1", true), (".new-1-2", false), ("7.jpg", true)] {
            let f = std::fs::File::create(folder.join(name)).unwrap();
            if aged {
                f.set_modified(old).unwrap();
            }
        }
        super::sweep(d.path());
        let mut left: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left, [".new-1-2", "7.jpg"]);
    }
}
