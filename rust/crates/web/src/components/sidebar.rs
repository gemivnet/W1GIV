//! Left navigation (web/src/components/Sidebar.tsx): live log counts, search, the three versions, and a line when the
//! server stops answering.
use crate::components::ss::Dot;
use crate::{
    api::{rigs, setup},
    app::app,
    components::{clock::UtcClock, icon::Icon, txmeter::TxMeter},
    router::{A, route_of, router},
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::HashSet;

pub struct NavItem {
    pub key: &'static str,
    pub label: &'static str,
    pub to: &'static str,
}
pub const NAV: &[(&str, &[NavItem])] = &[
    (
        "Operate",
        &[
            NavItem {
                key: "operate",
                label: "Operate",
                to: "/",
            },
            NavItem {
                key: "digital",
                label: "Digital",
                to: "/digital",
            },
            NavItem {
                key: "tune",
                label: "Tune & SWR",
                to: "/tune",
            },
            NavItem {
                key: "contest",
                label: "Contest",
                to: "/contest",
            },
        ],
    ),
    (
        "Log",
        &[
            NavItem {
                key: "logbook",
                label: "Logbook",
                to: "/logbook",
            },
            NavItem {
                key: "qsl",
                label: "QSL Cards",
                to: "/qsl",
            },
            NavItem {
                key: "awards",
                label: "Awards",
                to: "/awards",
            },
            NavItem {
                key: "grids",
                label: "Map",
                to: "/grids",
            },
        ],
    ),
    (
        "Station",
        &[
            NavItem {
                key: "rigs",
                label: "Rigs",
                to: "/rigs",
            },
            NavItem {
                key: "memories",
                label: "Memories",
                to: "/memories",
            },
            NavItem {
                key: "scanner",
                label: "Scanner",
                to: "/scanner",
            },
            NavItem {
                key: "noise",
                label: "Noise",
                to: "/noise",
            },
            NavItem {
                key: "lab",
                label: "Antennas",
                to: "/antenna-lab",
            },
            NavItem {
                key: "perf",
                label: "Performance",
                to: "/performance",
            },
            NavItem {
                key: "stations",
                label: "Station Profiles",
                to: "/stations",
            },
            NavItem {
                key: "computer",
                label: "Station Computer",
                to: "/station",
            },
            NavItem {
                key: "settings",
                label: "Settings",
                to: "/settings",
            },
        ],
    ),
    (
        "Activity",
        &[
            NavItem {
                key: "spots",
                label: "Spots & Propagation",
                to: "/spots",
            },
            NavItem {
                key: "sats",
                label: "Satellites",
                to: "/satellites",
            },
            NavItem {
                key: "nets",
                label: "Nets & Skeds",
                to: "/nets",
            },
            NavItem {
                key: "rules",
                label: "Part 97",
                to: "/rules",
            },
        ],
    ),
];

pub fn all_items() -> impl Iterator<Item = &'static NavItem> {
    NAV.iter().flat_map(|g| g.1.iter())
}

/// The nav item for a path, or None for a page that is not in the menu.
pub fn active_key(path: &str) -> Option<&'static str> {
    let p = route_of(path);
    if p.starts_with("/qso/") {
        return Some("logbook");
    }
    all_items()
        .find(|it| p == it.to || (it.to != "/" && p.starts_with(&format!("{}/", it.to))))
        .map(|it| it.key)
}

/// One line of the versions block.
pub struct VersionLine {
    pub text: String,
    pub title: String,
    pub behind: bool,
    pub reload_for: Option<String>,
}
pub const CLIENT_VERSION: &str = env!("W1GIV_CLIENT_VERSION");
pub fn version_lines(v: Option<&setup::Version>, client: &str) -> Vec<VersionLine> {
    let server = v.map(|v| v.version.clone()).filter(|s| !s.is_empty());
    let stale = server
        .as_deref()
        .map_or(false, |s| client != "dev" && client != s);
    let hosts = v.map(|v| v.stations.clone()).unwrap_or_default();
    let mut out = vec![
        VersionLine {
            text: format!("Client {client}"),
            title: "The version of this page in your browser".into(),
            behind: stale,
            reload_for: if stale { server.clone() } else { None },
        },
        VersionLine {
            text: format!("Server {}", server.clone().unwrap_or("…".into())),
            title: "The version the W1GIV server runs".into(),
            behind: false,
            reload_for: None,
        },
    ];
    for h in &hosts {
        let behind = server.is_some() && h.version.is_some() && h.version != server;
        out.push(VersionLine {
            text: format!("Host{} {}{}", if hosts.len() > 1 { format!(" {}", h.name) } else { String::new() }, h.version.clone().unwrap_or("unknown".into()), if h.online { "" } else { " · offline" }),
            title: format!("The station app on {}{}{}", h.name, if behind { format!(": it updates to {} by itself once the station has been idle for 30 minutes", server.clone().unwrap_or_default()) } else { String::new() }, if h.online { "" } else { " (not heard from in the last 2 minutes)" }),
            behind, reload_for: None,
        });
    }
    out
}

#[component]
pub fn Sidebar(
    #[prop(into)] open: Signal<bool>,
    on_navigate: Callback<()>,
    on_search: Callback<()>,
) -> impl IntoView {
    let a = app();
    let r = router();
    let active = Memo::new(move |_| active_key(&r.path.get()));
    // Pages that only make sense once something exists: hidden until then. Unknown counts as usable.
    let hidden = RwSignal::new(HashSet::<&'static str>::new());
    let check = move || {
        spawn_local(async move {
            let (rg, mm) = (rigs::list().await, rigs::memories().await);
            match (rg, mm) {
                (Ok(rg), Ok(mm)) => {
                    let mut h = HashSet::new();
                    if mm.is_empty() {
                        h.insert("memories");
                    }
                    if !rg
                        .iter()
                        .any(|r| r.control == "rigctld" && !r.rigctld.trim().is_empty())
                    {
                        h.insert("scanner");
                        h.insert("noise");
                    }
                    if hidden.try_get_untracked().as_ref() != Some(&h) {
                        hidden.sset(h);
                    }
                }
                _ => hidden.sset(HashSet::new()),
            }
        })
    };
    Effect::new(move |_| {
        r.path.track();
        check();
    });
    every(60_000, check);
    let versions = RwSignal::new(None::<setup::Version>);
    let getv = move || {
        spawn_local(async move {
            if let Ok(v) = setup::version().await {
                versions.sset(Some(v));
            }
        })
    };
    getv();
    every(60_000, getv);
    let total = move || {
        let st = a.status.get()?;
        let sts = a.stations.get();
        if sts.is_empty() {
            return None;
        }
        Some(n(st
            .stations
            .iter()
            .filter(|s| !sts.iter().any(|x| x.id == s.station && x.archive))
            .map(|s| s.total)
            .sum()))
    };
    view! {
        <nav aria-label="Main" class=move || if open.get() { "ss-side side open" } else { "ss-side side" }>
            <style>".side-status { position: sticky; bottom: -12px; padding: 6px 0 12px; margin-bottom: -12px; background: var(--surface); }
                @media (min-width: 821px) and (max-height: 1000px) { .ss-side.side { gap: 4px; padding-block: 8px; } .side .ss-nav a { height: 24px; } .side .ss-btn.side-search { min-height: 28px; } .side .side-more { padding-top: 1px; } }"</style>
            <div class="ss-brand side-brand" style="gap: 10px">
                <div style="width: 32px; height: 32px; border-radius: var(--radius-sm); background: var(--ink); color: var(--ground); display: flex; align-items: center; justify-content: center; font-weight: 700; font-size: 12px; letter-spacing: -0.02em">"W1"</div>
                <div><div style="font-weight: 700; font-size: 15px; letter-spacing: -0.01em">"W1GIV"</div><div style="font-size: 12px; font-weight: 400; color: var(--muted)">"Station console"</div></div>
            </div>
            <div class="side-clock" style="padding: 2px 10px 4px; display: flex; flex-direction: column; gap: 6px"><UtcClock size=30 /><crate::components::rxaudio::RxDot labeled=true /><TxMeter /></div>
            <button type="button" class="ss-btn side-search" on:click=move |_| on_search.run(()) aria-keyshortcuts="Control+K /"><Icon name="search" color="var(--muted)" /><span style="flex: 1; text-align: left">"Search"</span><kbd>"Ctrl K"</kbd></button>
            {NAV.iter().map(|(label, items)| view! {
                <div style="display: flex; flex-direction: column; gap: 1px">
                    <div style="font-size: 12px; font-weight: 600; color: var(--muted); padding: 0 10px 4px">{*label}</div>
                    <div class="ss-nav">{items.iter().map(|it| { let key = it.key; view! {
                        <Show when=move || active.get() == Some(key) || !hidden.get().contains(key)>
                            <A to=it.to current=Signal::derive(move || active.get() == Some(key)) on_click=on_navigate>
                                <Icon name=key color=Signal::derive(move || if active.get() == Some(key) { "var(--accent-ink)".to_string() } else { "var(--muted)".to_string() }) />
                                <span style="flex: 1">{it.label}</span>
                                <span style="font-size: 11px; color: var(--muted)">{move || if key == "logbook" { total().unwrap_or_default() } else { String::new() }}</span>
                            </A>
                        </Show> } }).collect_view()}</div>
                    {move || { let hid: Vec<&NavItem> = items.iter().filter(|it| active.get() != Some(it.key) && hidden.get().contains(it.key)).collect();
                        (!hid.is_empty()).then(|| view! { <div class="side-more">"Not in use yet: "{hid.into_iter().enumerate().map(|(i, it)| view! { <span>{(i > 0).then_some(", ")}<A to=it.to on_click=on_navigate>{it.label}</A></span> }).collect_view()}</div> }) }}
                </div> }).collect_view()}
            <div style="flex: 1"></div>
            <div class="side-versions" style="font-size: 11px; color: var(--muted); padding: 4px 10px 0; display: flex; flex-direction: column; gap: 1px; font-variant-numeric: tabular-nums">
                {move || version_lines(versions.get().as_ref(), CLIENT_VERSION).into_iter().map(|l| view! {
                    <span title=l.title style=l.behind.then_some("color: var(--warn-ink)")>{l.text}
                        {l.reload_for.map(|v| view! { " · "<button type="button" on:click=|_| reload() style="border: 0; background: none; padding: 0; color: var(--accent-ink); font: inherit; cursor: pointer">"reload for "{v}</button> })}</span> }).collect_view()}
            </div>
            <Show when=move || a.down.get()>
                <div class="side-status" role="status"><div style="background: var(--surface); box-shadow: var(--shadow-card); border-radius: var(--radius-lg); padding: 8px 10px; font-size: 12px; font-weight: 600; display: flex; gap: 7px; align-items: baseline"><Dot color="var(--bad-ink)" size=7 attr:aria-hidden="true" />"Server not answering"</div></div>
            </Show>
        </nav>
    }
}
