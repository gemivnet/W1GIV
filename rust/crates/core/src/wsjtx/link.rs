//! Who may talk to the UDP link, which packet starts an instance, and which is forgotten.

use super::types::{Instance, Status};
use crate::jsutil;

pub const MAX_DECODES: usize = 400;
pub const MAX_INSTANCES: usize = 8;
/// Instances one address may have.
pub const MAX_PER_ADDRESS: usize = 4;
pub const MAX_PACKET: usize = 16_384;
/// Longest instance id taken, in UTF-16 units.
pub const MAX_ID: usize = 64;
pub const STALE_MS: f64 = 60_000.0;
/// An instance is forgotten this long after its last packet.
pub const FORGET_MS: f64 = 600_000.0;
/// The hold an address has on an id lasts this long after its last packet.
pub const PIN_MS: f64 = 3_600_000.0;

/// The default of `W1GIV_WSJTX_ALLOW`: loopback and the private ranges.
pub const DEFAULT_ALLOW: &str = "127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16";

/// Whether an address may talk to the link; `spec` is a comma list of addresses or IPv4 CIDRs, "!" to exclude.
pub fn allowed(address: &str, spec: &str) -> bool {
    let ip = address.strip_prefix("::ffff:").unwrap_or(address);
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let n = |a: &str| a.split('.').fold(0.0, |x, o| x * 256.0 + jsutil::number(o));
    let matches = |rule: &str| {
        let mut it = rule.split('/');
        let base = it.next().unwrap_or("");
        match it.next() {
            None | Some("") => base == ip,
            Some(bits) => {
                // plain division: JS bit operators are signed 32-bit
                let e = 32.0 - jsutil::number(bits);
                let span = if e.is_nan() { f64::NAN } else { 2f64.powf(e) };
                (n(ip) / span).floor() == (n(base) / span).floor()
            }
        }
    };
    let rules: Vec<&str> = spec
        .split(',')
        .map(jsutil::trim)
        .filter(|x| !x.is_empty())
        .collect();
    if rules
        .iter()
        .any(|r| r.strip_prefix('!').is_some_and(matches))
    {
        return false;
    }
    rules.iter().any(|r| !r.starts_with('!') && matches(r))
}

/// Named by itself in `spec`, not only inside a range: the operator says that computer is his.
pub fn named(address: &str, spec: &str) -> bool {
    let ip = address.strip_prefix("::ffff:").unwrap_or(address);
    spec.split(',')
        .map(jsutil::trim)
        .any(|r| r.strip_suffix("/32").unwrap_or(r) == ip)
}

/// A Status that a WSJT-X set up for a station could have sent: anything else on the port starts no instance.
pub fn real_status(s: &Status) -> bool {
    let call = &s.de_call;
    (3..=13).contains(&call.len())
        && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && call.bytes().any(|b| b.is_ascii_digit())
        && (2..=12).contains(&s.mode.len())
        && s.mode
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'+' | b'-'))
        && s.dial_hz >= 0.0
        && s.dial_hz < 1e12
}

/// Whether a packet is taken at all, before anything else is looked at.
pub fn readable_id(id: &str) -> bool {
    !id.is_empty() && jsutil::len16(id) <= MAX_ID
}

/// Whether an unknown instance id may start an instance with this packet: only a real Status does; after a silence
/// any packet of a pinned id brings it back. (A logged QSO is handled before this and never thrown away.)
pub fn may_start(pinned: bool, is_close: bool, status: Option<&Status>) -> bool {
    !is_close && (pinned || status.is_some_and(real_status))
}

/// The instances to drop so that one more from `address` fits, or None when there is no room. A silent one makes way;
/// one that is being heard never does. `list` is in the order they were first heard.
pub fn make_room(list: &[(&str, &str, f64)], address: &str, now: f64) -> (Vec<String>, bool) {
    let mut gone: Vec<String> = Vec::new();
    let mut fits = |same_address: bool, max: usize| {
        let group: Vec<&(&str, &str, f64)> = list
            .iter()
            .filter(|i| !gone.iter().any(|g| g == i.0))
            .filter(|i| !same_address || i.1 == address)
            .collect();
        if group.len() < max {
            return true;
        }
        let mut old: Vec<&&(&str, &str, f64)> =
            group.iter().filter(|i| now - i.2 > STALE_MS).collect();
        old.sort_by(|a, b| a.2.total_cmp(&b.2));
        let Some(first) = old.first() else {
            return false;
        };
        gone.push(first.0.to_string());
        true
    };
    let ok = fits(true, MAX_PER_ADDRESS) && fits(false, MAX_INSTANCES);
    (gone, ok)
}

/// Two computers say they are WSJT-X now. Only one of them can have the station app and the radio, and the server cannot
/// tell which (a UDP sender proves nothing): nothing is pressed, tuned or reported by itself until one is left, or
/// until the operator has named each of them in `spec` (`W1GIV_WSJTX_ALLOW`).
pub fn crowded<'a>(list: impl Iterator<Item = &'a Instance>, spec: &str, now: f64) -> bool {
    let from: std::collections::HashSet<&str> = list
        .filter(|i| now - i.last_seen < STALE_MS)
        .map(|i| i.address.as_str())
        .collect();
    from.len() > 1 && !from.iter().all(|a| named(a, spec))
}

/// Longest decode text kept (WSJT-X's own are 37 characters, other programs' somewhat longer) and longest mode.
pub const MAX_TEXT: usize = 100;
pub const MAX_MODE: usize = 16;
/// Fresh decodes written to the log in any 15 seconds: a full band is a few hundred.
pub const MAX_KEPT: u32 = 1500;
/// QSOs taken from one LoggedADIF packet (WSJT-X sends one), and in a minute.
pub const MAX_LOGGED: usize = 10;
pub const MAX_LOGGED_MINUTE: u32 = 60;

/// Not heard from for 10 minutes.
pub fn forgotten(inst: &Instance, now: f64) -> bool {
    now - inst.last_seen > FORGET_MS
}

/// The instance to talk to when none is named: the one heard from most recently (the first of equals).
pub fn latest<'a>(list: impl Iterator<Item = &'a Instance>) -> Option<&'a Instance> {
    list.fold(None, |best, i| match best {
        Some(b) if b.last_seen >= i.last_seen => Some(b),
        _ => Some(i),
    })
}

/// `W1GIV_WSJTX_PORT`: None when the link is off; an error when it is no port.
pub fn listen_port(env: Option<&str>) -> Result<Option<u16>, String> {
    let p = env.unwrap_or("2237");
    if p == "off" || p == "0" {
        return Ok(None);
    }
    let n = jsutil::number(p);
    if n.fract() != 0.0 || !(1.0..=65535.0).contains(&n) {
        return Err(format!(
            "W1GIV_WSJTX_PORT {p} is not a port; the link is off"
        ));
    }
    Ok(Some(n as u16))
}
