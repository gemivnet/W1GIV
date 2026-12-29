//! A label over its control.
use leptos::prelude::*;

/// `style` places it in the page's row or grid. The children are built once: read signals inside closures there.
#[component]
pub fn Field(
    #[prop(into)] label: String,
    #[prop(optional, into)] style: String,
    children: Children,
) -> impl IntoView {
    view! { <label class="ss-field" style=style><span class="ss-label">{label}</span>{children()}</label> }
}
