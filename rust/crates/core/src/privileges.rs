//! US amateur privileges for a data emission (FT8, FT4, WSPR...) by the control operator's license class, from
//! 47 CFR 97.301 (the bands of each class, ITU Region 2) and 97.305(c) (where RTTY and data may go out). Checked
//! against the eCFR text on 2026-12-16. 97.305(f)(9) keeps Novice and Technician to CW on 80, 40 and 15 m, so their
//! only HF data privileges are 28.0 to 28.3 MHz. 60 m is General and up (91 FR 1405); its channels, segment and power
//! are in `rules60`. Above 50 MHz every class from Technician up has the bands of 97.301(a), 23 cm included (the
//! 1270 to 1295 MHz of (e) is the Novice limit; (a) gives Technicians 1240 to 1300).
//!
//! The class is a setting (`W1GIV_LICENSE_CLASS`). Unset, or `other` (not a US license), nothing here is checked: the
//! operator's own license and country's rules apply (the setup wizard says so).

use crate::jsutil;
use serde::Serialize;

/// A license class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LicenseClass {
    Technician,
    General,
    Advanced,
    Extra,
    Other,
}

impl LicenseClass {
    pub fn value(self) -> &'static str {
        match self {
            LicenseClass::Technician => "technician",
            LicenseClass::General => "general",
            LicenseClass::Advanced => "advanced",
            LicenseClass::Extra => "extra",
            LicenseClass::Other => "other",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LicenseClass::Technician => "US Technician",
            LicenseClass::General => "US General",
            LicenseClass::Advanced => "US Advanced",
            LicenseClass::Extra => "US Amateur Extra",
            LicenseClass::Other => "Not a US license",
        }
    }
}

/// Why nothing may go out when a class is set that is none of the list (a typing error in the environment).
pub const UNREADABLE_CLASS: &str = "the license class that is set cannot be read, so the server cannot check where you may transmit. Choose it again in Settings, or where W1GIV_LICENSE_CLASS is set: technician, general, advanced, extra or other.";

/// The station's `W1GIV_LICENSE_CLASS`. "Not set" checks nothing; "cannot be read" stops every transmission, so the two
/// are never the same value: match on this, not on [`parse_license_class`], before anything that keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClassSetting {
    /// Unset or blank.
    #[default]
    NotSet,
    Set(LicenseClass),
    /// Something is set and it is no class of the list.
    Unreadable,
}

/// The setting as read (`W1GIV_LICENSE_CLASS`; None when unset).
pub fn class_setting(v: Option<&str>) -> ClassSetting {
    match parse_license_class(v) {
        Some(c) => ClassSetting::Set(c),
        None if jsutil::trim(v.unwrap_or("")).is_empty() => ClassSetting::NotSet,
        None => ClassSetting::Unreadable,
    }
}

impl ClassSetting {
    pub fn class(self) -> Option<LicenseClass> {
        match self {
            ClassSetting::Set(c) => Some(c),
            _ => None,
        }
    }
    /// [`UNREADABLE_CLASS`] when it is: the answer to anything that would transmit (`unreadableClass`).
    pub fn unreadable(self) -> Option<&'static str> {
        (self == ClassSetting::Unreadable).then_some(UNREADABLE_CLASS)
    }
    /// Why a data signal from `lo` to `hi` Hz may not go out, or None.
    pub fn check_data(self, lo: f64, hi: f64) -> Option<String> {
        match self.unreadable() {
            Some(why) => Some(why.into()),
            None => check_privileges(self.class(), lo, hi),
        }
    }
    /// Why an image signal from `lo` to `hi` Hz may not go out, or None.
    pub fn check_image(self, lo: f64, hi: f64) -> Option<String> {
        match self.unreadable() {
            Some(why) => Some(why.into()),
            None => check_image_privileges(self.class(), lo, hi),
        }
    }
}

/// Why an SSTV picture may not be sent with the radio at `freq` Hz in `mode`, or None (`sendRefusal`): the whole of
/// what goes out (16 kHz on FM, the audio range on one side of the dial on SSB) is inside the image privileges.
pub fn sstv_send_refusal(setting: ClassSetting, freq: f64, mode: &str) -> Option<String> {
    let (lo, hi) = if mode.contains("FM") {
        (freq - 8000.0, freq + 8000.0)
    } else if mode.contains("LSB") {
        (freq - 2400.0, freq - 1000.0)
    } else {
        (freq + 1000.0, freq + 2400.0)
    };
    setting.check_image(lo, hi)
}

/// Every class, in the order the setup page lists them.
pub const LICENSE_CLASSES: [LicenseClass; 5] = [
    LicenseClass::Technician,
    LicenseClass::General,
    LicenseClass::Advanced,
    LicenseClass::Extra,
    LicenseClass::Other,
];

type Seg = (f64, f64); // Hz, inclusive
const M: f64 = 1e6;
fn seg(lo: f64, hi: f64) -> Seg {
    (jsutil::round(lo * M), jsutil::round(hi * M))
}

const UNCHECKED_ABOVE: f64 = 2450.0 * M;

/// Data segments above 50 MHz (97.305(c)(4)-(7), Region 2 bands of 97.301(a)) up to 13 cm. Above that: not checked.
fn vhf() -> Vec<Seg> {
    vec![
        seg(50.1, 54.0),
        seg(144.1, 148.0),
        seg(219.0, 220.0),
        seg(222.0, 225.0),
        seg(420.0, 450.0),
        seg(902.0, 928.0),
        seg(1240.0, 1300.0),
        seg(2300.0, 2310.0),
        seg(2390.0, 2450.0),
    ]
}

/// HF and MF data segments of an Extra.
fn hf_extra() -> Vec<Seg> {
    vec![
        seg(1.8, 2.0),
        seg(3.5, 3.6),
        seg(7.0, 7.125),
        seg(10.1, 10.15),
        seg(14.0, 14.15),
        seg(18.068, 18.11),
        seg(21.0, 21.2),
        seg(24.89, 24.93),
        seg(28.0, 28.3),
    ]
}
fn hf_general() -> Vec<Seg> {
    vec![
        seg(1.8, 2.0),
        seg(3.525, 3.6),
        seg(7.025, 7.125),
        seg(10.1, 10.15),
        seg(14.025, 14.15),
        seg(18.068, 18.11),
        seg(21.025, 21.2),
        seg(24.89, 24.93),
        seg(28.0, 28.3),
    ]
}
fn hf_tech() -> Vec<Seg> {
    vec![seg(28.0, 28.3)]
}
/// The 60 m channels and segment, checked in detail by `rules60`.
fn sixty() -> Seg {
    seg(5.3305, 5.4065)
}

/// The class named by text (`W1GIV_LICENSE_CLASS`), or None.
pub fn parse_license_class(v: Option<&str>) -> Option<LicenseClass> {
    let s = jsutil::trim(v.unwrap_or("")).to_lowercase();
    LICENSE_CLASSES.into_iter().find(|c| c.value() == s)
}

fn segments_for(c: LicenseClass) -> Vec<Seg> {
    if c == LicenseClass::Technician {
        return [hf_tech(), vhf()].concat();
    }
    let hf = if c == LicenseClass::Extra {
        hf_extra()
    } else {
        hf_general()
    };
    [hf, vec![sixty()], vhf()].concat()
}

fn mhz(hz: f64) -> String {
    let s = jsutil::to_fixed(hz / M, 4);
    let s = s.trim_end_matches('0');
    s.strip_suffix('.').unwrap_or(s).to_string()
}

fn inside(segs: &[Seg], lo: f64, hi: f64) -> bool {
    segs.iter().any(|&(a, b)| lo >= a && hi <= b)
}

/// Why a data signal from `lo` to `hi` Hz would be outside the class's privileges, or None when it is inside (or the
/// class is not set, not US, or the frequency is above what is checked).
pub fn check_privileges(cls: Option<LicenseClass>, lo: f64, hi: f64) -> Option<String> {
    let cls = cls?;
    if cls == LicenseClass::Other || lo >= UNCHECKED_ABOVE || inside(&segments_for(cls), lo, hi) {
        return None;
    }
    let extra_only = cls != LicenseClass::Extra && inside(&hf_extra(), lo, hi);
    let why = if extra_only && cls != LicenseClass::Technician {
        "that part of the band is Amateur Extra only"
    } else if cls == LicenseClass::Technician && lo < 50.0 * M {
        "on HF a Technician may send data only on 28.0 to 28.3 MHz (97.305(f)(9))"
    } else {
        "it is outside the data segments of 97.305(c) for this class"
    };
    Some(format!(
        "{} to {} MHz is not a {} data frequency: {} (47 CFR 97.301, 97.305).",
        mhz(lo),
        mhz(hi),
        cls.label(),
        why
    ))
}

/// Image segments (SSTV, fax) above 50 MHz, the same for every class from Technician up: 97.305(c)(4)-(5) allow image
/// on 6 m from 50.1 MHz, 2 m from 144.1 MHz, 1.25 m 222 to 225, and all of 70, 33, 23 and 13 cm (Region 2 bands of
/// 97.301(a)).
fn image_vhf() -> Vec<Seg> {
    vec![
        seg(50.1, 54.0),
        seg(144.1, 148.0),
        seg(222.0, 225.0),
        seg(420.0, 450.0),
        seg(902.0, 928.0),
        seg(1240.0, 1300.0),
        seg(2300.0, 2310.0),
        seg(2390.0, 2450.0),
    ]
}

/// HF image segments by class: 97.305(c)(2)-(3) "Phone, image", cut to the class's bands in 97.301(b)-(d). 40 m image
/// starts at 7.125 MHz here: 7.075 to 7.100 is phone and image only west of 130 W or south of 20 N (97.307(f)(11)).
/// 60 m and 30 m have no image at all.
fn image_hf(c: LicenseClass) -> Vec<Seg> {
    match c {
        LicenseClass::Extra => vec![
            seg(1.8, 2.0),
            seg(3.6, 4.0),
            seg(7.125, 7.3),
            seg(14.15, 14.35),
            seg(18.11, 18.168),
            seg(21.2, 21.45),
            seg(24.93, 24.99),
            seg(28.3, 29.7),
        ],
        LicenseClass::Advanced => vec![
            seg(1.8, 2.0),
            seg(3.7, 4.0),
            seg(7.125, 7.3),
            seg(14.175, 14.35),
            seg(18.11, 18.168),
            seg(21.225, 21.45),
            seg(24.93, 24.99),
            seg(28.3, 29.7),
        ],
        LicenseClass::General => vec![
            seg(1.8, 2.0),
            seg(3.8, 4.0),
            seg(7.175, 7.3),
            seg(14.225, 14.35),
            seg(18.11, 18.168),
            seg(21.275, 21.45),
            seg(24.93, 24.99),
            seg(28.3, 29.7),
        ],
        _ => vec![],
    }
}

/// Why an image signal (SSTV) from `lo` to `hi` Hz would be outside the class's privileges, or None when it is inside
/// (or the class is not set, not US, or the frequency is above what is checked). A Technician has no HF image at all:
/// 97.307(f)(10) keeps Novice and Technician on 28.3 to 28.5 MHz to CW and SSB voice (J3E, R3E).
pub fn check_image_privileges(cls: Option<LicenseClass>, lo: f64, hi: f64) -> Option<String> {
    let cls = cls?;
    if cls == LicenseClass::Other || lo >= UNCHECKED_ABOVE {
        return None;
    }
    let segs = if cls == LicenseClass::Technician {
        image_vhf()
    } else {
        [image_hf(cls), image_vhf()].concat()
    };
    if inside(&segs, lo, hi) {
        return None;
    }
    let why = if cls == LicenseClass::Technician && lo < 50.0 * M {
        "a Technician may send image (SSTV) only from 50.1 MHz up (97.307(f)(10))".to_string()
    } else if cls != LicenseClass::Extra && inside(&image_hf(LicenseClass::Extra), lo, hi) {
        format!(
            "that part of the phone and image segment is not open to {}",
            cls.label()
        )
    } else {
        "it is outside the phone and image segments of 97.305(c)".to_string()
    };
    Some(format!(
        "{} to {} MHz is not a {} image frequency: {} (47 CFR 97.301, 97.305).",
        mhz(lo),
        mhz(hi),
        cls.label(),
        why
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use LicenseClass::*;

    fn ft8(mhz: f64, df: f64) -> (f64, f64) {
        let lo = jsutil::round(mhz * 1e6) + df;
        (lo, lo + 50.0)
    }
    fn chk(c: LicenseClass, f: f64, df: f64) -> Option<String> {
        let (lo, hi) = ft8(f, df);
        check_privileges(Some(c), lo, hi)
    }
    fn img(c: LicenseClass, f: f64) -> Option<String> {
        let d = jsutil::round(f * 1e6);
        check_image_privileges(Some(c), d + 1000.0, d + 2400.0)
    }
    fn has(s: Option<String>, needle: &str) -> bool {
        s.is_some_and(|s| s.contains(needle))
    }

    #[test]
    fn the_usual_ft8_frequencies_by_class() {
        for f in [1.84, 3.573, 7.074, 10.136, 14.074, 18.1, 21.074, 24.915] {
            assert_eq!(chk(Extra, f, 1500.0), None, "extra {f}");
            assert_eq!(chk(General, f, 1500.0), None, "general {f}");
            assert_eq!(chk(Advanced, f, 1500.0), None, "advanced {f}");
            assert!(
                has(
                    chk(Technician, f, 1500.0),
                    "Technician may send data only on 28.0 to 28.3 MHz"
                ),
                "tech {f}"
            );
        }
        for c in [Technician, General, Extra] {
            assert_eq!(chk(c, 28.074, 1500.0), None, "{c:?} 10 m");
            assert_eq!(chk(c, 50.313, 1500.0), None, "{c:?} 6 m");
            assert_eq!(chk(c, 144.174, 1500.0), None, "{c:?} 2 m");
        }
    }

    #[test]
    fn the_extra_only_edges_and_the_segment_ends() {
        assert_eq!(chk(Extra, 14.0, 500.0), None);
        assert!(has(chk(General, 14.0, 500.0), "Amateur Extra only"));
        assert!(has(chk(General, 7.0, 1000.0), "Amateur Extra only"));
        assert!(
            has(chk(Extra, 14.15, 0.0), "outside the data segments"),
            "14.150 and up is phone"
        );
        assert!(
            has(chk(General, 28.3, 500.0), "outside"),
            "28.3 and up is phone"
        );
        assert!(
            has(chk(Technician, 5.357, 1500.0), "Technician"),
            "no 60 m for a Technician"
        );
        assert_eq!(
            chk(General, 5.357, 1500.0),
            None,
            "60 m for General (detail in rules60)"
        );
        assert_eq!(
            chk(Technician, 1296.1, 1500.0),
            None,
            "Tech has all of 23 cm under 97.301(a)"
        );
        assert!(
            has(chk(Technician, 1300.5, 1500.0), "Technician"),
            "above the band"
        );
    }

    #[test]
    fn not_set_or_not_a_us_license_checks_nothing() {
        let (lo, hi) = ft8(14.0, 0.0);
        assert_eq!(check_privileges(None, lo, hi), None);
        let (lo, hi) = ft8(3.0, 1500.0);
        assert_eq!(check_privileges(Some(Other), lo, hi), None);
        assert_eq!(parse_license_class(Some(" Extra ")), Some(Extra));
        assert_eq!(parse_license_class(Some("novice")), None);
        assert_eq!(parse_license_class(None), None);
    }

    #[test]
    fn image_segments_by_class() {
        for f in [3.845, 14.23, 21.34, 28.68] {
            assert_eq!(img(General, f), None, "general {f}");
        }
        assert_eq!(img(Extra, 7.171), None, "extra 7.171");
        assert_eq!(img(Advanced, 7.171), None, "advanced 7.171");
        assert!(
            has(img(General, 7.171), "not open to US General"),
            "general image starts at 7.175"
        );
        assert!(has(img(General, 14.2), "not open to US General"));
        assert_eq!(img(Advanced, 14.2), None);
        assert!(
            has(img(Extra, 14.074), "outside the phone and image segments"),
            "FT8 frequency is data only"
        );
        assert!(has(img(Extra, 10.136), "outside"), "no image on 30 m");
        assert!(
            has(img(Extra, 7.08), "outside"),
            "7.075 to 7.100 only far west or south"
        );
        assert!(has(
            img(Technician, 28.68),
            "Technician may send image (SSTV) only from 50.1 MHz"
        ));
        for c in [Technician, General, Extra] {
            assert_eq!(img(c, 50.68), None, "{c:?} 6 m");
            assert_eq!(
                check_image_privileges(Some(c), 145.8e6 - 8000.0, 145.8e6 + 8000.0),
                None,
                "{c:?} 2 m FM"
            );
            assert!(has(img(c, 50.05), "outside"), "{c:?} 6 m CW segment");
        }
        assert_eq!(img_none(14.074), None, "no class set: not checked");
        assert_eq!(img(Other, 14.074), None);
    }

    fn img_none(f: f64) -> Option<String> {
        let d = jsutil::round(f * 1e6);
        check_image_privileges(None, d + 1000.0, d + 2400.0)
    }

    #[test]
    fn exact_messages() {
        let (lo, hi) = ft8(7.074, 1500.0);
        assert_eq!(
            check_privileges(Some(Technician), lo, hi).unwrap(),
            "7.0755 to 7.0755 MHz is not a US Technician data frequency: on HF a Technician may send data only on 28.0 to 28.3 MHz (97.305(f)(9)) (47 CFR 97.301, 97.305)."
        );
    }
}
