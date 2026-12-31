//! W1GIV core: pure logic with no I/O, shared by the server, the station app and the browser UI (it also builds for
//! `wasm32-unknown-unknown`). Every module ports a TypeScript module of the same name and keeps its behaviour,
//! edge cases included.
//!
//! - [`log`]: the pure part of the log's write model (stored text, defaults, upload checks, JavaScript's key order)
//! - [`adif`]: ADIF 3 reader and writer (lengths are bytes)
//! - [`qrzxml`]: QRZ XML replies
//! - [`qso`]: normalising a QSO, mode groups, the band plan, the 30-minute same-contact rule
//! - [`geo`]: Maidenhead locators, great-circle distance and bearing
//! - [`stations`]: which station a QSO belongs to
//! - [`contest`]: contest rules, scoring and Cabrillo
//! - [`qsl`]: paper QSL card routes and labels
//! - [`contests`]: the WA7BNM contest calendar feed (RSS text to contests)
//! - [`config`]: `stations.yaml` parsing and `QRZ_LOGBOOKS`
//! - [`privileges`]: US data and image privileges by license class
//! - [`digital`]: the sums behind the Digital page's advice
//! - [`sstv`]: SSTV modes, encoder, decoder and PNG writer
//! - [`station`]: what the server works out for the station app
//! - [`vna`]: NanoVNA scans: RF maths, antenna profiles, analysis, calibration and import
//! - [`sats`]: element sets, SGP4 as satellite.js computes it, passes, Doppler
//! - [`rigs`]: radio profiles, CHIRP CSV, memory library fields, antenna sweeps
//! - [`rules60`]: the US 60 m rules
//! - [`wsjtx`]: the WSJT-X link's codec and message rules, and the PSK Reporter upload packet

pub mod adif;
pub mod awards;
pub mod config;
pub mod contest;
pub mod contests;
pub mod digital;
pub mod dxcc;
pub mod geo;
pub mod hamalert;
pub mod jsutil;
pub mod log;
pub mod maps;
pub mod nets;
pub mod part97;
pub mod perf;
pub mod privileges;
pub mod psk;
pub mod qrzxml;
pub mod qsl;
pub mod qsl_card;
pub mod qsl_who;
pub mod qsl_words;
pub mod qso;
pub mod radio;
pub mod records;
pub mod rigs;
pub mod rules60;
pub mod sats;
pub mod sheets;
pub mod solar;
pub mod spots;
pub mod sstv;
pub mod station;
pub mod stations;
pub mod v8math;
pub mod vna;
pub mod wsjtx;

pub use adif::{AdifFile, AdifRecord};
pub use config::{Station, StationKind};
