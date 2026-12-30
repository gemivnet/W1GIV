//! `w1giv-station supervise`: keeps the station app running on Windows, where nothing else would start it again before
//! the next logon, and puts the version before back when a new one does not stay up. (Linux has Docker for this.)
use crate::log::log;
use crate::platform::notice_unkey_at;
use crate::watch::unkey_targets;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Rules {
    /// The wait before each new start after a crash; past the last one it gives up.
    pub waits: Vec<Duration>,
    /// An app that ran this long stayed up: a new version has passed its trial, and earlier crashes are forgotten.
    pub steady: Duration,
    /// How long a put back is tried: something may hold a file for a moment.
    pub put_back_for: Duration,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            waits: [30, 30, 120, 600, 600].map(Duration::from_secs).to_vec(),
            steady: Duration::from_secs(120),
            put_back_for: Duration::from_secs(10),
        }
    }
}

/// Written by the installer on an update: the version on trial.
pub const ON_TRIAL: &str = "on-trial";
/// The version that did not stay up: not installed again.
pub const FAILED: &str = "failed-version";
const REPLACED: &str = "another app was installed here: this supervisor ends";

fn beside(dir: &Path, f: &std::ffi::OsStr, end: &str) -> PathBuf {
    let mut name = f.to_os_string();
    name.push(end);
    dir.join(name)
}

/// Every file of `previous` (beside the app) in place of the installed ones: all of them or none. Each is copied beside
/// the old one first and then swapped in by renaming, the program first; a swap that fails is undone.
fn swap_in(dir: &Path, files: &[OsString]) -> std::io::Result<()> {
    for f in files {
        std::fs::copy(dir.join("previous").join(f), beside(dir, f, ".back"))?;
    }
    let mut done: Vec<(&OsString, bool)> = vec![];
    let swapped = files.iter().try_for_each(|f| {
        let had = dir.join(f).exists();
        if had {
            let _ = std::fs::remove_file(beside(dir, f, ".failed"));
            std::fs::rename(dir.join(f), beside(dir, f, ".failed"))?;
        }
        done.push((f, had));
        std::fs::rename(beside(dir, f, ".back"), dir.join(f))
    });
    match swapped {
        Err(e) => {
            for (f, had) in done.iter().rev() {
                if *had {
                    let _ = std::fs::rename(beside(dir, f, ".failed"), dir.join(f));
                }
            }
            Err(e)
        }
        Ok(()) => {
            for f in files {
                // (one that still runs stays until next time)
                let _ = std::fs::remove_file(beside(dir, f, ".failed"));
            }
            Ok(())
        }
    }
}

/// The version before back over the one on trial. The version is noted as failed either way.
async fn put_back(app: &Path, home: &Path, limit: Duration) -> bool {
    let (Some(dir), Some(name)) = (app.parent(), app.file_name()) else {
        return false;
    };
    let Ok(found) = std::fs::read_dir(dir.join("previous")) else {
        return false;
    };
    let mut files: Vec<OsString> = found.flatten().map(|f| f.file_name()).collect();
    if files.is_empty() {
        return false;
    }
    files.sort_by_key(|f| f != name);
    let version = std::fs::read_to_string(home.join(ON_TRIAL)).unwrap_or_default();
    let version = version.trim();
    if let Err(e) = std::fs::write(home.join(FAILED), version) {
        log(
            "supervise",
            &format!("could not note the version that failed: {e}"),
        );
    }
    let began = Instant::now();
    while let Err(e) = swap_in(dir, &files) {
        if began.elapsed() >= limit {
            log(
                "supervise",
                &format!("could not put the version before back: {e}"),
            );
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let _ = std::fs::remove_file(home.join(ON_TRIAL));
    log(
        "supervise",
        &format!("version {version} did not stay up: the one before is back"),
    );
    true
}

/// The installed file, as far as telling whether it was replaced goes.
fn stamp(app: &Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(app).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Run `app args` until it ends on purpose (exit 0), `stop` says so, or it has crashed too often.
pub async fn supervise(
    app: &Path,
    args: &[String],
    home: &Path,
    rules: &Rules,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> i32 {
    let (mut crashes, mut on_trial_crashes) = (0usize, 0);
    loop {
        let began = Instant::now();
        let started = stamp(app);
        let mut child = match tokio::process::Command::new(app).args(args).spawn() {
            Ok(c) => Some(c),
            Err(e) => {
                log(
                    "supervise",
                    &format!("could not start {}: {e}", app.display()),
                );
                None
            }
        };
        let status = match &mut child {
            None => None,
            Some(c) => {
                let mut passed = false;
                loop {
                    tokio::select! {
                        s = c.wait() => break s.ok(),
                        _ = tokio::time::sleep(rules.steady), if !passed => {
                            passed = true;
                            let _ = std::fs::remove_file(home.join(ON_TRIAL));
                        }
                        _ = stop.wait_for(|s| *s) => {
                            // it has the same notice on Windows; elsewhere it is passed on
                            #[cfg(unix)]
                            if let Some(pid) = c.id() {
                                // SAFETY: kill(2) with a pid number and a signal number.
                                unsafe { libc::kill(pid as i32, libc::SIGTERM); }
                            }
                            let _ = tokio::time::timeout(Duration::from_secs(40), c.wait()).await;
                            return 0;
                        }
                    }
                }
            }
        };
        if status.is_some_and(|s| s.success()) || *stop.borrow() {
            return 0;
        }
        // a guarded rigctld is reached through the app only, so since it died nothing can unkey: the key comes off now,
        // noted or not, at the hidden address and at the port the note names (one of the two may be stale)
        for a in unkey_targets(home) {
            let _ = tokio::task::spawn_blocking(move || notice_unkey_at(&a.host, a.port)).await;
        }
        let ran = began.elapsed();
        let mut put_back_now = false;
        log(
            "supervise",
            &format!(
                "the station app ended ({status:?}) after {} s",
                ran.as_secs()
            ),
        );
        if ran >= rules.steady {
            crashes = 0;
        } else if home.join(ON_TRIAL).exists() {
            on_trial_crashes += 1;
            if on_trial_crashes >= 2 && put_back(app, home, rules.put_back_for).await {
                crashes = 0;
                put_back_now = true;
            }
        }
        // Another installer put another app here (an older one does not end this process first), and starts it
        // itself: two apps on one radio otherwise. An update of ours ends this process, or leaves the trial note.
        let replaced = || stamp(app) != started && !home.join(ON_TRIAL).exists() && !put_back_now;
        if replaced() {
            log("supervise", REPLACED);
            return 0;
        }
        let Some(wait) = rules.waits.get(crashes) else {
            log(
                "supervise",
                "it keeps ending: not started again until the next logon",
            );
            return 1;
        };
        crashes += 1;
        tokio::select! {
            _ = tokio::time::sleep(*wait) => {}
            _ = stop.wait_for(|s| *s) => return 0,
        }
        if replaced() {
            log("supervise", REPLACED);
            return 0;
        }
    }
}
