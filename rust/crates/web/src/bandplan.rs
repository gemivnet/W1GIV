//! Band plan (web/src/bandplan.ts): each band button's ADIF band, edges and the frequency it goes to (MHz).
#[derive(PartialEq)]
pub struct BandDef {
    pub label: &'static str,
    pub adif: &'static str,
    pub lo: f64,
    pub hi: f64,
    pub def: f64,
    pub ssb: Option<f64>,
    pub cw: f64,
    pub data: Option<f64>,
    pub fm: Option<f64>,
    pub am: Option<f64>,
}
const fn b(
    label: &'static str,
    adif: &'static str,
    lo: f64,
    hi: f64,
    def: f64,
    ssb: Option<f64>,
    cw: f64,
    data: Option<f64>,
    fm: Option<f64>,
    am: Option<f64>,
) -> BandDef {
    BandDef {
        label,
        adif,
        lo,
        hi,
        def,
        ssb,
        cw,
        data,
        fm,
        am,
    }
}
pub const BANDS: &[BandDef] = &[
    b(
        "160",
        "160M",
        1.8,
        2.0,
        1.9,
        Some(1.9),
        1.81,
        Some(1.84),
        None,
        Some(1.885),
    ),
    b(
        "80",
        "80M",
        3.5,
        4.0,
        3.85,
        Some(3.85),
        3.53,
        Some(3.573),
        None,
        Some(3.885),
    ),
    b(
        "60",
        "60M",
        5.3305,
        5.4064,
        5.3305,
        Some(5.3305),
        5.332,
        Some(5.357),
        None,
        None,
    ),
    b(
        "40",
        "40M",
        7.0,
        7.3,
        7.2,
        Some(7.2),
        7.03,
        Some(7.074),
        None,
        Some(7.29),
    ),
    b(
        "30",
        "30M",
        10.1,
        10.15,
        10.136,
        None,
        10.11,
        Some(10.136),
        None,
        None,
    ),
    b(
        "20 m",
        "20M",
        14.0,
        14.35,
        14.205,
        Some(14.205),
        14.03,
        Some(14.074),
        None,
        None,
    ),
    b(
        "17",
        "17M",
        18.068,
        18.168,
        18.13,
        Some(18.13),
        18.08,
        Some(18.1),
        None,
        None,
    ),
    b(
        "15",
        "15M",
        21.0,
        21.45,
        21.3,
        Some(21.3),
        21.03,
        Some(21.074),
        None,
        None,
    ),
    b(
        "12",
        "12M",
        24.89,
        24.99,
        24.95,
        Some(24.95),
        24.9,
        Some(24.915),
        None,
        None,
    ),
    b(
        "10",
        "10M",
        28.0,
        29.7,
        28.4,
        Some(28.4),
        28.03,
        Some(28.074),
        Some(29.6),
        Some(29.0),
    ),
    b(
        "6",
        "6M",
        50.0,
        54.0,
        50.125,
        Some(50.125),
        50.09,
        Some(50.313),
        Some(52.525),
        Some(50.4),
    ),
    b(
        "2",
        "2M",
        144.0,
        148.0,
        146.52,
        Some(144.2),
        144.05,
        Some(144.174),
        Some(146.52),
        None,
    ),
    b(
        "70 cm",
        "70CM",
        420.0,
        450.0,
        446.0,
        Some(432.1),
        432.05,
        None,
        Some(446.0),
        None,
    ),
];
pub fn band_of_mhz(mhz: f64) -> Option<&'static str> {
    BANDS
        .iter()
        .find(|b| mhz >= b.lo && mhz <= b.hi)
        .map(|b| b.adif)
}
/// The usual sideband for phone at a frequency (MHz): LSB below 10 MHz, except on 60 m (USB by rule).
pub fn sideband(mhz: f64) -> &'static str {
    if mhz >= 10.0 || (mhz >= 5.25 && mhz <= 5.45) {
        "USB"
    } else {
        "LSB"
    }
}
/// Where a band button goes for the current kind of operating: the frequency (MHz) and the panel mode.
pub fn band_target(b: &BandDef, md: &str) -> (f64, &'static str) {
    let phone = |f: Option<f64>| f.map(|f| (f, sideband(f)));
    let data = b.data.map(|d| (d, "DATA"));
    let cw = (b.cw, "CW");
    match md {
        "CW" => cw,
        "DATA" => data.or(phone(b.ssb)).unwrap_or(cw),
        "FM" => {
            b.fm.map(|f| (f, "FM"))
                .or(phone(b.ssb))
                .or(data)
                .unwrap_or(cw)
        }
        "AM" => {
            b.am.map(|f| (f, "AM"))
                .or(phone(b.ssb))
                .or(data)
                .unwrap_or(cw)
        }
        // LSB / USB: the band's own sideband; on 2 m and 70 cm voice is usually FM simplex
        _ => match b.fm {
            Some(f) if b.lo >= 144.0 => (f, "FM"),
            _ => phone(b.ssb).or(data).unwrap_or(cw),
        },
    }
}
