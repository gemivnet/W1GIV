//! One group of settings (src/settings.ts): a value from the server's environment is shown and locked, a secret is
//! never shown (only that it is set, and its last four characters), and every change is saved at once with its checks
//! (web/src/components/SettingsForm.tsx).
use crate::{
    api::{
        ApiError, ApiResult,
        setup::{self, Saved, Setting},
    },
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::{BTreeMap, BTreeSet};

/// Saves; when the server says its key file is lost, asks first whether to make a new one.
pub async fn save_asking(changes: &BTreeMap<String, Option<String>>) -> ApiResult<Saved> {
    let lost = |x: &ApiError| {
        x.body
            .as_ref()
            .is_some_and(|b| b["secretKeyLost"].as_bool() == Some(true))
    };
    match setup::save(changes).await {
        Err(x) if lost(&x) => {
            let body = "secret.key in the data folder is missing or unusable, so the saved passwords and keys cannot be opened. If you have a backup of it, cancel and put it back. A new key saves what you just typed; every other saved password and key then has to be typed again, including the certificate key passphrase.";
            if confirm(ask_body(
                "Make a new secret key?",
                body,
                "Make a new key",
                true,
            ))
            .await
            {
                setup::save_with_new_key(changes).await
            } else {
                Err(x)
            }
        }
        other => other,
    }
}

#[component]
pub fn SettingsForm(
    settings: Vec<Setting>,
    keys: Vec<&'static str>,
    on_saved: Callback<(Vec<Setting>, Vec<String>)>,
    #[prop(default = "Save")] submit_label: &'static str,
) -> impl IntoView {
    let rows: Vec<Setting> = keys
        .iter()
        .filter_map(|k| settings.iter().find(|s| s.key == *k).cloned())
        .collect();
    let draft = RwSignal::new(BTreeMap::<String, String>::new());
    let clear = RwSignal::new(BTreeSet::<String>::new());
    let err = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let rows2 = rows.clone();
    let settings2 = settings.clone();
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let mut changes: BTreeMap<String, Option<String>> = BTreeMap::new();
        for (k, v) in draft.get_untracked() {
            let secret = rows2
                .iter()
                .find(|x| x.key == k)
                .map_or(false, |x| x.secret);
            if secret && v.trim().is_empty() {
                continue;
            } // an empty secret box keeps the stored one
            changes.insert(k, Some(v));
        }
        for k in clear.get_untracked() {
            changes.insert(k, None);
        }
        if changes.is_empty() {
            on_saved.run((settings2.clone(), vec![]));
            return;
        }
        busy.set(true);
        err.set(String::new());
        let rows3 = rows2.clone();
        spawn_local(async move {
            match save_asking(&changes).await {
                Ok(r) => {
                    draft.sset(Default::default());
                    clear.sset(Default::default());
                    let label = |k: &str| {
                        rows3
                            .iter()
                            .find(|x| x.key == k)
                            .map(|x| x.label.clone())
                            .unwrap_or(k.to_string())
                    };
                    say(
                        if r.changed.is_empty() {
                            "Nothing changed.".to_string()
                        } else {
                            format!(
                                "Saved: {}.",
                                if r.changed.len() == 1 {
                                    label(&r.changed[0])
                                } else {
                                    format!("{} settings", r.changed.len())
                                }
                            )
                        },
                        Tone::Ok,
                    );
                    on_saved.srun((r.settings, r.restart));
                }
                Err(x) => err.sset(x.message),
            }
            busy.sset(false);
        });
    };
    view! {
        <form on:submit=submit style="display: flex; flex-direction: column; gap: 12px">
            {rows.into_iter().map(|s| {
                let locked = s.source == "environment";
                let key = s.key.clone();
                let status = if locked { "Set by the server's environment".to_string() } else if s.source == "unreadable" { "Stored, but cannot be read (the key file changed): enter it again".into() } else if s.secret && s.source == "app" { format!("Set ({})", s.hint.clone().unwrap_or_default()) } else if s.secret { "Not set".into() } else { String::new() };
                let val = { let k = key.clone(); let secret = s.secret; let v = s.value.clone().unwrap_or_default(); move || draft.get().get(&k).cloned().unwrap_or(if secret { String::new() } else { v.clone() }) };
                let k1 = key.clone();
                let setd = move |e: web_sys::Event| { let v = value_of(&e); draft.update(|d| { d.insert(k1.clone(), v); }); };
                let control: AnyView = match &s.choices {
                    Some(ch) => { let v0 = s.value.clone().unwrap_or_default(); let ch = ch.clone();
                        view! { <select class="ss-input" disabled=locked prop:value=move || if locked { v0.clone() } else { val() } on:change=setd>
                            <option value="">"Not set"</option>{ch.into_iter().map(|c| view! { <option value=c.value.clone()>{c.label}</option> }).collect_view()}</select> }.into_any() }
                    None => { let ph = if locked { if s.secret { s.hint.clone().unwrap_or("set".into()) } else { s.value.clone().unwrap_or_default() } } else if s.secret && s.source == "app" { "Leave empty to keep it".into() } else { String::new() };
                        let shown = { let v = s.value.clone().unwrap_or_default(); let secret = s.secret; let val = val.clone(); move || if locked { if secret { String::new() } else { v.clone() } } else { val() } };
                        view! { <input class=if s.secret { "ss-input m" } else { "ss-input" } type=if s.secret { "password" } else { "text" } autocomplete=if s.secret { "new-password" } else { "off" } disabled=locked placeholder=ph prop:value=shown on:input=setd /> }.into_any() }
                };
                let k2 = key.clone(); let k3 = key.clone(); let k4 = key.clone();
                let clearable = s.secret && s.source == "app" && !locked;
                view! {
                    <label style="display: flex; flex-direction: column; gap: 4px">
                        <span class="ss-label">{s.label.clone()}{if s.restart { " · applies after a restart" } else { "" }}</span>
                        {control}
                        <span style="font-size: 12px; color: var(--muted)">{s.help.clone()}{if status.is_empty() { String::new() } else { format!(" {status}.") }}
                            {move || clearable.then(|| if clear.get().contains(&k2) {
                                let k = k3.clone(); view! { " Cleared when you save. "<button type="button" class="linkbtn" on:click=move |_| clear.update(|c| { c.remove(&k); })>"Keep it"</button> }.into_any()
                            } else { let k = k4.clone(); view! { " "<button type="button" class="linkbtn" on:click=move |_| clear.update(|c| { c.insert(k.clone()); })>"Clear it"</button> }.into_any() })}
                        </span>
                    </label> }
            }).collect_view()}
            {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="color: var(--bad-ink); font-size: 13px">{e}</div> }) }}
            <div><button class="ss-btn ss-btn-primary" type="submit" disabled=move || busy.get()>{move || if busy.get() { "Saving…" } else { submit_label }}</button></div>
        </form>
    }
}
