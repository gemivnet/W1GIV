//! The words on the status card and the sync banner (web/src/status.ts).
use crate::util::*;
use serde_json::Value;

/// How the server words contacts that were sent and not answered (`WAITING_WORDS` in src/sync.ts).
const WAITING: &str = "waiting for LoTW to show them";
/// How it words those that have had their tries: until the nightly sync a run only looks.
pub const NIGHTLY: &str = "sent again by the nightly sync";
fn meaning(u: &Value) -> &str {
    u.get("meaning").and_then(|m| m.as_str()).unwrap_or("")
}

/// What an upload did, in a sentence or two (POST /api/sync's answer).
pub fn sync_line(r: &Value) -> String {
    let ups: Vec<&Value> = r
        .get("uploads")
        .and_then(|u| u.as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let b = |u: &Value, k: &str| u.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let c = |u: &Value| u.get("count").and_then(|x| x.as_i64()).unwrap_or(0);
    let sent: i64 = ups
        .iter()
        .filter(|u| b(u, "sent") && b(u, "ok"))
        .map(|u| c(u))
        .sum();
    let stuck: Vec<&&Value> = ups
        .iter()
        .filter(|u| !b(u, "sent") || !b(u, "ok"))
        .collect();
    let g = |p: &str, k: &str| {
        r.get(p)
            .and_then(|x| x.get(k))
            .and_then(|x| x.as_i64())
            .unwrap_or(0)
    };
    let qsl = g("pull", "newQsls") + g("confirm", "newQsls");
    let added = g("pull", "newToLog") + g("confirm", "newToLog");
    let mut out: Vec<String> = vec![if sent > 0 {
        format!("{sent} QSO{} uploaded to LoTW.", plural(sent, "", "s"))
    } else if !stuck.is_empty() {
        String::new()
    } else {
        "Nothing new to upload to LoTW.".into()
    }];
    for u in &stuck {
        out.push(format!(
            "{} QSO{}{} {}.",
            c(u),
            plural(c(u), "", "s"),
            if meaning(u).starts_with(WAITING) {
                ""
            } else {
                " not sent:"
            },
            meaning(u)
        ));
    }
    out.push(if qsl > 0 {
        format!("{qsl} new confirmation{}.", plural(qsl, "", "s"))
    } else {
        "No new confirmations.".into()
    });
    if added > 0 {
        out.push(format!(
            "{added} QSO{} from LoTW added to your log.",
            plural(added, "", "s")
        ));
    }
    if !b(r, "ok") && stuck.is_empty() {
        out.push("Some earlier uploads never reached LoTW: they are queued again.".into());
    }
    out.into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Feed {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub ok_at: Option<String>,
    pub error: Option<String>,
    pub stale: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    pub tone: &'static str,
    pub text: String,
    pub linked: bool,
}
fn w(tone: &'static str, text: impl Into<String>, linked: bool) -> Words {
    Words {
        tone,
        text: text.into(),
        linked,
    }
}
/// "just now", "5 min ago", "3 h ago", "2 days ago".
fn since(iso: &str) -> String {
    let s = ((now_ms() - js_sys::Date::parse(iso)) / 1000.0).max(0.0);
    if s < 90.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{} min ago", (s / 60.0).round())
    } else if s < 129_600.0 {
        format!("{} h ago", (s / 3600.0).round())
    } else {
        format!("{} days ago", (s / 86_400.0).round())
    }
}
fn qsos_(x: i64) -> String {
    format!("{} new QSO{}", n(x), if x == 1 { "" } else { "s" })
}
fn to_send(x: i64) -> String {
    format!("{} QSO{} to send", n(x), if x == 1 { "" } else { "s" })
}
fn hhmm(iso: &str) -> String {
    iso.chars().skip(11).take(5).collect()
}

pub fn lotw_words(st: &crate::api::Status, feeds: &[Feed]) -> Words {
    let waiting: i64 = st.stations.iter().map(|s| s.to_upload).sum();
    let wt = if waiting > 0 {
        format!(", {} waiting", qsos_(waiting))
    } else {
        String::new()
    };
    let Some(s) = &st.last_sync else {
        return w(
            if waiting > 0 { "warn" } else { "off" },
            format!("LoTW: not synced yet{wt}"),
            true,
        );
    };
    let ups: Vec<&Value> = s
        .result
        .as_ref()
        .and_then(|r| r.get("uploads"))
        .and_then(|u| u.as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if !s.ok {
        let look = !ups.is_empty() && ups.iter().all(|u| meaning(u).contains(NIGHTLY));
        let word = if look { "looking" } else { "trying" };
        let again = st
            .retry
            .as_ref()
            .and_then(|r| r.get("at"))
            .and_then(|a| a.as_str())
            .filter(|a| js_sys::Date::parse(a) > now_ms())
            .map(|a| format!(", {word} again at {} UTC", hhmm(a)))
            .unwrap_or_default();
        return w(
            "bad",
            format!("LoTW: failed {}{wt}{again}", since(&s.finished)),
            true,
        );
    }
    let held: i64 = ups
        .iter()
        .filter(|u| meaning(u).starts_with(WAITING))
        .map(|u| u.get("count").and_then(|x| x.as_i64()).unwrap_or(0))
        .sum();
    if held > 0 && waiting > 0 {
        let more = if waiting > held {
            format!(", {} waiting", qsos_(waiting - held))
        } else {
            String::new()
        };
        return w(
            "ok",
            format!(
                "LoTW: {} QSO{} {WAITING}{more}, synced {}",
                n(held),
                if held == 1 { "" } else { "s" },
                since(&s.finished)
            ),
            true,
        );
    }
    if feeds.iter().any(|f| f.id == "lotw" && f.stale) {
        return w(
            "warn",
            format!("LoTW: last synced {}{wt}", since(&s.finished)),
            true,
        );
    }
    // a QSO logged today waits for tonight's upload: normal, so no warning
    w(
        "ok",
        if waiting > 0 {
            format!(
                "LoTW: {} waiting, synced {}",
                qsos_(waiting),
                since(&s.finished)
            )
        } else {
            format!("LoTW: all sent, synced {}", since(&s.finished))
        },
        true,
    )
}
pub fn qrz_words(z: &crate::api::qrz::QrzState) -> Words {
    let books: Vec<_> = z.stations.iter().filter(|s| s.linked).collect();
    if books.is_empty() {
        return w("off", "QRZ: no logbook linked", false);
    }
    let waiting: i64 = books.iter().map(|b| b.counts.new).sum();
    let refused: i64 = books.iter().map(|b| b.counts.error).sum();
    let last = z
        .last_run
        .as_ref()
        .map(|r| format!("synced {}", since(&r.finished)))
        .unwrap_or("not synced yet".into());
    if z.running {
        return w("ok", "QRZ: syncing now", true);
    }
    if let Some(f) = books.iter().find_map(|b| b.last_error.clone()) {
        return w("bad", format!("QRZ: {f}"), true);
    }
    let parts: Vec<String> = [
        if waiting > 0 {
            to_send(waiting)
        } else {
            String::new()
        },
        if refused > 0 {
            format!("{refused} refused")
        } else {
            String::new()
        },
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect();
    w(
        if refused > 0 { "warn" } else { "ok" },
        format!(
            "QRZ: {}{}{last}",
            if !parts.is_empty() {
                parts.join(", ")
            } else if z.last_run.is_some() {
                "all sent".into()
            } else {
                String::new()
            },
            if !parts.is_empty() || z.last_run.is_some() {
                ", "
            } else {
                ""
            }
        ),
        true,
    )
}
/// Club Log, HamQTH or World Radio League.
pub fn svc_words(svc: &str, c: &crate::api::logsvc::SvcState) -> Words {
    let name = match svc {
        "clublog" => "Club Log",
        "hamqth" => "HamQTH",
        _ => "World Radio League",
    };
    if !c.linked {
        return w("off", format!("{name}: not linked"), false);
    }
    if c.running {
        return w("ok", format!("{name}: syncing now"), true);
    }
    if (svc == "clublog" && c.token_refused) {
        return w("bad", "Club Log: the token was refused", true);
    }
    if (svc == "hamqth" && c.login_refused) {
        return w("bad", "HamQTH: the login was refused", true);
    }
    if (svc == "wrl" && c.key_refused) {
        return w("bad", "World Radio League: the API key was refused", true);
    }
    if let Some(h) = &c.hold_until {
        return w(
            "warn",
            format!("{name}: asked to wait until {} UTC", hhmm(h)),
            true,
        );
    }
    if let Some(r) = &c.last_run {
        if !r.ok {
            if let Some(e) = &r.error {
                return w("bad", format!("{name}: {e}"), true);
            }
        }
    }
    let last = c
        .last_run
        .as_ref()
        .map(|r| format!("synced {}", since(&r.finished)))
        .unwrap_or("not synced yet".into());
    let err_word = match svc {
        "clublog" => "not on Club Log",
        "hamqth" => "not on HamQTH",
        _ => "not there",
    };
    if svc == "clublog" {
        let parts: Vec<String> = [
            if c.counts.waiting > 0 {
                to_send(c.counts.waiting)
            } else {
                String::new()
            },
            if c.counts.error > 0 {
                format!("{} {err_word}", c.counts.error)
            } else {
                String::new()
            },
        ]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect();
        return w(
            if c.counts.error > 0 { "warn" } else { "ok" },
            format!(
                "Club Log: {}{}{last}",
                if !parts.is_empty() {
                    parts.join(", ")
                } else if c.last_run.is_some() {
                    "all sent".into()
                } else {
                    String::new()
                },
                if !parts.is_empty() || c.last_run.is_some() {
                    ", "
                } else {
                    ""
                }
            ),
            true,
        );
    }
    let parts: Vec<String> = [
        if c.counts.waiting > 0 {
            to_send(c.counts.waiting)
        } else if c.last_run.is_some() {
            "all sent".into()
        } else {
            String::new()
        },
        if c.counts.error > 0 {
            format!("{} {err_word}", c.counts.error)
        } else {
            String::new()
        },
        last,
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect();
    w(
        if c.counts.error > 0 { "warn" } else { "ok" },
        format!("{name}: {}", parts.join(", ")),
        true,
    )
}
/// One line per feed that stopped; LoTW, QRZ, Club Log, HamQTH and World Radio League have their own lines.
pub fn stale_words(feeds: &[Feed]) -> Vec<String> {
    feeds
        .iter()
        .filter(|f| {
            f.enabled
                && f.stale
                && !["lotw", "qrz", "clublog", "hamqth", "wrl"].contains(&f.id.as_str())
        })
        .map(|f| {
            if f.id == "wsjtx" {
                format!(
                    "WSJT-X link: {}",
                    f.error.clone().unwrap_or("not listening".into())
                )
            } else if f.id == "licenses" {
                "FCC license data is missing".into()
            } else {
                match &f.ok_at {
                    Some(o) => format!("{}: last data {}", f.label, since(o)),
                    None => format!("{}: no data yet", f.label),
                }
            }
        })
        .collect()
}
