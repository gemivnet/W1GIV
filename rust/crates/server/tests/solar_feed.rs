//! The N0NBH solar fetch in Rust (`W1GIV_RUST_OWNS=solar`) against the TypeScript loop, with a fake feed only: the same
//! requests to the feed (count, order, headers), the same answers of `/api/solar` at the same moments, the same rows
//! (`solar_cache`, the readings in `perf_solar`) and the same `/api/health` entry for it, in the error cases too. The
//! TypeScript server of the Rust side is told it does not own the loop and must not start it (its own fetches would show
//! in the feed's log). Needs `tsx` and `node`; `W1GIV_SKIP_CONTRACT=1` skips it on purpose; `W1GIV_FEED_ONLY=<name>` runs
//! one scenario and prints the answers.

use chrono::DateTime;
use rusqlite::Connection;

#[path = "support/feedtest.rs"]
mod feedtest;
#[path = "support/harness.rs"]
mod harness;
use feedtest::*;

/// N0NBH's text for a time `mins` ago.
fn stamp(mins: i64) -> String {
    DateTime::from_timestamp_millis(now_ms() - mins * 60_000)
        .unwrap()
        .format("%d %b %Y %H%M GMT")
        .to_string()
}

/// A feed as N0NBH writes it, with many bands so the answer is long enough to be compressed.
fn feed(updated: &str, sfi: &str) -> String {
    let mut bands = String::new();
    for b in [
        "80m-40m", "30m-20m", "17m-15m", "12m-10m", "6m", "4m", "2m", "1m",
    ] {
        bands += &format!(
            "<band name=\"{b}\" time=\"day\">Good</band><band name=\"{b}\" time=\"night\">Fair</band>"
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><solar><solardata>\n<source url=\"http://www.hamqsl.com/solar.html\">N0NBH</source>\n\
         <updated> {updated} </updated>\n<solarflux>{sfi}</solarflux><aindex>5</aindex><kindex>2</kindex><kindexnt>No Report</kindexnt>\n\
         <xray>B4.5</xray><sunspots>88</sunspots><heliumline>140.1</heliumline><protonflux>0.5</protonflux><electonflux>1200</electonflux>\n\
         <aurora>3</aurora><normalization>1.99</normalization><latdegree>67.5</latdegree><solarwind>412.5</solarwind>\n\
         <magneticfield>-1.2</magneticfield><geomagfield>QUIET</geomagfield><signalnoise>S0-S1</signalnoise><fof2>5.1</fof2>\n\
         <muffactor>2.1</muffactor><muf>21.4</muf>\n<calculatedconditions>{bands}</calculatedconditions>\n\
         <calculatedvhfconditions><phenomenon name=\"vhf-aurora\" location=\"northern_hemi\">Band Closed</phenomenon>\n\
         <phenomenon name=\"E-Skip\" location=\"europe\">Band Closed</phenomenon>\n\
         <phenomenon name=\"E-Skip\" location=\"north_america\">50MHz ES</phenomenon></calculatedvhfconditions>\n\
         </solardata></solar>"
    )
}

/// A stored copy fetched `ms_ago` ms before the side starts, or at a fixed time.
fn stored(ms_ago: i64, xml: String) -> Prep {
    Box::new(move |c| {
        let at = w1giv_core::log::iso_from_ms(now_ms() - ms_ago * SLOW as i64);
        c.execute(
            "INSERT INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)",
            rusqlite::params![at, xml],
        )
        .unwrap();
    })
}

fn stored_at(at: &'static str, xml: String) -> Prep {
    Box::new(move |c| {
        c.execute(
            "INSERT INTO solar_cache (id, fetched_at, xml) VALUES (1, ?, ?)",
            rusqlite::params![at, xml],
        )
        .unwrap();
    })
}

fn lit(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn reply_ok(xml: &str) -> String {
    format!("return {{ body: {} }};", lit(xml))
}

/// Every time of every scenario (the intervals, the moments of the asks, how old a stored copy is) is this many times
/// what the scenario table says, so a loaded machine's delays of a few hundred ms do not move an ask across a fetch.
const SLOW: u64 = 4;

fn scenarios() -> Vec<Sc> {
    // a scenario of the solar fetch: the feed, the waits, the requests
    let sc = |name, every: u64, retry: u64, reply: String, asks: Vec<Ask>| {
        let mut s = Sc::new(name, "/solar", "W1GIV_SOLAR_URL", reply, asks);
        s.env = vec![
            ("W1GIV_SOLAR_EVERY_MS", (every * SLOW).to_string()),
            ("W1GIV_SOLAR_RETRY_MS", (retry * SLOW).to_string()),
        ];
        s.tail *= SLOW;
        s.features = "solar";
        s.owns = Some("solar");
        s.health = Some("solar");
        s.skip = vec!["perf_solar"];
        s.after = Some(after);
        s
    };
    let get = |at: u64| get(at * SLOW, "/api/solar");
    let ask = |at: u64, m, p: &str, h: &[(&'static str, &'static str)]| ask(at * SLOW, m, p, h);
    let fresh = feed(&stamp(30), "142");
    let old = feed(&stamp(10 * 60 + 30), "98");
    let mut v = vec![];

    // 1. steady: three fetches, the answers (compressed, tagged, HEAD, a changed body after a fetch)
    v.push(sc(
        "steady",
        800,
        400,
        reply_ok(&fresh),
        vec![
            get(300).seen(1),
            get(350),
            ask(
                380,
                "GET",
                "/api/solar",
                &[("Accept-Encoding", "gzip"), ("If-None-Match", "ETAG")],
            ),
            ask(400, "HEAD", "/api/solar", &[]),
            ask(420, "GET", "/api/solar", &[]),
            ask(440, "GET", "/api/solar", &[("Accept-Encoding", "br")]),
            ask(460, "POST", "/api/solar", &[]),
            get(1100).seen(2),
            get(1900).seen(3),
        ],
    ));

    // 2. no answer, then one, then failures with the reading kept, then recovery
    v.push(sc("fail-and-recover", 1000, 500, format!(
        "if ([0, 1, 3, 4].includes(n)) return {{ status: 500, body: 'boom' }}; return {{ body: {} }};", lit(&fresh)), vec![
        get(250).seen(1), get(750).seen(2), get(1500).seen(3), get(2250).seen(4), get(2750).seen(5), get(3500).seen(6),
    ]));

    // 3. every kind of failure, the last a feed with a byte order mark
    v.push(sc("failure-kinds", 1000, 500, format!(
        "if (n === 0) return {{ body: '<html>maintenance</html>' }}; if (n === 1) return {{ status: 404, body: 'gone' }}; \
         if (n === 2) return {{ body: '' }}; if (n === 3) return {{ close: true }}; \
         if (n === 4) return {{ cut: '<solar><solardata><updated>' }}; return {{ body: '\\ufeff' + {} }};", lit(&fresh)), vec![
        get(250).seen(1), get(750).seen(2), get(1250).seen(3), get(1750).seen(4), get(2250).seen(5), get(2750).seen(6),
    ]));

    // 4. the stored copy shows at once; the first fetch waits until it is `every` (16 s) old. The copy is made before the
    //    server starts, so a slow start moves the fetch towards the second ask: past 10 s the side is run again.
    let mut s = sc(
        "stored-copy",
        4000,
        400,
        reply_ok(&feed(&stamp(20), "151")),
        vec![get(300), get(700), get(4100)],
    );
    s.prep = Some(stored(200, feed(&stamp(45), "133")));
    s.max_start = Some(10_000);
    v.push(s);

    // 5. an old stored copy: fetched at once; the feed then fails and the reading stays, with the error and its age
    let mut s = sc(
        "stored-copy-feed-down",
        1000,
        400,
        "return { status: 503, body: 'down' };".into(),
        vec![get(150).seen(1), get(500).seen(2), get(900).seen(3)],
    );
    s.prep = Some(stored_at("2025-01-01T00:00:00.000Z", old.clone()));
    v.push(s);

    // 6. a stored copy that is not the feed: nothing to show until a fetch works
    let mut s = sc(
        "stored-copy-garbage",
        1000,
        400,
        "if (n < 2) return { status: 500, body: 'x' }; return { body: ".to_string()
            + &lit(&fresh)
            + " };",
        vec![get(150).seen(1), get(500).seen(2), get(900).seen(3)],
    );
    s.prep = Some(stored_at("2025-01-01T00:00:00.000Z", "not xml".into()));
    v.push(s);

    // 7. N0NBH itself stopped: its time is over six hours old
    v.push(sc(
        "n0nbh-stopped",
        1000,
        400,
        reply_ok(&old),
        vec![get(250).seen(1), get(600)],
    ));

    // 8. odd feeds: no readable time, missing tags, numbers JavaScript reads its own way, a band seen only by night
    let odd = "<solardata><updated>soon</updated><solarflux> 0x10 </solarflux><aindex>1e2</aindex><kindex></kindex><xray></xray>\
               <sunspots>-0</sunspots><solarwind>12abc</solarwind><magneticfield>.5</magneticfield><aurora>Infinity</aurora>\
               <protonflux>1_0</protonflux><electonflux>-3.25e-7</electonflux><muf>  </muf>\
               <band name=\"20m\" time=\"night\">Poor</band><band name=\"20m\" time=\"night\">Good</band>\
               <phenomenon name=\"a\" location=\"b\"></phenomenon></solardata>";
    v.push(sc(
        "odd-feed",
        1000,
        400,
        reply_ok(odd),
        vec![get(250).seen(1), get(600)],
    ));
    let odd2 = "<solardata><updated>31 Feb 2026 2575 GMT</updated><solarflux>99999999999999999999</solarflux></solardata>".to_string();
    v.push(sc(
        "odd-time",
        1000,
        400,
        reply_ok(&odd2),
        vec![get(250).seen(1)],
    ));
    v
}

/// The hourly readings (the hour itself is left out: a run may straddle one) and what only the Rust side keeps in the log.
fn after(c: &Connection, rust: bool) -> Vec<String> {
    let mut out: Vec<String> = c
        .prepare("SELECT at % 3600000, sfi, a, k, ssn, xray FROM perf_solar ORDER BY at")
        .unwrap()
        .query_map([], |r| {
            Ok(format!(
                "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                r.get::<_, i64>(0)?,
                r.get::<_, Option<f64>>(1)?,
                r.get::<_, Option<f64>>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<String>>(5)?
            ))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    let had: bool = c
        .query_row(
            "SELECT 1 FROM state WHERE k = 'solar.error'",
            [],
            |_| Ok(()),
        )
        .is_ok();
    // the Rust side keeps the error of its last attempt in the log for the TypeScript health; the TypeScript side has it in memory
    c.execute("DELETE FROM state WHERE k = 'solar.error'", [])
        .unwrap();
    if had && !rust {
        out.push("the TypeScript side wrote solar.error".into());
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_fetches_and_answers_like_the_typescript_loop() {
    run_all(scenarios(), "solar").await;
}
