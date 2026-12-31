//! Rigs client (web/src/api/rigs.ts): the parts the shell needs; each screen adds its own.
use super::*;
use crate::util::SafeSet;
use leptos::prelude::*;
use send_wrapper::SendWrapper;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rig {
    pub id: i64,
    pub name: String,
    pub maker: String,
    pub model: String,
    pub kind: String,
    pub bands: Vec<String>,
    pub modes: Vec<String>,
    pub max_power: Option<f64>,
    pub control: String,
    pub rigctld: String,
    pub hamlib_model: Option<i64>,
    pub civ: String,
    pub notes: String,
    pub channels: Option<i64>,
    pub sort: i64,
    pub coverage: String,
    pub active: bool,
    pub profile: RigProfile,
    pub hardware: String,
    pub firmware: String,
    pub firmware_date: String,
    pub bootloader: String,
    pub serial: String,
    pub cable: String,
    pub service_notes: String,
    pub preset: RigPreset,
    pub qsos: RigQsos,
}
/// A radio's profile (src/features/rigs/fit.ts): what its memory channels can hold; empty = not known.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RigProfile {
    pub name_len: Option<i64>,
    pub tx: String,
    pub mem_modes: Vec<String>,
    pub ctcss: Option<bool>,
    pub dcs: Option<bool>,
    pub tones: Vec<f64>,
    pub split: Option<bool>,
    pub max_offset_mhz: Option<f64>,
    pub steps: Vec<f64>,
    pub scan_lists: Option<i64>,
    pub powers: String,
    pub programming: String,
    pub banks: String,
    pub bank_size: Option<i64>,
    pub bank_word: String,
    pub number_from: Option<i64>,
    pub bank_in_label: Option<bool>,
    pub settings: std::collections::BTreeMap<String, Vec<String>>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RigPreset {
    pub antenna_id: Option<i64>,
    pub antenna: Option<String>,
    pub power: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RigQsos {
    pub count: i64,
    pub last: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RigState {
    pub id: i64,
    pub status: String,
    pub freq: Option<f64>,
    pub mode: Option<String>,
    pub passband: Option<f64>,
    pub notice: Option<String>,
    pub strength: Option<f64>,
    pub power_level: Option<f64>,
    pub power: Option<f64>,
    pub swr: Option<f64>,
    pub fwd: Option<f64>,
    pub alc: Option<f64>,
    pub ptt: Option<bool>,
    pub error: Option<String>,
    pub at: String,
    /// Set by the page: the server itself stopped answering, so the rest is the last known.
    #[serde(skip)]
    pub unreachable: bool,
}
pub async fn list() -> ApiResult<Vec<Rig>> {
    get("/api/rigs").await
}
pub async fn active() -> ApiResult<Rig> {
    get("/api/rigs/active").await
}
/// Whether the memory library holds anything, without fetching it (megabytes).
pub async fn any_memories() -> ApiResult<bool> {
    let l: Vec<Value> = get("/api/rigs/memories?some=1").await?;
    Ok(!l.is_empty())
}

/// The live state of one rig ('active' follows the active rig) from the event stream, as a signal.
pub fn use_rig_state(id: &str) -> RwSignal<Option<RigState>> {
    let sig = RwSignal::new(None::<RigState>);
    let url = format!("/api/rigs/{id}/stream");
    let off = stream::subscribe(&url, move |d, down| {
        let st = d.and_then(|v| serde_json::from_value::<RigState>(v).ok());
        sig.sset(match (st, down) {
            (Some(mut s), true) => {
                s.unreachable = true;
                Some(s)
            }
            (None, true) => Some(RigState {
                status: "offline".into(),
                unreachable: true,
                ..Default::default()
            }),
            (s, false) => s,
        });
    });
    let off = SendWrapper::new(off);
    on_cleanup(move || (off.take())());
    sig
}

pub async fn set(id: &str, v: &Value) -> ApiResult<RigState> {
    post(&format!("/api/rigs/{id}/set"), v).await
}
pub struct Tune {
    pub freq: i64,
    pub mode: Option<&'static str>,
}
/// Tune the active rig.
pub async fn set_active_rig(t: &Tune) -> ApiResult<RigState> {
    let mut v = json!({ "freq": t.freq });
    if let Some(m) = t.mode {
        v["mode"] = json!(m);
    }
    set("active", &v).await
}
/// Why the active rig cannot be tuned from here ('' when it can).
pub fn rig_control_why(r: Option<&Rig>) -> String {
    match r {
        None => "No active rig. Pick one on the Rigs page.".into(),
        Some(r) if r.control != "rigctld" => {
            "This radio is not computer controlled. Set Control on the Rigs page.".into()
        }
        Some(r) if r.rigctld.trim().is_empty() => "Set its address on the Rigs page.".into(),
        _ => String::new(),
    }
}

/// Standard dial frequencies (Hz) by mode and band, from WSJT-X's own default list.
pub fn dial_list(mode: &str) -> &'static [(&'static str, i64)] {
    match mode {
        "FT8" => &[
            ("160m", 1_840_000),
            ("80m", 3_573_000),
            ("60m", 5_357_000),
            ("40m", 7_074_000),
            ("30m", 10_136_000),
            ("20m", 14_074_000),
            ("17m", 18_100_000),
            ("15m", 21_074_000),
            ("12m", 24_915_000),
            ("10m", 28_074_000),
            ("6m", 50_313_000),
            ("2m", 144_174_000),
            ("70cm", 432_174_000),
        ],
        "FT4" => &[
            ("80m", 3_575_000),
            ("40m", 7_047_500),
            ("30m", 10_140_000),
            ("20m", 14_080_000),
            ("17m", 18_104_000),
            ("15m", 21_140_000),
            ("12m", 24_919_000),
            ("10m", 28_180_000),
            ("6m", 50_318_000),
            ("2m", 144_170_000),
        ],
        _ => &[],
    }
}
const DATA_MODES: &[&str] = &[
    "PKT", "FT8", "FT4", "JS8", "PSK", "RTTY", "MFSK", "OLIVIA", "JT", "WSPR", "Q65", "MSK",
    "DIGI", "DATA",
];
/// The rig mode family a spot or mode name needs: CW, SSB, AM, FM or DATA (data runs over SSB).
pub fn mode_family(mode: &str) -> &'static str {
    let m = mode.to_uppercase();
    if m.is_empty() {
        ""
    } else if m.starts_with("CW") {
        "CW"
    } else if matches!(m.as_str(), "SSB" | "USB" | "LSB" | "PHONE") {
        "SSB"
    } else if m == "AM" {
        "AM"
    } else if m.contains("FM") {
        "FM"
    } else if DATA_MODES.iter().any(|d| m.starts_with(d)) {
        "DATA"
    } else {
        ""
    }
}
const CH60: [f64; 4] = [5332.0, 5348.0, 5373.0, 5405.0];
/// What tuning to a spot (kHz) sets: the dial frequency and the rig mode.
pub fn spot_tune(khz: f64, mode: &str) -> Tune {
    let fam = mode_family(mode);
    let sideband = if khz >= 10_000.0 || (khz >= 5_250.0 && khz <= 5_450.0) {
        "USB"
    } else {
        "LSB"
    };
    let m: Option<&'static str> = match fam {
        "CW" => Some("CW"),
        "SSB" => Some(sideband),
        "DATA" => Some("PKTUSB"),
        "AM" => Some("AM"),
        "FM" => Some("FM"),
        _ => None,
    };
    let ch = if khz >= 5_250.0 && khz <= 5_450.0 {
        CH60.iter().find(|c| khz >= **c - 1.8 && khz <= **c + 1.4)
    } else {
        None
    };
    if let Some(ch) = ch {
        return Tune {
            freq: ((if m == Some("CW") { *ch } else { ch - 1.5 }) * 1000.0).round() as i64,
            mode: Some(if m == Some("CW") {
                "CW"
            } else if m == Some("PKTUSB") {
                "PKTUSB"
            } else {
                "USB"
            }),
        };
    }
    let up = mode.to_uppercase();
    if up == "FT8" || up == "FT4" {
        // the dial for this band whose 3 kHz passband holds the spot
        if let Some((_, d)) = dial_list(&up)
            .iter()
            .find(|(_, d)| khz * 1000.0 >= *d as f64 && khz * 1000.0 <= *d as f64 + 3_000.0)
        {
            return Tune {
                freq: *d,
                mode: Some("PKTUSB"),
            };
        }
    }
    Tune {
        freq: (khz * 1000.0).round() as i64,
        mode: m,
    }
}

/// Can this rig transmit on the band (ADIF style, 20M) in that mode? An unknown mode only checks the band.
pub fn rig_can_work(r: &Rig, band: &str, mode: &str) -> bool {
    if r.kind != "transceiver" {
        return false;
    }
    if !r.bands.iter().any(|b| b.eq_ignore_ascii_case(band)) {
        return false;
    }
    let fam = mode_family(mode);
    if fam.is_empty() {
        return true;
    }
    let has: Vec<String> = r
        .modes
        .iter()
        .map(|m| {
            let f = mode_family(m);
            if f.is_empty() {
                m.to_uppercase()
            } else {
                f.to_string()
            }
        })
        .collect();
    if fam == "DATA" {
        has.iter().any(|h| h == "DATA" || h == "SSB")
    } else {
        has.iter().any(|h| h == fam)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Antenna {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub bands: Vec<String>,
    pub status: String,
    pub notes: String,
}
pub async fn antennas() -> ApiResult<Vec<Antenna>> {
    get("/api/rigs/antennas").await
}
pub async fn create_antenna(b: &Value) -> ApiResult<Antenna> {
    post("/api/rigs/antennas", b).await
}
pub async fn update_antenna(id: i64, b: &Value) -> ApiResult<Antenna> {
    put(&format!("/api/rigs/antennas/{id}"), b).await
}
pub async fn remove_antenna(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/rigs/antennas/{id}")).await
}
/// "14.205", "14205" (kHz), "14205000" (Hz) and "14.205 MHz" as MHz; None when it is not a frequency.
pub fn parse_mhz(text: &str) -> Option<f64> {
    let mut t: String = text.split_whitespace().collect();
    // ASCII only: to_lowercase maps U+212A (Kelvin sign) to a 1-byte k, so the cut below would land inside the character
    let low = t.to_ascii_lowercase();
    for u in ["mhz", "khz", "hz"] {
        if low.ends_with(u) {
            t.truncate(t.len() - u.len());
            break;
        }
    }
    if t.is_empty()
        || !t
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return None;
    }
    let parts: Vec<String> = t.replace(',', ".").split('.').map(String::from).collect();
    let mut v: f64 = if parts.len() > 1 {
        format!("{}.{}", parts[0], parts[1..].join(""))
            .parse()
            .ok()?
    } else {
        parts[0].parse().ok()?
    };
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    if parts.len() == 1 && v >= 1_300_000.0 {
        v /= 1e6;
    } else if parts.len() == 1 && v >= 1_300.0 {
        v /= 1e3;
    }
    if !(0.1..1_300.0).contains(&v) {
        return None;
    }
    Some((v * 1e6).round() / 1e6)
}

/// Select one of the active rig's memory channels (by its label, like "A23"): its shift and tones come with it.
pub async fn tune_active_memory(channel: &str) -> ApiResult<RigState> {
    post("/api/rigs/active/memory", &json!({ "channel": channel })).await
}

pub async fn create(b: &Value) -> ApiResult<Rig> {
    post("/api/rigs", b).await
}
pub async fn update(id: i64, b: &Value) -> ApiResult<Rig> {
    put(&format!("/api/rigs/{id}"), b).await
}
pub async fn remove(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/rigs/{id}")).await
}
pub async fn activate(id: i64) -> ApiResult<Rig> {
    post_empty(&format!("/api/rigs/{id}/activate")).await
}
/// Power alone: the server holds it until a transmission ends; ask again when one outlasts the request (WSPR).
/// (web/src/api/rigs.ts setPower: up to 4 tries, only a 409 is asked again.)
pub async fn set_power(id: &str, power: f64) -> ApiResult<RigState> {
    let mut n = 1;
    loop {
        match set(id, &json!({ "power": power })).await {
            Ok(s) => return Ok(s),
            Err(e) if e.status == 409 && n < 4 => n += 1,
            Err(e) => return Err(e),
        }
    }
}
/// Every rig's live state keyed by id, from one stream (web/src/api/rigs.ts useAllRigStates).
pub fn use_all_rig_states() -> RwSignal<std::collections::HashMap<i64, RigState>> {
    let sig = RwSignal::new(std::collections::HashMap::<i64, RigState>::new());
    let off = stream::subscribe("/api/rigs/stream", move |d, down| {
        let mut all: std::collections::HashMap<i64, RigState> = d
            .and_then(|v| v.as_object().cloned())
            .map(|o| {
                o.into_iter()
                    .filter_map(|(k, v)| {
                        Some((k.parse().ok()?, serde_json::from_value::<RigState>(v).ok()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if down {
            for v in all.values_mut() {
                v.unreachable = true;
            }
        }
        sig.sset(all);
    });
    let off = SendWrapper::new(off);
    on_cleanup(move || (off.take())());
    sig
}
/// A rig the server can steer: control is rigctld and it has a rigctld address.
pub fn rig_controllable(r: &Rig) -> bool {
    r.control == "rigctld" && !r.rigctld.trim().is_empty()
}
/// dB over S9 -> "S7", "S9+20"
pub fn fmt_s(db: f64) -> String {
    if db > 0.0 {
        let t = (db / 10.0).round() * 10.0;
        format!("S9+{}", if t != 0.0 { t } else { db.round() })
    } else {
        // + 0.0: a rounded -0 prints as "0", as it does in React
        format!("S{}", (9.0 + db / 6.0).round().clamp(0.0, 9.0) + 0.0)
    }
}
/// Watts as typed ("9.1", "9,1", "50 W"); None when it is not a number.
pub fn parse_watts(text: &str) -> Option<f64> {
    let t = text.trim();
    let t = t.strip_suffix(['w', 'W']).map(str::trim_end).unwrap_or(t);
    let t = t.replacen(',', ".", 1);
    let ok = {
        let (a, b) = t
            .split_once('.')
            .map_or((t.as_str(), None), |(a, b)| (a, Some(b)));
        !a.is_empty()
            && a.chars().all(|c| c.is_ascii_digit())
            && b.map_or(true, |b| {
                !b.is_empty() && b.chars().all(|c| c.is_ascii_digit())
            })
    };
    if ok { t.parse().ok() } else { None }
}
