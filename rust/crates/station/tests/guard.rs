//! The guard in front of rigctld (src/guard.rs): a web page on the radio computer cannot key the radio through it, honest
//! rig clients pass as before, and nothing about the guard leaves the radio keyed. The twin of
//! test/station-guard.test.ts. Invented data only.
mod common;
use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use w1giv_station::civ::{CivBus, CivRadio, serve_radio};
#[cfg(unix)]
use w1giv_station::guard::read_hidden;
use w1giv_station::guard::{Guard, RigAddr, addr_in_cmd, check_line, pick_addr};

/// A rigctld that does what the real one does with a POST: runs any line it knows and skips the rest.
#[derive(Default)]
struct Rig {
    got: std::sync::Mutex<String>,
    keyed: std::sync::atomic::AtomicBool,
    open: AtomicUsize,
    stop: tokio::sync::Notify,
}

impl Rig {
    fn got(&self) -> String {
        self.got.lock().unwrap().clone()
    }
    fn keyed(&self) -> bool {
        self.keyed.load(Ordering::SeqCst)
    }
}

async fn rig() -> (Arc<Rig>, u16) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let st = Arc::new(Rig::default());
    let s = st.clone();
    tokio::spawn(async move {
        loop {
            let sock = tokio::select! {
                a = l.accept() => a.unwrap().0,
                _ = s.stop.notified() => return,
            };
            let s = s.clone();
            tokio::spawn(async move {
                s.open.fetch_add(1, Ordering::SeqCst);
                let (mut sock, mut buf, mut chunk) = (sock, String::new(), [0u8; 4096]);
                loop {
                    let n = tokio::select! {
                        r = sock.read(&mut chunk) => r.unwrap_or(0),
                        _ = s.stop.notified() => 0,
                    };
                    if n == 0 {
                        break;
                    }
                    let text: String = chunk[..n].iter().map(|&b| b as char).collect();
                    s.got.lock().unwrap().push_str(&text);
                    buf.push_str(&text);
                    while let Some(nl) = buf.find('\n') {
                        let line = buf[..nl].trim().to_string();
                        buf.drain(..=nl);
                        if line == "T 1" || line == "+T 1" {
                            s.keyed.store(true, Ordering::SeqCst);
                        }
                        if line == "T 0" || line == "+T 0" {
                            s.keyed.store(false, Ordering::SeqCst);
                        }
                        let _ = sock.write_all(b"RPRT 0\n").await;
                    }
                }
                s.open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (st, port)
}

async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = tokio::time::Instant::now() + Duration::from_secs(8);
    while !done() {
        assert!(tokio::time::Instant::now() < end, "timed out: {what}");
        sleep(Duration::from_millis(20)).await;
    }
}

async fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

async fn guard_to(to: u16) -> (Guard, u16) {
    let target = move || {
        Some(RigAddr {
            host: "127.0.0.1".into(),
            port: to,
        })
    };
    let guard = Guard::new(Arc::new(target), "127.0.0.1");
    // (a free port can be taken before it is listened on: another then)
    loop {
        let port = free_port().await;
        if guard.listen(port).await.is_ok() {
            return (guard, port);
        }
    }
}

async fn connect(port: u16) -> TcpStream {
    TcpStream::connect(("127.0.0.1", port)).await.unwrap()
}

/// What comes back until `want` is in it, or the connection ends (`want` None).
async fn read_until(s: &mut TcpStream, want: Option<&str>) -> (String, bool) {
    let (mut got, mut chunk) = (String::new(), [0u8; 4096]);
    loop {
        if want.is_some_and(|w| got.contains(w)) {
            return (got, false);
        }
        match timeout(Duration::from_secs(3), s.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => got.push_str(&String::from_utf8_lossy(&chunk[..n])),
            Ok(_) => return (got, true),
            Err(_) => panic!("neither {want:?} nor closed: {got:?}"),
        }
    }
}

const POST: &str = "POST / HTTP/1.1\r\nHost: 127.0.0.1:4532\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\nT 1\n";

#[tokio::test]
async fn guard_a_post_with_t_1_keys_a_rigctld_and_reaches_none_behind_the_guard() {
    let (st, to) = rig().await;
    let mut bare = connect(to).await;
    bare.write_all(POST.as_bytes()).await.unwrap();
    wait_for("the bare rigctld is keyed", || st.keyed()).await;
    st.keyed.store(false, Ordering::SeqCst);
    st.got.lock().unwrap().clear();
    let (_g, port) = guard_to(to).await;
    let mut c = connect(port).await;
    c.write_all(POST.as_bytes()).await.unwrap();
    assert!(read_until(&mut c, None).await.1);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(st.got(), "");
    assert!(!st.keyed());
}

#[tokio::test]
async fn guard_http_later_tls_and_long_lines_close_and_nothing_of_them_goes_on() {
    let long = format!("{}\nT 1\n", "f ".repeat(600));
    let endless = "f".repeat(5000);
    for (first, bad) in [
        ("f\n", "GET /x HTTP/1.1\nT 1\n"),
        ("f\n", "X-Thing: 1\nT 1\n"),
        ("", "/T 1\nT 1\n"),
        ("", "\x16\x03\x01\x02\x00T 1\n"),
        ("f\n", "T \x001\nT 1\n"),
        ("f\n", long.as_str()),
        ("", endless.as_str()),
    ] {
        let (st, to) = rig().await;
        let (_g, port) = guard_to(to).await;
        let mut c = connect(port).await;
        c.write_all(format!("{first}{bad}").as_bytes())
            .await
            .unwrap();
        assert!(read_until(&mut c, None).await.1, "{bad:?}");
        sleep(Duration::from_millis(50)).await;
        assert_eq!(st.got(), first, "{bad:?}");
    }
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut c = connect(port).await;
    c.set_nodelay(true).unwrap();
    for b in POST.bytes() {
        if c.write_all(&[b]).await.is_err() {
            break;
        }
        sleep(Duration::from_millis(1)).await;
    }
    assert!(read_until(&mut c, None).await.1);
    assert_eq!(st.got(), "");
}

#[tokio::test]
async fn guard_crlf_lines_and_a_line_in_pieces_pass_whole() {
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut c = connect(port).await;
    c.write_all(b"+f\r\n").await.unwrap();
    c.write_all(b"T ").await.unwrap();
    sleep(Duration::from_millis(50)).await;
    assert_eq!(st.got(), "+f\r\n", "half a line waits");
    c.write_all(b"0\r\n").await.unwrap();
    wait_for("both", || st.got() == "+f\r\nT 0\r\n").await;
}

// What Hamlib 4.7.1's NET rigctl (netrigctl.c, what WSJT-X uses) and the W1GIV server send
const SEND_RAW: &str = "+\\send_raw 14 xFE;xFE;x88;xE0;x08;xA0;x01;xFD";
const HONEST: &str = "\\chk_vfo|\\dump_state|\\get_powerstat|\\set_powerstat 1|f|F 14074000.000000|m|M PKTUSB 3000|M ?|\
V VFOA|v|T 0|T 1|t|s|S 0 VFOA|i|I 14076000|x|X USB 2400|l RFPOWER|L RFPOWER 0.500000|l STRENGTH|u TUNER|U TUNER 1|\
G TUNE|G FROM_VFO|G TO_VFO|j|J 0|z|n|\\get_dcd|\\get_lock_mode|\\set_lock_mode 0|\\get_vfo_info VFOA|y 0|q|_|1|\
\\get_rptr_shift|\\set_rptr_shift None|\\get_rptr_offs|\\get_ctcss_tone|\\get_ctcss_sql|\\get_func TONE|\
\\get_func TSQL|E 12|\\set_mem 12|B 1|b CQ CQ DE N0CALL w W /P?|\\send_morse TEST|\\stop_morse|\\get_clock|\
\\set_clock 2026-01-02T03:04:05+00|+f|+\\get_freq|;f|,\\get_mode|f m t|+f +m|2 0.5 14074000 USB|# a comment w||\
\\set_vfo_opt 0";

#[tokio::test]
async fn guard_what_wsjtx_and_the_server_send_passes_byte_for_byte_and_replies_come_back() {
    for line in HONEST.split('|').chain(["|f", SEND_RAW]) {
        assert_eq!(check_line(line, &mut false), None, "{line}");
    }
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut c = connect(port).await;
    let hello =
        format!("\\chk_vfo\n\\dump_state\nv\nf\nm\nM PKTUSB 3000\ns\nt\nT 1\nT 0\n{SEND_RAW}\n");
    c.write_all(hello.as_bytes()).await.unwrap();
    wait_for("all of it", || st.got() == hello).await;
    let all = "RPRT 0\n".repeat(hello.lines().count());
    assert!(!read_until(&mut c, Some(&all)).await.1);
    // VFO mode (rigctld -o, or set_vfo_opt): the VFO word comes first
    let mut vfo = false;
    for l in [
        "\\set_vfo_opt 1",
        "F VFOA 14074000",
        "f VFOA",
        "T VFOB 0",
        "\\dump_state",
    ] {
        assert_eq!(check_line(l, &mut vfo), None, "{l}");
    }
    assert!(
        check_line("t", &mut vfo).is_some(),
        "its VFO would be the next line"
    );
}

#[test]
fn guard_a_refused_command_cannot_be_hidden_in_a_line_or_across_lines() {
    let many = format!("\\send_raw 14 {}", vec!["x41"; 65].join(";"));
    let long_text = format!("b {}", "A".repeat(600));
    let long_word = format!("F {}", "1".repeat(600));
    for line in [
        "w \\0xfe",
        "W x 1",
        "f w",
        "fw",
        "f;w x",
        "+w x",
        "\\send_cmd x",
        "\\send_cmd_rx x 1",
        "M ? w x",
        "u ? w",
        "T 0 w x",
        "F 1 m w",
        "\"w x",
        "++w x",
        // a second punctuation character is a command ('*' is reset, which takes a word): what follows would shift
        ";* M w x",
        "**1 w",
        // a name split: rigctld reads the letter, skips spaces, reads the rest
        "\\s end_raw -1 x41",
        "\\ send_raw 1 x41",
        // send_raw in any form but the server's
        "f \\send_raw 14 x41",
        "\\send_raw -1 x41",
        "\\send_raw 14 0x41",
        "\\send_raw ; x41",
        "\\send_raw 999 x41",
        &many,
        "\\send_raw 14 x41;x",
        "\\send_raw 14",
        "\\send_raw",
        "+\\send_raw 14 x41 w x",
        // what would read on into the next line
        "F",
        "M USB",
        "b",
        &long_text,
        "H 0",
        "\\set_channel 0",
        &long_word,
        "Z",
        "\\nonsense",
        "f k(",
        "\\",
    ] {
        assert!(check_line(line, &mut false).is_some(), "{line}");
    }
}

#[tokio::test]
async fn guard_one_stalled_client_holds_up_no_other_and_closes_are_passed_on() {
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut stalled = connect(port).await;
    stalled.write_all(b"T ").await.unwrap();
    let mut c = connect(port).await;
    c.write_all(b"T 0\n").await.unwrap();
    assert!(!read_until(&mut c, Some("RPRT 0")).await.1);
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        st.open.load(Ordering::SeqCst),
        1,
        "connected to for a first line only"
    );
    stalled.write_all(b"0\n").await.unwrap();
    wait_for("two upstream", || st.open.load(Ordering::SeqCst) == 2).await;
    drop(c);
    wait_for("its upstream closed", || {
        st.open.load(Ordering::SeqCst) == 1
    })
    .await;
    // a client that sends and leaves at once: its line still arrives
    st.got.lock().unwrap().clear();
    let mut gone = connect(port).await;
    gone.write_all(b"T 0\n").await.unwrap();
    drop(gone);
    wait_for("arrived", || st.got().contains("T 0\n")).await;
    // rigctld ends: its clients hear it at once
    let mut d = connect(port).await;
    d.write_all(b"f\n").await.unwrap();
    assert!(!read_until(&mut d, Some("RPRT")).await.1);
    st.stop.notify_waiters();
    assert!(read_until(&mut d, None).await.1);
    sleep(Duration::from_millis(50)).await;
    let mut e = connect(port).await;
    e.write_all(b"f\n").await.unwrap();
    assert!(read_until(&mut e, None).await.1, "closed at its first line");
}

#[tokio::test]
async fn guard_the_civ_ports_close_on_what_a_browser_sends() {
    let bus = CivBus::new(
        Arc::new(|_, _, _| Box::pin(async { Ok(vec![]) })),
        Arc::new(|| Box::pin(async {})),
    );
    let radio = CivRadio::new(Arc::new(bus), "IC-735", None, Arc::new(|| 0)).unwrap();
    let port = free_port().await;
    let _srv = serve_radio(Arc::new(radio), "127.0.0.1", port)
        .await
        .unwrap();
    let mut ok = connect(port).await;
    ok.write_all(b"+t\r\n").await.unwrap();
    assert!(!read_until(&mut ok, Some("RPRT 0")).await.1);
    let mut c = connect(port).await;
    c.write_all(b"POST / HTTP/1.1\r\nHost: x\r\n\r\nF 7074000\n")
        .await
        .unwrap();
    let (got, closed) = read_until(&mut c, None).await;
    assert!(closed && got.is_empty(), "{got}");
}

#[test]
fn guard_rigctld_gets_a_new_hidden_address_read_back_from_its_command_line() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        let a = pick_addr(false);
        assert!(
            a.host.starts_with("127.") && !a.host.starts_with("127.0.0."),
            "{a:?}"
        );
        assert!(a.port >= 20_000);
        seen.insert((a.host, a.port));
    }
    assert_eq!(seen.len(), 200);
    assert_eq!(pick_addr(true).host, "127.0.0.1");
    let a = addr_in_cmd(
        "\"C:\\x\\rigctld-wsjtx.exe\" -m 3070 -r COM6 --port=4532 -T 127.3.4.5 -t 30123",
    );
    assert_eq!(
        a,
        Some(RigAddr {
            host: "127.3.4.5".into(),
            port: 30123
        })
    );
    assert_eq!(addr_in_cmd("rigctld -m 3070 -T 0.0.0.0 -t 4532"), None);
}

// ── the app around the guard ────────────────────────────────────────────────────────────────────────────────────
#[cfg(unix)]
mod app {
    use super::*;
    use w1giv_station::platform::Proc;

    /// An app with a fake rigctld as the hidden one; its rigctld program only writes down how it was started.
    async fn app(port: u16, fake: &FakeRigctld) -> Ctx {
        let h = hello_with(|h| h.config.radio.as_mut().unwrap().rigctld_port = Some(port));
        let cfg = h.config.clone();
        let c = agent_with(with_hello(h, |_, _| Reply::Json(serde_json::json!({})))).await;
        let exe = c.home.path().join("rigctld-stand-in");
        let args = c.home.path().join("args");
        write_script(
            &exe,
            &format!("echo \"$@\" > '{}'\nexec sleep 20", args.display()),
        );
        c.a.rig_settle_ms.store(1, Ordering::SeqCst);
        c.a.st().config = cfg;
        c.a.st().rigctld_exe = Some(exe.to_string_lossy().into_owned());
        *c.a.pick_rig_addr.lock().unwrap() = Some(RigAddr {
            host: "127.0.0.1".into(),
            port: fake.port,
        });
        c
    }

    #[tokio::test]
    async fn app_rigctld_is_hidden_the_station_port_relays_and_the_app_goes_around_the_guard() {
        let (fake, port) = (fake_rigctld().await, free_port().await);
        let c = app(port, &fake).await;
        let watched = Arc::new(AtomicUsize::new(0));
        let w = watched.clone();
        c.a.on_guard_up(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        c.a.start_rigctld().await.unwrap();
        assert_eq!(
            watched.load(Ordering::SeqCst),
            1,
            "the unkey watch starts with the guard"
        );
        let args = c.home.path().join("args");
        wait_for("started", || {
            std::fs::read_to_string(&args).is_ok_and(|t| !t.is_empty())
        })
        .await;
        let text = std::fs::read_to_string(&args).unwrap();
        assert!(
            text.trim()
                .ends_with(&format!("--port={port} -T 127.0.0.1 -t {}", fake.port)),
            "{text}"
        );
        assert_eq!(read_hidden(c.home.path()).unwrap().port, fake.port);
        let mut s = connect(port).await;
        s.write_all(b"T 1\n").await.unwrap();
        assert!(!read_until(&mut s, Some("RPRT 0")).await.1);
        c.a.guard.close();
        assert!(
            c.a.ptt(false).await,
            "unkeying does not depend on the guard"
        );
        assert_eq!(fake.ptt.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn app_a_port_it_cannot_have_is_reported_and_unkeying_still_works() {
        let fake = fake_rigctld().await;
        let holder = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = holder.local_addr().unwrap().port();
        let c = app(port, &fake).await;
        c.a.start_rigctld().await.unwrap();
        assert!(!c.a.guard.listening());
        assert!(c.a.ptt(false).await);
        let report = c.a.report(false).await;
        let said = format!("could not listen on port {port}");
        assert!(report["problems"].to_string().contains(&said), "{report}");
    }

    #[tokio::test]
    async fn app_a_hidden_rigctld_left_by_an_app_before_is_unkeyed_and_wsjtx_started_again() {
        let (fake, port) = (fake_rigctld().await, free_port().await);
        let c = app(port, &fake).await;
        fake.ptt.store(1, Ordering::SeqCst);
        c.a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
        c.p.wsjtx_running.store(true, Ordering::SeqCst);
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 999_999,
            cmd: format!(
                "rigctld -m 3070 --port={port} -T 127.0.0.1 -t {}",
                fake.port
            ),
        });
        c.a.start_rigctld().await.unwrap();
        assert!(c.a.guard.listening());
        assert!(c.a.st().need_wsjtx);
        wait_for("T 0", || fake.ptt.load(Ordering::SeqCst) == 0).await;
    }

    #[tokio::test]
    async fn app_an_older_versions_open_rigctld_is_replaced_only_when_the_station_is_idle() {
        // (the older one listens on the station's port itself)
        let (old, new) = (fake_rigctld().await, fake_rigctld().await);
        let (port, ptt) = (old.port, old.ptt.clone());
        let c = app(port, &new).await;
        c.a.st().station_on = true;
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 7,
            cmd: format!("rigctld -m 3070 -T 0.0.0.0 -t {port}"),
        });
        let (p, old) = (Arc::downgrade(&c.p), std::sync::Mutex::new(Some(old)));
        *c.p.hook.lock().unwrap() = Some(Arc::new(move |call: &str| {
            if call == "kill 7" {
                old.lock().unwrap().take();
                p.upgrade().unwrap().rigctld_procs.lock().unwrap().clear();
            }
        }));
        c.a.start_rigctld().await.unwrap();
        assert!(!c.a.guard.listening());
        let killed = || !c.p.calls_where(|x| x == "kill 7").is_empty();
        c.a.replace_open_rigctld(false).await.unwrap();
        assert!(!killed(), "not while the station is busy");
        ptt.store(1, Ordering::SeqCst);
        c.a.replace_open_rigctld(true).await.unwrap();
        assert!(!killed(), "not while the radio transmits");
        ptt.store(0, Ordering::SeqCst);
        c.a.st().last_wsjtx_restart = 1_000_000;
        c.a.replace_open_rigctld(true).await.unwrap();
        assert!(
            !killed(),
            "not when WSJT-X could not be started again at once"
        );
        c.a.st().last_wsjtx_restart = 0;
        c.a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
        c.p.wsjtx_running.store(true, Ordering::SeqCst);
        c.a.replace_open_rigctld(true).await.unwrap();
        assert!(killed());
        assert!(
            c.a.st().last_wsjtx_restart > 0,
            "WSJT-X restarted in the same step"
        );
        assert_eq!(read_hidden(c.home.path()).unwrap().port, new.port);
        // (the old listener may take a moment to go; the app's rig step tries again the same way)
        sleep(Duration::from_millis(50)).await;
        c.a.guard_up().await;
        assert!(c.a.guard.listening());
    }

    #[tokio::test]
    async fn app_the_guarded_rigctld_is_started_only_when_the_old_one_is_gone() {
        let (old, new) = (fake_rigctld().await, fake_rigctld().await);
        let port = old.port;
        let c = app(port, &new).await;
        c.a.st().station_on = true;
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 7,
            cmd: format!("rigctld -m 3070 -T 0.0.0.0 -t {port}"),
        });
        // it takes a while to go
        let (p, old) = (
            Arc::downgrade(&c.p),
            Arc::new(std::sync::Mutex::new(Some(old))),
        );
        *c.p.hook.lock().unwrap() = Some(Arc::new(move |call: &str| {
            if call == "kill 7" {
                let (p, old) = (p.clone(), old.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1200));
                    old.lock().unwrap().take();
                    if let Some(p) = p.upgrade() {
                        p.rigctld_procs.lock().unwrap().clear();
                    }
                });
            }
        }));
        c.a.start_rigctld().await.unwrap();
        c.a.replace_open_rigctld(true).await.unwrap();
        assert_eq!(read_hidden(c.home.path()).unwrap().port, new.port);
    }

    #[tokio::test]
    async fn app_the_wait_for_the_old_rigctld_is_5_s_of_clock_time_however_slow_the_look() {
        let (old, new) = (fake_rigctld().await, fake_rigctld().await);
        let port = old.port;
        let c = app(port, &new).await;
        c.a.st().station_on = true;
        // it never goes
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 7,
            cmd: format!("rigctld -m 3070 -T 0.0.0.0 -t {port}"),
        });
        c.a.start_rigctld().await.unwrap();
        let killed = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
        let k = killed.clone();
        *c.p.hook.lock().unwrap() = Some(Arc::new(move |call: &str| {
            if call == "kill 7" {
                k.lock()
                    .unwrap()
                    .get_or_insert_with(std::time::Instant::now);
            }
        }));
        let k = killed.clone();
        *c.p.before_processes.lock().unwrap() = Some(Arc::new(move || {
            if k.lock().unwrap().is_some() {
                std::thread::sleep(Duration::from_secs(1));
            }
        }));
        c.a.replace_open_rigctld(true).await.unwrap();
        let took = killed.lock().unwrap().expect("killed").elapsed();
        assert!(took < Duration::from_secs(11), "{took:?}");
    }

    /// The station app as far as the guard goes: the real Agent with its guard, watched as main.rs has it watched.
    async fn app_with_its_watch(home: std::path::PathBuf) {
        let port: u16 = std::env::var("W1GIV_GUARD_TEST_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let rig: u16 = std::env::var("W1GIV_GUARD_TEST_RIG")
            .unwrap()
            .parse()
            .unwrap();
        let p = Arc::new(FakePlatform::new(home.join("wsjtx").join("WSJT-X.ini")));
        let client = w1giv_station::client::Client::new("http://127.0.0.1:1/", Some("tok"));
        let a = w1giv_station::agent::Agent::new(p, client, "1.2.0", &home);
        let exe = home.join("rigctld-stand-in");
        write_script(&exe, "exec sleep 60");
        a.st().config =
            hello_with(|h| h.config.radio.as_mut().unwrap().rigctld_port = Some(port)).config;
        a.st().rigctld_exe = Some(exe.to_string_lossy().into_owned());
        *a.pick_rig_addr.lock().unwrap() = Some(RigAddr {
            host: "127.0.0.1".into(),
            port: rig,
        });
        a.watched_by(env!("CARGO_BIN_EXE_w1giv-station").into());
        a.start_rigctld().await.unwrap();
        assert!(a.guard.listening());
        std::fs::write(home.join("up"), "").unwrap();
        sleep(Duration::from_secs(60)).await;
    }

    struct Keyed {
        fake: FakeRigctld,
        app: std::process::Child,
        _home: tempfile::TempDir,
    }

    /// That app in a process of its own, its watch running, and keyed through its guard.
    async fn keyed_app() -> Keyed {
        let (fake, port) = (fake_rigctld().await, free_port().await);
        let home = tempfile::tempdir().unwrap();
        let app = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["app::app_to_be_killed", "--exact"])
            .env("W1GIV_GUARD_TEST_HOME", home.path())
            .env("W1GIV_GUARD_TEST_PORT", port.to_string())
            .env("W1GIV_GUARD_TEST_RIG", fake.port.to_string())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        wait_for("the app is up", || home.path().join("up").exists()).await;
        // past what the app sends at a start, and past the watch's own start
        sleep(Duration::from_millis(2500)).await;
        let mut wsjtx = connect(port).await;
        wsjtx.write_all(b"T 1\n").await.unwrap();
        wait_for("keyed", || fake.ptt.load(Ordering::SeqCst) == 1).await;
        Keyed {
            fake,
            app,
            _home: home,
        }
    }

    async fn within(secs: u64, what: &str, mut done: impl FnMut() -> bool) {
        let end = tokio::time::Instant::now() + Duration::from_secs(secs);
        while !done() {
            assert!(tokio::time::Instant::now() < end, "timed out: {what}");
            sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn app_frozen_while_it_transmits_the_radio_is_unkeyed_and_the_app_ended() {
        let mut k = keyed_app().await;
        // an app that runs and beats is left alone
        sleep(Duration::from_secs(7)).await;
        assert!(k.app.try_wait().unwrap().is_none());
        assert_eq!(k.fake.ptt.load(Ordering::SeqCst), 1);
        // SAFETY: a signal to the child this test started.
        unsafe { libc::kill(k.app.id() as i32, libc::SIGSTOP) };
        within(12, "unkeyed", || k.fake.ptt.load(Ordering::SeqCst) == 0).await;
        within(15, "the hung app is ended", || {
            k.app.try_wait().unwrap().is_some()
        })
        .await;
        let status = k.app.try_wait().unwrap().unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(libc::SIGKILL)
        );
    }

    #[test]
    fn watch_a_t_1_that_lands_after_the_first_t_0_is_unkeyed_again() {
        let home = tempfile::tempdir().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = RigAddr {
            host: "127.0.0.1".into(),
            port: l.local_addr().unwrap().port(),
        };
        std::fs::write(
            home.path().join("rigctld.json"),
            serde_json::to_string(&at).unwrap(),
        )
        .unwrap();
        let keyed = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let offs = Arc::new(AtomicUsize::new(0));
        let (k, o) = (keyed.clone(), offs.clone());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut s in l.incoming().flatten() {
                let mut b = [0u8; 16];
                let n = s.read(&mut b).unwrap_or(0);
                let answer = if b[..n].starts_with(b"T 0") {
                    k.store(false, Ordering::SeqCst);
                    // the key that was on its way arrives just after the first unkey
                    if o.fetch_add(1, Ordering::SeqCst) == 0 {
                        k.store(true, Ordering::SeqCst);
                    }
                    "RPRT 0\n"
                } else if k.load(Ordering::SeqCst) {
                    "1\n"
                } else {
                    "0\n"
                };
                let _ = s.write_all(answer.as_bytes());
            }
        });
        assert!(w1giv_station::watch::unkey_until_receive(
            home.path(),
            Duration::from_secs(20)
        ));
        assert!(!keyed.load(Ordering::SeqCst));
        assert_eq!(offs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn watch_it_runs_from_a_copy_of_the_program_one_per_version_and_size() {
        let (home, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let exe = d.path().join("w1giv-station.exe");
        std::fs::write(&exe, "one").unwrap();
        let copy = w1giv_station::watch::watcher_copy(&exe, home.path());
        assert_ne!(copy, exe);
        let name = copy.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("w1giv-watcher-") && name.ends_with(".exe"),
            "{name}"
        );
        assert_eq!(w1giv_station::watch::watcher_copy(&exe, home.path()), copy);
        std::fs::write(&exe, "longer").unwrap();
        let next = w1giv_station::watch::watcher_copy(&exe, home.path());
        assert_ne!(next, copy);
        assert!(!copy.exists());
        assert_eq!(std::fs::read_to_string(next).unwrap(), "longer");
    }

    #[tokio::test]
    async fn supervise_a_stale_hidden_address_does_not_keep_the_unkey_from_the_noted_port() {
        use w1giv_station::supervise::{Rules, supervise};
        let fake = fake_rigctld().await;
        let d = tempfile::tempdir().unwrap();
        // nothing listens at the hidden one
        std::fs::write(
            d.path().join("rigctld.json"),
            r#"{"host":"127.9.9.9","port":1}"#,
        )
        .unwrap();
        std::fs::write(d.path().join("keyed"), fake.port.to_string()).unwrap();
        fake.ptt.store(1, Ordering::SeqCst);
        let (exe, once) = (d.path().join("app"), d.path().join("once"));
        let o = once.display();
        write_script(
            &exe,
            &format!("[ -f '{o}' ] && exit 0\ntouch '{o}'\nexit 1"),
        );
        let rules = Rules {
            waits: vec![Duration::from_millis(20); 3],
            steady: Duration::from_secs(5),
            ..Rules::default()
        };
        let (_keep, stop) = tokio::sync::watch::channel(false);
        assert_eq!(supervise(&exe, &[], d.path(), &rules, stop).await, 0);
        wait_for("T 0", || fake.ptt.load(Ordering::SeqCst) == 0).await;
    }

    #[tokio::test]
    async fn supervise_the_version_before_goes_back_while_the_new_ones_unkey_watch_still_runs() {
        use w1giv_station::supervise::{FAILED, ON_TRIAL, Rules, supervise};
        let d = tempfile::tempdir().unwrap();
        let (home, app) = (d.path().join("home"), d.path().join("app/w1giv-station"));
        std::fs::create_dir_all(d.path().join("app/previous")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        // the app is the real program (it crashes on a command it does not know), and its watch runs
        std::fs::copy(env!("CARGO_BIN_EXE_w1giv-station"), &app).unwrap();
        write_script(&d.path().join("app/previous/w1giv-station"), "exit 0");
        std::fs::write(home.join(ON_TRIAL), "1.3.0").unwrap();
        // a radio that does not confirm: the watch of a crashed app goes on trying, and so goes on running
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = RigAddr {
            host: "127.0.0.1".into(),
            port: l.local_addr().unwrap().port(),
        };
        std::fs::write(
            home.join("rigctld.json"),
            serde_json::to_string(&at).unwrap(),
        )
        .unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut s in l.incoming().flatten() {
                let _ = s.read(&mut [0u8; 16]);
                let _ = s.write_all(b"RPRT -5\n");
            }
        });
        let mut watch = w1giv_station::watch::spawn_watch(&app, &home).unwrap();
        drop(watch.stdin.take()); // as for an app that ended
        sleep(Duration::from_millis(500)).await;
        let rules = Rules {
            waits: vec![Duration::from_millis(20); 3],
            steady: Duration::from_secs(30),
            put_back_for: Duration::from_millis(1500),
        };
        let (_keep, stop) = tokio::sync::watch::channel(false);
        let code = supervise(&app, &["no-such-command".to_string()], &home, &rules, stop).await;
        let _ = watch.kill();
        let _ = watch.wait();
        assert_eq!(code, 0);
        assert!(std::fs::read_to_string(&app).is_ok_and(|t| t.contains("exit 0")));
        assert_eq!(std::fs::read_to_string(home.join(FAILED)).unwrap(), "1.3.0");
    }

    #[tokio::test]
    async fn supervise_a_put_back_that_cannot_swap_every_file_swaps_none() {
        use w1giv_station::supervise::{FAILED, ON_TRIAL, Rules, supervise};
        let d = tempfile::tempdir().unwrap();
        let app = d.path().join("w1giv-station");
        std::fs::create_dir_all(d.path().join("previous")).unwrap();
        write_script(&app, "exit 1");
        write_script(&d.path().join("previous/w1giv-station"), "exit 0");
        std::fs::write(d.path().join("previous/host.ps1"), "old").unwrap();
        // a folder with something in it where the file goes: it cannot be replaced
        std::fs::create_dir_all(d.path().join("host.ps1.failed/x")).unwrap();
        std::fs::write(d.path().join("host.ps1"), "new").unwrap();
        std::fs::write(d.path().join(ON_TRIAL), "1.3.0").unwrap();
        let rules = Rules {
            waits: vec![Duration::from_millis(20); 2],
            steady: Duration::from_secs(30),
            put_back_for: Duration::from_millis(600),
        };
        let (_keep, stop) = tokio::sync::watch::channel(false);
        assert_eq!(supervise(&app, &[], d.path(), &rules, stop).await, 1);
        assert!(std::fs::read_to_string(&app).unwrap().contains("exit 1"));
        assert_eq!(
            std::fs::read_to_string(d.path().join("host.ps1")).unwrap(),
            "new"
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join(FAILED)).unwrap(),
            "1.3.0"
        );
    }

    /// A rigctld that serves as the real one does: one command at a time over all connections, the next one only when
    /// the reply to this one has been written out.
    async fn locked_rig(reply: String) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let turn = Arc::new(tokio::sync::Mutex::new(()));
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let (turn, reply) = (turn.clone(), reply.clone());
                tokio::spawn(async move {
                    let (mut buf, mut chunk) = (String::new(), [0u8; 4096]);
                    while let Ok(n @ 1..) = s.read(&mut chunk).await {
                        buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
                        while let Some(nl) = buf.find('\n') {
                            let line: String = buf.drain(..=nl).collect();
                            let answer = if line == "1\n" {
                                reply.as_str()
                            } else {
                                "RPRT 0\n"
                            };
                            let _lock = turn.lock().await;
                            if s.write_all(answer.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn guard_a_client_that_never_takes_its_replies_holds_up_no_unkey() {
        let to = locked_rig(format!("{}\n", "x".repeat(65_000))).await;
        let (_g, port) = guard_to(to).await;
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(4096).unwrap();
        let mut deaf = socket
            .connect(format!("127.0.0.1:{port}").parse().unwrap())
            .await
            .unwrap();
        // asks at an honest pace and reads nothing
        let asking = tokio::spawn(async move {
            while deaf.write_all("1\n".repeat(20).as_bytes()).await.is_ok() {
                sleep(Duration::from_millis(50)).await;
            }
        });
        sleep(Duration::from_secs(1)).await;
        let mut c = connect(port).await;
        c.write_all(b"T 0\n").await.unwrap();
        // (read_until gives up after 3 s)
        assert!(!read_until(&mut c, Some("RPRT 0")).await.1);
        asking.abort();
    }

    #[tokio::test]
    async fn guard_20000_commands_at_once_from_one_client_are_not_all_passed_on() {
        let (st, to) = rig().await;
        let (_g, port) = guard_to(to).await;
        let mut c = connect(port).await;
        let _ = c.write_all("1\n".repeat(20_000).as_bytes()).await;
        assert!(read_until(&mut c, None).await.1);
        sleep(Duration::from_millis(100)).await;
        assert!(st.got().lines().count() <= 64, "{}", st.got().len());
    }

    #[tokio::test]
    async fn app_with_wsjtx_run_by_hand_the_guarded_rigctld_goes_and_its_address_is_forgotten() {
        let (fake, port) = (fake_rigctld().await, free_port().await);
        let c = app(port, &fake).await;
        c.a.start_rigctld().await.unwrap();
        fake.ptt.store(1, Ordering::SeqCst);
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 7,
            cmd: format!("rigctld --port={port} -T 127.0.0.1 -t {}", fake.port),
        });
        c.a.drop_hidden().await;
        assert!(!c.p.calls_where(|x| x == "kill 7").is_empty());
        assert!(read_hidden(c.home.path()).is_none());
        assert!(!c.a.guard.listening());
        assert_eq!(fake.ptt.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn app_a_restart_that_has_to_wait_two_minutes_stays_owed() {
        let (fake, port) = (fake_rigctld().await, free_port().await);
        fake.healthy.store(true, Ordering::SeqCst);
        let c = app(port, &fake).await;
        c.a.st().wsjtx_exe = Some("/usr/bin/wsjtx".into());
        c.p.rigctld_procs.lock().unwrap().push(Proc {
            pid: 7,
            cmd: format!("rigctld --port={port} -T 127.0.0.1 -t {}", fake.port),
        });
        c.a.start_rigctld().await.unwrap();
        c.a.st().last_wsjtx_restart = 1_000_000;
        assert!(!c.a.restart_wsjtx("rig back", false).await.unwrap());
        c.a.st().station_on = true;
        c.a.st().need_wsjtx = true;
        c.a.st().next_rig = 0;
        c.a.rig_step().await.unwrap();
        assert!(c.a.st().need_wsjtx);
    }

    /// Not a test of its own: the app of the test below, in a process of its own for that test to kill.
    #[test]
    fn app_to_be_killed() {
        let Ok(home) = std::env::var("W1GIV_GUARD_TEST_HOME") else {
            return;
        };
        let home = std::path::PathBuf::from(home);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(app_with_its_watch(home));
    }

    #[tokio::test]
    async fn app_killed_while_it_transmits_the_radio_is_unkeyed_within_seconds() {
        let mut k = keyed_app().await;
        k.app.kill().unwrap();
        k.app.wait().unwrap();
        within(5, "unkeyed", || k.fake.ptt.load(Ordering::SeqCst) == 0).await;
    }

    #[tokio::test]
    async fn supervise_a_crash_unkeys_a_guarded_rigctld_at_once_noted_or_not() {
        use w1giv_station::supervise::{Rules, supervise};
        let fake = fake_rigctld().await;
        let d = tempfile::tempdir().unwrap();
        let at = RigAddr {
            host: "127.0.0.1".into(),
            port: fake.port,
        };
        std::fs::write(
            d.path().join("rigctld.json"),
            serde_json::to_string(&at).unwrap(),
        )
        .unwrap();
        fake.ptt.store(1, Ordering::SeqCst);
        let (exe, once) = (d.path().join("app"), d.path().join("once"));
        let o = once.display();
        write_script(
            &exe,
            &format!("[ -f '{o}' ] && exit 0\ntouch '{o}'\nexit 1"),
        );
        let rules = Rules {
            waits: vec![Duration::from_millis(20); 3],
            steady: Duration::from_secs(5),
            put_back_for: Duration::from_millis(1500),
        };
        let (_keep, stop) = tokio::sync::watch::channel(false);
        assert_eq!(
            supervise(&exe, &["run".to_string()], d.path(), &rules, stop).await,
            0
        );
        wait_for("T 0", || fake.ptt.load(Ordering::SeqCst) == 0).await;
    }
}

/// Answers every request with a body that does not end, and a length that says otherwise, until `short` is set.
async fn endless_server(short: Arc<std::sync::atomic::AtomicBool>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let short = short.clone();
            tokio::spawn(async move {
                let _ = s.read(&mut [0u8; 4096]).await;
                if short.load(Ordering::SeqCst) {
                    let ok = "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                    let _ = s.write_all(ok.as_bytes()).await;
                    return;
                }
                // (no length: the body ends only when the connection does)
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                    .await;
                let part = vec![b' '; 1 << 20];
                for _ in 0..1000 {
                    if s.write_all(&part).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

#[tokio::test]
async fn limits_an_answer_that_does_not_end_is_cut_off_and_the_app_goes_on() {
    use w1giv_station::client::{Body, Client};
    let short = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let port = endless_server(short.clone()).await;
    let host = format!("http://127.0.0.1:{port}");
    let client = Client::new(&host, Some("tok"));
    let said = |r: anyhow::Error| r.to_string();
    let call = client
        .call_value("/api/station/hello", Body::None, 30_000)
        .await;
    assert!(said(call.unwrap_err()).contains("too large (over 2 MB)"));
    let file = client.bytes("/api/sstv/agent/wav/1", 30_000).await;
    assert!(said(file.unwrap_err()).contains("too large (over 20 MB)"));
    let c = agent_with(with_hello(hello(), |_, _| {
        Reply::Json(serde_json::json!({}))
    }))
    .await;
    let update = c.a.update_windows("1.3.0", &host).await;
    assert!(said(update.unwrap_err()).contains("too large"));
    short.store(true, Ordering::SeqCst);
    let ok = client
        .call_value("/api/station/hello", Body::None, 30_000)
        .await;
    assert_eq!(ok.unwrap()["ok"], true);
}

// ── the second look's six findings and the restart ──────────────────────────────────────────────────────────────

#[test]
fn watch_copy_a_folder_that_will_not_take_it_is_tried_again_then_a_second_folder() {
    use w1giv_station::watch::watcher_copy_to;
    let d = tempfile::tempdir().unwrap();
    let (exe, home, second) = (
        d.path().join("w1giv-station.exe"),
        d.path().join("home"),
        d.path().join("second"),
    );
    std::fs::write(&exe, "program").unwrap();
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("watch"), "a file where the folder goes").unwrap();
    let copy = watcher_copy_to(&exe, &home, &second, Duration::ZERO);
    assert!(copy.starts_with(&second), "{copy:?}");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "program");
    // held for a moment only (a virus scanner): the station's own folder it is
    let way = home.join("watch");
    let gone = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        std::fs::remove_file(way).unwrap();
    });
    let own = watcher_copy_to(&exe, &home, &second, Duration::from_secs(3));
    assert!(own.starts_with(home.join("watch")), "{own:?}");
    gone.join().unwrap();
    // and with neither, the program
    let none = d.path().join("none");
    std::fs::create_dir(&none).unwrap();
    std::fs::write(none.join("watch"), "in the way").unwrap();
    assert_eq!(
        watcher_copy_to(&exe, &none, &none.join("watch"), Duration::ZERO),
        exe
    );
}

#[test]
fn watch_copy_one_of_the_right_name_and_size_that_is_not_the_program_is_replaced() {
    let (home, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let exe = d.path().join("w1giv-station.exe");
    std::fs::write(&exe, "good").unwrap();
    let copy = w1giv_station::watch::watcher_copy(&exe, home.path());
    std::fs::write(&copy, "evil").unwrap();
    let again = w1giv_station::watch::watcher_copy(&exe, home.path());
    assert_eq!(std::fs::read_to_string(again).unwrap(), "good");
}

/// A rigctld that takes every command and answers 't' with `ptt` ("" none at all).
fn ptt_rig(home: &std::path::Path, ptt: &'static str) -> Arc<std::sync::Mutex<Vec<String>>> {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = RigAddr {
        host: "127.0.0.1".into(),
        port: l.local_addr().unwrap().port(),
    };
    let text = serde_json::to_string(&at).unwrap();
    std::fs::write(home.join("rigctld.json"), text).unwrap();
    let got = Arc::new(std::sync::Mutex::new(vec![]));
    let g = got.clone();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut b = [0u8; 16];
            let n = s.read(&mut b).unwrap_or(0);
            let line = String::from_utf8_lossy(&b[..n]).trim().to_string();
            g.lock().unwrap().push(line.clone());
            let answer = if line == "t" { ptt } else { "RPRT 0\n" };
            let _ = s.write_all(answer.as_bytes());
        }
    });
    got
}

/// The real program as the watch, with the pipe to it.
#[cfg(unix)]
fn watching(home: &std::path::Path) -> std::process::Child {
    std::process::Command::new(env!("CARGO_BIN_EXE_w1giv-station"))
        .arg("unkey-watch")
        .arg(home)
        .args(["0", "x"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn watch_an_announced_step_is_waited_out_on_receive_the_next_beat_ends_that_and_it_is_logged() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let got = ptt_rig(d.path(), "0\n");
    let mut watch = watching(d.path());
    let mut pipe = watch.stdin.take().unwrap();
    pipe.write_all(b"L").unwrap();
    std::thread::sleep(Duration::from_secs(7));
    let off = || got.lock().unwrap().iter().any(|l| l == "T 0");
    assert!(!off(), "{:?}", got.lock().unwrap());
    pipe.write_all(b".").unwrap();
    std::thread::sleep(Duration::from_secs(8));
    assert!(off(), "the short silence holds again");
    watch.wait().unwrap();
    let log = std::fs::read_to_string(d.path().join("station.log")).unwrap();
    assert!(log.contains("stopped answering"), "{log}");
    assert!(log.contains("unkeyed, the radio reads receive"), "{log}");
}

#[cfg(unix)]
#[test]
fn watch_an_announced_step_is_not_waited_out_while_the_radio_transmits_or_cannot_say() {
    use std::io::Write;
    for ptt in ["1\n", "RPRT -11\n", ""] {
        let d = tempfile::tempdir().unwrap();
        let got = ptt_rig(d.path(), ptt);
        let mut watch = watching(d.path());
        let mut pipe = watch.stdin.take().unwrap();
        pipe.write_all(b"L").unwrap();
        std::thread::sleep(Duration::from_secs(9));
        let seen = got.lock().unwrap().clone();
        let _ = watch.kill();
        let _ = watch.wait();
        assert!(seen.iter().any(|l| l == "T 0"), "{ptt:?}: {seen:?}");
    }
}

#[test]
fn watch_a_radio_that_cannot_report_its_ptt_is_given_5_tries_each_with_t_0() {
    let d = tempfile::tempdir().unwrap();
    let got = ptt_rig(d.path(), "RPRT -11\n");
    let began = std::time::Instant::now();
    assert!(!w1giv_station::watch::unkey_until_receive(
        d.path(),
        Duration::from_secs(30)
    ));
    assert!(began.elapsed() < Duration::from_secs(20));
    assert_eq!(*got.lock().unwrap(), ["T 0", "t"].repeat(5));
}

#[cfg(unix)]
#[tokio::test]
async fn watch_one_that_keeps_ending_at_once_is_started_again_less_and_less_often() {
    let d = tempfile::tempdir().unwrap();
    let (exe, starts) = (d.path().join("w1giv-station"), d.path().join("starts"));
    write_script(&exe, &format!("echo \"$0\" >> '{}'", starts.display()));
    w1giv_station::log::log_to(d.path());
    let home = d.path().to_path_buf();
    let task = tokio::spawn(w1giv_station::watch::keep_watch(
        exe,
        home,
        || true,
        Arc::default(),
    ));
    sleep(Duration::from_millis(8500)).await;
    task.abort();
    // each time it is started from the program, and from the copy when that is ready first. (Counted here: the log is
    // shared with the tests beside this one)
    let text = std::fs::read_to_string(&starts).unwrap();
    let n = text.lines().count();
    let again = text.lines().filter(|l| !l.contains("-watcher-")).count() - 1;
    let log = std::fs::read_to_string(d.path().join("station.log")).unwrap();
    assert!(
        (2..=4).contains(&again) && n <= 8,
        "{again} restarts, {n} starts"
    );
    assert!(log.contains("starting it again in 2 s"), "{log}");
}

#[tokio::test]
async fn guard_blank_and_comment_lines_are_not_passed_on() {
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut c = connect(port).await;
    c.write_all(b"\n\n  \n# a comment\n\r\n#\nf\n")
        .await
        .unwrap();
    assert!(!read_until(&mut c, Some("RPRT 0")).await.1);
    assert_eq!(st.got(), "f\n");
    // a command after a comment on the same line is still a command
    c.write_all(b"# x\rf\n").await.unwrap();
    wait_for("passed", || st.got() == "f\n# x\rf\n").await;
    // a connection that pumps them is closed: it would keep the app too busy for its watch
    let mut pump = connect(port).await;
    pump.write_all("\n".repeat(101).as_bytes()).await.unwrap();
    assert!(read_until(&mut pump, None).await.1);
}

#[tokio::test]
async fn guard_32_connections_a_newer_one_may_only_unkey_and_no_older_one_is_closed_for_it() {
    let (st, to) = rig().await;
    let (_g, port) = guard_to(to).await;
    let mut held = vec![];
    for _ in 0..32 {
        let mut c = connect(port).await;
        c.write_all(b"f\n").await.unwrap();
        assert!(!read_until(&mut c, Some("RPRT 0")).await.1);
        held.push(c);
    }
    let mut newer = connect(port).await;
    newer.write_all(b"F 14074000\n").await.unwrap();
    assert!(read_until(&mut newer, None).await.1);
    let mut keying = connect(port).await;
    keying.write_all(b"T 1\n").await.unwrap();
    assert!(read_until(&mut keying, None).await.1);
    assert!(!st.got().contains("F 14074000") && !st.keyed());
    // silent ones on top do not keep a Halt out either
    let mut silent = vec![];
    for _ in 0..20 {
        silent.push(connect(port).await);
    }
    sleep(Duration::from_millis(200)).await;
    st.keyed.store(true, Ordering::SeqCst);
    let mut halt = connect(port).await;
    halt.write_all(b"+T 0\n+t\n").await.unwrap();
    assert!(!read_until(&mut halt, Some("RPRT 0\nRPRT 0\n")).await.1);
    assert!(!st.keyed());
    for c in &mut held {
        c.write_all(b"f\n").await.unwrap();
        assert!(!read_until(c, Some("RPRT 0")).await.1);
    }
}

// ── the third look ─────────────────────────────────────────────────────────────────────────────────────────────

#[cfg(unix)]
fn running(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|t| !t.contains("State:\tZ"))
}

#[cfg(unix)]
#[tokio::test]
async fn watch_it_runs_as_soon_as_it_is_started_and_from_the_copy_when_that_is_made() {
    let d = tempfile::tempdir().unwrap();
    let (exe, starts) = (d.path().join("w1giv-station"), d.path().join("starts"));
    write_script(
        &exe,
        &format!("echo \"$$ $0\" >> '{}'\nexec sleep 30", starts.display()),
    );
    // the copy is held up
    let way = d.path().join("watch");
    std::fs::write(&way, "in the way").unwrap();
    let home = d.path().to_path_buf();
    let task = tokio::spawn(w1giv_station::watch::keep_watch(
        exe.clone(),
        home,
        || true,
        Arc::default(),
    ));
    let lines = || std::fs::read_to_string(&starts).unwrap_or_default();
    sleep(Duration::from_millis(500)).await;
    let text = lines();
    let (first, from) = text.trim().split_once(' ').expect("there at once");
    assert_eq!(from, exe.to_str().unwrap());
    std::fs::remove_file(way).unwrap();
    wait_for("from the copy", || lines().contains("w1giv-watcher-")).await;
    wait_for("the first is gone", || !running(first)).await;
    let text = lines();
    let copy = text.lines().last().unwrap().split_once(' ').unwrap().0;
    assert!(running(copy));
    task.abort();
    let _ = std::process::Command::new("kill")
        .args(["-9", copy])
        .status();
}

/// A rigctld that takes its time over a 'T 0' (`delay`), never answers 't' and writes down what it got.
async fn slow_rig(delay: Duration) -> (Arc<std::sync::Mutex<Vec<String>>>, u16) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(std::sync::Mutex::new(vec![]));
    let g = got.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let g = g.clone();
            tokio::spawn(async move {
                let mut b = [0u8; 256];
                while let Ok(n @ 1..) = s.read(&mut b).await {
                    let text = String::from_utf8_lossy(&b[..n]).into_owned();
                    g.lock().unwrap().push(text.clone());
                    if text.starts_with('t') {
                        continue;
                    }
                    if text.contains("T 0") {
                        sleep(delay).await;
                    }
                    let _ = s.write_all(b"RPRT 0\n").await;
                }
            });
        }
    });
    (got, port)
}

/// The 32 places taken.
async fn places(port: u16) -> Vec<TcpStream> {
    let mut held = vec![];
    for _ in 0..32 {
        let mut c = connect(port).await;
        c.write_all(b"f\n").await.unwrap();
        assert!(!read_until(&mut c, Some("RPRT 0")).await.1);
        held.push(c);
    }
    held
}

#[tokio::test]
async fn guard_an_extra_connection_waiting_for_its_answer_is_not_given_up_for_newer_ones() {
    let (_, to) = slow_rig(Duration::from_millis(800)).await;
    let (_g, port) = guard_to(to).await;
    let _held = places(port).await;
    let mut halt = connect(port).await;
    halt.write_all(b"T 0\n").await.unwrap();
    sleep(Duration::from_millis(100)).await;
    let mut silent = vec![];
    for _ in 0..700 {
        silent.push(connect(port).await);
    }
    assert!(!read_until(&mut halt, Some("RPRT 0")).await.1);
}

#[tokio::test]
async fn guard_past_what_can_wait_an_unkey_still_reaches_rigctld() {
    let (got, to) = slow_rig(Duration::ZERO).await;
    let (_g, port) = guard_to(to).await;
    let _held = places(port).await;
    // 64 that wait for an answer that does not come
    let mut waiting = vec![];
    for _ in 0..64 {
        let mut c = connect(port).await;
        c.write_all(b"t\n").await.unwrap();
        waiting.push(c);
    }
    let count = |l: &str| got.lock().unwrap().iter().filter(|x| *x == l).count();
    wait_for("all passed on", || count("t\n") == 64).await;
    let mut halt = connect(port).await;
    halt.write_all(b"+T 0\n").await.unwrap();
    wait_for("it reaches the radio", || count("T 0\n") == 1).await;
    for c in &mut waiting {
        let mut b = [0u8; 1];
        let read = timeout(Duration::from_millis(2), c.read(&mut b)).await;
        assert!(read.is_err(), "none of the waiting ones is given up for it");
    }
}

#[cfg(unix)]
#[test]
fn watch_with_the_radio_off_and_nothing_noted_as_keyed_an_announced_step_is_waited_out() {
    use std::io::Write;
    for noted in [false, true] {
        let d = tempfile::tempdir().unwrap();
        // nothing listens there
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let at = RigAddr {
            host: "127.0.0.1".into(),
            port,
        };
        let text = serde_json::to_string(&at).unwrap();
        std::fs::write(d.path().join("rigctld.json"), text).unwrap();
        if noted {
            std::fs::write(d.path().join("keyed"), port.to_string()).unwrap();
        }
        let mut watch = watching(d.path());
        let mut pipe = watch.stdin.take().unwrap();
        pipe.write_all(b"L").unwrap();
        std::thread::sleep(Duration::from_secs(8));
        let log = std::fs::read_to_string(d.path().join("station.log")).unwrap_or_default();
        let _ = watch.kill();
        let _ = watch.wait();
        assert_eq!(log.contains("stopped answering"), noted, "noted {noted}");
    }
}

#[tokio::test]
async fn guard_one_that_never_sends_a_command_is_closed_one_that_has_may_sit_idle() {
    let (_, to) = rig().await;
    let target = move || {
        Some(RigAddr {
            host: "127.0.0.1".into(),
            port: to,
        })
    };
    let guard = Guard::new(Arc::new(target), "127.0.0.1");
    guard.silent_for(Duration::from_millis(500));
    let port = free_port().await;
    guard.listen(port).await.unwrap();
    let (mut silent, mut half) = (connect(port).await, connect(port).await);
    let mut spoke = connect(port).await;
    half.write_all(b"T ").await.unwrap();
    spoke.write_all(b"f\n").await.unwrap();
    assert!(!read_until(&mut spoke, Some("RPRT 0")).await.1);
    assert!(read_until(&mut silent, None).await.1);
    assert!(read_until(&mut half, None).await.1);
    sleep(Duration::from_millis(700)).await;
    spoke.write_all(b"f\n").await.unwrap();
    assert!(!read_until(&mut spoke, Some("RPRT 0")).await.1);
    // (tr 02 in /proc/net/tcp: the keepalive timer of the guard's side)
    #[cfg(target_os = "linux")]
    {
        let ends = |a: &str, p: u16| a.ends_with(&format!(":{p:04X}"));
        let theirs = spoke.local_addr().unwrap().port();
        let tcp = std::fs::read_to_string("/proc/net/tcp").unwrap();
        let timer = tcp.lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (ends(f[1], port) && ends(f[2], theirs)).then(|| f[5][..2].to_string())
        });
        assert_eq!(timer.as_deref(), Some("02"));
    }
}

#[cfg(unix)]
#[test]
fn watch_copy_a_link_planted_at_the_half_written_name_is_not_written_through() {
    use w1giv_station::watch::{watcher_copy, watcher_copy_to};
    let d = tempfile::tempdir().unwrap();
    let (exe, victim, home) = (
        d.path().join("w1giv-station.exe"),
        d.path().join("victim"),
        d.path().join("home"),
    );
    std::fs::write(&exe, "program").unwrap();
    std::fs::write(&victim, "keep").unwrap();
    let name = watcher_copy(&exe, &d.path().join("other"));
    let name = name.file_name().unwrap().to_string_lossy();
    std::fs::create_dir_all(home.join("watch")).unwrap();
    let half = home
        .join("watch")
        .join(format!("{name}.{}", std::process::id()));
    std::os::unix::fs::symlink(&victim, half).unwrap();
    let copy = watcher_copy_to(
        &exe,
        &home,
        &d.path().join("second"),
        Duration::from_secs(1),
    );
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "program");
}

#[test]
fn watch_the_60_s_count_from_the_first_l_and_are_whole_again_only_after_ordinary_beats() {
    use w1giv_station::watch::{Life, State};
    let zero = std::time::Instant::now();
    let at = |ms: u64| zero + Duration::from_millis(ms);
    let mut life = Life::new(zero);
    life.heard(b'L', at(1000));
    life.heard(b'L', at(50_000));
    assert_eq!(life.state(at(56_000)), State::Allowed);
    assert_eq!(life.state(at(62_000)), State::Quiet);
    // a few ordinary beats and another 'L': still the same allowance
    life.heard(b'.', at(62_500));
    life.heard(b'L', at(63_000));
    assert_eq!(life.state(at(70_000)), State::Quiet);
    for t in 71..=102 {
        life.heard(b'.', at(t * 1000));
    }
    life.heard(b'L', at(103_000));
    assert_eq!(life.state(at(110_000)), State::Allowed);
}

#[cfg(unix)]
#[test]
fn watch_an_app_that_only_repeats_l_is_called_hung_at_60_s() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let got = ptt_rig(d.path(), "0\n");
    let mut watch = watching(d.path());
    let mut pipe = watch.stdin.take().unwrap();
    let began = std::time::Instant::now();
    let off = || got.lock().unwrap().iter().any(|l| l == "T 0");
    while !off() && began.elapsed() < Duration::from_secs(75) {
        let _ = pipe.write_all(b"L");
        std::thread::sleep(Duration::from_secs(4));
    }
    let after = began.elapsed();
    let _ = watch.kill();
    let _ = watch.wait();
    assert!(off() && after > Duration::from_secs(58), "{after:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn watch_a_copy_made_beforehand_is_what_runs_and_the_program_itself_never_does() {
    let d = tempfile::tempdir().unwrap();
    let (exe, starts) = (d.path().join("w1giv-station"), d.path().join("starts"));
    write_script(
        &exe,
        &format!("echo \"$$ $0\" >> '{}'\nexec sleep 30", starts.display()),
    );
    let beat: Arc<w1giv_station::watch::Beat> = Arc::default();
    let home = d.path().to_path_buf();
    w1giv_station::watch::prepare(beat.clone(), exe.clone(), home.clone())
        .await
        .unwrap();
    let task = tokio::spawn(w1giv_station::watch::keep_watch(exe, home, || true, beat));
    sleep(Duration::from_millis(1500)).await;
    let text = std::fs::read_to_string(&starts).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("w1giv-watcher-"), "{text}");
    task.abort();
    let pid = text.split_once(' ').unwrap().0;
    let _ = std::process::Command::new("kill")
        .args(["-9", pid])
        .status();
}
