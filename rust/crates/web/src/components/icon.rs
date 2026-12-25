//! Stroke icons from the design canvas (24px grid, one path each).
use leptos::prelude::*;

pub fn path(name: &str) -> &'static str {
    match name {
        "operate" => "M3 9h18v11H3z M7 9l10-5 M7 14h5 M16.5 14.5h.01",
        "digital" => "M2 12h3l2-6 4 12 3-9 2 3h6",
        "contest" => "M12 9v4l2.5 2 M9 2h6 M4 14a8 8 0 1 0 16 0a8 8 0 1 0 -16 0",
        "logbook" => "M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3z M5 17a3 3 0 0 1 3-3h11",
        "qsl" => "M3 6h18v12H3z M3 7l9 6 9-6",
        "awards" => "M12 3l2.6 5.6 6 .7-4.5 4.1 1.2 6L12 16.4l-5.3 3 1.2-6-4.5-4.1 6-.7z",
        "grids" => "M3 4h18v16H3z M9 4v16 M15 4v16 M3 9.3h18 M3 14.6h18",
        "rigs" => "M3 4h18v6H3z M3 14h18v6H3z M7 7h5 M7 17h5 M17 7h.01 M17 17h.01",
        "memories" => "M9 6h12 M9 12h12 M9 18h12 M4 6h.01 M4 12h.01 M4 18h.01",
        "scanner" => "M12 12l6-6 M4 12a8 8 0 1 0 16 0a8 8 0 1 0 -16 0 M8 12a4 4 0 0 1 4-4",
        "noise" => "M2 14l2-3 2 5 2-8 2 6 2-4 2 7 2-9 2 6 2-3 2 2",
        "lab" => "M12 10v11 M8 21h8 M12 10L5 3 M12 10l7-7 M8.5 6.5h7",
        "perf" => "M3 21h18 M4 17l5-6 4 3 7-9 M15 5h5v5",
        "tune" => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18 M12 12l4-5 M7 16h10",
        "stations" => "M12 21s-7-6.5-7-12a7 7 0 0 1 14 0c0 5.5-7 12-7 12z M12 7a2 2 0 1 0 0.01 0",
        "spots" => {
            "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0 M3 12h18 M12 3c3.5 3 3.5 15 0 18 M12 3c-3.5 3-3.5 15 0 18"
        }
        "sats" => "M10 8l6 6-3 3-6-6z M13 5l6 6 M5 13l6 6 M16 2l6 6 M2 16l6 6",
        "nets" => "M4 5h16v15H4z M4 10h16 M8 3v4 M16 3v4",
        "rules" => "M6 3h9l4 4v14H6z M14 3v5h5 M9 12h7 M9 16h7",
        "computer" => "M3 4h18v12H3z M8 20h8 M12 16v4",
        "settings" => "M4 6h9 M17 6h3 M4 12h3 M11 12h9 M4 18h11 M19 18h1 M15 4v4 M9 10v4 M17 16v4",
        "search" => "M10 4a6 6 0 1 0 0.01 0 M15 15l5 5",
        "chevron" => "M6 9l6 6 6-6",
        "menu" => "M4 6h16 M4 12h16 M4 18h16",
        "back" => "M15 18l-6-6 6-6",
        "external" => "M14 4h6v6 M20 4l-9 9 M18 14v6H4V6h6",
        "check" => "M5 12.5l4.5 4.5L19 7.5",
        "warning" => "M12 4l9 16H3z M12 10v4 M12 17h.01",
        _ => "",
    }
}

#[component]
pub fn Icon(
    name: &'static str,
    #[prop(default = 17)] size: u32,
    #[prop(optional, into)] color: Option<Signal<String>>,
    #[prop(default = 1.8)] width: f64,
) -> impl IntoView {
    view! {
        <svg width=size height=size viewBox="0 0 24 24" fill="none" stroke=move || color.map(|c| c.get()).unwrap_or_else(|| "currentColor".into()) stroke-width=width stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d=path(name) />
        </svg>
    }
}
