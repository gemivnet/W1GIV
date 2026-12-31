//! What goes on a card, in pure functions: which contacts, the address lines, the boxes of the operator's card layout,
//! the call a scan's file name names, and the QSL sentences of a bio page.

use crate::jsutil;
use crate::qsl_words::{about_qsl, is_call};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

// ── which contacts ───────────────────────────────────────────────────────────────────────────────────────────────

/// One contact with a station, as far as choosing needs it.
#[derive(Debug, Clone, Default)]
pub struct Contact {
    pub id: i64,
    /// ISO time.
    pub ts: String,
    pub band: String,
    pub mode: String,
    pub confirmed: bool,
}

/// One card holds up to three contacts.
pub const PER_CARD: usize = 3;

/// The contacts for a card, at most `n`: a band or mode not yet confirmed with this station first, then the newest.
pub fn pick_contacts(all: &[Contact], n: usize) -> Vec<i64> {
    let mut bands: HashSet<&str> = all
        .iter()
        .filter(|c| c.confirmed)
        .map(|c| c.band.as_str())
        .collect();
    let mut modes: HashSet<&str> = all
        .iter()
        .filter(|c| c.confirmed)
        .map(|c| c.mode.as_str())
        .collect();
    let mut left: Vec<&Contact> = all.iter().collect();
    left.sort_by(|a, b| b.ts.cmp(&a.ts).then(b.id.cmp(&a.id)));
    // a contact logged twice takes one row on the card, not two
    left.dedup_by(|a, b| a.ts == b.ts && a.band == b.band && a.mode == b.mode);
    let mut out = vec![];
    while out.len() < n && !left.is_empty() {
        let fresh = |c: &&Contact| {
            // a confirmed contact's own band and mode are already in the sets
            !bands.contains(c.band.as_str()) || !modes.contains(c.mode.as_str())
        };
        let at = left.iter().position(fresh).unwrap_or(0);
        let c = left.remove(at);
        bands.insert(&c.band);
        modes.insert(&c.mode);
        out.push(c.id);
    }
    out
}

// ── the address ──────────────────────────────────────────────────────────────────────────────────────────────────

/// The country as the post office wants it, in English capitals.
pub fn postal_country(name: &str) -> String {
    let n = jsutil::trim(name).to_uppercase();
    match n.as_str() {
        "ENGLAND" | "SCOTLAND" | "WALES" | "NORTHERN IRELAND" | "GREAT BRITAIN" | "UK" => {
            "UNITED KINGDOM".into()
        }
        "FED. REP. OF GERMANY" | "FEDERAL REPUBLIC OF GERMANY" | "DEUTSCHLAND" => "GERMANY".into(),
        "EUROPEAN RUSSIA" | "ASIATIC RUSSIA" | "KALININGRAD" | "RUSSIAN FEDERATION" => {
            "RUSSIA".into()
        }
        "SICILY" | "SARDINIA" | "AFRICAN ITALY" | "ITALIA" => "ITALY".into(),
        "CANARY ISLANDS" | "BALEARIC ISLANDS" | "CEUTA & MELILLA" => "SPAIN".into(),
        "AZORES" | "MADEIRA ISLANDS" => "PORTUGAL".into(),
        "CORSICA" => "FRANCE".into(),
        "ASIATIC TURKEY" | "EUROPEAN TURKEY" => "TURKEY".into(),
        _ => n,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Address {
    pub name: String,
    pub attn: String,
    pub street: String,
    pub city: String,
    pub state: String,
    pub zip: String,
    pub country: String,
}

/// "RANDY E HALE" and "Dr. Randy Hale": one name written twice, whatever titles, initials and nicknames stand in one.
fn same_person(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        // a nickname in quotes or brackets is no part of the name
        let mut quoted = false;
        let bare: String = s
            .chars()
            .filter_map(|c| match c {
                '"' | '\u{201c}' | '\u{201d}' | '(' | ')' => {
                    quoted = !quoted;
                    Some(' ')
                }
                _ if quoted => None,
                c if c.is_alphanumeric() => Some(c),
                '\'' | '\u{2019}' => None,
                _ => Some(' '),
            })
            .collect();
        bare.split_whitespace()
            .map(str::to_uppercase)
            .filter(|w| {
                w.chars().count() > 1
                    && !matches!(
                        w.as_str(),
                        "DR" | "MR" | "MRS" | "MS" | "REV" | "JR" | "SR" | "II" | "III" | "IV"
                    )
            })
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let within = |x: &[String], y: &[String]| !x.is_empty() && x.iter().all(|w| y.contains(w));
    within(&a, &b) || within(&b, &a)
}

/// The lines to write, in block capitals: "ATTN <call>" first, then the name, street, city and (overseas) country, at
/// most `max` (at least 3). `call` is whoever the card goes to. Street, city and ZIP are never dropped: when there are too
/// many lines the attention line shares the name's line, and after that lines are joined. Empty when there is no street.
pub fn address_lines(a: &Address, call: &str, overseas: bool, max: usize) -> Vec<String> {
    let clean = |s: &str| {
        jsutil::trim(s)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase()
    };
    let street = clean(&a.street);
    if street.is_empty() {
        return vec![];
    }
    let attn = format!("ATTN {}", clean(call));
    let mut name = clean(&a.name);
    // the record's own attention line stays with the name
    let own = clean(&a.attn);
    if !own.is_empty() && !own.contains(&clean(call)) && !same_person(&name, &own) {
        name = [name, own]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    }
    let city = [clean(&a.city), clean(&format!("{} {}", a.state, a.zip))]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(if overseas { ", " } else { " " });
    let country = if overseas {
        postal_country(&a.country)
    } else {
        String::new()
    };
    let mut lines: Vec<String> = [attn, name.clone(), street, city, country.clone()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    let max = max.max(3);
    if lines.len() > max && !name.is_empty() {
        let joined = format!("{}, {}", lines[0], lines[1]);
        lines.splice(0..2, [joined]);
    }
    while lines.len() > max {
        let at = lines.len() - if country.is_empty() { 2 } else { 3 };
        let joined = format!("{}, {}", lines[at], lines[at + 1]);
        lines.splice(at..at + 2, [joined]);
    }
    lines
}

/// A US address a post office would send back: no state, or a ZIP of fewer than 5 digits.
pub fn short_us_address(a: &Address) -> bool {
    let zip = jsutil::trim(&a.zip)
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    jsutil::trim(&a.state).is_empty() || zip < 5
}

/// How they are asked to answer: the three boxes of "PSE QSL VIA". More than one can be ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QslVia {
    pub direct: bool,
    pub buro: bool,
    pub lotw: bool,
}

impl Default for QslVia {
    fn default() -> Self {
        QslVia {
            direct: true,
            buro: false,
            lotw: false,
        }
    }
}

impl QslVia {
    /// DIRECT always; LoTW when a contact on the card is not confirmed there yet and they have not said they do not use
    /// it; the bureau never by itself. `chosen` is what was ticked by hand ("direct,lotw"), which is what counts.
    pub fn decide(unconfirmed_lotw: bool, refuses_lotw: bool, chosen: Option<&str>) -> QslVia {
        match chosen {
            Some(c) => {
                let has = |k: &str| c.split(',').any(|x| x == k);
                QslVia {
                    direct: has("direct"),
                    buro: has("buro"),
                    lotw: has("lotw"),
                }
            }
            None => QslVia {
                lotw: unconfirmed_lotw && !refuses_lotw,
                ..QslVia::default()
            },
        }
    }

    pub fn ticks(self) -> Vec<Tick> {
        vec![
            tick("direct", "DIRECT", self.direct),
            tick("buro", "BURO", self.buro),
            tick("lotw", "LoTW", self.lotw),
        ]
    }
}

/// Whether two addresses are in a different state or ZIP (only what both give is compared).
pub fn moved(qrz: (&str, &str), fcc: (&str, &str)) -> bool {
    let up = |s: &str| jsutil::trim(s).to_uppercase();
    let zip = |s: &str| {
        up(s)
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .take(5)
            .collect::<String>()
    };
    let (s1, s2) = (up(qrz.0), up(fcc.0));
    let (z1, z2) = (zip(qrz.1), zip(fcc.1));
    (!s1.is_empty() && !s2.is_empty() && s1 != s2) || (z1.len() == 5 && z2.len() == 5 && z1 != z2)
}

// ── the card layout and copy sheet ───────────────────────────────────────────────────────────────────────────────

/// The values a box can hold.
pub const VALUES: &[&str] = &[
    "to_radio",
    "via",
    "date",
    "utc",
    "band",
    "mhz",
    "band_mhz",
    "mode",
    "rst_sent",
    "rst_rcvd",
    "rig",
    "antenna",
    "power",
    "pse_tnx",
    "qsl_via",
    "my_grid",
    "remarks",
    "signature",
    "text",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Field {
    pub no: u32,
    pub label: String,
    pub value: String,
    pub format: String,
    /// The card already has it printed: not asked to be written.
    pub preprinted: bool,
}

impl Default for Field {
    fn default() -> Self {
        Field {
            no: 0,
            label: String::new(),
            value: "text".into(),
            format: String::new(),
            preprinted: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    pub width_in: f64,
    pub height_in: f64,
    pub contact_rows: u32,
    pub address_lines: u32,
    pub fields: Vec<Field>,
}

fn field(no: u32, label: &str, value: &str, format: &str) -> Field {
    Field {
        no,
        label: label.into(),
        value: value.into(),
        format: format.into(),
        preprinted: false,
    }
}

impl Default for Layout {
    /// The common US card: one contact line with date, UTC, band, mode and report, then station and thanks.
    fn default() -> Self {
        Layout {
            width_in: 5.5,
            height_in: 3.5,
            contact_rows: 3,
            address_lines: 4,
            fields: vec![
                field(0, "To radio", "to_radio", ""),
                field(0, "Via", "via", ""),
                field(1, "Date", "date", "dd_mon_yy"),
                field(2, "UTC", "utc", "hhmm"),
                field(3, "Band / MHz", "band_mhz", ""),
                field(4, "Mode", "mode", ""),
                field(5, "Ur RST", "rst_sent", ""),
                field(6, "Rig", "rig", ""),
                field(7, "Antenna", "antenna", ""),
                field(8, "Pwr W", "power", ""),
                field(9, "QSL", "pse_tnx", ""),
                field(10, "Pse QSL via", "qsl_via", ""),
                field(11, "Remarks", "remarks", ""),
                field(12, "Signature", "signature", ""),
            ],
        }
    }
}

impl Layout {
    /// Within what a card can be.
    pub fn check(&self) -> Result<(), String> {
        if !(2.0..=12.0).contains(&self.width_in) || !(2.0..=12.0).contains(&self.height_in) {
            return Err("the card size is in inches, 2 to 12".into());
        }
        if !(1..=4).contains(&self.contact_rows) {
            return Err("a card has 1 to 4 contact rows".into());
        }
        if !(3..=6).contains(&self.address_lines) {
            return Err("an address has 3 to 6 lines".into());
        }
        if self.fields.len() > 40 {
            return Err("40 boxes are the most".into());
        }
        for f in &self.fields {
            if !VALUES.contains(&f.value.as_str()) {
                return Err(format!(
                    "unknown box value {}",
                    f.value.chars().take(30).collect::<String>()
                ));
            }
            if f.label.chars().count() > 40 || f.format.chars().count() > 120 {
                return Err("a box label or format is too long".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct SheetContact {
    /// ISO time.
    pub ts: String,
    pub band: String,
    pub freq: String,
    pub mode: String,
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub rig: String,
    pub antenna: String,
    pub power: String,
    pub my_grid: String,
}

#[derive(Debug, Clone, Default)]
pub struct SheetData {
    pub call: String,
    pub via: String,
    pub contacts: Vec<SheetContact>,
    /// Their card arrived: this one says thanks.
    pub answering: bool,
    pub qsl_via: QslVia,
    pub remark: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Box_ {
    /// 0: not numbered.
    pub no: u32,
    pub label: String,
    /// Which value of [`VALUES`] it holds.
    pub value: String,
    /// The tick boxes of "PSE / TNX" and "PSE QSL VIA"; empty for the others.
    pub ticks: Vec<Tick>,
    /// One line per contact row for contact values, else one.
    pub lines: Vec<String>,
    /// Something this box needs is not known.
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Tick {
    pub key: String,
    pub label: String,
    pub on: bool,
}

fn tick(key: &str, label: &str, on: bool) -> Tick {
    Tick {
        key: key.into(),
        label: label.into(),
        on,
    }
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

fn part(iso: &str, from: usize, to: usize) -> Option<&str> {
    iso.get(from..to)
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
}

/// A date in one of the formats a card asks for; empty when the time is odd.
pub fn date(iso: &str, format: &str) -> String {
    let (Some(y), Some(m), Some(d)) = (part(iso, 0, 4), part(iso, 5, 7), part(iso, 8, 10)) else {
        return String::new();
    };
    let month = m
        .parse::<usize>()
        .ok()
        .and_then(|m| MONTHS.get(m.wrapping_sub(1)));
    let short = &y[2..];
    match (format, month) {
        ("iso", _) => format!("{y}-{m}-{d}"),
        ("mdy", _) => format!("{m}/{d}/{short}"),
        ("dmy", _) => format!("{d}/{m}/{short}"),
        ("dd_mon_yyyy", Some(mon)) => format!("{d} {mon} {y}"),
        (_, Some(mon)) => format!("{d} {mon} {short}"),
        _ => format!("{y}-{m}-{d}"),
    }
}

pub fn utc(iso: &str, format: &str) -> String {
    match (part(iso, 11, 13), part(iso, 14, 16)) {
        (Some(h), Some(m)) if format == "colon" => format!("{h}:{m}"),
        (Some(h), Some(m)) => format!("{h}{m}"),
        _ => String::new(),
    }
}

fn mhz(freq: &str) -> String {
    let n = jsutil::number(freq);
    if freq.is_empty() || !n.is_finite() || n <= 0.0 || n >= 1e7 {
        String::new()
    } else {
        jsutil::to_fixed(n, 3)
    }
}

fn says_watts(label: &str) -> bool {
    label
        .to_uppercase()
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|w| matches!(w, "W" | "WATTS"))
}

/// The boxes of a layout filled for one card, preprinted ones left out, at most `contact_rows` contacts.
pub fn boxes(layout: &Layout, d: &SheetData) -> Vec<Box_> {
    let rows: Vec<&SheetContact> = d
        .contacts
        .iter()
        .take(layout.contact_rows.max(1) as usize)
        .collect();
    let first = rows.first().copied();
    let has_via = layout.fields.iter().any(|f| f.value == "via");
    layout
        .fields
        .iter()
        .filter(|f| !f.preprinted)
        .map(|f| {
            let per_row = |g: &dyn Fn(&SheetContact) -> String| -> Vec<String> {
                rows.iter().map(|c| g(c)).collect()
            };
            // station values are the same for every row: said once unless the contacts differ
            let once = |g: &dyn Fn(&SheetContact) -> String| -> Vec<String> {
                let mut v = per_row(g);
                if v.windows(2).all(|w| w[0] == w[1]) {
                    v.truncate(1);
                }
                v
            };
            let lines: Vec<String> = match f.value.as_str() {
                // without a box of its own, the manager is written after the call
                "to_radio" if d.via.is_empty() || has_via => vec![d.call.clone()],
                "to_radio" => vec![format!("{} via {}", d.call, d.via)],
                "via" => vec![d.via.clone()],
                "date" => per_row(&|c| date(&c.ts, &f.format)),
                "utc" => per_row(&|c| utc(&c.ts, &f.format)),
                "band" => per_row(&|c| c.band.to_lowercase()),
                "mhz" => per_row(&|c| mhz(&c.freq)),
                "band_mhz" => per_row(&|c| {
                    jsutil::trim(&format!("{} {}", c.band.to_lowercase(), mhz(&c.freq))).to_string()
                }),
                // a card says SSB, not which sideband
                "mode" => per_row(&|c| match c.mode.to_uppercase().as_str() {
                    "USB" | "LSB" => "SSB".into(),
                    _ => c.mode.clone(),
                }),
                "rst_sent" => per_row(&|c| c.rst_sent.clone()),
                "rst_rcvd" => per_row(&|c| c.rst_rcvd.clone()),
                "rig" => once(&|c| c.rig.clone()),
                "antenna" => once(&|c| c.antenna.clone()),
                "power" => once(&|c| {
                    let n = jsutil::number(&c.power);
                    if !c.power.is_empty() && n.is_finite() {
                        // a box that says W already takes the number alone
                        let unit = if says_watts(&f.label) { "" } else { " W" };
                        format!("{}{unit}", jsutil::number_to_string(n))
                    } else {
                        c.power.clone()
                    }
                }),
                "pse_tnx" => vec![if d.answering { "TNX" } else { "PSE" }.to_string()],
                "qsl_via" => vec![
                    d.qsl_via
                        .ticks()
                        .into_iter()
                        .filter(|t| t.on)
                        .map(|t| t.label)
                        .collect::<Vec<_>>()
                        .join(", "),
                ],
                "my_grid" => once(&|c| c.my_grid.clone()),
                "remarks" => vec![d.remark.clone()],
                _ => vec![f.format.clone()],
            };
            // a note or a manager that is not there is not missing
            let optional = matches!(
                f.value.as_str(),
                "via" | "qsl_via" | "remarks" | "text" | "signature"
            );
            let ticks = match f.value.as_str() {
                "pse_tnx" => vec![
                    tick("pse", "PSE", !d.answering),
                    tick("tnx", "TNX", d.answering),
                ],
                "qsl_via" => d.qsl_via.ticks(),
                _ => vec![],
            };
            let missing = !optional
                && (lines.is_empty() || first.is_none() || lines.iter().any(String::is_empty));
            Box_ {
                no: f.no,
                label: f.label.clone(),
                value: f.value.clone(),
                ticks,
                lines,
                missing,
            }
        })
        .collect()
}

// ── scans ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// What a file's name says of a card.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Guess {
    /// Calls in the name, in order, the operator's own left out.
    pub calls: Vec<String>,
    /// front, back, or "" when the name says neither.
    pub side: &'static str,
    /// The name says it is an electronic card (eqsl, email).
    pub source: &'static str,
    /// The name without its side, so a front and a back pair up.
    pub stem: String,
}

pub fn guess(name: &str, own: &str) -> Guess {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let base = base
        .rsplit_once('.')
        .map_or(base, |(a, ext)| if ext.len() <= 5 { a } else { base });
    let up = base.to_uppercase();
    let words: Vec<&str> = up
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut g = Guess::default();
    let own = own.to_uppercase();
    for w in &words {
        match *w {
            "FRONT" => g.side = "front",
            "BACK" | "REAR" | "REVERSE" => g.side = "back",
            "EQSL" => g.source = "eqsl",
            "EMAIL" | "MAIL" => g.source = "email",
            w if is_call(w) && w != own && !g.calls.iter().any(|c| c == w) => {
                g.calls.push(w.into())
            }
            _ => {}
        }
    }
    g.stem = words
        .iter()
        .filter(|w| !matches!(**w, "FRONT" | "BACK" | "REAR" | "REVERSE" | "F" | "B"))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    g
}

// ── the bio page ─────────────────────────────────────────────────────────────────────────────────────────────────

/// The text of a page: scripts, styles and tags out, the common entities back, block tags as line ends.
const PAGE_MAX: usize = 2_000_000;

pub fn page_text(html: &str, max_chars: usize) -> String {
    // nobody's QSL words are two million characters into a page
    let mut cut = html.len().min(PAGE_MAX);
    while !html.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::new();
    let mut rest = &html[..cut];
    // the same bytes in lower case, made once
    let lowered = rest.to_ascii_lowercase();
    let lower_starts = |s: &str, p: &str| {
        s.len() >= p.len() && s.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes())
    };
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |j| &rest[j + 3..]);
            continue;
        }
        let skip = ["<script", "<style"].iter().find(|p| lower_starts(rest, p));
        if let Some(p) = skip {
            let close = format!("</{}", &p[1..]);
            let lower = &lowered[lowered.len() - rest.len()..];
            rest = lower.find(&close).map_or("", |j| &rest[j..]);
        }
        let end = rest.find('>').map_or(rest.len(), |j| j + 1);
        let tag = &rest[..end];
        let block = [
            "<br", "<p", "</p", "<div", "</div", "<li", "</li", "<tr", "</tr", "<h", "</h",
        ]
        .iter()
        .any(|p| lower_starts(tag, p));
        out.push(if block { '\n' } else { ' ' });
        rest = &rest[end..];
        if out.len() > max_chars * 4 {
            break;
        }
    }
    out.push_str(rest);
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let lines: Vec<String> = out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n").chars().take(max_chars).collect()
}

/// The sentences of a page's text that are about confirming, 20 at most, 300 characters each.
pub fn qsl_sentences(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let mut from = 0;
        let b = line.as_bytes();
        let mut ends = vec![];
        for (i, c) in b.iter().enumerate() {
            // a full stop inside "QRZ.com" or "S.A.S.E." is not the end of a sentence
            if matches!(c, b'.' | b'!' | b'?') && b.get(i + 1).is_none_or(|n| *n == b' ') {
                ends.push(i + 1);
            }
        }
        ends.push(line.len());
        for end in ends {
            let s = line.get(from..end).unwrap_or("").trim();
            from = end;
            if !s.is_empty() && about_qsl(s) && out.len() < 20 {
                out.push(s.chars().take(300).collect());
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "qsl_card_tests.rs"]
mod tests;
