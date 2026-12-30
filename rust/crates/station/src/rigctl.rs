//! Talking to rigctld (hamlib's network rig daemon) the way the old helper did: is it there, does the radio answer,
//! and the radio's clock. Plus reading the model list `rigctld -l` prints.
use anyhow::{Result, anyhow};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// Send lines to rigctld and read until `done` says the answer is complete (or the time runs out).
pub async fn rig_query_host(
    host: &str,
    port: u16,
    lines: &[&str],
    done: impl Fn(&str) -> bool,
    timeout_ms: u64,
) -> Result<String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut text = String::new();
    let run = async {
        let mut s = TcpStream::connect((host, port)).await?;
        let out: String = lines.iter().map(|l| format!("{l}\n")).collect();
        s.write_all(out.as_bytes()).await?;
        let mut buf = [0u8; 4096];
        loop {
            let n = s.read(&mut buf).await?;
            if n == 0 {
                return Ok::<(), std::io::Error>(());
            }
            text.push_str(&latin1(&buf[..n]));
            if done(&text) {
                let _ = s.shutdown().await;
                return Ok(());
            }
        }
    };
    // the text read so far survives the timer
    let mut run = Box::pin(run);
    match timeout_at(deadline, &mut run).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => {}
    }
    drop(run);
    if text.is_empty() {
        Err(anyhow!("no answer"))
    } else {
        Ok(text)
    }
}

pub async fn rig_query(
    port: u16,
    lines: &[&str],
    done: impl Fn(&str) -> bool,
    timeout_ms: u64,
) -> Result<String> {
    rig_query_host("127.0.0.1", port, lines, done, timeout_ms).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RigHealth {
    /// rigctld answered with the frequency.
    Ok,
    /// it took the connection but the radio did not answer (off, rebooting, unplugged): restarting rigctld cannot help.
    Radio,
    /// no connection at all (rigctld hung or gone).
    Dead,
}

pub async fn rig_health(port: u16) -> RigHealth {
    rig_health_at("127.0.0.1", port).await
}

pub async fn rig_health_at(host: &str, port: u16) -> RigHealth {
    // 3 s to connect, then 8 s for the radio to answer
    let Ok(Ok(mut s)) = timeout(Duration::from_secs(3), TcpStream::connect((host, port))).await
    else {
        return RigHealth::Dead;
    };
    if s.write_all(b"f\n").await.is_err() {
        return RigHealth::Radio;
    }
    let mut buf = String::new();
    let mut chunk = [0u8; 1024];
    let read = async {
        loop {
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    buf.push_str(&latin1(&chunk[..n]));
                    if buf.contains('\n') {
                        return;
                    }
                }
            }
        }
    };
    let _ = timeout(Duration::from_secs(8), read).await;
    let first = buf.split('\n').next().unwrap_or("").trim_end();
    if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) {
        RigHealth::Ok
    } else {
        RigHealth::Radio
    }
}

/// The radio's clock against this computer's, set when more than 2 minutes off (the IC-7100 loses it with a flat backup battery).
pub async fn sync_radio_clock(
    host: &str,
    port: u16,
    now: DateTime<Local>,
) -> Result<Option<String>> {
    let ask = ["+\\get_clock"];
    let text = rig_query_host(host, port, &ask, |t| t.contains("RPRT"), 8000).await?;
    let re = regex::Regex::new(r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})").unwrap();
    let Some(m) = re.captures(&text).map(|c| c[1].to_string()) else {
        return Ok(None);
    };
    // read as local time, as the radio keeps it
    let Ok(naive) = NaiveDateTime::parse_from_str(&m, "%Y-%m-%dT%H:%M:%S") else {
        return Ok(None);
    };
    let Some(radio) = Local.from_local_datetime(&naive).earliest() else {
        return Ok(None);
    };
    if (now.timestamp_millis() - radio.timestamp_millis()).abs() < 120_000 {
        return Ok(None);
    }
    let off = now.offset().local_minus_utc() / 60;
    let (sign, hh) = (if off < 0 { '-' } else { '+' }, off.abs() / 60);
    let local = format!("{}{}{:02}", now.format("%Y-%m-%dT%H:%M:%S"), sign, hh);
    rig_query_host(
        host,
        port,
        &[&format!("+\\set_clock {local}")],
        |t| t.contains("RPRT"),
        8000,
    )
    .await?;
    Ok(Some(format!("radio clock was {m}: set to {local}")))
}

/// A CAT power-on: harmless when the radio is on, wakes an Icom that is off but still on USB.
pub async fn power_on(host: &str, port: u16) -> Result<String> {
    let ask = ["\\set_powerstat 1"];
    rig_query_host(host, port, &ask, |t| t.contains('\n'), 10_000).await
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RigModel {
    pub model: i64,
    pub maker: String,
    pub name: String,
}

/// `rigctld -l`: a header line, then one line per model in fixed columns.
pub fn parse_models(text: &str) -> Vec<RigModel> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let rig = regex::Regex::new(r"Rig\s*#").unwrap();
    let Some(head) = lines
        .iter()
        .position(|l| rig.is_match(l) && l.contains("Mfg") && l.contains("Model"))
    else {
        return vec![];
    };
    let h: Vec<char> = lines[head].chars().collect();
    let find = |w: &str| {
        lines[head]
            .find(w)
            .map(|b| lines[head][..b].chars().count())
    };
    let (mfg, model, ver) = (
        find("Mfg").unwrap(),
        find("Model").unwrap(),
        find("Version"),
    );
    let mut out = vec![];
    for l in &lines[head + 1..] {
        let c: Vec<char> = l.chars().collect();
        let slice = |a: usize, b: Option<usize>| -> String {
            c[a.min(c.len())..b.unwrap_or(c.len()).min(c.len()).max(a.min(c.len()))]
                .iter()
                .collect()
        };
        let Ok(num) = slice(0, Some(mfg)).trim().parse::<i64>() else {
            continue;
        };
        if num <= 0 {
            continue;
        }
        let maker = slice(mfg, Some(model)).trim().to_string();
        let name = slice(model, ver.filter(|v| *v > 0)).trim().to_string();
        if !maker.is_empty() && !name.is_empty() {
            out.push(RigModel {
                model: num,
                maker,
                name,
            });
        }
    }
    let _ = h;
    out
}
