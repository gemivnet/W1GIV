//! Sound on Windows: the endpoint volume (Core Audio, W1Vol), the receive-audio meter (winmm waveIn, W1Noise with its
//! 12 kHz SSTV tap) and a WAV out to the radio's sound card (winmm waveOut, W1Play).
use crate::LockExt;
use crate::lane::Ticket;
use crate::noise::{BLOCK, NoiseMeter, RATE, now_ms};
use crate::platform::NoiseDrain;
use anyhow::{Result, anyhow};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, DEVICE_STATE_ACTIVE, HWAVEIN, HWAVEOUT, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEHDR, WAVEINCAPSW, WAVEOUTCAPSW,
    eCapture, eRender, waveInAddBuffer, waveInClose, waveInGetDevCapsW, waveInGetNumDevs,
    waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader, waveOutClose,
    waveOutGetDevCapsW, waveOutGetNumDevs, waveOutOpen, waveOutPrepareHeader, waveOutReset,
    waveOutUnprepareHeader, waveOutWrite,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};

const WHDR_DONE: u32 = 1;

/// The header's flags, read fresh each time (the sound driver sets them from its own thread).
fn flags_of(w: &WAVEHDR) -> u32 {
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
    // SAFETY: a read of a field of a live header through its address (the struct is packed, so unaligned-safe).
    unsafe { std::ptr::addr_of!(w.dwFlags).read_volatile() }
}

fn wide_name(w: &[u16]) -> String {
    let n = w.iter().position(|c| *c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}

fn friendly_name(d: &IMMDevice) -> Result<String> {
    // SAFETY: Core Audio property store read; the string it hands back is freed.
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ)?;
        let v = store.GetValue(&PKEY_Device_FriendlyName)?;
        let p = PropVariantToStringAlloc(&v)?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        Ok(s)
    }
}

/// The active endpoints of one kind (render = playback, capture = recording): their device and friendly name.
fn endpoints(capture: bool) -> Result<Vec<(IMMDevice, String)>> {
    // SAFETY: Core Audio enumeration on a COM-initialised thread.
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let c = e.EnumAudioEndpoints(
            if capture { eCapture } else { eRender },
            DEVICE_STATE_ACTIVE,
        )?;
        let mut out = vec![];
        for i in 0..c.GetCount()? {
            let d = c.Item(i)?;
            let n = friendly_name(&d)?;
            out.push((d, n));
        }
        Ok(out)
    }
}

/// Friendly names of the active endpoints.
pub fn names(capture: bool) -> Result<Vec<String>> {
    Ok(endpoints(capture)?.into_iter().map(|(_, n)| n).collect())
}

fn find_volume(name: &str) -> Result<Option<IAudioEndpointVolume>> {
    let want = name.to_lowercase();
    for (d, n) in endpoints(false)? {
        if n.to_lowercase().contains(&want) {
            // SAFETY: activating the endpoint volume interface of an endpoint just listed.
            return Ok(Some(unsafe {
                d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?
            }));
        }
    }
    Ok(None)
}

/// The radio sound card's playback level, 0 to 1, or -1 when the device is not there.
pub fn volume_get(name: &str) -> Result<f64> {
    match find_volume(name)? {
        // SAFETY: reads the master level of a live endpoint.
        Some(v) => Ok(unsafe { v.GetMasterVolumeLevelScalar()? } as f64),
        None => Ok(-1.0),
    }
}

pub fn volume_set(t: &Ticket, name: &str, x: f64) -> Result<bool> {
    match find_volume(name)? {
        Some(v) => {
            t.check()?;
            // SAFETY: sets the master level of a live endpoint.
            unsafe { v.SetMasterVolumeLevelScalar(x as f32, &windows::core::GUID::zeroed())? };
            Ok(true)
        }
        None => Ok(false),
    }
}

// ── the receive audio (W1Noise): 50 ms blocks of 48 kHz mono, the meter's numbers and the 12 kHz tap ───────────────
const NBUF: usize = 16;

struct Shared {
    meter: Mutex<NoiseMeter>,
    running: AtomicBool,
    err: Mutex<String>,
    device: Mutex<String>,
}

#[derive(Default)]
pub struct Noise {
    shared: Mutex<Option<Arc<Shared>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Noise {
    /// "" when the capture runs, else why not.
    pub fn start(&self, name: &str) -> String {
        self.stop();
        // SAFETY: winmm device queries into properly sized structs.
        let (found, device_name, have) = unsafe {
            let n = waveInGetNumDevs();
            let (mut found, mut dn, mut have) = (None, String::new(), vec![]);
            for i in 0..n {
                let mut c = WAVEINCAPSW::default();
                waveInGetDevCapsW(
                    i as usize,
                    &mut c,
                    std::mem::size_of::<WAVEINCAPSW>() as u32,
                );
                let name_units = c.szPname;
                let pn = wide_name(&name_units);
                have.push(pn.clone());
                if found.is_none() && pn.to_lowercase().contains(&name.to_lowercase()) {
                    found = Some(i);
                    dn = pn;
                }
            }
            (found, dn, have)
        };
        let shared = Arc::new(Shared {
            meter: Mutex::new(NoiseMeter::new()),
            running: AtomicBool::new(true),
            err: Mutex::new(String::new()),
            device: Mutex::new(String::new()),
        });
        let Some(id) = found else {
            let e = format!(
                "no recording device named like '{name}' (have: {})",
                have.join(", ")
            );
            *shared.err.locked() = e.clone();
            *self.shared.locked() = Some(shared);
            return e;
        };
        *shared.device.locked() = device_name;
        shared.meter.locked().last_block = now_ms();
        *self.shared.locked() = Some(shared.clone());
        let s2 = shared.clone();
        *self.worker.locked() = Some(std::thread::spawn(move || {
            if let Err(e) = run_capture(id, &s2) {
                *s2.err.locked() = e.to_string();
            }
            s2.running.store(false, Ordering::SeqCst);
        }));
        String::new()
    }

    pub fn stop(&self) {
        if let Some(s) = self.shared.locked().as_ref() {
            s.running.store(false, Ordering::SeqCst);
        }
        if let Some(w) = self.worker.locked().take() {
            let _ = w.join();
        }
    }

    pub fn drain(&self) -> NoiseDrain {
        let g = self.shared.locked();
        let Some(s) = g.as_ref() else {
            return NoiseDrain {
                blocks: vec![],
                device: String::new(),
                error: String::new(),
                idle_ms: 0,
            };
        };
        let mut m = s.meter.locked();
        NoiseDrain {
            blocks: m.drain(),
            device: s.device.locked().clone(),
            error: s.err.locked().clone(),
            idle_ms: now_ms() - m.last_block,
        }
    }

    /// The 12 kHz audio since the last call, s16le.
    pub fn pcm(&self) -> Vec<u8> {
        match self.shared.locked().as_ref() {
            Some(s) => s.meter.locked().drain_pcm(),
            None => vec![],
        }
    }
}

fn run_capture(id: u32, s: &Shared) -> Result<()> {
    let f = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut h = HWAVEIN::default();
    // SAFETY: winmm waveIn with buffers that stay alive (boxed, never moved) until the device is reset and they are unprepared.
    unsafe {
        let r = waveInOpen(Some(&mut h), id, &f, None, None, CALLBACK_NULL);
        if r != 0 {
            return Err(anyhow!("waveInOpen failed: {r}"));
        }
        let hs = std::mem::size_of::<WAVEHDR>() as u32;
        let mut bufs: Vec<Box<[u8]>> = (0..NBUF)
            .map(|_| vec![0u8; BLOCK * 2].into_boxed_slice())
            .collect();
        let mut hdrs: Vec<Box<WAVEHDR>> = bufs
            .iter_mut()
            .map(|b| {
                let mut w = Box::new(WAVEHDR::default());
                w.lpData = windows::core::PSTR(b.as_mut_ptr());
                w.dwBufferLength = (BLOCK * 2) as u32;
                w
            })
            .collect();
        for w in hdrs.iter_mut() {
            waveInPrepareHeader(h, &mut **w, hs);
            waveInAddBuffer(h, &mut **w, hs);
        }
        waveInStart(h);
        let mut k = 0;
        while s.running.load(Ordering::SeqCst) {
            let w: &mut WAVEHDR = &mut hdrs[k];
            if flags_of(w) & WHDR_DONE == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let got = { w.dwBytesRecorded } as usize;
            let data = std::slice::from_raw_parts({ w.lpData }.0, got).to_vec();
            if got > 0 {
                s.meter.locked().push(&data, now_ms());
            }
            w.dwFlags = flags_of(w) & !WHDR_DONE;
            waveInAddBuffer(h, &mut *w, hs);
            k = (k + 1) % NBUF;
        }
        waveInReset(h);
        for w in hdrs.iter_mut() {
            waveInUnprepareHeader(h, &mut **w, hs);
        }
        waveInClose(h);
    }
    Ok(())
}

// ── W1Play: a WAV file to the radio's sound card ───────────────────────────────────────────────────────────────────
struct PlayInner {
    dev: HWAVEOUT,
    hdr: Box<WAVEHDR>,
    _data: Box<[u8]>,
}
// SAFETY: the wave handle is a number and the header is only touched under the Mutex.
unsafe impl Send for PlayInner {}

#[derive(Default)]
pub struct Play {
    inner: Mutex<Option<PlayInner>>,
    /// The open wave device as a number, so it can be reset from outside the lane when the lane is stuck.
    handle: AtomicIsize,
    err: Mutex<String>,
}

impl Play {
    /// Play a mono 16-bit WAV on the playback device whose name contains `name`; "" when it started.
    pub fn start(&self, t: &Ticket, name: &str, path: &str) -> Result<String> {
        t.check()?;
        self.stop();
        match self.start_inner(t, name, path) {
            Ok(()) => {
                *self.err.locked() = String::new();
                Ok(String::new())
            }
            Err(e) => {
                // start_inner closed only what it opened itself. Too late (the caller gave up) is the lane's answer,
                // not the player's
                t.check()?;
                *self.err.locked() = e.to_string();
                Ok(e.to_string())
            }
        }
    }

    /// The playback device whose name contains `name`.
    fn find(name: &str) -> Result<u32> {
        // SAFETY: winmm device queries into properly sized structs.
        let (found, have) = unsafe {
            let n = waveOutGetNumDevs();
            let (mut found, mut have) = (None, vec![]);
            for i in 0..n {
                let mut c = WAVEOUTCAPSW::default();
                waveOutGetDevCapsW(
                    i as usize,
                    &mut c,
                    std::mem::size_of::<WAVEOUTCAPSW>() as u32,
                );
                let name_units = c.szPname;
                let pn = wide_name(&name_units);
                have.push(pn.clone());
                // winmm cuts names at 31 characters: either may hold the other
                let (a, b) = (pn.to_lowercase(), name.to_lowercase());
                if found.is_none() && (a.contains(&b) || b.contains(&a)) {
                    found = Some(i);
                }
            }
            (found, have)
        };
        let Some(id) = found else {
            return Err(anyhow!(
                "no playback device named like '{name}' (have: {})",
                have.join(", ")
            ));
        };
        Ok(id)
    }

    /// Everything `start` needs, without opening anything; "" when it is all there.
    pub fn check(name: &str, path: &str) -> String {
        let look = || -> Result<()> {
            let id = Self::find(name)?;
            let (rate, _, _) = crate::platform::wav_data(&std::fs::read(path)?)?;
            // opened as start() will open it, and closed again with nothing written
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut dev = HWAVEOUT::default();
            // SAFETY: winmm waveOut with a properly sized format; the handle is closed right away.
            unsafe {
                let r = waveOutOpen(Some(&mut dev), id, &fmt, None, None, CALLBACK_NULL);
                if r != 0 {
                    return Err(anyhow!(
                        "the playback device did not open (waveOutOpen {r})"
                    ));
                }
                waveOutClose(dev);
            }
            Ok(())
        };
        look().err().map(|e| e.to_string()).unwrap_or_default()
    }

    fn start_inner(&self, t: &Ticket, name: &str, path: &str) -> Result<()> {
        let id = Self::find(name)?;
        let f = std::fs::read(path)?;
        let (rate, start, len) = crate::platform::wav_data(&f)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut dev = HWAVEOUT::default();
        let mut data: Box<[u8]> = f[start..start + len].to_vec().into_boxed_slice();
        let mut hdr = Box::new(WAVEHDR::default());
        hdr.lpData = windows::core::PSTR(data.as_mut_ptr());
        hdr.dwBufferLength = len as u32;
        let hs = std::mem::size_of::<WAVEHDR>() as u32;
        // SAFETY: winmm waveOut; the header and data are boxed and kept in `inner` until stop() resets and unprepares them.
        unsafe {
            let r = waveOutOpen(Some(&mut dev), id, &fmt, None, None, CALLBACK_NULL);
            if r != 0 {
                return Err(anyhow!("waveOutOpen failed: {r}"));
            }
            waveOutPrepareHeader(dev, &mut *hdr, hs);
            // one lock from the check to the write: a stale thread (its caller gave up and a fresh one started another
            // playback) never writes shared state, and never frees what the driver is playing
            let mut g = self.inner.locked();
            let late = t.check().is_err();
            if late || g.is_some() {
                // only its own device is closed
                waveOutUnprepareHeader(dev, &mut *hdr, hs);
                waveOutClose(dev);
                return Err(if late {
                    anyhow!("too late: the caller gave up, so nothing was done")
                } else {
                    anyhow!("another playback is already running")
                });
            }
            let p = g.insert(PlayInner {
                dev,
                hdr,
                _data: data,
            });
            self.handle.store(dev.0 as isize, Ordering::SeqCst);
            let r = waveOutWrite(p.dev, &mut *p.hdr, hs);
            if r != 0 {
                if let Some(mut p) = g.take()
                    && self.handle.swap(0, Ordering::SeqCst) != 0
                {
                    waveOutReset(p.dev);
                    waveOutUnprepareHeader(p.dev, &mut *p.hdr, hs);
                    waveOutClose(p.dev);
                }
                return Err(anyhow!("waveOutWrite failed: {r}"));
            }
        }
        Ok(())
    }

    /// Still playing: the header is not marked done (WHDR_DONE).
    pub fn playing(&self) -> bool {
        match self.inner.locked().as_ref() {
            // SAFETY: reads the flags of the header the device is playing.
            Some(p) => flags_of(&p.hdr) & WHDR_DONE == 0,
            None => false,
        }
    }

    pub fn error(&self) -> String {
        self.err.locked().clone()
    }

    pub fn stop(&self) {
        if let Some(mut p) = self.inner.locked().take() {
            let hs = std::mem::size_of::<WAVEHDR>() as u32;
            // already reset and closed by force_stop: only the memory is left to drop
            if self.handle.swap(0, Ordering::SeqCst) != 0 {
                // SAFETY: the device and header are the ones start() made; reset stops the sound before they are released.
                unsafe {
                    waveOutReset(p.dev);
                    waveOutUnprepareHeader(p.dev, &mut *p.hdr, hs);
                    waveOutClose(p.dev);
                }
            }
        }
    }

    /// For when the play lane does not answer a stop: reset and close the wave device from the caller's side, without
    /// touching anything the stuck thread may hold, so no sound keeps going into a radio that was unkeyed.
    pub fn force_stop(&self) {
        let h = self.handle.swap(0, Ordering::SeqCst);
        if h != 0 {
            let dev = HWAVEOUT(h as *mut core::ffi::c_void);
            // SAFETY: a wave handle start() stored and nothing has closed (the swap above makes this the only close).
            unsafe {
                waveOutReset(dev);
                waveOutClose(dev);
            }
        }
    }
}
