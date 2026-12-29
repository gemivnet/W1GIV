//! A small mark of status. Words beside it always say the same thing.
use leptos::prelude::*;

#[component]
pub fn Dot(
    #[prop(into)] color: Signal<String>,
    #[prop(default = 8)] size: u32,
    #[prop(optional)] style: &'static str,
) -> impl IntoView {
    view! { <span class="ss-dot" style=move || format!("width: {size}px; height: {size}px; background: {}; {style}", color.get())></span> }
}
