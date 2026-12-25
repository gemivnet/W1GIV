//! The routes this server answers itself. A route that is not here (or that cannot be answered exactly as the
//! TypeScript server would, see each) goes to the TypeScript server through the proxy.

pub(crate) mod awards;
mod basic;
pub mod contest;
pub(crate) mod contests;
pub mod digital;
mod feature;
pub mod lookup;
mod nets;
mod otherlogs;
mod part97;
pub mod perf;
pub mod qsl;
mod qsos;
pub mod reminders;
pub mod rigs;
mod sats;
mod services;
pub mod setup;
pub(crate) mod spots;
mod status;
pub mod vna;
pub mod write;

use crate::respond::Reply;
use crate::state::AppState;
use axum::http::Method;
use std::sync::Arc;

/// What a request is, for routing.
pub struct Req {
    pub method: Method,
    pub path: String,
    pub query: Vec<(String, String)>,
}

/// Some answer, or None to pass the request on.
pub async fn native(app: &Arc<AppState>, req: &Req) -> Option<Reply> {
    // GET (HEAD is served as GET) only: nothing here changes anything (the routes that change the log are `write`)
    if req.method != Method::GET && req.method != Method::HEAD {
        return None;
    }
    let p = req.path.as_str();
    if write::is_read(req) {
        return write::read(app, req).await;
    }
    if rigs::is_read(&req.method, p) {
        return rigs::read(app, req).await;
    }
    if digital::is_read(p) {
        return digital::read(app, req).await;
    }
    if vna::is_read_path(p) {
        return vna::read(app, req).await;
    }
    if qsl::is_read(p) {
        return qsl::route_read(app, req).await;
    }
    if contest::is_read(p) || contest::is_band_map(app, p) {
        return contest::route_read(app, req).await;
    }
    match p {
        p if setup::is_path(p) => setup::read(app, req).await,
        "/healthz" => basic::healthz(app).await,
        "/api/version" => basic::version(app).await,
        "/licenses" | "/licenses/w1giv" => basic::licenses(app, p),
        "/api/stations" => basic::stations(app).await,
        "/api/facets" => basic::facets(app).await,
        "/api/status" => status::status(app).await,
        "/api/contests" => contests::contests(app).await,
        p if reminders::is_path(p) => reminders::read(app, req).await,
        p if perf::is_path(app, p) => perf::read(app, req).await,
        p if sats::is_path(app, p) => sats::sats(app, req).await,
        "/api/nets/directory"
        | "/api/nets/mine"
        | "/api/nets/checkins"
        | "/api/hamfests"
        | "/api/nets/next"
        | "/api/nets/calendar" => nets::nets(app, req).await,
        p if p.starts_with("/api/lookup/") => lookup::lookup_route(app, req).await,
        "/api/solar" if crate::owns::owns(app, "solar") => {
            let a = app.clone();
            tokio::task::spawn_blocking(move || crate::solar::route(&a))
                .await
                .ok()
        }
        p if spots::is_path(app, p) => spots::read(app, req).await,
        "/api/qrz" | "/api/clublog" | "/api/hamqth" | "/api/wrl" => services::status(app, p).await,
        "/api/awards"
        | "/api/awards/detail"
        | "/api/awards/place"
        | "/api/awards/missing"
        | "/api/grids"
        | "/api/maps" => awards::awards_routes(app, req).await,
        "/api/dxcc" => awards::dxcc(app, req).await,
        "/api/part97" | "/api/part97/search" => part97::part97(app, req).await,
        "/api/qsos" | "/api/qsos.adi" => qsos::list(app, req).await,
        _ => {
            if p.starts_with("/api/dxcc/") && p.len() > 10 {
                return awards::dxcc(app, req).await;
            }
            if p.starts_with("/api/part97/section/") && p.len() > 20 && !p[20..].contains('/') {
                return part97::part97(app, req).await;
            }
            let id = p.strip_prefix("/api/qsos/")?;
            if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            qsos::one(app, id.parse().ok()?).await
        }
    }
}

/// Whether a request is one of the routes above (so the guard runs before it).
pub fn is_native_path(app: &AppState, req: &Req) -> bool {
    if req.method != Method::GET && req.method != Method::HEAD {
        return false;
    }
    let p = req.path.as_str();
    if write::is_read(req) {
        return true;
    }
    // (the labels are answered in app.rs, before `native`)
    if qsl::is_read(p)
        || p == "/api/qsl/labels"
        || (contest::is_read(p) || contest::is_band_map(app, p))
    {
        return true;
    }
    if digital::is_read(p) || vna::is_read_path(p) || rigs::is_read(&req.method, p) {
        return true;
    }
    if (p == "/api/solar" && crate::owns::owns(app, "solar"))
        || nets::is_path(p)
        || p.starts_with("/api/lookup/")
        || reminders::is_path(p)
        || perf::is_path(app, p)
        || sats::is_path(app, p)
        || spots::is_path(app, p)
        || setup::is_path(p)
    {
        return true;
    }
    matches!(
        p,
        "/healthz"
            | "/api/version"
            | "/licenses"
            | "/licenses/w1giv"
            | "/api/stations"
            | "/api/facets"
            | "/api/status"
            | "/api/contests"
            | "/api/qrz"
            | "/api/clublog"
            | "/api/hamqth"
            | "/api/wrl"
            | "/api/awards"
            | "/api/awards/detail"
            | "/api/awards/place"
            | "/api/awards/missing"
            | "/api/grids"
            | "/api/maps"
            | "/api/dxcc"
            | "/api/part97"
            | "/api/part97/search"
            | "/api/qsos"
            | "/api/qsos.adi"
    ) || (p.starts_with("/api/dxcc/") && p.len() > 10)
        || (p.starts_with("/api/part97/section/") && p.len() > 20 && !p[20..].contains('/'))
        || p.strip_prefix("/api/qsos/")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
}

/// A path this server may match exactly: no dot segments, no encoding, no doubled slash (the URL parser of the
/// TypeScript server would have cleaned those up first, so they go there).
pub fn plain_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && !path.contains('%')
        && !path.contains('\\')
        && !path.split('/').any(|s| s == "." || s == "..")
}
