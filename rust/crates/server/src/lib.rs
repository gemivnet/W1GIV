//! The W1GIV server in Rust. It runs in front of the TypeScript server: the routes it has answer here, every other
//! request is passed on (`proxy`), so the two can take turns route by route. Both open the same SQLite log; this one
//! never changes its schema in this phase.

pub mod alone;
pub mod app;
pub mod cli;
mod cli_help;
pub mod db;
pub mod digital;
pub mod entry;
pub mod guard;
pub mod hamalert;
pub mod heard;
pub mod http;
pub mod importer;
pub mod locks;
pub mod log;
pub mod lotw;
pub mod owns;
pub mod providers;
pub mod proxy;
pub mod psk;
pub mod radio;
mod random;
pub mod respond;
pub mod routes;
pub mod sats;
pub mod schema;
pub mod services;
pub mod serving;
pub mod settings;
pub mod solar;
pub mod spots;
pub mod state;
pub mod static_files;
pub mod supervise;

pub use state::{AppState, Options};
use std::net::SocketAddr;
use std::sync::Arc;

/// Check the log and start serving on `addr`; returns the address bound and the task serving.
pub async fn serve(
    o: &Options,
    addr: SocketAddr,
) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    serve_state(AppState::new(o), addr).await
}

/// [`serve`] for a state already built.
pub async fn serve_state(
    state: Arc<AppState>,
    addr: SocketAddr,
) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    state::check_tz(state.tz().as_deref()).map_err(|e| anyhow::anyhow!("{e}"))?;
    if state.only {
        alone::prepare(&state)?;
    }
    schema::check_schema(&state.db.path, &state.version).map_err(|e| anyhow::anyhow!("{}", e.0))?;
    // the site names and the license class are in it: not knowing them is not the same as not having them
    if state.settings.checked("W1GIV_HOSTS").is_err() {
        anyhow::bail!(
            "{} is there and cannot be read: fix it, or remove it to start with no settings",
            state.data_dir.join("settings.json").display()
        );
    }
    // W1GIV_RUST_OWNS: refuse to start when the TypeScript server was told something else
    let agreed = owns::check_agree(&state).map_err(|e| anyhow::anyhow!("{e}"))?;
    // the radios are run through the WSJT-X link (tests may give a stand-in of their own first)
    if owns::configured(&state, "radio") && state.radio.hub().is_none() {
        radio::hub::install(&state);
    }
    locks::set_beat(state.settings.var("W1GIV_LOCK_BEAT_MS"));
    if let Some(c) = state.db.open_write() {
        for name in locks::clear_dead(&c) {
            println!("cleared the {name} lock: its holder stopped");
        }
    }
    let (bound, task) = spawn_on(state.clone(), addr).await?;
    routes::desk::sweep_uploads(&state.data_dir);
    routes::desk::worker::start(&state);
    // what this server runs by itself starts only once the TypeScript server has confirmed the list: until then both
    // could be running it
    if agreed == owns::Agreed::Yes {
        start_owned(&state);
    }
    owns::watch(state, agreed, task.abort_handle());
    Ok((bound, task))
}

/// Shutdown (SIGTERM, SIGINT): no new locked work, up to `wait` for what is running to end and for the writes already
/// accepted to be answered, then give the locks up.
/// The server goes on answering and forwarding until then.
pub async fn stop(state: &Arc<AppState>, wait: std::time::Duration) {
    locks::stop_new_work();
    // one deadline for all of it
    let until = tokio::time::Instant::now() + wait;
    // first of all: nothing stays keyed
    if owns::configured(state, "radio") {
        let a = state.clone();
        // the last of the time is kept for the writes
        let left = wait
            .saturating_sub(std::time::Duration::from_secs(2))
            .max(wait / 2);
        let _ = tokio::task::spawn_blocking(move || radio::shutdown(&a, left)).await;
    }
    let path = state.db.path.to_string_lossy().into_owned();
    let writing = || state.writing.load(std::sync::atomic::Ordering::SeqCst) > 0;
    let mut waited_for_a_write = false;
    while (locks::holds_any(&path) || writing()) && tokio::time::Instant::now() < until {
        waited_for_a_write |= writing();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    if waited_for_a_write {
        // its answer is on the way out
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    if let Some(c) = state.db.open_write() {
        for name in locks::release(&c) {
            println!("stopping: the {name} run was not over, its lock is given up");
        }
    }
}

/// The loops of the units this server owns.
pub(crate) fn start_owned(state: &Arc<AppState>) {
    // each unit once, and only while it is not held back
    let start = |unit: &str| owns::owns(state, unit) && owns::first_start(state, unit);
    if start("sync") {
        lotw::startup(state);
    }
    // a QSO logged just before a restart lost its timer: upload what is pending (`src/cli.ts`)
    if start("services") {
        let after = state
            .settings
            .var("W1GIV_START_KICK_MS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(60_000);
        services::job::kick_uploads(state, Some(after));
    }
    if start("solar") {
        solar::start(state);
    }
    if start("sats") {
        sats::start(state);
    }
    if start("psk") {
        psk::start(state);
    }
    if start("spots") {
        spots::start(state);
    }
    // no TypeScript server behind: the fetches no unit names are this server's too
    if state.only && state.background.set(()).is_ok() {
        alone::background::start(state);
    }
    // held back or not: what it does at a start only unkeys and puts the radio back
    if owns::configured(state, "radio") && owns::first_start(state, "radio") {
        let a = state.clone();
        std::thread::spawn(move || radio::start(&a));
    }
    state
        .owned_started
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Serve an already built state.
pub async fn spawn_on(
    state: Arc<AppState>,
    addr: SocketAddr,
) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    let headers_within = serving::header_timeout(&state);
    let router = app::router(state);
    let task = tokio::spawn(serving::accept(listener, router, headers_within));
    Ok((bound, task))
}
