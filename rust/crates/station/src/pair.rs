//! Pairing: a one-time code from the server's Station page buys this computer its own token.
use crate::client::{Body, Client};
use crate::home::{Pairing, write_pairing};
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

/// The name the server shows: --name, else W1GIV_STATION_NAME (the Linux installer sets the host's name there, as the
/// container's own hostname is a container id), else this computer's name.
pub fn station_name(given: Option<&str>) -> String {
    station_name_with(
        given,
        std::env::var("W1GIV_STATION_NAME").ok().as_deref(),
        &gethostname::gethostname().to_string_lossy(),
    )
}

/// [`station_name`] with the environment variable and the computer's name handed in.
pub fn station_name_with(given: Option<&str>, env: Option<&str>, host: &str) -> String {
    if let Some(g) = given.map(str::trim).filter(|g| !g.is_empty()) {
        return g.to_string();
    }
    if let Some(e) = env.map(str::trim).filter(|e| !e.is_empty()) {
        return e.to_string();
    }
    host.to_string()
}

/// `process.platform`'s word for this computer.
pub fn node_platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

#[derive(Deserialize)]
struct PairAnswer {
    id: i64,
    token: String,
    name: String,
}

pub async fn pair(
    server: &str,
    code: &str,
    home: &Path,
    version: &str,
    name: &str,
) -> Result<String> {
    // the pairing is written here: find out it cannot be before the code is used up and the server lists a computer
    // that never got its token
    std::fs::create_dir_all(home)?;
    let probe = home.join(".write-test");
    std::fs::write(&probe, "")?;
    std::fs::remove_file(&probe)?;
    let c = Client::new(server, None);
    let r: PairAnswer = c.call("/api/station/pair", Body::Json(json!({ "code": code, "name": name, "version": version, "platform": node_platform() })), 10_000).await?;
    write_pairing(
        home,
        &Pairing {
            server: c.server.clone(),
            token: r.token,
            id: r.id,
            name: Some(r.name.clone()),
            paired_at: crate::log::iso_now(),
        },
    )?;
    Ok(format!("paired with {} as \"{}\"", c.server, r.name))
}
