//! One job per radio (the lease), one command sequence per radio at a time (in the order asked), and the halt count a
//! keying command is checked against.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A lock that a panic elsewhere does not break: the radio must stay reachable.
pub fn lk<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A first come, first served lock (the promise chains of the TypeScript).
#[derive(Default)]
pub struct Fifo {
    turn: Mutex<(u64, u64)>,
    cv: Condvar,
}

pub struct Turn<'a>(&'a Fifo);

impl Fifo {
    pub fn lock(&self) -> Turn<'_> {
        let mut t = lk(&self.turn);
        let mine = t.0;
        t.0 += 1;
        while t.1 != mine {
            t = self.cv.wait(t).unwrap_or_else(|e| e.into_inner());
        }
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lk(&self.0.turn).1 += 1;
        self.0.cv.notify_all();
    }
}

/// The halt count. A keying command is written under its lock, so none is written after a halt has returned.
#[derive(Default)]
pub struct Gate(Mutex<u64>);

impl Gate {
    pub fn seen(&self) -> u64 {
        *lk(&self.0)
    }

    pub fn halt(&self) {
        *lk(&self.0) += 1;
    }

    /// Change a job's stop flag under the lock, so no keying command of that job is half way out when it returns.
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        let _g = lk(&self.0);
        f()
    }

    /// Run `f` if nothing was halted since `seen` and `allowed` still holds.
    pub fn pass<R>(
        &self,
        seen: u64,
        allowed: impl Fn() -> bool,
        f: impl FnOnce() -> R,
    ) -> Option<R> {
        let g = lk(&self.0);
        (*g == seen && allowed()).then(f)
    }
}

/// Jobs that move the dial; the tuner and a manual tune stay on the band.
pub const DIAL_JOBS: [&str; 5] = [
    "the scanner",
    "the noise scan",
    "the Doppler tracker",
    "a memory write",
    "a memory read",
];

#[derive(Default)]
struct Held {
    holders: HashMap<i64, (String, u64)>,
    /// When a dial job last let go, ms.
    freed: HashMap<i64, i64>,
    next: u64,
}

#[derive(Default, Clone)]
pub struct Leases(Arc<Mutex<Held>>);

/// The rig until this is dropped.
pub struct Lease {
    held: Leases,
    rig: i64,
    token: u64,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Leases {
    /// `acquireRig`: Err with the holder's name when it is taken.
    pub fn acquire(
        &self,
        rig: i64,
        owner: &str,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Lease, String> {
        let mut h = lk(&self.0);
        if let Some((who, _)) = h.holders.get(&rig) {
            return Err(who.clone());
        }
        h.next += 1;
        let token = h.next;
        h.holders.insert(rig, (owner.to_string(), token));
        Ok(Lease {
            held: self.clone(),
            rig,
            token,
            now,
        })
    }

    pub fn holder(&self, rig: i64) -> Option<String> {
        lk(&self.0).holders.get(&rig).map(|h| h.0.clone())
    }

    /// When a job that moves the dial last let go of the rig, ms.
    pub fn freed_at(&self, rig: i64) -> Option<i64> {
        lk(&self.0).freed.get(&rig).copied()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let now = (self.now)();
        let mut h = lk(&self.held.0);
        if h.holders.get(&self.rig).is_none_or(|x| x.1 != self.token) {
            return;
        }
        let Some((owner, _)) = h.holders.remove(&self.rig) else {
            return;
        };
        if DIAL_JOBS.contains(&owner.as_str()) {
            h.freed.insert(self.rig, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_and_a_panic_frees_it() {
        let l = Leases::default();
        let now: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 5);
        let (l2, n2) = (l.clone(), now.clone());
        let r = std::thread::spawn(move || {
            let _held = l2.acquire(1, "the scanner", n2).ok().unwrap();
            panic!("job");
        })
        .join();
        assert!(r.is_err());
        assert_eq!((l.holder(1), l.freed_at(1)), (None, Some(5)));
        let a = l.acquire(1, "the tuner", now.clone()).ok().unwrap();
        assert_eq!(
            l.acquire(1, "x", now.clone()).err().as_deref(),
            Some("the tuner")
        );
        drop(a);
        assert!(l.holder(1).is_none());
    }

    #[test]
    fn nothing_passes_after_a_halt() {
        let g = Gate::default();
        let seen = g.seen();
        assert!(g.pass(seen, || true, || ()).is_some());
        assert!(g.pass(seen, || false, || ()).is_none());
        g.halt();
        assert!(g.pass(seen, || true, || ()).is_none());
    }
}
