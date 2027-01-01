//! Live spots, the unit `spots` of `W1GIV_RUST_OWNS`: the DX cluster and Reverse Beacon Network logins, the POTA poll,
//! the buffer and what `GET /api/spots` marks it with. `src/features/spots.ts`; the parsing and the rules are
//! `w1giv_core::spots`, the routes `routes/spots.rs`.
//!
//! Two logins with one callsign throw each other off a cluster, so exactly one server holds them: with the unit set the
//! TypeScript server opens none of the three and asks this one for the spots every few seconds
//! (`GET /api/internal/spots`), for what it still does with them.
//!
//! Variables, read as the TypeScript server reads them: `W1GIV_DXCLUSTER` (host:port, several
//! comma-separated, `off`), `W1GIV_RBN` (`1`),
//! `W1GIV_POTA` (`0`), and where the two that have no setting go, for tests: `W1GIV_RBN_ADDR`, `W1GIV_POTA_URL`. For
//! tests too, the times: `W1GIV_POTA_EVERY_MS` (90 s), `W1GIV_SPOTS_BACKOFF_MS` (5 s, the start of the reconnect
//! back-off), `_PROMPT_MS` (5 s, the login without a prompt), `_IDLE_MS` (10 min), `_SILENT_MS` (90 s, a node
//! that says nothing after the login, when there are others), `_PRUNE_MS` (60 s), `_MARKS_MS`
//! (30 s), `_RETRY_MS` (5 s, the RBN reports a busy log did not take), `_ANSWER_MS` (8 s) and `_REFUSAL_MS` (3 s, a
//! press's waits), `_SEND_AFTER_MS` (0: holds a press's line back).

use crate::routes::awards::{award_rows, places};
use crate::routes::contests::clock_ms;
use crate::routes::write::WRITE_LOCK;
use crate::state::AppState;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use w1giv_core::awards::{self, Place, Via};
use w1giv_core::dxcc::Cty;
use w1giv_core::geo::{LatLon, grid_to_lat_lon};
use w1giv_core::jsutil;
use w1giv_core::log::iso_from_ms;
use w1giv_core::spots::{
    self as core, AwardNeeds, Buffer, Entity, LineReader, Source, Spot, Worked,
};
use w1giv_core::stations::live_station;

const CLUSTER: &str = "dxc.ve7cc.net:23";
const RBN: &str = "telnet.reversebeacon.net:7000";
const POTA: &str = "https://api.pota.app/spot/activator";
const UA: &str = "w1giv-station-manager";
const HEARD_MAX: usize = 20_000;
/// The POTA answer is about 100 KB.
const MAX_POTA: usize = 5_000_000;
/// How long one try at the log may wait for another program, holding this process's write lock.
const RECORD_BUSY: Duration = Duration::from_millis(250);

/// A line for the cluster. `written` is answered true once the socket has taken it, false when the write failed (it may
/// have left in part). Dropped unanswered: it never left.
pub struct Outgoing {
    pub line: String,
    pub written: oneshot::Sender<bool>,
}

/// What a press hears: each cluster line, then None when the connection closes.
pub type Heard1 = Option<String>;

/// `SourceStatus`, its keys in the order the TypeScript object has them.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Status {
    pub enabled: bool,
    pub connected: bool,
    #[serde(rename = "lastSpot")]
    pub last_spot: Option<String>,
    #[serde(rename = "lastError")]
    pub last_error: Option<String>,
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(rename = "okAt", skip_serializing_if = "Option::is_none")]
    pub ok_at: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Sources {
    pub cluster: Status,
    pub rbn: Status,
    pub pota: Status,
    /// Only shown once a HamAlert login is set (the TypeScript server has no such feed).
    #[serde(skip_serializing_if = "off")]
    pub hamalert: Status,
}

fn off(s: &Status) -> bool {
    !s.enabled
}

impl Sources {
    pub(crate) fn of(&mut self, s: Source) -> &mut Status {
        match s {
            Source::Cluster => &mut self.cluster,
            Source::Rbn => &mut self.rbn,
            Source::Pota => &mut self.pota,
            Source::Hamalert => &mut self.hamalert,
        }
    }
}

/// What the marks are made of, built again when the log has changed (looked at most every 30 s).
pub struct Marks {
    sig: String,
    checked: Instant,
    pub worked: Arc<Worked>,
    pub needs: Arc<AwardNeeds>,
}

/// What the TypeScript module keeps in memory.
pub struct Mem {
    pub buffer: Buffer,
    pub status: Sources,
    /// RBN spots of our own call.
    pub heard: Vec<Spot>,
    /// `clusterIo.write`: the connection that is logged in. Its lines go when it does: nothing is sent after a
    /// reconnect.
    writer: Option<mpsc::UnboundedSender<Outgoing>>,
    listeners: Vec<(u64, mpsc::UnboundedSender<Heard1>)>,
    next_listener: u64,
    marks: Option<Marks>,
    places: Option<(String, Arc<HashMap<String, Place>>)>,
}

impl Default for Mem {
    fn default() -> Mem {
        Mem {
            buffer: Buffer::new(500),
            status: Sources::default(),
            heard: vec![],
            writer: None,
            listeners: vec![],
            next_listener: 0,
            marks: None,
            places: None,
        }
    }
}

pub fn mem(app: &AppState) -> MutexGuard<'_, Mem> {
    app.spots.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn now_iso() -> String {
    iso_from_ms(now_ms())
}

/// `buffer.prune()`, by `clock()`.
pub fn prune(app: &AppState) {
    let now = clock_ms(app);
    mem(app).buffer.prune(now);
}

fn lookup_key(c: &rusqlite::Connection) -> String {
    c.query_row(
        "SELECT COUNT(*), MAX(at), SUM(found) FROM lookup_cache",
        [],
        |r| {
            let t = |i| {
                r.get_ref(i)
                    .map(crate::db::text)
                    .map(|v| v.unwrap_or_else(|| "null".into()))
            };
            Ok(format!("{}|{}|{}", t(0)?, t(1)?, t(2)?))
        },
    )
    .unwrap_or_default()
}

/// The cached lookups' states and grids. None: this server does not read them as TypeScript would.
pub fn cached_places(
    app: &AppState,
    c: &rusqlite::Connection,
) -> Option<Arc<HashMap<String, Place>>> {
    let key = lookup_key(c);
    if let Some((k, p)) = &mem(app).places
        && *k == key
    {
        return Some(p.clone());
    }
    let p = Arc::new(places(c)?);
    mem(app).places = Some((key, p.clone()));
    Some(p)
}

/// `worked.refresh`: the marks for the live station. None: the TypeScript server's.
pub fn refresh(
    app: &AppState,
    c: &rusqlite::Connection,
    force: bool,
) -> Option<(Arc<Worked>, Arc<AwardNeeds>)> {
    let have = |m: &Marks| (m.worked.clone(), m.needs.clone());
    if !force
        && let Some(m) = &mem(app).marks
        && m.checked.elapsed() < Duration::from_millis(env_ms(app, "W1GIV_SPOTS_MARKS_MS", 30_000))
    {
        return Some(have(m));
    }
    let stations = app.stations()?;
    let today = app.today();
    let count: String = c
        .query_row("SELECT COUNT(*), MAX(updated_at) FROM qsos", [], |r| {
            let t = |i| {
                r.get_ref(i)
                    .map(crate::db::text)
                    .map(|v| v.unwrap_or_else(|| "null".into()))
            };
            Ok(format!("{}|{}", t(0)?, t(1)?))
        })
        .ok()?;
    let (home, scope) = awards::award_scope(&stations, None, &today);
    let sig = format!(
        "{count}|{home:?}|{},,{}|{}",
        scope.dxcc.stations.join(","),
        scope.vucc.stations.join(","),
        lookup_key(c)
    );
    if let Some(m) = &mut mem(app).marks {
        m.checked = Instant::now();
        if m.sig == sig {
            return Some(have(m));
        }
    }
    let rows = award_rows(c).ok()?;
    let cty = app.cty(c);
    let places = cached_places(app, c)?;
    let ac = awards::award_contacts(
        &rows,
        &stations,
        None,
        Via::Lotw,
        Some(&cty),
        &places,
        &today,
    );
    let marks = Marks {
        sig,
        checked: Instant::now(),
        worked: Arc::new(Worked::new(&ac.contacts, &cty)),
        needs: Arc::new(AwardNeeds::new(&awards::awards(&ac, Some(&cty)))),
    };
    let out = have(&marks);
    mem(app).marks = Some(marks);
    Some(out)
}

/// `spotSources()`: the three feeds as they stand.
pub fn sources(app: &AppState) -> Sources {
    mem(app).status.clone()
}

/// `currentSpots()`: pruned, newest first.
pub fn current(app: &AppState) -> Vec<Spot> {
    prune(app);
    mem(app).buffer.list()
}

/// What `GET /api/internal/spots` hands the TypeScript server: the buffer in its own order, the status and who hears
/// us.
pub fn snapshot(app: &AppState) -> Value {
    prune(app);
    let m = mem(app);
    let spots = |l: &[Spot]| l.iter().map(|s| s.obj().value()).collect::<Vec<_>>();
    // (`listening`: presses waiting for the cluster's answer; the TypeScript server does not read it)
    json!({ "spots": spots(m.buffer.kept()), "status": m.status, "heard": spots(&m.heard), "listening": m.listeners.len() })
}

// ── the cluster, for a spot of our own signal ─────────────────────────────────────────────────────────────────────

/// The line writer, when a connection is logged in, and why not.
pub fn writer(app: &AppState) -> Result<mpsc::UnboundedSender<Outgoing>, Option<String>> {
    let m = mem(app);
    m.writer
        .clone()
        .ok_or_else(|| m.status.cluster.last_error.clone())
}

/// Every cluster line from now on, until the guard goes.
pub struct Listening {
    app: Arc<AppState>,
    id: u64,
    pub lines: mpsc::UnboundedReceiver<Heard1>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        mem(&self.app).listeners.retain(|l| l.0 != self.id);
    }
}

pub fn listen(app: &Arc<AppState>) -> Listening {
    let (tx, lines) = mpsc::unbounded_channel();
    let mut m = mem(app);
    m.next_listener += 1;
    let id = m.next_listener;
    m.listeners.push((id, tx));
    drop(m);
    Listening {
        app: app.clone(),
        id,
        lines,
    }
}

// ── the feeds ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// The country file, looked at again every 30 s: a line does not cost a read of the log.
pub(crate) struct Resolver {
    pub(crate) cty: Option<(Instant, Arc<Cty>)>,
}

impl Resolver {
    /// Read it again when it is old: off the async threads, the country file being long.
    pub(crate) async fn refresh(&mut self, app: &Arc<AppState>) {
        if self
            .cty
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() <= Duration::from_secs(30))
        {
            return;
        }
        let a = app.clone();
        let got = tokio::task::spawn_blocking(move || a.db.ready().map(|c| a.cty(&c))).await;
        if let Ok(Some(cty)) = got {
            self.cty = Some((Instant::now(), cty));
        }
    }

    pub(crate) fn current(&self) -> Option<Arc<Cty>> {
        self.cty.as_ref().map(|c| c.1.clone())
    }
}

/// `entityOf` with the resolver (its "none" is an answer), else the prefix table.
pub(crate) fn entity_of(cty: Option<&Cty>, call: &str) -> Option<Entity> {
    match cty {
        Some(c) => c.resolve(call).map(|r| Entity {
            entity: r.entity,
            dxcc: Some(r.dxcc),
        }),
        None => core::entity_by_prefix(call),
    }
}

pub(crate) fn add(app: &AppState, s: Spot) {
    let mut m = mem(app);
    let source = s.source;
    m.buffer.add(s);
    m.status.of(source).last_spot = Some(now_iso());
}

/// `recordRbn`: our own call heard by a skimmer, kept for good.
struct Heard {
    at: i64,
    skimmer: String,
    freq: f64,
    band: String,
    mode: String,
    snr: Option<f64>,
    wpm: Option<f64>,
}

/// Writes what it can; what a busy log did not take comes back.
fn insert(app: &AppState, mut rows: VecDeque<Heard>) -> VecDeque<Heard> {
    let Some(c) = app.db.open_write() else {
        return rows;
    };
    if c.busy_timeout(RECORD_BUSY).is_err() {
        return rows;
    }
    while let Some(h) = rows.front() {
        let done = c.execute(
            "INSERT OR IGNORE INTO perf_rbn (at, skimmer, freq, band, mode, snr, wpm) VALUES (?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![h.at, h.skimmer, h.freq, h.band, h.mode, h.snr, h.wpm],
        );
        if matches!(
            done.as_ref().map_err(rusqlite::Error::sqlite_error_code),
            Err(Some(
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ))
        ) {
            break;
        }
        // (any other failure never stops the feed: the row is dropped, as there)
        rows.pop_front();
    }
    rows
}

/// A busy log keeps the rows (at most `HEARD_MAX`, the oldest go first) and they are tried again; the write lock is
/// held only for the try.
async fn record(app: Arc<AppState>, mut queue: mpsc::Receiver<Heard>) {
    let retry = Duration::from_millis(env_ms(&app, "W1GIV_SPOTS_RETRY_MS", 5_000).max(1));
    let mut rows = VecDeque::new();
    loop {
        if rows.is_empty() {
            let Some(h) = queue.recv().await else {
                return;
            };
            rows.push_back(h);
        }
        while let Ok(h) = queue.try_recv() {
            rows.push_back(h);
        }
        while rows.len() > HEARD_MAX {
            rows.pop_front();
        }
        {
            let _held = WRITE_LOCK.lock().await;
            let (a, now) = (app.clone(), std::mem::take(&mut rows));
            rows = tokio::task::spawn_blocking(move || insert(&a, now))
                .await
                .unwrap_or_default();
        }
        if !rows.is_empty() {
            tokio::time::sleep(retry).await;
        }
    }
}

struct Feed {
    app: Arc<AppState>,
    source: Source,
    /// Tried in turn: each reconnect goes to the next.
    nodes: Vec<(String, f64)>,
    call: String,
    home: Option<LatLon>,
    my_base: String,
    record: mpsc::Sender<Heard>,
    cty: Resolver,
}

impl Feed {
    fn line(&mut self, line: &str) {
        let cty = self.cty.current();
        let of = |call: &str| entity_of(cty.as_deref(), call);
        let Some(s) = core::parse_dx_line(line, self.source, now_ms(), &of) else {
            return;
        };
        mem(&self.app).status.of(self.source).ok_at = Some(now_iso());
        if self.source == Source::Cluster {
            add(&self.app, s);
            return;
        }
        match core::rbn_filter(&s, self.home, &self.my_base) {
            Some("near") => add(&self.app, s),
            Some(_) => {
                let skimmer = s.spotter.to_uppercase();
                let heard = Heard {
                    at: w1giv_core::adif::iso_ms(&s.time).unwrap_or(0),
                    skimmer: skimmer.strip_suffix("-#").unwrap_or(&skimmer).to_string(),
                    freq: s.freq,
                    band: s.band.to_uppercase(),
                    mode: s.mode.clone(),
                    snr: s.snr,
                    wpm: s.wpm,
                };
                let mut m = mem(&self.app);
                m.heard.push(s);
                if m.heard.len() > HEARD_MAX {
                    let n = m.heard.len() - HEARD_MAX;
                    m.heard.drain(..n);
                }
                m.status.rbn.last_spot = Some(now_iso());
                drop(m);
                let _ = self.record.try_send(heard);
            }
            None => {}
        }
    }

    /// One connection until it ends. `opened` is set once it is up.
    async fn connection(&mut self, (host, port): (String, f64), opened: &mut Option<Instant>) {
        let port = if port.fract() == 0.0 && (0.0..=65535.0).contains(&port) {
            port as u16
        } else {
            self.status(|s| s.last_error = Some("Port should be >= 0 and < 65536.".into()));
            return;
        };
        let connecting = tokio::net::TcpStream::connect((host.clone(), port));
        let socket = tokio::select! {
            s = connecting => s,
            () = held(&self.app) => return,
        };
        let mut socket = match socket {
            Ok(s) => s,
            Err(e) => {
                let words = socket_error(&e, &host, port);
                self.status(|s| s.last_error = Some(words));
                return;
            }
        };
        *opened = Some(Instant::now());
        self.status(|s| {
            s.connected = true;
            s.since = Some(now_iso());
            s.last_error = None;
        });
        let (mut read, mut write) = socket.split();
        let (tx, mut outgoing) = mpsc::unbounded_channel::<Outgoing>();
        let ms = |name, dflt| Duration::from_millis(env_ms(&self.app, name, dflt));
        let idle_after = ms("W1GIV_SPOTS_IDLE_MS", 600_000);
        let send_after = ms("W1GIV_SPOTS_SEND_AFTER_MS", 0);
        // a press's line, until it is written; it goes with the connection when that ends first
        let mut pending: Option<Outgoing> = None;
        let mut reader = LineReader::default();
        let mut logged_in = false;
        // a node that takes the login and then says nothing is dead to us: with others listed, move on
        let silent_after = ms("W1GIV_SPOTS_SILENT_MS", 90_000);
        let mut awaited = false;
        let mut buf = vec![0u8; 65536];
        // some nodes print no prompt
        let prompt_wait = tokio::time::sleep(ms("W1GIV_SPOTS_PROMPT_MS", 5_000));
        let idle = tokio::time::sleep(idle_after);
        let silent = tokio::time::sleep(silent_after);
        let due = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(prompt_wait, idle, silent, due);
        let app = self.app.clone();
        let stop = held(&app);
        tokio::pin!(stop);
        loop {
            let mut login = false;
            let mut chunk = None;
            tokio::select! {
                n = read.read(&mut buf) => match n {
                    Ok(0) => return,
                    Ok(n) => {
                        idle.as_mut().reset(tokio::time::Instant::now() + idle_after);
                        awaited = false;
                        let c = reader.feed(&buf[..n]);
                        login = c.prompt;
                        chunk = Some(c);
                    }
                    Err(e) => {
                        let words = socket_error(&e, &host, port);
                        self.status(|s| s.last_error = Some(words));
                        return;
                    }
                },
                () = &mut prompt_wait, if !logged_in => login = true,
                () = &mut idle => {
                    self.status(|s| s.last_error = Some("no data for 10 minutes".into()));
                    return;
                }
                () = &mut silent, if awaited => {
                    self.status(|s| s.last_error = Some("silent after login".into()));
                    return;
                }
                () = &mut stop => return,
                Some(o) = outgoing.recv(), if pending.is_none() => {
                    due.as_mut().reset(tokio::time::Instant::now() + send_after);
                    pending = Some(o);
                }
                () = &mut due, if pending.is_some() => {
                    if let Some(o) = pending.take() {
                        let ok = write.write_all(format!("{}\r\n", o.line).as_bytes()).await.is_ok();
                        let _ = o.written.send(ok);
                        if !ok {
                            return;
                        }
                    }
                }
            }
            if login && !logged_in {
                logged_in = true;
                awaited = self.nodes.len() > 1;
                silent
                    .as_mut()
                    .reset(tokio::time::Instant::now() + silent_after);
                if write
                    .write_all(format!("{}\r\n", self.call).as_bytes())
                    .await
                    .is_err()
                {
                    return;
                }
                if self.source == Source::Cluster {
                    mem(&self.app).writer = Some(tx.clone());
                }
            }
            let lines = chunk.map(|c| c.lines).unwrap_or_default();
            if !lines.is_empty() {
                self.cty.refresh(&self.app).await;
            }
            for line in lines {
                self.line(&line);
                if self.source == Source::Cluster {
                    for (_, l) in &mem(&self.app).listeners {
                        let _ = l.send(Some(line.clone()));
                    }
                }
            }
        }
    }

    fn status(&self, f: impl FnOnce(&mut Status)) {
        f(mem(&self.app).status.of(self.source));
    }

    /// Connect, and again with a back-off, for as long as the server lives.
    async fn run(mut self) {
        let first = env_ms(&self.app, "W1GIV_SPOTS_BACKOFF_MS", 5_000);
        let mut delay = first;
        let mut turn = 0;
        loop {
            while crate::owns::held(&self.app, "spots") {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let Some((host, port)) = self.nodes.get(turn % self.nodes.len().max(1)).cloned() else {
                return;
            };
            turn += 1;
            let target = format!("{host}:{}", jsutil::number_to_string(port));
            self.status(|s| s.target = Some(target));
            let mut opened = None;
            self.connection((host, port), &mut opened).await;
            {
                let mut m = mem(&self.app);
                m.status.of(self.source).connected = false;
                if self.source == Source::Cluster {
                    m.writer = None;
                    // presses waiting for an answer: it will not come
                    for (_, l) in &m.listeners {
                        let _ = l.send(None);
                    }
                }
            }
            // another node comes next: no need to back off
            let lasted = opened.is_some_and(|at| at.elapsed() > Duration::from_secs(300));
            delay = if lasted || self.nodes.len() > 1 {
                first
            } else {
                (delay * 2).min(10 * 60_000)
            };
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }
}

/// Returns when the unit is held back: its connections are to go.
pub(crate) async fn held(app: &AppState) {
    while !crate::owns::held(app, "spots") {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Node's words for a connection that failed.
pub(crate) fn socket_error(e: &std::io::Error, host: &str, port: u16) -> String {
    match e.kind() {
        std::io::ErrorKind::ConnectionRefused => format!("connect ECONNREFUSED {host}:{port}"),
        std::io::ErrorKind::ConnectionReset => "read ECONNRESET".into(),
        std::io::ErrorKind::TimedOut => format!("connect ETIMEDOUT {host}:{port}"),
        _ if e.to_string().contains("failed to lookup") => format!("getaddrinfo ENOTFOUND {host}"),
        _ => e.to_string(),
    }
}

pub(crate) fn env_ms(app: &AppState, name: &str, dflt: u64) -> u64 {
    app.settings
        .var(name)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(jsutil::number)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or(dflt, |v| v as u64)
}

/// `hostPort`.
fn host_port(v: &str, fallback: f64) -> (String, f64) {
    match v.rfind(':') {
        Some(i) if i > 0 => {
            let n = jsutil::number(&v[i + 1..]);
            let n = if n == 0.0 || n.is_nan() { fallback } else { n };
            (v[..i].to_string(), n)
        }
        _ => (v.to_string(), fallback),
    }
}

async fn pota_once(
    app: &Arc<AppState>,
    cty: &mut Resolver,
    url: &str,
) -> Result<Vec<Spot>, String> {
    let failed = |e: &reqwest::Error| {
        if e.is_timeout() {
            "The operation was aborted due to timeout".to_string()
        } else if e.is_body() || e.is_decode() {
            "terminated".to_string()
        } else {
            "fetch failed".to_string()
        }
    };
    let res = app
        .http()
        .get(url)
        .header("user-agent", UA)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| failed(&e))?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    let bytes = crate::http::read(res, MAX_POTA)
        .await
        .map_err(|e| match e {
            crate::http::Cut::Request(e) => failed(&e),
            _ => "the answer is too large".into(),
        })?;
    cty.refresh(app).await;
    let cty = cty.current();
    tokio::task::spawn_blocking(move || {
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let v = crate::db::js_value(text).ok_or("the answer is not JSON")?;
        Ok(core::parse_pota(&v, &|call| {
            entity_of(cty.as_deref(), call)
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn pota(app: Arc<AppState>, url: String) {
    let every = Duration::from_millis(env_ms(&app, "W1GIV_POTA_EVERY_MS", 90_000).max(1));
    let mut cty = Resolver { cty: None };
    loop {
        if crate::owns::held(&app, "spots") {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        let started = tokio::time::Instant::now();
        match pota_once(&app, &mut cty, &url).await {
            Ok(list) => {
                let last = list.iter().map(|s| s.time.clone()).max();
                let mut m = mem(&app);
                m.buffer.replace(Source::Pota, list);
                let s = &mut m.status.pota;
                s.connected = true;
                s.last_error = None;
                s.ok_at = Some(now_iso());
                if let Some(last) = last {
                    s.last_spot = Some(last);
                }
            }
            Err(e) => {
                let mut m = mem(&app);
                m.status.pota.connected = false;
                m.status.pota.last_error = Some(e);
            }
        }
        tokio::time::sleep_until(started + every).await;
    }
}

/// `startFeeds`.
pub fn start(app: &Arc<AppState>) {
    let stations = app.stations().unwrap_or_default();
    let station = live_station(&stations, &app.today()).cloned();
    let a = app.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(c) = a.db.ready() {
            let _ = refresh(&a, &c, true);
        }
    });
    let call = station
        .as_ref()
        .map(|s| s.callsign.clone())
        .unwrap_or_default();
    let home = station.as_ref().and_then(|s| grid_to_lat_lon(&s.grid));
    let my_base = core::split_call(&call).0;
    if station.is_none() {
        let mut m = mem(app);
        let why = Some("no live station in stations.yaml".to_string());
        m.status.cluster.last_error = why.clone();
        m.status.rbn.last_error = why;
    }
    let (record_tx, record_rx) = mpsc::channel(10_000);
    tokio::spawn(record(app.clone(), record_rx));
    // as the Settings page set them, when the environment does not
    let var = |k: &str| app.settings.effective(k);
    let mut feeds = vec![];
    let cluster = var("W1GIV_DXCLUSTER");
    let cluster = cluster.as_deref().unwrap_or(CLUSTER);
    if !call.is_empty() && !["", "off", "0"].contains(&cluster) {
        let nodes: Vec<_> = cluster
            .split(',')
            .map(jsutil::trim)
            .filter(|x| !x.is_empty())
            .map(|x| host_port(x, 23.0))
            .collect();
        if !nodes.is_empty() {
            feeds.push((Source::Cluster, nodes));
        }
    }
    if !call.is_empty() && var("W1GIV_RBN").as_deref() == Some("1") {
        let at = var("W1GIV_RBN_ADDR").filter(|v| !v.is_empty());
        let at = at.as_deref().unwrap_or(RBN);
        feeds.push((Source::Rbn, vec![host_port(at, 7000.0)]));
    }
    for (source, nodes) in feeds {
        {
            let mut m = mem(app);
            let s = m.status.of(source);
            s.enabled = true;
            s.target = nodes
                .first()
                .map(|(h, p)| format!("{h}:{}", jsutil::number_to_string(*p)));
        }
        let feed = Feed {
            app: app.clone(),
            source,
            nodes,
            call: call.clone(),
            home,
            my_base: my_base.clone(),
            record: record_tx.clone(),
            cty: Resolver { cty: None },
        };
        tokio::spawn(feed.run());
    }
    if var("W1GIV_POTA").as_deref() != Some("0") {
        let url = var("W1GIV_POTA_URL")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| POTA.to_string());
        {
            let mut m = mem(app);
            m.status.pota.enabled = true;
            m.status.pota.target = Some("api.pota.app".into());
        }
        tokio::spawn(pota(app.clone(), url));
    }
    tokio::spawn(crate::hamalert::run(app.clone()));
    let every = Duration::from_millis(env_ms(app, "W1GIV_SPOTS_PRUNE_MS", 60_000).max(1));
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            prune(&app);
            let cut = now_ms() - 30 * 60_000;
            let mut m = mem(&app);
            let old = m
                .heard
                .iter()
                .take_while(|s| w1giv_core::adif::iso_ms(&s.time).is_some_and(|t| t < cut))
                .count();
            m.heard.drain(..old);
            if m.heard.len() > 5000 {
                let n = m.heard.len() - 5000;
                m.heard.drain(..n);
            }
        }
    });
}
