//! A rigctld that is not one: it listens on 127.0.0.1, records every command with its time and connection, answers in
//! the extended protocol from a little state of its own, and can be told to be slow, silent, to refuse, to cut an
//! answer off or to close.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub enum How {
    /// `RPRT code`.
    Refuse(i32),
    /// No answer at all.
    Silent,
    /// The answer comes after this long.
    Slow(u64),
    /// Half an answer, then the connection ends.
    Half,
    /// The connection ends with no answer.
    Close,
    /// No answer, and it is carried out this long after it arrived, without holding anything else up.
    Late(u64),
    /// Slow for every connection but the one that keyed (`T 1`, TUNE), and holding nobody else up.
    Others(u64),
    /// Slow only for the connection that keyed, holding nobody else up.
    Keyer(u64),
}

#[derive(Debug, Clone)]
pub struct Sent {
    pub at: Instant,
    pub conn: usize,
    pub cmd: String,
}

#[derive(Debug, Clone)]
pub struct State {
    pub freq: i64,
    pub mode: String,
    pub passband: i64,
    pub ptt: u8,
    /// How many `t` reads still say 1 after `G TUNE`.
    pub tuning: u32,
    /// `T 0` is accepted and ignored.
    pub stuck: bool,
    /// A command that starts like this puts the radio on the air, whatever else becomes of it.
    pub keys_on: Option<&'static str>,
    /// What PTT was last set to or read as, and when: Hamlib answers from that for 500 ms, whatever the radio does.
    pub said: Option<(u8, Instant)>,
    pub swr: f64,
    pub watts: f64,
    pub levels: HashMap<String, String>,
    pub funcs: HashMap<String, String>,
}

impl Default for State {
    fn default() -> State {
        State {
            freq: 14_074_000,
            mode: "USB".into(),
            passband: 2400,
            ptt: 0,
            tuning: 0,
            stuck: false,
            keys_on: None,
            said: None,
            swr: 1.2,
            watts: 10.0,
            levels: HashMap::from([
                ("RFPOWER".into(), "0.5".into()),
                ("STRENGTH".into(), "-30".into()),
            ]),
            funcs: HashMap::from([("TUNER".into(), "1".into())]),
        }
    }
}

#[derive(Default)]
struct Inner {
    state: State,
    log: Vec<Sent>,
    /// (the start of a command, what happens, how many times: 0 = every time)
    rules: Vec<(String, How, u32)>,
    conns: Vec<TcpStream>,
}

#[derive(Clone)]
pub struct FakeRig {
    pub port: u16,
    inner: Arc<(Mutex<Inner>, Condvar)>,
    /// rigctld carries out one command at a time, whichever connection it came on.
    one: Arc<Mutex<()>>,
}

impl FakeRig {
    pub fn start() -> FakeRig {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let me = FakeRig {
            port: listener.local_addr().unwrap().port(),
            inner: Default::default(),
            one: Default::default(),
        };
        let rig = me.clone();
        std::thread::spawn(move || {
            for (n, s) in listener.incoming().enumerate() {
                let Ok(s) = s else { break };
                rig.lock().conns.push(s.try_clone().unwrap());
                let (rig, here) = (rig.clone(), rig.clone());
                let shared = Arc::new(Mutex::new(Some(s)));
                let theirs = shared.clone();
                let spawned = std::thread::Builder::new().spawn(move || {
                    if let Some(s) = theirs.lock().unwrap().take() {
                        rig.serve(n, s);
                    }
                });
                // a test that allows no thread: served here, one connection at a time
                if spawned.is_err()
                    && let Some(s) = shared.lock().unwrap().take()
                {
                    here.serve(n, s);
                }
            }
        });
        me
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn serve(&self, conn: usize, s: TcpStream) {
        let mut out = s.try_clone().unwrap();
        let mut pressed = false;
        for line in BufReader::new(s).lines() {
            let Ok(line) = line else { return };
            let cmd = line.strip_prefix('+').unwrap_or(&line).to_string();
            pressed |= cmd == "G TUNE" || cmd == "T 1";
            let how = {
                let mut i = self.lock();
                i.log.push(Sent {
                    at: Instant::now(),
                    conn,
                    cmd: cmd.clone(),
                });
                self.inner.1.notify_all();
                if i.state.keys_on.is_some_and(|k| cmd.starts_with(k)) {
                    i.state.ptt = 1;
                    // a tuner that keys leaves what Hamlib remembers: the server has to wait for it to run out.
                    // For anything else the memory is taken as long gone.
                    if !cmd.starts_with("U TUNER") {
                        i.state.said = None;
                    }
                }
                let at = i
                    .rules
                    .iter()
                    .position(|(p, _, _)| cmd == *p || cmd.starts_with(&format!("{p} ")));
                at.map(|k| {
                    let how = i.rules[k].1;
                    if i.rules[k].2 == 1 {
                        i.rules.remove(k);
                    } else if i.rules[k].2 > 1 {
                        i.rules[k].2 -= 1;
                    }
                    how
                })
            };
            let answer = match how {
                Some(How::Refuse(code)) => format!("{cmd}:\nRPRT {code}\n"),
                Some(How::Silent) => continue,
                Some(How::Close) => {
                    let _ = out.shutdown(Shutdown::Both);
                    return;
                }
                Some(How::Half) => {
                    let _ = out.write_all(b"get_ptt:\nPTT: ");
                    let _ = out.shutdown(Shutdown::Both);
                    return;
                }
                Some(How::Slow(ms)) => {
                    let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
                    std::thread::sleep(Duration::from_millis(ms));
                    self.carry_out(&cmd)
                }
                Some(How::Late(ms)) => {
                    let (rig, cmd) = (self.clone(), cmd.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(ms));
                        let _one = rig.one.lock().unwrap_or_else(|e| e.into_inner());
                        rig.carry_out(&cmd);
                    });
                    continue;
                }
                Some(How::Keyer(ms)) => {
                    if pressed {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
                    self.carry_out(&cmd)
                }
                Some(How::Others(ms)) => {
                    if !pressed {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
                    self.carry_out(&cmd)
                }
                None => {
                    let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
                    self.carry_out(&cmd)
                }
            };
            if out.write_all(answer.as_bytes()).is_err() {
                return;
            }
        }
    }

    fn carry_out(&self, cmd: &str) -> String {
        let mut i = self.lock();
        let s = &mut i.state;
        let words: Vec<&str> = cmd.split(' ').collect();
        let body = match words.as_slice() {
            ["f"] => format!("get_freq:\nFrequency: {}\n", s.freq),
            ["F", f] => {
                s.freq = f.parse().unwrap_or(s.freq);
                format!("set_freq: {f}\n")
            }
            ["m"] => format!("get_mode:\nMode: {}\nPassband: {}\n", s.mode, s.passband),
            ["M", m, p] => {
                s.mode = m.to_string();
                s.passband = p.parse().ok().filter(|p| *p > 0).unwrap_or(s.passband);
                format!("set_mode: {m} {p}\n")
            }
            ["t"] => {
                let p = if let Some((p, _)) = s.said.filter(|x| x.1.elapsed().as_millis() < 500) {
                    p
                } else {
                    // only an answer from the radio is kept: one out of memory does not renew it
                    let p = if s.tuning > 0 {
                        s.tuning -= 1;
                        1
                    } else {
                        s.ptt
                    };
                    s.said = Some((p, Instant::now()));
                    p
                };
                format!("get_ptt:\nPTT: {p}\n")
            }
            ["T", p] => {
                if *p != "0" || !s.stuck {
                    s.ptt = p.parse().unwrap_or(0);
                }
                s.said = Some((p.parse().unwrap_or(0), Instant::now()));
                format!("set_ptt: {p}\n")
            }
            ["v"] => "get_vfo:\nVFO: VFOA\n".into(),
            ["s"] => "get_split_vfo:\nSplit: 0\nTX VFO: VFOA\n".into(),
            ["\\get_rptr_shift"] => format!(
                "get_rptr_shift:\nRepeater Shift: {}\n",
                s.funcs.get("SHIFT").map_or("None", String::as_str)
            ),
            ["R" | "\\set_rptr_shift", x] => {
                s.funcs.insert(
                    "SHIFT".into(),
                    if x.eq_ignore_ascii_case("none") || *x == "0" {
                        "None".into()
                    } else {
                        x.to_string()
                    },
                );
                format!("set_rptr_shift: {x}\n")
            }
            ["l", "SWR"] => format!("get_level: SWR\n{}\n", s.swr),
            ["l", "RFPOWER_METER_WATTS"] => {
                format!("get_level: RFPOWER_METER_WATTS\n{}\n", s.watts)
            }
            ["l", k] => format!(
                "get_level: {k}\n{}\n",
                s.levels.get(*k).map_or("0", String::as_str)
            ),
            ["L", k, v] => {
                s.levels.insert(k.to_string(), v.to_string());
                format!("set_level: {k} {v}\n")
            }
            ["u", k] => format!(
                "get_func: {k}\n{}\n",
                s.funcs.get(*k).map_or("0", String::as_str)
            ),
            ["U", k, v] => {
                s.funcs.insert(k.to_string(), v.to_string());
                format!("set_func: {k} {v}\n")
            }
            ["G", "TUNE"] => {
                s.tuning = 2;
                "vfo_op: TUNE\n".into()
            }
            _ => format!("{cmd}:\n"),
        };
        format!("{body}RPRT 0\n")
    }

    pub fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.lock().state);
    }

    pub fn state(&self) -> State {
        self.lock().state.clone()
    }

    /// `times` 0: every time.
    pub fn rule(&self, start: &str, how: How, times: u32) {
        self.lock().rules.push((start.into(), how, times));
    }

    /// The radio as at the start, the log empty.
    pub fn reset(&self) {
        let mut i = self.lock();
        i.state = State::default();
        i.rules.clear();
        i.log.clear();
    }

    pub fn log(&self) -> Vec<Sent> {
        self.lock().log.clone()
    }

    pub fn commands(&self) -> Vec<String> {
        self.lock().log.iter().map(|s| s.cmd.clone()).collect()
    }

    pub fn count(&self, cmd: &str) -> usize {
        self.lock().log.iter().filter(|s| s.cmd == cmd).count()
    }

    /// Wait until the log satisfies `f`; panics with the log after a long time.
    pub fn until(&self, what: &str, f: impl Fn(&[Sent]) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        let mut i = self.lock();
        while !f(&i.log) {
            assert!(
                Instant::now() < end,
                "never {what}: {:?}",
                i.log.iter().map(|s| &s.cmd).collect::<Vec<_>>()
            );
            i = self
                .inner
                .1
                .wait_timeout(i, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    pub fn until_sent(&self, cmd: &str) {
        self.until(&format!("sent {cmd}"), |l| l.iter().any(|s| s.cmd == cmd));
    }
}
