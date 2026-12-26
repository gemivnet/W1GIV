//! What the station app needs from the computer it runs on. Windows (`windows/`) does it natively with the Win32
//! APIs (where `station/windows/host.ps1` used PowerShell and C#), Linux (`linux.rs`) through PulseAudio, AT-SPI and
//! /proc. Jobs only ever talk to this.
use crate::noise::NoiseBlock;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub mod host;
#[cfg(unix)]
pub mod linux;
#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SerialDevice {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
}

/// A Windows serial port's name as the Station page shows it: the device's friendly name, which ends with the port
/// already ("USB Serial Port (COM6)"), as host.ps1 sent it.
pub fn port_label(friendly: Option<&str>, port: &str) -> String {
    let base = friendly.filter(|f| !f.is_empty()).unwrap_or("Serial Port");
    let end = format!("({port})");
    if base.ends_with(&end) {
        base.to_string()
    } else {
        format!("{base} {end}")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Devices {
    pub serial: Vec<SerialDevice>,
    pub playback: Vec<String>,
    pub capture: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub cmd: String,
}

#[derive(Debug, Clone, Default)]
pub struct NoiseDrain {
    pub blocks: Vec<NoiseBlock>,
    pub device: String,
    pub error: String,
    pub idle_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct PlayState {
    pub playing: bool,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WsjtxInfo {
    pub exe: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VnaCommand {
    pub cmd: String,
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: u64,
}

#[async_trait::async_trait]
pub trait Platform: Send + Sync {
    /// `win32` or `linux`, as Node's `process.platform` said.
    fn name(&self) -> &'static str;
    fn wsjtx_image(&self) -> &'static str;
    fn rigctld_images(&self) -> Vec<&'static str>;

    async fn devices(&self) -> Result<Devices>;
    /// The radio's serial port is there and, when one is named, its sound card too.
    async fn radio_present(&self, port: &str, capture: Option<&str>) -> Result<bool>;
    async fn processes(&self, image: &str) -> Result<Vec<Proc>>;
    fn kill(&self, pid: u32);
    /// WSJT-X: where it is and the rigctld that comes with it (or hamlib's own).
    async fn find_wsjtx(&self, hint: Option<&str>) -> Result<Option<WsjtxInfo>>;
    async fn find_rigctld(&self, wsjtx_exe: Option<&str>) -> Result<Option<String>>;
    /// Start WSJT-X so it outlives this app (an update of the app must not close it).
    fn start_wsjtx(&self, exe: &str);
    /// Close WSJT-X so it saves its settings; force after wait_ms.
    async fn close_wsjtx(&self, wait_ms: u64) -> Result<String>;
    fn wsjtx_ini(&self) -> PathBuf;
    /// The radio sound card's playback level, 0 to 1, or -1 when the device is not there.
    async fn volume_get(&self, device: &str) -> Result<f64>;
    async fn volume_set(&self, device: &str, v: f64) -> Result<bool>;
    async fn press_enable_tx(&self) -> Result<String>;
    /// WSJT-X's Halt Tx: Enable Tx off, Tune off.
    async fn press_halt_tx(&self) -> Result<String>;
    async fn hold(&self, tick: bool) -> Result<Option<bool>>;
    async fn set_tx_df(&self, hz: u32) -> Result<String>;
    /// Start the receive capture: "" when it started, else why not.
    async fn noise_start(&self, device: &str) -> Result<String>;
    async fn noise_drain(&self) -> Result<NoiseDrain>;
    async fn noise_stop(&self) -> Result<()>;
    /// The receive audio noise_start opened, at 12 kHz (each 4 samples averaged), s16le, since the last call.
    async fn pcm_drain(&self) -> Result<Vec<u8>>;
    /// Play a WAV file (an SSTV picture) on the playback device: "" when it started, else why not. Keying is the app's.
    async fn play_start(&self, device: &str, path: &str) -> Result<String>;
    /// Before anything keys: "" when the playback device is there and the player can read the file, else why not.
    async fn play_check(&self, device: &str, path: &str) -> Result<String>;
    async fn play_state(&self) -> Result<PlayState>;
    async fn play_stop(&self) -> Result<()>;
    async fn vna_find(&self) -> Result<Option<String>>;
    async fn vna_run(&self, commands: &[VnaCommand]) -> Result<Vec<String>>;
    async fn vna_close(&self) -> Result<()>;
    /// A serial port for the CI-V bus: write `data`, then read for up to wait_ms or until the bytes read hold a frame
    /// starting with `until` through its FD. The port stays open between calls; serial_close lets it go.
    async fn serial_xfer(
        &self,
        port: &str,
        baud: u32,
        data: &[u8],
        wait_ms: u64,
        until: &[u8],
    ) -> Result<Vec<u8>>;
    async fn serial_close(&self, port: &str) -> Result<()>;
    fn close(&self);
}

/// The platform this build runs on.
pub fn native() -> std::sync::Arc<dyn Platform> {
    #[cfg(windows)]
    {
        std::sync::Arc::new(windows::WindowsPlatform::new())
    }
    #[cfg(unix)]
    {
        std::sync::Arc::new(linux::LinuxPlatform::new())
    }
}

/// A WAV as the players read it: (sample rate, where the samples start, how many bytes of them).
pub fn wav_data(f: &[u8]) -> Result<(u32, usize, usize)> {
    let bad = || anyhow::anyhow!("not a WAV file");
    if f.len() < 28 || &f[..4] != b"RIFF" || &f[8..12] != b"WAVE" {
        return Err(bad());
    }
    let word = |at: usize| u32::from_le_bytes([f[at], f[at + 1], f[at + 2], f[at + 3]]);
    let rate = word(24);
    let mut at = 12usize;
    while at + 8 <= f.len() {
        let size = word(at + 4) as usize;
        if &f[at..at + 4] == b"data" {
            let len = size.min(f.len() - at - 8);
            return if rate > 0 && len >= 2 {
                Ok((rate, at + 8, len))
            } else {
                Err(bad())
            };
        }
        at = at.saturating_add(8).saturating_add(size);
    }
    Err(bad())
}
