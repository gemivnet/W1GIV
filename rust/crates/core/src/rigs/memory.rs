//! A library entry's fields from a request (`memFields` of `src/features/rigs/index.ts`), and the US rules that refuse
//! one (`memoryProblem`, with the part of `src/rules60.ts` it uses).

use super::chirp::MAX_HZ;
use super::chirp::{CROSS_MODES, DTCS_CODES, DUPLEXES, POLARITIES, SKIPS, TONE_MODES, is_rx_only};
use super::{Refusal, bad, fixed, js_number, name_text, ns, num, text, truthy_f};
use crate::jsutil;
use crate::log::{js_string, js_truthy};
use crate::qso::band_of_mhz;
use crate::rules60::{RULE_60, check60, is_60m, span_of};
use serde_json::{Map, Value};

/// The stored fields of an entry, as columns of `rigs_memories`.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
    pub group: String,
    pub notes: String,
    pub ctone: Option<f64>,
    pub dtcs: Option<f64>,
    pub rx_dtcs: Option<f64>,
    pub dtcs_polarity: String,
    pub cross_mode: String,
    pub duplex: String,
    pub data_mode: bool,
    pub filter: Option<f64>,
    pub tstep: Option<f64>,
    pub skip: String,
    pub dv_code: Option<f64>,
    pub urcall: String,
    pub rpt1call: String,
    pub rpt2call: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub site: String,
}

/// Frequencies arrive in Hz; a number under 100000 is taken as MHz.
pub fn hz(v: Option<&Value>, what: &str) -> Result<f64, Refusal> {
    let n = match num(v)? {
        Some(n) if n > 0.0 => n,
        _ => return bad(format!("{what} is required")),
    };
    let f = jsutil::round(if n < 1e5 { n * 1e6 } else { n });
    let khz = || {
        bad(format!(
            "{what}: {} is outside 100 kHz to 10 GHz, or is in kHz: give MHz or Hz",
            ns(n)
        ))
    };
    if f > 1.4e9 && n < 1e5 && n > 1400.0 {
        return khz();
    }
    if (1e5..1e6).contains(&n) && band_of_mhz(n / 1e3).is_some() {
        return khz();
    }
    if !(1.0..=MAX_HZ).contains(&f) {
        return bad(format!(
            "{what}: {} is not a radio frequency (up to 300 GHz)",
            ns(n)
        ));
    }
    Ok(f)
}

/// A repeater offset as typed: under 100 is MHz, under 100000 kHz, else Hz.
pub fn offset_hz(v: f64) -> f64 {
    let a = v.abs();
    jsutil::round(if a < 100.0 {
        v * 1e6
    } else if a < 100_000.0 {
        v * 1e3
    } else {
        v
    })
}

/// One of the options, whatever its case unless `exact`; undefined and null are ''.
pub fn pick(v: Option<&Value>, opts: &[&str], what: &str, exact: bool) -> Result<String, Refusal> {
    let t = match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => jsutil::trim(&js_string(v)).to_string(),
    };
    let lower = t.to_lowercase();
    opts.iter()
        .find(|o| {
            if exact {
                **o == t
            } else {
                o.to_lowercase() == lower
            }
        })
        .map(|o| o.to_string())
        .ok_or_else(|| {
            let list: Vec<&str> = opts
                .iter()
                .map(|o| if o.is_empty() { "(none)" } else { o })
                .collect();
            Refusal::Bad(format!("{what} must be one of {}", list.join(", ")))
        })
}

fn ctcss_hz(v: Option<&Value>, what: &str) -> Result<Option<f64>, Refusal> {
    match num(v)? {
        None => Ok(None),
        Some(0.0) => Ok(None),
        Some(n) if (60.0..=260.0).contains(&n) => Ok(Some(jsutil::round(n * 10.0) / 10.0)),
        Some(n) => bad(format!(
            "{what} {} is not a CTCSS tone (67.0 to 254.1 Hz)",
            ns(n)
        )),
    }
}

fn dcs_code(v: Option<&Value>, what: &str) -> Result<Option<f64>, Refusal> {
    let v = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(v) => v,
    };
    let s = js_string(v);
    let mut t = jsutil::trim(&s);
    t = t.strip_prefix(['D', 'd']).unwrap_or(t);
    t = t.strip_suffix(['N', 'n', 'I', 'i']).unwrap_or(t);
    let ok = !t.is_empty() && t.len() <= 3 && t.bytes().all(|c| c.is_ascii_digit());
    let n = if ok { jsutil::number(t) } else { 0.0 };
    if !ok || !DTCS_CODES.contains(&(n as u32)) {
        return bad(format!(
            "{what} {s} is not a standard DCS code (023 to 754)"
        ));
    }
    Ok(Some(n))
}

/// `memFields(b, base)`. `base` is the entry being changed.
pub fn fields(b: &Map<String, Value>, base: Option<&Entry>) -> Result<Entry, Refusal> {
    let g = |k: &str| b.get(k);
    let has = |k: &str| b.contains_key(k);
    let base_text = |f: fn(&Entry) -> &String| base.map(|e| f(e).clone()).unwrap_or_default();
    let name = match g("name") {
        Some(v) => name_text(Some(v), 120)?,
        None => base_text(|e| &e.name),
    };
    if name.is_empty() {
        return bad("name is required");
    }
    let tone = match g("tone") {
        Some(v) => ctcss_hz(Some(v), "tone")?,
        None => base.and_then(|e| e.tone),
    };
    let mut tone_mode = match g("toneMode") {
        Some(v) => pick(Some(v), &TONE_MODES, "toneMode", false)?,
        None => base_text(|e| &e.tone_mode),
    };
    if tone.is_some_and(truthy_f) && tone_mode.is_empty() {
        tone_mode = "Tone".into();
    }
    let offset = match g("offset") {
        Some(v) => offset_hz(num(Some(v))?.unwrap_or(0.0)),
        None => base.map_or(0.0, |e| e.offset),
    };
    let freq = match (g("freq"), base) {
        (Some(v), _) => hz(Some(v), "freq")?,
        (None, Some(e)) => e.freq,
        (None, None) => hz(None, "freq")?,
    };
    let mut off = offset;
    if has("txFreq") && num(g("txFreq"))?.is_some() {
        off = hz(g("txFreq"), "txFreq")? - freq;
    }
    let mut duplex = match g("duplex") {
        Some(v) => pick(Some(v), &DUPLEXES, "duplex", true)?,
        None if has("offset") || has("txFreq") => String::new(),
        None => base_text(|e| &e.duplex),
    };
    if matches!(duplex.as_str(), "" | "+" | "-") {
        duplex = if off > 0.0 {
            "+"
        } else if off < 0.0 {
            "-"
        } else {
            ""
        }
        .into();
    }
    if (duplex == "+" && off < 0.0) || (duplex == "-" && off > 0.0) {
        off = -off;
    }
    // also what a row already holds: saving it again needs a frequency that can be read back
    if !(1.0..=MAX_HZ).contains(&freq) {
        return bad(format!(
            "freq: {} is not a radio frequency (up to 300 GHz)",
            ns(freq)
        ));
    }
    if off.is_nan() || off.abs() > MAX_HZ {
        return bad(format!(
            "offset: {} is not a radio frequency offset (up to 300 GHz)",
            ns(off)
        ));
    }
    if duplex == "split" && !truthy_f(off) {
        return bad("a split needs its transmit frequency (txFreq) or an offset");
    }
    let filter = match g("filter") {
        Some(v) => num(Some(v))?,
        None => base.and_then(|e| e.filter),
    };
    if filter.is_some_and(|f| ![1.0, 2.0, 3.0].contains(&f)) {
        return bad("filter must be 1, 2 or 3");
    }
    let tstep = match g("tstep") {
        Some(v) => num(Some(v))?,
        None => base.and_then(|e| e.tstep),
    };
    if tstep.is_some_and(|t| !(t > 0.0 && t <= 1000.0)) {
        return bad("tstep is in kHz, more than 0 and at most 1000");
    }
    let dv_code = match g("dvCode") {
        Some(v) => num(Some(v))?,
        None => base.and_then(|e| e.dv_code),
    };
    if dv_code.is_some_and(|d| !(d == d.trunc() && (0.0..=99.0).contains(&d))) {
        return bad("dvCode must be 0 to 99");
    }
    let dtcs = match g("dtcs") {
        Some(v) => dcs_code(Some(v), "dtcs")?,
        None => base.and_then(|e| e.dtcs),
    };
    let cross_mode = match g("crossMode") {
        Some(v) if js_truthy(v) => pick(Some(v), &CROSS_MODES, "crossMode", true)?,
        Some(_) => String::new(),
        None => base_text(|e| &e.cross_mode),
    };
    if tone_mode == "DTCS" && dtcs.is_none() {
        return bad("toneMode DTCS needs a dtcs code");
    }
    if tone_mode == "Cross" && cross_mode.is_empty() {
        return bad(format!(
            "toneMode Cross needs a crossMode ({})",
            CROSS_MODES.join(", ")
        ));
    }
    let group = match (g("category"), g("group")) {
        (Some(v), _) | (None, Some(v)) => text(Some(v), 60),
        _ => base_text(|e| &e.group),
    };
    let mut mode = match g("mode") {
        Some(v) => text(Some(v), 12),
        None => base.map_or_else(|| "FM".into(), |e| e.mode.clone()),
    }
    .to_uppercase();
    if mode.is_empty() {
        mode = "FM".into();
    }
    let kept = |k: &str, max: usize, f: fn(&Entry) -> &String| match g(k) {
        Some(v) => text(Some(v), max),
        None => base_text(f),
    };
    let notes = kept("notes", 2000, |e| &e.notes);
    let ctone = match g("ctone") {
        Some(v) => ctcss_hz(Some(v), "ctone")?,
        None => base.and_then(|e| e.ctone),
    };
    let rx_dtcs = match g("rxDtcs") {
        Some(v) => dcs_code(Some(v), "rxDtcs")?,
        None => base.and_then(|e| e.rx_dtcs),
    };
    let dtcs_polarity = match g("dtcsPolarity") {
        Some(v) if js_truthy(v) => pick(
            Some(&Value::String(js_string(v).to_uppercase())),
            &POLARITIES,
            "dtcsPolarity",
            false,
        )?,
        Some(_) => String::new(),
        None => base_text(|e| &e.dtcs_polarity),
    };
    let data_mode = match g("dataMode") {
        Some(v) => {
            *v == Value::Bool(true)
                || v.as_str() == Some("true")
                || (v.is_number() && js_number(v) == 1.0)
        }
        None => base.is_some_and(|e| e.data_mode),
    };
    let skip = match g("skip") {
        Some(v) => {
            let s = if v.is_null() {
                String::new()
            } else {
                js_string(v).to_uppercase()
            };
            pick(Some(&Value::String(s)), &SKIPS, "skip", false)?
        }
        None => base_text(|e| &e.skip),
    };
    let call = |k: &str, f: fn(&Entry) -> &String| match g(k) {
        Some(v) => text(Some(v), 8).to_uppercase(),
        None => base_text(f),
    };
    let urcall = call("urcall", |e| &e.urcall);
    let rpt1call = call("rpt1call", |e| &e.rpt1call);
    let rpt2call = call("rpt2call", |e| &e.rpt2call);
    let lat = match g("lat") {
        Some(v) => num(Some(v))?,
        None => base.and_then(|e| e.lat),
    };
    let lon = match g("lon") {
        Some(v) => num(Some(v))?,
        None => base.and_then(|e| e.lon),
    };
    if lat.is_some() != lon.is_some() {
        return bad("lat and lon go together: give both or neither");
    }
    if let (Some(a), Some(o)) = (lat, lon)
        && !(a.abs() <= 90.0 && o.abs() <= 180.0)
    {
        return bad("lat must be -90 to 90 and lon -180 to 180");
    }
    let site = kept("site", 120, |e| &e.site);
    let m = Entry {
        name,
        freq,
        mode,
        offset: if duplex == "off" && !truthy_f(off) {
            0.0
        } else {
            off
        },
        tone: if tone_mode == "DTCS" && !tone.is_some_and(truthy_f) {
            None
        } else {
            tone
        },
        tone_mode,
        group,
        notes,
        ctone,
        dtcs,
        rx_dtcs,
        dtcs_polarity,
        cross_mode,
        duplex,
        data_mode,
        filter,
        tstep,
        skip,
        dv_code,
        urcall,
        rpt1call,
        rpt2call,
        lat,
        lon,
        site,
    };
    if let Some(why) = problem(m.freq, &m.mode, m.offset, &m.notes, &m.duplex) {
        return bad(why);
    }
    Ok(m)
}

/// Why a memory channel would put the radio somewhere it must not transmit, or None.
pub fn problem(freq: f64, mode: &str, offset: f64, notes: &str, duplex: &str) -> Option<String> {
    band_of_mhz(freq / 1e6)?;
    if is_rx_only(notes, duplex) {
        return None;
    }
    let tx = freq + offset;
    if truthy_f(offset) && band_of_mhz(tx / 1e6).is_none() {
        return Some(format!(
            "the transmit frequency {} MHz (with the {} MHz offset) is outside the amateur bands",
            fixed(tx / 1e6, 4),
            fixed(offset / 1e6, 3)
        ));
    }
    if is_60m(freq) || is_60m(tx) {
        let mode = mode.to_uppercase();
        return match span_of(tx, &mode) {
            Some((lo, hi)) => check60(lo, hi, &mode, None, 0.0),
            None => Some(format!("{mode} is not allowed on 60 m ({RULE_60}).")),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of(v: Value) -> Result<Entry, Refusal> {
        fields(v.as_object().unwrap(), None)
    }

    #[test]
    fn mhz_khz_and_splits() {
        let e = of(json!({"name": "R", "freq": 146.94, "offset": -0.6, "tone": 100})).unwrap();
        assert_eq!(
            (e.freq, e.offset, e.duplex.as_str()),
            (146_940_000.0, -600_000.0, "-")
        );
        assert_eq!(e.tone_mode, "Tone");
        assert!(of(json!({"name": "R", "freq": 7074})).is_err());
        assert!(of(json!({"name": "R", "freq": 5.357, "mode": "FM"})).is_err());
        assert!(of(json!({"name": "R", "freq": 5.405, "mode": "USB"})).is_err());
        assert!(of(json!({"name": "R", "freq": 5.3535, "mode": "USB"})).is_ok());
    }
}
