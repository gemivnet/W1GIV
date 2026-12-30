//! `W1GIV_RUST_OWNS`: which parts of W1GIV this server runs instead of the TypeScript server (`src/owns.ts`).
//!
//!   sync      the LoTW sync, its nightly schedule with the catch-up and retries, and the certificate inbox watcher.
//!   services  the QRZ Logbook, Club Log, HamQTH and World Radio League syncs, their kicks and run routes (needs sync).
//!   solar     the N0NBH solar fetch loop with its in-memory copy, and `GET /api/solar` (`solar.rs`).
//!   lookup    the QRZ XML session: every lookup that asks QRZ goes through this server (`providers.rs`).
//!   psk       the PSK Reporter polling loop and live MQTT feed with their in-memory state, and `GET /api/psk`
//!             (`psk.rs`, `routes/perf.rs`).
//!   sats      the CelesTrak and SatNOGS fetch loop and the computed satellite passes: `GET /api/sats/passes`,
//!             `/passes/track`, `/next` and the passes of the nets calendar (`sats.rs`).
//!
//! Both servers read the same variable. This one asks the TypeScript server (`GET /api/internal/owns`) at start and
//! refuses to start when it answers with another list; the TypeScript server does the same when this one answers at its
//! start. Once this server serves, nothing about the lists stops it: it is the front door, and the page's Halt goes
//! through it. It keeps asking. A different list, seen twice in a row, means nothing new of an owned unit starts here
//! until the two agree again (a running sync finishes). Two refusals (401, 403, 404) hold every owned unit back the same
//! way: that server may have lost its list as well, or be too old to have one. Anything else (no answer, a cut body) is logged once and asked again. While something is wrong with a unit this server runs, or a difference is proven, it is left in the
//! log (state `owns.rust`), which `/api/health` shows. A server that owns nothing and cannot ask only says so in its
//! own output: it writes nothing to a log that is not affected.

use crate::state::AppState;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::task::AbortHandle;
use w1giv_core::log::iso_from_ms;

pub const UNITS: [&str; 8] = [
    "lookup", "psk", "radio", "sats", "services", "solar", "spots", "sync",
];

/// The units named, sorted; an error for a name that is not a unit.
pub fn owned_units(v: Option<&str>) -> Result<Vec<String>, String> {
    let names: Vec<String> = v
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let bad: Vec<&String> = names
        .iter()
        .filter(|n| !UNITS.contains(&n.as_str()))
        .collect();
    if !bad.is_empty() {
        return Err(format!(
            "W1GIV_RUST_OWNS names {}: the units are {}",
            bad.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            UNITS.join(", ")
        ));
    }
    let mut n = names;
    n.sort();
    n.dedup();
    if n.iter().any(|x| x == "services") && !n.iter().any(|x| x == "sync") {
        return Err("W1GIV_RUST_OWNS names services without sync: the services follow the LoTW sync, so they need it".into());
    }
    Ok(n)
}

/// This server is set to run `unit`.
pub fn configured(app: &AppState, unit: &str) -> bool {
    if app.only {
        return UNITS.contains(&unit);
    }
    owned_units(app.settings.var("W1GIV_RUST_OWNS"))
        .map(|u| u.iter().any(|x| x == unit))
        .unwrap_or(false)
}

/// This server runs `unit` now: set to, and not held back because the other server's list differs.
pub fn owns(app: &AppState, unit: &str) -> bool {
    !held(app, unit) && configured(app, unit)
}

/// A unit's bit in `AppState::owns_held`.
fn bit(unit: &str) -> u8 {
    UNITS.iter().position(|u| *u == unit).map_or(0, |i| 1 << i)
}

/// Nothing new of this unit may start.
pub fn held(app: &AppState, unit: &str) -> bool {
    app.owns_held.load(Ordering::SeqCst) & bit(unit) != 0
}

/// For the loops and timers on their own threads: wait until the unit's work may start again.
pub fn wait_while_held(app: &AppState, unit: &str) {
    while held(app, unit) {
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Which of this server's units a different list holds back: those only one of the two names, and the services with the
/// sync they follow.
fn to_hold(mine: &[String], theirs: &[String]) -> Vec<String> {
    let mut held: Vec<String> = mine
        .iter()
        .filter(|u| !theirs.contains(u))
        .cloned()
        .collect();
    if held.iter().any(|u| u == "sync") && !held.iter().any(|u| u == "services") {
        held.extend(mine.iter().find(|u| *u == "services").cloned());
    }
    held
}

/// Mark `unit`'s loops as started; false when they already are.
pub(crate) fn first_start(app: &AppState, unit: &str) -> bool {
    app.units_started.fetch_or(bit(unit), Ordering::SeqCst) & bit(unit) == 0
}

/// What the TypeScript server said to `GET /api/internal/owns`.
#[derive(Debug, PartialEq, Eq)]
enum Theirs {
    /// A complete, well-formed answer.
    List(Vec<String>),
    /// It answered, and would not say (another token, or none, or a version without the route).
    Refused(u16),
    /// No answer that can be used: nothing there, a server error, a cut or unreadable body.
    NoAnswer(String),
}

/// The list, and what that server itself finds wrong (`ownsProblem`; an older one does not say).
fn parse(body: &[u8]) -> Option<(Vec<String>, Option<String>)> {
    let v = crate::db::js_value(std::str::from_utf8(body).ok()?)?;
    let owns = v
        .get("owns")?
        .as_array()?
        .iter()
        .map(|x| x.as_str().map(String::from))
        .collect::<Option<Vec<_>>>()?;
    let problem = v
        .get("problem")
        .and_then(|p| p.as_str())
        .filter(|p| !p.is_empty())
        .map(String::from);
    Some((owns, problem))
}

/// What `/api/health` says about the two servers, kept here so it is known also while the log is busy.
#[derive(Default)]
pub struct View {
    /// What the TypeScript server said is wrong, in its last answer.
    pub theirs: Option<String>,
    /// This server's notice: the words, and whether to alert.
    pub ours: Option<(String, bool)>,
}

fn ask(url: &str, token: &str) -> (Theirs, Option<String>) {
    let none = |t: Theirs| (t, None);
    let Ok(client) = crate::http::secret_blocking()
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return none(Theirs::NoAnswer("no HTTP client".into()));
    };
    let Ok(r) = client.get(url).header("x-w1giv-internal", token).send() else {
        return none(Theirs::NoAnswer("no answer".into()));
    };
    let status = r.status();
    if status.is_client_error() {
        return none(Theirs::Refused(status.as_u16()));
    }
    if !status.is_success() {
        return none(Theirs::NoAnswer(format!("HTTP {}", status.as_u16())));
    }
    match crate::http::read_blocking(r, crate::http::SMALL, Duration::from_secs(3)) {
        Ok(b) => parse(&b).map_or_else(
            || {
                none(Theirs::NoAnswer(
                    "an answer that is not a list of units".into(),
                ))
            },
            |(list, problem)| (Theirs::List(list), problem),
        ),
        Err(_) => none(Theirs::NoAnswer("a cut answer".into())),
    }
}

/// Whether the two lists are known to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agreed {
    /// They do (or there is no token, and nothing is owned here).
    Yes,
    /// Not known yet: the owned loops wait.
    NotYet,
}

/// At start: a list that is not valid, or one the TypeScript server answers with that differs, stops the start.
/// Asked with an empty list too: the other server may be leaving something to this one.
pub fn check_agree(app: &AppState) -> Result<Agreed, String> {
    // there is nobody to agree with
    if app.only {
        return Ok(Agreed::Yes);
    }
    let mine = owned_units(app.settings.var("W1GIV_RUST_OWNS"))?;
    let Some(token) = app
        .settings
        .var("W1GIV_INTERNAL_TOKEN")
        .filter(|t| !t.is_empty())
    else {
        return if mine.is_empty() {
            Ok(Agreed::Yes)
        } else {
            Err("W1GIV_RUST_OWNS is set, so W1GIV_INTERNAL_TOKEN must be too".into())
        };
    };
    let url = format!("{}/api/internal/owns", app.proxy.base());
    let token = token.to_string();
    // (a thread of its own: the blocking client may not be used inside the async one)
    let (theirs, problem) = std::thread::spawn(move || ask(&url, &token))
        .join()
        .unwrap_or_else(|_| (Theirs::NoAnswer("no answer".into()), None));
    app.owns_view.lock().unwrap().theirs = problem;
    match theirs {
        Theirs::List(t) if t == mine => Ok(Agreed::Yes),
        Theirs::List(t) => Err(differs(&mine, &t)),
        _ => Ok(Agreed::NotYet),
    }
}

fn differs(mine: &[String], theirs: &[String]) -> String {
    let only = |a: &[String], b: &[String]| {
        a.iter()
            .filter(|u| !b.contains(u))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let held = to_hold(mine, theirs);
    // left to this server by the other one, and not run here
    let nobody = theirs
        .iter()
        .filter(|u| !mine.contains(u) || held.contains(u))
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let both = only(mine, theirs);
    let mut s = format!(
        "W1GIV_RUST_OWNS disagrees: this server has \"{}\", the TypeScript server \"{}\"",
        mine.join(","),
        theirs.join(",")
    );
    if !nobody.is_empty() {
        s.push_str(&format!("; {nobody} run nowhere"));
    }
    if !both.is_empty() {
        s.push_str(&format!("; {both} would run in both"));
    }
    s
}

/// What is wrong just now: the words, and whether `/api/health` should alert on it.
type Problem = Option<(String, bool)>;

/// What the watcher knows, fed one answer at a time.
struct Seen {
    mine: Vec<String>,
    agreed: bool,
    /// When the last list came.
    last_good: Option<i64>,
    /// Differing lists in a row, and the last one.
    other: Option<Vec<String>>,
    failures: u32,
    /// 401, 403 or 404 since the last list, however many non-answers came between.
    refusals: u32,
    /// A different list was seen twice in a row, and none that agrees since.
    differs: bool,
    held: Vec<String>,
    problem: Problem,
}

impl Seen {
    /// What to leave in the log: only when a unit is affected (one of ours, or the lists are proven to differ).
    fn notice(&self) -> Problem {
        if self.mine.is_empty() && !self.differs {
            return None;
        }
        self.problem.clone()
    }

    fn take(&mut self, theirs: Theirs) {
        if matches!(theirs, Theirs::List(_)) {
            self.last_good = Some(crate::lotw::now_ms());
        }
        match theirs {
            Theirs::List(t) if t == self.mine => {
                *self = Seen {
                    mine: std::mem::take(&mut self.mine),
                    agreed: true,
                    last_good: self.last_good,
                    other: None,
                    failures: 0,
                    refusals: 0,
                    differs: false,
                    held: vec![],
                    problem: None,
                };
            }
            Theirs::List(t) => {
                self.failures = 0;
                self.refusals = 0;
                if self.other.as_ref() == Some(&t) {
                    self.differs = true;
                    self.held = to_hold(&self.mine, &t);
                    let said = differs(&self.mine, &t);
                    self.problem = Some((
                        if self.held.is_empty() {
                            said
                        } else {
                            format!(
                                "{said}. Nothing new of them starts in this server until the two agree (held back: {})",
                                self.held.join(", ")
                            )
                        },
                        true,
                    ));
                }
                self.other = Some(t);
            }
            Theirs::Refused(status) => {
                self.other = None;
                self.failures = 0;
                self.problem = Some((
                    if status == 404 {
                        "the TypeScript server is too old to say what it leaves to this one (HTTP 404), so it runs everything itself. Give both servers the same version".to_string()
                    } else {
                        format!(
                            "the TypeScript server refuses this server's token (HTTP {status}): what runs where cannot be checked. Give both the same W1GIV_INTERNAL_TOKEN"
                        )
                    },
                    true,
                ));
                // A server that will not say may have lost its list too and run everything itself: two cluster logins,
                // two nightly schedules, double polling. Refused twice, this one holds its units until a list agrees.
                if matches!(status, 401 | 403 | 404) {
                    self.refusals += 1;
                    if self.refusals >= 2 {
                        self.held = self.mine.clone();
                    }
                }
                if !self.held.is_empty()
                    && let Some((p, _)) = &mut self.problem
                {
                    p.push_str(&format!(
                        ". Nothing new starts in this server until the two agree (held back: {})",
                        self.held.join(", ")
                    ));
                }
            }
            Theirs::NoAnswer(why) => {
                self.other = None;
                self.failures += 1;
                // a proven difference or a refusal that holds units stays said. One missed ask is a restart; two in a
                // row are not: an owned unit still waiting for a first answer runs nowhere, and after one, what that
                // server runs has stopped
                if !self.differs && self.failures > 1 && self.agreed && self.held.is_empty() {
                    if !self.mine.is_empty() {
                        let since = self
                            .last_good
                            .map(|t| format!(" since {}", iso_from_ms(t)))
                            .unwrap_or_default();
                        self.problem = Some((
                            format!(
                                "the TypeScript server does not answer{since}: what it runs is stopped"
                            ),
                            true,
                        ));
                    }
                } else if !self.differs
                    && self.failures > 1
                    && !self.agreed
                    && !self.mine.is_empty()
                {
                    self.problem = Some((
                        format!(
                            "the TypeScript server has not confirmed what it leaves to this one ({why}): {} wait here",
                            self.mine.join(", ")
                        ),
                        true,
                    ));
                }
            }
        }
    }
}

/// Leave the notice in the log for `/api/health`, or take it away. A busy log is tried again at the next round.
fn tell(app: &AppState, problem: &Problem) {
    let Some(c) = app.db.open_write() else {
        return;
    };
    let _ = match problem {
        Some((error, alert)) => {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            let v = w1giv_core::jsutil::to_json(
                &serde_json::json!({ "at": iso_from_ms(at), "error": error, "alert": alert }),
            )
            .unwrap_or_default();
            c.execute(
                "INSERT INTO state (k, v) VALUES ('owns.rust', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [&v],
            )
        }
        None => c.execute("DELETE FROM state WHERE k = 'owns.rust'", []),
    };
}

/// From then on: start the owned loops when the lists are first confirmed, hold new work back while they differ, and say
/// what is wrong. It never stops the server. Asked every 10 s (`W1GIV_OWNS_CHECK_MS`), every second until confirmed.
pub fn watch(app: Arc<AppState>, agreed: Agreed, serving: AbortHandle) {
    if app.only {
        return;
    }
    let every = app
        .settings
        .var("W1GIV_OWNS_CHECK_MS")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(10_000);
    let Ok(mine) = owned_units(app.settings.var("W1GIV_RUST_OWNS")) else {
        return;
    };
    let token = app
        .settings
        .var("W1GIV_INTERNAL_TOKEN")
        .filter(|t| !t.is_empty())
        .map(String::from);
    let url = format!("{}/api/internal/owns", app.proxy.base());
    // (held weakly: the owned loops stop when the state is dropped, and this must not keep it)
    let app = Arc::downgrade(&app);
    tokio::spawn(async move {
        let mut seen = Seen {
            mine,
            agreed: agreed == Agreed::Yes,
            // (agreed at the start: that answer was just now)
            last_good: (agreed == Agreed::Yes).then(crate::lotw::now_ms),
            other: None,
            failures: 0,
            refusals: 0,
            differs: false,
            held: vec![],
            problem: None,
        };
        let mut said: Problem = None;
        // whether a notice of ours is in the log
        let mut written = false;
        loop {
            let wait = if seen.agreed { every } else { every.min(1_000) };
            // nothing can be asked without a token: said once a minute, so it stays in view
            let wait = if token.is_some() { wait } else { 60_000 };
            if token.is_none() {
                seen.problem = Some((
                    "this server has no W1GIV_INTERNAL_TOKEN, so it cannot check what the TypeScript server leaves to it".into(),
                    false,
                ));
            } else {
                tokio::time::sleep(Duration::from_millis(wait)).await;
            }
            if serving.is_finished() {
                return;
            }
            if let Some(token) = &token {
                let (url, token) = (url.clone(), token.clone());
                let (theirs, problem) = tokio::task::spawn_blocking(move || ask(&url, &token))
                    .await
                    .unwrap_or_else(|_| (Theirs::NoAnswer("no answer".into()), None));
                if let Some(a) = app.upgrade() {
                    // kept through one missed ask; a silent or refusing server says nothing
                    let mut view = a.owns_view.lock().unwrap();
                    match &theirs {
                        Theirs::List(_) => view.theirs = problem,
                        Theirs::NoAnswer(_) if seen.failures == 0 => {}
                        _ => view.theirs = None,
                    }
                }
                if let Theirs::NoAnswer(why) = &theirs
                    && seen.failures == 0
                {
                    eprintln!(
                        "asking the TypeScript server what it leaves to this one: {why}; asking again"
                    );
                }
                seen.take(theirs);
            }
            let Some(a) = app.upgrade() else { return };
            a.owns_held.store(
                seen.held.iter().fold(0, |m, u| m | bit(u)),
                Ordering::SeqCst,
            );
            if seen.problem != said {
                match &seen.problem {
                    Some((p, _)) => eprintln!("{p}"),
                    None => eprintln!("the two servers agree on what each runs"),
                }
            }
            let notice = seen.notice();
            a.owns_view.lock().unwrap().ours = notice.clone();
            if notice.is_some() || written {
                written = notice.is_some();
                let (b, p) = (a.clone(), notice);
                let _ = tokio::task::spawn_blocking(move || tell(&b, &p)).await;
            }
            said = seen.problem.clone();
            // once confirmed, or once it is proven which units the two agree on: those start (each only once)
            if seen.agreed || seen.differs {
                crate::start_owned(&a);
            }
            drop(a);
            if token.is_none() {
                tokio::time::sleep(Duration::from_millis(wait)).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solar_is_a_unit_of_its_own() {
        assert_eq!(owned_units(Some("solar")).unwrap(), vec!["solar"]);
        assert_eq!(
            owned_units(Some("sync, solar,services")).unwrap(),
            vec!["services", "solar", "sync"]
        );
        let e = owned_units(Some("sync,suns")).unwrap_err();
        assert!(
            e.contains("the units are lookup, psk, radio, sats, services, solar, spots, sync"),
            "{e}"
        );
        assert!(owned_units(Some("services")).is_err());
    }

    fn seen(mine: &[&str]) -> Seen {
        Seen {
            mine: mine.iter().map(|u| u.to_string()).collect(),
            agreed: true,
            last_good: None,
            other: None,
            failures: 0,
            refusals: 0,
            differs: false,
            held: vec![],
            problem: None,
        }
    }

    #[test]
    fn refused_twice_every_unit_is_held() {
        for status in [401, 403, 404] {
            let mut s = seen(&["solar", "spots"]);
            s.take(Theirs::Refused(status));
            assert!(s.held.is_empty(), "once is not twice");
            for _ in 0..3 {
                s.take(Theirs::NoAnswer("gone".into()));
            }
            s.take(Theirs::Refused(status));
            assert_eq!(s.held, ["solar", "spots"], "{status}");
            assert!(
                s.notice()
                    .is_some_and(|(n, a)| a && n.contains("held back: solar, spots"))
            );
            s.take(Theirs::NoAnswer("gone".into()));
            s.take(Theirs::Refused(status));
            assert_eq!(s.held, ["solar", "spots"]);
            s.take(Theirs::List(vec!["solar".into(), "spots".into()]));
            assert!(s.held.is_empty() && s.refusals == 0);
            s.take(Theirs::Refused(status));
            assert!(s.held.is_empty(), "the count starts again");
        }
        // (a refusal of another kind, and a server that owns nothing)
        let mut s = seen(&["spots"]);
        s.take(Theirs::Refused(429));
        s.take(Theirs::Refused(429));
        assert!(s.held.is_empty());
        let mut s = seen(&[]);
        s.take(Theirs::Refused(403));
        s.take(Theirs::Refused(403));
        assert!(s.held.is_empty());
    }

    #[test]
    fn one_missed_answer_is_a_restart_two_are_not() {
        let mut s = seen(&["solar"]);
        let mine = || Theirs::List(vec!["solar".into()]);
        let gone = || Theirs::NoAnswer("x".into());
        for t in [mine(), gone(), mine(), gone(), Theirs::Refused(500), gone()] {
            s.take(t);
            assert!(
                !s.notice().is_some_and(|n| n.0.contains("does not answer")),
                "{:?}",
                s.problem
            );
        }
        s.take(gone());
        assert!(
            s.notice()
                .is_some_and(|(n, a)| a && n.contains("does not answer since 2")),
            "{:?}",
            s.problem
        );
        s.take(mine());
        assert!(s.notice().is_none());
    }

    #[test]
    fn only_a_whole_list_is_a_list() {
        // (an older server says no problem)
        assert_eq!(
            parse(br#"{"owns":["sync"]}"#),
            Some((vec!["sync".into()], None))
        );
        assert_eq!(
            parse(br#"{"owns":[],"problem":null}"#),
            Some((vec![], None))
        );
        assert_eq!(
            parse(br#"{"owns":[],"problem":"the Rust server does not answer"}"#),
            Some((vec![], Some("the Rust server does not answer".into())))
        );
        for bad in [
            &br#"{"owns":["sync""#[..],
            br#"{"owns":[1]}"#,
            br#"{"owns":"sync"}"#,
            br#"{"ok":true}"#,
            b"<html>",
            b"",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_what_differs_is_held_and_the_services_go_with_the_sync() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mine = l(&["services", "solar", "sync"]);
        assert_eq!(to_hold(&mine, &l(&["solar"])), l(&["services", "sync"]));
        assert_eq!(to_hold(&mine, &l(&["services", "sync"])), l(&["solar"]));
        assert_eq!(
            to_hold(&mine, &l(&["solar", "services"])),
            l(&["sync", "services"])
        );
        assert_eq!(to_hold(&mine, &l(&["solar", "sync"])), l(&["services"]));
        let said = differs(&mine, &l(&["psk", "solar"]));
        assert!(said.contains("psk run nowhere"), "{said}");
    }

    #[test]
    fn only_a_different_list_twice_in_a_row_holds_work_back() {
        let mine = vec!["sync".to_string()];
        let mut s = Seen {
            mine: mine.clone(),
            agreed: true,
            last_good: None,
            other: None,
            failures: 0,
            refusals: 0,
            differs: false,
            held: vec![],
            problem: None,
        };
        let other = || Theirs::List(vec![]);
        for t in [
            other(),
            Theirs::NoAnswer("x".into()),
            other(),
            Theirs::Refused(403),
            other(),
        ] {
            s.take(t);
            assert!(!s.differs);
        }
        s.take(other());
        assert!(s.differs);
        // nothing but an agreeing list lifts it
        for t in [Theirs::NoAnswer("x".into()), Theirs::Refused(500), other()] {
            s.take(t);
            assert!(s.differs);
        }
        s.take(Theirs::List(mine));
        assert!(!s.differs && s.held.is_empty() && s.problem.is_none());
    }

    #[test]
    fn a_server_that_owns_nothing_writes_only_a_proven_difference() {
        let mut s = Seen {
            mine: vec![],
            agreed: true,
            last_good: None,
            other: None,
            failures: 0,
            refusals: 0,
            differs: false,
            held: vec![],
            problem: None,
        };
        s.take(Theirs::Refused(403));
        assert!(s.problem.is_some() && s.notice().is_none());
        for _ in 0..2 {
            s.take(Theirs::List(vec!["sync".into()]));
        }
        assert!(s.notice().is_some_and(|(n, _)| n.contains("run nowhere")));
    }
}
