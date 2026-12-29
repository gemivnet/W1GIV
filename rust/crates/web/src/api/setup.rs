//! /api/setup, /api/version and friends (web/src/api/setup.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SetupState {
    pub needed: bool,
    pub supervised: bool,
    pub steps: Value,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HostVersion {
    pub name: String,
    pub version: Option<String>,
    pub online: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Version {
    pub version: String,
    pub commit: Option<String>,
    pub schema: i64,
    pub source: String,
    pub stations: Vec<HostVersion>,
}
pub async fn state() -> ApiResult<SetupState> {
    get("/api/setup").await
}
pub async fn version() -> ApiResult<Version> {
    get("/api/version").await
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub value: String,
    pub label: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Setting {
    pub key: String,
    pub group: String,
    pub label: String,
    pub help: String,
    pub secret: bool,
    pub restart: bool,
    pub choices: Option<Vec<Choice>>,
    pub source: String,
    pub value: Option<String>,
    pub hint: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SettingsList {
    pub settings: Vec<Setting>,
    pub supervised: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub changed: Vec<String>,
    pub restart: Vec<String>,
    pub settings: Vec<Setting>,
}
pub async fn settings() -> ApiResult<SettingsList> {
    get("/api/settings").await
}
/// `None` clears a setting.
pub async fn save(
    changes: &std::collections::BTreeMap<String, Option<String>>,
) -> ApiResult<Saved> {
    put("/api/settings", changes).await
}
/// The same changes, with the person's yes to a new `secret.key` in place of the lost one.
pub async fn save_with_new_key(
    changes: &std::collections::BTreeMap<String, Option<String>>,
) -> ApiResult<Saved> {
    let mut body = serde_json::to_value(changes).unwrap_or_default();
    body["newSecretKey"] = Value::Bool(true);
    put("/api/settings", &body).await
}
pub async fn restart() -> ApiResult<Value> {
    post("/api/restart", &serde_json::json!({})).await
}
pub const REPO_URL: &str = "https://github.com/gemivnet/W1GIV";
pub const DOCS_URL: &str = "https://w1giv.com";
pub fn release_url(v: &str) -> String {
    format!("{REPO_URL}/releases/tag/v{v}")
}
/// `1.2.3` or `1.2.3-pre.1`, and not `0.0.0`.
pub fn is_release(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let p: Vec<&str> = core.split('.').collect();
    p.len() == 3
        && p.iter()
            .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
        && pre.map_or(true, |x| {
            !x.is_empty()
                && x.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        })
        && v != "0.0.0"
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HamlibModel {
    pub model: i64,
    pub maker: String,
    pub name: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Agent {
    pub id: i64,
    pub name: String,
    pub platform: Option<String>,
    pub host: Option<String>,
    pub version: Option<String>,
    pub last_seen: Option<String>,
    pub online: bool,
    pub up_to_date: bool,
    pub config: Value,
    pub devices: Value,
    pub wsjtx: Value,
    pub hamlib: Value,
    pub radio: Value,
    pub civ: Value,
    pub addresses: Vec<String>,
    pub jobs: Value,
    pub models: Option<Vec<HamlibModel>>,
    pub problems: Vec<String>,
    pub update: Value,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ServerVersion {
    pub version: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Agents {
    pub agents: Vec<Agent>,
    pub server: ServerVersion,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PairCode {
    pub code: String,
    pub expires_at: String,
}
pub async fn agents() -> ApiResult<Agents> {
    get("/api/station/agents").await
}
pub async fn pair_code() -> ApiResult<PairCode> {
    post("/api/station/pair-code", &serde_json::json!({})).await
}
pub async fn update_agent(id: i64, name: &str, config: &Value) -> ApiResult<Value> {
    put(
        &format!("/api/station/agents/{id}"),
        &serde_json::json!({ "name": name, "config": config }),
    )
    .await
}
pub async fn unpair(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/station/agents/{id}")).await
}
pub fn installer_url(v: &str) -> String {
    format!("{REPO_URL}/releases/download/v{v}/W1GIV-Station-Setup-{v}.exe")
}

pub async fn test_lotw() -> ApiResult<Value> {
    post("/api/settings/test/lotw", &serde_json::json!({})).await
}
pub async fn request_cert(b: &Value) -> ApiResult<Value> {
    post("/api/setup/certificate/request", b).await
}
pub async fn operator(license_class: &str, psk: bool) -> ApiResult<Value> {
    post(
        "/api/setup/operator",
        &serde_json::json!({ "ack": true, "licenseClass": license_class, "psk": psk }),
    )
    .await
}
/// A .p12 or .tq6 as bytes; a .p12 also carries the passphrase it was saved with.
pub async fn upload_cert(
    name: &str,
    buf: &js_sys::ArrayBuffer,
    p12: Option<&str>,
) -> ApiResult<Value> {
    let unreachable = || ApiError {
        status: 0,
        message: "Could not reach the w1giv server. Nothing was saved.".into(),
        body: None,
    };
    let mut req = gloo_net::http::RequestBuilder::new(&format!(
        "/api/setup/certificate/upload?name={}",
        enc(name)
    ))
    .method(gloo_net::http::Method::POST)
    .header("X-W1GIV", "1")
    .header("Content-Type", "application/octet-stream");
    if let Some(p) = p12 {
        req = req.header("X-P12-Password", p);
    }
    let res = req
        .body(buf)
        .map_err(|_| unreachable())?
        .send()
        .await
        .map_err(|_| unreachable())?;
    let text = res.text().await.map_err(|_| unreachable())?;
    let r = Reply {
        status: res.status(),
        ok: res.ok(),
        text,
        total: None,
    };
    if !r.ok {
        return Err(fail(&r));
    }
    decode(&r)
}
