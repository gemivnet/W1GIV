//! Tune and Log buttons for a net or sked (web/src/components/nets/TuneLog.tsx and netFreq.ts). The radio moves only on a
//! click. When a memory channel on the active rig holds the net (same frequency, mode family and tone), Tune selects that
//! channel, so the repeater's shift and tone come too.
use crate::{
    api::{self, rigs},
    bandplan,
    components::spots::log_form_url,
    router::go,
    ui::*,
    util::*,
};
use futures::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use std::{cell::RefCell, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub struct NetFreq {
    pub mhz: f64,
    pub mode: &'static str,
    /** A repeater or tone to set by hand: the radio is only put on the listening frequency. */
    pub by_hand: bool,
    pub text: String,
}

fn mode_of(said: &str) -> Option<&'static str> {
    Some(match said {
        "SSB" | "PHONE" | "VOICE" => "",
        "USB" => "USB",
        "LSB" => "LSB",
        "CW" => "CW",
        "FM" | "NFM" => "FM",
        "AM" => "AM",
        "FT8" | "FT4" | "DIGITAL" | "DATA" => "PKTUSB",
        _ => return None,
    })
}
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The first frequency in an amateur band in the text; None when there is none (a link node, a web address).
pub fn parse_net_freq(text: &str, mode: &str) -> Option<NetFreq> {
    let c: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // \d{1,4}(?:\.\d+)?
        let mut j = i;
        while j < c.len() && j - i < 4 && c[j].is_ascii_digit() {
            j += 1;
        }
        let mut dec = false;
        if j + 1 < c.len() && c[j] == '.' && c[j + 1].is_ascii_digit() {
            dec = true;
            j += 1;
            while j < c.len() && c[j].is_ascii_digit() {
                j += 1;
            }
        }
        let tok: String = c[i..j].iter().collect();
        i = j;
        let mut mhz: f64 = tok.parse().unwrap_or(0.0);
        let has_dot = dec;
        if !has_dot && mhz >= 1800.0 && mhz <= 9999.0 {
            mhz /= 1000.0;
        } // 3860 kHz
        let b = bandplan::BANDS.iter().find(|x| mhz >= x.lo && mhz <= x.hi);
        // a bare whole number is a date, a channel or a node unless it was kHz
        if b.is_none() || (!has_dot && tok.parse::<f64>().unwrap_or(0.0) < 1800.0) {
            continue;
        }
        let found = text
            .split(|ch: char| !word(ch))
            .find(|w| ["USB", "LSB", "SSB", "CW", "FM", "AM"].contains(&w.to_uppercase().as_str()))
            .unwrap_or("");
        let said_full = if !mode.is_empty() { mode } else { found };
        let said = said_full.trim().to_uppercase();
        let said = said
            .split(|ch: char| ch.is_whitespace() || ch == '/' || ch == ',')
            .next()
            .unwrap_or("")
            .to_string();
        let vhf_fm = mhz >= 29.5
            && !(mhz >= 50.0 && mhz < 50.6)
            && !(mhz >= 144.0 && mhz < 144.4)
            && !(mhz >= 432.0 && mhz < 432.5);
        let side = if mhz >= 10.0 {
            "USB"
        } else if mhz >= 5.25 && mhz <= 5.45 {
            "USB"
        } else {
            "LSB"
        };
        let set = match mode_of(&said) {
            Some(m) => {
                if m.is_empty() {
                    side
                } else {
                    m
                }
            }
            None => {
                if vhf_fm {
                    "FM"
                } else {
                    side
                }
            }
        };
        return Some(NetFreq {
            mhz,
            mode: set,
            by_hand: set == "FM",
            text: text.to_string(),
        });
    }
    None
}
/// What to tell the log form: SSB rather than a sideband's radio name; nothing for data, which could be any mode.
pub fn log_mode(f: &NetFreq) -> &'static str {
    match f.mode {
        "USB" | "LSB" => "SSB",
        "PKTUSB" => "",
        m => m,
    }
}

/// A number `\d{2,3}(?:\.\d)?\b` at the start of `c`, with its length.
fn tone_num(c: &[char]) -> Option<(f64, usize)> {
    let digits = c.iter().take_while(|x| x.is_ascii_digit()).count().min(3);
    for nd in (2..=digits).rev() {
        for dec in [true, false] {
            let mut len = nd;
            if dec {
                if c.get(nd) == Some(&'.') && c.get(nd + 1).map_or(false, |x| x.is_ascii_digit()) {
                    len = nd + 2;
                } else {
                    continue;
                }
            }
            if c.get(len).map_or(true, |x| !word(*x)) {
                return Some((c[..len].iter().collect::<String>().parse().ok()?, len));
            }
        }
    }
    None
}
/// The CTCSS tone a net's text gives ("147.120+ · 123.0 Hz", "PL 103.5"), in Hz; None when none is given.
pub fn net_tone(text: &str) -> Option<f64> {
    let c: Vec<char> = text.chars().collect();
    let low: Vec<char> = text.to_lowercase().chars().collect();
    let starts = |i: usize, w: &str| {
        low.len() >= i + w.len() && low[i..i + w.len()].iter().collect::<String>() == w
    };
    for i in 0..c.len() {
        let kw = if starts(i, "pl") && (i == 0 || !word(c[i - 1])) {
            2
        } else if starts(i, "ctcss") {
            5
        } else if starts(i, "tone") {
            4
        } else {
            continue;
        };
        let mut j = i + kw;
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        if c.get(j) == Some(&':') {
            j += 1;
        }
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        if let Some((v, _)) = tone_num(&c[j..]) {
            return Some(v);
        }
    }
    // \b(\d{2,3}\.\d)\s*Hz\b
    for i in 0..c.len() {
        if !c[i].is_ascii_digit() || (i > 0 && word(c[i - 1])) {
            continue;
        }
        for nd in [3usize, 2] {
            if i + nd + 2 > c.len()
                || !c[i..i + nd].iter().all(|x| x.is_ascii_digit())
                || c[i + nd] != '.'
                || !c[i + nd + 1].is_ascii_digit()
            {
                continue;
            }
            let mut j = i + nd + 2;
            while j < c.len() && c[j].is_whitespace() {
                j += 1;
            }
            if starts(j, "hz") && c.get(j + 2).map_or(true, |x| !word(*x)) {
                return c[i..i + nd + 2].iter().collect::<String>().parse().ok();
            }
        }
    }
    None
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub rig: i64,
    pub label: String,
}
/// The part of a library entry that finds a net's channel.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemLite {
    pub freq: f64,
    pub mode: String,
    pub tone: Option<f64>,
    pub tone_mode: String,
    pub radios: Vec<Channel>,
}
/// FM, AM, SSB, CW or data: a channel holds a net only in the same family.
fn family(m: &str) -> &'static str {
    let u = m.to_uppercase();
    if ["FM", "NFM", "FMN", "WFM", "DV"].contains(&u.as_str()) {
        "FM"
    } else if ["AM", "AMN", "SAM"].contains(&u.as_str()) {
        "AM"
    } else if ["USB", "LSB", "SSB"].contains(&u.as_str()) {
        "SSB"
    } else if u.starts_with("CW") {
        "CW"
    } else {
        "data"
    }
}
/// The channel on `rig` that holds this net: the same receive frequency (within 500 Hz), the same mode family, and the
/// net's tone when it lists one. None when no channel fits, or when several do and nothing tells them apart.
pub fn net_channel(f: &NetFreq, mems: &[MemLite], rig: i64) -> Option<String> {
    let tone = net_tone(&f.text);
    let mut on: Vec<(String, Option<f64>)> = vec![];
    for m in mems {
        if (m.freq - f.mhz * 1e6).abs() > 500.0 || family(&m.mode) != family(f.mode) {
            continue;
        }
        let Some(ch) = m.radios.iter().find(|r| r.rig == rig) else {
            continue;
        };
        let mt = if m.tone_mode == "Tone" || m.tone_mode == "TSQL" {
            m.tone
        } else {
            None
        };
        on.push((ch.label.clone(), mt));
    }
    let fit: Vec<&(String, Option<f64>)> = match tone {
        None => on.iter().collect(),
        Some(t) => on
            .iter()
            .filter(|c| c.1.map_or(false, |x| (x - t).abs() < 0.05))
            .collect(),
    };
    let mut labels: Vec<String> = vec![];
    for c in &fit {
        if !labels.contains(&c.0) {
            labels.push(c.0.clone());
        }
    }
    if labels.len() == 1 {
        return Some(labels[0].clone());
    }
    // several channels on the frequency with no tone to choose by: only if they all hold the same thing
    if tone.is_none() && labels.len() > 1 {
        let mut tones: Vec<Option<f64>> = vec![];
        for c in &fit {
            if !tones.contains(&c.1) {
                tones.push(c.1);
            }
        }
        if tones.len() == 1 {
            return Some(labels[0].clone());
        }
    }
    None
}

type Mems = Shared<LocalBoxFuture<'static, Arc<Vec<MemLite>>>>;
thread_local! { static MEMS: RefCell<Option<(f64, Mems)>> = const { RefCell::new(None) }; }
/// One load of the library for every Tune on the page (the directory shows dozens), kept for 5 minutes.
fn memories() -> Mems {
    MEMS.with(|m| {
        let mut m = m.borrow_mut();
        if m.as_ref().map_or(true, |(at, _)| now_ms() - at > 300_000.0) {
            let f = async {
                match api::get::<Vec<MemLite>>("/api/rigs/memories").await {
                    Ok(l) => Arc::new(l),
                    Err(_) => {
                        MEMS.with(|m| *m.borrow_mut() = None);
                        Arc::new(vec![])
                    }
                }
            }
            .boxed_local()
            .shared();
            *m = Some((now_ms(), f));
        }
        m.as_ref().unwrap().1.clone()
    })
}

#[component]
pub fn TuneLog(
    freqs: Vec<String>,
    #[prop(optional, into)] mode: String,
    #[prop(optional, into)] call: Option<String>,
    #[prop(into)] name: String,
    note: Callback<String>,
) -> impl IntoView {
    let rig_l = use_load(|| rigs::list());
    let mems = RwSignal::new(None::<Arc<Vec<MemLite>>>);
    spawn_local(async move {
        mems.sset(Some(memories().await));
    });
    let busy = RwSignal::new(false);
    let mut seen: Vec<f64> = vec![];
    let parsed: Vec<NetFreq> = freqs
        .iter()
        .filter_map(|f| parse_net_freq(f, &mode))
        .filter(|f| {
            if seen.contains(&f.mhz) {
                false
            } else {
                seen.push(f.mhz);
                true
            }
        })
        .take(4)
        .collect();
    let first = parsed.first().cloned();
    let had_freqs = !freqs.is_empty();
    let no_ctl = move || {
        rig_l
            .state
            .get()
            .data
            .map(|l| rigs::rig_control_why(l.iter().find(|r| r.active)))
            .unwrap_or_default()
    };
    let list = {
        let parsed = parsed.clone();
        move || {
            let active = rig_l
                .state
                .get()
                .data
                .and_then(|l| l.into_iter().find(|r| r.active));
            let m = mems.get();
            parsed
                .iter()
                .map(|f| {
                    let ch = match (&active, &m) {
                        (Some(a), Some(m)) => net_channel(f, m, a.id),
                        _ => None,
                    };
                    (f.clone(), ch)
                })
                .collect::<Vec<_>>()
        }
    };
    let name_s = name.clone();
    let tune = move |f: NetFreq, ch: Option<String>| {
        busy.set(true);
        let name = name_s.clone();
        spawn_local(async move {
            let r = match &ch {
                Some(c) => rigs::tune_active_memory(c).await.map(|_| {
                    format!(
                        "On channel {c} ({:.3} MHz) for {name}: its shift and tone came with it.",
                        f.mhz
                    )
                }),
                None => rigs::set_active_rig(&rigs::Tune {
                    freq: (f.mhz * 1e6).round() as i64,
                    mode: Some(f.mode),
                })
                .await
                .map(|_| {
                    format!(
                        "Tuned to {:.3} MHz {} for {name}.{}",
                        f.mhz,
                        f.mode,
                        if f.by_hand {
                            " No memory channel holds it, so set the offset and tone on the radio."
                        } else {
                            ""
                        }
                    )
                }),
            };
            match r {
                Ok(m) => note.srun(m),
                Err(e) => note.srun(format!("Not tuned: {}", e.message)),
            }
            busy.sset(false);
        });
    };
    let log_label = match &call {
        Some(c) => format!("Log {c}"),
        None => "Log a contact".to_string(),
    };
    let log_url = log_form_url(
        call.as_deref().unwrap_or(""),
        first.as_ref().map(|f| (f.mhz * 1e6).round() as i64),
        first.as_ref().map(log_mode).unwrap_or(""),
    );
    view! {
        <div style="display: flex; gap: 8px; flex-wrap: wrap; align-items: center">
            {move || list().into_iter().map(|(f, ch)| {
                let n = no_ctl();
                let title = if !n.is_empty() { n } else if let Some(c) = &ch { format!("Select memory channel {c} ({:.3} MHz) on the active rig", f.mhz) } else { format!("Set the active rig to {:.3} MHz {}", f.mhz, f.mode) };
                let label = format!("Tune {}{:.3}", ch.as_ref().map(|c| format!("{c} · ")).unwrap_or_default(), f.mhz);
                let tune = tune.clone();
                view! { <button type="button" class="ss-btn" disabled=move || busy.get() || !no_ctl().is_empty() title=title on:click=move |_| tune(f.clone(), ch.clone())>{label}</button> }
            }).collect_view()}
            <button type="button" class="ss-btn" title="Open the log form" on:click=move |_| go(&log_url)>{log_label}</button>
            {(first.is_none() && had_freqs).then(|| view! { <span style="font-size: 12px; color: var(--muted)">"No radio frequency is listed, so there is nothing to tune."</span> })}
            {move || { let n = no_ctl(); (first.is_some() && !n.is_empty()).then(|| view! { <span style="font-size: 12px; color: var(--muted)">{n}</span> }) }}
        </div>
    }
}
