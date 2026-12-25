//! What is half typed in a form, kept for this tab: leaving the page and coming back finds it again (web/src/components/log/draft.ts).
use crate::util::*;
use leptos::prelude::*;
use serde::{Serialize, de::DeserializeOwned};

/// A signal that remembers in sessionStorage under `key` (no key: a plain signal).
pub fn use_draft<T: Serialize + DeserializeOwned + Clone + Send + Sync + 'static>(
    key: Option<String>,
    init: impl FnOnce() -> T,
) -> RwSignal<T> {
    let start = key
        .as_ref()
        .and_then(|k| session_get(&format!("draft.{k}")))
        .and_then(|s| serde_json::from_str::<T>(&s).ok())
        .unwrap_or_else(init);
    let sig = RwSignal::new(start);
    if let Some(k) = key {
        Effect::new(move |_| {
            let v = sig.get();
            session_set(
                &format!("draft.{k}"),
                serde_json::to_string(&v).ok().as_deref(),
            );
        });
    }
    sig
}
