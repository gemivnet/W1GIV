//! Who each call is (name, place), for the band activity list and the logbook (`whoFor`, `pumpWho`). What the cache holds
//! is answered at once; the rest is looked up in the background, one at a time, a second after each real query.

use super::hub::{Hub, guarded};
use super::rig_lease::lk;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar};
use std::time::Duration;
use w1giv_core::wsjtx::logged::{LookupName, Who, who_of};

#[derive(Default)]
struct Names {
    /// None: looked up and nobody there.
    known: HashMap<String, Option<Who>>,
    queue: VecDeque<String>,
    queued: HashSet<String>,
}

#[derive(Default)]
pub struct WhoState {
    names: Mutex<Names>,
    more: Condvar,
    running: AtomicBool,
    stopped: AtomicBool,
}

/// The most calls remembered before the list starts again.
const MOST: usize = 5000;

fn of(result: &Value) -> Option<Who> {
    let t = |k: &str| result.get(k).and_then(Value::as_str);
    who_of(&LookupName {
        name: t("name"),
        city: t("city"),
        state: t("state"),
        entity: t("entity"),
        dxcc: result.get("dxcc").and_then(Value::as_f64),
        country: t("country"),
        lat: result.get("lat").and_then(Value::as_f64),
        lon: result.get("lon").and_then(Value::as_f64),
    })
}

impl WhoState {
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.more.notify_all();
    }
}

impl Hub {
    /// Blocking (it may read the log): not under the state lock.
    pub fn who_for(self: &Arc<Self>, call: &str) -> Option<Who> {
        {
            let n = lk(&self.who.names);
            if let Some(v) = n.known.get(call) {
                return v.clone();
            }
            if self.app.settings.var("W1GIV_WSJTX_WHO") == Some("off") || n.queued.contains(call) {
                return None;
            }
        }
        let had = self
            .app
            .db
            .ready()
            .and_then(|c| crate::routes::lookup::lookup_cached(&self.app, &c, call));
        let mut n = lk(&self.who.names);
        let found = had.as_ref().and_then(|(r, _)| of(r));
        if had.is_some() {
            n.known.insert(call.into(), found.clone());
        }
        if had.is_none_or(|(_, stale)| stale) && n.queued.insert(call.into()) {
            n.queue.push_back(call.into());
            drop(n);
            self.start_who();
            self.who.more.notify_one();
        }
        found
    }

    fn start_who(self: &Arc<Self>) {
        if self.who.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("wsjtx-who".into())
            .spawn(move || me.who_loop());
        if let Err(e) = spawned {
            eprintln!("wsjtx: the name lookups did not start: {e}");
            self.who.running.store(false, Ordering::SeqCst);
        }
    }

    fn who_loop(self: Arc<Self>) {
        while !self.who.stopped.load(Ordering::SeqCst) {
            let call = {
                let mut n = lk(&self.who.names);
                loop {
                    if self.who.stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    if let Some(c) = n.queue.pop_front() {
                        break c;
                    }
                    n = self.who.more.wait(n).unwrap_or_else(|e| e.into_inner());
                }
            };
            let mut pause = false;
            guarded("a name lookup", || pause = self.look_up_name(&call));
            lk(&self.who.names).queued.remove(&call);
            if pause {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }

    /// Whether the query earns the pause.
    fn look_up_name(&self, call: &str) -> bool {
        let app = self.app.clone();
        let result = self.rt.block_on(async {
            if let Some(v) = crate::routes::lookup::lookup_value(&app, call, false).await {
                return Some(v);
            }
            // only the TypeScript server can ask for this one
            let base = app.proxy.base().trim_end_matches('/').to_string();
            let url = format!("{base}/api/lookup/{}", call.replace('/', "%2F"));
            let r = app
                .http()
                .get(url)
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .ok()?;
            r.status().is_success().then_some(())?;
            r.json::<Value>().await.ok()
        });
        let mut n = lk(&self.who.names);
        if n.known.len() > MOST {
            n.known.clear();
        }
        let Some(result) = result else {
            n.known.entry(call.into()).or_insert(None);
            return true;
        };
        n.known.insert(call.into(), of(&result));
        result["sources"].as_array().is_some_and(|s| {
            s.iter().any(|x| {
                matches!(x["source"].as_str(), Some("qrz" | "callook"))
                    && x["status"] != "skipped"
                    && x.get("cachedAt").is_none()
            })
        })
    }
}
