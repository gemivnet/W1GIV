//! Windows, natively: the Win32 APIs where `station/windows/host.ps1` used PowerShell with embedded C#. One lane
//! (worker thread) per kind of work, as the host per lane was: ui (volume, presses), halt (Halt Tx has a lane of its own:
//! it never waits behind a slow volume read or another press), watch (devices, closing WSJT-X), procs (the process list), noise,
//! play (a long noise read never delays a stop), vna, civ (a slow radio never holds up a press or the NanoVNA).
use super::{Devices, NoiseDrain, Platform, PlayState, Proc, VnaCommand, WsjtxInfo};
use crate::LockExt;
use crate::lane::Lane;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod audio;
mod power;
mod procs;
mod serial;
mod uia;

pub struct WindowsPlatform {
    ui: Lane,
    halt: Lane,
    watch: Lane,
    procs_lane: Lane,
    noise_lane: Lane,
    play_lane: Lane,
    vna_lane: Lane,
    civ_lane: Lane,
    noise: Arc<audio::Noise>,
    play: Arc<audio::Play>,
    vna: Arc<Mutex<serial::Vna>>,
    civ: Arc<serial::CivPorts>,
}

impl Default for WindowsPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsPlatform {
    pub fn new() -> WindowsPlatform {
        WindowsPlatform {
            ui: Lane::new("ui"),
            halt: Lane::new("halt"),
            watch: Lane::new("watch"),
            procs_lane: Lane::new("procs"),
            noise_lane: Lane::new("noise"),
            play_lane: Lane::new("play"),
            vna_lane: Lane::new("vna"),
            civ_lane: Lane::new("civ"),
            noise: Arc::new(audio::Noise::default()),
            play: Arc::new(audio::Play::default()),
            vna: Arc::new(Mutex::new(serial::Vna::default())),
            civ: Arc::new(serial::CivPorts::default()),
        }
    }
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

#[async_trait::async_trait]
impl Platform for WindowsPlatform {
    fn name(&self) -> &'static str {
        "win32"
    }
    fn wsjtx_image(&self) -> &'static str {
        "wsjtx.exe"
    }
    fn rigctld_images(&self) -> Vec<&'static str> {
        vec!["rigctld-wsjtx.exe", "rigctld.exe"]
    }

    async fn devices(&self) -> Result<Devices> {
        self.watch
            .call("devices", 30_000, |_t| {
                Ok(Devices {
                    serial: serial::ports()?,
                    playback: audio::names(false)?,
                    capture: audio::names(true)?,
                })
            })
            .await
    }
    async fn radio_present(&self, port: &str, capture: Option<&str>) -> Result<bool> {
        let (port, capture) = (port.to_string(), capture.unwrap_or("").to_string());
        self.watch
            .call("radio.present", 30_000, move |_t| {
                if !serial::port_exists(&port)? {
                    return Ok(false);
                }
                if capture.is_empty() {
                    return Ok(true);
                }
                Ok(audio::names(true)?
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&capture)))
            })
            .await
    }
    async fn processes(&self, image: &str) -> Result<Vec<Proc>> {
        let image = image.to_string();
        // a lane of its own: a hung device query (watch) never hides whether WSJT-X runs
        self.procs_lane
            .call("processes", 30_000, move |_t| procs::list(&image))
            .await
    }
    fn kill(&self, pid: u32) {
        uia::kill(pid);
    }

    async fn find_wsjtx(&self, hint: Option<&str>) -> Result<Option<WsjtxInfo>> {
        let tries: Vec<String> = [
            hint.map(str::to_string),
            Some("C:\\WSJT\\wsjtx\\bin\\wsjtx.exe".to_string()),
            env("ProgramFiles").map(|p| format!("{p}\\wsjtx\\bin\\wsjtx.exe")),
            env("ProgramFiles(x86)").map(|p| format!("{p}\\wsjtx\\bin\\wsjtx.exe")),
        ]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect();
        Ok(tries
            .into_iter()
            .find(|p| Path::new(p).exists())
            .map(|exe| WsjtxInfo { exe, version: None }))
    }
    async fn find_rigctld(&self, wsjtx_exe: Option<&str>) -> Result<Option<String>> {
        let tries: Vec<PathBuf> = [
            wsjtx_exe
                .filter(|e| !e.is_empty())
                .and_then(|e| Path::new(e).parent().map(|d| d.join("rigctld-wsjtx.exe"))),
            env("ProgramFiles").map(|p| {
                PathBuf::from(p)
                    .join("hamlib-w64")
                    .join("bin")
                    .join("rigctld.exe")
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(tries
            .into_iter()
            .find(|p| p.exists())
            .map(|p| p.to_string_lossy().into_owned()))
    }
    fn start_wsjtx(&self, exe: &str) {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new(exe);
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0000_0208); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        if let Some(d) = Path::new(exe).parent() {
            c.current_dir(d);
        }
        if let Err(e) = c.spawn() {
            crate::log::log("wsjtx", &format!("could not start {exe}: {e}"));
        }
    }
    fn can_restart_sound_card(&self) -> bool {
        true
    }
    async fn restart_sound_card(&self) -> Option<String> {
        // the task allow-sound-card-restart.ps1 registers runs as administrator; this app may only start it
        let enc = {
            use base64::Engine as _;
            let wide: Vec<u8> = super::CARD_SCRIPT
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            base64::engine::general_purpose::STANDARD.encode(wide)
        };
        let ps = format!(
            "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
            env("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())
        );
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            tokio::task::spawn_blocking(move || {
                use std::os::windows::process::CommandExt;
                std::process::Command::new(ps)
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-EncodedCommand",
                        &enc,
                    ])
                    .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                    .output()
            }),
        )
        .await;
        Some(match r {
            Ok(Ok(Ok(o))) => super::card_result(&String::from_utf8_lossy(&o.stdout)),
            Ok(Ok(Err(e))) => format!("the task could not be checked: {e}"),
            Ok(Err(e)) => format!("the task could not be checked: {e}"),
            Err(_) => "the restart had not finished after 120 s".into(),
        })
    }
    async fn close_wsjtx(&self, wait_ms: u64) -> Result<String> {
        self.watch
            .call("wsjtx.close", wait_ms + 15_000, move |t| {
                uia::close_wsjtx(t, wait_ms)
            })
            .await
    }
    fn wsjtx_ini(&self) -> PathBuf {
        let local = env("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(env("USERPROFILE").unwrap_or_else(|| "C:\\".into()))
                .join("AppData")
                .join("Local")
        });
        local.join("WSJT-X").join("WSJT-X.ini")
    }

    async fn volume_get(&self, device: &str) -> Result<f64> {
        let d = device.to_string();
        self.ui
            .call("volume.get", 15_000, move |_t| audio::volume_get(&d))
            .await
    }
    async fn volume_set(&self, device: &str, v: f64) -> Result<bool> {
        let d = device.to_string();
        self.ui
            .call("volume.set", 15_000, move |t| audio::volume_set(t, &d, v))
            .await
    }
    async fn press_enable_tx(&self) -> Result<String> {
        self.ui.call("uia.enableTx", 15_000, uia::enable_tx).await
    }
    // Halt has a lane of its own: it never waits behind a slow volume read or another press
    async fn press_halt_tx(&self) -> Result<String> {
        self.halt.call("uia.haltTx", 10_000, uia::halt_tx).await
    }
    async fn hold(&self, tick: bool) -> Result<Option<bool>> {
        self.ui
            .call("uia.hold", 15_000, move |t| uia::hold(t, tick))
            .await
    }
    async fn set_tx_df(&self, hz: u32) -> Result<String> {
        self.ui
            .call("uia.txdf", 15_000, move |t| uia::set_tx_df(t, hz))
            .await
    }

    async fn noise_start(&self, device: &str) -> Result<String> {
        let (n, d) = (self.noise.clone(), device.to_string());
        self.noise_lane
            .call("noise.start", 15_000, move |_t| Ok(n.start(&d)))
            .await
    }
    async fn noise_drain(&self) -> Result<NoiseDrain> {
        let n = self.noise.clone();
        self.noise_lane
            .call("noise.drain", 15_000, move |_t| Ok(n.drain()))
            .await
    }
    async fn noise_stop(&self) -> Result<()> {
        let n = self.noise.clone();
        let _ = self
            .noise_lane
            .call("noise.stop", 15_000, move |_t| {
                n.stop();
                Ok(())
            })
            .await;
        Ok(())
    }
    async fn pcm_drain(&self) -> Result<Vec<u8>> {
        let n = self.noise.clone();
        self.noise_lane
            .call("noise.pcm", 15_000, move |_t| Ok(n.pcm()))
            .await
    }

    // playback has a lane of its own: a long noise read never delays a stop
    async fn play_start(&self, device: &str, path: &str) -> Result<String> {
        let (p, d, f) = (self.play.clone(), device.to_string(), path.to_string());
        self.play_lane
            .call("play.start", 30_000, move |t| p.start(t, &d, &f))
            .await
    }
    async fn play_check(&self, device: &str, path: &str) -> Result<String> {
        let (d, f) = (device.to_string(), path.to_string());
        self.play_lane
            .call("play.check", 30_000, move |_t| {
                Ok(audio::Play::check(&d, &f))
            })
            .await
    }
    async fn play_state(&self) -> Result<PlayState> {
        let p = self.play.clone();
        self.play_lane
            .call("play.state", 15_000, move |_t| {
                Ok(PlayState {
                    playing: p.playing(),
                    error: p.error(),
                })
            })
            .await
    }
    async fn play_stop(&self) -> Result<()> {
        let p = self.play.clone();
        let r = self
            .play_lane
            .call("play.stop", 10_000, move |_t| {
                p.stop();
                Ok(())
            })
            .await;
        if r.is_err() {
            // the lane is stuck: audio must not keep running, so the wave device is reset from this side
            // a blocking winmm call: never on a runtime thread, and never waited on for long
            let p = self.play.clone();
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::task::spawn_blocking(move || p.force_stop()),
            )
            .await;
        }
        Ok(())
    }

    async fn vna_find(&self) -> Result<Option<String>> {
        self.vna_lane
            .call("vna.find", 30_000, |_| serial::find_nanovna())
            .await
    }
    async fn vna_run(&self, commands: &[VnaCommand]) -> Result<Vec<String>> {
        let total = commands.iter().map(|c| c.timeout_ms).sum::<u64>() + 20_000;
        let (v, cmds) = (self.vna.clone(), commands.to_vec());
        self.vna_lane
            .call("vna.run", total, move |t| {
                v.lock().unwrap_or_else(|e| e.into_inner()).run(t, &cmds)
            })
            .await
    }
    async fn vna_close(&self) -> Result<()> {
        let v = self.vna.clone();
        let _ = self
            .vna_lane
            .call("vna.close", 30_000, move |_t| {
                v.locked().close();
                Ok(())
            })
            .await;
        Ok(())
    }

    async fn serial_xfer(
        &self,
        port: &str,
        baud: u32,
        data: &[u8],
        wait_ms: u64,
        until: &[u8],
    ) -> Result<Vec<u8>> {
        let (c, port, data, until) = (
            self.civ.clone(),
            port.to_string(),
            data.to_vec(),
            until.to_vec(),
        );
        self.civ_lane
            .call("serial.xfer", wait_ms + 10_000, move |t| {
                c.xfer(t, &port, baud, &data, wait_ms, &until)
            })
            .await
    }
    async fn serial_close(&self, port: &str) -> Result<()> {
        let (c, port) = (self.civ.clone(), port.to_string());
        let _ = self
            .civ_lane
            .call("serial.close", 10_000, move |_t| {
                c.close(&port);
                Ok(())
            })
            .await;
        Ok(())
    }

    async fn power(&self, on: bool, rig_host: &str, rig_port: u16) {
        power::set(on, rig_host, rig_port);
    }

    fn close(&self) {
        // lanes first: nothing new starts, what is queued is dropped
        for l in [
            &self.ui,
            &self.halt,
            &self.watch,
            &self.procs_lane,
            &self.noise_lane,
            &self.play_lane,
            &self.vna_lane,
            &self.civ_lane,
        ] {
            l.close();
        }
        // the blocking steps run on their own threads and are waited for 2 s at most, so closing never hangs the app
        let (n, p, v, c) = (
            self.noise.clone(),
            self.play.clone(),
            self.vna.clone(),
            self.civ.clone(),
        );
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            p.force_stop();
            p.stop();
            n.stop();
            c.close_all();
            v.locked().close();
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
    }
}
