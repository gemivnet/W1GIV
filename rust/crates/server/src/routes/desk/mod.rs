//! The paper QSL card manager, `/api/qsl/desk/...`: its own routes, answered by this server alone (the TypeScript
//! server has no counterpart, so nothing here is ever passed on). The older `/api/qsl` routes are untouched.

mod actions;
pub mod data;
mod files;
mod lists;
mod settings;
mod sheet;
pub mod store;
pub mod worker;

use crate::respond::Reply;
use crate::routes::Req;
use crate::routes::feature::{Cx, Done, R, id_of, ok, read, write_planned};
use crate::routes::write::Out;
use crate::state::AppState;
use axum::body::Bytes;
use axum::http::Method;
use serde_json::{Value, json};
use std::sync::Arc;

pub const PREFIX: &str = "/api/qsl/desk/";

pub fn is_path(p: &str) -> bool {
    p.starts_with(PREFIX)
}

fn error(status: u16, m: &str) -> Reply {
    Reply::json(status, &json!({ "error": m }))
}

const NOT_READY: &str = "the log is not ready yet; try again in a moment";
const FAILED: &str = "the card manager could not read the log; see the server's log";

/// `file/<id><tail>` or `card/<id>`.
fn item<'a>(rest: &'a str, kind: &str) -> Option<(i64, &'a str)> {
    let r = rest.strip_prefix(kind)?.strip_prefix('/')?;
    let end = r.find('/').unwrap_or(r.len());
    Some((id_of(&r[..end])?, &r[end..]))
}

pub async fn get(app: &Arc<AppState>, req: &Req) -> Reply {
    let Some(rest) = req.path.strip_prefix(PREFIX).map(str::to_string) else {
        return error(404, "not found");
    };
    if !store::ensure(app).await {
        return error(503, NOT_READY);
    }
    app.qsl.open();
    let query = |k: &str| crate::db::query_get(&req.query, k).unwrap_or_default();
    let known = matches!(
        rest.as_str(),
        "overview"
            | "send"
            | "check"
            | "marks"
            | "station"
            | "cards"
            | "sheet"
            | "stats"
            | "awards"
            | "settings"
            | "files"
    ) || item(&rest, "file")
        .is_some_and(|(_, t)| matches!(t, "/raw" | "/thumb" | "/original"));
    if !known {
        return error(404, "not found");
    }
    let (call, ids) = (query("call"), query("ids"));
    let filter = files::Filter {
        q: query("q"),
        kind: query("kind"),
        state: query("state"),
        country: query("country"),
        year: query("year"),
    };
    let fetch = worker::status(app);
    let reply = read(app, move |cx| {
        answer(cx, &rest, &call, &ids, &filter, fetch)
    })
    .await;
    reply.unwrap_or_else(|| error(500, FAILED))
}

fn answer(
    cx: &Cx,
    rest: &str,
    call: &str,
    ids: &str,
    filter: &files::Filter,
    fetch: Value,
) -> R<Reply> {
    if let Some((id, tail)) = item(rest, "file") {
        return files::serve(cx, id, tail);
    }
    let cty = cx.app.cty(cx.c());
    Ok(match rest {
        "overview" => {
            let w = data::shared(cx)?;
            let s = settings::load(cx);
            let mut v = lists::overview(&w, &cty, &s);
            v["check"] = lists::check(&w, &cty).as_array().map_or(0, Vec::len).into();
            v["fetch"] = fetch;
            v["fetch"]["on"] = s.fetch.into();
            ok(v)
        }
        "send" => {
            let w = data::shared(cx)?;
            ok(lists::send(&w, &cty, &settings::load(cx)))
        }
        "check" => ok(lists::check(&*data::shared(cx)?, &cty)),
        "marks" => ok(lists::marks(&*data::shared(cx)?)),
        "station" => station(cx, call)?,
        "cards" => ok(lists::cards(&*data::shared(cx)?, &cty)),
        "sheet" => sheet::sheet(cx, ids)?,
        "stats" => ok(lists::stats(&*data::shared(cx)?)),
        "awards" => ok(lists::awards(&*data::shared(cx)?)),
        "settings" => {
            let mut v = settings::load(cx).json();
            v["fetching"] = fetch;
            ok(v)
        }
        _ => files::list(cx, filter)?,
    })
}

/// Everything about one station: the verdict with its evidence, contacts, cards both ways, pictures and history.
fn station(cx: &Cx, call: &str) -> R<Reply> {
    let base = actions::call_of(Some(&Value::String(call.into())))?;
    let w = data::shared(cx)?;
    let cty = cx.app.cty(cx.c());
    let s = w.station(&base, &cty);
    let contacts = w.contacts(&base, false);
    let chosen = lists::picks(&contacts, 3);
    let mut v = lists::row(&w, &s, &chosen, 0);
    v["mark"] = w.marks.get(&base).map_or(Value::Null, |m| {
        json!({ "mark": if m.yes { "yes" } else { "no" }, "reason": m.reason, "date": m.date.chars().take(10).collect::<String>() })
    });
    v["allContacts"] = Value::Array(contacts.iter().map(|q| lists::contact_json(q)).collect());
    v["cards"] = Value::Array(
        w.cards_of(&base)
            .map(|c| lists::card_json(&w, c, &cty))
            .collect(),
    );
    v["files"] = Value::Array(
        files::all(cx)?
            .iter()
            .filter(|f| f.deleted_at.is_none() && f.call == base)
            .map(|f| files::json_of(&w, f))
            .collect(),
    );
    let history: Vec<Value> = cx
        .c()
        .prepare("SELECT at, kind, words FROM qsl_history WHERE call = ? ORDER BY id DESC LIMIT 100")?
        .query_map([&base], |r| {
            Ok(json!({ "at": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "words": r.get::<_, String>(2)? }))
        })?
        .filter_map(Result::ok)
        .collect();
    v["history"] = Value::Array(history);
    Ok(ok(v))
}

pub fn sweep_uploads(data_dir: &std::path::Path) {
    files::sweep(data_dir);
}

pub fn is_write(req: &Req) -> bool {
    is_path(&req.path) && req.method != Method::GET && req.method != Method::HEAD
}

fn json_body(ct: Option<&str>, body: &[u8]) -> Option<actions::Body> {
    if body.is_empty() {
        return Some(actions::Body::new());
    }
    let json_type = ct
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json");
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) if json_type => Some(m),
        _ => None,
    }
}

pub async fn route_write(app: &Arc<AppState>, req: &Req, ct: Option<String>, body: Bytes) -> Out {
    let out = |r: Reply| Out::Reply(r, false);
    let Some(rest) = req.path.strip_prefix(PREFIX).map(str::to_string) else {
        return out(error(404, "not found"));
    };
    if !store::ensure(app).await {
        return out(error(503, NOT_READY));
    }
    app.qsl.open();
    let m = req.method.clone();
    let file = item(&rest, "file").map(|(id, t)| (id, t.to_string()));
    let card = item(&rest, "card").map(|(id, t)| (id, t.to_string()));
    let raw = (m == Method::POST && rest == "files")
        || (m == Method::PUT
            && file
                .as_ref()
                .is_some_and(|f| f.1 == "/thumb" || f.1 == "/original"));
    let known =
        raw || matches!(
            (m.as_str(), rest.as_str()),
            ("PUT", "mark" | "snooze" | "settings")
                | (
                    "POST",
                    "queue"
                        | "write"
                        | "mail"
                        | "unmail"
                        | "received"
                        | "not-received"
                        | "put-back"
                )
        ) || matches!((m.as_str(), &card), ("PUT" | "DELETE", Some((_, t))) if t.is_empty())
            || matches!((m.as_str(), &file), ("PUT" | "DELETE", Some((_, t))) if t.is_empty())
            || matches!((m.as_str(), &file), ("POST", Some((_, t))) if t == "/restore");
    if !known {
        return out(error(404, "not found"));
    }
    let b = if raw {
        actions::Body::new()
    } else {
        match json_body(ct.as_deref(), &body) {
            Some(b) => b,
            None => return out(error(400, "send a JSON object")),
        }
    };
    let q = |k: &str| crate::db::query_get(&req.query, k).unwrap_or_default();
    let upload = files::Upload {
        name: q("name"),
        kind: q("kind"),
        source: q("source"),
        call: q("call"),
        pair: q("pair").parse().ok(),
        qso: q("qso").parse().ok(),
    };
    // a picture is checked, hashed and written before the log is touched
    let ready = if m == Method::POST && rest == "files" {
        let folder = app.data_dir.join("qsl-files");
        let bytes = body.clone();
        match tokio::task::spawn_blocking(move || files::take(&folder, &bytes)).await {
            Ok(Ok(r)) => Some(Arc::new(r)),
            Ok(Err(why)) => return out(error(422, why)),
            Err(_) => return out(error(500, FAILED)),
        }
    } else {
        None
    };
    let temp = ready.as_ref().map(|r| r.temp.clone());
    let done = change(app, m, rest, b, card, file, upload, ready, body).await;
    if let Some(t) = temp {
        // taken away when the upload was not kept
        let _ = tokio::fs::remove_file(t).await;
    }
    match done {
        // there is nobody to pass it on to
        Out::Forward => out(error(500, FAILED)),
        other => other,
    }
}

/// Whether a change needs the whole log read, and the stations whose verdict it records.
fn wanted(m: &Method, rest: &str, card: bool, file: Option<&str>) -> bool {
    match (m.as_str(), rest) {
        ("PUT", "mark" | "snooze" | "settings") => false,
        _ => card || !matches!(file, Some("/thumb" | "/original")),
    }
}

fn subjects(w: &data::World, rest: &str, b: &actions::Body) -> Vec<String> {
    let call = |v: Option<&Value>| actions::call_of(v).ok();
    let of_qso = |id: i64| w.q(id).map(|q| q.base.clone());
    let of_card = |id: i64| {
        w.cards
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| of_qso(c.qso_id))
    };
    let list = |k: &str| {
        b.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let mut out: Vec<String> = match rest {
        "queue" => list("items")
            .iter()
            .filter_map(|i| call(i.get("call")))
            .chain(list("calls").iter().filter_map(|c| call(Some(c))))
            .take(500)
            .collect(),
        "mail" => list("ids")
            .iter()
            .filter_map(Value::as_i64)
            .take(500)
            .filter_map(of_card)
            .collect(),
        "write" => b
            .get("qsoId")
            .and_then(Value::as_i64)
            .and_then(of_qso)
            .or_else(|| call(b.get("call")))
            .into_iter()
            .collect(),
        _ => vec![],
    };
    out.dedup();
    out
}

#[allow(clippy::too_many_arguments)]
async fn change(
    app: &Arc<AppState>,
    m: Method,
    rest: String,
    b: actions::Body,
    card: Option<(i64, String)>,
    file: Option<(i64, String)>,
    upload: files::Upload,
    ready: Option<Arc<files::Ready>>,
    body: Bytes,
) -> Out {
    let needs = wanted(
        &m,
        &rest,
        card.is_some(),
        file.as_ref().map(|f| f.1.as_str()),
    );
    let (r2, b2) = (rest.clone(), b.clone());
    // one of these changes at a time: many at once would only make each other plan again until some gave up
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TURN.lock().await;
    write_planned(
        app,
        move |cx| {
            if !needs {
                return Ok(None);
            }
            let mut w = data::World::clone(&*data::shared(cx)?);
            let cty = cx.app.cty(cx.c());
            let who = subjects(&w, &r2, &b2);
            w.prepare(&who, &cty);
            Ok(Some(w))
        },
        data::stamp,
        move |cx, w| {
            let reply = |r: R<Reply>| r.map(Done::Reply);
            match (m.as_str(), rest.as_str(), &card, &file, w.as_mut()) {
                ("PUT", "mark", ..) => reply(actions::mark(cx, &b)),
                ("PUT", "snooze", ..) => reply(actions::snooze(cx, &b)),
                ("PUT", "settings", ..) => {
                    settings::save(cx, &b)?;
                    reply(Ok(ok(settings::load(cx).json())))
                }
                ("PUT", _, _, Some((id, t)), _) if t == "/thumb" => {
                    reply(files::thumb(cx, *id, &body))
                }
                ("PUT", _, _, Some((id, t)), _) if t == "/original" => {
                    reply(files::original(cx, *id, &body))
                }
                ("POST", "queue", _, _, Some(w)) => reply(actions::queue(cx, w, &b)),
                ("POST", "write", _, _, Some(w)) => reply(actions::write(cx, w, &b)),
                ("POST", "mail", _, _, Some(w)) => reply(actions::mail(cx, w, &b)),
                ("POST", "unmail", _, _, Some(w)) => reply(actions::unmail(cx, w, &b)),
                ("POST", "received", _, _, Some(w)) => actions::received(cx, w, &b),
                ("POST", "put-back", _, _, Some(w)) => actions::put_back(cx, w, &b),
                ("POST", "not-received", _, _, Some(w)) => actions::not_received(cx, w, &b),
                ("POST", "files", _, _, Some(w)) => match &ready {
                    Some(r) => files::upload(cx, w, &upload, r),
                    None => reply(Ok(error(404, "not found"))),
                },
                ("PUT", _, Some((id, _)), _, Some(w)) => actions::edit(cx, w, *id, &b),
                ("DELETE", _, Some((id, _)), _, Some(w)) => reply(actions::remove(cx, w, *id)),
                ("PUT", _, _, Some((id, _)), Some(w)) => files::edit(cx, w, *id, &b),
                ("DELETE", _, _, Some((id, _)), Some(w)) => reply(files::delete(cx, w, *id)),
                ("POST", _, _, Some((id, _)), Some(w)) => reply(files::restore(cx, w, *id)),
                _ => reply(Ok(error(404, "not found"))),
            }
        },
    )
    .await
}
