//! SSTV on the Digital page (src/features/sstv/): switch over, the picture coming in, the gallery, cards to send, the
//! ISS (web/src/api/sstv.ts). `on`, `off`, `send`, `stop`, `iss` and `iss_stop` move or key the radio: the screen
//! (components/digital/sstv.rs) decides when to call them.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvBand {
    pub band: String,
    pub freq: f64,
    pub refused: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvMode {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seconds: f64,
    pub send: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SstvSend {
    pub id: i64,
    pub mode: String,
    pub name: String,
    pub to: Option<String>,
    pub kind: String,
    /// queued | playing | done | stopped | error
    pub state: String,
    pub seconds: f64,
    pub error: Option<String>,
    pub image_id: Option<i64>,
    pub elapsed_s: f64,
    pub ended_at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Down {
    pub hz: f64,
    pub mode: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Restore {
    pub ok: bool,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SstvTrack {
    /// waiting | tracking | done | stopped | error
    pub status: String,
    pub error: Option<String>,
    pub aos: String,
    pub los: String,
    pub max_el: f64,
    pub el: Option<f64>,
    pub az: Option<f64>,
    pub down: Option<Down>,
    pub restore: Option<Restore>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvBack {
    pub freq: f64,
    pub mode: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvOn {
    pub since: String,
    pub band: String,
    pub freq: f64,
    pub back: Option<SstvBack>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvRig {
    pub freq: f64,
    pub mode: Option<String>,
    pub band: Option<String>,
    pub refused: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SstvStation {
    pub online: bool,
    pub audio: bool,
    pub listening: bool,
    pub can_play: bool,
    pub device: Option<String>,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvLive {
    pub mode: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub lines: u32,
    pub at: Option<String>,
    pub shift: f64,
    pub seconds: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssNext {
    pub aos: String,
    pub los: String,
    pub max_el: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Iss {
    pub track: Option<SstvTrack>,
    pub next: Option<IssNext>,
    pub freqs: Vec<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvState {
    pub on: Option<SstvOn>,
    pub held: Option<String>,
    pub bands: Vec<SstvBand>,
    pub rig: Option<SstvRig>,
    pub station: SstvStation,
    pub listening: bool,
    pub live: Option<SstvLive>,
    pub last: Option<i64>,
    pub send: Option<SstvSend>,
    pub iss: Iss,
    pub modes: Vec<SstvMode>,
    pub license: Option<String>,
    pub notice: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SstvImage {
    pub id: i64,
    pub at: String,
    /// rx | tx
    pub dir: String,
    pub mode: String,
    pub name: String,
    pub freq: Option<f64>,
    pub call: Option<String>,
    pub to: Option<String>,
    pub width: u32,
    pub height: u32,
    pub lines: u32,
    pub partial: bool,
    pub shift: Option<f64>,
    pub kind: Option<String>,
    pub qso_id: Option<i64>,
    pub state: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SstvPhoto {
    pub id: i64,
    pub at: String,
    pub name: String,
    pub mime: String,
    pub bytes: i64,
}

pub async fn state() -> ApiResult<SstvState> {
    get("/api/sstv").await
}
/// Switch to SSTV: holds WSJT-X and tunes the band's SSTV frequency in USB data (moves the radio).
pub async fn on(band: Option<&str>) -> ApiResult<Value> {
    post(
        "/api/sstv/on",
        &match band {
            Some(b) => json!({ "band": b }),
            None => json!({}),
        },
    )
    .await
}
/// Back to FT8: puts the radio and WSJT-X back.
pub async fn off() -> ApiResult<Value> {
    post("/api/sstv/off", &json!({})).await
}
pub async fn images(dir: Option<&str>) -> ApiResult<Vec<SstvImage>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct R {
        images: Vec<SstvImage>,
    }
    Ok(get::<R>(&format!(
        "/api/sstv/images?limit=24{}",
        dir.map(|d| format!("&dir={d}")).unwrap_or_default()
    ))
    .await?
    .images)
}
pub async fn link_qso(id: i64, qso_id: i64) -> ApiResult<Value> {
    post(
        &format!("/api/sstv/images/{id}/qso"),
        &json!({ "qsoId": qso_id }),
    )
    .await
}
pub async fn photos() -> ApiResult<Vec<SstvPhoto>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct R {
        photos: Vec<SstvPhoto>,
    }
    Ok(get::<R>("/api/sstv/photos").await?.photos)
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Added {
    pub id: i64,
    pub name: String,
}
pub async fn add_photo(name: &str, mime: &str, buf: &js_sys::ArrayBuffer) -> ApiResult<Added> {
    let unreachable = || ApiError {
        status: 0,
        message: "Could not reach the w1giv server. Nothing was saved.".into(),
        body: None,
    };
    let req = gloo_net::http::RequestBuilder::new(&format!(
        "/api/sstv/photos?name={}",
        crate::util::enc(name)
    ))
    .method(gloo_net::http::Method::POST)
    .header("X-W1GIV", "1")
    .header("Content-Type", mime)
    .body(buf)
    .map_err(|_| unreachable())?;
    let res = req.send().await.map_err(|_| unreachable())?;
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
pub async fn delete_photo(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/sstv/photos/{id}")).await
}
/// Send a picture: keys the radio.
pub async fn send(
    mode: &str,
    width: u32,
    height: u32,
    rgb: &str,
    kind: &str,
    to: Option<&str>,
) -> ApiResult<Value> {
    let mut b = json!({ "mode": mode, "width": width, "height": height, "rgb": rgb, "kind": kind });
    if let Some(t) = to {
        b["to"] = json!(t);
    }
    post("/api/sstv/send", &b).await
}
pub async fn stop() -> ApiResult<Value> {
    post("/api/sstv/stop", &json!({})).await
}
/// Listen to the ISS at its next pass: tunes the radio then and puts it back after.
pub async fn iss(hz: f64) -> ApiResult<Value> {
    post("/api/sstv/iss", &json!({ "hz": hz })).await
}
pub async fn iss_stop() -> ApiResult<Value> {
    post("/api/sstv/iss/stop", &json!({})).await
}
pub fn image_url(id: i64) -> String {
    format!("/api/sstv/images/{id}.png")
}
pub fn photo_url(id: i64) -> String {
    format!("/api/sstv/photos/{id}")
}
/// The mode a reply goes in: the received picture's, when it can be sent; else Scottie 1.
pub fn reply_mode(received: &str, modes: &[SstvMode]) -> String {
    match modes.iter().find(|x| x.id == received) {
        Some(m) if m.send => m.id.clone(),
        _ => "S1".into(),
    }
}
/// What a card says, by kind: the three lines drawn over the photo.
pub fn card_lines(kind: &str, call: &str, grid: &str, to: &str, rst: &str) -> [String; 3] {
    let t = to.trim().to_uppercase();
    let g: String = grid.chars().take(4).collect();
    let gl = if grid.is_empty() {
        String::new()
    } else {
        format!("Grid {g}")
    };
    match kind {
        "cq" => ["CQ CQ".into(), format!("de {call}"), gl],
        "reply" => [
            if t.is_empty() {
                format!("de {call}")
            } else {
                format!("{t} de {call}")
            },
            format!("UR {}", if rst.is_empty() { "595" } else { rst }),
            gl,
        ],
        "73" => [
            if t.is_empty() {
                format!("de {call}")
            } else {
                format!("{t} de {call}")
            },
            "TNX QSO 73".into(),
            String::new(),
        ],
        _ => [call.to_string(), String::new(), String::new()],
    }
}
