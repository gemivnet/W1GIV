//! Who to call next, and how much a station is worth calling (`digital/rank.ts`, and `Why`, `Hears` and the
//! candidates it ranks).

use super::hears::Hears;
use super::js_max;
use crate::jsutil::{self, Num};
use serde::Serialize;

/// What a contact would move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Entity,
    EntityBand,
    EntityConfirm,
    State,
    StateConfirm,
    Grid,
    GridConfirm,
    GridBandConfirm,
    Zone,
    Call,
}

/// A confirmation that is not coming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Weak {
    None,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Why {
    pub kind: Kind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    pub big: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weak: Option<Weak>,
}

impl Why {
    pub fn weak(&self) -> bool {
        self.weak.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub call: String,
    pub seq: i64,
    pub hears: Option<Hears>,
    pub why: Vec<Why>,
    pub missed: i64,
    /// Their newest message opens a contact with us.
    pub calls_us: bool,
    /// The learned chance of an answer, 0 to 1, when there is one.
    pub chance: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Best {
    pub call: String,
    pub seq: i64,
    pub reason: String,
}

fn weight(k: Kind) -> f64 {
    match k {
        Kind::Entity => 20.0,
        Kind::State => 16.0,
        Kind::Zone => 15.0,
        Kind::Grid => 14.0,
        Kind::EntityConfirm => 11.0,
        Kind::StateConfirm => 10.0,
        Kind::GridConfirm => 8.0,
        Kind::EntityBand => 7.0,
        Kind::GridBandConfirm => 5.0,
        Kind::Call => 0.0,
    }
}

/// Below this nobody stands out.
const FLOOR: f64 = 0.2;
/// Calls in a day that led nowhere, after which a station is no longer suggested.
const GIVE_UP: i64 = 4;

pub fn award_weight(why: &[Why]) -> f64 {
    why.iter().fold(0.0, |m, w| {
        js_max(m, if w.weak() { 0.0 } else { weight(w.kind) })
    })
}

/// What `score` and `likelihood` look at.
#[derive(Debug, Clone, Copy)]
pub struct Odds<'a> {
    pub hears: Option<&'a Hears>,
    pub why: &'a [Why],
    pub missed: i64,
    pub calls_us: bool,
    pub chance: Option<f64>,
}

impl<'a> From<&'a Candidate> for Odds<'a> {
    fn from(c: &'a Candidate) -> Self {
        Odds {
            hears: c.hears.as_ref(),
            why: &c.why,
            missed: c.missed,
            calls_us: c.calls_us,
            chance: c.chance,
        }
    }
}

fn fade(e: f64) -> f64 {
    // (the C library's pow, which V8 calls too)
    0.6f64.powf(e)
}

pub fn likelihood(c: Odds) -> f64 {
    if c.calls_us {
        return 0.97;
    }
    c.chance.unwrap_or_else(|| {
        c.hears.map_or(0.05, |h| h.strength) * fade((c.missed as f64 / 2.0).min(5.0))
    })
}

/// A new DXCC entity, CQ zone or state.
pub fn must_work(why: &[Why]) -> bool {
    why.iter()
        .any(|w| !w.weak() && matches!(w.kind, Kind::Entity | Kind::Zone | Kind::State))
}

/// "can probably hear us".
fn real(c: Odds) -> bool {
    c.calls_us
        || c.hears.is_some_and(|h| h.heard_near())
        || c.chance.unwrap_or(0.0) >= 0.4
        || must_work(c.why)
}

/// 0 to 100, in the order `best` picks.
pub fn score(c: Odds) -> f64 {
    let (w, p) = (award_weight(c.why), likelihood(c));
    let half = c.missed as f64 / 2.0;
    if c.calls_us {
        return 98.0 + if w != 0.0 { 2.0 } else { 0.0 };
    }
    if must_work(c.why) {
        return jsutil::round(85.0 + 10.0 * p * fade(half));
    }
    jsutil::round(if w != 0.0 && real(c) {
        40.0 * p + (30.0 + w) * fade(half)
    } else {
        60.0 * p
    })
}

pub fn pick_best(cs: &[Candidate]) -> Option<Best> {
    let mut ok: Vec<&Candidate> = cs
        .iter()
        .filter(|c| {
            let o = Odds::from(*c);
            (likelihood(o) >= FLOOR || must_work(&c.why))
                && (real(o) || c.missed == 0)
                && (c.calls_us || c.missed < GIVE_UP)
        })
        .collect();
    ok.sort_by(|a, b| {
        let (x, y) = (Odds::from(*a), Odds::from(*b));
        score(y)
            .total_cmp(&score(x))
            .then_with(|| likelihood(y).total_cmp(&likelihood(x)))
            .then_with(|| b.seq.cmp(&a.seq))
    });
    ok.first().map(|c| Best {
        call: c.call.clone(),
        seq: c.seq,
        reason: reason(c),
    })
}

/// Why it is the one.
pub fn reason(c: &Candidate) -> String {
    let w = c.why.iter().find(|x| weight(x.kind) > 0.0 && !x.weak());
    let how = if c.calls_us {
        "calling you"
    } else {
        match &c.hears {
            Some(h) if h.heard_near() => h.text.as_str(),
            _ => "",
        }
    };
    let s = [w.map_or("", |w| w.text.as_str()), how]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let mut ch = s.chars();
    match ch.next() {
        // `s[0].toUpperCase()`: the first UTF-16 unit
        Some(f) if f.len_utf16() == 1 => format!("{}{}", f.to_uppercase(), ch.as_str()),
        Some(_) => s,
        None => "Calling CQ".into(),
    }
}

/// must, worth, plain or skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Must,
    Worth,
    Plain,
    Skip,
}

pub struct TierIn<'a> {
    pub why: &'a [Why],
    pub chance: Option<f64>,
    pub missed: i64,
    pub calls_us: bool,
    pub worked_on_band: bool,
}

pub fn tier_of(c: TierIn) -> Tier {
    let big = c.why.iter().any(|w| w.big && !w.weak());
    if c.calls_us {
        return if big { Tier::Must } else { Tier::Worth };
    }
    if c.worked_on_band {
        return Tier::Skip;
    }
    if big {
        return Tier::Must;
    }
    if c.missed >= 2 || c.chance.is_some_and(|p| p < 0.25) {
        return Tier::Skip;
    }
    if c.why
        .iter()
        .any(|w| !w.weak() && !w.big && w.kind != Kind::Call)
    {
        return Tier::Worth;
    }
    if c.chance.is_some_and(|p| p >= 0.5) {
        Tier::Worth
    } else {
        Tier::Plain
    }
}

/// A grid and whether it has been contacted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GridHave {
    pub g: String,
    pub have: Have,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Have {
    No,
    OtherBand,
    Yes,
}

/// What the log already has with a call.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Worked {
    pub n: i64,
    pub last: String,
    pub bands: Vec<String>,
}

/// An optional number, written as JavaScript writes it.
pub fn num(x: Option<f64>) -> Option<Num> {
    x.map(Num)
}
