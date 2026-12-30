//! GET /api/contests: WA7BNM's contest calendar, from `W1GIV_CONTESTS_FILE` (the offline and test setup) or the live feed
//! with its six-hour cache.

use crate::respond::Reply;
use crate::state::AppState;
use std::sync::Arc;
use w1giv_core::contests::Contest;

/// `clock()`: now, or `W1GIV_FAKE_NOW`.
pub fn clock_ms(app: &AppState) -> i64 {
    match app.settings.var("W1GIV_FAKE_NOW").filter(|v| !v.is_empty()) {
        Some(v) => w1giv_core::adif::iso_ms(v).unwrap_or(0),
        None => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    }
}

/// WA7BNM's calendar (the next 8 days) as the TypeScript `contests()` gives it: from `W1GIV_CONTESTS_FILE` when set, else
/// fetched (`W1GIV_CONTESTS_URL`) and kept for 6 hours (`W1GIV_CONTESTS_CACHE_MS`), a copy up to 8 times as old standing in when
/// a fetch fails. The cache is the only state, so each server keeps its own; `contestsHealth` of `/api/health` stays with the
/// TypeScript server and shows what its own requests saw.
///
/// None: the file is set but cannot be read (the TypeScript server words that error).
pub async fn list(app: &Arc<AppState>) -> Option<Result<Vec<Contest>, String>> {
    let now = clock_ms(app);
    if let Some(file) = app
        .settings
        .var("W1GIV_CONTESTS_FILE")
        .filter(|v| !v.is_empty())
    {
        let xml = std::fs::read_to_string(file).ok()?;
        return Some(Ok(w1giv_core::contests::parse_contest_rss(&xml, now)));
    }
    let ttl = app
        .settings
        .var("W1GIV_CONTESTS_CACHE_MS")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(w1giv_core::jsutil::number)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v as i64)
        .unwrap_or(6 * 3_600_000);
    if let Some((at, items)) = app.contests.lock().unwrap().as_ref()
        && now - at < ttl
    {
        return Some(Ok(items.clone()));
    }
    match fetch(app, now).await {
        Ok(items) => {
            *app.contests.lock().unwrap() = Some((now, items.clone()));
            *app.contests_health.lock().unwrap() = (Some(w1giv_core::log::iso_from_ms(now)), None);
            Some(Ok(items))
        }
        Err(e) => {
            app.contests_health.lock().unwrap().1 = Some(e.clone());
            // the last good copy beats nothing for a while: the feed covers a week ahead
            if let Some((at, items)) = app.contests.lock().unwrap().as_ref()
                && now - at < ttl.saturating_mul(8)
            {
                return Some(Ok(items.clone()));
            }
            Some(Err(e))
        }
    }
}

async fn fetch(app: &AppState, now: i64) -> Result<Vec<Contest>, String> {
    let url = app
        .settings
        .var("W1GIV_CONTESTS_URL")
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or("https://www.contestcalendar.com/calendar.rss")
        .to_string();
    // the words Node's fetch uses
    let words = |e: &reqwest::Error| {
        if e.is_timeout() {
            "The operation was aborted due to timeout"
        } else if e.is_body() || e.is_decode() {
            "terminated"
        } else {
            "fetch failed"
        }
        .to_string()
    };
    let res = app
        .http()
        .get(url)
        .timeout(std::time::Duration::from_secs(20))
        .header("User-Agent", "w1giv-station-manager")
        .send()
        .await
        .map_err(|e| words(&e))?;
    if !res.status().is_success() {
        return Err(format!("contest calendar HTTP {}", res.status().as_u16()));
    }
    let bytes = crate::http::read(res, crate::http::SMALL)
        .await
        .map_err(|e| e.words(words))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(w1giv_core::contests::parse_contest_rss(text, now))
}

pub async fn contests(app: &Arc<AppState>) -> Option<Reply> {
    Some(match list(app).await? {
        Ok(items) => Reply::json(200, &serde_json::to_value(items).ok()?),
        Err(e) => Reply::json(500, &serde_json::json!({ "error": e })),
    })
}
