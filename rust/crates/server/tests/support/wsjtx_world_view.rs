//! What a session's snapshot shows: the hub's own state and each listed instance's, as far as it changed.

use super::World;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use w1giv_core::jsutil::Num;
use w1giv_core::wsjtx::cqrun::RunAsked;
use w1giv_core::wsjtx::decodes;
use w1giv_core::wsjtx::slot::band_of;
use w1giv_core::wsjtx::types::{DecodeOut, Instance, Level, iso};

fn changed(last: &mut HashMap<&'static str, Value>, fields: Vec<(&'static str, Value)>) -> Value {
    let mut out = Map::new();
    for (k, v) in fields {
        if !last.get(k).is_some_and(|l| super::super::ts::same(l, &v)) {
            out.insert(k.into(), v.clone());
            last.insert(k, v);
        }
    }
    Value::Object(out)
}

impl World {
    pub(super) fn snapshot(&mut self) -> Value {
        let mut snap = Map::new();
        snap.insert("out".into(), json!(std::mem::take(&mut self.out)));
        if let Some(p) = self.poll.take() {
            snap.insert("poll".into(), p);
        }
        let hub = self.hub_fields();
        snap.insert("hub".into(), changed(&mut self.last, hub));
        for k in self.listed() {
            let fields = self.fields(&self.slots[k].inst);
            let s = &mut self.slots[k];
            snap.insert(format!("i:{}", s.inst.id), changed(&mut s.last, fields));
        }
        Value::Object(snap)
    }

    fn id_of(&self, born: u64) -> Option<&str> {
        self.slots
            .iter()
            .find(|s| s.inst.born == born)
            .map(|s| s.inst.id.as_str())
    }

    fn hub_fields(&self) -> Vec<(&'static str, Value)> {
        let a = &self.audio;
        vec![
            (
                "enable",
                json!([
                    self.enable_at.is_some(),
                    self.enable_for.as_ref().and_then(|f| self.id_of(f.born)),
                    self.enable_for.as_ref().map(|f| &f.call)
                ]),
            ),
            (
                "restart",
                json!([self.restart.at, self.restart.sent, self.restart.resume_cq]),
            ),
            (
                "audio",
                json!([a.volume.map(Num), a.changed_at, a.from.map(Num), a.reason]),
            ),
            (
                "move",
                json!(
                    self.move_ask
                        .as_ref()
                        .map(|(_, m)| json!([self.id_of(m.born), Num(m.df)]))
                ),
            ),
        ]
    }

    fn fields(&self, i: &Instance) -> Vec<(&'static str, Value)> {
        let f = |x: Option<f64>| x.filter(|v| v.is_finite()).map(Num);
        let nums = |x: &[f64]| x.iter().map(|&v| Num(v)).collect::<Vec<_>>();
        let level = |l: Option<Level>| l.map(|l| if l == Level::Bad { "bad" } else { "warn" });
        vec![
            ("stops", json!(i.stops)),
            ("haltSent", json!(f(i.halt_sent))),
            ("stoppedAt", json!(f(i.stopped_at))),
            ("noColdAt", json!(f(i.no_cold_at))),
            ("watchSince", json!(f(i.watch_since))),
            (
                "tries",
                json!(i.tries.as_ref().map(|t| json!([t.key, t.n, t.stopped, t.off, t.manual, f(t.tx_end)]))),
            ),
            (
                "wait",
                json!(i.wait.as_ref().map(|w| json!([w.dx, w.since, w.until, w.last, w.replied]))),
            ),
            ("tried", json!(i.tried.iter().collect::<Vec<_>>())),
            ("busyDx", json!(i.busy_dx)),
            ("deadTx", json!(i.dead_tx)),
            (
                "notices",
                json!(i.notices.iter().map(|n| json!([n.text, level(n.level), n.at])).collect::<Vec<_>>()),
            ),
            (
                "sent",
                json!(i.sent.iter().map(|s| json!([s.utc, s.message, s.df, s.at])).collect::<Vec<_>>()),
            ),
            ("bandSince", json!(i.band_since)),
            ("jobBand", json!(i.job_band)),
            ("dialSince", json!(f(i.dial_since))),
            ("lastDecodeAt", json!(f(i.last_decode_at))),
            (
                "txAcc",
                json!(i.tx_acc.as_ref().map(|a| json!([a.start, a.band, Num(a.freq), a.mode, a.msg, f(a.watts), nums(&a.swr), nums(&a.fwd), nums(&a.alc)]))),
            ),
            (
                "meter",
                json!(i.meter.as_ref().map(|m| json!([m.at, f(m.swr), f(m.peak_swr), f(m.fwd), f(m.alc), m.band, f(m.set_w), m.samples.len()]))),
            ),
            ("answeredUtc", json!(i.answered_utc)),
            (
                "autoReplies",
                json!(i.auto_replies.as_ref().filter(|a| !a.dx.is_empty()).map(|a| json!([a.dx, a.n]))),
            ),
            ("siteCq", json!(i.site_cq)),
            (
                "run",
                json!(i.run.as_ref().map(|r| json!([r.text, Num(r.dial_hz), r.mode, r.since, r.asked_at,
                    if r.asked == RunAsked::Cq { "cq" } else { "answer" }, r.gave_up, r.busy, r.dropped]))),
            ),
            ("answered", json!(i.answered.as_ref().map(|a| json!([a.call, a.at])))),
            ("asked", json!(i.asked.as_ref().map(|a| json!([a.cq, a.call, a.at])))),
            (
                "queued",
                json!(i.queued.as_ref().map(|q| json!([q.call, q.band, q.at, q.d.seq, q.busy_since, q.told, f(Some(q.click_at)), q.stops]))),
            ),
            ("lastTx", json!(i.last_tx.as_ref().map(|l| json!([l.start, l.end, l.message])))),
            (
                "addressed",
                json!(i.addressed.iter().map(|(k, c)| json!([k, { "call": c.call, "band": c.band, "at": c.at, "utc": c.utc, "snr": c.snr, "message": c.message }])).collect::<Vec<_>>()),
            ),
            ("seen", json!(i.seen.iter().collect::<Vec<_>>())),
            (
                "power60",
                json!(i.power60.map(|p| json!([p.rid, f(p.watts), p.at]))),
            ),
            ("shift", json!(i.shift)),
            ("shiftAt", json!(f(i.shift_at))),
            ("last60", json!(f(i.last60))),
            ("lastPriv", json!(f(i.last_priv))),
            ("nDecodes", json!(i.decodes.len())),
            ("decode", json!(i.decodes.last().map(DecodeOut::to_json))),
            ("outside", json!(i.outside)),
            (
                "view",
                json!([
                    decodes::stalled_s(i, self.now),
                    decodes::callers(i, i.status.as_ref().map(|s| band_of(s.dial_hz)).as_deref(), self.now)
                        .iter()
                        .map(|c| json!({ "call": c.call, "at": iso(c.at), "utc": c.utc, "snr": c.snr, "message": c.message }))
                        .collect::<Vec<_>>()
                ]),
            ),
        ]
    }
}
