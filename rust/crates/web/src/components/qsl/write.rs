//! The copy sheet: one card at a time, in the order of the back of the card, big enough to read with the card beside the
//! screen. The screen stays awake where the browser can. Printing gives every card on the sheet.
use super::shared::*;
use crate::api::qsl_desk::{self, Sheet, SheetBox, Sheets};
use crate::router::{A, query_state};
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
    let done = move |key: usize| ticked.get().contains(&(card, key));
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
                    {run.iter().map(|b| { let text = b.lines.get(i).cloned(); let missing = text.as_deref() == Some(""); view! { <td class=format!("qsl-col-{}", b.value) class:missing=missing>{if missing { "?".to_string() } else { text.unwrap_or_default() }}</td> } }).collect_view()}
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
                        <button type="button" class="qsl-tick" role="checkbox" aria-checked=checked.to_string() disabled=via.is_none()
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
fn Adjust(s: Sheet, rows: usize, reload: Callback<()>) -> impl IntoView {
    let id = s.card_id;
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
    view! { <details class="qsl-adjust"><summary>"Change contacts or remark"</summary>
        <fieldset><legend class="ss-label">{format!("Contacts on this card, up to {rows}")}</legend>
            {all.into_iter().map(|c| { let cid = c.id; let text = contact_line(&c); view! { <label class="ss-check"><input type="checkbox" prop:checked=move || on.get().contains(&cid)
                on:change=move |e| { let add = checked_of(&e); on.update(|s| { if add { s.insert(cid); } else { s.remove(&cid); } }); }/>{text}</label> } }).collect_view()}
            <button type="button" class="ss-btn" disabled=move || { let n = on.get().len(); n == 0 || n > rows } on:click=move |_| save(json!({ "contacts": on.get_untracked().into_iter().collect::<Vec<_>>() }))>"Use these"</button>
        </fieldset>
        <label class="qsl-field"><span class="ss-label">"Suggested remarks"</span>
            <select class="ss-input" on:change=move |e| { let v = value_of(&e); remark.set(v.clone()); save(json!({ "remark": v })); }>
                <option value="">"No remark"</option>
                {remarks.into_iter().map(|r| { let cur = r == s.remark; view! { <option value=r.clone() selected=cur>{r.clone()}</option> } }).collect_view()}
            </select></label>
        <label class="qsl-field"><span class="ss-label">"Or your own words"</span>
            <input class="ss-input" maxlength="120" prop:value=move || remark.get() on:input=move |e| remark.set(value_of(&e)) on:change=move |_| save(json!({ "remark": remark.get_untracked() })) /></label>
    </details> }
}

#[component]
pub fn WriteTab() -> impl IntoView {
    let pg = page();
    let (ids, _) = query_state("ids", "");
    // the cards of this sitting, in their order: a written one stays in its place, so "3 of 8" stays the same card
    let pinned = StoredValue::new((String::new(), String::new()));
    let load = use_load(move || {
        let ids = ids.get();
        let (of, cards) = pinned.get_value();
        let want = if of == ids && !cards.is_empty() {
            cards
        } else {
            ids.clone()
        };
        async move {
            let d = qsl_desk::get_::<Sheets>(&format!("sheet?ids={}", enc(&want))).await?;
            let cards: Vec<String> = d.sheets.iter().map(|s| s.card_id.to_string()).collect();
            pinned.try_set_value((ids, cards.join(",")));
            Ok::<_, crate::api::ApiError>(d)
        }
    });
    let at = RwSignal::new(0usize);
    // the card on screen is kept by its number over a reload, never by its place alone
    let showing = StoredValue::new(None::<i64>);
    Effect::new(move |_| {
        if let Some(d) = load.state.get().data
            && let Some(id) = showing.get_value()
            && let Some(i) = d.sheets.iter().position(|s| s.card_id == id)
            && i != at.get_untracked()
        {
            at.set(i);
        }
    });
    let ticked = RwSignal::new(BTreeSet::<(i64, usize)>::new());
    keep_awake();
    let len = move || {
        load.state
            .get_untracked()
            .data
            .map_or(0, |d| d.sheets.len())
    };
    let current = move || {
        load.state
            .get_untracked()
            .data
            .and_then(|d| d.sheets.get(at.get_untracked()).cloned())
    };
    let busy = RwSignal::new(false);
    let written = move || {
        let Some(s) = current() else { return };
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match qsl_desk::put_(&format!("card/{}", s.card_id), &json!({ "written": true })).await
            {
                Ok(_) => {
                    pg.changed();
                    at.try_update(|a| *a += 1);
                }
                Err(e) => say(e.message, Tone::Bad),
            }
            busy.try_set(false);
        });
    };
    let skip = move || {
        let n = len();
        if n > 0 {
            at.update(|a| *a = (*a + 1) % n);
        }
    };
    let back = move || at.update(|a| *a = a.saturating_sub(1));
    listen(&win(), "keydown", move |e: web_sys::KeyboardEvent| {
        // a focused control keeps its own keys
        let tag = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .map(|t| t.tag_name())
            .unwrap_or_default();
        if e.repeat() || e.ctrl_key() || e.meta_key() || e.alt_key() {
            return;
        }
        if ["INPUT", "SELECT", "TEXTAREA", "BUTTON", "A", "SUMMARY"].contains(&tag.as_str()) {
            return;
        }
        match e.key().as_str() {
            "Enter" | "ArrowRight" => written(),
            "ArrowLeft" => back(),
            "s" | "S" => skip(),
            _ => return,
        }
        e.prevent_default();
    });
    // a swipe: left is written, right goes back
    let from = RwSignal::new(None::<(i32, i32)>);
    let down = move |e: web_sys::PointerEvent| {
        if e.pointer_type() == "touch" {
            from.set(Some((e.client_x(), e.client_y())));
        }
    };
    let up = move |e: web_sys::PointerEvent| {
        let Some((x, y)) = from.get_untracked() else {
            return;
        };
        from.set(None);
        let (dx, dy) = (e.client_x() - x, e.client_y() - y);
        if dx.abs() > 90 && dx.abs() > 2 * dy.abs() {
            if dx < 0 { written() } else { back() }
        }
    };
    let rows = move || {
        load.state.get().data.map_or(3, |d| {
            d.sheets
                .iter()
                .map(|s| s.contacts.len())
                .max()
                .unwrap_or(3)
                .max(3)
        })
    };
    let reload = load.reloader();
    render(load, move |d| {
        if d.sheets.is_empty() {
            return view! { <div class="ss-panel ss-empty">"No card waits to be written. Add stations to the queue from "<A to="/qsl?tab=send">"To send"</A>"."</div> }.into_any();
        }
        let total = d.sheets.len();
        let damaged = d.layout_damaged;
        let sheets = d.sheets.clone();
        let my = d.my_call.clone();
        let all = d.sheets.clone();
        view! {
            {damaged.then(|| view! { <div class="ss-banner ss-warn" role="alert"><p>"The saved card layout cannot be read, so the common one is shown. The saved one is kept until you save a layout in Settings."</p></div> })}
            <div class="qsl-sheet" on:pointerdown=down on:pointerup=up on:pointercancel=move |_| from.set(None)>
                {move || match sheets.get(at.get()).cloned() {
                    None => view! { <div class="ss-panel ss-empty">
                        <p>"All "{total}" cards written. Put them in the mail, then mark them mailed."</p>
                        <p><A to="/qsl?tab=track" class="ss-btn ss-btn-primary">"Mark mailed"</A>" "<button type="button" class="ss-btn" on:click=move |_| at.set(0)>"Start again"</button></p>
                    </div> }.into_any(),
                    Some(s) => {
                        let n = at.get();
                        showing.set_value(Some(s.card_id));
                        let s2 = s.clone();
                        let id = s.card_id;
                        let via = Callback::new(move |next: Vec<String>| {
                            spawn_local(async move {
                                match qsl_desk::put_(&format!("card/{id}"), &json!({ "qslVia": next })).await {
                                    Ok(_) => {
                                        reload.try_run(());
                                    }
                                    Err(e) => say(e.message, Tone::Bad),
                                }
                            });
                        });
                        let mut notes = s.problems.clone();
                        if s.written {
                            notes.push("Already marked written.".into());
                        }
                        view! {
                            <div class="qsl-progress">
                                <span class="ss-muted">{s.name.clone().unwrap_or_default()}{format!(" · {}", stamp_name(&s.stamp))}</span>
                                <span class="qsl-count" role="status">{n + 1}" of "{total}</span></div>
                            <progress max=total value=n + 1 aria-label="Progress"></progress>
                            <CardBack s=s.clone() ticked=ticked via=Some(via) />
                            {(!notes.is_empty()).then(|| view! { <ul class="qsl-problems" role="alert">{notes.into_iter().map(|p| view! { <li>{p}</li> }).collect_view()}</ul> })}
                            <Adjust s=s2 rows=rows() reload=reload />
                        }.into_any()
                    }
                }}
                <div class="qsl-turn">
                    <button type="button" class="ss-btn" on:click=move |_| back() disabled={move || at.get() == 0}>"Back"</button>
                    <button type="button" class="ss-btn" on:click=move |_| skip() disabled={move || at.get() >= total}>"Skip"</button>
                    <button type="button" class="ss-btn" on:click=move |_| { let _ = win().print(); }>"Print all"</button>
                    <button type="button" class="ss-btn ss-btn-primary qsl-written" on:click=move |_| written() disabled={move || busy.get() || at.get() >= total}>"Written, next"</button>
                </div>
            </div>
            <div class="qsl-print" aria-hidden="true">{all.into_iter().map(|s| view! { <article>
                <header><b>{s.call.clone()}</b><span>"from "{my.clone()}</span><span>{stamp_name(&s.stamp)}</span></header>
                <CardBack s=s ticked=ticked print=true />
            </article> }).collect_view()}</div>
        }.into_any()
    })
}
