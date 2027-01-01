//! One station: what is known and why, contacts, cards both ways, pictures, and what was done.
use super::mark::{MarkButtons, write_card};
use super::shared::*;
use crate::api::qsl_desk;
use crate::ui::*;
use leptos::prelude::*;

#[component]
pub fn StationDialog(call: String) -> impl IntoView {
    let pg = page();
    let c = call.clone();
    let st = use_load(move || {
        pg.tick.track();
        let c = c.clone();
        async move { qsl_desk::station(&c).await }
    });
    let dlg = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = dlg.get()
            && !d.open()
        {
            let _ = d.show_modal();
        }
    });
    let done = pg.tick;
    // closing the dialog itself gives the focus back to what opened it
    let shut = move || {
        if let Some(d) = dlg.get_untracked() {
            d.close();
        }
    };
    view! {
        <dialog node_ref=dlg class="ss-dialog qsl-dialog" aria-label=format!("Station {call}") on:keydown=|e| e.stop_propagation()
            on:close=move |_| { pg.station.try_set(None); }>
            <div class="qsl-head">
                <h2 class="m">{call.clone()}</h2>
                <Qrz call=call.clone() />
                <button type="button" class="ss-btn" on:click=move |_| shut()>"Close"</button>
            </div>
            {render(st, move |s| {
                let r = s.row.clone();
                let mark = s.mark.as_ref().map(|m| m.mark.clone()).unwrap_or_default();
                view! {
                    <p class="qsl-sub">{[r.name.clone(), r.place.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")}</p>
                    <div class="qsl-actions"><Verdict id=r.verdict.clone() label=r.verdict_label.clone() />
                        {s.mark.as_ref().map(|m| view! { <span class="ss-muted">"Marked "{m.date.clone()}{(!m.reason.is_empty()).then(|| format!(": {}", m.reason))}</span> })}</div>
                    {if r.evidence.is_empty() { view! { <p class="ss-muted">"Nothing says either way yet."</p> }.into_any() } else { view! { <Why list=r.evidence.clone() /> }.into_any() }}
                    {r.moved.clone().map(|m| view! { <div class="ss-banner ss-warn"><p>"Address differs: "{m}</p></div> })}
                    {(!s.all_contacts.is_empty()).then(|| { let (a, b) = (r.call.clone(), r.call.clone()); view! { <div class="qsl-actions">
                        <button type="button" class="ss-btn ss-btn-primary" on:click=move |_| { shut(); write_card(a.clone(), None); }>"Write card"</button>
                        <button type="button" class="ss-btn" on:click=move |_| { shut(); pg.arrived.set(Some(b.clone())); }>"A card arrived"</button></div> } })}
                    <MarkButtons call=r.call.clone() mark=mark done=done manager=if r.mail_to == r.call { String::new() } else { r.mail_to.clone() } />
                    <h3>{if r.mail_to == r.call { "Mail to".to_string() } else { format!("Mail to {}", r.mail_to) }}</h3>
                    {match r.address.clone() {
                        Some(a) => view! { <address class="qsl-address">{a.into_iter().map(|l| view! { <div>{l}</div> }).collect_view()}</address> }.into_any(),
                        None => view! { <p class="ss-muted">{match r.address_found { Some(_) => "No mailing address found. ", None => "Not looked up yet. " }}<a href=format!("https://www.qrz.com/db/{}", r.mail_to) target="_blank" rel="noreferrer">"Check QRZ"</a></p> }.into_any(),
                    }}
                    <h3>"Timeline"</h3>
                    {timeline(&s)}
                    {(!s.files.is_empty()).then(|| view! { <div class="qsl-thumbs">{s.files.iter().map(|f| view! {
                        <a href=f.url.clone() target="_blank" rel="noreferrer">{if f.mime == "application/pdf" { view! { <span class="qsl-pdf">"PDF"</span> }.into_any() } else { view! { <img src=f.thumb_url.clone() alt=format!("{} of {}", f.kind, f.call) loading="lazy" /> }.into_any() }}</a> }).collect_view()}</div> })}
                }.into_any()
            })}
        </dialog>
    }
}

/// Everything with this station, newest first.
fn timeline(s: &qsl_desk::Station) -> impl IntoView + use<> {
    let mut rows: Vec<(String, String)> = vec![];
    for c in &s.all_contacts {
        rows.push((
            c.ts.clone(),
            format!(
                "Contact: {} {}{}",
                c.band,
                c.mode,
                if c.confirmed { ", confirmed" } else { "" }
            ),
        ));
    }
    for c in &s.cards {
        if let Some(t) = &c.queued_at {
            rows.push((t.clone(), "Card queued".into()));
        }
        if let Some(t) = &c.written_at {
            rows.push((t.clone(), "Card written".into()));
        }
        if let Some(t) = &c.sent_at {
            rows.push((t.clone(), "Card mailed".into()));
        }
        if let Some(t) = &c.rcvd_at {
            let named = c
                .theirs
                .iter()
                .map(contact_line)
                .collect::<Vec<_>>()
                .join("; ");
            rows.push((
                t.clone(),
                if named.is_empty() {
                    "Their card arrived".into()
                } else {
                    format!("Their card arrived, for {named}")
                },
            ));
        }
    }
    for f in &s.files {
        rows.push((
            f.uploaded_at.clone(),
            format!(
                "Picture added: {}",
                if f.kind == "digital" {
                    "electronic card"
                } else {
                    "paper card"
                }
            ),
        ));
    }
    for h in &s.history {
        rows.push((
            h.at.clone(),
            format!(
                "{}{}",
                h.kind,
                if h.words.is_empty() {
                    String::new()
                } else {
                    format!(": {}", h.words)
                }
            ),
        ));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    view! { <ol class="qsl-timeline">{rows.into_iter().map(|(t, w)| view! { <li><span class="m">{t.chars().take(10).collect::<String>()}</span><span>{w}</span></li> }).collect_view()}</ol> }
}
