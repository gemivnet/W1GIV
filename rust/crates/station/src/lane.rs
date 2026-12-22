//! One lane = one worker thread that runs the blocking calls of one kind in order (on Windows each thread has COM
//! started on it): ui (volume, presses), halt, watch (devices, processes, closing WSJT-X), noise, play, vna, civ. So a
//! slow device query never holds up an Enable Tx press.
//!
//! The PowerShell host this replaces was killed and started again when a call got no answer, so nothing late ever
//! happened. A thread cannot be killed, so the same guarantee is made by checking: when a call gets no answer in time
//! the lane is let go (its thread ends when the stuck call returns) and its "epoch" moves on. Every job checks at the
//! start, and again right before its side effect (`Ticket::check`: an Invoke, SetValue, waveOutWrite, PostMessage,
//! process kill), that its caller still waits and the helper was not restarted, and does nothing otherwise. Jobs queued
//! behind a timed-out one are dropped (the host's pending calls were rejected). A lane made `always` (Halt Tx: a late
//! Halt is harmless) skips the checks and always runs.
use anyhow::{Result, anyhow};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// What a job asks right before it does something that cannot be undone.
pub struct Ticket {
    alive: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    mine: u64,
    always: bool,
}

impl Ticket {
    /// True while the caller still waits for the answer and the lane was not restarted.
    pub fn ok(&self) -> bool {
        self.always
            || (self.alive.load(Ordering::SeqCst) && self.epoch.load(Ordering::SeqCst) == self.mine)
    }

    /// `Err` when the job is late: the caller gave up, so the action must not happen.
    pub fn check(&self) -> Result<()> {
        if self.ok() {
            Ok(())
        } else {
            Err(anyhow!("too late: the caller gave up, so nothing was done"))
        }
    }
}

struct Queued {
    alive: Arc<AtomicBool>,
    run: Box<dyn FnOnce(&Ticket) + Send>,
}

/// Marks the call dead when its future is dropped or finished.
struct AliveGuard(Arc<AtomicBool>);
impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct Lane {
    label: String,
    always: bool,
    closed: AtomicBool,
    epoch: Arc<AtomicU64>,
    tx: Mutex<Option<(Sender<Queued>, u64)>>,
}

impl Lane {
    pub fn new(name: &str) -> Lane {
        Lane {
            label: format!("host:{name}"),
            always: false,
            closed: AtomicBool::new(false),
            epoch: Arc::new(AtomicU64::new(0)),
            tx: Mutex::new(None),
        }
    }

    /// A lane whose jobs always run, late or not (Halt Tx).
    pub fn always(name: &str) -> Lane {
        Lane {
            always: true,
            ..Lane::new(name)
        }
    }

    fn sender(&self) -> Result<(Sender<Queued>, u64)> {
        let mut g = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        // asked under the lock close() takes after setting the flag, so no call starts a thread after a close
        if self.closed.load(Ordering::SeqCst) {
            return Err(anyhow!("closed"));
        }
        if let Some((t, e)) = g.as_ref() {
            return Ok((t.clone(), *e));
        }
        let mine = self.epoch.load(Ordering::SeqCst);
        let (tx, rx) = channel::<Queued>();
        let (epoch, always) = (self.epoch.clone(), self.always);
        std::thread::Builder::new()
            .name(self.label.clone())
            .spawn(move || {
                #[cfg(windows)]
                // SAFETY: COM is started once on this thread and ended when it ends.
                let com = unsafe {
                    windows::Win32::System::Com::CoInitializeEx(
                        None,
                        windows::Win32::System::Com::COINIT_MULTITHREADED,
                    )
                }
                .is_ok();
                while let Ok(job) = rx.recv() {
                    let t = Ticket {
                        alive: job.alive,
                        epoch: epoch.clone(),
                        mine,
                        always,
                    };
                    (job.run)(&t);
                }
                #[cfg(windows)]
                if com {
                    // SAFETY: matches the CoInitializeEx above.
                    unsafe { windows::Win32::System::Com::CoUninitialize() };
                }
            })
            .expect("lane thread");
        *g = Some((tx.clone(), mine));
        Ok((tx, mine))
    }

    /// Run `f` on the lane's thread; an error when it gets no answer in `timeout_ms`, and then `f` never does its
    /// action (it asks its ticket before each one).
    pub async fn call<T: Send + 'static>(
        &self,
        cmd: &str,
        timeout_ms: u64,
        f: impl FnOnce(&Ticket) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(anyhow!("closed"));
        }
        let (rtx, rrx) = oneshot::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let _guard = AliveGuard(alive.clone());
        let run: Box<dyn FnOnce(&Ticket) + Send> = Box::new(move |t: &Ticket| {
            let r = if t.ok() {
                f(t)
            } else {
                Err(anyhow!(
                    "dropped: the helper was restarted or the caller gave up"
                ))
            };
            let _ = rtx.send(r);
        });
        // a thread that panicked has dropped its end of the channel: let it go and try once on a fresh one
        let (sender, mine) = self.sender()?;
        let mut queued = Queued { alive, run };
        let mut sent_on = mine;
        if let Err(back) = sender.send(queued) {
            self.reset(mine);
            queued = back.0;
            let (sender, mine) = self.sender()?;
            sent_on = mine;
            if sender.send(queued).is_err() {
                self.reset(mine);
                return Err(anyhow!("{} stopped", self.label));
            }
        }
        let mine = sent_on;
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rrx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(anyhow!("{} dropped the call", self.label)),
            Err(_) => {
                // the guard marks this call dead as we leave; the lane moves on to a new thread, and everything still
                // queued behind the stuck call is dropped
                self.reset(mine);
                crate::log::log(
                    &self.label,
                    &format!("{cmd} got no answer: starting the helper again"),
                );
                Err(anyhow!(
                    "{}: {} got no answer in {} ms",
                    self.label,
                    cmd,
                    timeout_ms
                ))
            }
        }
    }

    /// Let go of the thread of generation `mine` (if it is still the current one).
    fn reset(&self, mine: u64) {
        let mut g = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|(_, e)| *e == mine) {
            *g = None;
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The app stops: nothing queued runs any more.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let mut g = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        if g.take().is_some() {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
    }
}
