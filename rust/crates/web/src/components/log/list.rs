//! The Logbook's filters: their place in the URL, and what they ask the server (web/src/components/log/list.ts).
//! The QSO page reads the same ones to step through the list it was opened from.
use crate::util::*;

/// "20M" as 20m.
pub fn band_name(b: &str) -> String {
    b.to_lowercase()
}

/// The server's query for a Logbook URL's search part ("view=upload&q=K9ZZA").
pub fn list_params(search: &str) -> Vec<(&'static str, String)> {
    let q = web_sys::UrlSearchParams::new_with_str(search).ok();
    let get = |k: &str| q.as_ref().and_then(|q| q.get(k)).unwrap_or_default();
    let view = get("view");
    let mut month = js_sys::Date::new_0();
    month.set_utc_date(1);
    month.set_utc_hours(0);
    month.set_utc_minutes(0);
    month.set_utc_seconds(0);
    month.set_utc_milliseconds(0);
    vec![
        ("station", get("station")),
        ("band", get("band")),
        ("mode", get("mode")),
        ("q", get("q").trim().to_string()),
        (
            "confirmed",
            if view == "unconfirmed" {
                "false".into()
            } else if get("confirmed").is_empty() {
                String::new()
            } else {
                (get("confirmed") == "yes").to_string()
            },
        ),
        (
            "lotw",
            if view == "upload" {
                "new".into()
            } else {
                String::new()
            },
        ),
        ("qrz", get("qrz")),
        ("clublog", get("clublog")),
        ("hamqth", get("hamqth")),
        ("wrl", get("wrl")),
        (
            "since",
            if view == "month" {
                String::from(month.to_iso_string())
            } else {
                String::new()
            },
        ),
        (
            "archive",
            if get("archive") == "0" {
                "false".into()
            } else {
                String::new()
            },
        ),
    ]
}

/// A Logbook URL's search part without the bits that are not the list (a delete to undo, the open form).
pub fn list_search(search: &str) -> String {
    let Ok(q) = web_sys::UrlSearchParams::new_with_str(search) else {
        return String::new();
    };
    q.delete("undo");
    q.delete("add");
    q.to_string().into()
}

/// The address of a QSO opened from that list.
pub fn qso_url(id: i64, search: &str) -> String {
    format!(
        "/qso/{id}{}",
        if search.is_empty() {
            String::new()
        } else {
            format!("?list={}", enc(search))
        }
    )
}
