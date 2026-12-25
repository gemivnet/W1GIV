//! The station clock: UTC, HH:MM:SS, big. Logs, FT8 periods and skeds all run on UTC.
use crate::util::*;
use leptos::prelude::*;

#[component]
pub fn UtcClock(
    #[prop(default = 30)] size: u32,
    #[prop(default = true)] label: bool,
) -> impl IntoView {
    let now = RwSignal::new(js_sys::Date::new_0());
    // tick on the second boundary so the display never lags a whole second
    every(250, move || now.set(js_sys::Date::new_0()));
    let hms = move || {
        let d = now.get();
        format!(
            "{:02}:{:02}:{:02}",
            d.get_utc_hours(),
            d.get_utc_minutes(),
            d.get_utc_seconds()
        )
    };
    let day = move || {
        String::from(now.get().to_iso_string())
            .chars()
            .take(10)
            .collect::<String>()
    };
    view! {
        <div aria-label=move || format!("UTC {}", hms()) role="timer" style="line-height: 1">
            <div class="m" style=format!("font-size: {size}px; font-weight: 700; letter-spacing: -0.02em; font-variant-numeric: tabular-nums")>{hms}</div>
            {label.then(|| view! { <div style="font-size: 11px; color: var(--muted); margin-top: 4px; letter-spacing: 0.04em">"UTC · "{day}</div> })}
        </div>
    }
}
