use std::net::SocketAddr;
use tokio::signal::unix::{SignalKind, signal};
use w1giv_server::{Options, serve_state, state};

fn main() -> anyhow::Result<()> {
    bound_heaps();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(start())
}

/// glibc gives nearly every thread a heap of its own (up to 8 per core) and seldom gives one back. Requests run on a
/// pool of threads, so each heap in turn kept the room of the largest answer ever made on it: about 25 heaps of up to
/// 64 MB on a busy morning, over the container's 2 GB (2026-12-30). A few shared heaps, and large blocks given back at
/// once. A MALLOC_* variable in the environment still wins.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn bound_heaps() {
    for (name, what, value) in [
        ("MALLOC_ARENA_MAX", libc::M_ARENA_MAX, 4),
        ("MALLOC_MMAP_THRESHOLD_", libc::M_MMAP_THRESHOLD, 256 * 1024),
        (
            "MALLOC_TRIM_THRESHOLD_",
            libc::M_TRIM_THRESHOLD,
            1024 * 1024,
        ),
    ] {
        if std::env::var_os(name).is_none() {
            // SAFETY: called before any other thread exists; mallopt only sets the allocator's own limits
            unsafe { libc::mallopt(what, value) };
        }
    }
}

/// What the large answers of the last minute left free inside the heaps goes back to the system: glibc by itself gives
/// back only what lies at the end of one. It holds one heap at a time, for milliseconds.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn give_back() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            // SAFETY: malloc_trim takes the allocator's own locks and touches only free memory
            unsafe { libc::malloc_trim(0) };
        }
    });
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn bound_heaps() {}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn give_back() {}

async fn start() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // no word is the front door; any other word is the command line's, which says so of one it does not know. With
    // no TypeScript server named there is no front door to be, and no word asks for help; so does `serve --help`.
    let first = args.first().map(String::as_str);
    let help = first == Some("serve") && args.iter().any(|a| a == "-h" || a == "--help")
        || first.is_none() && std::env::var_os("W1GIV_TS_URL").is_none();
    if help || first.is_some_and(|a| a != "serve" && a != "supervise") {
        std::process::exit(w1giv_server::cli::run(args).await);
    }
    // alone, an error reads as the TypeScript command line says it
    if args.first().is_some_and(|a| a == "serve") {
        if let Err(e) = run(args).await {
            eprintln!("w1giv: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    run(args).await
}

async fn run(args: Vec<String>) -> anyhow::Result<()> {
    if args.first().is_some_and(|a| a == "supervise") {
        std::process::exit(w1giv_server::supervise::run(&args[1..]).await);
    }
    tracing_subscriber::fmt::init();
    // `serve`: the server that runs alone (W1GIV_SERVER=rust-only in the image)
    let o = Options::from_env(args.first().is_some_and(|a| a == "serve"))?;
    let host = o
        .env
        .get("HOST")
        .cloned()
        .unwrap_or_else(|| "0.0.0.0".into());
    let port: u16 = o
        .env
        .get("PORT")
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let ip = w1giv_server::supervise::host_ip(&host)
        .ok_or_else(|| anyhow::anyhow!("HOST={host} is not an address"))?;
    let addr = SocketAddr::new(ip, port);
    // before serving: a signal that arrives while starting is not lost
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    give_back();
    let state = state::AppState::new(&o);
    let (bound, task) = tokio::select! {
        r = serve_state(state.clone(), addr) => r?,
        _ = term.recv() => return Ok(()),
        _ = int.recv() => return Ok(()),
    };
    if state.only {
        println!("w1giv-server listening on {bound}, running alone");
    } else {
        println!(
            "w1giv-server listening on {bound}, passing the rest to {}",
            o.ts_url
        );
    }
    tokio::select! {
        r = task => r?,
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    // one deadline for the whole stop, under the 20 s deploy/compose.yaml gives the container (`stop_grace_period`)
    let wait = o
        .env
        .get("W1GIV_STOP_WAIT_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(16_000);
    w1giv_server::stop(&state, std::time::Duration::from_millis(wait)).await;
    // the threads of a run that was not over end with the process
    std::process::exit(0);
}
