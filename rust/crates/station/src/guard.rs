//! The guard in front of rigctld. rigctld skips what it does not know, so a web page open in a browser on this computer
//! could POST a body holding "T 1" to it and key the radio (no firewall filters loopback). So the real rigctld listens
//! only on a loopback address and port nobody can guess, and the app relays the station's port to it, line by line:
//! anything a web browser sends closes the connection, and so does the little of rigctld that reads past its own line or
//! runs raw commands. Parsed as Hamlib 4.7.1 does (tests/rigctl_parse.c). (The TypeScript twin: station/src/guard.ts.)
use crate::LockExt;
use crate::log::log;
use socket2::{SockRef, TcpKeepalive};
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tokio::time::{timeout, timeout_at};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RigAddr {
    pub host: String,
    pub port: u16,
}

/// A number another program cannot foresee (the standard library's randomly keyed hasher).
fn random() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos()));
    h.finish()
}

/// A new address for rigctld: somewhere in 127.0.0.0/8, never 127.0.0.x. (macOS has only 127.0.0.1.)
pub fn pick_addr(mac: bool) -> RigAddr {
    let port = 20_000 + (random() % 28_000) as u16;
    if mac {
        return RigAddr {
            host: "127.0.0.1".into(),
            port,
        };
    }
    loop {
        let [a, b, c, ..] = random().to_le_bytes();
        if (a, b) != (0, 0) && c != 0 && c != 255 {
            return RigAddr {
                host: format!("127.{a}.{b}.{c}"),
                port,
            };
        }
    }
}

/// Where the rigctld with this command line listens, when it is one behind the guard (the last -t counts).
pub fn addr_in_cmd(cmd: &str) -> Option<RigAddr> {
    let host = regex::Regex::new(r#"(?:^|\s)-T\s*"?(127(?:\.\d{1,3}){3})"?(?:\s|$)"#).ok()?;
    let port = regex::Regex::new(r"(?:^|\s)-t\s*(\d+)").ok()?;
    let port: u16 = port.captures_iter(cmd).last()?[1].parse().ok()?;
    let host = host.captures(cmd)?[1].to_string();
    (port > 0).then_some(RigAddr { host, port })
}

/// In the app's folder: where the guarded rigctld listens, for an app or a supervisor started after it.
pub const HIDDEN: &str = "rigctld.json";

pub fn read_hidden(home: &Path) -> Option<RigAddr> {
    let text = std::fs::read_to_string(home.join(HIDDEN)).ok()?;
    let a: RigAddr = serde_json::from_str(&text).ok()?;
    let ip: std::net::Ipv4Addr = a.host.parse().ok()?;
    (ip.is_loopback() && a.port > 0).then_some(a)
}

pub const MAX_LINE: usize = 1000;
/// Commands of one client that may wait for rigctld's answer. A rig client sends one and waits.
pub const MAX_WAITING: usize = 64;
/// Replies a client has not taken: this long, or this much, and it is dropped.
pub const BACKLOG_FOR: Duration = Duration::from_secs(2);
const MAX_BACKLOG: usize = 1 << 20;

/// A line only a web browser (or something that is not a rig client) sends.
pub fn looks_web(line: &str) -> bool {
    const METHODS: [&str; 9] = [
        "GET ", "HEAD ", "POST ", "PUT ", "DELETE ", "CONNECT ", "OPTIONS ", "TRACE ", "PATCH ",
    ];
    let header = line.split_once(':').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    METHODS.iter().any(|m| line.starts_with(m))
        || header
        || line.starts_with('/')
        || line.contains(" HTTP/")
}

#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Words(u8),
    /// The rest of the line.
    Line,
    /// send_raw.
    Raw,
}

// rigctld's commands: letter ('-' for none), long name, what it takes, and 'n' when it takes no VFO word in VFO mode
const COMMANDS: &str = "F set_freq 1,f get_freq 0,M set_mode 2,m get_mode 0,I set_split_freq 1,i get_split_freq 0,\
X set_split_mode 2,x get_split_mode 0,K set_split_freq_mode 3,k get_split_freq_mode 0,S set_split_vfo 2,\
s get_split_vfo 0,N set_ts 1,n get_ts 0,L set_level 2,l get_level 1,U set_func 2,u get_func 1,P set_parm 2 n,\
p get_parm 1 n,G vfo_op 1,g scan 2,A set_trn 1 n,a get_trn 0 n,R set_rptr_shift 1,r get_rptr_shift 0,\
O set_rptr_offs 1,o get_rptr_offs 0,C set_ctcss_tone 1,c get_ctcss_tone 0,D set_dcs_code 1,d get_dcs_code 0,\
- set_ctcss_sql 1,- get_ctcss_sql 0,- set_dcs_sql 1,- get_dcs_sql 0,V set_vfo 1 n,v get_vfo 0 n,T set_ptt 1,\
t get_ptt 0,E set_mem 1,e get_mem 0,h get_channel 2 n,B set_bank 1,_ get_info 0 n,J set_rit 1,j get_rit 0,\
Z set_xit 1,z get_xit 0,Y set_ant 2,y get_ant 1,- set_powerstat 1 n,- get_powerstat 0 n,- send_dtmf 1 n,\
- recv_dtmf 0 n,- reset 1 n,b send_morse line n,- stop_morse 0 n,- wait_morse 0 n,- send_voice_mem 1 n,\
- stop_voice_mem 0 n,- get_dcd 0 n,- uplink 1 n,- set_twiddle 1 n,- get_twiddle 0 n,- set_cache 1 n,\
- get_cache 0 n,2 power2mW 3 n,4 mW2power 3 n,1 dump_caps 0 n,3 dump_conf 0 n,- dump_state 0 n,- chk_vfo 0 n,\
- set_vfo_opt 1 n,- get_vfo_info 1 n,- get_rig_info 0 n,- get_vfo_list 0 n,- get_modes 0 n,- get_clock 0 n,\
- set_clock 1 n,- halt 0 n,- pause 1 n,- password 1 n,- set_separator 1 n,- get_separator 0 n,\
- set_lock_mode 1 n,- get_lock_mode 0 n,- get_mode_bandwidths 1 n,- send_raw raw n,- client_version 1 n,\
- hamlib_version 0 n,- set_gpio 2 n,- get_gpio 1 n,- set_conf 2 n,- get_conf 1 n,- test 1 n";
// Not here, so refused: w / send_cmd and W / send_cmd_rx (raw bytes to the radio, which W1GIV does not use) and
// H / set_channel (it reads its fields from the lines after it).

/// The command of this letter, or else of this long name.
fn command(letter: Option<char>, long: &str) -> Option<(&'static str, Takes, bool)> {
    COMMANDS.split(',').find_map(|entry| {
        let mut f = entry.split_whitespace();
        let (l, name, takes) = (f.next()?, f.next()?, f.next()?);
        let found = match letter {
            Some(c) => c != '-' && l.starts_with(c),
            None => name == long,
        };
        let takes = match takes {
            "line" => Takes::Line,
            "raw" => Takes::Raw,
            n => Takes::Words(n.parse().ok()?),
        };
        found.then_some((name, takes, f.next() == Some("n")))
    })
}

/// The one form of send_raw W1GIV sends (a bank selected by CI-V). Hamlib 4.7.1 overflows its stack on others.
fn send_raw_ok(line: &str) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let line = line.strip_prefix('+').unwrap_or(line);
    let Some((count, data)) = line
        .strip_prefix("\\send_raw ")
        .and_then(|r| r.split_once(' '))
    else {
        return false;
    };
    let count_ok = (1..=2).contains(&count.len())
        && count.bytes().all(|b| b.is_ascii_digit())
        && count.parse::<u8>().is_ok_and(|n| n <= 64);
    let bytes: Vec<&str> = data.split(';').collect();
    count_ok
        && bytes.len() <= 64
        && bytes.iter().all(|b| {
            b.len() == 3 && b.starts_with('x') && b[1..].bytes().all(|h| h.is_ascii_hexdigit())
        })
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r')
}

/// C's ispunct, without the four rigctld does not take as a separator.
fn separator(c: u8) -> bool {
    c.is_ascii_punctuation() && !b"\\_#()".contains(&c)
}

/// The next word, which must be on this line: rigctld would otherwise take it from the next one.
fn word<'a>(line: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
    if !line.get(*i).is_some_and(|&c| space(c)) {
        return None;
    }
    while line.get(*i).is_some_and(|&c| space(c)) {
        *i += 1;
    }
    let from = *i;
    while line.get(*i).is_some_and(|&c| !space(c)) {
        *i += 1;
    }
    (*i > from && *i - from <= 500).then(|| &line[from..*i])
}

const UNKNOWN: &str = "it holds a command that is not passed on";
const SHORT: &str = "a command without all it takes on the line";

/// Why this line may not reach rigctld, or None. `vfo` is the connection's VFO mode, which the line may switch.
pub fn check_line(line: &str, vfo: &mut bool) -> Option<&'static str> {
    if looks_web(line) {
        return Some("it is what a web browser sends");
    }
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if space(b[i]) {
            i += 1;
            continue;
        }
        // the reply's form: '+', then one punctuation character
        if b[i] == b'+' {
            i += 1;
        }
        if b.get(i).is_some_and(|&c| separator(c)) {
            i += 1;
        }
        let Some(&c) = b.get(i).filter(|&&c| !space(c)) else {
            continue;
        };
        // a comment, to the end of the line or a carriage return
        if c == b'#' {
            while i < b.len() && b[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if c == b'q' || c == b'Q' {
            return None;
        }
        let found = if c == b'\\' {
            let from = i + 1;
            i = from;
            while b.get(i).is_some_and(|&c| !space(c)) {
                i += 1;
            }
            command(None, line.get(from..i).unwrap_or(""))
        } else {
            i += 1;
            command(Some(c as char), "")
        };
        let Some((name, takes, no_vfo)) = found else {
            return Some(UNKNOWN);
        };
        let words = match takes {
            Takes::Raw => {
                return (!send_raw_ok(line)).then_some("send_raw in a form that is not passed on");
            }
            // the rest of the line is the text (rigctld reads at most 510 characters and would run what follows)
            Takes::Line => {
                return (b.len() == i || b.len() - i > 500)
                    .then_some("send_morse without its text on the line");
            }
            Takes::Words(n) => n,
        };
        if *vfo && !no_vfo && word(b, &mut i).is_none() {
            return Some("a command without its VFO on the line");
        }
        let mut first: &[u8] = b"";
        for k in 0..words {
            let Some(w) = word(b, &mut i) else {
                return Some(SHORT);
            };
            // ("M ?" lists the modes and takes no second word)
            if k == 0 {
                first = w;
                if w.starts_with(b"?") {
                    break;
                }
            }
        }
        if name == "set_vfo_opt" {
            if first != b"0" && first != b"1" {
                return Some("set_vfo_opt takes 0 or 1");
            }
            *vfo = first == b"1";
        }
    }
    None
}

/// A connection's bytes, cut into lines; only whole lines that pass are handed on.
#[derive(Default)]
pub struct LineGate {
    line: String,
    nothing: u32,
}

impl LineGate {
    /// The lines (with their newlines) that may go on, and why the connection ends now if it does.
    pub fn feed(
        &mut self,
        data: &[u8],
        mut check: impl FnMut(&str) -> Option<&'static str>,
    ) -> (String, Option<&'static str>) {
        let mut pass = String::new();
        for &b in data {
            if b == b'\n' {
                if let Some(why) = check(&self.line) {
                    return (pass, Some(why));
                }
                if !is_nothing(&self.line) {
                    pass.push_str(&self.line);
                    pass.push('\n');
                    self.nothing = 0;
                } else {
                    self.nothing += 1;
                    if self.nothing > MAX_NOTHING {
                        return (pass, Some("too many empty lines"));
                    }
                }
                self.line.clear();
                continue;
            }
            if (b < 0x20 && b != b'\t' && b != b'\r') || b >= 0x7f {
                return (pass, Some("it holds bytes no rig client sends"));
            }
            self.line.push(b as char);
            if self.line.len() > MAX_LINE {
                return (pass, Some("a line is too long"));
            }
        }
        (pass, None)
    }
}

type Target = Arc<dyn Fn() -> Option<RigAddr> + Send + Sync>;
type SaidAt = Arc<Mutex<Option<Instant>>>;

/// A blank or comment line: rigctld does nothing for it and answers nothing, so it is not passed on.
fn is_nothing(line: &str) -> bool {
    let mut comment = false;
    line.bytes().all(|b| match b {
        b'\r' => {
            comment = false;
            true
        }
        b'#' => {
            comment = true;
            true
        }
        b' ' | b'\t' => true,
        _ => comment,
    })
}

// No rig client sends them. A connection pumping them would keep the app too busy to beat to its watch
const MAX_NOTHING: u32 = 100;

/// Connections served at once.
pub const MAX_CLIENTS: usize = 32;
// Past those, a connection is taken only for unkeying: it may say these and nothing else, so that a Halt gets through
// however many connections sit there. None of the 32 is ever closed for a newer one.
// Extra ones waiting for no answer give way, the oldest first. There is room for many: one that has just come must not
// be gone before its line is read, however fast others come. Extra ones waiting for an answer are never given up for
// a newer one; past MAX_BUSY of them an unkey is still passed on, only its answer is not waited for.
const MAX_IDLE: usize = 512;
const MAX_BUSY: usize = 64;
const UNKEYER_FOR: Duration = Duration::from_secs(10);
/// A connection that has sent no command by now is closed (rig clients send one as they connect).
const SILENT_FOR: Duration = Duration::from_secs(30);

/// What an extra connection is doing, as far as giving way to a newer one goes.
#[derive(Default)]
struct Extra {
    /// Given up for a newer one.
    evicted: bool,
    /// Waiting for an answer: counted in `Shared::busy`.
    held: bool,
    /// It has its way to rigctld already.
    spoke: bool,
}

/// What the extra connections share.
#[derive(Default)]
struct Shared {
    busy: AtomicUsize,
    /// An unanswered 'T 0' is on its way and not yet written.
    unkeying: AtomicBool,
}

/// A connection's place: one of the 32, or an extra one.
#[derive(Clone)]
enum Seat {
    Place(Duration),
    Extra(Arc<Mutex<Extra>>, Arc<Shared>),
}

impl Seat {
    /// A line is about to be passed on. False: the connection is done with.
    fn accepted(&self, pass: &str, to: &RigAddr) -> bool {
        let Seat::Extra(me, shared) = self else {
            return true;
        };
        let mut me = me.locked();
        if me.evicted {
            return false;
        }
        if me.held {
            return true;
        }
        if shared.busy.fetch_add(1, Ordering::SeqCst) < MAX_BUSY {
            (me.held, me.spoke) = (true, true);
            return true;
        }
        shared.busy.fetch_sub(1, Ordering::SeqCst);
        // (one that has its way to rigctld already costs nothing more)
        if me.spoke {
            return true;
        }
        if pass.lines().any(unkeys_off) {
            unkey_unanswered(to.clone(), shared.clone());
        }
        false
    }

    /// Everything it asked has been answered.
    fn answered(&self) {
        if let Seat::Extra(me, shared) = self {
            let mut me = me.locked();
            if me.held {
                me.held = false;
                shared.busy.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
}

/// The count of one that ends while it waits is given back.
struct Held(Seat);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.answered();
    }
}

/// 'T 0' to rigctld with nobody waiting for the answer. One on its way, not yet written, does for all that ask.
fn unkey_unanswered(to: RigAddr, shared: Arc<Shared>) {
    if shared.unkeying.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        let within = Duration::from_secs(5);
        let rig = timeout(within, TcpStream::connect((to.host.as_str(), to.port))).await;
        shared.unkeying.store(false, Ordering::SeqCst);
        if let Ok(Ok(mut rig)) = rig {
            let _ = rig.write_all(b"T 0\n").await;
            let _ = rig.shutdown().await;
            let _ = timeout(within, rig.read_to_end(&mut Vec::new())).await;
        }
    });
}

fn unkeys_off(line: &str) -> bool {
    let l = line.strip_suffix('\r').unwrap_or(line);
    let l = l.strip_prefix('+').unwrap_or(l);
    ["T 0", "\\set_ptt 0"].contains(&l)
}

fn unkeys_only(line: &str) -> Option<&'static str> {
    let l = line.strip_suffix('\r').unwrap_or(line);
    let l = l.strip_prefix('+').unwrap_or(l);
    let fine = unkeys_off(line) || ["t", "\\get_ptt"].contains(&l) || is_nothing(line);
    (!fine).then_some("too many connections")
}

/// The station's rigctld port, on all addresses as rigctld was, relayed to the real one.
pub struct Guard {
    target: Target,
    host: String,
    /// The port and the task that listens on it.
    open: Mutex<Option<(u16, JoinHandle<()>)>>,
    turn: tokio::sync::Mutex<()>,
    said: SaidAt,
    /// Counted up by the task that takes connections, and the count last asked about.
    pulse: Arc<AtomicU64>,
    seen: AtomicU64,
    silent_ms: AtomicU64,
}

impl Guard {
    pub fn new(target: Target, host: &str) -> Guard {
        Guard {
            target,
            host: host.to_string(),
            open: Mutex::new(None),
            turn: tokio::sync::Mutex::new(()),
            said: SaidAt::default(),
            pulse: Arc::default(),
            seen: AtomicU64::new(0),
            silent_ms: AtomicU64::new(SILENT_FOR.as_millis() as u64),
        }
    }

    /// How long a connection may send no command (set before listening; tests shorten it).
    pub fn silent_for(&self, d: Duration) {
        self.silent_ms.store(d.as_millis() as u64, Ordering::SeqCst);
    }

    /// Whether connections are still being taken: true when not listening at all, else when the task that takes them
    /// has run since this was last asked (at least half a second ago).
    pub fn alive(&self) -> bool {
        let now = self.pulse.load(Ordering::SeqCst);
        !self.listening() || self.seen.swap(now, Ordering::SeqCst) != now
    }

    pub fn listening(&self) -> bool {
        self.open.locked().is_some()
    }

    /// Listen on `port` (nothing to do when it already does).
    pub async fn listen(&self, port: u16) -> std::io::Result<()> {
        let _turn = self.turn.lock().await;
        if self.open.locked().as_ref().is_some_and(|o| o.0 == port) {
            return Ok(());
        }
        self.close();
        let listener = TcpListener::bind((self.host.as_str(), port)).await?;
        let (target, said, pulse) = (self.target.clone(), self.said.clone(), self.pulse.clone());
        // (aborting it drops the listener and every connection)
        let silent_for = Duration::from_millis(self.silent_ms.load(Ordering::SeqCst));
        let task = tokio::spawn(async move {
            let mut conns = JoinSet::new();
            let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
            let shared = Arc::new(Shared::default());
            // the extra connections, the oldest first
            let mut extra: VecDeque<(Arc<Mutex<Extra>>, AbortHandle)> = VecDeque::new();
            let mut beat = tokio::time::interval(Duration::from_millis(400));
            loop {
                tokio::select! {
                    _ = beat.tick() => { pulse.fetch_add(1, Ordering::SeqCst); }
                    acc = listener.accept() => {
                        let Ok((client, _)) = acc else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        };
                        let Some(to) = target() else {
                            continue;
                        };
                        let said = said.clone();
                        // (one whose computer has gone is found out in the end)
                        let alive = TcpKeepalive::new()
                            .with_time(Duration::from_secs(30))
                            .with_interval(Duration::from_secs(10));
                        let _ = SockRef::from(&client).set_tcp_keepalive(&alive);
                        if let Ok(slot) = slots.clone().try_acquire_owned() {
                            conns.spawn(async move {
                                relay(client, to, said, Seat::Place(silent_for)).await;
                                drop(slot);
                            });
                            continue;
                        }
                        // (each is looked at once at most: a waiting one goes to the back)
                        for _ in 0..extra.len() {
                            if extra.len() < MAX_IDLE {
                                break;
                            }
                            let Some((state, task)) = extra.pop_front() else {
                                break;
                            };
                            let mut me = state.locked();
                            if task.is_finished() {
                                continue;
                            }
                            if me.held {
                                drop(me);
                                extra.push_back((state, task));
                                continue;
                            }
                            // (decided with its state held: a line it reads from now on was not accepted)
                            me.evicted = true;
                            task.abort();
                        }
                        let state = Arc::new(Mutex::new(Extra::default()));
                        let seat = Seat::Extra(state.clone(), shared.clone());
                        extra.push_back((state, conns.spawn(relay(client, to, said, seat))));
                    }
                    Some(_) = conns.join_next(), if !conns.is_empty() => {}
                }
            }
        });
        *self.open.locked() = Some((port, task));
        Ok(())
    }

    pub fn close(&self) {
        if let Some((_, task)) = self.open.locked().take() {
            task.abort();
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.close();
    }
}

fn refused(said: &SaidAt, why: &str) {
    let mut at = said.locked();
    if at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
        return;
    }
    *at = Some(Instant::now());
    log(
        "guard",
        &format!("a connection to the rigctld port was closed: {why}"),
    );
}

/// How one side of a relay came to an end.
enum End {
    /// It is over in the ordinary way.
    Done,
    /// The client is not to be served any further.
    Dropped(&'static str),
}

/// Lines rigctld will answer: not the empty ones, nor comments.
fn waiting_in(pass: &str) -> usize {
    let lines = pass.lines().map(str::trim);
    lines
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .count()
}

/// One client and one connection to rigctld of its own, so that none waits for another.
async fn relay(client: TcpStream, to: RigAddr, said: SaidAt, seat: Seat) {
    let only_unkey = matches!(seat, Seat::Extra(..));
    let _held = Held(seat.clone());
    // an extra one has this long in all, a place this long for its first command
    let began = tokio::time::Instant::now();
    let first_within = match &seat {
        Seat::Place(silent) => *silent,
        Seat::Extra(..) => UNKEYER_FOR,
    };
    let _ = client.set_nodelay(true);
    let (mut from_client, mut to_client) = client.into_split();
    let (mut gate, mut vfo) = (LineGate::default(), false);
    let mut check = move |l: &str| {
        if only_unkey {
            unkeys_only(l)
        } else {
            check_line(l, &mut vfo)
        }
    };
    let mut chunk = [0u8; 4096];
    // rigctld is connected to for the first line that passes, not before
    let (first, why) = loop {
        let read = timeout_at(began + first_within, from_client.read(&mut chunk));
        let n = match read.await {
            Ok(Ok(n @ 1..)) => n,
            _ => return,
        };
        let (pass, why) = gate.feed(&chunk[..n], &mut check);
        if !pass.is_empty() {
            break (pass, why);
        }
        if let Some(why) = why {
            refused(&said, why);
            return;
        }
    };
    if waiting_in(&first) > MAX_WAITING {
        refused(&said, "too many commands wait for an answer");
        return;
    }
    if !seat.accepted(&first, &to) {
        return;
    }
    // From here an accepted line reaches rigctld whatever happens to the client: nothing below gives up before it is
    // written (the extra connection's time limit starts after it)
    let connect = TcpStream::connect((to.host.as_str(), to.port));
    // rigctld is not there: the client hears so at once
    let Ok(Ok(rig)) = timeout(Duration::from_secs(3), connect).await else {
        return;
    };
    let _ = rig.set_nodelay(true);
    let (mut from_rig, mut to_rig) = rig.into_split();
    if to_rig.write_all(first.as_bytes()).await.is_err() {
        return;
    }
    let waiting = AtomicUsize::new(waiting_in(&first));
    let queued = AtomicUsize::new(0);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    // rigctld is always read: it holds its one lock on the radio while it writes, so a client that does not take its
    // replies would hold up every other one, unkeying included. Such a client is dropped instead
    let taken = async {
        let tx = tx;
        let mut chunk = [0u8; 4096];
        loop {
            let n = match from_rig.read(&mut chunk).await {
                Ok(0) | Err(_) => return End::Done,
                Ok(n) => n,
            };
            let lines = chunk[..n].iter().filter(|&&b| b == b'\n').count();
            // (only this side takes away, so what is there now can be taken)
            waiting.fetch_sub(lines.min(waiting.load(Ordering::SeqCst)), Ordering::SeqCst);
            if queued.fetch_add(n, Ordering::SeqCst) + n > MAX_BACKLOG {
                return End::Dropped("it does not take its replies");
            }
            let _ = tx.send((Instant::now(), chunk[..n].to_vec()));
        }
    };
    // and handed to the client. A client that is gone takes none, and what it sent still goes to rigctld
    let given = async {
        let mut gone = false;
        while let Some((since, data)) = rx.recv().await {
            if !gone {
                match timeout(BACKLOG_FOR, to_client.write_all(&data)).await {
                    Ok(wrote) => gone = wrote.is_err(),
                    Err(_) => return End::Dropped("it does not take its replies"),
                }
                if !gone && since.elapsed() > BACKLOG_FOR {
                    return End::Dropped("it does not take its replies");
                }
                if waiting.load(Ordering::SeqCst) == 0 {
                    seat.answered();
                }
            }
            queued.fetch_sub(data.len(), Ordering::SeqCst);
        }
        End::Done
    };
    let commands = async {
        let mut why = why;
        let end = loop {
            if let Some(why) = why {
                break End::Dropped(why);
            }
            let n = match from_client.read(&mut chunk).await {
                Ok(0) | Err(_) => break End::Done,
                Ok(n) => n,
            };
            let (pass, refused) = gate.feed(&chunk[..n], &mut check);
            why = refused;
            if pass.is_empty() {
                continue;
            }
            if !seat.accepted(&pass, &to) {
                break End::Done;
            }
            let lines = waiting_in(&pass);
            if waiting.fetch_add(lines, Ordering::SeqCst) + lines > MAX_WAITING {
                break End::Dropped("too many commands wait for an answer");
            }
            if to_rig.write_all(pass.as_bytes()).await.is_err() {
                break End::Done;
            }
        };
        // rigctld is told the client is done sending: it answers what is left and closes
        let _ = to_rig.shutdown().await;
        end
    };
    tokio::pin!(taken, given, commands);
    let ran = async {
        tokio::select! {
            e = &mut taken => match e {
                End::Done => timeout(Duration::from_secs(1), given).await.unwrap_or(End::Done),
                dropped => dropped,
            },
            e = &mut given => e,
            e = &mut commands => match e {
                End::Done => {
                    let rest = async { tokio::join!(taken, given).1 };
                    timeout(Duration::from_secs(5), rest).await.unwrap_or(End::Done)
                }
                dropped => dropped,
            },
        }
    };
    let end = match &seat {
        Seat::Place(_) => ran.await,
        Seat::Extra(..) => timeout_at(began + UNKEYER_FOR, ran)
            .await
            .unwrap_or(End::Done),
    };
    if let End::Dropped(why) = end {
        refused(&said, why);
    }
}
