//! Station profiles editing: /api/stations (stations.yaml on the server) and a mobile profile's position (web/src/api/stations.ts).
use super::*;
pub async fn create(b: &Value) -> ApiResult<Station> {
    post("/api/stations", b).await
}
pub async fn update(id: &str, b: &Value) -> ApiResult<Station> {
    put(&format!("/api/stations/{}", enc(id)), b).await
}
pub async fn remove(id: &str) -> ApiResult<Value> {
    delete(&format!("/api/stations/{}", enc(id))).await
}
pub async fn position(id: &str, b: &Value) -> ApiResult<Position> {
    put(&format!("/api/stations/{}/position", enc(id)), b).await
}
pub async fn warnings() -> ApiResult<Vec<(Vec<String>, String)>> {
    let v: Value = get("/api/stations/warnings").await?;
    Ok(v.get("warnings")
        .and_then(|w| w.as_array())
        .map(|a| {
            a.iter()
                .map(|w| {
                    (
                        w.get("ids")
                            .and_then(|i| i.as_array())
                            .map(|i| {
                                i.iter()
                                    .filter_map(|x| x.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        w.get("text")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default())
}
/// Latitude and longitude to a 6 character Maidenhead locator.
pub fn to_grid(lat: f64, lon: f64) -> String {
    let (x, y) = (lon + 180.0, lat + 90.0);
    let up = |n: f64| (65 + n as u8) as char;
    let lo = |n: f64| (97 + n as u8) as char;
    format!(
        "{}{}{}{}{}{}",
        up((x / 20.0).floor()),
        up((y / 10.0).floor()),
        ((x % 20.0) / 2.0).floor() as i64,
        (y % 10.0).floor() as i64,
        lo(((x % 2.0) * 12.0).floor()),
        lo(((y % 1.0) * 24.0).floor())
    )
}
/// The browser's position as a grid (asks for location permission).
pub async fn gps_grid() -> Result<String, String> {
    use wasm_bindgen::{JsCast, prelude::*};
    let geo = crate::util::win()
        .navigator()
        .geolocation()
        .map_err(|_| "this browser has no location".to_string())?;
    let (tx, rx) = futures::channel::oneshot::channel::<Result<String, String>>();
    let tx = std::rc::Rc::new(std::cell::RefCell::new(Some(tx)));
    let t2 = tx.clone();
    let ok = Closure::once(move |p: web_sys::Position| {
        let c = p.coords();
        if let Some(t) = t2.borrow_mut().take() {
            let _ = t.send(Ok(to_grid(c.latitude(), c.longitude())));
        }
    });
    let t3 = tx.clone();
    let bad = Closure::once(move |e: web_sys::PositionError| {
        if let Some(t) = t3.borrow_mut().take() {
            let _ = t.send(Err(if e.code() == 1 {
                "location permission was refused".into()
            } else {
                "no position fix".into()
            }));
        }
    });
    let o = web_sys::PositionOptions::new();
    o.set_enable_high_accuracy(true);
    o.set_timeout(20_000);
    o.set_maximum_age(60_000);
    geo.get_current_position_with_error_callback_and_options(
        ok.as_ref().unchecked_ref(),
        Some(bad.as_ref().unchecked_ref()),
        &o,
    )
    .map_err(|_| "no position fix".to_string())?;
    let r = rx.await.unwrap_or(Err("no position fix".into()));
    std::mem::drop(ok);
    std::mem::drop(bad);
    r
}
