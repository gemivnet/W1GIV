//! The best evidence that a station can hear us on one band (`digital/hears.ts`, without its two queries).

use crate::geo::{LatLon, grid_to_lat_lon, path_to};
use crate::jsutil::{self, Num, number_to_string};
use indexmap::IndexMap;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Them,
    Neighbor,
    Area,
    Weak,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hears {
    pub kind: Source,
    #[serde(serialize_with = "opt_num")]
    pub snr: Option<f64>,
    #[serde(rename = "agoMin")]
    pub ago_min: Option<i64>,
    pub text: String,
    #[serde(serialize_with = "plain_num")]
    pub strength: f64,
}

fn opt_num<S: serde::Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    v.map(Num).serialize(s)
}
fn plain_num<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    Num(*v).serialize(s)
}

impl Hears {
    /// A report from them or from a neighbour of ours.
    pub fn heard_near(&self) -> bool {
        matches!(self.kind, Source::Them | Source::Neighbor)
    }
}

pub const THEM_MS: i64 = 60 * 60_000;
pub const NEAR_MS: i64 = 30 * 60_000;
const AREA_KM: f64 = 400.0;

/// A report of us: when (ms) and how strong.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct At {
    pub at: i64,
    pub snr: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Answered {
    pub at: i64,
    pub snr: Option<f64>,
    pub called: bool,
}

/// A receiver near enough in time to count for its area.
#[derive(Debug, Clone, Copy)]
pub struct Pt {
    pub pos: LatLon,
    pub at: i64,
    pub snr: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct Area {
    n: i64,
    at: i64,
    snr: Option<f64>,
}

/// Everything known about who hears us on a band.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    pub them: HashMap<String, At>,
    pub answered: HashMap<String, Answered>,
    pub near: HashMap<String, At>,
    /// By receiver, in the order first seen.
    pub rx: IndexMap<String, Pt>,
    area: HashMap<String, Option<Area>>,
}

fn ago(min: i64) -> String {
    if min < 1 {
        "just now".into()
    } else if min < 60 {
        format!("{min} min ago")
    } else {
        format!("{} h ago", jsutil::round(min as f64 / 60.0))
    }
}

fn db(n: Option<f64>) -> String {
    match n {
        None => String::new(),
        Some(n) => format!(
            " at {}{}",
            if n > 0.0 {
                "+"
            } else if n == 0.0 {
                ""
            } else {
                "-"
            },
            number_to_string(n.abs())
        ),
    }
}

/// Copying them well is worth something.
fn copy(snr: Option<f64>) -> f64 {
    match snr {
        None => 0.1,
        Some(s) if s >= -8.0 => 0.45,
        Some(s) if s >= -15.0 => 0.28,
        Some(_) => 0.12,
    }
}

impl Evidence {
    /// Receivers within 250 miles of a grid that reported us in the last 30 minutes.
    fn area_of(&mut self, grid: &str) -> Option<Area> {
        let g4 = jsutil::slice16(grid, 0, 4).to_uppercase();
        if let Some(a) = self.area.get(&g4) {
            return *a;
        }
        let mut a: Option<Area> = None;
        if let Some(p) = grid_to_lat_lon(&g4) {
            for r in self.rx.values() {
                if (r.pos.lat - p.lat).abs() > 4.0 || path_to(p, r.pos).km > AREA_KM {
                    continue;
                }
                a = Some(Area {
                    n: a.map_or(0, |a| a.n) + 1,
                    at: a.map_or(0, |a| a.at).max(r.at),
                    snr: match (a.and_then(|a| a.snr), r.snr) {
                        (None, s) => s,
                        (s, None) => s,
                        (Some(x), Some(y)) => Some(x.max(y)),
                    },
                });
            }
        }
        self.area.insert(g4, a);
        a
    }

    /// `copied`: the strength we last copied them at on this band, when we did.
    pub fn hears_for(
        &mut self,
        call: &str,
        grid: Option<&str>,
        copied: Option<f64>,
        now: i64,
    ) -> Option<Hears> {
        let min = |at: i64| jsutil::round((now - at) as f64 / 60_000.0).max(0.0) as i64;
        let rep = self.them.get(call).copied();
        let ans = self.answered.get(call).copied();
        let reported = rep.filter(|r| ans.is_none_or(|a| r.at >= a.at));
        let t = reported.or(ans.map(|a| At {
            at: a.at,
            snr: a.snr,
        }));
        if let Some(t) = t {
            let m = min(t.at);
            let base: f64 = if m <= 10 {
                0.95
            } else if m <= 30 {
                0.85
            } else {
                0.7
            };
            let strength = (base
                - if t.snr.is_some_and(|s| s < -20.0) {
                    0.15
                } else {
                    0.0
                })
            .max(0.5);
            let text = match (reported, ans) {
                (Some(_), _) => format!("heard you {}{}", ago(m), db(t.snr)),
                (None, a) => format!(
                    "{} you {}{}",
                    if a.is_some_and(|a| a.called) {
                        "called"
                    } else {
                        "answered"
                    },
                    ago(m),
                    match t.snr {
                        None => String::new(),
                        Some(s) => format!(
                            ", gave you {}{:0>2}",
                            if s < 0.0 { "-" } else { "+" },
                            number_to_string(s.abs())
                        ),
                    }
                ),
            };
            return Some(Hears {
                kind: Source::Them,
                snr: t.snr,
                ago_min: Some(m),
                text,
                strength,
            });
        }
        if let Some(n) = self.near.get(call) {
            let m = min(n.at);
            return Some(Hears {
                kind: Source::Neighbor,
                snr: n.snr,
                ago_min: Some(m),
                text: format!(
                    "heard a station in your grid square {}{}",
                    ago(m),
                    db(n.snr)
                ),
                strength: if m <= 10 { 0.6 } else { 0.5 },
            });
        }
        if let Some(a) = grid.filter(|g| !g.is_empty()).and_then(|g| self.area_of(g)) {
            return Some(Hears {
                kind: Source::Area,
                snr: a.snr,
                ago_min: Some(min(a.at)),
                text: format!(
                    "{} within 250 miles of them heard you, {}{}",
                    if a.n == 1 {
                        "a station".to_string()
                    } else {
                        format!("{} stations", a.n)
                    },
                    if a.n == 1 { "" } else { "the latest " },
                    ago(min(a.at))
                ),
                strength: jsutil::round(100.0 * (copy(copied) + 0.05)) / 100.0,
            });
        }
        copied?;
        Some(Hears {
            kind: Source::Weak,
            snr: None,
            ago_min: None,
            text: format!("only a guess: you copy them{}", db(copied)),
            strength: copy(copied),
        })
    }
}
