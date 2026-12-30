//! `src/lotw/tqsl.ts`: the tqsl-crq helper (tqsllib, no GUI), station_data, signing and the gzip POST to LoTW.

use super::report::{SyncError, net_error};
use super::{Cfg, head};
use regex::Regex;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use w1giv_core::adif::{AdifRecord, write_adif};
use w1giv_core::config::{Station, StationKind};
use w1giv_core::jsutil;

/// TQSL's exit codes (apps/tqslapp.h).
pub fn tqsl_exit(code: i32) -> Option<&'static str> {
    Some(match code {
        0 => "success",
        1 => "cancelled",
        2 => "rejected by LoTW",
        3 => "unexpected response from LoTW",
        4 => "TQSL error",
        5 => "TQSL library error (certificate or key)",
        6 => "could not open input",
        7 => "could not open output",
        8 => "no QSOs to sign (all duplicates or out of range)",
        9 => "some QSOs skipped (duplicates or out of range)",
        10 => "command error",
        11 => "connection to LoTW failed",
        12 => "unknown error",
        13 => "LoTW busy",
        14 => "already uploaded",
        15 => "wrong key passphrase",
        _ => return None,
    })
}

pub struct RunResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// `run`: the helper with its own environment, a timeout that kills its whole process group.
pub fn run(
    cmd: &str,
    args: &[String],
    env: &[(String, String)],
    timeout: Duration,
) -> Result<RunResult, SyncError> {
    let mut c = Command::new(cmd);
    c.args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = c
        .spawn()
        .map_err(|e| SyncError(format!("{cmd}: spawn {cmd} {}", io_code(&e))))?;
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let to = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let te = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() > timeout {
                    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                    break child.wait().map_err(|e| SyncError(e.to_string()))?;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(SyncError(e.to_string())),
        }
    };
    let stdout = String::from_utf8_lossy(&to.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&te.join().unwrap_or_default()).into_owned();
    Ok(RunResult {
        code: status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}

fn io_code(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        _ => "error",
    }
}

/// `tqslEnv`.
pub fn tqsl_env(cfg: &Cfg, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut v = vec![];
    if let Ok(p) = std::env::var("PATH") {
        v.push(("PATH".to_string(), p));
    }
    v.push((
        "HOME".into(),
        std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
    ));
    v.push((
        "TQSLDIR".into(),
        cfg.tqsl_dir.to_string_lossy().into_owned(),
    ));
    for (k, val) in extra {
        v.push((k.to_string(), val.to_string()));
    }
    v
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// station_data XML for every station that uploads.
pub fn station_data_xml(stations: &[&Station]) -> String {
    let blocks: Vec<String> = stations
        .iter()
        .filter(|s| s.upload && s.tqsl_location.as_deref().is_some_and(|l| !l.is_empty()))
        .map(|s| {
            let us = [291.0, 6.0, 110.0].contains(&s.dxcc.0);
            let f: Vec<(&str, Option<String>)> = vec![
                ("CALL", Some(s.callsign.clone())),
                ("DXCC", Some(s.dxcc.to_string())),
                ("GRIDSQUARE", Some(s.grid.clone())),
                ("ITUZ", s.itu_zone.map(|n| n.to_string())),
                ("CQZ", s.cq_zone.map(|n| n.to_string())),
                ("US_STATE", if us { s.state.clone() } else { None }),
                ("US_COUNTY", if us { s.county.clone() } else { None }),
            ];
            let inner: Vec<String> = f
                .into_iter()
                .filter_map(|(k, v)| v.filter(|v| !v.is_empty()).map(|v| (k, v)))
                .map(|(k, v)| format!("    <{k}>{}</{k}>", xml_escape(&v)))
                .collect();
            format!(
                "  <StationData name=\"{}\">\n{}\n  </StationData>",
                xml_escape(s.tqsl_location.as_deref().unwrap()),
                inner.join("\n")
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<StationDataFile>\n{}\n</StationDataFile>\n",
        blocks.join("\n")
    )
}

/// `writeStationData`: `extra` adds locations made on the fly.
pub fn write_station_data(
    cfg: &Cfg,
    stations: &[Station],
    extra: &[Station],
) -> Result<PathBuf, SyncError> {
    std::fs::create_dir_all(&cfg.tqsl_dir).map_err(|e| SyncError(e.to_string()))?;
    let path = cfg.tqsl_dir.join("station_data");
    let names: Vec<&Option<String>> = extra.iter().map(|s| &s.tqsl_location).collect();
    let mut all: Vec<&Station> = stations
        .iter()
        .filter(|s| s.kind != StationKind::Mobile && !names.contains(&&s.tqsl_location))
        .collect();
    all.extend(extra.iter());
    let xml = station_data_xml(&all);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(xml.as_str()) {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| SyncError(e.to_string()))?;
        f.write_all(xml.as_bytes())
            .map_err(|e| SyncError(e.to_string()))?;
    }
    Ok(path)
}

/// The fields LoTW needs from each QSO.
pub fn upload_record(fields: &AdifRecord) -> AdifRecord {
    const KEEP: [&str; 12] = [
        "CALL",
        "BAND",
        "BAND_RX",
        "MODE",
        "SUBMODE",
        "FREQ",
        "FREQ_RX",
        "QSO_DATE",
        "TIME_ON",
        "PROP_MODE",
        "SAT_NAME",
        "STATION_CALLSIGN",
    ];
    let mut out = AdifRecord::new();
    for k in KEEP {
        if let Some(v) = fields.get(k).filter(|v| !v.is_empty()) {
            out.insert(k.into(), v.clone());
        }
    }
    out
}

pub struct UploadOutcome {
    pub ok: bool,
    pub code: i32,
    pub meaning: String,
    pub output: String,
    /// The upload failed and LoTW certainly does not have it: it refused it, or was never reached.
    pub refused: bool,
}

pub const UPLOAD_PATH: &str = "/lotw/upload";
static UPL_STATUS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<!-- \.UPL\.\s*([^-]+?)\s*-->").unwrap());
static UPL_MESSAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<!-- \.UPLMESSAGE\.\s*([\s\S]+?)\s*-->").unwrap());

fn temp_dir() -> Result<PathBuf, SyncError> {
    use std::os::unix::fs::DirBuilderExt;
    let base = std::env::temp_dir();
    for i in 0..100u32 {
        let n = super::now_ms() as u64 ^ (u64::from(std::process::id()) << 20) ^ u64::from(i);
        let d = base.join(format!("w1giv-upload-{n:x}"));
        if std::fs::DirBuilder::new().mode(0o700).create(&d).is_ok() {
            return Ok(d);
        }
    }
    Err(SyncError("could not make a temporary folder".into()))
}

/// `signAndUpload`. `before_post` sees the gzipped signed log just before it goes out; an `Err` stops it the way a
/// `fetch` that throws does (code 11).
pub fn sign_and_upload(
    cfg: &Cfg,
    stations: &[Station],
    station: &Station,
    records: &[AdifRecord],
    before_post: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<UploadOutcome, SyncError> {
    let Some(location) = station.tqsl_location.as_deref().filter(|l| !l.is_empty()) else {
        return Err(SyncError(format!(
            "station {} has no tqsl_location",
            station.id
        )));
    };
    let Some(key) = cfg.key_password.as_deref() else {
        return Err(SyncError("TQSL_KEY_PASSWORD is not set".into()));
    };
    write_station_data(cfg, stations, std::slice::from_ref(station))?;
    let dir = temp_dir()?;
    let r = sign_in(cfg, station, location, key, records, &dir, before_post);
    let _ = std::fs::remove_dir_all(&dir);
    r
}

fn sign_in(
    cfg: &Cfg,
    station: &Station,
    location: &str,
    key: &str,
    records: &[AdifRecord],
    dir: &Path,
    before_post: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<UploadOutcome, SyncError> {
    let file = dir.join(format!("{}.adi", station.id));
    let out = dir.join(format!("{}.tq8", station.id));
    let recs: Vec<AdifRecord> = records
        .iter()
        .map(|r| {
            let mut u = upload_record(r);
            u.insert("STATION_CALLSIGN".into(), station.callsign.clone());
            u
        })
        .collect();
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&file)
            .map_err(|e| SyncError(e.to_string()))?;
        f.write_all(write_adif(&recs, "w1giv").as_bytes())
            .map_err(|e| SyncError(e.to_string()))?;
    }
    let args: Vec<String> = [
        "sign",
        &file.to_string_lossy(),
        &out.to_string_lossy(),
        location,
        &station.callsign,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let r = run(
        &cfg.helper,
        &args,
        &tqsl_env(cfg, &[("TQSL_KEY_PASSWORD", key)]),
        Duration::from_secs(300),
    )?;
    let sign_out = jsutil::trim(&format!("{}{}", r.stdout, r.stderr)).to_string();
    if r.code != 0 && r.code != 9 {
        return Ok(UploadOutcome {
            ok: r.code == 8,
            code: r.code,
            meaning: tqsl_exit(r.code)
                .map(String::from)
                .unwrap_or_else(|| format!("exit {}", r.code)),
            output: sign_out,
            refused: false,
        });
    }
    let signed = std::fs::read(&out).map_err(|e| {
        SyncError(format!(
            "{}: no such file or directory, open '{}'",
            io_code(&e),
            out.display()
        ))
    })?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(9));
    gz.write_all(&signed)
        .map_err(|e| SyncError(e.to_string()))?;
    let gz = gz.finish().map_err(|e| SyncError(e.to_string()))?;
    let fail = |meaning: String, code: i32, output: String| UploadOutcome {
        ok: false,
        code,
        meaning,
        output,
        refused: false,
    };
    if let Err(m) = before_post(&gz) {
        return Ok(fail(
            tqsl_exit(11).unwrap().into(),
            11,
            format!("{sign_out}\n{m}"),
        ));
    }
    let part = reqwest::blocking::multipart::Part::bytes(gz)
        .file_name(format!("{}.tq8", station.id))
        .mime_str("application/octet-stream")
        .map_err(|e| SyncError(e.to_string()))?;
    let form = reqwest::blocking::multipart::Form::new().part("upfile", part);
    let time = Duration::from_secs(120);
    let client = crate::http::secret_blocking()
        .timeout(time)
        .build()
        .map_err(|e| SyncError(e.to_string()))?;
    let res = client
        .post(format!("{}{UPLOAD_PATH}", cfg.base_url))
        .multipart(form)
        .send();
    let text;
    match res {
        Err(e) => {
            let mut out = fail(
                tqsl_exit(11).unwrap().into(),
                11,
                format!("{sign_out}\n{}", net_error(&e)),
            );
            // the connection was never made, so nothing went out
            out.refused = e.is_connect();
            return Ok(out);
        }
        Ok(res) => {
            let status = res.status();
            text = match crate::http::read_blocking(res, crate::http::SMALL, time) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => {
                    return Ok(fail(
                        tqsl_exit(11).unwrap().into(),
                        11,
                        format!("{sign_out}\n{}", e.words(net_error)),
                    ));
                }
            };
            if !status.is_success() {
                let mut out = fail(
                    format!("LoTW answered HTTP {}", status.as_u16()),
                    if status.as_u16() == 503 { 13 } else { 3 },
                    format!("{sign_out}\n{}", head(&text, 500)),
                );
                out.refused = status.is_client_error() || status.as_u16() == 503;
                return Ok(out);
            }
        }
    }
    let status = UPL_STATUS
        .captures(&text)
        .map(|c| c[1].trim().to_lowercase());
    let message = UPL_MESSAGE
        .captures(&text)
        .map(|c| c[1].trim().to_string())
        .unwrap_or_default();
    let output = [sign_out.as_str(), message.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    Ok(match status.as_deref() {
        Some("accepted") => UploadOutcome {
            ok: true,
            code: r.code,
            meaning: if r.code == 9 {
                tqsl_exit(9).unwrap().into()
            } else {
                "uploaded".into()
            },
            output,
            refused: false,
        },
        Some(_) => UploadOutcome {
            refused: true,
            ..fail(tqsl_exit(2).unwrap().into(), 2, output)
        },
        None => fail(
            tqsl_exit(3).unwrap().into(),
            3,
            format!("{output}\n{}", head(&text, 500)),
        ),
    })
}

/// A certificate the helper listed.
#[derive(Debug, Clone)]
pub struct CertInfo {
    pub call: String,
    pub status: String,
    pub qso_from: Option<String>,
    pub qso_to: Option<String>,
    pub expires: Option<String>,
}

pub fn list_certificates(cfg: &Cfg) -> Result<Vec<CertInfo>, SyncError> {
    std::fs::create_dir_all(&cfg.tqsl_dir).map_err(|e| SyncError(e.to_string()))?;
    let r = run(
        &cfg.helper,
        &["list".to_string()],
        &tqsl_env(cfg, &[]),
        Duration::from_secs(600),
    )?;
    if r.code != 0 {
        return Err(SyncError(format!(
            "tqsl-crq list failed: {}",
            jsutil::trim(&r.stderr)
        )));
    }
    Ok(r.stdout
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(|line| {
            let mut parts = line.split('\t');
            let call = parts.next().unwrap_or("").to_string();
            // Object.fromEntries(kv.map((p) => p.split('=', 2))): "a=b=c" keeps a and b, a bare "a" has no value
            let mut m: Vec<(String, Option<String>)> = vec![];
            for p in parts {
                let mut it = p.split('=');
                let k = it.next().unwrap_or("").to_string();
                let v = it.next().map(String::from);
                if let Some(e) = m.iter_mut().find(|(n, _)| *n == k) {
                    e.1 = v;
                } else {
                    m.push((k, v));
                }
            }
            let get = |k: &str| m.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.clone());
            CertInfo {
                call,
                status: get("status").unwrap_or_else(|| "?".into()),
                qso_from: get("qso_from"),
                qso_to: get("qso_to"),
                expires: get("expires"),
            }
        })
        .collect())
}

pub fn import_certificate(cfg: &Cfg, file: &Path) -> Result<RunResult, SyncError> {
    std::fs::create_dir_all(&cfg.tqsl_dir).map_err(|e| SyncError(e.to_string()))?;
    run(
        &cfg.helper,
        &["import".to_string(), file.to_string_lossy().into_owned()],
        &tqsl_env(
            cfg,
            &[
                (
                    "TQSL_KEY_PASSWORD",
                    cfg.key_password.as_deref().unwrap_or(""),
                ),
                ("P12_PASSWORD", cfg.p12_password.as_deref().unwrap_or("")),
            ],
        ),
        Duration::from_secs(60),
    )
}

pub fn export_backup(
    cfg: &Cfg,
    out: &Path,
    p12_password: &str,
    call: Option<&str>,
) -> Result<RunResult, SyncError> {
    let Some(key) = cfg.key_password.as_deref() else {
        return Err(SyncError("TQSL_KEY_PASSWORD is not set".into()));
    };
    let mut args = vec!["export".to_string(), out.to_string_lossy().into_owned()];
    args.extend(call.map(str::to_string));
    run(
        &cfg.helper,
        &args,
        &tqsl_env(
            cfg,
            &[("TQSL_KEY_PASSWORD", key), ("P12_PASSWORD", p12_password)],
        ),
        Duration::from_secs(600),
    )
}
