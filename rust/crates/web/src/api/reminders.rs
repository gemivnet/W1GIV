//! Reminders: the server keeps what to be reminded of; this tab shows browser notifications for them
//! (web/src/api/reminders.ts), and the needed-spot alerts (web/src/components/spots/alerts.ts).
use super::*;
use crate::util::*;
use leptos::prelude::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Reminder {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub at: String,
    pub lead_min: f64,
    pub detail: String,
    pub link: String,
}
pub async fn upcoming(hours: i64) -> ApiResult<Vec<Reminder>> {
    get(&format!("/api/reminders?hours={hours}")).await
}

pub fn notify_state() -> &'static str {
    if js_sys::Reflect::has(&win(), &"Notification".into()).unwrap_or(false) {
        match web_sys::Notification::permission() {
            web_sys::NotificationPermission::Granted => "granted",
            web_sys::NotificationPermission::Denied => "denied",
            _ => "default",
        }
    } else {
        "unsupported"
    }
}
pub fn ask_permission() {
    if notify_state() != "unsupported" {
        let _ = web_sys::Notification::request_permission();
    }
}
fn notify(title: &str, body: &str, tag: &str, link: String) {
    let o = web_sys::NotificationOptions::new();
    o.set_body(body);
    o.set_tag(tag);
    if let Ok(n) = web_sys::Notification::new_with_options(title, &o) {
        let n2 = n.clone();
        let cb = wasm_bindgen::closure::Closure::<dyn Fn()>::new(move || {
            let _ = win().focus();
            crate::router::go(&link);
            n2.close();
        });
        n.set_onclick(Some(wasm_bindgen::JsCast::unchecked_ref(cb.as_ref())));
        cb.forget();
    }
}

const FIRED: &str = "w1giv.reminders.fired";
fn claim(id: &str) -> bool {
    let mut f: std::collections::BTreeMap<String, f64> = local_get(FIRED)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if f.contains_key(id) {
        return false;
    }
    let cut = now_ms() - 2.0 * 86_400_000.0;
    f.retain(|_, t| *t >= cut);
    f.insert(id.to_string(), now_ms());
    local_set(FIRED, &serde_json::to_string(&f).unwrap_or_default());
    true
}
/// How far ahead the scheduler asks for reminders: the longest lead (24 h) plus its 5 minute refresh.
pub const REMINDER_WINDOW_H: i64 = 25;
pub fn due_at(r: &Reminder) -> f64 {
    js_sys::Date::parse(&r.at) - r.lead_min * 60_000.0
}

const ALERTS: &str = "w1giv.spotAlerts";
const ALERTED: &str = "w1giv.spotAlerts.shown";
pub fn spot_alerts_on() -> bool {
    local_get(ALERTS).as_deref() == Some("1")
}

/// The switch for needed-spot notifications. Turning it on asks for permission, so call it from a click.
#[derive(Clone, Copy)]
pub struct SpotAlerts {
    pub on: RwSignal<bool>,
    pub perm: RwSignal<&'static str>,
}
impl SpotAlerts {
    pub fn set(&self, v: bool) {
        if v && self.perm.get_untracked() == "default" {
            ask_permission();
            after(1500, {
                let p = self.perm;
                move || p.sset(notify_state())
            });
        }
        local_set(ALERTS, if v { "1" } else { "0" });
        self.on.set(v);
    }
}
pub fn use_spot_alerts() -> SpotAlerts {
    SpotAlerts {
        on: RwSignal::new(spot_alerts_on()),
        perm: RwSignal::new(notify_state()),
    }
}

pub const ALERT_MAX_AGE_MIN: f64 = 15.0;
pub const ALERT_EVERY_MS: f64 = 3_600_000.0;
pub const ALERT_MAX_AT_ONCE: usize = 3;
pub struct SpotAlert {
    pub key: String,
    pub title: String,
    pub body: String,
}
/// The notifications to show now, and the updated record of what was shown.
pub fn needed_alerts(
    spots: &[spots::Spot],
    rigs: &[rigs::Rig],
    shown: &std::collections::BTreeMap<String, f64>,
    now: f64,
) -> (Vec<SpotAlert>, std::collections::BTreeMap<String, f64>) {
    let mut next: std::collections::BTreeMap<String, f64> = shown
        .iter()
        .filter(|(_, at)| now - **at < ALERT_EVERY_MS)
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    let mut alerts = vec![];
    for s in spots {
        let Some(need) = s.awards.as_deref().unwrap_or(&[]).iter().find(|n| {
            n.status == "new" && n.band.is_none() && (n.award == "DXCC" || n.award == "WAS")
        }) else {
            continue;
        };
        if now - js_sys::Date::parse(&s.time) > ALERT_MAX_AGE_MIN * 60_000.0 {
            continue;
        }
        if !rigs.iter().any(|r| rigs::rig_can_work(r, &s.band, &s.mode)) {
            continue;
        }
        let key = format!("{}|{}", s.call, s.band);
        if next.contains_key(&key) {
            continue;
        }
        next.insert(key.clone(), now);
        alerts.push(SpotAlert {
            key,
            title: format!(
                "{}: {}",
                s.call,
                if need.award == "DXCC" {
                    format!("new DXCC, {}", need.name)
                } else {
                    format!("new state, {}", need.name)
                }
            ),
            body: format!("{:.3} MHz {}", s.freq / 1000.0, s.mode)
                .trim()
                .to_string(),
        });
    }
    if alerts.len() <= ALERT_MAX_AT_ONCE {
        return (alerts, next);
    }
    let body = alerts
        .iter()
        .take(6)
        .map(|a| a.title.split(':').next().unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join(", ");
    (
        vec![SpotAlert {
            key: "many".into(),
            title: format!("{} needed stations on the air", alerts.len()),
            body,
        }],
        next,
    )
}
async fn alert_spots() {
    let q = spots::SpotQuery {
        award: "DXCC,WAS".into(),
        status: "new".into(),
        limit: 200,
        ..Default::default()
    };
    let Ok(list) = spots::list(&q).await else {
        return;
    };
    if list.is_empty() {
        return;
    }
    // silent while a contest log in a "not assisted" category runs: an alert is spotting help
    let (rg, cont) = (rigs::list().await, contest::no_spotting_help().await);
    let (Ok(rg), Ok(None)) = (rg, cont) else {
        return;
    };
    let shown: std::collections::BTreeMap<String, f64> = local_get(ALERTED)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let (alerts, next) = needed_alerts(&list, &rg, &shown, now_ms());
    local_set(ALERTED, &serde_json::to_string(&next).unwrap_or_default());
    for a in alerts {
        notify(
            &a.title,
            &a.body,
            &format!("spot {}", a.key),
            "/spots".into(),
        );
    }
}

/// Runs in the app shell: fetches upcoming reminders every 5 minutes and shows a notification when each is due.
pub fn use_reminder_scheduler() {
    let show = |r: Reminder| {
        if notify_state() != "granted" || !claim(&r.id) {
            return;
        }
        let mins = ((js_sys::Date::parse(&r.at) - now_ms()) / 60_000.0).round();
        let body = [
            if mins > 0.0 {
                format!("In {mins} min")
            } else {
                "Starting now".into()
            },
            r.detail.clone(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        notify(&r.title, &body, &r.id, r.link.clone());
    };
    let tick = move || {
        leptos::task::spawn_local(async move {
            let Ok(list) = upcoming(REMINDER_WINDOW_H).await else {
                return;
            };
            let now = now_ms();
            for r in list {
                let wait = due_at(&r) - now;
                if js_sys::Date::parse(&r.at) <= now {
                    continue;
                }
                if wait <= 0.0 {
                    show(r);
                } else if wait < 6.0 * 60_000.0 {
                    after(wait as u32, move || show(r));
                }
            }
        })
    };
    tick();
    every(5 * 60_000, tick);
    // Needed spots: once a minute, and only with the switch on the Spots page turned on
    let spots_tick = || {
        if spot_alerts_on() && notify_state() == "granted" {
            leptos::task::spawn_local(alert_spots());
        }
    };
    spots_tick();
    every(60_000, spots_tick);
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SatReminder {
    pub id: i64,
    pub norad: i64,
    pub sat: String,
    pub aos: String,
    pub los: String,
    pub lead_min: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReminderSettings {
    pub nets: std::collections::BTreeMap<String, f64>,
    pub sats: Vec<SatReminder>,
}
pub async fn set_net(key: &str, lead_min: Option<i64>) -> ApiResult<Value> {
    put(
        &format!("/api/reminders/nets/{}", enc(key)),
        &serde_json::json!({ "leadMin": lead_min }),
    )
    .await
}
pub async fn settings() -> ApiResult<ReminderSettings> {
    get("/api/reminders/settings").await
}
pub async fn add_sat(
    norad: i64,
    sat: &str,
    aos: &str,
    los: &str,
    lead_min: i64,
) -> ApiResult<SatReminder> {
    post("/api/reminders/sats", &serde_json::json!({ "leadMin": lead_min, "norad": norad, "sat": sat, "aos": aos, "los": los })).await
}
pub async fn remove_sat(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/reminders/sats/{id}")).await
}
