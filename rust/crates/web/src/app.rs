//! Shared app state (port of web/src/app.tsx): backend status refreshed every minute, the station list, and presence.
use crate::api::{self, Station, Status};
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

#[derive(Clone, Copy)]
pub struct App {
    pub status: RwSignal<Option<Status>>,
    pub down: RwSignal<bool>,
    pub stations: RwSignal<Vec<Station>>,
    pub refresh: Callback<()>,
}
thread_local! {
    static ROOT: std::cell::Cell<Option<App>> = const { std::cell::Cell::new(None) };
}
/// The shared state. Works without an owner too (after an await), where a context cannot be read.
pub fn app() -> App {
    use_context::<App>()
        .or_else(|| ROOT.with(|c| c.get()))
        .expect("app::provide runs first")
}

/// How long after the last touch, key or scroll the operator still counts as at the page.
pub const PRESENT_MS: f64 = 10.0 * 60_000.0;

pub fn provide() -> App {
    let status = RwSignal::new(None::<Status>);
    let down = RwSignal::new(false);
    let stations = RwSignal::new(Vec::<Station>::new());
    let refresh = Callback::new(move |_: ()| {
        spawn_local(async move {
            match api::status().await {
                Ok(s) => {
                    status.sset(Some(s));
                    down.sset(false);
                }
                Err(_) => down.sset(true),
            }
        });
        spawn_local(async move {
            if let Ok(s) = api::stations().await {
                stations.sset(s);
            }
        });
    });
    let a = App {
        status,
        down,
        stations,
        refresh,
    };
    provide_context(a);
    ROOT.with(|c| c.set(Some(a)));
    refresh.run(());
    // 5 s while the server is down, else a minute
    let last = std::rc::Rc::new(std::cell::Cell::new(now_ms()));
    every(1000, move || {
        let gap = if down.get_untracked() {
            5000.0
        } else {
            60_000.0
        };
        if now_ms() - last.get() >= gap - 500.0 {
            last.set(now_ms());
            refresh.run(());
        }
    });
    presence();
    a
}

/// Tells the server someone is at this page: it is visible and was used in the last 10 minutes. Calling CQ again
/// stops without it (src/features/wsjtx.ts, pageAt). A tab left open in the background, or a screen nobody touches, does not count.
fn presence() {
    use std::{cell::Cell, rc::Rc};
    let last_use = Rc::new(Cell::new(now_ms()));
    let last_sent = Rc::new(Cell::new(0.0f64));
    let present = {
        let lu = last_use.clone();
        move || {
            doc().visibility_state() == web_sys::VisibilityState::Visible
                && now_ms() - lu.get() < PRESENT_MS
        }
    };
    let send = {
        let (p, ls) = (present.clone(), last_sent.clone());
        move || {
            if p() {
                ls.set(now_ms());
                spawn_local(async {
                    let _ = crate::api::wsjtx::watching().await;
                });
            }
        }
    };
    let used = {
        let (lu, ls, send) = (last_use.clone(), last_sent.clone(), send.clone());
        move |_: web_sys::Event| {
            lu.set(now_ms());
            if now_ms() - ls.get() > 20_000.0 {
                send();
            }
        }
    };
    for e in ["pointerdown", "keydown", "wheel", "touchstart"] {
        listen(&win(), e, used.clone());
    }
    {
        let send = send.clone();
        listen(&doc(), "visibilitychange", move |_: web_sys::Event| send());
    }
    send();
    every(30_000, send);
}

/// The station new QSOs go to today: not an archive, dates cover today; a dated outing wins over the home station (src/stations.ts).
pub fn live_station(stations: &[Station], today: &str) -> Option<Station> {
    let on: Vec<&Station> = stations
        .iter()
        .filter(|s| {
            !s.archive
                && s.from
                    .as_deref()
                    .map_or(true, |f| f.is_empty() || f <= today)
                && s.to.as_deref().map_or(true, |t| t.is_empty() || t >= today)
        })
        .collect();
    on.iter()
        .find(|s| s.kind != "fixed" && (s.from.is_some() || s.to.is_some()))
        .or(on.first())
        .map(|s| (*s).clone())
        .or_else(|| stations.iter().find(|s| !s.archive).cloned())
}
