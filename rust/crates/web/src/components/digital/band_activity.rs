//! Band activity: what WSJT-X decoded in the last four periods, newest first, with our own transmissions in their
//! place. A click on a CQ or a call to you answers it, as a double-click in WSJT-X would
//! (web/src/components/digital/BandActivity.tsx). This file never sends a request: a click calls `on_pick`, and the
//! screen (screens/digital.rs `answer`) holds every guard. A click that lands within 300 ms of the rows moving is
//! dropped and says so (`on_moved`), so a new period sliding in never answers the wrong station.
use super::{
    hooks::{use_now, use_width},
    logic::*,
    strip::Armed,
};
use crate::{
    api::{digital::DigitalAdvice, wsjtx::*},
    components::calllink::{call_link, qrz_url},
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
fn perf_now() -> f64 {
    win().performance().map(|p| p.now()).unwrap_or(0.0)
}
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

/// A decode's text with the sending call as a link (its history and lookup) (also inside <> for a hashed call); the rest stays text.
fn message_view(
    d: &WDecode,
    muted: bool,
    freq: Option<f64>,
    mode: Option<String>,
    grid: &str,
) -> AnyView {
    let Some(call) = d.call.clone().filter(|c| !c.is_empty()) else {
        return d.message.clone().into_any();
    };
    let mut out: Vec<AnyView> = vec![];
    let mut cur = String::new();
    let mut ws = false;
    let mut toks: Vec<String> = vec![];
    for c in d.message.chars() {
        if !cur.is_empty() && c.is_whitespace() != ws {
            toks.push(std::mem::take(&mut cur));
        }
        ws = c.is_whitespace();
        cur.push(c);
    }
    if !cur.is_empty() {
        toks.push(cur);
    }
    for t in toks {
        if t.replace(['<', '>'], "") == call {
            let style = format!(
                "font-weight: inherit;{}",
                if muted { " color: inherit" } else { "" }
            );
            out.push(call_link(
                call.clone(),
                freq,
                mode.clone(),
                grid.to_string(),
                style,
            ));
        } else {
            out.push(t.into_any());
        }
    }
    out.into_any()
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

type OnRow = Callback<(i64, bool)>;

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
    on_pick: OnRow,
) -> impl IntoView {
    let p = move || props.with(|m| m.get(&seq).cloned());
    let action = Memo::new(move |_| p().and_then(|p| p.action));
    let chips = Memo::new(move |_| p().map(|p| p.chips).unwrap_or_default());
    let chips_title = Memo::new(move |_| p().map(|p| p.chips_title).unwrap_or_default());
    let msg = Memo::new(move |_| {
        p().map(|p| {
            (
                p.d.clone(),
                p.tier == RowTier::Skip,
                p.freq,
                p.mode.clone(),
                p.grid.clone(),
            )
        })
    });
    let tier = move || p().map(|p| p.tier).unwrap_or(RowTier::Plain);
    view! {
        <tr data-seq=seq.to_string() data-ans={move || action.get().map(|a| a.name())} class=move || if action.get().is_some() { "click" } else { "" }
            title=move || p().and_then(|p| match p.action { Some(RowAction::Answer) => Some(format!("Answer {}", p.d.call())), Some(_) => Some(answer_text(&p).2), None => None })
            on:click=move |_| { if action.get_untracked().is_some() { on_pick.run((seq, false)); } }
            tabindex={move || action.get().map(|_| "0")}
            on:keydown=move |e: web_sys::KeyboardEvent| { if action.get_untracked().is_some() && e.key() == "Enter" && !e.repeat() { e.prevent_default(); on_pick.run((seq, true)); } }
            style=move || p().map(|p| row_style(&p)).unwrap_or_default()>
            {move || advanced.get().then(|| view! { <td class="m" style="color: var(--muted)">{p().map(|p| p.d.utc.clone())}</td> })}
            <td class="m" style="white-space: nowrap">{move || p().map(|p| signal_bars(p.d.snr))}<span class="dg-db">{move || p().map(|p| signed(p.d.snr))}</span></td>
            {move || advanced.get().then(|| view! { <td class="m" style="color: var(--muted)">{p().map(|p| format!("{:.1}", p.d.dt))}</td><td class="m">{p().map(|p| num(p.d.df))}</td> })}
            <td class="m" title=move || p().map(|p| p.d.message.clone()) style=move || p().map(|p| format!("font-weight: {};{}", if matches!(p.tier, RowTier::Must | RowTier::You) { 600 } else { 400 }, if p.d.low_confidence { " color: var(--muted)" } else { "" })).unwrap_or_default()>
                {move || msg.get().map(|(d, muted, f, m, g)| message_view(&d, muted, f, m, &g))}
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
fn Card(seq: i64, props: Memo<HashMap<i64, RowInfo>>, on_pick: OnRow) -> impl IntoView {
    let p = move || props.with(|m| m.get(&seq).cloned());
    let action = Memo::new(move |_| p().and_then(|p| p.action));
    let chips = Memo::new(move |_| p().map(|p| p.chips).unwrap_or_default());
    let chips_title = Memo::new(move |_| p().map(|p| p.chips_title).unwrap_or_default());
    let quiet = move || {
        p().is_some_and(|p| {
            p.action.is_none()
                && !p.d.to_me
                && !matches!(p.tier, RowTier::Must | RowTier::You)
                && p.chips.is_empty()
        })
    };
    view! {
        <div class="dg-card" data-seq=seq.to_string() data-ans={move || action.get().map(|a| a.name())} role={move || action.get().map(|_| "button")} tabindex={move || action.get().map(|_| "0")}
            aria-label=move || p().filter(|p| p.action.is_some()).map(|p| format!("{}: {}", answer_text(&p).0, p.d.message))
            title=move || p().filter(|p| p.action.is_some()).map(|p| answer_text(&p).2)
            on:click=move |_| { if action.get_untracked().is_some() { on_pick.run((seq, false)); } }
            on:keydown=move |e: web_sys::KeyboardEvent| { if action.get_untracked().is_some() && e.key() == "Enter" && !e.repeat() && e.target() == e.current_target() { e.prevent_default(); on_pick.run((seq, true)); } }
            style=move || p().map(|p| format!("{}{}{}{}", row_style(&p), if p.action.is_some() { "; cursor: pointer" } else { "" }, if quiet() { "; padding-block: 4px" } else { "; min-height: 58px" }, "")).unwrap_or_default()>
            <div style="min-width: 0">
                <div class="dg-ell m" style="font-size: 13.5px">
                    {move || p().map(|p| signal_bars(p.d.snr))}
                    <span style=move || format!("display: inline-block; width: 34px;{}", if p().is_some_and(|p| p.tier == RowTier::Skip) { "" } else { " color: var(--muted)" })>{move || p().map(|p| signed(p.d.snr))}</span>
                    <span style=move || format!("font-weight: {}", if p().is_some_and(|p| matches!(p.tier, RowTier::Must | RowTier::You) || p.action.is_some()) { 600 } else { 400 })>{move || p().map(|p| p.d.message.clone())}</span>
                </div>
                {move || (!quiet()).then(|| view! {
                    <div style="display: flex; gap: 6px; align-items: center; min-width: 0; margin-top: 3px">
                        <Chips chips=chips title=chips_title />
                        {move || (chips.get().len() < 2).then(|| view! { <span class="dg-ell" style=format!("font-size: 12px; color: {}; flex: 1 1 40px", if p().is_some_and(|p| p.tier == RowTier::Skip) { GRAY } else { "var(--ink-2)" })>{p().map(|p| [if p.place.is_empty() { p.name.clone() } else { p.place.clone() }, p.dist.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))}</span> })}
                    </div> })}
            </div>
            {move || p().map(|p| {
                    let label = p.action.map(|_| answer_text(&p));
                    let hide = under(&p);
                    let qrz = (p.d.call.is_some() && !quiet() && p.action.is_none()).then(|| { let c = p.d.call().to_string(); view! { <a class="ss-btn" href=qrz_url(&c) target="_blank" rel="noreferrer" aria-label=format!("Open {c} on QRZ.com") on:click=|e| e.stop_propagation() style="min-height: 40px; padding: 0 8px; font-size: 11px; color: var(--muted)">"QRZ"</a> } });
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
    ds: Vec<i64>,
    mine: Vec<WSent>,
    live: bool,
    when: String,
}
#[derive(Clone, PartialEq, Default)]
struct Computed {
    groups: Vec<Group>,
    rows: HashMap<i64, RowInfo>,
    hidden: usize,
}
#[derive(Clone, PartialEq)]
enum Item {
    Head(Group, String),
    Sent(Group, usize),
    Row(i64),
}
impl Item {
    fn key(&self) -> String {
        match self {
            Item::Head(g, t) => format!("h|{}|{t}|{}|{}", g.u, g.live, g.p),
            Item::Sent(g, k) => format!("s|{}|{k}|{}|{}", g.u, g.mine[*k].message, g.p),
            Item::Row(s) => format!("r|{s}"),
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
            format!(
                "{} decode{}",
                g.ds.len(),
                if g.ds.len() == 1 { "" } else { "s" }
            )
        }
    )
}
fn head_style(g: &Group) -> String {
    format!(
        "background: {}; color: {}; font-size: 11px; font-weight: 600; padding: 3px 10px;{}",
        "var(--sunken)",
        if g.live { "var(--ink)" } else { "var(--muted)" },
        if g.p != 0 {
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
    on_pick: Callback<i64>,
    on_moved: Callback<()>,
) -> impl IntoView {
    let now = use_now(500);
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
        let mut groups: Vec<Group> = vec![];
        let mut rows: HashMap<i64, RowInfo> = HashMap::new();
        for (p, u) in periods.iter().rev().enumerate() {
            let all: Vec<&WDecode> = recent.iter().filter(|d| &d.utc == u).collect();
            // what is for him first, then by worth and the chance of an answer, then WSJT-X's own order
            let mut ds: Vec<(&WDecode, Option<RowAction>, RowTier)> = all
                .iter()
                .copied()
                .filter(|d| wanted(d))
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
            let mut seqs = vec![];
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
                seqs.push(d.seq);
            }
            groups.push(Group {
                u: u.clone(),
                p,
                ds: seqs,
                mine,
                live,
                when,
            });
        }
        Computed {
            groups,
            rows,
            hidden,
        }
    });
    let props: Memo<HashMap<i64, RowInfo>> = Memo::new(move |_| computed.with(|c| c.rows.clone()));
    let items = Memo::new(move |_| {
        let mut out = vec![];
        for g in computed.with(|c| c.groups.clone()) {
            out.push(Item::Head(g.clone(), head_text(&g)));
            for k in 0..g.mine.len() {
                out.push(Item::Sent(g.clone(), k));
            }
            for s in &g.ds {
                out.push(Item::Row(*s));
            }
        }
        out
    });
    let wide = Memo::new(move |_| {
        width.get() - 46.0 - 122.0 - 240.0 - if advanced.get() { 162.0 } else { 0.0 }
    });
    let show_dist = Memo::new(move |_| wide.get() > 190.0 + 104.0);
    let show_place =
        Memo::new(move |_| wide.get() > 190.0 + if show_dist.get() { 104.0 } else { 0.0 } + 110.0);
    // the message keeps at least 190 px, however narrow that leaves the name and place
    let place_w = Memo::new(move |_| {
        let rest = wide.get() - if show_dist.get() { 104.0 } else { 0.0 };
        110.0f64.max((rest - 190.0).min(rest / 2.0))
    });
    // A period arriving moves every row: a click already on its way must not land on whoever slid under the pointer
    let pointer: StoredValue<Option<(f64, f64, Option<String>)>> = StoredValue::new(None);
    let moved_at = StoredValue::new(0.0f64);
    let shifted_at = StoredValue::new(0.0f64);
    let touch = StoredValue::new(false);
    let seq_at = |x: f64, y: f64| {
        doc()
            .element_from_point(x as f32, y as f32)
            .and_then(|e| e.closest("[data-seq]").ok().flatten())
            .and_then(|e| e.get_attribute("data-seq"))
    };
    // (the radio line at the top of the page coming or going moves them too)
    let sig = Memo::new(move |_| {
        format!(
            "{}|{}",
            radio_down.get(),
            computed.with(|c| c
                .groups
                .iter()
                .map(|g| format!(
                    "{}:{}:{}",
                    g.u,
                    g.mine.len(),
                    g.ds.iter()
                        .map(|s| s.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                ))
                .collect::<Vec<_>>()
                .join("|"))
        )
    });
    let last_sig = StoredValue::new(sig.get_untracked());
    Effect::new(move |_| {
        let s = sig.get();
        if last_sig.get_value() == s {
            return;
        }
        last_sig.set_value(s);
        shifted_at.set_value(perf_now());
        // a row that had the keyboard and was pushed out of view gives it up: Enter must not call a station nobody sees
        if let Some(held) = doc()
            .active_element()
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        {
            if held.get_attribute("data-seq").is_some() {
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
        }
        if let Some((x, y, was)) = pointer.get_value() {
            let seq = seq_at(x, y);
            if seq != was {
                moved_at.set_value(perf_now());
            }
            pointer.set_value(Some((x, y, seq)));
        }
    });
    let on_row: OnRow = Callback::new(move |(seq, key): (i64, bool)| {
        let at = if touch.get_value() {
            shifted_at.get_value()
        } else {
            moved_at.get_value()
        };
        if !key && perf_now() - at < 300.0 {
            on_moved.run(());
            return;
        }
        on_pick.run(seq);
    });
    let track = move |e: web_sys::PointerEvent| {
        let seq = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("[data-seq]").ok().flatten())
            .and_then(|t| t.get_attribute("data-seq"));
        pointer.set_value(Some((e.client_x() as f64, e.client_y() as f64, seq)));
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
                    <span style="margin-left: 4px">"Best first in each period."</span>
                </div> })}
            <Callers inst=inst busy=busy armed=armed now=now stalled=stalled on_pick=on_row on_moved=on_moved />
            <div node_ref=box_ref class="dg-list" on:pointermove=track
                on:pointerdown=move |e: web_sys::PointerEvent| { touch.set_value(e.pointer_type() == "touch"); if !touch.get_value() { track(e); } }
                on:pointerleave=move |_| pointer.set_value(None)>
                {move || if items.with(|i| i.is_empty()) {
                    view! { <div class="ss-empty">{empty()}</div> }.into_any()
                } else if narrow.get() {
                    view! {
                        <For each=move || items.get() key=|i| i.key() children=move |it| match it {
                            Item::Head(g, t) => view! { <div class="m" style=head_style(&g)>{t}</div> }.into_any(),
                            Item::Sent(g, k) => view! { <div class="m dg-ell" style="background: var(--sunken); color: var(--ink); font-weight: 600; font-size: 13px; padding: 7px 10px">{format!("TX \u{a0}You: {}", g.mine[k].message)}</div> }.into_any(),
                            Item::Row(s) => view! { <Card seq=s props=props on_pick=on_row /> }.into_any(),
                        } />
                    }.into_any()
                } else {
                    view! {
                        <table class="ss-table">
                            <colgroup>
                                {move || advanced.get().then(|| view! { <col style="width: 66px" /> })}<col style="width: 66px" />
                                {move || advanced.get().then(|| view! { <col style="width: 44px" /><col style="width: 52px" /> })}<col />
                                {move || show_place.get().then(|| view! { <col style=format!("width: {}px", place_w.get()) /> })}
                                {move || show_dist.get().then(|| view! { <col style="width: 104px" /> })}<col style="width: 220px" /><col style="width: 122px" />
                            </colgroup>
                            <thead><tr>
                                {move || advanced.get().then(|| view! { <th>"UTC"</th> })}<th>"dB"</th>
                                {move || advanced.get().then(|| view! { <th>"DT"</th><th>"Hz"</th> })}<th>"Message"</th>
                                {move || show_place.get().then(|| view! { <th>"Name and place"</th> })}
                                {move || show_dist.get().then(|| view! { <th style="text-align: right">"Distance"</th> })}<th></th><th></th>
                            </tr></thead>
                            <tbody>
                                <For each=move || items.get() key=|i| i.key() children=move |it| match it {
                                    Item::Head(g, t) => { let cols = move || 4 + if advanced.get() { 3 } else { 0 } + show_place.get() as usize + show_dist.get() as usize; view! { <tr><td colspan=move || cols().to_string() class="m" style=head_style(&g)>{t}</td></tr> }.into_any() }
                                    Item::Sent(g, k) => { let adv = advanced.get_untracked(); let cols = move || 4 + if advanced.get() { 3 } else { 0 } + show_place.get() as usize + show_dist.get() as usize; let x = g.mine[k].clone(); view! {
                                        <tr style=format!("background: var(--sunken); opacity: {}", if g.p == 0 { "1" } else { "0.75" })>
                                            {adv.then(|| view! { <td class="m" style="color: var(--ink)">{g.u.clone()}</td> })}
                                            <td class="m" style="color: var(--ink); font-weight: 600">"TX"</td>
                                            {adv.then(|| view! { <td></td><td class="m">{num(x.df)}</td> })}
                                            <td class="m" colspan=move || (cols() - 1 - if adv { 3 } else { 0 }).to_string() style="color: var(--ink); font-weight: 600">{format!("You: {}", x.message)}</td>
                                        </tr> }.into_any() }
                                    Item::Row(s) => view! { <Row seq=s props=props advanced=advanced show_place=show_place.into() show_dist=show_dist.into() on_pick=on_row /> }.into_any(),
                                } />
                            </tbody>
                        </table>
                    }.into_any()
                }}
            </div>
        </section>
    }
}

/// Stations that called you on this band in the last 10 minutes: they stay here after the list scrolls on. Always the same height.
#[component]
fn Callers(
    inst: Memo<Option<WInstance>>,
    busy: Signal<Option<String>>,
    armed: Signal<Option<Armed>>,
    now: RwSignal<f64>,
    stalled: Signal<Option<String>>,
    on_pick: OnRow,
    on_moved: Callback<()>,
) -> impl IntoView {
    let list = Memo::new(move |_| {
        inst.get()
            .map(|i| waiting_callers(&i, busy.get().as_deref(), 600_000.0, now.get()))
            .unwrap_or_default()
    });
    // a new caller moves the others along: a click already on its way must not answer whoever slid under it
    let sig = Memo::new(move |_| {
        list.get()
            .iter()
            .map(|c| c.call.clone())
            .collect::<Vec<_>>()
            .join(",")
    });
    let moved: StoredValue<(String, f64)> =
        StoredValue::new((sig.get_untracked(), f64::NEG_INFINITY));
    Effect::new(move |_| {
        let s = sig.get();
        if moved.with_value(|m| m.0 != s) {
            moved.set_value((s, perf_now()));
        }
    });
    view! {
        <div class=move || if list.get().is_empty() { "dg-callers" } else { "dg-callers some" } role="group" aria-label="Calling you">
            <span class="ss-label">"Calling you"</span>
            {move || list.get().is_empty().then(|| view! { <span class="ss-muted" style="font-size: 12px">"Nobody in the last 10 minutes"</span> })}
            {move || list.get().into_iter().map(|c| {
                let d = inst.get().and_then(|i| { let ctx = row_ctx(&i, now.get(), stalled.get().as_deref()); caller_decode(&i, &c.call, &ctx) });
                let mins = ((now.get() - ms(&c.at)) / 60_000.0).round().max(0.0);
                let label: AnyView = match armed.get() {
                    Some(a) if a.target == bare(&c.call) => view! { <b>{format!("Click again to drop {}", a.drop)}</b> }.into_any(),
                    _ => view! { <b>{c.call.clone()}</b>" "{signal_bars(c.snr)}<span class="m">{format!("{} dB", signed(c.snr))}</span>" "<span style="color: var(--muted)">{if mins != 0.0 { format!("{} min ago", num(mins)) } else { "now".to_string() }}</span> }.into_any(),
                };
                match d {
                    Some(d) => { let seq = d.seq; view! { <button type="button" class="ss-tag dg-caller" title=format!("{}. Click to answer.", c.message) on:click=move |_| { if perf_now() - moved.with_value(|m| m.1) < 500.0 { on_moved.run(()); } else { on_pick.run((seq, false)); } }>{label}</button> }.into_any() }
                    None => view! { <span class="ss-tag dg-caller" title=format!("{}. It cannot be answered with a click.", c.message)>{label}</span> }.into_any(),
                }
            }).collect_view()}
        </div>
    }
}
