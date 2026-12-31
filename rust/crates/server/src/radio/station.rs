//! The station app's side of the server (`src/features/station.ts` and `src/idle.ts`): pairing it, what it reports, what
//! it should run and whether now is a moment to update itself. Tokens are stored as the TypeScript server stores them
//! (the SHA-256 of the token, in hex), so an app stays paired whichever server answers.

use super::{Fail, R, clock_ms, column, db, real_ms};
use crate::state::AppState;
use aes_gcm::aead::OsRng;
use aes_gcm::aead::rand_core::RngCore;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use w1giv_core::adif::iso_ms;
use w1giv_core::jsutil::{self, Num};
use w1giv_core::log::{iso_from_ms, js_string};
use w1giv_core::rigs::stringify;
use w1giv_core::station as rules;

const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_MS: i64 = 30 * 60_000;
const ONLINE_MS: i64 = 120_000;
const IDLE_AFTER_MS: f64 = 30.0 * 60_000.0;

pub const NOT_PAIRED: &str =
    "this station computer is not paired with this server (or was unpaired): pair it again";
pub const BUSY: &str = "the log is in use by another program; try again in a moment";

/// What a station route answers.
pub type Answer = (u16, Value);

fn error(status: u16, m: impl Into<String>) -> Answer {
    (status, json!({ "error": m.into() }))
}

/// `new Date().toISOString()` (not the frozen clock of the tests of other things).
fn now() -> String {
    iso_from_ms(real_ms())
}

/// How long a request's write waits for a busy log.
const WRITE_WAIT: Duration = Duration::from_secs(2);

/// One write of a request (tried again for a moment), or the answer that says why there is none.
pub fn write<T>(
    app: &AppState,
    f: impl Fn(&Connection) -> Result<T, crate::digital::Fail>,
) -> Result<T, Fail> {
    match crate::digital::write_until(app, Instant::now() + WRITE_WAIT, f) {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(Fail::Refused(BUSY.into())),
        Err(e) => Err(Fail::Other(e.to_string())),
    }
}

fn event(c: &Connection, kind: &str, ok: bool, summary: &str) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO events (at, kind, ok, summary, detail) VALUES (?, ?, ?, ?, NULL)",
        rusqlite::params![now(), kind, i64::from(ok), summary],
    )
}

/// The station app's `audio` job: state and detail.
fn audio_job(jobs: Option<&Value>) -> Option<(String, String)> {
    let j = jobs?.get("audio")?;
    let t = |k: &str| {
        j.get(k)
            .and_then(Value::as_str)
            .map(|v| jsutil::slice16(v, 0, 300))
    };
    Some((t("state")?, t("detail").unwrap_or_default()))
}

fn state_of(a: &(String, String)) -> &str {
    &a.0
}

/// End, band, forward power and SWR of the last transmission.
type LastTx = (i64, Option<String>, Option<f64>, Option<f64>);

/// "Receive audio: restarting: no receive audio for 46 s. Last transmission ended 01:25:58 UTC, 40M, 33.3 W, SWR 1.0."
fn audio_event(c: &Connection, state: &str, detail: &str) -> rusqlite::Result<String> {
    let last: Option<LastTx> = c
        .query_row(
            "SELECT end, band, fwd, swr FROM perf_tx ORDER BY end DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .unwrap_or(None);
    let tx = match last {
        Some((end, band, fwd, swr)) => format!(
            " Last transmission ended {}, {}{}{}.",
            jsutil::slice16(&w1giv_core::log::iso_from_ms(end), 0, 19).replace('T', " ") + " UTC",
            band.unwrap_or_else(|| "band unknown".into()),
            fwd.map(|f| format!(", {f:.1} W")).unwrap_or_default(),
            swr.map(|s| format!(", SWR {s:.1}")).unwrap_or_default()
        ),
        None => " No transmission logged yet.".into(),
    };
    Ok(format!(
        "Receive audio: {state}{}.{tx}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// `String(b.k ?? '')`.
fn said(b: &Map<String, Value>, k: &str) -> String {
    match b.get(k) {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

/// A paired station computer.
#[derive(Debug, Clone)]
pub struct Agent {
    pub id: i64,
    pub name: String,
    pub platform: Option<String>,
    pub host: Option<String>,
    /// As it last said.
    pub version: Option<String>,
}

/// The token of `Authorization: Bearer <token>`: `^Bearer\s+([\w-]{20,})$`.
fn bearer(header: &str) -> Option<&str> {
    let rest = header.strip_prefix("Bearer")?;
    let token = rest.trim_start_matches(w1giv_core::rigs::is_space);
    (token.len() < rest.len()
        && token.len() >= 20
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
    .then_some(token)
}

/// `agentOf`: the computer a request comes from, or None when there is no token or a wrong one.
pub fn agent_of(app: &AppState, authorization: Option<&str>) -> R<Option<Agent>> {
    let Some(token) = authorization.and_then(bearer) else {
        return Ok(None);
    };
    let want = hash(token);
    let row = db(app)?
        .query_row(
            "SELECT id, name, platform, host, token_hash, version FROM station_agents WHERE token_hash = ?",
            [hex(&want)],
            |r| {
                Ok((
                    Agent {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        platform: r.get(2)?,
                        host: r.get(3)?,
                        version: r.get(5)?,
                    },
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    Ok(row.and_then(|(a, stored)| same(stored.as_bytes(), hex(&want).as_bytes()).then_some(a)))
}

/// What only the station app sends.
pub const HELPER_PATHS: [&str; 4] = [
    "/api/wsjtx/audio",
    "/api/noise/audio",
    "/api/vna/agent",
    "/api/vna/agent/result",
];

/// `helperRefused`: whether a request to one of them comes from somebody else than a paired computer. Without a paired
/// one (the old scripts) they stay open.
pub fn helper_refused(app: &AppState, authorization: Option<&str>) -> R<bool> {
    if agent_of(app, authorization)?.is_some() {
        return Ok(false);
    }
    Ok(db(app)?
        .query_row("SELECT 1 FROM station_agents LIMIT 1", [], |_| Ok(()))
        .optional()?
        .is_some())
}

/// `newPairCode`.
pub fn pair_code(app: &AppState) -> R<Answer> {
    let mut random = [0u8; 8];
    OsRng.fill_bytes(&mut random);
    let code: String = random
        .iter()
        .map(|b| char::from(CODE_ALPHABET[usize::from(b & 31)]))
        .collect();
    let expires = iso_from_ms(real_ms() + CODE_MS);
    write(app, |c| {
        c.execute(
            "DELETE FROM station_pair_codes WHERE expires_at < ?",
            [now()],
        )?;
        c.execute(
            "INSERT INTO station_pair_codes (code, expires_at) VALUES (?, ?)",
            [&code, &expires],
        )?;
        Ok(())
    })?;
    Ok((
        200,
        json!({ "code": format!("{}-{}", &code[..4], &code[4..]), "expiresAt": expires }),
    ))
}

/// `pair`: a code for a token. The code works once; the token is shown only here.
pub fn pair(app: &AppState, b: &Map<String, Value>) -> R<Answer> {
    let code: String = said(b, "code")
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .collect();
    let mut random = [0u8; 32];
    OsRng.fill_bytes(&mut random);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let host = jsutil::slice16(&said(b, "host"), 0, 80);
    let name = jsutil::slice16(jsutil::trim(&said(b, "name")), 0, 60);
    let name = [name, host.clone()]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| "Station computer".into());
    let platform = jsutil::slice16(&said(b, "platform"), 0, 20);
    let version = jsutil::slice16(&said(b, "version"), 0, 40);
    let made = write(app, |c| {
        // the code is looked for and used up in one go: it works once
        let found: Option<String> = c
            .query_row(
                "SELECT code FROM station_pair_codes WHERE code = ? AND expires_at >= ?",
                [&code, &now()],
                |r| r.get(0),
            )
            .optional()?;
        if found.is_none() {
            return Ok(None);
        }
        c.execute("DELETE FROM station_pair_codes WHERE code = ?", [&code])?;
        c.execute(
            "INSERT INTO station_agents (name, token_hash, created_at, platform, host, version) VALUES (?, ?, ?, ?, ?, ?)",
            rusqlite::params![name, hex(&hash(&token)), now(), platform, host, version],
        )?;
        let id = c.last_insert_rowid();
        event(
            c,
            "station",
            true,
            &format!("station computer paired: {name}"),
        )?;
        Ok(Some(id))
    })?;
    Ok(match made {
        Some(id) => (200, json!({ "id": id, "token": token, "name": name })),
        None => error(
            403,
            "that pairing code is wrong or has expired: make a new one on the Station page",
        ),
    })
}

/// `stationIdle`: nothing is set to transmit and nothing went out in the last half hour.
pub fn idle(app: &AppState) -> Value {
    let now = clock_ms(app) as f64;
    let (mut transmitting, mut enabled) = (false, false);
    if let Some(hub) = app.radio.wsjtx() {
        hub.look(|i, _| {
            for k in i.listed() {
                let x = &i.slots[k].inst;
                if let Some(s) = x.status.as_ref().filter(|_| now - x.last_seen < 20_000.0) {
                    transmitting |= s.transmitting;
                    enabled |= s.tx_enabled;
                }
            }
        });
    }
    let answer = |idle: bool, reason: String, last: Option<String>| json!({ "idle": idle, "reason": reason, "lastTx": last });
    #[allow(clippy::cast_possible_truncation)]
    if transmitting {
        return answer(
            false,
            "WSJT-X is transmitting".into(),
            Some(iso_from_ms(now as i64)),
        );
    }
    if enabled {
        return answer(false, "WSJT-X has Enable Tx on".into(), None);
    }
    let c = db(app).ok();
    let mut end: Option<f64> = c.as_ref().and_then(|c| {
        c.query_row("SELECT MAX(end) m FROM perf_tx", [], |r| {
            r.get::<_, Option<f64>>(0)
        })
        .ok()
        .flatten()
    });
    // an SSTV picture keys the radio outside WSJT-X: its start, plus the longest picture sent
    let sent = c
        .as_ref()
        .and_then(|c| {
            c.query_row(
                "SELECT MAX(at) m FROM sstv_images WHERE dir = 'tx'",
                [],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
        })
        .and_then(|at| iso_ms(&at))
        .map(|at| (at + 4 * 60_000) as f64);
    if let Some(sent) = sent
        && end.is_none_or(|e| e == 0.0 || sent > e)
    {
        end = Some(sent);
    }
    let end = end.filter(|e| *e != 0.0);
    #[allow(clippy::cast_possible_truncation)]
    let last = end.map(|e| iso_from_ms(e as i64));
    let minutes = |e: f64| jsutil::number_to_string(jsutil::round((now - e) / 60_000.0));
    match end {
        Some(e) if now - e < IDLE_AFTER_MS => {
            answer(false, format!("transmitted {} min ago", minutes(e)), last)
        }
        Some(e) => answer(
            true,
            format!("nothing transmitted for {} min", minutes(e)),
            last,
        ),
        None => answer(true, "nothing transmitted yet".into(), None),
    }
}

/// `udpTarget`.
fn udp(app: &AppState) -> Value {
    let port = app
        .settings
        .var("W1GIV_WSJTX_PORT")
        .map_or(2237.0, jsutil::number);
    let port = if port.fract() == 0.0 && port > 0.0 && port < 65_536.0 {
        port
    } else {
        2237.0
    };
    let host = app
        .settings
        .effective("W1GIV_WSJTX_ADVERTISE")
        .filter(|h| !h.is_empty());
    json!({ "host": host, "port": Num(port) })
}

/// A stored JSON column; what does not parse is a failure, never a default.
fn stored(text: &str) -> Result<Value, Fail> {
    jsutil::js_value(text).ok_or_else(|| Fail::Other("what is stored cannot be read".into()))
}

/// `hello`: the app's report is kept, and it is told what to run.
pub fn hello(app: &AppState, agent: &Agent, b: Map<String, Value>) -> R<Answer> {
    let devices = match b.get("devices") {
        Some(d @ (Value::Object(_) | Value::Array(_))) => d.clone(),
        _ => json!({}),
    };
    let version = jsutil::slice16(&said(&b, "version"), 0, 40);
    let keep = |k: &str, was: &Option<String>| match b.get(k) {
        None | Some(Value::Null) => was.clone().unwrap_or_default(),
        Some(v) => js_string(v),
    };
    let platform = jsutil::slice16(&keep("platform", &agent.platform), 0, 20);
    let host = jsutil::slice16(&keep("host", &agent.host), 0, 80);
    // read and written in one go: the page may be changing the config
    let done = write(app, |c| {
        let row: Option<(Option<String>, Option<String>)> = c
            .query_row(
                "SELECT config, report FROM station_agents WHERE id = ?",
                [agent.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (config, prev) = row.unwrap_or_default();
        let config = config
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "{}".into());
        let config = match stored(&config)
            .and_then(|c| rules::auto_config(&c, &devices).map_err(Fail::Other))
        {
            Ok(c) => c,
            Err(e) => return Ok(Err(e)),
        };
        // a short hello (between full reports) keeps what the last full one said
        let mut report = match prev.filter(|p| !p.is_empty()).map(|p| stored(&p)) {
            Some(Ok(Value::Object(m))) => m,
            Some(Err(e)) => return Ok(Err(e)),
            _ => Map::new(),
        };
        let audio_was = audio_job(report.get("jobs"));
        for (k, v) in &b {
            report.insert(k.clone(), v.clone());
        }
        report.insert("at".into(), json!(now()));
        // the radio's sound card stopped sending audio (agent.ts `audio`): kept with what was on the air just before,
        // so that the cause can be found
        if let Some((state, detail)) = audio_job(report.get("jobs"))
            .filter(|a| state_of(a) != "off" && Some(a) != audio_was.as_ref())
        {
            event(
                c,
                "station",
                state == "ok",
                &audio_event(c, &state, &detail)?,
            )?;
        }
        let report = stringify(&Value::Object(report));
        if jsutil::len16(&report) > 500_000 {
            return Ok(Err(Fail::Other("the station report is too large".into())));
        }
        c.execute(
            "UPDATE station_agents SET last_seen = ?, version = ?, platform = ?, host = ?, report = ?, config = ? WHERE id = ?",
            rusqlite::params![now(), version, platform, host, report, stringify(&config), agent.id],
        )?;
        Ok(Ok(config))
    })?;
    let config = done?;
    let server = app.version.clone();
    let update = (config.get("autoUpdate") != Some(&Value::Bool(false))
        && rules::releasable(&server)
        && version != server)
        .then(|| rules::update_for(&server));
    let today = jsutil::slice16(&now(), 0, 10);
    let station = app
        .stations()
        .map_or(Value::Null, |s| rules::operating_station(&s, &today));
    Ok((
        200,
        json!({
            "id": agent.id,
            "name": agent.name,
            "config": config,
            "server": { "version": server },
            "update": update,
            "idle": idle(app),
            "station": station,
            "udp": udp(app),
        }),
    ))
}

/// `agentsJson`.
fn agents_json(app: &AppState) -> R<Vec<Value>> {
    let c = db(app)?;
    let mut s = c.prepare("SELECT id, name, platform, host, version, created_at, last_seen, report, config FROM station_agents ORDER BY id")?;
    let mut rows = s.query([])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let col = |i: usize| -> rusqlite::Result<Value> { Ok(column(r.get_ref(i)?)) };
        let text =
            |i: usize| -> rusqlite::Result<Option<String>> { Ok(crate::db::text(r.get_ref(i)?)) };
        let report = match text(7)?.filter(|t| !t.is_empty()) {
            Some(t) => stored(&t)?,
            None => Value::Null,
        };
        let version = text(4)?;
        let last = text(6)?;
        let online = last
            .as_deref()
            .filter(|l| !l.is_empty())
            .and_then(iso_ms)
            .is_some_and(|l| real_ms() - l < ONLINE_MS);
        let at = |k: &str| report.get(k).cloned().unwrap_or(Value::Null);
        let or_empty = |v: Value| if v.is_null() { json!([]) } else { v };
        let config = text(8)?
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "{}".into());
        out.push(json!({
            "id": col(0)?,
            "name": col(1)?,
            "platform": col(2)?,
            "host": col(3)?,
            "version": col(4)?,
            "pairedAt": col(5)?,
            "lastSeen": col(6)?,
            "online": online,
            "upToDate": version.filter(|v| !v.is_empty()).is_none_or(|v| v == app.version),
            "config": stored(&config)?,
            "devices": at("devices"),
            "wsjtx": at("wsjtx"),
            "hamlib": at("hamlib"),
            "radio": at("radio"),
            "jobs": at("jobs"),
            "civ": at("civ"),
            "addresses": or_empty(report.get("rigctld").and_then(|r| r.get("addresses")).cloned().unwrap_or(Value::Null)),
            "models": at("models"),
            "problems": or_empty(at("problems")),
            "update": at("update"),
        }));
    }
    Ok(out)
}

/// `GET /api/station/agents`.
pub fn agents(app: &AppState) -> R<Answer> {
    Ok((
        200,
        json!({ "agents": agents_json(app)?, "server": { "version": app.version }, "idle": idle(app) }),
    ))
}

/// `PUT /api/station/agents/:id`.
pub fn change(app: &AppState, id: i64, b: &Map<String, Value>) -> R<Answer> {
    let found: Option<i64> = db(app)?
        .query_row("SELECT id FROM station_agents WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    if found.is_none() {
        return Ok(error(404, "no such station computer"));
    }
    if let Some(name) = b.get("name") {
        let name = jsutil::slice16(jsutil::trim(&js_string(name)), 0, 60);
        if name.is_empty() {
            return Ok(error(422, "give it a name"));
        }
        write(app, |c| {
            c.execute(
                "UPDATE station_agents SET name = ? WHERE id = ?",
                rusqlite::params![name, id],
            )?;
            Ok(())
        })?;
    }
    if let Some(config) = b.get("config") {
        if let Some(why) = rules::config_problem(config).map_err(Fail::Other)? {
            return Ok(error(422, why));
        }
        write(app, |c| {
            c.execute(
                "UPDATE station_agents SET config = ? WHERE id = ?",
                rusqlite::params![stringify(config), id],
            )?;
            Ok(())
        })?;
    }
    let one = agents_json(app)?
        .into_iter()
        .find(|a| a["id"].as_i64() == Some(id));
    Ok((200, one.unwrap_or(Value::Null)))
}

/// `DELETE /api/station/agents/:id`: its token stops working. `said`: the id as the path had it.
pub fn unpair(app: &AppState, id: i64, said: &str) -> R<Answer> {
    let gone = write(app, |c| {
        let n = c.execute("DELETE FROM station_agents WHERE id = ?", [id])?;
        if n > 0 {
            event(
                c,
                "station",
                true,
                &format!("station computer {said} unpaired"),
            )?;
        }
        Ok(n > 0)
    })?;
    Ok(if gone {
        (200, json!({ "ok": true }))
    } else {
        error(404, "no such station computer")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bearer_token_as_the_typescript_reads_it() {
        let t = "a".repeat(20);
        assert_eq!(bearer(&format!("Bearer {t}")), Some(t.as_str()));
        assert_eq!(bearer(&format!("Bearer\t  {t}")), Some(t.as_str()));
        for bad in [
            format!("Bearer{t}"),
            format!("bearer {t}"),
            format!("Bearer {}", &t[1..]),
            format!("Bearer {t} "),
            format!("Bearer {t}."),
        ] {
            assert_eq!(bearer(&bad), None, "{bad}");
        }
        assert!(same(b"ab", b"ab") && !same(b"ab", b"ac") && !same(b"ab", b"a"));
    }
}
