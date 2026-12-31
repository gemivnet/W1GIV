//! QSL cards. A card goes one way through its stages, and is in one of them only: QSOs (who to send to), To write, To mail,
//! Waiting, Received. Beside them pictures, paper awards, stations to check, settings (the card manager,
//! `/api/qsl/desk`) and the LoTW confirmations. The page is in `?tab=`; the copy sheet (`sheet`) has the screen to itself.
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
            shared::{Page, stage_of, stamps_short},
            stages::{ArrivedDialog, Found, ReceivedTab, ToMail, ToWrite, WaitingTab},
            station::StationDialog,
            write::SheetTab,
        },
    },
    router::{A, go, query_state},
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
const STAGES: [(&str, &str); 5] = [
    ("send", "QSOs"),
    ("write", "To write"),
    ("mail", "To mail"),
    ("waiting", "Waiting"),
    ("received", "Received"),
];
const BESIDE: [(&str, &str); 5] = [
    ("cards", "Pictures"),
    ("awards", "Paper awards"),
    ("check", "Stations to check"),
    ("settings", "Settings"),
    ("lotw", "LoTW"),
];

fn address(tab: &str) -> String {
    if tab == "send" {
        "/qsl".into()
    } else {
        format!("/qsl?tab={tab}")
    }
}

#[component]
pub fn Qsl() -> impl IntoView {
    let (tab, _) = query_state("tab", "send");
    let (ids, _) = query_state("ids", "");
    // the address of the earlier page
    let (old, _) = query_state("view", "");
    // kept while it is the same page: the copy sheet writes its card into the address at every turn
    let tab = Memo::new(move |_| {
        let t = tab.get();
        match t.as_str() {
            _ if old.get() == "lotw" => "lotw".to_string(),
            "write" if !ids.get().is_empty() => "sheet".into(),
            "track" => "mail".into(),
            t if t == "sheet" || STAGES.iter().chain(&BESIDE).any(|x| x.0 == t) => t.into(),
            _ => "send".into(),
        }
    });
    let page = Page::new();
    provide_context(page);
    let overview = use_load(move || {
        page.tick.track();
        qsl_desk::get_::<Overview>("overview")
    });
    // a stage's number is the length of its list
    let count = move |stage: &'static str| {
        Memo::new(move |_| {
            page.cards.state.with(|s| {
                s.data
                    .as_ref()
                    .map(|d| d.iter().filter(|c| stage_of(&c.state).0 == stage).count())
            })
        })
    };
    let late = Memo::new(move |_| {
        page.cards.state.with(|s| {
            s.data
                .as_ref()
                .map_or(0, |d| d.iter().filter(|c| c.overdue).count())
        })
    });
    let beside = move |id: &'static str| {
        overview.state.with(|s| {
            let o = s.data.as_ref()?;
            match id {
                "awards" => Some(format!(
                    "{} of 50 states, {} {}",
                    o.states,
                    o.countries,
                    plural(o.countries, "country", "countries")
                )),
                "check" if o.check > 0 => Some(o.check.to_string()),
                _ => None,
            }
        })
    };
    let short = Memo::new(move |_| {
        overview
            .state
            .with(|s| s.data.as_ref().and_then(stamps_short))
    });
    let find = RwSignal::new(String::new());
    Effect::new(move |_| {
        tab.with(|_| ());
        find.set(String::new());
    });
    let finding = Memo::new(move |_| !find.get().trim().is_empty());
    let sheet = Memo::new(move |_| tab.get() == "sheet");
    view! {
        {move || (!sheet.get()).then(|| view! {
            <header class="qsl-head">
                <h1>"QSL Cards"</h1>
                <input class="ss-input qsl-find" type="search" aria-label="Find a card" placeholder="Find a card: call or name" prop:value=move || find.get() on:input=move |e| { find.try_set(value_of(&e)); } />
                <button type="button" class="ss-btn" on:click=move |_| page.arrived.set(Some(String::new()))>"A card arrived"</button>
            </header>
            <nav class="ss-tabs qsl-tabs qsl-stages" aria-label="Stages of a card">
                {STAGES.into_iter().map(|(id, label)| { let n = count(id); view! { <A to=address(id) current=Signal::derive(move || tab.get() == id) on_click=Callback::new(move |()| find.set(String::new()))>{label}{(id != "send").then(|| move || n.get().map(|n| view! { " "<span class="m qsl-n">{n}</span> }))}{(id == "waiting").then(|| move || (late.get() > 0).then(|| view! { " "<span class="ss-tag ss-warn">{late.get()}" late"</span> }))}</A> } }).collect_view()}
            </nav>
            <nav class="qsl-beside" aria-label="More about cards">
                {BESIDE.into_iter().map(|(id, label)| view! { <A to=address(id) current=Signal::derive(move || tab.get() == id) on_click=Callback::new(move |()| find.set(String::new()))>{label}{move || beside(id).map(|b| view! { " "<span class="m">{b}</span> })}</A> }).collect_view()}
            </nav>
            {move || short.get().filter(|_| ["send", "write", "mail"].contains(&tab.get().as_str())).map(|w| view! { <div class="ss-banner ss-warn" role="status"><p>{w}</p></div> })}
        })}
        {move || if finding.get() { view! { <Found text=find /> }.into_any() } else { match tab.get().as_str() {
            "sheet" => view! { <SheetTab /> }.into_any(),
            "write" => view! { <ToWrite /> }.into_any(),
            "mail" => view! { <ToMail /> }.into_any(),
            "waiting" => view! { <WaitingTab /> }.into_any(),
            "received" => view! { <ReceivedTab /> }.into_any(),
            "check" => view! { <CheckTab /> }.into_any(),
            "cards" => view! { <CardsTab /> }.into_any(),
            "awards" => view! { <AwardsTab /> }.into_any(),
            "settings" => view! { <SettingsTab /> }.into_any(),
            "lotw" => view! { <Lotw /> }.into_any(),
            _ => view! { <SendTab /> }.into_any(),
        } }}
        {move || page.station.get().map(|call| view! { <StationDialog call=call /> })}
        {move || page.arrived.get().map(|call| view! { <ArrivedDialog call=call /> })}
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
                        <button class="ss-btn ss-btn-sm" disabled={pg == 0} on:click=move |_| page.set(pg - 1)>"Previous"</button>
                        <button class="ss-btn ss-btn-sm" disabled={(pg + 1) * PAGE >= total} on:click=move |_| page.set(pg + 1)>"Next"</button></div> })} }.into_any() }}
        </section>
    }
}
