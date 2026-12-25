//! Paper QSL cards client: queue, mail, receive, scans, suggestions, labels (web/src/api/qsl.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CardQso {
    pub call: String,
    pub ts: String,
    pub band: String,
    pub mode: String,
    pub freq: Option<String>,
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub station: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Card {
    pub id: i64,
    pub qso_id: i64,
    pub route: String,
    pub via: String,
    pub reason: String,
    pub queued_at: Option<String>,
    pub sent_at: Option<String>,
    pub postage_cents: Option<i64>,
    pub enclosed: String,
    pub rcvd_at: Option<String>,
    pub rcvd_route: Option<String>,
    pub note: String,
    pub qso: CardQso,
    pub entity: Option<String>,
    pub dxcc: Option<i64>,
    pub domestic: bool,
    pub lotw_confirmed: bool,
    pub waiting_days: Option<i64>,
    pub scans: Vec<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QslSettings {
    pub return_address: String,
    pub postage_us: f64,
    pub postage_intl: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Summary {
    pub to_send: i64,
    pub to_send_direct: i64,
    pub awaiting: i64,
    pub received: i64,
    pub postage_year: i64,
    pub postage_all: i64,
    pub unmatched_scans: i64,
    pub year: String,
    pub settings: QslSettings,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AdvAddress {
    pub to: String,
    pub lines: Vec<String>,
    pub from: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Advice {
    pub call: String,
    pub manager: Option<String>,
    pub manager_from: Option<String>,
    pub lotw: Option<bool>,
    pub eqsl: Option<bool>,
    pub paper: Option<bool>,
    pub route: String,
    pub direct: bool,
    pub address: Option<AdvAddress>,
    pub alternatives: Vec<String>,
    pub notes: Vec<String>,
    pub qrz_url: String,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Suggestion {
    pub qso_id: i64,
    pub call: String,
    pub ts: String,
    pub band: String,
    pub mode: String,
    pub entity: Option<String>,
    pub dxcc: i64,
    pub qsos: i64,
    pub via: String,
    pub reason: String,
    pub route: String,
    pub advice: Advice,
    pub from_call: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Candidate {
    pub qso_id: i64,
    pub ts: String,
    pub band: String,
    pub mode: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Scan {
    pub id: i64,
    pub call: String,
    pub note: String,
    pub uploaded_at: String,
    pub card_id: Option<i64>,
    pub candidates: Vec<Candidate>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ForQso {
    pub card: Option<Card>,
    pub warnings: Vec<String>,
}

pub async fn summary() -> ApiResult<Summary> {
    get("/api/qsl/summary").await
}
pub async fn cards(tab: &str) -> ApiResult<Vec<Card>> {
    get(&format!("/api/qsl/cards?tab={tab}")).await
}
pub async fn suggest() -> ApiResult<Vec<Suggestion>> {
    get("/api/qsl/suggest").await
}
pub async fn advice(id: i64) -> ApiResult<Advice> {
    get(&format!("/api/qsl/cards/{id}/advice")).await
}
pub async fn for_qso(id: i64) -> ApiResult<ForQso> {
    get(&format!("/api/qsl/qso/{id}")).await
}
pub async fn queue(b: &Value) -> ApiResult<Card> {
    post("/api/qsl/cards", b).await
}
pub async fn received(qso_id: i64, b: &Value) -> ApiResult<Card> {
    post(&format!("/api/qsl/qso/{qso_id}/received"), b).await
}
pub async fn update(id: i64, b: &Value) -> ApiResult<Card> {
    put(&format!("/api/qsl/cards/{id}"), b).await
}
pub async fn drop_card(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/qsl/cards/{id}")).await
}
pub async fn mark_sent(ids: &[i64]) -> ApiResult<Value> {
    post("/api/qsl/cards/sent", &json!({ "ids": ids })).await
}
pub async fn settings(b: &Value) -> ApiResult<QslSettings> {
    put("/api/qsl/settings", b).await
}
pub async fn scans() -> ApiResult<Vec<Scan>> {
    get("/api/qsl/scans").await
}
pub async fn add_scan(image: &str, call: &str) -> ApiResult<Scan> {
    post("/api/qsl/scans", &json!({ "image": image, "call": call })).await
}
pub async fn set_scan_call(id: i64, call: &str) -> ApiResult<Scan> {
    put(&format!("/api/qsl/scans/{id}"), &json!({ "call": call })).await
}
pub async fn match_scan(id: i64, qso_id: i64) -> ApiResult<Card> {
    post(
        &format!("/api/qsl/scans/{id}/match"),
        &json!({ "qsoId": qso_id }),
    )
    .await
}
pub async fn drop_scan(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/qsl/scans/{id}")).await
}
pub fn scan_url(id: i64) -> String {
    format!("/api/qsl/scans/{id}/image")
}
pub fn labels_url(ids: &[i64], kind: &str) -> String {
    format!(
        "/api/qsl/labels?kind={kind}&ids={}",
        ids.iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",")
    )
}
pub fn dollars(cents: i64) -> String {
    format!("${:.2}", cents as f64 / 100.0)
}
pub fn route_name(r: &str) -> &'static str {
    match r {
        "direct" => "Direct",
        "bureau" => "Bureau",
        _ => "Manager",
    }
}

/// Shrink a photo to at most 1600 px on the long side as JPEG, so a phone photo uploads small.
pub async fn shrink_image(file: &web_sys::File) -> Result<String, String> {
    use wasm_bindgen::{JsCast, closure::Closure};
    let url =
        web_sys::Url::create_object_url_with_blob(file).map_err(|_| "not an image".to_string())?;
    let img = web_sys::HtmlImageElement::new().map_err(|_| "not an image".to_string())?;
    let (tx, rx) = futures::channel::oneshot::channel::<bool>();
    let tx = std::rc::Rc::new(std::cell::RefCell::new(Some(tx)));
    let (t1, t2) = (tx.clone(), tx.clone());
    let ok = Closure::once_into_js(move || {
        if let Some(t) = t1.borrow_mut().take() {
            let _ = t.send(true);
        }
    });
    let bad = Closure::once_into_js(move || {
        if let Some(t) = t2.borrow_mut().take() {
            let _ = t.send(false);
        }
    });
    img.set_onload(Some(ok.unchecked_ref()));
    img.set_onerror(Some(bad.unchecked_ref()));
    img.set_src(&url);
    let loaded = rx.await.unwrap_or(false);
    let out = (|| -> Result<String, String> {
        if !loaded {
            return Err("not an image".into());
        }
        let (w, h) = (img.natural_width() as f64, img.natural_height() as f64);
        let k = (1600.0 / w.max(h)).min(1.0);
        let c = crate::util::doc()
            .create_element("canvas")
            .map_err(|_| "no canvas")?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| "no canvas")?;
        c.set_width((w * k).round() as u32);
        c.set_height((h * k).round() as u32);
        let cx = c
            .get_context("2d")
            .map_err(|_| "no canvas")?
            .ok_or("no canvas")?
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .map_err(|_| "no canvas")?;
        cx.draw_image_with_html_image_element_and_dw_and_dh(
            &img,
            0.0,
            0.0,
            c.width() as f64,
            c.height() as f64,
        )
        .map_err(|_| "no canvas")?;
        c.to_data_url_with_type_and_encoder_options("image/jpeg", &0.85.into())
            .map_err(|_| "no canvas".to_string())
    })();
    let _ = web_sys::Url::revoke_object_url(&url);
    out
}
