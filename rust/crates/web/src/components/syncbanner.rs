//! One amber line at the top of Operate and Logbook while the last LoTW sync failed (web/src/components/SyncBanner.tsx).
use crate::{
    api,
    app::app,
    status::sync_line,
    ui::{Tone, say},
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

#[component]
pub fn SyncBanner() -> impl IntoView {
    let a = app();
    let busy = RwSignal::new(false);
    let retry = move |_| {
        busy.set(true);
        spawn_local(async move {
            match api::sync(true).await {
                Ok(r) => say(
                    sync_line(&r),
                    if r.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                        Tone::Ok
                    } else {
                        Tone::Warn
                    },
                ),
                Err(e) => say(format!("The retry did not work: {}", e.message), Tone::Bad),
            }
            busy.sset(false);
            a.refresh.srun(());
        });
    };
    move || {
        let st = a.status.get()?;
        let sync = st.last_sync.clone().filter(|s| !s.ok)?;
        let failed = sync
            .result
            .as_ref()
            .and_then(|r| r.get("uploads"))
            .and_then(|u| u.as_array())
            .and_then(|u| {
                u.iter()
                    .find(|x| x.get("ok").and_then(|o| o.as_bool()) == Some(false))
                    .cloned()
            });
        let reason = sync
            .error
            .clone()
            .or_else(|| {
                failed
                    .as_ref()
                    .and_then(|f| f.get("meaning"))
                    .and_then(|m| m.as_str())
                    .map(String::from)
            })
            .or_else(|| {
                sync.result
                    .as_ref()
                    .and_then(|r| r.get("error"))
                    .and_then(|m| m.as_str())
                    .map(String::from)
            })
            .unwrap_or_else(|| "no reason given".into());
        let reason = reason.trim_end_matches('.').to_string();
        let waiting: i64 = st.stations.iter().map(|s| s.to_upload).sum();
        let what = if failed.is_some() {
            "LoTW upload"
        } else {
            "LoTW sync"
        };
        let text = format!(
            "{what} failed {}: {reason}.{}",
            ago(Some(&sync.finished)),
            if waiting > 0 {
                format!(" {} QSO{} waiting.", n(waiting), plural(waiting, "", "s"))
            } else {
                String::new()
            }
        );
        Some(view! {
        <div role="alert" class="ss-warn" style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap; padding: 8px 12px; border-radius: 10px; font-size: 13px; border: 1px solid var(--warn-ink)">
            <span style="flex: 1 1 260px">{text}</span>
            <button type="button" class="ss-btn" disabled=move || busy.get() on:click=retry>{move || if busy.get() { "Retrying" } else { "Retry" }}</button>
        </div> })
    }
}
