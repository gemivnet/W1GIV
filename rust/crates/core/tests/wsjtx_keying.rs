//! Limits of the rules that decide what a real radio sends, each exactly on its edge: Enable Tx presses, the CQ after a
//! WSJT-X restart, the drive level, the guards and the license.

mod common;

use common::*;
use w1giv_core::privileges::{
    ClassSetting, LicenseClass, UNREADABLE_CLASS, check_privileges, class_setting,
};
use w1giv_core::wsjtx::act::{Act, Outgoing, halt};
use w1giv_core::wsjtx::answer::Marks;
use w1giv_core::wsjtx::cq::{CqEnv, cq_tick, nobody_there, still_calls};
use w1giv_core::wsjtx::cqrun::{RunAsked, RunId};
use w1giv_core::wsjtx::drive::{
    AudioState, EnableFor, Restart, RestartStep, TxMove, drive_step, enable_tx, restart_step,
    resume_cq, take_move,
};
use w1giv_core::wsjtx::guards::{
    Act60, OrphanStep, Orphaned, halt_again_due, held_reason, orphan, orphan_note, orphan_read,
    watch_privileges, watch60,
};
use w1giv_core::wsjtx::link::may_start;
use w1giv_core::wsjtx::status::{DialJob, band_change, status_edges};
use w1giv_core::wsjtx::types::{Instance, Meter, Power60, Sample, Status, TxAcc};

#[test]
fn enable_tx_is_pressed_only_for_what_asked_for_it_and_not_while_held() {
    let mut i = inst(T);
    i.status = Some(calling("K1ABC", "K1ABC N0CALL -05"));
    i.status.as_mut().unwrap().tx_enabled = false;
    let mine = EnableFor {
        born: i.born,
        call: "K1ABC".into(),
    };
    let press =
        |f: Option<&EnableFor>, held, age: f64| enable_tx(Some(T - age), Some(&i), f, held, T).0;
    assert!(press(Some(&mine), false, 0.0));
    assert!(press(Some(&mine), false, 9_999.0));
    assert!(!press(Some(&mine), false, 10_000.0), "asked too long ago");
    assert!(!press(Some(&mine), true, 0.0), "held");
    assert!(!press(None, false, 0.0), "neither a CQ nor an answer");
    let other = EnableFor {
        call: "W1AW".into(),
        ..mine.clone()
    };
    assert!(
        !press(Some(&other), false, 0.0),
        "another station in the DX box"
    );
    let gone = EnableFor {
        born: mine.born + 1,
        ..mine.clone()
    };
    assert!(!press(Some(&gone), false, 0.0), "another WSJT-X");
    let mut cq = i.clone();
    cq.site_cq = Some("CQ N0CALL DM79".into());
    assert!(enable_tx(Some(T), Some(&cq), None, false, T).0);
    assert!(!enable_tx(Some(T), Some(&cq), None, true, T).0);
}

fn restart() -> Restart {
    Restart {
        at: Some(T),
        sent: true,
        resume_cq: Some("CQ N0CALL DM79".into()),
        resume_run: true,
        resume_band: "20M".into(),
    }
}

fn step(mut r: Restart, i: &Instance, held: bool, page: f64, now: f64) -> (RestartStep, Restart) {
    let s = restart_step(&mut r, &[i], held, page, now);
    (s, r)
}

#[test]
fn a_cq_is_called_again_after_a_restart_only_into_the_same_situation_with_somebody_there() {
    let now = T + 30_000.0;
    let at = |now: f64| inst(now);
    let resumes = |i: &Instance, held, now: f64| {
        matches!(
            step(restart(), i, held, now, now).0,
            RestartStep::Resume { run: true, .. }
        )
    };
    assert!(resumes(&at(now), false, now));
    assert!(!resumes(&at(now), true, now), "held");
    assert!(!resumes(&at(now), false, T + 25_000.0), "not back yet");
    assert!(!resumes(&at(now - 5_000.0), false, now), "not heard in 5 s");
    let edits: [fn(&mut Status); 4] = [
        |s| s.tx_enabled = true,
        |s| s.transmitting = true,
        |s| s.dial_hz = 7_074_000.0,
        |s| s.dial_hz = 0.0,
    ];
    for edit in edits {
        let mut i = at(now);
        edit(i.status.as_mut().unwrap());
        assert!(!resumes(&i, false, now));
    }
    // 3 minutes: then the CQ is forgotten
    assert!(resumes(&at(T + 180_000.0), false, T + 180_000.0));
    let (s, r) = step(
        restart(),
        &at(T + 180_001.0),
        false,
        T + 180_001.0,
        T + 180_001.0,
    );
    assert_eq!((s, r.resume_cq), (RestartStep::Nothing, None));
    // nobody at a page: never reported, 150 s ago, or the clock set back
    for page in [f64::NEG_INFINITY, now - 150_001.0, now + 5_001.0] {
        let (s, r) = step(restart(), &at(now), false, page, now);
        assert!(
            matches!(s, RestartStep::Unattended { index: 0, .. }),
            "{page}"
        );
        assert_eq!(r.resume_cq, None);
    }
    for page in [now - 150_000.0, now + 5_000.0] {
        assert!(matches!(
            step(restart(), &at(now), false, page, now).0,
            RestartStep::Resume { .. }
        ));
    }
    let mut i = at(now);
    let sent = resume_cq(&mut i, "CQ N0CALL DM79", true, now);
    assert_eq!(
        sent.send,
        Outgoing::FreeText {
            text: "CQ N0CALL DM79".into(),
            send: true
        }
    );
    assert!(sent.request_enable);
    assert!(i.run.is_some() && i.site_cq.is_some());
}

#[test]
fn a_cq_run_ends_without_a_page_and_its_next_cq_is_checked_again_after_the_move() {
    assert!(nobody_there(f64::NEG_INFINITY, T));
    assert!(!nobody_there(T - 150_000.0, T) && nobody_there(T - 150_001.0, T));
    assert!(!nobody_there(T + 5_000.0, T) && nobody_there(T + 5_001.0, T));
    let mut i = inst(T);
    i.status = Some(status());
    w1giv_core::wsjtx::cq::start_run(&mut i, "CQ N0CALL DM79", T - 40_000.0);
    sent_last(&mut i, "K1ABC N0CALL 73", T - 15_000.0);
    let env = CqEnv {
        crowded: None,
        held: None,
        page_at: T,
        helper_on: true,
    };
    let now = T + 13_500.0;
    i.last_seen = now;
    let acts = cq_tick(&mut i, &env, now, |_, _, _| false);
    let Some(Act::CallCq { run, .. }) = acts.into_iter().next() else {
        panic!("no CQ");
    };
    assert!(still_calls(&i, run));
    assert!(!still_calls(&i, RunId::fresh()), "another run");
    let mut on = i.clone();
    on.status.as_mut().unwrap().tx_enabled = true;
    assert!(!still_calls(&on, run), "Enable Tx came on meanwhile");
    let mut answering = i.clone();
    answering.run.as_mut().unwrap().asked = RunAsked::Answer;
    assert!(!still_calls(&answering, run));
    let mut again = i.clone();
    w1giv_core::wsjtx::cq::start_run(&mut again, "CQ N0CALL DM79", now);
    assert!(!still_calls(&again, run), "started anew");
    i.run = None;
    assert!(!still_calls(&i, run));
}

/// A transmission on 20 m that began at `T`, read at these times (ms after `T`).
fn keyed(at: &[f64], alc: f64, fwd: f64) -> Instance {
    let mut i = inst(T);
    i.status = Some(Status {
        transmitting: true,
        tx_enabled: true,
        ..status()
    });
    i.tx_acc = Some(TxAcc {
        start: T,
        fwd: at.iter().map(|_| fwd).collect(),
        ..TxAcc::default()
    });
    i.meter = Some(Meter {
        at: T + at.last().copied().unwrap_or(0.0),
        set_w: Some(30.0),
        samples: at
            .iter()
            .map(|t| Sample {
                t: T + t,
                alc: Some(alc),
                fwd: Some(fwd),
            })
            .collect(),
        ..Meter::default()
    });
    i
}

fn drive(i: &mut Instance, audio: &mut AudioState, now: f64) -> Option<f64> {
    drive_step(i, audio, &mut None, 0.5, now)
}

#[test]
fn the_drive_moves_on_three_readings_of_this_transmission_once() {
    let now = T + 7_000.0;
    let fresh = |at: &[f64]| drive(&mut keyed(at, 0.9, 20.0), &mut AudioState::default(), now);
    assert_eq!(fresh(&[5_000.0, 6_000.0]), None, "two readings");
    assert_eq!(
        fresh(&[1_000.0, 2_000.0, 3_999.0, 5_000.0, 6_000.0]),
        None,
        "ramp"
    );
    assert!(fresh(&[4_000.0, 5_000.0, 6_000.0]).is_some());
    let mut i = keyed(&[4_000.0, 5_000.0, 6_000.0], 0.9, 20.0);
    let changed = |c| AudioState {
        changed_at: Some(c),
        ..AudioState::default()
    };
    assert_eq!(drive(&mut i, &mut changed(T), now), None, "already changed");
    assert!(drive(&mut i, &mut changed(T - 2_000.0), now).is_some());
    // 0 W is said from the third reading on
    for (n, said) in [(2, false), (3, true)] {
        let at: Vec<f64> = (0..n).map(|k| 4_000.0 + 500.0 * f64::from(k)).collect();
        let mut i = keyed(&at, 0.0, 0.0);
        drive(&mut i, &mut AudioState::default(), T + 6_000.0);
        assert_eq!(i.notice.is_some(), said, "{n} readings");
    }
}

#[test]
fn each_band_gets_the_drive_it_was_left_at() {
    let on = |mut i: Instance, hz: f64| {
        if let Some(s) = i.status.as_mut() {
            s.dial_hz = hz;
        }
        i
    };
    let read = [4_000.0, 5_000.0, 6_000.0];
    let mut a = AudioState::default();
    let step = |i: &mut Instance, a: &mut AudioState, v, now| drive_step(i, a, &mut None, v, now);
    // 40 m is right at 30%; 20 m is short of power there and goes up
    let mut forty = on(keyed(&read, 0.2, 29.0), 7_074_000.0);
    assert_eq!(step(&mut forty, &mut a, 0.3, T + 7_000.0), None);
    let mut twenty = on(keyed(&read, 0.1, 18.0), 14_074_000.0);
    assert_eq!(step(&mut twenty, &mut a, 0.3, T + 7_000.0), Some(0.32));
    assert_eq!(a.stored(), "20M=0.32,40M=0.3");
    // 0 W teaches nothing
    let mut dead = on(keyed(&read, 0.1, 0.0), 14_074_000.0);
    a.changed_at = None;
    assert_eq!(step(&mut dead, &mut a, 0.5, T + 7_000.0), None);
    assert_eq!(a.levels["20M"], 0.32);
    // back to 40 m, on receive: its own level, once
    let mut idle = inst(T);
    idle.status = Some(Status {
        dial_hz: 7_074_000.0,
        ..status()
    });
    assert_eq!(step(&mut idle, &mut a, 0.32, T + 20_000.0), Some(0.3));
    assert_eq!(step(&mut idle, &mut a, 0.32, T + 21_000.0), None, "once");
    // a band not heard of yet keeps the level there is
    let mut ten = on(idle, 28_074_000.0);
    assert_eq!(step(&mut ten, &mut a, 0.3, T + 30_000.0), None);
    // across a restart; what is no level is left out
    let mut b = AudioState::default();
    b.restore("20M=0.32,40M=0.3,15M=x,17M=7,=0.4,");
    assert_eq!(b.levels, a.levels);
    let mut twenty = on(ten, 14_074_000.0);
    assert_eq!(step(&mut twenty, &mut b, 0.3, T + 40_000.0), Some(0.32));
}

#[test]
fn the_tx_frequency_is_asked_of_its_own_wsjtx_between_transmissions() {
    let i = inst(T);
    let ask = || {
        Some(TxMove {
            born: i.born,
            df: 700.0,
            at: T,
        })
    };
    let mut a = ask();
    assert_eq!(take_move(&mut a, &[&i], T + 5_000.0), Some(700.0));
    assert_eq!(a, None);
    let mut a = ask();
    assert_eq!(take_move(&mut a, &[&i], T + 5_001.0), None);
    assert_eq!(a, None, "given up");
    let mut on = i.clone();
    on.status.as_mut().unwrap().transmitting = true;
    let mut a = ask();
    assert_eq!(take_move(&mut a, &[&on], T), None);
    assert!(a.is_some(), "kept until it stops");
    assert_eq!(take_move(&mut a, &[&inst(T)], T), None, "another WSJT-X");
}

#[test]
fn a_silent_wsjtx_is_looked_at_from_40_s_to_10_minutes() {
    let mut i = inst(T);
    i.status.as_mut().unwrap().transmitting = true;
    let look = |o: &mut Orphaned, after: f64| orphan(&i, o, T + after);
    let mut o = Orphaned::default();
    assert!(!look(&mut o, 39_999.0));
    assert!(look(&mut o, 40_000.0));
    assert!(look(&mut o, 600_000.0));
    assert!(!look(&mut o, 600_001.0));
    assert!(
        !orphan(&inst(T), &mut o, T + 40_000.0),
        "it was not transmitting"
    );
    assert_eq!(orphan_read(&mut o, None, Some(false)), OrphanStep::Done);
    assert!(!look(&mut o, 40_000.0), "the radio said it receives");
    assert!(!look(&mut o, 1_000.0));
    assert!(look(&mut o, 40_000.0), "heard of since: a new crash");
}

#[test]
fn a_crashed_wsjtx_is_unkeyed_12_times_and_never_over_what_of_ours_is_keying() {
    for holder in [
        "the SSTV sender",
        "the tune carrier",
        "the tuner",
        "switching a tune carrier off",
        "switching a picture off",
    ] {
        let mut o = Orphaned::default();
        assert_eq!(
            orphan_read(&mut o, Some(holder), Some(true)),
            OrphanStep::Next
        );
        assert_eq!(o, Orphaned::default(), "{holder}");
    }
    for holder in [
        None,
        Some("satellite tracking"),
        Some("the scanner"),
        Some("the noise scan"),
        Some("a memory write"),
    ] {
        let mut o = Orphaned::default();
        assert_eq!(orphan_read(&mut o, holder, Some(true)), OrphanStep::Unkey);
    }
    let mut o = Orphaned::default();
    assert_eq!(orphan_read(&mut o, None, None), OrphanStep::Next);
    for n in 0..12 {
        assert_eq!(
            orphan_read(&mut o, None, Some(true)),
            OrphanStep::Unkey,
            "{n}"
        );
    }
    assert_eq!(orphan_read(&mut o, None, Some(true)), OrphanStep::Done);
    let mut i = inst(T);
    i.status.as_mut().unwrap().transmitting = true;
    assert!(!orphan(&i, &mut o, T + 40_000.0), "given up");
    for (at, said) in [(0.0, 1), (599_999.0, 1), (600_000.0, 2)] {
        orphan_note(&mut i, T + at);
        assert_eq!(i.notices.len(), said, "{at}");
    }
}

#[test]
fn a_halt_is_repeated_until_the_operator_clicks_again_or_halts_again() {
    let then = Marks {
        replied_at: T - 50.0,
        halts: 3,
        calls: 7,
        stop_at: T,
    };
    let now = |halts, calls| Marks {
        replied_at: T + 20.0,
        halts,
        calls,
        ..then
    };
    assert!(
        halt_again_due(&then, &now(3, 7)),
        "a click that only queued"
    );
    assert!(!halt_again_due(&then, &now(3, 8)), "called someone since");
    assert!(!halt_again_due(&then, &now(4, 7)), "a newer Halt");
}

#[test]
fn the_radios_jobs_hold_transmitting() {
    for job in [
        "the scanner",
        "the noise scan",
        "the tune carrier",
        "the tuner",
        "switching a tune carrier off",
        "switching a picture off",
        "a memory write",
        "a memory read",
        "the SSTV sender",
    ] {
        assert_eq!(
            held_reason(None, None, Some(job), T),
            Some(format!("{job} is using the radio"))
        );
    }
    assert_eq!(held_reason(None, None, Some("the watcher"), T), None);
}

/// A job asks again with the rig already its own and ignores the text of its own lease: that is sound only while the
/// transmit lock and a feature's hold are said before the lease.
#[test]
fn the_lock_and_a_features_hold_are_said_before_the_lease() {
    let job = Some("the tune carrier");
    let lock = Some(("the NanoVNA is measuring", T + 1.0));
    assert_eq!(
        held_reason(lock, Some("SSTV"), job, T).as_deref(),
        Some("the NanoVNA is measuring")
    );
    assert_eq!(
        held_reason(lock, None, job, T).as_deref(),
        Some("the NanoVNA is measuring")
    );
    assert_eq!(
        held_reason(None, Some("SSTV"), job, T).as_deref(),
        Some("SSTV")
    );
}

fn halts(acts: &[Act]) -> usize {
    acts.iter().filter(|a| **a == halt(false)).count()
}

#[test]
fn outside_the_license_in_a_transmission_is_halted_on_every_status_and_said_once() {
    let general = class_setting(Some("general"));
    let mut i = inst(T);
    let on = |dial_hz| Status {
        dial_hz,
        transmitting: true,
        tx_enabled: true,
        ..status()
    };
    i.status = Some(on(14_074_000.0));
    for _ in 0..3 {
        assert_eq!(
            halts(&watch_privileges(&mut i, &on(14_000_000.0), general, T)),
            1
        );
    }
    assert_eq!(i.notices.len(), 1);
    // another reason in the same transmission is not said again
    assert_eq!(
        halts(&watch_privileges(&mut i, &on(7_000_000.0), general, T)),
        1
    );
    assert_eq!(i.notices.len(), 1);
    status_edges(&mut i, &status(), T);
    watch_privileges(&mut i, &on(14_000_000.0), general, T);
    assert_eq!(i.notices.len(), 2, "said again for the next transmission");
}

#[test]
fn a_license_that_cannot_be_read_stops_everything_and_none_set_checks_nothing() {
    assert_eq!(class_setting(None), ClassSetting::NotSet);
    assert_eq!(class_setting(Some(" ")), ClassSetting::NotSet);
    assert_eq!(class_setting(Some("genral")), ClassSetting::Unreadable);
    assert_eq!(
        class_setting(Some(" Extra ")),
        ClassSetting::Set(LicenseClass::Extra)
    );
    assert_eq!(
        class_setting(Some("genral")).check_data(14_074_000.0, 14_074_050.0),
        Some(UNREADABLE_CLASS.into())
    );
    assert!(
        class_setting(Some("genral"))
            .check_image(14_230_000.0, 14_230_100.0)
            .is_some()
    );
    let mut i = inst(T);
    let keyed = Status {
        transmitting: true,
        dial_hz: 0.0,
        ..status()
    };
    assert_eq!(
        halts(&watch_privileges(
            &mut i,
            &keyed,
            ClassSetting::Unreadable,
            T
        )),
        1
    );
    assert!(watch_privileges(&mut i, &keyed, ClassSetting::NotSet, T).is_empty());
}

#[test]
fn the_edges_of_219_mhz_and_2390_mhz() {
    let out = |lo: f64, hi: f64| check_privileges(Some(LicenseClass::Extra), lo, hi).is_some();
    assert!(!out(219_000_000.0, 219_000_050.0));
    assert!(out(218_999_999.0, 219_000_049.0));
    assert!(out(215_000_000.0, 215_000_050.0));
    assert!(!out(2_390_000_000.0, 2_390_000_050.0));
    assert!(out(2_389_999_999.0, 2_390_000_049.0));
    assert!(out(2_350_000_000.0, 2_350_000_050.0));
}

#[test]
fn on_60_m_an_unknown_power_stops_only_the_start_or_the_arrival() {
    let on = |dial_hz| Status {
        dial_hz,
        transmitting: true,
        tx_enabled: true,
        ..status()
    };
    let stopped = |was: Status, next: &Status, watts: Option<f64>| {
        let mut i = inst(T);
        i.status = Some(was);
        i.power60 = watts.map(|w| Power60 {
            rid: Some(1),
            watts: Some(w),
            at: T,
        });
        watch60(&mut i, next, 0.0, T)
            .iter()
            .any(|a| *a == Act60::Do(halt(false)))
    };
    let next = on(5_357_000.0);
    assert!(stopped(status(), &next, None), "at the start");
    assert!(stopped(on(0.0), &next, None), "found there only now");
    assert!(!stopped(on(5_357_000.0), &next, None), "one lost reading");
    assert!(
        stopped(on(5_357_000.0), &next, Some(100.0)),
        "over the limit"
    );
    assert!(
        stopped(on(5_357_000.0), &on(5_300_000.0), Some(5.0)),
        "moved off"
    );
}

#[test]
fn a_close_packet_never_starts_an_instance() {
    assert!(!may_start(true, true, None));
    assert!(may_start(true, false, None));
    assert!(!may_start(false, false, None));
}

#[test]
fn a_band_change_is_told_only_after_a_minute_on_the_dial() {
    let told = |since: f64| {
        let mut i = inst(T);
        i.dial_since = Some(since);
        let next = Status {
            dial_hz: 7_074_000.0,
            ..status()
        };
        let job = DialJob {
            job: false,
            freed_ms: f64::INFINITY,
        };
        band_change(&mut i, &next, job, T).is_some()
    };
    assert!(told(T - 60_001.0));
    assert!(!told(T - 60_000.0));
}
