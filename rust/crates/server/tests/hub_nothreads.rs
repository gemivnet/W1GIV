//! Halt when no thread can be made. A test binary of its own: the limit is the whole process's.

#[path = "support/hub_ours.rs"]
mod common;
#[path = "support/hub_sides.rs"]
mod sides;

use common::*;
use sides::*;

fn no_threads(yes: bool) {
    // SAFETY: plain system calls on a struct of our own
    unsafe {
        let mut l: libc::rlimit = std::mem::zeroed();
        libc::getrlimit(libc::RLIMIT_NPROC, &mut l);
        l.rlim_cur = if yes { 1 } else { l.rlim_max };
        assert_eq!(libc::setrlimit(libc::RLIMIT_NPROC, &l), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn halt_stops_everything_with_no_thread_to_be_had() {
    if skip() {
        return;
    }
    let o = ours(&[], "").await;
    o.connect(&idle()).await;
    send_cw(&o).await;
    // the client's connection and the server's workers are there before the limit
    halt(&o).await;
    until_cmd(&o, "\\stop_morse", 1).await;
    send_cw_again(&o).await;
    let gate = o.app.radio.gate.seen();
    let halts = o.count(HALT);
    let stops = count_cmd(&o, "\\stop_morse");
    no_threads(true);
    let refused = std::thread::Builder::new().spawn(|| ()).is_err();
    let answer = halt(&o).await;
    no_threads(false);
    if !refused {
        eprintln!("the thread limit does not hold here (root?): NOT tested");
        return;
    }
    assert_eq!(answer.0, 200, "{}", answer.1);
    o.sent(HALT, halts + 1).await;
    assert!(o.app.radio.gate.seen() > gate);
    until_cmd(&o, "\\stop_morse", stops + 1).await;
}

async fn send_cw_again(o: &Ours) {
    let sent = count_cmd(o, "b ");
    ok(
        o,
        "/api/rigs/active/morse",
        serde_json::json!({"text": "TEST"}),
    )
    .await;
    until_cmd(o, "b ", sent + 1).await;
}
