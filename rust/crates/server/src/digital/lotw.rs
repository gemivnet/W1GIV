//! Who uploads to LoTW, and when they last did (`digital/lotw.ts`): ARRL's public list in `digital_lotw`.
//! `W1GIV_LOTW_USERS=off` turns the fetch off; [`refresh`] is for the hub to call, nothing here calls it.

use super::{Ctx, Fail, R, lock, row, write};
use crate::state::AppState;
use regex::Regex;
use rusqlite::params;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;
use w1giv_core::stations::base_call;

const URL: &str = "https://lotw.arrl.org/lotw-user-activity.csv";
const WEEK: i64 = 7 * 86_400_000;
const KEY: &str = "digital.lotw.at";
/// Fewer calls than this is not the list.
pub const MIN_USERS: usize = 10_000;

/// The list's lines: call and the day of the last upload.
pub fn parse_users(csv: &str) -> Vec<(String, String)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        // JavaScript's \s: with U+FEFF, without U+0085
        let s = r"[\s\x{feff}--\x{85}]";
        Regex::new(&format!(
            r#"^{s}*"?([A-Za-z0-9/]{{3,15}})"?,{s}*"?([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}})"#
        ))
        .unwrap()
    });
    csv.split('\n')
        .filter_map(|l| LINE.captures(l))
        .filter(|m| m[1].bytes().any(|c| c.is_ascii_digit()))
        .map(|m| (m[1].to_uppercase(), m[2].to_string()))
        .collect()
}

/// What a refresh did.
#[derive(Debug, PartialEq, Eq)]
pub enum Refreshed {
    Off,
    Fresh,
    Loaded(usize),
}

/// Store the list, a batch at a time. A busy log is waited for; the list is not marked as loaded until all is in.
pub async fn store(
    app: &std::sync::Arc<AppState>,
    users: Vec<(String, String)>,
    now: i64,
) -> R<usize> {
    let n = users.len();
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || {
        let put = |f: &dyn Fn(&rusqlite::Connection) -> R<()>| -> R<()> {
            // 30 s, as the TypeScript connection of a weekly job would wait
            for _ in 0..600 {
                if write(&app2, f)?.is_some() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(Fail::Unreadable("LoTW user list: the log is busy".into()))
        };
        for part in users.chunks(2000) {
            put(&|c| {
                let mut st = c.prepare_cached(
                    "INSERT INTO digital_lotw (call, last) VALUES (?, ?) ON CONFLICT(call) DO UPDATE SET last = excluded.last",
                )?;
                for (call, last) in part {
                    st.execute(params![call, last])?;
                }
                Ok(())
            })?;
        }
        put(&|c| {
            c.execute(
                "INSERT INTO state (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                params![KEY, w1giv_core::log::iso_from_ms(now)],
            )?;
            Ok(())
        })?;
        lock(&app2.digital.lotw).at = None;
        Ok(n)
    })
    .await
    .map_err(|e| Fail::Unreadable(e.to_string()))?
}

/// Fetch the list when the last one is a week old (`refreshUsers`).
pub async fn refresh(
    app: &std::sync::Arc<AppState>,
    now: i64,
    min: usize,
) -> Result<Refreshed, String> {
    if app.settings.var("W1GIV_LOTW_USERS") == Some("off") {
        return Ok(Refreshed::Off);
    }
    let last = app.db.ready().and_then(|c| crate::db::get_state(&c, KEY));
    if last
        .filter(|l| !l.is_empty())
        .and_then(|l| w1giv_core::adif::iso_ms(&l))
        .is_some_and(|at| now - at < WEEK)
    {
        return Ok(Refreshed::Fresh);
    }
    let url = app
        .settings
        .var("W1GIV_LOTW_USERS_URL")
        .filter(|u| !u.is_empty())
        .unwrap_or(URL)
        .to_string();
    let fail = |e: reqwest::Error| format!("LoTW user list: {e}");
    let res = crate::http::client()
        .build()
        .map_err(fail)?
        .get(url)
        .header("User-Agent", "w1giv-station-manager")
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(fail)?;
    if !res.status().is_success() {
        return Err(format!("LoTW user list: HTTP {}", res.status().as_u16()));
    }
    let bytes = crate::http::read(res, crate::http::USERS)
        .await
        .map_err(|e| match e {
            crate::http::Cut::Request(e) => fail(e),
            e => format!("LoTW user list: {}", e.words(|_| String::new())),
        })?;
    let users = parse_users(&String::from_utf8_lossy(&bytes));
    if users.len() < min {
        return Err(format!("LoTW user list: only {} calls", users.len()));
    }
    store(app, users, now)
        .await
        .map(Refreshed::Loaded)
        .map_err(|e| e.to_string())
}

/// When the list was last read, and what was found for each call.
#[derive(Default)]
pub struct Memo {
    at: Option<(i64, Option<String>)>,
    calls: Option<(String, HashMap<String, Option<String>>)>,
}

/// When the list was last loaded; None while there is none. Asked again after 2 s.
pub fn list_loaded(cx: &Ctx) -> Option<String> {
    let mut m = lock(&cx.state().lotw);
    if let Some((t, at)) = &m.at
        && cx.now - t < 2000
        && cx.now >= *t
    {
        return at.clone();
    }
    let at = cx.get_state(KEY);
    m.at = Some((cx.now, at.clone()));
    at
}

/// None: no list yet. Some(None): not on it. Some(Some(day)): the last upload.
pub fn lotw_of(cx: &Ctx, call: &str) -> R<Option<Option<String>>> {
    let Some(at) = list_loaded(cx).filter(|a| !a.is_empty()) else {
        return Ok(None);
    };
    {
        let mut m = lock(&cx.state().lotw);
        if !matches!(&m.calls, Some((a, c)) if *a == at && c.len() <= 5000) {
            m.calls = Some((at.clone(), HashMap::new()));
        }
        if let Some(hit) = m.calls.as_ref().and_then(|(_, c)| c.get(call)) {
            return Ok(Some(hit.clone()));
        }
    }
    let q = |c: &str| {
        row(
            cx.c,
            "SELECT last FROM digital_lotw WHERE call = ?",
            [c],
            |r| super::text(r, 0),
        )
    };
    let mut v = q(call)?;
    if v.is_none() {
        let b = base_call(call);
        if b != call {
            v = q(&b)?;
        }
    }
    if let Some((_, c)) = lock(&cx.state().lotw).calls.as_mut() {
        c.insert(call.to_string(), v.clone());
    }
    Ok(Some(v))
}
