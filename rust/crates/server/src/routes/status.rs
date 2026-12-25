//! GET /api/status: per-station counts, certificate state, last sync, recent events. The certificates come from the
//! `tqsl-crq list` helper like the TypeScript server asks it, with the same words when it fails.

use crate::db;
use crate::respond::Reply;
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

/// `listCertificates`: one line a certificate, tab separated, `call\tkey=value...`.
/// None: nothing to say (the folder cannot be made, or the helper did not answer in ten minutes). Err: the words
/// TypeScript's `listCertificates` throws.
pub(super) async fn certificates(app: &AppState) -> Option<Result<Value, String>> {
    std::fs::create_dir_all(app.tqsl_dir()).ok()?;
    let helper = app.tqsl_helper();
    let mut cmd = tokio::process::Command::new(&helper);
    cmd.arg("list").env_clear().env("TQSLDIR", app.tqsl_dir());
    if let Some(p) = app.settings.var("PATH") {
        cmd.env("PATH", p);
    }
    cmd.env("HOME", app.settings.var("HOME").unwrap_or("/tmp"));
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let code = match e.kind() {
                std::io::ErrorKind::NotFound => "ENOENT",
                std::io::ErrorKind::PermissionDenied => "EACCES",
                _ => return None,
            };
            return Some(Err(format!("{helper}: spawn {helper} {code}")));
        }
    };
    let res = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !res.status.success() {
        let err = String::from_utf8_lossy(&res.stderr);
        return Some(Err(format!(
            "tqsl-crq list failed: {}",
            w1giv_core::jsutil::trim(&err)
        )));
    }
    let out = String::from_utf8_lossy(&res.stdout);
    let mut list = vec![];
    for line in out.split('\n').filter(|l| !l.is_empty()) {
        let mut parts = line.split('\t');
        let call = parts.next().unwrap_or("");
        let kv: Vec<(String, Option<String>)> = parts
            .map(|p| {
                // `p.split('=', 2)`: the first two pieces only
                let mut it = p.split('=');
                (
                    it.next().unwrap_or("").to_string(),
                    it.next().map(String::from),
                )
            })
            .collect();
        let get = |k: &str| {
            kv.iter()
                .rev()
                .find(|(n, _)| n == k)
                .and_then(|(_, v)| v.clone())
        };
        let mut m = Map::new();
        m.insert("call".into(), json!(call));
        m.insert(
            "dxcc".into(),
            serde_json::to_value(w1giv_core::jsutil::Num(
                get("dxcc")
                    .map(|v| w1giv_core::jsutil::number(&v))
                    .unwrap_or(f64::NAN),
            ))
            .ok()?,
        );
        m.insert(
            "status".into(),
            json!(get("status").unwrap_or_else(|| "?".into())),
        );
        for (k, key) in [
            ("serial", "serial"),
            ("qsoFrom", "qso_from"),
            ("qsoTo", "qso_to"),
            ("expires", "expires"),
        ] {
            if let Some(v) = get(key) {
                m.insert(k.into(), json!(v));
            }
        }
        list.push(Value::Object(m));
    }
    Some(Ok(Value::Array(list)))
}

pub async fn status(app: &Arc<AppState>) -> Option<Reply> {
    let certs = match certificates(app).await? {
        Ok(list) => list,
        Err(e) => json!({ "error": e }),
    };
    let a = app.clone();
    tokio::task::spawn_blocking(move || -> Option<Reply> {
        let stations = a.stations()?;
        let c = a.db.ready()?;
        let mut rows = vec![];
        for s in db::summary(&c).ok()? {
            let id = s.get("station").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mut m = s.as_object()?.clone();
            let name = stations.iter().find(|x| x.id == id).map(|x| x.name.clone()).unwrap_or(id);
            m.insert("name".into(), json!(name));
            rows.push(Value::Object(m));
        }
        let state = |k: &str| db::get_state(&c, k).map(Value::String).unwrap_or(Value::Null);
        let last_sync = match db::get_state(&c, "sync.last") {
            Some(t) if !t.is_empty() => serde_json::from_str::<Value>(&t).ok()?,
            _ => Value::Null,
        };
        let last_upload = c
            .query_row("SELECT at, ok, summary FROM events WHERE kind = 'upload' ORDER BY id DESC LIMIT 1", [], |r| {
                Ok(json!({ "at": r.get_ref(0).map(db::text)?, "ok": r.get::<_, Option<i64>>(1)? == Some(1), "summary": r.get_ref(2).map(db::text)? }))
            })
            .ok()
            .unwrap_or(Value::Null);
        let retry = match db::get_state(&c, "sync.retry") {
            Some(t) if !t.is_empty() => serde_json::from_str::<Value>(&t).ok()?,
            _ => Value::Null,
        };
        let body = json!({
            "stations": rows,
            "certificates": certs,
            "watermarks": { "qsos": state("lotw.qsos.since"), "qsls": state("lotw.qsls.since") },
            "lastSync": last_sync,
            "lastUpload": last_upload,
            "retry": retry,
            "events": db::events(&c, 20).ok()?,
        });
        Some(Reply::json(200, &body))
    })
    .await
    .ok()?
}
