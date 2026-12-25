//! Power boost (`src/features/boost.ts`): when a station has not copied our report and it has to go out again, the
//! radio's power is doubled, up to 50 W, before the repeat, and put back when that contact ends. It only changes a
//! setting: it never keys anything.
//!
//! The hub keeps the timer [`Boost::on_status`] asks for, writes [`Boost::active`] to state `wsjtx.boosted` whenever it
//! changes ([`Boost::stored`]), and does the radio reads and writes.

use super::slot::band_of;
use super::text::{bare, is_final, is_r_report, split_ws, words};
use super::types::{Instance, Status};
use crate::jsutil;
use crate::rules60::is_60m;
use serde::{Deserialize, Serialize};

pub const BOOST_BANDS: [&str; 7] = ["40M", "30M", "20M", "17M", "15M", "12M", "10M"];
pub const BOOST_MAX_W: f64 = 50.0;

/// The power for the repeat, or None when there is nothing worth raising.
pub fn boost_to(watts: f64) -> Option<f64> {
    let w = BOOST_MAX_W.min(jsutil::round(watts * 2.0));
    (watts >= 1.0 && w >= watts * 1.2).then_some(w)
}

/// State `wsjtx.boost`: '0' turns it off.
pub fn boost_on(state: Option<&str>) -> bool {
    state != Some("0")
}

/// The radio.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RadioNow {
    pub online: bool,
    pub band: String,
    pub hz: f64,
    pub ptt: bool,
    pub watts: Option<f64>,
    /// The share of full power set, 0..1.
    pub level: Option<f64>,
}

/// Our report as it went out.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportSent {
    pub dx: String,
    pub band: String,
    pub r: bool,
    pub at: f64,
}

/// A boost in force.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Active {
    pub rid: i64,
    pub from: f64,
    pub to: f64,
    /// Shares of full power, before and during.
    pub level: f64,
    pub raised: f64,
    pub inst: String,
    pub dx: String,
    pub band: String,
    pub at: f64,
    #[serde(rename = "idleAt", default, skip_serializing_if = "Option::is_none")]
    pub idle_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<bool>,
}

/// What a Status asks of the hub.
#[derive(Debug, Clone, PartialEq)]
pub enum BoostStep {
    Nothing,
    /// Our report is going out: drop any timer for this instance, then call [`Boost::raise_due`] and the rest after
    /// `in_ms` (the last moment before our next slot). `in_ms` None: only drop the timer.
    Report {
        in_ms: Option<f64>,
    },
    /// Enable Tx on again by hand: try to raise now.
    Raise,
}

/// The boost's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Boost {
    /// Reports that went out, by instance id, in the order first sent.
    pub sent: indexmap::IndexMap<String, ReportSent>,
    pub active: Option<Active>,
    /// "dx|band" the operator set the power for himself.
    pub hands_off: String,
}

impl Boost {
    /// From state `wsjtx.boosted`: one in force across a restart is put back. Err: something is stored that cannot be
    /// read. The radio may then still be at the raised power, so the hub says so to the operator (the TypeScript says
    /// nothing) and goes on with [`Boost::default`].
    pub fn restored(stored: Option<&str>) -> Result<Boost, String> {
        let active: Option<Active> = match stored.filter(|s| !s.is_empty()) {
            Some(s) => serde_json::from_str(s).map_err(|e| e.to_string())?,
            None => None,
        };
        Ok(Boost {
            active: active.map(|a| Active {
                end: Some(true),
                ..a
            }),
            ..Boost::default()
        })
    }

    /// The text for state `wsjtx.boosted`.
    pub fn stored(&self) -> String {
        self.active
            .as_ref()
            .and_then(|a| jsutil::to_json(a).ok())
            .unwrap_or_default()
    }

    /// Every WSJT-X status: notes our reports as they go out.
    pub fn on_status(
        &mut self,
        inst: &str,
        prev: Option<&Status>,
        st: &Status,
        now: f64,
    ) -> BoostStep {
        if st.transmitting && !prev.is_some_and(|p| p.transmitting) {
            self.sent.shift_remove(inst);
            let none = BoostStep::Report { in_ms: None };
            let w = words(&st.tx_message);
            let dx = bare(&st.dx_call);
            let last = w[w.len() - 1].as_str();
            let r = is_r_report(last);
            if dx.is_empty()
                || w.len() != 3
                || bare(&w[0]) != dx
                || !(r || super::text::is_report(last))
            {
                return none;
            }
            let pm = st.period_ms();
            // started late: not hearing half a report says nothing about our power
            if now % pm > pm / 6.0 {
                return none;
            }
            let band = band_of(st.dial_hz);
            self.sent.insert(
                inst.into(),
                ReportSent {
                    dx,
                    band,
                    r,
                    at: now,
                },
            );
            return BoostStep::Report {
                in_ms: Some((now / pm).floor() * pm + 2.0 * pm - 900.0 - now),
            };
        }
        if !st.transmitting && st.tx_enabled && prev.is_some_and(|p| !p.tx_enabled) {
            return BoostStep::Raise;
        }
        BoostStep::Nothing
    }

    /// Their last message, if it came after our report, shows they copied it.
    fn copied(inst: &Instance, s: &ReportSent) -> bool {
        let Some(a) = inst.addressed.get(&format!("{}|{}", s.dx, s.band)) else {
            return false;
        };
        if a.at < s.at {
            return false;
        }
        let up = a.message.to_uppercase();
        let last = split_ws(&up).last().copied().unwrap_or("");
        is_final(last) || (!s.r && is_r_report(last))
    }

    /// The report now has to go out again, so far as `inst` shows. `replying`: the server is about to send it itself.
    pub fn raise_due(&self, inst: &Instance, replying: bool, held: bool, now: f64) -> bool {
        let (Some(s), Some(t)) = (self.sent.get(&inst.id), &inst.status) else {
            return false;
        };
        !t.transmitting
            && (replying || t.tx_enabled)
            && bare(&t.dx_call) == s.dx
            && band_of(t.dial_hz) == s.band
            && now - s.at < 180_000.0
            && self.hands_off != format!("{}|{}", s.dx, s.band)
            && !held
            && !Self::copied(inst, s)
    }

    /// Whether to read the radio for a raise. `warn`: the SWR that earns a warning.
    pub fn may_raise(
        &self,
        inst: &Instance,
        on: bool,
        replying: bool,
        held: bool,
        warn: f64,
        now: f64,
    ) -> bool {
        let Some(s) = self.sent.get(&inst.id) else {
            return false;
        };
        if inst.status.is_none() || self.active.is_some() || !on {
            return false;
        }
        if !BOOST_BANDS.contains(&s.band.as_str()) || !self.raise_due(inst, replying, held, now) {
            return false;
        }
        // a mismatch is no place for more power
        !inst
            .meter
            .as_ref()
            .is_some_and(|m| m.band.to_uppercase() == s.band && m.peak_swr.unwrap_or(0.0) >= warn)
    }

    /// The radio has been read: the boost to set (already in [`Boost::active`], to be stored before the radio is
    /// told). `s`: the report as it was before the read (another one since ends this). `due`: [`Boost::raise_due`]
    /// still.
    pub fn raise(
        &mut self,
        inst: &str,
        s: &ReportSent,
        rid: i64,
        r: &RadioNow,
        due: bool,
        now: f64,
    ) -> Option<Active> {
        if self.sent.get(inst) != Some(s) {
            return None;
        }
        let watts = r.watts?;
        let level = r.level.filter(|l| *l != 0.0 && !l.is_nan())?;
        if !r.online || r.ptt || r.band != s.band || !due {
            return None;
        }
        let to = boost_to(watts).filter(|t| *t != 0.0)?;
        let a = Active {
            rid,
            from: watts,
            to,
            level,
            raised: level * (to / watts),
            inst: inst.into(),
            dx: s.dx.clone(),
            band: s.band.clone(),
            at: now,
            idle_at: None,
            end: None,
        };
        self.active = Some(a.clone());
        Some(a)
    }

    /// The note once the radio has taken it.
    pub fn raised_note(a: &Active) -> String {
        format!(
            "{} has not copied your report: power up from {} to {} W for this contact.",
            a.dx,
            jsutil::number_to_string(jsutil::round(a.from)),
            jsutil::number_to_string(a.to)
        )
    }

    /// Once a second: whether the contact is over and the power is to go back (it stays so once said).
    pub fn over(&mut self, inst: Option<&Instance>, on: bool, now: f64) -> bool {
        let Some(a) = &mut self.active else {
            return false;
        };
        if a.end == Some(true) {
            return true;
        }
        let over = (|| {
            let Some((inst, st)) = inst.and_then(|i| i.status.as_ref().map(|s| (i, s))) else {
                return true;
            };
            if now - inst.last_seen > 40_000.0 || now - a.at > 600_000.0 || !on {
                return true;
            }
            if bare(&st.dx_call) != a.dx
                || band_of(st.dial_hz) != a.band
                || jsutil::trim(&st.tx_message)
                    .to_uppercase()
                    .starts_with("CQ ")
            {
                return true;
            }
            let waiting = inst
                .wait
                .as_ref()
                .is_some_and(|w| w.dx == a.dx && now <= w.until);
            if st.tx_enabled || st.transmitting || waiting {
                a.idle_at = None;
                return false;
            }
            let since = *a.idle_at.get_or_insert(now);
            now - since >= 3_000.0
        })();
        a.end = Some(over);
        over
    }

    /// The radio read for putting the power back: the watts to set, or None. Calls [`Boost::done`] itself when there
    /// is nothing to do.
    pub fn restore(
        &mut self,
        r: &RadioNow,
        watts_at: impl FnOnce(i64, f64, f64) -> Option<f64>,
    ) -> Option<f64> {
        let a = self.active.as_ref()?;
        if !r.online || r.ptt {
            return None;
        }
        let level = r.level?;
        // somebody else has set the power since (the radio's knob, the 60 m rules): that stands
        if (level - a.raised).abs() > 0.02 || is_60m(r.hz) {
            self.done();
            return None;
        }
        let w = watts_at(a.rid, a.level, r.hz);
        if w.is_none() {
            self.done();
        }
        w
    }

    pub fn restored_note(watts: f64) -> String {
        format!(
            "Power back to {} W.",
            jsutil::number_to_string(jsutil::round(watts))
        )
    }

    /// The boost is gone.
    pub fn done(&mut self) {
        self.active = None;
    }

    /// Halt: the timers go (the hub drops them) and the power goes back.
    pub fn halted(&mut self) {
        self.sent.clear();
        if let Some(a) = &mut self.active {
            a.end = Some(true);
        }
    }

    /// The operator set the power: his number stands, for the rest of this contact too.
    pub fn operator_set(&mut self) {
        self.hands_off = match (&self.active, self.sent.values().next_back()) {
            (Some(a), _) => format!("{}|{}", a.dx, a.band),
            (None, Some(s)) => format!("{}|{}", s.dx, s.band),
            _ => String::new(),
        };
        self.active = None;
    }
}
