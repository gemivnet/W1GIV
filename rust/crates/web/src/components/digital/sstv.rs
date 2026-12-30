//! The SSTV tab of the Digital page: Switch to SSTV (WSJT-X held, the band's SSTV frequency in USB data), the picture
//! coming in, received and sent pictures with Reply and Log, a card over a photo to send, and listening to the ISS
//! (web/src/components/digital/Sstv.tsx). Nothing changes on the radio until a button here is pressed; a picture goes
//! out only on Send.
//!
//! Requests that move or key the radio, and when (all as in React):
//!   - "Switch to SSTV" POST /api/sstv/on {band}: enabled unless a request is running or the radio is held by
//!     something else (`s.held`) (Sstv.tsx:151). The band buttons while SSTV is on POST the same, disabled for the
//!     band already on (:139).
//!   - "Back to FT8" POST /api/sstv/off, while SSTV is on, no request running (:142).
//!   - "Send" POST /api/sstv/send: only after the question "Send this <mode> picture?", enabled only while SSTV is on,
//!     the station app is online and can play, the radio's frequency is not refused, and no request is running
//!     (:258-266, 296). "Stop" POST /api/sstv/stop while a picture is going out (:289).
//!   - "Listen to the ISS" POST /api/sstv/iss {hz}: enabled with a next pass known, no request running, nothing being
//!     sent (:329); "Stop" POST /api/sstv/iss/stop (:322). Tunes at the pass only, receive only.
//!   - Log (a received picture) POST /api/logentry and /api/sstv/images/{id}/qso, with a valid call that is not ours
//!     (:93-101); photos POST/DELETE /api/sstv/photos (:241-247), delete after a question.
use crate::{
    api::{ApiResult, logentry, sstv::*},
    app::{app, live_station},
    components::digital::logic::num,
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use std::future::Future;
use wasm_bindgen::{Clamped, JsCast};

fn mhz(hz: f64) -> String {
    format!("{:.3}", hz / 1e6)
}
const SM: &str = "height: 26px; padding: 0 9px; font-size: 12px";
fn hhmm(iso: &str) -> String {
    iso_string(js_sys::Date::parse(iso))
        .chars()
        .skip(11)
        .take(5)
        .collect()
}
fn err_text(e: &crate::api::ApiError) -> String {
    if e.status == 0 {
        "Could not reach the server, so nothing was sent.".into()
    } else {
        e.message.clone()
    }
}

/// The SSTV state, every 2 s while the page is visible (1 s while a picture comes in or goes out).
pub fn use_sstv() -> (RwSignal<Option<SstvState>>, Callback<()>) {
    let s: RwSignal<Option<SstvState>> = RwSignal::new(None);
    let load = Callback::new(move |_| {
        spawn_local(async move {
            if let Ok(x) = state().await {
                s.try_set(Some(x));
            }
        });
    });
    load.run(());
    let at = StoredValue::new(now_ms());
    every(1000, move || {
        let busy = s.get_untracked().is_some_and(|s| {
            s.live.is_some()
                || s.send
                    .as_ref()
                    .is_some_and(|x| x.state == "playing" || x.state == "queued")
        });
        if doc().visibility_state() == web_sys::VisibilityState::Visible
            && now_ms() - at.get_value() >= if busy { 950.0 } else { 1950.0 }
        {
            at.set_value(now_ms());
            load.run(());
        }
    });
    (s, load)
}

/// On the FT8 tab: SSTV is on, so WSJT-X is held.
#[component]
pub fn SstvOnBanner(on_open: Callback<()>) -> impl IntoView {
    let (s, _) = use_sstv();
    view! {
        {move || s.get().and_then(|s| s.on).map(|on| view! {
            <section class="ss-panel" role="status" aria-label="SSTV is on" style="padding: 10px 14px; display: flex; align-items: center; gap: 10px; font-size: 13px">
                <span><b>"SSTV is on"</b>{format!(" ({}, {} MHz): WSJT-X will not transmit until you go back to FT8.", on.band.to_lowercase(), mhz(on.freq))}</span>
                <div style="flex: 1"></div>
                <button type="button" class="ss-btn" on:click=move |_| on_open.run(())>"Open SSTV"</button>
            </section> })}
    }
}

#[derive(Clone, Copy)]
struct Runner {
    busy: RwSignal<String>,
    reload: Callback<()>,
}
impl Runner {
    fn run<T: 'static>(
        self,
        what: &'static str,
        fut: impl Future<Output = ApiResult<T>> + 'static,
        ok: Option<String>,
    ) {
        self.busy.sset(what.into());
        spawn_local(async move {
            match fut.await {
                Ok(_) => {
                    if let Some(o) = ok {
                        say(o, Tone::Ok);
                    }
                }
                Err(e) => say(err_text(&e), Tone::Warn),
            }
            self.busy.sset(String::new());
            self.reload.srun(());
        });
    }
}

#[derive(Clone, Copy, PartialEq)]
struct My {
    call: Memo<String>,
    grid: Memo<String>,
}

#[component]
pub fn SstvTab(#[prop(into)] narrow: Signal<bool>) -> impl IntoView {
    let (s_opt, reload) = use_sstv();
    let a = app();
    let me = Memo::new(move |_| live_station(&a.stations.get(), &local_today()));
    let my = My {
        call: Memo::new(move |_| me.get().map(|m| m.callsign).unwrap_or_default()),
        grid: Memo::new(move |_| me.get().map(|m| m.grid).unwrap_or_default()),
    };
    let runner = Runner {
        busy: RwSignal::new(String::new()),
        reload,
    };
    // the gallery, reloaded when a picture lands or one is sent
    let dir = RwSignal::new("all".to_string());
    let images: RwSignal<Vec<SstvImage>> = RwSignal::new(vec![]);
    let load_images = Callback::new(move |_| {
        let d = dir.get_untracked();
        spawn_local(async move {
            if let Ok(x) =
                crate::api::sstv::images(if d == "all" { None } else { Some(d.as_str()) }).await
            {
                images.try_set(x);
            }
        });
    });
    Effect::new(move |_| {
        dir.track();
        s_opt.get().map(|s| (s.last, s.send.map(|x| x.state)));
        load_images.run(());
    });
    // the card being made
    let kind = RwSignal::new("cq".to_string());
    let to = RwSignal::new(String::new());
    let rst = RwSignal::new("595".to_string());
    let mode = RwSignal::new("S1".to_string());
    let photo: RwSignal<Option<i64>> = RwSignal::new(None);
    let lines: RwSignal<[String; 3]> = RwSignal::new([String::new(), String::new(), String::new()]);
    Effect::new(move |_| {
        lines.set(card_lines(
            &kind.get(),
            &my.call.get(),
            &my.grid.get(),
            &to.get(),
            &rst.get(),
        ))
    });
    let reply_to = Callback::new(move |im: SstvImage| {
        kind.set("reply".into());
        to.set(im.call.clone().unwrap_or_default());
        mode.set(reply_mode(
            &im.mode,
            &s_opt.get_untracked().map(|s| s.modes).unwrap_or_default(),
        ));
        if let Some(e) = doc().get_element_by_id("sstv-card") {
            let o = web_sys::ScrollIntoViewOptions::new();
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            o.set_block(web_sys::ScrollLogicalPosition::Start);
            e.scroll_into_view_with_scroll_into_view_options(&o);
        }
    });
    let ready = Memo::new(move |_| s_opt.get().is_some());
    let s = Memo::new(move |_| s_opt.get().unwrap_or_default());
    let sending = Memo::new(move |_| {
        s.get()
            .send
            .filter(|x| x.state == "queued" || x.state == "playing")
    });
    let iss_busy = Memo::new(move |_| {
        s.get()
            .iss
            .track
            .is_some_and(|t| t.status == "waiting" || t.status == "tracking")
    });
    view! {
        {move || if !ready.get() { view! { <section class="ss-panel" style="padding: 16px; font-size: 13px">"Loading SSTV."</section> }.into_any() } else { view! {
            <div class="dg-cols">
                <div class="dg-main" style="gap: 16px">
                    <SwitchCard s=s runner=runner />
                    <LiveCard s=s />
                    <section class="ss-panel" aria-label="Pictures" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
                        <div style="display: flex; align-items: center; gap: 10px">
                            <h2 style="margin: 0">"Pictures"</h2>
                            <div style="flex: 1"></div>
                            <Seg label="Which pictures" value=dir options=pairs(&[("all", "All"), ("rx", "Received"), ("tx", "Sent")]) on_change=Callback::new(move |v| dir.set(v)) />
                        </div>
                        {move || if images.get().is_empty() {
                            view! { <p style="margin: 0; font-size: 13px; color: var(--muted)">"No pictures yet. They appear here as they come in, and every one is kept."</p> }.into_any()
                        } else {
                            view! { <div style=move || format!("display: grid; grid-template-columns: repeat(auto-fill, minmax({}px, 1fr)); gap: 12px", if narrow.get() { 150 } else { 220 })>
                                <For each=move || images.get() key=|im| im.id children=move |im| view! { <Thumb im=im my_call=my.call reply=reply_to logged=load_images /> } />
                            </div> }.into_any()
                        }}
                    </section>
                </div>
                <div class="dg-side">
                    <CardMaker s=s kind=kind to=to rst=rst mode=mode photo=photo lines=lines sending=sending runner=runner />
                    <IssCard s=s runner=runner iss_busy=iss_busy />
                </div>
            </div> }.into_any() }}
    }
}

#[component]
fn SwitchCard(s: Memo<SstvState>, runner: Runner) -> impl IntoView {
    let band = RwSignal::new({
        let st = s.get_untracked();
        match st.rig.as_ref().and_then(|r| r.band.clone()) {
            Some(b) if st.bands.iter().any(|x| x.band == b) => b,
            _ => "20M".to_string(),
        }
    });
    let busy = runner.busy;
    let pick = Memo::new(move |_| s.get().bands.into_iter().find(|b| b.band == band.get()));
    view! {
        <section class="ss-panel" aria-label="SSTV" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                <h2 style="margin: 0">"SSTV"</h2>
                <span class=move || if s.get().on.is_some() { "ss-tag ss-good" } else { "ss-tag" }>{move || match s.get().on { Some(on) => format!("On, {} {} MHz", on.band.to_lowercase(), mhz(on.freq)), None => "Off: the radio is with WSJT-X".to_string() }}</span>
                <span class=move || { let s = s.get(); if s.station.online { if s.listening && !s.station.audio { "ss-tag ss-warn" } else { "ss-tag" } } else { "ss-tag ss-warn" } }>
                    {move || { let s = s.get(); if !s.station.online { "Station app not connected" } else if s.listening { if s.station.audio { "Hearing the radio" } else { "No receive audio yet" } } else { "Station app connected" } }}
                </span>
                {move || s.get().rig.map(|r| view! { <span class="ss-tag">{format!("Radio: {} MHz {}", mhz(r.freq), r.mode.clone().unwrap_or_default())}</span> })}
            </div>
            {move || s.get().station.error.map(|e| view! { <p role="alert" style="margin: 0; font-size: 13px; color: var(--bad-ink)">{format!("Station app: {e}")}</p> })}
            {move || s.get().notice.map(|n| view! { <p role="alert" style="margin: 0; font-size: 13px; color: var(--bad-ink)">{n}</p> })}
            {move || match s.get().on {
                Some(on) => view! {
                    <p style="margin: 0; font-size: 13px">{format!("Listening on {} MHz USB. WSJT-X is held: it will not transmit until you go back.{}", mhz(on.freq), on.back.as_ref().map(|b| format!(" Back to FT8 returns the radio to {} MHz {}.", mhz(b.freq), b.mode)).unwrap_or_default())}</p>
                    <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                        <span style="font-size: 13px">"Another band:"</span>
                        {s.get().bands.into_iter().map(|b| { let (cur, name, freq) = (b.band == on.band, b.band.clone(), b.freq); view! {
                            <button type="button" class=if cur { "ss-btn ss-btn-primary" } else { "ss-btn" } disabled=move || !busy.get().is_empty() || cur title=b.refused.clone().unwrap_or(format!("{} MHz", mhz(b.freq)))
                                on:click=move |_| { let n2 = name.clone(); runner.run("band", async move { crate::api::sstv::on(Some(&n2)).await }, Some(format!("SSTV on {}, {} MHz.", name.to_lowercase(), mhz(freq)))); }>{b.band.to_lowercase()}</button> } }).collect_view()}
                        <div style="flex: 1"></div>
                        <button type="button" class="ss-btn" disabled=move || !busy.get().is_empty() on:click=move |_| runner.run("off", crate::api::sstv::off(), Some("Back to FT8: the radio and WSJT-X are as they were.".into()))>"Back to FT8"</button>
                    </div> }.into_any(),
                None => view! {
                    <p style="margin: 0; font-size: 13px">"Switching stops WSJT-X from transmitting and tunes the band's SSTV frequency in USB data. Back to FT8 puts everything back."</p>
                    <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
                        <Seg label="SSTV band" value=band options={s.get().bands.iter().map(|b| (b.band.clone(), format!("{} {}", b.band.to_lowercase(), mhz(b.freq)))).collect::<Vec<_>>()} on_change=Callback::new(move |v| band.set(v)) />
                        <button type="button" class="ss-btn ss-btn-primary" disabled=move || !busy.get().is_empty() || s.get().held.is_some() on:click=move |_| { let b = band.get_untracked(); let b2 = b.clone(); runner.run("on", async move { crate::api::sstv::on(Some(&b2)).await }, Some(format!("SSTV on {}. WSJT-X is held.", b.to_lowercase()))); }>"Switch to SSTV"</button>
                    </div>
                    {s.get().held.map(|h| view! { <p style="margin: 0; font-size: 13px">{format!("The radio is busy with {h}.")}</p> })}
                    {move || pick.get().and_then(|p| p.refused.map(|r| view! { <p style="margin: 0; font-size: 13px; color: var(--warn-ink)">{format!("Receive only on {} MHz: {r}.", mhz(p.freq))}</p> }))}
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn LiveCard(s: Memo<SstvState>) -> impl IntoView {
    view! {
        {move || { let st = s.get(); let p = st.live.clone(); (st.listening || p.is_some()).then(|| view! {
            <section class="ss-panel" aria-label="Coming in" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
                <div style="display: flex; align-items: center; gap: 10px">
                    <h2 style="margin: 0">"Coming in"</h2>
                    {p.as_ref().map(|p| view! { <span class="ss-tag ss-info">{format!("{}, line {} of {}{}", p.name, p.lines, p.height, if p.shift.abs() >= 20.0 { format!(", {}{} Hz off", if p.shift > 0.0 { "+" } else { "" }, num(p.shift)) } else { String::new() })}</span> })}
                </div>
                {match p {
                    Some(p) => view! { <img src=format!("/api/sstv/live.png?l={}", p.lines) alt=format!("{} picture coming in", p.name) width=p.width.to_string() height=p.height.to_string() style="width: 100%; max-width: 640px; height: auto; image-rendering: pixelated; background: #111; border-radius: 6px" /> }.into_any(),
                    None => view! { <p style="margin: 0; font-size: 13px; color: var(--muted)">"Waiting for a picture. Each one starts with its mode's VIS header; partial pictures are kept too."</p> }.into_any(),
                }}
            </section> }) }}
    }
}

fn valid_call(s: &str) -> bool {
    let t = s.trim();
    t.chars().count() >= 3 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
}

#[component]
fn Thumb(
    im: SstvImage,
    #[prop(into)] my_call: Signal<String>,
    reply: Callback<SstvImage>,
    logged: Callback<()>,
) -> impl IntoView {
    let logging = RwSignal::new(false);
    let call = RwSignal::new(im.call.clone().unwrap_or_default());
    let sent = RwSignal::new("595".to_string());
    let rcvd = RwSignal::new("595".to_string());
    let im2 = im.clone();
    let log = move || {
        let im = im2.clone();
        let (c, s, r) = (
            call.get_untracked().trim().to_uppercase(),
            sent.get_untracked(),
            rcvd.get_untracked(),
        );
        spawn_local(async move {
            let mut e = json!({ "call": c, "when": im.at.chars().take(19).collect::<String>(), "mode": "SSTV", "rstSent": s, "rstRcvd": r, "comment": format!("SSTV {}", im.name) });
            match im.freq.filter(|f| *f != 0.0) {
                Some(f) => e["freq"] = json!(format!("{:.6}", f / 1e6)),
                None => e["band"] = json!(""),
            }
            let res = async {
                let a = logentry::add_entry(&e).await?;
                link_qso(im.id, a.id).await?;
                Ok::<_, crate::api::ApiError>(a)
            }
            .await;
            match res {
                Ok(a) => {
                    say(
                        format!("Logged {}, {} SSTV.", a.qso.call, a.qso.band.to_lowercase()),
                        Tone::Ok,
                    );
                    logging.sset(false);
                    logged.srun(());
                }
                Err(e) => say(err_text(&e), Tone::Warn),
            }
        });
    };
    let who = if im.dir == "rx" {
        im.call.clone().unwrap_or("Call not sent".into())
    } else if let Some(t) = &im.to {
        format!("To {t}")
    } else {
        "Sent".into()
    };
    let rx = im.dir == "rx";
    let imc = im.clone();
    view! {
        <figure style="margin: 0; display: flex; flex-direction: column; gap: 4px">
            <a href=image_url(im.id) target="_blank" rel="noreferrer"><img src=image_url(im.id) alt=format!("{} {} {} UTC", im.name, if rx { "received" } else { "sent" }, hhmm(&im.at)) loading="lazy"
                style=format!("width: 100%; aspect-ratio: {} / {}; object-fit: contain; object-position: top; background: #111; border-radius: 6px", im.width, im.height) /></a>
            <figcaption style="font-size: 12px; display: flex; flex-direction: column; gap: 4px">
                <span><b>{who}</b>{format!(" · {} · {} UTC{}", im.name, hhmm(&im.at), im.freq.filter(|f| *f != 0.0).map(|f| format!(" · {}", mhz(f))).unwrap_or_default())}</span>
                <span style="display: flex; gap: 6px; flex-wrap: wrap; align-items: center">
                    {im.partial.then(|| view! { <span class="ss-tag ss-warn">{format!("Partial, {} lines", im.lines)}</span> })}
                    {(im.dir == "tx").then(|| im.state.clone().filter(|s| s != "done").map(|s| view! { <span class=if s == "error" { "ss-tag ss-bad" } else { "ss-tag ss-warn" }>{match s.as_str() { "stopped" => "Stopped".to_string(), "error" => "Did not go out".to_string(), o => o.to_string() }}</span> })).flatten()}
                    {match im.qso_id.filter(|q| *q != 0) {
                        Some(q) => view! { <A to=format!("/qso/{q}") class="ss-tag ss-good">"Logged"</A> }.into_any(),
                        None if rx => view! { {move || (!logging.get()).then(|| view! { <button type="button" class="ss-btn" style=SM on:click=move |_| logging.set(true)>"Log"</button> })} }.into_any(),
                        None => ().into_any(),
                    }}
                    {rx.then(|| view! { <button type="button" class="ss-btn" style=SM on:click=move |_| reply.run(imc.clone())>"Reply"</button> })}
                </span>
                {move || logging.get().then(|| { let log = log.clone(); view! {
                    <span style="display: flex; gap: 6px; flex-wrap: wrap; align-items: center">
                        <input class="ss-input" aria-label="Their call" placeholder="Call" prop:value=move || call.get() on:input=move |e| call.set(value_of(&e)) style="width: 90px; height: 28px" />
                        <input class="ss-input" aria-label="Report sent" title="Report sent" prop:value=move || sent.get() on:input=move |e| sent.set(value_of(&e)) style="width: 52px; height: 28px" />
                        <input class="ss-input" aria-label="Report received" title="Report received" prop:value=move || rcvd.get() on:input=move |e| rcvd.set(value_of(&e)) style="width: 52px; height: 28px" />
                        <button type="button" class="ss-btn ss-btn-primary" style=SM disabled=move || !valid_call(&call.get()) || call.get().trim().to_uppercase() == my_call.get() on:click=move |_| log()>"Log"</button>
                        <button type="button" class="ss-btn" style=SM on:click=move |_| logging.set(false)>"Cancel"</button>
                    </span> } })}
            </figcaption>
        </figure>
    }
}

/// The card: the photo filling the frame (cropped to fit), or a plain background, and three lines of text.
fn draw(
    c: &web_sys::HtmlCanvasElement,
    w: f64,
    h: f64,
    img: Option<&web_sys::HtmlImageElement>,
    lines: &[String; 3],
) {
    let Some(g) = c
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|g| g.dyn_into::<web_sys::CanvasRenderingContext2d>().ok())
    else {
        return;
    };
    match img {
        Some(img) => {
            let (nw, nh) = (img.natural_width() as f64, img.natural_height() as f64);
            if nw == 0.0 || nh == 0.0 {
                return;
            }
            let k = (w / nw).max(h / nh);
            let (iw, ih) = (nw * k, nh * k);
            let _ = g.draw_image_with_html_image_element_and_dw_and_dh(
                img,
                (w - iw) / 2.0,
                (h - ih) / 2.0,
                iw,
                ih,
            );
        }
        None => {
            let gr = g.create_linear_gradient(0.0, 0.0, w, h);
            let _ = gr.add_color_stop(0.0, "#1B3A6B");
            let _ = gr.add_color_stop(1.0, "#0E6E5C");
            g.set_fill_style_canvas_gradient(&gr);
            g.fill_rect(0.0, 0.0, w, h);
        }
    }
    let shown: Vec<&str> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if shown.is_empty() {
        return;
    }
    // a band behind the text keeps it readable over any photo; big letters survive a noisy path
    let size = (h / 7.0).round();
    let gap = (size * 0.25).round();
    let band_h = shown.len() as f64 * size + (shown.len() as f64 + 1.0) * gap;
    g.set_fill_style_str("rgba(0,0,0,0.55)");
    g.fill_rect(0.0, h - band_h, w, band_h);
    g.set_fill_style_str("#FFFFFF");
    g.set_text_align("center");
    g.set_text_baseline("top");
    for (i, l) in shown.iter().enumerate() {
        let mut fs = if i == 0 { size } else { (size * 0.8).round() };
        g.set_font(&format!("bold {fs}px system-ui, sans-serif"));
        while fs > 8.0 && g.measure_text(l).map(|m| m.width()).unwrap_or(0.0) > w * 0.94 {
            fs -= 1.0;
            g.set_font(&format!("bold {fs}px system-ui, sans-serif"));
        }
        let _ = g.fill_text(l, w / 2.0, h - band_h + gap + i as f64 * (size + gap));
    }
}

#[component]
fn CardMaker(
    s: Memo<SstvState>,
    kind: RwSignal<String>,
    to: RwSignal<String>,
    rst: RwSignal<String>,
    mode: RwSignal<String>,
    photo: RwSignal<Option<i64>>,
    lines: RwSignal<[String; 3]>,
    sending: Memo<Option<SstvSend>>,
    runner: Runner,
) -> impl IntoView {
    let busy = runner.busy;
    let m = Memo::new(move |_| {
        let st = s.get();
        st.modes
            .iter()
            .find(|x| x.id == mode.get())
            .or_else(|| st.modes.iter().find(|x| x.id == "S1"))
            .cloned()
            .unwrap_or(SstvMode {
                id: "S1".into(),
                name: "Scottie 1".into(),
                width: 320,
                height: 256,
                seconds: 110.0,
                send: true,
            })
    });
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let photos: RwSignal<Vec<SstvPhoto>> = RwSignal::new(vec![]);
    let img: RwSignal<Option<web_sys::HtmlImageElement>, LocalStorage> = RwSignal::new_local(None);
    let load_photos = Callback::new(move |_| {
        spawn_local(async move {
            if let Ok(p) = crate::api::sstv::photos().await {
                photos.try_set(p);
            }
        });
    });
    load_photos.run(());
    Effect::new(move |_| match photo.get() {
        None => img.set(None),
        Some(id) => {
            let i = web_sys::HtmlImageElement::new().unwrap();
            let i2 = i.clone();
            let cb = wasm_bindgen::closure::Closure::<dyn Fn()>::new(move || {
                img.try_set(Some(i2.clone()));
            });
            i.set_onload(Some(cb.as_ref().unchecked_ref()));
            cb.forget();
            i.set_src(&photo_url(id));
        }
    });
    Effect::new(move |_| {
        let m = m.get();
        let im = img.get();
        let l = lines.get();
        if let Some(c) = canvas.get() {
            draw(&c, m.width as f64, m.height as f64, im.as_ref(), &l);
        }
    });
    let upload = move |f: Option<web_sys::File>| {
        let Some(f) = f else { return };
        spawn_local(async move {
            let buf = wasm_bindgen_futures::JsFuture::from(f.array_buffer())
                .await
                .ok()
                .and_then(|b| b.dyn_into::<js_sys::ArrayBuffer>().ok());
            let Some(buf) = buf else { return };
            match add_photo(&f.name(), &f.type_(), &buf).await {
                Ok(r) => {
                    load_photos.srun(());
                    photo.sset(Some(r.id));
                }
                Err(e) => say(err_text(&e), Tone::Warn),
            }
        });
    };
    let send = move || {
        let Some(c) = canvas.get_untracked() else {
            return;
        };
        let st = s.get_untracked();
        let Some(on) = st.on.clone() else { return };
        let m = m.get_untracked();
        let freq = st.rig.as_ref().map(|r| r.freq).unwrap_or(on.freq);
        let (k, t) = (kind.get_untracked(), to.get_untracked());
        spawn_local(async move {
            let ok = confirm(ask_body(&format!("Send this {} picture?", m.name), &format!("It keys the radio on {} MHz for about {} seconds, at the power the radio is set to, the same as FT8. Stop or Halt ends it at once.", mhz(freq), num(m.seconds + 3.0)), "Send", false)).await;
            if !ok {
                return;
            }
            let Some(g) = c
                .get_context("2d")
                .ok()
                .flatten()
                .and_then(|g| g.dyn_into::<web_sys::CanvasRenderingContext2d>().ok())
            else {
                return;
            };
            let Ok(d) = g.get_image_data(0.0, 0.0, m.width as f64, m.height as f64) else {
                return;
            };
            let d: Clamped<Vec<u8>> = d.data();
            let mut bin = String::with_capacity(d.len() / 4 * 3);
            for px in d.chunks(4) {
                bin.push(px[0] as char);
                bin.push(px[1] as char);
                bin.push(px[2] as char);
            }
            let b64 = win().btoa(&bin).unwrap_or_default();
            let to = (!t.trim().is_empty()).then(|| t.trim().to_string());
            let (mid, mw, mh) = (m.id.clone(), m.width, m.height);
            runner.run(
                "send",
                async move { crate::api::sstv::send(&mid, mw, mh, &b64, &k, to.as_deref()).await },
                Some(format!("Sending {}.", m.name)),
            );
        });
    };
    let why = Memo::new(move |_| {
        let st = s.get();
        let refused = st.rig.as_ref().and_then(|r| r.refused.clone());
        if st.on.is_none() {
            Some("Switch to SSTV first.".to_string())
        } else if !st.station.online {
            Some("The station app is not connected.".into())
        } else if !st.station.can_play {
            Some("The station app updates itself to send SSTV once the station is idle.".into())
        } else {
            refused.map(|r| format!("Not here: {r}."))
        }
    });
    view! {
        <section id="sstv-card" class="ss-panel" aria-label="Send a picture" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <h2 style="margin: 0">"Send a picture"</h2>
            <Seg label="Card" value=kind options=pairs(&[("cq", "CQ"), ("reply", "Reply"), ("73", "73"), ("photo", "Photo")]) on_change=Callback::new(move |v| kind.set(v)) />
            <canvas node_ref=canvas width=move || m.get().width.to_string() height=move || m.get().height.to_string() aria-label="The picture to send" style="width: 100%; height: auto; border-radius: 6px; background: #111"></canvas>
            {move || { let k = kind.get(); (k == "reply" || k == "73").then(|| view! {
                <label style="display: flex; gap: 8px; align-items: center; font-size: 13px">"To "<input class="ss-input" prop:value=move || to.get() on:input=move |e| to.set(value_of(&e)) placeholder="Their call" style="width: 110px" />
                    {(k == "reply").then(|| view! { "Report "<input class="ss-input" prop:value=move || rst.get() on:input=move |e| rst.set(value_of(&e)) style="width: 60px" /> })}</label> }) }}
            {(0..3).map(|i| view! { <input class="ss-input" aria-label=format!("Line {}", i + 1) prop:value=move || lines.get()[i].clone() placeholder=format!("Line {}", i + 1) on:input=move |e| { let v = value_of(&e); lines.update(|l| l[i] = v); } /> }).collect_view()}
            <div style="display: flex; gap: 6px; flex-wrap: wrap; align-items: center">
                <button type="button" class=move || if photo.get().is_none() { "ss-btn ss-btn-primary" } else { "ss-btn" } style=SM on:click=move |_| photo.set(None)>"Plain"</button>
                {move || photos.get().into_iter().map(|ph| { let id = ph.id; let name = ph.name.clone(); let name2 = ph.name.clone(); view! {
                    <span style="position: relative">
                        <img src=photo_url(id) alt=ph.name.clone() title=ph.name.clone() on:click=move |_| photo.set(Some(id)) style=move || format!("width: 48px; height: 38px; object-fit: cover; border-radius: 4px; cursor: pointer; outline: {}", if photo.get() == Some(id) { "2px solid var(--accent-ink)" } else { "none" }) />
                        {move || (photo.get() == Some(id)).then(|| { let n = name.clone(); let n2 = name2.clone(); view! { <button type="button" class="ss-btn" aria-label=format!("Delete {n}") style="position: absolute; top: -8px; right: -8px; height: 20px; padding: 0 6px; font-size: 11px"
                            on:click=move |_| { let n = n2.clone(); spawn_local(async move { if confirm(Ask { title: format!("Delete {n}?"), body: None, action: Some("Delete".into()), danger: true }).await { match delete_photo(id).await { Ok(_) => { photo.sset(None); load_photos.srun(()); } Err(e) => say(err_text(&e), Tone::Warn) } } }); }>"x"</button> } })}
                    </span> } }).collect_view()}
                <label class="ss-btn" style=format!("{SM}; cursor: pointer")>"Add photo"<input type="file" accept="image/jpeg,image/png,image/webp,image/gif" hidden on:change=move |e| { let i: web_sys::HtmlInputElement = e.target().unwrap().unchecked_into(); let f = i.files().and_then(|l| l.get(0)); upload(f); i.set_value(""); } /></label>
            </div>
            <label style="display: flex; gap: 8px; align-items: center; font-size: 13px">"Mode"
                <select class="ss-input flt" on:change=move |e| mode.set(value_of(&e))>
                    {move || s.get().modes.into_iter().filter(|x| x.send).map(|x| { let sel = x.id == m.get().id; view! { <option value=x.id.clone() selected=sel>{format!("{}, {} s, {}x{}", x.name, num(x.seconds), x.width, x.height)}</option> } }).collect_view()}
                </select>
            </label>
            {move || match sending.get() {
                Some(sd) => view! {
                    <div style="display: flex; flex-direction: column; gap: 6px">
                        <progress max=num(sd.seconds) value=num(sd.elapsed_s) style="width: 100%"></progress>
                        <div style="display: flex; align-items: center; gap: 8px; font-size: 13px">
                            <span>{if sd.state == "queued" { "Handing it to the station app".to_string() } else { format!("Sending {}: {} of {} s", sd.name, sd.elapsed_s.round(), sd.seconds.round()) }}</span>
                            <div style="flex: 1"></div>
                            <button type="button" class="ss-btn ss-btn-danger" on:click=move |_| runner.run("stop", crate::api::sstv::stop(), Some("Stopped. The radio is back on receive.".into()))>"Stop"</button>
                        </div>
                    </div> }.into_any(),
                None => view! {
                    {move || s.get().send.filter(|x| x.state == "error").map(|x| view! { <p role="alert" style="margin: 0; font-size: 13px; color: var(--bad-ink)">{format!("The last picture did not go out: {}", x.error.clone().unwrap_or_default())}</p> })}
                    <button type="button" class="ss-btn ss-btn-primary" disabled=move || why.get().is_some() || !busy.get().is_empty() on:click=move |_| send()>"Send"</button>
                    {move || why.get().map(|w| view! { <p style="margin: 0; font-size: 13px; color: var(--muted)">{w}</p> })}
                    <p style="margin: 0; font-size: 12px; color: var(--muted)">"The picture ends with your call as an FSK ID, as MMSSTV and QSSTV send it."</p>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn IssCard(s: Memo<SstvState>, runner: Runner, iss_busy: Memo<bool>) -> impl IntoView {
    let busy = runner.busy;
    let hz = RwSignal::new(num(s
        .get_untracked()
        .iss
        .freqs
        .first()
        .copied()
        .unwrap_or(437_550_000.0)));
    let when = Memo::new(move |_| {
        s.get().iss.next.map(|n| {
            format!(
                "{}, up to {}°",
                intl(
                    ms_of(&n.aos),
                    "",
                    r#"{"weekday":"short","hour":"2-digit","minute":"2-digit"}"#
                ),
                num(n.max_el)
            )
        })
    });
    view! {
        <section class="ss-panel" aria-label="The ISS" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 8px">
            <h2 style="margin: 0">"The ISS"</h2>
            <p style="margin: 0; font-size: 13px">"ARISS sends SSTV from the ISS during events: in 2026 on 437.550 MHz FM in Robot 36, before that on 145.800 MHz in PD 120. Receive only; the radio follows the Doppler shift and is put back after the pass."</p>
            <p style="margin: 0; font-size: 13px">{move || match when.get() { Some(w) => format!("Next pass: {w}."), None => "No pass in the next 48 hours, or no satellite data yet.".to_string() }}</p>
            {move || match (iss_busy.get(), s.get().iss.track) {
                (true, Some(t)) => view! {
                    <div style="display: flex; align-items: center; gap: 8px; font-size: 13px">
                        <span class="ss-tag ss-info">{if t.status == "waiting" { format!("Waiting for the pass at {} UTC", hhmm(&t.aos)) } else { format!("Listening, {}{}", t.el.map(|e| format!("{}° up", e.round())).unwrap_or("tracking".into()), t.down.as_ref().map(|d| format!(", {:.4} MHz", d.hz / 1e6)).unwrap_or_default()) }}</span>
                        <div style="flex: 1"></div>
                        <button type="button" class="ss-btn" disabled=move || !busy.get().is_empty() on:click=move |_| runner.run("iss", crate::api::sstv::iss_stop(), Some("Stopped listening to the ISS. The radio is put back.".into()))>"Stop"</button>
                    </div> }.into_any(),
                _ => view! {
                    <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                        <Seg label="ISS downlink" value=hz options={s.get().iss.freqs.iter().map(|f| (num(*f), mhz(*f))).collect::<Vec<_>>()} on_change=Callback::new(move |v| hz.set(v)) />
                        <button type="button" class="ss-btn ss-btn-primary" disabled=move || !busy.get().is_empty() || s.get().iss.next.is_none() || s.get().send.is_some_and(|x| x.state == "queued" || x.state == "playing")
                            on:click=move |_| runner.run("iss", crate::api::sstv::iss(hz.get_untracked().parse().unwrap_or(0.0)), Some("Listening to the ISS at its next pass.".into()))>"Listen to the ISS"</button>
                    </div> }.into_any(),
            }}
            {move || s.get().iss.track.filter(|t| t.status == "error").map(|t| view! { <p role="alert" style="margin: 0; font-size: 13px; color: var(--bad-ink)">{t.error.clone().unwrap_or_default()}</p> })}
            {move || s.get().iss.track.filter(|t| t.status == "done" && t.restore.as_ref().is_some_and(|r| !r.ok)).map(|t| view! { <p role="alert" style="margin: 0; font-size: 13px; color: var(--warn-ink)">{format!("After the pass: {}", t.restore.map(|r| r.warnings.join(" ")).unwrap_or_default())}</p> })}
        </section>
    }
}
fn ms_of(iso: &str) -> f64 {
    js_sys::Date::parse(iso)
}
