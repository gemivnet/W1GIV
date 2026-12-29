//! The server that runs alone answers a request it cannot use as the TypeScript server does, and its command line
//! says how it is used. Both are run and compared. Invented data only.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::*;
use std::time::Duration;

async fn raw(r: &Running, method: &str, path: &str, ct: &str, body: &str) -> (u16, String) {
    let a = reqwest::Client::new()
        .request(method.parse().unwrap(), format!("{}{path}", r.base))
        .header("x-w1giv", "1")
        .header("content-type", ct)
        .body(body.to_string())
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .unwrap();
    (a.status().as_u16(), a.text().await.unwrap_or_default())
}

#[tokio::test]
async fn what_cannot_be_used_is_answered_as_typescript_answers_it() {
    let a = Data::seeded().await;
    let b = a.copy();
    let ts = a.start(Kind::Ts, &[]).await;
    let rs = b.start(Kind::Alone, &[]).await;
    let id: i64 = b
        .db()
        .query_row("SELECT min(id) FROM qsos", [], |r| r.get(0))
        .unwrap();
    let mut cases: Vec<(&str, String, &str)> = vec![];
    let mut loose: Vec<(&str, String, &str)> = vec![];
    for time in [
        "1 June 2026",
        "June 1, 2026 12:00 UTC",
        "2026-06-01 12:00",
        "2026/06/01",
        "2026-06",
        "yesterday",
        "12",
        "",
    ] {
        let body: &str = Box::leak(format!(r#"{{"time":"{time}"}}"#).into_boxed_str());
        loose.push(("PUT", format!("/api/logentry/{id}"), body));
        loose.push(("PUT", format!("/api/qsos/{id}"), body));
    }
    for body in ["", "{}", "[]", "5", "\"x\"", "null", "text", "{", "true"] {
        cases.push(("POST", "/api/perf/variants".into(), body));
        cases.push(("PUT", "/api/perf/variants/1".into(), body));
        cases.push(("PUT", "/api/vna/profiles/1".into(), body));
        cases.push(("PUT", format!("/api/qsos/{id}"), body));
        cases.push(("PUT", format!("/api/logentry/{id}"), body));
        cases.push(("POST", format!("/api/qsl/qso/{id}/received"), body));
    }
    for path in [
        "/api/qsos/99999999999999999999",
        "/api/qsos/999999999",
        "/api/logentry/neighbors/99999999999999999999",
    ] {
        cases.push(("GET", path.into(), ""));
    }
    for body in ["[]", "5", "\"x\"", "text"] {
        for path in ["/api/qsl/cards", "/api/qsl/cards/sent", "/api/qsl/settings"] {
            let method = if path.ends_with("settings") {
                "PUT"
            } else {
                "POST"
            };
            cases.push((method, path.into(), body));
        }
        cases.push(("PUT", "/api/qsl/cards/1".into(), body));
    }
    cases.push(("PUT", "/api/qsos/99999999999999999999".into(), "{}"));
    cases.push(("PUT", "/api/logentry/99999999999999999999".into(), "{}"));
    cases.push(("DELETE", "/api/qsos/99999999999999999999".into(), ""));
    let mut differ = vec![];
    for (method, path, body) in cases {
        let t = raw(&ts, method, &path, "application/json", body).await;
        let r = raw(&rs, method, &path, "application/json", body).await;
        // the same status, and the same words where the request was not usable
        let said = |s: &str| {
            serde_json::from_str::<serde_json::Value>(s)
                .ok()
                .and_then(|v| v.get("error").cloned())
        };
        // unlike TypeScript, on purpose: its words for `null` here are those of a crash
        let crash = said(&t.1).is_some_and(|w| w.to_string().contains("Cannot read properties"));
        if t.0 != r.0 || t.0 >= 400 && !crash && said(&t.1) != said(&r.1) {
            differ.push(format!(
                "{method} {path} {body:?}\n  ts {} {:.160}\n  rs {} {:.160}",
                t.0, t.1, r.0, r.1
            ));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    // unlike TypeScript, on purpose: a time only JavaScript's looser reader takes is refused, never guessed at
    for (method, path, body) in loose {
        let (status, text) = raw(&rs, method, &path, "application/json", body).await;
        assert_eq!(status, 422, "{method} {path} {body}: {text}");
        assert!(
            text.contains("time:") || text.contains("LoTW"),
            "{body}: {text}"
        );
    }
    ts.stop();
    rs.stop();
}

/// Exit code, stdout and stderr of a command line.
fn said(d: &Data, program: &[&str], words: &str) -> (i32, String, String) {
    let out = std::process::Command::new(program[0])
        .args(&program[1..])
        .args(words.split_whitespace())
        .env_clear()
        .envs(d.env())
        .current_dir(harness::root())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (
        out.status.code().unwrap_or(-1),
        text(&out.stdout),
        text(&out.stderr),
    )
}

#[tokio::test]
async fn help_is_shown_as_typescript_shows_it() {
    let d = Data::seeded().await;
    let mut cases: Vec<String> = [
        "",
        "--help",
        "-h",
        "help",
        "help inbox",
        "help qrz",
        "help cert backup",
        "help nothing",
        "qrz",
        "clublog",
        "wrl",
        "hamqth",
        "cert",
        "qrz help",
        "qrz help sync",
        "cert help import",
        "cert nothing",
        "import --bad --help",
        "sync -h",
        "export -h",
        "qrz -h",
    ]
    .map(String::from)
    .to_vec();
    for c in [
        "serve",
        "inbox",
        "sync",
        "pull",
        "requeue",
        "upload",
        "import",
        "status",
        "qsos",
        "export",
        "stations",
        "reassign",
        "qrz",
        "qrz sync",
        "qrz status",
        "clublog",
        "clublog sync",
        "clublog status",
        "wrl",
        "wrl sync",
        "wrl status",
        "hamqth",
        "hamqth sync",
        "hamqth status",
        "cert",
        "cert list",
        "cert request",
        "cert import",
        "cert backup",
    ] {
        cases.push(format!("{c} --help"));
    }
    let mut differ = vec![];
    for words in cases {
        let t = said(&d, &["node", "--import", "tsx", "src/cli.ts"], &words);
        let r = said(&d, &[env!("CARGO_BIN_EXE_w1giv-server")], &words);
        if t != r {
            differ.push(format!("[{words}]\n  ts {t:?}\n  rs {r:?}"));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
