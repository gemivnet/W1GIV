//! QSL cards: who to send to, the copy sheet, tracking, what to check, pictures of cards, paper awards and settings (the
//! card manager, `/api/qsl/desk`), and the LoTW confirmations (web/src/screens/Qsl.tsx). Tab in `?tab=`.
use crate::{
    api::{
        self,
        qsl_desk::{self, Overview},
    },
    app::app,
    components::{
        calllink::CallLink,
        qsl::{
            awards::AwardsTab,
            cards::CardsTab,
            check::CheckTab,
            send::SendTab,
            settings::SettingsTab,
            shared::{Page, dollars},
            station::StationDialog,
            track::TrackTab,
            write::WriteTab,
        },
    },
    router::{go, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;

const PAGE: i64 = 20;
fn adif_date(d: &str) -> String {
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8])
    } else {
        d.to_string()
    }
}
fn title(s: &str) -> String {
    if s.is_empty() || s != s.to_uppercase() {
        return s.to_string();
    }
    s.to_lowercase()
        .split(' ')
        .map(|w| {
            if ["of", "and", "the"].contains(&w) {
                w.to_string()
            } else {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn band(b: &str) -> String {
    b.to_lowercase()
}
const TABS: [(&str, &str); 8] = [
    ("send", "To send"),
    ("write", "Write"),
    ("track", "Tracking"),
    ("check", "Check these"),
    ("cards", "Cards"),
    ("awards", "Paper awards"),
    ("settings", "Settings"),
    ("lotw", "LoTW"),
];

/// The counts at the top, and a warning when the queue needs more stamps than are left.
#[component]
fn Counts(page: Page) -> impl IntoView {
    let load = use_load(move || {
        page.tick.track();
        qsl_desk::get_::<Overview>("overview")
    });
    move || {
        let s = load.state.get();
        if let Some(e) = s.error {
            return view! { <Failed error=e retry=load.reloader() /> }.into_any();
        }
        let Some(o) = s.data else {
            return view! { <Loading /> }.into_any();
        };
        let short = |have: Option<i64>, need: i64, what: &str, price: i64| {
            have.filter(|h| *h < need).map(|h| {
                format!(
                    "{} more {what} {} needed ({h} left, {need} to mail, {}).",
                    need - h,
                    if need - h == 1 { "stamp" } else { "stamps" },
                    dollars((need - h) * price)
                )
            })
        };
        let warn: Vec<String> = [
            short(o.stock_us, o.need_us, "US postcard", o.postage_us),
            short(o.stock_intl, o.need_intl, "international", o.postage_intl),
        ]
        .into_iter()
        .flatten()
        .collect();
        let stat = |label: &'static str, v: String, to: &'static str| view! { <button type="button" class="qsl-stat" on:click=move |_| go(to)><b class="m">{v}</b><span>{label}</span></button> };
        view! {
            <div class="qsl-stats">
                {stat("states on paper", format!("{}/50", o.states), "/qsl?tab=awards")}
                {stat("countries on paper", o.countries.to_string(), "/qsl?tab=awards")}
                {stat("to write", (o.to_write + o.owed).to_string(), "/qsl?tab=write")}
                {stat("to mail", o.written.to_string(), "/qsl?tab=track")}
                {stat("waiting", o.mailed.to_string(), "/qsl?tab=track")}
                {stat("answered", o.answered.to_string(), "/qsl?tab=track")}
                {stat("to check", o.check.to_string(), "/qsl?tab=check")}
            </div>
            {(!warn.is_empty()).then(|| view! { <div class="ss-banner ss-warn" role="status"><p>{warn.join(" ")}</p></div> })}
        }
        .into_any()
    }
}

#[component]
pub fn Qsl() -> impl IntoView {
    let (tab, set_tab) = query_state("tab", "send");
    // the address of the earlier page
    let (old, _) = query_state("view", "");
    let tab = Signal::derive(move || {
        if old.get() == "lotw" {
            "lotw".to_string()
        } else {
            tab.get()
        }
    });
    let page = Page {
        tick: RwSignal::new(0),
        station: RwSignal::new(None),
    };
    provide_context(page);
    view! {
        <header class="qsl-head">
            <h1>"QSL Cards"</h1>
        </header>
        <nav class="qsl-tabs" aria-label="QSL sections">
            {TABS.into_iter().map(|(id, label)| view! { <button type="button" class="ss-btn" aria-current=move || (tab.get() == id).then_some("page")
                on:click=move |_| go(&if id == "send" { "/qsl".to_string() } else { format!("/qsl?tab={id}") })>{label}</button> }).collect_view()}
        </nav>
        {move || (!["write", "lotw"].contains(&tab.get().as_str())).then(|| view! { <Counts page=page /> })}
        {move || match tab.get().as_str() {
            "write" => view! { <WriteTab /> }.into_any(),
            "track" => view! { <TrackTab /> }.into_any(),
            "check" => view! { <CheckTab /> }.into_any(),
            "cards" => view! { <CardsTab /> }.into_any(),
            "awards" => view! { <AwardsTab /> }.into_any(),
            "settings" => view! { <SettingsTab /> }.into_any(),
            "lotw" => view! { <Lotw /> }.into_any(),
            _ => view! { <SendTab /> }.into_any(),
        }}
        {move || page.station.get().map(|call| view! { <StationDialog call=call /> })}
    }
}

#[component]
fn Lotw() -> impl IntoView {
    let a = app();
    let (old, set_old) = query_state("archive", "");
    let page = RwSignal::new(0i64);
    Effect::new(move |_| {
        old.track();
        page.set(0);
    });
    let list = use_load(move || {
        let pg = page.get();
        let o = old.get();
        let mut p: Vec<(&str, String)> = vec![
            ("confirmed", "true".into()),
            ("sort", "qsl".into()),
            ("limit", PAGE.to_string()),
            ("offset", (pg * PAGE).to_string()),
        ];
        if o.is_empty() {
            p.push(("archive", "false".into()));
        }
        async move { api::qsos(&p).await }
    });
    let narrow = use_narrow();
    let wide = move || !narrow.get();
    view! {
        {move || { let sts = a.stations.get(); let st_of = |id: &str| sts.iter().find(|s| s.id == id).cloned();
            a.status.get().map(|status| { let per = status.stations.clone();
                let live: Vec<_> = per.iter().filter(|s| !st_of(&s.station).map_or(false, |x| x.archive)).collect(); let gone: Vec<_> = per.iter().filter(|s| st_of(&s.station).map_or(false, |x| x.archive)).collect();
                let confirmed: i64 = live.iter().map(|s| s.confirmed).sum(); let awaiting: i64 = live.iter().map(|s| (s.in_lotw + s.uploaded - s.confirmed).max(0)).sum();
                let gl = gone.iter().map(|s| format!("{} {}", st_of(&s.station).map(|x| x.grid).unwrap_or(s.name.clone()), n(s.confirmed))).collect::<Vec<_>>().join(", ");
                view! { <div style="display: flex; gap: 4px 14px; flex-wrap: wrap; align-items: center; font-size: 14px">
                    <span><span class="m" style="font-weight: 600">{n(confirmed)}</span>" confirmed, "<span class="m" style="font-weight: 600">{n(awaiting)}</span>" waiting for the other station to upload."</span>
                    {(!gone.is_empty()).then(|| view! { <label class="ss-check" style="display: flex; align-items: center; gap: 6px; font-size: 13px; color: var(--muted)"><input type="checkbox" prop:checked=move || !old.get().is_empty() on:change=move |e| set_old.run(if checked_of(&e) { "1".into() } else { String::new() }) />"List archived stations too ("{gl}")"</label> })}
                </div> } }) }}
        <section class="ss-panel" aria-label="LoTW confirmations" style="overflow: hidden">
            <div style="display: flex; align-items: center; gap: 8px; padding: 14px 16px 6px; flex-wrap: wrap"><h2>"LoTW confirmations"</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Newest confirmation first"</span></div>
            {move || { let st = list.state.get();
                if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=list.reloader() /> }.into_any(); }
                let Some((rows, total)) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                let w = wide(); let sts = a.stations.get();
                let body = if rows.is_empty() { view! { <div class="ss-empty">"No LoTW confirmations yet."</div> }.into_any() } else { view! { <div style="overflow-x: auto"><table class="ss-table">
                    <thead><tr><th>"Confirmed"</th><th>"Call"</th>{if !w { view! { <th>"Band"</th> }.into_any() } else { view! { <th>"QSO date"</th><th>"Band"</th><th>"Mode"</th><th>"Entity"</th><th>"Station"</th> }.into_any() }}</tr></thead>
                    <tbody>{rows.into_iter().map(|r| { let id = r.id; let st = sts.iter().find(|s| s.id == r.station).cloned();
                        view! { <tr class="click" on:click=move |_| go(&format!("/qso/{id}"))>
                            <td class="m">{adif_date(r.lotw.confirmed_on.as_deref().unwrap_or(""))}</td>
                            <td><CallLink call=r.call.clone() style="color: var(--ink)" /></td>
                            {if !w { view! { <td style="white-space: nowrap">{band(&r.band)}" "{r.mode_name()}</td> }.into_any() } else { view! {
                                <td class="m" style="color: var(--ink-2)">{date(&r.time)}</td><td>{band(&r.band)}</td><td>{r.mode_name()}</td>
                                <td style="color: var(--ink-2)">{title(r.field("COUNTRY"))}{if r.field("STATE").is_empty() { String::new() } else { format!(" · {}", r.field("STATE")) }}</td>
                                <td><span class={if st.as_ref().map_or(false, |s| s.archive) { "ss-tag" } else { "ss-tag ss-info" }}>{match &st { Some(s) => format!("{}{}", s.grid, if s.archive { " · archive" } else { "" }), None => r.station.clone() }}</span></td> }.into_any() }}
                        </tr> } }).collect_view()}</tbody></table></div> }.into_any() };
                let pg = page.get();
                view! { {body}
                    {(total > 0).then(|| view! { <div style="display: flex; align-items: center; padding: 10px 14px; font-size: 12px; color: var(--muted); gap: 10px; flex-wrap: wrap">
                        <span>"Showing "{n(pg * PAGE + 1)}"–"{n(((pg + 1) * PAGE).min(total))}" of "{n(total)}</span><div style="flex: 1"></div>
                        <button class="ss-btn" style="height: 28px" disabled={pg == 0} on:click=move |_| page.set(pg - 1)>"Previous"</button>
                        <button class="ss-btn" style="height: 28px" disabled={(pg + 1) * PAGE >= total} on:click=move |_| page.set(pg + 1)>"Next"</button></div> })} }.into_any() }}
        </section>
    }
}
