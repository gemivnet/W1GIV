//! Linux (the headless station image, or any Linux desktop): PulseAudio for the radio's sound card, the AT-SPI helper
//! (station/linux/atspi.py) for the presses WSJT-X's UDP link cannot make, /dev/serial/by-id and sysfs for ports.
use super::host::LineHost;
use super::{Devices, NoiseDrain, Platform, PlayState, Proc, SerialDevice, VnaCommand, WsjtxInfo};
use crate::LockExt;
use crate::civ::civ_reply_in;
use crate::js_round;
use crate::noise::{NoiseMeter, RATE, now_ms};
use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::oneshot;

/// Run a command to its end, its stdout; an error when it cannot start, exits non-zero or takes over `timeout_ms`.
async fn run(cmd: &str, args: &[&str], timeout_ms: u64) -> Result<String> {
    let out = tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow!("{cmd} timed out"))??;
    if !out.status.success() {
        return Err(anyhow!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

/// USB ids of a tty, found by walking up its sysfs device path to the USB device.
fn usb_ids(tty: &str) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(mut d) = std::fs::canonicalize(format!("/sys/class/tty/{tty}/device")) else {
        return (None, None, None);
    };
    for _ in 0..6 {
        if d.as_os_str() == "/" {
            break;
        }
        if d.join("idVendor").exists() {
            let name = [
                read_trim(&d.join("manufacturer")),
                read_trim(&d.join("product")),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
            return (
                read_trim(&d.join("idVendor")).map(|s| s.to_uppercase()),
                read_trim(&d.join("idProduct")).map(|s| s.to_uppercase()),
                if name.is_empty() { None } else { Some(name) },
            );
        }
        if !d.pop() {
            break;
        }
    }
    (None, None, None)
}

pub fn serial_devices(by_id: &Path) -> Vec<SerialDevice> {
    let Ok(rd) = std::fs::read_dir(by_id) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let path = by_id.join(&n);
            let tty = std::fs::read_link(&path)
                .ok()
                .and_then(|l| {
                    by_id
                        .join(l)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            // `name: n` wins over the USB product name, as the TypeScript spread did
            let (vid, pid, _) = usb_ids(&tty);
            SerialDevice {
                path: path.to_string_lossy().into_owned(),
                name: Some(n),
                vid,
                pid,
            }
        })
        .collect()
}

/// atspi.py ships beside the program (/app in the image); from the source tree it is station/linux.
fn atspi_beside() -> String {
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("atspi.py")))
        .filter(|p| p.exists())
    {
        return beside.to_string_lossy().into_owned();
    }
    std::env::current_dir()
        .unwrap_or_default()
        .join("station")
        .join("linux")
        .join("atspi.py")
        .to_string_lossy()
        .into_owned()
}

#[derive(Deserialize, Clone)]
struct PaNode {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    volume: Option<HashMap<String, PaChannel>>,
}
#[derive(Deserialize, Clone)]
struct PaChannel {
    value_percent: Option<String>,
}

/// JavaScript's `parseFloat`: the number a string starts with.
fn parse_float(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        .last()
        .map(|(i, c)| i + c.len_utf8())?;
    (1..=end)
        .rev()
        .find_map(|n| s[..n].parse::<f64>().ok().filter(|v| v.is_finite()))
}

#[derive(Default)]
struct Capture {
    generation: u64,
    kill: Option<oneshot::Sender<()>>,
    device: String,
    error: String,
    meter: Arc<Mutex<NoiseMeter>>,
}

#[derive(Default)]
struct Player {
    generation: u64,
    kill: Option<oneshot::Sender<()>>,
    running: bool,
    error: String,
}

/// The CI-V bus's open ports by name, with the baud each was opened at.
type SerialPorts = HashMap<String, (Arc<File>, u32)>;

pub struct LinuxPlatform {
    atspi_script: String,
    atspi: LineHost,
    atspi_halt: LineHost,
    cap: Arc<Mutex<Capture>>,
    play: Arc<Mutex<Player>>,
    vna: Arc<Mutex<Option<File>>>,
    serial: Arc<Mutex<SerialPorts>>,
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxPlatform {
    pub fn new() -> LinuxPlatform {
        let script = std::env::var("W1GIV_STATION_ATSPI").unwrap_or_else(|_| atspi_beside());
        let mk = |label: &str| LineHost::new(label, "python3", &["-I", &script], &[]);
        LinuxPlatform {
            atspi: mk("atspi"),
            atspi_halt: mk("atspi-halt"),
            atspi_script: script.clone(),
            cap: Arc::new(Mutex::new(Capture::default())),
            play: Arc::new(Mutex::new(Player::default())),
            vna: Arc::new(Mutex::new(None)),
            serial: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn atspi_script(&self) -> &str {
        &self.atspi_script
    }

    async fn pa(&self, kind: &str) -> Vec<PaNode> {
        match run("pactl", &["-f", "json", "list", kind], 10_000).await {
            // one odd node must not hide the others
            Ok(t) => serde_json::from_str::<Vec<Value>>(&t)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect(),
            Err(_) => vec![],
        }
    }
    async fn sink(&self, device: &str) -> Option<PaNode> {
        let l = self.pa("sinks").await;
        let d = device.to_lowercase();
        l.iter()
            .find(|s| s.name == device)
            .or_else(|| l.iter().find(|s| s.description.to_lowercase().contains(&d)))
            .cloned()
    }
    async fn source(&self, device: &str) -> Option<PaNode> {
        let l = self.pa("sources").await;
        let d = device.to_lowercase();
        l.iter()
            .find(|s| s.name == device)
            .or_else(|| {
                l.iter().find(|s| {
                    !s.name.ends_with(".monitor") && s.description.to_lowercase().contains(&d)
                })
            })
            .cloned()
    }

    fn ui_call(
        &self,
        host: &LineHost,
        cmd: &str,
        args: Value,
        timeout_ms: u64,
    ) -> impl std::future::Future<Output = Result<Value>> {
        host.call(cmd, args, timeout_ms)
    }

    fn procs(image: &str) -> Vec<Proc> {
        let mut out = vec![];
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return out;
        };
        for e in rd.flatten() {
            let d = e.file_name().to_string_lossy().into_owned();
            let Ok(pid) = d.parse::<u32>() else { continue };
            let Ok(raw) = std::fs::read(format!("/proc/{d}/cmdline")) else {
                continue;
            };
            let argv: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect();
            if argv
                .first()
                .is_some_and(|a| Path::new(a).file_name().is_some_and(|f| f == image))
            {
                out.push(Proc {
                    pid,
                    cmd: argv.join(" "),
                });
            }
        }
        out
    }

    fn signal(pid: u32, sig: i32) {
        // SAFETY: kill(2) with a pid number and a signal number touches no memory of ours.
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }

    fn stop_capture(&self) {
        let mut c = self.cap.locked();
        c.generation += 1;
        if let Some(k) = c.kill.take() {
            let _ = k.send(());
        }
    }
    fn stop_player(&self) {
        let mut p = self.play.locked();
        p.generation += 1;
        p.running = false;
        if let Some(k) = p.kill.take() {
            let _ = k.send(());
        }
    }
}

fn stty(port: &str, args: &[&str]) -> Result<()> {
    let mut a = vec!["-F", port];
    a.extend_from_slice(args);
    let st = std::process::Command::new("stty")
        .args(&a)
        .stdin(Stdio::null())
        .output()?;
    if !st.status.success() {
        return Err(anyhow!(
            "stty failed: {}",
            String::from_utf8_lossy(&st.stderr).trim()
        ));
    }
    Ok(())
}

fn open_tty(port: &str) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    Ok(std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(port)?)
}

#[async_trait::async_trait]
impl Platform for LinuxPlatform {
    fn name(&self) -> &'static str {
        "linux"
    }
    fn wsjtx_image(&self) -> &'static str {
        "wsjtx"
    }
    fn rigctld_images(&self) -> Vec<&'static str> {
        vec!["rigctld", "rigctld-wsjtx"]
    }

    async fn devices(&self) -> Result<Devices> {
        let (sinks, sources) = (self.pa("sinks").await, self.pa("sources").await);
        // PulseAudio names, not descriptions: WSJT-X (Qt on PulseAudio) stores and matches the name
        Ok(Devices {
            serial: serial_devices(Path::new("/dev/serial/by-id")),
            playback: sinks.iter().map(|s| s.name.clone()).collect(),
            capture: sources
                .iter()
                .filter(|s| !s.name.ends_with(".monitor"))
                .map(|s| s.name.clone())
                .collect(),
        })
    }
    async fn radio_present(&self, port: &str, capture: Option<&str>) -> Result<bool> {
        if port.is_empty() || !Path::new(port).exists() {
            return Ok(false);
        }
        match capture.filter(|c| !c.is_empty()) {
            Some(c) => Ok(self.source(c).await.is_some()),
            None => Ok(true),
        }
    }
    async fn processes(&self, image: &str) -> Result<Vec<Proc>> {
        Ok(Self::procs(image))
    }
    fn kill(&self, pid: u32) {
        Self::signal(pid, libc::SIGTERM);
    }

    async fn find_wsjtx(&self, hint: Option<&str>) -> Result<Option<WsjtxInfo>> {
        let exe = [
            hint.map(str::to_string),
            Some("/usr/bin/wsjtx".into()),
            Some("/usr/local/bin/wsjtx".into()),
        ]
        .into_iter()
        .flatten()
        .find(|p| !p.is_empty() && Path::new(p).exists());
        let Some(exe) = exe else { return Ok(None) };
        // not a Debian package: no version
        let version = run("dpkg-query", &["-W", "-f=${Version}", "wsjtx"], 5000)
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(Some(WsjtxInfo { exe, version }))
    }
    async fn find_rigctld(&self, _wsjtx_exe: Option<&str>) -> Result<Option<String>> {
        Ok([
            "/usr/bin/rigctld",
            "/usr/local/bin/rigctld",
            "/usr/bin/rigctld-wsjtx",
        ]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .map(str::to_string))
    }
    fn start_wsjtx(&self, exe: &str) {
        use std::os::unix::process::CommandExt;
        match std::process::Command::new(exe)
            .env("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
        {
            // reaped when it ends, so it never lingers as a zombie; it outlives this app all the same
            Ok(mut c) => {
                std::thread::spawn(move || {
                    let _ = c.wait();
                });
            }
            Err(e) => crate::log::log("wsjtx", &format!("could not start {exe}: {e}")),
        }
    }
    async fn close_wsjtx(&self, wait_ms: u64) -> Result<String> {
        let ps = Self::procs("wsjtx");
        if ps.is_empty() {
            return Ok("not running".into());
        }
        for p in &ps {
            self.kill(p.pid);
        }
        let until = Instant::now() + Duration::from_millis(wait_ms);
        while Instant::now() < until && !Self::procs("wsjtx").is_empty() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let left = Self::procs("wsjtx");
        for p in &left {
            Self::signal(p.pid, libc::SIGKILL);
        }
        Ok(if left.is_empty() {
            "closed"
        } else {
            "killed after waiting"
        }
        .into())
    }
    fn wsjtx_ini(&self) -> PathBuf {
        let home = std::env::var("HOME")
            .ok()
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("/root"));
        home.join(".config").join("WSJT-X.ini")
    }

    async fn volume_get(&self, device: &str) -> Result<f64> {
        let Some(s) = self.sink(device).await else {
            return Ok(-1.0);
        };
        let pcts: Vec<f64> = s
            .volume
            .iter()
            .flat_map(|v| v.values())
            .filter_map(|c| parse_float(c.value_percent.as_deref().unwrap_or("")))
            .collect();
        if pcts.is_empty() {
            return Ok(-1.0);
        }
        Ok(js_round(pcts.iter().sum::<f64>() / pcts.len() as f64 / 100.0 * 1000.0) / 1000.0)
    }
    async fn volume_set(&self, device: &str, v: f64) -> Result<bool> {
        let Some(s) = self.sink(device).await else {
            return Ok(false);
        };
        run(
            "pactl",
            &[
                "set-sink-volume",
                &s.name,
                &format!("{}%", js_round(v.clamp(0.0, 1.0) * 100.0)),
            ],
            10_000,
        )
        .await?;
        Ok(true)
    }

    async fn press_enable_tx(&self) -> Result<String> {
        Ok(self
            .ui_call(&self.atspi, "uia.enableTx", json!({}), 15_000)
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }
    // Halt has a helper of its own: it never waits behind another press
    async fn press_halt_tx(&self) -> Result<String> {
        Ok(self
            .ui_call(&self.atspi_halt, "uia.haltTx", json!({}), 10_000)
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }
    async fn hold(&self, tick: bool) -> Result<Option<bool>> {
        Ok(self
            .ui_call(&self.atspi, "uia.hold", json!({ "tick": tick }), 15_000)
            .await
            .ok()
            .and_then(|v| v.as_bool()))
    }
    async fn set_tx_df(&self, hz: u32) -> Result<String> {
        Ok(self
            .ui_call(&self.atspi, "uia.txdf", json!({ "hz": hz }), 15_000)
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    async fn noise_start(&self, device: &str) -> Result<String> {
        self.noise_stop().await?;
        let Some(src) = self.source(device).await else {
            let e = format!("no recording device named like '{device}'");
            self.cap.locked().error = e.clone();
            return Ok(e);
        };
        let meter = Arc::new(Mutex::new(NoiseMeter::new()));
        meter.locked().last_block = now_ms();
        let mut child = Command::new("parec")
            .args([
                &format!("--device={}", src.name),
                "--format=s16le",
                &format!("--rate={RATE}"),
                "--channels=1",
                "--raw",
                "--latency-msec=50",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let (ktx, krx) = oneshot::channel::<()>();
        let generation = {
            let mut c = self.cap.locked();
            c.generation += 1;
            c.device = src.description.clone();
            c.error = String::new();
            c.meter = meter.clone();
            c.kill = Some(ktx);
            c.generation
        };
        let mut out = child.stdout.take().unwrap();
        let m = meter.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16384];
            while let Ok(n) = out.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                m.locked().push(&buf[..n], now_ms());
            }
        });
        let cap = self.cap.clone();
        tokio::spawn(async move {
            let code = tokio::select! {
                st = child.wait() => st.ok().and_then(|s| s.code()),
                _ = krx => { let _ = child.kill().await; let _ = child.wait().await; return; }
            };
            let mut c = cap.locked();
            if c.generation == generation {
                c.kill = None;
                c.error = format!(
                    "parec stopped ({})",
                    code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
                );
            }
        });
        Ok(String::new())
    }
    async fn noise_drain(&self) -> Result<NoiseDrain> {
        let c = self.cap.locked();
        let mut m = c.meter.locked();
        Ok(NoiseDrain {
            blocks: m.drain(),
            device: c.device.clone(),
            error: c.error.clone(),
            idle_ms: now_ms() - m.last_block,
        })
    }
    async fn noise_stop(&self) -> Result<()> {
        self.stop_capture();
        Ok(())
    }
    async fn pcm_drain(&self) -> Result<Vec<u8>> {
        let c = self.cap.locked();
        Ok(c.meter.locked().drain_pcm())
    }

    async fn play_check(&self, device: &str, path: &str) -> Result<String> {
        let Some(s) = self.sink(device).await else {
            return Ok(format!("no playback device named like '{device}'"));
        };
        if let Err(e) = std::fs::read(path)
            .map_err(anyhow::Error::from)
            .and_then(|f| crate::platform::wav_data(&f))
        {
            return Ok(e.to_string());
        }
        // the device is opened as for a picture, with a hundredth of a second of silence
        Ok(open_sink(&s.name)
            .await
            .err()
            .map(|e| format!("the playback device did not open: {e}"))
            .unwrap_or_default())
    }

    async fn play_start(&self, device: &str, path: &str) -> Result<String> {
        self.play_stop().await?;
        let Some(s) = self.sink(device).await else {
            let e = format!("no playback device named like '{device}'");
            self.play.locked().error = e.clone();
            return Ok(e);
        };
        let mut child = Command::new("paplay")
            .args([&format!("--device={}", s.name), path])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let (ktx, krx) = oneshot::channel::<()>();
        let generation = {
            let mut p = self.play.locked();
            p.generation += 1;
            p.running = true;
            p.error = String::new();
            p.kill = Some(ktx);
            p.generation
        };
        let mut stderr = child.stderr.take().unwrap();
        let play = self.play.clone();
        tokio::spawn(async move {
            let mut err = String::new();
            let reader = async {
                let mut buf = [0u8; 512];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    err.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let keep: Vec<char> = err.chars().collect();
                    if keep.len() > 300 {
                        err = keep[keep.len() - 300..].iter().collect();
                    }
                }
            };
            let code = tokio::select! {
                st = async { reader.await; child.wait().await } => st.ok().and_then(|s| s.code()),
                _ = krx => { let _ = child.kill().await; let _ = child.wait().await; return; }
            };
            let mut p = play.locked();
            if p.generation == generation {
                p.running = false;
                p.kill = None;
                if code != Some(0) {
                    p.error = format!(
                        "paplay stopped ({}): {}",
                        code.map(|c| c.to_string()).unwrap_or_else(|| "null".into()),
                        err.trim()
                    );
                }
            }
        });
        Ok(String::new())
    }
    async fn play_state(&self) -> Result<PlayState> {
        let p = self.play.locked();
        Ok(PlayState {
            playing: p.running,
            error: p.error.clone(),
        })
    }
    async fn play_stop(&self) -> Result<()> {
        self.stop_player();
        Ok(())
    }

    async fn vna_find(&self) -> Result<Option<String>> {
        Ok(serial_devices(Path::new("/dev/serial/by-id"))
            .into_iter()
            .find(|d| d.vid.as_deref() == Some("0483") && d.pid.as_deref() == Some("5740"))
            .map(|d| d.path))
    }
    async fn vna_run(&self, commands: &[VnaCommand]) -> Result<Vec<String>> {
        let port = if self.vna.locked().is_none() {
            Some(
                self.vna_find()
                    .await?
                    .ok_or_else(|| anyhow!("the NanoVNA was unplugged"))?,
            )
        } else {
            None
        };
        let (vna, cmds) = (self.vna.clone(), commands.to_vec());
        tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
            let mut slot = vna.locked();
            let mut fresh = false;
            if slot.is_none() {
                let port = port.ok_or_else(|| anyhow!("the NanoVNA was unplugged"))?;
                stty(&port, &["115200", "raw", "-echo", "min", "0", "time", "1"])?;
                *slot = Some(open_tty(&port)?);
                fresh = true;
            }
            let res = (|| -> Result<Vec<String>> {
                let f = slot.as_mut().unwrap();
                let mut out = vec![];
                // a port just opened: get to a clean prompt first, whatever state the shell was left in
                if fresh {
                    let mut ok = false;
                    for _ in 0..3 {
                        if ok {
                            break;
                        }
                        f.write_all(b"\r")?;
                        ok = read_until(f, "ch>", 1500).is_ok();
                    }
                    if !ok {
                        return Err(anyhow!("the NanoVNA shell did not answer"));
                    }
                }
                for c in &cmds {
                    f.write_all(format!("{}\r", c.cmd).as_bytes())?;
                    out.push(read_until(f, "ch>", c.timeout_ms)?);
                }
                Ok(out)
            })();
            if res.is_err() {
                *slot = None;
            }
            res
        })
        .await?
    }
    async fn vna_close(&self) -> Result<()> {
        *self.vna.locked() = None;
        Ok(())
    }

    // the CI-V bus: `min 0 time 0` makes every read return at once (0 bytes when nothing is in), so waiting for a radio
    // never blocks the app's other jobs
    async fn serial_xfer(
        &self,
        port: &str,
        baud: u32,
        data: &[u8],
        wait_ms: u64,
        until: &[u8],
    ) -> Result<Vec<u8>> {
        let (map, port_s, data, until) = (
            self.serial.clone(),
            port.to_string(),
            data.to_vec(),
            until.to_vec(),
        );
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let existing = {
                let mut m = map.locked();
                if m.get(&port_s).is_some_and(|(_, b)| *b != baud) {
                    m.remove(&port_s);
                }
                m.get(&port_s).map(|(f, _)| f.clone())
            };
            let file = match existing {
                Some(f) => f,
                None => {
                    stty(
                        &port_s,
                        &[
                            &baud.to_string(),
                            "raw",
                            "-echo",
                            "cs8",
                            "-cstopb",
                            "-parenb",
                            "clocal",
                            "-crtscts",
                            "min",
                            "0",
                            "time",
                            "0",
                        ],
                    )?;
                    let f = Arc::new(open_tty(&port_s)?);
                    map.locked().insert(port_s.clone(), (f.clone(), baud));
                    f
                }
            };
            let res = (|| -> Result<Vec<u8>> {
                let mut buf = [0u8; 256];
                let mut got: Vec<u8> = vec![];
                // drop what came in before
                while (&*file).read(&mut buf)? > 0 {}
                (&*file).write_all(&data)?;
                let end = Instant::now() + Duration::from_millis(wait_ms);
                while Instant::now() < end {
                    let n = (&*file).read(&mut buf)?;
                    if n > 0 {
                        got.extend_from_slice(&buf[..n]);
                        if civ_reply_in(&got, &until) {
                            break;
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Ok(got)
            })();
            if res.is_err() {
                map.locked().remove(&port_s);
            }
            res
        })
        .await?
    }
    async fn serial_close(&self, port: &str) -> Result<()> {
        self.serial.locked().remove(port);
        Ok(())
    }

    fn close(&self) {
        self.atspi.close();
        self.atspi_halt.close();
        self.stop_capture();
        self.stop_player();
        *self.vna.locked() = None;
        self.serial.locked().clear();
    }
}

/// Read until `term` shows up; what came before it. Errors after `ms`.
fn read_until(f: &mut File, term: &str, ms: u64) -> Result<String> {
    let end = Instant::now() + Duration::from_millis(ms);
    let (mut text, mut buf) = (String::new(), vec![0u8; 65536]);
    loop {
        if let Some(i) = text.find(term) {
            text.truncate(i);
            return Ok(text);
        }
        if Instant::now() > end {
            return Err(anyhow!(
                "no answer within {} s",
                (ms as f64 / 1000.0).round()
            ));
        }
        let n = f.read(&mut buf)?;
        if n > 0 {
            text.extend(buf[..n].iter().map(|&b| b as char));
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

async fn open_sink(sink: &str) -> Result<()> {
    let file = std::env::temp_dir().join(format!("w1giv-check-{}.wav", std::process::id()));
    std::fs::write(&file, crate::platform::silent_wav())?;
    let mut c = Command::new("paplay");
    c.arg(format!("--device={sink}"))
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), c.output()).await;
    let _ = std::fs::remove_file(&file);
    let out = out.map_err(|_| anyhow::anyhow!("paplay got no answer"))??;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow::anyhow!("paplay: {}", said.trim()));
    }
    Ok(())
}
