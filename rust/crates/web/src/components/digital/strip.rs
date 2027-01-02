//! The line he reads, pinned right above the list: the contact under way (who, which step, what next, tries left),
//! and between contacts the best station to call next. Its height never changes, so the list below never jumps
//! (web/src/components/digital/Strip.tsx). Buttons only call back into the screen, which holds the guards.
use crate::api::digital::{Best, QsoStrip};
use crate::util::*;
use leptos::prelude::*;

const STEPS: [&str; 5] = ["Call", "Report", "R-report", "RR73", "73"];

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    /// warn | bad
    pub tone: Option<&'static str>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Armed {
    pub target: String,
    pub drop: String,
    pub at: f64,
}

fn steps(step: f64, short: bool, stalled: bool) -> impl IntoView {
    let cur = (step as usize).min(4);
    view! {
        <div class="dg-steps" role="img" aria-label=format!("Step {} of 5: {}", ((step as usize) + 1).min(5), STEPS[cur])>
            {STEPS.iter().enumerate().map(|(i, s)| {
                let cls = if (i as f64) < step { "done" } else if i as f64 == step && !stalled { "cur" } else { "" };
                view! { <span class=cls><i></i>{if short && i != cur { "" } else { *s }}</span> }
            }).collect_view()}
        </div>
    }
}

#[component]
pub fn Strip(
    #[prop(into)] qso: Signal<Option<QsoStrip>>,
    #[prop(into)] best: Signal<Option<Best>>,
    /// The line when nothing is on and nobody stands out.
    #[prop(into)]
    idle: Signal<String>,
    /// A second line between contacts: why the last try failed, a problem.
    #[prop(into)]
    note: Signal<Option<Note>>,
    #[prop(into)] narrow: Signal<bool>,
    #[prop(into)] transmitting: Signal<bool>,
    /// Enable Tx is on: the contact is still being worked, however stalled.
    #[prop(into)]
    tx_on: Signal<bool>,
    #[prop(into)] armed: Signal<Option<Armed>>,
    on_reply: Callback<QsoStrip>,
    on_log: Callback<String>,
    on_dismiss: Callback<QsoStrip>,
    on_call: Callback<Best>,
    /// The button had just changed: nothing is sent for this one.
    on_changed: Callback<Best>,
) -> impl IntoView {
    // the best call changes by itself: not under the pointer, and a click right after a change counts for nothing
    let hold: RwSignal<Option<Best>> = RwSignal::new(None);
    let over = RwSignal::new(false);
    let changed_at = StoredValue::new(0.0f64);
    let shown = Memo::new(move |_| {
        if over.get() && hold.get().is_some() && best.get().is_some() {
            hold.get()
        } else {
            best.get()
        }
    });
    Effect::new(move |_| {
        let s = shown.get();
        let h = hold.get_untracked();
        let same = match (&s, &h) {
            (None, None) => true,
            (Some(a), Some(b)) => a.seq == b.seq && a.call == b.call,
            _ => false,
        };
        if !same {
            changed_at.set_value(now_ms());
            hold.set(s);
        }
    });
    // the buttons swap places when a contact starts or ends (a double-click on "Let it go" must not land on "Call")
    let btns = Memo::new(move |_| match qso.get() {
        Some(q) => format!(
            "q|{}|{}|{}|{}",
            q.call,
            q.rescue.is_some() as u8,
            q.can_log as u8,
            (q.stage == "stalled" && !tx_on.get()) as u8
        ),
        None => format!("b|{}", shown.get().map(|s| s.call).unwrap_or_default()),
    });
    let swap: StoredValue<(String, f64)> = StoredValue::new((btns.get_untracked(), 0.0));
    Effect::new(move |_| {
        let b = btns.get();
        if swap.with_value(|s| s.0 != b) {
            swap.set_value((b, now_ms()));
        }
    });
    let settled = move || now_ms() - swap.with_value(|s| s.1) > 600.0;
    let stalled = move || qso.get().is_some_and(|q| q.stage == "stalled");
    let bg = move || match qso.get() {
        None => "var(--sunken)",
        Some(q) if q.stage == "stalled" => "var(--warn-soft)",
        Some(_) if transmitting.get() => "var(--bad-soft)",
        Some(q) if q.stage == "done" => "var(--good-soft)",
        _ => "var(--info-soft)",
    };
    let left = move || {
        qso.get()
            .filter(|q| q.tries_limit > 0 && q.stage == "calling")
            .map(|q| (q.tries_limit - q.tries).max(0))
    };
    view! {
        <div class="dg-strip">
            <section class="dg-strip-in" aria-label="Contact now" style=move || {
                let border = if stalled() { "box-shadow: inset 0 0 0 1.5px var(--warn-ink);" } else if transmitting.get() && qso.get().is_some() { "box-shadow: inset 0 0 0 1.5px var(--bad-ink);" } else { "" };
                let rows = if qso.get().is_none() && best.get().is_none() && narrow.get() { " grid-template-rows: 1fr 0;" } else { "" };
                format!("background: {};{border}{rows}", bg())
            }>
                {move || match qso.get() {
                    Some(q) => {
                        let narrow_now = narrow.get();
                        let stalled_now = q.stage == "stalled";
                        let tx = transmitting.get();
                        let now_t = q.now.trim_end_matches('.').to_string();
                        let next_t = q.next.trim_end_matches('.').to_string();
                        let title = format!("{}. {}", q.now, q.next);
                        let hears = (!narrow_now && q.stage == "calling").then(|| q.hears.clone().filter(|h| h.kind != "weak")).flatten();
                        view! {
                            <div style="min-width: 0; display: flex; flex-direction: column; gap: 4px; justify-content: center">
                                <div style=format!("display: flex; align-items: center; gap: 12px; min-width: 0; flex-wrap: {}; row-gap: 2px", if narrow_now { "wrap" } else { "nowrap" })>
                                    <span class="m" style="font-size: 17px; font-weight: 700; white-space: nowrap">{if q.stage == "cq" { "CQ".to_string() } else { q.call.clone() }}</span>
                                    {(q.stage != "cq").then(|| steps(q.step, narrow_now, stalled_now))}
                                    {left().map(|l| view! { <span class="ss-muted" style="font-size: 12px; white-space: nowrap">{if q.tries == 0 { format!("{} {}", q.tries_limit, if q.tries_limit == 1 { "try" } else { "tries" }) } else if l != 0 { format!("{l} {} left", if l == 1 { "try" } else { "tries" }) } else { "last try".to_string() }}</span> })}
                                    {hears.map(|h| view! { <span class="ss-tag ss-good dg-ell" title=h.text.clone()>{h.text.clone()}</span> })}
                                </div>
                                <div class=if narrow_now { None } else { Some("dg-ell") } role="status" style=format!("font-size: 13px;{}", if narrow_now { " overflow: hidden; max-height: 38px" } else { "" }) title=title>
                                    <b style=format!("font-weight: 600;{}", if stalled_now { " color: var(--warn-ink)" } else if tx { " color: var(--bad-ink)" } else { "" })>{format!("{now_t}.")}</b>
                                    {(!next_t.is_empty()).then(|| view! { <span class="ss-muted">{format!(" {next_t}.")}</span> })}
                                </div>
                            </div>
                        }.into_any()
                    }
                    None => {
                        let s = shown.get();
                        let narrow_now = narrow.get();
                        let title = match &s { Some(s) => format!("{}: {}", s.call, s.reason), None => idle.get() };
                        view! {
                            <div style="min-width: 0; display: flex; flex-direction: column; gap: 4px; justify-content: center">
                                <div class=if narrow_now { "" } else { "dg-ell" } style=format!("font-size: {}px;{}", if s.is_some() { 14 } else { 13 }, if narrow_now { " overflow: hidden; max-height: 38px" } else { "" }) title=title>
                                    {match s.clone() {
                                        Some(s) => view! { <span class="ss-muted" style="font-size: 12px">"Call next "</span><b class="m" style="font-size: 15px">{s.call.clone()}</b>{format!(": {}", s.reason)} }.into_any(),
                                        None => view! { <span class="ss-muted">{idle.get()}</span> }.into_any(),
                                    }}
                                </div>
                                {move || note.get().map(|n| {
                                    let color = match n.tone { Some("bad") => "var(--bad-ink)", Some("warn") => "var(--warn-ink)", _ => "var(--ink-2)" };
                                    view! { <div class="dg-ell" role="status" title=n.text.clone() style=format!("font-size: 12px; color: {color}")>{n.text.clone()}</div> }
                                })}
                            </div>
                        }.into_any()
                    }
                }}
                <div class="dg-strip-btns" on:pointerenter=move |_| over.set(true) on:pointerleave=move |_| over.set(false)>
                    {move || {
                        let q = qso.get();
                        match q {
                            Some(q) => {
                                let stalled_now = q.stage == "stalled";
                                let armed_chip = armed.get().map(|a| view! { <span class="ss-tag ss-warn" role="alert" style="font-weight: 600">{format!("Click again to drop {}", a.drop)}</span> });
                                let rescue = q.rescue.clone().map(|r| { let q2 = q.clone(); view! { <button class="ss-btn ss-btn-primary" title=format!("Answers \"{}\"", r.message) on:click=move |_| { if settled() { on_reply.run(q2.clone()); } }>"Pick it back up"</button> } });
                                let log = q.can_log.then(|| { let c = q.call.clone(); view! { <button class="ss-btn" title="Both reports went across: put it in the log" on:click=move |_| on_log.run(c.clone())>"Log it"</button> } });
                                let go = ((stalled_now || (q.stage == "done" && q.can_log)) && !tx_on.get()).then(|| { let q2 = q.clone(); view! { <button class="ss-btn" title="Stop showing this contact" on:click=move |_| on_dismiss.run(q2.clone())>"Let it go"</button> } });
                                view! { {armed_chip}{rescue}{log}{go} }.into_any()
                            }
                            None => shown.get().map(|s| { let s2 = s.clone(); view! { <button class="ss-btn ss-btn-primary" on:click=move |_| { if settled() && now_ms() - changed_at.get_value() > 400.0 { on_call.run(s2.clone()); } else { on_changed.run(s2.clone()); } }>{format!("Call {}", s.call)}</button> } }).into_any(),
                        }
                    }}
                </div>
            </section>
        </div>
    }
}
