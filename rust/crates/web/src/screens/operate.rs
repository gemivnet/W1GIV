//! Operate: the main station screen. Real: header, Recent, log form (now or another time), worked-before, lookup
//! (/api/lookup), next net, spots (/api/spots), conditions (/api/solar), next contest and satellite pass. The radio
//! panel is live through rigctld when the active rig answers, else set by hand. Port of web/src/screens/Operate.tsx.
//!
//! THIS SCREEN MOVES THE RADIO. Every request it can send, with the exact condition (React line / this file's `tune`):
//!   - POST /api/rigs/active/set {freq?, mode?} is sent ONLY by `tune` (Operate.tsx:81-87), and `tune` returns without
//!     sending anything unless the active rig is online and answering (Operate.tsx:82). Callers:
//!       mode button / the Mode select (pickMode, Operate.tsx:166): {mode}, or in a 60 m channel {freq, mode} together;
//!       band button (pickBand, Operate.tsx:187): {freq, mode} of the band target, none when it is the band already shown;
//!       60 m channel buttons (goTo, Operate.tsx:177): {freq, mode};
//!       the typed frequency (commitFreq, Operate.tsx:194): {freq} on Enter or leaving the box with a valid number;
//!       "Tune to <label>" (tuneTo, Operate.tsx:288), disabled unless the radio is online;
//!       a spot row or its frequency button (pickSpot, Operate.tsx:305): the call goes into the form and the radio tunes.
//!     Nothing tunes on its own: a link or the offAir effect only moves the numbers on the page.
//!   - POST /api/logentry/check on every change of the call, band, mode, station count or rig of a contact "now"
//!     (Operate.tsx:339-345): asks the server what logging would do; logs nothing, never touches the radio.
//!   - POST /api/logentry (submit, Operate.tsx:349): logs a contact; only with a call, a frequency, and when the radio
//!     is not somewhere else than a "work this station" link said (`apart`); the button is disabled on a likely duplicate.
//!   - Reads only: GET /api/rigs/active, /api/qsos (Recent, worked before), /api/lookup/:call, /api/spots, /api/solar,
//!     /api/contests, /api/sats/next, /api/nets/next.
use crate::{
    api::{
        self, Qso,
        contest::no_spotting_help,
        logentry::{self, Defaults, EntryCheck},
        logsvc, lookup,
        lookup::Lookup,
        nets, rigs,
        rigs::{RigState, use_rig_state},
        sats, solar,
        spots::{self, SpotQuery, spot_freq, why},
    },
    app::{app, live_station},
    bandplan::{BANDS, BandDef, band_target},
    components::{
        calllink::{CallLink, qrz_url},
        icon::Icon,
        log::{
            addqso::{AddQso, Suggest},
            draft::use_draft,
            duplicates::Duplicates,
            fields::{MineFields, Patch, Values},
            list::band_name,
            target::{Target, from_hamlib, target_from, target_of},
        },
        radiogate::RadioPart,
        statusicon::StatusIcon,
    },
    geo::{grid_to_lat_lon, miles, path_to},
    router::{A, replace, router},
    ui::*,
    util::*,
};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MODES: [&str; 6] = ["LSB", "USB", "CW", "AM", "FM", "DATA"];
/// Data modes to log; the server files each under its ADIF mode and submode.
const DATA_MODES: [&str; 9] = [
    "FT8", "FT4", "RTTY", "PSK31", "JS8", "OLIVIA", "JT65", "MSK144", "Q65",
];
/// US 60 m: the four channels (USB dial 1.5 kHz below each centre) and FT8, as Operate's 60 m buttons.
const CHANNELS_60: [(&str, f64, &str); 5] = [
    ("5332", 5.3305, "USB"),
    ("5348", 5.3465, "USB"),
    ("5373", 5.3715, "USB"),
    ("5405", 5.4035, "USB"),
    ("FT8 5357", 5.357, "DATA"),
];
const MUTED: &str = "color: var(--muted)";

fn def_rst(m: &str) -> &'static str {
    match m {
        "CW" => "599",
        "DATA" => "",
        _ => "59",
    }
}
/// The panel's buttons as hamlib mode names.
fn to_hamlib(m: &str) -> &str {
    if m == "DATA" { "PKTUSB" } else { m }
}
/// S meter: dB over S9 to lit segments out of 20 (S1-S9 fill 12, +60 dB fills the rest).
fn segs(db: f64) -> i64 {
    let v = if db <= 0.0 {
        ((db + 54.0) / 54.0 * 12.0).round()
    } else {
        12.0 + (db / 60.0 * 8.0).round()
    };
    v.clamp(0.0, 20.0) as i64
}
fn band_of(mhz: f64) -> Option<&'static BandDef> {
    BANDS.iter().find(|b| mhz >= b.lo && mhz <= b.hi)
}
fn js(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn qth_of(l: &Lookup) -> String {
    let state = l.state.clone().filter(|s| !s.is_empty());
    [
        l.city.clone(),
        state.clone(),
        if state.is_some() {
            None
        } else {
            l.country.clone()
        },
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(", ")
}
fn lookup_sources(l: &Lookup) -> String {
    let mut seen: Vec<String> = vec![];
    for v in l.from.values() {
        let n = lookup::source_label(v);
        if !seen.contains(&n) {
            seen.push(n);
        }
    }
    seen.join(", ")
}
fn some(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|x| !x.is_empty())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Form {
    call: String,
    name: String,
    grid: String,
    qth: String,
    notes: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Wanted {
    mhz: f64,
    mode: Option<String>,
    label: String,
    call: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Aside {
    f: Form,
    sent: String,
    rcvd: String,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Known {
    No,
    Radio,
    Hand,
}
#[derive(Clone, Debug, PartialEq)]
struct Note {
    ok: bool,
    text: String,
    id: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct Hand {
    mhz: Option<f64>,
    md: String,
}
#[derive(Clone, Debug, PartialEq)]
struct Worked {
    rows: Vec<Qso>,
    total: i64,
    for_: String,
}
#[derive(Clone, Debug, PartialEq)]
struct Looked {
    l: Lookup,
    for_: String,
}

#[component]
pub fn Operate() -> impl IntoView {
    let a = app();
    let now = RwSignal::new(now_ms());
    every(1000, move || now.set(now_ms()));
    let narrow = use_narrow();
    let live = Memo::new(move |_| live_station(&a.stations.get(), &local_today()));

    // Radio panel: frequency in MHz, mode and band feed the log form. `known`: the radio or the operator set it (the
    // number the page starts with is neither, and must not end up in the log). What the radio said counts only while
    // it answers: once it is off, its last frequency is not where the next contact was made.
    let known = RwSignal::new(Known::No);
    let mhz = RwSignal::new(14.205f64);
    let md = RwSignal::new("USB".to_string());
    let editing = RwSignal::new(false);
    let freq_text = RwSignal::new(String::new());
    // Rig control: the active rig through rigctld on the shack Pi. When it answers, the radio is the source of truth.
    let rig = use_load(|| async { Ok(rigs::active().await.ok()) });
    let rig_data = Memo::new(move |_| rig.state.get().data.flatten());
    let rs = use_rig_state("active");
    let online = Memo::new(move |_| {
        rs.get()
            .map_or(false, |r| r.status == "online" && !r.unreachable)
    });
    /// Show what the radio has (after a change, or when the server refused one: never a frequency it does not have).
    let follow = move |st: Option<RigState>| {
        let Some(st) = st else { return };
        if st.status != "online" {
            return;
        }
        if let Some(f) = st.freq.filter(|f| *f != 0.0) {
            mhz.sset(f.round() / 1e6);
            known.sset(Known::Radio);
        }
        if let Some(m) = from_hamlib(st.mode.as_deref()) {
            md.sset(m.into());
        }
    };
    let rs_freq = Memo::new(move |_| rs.get().and_then(|r| r.freq));
    let rs_mode = Memo::new(move |_| rs.get().and_then(|r| r.mode));
    Effect::new(move |_| {
        online.get();
        rs_freq.get();
        rs_mode.get();
        if online.get_untracked() {
            follow(rs.try_get_untracked().flatten());
        } else if known.get_untracked() == Known::Radio {
            known.set(Known::No);
        }
    });
    let by_hand = move || {
        if online.get_untracked() {
            Known::Radio
        } else {
            Known::Hand
        }
    };
    let tune_err = RwSignal::new(String::new());
    let tune_note = RwSignal::new(String::new());
    // Operate.tsx:81. The ONLY place that sends POST /api/rigs/active/set, and only for an online rig.
    let tune = move |v: Value| {
        if !online.get_untracked() {
            return;
        }
        spawn_local(async move {
            match rigs::set("active", &v).await {
                Ok(st) => {
                    tune_err.sset(String::new());
                    tune_note.sset(st.notice.clone().unwrap_or_default());
                    follow(Some(st));
                }
                Err(e) => {
                    tune_err.sset(e.message);
                    tune_note.sset(String::new());
                    follow(rs.try_get_untracked().flatten());
                }
            }
        });
    };
    let bnd = Memo::new(move |_| band_of(mhz.get()));

    // Log form
    let f = use_draft(Some("operate.form".into()), Form::default);
    // which fields the lookup filled in: kept with the form, or a kept form's old name and grid stay when the call changes
    let auto = use_draft(Some("operate.auto".into()), BTreeMap::<String, String>::new);
    let data_mode = RwSignal::new(local_get("operate.dataMode").unwrap_or("FT8".into()));
    let sent = use_draft(Some("operate.sent".into()), || def_rst("USB").to_string());
    let rcvd = use_draft(Some("operate.rcvd".into()), || def_rst("USB").to_string());
    // with no call typed there is no report to keep
    if f.get_untracked().call.is_empty() {
        sent.set(def_rst("USB").into());
        rcvd.set(def_rst("USB").into());
    }
    let busy = RwSignal::new(false);
    let note = RwSignal::new(None::<Note>);
    let mhz_text = RwSignal::new(None::<String>);
    let when = use_draft(Some("operate.when".into()), || "now".to_string());
    // rig, power and antenna for QSOs logged now; they stay for the next one
    let mine = use_draft(Some("operate.mine".into()), Values::default);
    let mine_open = RwSignal::new(false);
    // A QSO made on another radio (a tube rig) than the one the computer reads: that one's frequency and mode are typed
    let other_rig = Memo::new(move |_| {
        let m = mine.get().rig;
        online.get()
            && !m.is_empty()
            && rig_data.get().map_or(true, |r| {
                m != if r.model.is_empty() {
                    r.name.clone()
                } else {
                    r.model.clone()
                }
            })
    });
    let hand = RwSignal::new(Hand {
        mhz: None,
        md: "USB".into(),
    });
    let log_mhz = Memo::new(move |_| {
        if other_rig.get() {
            hand.get().mhz
        } else if known.get() != Known::No {
            Some(mhz.get())
        } else {
            None
        }
    });
    let log_md = Memo::new(move |_| {
        if other_rig.get() {
            hand.get().md
        } else {
            md.get()
        }
    });
    let log_band = Memo::new(move |_| log_mhz.get().and_then(band_of));
    // the usual report follows the mode, however it changed (the radio's own knob too), until one is typed
    let reported = StoredValue::new(log_md.get_untracked());
    Effect::new(move |_| {
        let m = log_md.get();
        let was = def_rst(&reported.get_value());
        let is = def_rst(&m);
        reported.set_value(m);
        if was != is {
            sent.update(|x| {
                if x == was {
                    *x = is.into()
                }
            });
            rcvd.update(|x| {
                if x == was {
                    *x = is.into()
                }
            });
        }
    });
    let past_open = RwSignal::new(when.get_untracked() == "past"); // opened once: it keeps what was typed when switched away
    let past_call = RwSignal::new(String::new());
    // "Work this station", from another page or a spot: the call goes in the form, the frequency waits for its button
    let wanted = use_draft(Some("operate.target".into()), || None::<Wanted>);
    // a frequency belongs to the station it was for: another call in the form has nothing to do with it
    let target = Memo::new(move |_| {
        wanted
            .get()
            .filter(|w| w.call.as_ref().map_or(true, |c| *c == f.get().call.trim()))
    });
    let aside = use_draft(Some("operate.aside".into()), || None::<Aside>);
    /// Something in the form was typed, not filled in from a spot.
    let typed =
        RwSignal::new(!f.get_untracked().call.is_empty() || !f.get_untracked().notes.is_empty());
    // a form left half filled in is for a contact going on now: after ten minutes it is set aside, not under Enter
    let touched = use_draft(Some("operate.at".into()), now_ms);
    {
        let cur = f.get_untracked();
        if !cur.call.is_empty() && now_ms() - touched.get_untracked() > 600_000.0 {
            aside.set(Some(Aside {
                f: cur,
                sent: sent.get_untracked(),
                rcvd: rcvd.get_untracked(),
            }));
            f.set(Form::default());
            auto.set(BTreeMap::new());
            typed.set(false);
        }
    }
    Effect::new(move |_| {
        f.track();
        touched.set(now_ms());
    });
    let set_field = move |k: &'static str, val: String| {
        typed.set(true);
        f.update(|cur| {
            if k != "call" {
                match k {
                    "name" => cur.name = val,
                    "grid" => cur.grid = val,
                    "qth" => cur.qth = val,
                    _ => cur.notes = val,
                }
                return;
            }
            let call: String = val.to_uppercase().split_whitespace().collect();
            let changed = call != cur.call;
            cur.call = call;
            // what the lookup filled in for the old call goes; what was typed by hand stays
            if changed {
                let au = auto.get_untracked();
                for x in ["name", "grid", "qth"] {
                    let slot = match x {
                        "name" => &mut cur.name,
                        "grid" => &mut cur.grid,
                        _ => &mut cur.qth,
                    };
                    if au.get(x).map_or(false, |v| v == slot) {
                        slot.clear();
                    }
                }
            }
        });
    };

    /// Go to a frequency in a mode together (one request, so the server checks the pair, e.g. for 60 m).
    let go_to = move |mhz_to: f64, m: String| {
        let cur = md.get_untracked();
        if sent.get_untracked() == def_rst(&cur) {
            sent.set(def_rst(&m).into());
        }
        if rcvd.get_untracked() == def_rst(&cur) {
            rcvd.set(def_rst(&m).into());
        }
        mhz.set(mhz_to);
        md.set(m.clone());
        known.set(by_hand());
        tune(json!({ "freq": (mhz_to * 1e6).round() as i64, "mode": to_hamlib(&m) }));
    };
    let pick_mode = move |m: String| {
        // in a 60 m channel the dial moves with the mode: CW on the channel center, voice and data 1.5 kHz below it
        let at = mhz.get_untracked();
        let ch = if bnd.get_untracked().map_or(false, |b| b.adif == "60M") {
            [5.332, 5.348, 5.373, 5.405]
                .into_iter()
                .find(|c| (at - c).abs() <= 0.0018)
        } else {
            None
        };
        if let Some(ch) = ch {
            if m == "CW" || m == "USB" || m == "DATA" {
                go_to(
                    if m == "CW" {
                        ch
                    } else {
                        ((ch - 0.0015) * 1e4).round() / 1e4
                    },
                    m,
                );
                return;
            }
        }
        let cur = md.get_untracked();
        if sent.get_untracked() == def_rst(&cur) {
            sent.set(def_rst(&m).into());
        }
        if rcvd.get_untracked() == def_rst(&cur) {
            rcvd.set(def_rst(&m).into());
        }
        md.set(m.clone());
        tune(json!({ "mode": to_hamlib(&m) }));
    };
    let pick_band = move |label: &'static str| {
        let Some(b) = BANDS.iter().find(|x| x.label == label) else {
            return;
        };
        if bnd.get_untracked() == Some(b) && known.get_untracked() != Known::No {
            return;
        }
        // keep the kind of operating: CW stays CW, data goes to the FT8 dial, phone to the band's sideband
        let (m, mode) = band_target(b, &md.get_untracked());
        go_to(m, mode.into());
    };
    let commit_freq = move || {
        if !editing.get_untracked() {
            return;
        }
        if let Some(v) = rigs::parse_mhz(&freq_text.get_untracked()) {
            mhz.set(v);
            known.set(by_hand());
            tune(json!({ "freq": (v * 1e6).round() as i64 }));
        }
        editing.set(false);
    };

    // Recent contacts from the live station
    let recent = use_load(move || {
        let id = live.get().map(|s| s.id);
        async move {
            match id {
                Some(id) => api::qsos(&[("station", id), ("limit", "6".into())])
                    .await
                    .map(|r| r.0),
                None => Ok(vec![]),
            }
        }
    });

    // Worked before: the typed call, across every station
    let look_call = RwSignal::new(String::new());
    let call_now = Memo::new(move |_| {
        if when.get() == "now" {
            f.get().call
        } else {
            past_call.get()
        }
    });
    let deb = StoredValue::new(0u32);
    Effect::new(move |_| {
        let c = call_now.get();
        deb.update_value(|g| *g += 1);
        let g = deb.get_value();
        after(300, move || {
            if deb.try_get_value() == Some(g) {
                look_call.sset(c.trim().to_string());
            }
        });
    });
    let long_call = move |c: &str| c.chars().count() >= 3;
    let worked = use_load(move || {
        let c = look_call.get();
        async move {
            if long_call(&c) {
                let (rows, total) =
                    api::qsos(&[("call", c.clone()), ("limit", "5".into())]).await?;
                Ok(Some(Worked {
                    rows,
                    total,
                    for_: c,
                }))
            } else {
                Ok(None)
            }
        }
    });
    let worked_data = Memo::new(move |_| worked.state.get().data.flatten());
    let prev = Memo::new(move |_| worked_data.get().and_then(|w| w.rows.first().cloned()));
    // Callsign lookup: local FCC license data, then callook, QRZ when configured, cty for the entity
    let look = use_load(move || {
        let c = look_call.get();
        async move {
            if long_call(&c) {
                Ok(Some(Looked {
                    l: lookup::lookup(&c).await?,
                    for_: c,
                }))
            } else {
                Ok(None)
            }
        }
    });
    let look_data = Memo::new(move |_| look.state.get().data.flatten());
    // Fill name, grid and QTH from the lookup (or the last QSO with them) into empty fields; they stay editable
    Effect::new(move |_| {
        let lc = look_call.get();
        // answers for an earlier spelling of the call (typed slowly) are someone else's
        let l = look_data
            .get()
            .filter(|d| d.l.found && d.for_ == lc)
            .map(|d| d.l);
        let p = worked_data
            .get()
            .filter(|w| w.for_ == lc)
            .and_then(|w| w.rows.first().cloned());
        if l.is_none() && p.is_none() {
            return;
        }
        let cur = f.get_untracked();
        if cur.call.trim() != lc {
            return;
        }
        let qth = l.as_ref().map(qth_of).unwrap_or_default();
        let pick = |have: &str, a: Option<String>, b: Option<&str>| -> String {
            if !have.is_empty() {
                return have.to_string();
            }
            a.filter(|x| !x.is_empty())
                .or(b.filter(|x| !x.is_empty()).map(String::from))
                .unwrap_or_default()
        };
        let next = Form {
            name: pick(
                &cur.name,
                l.as_ref().and_then(|l| l.name.clone()),
                p.as_ref().map(|p| p.field("NAME")),
            ),
            grid: pick(
                &cur.grid,
                l.as_ref().and_then(|l| l.grid.clone()),
                p.as_ref().map(|p| p.field("GRIDSQUARE")),
            ),
            qth: pick(&cur.qth, Some(qth), p.as_ref().map(|p| p.field("QTH"))),
            ..cur.clone()
        };
        if next != cur {
            auto.update(|au| {
                for (k, was, now_) in [
                    ("name", &cur.name, &next.name),
                    ("grid", &cur.grid, &next.grid),
                    ("qth", &cur.qth, &next.qth),
                ] {
                    if was.is_empty() && !now_.is_empty() {
                        au.insert(k.into(), now_.clone());
                    }
                }
            });
            f.set(next);
        }
    });
    let net = use_poll(|| nets::next_followed(), 300_000);

    // Live feeds: needed spots, solar conditions, the next satellite pass
    let spots_l = use_poll(
        || async {
            if no_spotting_help().await?.is_some() {
                Ok(None)
            } else {
                Ok(Some(
                    spots::list(&SpotQuery {
                        needed: true,
                        limit: 6,
                        ..Default::default()
                    })
                    .await?,
                ))
            }
        },
        30_000,
    );
    let solar_l = use_poll(|| solar::get_solar(), 600_000);
    let pass = use_load(|| sats::next_pass(15, &["FM", "Linear"]));

    // Up next: the next contest that has not started
    let contests = use_load(|| api::contests());
    let next_contest = Memo::new(move |_| {
        let t = now.get();
        let mut l: Vec<api::Contest> = contests
            .state
            .get()
            .data
            .unwrap_or_default()
            .into_iter()
            .filter(|c| {
                c.major
                    && c.start
                        .as_ref()
                        .map_or(false, |s| js_sys::Date::parse(s) > t)
            })
            .collect();
        l.sort_by(|a, b| {
            js_sys::Date::parse(a.start.as_deref().unwrap_or(""))
                .partial_cmp(&js_sys::Date::parse(b.start.as_deref().unwrap_or("")))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        l.into_iter().next()
    });

    /// Put a station in the log form. A contact being typed by hand for someone else is set aside, never lost.
    let fill = move |t: Target| {
        when.set("now".into());
        note.set(None);
        if let Some(d) = &t.data {
            if DATA_MODES.contains(&d.as_str()) {
                data_mode.set(d.clone());
            }
        }
        let cur = f.get_untracked();
        if t.call.is_empty() || t.call == cur.call {
            return;
        }
        if typed.get_untracked() && !cur.call.is_empty() {
            aside.set(Some(Aside {
                f: cur,
                sent: sent.get_untracked(),
                rcvd: rcvd.get_untracked(),
            }));
        }
        typed.set(false);
        auto.set(if t.grid.is_empty() {
            BTreeMap::new()
        } else {
            BTreeMap::from([("grid".to_string(), t.grid.clone())])
        });
        f.set(Form {
            call: t.call.clone(),
            grid: t.grid.clone(),
            ..Default::default()
        });
    };
    let r = router();
    Effect::new(move |_| {
        let p = r.path.get();
        let q = p
            .split_once('?')
            .map(|x| x.1.to_string())
            .unwrap_or_default();
        let Some(t) = target_from(&q) else { return };
        fill(t.clone());
        wanted.set(t.tune.clone().map(|u| Wanted {
            mhz: u.mhz,
            mode: u.mode,
            label: u.label,
            call: (!t.call.is_empty()).then(|| t.call.clone()),
        }));
        replace("/");
    });
    let tune_to = move |mhz_to: f64, m: Option<String>| {
        if let Some(m) = m {
            go_to(mhz_to, m);
            return;
        }
        mhz.set(mhz_to);
        known.set(by_hand());
        tune(json!({ "freq": (mhz_to * 1e6).round() as i64 }));
    };
    // without a radio to tune there is nothing to press: the frequency goes into the form
    let off_air = Memo::new(move |_| {
        rs.get()
            .map_or(false, |s| !s.unreachable && s.status != "online")
    });
    Effect::new(move |_| {
        if let Some(t) = target.get() {
            if off_air.get() {
                tune_to(t.mhz, t.mode.clone());
                wanted.set(None);
            }
        }
    });
    let tuned = Memo::new(move |_| {
        target.get().map_or(false, |t| {
            (mhz.get() - t.mhz).abs() < 0.00005 && t.mode.as_ref().map_or(true, |m| *m == md.get())
        })
    });
    // tuned there once: where the radio goes from then on is the operator's business
    Effect::new(move |_| {
        if tuned.get() && online.get() {
            wanted.set(None);
        }
    });
    // The radio is somewhere else than the link said: which of the two to log is not for Enter to guess
    let apart = Memo::new(move |_| {
        target.get().map_or(false, |t| {
            !other_rig.get()
                && log_mhz.get().is_some()
                && ((mhz.get() - t.mhz).abs() > 0.003
                    || t.mode.as_ref().map_or(false, |m| *m != md.get()))
        })
    });

    /// A spot row: fill the log form, and tune the radio when it answers.
    let pick_spot = move |call: String, freq: f64, mode: String| {
        let t = target_of(&call, Some(freq), &mode, "");
        fill(t.clone());
        wanted.set(None);
        if let Some(u) = t.tune {
            tune_to(u.mhz, u.mode);
        }
    };
    let clear = move || {
        typed.sset(false);
        f.sset(Form::default());
        let m = md.try_get_untracked().unwrap_or_default();
        sent.sset(def_rst(&m).into());
        rcvd.sset(def_rst(&m).into());
    };

    // What logging this now would do, from the server: the station by its own date rules, and a likely duplicate
    let mode_name = Memo::new(move |_| {
        let m = log_md.get();
        if m == "DATA" { data_mode.get() } else { m }
    });
    let entry = move || -> Value {
        let m = mine.get_untracked();
        let fm = f.get_untracked();
        let rd = rig_data.get_untracked();
        let mut e = json!({
            "call": fm.call.trim(), "when": "now", "mode": mode_name.get_untracked(),
            "rstSent": sent.get_untracked(), "rstRcvd": rcvd.get_untracked(),
            "name": fm.name, "grid": fm.grid, "qth": fm.qth, "comment": fm.notes,
            "power": m.power, "antenna": m.antenna, // no antenna: the server knows the one for this band
        });
        if let Some(x) = log_mhz.get_untracked() {
            e["freq"] = json!(format!("{x:.6}"));
        }
        if !m.rig.is_empty() {
            e["rig"] = json!(m.rig);
        } else if let Some(r) = rd {
            e["rig"] = json!(if r.model.is_empty() { r.name } else { r.model });
        }
        e
    };
    let check = RwSignal::new(None::<EntryCheck>);
    let check_key = Memo::new(move |_| {
        format!(
            "{:?}",
            (
                look_call.get(),
                if log_mhz.get().is_none() {
                    ""
                } else {
                    log_band.get().map(|b| b.label).unwrap_or("out")
                },
                mode_name.get(),
                a.stations.get().len(),
                mine.get().rig
            )
        )
    });
    let seq = StoredValue::new(0u32);
    Effect::new(move |_| {
        check_key.get();
        let w = when.get();
        seq.update_value(|g| *g += 1);
        if w != "now" {
            return;
        }
        let g = seq.get_value();
        let lc = look_call.get_untracked();
        let mut e = entry();
        e["call"] = json!(lc);
        spawn_local(async move {
            let r = logentry::check_entry(&e).await;
            if seq.try_get_value() != Some(g) {
                return;
            }
            match r {
                Ok(mut c) => {
                    if !long_call(&lc) {
                        c.duplicates = vec![];
                    }
                    check.sset(Some(c));
                }
                Err(_) => check.sset(None),
            }
        });
    });
    let dup = Memo::new(move |_| {
        let fc = f.get().call.trim().to_string();
        check
            .get()
            .filter(|c| {
                !fc.is_empty() && c.rec.get("CALL").and_then(|v| v.as_str()) == Some(fc.as_str())
            })
            .map(|c| c.duplicates)
            .unwrap_or_default()
    });

    // Operate.tsx:349. The only POST /api/logentry.
    let submit = move |duplicate_ok: bool| {
        let fm = f.get_untracked();
        if fm.call.trim().is_empty() || busy.get_untracked() {
            return;
        }
        if log_mhz.get_untracked().is_none() {
            note.set(Some(Note {
                ok: false,
                text: "Not logged: give the frequency first, since the radio does not say.".into(),
                id: None,
            }));
            return;
        }
        if apart.get_untracked() {
            let t = target.get_untracked().unwrap_or_default();
            note.set(Some(Note { ok: false, text: format!("Not logged: {} was to be worked on {}, and the radio is on {} {}. Tune there, or dismiss that frequency to log where the radio is.", fm.call.trim(), t.label, freq(&mhz.get_untracked().to_string()), md.get_untracked()), id: None }));
            return;
        }
        busy.set(true);
        note.set(None);
        // the server stamps the time and the station; `station` is the one on screen, so it can refuse a surprise
        let mut e = entry();
        if let Some(s) = check.get_untracked().and_then(|c| c.station) {
            e["station"] = json!(s.id);
        }
        e["duplicateOk"] = json!(duplicate_ok);
        spawn_local(async move {
            match logentry::add_entry(&e).await {
                Ok(r) => {
                    note.sset(Some(Note {
                        ok: true,
                        id: Some(r.id),
                        text: format!(
                            "Logged {} at {} UTC, {} {}, to {}.",
                            r.qso.call,
                            utc(&r.qso.time),
                            band_name(&r.qso.band),
                            r.qso.mode_name(),
                            r.station
                                .as_ref()
                                .map(|s| s.name.clone())
                                .unwrap_or(r.qso.station.clone())
                        ),
                    }));
                    clear();
                    wanted.sset(None);
                    recent.reload();
                    (app().refresh).srun(());
                }
                Err(err) => {
                    if let Some(b) = err.body.as_ref().filter(|b| b.get("rec").is_some()) {
                        if let Ok(c) = serde_json::from_value::<EntryCheck>(b.clone()) {
                            check.sset(Some(c));
                        }
                    }
                    let dup_err = err
                        .body
                        .as_ref()
                        .and_then(|b| b.get("duplicate"))
                        .and_then(|d| d.as_bool())
                        .unwrap_or(false);
                    if !dup_err {
                        note.sset(Some(Note {
                            ok: false,
                            text: format!("Not logged: {}", err.message),
                            id: None,
                        }));
                    }
                }
            }
            busy.sset(false);
        });
    };

    let station_label = Memo::new(move |_| {
        live.get().map_or("No station".to_string(), |l| {
            format!(
                "{} · {}",
                l.name,
                l.here
                    .as_ref()
                    .map(|h| h.grid.clone())
                    .unwrap_or(l.grid.clone())
            )
        })
    });
    // where this QSO really goes: the server decides by its own local day
    let log_to = move || {
        check
            .get()
            .and_then(|c| c.station)
            .map_or(station_label.get(), |s| format!("{} · {}", s.name, s.grid))
    };
    // UTC and the date are in the top bar; only local time here
    let local_label = move || {
        intl(
            now.get(),
            "en-US",
            r#"{"hour":"2-digit","minute":"2-digit","hourCycle":"h23","timeZoneName":"short"}"#,
        )
    };
    let lk = Memo::new(move |_| look_data.get().filter(|d| d.l.found).map(|d| d.l));
    let their_grid = Memo::new(move |_| {
        let g = f.get().grid.trim().to_string();
        if !g.is_empty() {
            return g;
        }
        prev.get()
            .map(|p| p.field("GRIDSQUARE").to_string())
            .filter(|g| !g.is_empty())
            .or_else(|| lk.get().and_then(|l| l.grid).filter(|g| !g.is_empty()))
            .unwrap_or_default()
    });
    let dist = Memo::new(move |_| {
        let l = live.get()?;
        let g = their_grid.get();
        if g.is_empty() {
            return None;
        }
        let mine_g = l
            .here
            .as_ref()
            .map(|h| h.grid.clone())
            .unwrap_or(l.grid.clone());
        let (x, y) = (grid_to_lat_lon(&mine_g)?, grid_to_lat_lon(&g)?);
        Some(path_to(&x, &y))
    });
    let their_name = Memo::new(move |_| {
        let n = f.get().name.trim().to_string();
        if !n.is_empty() {
            return n;
        }
        lk.get()
            .and_then(|l| l.name)
            .filter(|x| !x.is_empty())
            .or_else(|| {
                prev.get()
                    .map(|p| p.field("NAME").to_string())
                    .filter(|x| !x.is_empty())
            })
            .unwrap_or_default()
    });
    let their_qth = Memo::new(move |_| {
        let q = f.get().qth.trim().to_string();
        if !q.is_empty() {
            return q;
        }
        let l = lk.get().map(|l| qth_of(&l)).unwrap_or_default();
        if !l.is_empty() {
            return l;
        }
        prev.get()
            .map(|p| p.field("QTH").to_string())
            .unwrap_or_default()
    });
    let today = move || {
        String::from(js_sys::Date::new(&now.get().into()).to_iso_string())
            .chars()
            .take(10)
            .collect::<String>()
    };
    let freq_label = move || freq(&mhz.get().to_string());
    let rig_name = move || {
        rig_data
            .get()
            .map(|r| r.name)
            .or(live.get().and_then(|l| l.rig))
            .unwrap_or("No rig".into())
    };
    let unreachable = Memo::new(move |_| rs.get().map_or(false, |r| r.unreachable));
    let checking = Memo::new(move |_| rs.get().is_none() && !unreachable.get());
    let link_text = move || {
        if unreachable.get() {
            "no server"
        } else if checking.get() {
            "checking radio"
        } else if online.get() {
            "connected"
        } else {
            match rs.get().map(|r| r.status).as_deref() {
                Some("offline") => "offline",
                Some("unconfigured") => "no address",
                _ => "manual",
            }
        }
    };
    let link_note = move || {
        let st = rs.get().map(|r| r.status);
        if unreachable.get() {
            "The station server is not answering, so the frequency shown is the last one known."
        } else if checking.get() {
            "Checking the radio."
        } else if online.get() {
            "Live from the radio. Band, mode and frequency changes tune it."
        } else {
            match st.as_deref() {
                Some("offline") => "Radio offline. Check that it is on.",
                Some("unconfigured") => {
                    "Set the radio's address on the Rigs page to control this radio. Set by hand for now."
                }
                Some("none") => "No active rig. Set by hand.",
                _ => "Manual rig. Set by hand.",
            }
        }
    };
    // Power only when some recent QSO has it, and never on a phone (the LoTW chip must stay in view).
    let show_pwr = move || {
        !narrow.get()
            && recent
                .state
                .get()
                .data
                .unwrap_or_default()
                .iter()
                .any(|r| !r.field("TX_PWR").is_empty())
    };
    let big_freq = "font-size: 52px; font-weight: 500; letter-spacing: -0.03em; line-height: 1.05; color: var(--ink); padding: 0; background: transparent";
    // React autoFocus: focus on every mount (the autofocus attribute works once per page load)
    let call_box = NodeRef::<leptos::html::Input>::new();
    call_box.on_load(|el| {
        let _ = el.focus();
    });
    let set_mine = Callback::new(move |p: Patch| {
        mine.update(|x| {
            for (k, v) in p {
                x.put(k, v)
            }
        })
    });
    let mine_defaults = Signal::derive(move || {
        let r = rig_data.get();
        Some(Defaults {
            rig: r
                .as_ref()
                .map(|r| r.model.clone())
                .filter(|x| !x.is_empty())
                .or(r.as_ref().map(|r| r.name.clone()).filter(|x| !x.is_empty()))
                .or(check
                    .get()
                    .map(|c| c.defaults.rig)
                    .filter(|x| !x.is_empty()))
                .unwrap_or_default(),
            antenna: check.get().map(|c| c.defaults.antenna).unwrap_or_default(),
        })
    });
    let suggest = Signal::derive(move || {
        let l = look_data
            .get()
            .filter(|d| d.l.found && d.for_ == past_call.get().trim())?
            .l;
        Some(Suggest {
            name: l.name.clone().unwrap_or_default(),
            grid: l.grid.clone().unwrap_or_default(),
            qth: qth_of(&l),
            state: if l.dxcc == Some(291) || l.dxcc == Some(1) {
                l.state.clone().unwrap_or_default()
            } else {
                String::new()
            },
        })
    });

    view! {
        <h1 style="position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%)">"Operate"</h1>
        <header style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
            <A to="/rigs" class="ss-btn" aria_label=Signal::derive(move || format!("Rig {}, {}, {}", rig_name(), md.get(), link_text()))>
                <span style=move || format!("width: 8px; height: 8px; border-radius: 50%; background: {}", if online.get() { "var(--good-ink)" } else { "var(--line-strong)" })></span>
                <span style="font-weight: 600">{rig_name}</span>
                <span style=MUTED>{move || md.get()}" · "{link_text}</span>
            </A>
            <A to="/stations" class="ss-btn"><Icon name="stations" size=14 color="var(--accent-ink)" width=2.0 />{move || station_label.get()}</A>
            <A to="/stations" class="ss-btn"><span style=MUTED>"Session"</span>{move || live.get().and_then(|l| l.antenna).unwrap_or("No antenna set".into())}<span style="color: var(--accent-ink)">"Edit"</span></A>
            <div style="flex: 1"></div>
            <div class="m" style="font-size: 12px; color: var(--muted)">{local_label}</div>
        </header>
        {move || unreachable.get().then(|| view! { <div role="alert" class="ss-tag ss-bad" style="height: auto; padding: 8px 12px; white-space: normal">"The station server is not answering. The radio panel shows the last reading; it reconnects on its own."</div> })}

        <div style="display: flex; gap: 18px; flex-wrap: wrap; align-items: flex-start">
            <div style="flex: 1 1 560px; min-width: 0; display: flex; flex-direction: column; gap: 18px">

                <section class="ss-panel" aria-label="Radio" style="padding: 18px 22px"><RadioPart style="display: flex; flex-direction: column; gap: 14px">
                    <div style="display: flex; align-items: flex-end; gap: 14px; flex-wrap: wrap">
                        <div style="min-width: 0">
                            <div class="ss-label" style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                                "VFO A · "{move || bnd.get().map(|b| band_name(b.adif)).unwrap_or("Out of band".into())}" · "{move || md.get()}
                            </div>
                            {move || if editing.get() {
                                view! { <input class="m" autofocus aria-label="Frequency in MHz" prop:value=move || freq_text.get() on:input=move |e| freq_text.set(value_of(&e))
                                    on:blur=move |_| commit_freq()
                                    on:keydown=move |e: web_sys::KeyboardEvent| { if e.key() == "Enter" { commit_freq(); } if e.key() == "Escape" { editing.set(false); } }
                                    style=format!("{big_freq}; width: 6em; max-width: 100%; border: 0; border-bottom: 2px solid var(--accent-ink); outline: none") node_ref={let n = NodeRef::<leptos::html::Input>::new(); n.on_load(|el| { let _ = el.focus(); }); n} /> }.into_any()
                            } else {
                                view! { <button type="button" class="m" title="Click to type a frequency" aria-label=move || format!("Frequency {} MHz, click to change", freq_label())
                                    on:click=move |_| { freq_text.set(format!("{:.3}", mhz.get_untracked())); editing.set(true); }
                                    style=move || format!("{big_freq}; {} border: 0; cursor: text; max-width: 100%", if unreachable.get() || checking.get() || known.get() == Known::No { "color: var(--muted);" } else { "" })>{freq_label}</button> }.into_any()
                            }}
                        </div>
                        <div style="font-size: 15px; color: var(--muted); padding-bottom: 8px">"MHz"</div>
                        <div style="flex: 1"></div>
                        <div style="display: grid; grid-template-columns: auto auto auto auto; gap: 4px 14px; font-size: 12px; padding-bottom: 8px">
                            <span style=MUTED>"Power"</span><span class="m">{move || match rs.get().filter(|_| online.get()).and_then(|r| r.power) { Some(p) => format!("{} W", js((p * 10.0).round() / 10.0)), None => match rig_data.get().and_then(|r| r.preset.power).filter(|p| *p != 0.0) { Some(p) => format!("{} W", js(p)), None => "?".into() } }}</span>
                            <span style=MUTED>"Filter"</span><span class="m">{move || rs.get().filter(|_| online.get()).and_then(|r| r.passband).filter(|p| *p != 0.0).map(|p| format!("{:.1} kHz", p / 1000.0)).unwrap_or("?".into())}</span>
                            <span style=MUTED>"PTT"</span><span class="m" style=move || if online.get() && rs.get().and_then(|r| r.ptt) == Some(true) { "color: var(--bad-ink); font-weight: 700" } else { "" }>{move || if online.get() { if rs.get().and_then(|r| r.ptt) == Some(true) { "TX" } else { "RX" } } else { "?" }}</span>
                            // the meters only mean something while transmitting
                            {move || (online.get() && rs.get().and_then(|r| r.ptt) == Some(true)).then(|| { let s = rs.get().unwrap_or_default(); view! {
                                <span style=MUTED>"SWR"</span><span class="m">{s.swr.map(|x| format!("{x:.1}")).unwrap_or("?".into())}</span>
                                <span style=MUTED>"Out"</span><span class="m">{s.fwd.map(|x| format!("{} W", js(x))).unwrap_or("?".into())}</span>
                                <span style=MUTED>"ALC"</span><span class="m">{s.alc.map(|x| format!("{}%", (x * 100.0).round())).unwrap_or("?".into())}</span>
                            } })}
                        </div>
                    </div>
                    <div style="display: flex; align-items: center; gap: 12px">
                        <span class="ss-label" style="width: 14px">"S"</span>
                        <div style="flex: 1; display: flex; gap: 3px" aria-hidden="true">
                            {(0..20).map(|i| view! { <div style=move || format!("flex: 1; height: 8px; border-radius: 2px; background: {}", if online.get() && rs.get().and_then(|r| r.strength).map_or(false, |s| i < segs(s)) { "var(--accent-ink)" } else { "var(--line)" })></div> }).collect_view()}
                        </div>
                        <span class="m" style="font-size: 12px; width: 44px; text-align: right">{move || rs.get().filter(|_| online.get()).and_then(|r| r.strength).map(rigs::fmt_s).unwrap_or_default()}</span>
                    </div>
                    <div style="font-size: 12px; color: var(--muted); margin-top: -6px">
                        {link_note}
                        {move || { let e = rs.get().and_then(|r| r.error).filter(|e| !e.is_empty()); (!online.get() && !unreachable.get()).then_some(e).flatten().map(|e| view! { <details style="display: inline-block; margin-left: 8px"><summary style="cursor: pointer">"Details"</summary>{e}</details> }) }}
                    </div>
                    {move || (!tune_err.get().is_empty()).then(|| view! { <div role="alert" style="font-size: 12px; color: var(--warn-ink); margin-top: -6px">"Not tuned: "{tune_err.get()}</div> })}
                    {move || (!tune_note.get().is_empty() && tune_err.get().is_empty()).then(|| view! { <div role="status" style="font-size: 12px; color: var(--muted); margin-top: -6px">{tune_note.get()}</div> })}
                    <div style="display: flex; gap: 10px; flex-wrap: wrap; align-items: center">
                        <div class="ss-seg" role="group" aria-label="Mode">
                            {MODES.into_iter().map(|m| view! { <button type="button" class=move || if md.get() == m { "on" } else { "" } aria-pressed=move || (md.get() == m).to_string() on:click=move |_| pick_mode(m.to_string())>{m}</button> }).collect_view()}
                        </div>
                        <div class="ss-seg" role="group" aria-label="Band">
                            {BANDS.iter().map(|b| { let on = move || bnd.get() == Some(b); view! { <button type="button" class=move || if on() { "on" } else { "" } aria-pressed=move || on().to_string() on:click=move |_| pick_band(b.label)>{b.label.replace(' ', "")}</button> } }).collect_view()}
                        </div>
                        {move || bnd.get().map_or(false, |b| b.adif == "60M").then(|| view! {
                            // US 60 m: only these places; each sets the dial and the mode together
                            <div class="ss-seg" role="group" aria-label="60m channels">
                                {CHANNELS_60.into_iter().map(|(label, c_mhz, c_mode)| { let on = move || (mhz.get() - c_mhz).abs() < 0.0001 && md.get() == c_mode; view! { <button type="button" class=move || if on() { "on" } else { "" } aria-pressed=move || on().to_string() on:click=move |_| go_to(c_mhz, c_mode.to_string())>{label}</button> } }).collect_view()}
                            </div>
                        })}
                    </div>
                </RadioPart></section>

                <section class="ss-panel" aria-label="Log a contact" style="padding: 18px 22px; display: flex; gap: 14px 20px; flex-wrap: wrap">
                    <div style="flex-basis: 100%; display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
                        <h2>"Log a contact"</h2><div style="flex: 1"></div>
                        <Seg label="When" value=Signal::derive(move || when.get()) options=pairs(&[("now", "Now"), ("past", "Another time")]) on_change=move |w: String| { if w == "past" { past_open.set(true); } when.set(w); } />
                    </div>
                    {move || past_open.get().then(|| view! { <div style=move || format!("flex: 1 1 380px; min-width: 0; {}", if when.get() == "past" { "" } else { "display: none" })>
                        <AddQso draft="operate.past" on_call=Callback::new(move |c: String| past_call.set(c)) on_saved=Callback::new(move |_: Qso| { recent.reload(); (app().refresh).run(()); }) suggest=suggest />
                    </div> })}
                    <form hidden=move || when.get() == "past" on:submit=move |e: SubmitEvent| { e.prevent_default(); submit(false); } style=move || format!("{} flex: 1 1 380px; min-width: 0; grid-template-columns: repeat(4,minmax(0,1fr)); gap: 12px; align-items: start", if when.get() == "past" { "display: none;" } else { "display: grid;" })>
                        {move || { let t = target.get(); (t.is_some() && !tuned.get() && !off_air.get()).then(|| { let t = t.unwrap(); let t2 = t.clone(); view! {
                            <div style="grid-column: span 4; display: flex; gap: 10px; align-items: center; flex-wrap: wrap; background: var(--warn-soft); border: 2px solid var(--warn-ink); border-radius: 10px; padding: 12px 14px; font-size: 15px">
                                <button type="button" class="ss-btn ss-btn-primary" style="height: 38px; font-size: 15px" disabled=move || !online.get() on:click=move |_| tune_to(t2.mhz, t2.mode.clone())>"Tune to "{t.label.clone()}</button>
                                <span>{move || if online.get() { view! { "The radio is on "<b>{freq_label()}" "{md.get()}</b>"."{if apart.get() { " Nothing is logged until you tune or dismiss this." } else { "" }} }.into_any() } else { "Waiting for the radio.".into_any() }}</span><div style="flex: 1"></div>
                                <button type="button" class="ss-btn" style="height: 26px" on:click=move |_| wanted.set(None)>"Dismiss"</button>
                            </div> } }) }}
                        {move || aside.get().map(|s| { let call = s.f.call.clone(); view! {
                            <div style="grid-column: span 4; display: flex; gap: 10px; align-items: center; flex-wrap: wrap; font-size: 13px">
                                <span style=MUTED>"What you had typed for "{call}" was set aside."</span>
                                <button type="button" class="ss-btn" style="height: 26px" on:click=move |_| { let s = s.clone(); f.set(s.f); sent.set(s.sent); rcvd.set(s.rcvd); typed.set(true); auto.set(BTreeMap::new()); aside.set(None); }>"Put it back"</button>
                                <button type="button" class="ss-btn" style="height: 26px" on:click=move |_| aside.set(None)>"Drop it"</button>
                            </div> } })}
                        <label style="grid-column: span 2; display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Callsign"</span>
                            <input class="ss-input m" node_ref=call_box autocomplete="off" spellcheck="false" prop:value=move || f.get().call on:input=move |e| set_field("call", value_of(&e)) style="height: 42px; font-size: 20px; font-weight: 600" /></label>
                        <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Sent"</span>
                            <input class="ss-input m" prop:value=move || sent.get() on:input=move |e| sent.set(value_of(&e)) style="height: 42px; font-size: 16px" /></label>
                        <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Rcvd"</span>
                            <input class="ss-input m" prop:value=move || rcvd.get() on:input=move |e| rcvd.set(value_of(&e)) style="height: 42px; font-size: 16px" /></label>
                        <label style="grid-column: span 2; display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Name"</span><input class="ss-input" prop:value=move || f.get().name on:input=move |e| set_field("name", value_of(&e)) /></label>
                        <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Grid"</span><input class="ss-input m" prop:value=move || f.get().grid on:input=move |e| set_field("grid", value_of(&e)) /></label>
                        <label style="display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"QTH"</span><input class="ss-input" prop:value=move || f.get().qth on:input=move |e| set_field("qth", value_of(&e)) /></label>
                        <label style="grid-column: span 4; display: flex; flex-direction: column; gap: 5px"><span class="ss-label">"Notes"</span><input class="ss-input" placeholder="Anything worth remembering" prop:value=move || f.get().notes on:input=move |e| set_field("notes", value_of(&e)) /></label>
                        {move || mine_open.get().then(|| view! { <MineFields v=mine set=set_mine defaults=mine_defaults /> })}
                        <div style="grid-column: span 4; display: flex; align-items: center; gap: 6px; flex-wrap: wrap">
                            {move || if online.get() && !other_rig.get() { view! { <span class="ss-tag m">{freq_label()}</span> }.into_any() }
                                // no radio to read: the frequency and mode are set right here (the radio panel may be greyed out, or show another radio)
                                else { view! { <span style="display: inline-flex; align-items: center; gap: 5px; font-size: 12px">
                                    <input class="ss-input m" aria-label="Frequency in MHz" placeholder="MHz" inputmode="decimal" prop:value=move || mhz_text.get().unwrap_or_else(|| log_mhz.get().map(|x| x.to_string()).unwrap_or_default())
                                        on:input=move |e| { let t = value_of(&e); mhz_text.set(Some(t.clone())); let v = rigs::parse_mhz(&t); if other_rig.get_untracked() { hand.update(|h| h.mhz = v); return; } if let Some(v) = v { mhz.set(v); } known.set(if v.is_some() { Known::Hand } else { Known::No }); }
                                        on:blur=move |_| mhz_text.set(None)
                                        style=move || format!("height: 28px; width: 96px; font-size: 13px; {}", if log_mhz.get().is_some() { "" } else { "border-color: var(--warn-ink)" }) />
                                    <select class="ss-input" aria-label="Mode to log" on:change=move |e| { let m = value_of(&e); if other_rig.get_untracked() { hand.update(|h| h.md = m); } else { pick_mode(m); } } style="height: 28px; width: auto; font-size: 12px; padding: 0 28px 0 6px">
                                        {MODES.into_iter().map(|m| view! { <option selected=move || log_md.get() == m>{m}</option> }).collect_view()}
                                    </select>
                                </span> }.into_any() }}
                            <span class="ss-tag">{move || if log_mhz.get().is_none() { "No frequency yet".to_string() } else { log_band.get().map(|b| band_name(b.adif)).unwrap_or("Out of band".into()) }}</span>
                            {move || if log_md.get() == "DATA" {
                                view! { <select class="ss-input" aria-label="Data mode" on:change=move |e| { let v = value_of(&e); data_mode.set(v.clone()); local_set("operate.dataMode", &v); } style="height: 26px; width: auto; font-size: 12px; padding: 0 28px 0 6px">
                                    {DATA_MODES.into_iter().map(|m| view! { <option selected=move || data_mode.get() == m>{m}</option> }).collect_view()}
                                </select> }.into_any()
                            } else { (online.get() && !other_rig.get()).then(|| view! { <span class="ss-tag">{md.get()}</span> }).into_any() }}
                            <button type="button" class="ss-btn ss-btn-sm" style="height: 26px" aria-expanded=move || mine_open.get().to_string() on:click=move |_| mine_open.update(|o| *o = !*o)>{move || { let m = mine.get(); [if m.rig.is_empty() { rig_name() } else { m.rig.clone() }, if m.power.is_empty() { String::new() } else { format!("{} W", m.power) }, m.antenna.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ") }}<Icon name="chevron" size=10 color="var(--muted)" width=2.4 /></button>
                            <span class="ss-tag" title="Where this QSO is logged">{log_to}</span>
                            <div style="flex: 1"></div>
                            <button class="ss-btn" type="button" on:click=move |_| { clear(); note.set(None); wanted.set(None); }>"Clear"</button>
                            <button class="ss-btn ss-btn-primary" type="submit" disabled=move || busy.get() || f.get().call.trim().is_empty() || !dup.get().is_empty()>{move || if busy.get() { "Logging…" } else { "Log QSO" }}<span style="opacity: 0.75" aria-hidden="true">"⏎"</span></button>
                        </div>
                        {move || { let d = dup.get(); (!d.is_empty()).then(|| view! { <div style="grid-column: span 4"><Duplicates list=d>
                            <button type="button" class="ss-btn" disabled=move || busy.get() on:click=move |_| submit(true)>"Log it again as a new contact"</button>
                        </Duplicates></div> }) }}
                        {move || check.get().map(|c| c.warnings.into_iter().map(|w| view! { <div style="grid-column: span 4; font-size: 12px; color: var(--warn-ink)">{w}</div> }).collect_view())}
                        {move || note.get().map(|n| view! {
                            <div role="status" class=if n.ok { "ss-tag ss-good" } else { "ss-tag ss-bad" } style="grid-column: span 4; height: auto; min-height: 28px; padding: 5px 10px; white-space: normal; justify-self: start">{n.text.clone()}{n.id.map(|id| view! { <A to=format!("/qso/{id}")>"Open it"</A> })}</div>
                        })}
                    </form>
                    <div aria-live="polite" style="flex: 0 1 250px; min-width: 0; background: var(--sunken); border-radius: 12px; padding: 14px 16px; display: flex; flex-direction: column; gap: 9px">
                        <div style="display: flex; justify-content: space-between; align-items: center; gap: 8px">
                            <span class="ss-label">"Lookup"</span>
                            {move || (long_call(&look_call.get())).then(|| worked_data.get().map(|w| if w.total > 0 { view! { <span class="ss-tag ss-good">"Worked "{w.total}"×"</span> }.into_any() } else { view! { <span class="ss-tag ss-info">"Never contacted"</span> }.into_any() })).flatten()}
                        </div>
                        {move || if !long_call(&look_call.get()) {
                            view! { <div style="font-size: 13px; color: var(--muted)">"Type a callsign to see what the log knows about it."</div> }.into_any()
                        } else {
                            let lc = look_call.get();
                            let l = lk.get();
                            let photo = l.as_ref().and_then(|l| some(&l.photo).map(String::from));
                            let lc2 = lc.clone();
                            view! {
                                <div style="display: flex; gap: 10px; align-items: center; min-width: 0">
                                    {photo.map(|p| view! { <a href=p.clone() target="_blank" rel="noreferrer" title="QRZ photo, full size" style="flex: none">
                                        <img src=p.clone() alt=format!("{lc2} on QRZ") referrerpolicy="no-referrer" loading="lazy" style="width: 48px; height: 48px; object-fit: cover; border-radius: 8px; border: 1px solid var(--line); display: block; background: var(--line)" /></a> })}
                                    <div style="min-width: 0; display: flex; flex-direction: column; gap: 2px">
                                        <div style="font-size: 17px; font-weight: 600; overflow-wrap: anywhere">{move || { let n = their_name.get(); if n.is_empty() { view! { <CallLink call=look_call.get() /> }.into_any() } else { n.into_any() } }}</div>
                                        {move || (!their_name.get().is_empty()).then(|| view! { <CallLink call=look_call.get() style="font-size: 13px; color: var(--accent-ink)" /> })}
                                    </div>
                                </div>
                                {move || { let q = their_qth.get(); (!q.is_empty()).then(|| view! { <div style="font-size: 13px; color: var(--ink-2); margin-top: -4px">{q}</div> }) }}
                                {move || { let l = lk.get(); (!their_grid.get().is_empty() || prev.get().is_some() || l.is_some()).then(|| view! {
                                    <div style="display: grid; grid-template-columns: auto 1fr; gap: 5px 12px; font-size: 12px">
                                        {l.as_ref().and_then(|l| some(&l.license_class).map(|c| { let st = l.license_status.clone().filter(|s| !s.is_empty() && s != "Active"); view! { <span style=MUTED>"License"</span><span>{c.to_string()}{st.map(|s| format!(" · {s}"))}</span> } }))}
                                        {l.as_ref().and_then(|l| some(&l.entity).map(|e| view! { <span style=MUTED>"Entity"</span><span>{e.to_string()}{l.cqz.filter(|z| *z != 0).map(|z| format!(" · CQ {z}"))}</span> }))}
                                        {(!their_grid.get().is_empty()).then(|| view! { <span style=MUTED>"Grid"</span><span class="m">{their_grid.get()}</span> })}
                                        {dist.get().map(|d| view! { <span style=MUTED>"Distance"</span><span class="m">{miles(d.0)}</span><span style=MUTED>"Bearing"</span><span class="m">{format!("{}° SP", d.1.round())}</span> })}
                                        {prev.get().map(|p| view! { <span style=MUTED>"Last"</span><span>{band_name(&p.band)}" "{p.mode_name()}</span> })}
                                        {l.as_ref().and_then(|l| some(&l.iota).map(|i| view! { <span style=MUTED>"IOTA"</span><span class="m">{i.to_string()}</span> }))}
                                        {l.as_ref().and_then(|l| l.utc_offset).map(|o| view! { <span style=MUTED>"Local"</span><span class="m">{lookup::local_time(o)}</span> })}
                                    </div> }) }}
                                {move || lk.get().and_then(|l| lookup::qsl_line(&l.qsl).map(|q| { let warn = l.qsl.paper == Some(false); view! { <div style="font-size: 12px"><span style=MUTED>"QSL: "</span><span style=if warn { "color: var(--warn-ink)" } else { "color: var(--ink)" }>{q}</span></div> } }))}
                                {move || lk.get().and_then(|l| l.address.clone().filter(|a| !a.lines.is_empty()).map(|a| { let attn = some(&l.attn).is_some(); view! { <div aria-label="Mailing address" style="font-size: 12px; line-height: 1.4; color: var(--ink-2)">
                                    {a.lines.into_iter().enumerate().map(|(i, line)| view! { <div style=if i == 0 && attn { "color: var(--muted)" } else { "" }>{line}</div> }).collect_view()}</div> } }))}
                                {move || lk.get().filter(|l| some(&l.email).is_some() || some(&l.web).is_some()).map(|l| view! { <div style="font-size: 12px; display: flex; flex-direction: column; gap: 2px; min-width: 0">
                                    {some(&l.email).map(|e| view! { <a href=format!("mailto:{e}") style="overflow-wrap: anywhere">{e.to_string()}</a> })}
                                    {some(&l.web).map(|w| { let shown = w.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string(); view! { <a href=w.to_string() target="_blank" rel="noreferrer" style="overflow-wrap: anywhere">{shown}</a> } })}
                                </div> })}
                                <div style="font-size: 12px; color: var(--muted)">
                                    {move || { let lc = look_call.get(); if let Some(e) = worked.state.get().error { format!("Could not check the log: {e}").into_any() } else { match worked_data.get() { None => "Checking the log…".into_any(), Some(w) => match prev.get() {
                                        Some(p) => view! { "Worked "<A to=format!("/logbook?q={}", enc(&lc))>{if w.total == 1 { "once".to_string() } else { format!("{} times", w.total) }}</A>", last on "<A to=format!("/qso/{}", p.id)>{date(&p.time)}</A>"." }.into_any(),
                                        None => "Never worked from any station.".into_any() } } } }}
                                </div>
                                <div style="font-size: 11px; color: var(--muted)">
                                    {move || if look.state.get().error.is_some() { "Lookup unavailable.".to_string() } else { match look_data.get() { None => "Looking up…".into(), Some(d) => if d.l.found { format!("From {}.", lookup_sources(&d.l)) } else { "No license record found.".into() } } }}
                                    " "<a href=move || look_data.get().map(|d| d.l.qrz_url).filter(|u| !u.is_empty()).unwrap_or_else(|| qrz_url(&look_call.get())) target="_blank" rel="noreferrer">"Open on QRZ"</a>
                                </div>
                            }.into_any()
                        }}
                    </div>
                </section>

                <section class="ss-panel" aria-label="Recent contacts" style="overflow: hidden">
                    <div style="display: flex; align-items: center; padding: 14px 16px 6px"><h2>"Recent"</h2><div style="flex: 1"></div>{move || view! { <A to=live.get().map(|l| format!("/logbook?station={}", enc(&l.id))).unwrap_or("/logbook".into()) style="font-size: 13px; text-decoration: none">"Open logbook"</A> }}</div>
                    {move || { let st = recent.state.get(); match (st.data, st.error) {
                        (None, Some(e)) => view! { <Failed error=e retry=recent.reloader() /> }.into_any(),
                        (None, None) => view! { <Loading /> }.into_any(),
                        (Some(rows), _) if rows.is_empty() => view! { <div class="ss-empty">{if live.get().is_some() { "Nothing logged from this station yet." } else { "No live station profile." }}</div> }.into_any(),
                        (Some(rows), _) => view! {
                            <div style="overflow-x: auto">
                                <style>"@media (max-width: 820px) { .op-recent th, .op-recent td { padding: 8px 6px; } }"</style>
                                <table class="ss-table op-recent">
                                    <thead><tr>{move || (!narrow.get()).then(|| view! { <th>"UTC"</th> })}<th>"Call"</th><th>"Band"</th><th>"Mode"</th><th>"RST"</th>{move || (!narrow.get()).then(|| view! { <th>"Rig"</th><th>"Antenna"</th> })}{move || show_pwr().then(|| view! { <th>"Power"</th> })}<th>"LoTW"</th></tr></thead>
                                    <tbody>
                                        {rows.into_iter().map(|r| { let id = r.id; let l = logsvc::lotw_state(&r); let r2 = r.clone(); let (my_rig, my_ant) = (r.field("MY_RIG").to_string(), r.field("MY_ANTENNA").to_string()); let pwr = r.field("TX_PWR").parse::<f64>().ok().filter(|_| !r.field("TX_PWR").is_empty()).map(|p| format!("{} W", p.round())).unwrap_or_default(); view! {
                                            <tr class="click" on:click=move |_| crate::router::go(&format!("/qso/{id}"))>
                                                {move || (!narrow.get()).then(|| { let r = r2.clone(); view! { <td class="m">{if date(&r.time) == today() { utc(&r.time).into_any() } else { view! { <span style=MUTED>{date(&r.time)}</span>" "{utc(&r.time)} }.into_any() }}</td> } })}
                                                <td style="color: var(--ink)"><CallLink call=r.call.clone() /></td>
                                                <td>{band_name(&r.band)}</td><td>{r.mode_name()}</td><td class="m">{logsvc::rst(&r)}</td>
                                                {move || (!narrow.get()).then(|| view! { <td>{my_rig.clone()}</td><td>{my_ant.clone()}</td> })}
                                                {move || show_pwr().then(|| view! { <td class="m">{pwr.clone()}</td> })}
                                                <td><StatusIcon service="LoTW" state=Some(l) /></td>
                                            </tr> } }).collect_view()}
                                    </tbody>
                                </table>
                            </div> }.into_any(),
                    } }}
                </section>
            </div>

            <aside style=move || format!("flex: {}; min-width: min(280px, 100%); display: flex; flex-direction: column; gap: 18px", if narrow.get() { "1 1 330px" } else { "0 1 330px" })>
                <section class="ss-panel" aria-label="Spots" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 4px">
                    <div style="display: flex; align-items: center; gap: 8px; margin-bottom: 6px; flex-wrap: wrap">
                        <h2>"Spots"</h2><span class="ss-tag">"Needed only"</span><div style="flex: 1"></div>
                        <A to="/spots" style="font-size: 13px; text-decoration: none">"All"</A>
                    </div>
                    {move || { let st = spots_l.state.get(); if st.error.is_some() && st.data.is_none() { view! { <div style="font-size: 12px; color: var(--muted)">"Spot feed unavailable."</div> }.into_any() }
                        else { match st.data { None => view! { <div style="font-size: 12px; color: var(--muted)">"Loading spots…"</div> }.into_any(),
                            Some(None) => view! { <div style="font-size: 12px; color: var(--muted)">"Hidden while you log a contest as not assisted."</div> }.into_any(),
                            Some(Some(l)) if l.is_empty() => view! { <div style="font-size: 12px; color: var(--muted)">"No needed spots right now."</div> }.into_any(),
                            Some(Some(l)) => l.into_iter().map(|s| { let w = why(&s); let (c1, c2) = (s.call.clone(), s.call.clone()); let (m1, m2) = (s.mode.clone(), s.mode.clone()); let fq = s.freq; let call3 = s.call.clone();
                                // The frequency is the button, the call its own link; a click anywhere else on the row is the button too.
                                view! { <div class="click" on:click=move |_| pick_spot(c1.clone(), fq, m1.clone()) style="display: flex; align-items: center; gap: 10px; padding: 7px 0; border-top: 1px solid var(--line); color: var(--ink); cursor: pointer">
                                    <button type="button" class="m" aria-label=move || if online.get() { format!("Tune to {call3} on {} and put the call in the log form", spot_freq(fq)) } else { format!("Put {call3} in the log form") } on:click=move |e: web_sys::MouseEvent| { e.stop_propagation(); pick_spot(c2.clone(), fq, m2.clone()); }
                                        style="font-size: 12px; width: 84px; flex: none; border: 0; background: none; padding: 0; text-align: left; color: var(--accent-ink); cursor: pointer">{spot_freq(fq)}</button>
                                    // the call and the mode never shrink; a long reason wraps onto two lines instead of sliding over them
                                    <span style="font-size: 13px; flex: 1 0 auto"><CallLink call=s.call.clone() freq=s.freq / 1000.0 mode=s.mode.clone() /></span>
                                    <span style="font-size: 12px; color: var(--muted); flex: none">{s.mode.clone()}</span>
                                    <span class=w.cls style="white-space: normal; height: auto; min-height: 22px; padding: 3px 8px; line-height: 1.3; text-align: right">{w.label.clone()}</span>
                                </div> } }).collect_view().into_any() } } }}
                </section>

                <section class="ss-panel" aria-label="Conditions" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 12px">
                    <div style="display: flex; align-items: center; gap: 8px"><h2>"Conditions"</h2><div style="flex: 1"></div>
                        {move || solar_l.state.get().data.map(|s| view! { <span style="font-size: 11px; color: var(--muted)"><a href="https://www.hamqsl.com/solar.html" target="_blank" rel="noreferrer" style="color: inherit">"N0NBH, hamqsl.com"</a>" · "{s.updated_text}</span> })}</div>
                    {move || { let st = solar_l.state.get(); match st.data { None => view! { <div style="font-size: 12px; color: var(--muted)">{if st.error.is_some() { "No solar data yet." } else { "Loading…" }}</div> }.into_any(),
                        Some(s) => view! {
                            <div style="display: grid; grid-template-columns: repeat(3,minmax(0,1fr)); gap: 8px">
                                {[("SFI", s.sfi), ("A", s.a), ("K", s.k)].into_iter().map(|(k, v)| view! { <div style="background: var(--sunken); border-radius: 10px; padding: 8px 10px"><div class="ss-label">{k}</div><div class="m" style="font-size: 20px; font-weight: 600">{v.map(js).unwrap_or("?".into())}</div></div> }).collect_view()}
                            </div>
                            <div style="display: grid; grid-template-columns: 1fr auto auto; gap: 6px 10px; font-size: 12px; align-items: center">
                                <span class="ss-label"></span><span class="ss-label">"Day"</span><span class="ss-label">"Night"</span>
                                {s.bands.iter().map(|b| view! { <span style="display: contents"><span>{solar::band_range(&b.band)}</span><span class=solar::condition_cls(b.day.as_deref())>{b.day.clone().unwrap_or("?".into())}</span><span class=solar::condition_cls(b.night.as_deref())>{b.night.clone().unwrap_or("?".into())}</span></span> }).collect_view()}
                            </div> }.into_any() } }}
                </section>

                <section class="ss-panel" aria-label="Up next" style="padding: 14px 16px; display: flex; flex-direction: column; gap: 10px">
                    <h2>"Up next"</h2>
                    {move || match next_contest.get() {
                        Some(c) => {
                            let st = js_sys::Date::parse(c.start.as_deref().unwrap_or(""));
                            let same_day = js_sys::Date::new(&st.into()).to_date_string() == js_sys::Date::new(&now.get().into()).to_date_string();
                            let tz = intl(st, "en-US", r#"{"hour":"numeric","minute":"numeric","second":"numeric","timeZoneName":"short"}"#).split(' ').last().unwrap_or("").to_string();
                            view! { <A to="/contest" style="display: flex; gap: 10px; text-decoration: none; color: var(--ink)">
                                <span class="m" style="font-size: 12px; color: var(--muted); width: 44px; flex: 0 0 44px; padding-top: 1px">{if same_day { intl(st, "en-GB", r#"{"hour":"2-digit","minute":"2-digit"}"#) } else { intl(st, "en-US", r#"{"weekday":"short"}"#) }}</span>
                                <span style="font-size: 13px; min-width: 0"><span style="font-weight: 600">{c.title.clone()}</span><br />
                                    <span style=MUTED>"Contest · starts "{intl(st, "en-GB", r#"{"weekday":"short","day":"numeric","month":"short","hour":"2-digit","minute":"2-digit"}"#)}" "{tz}</span></span>
                            </A> }.into_any()
                        }
                        None => { let st = contests.state.get(); view! { <div style="font-size: 12px; color: var(--muted)">{if st.error.is_some() && st.data.is_none() { "Contest calendar unavailable." } else if st.data.is_none() { "Loading contests…" } else { "No upcoming contests in the calendar." }}</div> }.into_any() }
                    }}
                    {move || pass.state.get().data.flatten().map(|p| {
                        let aos = js_sys::Date::parse(&p.aos);
                        let on = aos <= now.get();
                        view! { <A to="/satellites" style="display: flex; gap: 10px; text-decoration: none; color: var(--ink); border-top: 1px solid var(--line); padding-top: 8px">
                            <span class="m" style="font-size: 12px; color: var(--muted); width: 44px; flex: 0 0 44px; padding-top: 1px">{if on { "now".to_string() } else { intl(aos, "en-GB", r#"{"hour":"2-digit","minute":"2-digit"}"#) }}</span>
                            <span style="font-size: 13px"><span style="font-weight: 600">{p.sat.clone()}" pass"</span><br /><span style=MUTED>"Max "{p.max_el.round()}"° · "{if p.mode.is_empty() { p.kind.clone() } else { p.mode.clone() }}</span></span>
                        </A> }
                    })}
                    {move || net.state.get().data.flatten().filter(|n| n.start.is_some()).map(|n| {
                        let st = js_sys::Date::parse(n.start.as_deref().unwrap_or(""));
                        let same_day = js_sys::Date::new(&st.into()).to_date_string() == js_sys::Date::new(&now.get().into()).to_date_string();
                        let when_ = n.time.clone().unwrap_or_default();
                        let line = [format!("{when_} local"), n.freq.clone().unwrap_or_default(), n.mode.clone().unwrap_or_default()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                        view! { <A to="/nets" style="display: flex; gap: 10px; text-decoration: none; color: var(--ink); border-top: 1px solid var(--line); padding-top: 8px">
                            <span class="m" style="font-size: 12px; color: var(--muted); width: 44px; flex: 0 0 44px; padding-top: 1px">{if same_day { when_.clone() } else { intl(st, "en-US", r#"{"weekday":"short"}"#) }}</span>
                            <span style="font-size: 13px"><span style="font-weight: 600">{n.title.clone()}</span><br /><span style=MUTED>{line}</span></span>
                        </A> }
                    })}
                </section>
            </aside>
        </div>
    }
}
