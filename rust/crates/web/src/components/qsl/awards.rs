//! What paper cards have confirmed: states and countries, then what was mailed and how often they reply. The Awards page
//! is not changed by this.
use super::shared::*;
use crate::api::qsl_desk::{self, Awards, Stats};
use crate::ui::*;
use leptos::prelude::*;

#[component]
pub fn AwardsTab() -> impl IntoView {
    let pg = page();
    let load = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Awards>("awards")
    });
    view! { {render(load, move |d| {
        let got = d.states.iter().filter(|s| s.call.is_some()).count();
        let n = d.countries.len();
        view! {
            <section class="ss-panel qsl-panel" aria-label="States on paper">
                <div class="qsl-head"><h2>"States on paper"</h2><span class="ss-muted">{got}" of 50"</span></div>
                <progress max="50" value=got aria-label="States on paper"></progress>
                <ul class="qsl-states">{d.states.iter().map(|s| { let call = s.call.clone(); let c2 = call.clone(); view! {
                    <li class:got=call.is_some()>
                        {match c2 { Some(c) => view! { <button type="button" title=format!("{}: {c}", s.name) on:click=move |_| pg.station.set(Some(c.clone()))><b>{s.state.clone()}</b><span class="m">{c.clone()}</span></button> }.into_any(),
                            None => view! { <div title=s.name.clone()><b>{s.state.clone()}</b><span class="ss-muted">"not yet"</span></div> }.into_any() }}
                    </li> } }).collect_view()}</ul>
            </section>
            <section class="ss-panel qsl-panel" aria-label="Countries on paper">
                <div class="qsl-head"><h2>"Countries on paper"</h2><span class="ss-muted">{n}</span></div>
                {if n == 0 { view! { <div class="ss-empty">"No country is on paper yet. A received card counts as soon as it is matched to a contact."</div> }.into_any() } else { view! {
                    <div class="ss-table-wrap"><table class="ss-table"><thead><tr><th>"Country"</th><th>"Card from"</th><th>"Arrived"</th></tr></thead>
                    <tbody>{d.countries.iter().map(|c| view! { <tr><td>{c.entity.clone()}</td><td class="m">{c.call.clone()}</td><td class="m">{c.date.clone()}</td></tr> }).collect_view()}</tbody></table></div> }.into_any() }}
            </section>
        }.into_any()
    })}
    <Numbers /> }
}

fn rate(r: &qsl_desk::Rate) -> String {
    if r.settled == 0 {
        "none settled yet".into()
    } else {
        format!(
            "{} of {} ({}%)",
            r.answered,
            r.settled,
            (100 * r.answered + r.settled / 2) / r.settled
        )
    }
}

#[component]
pub fn Numbers() -> impl IntoView {
    let pg = page();
    let load = use_load(move || {
        pg.tick.track();
        qsl_desk::get_::<Stats>("stats")
    });
    view! { <section class="ss-panel qsl-panel" aria-label="Totals and replies">
        <div class="qsl-head"><h2>"Totals and replies"</h2></div>
        {render(load, |d| {
            let table = |title: &'static str, rows: Vec<qsl_desk::Rate>| (!rows.is_empty()).then(|| view! {
                <div class="ss-table-wrap"><table class="ss-table"><thead><tr><th>{title}</th><th>"Answered"</th></tr></thead>
                <tbody>{rows.into_iter().map(|r| view! { <tr><td>{r.name.clone()}</td><td class="m">{rate(&r)}</td></tr> }).collect_view()}</tbody></table></div> });
            view! {
                <p>"Replies: "{rate(&d.overall)}{d.median_days.map(|m| format!(". Usually {m} days."))}<span class="ss-muted">" A card counts once it is answered or past the waiting time."</span></p>
                {if d.years.is_empty() { view! { <div class="ss-empty">"Nothing mailed or received yet."</div> }.into_any() } else { view! {
                    <div class="ss-table-wrap"><table class="ss-table"><thead><tr><th>"Year"</th><th>"Mailed"</th><th>"Postage"</th><th>"Received"</th></tr></thead>
                    <tbody>{d.years.into_iter().map(|y| view! { <tr><td class="m">{y.year}</td><td class="m">{y.mailed}</td><td class="m">{dollars(y.cents)}</td><td class="m">{y.received}</td></tr> }).collect_view()}</tbody></table></div> }.into_any() }}
                {table("By country", d.by_country)}
                {table("By verdict when mailed", d.by_verdict)}
            }.into_any()
        })}
    </section> }
}
