//! The tune jobs (`tune`, `tuner`, `keepUnkeying`, auto-tune and `tuneFeature` of `src/features/tune.ts`).

use super::rig_client::{Link, RigClient, send_unheard};
use super::rig_lease::{Lease, lk, same_address};
use super::rig_tune::{Ctl, Point, TuneAsk, Tuned, press_tuner, run_tune};
use super::rig_vfo::{PTT_FRESH, read_live, read_ptt, says_receiving, unkey_confirmed};
use super::rig_watch::radio_on;
use super::{
    Done, Fail, JobLink, R, acquire, acquire_at, active_rig, bad, db, may_transmit, nap, real_ms,
    state_get, state_set, target,
};
use crate::state::AppState;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::privileges::{ClassSetting, LicenseClass, UNREADABLE_CLASS, class_setting};
use w1giv_core::qso::band_edges;
use w1giv_core::radio::{band_max_power, band_of_hz, on_phone, parse_address, sweep_freqs};
use w1giv_core::rigs::js_number;

/// Where a rigctld is.
pub type At = (String, u32);

/// A tune carrier job on the air now.
struct Running {
    rig: i64,
    /// The rigctld it was started on: the carrier is there, whatever the radio list says by now.
    at: Option<At>,
    stopped: AtomicBool,
    done: Arc<Done>,
    /// The unkeys a Halt or the watchdog have under way for this job: the radio is let go only after them.
    offs: Mutex<Vec<Arc<Done>>>,
}

impl Running {
    /// Wait for those unkeys: one still under way would cut the next tune.
    fn wait_offs(&self) {
        // (every unkey ends by itself, at its sockets' time limits: the long bound is only against a fault)
        let end = Instant::now() + Duration::from_secs(600);
        let all = lk(&self.offs).clone();
        for d in all {
            d.wait(end.saturating_duration_since(Instant::now()));
        }
    }
}

/// A radio watched for a key command that had no answer.
#[derive(Clone)]
struct Late {
    rig: i64,
    at: At,
    /// The radio said it receives after the last Halt's own unkey: Halt has nothing to warn of, the watch goes on.
    confirmed: bool,
}

#[derive(Default)]
pub struct TuneState {
    busy: AtomicBool,
    running: Mutex<Vec<Arc<Running>>>,
    /// Rigs whose carrier could not be switched off, until it is, with where they were last reached.
    stuck: Mutex<Vec<(i64, Option<At>)>>,
    /// Rigs another job has keyed (an SSTV picture with the station app): no tune starts meanwhile.
    others: Mutex<Vec<i64>>,
    /// Rigs being switched off that are to be watched for a late carrier too, once they have said they receive.
    watch_wanted: Mutex<Vec<i64>>,
    /// Rigs whose key command had no answer, watched a while: it may still be carried out.
    late: Mutex<Vec<Late>>,
    /// The marks in the log are read and written under this.
    marks: Mutex<()>,
    /// The log could not be read at the start: whether a carrier was left on is not known yet.
    unread: AtomicBool,
    /// Bumped to cancel a pending auto-tune.
    auto: AtomicU64,
}

impl TuneState {
    pub fn stuck(&self) -> Vec<i64> {
        lk(&self.stuck).iter().map(|s| s.0).collect()
    }

    /// A carrier being switched off is on this rig, or was keyed at this address.
    pub(crate) fn stuck_on(&self, rig: i64, at: &At) -> bool {
        lk(&self.stuck)
            .iter()
            .any(|s| s.0 == rig || s.1.as_ref().is_some_and(|a| same_address(a, at)))
    }

    /// A tune, a sweep or the tuner is at work (not only a carrier being switched off).
    pub fn going(&self) -> bool {
        self.busy.load(Ordering::SeqCst) || self.going_elsewise()
    }

    /// A job that is not a tune has a radio keyed.
    fn going_elsewise(&self) -> bool {
        let stuck = self.stuck();
        lk(&self.others).iter().any(|r| !stuck.contains(r))
    }

    /// A key command with no answer is being waited out, and no Halt has had the radio's word since.
    pub(crate) fn late_unheard(&self) -> bool {
        lk(&self.late).iter().any(|l| !l.confirmed)
    }

    /// Rigs another job says it keyed, and has not said it is over.
    pub fn others(&self) -> Vec<i64> {
        lk(&self.others).clone()
    }

    pub fn ticket(&self) -> u64 {
        self.auto.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn cancel_auto(&self) {
        self.auto.fetch_add(1, Ordering::SeqCst);
    }
}

/// A job on the running list until this is dropped: Halt unkeys it, and its mark stays while the radio is stuck.
pub(crate) struct Watched {
    app: Arc<AppState>,
    run: Arc<Running>,
}

impl Watched {
    fn enter(app: &Arc<AppState>, rig: i64, at: Option<At>) -> Watched {
        let run = Arc::new(Running {
            rig,
            at,
            stopped: AtomicBool::new(false),
            done: Arc::default(),
            offs: Mutex::default(),
        });
        lk(&app.radio.tune.running).push(run.clone());
        Watched {
            app: app.clone(),
            run,
        }
    }
}

/// A job that switches something on which may key (the noise scan putting the tuner back): remembered, and on the list
/// Halt unkeys, until the answer is dropped. Err: do not switch it on.
pub(crate) fn watched(app: &Arc<AppState>, rig: i64, at: Option<At>) -> R<Watched> {
    let w = Watched::enter(app, rig, at);
    mark(app, rig)?;
    Ok(w)
}

impl Watched {
    /// Set by a Halt: nothing more is keyed.
    pub(crate) fn stopped(&self) -> &AtomicBool {
        &self.run.stopped
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        // every unkey of a Halt first: one still under way would cut the next job
        self.run.wait_offs();
        lk(&self.app.radio.tune.running).retain(|r| !Arc::ptr_eq(r, &self.run));
        self.run.wait_offs();
        unmark(&self.app, self.run.rig);
        self.run.done.set();
    }
}

/// One tune at a time: freed when dropped.
struct Busy(Arc<AppState>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.radio.tune.busy.store(false, Ordering::SeqCst);
    }
}

fn take_slot(app: &Arc<AppState>) -> Option<Busy> {
    (!app.radio.tune.busy.swap(true, Ordering::SeqCst)).then(|| Busy(app.clone()))
}

/// The tune slot for `rig`. A carrier being switched off on another radio is no reason to refuse.
fn busy(app: &Arc<AppState>, rig: i64) -> R<Busy> {
    if app.radio.tune.unread.load(Ordering::SeqCst) {
        return bad(
            "the log cannot be read yet, so it is not known whether a tune carrier is still on",
        );
    }
    if app.radio.tune.stuck().contains(&rig) {
        return bad(
            "the server is still switching off a tune carrier: wait until the radio answers, or switch it off",
        );
    }
    // (asked with the slot taken, so a job that joins meanwhile is seen by one of the two)
    match take_slot(app) {
        Some(b) if !app.radio.tune.going_elsewise() => Ok(b),
        _ => bad("a tune is already running"),
    }
}

fn tell(app: &AppState, text: &str, level: &str) {
    tracing::warn!("{text}");
    if let Some(h) = app.radio.hub() {
        h.note(text, Some(level));
    }
}

/// The rigs remembered in the log as keyed. `tune.keyed` holds one (all the TypeScript server reads and writes, so it
/// still understands the log after a change back), `tune.keyed.more` the others.
fn read_marks(app: &AppState) -> R<Vec<i64>> {
    let mut all = vec![];
    for k in ["tune.keyed", "tune.keyed.more"] {
        for x in state_get(app, k)?.unwrap_or_default().split(',') {
            let n = jsutil::number(x);
            if n.fract() == 0.0 && n != 0.0 && !all.contains(&(n as i64)) {
                all.push(n as i64);
            }
        }
    }
    Ok(all)
}

/// Both rows in one statement: a server that dies keeps all or nothing.
fn write_marks(app: &AppState, all: &[i64]) -> R<()> {
    let text = |r: &[i64]| r.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let n = all.len().min(1);
    db(app)?.execute(
        "INSERT INTO state (k, v) VALUES ('tune.keyed', ?1), ('tune.keyed.more', ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        [text(&all[..n]), text(&all[n..])],
    )?;
    Ok(())
}

/// Remember that `rig` is keyed, before it is. Err: nothing may be keyed.
pub(crate) fn mark(app: &AppState, rig: i64) -> R<()> {
    let _one = lk(&app.radio.tune.marks);
    let saved = read_marks(app).and_then(|mut all| {
        if !all.contains(&rig) {
            all.push(rig);
        }
        write_marks(app, &all)
    });
    saved.map_err(|e| {
        tracing::warn!("tune.keyed was not saved: {}", e.message());
        Fail::Refused(NOT_MARKED.into())
    })
}

const NOT_MARKED: &str = "the log could not be written, so nothing was keyed (a radio that is keyed has to be remembered first): try again";

/// A radio that may be keyed already (a rescue): remembered if it still is when the log lets us write.
fn mark_stuck(app: &AppState, rig: i64) {
    let _one = lk(&app.radio.tune.marks);
    if !app.radio.tune.stuck().contains(&rig) {
        return;
    }
    let saved = read_marks(app).and_then(|mut all| {
        if !all.contains(&rig) {
            all.push(rig);
        }
        write_marks(app, &all)
    });
    if let Err(e) = saved {
        tracing::warn!("tune.keyed was not saved: {}", e.message());
    }
}

/// The job on `rig` is over: forgotten, unless something else still has it keyed. Never stands in the way of switching
/// anything off.
pub(crate) fn unmark(app: &AppState, rig: i64) {
    let _one = lk(&app.radio.tune.marks);
    let t = &app.radio.tune;
    if t.stuck().contains(&rig)
        || t.others().contains(&rig)
        || lk(&t.late).iter().any(|l| l.rig == rig)
        || lk(&t.running).iter().any(|r| r.rig == rig)
    {
        return;
    }
    let saved = read_marks(app).and_then(|mut all| {
        all.retain(|r| *r != rig);
        write_marks(app, &all)
    });
    if let Err(e) = saved {
        tracing::warn!("tune.keyed was not saved: {}", e.message());
    }
}

/// Where the rig is reached now: what was read last, else the log.
fn address(app: &AppState, rig: i64) -> Option<At> {
    match app.radio.cached(rig) {
        Some(t) => t.rigctld(),
        None => target(app, rig).ok().flatten().and_then(|t| t.rigctld()),
    }
}

/// Unkey on connections of their own, read back: at [`addresses`]. Said when the radio does not confirm it; true when
/// the first of them did.
fn take_off(app: &AppState, rig: i64, at: Option<At>) -> bool {
    let all = addresses(app, rig, at);
    let off =
        |(host, port): &At| unkey_confirmed(&RigClient::new(host, *port, super::timeout(app)));
    // at once: a dead address must not delay the live radio
    let confirmed = super::beside(
        || {
            if let Some(o) = all.get(1) {
                off(o);
            }
        },
        || all.first().is_some_and(off),
    );
    if !confirmed {
        tracing::error!("the tune carrier on rig {rig} may still be on");
        tell(
            app,
            "The radio has not confirmed that the tune carrier is off. Check the radio.",
            "bad",
        );
    }
    confirmed
}

/// Sets a flag when its thread ends, however it ends.
pub(crate) struct Finished(pub Arc<Done>);

impl Drop for Finished {
    fn drop(&mut self) {
        self.0.set();
    }
}

/// Every tune carrier comes off: each unkey goes at once on a thread and a connection of its own. Returns without
/// waiting for any of them; the flags are set as they end. With no thread to be had, a plain `T 0` goes to every address
/// and none is waited for: the job, the watch or the rescue that has each radio reads it back.
pub fn unkey_all(app: &Arc<AppState>) -> Vec<Arc<Done>> {
    app.radio.tune.cancel_auto();
    let mut wanted: Vec<(i64, Option<At>, Arc<Done>)> = vec![];
    let new = |all: &mut Vec<(i64, Option<At>, Arc<Done>)>, rig: i64, at: Option<At>| {
        let done = Arc::new(Done::default());
        all.push((rig, at, done.clone()));
        done
    };
    let stuck = lk(&app.radio.tune.stuck).clone();
    for (rig, at) in stuck {
        new(&mut wanted, rig, at);
    }
    for l in lk(&app.radio.tune.late).iter_mut() {
        l.confirmed = false;
        new(&mut wanted, l.rig, Some(l.at.clone()));
    }
    // (under the list's lock: a job that leaves it has all of its unkeys to wait for. Nothing slow is done under it)
    let mut stop = vec![];
    for r in lk(&app.radio.tune.running).iter() {
        let done = new(&mut wanted, r.rig, r.at.clone());
        lk(&r.offs).push(done);
        stop.push(r.clone());
    }
    // the gate is held while a keying command is written: never waited for with the list locked
    for r in stop {
        app.radio
            .gate
            .with(|| r.stopped.store(true, Ordering::SeqCst));
    }
    let mut here = vec![];
    for (rig, at, done) in &wanted {
        let (app2, rig2, at2, done2) = (app.clone(), *rig, at.clone(), done.clone());
        let spawned = std::thread::Builder::new()
            .name("halt-carrier".into())
            .spawn(move || {
                let _finished = Finished(done2);
                if take_off(&app2, rig2, at2) {
                    heard_late(&app2, rig2, true);
                }
            });
        if let Err(e) = spawned {
            tracing::error!("halt-carrier: no thread ({e}), so T 0 is sent and not waited for");
            here.push((*rig, at.clone(), done.clone()));
        }
    }
    for (rig, at, done) in here {
        for (host, port) in addresses(app, rig, at) {
            send_unheard(&host, port, "T 0");
        }
        done.set();
    }
    wanted.into_iter().map(|w| w.2).collect()
}

/// Where the carrier was started, and where the rig is now if that is another place. No log is waited for when one is
/// known.
fn addresses(app: &AppState, rig: i64, at: Option<At>) -> Vec<At> {
    let now = app.radio.cached(rig).and_then(|t| t.rigctld());
    let first = at.or_else(|| address(app, rig));
    let other = now.filter(|n| !first.as_ref().is_some_and(|f| same_address(f, n)));
    first.into_iter().chain(other).collect()
}

/// The end of every tune job on the air now.
pub fn running_done(app: &AppState) -> Vec<Arc<Done>> {
    lk(&app.radio.tune.running)
        .iter()
        .map(|r| r.done.clone())
        .collect()
}

/// Wait for the tune jobs that are still on the air, until `end` at most.
pub fn wait_tunes(app: &AppState, end: Instant) {
    let running = lk(&app.radio.tune.running).clone();
    for r in running {
        r.done.wait(end.saturating_duration_since(Instant::now()));
    }
}

fn may_be_on(what: &str) -> String {
    format!(
        "The radio did not confirm that {what} is off, and it may still be transmitting. Switch it off at the radio. The site keeps trying to stop it. If it is already off, the site lets go once it answers again, or when the rig is taken off rigctld."
    )
}
const CARRIER: &str = "a tune carrier";
const GONE: &str = "A radio that may still be transmitting was removed or taken off rigctld. Check it and switch it off at the radio. The site tries its last address for a minute.";
const MOVED: &str = "The address of a radio that may still be transmitting was changed. Check it and switch it off at the radio. The site goes on trying the old address, and gives that up after a minute only once the radio at the new address says it receives.";
const GAVE_UP_MOVED: &str = "The old address did not confirm that its radio receives. The one at the new address says it receives, and the site has stopped trying. Check the old one.";
const GAVE_UP: &str = "The radio that was removed did not confirm that it receives, and the site has stopped trying. Check it.";

/// The carrier may be on and the job is over: keep trying on fresh connections, for as long as it takes, until the radio
/// itself says it is receiving; nothing else may use the rig meanwhile (the lease goes with it). `at` is where it was
/// keyed, and that is where the word has to come from: a rig whose address was changed is unkeyed there too, but only
/// the old one clears it. A rig removed or taken off rigctld is tried at the old one for another minute, then let go
/// with a notice. One moved to another address is let go so only once the radio there has itself said it receives; it
/// is asked first, and sent `T 0` unless it says it receives.
fn keep_unkeying(
    app: &Arc<AppState>,
    rig: i64,
    lease: Option<Lease>,
    what: &'static str,
    at_start: bool,
    mut at: Option<At>,
    late: bool,
) {
    {
        let mut s = lk(&app.radio.tune.stuck);
        if s.iter().any(|s| s.0 == rig) {
            // the one at it watches for a late carrier too
            if late {
                lk(&app.radio.tune.watch_wanted).push(rig);
            }
            return;
        }
        s.push((rig, at.clone()));
    }
    if !at_start {
        tell(app, &may_be_on(what), "bad");
    }
    let app = app.clone();
    let caller = std::thread::current().id();
    // no thread to be had: the caller does the unkeying itself, and is held until the radio receives
    super::aside("rescue", move || {
        // (then nobody comes after to put it in the log: here, before the first unkey)
        if std::thread::current().id() == caller {
            mark_stuck(&app, rig);
        }
        let lease = lease;
        let mut reached = false;
        let mut look = at_start;
        let mut told = !at_start;
        let mut logged = !at_start;
        let mut gone: Option<Instant> = None;
        let (mut removed, mut moved_to) = (false, None);
        let most = super::env_ms(&app, "W1GIV_LAST_ADDRESS_MS", 60_000.0, 100.0);
        // after a restart the last server's `T 0` may still be in Hamlib's memory
        if at_start {
            nap(PTT_FRESH, || app.radio.stopping());
        }
        loop {
            if app.radio.stopping() {
                return; // tune.keyed stays: the next start goes on trying
            }
            // (a log that cannot be read just now changes nothing)
            if let Ok(t) = target(&app, rig) {
                let now = t.and_then(|t| t.rigctld());
                if at.is_none() && now.is_some() {
                    at = now.clone();
                    if let Some(s) = lk(&app.radio.tune.stuck).iter_mut().find(|s| s.0 == rig) {
                        s.1 = at.clone();
                    }
                }
                removed = now.is_none();
                moved_to = now
                    .clone()
                    .filter(|n| !at.as_ref().is_some_and(|a| same_address(a, n)));
                if !removed && moved_to.is_none() {
                    gone = None;
                } else if gone.is_none() && !look {
                    // (not before the radio was asked: one that receives needs no notice)
                    gone = Some(Instant::now());
                    if at.is_some() {
                        tell(&app, if removed { GONE } else { MOVED }, "bad");
                        told = true;
                    }
                }
            }
            let Some(old) = at.clone() else {
                break; // there is nothing to reach
            };
            let client = |(host, port): &At| RigClient::new(host, *port, super::timeout(&app));
            // after a restart the radio may long be receiving: asked first, so nothing of WSJT-X's is cut
            if std::mem::take(&mut look) && says_receiving(&client(&old)) {
                reached = true;
                break;
            }
            let unkey = |a: &At| {
                let c = client(a);
                let went = match c.command("T 0") {
                    Ok(_) => true,
                    Err(e) => e.said_no(), // refused, not lost: ask anyway
                };
                went && says_receiving(&c)
            };
            // the new address may be another radio: asked, and unkeyed only if it says it transmits
            let new_receives = AtomicBool::new(false);
            let off = super::beside(
                || {
                    if let Some(new) = &moved_to {
                        let ok = match read_ptt(&client(new)).as_deref() {
                            Some("0") => true,
                            // (one that cannot be read may be transmitting)
                            _ => unkey(new),
                        };
                        new_receives.store(ok, Ordering::SeqCst);
                    }
                },
                || unkey(&old),
            );
            // after a restart: in the server's log at once, on the page once somebody can see it
            if !off && !std::mem::replace(&mut logged, true) {
                tracing::warn!("{}", may_be_on(what));
            }
            if !told
                && !off
                && let Some(h) = app.radio.hub().filter(|h| h.status().is_some())
            {
                h.note(&may_be_on(what), Some("bad"));
                told = true;
            }
            if off {
                let it = what.replacen("a ", "the ", 1);
                tell(
                    &app,
                    &format!(
                        "The radio answers again and {it} is off. Check its frequency and power before transmitting."
                    ),
                    "warn",
                );
                reached = true;
                break;
            }
            if gone.is_some_and(|g| g.elapsed() >= most)
                && (removed || new_receives.load(Ordering::SeqCst))
            {
                tell(&app, if removed { GAVE_UP } else { GAVE_UP_MOVED }, "bad");
                break;
            }
            nap(Duration::from_millis(1000), || app.radio.stopping());
        }
        // on the late list before it leaves the stuck one
        let mut lease = lease;
        let mut watch = at.filter(|_| reached);
        loop {
            let mut stuck = lk(&app.radio.tune.stuck);
            let wanted = late || lk(&app.radio.tune.watch_wanted).contains(&rig);
            if let Some(at) = watch.take_if(|_| wanted) {
                drop(stuck);
                watch_late(&app, rig, at, lease.take(), false);
                continue;
            }
            lk(&app.radio.tune.watch_wanted).retain(|r| *r != rig);
            stuck.retain(|r| r.0 != rig);
            break;
        }
        unmark(&app, rig);
        drop(lease);
    });
}

/// A key command (`T 1`, TUNE) that had no answer may be carried out long after its job ended, on a radio that has just
/// said it receives. The rig stays held and its PTT is read for another while; a carrier that comes on is taken off. The
/// watch ends only on the radio's word, after its time, that it receives. A radio that will not stop is handed to the
/// rescue at once, one that says nothing when the time is up.
fn watch_late(app: &Arc<AppState>, rig: i64, at: At, lease: Option<Lease>, tuner: bool) {
    lk(&app.radio.tune.late).push(Late {
        rig,
        at: at.clone(),
        confirmed: false,
    });
    // (a rescue has the name of what it switches off already)
    let picture = lease.as_ref().is_some_and(|l| l.is(PICTURE_RESCUE));
    if let Some(l) = lease.as_ref().filter(|_| !picture) {
        l.rename(RESCUE);
    }
    let app = app.clone();
    let long = super::env_ms(&app, "W1GIV_LATE_MS", 30_000.0, 100.0);
    super::aside("late", move || {
        let c = RigClient::new(&at.0, at.1, super::timeout(&app));
        let until = Instant::now() + long;
        let forget = || lk(&app.radio.tune.late).retain(|l| l.rig != rig);
        loop {
            if app.radio.stopping() {
                return; // tune.keyed stays: the next start unkeys
            }
            // (no answer says nothing either way: asked again)
            let (mut heard, stays_on) = match read_ptt(&c).as_deref() {
                Some("0") => (true, false),
                Some(_) => {
                    heard_late(&app, rig, false);
                    if tuner {
                        let _ = c.command("T 0");
                        let _ = c.command("U TUNER 0");
                    }
                    let off = unkey_confirmed(&c);
                    if off {
                        tell(
                            &app,
                            "The radio transmitted late, after a command that got no answer, and was switched back to receive. Check it.",
                            "warn",
                        );
                    }
                    // it answers, and still transmits: the rescue has it at once
                    let on = !off && read_ptt(&c).is_some_and(|v| v != "0");
                    (off, on)
                }
                None => (false, false),
            };
            if stays_on || Instant::now() >= until {
                // one lost answer at the very end is no alarm
                for _ in 0..3 {
                    if heard || stays_on || app.radio.stopping() {
                        break;
                    }
                    nap(Duration::from_millis(500), || app.radio.stopping());
                    if let Some(v) = read_ptt(&c) {
                        heard = v == "0";
                        break;
                    }
                }
                if app.radio.stopping() {
                    return;
                }
                if heard {
                    break;
                }
                // on the stuck list before it leaves this one
                let what = if picture { "its transmitter" } else { CARRIER };
                keep_unkeying(&app, rig, lease, what, false, Some(at.clone()), false);
                forget();
                mark_stuck(&app, rig);
                return;
            }
            nap(Duration::from_millis(500), || app.radio.stopping());
        }
        forget();
        unmark(&app, rig);
        drop(lease);
    });
}

/// What the radio being watched said, or did not.
fn heard_late(app: &AppState, rig: i64, receives: bool) {
    for l in lk(&app.radio.tune.late).iter_mut() {
        if l.rig == rig {
            l.confirmed = receives;
        }
    }
}

/// Another job of this unit (the noise scan's tuner, an SSTV picture) left a radio that may be on the air: it is handed
/// to the same rescue as a stuck tune.
pub fn rescue(app: &Arc<AppState>, rig: i64, at: Option<At>) {
    rescue_with(app, rig, at, None);
}

/// [`rescue`] by a job that still holds the rig: the rig is never free in between.
pub(crate) fn rescue_with(app: &Arc<AppState>, rig: i64, at: Option<At>, lease: Option<Lease>) {
    rescue_as(app, rig, at, lease, RESCUE, false);
}

/// [`rescue_with`] for an SSTV picture. `late`: its key command got no answer, so the radio is watched for a while
/// after it has said it receives, as after a tune's.
pub(crate) fn rescue_picture(
    app: &Arc<AppState>,
    rig: i64,
    at: Option<At>,
    lease: Option<Lease>,
    late: bool,
) {
    rescue_as(app, rig, at, lease, PICTURE_RESCUE, late);
}

fn rescue_as(
    app: &Arc<AppState>,
    rig: i64,
    at: Option<At>,
    lease: Option<Lease>,
    name: &'static str,
    late: bool,
) {
    // (someone else may have the rig by now: the carrier still has to come off)
    let lease = lease.or_else(|| acquire_at(app, rig, at.clone(), name).ok());
    if let Some(l) = &lease {
        l.rename(name);
    }
    // on the stuck list before the log is waited for: Halt has to find it
    keep_unkeying(app, rig, lease, "its transmitter", false, at, late);
    mark_stuck(app, rig);
}

const RESCUE: &str = "switching a tune carrier off";
const PICTURE_RESCUE: &str = "switching a picture off";

/// A job that keys a radio some other way (an SSTV picture): no tune starts meanwhile, Halt's answer counts it, and the
/// radio is remembered over a restart until [`keying_over`].
/// Err when the note could not be written: then nothing may be keyed.
pub fn keying(app: &AppState, rig: i64) -> R<()> {
    {
        let mut o = lk(&app.radio.tune.others);
        if !o.contains(&rig) {
            o.push(rig);
        }
    }
    mark(app, rig).inspect_err(|_| lk(&app.radio.tune.others).retain(|r| *r != rig))
}

/// That job is over and the radio receives (or nothing was keyed), or a [`rescue`] has it now. The note of another
/// radio stays.
pub fn keying_over(app: &AppState, rig: i64) {
    lk(&app.radio.tune.others).retain(|r| *r != rig);
    unmark(app, rig);
}

/// At the start: the last run died in the middle of a tune, so its carrier may still be on. A log that cannot be read
/// is asked again until it can.
pub fn resume_unkeying(app: &Arc<AppState>) {
    match read_marks(app) {
        Ok(all) => all.into_iter().for_each(|rig| resume(app, rig)),
        Err(e) => {
            tracing::warn!("tune.keyed cannot be read yet: {}", e.message());
            app.radio.tune.unread.store(true, Ordering::SeqCst);
            let app = app.clone();
            super::aside("unkey-unread", move || {
                while !app.radio.stopping() {
                    nap(Duration::from_millis(1000), || app.radio.stopping());
                    if let Ok(all) = read_marks(&app) {
                        all.into_iter().for_each(|rig| resume(&app, rig));
                        app.radio.tune.unread.store(false, Ordering::SeqCst);
                        return;
                    }
                }
            });
        }
    }
}

fn resume(app: &Arc<AppState>, rig: i64) {
    let t = target(app, rig);
    let at = if matches!(t, Ok(None)) {
        // the rig is gone: its mark would push a live rig to `tune.keyed.more`, which the TypeScript cannot see. An
        // address still known (the CW list's) is tried first, the way of any removed rig
        let known = app.radio.cached(rig).and_then(|t| t.rigctld()).or_else(|| {
            let morse = lk(&app.radio.morse);
            morse.get(&rig).and_then(|m| m.unstopped.first().cloned())
        });
        if known.is_none() {
            tell(
                app,
                "A radio that was keyed has been removed and cannot be reached. Check it, and switch it off at the radio if it is transmitting.",
                "bad",
            );
            unmark(app, rig);
            return;
        }
        known
    } else {
        // (a rig taken off rigctld since: the address is still in its row)
        t.ok().flatten().and_then(|t| parse_address(&t.address))
    };
    let lease = acquire_at(app, rig, at.clone(), RESCUE).ok();
    keep_unkeying(app, rig, lease, CARRIER, true, at, false);
}

/// The class set in Settings, or "not set". What cannot be read refuses: a settings file, or a class that is none of
/// the list (nobody can say where this station may transmit).
pub(crate) fn set_class(app: &AppState) -> R<ClassSetting> {
    let Ok(set) = app.settings.checked_now("W1GIV_LICENSE_CLASS") else {
        return bad(UNREADABLE_CLASS);
    };
    match class_setting(set.as_deref()) {
        ClassSetting::Unreadable => bad(UNREADABLE_CLASS),
        set => Ok(set),
    }
}

/// The operator's license class: the one set in Settings, else what the FCC build says.
pub(crate) fn class_of(app: &AppState) -> R<Option<String>> {
    match set_class(app)? {
        ClassSetting::Unreadable => bad(UNREADABLE_CLASS),
        ClassSetting::Set(set) => Ok(match set {
            LicenseClass::Technician => Some("Technician".into()),
            LicenseClass::General => Some("General".into()),
            LicenseClass::Advanced => Some("Advanced".into()),
            LicenseClass::Extra => Some("Amateur Extra".into()),
            LicenseClass::Other => None,
        }),
        ClassSetting::NotSet => fcc_class(app),
    }
}

/// Why nothing may be keyed when the class would come from the FCC data and that cannot be worked out (the same words
/// as the TypeScript server's).
const UNREADABLE_FCC: &str = "the license class cannot be read from the FCC license data or stations.yaml, so the server cannot check where you may transmit. Choose your class in Settings.";

/// What the FCC license data on disk says, when there is any. None: no data installed, no station profile, or the
/// callsign is not in it. What is there and cannot be read refuses.
fn fcc_class(app: &AppState) -> R<Option<String>> {
    let Some(dir) = app
        .settings
        .var("W1GIV_LICENSES_DIR")
        .map(jsutil::trim)
        .filter(|d| !d.is_empty())
    else {
        return Ok(None);
    };
    // a file that is not there holds no profiles; one that cannot be looked at or read is another matter
    let there = match std::fs::metadata(&app.stations_path) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return bad(UNREADABLE_FCC),
    };
    if !there {
        return Ok(None);
    }
    let Some(stations) = app.stations() else {
        return bad(UNREADABLE_FCC);
    };
    let Some(call) = stations
        .first()
        .and_then(|s| s.callsign.split('/').next())
        .filter(|c| !c.is_empty())
    else {
        return Ok(None);
    };
    match crate::routes::lookup::fcc_license_class(dir, call) {
        Ok(class) => Ok(class),
        Err(()) => bad(UNREADABLE_FCC),
    }
}

/// The watchdog: the carrier comes off even if the job hangs.
fn watchdog(app: &Arc<AppState>, run: &Arc<Running>, after: Duration) -> R<()> {
    let (watched, a) = (run.clone(), app.clone());
    let spawned = std::thread::Builder::new().spawn(move || {
        if !watched.done.wait(after) {
            a.radio
                .gate
                .with(|| watched.stopped.store(true, Ordering::SeqCst));
            let off = Arc::new(Done::default());
            lk(&watched.offs).push(off.clone());
            let _finished = Finished(off);
            let _ = take_off(&a, watched.rig, watched.at.clone());
        }
    });
    match spawned {
        Ok(_) => Ok(()),
        Err(e) => {
            tracing::error!("watchdog: no thread ({e})");
            bad("the server could not start the watch over the carrier, so nothing was keyed")
        }
    }
}

struct Rig {
    id: i64,
    max: Option<f64>,
    model: String,
    at: Option<At>,
}

fn rig(app: &AppState) -> R<Rig> {
    let t = match active_rig(app)? {
        Some(id) => target(app, id)?,
        None => None,
    };
    let Some(t) = t else {
        return bad("no active rig");
    };
    Ok(Rig {
        at: t.rigctld(),
        id: t.id,
        max: t.max_power.filter(|m| *m != 0.0),
        model: t.model,
    })
}

fn halt_auto(app: &AppState) {
    if let Some(h) = app.radio.hub() {
        h.halt_auto();
    }
}

/// The hold a tune honours, asked with the rig already ours: our own lease is one of the things that holds
/// (`guards::held_reason`, which names the lease only when nothing else holds).
pub(super) fn held_besides(app: &AppState, owner: &str) -> Option<String> {
    let ours = format!("{owner} is using the radio");
    super::held_for_tune(app).filter(|why| *why != ours)
}

/// `POST /api/tune`. `seen` is the halt count when the request came in.
pub fn tune(app: &Arc<AppState>, b: &Map<String, Value>, seen: u64) -> R<Value> {
    may_transmit(app)?;
    let rig = rig(app)?;
    let Some(max) = rig.max else {
        return bad("set this rig's max power first, so watts can be turned into its power level");
    };
    let num = |k: &str, d: f64| match b.get(k) {
        None | Some(Value::Null) => d,
        Some(v) => js_number(v),
    };
    let watts = num("watts", 10.0);
    let most = 25f64.min(max);
    if !(watts >= 1.0 && watts <= most) {
        return bad(format!(
            "watts: 1 to {} (tuning needs little power)",
            ns(most)
        ));
    }
    let seconds = num("seconds", 3.0);
    if !(1.0..=10.0).contains(&seconds) {
        return bad("seconds: 1 to 10");
    }
    let mode = match b.get("mode") {
        None | Some(Value::Null) => "RTTY".into(),
        Some(v) => v
            .as_str()
            .map_or_else(|| w1giv_core::rigs::stringify(v), String::from)
            .to_uppercase(),
    };
    if !["RTTY", "FM", "AM"].contains(&mode.as_str()) {
        return bad("mode: RTTY, FM, AM");
    }
    let mut freqs = None;
    if b.contains_key("lo") || b.contains_key("hi") {
        let get = |k: &str| b.get(k).map_or(f64::NAN, js_number);
        let (lo, hi, n) = (get("lo"), get("hi"), num("points", 5.0));
        let band = band_of_hz(lo);
        let (true, Some(band)) = (lo > 100_000.0 && hi > lo && band == band_of_hz(hi), band) else {
            return bad("lo and hi: two frequencies in one band");
        };
        if !(n.fract() == 0.0 && (2.0..=9.0).contains(&n)) {
            return bad("points: 2 to 9");
        }
        if seconds > 4.0 {
            return bad("a sweep keys up to 4 seconds a point");
        }
        // keep the carrier (and its sidebands) off the band edges
        let e = band_edges(band);
        freqs = Some(sweep_freqs(
            e.map_or(lo, |e| lo.max(e.0 * 1e6 + 3000.0)),
            e.map_or(hi, |e| hi.min(e.1 * 1e6 - 3000.0)),
            n as usize,
        ));
    }
    radio_on(app, rig.id)?;
    let slot = busy(app, rig.id)?;
    if let Some(why) = super::held_for_tune(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    let lease = acquire(app, rig.id, "the tune carrier")?;
    // again, with the rig taken: what began to hold meanwhile looks for the lease, so one of the two sees the other
    if let Some(why) = held_besides(app, "the tune carrier") {
        return bad(format!("transmitting is held: {why}"));
    }
    // so WSJT-X does not key up in the middle
    halt_auto(app);
    let ended = Watched::enter(app, rig.id, rig.at.clone());
    let run = ended.run.clone();
    let job = JobLink::new(app, rig.id);
    let mut out = Tuned::default();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<()> {
        let c = job.link()?;
        mark(app, rig.id)?; // a server that dies now switches the carrier off when it starts again
        let hz = match &freqs {
            Some(f) => f[0],
            None => read_live(&*c)?.freq,
        };
        let top = band_max_power(&rig.model, Some(max), Some(hz)).unwrap_or(max);
        let class = class_of(app)?;
        let ask = TuneAsk {
            freqs: freqs.clone(),
            mode: &mode,
            level: jsutil::round((watts / top) * 1000.0) / 1000.0,
            seconds,
            watts,
            class: class.as_deref(),
            gain: super::rig_set::gain(app),
        };
        let points = freqs.as_ref().map_or(1, Vec::len) as f64;
        watchdog(
            app,
            &run,
            Duration::from_millis((points * (seconds + 3.0) * 1000.0 + 5000.0) as u64),
        )?;
        let ctl = Ctl {
            gate: &app.radio.gate,
            seen,
            stopped: &run.stopped,
        };
        run_tune(&*c, &ask, &ctl, &mut out)
    }));
    job.close();
    run.wait_offs();
    // on the stuck list before it leaves the running one: at no moment is the carrier in neither (`unconfirmed`)
    if out.stuck() {
        keep_unkeying(
            app,
            rig.id,
            Some(lease),
            CARRIER,
            false,
            rig.at.clone(),
            out.late,
        );
    } else if let Some(at) = rig.at.clone().filter(|_| out.late) {
        watch_late(app, rig.id, at, Some(lease), false);
    } else {
        drop(lease);
    }
    drop(slot);
    drop(ended);
    match ran {
        Ok(r) => r?,
        Err(_) => return Err(Fail::Other("the tune failed".into())),
    }
    let at = iso_from_ms(real_ms());
    let f0 = out.points.first().map_or(0.0, |p| p.freq);
    let band = band_of_hz(f0).unwrap_or("").to_string();
    let points = Value::Array(out.points.iter().map(Point::json).collect());
    let mut r = Map::new();
    r.insert("at".into(), json!(at));
    r.insert("band".into(), json!(band));
    r.insert("mode".into(), json!(mode));
    r.insert("watts".into(), json!(watts));
    r.insert("points".into(), points.clone());
    r.insert("warnings".into(), json!(out.warnings));
    // a busy log must not turn a finished tune into an error
    if !band.is_empty() {
        let text = w1giv_core::rigs::stringify(&Value::Object(r.clone()));
        let saved = state_set(app, &format!("tune.{band}"), &text).and_then(|()| {
            db(app)?.execute(
                "INSERT OR REPLACE INTO perf_tune (at, band, mode, watts, points) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![w1giv_core::adif::iso_ms(&at), band.to_uppercase(), mode, watts, w1giv_core::rigs::stringify(&points)],
            )?;
            Ok(())
        });
        if let Err(e) = saved {
            out.warnings
                .push(format!("This reading was not saved: {}", e.message()));
            r.insert("warnings".into(), json!(out.warnings));
        }
    }
    Ok(Value::Object(r))
}

/// `POST /api/tune/tuner` and auto-tune.
/// `band`: what the radio must be on, when it was not a person who pressed.
pub fn tuner(app: &Arc<AppState>, seen: u64, band: Option<&str>) -> R<Value> {
    may_transmit(app)?;
    let rig = rig(app)?;
    radio_on(app, rig.id)?;
    let slot = busy(app, rig.id)?;
    if let Some(why) = super::held_for_tune(app) {
        return bad(format!("transmitting is held: {why}"));
    }
    let lease = acquire(app, rig.id, "the tuner")?;
    if let Some(why) = held_besides(app, "the tuner") {
        return bad(format!("transmitting is held: {why}"));
    }
    halt_auto(app);
    let ended = Watched::enter(app, rig.id, rig.at.clone());
    let run = ended.run.clone();
    let job = JobLink::new(app, rig.id);
    let (stuck, late) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
    let limit = super::env_ms(app, "W1GIV_TUNER_MS", 20_000.0, 100.0);
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> R<_> {
        let c = job.link()?;
        // a server that dies now switches the carrier off when it starts again
        mark(app, rig.id)?;
        let ctl = Ctl {
            gate: &app.radio.gate,
            seen,
            stopped: &run.stopped,
        };
        let class = class_of(app)?;
        watchdog(app, &run, limit + Duration::from_secs(5))?;
        press_tuner(&*c, class.as_deref(), band, &ctl, limit, &stuck, &late)
    }));
    job.close();
    run.wait_offs();
    // whatever the outcome: a carrier not confirmed off keeps the rig until it is. (On the stuck list before the job
    // leaves the running one, as for a tune.)
    if stuck.get() {
        keep_unkeying(
            app,
            rig.id,
            Some(lease),
            CARRIER,
            false,
            rig.at.clone(),
            late.get(),
        );
    } else if let Some(at) = rig.at.clone().filter(|_| late.get()) {
        watch_late(app, rig.id, at, Some(lease), true);
    } else {
        drop(lease);
    }
    drop(slot);
    drop(ended);
    let p = match got {
        Ok(p) => p?,
        Err(_) => return Err(Fail::Other("the tune failed".into())),
    };
    Ok(
        json!({ "at": iso_from_ms(real_ms()), "swr": p.swr, "fwd": p.fwd, "keyed": p.keyed, "warnings": p.warnings }),
    )
}

const AUTO_TUNE_BANDS: [&str; 10] = [
    "160M", "80M", "40M", "30M", "20M", "17M", "15M", "12M", "10M", "6M",
];

/// Never in WSPR or FST4W, whose band hopping runs unattended.
pub fn auto_tune_wanted(band: &str, mode: &str, on: bool) -> bool {
    let m = mode.to_uppercase();
    on && AUTO_TUNE_BANDS.contains(&band.to_uppercase().as_str())
        && !(m.starts_with("WSPR") || m.starts_with("FST4W"))
}

fn auto_on(app: &AppState) -> bool {
    state_get(app, "tune.auto").is_ok_and(|v| v.as_deref() != Some("0"))
}

pub fn get_auto(app: &AppState) -> R<Value> {
    Ok(json!({ "on": state_get(app, "tune.auto")?.as_deref() != Some("0") }))
}

pub fn set_auto(app: &AppState, b: &Value) -> R<Value> {
    let on = b.get("on") != Some(&Value::Bool(false));
    state_set(app, "tune.auto", if on { "1" } else { "0" })?;
    if !on {
        app.radio.tune.cancel_auto();
    }
    Ok(json!({ "on": on }))
}

/// WSJT-X moved to another band: press the radio's TUNE once the band has held for 3 s and nothing transmits. The hub
/// calls this (`bandListeners`); `band` is upper case.
pub fn band_changed(app: &Arc<AppState>, band: &str, mode: &str) {
    let me = app.radio.tune.ticket();
    band_changed_at(app, band, mode, me, app.radio.gate.seen())
}
pub fn band_changed_at(app: &Arc<AppState>, band: &str, mode: &str, me: u64, seen: u64) {
    if !auto_tune_wanted(band, mode, auto_on(app)) {
        return;
    }
    let (app, band) = (app.clone(), band.to_string());
    let after = super::env_ms(&app, "W1GIV_AUTOTUNE_MS", 3000.0, 100.0);
    let spawned = std::thread::Builder::new().spawn(move || {
        let current =
            || app.radio.tune.auto.load(Ordering::SeqCst) == me && app.radio.gate.seen() == seen;
        nap(after, || !current() || app.radio.stopping());
        if !current() || app.radio.stopping() {
            return;
        }
        let Some(h) = app.radio.hub() else { return };
        if h.crowded() {
            return;
        }
        let Some(st) = h.status() else { return };
        if !band_of_hz(st.dial_hz).is_some_and(|b| b.eq_ignore_ascii_case(&band)) || st.transmitting
        {
            return;
        }
        let low = band.to_lowercase();
        // a voice frequency (a spot, a memory): a carrier there lands on somebody's contact
        if on_phone(st.dial_hz) {
            h.note(
                &format!(
                    "Not auto-tuned: {} MHz is a voice frequency. Press Tune when it is clear.",
                    jsutil::to_fixed(st.dial_hz / 1e6, 3)
                ),
                None,
            );
            return;
        }
        match tuner(&app, seen, Some(&band)) {
            Ok(r) => {
                let still = r["warnings"].as_array().and_then(|w| {
                    let has = |t: &str| w.iter().filter_map(Value::as_str).find(|w| w.contains(t));
                    has("may still be transmitting").or_else(|| has("tuner was switched off"))
                });
                if let Some(still) = still {
                    h.note(&format!("Auto-tune on {low}: {still}."), Some("bad"));
                } else if r["keyed"] != true {
                    h.note(
                        &format!("Auto-tune on {low}: the radio did not transmit. Press Tune."),
                        Some("warn"),
                    );
                } else {
                    let swr = r["swr"].as_f64();
                    let s = swr.map_or(String::new(), |s| {
                        format!(": SWR {}", jsutil::to_fixed(s, 1))
                    });
                    h.note(
                        &format!("Auto-tuned on {low}{s}."),
                        swr.filter(|s| *s >= 2.0).map(|_| "warn"),
                    );
                }
            }
            Err(e) => h.note(
                &format!("Auto-tune on {low} failed: {}", e.message()),
                Some("warn"),
            ),
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("not auto-tuned: no thread ({e})");
    }
}
