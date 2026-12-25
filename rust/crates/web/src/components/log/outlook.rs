//! What LoTW and QRZ have of a QSO and what happens next, in plain words for the QSO page (web/src/components/log/outlook.ts).
use crate::api::{Qso, Station};

/// The day of a QSO in this browser's zone, to compare with a profile's (local) dates.
fn local_day(iso: &str) -> String {
    let d = js_sys::Date::new(&iso.into());
    format!(
        "{:04}-{:02}-{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date()
    )
}

pub fn lotw_outlook(q: &Qso, st: Option<&Station>) -> String {
    if q.field("APP_W1GIV_BUSTED") == "Y" {
        return "Marked busted: it counts for nothing here. If LoTW was sent it, LoTW keeps that copy for good.".into();
    }
    if q.lotw.confirmed {
        return "Confirmed. Nothing more to do.".into();
    }
    if q.lotw.status == "in_lotw" {
        return format!(
            "LoTW has it. It confirms by itself when {} uploads the same contact.",
            q.call
        );
    }
    if q.lotw.status == "uploaded" {
        return "Sent, and LoTW has not shown it back yet. If it still has not after 72 hours it is sent again.".into();
    }
    if let Some(p) = q.lotw.problem.as_ref().filter(|p| !p.is_empty()) {
        return format!("It stays off LoTW. {p} Edit it to fix that.");
    }
    if q.lotw.status == "not_for_upload" {
        return match st { None => "No station profile matches it, so it never uploads. Fix its date here or the profile on the Stations page.".into(),
            Some(s) if s.archive => format!("{} is an archived station: it never uploads.", s.name), Some(s) => format!("{} is set not to upload to LoTW.", s.name) };
    }
    if q.lotw.sent == Some(true) {
        return "Waiting to be sent again: it was sent before, but LoTW never showed it. LoTW may have it, so a correction here is a new QSO.".into();
    }
    let day = local_day(&q.time);
    if let Some(s) = st {
        if s.from.as_ref().map_or(false, |f| !f.is_empty() && day < *f)
            || s.to.as_ref().map_or(false, |t| !t.is_empty() && day > *t)
        {
            return format!(
                "Waiting, but dated outside {}'s dates, so it stays here until one of them is fixed.",
                s.name
            );
        }
    }
    "Waiting. It goes up with the nightly sync, or with Upload now in the Logbook. Until then you can still change or delete it freely.".into()
}

pub fn qrz_outlook(q: &Qso) -> String {
    let Some(z) = &q.qrz else {
        return String::new();
    };
    if z.linked == Some(false) {
        return "This station has no QRZ logbook.".into();
    }
    match z.status.as_str() {
        "confirmed" => "Confirmed there too. The Awards page counts it when Confirmed by is set to QRZ or either.".into(),
        "uploaded" => "QRZ has it. A change here replaces its copy with the next sync.".into(),
        "error" => format!("QRZ refused it{}. Change it and it is tried again.", z.error.as_ref().filter(|e| !e.is_empty()).map(|e| format!(": {e}")).unwrap_or_default()),
        "skip" => if q.field("APP_W1GIV_BUSTED") == "Y" { "Off QRZ, because it is busted.".into() } else { "Made before QRZ logging began, so it stays off QRZ.".into() },
        _ => if z.logid.as_ref().map_or(false, |l| !l.is_empty()) { "Changed since it went up: QRZ gets the new version with the next sync.".into() } else { "Waiting. It goes with the next QRZ sync.".into() },
    }
}
