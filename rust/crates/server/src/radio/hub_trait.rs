//! What the radio half asks of the link ([`super::Hub`]; `rigHooks` of the TypeScript, and the calls of `tune.ts` and
//! the analyzer).

use super::hub::Hub;
use super::{Hub as RadioSide, WsjtxStatus};
use std::time::Duration;
use w1giv_core::wsjtx::Outgoing;
use w1giv_core::wsjtx::types::Level;

/// An instance whose radio may still be keyed: heard in the last 20 s, with Enable Tx on or transmitting.
const QUIET_HEARD_MS: f64 = 20_000.0;
const TUNED_AWAY: &str = "Transmit stopped: the radio was tuned somewhere else.";
const STILL_ON: &str = "WSJT-X, which is still set to transmit,";

impl Hub {
    fn still_on(&self) -> Vec<u64> {
        self.look(|i, cx| {
            i.listed()
                .into_iter()
                .map(|k| &i.slots[k].inst)
                .filter(|x| {
                    cx.now - x.last_seen < QUIET_HEARD_MS
                        && x.status
                            .as_ref()
                            .is_some_and(|s| s.tx_enabled || s.transmitting)
                })
                .map(|x| x.born)
                .collect()
        })
    }
}

impl RadioSide for Hub {
    fn settings_saved(&self) {
        self.read_allow();
    }

    fn held_reason(&self, for_wsjtx: bool) -> Option<String> {
        self.hold_reason(for_wsjtx)
    }

    fn calls(&self) -> u64 {
        super::rig_lease::lk(&self.inner).calls
    }

    fn quiet(&self, rig: i64) -> Result<(), String> {
        // nothing to stop for a rig that is not the active one; unknown counts as the active one
        let active = super::active_rig(&self.app).ok();
        if active.is_some_and(|a| a != Some(rig)) {
            return Ok(());
        }
        self.with(|i, cx, _| i.job_took_radio(cx));
        if self.still_on().is_empty() {
            return Ok(());
        }
        for born in self.still_on() {
            self.with(|i, cx, _fx| {
                if let Some(k) = i.by_born(born) {
                    i.stop(cx, k, false);
                    i.note(k, cx.now, TUNED_AWAY, None);
                }
            });
        }
        for _ in 0..30 {
            if self.still_on().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if self.still_on().is_empty() {
            Ok(())
        } else {
            Err(STILL_ON.into())
        }
    }

    fn power_set(&self, rig: i64) {
        if super::active_rig(&self.app).ok().flatten() != Some(rig) {
            return;
        }
        let v = {
            let mut i = super::rig_lease::lk(&self.inner);
            i.boost.operator_set();
            i.boost.stored()
        };
        let _ = super::state_set(&self.app, "wsjtx.boosted", &v);
    }

    fn crowded(&self) -> bool {
        self.look(|i, cx| i.crowded(cx.now))
    }

    fn status(&self) -> Option<WsjtxStatus> {
        self.look(|i, cx| {
            i.listed().into_iter().find_map(|k| {
                let x = &i.slots[k].inst;
                let s = x
                    .status
                    .as_ref()
                    .filter(|_| cx.now - x.last_seen < 15_000.0)?;
                Some(WsjtxStatus {
                    mode: s.mode.clone(),
                    dial_hz: s.dial_hz,
                    transmitting: s.transmitting,
                })
            })
        })
    }

    fn transmitting(&self) -> bool {
        self.look(|i, _| {
            i.listed().into_iter().any(|k| {
                i.slots[k]
                    .inst
                    .status
                    .as_ref()
                    .is_some_and(|s| s.transmitting)
            })
        })
    }

    fn on_air(&self) -> Option<&'static str> {
        self.look(|i, cx| {
            let live: Vec<_> = i
                .listed()
                .into_iter()
                .map(|k| &i.slots[k].inst)
                .filter(|x| cx.now - x.last_seen < QUIET_HEARD_MS)
                .filter_map(|x| x.status.as_ref())
                .collect();
            if live.iter().any(|s| s.transmitting) {
                return Some("WSJT-X is transmitting");
            }
            live.iter()
                .any(|s| s.tx_enabled)
                .then_some("WSJT-X has Enable Tx on")
        })
    }

    fn halt_auto(&self) {
        self.with(|i, cx, _| {
            for k in i.listed() {
                if i.slots[k]
                    .inst
                    .status
                    .as_ref()
                    .is_some_and(|s| s.tx_enabled)
                {
                    let _ = i.send(cx, k, &Outgoing::HaltTx { auto_only: true });
                }
            }
        });
    }

    fn hold_tx(&self, reason: &str, ms: u64) {
        #[allow(clippy::cast_precision_loss)]
        let ms = ms as f64;
        self.with(|i, cx, _| i.hold_tx(cx, reason, ms));
    }

    fn release_tx(&self) {
        super::rig_lease::lk(&self.inner).hold = None;
    }

    fn note(&self, text: &str, level: Option<&str>) {
        let level = match level {
            Some("warn") => Some(Level::Warn),
            Some("bad") => Some(Level::Bad),
            _ => None,
        };
        self.with(|i, cx, _| {
            for k in i.listed() {
                i.note(k, cx.now, text, level);
            }
        });
    }
}
