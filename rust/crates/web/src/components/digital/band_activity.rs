//! Band activity: what WSJT-X decoded in the last four periods, newest first, with our own transmissions in their
//! place. A click on a CQ or a call to you answers it, as a double-click in WSJT-X would
//! (web/src/components/digital/BandActivity.tsx). This file never sends a request: a click calls `on_pick`, and the
//! screen (screens/digital.rs `answer`) holds every guard.
//!
//! The list holds still (2027-01-02: presses were lost in the seconds he clicks). It is laid out once, as a period's
//! first decodes come in; until the next period every row keeps its place (`logic::settle`): late decodes go under
//! their period, our own transmission is named in the newest header, and a change above the row under the pointer is
//! scrolled away. A press acts on the station that was under the pointer as the button went down (`hooks::use_press`).
//! Only the 300 ms after the whole list moved refuse a press, and say so (`on_nothing`).
use super::{
    hooks::{LetGo, Press, perf_now, use_now, use_press, use_width},
    logic::*,
    strip::Armed,
};
use crate::{
    api::{digital::DigitalAdvice, wsjtx::*},
    callpanel::CallInfo,
    components::calllink::{LookupButton, qrz_url},
    geo::grid_path,
    util::*,
};
use leptos::prelude::*;
use std::collections::HashMap;
use wasm_bindgen::JsCast;

const GRAY: &str = "var(--muted)";
fn signed(n: f64) -> String {
    if n > 0.0 {
        format!("+{}", num(n))
    } else {
        num(n)
    }
}
/// 1 to 4: a quarter each of what a station on 40 m heard in a week. -14, -9 and -2 dB are where a bar is added.
fn bars(snr: f64) -> usize {
    1 + [-14.0, -9.0, -2.0].iter().filter(|x| snr >= **x).count()
}
/// Signal bars, for the eye only: the dB beside them says the same.
fn signal_bars(snr: f64) -> impl IntoView {
    let n = bars(snr);
    view! {
        <span class="dg-sig" aria-hidden="true">
            {(1..=4).map(|i| view! { <i class=if i <= n { "on" } else { "" }></i> }).collect_view()}
        </span>
    }
}
/// What a press was made on.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub seq: i64,
    pub message: String,
    pub call: String,
}
impl Picked {
    pub fn of(d: &WDecode) -> Picked {
        Picked {
            seq: d.seq,
            message: d.message.clone(),
            call: d.call().to_string(),
        }
    }
}
/// A click this soon after everything moved was meant for what stood there before (ms).
const MOVED_MS: f64 = 300.0;
/// The pointer moved this lately: a press may be coming, so the next period waits (ms), but never longer than
/// `HOLD_MAX`.
const AIMING_MS: f64 = 250.0;
const HOLD_MAX: f64 = 600.0;
fn ago_text(ms: f64) -> String {
    if ms < 90_000.0 {
        format!("{} s ago", (ms / 1000.0).round())
    } else if ms < 5_400_000.0 {
        format!("{} min ago", (ms / 60_000.0).round())
    } else {
        format!("{} h ago", (ms / 3_600_000.0).round())
    }
}

/// Set the filters to look for new grids; the Digital page takes them when it opens.
pub fn look_for_grids(this_band: bool) {
    local_set(KEY_LOOKING, if this_band { "gridband" } else { "grid" });
}
pub fn use_filters() -> RwSignal<Filters> {
    RwSignal::new(stored_filters())
}
fn set_cq_only(f: RwSignal<Filters>, v: bool) {
    local_set(KEY_CQ_ONLY, if v { "1" } else { "0" });
    f.update(|x| x.cq_only = v);
}
fn set_long_shots(f: RwSignal<Filters>, v: bool) {
    local_set(KEY_LONG_SHOTS, if v { "1" } else { "0" });
    f.update(|x| x.long_shots = v);
}
fn set_hide_tail(f: RwSignal<Filters>, v: bool) {
    local_set(KEY_HIDE_TAIL, if v { "1" } else { "0" });
    f.update(|x| x.hide_tail = v);
}
fn set_looking(f: RwSignal<Filters>, v: Looking) {
    local_set(KEY_LOOKING, v.name());
    f.update(|x| x.looking = v);
}

#[derive(Clone, PartialEq)]
pub struct RowInfo {
    pub d: WDecode,
    pub period: usize,
    pub tier: RowTier,
    pub action: Option<RowAction>,
    /// Seconds left to answer in the next period; 0 once it is too late.
    pub left: i64,
    /// A click now waits for the slot after this one.
    pub next: bool,
    /// In a QSO with someone else: a click queues this station for after it.
    pub queue: bool,
    /// This station is the one queued.
    pub queued: bool,
    /// The station a second click would drop, when one click has been made.
    pub armed: Option<String>,
    pub chips: Vec<RowChip>,
    pub chips_title: String,
    pub name: String,
    pub place: String,
    pub dist: String,
    pub grid: String,
    /// Dial frequency in MHz and the mode, for the panel a click on the call opens.
    pub freq: Option<f64>,
    pub mode: Option<String>,
}
/// (label, colour, why)
fn answer_text(p: &RowInfo) -> (String, &'static str, String) {
    let call = p.d.call();
    if p.queued {
        (
            "queued".into(),
            "var(--ink-2)",
            format!(
                "{call} is called once your contact is over and they are free. Halt or another click cancels it."
            ),
        )
    } else if p.action == Some(RowAction::Queue) {
        (
            "call when free".into(),
            "var(--ink-2)",
            format!("{call} is working someone else: a click calls them once they are free"),
        )
    } else if p.queue && p.action != Some(RowAction::Rescue) {
        (
            "queue next".into(),
            "var(--ink-2)",
            format!(
                "A click calls {call} once your contact is over (and they are free). Your contact goes on."
            ),
        )
    } else if p.action == Some(RowAction::Tail) {
        (
            "call next".into(),
            "var(--ink-2)",
            format!("{call} just finished with someone: a click calls them in the next slot"),
        )
    } else if p.action == Some(RowAction::Rescue) {
        (
            "pick up".into(),
            "var(--ink)",
            format!("Your contact with {call} stalled: a click answers this message"),
        )
    } else if p.left > 0 {
        (
            format!("answer · {} s", p.left),
            "var(--ink)",
            "Time left before your slot starts: click to answer now".into(),
        )
    } else if p.next {
        (
            "answer next".into(),
            "var(--ink-2)",
            "Too late in this slot to be heard: a click answers in your next one".into(),
        )
    } else {
        ("answer".into(), "var(--ink-2)", "Sends your answer in your slot. Just after it starts, it goes out at once with the start cut off.".into())
    }
}
fn row_style(p: &RowInfo) -> String {
    let dim = p.tier == RowTier::Skip;
    let bg = row_color(p.tier, p.period);
    format!(
        "{}opacity: {};{}",
        bg.map(|b| format!("background: {b}; ")).unwrap_or_default(),
        if p.action.is_some() || p.period == 0 || p.d.to_me {
            "1"
        } else {
            "0.85"
        },
        if dim {
            format!(" color: {GRAY}")
        } else {
            String::new()
        }
    )
}

/// A decode's text with the sending call in bold (also inside <> for a hashed call).
fn message_view(d: &WDecode, muted: bool) -> AnyView {
    let Some(call) = d.call.clone().filter(|c| !c.is_empty()) else {
        return d.message.clone().into_any();
    };
    let at = d.message.find(&call).filter(|i| {
        let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || c == '<' || c == '>');
        edge(d.message[..*i].chars().next_back())
            && edge(d.message[i + call.len()..].chars().next())
    });
    let Some(at) = at else {
        return d.message.clone().into_any();
    };
    let (before, after) = (
        d.message[..at].to_string(),
        d.message[at + call.len()..].to_string(),
    );
    let weight = if muted { "inherit" } else { "600" };
    view! { {before}<span style=format!("font-weight: {weight}")>{call}</span>{after} }.into_any()
}

#[component]
fn Chips(
    #[prop(into)] chips: Signal<Vec<RowChip>>,
    #[prop(into)] title: Signal<String>,
) -> impl IntoView {
    view! {
        <div class="dg-chips" title=move || { let t = title.get(); if t.is_empty() { None } else { Some(t) } }>
            {move || chips.get().into_iter().map(|c| view! { <span class=c.cls.clone() style=format!("{}{}", c.color.as_ref().map(|x| format!("color: {x}; ")).unwrap_or_default(), c.bg.as_ref().map(|x| format!("background: {x}")).unwrap_or_default())>{c.text.clone()}</span> }).collect_view()}
        </div>
    }
}

/// The label of a row that asks "Click again to drop" is kept, unseen, so the row keeps its size.
fn under(p: &RowInfo) -> &'static str {
    if p.armed.is_some() {
        "; visibility: hidden"
    } else {
        ""
    }
}

#[component]
fn Row(
    seq: i64,
    props: Memo<HashMap<i64, RowInfo>>,
    advanced: Signal<bool>,
    show_place: Signal<bool>,
    show_dist: Signal<bool>,
    on_key: Callback<i64>,
) -> impl IntoView {
    let p = move || props.with(|m| m.get(&seq).cloned());
    let action = Memo::new(move |_| p().and_then(|p| p.action));
    let chips = Memo::new(move |_| p().map(|p| p.chips).unwrap_or_default());
    let chips_title = Memo::new(move |_| p().map(|p| p.chips_title).unwrap_or_default());
    let msg = Memo::new(move |_| p().map(|p| (p.d.clone(), p.tier == RowTier::Skip)));
    let look = Memo::new(move |_| {
        p().filter(|p| !p.d.call().is_empty()).map(|p| CallInfo {
            call: p.d.call().to_string(),
            freq: p.freq,
            mode: p.mode.clone().filter(|m| !m.is_empty()),
            grid: Some(p.grid.clone()),
        })
    });
    let has_call = Memo::new(move |_| look.with(|l| l.is_some()));
    let tier = move || p().map(|p| p.tier).unwrap_or(RowTier::Plain);
    view! {
        <tr data-seq=seq.to_string() data-ans={move || action.get().map(|a| a.name())} class=move || if action.get().is_some() { "click" } else { "" }
            title=move || p().and_then(|p| match p.action { Some(RowAction::Answer) => Some(format!("Answer {}", p.d.call())), Some(_) => Some(answer_text(&p).2), None => None })
            tabindex={move || action.get().map(|_| "0")}
            on:keydown=move |e: web_sys::KeyboardEvent| { if action.get_untracked().is_some() && e.key() == "Enter" && !e.repeat() { e.prevent_default(); on_key.run(seq); } }
            style=move || p().map(|p| row_style(&p)).unwrap_or_default()>
            <td style="padding: 0 0 0 4px; overflow: visible">{move || has_call.get().then(|| view! { <LookupButton info=look /> })}</td>
            {move || advanced.get().then(|| view! { <td class="m" style="color: var(--muted)">{p().map(|p| p.d.utc.clone())}</td> })}
            <td class="m" style="white-space: nowrap">{move || p().map(|p| signal_bars(p.d.snr))}<span class="dg-db">{move || p().map(|p| signed(p.d.snr))}</span></td>
            {move || advanced.get().then(|| view! { <td class="m" style="color: var(--muted)">{p().map(|p| format!("{:.1}", p.d.dt))}</td><td class="m">{p().map(|p| num(p.d.df))}</td> })}
            <td class="m" title=move || p().map(|p| p.d.message.clone()) style=move || p().map(|p| format!("font-weight: {};{}", if matches!(p.tier, RowTier::Must | RowTier::You) { 600 } else { 400 }, if p.d.low_confidence { " color: var(--muted)" } else { "" })).unwrap_or_default()>
                {move || msg.get().map(|(d, muted)| message_view(&d, muted))}
            </td>
            {move || show_place.get().then(|| view! { <td style=move || format!("font-size: 12px; color: {}", if tier() == RowTier::Skip { GRAY } else { "var(--ink-2)" }) title=move || p().and_then(|p| { let s = [p.name.clone(), p.place.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "); (!s.is_empty()).then_some(s) })>{move || p().map(|p| format!("{}{}{}", p.name, if !p.name.is_empty() && !p.place.is_empty() { " · " } else { "" }, p.place))}</td> })}
            {move || show_dist.get().then(|| view! { <td class="m" style=move || format!("font-size: 12px; color: {}; text-align: right", if tier() == RowTier::Skip { GRAY } else { "var(--ink-2)" }) title=move || p().map(|p| p.grid.clone()).filter(|g| !g.is_empty())>{move || p().map(|p| p.dist.clone())}</td> })}
            <td><Chips chips=chips title=chips_title /></td>
            <td style="text-align: right; padding-inline: 6px">
                // the label keeps its room under the drop question: a row that shrinks moves the rows under a click
                {move || p().filter(|p| p.action.is_some()).map(|p| { let (label, color, why) = answer_text(&p); view! { <span class="ss-tag m" style=format!("color: {color}; background: color-mix(in srgb, var(--surface) 72%, transparent); font-size: 11.5px{}", under(&p)) title=why>{label}</span> } })}
                {move || p().and_then(|p| p.armed).map(|a| view! { <span class="ss-tag dg-armed" role="alert">{format!("Click again to drop {a}")}</span> })}
            </td>
        </tr>
    }
}

/// The same row on a phone: two lines, the whole of it answers, and a small button opens QRZ.
#[component]
fn Card(
    seq: i64,
    /// Two lines or one, as it was when the row came in.
    tall: bool,
    props: Memo<HashMap<i64, RowInfo>>,
    on_key: Callback<i64>,
) -> impl IntoView {
    let p = move || props.with(|m| m.get(&seq).cloned());
    let action = Memo::new(move |_| p().and_then(|p| p.action));
    let chips = Memo::new(move |_| p().map(|p| p.chips).unwrap_or_default());
    let chips_title = Memo::new(move |_| p().map(|p| p.chips_title).unwrap_or_default());
    view! {
        <div class="dg-card" data-seq=seq.to_string() data-ans={move || action.get().map(|a| a.name())} role={move || action.get().map(|_| "button")} tabindex={move || action.get().map(|_| "0")}
            aria-label=move || p().filter(|p| p.action.is_some()).map(|p| format!("{}: {}", answer_text(&p).0, p.d.message))
            title=move || p().filter(|p| p.action.is_some()).map(|p| answer_text(&p).2)
            on:keydown=move |e: web_sys::KeyboardEvent| { if action.get_untracked().is_some() && e.key() == "Enter" && !e.repeat() && e.target() == e.current_target() { e.prevent_default(); on_key.run(seq); } }
            style=move || p().map(|p| format!("{}{}{}{}", row_style(&p), if p.action.is_some() { "; cursor: pointer" } else { "" }, if tall { "; height: 58px" } else { "; height: 30px; padding-block: 0" }, "")).unwrap_or_default()>
            <div style="min-width: 0">
                <div class="dg-ell m" style="font-size: 13.5px">
                    {move || p().map(|p| signal_bars(p.d.snr))}
                    <span style=move || format!("display: inline-block; width: 34px;{}", if p().is_some_and(|p| p.tier == RowTier::Skip) { "" } else { " color: var(--muted)" })>{move || p().map(|p| signed(p.d.snr))}</span>
                    <span style=move || format!("font-weight: {}", if p().is_some_and(|p| matches!(p.tier, RowTier::Must | RowTier::You) || p.action.is_some()) { 600 } else { 400 })>{move || p().map(|p| p.d.message.clone())}</span>
                </div>
                {tall.then(|| view! {
                    <div style="display: flex; gap: 6px; align-items: center; min-width: 0; margin-top: 3px">
                        <Chips chips=chips title=chips_title />
                        {move || (chips.get().len() < 2).then(|| view! { <span class="dg-ell" style=format!("font-size: 12px; color: {}; flex: 1 1 40px", if p().is_some_and(|p| p.tier == RowTier::Skip) { GRAY } else { "var(--ink-2)" })>{p().map(|p| [if p.place.is_empty() { p.name.clone() } else { p.place.clone() }, p.dist.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))}</span> })}
                    </div> })}
            </div>
            {move || p().map(|p| {
                    let label = p.action.map(|_| answer_text(&p));
                    let hide = under(&p);
                    let qrz = (p.d.call.is_some() && tall && p.action.is_none()).then(|| { let c = p.d.call().to_string(); view! { <a class="ss-btn" href=qrz_url(&c) target="_blank" rel="noreferrer" aria-label=format!("Open {c} on QRZ.com") on:click=|e| e.stop_propagation() style="min-height: 40px; padding: 0 8px; font-size: 11px; color: var(--muted)">"QRZ"</a> } });
                    view! { <div style="display: flex; gap: 6px; align-items: center">{label.map(|(l, c, _)| view! { <span class="ss-tag m" style=format!("color: {c}; background: color-mix(in srgb, var(--surface) 75%, transparent); font-size: 11.5px{hide}")>{l}</span> })}{qrz}</div> }
            })}
            {move || p().and_then(|p| p.armed).map(|a| view! { <span class="ss-tag dg-armed" role="alert">{format!("Tap again to drop {a}")}</span> })}
        </div>
    }
}

#[derive(Clone, PartialEq)]
struct Group {
    u: String,
    p: usize,
    /// Decodes the filters pass.
    count: usize,
    mine: Vec<WSent>,
    live: bool,
    when: String,
}
#[derive(Clone, PartialEq, Default)]
struct Computed {
    groups: HashMap<String, Group>,
    want: Vec<Want>,
    /// Every row of the newest period that a click answers has its chance of an answer.
    judged: bool,
    /// Our transmissions in these periods, oldest first.
    sent: Vec<WSent>,
    rows: HashMap<i64, RowInfo>,
    hidden: usize,
}
/// Why a press on a station sends nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nothing {
    Moved,
    Away,
    Long,
}
impl Nothing {
    fn of(moved: bool, how: LetGo) -> Option<Nothing> {
        match how {
            LetGo::Away => Some(Nothing::Away),
            LetGo::Long => Some(Nothing::Long),
            LetGo::Here => moved.then_some(Nothing::Moved),
        }
    }
}
#[derive(Clone, PartialEq)]
enum Item {
    Head(String),
    Sent(String, usize),
    Row(String, Place),
}
impl Item {
    /// The same for as long as the line stands: a line whose key changes is built anew.
    fn key(&self) -> String {
        match self {
            Item::Head(u) => format!("h|{u}"),
            Item::Sent(u, k) => format!("s|{u}|{k}"),
            Item::Row(u, p) => format!("r|{u}|{}|{}", p.seq, p.tall),
        }
    }
}
fn head_text(g: &Group) -> String {
    format!(
        "{}{} · {}",
        fmt_utc(&g.u),
        if g.when.is_empty() {
            String::new()
        } else {
            format!(" · {}", g.when)
        },
        if !g.mine.is_empty() {
            "you transmitted".to_string()
        } else {
            format!("{} decode{}", g.count, if g.count == 1 { "" } else { "s" })
        }
    )
}
fn head_style(g: &Group, first: bool) -> String {
    format!(
        "background: {}; color: {}; font-size: 11px; font-weight: 600; padding: 3px 10px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;{}",
        "var(--sunken)",
        if g.live { "var(--ink)" } else { "var(--muted)" },
        if !first {
            " border-top: 2px solid var(--line)"
        } else {
            ""
        }
    )
}

#[component]
pub fn BandActivity(
    inst: Memo<Option<WInstance>>,
    #[prop(into)] advice: Signal<Option<DigitalAdvice>>,
    #[prop(into)] awards: Signal<Option<WAwards>>,
    #[prop(into)] busy: Signal<Option<String>>,
    #[prop(into)] stalled: Signal<Option<String>>,
    #[prop(into)] armed: Signal<Option<Armed>>,
    #[prop(into)] advanced: Signal<bool>,
    #[prop(into)] narrow: Signal<bool>,
    #[prop(into)] radio_down: Signal<bool>,
    filters: RwSignal<Filters>,
    on_pick: Callback<Picked>,
    /// The list had just moved: nothing is sent for this one.
    on_nothing: Callback<(Picked, Nothing)>,
    on_unqueue: Callback<String>,
) -> impl IntoView {
    let now = use_now(500);
    let laid: RwSignal<Vec<Laid>> = RwSignal::new(vec![]);
    let filters_on = RwSignal::new(false);
    let box_ref = NodeRef::<leptos::html::Div>::new();
    let width = use_width(box_ref);
    let st = move || inst.get().and_then(|i| i.status);
    let hamalerts = use_context::<crate::components::hamalert::HamAlerts>();
    let computed = Memo::new(move |_| {
        let ham = hamalerts
            .map(|h| crate::components::hamalert::by_call(&h.0.get()))
            .unwrap_or_default();
        let Some(inst) = inst.get() else {
            return Computed::default();
        };
        let now = now.get();
        let (advice, awards, f, busy, stalled, armed) = (
            advice.get(),
            awards.get(),
            filters.get(),
            busy.get(),
            stalled.get(),
            armed.get(),
        );
        let st = inst.status.clone();
        let p_s = inst
            .period_s
            .unwrap_or(if st.as_ref().is_some_and(|s| s.mode == "FT4") {
                7.5
            } else {
                15.0
            });
        let (periods, recent, sent) = recent_periods(&inst);
        let ctx = row_ctx(&inst, now, stalled.as_deref());
        // the last grid each station sent: reports, RR73 and 73 carry none, so the distance would go blank mid-QSO
        let mut grid_of: HashMap<String, String> = HashMap::new();
        for d in &inst.decodes {
            if let (Some(c), Some(g)) = (
                d.call.as_ref().filter(|c| !c.is_empty()),
                d.grid.as_ref().filter(|g| !g.is_empty()),
            ) {
                grid_of.insert(c.clone(), g.clone());
            }
        }
        // what a click on each row does, and what it is worth (colour and order follow it)
        let action_of = |d: &WDecode| -> Option<RowAction> {
            // WSJT-X is answering this station by itself: a click could only send the wrong message
            let running = d.to_me
                && busy.as_deref() == Some(bare(d.call()).as_str())
                && st.as_ref().is_some_and(|s| s.tx_enabled || s.transmitting);
            if running { None } else { row_action(d, &ctx) }
        };
        let adv_of = |d: &WDecode| advice.as_ref().and_then(|a| a.calls.get(d.call()));
        let tier_of = |d: &WDecode, a: Option<RowAction>| {
            row_tier(d, a, if d.call.is_some() { adv_of(d) } else { None })
        };
        let wanted = |d: &WDecode| {
            passes(
                d,
                &f,
                &PassCtx {
                    inst: &inst,
                    awards: awards.as_ref(),
                    advice: advice.as_ref(),
                    action: action_of(d),
                },
            )
        };
        let hidden = recent.iter().filter(|d| !wanted(d)).count();
        let pct = |d: &WDecode| {
            if d.call.is_some() {
                adv_of(d)
                    .and_then(|a| a.chance.as_ref())
                    .map(|c| c.pct)
                    .unwrap_or(-1.0)
            } else {
                -1.0
            }
        };
        let mut groups: HashMap<String, Group> = HashMap::new();
        let mut want: Vec<Want> = vec![];
        let mut judged: Option<bool> = None;
        let mut rows: HashMap<i64, RowInfo> = HashMap::new();
        for (p, u) in periods.iter().rev().enumerate() {
            let all: Vec<&WDecode> = recent.iter().filter(|d| &d.utc == u).collect();
            // what is for him first, then by worth and the chance of an answer, then WSJT-X's own order
            let passing: Vec<i64> = all.iter().filter(|d| wanted(d)).map(|d| d.seq).collect();
            // what the list still holds in its place, though the filters or the log would drop it by now
            let held: Vec<i64> = laid.with_untracked(|l| {
                l.iter()
                    .filter(|l| &l.u == u)
                    .flat_map(|l| l.rows.iter().map(|r| r.seq))
                    .filter(|s| !passing.contains(s))
                    .collect()
            });
            let there: Vec<&WDecode> = inst.decodes.iter().filter(|d| &d.utc == u).collect();
            let mut ds: Vec<(&WDecode, Option<RowAction>, RowTier)> = there
                .iter()
                .copied()
                .filter(|d| passing.contains(&d.seq) || held.contains(&d.seq))
                .map(|d| {
                    let a = action_of(d);
                    (d, a, tier_of(d, a))
                })
                .collect();
            ds.sort_by(|a, b| {
                tier_rank(a.2)
                    .cmp(&tier_rank(b.2))
                    .then(
                        pct(b.0)
                            .partial_cmp(&pct(a.0))
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
                    .then(
                        a.0.df
                            .partial_cmp(&b.0.df)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
            });
            let mine: Vec<WSent> = sent.iter().filter(|x| &x.utc == u).cloned().collect();
            let age = now - period_start(u, now);
            // "latest" only when it is: decodes WSJT-X sent again after a restart are old news
            let replayed = mine.is_empty() && !all.is_empty() && all.iter().all(|d| d.old());
            let live = p == 0 && !replayed && age < 3.0 * p_s * 1000.0 + 5000.0;
            let when = if live {
                "latest".to_string()
            } else if replayed {
                format!(
                    "from before{}",
                    if age > 90_000.0 {
                        format!(", {}", ago_text(age))
                    } else {
                        String::new()
                    }
                )
            } else if age > 4.0 * p_s * 1000.0 && p == 0 {
                ago_text(age)
            } else {
                String::new()
            };
            if ds.is_empty() && mine.is_empty() {
                continue;
            }
            let mut places = vec![];
            let mut all_judged = true;
            for (d, action, tier) in ds {
                let w = if d.call.is_some() {
                    inst.who.get(d.call())
                } else {
                    None
                };
                let a = if d.call.is_some() { adv_of(d) } else { None };
                // not on the page any more: the last one they ever sent us, else the square of their address
                let grid = d
                    .grid
                    .clone()
                    .or_else(|| grid_of.get(d.call()).cloned())
                    .or_else(|| a.and_then(|a| a.grid.as_ref()).map(|g| g.g.clone()))
                    .or_else(|| w.and_then(|w| w.grid.clone()))
                    .unwrap_or_default();
                let arm = armed
                    .as_ref()
                    .filter(|ar| ar.target == bare(d.call()) && action.is_some())
                    .map(|ar| ar.drop.clone());
                let (chips, chips_title) = row_chips(
                    d,
                    &ChipOpts {
                        action,
                        working: working_now(d, &ctx),
                        state: w.and_then(|w| w.state.clone()),
                        awards: awards.as_ref(),
                        advice: a,
                        grid: new_grid(a, &f),
                        newest: d.call.as_deref().is_none_or(|c| c.is_empty())
                            || ctx.latest.get(&bare(d.call())) == Some(&d.seq),
                        hamalert: d
                            .call
                            .as_deref()
                            .filter(|c| !c.is_empty())
                            .and_then(|c| {
                                crate::components::hamalert::call_keys(&bare(c))
                                    .into_iter()
                                    .find_map(|k| ham.get(&k))
                            })
                            .map(|s| {
                                format!(
                                    "{} {}",
                                    s.band.to_lowercase(),
                                    crate::components::hamalert::alert_text(s)
                                )
                            }),
                    },
                );
                rows.insert(
                    d.seq,
                    RowInfo {
                        d: d.clone(),
                        period: p,
                        action,
                        tier,
                        left: if action == Some(RowAction::Answer) {
                            (((answer_deadline(&d.utc, p_s, now) - now) / 1000.0).ceil()).max(0.0)
                                as i64
                        } else {
                            0
                        },
                        next: action == Some(RowAction::Answer) && waits_for_next(&d.utc, p_s, now),
                        queue: busy
                            .as_deref()
                            .is_some_and(|b| !b.is_empty() && b != bare(d.call())),
                        queued: inst
                            .queued
                            .as_ref()
                            .is_some_and(|q| q.call == bare(d.call())),
                        armed: arm,
                        chips,
                        chips_title,
                        name: w.map(|w| w.name.clone()).unwrap_or_default(),
                        place: w.map(|w| w.place.clone()).unwrap_or_default(),
                        dist: grid_path(
                            st.as_ref().map(|s| s.de_grid.as_str()).unwrap_or(""),
                            &grid,
                        ),
                        grid,
                        freq: st
                            .as_ref()
                            .filter(|s| s.dial_hz != 0.0)
                            .map(|s| s.dial_hz / 1e6),
                        mode: st.as_ref().map(|s| s.mode.clone()),
                    },
                );
                if passing.contains(&d.seq) {
                    let r = &rows[&d.seq];
                    all_judged &=
                        a.is_some() || !matches!(action, Some(RowAction::Answer | RowAction::Tail));
                    places.push(Place {
                        seq: d.seq,
                        tall: action.is_some()
                            || d.to_me
                            || matches!(tier, RowTier::Must | RowTier::You)
                            || !r.chips.is_empty(),
                    });
                }
            }
            if !places.is_empty() && judged.is_none() {
                judged = Some(all_judged);
            }
            groups.insert(
                u.clone(),
                Group {
                    u: u.clone(),
                    p,
                    count: places.len(),
                    live,
                    when,
                    mine: mine.clone(),
                },
            );
            want.push(Want {
                u: u.clone(),
                rows: places,
                there: there.iter().map(|d| d.seq).collect(),
                sent: mine.len(),
            });
        }
        Computed {
            groups,
            want,
            judged: judged.unwrap_or(true) || advice.is_none(),
            sent,
            rows,
            hidden,
        }
    });
    let props: Memo<HashMap<i64, RowInfo>> = Memo::new(move |_| computed.with(|c| c.rows.clone()));
    let groups: Memo<HashMap<String, Group>> =
        Memo::new(move |_| computed.with(|c| c.groups.clone()));
    let items = Memo::new(move |_| {
        let mut out = vec![];
        for g in laid.get() {
            out.push(Item::Head(g.u.clone()));
            out.extend((0..g.sent).map(|k| Item::Sent(g.u.clone(), k)));
            out.extend(g.rows.iter().map(|r| Item::Row(g.u.clone(), *r)));
        }
        out
    });
    // what we sent since the list was laid out, in the newest header: a line of its own would move every row
    let on_air = Memo::new(move |_| {
        computed.with(|c| {
            laid.with(|l| sent_since(l, &c.sent).map(|x| (x.utc.clone(), x.message.clone())))
        })
    });
    let first_u = Memo::new(move |_| laid.with(|l| l.first().map(|g| g.u.clone())));
    let wide = Memo::new(move |_| {
        width.get() - 76.0 - 122.0 - 240.0 - if advanced.get() { 162.0 } else { 0.0 }
    });
    let show_dist = Memo::new(move |_| wide.get() > 190.0 + 104.0);
    let show_place =
        Memo::new(move |_| wide.get() > 190.0 + if show_dist.get() { 104.0 } else { 0.0 } + 110.0);
    // the message keeps at least 190 px, however narrow that leaves the name and place
    // and what is then left over goes to the award tags
    let chips_w = Memo::new(move |_| {
        let used = 190.0
            + if show_dist.get() { 104.0 } else { 0.0 }
            + if show_place.get() { 110.0 } else { 0.0 };
        220.0 + (wide.get() - used).clamp(0.0, 70.0)
    });
    let place_w = Memo::new(move |_| {
        let rest = wide.get() - if show_dist.get() { 104.0 } else { 0.0 } - (chips_w.get() - 220.0);
        110.0f64.max((rest - 190.0).min(rest / 2.0))
    });
    // ── one layout a period ──
    let pointer: StoredValue<Option<(f64, f64)>> = StoredValue::new(None);
    let pointer_at = StoredValue::new(f64::NEG_INFINITY);
    // when everything moved, and when only the periods under the newest did
    let moved_all = StoredValue::new(f64::NEG_INFINITY);
    let moved_low = StoredValue::new(f64::NEG_INFINITY);
    // how far the page was scrolled to keep a row under the pointer: undone when the list is laid out again
    let scrolled = StoredValue::new(0.0f64);
    let due_since: StoredValue<Option<f64>> = StoredValue::new(None);
    let look_again = RwSignal::new(0u32);
    let press: StoredValue<Press<(Picked, bool)>, LocalStorage> =
        StoredValue::new_local(use_press(
            move |(p, moved): (Picked, bool), how| match Nothing::of(moved, how) {
                Some(why) => on_nothing.run((p, why)),
                None => on_pick.run(p),
            },
        ));
    let row_at = |x: f64, y: f64| {
        doc()
            .element_from_point(x as f32, y as f32)
            .and_then(|e| e.closest(".dg-list [data-seq]").ok().flatten())
    };
    let row_of = |seq: &str| {
        doc()
            .query_selector(&format!(".dg-list [data-seq=\"{seq}\"]"))
            .ok()
            .flatten()
    };
    let shape = Memo::new(move |_| {
        (
            filters.get(),
            inst.with(|i| i.as_ref().map(|i| (i.id.clone(), i.band.clone()))),
        )
    });
    let last_shape = StoredValue::new(shape.get_untracked());
    Effect::new(move |_| {
        look_again.track();
        let (want, judged) = computed.with(|c| (c.want.clone(), c.judged));
        let now_shape = shape.get();
        let old = laid.get_untracked();
        let anew = old.is_empty() || last_shape.with_value(|s| *s != now_shape);
        let came = arrived(&old, &want);
        let t = perf_now();
        // never between the button going down and coming up
        if press.with_value(|p| p.held()) {
            after_scoped(40, move || look_again.update(|n| *n += 1));
            return;
        }
        if came && !anew {
            let since = due_since.get_value().unwrap_or(t);
            due_since.set_value(Some(since));
            let aiming = pointer.get_value().is_some() && t - pointer_at.get_value() < AIMING_MS;
            if t - since < HOLD_MAX && (aiming || !judged) {
                after_scoped(40, move || look_again.update(|n| *n += 1));
                return;
            }
        }
        due_since.set_value(None);
        last_shape.set_value(now_shape);
        let all = anew || came;
        let next = if all {
            lay_out(&want)
        } else {
            settle(&old, &want)
        };
        if next == old {
            return;
        }
        // the row under the pointer, and where it is
        let pin = pointer
            .get_value()
            .filter(|_| !all)
            .and_then(|(x, y)| row_at(x, y))
            .and_then(|e| {
                Some((
                    e.get_attribute("data-seq")?,
                    e.get_bounding_client_rect().top(),
                ))
            });
        // the lower periods stay put only for a pointer that is on them
        let pin_low = pin.as_ref().is_some_and(|(seq, _)| {
            old.first()
                .is_some_and(|g| g.rows.iter().all(|r| r.seq.to_string() != *seq))
        });
        if all {
            moved_all.set_value(t);
        } else if !pin_low {
            moved_low.set_value(t);
        }
        laid.set(next);
        // drawn by now, not painted yet
        request_animation_frame(move || {
            let Some(mut by) = scrolled.try_get_value() else {
                return;
            };
            if all {
                if by != 0.0 {
                    win().scroll_by_with_x_and_y(0.0, -by);
                }
                scrolled.set_value(0.0);
            } else if let Some((seq, top)) = pin {
                let d = row_of(&seq).map_or(0.0, |e| e.get_bounding_client_rect().top() - top);
                if d != 0.0 {
                    let before = win().scroll_y().unwrap_or(0.0);
                    win().scroll_by_with_x_and_y(0.0, d);
                    by += win().scroll_y().unwrap_or(0.0) - before;
                    scrolled.set_value(by);
                }
            }
            // a row that had the keyboard and was pushed out of view gives it up: Enter must not call a station nobody sees
            if let Some(held) = doc()
                .active_element()
                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                .filter(|e| e.get_attribute("data-seq").is_some())
            {
                let r = held.get_bounding_client_rect();
                let h = win()
                    .inner_height()
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                if r.top() >= h - 10.0 || r.bottom() <= 10.0 {
                    let _ = held.blur();
                }
            }
        });
    });
    // the radio line at the top of the page coming or going moves everything too
    Effect::new(move |was: Option<bool>| {
        let d = radio_down.get();
        if was.is_some_and(|w| w != d) {
            moved_all.set_value(perf_now());
        }
        d
    });
    let picked = move |seq: i64| {
        props.with_untracked(|m| {
            m.get(&seq)
                .filter(|p| p.action.is_some())
                .map(|p| Picked::of(&p.d))
        })
    };
    let on_key = Callback::new(move |seq: i64| {
        if let Some(p) = picked(seq) {
            on_pick.run(p);
        }
    });
    let track = move |e: &web_sys::PointerEvent| {
        if e.pointer_type() != "touch" {
            pointer.set_value(Some((e.client_x() as f64, e.client_y() as f64)));
            pointer_at.set_value(perf_now());
        }
    };
    let row_under = |t: Option<web_sys::EventTarget>| {
        let el = t?.dyn_into::<web_sys::Element>().ok()?;
        // the lookup button and the QRZ link are their own
        if el.closest("a, button").ok().flatten().is_some() {
            return None;
        }
        let row = el.closest("[data-seq]").ok().flatten()?;
        let seq = row.get_attribute("data-seq")?.parse::<i64>().ok()?;
        Some((row, seq))
    };
    // whether the row was somewhere else a moment ago
    let just_moved = move |seq: i64| {
        let t = perf_now();
        let newest = laid.with_untracked(|l| {
            l.first()
                .is_some_and(|g| g.rows.iter().any(|r| r.seq == seq))
        });
        t - moved_all.get_value() < MOVED_MS || (!newest && t - moved_low.get_value() < MOVED_MS)
    };
    let on_down = move |e: web_sys::PointerEvent| {
        track(&e);
        if e.button() != 0 || e.ctrl_key() || e.meta_key() {
            return;
        }
        let Some((row, seq)) = row_under(e.target()) else {
            return;
        };
        let Some(p) = picked(seq) else { return };
        press.with_value(|x| x.start(&e, Some(row), (p, just_moved(seq))));
    };
    // a screen reader's click comes without a press
    let on_click = move |e: web_sys::MouseEvent| {
        if press.with_value(|p| p.seen(&e)) || e.button() != 0 {
            return;
        }
        let Some((_, seq)) = row_under(e.target()) else {
            return;
        };
        let Some(p) = picked(seq) else { return };
        // one with a pointer behind it has aimed at a place
        if e.detail() != 0 && just_moved(seq) {
            on_nothing.run((p, Nothing::Moved));
        } else {
            on_pick.run(p);
        }
    };
    let box_check = move |kind: u8, label: &'static str, title: &'static str| {
        view! {
            <label class="ss-check" title=title style="display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-2)">
                <input type="checkbox" prop:checked=move || { let f = filters.get(); match kind { 0 => f.cq_only, 1 => f.long_shots, _ => f.hide_tail } } on:change=move |e| { let v = checked_of(&e); match kind { 0 => set_cq_only(filters, v), 1 => set_long_shots(filters, v), _ => set_hide_tail(filters, v) } } />{label}
            </label>
        }
    };
    let checks = move || {
        view! {
            {box_check(0, "Callable only", "Only rows a click calls: CQs from stations not worked on this band (not CQs for others), calls to you, tail-ends and contacts to pick back up.")}
            <label title="Only stations that would be new or unconfirmed for an award, plus calls to you. Each step includes the one before. It dings when one you can call shows up, except for an unconfirmed grid alone (Sounds turns that off)." style="display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-2); white-space: nowrap">"Looking for"
                <select class="ss-input" aria-label="Looking for" on:change=move |e| { if let Some(l) = Looking::parse(&value_of(&e)) { set_looking(filters, l); } } style="font-size: 12px; min-height: 28px; padding: 0 28px 0 6px; width: auto; flex: 0 0 auto">
                    {[(Looking::Any, "Anyone"), (Looking::Award, "New or unconfirmed"), (Looking::Grid, "Plus new grids"), (Looking::GridBand, "Plus new grids on this band"), (Looking::GridConfirm, "Plus unconfirmed grids on this band")].into_iter().map(|(l, t)| view! { <option value=l.name() selected=move || filters.get().looking == l>{t}</option> }).collect_view()}
                </select></label>
            {box_check(2, "Hide tailing", "Hides the 73 and RR73 of contacts between other stations, so you are never offered a station just as it finishes with someone else. Calls to you and the station you are calling always show.")}
            {box_check(1, "Hide long shots", "Hides stations under a 25% chance of answering (with no chance yet: heard weaker than -17 dB). Under 25%, 1 call in 10 was answered. Calls to you, the station you are calling, and a new DXCC, zone or state always show.")}
        }
    };
    let active = move || {
        let f = filters.get();
        f.cq_only as u8 + seeking(&f) as u8 + f.long_shots as u8 + f.hide_tail as u8
    };
    let pers = move || inst.get().and_then(|i| i.period_s).unwrap_or(15.0);
    let empty = move || {
        let h = computed.with(|c| c.hidden);
        if h != 0 {
            format!(
                "{h} decode{} hidden by the filters above.",
                if h == 1 { "" } else { "s" }
            )
        } else if !inst.get().is_some_and(|i| i.online) {
            "WSJT-X has not been heard for a minute. Its decodes show here when it is back."
                .to_string()
        } else if radio_down.get() {
            "Nothing to show while the radio is off.".to_string()
        } else {
            format!(
                "No decodes yet. They show here at the end of each period (every {} s for {}). Clearing band activity in WSJT-X empties this list too.",
                num(pers()),
                st().map(|s| s.mode)
                    .filter(|m| !m.is_empty())
                    .unwrap_or("FT8".into())
            )
        }
    };
    let none = Memo::new(move |_| items.with(|i| i.is_empty()));
    let mine_at =
        move |u: &str, k: usize| groups.with(|m| m.get(u).and_then(|g| g.mine.get(k).cloned()));
    let head_css = move |u: &str| {
        groups
            .with(|m| {
                m.get(u).map(|g| {
                    // by its place in the list, not by the periods since: the line above it must not come and go
                    let first = first_u.with(|f| f.as_deref() == Some(u));
                    head_style(g, first)
                })
            })
            .unwrap_or_default()
    };
    let head_line = move |u: &str| {
        let text = groups.with(|m| m.get(u).map(head_text)).unwrap_or_default();
        let sent = first_u
            .with(|f| f.as_deref() == Some(u))
            .then(|| on_air.get())
            .flatten();
        view! { {text}{sent.map(|(at, m)| view! { <span style="color: var(--ink)">{format!(" · {} TX You: {m}", fmt_utc(&at))}</span> })} }
    };
    view! {
        <section class="ss-panel" aria-label="Band activity" style="min-width: 0; overflow: hidden">
            <div style="display: flex; align-items: center; gap: 6px 12px; padding: 10px 14px 8px; flex-wrap: wrap">
                <h2>"Band activity"</h2>
                {move || match inst.get().and_then(|i| i.band).filter(|b| !b.is_empty()) {
                    Some(b) => Some(view! { <span class="ss-tag">{b.to_lowercase()}</span> }.into_any()),
                    None => (st().is_some() && !radio_down.get()).then(|| view! { <span class="ss-tag ss-warn" title="WSJT-X does not know the radio's frequency, so the page cannot tell who you still need on this band">"band unknown"</span> }.into_any()),
                }}
                <div style="flex: 1"></div>
                {move || if narrow.get() {
                    view! {
                        <details style=move || if filters_on.get() { "flex: 1 1 100%" } else { "" } on:toggle=move |e| { if let Some(d) = e.current_target().and_then(|t| t.dyn_into::<web_sys::HtmlDetailsElement>().ok()) { filters_on.set(d.open()); } }>
                            <summary style="font-size: 13px; cursor: pointer; padding: 6px 0; text-align: right">{move || format!("Filters{}", if active() != 0 { format!(" ({} on)", active()) } else { String::new() })}</summary>
                            <div style="display: flex; flex-direction: column; gap: 8px">{checks()}</div>
                        </details>
                    }.into_any()
                } else { checks().into_any() }}
            </div>
            {move || (!narrow.get()).then(|| view! {
                <div style="display: flex; gap: 10px; font-size: 11px; color: var(--muted); align-items: center; padding: 0 14px 8px" aria-label="Colors">
                    {[("var(--row-you)", "To you"), ("var(--row-must)", "New: work it")].into_iter().map(|(c, t)| view! { <span style="display: flex; gap: 4px; align-items: center"><span style=format!("width: 10px; height: 10px; border-radius: 3px; background: {c}; border: 1px solid var(--line)")></span>{t}</span> }).collect_view()}
                    <span style="margin-left: 4px">"Best first in each period. Late decodes go under it."</span>
                </div> })}
            <Callers inst=inst busy=busy armed=armed now=now stalled=stalled on_pick=on_pick on_nothing=on_nothing on_unqueue=on_unqueue />
            <div node_ref=box_ref class="dg-list" on:pointermove=move |e: web_sys::PointerEvent| track(&e) on:pointerdown=on_down on:click=on_click
                on:pointerleave=move |_| pointer.set_value(None)>
                // a memo: read from `items` itself this would build the whole table again at every change
                {move || if none.get() {
                    view! { <div class="ss-empty">{empty()}</div> }.into_any()
                } else if narrow.get() {
                    view! {
                        <For each=move || items.get() key=|i| i.key() children=move |it| match it {
                            Item::Head(u) => { let (a, b) = (u.clone(), u); view! { <div class="m" style=move || head_css(&a)>{move || head_line(&b)}</div> }.into_any() }
                            Item::Sent(u, k) => view! { <div class="m dg-ell" style="background: var(--sunken); color: var(--ink); font-weight: 600; font-size: 13px; padding: 7px 10px">{move || mine_at(&u, k).map(|x| format!("TX \u{a0}You: {}", x.message))}</div> }.into_any(),
                            Item::Row(_, s) => view! { <Card seq=s.seq tall=s.tall props=props on_key=on_key /> }.into_any(),
                        } />
                    }.into_any()
                } else {
                    view! {
                        <table class="ss-table">
                            <colgroup>
                                <col style="width: 30px" />
                                {move || advanced.get().then(|| view! { <col style="width: 66px" /> })}<col style="width: 66px" />
                                {move || advanced.get().then(|| view! { <col style="width: 44px" /><col style="width: 52px" /> })}<col />
                                {move || show_place.get().then(|| view! { <col style=format!("width: {}px", place_w.get()) /> })}
                                {move || show_dist.get().then(|| view! { <col style="width: 104px" /> })}<col style=move || format!("width: {}px", chips_w.get()) /><col style="width: 122px" />
                            </colgroup>
                            <thead><tr><th></th>
                                {move || advanced.get().then(|| view! { <th>"UTC"</th> })}<th>"dB"</th>
                                {move || advanced.get().then(|| view! { <th>"DT"</th><th>"Hz"</th> })}<th>"Message"</th>
                                {move || show_place.get().then(|| view! { <th>"Name and place"</th> })}
                                {move || show_dist.get().then(|| view! { <th style="text-align: right">"Distance"</th> })}<th></th><th></th>
                            </tr></thead>
                            <tbody>
                                <For each=move || items.get() key=|i| i.key() children=move |it| match it {
                                    Item::Head(u) => { let (a, b) = (u.clone(), u); let cols = move || 5 + if advanced.get() { 3 } else { 0 } + show_place.get() as usize + show_dist.get() as usize; view! { <tr class="dg-head"><td colspan=move || cols().to_string() class="m" style=move || head_css(&a)>{move || head_line(&b)}</td></tr> }.into_any() }
                                    Item::Sent(u, k) => { let cols = move || 5 + if advanced.get() { 3 } else { 0 } + show_place.get() as usize + show_dist.get() as usize; let (u1, u2, u3, u4) = (u.clone(), u.clone(), u.clone(), u); view! {
                                        <tr style=move || format!("background: var(--sunken); opacity: {}", if groups.with(|m| m.get(&u1).is_some_and(|g| g.p == 0)) { "1" } else { "0.75" })>
                                            <td></td>
                                            {move || advanced.get().then(|| view! { <td class="m" style="color: var(--ink)">{u2.clone()}</td> })}
                                            <td class="m" style="color: var(--ink); font-weight: 600">"TX"</td>
                                            {move || advanced.get().then(|| view! { <td></td><td class="m">{mine_at(&u3, k).map(|x| num(x.df))}</td> })}
                                            <td class="m" colspan=move || (cols() - 2 - if advanced.get() { 3 } else { 0 }).to_string() style="color: var(--ink); font-weight: 600">{move || mine_at(&u4, k).map(|x| format!("You: {}", x.message))}</td>
                                        </tr> }.into_any() }
                                    Item::Row(_, s) => view! { <Row seq=s.seq props=props advanced=advanced show_place=show_place.into() show_dist=show_dist.into() on_key=on_key /> }.into_any(),
                                } />
                            </tbody>
                        </table>
                    }.into_any()
                }}
            </div>
        </section>
    }
}

/// One station in "Calling you".
#[derive(Clone, PartialEq)]
struct Calling {
    call: String,
    snr: f64,
    mins: f64,
    /// What they sent last.
    message: String,
    /// The message a click answers; none when none can be.
    pick: Option<Picked>,
    /// They never sent a grid: gray, and nothing answers them but a click.
    gridless: bool,
}

/// Stations that called you on this band in the last 10 minutes: they stay here after the list scrolls on. Always the
/// same height. The station called next is named here too, as a line of its own would move the list.
#[component]
fn Callers(
    inst: Memo<Option<WInstance>>,
    busy: Signal<Option<String>>,
    armed: Signal<Option<Armed>>,
    now: RwSignal<f64>,
    stalled: Signal<Option<String>>,
    on_pick: Callback<Picked>,
    on_nothing: Callback<(Picked, Nothing)>,
    on_unqueue: Callback<String>,
) -> impl IntoView {
    // newest first
    let all = Memo::new(move |_| {
        let Some(i) = inst.get() else { return vec![] };
        let t = now.get();
        let busy = busy.get();
        let ctx = row_ctx(&i, t, stalled.get().as_deref());
        let mins = |at: &str| ((t - ms(at)) / 60_000.0).round().max(0.0);
        let mut out: Vec<(f64, Calling)> = waiting_callers(&i, busy.as_deref(), 600_000.0, t)
            .into_iter()
            .map(|c| {
                (
                    ms(&c.at),
                    Calling {
                        pick: caller_decode(&i, &c.call, &ctx).map(|d| Picked::of(&d)),
                        snr: c.snr,
                        mins: mins(&c.at),
                        message: c.message.clone(),
                        call: c.call,
                        gridless: false,
                    },
                )
            })
            .collect();
        for d in gridless_callers(&i, 600_000.0, t) {
            let c = bare(d.call());
            if busy.as_deref() == Some(c.as_str()) || out.iter().any(|(_, x)| bare(&x.call) == c) {
                continue;
            }
            // the newest of their messages a click can answer
            let Some(a) = caller_decode(&i, d.call(), &ctx) else {
                continue;
            };
            out.push((
                ms(&d.at),
                Calling {
                    call: d.call().to_string(),
                    snr: d.snr,
                    mins: mins(&d.at),
                    message: d.message.clone(),
                    pick: Some(Picked::of(&a)),
                    gridless: true,
                },
            ));
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().map(|(_, c)| c).collect::<Vec<_>>()
    });
    let next = Memo::new(move |_| {
        inst.get().and_then(|i| i.queued).map(|q| {
            let when = match (&q.busy_with, busy.get()) {
                (Some(w), _) => format!("once they finish with {w}"),
                (None, Some(b)) => format!("after {b}"),
                _ => "in their next free slot".to_string(),
            };
            (q.call, when)
        })
    });
    // While the pointer is here nobody changes places: a new caller goes to the end, and to the front once it has left.
    let over = RwSignal::new(false);
    let order: RwSignal<Vec<String>> = RwSignal::new(vec![]);
    let moved = StoredValue::new(f64::NEG_INFINITY);
    let press: StoredValue<Press<(Picked, bool)>, LocalStorage> =
        StoredValue::new_local(use_press(
            move |(p, moved): (Picked, bool), how| match Nothing::of(moved, how) {
                Some(why) => on_nothing.run((p, why)),
                None => on_pick.run(p),
            },
        ));
    Effect::new(move |was: Option<Option<String>>| {
        let calls: Vec<String> = all.with(|a| a.iter().map(|c| c.call.clone()).collect());
        let old = order.get_untracked();
        let n = next.with(|n| n.as_ref().map(|n| n.0.clone()));
        let new = if over.get() || press.with_value(|p| p.held()) {
            let mut v: Vec<String> = old.iter().filter(|c| calls.contains(c)).cloned().collect();
            v.extend(calls.iter().filter(|c| !old.contains(c)).cloned());
            v
        } else {
            calls
        };
        // whoever only joins at the end moved nobody
        if !new.starts_with(&old) || was.is_some_and(|w| w != n) {
            moved.set_value(perf_now());
        }
        if new != old {
            order.set(new);
        }
        n
    });
    let one = move |call: &str| all.with(|a| a.iter().find(|c| c.call == call).cloned());
    view! {
        <div class=move || if order.with(|o| o.is_empty()) { "dg-callers" } else { "dg-callers some" } role="group" aria-label="Calling you"
            on:pointerenter=move |e: web_sys::PointerEvent| { if e.pointer_type() != "touch" { over.set(true); } } on:pointerleave=move |_| over.set(false)>
            {move || next.get().map(|(call, when)| { let c = call.clone(); view! {
                <span class="dg-next" role="status"><span>"Next: "<b>{call}</b>{format!(", {when}")}</span>
                    <button type="button" class="ss-btn ss-btn-xs" on:click=move |_| on_unqueue.run(c.clone())>"Cancel"</button></span> } })}
            <span class="ss-label">"Calling you"</span>
            {move || order.with(|o| o.is_empty()).then(|| view! { <span class="ss-muted" style="font-size: 12px">"Nobody in the last 10 minutes"</span> })}
            <For each=move || order.get() key=|c| c.clone() children=move |call| {
                let c = StoredValue::new(call);
                let it = Memo::new(move |_| one(&c.get_value()));
                let drop_ = move || armed.get().filter(|a| a.target == bare(&c.get_value())).map(|a| a.drop);
                let can = move || it.with(|i| i.as_ref().is_some_and(|i| i.pick.is_some()));
                view! {
                    <button type="button" class=move || if it.with(|i| i.as_ref().is_some_and(|i| i.gridless)) { "ss-tag dg-caller gray" } else { "ss-tag dg-caller" }
                        aria-disabled=move || (!can()).then_some("true")
                        title=move || it.get().map(|i| match (&i.pick, i.gridless) {
                            (Some(_), true) => format!("{}. They sent no grid, so nothing answers them by itself. Click to answer.", i.message),
                            (Some(_), false) => format!("{}. Click to answer.", i.message),
                            (None, _) => format!("{}. It cannot be answered with a click.", i.message),
                        })
                        on:pointerdown=move |e: web_sys::PointerEvent| {
                            if e.button() != 0 || e.ctrl_key() || e.meta_key() { return; }
                            if let Some(p) = it.get_untracked().and_then(|i| i.pick) {
                                let late = perf_now() - moved.get_value() < 500.0;
                                let on = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                                press.with_value(|x| x.start(&e, on, (p, late)));
                            }
                        }
                        // the keyboard and a screen reader click without a press
                        on:click=move |e: web_sys::MouseEvent| {
                            if press.with_value(|p| p.seen(&e)) { return; }
                            if let Some(p) = it.get_untracked().and_then(|i| i.pick) {
                                if e.detail() != 0 && perf_now() - moved.get_value() < 500.0 { on_nothing.run((p, Nothing::Moved)); } else { on_pick.run(p); }
                            }
                        }>
                        <span style=move || if drop_().is_some() { "visibility: hidden" } else { "" }>
                            <b>{c.get_value()}</b>" "{move || it.get().map(|i| signal_bars(i.snr))}<span class="m">{move || it.get().map(|i| format!("{} dB", signed(i.snr)))}</span>" "
                            {move || it.with(|i| i.as_ref().is_some_and(|i| i.gridless)).then_some("no grid sent ")}
                            <span class="dg-ago">{move || it.get().map(|i| if i.mins != 0.0 { format!("{} min ago", num(i.mins)) } else { "now".to_string() })}</span>
                        </span>
                        {move || drop_().map(|d| view! { <b class="dg-drop">{format!("Again to drop {d}")}</b> })}
                    </button>
                }
            } />
        </div>
    }
}
