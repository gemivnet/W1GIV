//! The lane that runs the Windows calls: a call that gets no answer must never do its action later, and nothing queued
//! behind it runs (the PowerShell host this replaces was killed, so nothing late ever happened).
use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use w1giv_station::lane::Lane;

fn flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[tokio::test]
async fn lane_a_job_that_times_out_never_does_its_action_afterwards() {
    let lane = Lane::new("test");
    let acted = flag();
    let a = acted.clone();
    let r: Result<()> = lane
        .call("slow", 50, move |t| {
            std::thread::sleep(Duration::from_millis(300));
            t.check()?; // right before the side effect
            a.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(r.is_err(), "no answer in time");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!acted.load(Ordering::SeqCst), "the late job did nothing");
}

#[tokio::test]
async fn lane_jobs_queued_behind_a_timed_out_one_are_dropped_not_run_later() {
    let lane = Arc::new(Lane::new("test"));
    let ran = flag();
    let l2 = lane.clone();
    let first = tokio::spawn(async move {
        l2.call("stuck", 100, |_| {
            std::thread::sleep(Duration::from_millis(400));
            Ok(())
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let r2 = ran.clone();
    // queued behind the stuck one, its caller willing to wait much longer
    let second = lane
        .call("queued", 5_000, move |_| {
            r2.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(first.await.unwrap().is_err());
    assert!(
        second.is_err(),
        "rejected, as the host's pending calls were"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!ran.load(Ordering::SeqCst), "the queued job never ran");
}

#[tokio::test]
async fn lane_after_a_timeout_the_next_call_runs_at_once_on_a_fresh_thread() {
    let lane = Lane::new("test");
    let _ = lane
        .call("stuck", 50, |_| {
            std::thread::sleep(Duration::from_millis(600));
            Ok(())
        })
        .await;
    let t0 = std::time::Instant::now();
    let v = lane.call("next", 1_000, |_| Ok(7)).await.unwrap();
    assert_eq!(v, 7);
    assert!(
        t0.elapsed() < Duration::from_millis(300),
        "did not wait for the stuck thread"
    );
}

#[tokio::test]
async fn lane_a_caller_that_goes_away_cancels_its_job() {
    let lane = Arc::new(Lane::new("test"));
    let acted = flag();
    // a long job holds the thread; the caller of the second drops its future before it starts
    let l2 = lane.clone();
    let hold = tokio::spawn(async move {
        l2.call("hold", 2_000, |_| {
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let a = acted.clone();
    let l3 = lane.clone();
    let second = tokio::spawn(async move {
        l3.call("dropped", 2_000, move |t| {
            t.check()?;
            a.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    second.abort();
    hold.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!acted.load(Ordering::SeqCst));
}

#[tokio::test]
async fn lane_a_halt_lane_runs_a_late_job_anyway() {
    let lane = Lane::always("halt");
    let count = Arc::new(AtomicU32::new(0));
    let c = count.clone();
    let r: Result<()> = lane
        .call("halt", 50, move |t| {
            std::thread::sleep(Duration::from_millis(200));
            t.check()?; // always passes on this lane
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(r.is_err());
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "a late Halt is harmless and still goes out"
    );
}

#[tokio::test]
async fn lane_close_drops_what_is_queued() {
    let lane = Arc::new(Lane::new("test"));
    let ran = flag();
    let l2 = lane.clone();
    let hold = tokio::spawn(async move {
        l2.call("hold", 2_000, |_| {
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let r2 = ran.clone();
    let l3 = lane.clone();
    let queued = tokio::spawn(async move {
        l3.call("queued", 2_000, move |_| {
            r2.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    lane.close();
    let _ = hold.await;
    assert!(queued.await.unwrap().is_err());
    assert!(!ran.load(Ordering::SeqCst));
}

#[tokio::test]
async fn lane_after_a_job_panics_the_next_call_still_runs_on_a_fresh_thread() {
    let lane = Lane::new("test");
    let r: Result<()> = lane.call("boom", 1_000, |_| panic!("a job panicked")).await;
    assert!(r.is_err());
    // let the dead thread's receiver go away
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(lane.call("next", 1_000, |_| Ok(3)).await.unwrap(), 3);
}

#[tokio::test]
async fn lane_after_close_every_call_answers_closed_and_nothing_runs() {
    let lane = Lane::new("test");
    assert_eq!(lane.call("a", 1_000, |_| Ok(1)).await.unwrap(), 1);
    lane.close();
    let ran = flag();
    let r2 = ran.clone();
    let r: Result<()> = lane
        .call("b", 1_000, move |_| {
            r2.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert_eq!(r.unwrap_err().to_string(), "closed");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!ran.load(Ordering::SeqCst));
}
