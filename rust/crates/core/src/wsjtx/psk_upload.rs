//! Reporting what WSJT-X decodes to PSK Reporter (`src/features/pskupload.ts`): the datagram (IPFIX) and what is sent
//! when. No socket here.
//!
//! - at most one datagram every 5 minutes (sooner only when one fills), on a timer not aligned to the clock;
//! - the templates go in the first three datagrams and then at least once an hour;
//! - a call is reported at most once in 5 minutes; again on the same band only after an hour, or when its locator first
//!   becomes known.

use crate::jsutil;
use indexmap::IndexMap;

pub const PSK_HOST: &str = "report.pskreporter.info";
pub const PSK_PORT: u16 = 4739;
/// PSK Reporter's IPFIX enterprise number.
const EN: u32 = 30351;
pub const SEND_MS: f64 = 5.0 * 60_000.0;
const REPEAT_MS: f64 = 60.0 * 60_000.0;
const MIN_GAP_MS: f64 = 5.0 * 60_000.0;
pub const MAX_RECORDS: usize = 80;
const RX_TEMPLATE: u16 = 0x9992;
const TX_TEMPLATE: u16 = 0x9993;

/// A decode to report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spot {
    pub call: String,
    pub grid: Option<String>,
    pub hz: f64,
    pub snr: f64,
    pub mode: String,
    /// When it was heard, ms.
    pub at: f64,
    pub band: String,
}

/// The receiver record: the call and grid WSJT-X is set to, and the active radio's antenna.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Receiver {
    pub call: String,
    pub grid: String,
    pub software: String,
    pub antenna: Option<String>,
}

fn str_field(out: &mut Vec<u8>, s: &str) {
    // at most 254 bytes (the length is one byte), cut between letters
    let mut n = s.len().min(254);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    out.push(n as u8);
    out.extend_from_slice(&s.as_bytes()[..n]);
}

fn be32(n: f64) -> [u8; 4] {
    super::codec::to_u32(n).to_be_bytes()
}

/// An enterprise field spec: id with the top bit set, length (0xFFFF = variable), enterprise number.
fn field(out: &mut Vec<u8>, id: u16, len: u16) {
    out.extend_from_slice(&(0x8000 | id).to_be_bytes());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&EN.to_be_bytes());
}

/// A set: id, length, body, padded to 4. None when it does not fit 16 bits.
fn set(id: u16, body: &[u8]) -> Option<Vec<u8>> {
    let len = (4 + body.len()).next_multiple_of(4);
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&u16::try_from(len).ok()?.to_be_bytes());
    out.extend_from_slice(body);
    out.resize(len, 0);
    Some(out)
}

/// Receiver options template (set 3, one scope field): callsign, locator, software, and antenna when given.
pub fn rx_template(antenna: bool) -> Vec<u8> {
    let ids: &[u16] = if antenna { &[2, 4, 8, 9] } else { &[2, 4, 8] };
    let mut body = Vec::new();
    for v in [RX_TEMPLATE, ids.len() as u16, 1] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    for &id in ids {
        field(&mut body, id, 0xffff);
    }
    set(3, &body).unwrap_or_default()
}

/// Sender template (set 2): callsign, frequency, sNR, mode, informationSource, locator, flowStartSeconds.
pub fn tx_template() -> Vec<u8> {
    let mut body = Vec::new();
    for v in [TX_TEMPLATE, 7] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    for (id, len) in [
        (1, 0xffff),
        (5, 4),
        (6, 1),
        (10, 0xffff),
        (11, 1),
        (3, 0xffff),
    ] {
        field(&mut body, id, len);
    }
    for v in [150u16, 4] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    set(2, &body).unwrap_or_default()
}

pub fn rx_record(r: &Receiver) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    for s in [&r.call, &r.grid, &r.software] {
        str_field(&mut body, s);
    }
    if let Some(a) = r.antenna.as_deref().filter(|a| !a.is_empty()) {
        str_field(&mut body, a);
    }
    set(RX_TEMPLATE, &body)
}

pub fn tx_records(spots: &[Spot]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    for s in spots {
        str_field(&mut body, &s.call);
        body.extend_from_slice(&be32(jsutil::round(s.hz)));
        let snr = jsutil::round(s.snr);
        body.push(if snr.is_nan() {
            0
        } else {
            snr.clamp(-128.0, 127.0) as i8 as u8
        });
        str_field(&mut body, &s.mode);
        body.push(1);
        str_field(&mut body, s.grid.as_deref().unwrap_or(""));
        body.extend_from_slice(&be32((s.at / 1000.0).floor()));
    }
    set(TX_TEMPLATE, &body)
}

/// One datagram. `seq` counts records sent before this one. None when it does not fit 16 bits.
pub fn datagram(
    now: f64,
    seq: u64,
    domain: u32,
    templates: bool,
    rx: &Receiver,
    spots: &[Spot],
) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    if templates {
        body.extend(rx_template(
            rx.antenna.as_deref().is_some_and(|a| !a.is_empty()),
        ));
        body.extend(tx_template());
    }
    body.extend(rx_record(rx)?);
    body.extend(tx_records(spots)?);
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(&10u16.to_be_bytes());
    out.extend_from_slice(&u16::try_from(16 + body.len()).ok()?.to_be_bytes());
    out.extend_from_slice(&be32((now / 1000.0).floor()));
    out.extend_from_slice(&be32(seq as f64));
    out.extend_from_slice(&domain.to_be_bytes());
    out.extend(body);
    Some(out)
}

/// The next send, from now: `random` in 0..1, so stations do not all send on the same second.
pub fn next_delay(random: f64) -> f64 {
    SEND_MS + (random * 20_000.0).floor()
}

/// Off until the operator turns it on (state `psk.upload`).
pub fn upload_on(state: Option<&str>) -> bool {
    state == Some("on")
}

/// What to settle at start when the state is unset: a log that already had QSOs keeps uploading.
pub fn settle_default(state: Option<&str>, has_qsos: bool) -> Option<&'static str> {
    state
        .is_none()
        .then_some(if has_qsos { "on" } else { "off" })
}

/// A datagram to send, to be reported back with [`Uploader::sent_ok`] or [`Uploader::failed`].
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub spots: Vec<Spot>,
    pub templates: bool,
    pub at: f64,
    /// None when it does not fit a datagram: report it as failed.
    pub bytes: Option<Vec<u8>>,
}

/// The queue and what was reported.
#[derive(Debug, Clone, Default)]
pub struct Uploader {
    pub queue: Vec<Spot>,
    /// Last report time and whether a locator went with it, by "CALL|BAND".
    reported: IndexMap<String, (f64, bool)>,
    last_by_call: IndexMap<String, f64>,
    packets: u64,
    templates_at: f64,
    pub seq: u64,
    pub sent: u64,
    pub last_sent_at: Option<f64>,
    pub last_error: Option<String>,
    /// The observation domain: one random number per run.
    pub domain: u32,
}

impl Uploader {
    pub fn new(domain: u32) -> Uploader {
        Uploader {
            domain,
            ..Uploader::default()
        }
    }

    /// Queues a decode unless the call was reported too recently. Returns (queued, send now because it is full).
    pub fn add(&mut self, s: &Spot, now: f64) -> (bool, bool) {
        let upper = s.call.to_uppercase();
        let call = jsutil::trim(&upper);
        let ok = call.len() >= 3
            && call
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
            && call.bytes().any(|b| b.is_ascii_digit());
        if !ok || s.hz.is_nan() || s.hz <= 0.0 {
            return (false, false);
        }
        let grid = s.grid.as_deref().is_some_and(|g| !g.is_empty());
        let key = format!("{call}|{}", s.band);
        if self
            .last_by_call
            .get(call)
            .is_some_and(|last| now - last < MIN_GAP_MS)
        {
            return (false, false);
        }
        if self
            .reported
            .get(&key)
            .is_some_and(|&(at, had)| now - at < REPEAT_MS && (had || !grid))
        {
            return (false, false);
        }
        self.reported.insert(key, (now, grid));
        self.last_by_call.insert(call.to_string(), now);
        self.queue.push(Spot {
            call: call.to_string(),
            ..s.clone()
        });
        let full = self.queue.len() >= MAX_RECORDS;
        if self.reported.len() > 5000 {
            self.reported.retain(|_, v| now - v.0 <= REPEAT_MS);
        }
        (true, full)
    }

    /// Take up to 80 records and build the datagram. None with nothing queued or no receiver known.
    pub fn flush(&mut self, rx: Option<&Receiver>, now: f64) -> Option<Batch> {
        let rx = rx?;
        if self.queue.is_empty() {
            return None;
        }
        let n = self.queue.len().min(MAX_RECORDS);
        let spots: Vec<Spot> = self.queue.drain(..n).collect();
        let templates = self.packets < 3 || now - self.templates_at >= REPEAT_MS;
        let bytes = datagram(now, self.seq, self.domain, templates, rx, &spots);
        Some(Batch {
            spots,
            templates,
            at: now,
            bytes,
        })
    }

    pub fn sent_ok(&mut self, b: &Batch) {
        self.packets += 1;
        self.seq += b.spots.len() as u64;
        self.sent += b.spots.len() as u64;
        if b.templates {
            self.templates_at = b.at;
        }
        self.last_sent_at = Some(b.at);
        self.last_error = None;
    }

    /// Try again next round, without growing.
    pub fn failed(&mut self, b: Batch, error: String) {
        self.last_error = Some(error);
        let keep = MAX_RECORDS.saturating_sub(self.queue.len());
        let mut back = b.spots;
        back.truncate(keep);
        back.append(&mut self.queue);
        self.queue = back;
    }
}
