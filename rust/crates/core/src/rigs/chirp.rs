//! CHIRP CSV in and out (`src/features/rigs/chirp.ts`).

use super::{MAX_SAFE, cut, fixed, ns, truthy_f};
use crate::jsutil;
use crate::qso::band_of_mhz;

/// The highest frequency kept, Hz: the radio spectrum ends here, and the contest log takes no higher either.
pub const MAX_HZ: f64 = 300e9;

pub const RX_ONLY_NOTE: &str = "RX only (CHIRP Duplex off)";
const TONE_NOTE: &str = "CHIRP tone mode ";

pub fn is_rx_only(notes: &str, duplex: &str) -> bool {
    duplex == "off" || notes.starts_with(RX_ONLY_NOTE)
}

/// The CHIRP tone mode named in the notes: `notes.match(/CHIRP tone mode ([^;]+)/)?.[1]?.trim()`.
pub fn chirp_tone_note(notes: &str) -> Option<String> {
    let mut at = 0;
    while let Some(i) = notes[at..].find(TONE_NOTE) {
        let rest = &notes[at + i + TONE_NOTE.len()..];
        let m = rest.split(';').next().unwrap_or("");
        if !m.is_empty() {
            return Some(jsutil::trim(m).to_string());
        }
        at += i + 1;
    }
    None
}

/// In a US amateur band (8 m, 5 m and 4 m are not).
fn in_band(hz: f64) -> bool {
    band_of_mhz(hz / 1e6).is_some_and(|b| !matches!(b, "8M" | "5M" | "4M"))
}

/// The operator may not transmit on this channel.
pub fn no_transmit(freq: f64, offset: f64, notes: &str, duplex: &str) -> bool {
    is_rx_only(notes, duplex) || !in_band(freq) || (offset != 0.0 && !in_band(freq + offset))
}

pub const TONE_MODES: [&str; 5] = ["", "Tone", "TSQL", "DTCS", "Cross"];
pub const DUPLEXES: [&str; 5] = ["", "+", "-", "split", "off"];
pub const POLARITIES: [&str; 4] = ["NN", "NR", "RN", "RR"];
pub const CROSS_MODES: [&str; 7] = [
    "Tone->Tone",
    "Tone->DTCS",
    "DTCS->Tone",
    "->Tone",
    "->DTCS",
    "DTCS->",
    "DTCS->DTCS",
];
pub const SKIPS: [&str; 3] = ["", "S", "P"];
pub const DTCS_CODES: [u32; 104] = [
    23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74, 114, 115, 116, 122, 125, 131,
    132, 134, 143, 145, 152, 155, 156, 162, 165, 172, 174, 205, 212, 223, 225, 226, 243, 244, 245,
    246, 251, 252, 255, 261, 263, 265, 266, 271, 274, 306, 311, 315, 325, 331, 332, 343, 346, 351,
    356, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464, 465, 466,
    503, 506, 516, 523, 526, 532, 546, 565, 606, 612, 624, 627, 631, 632, 654, 662, 664, 703, 712,
    723, 731, 732, 734, 743, 754,
];

/// A row of a CHIRP CSV.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
    pub ctone: Option<f64>,
    pub group: String,
    pub notes: String,
    pub dtcs: Option<f64>,
    pub rx_dtcs: Option<f64>,
    pub dtcs_polarity: String,
    pub cross_mode: String,
    pub duplex: String,
    pub tstep: Option<f64>,
    pub skip: String,
    pub dv_code: Option<f64>,
    pub urcall: String,
    pub rpt1call: String,
    pub rpt2call: String,
    pub location: Option<f64>,
    pub power: Option<String>,
}

impl Row {
    /// A number in it is one this port does not carry: infinite, or an integer too large for node:sqlite to read.
    pub fn odd_numbers(&self) -> bool {
        let big = |n: f64| n.is_infinite() || (n == n.trunc() && n.abs() > MAX_SAFE);
        big(self.freq)
            || big(self.offset)
            || [self.tone, self.ctone, self.tstep, self.location]
                .into_iter()
                .flatten()
                .any(big)
    }
}

/// One CSV line, honouring double quotes.
pub fn csv_split(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut q = false;
    let mut it = line.chars().peekable();
    while let Some(ch) = it.next() {
        if q {
            if ch == '"' && it.peek() == Some(&'"') {
                cur.push('"');
                it.next();
            } else if ch == '"' {
                q = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            q = true;
        } else if ch == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out.iter().map(|c| jsutil::trim(c).to_string()).collect()
}

fn mhz(s: &str) -> f64 {
    jsutil::round(jsutil::number(s) * 1e6)
}

fn formula_start(c: u8) -> bool {
    matches!(c, b'\'' | b'=' | b'+' | b'-' | b'@')
}

fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() > 1 && b[0] == b'\'' && formula_start(b[1]) {
        s[1..].to_string()
    } else {
        s.to_string()
    }
}

fn digits(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_digit())
}

/// `parseChirp(text, rejected)`.
pub fn parse(text: &str, rejected: &mut Vec<String>) -> Vec<Row> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !jsutil::trim(l).is_empty())
        .collect();
    if lines.len() < 2 {
        return vec![];
    }
    let head: Vec<String> = csv_split(lines[0])
        .iter()
        .map(|h| h.to_lowercase())
        .collect();
    if !head.iter().any(|h| h == "frequency") {
        return vec![];
    }
    let mut out = vec![];
    for line in &lines[1..] {
        let row = csv_split(line);
        let col = |name: &str| -> &str {
            head.iter()
                .position(|h| h == name)
                .and_then(|i| row.get(i))
                .map_or("", String::as_str)
        };
        let freq = mhz(col("frequency"));
        if freq.is_nan() || freq <= 0.0 {
            continue;
        }
        let dup = col("duplex");
        let off = mhz(match col("offset") {
            "" => "0",
            x => x,
        });
        let offset = match dup {
            "+" => off,
            "-" => -off,
            "split" if off > 0.0 => off - freq,
            _ => 0.0,
        };
        let mut name = unquote(col("name"));
        if name.is_empty() {
            name = fixed(freq / 1e6, 3);
        }
        if freq > MAX_HZ {
            rejected.push(format!(
                "{name}: its frequency is not a radio frequency (up to 300 GHz)"
            ));
            continue;
        }
        // only a row that uses its offset: CHIRP writes something in the column of a simplex one too
        if matches!(dup, "+" | "-" | "split") && (off.is_nan() || off.abs() > MAX_HZ) {
            rejected.push(format!("{name}: its offset is not a frequency in MHz"));
            continue;
        }
        if dup == "split" && off > 0.0 && !in_band(off) {
            rejected.push(format!(
                "{name}: its split TX frequency {} MHz is outside the amateur bands",
                fixed(off / 1e6, 4)
            ));
            continue;
        }
        let tone_col = col("tone");
        let tone_mode = if TONE_MODES.contains(&tone_col) {
            tone_col
        } else {
            ""
        };
        let rt = jsutil::number(col("rtonefreq"));
        let ct = jsutil::number(col("ctonefreq"));
        let pos = |n: f64| (n > 0.0).then_some(n);
        let tone = match tone_mode {
            "TSQL" => pos(ct).or_else(|| pos(rt)),
            "Tone" | "Cross" => pos(rt),
            _ => None,
        };
        let ctone = if tone_mode == "Cross" { pos(ct) } else { None };
        let code = |v: &str| {
            digits(v, 3)
                .then(|| jsutil::number(v))
                .filter(|n| DTCS_CODES.contains(&(*n as u32)))
        };
        let cross = col("crossmode");
        let uses_dcs = tone_mode == "DTCS" || (tone_mode == "Cross" && cross.contains("DTCS"));
        let raw_mode = match col("mode") {
            "" => "FM".to_string(),
            m => m.to_uppercase(),
        };
        let mode = if raw_mode == "DN" {
            "C4FM".to_string()
        } else {
            raw_mode
        };
        let loc = col("location");
        let location = digits(loc, usize::MAX).then(|| jsutil::number(loc));
        let step = jsutil::number(col("tstep"));
        let dv = col("dvcode");
        let pol = col("dtcspolarity").to_uppercase();
        let skip = col("skip").to_uppercase();
        let power = col("power");
        let call = |k: &str| cut(&col(k).to_uppercase(), 8);
        out.push(Row {
            name,
            freq,
            mode,
            offset,
            tone_mode: tone_mode.to_string(),
            tone,
            ctone,
            group: if truthy_f(offset) {
                "Repeaters"
            } else {
                "Simplex"
            }
            .to_string(),
            notes: unquote(col("comment")),
            dtcs: if uses_dcs {
                code(col("dtcscode"))
            } else {
                None
            },
            rx_dtcs: if uses_dcs {
                code(col("rxdtcscode"))
            } else {
                None
            },
            dtcs_polarity: if uses_dcs && POLARITIES.contains(&pol.as_str()) {
                pol.clone()
            } else {
                String::new()
            },
            cross_mode: if tone_mode == "Cross" && CROSS_MODES.contains(&cross) {
                cross.to_string()
            } else {
                String::new()
            },
            duplex: if dup == "off" {
                "off"
            } else if dup == "split" && off > 0.0 {
                "split"
            } else if offset > 0.0 {
                "+"
            } else if offset < 0.0 {
                "-"
            } else {
                ""
            }
            .to_string(),
            tstep: (step > 0.0).then_some(step),
            skip: if SKIPS.contains(&skip.as_str()) {
                skip.clone()
            } else {
                String::new()
            },
            dv_code: digits(dv, 2).then(|| jsutil::number(dv)),
            urcall: call("urcall"),
            rpt1call: call("rpt1call"),
            rpt2call: call("rpt2call"),
            location,
            power: (!power.is_empty()).then(|| power.to_string()),
        });
    }
    out
}

/// What one line of a written CSV holds.
#[derive(Debug, Clone, Default)]
pub struct Out {
    pub location: f64,
    pub name: String,
    pub freq: f64,
    pub mode: String,
    pub offset: f64,
    pub tone_mode: String,
    pub tone: Option<f64>,
    pub ctone: Option<f64>,
    pub notes: String,
    pub dtcs: Option<f64>,
    pub rx_dtcs: Option<f64>,
    pub dtcs_polarity: String,
    pub cross_mode: String,
    pub duplex: String,
    pub tstep: Option<f64>,
    pub skip: String,
    pub dv_code: Option<f64>,
    pub urcall: String,
    pub rpt1call: String,
    pub rpt2call: String,
    pub rx_only: bool,
    /// The radio's channel holds no tone or DCS for it: none is written, not even one an old entry's notes name.
    pub no_tone: bool,
    pub power: Option<String>,
}

const HEAD: &str = "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE";

/// A CSV cell; one a spreadsheet would run as a formula starts with an apostrophe.
fn q(t: &str) -> String {
    let s = if t
        .bytes()
        .next()
        .is_some_and(|c| formula_start(c) || c == b'\t' || c == b'\r')
    {
        format!("'{t}")
    } else {
        t.to_string()
    };
    if s.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

fn dcs3(n: Option<f64>) -> String {
    let s = ns(n.unwrap_or(23.0));
    format!("{}{s}", "0".repeat(3usize.saturating_sub(s.len())))
}

/// `"DTCS 432 NN"` as older entries kept it in their notes: `/^DTCS (\d{3}) ?([NR]{2})?$/`.
fn legacy_dcs(note: &str) -> Option<(String, Option<String>)> {
    let rest = note.strip_prefix("DTCS ")?;
    let code = rest.get(..3).filter(|c| digits(c, 3))?;
    let tail = &rest[3..];
    let tail = tail.strip_prefix(' ').unwrap_or(tail);
    if tail.is_empty() {
        Some((code.into(), None))
    } else if tail.len() == 2 && tail.bytes().all(|c| c == b'N' || c == b'R') {
        Some((code.into(), Some(tail.into())))
    } else {
        None
    }
}

/// `writeChirp(rows, watts)`.
pub fn write(rows: &[Out], watts: Option<f64>) -> String {
    let mut lines = vec![HEAD.to_string()];
    let dflt = match watts.filter(|w| *w > 0.0) {
        Some(w) => format!("{}W", ns(jsutil::number(&fixed(w, 1)))),
        None => "50W".into(),
    };
    for r in rows {
        let off = r.rx_only || no_transmit(r.freq, r.offset, &r.notes, &r.duplex);
        let split = !off && r.duplex == "split" && r.offset != 0.0;
        let duplex = if off {
            "off"
        } else if split {
            "split"
        } else if r.offset > 0.0 {
            "+"
        } else if r.offset < 0.0 {
            "-"
        } else {
            ""
        };
        let off_col = if off {
            0.0
        } else if split {
            (r.freq + r.offset) / 1e6
        } else {
            r.offset.abs() / 1e6
        };
        let legacy = if r.tone_mode.is_empty() && !r.no_tone {
            chirp_tone_note(&r.notes).and_then(|n| legacy_dcs(&n))
        } else {
            None
        };
        let tone = if legacy.is_some() {
            "DTCS"
        } else if r.tone_mode == "DTCS"
            || r.tone_mode == "Cross"
            || (r.tone.is_some_and(truthy_f) && !r.tone_mode.is_empty())
        {
            r.tone_mode.as_str()
        } else {
            ""
        };
        let rt = fixed(r.tone.unwrap_or(88.5), 1);
        let ct = fixed(r.ctone.or(r.tone).unwrap_or(88.5), 1);
        let code = legacy
            .as_ref()
            .map_or_else(|| dcs3(r.dtcs), |l| l.0.clone());
        let pol = legacy
            .as_ref()
            .and_then(|l| l.1.clone())
            .unwrap_or_else(|| {
                if r.dtcs_polarity.is_empty() {
                    "NN".into()
                } else {
                    r.dtcs_polarity.clone()
                }
            });
        let rx_code = legacy
            .as_ref()
            .map_or_else(|| dcs3(r.rx_dtcs.or(r.dtcs)), |l| l.0.clone());
        let upper = r.mode.to_uppercase();
        let mode = match upper.as_str() {
            "DSTAR" | "D-STAR" => "DV",
            "C4FM" | "YSF" => "DN",
            "NXDN" => "DIG",
            _ => r.mode.as_str(),
        };
        let cross = if r.cross_mode.is_empty() {
            "Tone->Tone"
        } else {
            r.cross_mode.as_str()
        };
        let power = r
            .power
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or(&dflt);
        lines.push(
            [
                ns(r.location),
                q(&r.name),
                fixed(r.freq / 1e6, 6),
                duplex.to_string(),
                fixed(off_col, 6),
                tone.to_string(),
                rt,
                ct,
                code,
                pol,
                rx_code,
                cross.to_string(),
                mode.to_string(),
                fixed(r.tstep.unwrap_or(5.0), 2),
                r.skip.clone(),
                q(power),
                q(&r.notes),
                q(&r.urcall),
                q(&r.rpt1call),
                q(&r.rpt2call),
                r.dv_code.map(ns).unwrap_or_default(),
            ]
            .join(","),
        );
    }
    lines.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes() {
        let csv = "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,Mode\r\n3,N0CALL R,146.940000,-,0.600000,Tone,100.0,FM\r\n";
        let mut no = vec![];
        let r = parse(csv, &mut no);
        assert_eq!(r[0].offset, -600_000.0);
        assert_eq!(r[0].location, Some(3.0));
        assert_eq!(csv_split("a,\"b, \"\"c\"\"\", d "), ["a", "b, \"c\"", "d"]);
        assert_eq!(q("=1+1"), "'=1+1");
        assert_eq!(
            chirp_tone_note("CHIRP tone mode DTCS 023 NN; x").as_deref(),
            Some("DTCS 023 NN")
        );
    }

    #[test]
    fn outside_the_bands_is_duplex_off() {
        let r = Out {
            location: 1.0,
            name: "Rail".into(),
            freq: 160_800_000.0,
            mode: "NFM".into(),
            ..Out::default()
        };
        let t = write(&[r], None);
        assert!(t.contains("1,Rail,160.800000,off,0.000000,"), "{t}");
        assert!(t.contains(",NFM,"), "{t}");
    }
}
