//! Digital: WSJT-X next to the radio, over its UDP link through the server (port of web/src/screens/Digital.tsx).
//! He operates FT8 from this page alone, so what matters sits right above the band activity list: the contact under
//! way, or who to call next. Clicking a CQ or a call to you answers it, as a double-click in WSJT-X would. Nothing here
//! transmits without a click. The pieces are in components/digital/, what they decide is in components/digital/logic.rs.
//!
//! Radio-affecting requests of this screen (React file:line, Rust here unless noted; every condition as in React):
//!   - POST /api/wsjtx/reply {id, seq, message, queue}: a click on a row or a caller chip, or Enter on a focused row,
//!     only for a row that has an action (`row_action`), at most once per decode per 1.5 s, past the arming guard when
//!     a contact is on (Digital.tsx:99-123 `reply`/`answer`; here `reply_with`, `answer`). "Pick it back up" in the
//!     strip: the same with the rescue message (Digital.tsx:270 here `on_reply`). The list ignores a click within
//!     300 ms of its rows moving (band_activity.rs).
//!   - POST /api/wsjtx/halt {id}: Halt button, Esc anywhere outside a typing box or a popover (or in the bar, always),
//!     never guarded (Digital.tsx:124-127 `halt`, :156-157 keys; here `halt`, `keys`).
//!   - POST /api/wsjtx/freetext {id, text: CQ, send: true}: Call CQ, only with WSJT-X online, the call known, the radio
//!     not offline, past the arming guard, and after the first-time promise (Digital.tsx:128-135 `callCq`; here `call_cq`).
//!   - POST /api/wsjtx/stop-cq (Digital.tsx:136-139 `stopCq`; here `stop_cq`), POST /api/wsjtx/unqueue (Cancel on the
//!     queued card, Digital.tsx:277), POST /api/wsjtx/configure {rxDf} (a click on the passband, Digital.tsx:253).
//!   - POST /api/digital/log {call}: Log in the strip or session card (Digital.tsx:140 `logIt`).
//!   - The bar, QSO card, status and held cards send their own (components/digital/*.rs, each lists them).
//!   - Reads only: GET /api/wsjtx (0.5 s), /api/digital/advice, /api/wsjtx/pending (15 s), /api/wsjtx/watching is the
//!     page heartbeat in app.rs.
use crate::components::ss::Dot;
use crate::{
    api::{
        ApiResult,
        digital::{self, Best, QsoStrip},
        wsjtx::{self, WDecode, WInstance, WPending, WStatus, waits_for_next},
    },
    app::app,
    components::{
        digital::{
            act,
            alerts::*,
            band_activity::{BandActivity, Nothing, Picked, use_filters},
            bar::ActionBar,
            css::DIGITAL_CSS,
            held::{Held, Setup, StartWsjtx},
            hooks::{use_advice, use_now, use_wsjtx},
            logic::*,
            panels::{ModeCard, WsjtxStatus},
            passband::Passband,
            popovers::{HelpButton, SoundsButton},
            qso_card::QsoCard,
            session::{HistoryCard, RecentContacts, SessionCard},
            sstv::{SstvOnBanner, SstvTab},
            strip::{Armed, Note, Strip},
        },
        heard::HeardCard,
        radiogate::{use_gate_rig, use_radio_down},
    },
    legal::{CQ_ACK_KEY, CQ_PROMISE},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

/// A click during a contact arms; a second one within this does it. Closer together than the double-click it is a slip.
const ARM_MS: f64 = 4000.0;
const DOUBLE_CLICK_MS: f64 = 400.0;

fn qso_key(q: &QsoStrip) -> String {
    format!(
        "{}|{}",
        q.call,
        q.rescue
            .as_ref()
            .map(|r| r.seq.to_string())
            .unwrap_or_default()
    )
}

#[derive(Clone, PartialEq, Default)]
struct Derived {
    qso: Option<QsoStrip>,
    busy: Option<String>,
    stalled: Option<String>,
}

/// Calls `f(prev, next)` when `value` changes (not on the first run), as Toasts.tsx `useChange`.
fn use_change<T: Clone + PartialEq + 'static>(
    value: impl Fn() -> T + 'static,
    f: impl Fn(&T, &T) + 'static,
) {
    Effect::new(move |prev: Option<T>| {
        let v = value();
        if let Some(p) = &prev {
            if *p != v {
                f(p, &v);
            }
        }
        v
    });
}

/// Toasts for what WSJT-X and the server do on their own: TX on and off, each transmission, a QSO logged, notices.
#[component]
fn Confirmations(inst: Memo<Option<WInstance>>) -> impl IntoView {
    // WSJT-X's Tx message is the one sent last until the next transmission starts, and its DX Call box keeps the last
    // station through a CQ: the toast says what the server asked for in the last minute, if anything
    use_change(
        move || inst.get().and_then(|i| i.status).map(|s| s.tx_enabled),
        move |a, b| {
            if let (Some(_), Some(b)) = (a, b) {
                say(
                    if *b {
                        tx_enabled_text(
                            inst.get_untracked().and_then(|i| i.asked).as_ref(),
                            now_ms(),
                        )
                    } else {
                        "TX off.".to_string()
                    },
                    Tone::Info,
                );
            }
        },
    );
    use_change(
        move || inst.get().and_then(|i| i.status).map(|s| s.transmitting),
        move |a, b| {
            if a.is_some() && *b == Some(true) {
                let msg = inst
                    .get_untracked()
                    .and_then(|i| i.status)
                    .map(|s| s.tx_message.trim().to_string())
                    .unwrap_or_default();
                say(format!("Transmitting: {msg}"), Tone::Tx);
            }
        },
    );
    use_change(
        move || {
            inst.get().map(|i| {
                i.logged
                    .first()
                    .map(|l| format!("{}|{}|{}", l.at, l.call, l.id.unwrap_or(0)))
                    .unwrap_or_default()
            })
        },
        move |a, b| {
            if a.is_some() && b.as_ref().is_some_and(|b| !b.is_empty()) {
                if let Some(l) = inst.get_untracked().and_then(|i| i.logged.first().cloned()) {
                    match l.id.filter(|x| *x != 0) {
                        Some(_) => say(
                            format!("Logged {}, {} {}.", l.call, l.band.to_lowercase(), l.mode),
                            Tone::Ok,
                        ),
                        None => say(
                            format!(
                                "{} held, not logged: {}",
                                l.call,
                                l.error.clone().unwrap_or_default()
                            ),
                            Tone::Warn,
                        ),
                    }
                }
            }
        },
    );
    // "Answered K1ABC ..." is the server's record of a click here, which has had its own toast
    use_change(
        move || {
            inst.get()
                .map(|i| i.notice.map(|n| n.at).unwrap_or_default())
        },
        move |a, b| {
            if a.is_some() && b.as_ref().is_some_and(|b| !b.is_empty()) {
                if let Some(n) = inst.get_untracked().and_then(|i| i.notice) {
                    if !n.text.starts_with("Answered ") {
                        say(
                            n.text.clone(),
                            match n.level.as_deref() {
                                Some("warn") => Tone::Warn,
                                Some("bad") => Tone::Bad,
                                _ => Tone::Info,
                            },
                        );
                    }
                }
            }
        },
    );
}

#[component]
pub fn Digital() -> impl IntoView {
    let rig = use_gate_rig();
    let radio_down = use_radio_down();
    let narrow = use_narrow();
    let ws = use_wsjtx();
    let data = ws.data;
    let now = use_now(1000);
    let a = app();
    let _ = a;
    let pick: RwSignal<Option<String>> = RwSignal::new(None);
    // Simple: click a CQ and let it run. Advanced: every WSJT-X control. Remembered in this browser.
    let advanced = RwSignal::new(local_get("digital.advanced").as_deref() == Some("1"));
    let toggle_advanced = Callback::new(move |v: String| {
        advanced.set(v == "a");
        local_set("digital.advanced", if v == "a" { "1" } else { "0" });
    });
    // 0 none, 1 sounds, 2 help
    let pop = RwSignal::new(0u8);
    // the mode tab: FT8 and FT4 through WSJT-X, or SSTV (#sstv, so a link or a reload opens it)
    let tab = RwSignal::new(if win().location().hash().unwrap_or_default() == "#sstv" {
        "sstv".to_string()
    } else {
        "wsjtx".to_string()
    });
    let set_tab = Callback::new(move |t: String| {
        let loc = win().location();
        let url = if t == "sstv" {
            "#sstv".to_string()
        } else {
            format!(
                "{}{}",
                loc.pathname().unwrap_or_default(),
                loc.search().unwrap_or_default()
            )
        };
        let _ = win()
            .history()
            .and_then(|h| h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url)));
        tab.set(t);
    });
    // the first WSJT-X shown stays shown while it is online, whichever was heard from last
    let shown_id: StoredValue<Option<String>> = StoredValue::new(None);
    let inst: Memo<Option<WInstance>> = Memo::new(move |_| {
        let d = data.get()?;
        let p = pick.get();
        let found = d
            .instances
            .iter()
            .find(|i| Some(&i.id) == p.as_ref())
            .or_else(|| {
                d.instances
                    .iter()
                    .find(|i| Some(&i.id) == shown_id.get_value().as_ref() && i.online)
            })
            .or_else(|| d.instances.first())
            .cloned();
        shown_id.set_value(found.as_ref().map(|i| i.id.clone()));
        found
    });
    let st: Memo<Option<WStatus>> = Memo::new(move |_| inst.get().and_then(|i| i.status));
    let filters = use_filters();
    let only = Memo::new(move |_| suggest_only(&filters.get()));
    let advice = use_advice(
        Signal::derive(move || inst.get().map(|i| i.id)),
        Signal::derive(move || {
            let s = st.get();
            format!(
                "{}|{:?}|{:?}|{:?}|{}",
                only.get(),
                s.as_ref().map(|s| s.tx_enabled),
                s.as_ref().map(|s| s.transmitting),
                s.as_ref().map(|s| s.dx_call.clone()),
                inst.get().map(|i| i.last_seq).unwrap_or(0)
            )
        }),
        Signal::derive(move || only.get()),
    );
    let advice_sig: Signal<Option<digital::DigitalAdvice>> = advice.into();

    // ── the contact under way ──
    let dismissed = RwSignal::new(String::new());
    let derived: Memo<Derived> = Memo::new(move |_| {
        let Some(i) = inst.get() else {
            return Derived::default();
        };
        let d = data.get();
        let now = now.get();
        let st = i.status.clone();
        let local = local_qso(
            &i,
            d.as_ref().map(|d| d.tries_limit).unwrap_or(0),
            now,
            d.as_ref()
                .and_then(|d| d.first_tries)
                .unwrap_or(d.as_ref().map(|d| d.tries_limit).unwrap_or(0)),
        );
        let picked = pick_qso(local, advice.get().and_then(|a| a.qso));
        // they still ask: the contact is not over, whatever the log says
        let unf = unfinished(&i, now);
        let ask = unf
            .as_ref()
            .filter(|_| !st.as_ref().is_some_and(|s| s.tx_enabled || s.transmitting))
            .and_then(|u| u.again.clone());
        let shown = match (&ask, &unf) {
            (Some(ask), Some(u)) => {
                let base = match &picked {
                    Some(p) if bare(&p.call) == u.call => p.clone(),
                    _ => QsoStrip {
                        step: 4.0,
                        ..Default::default()
                    },
                };
                Some(QsoStrip {
                    instance: i.id.clone(),
                    call: u.call.clone(),
                    stage: "stalled".into(),
                    now: format!("{} still needs your RR73", u.call),
                    next: format!(
                        "They sent {} again. \"Pick it back up\" sends it",
                        ask.message.trim().split_whitespace().last().unwrap_or("")
                    ),
                    rescue: Some(digital::Rescue {
                        seq: ask.seq,
                        message: ask.message.trim().to_string(),
                    }),
                    ..base
                })
            }
            _ => picked,
        };
        let dis = dismissed.get();
        let qso = match shown {
            Some(q)
                if (q.stage == "stalled" || q.stage == "done")
                    && !st.as_ref().is_some_and(|s| s.tx_enabled)
                    && qso_key(&q) == dis =>
            {
                None
            }
            o => o,
        };
        let busy = busy_with(Some(&i), qso.as_ref(), now);
        let stalled = qso
            .as_ref()
            .filter(|q| q.stage == "stalled")
            .map(|q| bare(&q.call));
        Derived { qso, busy, stalled }
    });
    let busy_sig = Signal::derive(move || derived.get().busy);
    let stalled_sig = Signal::derive(move || derived.get().stalled);

    // ── answering, with the guard against dropping a contact by a slip ──
    let armed: RwSignal<Option<Armed>> = RwSignal::new(None);
    let armed_now = Memo::new(move |_| {
        armed.get().filter(|a| {
            now.get() - a.at < ARM_MS && derived.get().busy.as_deref() == Some(a.drop.as_str())
        })
    });
    Effect::new(move |_| {
        if let Some(a) = armed.get() {
            after_scoped(ARM_MS as u32, move || {
                if armed.try_get_untracked().flatten().as_ref() == Some(&a) {
                    armed.sset(None);
                }
            });
        }
    });
    let guarded = move |target: &str| -> bool {
        let dv = derived.get_untracked();
        let Some(busy) = dv.busy.clone() else {
            return true;
        };
        if busy == target {
            return true;
        }
        // our RR73 or 73 is going out: the CQ waits for its end, nothing is cut off
        let ending = inst.with_untracked(|i| {
            i.as_ref().and_then(|i| i.status.as_ref()).is_some_and(|s| {
                let m = s.tx_message.trim().to_uppercase();
                s.transmitting && [" RR73", " RRR", " 73"].iter().any(|e| m.ends_with(e))
            })
        });
        if target == "CQ" && ending {
            return true;
        }
        let t = now_ms();
        if let Some(a) = armed.get_untracked() {
            if a.target == target && a.drop == busy && t - a.at < ARM_MS {
                if t - a.at < DOUBLE_CLICK_MS {
                    return false;
                }
                armed.set(None);
                return true;
            }
        }
        armed.set(Some(Armed {
            target: target.to_string(),
            drop: busy.clone(),
            at: t,
        }));
        false
    };
    let last_sent = StoredValue::new((-1i64, 0.0f64));
    // a double-click is one answer
    let repeated = move |seq: i64| {
        let (s, at) = last_sent.get_value();
        s == seq && now_ms() - at < 1500.0
    };
    // what did not go out may be pressed again at once
    let failed = move |r: ApiResult<Option<Option<String>>>| {
        if r.is_err() {
            last_sent.set_value((-1, 0.0));
        }
        r
    };
    let reply_with = move |seq: i64, call: String, message: String, said: String| {
        let Some(i) = inst.get_untracked() else {
            return;
        };
        if repeated(seq) {
            return;
        }
        last_sent.set_value((seq, now_ms()));
        dismissed.set(String::new());
        // the server queues it when our contact is still going on, which this page may not know yet
        let id = i.id.clone();
        act(
            async move { failed(wsjtx::reply(&id, seq, &message, false).await) },
            move |r| {
                if r.is_some() {
                    format!("{call} is next: called when your contact is over.")
                } else {
                    said
                }
            },
        );
    };
    // a press that sends nothing always says so, and the server keeps it
    let sent_nothing = move |p: &Picked, why: &str, said: String| {
        let id = inst.get_untracked().map(|i| i.id).unwrap_or_default();
        wsjtx::lost_press(&id, &p.call, &p.message, why);
        say(said, Tone::Info);
    };
    let answer = Callback::new(move |p: Picked| {
        let Some(i) = inst.get_untracked() else {
            return;
        };
        let dv = derived.get_untracked();
        // the numbers start again with the server: the message has to be the one pressed
        let Some(d) = i
            .decodes
            .iter()
            .find(|x| x.seq == p.seq && x.message == p.message)
            .cloned()
        else {
            sent_nothing(
                &p,
                "gone from the list",
                format!("{} is gone from the list, so nothing was sent.", p.call),
            );
            return;
        };
        let Some(act_kind) = row_action(&d, &row_ctx(&i, now_ms(), dv.stalled.as_deref())) else {
            sent_nothing(
                &p,
                "no longer to be answered",
                format!(
                    "{} can no longer be answered there, so nothing was sent.",
                    p.call
                ),
            );
            return;
        };
        let busy = dv.busy.clone();
        // in a contact with someone else, a click queues this station for after it, and the contact goes on (2026-12-14)
        let queue = busy
            .as_deref()
            .is_some_and(|b| !b.is_empty() && b != bare(d.call()))
            && act_kind != RowAction::Rescue;
        if queue || act_kind == RowAction::Queue {
            if repeated(d.seq) {
                return;
            }
            last_sent.set_value((d.seq, now_ms()));
            let call = d.call().to_string();
            let (id, msg, dseq) = (i.id.clone(), d.message.clone(), d.seq);
            act(
                async move { failed(wsjtx::reply(&id, dseq, &msg, queue).await) },
                move |r| {
                    let w = r.clone().flatten();
                    if queue {
                        format!(
                            "{call} is next: called when your contact with {} is over{}.",
                            busy.clone().unwrap_or_default(),
                            w.map(|w| format!(" and {call} is free (working {w} now)"))
                                .unwrap_or_default()
                        )
                    } else {
                        format!(
                            "{call} is working {}: called when they are free.",
                            w.unwrap_or("someone".into())
                        )
                    }
                },
            );
            return;
        }
        if !guarded(&bare(d.call())) {
            wsjtx::lost_press(
                &i.id,
                &p.call,
                &p.message,
                &format!("asked to click again to drop {}", busy.unwrap_or_default()),
            );
            return;
        }
        let when = if waits_for_next(&d.utc, i.period(), now_ms()) {
            "in the next slot"
        } else {
            "now"
        };
        let call = d.call().to_string();
        let said = match act_kind {
            RowAction::Rescue => format!("Picking the contact with {call} back up."),
            RowAction::Tail => format!("Calling {call} in the next slot."),
            _ => format!("Answering {call} {when}."),
        };
        reply_with(d.seq, call, d.message.clone(), said);
    });
    // from the passband and the strip, which know only the number
    let answer_seq = Callback::new(move |seq: i64| {
        let d = inst.with_untracked(|i| i.as_ref()?.decodes.iter().find(|x| x.seq == seq).cloned());
        if let Some(d) = d {
            answer.run(Picked::of(&d));
        }
    });
    let halt = Callback::new(move |by: &'static str| {
        armed.set(None);
        last_sent.set_value((-1, 0.0));
        let id = inst.get_untracked().map(|i| i.id).unwrap_or_default();
        spawn_local(async move {
            match wsjtx::halt(&id, false, by).await {
                Ok(_) => say("Halt TX sent to WSJT-X.", Tone::Info),
                Err(e) => say(
                    format!(
                        "Halt TX did not go through ({}). Stop it in WSJT-X or at the radio.",
                        if e.status == 0 {
                            "the server cannot be reached".to_string()
                        } else {
                            e.message
                        }
                    ),
                    Tone::Bad,
                ),
            }
        });
    });
    let call_cq = Callback::new(move |_: ()| {
        let Some(i) = inst.get_untracked() else {
            return;
        };
        let s = i.status.clone();
        let cq = cq_text(
            s.as_ref().map(|s| s.de_call.as_str()).unwrap_or(""),
            s.as_ref().map(|s| s.de_grid.as_str()).unwrap_or(""),
        );
        if !i.online
            || cq.is_empty()
            || rig.get_untracked().is_some_and(|r| r.status == "offline")
            || !guarded("CQ")
        {
            return;
        }
        spawn_local(async move {
            // the first CQ from this browser: calling CQ again is automatic control, so the operator promises to stay
            if local_get(CQ_ACK_KEY).as_deref() != Some("1") {
                if !confirm(ask_body("Before you call CQ", &format!("{CQ_PROMISE} W1GIV stops calling CQ when no page has been used for 10 minutes."), "I will stay", false)).await { return; }
                local_set(CQ_ACK_KEY, "1");
            }
            let c2 = cq.clone();
            act_cq(&i.id, &cq, c2).await;
        });
    });
    async fn act_cq(id: &str, cq: &str, c2: String) {
        super::super::components::digital::act_async(wsjtx::free_text(id, cq, true), move |r| {
            if r.enable_tx.as_deref() == Some("click") {
                format!("{c2} is set, but Enable Tx is off in WSJT-X and the PC helper is not running: click Enable Tx there.")
            } else {
                format!("Calling {c2}{}{}. The first station to answer gets a report, and after the contact it calls CQ again. Stop CQ ends it.",
                    r.tx_df.filter(|d| *d != 0.0).map(|d| format!(" on a clear spot ({} Hz)", commas(d))).unwrap_or_default(),
                    if r.enable_tx.as_deref() == Some("helper") { " (Enable Tx turned on in WSJT-X)" } else { "" })
            }
        }).await
    }
    let stop_cq = Callback::new(move |_: ()| {
        let id = inst.get_untracked().map(|i| i.id).unwrap_or_default();
        act(async move { wsjtx::stop_cq(&id).await }, |who| {
            format!(
                "CQ stopped.{}",
                who.as_ref()
                    .map(|w| format!(" Your contact with {w} goes on."))
                    .unwrap_or_default()
            )
        });
    });
    let log_it = Callback::new(move |call: String| {
        let c = call.clone();
        act(async move { digital::log_now(&call).await }, move |_| {
            format!("{c} logged.")
        });
    });
    let on_nothing = Callback::new(move |(p, why): (Picked, Nothing)| {
        let c = &p.call;
        let (why, said) = match why {
            Nothing::Moved => (
                "the list had just moved",
                format!(
                    "The list moved just as you clicked {c}, so nothing was sent. Click again."
                ),
            ),
            Nothing::Away => (
                "let go somewhere else",
                format!("You let go away from {c}, so nothing was sent."),
            ),
            Nothing::Long => (
                "held too long",
                format!("You held {c} too long for a tap, so nothing was sent. Tap it again."),
            ),
        };
        sent_nothing(&p, why, said);
    });
    let on_unqueue = Callback::new(move |call: String| {
        let id = inst.get_untracked().map(|i| i.id).unwrap_or_default();
        act(async move { wsjtx::unqueue(&id).await }, move |_| {
            format!("{call} is no longer next.")
        });
    });

    // ── keyboard ──
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if e.default_prevented() || e.ctrl_key() || e.meta_key() || e.alt_key() {
            return;
        }
        let el = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        let closest = |sel: &str| {
            el.as_ref()
                .is_some_and(|x| x.closest(sel).ok().flatten().is_some())
        };
        let one = |sel: &str| doc().query_selector(sel).ok().flatten().is_some();
        let key = e.key();
        // a held-down Enter clicks a button over and over, which would also confirm its own warning
        if key == "Enter" && e.repeat() && closest("button") {
            e.prevent_default();
            return;
        }
        if key == "Escape" && !e.repeat() && closest(".dg-bar") && !one("dialog[open], .dg-pop") {
            halt.run("Esc");
            return;
        }
        if closest(
            "input:not([type=\"checkbox\"]):not([type=\"range\"]), textarea, select, [contenteditable=\"true\"]",
        ) {
            return;
        }
        if one("dialog[open]") {
            return;
        } // the search box or a question has the keys
        let popped = one(".dg-pop");
        if key == "Escape" && popped {
            pop.set(0);
            return;
        }
        if popped && key != "?" {
            return;
        }
        if key == "Escape" {
            if !e.repeat() {
                halt.run("Esc");
            }
            return;
        }
        if key == "?" {
            e.prevent_default();
            pop.update(|p| *p = if *p == 2 { 0 } else { 2 });
            return;
        }
        // nothing a stray keypress can hit transmits: calling CQ is a click
        if key != "ArrowDown" && key != "ArrowUp" {
            return;
        }
        let Ok(list) = doc().query_selector_all(".dg-list [data-ans]") else {
            return;
        };
        let rows: Vec<web_sys::HtmlElement> = (0..list.length())
            .filter_map(|i| list.item(i))
            .filter_map(|n| n.dyn_into().ok())
            .collect();
        if rows.is_empty() {
            return;
        }
        e.prevent_default();
        let active = doc().active_element();
        let i = rows
            .iter()
            .position(|r| active.as_ref().is_some_and(|a| a == r.as_ref()))
            .map(|i| i as isize)
            .unwrap_or(-1);
        let n = rows.len() as isize;
        let next = if i < 0 {
            if key == "ArrowDown" { 0 } else { n - 1 }
        } else {
            (i + if key == "ArrowDown" { 1 } else { -1 }).clamp(0, n - 1)
        };
        let r = &rows[next as usize];
        let o = web_sys::FocusOptions::new();
        o.set_prevent_scroll(true);
        let _ = r.focus_with_options(&o);
        let s = web_sys::ScrollIntoViewOptions::new();
        s.set_block(web_sys::ScrollLogicalPosition::Nearest);
        r.scroll_into_view_with_scroll_into_view_options(&s);
    });

    // ── sounds ──
    let audio = use_audio();
    let alerts = use_alerts(AlertInputs {
        inst,
        boot: Signal::derive(move || data.get().and_then(|d| d.boot)),
        advice,
        busy: busy_sig,
        stalled: stalled_sig,
        down: radio_down,
        filters: filters.into(),
        awards: Signal::derive(move || data.get().and_then(|d| d.awards)),
    });

    let pending: RwSignal<Vec<WPending>> = RwSignal::new(vec![]);
    let load_pending = Callback::new(move |_: ()| {
        spawn_local(async move {
            if let Ok(p) = wsjtx::pending().await {
                pending.try_set(p);
            }
        });
    });
    let logged_n = Signal::derive(move || {
        inst.get()
            .and_then(|i| i.logged.first().map(|l| l.at.clone()))
            .unwrap_or_default()
    });
    Effect::new(move |_| {
        logged_n.track();
        load_pending.run(());
    });
    every(15_000, move || load_pending.run(()));

    // ── the line between contacts ──
    // shown for a minute from when the server judged it (a minute after the last call), not from the call itself
    let judged: StoredValue<Option<(i64, f64)>> = StoredValue::new(None);
    let line: Memo<Option<Note>> = Memo::new(move |_| {
        let ad = advice.get();
        let now = now.get();
        let fail = ad.as_ref().and_then(|a| a.tries.first().cloned());
        if ad.is_some() {
            let want = fail.as_ref().map(|f| f.id).unwrap_or(0);
            let j = judged.get_value();
            if j.map(|j| j.0) != Some(want) {
                judged.set_value(Some((want, if j.is_some() { now } else { 0.0 })));
            }
        }
        let i = inst.get();
        let notice = i.as_ref().and_then(|i| i.notice.clone());
        let notice_age = notice
            .as_ref()
            .map(|n| now - ms(&n.at))
            .unwrap_or(f64::INFINITY);
        // a decode in the last three periods says the audio is fine, whatever the decoding flag did
        let last_decode = i.as_ref().and_then(|i| {
            i.decodes
                .iter()
                .rev()
                .find(|d| d.is_new != Some(false))
                .cloned()
        });
        let quiet = i
            .as_ref()
            .and_then(|i| i.stalled_s)
            .filter(|s| *s != 0.0)
            .filter(|_| {
                let i = i.as_ref().unwrap();
                i.online
                    && !radio_down.get()
                    && !rig.get().is_some_and(|r| r.status == "offline")
                    && !last_decode
                        .as_ref()
                        .is_some_and(|d| now - ms(&d.at) < 3.0 * i.period() * 1000.0)
            });
        let note = |text: String, tone: Option<&'static str>| Some(Note { text, tone });
        if let Some(n) = notice
            .as_ref()
            .filter(|n| n.level.as_deref() == Some("bad") && notice_age < 600_000.0)
        {
            note(n.text.clone(), Some("bad"))
        } else if let (Some(q), Some(na)) = (
            quiet,
            i.as_ref().and_then(|i| i.no_audio_s).filter(|s| *s != 0.0),
        ) {
            let _ = q;
            note(
                format!(
                    "No receive audio from the radio's sound card {}: the station app hears nothing either, so restarting WSJT-X will not help. Turn the radio off and on.",
                    for_about(na)
                ),
                Some("warn"),
            )
        } else if let Some(q) = quiet {
            note(
                format!(
                    "WSJT-X has decoded nothing {}. Is Monitor on? If it is, its audio has stalled: restart WSJT-X.",
                    for_about(q)
                ),
                Some("warn"),
            )
        } else if let Some(f) = fail.as_ref().filter(|f| {
            f.outcome != "worked" && now - judged.get_value().map(|j| j.1).unwrap_or(0.0) < 60_000.0
        }) {
            note(try_text(&f.call, &f.text), None)
        } else if let Some(n) = notice
            .as_ref()
            .filter(|n| n.level.as_deref() == Some("warn") && notice_age < 60_000.0)
        {
            note(n.text.clone(), Some("warn"))
        // without the server's advice, its own note of the last try ("Called K1ABC twice: ...")
        } else if let Some(n) = notice
            .as_ref()
            .filter(|n| ad.is_none() && notice_age < 60_000.0 && n.text.starts_with("Called "))
        {
            note(n.text.clone(), None)
        } else {
            None
        }
    });
    let best: Memo<Option<Best>> = Memo::new(move |_| {
        let (ad, i) = (advice.get()?, inst.get()?);
        let b = ad.best.clone()?;
        let row = i.decodes.iter().find(|d| d.seq == b.seq)?;
        let dv = derived.get();
        if radio_down.get()
            || row_action(row, &row_ctx(&i, now.get(), dv.stalled.as_deref())).is_none()
        {
            return None;
        }
        Some(b)
    });
    let idle = Signal::derive(move || {
        if !inst.get().is_some_and(|i| i.online) {
            "WSJT-X has not been heard for a minute.".to_string()
        } else if radio_down.get() {
            "No contact on.".into()
        } else if narrow.get() {
            "No contact on. Tap a row to answer it: in each period calls to you come first, then the blue ones.".into()
        } else {
            "No contact on. Click a row to answer it: in each period calls to you come first, then the blue ones.".into()
        }
    });
    let cq_armed =
        Signal::derive(move || armed_now.get().filter(|a| a.target == "CQ").map(|a| a.drop));
    let strip_armed = Signal::derive(move || armed_now.get().filter(|a| a.target != "CQ"));
    let first_tries = Signal::derive(move || data.get().and_then(|d| d.first_tries));
    let inst_ids = Memo::new(move |_| {
        data.get()
            .map(|d| d.instances.iter().map(|i| i.id.clone()).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    // What decides which blocks exist. Each is a memo, so a block is rebuilt when its condition flips and not on every poll
    // (the page used to be rebuilt each time WSJT-X's status changed, taking the focus out of anything being typed in).
    let has_inst = Memo::new(move |_| inst.get().is_some());
    let no_inst = Memo::new(move |_| data.get().is_some() && inst.get().is_none());
    // the link card follows the server's answer on every poll (its error, when WSJT-X was last heard, whether the station app
    // can start it), but is rebuilt only when one of those changes, never under the pointer
    let setup_key = Memo::new(move |_| {
        data.get().map(|d| {
            (
                d.listening.port,
                d.listening.error.clone(),
                d.listening.advertise.clone(),
                d.last_heard.clone(),
                d.audio.as_ref().is_some_and(|a| a.helper),
            )
        })
    });
    let lost = Memo::new(move |_| {
        inst.get().is_some_and(|i| !i.online)
            && data.get().and_then(|d| d.audio).is_some_and(|a| a.helper)
    });
    let has_pending = Memo::new(move |_| !pending.get().is_empty());
    let has_advice = Memo::new(move |_| advice.get().is_some());
    let has_status = Memo::new(move |_| st.get().is_some());
    let mode_now = Memo::new(move |_| st.get().map(|s| s.mode).unwrap_or_default());
    let heard_key = Memo::new(move |_| {
        (
            inst.get().and_then(|i| i.band).unwrap_or_default(),
            st.get().map(|s| s.mode).unwrap_or_default(),
        )
    });

    view! {
        <style>{DIGITAL_CSS}</style>
        <header style="display: flex; align-items: center; gap: 8px 12px; flex-wrap: wrap">
            <h1>"Digital"</h1>
            <Seg label="Mode" value=tab options=pairs(&[("wsjtx", "FT8 / FT4"), ("sstv", "SSTV")]) on_change=set_tab />
            {move || (tab.get() == "wsjtx").then(|| view! {
                {move || (inst_ids.get().len() > 1).then(|| view! {
                    <Seg label="WSJT-X instance" value=Signal::derive(move || inst.get().map(|i| i.id).unwrap_or_default()) options={inst_ids.get().into_iter().map(|i| (i.clone(), i)).collect::<Vec<_>>()} on_change=Callback::new(move |v| pick.set(Some(v))) />
                })}
                <Seg label="Detail" value=Signal::derive(move || if advanced.get() { "a".to_string() } else { "s".to_string() }) options=pairs(&[("s", "Simple"), ("a", "Advanced")]) on_change=toggle_advanced />
                // takes only the room that is left: a sound that is named must not wrap the header and move the list
                <div style="flex: 1 1 0; min-width: 0; display: flex; justify-content: flex-end; overflow: hidden">
                {move || { let s = alerts.said.get(); s.first().cloned().filter(|x| !narrow.get() && now.get() - x.at < 120_000.0).map(|x| view! {
                    <span class=if x.kind == AlertKind::Problem { "ss-tag ss-bad" } else { "ss-tag ss-info" } title=format!("The last sound: {}", x.kind.sound().to_lowercase()) style="min-width: 0; max-width: 420px; overflow: hidden; text-overflow: ellipsis">{x.text.clone()}</span> }) }}
                </div>
                {move || if !ws.err.get().is_empty() {
                    view! { <span class="ss-tag ss-bad" role="alert" title=ws.err.get()>"Server not answering, this is the last it said"</span> }.into_any()
                } else if let Some(i) = inst.get() {
                    if narrow.get() && i.online { ().into_any() } else {
                        view! { <span class=if i.online { "ss-tag ss-good" } else { "ss-tag ss-warn" }><Dot color={if i.online { "var(--good-ink)" } else { "var(--warn-ink)" }} size=6 />{format!("{}{}{}", i.id, if i.version.is_empty() { String::new() } else { format!(" {}", i.version) }, if i.online { "" } else { " · not heard for a minute" })}</span> }.into_any()
                    }
                } else if data.get().is_some() { view! { <span class="ss-tag">"WSJT-X not linked"</span> }.into_any() } else { ().into_any() }}
                {move || (!narrow.get()).then(|| view! { <crate::components::rxaudio::RxMeter /> })}
                <SoundsButton said=alerts.said alerts=alerts audio=audio open=Signal::derive(move || pop.get() == 1) set_open=Callback::new(move |v: bool| pop.set(if v { 1 } else { 0 })) />
                {move || (!narrow.get()).then(|| view! { <HelpButton open=Signal::derive(move || pop.get() == 2) set_open=Callback::new(move |v: bool| pop.set(if v { 2 } else { 0 })) /> })}
            })}
        </header>
        {move || if tab.get() == "sstv" { view! { <SstvTab narrow=narrow /> }.into_any() } else { view! {
            <Confirmations inst=inst />
            <SstvOnBanner on_open=Callback::new(move |_| set_tab.run("sstv".into())) />
            <ActionBar inst=inst rig=rig bands=Signal::derive(move || advice.get().map(|a| a.bands).unwrap_or_default()) narrow=narrow tries=first_tries suggest=Signal::derive(move || advice.get().and_then(|a| a.power)) on_halt=Callback::new(move |_: ()| halt.run("button")) on_cq=call_cq on_stop_cq=stop_cq cq_armed=cq_armed />
            {move || no_inst.get().then(|| view! { {move || setup_key.get().map(|(port, error, host, last_heard, helper)| view! { <Setup port=port error=error host=host last_heard=last_heard helper=helper /> })} })}
            {move || lost.get().then(|| view! {
                <section class="ss-panel" role="status" aria-label="WSJT-X not sending" style="padding: 10px 14px; display: flex; flex-direction: column; gap: 6px">
                    <span style="font-size: 13px"><b>"WSJT-X has not been heard for a minute."</b>" It may have quit or hung on the station computer."</span>
                    <StartWsjtx />
                </section> })}
            {move || (has_inst.get() && advanced.get()).then(|| view! {
                <Passband inst=inst quiet=Signal::derive(move || advice.get().map(|a| a.quiet).unwrap_or_default()) on_pick=answer_seq
                    answerable=Callback::new(move |d: WDecode| inst.get().is_some_and(|i| row_action(&d, &row_ctx(&i, now.get(), derived.get().stalled.as_deref())).is_some()))
                    can_set_rx=Signal::derive(move || inst.get().is_some_and(|i| i.online))
                    on_set_rx=Callback::new(move |hz: f64| { if let Some(i) = inst.get_untracked() { let id = i.id.clone(); act(async move { wsjtx::configure(&id, serde_json::json!({ "rxDf": hz })).await }, move |_| format!("Rx offset {} Hz.", num(hz))); } }) />
            })}
            {move || has_inst.get().then(|| view! {
                <div class="dg-cols">
                    <div class="dg-main">
                        <Strip qso=Signal::derive(move || derived.get().qso) best=best idle=idle note=line narrow=narrow transmitting=Signal::derive(move || st.get().is_some_and(|s| s.transmitting)) tx_on=Signal::derive(move || st.get().is_some_and(|s| s.tx_enabled)) armed=strip_armed
                            on_reply=Callback::new(move |q: QsoStrip| { if let Some(r) = q.rescue.clone() { if guarded(&bare(&q.call)) { let said = format!("Picking the contact with {} back up.", q.call); reply_with(r.seq, q.call.clone(), r.message, said); } } })
                            on_log=log_it on_dismiss=Callback::new(move |q: QsoStrip| dismissed.set(qso_key(&q))) on_call=Callback::new(move |b: Best| answer_seq.run(b.seq))
                            on_changed=Callback::new(move |b: Best| { let p = Picked { seq: b.seq, message: String::new(), call: b.call.clone() }; sent_nothing(&p, "the button had just changed", format!("The button changed to {} just as you clicked, so nothing was sent. Click again.", b.call)); }) />
                        <BandActivity inst=inst advice=advice_sig awards=ws.awards busy=busy_sig stalled=stalled_sig armed=Signal::derive(move || armed_now.get()) advanced=advanced narrow=narrow radio_down=radio_down filters=filters on_pick=answer on_nothing=on_nothing on_unqueue=on_unqueue />
                    </div>
                    <div class="dg-side">
                        {move || has_pending.get().then(|| view! { <Held list=pending reload=load_pending /> })}
                        {move || has_advice.get().then(|| view! { <SessionCard advice=advice_sig on_log=log_it /> })}
                        <QsoCard inst=inst data=data advanced=advanced />
                        {move || advanced.get().then(|| view! { <HistoryCard /> })}
                        {move || { let (b, m) = heard_key.get(); view! { <HeardCard band=b mode=m size=290 /> } }}
                        {move || (advanced.get() && has_status.get()).then(|| view! { <ModeCard mode=mode_now /> })}
                        {move || advanced.get().then(|| view! {
                            <section class="ss-panel" aria-label="WSJT-X status" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
                                <h2>"WSJT-X status"</h2>
                                <WsjtxStatus inst=inst />
                            </section> })}
                        <RecentContacts inst=Signal::derive(move || inst.get()) bump=logged_n />
                    </div>
                </div> })}
            {move || (!has_inst.get()).then(|| view! {
                {move || has_pending.get().then(|| view! { <Held list=pending reload=load_pending /> })}
                <RecentContacts inst=Signal::derive(move || None::<WInstance>) bump=Signal::derive(String::new) no_inst=true />
            })}
        }.into_any() }}
    }
}
