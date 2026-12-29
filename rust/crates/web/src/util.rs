//! Small browser and formatting helpers shared by every screen (the port of web/src/format.ts and friends).
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub fn win() -> web_sys::Window {
    web_sys::window().expect("window")
}
pub fn doc() -> web_sys::Document {
    win().document().expect("document")
}
pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// "1,234" like toLocaleString('en-US').
pub fn n(x: i64) -> String {
    let s = x.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if x < 0 { format!("-{out}") } else { out }
}
pub fn nf(x: f64) -> String {
    n(x.round() as i64)
}
pub fn plural(count: i64, one: &str, many: &str) -> String {
    if count == 1 { one.into() } else { many.into() }
}
pub fn date(iso: &str) -> String {
    iso.chars().take(10).collect()
}
pub fn utc(iso: &str) -> String {
    iso.chars().skip(11).take(5).collect()
}
/// "20M" to "20 m", "70CM" to "70 cm".
pub fn band(b: &str) -> String {
    let up = b.to_uppercase();
    if let Some(num) = up.strip_suffix("CM") {
        if is_num(num) {
            return format!("{num}cm");
        }
    }
    if let Some(num) = up.strip_suffix('M') {
        if is_num(num) {
            return format!("{num}m");
        }
    }
    b.to_string()
}
fn is_num(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.parse::<f64>().is_ok()
}
/// MHz string to "14.074.000".
pub fn freq(f: &str) -> String {
    if f.is_empty() {
        return String::new();
    }
    match f.parse::<f64>() {
        Ok(mhz) if mhz.is_finite() => {
            let s = format!("{mhz:.6}");
            let (a, b) = s.split_once('.').unwrap_or((&s, ""));
            format!("{a}.{}.{}", &b[..3.min(b.len())], b.get(3..6).unwrap_or(""))
        }
        _ => f.to_string(),
    }
}
/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(iso: Option<&str>) -> String {
    let Some(iso) = iso.filter(|s| !s.is_empty()) else {
        return "never".into();
    };
    let t = js_sys::Date::parse(iso);
    if t.is_nan() {
        return iso.to_string();
    }
    let s = ((now_ms() - t) / 1000.0).max(0.0);
    if s < 90.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{} min ago", (s / 60.0).round())
    } else if s < 86400.0 * 1.5 {
        format!("{} h ago", (s / 3600.0).round())
    } else {
        format!("{} days ago", (s / 86400.0).round())
    }
}
/// Local calendar day, yyyy-mm-dd (en-CA).
pub fn local_today() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{:04}-{:02}-{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date()
    )
}
/// The day a card is to be mailed, while that day has not come.
pub fn mailed_later(sent: Option<&str>) -> Option<String> {
    let day = sent?.get(..10)?;
    (day > local_today().as_str()).then(|| day.to_string())
}
pub fn utc_iso() -> String {
    iso_string(now_ms())
}
/// `toISOString`, and "" for what is no time (a date from the server that does not parse, an empty one): the
/// browser's throws there, and an exception through WebAssembly takes the whole app down. Nothing else calls it.
pub fn iso_string(ms: f64) -> String {
    // the range of a JavaScript Date
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return String::new();
    }
    js_sys::Date::new(&ms.into())
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}
/// Midnight UTC of "YYYY-MM-DD", as `Date.UTC` of its parts; NaN for anything else.
pub fn utc_of_day(d: &str) -> f64 {
    let part = |a: usize, b: usize| d.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(m), Some(day)) = (part(0, 4), part(5, 7), part(8, 10)) else {
        return f64::NAN;
    };
    let (y, m) = (y + (m - 1).div_euclid(12), (m - 1).rem_euclid(12) + 1);
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    ((era * 146_097 + doe - 719_468) * 86_400_000) as f64
}

/// Run `f` every `ms` while the calling scope lives.
pub fn every(ms: u32, f: impl Fn() + 'static) {
    let iv = SendWrapper::new(gloo_timers::callback::Interval::new(ms, f));
    on_cleanup(move || drop(iv));
}
/// Run `f` once after `ms`, whatever owner is running now. Use this for anything that must still happen once the code
/// that asked has re-run or been left: a toast's removal (raised from an Effect that re-runs every poll), a debounce, a
/// highlight that has to outlive the next poll. What `f` touches may be gone by then, so it writes with `sset`, `srun`
/// and `try_get_untracked`.
pub fn after(ms: u32, f: impl FnOnce() + 'static) {
    gloo_timers::callback::Timeout::new(ms, f).forget();
}
/// Like `after`, but the timer is cancelled when the current owner is cleaned up (the page is left, or the Effect that
/// started it runs again). Only for timers that mean nothing without that page or run. Event handlers run in the owner
/// their element was built in (tachys captures `Owner::current()`), so this ties to that owner too.
pub fn after_scoped(ms: u32, f: impl FnOnce() + 'static) {
    let t = gloo_timers::callback::Timeout::new(ms, f);
    if Owner::current().is_some() {
        let t = SendWrapper::new(t);
        on_cleanup(move || drop(t));
    } else {
        t.forget();
    }
}

/// A window or document event listener that goes with the scope.
pub fn listen<E: wasm_bindgen::convert::FromWasmAbi + 'static>(
    target: &web_sys::EventTarget,
    name: &str,
    f: impl Fn(E) + 'static,
) {
    let cb = Closure::<dyn Fn(E)>::new(f);
    let _ = target.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref());
    let t = SendWrapper::new(target.clone());
    let name = name.to_string();
    let cb = SendWrapper::new(cb);
    on_cleanup(move || {
        let _ = t.remove_event_listener_with_callback(&name, cb.as_ref().unchecked_ref());
    });
}

pub fn set_title(t: &str) {
    doc().set_title(t);
}
pub fn matches_media(q: &str) -> bool {
    win()
        .match_media(q)
        .ok()
        .flatten()
        .map(|m| m.matches())
        .unwrap_or(false)
}
pub fn reload() {
    let _ = win().location().reload();
}

/// Urlencode like encodeURIComponent.
pub fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s)
        .as_string()
        .unwrap_or_default()
}

/// style string helper for conditional pieces
pub fn s(cond: bool, css: &str) -> String {
    if cond { css.to_string() } else { String::new() }
}

pub fn value_of(ev: &web_sys::Event) -> String {
    let t = ev.target().unwrap();
    if let Some(i) = t.dyn_ref::<web_sys::HtmlInputElement>() {
        return i.value();
    }
    if let Some(i) = t.dyn_ref::<web_sys::HtmlSelectElement>() {
        return i.value();
    }
    if let Some(i) = t.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return i.value();
    }
    String::new()
}
pub fn checked_of(ev: &web_sys::Event) -> bool {
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|i| i.checked())
        .unwrap_or(false)
}

/// Like `listen`, but in the capture phase (the call panel's guard sees clicks before the page does).
pub fn listen_capture<E: wasm_bindgen::convert::FromWasmAbi + 'static>(
    target: &web_sys::EventTarget,
    name: &str,
    f: impl Fn(E) + 'static,
) {
    let cb = Closure::<dyn Fn(E)>::new(f);
    let _ =
        target.add_event_listener_with_callback_and_bool(name, cb.as_ref().unchecked_ref(), true);
    let t = SendWrapper::new(target.clone());
    let name = name.to_string();
    let cb = SendWrapper::new(cb);
    on_cleanup(move || {
        let _ = t.remove_event_listener_with_callback_and_bool(
            &name,
            cb.as_ref().unchecked_ref(),
            true,
        );
    });
}
pub fn local_get(k: &str) -> Option<String> {
    win()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(k).ok().flatten())
}
pub fn local_set(k: &str, v: &str) {
    if let Some(s) = win().local_storage().ok().flatten() {
        let _ = s.set_item(k, v);
    }
}

/// Intl.DateTimeFormat(locale, options).format(date): `opts` is a JSON object, `locale` empty for the browser's.
pub fn intl(ms: f64, locale: &str, opts: &str) -> String {
    use wasm_bindgen::JsCast;
    let o = js_sys::JSON::parse(opts).unwrap_or(wasm_bindgen::JsValue::UNDEFINED);
    let loc = js_sys::Array::new();
    if !locale.is_empty() {
        loc.push(&locale.into());
    }
    let Some(f) = date_format(&loc, &o) else {
        return String::new();
    };
    f.unchecked_into::<js_sys::Intl::DateTimeFormat>()
        .format()
        .call1(&wasm_bindgen::JsValue::NULL, &js_sys::Date::new(&ms.into()))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}
/// `new Intl.DateTimeFormat(locales, options)`, or nothing where it would throw (a time zone the browser does not know).
pub fn date_format(
    locales: &js_sys::Array,
    options: &wasm_bindgen::JsValue,
) -> Option<wasm_bindgen::JsValue> {
    let intl = js_sys::Reflect::get(&js_sys::global(), &"Intl".into()).ok()?;
    let ctor = js_sys::Reflect::get(&intl, &"DateTimeFormat".into()).ok()?;
    let args = js_sys::Array::of2(locales, options);
    js_sys::Reflect::construct(ctor.unchecked_ref::<js_sys::Function>(), &args).ok()
}
/// 14074000 Hz -> "14.074.00"
pub fn fmt_freq(hz: f64) -> String {
    let (mhz, khz, ten) = (
        (hz / 1e6).floor(),
        ((hz % 1e6) / 1e3).floor(),
        ((hz % 1e3) / 10.0).floor(),
    );
    format!("{}.{:03}.{:02}", mhz, khz, ten)
}

pub fn session_get(k: &str) -> Option<String> {
    win()
        .session_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(k).ok().flatten())
}
pub fn session_set(k: &str, v: Option<&str>) {
    if let Some(s) = win().session_storage().ok().flatten() {
        match v {
            Some(v) => {
                let _ = s.set_item(k, v);
            }
            None => {
                let _ = s.remove_item(k);
            }
        }
    }
}
/// Save text as a file the browser downloads.
pub fn download(name: &str, text: &str) {
    use wasm_bindgen::JsCast;
    let parts = js_sys::Array::new();
    parts.push(&text.into());
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    if let Ok(a) = doc().create_element("a") {
        if let Ok(a) = a.dyn_into::<web_sys::HtmlAnchorElement>() {
            a.set_href(&url);
            a.set_download(name);
            a.click();
        }
    }
    after(1000, move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
}

// ── writes that survive their page ──
// A task or timer that resumes after an await may find the page it started on gone, and with it every signal and
// callback the page owned. `.set()` on such a signal panics (and a panic in wasm leaves the app half dead), so code that
// runs after an await uses these: they do nothing when the target is gone, and the request that was sent stays sent.
pub trait SafeSet: leptos::prelude::Set {
    fn sset(&self, v: Self::Value)
    where
        Self::Value: Sized,
    {
        let _ = leptos::prelude::Set::try_set(self, v);
    }
}
impl<T: leptos::prelude::Set> SafeSet for T {}
pub trait SafeUpdate: leptos::prelude::Update {
    fn supdate(&self, f: impl FnOnce(&mut Self::Value)) {
        let _ = leptos::prelude::Update::try_update(self, f);
    }
}
impl<T: leptos::prelude::Update> SafeUpdate for T {}
pub trait SafeRun<In, Out> {
    fn srun(&self, input: In);
}
impl<In: 'static, Out: 'static> SafeRun<In, Out> for Callback<In, Out> {
    fn srun(&self, input: In) {
        let _ = leptos::prelude::Callable::try_run(self, input);
    }
}
/// StoredValue::set_value that does nothing once its owner is gone.
pub trait SafeStored<T> {
    fn sset_value(&self, v: T);
}
impl<T: Send + Sync + 'static> SafeStored<T> for StoredValue<T> {
    fn sset_value(&self, v: T) {
        let _ = self.try_update_value(|x| *x = v);
    }
}
