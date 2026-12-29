//! How far a job or a goal is, in percent. `behind` is a paler reach behind it (styles.css: worked, not confirmed).
use leptos::prelude::*;

#[component]
pub fn Progress(
    #[prop(into)] value: Signal<f64>,
    #[prop(optional, into)] behind: Option<Signal<f64>>,
    /// the track: its height and color where they are not Stylesheet's
    #[prop(optional)]
    style: &'static str,
    /// more style for the filled part
    #[prop(optional)]
    fill: &'static str,
) -> impl IntoView {
    view! { <div class="ss-progress" style=style>
    {behind.map(|b| view! { <div class="ss-progress-behind" style=move || format!("width: {}%", b.get())></div> })}
    <div style=move || format!("width: {}%; {fill}", value.get())></div></div> }
}
