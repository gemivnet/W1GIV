//! W1GIV web app in Leptos (client-side rendered, built with trunk), the port of web/src/main.tsx.
mod api;
mod app;
mod bandplan;
mod callpanel;
mod components;
mod geo;
mod legal;
mod router;
mod screens;
mod sources;
mod status;
mod topo;
mod ui;
mod util;

use components::{
    callpanel::{CallPanel, use_call_panel},
    clock::UtcClock,
    icon::Icon,
    palette::{Palette, use_palette_keys},
    radiogate::{RadioGate, RadioPart},
    sidebar::{Sidebar, active_key, all_items},
    syncbanner::SyncBanner,
    txmeter::TxMeter,
};
use leptos::prelude::*;
use router::{A, route_of, router};
use util::*;

/// Pages that show the LoTW failure banner: where new QSOs are made and where their upload state is read.
const SYNC_BANNER: &[&str] = &["/", "/logbook"];
/// Pages that drive the radio: grey and inert, with a Restart radio card, while it is not answering.
const RADIO_PAGES: &[&str] = &["/", "/digital", "/tune", "/scanner"];

fn page(route: &str) -> AnyView {
    if let Some(id) = route
        .strip_prefix("/qso/")
        .and_then(|s| s.parse::<i64>().ok())
    {
        return screens::qso_detail(id);
    }
    match route {
        "/" => view! { <screens::operate::Operate /> }.into_any(),
        "/memories" => view! { <screens::memories::Memories /> }.into_any(),
        "/scanner" => view! { <screens::scanner::Scanner /> }.into_any(),
        "/digital" => view! { <screens::digital::Digital /> }.into_any(),
        "/noise" => view! { <screens::noise::Noise /> }.into_any(),
        "/tune" => view! { <screens::tune::Tune /> }.into_any(),
        "/rigs" => view! { <screens::rigs::Rigs /> }.into_any(),
        "/rules" => view! { <screens::rules::Rules /> }.into_any(),
        "/stations" => view! { <screens::stations::Stations /> }.into_any(),
        "/spots" => view! { <screens::spots::Spots /> }.into_any(),
        "/settings" => view! { <screens::settings::Settings /> }.into_any(),
        "/station" => view! { <screens::station::Station /> }.into_any(),
        "/setup" => view! { <screens::setup::Setup /> }.into_any(),
        "/qsl" => view! { <screens::qsl::Qsl /> }.into_any(),
        "/contest" => view! { <screens::contest::Contest /> }.into_any(),
        "/logbook" => view! { <screens::logbook::Logbook /> }.into_any(),
        "/awards" => view! { <screens::awards::Awards /> }.into_any(),
        "/grids" => view! { <screens::grids::Grids /> }.into_any(),
        "/performance" => view! { <screens::performance::Performance /> }.into_any(),
        "/antenna-lab" => view! { <screens::antenna_lab::AntennaLab /> }.into_any(),
        "/nets" => view! { <screens::nets::Nets /> }.into_any(),
        "/satellites" => view! { <screens::satellites::Satellites /> }.into_any(),
        _ => match all_items().find(|i| i.to == route) {
            Some(i) => view! { <screens::NotPorted name=i.label /> }.into_any(),
            None => {
                view! { <div class="ss-empty">"Nothing here. "<A to="/">"Back to Operate"</A></div> }
                    .into_any()
            }
        },
    }
}

#[component]
fn Shell() -> impl IntoView {
    let a = app::app();
    let r = router();
    let open = RwSignal::new(false);
    let search = RwSignal::new(false);
    api::reminders::use_reminder_scheduler();
    components::rxaudio::provide_rx_audio();
    components::hamalert::provide_hamalerts();
    use_palette_keys(Callback::new(move |_| {
        open.set(false);
        search.set(true);
    }));
    let panel = use_call_panel();
    let route = Memo::new(move |_| route_of(&r.path.get()));
    let on_radio = Memo::new(move |_| RADIO_PAGES.contains(&route.get().as_str()));
    let current = Memo::new(move |_| {
        active_key(&r.path.get())
            .and_then(|k| all_items().find(|i| i.key == k))
            .map(|i| i.label)
    });
    let name = Memo::new(move |_| {
        let rt = route.get();
        if rt.starts_with("/qso/") {
            "Contact".to_string()
        } else if rt == "/setup" {
            "Setup".into()
        } else {
            current.get().unwrap_or("Not found").to_string()
        }
    });
    // a server with no station profile at all has not been set up: open the setup steps once
    leptos::task::spawn_local(async move {
        if let Ok(s) = api::setup::state().await {
            if s.needed && route.get_untracked() != "/setup" {
                router::go("/setup");
            }
        }
    });
    Effect::new(move |_| set_title(&format!("{} · W1GIV", name.get())));
    // Escape closes the phone menu
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if open.get_untracked() && e.key() == "Escape" {
            open.set(false);
        }
    });
    let close_menu = Callback::new(move |_| open.set(false));
    let open_search = Callback::new(move |_| {
        open.set(false);
        search.set(true);
    });
    view! {
        <div class=move || if panel.get() { "app with-call" } else { "app" }>
            <a class="skip" href="#main" on:click=move |e| { e.prevent_default(); open.set(false); if let Some(m) = doc().get_element_by_id("main") { let _ = wasm_bindgen::JsCast::dyn_ref::<web_sys::HtmlElement>(&m).map(|m| m.focus()); } }>"Skip to content"</a>
            <div class="topbar">
                <button class="ss-btn" aria-label=move || if open.get() { "Close menu" } else { "Open menu" } aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o) style="padding: 0 8px"><Icon name="menu" /></button>
                <span class="ss-brand">"W1GIV"</span>
                <span style="font-size: 15px; font-weight: 600; min-width: 0; flex: 0 1 auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{move || current.get()}</span>
                <div style="margin-left: auto; display: flex; gap: 8px; align-items: center; flex-shrink: 0"><components::rxaudio::RxDot /><TxMeter compact=true /><UtcClock size=18 label=false /><button class="ss-btn" aria-label="Search" on:click=move |_| open_search.run(()) style="padding: 0 8px"><Icon name="search" /></button></div>
            </div>
            <Sidebar open=open on_navigate=close_menu on_search=open_search />
            <CallPanel />
            <main class="page" id="main" tabindex="-1">
                {move || { let rt = route.get(); SYNC_BANNER.contains(&rt.as_str()).then(|| view! { <SyncBanner /> }) }}
                // One RadioGate stays mounted across the radio pages (React: main.tsx wraps them in one <RadioGate>), so its 4 s
                // grace and its state hold across a page change. The page is built inside its children, after it has provided
                // its contexts.
                {move || if on_radio.get() {
                    view! { <RadioGate>{move || {
                        let rt = route.get();
                        if rt == "/scanner" || rt == "/tune" { view! { <RadioPart style="display: flex; flex-direction: column; gap: 18px">{page(&rt)}</RadioPart> }.into_any() } else { page(&rt) }
                    }}</RadioGate> }.into_any()
                } else {
                    view! { {move || page(&route.get())} }.into_any()
                }}
            </main>
            <Palette open=open_sig(search) on_close=Callback::new(move |_| search.set(false)) />
            <ui::Notes />
            <div class="ss-sr" role="status">{move || name.get()}</div>
        </div>
    }
}
fn open_sig(s: RwSignal<bool>) -> Signal<bool> {
    s.into()
}

mod boundary;

fn main() {
    console_error_panic_hook_init();
    boundary::watch();
    mount_to_body(|| {
        router::provide();
        app::provide();
        ui::init();
        view! { <Shell /> }
    });
}
fn console_error_panic_hook_init() {
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&format!("{info}").into());
        boundary::show(&info.to_string());
    }));
}
