//! Search (Ctrl K, or / when not typing): jump to a page, or find a callsign (web/src/components/Palette.tsx).
//! Nothing here tunes or transmits. The one radio command is Halt TX.
use crate::{
    api,
    components::{icon::Icon, sidebar::all_items},
    router::go,
    ui::{Tone, say},
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

#[derive(Clone, PartialEq)]
struct Item {
    key: String,
    label: String,
    sub: String,
    icon: &'static str,
    call: bool,
    act: Act,
}
#[derive(Clone, PartialEq)]
enum Act {
    Go(String),
    Halt,
    Qrz(String),
    Call(String),
    Log(String),
}

fn looks_like_call(t: &str) -> bool {
    let t = t.trim().to_uppercase();
    t.len() >= 3
        && t.len() <= 12
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_alphabetic())
}

#[component]
pub fn Palette(#[prop(into)] open: Signal<bool>, on_close: Callback<()>) -> impl IntoView {
    let dlg = NodeRef::<leptos::html::Dialog>::new();
    let text = RwSignal::new(String::new());
    let found = RwSignal::new((String::new(), Vec::<api::Qso>::new()));
    let at = RwSignal::new(0usize);
    Effect::new(move |_| {
        let Some(d) = dlg.get() else { return };
        if open.get() && !d.open() {
            text.set(String::new());
            at.set(0);
            let _ = d.show_modal();
        } else if !open.get() && d.open() {
            d.close();
        }
    });
    let seq = std::rc::Rc::new(std::cell::Cell::new(0u32));
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        let t = text.get().trim().to_string();
        let g = seq.get() + 1;
        seq.set(g);
        let seq = seq.clone();
        spawn_local(async move {
            if !t.is_empty() {
                gloo_timers::future::TimeoutFuture::new(180).await;
            }
            if seq.get() != g {
                return;
            }
            let pairs = if t.is_empty() {
                vec![("limit", "20".to_string())]
            } else {
                vec![("q", t.clone()), ("limit", "60".to_string())]
            };
            let rows = api::qsos(&pairs).await.map(|r| r.0).unwrap_or_default();
            if seq.get() == g {
                found.sset((t, rows));
            }
        });
    });
    let items = Memo::new(move |_| {
        let t = text.get().trim().to_string();
        let mut out: Vec<Item> = vec![];
        if looks_like_call(&t) {
            let c = t.to_uppercase();
            out.push(Item {
                key: format!("c{c}"),
                label: c.clone(),
                sub: "History, lookup, what it is needed for".into(),
                icon: "search",
                call: true,
                act: Act::Call(c.clone()),
            });
            out.push(Item {
                key: "log".into(),
                label: format!("Log {c}"),
                sub: "Fill in the log form".into(),
                icon: "operate",
                call: false,
                act: Act::Log(c.clone()),
            });
            out.push(Item {
                key: "book".into(),
                label: format!("{c} in the logbook"),
                sub: String::new(),
                icon: "logbook",
                call: false,
                act: Act::Go(format!("/logbook?q={}", enc(&c))),
            });
            out.push(Item {
                key: "qrz".into(),
                label: format!("{c} on QRZ"),
                sub: String::new(),
                icon: "external",
                call: false,
                act: Act::Qrz(c),
            });
        }
        let low = t.to_lowercase();
        for p in all_items().filter(|p| t.is_empty() || p.label.to_lowercase().contains(&low)) {
            out.push(Item {
                key: format!("p{}", p.to),
                label: p.label.into(),
                sub: "Page".into(),
                icon: p.key,
                call: false,
                act: Act::Go(p.to.into()),
            });
        }
        if !t.is_empty() && "halt tx".contains(&low) && low.len() > 1 {
            out.push(Item {
                key: "halt".into(),
                label: "Halt TX".into(),
                sub: "Stop transmitting now".into(),
                icon: "digital",
                call: false,
                act: Act::Halt,
            });
        }
        let (for_t, rows) = found.get();
        if for_t == t {
            let mut seen: Vec<&api::Qso> = vec![];
            for q in &rows {
                if !seen.iter().any(|s| s.call == q.call) {
                    seen.push(q);
                }
            }
            let up = t.to_uppercase();
            seen.sort_by_key(|q| !q.call.starts_with(&up));
            let hits: Vec<Item> = seen
                .iter()
                .map(|q| Item {
                    key: format!("c{}", q.call),
                    label: q.call.clone(),
                    sub: [
                        q.field("NAME").to_string(),
                        format!("{} {} {}", band(&q.band), q.mode_name(), date(&q.time)),
                    ]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                    icon: "search",
                    call: true,
                    act: Act::Call(q.call.clone()),
                })
                .collect();
            // nothing typed: the calls looked at lately come first, then the last ones logged, above the pages
            if t.is_empty() {
                let mut recent: Vec<Item> = vec![];
                for c in crate::callpanel::recent_calls() {
                    let sub = hits
                        .iter()
                        .find(|h| h.label == c)
                        .map(|h| h.sub.clone())
                        .unwrap_or("Looked at lately".into());
                    recent.push(Item {
                        key: format!("c{c}"),
                        label: c.clone(),
                        sub,
                        icon: "search",
                        call: true,
                        act: Act::Call(c),
                    });
                }
                for h in hits {
                    if !recent.iter().any(|r| r.label == h.label) {
                        recent.push(h);
                    }
                }
                recent.truncate(6);
                recent.extend(out);
                return recent;
            }
            for h in hits.into_iter().take(12) {
                if !out.iter().any(|o| o.key == h.key) {
                    out.push(h);
                }
            }
        }
        out
    });
    let cur = move || at.get().min(items.get().len().saturating_sub(1));
    let run = move |x: Option<Item>| {
        let Some(x) = x else { return };
        if let Some(d) = dlg.get() {
            d.close();
        }
        match x.act {
            Act::Go(p) => go(&p),
            Act::Call(c) => crate::callpanel::open_call(crate::callpanel::CallInfo::call(&c), None),
            Act::Log(c) => {
                crate::callpanel::remember_call(&c);
                go(&crate::callpanel::work_url(
                    &crate::callpanel::CallInfo::call(&c),
                ));
            }
            Act::Qrz(c) => {
                let _ = win().open_with_url_and_target_and_features(
                    &format!("https://www.qrz.com/db/{}", enc(&c)),
                    "_blank",
                    "noopener",
                );
            }
            Act::Halt => {
                spawn_local(async move {
                    match api::wsjtx::halt("", false).await {
                        Ok(_) => say("Halt TX sent to WSJT-X.", Tone::Tx),
                        Err(e) => say(format!("Halt TX failed: {}", e.message), Tone::Bad),
                    }
                });
            }
        }
    };
    view! {
        <dialog node_ref=dlg class="ss-dialog palette" aria-label="Search" on:close=move |_| on_close.run(())
            on:click=move |e| { if let (Some(t), Some(d)) = (e.target(), dlg.get()) { if t.dyn_ref::<web_sys::HtmlDialogElement>().is_some() { d.close(); } } }
            on:keydown=move |e: web_sys::KeyboardEvent| {
                e.stop_propagation();
                let len = items.get_untracked().len().max(1);
                match e.key().as_str() {
                    "ArrowDown" => { e.prevent_default(); at.set((cur() + 1) % len); }
                    "ArrowUp" => { e.prevent_default(); at.set((cur() + len - 1) % len); }
                    "Enter" if !e.is_composing() => { e.prevent_default(); run(items.get_untracked().get(cur()).cloned()); }
                    _ => {}
                }
            }>
            <Show when=move || open.get()>
                <div style="display: flex; align-items: center; gap: 10px; padding: 0 14px; border-bottom: 1px solid var(--line)">
                    <Icon name="search" color="var(--muted)" />
                    <input autofocus prop:value=move || text.get() on:input=move |e| { text.set(value_of(&e)); at.set(0); } placeholder="Page, callsign or name" aria-label="Page, callsign or name"
                        role="combobox" aria-expanded="true" aria-controls="pal-l" aria-autocomplete="list" autocapitalize="characters" spellcheck="false"
                        style="flex: 1; min-width: 0; height: 52px; border: 0; outline: none; font: inherit; font-size: 16px; background: none; color: var(--ink)" />
                    <button type="button" class="ss-btn" on:click=move |_| { if let Some(d) = dlg.get() { d.close(); } }>"Close"</button>
                </div>
                <div role="listbox" id="pal-l" aria-label="Results" style="overflow-y: auto; padding: 6px">
                    {move || items.get().is_empty().then(|| view! { <div class="ss-empty">{if found.get().0 == text.get().trim() { "No page, call or name matches." } else { "Searching…" }}</div> })}
                    {move || items.get().into_iter().enumerate().map(|(i, x)| { let x2 = x.clone(); view! {
                        <div role="option" aria-selected=move || (i == cur()).to_string() class="pal-item" on:mousemove=move |_| { if i != cur() { at.set(i); } } on:click=move |_| run(Some(x2.clone()))>
                            <Icon name=x.icon color="var(--muted)" />
                            <span style="font-weight: 600; white-space: nowrap" class=x.call.then_some("m")>{x.label.clone()}</span>
                            {(!x.sub.is_empty()).then(|| view! { <span class="ss-muted" style="font-size: 12px; margin-left: auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0">{x.sub.clone()}</span> })}
                        </div> } }).collect_view()}
                </div>
                <div class="ss-muted pal-foot">"Enter opens, arrows move, Esc closes"</div>
            </Show>
        </dialog>
    }
}

/// Ctrl K (Cmd K) anywhere, / when not typing.
pub fn use_palette_keys(show: Callback<()>) {
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if (e.ctrl_key() || e.meta_key())
            && !e.alt_key()
            && !e.shift_key()
            && e.key().to_lowercase() == "k"
        {
            e.prevent_default();
            show.run(());
            return;
        }
        if e.key() != "/" || e.ctrl_key() || e.meta_key() || e.alt_key() || e.default_prevented() {
            return;
        }
        if let Some(el) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            if el
                .closest("input, textarea, select, dialog")
                .ok()
                .flatten()
                .is_some()
            {
                return;
            }
        }
        e.prevent_default();
        show.run(());
    });
}
