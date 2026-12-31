//! Sounds and browser notifications for the Digital page (web/src/alerts.ts, components/digital/newStations.ts,
//! useAlerts.ts): short WebAudio tones, no audio files. Each kind has its own switch; repeats are rate limited; the
//! browser needs one click on the page before it will make any sound. Never for what was already there when the
//! page opened, nor for decodes WSJT-X sent again.
use super::hooks::use_now;
use super::logic::*;
use crate::api::digital::DigitalAdvice;
use crate::api::wsjtx::*;
use crate::util::{doc, local_get, local_set, now_ms, win};
use leptos::prelude::*;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    Caller,
    Big,
    Small,
    Logged,
    Problem,
    /// One of the operator's own HamAlert triggers fired (on any page).
    HamAlert,
}
pub const ALERT_KINDS: [AlertKind; 6] = [
    AlertKind::Caller,
    AlertKind::Big,
    AlertKind::Small,
    AlertKind::Logged,
    AlertKind::Problem,
    AlertKind::HamAlert,
];
impl AlertKind {
    pub fn key(self) -> &'static str {
        match self {
            AlertKind::Caller => "caller",
            AlertKind::Big => "big",
            AlertKind::Small => "small",
            AlertKind::Logged => "logged",
            AlertKind::Problem => "problem",
            AlertKind::HamAlert => "hamalert",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            AlertKind::Caller => "Someone calls or answers you",
            AlertKind::Big => "New DXCC, CQ zone or state",
            AlertKind::Small => "New grid, or unconfirmed",
            AlertKind::Logged => "QSO logged",
            AlertKind::Problem => "TX stopped on a problem",
            AlertKind::HamAlert => "Your HamAlert alert",
        }
    }
    /// What each one sounds like, in words.
    pub fn sound(self) -> &'static str {
        match self {
            AlertKind::Caller => "Soft doorbell",
            AlertKind::Big => "Rising fanfare",
            AlertKind::Small => "One bell",
            AlertKind::Logged => "Two quick rising notes",
            AlertKind::Problem => "Low buzzer, three times",
            AlertKind::HamAlert => "Three quick high pings",
        }
    }
    fn idx(self) -> usize {
        ALERT_KINDS.iter().position(|k| *k == self).unwrap()
    }
    fn gap(self) -> f64 {
        match self {
            AlertKind::Caller | AlertKind::Problem => 5_000.0,
            AlertKind::Logged | AlertKind::HamAlert => 1_000.0,
            _ => 0.0,
        }
    }
    fn again(self) -> f64 {
        match self {
            AlertKind::Caller => 300_000.0,
            AlertKind::Big | AlertKind::Small | AlertKind::HamAlert => 1_800_000.0,
            AlertKind::Logged | AlertKind::Problem => 60_000.0,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlertSettings {
    pub on: [bool; 6],
    /// 0 to 1
    pub volume: f64,
}
const KEY: &str = "digital.alerts";
pub fn load_alerts() -> AlertSettings {
    let mut d = AlertSettings {
        on: [true; 6],
        volume: 0.5,
    };
    if let Some(s) = local_get(KEY).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        let on = s.get("on");
        // the switches these two grew out of, before 2026-12-11
        if on.and_then(|o| o.get("match")).and_then(|v| v.as_bool()) == Some(false) {
            d.on[AlertKind::Small.idx()] = false;
            if on.and_then(|o| o.get("needed")).and_then(|v| v.as_bool()) == Some(false) {
                d.on[AlertKind::Big.idx()] = false;
            }
        }
        for k in ALERT_KINDS {
            if let Some(v) = on.and_then(|o| o.get(k.key())).and_then(|v| v.as_bool()) {
                d.on[k.idx()] = v;
            }
        }
        if let Some(v) = s.get("volume").and_then(|v| v.as_f64()) {
            if (0.0..=1.0).contains(&v) {
                d.volume = v;
            }
        }
    }
    d
}
pub fn save_alerts(s: &AlertSettings) {
    let mut on = serde_json::Map::new();
    for k in ALERT_KINDS {
        on.insert(k.key().into(), json!(s.on[k.idx()]));
    }
    local_set(KEY, &json!({ "on": on, "volume": s.volume }).to_string());
}

/// Rate limiting. `ask` answers whether to alert now, and remembers it when it does.
#[derive(Default)]
pub struct AlertGate {
    kind: HashMap<AlertKind, f64>,
    key: HashMap<String, f64>,
}
impl AlertGate {
    pub fn ask(&mut self, kind: AlertKind, key: &str, now: f64) -> bool {
        if self.told(kind, key, now) {
            return false;
        }
        // remembered even when the kind is too soon: a second caller in the same breath is the same news
        if now - self.kind.get(&kind).copied().unwrap_or(f64::NEG_INFINITY) < kind.gap() {
            if kind == AlertKind::Caller {
                self.tell(kind, key, now);
            }
            return false;
        }
        self.kind.insert(kind, now);
        self.tell(kind, key, now);
        if self.key.len() > 500 {
            self.key.retain(|_, t| now - *t <= 3_600_000.0);
        }
        true
    }
    pub fn told(&self, kind: AlertKind, key: &str, now: f64) -> bool {
        now - self
            .key
            .get(&format!("{}|{key}", kind.key()))
            .copied()
            .unwrap_or(f64::NEG_INFINITY)
            < kind.again()
    }
    /// Count as said, without a sound.
    pub fn tell(&mut self, kind: AlertKind, key: &str, now: f64) {
        self.key.insert(format!("{}|{key}", kind.key()), now);
    }
}

// ── one page sounds ──
// With the page open twice each alert played twice, a moment apart. Whichever page gets there first says it.
const CLAIMS: &str = "digital.alerts.said";
const CLAIM_MS: f64 = 240_000.0;
thread_local! {
    static TAB: String = format!("{:x}", (js_sys::Math::random() * 1e15) as u64);
    static CTX: RefCell<Option<web_sys::AudioContext>> = const { RefCell::new(None) };
    static LISTENERS: RefCell<Vec<(u32, Rc<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
    static UNTIL: Cell<f64> = const { Cell::new(0.0) };
    static LID: Cell<u32> = const { Cell::new(0) };
}
/// Which of these this page may say: those no other page has said in the last four minutes. Notes them in `said`.
pub fn claim(
    said: &mut HashMap<String, (String, f64)>,
    ids: &[String],
    tab: &str,
    now: f64,
) -> Vec<String> {
    said.retain(|_, (_, at)| now - *at < CLAIM_MS);
    let mine: Vec<String> = ids
        .iter()
        .filter(|id| said.get(*id).is_none_or(|(t, _)| t == tab))
        .cloned()
        .collect();
    for id in &mine {
        said.insert(id.clone(), (tab.to_string(), now));
    }
    mine
}
fn claim_now(ids: &[String]) -> bool {
    let go = || -> Option<bool> {
        let mut said: HashMap<String, (String, f64)> = HashMap::new();
        if let Some(Value::Object(o)) =
            local_get(CLAIMS).and_then(|s| serde_json::from_str(&s).ok())
        {
            for (k, v) in o {
                said.insert(
                    k,
                    (v.get("tab")?.as_str()?.to_string(), v.get("at")?.as_f64()?),
                );
            }
        }
        let tab = TAB.with(|t| t.clone());
        let mine = claim(&mut said, ids, &tab, now_ms());
        let out: serde_json::Map<String, Value> = said
            .into_iter()
            .map(|(k, (t, a))| (k, json!({ "tab": t, "at": a })))
            .collect();
        local_set(CLAIMS, &Value::Object(out).to_string());
        Some(!mine.is_empty())
    };
    go().unwrap_or(true)
}
pub async fn claim_alert(ids: Vec<String>) -> bool {
    // navigator.locks keeps two tabs from claiming at once
    let nav: JsValue = win().navigator().into();
    let locks = js_sys::Reflect::get(&nav, &"locks".into()).unwrap_or(JsValue::UNDEFINED);
    if locks.is_undefined() || locks.is_null() {
        return claim_now(&ids);
    }
    let ids2 = ids.clone();
    let cb = Closure::once_into_js(move || JsValue::from_bool(claim_now(&ids2)));
    let req = js_sys::Reflect::get(&locks, &"request".into())
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    let Some(req) = req else {
        return claim_now(&ids);
    };
    match req.call2(&locks, &"w1giv.alerts".into(), &cb) {
        Ok(p) => match p.dyn_into::<js_sys::Promise>() {
            Ok(p) => wasm_bindgen_futures::JsFuture::from(p)
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| claim_now(&ids)),
            Err(_) => claim_now(&ids),
        },
        Err(_) => claim_now(&ids),
    }
}

// ── sound ──
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioReady {
    Ready,
    Locked,
    No,
}
fn changed() {
    let l: Vec<Rc<dyn Fn()>> =
        LISTENERS.with(|l| l.borrow().iter().map(|(_, f)| f.clone()).collect());
    for f in l {
        f();
    }
}
fn has_audio() -> bool {
    js_sys::Reflect::has(&js_sys::global(), &"AudioContext".into()).unwrap_or(false)
}
pub fn audio_state() -> AudioReady {
    if !has_audio() {
        return AudioReady::No;
    }
    let running = CTX.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|c| c.state() == web_sys::AudioContextState::Running)
    });
    if running {
        AudioReady::Ready
    } else {
        AudioReady::Locked
    }
}
fn context() -> Option<web_sys::AudioContext> {
    if !has_audio() {
        return None;
    }
    CTX.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            let ctx = web_sys::AudioContext::new().ok()?;
            let cb = Closure::<dyn Fn()>::new(changed);
            ctx.set_onstatechange(Some(cb.as_ref().unchecked_ref()));
            cb.forget();
            *c = Some(ctx);
        }
        c.clone()
    })
}
/// Call from a click or key press: the browser lets sound start only then.
pub fn unlock_audio() {
    if let Some(c) = context() {
        if c.state() != web_sys::AudioContextState::Running {
            if let Ok(p) = c.resume() {
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
                    changed();
                });
            }
        }
    }
}
/// Frequency Hz, start s, length s, and how loud beside the others (1).
type Note = (f64, f64, f64, f64);
struct Tone {
    wave: web_sys::OscillatorType,
    level: f64,
    bell: bool,
    notes: Vec<Note>,
}
fn tone_of(kind: AlertKind) -> Tone {
    use web_sys::OscillatorType::*;
    match kind {
        AlertKind::Caller => Tone {
            wave: Sine,
            level: 0.75,
            bell: true,
            notes: vec![(659.0, 0.0, 0.9, 1.0), (523.0, 0.4, 1.2, 1.0)],
        },
        AlertKind::Big => Tone {
            wave: Triangle,
            level: 1.0,
            bell: false,
            notes: vec![
                (523.0, 0.0, 0.15, 1.0),
                (659.0, 0.15, 0.15, 1.0),
                (784.0, 0.3, 0.15, 1.0),
                (1047.0, 0.45, 0.8, 0.6),
                (784.0, 0.45, 0.8, 0.3),
                (659.0, 0.45, 0.8, 0.3),
            ],
        },
        AlertKind::Small => Tone {
            wave: Sine,
            level: 0.6,
            bell: true,
            notes: vec![(1319.0, 0.0, 1.0, 0.8), (2637.0, 0.0, 0.5, 0.2)],
        },
        AlertKind::Logged => Tone {
            wave: Triangle,
            level: 0.5,
            bell: false,
            notes: vec![(784.0, 0.0, 0.09, 1.0), (1175.0, 0.1, 0.28, 1.0)],
        },
        AlertKind::HamAlert => Tone {
            wave: Sine,
            level: 0.7,
            bell: true,
            notes: vec![
                (1568.0, 0.0, 0.18, 1.0),
                (1568.0, 0.16, 0.18, 1.0),
                (2093.0, 0.32, 0.5, 1.0),
            ],
        },
        AlertKind::Problem => Tone {
            wave: Square,
            level: 0.4,
            bell: false,
            notes: vec![
                (165.0, 0.0, 0.25, 1.0),
                (165.0, 0.38, 0.25, 1.0),
                (165.0, 0.76, 0.45, 1.0),
            ],
        },
    }
}
pub fn tone_length(kind: AlertKind) -> f64 {
    tone_of(kind)
        .notes
        .iter()
        .map(|(_, at, len, _)| at + len)
        .fold(0.0, f64::max)
}
const MAX_WAIT_S: f64 = 4.0;
/// Play a kind's tone now. False when the browser has not unlocked sound yet.
pub fn play_tone(kind: AlertKind, volume: f64) -> bool {
    let Some(c) = context() else { return false };
    if c.state() != web_sys::AudioContextState::Running || volume <= 0.0 {
        return false;
    }
    let t = tone_of(kind);
    let peak = volume.powf(1.5) * 0.65 * t.level;
    let until = UNTIL.with(|u| u.get());
    let cur = c.current_time();
    let from = (cur + 0.02).max(if until + 0.25 > cur {
        until + 0.25
    } else {
        0.0
    });
    if from - cur > MAX_WAIT_S {
        return true; // a pile of them already says it
    }
    UNTIL.with(|u| u.set(from + tone_length(kind)));
    for (f, at, len, loud) in t.notes {
        let (Ok(o), Ok(g)) = (c.create_oscillator(), c.create_gain()) else {
            continue;
        };
        let tt = from + at;
        let rise = (0.01f64).min(len / 4.0);
        let p = peak * loud;
        o.set_type(t.wave);
        o.frequency().set_value(f as f32);
        let gp = g.gain();
        let _ = gp.set_value_at_time(0.0, tt);
        let _ = gp.linear_ramp_to_value_at_time(p as f32, tt + rise);
        if t.bell {
            let _ = gp.exponential_ramp_to_value_at_time(0.0001, tt + len);
        } else {
            let _ = gp.set_value_at_time(p as f32, tt + len - (0.05f64).min(len / 3.0));
            let _ = gp.linear_ramp_to_value_at_time(0.0, tt + len);
        }
        let _ = o.connect_with_audio_node(&g);
        let _ = g.connect_with_audio_node(&c.destination());
        let _ = o.start_with_when(tt);
        let _ = o.stop_with_when(tt + len + 0.02);
    }
    true
}
/// A browser notification, only while this tab is out of sight and the browser allows it.
pub fn notify_hidden(title: &str, body: &str, tag: &str) {
    if !doc().hidden() {
        return;
    }
    if web_sys::Notification::permission() != web_sys::NotificationPermission::Granted {
        return;
    }
    let o = web_sys::NotificationOptions::new();
    o.set_body(body);
    o.set_tag(tag);
    if let Ok(n) = web_sys::Notification::new_with_options(title, &o) {
        let n2 = n.clone();
        let cb = Closure::<dyn Fn()>::new(move || {
            let _ = win().focus();
            n2.close();
        });
        n.set_onclick(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
}

/// The audio state as a signal; unlocked at the first click or key.
pub fn use_audio() -> RwSignal<AudioReady> {
    let s = RwSignal::new(audio_state());
    let id = LID.with(|i| {
        i.set(i.get() + 1);
        i.get()
    });
    LISTENERS.with(|l| {
        l.borrow_mut().push((
            id,
            Rc::new(move || {
                s.try_set(audio_state());
            }),
        ))
    });
    // some browsers allow sound at once on a page used often; the rest at the first click or key
    unlock_audio();
    s.set(audio_state());
    for e in ["pointerdown", "keydown"] {
        crate::util::listen(&win(), e, move |_: web_sys::Event| unlock_audio());
    }
    on_cleanup(move || LISTENERS.with(|l| l.borrow_mut().retain(|(i, _)| *i != id)));
    s
}

// ── newStations.ts ──
/// big: a new DXCC entity, CQ zone or state. small: anything else new.
#[derive(Clone, Debug)]
pub struct NewStation {
    pub call: String,
    pub key: String,
    pub big: bool,
    pub why: String,
}
pub struct NewOptions<'a> {
    pub filters: Filters,
    pub awards: Option<&'a WAwards>,
    pub advice: Option<&'a DigitalAdvice>,
    /// The station we are in a contact with.
    pub busy: Option<String>,
    pub stalled: Option<String>,
    /// When the page opened (ms): what was there before is not news.
    pub opened: f64,
    pub now: f64,
    pub hidden: bool,
}
/// The new stations of the last four periods (what the list shows) that a click would call, one entry each.
pub fn new_stations(inst: &WInstance, o: &NewOptions) -> Vec<NewStation> {
    if !inst.online {
        return vec![];
    }
    let ctx = row_ctx(inst, o.now, o.stalled.as_deref());
    let seek = seeking(&o.filters);
    let max_age = (if o.hidden { 90_000.0f64 } else { 0.0 }).max(4.0 * inst.period() * 1000.0);
    let mut out: Vec<NewStation> = vec![];
    let mut idx: HashMap<String, usize> = HashMap::new();
    for d in &inst.decodes {
        let call = bare(d.call());
        // a low-confidence decode may be a station that is not there; a real one is decoded again
        if d.call.as_deref().is_none_or(|c| c.is_empty())
            || d.to_me
            || d.old()
            || d.wspr.is_some()
            || d.low_confidence
            || d.not_for_me.as_deref().is_some_and(|s| !s.is_empty())
            || Some(&call) == o.busy.as_ref()
            || call == ctx.me
            || worked_here(d)
        {
            continue;
        }
        if ms(&d.at)
            < o.opened
                .max(inst.band_since.as_deref().map(ms).unwrap_or(0.0))
            || o.now - period_start(&d.utc, o.now) > max_age
        {
            continue;
        }
        if inst.logged.iter().any(|l| {
            l.id.is_some_and(|i| i != 0)
                && bare(&l.call) == call
                && d.band
                    .as_deref()
                    .is_none_or(|b| b.is_empty() || l.band.to_uppercase() == b.to_uppercase())
        }) {
            continue;
        }
        let a = o.advice.and_then(|a| a.calls.get(d.call()));
        if o.advice.is_some() && a.is_none() {
            continue; // too new for the server's word, which comes within seconds
        }
        let chips = if a.is_some() {
            vec![]
        } else {
            award_chips(
                d,
                inst.who.get(d.call()).and_then(|w| w.state.as_deref()),
                o.awards,
            )
        };
        let big = match a {
            Some(a) => a
                .why
                .iter()
                .any(|w| matches!(w.kind.as_str(), "entity" | "zone" | "state")),
            None => {
                d.needed.as_deref() == Some("entity")
                    || chips.iter().any(|c| c.text.starts_with("New "))
            }
        };
        // a station busy with someone else stays quiet until it can be called (a click on it would only queue it)
        let act = row_action(d, &ctx);
        if act.is_none() || act == Some(RowAction::Queue) {
            continue;
        }
        if !passes(
            d,
            &o.filters,
            &PassCtx {
                inst,
                awards: o.awards,
                advice: o.advice,
                action: None,
            },
        ) {
            continue;
        }
        // with nothing looked for, a new DXCC, CQ zone or state still sounds, however unlikely
        if !seek && !big {
            continue;
        }
        if o.busy.is_some() && !big {
            continue;
        }
        let grid = new_grid(a, &o.filters);
        // an unconfirmed grid alone lets a row through Looking for but rings nothing
        let reasons: Vec<&crate::api::digital::Why> = a
            .map(|a| {
                a.why
                    .iter()
                    .filter(|w| {
                        w.kind != "call"
                            && w.kind != "entity-band"
                            && w.weak.is_none()
                            && (w.kind != "grid-band-confirm"
                                || o.filters.looking == Looking::GridConfirm)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if grid.is_none()
            && !reasons.is_empty()
            && reasons
                .iter()
                .all(|w| w.kind == "grid-confirm" || w.kind == "grid-band-confirm")
        {
            continue;
        }
        let why = reasons
            .first()
            .map(|w| w.text.clone())
            .or_else(|| grid.as_ref().map(|g| format!("New grid: {g}")))
            .or_else(|| chips.first().map(|c| c.text.clone()))
            .unwrap_or_else(|| "New DXCC".into());
        let n = NewStation {
            call: d.call().to_string(),
            key: format!("{call}|{}", d.band.as_deref().unwrap_or("")),
            big,
            why,
        };
        match idx.get(&call) {
            Some(i) => out[*i] = n,
            None => {
                idx.insert(call, out.len());
                out.push(n);
            }
        }
    }
    out
}

/// A sound that was made, and what for.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub kind: AlertKind,
    pub text: String,
    pub at: f64,
}
#[derive(Clone, Copy)]
pub struct Alerts {
    pub settings: RwSignal<AlertSettings>,
    /// The newest first.
    pub said: RwSignal<Vec<Said>>,
}
impl Alerts {
    pub fn set(&self, s: AlertSettings) {
        self.settings.set(s);
        save_alerts(&s);
    }
}
#[derive(Default)]
struct Seen {
    key: String,
    callers: HashMap<String, String>,
    logged: String,
    notice: String,
    watchdog: bool,
    down: bool,
    busy: Option<String>,
    dx: String,
}
pub struct AlertInputs {
    pub inst: Memo<Option<WInstance>>,
    pub boot: Signal<Option<String>>,
    pub advice: RwSignal<Option<DigitalAdvice>>,
    pub busy: Signal<Option<String>>,
    pub stalled: Signal<Option<String>>,
    pub down: Signal<bool>,
    pub filters: Signal<Filters>,
    pub awards: Signal<Option<WAwards>>,
}
/// Watches WSJT-X's state and the advice for the things worth a sound, and puts waiting callers in the tab's title.
pub fn use_alerts(o: AlertInputs) -> Alerts {
    let settings = RwSignal::new(load_alerts());
    let said: RwSignal<Vec<Said>> = RwSignal::new(vec![]);
    let gate = Rc::new(RefCell::new(AlertGate::default()));
    let seen: Rc<RefCell<Option<Seen>>> = Rc::new(RefCell::new(None));
    let opened = now_ms();
    // sound still locked and the tab in view: nothing could be noticed, so it does not count as said
    let ready = move |kind: AlertKind| {
        settings.get_untracked().on[kind.idx()]
            && (audio_state() != AudioReady::Locked || doc().hidden())
    };
    let say = move |kind: AlertKind, keys: Vec<String>, title: String, body: String| {
        let note = {
            let (t, b) = (title.clone(), body.clone());
            move || notify_hidden(&t, &b, &format!("w1giv-{}", kind.key()))
        };
        if audio_state() != AudioReady::Ready {
            note(); // another page of ours that can make sound must still make it
            return;
        }
        let volume = settings.get_untracked().volume;
        wasm_bindgen_futures::spawn_local(async move {
            let ids = keys.iter().map(|k| format!("{}|{k}", kind.key())).collect();
            if !claim_alert(ids).await {
                return;
            }
            if play_tone(kind, volume) {
                said.try_update(|l| {
                    l.insert(
                        0,
                        Said {
                            kind,
                            text: title.clone(),
                            at: now_ms(),
                        },
                    );
                    l.truncate(6);
                });
            }
            note();
        });
    };
    let fire = {
        let gate = gate.clone();
        move |kind: AlertKind, key: String, title: String, body: String| {
            if ready(kind) && gate.borrow_mut().ask(kind, &key, now_ms()) {
                say(kind, vec![key], title, body);
            }
        }
    };
    {
        let (seen, fire) = (seen.clone(), fire.clone());
        Effect::new(move |_| {
            let Some(i) = o.inst.get() else { return };
            let boot = o.boot.get();
            let down = o.down.get();
            let busy = o.busy.get();
            let st = i.status.clone();
            let last = i.logged.first();
            let dxb = bare(st.as_ref().map(|s| s.dx_call.as_str()).unwrap_or(""));
            let now = Seen {
                key: format!(
                    "{}|{}|{}",
                    i.id,
                    boot.clone().unwrap_or_default(),
                    i.band.clone().unwrap_or_default()
                ),
                callers: i
                    .callers
                    .iter()
                    .map(|c| (bare(&c.call), c.at.clone()))
                    .collect(),
                logged: last
                    .map(|l| {
                        format!(
                            "{}|{}|{}",
                            l.at,
                            l.call,
                            l.id.map(|x| x.to_string()).unwrap_or_else(|| "null".into())
                        )
                    })
                    .unwrap_or_default(),
                notice: i.notice.as_ref().map(|n| n.at.clone()).unwrap_or_default(),
                watchdog: st.as_ref().is_some_and(|s| s.tx_watchdog),
                down,
                busy: busy.clone(),
                dx: dxb.clone(),
            };
            let was = seen.borrow_mut().replace(Seen {
                key: now.key.clone(),
                callers: now.callers.clone(),
                logged: now.logged.clone(),
                notice: now.notice.clone(),
                watchdog: now.watchdog,
                down: now.down,
                busy: now.busy.clone(),
                dx: now.dx.clone(),
            });
            let Some(was) = was else { return };
            if was.key != now.key {
                return; // the page (or the server) just started: what is there is not news
            }
            for c in &i.callers {
                let call = bare(&c.call);
                let before = was.callers.get(&call);
                // the station he called coming back is news (he asked for both); the rest of that contact is not
                let ends73 = {
                    let m = c.message.trim();
                    m.ends_with("73")
                        && m.len() >= 2
                        && m[..m.len() - 2]
                            .chars()
                            .last()
                            .is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_'))
                };
                if (before.is_none() || before.is_some_and(|b| c.at.as_str() > b.as_str()))
                    && now_ms() - ms(&c.at) < 60_000.0
                    && (opens_qso(&c.message)
                        || (Some(&call) != was.busy.as_ref() && call == dxb && !ends73))
                {
                    fire(
                        AlertKind::Caller,
                        call.clone(),
                        format!(
                            "{} {}",
                            c.call,
                            if call == was.dx {
                                "answered you"
                            } else {
                                "is calling you"
                            }
                        ),
                        c.message.clone(),
                    );
                }
            }
            if let Some(l) = last {
                if l.id.is_some_and(|x| x != 0) && now.logged != was.logged {
                    fire(
                        AlertKind::Logged,
                        now.logged.clone(),
                        format!("Logged {}", l.call),
                        format!("{} {}", l.band.to_lowercase(), l.mode),
                    );
                }
            }
            if let Some(n) = &i.notice {
                if n.level.as_deref() == Some("bad") && now.notice != was.notice {
                    fire(
                        AlertKind::Problem,
                        n.text.clone(),
                        "TX stopped".into(),
                        n.text.clone(),
                    );
                }
            }
            if now.watchdog && !was.watchdog {
                fire(
                    AlertKind::Problem,
                    "watchdog".into(),
                    "TX stopped".into(),
                    "WSJT-X's TX watchdog stopped transmitting.".into(),
                );
            }
            if now.down && !was.down {
                if let Some(b) = &busy {
                    fire(
                        AlertKind::Problem,
                        "radio".into(),
                        "The radio stopped answering".into(),
                        format!("The contact with {b} is cut off."),
                    );
                }
            }
        });
    }
    // new stations: those that come in together make one sound, the most important one's
    {
        let gate = gate.clone();
        let last_seq = Memo::new(move |_| o.inst.get().map(|i| i.last_seq));
        Effect::new(move |_| {
            o.advice.track();
            last_seq.track();
            o.busy.track();
            o.down.track();
            let Some(i) = o.inst.get_untracked() else {
                return;
            };
            if o.down.get_untracked() {
                return;
            }
            let busy = o.busy.get_untracked();
            let mut g = gate.borrow_mut();
            // he picked this one himself: it is no news when the call comes to nothing
            if let Some(b) = &busy {
                for k in [AlertKind::Big, AlertKind::Small] {
                    g.tell(
                        k,
                        &format!("{b}|{}", i.band.clone().unwrap_or_default()),
                        now_ms(),
                    );
                }
            }
            let advice = o.advice.get_untracked();
            let awards = o.awards.get_untracked();
            let found = new_stations(
                &i,
                &NewOptions {
                    filters: o.filters.get_untracked(),
                    awards: awards.as_ref(),
                    advice: advice.as_ref(),
                    busy: busy.clone(),
                    stalled: o.stalled.get_untracked(),
                    opened,
                    now: now_ms(),
                    hidden: doc().hidden(),
                },
            );
            let news: Vec<NewStation> = found
                .into_iter()
                .filter(|n| {
                    let k = if n.big {
                        AlertKind::Big
                    } else {
                        AlertKind::Small
                    };
                    ready(k) && g.ask(k, &n.key, now_ms())
                })
                .collect();
            drop(g);
            let Some(big) = [true, false]
                .into_iter()
                .find(|b| news.iter().any(|n| n.big == *b))
            else {
                return;
            };
            let of: Vec<&NewStation> = news.iter().filter(|n| n.big == big).collect();
            let first = of[0];
            say(
                if big {
                    AlertKind::Big
                } else {
                    AlertKind::Small
                },
                of.iter().map(|n| n.key.clone()).collect(),
                format!(
                    "{}: {}{}",
                    first.call,
                    first.why,
                    if of.len() > 1 {
                        format!(", and {} more", of.len() - 1)
                    } else {
                        String::new()
                    }
                ),
                of.iter()
                    .map(|n| format!("{}: {}", n.call, n.why))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        });
    }
    // the tab's title says who is waiting
    let tick = use_now(5000);
    let title = Memo::new(move |_| {
        tick.track();
        let Some(i) = o.inst.get() else {
            return String::new();
        };
        let w: Vec<String> = waiting_callers(&i, o.busy.get().as_deref(), 180_000.0, now_ms())
            .into_iter()
            .filter(|c| opens_qso(&c.message))
            .map(|c| c.call)
            .collect();
        if w.is_empty() {
            String::new()
        } else {
            format!(
                "({}) {} calling{} · W1GIV",
                w.len(),
                w[0],
                if w.len() > 1 {
                    format!(" and {} more", w.len() - 1)
                } else {
                    String::new()
                }
            )
        }
    });
    Effect::new(move |prev: Option<String>| {
        // put back only while it is still ours: on the way out the next page has already set its own
        if let Some(p) = prev.filter(|p| !p.is_empty()) {
            if doc().title() == p {
                doc().set_title("Digital · W1GIV");
            }
        }
        let t = title.get();
        if !t.is_empty() {
            doc().set_title(&t);
        }
        t
    });
    on_cleanup(move || {
        if let Some(t) = title.try_get_untracked().filter(|t| !t.is_empty()) {
            if doc().title() == t {
                doc().set_title("Digital · W1GIV");
            }
        }
    });
    Alerts { settings, said }
}
