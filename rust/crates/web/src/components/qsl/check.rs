//! Check these: stations that may not send cards, cards unanswered past the limit, addresses that differ. Nothing is
//! decided without a press. Below, every mark with its date and reason.
use super::mark::{MarkButtons, set_mark};
use super::shared::*;
use crate::api::qsl_desk::{self, MarkRow, Row};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use std::{future::Future, pin::Pin, rc::Rc};

fn reason(r: &str) -> &'static str {
    match r {
        "overdue" => "No card back within the usual time",
        "moved" => "The address differs between sources",
        _ => "What they wrote suggests no cards",
    }
}

async fn later(call: String, pg: Page) {
    match qsl_desk::put_("snooze", &json!({ "call": call, "kind": "ask" })).await {
        Err(e) => say(e.message, Tone::Bad),
        Ok(_) => {
            pg.changed();
            let back = json!({ "call": call, "kind": "ask", "off": true });
            say_undo(
                format!("Asking about {call} again in 30 days."),
                Tone::Ok,
                Some(Rc::new(move || {
                    let back = back.clone();
                    Box::pin(async move {
                        let r = qsl_desk::put_("snooze", &back).await;
                        pg.changed();
                        r.map(|_| String::new()).map_err(|e| e.message)
                    }) as Pin<Box<dyn Future<Output = Result<String, String>>>>
                })),
            );
        }
    }
}

#[component]
fn Ask_(r: Row) -> impl IntoView {
    let pg = page();
    let done = pg.tick;
    let (c0, c1, c2, c3) = (
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
        r.call.clone(),
    );
    let why: Vec<&str> = r.reasons.iter().map(|x| reason(x)).collect();
    let why = why.join(". ");
    let note = why.clone();
    view! { <li class="qsl-row" data-row=r.call.clone()>
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" on:click=move |_| pg.station.set(Some(c0.clone()))>{r.call.clone()}</button>
                <Qrz call=r.call.clone() />
                <span>{r.name.clone()}</span><span class="ss-muted">{r.place.clone()}</span>
                <Verdict id=r.verdict.clone() label=r.verdict_label.clone() />
            </div>
            <div class="qsl-want">{why}</div>
            {r.moved.clone().map(|m| view! { <div>{m}</div> })}
            <Why list=r.evidence.clone() />
        </div>
        <div class="qsl-actions">
            <button type="button" class="ss-btn" aria-label=format!("Does not direct QSL, {}", r.call) on:click=move |_| { pg.hold(); spawn_local(set_mark(c1.clone(), "no".into(), note.clone(), done)); }>"Does not direct QSL"</button>
            <button type="button" class="ss-btn" aria-label=format!("They do reply, {}", r.call) on:click=move |_| { pg.hold(); spawn_local(set_mark(c2.clone(), "yes".into(), String::new(), done)); }>"They do reply"</button>
            <button type="button" class="ss-btn" aria-label=format!("Ask me later, {}", r.call) on:click=move |_| { pg.hold(); spawn_local(later(c3.clone(), pg)); }>"Ask me later"</button>
        </div>
    </li> }
}

#[component]
fn MarkItem(m: MarkRow) -> impl IntoView {
    let pg = page();
    let done = pg.tick;
    let (c0, c1, c2) = (m.call.clone(), m.call.clone(), m.call.clone());
    let (mark, kept, date) = (m.mark.clone(), m.reason.clone(), m.date.clone());
    let save = move |r: String| {
        if r == kept {
            return;
        }
        let b = json!({ "call": c1, "mark": mark, "reason": r, "date": format!("{date}T12:00:00.000Z") });
        spawn_local(async move {
            match qsl_desk::put_("mark", &b).await {
                Ok(_) => {
                    say("Reason saved.", Tone::Ok);
                    pg.changed();
                }
                Err(e) => say(e.message, Tone::Bad),
            }
        });
    };
    view! { <li class="qsl-row" data-row=format!("mark-{}", m.call)>
        <div class="qsl-main">
            <div class="qsl-line">
                <button type="button" class="linkbtn m qsl-call" on:click=move |_| pg.station.set(Some(c0.clone()))>{m.call.clone()}</button>
                <Qrz call=m.call.clone() />
                <span>{m.name.clone()}</span>
                <span class=if m.mark == "no" { "ss-tag ss-bad" } else { "ss-tag ss-good" }>{if m.mark == "no" { "Does not direct QSL".to_string() } else if let Some(v) = m.mark.strip_prefix("via ") { format!("Does QSL via {v}") } else { "Does direct QSL".to_string() }}</span>
                <span class="ss-muted m">{m.date.clone()}</span>
            </div>
            <label class="qsl-field"><span class="ss-label">"Reason"</span>
                <input class="ss-input" maxlength="200" prop:value=m.reason.clone() on:change=move |e| save(value_of(&e)) /></label>
        </div>
        <MarkButtons call=c2 mark=m.mark.clone() done=done reason=m.reason.clone() />
    </li> }
}

#[component]
pub fn CheckTab() -> impl IntoView {
    let pg = page();
    let asks = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Vec<Row>>("check")
    });
    let marks = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Vec<MarkRow>>("marks")
    });
    let q = RwSignal::new(String::new());
    let shown = RwSignal::new(30usize);
    // a row is made again only when it changed, so words being typed in another one stay
    let ask_list = Memo::new(move |_| asks.state.get().data);
    let mark_list = Memo::new(move |_| marks.state.get().data);
    let some = move |l: usize| (l > 0).then_some(l);
    let ask_rows = move || -> Vec<Row> {
        let all = ask_list.get().unwrap_or_default();
        all.into_iter().take(shown.get()).collect()
    };
    let mark_rows = move || -> Vec<MarkRow> {
        let w = q.get();
        let all = mark_list.get().unwrap_or_default();
        all.into_iter()
            .filter(|m| {
                w.is_empty()
                    || [&m.call, &m.name, &m.reason]
                        .iter()
                        .any(|x| x.to_uppercase().contains(&w))
            })
            .collect()
    };
    let n_asks = Memo::new(move |_| ask_list.with(|d| d.as_ref().map(Vec::len)));
    let n_marks = Memo::new(move |_| mark_list.with(|d| d.as_ref().map(Vec::len)));
    let lost_asks = Memo::new(move |_| asks.state.with(|s| s.error.clone()));
    let lost_marks = Memo::new(move |_| marks.state.with(|s| s.error.clone()));
    Effect::new(move |_| {
        ask_list.with(|_| ());
        pg.refocus();
    });
    view! {
        <section class="ss-panel qsl-panel" aria-label="Check these">
            <div class="qsl-head"><h2 tabindex="-1">"Stations to check"</h2><span class="ss-muted">{move || n_asks.get()}</span></div>
            {move || match (n_asks.get(), lost_asks.get()) {
                (Some(0), _) => view! { <div class="ss-empty">"Nothing to check. Stations that may not send cards, cards with no answer and changed addresses show here."</div> }.into_any(),
                (Some(_), _) => ().into_any(),
                (None, Some(e)) => view! { <Failed error=e retry=asks.reloader() /> }.into_any(),
                _ => view! { <Loading /> }.into_any(),
            }}
            {move || n_asks.get().and_then(some).is_some().then(|| view! { <ul class="qsl-list"><For each=ask_rows key=|r| format!("{r:?}") children=|r| view! { <Ask_ r=r /> } /></ul> })}
            {move || n_asks.get().filter(|n| *n > shown.get()).map(|_| view! { <button type="button" class="ss-btn qsl-more" on:click=move |_| shown.update(|s| *s += 60)>"Show more"</button> })}
        </section>
        <section class="ss-panel qsl-panel" aria-label="Your marks">
            <div class="qsl-head"><h2>"Your marks"</h2>
                <input class="ss-input" type="search" aria-label="Search your marks" placeholder="Call, name or reason" on:input=move |e| { q.try_set(value_of(&e).to_uppercase()); } /></div>
            {move || match (n_marks.get(), lost_marks.get()) {
                (Some(0), _) => view! { <div class="ss-empty">"No marks yet. Only you set them."</div> }.into_any(),
                (Some(_), _) => ().into_any(),
                (None, Some(e)) => view! { <Failed error=e retry=marks.reloader() /> }.into_any(),
                _ => view! { <Loading /> }.into_any(),
            }}
            {move || n_marks.get().and_then(some).is_some().then(|| view! { <ul class="qsl-list"><For each=mark_rows key=|m| format!("{m:?}") children=|m| view! { <MarkItem m=m /> } /></ul> })}
        </section>
    }
}
