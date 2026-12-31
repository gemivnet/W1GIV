//! The copy sheet (`?tab=sheet`): one card at a time, in the order of the back of the card, big enough to read with the card
//! beside the screen. Only its button marks a card written; arrows and swipes turn the page. The screen stays awake where
//! the browser can. Printing gives every card on the sheet.
use super::shared::*;
use crate::api::qsl_desk::{self, Sheet, SheetBox, Sheets};
use crate::router::{A, go, query_state};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use send_wrapper::SendWrapper;
use serde_json::json;
use std::collections::BTreeSet;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, JsValue};

/// Hold the screen on while this tab is open (`navigator.wakeLock`, where there is one). Asked again when the page comes
/// back, as the browser lets go when it is hidden.
fn keep_awake() {
    let held: Rc<RefCell<Option<JsValue>>> = Default::default();
    let on: Rc<std::cell::Cell<bool>> = Rc::new(std::cell::Cell::new(true));
    fn release(lock: Option<JsValue>) {
        if let Some(l) = lock
            && let Ok(f) = js_sys::Reflect::get(&l, &"release".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
        {
            let _ = f.call0(&l);
        }
    }
    let ask = {
        let (held, on) = (held.clone(), on.clone());
        move || {
            let (held, on) = (held.clone(), on.clone());
            spawn_local(async move {
                let nav: JsValue = win().navigator().into();
                let Ok(wl) = js_sys::Reflect::get(&nav, &"wakeLock".into()) else {
                    return;
                };
                if wl.is_undefined() {
                    return;
                }
                let Some(request) = js_sys::Reflect::get(&wl, &"request".into())
                    .ok()
                    .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
                else {
                    return;
                };
                let Ok(promise) = request.call1(&wl, &"screen".into()) else {
                    return;
                };
                if let Ok(lock) =
                    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(promise)).await
                {
                    // left the tab while asking
                    if on.get() {
                        release(held.borrow_mut().replace(lock));
                    } else {
                        release(Some(lock));
                    }
                }
            })
        }
    };
    ask();
    listen(&doc(), "visibilitychange", move |_: web_sys::Event| {
        if !doc().hidden() {
            ask();
        }
    });
    let held = SendWrapper::new((held, on));
    on_cleanup(move || {
        held.1.set(false);
        release(held.0.borrow_mut().take());
    });
}

/// Values written once per contact: neighbours of these make the table.
const PER_CONTACT: &[&str] = &[
    "date", "utc", "band", "mhz", "band_mhz", "mode", "rst_sent", "rst_rcvd",
];

/// A run of contact columns, or one box by itself.
fn parts(boxes: &[SheetBox]) -> Vec<Vec<SheetBox>> {
    let mut out: Vec<Vec<SheetBox>> = vec![];
    for b in boxes {
        let column = PER_CONTACT.contains(&b.value.as_str());
        match out.last_mut() {
            Some(run) if column && PER_CONTACT.contains(&run[0].value.as_str()) => {
                run.push(b.clone())
            }
            _ => out.push(vec![b.clone()]),
        }
    }
    out
}

fn head(b: &SheetBox) -> String {
    if b.no == 0 {
        b.label.clone()
    } else {
        format!("{} {}", b.no, b.label)
    }
}

/// The back of the card as it is to be written. On screen a box is ticked off by tapping it, and the "PSE QSL VIA"
/// boxes can be changed (`via`); on paper neither.
#[component]
fn CardBack(
    s: Sheet,
    ticked: RwSignal<BTreeSet<(i64, usize)>>,
    #[prop(optional_no_strip)] via: Option<Callback<Vec<String>>>,
    #[prop(optional)] print: bool,
) -> impl IntoView {
    // a tick is for these contacts on this card: when they change, the rows are other contacts and nothing is ticked
    let card = s.contacts.iter().fold(s.card_id, |k, c| {
        k.wrapping_mul(1_000_003).wrapping_add(c.id)
    });
    // on paper nothing is ticked off, so it does not listen for it either
    let done = move |key: usize| !print && ticked.with(|t| t.contains(&(card, key)));
    let tap = move |key: usize| {
        if !print {
            ticked.update(|t| {
                if !t.remove(&(card, key)) {
                    t.insert((card, key));
                }
            });
        }
    };
    let rows = s.rows.max(1);
    let mut key = 0;
    let cells = parts(&s.boxes).into_iter().map(|run| {
        let first = run[0].clone();
        if PER_CONTACT.contains(&first.value.as_str()) {
            let at = key;
            key += rows;
            return view! { <table class="qsl-contacts">
                <thead><tr>{run.iter().map(|b| view! { <th scope="col">{head(b)}</th> }).collect_view()}</tr></thead>
                <tbody>{(0..rows).map(|i| { let k = at + i; view! { <tr class:done=move || done(k) on:click=move |_| tap(k)>
                    {run.iter().enumerate().map(|(n, b)| { let text = b.lines.get(i).cloned(); let missing = text.as_deref() == Some(""); let shown = if missing { "?".to_string() } else { text.clone().unwrap_or_default() };
                        // the row is ticked off from its first cell with the keyboard; a press there reaches the row like any other
                        let cell = if n == 0 && !print && text.is_some() { view! { <button type="button" class="qsl-rowbtn" aria-pressed=move || done(k).to_string()>{shown}</button> }.into_any() } else { shown.into_any() };
                        view! { <td class=format!("qsl-col-{}", b.value) class:missing=missing>{cell}</td> } }).collect_view()}
                </tr> } }).collect_view()}</tbody>
            </table> }.into_any();
        }
        let k = key;
        key += 1;
        let class = format!("qsl-box qsl-box-{}", first.value);
        let title = head(&first);
        match first.value.as_str() {
            "qsl_via" => {
                let ticks = first.ticks.clone();
                let on: Vec<String> = ticks.iter().filter(|t| t.on).map(|t| t.key.clone()).collect();
                view! { <div class=class class:done=move || done(k)>
                    <button type="button" class="qsl-box-head" aria-pressed=move || done(k).to_string() on:click=move |_| tap(k)>{title}</button>
                    <div class="qsl-ticks">{ticks.into_iter().map(|t| { let (on, key) = (on.clone(), t.key.clone()); let checked = t.on; view! {
                        <button type="button" class="qsl-tick" id=(!print).then(|| format!("via-{key}")) role="checkbox" aria-checked=checked.to_string() disabled=via.is_none()
                            on:click=move |_| { let mut next: Vec<String> = on.iter().filter(|x| **x != key).cloned().collect(); if !checked { next.push(key.clone()); } if let Some(v) = via { v.run(next); } }>
                            <span aria-hidden="true" class="qsl-mark">{if checked { "\u{2715}" } else { "" }}</span>{t.label}</button> } }).collect_view()}</div>
                </div> }.into_any()
            }
            _ => {
                let body = if first.value == "pse_tnx" {
                    first.ticks.iter().map(|t| view! { <span class="qsl-tick" class:off=!t.on><span aria-hidden="true" class="qsl-mark">{if t.on { "\u{2715}" } else { "" }}</span>{t.label.clone()}</span> }).collect_view().into_any()
                } else if first.lines.iter().all(String::is_empty) {
                    let blank = if first.missing { "not known" } else if first.value == "signature" { "sign here" } else { "" };
                    view! { <span class="ss-muted qsl-blank">{blank}</span> }.into_any()
                } else {
                    first.lines.iter().map(|l| view! { <span>{l.clone()}</span> }).collect_view().into_any()
                };
                view! { <button type="button" class=class class:done=move || done(k) class:missing=first.missing aria-pressed=move || done(k).to_string() on:click=move |_| tap(k)>
                    <span class="qsl-box-head">{title}</span><span class="qsl-value">{body}</span>
                </button> }.into_any()
            }
        }
    }).collect_view();
    view! { <div class="qsl-card">
        {cells}
        <div class="qsl-box qsl-to">
            <span class="qsl-box-head">"To"</span>
            {if s.address.is_empty() { view! { <p>"No mailing address. "<a href=s.qrz_url.clone() target="_blank" rel="noreferrer">"Check QRZ"</a></p> }.into_any() } else { view! { <address class="qsl-address big">{s.address.iter().map(|l| view! { <div>{l.clone()}</div> }).collect_view()}</address> }.into_any() }}
        </div>
    </div> }
}

/// Which contacts are on the card, and the remark.
#[component]
fn Adjust(s: Sheet, open: RwSignal<bool>, reload: Callback<()>) -> impl IntoView {
    let id = s.card_id;
    let rows = s.rows.max(1);
    let on = RwSignal::new(s.contacts.iter().map(|c| c.id).collect::<BTreeSet<i64>>());
    let remark = RwSignal::new(s.remark.clone());
    let all: Vec<_> = s.contacts.iter().chain(s.others.iter()).cloned().collect();
    let save = move |b: serde_json::Value| {
        spawn_local(async move {
            match qsl_desk::put_(&format!("card/{id}"), &b).await {
                Ok(_) => {
                    reload.try_run(());
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    let remarks = s.remarks.clone();
    view! { <details class="qsl-adjust" prop:open=move || open.get() on:toggle=move |e| { let now = event_target::<web_sys::HtmlDetailsElement>(&e).open(); if open.try_get_untracked().is_some_and(|o| o != now) { open.set(now); } }><summary>"Change contacts or remark"</summary>
        <fieldset><legend class="ss-label">{format!("Contacts on this card, up to {rows}")}</legend>
            {all.into_iter().map(|c| { let cid = c.id; let text = contact_line(&c); view! { <label class="ss-check"><input type="checkbox" prop:checked=move || on.get().contains(&cid)
                on:change=move |e| { let add = checked_of(&e); on.try_update(|s| { if add { s.insert(cid); } else { s.remove(&cid); } }); }/>{text}</label> } }).collect_view()}
            <button type="button" class="ss-btn" disabled=move || { let n = on.get().len(); n == 0 || n > rows } on:click=move |_| save(json!({ "contacts": on.get_untracked().into_iter().collect::<Vec<_>>() }))>"Use these"</button>
        </fieldset>
        <label class="qsl-field"><span class="ss-label">"Suggested remarks"</span>
            <select class="ss-input" on:change=move |e| { let v = value_of(&e); remark.try_set(v.clone()); save(json!({ "remark": v })); }>
                <option value="">"No remark"</option>
                {remarks.into_iter().map(|r| { let cur = r == s.remark; view! { <option value=r.clone() selected=cur>{r.clone()}</option> } }).collect_view()}
            </select></label>
        // the words come from the box itself: by the time it says "changed" the page may have moved on
        <label class="qsl-field"><span class="ss-label">"Or your own words"</span>
            <input class="ss-input" maxlength="120" prop:value=move || remark.get() on:input=move |e| { remark.try_set(value_of(&e)); } on:change=move |e| save(json!({ "remark": value_of(&e) })) /></label>
    </details> }
}

fn by_id(id: &str) -> Option<web_sys::HtmlElement> {
    doc().get_element_by_id(id).and_then(|e| e.dyn_into().ok())
}

/// The tag of what has the focus, "BODY" for nothing.
fn focused() -> String {
    doc()
        .active_element()
        .map_or("BODY".into(), |e| e.tag_name())
}

fn focus_quietly(e: &web_sys::HtmlElement) {
    let o = web_sys::FocusOptions::new();
    o.set_prevent_scroll(true);
    let _ = e.focus_with_options(&o);
}

const TYPED_IN: [&str; 3] = ["INPUT", "SELECT", "TEXTAREA"];

#[component]
pub fn SheetTab() -> impl IntoView {
    let pg = page();
    let (ids, _) = query_state("ids", "");
    let ids = Memo::new(move |_| ids.get());
    // the card on screen is in the address, so a reload opens it again
    let (at, set_at) = query_state("at", "");
    // the cards of this sitting, in their order: a written one stays in its place, so "3 of 8" stays the same card
    let pinned = StoredValue::new((String::new(), String::new()));
    let all = RwSignal::new(0usize);
    let load = use_load(move || {
        let ids = ids.get();
        let (of, cards) = pinned.get_value();
        let fresh = of != ids || cards.is_empty();
        let want = if fresh { ids.clone() } else { cards };
        async move {
            let d = qsl_desk::get_::<Sheets>(&format!("sheet?ids={}", enc(&want))).await?;
            let cards: Vec<String> = d.sheets.iter().map(|s| s.card_id.to_string()).collect();
            if fresh {
                all.try_set(d.total);
            }
            pinned.try_set_value((ids, cards.join(",")));
            Ok::<_, crate::api::ApiError>(d)
        }
    });
    let pos = RwSignal::new(0usize);
    // the card on screen is kept by its number over a reload, never by its place alone
    let showing = StoredValue::new(at.get_untracked().parse::<i64>().ok());
    // only another set of cards moves it: a card marked written leaves the page where it is
    let cards = Memo::new(move |_| {
        load.state.with(|s| {
            s.data.as_ref().map_or(vec![], |d| {
                d.sheets.iter().map(|s| s.card_id).collect::<Vec<_>>()
            })
        })
    });
    Effect::new(move |_| {
        let cards = cards.get();
        if let Some(id) = showing.get_value()
            && let Some(i) = cards.iter().position(|c| *c == id)
            && i != pos.get_untracked()
        {
            pos.set(i);
        }
    });
    // for each card, whether it is written
    let marks = Memo::new(move |_| {
        load.state.with(|s| {
            s.data.as_ref().map_or(vec![], |d| {
                d.sheets
                    .iter()
                    .map(|s| (s.card_id, s.call.clone(), s.written))
                    .collect::<Vec<_>>()
            })
        })
    });
    let current = Memo::new(move |_| {
        let i = pos.get();
        load.state
            .with(|s| s.data.as_ref().and_then(|d| d.sheets.get(i).cloned()))
    });
    let total = Memo::new(move |_| marks.get().len());
    let card = Memo::new(move |_| current.with(|s| s.as_ref().map(|s| s.card_id)));
    let is_written = Memo::new(move |_| current.with(|s| s.as_ref().is_some_and(|s| s.written)));
    let ticked = RwSignal::new(BTreeSet::<(i64, usize)>::new());
    let open = RwSignal::new(false);
    let printing = RwSignal::new(false);
    keep_awake();
    Effect::new(move |was: Option<Option<i64>>| {
        let now = card.get();
        if let Some(id) = now {
            showing.set_value(Some(id));
            set_at.run(id.to_string());
        }
        if was.is_some_and(|w| w != now) {
            open.set(false);
            win().scroll_to_with_x_and_y(0.0, 0.0);
        }
        // Enter on the focused button is "written": nothing else on the page takes that key
        request_animation_frame(move || {
            if !TYPED_IN.contains(&focused().as_str())
                && let Some(b) = by_id("qsl-written")
            {
                focus_quietly(&b);
            }
        });
        now
    });
    // a box that was made again under the finger gets the focus back
    let again = StoredValue::new(None::<String>);
    Effect::new(move |_| {
        current.with(|_| ());
        let Some(id) = again.get_value() else { return };
        request_animation_frame(move || {
            again.try_set_value(None);
            if focused() == "BODY"
                && let Some(e) = by_id(&id)
            {
                focus_quietly(&e);
            }
        });
    });
    // when the last card was turned by the button: a double press marks one card, not two
    let turned = StoredValue::new(0.0f64);
    let step = move |by: isize| {
        turned.try_set_value(0.0);
        let n = total.get_untracked() as isize;
        pos.update(|p| *p = (*p as isize + by).clamp(0, n) as usize);
    };
    let busy = RwSignal::new(false);
    let mark = move |on: bool| {
        let Some(id) = card.get_untracked() else {
            return;
        };
        if busy.get_untracked() || (on && now_ms() - turned.get_value() < 400.0) {
            return;
        }
        if on && is_written.get_untracked() {
            step(1);
            turned.set_value(now_ms());
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match qsl_desk::put_(&format!("card/{id}"), &json!({ "written": on })).await {
                Ok(_) => {
                    pg.changed();
                    load.state.try_update(|s| {
                        if let Some(d) = &mut s.data {
                            for s in d.sheets.iter_mut().filter(|s| s.card_id == id) {
                                s.written = on;
                            }
                        }
                    });
                    if on && card.try_get_untracked() == Some(Some(id)) {
                        step(1);
                        turned.try_set_value(now_ms());
                    }
                }
                Err(e) => say(e.message, Tone::Bad),
            }
            busy.try_set(false);
        });
    };
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        if e.ctrl_key() || e.meta_key() || e.alt_key() || TYPED_IN.contains(&focused().as_str()) {
            return;
        }
        match e.key().as_str() {
            "ArrowRight" => step(1),
            "ArrowLeft" => step(-1),
            _ => return,
        }
        e.prevent_default();
    });
    listen(&win(), "afterprint", move |_: web_sys::Event| {
        printing.try_set(false);
    });
    // a swipe turns the page: left is the next card, right the one before
    let from = StoredValue::new(None::<(i32, i32)>);
    let down = move |e: web_sys::PointerEvent| {
        let typing = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("input, select, textarea, details").ok().flatten())
            .is_some();
        from.set_value(
            (e.pointer_type() == "touch" && !typing).then(|| (e.client_x(), e.client_y())),
        );
    };
    let up = move |e: web_sys::PointerEvent| {
        let Some((x, y)) = from.get_value() else {
            return;
        };
        from.set_value(None);
        let (dx, dy) = (e.client_x() - x, e.client_y() - y);
        if dx.abs() > 90 && dx.abs() > 2 * dy.abs() {
            step(if dx < 0 { 1 } else { -1 });
        }
    };
    let reload = load.reloader();
    let via = Callback::new(move |next: Vec<String>| {
        let Some(id) = card.get_untracked() else {
            return;
        };
        again.set_value(
            doc()
                .active_element()
                .map(|e| e.id())
                .filter(|i| !i.is_empty()),
        );
        spawn_local(async move {
            match qsl_desk::put_(&format!("card/{id}"), &json!({ "qslVia": next })).await {
                Ok(_) => {
                    reload.try_run(());
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    });
    let failed = Memo::new(move |_| {
        load.state
            .with(|s| (s.data.is_some(), s.error.clone(), s.stale.is_some()))
    });
    let damaged = Memo::new(move |_| {
        load.state
            .with(|s| s.data.as_ref().is_some_and(|d| d.layout_damaged))
    });
    // the contacts to choose from: only when these change are the boxes made again, never over a remark
    let choice = Memo::new(move |_| {
        current.with(|s| {
            s.as_ref().map(|s| {
                let ids = |l: &[qsl_desk::Contact]| l.iter().map(|c| c.id).collect::<Vec<_>>();
                (s.card_id, ids(&s.contacts), ids(&s.others))
            })
        })
    });
    let end = move || {
        let left: Vec<String> = marks
            .get()
            .into_iter()
            .filter(|m| !m.2)
            .map(|m| m.1)
            .collect();
        let n = total.get();
        let done = n - left.len();
        let first = marks.get().iter().position(|m| !m.2);
        let more = all.get().saturating_sub(n);
        view! { <div class="ss-panel ss-empty qsl-end">
            <p>{if left.is_empty() { format!("{} written. Put {} in the mail, then mark {} mailed.", if n == 1 { "The card is".to_string() } else { format!("All {n} cards are") }, if n == 1 { "it" } else { "them" }, if n == 1 { "it" } else { "them" }) } else { format!("{done} of {n} written. Still to write: {}.", left.join(", ")) }}</p>
            {(more > 0).then(|| view! { <p>{more}" more cards wait after these."</p> })}
            <p class="qsl-actions">
                {first.map(|i| view! { <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| pos.set(i)>"Write those"</button> })}
                {(more > 0).then(|| view! { <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { pinned.set_value(Default::default()); showing.set_value(None); pos.set(0); load.reload(); }>"Next cards"</button> })}
                {(done > 0).then(|| view! { <A to="/qsl?tab=mail" class="ss-btn">"To mail"</A> })}
                <A to="/qsl?tab=write" class="ss-btn">"To write"</A>
            </p>
        </div> }
    };
    view! {
        {move || match failed.get() {
            (false, Some(e), _) => view! { <Failed error=e retry=load.reloader() /> }.into_any(),
            (false, None, _) => view! { <Loading /> }.into_any(),
            (true, _, true) => view! { <div class="ss-banner ss-warn" role="status"><p>"The last change could not be read back, so this card may be out of date."</p><button type="button" class="ss-btn ss-btn-sm" on:click=move |_| load.reload()>"Try again"</button></div> }.into_any(),
            _ => ().into_any(),
        }}
        {move || damaged.get().then(|| view! { <div class="ss-banner ss-warn" role="alert"><p>"The saved card layout cannot be read, so the common one is shown. The saved one is kept until you save a layout in Settings."</p></div> })}
        {move || (failed.get().0 && total.get() == 0).then(|| view! { <div class="ss-panel ss-empty"><p>"No card waits to be written. Choose stations under QSOs."</p><p><A to="/qsl" class="ss-btn">"QSOs"</A></p></div> })}
        {move || (total.get() > 0).then(|| view! { <div class="qsl-sheet" on:pointerdown=down on:pointerup=up on:pointercancel=move |_| from.set_value(None)>
            {move || match current.get() {
                None => end().into_any(),
                Some(s) => {
                    let mut notes = s.problems.clone();
                    if s.state == "mailed" || s.state == "answered" {
                        notes.push("This card is already in the mail.".into());
                    }
                    let n = pos.get_untracked();
                    view! {
                        <div class="qsl-progress">
                            <span class="ss-muted">{s.name.clone().unwrap_or_default()}{format!(" · {}", stamp_name(&s.stamp))}</span>
                            {s.written.then(|| view! { <span class="ss-tag ss-good">"Written"</span> })}
                            <span class="qsl-count" role="status">{n + 1}" of "{total.get_untracked()}</span></div>
                        <progress max=total.get_untracked() value=n + 1 aria-label="Progress"></progress>
                        <CardBack s=s ticked=ticked via=Some(via) />
                        {(!notes.is_empty()).then(|| view! { <ul class="qsl-problems" role="alert">{notes.into_iter().map(|p| view! { <li>{p}</li> }).collect_view()}</ul> })}
                    }.into_any()
                }
            }}
            {move || { /* read, not only tracked: a memo nobody read tells nobody */ choice.with(|_| ()); current.get_untracked().map(|s| view! { <Adjust s=s open=open reload=reload /> }) }}
            <div class="qsl-turn">
                {move || card.get().is_some().then(|| view! { <button type="button" id="qsl-written" class="ss-btn ss-btn-primary qsl-written" on:keydown=move |e| if e.repeat() { e.prevent_default() } on:click=move |_| mark(true)>{move || if is_written.get() { "Next" } else { "Written, next" }}</button> })}
                {move || is_written.get().then(|| view! { <button type="button" class="ss-btn" on:click=move |_| mark(false)>"Not written"</button> })}
                <button type="button" class="ss-btn" disabled=move || pos.get() == 0 on:click=move |_| step(-1)>"Back"</button>
                <button type="button" class="ss-btn" disabled={move || pos.get() >= total.get()} on:click=move |_| step(1)>"Skip"</button>
                <button type="button" class="ss-btn" on:click=move |_| { printing.set(true); set_timeout(|| { let _ = win().print(); }, std::time::Duration::from_millis(150)); }>"Print all"</button>
                <button type="button" class="ss-btn" on:click=move |_| go("/qsl?tab=write")>"Close"</button>
            </div>
        </div> })}
        {move || printing.get().then(|| load.state.with_untracked(|s| s.data.clone())).flatten().map(|d| { let my = d.my_call.clone(); view! { <div class="qsl-print" aria-hidden="true">{d.sheets.into_iter().map(|s| view! { <article>
            <header><b>{s.call.clone()}</b><span>"from "{my.clone()}</span><span>{stamp_name(&s.stamp)}</span></header>
            <CardBack s=s ticked=ticked print=true />
        </article> }).collect_view()}</div> } })}
    }
}
