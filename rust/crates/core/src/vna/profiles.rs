//! How each antenna is measured (`src/features/vna/profiles.ts`): its sweeps, the bands judged, the coax, the reference
//! impedance, the generic templates, and the checking of a profile from untrusted JSON.

use super::js::{self, J, get, nums, obj};
use super::{R, Stop, inherited_key};
use crate::jsutil;
use serde_json::{Value, json};

pub const MHZ: f64 = 1e6;
/// NanoVNA-H4 range (DiSlord firmware).
pub const F_MIN: f64 = 10e3;
pub const F_MAX: f64 = 1500e6;

/// US (FCC) amateur band edges, plus broadcast TV and ADS-B for receive antennas. MHz.
#[rustfmt::skip]
pub const BANDS: [(&str, f64, f64); 20] = [
    ("160m", 1.8, 2.0), ("80m", 3.5, 4.0), ("60m", 5.3305, 5.4065), ("40m", 7.0, 7.3), ("30m", 10.1, 10.15), ("20m", 14.0, 14.35),
    ("17m", 18.068, 18.168), ("15m", 21.0, 21.45), ("12m", 24.89, 24.99), ("10m", 28.0, 29.7), ("6m", 50.0, 54.0),
    ("2m", 144.0, 148.0), ("1.25m", 222.0, 225.0), ("70cm", 420.0, 450.0), ("33cm", 902.0, 928.0), ("23cm", 1240.0, 1300.0),
    ("ADS-B", 1087.0, 1093.0), ("TV VHF-lo", 54.0, 88.0), ("TV VHF-hi", 174.0, 216.0), ("TV UHF", 470.0, 608.0),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    pub name: String,
    pub lo: f64,
    pub hi: f64,
}

pub fn band(name: &str) -> Option<Band> {
    BANDS.iter().find(|b| b.0 == name).map(|b| Band {
        name: name.to_string(),
        lo: b.1 * MHZ,
        hi: b.2 * MHZ,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct SweepSpec {
    pub name: String,
    pub start: f64,
    pub stop: f64,
    pub points: f64,
    pub analyze: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoaxRun {
    pub kind: String,
    pub length_ft: Option<f64>,
    pub vf: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    pub gamma_watch: f64,
    pub gamma_change: f64,
    pub dip_shift_pct: f64,
    pub dtf_new_db: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub kind: String,
    pub bands: Vec<String>,
    pub sweeps: Vec<SweepSpec>,
    pub band_points: f64,
    pub band_margin: f64,
    pub average: f64,
    pub dtf_sweep: Option<String>,
    pub markers: Vec<f64>,
    pub z0: f64,
    pub coax: CoaxRun,
    pub location: String,
    pub connect: String,
    pub thresholds: Thresholds,
}

/// One sweep a measurement runs, in Hz.
#[derive(Debug, Clone, PartialEq)]
pub struct Sweep {
    pub name: String,
    pub start: f64,
    pub stop: f64,
    pub points: f64,
    pub bands: Vec<Band>,
}

const KINDS: [&str; 3] = ["resonant", "multiband", "broadband"];

pub const TEMPLATE_NAMES: [&str; 5] = ["hfWire", "hfResonant", "vhfUhf", "receive", "tv"];

/// A template: its label and the profile as `profiles.ts` writes it.
pub fn template(key: &str) -> Option<(&'static str, Value)> {
    let base = |mut v: Value| {
        let o = v.as_object_mut().expect("a template is an object");
        for (k, d) in [
            ("bandPoints", json!(101)),
            ("bandMargin", json!(0.5)),
            ("average", json!(1)),
            ("markers", json!([])),
            ("z0", json!(50)),
            ("location", json!("shack")),
            (
                "thresholds",
                json!({ "gammaWatch": 0.05, "gammaChange": 0.1, "dipShiftPct": 2, "dtfNewDb": 6 }),
            ),
        ] {
            o.entry(k).or_insert(d);
        }
        v
    };
    let wire = |name: &str| {
        format!(
            "Disconnect the coax from {name}, touch its centre pin to the shield to bleed off static, then connect it to PORT 1 (S11)."
        )
    };
    let hf_sweeps = json!([{ "name": "wide", "start": 1.8, "stop": 55, "points": 801 }, { "name": "coax", "start": 50, "stop": 900, "points": 851 }]);
    let rg8x = json!({ "type": "RG-8X", "lengthFt": null, "vf": 0.8 });
    let (label, v) = match key {
        "hfWire" => (
            "HF wire, tuner-fed (G5RV, doublet, random wire)",
            json!({
                "kind": "multiband", "bands": ["80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m"], "average": 3,
                "sweeps": hf_sweeps, "dtfSweep": "coax", "coax": rg8x, "connect": wire("the radio or tuner"),
            }),
        ),
        "hfResonant" => (
            "HF resonant (dipole, vertical, trap or parallel dipole)",
            json!({
                "kind": "resonant", "bands": ["80m", "40m", "20m", "10m"], "average": 3,
                "sweeps": hf_sweeps, "dtfSweep": "coax", "coax": rg8x, "connect": wire("the radio"),
            }),
        ),
        "vhfUhf" => (
            "VHF/UHF resonant (2 m / 70 cm)",
            json!({
                "kind": "resonant", "bands": ["2m", "70cm"], "bandMargin": 1, "markers": [146.52, 446.0],
                "sweeps": [{ "name": "wide", "start": 50, "stop": 900, "points": 851 }], "dtfSweep": "wide", "coax": rg8x,
                "connect": "Disconnect the coax from the radio and connect it to PORT 1 (S11).",
            }),
        ),
        "receive" => (
            "Receive antenna (ADS-B, scanner)",
            json!({
                "kind": "resonant", "bands": [], "average": 2, "markers": [1090],
                "sweeps": [{ "name": "wide", "start": 50, "stop": 1500, "points": 1451 }, { "name": "ADS-B zoom", "start": 900, "stop": 1200, "points": 401, "analyze": ["ADS-B"] }],
                "dtfSweep": "wide", "coax": { "type": "LMR-240", "lengthFt": null, "vf": 0.84 },
                "connect": "Unplug the coax from the receiver and connect it to PORT 1 (S11). Never connect the NanoVNA to a line carrying bias-tee DC.",
            }),
        ),
        "tv" => (
            "TV antenna (75 ohm)",
            json!({
                "kind": "broadband", "bands": [], "average": 2, "z0": 75, "location": "ground block",
                "sweeps": [
                    { "name": "wide", "start": 50, "stop": 900, "points": 851 },
                    { "name": "VHF-lo ch2-6", "start": 54, "stop": 88, "points": 137, "analyze": ["TV VHF-lo"] },
                    { "name": "VHF-hi ch7-13", "start": 174, "stop": 216, "points": 169, "analyze": ["TV VHF-hi"] },
                    { "name": "UHF ch14-36", "start": 470, "stop": 700, "points": 461, "analyze": ["TV UHF"] },
                ],
                "dtfSweep": "wide", "coax": { "type": "RG-6", "lengthFt": null, "vf": 0.85 },
                "connect": "Connect the RG6 from the antenna side of the ground block to PORT 1 (S11) with an F-to-SMA adapter.",
            }),
        ),
        _ => return None,
    };
    Some((label, base(v)))
}

/// The HF wire template as a profile: what a new or unprofiled antenna is judged by.
pub fn hf_wire() -> Profile {
    let (_, v) = template("hfWire").expect("a template");
    // every field is in the template, so the fallback only has to be there
    let blank = Profile {
        kind: "multiband".into(),
        bands: vec![],
        sweeps: vec![],
        band_points: 101.0,
        band_margin: 0.5,
        average: 1.0,
        dtf_sweep: None,
        markers: vec![],
        z0: 50.0,
        coax: CoaxRun {
            kind: String::new(),
            length_ft: None,
            vf: 0.8,
        },
        location: String::new(),
        connect: String::new(),
        thresholds: Thresholds {
            gamma_watch: 0.05,
            gamma_change: 0.1,
            dip_shift_pct: 2.0,
            dtf_new_db: 6.0,
        },
    };
    normalize(&v, &blank).expect("the template is a valid profile")
}

fn refused<T>(m: String) -> R<T> {
    Err(Stop::Refused(m))
}

fn array(v: Option<&Value>) -> Option<&Vec<Value>> {
    v.and_then(Value::as_array)
}

fn band_names(a: &[Value]) -> R<Vec<String>> {
    a.iter()
        .map(|x| {
            let s = js::string(Some(x))?;
            if inherited_key(&s) {
                return Err(Stop::Unsupported);
            }
            Ok(s)
        })
        .collect()
}

/// A profile from untrusted JSON, filled from the fallback for anything missing, and checked.
pub fn normalize(raw: &Value, fallback: &Profile) -> R<Profile> {
    let o = raw;
    let num = |v: Option<&Value>, d: f64, lo: f64, hi: f64| -> R<f64> {
        let n = js::number(v)?;
        let empty = matches!(v, Some(Value::Null)) || v.and_then(Value::as_str) == Some("");
        Ok(if n.is_finite() && !empty {
            js::min(hi, js::max(lo, n))
        } else {
            d
        })
    };
    let kind = get(o, "kind")
        .and_then(Value::as_str)
        .filter(|k| KINDS.contains(k))
        .map(String::from)
        .unwrap_or_else(|| fallback.kind.clone());
    let bands = match array(get(o, "bands")) {
        Some(a) => band_names(a)?,
        None => fallback.bands.clone(),
    };
    for b in &bands {
        if band(b).is_none() {
            return refused(format!("unknown band {b}"));
        }
    }
    let spec_values: Vec<Value> = match array(get(o, "sweeps")) {
        Some(a) => a.clone(),
        None => fallback.sweeps.iter().map(spec_value).collect(),
    };
    let mut sweeps = vec![];
    for x in &spec_values {
        let name = js::string_or(get(x, "name"), "")?;
        let name = js::cut(jsutil::trim(&name), 40)?;
        let mut sw = SweepSpec {
            name,
            start: js::number(get(x, "start"))?,
            stop: js::number(get(x, "stop"))?,
            points: jsutil::round(js::number(get(x, "points"))?),
            analyze: None,
        };
        if let Some(a) = array(get(x, "analyze"))
            && !a.is_empty()
        {
            sw.analyze = Some(band_names(a)?);
        }
        if sw.name.is_empty() {
            return refused("every sweep needs a name".into());
        }
        if inherited_key(&sw.name) {
            return Err(Stop::Unsupported);
        }
        if !(sw.start * MHZ >= F_MIN && sw.start < sw.stop && sw.stop * MHZ <= F_MAX) {
            return refused(format!(
                "sweep {}: need 0.01 <= start < stop <= 1500 MHz",
                sw.name
            ));
        }
        if !(sw.points >= 11.0 && sw.points <= 3201.0) {
            return refused(format!("sweep {}: 11 to 3201 points", sw.name));
        }
        for b in sw.analyze.iter().flatten() {
            if band(b).is_none() {
                return refused(format!("sweep {}: unknown band {b}", sw.name));
            }
        }
        sweeps.push(sw);
    }
    let names: Vec<&String> = sweeps.iter().map(|s| &s.name).chain(bands.iter()).collect();
    if names.iter().collect::<std::collections::HashSet<_>>().len() != names.len() {
        return refused("two sweeps have the same name".into());
    }
    let dtf_sweep = match get(o, "dtfSweep") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => fallback.dtf_sweep.clone(),
    };
    if let Some(d) = dtf_sweep.as_deref().filter(|d| !d.is_empty())
        && !sweeps.iter().any(|s| s.name == d)
    {
        return refused(format!(
            "distance-to-fault sweep {d} is not one of the sweeps"
        ));
    }
    let none = Value::Null;
    let cx = get(o, "coax").unwrap_or(&none);
    let th = get(o, "thresholds").unwrap_or(&none);
    let markers = match array(get(o, "markers")) {
        Some(a) => a
            .iter()
            .map(|v| js::number(Some(v)))
            .collect::<R<Vec<f64>>>()?,
        None => fallback.markers.clone(),
    }
    .into_iter()
    .filter(|m| m * MHZ >= F_MIN && m * MHZ <= F_MAX)
    .collect();
    let band_points = jsutil::round(num(
        get(o, "bandPoints"),
        fallback.band_points,
        11.0,
        401.0,
    )?);
    let band_margin = num(get(o, "bandMargin"), fallback.band_margin, 0.0, 5.0)?;
    let average = jsutil::round(num(get(o, "average"), fallback.average, 1.0, 7.0)?);
    let z0 = num(get(o, "z0"), fallback.z0, 1.0, 600.0)?;
    let coax = CoaxRun {
        kind: match get(cx, "type").and_then(Value::as_str) {
            Some(t) => js::cut(t, 20)?,
            None => fallback.coax.kind.clone(),
        },
        length_ft: match get(cx, "lengthFt") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            None => fallback.coax.length_ft,
            v => Some(num(v, 0.0, 0.0, 2000.0)?),
        },
        vf: num(get(cx, "vf"), fallback.coax.vf, 0.3, 1.0)?,
    };
    if inherited_key(&coax.kind) {
        return Err(Stop::Unsupported);
    }
    let location = match get(o, "location").and_then(Value::as_str) {
        Some(l) if !jsutil::trim(l).is_empty() => js::cut(&jsutil::trim(l).to_lowercase(), 30)?,
        _ => fallback.location.clone(),
    };
    let connect = match get(o, "connect").and_then(Value::as_str) {
        Some(c) => js::cut(c, 400)?,
        None => fallback.connect.clone(),
    };
    let t = &fallback.thresholds;
    let thresholds = Thresholds {
        gamma_watch: num(get(th, "gammaWatch"), t.gamma_watch, 0.001, 1.0)?,
        gamma_change: num(get(th, "gammaChange"), t.gamma_change, 0.001, 1.0)?,
        dip_shift_pct: num(get(th, "dipShiftPct"), t.dip_shift_pct, 0.1, 50.0)?,
        dtf_new_db: num(get(th, "dtfNewDb"), t.dtf_new_db, 0.5, 40.0)?,
    };
    Ok(Profile {
        kind,
        bands,
        sweeps,
        band_points,
        band_margin,
        average,
        dtf_sweep,
        markers,
        z0,
        coax,
        location,
        connect,
        thresholds,
    })
}

fn spec_value(s: &SweepSpec) -> Value {
    let mut v = json!({ "name": s.name, "start": s.start, "stop": s.stop, "points": s.points });
    if let Some(a) = &s.analyze {
        v["analyze"] = json!(a);
    }
    v
}

impl Profile {
    pub fn coax_json(&self) -> J {
        obj([
            ("type", J::from(self.coax.kind.as_str())),
            ("lengthFt", J::from(self.coax.length_ft)),
            ("vf", J::Num(self.coax.vf)),
        ])
    }

    /// As `JSON.stringify` writes a normalized profile.
    pub fn json(&self) -> J {
        let strings = |v: &[String]| J::Arr(v.iter().map(|s| J::from(s.as_str())).collect());
        let sweeps = self
            .sweeps
            .iter()
            .map(|s| {
                let mut m = vec![
                    ("name".to_string(), J::from(s.name.as_str())),
                    ("start".to_string(), J::Num(s.start)),
                    ("stop".to_string(), J::Num(s.stop)),
                    ("points".to_string(), J::Num(s.points)),
                ];
                if let Some(a) = &s.analyze {
                    m.push(("analyze".to_string(), strings(a)));
                }
                J::Obj(m)
            })
            .collect();
        obj([
            ("kind", J::from(self.kind.as_str())),
            ("bands", strings(&self.bands)),
            ("sweeps", J::Arr(sweeps)),
            ("markers", nums(self.markers.iter().copied())),
            ("bandPoints", J::Num(self.band_points)),
            ("bandMargin", J::Num(self.band_margin)),
            ("average", J::Num(self.average)),
            ("dtfSweep", J::from(self.dtf_sweep.as_deref())),
            ("z0", J::Num(self.z0)),
            ("coax", self.coax_json()),
            ("location", J::from(self.location.as_str())),
            ("connect", J::from(self.connect.as_str())),
            (
                "thresholds",
                obj([
                    ("gammaWatch", J::Num(self.thresholds.gamma_watch)),
                    ("gammaChange", J::Num(self.thresholds.gamma_change)),
                    ("dipShiftPct", J::Num(self.thresholds.dip_shift_pct)),
                    ("dtfNewDb", J::Num(self.thresholds.dtf_new_db)),
                ]),
            ),
        ])
    }

    /// Every sweep a measurement runs: the profile's own, then one zoom per band.
    pub fn sweeps_of(&self) -> Vec<Sweep> {
        let mut out: Vec<Sweep> = self
            .sweeps
            .iter()
            .map(|s| Sweep {
                name: s.name.clone(),
                start: s.start * MHZ,
                stop: s.stop * MHZ,
                points: s.points,
                bands: s.analyze.iter().flatten().filter_map(|n| band(n)).collect(),
            })
            .collect();
        for name in &self.bands {
            let Some(b) = band(name) else { continue };
            let m = js::max((b.hi - b.lo) * self.band_margin, 50e3);
            out.push(Sweep {
                name: name.clone(),
                start: js::max(F_MIN, jsutil::round((b.lo - m) / 1e3) * 1e3),
                stop: js::min(F_MAX, jsutil::round((b.hi + m) / 1e3) * 1e3),
                points: self.band_points,
                bands: vec![b],
            });
        }
        out
    }

    /// Bands a profile judges, wherever they come from.
    pub fn bands_of(&self) -> Vec<Band> {
        self.sweeps_of().into_iter().flat_map(|s| s.bands).collect()
    }
}

/// Calibration is stored per frequency grid.
pub fn grid_key(start: f64, stop: f64, points: f64) -> String {
    format!(
        "{}-{}-{}",
        jsutil::number_to_string(jsutil::round(start)),
        jsutil::number_to_string(jsutil::round(stop)),
        jsutil::number_to_string(points)
    )
}
