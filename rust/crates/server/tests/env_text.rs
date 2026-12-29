//! An environment value that is not UTF-8 is never printed (`std::env::vars` panics with it).

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

#[test]
fn an_odd_environment_variable_is_named_and_not_shown() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_w1giv-server"))
        .env_clear()
        // the front door, on an address it refuses, so it says so and ends
        .env("W1GIV_TS_URL", "http://127.0.0.1:1")
        .env("HOST", "nowhere")
        .env(
            "INVENTED_PASSWORD",
            OsStr::from_bytes(b"invented-secret\xff"),
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("INVENTED_PASSWORD"), "{text}");
    assert!(!text.contains("invented-secret"), "{text}");
    assert!(text.contains("HOST=nowhere is not an address"), "{text}");
}
