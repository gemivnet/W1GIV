//! The lookup providers that are asked over the network (`src/features/lookup.ts`): QRZ XML and callook.info.
//!
//! QRZ keeps a session: one key per login, held in memory. Two servers each holding one would log in twice as often,
//! so this server asks QRZ only when it owns the unit `lookup` (`W1GIV_RUST_OWNS`), and then the TypeScript server
//! asks through it (`POST /api/internal/qrz-lookup`). callook has no session and nothing in memory.
//!
//! The QRZ password goes in the query (QRZ's protocol), so a request error is never shown or logged: it is put in the
//! words `fetch` uses.

use crate::lotw::report::net_error;
use crate::state::AppState;
use serde_json::{Map, Value};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use w1giv_core::qrzxml::{QrzReply, parse_qrz};

const UA: &str = "w1giv-station-manager";
const QRZ_URL: &str = "https://xmldata.qrz.com/xml/current/";
const CALLOOK_URL: &str = "https://callook.info";

/// No `Referer` on a redirect (`fetch` on a server sends none): it would carry the query, and so the password.
static CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| crate::http::client().build().expect("an HTTP client"));
/// QRZ's: the password and the session key are in the query.
static QRZ_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::http::secret_client()
        .build()
        .expect("an HTTP client")
});

/// `GET`, with the time limit and the words of the TypeScript server's `fetch` for what goes wrong.
async fn get(client: &reqwest::Client, url: &str, who: &str) -> Result<String, String> {
    let res = client
        .get(url)
        .header("User-Agent", UA)
        .header("Accept", "*/*")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| net_error(&e))?;
    if !res.status().is_success() {
        return Err(format!("{who} HTTP {}", res.status().as_u16()));
    }
    let body = crate::http::read(res, crate::http::SMALL)
        .await
        .map_err(|e| e.words(net_error))?;
    let text = String::from_utf8_lossy(&body);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// callook's answer as JSON. `Err(Some(words))` is what the TypeScript server would say; `Err(None)` is a body that is
/// not JSON, which only it can word (V8's message).
pub async fn callook(app: &AppState, encoded: &str) -> Result<Value, Option<String>> {
    let base = app
        .settings
        .var("W1GIV_CALLOOK_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or(CALLOOK_URL);
    let text = get(&CLIENT, &format!("{base}/{encoded}/json"), "callook")
        .await
        .map_err(Some)?;
    serde_json::from_str(&text).map_err(|_| None)
}

/// An error text of QRZ's with the password and the session key taken out, however they are written: it is shown on the
/// page, kept and logged, and QRZ (or whatever answers in its place) can repeat back what it was sent.
fn redact(text: &str, secrets: &[&str]) -> String {
    let mut forms: Vec<String> = vec![];
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        let form: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
        // `encodeURIComponent`
        let component: String = s
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        for f in [s.to_string(), form, component] {
            forms.push(lower_escapes(&f));
            forms.push(f);
        }
    }
    forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    forms.dedup();
    forms
        .iter()
        .fold(text.to_string(), |t, f| t.replace(f.as_str(), "[hidden]"))
}

/// `%3A` as `%3a`.
fn lower_escapes(s: &str) -> String {
    let mut left = 0;
    s.chars()
        .map(|c| {
            if c == '%' {
                left = 2;
                c
            } else if left > 0 {
                left -= 1;
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect()
}

/// One QRZ login: the account, and the session key once logged in (`class Qrz`).
pub struct Qrz {
    user: String,
    pass: String,
    key: Mutex<Option<String>>,
}

impl Qrz {
    async fn ask(&self, app: &AppState, params: &[(&str, &str)]) -> Result<QrzReply, String> {
        let base = app
            .settings
            .var("W1GIV_QRZ_XML_URL")
            .filter(|v| !v.is_empty())
            .unwrap_or(QRZ_URL);
        // (the serializer is not Send: it is done with before the request)
        let url = {
            let mut q = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in params {
                q.append_pair(k, v);
            }
            format!("{base}?{}", q.finish())
        };
        Ok(parse_qrz(&get(&QRZ_CLIENT, &url, "QRZ").await?))
    }

    async fn login(&self, app: &AppState) -> Result<String, String> {
        let p = self
            .ask(
                app,
                &[
                    ("username", &self.user),
                    ("password", &self.pass),
                    ("agent", UA),
                ],
            )
            .await?;
        match p.key.filter(|k| !k.is_empty()) {
            Some(k) => {
                *self.key.lock().unwrap() = Some(k.clone());
                Ok(k)
            }
            None => Err(format!(
                "QRZ login: {}",
                redact(
                    p.error.as_deref().unwrap_or("no session key"),
                    &[&self.pass]
                )
            )),
        }
    }

    /// The biography page of a call, as QRZ sends it (`?s=<key>;html=<call>`). An answer that is QRZ's XML is an
    /// error: one new login for a session that ran out, anything else is said.
    pub async fn bio(&self, app: &AppState, call: &str) -> Result<String, String> {
        let base = app
            .settings
            .var("W1GIV_QRZ_XML_URL")
            .filter(|v| !v.is_empty())
            .unwrap_or(QRZ_URL);
        let call: String = url::form_urlencoded::byte_serialize(call.as_bytes()).collect();
        let held = self.key.lock().unwrap().clone();
        let mut key = match held {
            Some(k) => k,
            None => self.login(app).await?,
        };
        for again in [true, false] {
            let s: String = url::form_urlencoded::byte_serialize(key.as_bytes()).collect();
            let text = get(&QRZ_CLIENT, &format!("{base}?s={s};html={call}"), "QRZ").await?;
            if !text.contains("<QRZDatabase") {
                return Ok(text);
            }
            let p = parse_qrz(&text);
            // an answer without a page need not say why: then what else it says, never nothing at all
            let said = |t: Option<String>| t.filter(|t| !t.trim().is_empty());
            let error = said(p.error)
                .or_else(|| said(p.message).map(|m| format!("no page, it said: {m}")))
                .unwrap_or_else(|| "it sent no page and gave no reason".into());
            if again && error.to_ascii_lowercase().contains("session") {
                *self.key.lock().unwrap() = None;
                key = self.login(app).await?;
                continue;
            }
            return Err(format!("QRZ: {}", redact(&error, &[&self.pass, &key])));
        }
        Err("QRZ: no page".into())
    }

    /// The record for a call, or None when QRZ does not know it.
    pub async fn lookup(
        &self,
        app: &AppState,
        call: &str,
    ) -> Result<Option<Map<String, Value>>, String> {
        let held = self.key.lock().unwrap().clone();
        let mut key = match held {
            Some(k) => k,
            None => self.login(app).await?,
        };
        let mut p = self.ask(app, &[("s", &key), ("callsign", call)]).await?;
        let gone = p.error.as_deref().is_some_and(|e| {
            let e = e.to_ascii_lowercase();
            ["session", "timeout", "invalid key", "password"]
                .iter()
                .any(|w| e.contains(w))
        });
        if p.callsign.is_none() && gone {
            *self.key.lock().unwrap() = None;
            key = self.login(app).await?;
            p = self.ask(app, &[("s", &key), ("callsign", call)]).await?;
        }
        if let Some(c) = p.callsign {
            return Ok(Some(c));
        }
        match p.error.as_deref().filter(|e| !e.is_empty()) {
            Some(e) if e.to_ascii_lowercase().contains("not found") => Ok(None),
            e => Err(format!(
                "QRZ: {}",
                redact(e.unwrap_or("no record and no error"), &[&self.pass, &key])
            )),
        }
    }
}

/// The QRZ account of the settings (environment first), or None when either part is missing.
pub fn qrz_account(app: &AppState) -> Option<(String, String)> {
    let get = |k| app.settings.get(k).filter(|v: &String| !v.is_empty());
    Some((get("QRZ_USERNAME")?, get("QRZ_PASSWORD")?))
}

/// The client for that account: kept while the account stays the same (`qrzFor`).
pub fn qrz_client(app: &AppState, user: String, pass: String) -> Arc<Qrz> {
    let mut held = app.qrz.lock().unwrap();
    match held.as_ref() {
        Some(q) if q.user == user && q.pass == pass => q.clone(),
        _ => {
            let q = Arc::new(Qrz {
                user,
                pass,
                key: Mutex::new(None),
            });
            *held = Some(q.clone());
            q
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_taken_out_however_it_is_written() {
        let secret = "inv ented:&pw"; // gitleaks:allow (invented)
        for written in [
            "inv ented:&pw",
            "inv+ented%3A%26pw",
            "inv+ented%3a%26pw",
            "inv%20ented%3A%26pw",
        ] {
            assert_eq!(
                redact(&format!("no {written} here"), &[secret, ""]),
                "no [hidden] here"
            );
        }
        assert_eq!(redact("Not found: K1ABC", &[secret]), "Not found: K1ABC");
    }
}
