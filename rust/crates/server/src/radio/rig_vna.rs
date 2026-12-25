//! The NanoVNA, driven from the server (`src/features/vna/device.ts`): the station app long-polls for jobs of shell
//! commands, runs them on the analyzer's USB port and posts the text back.

use super::rig_lease::lk;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use w1giv_core::jsutil::{self, number_to_string as ns};
use w1giv_core::log::iso_from_ms;
use w1giv_core::vna::cal::{self, Scan};

/// Bits of the `scan` command's output mask.
const OUT_FREQ: u32 = 0x01;
const OUT_S11: u32 = 0x02;
const NO_CAL: u32 = 0x08;
const NO_EDELAY: u32 = 0x10;
const RESCANS: usize = 2;

#[derive(Debug, Clone)]
pub struct AgentCmd {
    pub cmd: String,
    pub timeout_ms: u64,
}

struct Pending {
    id: u64,
    commands: Vec<AgentCmd>,
    answer: Sender<Result<Vec<String>, String>>,
}

#[derive(Default)]
struct A {
    seen: Option<i64>,
    present: bool,
    port: Option<String>,
    error: Option<String>,
    host: String,
    queue: VecDeque<Pending>,
    inflight: HashMap<u64, Pending>,
    /// Bumped by each poll: the older one gives up.
    poller: u64,
    next: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub version: String,
    pub board: String,
    pub max_points: f64,
    at: i64,
    pub port: Option<String>,
}

#[derive(Default)]
pub struct Device {
    a: Mutex<A>,
    cv: Condvar,
    info: Mutex<Option<Info>>,
    bad: Mutex<(u64, Option<Value>)>,
}

/// A command's output lines without the echo and the prompt.
fn clean(text: &str, cmd: &str) -> String {
    let text = text.replace('\r', "");
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(jsutil::trim)
        .filter(|l| !l.is_empty() && *l != "ch>")
        .collect();
    if lines.first() == Some(&cmd) {
        lines.remove(0);
    }
    lines.join("\n")
}

impl Device {
    /// The helper's long poll: its report in, a job out (None after `wait`).
    pub fn poll(
        &self,
        report: &Map<String, Value>,
        wait: Duration,
        stopping: impl Fn() -> bool,
    ) -> Value {
        let cut = |k: &str, n: usize| {
            report
                .get(k)
                .and_then(Value::as_str)
                .map(|s| jsutil::slice16(s, 0, n))
        };
        let mut a = lk(&self.a);
        a.seen = Some(super::real_ms());
        a.present = report.get("present") == Some(&Value::Bool(true));
        a.port = cut("port", 20);
        a.error = cut("error", 300).filter(|e| !e.is_empty());
        a.host = cut("host", 60).unwrap_or_default();
        if !a.present {
            let why = a
                .error
                .clone()
                .unwrap_or_else(|| "the NanoVNA was unplugged".into());
            for j in a.queue.drain(..) {
                let _ = j.answer.send(Err(why.clone()));
            }
        }
        a.poller += 1;
        let me = a.poller;
        self.cv.notify_all();
        let end = Instant::now() + wait;
        loop {
            if a.poller != me || stopping() {
                return Value::Null;
            }
            if let Some(j) = a.queue.pop_front() {
                let commands: Vec<Value> = j
                    .commands
                    .iter()
                    .map(|c| json!({ "cmd": c.cmd, "timeoutMs": c.timeout_ms }))
                    .collect();
                let job = json!({ "id": j.id, "commands": commands });
                a.inflight.insert(j.id, j);
                return job;
            }
            let Some(left) = end
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return Value::Null;
            };
            a = self
                .cv
                .wait_timeout(a, left.min(Duration::from_millis(200)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The helper's answer to a job.
    pub fn result(&self, id: f64, outputs: Option<&Value>, error: Option<&Value>) -> bool {
        let mut a = lk(&self.a);
        a.seen = Some(super::real_ms());
        if !(id.fract() == 0.0 && id >= 0.0) {
            return false;
        }
        let Some(j) = a.inflight.remove(&(id as u64)) else {
            return false;
        };
        drop(a);
        let out = match (
            error.and_then(Value::as_str).filter(|e| !e.is_empty()),
            outputs.and_then(Value::as_array),
        ) {
            (Some(e), _) => Err(jsutil::slice16(e, 0, 300)),
            (None, Some(o)) if o.len() == j.commands.len() => Ok(o
                .iter()
                .zip(&j.commands)
                .map(|(o, c)| {
                    let t = match o {
                        Value::Null => String::new(),
                        Value::String(s) => s.clone(),
                        v => w1giv_core::rigs::stringify(v),
                    };
                    clean(&t, &c.cmd)
                })
                .collect()),
            _ => Err("the NanoVNA helper sent back a broken answer".into()),
        };
        let _ = j.answer.send(out);
        true
    }

    fn online(a: &A) -> bool {
        a.seen.is_some_and(|s| super::real_ms() - s < 45_000)
    }

    /// Run shell commands on the NanoVNA: each command's output.
    pub fn run(&self, commands: Vec<AgentCmd>) -> Result<Vec<String>, String> {
        let (tx, rx) = channel();
        let limit: u64 = commands.iter().map(|c| c.timeout_ms).sum::<u64>() + 30_000;
        let id = {
            let mut a = lk(&self.a);
            if !Self::online(&a) {
                return Err("the NanoVNA helper on the shack PC is not running".into());
            }
            if !a.present {
                return Err(a.error.clone().unwrap_or_else(|| "no NanoVNA on the shack PC: plug it in and switch it on (it only shows on USB while its screen is lit)".into()));
            }
            a.next += 1;
            let id = a.next;
            a.queue.push_back(Pending {
                id,
                commands,
                answer: tx,
            });
            self.cv.notify_all();
            id
        };
        rx.recv_timeout(Duration::from_millis(limit))
            .unwrap_or_else(|_| {
                let mut a = lk(&self.a);
                a.queue.retain(|j| j.id != id);
                a.inflight.remove(&id);
                Err("the NanoVNA helper did not answer in time".into())
            })
    }

    pub fn agent_json(&self) -> Value {
        let a = lk(&self.a);
        json!({
            "online": Self::online(&a), "present": a.present, "port": a.port, "error": a.error, "host": a.host,
            "lastSeen": a.seen.map(iso_from_ms),
        })
    }

    pub fn info(&self) -> Option<Info> {
        lk(&self.info).clone()
    }

    pub fn info_json(&self) -> Value {
        let bad = lk(&self.bad);
        self.info().map_or(Value::Null, |i| {
            json!({ "board": i.board, "firmware": i.version, "maxPoints": i.max_points, "rescans": bad.0, "lastBad": bad.1 })
        })
    }

    /// Firmware version and the most points one `scan` may ask for.
    fn ensure_info(&self) -> Result<Info, String> {
        let port = lk(&self.a).port.clone();
        if let Some(i) = self
            .info()
            .filter(|i| i.port == port && super::real_ms() - i.at < 600_000)
        {
            return Ok(i);
        }
        let cmd = |c: &str| AgentCmd {
            cmd: c.into(),
            timeout_ms: 5000,
        };
        let out = self.run(vec![cmd("version"), cmd("info")])?;
        let version = out
            .first()
            .and_then(|v| v.split('\n').next())
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let info = out.get(1).cloned().unwrap_or_default();
        let board = info
            .split('\n')
            .find(|l| l.to_ascii_lowercase().starts_with("board"))
            .map(|l| jsutil::trim(&l.split(':').skip(1).collect::<Vec<_>>().join(":")).to_string())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "NanoVNA".into());
        let max_points = number_after(&info, "p:", true).unwrap_or(101.0).max(1.0);
        let i = Info {
            version,
            board,
            max_points,
            at: super::real_ms(),
            port: lk(&self.a).port.clone(),
        };
        *lk(&self.info) = Some(i.clone());
        Ok(i)
    }

    /// One S11 sweep, `reads` times over (one job), 3 or more reads combined by median, 2 by the mean.
    pub fn scan(
        &self,
        start: f64,
        stop: f64,
        points: f64,
        raw: bool,
        reads: usize,
    ) -> Result<Scan, String> {
        let info = self.ensure_info()?;
        let reads = reads.max(1);
        let mask = OUT_FREQ | OUT_S11 | if raw { NO_CAL | NO_EDELAY } else { 0 };
        let grid = |i: f64| start + ((stop - start) * i) / (points - 1.0).max(1.0);
        let n_chunks = (points / info.max_points).ceil() as usize;
        let edges: Vec<f64> = (0..=n_chunks)
            .map(|k| jsutil::round((points * k as f64) / n_chunks as f64))
            .collect();
        let chunks: Vec<(f64, f64, f64)> = edges
            .windows(2)
            .map(|e| {
                (
                    jsutil::round(grid(e[0])),
                    jsutil::round(grid(e[1] - 1.0)),
                    e[1] - e[0],
                )
            })
            .collect();
        let commands: Vec<AgentCmd> = (0..reads)
            .flat_map(|_| chunks.iter())
            .map(|c| AgentCmd {
                cmd: format!("scan {} {} {} {mask}", ns(c.0), ns(c.1), ns(c.2)),
                timeout_ms: 20_000 + 150 * c.2 as u64,
            })
            .collect();
        let outs = self.run(commands.clone())?;
        let mut all = vec![];
        for r in 0..reads {
            let mut s = Scan {
                f: vec![],
                re: vec![],
                im: vec![],
            };
            for (k, c) in chunks.iter().enumerate() {
                let at = r * chunks.len() + k;
                let mut text = outs.get(at).cloned().unwrap_or_default();
                let mut rows = rows_of(&text, *c);
                let mut tries = 0;
                // a chunk now and then comes back short or garbled over the USB serial link: ask again
                while rows.len() as f64 != c.2
                    && number_after(&text, "exceeds range", false).is_none()
                    && !text.to_lowercase().contains("exceeds range")
                    && tries < RESCANS
                {
                    {
                        let mut bad = lk(&self.bad);
                        bad.0 += 1;
                        bad.1 = Some(
                            json!({ "at": iso_from_ms(super::real_ms()), "cmd": commands[at].cmd, "rows": rows.len(), "expected": c.2, "text": jsutil::slice16(&text, 0, 4000) }),
                        );
                    }
                    text = self
                        .run(vec![commands[at].clone()])?
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                    rows = rows_of(&text, *c);
                    tries += 1;
                }
                if rows.len() as f64 != c.2 {
                    if let Some(m) = number_after(&text, "exceeds range", false)
                        .filter(|m| *m >= 2.0 && *m < info.max_points)
                    {
                        if let Some(i) = lk(&self.info).as_mut() {
                            i.max_points = m;
                        }
                        return self.scan(start, stop, points, raw, reads);
                    }
                    let head = text.split('\n').take(2).collect::<Vec<_>>().join(" | ");
                    return Err(format!(
                        "scan returned {} of {} points: {}",
                        rows.len(),
                        ns(c.2),
                        if head.is_empty() { "no output" } else { &head }
                    ));
                }
                for p in rows {
                    s.f.push(p[0]);
                    s.re.push(p[1]);
                    s.im.push(p[2]);
                }
            }
            all.push(s);
        }
        Ok(cal::combine(&all))
    }
}

/// The number after `key` (any case), with spaces between.
fn number_after(text: &str, key: &str, word_start: bool) -> Option<f64> {
    let low = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = low[from..].find(key) {
        let start = from + at;
        from = start + key.len();
        if word_start
            && low[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let rest = low[from..].trim_start_matches(w1giv_core::rigs::is_space);
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
    }
    None
}

/// A row is exactly "frequency re im", at the frequency the chunk asked for.
fn rows_of(text: &str, (f0, f1, n): (f64, f64, f64)) -> Vec<[f64; 3]> {
    let half = if n > 1.0 {
        (f1 - f0) / (n - 1.0) / 2.0
    } else {
        1.0
    };
    let rows: Vec<[f64; 3]> = text
        .split('\n')
        .map(jsutil::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let p: Vec<f64> = l
                .split(w1giv_core::rigs::is_space)
                .filter(|x| !x.is_empty())
                .map(jsutil::number)
                .collect();
            (p.len() == 3 && p.iter().all(|x| x.is_finite())).then(|| [p[0], p[1], p[2]])
        })
        .collect();
    if rows.len() as f64 != n {
        return rows;
    }
    // with the count right, a row off its frequency is dropped, so the chunk reads short and is asked for again
    rows.into_iter()
        .enumerate()
        .filter(|(i, p)| {
            (p[0]
                - (f0
                    + if n > 1.0 {
                        ((f1 - f0) * *i as f64) / (n - 1.0)
                    } else {
                        0.0
                    }))
            .abs()
                <= half.max(2.0)
        })
        .map(|x| x.1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_and_rows() {
        assert_eq!(clean("scan 1\r\n1 0 0\r\nch>\r\n", "scan 1"), "1 0 0");
        assert_eq!(
            number_after("Build [p:401, IF:12k]", "p:", true),
            Some(401.0)
        );
        assert_eq!(
            rows_of("100 0.5 0\n200 0.5 0", (100.0, 200.0, 2.0)).len(),
            2
        );
        assert_eq!(
            rows_of("100 0.5 0\n900 0.5 0", (100.0, 200.0, 2.0)).len(),
            1
        );
    }
}
