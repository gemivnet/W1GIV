//! The latest file import in the Logbook, with a way back: Undo takes out what it added, except what LoTW has or
//! something else has touched since, and says what it left (web/src/components/log/Imports.tsx).
use crate::{
    api::logentry::{self, ImportRecord, Kept},
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

fn why(r: &str, many: bool) -> &'static str {
    match (r, many) {
        ("lotw", false) => "is in LoTW, which keeps it",
        ("lotw", true) => "are in LoTW, which keeps them",
        ("source", _) => "also came from another log",
        ("changed", false) => "was changed since",
        ("changed", true) => "were changed since",
        ("ss-panel", false) => "has a paper card",
        ("ss-panel", true) => "have a paper card",
        ("contest", false) => "is in a contest log",
        ("contest", true) => "are in a contest log",
        _ => "",
    }
}
fn qsos(x: i64) -> String {
    format!("{} QSO{}", n(x), if x == 1 { "" } else { "s" })
}
/// "2 stay: 1 is in LoTW, which keeps it, and 1 was changed since."
pub fn kept_words(kept: &[Kept]) -> String {
    if kept.is_empty() {
        return String::new();
    }
    let mut by: Vec<(String, i64)> = vec![];
    for k in kept {
        match by.iter_mut().find(|b| b.0 == k.reason) {
            Some(b) => b.1 += 1,
            None => by.push((k.reason.clone(), 1)),
        }
    }
    format!(
        "{} from it stay{} in the log: {}.",
        qsos(kept.len() as i64),
        if kept.len() == 1 { "s" } else { "" },
        by.iter()
            .map(|(r, c)| format!("{} {}", n(*c), why(r, *c != 1)))
            .collect::<Vec<_>>()
            .join("; ")
    )
}
fn kept_n(x: i64) -> String {
    format!(
        "{} already in the log keep{} the details it filled in.",
        qsos(x),
        if x == 1 { "s" } else { "" }
    )
}
/// "120 added, 4 already in the log (2 got missing details), 1 unusable"
pub fn import_words(r: &ImportRecord) -> String {
    [
        format!("{} added", n(r.added)),
        if r.merged > 0 {
            format!(
                "{} already in the log{}",
                n(r.merged),
                if r.filled > 0 {
                    format!(" ({} got missing details)", n(r.filled))
                } else {
                    String::new()
                }
            )
        } else {
            String::new()
        },
        if r.skipped > 0 {
            format!("{} unusable", n(r.skipped))
        } else {
            String::new()
        },
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect::<Vec<_>>()
    .join(", ")
}
const RECENT_MS: f64 = 7.0 * 86400_000.0;

/// `stamp` changes after an import, to load the list again.
#[component]
pub fn Imports(#[prop(into)] stamp: Signal<u32>, on_undone: Callback<()>) -> impl IntoView {
    let list = use_load(move || {
        stamp.get();
        logentry::imports()
    });
    let all = RwSignal::new(false);
    let busy = RwSignal::new(0i64);
    let msg = RwSignal::new(None::<(bool, String)>);
    let undo = move |r: ImportRecord| {
        spawn_local(async move {
            let stays = [
                kept_words(&r.undo.kept),
                if r.filled > 0 {
                    kept_n(r.filled)
                } else {
                    String::new()
                },
            ]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
            if !confirm(Ask {
                title: format!("Take {} out of the log?", qsos(r.undo.remove)),
                body: Some(format!("Everything {} added. {stays}", r.file)),
                action: Some("Undo the import".into()),
                danger: true,
            })
            .await
            {
                return;
            }
            busy.sset(r.id);
            msg.sset(None);
            match logentry::undo_import(r.id).await {
                Ok(d) => {
                    msg.sset(Some((
                        true,
                        [
                            format!("{} from {} taken out.", qsos(d.undo.remove), d.file),
                            kept_words(&d.undo.kept),
                            if d.filled > 0 {
                                kept_n(d.filled)
                            } else {
                                String::new()
                            },
                        ]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                    )));
                    list.reload();
                    on_undone.srun(());
                }
                Err(e) => msg.sset(Some((false, format!("Nothing was undone: {}", e.message)))),
            }
            busy.sset(0);
        });
    };
    move || {
        let rows = list.state.get().data.unwrap_or_default();
        if rows.is_empty() {
            return ().into_any();
        }
        let last = rows[0].clone();
        let recent =
            last.undone_at.is_none() && now_ms() - js_sys::Date::parse(&last.at) < RECENT_MS;
        let shown: Vec<ImportRecord> = if all.get() {
            rows.clone()
        } else if recent {
            vec![last.clone()]
        } else {
            vec![]
        };
        let m = msg.get();
        let soft = !shown.is_empty() || m.is_some();
        let n_rows = rows.len();
        view! {
            <section aria-label="Imports" class=soft.then_some("soft") style=format!("padding: {}; font-size: 13px; display: flex; flex-direction: column; gap: 8px", if soft { "8px 12px" } else { "0" })>
                {m.map(|(ok, t)| view! { <div role="status" style=(!ok).then_some("color: var(--warn-ink)")>{t}</div> })}
                {shown.into_iter().enumerate().map(|(i, r)| { let r2 = r.clone(); let un = undo.clone(); let unassigned = r.by_station.get("unassigned").copied().unwrap_or(0);
                    view! { <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
                        <span style=format!("min-width: 0; flex: 1 1 260px; overflow-wrap: anywhere;{}", if r.undone_at.is_some() { " color: var(--muted)" } else { "" })>
                            <b style="font-weight: 600">{if i == 0 { "Last import" } else { "Import" }}</b>" "{r.file.clone()}", "{date(&r.at)}" "{utc(&r.at)}" UTC: "{import_words(&r)}"."
                            {(unassigned > 0).then(|| view! { " "{n(unassigned)}" match"{if unassigned == 1 { "es" } else { "" }}" no station and never upload"{if unassigned == 1 { "s" } else { "" }}". "<A to="/logbook?station=unassigned">"Show them"</A>"." })}
                            {if let Some(u) = &r.undone_at { format!(" Undone {}.", date(u)) } else if r.undo.remove == 0 { format!(" Nothing to undo.{}", if r.undo.kept.is_empty() { String::new() } else { format!(" {}", kept_words(&r.undo.kept)) }) } else { String::new() }}</span>
                        {(r.undone_at.is_none() && r.undo.remove > 0).then(|| view! { <button type="button" class="ss-btn" disabled=move || busy.get() != 0 on:click=move |_| un(r2.clone())>{move || if busy.get() == r.id { "Undoing…" } else { "Undo this import" }}</button> })}
                    </div> } }).collect_view()}
                {(n_rows > 1 || !recent).then(|| view! { <button type="button" class="ss-btn" style="align-self: flex-start; height: 28px; font-size: 12px" aria-expanded=move || all.get().to_string() on:click=move |_| all.update(|a| *a = !*a)>{move || if all.get() { "Hide earlier imports".to_string() } else if recent { format!("Earlier imports ({})", n(n_rows as i64 - 1)) } else { "Past imports".to_string() }}</button> })}
            </section> }.into_any()
    }
}
