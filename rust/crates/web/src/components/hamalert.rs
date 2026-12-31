//! Your HamAlert alerts on every page: one poll for the whole app (the spots of source `hamalert`, every 10 s, only while
//! the server says the feed is on), a sound and a notice for each new one, and the calls for Digital's flag. What was
//! there when the page opened makes no sound.
use crate::api::spots::{self, Spot, SpotQuery};
use crate::components::digital::alerts::{
    AlertGate, AlertKind, claim_alert, load_alerts, notify_hidden, play_tone,
};
use crate::util::{every, now_ms};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The HamAlert spots now listed, newest first.
#[derive(Clone, Copy)]
pub struct HamAlerts(pub RwSignal<Vec<Spot>>);

/// A spot as one alert: the same call, band and minute is the same alert.
fn key(s: &Spot) -> String {
    format!(
        "{}|{}|{}",
        s.call,
        s.band,
        s.time.get(..16).unwrap_or(&s.time)
    )
}

/// Calls to look a decode up by: the call as sent and, for K1ABC/P or EA8/K1ABC, its longest part.
pub fn call_keys(call: &str) -> Vec<String> {
    let c = call.trim().to_uppercase();
    let base = c
        .split('/')
        .max_by_key(|p| p.len())
        .unwrap_or("")
        .to_string();
    if base.is_empty() || base == c {
        vec![c]
    } else {
        vec![c, base]
    }
}

/// The HamAlert spots by call (both keys of [`call_keys`]), the newest of each.
pub fn by_call(list: &[Spot]) -> HashMap<String, Spot> {
    let mut m = HashMap::new();
    for s in list {
        for k in call_keys(&s.call) {
            m.entry(k).or_insert_with(|| s.clone());
        }
    }
    m
}

/// The words of a notice: "14.074 MHz FT8, US-0001 Invented Park: comment".
pub fn alert_text(s: &Spot) -> String {
    let mut t = format!(
        "{} MHz",
        crate::components::digital::logic::num(s.freq / 1000.0)
    );
    if !s.mode.is_empty() {
        t += &format!(" {}", s.mode);
    }
    if let Some(p) = &s.park {
        t += &format!(", {p}");
        if let Some(n) = &s.park_name {
            t += &format!(" {n}");
        }
    }
    if !s.comment.is_empty() {
        t += &format!(": {}", s.comment);
    }
    t
}

/// Mounted once, in the shell.
pub fn provide_hamalerts() {
    let list = RwSignal::new(Vec::<Spot>::new());
    provide_context(HamAlerts(list));
    let on = RwSignal::new(false);
    let seen: Rc<RefCell<Option<HashSet<String>>>> = Rc::new(RefCell::new(None));
    let gate = Rc::new(RefCell::new(AlertGate::default()));
    let busy = Rc::new(Cell::new(false));
    let check = move || {
        spawn_local(async move {
            if let Ok(s) = spots::status().await {
                on.try_set(s.sources.get("hamalert").is_some_and(|x| x.enabled));
            }
        })
    };
    check();
    every(30_000, check);
    let load = move || {
        if !on.get_untracked() {
            if !list.with_untracked(Vec::is_empty) {
                list.try_set(vec![]);
            }
            return;
        }
        if busy.replace(true) {
            return;
        }
        let (seen, gate, busy) = (seen.clone(), gate.clone(), busy.clone());
        spawn_local(async move {
            let q = SpotQuery {
                source: Some(vec!["hamalert".into()]),
                limit: 200,
                ..Default::default()
            };
            let got = spots::list(&q).await;
            busy.set(false);
            let Ok(got) = got else { return };
            let fresh: Vec<Spot> = {
                let mut s = seen.borrow_mut();
                match s.as_mut() {
                    // the first look: what is already there is not news
                    None => {
                        *s = Some(got.iter().map(key).collect());
                        vec![]
                    }
                    Some(s) => got.iter().filter(|x| s.insert(key(x))).cloned().collect(),
                }
            };
            list.try_set(got);
            let settings = load_alerts();
            let i = crate::components::digital::alerts::ALERT_KINDS
                .iter()
                .position(|k| *k == AlertKind::HamAlert)
                .unwrap_or(0);
            if fresh.is_empty() || !settings.on[i] {
                return;
            }
            let now = now_ms();
            let mut said = vec![];
            for s in fresh {
                // the same station on the same band says it once in a while, however often HamAlert sends it
                if gate.borrow_mut().ask(
                    AlertKind::HamAlert,
                    &format!("{}|{}", s.call, s.band),
                    now,
                ) {
                    said.push(s);
                }
            }
            for s in said {
                if claim_alert(vec![format!("hamalert|{}", key(&s))]).await {
                    play_tone(AlertKind::HamAlert, settings.volume);
                    notify_hidden(
                        &format!("HamAlert: {}", s.call),
                        &alert_text(&s),
                        &format!("hamalert-{}", s.call),
                    );
                }
            }
        })
    };
    let load2 = load.clone();
    Effect::new(move |_| {
        if on.get() {
            load2();
        }
    });
    every(10_000, load);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys() {
        assert_eq!(call_keys("k1abc/p"), vec!["K1ABC/P", "K1ABC"]);
        assert_eq!(call_keys("EA8/K1ABC"), vec!["EA8/K1ABC", "K1ABC"]);
        assert_eq!(call_keys("N0CALL"), vec!["N0CALL"]);
    }
}
