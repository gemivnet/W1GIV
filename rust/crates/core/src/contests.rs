//! The WA7BNM contest calendar (contestcalendar.com RSS): parsing the feed and flagging the major contests. Fetching it
//! is the server's job.

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

/// One calendar entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Contest {
    pub title: String,
    pub link: String,
    pub when: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// A major contest: hundreds to thousands of entrants (see MAJOR). The rest are weekly tests and small sprints.
    pub major: bool,
}

/// Contests with hundreds to thousands of entrants: the big DX and domestic HF contests, Field Day, state and national
/// QSO parties, the ARRL/CQ VHF contests, and the busiest weekly test (CWT). Matched on the WA7BNM title.
const MAJOR: &[&str] = &[
    r"^CQ (WW|World[- ]?Wide)\b",
    r"^CQ (WW )?(RTTY )?WPX\b",
    r"^CQ 160\b",
    r"^CQ WW VHF\b",
    r"^CQ World-Wide",
    r"^ARRL Inter(national|\.)? DX\b",
    r"^ARRL (November )?Sweepstakes",
    r"^ARRL 10-Meter",
    r"^ARRL 160-Meter",
    r"^ARRL RTTY Roundup",
    r"^ARRL (January|June|September) VHF",
    r"^ARRL 222 MHz",
    r"^ARRL 10 GHz",
    r"^ARRL Field Day",
    r"^ARRL EME",
    r"^ARRL Inter.*Digital",
    r"Winter Field Day",
    r"^FT ?Roundup",
    r"^WW Digi",
    r"^IARU HF",
    r"^IARU Region",
    r"^North American QSO Party",
    r"^NAQP",
    r"^North American Sprint",
    r"QSO Party",
    r"^WAE DX",
    r"^Worked All Europe",
    r"^All Asian DX",
    r"^Russian DX",
    r"^Oceania DX",
    r"^JIDX",
    r"^Stew Perry",
    r"^RAC (Canada Day|Winter)",
    r"^UBA DX",
    r"^EU ?HF Championship",
    r"^OK ?DX",
    r"^SP DX",
    r"^YO DX",
    r"^Helvetia",
    r"^LZ DX",
    r"^DARC (WAG|Weihnachtswettbewerb)",
    r"^Worked All Germany",
    r"^King of Spain",
    r"^ARI International",
    r"^Makrothen",
    r"^CWops Test",
    r"^SKCC Weekend Sprintathon",
    r"^Spring Sprint",
    r"^EME",
];

static MAJOR_RE: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    MAJOR
        .iter()
        .map(|p| Regex::new(&format!("(?i){p}")).unwrap())
        .collect()
});

/// Whether a calendar title is a major contest.
pub fn is_major_contest(title: &str) -> bool {
    MAJOR_RE.iter().any(|r| r.is_match(title))
}

fn decode_xml(s: &str) -> String {
    static CDATA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<!\[CDATA\[(.*?)\]\]>").unwrap());
    let s = CDATA.replace_all(s, "$1");
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The contests of an RSS feed, as of `now` (milliseconds since the epoch, for the year of a date with none).
pub fn parse_contest_rss(xml: &str, now_ms: i64) -> Vec<Contest> {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<item>(.*?)</item>").unwrap());
    static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    ITEM.captures_iter(xml)
        .map(|m| {
            let body = &m[1];
            let tag = |t: &str| {
                // a plain search: a pattern per tag and contest would be built hundreds of times a reading
                let found = body
                    .split_once(&format!("<{t}>"))
                    .and_then(|(_, rest)| rest.split_once(&format!("</{t}>")));
                decode_xml(found.map_or("", |(text, _)| w1giv_core_trim(text)))
            };
            let when = tag("description");
            let title = WS.replace_all(&tag("title"), " ").into_owned();
            let (start, end) = contest_times(&when, now_ms);
            Contest {
                link: tag("link"),
                major: is_major_contest(&title),
                title,
                when,
                start,
                end,
            }
        })
        .collect()
}

fn w1giv_core_trim(s: &str) -> &str {
    crate::jsutil::trim(s)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn iso(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%S.000Z").to_string()
}

/// "0100Z-0300Z, Dec 8" or "1200Z, Dec 12 to 1200Z, Dec 13" to ISO start and end (UTC).
pub fn contest_times(when: &str, now_ms: i64) -> (Option<String>, Option<String>) {
    let now = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_default();
    // Date.UTC(y, mi, day, h, m): the day and time roll over like arithmetic
    let at = |hhmm: &str, mon: &str, day: &str| -> Option<String> {
        let mi = MONTHS.iter().position(|m| *m == mon)? as i32;
        let mut y = now.year();
        // The feed covers about a week ahead, so a January date seen in December is next year.
        if mi < now.month0() as i32 - 6 {
            y += 1;
        }
        let first = NaiveDate::from_ymd_opt(y, mi as u32 + 1, 1)?;
        let day: i64 = day.parse().ok()?;
        let (h, m): (i64, i64) = (hhmm[..2].parse().ok()?, hhmm[2..4].parse().ok()?);
        let t = first.and_hms_opt(0, 0, 0)?.and_utc()
            + Duration::days(day - 1)
            + Duration::hours(h)
            + Duration::minutes(m);
        Some(iso(t))
    };
    static ONE_DAY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d{4})Z-(\d{4})Z, (\w{3}) (\d{1,2})$").unwrap());
    static SPAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})Z, (\w{3}) (\d{1,2}) to (\d{4})Z, (\w{3}) (\d{1,2})$").unwrap()
    });
    if let Some(m) = ONE_DAY.captures(when) {
        let start = at(&m[1], &m[3], &m[4]);
        let mut end = at(&m[2], &m[3], &m[4]);
        if let (Some(s), Some(e)) = (&start, &end)
            && e <= s
        {
            let e =
                DateTime::parse_from_rfc3339(e).map(|d| d.with_timezone(&Utc) + Duration::days(1));
            end = e.ok().map(iso);
        }
        return (start, end);
    }
    if let Some(m) = SPAN.captures(when) {
        return (at(&m[1], &m[2], &m[3]), at(&m[4], &m[5], &m[6]));
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
    }

    #[test]
    fn contest_feed_times_same_day_overnight_and_multi_day_year_rollover() {
        let now = ms("2026-12-30T12:00:00Z");
        let t = |w: &str| contest_times(w, now);
        assert_eq!(
            t("0100Z-0300Z, Dec 31"),
            (
                Some("2026-12-31T01:00:00.000Z".into()),
                Some("2026-12-31T03:00:00.000Z".into())
            )
        );
        assert_eq!(
            t("2300Z-0100Z, Dec 31"),
            (
                Some("2026-12-31T23:00:00.000Z".into()),
                Some("2027-01-01T01:00:00.000Z".into())
            )
        );
        assert_eq!(
            t("1800Z, Dec 31 to 0600Z, Jan 2"),
            (
                Some("2026-12-31T18:00:00.000Z".into()),
                Some("2027-01-02T06:00:00.000Z".into())
            )
        );
        assert_eq!(t("see rules"), (None, None));
        let items = parse_contest_rss(
            "<rss><channel><item><title>Test &amp; Sprint</title><link>https://x/y?a=1&amp;b=2</link><description>0100Z-0300Z, Dec 31</description></item></channel></rss>",
            now,
        );
        assert_eq!(items[0].title, "Test & Sprint");
        assert_eq!(items[0].link, "https://x/y?a=1&b=2");
        assert_eq!(items[0].start.as_deref(), Some("2026-12-31T01:00:00.000Z"));
    }

    #[test]
    fn major_contests_are_flagged() {
        for t in [
            "CQ World Wide DX Contest, CW",
            "ARRL 10-Meter Contest",
            "ARRL Field Day",
            "Winter Field Day",
            "Ohio QSO Party",
            "ARRL June VHF Contest",
            "CWops Test (CWT)",
            "North American QSO Party, SSB",
        ] {
            assert!(is_major_contest(t), "{t}");
        }
        for t in [
            "NCCC Sprint",
            "Mini-Test 40",
            "QRP Fox Hunt",
            "K1USN Slow Speed Test",
        ] {
            assert!(!is_major_contest(t), "{t}");
        }
    }

    #[test]
    fn cdata_whitespace_and_rolling_dates() {
        let now = ms("2025-06-14T18:30:00Z");
        let xml = "<item><title><![CDATA[ Demo   QSO\n Party ]]></title><link>l</link><description>1800Z, Jun 14 to 0400Z, Jun 15</description></item>";
        let c = parse_contest_rss(xml, now);
        assert_eq!(c[0].title, " Demo QSO Party ");
        assert!(c[0].major);
        assert_eq!(c[0].end.as_deref(), Some("2025-06-15T04:00:00.000Z"));
        // a January date seen in December is next year; day 32 rolls into the next month
        assert_eq!(
            contest_times("0000Z, Jan 5 to 0000Z, Jan 6", ms("2026-12-30T00:00:00Z"))
                .0
                .as_deref(),
            Some("2027-01-05T00:00:00.000Z")
        );
        assert_eq!(
            contest_times("0000Z-0100Z, Jun 31", now).0.as_deref(),
            Some("2025-07-01T00:00:00.000Z")
        );
    }
}
