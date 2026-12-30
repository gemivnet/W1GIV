//! The HTTP application: every request goes to a route of this server, or on to the TypeScript server.

use crate::guard::guard;
use crate::radio::station;
use crate::respond::{Asked, Reply, finish};
use crate::routes::{self, Req, plain_path};
use crate::state::AppState;
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{Method, Request, Version};
use axum::response::Response;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;

/// The router: one handler for everything, so the paths are matched the way the TypeScript server matches them.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new().fallback(handle).with_state(state)
}

/// Anything but a read is carried out in a task of its own: a client that leaves (the page reloaded, a tab closed)
/// does not stop it between a write and what follows the write (the upload kick, the notices).
async fn handle(
    State(app): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request<Body>,
) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD) {
        return answer(app, peer, req).await;
    }
    let asked = Asked::from_parts(req.method(), req.headers());
    match tokio::spawn(answer(app, peer, req)).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("a request stopped: {e}");
            finish(
                &asked,
                Reply::json(500, &json!({ "error": "the request stopped" })),
            )
        }
    }
}

/// The request with its path as a URL parser leaves it.
fn as_url(mut req: Request<Body>) -> Request<Body> {
    let Some(pq) = req.uri().path_and_query().map(|p| p.as_str()) else {
        return req;
    };
    if !pq.starts_with('/') || req.uri().scheme().is_some() || req.uri().authority().is_some() {
        return req;
    }
    let Ok(u) = url::Url::parse(&format!("http://local{pq}")) else {
        return req;
    };
    let clean = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    };
    if clean != pq
        && let Ok(uri) = clean.parse()
    {
        *req.uri_mut() = uri;
    }
    req
}

/// What has a transmitter now, as this server sees it.
pub(crate) fn on_air(app: &AppState) -> Option<String> {
    if let Some(job) = crate::radio::keying(app) {
        return Some(format!("{job} has the radio"));
    }
    app.radio
        .wsjtx()
        .and_then(|h| crate::radio::Hub::on_air(&*h))
        .map(str::to_string)
}

async fn answer(app: Arc<AppState>, peer: SocketAddr, req: Request<Body>) -> Response {
    // the path as `new URL` reads it (dot segments, backslashes): the TypeScript server routes by that
    let req = if app.only { as_url(req) } else { req };
    // no route reads more than this, here or in the server behind
    if req
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > routes::write::MAX_BODY as u64)
    {
        return crate::serving::too_big();
    }
    // a body that stops coming is given up on (`serving.rs`)
    let req = crate::serving::timed_body(&app, req);
    let path = req.uri().path().to_string();
    let url = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    // read here, not in the closure: the request itself cannot be held across a wait
    let asked = Asked::from_parts(req.method(), req.headers());
    let refuse =
        |status, error: &str| finish(&asked, Reply::json(status, &json!({ "error": error })));
    // a path only: no `*`, no authority (CONNECT), no whole address
    if req.method() == Method::CONNECT
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !url.starts_with('/')
    {
        return refuse(400, "bad address");
    }
    if req.version() == Version::HTTP_11 && !req.headers().contains_key("host") {
        return refuse(400, "no Host header");
    }
    // everything passed on reaches the TypeScript server from loopback, so its loopback rule is checked here
    if internal_path(&url) && !loopback(peer) {
        return refuse(403, "refused");
    }
    // the routes this server answers for the TypeScript server: the shared token instead of the guard
    let own = match path.as_str() {
        "/api/internal/owns" => true,
        "/api/internal/qrz-lookup" => crate::owns::configured(&app, "lookup"),
        "/api/internal/spots" => crate::owns::configured(&app, "spots"),
        // always answered here, held back or not: passed on, they would meet the browser guard and be lost
        "/api/internal/kick-uploads" | "/api/internal/run-sync" => app
            .settings
            .var("W1GIV_INTERNAL_TOKEN")
            .is_some_and(|t| !t.is_empty()),
        _ => false,
    };
    if own {
        return internal(&app, peer, req, &path).await;
    }
    // once for every other request, on the headers as they came: what is answered here and what is passed on
    if let Some((status, error)) = guard(req.method(), &url, req.headers(), &app.settings) {
        return refuse(status, &error);
    }
    // what only the station app sends needs its token once a computer is paired
    if req.method() == Method::POST && station::HELPER_PATHS.contains(&path.as_str()) {
        let auth = req.headers().get("authorization");
        let auth = auth.and_then(|v| v.to_str().ok()).map(str::to_string);
        let asking = app.clone();
        let refused = tokio::task::spawn_blocking(move || {
            station::helper_refused(&asking, auth.as_deref()).ok()
        });
        match refused.await.ok().flatten() {
            Some(false) => {}
            Some(true) => return refuse(401, station::NOT_PAIRED),
            None => return refuse(503, station::BUSY),
        }
    }
    // run by the supervisor, the image is healthy when both servers answer: this one is asked, so it passes on
    if path == "/healthz" && app.settings.var("W1GIV_HEALTH_NEEDS_TS") == Some("1") {
        return forward(&app, req).await;
    }
    // the TypeScript server restarts for new settings only when the station is idle; with the radio here it cannot
    // see the link to WSJT-X or our jobs, so this is asked here first
    if app.only && path == "/api/restart" && req.method() == Method::POST {
        return crate::alone::restart::answer(&app, req.headers()).await;
    }
    if path == "/api/restart"
        && req.method() == Method::POST
        && crate::owns::configured(&app, "radio")
        && let Some(why) = on_air(&app)
    {
        let error = format!("not now: {why}. Try again when the station is idle.");
        return refuse(409, &error);
    }
    if crate::owns::owns(&app, "sync") {
        if path == "/api/sync" && req.method() == Method::POST {
            return sync_route(&app, req).await;
        }
        if req.method() == Method::POST
            && crate::owns::owns(&app, "services")
            && let Some(service) = ["qrz", "clublog", "hamqth", "wrl"]
                .into_iter()
                .find(|s| path == format!("/api/{s}/sync"))
        {
            return services_route(&app, req, service).await;
        }
    }
    // the link to WSJT-X, when it is this server's: its Halt first of all
    if plain_path(&path)
        && crate::owns::configured(&app, "radio")
        && let Some(hub) = app.radio.wsjtx()
        && let Some(route) = crate::radio::hub_routes::route(req.method(), &path)
    {
        return crate::radio::hub_routes::serve(hub, req, route).await;
    }
    // SSTV and the station app's routes: they are the radio's side too
    if plain_path(&path)
        && crate::owns::configured(&app, "radio")
        && let Some(route) = crate::radio::sstv_routes::route(req.method(), &path)
    {
        return crate::radio::sstv_routes::serve(app, req, route).await;
    }
    // held back or not: Halt, Stop and unkeying stay here
    if plain_path(&path)
        && crate::owns::configured(&app, "radio")
        && let Some(route) = crate::radio::rig_routes::route(req.method(), &path)
    {
        return crate::radio::rig_routes::serve(app, req, route).await;
    }
    if plain_path(&path) && req.method() != Method::GET && req.method() != Method::HEAD {
        return write(&app, req, path).await;
    }
    if plain_path(&path) && routes::desk::is_path(&path) {
        let query: Vec<(String, String)> = req
            .uri()
            .query()
            .map(|q| {
                form_urlencoded::parse(q.as_bytes())
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let r = Req {
            method: req.method().clone(),
            path,
            query,
        };
        let asked = Asked::from_parts(req.method(), req.headers());
        return finish(&asked, routes::desk::get(&app, &r).await);
    }
    if plain_path(&path) || routes::encoded_path(&path) {
        let query: Vec<(String, String)> = req
            .uri()
            .query()
            .map(|q| {
                form_urlencoded::parse(q.as_bytes())
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let r = Req {
            method: req.method().clone(),
            path,
            query,
        };
        let asked = Asked::from_parts(req.method(), req.headers());
        // a route here
        if routes::is_native_path(&app, &r) {
            // the card labels go out as they are (no ETag, no compression)
            if let Some(res) = routes::qsl::labels(&app, &r).await {
                return res;
            }
            if let Some(reply) = routes::native(&app, &r).await {
                return finish(&asked, reply);
            }
        }
    }
    // the web app's files, when they are built here
    let asked = Asked::from_parts(req.method(), req.headers());
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str());
    if let Some(res) = crate::static_files::serve(&app, target, &asked).await {
        return res;
    }
    forward(&app, req).await
}

/// A request that may change the log (the guard has passed it): its body read (at most 20 MB, as the TypeScript server reads), then
/// answered here or passed on unchanged.
async fn write(app: &Arc<AppState>, req: Request<Body>, path: String) -> Response {
    let query: Vec<(String, String)> = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let r = Req {
        method: req.method().clone(),
        path,
        query,
    };
    if routes::rigs::is_write(&r) {
        return routes::rigs::serve_write(app, req, r).await;
    }
    let setup = routes::setup::is_write(app, &r);
    let digital = routes::digital::is_write(&r);
    let reminder = routes::reminders::is_write(&r);
    let perf = routes::perf::is_write(&r);
    let qsl = routes::qsl::is_write(&r);
    let contest = routes::contest::is_write(&r);
    let spot = routes::spots::is_write(app, &r);
    let nets = routes::nets::is_write(&r);
    // the profiles are the TypeScript server's, except when there is none
    let profile = app.only && crate::alone::profiles::is_write(&r.method, &r.path);
    let desk = routes::desk::is_write(&r);
    if !profile
        && !desk
        && !setup
        && !digital
        && !reminder
        && !perf
        && !qsl
        && !contest
        && !spot
        && !nets
        && !routes::write::is_write(&r)
    {
        return forward(app, req).await;
    }
    let asked = Asked::from_parts(req.method(), req.headers());
    let too_big = || {
        let mut res = finish(
            &asked,
            Reply::json(413, &json!({ "error": "body too large" })),
        );
        res.headers_mut()
            .insert("connection", "close".parse().unwrap());
        res
    };
    let declared = req
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > routes::write::MAX_BODY) {
        return too_big();
    }
    let ct = req
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    // as node reads a header: one byte, one character
    let p12: String = req
        .headers()
        .get("x-p12-password")
        .map(|v| v.as_bytes().iter().map(|b| char::from(*b)).collect())
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let (bytes, held) = match crate::serving::read_write_body(app, &parts.headers, body).await {
        Ok(x) => x,
        Err(refused) => return *refused,
    };
    // on its own task: a write that was accepted is carried out, and counted, though its sender goes away
    let a = app.clone();
    let written = tokio::spawn(async move {
        let app = &a;
        let out = if profile {
            crate::alone::profiles::write(app.clone(), r.method, r.path, ct, bytes.clone()).await
        } else if desk {
            routes::desk::route_write(app, &r, ct, bytes.clone().into()).await
        } else if spot {
            routes::spots::write(app, ct, bytes.clone()).await
        } else if digital {
            routes::digital::write(app, &r, ct, &bytes).await
        } else if qsl {
            routes::qsl::route_write(app, &r, ct, bytes.clone()).await
        } else if contest {
            routes::contest::route_write(app, &r, ct, bytes.clone()).await
        } else if setup {
            routes::setup::write(app, &r, ct, p12, bytes.clone()).await
        } else if nets {
            routes::nets::route_write(app, &r, ct, bytes.clone()).await
        } else if reminder {
            routes::reminders::write(app, &r, ct, bytes.clone()).await
        } else if perf {
            routes::perf::write(app, &r, ct.as_deref(), bytes.clone()).await
        } else {
            routes::write::write(app, &r, ct, bytes.clone()).await
        };
        (out, bytes, held)
    })
    .await;
    let Ok((out, bytes, _held)) = written else {
        return finish(
            &asked,
            Reply::json(
                500,
                &json!({ "error": "the request could not be carried out" }),
            ),
        );
    };
    match out {
        routes::write::Out::Reply(reply, kick) => {
            // the TypeScript server still owns the uploads: tell it, where its own routes call kickUploads
            if kick && reply.status == 200 && crate::owns::owns(app, "services") {
                crate::services::job::kick_uploads(app, None);
            } else if kick
                && reply.status == 200
                && let Some(token) = app
                    .settings
                    .var("W1GIV_INTERNAL_TOKEN")
                    .filter(|t| !t.is_empty())
            {
                app.proxy.kick_uploads(token).await;
            }
            finish(&asked, reply)
        }
        routes::write::Out::Forward => {
            forward(app, Request::from_parts(parts, Body::from(bytes))).await
        }
    }
}

/// To the TypeScript server. A certificate upload it installs itself keeps this server's inbox watcher out until it
/// has answered: on a task of its own, so a sender that goes away does not let the watcher in early; the proxy's time
/// limit ends it, and whatever ends it lets the watcher in again.
async fn forward(app: &Arc<AppState>, req: Request<Body>) -> Response {
    let upload = req.method() == Method::POST
        && req.uri().path_and_query().is_some_and(|p| {
            url::Url::parse(&format!("http://local{p}"))
                .is_ok_and(|u| u.path() == "/api/setup/certificate/upload")
        });
    if !upload {
        return app.proxy.forward(req).await;
    }
    let a = app.clone();
    tokio::spawn(async move {
        let _out = a.inbox.clone().lock_owned().await;
        a.proxy.forward(req).await
    })
    .await
    .unwrap_or_else(|_| {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = axum::http::StatusCode::BAD_GATEWAY;
        res
    })
}

/// The addresses `internalKickAllowed` of `src/server.ts` takes for this machine.
fn loopback(peer: SocketAddr) -> bool {
    match peer.ip() {
        std::net::IpAddr::V4(a) => a == std::net::Ipv4Addr::LOCALHOST,
        std::net::IpAddr::V6(a) => {
            a == std::net::Ipv6Addr::LOCALHOST
                || a.to_ipv4_mapped() == Some(std::net::Ipv4Addr::LOCALHOST)
        }
    }
}

/// Whether the TypeScript server would read this target as one of its internal routes: its path as `new URL` reads it
/// (dot segments resolved, `\` as `/`, tabs dropped), and with extra leading slashes dropped to be safe.
fn internal_path(path_and_query: &str) -> bool {
    url::Url::parse(&format!("http://local{path_and_query}")).is_ok_and(|u| {
        u.path()
            .trim_start_matches('/')
            .starts_with("api/internal/")
    })
}

/// The same test as `internalKickAllowed` of `src/server.ts`: loopback, and the shared token.
fn internal_allowed(app: &AppState, peer: SocketAddr, header: Option<&str>) -> bool {
    let Some(token) = app
        .settings
        .var("W1GIV_INTERNAL_TOKEN")
        .filter(|t| !t.is_empty())
    else {
        return false;
    };
    let Some(h) = header else { return false };
    let loop_ok = loopback(peer);
    let (a, b) = (h.as_bytes(), token.as_bytes());
    loop_ok && a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// What the TypeScript server calls here while this one owns the sync: a change that should start the uploads
/// (passed back to the TypeScript server, whose timers they are), a sync to run now, and who owns what.
async fn internal(
    app: &Arc<AppState>,
    peer: SocketAddr,
    req: Request<Body>,
    path: &str,
) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    let known = matches!(
        path,
        "/api/internal/kick-uploads"
            | "/api/internal/run-sync"
            | "/api/internal/owns"
            | "/api/internal/qrz-lookup"
            | "/api/internal/spots"
    );
    if !known {
        return app.proxy.forward(req).await;
    }
    let header = req
        .headers()
        .get("x-w1giv-internal")
        .and_then(|v| v.to_str().ok());
    if !internal_allowed(app, peer, header) {
        return finish(&asked, Reply::json(403, &json!({ "error": "refused" })));
    }
    match (req.method(), path) {
        (&Method::GET, "/api/internal/spots") if crate::owns::configured(app, "spots") => {
            let a = app.clone();
            let v = tokio::task::spawn_blocking(move || crate::spots::snapshot(&a)).await;
            finish(
                &asked,
                v.map_or_else(
                    |_| Reply::json(500, &json!({ "error": "no snapshot" })),
                    |v| Reply::json(200, &v),
                ),
            )
        }
        (&Method::GET, "/api/internal/owns") => finish(
            &asked,
            Reply::json(
                200,
                &json!({ "owns": crate::owns::owned_units(app.settings.var("W1GIV_RUST_OWNS")).unwrap_or_default() }),
            ),
        ),
        (&Method::POST, "/api/internal/kick-uploads") if crate::owns::owns(app, "services") => {
            // the timers are here: a change starts them
            let q: Vec<(String, String)> = req
                .uri()
                .query()
                .map(|q| {
                    form_urlencoded::parse(q.as_bytes())
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let delay = q
                .iter()
                .find(|(k, _)| k == "delay")
                .and_then(|(_, v)| v.trim().parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d >= 0.0)
                .map(|d| d as u64);
            if q.iter().any(|(k, v)| k == "only" && v == "clublog") {
                crate::services::job::kick_clublog(app, delay);
            } else {
                crate::services::job::kick_uploads(app, delay);
            }
            finish(&asked, Reply::json(200, &json!({ "ok": true })))
        }
        (&Method::POST, "/api/internal/kick-uploads") => {
            let pq = req
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or(path)
                .to_string();
            let token = app
                .settings
                .var("W1GIV_INTERNAL_TOKEN")
                .unwrap_or("")
                .to_string();
            if app.proxy.post_internal(&pq, &token).await {
                finish(&asked, Reply::json(200, &json!({ "ok": true })))
            } else {
                finish(
                    &asked,
                    Reply::json(503, &json!({ "error": "the uploads could not be started" })),
                )
            }
        }
        (&Method::POST, "/api/internal/qrz-lookup") if crate::owns::configured(app, "lookup") => {
            let call = req
                .uri()
                .query()
                .and_then(|q| {
                    form_urlencoded::parse(q.as_bytes())
                        .find(|(k, _)| k == "call")
                        .map(|(_, v)| v.into_owned())
                })
                .unwrap_or_default();
            let v = routes::lookup::internal_qrz(app, &call).await;
            finish(&asked, Reply::json(200, &v))
        }
        (&Method::POST, "/api/internal/run-sync") if crate::owns::configured(app, "sync") => {
            crate::lotw::schedule::queue_sync(app);
            finish(&asked, Reply::json(200, &json!({ "ok": true })))
        }
        (&Method::POST, "/api/internal/run-sync") => finish(
            &asked,
            Reply::json(
                503,
                &json!({ "error": "this server does not run the sync" }),
            ),
        ),
        _ => app.proxy.forward(req).await,
    }
}

/// POST /api/qrz/sync, /api/clublog/sync, /api/hamqth/sync, /api/wrl/sync.
async fn services_route(
    app: &Arc<AppState>,
    req: Request<Body>,
    service: &'static str,
) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    let query: Vec<(String, String)> = req
        .uri()
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let a = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(crate::services::job::start(&a, service, &query));
    });
    match rx.await {
        Ok((status, body)) => finish(&asked, Reply::json(status, &body)),
        Err(_) => finish(
            &asked,
            Reply::json(500, &json!({ "error": "the sync stopped" })),
        ),
    }
}

/// POST /api/sync: one sync now, LoTW's part (`upload=false` skips the upload).
async fn sync_route(app: &Arc<AppState>, req: Request<Body>) -> Response {
    let asked = Asked::from_parts(req.method(), req.headers());
    let upload = req
        .uri()
        .query()
        .and_then(|q| {
            form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "upload")
                .map(|(_, v)| v.into_owned())
        })
        .is_none_or(|v| v != "false");
    if crate::lotw::job::is_running(app) {
        return finish(
            &asked,
            Reply::json(409, &json!({ "error": "a sync is already running" })),
        );
    }
    let a = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let r = crate::lotw::job::run_sync(&a, Some(upload), crate::lotw::upload::By::Hand);
        crate::lotw::schedule::retry_waiting(&a, Some(&r));
        let _ = tx.send(r);
    });
    match rx.await {
        Ok(Ok(
            crate::lotw::job::Outcome::Done(v, _, _) | crate::lotw::job::Outcome::Lost(Ok(v)),
        )) => finish(&asked, Reply::json(200, &v)),
        Ok(Ok(crate::lotw::job::Outcome::Failed(e) | crate::lotw::job::Outcome::Lost(Err(e))))
        | Ok(Err(e)) => finish(&asked, Reply::json(500, &json!({ "error": e }))),
        Err(_) => finish(
            &asked,
            Reply::json(500, &json!({ "error": "the sync stopped" })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Options;
    use std::collections::HashMap;

    fn app(token: Option<&str>) -> Arc<AppState> {
        let mut env = HashMap::new();
        if let Some(t) = token {
            env.insert("W1GIV_INTERNAL_TOKEN".to_string(), t.to_string());
        }
        AppState::new(&Options {
            env,
            ts_url: "http://127.0.0.1:9".into(),
            app_root: std::env::temp_dir(),
        })
    }

    #[test]
    fn an_internal_path_is_seen_however_it_is_written() {
        for p in [
            "/api/internal/owns",
            "/api/x/../internal/owns?a=1",
            "/api/x/%2e%2E/internal/kick-uploads",
            "/api\\internal\\owns",
            "//api/internal/owns",
            "/./api/internal/sync-rest",
            "/a\tpi/internal/owns",
        ] {
            assert!(internal_path(p), "{p}");
        }
        for p in [
            "/api/internals",
            "/api/qsos",
            "/api/qsos?x=/api/internal/",
            "/",
        ] {
            assert!(!internal_path(p), "{p}");
        }
    }

    #[test]
    fn the_internal_guard_wants_loopback_and_the_token() {
        let a = app(Some("tok"));
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert!(internal_allowed(&a, at("127.0.0.1:5"), Some("tok")));
        assert!(internal_allowed(&a, at("[::1]:5"), Some("tok")));
        assert!(internal_allowed(
            &a,
            at("[::ffff:127.0.0.1]:5"),
            Some("tok")
        ));
        // not loopback, with the right token
        assert!(!internal_allowed(&a, at("192.0.2.7:5"), Some("tok")));
        assert!(!internal_allowed(&a, at("[2001:db8::1]:5"), Some("tok")));
        assert!(!internal_allowed(
            &a,
            at("[::ffff:192.0.2.7]:5"),
            Some("tok")
        ));
        // loopback, the wrong or no token
        assert!(!internal_allowed(&a, at("127.0.0.1:5"), Some("to")));
        assert!(!internal_allowed(&a, at("127.0.0.1:5"), Some("toK")));
        assert!(!internal_allowed(&a, at("127.0.0.1:5"), None));
        // no token configured: nothing is allowed, not even an empty header
        let none = app(None);
        assert!(!internal_allowed(&none, at("127.0.0.1:5"), Some("")));
        assert!(!internal_allowed(&none, at("127.0.0.1:5"), Some("tok")));
    }
}
