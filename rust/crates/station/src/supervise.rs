//! `w1giv-station supervise`: keeps the station app running on Windows, where nothing else would start it again before
//! the next logon, and puts the version before back when a new one does not stay up. (Linux has Docker for this.)
use crate::log::log;
use crate::platform::notice_unkey;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct Rules {
    /// The wait before each new start after a crash; past the last one it gives up.
    pub waits: Vec<Duration>,
    /// An app that ran this long stayed up: a new version has passed its trial, and earlier crashes are forgotten.
    pub steady: Duration,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            waits: [30, 30, 120, 600, 600].map(Duration::from_secs).to_vec(),
            steady: Duration::from_secs(120),
        }
    }
}

/// Written by the installer on an update: the version on trial.
pub const ON_TRIAL: &str = "on-trial";
/// The version that did not stay up: not installed again.
pub const FAILED: &str = "failed-version";
const REPLACED: &str = "another app was installed here: this supervisor ends";

/// Every file of `previous` (beside the app) back over the installed ones.
fn put_back(app: &Path, home: &Path) -> bool {
    let Some(dir) = app.parent() else {
        return false;
    };
    let Ok(files) = std::fs::read_dir(dir.join("previous")) else {
        return false;
    };
    let mut any = false;
    for f in files.flatten() {
        match std::fs::copy(f.path(), dir.join(f.file_name())) {
            Ok(_) => any = true,
            Err(e) => {
                log(
                    "supervise",
                    &format!("could not put {:?} back: {e}", f.file_name()),
                );
                return false;
            }
        }
    }
    if any {
        let version = std::fs::read_to_string(home.join(ON_TRIAL)).unwrap_or_default();
        let _ = std::fs::write(home.join(FAILED), version.trim());
        let _ = std::fs::remove_file(home.join(ON_TRIAL));
        log(
            "supervise",
            &format!(
                "version {} did not stay up: the one before is back",
                version.trim()
            ),
        );
    }
    any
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
        // it may have died with the radio keyed: the note it left says where to send the unkey
        let note = std::fs::read_to_string(home.join("keyed")).ok();
        if let Some(port) = note.and_then(|p| p.trim().parse::<u16>().ok()) {
            let _ = tokio::task::spawn_blocking(move || notice_unkey(port)).await;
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
            if on_trial_crashes >= 2 && put_back(app, home) {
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
