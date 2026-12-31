//! The HamAlert feed of the server that runs alone, against a fake HamAlert telnet server on loopback: the login as
//! HamAlert asks for it, `set/json`, alerts as spots (hostile lines dropped), a refused login not tried again, and
//! nothing at all without a login.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::{Data, Kind};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const STATIONS: &str = "callsign: N0CALL\nstations:\n  - id: home\n    name: Home\n    grid: DM79wa\n    from: 2024-01-01\n";

/// What the fake does after the password.
#[derive(Clone, Copy, PartialEq)]
enum After {
    Welcome,
    Refuse,
}

struct Fake {
    port: u16,
    connections: Arc<Mutex<usize>>,
    /// Every line it was sent, in order, over all connections.
    got: Arc<Mutex<Vec<String>>>,
}

async fn fake(after: After, alerts: Vec<String>) -> Fake {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let f = Fake {
        port,
        connections: Default::default(),
        got: Default::default(),
    };
    let (connections, got) = (f.connections.clone(), f.got.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            *connections.lock().unwrap() += 1;
            let (got, alerts) = (got.clone(), alerts.clone());
            tokio::spawn(async move {
                // telnet negotiation first, as a real server may send
                let _ = s
                    .write_all(b"\xff\xfb\x01HamAlert Telnet/Cluster emulation server\r\nlogin: ")
                    .await;
                let mut buf = vec![0u8; 4096];
                let mut text = String::new();
                let mut step = 0;
                loop {
                    let Ok(n) = s.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    // the keepalive NOPs aside
                    let chunk: Vec<u8> = buf[..n]
                        .iter()
                        .copied()
                        .filter(|b| *b != 0xff && *b != 0xf1)
                        .collect();
                    text.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(i) = text.find('\n') {
                        let line = text[..i].trim_end_matches('\r').to_string();
                        text.drain(..=i);
                        got.lock().unwrap().push(line.clone());
                        step += 1;
                        let say: Vec<u8> = match step {
                            1 => b"password: ".to_vec(),
                            2 if after == After::Refuse => {
                                b"\r\nLogin failed, check username and password.\r\n".to_vec()
                            }
                            2 => b"\r\nHello N0CALL, this is HamAlert\r\nN0CALL de HamAlert >\r\n"
                                .to_vec(),
                            3 if line == "set/json" => {
                                let mut v = b"Operation successful\r\n".to_vec();
                                for a in &alerts {
                                    v.extend_from_slice(a.as_bytes());
                                    v.extend_from_slice(b"\r\n");
                                }
                                v
                            }
                            _ => vec![],
                        };
                        if !say.is_empty() && s.write_all(&say).await.is_err() {
                            return;
                        }
                        if step == 2 && after == After::Refuse {
                            return;
                        }
                    }
                }
            });
        }
    });
    f
}

fn now_hhmm() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    format!("{:02}:{:02}", s / 3600 % 24, s / 60 % 60)
}

async fn until(run: &alone::Running, what: &str, path: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let (_, body) = run.ask("GET", path, None).await;
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if ok(&v) {
            return v;
        }
        assert!(Instant::now() < end, "{what}: {body}\n{}", run.log_text());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn alerts_arrive_as_spots() {
    let f = fake(
        After::Welcome,
        vec![
            // the time as HamAlert writes it, HH:MM UTC, now (an older one ages out of the list)
            r#"{"fullCallsign":"K1ABC/P","callsign":"K1ABC","frequency":"14.074","mode":"ft8","time":"HHMM","spotter":"N0CALL","source":"pota","wwffRef":"US-0001","wwffName":"Invented Park","triggerComment":"Parks"}"#
                .replace("HHMM", &now_hhmm()),
            // hostile or broken: none of these become a spot
            r#"{"callsign":"<img src=x>","frequency":"14.074"}"#.into(),
            r#"{"callsign":"K2DEF","frequency":"1e999"}"#.into(),
            "{not json".into(),
            format!(r#"{{"callsign":"K3GHI","frequency":"7.030","comment":"{}"}}"#, "x".repeat(20_000)),
            r#"{"callsign":"k4jkl","frequency":7.0305,"comment":"cw"}"#.into(),
        ],
    )
    .await;
    let d = Data::new(Some(STATIONS));
    let addr = format!("127.0.0.1:{}", f.port);
    let run = d
        .start(
            Kind::Alone,
            &[
                ("HAMALERT_USERNAME", "n0call"),
                ("HAMALERT_PASSWORD", "invented secret"),
                ("W1GIV_HAMALERT_ADDR", &addr),
                ("W1GIV_HAMALERT_KEEPALIVE_MS", "200"),
            ],
        )
        .await;
    let v = until(
        &run,
        "two HamAlert spots",
        "/api/spots?source=HAMALERT",
        |v| v.as_array().is_some_and(|a| a.len() == 2),
    )
    .await;
    let spots = v.as_array().unwrap();
    let calls: Vec<&str> = spots.iter().filter_map(|s| s["call"].as_str()).collect();
    assert!(
        calls.contains(&"K1ABC/P") && calls.contains(&"K4JKL"),
        "{v}"
    );
    let k1 = spots.iter().find(|s| s["call"] == "K1ABC/P").unwrap();
    assert_eq!(k1["source"], "hamalert");
    assert_eq!(k1["freq"], 14074.0);
    assert_eq!(k1["mode"], "FT8");
    assert_eq!(k1["park"], "US-0001");
    let st = until(&run, "connected", "/api/spots/status", |v| {
        v["sources"]["hamalert"]["connected"] == true
    })
    .await;
    assert_eq!(st["sources"]["hamalert"]["target"], addr.as_str());
    // the login as typed upper-cased, the password as is, then JSON
    let got = f.got.lock().unwrap().clone();
    assert_eq!(
        got[..3],
        ["N0CALL", "invented secret", "set/json"],
        "{got:?}"
    );
    assert_eq!(*f.connections.lock().unwrap(), 1);
    // the keepalive went out and the connection stayed
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(*f.connections.lock().unwrap(), 1);
    // the password never shows in a reply or the log
    let (_, health) = run.ask("GET", "/api/health", None).await;
    assert!(!health.contains("invented secret") && !run.log_text().contains("invented secret"));
    assert!(health.contains("\"hamalert\""), "{health}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_login_is_not_tried_again() {
    let f = fake(After::Refuse, vec![]).await;
    let d = Data::new(Some(STATIONS));
    let addr = format!("127.0.0.1:{}", f.port);
    let run = d
        .start(
            Kind::Alone,
            &[
                ("HAMALERT_USERNAME", "N0CALL"),
                ("HAMALERT_PASSWORD", "wrong"),
                ("W1GIV_HAMALERT_ADDR", &addr),
                ("W1GIV_SPOTS_BACKOFF_MS", "50"),
                ("W1GIV_HAMALERT_POLL_MS", "50"),
            ],
        )
        .await;
    let st = until(&run, "refused", "/api/spots/status", |v| {
        v["sources"]["hamalert"]["lastError"]
            .as_str()
            .is_some_and(|e| e.contains("refused the login"))
    })
    .await;
    assert_eq!(st["sources"]["hamalert"]["connected"], false);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        *f.connections.lock().unwrap(),
        1,
        "tried again with the same login"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_login_nothing_connects() {
    let f = fake(After::Welcome, vec![]).await;
    let d = Data::new(Some(STATIONS));
    let addr = format!("127.0.0.1:{}", f.port);
    let run = d
        .start(
            Kind::Alone,
            &[
                ("W1GIV_HAMALERT_ADDR", &addr),
                ("W1GIV_HAMALERT_POLL_MS", "50"),
            ],
        )
        .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let (_, body) = run.ask("GET", "/api/spots/status", None).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["sources"].get("hamalert").is_none(), "{v}");
    assert_eq!(*f.connections.lock().unwrap(), 0);
}
