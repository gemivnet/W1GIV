//! `supervise`: a crashed app is started again without a loop, the radio it left keyed is unkeyed, and a new version that
//! does not stay up gives way to the one before. Stand-in apps are shell scripts; invented data only.
#![cfg(unix)]
mod common;
use common::write_script as script;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;
use w1giv_station::supervise::{FAILED, ON_TRIAL, Rules, supervise};

async fn run(app: &Path, home: &Path, steady_ms: u64) -> i32 {
    let rules = Rules {
        waits: vec![Duration::from_millis(20); 3],
        steady: Duration::from_millis(steady_ms),
        put_back_for: Duration::from_millis(1500),
    };
    let (_keep, stop) = tokio::sync::watch::channel(false);
    supervise(app, &["run".to_string()], home, &rules, stop).await
}

fn starts(file: &Path) -> usize {
    std::fs::read_to_string(file).map_or(0, |s| s.lines().count())
}

#[tokio::test]
async fn supervise_starts_a_crashed_app_again_and_stops_when_it_ends_on_purpose() {
    let d = tempfile::tempdir().unwrap();
    let (app, count) = (d.path().join("app"), d.path().join("count"));
    let c = count.display();
    script(
        &app,
        &format!("echo x >> '{c}'\n[ $(wc -l < '{c}') -ge 3 ]"),
    );
    assert_eq!(run(&app, d.path(), 5000).await, 0);
    assert_eq!(starts(&count), 3);
}

#[tokio::test]
async fn supervise_gives_up_on_an_app_that_keeps_crashing() {
    let d = tempfile::tempdir().unwrap();
    let (app, count) = (d.path().join("app"), d.path().join("count"));
    script(&app, &format!("echo x >> '{}'\nexit 1", count.display()));
    assert_eq!(run(&app, d.path(), 5000).await, 1);
    assert_eq!(starts(&count), 4);
}

#[tokio::test]
async fn supervise_unkeys_the_radio_a_crashed_app_left_keyed() {
    let d = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut b = [0u8; 16];
        let n = s.read(&mut b).unwrap();
        s.write_all(b"RPRT 0\n").unwrap();
        String::from_utf8_lossy(&b[..n]).into_owned()
    });
    std::fs::write(d.path().join("keyed"), port.to_string()).unwrap();
    let (app, once) = (d.path().join("app"), d.path().join("once"));
    let o = once.display();
    script(
        &app,
        &format!("[ -f '{o}' ] && exit 0\ntouch '{o}'\nexit 1"),
    );
    assert_eq!(run(&app, d.path(), 5000).await, 0);
    assert_eq!(heard.join().unwrap(), "T 0\n");
}

#[tokio::test]
async fn supervise_puts_back_a_new_version_that_does_not_stay_up() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    std::fs::create_dir_all(d.path().join("app/previous")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let app = d.path().join("app/w1giv-station");
    script(&app, "exit 1");
    script(&d.path().join("app/previous/w1giv-station"), "exit 0");
    std::fs::write(home.join(ON_TRIAL), "1.3.0").unwrap();
    assert_eq!(run(&app, &home, 5000).await, 0);
    assert_eq!(std::fs::read_to_string(home.join(FAILED)).unwrap(), "1.3.0");
    assert!(!home.join(ON_TRIAL).exists());
}

#[tokio::test]
async fn supervise_ends_when_another_installer_has_replaced_the_app() {
    let d = tempfile::tempdir().unwrap();
    let (app, count) = (d.path().join("app"), d.path().join("count"));
    let c = count.display();
    // (what an installer does to a supervisor it does not know: the app is ended and another file is in its place)
    script(
        &app,
        &format!("echo x >> '{c}'\necho '# another version' >> \"$0\"\nexit 1"),
    );
    assert_eq!(run(&app, d.path(), 5000).await, 0);
    assert_eq!(starts(&count), 1);
}

#[tokio::test]
async fn supervise_ends_the_trial_of_a_version_that_stays_up() {
    let d = tempfile::tempdir().unwrap();
    let app = d.path().join("app");
    script(&app, "sleep 0.5");
    std::fs::write(d.path().join(ON_TRIAL), "1.3.0").unwrap();
    assert_eq!(run(&app, d.path(), 100).await, 0);
    assert!(!d.path().join(ON_TRIAL).exists() && !d.path().join(FAILED).exists());
}
