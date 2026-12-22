//! Which callsign the side panel shows (web/src/callpanel.ts), opened from any CallLink, the palette or a screen.
use crate::{
    api::{Awards, Entity},
    util::*,
};
use leptos::prelude::*;
use std::cell::RefCell;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct CallInfo {
    pub call: String,
    /// MHz, when the caller knows where the station is ("Work this station" fills it in).
    pub freq: Option<f64>,
    /// FT8, SSB, CW...
    pub mode: Option<String>,
    /// Their grid as heard on the air, for the distance when the lookup has none.
    pub grid: Option<String>,
}
impl CallInfo {
    pub fn call(c: &str) -> Self {
        Self {
            call: c.to_string(),
            ..Default::default()
        }
    }
}
#[derive(Clone)]
pub struct Open {
    pub info: CallInfo,
    pub from: Option<send_wrapper::SendWrapper<web_sys::HtmlElement>>,
}

thread_local! { static OPEN: RefCell<Option<RwSignal<Option<Open>>>> = const { RefCell::new(None) }; static SETTLING: RefCell<f64> = const { RefCell::new(0.0) }; }
pub fn open_signal() -> RwSignal<Option<Open>> {
    OPEN.with(|o| *o.borrow_mut().get_or_insert_with(|| RwSignal::new(None)))
}

/// The page moves when the panel opens or closes, so the second click of a double click could land on a row that was not
/// there for the first one, and on Digital a click on a row transmits. Clicks on the page are ignored for this long.
pub const SETTLE_MS: f64 = 600.0;
pub fn settle() {
    SETTLING.with(|s| *s.borrow_mut() = now_ms() + SETTLE_MS);
}
fn settling() -> f64 {
    SETTLING.with(|s| *s.borrow())
}
pub fn is_halt(el: &web_sys::Element) -> bool {
    el.closest("button").ok().flatten().map_or(false, |b| {
        b.text_content()
            .unwrap_or_default()
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "halt")
    })
}
/// Window capture listener: true when this click must not reach the page.
pub fn swallows(el: Option<&web_sys::Element>) -> bool {
    if now_ms() >= settling() {
        return false;
    }
    let Some(el) = el else { return false };
    if el.closest("#main").ok().flatten().is_none() {
        return false;
    }
    !is_halt(el)
}
pub fn swallows_key(key: &str, repeat: bool, el: Option<&web_sys::Element>) -> bool {
    if key != "Enter" && key != " " {
        return false;
    }
    let Some(el) = el else { return false };
    if el.closest("#main").ok().flatten().is_none()
        || el
            .closest("input, textarea, select")
            .ok()
            .flatten()
            .is_some()
        || is_halt(el)
    {
        return false;
    }
    repeat || now_ms() < settling()
}

/// Open the panel on a call; `from` gets the keyboard focus back when it closes.
pub fn open_call(info: CallInfo, from: Option<web_sys::HtmlElement>) {
    let call = info.call.trim().to_uppercase();
    if call.is_empty() {
        return;
    }
    settle();
    let sig = open_signal();
    let keep = from.or_else(|| sig.get_untracked().and_then(|o| o.from.map(|f| f.take())));
    sig.set(Some(Open {
        info: CallInfo { call, ..info },
        from: keep.map(send_wrapper::SendWrapper::new),
    }));
}
pub fn close_call() {
    let s = open_signal();
    if s.get_untracked().is_none() {
        return;
    }
    settle();
    s.set(None);
}

/// The log form on Operate, filled in: /?call=K9ZZA&freq=14.074&mode=FT8 (freq in MHz).
pub fn work_url(i: &CallInfo) -> String {
    let mut q = vec![("call", i.call.trim().to_uppercase())];
    if let Some(f) = i.freq.filter(|f| *f != 0.0) {
        q.push(("freq", format!("{f}")));
    }
    if let Some(m) = &i.mode {
        if !m.is_empty() {
            q.push(("mode", m.to_uppercase()));
        }
    }
    if let Some(g) = &i.grid {
        if !g.is_empty() {
            q.push(("grid", g.clone()));
        }
    }
    format!(
        "/{}",
        crate::api::query(&q.iter().map(|(k, v)| (*k, v.clone())).collect::<Vec<_>>())
    )
}
pub fn logbook_url(call: &str) -> String {
    format!("/logbook?q={}", enc(call))
}

/// Whether what was typed could be a callsign: letters and a digit, at least three characters.
pub fn looks_like_call(s: &str) -> bool {
    let t = s.trim();
    let ok =
        t.len() >= 3 && t.len() <= 15 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '/');
    ok && t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| c.is_ascii_alphabetic())
}

// ── what a call would be good for ──
const STATES: &str = "AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY";
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub text: String,
    pub tone: &'static str,
}
/// What a contact with this station would add to DXCC and WAS, from the log's award counts. None: its country is unknown.
pub fn needs_for(
    a: &Awards,
    dxcc: Option<i64>,
    entity: Option<&str>,
    state: Option<&str>,
    band: Option<&str>,
) -> Option<Vec<Need>> {
    if dxcc.is_none() && entity.is_none() {
        return None;
    }
    if band.map_or(false, |b| b.eq_ignore_ascii_case("60M")) {
        return Some(vec![Need {
            text: "A 60m contact counts for no DXCC or state award".into(),
            tone: "none",
        }]);
    }
    let mut out = vec![];
    let e: Option<&Entity> = a.dxcc.entities.iter().find(|x| match dxcc {
        Some(d) => x.dxcc.parse::<i64>().ok() == Some(d),
        None => entity.map_or(false, |en| x.country.eq_ignore_ascii_case(en)),
    });
    let name = entity
        .map(String::from)
        .or_else(|| e.map(|e| e.country.clone()))
        .unwrap_or_else(|| "This country".into());
    match e {
        None => out.push(Need {
            text: format!("New country: {name}"),
            tone: "new",
        }),
        Some(e) => {
            if !e.confirmed {
                out.push(Need {
                    text: format!("{name} worked, not confirmed yet"),
                    tone: "unconfirmed",
                });
            }
            if let Some(b) = band {
                if !e.bands.iter().any(|x| x.eq_ignore_ascii_case(b)) {
                    out.push(Need {
                        text: format!("{name} is new on {}", b.to_lowercase()),
                        tone: "new",
                    });
                }
            }
        }
    }
    let st = state.map(|s| s.trim().to_uppercase()).unwrap_or_default();
    if !st.is_empty()
        && STATES.split(' ').any(|x| x == st)
        && [291, 6, 110].contains(&dxcc.unwrap_or(0))
    {
        match a.was.states.iter().find(|x| x.state == st) {
            None => out.push(Need {
                text: format!("New state: {st}"),
                tone: "new",
            }),
            Some(w) if !w.confirmed => out.push(Need {
                text: format!("{st} worked, not confirmed yet"),
                tone: "unconfirmed",
            }),
            _ => {}
        }
    }
    Some(if out.is_empty() {
        vec![Need {
            text: "Nothing new for DXCC or WAS".into(),
            tone: "none",
        }]
    } else {
        out
    })
}

// ── recent calls, this browser ──
const RECENT: &str = "w1giv-recent-calls";
pub fn recent_calls() -> Vec<String> {
    local_get(RECENT)
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}
pub fn remember_call(call: &str) {
    let mut l: Vec<String> = recent_calls().into_iter().filter(|c| c != call).collect();
    l.insert(0, call.to_string());
    l.truncate(8);
    local_set(RECENT, &serde_json::to_string(&l).unwrap_or_default());
}
