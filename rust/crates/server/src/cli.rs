//! The command line of `src/cli.ts` as subcommands of this program, for a container with no Node: the same words, the
//! same output, the same exit codes. Each runs on the data folder and settings the server uses, beside a running server
//! or without one; the locks in the log keep two runs apart.

use crate::alone::migrate;
use crate::log::{Log, qrz_from_of};
use crate::lotw::{self, Cfg, now_ms, tqsl, upload};
use crate::services::{clublog, common::Svc, hamqth, qrz, wrl};
use crate::state::{AppState, Options};
use crate::{db, routes};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use w1giv_core::config::Station;

// ── arguments ───────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Default, Debug)]
struct Args {
    flags: Vec<&'static str>,
    values: HashMap<&'static str, String>,
    files: Vec<String>,
}

impl Args {
    fn flag(&self, f: &str) -> bool {
        self.flags.contains(&f)
    }
    fn value(&self, v: &str) -> Option<&str> {
        self.values.get(v).map(String::as_str)
    }
}

/// `flags` take nothing, `values` take the next word; a value may have a short name.
fn parse(
    words: &[String],
    flags: &[&'static str],
    values: &[(&'static str, Option<&'static str>)],
    positional: &[&str],
) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = words.iter();
    let mut plain = false;
    while let Some(w) = it.next() {
        if plain || !w.starts_with('-') || w.len() == 1 {
            out.files.push(w.clone());
            continue;
        }
        if w == "--" {
            plain = true;
            continue;
        }
        let (name, joined) = match w.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ if !w.starts_with("--") && w.len() > 2 && w.is_char_boundary(2) => {
                (&w[..2], Some(w[2..].to_string()))
            }
            _ => (w.as_str(), None),
        };
        if let Some(f) = flags.iter().find(|f| **f == name && joined.is_none()) {
            out.flags.push(f);
        } else if let Some((long, _)) = values
            .iter()
            .find(|(long, short)| *long == name || *short == Some(name))
        {
            let v = match joined {
                Some(v) => v,
                None => it
                    .next()
                    .cloned()
                    .ok_or_else(|| format!("error: option '{long}' argument missing"))?,
            };
            out.values.insert(long, v);
        } else {
            return Err(format!("error: unknown option '{w}'"));
        }
    }
    if let Some(missing) = positional.get(out.files.len()) {
        return Err(format!("error: missing required argument '{missing}'"));
    }
    let many = positional.last().is_some_and(|p| *p == "files");
    if out.files.len() > positional.len() && !many {
        return Err(format!(
            "error: too many arguments. Expected {} arguments but got {}.",
            positional.len(),
            out.files.len()
        ));
    }
    Ok(out)
}

#[derive(Debug)]
enum Command {
    Inbox,
    Sync,
    Pull,
    Requeue,
    Upload,
    Import,
    Status,
    Qsos,
    Export,
    Stations,
    Reassign,
    QrzSync,
    ClublogSync,
    WrlSync,
    HamqthSync,
    ServiceStatus(&'static str),
    CertList,
    CertRequest,
    CertImport,
    CertBackup,
}

fn command(words: &[String]) -> Result<(Command, Args), String> {
    use Command::*;
    let first = words.first().map(String::as_str).unwrap_or_default();
    let rest = &words[words.len().min(1)..];
    let sub = rest.first().map(String::as_str).unwrap_or_default();
    let after = &rest[rest.len().min(1)..];
    let station = ("--station", Some("-s"));
    let unknown = |w: &str| format!("error: unknown command '{w}'");
    let service = |name: &'static str, run: Command, flags: &[&'static str], values: &[_]| match sub
    {
        "sync" => Ok((run, parse(after, flags, values, &[])?)),
        "status" => Ok((ServiceStatus(name), parse(after, &["--json"], &[], &[])?)),
        w => Err(unknown(w)),
    };
    let none: &[(&str, Option<&str>)] = &[];
    Ok(match first {
        "inbox" => (Inbox, parse(rest, &[], none, &[])?),
        "sync" => (Sync, parse(rest, &["--no-upload"], none, &[])?),
        "pull" => (Pull, parse(rest, &[], none, &[])?),
        "requeue" => (Requeue, parse(rest, &[], &[("--hours", None)], &[])?),
        "upload" => (Upload, parse(rest, &["--dry-run"], none, &[])?),
        "import" => (Import, parse(rest, &[], none, &["files"])?),
        "status" => (Status, parse(rest, &["--json"], none, &[])?),
        "qsos" => (
            Qsos,
            parse(
                rest,
                &[],
                &[station, ("--limit", Some("-n")), ("--call", None)],
                &[],
            )?,
        ),
        "export" => (Export, parse(rest, &[], &[station], &[])?),
        "stations" => (Stations, parse(rest, &[], none, &[])?),
        "reassign" => (Reassign, parse(rest, &["--allow-unassign"], none, &[])?),
        "qrz" => return service("qrz", QrzSync, &["--retry-errors"], &[station]),
        "clublog" => {
            return service(
                "clublog",
                ClublogSync,
                &["--retry-errors", "--allow-deletes"],
                &[],
            );
        }
        "wrl" => {
            return service("wrl", WrlSync, &["--retry-errors", "--allow-deletes"], &[]);
        }
        "hamqth" => {
            return service(
                "hamqth",
                HamqthSync,
                &["--retry-errors", "--allow-deletes", "--replace"],
                &[],
            );
        }
        "cert" => match sub {
            "list" => (CertList, parse(after, &[], none, &[])?),
            "request" => (CertRequest, parse(after, &[], none, &["out.tq5"])?),
            "import" => (CertImport, parse(after, &[], none, &["file"])?),
            "backup" => (CertBackup, parse(after, &[], none, &["out.p12"])?),
            w => return Err(unknown(w)),
        },
        w => return Err(unknown(w)),
    })
}

// ── the log ─────────────────────────────────────────────────────────────────────────────────────────────────────

struct Ctx {
    app: Arc<AppState>,
    stations: Vec<Station>,
    tz: Option<String>,
}

impl Ctx {
    /// `open()`: a log from a newer W1GIV is refused, an older one is copied aside and brought up to date.
    fn open(&self) -> anyhow::Result<Connection> {
        let qrz_from = self.app.settings.var("QRZ_FROM");
        let cx = migrate::Ctx {
            stations: &self.stations,
            tz: self.tz.as_deref(),
            now_ms: now_ms(),
            qrz_from,
            version: &self.app.version,
        };
        let (c, backup) = migrate::open_log(&self.app.db.path, &cx)?;
        crate::alone::say_backup(backup);
        Ok(c)
    }

    /// `openToChange()`: for a command that may file, delete or upload QSOs by their station.
    fn open_to_change(&self) -> anyhow::Result<Connection> {
        let c = self.open()?;
        if let Some(why) = Svc::new(&self.app, &c).no_stations() {
            anyhow::bail!(why);
        }
        Ok(c)
    }

    fn log<'a>(&'a self, c: &'a Connection) -> Log<'a> {
        Log::new(
            c,
            &self.stations,
            self.tz.as_deref(),
            now_ms(),
            qrz_from_of(self.app.settings.var("QRZ_FROM")),
        )
    }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn out(text: &str) -> anyhow::Result<()> {
    let mut o = std::io::stdout().lock();
    writeln!(o, "{text}")?;
    Ok(())
}

fn ended(ok: bool) -> i32 {
    if ok { 0 } else { 1 }
}

/// Runs what `words` say; the exit code.
pub async fn run(words: Vec<String>) -> i32 {
    if let Some("--version" | "-V") = words.first().map(String::as_str) {
        let version = Options::from_env(true).map(|o| AppState::new(&o).version.clone());
        return match version {
            Ok(v) => ended(out(&v).is_ok()),
            Err(e) => fail(&e),
        };
    }
    if let Some(help) = crate::cli_help::wanted(&words) {
        if help.asked {
            return ended(out(help.text).is_ok());
        }
        eprintln!("{}", help.text);
        return 1;
    }
    let (cmd, args) = match command(&words) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let app = match Options::from_env(true) {
        Ok(o) => AppState::new(&o),
        Err(e) => return fail(&e),
    };
    // everything here blocks: the database, the certificate helper, the services
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || execute(&handle, app, cmd, args))
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
        .unwrap_or_else(|e| fail(&e))
}

fn fail(e: &anyhow::Error) -> i32 {
    eprintln!("w1giv: {e}");
    1
}

fn execute(
    handle: &tokio::runtime::Handle,
    app: Arc<AppState>,
    cmd: Command,
    args: Args,
) -> anyhow::Result<i32> {
    use Command::*;
    let Some(stations) = app.stations() else {
        anyhow::bail!(
            "{} cannot be read as station profiles: fix it and try again",
            app.stations_path.display()
        );
    };
    let cx = Ctx {
        tz: app.tz(),
        stations,
        app,
    };
    let app = &cx.app;
    let cfg = Cfg::load(app);
    let lotw_error = |e: lotw::report::SyncError| anyhow::anyhow!("{}", e.0);
    let log_error = |e: crate::log::LogError| anyhow::anyhow!("{}", e.message());
    match cmd {
        Inbox => {
            let c = cx.open_to_change()?;
            let found = lotw::inbox::process_inbox(&cfg, &cx.log(&c)).map_err(lotw_error)?;
            let list: Vec<Value> = found
                .iter()
                .map(|r| json!({ "file": r.file, "ok": r.ok, "detail": r.detail }))
                .collect();
            out(&pretty(&list.into()))?;
        }
        Sync => {
            drop(cx.open_to_change()?);
            let upload = !args.flag("--no-upload");
            use lotw::job::Outcome;
            let done = lotw::job::run_sync(app, Some(upload), upload::By::Hand)
                .map_err(|e| anyhow::anyhow!(e))?;
            let (v, ok) = match done {
                Outcome::Done(v, ok, _) => (v, ok),
                Outcome::Lost(Ok(v)) => {
                    let ok = v["ok"].as_bool().unwrap_or(false);
                    (v, ok)
                }
                Outcome::Lost(Err(e)) | Outcome::Failed(e) => anyhow::bail!(e),
            };
            out(&pretty(&v))?;
            return Ok(ended(ok));
        }
        Pull | Upload => {
            let c = cx.open_to_change()?;
            let log = cx.log(&c);
            if !log.try_lock("sync", 120).map_err(log_error)? {
                anyhow::bail!("another sync is running (lock in the state table)");
            }
            let _lock = crate::locks::Guard::new(&c, "sync");
            if matches!(cmd, Pull) {
                let got = upload::pull(&cfg, &log).map_err(lotw_error)?;
                out(&pretty(&got.json()))?;
            } else {
                let dry = args.flag("--dry-run");
                let sent = upload::upload_or_count(&cfg, &log, &cx.stations, upload::By::Hand, dry)
                    .map_err(lotw_error)?;
                let list: Vec<Value> = sent.iter().map(upload::UploadSummary::json).collect();
                out(&pretty(&list.into()))?;
                return Ok(ended(sent.iter().all(|u| u.ok)));
            }
        }
        Requeue => {
            let hours = match args.value("--hours").unwrap_or("48").trim() {
                "" => 0.0,
                h => h
                    .parse::<f64>()
                    .ok()
                    .filter(|h| h.is_finite())
                    .ok_or_else(|| anyhow::anyhow!("Invalid time value"))?,
            };
            let c = cx.open()?;
            let n = cx.log(&c).requeue_stuck(hours as i64).map_err(log_error)?;
            out(&format!("{n} QSOs queued again"))?;
        }
        Import => {
            let c = cx.open_to_change()?;
            let log = cx.log(&c);
            for f in &args.files {
                let bytes = std::fs::read(f).map_err(|e| unread(&e, f))?;
                let base = Path::new(f)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let done = crate::importer::import_adif(&log, &bytes, &format!("import:{base}"))
                    .map_err(log_error)?;
                out(&w1giv_core::jsutil::to_json(&done)?)?;
            }
        }
        Status => {
            drop(cx.open()?);
            let reply = handle
                .block_on(routes::status::status(app))
                .ok_or_else(|| anyhow::anyhow!("the status cannot be read"))?;
            let v: Value = serde_json::from_slice(&reply.body)?;
            if args.flag("--json") {
                out(&pretty(&v))?;
            } else {
                out(&render_status(&v))?;
            }
        }
        Qsos => {
            let c = cx.open()?;
            let limit = args.value("--limit").unwrap_or("20").trim();
            let limit = limit
                .parse::<i64>()
                .map_err(|_| anyhow::anyhow!("--limit must be a whole number"))?;
            let rows = db::qsos(&c, &filter(&args, Some(limit)))?;
            out(&render_qsos(&rows))?;
        }
        Export => {
            let c = cx.open()?;
            let mut rows = db::qsos(&c, &filter(&args, None))?;
            rows.reverse();
            let damaged: Vec<i64> = rows
                .iter()
                .filter(|r| !r.readable())
                .map(|r| r.id)
                .collect();
            if !damaged.is_empty() {
                anyhow::bail!("nothing exported: {}", db::damaged_words(&damaged));
            }
            let records: Vec<_> = rows.iter().map(db::QsoRow::full_fields).collect();
            let mut o = std::io::stdout().lock();
            o.write_all(w1giv_core::adif::write_adif(&records, "w1giv").as_bytes())?;
            o.flush()?;
        }
        Stations => {
            let path = tqsl::write_station_data(&cfg, &cx.stations, &[]).map_err(lotw_error)?;
            for s in &cx.stations {
                let date =
                    |d: &Option<String>, open: &str| d.clone().unwrap_or_else(|| open.to_string());
                let uploads = if s.upload {
                    format!(
                        "uploads as TQSL location \"{}\"",
                        s.tqsl_location.as_deref().unwrap_or("undefined")
                    )
                } else {
                    "archive, no upload".into()
                };
                out(&format!(
                    "{} {} {}  {}  {} to {}  {uploads}",
                    pad_end(&s.id, 10),
                    s.callsign,
                    s.grid,
                    s.name,
                    date(&s.from, "…"),
                    date(&s.to, "now")
                ))?;
            }
            out(&format!("TQSL station locations: {}", path.display()))?;
        }
        Reassign => {
            let c = cx.open_to_change()?;
            let (changed, _) = cx
                .log(&c)
                .reassign_with(args.flag("--allow-unassign"))
                .map_err(log_error)?;
            out(&format!("{changed} QSOs changed station or upload state"))?;
        }
        QrzSync => {
            if app.qrz_logbooks().is_empty() {
                anyhow::bail!(
                    "no QRZ logbook is linked: set QRZ_LOGBOOKS (stationId=APIKEY, comma separated)"
                );
            }
            let c = cx.open_to_change()?;
            let v = qrz::qrz_sync(
                &Svc::new(app, &c),
                &qrz::RunOpts {
                    station: args.value("--station").map(str::to_string),
                    retry_errors: args.flag("--retry-errors"),
                    delay_ms: None,
                    cap: None,
                },
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            return service_done(&v);
        }
        ClublogSync => {
            if app
                .settings
                .get("CLUBLOG_TOKEN")
                .is_none_or(|t| t.trim().is_empty())
            {
                anyhow::bail!("Club Log is not linked: set CLUBLOG_TOKEN");
            }
            let c = cx.open_to_change()?;
            let v = clublog::clublog_sync(
                &Svc::new(app, &c),
                &clublog::RunOpts {
                    retry_errors: args.flag("--retry-errors"),
                    allow_deletes: args.flag("--allow-deletes"),
                    manual: true,
                    gap_ms: None,
                    cap: None,
                },
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            return service_done(&v);
        }
        WrlSync => {
            let c = cx.open_to_change()?;
            let v = wrl::wrl_sync(
                &Svc::new(app, &c),
                &wrl::RunOpts {
                    retry_errors: args.flag("--retry-errors"),
                    allow_deletes: args.flag("--allow-deletes"),
                    manual: true,
                    file_at: None,
                    gap_ms: None,
                },
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            return service_done(&v);
        }
        HamqthSync => {
            let c = cx.open_to_change()?;
            let v = hamqth::hamqth_sync(
                &Svc::new(app, &c),
                &hamqth::RunOpts {
                    retry_errors: args.flag("--retry-errors"),
                    allow_deletes: args.flag("--allow-deletes"),
                    replace: args.flag("--replace"),
                    manual: true,
                    checks: Some(hamqth::CHECKS),
                    whole_at: None,
                    gap_ms: None,
                },
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            return service_done(&v);
        }
        ServiceStatus(name) => {
            drop(cx.open()?);
            let reply = handle
                .block_on(routes::services::status(app, &format!("/api/{name}")))
                .ok_or_else(|| anyhow::anyhow!("the status cannot be read"))?;
            let mut v: Value = serde_json::from_slice(&reply.body)?;
            // this is not the process that would be running one
            if v.get("running").is_some() {
                v["running"] = false.into();
            }
            if args.flag("--json") {
                out(&pretty(&v))?;
            } else {
                for line in service_lines(name, &v) {
                    out(&line)?;
                }
            }
        }
        CertList => {
            let list = handle
                .block_on(routes::status::certificates(app))
                .ok_or_else(|| anyhow::anyhow!("the certificates cannot be read"))?
                .map_err(|e| anyhow::anyhow!(e))?;
            out(&pretty(&list))?;
        }
        CertRequest => return cert_request(&cx, &cfg, &args.files[0]),
        CertImport => {
            let r =
                tqsl::import_certificate(&cfg, Path::new(&args.files[0])).map_err(lotw_error)?;
            return passed_on(&r);
        }
        CertBackup => {
            // the one the app stored counts, as the TypeScript program's environment holds it
            let Some(pass) = app
                .settings
                .effective("P12_PASSWORD")
                .filter(|p| !p.is_empty())
            else {
                anyhow::bail!("P12_PASSWORD is not set");
            };
            let r = tqsl::export_backup(&cfg, Path::new(&args.files[0]), &pass, None)
                .map_err(lotw_error)?;
            return passed_on(&r);
        }
    }
    Ok(0)
}

/// What Node says of a file it cannot open.
fn unread(e: &std::io::Error, path: &str) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        anyhow::anyhow!("ENOENT: no such file or directory, open '{path}'")
    } else {
        anyhow::anyhow!("{e}, open '{path}'")
    }
}

fn filter(args: &Args, limit: Option<i64>) -> db::QsoFilter {
    db::QsoFilter {
        station: args
            .value("--station")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        call: args
            .value("--call")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        limit,
        ..Default::default()
    }
}

fn service_done(v: &Value) -> anyhow::Result<i32> {
    out(&pretty(v))?;
    Ok(ended(v["ok"].as_bool().unwrap_or(false)))
}

/// The helper's own words and exit code.
fn passed_on(r: &tqsl::RunResult) -> anyhow::Result<i32> {
    std::io::stdout().write_all(r.stdout.as_bytes())?;
    std::io::stderr().write_all(r.stderr.as_bytes())?;
    Ok(r.code)
}

/// The fields come from CRQ_* variables: never from arguments, which others on the machine can read.
fn cert_request(cx: &Ctx, cfg: &Cfg, file: &str) -> anyhow::Result<i32> {
    let e = |k: &str| cx.app.settings.var(k).filter(|v| !v.is_empty());
    let need = [
        "CRQ_CALL",
        "CRQ_NAME",
        "CRQ_ADDR1",
        "CRQ_CITY",
        "CRQ_STATE",
        "CRQ_ZIP",
        "CRQ_EMAIL",
        "CRQ_NOT_BEFORE",
    ];
    let missing: Vec<&str> = need.into_iter().filter(|k| e(k).is_none()).collect();
    if !missing.is_empty() {
        anyhow::bail!("missing {}", missing.join(", "));
    }
    let Some(pass) = cfg.key_password.clone().filter(|p| !p.is_empty()) else {
        anyhow::bail!("TQSL_KEY_PASSWORD is not set");
    };
    std::fs::create_dir_all(&cfg.tqsl_dir)?;
    let var = |k: &str| cx.app.settings.var(k);
    let dxcc = w1giv_core::jsutil::number(var("CRQ_DXCC").unwrap_or("291"));
    let dxcc = serde_json::to_value(w1giv_core::jsutil::Num(dxcc))?;
    let dxcc = if dxcc.is_null() {
        "NaN".to_string()
    } else {
        dxcc.to_string()
    };
    let mut env: Vec<(&str, &str)> = need
        .into_iter()
        .map(|k| (k, var(k).unwrap_or("")))
        .collect();
    env.extend([
        ("CRQ_ADDR2", var("CRQ_ADDR2").unwrap_or("")),
        ("CRQ_COUNTRY", var("CRQ_COUNTRY").unwrap_or("USA")),
        ("CRQ_DXCC", dxcc.as_str()),
        ("CRQ_NOT_AFTER", var("CRQ_NOT_AFTER").unwrap_or("")),
        ("TQSL_KEY_PASSWORD", pass.as_str()),
    ]);
    let r = tqsl::run(
        &cfg.helper,
        &[
            "request".to_string(),
            PathBuf::from(file).display().to_string(),
        ],
        &tqsl::tqsl_env(cfg, &env),
        std::time::Duration::from_secs(600),
    )
    .map_err(|e| anyhow::anyhow!("{}", e.0))?;
    passed_on(&r)
}

// ── plain-text views (`src/render.ts`) ──────────────────────────────────────────────────────────────────────────

/// `String.length`.
fn width(s: &str) -> usize {
    s.encode_utf16().count()
}

fn pad_end(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(width(s))))
}

fn pad_start(s: &str, w: usize) -> String {
    format!("{}{s}", " ".repeat(w.saturating_sub(width(s))))
}

fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let head: Vec<String> = head.iter().map(|h| h.to_string()).collect();
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            std::iter::once(&head)
                .chain(rows)
                .map(|r| r.get(i).map_or(0, |c| width(c)))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |r: &Vec<String>| {
        r.iter()
            .enumerate()
            .map(|(i, c)| {
                if i == 0 {
                    pad_end(c, w[i])
                } else {
                    pad_start(c, w[i])
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let mut all = vec![
        line(&head),
        w.iter()
            .map(|n| "─".repeat(*n))
            .collect::<Vec<_>>()
            .join("  "),
    ];
    all.extend(rows.iter().map(line));
    all.join("\n")
}

/// `${v}`, with `??` for what is null or missing.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn head_of(v: &Value, n: usize) -> String {
    text(v).chars().take(n).collect()
}

fn render_status(s: &Value) -> String {
    let rows: Vec<Vec<String>> = s["stations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let n = |k: &str| x[k].as_i64().unwrap_or(0);
            vec![
                format!("{} ({})", text(&x["station"]), text(&x["name"])),
                n("total").to_string(),
                head_of(&x["first"], 10),
                head_of(&x["last"], 10),
                n("in_lotw").to_string(),
                n("confirmed").to_string(),
                (n("to_upload") + n("uploaded")).to_string(),
                n("not_for_upload").to_string(),
            ]
        })
        .collect();
    let mut lines = vec![
        table(
            &[
                "Station",
                "QSOs",
                "First",
                "Last",
                "In LoTW",
                "Confirmed",
                "To upload",
                "Held",
            ],
            &rows,
        ),
        String::new(),
    ];
    match s["certificates"].as_array() {
        Some(list) if list.is_empty() => lines.push("Certificate: none installed".into()),
        Some(list) => lines.push(
            list.iter()
                .map(|c| {
                    let more = |k: &str, words: &str| match c[k].as_str() {
                        Some(v) if !v.is_empty() => format!("{words}{v}"),
                        _ => String::new(),
                    };
                    format!(
                        "Certificate: {} {}{}{}",
                        text(&c["call"]),
                        text(&c["status"]),
                        more("expires", ", expires "),
                        more("qsoFrom", ", QSOs from ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        None => lines.push(format!(
            "Certificate: {}",
            text(&s["certificates"]["error"])
        )),
    }
    let mark = |k: &str| s["watermarks"][k].as_str().unwrap_or("never").to_string();
    lines.push(format!(
        "LoTW watermarks: QSOs since {}, QSLs since {}",
        mark("qsos"),
        mark("qsls")
    ));
    let last = &s["lastSync"];
    if !last.is_null() {
        let how = if last["ok"].as_bool() == Some(true) {
            "ok".to_string()
        } else {
            format!("FAILED {}", text(&last["error"]))
        };
        lines.push(format!("Last sync: {} {how}", text(&last["finished"])));
    }
    lines.join("\n")
}

fn render_qsos(rows: &[db::QsoRow]) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let lotw = if r.lotw_qsl != 0 {
                "confirmed"
            } else {
                match r.lotw_status.as_str() {
                    "new" => "to upload",
                    "uploaded" => "uploaded",
                    "in_lotw" => "in LoTW",
                    "not_for_upload" => "held (archive or unassigned)",
                    other => other,
                }
            };
            let mode = if r.submode.is_empty() {
                &r.mode
            } else {
                &r.submode
            };
            vec![
                r.ts.replacen('T', " ", 1).chars().take(16).collect(),
                r.call.clone(),
                r.band.clone(),
                mode.clone(),
                r.station.clone(),
                lotw.to_string(),
            ]
        })
        .collect();
    table(
        &["Time (UTC)", "Call", "Band", "Mode", "Station", "LoTW"],
        &cells,
    )
}

/// The lines of `w1giv <service> status`.
fn service_lines(name: &str, s: &Value) -> Vec<String> {
    let n = |v: &Value| v.as_i64().unwrap_or(0);
    let mut lines = vec![];
    if name == "qrz" {
        for b in s["stations"].as_array().into_iter().flatten() {
            let c = &b["counts"];
            let mut line = if b["linked"].as_bool() == Some(true) {
                let book = match b["book"]["callsign"].as_str() {
                    Some(call) if !call.is_empty() => format!(" book {call}"),
                    _ => String::new(),
                };
                let skipped = match n(&c["skip"]) {
                    0 => String::new(),
                    k => format!(", {k} skipped"),
                };
                format!(
                    "linked ({}){book}  {} uploaded, {} confirmed, {} to upload, {} refused{skipped}",
                    text(&b["keyHint"]),
                    n(&c["uploaded"]),
                    n(&c["confirmed"]),
                    n(&c["new"]),
                    n(&c["error"])
                )
            } else {
                "not linked: add its API key to QRZ_LOGBOOKS".to_string()
            };
            if !b["lastRun"].is_null() {
                let at = head_of(&b["lastRun"]["at"], 16).replacen('T', " ", 1);
                line.push_str(&format!("  last run {at}"));
                if let Some(e) = b["lastError"].as_str().filter(|e| !e.is_empty()) {
                    line.push_str(&format!(": {e}"));
                }
            }
            lines.push(format!("{} {line}", pad_end(&text(&b["station"]), 10)));
        }
        // `console.log` of nothing at all prints no line
        return lines;
    }
    let (title, unlinked, refused, credential) = match name {
        "clublog" => (
            "Club Log",
            "not linked: set CLUBLOG_TOKEN",
            "tokenRefused",
            "the token",
        ),
        "wrl" => (
            "World Radio League",
            "not linked: set WRL_API_KEY",
            "keyRefused",
            "the API key",
        ),
        _ => (
            "HamQTH",
            "not linked: set HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD",
            "loginRefused",
            "the login",
        ),
    };
    if s["linked"].as_bool() != Some(true) {
        return vec![unlinked.into()];
    }
    let c = &s["counts"];
    let calls = || {
        let all: Vec<String> = s["calls"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .collect();
        all.join(", ")
    };
    let sums = format!(
        "{} uploaded, {} {}, {} refused",
        n(&c["uploaded"]),
        n(&c["waiting"]),
        "to upload",
        n(&c["error"])
    );
    lines.push(match name {
        "clublog" => {
            let deletes = match n(&s["pendingDeletes"]) {
                0 => String::new(),
                k => format!(", {k} to delete"),
            };
            format!(
                "linked ({}) {}  {sums}, {} matched{deletes}",
                text(&s["tokenHint"]),
                calls(),
                n(&c["matched"])
            )
        }
        "wrl" => format!("linked  {sums}"),
        _ => format!(
            "linked ({}) {}  {sums}, {} in the other log",
            text(&s["login"]),
            calls(),
            n(&c["matched"])
        ),
    });
    if s[refused].as_bool() == Some(true) {
        lines.push(format!(
            "{title} refused {credential}: automatic runs are stopped until it changes"
        ));
    }
    if let Some(t) = s["holdUntil"].as_str().filter(|t| !t.is_empty()) {
        lines.push(format!("{title} asked to wait until {t}"));
    }
    let last = &s["lastRun"];
    if !last.is_null() {
        let at = head_of(&last["finished"], 16).replacen('T', " ", 1);
        let error = match last["error"].as_str() {
            Some(e) if !e.is_empty() => format!(": {e}"),
            _ => String::new(),
        };
        lines.push(format!("last run {at}{error}"));
    }
    lines
}
