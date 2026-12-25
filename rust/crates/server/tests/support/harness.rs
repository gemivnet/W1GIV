//! Shared by the differential tests: start the TypeScript server (seeded, with the shared internal token) and the
//! fakes, and find the repository.
#![allow(dead_code)]

use regex::Regex;
use rusqlite::{Connection, types::ValueRef};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;

pub const TOKEN: &str = "invented-internal-token-0001";

pub struct Proc {
    pub child: Child,
    pub port: u16,
    pub db: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

/// A Rust server of this test process, stopped with its scenario. Left running, it goes on asking the address of its
/// TypeScript server what it leaves to it, and the next fake to be given that port gets the question in its log.
pub struct Server(pub tokio::task::JoinHandle<()>);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

pub fn support() -> PathBuf {
    root().join("rust/crates/server/tests/support")
}

pub fn first_line(child: &mut Child) -> Value {
    // the first line that is JSON (the TypeScript server may print other things first)
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        if out.read(&mut b).unwrap() == 0 {
            panic!(
                "the process ended without a ready line: {:?}",
                String::from_utf8_lossy(&line)
            );
        }
        if b[0] == b'\n' {
            if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                // the rest of the output is read and dropped, or the process would block on a full pipe
                std::thread::spawn(move || {
                    let mut sink = Vec::new();
                    let _ = out.read_to_end(&mut sink);
                });
                return v;
            }
            line.clear();
        } else {
            line.push(b[0]);
        }
    }
}

pub fn start_ts(work: &Path, serve_only: bool, env: &BTreeMap<String, String>) -> Proc {
    use std::os::unix::process::CommandExt;
    let r = root();
    let mut child = Command::new(r.join("node_modules/.bin/tsx"))
        .arg(support().join("seed-and-serve.ts"))
        .arg(work)
        .current_dir(&r)
        .env("W1GIV_SEED_SERVICES", "0")
        .env("W1GIV_SEED_SERVE_ONLY", if serve_only { "1" } else { "0" })
        .env("W1GIV_INTERNAL_TOKEN", TOKEN)
        .env("W1GIV_SEED_ENV", serde_json::to_string(env).unwrap())
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start tsx");
    let v = first_line(&mut child);
    Proc {
        child,
        port: v["port"].as_u64().unwrap() as u16,
        db: v["db"].as_str().unwrap().into(),
    }
}

/// The schedule test sets this: a retry is an hour ahead, and its clock time reads to the minute.
pub static WIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Times within ten minutes of now are one value.
pub fn mask(text: &str) -> String {
    let wide = WIDE.load(std::sync::atomic::Ordering::SeqCst);
    let window = if wide { 4 * 3_600_000 } else { 600_000 };
    let text = if wide {
        static AT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"at \d\d:\d\d UTC").unwrap());
        AT.replace_all(text, "at <time> UTC").into_owned()
    } else {
        text.to_string()
    };
    // "waiting until 17:11 UTC": a minute may turn between the two sides' writes
    // (compiled once: a debug build spends minutes compiling them again for every cell of every table)
    static WAITING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"waiting until \d\d:\d\d UTC").unwrap());
    static SIDE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/(ts|rust)/(backup|inbox)/").unwrap());
    static SIGNING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/w1giv-upload-[A-Za-z0-9]+/").unwrap());
    let text = WAITING
        .replace_all(&text, "waiting until <time> UTC")
        .into_owned();
    let text = text.as_str();
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{3})?Z").unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    // the folder TQSL signs in has a random name
    // each side has its own folder
    let text = SIDE.replace_all(text, "/SIDE/$2/").into_owned();
    let text = SIGNING.replace_all(&text, "/w1giv-upload-X/").into_owned();
    RE.replace_all(
        &text,
        |c: &regex::Captures| match w1giv_core::adif::iso_ms(&c[0]) {
            Some(t) if (t - now).abs() < window => "<now>".to_string(),
            // a day of overlap, as Club Log's `since`
            Some(t) if (t - (now - 86_400_000)).abs() < window => "<now-1d>".to_string(),
            _ => c[0].to_string(),
        },
    )
    .into_owned()
}

pub fn canon(v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Null | ValueRef::Blob(_) => "N".into(),
        ValueRef::Integer(i) => format!("i{i}"),
        ValueRef::Real(f) if f == f.trunc() => format!("i{}", f as i64),
        ValueRef::Real(f) => format!("r{f}"),
        ValueRef::Text(t) => format!("s:{}", mask(&String::from_utf8_lossy(t))),
    }
}

pub fn table_rows(c: &Connection, t: &str) -> Vec<String> {
    let order = if c
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ? AND sql LIKE '%WITHOUT ROWID%'",
            [t],
            |_| Ok(()),
        )
        .is_ok()
    {
        "1"
    } else {
        "rowid"
    };
    rows_of(c, &format!("SELECT * FROM \"{t}\" ORDER BY {order}"))
}

/// The rows of a query, each value in its [`canon`] form.
pub fn rows_of(c: &Connection, sql: &str) -> Vec<String> {
    let mut st = c.prepare(sql).unwrap();
    let n = st.column_count();
    let mut q = st.query([]).unwrap();
    let mut out = vec![];
    while let Some(r) = q.next().unwrap() {
        out.push(
            (0..n)
                .map(|i| canon(r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"),
        );
    }
    out
}

pub fn compare_dbs(a: &Path, b: &Path, skip: &[&str]) -> Result<(), String> {
    let open = |p: &Path| {
        Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    };
    let (ca, cb) = (open(a), open(b));
    let names: Vec<String> = ca
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    for t in names {
        if skip.contains(&t.as_str()) {
            continue;
        }
        let (x, y) = (table_rows(&ca, &t), table_rows(&cb, &t));
        if x != y {
            let i = (0..x.len().max(y.len()))
                .find(|i| x.get(*i) != y.get(*i))
                .unwrap();
            return Err(format!(
                "table {t}: {} rows (TypeScript) vs {} (Rust); first differing row {i}:\n  TypeScript {}\n  Rust       {}",
                x.len(),
                y.len(),
                x.get(i).map(String::as_str).unwrap_or("(none)"),
                y.get(i).map(String::as_str).unwrap_or("(none)")
            ));
        }
    }
    Ok(())
}
