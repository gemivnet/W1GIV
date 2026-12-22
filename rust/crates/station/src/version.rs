//! The station app's version: put in by the build (`W1GIV_STATION_VERSION` at compile time, from the release's
//! version), else "0.0.0-dev" as the script had it.
pub const VERSION: &str = match option_env!("W1GIV_STATION_VERSION") {
    Some(v) => v,
    None => "0.0.0-dev",
};
