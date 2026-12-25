//! A port for a server that is started later.
#![allow(dead_code)]

use std::sync::atomic::{AtomicU16, Ordering};

const FIRST: u16 = 20_000;
/// Below 32768, where Linux starts handing out ports by itself.
const COUNT: u16 = 12_000;

/// A free port that no other program is given by chance before it is used: a port from `bind(0)` is let go here and may
/// be handed to the next server or connection that asks for any. Each call gives another one.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // test programs running side by side start in different places
    let from = (std::process::id() % 240) as u16 * 50;
    for _ in 0..COUNT {
        let n = NEXT.fetch_add(1, Ordering::SeqCst) % COUNT;
        let port = FIRST + (from + n) % COUNT;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port from {FIRST} on");
}
