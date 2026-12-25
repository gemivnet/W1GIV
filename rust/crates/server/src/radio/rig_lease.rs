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

/// Where a rigctld is: two rig entries with one address are one radio.
pub type Address = (String, u32);

/// One rigctld under two spellings of this computer is one rigctld. No name is looked up: a stop path asks this.
pub(crate) fn same_address(a: &Address, b: &Address) -> bool {
    a.1 == b.1 && plain_host(&a.0) == plain_host(&b.0)
}

/// A host as [`same_address`] compares it.
pub(crate) fn plain_host(h: &str) -> String {
    let h = h.trim_matches(['[', ']']).to_ascii_lowercase();
    match h.as_str() {
        "localhost" | "::1" => "127.0.0.1".into(),
        _ => h,
    }
}

#[derive(Default)]
struct Held {
    holders: HashMap<i64, (String, u64, Option<Address>)>,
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

impl Held {
    fn who(&self, rig: i64, at: Option<&Address>) -> Option<String> {
        self.holders
            .get(&rig)
            .or_else(|| {
                at.and_then(|at| {
                    self.holders
                        .values()
                        .find(|h| h.2.as_ref().is_some_and(|x| same_address(x, at)))
                })
            })
            .map(|h| h.0.clone())
    }
}

impl Leases {
    /// `acquireRig`: Err with the holder's name when it is taken, by this rig or by another entry at the same address.
    pub fn acquire(
        &self,
        rig: i64,
        at: Option<Address>,
        owner: &str,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Lease, String> {
        let mut h = lk(&self.0);
        if let Some(who) = h.who(rig, at.as_ref()) {
            return Err(who);
        }
        h.next += 1;
        let token = h.next;
        h.holders.insert(rig, (owner.to_string(), token, at));
        Ok(Lease {
            held: self.clone(),
            rig,
            token,
            now,
        })
    }

    pub fn holder(&self, rig: i64, at: Option<&Address>) -> Option<String> {
        lk(&self.0).who(rig, at)
    }

    /// Whether this one has any rig.
    pub fn held_by(&self, who: &str) -> bool {
        lk(&self.0).holders.values().any(|h| h.0 == who)
    }

    /// Who holds any rig now.
    pub fn holders(&self) -> Vec<String> {
        lk(&self.0).holders.values().map(|h| h.0.clone()).collect()
    }

    /// When a job that moves the dial last let go of the rig, ms.
    pub fn freed_at(&self, rig: i64) -> Option<i64> {
        lk(&self.0).freed.get(&rig).copied()
    }
}

impl Lease {
    /// Whether it is held under this name now.
    pub fn is(&self, owner: &str) -> bool {
        let h = lk(&self.held.0);
        (h.holders.get(&self.rig)).is_some_and(|x| x.1 == self.token && x.0 == owner)
    }

    /// The same hold under another name, with no moment in which the rig is free.
    pub fn rename(&self, owner: &str) {
        let mut h = lk(&self.held.0);
        let was = match h.holders.get_mut(&self.rig) {
            Some(x) if x.1 == self.token => std::mem::replace(&mut x.0, owner.to_string()),
            _ => return,
        };
        if DIAL_JOBS.contains(&was.as_str()) {
            let now = (self.now)();
            h.freed.insert(self.rig, now);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let now = (self.now)();
        let mut h = lk(&self.held.0);
        if h.holders.get(&self.rig).is_none_or(|x| x.1 != self.token) {
            return;
        }
        let Some((owner, ..)) = h.holders.remove(&self.rig) else {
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
            let _held = l2.acquire(1, None, "the scanner", n2).ok().unwrap();
            panic!("job");
        })
        .join();
        assert!(r.is_err());
        assert_eq!((l.holder(1, None), l.freed_at(1)), (None, Some(5)));
        let a = l.acquire(1, None, "the tuner", now.clone()).ok().unwrap();
        assert_eq!(
            l.acquire(1, None, "x", now.clone()).err().as_deref(),
            Some("the tuner")
        );
        drop(a);
        assert!(l.holder(1, None).is_none());
        let at = Some(("192.0.2.1".to_string(), 4532));
        let a = l
            .acquire(1, at.clone(), "the tuner", now.clone())
            .ok()
            .unwrap();
        assert_eq!(
            l.acquire(2, at.clone(), "x", now.clone()).err().as_deref(),
            Some("the tuner")
        );
        assert_eq!(l.holder(2, at.as_ref()).as_deref(), Some("the tuner"));
        assert!(l.acquire(2, None, "x", now).is_ok());
        drop(a);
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
