use std::net::SocketAddr;
use tokio::signal::unix::{SignalKind, signal};
use w1giv_server::{Options, serve_state, state};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "supervise") {
        std::process::exit(w1giv_server::supervise::run(&args[1..]).await);
    }
    tracing_subscriber::fmt::init();
    let o = Options::from_env()?;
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
    let state = state::AppState::new(&o);
    let (bound, task) = tokio::select! {
        r = serve_state(state.clone(), addr) => r?,
        _ = term.recv() => return Ok(()),
        _ = int.recv() => return Ok(()),
    };
    println!(
        "w1giv-server listening on {bound}, passing the rest to {}",
        o.ts_url
    );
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
