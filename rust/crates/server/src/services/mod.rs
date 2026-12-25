//! The log services in Rust: the QRZ Logbook, Club Log, HamQTH and World Radio League syncs, their kicks and timers and
//! their run routes. Ports of `src/qrzlog/`, `src/clublog/`, `src/hamqth/`, `src/wrl/`, `src/kick.ts` and the run
//! routes of `src/server.ts`. It runs only when `W1GIV_RUST_OWNS` names `services` (which needs `sync` too).
//!
//! Like the LoTW side, it is blocking code on its own threads: one SQLite connection per run, `reqwest::blocking`.

pub mod clublog;
pub mod common;
pub mod hamqth;
pub mod job;
pub mod qrz;
pub mod wrl;
