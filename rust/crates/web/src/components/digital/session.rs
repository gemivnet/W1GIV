//! How the session is going, how the last calls ended, and the needed stations that got away today; in Advanced a
//! search through the saved decodes; and the last few contacts (web/src/components/digital/SessionCard.tsx,
//! RecentContacts.tsx). The only write here is "Log it" (POST /api/digital/log {call}), offered for a call the server
//! says is not in the log, within 25 minutes of the try (SessionCard.tsx:41, via the screen's `on_log`).
use super::logic::*;
use crate::{
    api::{self, digital, logsvc, wsjtx::WInstance},
    components::calllink::CallLink,
    router::{A, go},
    ui::*,
    util::*,
};
use digital::{DecodeRow, DigitalAdvice};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn hm(iso: &str) -> String {
    iso.chars().skip(11).take(5).collect()
}
fn plural(n: i64, one: &str) -> String {
    format!(
        "{n} {}",
        if n == 1 {
            one.to_string()
        } else {
            format!("{one}s")
        }
    )
}

#[component]
pub fn SessionCard(
    #[prop(into)] advice: Signal<Option<DigitalAdvice>>,
    on_log: Callback<String>,
) -> impl IntoView {
    let review = use_poll(|| digital::review(1), 30_000);
    view! {
        {move || advice.get().and_then(|a| {
            let s = a.session.clone();
            let tries: Vec<_> = a.tries.iter().take(6).cloned().collect();
            let o = a.odds.clone();
            let missed = review.data().map(|r| r.items).unwrap_or_default();
            if s.is_none() && tries.is_empty() && missed.is_empty() { return None; }
            Some(view! {
                <section class="ss-panel" aria-label="Session" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
                    <div style="display: flex; align-items: baseline; gap: 8px"><h2>"This session"</h2><div style="flex: 1"></div>{s.as_ref().map(|s| view! { <span class="ss-muted" style="font-size: 12px">{format!("since {} UTC", hm(&s.since))}</span> })}</div>
                    {match &s {
                        Some(s) => view! {
                            <div style="font-size: 13px">
                                <b>{plural(s.qsos, "QSO")}</b>{if s.per_hour > 0.0 { format!(", {} an hour", s.per_hour.round()) } else { String::new() }}
                                {(s.new_ones != 0).then(|| view! { ", "<b style="color: var(--info-ink)">{format!("{} new", s.new_ones)}</b> })}". "
                                {(s.called > 0).then(|| view! { <span class="ss-muted">{format!("Called {}, {}.", s.called, if s.unanswered != 0 { format!("{} did not answer", s.unanswered) } else { "everyone answered".to_string() })}</span> })}
                            </div> }.into_any(),
                        None => view! { <div class="ss-muted" style="font-size: 13px">"Nothing yet."</div> }.into_any(),
                    }}
                    {o.as_ref().filter(|o| o.tries > 0).map(|o| {
                        let text = if o.percent_ready {
                            format!("{}% of your calls get an answer ({} of {}).{}", (o.answered as f64 / o.tries as f64 * 100.0).round(), o.answered, o.tries, o.calibration.as_ref().map(|c| format!(" {c}")).unwrap_or_default())
                        } else { format!("{} of {} answered so far.", o.answered, plural(o.tries, "call")) };
                        let rec = o.record.as_ref().filter(|r| !r.is_empty()).map(|r| format!(" {r}")).unwrap_or_default();
                        view! { <div class="ss-muted" style="font-size: 12px" title=o.calibration.clone().unwrap_or_default()>{format!("{text}{rec}")}</div> }
                    })}
                    {o.as_ref().and_then(|o| o.tails.clone()).filter(|t| t.n > 0).map(|t| view! { <div class="ss-muted" style="font-size: 12px" title="Calls to a station as its contact with someone else ended, counted apart from the calls above">{format!("Tail-ends: {} of {} worked.", t.worked, plural(t.n, "call"))}</div> })}
                    {(!tries.is_empty()).then(|| view! {
                        <div style="display: flex; flex-direction: column; gap: 5px; font-size: 12px">
                            <span class="ss-label">"Last calls"</span>
                            {tries.iter().map(|t| {
                                let call = t.call.clone();
                                let log = t.text.contains("not in the log") && now_ms() - ms(&t.at) < 1_500_000.0;
                                view! {
                                    <div style="display: grid; grid-template-columns: 38px minmax(0,1fr); gap: 8px" title=if t.confidence == "maybe" { "A guess" } else { "" }>
                                        <span class="m ss-muted">{hm(&t.at)}</span>
                                        <span style=format!("color: {}", if t.outcome == "worked" { "var(--good-ink)" } else { "var(--ink-2)" })>
                                            {t.tail.unwrap_or(false).then(|| view! { <span class="ss-tag" style=format!("background: {TAIL_COLOR}; color: var(--tail-ink); margin-right: 6px; font-size: 11px") title="Called as their contact with someone else ended">"Tail"</span> })}
                                            {try_text(&t.call, &t.text)}
                                            {log.then(|| view! { " "<button class="ss-btn" style="min-height: 26px; padding: 0 8px; font-size: 12px" on:click=move |_| on_log.run(call.clone())>"Log it"</button> })}
                                        </span>
                                    </div> }
                            }).collect_view()}
                        </div> })}
                    {(!missed.is_empty()).then(|| { let n = missed.len(); view! {
                        <details style="font-size: 12px">
                            <summary style="cursor: pointer; font-size: 13px">{format!("Missed today ({n})")}</summary>
                            <div style="display: flex; flex-direction: column; gap: 8px; margin-top: 8px">
                                {missed.iter().take(12).map(|m| view! {
                                    <div>
                                        <div><CallLink call=m.call.clone() />" "<span class="ss-muted">{format!("{} · {} · {}", m.entity, m.band.to_lowercase(), m.why)}</span></div>
                                        <div class="ss-muted">{format!("{}.", [format!("heard {}, last {} UTC", plural(m.times, "time"), hm(&m.last)), m.hears.clone().unwrap_or_default(), m.usually.clone().unwrap_or_default()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". "))}</div>
                                    </div> }).collect_view()}
                                {(n > 12).then(|| view! { <div class="ss-muted">{format!("and {} more", n - 12)}</div> })}
                            </div>
                        </details> } })}
                </section>
            })
        })}
    }
}

#[component]
pub fn HistoryCard() -> impl IntoView {
    let q = RwSignal::new(String::new());
    let res: RwSignal<Option<(String, Vec<DecodeRow>, Option<String>)>> = RwSignal::new(None);
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let find = move || {
        busy.set(true);
        err.set(String::new());
        let query = q.get_untracked().trim().to_string();
        spawn_local(async move {
            match digital::history(&query, 100).await {
                Ok(r) => res.sset(Some((
                    query,
                    r.rows,
                    if r.complete == Some(false) {
                        r.searched_to
                    } else {
                        None
                    },
                ))),
                Err(e) => {
                    res.sset(None);
                    err.sset(e.message);
                }
            }
            busy.sset(false);
        });
    };
    view! {
        <section class="ss-panel" aria-label="Decode history" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
            <div style="display: flex; align-items: baseline; gap: 8px"><h2>"Decode history"</h2><span class="ss-muted" style="font-size: 12px">"Every decode kept"</span></div>
            <form style="display: flex; gap: 6px" on:submit=move |e| { e.prevent_default(); if !q.get_untracked().trim().is_empty() { find(); } }>
                <input class="ss-input m" aria-label="Search saved decodes" placeholder="Call or text" prop:value=move || q.get() on:input=move |e| q.set(value_of(&e).to_uppercase()) style="flex: 1; min-width: 0" />
                <button class="ss-btn" type="submit" disabled=move || busy.get() || q.get().trim().is_empty()>{move || if busy.get() { "Searching" } else { "Search" }}</button>
            </form>
            {move || (!err.get().is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--warn-ink)">{format!("Could not search: {}", err.get())}</div> })}
            {move || res.get().and_then(|(_, _, to)| to).map(|to| view! { <div class="ss-muted" style="font-size: 12px">{format!("Searched back to {} UTC; there are older decodes.", to.chars().take(16).collect::<String>().replace('T', " "))}</div> })}
            {move || res.get().map(|(qq, rows, _)| if rows.is_empty() {
                view! { <div class="ss-muted" style="font-size: 12px">{format!("No saved decode has \"{qq}\" in it.")}</div> }.into_any()
            } else {
                view! { <div class="m" style="font-size: 11.5px; max-height: 260px; overflow-y: auto; display: flex; flex-direction: column; gap: 3px">
                    {rows.into_iter().map(|r| view! { <div style="display: flex; gap: 8px"><span class="ss-muted" style="white-space: nowrap">{r.at.chars().skip(5).take(11).collect::<String>().replace('T', " ")}</span><span class="dg-ell" style="flex: 1" title=r.message.clone()>{r.message.clone()}</span><span class="ss-muted" style="white-space: nowrap">{format!("{} {}", r.band.to_lowercase(), if r.snr > 0.0 { format!("+{}", num(r.snr)) } else { num(r.snr) })}</span></div> }).collect_view()}
                </div> }.into_any()
            })}
        </section>
    }
}

/// The last few QSOs of any mode; a new one slides in and glows for a few seconds. The logbook is one click away.
/// `bump` changing loads the list again now (a QSO was just logged), not at the next 15 s poll.
#[component]
pub fn RecentContacts(
    #[prop(into)] inst: Signal<Option<WInstance>>,
    #[prop(into)] bump: Signal<String>,
    #[prop(optional)] no_inst: bool,
) -> impl IntoView {
    let list = use_poll(
        || async { api::qsos(&[("limit", "5".to_string())]).await },
        15_000,
    );
    let first = StoredValue::new(true);
    Effect::new(move |_| {
        bump.track();
        if first.get_value() {
            first.set_value(false);
        } else {
            list.reload();
        }
    });
    let seen: StoredValue<Option<Vec<i64>>> = StoredValue::new(None);
    let fresh: RwSignal<Vec<i64>> = RwSignal::new(vec![]);
    let timer = StoredValue::new(0u32);
    Effect::new(move |_| {
        let Some((rows, _)) = list.data() else { return };
        let ids: Vec<i64> = rows.iter().map(|q| q.id).collect();
        let prev = seen.get_value();
        seen.set_value(Some(ids.clone()));
        let n: Vec<i64> = match prev {
            Some(p) => ids.into_iter().filter(|i| !p.contains(i)).collect(),
            None => vec![],
        };
        if n.is_empty() {
            return;
        }
        // the timer lives outside the effect: the next poll must not cancel it and leave the glow on
        fresh.set(n);
        let t = timer.get_value() + 1;
        timer.set_value(t);
        after(4000, move || {
            if timer.try_get_value() == Some(t) {
                fresh.try_set(vec![]);
            }
        });
    });
    let line = "font-size: 12px; color: var(--muted)";
    view! {
        <section class="ss-panel" aria-label="Recent contacts" style=move || format!("padding: 10px 14px; display: flex; flex-direction: column; gap: 2px;{}", if inst.get().is_some() { "" } else { " max-width: 720px" })>
            <div style="display: flex; align-items: center"><h2 style="font-size: 13px; margin: 0">"Recent contacts"</h2><div style="flex: 1"></div><A to="/logbook" style="font-size: 12px">{move || match list.data() { Some((_, t)) => format!("All {} QSOs", n(t)), None => "Logbook".to_string() }}</A></div>
            {move || inst.get().map(|i| i.logged.iter().filter(|l| l.id.is_none_or(|x| x == 0)).map(|l| view! { <div style="font-size: 12px; color: var(--warn-ink)"><CallLink call=l.call.clone() />{format!(" held, not logged yet: {}", l.error.clone().unwrap_or_default())}</div> }).collect_view())}
            {move || {
                let st = list.state.get();
                match (st.data, st.error) {
                    (None, Some(e)) => view! { <div style=line>{format!("Could not load: {e}")}</div> }.into_any(),
                    (None, None) => view! { <div style=line>"Loading…"</div> }.into_any(),
                    (Some((rows, _)), _) if rows.is_empty() => view! { <div style=line>"No contacts in the log yet."</div> }.into_any(),
                    (Some((rows, _)), _) => rows.into_iter().map(|q| {
                        let pwr = q.fields.get("TX_PWR").filter(|s| !s.is_empty()).and_then(|s| s.trim().parse::<f64>().ok()).map(|p| format!("{} W", p.round()));
                        let parts: Vec<String> = [logsvc::rst(&q), pwr.unwrap_or_default(), q.fields.get("MY_ANTENNA").cloned().unwrap_or_default()].into_iter().filter(|s| !s.is_empty()).collect();
                        let is_new = fresh.get().contains(&q.id);
                        let id = q.id;
                        let mut all = vec![format!("{} UTC", q.time.chars().skip(11).take(5).collect::<String>()), q.band.to_lowercase(), q.mode.clone()];
                        all.extend(parts);
                        view! {
                            <div role="link" tabindex="0" class=if is_new { "click qso-new" } else { "click" } on:click=move |_| go(&format!("/qso/{id}")) on:keydown=move |e: web_sys::KeyboardEvent| { if e.key() == "Enter" { go(&format!("/qso/{id}")); } }
                                style="cursor: pointer; color: var(--ink); font-size: 12px; line-height: 18px; display: flex; justify-content: space-between; gap: 10px; padding: 0 6px; border-radius: 5px">
                                <span style="white-space: nowrap"><CallLink call=q.call.clone() />{is_new.then(|| view! { <span class="ss-tag ss-good" style="margin-left: 6px">"logged"</span> })}</span>
                                <span class="dg-ell" style="color: var(--muted)">{all.join(" · ")}</span>
                            </div> }
                    }).collect_view().into_any(),
                }
            }}
        </section>
    }
}
