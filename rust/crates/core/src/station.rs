//! What the server works out for the station app (`src/features/station.ts`): filling a radio's port and sound devices
//! from what the computer has, checking a configuration sent by the page, and where a new version comes from.

use crate::config::Station;
use crate::log::js_string;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

pub const REPO: &str = "gemivnet/W1GIV";

/// The CI-V radios the station app knows (`CIV_MODEL_NAMES`).
pub const CIV_MODEL_NAMES: [&str; 8] = [
    "IC-735", "IC-275", "IC-375", "IC-475", "IC-575", "IC-1275", "IC-R7000", "IC-R7100",
];

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a fixed pattern")
}

/// USB serial chips found in radios and their CAT cables (vendor ids).
static RADIO_SERIAL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i-u)^(10c4|0403|1a86|067b|0c26)$"));
/// A radio's own sound card.
static RADIO_AUDIO: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i-u)usb[ _]audio[ _]codec|ic-[0-9]|ft-?[0-9]|ts-?[0-9]|k3|k4|flex"));

/// JavaScript's "false" of `!v`.
pub fn falsy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => !b,
        Some(Value::Number(n)) => n.as_f64().is_none_or(|n| n == 0.0 || n.is_nan()),
        Some(Value::String(s)) => s.is_empty(),
        _ => false,
    }
}

/// A list of the devices report, as `(devices.x ?? [])`: Err when it is there and is no list (the TypeScript throws).
fn list<'a>(devices: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match devices.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("devices.{key} is not a list")),
    }
}

/// `autoConfig`: the radio's serial port when exactly one USB serial chip of the kind radios use is there, the audio
/// devices when exactly one radio sound card is. A choice made on the page is never replaced.
pub fn auto_config(config: &Value, devices: &Value) -> Result<Value, String> {
    let mut out = match config {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    let serial: Vec<&Value> = list(devices, "serial")?
        .iter()
        .filter(|s| !falsy(s.get("vid")) && RADIO_SERIAL.is_match(&js_string(&s["vid"])))
        .collect();
    if let Some(Value::Object(radio)) = out.get_mut("radio")
        && falsy(radio.get("port"))
        && let [only] = serial.as_slice()
    {
        match only.get("path") {
            Some(p) => {
                radio.insert("port".into(), p.clone());
            }
            None => {
                radio.shift_remove("port");
            }
        }
    }
    let pick = |key: &str| -> Result<Vec<Value>, String> {
        Ok(list(devices, key)?
            .iter()
            .filter(|d| RADIO_AUDIO.is_match(&js_string(d)))
            .cloned()
            .collect())
    };
    let (play, cap) = (pick("playback")?, pick("capture")?);
    if matches!(out.get("audio"), None | Some(Value::Null)) {
        out.insert("audio".into(), json!({}));
    }
    if let Some(Value::Object(audio)) = out.get_mut("audio") {
        if falsy(audio.get("playback"))
            && let [only] = play.as_slice()
        {
            audio.insert("playback".into(), only.clone());
        }
        if falsy(audio.get("capture"))
            && let [only] = cap.as_slice()
        {
            audio.insert("capture".into(), only.clone());
        }
    }
    Ok(Value::Object(out))
}

/// A version a release can have; a development build offers no update.
pub fn releasable(v: &str) -> bool {
    static V: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z_.]+)?$"));
    V.is_match(v) && v != "0.0.0"
}

/// Where a station app of `version` comes from.
pub fn update_for(version: &str) -> Value {
    let base = format!("https://github.com/{REPO}/releases/download/v{version}");
    let file = format!("W1GIV-Station-Setup-{version}.exe");
    json!({
        "version": version,
        "windows": { "file": file, "url": format!("{base}/{file}"), "sums": format!("{base}/SHA256SUMS") },
        "image": format!("ghcr.io/{}-station:{version}", REPO.to_lowercase()),
    })
}

/// The station operating now: the first profile that is not archived and has not ended on `today`.
pub fn operating_station(stations: &[Station], today: &str) -> Value {
    stations
        .iter()
        .find(|x| !x.archive && x.to.as_deref().is_none_or(|t| t.is_empty() || t >= today))
        .map_or(Value::Null, |s| {
            let grid = if crate::jsutil::len16(&s.grid) > 6 {
                crate::jsutil::slice16(&s.grid, 0, 6)
            } else {
                s.grid.clone()
            };
            json!({ "callsign": s.callsign, "grid": grid })
        })
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn integer_in(v: Option<&Value>, lo: f64, hi: f64) -> bool {
    v.and_then(number)
        .is_some_and(|n| n.fract() == 0.0 && n >= lo && n <= hi)
}

fn one_of(v: &Value, list: &[u32]) -> bool {
    number(v).is_some_and(|n| list.iter().any(|x| f64::from(*x) == n))
}

/// `typeof v === 'object'` and not null, a list counting as an object without the fields.
fn object(v: &Value) -> Option<Map<String, Value>> {
    match v {
        Value::Object(m) => Some(m.clone()),
        Value::Array(_) => Some(Map::new()),
        _ => None,
    }
}

fn line_or_quote(s: &str) -> bool {
    s.contains(['\r', '\n', '"'])
}

static CIV_ADDRESS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i-u)^(0x)?[0-9a-f]{2}$"));

/// `configProblem`: what is wrong with a configuration from the page, or None. Err is where the TypeScript throws.
pub fn config_problem(c: &Value) -> Result<Option<String>, String> {
    let no = |s: &str| Ok(Some(s.to_string()));
    let Value::Object(x) = c else {
        return no("config is an object");
    };
    if let Some(r) = x.get("radio") {
        let Some(r) = object(r) else {
            return no("radio is an object");
        };
        if !integer_in(r.get("model"), 1.0, 99_999.0) {
            return no("radio.model is a hamlib model number (rigctl -l lists them)");
        }
        match r.get("port") {
            Some(Value::String(p)) if crate::jsutil::len16(p) <= 200 && !line_or_quote(p) => {}
            _ => return no("radio.port is a serial port (COM6, /dev/serial/by-id/...)"),
        }
        if r.get("baud")
            .is_some_and(|b| !one_of(b, &[1200, 4800, 9600, 19200, 38400, 57600, 115_200]))
        {
            return no("radio.baud is 1200 to 115200");
        }
        if r.get("civ")
            .is_some_and(|v| !CIV_ADDRESS.is_match(&js_string(v)))
        {
            return no("radio.civ is a CI-V address such as 0x88");
        }
        if r.get("rigctldPort").is_some() && !integer_in(r.get("rigctldPort"), 1024.0, 65_535.0) {
            return no("radio.rigctldPort is 1024 to 65535");
        }
        static EXTRA: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9A-Za-z_=,.:/ -]{0,200}$"));
        if r.get("extra")
            .is_some_and(|e| !e.as_str().is_some_and(|e| EXTRA.is_match(e)))
        {
            return no("radio.extra holds rigctld -C options (key=value,...)");
        }
    }
    if let Some(v) = x.get("civ") {
        let Some(v) = object(v) else {
            return no("civ is an object");
        };
        match v.get("port") {
            Some(Value::String(p))
                if !crate::jsutil::trim(p).is_empty()
                    && crate::jsutil::len16(p) <= 200
                    && !line_or_quote(p) => {}
            _ => return no("civ.port is a serial port (COM9, /dev/serial/by-id/...)"),
        }
        if v.get("baud")
            .is_some_and(|b| !one_of(b, &[300, 1200, 4800, 9600, 19200]))
        {
            return no("civ.baud is 300, 1200, 4800, 9600 or 19200");
        }
        let Some(radios) = v
            .get("radios")
            .and_then(Value::as_array)
            .filter(|a| a.len() <= 16)
        else {
            return no("civ.radios is a list of up to 16 radios");
        };
        let mut tcps: Vec<f64> = vec![];
        let mut addrs: Vec<String> = vec![];
        let rigctld = x
            .get("radio")
            .and_then(|r| r.get("rigctldPort"))
            .filter(|p| !p.is_null())
            .cloned()
            .unwrap_or_else(|| json!(4532));
        for r in radios {
            let Some(r) = object(r) else {
                return no("each CI-V radio is an object");
            };
            if !r
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(|m| CIV_MODEL_NAMES.contains(&m))
            {
                return Ok(Some(format!(
                    "civ radio model is one of {}",
                    CIV_MODEL_NAMES.join(", ")
                )));
            }
            if r.get("address")
                .is_some_and(|a| !CIV_ADDRESS.is_match(&js_string(a)))
            {
                return no("civ radio address is a CI-V address such as 34");
            }
            if !integer_in(r.get("tcp"), 1024.0, 65_535.0) {
                return no("civ radio tcp is a port from 1024 to 65535");
            }
            let tcp = r.get("tcp").and_then(number).unwrap_or_default();
            if tcps.contains(&tcp) || number(&rigctld) == Some(tcp) {
                return Ok(Some(format!(
                    "port {} is used twice",
                    crate::jsutil::number_to_string(tcp)
                )));
            }
            tcps.push(tcp);
            let named = r
                .get("address")
                .filter(|a| !a.is_null())
                .or_else(|| r.get("model"))
                .cloned()
                .unwrap_or(Value::Null);
            let Some(a) = named.as_str() else {
                return Err("(r.address ?? r.model).toLowerCase is not a function".into());
            };
            let a = a.to_lowercase();
            let a = a.strip_prefix("0x").unwrap_or(&a).to_string();
            if addrs.contains(&a) {
                let said = js_string(&named);
                return Ok(Some(format!(
                    "two radios on the bus with the same address ({said}): give one its own address"
                )));
            }
            addrs.push(a);
        }
    }
    for k in ["playback", "capture"] {
        if let Some(v) = x.get("audio").and_then(|a| a.get(k))
            && !v
                .as_str()
                .is_some_and(|v| crate::jsutil::len16(v) <= 120 && !line_or_quote(v))
        {
            return Ok(Some(format!("audio.{k} is a device name")));
        }
    }
    if let Some(v) = x.get("wsjtx").and_then(|w| w.get("path"))
        && !v
            .as_str()
            .is_some_and(|v| crate::jsutil::len16(v) <= 300 && !line_or_quote(v))
    {
        return no("wsjtx.path is a file path");
    }
    static UDP: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9A-Za-z_.-]+:[0-9]{1,5}$"));
    if x.get("udp").is_some_and(|u| !UDP.is_match(&js_string(u))) {
        return no("udp is host:port");
    }
    Ok(None)
}

/// Whether a station app of this version reads PTT only after Hamlib's memory of its own `T 0` is gone (500 ms), so
/// its "done" without a word of doubt is the radio's word: released versions from 1.14.12 on. Anything else, also a
/// development build, is not taken at its word.
pub fn waits_after_unkey(version: &str) -> bool {
    let mut n = version.split('.').map(|p| {
        (!p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
            .then(|| p.parse::<u32>().ok())
            .flatten()
    });
    let got = [n.next(), n.next(), n.next(), n.next()];
    matches!(got, [Some(Some(a)), Some(Some(b)), Some(Some(c)), None] if (a, b, c) >= (1, 14, 12))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_candidate_fills_a_blank() {
        let d = json!({ "serial": [{ "path": "COM6", "vid": "10C4" }, { "path": "COM1" }], "playback": ["Speakers (USB Audio CODEC )", "HDMI"], "capture": [] });
        let c = auto_config(&json!({ "radio": { "model": 3070, "port": "" } }), &d).unwrap();
        assert_eq!(c["radio"]["port"], "COM6");
        assert_eq!(c["audio"]["playback"], "Speakers (USB Audio CODEC )");
        assert!(c["audio"].get("capture").is_none());
        let kept = auto_config(&json!({ "radio": { "model": 1, "port": "COM9" } }), &d).unwrap();
        assert_eq!(kept["radio"]["port"], "COM9");
    }

    #[test]
    fn releases_only() {
        assert!(releasable("1.2.3") && releasable("1.2.3-rc.1"));
        assert!(!releasable("0.0.0") && !releasable("1.2.3+local") && !releasable("1.2"));
    }

    #[test]
    fn which_apps_are_believed() {
        for v in ["1.14.12", "1.14.13", "1.15.0", "2.0.0"] {
            assert!(waits_after_unkey(v), "{v}");
        }
        for v in [
            "1.14.11",
            "1.13.99",
            "0.0.0-dev",
            "",
            "1.15",
            "1.14.12-dev",
            "1.14.12.1",
            "x.y.z",
        ] {
            assert!(!waits_after_unkey(v), "{v}");
        }
    }
}
