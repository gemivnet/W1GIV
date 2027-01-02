//! What the WSJT-X link writes: saved messages (`recordMessage`), decodes and our transmissions (`recordRx`,
//! `recordTx`, `recordTune`, with `defer` and `writeSoon` of `src/dbsafe.ts`). Messages and decodes wait in memory and
//! go in together, about once a second ([`tick`]), and before anything reads them. While the log is busy or the disk
//! full they are kept, 20,000 of each at most, and tried again. Nothing here ever deletes a row.
//!
//! None of these waits for the log: a `record_*` call from the hub only fills memory (a transmission is also tried at
//! once). The writes are short, in chunks, so `WRITE_LOCK` is never held for long.

use super::actions::{self, Action};
use super::{Fail, R, lock, now_ms, write};
use crate::state::AppState;
use rusqlite::{Connection, params};
use std::collections::VecDeque;
use w1giv_core::digital::messages::read;
use w1giv_core::jsutil::{self, round};

/// A fresh decode to keep as a message.
#[derive(Debug, Clone)]
pub struct Message {
    pub at: f64,
    pub band: String,
    pub dial: f64,
    pub df: f64,
    pub mode: String,
    pub snr: f64,
    pub message: String,
    pub call: Option<String>,
}

/// A decode for `perf_rx`.
#[derive(Debug, Clone)]
pub struct Rx {
    pub at: f64,
    pub band: String,
    pub freq: f64,
    pub mode: String,
    pub call: String,
    pub grid: Option<String>,
    pub snr: f64,
    pub dt: f64,
}

/// One of our transmissions, for `perf_tx`.
#[derive(Debug, Clone)]
pub struct Tx {
    pub start: f64,
    pub end: f64,
    pub band: String,
    pub freq: f64,
    pub mode: String,
    pub msg: String,
    pub watts: Option<f64>,
    pub fwd: Option<f64>,
    pub swr: Option<f64>,
    pub swr_peak: Option<f64>,
    pub alc: Option<f64>,
}

/// A Tune check, for `perf_tune`; `points` is its stored JSON.
#[derive(Debug, Clone)]
pub struct Tune {
    pub at: f64,
    pub band: String,
    pub mode: String,
    pub watts: f64,
    pub points: String,
}

#[derive(Debug, Clone)]
enum Perf {
    Rx(Rx),
    Tx(Tx),
    Tune(Tune),
}

/// One waiting line; `gone` counts what has left it from the front, so a writer knows what of its copy is still there.
struct Line<T> {
    q: VecDeque<T>,
    gone: u64,
    /// When a log that could not be written was last named (ms).
    said: i64,
}

impl<T> Default for Line<T> {
    fn default() -> Self {
        Line {
            q: VecDeque::new(),
            gone: 0,
            said: 0,
        }
    }
}

impl<T> Line<T> {
    fn push(&mut self, v: T) {
        self.q.push_back(v);
        while self.q.len() > KEEP_WAITING {
            self.q.pop_front();
            self.gone += 1;
        }
    }

    /// The `n` rows that were at the front when `gone` was `gone_before` are in the log: they leave the line. What
    /// overflow pushed out while they were being written has left already.
    fn written(&mut self, n: usize, gone_before: u64) {
        let left = (n as u64).saturating_sub(self.gone - gone_before) as usize;
        let left = left.min(self.q.len());
        self.q.drain(..left);
        self.gone += left as u64;
    }
}

/// What waits.
#[derive(Default)]
pub struct Waiting {
    messages: Line<Message>,
    perf: Line<Perf>,
    actions: Line<Action>,
    /// Not before this (ms), after a write that could not be done.
    messages_after: i64,
    perf_after: i64,
    actions_after: i64,
}

/// What waits in memory at most, while the log cannot be written.
pub const KEEP_WAITING: usize = 20_000;
/// Rows written in one transaction.
const CHUNK: usize = 1000;

/// How many messages and how many performance rows wait.
pub fn waiting(app: &AppState) -> (usize, usize) {
    let w = lock(&app.digital.recorder);
    (w.messages.q.len(), w.perf.q.len())
}

/// Keep a fresh decode as a message.
pub fn record_message(app: &AppState, m: Message) {
    if m.band.is_empty() || jsutil::trim(&m.message).is_empty() {
        return;
    }
    lock(&app.digital.recorder).messages.push(m);
}

/// Keep what was pressed or done ([`actions`]).
pub fn record_action(app: &AppState, a: Action) {
    lock(&app.digital.recorder).actions.push(a);
}

/// Keep a decode.
pub fn record_rx(app: &AppState, r: Rx) {
    if r.band.is_empty() || r.call.is_empty() {
        return;
    }
    lock(&app.digital.recorder).perf.push(Perf::Rx(r));
}

/// A transmission that has ended: written now, or within the second when another program holds the log. Call from a
/// blocking thread.
pub fn record_tx(app: &AppState, t: Tx) {
    if t.band.is_empty() || t.end <= t.start {
        return;
    }
    soon(app, Perf::Tx(t));
}

pub fn record_tune(app: &AppState, t: Tune) {
    if t.band.is_empty() {
        return;
    }
    soon(app, Perf::Tune(t));
}

/// `writeSoon`.
fn soon(app: &AppState, p: Perf) {
    if !matches!(write(app, |c| insert(c, &p)), Ok(Some(()))) {
        lock(&app.digital.recorder).perf.push(p);
    }
}

fn insert(c: &Connection, p: &Perf) -> R<()> {
    match p {
        Perf::Rx(r) => {
            c.prepare_cached("INSERT OR IGNORE INTO perf_rx (at, band, freq, mode, call, grid, snr, dt) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?
                .execute(params![r.at, r.band.to_uppercase(), round(r.freq), r.mode, r.call.to_uppercase(), r.grid.as_deref().unwrap_or(""), round(r.snr), r.dt])?;
        }
        Perf::Tx(t) => {
            c.prepare_cached("INSERT OR REPLACE INTO perf_tx (start, end, band, freq, mode, msg, watts, fwd, swr, swr_peak, alc) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")?
                .execute(params![t.start, t.end, t.band.to_uppercase(), round(t.freq), t.mode, t.msg, t.watts, t.fwd, t.swr, t.swr_peak, t.alc])?;
        }
        Perf::Tune(t) => {
            c.prepare_cached("INSERT OR REPLACE INTO perf_tune (at, band, mode, watts, points) VALUES (?, ?, ?, ?, ?)")?
                .execute(params![t.at, t.band.to_uppercase(), t.mode, t.watts, t.points])?;
        }
    }
    Ok(())
}

fn insert_message(c: &Connection, m: &Message) -> R<()> {
    let msg = jsutil::trim(&m.message).to_uppercase();
    c.prepare_cached("INSERT OR IGNORE INTO digital_messages (at, band, dial, df, mode, snr, message, call, to_call) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![round(m.at), m.band.to_uppercase(), round(m.dial), round(m.df), m.mode, round(m.snr), msg, m.call.as_ref().map(|c| c.to_uppercase()), read(&msg, "").to])?;
    Ok(())
}

/// Write one kind of waiting rows, a chunk in a transaction. A row leaves memory only once its chunk is committed, so
/// it counts as waiting until then. False: the log is busy. An error: it takes nothing now, and all of them wait. A row
/// the log refuses by itself is named and goes; the others go in. The queue is not held while writing, so recording
/// never waits.
fn drain<T: Clone>(
    app: &AppState,
    line: fn(&mut Waiting) -> &mut Line<T>,
    put: fn(&Connection, &T) -> R<()>,
) -> Result<bool, Fail> {
    // nothing waits: all is committed, and there is no need to wait for another flush
    if line(&mut lock(&app.digital.recorder)).q.is_empty() {
        return Ok(true);
    }
    let _one_at_a_time = lock(&app.digital.flushing);
    loop {
        let (chunk, gone_before): (Vec<T>, u64) = {
            let mut w = lock(&app.digital.recorder);
            let l = line(&mut w);
            (l.q.iter().take(CHUNK).cloned().collect(), l.gone)
        };
        if chunk.is_empty() {
            return Ok(true);
        }
        let done = write(app, |c| {
            let mut refused = vec![];
            for x in &chunk {
                if let Err(e) = put(c, x) {
                    // the whole log, or the whole transaction: nothing of this chunk is in
                    if e.is_busy() || e.is_unwritable() || c.is_autocommit() {
                        return Err(e);
                    }
                    refused.push(e);
                }
            }
            Ok(refused)
        })?;
        let Some(refused) = done else {
            return Ok(false);
        };
        for e in refused {
            eprintln!("saving decodes: {e}");
        }
        line(&mut lock(&app.digital.recorder)).written(chunk.len(), gone_before);
    }
}

/// Flush one line, and say when to try it again if that failed.
fn flush_line<T: Clone>(
    app: &AppState,
    line: fn(&mut Waiting) -> &mut Line<T>,
    after: fn(&mut Waiting) -> &mut i64,
    put: fn(&Connection, &T) -> R<()>,
) {
    let done = drain(app, line, put);
    let mut w = lock(&app.digital.recorder);
    let now = now_ms();
    match done {
        Ok(true) => {}
        Ok(false) => *after(&mut w) = now + 1000,
        Err(e) => {
            *after(&mut w) = now + if e.is_unwritable() { 1000 } else { 30_000 };
            let l = line(&mut w);
            if now - l.said >= 60_000 {
                l.said = now;
                eprintln!("saving decodes: {e}");
            }
        }
    }
}

/// Write the waiting messages now.
pub fn flush_messages(app: &AppState) {
    flush_line(
        app,
        |w| &mut w.messages,
        |w| &mut w.messages_after,
        insert_message,
    );
}

/// Write the waiting decodes and transmissions now.
pub fn flush_perf(app: &AppState) {
    flush_line(app, |w| &mut w.perf, |w| &mut w.perf_after, insert);
}

/// Write the waiting presses and notices now.
pub fn flush_actions(app: &AppState) {
    flush_line(
        app,
        |w| &mut w.actions,
        |w| &mut w.actions_after,
        actions::insert,
    );
}

/// Everything that waits, now (a stop).
pub fn flush(app: &AppState) {
    flush_messages(app);
    flush_perf(app);
    flush_actions(app);
}

/// Whether anything still waits to be written.
pub fn any_waiting(app: &AppState) -> bool {
    let w = lock(&app.digital.recorder);
    !w.perf.q.is_empty() || !w.messages.q.is_empty() || !w.actions.q.is_empty()
}

/// The hub's once-a-second call: writes what is due.
pub fn tick(app: &AppState) {
    let (messages, perf, actions) = {
        let w = lock(&app.digital.recorder);
        let now = now_ms();
        (
            now >= w.messages_after,
            now >= w.perf_after,
            now >= w.actions_after,
        )
    };
    if messages {
        flush_messages(app);
    }
    if perf {
        flush_perf(app);
    }
    if actions {
        flush_actions(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_overflowed_during_a_write_is_not_taken_off_twice() {
        let mut l = Line::default();
        for i in 0..KEEP_WAITING {
            l.push(i);
        }
        let before = l.gone;
        // ten more while the first thousand are being written: the ten oldest of those leave the line
        for i in 0..10 {
            l.push(KEEP_WAITING + i);
        }
        l.written(1000, before);
        assert_eq!(l.q.front(), Some(&1000));
        assert_eq!(l.q.len(), KEEP_WAITING + 10 - 1000);
        assert_eq!(l.gone, 1000);
    }
}
