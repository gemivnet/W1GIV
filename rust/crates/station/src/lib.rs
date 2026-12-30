//! The W1GIV station app (the program beside the radio), ported from TypeScript (`station/src`) and the Windows
//! PowerShell host (`station/windows/host.ps1`). It pairs with a W1GIV server once, then takes its settings from the
//! server and runs the station: rigctld, WSJT-X, the transmit level and the presses WSJT-X's UDP link cannot make,
//! the receive noise meter, the NanoVNA, SSTV, the CI-V bus.
pub mod agent;
pub mod civ;
pub mod client;
pub mod guard;
pub mod home;
pub mod ini;
pub mod lane;
pub mod log;
pub mod noise;
pub mod pair;
pub mod platform;
pub mod release_key;
pub mod rigctl;
pub mod supervise;
pub mod version;
pub mod watch;

/// JavaScript's `Math.round` (halves round toward +infinity), which the server's numbers were produced with.
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A lock that a panic elsewhere cannot make unusable: the jobs (above all the link's Halt and the SSTV unkey) go on.
pub trait LockExt<T> {
    fn locked(&self) -> std::sync::MutexGuard<'_, T>;
}

impl<T> LockExt<T> for std::sync::Mutex<T> {
    fn locked(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}
