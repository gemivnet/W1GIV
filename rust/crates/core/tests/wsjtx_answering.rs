//! Limits of the rules that decide whom the server answers or calls by itself, each exactly on its edge.

mod common;

use common::*;
use w1giv_core::wsjtx::act::{Act, Outgoing};
use w1giv_core::wsjtx::answer::{
    Disturb, Marks, MoveStep, MoveWait, OTHER, SlotWait, WaitStep, answer, may_press_enable,
};
use w1giv_core::wsjtx::boost::{Active, Boost, RadioNow, ReportSent};
use w1giv_core::wsjtx::contact::{
    Decided, LateEnv, React, cq_auto_go, react, reply_go, still_wanted,
};
use w1giv_core::wsjtx::cq::{QueueEnv, queue_tick};
use w1giv_core::wsjtx::cqrun::{CqRun, CqStep, RunAsked, cq_next, newest_caller};
use w1giv_core::wsjtx::logged::{add_logged, logged_again, signed_off, wants73};
use w1giv_core::wsjtx::queue::{QueueStep, Queued, contact_on, queue_next};
use w1giv_core::wsjtx::types::{AutoReplies, Instance, Logged, Sent, Status, Wait};

fn env(replied_at: f64) -> LateEnv {
    LateEnv {
        stop_at: f64::NEG_INFINITY,
        replied_at,
        page_at: f64::NEG_INFINITY,
        halts: 0,
        calls: 0,
        held: None,
    }
}

/// We called K1ABC at `tried`, and its report arrives now.
fn late(tried: f64) -> Instance {
    let mut i = inst(T);
    i.tried.insert("K1ABC|20M".into(), tried);
    i.decodes.push(heard("N0CALL K1ABC -07", T));
    i
}

fn answers(i: &mut Instance, e: &LateEnv) -> bool {
    matches!(react(i, e, T), React::Do(a) if a.iter().any(|x| matches!(x, Act::Answer(_))))
}

#[test]
fn a_late_answer_is_taken_for_5_minutes_and_not_after_stop_cq() {
    // the click is too old for a call out of the blue: only the earlier call counts
    let e = env(T - 400_000.0);
    assert!(answers(&mut late(T - 300_000.0), &e));
    assert!(!answers(&mut late(T - 300_001.0), &e));
    let mut i = late(T - 60_000.0);
    i.no_cold_at = Some(T - 30_000.0);
    assert!(
        !answers(&mut i, &e),
        "Stop CQ since, and not the contact it left"
    );
    i.status.as_mut().unwrap().dx_call = "K1ABC".into();
    assert!(answers(&mut i, &e), "the contact it left");
}

#[test]
fn a_late_answer_needs_a_click_in_the_last_10_minutes_or_a_run_that_has_not_left_them() {
    let called = || late(T - 60_000.0);
    assert!(answers(&mut called(), &env(T - 600_000.0)));
    assert!(!answers(&mut called(), &env(T - 600_001.0)));
    let mut i = called();
    i.run = Some(run());
    assert!(answers(&mut i.clone(), &env(T - 600_001.0)), "a run is on");
    i.run.as_mut().unwrap().dropped.push("K1ABC".into());
    assert!(
        !answers(&mut i, &env(T - 600_001.0)),
        "left for a newer caller"
    );
}

#[test]
fn only_a_fresh_sure_decode_to_us_from_somebody_else_is_answered() {
    let e = env(T - 1_000.0);
    let edits: [fn(&mut Instance); 4] = [
        |i| i.decodes[0].d.is_new = false,
        |i| i.decodes[0].d.off_air = true,
        |i| i.decodes[0].d.low_confidence = true,
        |i| i.status = None,
    ];
    for edit in edits {
        let mut i = late(T - 60_000.0);
        edit(&mut i);
        assert_eq!(react(&mut i, &e, T), React::Nothing);
    }
    let mut i = late(T - 60_000.0);
    i.decodes[0].call = Some(ME.into());
    i.tried.insert("N0CALL|20M".into(), T - 60_000.0);
    assert_eq!(react(&mut i, &e, T), React::Nothing, "our own call");
}

fn replies(n: u32) -> Option<AutoReplies> {
    Some(AutoReplies {
        dx: "K1ABC".into(),
        n,
    })
}

#[test]
fn one_station_is_answered_four_times_by_itself() {
    let e = env(T - 1_000.0);
    for (n, more) in [(3, true), (4, false)] {
        let mut i = late(T - 60_000.0);
        i.auto_replies = replies(n);
        assert_eq!(answers(&mut i, &e), more, "late answer after {n}");
        let mut i = waiting();
        i.auto_replies = replies(n);
        let r = react(&mut i, &e, T);
        assert_eq!(
            matches!(r, React::Reply { .. }),
            more,
            "wait after {n}: {r:?}"
        );
    }
}

/// Our last try went out; K1ABC answers inside its two slots.
fn waiting() -> Instance {
    let mut i = inst(T);
    i.wait = Some(Wait {
        dx: "K1ABC".into(),
        since: T - 20_000.0,
        until: T + 10_000.0,
        last: "K1ABC N0CALL DM79".into(),
        replied: false,
    });
    i.decodes.push(heard("N0CALL K1ABC -07", T));
    i
}

#[test]
fn a_call_out_of_the_blue_is_taken_only_within_5_minutes_of_a_click_with_nothing_stopped_since() {
    let cold = || {
        let mut i = inst(T);
        i.decodes.push(heard("N0CALL K1ABC DM65", T));
        i
    };
    assert!(answers(&mut cold(), &env(T - 300_000.0)));
    assert!(!answers(&mut cold(), &env(T - 300_001.0)));
    assert!(!answers(&mut cold(), &env(f64::NEG_INFINITY)));
    let mut i = cold();
    i.no_cold_at = Some(T - 500.0);
    assert!(
        !answers(&mut i, &env(T - 1_000.0)),
        "Stop CQ since the click"
    );
    let mut i = cold();
    i.stopped_at = Some(T - 500.0);
    assert!(
        !answers(&mut i, &env(T - 1_000.0)),
        "stopped since the click"
    );
}

/// Our RR73 went out a period ago and their 73 has not come: a new caller is answered at once.
#[test]
fn a_caller_after_our_rr73_does_not_wait_for_the_73() {
    let after = |ours: &str| {
        let mut i = inst(T);
        i.status.as_mut().unwrap().dx_call = "W1AW".into();
        i.sent.push(Sent {
            utc: String::new(),
            message: ours.into(),
            df: 1500,
            at: T - 27_000.0,
        });
        i.decodes.push(heard("N0CALL K1ABC DM65", T));
        i
    };
    let clicked = env(T - 120_000.0);
    assert!(answers(&mut after("W1AW N0CALL RR73"), &clicked));
    assert!(answers(&mut after("W1AW N0CALL 73"), &clicked));
    assert!(
        !answers(&mut after("W1AW N0CALL R-07"), &clicked),
        "mid-contact"
    );
}

#[test]
fn an_answer_decided_a_moment_ago_gives_way_to_a_halt_a_click_that_calls_or_a_hold() {
    let d = Decided { halts: 3, calls: 5 };
    let marks = |halts, calls| Marks {
        halts,
        calls,
        ..NONE
    };
    assert!(still_wanted(d, marks(3, 5), None));
    assert!(!still_wanted(d, marks(4, 5), None), "a Halt since");
    assert!(!still_wanted(d, marks(3, 6), None), "a call since");
    assert!(!still_wanted(d, marks(3, 5), Some("held")));
    // counts, so a clock set back hides nothing; a click that only queues moves the time and not the count
    let queued = Marks {
        replied_at: T - 3_600_000.0,
        stop_at: T - 3_600_000.0,
        ..marks(3, 5)
    };
    assert!(still_wanted(d, queued, None));
    let clicked = Marks { calls: 1, ..NONE };
    let halted = Marks { halts: 1, ..NONE };
    let mut i = waiting();
    let React::Reply {
        d: x,
        note,
        decided,
    } = react(&mut i, &env(T - 1_000.0), T)
    else {
        panic!("no reply");
    };
    assert_eq!(
        reply_go(&mut i, &x, note, decided, clicked, None, T + 700.0),
        None
    );
    let mut i = inst(T);
    i.status = Some(calling("", "CQ N0CALL DM79"));
    i.decodes.push(heard("N0CALL K1ABC DM65", T));
    let React::CqAnswer {
        d: x,
        call,
        decided,
    } = react(&mut i, &env(f64::NEG_INFINITY), T)
    else {
        panic!("no answer to the CQ");
    };
    let go = |m| cq_auto_go(&mut i.clone(), &x, &call, decided, m, None, T + 400.0);
    assert_eq!(go(NONE).len(), 1);
    assert!(go(clicked).is_empty(), "the operator's click goes first");
    assert!(go(halted).is_empty());
}

#[test]
fn a_halt_between_the_packets_of_an_answer_stops_the_rest() {
    let mut i = inst(T);
    let d = heard("N0CALL K1ABC RR73", T);
    let full = |i: &mut Instance| {
        let mut a = answer(i, &d, NONE, T);
        let mut n = 0;
        while a.next(i, NONE).is_some() {
            n += 1;
        }
        n
    };
    // a Configure for the DX box, the Reply, and the Reply once more
    assert_eq!(full(&mut i.clone()), 3);
    let stops: [fn(&mut Instance, &mut Marks); 7] = [
        |_, m| m.stop_at = T,
        |_, m| m.halts += 1,
        |_, m| m.calls += 1,
        |i, _| i.stops += 1,
        |i, _| i.halt_sent = Some(T),
        |i, _| i.stopped_at = Some(T),
        |i, m| {
            w1giv_core::wsjtx::guards::halted(i, T);
            m.stop_at = T;
        },
    ];
    for stop in stops {
        let mut a = answer(&mut i, &d, NONE, T);
        let mut marks = NONE;
        assert!(a.next(&i, marks).is_some());
        let mut now = i.clone();
        stop(&mut now, &mut marks);
        assert_eq!(a.next(&now, marks), None);
        assert_eq!(a.enable_watch, None);
        assert_eq!(a.next(&i, NONE), None, "and stays dropped");
    }
}

#[test]
fn a_waiting_answer_is_dropped_when_the_dial_or_mode_moved() {
    let at = |replied_at, stop_at, halts| Marks {
        replied_at,
        stop_at,
        halts,
        ..NONE
    };
    let i = inst(T);
    let d = Disturb::new(&i, at(T, T, 0));
    let with = |f: fn(&mut Status)| {
        let mut x = i.clone();
        f(x.status.as_mut().unwrap());
        d.check(&x, at(T, T, 0))
    };
    assert_eq!(with(|_| {}), None);
    assert_eq!(with(|s| s.dial_hz += 100.0), None);
    assert!(with(|s| s.dial_hz += 101.0).is_some());
    assert!(with(|s| s.dial_hz -= 101.0).is_some());
    assert_eq!(with(|s| s.dial_hz = 0.0), None, "the radio not answering");
    assert!(with(|s| s.mode = "FT4".into()).is_some());
    assert_eq!(d.check(&i, at(T, T + 1.0, 0)), Some(OTHER), "a Halt");
    assert_eq!(d.check(&i, at(T + 1.0, T, 0)), Some(OTHER), "a click");
    assert_eq!(
        d.check(&i, at(T, T, 1)),
        Some(OTHER),
        "a Halt hidden by the clock"
    );
    let marks = Marks {
        replied_at: T,
        stop_at: T,
        ..NONE
    };
    let m = MoveWait::start(&i, 700.0, 1_500, marks, T);
    assert_eq!(m.step(&i, marks, T + 1_499.0), MoveStep::Wait);
    let done = |u| MoveStep::Done { undisturbed: u };
    assert_eq!(m.step(&i, marks, T + 1_500.0), done(true), "late: it goes");
    assert_eq!(m.step(&i, NONE, T + 50.0), done(false));
    let mut there = i.clone();
    there.status.as_mut().unwrap().tx_df = 700;
    assert_eq!(m.step(&there, marks, T + 50.0), done(true));
}

#[test]
fn a_transmission_or_enable_tx_ended_by_hand_drops_the_waiting_answer() {
    for (tx, on, dx_busy, dropped) in [
        (true, false, false, true),
        (false, true, false, true),
        (false, true, true, false),
        (false, false, false, false),
    ] {
        let mut i = inst(T);
        let s = i.status.as_mut().unwrap();
        (s.transmitting, s.tx_enabled) = (tx, on);
        let d = heard("CQ K1ABC DM65", T);
        let mut w = SlotWait::start(&mut i, &d, 15.0, 6.0, T, T);
        let s = i.status.as_mut().unwrap();
        (s.transmitting, s.tx_enabled) = (false, false);
        if dx_busy {
            i.busy_dx = Some("K1ABC|W1AW".into());
        }
        let got = w.step(&i, T + 100.0, T + 100.0, None);
        assert_eq!(
            matches!(got, WaitStep::Drop(_)),
            dropped,
            "{tx} {on} {dx_busy}"
        );
    }
}

fn run() -> CqRun {
    CqRun {
        text: "CQ N0CALL DM79".into(),
        dial_hz: 14_074_000.0,
        mode: "FT8".into(),
        asked_at: T,
        asked: RunAsked::Answer,
        ..CqRun::default()
    }
}

#[test]
fn a_run_gives_a_contact_6_periods_and_calls_cq_outside_our_slot() {
    let next = |message: &str, after: f64| {
        let mut i = inst(T + after);
        sent_last(&mut i, message, T);
        cq_next(&i, &run(), T + after, |_, _| false)
    };
    let end = 12_600.0;
    assert_eq!(next("K1ABC N0CALL -05", end + 90_000.0), CqStep::Wait);
    assert!(matches!(
        next("K1ABC N0CALL -05", end + 90_001.0),
        CqStep::End(_)
    ));
    // our slots begin every 30 s: nothing is started from 0.12 to 0.76 of the way into ours
    assert_eq!(next("K1ABC N0CALL 73", 30_000.0 + 1_799.0), CqStep::Cq);
    assert_eq!(next("K1ABC N0CALL 73", 30_000.0 + 1_800.0), CqStep::Wait);
    assert_eq!(next("K1ABC N0CALL 73", 30_000.0 + 11_400.0), CqStep::Wait);
    assert_eq!(next("K1ABC N0CALL 73", 30_000.0 + 11_401.0), CqStep::Cq);
}

#[test]
fn a_newer_caller_is_switched_to_only_before_our_next_slot() {
    let build = |now: f64, earlier: &[(&str, f64)], tx: bool, until: Option<f64>| {
        let mut i = inst(now);
        i.status = Some(calling("K1ABC", "K1ABC N0CALL -05"));
        sent_last(&mut i, "K1ABC N0CALL -05", T);
        addressed(&mut i, "W1AW", "N0CALL W1AW DM65", T + 27_000.0);
        let mut d = heard("N0CALL W1AW DM65", T + 27_000.0);
        d.utc = i.addressed["W1AW|20M"].utc.clone();
        i.decodes.push(d);
        for (m, t) in earlier.iter().chain(&[("K1ABC N0CALL -05", T)]) {
            i.sent.push(Sent {
                utc: String::new(),
                message: (*m).into(),
                df: 1500,
                at: *t,
            });
        }
        if !tx {
            i.status.as_mut().unwrap().tx_enabled = false;
        }
        i.wait = until.map(|until| Wait {
            dx: "K1ABC".into(),
            since: T + 12_600.0,
            until,
            last: "K1ABC N0CALL -05".into(),
            replied: false,
        });
        i
    };
    let switches = |i: &Instance, now| newest_caller(i, &run(), now, |_, _| false).is_some();
    let after_wait =
        |now, earlier: &[(&str, f64)], tx, until| switches(&build(now, earlier, tx, until), now);
    let after = |now, earlier: &[(&str, f64)], tx| after_wait(now, earlier, tx, None);
    let twice = [("K1ABC N0CALL -05", T - 30_000.0)];
    let after_tries = |until| after_wait(T + 28_000.0, &twice, false, Some(until));
    let at = |now: f64| after(now, &twice, true);
    assert!(at(T + 27_800.0) && at(T + 29_850.0));
    assert!(!at(T + 27_799.0) && !at(T + 29_851.0));
    let now = T + 28_000.0;
    assert!(!after(now, &[], true), "one report is sent again first");
    assert!(!after(now, &[("CQ N0CALL DM79", T - 30_000.0)], true));
    assert!(!after(now, &[("K1ABC N0CALL -05", T - 300_000.0)], true));
    assert!(!after(now, &twice, false), "Tx off, and not by our tries");
    assert!(
        after_tries(T + 60_000.0) && !after_tries(now - 1.0),
        "Tx turned off by our tries: while their answer is waited for"
    );
    // tuned away, another mode, a station he queued, or a call of theirs between the two reports
    type Edit = fn(&mut Instance);
    let edits: [(bool, Edit); 5] = [
        (true, |_| {}),
        (false, |i| i.status.as_mut().unwrap().dial_hz += 101.0),
        (false, |i| i.status.as_mut().unwrap().mode = "FT4".into()),
        (false, |i| i.queued = Some(queued(i))),
        (false, |i| {
            addressed(i, "K1ABC", "N0CALL K1ABC DM65", T - 3_000.0)
        }),
    ];
    for (n, (want, edit)) in edits.into_iter().enumerate() {
        for (tx, until) in [(true, None), (false, Some(T + 60_000.0))] {
            let mut i = build(now, &twice, tx, until);
            edit(&mut i);
            assert_eq!(switches(&i, now), want, "case {n}, Tx {tx}");
        }
    }
}

#[test]
fn a_station_left_for_a_newer_caller_is_answered_when_its_r_report_comes() {
    // the contact with W1AW has just ended with our RR73
    let heard_again = |message: &str| {
        let mut i = inst(T);
        i.tried.insert("K1ABC|20M".into(), T - 75_000.0);
        let mut r = run();
        r.asked_at = T - 60_000.0;
        r.dropped.push("K1ABC".into());
        i.run = Some(r);
        for (m, t) in [
            ("K1ABC N0CALL -05", T - 75_000.0),
            ("W1AW N0CALL RR73", T - 27_000.0),
        ] {
            i.sent.push(Sent {
                utc: String::new(),
                message: m.into(),
                df: 1500,
                at: t,
            });
        }
        sent_last(&mut i, "W1AW N0CALL RR73", T - 27_000.0);
        i.status.as_mut().unwrap().dx_call = "W1AW".into();
        i.decodes.push(heard(message, T));
        let yes = answers(&mut i, &env(T - 200_000.0));
        (yes, i.run.unwrap().left("K1ABC"))
    };
    assert_eq!(heard_again("N0CALL K1ABC R-07"), (true, false));
    assert_eq!(heard_again("N0CALL K1ABC DM65"), (false, true));
}

fn queued(i: &Instance) -> Queued {
    Queued {
        d: heard("CQ K1ABC DM65", T),
        call: "K1ABC".into(),
        band: "20M".into(),
        at: T,
        stops: i.stops,
        click_at: T,
        ..Queued::default()
    }
}

#[test]
fn a_queued_call_lasts_15_minutes_and_waits_3_for_a_busy_station() {
    let at = |now: f64, busy_since: Option<f64>| {
        let mut i = inst(now);
        if busy_since.is_some() {
            i.decodes.push(heard("W1AW K1ABC -05", now));
        }
        let mut q = queued(&i);
        q.busy_since = busy_since;
        queue_next(&i, &q, ME, now)
    };
    assert!(matches!(at(T + 900_000.0, None), QueueStep::Go(_)));
    assert!(matches!(at(T + 900_001.0, None), QueueStep::Drop(_)));
    let now = T + 200_000.0;
    assert!(matches!(at(now, Some(now - 180_000.0)), QueueStep::Busy(_)));
    assert!(matches!(at(now, Some(now - 180_001.0)), QueueStep::Drop(_)));
}

#[test]
fn a_low_confidence_decode_is_not_answered_from_the_queue() {
    let i = inst(T + 30_000.0);
    let pick = |low| {
        let mut i = i.clone();
        let mut d = heard("CQ K1ABC DM66", T + 29_000.0);
        d.seq = 5;
        d.d.low_confidence = low;
        i.decodes.push(d);
        match queue_next(&i, &queued(&i), ME, T + 30_000.0) {
            QueueStep::Go(d) => d.d.message,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(pick(false), "CQ K1ABC DM66");
    assert_eq!(pick(true), "CQ K1ABC DM65", "the row he clicked");
}

#[test]
fn a_stop_or_a_job_since_it_was_queued_drops_the_queued_call() {
    let send = |f: fn(&mut Instance, &mut QueueEnv)| {
        let mut i = inst(T + 1_000.0);
        i.queued = Some(queued(&i));
        let mut e = QueueEnv {
            replied_at: T,
            stop_at: f64::NEG_INFINITY,
            held: None,
        };
        f(&mut i, &mut e);
        queue_tick(&mut i, &e, T + 1_000.0)
            .iter()
            .any(|a| matches!(a, Act::SendAnswer(_)))
    };
    assert!(send(|_, _| {}));
    assert!(!send(|i, _| i.stops += 1));
    assert!(!send(|_, e| e.stop_at = T + 500.0));
    assert!(!send(|i, _| i.stopped_at = Some(T + 500.0)));
}

#[test]
fn our_rr73_ends_the_contact() {
    let mut i = inst(T);
    sent_last(&mut i, "K1ABC N0CALL RR73", T);
    assert!(!contact_on(&i, T + 1.0), "their 73 is not waited for");
    addressed(&mut i, "K1ABC", "N0CALL K1ABC R-05", T + 15_000.0);
    assert!(
        !contact_on(&i, T + 15_001.0),
        "nor does their asking again hold up a queued station"
    );
}

#[test]
fn a_contact_logged_again_after_10_minutes_is_a_new_one() {
    let mut i = inst(T);
    add_logged(
        &mut i,
        Logged {
            at: T,
            call: "K1ABC".into(),
            band: "20M".into(),
            mode: "FT8".into(),
            id: Some(7),
            ..Logged::default()
        },
    );
    assert_eq!(
        logged_again(&i, "K1ABC", "20M", "FT8", T + 599_999.0),
        Some(7)
    );
    assert_eq!(logged_again(&i, "K1ABC", "20M", "FT8", T + 600_000.0), None);
}

fn boost() -> (Boost, Instance) {
    let mut i = inst(T);
    i.status = Some(calling("K1ABC", "K1ABC N0CALL -05"));
    let mut b = Boost::default();
    b.sent.insert(
        "w".into(),
        ReportSent {
            dx: "K1ABC".into(),
            band: "20M".into(),
            r: false,
            at: T,
        },
    );
    (b, i)
}

fn radio() -> RadioNow {
    RadioNow {
        online: true,
        band: "20M".into(),
        hz: 14_074_000.0,
        ptt: false,
        watts: Some(20.0),
        level: Some(0.4),
    }
}

#[test]
fn no_power_is_raised_while_held_or_once_it_is_no_longer_due() {
    let (mut b, i) = boost();
    assert!(b.raise_due(&i, false, false, T + 1.0));
    assert!(!b.raise_due(&i, false, true, T + 1.0), "held");
    assert!(!b.may_raise(&i, true, false, true, 2.0, T + 1.0));
    let s = b.sent["w"].clone();
    assert_eq!(b.raise("w", &s, 1, &radio(), false, T), None);
    assert!(b.raise("w", &s, 1, &radio(), true, T).is_some());
}

#[test]
fn a_boost_ends_after_10_minutes_or_a_silent_wsjtx_and_leaves_60_m_alone() {
    let active = || Active {
        rid: 1,
        from: 20.0,
        to: 40.0,
        level: 0.2,
        raised: 0.4,
        inst: "w".into(),
        dx: "K1ABC".into(),
        band: "20M".into(),
        at: T,
        idle_at: None,
        end: None,
    };
    let over = |now: f64, seen: f64| {
        let (mut b, mut i) = boost();
        i.last_seen = seen;
        b.active = Some(active());
        b.over(Some(&i), true, now)
    };
    assert!(!over(T + 600_000.0, T + 600_000.0));
    assert!(over(T + 600_001.0, T + 600_001.0));
    assert!(!over(T + 100_000.0, T + 60_000.0));
    assert!(over(T + 100_000.0, T + 59_999.0));
    let restore = |r: RadioNow| {
        let (mut b, _) = boost();
        b.active = Some(active());
        b.restore(&r, |_, _, _| Some(20.0))
    };
    assert_eq!(restore(radio()), Some(20.0));
    let sixty = RadioNow {
        hz: 5_357_000.0,
        ..radio()
    };
    assert_eq!(restore(sixty), None);
}

#[test]
fn their_73_is_the_latest_thing_they_sent_us_on_that_band() {
    let mut i = inst(T);
    assert!(!signed_off(&i, "K1ABC", "20M"), "nothing from them");
    addressed(&mut i, "K1ABC", "N0CALL K1ABC R-05", T);
    assert!(!signed_off(&i, "K1ABC", "20M"));
    addressed(&mut i, "K1ABC", "N0CALL K1ABC 73", T);
    assert!(signed_off(&i, "K1ABC", "20m"));
    assert!(!signed_off(&i, "K1ABC", "40M"));
}

#[test]
fn enable_tx_is_not_pressed_after_a_halt_or_a_job() {
    let mut i = inst(T);
    i.status = Some(calling("K1ABC", "K1ABC N0CALL -05"));
    i.status.as_mut().unwrap().tx_enabled = false;
    assert!(may_press_enable(&i, "K1ABC", 2, 2));
    assert!(!may_press_enable(&i, "K1ABC", 2, 3));
    assert!(!may_press_enable(&i, "W1AW", 2, 2));
}

#[test]
fn a_contact_that_ended_with_our_rr73_is_no_longer_awaited_once_their_73_came() {
    let mut i = inst(T);
    i.status = Some(calling("K1ABC", "K1ABC N0CALL RR73"));
    assert!(wants73(&i, "K1ABC", "20M"));
    addressed(&mut i, "K1ABC", "N0CALL K1ABC 73", T);
    assert!(!wants73(&i, "K1ABC", "20M"));
}

/// We called K1ABC once and wait; W9XYZ is decoded first in the period that brings K1ABC's answer.
fn heard_first(theirs: &str) -> Instance {
    let mut i = waiting();
    i.decodes.clear();
    let mut d = heard(&format!("N0CALL W9XYZ {theirs}"), T);
    d.call = Some("W9XYZ".into());
    i.decodes.push(d);
    if theirs.starts_with('-') {
        i.tried.insert("W9XYZ|20M".into(), T - 60_000.0);
    }
    i
}

#[test]
fn the_station_called_goes_first_when_another_is_decoded_before_it() {
    let e = env(T - 1_000.0);
    for theirs in ["EN34", "-09"] {
        let mut i = heard_first(theirs);
        assert!(
            answers(&mut i, &e),
            "{theirs}: nobody else has answered yet"
        );
        // WSJT-X has taken the first Reply
        let s = i.status.as_mut().unwrap();
        s.dx_call = "W9XYZ".into();
        s.tx_enabled = true;
        i.addressed.insert(
            "W9XYZ|20M".into(),
            w1giv_core::wsjtx::types::Caller {
                call: "W9XYZ".into(),
                band: "20M".into(),
                at: T,
                message: format!("N0CALL W9XYZ {theirs}"),
                ..Default::default()
            },
        );
        i.decodes.push(heard("N0CALL K1ABC -07", T));
        let left = i.clone();
        let React::Reply { d, note, decided } = react(&mut i, &e, T + 400.0) else {
            panic!("{theirs}: K1ABC was passed over");
        };
        assert_eq!(d.call.as_deref(), Some("K1ABC"));
        let m = NONE;
        let mut a = reply_go(&mut i, &d, note, decided, m, None, T + 400.0).unwrap();
        assert!(
            matches!(a.next(&i, m), Some(Outgoing::Configure(c)) if c.dx_call.as_deref() == Some("K1ABC")),
            "{theirs}: into the DX Call box first"
        );
        assert!(
            matches!(a.next(&i, m), Some(Outgoing::Reply(d)) if d.message.contains("K1ABC -07"))
        );
        assert!(a.next(&i, m).is_none());
        assert_eq!(i.answered.as_ref().unwrap().call, "K1ABC");

        let not = |edit: fn(&mut Instance, &mut LateEnv), why: &str| {
            let (mut i, mut e) = (left.clone(), e.clone());
            edit(&mut i, &mut e);
            assert!(
                !matches!(react(&mut i, &e, T + 400.0), React::Reply { .. }),
                "{theirs}: {why}"
            );
        };
        not(
            |i, _| i.status.as_mut().unwrap().transmitting = true,
            "already sending",
        );
        not(
            |i, _| i.stopped_at = Some(T + 200.0),
            "Enable Tx off by hand",
        );
        not(|i, _| i.stops += 1, "stopped by the server");
        not(|i, _| i.halt_sent = Some(T + 200.0), "a Halt Tx went out");
        not(
            |i, _| i.status.as_mut().unwrap().dx_call = "K3ZZZ".into(),
            "another picked in WSJT-X",
        );
        not(
            |i, _| i.status.as_mut().unwrap().dial_hz = 7_074_000.0,
            "another band",
        );
        not(
            |i, _| i.status.as_mut().unwrap().mode = "FT4".into(),
            "another mode",
        );
        not(
            |i, _| i.decodes.last_mut().unwrap().d.message = "N0CALL K1ABC 73".into(),
            "they signed",
        );
        not(
            |i, _| i.passed.as_mut().unwrap().wait.last = "K1ABC N0CALL 73".into(),
            "we signed",
        );
        // the reply waited for the power to be up, and something happened meanwhile
        let late = |edit: fn(&mut Instance)| {
            let mut i = left.clone();
            let React::Reply { d, note, decided } = react(&mut i, &e, T + 400.0) else {
                panic!("{theirs}: passed over");
            };
            edit(&mut i);
            reply_go(&mut i, &d, note, decided, m, None, T + 1_100.0).is_some()
        };
        assert!(late(|_| ()), "{theirs}: nothing happened");
        assert!(!late(|i| i.stopped_at = Some(T + 600.0)), "stopped by hand");
        assert!(
            !late(|i| i.status.as_mut().unwrap().transmitting = true),
            "sending"
        );
        assert!(
            !late(|i| i.status.as_mut().unwrap().dx_call = "K3ZZZ".into()),
            "another picked"
        );
        // no Status since the first Reply: still the DX Call box first
        let mut stale = left.clone();
        let s = stale.status.as_mut().unwrap();
        (s.dx_call, s.tx_enabled) = ("K1ABC".into(), false);
        let React::Reply { d, note, decided } = react(&mut stale, &e, T + 400.0) else {
            panic!("{theirs}: passed over with an old Status");
        };
        let mut a = reply_go(&mut stale, &d, note, decided, m, None, T + 400.0).unwrap();
        assert!(
            matches!(a.next(&stale, m), Some(Outgoing::Configure(_))),
            "{theirs}: old Status"
        );
        not(|_, e| e.halts = 1, "Halt since");
        not(|_, e| e.calls = 1, "a click since");
        not(|_, e| e.held = Some("a scan".into()), "held");
        not(
            |i, _| i.decodes.last_mut().unwrap().utc = "235959".into(),
            "another period",
        );
    }
}

/// Our RR73 to K1ABC began 27 s ago, Tx is off, and it sends its R-report again.
fn asks_again() -> Instance {
    let mut i = inst(T);
    i.status.as_mut().unwrap().dx_call = "K1ABC".into();
    for (m, ago) in [
        ("K1ABC N0CALL -07", 57_000.0),
        ("K1ABC N0CALL RR73", 27_000.0),
    ] {
        i.sent.push(Sent {
            utc: String::new(),
            message: m.into(),
            df: 1500,
            at: T - ago,
        });
    }
    i.sent_on = Some((14_074_000.0, "FT8".into()));
    i.tried.insert("K1ABC|20M".into(), T - 27_000.0);
    i.decodes.push(heard("N0CALL K1ABC R-05", T));
    i
}

fn replied(i: &mut Instance, e: &LateEnv, now: f64) -> bool {
    matches!(react(i, e, now), React::Reply { .. })
}

/// 2027-01-01: they sent their R-report again, never having copied our RR73, and nothing went out.
#[test]
fn our_rr73_goes_out_once_more_when_they_send_their_r_report_again() {
    let e = env(T - 60_000.0);
    let mut i = asks_again();
    assert!(replied(&mut i, &e, T));
    assert_eq!(
        react(&mut i, &e, T + 500.0),
        React::Nothing,
        "the same period decoded twice"
    );
    // the wait the server left after our RR73 does not answer it a second time
    let mut i = asks_again();
    i.wait = Some(Wait {
        dx: "K1ABC".into(),
        since: T - 14_000.0,
        until: T + 19_000.0,
        last: "K1ABC N0CALL RR73".into(),
        replied: false,
    });
    assert!(replied(&mut i, &e, T));
    assert!(i.wait.is_none_or(|w| w.replied));
    // in a CQ run too, before the next CQ is asked for
    let mut i = asks_again();
    i.run = Some(run());
    i.run.as_mut().unwrap().asked = RunAsked::Answer;
    assert!(replied(&mut i, &e, T));
    assert_eq!(i.run.as_ref().unwrap().asked_at, T, "the CQ waits for it");
}

#[test]
fn our_rr73_is_sent_again_only_when_all_of_it_holds() {
    let sent = |m: &str, ago: f64| Sent {
        utc: String::new(),
        message: m.into(),
        df: 1500,
        at: T - ago,
    };
    let e = env(T - 120_000.0);
    type Edit<'a> = (&'a str, Box<dyn Fn(&mut Instance, &mut LateEnv)>);
    let edits: Vec<Edit> = vec![
        (
            "sent twice already",
            Box::new(move |i, _| i.sent.insert(1, sent("K1ABC N0CALL RR73", 42_000.0))),
        ),
        (
            "we called somebody else since",
            Box::new(move |i, _| i.sent.push(sent("W9XYZ N0CALL DM79", 20_000.0))),
        ),
        (
            "our 73, not RR73",
            Box::new(|i, _| i.sent[1].message = "K1ABC N0CALL 73".into()),
        ),
        ("a Halt since", Box::new(|_, e| e.stop_at = T - 5_000.0)),
        (
            "stopped since",
            Box::new(|i, _| i.stopped_at = Some(T - 5_000.0)),
        ),
        (
            "Stop CQ since",
            Box::new(|i, _| i.no_cold_at = Some(T - 5_000.0)),
        ),
        (
            "another station in the DX box",
            Box::new(|i, _| i.status.as_mut().unwrap().dx_call = "W9XYZ".into()),
        ),
        (
            "something was answered since",
            Box::new(|i, _| {
                i.answered = Some(w1giv_core::wsjtx::types::Answered {
                    call: "W9XYZ".into(),
                    at: T - 2_000.0,
                })
            }),
        ),
        (
            "Tx on",
            Box::new(|i, _| i.status.as_mut().unwrap().tx_enabled = true),
        ),
        (
            "transmitting",
            Box::new(|i, _| i.status.as_mut().unwrap().transmitting = true),
        ),
        (
            "the dial moved since",
            Box::new(|i, _| i.status.as_mut().unwrap().dial_hz = 14_090_000.0),
        ),
        (
            "another mode",
            Box::new(|i, _| i.status.as_mut().unwrap().mode = "FT4".into()),
        ),
        (
            "a click since, still on its way",
            Box::new(|_, e| e.replied_at = T - 500.0),
        ),
        (
            "held",
            Box::new(|_, e| e.held = Some("the noise scan".into())),
        ),
        (
            "nobody there",
            Box::new(|_, e| e.replied_at = T - 600_001.0),
        ),
        (
            "four times already",
            Box::new(|i, _| i.auto_replies = replies(4)),
        ),
        (
            "the next CQ is asked for",
            Box::new(|i, _| {
                i.run = Some(run());
                i.run.as_mut().unwrap().asked = RunAsked::Cq;
            }),
        ),
        (
            "a plain report",
            Box::new(|i, _| i.decodes[0].d.message = "N0CALL K1ABC -05".into()),
        ),
        (
            "their 73",
            Box::new(|i, _| i.decodes[0].d.message = "N0CALL K1ABC 73".into()),
        ),
    ];
    for (why, edit) in edits {
        let (mut i, mut e) = (asks_again(), e.clone());
        edit(&mut i, &mut e);
        assert!(!replied(&mut i, &e, T), "{why}");
    }
    // the station he queued goes first
    let mut i = asks_again();
    let d = heard("CQ W9XYZ EN34", T - 5_000.0);
    w1giv_core::wsjtx::answer::queue(&mut i, &d, "W9XYZ", "20M", T, T);
    assert!(!replied(&mut i, &e, T), "queued");
    // from the period after our RR73 to their second turn
    for (after, yes) in [
        (15_000.0, false),
        (15_001.0, true),
        (63_000.0, true),
        (63_001.0, false),
    ] {
        let mut i = asks_again();
        i.sent[1].at = T - after;
        assert_eq!(replied(&mut i, &e, T), yes, "{after} ms after");
    }
}

#[test]
fn a_queued_station_just_let_go_comes_before_our_rr73_again() {
    let mut i = asks_again();
    let d = heard("CQ W9XYZ EN34", T - 5_000.0);
    w1giv_core::wsjtx::answer::queue(&mut i, &d, "W9XYZ", "20M", T - 60_000.0, T - 50_000.0);
    let q = QueueEnv {
        replied_at: T - 60_000.0,
        stop_at: f64::NEG_INFINITY,
        held: None,
    };
    let acts = queue_tick(&mut i, &q, T - 300.0);
    assert!(matches!(acts[..], [Act::SendAnswer(_)]), "{acts:?}");
    assert!(i.queued.is_none());
    assert!(!replied(&mut i, &env(T - 60_000.0), T));
}

/// WSJT-X picks its CQ once our RR73 starts: pressing Enable Tx for a Reply it did not take would call CQ.
#[test]
fn enable_tx_is_not_pressed_for_our_rr73_again() {
    let mut i = asks_again();
    let d = i.decodes[0].clone();
    assert_eq!(answer(&mut i, &d, NONE, T).enable_watch, None);
    i.sent.pop();
    let a = answer(&mut i, &d, NONE, T);
    assert_eq!(a.enable_watch.as_deref(), Some("K1ABC"), "after our report");
}

/// The whole of it through Status packets: the second RR73 is let out, is the last, and a third is refused.
#[test]
fn our_second_rr73_goes_out_whole_and_is_the_last() {
    use w1giv_core::wsjtx::status::{record_tx_start, watch_tries};
    let e = env(T - 60_000.0);
    let mut i = inst(T);
    let st = |tx: bool, on: bool| Status {
        transmitting: tx,
        tx_enabled: on,
        ..calling("K1ABC", "K1ABC N0CALL RR73")
    };
    i.status = Some(st(false, true));
    let step = |i: &mut Instance, s: Status, now: f64| {
        record_tx_start(i, &s, now);
        let acts = watch_tries(i, &s, 2, 1, now);
        i.status = Some(s);
        acts
    };
    assert!(step(&mut i, st(true, false), T + 200.0).is_empty());
    step(&mut i, st(false, false), T + 12_900.0);
    i.decodes.push(heard("N0CALL K1ABC R-05", T + 15_000.0));
    addressed(&mut i, "K1ABC", "N0CALL K1ABC R-05", T + 28_000.0);
    assert!(replied(&mut i, &e, T + 28_000.0));
    step(&mut i, st(false, true), T + 28_100.0);
    assert!(
        step(&mut i, st(true, true), T + 30_200.0).is_empty(),
        "not halted as it starts"
    );
    let end = step(&mut i, st(false, true), T + 42_900.0);
    assert!(
        matches!(end[..], [Act::Send(Outgoing::HaltTx { auto_only: true })]),
        "{end:?}"
    );
    step(&mut i, st(false, false), T + 43_000.0);
    i.decodes.push(heard("N0CALL K1ABC R-05", T + 45_000.0));
    assert!(!replied(&mut i, &e, T + 58_000.0));
}
