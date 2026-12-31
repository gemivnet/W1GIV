//! "You may already have this one": the QSOs in the log that look like the one about to be saved (web/src/components/log/Duplicates.tsx).
use super::list::band_name;
use crate::{api::Qso, router::A, util::*};
use leptos::prelude::*;

#[component]
pub fn Duplicates(list: Vec<Qso>, #[prop(optional)] children: Option<Children>) -> impl IntoView {
    if list.is_empty() {
        return ().into_any();
    }
    view! {
        <div role="status" class="ss-warn" style="border-radius: var(--radius-lg); padding: 8px 12px; font-size: 13px; display: flex; flex-direction: column; gap: 6px">
            <span style="font-weight: 600">"Probably already in the log"</span>
            {list.iter().take(3).map(|q| view! { <span>{q.call.clone()}", "{band_name(&q.band)}" "{q.mode_name()}", "{date(&q.time)}" "{utc(&q.time)}" UTC"{if q.field("APP_W1GIV_BUSTED") == "Y" { ", marked busted" } else if q.lotw.status == "in_lotw" || q.lotw.sent == Some(true) { ", already in LoTW" } else { "" }}". "<A to=format!("/qso/{}", q.id)>"Open it"</A></span> }).collect_view()}
            {children.map(|c| view! { <span style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">{c()}</span> })}
        </div> }.into_any()
}
