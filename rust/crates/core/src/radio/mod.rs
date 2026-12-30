//! The pure part of what commands a radio (`src/features/rigs/rigctld.ts` and its users): reading a rigctld answer and
//! address, the band limits of a radio, and the sums of the scanner, the noise scan, the tune carrier and the Doppler
//! tracker.

pub mod noise;

use crate::jsutil;
use crate::qso::band_from_freq;

/// `band_from_freq` of a frequency in Hz; None for 0 and NaN too.
pub fn band_of_hz(hz: f64) -> Option<&'static str> {
    band_from_freq(Some(&jsutil::number_to_string(hz / 1e6)))
}

/// `parseAddress`: "host", "host:port", "[v6]:port" (default 4532).
pub fn parse_address(a: &str) -> Option<(String, u32)> {
    let s = jsutil::trim(a);
    if s.is_empty() {
        return None;
    }
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
    if let Some(rest) = s.strip_prefix('[')
        && let Some((host, after)) = rest.split_once(']')
        && !host.is_empty()
    {
        if after.is_empty() {
            return Some((host.to_string(), 4532));
        }
        if let Some(p) = after.strip_prefix(':').filter(|p| digits(p)) {
            return Some((host.to_string(), p.parse().unwrap_or(u32::MAX)));
        }
    }
    let (host, port) = match s.split_once(':') {
        Some((h, p)) if digits(p) => (h, p.parse::<u64>().unwrap_or(u64::MAX)),
        Some(_) => return None,
        None => (s, 4532),
    };
    if host.is_empty() || host.chars().any(crate::rigs::is_space) {
        return None;
    }
    (port > 0 && port < 65536).then(|| (host.to_string(), port as u32))
}

/// Whether an address a rig's NAME resolved to may be connected to (`rigIpAllowed`): private networks only, so a name
/// that somebody else answers for cannot point the server at itself or out to the internet. The docker networks and
/// 100.64.0.0/10 (Tailscale) stay allowed here: `host.docker.internal` and tailnet names are real setups.
pub fn ip_allowed(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

/// Why a rigctld address may not be saved (`rigAddressError`), or None: shack LAN addresses only.
pub fn address_error(a: &str) -> Option<String> {
    let s = jsutil::trim(a);
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
    let v6 = s
        .strip_prefix('[')
        .and_then(|r| r.split_once("]:"))
        .filter(|(h, p)| !h.is_empty() && !h.contains(']') && digits(p))
        .map(|(h, p)| (h, p, true));
    let v4 = s
        .split_once(':')
        .filter(|(h, p)| {
            !h.is_empty()
                && !h
                    .chars()
                    .any(|c| crate::rigs::is_space(c) || c == '[' || c == ']')
                && digits(p)
        })
        .map(|(h, p)| (h, p, false));
    let Some((host, port, is_v6)) = v6.or(v4) else {
        return Some("rigctld address must be host:port, like pi.lan:4532".into());
    };
    let host = host.to_lowercase();
    if !port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p)) {
        return Some("the rigctld port must be 1 to 65535".into());
    }
    let lan = "use the station computer's or shack Pi's LAN address (10.x, 192.168.x, or a .lan, .local, .home.arpa or .internal name)";
    if is_v6 {
        let b = host.as_bytes();
        let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
        if host == "::1"
            || host == "::"
            || ["fe8", "fe9", "fea", "feb"]
                .iter()
                .any(|p| host.starts_with(p))
            || host.starts_with("::ffff:")
        {
            return Some(format!("{host} is not a LAN address: {lan}"));
        }
        if b.len() > 4
            && b[0] == b'f'
            && (b[1] == b'c' || b[1] == b'd')
            && hex(b[2])
            && hex(b[3])
            && b[4] == b':'
        {
            return None;
        }
        return Some(format!("{host} is not a LAN address: {lan}"));
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| digits(p) && p.len() <= 3) {
        // the resolver reads a leading zero as octal: 010.0.0.1 is 8.0.0.1, not 10.0.0.1
        if parts.iter().any(|p| p.len() > 1 && p.starts_with('0')) {
            return Some(format!(
                "{host} is not an IP address: write it without leading zeros"
            ));
        }
        let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(999)).collect();
        let (x, y) = (n[0], n[1]);
        if n.iter().any(|o| *o > 255) {
            return Some(format!("{host} is not an IP address"));
        }
        return match () {
            _ if x == 127 => Some(format!("{host} is loopback (this server itself): {lan}")),
            _ if x == 0 => Some(format!("{host} is not a real address: {lan}")),
            _ if x == 172 && (16..=31).contains(&y) => Some(format!(
                "{host} is in 172.16.0.0/12, the docker networks: {lan}"
            )),
            _ if x == 169 && y == 254 => Some(format!("{host} is link-local: {lan}")),
            _ if x == 10 || (x == 192 && y == 168) => None,
            _ => Some(format!("{host} is not a private LAN address: {lan}")),
        };
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return Some(format!("{host} is loopback (this server itself): {lan}"));
    }
    let labels = |h: &str| {
        !h.is_empty()
            && h.split('.').all(|l| {
                !l.is_empty()
                    && l.bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            })
    };
    if [".lan", ".local", ".home.arpa", ".internal"]
        .iter()
        .any(|end| host.strip_suffix(end).is_some_and(labels))
    {
        return None;
    }
    Some(format!("{host} is not a LAN name: {lan}"))
}

/// One extended rigctld answer (`parseReply`): the body lines and their `Key: value` pairs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub lines: Vec<String>,
    values: Vec<(String, String)>,
}

impl Reply {
    pub fn value(&self, key: &str) -> Option<&str> {
        // the last one of a name wins, as in an object
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn line(&self, i: usize) -> Option<&str> {
        self.lines.get(i).map(String::as_str)
    }

    /// `first(r)`: the first value without its key.
    pub fn first(&self) -> String {
        let l = self.line(0).unwrap_or("");
        jsutil::trim(key_value(l).map_or(l, |(_, v)| v)).to_string()
    }
}

/// `^([A-Za-z][\w ]*?):\s*(.*)$`
fn key_value(l: &str) -> Option<(&str, &str)> {
    let (k, v) = l.split_once(':')?;
    let ok = k.starts_with(|c: char| c.is_ascii_alphabetic())
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ');
    ok.then(|| (k, jsutil::trim_start(v)))
}

fn hamlib_error(code: i64) -> Option<&'static str> {
    Some(match code {
        -1 => "invalid parameter",
        -2 => "invalid configuration",
        -4 => "not implemented",
        -5 => "communication timed out",
        -6 => "IO error",
        -8 => "protocol error",
        -9 => "command rejected by the rig",
        -11 => "not available",
        _ => return None,
    })
}

/// Codes that mean the rig will never answer this read.
pub fn unsupported(code: i32) -> bool {
    code == -11 || code == -4
}

/// Where a reply ends in what has arrived: the end of the first `^RPRT -?\d+\r?\n` line.
pub fn reply_end(buf: &[u8]) -> Option<usize> {
    let mut start = 0;
    while start < buf.len() {
        let nl = start + buf[start..].iter().position(|&c| c == b'\n')?;
        let line = &buf[start..nl];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(code) = line.strip_prefix(b"RPRT ") {
            let code = code.strip_prefix(b"-").unwrap_or(code);
            if !code.is_empty() && code.iter().all(u8::is_ascii_digit) {
                return Some(nl + 1);
            }
        }
        start = nl + 1;
    }
    None
}

/// The answer, or `(message, code)` for a negative `RPRT`.
pub fn parse_reply(chunk: &str) -> Result<Reply, (String, i32)> {
    let lines: Vec<&str> = chunk
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.is_empty())
        .collect();
    let last = lines.last().copied().unwrap_or("");
    let code = last
        .strip_prefix("RPRT ")
        .map(|r| {
            let end = r
                .char_indices()
                .find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-')))
                .map_or(r.len(), |(i, _)| i);
            r[..end].parse::<i64>().unwrap_or(i64::MIN)
        })
        .unwrap_or(i64::MIN);
    if code != 0 {
        let why = hamlib_error(code).map_or(String::new(), |w| format!(" ({w})"));
        let shown = if code == i64::MIN {
            "NaN".to_string()
        } else {
            code.to_string()
        };
        return Err((
            format!("rigctld error {shown}{why}"),
            code.clamp(-1_000_000, 1_000_000) as i32,
        ));
    }
    let body: &[&str] = if lines.len() > 1 {
        &lines[1..lines.len() - 1]
    } else {
        &[]
    };
    let mut r = Reply::default();
    for (i, l) in body.iter().enumerate() {
        match key_value(l) {
            Some((k, v)) => r.values.push((k.to_string(), v.to_string())),
            None => r.values.push((i.to_string(), jsutil::trim(l).to_string())),
        }
        r.lines.push(l.to_string());
    }
    Ok(r)
}

// ── a radio's power by band (`rigs/power.ts`) ───────────────────────────────────────────────────────────────────

const MAX_BY_BAND: [(&str, &str, f64); 12] = [
    ("IC-7100", "2M", 50.0),
    ("IC-7100", "70CM", 35.0),
    ("IC-275H", "2M", 100.0),
    ("IC-275A", "2M", 25.0),
    ("IC-475H", "70CM", 75.0),
    ("IC-475A", "70CM", 25.0),
    ("IC-375A", "1.25M", 25.0),
    ("IC-1275A", "23CM", 10.0),
    ("IC-575H", "10M", 100.0),
    ("IC-575H", "6M", 100.0),
    ("IC-575A", "10M", 10.0),
    ("IC-575A", "6M", 10.0),
];

/// `bandMaxPower`: the radio's maximum on the band of `hz`.
pub fn band_max_power(model: &str, max: Option<f64>, hz: Option<f64>) -> Option<f64> {
    let max = max.filter(|m| *m != 0.0 && !m.is_nan())?;
    let band = hz.filter(|h| *h != 0.0 && !h.is_nan()).and_then(band_of_hz);
    let mut m: String = model
        .to_uppercase()
        .chars()
        .filter(|c| !crate::rigs::is_space(*c))
        .collect();
    if let Some(rest) = m.strip_prefix("ICOM") {
        m = rest.to_string();
    }
    let limit = band.and_then(|b| {
        MAX_BY_BAND
            .iter()
            .find(|(r, x, _)| *r == m && x.eq_ignore_ascii_case(b))
            .map(|x| x.2)
    });
    Some(limit.map_or(max, |l| l.min(max)))
}

// ── the tune carrier (`tune.ts`) ────────────────────────────────────────────────────────────────────────────────

/// Where FM or AM may key up on the US bands, in kHz.
pub const PHONE_KHZ: [(f64, f64); 13] = [
    (1800.0, 2000.0),
    (3600.0, 4000.0),
    (7125.0, 7300.0),
    (14150.0, 14350.0),
    (18110.0, 18168.0),
    (21200.0, 21450.0),
    (24930.0, 24990.0),
    (28300.0, 29700.0),
    (50100.0, 54000.0),
    (144100.0, 148000.0),
    (222000.0, 225000.0),
    (420000.0, 450000.0),
    (902000.0, 928000.0),
];
const PHONE_23CM: (f64, f64) = (1240000.0, 1300000.0);

/// `carrierMode`: the mode asked for, or RTTY (a plain carrier) where FM or AM would leave the phone segments.
pub fn carrier_mode(hz: f64, mode: &str) -> &str {
    let inside = PHONE_KHZ
        .iter()
        .chain([PHONE_23CM].iter())
        .any(|(lo, hi)| hz / 1000.0 - 8.0 >= *lo && hz / 1000.0 + 8.0 <= *hi);
    if mode == "RTTY" || inside {
        mode
    } else {
        "RTTY"
    }
}

/// A voice frequency on HF (`onPhone`).
pub fn on_phone(hz: f64) -> bool {
    hz > 3_000_000.0
        && hz < 30_000_000.0
        && PHONE_KHZ
            .iter()
            .any(|(lo, hi)| hz / 1000.0 >= *lo && hz / 1000.0 <= *hi)
}

/// What a license class (by its FCC name) may use of the HF bands it has only part of (`classAllows`).
pub fn class_allows(class: Option<&str>, hz: f64, half_hz: f64) -> bool {
    type Part = (&'static str, &'static [(f64, f64)]);
    const GENERAL: &[Part] = &[
        ("80M", &[(3525.0, 3600.0), (3800.0, 4000.0)]),
        ("40M", &[(7025.0, 7125.0), (7175.0, 7300.0)]),
        ("20M", &[(14025.0, 14150.0), (14225.0, 14350.0)]),
        ("15M", &[(21025.0, 21200.0), (21275.0, 21450.0)]),
    ];
    const ADVANCED: &[Part] = &[
        ("80M", &[(3525.0, 3600.0), (3700.0, 4000.0)]),
        ("40M", &[(7025.0, 7300.0)]),
        ("20M", &[(14025.0, 14150.0), (14175.0, 14350.0)]),
        ("15M", &[(21025.0, 21200.0), (21225.0, 21450.0)]),
    ];
    const TECH: &[Part] = &[
        ("2190M", &[]),
        ("630M", &[]),
        ("160M", &[]),
        ("80M", &[(3525.0, 3600.0)]),
        ("60M", &[]),
        ("40M", &[(7025.0, 7125.0)]),
        ("30M", &[]),
        ("20M", &[]),
        ("17M", &[]),
        ("15M", &[(21025.0, 21200.0)]),
        ("12M", &[]),
        ("10M", &[(28000.0, 28500.0)]),
    ];
    // a Novice has the Technician's part of HF, 222 to 225 MHz and 1270 to 1295 MHz, and nothing else (97.301(e), (f))
    const NOVICE: &[Part] = &[
        ("6M", &[]),
        ("4M", &[]),
        ("2M", &[]),
        ("70CM", &[]),
        ("33CM", &[]),
        ("23CM", &[(1_270_000.0, 1_295_000.0)]),
        ("13CM", &[]),
        ("9CM", &[]),
        ("6CM", &[]),
        ("3CM", &[]),
        ("1.25CM", &[]),
        ("6MM", &[]),
        ("4MM", &[]),
        ("2.5MM", &[]),
        ("2MM", &[]),
        ("1MM", &[]),
    ];
    let table = match class {
        Some("General") => GENERAL,
        Some("Advanced") => ADVANCED,
        Some("Technician" | "Technician Plus" | "Novice") => TECH,
        _ => return true,
    };
    let Some(band) = band_of_hz(hz) else {
        return true;
    };
    let more = if class == Some("Novice") { NOVICE } else { &[] };
    match table
        .iter()
        .chain(more)
        .find(|(b, _)| b.eq_ignore_ascii_case(band))
    {
        None => true,
        Some((_, r)) => r
            .iter()
            .any(|(lo, hi)| (hz - half_hz) / 1000.0 >= *lo && (hz + half_hz) / 1000.0 <= *hi),
    }
}

/// `sweepFreqs`: `n` evenly spaced frequencies, rounded to 1 kHz.
pub fn sweep_freqs(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| jsutil::round((lo + ((hi - lo) * i as f64) / (n as f64 - 1.0)) / 1000.0) * 1000.0)
        .collect()
}

// ── the scanner ─────────────────────────────────────────────────────────────────────────────────────────────────

/// `hamlibMode`: None for digital voice modes an analog scan cannot hear.
pub fn hamlib_mode(m: &str) -> Option<&'static str> {
    Some(match m.to_uppercase().as_str() {
        "FM" | "NFM" => "FM",
        "WFM" => "WFM",
        "AM" => "AM",
        "USB" => "USB",
        "LSB" => "LSB",
        "CW" => "CW",
        _ => return None,
    })
}

/// `civAddress`: the address in a rig's CI-V note ("CI-V 0x88, 19200 baud", or just "88").
pub fn civ_address(note: &str) -> Option<u8> {
    let b = note.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    for i in 0..b.len().saturating_sub(3) {
        if b[i] == b'0'
            && (b[i + 1] | 0x20) == b'x'
            && b[i + 2].is_ascii_hexdigit()
            && b[i + 3].is_ascii_hexdigit()
            && b.get(i + 4).is_none_or(|c| !word(*c))
        {
            return u8::from_str_radix(&note[i + 2..i + 4], 16).ok();
        }
    }
    let t = jsutil::trim(note);
    (t.len() == 2 && t.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| u8::from_str_radix(t, 16).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_and_addresses() {
        assert_eq!(reply_end(b"get_freq:\nFrequency: 1\nRPRT 0\nx"), Some(30));
        assert_eq!(reply_end(b"get_freq:\nRPRT 0"), None);
        let r = parse_reply("get_mode:\nMode: USB\nPassband: 2400\nRPRT 0\n").unwrap();
        assert_eq!((r.value("Mode"), r.first().as_str()), (Some("USB"), "USB"));
        assert_eq!(
            parse_reply("t:\nRPRT -11\n").unwrap_err().0,
            "rigctld error -11 (not available)"
        );
        assert_eq!(parse_address(" pi.lan "), Some(("pi.lan".into(), 4532)));
        assert_eq!(parse_address("pi.lan:0"), None);
        assert_eq!(parse_address("[::1]:5"), Some(("::1".into(), 5)));
        assert_eq!(civ_address("CI-V 0x88, 19200 baud"), Some(0x88));
        assert_eq!(civ_address(" a4 "), Some(0xa4));
    }

    #[test]
    fn a_rig_address_is_a_private_one() {
        for a in [
            "010.010.010.010:4532",
            "010.0.0.1:80",
            "10.0.0.08:1",
            "192.168.1.05:4532",
        ] {
            assert!(address_error(a).is_some(), "{a}");
        }
        for a in ["10.0.0.5:4532", "192.168.1.20:4532", "pi.lan:4532"] {
            assert_eq!(address_error(a), None, "{a}");
        }
        for (ip, ok) in [
            ("10.0.0.3", true),
            ("192.168.1.2", true),
            ("172.17.0.1", true),
            ("100.64.0.9", true),
            ("fd00::7", true),
            ("fe80::1", true),
            ("127.0.0.1", false),
            ("0.0.0.0", false),
            ("169.254.169.254", false),
            ("8.8.8.8", false),
            ("::1", false),
            ("::ffff:127.0.0.1", false),
            ("2001:db8::1", false),
        ] {
            assert_eq!(ip_allowed(ip.parse().unwrap()), ok, "{ip}");
        }
    }

    #[test]
    fn power_by_band() {
        assert_eq!(
            band_max_power("Icom IC-7100", Some(100.0), Some(435e6)),
            Some(35.0)
        );
        assert_eq!(
            band_max_power("IC-7100", Some(100.0), Some(14e6)),
            Some(100.0)
        );
        assert_eq!(
            band_max_power("IC-575A", Some(100.0), Some(50.2e6)),
            Some(10.0)
        );
        assert_eq!(band_max_power("x", None, Some(1.0)), None);
    }

    #[test]
    fn a_novice_and_a_technician_have_no_more_than_theirs() {
        assert!(!class_allows(Some("Technician"), 475_000.0, 150.0));
        assert!(!class_allows(Some("Novice"), 146_000_000.0, 150.0));
        assert!(class_allows(Some("Novice"), 223_000_000.0, 150.0));
        assert!(class_allows(Some("Technician"), 146_000_000.0, 150.0));
        assert!(!class_allows(Some("Novice"), 1_296_000_000.0, 150.0));
    }
}
