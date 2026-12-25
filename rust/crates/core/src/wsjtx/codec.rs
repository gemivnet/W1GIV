//! WSJT-X's UDP messages (Qt `QDataStream`, big-endian): magic 0xadbccbda, schema, type, id, then the type's fields.
//! The same bytes as `src/features/wsjtx.ts`, truncated and odd packets included.

use super::types::{Decode, Status, WConfigure, WsprSpot};

pub const MAGIC: u32 = 0xadbc_cbda;

/// Message types.
pub mod t {
    pub const HEARTBEAT: u32 = 0;
    pub const STATUS: u32 = 1;
    pub const DECODE: u32 = 2;
    pub const CLEAR: u32 = 3;
    pub const REPLY: u32 = 4;
    pub const QSO_LOGGED: u32 = 5;
    pub const CLOSE: u32 = 6;
    pub const REPLAY: u32 = 7;
    pub const HALT_TX: u32 = 8;
    pub const FREE_TEXT: u32 = 9;
    pub const WSPR_DECODE: u32 = 10;
    pub const LOCATION: u32 = 11;
    pub const LOGGED_ADIF: u32 = 12;
    pub const SWITCH_CONFIG: u32 = 14;
    pub const CONFIGURE: u32 = 15;
}

/// A field ran past the end of the packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Truncated;

/// Reads QDataStream fields. The position may pass the end after a cut string, as in the TypeScript.
pub struct Reader<'a> {
    b: &'a [u8],
    o: u64,
}

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Reader { b, o: 0 }
    }
    /// Bytes left (negative after a string that claimed more than there was).
    pub fn left(&self) -> i64 {
        self.b.len() as i64 - self.o as i64
    }
    /// Whether `n` bytes are left: the optional trailing fields of newer versions.
    pub fn has(&self, n: i64) -> bool {
        self.left() >= n
    }
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Truncated> {
        let at = usize::try_from(self.o).map_err(|_| Truncated)?;
        let end = at.checked_add(N).ok_or(Truncated)?;
        let v = self
            .b
            .get(at..end)
            .and_then(|s| <[u8; N]>::try_from(s).ok())
            .ok_or(Truncated)?;
        self.o += N as u64;
        Ok(v)
    }
    pub fn u8(&mut self) -> Result<u8, Truncated> {
        Ok(self.take::<1>()?[0])
    }
    pub fn bool(&mut self) -> Result<bool, Truncated> {
        Ok(self.u8()? != 0)
    }
    pub fn u32(&mut self) -> Result<u32, Truncated> {
        Ok(u32::from_be_bytes(self.take()?))
    }
    pub fn i32(&mut self) -> Result<i32, Truncated> {
        Ok(i32::from_be_bytes(self.take()?))
    }
    /// `Number(readBigUInt64BE)`.
    pub fn u64(&mut self) -> Result<f64, Truncated> {
        Ok(u64::from_be_bytes(self.take()?) as f64)
    }
    /// `Number(readBigInt64BE)`.
    pub fn i64(&mut self) -> Result<f64, Truncated> {
        Ok(i64::from_be_bytes(self.take()?) as f64)
    }
    pub fn f64(&mut self) -> Result<f64, Truncated> {
        Ok(f64::from_be_bytes(self.take()?))
    }
    /// A QByteArray holding UTF-8; 0xffffffff is null. One that claims more than is left is cut short.
    pub fn str(&mut self) -> Result<String, Truncated> {
        let n = self.u32()?;
        if n == 0xffff_ffff {
            return Ok(String::new());
        }
        let len = self.b.len() as u64;
        let (from, to) = (self.o.min(len), (self.o + u64::from(n)).min(len));
        let v = String::from_utf8_lossy(&self.b[from as usize..to as usize]).into_owned();
        self.o += u64::from(n);
        Ok(v)
    }
    /// QTime: ms since midnight.
    pub fn time(&mut self) -> Result<u32, Truncated> {
        self.u32()
    }
    /// QDateTime (Julian day, ms of day, time spec) as ms since 1970. None where JavaScript's Date would throw.
    pub fn date_time(&mut self) -> Result<Option<i64>, Truncated> {
        let jd = self.i64()?;
        let ms = self.u32()?;
        if self.u8()? == 2 {
            self.i32()?;
        }
        let at = (jd - 2_440_588.0) * 86_400_000.0 + f64::from(ms);
        Ok((at.abs() <= 8.64e15).then_some(at as i64))
    }
}

/// Writes QDataStream fields.
#[derive(Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    pub fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    pub fn bool(self, v: bool) -> Self {
        self.u8(u8::from(v))
    }
    pub fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn i32(mut self, v: i32) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn f64(mut self, v: f64) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn str(mut self, s: &str) -> Self {
        self = self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    pub fn done(self) -> Vec<u8> {
        self.0
    }
}

/// JavaScript's `ToUint32` (`v >>> 0`): cut toward zero, modulo 2^32; NaN and the infinities are 0.
pub fn to_u32(v: f64) -> u32 {
    if !v.is_finite() {
        return 0;
    }
    v.trunc().rem_euclid(4_294_967_296.0) as u32
}

fn header(kind: u32, id: &str) -> Writer {
    Writer::default().u32(MAGIC).u32(2).u32(kind).str(id)
}

/// A packet.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    Heartbeat {
        id: String,
        max_schema: u32,
        version: String,
        revision: String,
    },
    Status {
        id: String,
        status: Box<Status>,
    },
    Decode {
        id: String,
        decode: Decode,
    },
    Clear {
        id: String,
    },
    Close {
        id: String,
    },
    Adif {
        id: String,
        adif: String,
    },
    Wspr {
        id: String,
        wspr: WsprSpot,
    },
    Other {
        id: String,
        kind: u32,
    },
}

impl Parsed {
    pub fn id(&self) -> &str {
        match self {
            Parsed::Heartbeat { id, .. }
            | Parsed::Status { id, .. }
            | Parsed::Decode { id, .. }
            | Parsed::Clear { id }
            | Parsed::Close { id }
            | Parsed::Adif { id, .. }
            | Parsed::Wspr { id, .. }
            | Parsed::Other { id, .. } => id,
        }
    }
}

/// A packet read, or None when it is not WSJT-X's or is cut off inside a field it must have.
pub fn parse(buf: &[u8]) -> Option<Parsed> {
    if buf.len() < 16 || buf[..4] != MAGIC.to_be_bytes() {
        return None;
    }
    let mut r = Reader::new(buf);
    r.u32().ok()?;
    r.u32().ok()?;
    let kind = r.u32().ok()?;
    let id = r.str().ok()?;
    body(&mut r, kind, id).ok()
}

fn body(r: &mut Reader, kind: u32, id: String) -> Result<Parsed, Truncated> {
    Ok(match kind {
        t::HEARTBEAT => {
            let max_schema = if r.has(4) { r.u32()? } else { 2 };
            let version = if r.has(4) { r.str()? } else { String::new() };
            let revision = if r.has(4) { r.str()? } else { String::new() };
            Parsed::Heartbeat {
                id,
                max_schema,
                version,
                revision,
            }
        }
        t::STATUS => Parsed::Status {
            id,
            status: Box::new(status_body(r)?),
        },
        t::DECODE => Parsed::Decode {
            id,
            decode: Decode {
                is_new: r.bool()?,
                time_ms: r.time()?,
                snr: r.i32()?,
                dt: r.f64()?,
                df: f64::from(r.u32()?),
                mode: r.str()?,
                message: r.str()?,
                low_confidence: if r.has(1) { r.bool()? } else { false },
                off_air: if r.has(1) { r.bool()? } else { false },
            },
        },
        t::CLEAR => Parsed::Clear { id },
        t::CLOSE => Parsed::Close { id },
        t::LOGGED_ADIF => Parsed::Adif { id, adif: r.str()? },
        t::WSPR_DECODE => Parsed::Wspr {
            id,
            wspr: WsprSpot {
                is_new: r.bool()?,
                time_ms: r.time()?,
                snr: r.i32()?,
                dt: r.f64()?,
                freq_hz: r.u64()?,
                drift: r.i32()?,
                call: r.str()?,
                grid: r.str()?,
                power: r.i32()?,
                off_air: if r.has(1) { r.bool()? } else { false },
            },
        },
        _ => Parsed::Other { id, kind },
    })
}

fn status_body(r: &mut Reader) -> Result<Status, Truncated> {
    let mut s = Status {
        dial_hz: r.u64()?,
        mode: r.str()?,
        dx_call: r.str()?,
        report: r.str()?,
        tx_mode: r.str()?,
        tx_enabled: r.bool()?,
        transmitting: r.bool()?,
        decoding: r.bool()?,
        rx_df: r.u32()?,
        tx_df: r.u32()?,
        de_call: r.str()?,
        de_grid: r.str()?,
        dx_grid: r.str()?,
        ..Status::default()
    };
    s.tx_watchdog = if r.has(1) { r.bool()? } else { false };
    s.sub_mode = if r.has(4) { r.str()? } else { String::new() };
    s.fast_mode = if r.has(1) { r.bool()? } else { false };
    if r.has(1) {
        s.special_op = Some(r.u8()?);
    }
    if r.has(4) {
        let v = r.u32()?;
        s.freq_tolerance = Some((v != 0xffff_ffff).then_some(v));
    }
    if r.has(4) {
        let p = r.u32()?;
        s.tr_period = (p != 0xffff_ffff).then_some(p);
    }
    if r.has(4) {
        s.config = r.str()?;
    }
    if r.has(4) {
        s.tx_message = r.str()?;
    }
    Ok(s)
}

/// Answer a decode, as a double-click on it would.
pub fn reply(id: &str, d: &Decode, modifiers: u8) -> Vec<u8> {
    header(t::REPLY, id)
        .u32(d.time_ms)
        .i32(d.snr)
        .f64(d.dt)
        .u32(to_u32(d.df))
        .str(&d.mode)
        .str(&d.message)
        .bool(d.low_confidence)
        .u8(modifiers)
        .done()
}

pub fn halt_tx(id: &str, auto_only: bool) -> Vec<u8> {
    header(t::HALT_TX, id).bool(auto_only).done()
}

pub fn free_text(id: &str, text: &str, send: bool) -> Vec<u8> {
    header(t::FREE_TEXT, id).str(text).bool(send).done()
}

pub fn replay(id: &str) -> Vec<u8> {
    header(t::REPLAY, id).done()
}

/// Configure: empty strings and max quint32 mean "unchanged"; fast mode is a plain bool, so the caller passes the
/// current value when it means no change.
pub fn configure(id: &str, c: &WConfigure) -> Vec<u8> {
    let u = |v: Option<f64>| v.map_or(0xffff_ffff, to_u32);
    let s = |v: &Option<String>| v.clone().unwrap_or_default();
    header(t::CONFIGURE, id)
        .str(&s(&c.mode))
        .u32(u(c.freq_tolerance))
        .str(&s(&c.submode))
        .bool(c.fast_mode.unwrap_or(false))
        .u32(u(c.tr_period))
        .u32(u(c.rx_df))
        .str(&s(&c.dx_call))
        .str(&s(&c.dx_grid))
        .bool(c.generate.unwrap_or(false))
        .done()
}

/// Clear band activity (0), Rx frequency (1) or both (2).
pub fn clear(id: &str, window: u8) -> Vec<u8> {
    header(t::CLEAR, id).u8(window).done()
}

/// Set WSJT-X's grid for this session.
pub fn location(id: &str, grid: &str) -> Vec<u8> {
    header(t::LOCATION, id).str(grid).done()
}

/// Switch to another named WSJT-X configuration.
pub fn switch_config(id: &str, name: &str) -> Vec<u8> {
    header(t::SWITCH_CONFIG, id).str(name).done()
}

// What follows is what WSJT-X sends: for tests and the simulator.

pub fn heartbeat(id: &str, version: &str) -> Vec<u8> {
    header(t::HEARTBEAT, id).u32(3).str(version).str("").done()
}

pub fn decode(id: &str, d: &Decode) -> Vec<u8> {
    header(t::DECODE, id)
        .bool(d.is_new)
        .u32(d.time_ms)
        .i32(d.snr)
        .f64(d.dt)
        .u32(to_u32(d.df))
        .str(&d.mode)
        .str(&d.message)
        .bool(d.low_confidence)
        .bool(d.off_air)
        .done()
}

pub fn status(id: &str, s: &Status) -> Vec<u8> {
    header(t::STATUS, id)
        .u32(to_u32((s.dial_hz / 4_294_967_296.0).floor()))
        .u32(to_u32(s.dial_hz % 4_294_967_296.0))
        .str(&s.mode)
        .str(&s.dx_call)
        .str(&s.report)
        .str(&s.tx_mode)
        .bool(s.tx_enabled)
        .bool(s.transmitting)
        .bool(s.decoding)
        .u32(s.rx_df)
        .u32(s.tx_df)
        .str(&s.de_call)
        .str(&s.de_grid)
        .str(&s.dx_grid)
        .bool(s.tx_watchdog)
        .str(&s.sub_mode)
        .bool(s.fast_mode)
        .u8(s.special_op.unwrap_or(0))
        .u32(s.freq_tolerance.flatten().unwrap_or(0xffff_ffff))
        .u32(s.tr_period.unwrap_or(0xffff_ffff))
        .str(&s.config)
        .str(&s.tx_message)
        .done()
}

pub fn adif(id: &str, adif: &str) -> Vec<u8> {
    header(t::LOGGED_ADIF, id).str(adif).done()
}
