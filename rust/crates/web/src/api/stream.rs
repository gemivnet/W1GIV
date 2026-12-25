//! Server-sent events, one connection per URL shared by every user, closed while the tab is hidden
//! (port of sharedStream in web/src/api/rigs.ts).
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

type Cb = Rc<dyn Fn(Option<Value>, bool)>;
struct Shared {
    down: bool,
    last: Option<Value>,
    users: Vec<(u32, Cb)>,
    es: Option<web_sys::EventSource>,
    keep: Vec<Closure<dyn Fn(web_sys::MessageEvent)>>,
    keep_err: Vec<Closure<dyn Fn(web_sys::Event)>>,
    vis: Option<Closure<dyn Fn()>>,
}
thread_local! { static STREAMS: RefCell<HashMap<String, Rc<RefCell<Shared>>>> = RefCell::new(HashMap::new()); static NEXT: RefCell<u32> = const { RefCell::new(0) }; }

fn tell(s: &Rc<RefCell<Shared>>) {
    let (last, down, users): (Option<Value>, bool, Vec<Cb>) = {
        let b = s.borrow();
        (
            b.last.clone(),
            b.down,
            b.users.iter().map(|u| u.1.clone()).collect(),
        )
    };
    for u in users {
        u(last.clone(), down);
    }
}
fn open(url: &str, s: &Rc<RefCell<Shared>>) {
    if s.borrow().es.is_some() {
        return;
    }
    let Ok(es) = web_sys::EventSource::new(url) else {
        return;
    };
    let s2 = s.clone();
    let on_msg = Closure::<dyn Fn(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
        if let Some(t) = e.data().as_string() {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                {
                    let mut b = s2.borrow_mut();
                    b.last = Some(v);
                    b.down = false;
                }
                tell(&s2);
            }
        }
    });
    es.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
    let s3 = s.clone();
    let on_err = Closure::<dyn Fn(web_sys::Event)>::new(move |_| {
        s3.borrow_mut().down = true;
        tell(&s3);
    });
    es.set_onerror(Some(on_err.as_ref().unchecked_ref()));
    let mut b = s.borrow_mut();
    b.keep.push(on_msg);
    b.keep_err.push(on_err);
    b.es = Some(es);
}
fn close(s: &Rc<RefCell<Shared>>) {
    let mut b = s.borrow_mut();
    if let Some(es) = b.es.take() {
        es.close();
    }
    b.keep.clear();
    b.keep_err.clear();
}

/// Subscribe; the returned id goes to `unsubscribe`.
pub fn subscribe(url: &str, on: impl Fn(Option<Value>, bool) + 'static) -> Box<dyn FnOnce()> {
    let id = NEXT.with(|n| {
        let mut n = n.borrow_mut();
        *n += 1;
        *n
    });
    let existing = STREAMS.with(|m| m.borrow().get(url).cloned());
    let sh = match existing {
        Some(s) => s,
        None => {
            let s = Rc::new(RefCell::new(Shared {
                down: false,
                last: None,
                users: vec![],
                es: None,
                keep: vec![],
                keep_err: vec![],
                vis: None,
            }));
            STREAMS.with(|m| m.borrow_mut().insert(url.to_string(), s.clone()));
            let (s2, u2) = (s.clone(), url.to_string());
            let vis = Closure::<dyn Fn()>::new(move || {
                if crate::util::doc().hidden() {
                    close(&s2);
                } else {
                    open(&u2, &s2);
                }
            });
            let _ = crate::util::doc()
                .add_event_listener_with_callback("visibilitychange", vis.as_ref().unchecked_ref());
            s.borrow_mut().vis = Some(vis);
            if !crate::util::doc().hidden() {
                open(url, &s);
            }
            s
        }
    };
    let cb: Cb = Rc::new(on);
    {
        let b = sh.borrow();
        if b.last.is_some() || b.down {
            cb(b.last.clone(), b.down);
        }
    }
    sh.borrow_mut().users.push((id, cb));
    let url = url.to_string();
    Box::new(move || {
        let empty = {
            let mut b = sh.borrow_mut();
            b.users.retain(|u| u.0 != id);
            b.users.is_empty()
        };
        if empty {
            STREAMS.with(|m| {
                let mut m = m.borrow_mut();
                if m.get(&url).map(|x| Rc::ptr_eq(x, &sh)).unwrap_or(false) {
                    m.remove(&url);
                }
            });
            close(&sh);
            if let Some(v) = sh.borrow_mut().vis.take() {
                let _ = crate::util::doc().remove_event_listener_with_callback(
                    "visibilitychange",
                    v.as_ref().unchecked_ref(),
                );
            }
        }
    })
}
