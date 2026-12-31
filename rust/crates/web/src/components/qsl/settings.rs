//! Postage and stamps, the card's layout, reading QRZ pages, and the return address for labels.
use super::shared::*;
use crate::api::{
    self,
    qsl_desk::{self, Field, Layout, Settings},
};
use crate::ui::*;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

const VALUES: &[(&str, &str, &str)] = &[
    ("to_radio", "To radio (their call)", ""),
    ("via", "Via (manager)", ""),
    ("date", "Date", "dd_mon_yy, dd_mon_yyyy, iso, mdy or dmy"),
    ("utc", "UTC", "hhmm or hh:mm"),
    ("band", "Band", ""),
    ("mhz", "MHz", ""),
    ("band_mhz", "Band / MHz", ""),
    ("mode", "Mode", ""),
    ("rst_sent", "Report sent (Ur RST)", ""),
    ("rst_rcvd", "Report received", ""),
    ("rig", "Rig", ""),
    ("antenna", "Antenna", ""),
    ("power", "Power", ""),
    ("pse_tnx", "PSE or TNX", ""),
    ("qsl_via", "PSE QSL via", "Direct, buro or LoTW"),
    ("my_grid", "My grid", ""),
    ("remarks", "Remarks", ""),
    ("signature", "Signature", "your name or call"),
    ("text", "Fixed words", "the words"),
];

fn save(b: Value, pg: Page, done: &'static str) {
    spawn_local(async move {
        match qsl_desk::put_("settings", &b).await {
            Ok(_) => {
                say(done, Tone::Ok);
                pg.changed();
            }
            Err(e) => say(e.message, Tone::Bad),
        }
    });
}

#[component]
fn Money(s: Settings) -> impl IntoView {
    let pg = page();
    let number = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
    let us = RwSignal::new(format!("{:.2}", s.postage_us as f64 / 100.0));
    let intl = RwSignal::new(format!("{:.2}", s.postage_intl as f64 / 100.0));
    let stock_us = RwSignal::new(number(s.stock_us));
    let stock_intl = RwSignal::new(number(s.stock_intl));
    let cents = |v: String| (v.trim().parse::<f64>().unwrap_or(0.0) * 100.0).round() as i64;
    let count = |v: String| -> Value {
        let t = v.trim().to_string();
        if t.is_empty() {
            Value::Null
        } else {
            t.parse::<i64>().map_or(json!(-1), Value::from)
        }
    };
    let field = |label: &'static str, v: RwSignal<String>, mode: &'static str| {
        view! { <label class="qsl-field"><span class="ss-label">{label}</span>
        <input class="ss-input m" inputmode=mode prop:value=move || v.get() on:input=move |e| v.set(value_of(&e)) /></label> }
    };
    view! { <form class="ss-panel qsl-panel" aria-label="Stamps" on:submit=move |e| { e.prevent_default(); save(json!({ "postageUs": cents(us.get_untracked()), "postageIntl": cents(intl.get_untracked()), "stockUs": count(stock_us.get_untracked()), "stockIntl": count(stock_intl.get_untracked()) }), pg, "Saved."); }>
        <div class="qsl-head"><h2>"Stamps"</h2></div>
        <div class="qsl-filters">
            {field("US postcard stamp $", us, "decimal")}
            {field("International stamp $", intl, "decimal")}
            {field("US stamps I have", stock_us, "numeric")}
            {field("International stamps I have", stock_intl, "numeric")}
            <button type="submit" class="ss-btn ss-btn-primary">"Save"</button>
        </div>
        <p class="ss-muted qsl-small">"Leave a count empty not to keep it. Marking a card mailed takes one off."</p>
    </form> }
}

#[component]
fn CardLayout(layout: Layout) -> impl IntoView {
    let pg = page();
    // what was being changed when another page of the card manager was opened comes back, and says so
    let kept = pg.draft.get_value();
    let unsaved = RwSignal::new(kept.is_some());
    let stored = layout.clone();
    let layout = kept.unwrap_or(layout);
    let fields = RwSignal::new(
        layout
            .fields
            .clone()
            .into_iter()
            .enumerate()
            .collect::<Vec<_>>(),
    );
    let next = RwSignal::new(layout.fields.len());
    let rows = RwSignal::new(layout.contact_rows);
    let lines = RwSignal::new(layout.address_lines);
    let width = RwSignal::new(layout.width_in.to_string());
    let height = RwSignal::new(layout.height_in.to_string());
    let keys = Memo::new(move |_| fields.get().iter().map(|f| f.0).collect::<Vec<_>>());
    let edit = move |key: usize, f: &dyn Fn(&mut Field)| {
        fields.update(|l| {
            if let Some(x) = l.iter_mut().find(|x| x.0 == key) {
                f(&mut x.1);
            }
        })
    };
    let shift = move |key: usize, by: isize| {
        fields.update(|l| {
            if let Some(i) = l.iter().position(|x| x.0 == key) {
                let j = i as isize + by;
                if j >= 0 && (j as usize) < l.len() {
                    l.swap(i, j as usize);
                }
            }
        })
    };
    let now = Memo::new(move |_| Layout {
        width_in: width.get().parse().unwrap_or(0.0),
        height_in: height.get().parse().unwrap_or(0.0),
        contact_rows: rows.get(),
        address_lines: lines.get(),
        fields: fields.get().into_iter().map(|x| x.1).collect(),
    });
    Effect::new(move |_| {
        let l = now.get();
        let changed = l != stored;
        unsaved.set(changed);
        pg.draft.set_value(changed.then_some(l));
    });
    let submit = move || {
        pg.draft.set_value(None);
        save(
            json!({ "layout": now.get_untracked() }),
            pg,
            "Card layout saved.",
        );
    };
    view! { <form class="ss-panel qsl-panel" aria-label="My card" on:submit=move |e| { e.prevent_default(); submit(); }>
        <div class="qsl-head"><h2>"My card"</h2>{move || unsaved.get().then(|| view! { <span class="ss-tag ss-warn">"Not saved yet"</span> })}</div>
        <p class="ss-muted qsl-small">"The boxes on the back of your card, in the order you write them. Tick Printed for what the card already says."</p>
        <div class="qsl-filters">
            <label class="qsl-field"><span class="ss-label">"Contact rows"</span><select class="ss-input" on:change=move |e| rows.set(value_of(&e).parse().unwrap_or(3))>{(1..=4).map(|n| view! { <option value=n.to_string() selected=layout.contact_rows == n>{n}</option> }).collect_view()}</select></label>
            <label class="qsl-field"><span class="ss-label">"Address lines"</span><select class="ss-input" on:change=move |e| lines.set(value_of(&e).parse().unwrap_or(4))>{(2..=6).map(|n| view! { <option value=n.to_string() selected=layout.address_lines == n>{n}</option> }).collect_view()}</select></label>
            <label class="qsl-field"><span class="ss-label">"Width, inches"</span><input class="ss-input m" inputmode="decimal" prop:value=move || width.get() on:input=move |e| width.set(value_of(&e)) /></label>
            <label class="qsl-field"><span class="ss-label">"Height, inches"</span><input class="ss-input m" inputmode="decimal" prop:value=move || height.get() on:input=move |e| height.set(value_of(&e)) /></label>
        </div>
        <ol class="qsl-layout">{move || keys.get().into_iter().map(|key| {
            let f = fields.get_untracked().into_iter().find(|x| x.0 == key).map(|x| x.1).unwrap_or_default();
            let value = RwSignal::new(f.value.clone());
            let hint = move || VALUES.iter().find(|v| v.0 == value.get()).map_or("", |v| v.2);
            view! { <li>
                <label class="qsl-field qsl-narrow"><span class="ss-label">"Number"</span><input class="ss-input m" inputmode="numeric" value=if f.no == 0 { String::new() } else { f.no.to_string() } placeholder="none" on:input=move |e| { let n = value_of(&e).parse().unwrap_or(0); edit(key, &|x| x.no = n); } /></label>
                <label class="qsl-field"><span class="ss-label">"Label on the card"</span><input class="ss-input" maxlength="40" value=f.label.clone() on:input=move |e| { let v = value_of(&e); edit(key, &|x| x.label = v.clone()); } /></label>
                <label class="qsl-field"><span class="ss-label">"What goes in it"</span><select class="ss-input" on:change=move |e| { let v = value_of(&e); value.set(v.clone()); edit(key, &|x| x.value = v.clone()); }>{VALUES.iter().map(|(v, l, _)| view! { <option value=*v selected=f.value == *v>{*l}</option> }).collect_view()}</select></label>
                <label class="qsl-field"><span class="ss-label">"Format or words"</span><input class="ss-input" maxlength="120" value=f.format.clone() placeholder=hint on:input=move |e| { let v = value_of(&e); edit(key, &|x| x.format = v.clone()); } /></label>
                <label class="ss-check"><input type="checkbox" checked=f.preprinted on:change=move |e| { let on = checked_of(&e); edit(key, &|x| x.preprinted = on); } />"Printed"</label>
                <div class="qsl-actions">
                    <button type="button" class="ss-btn" aria-label="Move up" on:click=move |_| shift(key, -1)>"Up"</button>
                    <button type="button" class="ss-btn" aria-label="Move down" on:click=move |_| shift(key, 1)>"Down"</button>
                    <button type="button" class="ss-btn" aria-label="Remove box" on:click=move |_| fields.update(|l| l.retain(|x| x.0 != key))>"Remove"</button>
                </div>
            </li> } }).collect_view()}</ol>
        <div class="qsl-actions">
            <button type="button" class="ss-btn" on:click=move |_| { let k = next.get_untracked(); next.set(k + 1); fields.update(|l| { let no = l.iter().map(|x| x.1.no).max().unwrap_or(0) + 1; l.push((k, Field { no, label: "New box".into(), value: "text".into(), ..Default::default() })); }); }>"Add a box"</button>
            <button type="button" class="ss-btn" on:click=move |_| { pg.draft.set_value(None); save(json!({ "layout": null }), pg, "Back to the common layout."); }>"Use the common layout"</button>
            <button type="submit" class="ss-btn ss-btn-primary">"Save card"</button>
        </div>
    </form> }
}

#[component]
fn Reading(s: Settings) -> impl IntoView {
    let pg = page();
    let f = s.fetching.clone();
    let words = match (f.available, s.fetch) {
        (false, _) => format!("Not reading: {}.", f.why.clone().unwrap_or_default()),
        (true, false) => "Switched off.".into(),
        _ => {
            let mut w = if f.pages {
                format!("On. {} left to read now, one every few seconds.", f.left)
            } else {
                "On for lookups. QRZ pages are not read: this server does not hold the QRZ session (W1GIV_RUST_OWNS needs lookup).".to_string()
            };
            if let Some(why) = &f.stopped {
                w.push_str(&format!(" Stopped for today: {why}"));
            }
            w
        }
    };
    view! { <section class="ss-panel qsl-panel" aria-label="Reading QRZ">
        <div class="qsl-head"><h2>"Reading QRZ"</h2></div>
        <label class="ss-check"><input type="checkbox" checked=s.fetch on:change=move |e| save(json!({ "fetch": checked_of(&e) }), pg, "Saved.") />"Look up stations worth a card, and read what their QRZ page says about cards"</label>
        <p class="ss-muted qsl-small">{words}</p>
    </section> }
}

#[component]
fn Return_() -> impl IntoView {
    let load = use_load(|| api::qsl::summary());
    view! { {render(load, |s| {
        let ret = RwSignal::new(s.settings.return_address.clone());
        let (us, intl) = (s.settings.postage_us, s.settings.postage_intl);
        view! { <form class="ss-panel qsl-panel" aria-label="Return address" on:submit=move |e| { e.prevent_default(); spawn_local(async move {
            match api::qsl::settings(&json!({ "returnAddress": ret.get_untracked(), "postageUs": us, "postageIntl": intl })).await { Ok(_) => say("Saved.", Tone::Ok), Err(e) => say(e.message, Tone::Bad) } }); }>
            <div class="qsl-head"><h2>"Return address"</h2></div>
            <label class="qsl-field"><span class="ss-label">"Printed on address labels"</span><textarea class="ss-input qsl-text" rows="3" prop:value=move || ret.get() on:input=move |e| ret.set(value_of(&e))></textarea></label>
            <button type="submit" class="ss-btn">"Save address"</button>
        </form> }.into_any()
    })} }
}

#[component]
pub fn SettingsTab() -> impl IntoView {
    // loaded once: a save elsewhere on the page must not put back what is being typed
    let load = use_load(|| qsl_desk::get_::<Settings>("settings"));
    render(load, |s| {
        view! {
            {s.layout_damaged.then(|| view! { <div class="ss-banner ss-warn" role="alert"><p>"The saved card layout cannot be read, so the common one is shown. The saved one is kept until you save a layout in Settings."</p></div> })}
            <Money s=s.clone() />
            <CardLayout layout=s.layout.clone() />
            <Reading s=s />
            <Return_ />
        }
        .into_any()
    })
}
