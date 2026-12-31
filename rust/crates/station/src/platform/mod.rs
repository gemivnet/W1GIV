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
    /// Hold off sleep while `on`. When the computer goes to sleep or the user logs off all the same, the radio behind the
    /// rigctld on `rig_port` is switched to receive. (Linux: install-station.sh's sleep hook does the second part; a
    /// container cannot hold off the host's sleep.)
    async fn power(&self, _on: bool, _rig_host: &str, _rig_port: u16) {}
    async fn hold(&self, tick: bool) -> Result<Option<bool>>;
    async fn set_tx_df(&self, hz: u32) -> Result<String>;
    /// Start the receive capture: "" when it started, else why not.
    async fn noise_start(&self, device: &str) -> Result<String>;
    async fn noise_drain(&self) -> Result<NoiseDrain>;
    async fn noise_stop(&self) -> Result<()>;
    /// Restart the radio's USB sound card (it can stop sending audio while still listed as working): Some("") once
    /// asked, Some(why) when it cannot be, None where there is no such thing (only Windows has it, through a task an
    /// administrator set up once: station/windows/allow-sound-card-restart.ps1).
    async fn restart_sound_card(&self) -> Option<String> {
        None
    }
    /// Whether restart_sound_card can do anything here: without it nothing is closed for it.
    fn can_restart_sound_card(&self) -> bool {
        false
    }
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

/// WSJT-X's main window by its title ("WSJT-X  v3.0.2 ..."), not the Wide Graph or another of its windows.
pub fn main_window_title(title: &str) -> bool {
    title
        .strip_prefix("WSJT-X")
        .is_some_and(|r| r.starts_with(char::is_whitespace) && r.trim_start().starts_with('v'))
}

/// Halt Tx in every WSJT-X main window. `press` answers false when that window has no Halt Tx button. A window that
/// fails does not keep the others from being halted; its error is what comes back afterwards, so the Halt is retried.
pub fn halt_windows<W>(windows: &[W], mut press: impl FnMut(&W) -> Result<bool>) -> Result<String> {
    let mut failed = None;
    let mut pressed = false;
    for w in windows {
        match press(w) {
            Ok(p) => pressed |= p,
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    match failed {
        Some(e) => Err(e),
        None if pressed => Ok("pressed".into()),
        None => Ok("no WSJT-X window".into()),
    }
}

/// 80 samples of silence at 8 kHz, mono, 16 bit: what a player is given to open its device with.
pub fn silent_wav() -> Vec<u8> {
    let mut b = vec![];
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&196u32.to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32, 0x0001_0001, 8000, 16_000, 0x0010_0002] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&160u32.to_le_bytes());
    b.resize(b.len() + 160, 0);
    b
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

/// The computer is going to sleep, or the user is logging off: 'T 0' to rigctld, and its answer waited for a moment so
/// that it is out before the computer stops. Plain blocking calls: this runs inside the system's notice.
pub fn notice_unkey(port: u16) -> bool {
    notice_unkey_at("127.0.0.1", port)
}

pub fn notice_unkey_at(host: &str, port: u16) -> bool {
    use std::io::{Read, Write};
    use std::time::Duration;
    let wait = Duration::from_secs(1);
    let Ok(ip) = host.parse::<std::net::IpAddr>() else {
        return false;
    };
    let addr = std::net::SocketAddr::new(ip, port);
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, wait) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(wait));
    let _ = s.set_write_timeout(Some(wait));
    let mut answer = [0u8; 64];
    s.write_all(b"T 0\n").is_ok()
        && s.read(&mut answer)
            .is_ok_and(|n| answer[..n].starts_with(b"RPRT 0"))
}

/// Run by the Windows app (unelevated) to restart the radio's sound card: it starts the task
/// station/windows/allow-sound-card-restart.ps1 registered and waits for the task's own result, since `schtasks /run`
/// returns as soon as a task has started. The same text as `CARD_SCRIPT` in station/src/platform/soundcard.ts.
pub const CARD_SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$p = '\W1GIV\'; $n = 'Restart radio sound card'
try { $t = Get-ScheduledTask -TaskPath $p -TaskName $n } catch { 'missing'; exit }
$before = (Get-ScheduledTaskInfo -InputObject $t).LastRunTime
& "$env:SystemRoot\System32\schtasks.exe" /run /tn "$p$n" | Out-Null
if ($LASTEXITCODE -ne 0) { "notstarted $LASTEXITCODE"; exit }
$end = (Get-Date).AddSeconds(90)
do {
  Start-Sleep -Milliseconds 500
  $t = Get-ScheduledTask -TaskPath $p -TaskName $n
  $i = Get-ScheduledTaskInfo -InputObject $t
  $done = ($t.State -ne 'Running') -and ($i.LastRunTime -ne $before)
} until ($done -or ((Get-Date) -gt $end))
if ($done) { "result $($i.LastTaskResult)" } else { 'timeout' }
"#;

/// What [`CARD_SCRIPT`] printed: "" when the sound card was restarted, else why not (soundcard.ts `cardResult`).
pub fn card_result(out: &str) -> String {
    let s = out.trim();
    let num = |p: &str| {
        s.strip_prefix(p).filter(|n| {
            !n.is_empty()
                && n.trim_start_matches('-')
                    .bytes()
                    .all(|b| b.is_ascii_digit())
        })
    };
    if s == "missing" {
        return "not set up: run allow-sound-card-restart.ps1 once as administrator".into();
    }
    if s == "timeout" {
        return "the restart had not finished after 90 s".into();
    }
    if let Some(n) = num("notstarted ") {
        return format!("the task did not start (schtasks ended with {n})");
    }
    let Some(code) = num("result ").and_then(|n| n.parse::<i64>().ok()) else {
        let said: String = s
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        return format!(
            "the task could not be checked: {}",
            if said.is_empty() { "no answer" } else { &said }
        );
    };
    match code {
        0 => String::new(),
        3010 => {
            "Windows wants the computer restarted before the device can be (pnputil 3010)".into()
        }
        _ => format!(
            "pnputil ended with {code}: if the radio is on another USB port now, run allow-sound-card-restart.ps1 again"
        ),
    }
}
