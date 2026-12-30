//! One CI-V bus (an Icom CT-17 or any CI-V cable) shared by several old Icom radios, each served to W1GIV as its own
//! rigctld on a TCP port of its own. Ported from the Python helper of 2026-12-15, with its tests (tests/civ.rs).
//!
//! Why here: only one program can hold a serial port, and rigctld drives one radio per process. CI-V is a single shared
//! wire, so every radio hears every frame and answers only frames sent to its own address. Old Icoms keep their default
//! addresses (CIV_MODELS, from Hamlib's icom drivers and the CT-17 manual's table), which all differ, so they can share
//! the bus as long as CI-V transceive is off on each one.
//!
//! The rigctld side speaks what W1GIV's client sends: the extended form (`+f` -> `get_freq:\nFrequency: N\nRPRT 0\n`).
//! Supported: f F m M V E G (FROM_VFO, TO_VFO), l STRENGTH (radios with a CI-V S-meter), t (always 0). Everything else
//! answers RPRT -11 (not available). Nothing here can transmit: these radios have no PTT command over CI-V, and T
//! answers -11.
//!
//! CI-V framing: FE FE <to> <from> <cmd> [data] FD; the controller is E0. The CT-17 sends every byte the computer
//! writes back to it (its MAX232's receiver output and driver input share the bus wire: CT-17 manual, schematic), so the
//! controller hears its own frame first, which is skipped. FB = ok, FA = refused, FC = a collision (sent again).
use crate::LockExt;
use crate::guard::{LineGate, looks_web};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

pub type BoxFut<T> = std::pin::Pin<Box<dyn Future<Output = T> + Send>>;

pub const CONTROLLER: u8 = 0xe0;

pub struct CivModel {
    pub name: &'static str,
    pub address: u8,
    pub freq_bytes: usize,
    pub smeter: bool,
}

/// Default CI-V address, frequency bytes (4 = the IC-735's older format) and whether it has a CI-V S-meter (15 02).
pub const CIV_MODELS: [CivModel; 8] = [
    CivModel {
        name: "IC-735",
        address: 0x04,
        freq_bytes: 4,
        smeter: false,
    },
    CivModel {
        name: "IC-275",
        address: 0x10,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-375",
        address: 0x12,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-475",
        address: 0x14,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-575",
        address: 0x16,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-1275",
        address: 0x18,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-R7000",
        address: 0x08,
        freq_bytes: 5,
        smeter: false,
    },
    CivModel {
        name: "IC-R7100",
        address: 0x34,
        freq_bytes: 5,
        smeter: true,
    },
];

pub fn civ_model(name: &str) -> Option<&'static CivModel> {
    CIV_MODELS.iter().find(|m| m.name == name)
}

pub const MODE_TO_CIV: [(&str, u8); 9] = [
    ("LSB", 0x00),
    ("USB", 0x01),
    ("AM", 0x02),
    ("CW", 0x03),
    ("RTTY", 0x04),
    ("FM", 0x05),
    ("WFM", 0x06),
    ("CWR", 0x07),
    ("RTTYR", 0x08),
];

fn civ_to_mode(b: u8) -> Option<&'static str> {
    MODE_TO_CIV.iter().find(|(_, v)| *v == b).map(|(k, _)| *k)
}

/// A CI-V error with the rigctld code that answers it (-5 no answer, -9 refused, -8 unexpected answer, -11 not
/// available, -1 bad argument). The TypeScript's RangeError is the same thing with code -1.
#[derive(Debug, Clone, PartialEq)]
pub struct CivError {
    pub message: String,
    pub code: i32,
}

impl CivError {
    pub fn new(message: impl Into<String>, code: i32) -> CivError {
        CivError {
            message: message.into(),
            code,
        }
    }
}
impl std::fmt::Display for CivError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CivError {}

fn hex2(n: u8) -> String {
    format!("{n:02X}")
}
fn hex_str(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// CI-V frequency: BCD, least significant byte first (14.074 MHz in 5 bytes -> 00 40 07 14 00).
pub fn to_bcd_le(value: u64, nbytes: usize) -> Result<Vec<u8>, CivError> {
    let digits = format!("{:0>width$}", value, width = nbytes * 2);
    if digits.len() > nbytes * 2 {
        return Err(CivError::new(
            format!("{value} does not fit in {nbytes} BCD bytes"),
            -1,
        ));
    }
    let d = digits.as_bytes();
    Ok((0..nbytes)
        .map(|i| {
            let pair = &d[d.len() - 2 * (i + 1)..d.len() - 2 * i];
            ((pair[0] - b'0') << 4) | (pair[1] - b'0')
        })
        .collect())
}

pub fn from_bcd_le(data: &[u8]) -> Result<u64, CivError> {
    let mut n = 0u64;
    for b in data.iter().rev() {
        let (hi, lo) = (b >> 4, b & 0x0f);
        if hi > 9 || lo > 9 {
            return Err(CivError::new(format!("not BCD: {}", hex_str(data)), -1));
        }
        n = n * 100 + hi as u64 * 10 + lo as u64;
    }
    Ok(n)
}

pub fn to_bcd_be(value: u64, nbytes: usize) -> Result<Vec<u8>, CivError> {
    let mut v = to_bcd_le(value, nbytes)?;
    v.reverse();
    Ok(v)
}
pub fn from_bcd_be(data: &[u8]) -> Result<u64, CivError> {
    let mut v = data.to_vec();
    v.reverse();
    from_bcd_le(&v)
}

/// Icom's usual meter scale (0 = S0, 120 = S9, 241 = S9+60) as dB over S9. Approximate: the R7100's own calibration
/// is not published (Hamlib: UNKNOWN_IC_STR_CAL).
pub fn smeter_db(raw: i64) -> i64 {
    let r = raw.clamp(0, 255) as f64;
    (if r <= 120.0 {
        -54.0 + r * 54.0 / 120.0
    } else {
        (r - 120.0) * 60.0 / 121.0
    })
    .round_js() as i64
}

trait RoundJs {
    fn round_js(self) -> f64;
}
impl RoundJs for f64 {
    fn round_js(self) -> f64 {
        crate::js_round(self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Data(Vec<u8>),
    Collision,
}

fn find_seq(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// Whole frames (FE FE .. FD) in the bytes read, extra preamble bytes dropped; a frame holding FC is a collision.
pub fn civ_frames(buf: &[u8]) -> Vec<Frame> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(start) = find_seq(buf, &[0xfe, 0xfe], i) {
        let Some(end) = buf[(start + 2).min(buf.len())..]
            .iter()
            .position(|b| *b == 0xfd)
            .map(|p| p + start + 2)
        else {
            break;
        };
        let mut f = &buf[start..=end];
        while f.len() > 2 && f[2] == 0xfe {
            f = &f[1..];
        }
        out.push(if f[2..f.len() - 1].contains(&0xfc) {
            Frame::Collision
        } else {
            Frame::Data(f.to_vec())
        });
        i = end + 1;
    }
    out
}

/// The bytes read hold a frame starting with `until` (FE FE E0 <radio>) through its FD: the answer is in.
pub fn civ_reply_in(buf: &[u8], until: &[u8]) -> bool {
    match find_seq(buf, until, 0) {
        Some(i) => buf[(i + until.len()).min(buf.len())..].contains(&0xfd),
        None => false,
    }
}

/// Write `data` to the port, then read for up to wait_ms or until civ_reply_in(read, until). The port stays open.
pub type CivXfer =
    Arc<dyn Fn(Vec<u8>, u64, Vec<u8>) -> BoxFut<anyhow::Result<Vec<u8>>> + Send + Sync>;
pub type ClosePort = Arc<dyn Fn() -> BoxFut<()> + Send + Sync>;
pub type Pause = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The serial port and one CI-V exchange at a time.
pub struct CivBus {
    xfer: CivXfer,
    close_port: ClosePort,
    timeout_ms: u64,
    retries: u32,
    pause: Pause,
    gate: tokio::sync::Mutex<()>,
}

pub fn random_pause() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0) as u64;
    50 + n % 100
}

impl CivBus {
    pub fn new(xfer: CivXfer, close_port: ClosePort) -> CivBus {
        CivBus::with(xfer, close_port, 600, 2, Arc::new(random_pause))
    }

    pub fn with(
        xfer: CivXfer,
        close_port: ClosePort,
        timeout_ms: u64,
        retries: u32,
        pause: Pause,
    ) -> CivBus {
        CivBus {
            xfer,
            close_port,
            timeout_ms,
            retries,
            pause,
            gate: tokio::sync::Mutex::new(()),
        }
    }

    /// Send `payload` (cmd + data) to `address`; the radio's reply payload (cmd + data, or FB).
    pub async fn exchange(&self, address: u8, payload: &[u8]) -> Result<Vec<u8>, CivError> {
        // one at a time, in the order asked
        let _turn = self.gate.lock().await;
        self.once(address, payload).await
    }

    async fn once(&self, address: u8, payload: &[u8]) -> Result<Vec<u8>, CivError> {
        let mut frame = vec![0xfe, 0xfe, address, CONTROLLER];
        frame.extend_from_slice(payload);
        frame.push(0xfd);
        let until = vec![0xfe, 0xfe, CONTROLLER, address];
        let mut last = String::from("no answer");
        for attempt in 0..=self.retries {
            match (self.xfer)(frame.clone(), self.timeout_ms, until.clone()).await {
                Ok(got) => {
                    let (mut echo, mut collided) = (false, false);
                    for f in civ_frames(&got) {
                        let f = match f {
                            Frame::Collision => {
                                collided = true;
                                break;
                            }
                            Frame::Data(f) => f,
                        };
                        if f == frame {
                            echo = true;
                            continue;
                        }
                        if f.len() > 3 && f[2] == CONTROLLER && f[3] == address {
                            let body = f[4..f.len() - 1].to_vec();
                            if body.len() == 1 && body[0] == 0xfa {
                                return Err(CivError::new(
                                    format!(
                                        "radio {}h refused {}",
                                        hex2(address),
                                        hex_str(payload)
                                    ),
                                    -9,
                                ));
                            }
                            return Ok(body);
                        }
                        // anything else: another radio's broadcast (transceive) or chatter
                    }
                    // on a one-wire bus our own frame always comes back: without it the bytes never reached the bus (the CI-V
                    // interface's power, or its cable to the computer), whatever the radios do
                    last = if collided {
                        "collision on the bus".into()
                    } else if echo {
                        "no answer".into()
                    } else {
                        "no answer and no echo from the CI-V interface (check its power and its cable to the computer)".into()
                    };
                }
                Err(e) => {
                    last = format!("serial port: {e}");
                    (self.close_port)().await;
                }
            }
            if attempt < self.retries {
                tokio::time::sleep(Duration::from_millis((self.pause)())).await;
            }
        }
        Err(CivError::new(
            format!("radio {}h: {}", hex2(address), last),
            -5,
        ))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CivRadioState {
    pub answering: Option<bool>,
    pub detail: Option<String>,
    pub at: i64,
}

pub struct CivRadio {
    bus: Arc<CivBus>,
    pub model: String,
    pub address: u8,
    pub freq_bytes: usize,
    pub has_smeter: bool,
    pub state: Mutex<CivRadioState>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl CivRadio {
    pub fn new(
        bus: Arc<CivBus>,
        model: &str,
        address: Option<&str>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<CivRadio, CivError> {
        let m = civ_model(model).ok_or_else(|| {
            CivError::new(
                format!(
                    "unknown CI-V model {model}: one of {}",
                    CIV_MODELS
                        .iter()
                        .map(|m| m.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                -1,
            )
        })?;
        let address = match address.filter(|a| !a.is_empty()) {
            Some(a) => {
                let a = a
                    .strip_prefix("0x")
                    .or_else(|| a.strip_prefix("0X"))
                    .unwrap_or(a);
                u8::from_str_radix(a, 16).unwrap_or(m.address)
            }
            None => m.address,
        };
        Ok(CivRadio {
            bus,
            model: model.to_string(),
            address,
            freq_bytes: m.freq_bytes,
            has_smeter: m.smeter,
            state: Mutex::new(CivRadioState::default()),
            now,
        })
    }

    pub fn state(&self) -> CivRadioState {
        self.state.locked().clone()
    }

    async fn exchange(&self, payload: &[u8]) -> Result<Vec<u8>, CivError> {
        match self.bus.exchange(self.address, payload).await {
            Ok(body) => {
                *self.state.locked() = CivRadioState {
                    answering: Some(true),
                    detail: None,
                    at: (self.now)(),
                };
                Ok(body)
            }
            Err(e) => {
                // a refusal is an answer
                *self.state.locked() = if e.code == -9 {
                    CivRadioState {
                        answering: Some(true),
                        detail: None,
                        at: (self.now)(),
                    }
                } else {
                    CivRadioState {
                        answering: Some(false),
                        detail: Some(e.message.clone()),
                        at: (self.now)(),
                    }
                };
                Err(e)
            }
        }
    }

    async fn ask(&self, payload: &[u8], expect: u8) -> Result<Vec<u8>, CivError> {
        let body = self.exchange(payload).await?;
        if body.first() != Some(&expect) {
            return Err(CivError::new(
                format!(
                    "radio {}h answered {} to {}",
                    hex2(self.address),
                    hex_str(&body),
                    hex_str(payload)
                ),
                -8,
            ));
        }
        Ok(body[1..].to_vec())
    }

    /// Run a command that answers FB.
    pub async fn do_cmd(&self, payload: &[u8]) -> Result<(), CivError> {
        let body = self.exchange(payload).await?;
        if body.len() != 1 || body[0] != 0xfb {
            return Err(CivError::new(
                format!(
                    "radio {}h answered {} to {}",
                    hex2(self.address),
                    hex_str(&body),
                    hex_str(payload)
                ),
                -8,
            ));
        }
        Ok(())
    }

    pub async fn get_freq(&self) -> Result<u64, CivError> {
        let d = self.ask(&[0x03], 0x03).await?;
        from_bcd_le(&d[..self.freq_bytes.min(d.len())])
    }

    pub async fn set_freq(&self, mut hz: u64) -> Result<(), CivError> {
        if self.model == "IC-R7000" {
            hz %= 1_000_000_000; // above 1 GHz the R7000 uses a front-panel switch (Hamlib)
        }
        let mut p = vec![0x05];
        p.extend(to_bcd_le(hz, self.freq_bytes)?);
        self.do_cmd(&p).await
    }

    pub async fn get_mode(&self) -> Result<String, CivError> {
        let d = self.ask(&[0x04], 0x04).await?;
        Ok(d.first()
            .and_then(|b| civ_to_mode(*b))
            .unwrap_or("FM")
            .to_string())
    }

    pub async fn set_mode(&self, mode: &str) -> Result<(), CivError> {
        let up = mode.to_uppercase();
        let Some((_, m)) = MODE_TO_CIV.iter().find(|(k, _)| *k == up) else {
            return Err(CivError::new(format!("mode {mode} not on this radio"), -1));
        };
        self.do_cmd(&[0x06, *m]).await
    }

    pub async fn vfo_mode(&self) -> Result<(), CivError> {
        match self.do_cmd(&[0x07]).await {
            Err(e) if e.code == -9 => self.do_cmd(&[0x07, 0x00]).await,
            r => r,
        }
    }

    pub async fn select_memory(&self, ch: u64) -> Result<(), CivError> {
        let mut p = vec![0x08];
        p.extend(to_bcd_be(ch, 2)?);
        match self.do_cmd(&p).await {
            Err(e) if e.code == -9 && ch <= 99 => {
                let mut p = vec![0x08];
                p.extend(to_bcd_be(ch, 1)?);
                self.do_cmd(&p).await
            }
            r => r,
        }
    }

    pub async fn strength(&self) -> Result<i64, CivError> {
        if !self.has_smeter {
            return Err(CivError::new("no S-meter over CI-V", -11));
        }
        let d = self.ask(&[0x15, 0x02], 0x15).await?;
        Ok(smeter_db(
            from_bcd_be(&d[1.min(d.len())..3.min(d.len())])? as i64
        ))
    }
}

/// What the command table answers for a line that closes the connection.
const QUIT: &str = "\u{0}quit";

/// JavaScript's `Number(text)` for the arguments rigctld lines carry.
fn js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16)
            .map(|v| v as f64)
            .unwrap_or(f64::NAN);
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// One rigctld command line -> the reply text; None closes the connection.
pub async fn handle_line(radio: &CivRadio, raw: &str) -> Option<String> {
    let mut line = raw.trim();
    let ext = line.starts_with('+');
    if ext {
        line = &line[1..];
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return Some(String::new());
    }
    let (c, a) = (parts[0], &parts[1..]);
    let ok = |name: &str, body: &str| -> String {
        if !ext {
            return if body.is_empty() {
                "RPRT 0\n".into()
            } else {
                body.find(": ")
                    .map(|i| body[i + 2..].to_string())
                    .unwrap_or_else(|| body.to_string())
            };
        }
        format!(
            "{}\n{}RPRT 0\n",
            if a.is_empty() {
                format!("{name}:")
            } else {
                format!("{name}: {}", a.join(" "))
            },
            body
        )
    };
    let fail = |code: i32| -> String {
        if ext {
            format!("{c}:\nRPRT {code}\n")
        } else {
            format!("RPRT {code}\n")
        }
    };
    let r: Result<String, CivError> = async {
        if c == "f" || c == "\\get_freq" {
            return Ok(ok(
                "get_freq",
                &format!("Frequency: {}\n", radio.get_freq().await?),
            ));
        }
        if c == "F" || c == "\\set_freq" {
            let hz = js_number(a.first().copied().unwrap_or("undefined"));
            if !hz.is_finite() || hz <= 0.0 {
                return Ok(fail(-1));
            }
            radio.set_freq(hz.trunc() as u64).await?;
            return Ok(ok("set_freq", ""));
        }
        if c == "m" || c == "\\get_mode" {
            return Ok(ok(
                "get_mode",
                &format!("Mode: {}\nPassband: 0\n", radio.get_mode().await?),
            ));
        }
        if c == "M" || c == "\\set_mode" {
            let Some(m) = a.first() else {
                return Ok(fail(-1));
            };
            radio.set_mode(m).await?;
            return Ok(ok("set_mode", ""));
        }
        if (c == "V" || c == "\\set_vfo")
            && ["VFOA", "VFO", "currVFO"].contains(&a.first().copied().unwrap_or(""))
        {
            radio.vfo_mode().await?;
            return Ok(ok("set_vfo", ""));
        }
        if c == "E" || c == "\\set_mem" {
            let ch = js_number(a.first().copied().unwrap_or("undefined"));
            if ch.fract() != 0.0 || !ch.is_finite() || !(0.0..=9999.0).contains(&ch) {
                return Ok(fail(-1));
            }
            radio.select_memory(ch as u64).await?;
            return Ok(ok("set_mem", ""));
        }
        if (c == "G" || c == "\\vfo_op") && a.first() == Some(&"FROM_VFO") {
            radio.do_cmd(&[0x09]).await?;
            return Ok(ok("vfo_op", ""));
        }
        if (c == "G" || c == "\\vfo_op") && a.first() == Some(&"TO_VFO") {
            radio.do_cmd(&[0x0a]).await?;
            return Ok(ok("vfo_op", ""));
        }
        if (c == "l" || c == "\\get_level") && a.first() == Some(&"STRENGTH") {
            return Ok(ok("get_level", &format!("{}\n", radio.strength().await?)));
        }
        if c == "t" || c == "\\get_ptt" {
            return Ok(ok("get_ptt", "PTT: 0\n"));
        }
        if c == "q" || c == "Q" || c == "\\quit" {
            return Ok(QUIT.into());
        }
        Ok(fail(-11))
    }
    .await;
    match r {
        Ok(s) if s == QUIT => None,
        Ok(s) => Some(s),
        Err(e) => Some(fail(e.code)),
    }
}

/// A rigctld-style TCP server for one radio. Lines are answered one at a time, in order. Closing it drops the
/// listener and every connection.
pub struct RadioServer {
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}

impl RadioServer {
    pub fn close(&self) {
        self.task.abort();
    }
}

impl Drop for RadioServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn serve_radio(
    radio: Arc<CivRadio>,
    host: &str,
    port: u16,
) -> std::io::Result<RadioServer> {
    let listener = TcpListener::bind((host, port)).await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let mut conns = JoinSet::new();
        loop {
            tokio::select! {
                acc = listener.accept() => {
                    let Ok((mut sock, _)) = acc else { continue };
                    let radio = radio.clone();
                    conns.spawn(async move {
                        // the same as the rigctld port's guard: what a web browser sends closes the connection
                        let mut gate = LineGate::default();
                        let mut chunk = [0u8; 4096];
                        loop {
                            let Ok(n) = sock.read(&mut chunk).await else { return };
                            if n == 0 {
                                return;
                            }
                            let (pass, refused) = gate.feed(&chunk[..n], |l| looks_web(l).then_some("web"));
                            if refused.is_some() {
                                return;
                            }
                            for line in pass.split_terminator('\n') {
                                match handle_line(&radio, line).await {
                                    None => {
                                        let _ = sock.shutdown().await;
                                        return;
                                    }
                                    Some(reply) if !reply.is_empty() => {
                                        let bytes: Vec<u8> = reply.chars().map(|c| c as u32 as u8).collect();
                                        if sock.write_all(&bytes).await.is_err() {
                                            return;
                                        }
                                    }
                                    Some(_) => {}
                                }
                            }
                        }
                    });
                }
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
            }
        }
    });
    Ok(RadioServer { addr, task })
}
