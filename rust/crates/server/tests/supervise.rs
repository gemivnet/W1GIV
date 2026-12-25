//! `w1giv-server supervise`: both servers start, share a token made at this start, stop together on SIGTERM, and one
//! ending takes the other with it. The TypeScript server is a shell script here (the image smoke test runs the real
//! one). Invented data only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(60);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Says what it was given, then lives until SIGTERM, which it notes. `$0` is the folder.
const TS: &str = r#"
trap 'echo term > "$0/term"; exit 0' TERM
env > "$0/env.part"; mv "$0/env.part" "$0/env"
while :; do sleep 0.05; done
"#;

struct Sup {
    child: Child,
    port: u16,
    dir: tempfile::TempDir,
    lines: mpsc::Receiver<String>,
    said: Vec<String>,
}

impl Drop for Sup {
    fn drop(&mut self) {
        // only what this test started: the supervisor and the two it started
        for pid in children(self.child.id()) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn children(pid: u32) -> Vec<i32> {
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

fn start(command: &[&str], more: &[(&str, &str)]) -> Sup {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    // a log as the TypeScript server leaves it, so that this server could say "ok" by itself
    rusqlite::Connection::open(data.join("w1giv.sqlite"))
        .unwrap()
        .execute_batch("CREATE TABLE state (k TEXT PRIMARY KEY, v TEXT); PRAGMA user_version = 7;")
        .unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_w1giv-server"));
    c.arg("supervise")
        .args(command)
        .arg(dir.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("W1GIV_DATA", &data)
        .env("W1GIV_APP_ROOT", dir.path())
        // nobody listens there: never a port something else on this computer may have
        .env("W1GIV_TS_PORT", free_port().to_string())
        .env("W1GIV_INTERNAL_TOKEN", "given-from-outside") // gitleaks:allow (invented)
        .envs(more.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let (tx, lines) = mpsc::channel();
    for stream in [
        Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>,
        Box::new(child.stderr.take().unwrap()),
    ] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
    }
    Sup {
        child,
        port,
        dir,
        lines,
        said: vec![],
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn get(port: u16, path: &str, headers: &str) -> Option<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{headers}\r\n"
    )
    .ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

impl Sup {
    fn up(&self) {
        wait_until("both up", || {
            self.dir.path().join("env").exists() && get(self.port, "/healthz", "").is_some()
        });
    }
    fn ts_env(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.dir.path().join("env"))
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
    /// The exit code, and everything that was printed.
    fn ended(&mut self) -> (i32, String) {
        let mut code = None;
        wait_until("the supervisor ends", || {
            code = self.child.try_wait().unwrap();
            code.is_some()
        });
        while let Ok(l) = self.lines.recv_timeout(Duration::from_secs(5)) {
            self.said.push(l);
        }
        (code.unwrap().code().unwrap(), self.said.join("\n"))
    }
}

fn term_seen(dir: &Path) -> bool {
    dir.join("term").exists()
}

#[test]
fn both_start_with_a_fresh_token_and_stop_on_sigterm() {
    let mut s = start(&["sh", "-c", TS], &[]);
    s.up();
    let env = s.ts_env();
    let var = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(var("HOST"), "127.0.0.1");
    assert!(var("PORT").parse::<u16>().is_ok_and(|p| p != s.port));
    assert_eq!(
        var("W1GIV_RUST_URL"),
        format!("http://127.0.0.1:{}", s.port)
    );
    let token = var("W1GIV_INTERNAL_TOKEN");
    assert_eq!(token.len(), 64, "{token}");
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    // nothing listens where the TypeScript server should: not healthy
    let health = get(s.port, "/healthz", "").unwrap();
    assert!(health.starts_with("HTTP/1.1 502"), "{health}");
    // the Rust server has the same one
    let with = get(
        s.port,
        "/api/internal/owns",
        &format!("x-w1giv-internal: {token}\r\n"),
    )
    .unwrap();
    assert!(with.starts_with("HTTP/1.1 200"), "{with}");
    let without = get(s.port, "/api/internal/owns", "").unwrap();
    assert!(!without.starts_with("HTTP/1.1 200"), "{without}");
    // in no argument list
    let pids = children(s.child.id());
    assert_eq!(pids.len(), 2);
    for pid in pids.iter().map(|p| *p as u32).chain([s.child.id()]) {
        let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        assert!(!String::from_utf8_lossy(&cmd).contains(&token), "{pid}");
    }
    unsafe { libc::kill(s.child.id() as i32, libc::SIGTERM) };
    let (code, said) = s.ended();
    assert_eq!(code, 0, "{said}");
    assert!(term_seen(s.dir.path()), "{said}");
    assert!(
        get(s.port, "/healthz", "").is_none(),
        "the Rust server still listens"
    );
    assert!(!said.contains(&token), "the token was printed");

    // and another start has another token
    let second = start(&["sh", "-c", TS], &[]);
    second.up();
    assert!(!second.ts_env().iter().any(|(_, v)| *v == token));
}

#[test]
fn the_typescript_server_ending_takes_the_container_down() {
    let mut s = start(
        &[
            "sh",
            "-c",
            r#"while [ ! -e "$0/go" ]; do sleep 0.05; done; exit 3"#,
        ],
        &[],
    );
    wait_until("the Rust server is up", || {
        get(s.port, "/healthz", "").is_some()
    });
    std::fs::write(s.dir.path().join("go"), "").unwrap();
    let (code, said) = s.ended();
    assert_eq!(code, 1, "{said}");
    assert!(
        said.contains("the TypeScript server ended (exit status: 3): stopping the Rust server"),
        "{said}"
    );
    assert!(get(s.port, "/healthz", "").is_none());
}

#[test]
fn the_rust_server_being_killed_stops_the_other_and_says_so() {
    let mut s = start(&["sh", "-c", TS], &[]);
    s.up();
    let rust = children(s.child.id())
        .into_iter()
        .find(|p| {
            std::fs::read_link(format!("/proc/{p}/exe")).is_ok_and(|e| e.ends_with("w1giv-server"))
        })
        .unwrap();
    unsafe { libc::kill(rust, libc::SIGKILL) };
    let (code, said) = s.ended();
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("the Rust server ended (signal: 9"), "{said}");
    assert!(term_seen(s.dir.path()), "{said}");
}

#[test]
fn a_server_that_ignores_sigterm_is_killed_within_the_stop_time() {
    let deaf = r#"trap '' TERM; env > "$0/env.part"; mv "$0/env.part" "$0/env"; while :; do sleep 0.05; done"#;
    let mut s = start(&["sh", "-c", deaf], &[("W1GIV_STOP_WAIT_MS", "300")]);
    s.up();
    let began = Instant::now();
    unsafe { libc::kill(s.child.id() as i32, libc::SIGTERM) };
    let (code, said) = s.ended();
    assert_eq!(code, 0, "{said}");
    assert!(
        began.elapsed() >= Duration::from_millis(2300),
        "killed early"
    );
    assert!(
        said.contains("the TypeScript server did not end in 2 s: killing it"),
        "{said}"
    );
}

#[test]
fn a_command_that_cannot_start_ends_both() {
    let mut s = start(&["/nonexistent/w1giv-ts"], &[]);
    let (code, said) = s.ended();
    assert_eq!(code, 1);
    assert!(
        said.contains("the TypeScript server did not start"),
        "{said}"
    );
    assert!(get(s.port, "/healthz", "").is_none());
}
