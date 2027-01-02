//! The page's live data: WSJT-X's state twice a second, and the server's advice every two seconds
//! (web/src/components/digital/useWsjtx.ts). Both keep the last good answer when a poll fails.
use crate::api::digital::{self, DigitalAdvice};
use crate::api::wsjtx::*;
use crate::api::{ApiResult, decode_pub, request_raw};
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use send_wrapper::SendWrapper;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};
use wasm_bindgen::{JsCast, prelude::Closure};

/// Date.now(), refreshed every `ms`.
pub fn use_now(ms: u32) -> RwSignal<f64> {
    let s = RwSignal::new(now_ms());
    every(ms, move || s.set(now_ms()));
    s
}

/// Calls `f` every second while the tab is hidden: a browser slows a hidden page's own timers, to as little as one a
/// minute, but not a worker's.
pub fn use_hidden_tick(f: Rc<dyn Fn()>) {
    type W = (web_sys::Worker, Closure<dyn Fn(web_sys::MessageEvent)>);
    let w: Rc<RefCell<Option<W>>> = Rc::new(RefCell::new(None));
    let see = {
        let w = w.clone();
        Rc::new(move || {
            if !doc().hidden() {
                if let Some((x, _)) = w.borrow_mut().take() {
                    x.terminate();
                }
                return;
            }
            if w.borrow().is_some() {
                return;
            }
            if let Ok(x) = web_sys::Worker::new("/tick.js") {
                let f = f.clone();
                let cb = Closure::<dyn Fn(web_sys::MessageEvent)>::new(move |_| f());
                x.set_onmessage(Some(cb.as_ref().unchecked_ref()));
                *w.borrow_mut() = Some((x, cb));
            }
        })
    };
    see();
    {
        let see = see.clone();
        listen(&doc(), "visibilitychange", move |_: web_sys::Event| see());
    }
    let w = SendWrapper::new(w);
    on_cleanup(move || {
        if let Some((x, _)) = w.borrow_mut().take() {
            x.terminate();
        }
    });
}

/// The width of an element, kept current.
pub fn use_width(node: NodeRef<leptos::html::Div>) -> RwSignal<f64> {
    let w = RwSignal::new(0.0);
    let keep: StoredValue<Option<SendWrapper<(web_sys::ResizeObserver, Closure<dyn Fn()>)>>> =
        StoredValue::new(None);
    Effect::new(move |_| {
        if let Some(el) = node.get() {
            if keep.with_value(|k| k.is_some()) {
                return;
            }
            let e: web_sys::Element = el.clone().unchecked_into();
            let e2 = e.clone();
            let cb = Closure::<dyn Fn()>::new(move || w.set(e2.client_width() as f64));
            if let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
                ro.observe(&e);
                w.set(e.client_width() as f64);
                keep.set_value(Some(SendWrapper::new((ro, cb))));
            }
        }
    });
    on_cleanup(move || {
        let _ = keep.try_with_value(|k| {
            if let Some(k) = k {
                k.0.disconnect();
            }
        });
    });
    w
}

#[derive(Default)]
struct Held {
    seqn: u32,
    boot: Option<String>,
    since: i64,
    decodes: HashMap<String, Vec<WDecode>>,
    raw: String,
}
#[derive(Clone, Copy)]
pub struct Wsjtx {
    pub data: RwSignal<Option<WsjtxReply>>,
    pub err: RwSignal<String>,
    pub awards: RwSignal<Option<WAwards>>,
}
/// Poll with `since`: only new decodes come back, merged here; a server restart (a new boot) fetches everything again.
pub fn use_wsjtx() -> Wsjtx {
    let out = Wsjtx {
        data: RwSignal::new(None),
        err: RwSignal::new(String::new()),
        awards: RwSignal::new(None),
    };
    let held = Rc::new(RefCell::new(Held::default()));
    let (at, busy) = (Rc::new(RefCell::new(0.0f64)), Rc::new(RefCell::new(false)));
    let alive = RwSignal::new(true);
    let load: Rc<dyn Fn()> = Rc::new(move || {
        // one at a time, unless the last one hangs
        if *busy.borrow() && now_ms() - *at.borrow() < 5000.0 {
            return;
        }
        *busy.borrow_mut() = true;
        *at.borrow_mut() = now_ms();
        let (seqn, since) = {
            let h = held.borrow();
            (h.seqn, h.since)
        };
        let (held, busy) = (held.clone(), busy.clone());
        spawn_local(async move {
            let path = if since > 0 {
                format!("/api/wsjtx?since={since}")
            } else {
                "/api/wsjtx".to_string()
            };
            let r = request_raw("GET", &path, None).await;
            *busy.borrow_mut() = false;
            if alive.try_get_untracked() != Some(true) || held.borrow().seqn != seqn {
                return;
            }
            let r = match r {
                Ok(r) => r,
                Err(e) => {
                    out.err.sset(e.message);
                    return;
                }
            };
            let d: WsjtxReply = match decode_pub::<WsjtxReply>(&r) {
                Ok(d) => d,
                Err(e) => {
                    out.err.sset(e.message);
                    return;
                }
            };
            let mut h = held.borrow_mut();
            if h.since != 0 && d.boot != h.boot {
                *h = Held {
                    seqn: h.seqn + 1,
                    ..Default::default()
                };
                return;
            }
            out.err.sset(String::new());
            if let Some(a) = &d.awards {
                out.awards.sset(Some(a.clone()));
            }
            if r.text == h.raw {
                return; // nothing new: nothing to draw
            }
            let mut decodes: HashMap<String, Vec<WDecode>> = HashMap::new();
            let mut next = d.clone();
            let mut max_seq = h.since;
            for i in next.instances.iter_mut() {
                let before: Vec<WDecode> = if h.since != 0 {
                    h.decodes.get(&i.id).cloned().unwrap_or_default()
                } else {
                    vec![]
                };
                let first = i.first_seq.map(|f| f as f64).unwrap_or(f64::INFINITY);
                let all: Vec<WDecode> = if i.decodes.is_empty()
                    && !before.is_empty()
                    && before[0].seq as f64 >= first
                {
                    before
                } else {
                    let mut v: Vec<WDecode> = before
                        .into_iter()
                        .chain(std::mem::take(&mut i.decodes))
                        .filter(|x| x.seq as f64 >= first)
                        .collect();
                    if v.len() > 400 {
                        v.drain(..v.len() - 400);
                    }
                    v
                };
                decodes.insert(i.id.clone(), all.clone());
                i.decodes = all;
                max_seq = max_seq.max(i.last_seq);
            }
            *h = Held {
                seqn: h.seqn,
                boot: d.boot.clone(),
                since: max_seq,
                decodes,
                raw: r.text.clone(),
            };
            drop(h);
            out.data.sset(Some(next));
        });
    });
    load();
    {
        let l = load.clone();
        every(500, move || l()); // fast: an answer has about 2 s between the end of decoding and our next period
    }
    on_cleanup(move || alive.set(false));
    use_hidden_tick(load);
    out
}

/// The server's advice; None while there is none (an older server, or it stopped answering). `kick` changing asks
/// again now. `need`: suggest only these (award, grid, gridband).
pub fn use_advice(
    instance: Signal<Option<String>>,
    kick: Signal<String>,
    need: Signal<String>,
) -> RwSignal<Option<DigitalAdvice>> {
    let a: RwSignal<Option<DigitalAdvice>> = RwSignal::new(None);
    let at = Rc::new(RefCell::new(0.0f64));
    let next = Rc::new(RefCell::new(0.0f64));
    let inst: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(instance.get_untracked()));
    let load: Rc<dyn Fn()> = {
        let (at, next, inst) = (at.clone(), next.clone(), inst.clone());
        Rc::new(move || {
            let Some(asked) = inst.borrow().clone().filter(|s| !s.is_empty()) else {
                return;
            };
            if now_ms() < *next.borrow() {
                return;
            }
            *next.borrow_mut() = now_ms() + 8000.0; // until this one answers
            let only = need.get_untracked();
            let (at, next, inst) = (at.clone(), next.clone(), inst.clone());
            spawn_local(async move {
                let r: ApiResult<DigitalAdvice> = digital::full_advice(&asked, &only).await;
                match r {
                    Ok(x) => {
                        *next.borrow_mut() =
                            now_ms() + if doc().hidden() { 5000.0 } else { 1900.0 };
                        if inst.borrow().as_deref() != Some(asked.as_str()) {
                            return;
                        }
                        *at.borrow_mut() = now_ms();
                        a.try_set(Some(x));
                    }
                    Err(e) => {
                        let m = e.message.to_lowercase();
                        *next.borrow_mut() = now_ms()
                            + if m.contains("404")
                                || m.contains("not found")
                                || m.contains("no route")
                            {
                                60_000.0
                            } else {
                                5000.0
                            };
                        if now_ms() - *at.borrow() > 15_000.0 {
                            a.try_set(None);
                        }
                    }
                }
            });
        })
    };
    {
        let (load, next, inst) = (load.clone(), next.clone(), inst.clone());
        Effect::new(move |_| {
            let i = instance.get();
            if *inst.borrow() != i {
                *inst.borrow_mut() = i;
                a.set(None);
                *next.borrow_mut() = 0.0;
            }
            load();
        });
    }
    {
        let l = load.clone();
        every(1000, move || l());
    }
    use_hidden_tick(load.clone());
    // something changed (a new message, TX on or off): ask sooner, but never against a server that has no advice
    {
        let (load, at, next) = (load.clone(), at.clone(), next.clone());
        Effect::new(move |_| {
            kick.track();
            let t = *at.borrow();
            if t != 0.0 && now_ms() - t < 10_000.0 {
                let n = next.borrow().min(t + 600.0);
                *next.borrow_mut() = n;
                load();
            }
        });
    }
    a
}

/// A press on something that may move or be redrawn before the button comes up. The browser sends a click only when the
/// element under the pointer is the same one at both ends; here what was under the pointer as it went down is what
/// counts, whatever the page does in between.
pub struct Press<T: 'static> {
    down: Rc<RefCell<Option<Down<T>>>>,
    /// performance.now() of the last press seen to here: the click the browser sends after it is not another.
    done: Rc<Cell<f64>>,
    /// performance.now() of the last scrolling by a finger: the tap that stops it is no answer.
    swept: Rc<Cell<f64>>,
}
/// How a press ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LetGo {
    /// Where it began, or on the same row.
    Here,
    /// Somewhere else.
    Away,
    /// A finger that rested too long for a tap.
    Long,
}
struct Down<T> {
    what: T,
    on: Option<web_sys::Element>,
    touch: bool,
    id: i32,
    x: f64,
    y: f64,
    at: f64,
}
impl<T> Clone for Press<T> {
    fn clone(&self) -> Self {
        Press {
            down: self.down.clone(),
            done: self.done.clone(),
            swept: self.swept.clone(),
        }
    }
}
/// A press let go this far from where it began (px), and not on the row it began on, is a drag or a change of mind.
const SLOP: f64 = 12.0;
/// A finger or pen down for longer is not a tap (ms).
const TAP_MS: f64 = 700.0;
/// A page that a finger threw still moves while its scroll events come closer together than this (ms).
const SWEEP_MS: f64 = 200.0;
pub fn perf_now() -> f64 {
    win().performance().map(|p| p.now()).unwrap_or(0.0)
}
impl<T: 'static> Press<T> {
    /// `on` is the row pressed: letting go anywhere on it counts.
    pub fn start(&self, e: &web_sys::PointerEvent, on: Option<web_sys::Element>, what: T) {
        let touch = e.pointer_type() != "mouse";
        // it stops the page: the browser sends a click if it takes it for one, and that is heard by itself
        if touch && perf_now() - self.swept.get() < SWEEP_MS {
            return;
        }
        *self.down.borrow_mut() = Some(Down {
            what,
            on,
            touch,
            id: e.pointer_id(),
            x: e.client_x() as f64,
            y: e.client_y() as f64,
            at: perf_now(),
        });
    }
    /// The button or a finger is down on it (for 1.5 s at most: then it is no click any more for the layout).
    pub fn held(&self) -> bool {
        self.down
            .borrow()
            .as_ref()
            .is_some_and(|d| perf_now() - d.at < 1500.0)
    }
    /// Whether this click belongs to a press already seen to. The keyboard's and a screen reader's never do (no count).
    pub fn seen(&self, e: &web_sys::MouseEvent) -> bool {
        e.detail() != 0 && perf_now() - self.done.get() < 700.0
    }
}
/// `fire` runs when a press that `start` was told of is let go, with how it ended; a finger that scrolls is none.
pub fn use_press<T: 'static>(fire: impl Fn(T, LetGo) + 'static) -> Press<T> {
    let p = Press {
        down: Rc::new(RefCell::new(None)),
        done: Rc::new(Cell::new(f64::NEG_INFINITY)),
        swept: Rc::new(Cell::new(f64::NEG_INFINITY)),
    };
    {
        let p = p.clone();
        listen_capture(&win(), "pointerup", move |e: web_sys::PointerEvent| {
            let Some(d) = p.down.borrow_mut().take_if(|d| d.id == e.pointer_id()) else {
                return;
            };
            let t = perf_now();
            p.done.set(t);
            let (dx, dy) = (e.client_x() as f64 - d.x, e.client_y() as f64 - d.y);
            let same_row = || {
                let to = e
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                !d.touch
                    && d.on
                        .as_ref()
                        .zip(to)
                        .is_some_and(|(row, to)| row.contains(Some(&to)))
            };
            let how = if d.touch && t - d.at > TAP_MS {
                LetGo::Long
            } else if dx.hypot(dy) <= SLOP || same_row() {
                LetGo::Here
            } else {
                LetGo::Away
            };
            fire(d.what, how);
        });
    }
    // from the browser taking a touch for a scroll until the page has come to rest
    let sweeping = Rc::new(Cell::new(false));
    {
        let (swept, sweeping) = (p.swept.clone(), sweeping.clone());
        listen_capture(&win(), "scroll", move |_: web_sys::Event| {
            let t = perf_now();
            if sweeping.get() || t - swept.get() < SWEEP_MS {
                swept.set(t);
            }
        });
    }
    for end in ["touchend", "touchcancel"] {
        let (swept, sweeping) = (p.swept.clone(), sweeping.clone());
        listen_capture(&win(), end, move |e: web_sys::Event| {
            // the last finger has left
            let left = js_sys::Reflect::get(&e, &"touches".into())
                .and_then(|t| js_sys::Reflect::get(&t, &"length".into()))
                .ok()
                .and_then(|n| n.as_f64())
                .unwrap_or(0.0);
            if left == 0.0 && sweeping.replace(false) {
                swept.set(perf_now());
            }
        });
    }
    {
        let p = p.clone();
        // a finger that scrolls
        listen_capture(&win(), "pointercancel", move |e: web_sys::PointerEvent| {
            if e.pointer_type() != "mouse" {
                sweeping.set(true);
                p.swept.set(perf_now());
            }
            // no click follows it
            p.down.borrow_mut().take_if(|d| d.id == e.pointer_id());
        });
    }
    p
}
