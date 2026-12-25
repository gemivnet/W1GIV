//! A Halt on a machine with no thread left, with a dead address on the stuck list. Its own binary: the limit is the
//! whole process's.
#![cfg(target_os = "linux")]
#[macro_use]
#[path = "support/radio.rs"]
mod radio;
use radio::*;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use w1giv_server::radio::rig_tune_jobs as jobs;
use w1giv_server::radio::{self as unit};

/// Set the soft limit on this user's processes, as this process sees it; the one before is returned.
fn threads(limit: u64) -> u64 {
    let mut old = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both point at a whole rlimit that outlives the calls
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NPROC, &mut old), 0);
        let soft = libc::rlimit {
            rlim_cur: limit.min(old.rlim_max),
            rlim_max: old.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_NPROC, &soft), 0);
    }
    old.rlim_cur
}

// no thread here either: what came in is read by the test, afterwards
fn arrived(l: &TcpListener, held: &mut Vec<TcpStream>) -> Vec<String> {
    let mut said = vec![];
    while let Ok((mut s, _)) = l.accept() {
        s.set_nonblocking(true).unwrap();
        let mut text = String::new();
        // written and let go of: what was said, then the end. A caller still waiting for an answer is not one
        if s.read_to_string(&mut text).is_ok() {
            said.push(text);
        }
        held.push(s);
    }
    said
}

safety!(halt_without_a_thread_waits_for_no_address, {
    // takes connections, says nothing
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = u32::from(l.local_addr().unwrap().port());
    let cw =
        format!("INSERT OR REPLACE INTO state VALUES ('cw.keyed', '[[1,\"127.0.0.1\",{port}]]')");
    let o = ours_after(&[], &cw).await;
    let a = o.app.clone();
    tokio::task::spawn_blocking(move || {
        for rig in [2, 3] {
            jobs::rescue(&a, rig, Some(("127.0.0.1".into(), port)));
        }
    })
    .await
    .unwrap();
    let mut held = vec![];
    tokio::time::sleep(Duration::from_millis(100)).await;
    arrived(&l, &mut held);
    held.clear();
    let old = threads(1);
    let can = std::thread::Builder::new().spawn(|| ()).is_ok();
    let at = Instant::now();
    drop(unit::halt(&o.app));
    let took = at.elapsed();
    std::thread::sleep(Duration::from_millis(100));
    let said = arrived(&l, &mut held);
    let asked = unit::unconfirmed(&o.app);
    threads(old);
    assert!(!can, "a thread was to be had: nothing was tested");
    assert!(took < Duration::from_secs(2), "Halt waited: {took:?}");
    assert!(asked);
    let count = |what: &str| said.iter().filter(|s| *s == what).count();
    assert!(count("+T 0\n") >= 2, "{said:?}");
    assert!(count("+\\stop_morse\n") >= 1, "{said:?}");
});
