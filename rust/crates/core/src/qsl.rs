//! Paper QSL cards, the pure part of `src/features/qsl.ts`: routes, entity names and the printed labels.

use crate::jsutil;
use regex::{Captures, Regex};
use std::sync::LazyLock;

pub const ROUTES: [&str; 3] = ["direct", "bureau", "manager"];

/// USA, Alaska, Hawaii, Puerto Rico, US Virgin Islands, Guam, American Samoa, Northern Marianas: domestic postage.
pub fn us_post(dxcc: f64) -> bool {
    [291.0, 6.0, 110.0, 202.0, 285.0, 103.0, 9.0, 166.0].contains(&dxcc)
}

/// `routeOf`: one of the three routes, else `fallback`.
pub fn route_of(v: &str, fallback: &str) -> String {
    let r = v.to_lowercase();
    if ROUTES.contains(&r.as_str()) {
        r
    } else {
        fallback.to_string()
    }
}

/// An entity name written all in capitals, as a title.
pub fn title_name(s: &str) -> String {
    static FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\b)[a-z]").unwrap());
    static SMALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u:\b)(Of|And|The)(?-u:\b)").unwrap());
    if s != s.to_uppercase() {
        return s.to_string();
    }
    let lower = s.to_lowercase();
    let titled = FIRST.replace_all(&lower, |m: &Captures| m[0].to_uppercase());
    SMALL
        .replace_all(&titled, |m: &Captures| {
            if m.get(0).is_some_and(|x| x.start() == 0) {
                m[0].to_string()
            } else {
                m[0].to_lowercase()
            }
        })
        .into_owned()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// What one label for the back of a card says.
pub struct Label<'a> {
    pub call: &'a str,
    pub route: &'a str,
    pub via: &'a str,
    /// `YYYY-MM-DDTHH:MM…`.
    pub iso: &'a str,
    pub freq: Option<&'a str>,
    pub band: &'a str,
    pub mode: &'a str,
    pub rst_sent: &'a str,
    /// Grid and state of the station the QSO was made from, when that is not the live one.
    pub from: Option<(&'a str, Option<&'a str>)>,
    pub received: bool,
}

/// None when the frequency is too large for this to write it as JavaScript does.
pub fn qso_label(my_call: &str, l: &Label) -> Option<String> {
    let to = if l.route == "manager" && !l.via.is_empty() {
        format!("{} via {}", l.call, l.via)
    } else {
        l.call.to_string()
    };
    let freq = l.freq.filter(|f| !f.is_empty());
    let mhz = match freq {
        Some(f) => {
            let n = jsutil::number(f);
            if n.is_finite() && n.abs() >= 1e21 {
                return None;
            }
            jsutil::to_fixed(n, 3)
        }
        None => String::new(),
    };
    let band = l.band.to_lowercase();
    let rst = if l.rst_sent.is_empty() {
        String::new()
    } else {
        format!(" · RST {}", esc(l.rst_sent))
    };
    let from = match l.from {
        Some((grid, state)) => format!(
            "<br>QSO from {}{}",
            esc(grid),
            state
                .filter(|s| !s.is_empty())
                .map(|s| format!(", {}", esc(s)))
                .unwrap_or_default()
        ),
        None => String::new(),
    };
    Some(format!(
        "<b>To: {}</b><br>{} confirms our QSO<br>{} {} UTC · {} {} · {}{rst}{from}<br>{} · 73",
        esc(&to),
        esc(my_call),
        jsutil::slice16(l.iso, 0, 10),
        jsutil::slice16(l.iso, 11, 16),
        esc(if mhz.is_empty() { &band } else { &mhz }),
        if freq.is_some() { "MHz" } else { "" },
        esc(l.mode),
        if l.received { "TNX QSL" } else { "PSE QSL" },
    ))
}

/// One envelope label: the address, or that the lookup has none.
pub fn address_label(who: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        format!(
            "<b>{}</b><br><i>No address in the lookup. Check QRZ.</i>",
            esc(who)
        )
    } else {
        let lines: Vec<String> = lines.iter().map(|l| esc(l)).collect();
        format!("<b>{}</b><br>{}", esc(who), lines.join("<br>"))
    }
}

/// The printable page of labels on a 30-up sheet: card labels, or (`address`) envelope labels, whose last label is the
/// return address (our call, the lines) when one is set.
pub fn label_page(cells: &[String], address: Option<(&str, &str)>) -> String {
    let n = cells.len();
    let title = if address.is_some() {
        "Address labels"
    } else {
        "QSO labels"
    };
    let ret = address.filter(|(_, lines)| !lines.is_empty());
    let note = if ret.is_some() {
        " The return address is on the last label."
    } else {
        ""
    };
    let last = ret.map_or(String::new(), |(call, lines)| {
        let lines: Vec<String> = lines.split('\n').map(esc).collect();
        format!(
            "<div class=\"l\"><b>{}</b><br>{}</div>",
            esc(call),
            lines.join("<br>")
        )
    });
    let body: String = cells
        .iter()
        .map(|c| format!("<div class=\"l\">{c}</div>"))
        .collect();
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>{title}</title><style>
@page {{ size: letter; margin: 0.5in 0.19in 0; }}
body {{ margin: 0; font: 9pt/1.25 system-ui, sans-serif; }}
.sheet {{ display: grid; grid-template-columns: repeat(3, 2.625in); grid-auto-rows: 1in; column-gap: 0.125in; }}
.l {{ padding: 0.08in 0.12in; overflow: hidden; box-sizing: border-box; }}
.hint {{ font: 12px system-ui; padding: 8px; background: #f2f2f7; }} @media print {{ .hint {{ display: none; }} }}
</style></head><body><div class="hint">{n} label{} on a 30-up letter sheet (Avery 5160 layout). Print at 100%, no scaling.{note}</div>
<div class="sheet">{body}{last}</div></body></html>"#,
        if n == 1 { "" } else { "s" }
    )
}
