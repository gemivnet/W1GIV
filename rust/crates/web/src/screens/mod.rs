//! One module per screen (web/src/screens). A screen not ported yet shows `NotPorted`.
use leptos::prelude::*;
pub mod antenna_lab;
pub mod awards;
pub mod contest;
pub mod digital;
pub mod grids;
pub mod logbook;
pub mod memories;
pub mod nets;
pub mod noise;
pub mod operate;
pub mod performance;
pub mod qsl;
pub mod qso_detail;
pub mod rigs;
pub mod rules;
pub mod satellites;
pub mod scanner;
pub mod settings;
pub mod setup;
pub mod spots;
pub mod station;
pub mod stations;
pub mod tune;

#[component]
pub fn NotPorted(name: &'static str) -> impl IntoView {
    view! { <div class="ss-empty">{name}" is not ported to the Rust app yet: the React app at / has it."</div> }
}
pub fn qso_detail(id: i64) -> AnyView {
    view! { <qso_detail::QsoDetail id=id /> }.into_any()
}
