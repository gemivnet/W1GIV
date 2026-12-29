//! The station app's log: one line per event, to stdout and to station.log in its home folder (kept to about
//! 3 x 2 MB). Only changes are written (a job that keeps failing the same way logs once), so the file says what happened.
use crate::LockExt;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX: u64 = 2 * 1024 * 1024;

struct State {
    file: Option<PathBuf>,
    quiet: bool,
    last: HashMap<String, String>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(State {
            file: None,
            quiet: false,
            last: HashMap::new(),
        })
    })
}

pub fn log_to(dir: &Path) {
    state().locked().file = Some(dir.join("station.log"));
}

/// Nothing to stdout: for a test that runs the agent thousands of times.
pub fn quiet() {
    state().locked().quiet = true;
}

fn with_suffix(f: &Path, n: u8) -> PathBuf {
    let mut s = f.as_os_str().to_owned();
    s.push(format!(".{n}"));
    PathBuf::from(s)
}

fn rotate(f: &Path) {
    let Ok(md) = std::fs::metadata(f) else { return };
    if md.len() < MAX {
        return;
    }
    // another process may have rotated it: ignore failures
    let (f1, f2, f3) = (with_suffix(f, 1), with_suffix(f, 2), with_suffix(f, 3));
    if f2.exists() {
        let _ = std::fs::rename(&f2, &f3);
    }
    if f1.exists() {
        let _ = std::fs::rename(&f1, &f2);
    }
    let _ = std::fs::rename(f, &f1);
}

/// `2026-12-19T10:00:00.000Z`, as JavaScript's `toISOString`.
pub fn iso_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn log(topic: &str, text: &str) {
    let line = format!("{} {}: {}", iso_now(), topic, text);
    // not println!, which panics when nobody reads stdout any more (a pipe or a session that closed): no log line may
    // end a job, above all not the Halt's or the unkey's
    let (file, quiet) = {
        let s = state().locked();
        (s.file.clone(), s.quiet)
    };
    if !quiet {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    let Some(file) = file else { return };
    rotate(&file);
    // the folder went away: stdout still has it
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// The next `log_change` on this topic is written whatever it says.
pub fn forget(topic: &str) {
    state().locked().last.remove(topic);
}

/// Log only when what a topic says changes.
pub fn log_change(topic: &str, text: &str) {
    {
        let mut s = state().locked();
        if s.last.get(topic).map(String::as_str) == Some(text) {
            return;
        }
        s.last.insert(topic.to_string(), text.to_string());
    }
    log(topic, text);
}
