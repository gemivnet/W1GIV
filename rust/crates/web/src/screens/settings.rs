//! Settings: what the setup wizard set, to change later (/api/settings), the QRZ Logbook key of each profile, this
//! server's version with its release notes and source, and a restart when a setting needs one (web/src/screens/Settings.tsx).
use crate::{
    api::setup::{self, Setting},
    app::app,
    components::settingsform::{SettingsForm, save_asking},
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::{BTreeMap, BTreeSet};

const GROUPS: [(&str, &str, &[&str]); 9] = [
    (
        "Control operator",
        "You are responsible for every transmission. The class lets the site keep WSJT-X inside your privileges.",
        &["W1GIV_LICENSE_CLASS"],
    ),
    (
        "Logbook of The World",
        "Download of every QSO and QSL, and the key that signs uploads.",
        &[
            "LOTW_USERNAME",
            "LOTW_PASSWORD",
            "TQSL_KEY_PASSWORD",
            "P12_PASSWORD",
        ],
    ),
    (
        "QRZ",
        "Callsign lookups through QRZ XML. Logbook keys are per station profile, below.",
        &["QRZ_USERNAME", "QRZ_PASSWORD"],
    ),
    (
        "Club Log",
        "Every QSO goes to the Club Log log of its callsign.",
        &["CLUBLOG_TOKEN"],
    ),
    (
        "HamQTH",
        "Every QSO goes to the HamQTH log of its callsign, with the nightly sync. An API key, or your callsign and password. HamQTH emails you when more than 200 QSOs go at once. The matches shown are data provided by HamQTH.com.",
        &["HAMQTH_API_KEY", "HAMQTH_USERNAME", "HAMQTH_PASSWORD"],
    ),
    (
        "World Radio League",
        "Each station profile gets a logbook of its own on World Radio League, named after it; its QSOs go there with the nightly sync. A free account is enough. It confirms contacts on its own site; its API does not say which, so they do not show here.",
        &["WRL_API_KEY"],
    ),
    (
        "Server",
        "Time, the nightly sync, who may reach the site and the WSJT-X link.",
        &[
            "TZ",
            "SYNC_AT",
            "W1GIV_HOSTS",
            "W1GIV_WSJTX_ALLOW",
            "W1GIV_WSJTX_ADVERTISE",
            "KUMA_PUSH_URL",
        ],
    ),
    (
        "HamAlert",
        "Your own alerts from hamalert.org (a free account): the triggers you set there decide which stations come. Each shows on Spots and is flagged on Digital, with a sound and a desktop notice. Left empty, nothing connects.",
        &["HAMALERT_USERNAME", "HAMALERT_PASSWORD"],
    ),
    (
        "Feeds",
        "Spots and sheets the site reads.",
        &[
            "W1GIV_DXCLUSTER",
            "W1GIV_RBN",
            "W1GIV_POTA",
            "W1GIV_NET_DIRECTORY_CSV",
            "W1GIV_HAMFEST_CSV",
        ],
    ),
];

#[component]
fn QrzBooks(settings: Vec<Setting>, on_saved: Callback<Vec<Setting>>) -> impl IntoView {
    let a = app();
    let state = use_load(|| setup::state());
    let keys = RwSignal::new(BTreeMap::<String, String>::new());
    let err = RwSignal::new(String::new());
    let env = settings
        .iter()
        .find(|s| s.key == "QRZ_LOGBOOKS")
        .map_or(false, |s| s.source == "environment");
    let linked = move || -> BTreeSet<String> {
        state
            .state
            .get()
            .data
            .and_then(|d| {
                d.steps["qrz"]["books"].as_array().map(|b| {
                    b.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
            })
            .unwrap_or_default()
    };
    let save = move |id: String, value: Option<String>| {
        err.set(String::new());
        spawn_local(async move {
            let mut c = BTreeMap::new();
            c.insert(format!("QRZ_LOGBOOK:{id}"), value.clone());
            match save_asking(&c).await {
                Ok(r) => {
                    say(
                        if value.is_some() {
                            "QRZ Logbook key saved."
                        } else {
                            "QRZ Logbook unlinked."
                        },
                        Tone::Ok,
                    );
                    keys.supdate(|k| {
                        k.insert(id, String::new());
                    });
                    state.reload();
                    on_saved.srun(r.settings);
                }
                Err(x) => err.sset(x.message),
            }
        });
    };
    if env {
        return view! { <p class="ss-muted" style="margin: 0">"Set by the server's environment (QRZ_LOGBOOKS)."</p> }.into_any();
    }
    view! {
        <div style="display: flex; flex-direction: column; gap: 10px">
            {move || a.stations.get().into_iter().map(|s| {
                let (id1, id2, id3, id4, id5) = (s.id.clone(), s.id.clone(), s.id.clone(), s.id.clone(), s.id.clone());
                let is = { let id = s.id.clone(); move || linked().contains(&id) };
                let (is1, is2, is3, is4) = (is.clone(), is.clone(), is.clone(), is.clone());
                let val = move || keys.get().get(&id1).cloned().unwrap_or_default();
                let val2 = val.clone();
                let sv = save.clone(); let sv2 = save.clone();
                view! {
                    <form on:submit=move |e| { e.prevent_default(); sv(id2.clone(), Some(keys.get_untracked().get(&id2).cloned().unwrap_or_default())); } style="display: flex; gap: 8px; align-items: center; flex-wrap: wrap">
                        <span style="flex: 0 0 180px; font-weight: 500">{s.name.clone()}" "<span class="ss-muted">{s.callsign.clone()}</span></span>
                        <span class=move || if is1() { "ss-tag ss-good" } else { "ss-tag" }>{move || if is2() { "Linked" } else { "Not linked" }}</span>
                        <input class="ss-input m" type="password" autocomplete="new-password" aria-label=format!("QRZ Logbook API key for {}", s.name) placeholder=move || if is3() { "New key" } else { "API key from QRZ" } prop:value=val on:input=move |e| { let v = value_of(&e); keys.update(|k| { k.insert(id3.clone(), v); }); } style="flex: 1 1 200px" />
                        <button class="ss-btn" type="submit" disabled=move || val2().trim().is_empty()>"Save"</button>
                        {move || is4().then(|| { let (sv2, id) = (sv2.clone(), id4.clone()); view! { <button class="ss-btn" type="button" on:click=move |_| sv2(id.clone(), None)>"Unlink"</button> } })}
                    </form> }
            }).collect_view()}
            {move || a.stations.get().is_empty().then(|| view! { <p class="ss-muted" style="margin: 0">"Make a station profile first."</p> })}
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="color: var(--bad-ink); font-size: 13px">{e}</div> }) }}
        </div> }.into_any()
}

#[component]
pub fn Settings() -> impl IntoView {
    let load = use_load(|| setup::settings());
    let version = use_load(|| setup::version());
    let settings = RwSignal::new(None::<Vec<Setting>>);
    let restart = RwSignal::new(BTreeSet::<String>::new());
    let list = move || settings.get().or(load.state.get().data.map(|d| d.settings));
    let do_restart = move |_| {
        spawn_local(async move {
            if !confirm(ask_body("Restart the server now?", "The site is gone for about half a minute. It is refused while the station is transmitting or has in the last 30 minutes.", "Restart", false)).await { return; }
            match setup::restart().await {
                Ok(_) => {
                    say("Restarting. The page comes back by itself.", Tone::Info);
                    restart.sset(Default::default());
                    after(15_000, reload);
                }
                Err(x) => say(x.message, Tone::Bad),
            }
        })
    };
    view! {
        <div style="display: flex; flex-direction: column; gap: 18px; max-width: 820px">
            <PageHeader title="Settings" sub="Logins, keys and server options. Values set in the server's environment win and are shown locked. " sub_node=view! { <A to="/setup">"Open the setup steps"</A> }.into_any() />
            {move || (!restart.get().is_empty()).then(|| { let l = list().unwrap_or_default(); view! {
                <div class="ss-panel" role="status" style="padding: 12px 16px; display: flex; gap: 12px; align-items: center; flex-wrap: wrap; box-shadow: inset 0 0 0 1.5px var(--warn-ink)">
                    <span style="flex: 1">"A restart applies: "{restart.get().iter().map(|k| l.iter().find(|s| &s.key == k).map(|s| s.label.clone()).unwrap_or(k.clone())).collect::<Vec<_>>().join(", ")}"."</span>
                    {if load.state.get().data.map_or(false, |d| d.supervised) { view! { <button class="ss-btn ss-btn-primary" on:click=do_restart>"Restart now"</button> }.into_any() } else { view! { <span class="ss-muted">"Restart the server to apply."</span> }.into_any() }}
                </div> } })}
            {move || { let s = load.state.get(); s.error.filter(|_| s.data.is_none()).map(|e| view! { <Failed error=e retry=load.reloader() /> }) }}
            {move || (list().is_none() && load.state.get().error.is_none()).then(|| view! { <Loading /> })}
            {move || list().map(|l| view! {
                {GROUPS.iter().map(|(title, sub, keys)| view! {
                    <section class="ss-panel" aria-label=*title style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                        <div><h2 style="margin: 0; font-size: 15px">{*title}</h2><div class="ss-muted" style="font-size: 13px">{*sub}</div></div>
                        <SettingsForm settings=l.clone() keys=keys.to_vec() on_saved=Callback::new(move |(s, r): (Vec<Setting>, Vec<String>)| { settings.set(Some(s)); restart.update(|x| x.extend(r)); }) />
                    </section> }).collect_view()}
                <section class="ss-panel" aria-label="QRZ Logbook keys" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
                    <div><h2 style="margin: 0; font-size: 15px">"QRZ Logbook keys"</h2><div class="ss-muted" style="font-size: 13px">"One QRZ logbook per station profile. The key is on QRZ.com, Logbook, Settings."</div></div>
                    <QrzBooks settings=l.clone() on_saved=Callback::new(move |s| settings.set(Some(s))) />
                </section> })}
            <section class="ss-panel" aria-label="About this server" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 6px">
                <h2 style="margin: 0; font-size: 15px">"About"</h2>
                {move || match version.state.get().data {
                    Some(v) => view! { <div>"W1GIV "{v.version.clone()}{v.commit.as_ref().map(|c| format!(" ({})", c.chars().take(7).collect::<String>())).unwrap_or_default()}" · database schema "{v.schema}</div> }.into_any(),
                    None => view! { <div class="ss-muted">"Checking the version…"</div> }.into_any() }}
                <div style="display: flex; gap: 14px; flex-wrap: wrap; font-size: 13px">
                    {move || version.state.get().data.filter(|v| setup::is_release(&v.version)).map(|v| view! { <a href=setup::release_url(&v.version) target="_blank" rel="noreferrer">"Release notes"</a> })}
                    <a href=setup::DOCS_URL target="_blank" rel="noreferrer">"Documentation"</a>
                    <a href=move || version.state.get().data.map(|v| v.source).filter(|s| !s.is_empty()).unwrap_or(setup::REPO_URL.into()) target="_blank" rel="noreferrer">"Source code of this version (AGPL-3.0)"</a>
                    <a href="/licenses" target="_blank" rel="noreferrer">"Third-party licenses"</a>
                </div>
                <div class="ss-muted" style="font-size: 12px">"W1GIV is an independent project. It is not affiliated with or endorsed by ARRL, QRZ.com, Club Log, HamQTH, World Radio League, the WSJT-X developers, Icom or any other organization named here. Logbook of The World, LoTW and ARRL are marks of the American Radio Relay League. WSJT-X is free software by Joe Taylor, K1JT, and contributors, under the GNU GPL v3."</div>
            </section>
        </div>
    }
}
