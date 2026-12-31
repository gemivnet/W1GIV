//! Pictures of cards: add many at once (drop, pick, camera, paste), match each to a contact, turn and crop, search.
use super::images;
use super::shared::*;
use crate::api::qsl_desk::{self, Crop, File, Files};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, rc::Rc};
use wasm_bindgen::JsCast;

async fn make_thumb(f: &File) {
    if f.mime == "application/pdf" {
        return;
    }
    if let Some(b) = images::thumbnail(&f.url, f.rotate, f.crop.as_ref()).await {
        let _ = qsl_desk::put_thumb(&f.id, &b).await;
    }
}

/// Send files one after another; say what became of each.
async fn upload_all(
    files: Vec<web_sys::File>,
    kind: String,
    call: String,
    busy: RwSignal<String>,
    log: RwSignal<Vec<String>>,
    pg: Page,
) {
    let total = files.len();
    log.try_set(vec![]);
    for (i, f) in files.into_iter().enumerate() {
        busy.try_set(format!("Adding {} of {total}", i + 1));
        let name = f.name();
        let said = match images::bytes_of(&f).await {
            Err(e) => format!("{name}: {e}"),
            Ok(buf) => {
                let q = [
                    ("name", name.clone()),
                    ("kind", kind.clone()),
                    ("call", call.clone()),
                ];
                match qsl_desk::upload(&q, &buf).await {
                    Err(e) => format!("{name}: {}", e.message),
                    Ok(u) => match u.file {
                        Some(file) if u.duplicate => {
                            format!("{name}: already here ({})", file.call)
                        }
                        Some(file) => {
                            make_thumb(&file).await;
                            // the HEIC itself is kept too: the JPEG is only what every browser can show
                            let mut kept = true;
                            if images::is_heic(&f) {
                                kept = match images::as_it_is(&f).await {
                                    Ok(b) => qsl_desk::put_original(&file.id, &b).await.is_ok(),
                                    Err(_) => false,
                                };
                            }
                            let mut s = match (file.qso_id, file.call.as_str()) {
                                (Some(_), c) => format!("{name}: added to {c}"),
                                (None, "") => format!("{name}: added, choose the station below"),
                                (None, c) => {
                                    format!("{name}: added for {c}, choose the contact below")
                                }
                            };
                            if !kept {
                                s.push_str(", but the HEIC original could not be kept");
                            }
                            if file.kind == "unsorted" {
                                s.push_str(", say below what it is");
                            }
                            if u.received {
                                s.push_str(", their card marked received");
                            }
                            if u.mark_cleared {
                                s.push_str(", your \"does not direct QSL\" mark cleared");
                            }
                            s
                        }
                        None => format!("{name}: added"),
                    },
                }
            }
        };
        log.try_update(|l| l.push(said));
    }
    busy.try_set(String::new());
    pg.changed();
}

fn list_of(l: Option<web_sys::FileList>) -> Vec<web_sys::File> {
    l.map(|l| (0..l.length()).filter_map(|i| l.get(i)).collect())
        .unwrap_or_default()
}

#[component]
fn Add() -> impl IntoView {
    let pg = page();
    let busy = RwSignal::new(String::new());
    let log = RwSignal::new(Vec::<String>::new());
    let kind = RwSignal::new(String::new());
    let call = RwSignal::new(String::new());
    let over = RwSignal::new(false);
    let pick = NodeRef::<leptos::html::Input>::new();
    let camera = NodeRef::<leptos::html::Input>::new();
    let add = move |files: Vec<web_sys::File>| {
        if files.is_empty() || !busy.get_untracked().is_empty() {
            return;
        }
        spawn_local(upload_all(
            files,
            kind.get_untracked(),
            call.get_untracked().trim().to_uppercase(),
            busy,
            log,
            pg,
        ));
    };
    listen(&doc(), "paste", move |e: web_sys::Event| {
        let Ok(data) = js_sys::Reflect::get(&e, &"clipboardData".into()) else {
            return;
        };
        let files = js_sys::Reflect::get(&data, &"files".into())
            .ok()
            .and_then(|f| f.dyn_into::<web_sys::FileList>().ok());
        let files = list_of(files);
        if !files.is_empty() {
            e.prevent_default();
            add(files);
        }
    });
    let chosen = move |e: web_sys::Event| {
        let input = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok());
        if let Some(i) = input {
            let files = list_of(i.files());
            i.set_value("");
            add(files);
        }
    };
    view! { <section class="ss-panel qsl-panel" aria-label="Add pictures">
        <div class="ss-drop qsl-drop" data-over=move || over.get().then_some("")
            on:dragover=move |e: web_sys::DragEvent| { e.prevent_default(); over.set(true); }
            on:dragleave=move |_| over.set(false)
            on:drop=move |e: web_sys::DragEvent| { e.prevent_default(); over.set(false); add(list_of(e.data_transfer().and_then(|d| d.files()))); }>
            <p>"Drop card scans and pictures here, or paste one. A name with the call and the side (K1ABC front.jpg) sorts itself; anything else waits for you to say what it is, and marks no card until then."</p>
            <div class="qsl-actions">
                <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { if let Some(i) = pick.get() { i.click(); } }>"Choose files"</button>
                <button type="button" class="ss-btn" on:click=move |_| { if let Some(i) = camera.get() { i.click(); } }>"Take a photo"</button>
            </div>
            <input node_ref=pick type="file" accept="image/*,application/pdf,.heic,.heif" multiple=true hidden=true aria-label="Card files" on:change=chosen />
            <input node_ref=camera type="file" accept="image/*" capture="environment" hidden=true aria-label="Camera" on:change=chosen />
        </div>
        <div class="qsl-filters">
            <label class="qsl-field"><span class="ss-label">"These are"</span>
                <select class="ss-input" on:change=move |e| kind.set(value_of(&e))>
                    <option value="">"Work it out from the name"</option>
                    <option value="front">"Paper card, front"</option>
                    <option value="back">"Paper card, back"</option>
                    <option value="digital">"Electronic cards (eQSL, email)"</option>
                </select></label>
            <label class="qsl-field"><span class="ss-label">"All from one station (optional)"</span>
                <input class="ss-input m" placeholder="Call" prop:value=move || call.get() on:input=move |e| call.set(value_of(&e).to_uppercase()) /></label>
        </div>
        {move || { let b = busy.get(); (!b.is_empty()).then(|| view! { <p role="status">{b}</p> }) }}
        {move || { let l = log.get(); (!l.is_empty()).then(|| view! { <ul class="qsl-small" role="status">{l.into_iter().map(|x| view! { <li>{x}</li> }).collect_view()}</ul> }) }}
    </section> }
}

fn kind_name(f: &File) -> String {
    match f.kind.as_str() {
        "back" => "Paper, back".into(),
        "unsorted" => "Not sorted".into(),
        "digital" => match f.source.as_str() {
            "eqsl" => "eQSL".into(),
            "email" => "By email".into(),
            _ => "Electronic".into(),
        },
        _ => "Paper, front".into(),
    }
}

/// The picture as turned and cropped.
#[component]
fn Shown(url: String, rotate: RwSignal<i64>, crop: RwSignal<Crop>) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let img = RwSignal::new_local(None::<web_sys::HtmlImageElement>);
    let failed = RwSignal::new(false);
    spawn_local(async move {
        match images::load(&url).await {
            Some(i) => {
                img.try_set(Some(i));
            }
            None => {
                failed.try_set(true);
            }
        }
    });
    Effect::new(move |_| {
        let (r, c) = (rotate.get(), crop.get());
        if let (Some(cv), Some(i)) = (canvas.get(), img.get()) {
            images::draw(&cv, &i, r, Some(&c), 1600.0);
        }
    });
    view! {
        <canvas node_ref=canvas class="qsl-big" role="img" aria-label="The card"></canvas>
        {move || failed.get().then(|| view! { <p class="ss-muted">"The picture could not be opened."</p> })}
    }
}

const WHOLE: Crop = Crop {
    x: 0.0,
    y: 0.0,
    w: 1.0,
    h: 1.0,
};

async fn remove(f: File, pg: Page, close: Callback<()>) {
    if !confirm(ask_body(
        "Delete this picture?",
        "You can bring it back for 30 days.",
        "Delete",
        true,
    ))
    .await
    {
        return;
    }
    match qsl_desk::delete_(&format!("file/{}", f.id)).await {
        Err(e) => say(e.message, Tone::Bad),
        Ok(_) => {
            close.try_run(());
            pg.changed();
            let id = f.id.clone();
            say_undo(
                "Picture deleted.",
                Tone::Ok,
                Some(Rc::new(move || {
                    let id = id.clone();
                    Box::pin(async move {
                        let r = qsl_desk::post_(&format!("file/{id}/restore"), &json!({})).await;
                        pg.changed();
                        r.map(|_| String::new()).map_err(|e| e.message)
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                })),
            );
        }
    }
}

/// A scan from the earlier QSL page: match it to a contact, or delete it (that page had no undo).
#[component]
fn Older(
    f: File,
    station: Load<qsl_desk::Station>,
    call: RwSignal<String>,
    close: Callback<()>,
) -> impl IntoView {
    let pg = page();
    let id: i64 = f.id.trim_start_matches("scan-").parse().unwrap_or(0);
    view! {
        <p class="ss-muted">"Added by the earlier QSL page."</p>
        <label class="qsl-field"><span class="ss-label">"Station"</span>
            <input class="ss-input m" prop:value=move || call.get() on:change=move |e| call.set(value_of(&e).trim().to_uppercase()) /></label>
        {move || station.state.get().data.filter(|s| !s.all_contacts.is_empty()).map(|s| view! { <div class="qsl-choices">{s.all_contacts.iter().take(20).map(|c| { let cid = c.id; view! {
            <button type="button" class="ss-btn" on:click=move |_| spawn_local(async move { match crate::api::qsl::match_scan(id, cid).await { Ok(_) => { say("Matched.", Tone::Ok); close.try_run(()); pg.changed(); } Err(e) => say(e.message, Tone::Bad) } })>{contact_line(c)}</button> } }).collect_view()}</div> })}
        <div class="qsl-actions"><button type="button" class="ss-btn ss-btn-delete" on:click=move |_| spawn_local(async move {
            if confirm(ask_body("Delete this scan?", "This one cannot be brought back.", "Delete", true)).await {
                match crate::api::qsl::drop_scan(id).await { Ok(_) => { close.try_run(()); pg.changed(); } Err(e) => say(e.message, Tone::Bad) }
            } })>"Delete"</button></div>
    }
}

/// One picture large, with everything that can be changed about it.
#[component]
fn Viewer(f: File, open: RwSignal<Option<File>>) -> impl IntoView {
    let pg = page();
    let dlg = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = dlg.get()
            && !d.open()
        {
            let _ = d.show_modal();
        }
    });
    let close = Callback::new(move |_| {
        open.try_set(None);
    });
    let rotate = RwSignal::new(f.rotate);
    let crop = RwSignal::new(f.crop.clone().unwrap_or(WHOLE));
    let call = RwSignal::new(f.call.clone());
    let note = RwSignal::new(f.note.clone());
    let kind = RwSignal::new(if f.kind == "digital" {
        "digital".to_string()
    } else {
        f.kind.clone()
    });
    let rcvd = RwSignal::new(String::new());
    let id = f.id.clone();
    let station = use_load(move || {
        let c = call.get();
        async move {
            if c.len() < 3 {
                return Ok(Default::default());
            }
            qsl_desk::station(&c).await
        }
    });
    let save = {
        let f = f.clone();
        move |b: Value, redraw: bool| {
            let id = id.clone();
            let f = f.clone();
            spawn_local(async move {
                match qsl_desk::put_(&format!("file/{id}"), &b).await {
                    Err(e) => say(e.message, Tone::Bad),
                    Ok(v) => {
                        if redraw {
                            let mut now = f.clone();
                            now.rotate = rotate.get_untracked();
                            now.crop = Some(crop.get_untracked());
                            make_thumb(&now).await;
                        }
                        let mut said = "Saved.".to_string();
                        if v["received"] == true {
                            said.push_str(" Their card is marked received.");
                        }
                        if v["markCleared"] == true {
                            said.push_str(" Your \"does not direct QSL\" mark is cleared.");
                        }
                        say(said, Tone::Ok);
                        pg.changed();
                    }
                }
            })
        }
    };
    let (s1, s2, s3, s4, s5, s6) = (
        save.clone(),
        save.clone(),
        save.clone(),
        save.clone(),
        save.clone(),
        save.clone(),
    );
    let pdf = f.mime == "application/pdf";
    let legacy = f.legacy;
    let gone = f.clone();
    let url = f.url.clone();
    let contact = f.qso_id;
    // left, top, right, bottom as parts of the picture, in hundredths
    let edge = move |label: &'static str, get: fn(&Crop) -> f64, set: fn(&mut Crop, f64)| {
        view! { <label class="qsl-field"><span class="ss-label">{label}</span>
        <input type="range" min="0" max="45" step="1" prop:value=move || (get(&crop.get()) * 100.0).round().to_string()
            on:input=move |e| { let v: f64 = value_of(&e).parse().unwrap_or(0.0); crop.update(|c| set(c, v / 100.0)); } /></label> }
    };
    view! {
        <dialog node_ref=dlg class="ss-dialog qsl-dialog" aria-label="Picture" on:keydown=|e| e.stop_propagation() on:close=move |_| close.run(())>
            <div class="qsl-head"><h2 class="m">{if f.call.is_empty() { "No station yet".to_string() } else { f.call.clone() }}</h2>
                <button type="button" class="ss-btn" on:click=move |_| if let Some(d) = dlg.get_untracked() { d.close() }>"Close"</button></div>
            <p class="qsl-sub">{kind_name(&f)}{(!f.name.is_empty()).then(|| format!(" · {}", f.name))}</p>
            {f.crop_damaged.then(|| view! { <div class="ss-banner ss-warn" role="alert"><p>"The saved crop of this picture cannot be read, so the whole picture is shown. It is kept until you save a crop."</p></div> })}
            {f.original.clone().map(|u| view! { <p><a class="ss-btn" href=u download="">"Download the HEIC original"</a></p> })}
            {if pdf { view! { <p><a class="ss-btn" href=url.clone() download="">"Download the PDF"</a></p> }.into_any() } else { view! { <Shown url=url.clone() rotate=rotate crop=crop /> }.into_any() }}
            {legacy.then(|| view! { <Older f=f.clone() station=station call=call close=close /> })}
            {(!legacy).then(move || view! {
                {(!pdf).then(|| view! { <details class="qsl-adjust"><summary>"Turn and crop (the original is kept)"</summary>
                    <div class="qsl-actions">
                        <button type="button" class="ss-btn" on:click=move |_| { rotate.update(|r| *r = (*r + 270) % 360); s1(json!({ "rotate": rotate.get_untracked() }), true); }>"Turn left"</button>
                        <button type="button" class="ss-btn" on:click=move |_| { rotate.update(|r| *r = (*r + 90) % 360); s2(json!({ "rotate": rotate.get_untracked() }), true); }>"Turn right"</button>
                        <button type="button" class="ss-btn" on:click=move |_| { let c = crop.get_untracked(); s3(if c == WHOLE { json!({ "crop": null }) } else { json!({ "crop": { "x": c.x, "y": c.y, "w": c.w, "h": c.h } }) }, true); }>"Save crop"</button>
                        <button type="button" class="ss-btn" on:click=move |_| { crop.set(WHOLE); s4(json!({ "crop": null }), true); }>"Whole picture"</button>
                    </div>
                    <div class="qsl-filters">
                        {edge("Cut from left", |c| c.x, |c, v| { let right = c.x + c.w; c.x = v; c.w = (right - v).max(0.05); })}
                        {edge("Cut from right", |c| 1.0 - c.x - c.w, |c, v| c.w = (1.0 - v - c.x).max(0.05))}
                        {edge("Cut from top", |c| c.y, |c, v| { let bottom = c.y + c.h; c.y = v; c.h = (bottom - v).max(0.05); })}
                        {edge("Cut from bottom", |c| 1.0 - c.y - c.h, |c, v| c.h = (1.0 - v - c.y).max(0.05))}
                    </div></details> })}
                <div class="qsl-filters">
                    <label class="qsl-field"><span class="ss-label">"Station"</span>
                        <input class="ss-input m" prop:value=move || call.get() on:change=move |e| { let v = value_of(&e).trim().to_uppercase(); call.set(v.clone()); s5(json!({ "call": v }), false); } /></label>
                    <label class="qsl-field"><span class="ss-label">"What it is"</span>
                        <select class="ss-input" prop:value=move || kind.get() on:change=move |e| { let v = value_of(&e); kind.set(v.clone()); s6(json!({ "kind": v }), false); }>
                            {(f.kind == "unsorted").then(|| view! { <option value="unsorted" selected=true disabled=true>"Say what this is"</option> })}
                            <option value="front" selected=move || kind.get_untracked() == "front">"Paper card, front"</option>
                            <option value="back" selected=move || kind.get_untracked() == "back">"Paper card, back"</option>
                            <option value="digital" selected=move || kind.get_untracked() == "digital">"Electronic card"</option>
                        </select></label>
                </div>
                {move || { let save = save.clone(); station.state.get().data.filter(|s| !s.all_contacts.is_empty()).map(|s| view! {
                    <fieldset><legend class="ss-label">"Contact it belongs to"</legend>
                        <label class="qsl-field"><span class="ss-label">"Day their card arrived (today if empty)"</span><input class="ss-input" type="date" on:change=move |e| rcvd.set(value_of(&e)) /></label>
                        <div class="qsl-choices">{s.all_contacts.iter().take(20).map(|c| { let cid = c.id; let on = contact == Some(cid); let save = save.clone(); view! {
                            <button type="button" class="ss-btn" aria-pressed=on.to_string() class:ss-btn-primary=on on:click=move |_| save(json!({ "qsoId": cid, "rcvdAt": rcvd.get_untracked() }), false)>{contact_line(c)}</button> } }).collect_view()}</div>
                    </fieldset> }) }}
                <label class="qsl-field"><span class="ss-label">"Note"</span><input class="ss-input" maxlength="300" prop:value=move || note.get() on:input=move |e| note.set(value_of(&e)) on:change={ let id = f.id.clone(); move |e| { let (id, words) = (id.clone(), value_of(&e)); spawn_local(async move { if let Err(e) = qsl_desk::put_(&format!("file/{id}"), &json!({ "note": words })).await { say(e.message, Tone::Bad); } else { pg.changed(); } }); } } /></label>
                <div class="qsl-actions">
                    {(!pdf).then(|| view! { <a class="ss-btn" href=gone.url.clone() target="_blank" rel="noreferrer">"Open the original"</a> })}
                    <button type="button" class="ss-btn ss-btn-delete" on:click=move |_| spawn_local(remove(gone.clone(), pg, close))>"Delete"</button>
                </div>
            })}
        </dialog>
    }
}

#[component]
fn Tile(f: File, open: RwSignal<Option<File>>) -> impl IntoView {
    let pg = page();
    let shown = f.clone();
    let pdf = f.mime == "application/pdf";
    let label = format!(
        "{} {}",
        if f.call.is_empty() {
            "Unmatched"
        } else {
            &f.call
        },
        kind_name(&f)
    );
    let (id, cands) = (f.id.clone(), f.candidates.clone());
    let src = format!(
        "{}?v={}{}",
        f.thumb_url,
        f.rotate,
        f.crop
            .as_ref()
            .map(|c| format!("-{}-{}-{}-{}", c.x, c.y, c.w, c.h))
            .unwrap_or_default()
    );
    view! { <li class="qsl-tile">
        <button type="button" class="qsl-thumb" aria-label=format!("Open {label}") on:click=move |_| open.set(Some(shown.clone()))>
            {if pdf { view! { <span class="qsl-pdf">"PDF"</span> }.into_any() } else { view! { <img src=src alt="" loading="lazy" /> }.into_any() }}
        </button>
        <div class="qsl-line"><span class="m">{if f.call.is_empty() { "No station".to_string() } else { f.call.clone() }}</span><span class="ss-tag" class:ss-warn=f.kind == "unsorted">{kind_name(&f)}</span></div>
        <div class="ss-muted qsl-small">{f.contact.as_ref().map(contact_line)}</div>
        {(f.kind == "unsorted").then(|| { let id = f.id.clone(); view! { <div class="qsl-choices">
            {[("front", "Paper front"), ("back", "Paper back"), ("digital", "Electronic")].into_iter().map(|(k, label)| { let id = id.clone(); view! {
                <button type="button" class="ss-btn" on:click=move |_| { let id = id.clone(); spawn_local(async move {
                    match qsl_desk::put_(&format!("file/{id}"), &json!({ "kind": k })).await {
                        Ok(v) => { say(if v["received"] == true { "Sorted. Their card is marked received." } else { "Sorted." }, Tone::Ok); pg.changed(); }
                        Err(e) => say(e.message, Tone::Bad),
                    } }); }>{label}</button> } }).collect_view()}
        </div> } })}
        {(f.qso_id.is_none() && !f.legacy).then(|| view! { <div class="qsl-choices">
            {if cands.is_empty() { view! { <span class="ss-tag ss-warn">"Choose the station"</span> }.into_any() } else { cands.into_iter().take(4).map(|c| { let id = id.clone(); view! {
                <button type="button" class="ss-btn" on:click=move |_| { let id = id.clone(); let cid = c.id; spawn_local(async move {
                    match qsl_desk::put_(&format!("file/{id}"), &json!({ "qsoId": cid })).await { Ok(_) => { say("Matched.", Tone::Ok); pg.changed(); } Err(e) => say(e.message, Tone::Bad) } }); }>"Match "{contact_line(&c)}</button> } }).collect_view().into_any() }}
        </div> })}
    </li> }
}

#[component]
pub fn CardsTab() -> impl IntoView {
    let pg = page();
    let q = RwSignal::new(String::new());
    let kind = RwSignal::new(String::new());
    let state = RwSignal::new(String::new());
    let year = RwSignal::new(String::new());
    let load = use_load(move || {
        pg.tick.track();
        let path = format!(
            "files{}",
            crate::api::query(&[
                ("q", q.get()),
                ("kind", kind.get()),
                ("state", state.get()),
                ("year", year.get()),
            ])
        );
        async move { qsl_desk::get_::<Files>(&path).await }
    });
    let open = RwSignal::new(None::<File>);
    let shown = RwSignal::new(60usize);
    let states = [
        "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA",
        "KS", "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ",
        "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT",
        "VA", "WA", "WV", "WI", "WY",
    ];
    let this_year: i32 = utc_iso()
        .chars()
        .take(4)
        .collect::<String>()
        .parse()
        .unwrap_or(2026);
    view! {
        <Add />
        <section class="ss-panel qsl-panel" aria-label="Gallery">
            <div class="qsl-filters">
                <label class="qsl-field qsl-grow"><span class="ss-label">"Search"</span>
                    <input class="ss-input" type="search" placeholder="Call or country" on:input=move |e| q.set(value_of(&e)) /></label>
                <label class="qsl-field"><span class="ss-label">"Kind"</span>
                    <select class="ss-input" on:change=move |e| kind.set(value_of(&e))><option value="">"All"</option><option value="paper">"Paper"</option><option value="digital">"Electronic"</option><option value="unmatched">"Not matched"</option></select></label>
                <label class="qsl-field"><span class="ss-label">"State"</span>
                    <select class="ss-input" on:change=move |e| state.set(value_of(&e))><option value="">"Any"</option>{states.into_iter().map(|s| view! { <option value=s>{s}</option> }).collect_view()}</select></label>
                <label class="qsl-field"><span class="ss-label">"Year"</span>
                    <select class="ss-input" on:change=move |e| year.set(value_of(&e))><option value="">"Any"</option>{(0..15).map(|i| { let y = (this_year - i).to_string(); view! { <option value=y.clone()>{y.clone()}</option> } }).collect_view()}</select></label>
            </div>
            {render(load, move |d| {
                let n = d.files.len();
                let deleted = d.deleted.clone();
                let files = d.files.clone();
                view! {
                    {(n == 0).then(|| view! { <div class="ss-empty">{if d.total == 0 { "No pictures yet. Add scans of the cards you receive, and pictures of electronic ones." } else { "Nothing matches." }}</div> })}
                    <ul class="qsl-grid">{move || files.iter().take(shown.get()).cloned().map(|f| view! { <Tile f=f open=open /> }).collect_view()}</ul>
                    {move || (shown.get() < n).then(|| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 120)>"Show more"</button> })}
                    {(!deleted.is_empty()).then(|| view! { <details class="qsl-adjust"><summary>"Deleted in the last 30 days ("{deleted.len()}")"</summary>
                        <ul class="qsl-list">{deleted.into_iter().map(|f| { let id = f.id.clone(); view! { <li class="qsl-row"><span class="m">{f.call.clone()}</span><span>{kind_name(&f)}" "{f.name.clone()}</span>
                            <button type="button" class="ss-btn" on:click=move |_| { let id = id.clone(); spawn_local(async move { match qsl_desk::post_(&format!("file/{id}/restore"), &json!({})).await { Ok(_) => pg.changed(), Err(e) => say(e.message, Tone::Bad) } }); }>"Bring back"</button></li> } }).collect_view()}</ul></details> })}
                }.into_any()
            })}
        </section>
        {move || open.get().map(|f| view! { <Viewer f=f open=open /> })}
    }
}
