//! A long-lived helper process spoken to in JSON lines (`{id, cmd, args}` out, `{id, ok, result|error}` back): the Linux
//! AT-SPI helper (station/linux/atspi.py). Restarted when it dies. A call that gets no answer in time fails and the
//! helper is stopped (it is single-threaded: a stuck call would hold every later one, Halt included); the next call
//! starts a fresh one.
use crate::LockExt;
use crate::log::log;
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Running {
    generation: u64,
    stdin: AsyncMutex<ChildStdin>,
    waiting: Waiting,
    kill: Mutex<Option<oneshot::Sender<()>>>,
}

pub struct LineHost {
    label: String,
    cmd: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    cur: Arc<Mutex<Option<Arc<Running>>>>,
    seq: AtomicU64,
    generation: AtomicU64,
    closed: Arc<AtomicBool>,
}

impl LineHost {
    pub fn new(label: &str, cmd: &str, args: &[&str], env: &[(&str, &str)]) -> LineHost {
        LineHost {
            label: label.into(),
            cmd: cmd.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: env
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            cur: Arc::new(Mutex::new(None)),
            seq: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn start(&self) -> Result<Arc<Running>> {
        let mut c = Command::new(&self.cmd);
        c.args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &self.env {
            c.env(k, v);
        }
        #[cfg(windows)]
        c.creation_flags(0x0800_0000);
        let mut child: Child = c.spawn().map_err(|e| {
            log(&self.label, &format!("could not start: {e}"));
            anyhow!("{}: could not start: {e}", self.label)
        })?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let waiting: Waiting = Arc::new(Mutex::new(HashMap::new()));
        let (ktx, krx) = oneshot::channel::<()>();
        let run = Arc::new(Running {
            generation,
            stdin: AsyncMutex::new(child.stdin.take().unwrap()),
            waiting: waiting.clone(),
            kill: Mutex::new(Some(ktx)),
        });
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let w = waiting.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(m) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let Some(id) = m.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let Some(tx) = w.locked().remove(&id) else {
                    continue;
                };
                let _ = tx.send(if m.get("ok").and_then(Value::as_bool) == Some(true) {
                    Ok(m.get("result").cloned().unwrap_or(Value::Null))
                } else {
                    Err(m
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("failed")
                        .to_string())
                });
            }
        });
        let label = self.label.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let t = line.trim();
                if !t.is_empty() {
                    log(&label, &t.chars().take(300).collect::<String>());
                }
            }
        });
        let (label, cur, closed, run2) = (
            self.label.clone(),
            self.cur.clone(),
            self.closed.clone(),
            run.clone(),
        );
        tokio::spawn(async move {
            let code = tokio::select! {
                st = child.wait() => st.ok().and_then(|s| s.code()),
                _ = krx => { let _ = child.kill().await; let _ = child.wait().await; None }
            };
            {
                let mut g = cur.locked();
                if g.as_ref().is_some_and(|r| r.generation == run2.generation) {
                    *g = None;
                }
            }
            let pending: Vec<_> = waiting.locked().drain().collect();
            for (_, tx) in pending {
                let _ = tx.send(Err(format!(
                    "{label} stopped ({})",
                    code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
                )));
            }
            if !closed.load(Ordering::SeqCst) {
                log(
                    &label,
                    &format!(
                        "helper exited with {}; it starts again on the next call",
                        code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
                    ),
                );
            }
        });
        Ok(run)
    }

    pub async fn call(&self, cmd: &str, args: Value, timeout_ms: u64) -> Result<Value> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(anyhow!("closed"));
        }
        let run = {
            let existing = self.cur.locked().clone();
            match existing {
                Some(r) => r,
                None => {
                    let r = self.start()?;
                    *self.cur.locked() = Some(r.clone());
                    r
                }
            }
        };
        let id = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        run.waiting.locked().insert(id, tx);
        let line = format!("{}\n", json!({ "id": id, "cmd": cmd, "args": args }));
        {
            let mut stdin = run.stdin.lock().await;
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                run.waiting.locked().remove(&id);
                return Err(anyhow!("{} stopped", self.label));
            }
        }
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(anyhow!("{e}")),
            Ok(Err(_)) => Err(anyhow!("{} stopped", self.label)),
            Err(_) => {
                run.waiting.locked().remove(&id);
                let msg = anyhow!("{}: {} got no answer in {} ms", self.label, cmd, timeout_ms);
                let mut g = self.cur.locked();
                if g.as_ref().is_some_and(|r| r.generation == run.generation) {
                    log(
                        &self.label,
                        &format!("{cmd} got no answer: starting the helper again"),
                    );
                    *g = None;
                    if let Some(k) = run.kill.locked().take() {
                        let _ = k.send(());
                    }
                }
                Err(msg)
            }
        }
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(r) = self.cur.locked().take()
            && let Some(k) = r.kill.locked().take()
        {
            let _ = k.send(());
        }
    }
}
