//! What the server's own log is told. Alone in its binary: the subscriber that listens is the process's.

#[macro_use]
#[path = "support/radio.rs"]
mod radio;

use radio::*;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use w1giv_server::radio::{self as unit};

#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// After a restart there is no WSJT-X to show the notice on: it is in the log all the same, and once.
safety!(a_rescue_nobody_can_see_is_in_the_log_once, {
    let kept = Kept::default();
    let into = kept.clone();
    tracing_subscriber::fmt()
        .with_writer(move || into.clone())
        .init();
    let o = ours(&[]).await;
    o.side.rig.set(|s| (s.ptt, s.stuck) = (1, true));
    o.side
        .sql("INSERT INTO state (k, v) VALUES ('tune.keyed', '1')");
    unit::rig_tune_jobs::resume_unkeying(&o.app);
    let end = Instant::now() + Duration::from_secs(60);
    while o.side.rig.count("T 0") < 3 {
        assert!(Instant::now() < end, "never tried three times");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let text = String::from_utf8_lossy(&kept.0.lock().unwrap()).into_owned();
    assert_eq!(
        text.matches("did not confirm that a tune carrier is off")
            .count(),
        1,
        "{text}"
    );
    o.side
        .rig
        .set(|s| (s.ptt, s.stuck, s.said) = (0, false, None));
});
