//! Add a QSO from another time: an old paper log, or a radio the computer cannot see. The server checks it as it is
//! typed (which station it lands on, whether it is already in the log) and refuses what does not add up
//! (web/src/components/log/AddQso.tsx).
use super::{draft::use_draft, duplicates::Duplicates, fields::*};
use crate::{
    api::{
        self, Qso,
        logentry::{self, EntryCheck},
    },
    router::A,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Place {
    pub profile: String,
    pub my_grid: String,
    pub my_state: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggest {
    pub name: String,
    pub grid: String,
    pub qth: String,
    pub state: String,
}
fn today() -> String {
    String::from(js_sys::Date::new_0().to_iso_string())
        .chars()
        .take(10)
        .collect()
}

#[component]
pub fn AddQso(
    #[prop(optional, into)] call: String,
    #[prop(optional, into)] draft: Option<String>,
    #[prop(optional)] on_call: Option<Callback<String>>,
    #[prop(optional)] on_saved: Option<Callback<Qso>>,
    #[prop(optional)] suggest: Option<Signal<Option<Suggest>>>,
    #[prop(default = true)] autofocus: bool,
) -> impl IntoView {
    // the time starts empty: the moment of typing is not when an old QSO happened
    let c0 = call.clone();
    let v = use_draft(draft.clone(), move || Values {
        call: c0,
        date: today(),
        ..Default::default()
    });
    let place = use_draft(draft.as_ref().map(|d| format!("{d}.place")), Place::default);
    let check = RwSignal::new(None::<EntryCheck>);
    let tried = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let err = RwSignal::new(String::new());
    let done = RwSignal::new(None::<(Qso, String)>);
    let set = Callback::new(move |p: Patch| {
        let mut call_changed = None;
        v.update(|x| {
            let old_mode = x.mode.clone();
            for (k, val) in p.iter() {
                if *k == "call" {
                    call_changed = Some(val.clone());
                }
                x.put(k, val.clone());
            }
            // the usual report follows the mode until one is typed
            if p.iter().any(|(k, _)| *k == "mode") {
                for k in ["rstSent", "rstRcvd"] {
                    if x.get(k) == usual_rst(&old_mode) {
                        let n_ = usual_rst(&x.mode).to_string();
                        x.put(k, n_);
                    }
                }
            }
        });
        if let (Some(c), Some(f)) = (call_changed, on_call) {
            f.run(c);
        }
        err.set(String::new());
    });
    // an unstarted form kept from another day starts today
    {
        let x = v.get_untracked();
        if x.call.is_empty() {
            v.update(|x| x.date = today());
        } else if let Some(f) = on_call {
            f.run(x.call);
        }
    }

    let entry = move || -> Value {
        let x = v.get();
        let pl = place.get();
        let time = parse_time(&x.time);
        let mhz = if x.freq.is_empty() {
            None
        } else {
            api::rigs::parse_mhz(&x.freq)
        };
        let mut e = json!({ "call": x.call, "when": if !x.date.is_empty() && !time.is_empty() { format!("{}T{}", x.date, time) } else { String::new() }, "mode": x.mode, "band": x.band,
            "rstSent": x.rst_sent, "rstRcvd": x.rst_rcvd, "name": x.name, "grid": x.grid, "qth": x.qth, "state": x.state, "comment": x.comment, "power": x.power, "rig": x.rig, "antenna": x.antenna });
        if !x.freq.is_empty() {
            e["freq"] = json!(match mhz {
                Some(m) => m.to_string(),
                None => x.freq.clone(),
            });
        }
        if !pl.profile.is_empty() {
            e["profile"] = json!(pl.profile);
        }
        if !pl.my_grid.is_empty() {
            e["myGrid"] = json!(pl.my_grid);
        }
        if !pl.my_state.is_empty() {
            e["myState"] = json!(pl.my_state);
        }
        e
    };
    let latest = Rc::new(Cell::new(0u32));
    {
        let latest = latest.clone();
        Effect::new(move |_| {
            let e = entry();
            let g = latest.get() + 1;
            latest.set(g);
            let latest = latest.clone();
            after(250, move || {
                if latest.get() != g {
                    return;
                }
                spawn_local(async move {
                    if let Ok(c) = logentry::check_entry(&e).await {
                        if latest.get() == g {
                            check.sset(Some(c));
                        }
                    }
                });
            });
        });
    }

    let dup = move || check.get().map(|c| c.duplicates).unwrap_or_default();
    let save = move |duplicate_ok: bool| {
        if busy.get_untracked() {
            return;
        }
        tried.set(true);
        err.set(String::new());
        done.set(None);
        busy.set(true);
        let mut e = entry();
        if let Some(s) = check.get_untracked().and_then(|c| c.station) {
            e["station"] = json!(s.id);
        }
        e["duplicateOk"] = json!(duplicate_ok);
        spawn_local(async move {
            match logentry::add_entry(&e).await {
                Ok(r) => {
                    done.sset(Some((
                        r.qso.clone(),
                        format!(
                            "Logged {}, {} {} UTC, to {}. {}",
                            r.qso.call,
                            date(&r.qso.time),
                            utc(&r.qso.time),
                            r.station
                                .as_ref()
                                .map(|s| s.name.clone())
                                .unwrap_or(r.qso.station.clone()),
                            r.fate
                        ),
                    )));
                    // the next line of the same paper log: same day, band and rig, a new time and call
                    v.supdate(|x| {
                        let n_ = Values {
                            date: x.date.clone(),
                            band: x.band.clone(),
                            mode: x.mode.clone(),
                            rst_sent: usual_rst(&x.mode).into(),
                            rst_rcvd: usual_rst(&x.mode).into(),
                            freq: x.freq.clone(),
                            power: x.power.clone(),
                            rig: x.rig.clone(),
                            antenna: x.antenna.clone(),
                            ..Default::default()
                        };
                        *x = n_;
                    });
                    tried.sset(false);
                    check.sset(None);
                    if let Some(f) = on_call {
                        f.srun(String::new());
                    }
                    if let Some(f) = on_saved {
                        f.srun(r.qso);
                    }
                }
                Err(x) => {
                    let c: Option<EntryCheck> = x
                        .body
                        .as_ref()
                        .filter(|b| b.get("problems").map_or(false, |p| p.is_array()))
                        .and_then(|b| serde_json::from_value(b.clone()).ok());
                    let had_problems = c.as_ref().map_or(false, |c| !c.problems.is_empty());
                    let is_dup = c.as_ref().map_or(false, |c| c.duplicate);
                    if let Some(c) = c {
                        check.sset(Some(c));
                    }
                    if !is_dup {
                        err.sset(if had_problems {
                            String::new()
                        } else {
                            format!("Not logged: {}", x.message)
                        });
                    }
                }
            }
            busy.sset(false);
        });
    };
    let save2 = save.clone();
    let st = move || check.get().and_then(|c| c.station);
    let when = move || {
        entry()
            .get("when")
            .and_then(|w| w.as_str())
            .map_or(false, |w| !w.is_empty())
    };
    let mobile = move || st().map_or(false, |s| s.kind == "mobile");
    let defaults = Signal::derive(move || check.get().map(|c| c.defaults));
    let offer = move || {
        suggest.and_then(|s| s.get()).filter(|s| {
            let x = v.get();
            (!s.name.is_empty() && x.name.is_empty())
                || (!s.grid.is_empty() && x.grid.is_empty())
                || (!s.qth.is_empty() && x.qth.is_empty())
                || (!s.state.is_empty() && x.state.is_empty())
        })
    };
    view! {
        <form aria-label="Add a QSO from another time" on:submit=move |e| { e.prevent_default(); save(false); } style="display: flex; flex-direction: column; gap: 12px; min-width: 0">
            <div style=FIELD_GRID>
                <QsoFields v=v set=set defaults=defaults autofocus=autofocus />
                <label style="display: flex; flex-direction: column; gap: 5px; grid-column: span 2; min-width: 0"><span class="ss-label">"Station"</span>
                    <select class="ss-input" prop:value=move || place.get().profile on:change=move |e| { let x = value_of(&e); place.update(|p| p.profile = x); }>
                        <option value="">{move || format!("By the date{}", if place.get().profile.is_empty() && when() { st().map(|s| format!(": {}", s.name)).unwrap_or_default() } else { String::new() })}</option>
                        {move || check.get().map(|c| c.choices).unwrap_or_default().into_iter().map(|s| { let id = s.id.clone(); view! { <option value=s.id.clone() selected=move || place.get().profile == id>{format!("{} · {}", s.name, s.grid)}</option> } }).collect_view()}</select></label>
                {move || mobile().then(|| view! {
                    <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"My grid"</span><input class="ss-input m" prop:value=move || place.get().my_grid on:input=move |e| { let x = value_of(&e); place.update(|p| p.my_grid = x); } /></label>
                    <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"My state"</span><input class="ss-input m" maxlength="2" prop:value=move || place.get().my_state on:input=move |e| { let x = value_of(&e).to_uppercase(); place.update(|p| p.my_state = x); } /></label> })}
            </div>
            {move || offer().map(|s| { let s2 = s.clone(); view! { <div style="font-size: 12px; color: var(--muted); display: flex; gap: 8px; align-items: center; flex-wrap: wrap">
                "Today "{v.get().call}" is "{let t = [s.name.clone(), s.qth.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "); if t.is_empty() { s.grid.clone() } else { t }}"."
                <button type="button" class="ss-btn" style="height: 26px" on:click=move |_| { let x = v.get_untracked(); set.run(vec![("name", if x.name.is_empty() { s2.name.clone() } else { x.name }), ("grid", if x.grid.is_empty() { s2.grid.clone() } else { x.grid }), ("qth", if x.qth.is_empty() { s2.qth.clone() } else { x.qth }), ("state", if x.state.is_empty() { s2.state.clone() } else { x.state })]); }>"Fill in"</button></div> } })}
            <div aria-live="polite" style="display: flex; flex-direction: column; gap: 8px">
                {move || st().filter(|s| when() && !s.archive).map(|s| view! { <div style="font-size: 13px"><span style="color: var(--muted)">"Logged to"</span>" "<b>{s.name.clone()}</b>" · "<span class="m">{s.callsign.clone()}" "{s.grid.clone()}</span>". "{check.get().map(|c| c.fate).unwrap_or_default()}</div> })}
                {move || check.get().filter(|c| !c.problems.is_empty() && (tried.get() || v.get().call.len() >= 3)).map(|c| view! { <ul style=format!("margin: 0; padding-left: 18px; font-size: 13px; color: {}", if tried.get() { "var(--bad-ink)" } else { "var(--muted)" })>{c.problems.iter().map(|p| view! { <li>{p.clone()}</li> }).collect_view()}</ul> })}
                {move || check.get().map(|c| c.warnings.into_iter().map(|w| view! { <div style="font-size: 13px; color: var(--warn-ink)">{w}</div> }).collect_view())}
                {move || { let no_problems = check.get().map_or(true, |c| c.problems.is_empty()); let s2 = save2.clone(); view! { <Duplicates list=dup()>{no_problems.then(|| view! { <button type="button" class="ss-btn" disabled=move || busy.get() on:click=move |_| s2(true)>"It is a different contact, log it too"</button> })}</Duplicates> } }}
                {move || { let e = err.get(); (!e.is_empty()).then(|| view! { <div role="alert" style="font-size: 13px; color: var(--bad-ink)">{e}</div> }) }}
                {move || done.get().map(|(q, t)| view! { <div role="status" class="ss-good" style="border-radius: 10px; padding: 8px 12px; font-size: 13px">{t}" "<A to=format!("/qso/{}", q.id)>"Open it"</A></div> })}
            </div>
            <div style="display: flex; gap: 8px; justify-content: flex-end">
                <button type="button" class="ss-btn" on:click=move |_| { let d = v.get_untracked().date; v.set(Values { date: d, ..Default::default() }); place.set(Place::default()); tried.set(false); err.set(String::new()); done.set(None); if let Some(f) = on_call { f.run(String::new()); } }>"Clear"</button>
                // a likely duplicate is saved with its own button, never by Enter
                <button type="submit" class="ss-btn ss-btn-primary" disabled=move || busy.get() || !dup().is_empty()>{move || if busy.get() { "Logging…".to_string() } else if let Some(s) = st().filter(|s| when() && !s.archive) { format!("Log to {}", s.name) } else { "Log QSO".to_string() }}</button>
            </div>
        </form>
    }
}
