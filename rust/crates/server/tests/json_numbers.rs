//! Number text in JSON: `jsutil::to_json` against Node's `JSON.stringify`, and a route that answers with a stored
//! `0.000001` against the TypeScript server's. Needs `node` and `tsx`; `W1GIV_SKIP_CONTRACT=1` skips both.

#[path = "support/harness.rs"]
mod harness;

use harness::{first_line, root, support};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use w1giv_core::jsutil::{Num, to_json, to_json_vec};
use w1giv_server::{Options, serve};

fn skipped() -> bool {
    std::env::var("W1GIV_SKIP_CONTRACT").is_ok_and(|v| v == "1")
}

/// Doubles of every magnitude: any bit pattern, each power of ten from 1e-324 to 1e308 (short and long digits, both
/// signs), whole numbers around 2^53 and 1e21, and the neighbours of the points where the form changes.
fn doubles() -> Vec<f64> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut out = vec![0.0, -0.0, 5e-324, f64::MAX, f64::MIN_POSITIVE];
    for _ in 0..100_000 {
        out.push(f64::from_bits(rnd()));
    }
    for e in -324..=308i32 {
        for i in 0..200 {
            let digits = 1 + rnd() % 10u64.pow(1 + i % 17);
            let v: f64 = format!("{digits}e{e}").parse().unwrap();
            out.push(if i % 3 == 0 { -v } else { v });
        }
    }
    for edge in [
        1e-7,
        1e-6,
        1e-5,
        1e15,
        1e16,
        1e20,
        1e21,
        9_007_199_254_740_992.0,
    ] {
        let b = f64::to_bits(edge);
        for d in 0..2000 {
            out.push(f64::from_bits(b - 1000 + d));
        }
    }
    out.retain(|v| v.is_finite());
    out
}

#[test]
fn numbers_are_written_as_json_stringify_writes_them() {
    assert_eq!(
        to_json(&serde_json::json!([
            0.000001,
            1e-5,
            1e20,
            5.0,
            f64::NAN,
            -7,
            u64::MAX
        ]))
        .unwrap(),
        "[0.000001,0.00001,100000000000000000000,5,null,-7,18446744073709551615]"
    );
    assert_eq!(to_json_vec(&Num(1e-6)).unwrap(), b"0.000001");
    if skipped() {
        return;
    }
    let v = doubles();
    assert!(v.len() > 200_000, "{}", v.len());
    let mut node = Command::new("node")
        .args([
            "-e",
            "const b = require('fs').readFileSync(0); const out = []; \
             for (let i = 0; i < b.length; i += 8) out.push(JSON.stringify(b.readDoubleLE(i))); \
             process.stdout.write(out.join('\\n'));",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start node");
    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    node.stdin.take().unwrap().write_all(&bytes).unwrap();
    let mut said = String::new();
    node.stdout
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert!(node.wait().unwrap().success());
    let mut n = 0;
    let mut wrong = vec![];
    for (x, js) in v.iter().zip(said.lines()) {
        n += 1;
        // the three ways a double reaches the writer
        let value = serde_json::Value::from(*x);
        for ours in [to_json(x), to_json(&value), to_json(&Num(*x))] {
            if ours.unwrap() != js {
                wrong.push((x.to_bits(), js.to_string()));
            }
        }
        // and what JavaScript wrote reads back as the same double
        let back: f64 = serde_json::from_str(js).unwrap();
        assert!(back == *x, "{js} read back as {back}");
    }
    assert_eq!(n, v.len());
    println!("{n} doubles, {} written differently", wrong.len());
    assert!(wrong.is_empty(), "{:?}", &wrong[..wrong.len().min(10)]);
}

struct Group(Child);
impl Drop for Group {
    fn drop(&mut self) {
        // only the process group this test started
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_route_answers_small_and_large_numbers_alike() {
    use std::os::unix::process::CommandExt;
    if skipped() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut child = Command::new(root().join("node_modules/.bin/tsx"))
        .arg(support().join("vna-serve.ts"))
        .arg(tmp.path())
        .current_dir(root())
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .expect("start tsx");
    let ready = first_line(&mut child);
    let _ts = Group(child);
    let db = ready["db"].as_str().unwrap().to_string();
    let ts_port = ready["port"].as_u64().unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO state (k, v) VALUES ('clublog.last', ?)",
            [r#"{"a":0.000001,"b":1e-5,"c":1e-7,"d":1e16,"e":1e20,"f":1e21,"g":5.0,"h":-0.0}"#],
        )
        .unwrap();
    let env = [
        ("W1GIV_DATA", tmp.path().to_str().unwrap().to_string()),
        ("W1GIV_DB", db.clone()),
        (
            "W1GIV_STATIONS",
            root()
                .join("test/fixtures/stations.yaml")
                .to_str()
                .unwrap()
                .to_string(),
        ),
        ("TZ", "UTC".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    // nothing behind the Rust server, so the answer is its own
    let dead = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let options = Options {
        env,
        ts_url: format!("http://127.0.0.1:{dead}"),
        app_root: root(),
    };
    let (addr, _task) = serve(&options, "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let get = async |port: u64| {
        let r = reqwest::get(format!("http://127.0.0.1:{port}/api/clublog"))
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.text().await.unwrap()
    };
    let (ts, rust) = (get(ts_port).await, get(addr.port().into()).await);
    assert!(ts.contains(r#""a":0.000001,"b":0.00001,"c":1e-7"#), "{ts}");
    assert_eq!(ts, rust);
}
