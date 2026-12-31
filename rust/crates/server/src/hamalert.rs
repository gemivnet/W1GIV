//! The HamAlert feed (hamalert.org's telnet server, `w1giv_core::hamalert`): the operator's own alerts as spots, source
//! `hamalert`. Off until `HAMALERT_USERNAME` and `HAMALERT_PASSWORD` are set (the Settings page or the environment);
//! read again every `W1GIV_HAMALERT_POLL_MS` (15 s) while off, and on every connection, so a change on the page takes
//! effect without a restart. A login HamAlert refuses is not tried again until one of the two changes. Outbound only:
//! nothing listens. `W1GIV_HAMALERT_ADDR` (host:port) points it elsewhere, for tests.
//!
//! Part of the unit `spots`: it holds back with the other feeds.

use crate::spots::{Resolver, add, entity_of, held, mem, now_iso, now_ms, socket_error};
use crate::state::AppState;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use w1giv_core::hamalert::{self as core, Prompt, Reader};
use w1giv_core::spots::Source;

/// A HamAlert login: the account name (upper case, as its server takes it) and the password.
#[derive(Clone, PartialEq, Eq)]
struct Login {
    user: String,
    pass: String,
}

/// The login as the settings hold it now, or why there is none.
fn login(app: &AppState) -> Result<Login, &'static str> {
    let get = |k: &str| {
        app.settings
            .get(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let (Some(user), Some(pass)) = (get("HAMALERT_USERNAME"), get("HAMALERT_PASSWORD")) else {
        return Err("");
    };
    let user = user.to_uppercase();
    // a name of letters, digits, / and -; nothing that could end the line early or say another command
    let name_ok = (1..=32).contains(&user.len())
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'-');
    if !name_ok {
        return Err("the HamAlert username can hold only letters, digits, / and -");
    }
    if pass.len() > 128 || pass.chars().any(char::is_control) {
        return Err(
            "the HamAlert password cannot be sent: it holds a control character or is over 128 long",
        );
    }
    Ok(Login { user, pass })
}

fn ms(app: &AppState, name: &str, dflt: u64) -> Duration {
    // (never 0: an interval of 0 panics, a poll of 0 spins)
    Duration::from_millis(crate::spots::env_ms(app, name, dflt).max(1))
}

fn status(app: &AppState, f: impl FnOnce(&mut crate::spots::Status)) {
    f(mem(app).status.of(Source::Hamalert));
}

/// How a connection ended.
enum End {
    /// HamAlert said the login is wrong.
    Refused,
    /// The settings changed while it was up.
    Changed,
    Closed,
}

/// For as long as the server lives: connect while a login is set, again with a back-off.
pub async fn run(app: Arc<AppState>) {
    let first = crate::spots::env_ms(&app, "W1GIV_SPOTS_BACKOFF_MS", 5_000).max(1);
    let mut delay = first;
    let mut refused: Option<Login> = None;
    let mut cty = Resolver { cty: None };
    loop {
        while crate::owns::held(&app, "spots") {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let poll = ms(&app, "W1GIV_HAMALERT_POLL_MS", 15_000);
        let l = match login(&app) {
            Ok(l) if refused.as_ref() != Some(&l) => l,
            Ok(_) => {
                tokio::time::sleep(poll).await;
                continue;
            }
            Err(why) => {
                refused = None;
                status(&app, |s| {
                    let shown = !why.is_empty();
                    s.enabled = shown;
                    s.connected = false;
                    s.last_error = shown.then(|| why.to_string());
                });
                tokio::time::sleep(poll).await;
                continue;
            }
        };
        let addr = app
            .settings
            .var("W1GIV_HAMALERT_ADDR")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(core::ADDRESS)
            .to_string();
        status(&app, |s| {
            s.enabled = true;
            s.target = Some(addr.clone());
        });
        let mut opened = None;
        let end = connection(&app, &addr, &l, &mut cty, &mut opened).await;
        status(&app, |s| s.connected = false);
        match end {
            End::Refused => {
                status(&app, |s| {
                    s.last_error = Some(
                        "HamAlert refused the login: check the username and password in Settings"
                            .into(),
                    );
                });
                refused = Some(l);
                delay = first;
                continue;
            }
            End::Changed => {
                delay = first;
                continue;
            }
            End::Closed => {}
        }
        delay = if opened.is_some_and(|at: Instant| at.elapsed() > Duration::from_secs(300)) {
            first
        } else {
            (delay * 2).min(5 * 60_000)
        };
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

/// Where the login stands on one connection.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd)]
enum Step {
    Greeted,
    SentUser,
    SentPassword,
    AskedJson,
    Ready,
}

async fn connection(
    app: &Arc<AppState>,
    addr: &str,
    l: &Login,
    cty: &mut Resolver,
    opened: &mut Option<Instant>,
) -> End {
    let (host, port) = match addr.rsplit_once(':').map(|(h, p)| (h, p.parse::<u16>())) {
        Some((h, Ok(p))) if !h.is_empty() && p > 0 => (h.to_string(), p),
        _ => {
            status(app, |s| {
                s.last_error = Some(format!("not a host:port: {addr}"))
            });
            return End::Closed;
        }
    };
    let connecting = tokio::net::TcpStream::connect((host.clone(), port));
    let socket = tokio::select! {
        s = connecting => s,
        () = held(app) => return End::Closed,
    };
    let mut socket = match socket {
        Ok(s) => s,
        Err(e) => {
            let words = socket_error(&e, &host, port);
            status(app, |s| s.last_error = Some(words));
            return End::Closed;
        }
    };
    *opened = Some(Instant::now());
    let (mut read, mut write) = socket.split();
    let mut reader = Reader::default();
    let mut step = Step::Greeted;
    let mut buf = vec![0u8; 16_384];
    // the login has this long to be done
    let login_by = tokio::time::sleep(ms(app, "W1GIV_HAMALERT_LOGIN_MS", 30_000));
    let keep = ms(app, "W1GIV_HAMALERT_KEEPALIVE_MS", 30_000);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + keep, keep);
    tokio::pin!(login_by);
    let stop = held(app);
    tokio::pin!(stop);
    loop {
        let n = tokio::select! {
            n = read.read(&mut buf) => n,
            () = &mut login_by, if step < Step::Ready => {
                status(app, |s| s.last_error = Some("HamAlert did not finish the login".into()));
                return End::Closed;
            }
            _ = tick.tick() => {
                if login(app).as_ref() != Ok(l) {
                    return End::Changed;
                }
                // telnet NOP: keeps the line up through routers that drop quiet ones
                if write.write_all(&[0xff, 0xf1]).await.is_err() {
                    status(app, |s| s.last_error = Some("the connection closed".into()));
                    return End::Closed;
                }
                continue;
            }
            () = &mut stop => return End::Closed,
        };
        let n = match n {
            Ok(0) => {
                status(app, |s| {
                    s.last_error = Some("HamAlert closed the connection".into())
                });
                return End::Closed;
            }
            Ok(n) => n,
            Err(e) => {
                let words = socket_error(&e, &host, port);
                status(app, |s| s.last_error = Some(words));
                return End::Closed;
            }
        };
        let (lines, tail) = reader.feed(&buf[..n]);
        let mut say: Option<String> = None;
        for line in &lines {
            // (only before set/json went out: after it, an alert in the cluster format, whose comment strangers write, could
            // read like a refusal)
            if step < Step::AskedJson && core::refused(line) {
                return End::Refused;
            }
            if step == Step::AskedJson && core::accepted(line) {
                step = Step::Ready;
                status(app, |s| {
                    s.connected = true;
                    s.since = Some(now_iso());
                    s.last_error = None;
                    s.ok_at = Some(now_iso());
                });
            }
            if step >= Step::AskedJson && line.trim_start().starts_with('{') {
                cty.refresh(app).await;
                let c = cty.current();
                let of = |call: &str| entity_of(c.as_deref(), call);
                if let Some(spot) = core::parse_alert(line, now_ms(), &of) {
                    status(app, |s| s.ok_at = Some(now_iso()));
                    add(app, spot);
                }
            }
        }
        match (step, core::prompt(&tail)) {
            (Step::Greeted, Some(Prompt::Login)) => {
                step = Step::SentUser;
                say = Some(l.user.clone());
            }
            (Step::SentUser | Step::Greeted, Some(Prompt::Password)) => {
                step = Step::SentPassword;
                say = Some(l.pass.clone());
            }
            // asked for the name again: the password was not taken
            (Step::SentPassword, Some(Prompt::Login)) => return End::Refused,
            // anything else after the password, no refusal in it: logged in
            (Step::SentPassword, None) if !lines.is_empty() || !tail.is_empty() => {
                step = Step::AskedJson;
                say = Some("set/json".into());
            }
            _ => {}
        }
        if let Some(text) = say
            && write
                .write_all(format!("{text}\r\n").as_bytes())
                .await
                .is_err()
        {
            status(app, |s| s.last_error = Some("the connection closed".into()));
            return End::Closed;
        }
    }
}
