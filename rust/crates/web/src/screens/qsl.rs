//! QSL Cards: LoTW confirmations and paper cards (/api/qsl: queue, mail, receive, postage, scans matched to QSOs,
//! suggestions from unconfirmed entities, printable labels) (web/src/screens/Qsl.tsx).
use crate::{
    api::{
        self,
        qsl::{self, Advice, Card},
    },
    app::app,
    components::calllink::CallLink,
    router::{A, go, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use std::collections::BTreeSet;
use wasm_bindgen::JsCast;

const PAGE: i64 = 20;
fn adif_date(d: &str) -> String {
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8])
    } else {
        d.to_string()
    }
}
fn title(s: &str) -> String {
    if s.is_empty() || s != s.to_uppercase() {
        return s.to_string();
    }
    s.to_lowercase()
        .split(' ')
        .map(|w| {
            if ["of", "and", "the"].contains(&w) {
                w.to_string()
            } else {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn band(b: &str) -> String {
    b.to_lowercase()
}
fn route_chip(r: &str) -> &'static str {
    if r == "bureau" {
        "ss-tag"
    } else {
        "ss-tag ss-info"
    }
}

#[component]
fn Alternatives(a: Advice) -> impl IntoView {
    a.alternatives
        .into_iter()
        .map(
            |x| view! { <span class="ss-tag ss-good" title=format!("Confirms on {x}")>{x.clone()}</span> },
        )
        .collect_view()
}

#[component]
fn AdviceView(c: Card, on_change: Callback<()>) -> impl IntoView {
    let id = c.id;
    let adv = use_load(move || qsl::advice(id));
    let call = c.qso.call.clone();
    move || {
        let s = adv.state.get();
        if let Some(e) = s.error.clone() {
            return view! { <div style="font-size: 12px; color: var(--muted)">"Lookup unavailable: "{e}</div> }.into_any();
        }
        let Some(a) = s.data.clone() else {
            return view! { <div style="font-size: 12px; color: var(--muted)">"Looking up how "{call.clone()}" confirms…"</div> }.into_any();
        };
        let c = c.clone();
        let mgr = a
            .manager
            .clone()
            .filter(|m| !m.is_empty() && c.via.is_empty());
        view! { <div style="display: flex; flex-direction: column; gap: 8px; font-size: 13px">
            {(a.paper == Some(false) || !a.alternatives.is_empty()).then(|| view! { <div style="display: flex; gap: 6px; flex-wrap: wrap; align-items: center">
                {(a.paper == Some(false)).then(|| view! { <span class="ss-tag ss-warn">"Does not return paper cards"</span> })}
                <Alternatives a=a.clone() />
                {(!a.alternatives.is_empty()).then(|| view! { <span style="font-size: 12px; color: var(--muted)">"an alternative to a card"</span> })}</div> })}
            {mgr.map(|m| { let m2 = m.clone(); view! { <div style="font-size: 12px">"QSL via "<CallLink call=m.clone() />" on QRZ. "<button type="button" class="ss-btn" style="height: 24px; font-size: 12px; padding: 0 8px" on:click=move |_| { let m = m2.clone(); spawn_local(async move { let _ = qsl::update(id, &json!({ "route": "manager", "via": m })).await; on_change.srun(()); }); }>"Use the manager"</button></div> } })}
            {(c.route != "bureau").then(|| view! { <div>
                <div class="ss-label" style="margin-bottom: 4px">"Mail to"{a.address.as_ref().filter(|x| x.to != c.qso.call).map(|x| format!(" {}", x.to)).unwrap_or_default()}</div>
                {match &a.address { Some(ad) => view! { <div aria-label="Mailing address" style="font-size: 13px; line-height: 1.45; color: var(--ink-2)">{ad.lines.iter().map(|l| view! { <div>{l.clone()}</div> }).collect_view()}</div> }.into_any(),
                    None => view! { <div style="font-size: 12px; color: var(--muted)">"No address in the lookup. "<a href=a.qrz_url.clone() target="_blank" rel="noreferrer">"Check QRZ"</a>"."</div> }.into_any() }}</div> })}
        </div> }.into_any()
    }
}

#[component]
fn CardDetail(c: Card, on_change: Callback<()>) -> impl IntoView {
    let via = RwSignal::new(c.via.clone());
    let reason = RwSignal::new(c.reason.clone());
    let postage = RwSignal::new(String::new());
    let err = RwSignal::new(String::new());
    let id = c.id;
    let act = move |f: std::pin::Pin<
        Box<dyn std::future::Future<Output = api::ApiResult<serde_json::Value>>>,
    >| {
        spawn_local(async move {
            match f.await {
                Ok(_) => {
                    err.sset(String::new());
                    on_change.srun(());
                }
                Err(e) => err.sset(e.message),
            }
        });
    };
    let upd = move |b: serde_json::Value| {
        act(Box::pin(async move {
            qsl::update(id, &b).await.map(|_| json!({}))
        }))
    };
    let (sent, queued, rcvd) = (
        c.sent_at.is_some(),
        c.queued_at.is_some(),
        c.rcvd_at.is_some(),
    );
    let (c1, c2, c3, c4) = (c.clone(), c.clone(), c.clone(), c.clone());
    let ent = title(c.entity.as_deref().unwrap_or(""));
    view! { <section class="ss-panel" aria-label="Selected card" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 12px">
        <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
            <CallLink call=c.qso.call.clone() style="font-size: 18px; color: var(--ink)" />
            <span class=route_chip(&c.route)>{qsl::route_name(&c.route)}</span>
            <A to=format!("/qso/{}", c.qso_id) style="font-size: 12px; text-decoration: none">"QSO"</A><div style="flex: 1"></div>
            <span style="font-size: 12px; color: var(--muted)">{ent.clone()}</span>
        </div>
        {match c.scans.first() { Some(s) => view! { <a href=qsl::scan_url(*s) target="_blank" rel="noreferrer"><img src=qsl::scan_url(*s) alt=format!("QSL card from {}", c.qso.call) style="width: 100%; border-radius: 10px; border: 1px solid var(--line)" /></a> }.into_any(),
            None => view! { <div style="border-radius: 10px; background: var(--sunken); border: 1px dashed var(--line-strong); padding: 12px; font-size: 12px; color: var(--muted); text-align: center; display: flex; flex-direction: column; gap: 3px">
                <span style="font-weight: 600; color: var(--ink-2)">"Back of the card"</span>
                <span class="m">{c.qso.call.clone()}" · "{c.qso.ts.chars().take(10).collect::<String>()}" "{c.qso.ts.chars().skip(11).take(5).collect::<String>()}" UTC · "{match c.qso.freq.as_ref().and_then(|f| f.parse::<f64>().ok()) { Some(f) => format!("{f:.3}"), None => band(&c.qso.band) }}" "{c.qso.mode.clone()}{if c.qso.rst_sent.is_empty() { String::new() } else { format!(" · {}", c.qso.rst_sent) }}</span></div> }.into_any() }}
        <div style="display: grid; grid-template-columns: 90px 1fr; gap: 8px 12px; font-size: 13px; align-items: center">
            <span style="color: var(--muted)">"Route"</span>
            <select class="ss-input" aria-label="Route" prop:value=c.route.clone() on:change=move |e| upd(json!({ "route": value_of(&e) }))>{["direct", "bureau", "manager"].iter().map(|r| { let r = *r; let cur = c1.route == r; view! { <option value=r selected=cur>{qsl::route_name(r)}</option> } }).collect_view()}</select>
            <span style="color: var(--muted)">"Via"</span>
            <input class="ss-input m" aria-label="QSL manager" placeholder="QSL manager" prop:value=move || via.get() on:input=move |e| via.set(value_of(&e).to_uppercase()) on:blur=move |_| { let v = via.get_untracked(); if v != c2.via { upd(json!({ "via": v })); } } />
            <span style="color: var(--muted)">"Why"</span>
            <input class="ss-input" aria-label="Why" prop:value=move || reason.get() on:input=move |e| reason.set(value_of(&e)) on:blur=move |_| { let v = reason.get_untracked(); if v != c3.reason { upd(json!({ "reason": v })); } } />
            <span style="color: var(--muted)">"Sent"</span>
            <span>{match &c.sent_at { Some(a) => format!("{}{}{}", a.chars().take(10).collect::<String>(), c.postage_cents.filter(|p| *p > 0).map(|p| format!(" · {}", qsl::dollars(p))).unwrap_or_default(), c.waiting_days.map(|d| format!(" · {d} days ago")).unwrap_or_default()), None => if queued { "Not yet".into() } else { "Not sending".into() } }}</span>
            <span style="color: var(--muted)">"Received"</span><span>{match &c.rcvd_at { Some(a) => format!("{}{}", a.chars().take(10).collect::<String>(), c.rcvd_route.as_ref().filter(|r| !r.is_empty()).map(|r| format!(" · {}", if ["direct", "bureau", "manager"].contains(&r.as_str()) { qsl::route_name(r).to_string() } else { r.clone() })).unwrap_or_default()), None => "No".into() }}</span>
            <span style="color: var(--muted)">"LoTW"</span><span>{if c.lotw_confirmed { format!("{ent} is confirmed on LoTW") } else { "Entity not confirmed on LoTW".to_string() }}</span>
        </div>
        <AdviceView c=c4.clone() on_change=on_change />
        {(!sent && queued && c.route != "bureau").then(|| view! { <label style="display: flex; align-items: center; gap: 8px; font-size: 13px"><span style="color: var(--muted); width: 90px">"Postage $"</span>
            <input class="ss-input m" inputmode="decimal" placeholder=if c.domestic { "domestic default" } else { "international default" } prop:value=move || postage.get() on:input=move |e| postage.set(value_of(&e).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect()) style="flex: 1" /></label> })}
        <div style="display: flex; gap: 8px; flex-wrap: wrap">
            {(!sent && queued).then(|| view! { <button class="ss-btn ss-btn-primary" type="button" on:click=move |_| { let p = postage.get_untracked(); upd(if p.is_empty() { json!({ "sent": {} }) } else { json!({ "sent": { "postageCents": (p.parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64 } }) }); }>"Mark mailed"</button> })}
            {(sent && !rcvd).then(|| view! { <button class="ss-btn" type="button" on:click=move |_| upd(json!({ "sent": false }))>"Not mailed yet"</button> })}
            {if !rcvd { view! { <button class="ss-btn" type="button" on:click=move |_| upd(json!({ "rcvd": {} }))>"Their card arrived"</button> }.into_any() } else { view! { <button class="ss-btn" type="button" on:click=move |_| upd(json!({ "rcvd": false }))>"Not received"</button> }.into_any() }}
            {(queued && !sent).then(|| view! { <button class="ss-btn" type="button" on:click=move |_| upd(json!({ "skip": true }))>"Not sending"</button> })}
            {(!queued && !sent).then(|| { let qid = c.qso_id; view! { <button class="ss-btn" type="button" on:click=move |_| act(Box::pin(async move { qsl::queue(&json!({ "qsoId": qid })).await.map(|_| json!({})) }))>"Send a reply"</button> } })}
            <button class="ss-btn" type="button" on:click=move |_| { let call = c.qso.call.clone(); spawn_local(async move { if confirm(Ask { title: format!("Forget the card record for {call}?"), body: Some("The QSO stays in the log.".into()), action: Some("Forget".into()), danger: true }).await { act(Box::pin(async move { qsl::drop_card(id).await })); } }); }>"Forget"</button>
        </div>
        {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="status" style="font-size: 12px; color: var(--warn-ink)">{e}</div> }) }}
    </section> }
}

#[component]
fn ScanInbox(on_change: Callback<()>) -> impl IntoView {
    let scans = use_load(|| qsl::scans());
    let calls = RwSignal::new(std::collections::BTreeMap::<i64, String>::new());
    let busy = RwSignal::new(String::new());
    let file = NodeRef::<leptos::html::Input>::new();
    let upload = move |list: web_sys::FileList| {
        spawn_local(async move {
            let total = list.length();
            for i in 0..total {
                let Some(f) = list.get(i) else { continue };
                busy.set(format!("Uploading {} of {}", i + 1, total));
                let r = match qsl::shrink_image(&f).await {
                    Ok(img) => qsl::add_scan(&img, "")
                        .await
                        .map(|_| ())
                        .map_err(|e| e.message),
                    Err(e) => Err(e),
                };
                if let Err(e) = r {
                    busy.sset(format!("{}: {e}", f.name()));
                    return;
                }
            }
            busy.sset(String::new());
            scans.reload();
            on_change.srun(());
            if let Some(i) = file.try_get_untracked().flatten() {
                i.set_value("");
            }
        })
    };
    view! { <section class="ss-panel" aria-label="Scan inbox" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
        <div style="display: flex; align-items: center; gap: 8px"><h2>"Card scans"</h2>
            {move || scans.state.get().data.filter(|d| !d.is_empty()).map(|d| view! { <span class="ss-tag ss-warn">{d.len()}" to match"</span> })}<div style="flex: 1"></div>
            <button class="ss-btn" type="button" on:click=move |_| { if let Some(i) = file.get() { i.click(); } }>"Add scans"</button>
            <input node_ref=file type="file" accept="image/*" multiple=true hidden=true aria-label="Card images" on:change=move |e| { if let Some(l) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()).and_then(|i| i.files()) { if l.length() > 0 { upload(l); } } } /></div>
        {move || { let b = busy.get(); (!b.is_empty()).then(|| view! { <div role="status" style="font-size: 12px; color: var(--muted)">{b}</div> }) }}
        {move || { let st = scans.state.get();
            if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=scans.reloader() /> }.into_any(); }
            let Some(d) = st.data.clone() else { return view! { <Loading /> }.into_any() };
            if d.is_empty() { return view! { <div style="font-size: 13px; color: var(--muted)">"Photograph or scan received cards and add them here, then match each to its QSO."</div> }.into_any(); }
            d.into_iter().map(|s| { let sid = s.id; let call = s.call.clone();
                view! { <div style="display: flex; gap: 12px; padding-top: 10px; border-top: 1px solid var(--line); align-items: flex-start">
                    <a href=qsl::scan_url(sid) target="_blank" rel="noreferrer" style="flex: none"><img src=qsl::scan_url(sid) alt="Card scan" style="width: 84px; height: 56px; object-fit: cover; border-radius: 5px; border: 1px solid var(--line)" /></a>
                    <div style="flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 6px">
                        {if !s.call.is_empty() { view! { <span style="display: flex; align-items: center; gap: 8px; font-size: 13px"><CallLink call=s.call.clone() style="color: var(--ink)" />
                            <button type="button" title="Change the call" on:click=move |_| spawn_local(async move { let _ = qsl::set_scan_call(sid, "").await; scans.reload(); }) style="font-size: 12px; border: 0; background: none; padding: 0; cursor: pointer; color: var(--accent-ink)">"Change"</button></span> }.into_any() }
                         else { view! { <form on:submit=move |e| { e.prevent_default(); let c = calls.get_untracked().get(&sid).cloned().unwrap_or_default().trim().to_string(); spawn_local(async move { if !c.is_empty() { let _ = qsl::set_scan_call(sid, &c).await; } scans.reload(); }); } style="display: flex; gap: 6px">
                            <input class="ss-input m" placeholder="Call on the card" aria-label="Call on the card" prop:value=move || calls.get().get(&sid).cloned().unwrap_or_default() on:input=move |e| calls.update(|m| { m.insert(sid, value_of(&e).to_uppercase()); }) style="flex: 1; height: 30px" />
                            <button class="ss-btn" type="submit" style="height: 30px">"Find"</button></form> }.into_any() }}
                        {(!call.is_empty()).then(|| if s.candidates.is_empty() { view! { <span style="font-size: 12px; color: var(--muted)">"No QSO with "{call.clone()}" in the log."</span> }.into_any() } else {
                            s.candidates.iter().map(|q| { let qid = q.qso_id; view! { <button class="ss-btn" type="button" style="height: 28px; font-size: 12px; justify-content: flex-start" on:click=move |_| spawn_local(async move { if qsl::match_scan(sid, qid).await.is_ok() { scans.reload(); on_change.srun(()); } })>"Match "{q.ts.chars().take(10).collect::<String>()}" · "{band(&q.band)}" "{q.mode.clone()}</button> } }).collect_view().into_any() })}
                    </div>
                    <button class="ss-btn" type="button" aria-label="Delete scan" style="height: 28px; font-size: 12px" on:click=move |_| spawn_local(async move { let _ = qsl::drop_scan(sid).await; scans.reload(); })>"Delete"</button>
                </div> } }).collect_view().into_any() }}
    </section> }
}

#[component]
fn PostageSetup(s: qsl::QslSettings, on_saved: Callback<()>) -> impl IntoView {
    let ret = RwSignal::new(s.return_address.clone());
    let us = RwSignal::new(format!("{:.2}", s.postage_us / 100.0));
    let intl = RwSignal::new(format!("{:.2}", s.postage_intl / 100.0));
    let note = RwSignal::new(String::new());
    view! { <form class="ss-panel" aria-label="Postage and return address" on:submit=move |e| { e.prevent_default(); spawn_local(async move {
            match qsl::settings(&json!({ "returnAddress": ret.get_untracked(), "postageUs": (us.get_untracked().parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64, "postageIntl": (intl.get_untracked().parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64 })).await { Ok(_) => { note.sset("Saved.".into()); on_saved.srun(()); } Err(x) => note.sset(x.message) } }); }
        style="padding: 14px 16px; display: flex; gap: 12px; flex-wrap: wrap; align-items: flex-end">
        <label style="display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"Domestic stamp $"</span><input class="ss-input m" prop:value=move || us.get() on:input=move |e| us.set(value_of(&e)) style="width: 110px" /></label>
        <label style="display: flex; flex-direction: column; gap: 4px"><span class="ss-label">"International $"</span><input class="ss-input m" prop:value=move || intl.get() on:input=move |e| intl.set(value_of(&e)) style="width: 110px" /></label>
        <label style="display: flex; flex-direction: column; gap: 4px; flex: 1 1 280px"><span class="ss-label">"Return address (for address labels)"</span><textarea class="ss-input" rows="3" prop:value=move || ret.get() on:input=move |e| ret.set(value_of(&e)) style="height: auto; padding: 8px"></textarea></label>
        <button class="ss-btn ss-btn-primary" type="submit">"Save"</button>
        {move || { let n = note.get(); (!n.is_empty()).then(|| view! { <span role="status" style="font-size: 12px; color: var(--muted)">{n}</span> }) }}
    </form> }
}

#[component]
fn Paper() -> impl IntoView {
    let narrow = use_narrow();
    let tab = RwSignal::new("send".to_string());
    let sum = use_load(|| qsl::summary());
    let cards = use_load(move || {
        let t = tab.get();
        async move { qsl::cards(&t).await }
    });
    let sug = use_load(|| qsl::suggest());
    let pick = RwSignal::new(None::<i64>);
    let sel = RwSignal::new(BTreeSet::<i64>::new());
    let msg = RwSignal::new(String::new());
    let setup = RwSignal::new(false);
    let reload = Callback::new(move |_| {
        sum.reload();
        cards.reload();
        sug.reload();
    });
    Effect::new(move |_| {
        tab.track();
        sel.set(BTreeSet::new());
        pick.set(None);
    });
    let list = move || cards.state.get().data.unwrap_or_default();
    let cur = move || {
        let l = list();
        let p = pick.get();
        l.iter()
            .find(|c| Some(c.id) == p)
            .cloned()
            .or_else(|| l.first().cloned())
    };
    let s = move || sum.state.get().data;
    let tabs = move || {
        let s = s();
        pairs_owned(vec![
            (
                "send",
                format!(
                    "To send{}",
                    s.as_ref()
                        .map(|s| format!(" · {}", s.to_send))
                        .unwrap_or_default()
                ),
            ),
            (
                "await",
                format!(
                    "Awaiting{}",
                    s.as_ref()
                        .map(|s| format!(" · {}", s.awaiting))
                        .unwrap_or_default()
                ),
            ),
            (
                "recv",
                format!(
                    "Received{}",
                    s.as_ref()
                        .map(|s| format!(" · {}", s.received))
                        .unwrap_or_default()
                ),
            ),
        ])
    };
    let chosen = move || {
        let s = sel.get();
        if s.is_empty() {
            list().iter().map(|c| c.id).collect::<Vec<_>>()
        } else {
            s.into_iter().collect()
        }
    };
    let mailed = move || {
        spawn_local(async move {
            let ids = chosen();
            if ids.is_empty() {
                return;
            }
            if !confirm(Ask {
                title: format!(
                    "Mark {} card{} as mailed today?",
                    ids.len(),
                    if ids.len() == 1 { "" } else { "s" }
                ),
                body: Some("With the default postage.".into()),
                action: Some("Mark mailed".into()),
                danger: false,
            })
            .await
            {
                return;
            }
            if let Ok(r) = qsl::mark_sent(&ids).await {
                let n = r["sent"].as_i64().unwrap_or(0);
                let p = r["postageCents"].as_i64().unwrap_or(0);
                msg.sset(format!(
                    "{n} card{} marked mailed{}.",
                    if n == 1 { "" } else { "s" },
                    if p > 0 {
                        format!(", {} postage", qsl::dollars(p))
                    } else {
                        String::new()
                    }
                ));
                sel.sset(BTreeSet::new());
                reload.srun(());
            }
        })
    };
    view! {
        <div style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            {move || { let o = tabs(); view! { <Seg label="Queue" value=tab options=o on_change=Callback::new(move |v| tab.set(v)) /> } }}
            <div style="flex: 1"></div>
            {move || (tab.get() == "send" && !list().is_empty()).then(|| { let l = list(); let ch = chosen(); let addr: Vec<i64> = ch.iter().copied().filter(|id| l.iter().find(|c| c.id == *id).map_or(true, |c| c.route != "bureau")).collect();
                view! { <a class="ss-btn" href=qsl::labels_url(&ch, "qso") target="_blank" rel="noreferrer">"Print QSO labels"</a>
                    <a class="ss-btn" href=qsl::labels_url(&addr, "address") target="_blank" rel="noreferrer">"Print address labels"</a>
                    <button class="ss-btn" type="button" on:click=move |_| mailed()>{move || if sel.get().is_empty() { "Mark all mailed".to_string() } else { format!("Mark {} mailed", sel.get().len()) }}</button> } })}
            <button class="ss-btn" type="button" on:click=move |_| setup.update(|x| *x = !*x) aria-expanded=move || setup.get().to_string()>"Postage and return address"</button>
        </div>
        {move || s().filter(|s| s.postage_all > 0 || s.to_send > 0).map(|s| { let mut p = vec![]; if s.to_send > 0 { p.push(format!("{} to send direct, {} through the bureau", s.to_send_direct, s.to_send - s.to_send_direct)); } p.push(format!("Postage {} in {}, {} in all", qsl::dollars(s.postage_year), s.year, qsl::dollars(s.postage_all)));
            view! { <div style="font-size: 13px; color: var(--muted)">{p.join(". ")}"."</div> } })}
        {move || { let m = msg.get(); (!m.is_empty()).then(|| view! { <div role="status" style="font-size: 13px; color: var(--ink-2)">{m}</div> }) }}
        {move || setup.get().then(|| s().map(|s| view! { <PostageSetup s=s.settings on_saved=Callback::new(move |_| sum.reload()) /> }))}

        <div style="display: flex; gap: 16px; flex-wrap: wrap; align-items: flex-start">
            <div style="flex: 1 1 600px; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                <section class="ss-panel" aria-label=move || { let t = tab.get(); tabs().into_iter().find(|(v, _)| *v == t).map(|(_, l)| l) } style="overflow: hidden">
                    {move || { let st = cards.state.get();
                        if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=cards.reloader() /> }.into_any(); }
                        let Some(l) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                        let t = tab.get();
                        if l.is_empty() { return view! { <div class="ss-empty">{match t.as_str() { "send" => "No cards queued. Queue one from a QSO, or from the suggestions below.", "await" => "No cards out waiting for a reply.", _ => "No cards received yet." }}</div> }.into_any(); }
                        let cur_id = cur().map(|c| c.id);
                        let ids: Vec<i64> = l.iter().map(|c| c.id).collect();
                        let cols: [&str; 2] = match t.as_str() { "send" => ["Why", "Entity"], "await" => ["Sent", "Waiting"], _ => ["Arrived", "Scan"] };
                        let send = t == "send";
                        view! { <div style="overflow-x: auto"><table class="ss-table">
                            <thead><tr>{send.then(|| { let ids = ids.clone(); view! { <th style="width: 28px"><input type="checkbox" aria-label="Select all" prop:checked={let n_ = ids.len(); move || sel.get().len() == n_} on:change={let ids = ids.clone(); move |e| sel.set(if checked_of(&e) { ids.iter().copied().collect() } else { BTreeSet::new() })} /></th> } })}<th>"Call"</th><th>"QSO"</th><th>"Route"</th>{cols.iter().map(|c| view! { <th>{*c}</th> }).collect_view()}</tr></thead>
                            <tbody>{l.into_iter().map(|c| { let id = c.id; let on = cur_id == Some(id); let t = t.clone(); view! {
                                <tr class="click" style=on.then_some("background: var(--accent-soft)") on:click=move |_| pick.set(Some(id)) aria-selected=on.to_string()>
                                    {send.then(|| view! { <td on:click=|e| e.stop_propagation()><input type="checkbox" aria-label=format!("Select {}", c.qso.call) prop:checked=move || sel.get().contains(&id) on:change=move |e| sel.update(|s| { if checked_of(&e) { s.insert(id); } else { s.remove(&id); } }) /></td> })}
                                    <td><CallLink call=c.qso.call.clone() style="color: var(--ink)" /></td>
                                    <td style="color: var(--ink-2)">{format!("{} · {} {}", date(&c.qso.ts), band(&c.qso.band), c.qso.mode)}</td>
                                    <td><span class=route_chip(&c.route)>{qsl::route_name(&c.route)}{if c.via.is_empty() { String::new() } else { format!(" · {}", c.via) }}</span></td>
                                    {match t.as_str() {
                                        "send" => view! { <td style="color: var(--muted)">{if c.reason.is_empty() { "·".to_string() } else { c.reason.clone() }}</td><td>{title(c.entity.as_deref().unwrap_or(""))}{(!c.lotw_confirmed).then(|| view! { <span class="ss-tag ss-warn" style="margin-left: 6px">"Needed"</span> })}</td> }.into_any(),
                                        "await" => view! { <td class="m">{c.sent_at.as_deref().unwrap_or("").chars().take(10).collect::<String>()}</td><td>{c.waiting_days.map(|d| view! { <span class={if d > 180 { "ss-tag ss-warn" } else { "ss-tag" }}>{d}" days"</span> })}</td> }.into_any(),
                                        _ => view! { <td class="m">{c.rcvd_at.as_deref().unwrap_or("").chars().take(10).collect::<String>()}</td><td>{if c.scans.is_empty() { view! { <span class="ss-tag">"No scan"</span> }.into_any() } else { view! { <span class="ss-tag ss-good">"Scanned"</span> }.into_any() }}</td> }.into_any() }}
                                </tr> } }).collect_view()}</tbody></table></div> }.into_any() }}
                </section>

                <section class="ss-panel" aria-label="Worth a card" style="overflow: hidden">
                    <div style="display: flex; align-items: center; gap: 8px; padding: 14px 16px 6px; flex-wrap: wrap"><h2>"Worth a card"</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Entities worked but not confirmed on LoTW or by a card"</span></div>
                    {move || { let st = sug.state.get();
                        if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=sug.reloader() /> }.into_any(); }
                        let Some(d) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                        if d.is_empty() { return view! { <div class="ss-empty">"Every entity worked is confirmed or already has a card on the way."</div> }.into_any(); }
                        let nw = narrow.get();
                        view! { <div style="overflow-x: auto"><table class="ss-table">
                            <thead><tr><th>"Entity"</th><th>"Call"</th><th>"Latest QSO"</th>{(!nw).then(|| view! { <th>"QSOs"</th> })}<th>"How"</th><th></th></tr></thead>
                            <tbody>{d.into_iter().take(12).map(|x| { let x2 = x.clone(); let id = x.qso_id; view! { <tr>
                                <td style=nw.then_some("white-space: normal")>{title(x.entity.as_deref().unwrap_or(""))}{x.from_call.then(|| view! { <span class="ss-tag" style="margin-left: 6px" title="No QSO with this entity carries a DXCC field: it comes from the callsign prefix. Check the QSO before you send a card.">"From the call"</span> })}</td>
                                <td><CallLink call=x.call.clone() style="color: var(--ink)" /></td>
                                <td style="color: var(--ink-2)"><A to=format!("/qso/{id}") style="color: inherit; text-decoration: none">{if nw { format!("{} {}", band(&x.band), x.mode) } else { format!("{} · {} {}", date(&x.ts), band(&x.band), x.mode) }}</A></td>
                                {(!nw).then(|| view! { <td class="m">{x.qsos}</td> })}
                                <td><div style="display: flex; gap: 4px; flex-wrap: wrap; align-items: center">
                                    {if x.advice.paper == Some(false) { view! { <span class="ss-tag ss-warn" title="QRZ says this station does not return paper cards">"No paper cards"</span> }.into_any() } else { view! { <span class=route_chip(&x.route)>{qsl::route_name(&x.route)}{if !x.via.is_empty() && !nw { format!(" · {}", x.via) } else { String::new() }}</span> }.into_any() }}
                                    {(!x.via.is_empty() && nw && x.advice.paper != Some(false)).then(|| view! { <span class="m" style="font-size: 11px; color: var(--ink-2)">"via "{x.via.clone()}</span> })}
                                    <Alternatives a=x.advice.clone() /></div></td>
                                <td><button class="ss-btn" type="button" style=format!("height: 26px; font-size: 12px;{}", if nw { " padding: 0 8px" } else { "" }) on:click=move |_| { let x = x2.clone(); spawn_local(async move {
                                    let why = [if x.advice.paper == Some(false) { format!("{} says on QRZ that they do not return paper cards.", x.call) } else { String::new() }, if x.from_call { "The entity comes from the callsign only.".into() } else { String::new() }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
                                    if !why.is_empty() && !confirm(Ask { title: "Queue a card anyway?".into(), body: Some(why), action: Some("Queue a card".into()), danger: false }).await { return; }
                                    if qsl::queue(&json!({ "qsoId": x.qso_id, "reason": x.reason, "route": x.route, "via": x.via })).await.is_ok() { reload.srun(()); } }); }>{if nw { "Queue" } else { "Queue a card" }}</button></td>
                            </tr> } }).collect_view()}</tbody></table></div> }.into_any() }}
                </section>
            </div>
            <div style="flex: 1 1 300px; max-width: 100%; min-width: 0; display: flex; flex-direction: column; gap: 16px">
                {move || cur().map(|c| { let key = (c.id, c.via.clone(), c.reason.clone()); let _ = key; view! { <CardDetail c=c on_change=reload /> } })}
                <ScanInbox on_change=reload />
            </div>
        </div>
    }
}
fn pairs_owned(l: Vec<(&str, String)>) -> Vec<(String, String)> {
    l.into_iter().map(|(a, b)| (a.to_string(), b)).collect()
}

#[component]
pub fn Qsl() -> impl IntoView {
    let (view_q, set_view) = query_state("view", "cards");
    view! {
        <header style="display: flex; align-items: center; gap: 12px; flex-wrap: wrap">
            <h1>"QSL Cards"</h1>
            <Seg label="Section" large=true value=Signal::derive(move || if view_q.get() == "lotw" { "lotw".to_string() } else { "cards".to_string() }) options=pairs(&[("cards", "Paper cards"), ("lotw", "LoTW confirmations")]) on_change=set_view />
        </header>
        {move || if view_q.get() == "lotw" { view! { <Lotw /> }.into_any() } else { view! { <Paper /> }.into_any() }}
    }
}

#[component]
fn Lotw() -> impl IntoView {
    let a = app();
    let (old, set_old) = query_state("archive", "");
    let page = RwSignal::new(0i64);
    Effect::new(move |_| {
        old.track();
        page.set(0);
    });
    let list = use_load(move || {
        let pg = page.get();
        let o = old.get();
        let mut p: Vec<(&str, String)> = vec![
            ("confirmed", "true".into()),
            ("sort", "qsl".into()),
            ("limit", PAGE.to_string()),
            ("offset", (pg * PAGE).to_string()),
        ];
        if o.is_empty() {
            p.push(("archive", "false".into()));
        }
        async move { api::qsos(&p).await }
    });
    let narrow = use_narrow();
    let wide = move || !narrow.get();
    view! {
        {move || { let sts = a.stations.get(); let st_of = |id: &str| sts.iter().find(|s| s.id == id).cloned();
            a.status.get().map(|status| { let per = status.stations.clone();
                let live: Vec<_> = per.iter().filter(|s| !st_of(&s.station).map_or(false, |x| x.archive)).collect(); let gone: Vec<_> = per.iter().filter(|s| st_of(&s.station).map_or(false, |x| x.archive)).collect();
                let confirmed: i64 = live.iter().map(|s| s.confirmed).sum(); let awaiting: i64 = live.iter().map(|s| (s.in_lotw + s.uploaded - s.confirmed).max(0)).sum();
                let gl = gone.iter().map(|s| format!("{} {}", st_of(&s.station).map(|x| x.grid).unwrap_or(s.name.clone()), n(s.confirmed))).collect::<Vec<_>>().join(", ");
                view! { <div style="display: flex; gap: 4px 14px; flex-wrap: wrap; align-items: center; font-size: 14px">
                    <span><span class="m" style="font-weight: 600">{n(confirmed)}</span>" confirmed, "<span class="m" style="font-weight: 600">{n(awaiting)}</span>" waiting for the other station to upload."</span>
                    {(!gone.is_empty()).then(|| view! { <label class="ss-check" style="display: flex; align-items: center; gap: 6px; font-size: 13px; color: var(--muted)"><input type="checkbox" prop:checked=move || !old.get().is_empty() on:change=move |e| set_old.run(if checked_of(&e) { "1".into() } else { String::new() }) />"List archived stations too ("{gl}")"</label> })}
                </div> } }) }}
        <section class="ss-panel" aria-label="LoTW confirmations" style="overflow: hidden">
            <div style="display: flex; align-items: center; gap: 8px; padding: 14px 16px 6px; flex-wrap: wrap"><h2>"LoTW confirmations"</h2><div style="flex: 1"></div><span style="font-size: 12px; color: var(--muted)">"Newest confirmation first"</span></div>
            {move || { let st = list.state.get();
                if let Some(e) = st.error.clone() { return view! { <Failed error=e retry=list.reloader() /> }.into_any(); }
                let Some((rows, total)) = st.data.clone() else { return view! { <Loading /> }.into_any() };
                let w = wide(); let sts = a.stations.get();
                let body = if rows.is_empty() { view! { <div class="ss-empty">"No LoTW confirmations yet."</div> }.into_any() } else { view! { <div style="overflow-x: auto"><table class="ss-table">
                    <thead><tr><th>"Confirmed"</th><th>"Call"</th>{if !w { view! { <th>"Band"</th> }.into_any() } else { view! { <th>"QSO date"</th><th>"Band"</th><th>"Mode"</th><th>"Entity"</th><th>"Station"</th> }.into_any() }}</tr></thead>
                    <tbody>{rows.into_iter().map(|r| { let id = r.id; let st = sts.iter().find(|s| s.id == r.station).cloned();
                        view! { <tr class="click" on:click=move |_| go(&format!("/qso/{id}"))>
                            <td class="m">{adif_date(r.lotw.confirmed_on.as_deref().unwrap_or(""))}</td>
                            <td><CallLink call=r.call.clone() style="color: var(--ink)" /></td>
                            {if !w { view! { <td style="white-space: nowrap">{band(&r.band)}" "{r.mode_name()}</td> }.into_any() } else { view! {
                                <td class="m" style="color: var(--ink-2)">{date(&r.time)}</td><td>{band(&r.band)}</td><td>{r.mode_name()}</td>
                                <td style="color: var(--ink-2)">{title(r.field("COUNTRY"))}{if r.field("STATE").is_empty() { String::new() } else { format!(" · {}", r.field("STATE")) }}</td>
                                <td><span class={if st.as_ref().map_or(false, |s| s.archive) { "ss-tag" } else { "ss-tag ss-info" }}>{match &st { Some(s) => format!("{}{}", s.grid, if s.archive { " · archive" } else { "" }), None => r.station.clone() }}</span></td> }.into_any() }}
                        </tr> } }).collect_view()}</tbody></table></div> }.into_any() };
                let pg = page.get();
                view! { {body}
                    {(total > 0).then(|| view! { <div style="display: flex; align-items: center; padding: 10px 14px; font-size: 12px; color: var(--muted); gap: 10px; flex-wrap: wrap">
                        <span>"Showing "{n(pg * PAGE + 1)}"–"{n(((pg + 1) * PAGE).min(total))}" of "{n(total)}</span><div style="flex: 1"></div>
                        <button class="ss-btn" style="height: 28px" disabled={pg == 0} on:click=move |_| page.set(pg - 1)>"Previous"</button>
                        <button class="ss-btn" style="height: 28px" disabled={(pg + 1) * PAGE >= total} on:click=move |_| page.set(pg + 1)>"Next"</button></div> })} }.into_any() }}
        </section>
    }
}
