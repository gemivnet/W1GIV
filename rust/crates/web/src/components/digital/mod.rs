//! The Digital page's parts (web/src/components/digital/*).
use crate::api::{ApiError, ApiResult};
use crate::ui::{Tone, say};
use leptos::task::spawn_local;
use std::future::Future;

pub mod alerts;
pub mod band_activity;
pub mod bar;
pub mod css;
pub mod held;
pub mod hooks;
pub mod logic;
pub mod panels;
pub mod passband;
pub mod popovers;
pub mod qso_card;
pub mod session;
pub mod sstv;
pub mod strip;

/// What a failed request says (Digital.tsx `act`).
pub fn failure_text(e: &ApiError) -> String {
    let lower = e.message.to_lowercase();
    if e.status == 403 || lower.contains("403") || lower.contains("forbidden") {
        "Refused (403): the server takes changes only from the home network, and this browser is coming in through Tailscale (the Pi), so nothing was sent.".into()
    } else if e.status == 0 {
        "Could not reach the server, so nothing was sent.".into()
    } else {
        e.message.clone()
    }
}
/// Run a request, then say what it did: the text from `ok` (given the answer), or why it failed. Resolves either
/// way, as Digital.tsx's `act` does.
pub async fn act_async<T>(fut: impl Future<Output = ApiResult<T>>, ok: impl FnOnce(&T) -> String) {
    match fut.await {
        Ok(v) => say(ok(&v), Tone::Info),
        Err(e) => say(failure_text(&e), Tone::Warn),
    }
}
pub fn act<T: 'static>(
    fut: impl Future<Output = ApiResult<T>> + 'static,
    ok: impl FnOnce(&T) -> String + 'static,
) {
    spawn_local(act_async(fut, ok));
}
