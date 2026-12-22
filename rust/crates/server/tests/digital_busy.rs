//! What the Digital page's advice and the hub's writes do while another program holds the log, when a row is no good,
//! when too much waits and when the log's folder cannot be written; and the LoTW user list from a stand-in. Needs `tsx`
//! to make the log; `W1GIV_SKIP_CONTRACT=1` skips it on purpose.

use std::io::{Read, Write};
use std::time::{Duration, Instant};
use w1giv_server::digital::view::View;
use w1giv_server::digital::{self, advice, kept, lotw, pending, record, unlogged};

#[path = "support/digital_log.rs"]
mod digital_log;
use digital_log::*;

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

fn message(at: i64) -> record::Message {
    record::Message {
        at: at as f64,
        band: "20m".into(),
        dial: 14_074_000.0,
        df: 1500.0,
        mode: "FT8".into(),
        snr: -10.0,
        message: "CQ K1ABC EM29".into(),
        call: Some("K1ABC".into()),
    }
}

fn rx(at: i64) -> record::Rx {
    record::Rx {
        at: at as f64,
        band: "20m".into(),
        freq: 14_075_000.0,
        mode: "FT8".into(),
        call: "K1ABC".into(),
        grid: None,
        snr: -10.0,
        dt: 0.1,
    }
}

fn tx(start: i64) -> record::Tx {
    record::Tx {
        start: start as f64,
        end: (start + 12_640) as f64,
        band: "20m".into(),
        freq: 14_075_000.0,
        mode: "FT8".into(),
        msg: "K1ABC N0CALL DM79".into(),
        watts: Some(50.0),
        fwd: Some(40.0),
        swr: Some(1.2),
        swr_peak: None,
        alc: None,
    }
}

#[test]
fn nothing_is_lost_while_the_log_is_busy() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("lost", &[]);
    let app = &log.app;
    let held = log.hold();
    let started = Instant::now();
    for i in 0..3000 {
        record::record_message(app, message(1_000_000 + i));
        record::record_rx(app, rx(1_000_000 + i));
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "recording waited for the log: {:?}",
        started.elapsed()
    );
    record::record_tx(app, tx(5_000_000));
    record::flush(app);
    assert_eq!(record::waiting(app), (3000, 3001));
    let kept = pending::log_or_hold(app, now(), &rec("K1ABC"), "WSJT-X", None, "unheard");
    assert!(
        kept.id.is_none() && kept.kept.is_some(),
        "a busy log takes no QSO: it is kept: {kept:?}"
    );
    assert_eq!(unlogged::count(app, &app.db.path), 1);
    // a question is still answered, without the writes
    let answered = digital::with_log(app, now(), |cx| advice::advice(cx, &View::default(), &[]));
    assert!(answered.is_ok(), "{answered:?}");
    drop(held);
    record::flush(app);
    assert_eq!(record::waiting(app), (0, 0));
    assert_eq!(log.count("digital_messages"), 3000);
    assert_eq!(log.count("perf_rx"), 3000);
    assert_eq!(log.count("perf_tx"), 1);
    let stored = kept::retry_kept(app, now(), |_, _, _| false);
    assert_eq!(stored.len(), 1);
    assert!(stored[0].held.created, "{stored:?}");
    assert_eq!(unlogged::count(app, &app.db.path), 0);
}

#[test]
fn a_tick_writes_what_waits_once_it_may() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("tick", &[]);
    let app = &log.app;
    let held = log.hold();
    record::record_message(app, message(1));
    record::tick(app);
    drop(held);
    // not tried again for a second after a busy log
    let started = Instant::now();
    while record::waiting(app).0 > 0 {
        assert!(started.elapsed() < Duration::from_secs(60), "never written");
        record::tick(app);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert_eq!(log.count("digital_messages"), 1);
}

#[test]
fn only_the_oldest_go_when_too_much_waits_and_a_bad_row_does_not_stop_the_rest() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("full", &[]);
    let app = &log.app;
    let held = log.hold();
    let extra = 500;
    for i in 0..(record::KEEP_WAITING + extra) {
        record::record_message(app, message(i as i64));
    }
    assert_eq!(record::waiting(app).0, record::KEEP_WAITING);
    drop(held);
    record::flush(app);
    assert_eq!(log.count("digital_messages"), record::KEEP_WAITING as i64);
    let first: i64 = log
        .open()
        .query_row("SELECT MIN(at) FROM digital_messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(first, extra as i64);

    record::record_rx(app, rx(1));
    let mut bad = rx(2);
    bad.snr = f64::NAN; // NULL in a column that may not be
    record::record_rx(app, bad);
    record::record_rx(app, rx(3));
    record::flush(app);
    assert_eq!(record::waiting(app), (0, 0));
    assert_eq!(log.count("perf_rx"), 2);
}

#[test]
fn a_qso_is_kept_elsewhere_when_the_folder_cannot_take_it() {
    if skipped() {
        return;
    }
    let _one = ONE.blocking_lock();
    let log = Log::new("elsewhere", &[]);
    let app = &log.app;
    let files = unlogged::files(&app.db.path);
    let _ = std::fs::remove_file(&files[1]);
    std::fs::create_dir(&files[0]).unwrap(); // nothing can be appended to a folder
    let u = unlogged::Unlogged {
        rec: rec("K1ABC"),
        instance: "WSJT-X".into(),
        hold: None,
        await73: false,
    };
    assert_eq!(
        unlogged::keep(app, &app.db.path, u.clone()),
        Some(files[1].clone())
    );
    std::fs::remove_dir(&files[0]).unwrap();
    // after a restart it is read again from there
    let again = log.again();
    assert_eq!(unlogged::count(&again, &again.db.path), 1);
    let mut seen = vec![];
    assert_eq!(
        unlogged::drain(&again, &again.db.path, |x| {
            seen.push(x.clone());
            true
        }),
        1
    );
    assert_eq!(seen, vec![u]);
    assert!(!files[0].exists() && !files[1].exists());
}

/// A stand-in that answers every request with `body`.
fn stand_in(body: String) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/users.csv", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            let mut req = [0u8; 4096];
            let _ = c.read(&mut req);
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lotw_list_is_loaded_weekly_and_waits_for_a_busy_log() {
    if skipped() {
        return;
    }
    let _one = ONE.lock().await;
    let csv: String = (0..5000)
        .map(|i| format!("K{}AB,2026-01-02,12:00:00\n", i))
        .collect();
    let url = stand_in(csv);
    let log = Log::new("lotw", &[("W1GIV_LOTW_USERS_URL", &url)]);
    let app = &log.app;
    let t = 1_781_546_400_000;
    let too_few = lotw::refresh(app, t, 6000).await;
    assert_eq!(too_few, Err("LoTW user list: only 5000 calls".into()));
    assert_eq!(log.count("digital_lotw"), 0);

    let held = log.hold();
    let a = app.clone();
    let running = tokio::spawn(async move { lotw::refresh(&a, t, 4000).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!running.is_finished(), "it waits for the other program");
    drop(held);
    assert_eq!(running.await.unwrap(), Ok(lotw::Refreshed::Loaded(5000)));
    assert_eq!(log.count("digital_lotw"), 5000);
    let found = digital::with_log(app, t, |cx| {
        Ok((lotw::lotw_of(cx, "K7AB/P")?, lotw::lotw_of(cx, "ZZ9ZZ")?))
    })
    .unwrap();
    assert_eq!(found, (Some(Some("2026-01-02".into())), Some(None)));
    assert_eq!(
        lotw::refresh(app, t + 6 * 86_400_000, 4000).await,
        Ok(lotw::Refreshed::Fresh)
    );
    assert_eq!(
        lotw::refresh(app, t + 7 * 86_400_000, 4000).await,
        Ok(lotw::Refreshed::Loaded(5000))
    );

    let off = Log::new("lotw-off", &[("W1GIV_LOTW_USERS", "off")]);
    assert_eq!(
        lotw::refresh(&off.app, t, 1).await,
        Ok(lotw::Refreshed::Off)
    );
}
