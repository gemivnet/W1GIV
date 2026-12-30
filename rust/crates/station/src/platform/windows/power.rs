//! Sleep and logoff. A hidden window of its own thread hears the system's notices, and the same thread holds off sleep
//! (the execution state belongs to the thread that set it).
use crate::LockExt;
use crate::platform::notice_unkey_at;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::Threading::SetProcessShutdownParameters;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PBT_APMSUSPEND,
    PostMessageW, RegisterClassW, WINDOW_EX_STYLE, WM_APP, WM_ENDSESSION, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::w;

static PORT: AtomicU16 = AtomicU16::new(4532);
static HOST: Mutex<String> = Mutex::new(String::new());
static WINDOW: OnceLock<Option<isize>> = OnceLock::new();

fn unkey() {
    let host = HOST.locked().clone();
    notice_unkey_at(&host, PORT.load(Ordering::SeqCst));
}

pub fn set(on: bool, host: &str, port: u16) {
    *HOST.locked() = host.to_string();
    let Some(window) = *WINDOW.get_or_init(start) else {
        return;
    };
    let hwnd = HWND(window as *mut core::ffi::c_void);
    // SAFETY: posting a message with two plain numbers to a window of this process.
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_APP,
            WPARAM(usize::from(on)),
            LPARAM(port as isize),
        )
    };
}

fn start() -> Option<isize> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("w1giv-power".into())
        .spawn(move || {
            // SAFETY: a window class and a window of this thread, and its message loop; the procedure is below.
            unsafe {
                let made = (|| -> windows::core::Result<HWND> {
                    let instance = GetModuleHandleW(None)?.into();
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(procedure),
                        hInstance: instance,
                        lpszClassName: w!("W1GIVStationPower"),
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                    // hidden, and top level: a message-only window hears no broadcast
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("W1GIVStationPower"),
                        w!("W1GIV Station"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(instance),
                        None,
                    )
                })();
                let Ok(window) = made else {
                    let _ = tx.send(None);
                    return;
                };
                // told of a logoff before the programs started later, rigctld among them
                let _ = SetProcessShutdownParameters(0x3FF, 0);
                let _ = tx.send(Some(window.0 as isize));
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            }
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .ok()
        .flatten()
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_APP => {
            PORT.store(l.0 as u16, Ordering::SeqCst);
            let state = if w.0 != 0 {
                ES_CONTINUOUS | ES_SYSTEM_REQUIRED
            } else {
                ES_CONTINUOUS
            };
            // SAFETY: flags only; it applies to this thread, which lives as long as the app.
            unsafe { SetThreadExecutionState(state) };
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if w.0 != 0 => {
            unkey();
            LRESULT(0)
        }
        WM_POWERBROADCAST if w.0 == PBT_APMSUSPEND as usize => {
            unkey();
            LRESULT(1)
        }
        // SAFETY: the arguments this procedure was given.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}
