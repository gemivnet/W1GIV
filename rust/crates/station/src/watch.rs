//! The unkey watch: a small process of its own that the station app beats to about every second, from the runtime that
//! runs the guard, down a pipe. When the pipe closes (the app ended) or falls silent (the app hangs) it unkeys straight
//! at rigctld until the radio reads back on receive, and a hung app is ended so that it gets started again. With the
//! app gone or stuck, so is the guard: nothing else reaches rigctld through the station's port. It runs from a copy of
//! the program, so the program's own file is never held. (The TypeScript app's twin: watch.ts.)
use crate::guard::{RigAddr, read_hidden};
use crate::log::log;
use crate::version::VERSION;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Silence this long is a hung app.
pub const SILENCE: Duration = Duration::from_secs(5);
/// The silence allowed once for a step the app announced (starting an installer), only while the radio receives.
const LONG: Duration = Duration::from_secs(60);
/// Ordinary beats for this long before an announced step gets the whole of it again.
const REARM: Duration = Duration::from_secs(30);
const BEAT: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(250);
/// A tick this late means this process did not run either (the computer slept, or was starved): no hang to tell.
const GAP: Duration = Duration::from_secs(2);

/// One line to the rigctld there on a connection of its own, and its first answer ("" none, None nobody there).
fn ask(a: &RigAddr, line: &str) -> Option<String> {
    let wait = Duration::from_secs(1);
    let addr = SocketAddr::new(a.host.parse::<IpAddr>().ok()?, a.port);
    let mut s = TcpStream::connect_timeout(&addr, wait).ok()?;
    let _ = s.set_read_timeout(Some(wait));
    let _ = s.set_write_timeout(Some(wait));
    let mut reply = [0u8; 64];
    let n = s
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|()| s.read(&mut reply))
        .unwrap_or(0);
    Some(String::from_utf8_lossy(&reply[..n]).into_owned())
}

/// Where a radio left keyed can be reached with the app not there: the hidden rigctld, and whatever listens on the port
/// the app noted as keyed (a rigctld of an older version, when the hidden address is a stale one).
pub fn unkey_targets(home: &Path) -> Vec<RigAddr> {
    let note = std::fs::read_to_string(home.join("keyed")).ok();
    let noted = note
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .map(|port| RigAddr {
            host: "127.0.0.1".into(),
            port,
        });
    read_hidden(home).into_iter().chain(noted).collect()
}

#[derive(PartialEq)]
enum Said {
    Yes,
    No,
    Nobody,
    /// The radio took 'T 0' and answers 't' with an error.
    Blind,
}

/// 'T 0', and 't' reading 0 twice after it: one taken 'T 0' proves nothing (a 'T 1' on its way may land after it, and
/// Hamlib answers 't' from memory for half a second).
fn confirmed(a: &RigAddr) -> Said {
    let Some(said) = ask(a, "T 0") else {
        return Said::Nobody;
    };
    if !said.starts_with("RPRT 0") {
        return Said::No;
    }
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(700));
        let t = ask(a, "t").unwrap_or_default();
        match t.trim() {
            "0" => {}
            t if t.starts_with("RPRT") => return Said::Blind,
            _ => return Said::No,
        }
    }
    Said::Yes
}

/// Again and again until every rigctld that answers reads receive, for `limit`. Given up when nobody is there for a
/// minute, or after 5 rounds in a row of a radio that cannot report its PTT.
pub fn unkey_until_receive(home: &Path, limit: Duration) -> bool {
    let began = Instant::now();
    let mut wait = Duration::from_millis(200);
    let mut silent: Option<Instant> = None;
    let mut blind = 0;
    loop {
        let targets = unkey_targets(home);
        if targets.is_empty() {
            return false;
        }
        // side by side: one that does not answer must not hold back the other
        let said: Vec<Said> = std::thread::scope(|s| {
            let all: Vec<_> = targets.iter().map(|a| s.spawn(|| confirmed(a))).collect();
            all.into_iter()
                .map(|t| t.join().unwrap_or(Said::No))
                .collect()
        });
        blind = if said.contains(&Said::Blind) && !said.contains(&Said::No) {
            blind + 1
        } else {
            0
        };
        if blind >= 5 {
            return false;
        }
        if said.iter().all(|s| *s == Said::Nobody) {
            silent.get_or_insert_with(Instant::now);
        } else {
            silent = None;
            if !said.contains(&Said::No) && !said.contains(&Said::Blind) {
                return true;
            }
        }
        if began.elapsed() >= limit || silent.is_some_and(|s| s.elapsed() > Duration::from_secs(60))
        {
            return false;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_secs(2));
    }
}

/// End the app, after making sure its number is still its own.
#[cfg(unix)]
fn end_app(pid: u32, _image: &str) {
    // still our parent, so the number cannot have gone to another program
    // SAFETY: getppid takes nothing; kill(2) takes a pid number and a signal number.
    unsafe {
        if libc::getppid() == pid as i32 {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn end_app(pid: u32, image: &str) {
    let mut c = Command::new("taskkill");
    c.args(["/F", "/PID", &pid.to_string(), "/FI"])
        .arg(format!("IMAGENAME eq {image}"));
    quiet(&mut c);
    let _ = c.status();
}

/// Whether every rigctld there is says plainly that the radio receives. With no note of a keyed radio, a port that
/// refuses counts too: nothing runs there (the radio is off). No answer in time does not.
fn on_receive(home: &Path) -> bool {
    let noted = home.join("keyed").exists();
    let receives = |a: &RigAddr| {
        let Ok(ip) = a.host.parse::<IpAddr>() else {
            return false;
        };
        // (long enough for a refusal to arrive: Windows takes 2 s to give one)
        // (the connection that looks is closed again before 't' is asked on one of its own)
        let there =
            TcpStream::connect_timeout(&SocketAddr::new(ip, a.port), Duration::from_secs(3));
        match there.map(drop) {
            Err(e) => !noted && e.kind() == std::io::ErrorKind::ConnectionRefused,
            Ok(()) => ask(a, "t").is_some_and(|t| t.trim() == "0"),
        }
    };
    unkey_targets(home).iter().all(receives)
}

#[derive(Debug, PartialEq)]
pub enum State {
    Alive,
    /// Not heard for too long.
    Quiet,
    /// The same, but in an announced step: waited out if the radio says it receives.
    Allowed,
}

/// What the app has said down the pipe, and whether that makes it hung.
pub struct Life {
    last: Instant,
    /// The first 'L' of the allowance in use, and since when only ordinary beats have come.
    first: Option<Instant>,
    plain: Option<Instant>,
    long: bool,
}

impl Life {
    pub fn new(now: Instant) -> Life {
        Life {
            last: now,
            first: None,
            plain: None,
            long: false,
        }
    }

    /// '.' is a sign of life. 'L' is not: it asks for the long silence, counted from the first one.
    pub fn heard(&mut self, byte: u8, now: Instant) {
        if byte == b'L' {
            (self.long, self.plain) = (true, None);
            self.first.get_or_insert(now);
            return;
        }
        (self.long, self.last) = (false, now);
        if self.first.is_some() && now - *self.plain.get_or_insert(now) >= REARM {
            (self.first, self.plain) = (None, None);
        }
    }

    /// This process did not run either: the app gets a fresh stretch to be heard in.
    pub fn slept(&mut self, now: Instant) {
        self.last = now;
        if self.first.is_some() {
            self.first = Some(now);
        }
    }

    pub fn state(&self, now: Instant) -> State {
        if now.saturating_duration_since(self.last) <= SILENCE {
            State::Alive
        } else if self.long && self.first.is_some_and(|f| now - f <= LONG) {
            State::Allowed
        } else {
            State::Quiet
        }
    }
}

/// `unkey-watch HOME PID IMAGE`. The app sends '.' about every second, and 'L' before a step that may hold it up.
pub fn unkey_watch(home: &Path, pid: u32, image: &str) {
    let life = Arc::new(Mutex::new(Life::new(Instant::now())));
    let closed = Arc::new(AtomicBool::new(false));
    let (l, c) = (life.clone(), closed.clone());
    std::thread::spawn(move || {
        let mut chunk = [0u8; 64];
        let mut input = std::io::stdin().lock();
        while let Ok(n @ 1..) = input.read(&mut chunk) {
            let mut life = l.lock().unwrap_or_else(|e| e.into_inner());
            for &byte in &chunk[..n] {
                life.heard(byte, Instant::now());
            }
        }
        c.store(true, Ordering::SeqCst);
    });
    let lock = || life.lock().unwrap_or_else(|e| e.into_inner());
    let mut tick = Instant::now();
    let hung = loop {
        std::thread::sleep(TICK);
        if tick.elapsed() > GAP {
            lock().slept(Instant::now());
        }
        if closed.load(Ordering::SeqCst) {
            break false;
        }
        let state = lock().state(Instant::now());
        // never with the radio transmitting, or not saying: then the short silence holds
        let hung = state == State::Quiet || (state == State::Allowed && !on_receive(home));
        tick = Instant::now();
        if hung {
            break true;
        }
    };
    // the radio first, briefly; then the hung app (its end closes what it had on the way to rigctld); then for as long
    // as it takes
    let radio = !unkey_targets(home).is_empty();
    if hung {
        log(
            "watch",
            "the station app stopped answering: unkeying, then ending it",
        );
        unkey_until_receive(home, Duration::from_secs(5));
        if pid > 1 {
            end_app(pid, image);
            log("watch", "the hung station app was ended");
        }
    }
    let done = unkey_until_receive(home, Duration::from_secs(300));
    if radio {
        log(
            "watch",
            if done {
                "the station app is gone: unkeyed, the radio reads receive"
            } else {
                "gave up: the radio could not be confirmed on receive, check it"
            },
        );
    }
}

/// Where the watch's copy goes when the station's folder will not take it.
pub fn second_place() -> PathBuf {
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        local.join("W1GIV Station Watch")
    }
    #[cfg(not(windows))]
    {
        // SAFETY: getuid takes nothing and cannot fail.
        let user = unsafe { libc::getuid() };
        std::env::temp_dir().join(format!("w1giv-station-watch-{user}"))
    }
}

/// The SHA-256 of a file, read in pieces.
pub fn sha256_hex(file: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut file = std::fs::File::open(file)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match std::io::Read::read(&mut file, &mut buf) {
            Ok(0) => break,
            Ok(n) => hash.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn make_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)?;
    // (the temp folder is shared: a folder another user made there is not used)
    #[cfg(unix)]
    if dir == second_place() {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid takes nothing and cannot fail.
        if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
            return Err(std::io::Error::other("the folder is not this user's"));
        }
    }
    Ok(())
}

/// A copy of `from` in a file made new: nothing planted under that name is written through.
fn write_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut new = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    std::io::copy(&mut source, &mut new)?;
    new.set_permissions(source.metadata()?.permissions())
}

fn copy_into(exe: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let size = std::fs::metadata(exe)?.len();
    let ext = exe
        .extension()
        .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    let name = format!("w1giv-watcher-{VERSION}-{size}{ext}");
    let copy = dir.join(&name);
    make_dir(dir)?;
    // (a link where the copy goes is not the copy, whatever it points to)
    let there = std::fs::symlink_metadata(&copy);
    if !there.is_ok_and(|m| m.is_file()) || sha256_hex(&copy)? != sha256_hex(exe)? {
        let half = dir.join(format!("{name}.{}", std::process::id()));
        let put = write_new(exe, &half).and_then(|()| std::fs::rename(&half, &copy));
        if let Err(e) = put {
            let _ = std::fs::remove_file(&half);
            return Err(e);
        }
    }
    // (one that still runs cannot be removed on Windows: another time)
    for f in std::fs::read_dir(dir)?.flatten() {
        let other = f.file_name().to_string_lossy().into_owned();
        if other != name && other.starts_with("w1giv-watcher-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
    Ok(copy)
}

/// The copy of the program the watch runs from, in the app's folder: named for the version and size, so one that an
/// older watch still runs from is left alone. When that folder will not take it (tried for a few seconds, as a virus
/// scanner may hold a new file) a second folder is used, and only then the program itself. It waits: not for a runtime.
pub fn watcher_copy(exe: &Path, home: &Path) -> PathBuf {
    watcher_copy_to(exe, home, &second_place(), Duration::from_secs(3))
}

pub fn watcher_copy_to(exe: &Path, home: &Path, second: &Path, limit: Duration) -> PathBuf {
    for dir in [home.join("watch"), second.to_path_buf()] {
        let began = Instant::now();
        loop {
            match copy_into(exe, &dir) {
                Ok(copy) => return copy,
                Err(e) if began.elapsed() >= limit => {
                    let at = dir.display();
                    log(
                        "station",
                        &format!("no copy for the unkey watch in {at}: {e}"),
                    );
                    break;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    }
    exe.to_path_buf()
}

/// Not in this process's group, and with no window: it outlives this one.
fn quiet(c: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(c, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(c, 0x0800_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
}

/// The watch as a process, with the pipe to beat down.
pub fn spawn_watch(exe: &Path, home: &Path) -> std::io::Result<Child> {
    spawn_from(&watcher_copy(exe, home), exe, home).or_else(|_| spawn_from(exe, exe, home))
}

/// The watch run from `from`, for the app whose program is `exe`.
fn spawn_from(from: &Path, exe: &Path, home: &Path) -> std::io::Result<Child> {
    let image = exe.file_name().unwrap_or_default().to_string_lossy();
    let pid = std::process::id().to_string();
    let mut c = Command::new(from);
    c.arg("unkey-watch")
        .arg(home)
        .args([pid.as_str(), &image])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    quiet(&mut c);
    c.spawn().inspect_err(|e| {
        let at = from.display();
        log(
            "station",
            &format!("the unkey watch did not start from {at}: {e}"),
        );
    })
}

/// The app's end of the pipe to its watch.
#[derive(Default)]
pub struct Beat {
    pipe: Mutex<Option<ChildStdin>>,
    long: AtomicBool,
    /// A copy of the program made and checked before the watch was wanted.
    ready: Mutex<Option<PathBuf>>,
}

impl Beat {
    fn pipe(&self) -> std::sync::MutexGuard<'_, Option<ChildStdin>> {
        self.pipe.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Beat down this pipe from now on.
    pub fn attach(&self, pipe: Option<ChildStdin>) {
        *self.pipe() = pipe;
    }

    fn take_ready(&self) -> Option<PathBuf> {
        self.ready.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn send(&self, byte: &[u8]) {
        if let Some(p) = self.pipe().as_mut() {
            let _ = p.write_all(byte);
        }
    }

    /// Run a step that may hold the app up (not for while the radio transmits): no beats until it is over.
    pub fn long_step<T>(&self, run: impl FnOnce() -> T) -> T {
        self.long.store(true, Ordering::SeqCst);
        self.send(b"L");
        let r = run();
        self.long.store(false, Ordering::SeqCst);
        self.send(b".");
        r
    }

    fn tick(&self) {
        let mut pipe = self.pipe();
        // (looked at with the pipe held, so that no beat follows the 'L')
        if !self.long.load(Ordering::SeqCst)
            && let Some(p) = pipe.as_mut()
        {
            let _ = p.write_all(b".");
        }
    }
}

/// Make the watch's copy ahead of when it is needed, off the runtime, and keep it in `beat`.
pub fn prepare(beat: Arc<Beat>, exe: PathBuf, home: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || {
        let copy = watcher_copy(&exe, &home);
        if copy != exe {
            *beat.ready.lock().unwrap_or_else(|e| e.into_inner()) = Some(copy);
        }
    })
}

/// Start the watch and beat to it for as long as this runs. `alive` says whether what matters in the app still runs.
/// With a copy already prepared it runs from that. Else from the program itself at once, so that it is there as soon
/// as the guard is, and from the copy as soon as that is made and checked (off the runtime: the beats go on). One that goes while the app runs is started again, with
/// a longer pause each time it ends at once. A task on the app's own runtime: what stops that stops the beat.
pub async fn keep_watch(exe: PathBuf, home: PathBuf, alive: impl Fn() -> bool, beat: Arc<Beat>) {
    let mut child: Option<Child> = None;
    let mut copying: Option<tokio::task::JoinHandle<Option<Child>>> = None;
    let mut started = Instant::now();
    let mut next = BEAT;
    let mut due: Option<Instant> = None;
    loop {
        if copying.as_ref().is_some_and(|c| c.is_finished())
            && let Some(done) = copying.take()
            && let Ok(Some(mut copy)) = done.await
        {
            let running = |c: &mut Child| matches!(c.try_wait(), Ok(None));
            if child.as_mut().is_some_and(running)
                && let Some(mut own) = child.take()
            {
                // (killed before its pipe is let go: it must not take that for the app's end)
                let _ = own.kill();
                let _ = own.wait();
                beat.attach(copy.stdin.take());
                child = Some(copy);
                started = Instant::now();
            } else {
                let _ = copy.kill();
                let _ = copy.wait();
            }
        }
        if child
            .as_mut()
            .is_some_and(|c| !matches!(c.try_wait(), Ok(None)))
        {
            child = None;
            if started.elapsed() >= Duration::from_secs(10) {
                next = BEAT;
            }
            let s = next.as_secs();
            log(
                "watch",
                &format!("the unkey watch ended: starting it again in {s} s"),
            );
            due = Some(Instant::now() + next);
            next = (next * 2).min(Duration::from_secs(30));
        }
        // (a copy made before the first start is used as it is; a later start checks again)
        if child.is_none()
            && let Some(copy) = beat.take_ready()
            && let Ok(mut c) = spawn_from(&copy, &exe, &home)
        {
            beat.attach(c.stdin.take());
            (child, started) = (Some(c), Instant::now());
        }
        if child.is_none() && due.is_none_or(|d| Instant::now() >= d) {
            started = Instant::now();
            match spawn_from(&exe, &exe, &home) {
                Ok(mut c) => {
                    beat.attach(c.stdin.take());
                    child = Some(c);
                    due = None;
                    if copying.is_none() {
                        let (e, h, b) = (exe.clone(), home.clone(), beat.clone());
                        copying = Some(tokio::task::spawn_blocking(move || {
                            let copy = watcher_copy(&e, &h);
                            // (starting a new file can take seconds: a virus scanner looks first)
                            (copy != e)
                                .then(|| b.long_step(|| spawn_from(&copy, &e, &h).ok()))
                                .flatten()
                        }));
                    }
                }
                Err(_) => {
                    due = Some(Instant::now() + next);
                    next = (next * 2).min(Duration::from_secs(30));
                }
            }
        }
        if alive() {
            beat.tick();
        }
        tokio::time::sleep(BEAT).await;
    }
}
