//! Reading what is missing about candidate stations, slowly and in the background: a lookup for a station never looked
//! up, and the QSL sentences of its QRZ page. One request every 3 seconds at most; a session or limit error stops it
//! until the next UTC day. The QRZ session is the one the lookup uses: pages are read only when this server holds it
//! (`W1GIV_RUST_OWNS` has `lookup`); lookups go to whichever server holds it. Off with the switch in the QSL settings
//! or `W1GIV_QSL_FETCH=off`. It begins once the card manager is in use.

use super::{data, store};
use crate::providers;
use crate::routes::feature::read_value;
use crate::routes::lookup::{is_callsign, lookup_value};
use crate::state::AppState;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::qsl::us_post;
use w1giv_core::qsl_card::{page_text, qsl_sentences};
use w1giv_core::qsl_who::Verdict;

/// A page is read again after this long, or when QRZ says the biography changed.
const BIO_DAYS: i64 = 90;
/// How often the list of what to read is made anew.
const PLAN_EVERY: Duration = Duration::from_secs(600);
const BIO_TEXT: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Lookup(String),
    Bio(String, String),
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<Item>,
    planned: Option<Instant>,
    /// The day (`YYYY-MM-DD`, UTC) an error stopped it, and why.
    stopped: Option<(String, String)>,
    /// The stop kept in the log has been read.
    recalled: bool,
    /// Requests that failed, one after another.
    failures: u32,
    wait_until: Option<Instant>,
    /// (day, call): asked without an answer today; not asked again until tomorrow.
    bad: HashSet<(String, String)>,
}

#[derive(Default)]
pub struct Worker {
    inner: Mutex<Inner>,
    /// The card manager has been opened since the start.
    opened: AtomicBool,
    pub(super) kept: data::Kept,
}

impl Worker {
    /// The card manager was asked for: reading in the background may begin.
    pub fn open(&self) {
        self.opened.store(true, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn today() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    data::iso(ms).chars().take(10).collect()
}

fn setting_off(app: &AppState) -> bool {
    app.settings.var("W1GIV_QSL_FETCH") == Some("off")
}

/// Why nothing is read, when nothing is.
fn blocked(app: &AppState) -> Option<String> {
    if setting_off(app) {
        return Some("switched off on the server".into());
    }
    if app
        .settings
        .var("W1GIV_FAKE_NOW")
        .is_some_and(|v| !v.is_empty())
    {
        return Some("this is a demonstration server".into());
    }
    if providers::qrz_account(app).is_none() {
        return Some("no QRZ login is set".into());
    }
    None
}

/// For the settings page.
pub fn status(app: &AppState) -> Value {
    let g = app.qsl.lock();
    let pages = crate::owns::owns(app, "lookup");
    json!({
        "available": blocked(app).is_none(),
        "why": blocked(app),
        "pages": pages,
        "left": g.queue.len(),
        "stopped": g.stopped.as_ref().filter(|s| s.0 == today()).map(|s| s.1.clone()),
    })
}

/// How often it is looked whether a new license build came.
const BUILD_EVERY: Duration = Duration::from_secs(60);
/// At the start the log may not be ready at the first try: this often for the first minute.
const AT_START: Duration = Duration::from_secs(2);

/// Read what the pages need before they are opened: at the start, and when a new license build came (thousands of its
/// files, for seconds). Every other change is read when a page asks.
async fn read_ahead(app: std::sync::Weak<AppState>) {
    let mut had = None;
    let started = Instant::now();
    loop {
        {
            let Some(app) = app.upgrade() else { return };
            let a = app.clone();
            let build = tokio::task::spawn_blocking(move || in_use(&a).then(|| data::build(&a)))
                .await
                .ok()
                .flatten();
            if build.is_some()
                && build != had
                && store::ensure(&app).await
                && matches!(
                    read_value(&app, |cx| data::shared(cx).map(drop)).await,
                    Some(Ok(()))
                )
            {
                had = build;
            }
        }
        let soon = had.is_none() && started.elapsed() < BUILD_EVERY;
        tokio::time::sleep(if soon { AT_START } else { BUILD_EVERY }).await;
    }
}

pub fn start(app: &Arc<AppState>) {
    tokio::spawn(read_ahead(Arc::downgrade(app)));
    if setting_off(app) {
        return;
    }
    let every = every(app);
    let app = Arc::downgrade(app);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            let Some(app) = app.upgrade() else { return };
            step(&app).await;
        }
    });
}

/// Candidates of the live station, the ones for a state or country without a paper card first.
fn plan(w: &data::World, cty: &w1giv_core::dxcc::Cty, pages: bool) -> Vec<Item> {
    let (states, countries) = w.paper();
    let anywhere = w.confirmed_anywhere();
    let old = data::iso(w.now - BIO_DAYS * 86_400_000);
    let mut out: Vec<(bool, String, Item)> = vec![];
    // what is logged as a call but is none is never put to QRZ
    for base in w.by_base.keys().filter(|b| is_callsign(b)) {
        let contacts = w.contacts(base, true);
        let Some(q) = contacts.first() else { continue };
        if w.cards_of(base)
            .any(|c| matches!(c.state(), "answered" | "received"))
        {
            continue;
        }
        let abroad = q.dxcc.is_some_and(|d| !us_post(d as f64));
        if abroad
            && q.dxcc.is_some_and(|d| anywhere.contains(&d))
            && !w.cards_of(base).any(|c| c.open())
        {
            continue;
        }
        if w.marks.get(base).is_some_and(|m| !m.yes) {
            continue;
        }
        let wanted = q.state.as_ref().map_or_else(
            || {
                q.dxcc
                    .is_some_and(|d| d != 291 && !countries.contains_key(&d))
            },
            |s| !states.contains_key(s),
        );
        let look = w.looks.get(base);
        let item = if look.is_none_or(|l| !l.looked) {
            Item::Lookup(base.clone())
        } else {
            let raw = |k: &str| {
                look.and_then(|l| l.raw.as_ref())
                    .and_then(|r| r.get(k))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let size = raw("bio")
                .split(['/', ' '])
                .next()
                .and_then(|s| s.parse::<u64>().ok());
            let biodate = raw("biodate");
            let due = match w.bios.get(base) {
                None => true,
                Some((at, _)) => *at < old || (!biodate.is_empty() && *at < biodate_iso(&biodate)),
            };
            // a station he has decided about needs no page
            let settled = w.station(base, cty).judgement.verdict == Verdict::ConfirmedYes;
            if !pages || size.is_none_or(|n| n == 0) || !due || settled {
                continue;
            }
            Item::Bio(base.clone(), biodate)
        };
        out.push((!wanted, q.row.ts.clone(), item));
    }
    // wanted first, newest contacts first
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    out.into_iter().map(|x| x.2).collect()
}

/// QRZ's "2026-01-05 10:11:12" as the log writes times.
fn biodate_iso(s: &str) -> String {
    s.replacen(' ', "T", 1)
}

fn not_found(e: &str) -> bool {
    e.to_ascii_lowercase().contains("not found")
}

fn limit_reached(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    [
        "session",
        "limit",
        "exceeded",
        "login",
        "password",
        "subscription",
        "not authorized",
        "429",
        "403",
    ]
    .iter()
    .any(|w| e.contains(w))
}

/// Where a stop for the day is kept, so a restart does not forget it.
const STOPPED: &str = "qsl.stopped";

async fn stop(app: &Arc<AppState>, why: &str) {
    let why: String = why.chars().take(200).collect();
    let kept = format!("{}\t{why}", today());
    {
        let mut g = app.qsl.lock();
        g.stopped = Some((today(), why));
        g.queue.clear();
        g.planned = None;
        g.failures = 0;
        g.wait_until = None;
    }
    let _held = crate::routes::write::WRITE_LOCK.lock().await;
    let a = app.clone();
    let _ = tokio::task::spawn_blocking(move || {
        a.db.open_write()?
            .execute(
                "INSERT OR REPLACE INTO state (k, v) VALUES (?, ?)",
                params![STOPPED, kept],
            )
            .ok()
    })
    .await;
}

async fn recall(app: &Arc<AppState>) {
    if app.qsl.lock().recalled {
        return;
    }
    let a = app.clone();
    let kept = tokio::task::spawn_blocking(move || {
        let c = a.db.ready()?;
        Some(
            c.query_row("SELECT v FROM state WHERE k = ?", [STOPPED], |r| {
                r.get::<_, String>(0)
            })
            .ok(),
        )
    })
    .await
    .ok()
    .flatten();
    let Some(kept) = kept else { return };
    let mut g = app.qsl.lock();
    g.recalled = true;
    if let Some((day, why)) = kept.as_deref().and_then(|k| k.split_once('\t')) {
        g.stopped = Some((day.into(), why.into()));
    }
}

/// A request that got no answer: a longer pause each time, and after the third the rest of the day.
async fn failed(app: &Arc<AppState>, call: &str, why: &str) {
    let n = {
        let mut g = app.qsl.lock();
        g.bad.insert((today(), call.to_string()));
        g.failures += 1;
        // twenty steps (a minute), then four times that
        g.wait_until = Some(Instant::now() + every(app) * 20 * 4u32.pow(g.failures.min(3) - 1));
        g.failures
    };
    if n >= 3 {
        stop(app, why).await;
    }
}

fn answered(app: &AppState) {
    app.qsl.lock().failures = 0;
}

fn every(app: &AppState) -> Duration {
    app.settings
        .var("W1GIV_QSL_FETCH_MS")
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(Duration::from_secs(3), |ms| {
            Duration::from_millis(ms.max(5))
        })
}

/// Nothing is asked of anyone on a server whose card manager is not in use: it was opened since the start, or it
/// has queued a card before.
fn in_use(app: &AppState) -> bool {
    app.qsl.opened.load(Ordering::Relaxed)
        || app.db.ready().is_some_and(|c| {
            c.query_row("SELECT 1 FROM qsl_card_notes LIMIT 1", [], |_| Ok(()))
                .is_ok()
        })
}

/// One request at most.
pub async fn step(app: &Arc<AppState>) {
    if blocked(app).is_some() {
        return;
    }
    recall(app).await;
    {
        let g = app.qsl.lock();
        if g.stopped.as_ref().is_some_and(|s| s.0 == today())
            || g.wait_until.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
    }
    let a = app.clone();
    if !tokio::task::spawn_blocking(move || in_use(&a))
        .await
        .unwrap_or(false)
    {
        return;
    }
    if !store::ensure(app).await {
        return;
    }
    let pages = crate::owns::owns(app, "lookup");
    let need_plan = {
        let g = app.qsl.lock();
        g.queue.is_empty() && g.planned.is_none_or(|t| t.elapsed() > PLAN_EVERY)
    };
    let a = app.clone();
    let planned = read_value(app, move |cx| {
        if super::settings::load(cx).fetch {
            if !need_plan {
                return Ok(Some(None));
            }
            let cty = a.cty(cx.c());
            Ok(Some(Some(plan(&*data::shared(cx)?, &cty, pages))))
        } else {
            Ok(None)
        }
    })
    .await;
    let item = {
        let mut g = app.qsl.lock();
        match planned {
            Some(Ok(Some(new))) => {
                if let Some(new) = new {
                    g.queue = new.into();
                    g.planned = Some(Instant::now());
                }
            }
            // switched off, or the log could not be read
            _ => {
                g.queue.clear();
                g.planned = None;
                return;
            }
        }
        let day = today();
        g.bad.retain(|b| b.0 == day);
        let mut next = g.queue.pop_front();
        while next.as_ref().is_some_and(|i| {
            let (Item::Lookup(call) | Item::Bio(call, _)) = i;
            g.bad.contains(&(day.clone(), call.clone()))
        }) {
            next = g.queue.pop_front();
        }
        next
    };
    match item {
        Some(Item::Lookup(call)) => look_up(app, &call).await,
        Some(Item::Bio(call, biodate)) => bio(app, &call, &biodate).await,
        None => {}
    }
}

async fn look_up(app: &Arc<AppState>, call: &str) {
    let answer = match lookup_value(app, call, false).await {
        Some(v) => Some(v),
        // the other server holds the QRZ session: it does this lookup
        None => {
            let enc: String = url::form_urlencoded::byte_serialize(call.as_bytes()).collect();
            app.proxy.get_json(&format!("/api/lookup/{enc}")).await
        }
    };
    let Some(v) = answer else {
        failed(app, call, "the lookup gave no answer").await;
        return;
    };
    let error = v["sources"].as_array().into_iter().flatten().find_map(|s| {
        (s["source"] == "qrz" && s["status"] == "error")
            .then(|| s["detail"].as_str().unwrap_or("").to_string())
    });
    match error {
        Some(e) if limit_reached(&e) => {
            stop(app, &e).await;
            return;
        }
        Some(e) if !not_found(&e) => {
            failed(app, call, &e).await;
            return;
        }
        _ => answered(app),
    }
    // its page next, when there is one
    if crate::owns::owns(app, "lookup")
        && v["from"]
            .as_object()
            .is_some_and(|f| f.values().any(|s| s == "qrz"))
    {
        let a = app.clone();
        let c = call.to_string();
        let biodate = tokio::task::spawn_blocking(move || {
            let db = a.db.ready()?;
            let data: String = db
                .query_row(
                    "SELECT data FROM lookup_cache WHERE call = ? AND source = 'qrz' AND found = 1",
                    [&c],
                    |r| r.get(0),
                )
                .ok()?;
            // an answer that cannot be read says of no page
            let v: Value = w1giv_core::jsutil::from_js(&data).ok()?;
            let size: u64 = v["raw"]["bio"]
                .as_str()?
                .split(['/', ' '])
                .next()?
                .parse()
                .ok()?;
            (size > 0).then(|| v["raw"]["biodate"].as_str().unwrap_or("").to_string())
        })
        .await
        .ok()
        .flatten();
        if let Some(biodate) = biodate {
            app.qsl
                .lock()
                .queue
                .push_front(Item::Bio(call.to_string(), biodate));
        }
    }
}

async fn bio(app: &Arc<AppState>, call: &str, biodate: &str) {
    if !crate::owns::owns(app, "lookup") {
        return;
    }
    let Some((user, pass)) = providers::qrz_account(app) else {
        return;
    };
    let page = providers::qrz_client(app, user, pass).bio(app, call).await;
    let html = match page {
        Ok(h) => h,
        Err(e) if limit_reached(&e) => {
            stop(app, &e).await;
            return;
        }
        // there is no page: remembered like one that says nothing
        Err(e) if not_found(&e) => String::new(),
        Err(e) => {
            failed(app, call, &e).await;
            return;
        }
    };
    answered(app);
    let text = page_text(&html, BIO_TEXT);
    let sentences = serde_json::to_string(&qsl_sentences(&text)).unwrap_or_else(|_| "[]".into());
    let _held = crate::routes::write::WRITE_LOCK.lock().await;
    let (a, call, biodate) = (app.clone(), call.to_string(), biodate.to_string());
    let _ = tokio::task::spawn_blocking(move || {
        let c = a.db.open_write()?;
        let now = data::iso(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64,
        );
        c.execute(
            "INSERT INTO qsl_bio (call, fetched_at, biodate, text, sentences) VALUES (?, ?, ?, ?, ?) ON CONFLICT(call) DO UPDATE SET fetched_at = excluded.fetched_at, biodate = excluded.biodate, text = excluded.text, sentences = excluded.sentences",
            params![call, now, biodate, text, sentences],
        )
        .ok()
    })
    .await;
}
