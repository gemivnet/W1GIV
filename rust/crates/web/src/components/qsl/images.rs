//! Pictures in the browser: read a chosen file, turn a HEIC into JPEG where the browser can open one, and draw a picture
//! turned and cropped (the stored file is never changed).
use crate::api::qsl_desk::Crop;
use crate::util::*;
use wasm_bindgen::{JsCast, closure::Closure};
use wasm_bindgen_futures::JsFuture;

pub async fn load(url: &str) -> Option<web_sys::HtmlImageElement> {
    let img = web_sys::HtmlImageElement::new().ok()?;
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
    img.set_src(url);
    rx.await.unwrap_or(false).then_some(img)
}

/// Draw `img` into `canvas`, cropped then turned, at most `max` pixels on the long side.
pub fn draw(
    canvas: &web_sys::HtmlCanvasElement,
    img: &web_sys::HtmlImageElement,
    rotate: i64,
    crop: Option<&Crop>,
    max: f64,
) -> Option<()> {
    let (w, h) = (img.natural_width() as f64, img.natural_height() as f64);
    let c = crop.cloned().unwrap_or(Crop {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    });
    let (sw, sh) = ((w * c.w).max(1.0), (h * c.h).max(1.0));
    let k = (max / sw.max(sh)).min(1.0);
    let (dw, dh) = ((sw * k).round().max(1.0), (sh * k).round().max(1.0));
    let side = rotate == 90 || rotate == 270;
    canvas.set_width(if side { dh } else { dw } as u32);
    canvas.set_height(if side { dw } else { dh } as u32);
    let cx = canvas
        .get_context("2d")
        .ok()??
        .dyn_into::<web_sys::CanvasRenderingContext2d>()
        .ok()?;
    cx.translate(canvas.width() as f64 / 2.0, canvas.height() as f64 / 2.0)
        .ok()?;
    cx.rotate((rotate as f64).to_radians()).ok()?;
    cx.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
        img,
        w * c.x,
        h * c.y,
        sw,
        sh,
        -dw / 2.0,
        -dh / 2.0,
        dw,
        dh,
    )
    .ok()
}

fn canvas() -> Option<web_sys::HtmlCanvasElement> {
    doc()
        .create_element("canvas")
        .ok()?
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .ok()
}

fn jpeg_bytes(c: &web_sys::HtmlCanvasElement, quality: f64) -> Option<js_sys::Uint8Array> {
    let url = c
        .to_data_url_with_type_and_encoder_options("image/jpeg", &quality.into())
        .ok()?;
    let data = win().atob(url.split_once(',')?.1).ok()?;
    let bytes: Vec<u8> = data.chars().map(|c| c as u32 as u8).collect();
    Some(js_sys::Uint8Array::from(bytes.as_slice()))
}

/// The gallery's small picture, as it is shown (turned and cropped).
pub async fn thumbnail(url: &str, rotate: i64, crop: Option<&Crop>) -> Option<web_sys::Blob> {
    let img = load(url).await?;
    let c = canvas()?;
    draw(&c, &img, rotate, crop, 480.0)?;
    let parts = js_sys::Array::of1(&jpeg_bytes(&c, 0.8)?.into());
    web_sys::Blob::new_with_u8_array_sequence(&parts).ok()
}

pub fn is_heic(file: &web_sys::File) -> bool {
    let name = file.name().to_lowercase();
    file.type_().contains("hei") || name.ends_with(".heic") || name.ends_with(".heif")
}

/// A file as it is, when it is within the size taken.
pub async fn as_it_is(file: &web_sys::File) -> Result<js_sys::ArrayBuffer, String> {
    if file.size() > 20.0 * 1024.0 * 1024.0 {
        return Err("a file is 20 MB at most".into());
    }
    JsFuture::from(file.array_buffer())
        .await
        .ok()
        .and_then(|b| b.dyn_into::<js_sys::ArrayBuffer>().ok())
        .ok_or_else(|| "the file could not be read".into())
}

/// The bytes to send for a chosen file. A JPEG, PNG, WebP or PDF goes as it is; a HEIC picture is turned into JPEG when
/// this browser can open it.
pub async fn bytes_of(file: &web_sys::File) -> Result<js_sys::ArrayBuffer, String> {
    if is_heic(file) {
        let url = web_sys::Url::create_object_url_with_blob(file).map_err(|_| "not a picture")?;
        let img = load(&url).await;
        let out = img.and_then(|img| {
            let c = canvas()?;
            draw(&c, &img, 0, None, 3200.0)?;
            jpeg_bytes(&c, 0.92)
        });
        let _ = web_sys::Url::revoke_object_url(&url);
        return out.map(|a| a.buffer()).ok_or_else(|| {
            "this browser cannot open a HEIC picture: save it as JPEG and add that, or add it from the iPhone or iPad"
                .to_string()
        });
    }
    as_it_is(file).await
}
