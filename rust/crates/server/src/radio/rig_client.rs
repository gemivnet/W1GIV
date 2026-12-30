//! A client for hamlib's rigctld (`RigctldClient` of `src/features/rigs/rigctld.ts`): one connection per client,
//! commands sent one at a time in the order asked, each answered up to its `RPRT` line.

use super::rig_lease::plain_host;
use super::rig_lease::{Fifo, Gate, lk};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::radio::{Reply, parse_reply, reply_end};

/// Why a command has no answer. `code` is hamlib's for an answer that said no; None: the link (or a refusal to send).
#[derive(Debug, Clone, PartialEq)]
pub struct RigErr {
    pub message: String,
    pub code: Option<i32>,
    /// A keying command that was never written: a halt or a stop came first.
    pub halted: bool,
}

impl RigErr {
    pub fn link(m: impl Into<String>) -> RigErr {
        RigErr {
            message: m.into(),
            code: None,
            halted: false,
        }
    }

    pub fn halted() -> RigErr {
        RigErr {
            message: "stopped before it was sent".into(),
            code: None,
            halted: true,
        }
    }

    /// The radio (or rigctld) answered and said no: the link is fine.
    pub fn said_no(&self) -> bool {
        self.code.is_some()
    }
}

impl std::fmt::Display for RigErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// What a keying command must still hold at the moment it is written.
pub struct Keying<'a> {
    pub gate: &'a Gate,
    /// The halt count when the person asked.
    pub seen: u64,
    /// The job's own stop.
    pub allowed: &'a dyn Fn() -> bool,
}

/// When this server last told one rigctld to key or unkey, over all connections. rigctld answers PTT from one memory
/// for everybody, so an unkey on another connection makes a radio that still transmits read as receiving.
#[derive(Debug, Default)]
pub struct PttSets {
    under_way: u32,
    count: u64,
    last: Option<Instant>,
    /// `T` commands written and never answered. Each may still be carried out, and put its own "0" into Hamlib's memory.
    unanswered: u32,
}

impl PttSets {
    /// How long until a PTT answer can only come from the radio (`fresh` after the last command).
    pub fn wait(&self, fresh: Duration) -> Duration {
        match self.last {
            _ if self.under_way > 0 => fresh,
            Some(at) => fresh.saturating_sub(at.elapsed()),
            None => Duration::ZERO,
        }
    }
    pub fn count(&self) -> u64 {
        self.count
    }
    /// How many late `T` commands could still fake a reading.
    pub fn unanswered(&self) -> u32 {
        self.unanswered
    }
    /// The radio's own word was had often enough that none of them can have given it all (`rig_vfo`).
    pub fn confirmed(&mut self) {
        self.unanswered = 0;
    }
}

pub type SharedPtt = Arc<Mutex<PttSets>>;

fn ptt_sets(host: &str, port: u32) -> SharedPtt {
    static ALL: LazyLock<Mutex<HashMap<(String, u32), SharedPtt>>> = LazyLock::new(Mutex::default);
    lk(&ALL)
        .entry((plain_host(host), port))
        .or_default()
        .clone()
}

/// Counted from before the command is written until its answer is in, or given up on.
struct Setting(SharedPtt);
impl Setting {
    fn of(cmd: &str, sets: &SharedPtt) -> Option<Setting> {
        (cmd.starts_with("T ") || cmd == "G TUNE").then(|| {
            let mut s = lk(sets);
            s.under_way += 1;
            s.count += 1;
            Setting(sets.clone())
        })
    }
}
impl Drop for Setting {
    fn drop(&mut self) {
        let mut s = lk(&self.0);
        s.under_way = s.under_way.saturating_sub(1);
        s.last = Some(Instant::now());
    }
}

/// Written and not waited for: a Halt with no thread to wait in. A `T` sent so counts as never answered.
/// True when it was written.
pub fn send_unheard(host: &str, port: u32, cmd: &str) -> bool {
    let within = Duration::from_millis(500);
    let sets = ptt_sets(host, port);
    let _setting = Setting::of(cmd, &sets);
    let Ok(addresses) = resolve(host, port, within) else {
        return false;
    };
    for a in addresses {
        if let Ok(mut s) = TcpStream::connect_timeout(&a, within) {
            let _ = s.set_write_timeout(Some(within));
            let _ = s.write_all(format!("+{cmd}\n").as_bytes());
            if cmd.starts_with("T ") {
                let mut s = lk(&sets);
                s.unanswered = s.unanswered.saturating_add(1);
            }
            return true;
        }
    }
    false
}

/// What every part of this unit talks to a radio through.
pub trait Link: Send + Sync {
    fn command(&self, cmd: &str) -> Result<Reply, RigErr>;
    /// The keying commands sent to this rigctld, by any connection.
    fn ptt_sets(&self) -> SharedPtt;
    /// A command that keys the transmitter: not written after a halt or a stop asked for since `key.seen`.
    fn keyed(&self, cmd: &str, key: &Keying<'_>) -> Result<Reply, RigErr> {
        key.gate
            .pass(key.seen, key.allowed, || ())
            .ok_or_else(RigErr::halted)?;
        self.command(cmd)
    }
}

struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

pub struct RigClient {
    pub host: String,
    pub port: u32,
    timeout: Duration,
    queue: Fifo,
    conn: Mutex<Option<Conn>>,
    /// The socket again, so `close` can end a read that another thread waits in.
    handle: Mutex<Option<TcpStream>>,
    closes: AtomicU64,
    ptt: SharedPtt,
}

fn refused(e: &std::io::Error, host: &str, port: u32) -> String {
    match e.kind() {
        ErrorKind::ConnectionRefused => {
            format!("connection refused by {host}:{port} (is rigctld running?)")
        }
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => {
            format!("{host} is unreachable")
        }
        ErrorKind::TimedOut | ErrorKind::WouldBlock => {
            format!("timeout connecting to {host}:{port}")
        }
        _ => e.to_string(),
    }
}

fn dropped(e: &std::io::Error, what: &str) -> String {
    match e.kind() {
        ErrorKind::ConnectionReset => format!("{what} ECONNRESET"),
        ErrorKind::BrokenPipe => format!("{what} EPIPE"),
        _ => e.to_string(),
    }
}

/// A name's addresses, within the time left (a slow resolver must not hold the radio), and only those a radio may be at:
/// whoever answers for a name on the network must not be able to point the server at itself or at the internet.
fn resolve(host: &str, port: u32, within: Duration) -> Result<Vec<SocketAddr>, String> {
    let all = look_up(host, port, within)?;
    // an address written out was checked when it was saved, and `localhost` can only come from an older log
    if host.parse::<std::net::IpAddr>().is_ok() || host.eq_ignore_ascii_case("localhost") {
        return Ok(all);
    }
    let ok: Vec<SocketAddr> = all
        .iter()
        .copied()
        .filter(|a| w1giv_core::radio::ip_allowed(a.ip()))
        .collect();
    match all.first() {
        Some(a) if ok.is_empty() => Err(format!(
            "{host} is at {}, which is not a private network address",
            a.ip()
        )),
        _ => Ok(ok),
    }
}

fn look_up(host: &str, port: u32, within: Duration) -> Result<Vec<SocketAddr>, String> {
    let cannot = || format!("cannot resolve {host}");
    let Ok(port) = u16::try_from(port) else {
        return Err(format!("Port should be >= 0 and < 65536. Received {port}."));
    };
    if let Ok(ip) = host.parse() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let name = host.to_string();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _ = tx.send(
            (name.as_str(), port)
                .to_socket_addrs()
                .map(|a| a.collect::<Vec<_>>()),
        );
    });
    // no thread to be had: an unkey must still find its radio, so it is looked up here, with no time limit
    if spawned.is_err() {
        return (host, port)
            .to_socket_addrs()
            .map(|a| a.collect())
            .map_err(|_| cannot());
    }
    match rx.recv_timeout(within) {
        Ok(Ok(a)) if !a.is_empty() => Ok(a),
        Ok(_) => Err(cannot()),
        Err(_) => Err(format!("timeout connecting to {host}:{port}")),
    }
}

/// Whether the connection can take a command: anything waiting on it now answers no command of ours and is dropped
/// (it would be read as the next answer), and a closed one is opened again.
fn usable(conn: &mut Conn) -> bool {
    conn.buf.clear();
    if conn.stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut chunk = [0u8; 512];
    let mut reads = 0;
    let ok = loop {
        match conn.stream.read(&mut chunk) {
            Ok(0) => break false,
            Ok(_) if reads < 64 => reads += 1,
            Ok(_) => break false,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => break e.kind() == ErrorKind::WouldBlock,
        }
    };
    ok && conn.stream.set_nonblocking(false).is_ok()
}

impl RigClient {
    pub fn new(host: &str, port: u32, timeout: Duration) -> RigClient {
        RigClient {
            host: host.to_string(),
            port,
            timeout,
            queue: Fifo::default(),
            conn: Mutex::new(None),
            handle: Mutex::new(None),
            closes: AtomicU64::new(0),
            ptt: ptt_sets(host, port),
        }
    }

    pub fn connected(&self) -> bool {
        lk(&self.handle).is_some()
    }

    /// Drop the connection; a command waiting for its answer ends with "connection closed".
    pub fn close(&self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
        if let Some(s) = lk(&self.handle).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn connect(&self) -> Result<Conn, RigErr> {
        let started = Instant::now();
        let addrs = resolve(&self.host, self.port, self.timeout).map_err(RigErr::link)?;
        let mut last = format!("timeout connecting to {}:{}", self.host, self.port);
        for a in addrs {
            let Some(left) = self
                .timeout
                .checked_sub(started.elapsed())
                .filter(|d| !d.is_zero())
            else {
                break;
            };
            match TcpStream::connect_timeout(&a, left) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_write_timeout(Some(self.timeout));
                    let h = stream
                        .try_clone()
                        .map_err(|e| RigErr::link(e.to_string()))?;
                    *lk(&self.handle) = Some(h);
                    return Ok(Conn {
                        stream,
                        buf: vec![],
                    });
                }
                Err(e) => last = refused(&e, &self.host, self.port),
            }
        }
        Err(RigErr::link(last))
    }

    fn exchange(&self, cmd: &str, key: Option<&Keying<'_>>) -> Result<Reply, RigErr> {
        // a line break inside a command would send a second one
        if cmd.contains(['\n', '\r']) {
            return Err(RigErr::link("a command cannot hold a line break"));
        }
        let _turn = self.queue.lock();
        let mut slot = lk(&self.conn);
        let mut kept = slot.take();
        if !kept.as_mut().is_some_and(|c| self.connected() && usable(c)) {
            kept = None;
        }
        let mut conn = match kept {
            Some(c) => c,
            None => {
                if let Some(s) = lk(&self.handle).take() {
                    let _ = s.shutdown(Shutdown::Both);
                }
                self.connect()?
            }
        };
        let closes = self.closes.load(Ordering::SeqCst);
        let _setting = Setting::of(cmd, &self.ptt);
        let line = format!("+{cmd}\n");
        let wrote = match key {
            None => conn.stream.write_all(line.as_bytes()),
            Some(k) => match k
                .gate
                .pass(k.seen, k.allowed, || conn.stream.write_all(line.as_bytes()))
            {
                Some(w) => w,
                None => {
                    *slot = Some(conn);
                    return Err(RigErr::halted());
                }
            },
        };
        let end = Instant::now() + self.timeout;
        let got = match wrote {
            Ok(()) => self.answer(&mut conn, cmd, end, closes),
            Err(e) => Err(dropped(&e, "write")),
        };
        if got.is_err() && cmd.starts_with("T ") {
            // timed out or dropped after it was (perhaps partly) written: it may be carried out later
            let mut s = lk(&self.ptt);
            s.unanswered = s.unanswered.saturating_add(1);
        }
        match got {
            Ok(chunk) => {
                *slot = Some(conn);
                parse_reply(&chunk).map_err(|(message, code)| RigErr {
                    message,
                    code: Some(code),
                    halted: false,
                })
            }
            Err(message) => {
                // the answer may still arrive and would be read as the next one: the connection goes
                let _ = conn.stream.shutdown(Shutdown::Both);
                lk(&self.handle).take();
                Err(RigErr::link(message))
            }
        }
    }

    fn answer(
        &self,
        conn: &mut Conn,
        cmd: &str,
        end: Instant,
        closes: u64,
    ) -> Result<String, String> {
        let timeout = || format!("timeout waiting for \"{cmd}\"");
        let closed = || self.closes.load(Ordering::SeqCst) != closes;
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(n) = reply_end(&conn.buf) {
                let rest = conn.buf.split_off(n);
                let got = std::mem::replace(&mut conn.buf, rest);
                return Ok(String::from_utf8_lossy(&got).into_owned());
            }
            if closed() {
                return Err("connection closed".into());
            }
            let Some(left) = end
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return Err(timeout());
            };
            conn.stream
                .set_read_timeout(Some(left))
                .map_err(|e| e.to_string())?;
            match conn.stream.read(&mut chunk) {
                Ok(0) => return Err("connection closed".into()),
                // an endless answer with no RPRT line is no answer
                Ok(n) if conn.buf.len() + n <= 1 << 20 => conn.buf.extend_from_slice(&chunk[..n]),
                Ok(_) => return Err("connection closed".into()),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Err(timeout());
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    return Err(if closed() {
                        "connection closed".into()
                    } else {
                        dropped(&e, "read")
                    });
                }
            }
        }
    }
}

impl Link for RigClient {
    fn ptt_sets(&self) -> SharedPtt {
        self.ptt.clone()
    }

    fn command(&self, cmd: &str) -> Result<Reply, RigErr> {
        self.exchange(cmd, None)
    }

    fn keyed(&self, cmd: &str, key: &Keying<'_>) -> Result<Reply, RigErr> {
        self.exchange(cmd, Some(key))
    }
}

impl Drop for RigClient {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name the system resolver turns into something else than it looks like is not connected to.
    #[test]
    fn a_name_is_judged_by_where_it_leads() {
        let t = Duration::from_secs(5);
        // the C library reads the leading zero as octal: this is 8.0.0.1
        let e = resolve("010.0.0.1", 4532, t).unwrap_err();
        assert!(e.contains("not a private network address"), "{e}");
        assert_eq!(resolve("127.0.0.1", 4532, t).unwrap().len(), 1);
        assert!(!resolve("localhost", 4532, t).unwrap().is_empty());
        assert!(resolve("10.1", 4532, t).is_ok(), "10.0.0.1");
    }
}
