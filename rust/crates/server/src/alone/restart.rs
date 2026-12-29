//! POST /api/restart when this server runs alone: the process ends as a stopped container ends it, and Docker starts it
//! again. Only where something does (`W1GIV_SUPERVISED=1`), and only while the station is idle.

use crate::respond::{Asked, Reply, finish};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Response};
use serde_json::{Value, json};
use std::sync::Arc;

pub async fn answer(app: &Arc<AppState>, headers: &HeaderMap) -> Response<Body> {
    let asked = Asked::from_parts(&Method::POST, headers);
    let reply = |status, v: Value| finish(&asked, Reply::json(status, &v));
    if app.settings.var("W1GIV_SUPERVISED") != Some("1") {
        return reply(
            409,
            json!({ "error": "this server is not run under a supervisor that would start it again: restart it yourself" }),
        );
    }
    let a = app.clone();
    // what has the radio now, then the same question the station app's update asks
    let why = tokio::task::spawn_blocking(move || {
        if let Some(why) = crate::app::on_air(&a) {
            return Some(why);
        }
        let idle = crate::radio::station::idle(&a);
        (idle["idle"] != Value::Bool(true)).then(|| {
            idle["reason"]
                .as_str()
                .unwrap_or("the station is in use")
                .to_string()
        })
    })
    .await
    // what cannot be read counts as busy
    .unwrap_or_else(|_| Some("the station could not be looked at".into()));
    if let Some(why) = why {
        return reply(
            409,
            json!({ "error": format!("not now: {why}. Try again when the station is idle.") }),
        );
    }
    tokio::spawn(async {
        // the answer goes out first
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
    });
    reply(200, json!({ "restarting": true }))
}
