//! Under the station clock: while the active radio transmits, its own meters as three bars.
use crate::api::rigs::{RigState, use_rig_state};
use leptos::prelude::*;

#[component]
fn Bar(label: &'static str, value: String, frac: f64, color: String) -> impl IntoView {
    let w = (frac * 100.0).clamp(2.0, 100.0);
    view! {
        <div style="display: grid; grid-template-columns: 34px 1fr auto; gap: 6px; align-items: center; font-size: 11.5px">
            <span style="font-weight: 700; color: var(--tx-ink); opacity: 0.85">{label}</span>
            <div style="height: 6px; border-radius: 3px; background: var(--tx-track); overflow: hidden"><div style=format!("height: 100%; width: {w}%; background: {color}; border-radius: 3px")></div></div>
            <span style="font-family: var(--font-mono); font-weight: 600; color: var(--tx-ink); min-width: 62px; text-align: right">{value}</span>
        </div>
    }
}
fn num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

#[component]
pub fn TxMeter(#[prop(optional)] compact: bool) -> impl IntoView {
    let s = use_rig_state("active");
    move || {
        let s: RigState = s
            .get()
            .filter(|s| s.status == "online" && s.ptt == Some(true))?;
        let swr = s.swr;
        let swr_color = match swr {
            None => "var(--tx-ink)",
            Some(x) if x >= 3.0 => "var(--tx-bad)",
            Some(x) if x >= 2.0 => "var(--tx-warn)",
            _ => "var(--tx-ok)",
        };
        let max = match (s.power, s.power_level) {
            (Some(p), Some(l)) if p != 0.0 && l != 0.0 => Some((p / l).round()),
            _ => None,
        };
        let out = s.fwd.or(s.power);
        Some(if compact {
            let t = format!(
                "TX{}{}",
                out.map(|o| format!(" {} W", num(o))).unwrap_or_default(),
                swr.map(|x| format!(" · SWR {x:.1}")).unwrap_or_default()
            );
            view! { <div role="status" aria-label="Transmitting" style="background: var(--tx-box); color: var(--tx-ink); border-radius: var(--radius-md); padding: 2px 8px; font-size: 12px; font-weight: 600; font-family: var(--font-mono); white-space: nowrap">{t}</div> }.into_any()
        } else {
            let pwr = out
                .map(|o| {
                    format!(
                        "{}{} W",
                        num(o),
                        max.map(|m| format!(" / {}", num(m))).unwrap_or_default()
                    )
                })
                .unwrap_or("–".into());
            view! {
                <div role="status" aria-label="Transmitting" style="background: var(--tx-box); border-radius: var(--radius-lg); padding: 7px 10px; display: flex; flex-direction: column; gap: 4px">
                    <div style="color: var(--tx-ink); font-size: 12px; font-weight: 700; letter-spacing: 1px">"● Transmitting"</div>
                    <Bar label="PWR" value=pwr frac=match (out, max) { (Some(o), Some(m)) => o / m, _ => 0.0 } color="var(--tx-ink)".into() />
                    <Bar label="SWR" value=swr.map(|x| format!("{x:.1}")).unwrap_or("–".into()) frac=swr.map(|x| (x - 1.0) / 2.0).unwrap_or(0.0) color=swr_color.into() />
                    <Bar label="ALC" value=s.alc.map(|a| format!("{}%", (a * 100.0).round())).unwrap_or("–".into()) frac=s.alc.unwrap_or(0.0) color="var(--tx-ink)".into() />
                </div>
            }.into_any()
        })
    }
}
