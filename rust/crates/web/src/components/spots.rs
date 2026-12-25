//! Shared by Spots, Awards and Satellites (web/src/components/spots/*): where "Work" leads, and the Tune and Work buttons.
use crate::{
    api::{
        self,
        rigs::{self, Rig, rig_control_why, set_active_rig, spot_tune},
        spots::{Spot, spot_freq},
    },
    router::go,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// /?call=K9ZZA&freq=14.074&mode=FT8: freq in MHz. What is not known is left out.
pub fn log_form_url(call: &str, hz: Option<i64>, mode: &str) -> String {
    let mut q: Vec<(&str, String)> = vec![];
    if !call.trim().is_empty() {
        q.push(("call", call.trim().to_uppercase()));
    }
    if let Some(h) = hz.filter(|h| *h != 0) {
        q.push((
            "freq",
            format!("{}", ((h as f64 / 1e6) * 1e6).round() / 1e6),
        ));
    }
    if !mode.trim().is_empty() {
        q.push(("mode", mode.trim().to_uppercase()));
    }
    format!("/{}", api::query(&q))
}
/// A spot (kHz) in the log form, on the dial frequency Tune would set.
pub fn spot_log_url(call: &str, khz: f64, mode: &str) -> String {
    log_form_url(call, Some(spot_tune(khz, mode).freq), mode)
}

/// Why a tune did not happen, in words.
pub fn tune_failed(e: &api::ApiError, f: &str, call: &str) -> String {
    let real = if !e.message.is_empty() && !e.message.starts_with("HTTP ") {
        e.message.clone()
    } else {
        String::new()
    };
    if e.status == 0 {
        return format!("Could not reach the w1giv server, so {f} for {call} was not sent.");
    }
    if e.status == 422 {
        return if real.is_empty() {
            "The rig is busy with another job.".into()
        } else {
            real
        };
    }
    if e.status == 404 {
        return format!("No active rig, so {f} was not sent. Pick one on the Rigs page.");
    }
    if e.status == 400 {
        return format!(
            "{f} was not sent: {}.",
            if real.is_empty() {
                "the active rig is not under rig control".into()
            } else {
                real
            }
        );
    }
    format!(
        "The radio did not answer{}, so {f} for {call} was not sent.",
        if real.is_empty() {
            String::new()
        } else {
            format!(" ({real})")
        }
    )
}

#[derive(Clone, Copy)]
pub struct TuneWork {
    pub rigs: Load<Vec<Rig>>,
}
impl TuneWork {
    /// Why Tune is off ('' when it works).
    pub fn no_ctl(&self) -> String {
        self.rigs
            .state
            .get()
            .data
            .map(|r| rig_control_why(r.iter().find(|x| x.active)))
            .unwrap_or_default()
    }
    pub fn tune(&self, call: String, khz: f64, mode: String) {
        if !self.no_ctl().is_empty() {
            return;
        }
        spawn_local(async move {
            let t = spot_tune(khz, &mode);
            match set_active_rig(&t).await {
                Ok(_) => say(
                    format!(
                        "Tuned to {}{} for {}.",
                        spot_freq(khz),
                        t.mode.map(|m| format!(" {m}")).unwrap_or_default(),
                        call
                    ),
                    Tone::Ok,
                ),
                Err(e) => say(tune_failed(&e, &spot_freq(khz), &call), Tone::Warn),
            }
        });
    }
    pub fn work(&self, call: String, khz: f64, mode: String) {
        let url = spot_log_url(&call, khz, &mode);
        if !self.no_ctl().is_empty() {
            go(&url);
            return;
        } // set by hand: the log form still knows the call and frequency
        spawn_local(async move {
            let t = spot_tune(khz, &mode);
            // the form opens either way: a radio that did not move is said on the page it opens
            let r = set_active_rig(&t).await;
            go(&url);
            if let Err(e) = r {
                say(tune_failed(&e, &spot_freq(khz), &call), Tone::Warn);
            }
        });
    }
}
pub fn use_tune_work() -> TuneWork {
    TuneWork {
        rigs: use_load(|| rigs::list()),
    }
}

/// The Tune and Work buttons of one spot.
#[component]
pub fn TuneWorkButtons(
    tw: TuneWork,
    #[prop(into)] call: String,
    khz: f64,
    #[prop(into)] mode: String,
) -> impl IntoView {
    let (c1, c2, m1, m2, c3, c4) = (
        call.clone(),
        call.clone(),
        mode.clone(),
        mode,
        call.clone(),
        call,
    );
    let small = "height: 28px; padding: 0 9px; font-size: 12px";
    view! {
        <span style="display: inline-flex; gap: 6px">
            <button type="button" class="ss-btn" disabled=move || !tw.no_ctl().is_empty() title=move || { let w = tw.no_ctl(); if w.is_empty() { "Set the active rig to this frequency".to_string() } else { w } } style=small on:click=move |_| tw.tune(c1.clone(), khz, m1.clone()) aria-label=format!("Tune to {c3}")>"Tune"</button>
            <button type="button" class="ss-btn ss-btn-primary" title=move || if tw.no_ctl().is_empty() { "Tune the rig and open the log form for this station" } else { "Open the log form for this station" } style=small on:click=move |_| tw.work(c2.clone(), khz, m2.clone()) aria-label=format!("Work {c4}")>"Work"</button>
        </span>
    }
}
pub fn buttons_for(tw: TuneWork, s: &Spot) -> impl IntoView {
    view! { <TuneWorkButtons tw=tw call=s.call.clone() khz=s.freq mode=s.mode.clone() /> }
}
