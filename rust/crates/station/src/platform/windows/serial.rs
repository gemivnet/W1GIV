//! Serial ports on Windows: the NanoVNA's shell (same steps as legacy/w1giv-vna.ps1) and the CI-V bus (bytes only;
//! the framing is in civ.rs).
use crate::LockExt;
use crate::civ::civ_reply_in;
use crate::lane::Ticket;
use anyhow::{Result, anyhow};
use serialport::{
    ClearBuffer, DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits,
};
use std::collections::HashMap;
use std::os::windows::io::AsRawHandle;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Devices::Communication::SetupComm;
use windows::Win32::Foundation::HANDLE;

pub fn ports() -> Result<Vec<crate::platform::SerialDevice>> {
    // a failure to list them is an error, not an empty list (which would read as the radio being gone)
    let all = serialport::available_ports()
        .map_err(|e| anyhow!("could not list the serial ports: {e}"))?;
    Ok(all
        .into_iter()
        .map(|p| {
            let (vid, pid, product) = match &p.port_type {
                SerialPortType::UsbPort(u) => (
                    Some(format!("{:04X}", u.vid)),
                    Some(format!("{:04X}", u.pid)),
                    u.product.clone(),
                ),
                _ => (None, None, None),
            };
            crate::platform::SerialDevice {
                name: Some(crate::platform::port_label(
                    product.as_deref(),
                    &p.port_name,
                )),
                path: p.port_name,
                vid,
                pid,
            }
        })
        .collect())
}

/// The COM port of the NanoVNA (STM32 VCP 0483:5740).
pub fn find_nanovna() -> Result<Option<String>> {
    Ok(ports()?
        .into_iter()
        .find(|d| d.vid.as_deref() == Some("0483") && d.pid.as_deref() == Some("5740"))
        .map(|d| d.path))
}

/// Whether the COM port exists (host.ps1 Test-Radio: GetPortNames contains it, case-insensitive). A failure to list
/// the ports is an error, so the radio is not taken for gone.
pub fn port_exists(port: &str) -> Result<bool> {
    Ok(ports()?.iter().any(|p| p.path.eq_ignore_ascii_case(port)))
}

#[derive(Default)]
pub struct Vna {
    sp: Option<Box<dyn SerialPort>>,
    buf: String,
    home_sweep: Option<String>,
}

impl Vna {
    fn read_until(&mut self, term: &str, ms: u64) -> Result<String> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let sp = self.sp.as_mut().ok_or_else(|| anyhow!("not open"))?;
        loop {
            if let Some(i) = self.buf.find(term) {
                let out = self.buf[..i].to_string();
                self.buf.drain(..i + term.len());
                return Ok(out);
            }
            if Instant::now() > deadline {
                return Err(anyhow!(
                    "no answer within {} s",
                    (ms as f64 / 1000.0).round()
                ));
            }
            if sp.bytes_to_read().unwrap_or(0) > 0 {
                let mut b = vec![0u8; 4096];
                let n = sp.read(&mut b).unwrap_or(0);
                self.buf.extend(b[..n].iter().map(|&c| c as char));
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn clear_input(&mut self) {
        if let Some(sp) = self.sp.as_mut() {
            let _ = sp.clear(ClearBuffer::Input);
        }
        self.buf.clear();
    }

    fn invoke(&mut self, cmd: &str, ms: u64) -> Result<String> {
        self.clear_input();
        self.sp
            .as_mut()
            .ok_or_else(|| anyhow!("not open"))?
            .write_all(format!("{cmd}\r").as_bytes())?;
        self.read_until("ch>", ms)
    }

    fn open(&mut self, com: &str) -> Result<()> {
        let mut p = serialport::new(com, 115_200)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .flow_control(FlowControl::None)
            .timeout(Duration::from_millis(50))
            .open_native()
            .map_err(|e| {
                anyhow!("can't open {com} ({e}). Is NanoVNA-Saver or another program using it?")
            })?;
        // a scan's answer is long: room for it while this thread is not reading (as host.ps1 asks)
        // SAFETY: the handle is the port just opened, which `p` keeps open over this call.
        unsafe {
            let _ = SetupComm(HANDLE(p.as_raw_handle()), 1 << 20, 4096);
        }
        let _ = p.write_data_terminal_ready(true);
        let _ = p.write_request_to_send(true);
        self.sp = Some(Box::new(p));
        self.buf.clear();
        let mut ok = false;
        for _ in 0..3 {
            if ok {
                break;
            }
            self.clear_input();
            let _ = self.sp.as_mut().unwrap().write_all(b"\r");
            ok = self.read_until("ch>", 1500).is_ok();
        }
        if !ok {
            self.close();
            return Err(anyhow!(
                "{com} opened, but the NanoVNA shell did not answer"
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
        self.home_sweep = self.invoke("sweep", 5000).ok().and_then(|s| {
            s.split('\n')
                .map(|l| l.trim().to_string())
                .find(|l| l.starts_with(|c: char| c.is_ascii_digit()))
        });
        Ok(())
    }

    /// Put the sweep back to where it was and let the port go.
    pub fn close(&mut self) {
        if self.sp.is_none() {
            return;
        }
        if let Some(h) = self.home_sweep.clone() {
            let _ = self.invoke(&format!("sweep {h}"), 5000);
        }
        let _ = self.invoke("resume", 5000);
        self.sp = None;
        self.home_sweep = None;
        self.buf.clear();
    }

    pub fn run(
        &mut self,
        t: &Ticket,
        commands: &[crate::platform::VnaCommand],
    ) -> Result<Vec<String>> {
        let com = find_nanovna()?;
        if self.sp.is_none() {
            let Some(c) = com else {
                return Err(anyhow!("the NanoVNA was unplugged"));
            };
            self.open(&c)?;
        }
        let mut outs = vec![];
        for c in commands {
            if let Err(e) = t.check() {
                self.close();
                return Err(e);
            }
            match self.invoke(&c.cmd, c.timeout_ms) {
                Ok(o) => outs.push(o),
                Err(e) => {
                    self.close();
                    return Err(e);
                }
            }
        }
        Ok(outs)
    }
}

/// An open CI-V port and the baud it was opened at.
type OpenPort = (Box<dyn SerialPort>, u32);

/// The CI-V bus's serial ports, open between calls.
#[derive(Default)]
pub struct CivPorts {
    ports: Mutex<HashMap<String, OpenPort>>,
}

impl CivPorts {
    pub fn close(&self, port: &str) {
        self.ports.locked().remove(port);
    }

    pub fn close_all(&self) {
        self.ports.locked().clear();
    }

    pub fn xfer(
        &self,
        t: &Ticket,
        port: &str,
        baud: u32,
        data: &[u8],
        wait_ms: u64,
        until: &[u8],
    ) -> Result<Vec<u8>> {
        let mut m = self.ports.locked();
        if m.get(port).is_some_and(|(_, b)| *b != baud) {
            m.remove(port);
        }
        if !m.contains_key(port) {
            let mut p = serialport::new(port, baud)
                .data_bits(DataBits::Eight)
                .parity(Parity::None)
                .stop_bits(StopBits::One)
                .flow_control(FlowControl::None)
                .timeout(Duration::from_millis(50))
                .open()?;
            // the CT-17 draws nothing from these, but some CI-V cables power their level shifter from them
            let _ = p.write_data_terminal_ready(true);
            let _ = p.write_request_to_send(true);
            m.insert(port.to_string(), (p, baud));
        }
        let res = (|| -> Result<Vec<u8>> {
            let (p, _) = m.get_mut(port).unwrap();
            p.clear(ClearBuffer::Input)?;
            t.check()?;
            p.write_all(data)?;
            let mut got: Vec<u8> = vec![];
            let end = Instant::now() + Duration::from_millis(wait_ms);
            while Instant::now() < end {
                let n = p.bytes_to_read()? as usize;
                if n > 0 {
                    let mut b = vec![0u8; n];
                    let r = p.read(&mut b)?;
                    got.extend_from_slice(&b[..r]);
                    if civ_reply_in(&got, until) {
                        break;
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Ok(got)
        })();
        if res.is_err() {
            m.remove(port);
        }
        res
    }
}
