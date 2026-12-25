//! GET /api/status: per-station counts, certificate state, last sync, recent events. The certificates come from the
//! `tqsl-crq list` helper like the TypeScript server asks it; when the helper cannot be run, its error text (Node's own
//! wording) is the TypeScript server's to give, so that request is passed on.

use crate::db;
use crate::respond::Reply;
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

/// `listCertificates`: one line a certificate, tab separated, `call\tkey=value...`.
async fn certificates(app: &AppState) -> Option<Value> {
    std::fs::create_dir_all(app.tqsl_dir()).ok()?;
    let mut cmd = tokio::process::Command::new(app.tqsl_helper());
    cmd.arg("list").env_clear().env("TQSLDIR", app.tqsl_dir());
    if let Some(p) = app.settings.var("PATH") {
        cmd.env("PATH", p);
    }
    cmd.env("HOME", app.settings.var("HOME").unwrap_or("/tmp"));
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut out = String::new();
    let mut so = child.stdout.take()?;
    let res = tokio::time::timeout(Duration::from_secs(600), async {
        so.read_to_string(&mut out).await.ok()?;
        child.wait().await.ok()
    })
    .await
    .ok()??;
    if !res.success() {
        return None;
    }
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
    Some(Value::Array(list))
}

pub async fn status(app: &Arc<AppState>) -> Option<Reply> {
    let certs = certificates(app).await?;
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
