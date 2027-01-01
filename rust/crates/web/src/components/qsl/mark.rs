//! "Does not direct QSL" and "Does direct QSL": only ever set by a press here, and each can be undone.
use crate::api::{self, qsl_desk};
use crate::ui::*;
use crate::util::value_of;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, rc::Rc};

type Undo = Pin<Box<dyn Future<Output = Result<String, String>>>>;

async fn put_mark(b: Value) -> Result<String, String> {
    qsl_desk::put_("mark", &b)
        .await
        .map(|_| String::new())
        .map_err(|e| e.message)
}

fn again(done: RwSignal<u32>) {
    done.try_update(|t| *t += 1);
}

/// Set or clear the mark, asking first for "no", and offer the way back. `done` is counted up after each change: it
/// belongs to whatever stays on screen, as the row that was pressed may be gone by the time of an undo.
pub async fn set_mark(call: String, mark: String, reason: String, done: RwSignal<u32>) {
    if mark == "no"
        && !confirm(ask_body(
            &format!("Mark {call} as not sending cards?"),
            "They leave every send list. A paper card from them clears the mark, and you can clear it yourself at any time.",
            "Does not direct QSL",
            false,
        ))
        .await
    {
        return;
    }
    let r = qsl_desk::put_(
        "mark",
        &json!({ "call": call, "mark": mark, "reason": reason }),
    )
    .await;
    match r {
        Err(e) => say(e.message, Tone::Bad),
        Ok(v) => {
            again(done);
            let p = &v["previous"];
            let back = json!({
                "call": call, "mark": p["mark"].as_str().unwrap_or(""),
                "reason": p["reason"].as_str().unwrap_or(""), "date": p["date"],
            });
            let words = match mark.as_str() {
                "no" => format!("{call} marked: does not direct QSL."),
                "yes" => format!("{call} marked: does direct QSL."),
                m if m.starts_with("via ") => format!("{call} marked: does QSL {m}."),
                _ => format!("Mark cleared for {call}."),
            };
            say_undo(
                words,
                Tone::Ok,
                Some(Rc::new(move || {
                    let back = back.clone();
                    Box::pin(async move {
                        let r = put_mark(back).await;
                        again(done);
                        r
                    }) as Undo
                })),
            );
        }
    }
}

/// The buttons for one station, given its mark now ("", "no", "yes" or "via CALL").
#[component]
pub fn MarkButtons(
    #[prop(into)] call: String,
    #[prop(into)] mark: String,
    done: RwSignal<u32>,
    /// What to note beside the mark.
    #[prop(optional, into)]
    reason: String,
    /// The manager their words name, to start the box with.
    #[prop(optional, into)]
    manager: String,
) -> impl IntoView {
    let via = RwSignal::new(mark.strip_prefix("via ").unwrap_or(&manager).to_string());
    let press = move |m: &'static str, call: String, reason: String| {
        spawn_local(set_mark(call, m.to_string(), reason, done));
    };
    let (c4, r4, n4) = (call.clone(), reason.clone(), call.clone());
    let (n1, n2, n3) = (call.clone(), call.clone(), call.clone());
    let (c1, c2, c3) = (call.clone(), call.clone(), call);
    let (r1, r2) = (reason.clone(), reason);
    view! { <div class="qsl-actions">
        {(mark != "no").then(|| view! { <button type="button" class="ss-btn" aria-label=format!("Does not direct QSL, {n1}") on:click=move |_| press("no", c1.clone(), r1.clone())>"Does not direct QSL"</button> })}
        {(mark != "yes").then(|| view! { <button type="button" class="ss-btn" aria-label=format!("Does direct QSL, {n2}") on:click=move |_| press("yes", c2.clone(), r2.clone())>"Does direct QSL"</button> })}
        <input class="ss-input-sm" aria-label=format!("Manager's call for {n4}") placeholder="Manager's call" maxlength="15" size="12"
            prop:value=move || via.get() on:input=move |e| via.set(value_of(&e).to_uppercase()) />
        <button type="button" class="ss-btn" disabled=move || via.with(|v| v.trim().len() < 3)
            on:click=move |_| spawn_local(set_mark(c4.clone(), format!("via {}", via.get_untracked().trim()), r4.clone(), done))>"Does QSL via manager"</button>
        {(!mark.is_empty()).then(|| view! { <button type="button" class="ss-btn" aria-label=format!("Clear my mark, {n3}") on:click=move |_| press("", c3.clone(), String::new())>"Clear my mark"</button> })}
    </div> }
}

/// The verdict and the mark of one station, for the contact page and the callsign panel.
#[component]
pub fn MarkControl(#[prop(into)] call: String) -> impl IntoView {
    let c = call.clone();
    let done = RwSignal::new(0u32);
    let st = use_load(move || {
        done.track();
        let c = c.clone();
        async move { qsl_desk::station(&c).await }
    });
    move || {
        let s = st.state.get();
        // the old server alone has no card manager: nothing is shown then
        let Some(s) = s.data else {
            return view! { <span></span> }.into_any();
        };
        let mark = s.mark.as_ref().map(|m| m.mark.clone()).unwrap_or_default();
        view! { <div class="qsl-markbox">
            <div class="qsl-actions">
                <super::shared::Verdict id=s.row.verdict.clone() label=s.row.verdict_label.clone() />
                <span class="ss-muted">{s.mark.as_ref().map(|m| format!("Your mark, {}{}", m.date, if m.reason.is_empty() { String::new() } else { format!(": {}", m.reason) }))}</span>
            </div>
            <super::shared::Why list=s.row.evidence.clone() first_only=true />
            <MarkButtons call=s.row.call.clone() mark=mark done=done manager=if s.row.mail_to == s.row.call { String::new() } else { s.row.mail_to.clone() } />
        </div> }
        .into_any()
    }
}

/// Open the copy sheet for a station in one tap: the card waiting for it, or a new one with its contacts.
pub fn write_card(call: String, qso_id: Option<i64>) {
    spawn_local(async move {
        let b = serde_json::json!({ "call": call, "qsoId": qso_id });
        match crate::api::qsl_desk::post_("write", &b).await {
            Ok(v) => {
                if let Some(note) = v["note"].as_str() {
                    say(note.to_string(), Tone::Bad);
                }
                if let Some(id) = v["cardId"].as_i64() {
                    crate::router::go(&format!("/qsl?tab=sheet&ids={id}"));
                }
            }
            Err(e) => say(e.message, Tone::Bad),
        }
    });
}
