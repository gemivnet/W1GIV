//! Tiny pathname router (port of web/src/router.tsx). The app lives under a base path (/next/ while the React app is at /),
//! worked out from where the page was opened, so the same build also runs at /. `path` is always app-relative with its
//! query ("/logbook?band=20M"). Filters that should survive Back and a reload live in the query (query_state).
use crate::util::*;
use leptos::prelude::*;
use wasm_bindgen::prelude::*;

#[derive(Clone, Copy)]
pub struct Router {
    pub path: RwSignal<String>,
}

/// "" or "/next".
pub fn base() -> String {
    let p = win().location().pathname().unwrap_or_default();
    if p == "/next" || p.starts_with("/next/") {
        "/next".into()
    } else {
        String::new()
    }
}
fn current() -> String {
    let l = win().location();
    let p = l.pathname().unwrap_or_default();
    let b = base();
    let rest = p.strip_prefix(&b).unwrap_or(&p);
    let rest = if rest.is_empty() { "/" } else { rest };
    format!("{rest}{}", l.search().unwrap_or_default())
}

thread_local! {
    /// The one router, also reachable where there is no owner (after an await in a spawn_local task, in a timer).
    static ROOT: std::cell::Cell<Option<Router>> = const { std::cell::Cell::new(None) };
}

pub fn provide() -> Router {
    let r = Router {
        path: RwSignal::new(current()),
    };
    provide_context(r);
    ROOT.with(|c| c.set(Some(r)));
    let _ = win()
        .history()
        .and_then(|h| h.set_scroll_restoration(web_sys::ScrollRestoration::Manual));
    listen(&win(), "popstate", move |_: web_sys::Event| {
        r.path.set(current())
    });
    r
}
/// The router. Never panics once `provide` ran: a task that resumes after an await has no owner, so the context cannot be
/// read there (that was the setup redirect's panic), and the root router is used.
pub fn router() -> Router {
    use_context::<Router>()
        .or_else(|| ROOT.with(|c| c.get()))
        .expect("router::provide runs first")
}

pub fn go(to: &str) {
    let r = router();
    if r.path.get_untracked() == to {
        return;
    }
    let _ = win()
        .history()
        .and_then(|h| h.push_state_with_url(&JsValue::NULL, "", Some(&format!("{}{to}", base()))));
    r.path.set(to.to_string());
    win().scroll_to_with_x_and_y(0.0, 0.0);
}
pub fn replace(to: &str) {
    let r = router();
    if r.path.get_untracked() == to {
        return;
    }
    let _ = win().history().and_then(|h| {
        h.replace_state_with_url(&JsValue::NULL, "", Some(&format!("{}{to}", base())))
    });
    r.path.set(to.to_string());
}
/// The route without query or trailing slash.
pub fn route_of(path: &str) -> String {
    let p = path.split('?').next().unwrap_or("/").trim_end_matches('/');
    if p.is_empty() { "/".into() } else { p.into() }
}
pub fn query_of(path: &str) -> String {
    path.split_once('?')
        .map(|x| format!("?{}", x.1))
        .unwrap_or_default()
}

/// One value kept in the query string (?key=value); the key goes when the value is `initial`.
pub fn query_state(key: &'static str, initial: &'static str) -> (Signal<String>, Callback<String>) {
    let r = router();
    let page = route_of(&r.path.get_untracked());
    let get = Signal::derive(move || {
        let q = query_of(&r.path.get());
        web_sys::UrlSearchParams::new_with_str(&q)
            .ok()
            .and_then(|p| p.get(key))
            .unwrap_or_else(|| initial.to_string())
    });
    let set = Callback::new(move |v: String| {
        // a late answer from a page already left must not write on the next page's address
        if route_of(&r.path.get_untracked()) != page {
            return;
        }
        let q = query_of(&r.path.get_untracked());
        let p = web_sys::UrlSearchParams::new_with_str(&q).unwrap();
        if v == initial {
            p.delete(key);
        } else {
            p.set(key, &v);
        }
        let s: String = p.to_string().into();
        replace(&format!(
            "{page}{}",
            if s.is_empty() {
                String::new()
            } else {
                format!("?{s}")
            }
        ));
    });
    (get, set)
}

#[component]
pub fn A(
    #[prop(into)] to: String,
    #[prop(optional, into)] class: String,
    #[prop(optional, into)] style: String,
    #[prop(optional, into)] title: String,
    #[prop(optional, into)] aria_label: Signal<String>,
    #[prop(optional, into)] current: Signal<bool>,
    #[prop(optional)] on_click: Option<Callback<()>>,
    children: Children,
) -> impl IntoView {
    let href = format!("{}{to}", base());
    let t = to.clone();
    view! {
        <a href=href class=class style=style title=(!title.is_empty()).then_some(title) aria-label=move || { let l = aria_label.get(); (!l.is_empty()).then_some(l) } aria-current=move || current.get().then_some("page")
            on:click=move |e: web_sys::MouseEvent| {
                if let Some(c) = on_click { c.run(()); }
                if e.default_prevented() || e.meta_key() || e.ctrl_key() || e.shift_key() || e.button() != 0 { return; }
                e.prevent_default();
                go(&t);
            }>{children()}</a>
    }
}
