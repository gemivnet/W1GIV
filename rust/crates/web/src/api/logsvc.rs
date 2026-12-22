//! Club Log, HamQTH and World Radio League: GET /api/<service> (linked, counts, last run) and POST /api/<service>/sync, and
//! how a QSO stands with each as one icon state (web/src/api/clublog.ts, hamqth.ts, wrl.ts, format.ts).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SvcRun {
    pub ok: bool,
    pub started: String,
    pub finished: String,
    pub uploaded: i64,
    pub duplicates: i64,
    pub refused: i64,
    pub left: i64,
    pub deleted: i64,
    pub matched: i64,
    pub unmatched: i64,
    pub checked: i64,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SvcCounts {
    pub total: i64,
    pub uploaded: i64,
    pub waiting: i64,
    pub error: i64,
    pub matched: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SvcState {
    pub linked: bool,
    pub running: bool,
    pub last_run: Option<SvcRun>,
    pub counts: SvcCounts,
    pub hold_until: Option<String>,
    pub token_refused: bool,
    pub login_refused: bool,
    pub key_refused: bool,
}

pub async fn state(svc: &str) -> ApiResult<SvcState> {
    get(&format!("/api/{svc}")).await
}
/// Ok(Some(run)) when it finished quickly, Ok(None) on 202 (still going on: poll state()). Also sends again what was refused.
pub async fn sync(svc: &str, retry_errors: bool) -> ApiResult<Option<SvcRun>> {
    let r = request_raw(
        "POST",
        &format!(
            "/api/{svc}/sync{}",
            if retry_errors { "?retry=errors" } else { "" }
        ),
        None,
    )
    .await?;
    if r.status == 202 {
        return Ok(None);
    }
    decode(&r).map(Some)
}
fn name(svc: &str) -> &'static str {
    match svc {
        "clublog" => "Club Log",
        "hamqth" => "HamQTH",
        _ => "World Radio League",
    }
}
/// One run in a sentence.
pub fn run_line(svc: &str, r: &SvcRun) -> String {
    let mut parts = vec![format!(
        "{} uploaded",
        if svc == "clublog" {
            r.uploaded + r.duplicates
        } else {
            r.uploaded
        }
    )];
    if svc == "clublog" {
        parts.push(format!("{} new matches", r.matched));
    }
    if r.refused > 0 {
        parts.push(format!("{} refused", r.refused));
    }
    if r.left > 0 {
        parts.push(format!("{} left for the next run", r.left));
    }
    if r.deleted > 0 {
        parts.push(format!("{} deleted", r.deleted));
    }
    if svc == "hamqth" && r.checked > 0 {
        parts.push(format!(
            "{} of {} found in the other log",
            r.matched, r.checked
        ));
    }
    format!(
        "{} sync {}: {}.{}",
        name(svc),
        if r.ok { "finished" } else { "had a problem" },
        parts.join(", "),
        r.error
            .as_ref()
            .map(|e| format!(" {e}."))
            .unwrap_or_default()
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServiceState {
    pub label: &'static str,
    pub kind: &'static str,
    pub title: String,
}
fn st(label: &'static str, kind: &'static str, title: impl Into<String>) -> ServiceState {
    ServiceState {
        label,
        kind,
        title: title.into(),
    }
}
/// The Logbook's chip for Club Log, HamQTH or WRL. None: not linked.
pub fn chip(q: &Qso, svc: &str) -> Option<ServiceState> {
    let c = match svc {
        "clublog" => q.clublog.as_ref(),
        "hamqth" => q.hamqth.as_ref(),
        _ => q.wrl.as_ref(),
    }?;
    if c.linked != Some(true) {
        return None;
    }
    let nm = name(svc);
    let err = c.error.clone().unwrap_or_default();
    Some(match c.status.as_str() {
        "uploaded" => match svc {
            "clublog" => {
                if c.matched_at.is_some() {
                    st(
                        "Matched",
                        "matched",
                        format!(
                            "{} has this QSO in their Club Log log too (shown only: awards count LoTW)",
                            q.call
                        ),
                    )
                } else {
                    st(
                        "Uploaded",
                        "there",
                        format!(
                            "In the Club Log log, no match yet: {} has not put it in a Club Log log",
                            q.call
                        ),
                    )
                }
            }
            "hamqth" => {
                if c.matched_at.is_some() {
                    st(
                        "Matched",
                        "matched",
                        format!(
                            "{} has a QSO with you on this date and band in their HamQTH log (shown only: awards never count it)",
                            q.call
                        ),
                    )
                } else {
                    st(
                        "Uploaded",
                        "there",
                        format!("In the HamQTH log, not found in a HamQTH log of {}", q.call),
                    )
                }
            }
            _ => st(
                "Uploaded",
                "there",
                "In the World Radio League log. Whether it is confirmed there shows only on its own site",
            ),
        },
        "error" => {
            if err.starts_with("Not sent") {
                st("Not sent", "problem", err)
            } else {
                st(
                    "Refused",
                    "problem",
                    format!(
                        "{nm} refused it: {}",
                        if err.is_empty() {
                            "no reason given".to_string()
                        } else {
                            err
                        }
                    ),
                )
            }
        }
        "skip" => st(
            "Not sent",
            "off",
            format!("Stays off {nm}: {}", c.why.clone().unwrap_or_default())
                .trim_end_matches(": ")
                .to_string(),
        ),
        "changed" => st(
            "To upload",
            "waiting",
            format!(
                "Changed since it went up: {nm} gets the new version with {}",
                if svc == "clublog" {
                    "its next sync"
                } else {
                    "the nightly sync"
                }
            ),
        ),
        _ => st(
            "To upload",
            "waiting",
            format!(
                "Goes to {nm} with {}",
                if svc == "clublog" {
                    "the next sync"
                } else {
                    "the nightly sync"
                }
            ),
        ),
    })
}
pub fn qrz_chip(q: &Qso) -> Option<ServiceState> {
    let z = q.qrz.as_ref()?;
    if z.linked == Some(false) {
        return None;
    }
    Some(match z.status.as_str() {
        "confirmed" => st(
            "Confirmed",
            "confirmed",
            format!(
                "Confirmed on QRZ{}",
                z.confirmed_on
                    .as_ref()
                    .map(|c| format!(" {c}"))
                    .unwrap_or_default()
            ),
        ),
        "uploaded" => st(
            "Uploaded",
            "there",
            format!(
                "In the QRZ logbook{}",
                z.logid
                    .as_ref()
                    .map(|l| format!(", log id {l}"))
                    .unwrap_or_default()
            ),
        ),
        "error" => st(
            "Error",
            "problem",
            format!(
                "QRZ refused it: {}",
                z.error.clone().unwrap_or("no reason given".into())
            ),
        ),
        "skip" => st(
            "Not for QRZ",
            "off",
            "Not sent to QRZ: dated before QRZ logging began, or a busted call",
        ),
        _ => st(
            "To upload",
            "waiting",
            if z.logid.is_some() {
                "Changed since it went up: QRZ gets the new version next sync"
            } else {
                "Goes to QRZ with the next sync"
            },
        ),
    })
}
pub fn lotw_state(q: &Qso) -> ServiceState {
    if q.lotw.confirmed {
        return st(
            "Confirmed",
            "confirmed",
            format!(
                "{} confirmed it{}",
                q.call,
                q.lotw
                    .confirmed_on
                    .as_ref()
                    .map(|c| format!(" {c}"))
                    .unwrap_or_default()
            ),
        );
    }
    match q.lotw.status.as_str() {
        "new" => st("To upload", "waiting", "Goes to LoTW with the next upload"),
        "uploaded" => st("Uploaded", "sent", "Sent, not seen in LoTW yet"),
        "in_lotw" => st(
            "In LoTW",
            "there",
            format!("{} has not confirmed it", q.call),
        ),
        _ => st(
            "Held",
            "off",
            q.lotw.problem.clone().unwrap_or("Not sent to LoTW".into()),
        ),
    }
}
/// "RST sent / rcvd" for a row.
pub fn rst(q: &Qso) -> String {
    let (s, r) = (q.field("RST_SENT"), q.field("RST_RCVD"));
    if s.is_empty() && r.is_empty() {
        String::new()
    } else {
        format!(
            "{} / {}",
            if s.is_empty() { "?" } else { s },
            if r.is_empty() { "?" } else { r }
        )
    }
}
