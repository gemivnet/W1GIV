//! The WA7BNM contest calendar in Rust (`GET /api/contests` with the live feed and its cache) against the TypeScript
//! one, with a fake feed only: the same requests to the feed (so the same cache decisions: fresh, expired, the older copy
//! standing in for a failed fetch, too old for that), the same answers, error answers included. The calendar holds no
//! state beyond that cache, so both servers keep one each and no unit of `W1GIV_RUST_OWNS` is needed. Needs `tsx` and
//! `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose; `W1GIV_FEED_ONLY=<name>` runs one scenario and prints the answers.

#[path = "support/feedtest.rs"]
mod feedtest;
#[path = "support/harness.rs"]
mod harness;
use feedtest::*;

/// A feed with enough items to be compressed; the second number changes the first title so a refetch shows.
fn rss(tag: &str) -> String {
    let items: Vec<(String, &str)> = vec![
        (
            format!("CQ WW DX Contest {tag}"),
            "0000Z, Nov 28 to 2400Z, Nov 29",
        ),
        (
            "ARRL Sweepstakes &amp; Friends".into(),
            "2100Z, Nov 15 to 0259Z, Nov 17",
        ),
        (
            "Example State QSO Party".into(),
            "1800Z, Dec 21 to 0400Z, Dec 22",
        ),
        ("Mock CW Weekly".into(), "1300Z-1400Z, Dec 23"),
        ("NAQP SSB".into(), "1800Z, Dec 27 to 0559Z, Dec 28"),
        (
            "Placeholder RTTY Cup".into(),
            "1200Z, Dec 26 to 1200Z, Dec 27",
        ),
        ("Fish &lt;Chips&gt; Sprint".into(), "2300Z-0100Z, Dec 22"),
        ("Strange Time Contest".into(), "when the moon is up"),
        ("OK DX RTTY".into(), "1200Z, Dec 20 to 1159Z, Dec 21"),
        ("Winter Field Day".into(), "1900Z, Jan 24 to 1900Z, Jan 25"),
        ("Kids Day".into(), "1800Z-2359Z, Jan 3"),
        ("ARRL January VHF".into(), "1900Z, Jan 17 to 0359Z, Jan 19"),
    ];
    let body: String = items
        .iter()
        .enumerate()
        .map(|(i, (t, w))| {
            format!(
                "<item><title>{t}</title><link>https://example.org/contest/{i}?a=1&amp;b=2</link><description>{w}</description></item>"
            )
        })
        .collect();
    format!("<?xml version=\"1.0\"?><rss><channel>{body}</channel></rss>")
}

fn lit(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn scenarios() -> Vec<Sc> {
    let sc = |name, env: Vec<(&'static str, String)>, reply: String, asks: Vec<Ask>| {
        let mut s = Sc::new(name, "/calendar", "W1GIV_CONTESTS_URL", reply, asks);
        // the calendar from the feed, not the file
        s.env = vec![("W1GIV_CONTESTS_FILE", String::new())];
        s.env.extend(env);
        s
    };
    let get = |at| get(at, "/api/contests");
    // the real clock, and a cache that lasts half a second (so a copy for a failed fetch lasts four)
    let moving = |ms: u64| {
        vec![
            ("W1GIV_FAKE_NOW", String::new()),
            ("W1GIV_CONTESTS_CACHE_MS", ms.to_string()),
        ]
    };
    let mut v = vec![];

    // 1. the clock stands still (a fixed date): one fetch serves every request, compressed, tagged, HEAD, other methods
    v.push(sc(
        "cached",
        vec![],
        format!("return {{ body: {} }};", lit(&rss("one"))),
        vec![
            get(100),
            get(200),
            ask(
                250,
                "GET",
                "/api/contests",
                &[("Accept-Encoding", "gzip"), ("If-None-Match", "ETAG")],
            ),
            ask(300, "HEAD", "/api/contests", &[]),
            ask(350, "GET", "/api/contests", &[("Accept-Encoding", "br")]),
            ask(400, "GET", "/api/contests", &[]),
            ask(450, "POST", "/api/contests", &[]),
        ],
    ));

    // 2. the cache runs out and the feed is asked again (and the answer changes)
    v.push(sc(
        "expires",
        moving(600),
        format!(
            "return {{ body: {} }};",
            "n === 0 ? ".to_string() + &lit(&rss("one")) + " : " + &lit(&rss("two"))
        ),
        vec![
            get(100),
            get(300),
            get(900),
            get(1100),
            get(1300),
            get(2000),
        ],
    ));

    // 3. the feed fails: the copy stands in for 8 times the cache time, then nothing does
    v.push(sc(
        "fails-then-copy-then-error",
        moving(400),
        format!(
            "if (n >= 1) return {{ status: 500, body: 'boom' }}; return {{ body: {} }};",
            lit(&rss("one"))
        ),
        vec![
            get(100),
            get(700),
            get(1200),
            get(2500),
            get(3700),
            get(3900),
        ],
    ));

    // 4. no copy yet: every kind of failure shows its words, then a feed with a byte order mark and one with no items
    v.push(sc(
        "failure-kinds",
        moving(300),
        format!(
            "if (n === 0) return {{ status: 404, body: 'gone' }}; if (n === 1) return {{ close: true }}; \
             if (n === 2) return {{ cut: '<rss><channel><item><title>x' }}; if (n === 3) return {{ body: '\\ufeff' + {} }}; \
             return {{ body: '<rss><channel></channel></rss>' }};",
            lit(&rss("bom"))
        ),
        vec![get(100), get(500), get(900), get(1300), get(2300), get(2700)],
    ));
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_serves_the_contest_feed_like_typescript() {
    let mut all = scenarios();
    all.iter_mut().for_each(|s| s.keep_gaps = true);
    run_all(all, "contests").await;
}
