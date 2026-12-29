//! WSJT-X's buttons through UI Automation (the way host.ps1 pressed them), the focus guard that hands the foreground
//! back, WM_CLOSE to its main window, and the process list.
use crate::lane::Ticket;
use anyhow::{Result, bail};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    TerminateProcess, WaitForSingleObject,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VariantClear};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationRangeValuePattern, IUIAutomationTogglePattern, ToggleState_On, TreeScope_Children,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_InvokePatternId,
    UIA_ProcessIdPropertyId, UIA_RangeValuePatternId, UIA_TogglePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    PostMessageW, SetForegroundWindow, WM_CLOSE,
};
use windows::core::BOOL;
use windows::core::BSTR;

const ENABLE: &str = "MainWindow.centralWidget.lower_panel_widget.autoButton";
const HOLD: &str = "MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.cbHoldTxFreq";
const TXDF: &str = "MainWindow.centralWidget.lower_panel_widget.controls_stack_widget.page.QSO_controls_widget.TxFreqSpinBox";
const HALT: &str = "MainWindow.centralWidget.lower_panel_widget.stopTxButton";
const TUNE: &str = "MainWindow.centralWidget.lower_panel_widget.tuneButton";

/// The ids of the running processes with this image name (`wsjtx.exe`), case-insensitive.
pub fn pids_named(image: &str) -> Vec<u32> {
    super::procs::list(image)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.pid)
        .collect()
}

/// A VARIANT that is cleared (its string freed) when it goes out of scope.
struct Var(VARIANT);
impl Var {
    fn int(v: i32) -> Var {
        let mut x = VARIANT::default();
        // SAFETY: a fresh VARIANT is set up as a VT_I4 and its matching union member written.
        unsafe {
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = v;
        }
        Var(x)
    }
    fn string(s: &str) -> Var {
        let mut x = VARIANT::default();
        // SAFETY: as above for a BSTR, which VariantClear frees.
        unsafe {
            let inner = &mut *x.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(s));
        }
        Var(x)
    }
}
impl Drop for Var {
    fn drop(&mut self) {
        // SAFETY: the VARIANT was built by int() or string().
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

struct Control {
    el: IUIAutomationElement,
    pid: u32,
}

fn find_control(automation_id: &str) -> Result<Option<Control>> {
    let Some(pid) = pids_named("wsjtx.exe").into_iter().next() else {
        return Ok(None);
    };
    // SAFETY: plain UI Automation calls on a COM object created on this (COM-initialised) thread.
    unsafe {
        let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = auto.GetRootElement()?;
        let pc = auto.CreatePropertyCondition(UIA_ProcessIdPropertyId, &Var::int(pid as i32).0)?;
        let ac = auto
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &Var::string(automation_id).0)?;
        let wins = root.FindAll(TreeScope_Children, &pc)?;
        for i in 0..wins.Length()? {
            let w = wins.GetElement(i)?;
            match w.FindFirst(TreeScope_Descendants, &ac) {
                Ok(b) => return Ok(Some(Control { el: b, pid })),
                // nothing found comes back as an error without a failure code; anything else is a failure to look
                Err(e) if e.code().is_ok() => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(None)
}

fn toggle_on(el: &IUIAutomationElement) -> Result<bool> {
    // SAFETY: UI Automation pattern query on a live element.
    unsafe {
        let t: IUIAutomationTogglePattern = el.GetCurrentPatternAs(UIA_TogglePatternId)?;
        Ok(t.CurrentToggleState()? == ToggleState_On)
    }
}

fn invoke(el: &IUIAutomationElement) -> Result<()> {
    // SAFETY: UI Automation pattern query and call on a live element.
    unsafe {
        let i: IUIAutomationInvokePattern = el.GetCurrentPatternAs(UIA_InvokePatternId)?;
        i.Invoke()?;
    }
    Ok(())
}

/// Press WSJT-X's Enable Tx (UI Automation Invoke; Toggle only ticks the box and leaves Tx off).
pub fn enable_tx(t: &Ticket) -> Result<String> {
    let Some(c) = find_control(ENABLE)? else {
        return Ok("no WSJT-X window".into());
    };
    if toggle_on(&c.el)? {
        return Ok("already on".into());
    }
    t.check()?;
    focus_keep(c.pid);
    invoke(&c.el)?;
    Ok("pressed".into())
}

/// WSJT-X's main windows, found by their title: the Halt asks for no process list (one that fails or hangs would leave
/// the radio transmitting). A list that cannot be made is an error, never "no window".
fn main_windows() -> Result<Vec<isize>> {
    let mut c = Collect {
        pids: None,
        found: vec![],
    };
    // SAFETY: the callback only reads the Collect through the pointer passed here, alive until EnumWindows returns.
    unsafe {
        EnumWindows(Some(enum_cb), LPARAM(&mut c as *mut Collect as isize))?;
    }
    Ok(c.found)
}

/// How long WSJT-X has to untick Enable Tx after a press of Halt Tx.
const HALT_WAIT: Duration = Duration::from_millis(1500);

/// Halt Tx in one window: false when it has no such button, an error unless Enable Tx and Tune read off afterwards.
fn halt_one(t: &Ticket, window: isize) -> Result<bool> {
    let hwnd = HWND(window as *mut core::ffi::c_void);
    // SAFETY: plain UI Automation calls on a COM object created on this (COM-initialised) thread.
    let (halt, enable, tune) = unsafe {
        let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let w = auto.ElementFromHandle(hwnd)?;
        let find = |id: &str| -> Result<Option<IUIAutomationElement>> {
            let ac =
                auto.CreatePropertyCondition(UIA_AutomationIdPropertyId, &Var::string(id).0)?;
            match w.FindFirst(TreeScope_Descendants, &ac) {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.code().is_ok() => Ok(None),
                Err(e) => Err(e.into()),
            }
        };
        let Some(halt) = find(HALT)? else {
            return Ok(false);
        };
        (halt, find(ENABLE), find(TUNE))
    };
    // a Halt that hung until the caller gave up must not press: the operator may be transmitting again by then
    t.check()?;
    focus_keep(pid_of(hwnd).0);
    invoke(&halt)?;
    // Invoke returning says nothing about WSJT-X: Enable Tx is read back
    let Some(enable) = enable? else {
        bail!("Halt Tx pressed, but Enable Tx could not be read back");
    };
    let until = Instant::now() + HALT_WAIT;
    // (a Tune button that is not there cannot be on; one that cannot be looked for is an error)
    let tune = tune?;
    loop {
        let enabled = toggle_on(&enable)?;
        let tuning = match &tune {
            Some(b) => toggle_on(b)?,
            None => false,
        };
        if !enabled && !tuning {
            break;
        }
        if Instant::now() >= until {
            let what = if enabled { "Enable Tx" } else { "Tune" };
            bail!("{what} is still on after Halt Tx");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(true)
}

/// Halt Tx (WSJT-X's stopTxButton): Enable Tx off, Tune off, the CQ dropped. Pressed when the app loses the server.
pub fn halt_tx(t: &Ticket) -> Result<String> {
    crate::platform::halt_windows(&main_windows()?, |w| halt_one(t, *w))
}

pub fn hold(t: &Ticket, tick: bool) -> Result<Option<bool>> {
    let Some(c) = find_control(HOLD)? else {
        return Ok(None);
    };
    if tick && !toggle_on(&c.el)? {
        t.check()?;
        focus_keep(c.pid);
        invoke(&c.el)?;
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(Some(toggle_on(&c.el)?))
}

pub fn set_tx_df(t: &Ticket, hz: u32) -> Result<String> {
    if !(200..=3000).contains(&hz) {
        return Ok("out of range".into());
    }
    let Some(c) = find_control(TXDF)? else {
        return Ok("no WSJT-X window".into());
    };
    t.check()?;
    focus_keep(c.pid);
    // SAFETY: UI Automation pattern query and call on a live element.
    unsafe {
        let r: IUIAutomationRangeValuePattern =
            c.el.GetCurrentPatternAs(UIA_RangeValuePatternId)?;
        r.SetValue(hz as f64)?;
    }
    Ok("set".into())
}

// ── W1Focus: WSJT-X takes the foreground ~20 ms after a UI Automation change; a 1 ms watcher hands it back to the
// window that had it (WSJT-X is in front 1 to 2 ms, under one screen refresh) ──────────────────────────────────────
fn pid_of(h: HWND) -> (u32, u32) {
    let mut p = 0u32;
    // SAFETY: GetWindowThreadProcessId writes the process id through the pointer.
    let t = unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
    (p, t)
}

#[derive(Clone, Copy)]
struct Hwnd(isize);
// SAFETY: a window handle is only a number.
unsafe impl Send for Hwnd {}

pub fn focus_keep(wsjtx_pid: u32) {
    // SAFETY: GetForegroundWindow takes no arguments.
    let prev = unsafe { GetForegroundWindow() };
    if prev.0.is_null() || pid_of(prev).0 == wsjtx_pid {
        return;
    }
    let prev = Hwnd(prev.0 as isize);
    std::thread::spawn(move || {
        let prev = HWND(prev.0 as *mut core::ffi::c_void);
        // SAFETY: timer resolution, foreground and thread-input calls with handles this thread got from Windows.
        unsafe {
            timeBeginPeriod(1); // Sleep(1) is otherwise 15.6 ms
            let end = Instant::now() + Duration::from_millis(2000);
            while Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1));
                let fg = GetForegroundWindow();
                if fg == prev || fg.0.is_null() {
                    continue;
                }
                let (fpid, t) = pid_of(fg);
                if fpid != wsjtx_pid {
                    continue;
                }
                if !IsWindow(Some(prev)).as_bool() {
                    break;
                }
                // a background process may only set the foreground while attached to the thread that holds it
                let me = GetCurrentThreadId();
                let attached = t != 0 && t != me && AttachThreadInput(me, t, true).as_bool();
                let _ = SetForegroundWindow(prev);
                if attached {
                    let _ = AttachThreadInput(me, t, false);
                }
            }
            timeEndPeriod(1);
        }
    });
}

// ── closing WSJT-X ──────────────────────────────────────────────────────────────────────────────────────────────
struct Collect {
    /// Only windows of these processes; None: whoever has the title.
    pids: Option<Vec<u32>>,
    found: Vec<isize>,
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: l is the address of the Collect that close_wsjtx keeps alive for the whole EnumWindows call.
    let c = unsafe { &mut *(l.0 as *mut Collect) };
    let (pid, _) = pid_of(h);
    if c.pids.as_ref().is_none_or(|p| p.contains(&pid)) {
        let mut buf = [0u16; 256];
        // SAFETY: the buffer is 256 UTF-16 units, as the length says.
        let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
        let title = String::from_utf16_lossy(&buf[..n]);
        // the main "WSJT-X  v..." window (CloseMainWindow can pick the Wide Graph)
        if crate::platform::main_window_title(&title) {
            c.found.push(h.0 as isize);
        }
    }
    BOOL(1)
}

/// WM_CLOSE to the main "WSJT-X  v..." window, wait for it to save and go, kill after `wait_ms`.
pub fn close_wsjtx(t: &Ticket, wait_ms: u64) -> Result<String> {
    let pids = pids_named("wsjtx.exe");
    if pids.is_empty() {
        return Ok("not running".into());
    }
    let mut c = Collect {
        pids: Some(pids.clone()),
        found: vec![],
    };
    t.check()?;
    // SAFETY: the callback only reads the Collect through the pointer passed here, alive until EnumWindows returns.
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut c as *mut Collect as isize));
        for h in &c.found {
            let _ = PostMessageW(
                Some(HWND(*h as *mut core::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    for pid in &pids {
        // SAFETY: a synchronize-only handle to a process, closed right after the wait.
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, *pid) {
                WaitForSingleObject(h, wait_ms.min(u32::MAX as u64 - 1) as u32);
                let _ = CloseHandle(h);
            }
        }
    }
    let left = pids_named("wsjtx.exe");
    if !left.is_empty() {
        for pid in left {
            t.check()?;
            kill(pid);
        }
        return Ok("killed after waiting".into());
    }
    Ok("closed".into())
}

pub fn kill(pid: u32) {
    // SAFETY: a terminate-only handle to a process, closed right after.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}
