//! The Windows Halt: every WSJT-X main window is pressed and read back, with no process list; a late one presses
//! nothing. The Windows calls cannot run here, so their source is read, and the rules they follow are run.
use anyhow::anyhow;
use w1giv_station::platform::{halt_windows, main_window_title};

#[test]
fn halt_window_titles() {
    assert!(main_window_title("WSJT-X  v3.0.2   by K1JT et al."));
    assert!(!main_window_title("WSJT-X - Wide Graph"));
    assert!(!main_window_title("Wide Graph"));
    assert!(!main_window_title("WSJT-Xv"));
}

#[test]
fn halt_presses_every_window_and_keeps_the_error_for_after() {
    let mut tried = vec![];
    let r = halt_windows(&[1, 2, 3], |w| {
        tried.push(*w);
        match w {
            1 => Err(anyhow!("Enable Tx is still on after Halt Tx")),
            2 => Ok(false),
            _ => Ok(true),
        }
    });
    assert_eq!(tried, [1, 2, 3]);
    assert!(r.unwrap_err().to_string().contains("still on"));
    assert_eq!(halt_windows(&[1, 2], |w| Ok(*w == 2)).unwrap(), "pressed");
    assert_eq!(
        halt_windows(&[1], |_| Ok(false)).unwrap(),
        "no WSJT-X window"
    );
    assert_eq!(
        halt_windows(&[] as &[u8], |_| Ok(true)).unwrap(),
        "no WSJT-X window"
    );
}

fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let a = text.find(from).unwrap_or_else(|| panic!("no {from}"));
    let b = text[a..].find(to).unwrap_or_else(|| panic!("no {to}"));
    &text[a..a + b]
}

#[test]
fn halt_path_on_windows_asks_for_no_process_list_reads_back_and_checks_it_is_not_late() {
    let uia = include_str!("../src/platform/windows/uia.rs");
    let halt = between(uia, "fn main_windows()", "pub fn hold(");
    assert!(!halt.contains("pids_named") && !halt.contains("procs::"));
    assert!(halt.find("t.check()?").unwrap() < halt.find("invoke(&halt)").unwrap());
    assert!(halt.find("invoke(&halt)").unwrap() < halt.find("toggle_on(&enable)").unwrap());
    let lanes = include_str!("../src/platform/windows/mod.rs");
    assert!(lanes.contains(r#"halt: Lane::new("halt")"#));
    let ps = include_str!("../../../../station/windows/host.ps1");
    let halt = between(ps, "function Get-WsjtxWindows", "function Get-Hold");
    for never in [
        "Get-Process",
        "Get-CimInstance",
        "Get-WmiObject",
        "Find-Control",
    ] {
        assert!(!halt.contains(never), "{never} in the Halt path");
    }
    assert!(halt.contains("foreach ($h in (Get-WsjtxWindows))"));
    assert!(halt.find(".Invoke()").unwrap() < halt.find("still on after Halt Tx").unwrap());
}

#[test]
fn halt_on_windows_reads_tune_back_too() {
    let uia = include_str!("../src/platform/windows/uia.rs");
    let halt = between(uia, "fn halt_one", "pub fn halt_tx");
    assert!(halt.contains("find(TUNE)") && halt.contains("Tune"));
    assert!(uia.contains("lower_panel_widget.tuneButton"));
    let ps = include_str!("../../../../station/windows/host.ps1");
    let halt = between(ps, "function Invoke-HaltTx", "function Get-Hold");
    assert!(halt.contains("$Ids.tune") && halt.contains("Tune is still on"));
}
