//! `w1giv-server supervise <command that starts the TypeScript server>`: the image's second way of running
//! (`W1GIV_SERVER=rust`). The Rust server takes the public address and the TypeScript server listens behind it on
//! loopback. This process (the container's first) starts both, gives them a token made now, passes SIGTERM and SIGINT
//! to both, and ends when either ends, so that docker starts the container again.
//!
//! The token goes to the children in their environment only: it is not printed, not stored and not in any argument
//! list. A token set from outside is replaced.

use std::io::Read;
use std::net::IpAddr;
use std::process::ExitStatus;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};

/// The addresses of the two servers, from `HOST`, `PORT` and `W1GIV_TS_PORT`.
struct Addresses {
    host: String,
    port: u16,
    ts_port: u16,
    /// How the TypeScript server reaches the Rust one.
    rust_url: String,
}

/// `HOST` as an address: what Node also takes (`localhost`), nothing else that needs looking up.
pub fn host_ip(host: &str) -> Option<IpAddr> {
    match host {
        "" => Some(IpAddr::from([0, 0, 0, 0])),
        "localhost" => Some(IpAddr::from([127, 0, 0, 1])),
        h => h.parse().ok(),
    }
}

fn addresses(var: impl Fn(&str) -> Option<String>) -> Result<Addresses, String> {
    let port_of = |key: &str, default: u16| match var(key).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => v
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| format!("{key}={v} is not a port")),
    };
    let host = var("HOST").unwrap_or_default();
    let ip = host_ip(&host).ok_or_else(|| format!("HOST={host} is not an address"))?;
    // the TypeScript server's requests to the Rust server must come from loopback, so loopback must be listened on
    if !ip.is_unspecified() && !ip.is_loopback() {
        return Err(format!(
            "HOST={host}: the two servers talk over loopback, so HOST must be 0.0.0.0, :: or a loopback address"
        ));
    }
    let port = port_of("PORT", 8080)?;
    let ts_port = port_of("W1GIV_TS_PORT", if port == 8081 { 8082 } else { 8081 })?;
    if ts_port == port {
        return Err(format!("W1GIV_TS_PORT and PORT are both {port}"));
    }
    let loopback = match ip {
        ip if ip.is_unspecified() => "127.0.0.1".to_string(),
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    Ok(Addresses {
        host: ip.to_string(),
        port,
        ts_port,
        rust_url: format!("http://{loopback}:{port}"),
    })
}

fn token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn say(text: &str) {
    eprintln!("w1giv-supervisor: {text}");
}

fn send(child: &Child, sig: libc::c_int) {
    // no id: it has ended and been waited for, so there is nothing to signal
    if let Some(pid) = child.id() {
        // SAFETY: a signal to a child of ours that has not been waited for, so the id is still its own
        unsafe { libc::kill(pid as libc::pid_t, sig) };
    }
}

fn how(r: std::io::Result<ExitStatus>) -> String {
    r.map_or_else(|e| e.to_string(), |s| s.to_string())
}

/// Ask what still runs to end; kill what has not after `wait`.
async fn end(children: &mut [(&str, Child)], wait: Duration) {
    for (_, c) in children.iter() {
        send(c, libc::SIGTERM);
    }
    let deadline = tokio::time::Instant::now() + wait;
    for (name, c) in children.iter_mut() {
        if tokio::time::timeout_at(deadline, c.wait()).await.is_err() {
            say(&format!(
                "the {name} server did not end in {} s: killing it",
                wait.as_secs()
            ));
            send(c, libc::SIGKILL);
            let _ = c.wait().await;
        }
    }
}

/// Run both until one ends or a signal arrives. The exit code: 0 after a signal, 1 otherwise.
pub async fn run(ts_command: &[String]) -> i32 {
    match both(ts_command).await {
        Ok(code) => code,
        Err(e) => {
            say(&e);
            1
        }
    }
}

async fn both(ts_command: &[String]) -> Result<i32, String> {
    let (program, args) = ts_command
        .split_first()
        .ok_or("usage: w1giv-server supervise <command that starts the TypeScript server>")?;
    let var = |k: &str| std::env::var(k).ok();
    let a = addresses(var)?;
    let token = token().map_err(|e| format!("no random token: {e}"))?;
    let wait = var("W1GIV_STOP_WAIT_MS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(16_000u64);
    // the Rust server's own limit, and a little more; all under the 20 s of `stop_grace_period`
    let wait = Duration::from_millis(wait + 2_000);
    // before anything starts: a signal that arrives while starting is not lost
    let err = |e: std::io::Error| e.to_string();
    let mut term = signal(SignalKind::terminate()).map_err(err)?;
    let mut int = signal(SignalKind::interrupt()).map_err(err)?;

    let ts_url = format!("http://127.0.0.1:{}", a.ts_port);
    let mut rust = Command::new(std::env::current_exe().map_err(err)?);
    rust.env("HOST", &a.host)
        .env("PORT", a.port.to_string())
        .env("W1GIV_TS_URL", &ts_url)
        .env("W1GIV_HEALTH_NEEDS_TS", "1")
        .env("W1GIV_INTERNAL_TOKEN", &token);
    if var("W1GIV_APP_ROOT").is_none_or(|v| v.is_empty()) {
        rust.env("W1GIV_APP_ROOT", std::env::current_dir().map_err(err)?);
    }
    let mut ts = Command::new(program);
    ts.args(args)
        .env("HOST", "127.0.0.1")
        .env("PORT", a.ts_port.to_string())
        .env("W1GIV_RUST_URL", &a.rust_url)
        .env("W1GIV_INTERNAL_TOKEN", &token);

    let rust = rust
        .spawn()
        .map_err(|e| format!("the Rust server did not start: {e}"))?;
    let mut children = vec![("Rust", rust)];
    match ts.spawn() {
        Ok(c) => children.push(("TypeScript", c)),
        Err(e) => {
            end(&mut children, wait).await;
            return Err(format!("the TypeScript server did not start: {e}"));
        }
    }
    say(&format!(
        "Rust server on port {}, TypeScript server behind it on 127.0.0.1:{}",
        a.port, a.ts_port
    ));
    let gone = {
        let [(_, rust), (_, ts)] = children.as_mut_slice() else {
            unreachable!("two were started")
        };
        tokio::select! {
            biased;
            _ = term.recv() => None,
            _ = int.recv() => None,
            r = rust.wait() => Some(("Rust", "TypeScript", how(r))),
            r = ts.wait() => Some(("TypeScript", "Rust", how(r))),
        }
    };
    if let Some((name, other, status)) = &gone {
        say(&format!(
            "the {name} server ended ({status}): stopping the {other} server so that the container is started again"
        ));
    }
    end(&mut children, wait).await;
    Ok(i32::from(gone.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(pairs: &[(&str, &str)]) -> Result<(String, u16, u16, String), String> {
        addresses(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
        .map(|a| (a.host, a.port, a.ts_port, a.rust_url))
    }

    #[test]
    fn where_the_two_listen() {
        let at = |h: &str, p, t, u: &str| Ok((h.to_string(), p, t, u.to_string()));
        assert_eq!(of(&[]), at("0.0.0.0", 8080, 8081, "http://127.0.0.1:8080"));
        assert_eq!(
            of(&[("HOST", "::"), ("PORT", "8081")]),
            at("::", 8081, 8082, "http://127.0.0.1:8081")
        );
        assert_eq!(
            of(&[("HOST", "::1"), ("W1GIV_TS_PORT", "9000")]),
            at("::1", 8080, 9000, "http://[::1]:8080")
        );
        assert_eq!(
            of(&[("HOST", "localhost")]),
            at("127.0.0.1", 8080, 8081, "http://127.0.0.1:8080")
        );
        for bad in [
            &[("HOST", "192.0.2.7")][..],
            &[("HOST", "example.invalid")],
            &[("PORT", "0")],
            &[("PORT", "x")],
            &[("W1GIV_TS_PORT", "8080")],
        ] {
            assert!(of(bad).is_err(), "{bad:?}");
        }
    }
}
