//! The radio's receive audio as a live level, from what the station app hears on the radio's USB sound card
//! (`GET /api/noise/audio`, one poll every 2 s for the whole app). The meter on Digital and the dot in the top bar say
//! at once when the sound card stops sending audio while the PC still reports: then WSJT-X decodes nothing, and only
//! turning the radio off and on brings it back.
use crate::api::noise::{self as nz, AudioLive};
use crate::components::ss::Dot;
use crate::util::every;
use leptos::prelude::*;
use leptos::task::spawn_local;

#[derive(Clone, Copy)]
pub struct RxAudio(pub RwSignal<Option<AudioLive>>);

/// Mounted once, in the shell.
pub fn provide_rx_audio() {
    let s = RwSignal::new(None::<AudioLive>);
    let load = move || {
        spawn_local(async move {
            if let Ok(x) = nz::live(1).await {
                s.try_set(Some(x));
            }
        })
    };
    load();
    every(2000, load);
    provide_context(RxAudio(s));
}

/// What the audio does now.
#[derive(Clone, Debug, PartialEq)]
pub enum Rx {
    /// No answer yet.
    Unknown,
    /// The PC sends no levels: the radio is off, or the station app is not running or cannot listen.
    Off(String),
    /// The PC reports, and the sound card has sent nothing for this many seconds (None: over a minute).
    Dead(Option<f64>),
    /// We transmit: the receive audio is not read.
    Tx,
    Live {
        db: f64,
        clipped: bool,
    },
}

/// A gap this long between the PC's last report and its last level is no audio (levels come every second).
const DEAD_MS: f64 = 8_000.0;

pub fn rx_of(x: Option<&AudioLive>) -> Rx {
    let Some(x) = x else { return Rx::Unknown };
    match x.helper.as_str() {
        "live" => {}
        "error" => {
            return Rx::Off(format!(
                "The PC cannot listen to the radio: {}",
                x.error.clone().unwrap_or_default()
            ));
        }
        _ => {
            return Rx::Off(
                "No audio levels from the PC beside the radio: the radio is off or the station app is not running"
                    .into(),
            );
        }
    }
    // both times are the server's: no clock of this browser comes into it
    let reported = x
        .last_at
        .as_deref()
        .map(js_sys::Date::parse)
        .filter(|t| !t.is_nan());
    let Some(last) = x.series.last() else {
        return Rx::Dead(None);
    };
    let gap = reported.map_or(0.0, |r| (r - last.t).max(0.0));
    if gap > DEAD_MS {
        return Rx::Dead(Some(gap / 1000.0));
    }
    if last.tx {
        return Rx::Tx;
    }
    Rx::Live {
        db: x.now.unwrap_or(last.db),
        clipped: last.clipped,
    }
}

fn dead_words(secs: Option<f64>) -> String {
    match secs {
        Some(s) if s < 90.0 => format!("No receive audio for {} s", s.round()),
        Some(s) if s < 3600.0 => format!("No receive audio for {} min", (s / 60.0).round()),
        _ => "No receive audio for over a minute".into(),
    }
}
const DEAD_TIP: &str = "The radio's USB sound card sends no receive audio, so WSJT-X decodes nothing. Restarting WSJT-X does not help: turn the radio off and on.";

/// The bar's share for a level in dB of full scale: -90 empty, -10 full.
fn frac(db: f64) -> f64 {
    ((db + 90.0) / 80.0).clamp(0.02, 1.0)
}

/// The meter on Digital, beside WSJT-X's status.
#[component]
pub fn RxMeter() -> impl IntoView {
    let Some(RxAudio(s)) = use_context::<RxAudio>() else {
        return ().into_any();
    };
    (move || match rx_of(s.get().as_ref()) {
        Rx::Unknown => ().into_any(),
        Rx::Off(why) => view! { <span class="ss-tag" title=why style="color: var(--muted)">"RX audio: no levels"</span> }.into_any(),
        Rx::Dead(secs) => view! { <span class="ss-tag ss-bad" role="alert" title=DEAD_TIP><Dot color="var(--bad-ink)" size=6 />{dead_words(secs)}</span> }.into_any(),
        Rx::Tx => view! { <span class="ss-tag" title="Transmitting: the receive audio is read again after">"RX audio: TX"</span> }.into_any(),
        Rx::Live { db, clipped } => {
            let color = if clipped { "var(--bad-ink)" } else { "var(--good-ink)" };
            let tip = if clipped {
                "The receive audio reaches full scale (clipped): turn the radio's USB audio level or the PC's recording level down".to_string()
            } else {
                format!("The radio's receive audio now, {db:.1} dB of full scale: the noise under any signals, once a second. The Noise page shows the last 10 minutes.")
            };
            view! {
                <span role="meter" aria-label="Receive audio level" aria-valuemin="-90" aria-valuemax="-10" aria-valuenow=format!("{db:.1}") title=tip
                    style="display: inline-flex; align-items: center; gap: 6px; font-size: 12px; white-space: nowrap">
                    <span style="color: var(--muted)">"RX audio"</span>
                    <span style="width: 64px; height: 6px; border-radius: 3px; background: var(--line); overflow: hidden; display: inline-block">
                        <span style=format!("display: block; height: 100%; width: {:.0}%; background: {color}; border-radius: 3px; transition: width 0.4s", frac(db) * 100.0)></span>
                    </span>
                    <span class="m" style="min-width: 54px">{format!("{db:.1} dB")}{if clipped { " clipped" } else { "" }}</span>
                </span>
            }.into_any()
        }
    }).into_any()
}

/// The top bar's dot (`labeled`: under the sidebar clock, with words): green while audio comes, red when it stops,
/// nothing while the radio is off.
#[component]
pub fn RxDot(#[prop(optional)] labeled: bool) -> impl IntoView {
    let Some(RxAudio(s)) = use_context::<RxAudio>() else {
        return ().into_any();
    };
    (move || match rx_of(s.get().as_ref()) {
        Rx::Unknown | Rx::Off(_) => ().into_any(),
        Rx::Dead(secs) => view! {
            <span role="alert" aria-label=dead_words(secs) title=format!("{}. {DEAD_TIP}", dead_words(secs))
                style="display: inline-flex; align-items: center; gap: 4px; font-size: 12px; font-weight: 600; color: var(--bad-ink); white-space: nowrap">
                <Dot color="var(--bad-ink)" size=8 />"No RX audio"
            </span>
        }.into_any(),
        Rx::Tx => view! { <span title="RX audio: transmitting" style="display: inline-flex; align-items: center; gap: 6px; font-size: 12px; color: var(--muted)"><Dot color="var(--muted)" size=8 />{labeled.then_some("RX audio: TX")}</span> }.into_any(),
        Rx::Live { db, clipped } => {
            let (color, t) = if clipped { ("var(--warn-ink)", format!("RX audio clipped, {db:.1} dB")) } else { ("var(--good-ink)", format!("RX audio {db:.1} dB")) };
            view! { <span role="img" aria-label=t.clone() title=t.clone() style="display: inline-flex; align-items: center; gap: 6px; font-size: 12px; color: var(--muted); white-space: nowrap"><Dot color=color size=8 />{labeled.then(|| t.clone())}</span> }.into_any()
        }
    }).into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::noise::AudioPoint;
    fn live(series: Vec<(f64, f64, bool, bool)>, last_at: &str) -> AudioLive {
        AudioLive {
            helper: "live".into(),
            last_at: Some(last_at.into()),
            series: series
                .into_iter()
                .map(|(t, db, tx, clipped)| AudioPoint { t, db, tx, clipped })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn words() {
        assert_eq!(dead_words(Some(30.0)), "No receive audio for 30 s");
        assert_eq!(dead_words(Some(300.0)), "No receive audio for 5 min");
        assert_eq!(dead_words(None), "No receive audio for over a minute");
        assert!(frac(-200.0) > 0.0 && frac(0.0) == 1.0);
        assert!(matches!(rx_of(None), Rx::Unknown));
        let mut x = live(vec![], "2026-01-01T00:00:00Z");
        x.helper = "silent".into();
        assert!(matches!(rx_of(Some(&x)), Rx::Off(_)));
    }
}
