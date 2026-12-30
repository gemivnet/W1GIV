//! w1giv-station: the program beside the radio. It pairs with a W1GIV server once, then takes its settings from the
//! server and runs the station: rigctld, WSJT-X, the transmit level and the presses WSJT-X's UDP link cannot make,
//! the receive noise meter, the NanoVNA. Windows and Linux; docs/station.md says how to install it.
//!
//!   w1giv-station pair --server http://host:8080 --code ABCD-EFGH     pair with the server (code from its Station page)
//!   w1giv-station run                                                   run (the installer and the image start this)
//!   w1giv-station supervise [--app PATH]                                run it, and again if it crashes (Windows)
//!   w1giv-station status                                                what it would report, without running
//!   w1giv-station self-test                                             checks the computer side works (CI uses it)
//!   w1giv-station open                                                  this station's page on the server, in the browser
//!   w1giv-station version
use anyhow::Result;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use w1giv_station::agent::{Agent, spawn_loop};
use w1giv_station::client::{Client, ServerError};
use w1giv_station::home::{RunLock, home_dir, lock_run, read_pairing};
use w1giv_station::log::{log, log_to};
use w1giv_station::pair::{node_platform, pair, station_name};
use w1giv_station::platform::{self, Platform};
use w1giv_station::version::VERSION;

fn arg(args: &[String], name: &str) -> Option<String> {
    let flag = format!("--{name}");
    if let Some(i) = args.iter().position(|a| *a == flag) {
        return args.get(i + 1).cloned();
    }
    let eq = format!("--{name}=");
    args.iter()
        .find_map(|a| a.strip_prefix(&eq).map(str::to_string))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

async fn run_main(argv: Vec<String>) -> Result<i32> {
    let cmd = argv.first().cloned().unwrap_or_else(|| "run".into());
    let rest: Vec<String> = argv.iter().skip(1).cloned().collect();
    let home = home_dir();
    if cmd == "version" || cmd == "--version" {
        println!("{VERSION}");
        return Ok(0);
    }
    // (started by `run`, with a pipe from it: see start_unkey_watch)
    if cmd == "unkey-watch" {
        let home = rest.first().map(Into::into).unwrap_or(home);
        let pid = rest.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
        let image = rest.get(2).map_or("", String::as_str);
        w1giv_station::log::log_to(&home);
        w1giv_station::watch::unkey_watch(&home, pid, image);
        return Ok(0);
    }
    if cmd == "supervise" {
        // (the installer asks an older app whether it can do this: an older one answers "unknown command")
        if rest.iter().any(|a| a == "--probe") {
            return Ok(0);
        }
        let app = match arg(&rest, "app") {
            Some(a) => a.into(),
            None => std::env::current_exe()?,
        };
        log_to(&home);
        let (tell, stop) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            wait_for_signal().await;
            let _ = tell.send(true);
        });
        let rules = w1giv_station::supervise::Rules::default();
        return Ok(w1giv_station::supervise::supervise(
            &app,
            &["run".to_string()],
            &home,
            &rules,
            stop,
        )
        .await);
    }
    if cmd == "pair" {
        let (server, code) = (
            arg(&rest, "server").or_else(|| env("W1GIV_SERVER")),
            arg(&rest, "code").or_else(|| env("W1GIV_PAIR_CODE")),
        );
        let (Some(server), Some(code)) = (server, code) else {
            eprintln!("usage: w1giv-station pair --server http://host:8080 --code ABCD-EFGH");
            return Ok(2);
        };
        return Ok(
            match pair(
                &server,
                &code,
                &home,
                VERSION,
                &station_name(arg(&rest, "name").as_deref()),
            )
            .await
            {
                Ok(m) => {
                    println!("{m}");
                    0
                }
                Err(e) => {
                    match e.downcast_ref::<ServerError>() {
                        Some(s) if s.status == 403 => {
                            eprintln!("the server refused the code: {}", s.message)
                        }
                        _ => eprintln!("could not pair: {e}"),
                    }
                    1
                }
            },
        );
    }
    if cmd == "self-test" {
        let p = platform::native();
        let r: Result<String> = async {
            let d = p.devices().await?;
            let w = p.find_wsjtx(None).await?;
            let rig = p.find_rigctld(w.as_ref().map(|w| w.exe.as_str())).await?;
            Ok(format!(
                "{{\"ok\":true,\"version\":{},\"platform\":{},\"serial\":{},\"playback\":{},\"capture\":{},\"wsjtx\":{},\"rigctld\":{}}}",
                json!(VERSION),
                json!(p.name()),
                d.serial.len(),
                d.playback.len(),
                d.capture.len(),
                json!(w.map(|w| w.exe)),
                json!(rig)
            ))
        }
        .await;
        let code = match &r {
            Ok(s) => {
                println!("{s}");
                0
            }
            Err(e) => {
                println!("{}", json!({ "ok": false, "error": e.to_string() }));
                1
            }
        };
        p.close();
        return Ok(code);
    }
    if read_pairing(&home).is_none()
        && let (Some(server), Some(code)) = (env("W1GIV_SERVER"), env("W1GIV_PAIR_CODE"))
    {
        // the Linux image pairs itself on first start from its environment
        match pair(&server, &code, &home, VERSION, &station_name(None)).await {
            Ok(m) => println!("{m}"),
            Err(e) => eprintln!("could not pair: {e}"),
        }
    }
    let pr = read_pairing(&home);
    if cmd == "status" {
        let Some(pr) = pr else {
            println!("not paired: run w1giv-station pair --server ... --code ...");
            return Ok(1);
        };
        let p = platform::native();
        let a = Agent::new(
            p.clone(),
            Client::new(&pr.server, Some(&pr.token)),
            VERSION,
            &home,
        );
        a.discover().await?;
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({ "server": pr.server, "name": pr.name, "report": a.report(true).await })
            )?
        );
        p.close();
        return Ok(0);
    }
    if cmd == "open" {
        // the Start-menu shortcut: this station's page on the server it is paired with
        let url = match &pr {
            Some(pr) => format!("{}/station", pr.server.trim_end_matches('/')),
            None => "https://github.com/gemivnet/W1GIV#readme".to_string(),
        };
        if cfg!(windows) {
            let _ = std::process::Command::new("explorer.exe").arg(&url).spawn();
        } else {
            println!("{url}");
        }
        return Ok(0);
    }
    if cmd != "run" {
        eprintln!("unknown command {cmd}");
        return Ok(2);
    }
    let Some(pr) = pr else {
        eprintln!(
            "not paired yet: run w1giv-station pair --server http://host:8080 --code ABCD-EFGH (the code is on the server's Station page)"
        );
        return Ok(1);
    };
    // (a few tries: the app an installer just stopped may still be letting go)
    let mut running = lock_run(&home);
    for _ in 0..20 {
        if matches!(running, RunLock::Alone(_)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        running = lock_run(&home);
    }
    let RunLock::Alone(_running) = running else {
        let why =
            "a station app is already running for this folder: one app at a time holds the radio";
        eprintln!("{why}");
        // a hidden window has no stderr: the log file says why this start ended
        log_to(&home);
        log("station", why);
        return Ok(1);
    };
    log_to(&home);
    log(
        "station",
        &format!(
            "W1GIV station {VERSION} on {}, server {}",
            node_platform(),
            pr.server
        ),
    );
    let p: Arc<dyn Platform> = platform::native();
    let a = Agent::new(
        p.clone(),
        Client::new(&pr.server, Some(&pr.token)),
        VERSION,
        &home,
    );
    if let Ok(exe) = std::env::current_exe() {
        // the unkey watch's copy is made now, so that it is ready when the guard opens. A new version on trial waits
        // for it (10 s at most): an older supervisor puts the version before back by writing over the program, so
        // nothing that outlives a crash may run from the program by then
        let made = w1giv_station::watch::prepare(a.beat.clone(), exe.clone(), home.clone());
        if home.join(w1giv_station::supervise::ON_TRIAL).exists() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(10), made).await;
        }
        a.watched_by(exe);
    }
    let stop = Arc::new(AtomicBool::new(false));
    macro_rules! job {
        ($name:expr, $method:ident) => {
            spawn_loop($name, a.clone(), stop.clone(), |a| {
                Box::pin(async move { a.$method().await })
            });
        };
    }
    job!("hello", hello_step);
    job!("radio-watch", watch_step);
    job!("rigctld", rig_step);
    job!("drive", drive_step);
    job!("noise", noise_step);
    job!("sstv", sstv_step);
    job!("vna", vna_step);
    job!("civ", civ_step);
    job!("link", link_step);
    job!("unkey", unkey_step);
    let sig = wait_for_signal().await;
    if !stop.swap(true, Ordering::SeqCst) {
        // in the Linux image they are stopped with the app. Elsewhere both processes are left alone, but WSJT-X reaches
        // the radio through the app's guard: it loses that link (the unkey watch puts the radio on receive) until the app
        // is back and starts it again
        let everything_dies = p.name() == "linux";
        log(
            "station",
            &format!(
                "{sig}: stopping ({})",
                if everything_dies {
                    "WSJT-X is halted and the radio unkeyed first"
                } else {
                    "rigctld keeps running; WSJT-X loses its radio link until the app is back"
                }
            ),
        );
        // an SSTV picture going out stops and the radio goes back to receive before anything closes
        let _ = tokio::time::timeout(Duration::from_secs(30), a.shutdown(everything_dies)).await;
        p.close();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(0)
}

#[cfg(unix)]
async fn wait_for_signal() -> &'static str {
    use tokio::signal::unix::{SignalKind, signal};
    let (mut int, mut term, mut hup) = (
        signal(SignalKind::interrupt()).expect("SIGINT"),
        signal(SignalKind::terminate()).expect("SIGTERM"),
        signal(SignalKind::hangup()).expect("SIGHUP"),
    );
    tokio::select! { _ = int.recv() => "SIGINT", _ = term.recv() => "SIGTERM", _ = hup.recv() => "SIGHUP" }
}

#[cfg(windows)]
async fn wait_for_signal() -> &'static str {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_logoff, ctrl_shutdown};
    // (a logoff also reaches the app as WM_ENDSESSION, in platform/windows/power.rs)
    let mut off = ctrl_logoff().expect("ctrl-logoff");
    let (mut c, mut b, mut cl, mut sh) = (
        ctrl_c().expect("ctrl-c"),
        ctrl_break().expect("ctrl-break"),
        ctrl_close().expect("ctrl-close"),
        ctrl_shutdown().expect("ctrl-shutdown"),
    );
    tokio::select! { _ = c.recv() => "SIGINT", _ = b.recv() => "SIGBREAK", _ = cl.recv() => "SIGHUP", _ = sh.recv() => "SIGTERM", _ = off.recv() => "logoff" }
}

#[tokio::main]
async fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run_main(argv).await {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
    }
}
