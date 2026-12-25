//! First-run setup: the steps a new station goes through, each one saved as it is done and shown done afterwards
//! (web/src/screens/Setup.tsx).
use crate::{
    api::{self, profiles, setup},
    app::app,
    components::{settingsform::SettingsForm, stationpair::StationPair},
    legal::*,
    router::A,
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

#[component]
fn Step(
    n: u32,
    title: &'static str,
    done: bool,
    #[prop(optional)] optional: bool,
    open: bool,
    children: Children,
) -> impl IntoView {
    view! { <details class="ss-panel" open=open style="padding: 14px 18px">
        <summary style="cursor: pointer; display: flex; gap: 10px; align-items: center; list-style: none">
            <span aria-hidden="true" style=format!("width: 24px; height: 24px; border-radius: 12px; display: inline-flex; align-items: center; justify-content: center; font-size: 12px; font-weight: 700; background: {}; color: {}", if done { "var(--good-ink)" } else { "var(--sunken)" }, if done { "var(--surface)" } else { "var(--ink)" })>{if done { "✓".to_string() } else { n.to_string() }}</span>
            <span style="font-weight: 600; font-size: 15px; flex: 1">{title}</span>
            <span class=if done { "ss-tag ss-good" } else if optional { "ss-tag" } else { "ss-tag ss-warn" }>{if done { "Done" } else if optional { "Optional" } else { "To do" }}</span>
        </summary>
        <div style="padding-top: 14px; display: flex; flex-direction: column; gap: 12px">{children()}</div>
    </details> }
}
fn field(
    label: &'static str,
    value: RwSignal<String>,
    ph: &'static str,
    mono: bool,
    w: u32,
    ty: &'static str,
    required: bool,
    upper: bool,
) -> impl IntoView {
    view! { <label style=format!("display: flex; flex-direction: column; gap: 4px; flex: 1 1 {w}px; min-width: 0")><span class="ss-label">{label}</span>
    <input class=if mono { "ss-input m" } else { "ss-input" } type=ty required=required placeholder=ph prop:value=move || value.get() on:input=move |e| { let v = value_of(&e); value.set(if upper { v.to_uppercase() } else { v }); } /></label> }
}
fn alert(err: RwSignal<String>) -> impl IntoView {
    move || {
        let e = err.get();
        (!e.is_empty()).then(
            || view! { <div role="alert" style="color: var(--bad-ink); font-size: 13px">{e}</div> },
        )
    }
}

#[component]
fn ProfileStep(on_done: Callback<()>) -> impl IntoView {
    let (call, grid, state, name) = (
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new("Home".to_string()),
    );
    let err = RwSignal::new(String::new());
    view! { <form on:submit=move |e| { e.prevent_default(); err.set(String::new()); spawn_local(async move {
            let st = state.get_untracked().trim().to_uppercase();
            let mut b = json!({ "kind": "fixed", "name": name.get_untracked(), "callsign": call.get_untracked().trim().to_uppercase(), "grid": grid.get_untracked().trim(), "upload": true });
            if !st.is_empty() { b["state"] = json!(st); }
            match profiles::create(&b).await { Ok(_) => { say("Station profile saved.", Tone::Ok); on_done.srun(()); } Err(x) => err.sset(x.message) } }); } style="display: flex; flex-direction: column; gap: 12px">
        <p style="margin: 0">"A station profile is one place you operate from. Every QSO belongs to one, by the grid it was made from. Portable and mobile profiles, and an archive for a place you moved away from, are on Station Profiles."</p>
        <div style="display: flex; gap: 10px; flex-wrap: wrap">
            {field("Callsign", call, "N0CALL", true, 120, "text", true, true)}{field("Name", name, "", false, 140, "text", true, false)}
            {field("Grid (6 characters)", grid, "DM79wa", true, 120, "text", true, false)}{field("State", state, "IL", false, 60, "text", false, true)}
        </div>
        <div style="display: flex; gap: 10px; flex-wrap: wrap">
            <button class="ss-btn ss-btn-primary" type="submit">"Save the profile"</button>
            <button class="ss-btn" type="button" on:click=move |_| spawn_local(async move { match profiles::gps_grid().await { Ok(g) => grid.sset(g), Err(x) => err.sset(x) } })>"Use my location for the grid"</button>
        </div>
        {alert(err)}
    </form> }
}

const CLASSES: [(&str, &str); 5] = [
    ("technician", "US Technician"),
    ("general", "US General"),
    ("advanced", "US Advanced"),
    ("extra", "US Amateur Extra"),
    ("other", "Not a US license"),
];
#[component]
fn OperatorStep(class0: String, psk0: bool, on_done: Callback<()>) -> impl IntoView {
    let cls = RwSignal::new(class0);
    let psk = RwSignal::new(psk0);
    let ack = RwSignal::new(false);
    let err = RwSignal::new(String::new());
    view! { <form on:submit=move |e| { e.prevent_default(); err.set(String::new());
            if !ack.get_untracked() { err.set("Tick the box to say you have read this.".into()); return; }
            spawn_local(async move { match setup::operator(&cls.get_untracked(), psk.get_untracked()).await { Ok(_) => { say("Saved.", Tone::Ok); on_done.srun(()); } Err(x) => err.sset(x.message) } }); } style="display: flex; flex-direction: column; gap: 12px">
        <p style="margin: 0">{CONTROL_OPERATOR}</p><p style="margin: 0">{NO_LOGIN}</p>
        <label style="display: flex; flex-direction: column; gap: 4px; max-width: 320px"><span class="ss-label">"Your license class"</span>
            <select class="ss-input" prop:value=move || cls.get() on:change=move |e| cls.set(value_of(&e))>
                <option value="">"Not set: nothing is checked"</option>
                {CLASSES.iter().map(|(v, l)| { let v = *v; view! { <option value=v selected=move || cls.get() == v>{*l}</option> } }).collect_view()}
            </select></label>
        {move || (cls.get() == "other").then(|| view! { <p style="margin: 0">{NOT_US}</p> })}
        <label class="ss-check" style="display: flex; gap: 8px; align-items: flex-start"><input type="checkbox" prop:checked=move || psk.get() on:change=move |e| psk.set(checked_of(&e)) /><span>{PSK_REPORTER}" You can change this on the Digital page."</span></label>
        <label class="ss-check" style="display: flex; gap: 8px; align-items: flex-start; font-weight: 600"><input type="checkbox" prop:checked=move || ack.get() on:change=move |e| ack.set(checked_of(&e)) /><span>"I have read this. I am the control operator of this station and responsible for what it transmits."</span></label>
        <div><button class="ss-btn ss-btn-primary" type="submit">"Save"</button></div>
        {alert(err)}
    </form> }
}

#[component]
fn LotwTest() -> impl IntoView {
    let r = RwSignal::new(None::<(bool, String)>);
    let busy = RwSignal::new(false);
    view! { <div style="display: flex; gap: 10px; align-items: center; flex-wrap: wrap">
        <button class="ss-btn" type="button" disabled=move || busy.get() on:click=move |_| { busy.set(true); spawn_local(async move {
            r.sset(Some(match setup::test_lotw().await { Ok(v) => (v.get("ok").and_then(|o| o.as_bool()).unwrap_or(false), v.get("error").and_then(|e| e.as_str()).unwrap_or("").to_string()), Err(e) => (false, e.message) })); busy.sset(false); }); }>{move || if busy.get() { "Asking LoTW…" } else { "Test the login" }}</button>
        {move || r.get().map(|(ok, e)| view! { <span class=if ok { "ss-tag ss-good" } else { "ss-tag ss-bad" }>{if ok { "LoTW accepted the login".to_string() } else { e }}</span> })}
    </div> }
}

#[component]
fn CertificateStep(steps: Value, on_done: Callback<()>) -> impl IntoView {
    let c = steps["certificate"].clone();
    let have = RwSignal::new(true);
    let file = RwSignal::new_local(None::<web_sys::File>);
    let pass = RwSignal::new(String::new());
    let err = RwSignal::new(String::new());
    let keys = [
        "name",
        "addr1",
        "addr2",
        "city",
        "state",
        "zip",
        "email",
        "notBefore",
    ];
    let f: Vec<RwSignal<String>> = keys.iter().map(|_| RwSignal::new(String::new())).collect();
    let made = RwSignal::new(None::<String>);
    let requests: Vec<String> = c["requests"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let cleared = RwSignal::new(false);
    if c["done"].as_bool().unwrap_or(false) {
        let t = c["active"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| {
                        format!(
                            "{}{}",
                            x["call"].as_str().unwrap_or(""),
                            x["expires"]
                                .as_str()
                                .map(|e| format!(
                                    ", valid until {}",
                                    e.chars().take(10).collect::<String>()
                                ))
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        return view! { <p style="margin: 0">"Installed: "{t}". Uploads are signed with it."</p> }
            .into_any();
    }
    let callsign = steps["profile"]["callsign"]
        .as_str()
        .unwrap_or("your callsign")
        .to_string();
    let is_p12 = move || {
        file.with(|f| {
            f.as_ref()
                .map_or(false, |f| f.name().to_lowercase().ends_with(".p12"))
        })
    };
    let upload = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        err.set(String::new());
        let Some(fl) = file.get_untracked() else {
            return;
        };
        spawn_local(async move {
            let name = fl.name();
            let Ok(buf) = wasm_bindgen_futures::JsFuture::from(fl.array_buffer()).await else {
                return;
            };
            let buf: js_sys::ArrayBuffer = buf.unchecked_into();
            let p = pass.try_get_untracked().unwrap_or_default();
            match setup::upload_cert(
                &name,
                &buf,
                if name.to_lowercase().ends_with(".p12") {
                    Some(&p)
                } else {
                    None
                },
            )
            .await
            {
                Ok(r) => {
                    if r["installed"].as_bool().unwrap_or(false) {
                        say(
                            "Certificate installed. Waiting QSOs go up to LoTW now.",
                            Tone::Ok,
                        );
                        on_done.srun(());
                    } else {
                        err.sset(r["detail"].as_str().unwrap_or("").to_string())
                    }
                }
                Err(x) => err.sset(x.message),
            }
        });
    };
    let f2 = f.clone();
    let request = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        err.set(String::new());
        let mut b = serde_json::Map::new();
        for (k, s) in keys.iter().zip(f2.iter()) {
            b.insert(k.to_string(), json!(s.get_untracked()));
        }
        spawn_local(async move {
            match setup::request_cert(&Value::Object(b)).await {
                Ok(r) => {
                    made.sset(r["file"].as_str().map(String::from));
                    on_done.srun(());
                }
                Err(x) => err.sset(x.message),
            }
        });
    };
    let req2 = requests.clone();
    view! { <div style="display: flex; flex-direction: column; gap: 12px">
        <p style="margin: 0">"Uploads to LoTW are signed with your ARRL certificate. Its private key stays on this server."</p>
        <div class="ss-seg" role="tablist" style="align-self: flex-start">
            <button type="button" role="tab" aria-selected=move || have.get().to_string() class=move || have.get().then_some("on") on:click=move |_| have.set(true)>"I have a certificate"</button>
            <button type="button" role="tab" aria-selected=move || (!have.get()).to_string() class=move || (!have.get()).then_some("on") on:click=move |_| have.set(false)>"Request a new one"</button>
        </div>
        {move || if have.get() { view! {
            <form on:submit=upload.clone() style="display: flex; flex-direction: column; gap: 10px">
                <span>"A "<span class="m">".p12"</span>" backup from TQSL on another computer (TQSL, Callsign Certificates, Save), or the "<span class="m">".tq6"</span>" ARRL emailed for a request made on this server."</span>
                <input type="file" accept=".p12,.tq6" aria-label="Certificate file" on:change=move |e| file.set(e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()).and_then(|i| i.files()).and_then(|l| l.get(0))) />
                {move || is_p12().then(|| field("Passphrase the .p12 was saved with", pass, "", false, 240, "password", false, false))}
                <div><button class="ss-btn ss-btn-primary" type="submit" disabled=move || file.with(|f| f.is_none())>"Install"</button></div>
            </form> }.into_any()
        } else if made.get().is_some() || (!req2.is_empty() && !cleared.get()) {
            let list: Vec<String> = match made.get() { Some(m) => vec![m], None => req2.clone() };
            view! { <div style="display: flex; flex-direction: column; gap: 8px">
                <span>"Request made. Upload it on the LoTW website (Your Account, Request a certificate, upload the .tq5). ARRL checks it, then emails a .tq6: install that here with \"I have a certificate\"."</span>
                {list.into_iter().map(|r| view! { <a class="ss-btn" style="align-self: flex-start" href=format!("/api/setup/certificate/request/{}", enc(&r))>"Download "{r.clone()}</a> }).collect_view()}
                <button type="button" class="linkbtn" style="align-self: flex-start" on:click=move |_| { made.set(None); cleared.set(true); have.set(false); }>"Make another request"</button>
            </div> }.into_any()
        } else { let f = f.clone(); let request = request.clone(); let callsign = callsign.clone(); view! {
            <form on:submit=request style="display: flex; flex-direction: column; gap: 10px">
                <span>"For "{callsign}". The name and address must match your license; ARRL checks them."</span>
                <div style="display: flex; gap: 10px; flex-wrap: wrap">{field("Name", f[0], "", false, 220, "text", true, false)}{field("Email", f[6], "", false, 220, "email", true, false)}</div>
                <div style="display: flex; gap: 10px; flex-wrap: wrap">{field("Address", f[1], "", false, 260, "text", true, false)}{field("Address line 2", f[2], "", false, 160, "text", false, false)}</div>
                <div style="display: flex; gap: 10px; flex-wrap: wrap">{field("City", f[3], "", false, 160, "text", true, false)}{field("State", f[4], "", false, 60, "text", false, true)}{field("ZIP", f[5], "", false, 90, "text", true, false)}{field("First QSO date it covers", f[7], "", false, 160, "date", true, false)}</div>
                <div><button class="ss-btn ss-btn-primary" type="submit">"Make the request"</button></div>
            </form> }.into_any() }}
        {alert(err)}
    </div> }.into_any()
}

fn list_of(l: &setup::SettingsList) -> Vec<setup::Setting> {
    l.settings.clone()
}
#[component]
pub fn Setup() -> impl IntoView {
    let a = app();
    let st = use_load(|| setup::state());
    let settings = use_load(|| setup::settings());
    let reload = Callback::new(move |_| {
        st.reload();
        settings.reload();
        (a.refresh).run(());
    });
    move || {
        let (s, ls) = (st.state.get(), settings.state.get());
        if let Some(e) = s.error.clone() {
            return view! { <Failed error=e retry=st.reloader() /> }.into_any();
        }
        let (Some(s), Some(ls)) = (s.data.clone(), ls.data.clone()) else {
            return view! { <Loading /> }.into_any();
        };
        let steps = s.steps.clone();
        let done = |k: &str| steps[k]["done"].as_bool().unwrap_or(false);
        let (d_op, d_pr, d_lo, d_ce, d_st) = (
            done("operator"),
            done("profile"),
            done("lotw"),
            done("certificate"),
            done("station"),
        );
        let d_opt = done("qrz") && done("clublog") && done("hamqth") && done("wrl");
        let op_at = intl(
            js_sys::Date::parse(steps["operator"]["at"].as_str().unwrap_or("")),
            "en-US",
            "{}",
        );
        let op_cls = steps["operator"]["licenseClass"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let op_psk = steps["operator"]["psk"].as_bool().unwrap_or(false);
        let prof_call = steps["profile"]["callsign"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let (ag, on) = (
            steps["station"]["agents"].as_i64().unwrap_or(0),
            steps["station"]["online"].as_i64().unwrap_or(0),
        );
        let (l1, l2) = (list_of(&ls), list_of(&ls));
        let steps_c = steps.clone();
        let order = ["operator", "profile", "lotw", "certificate", "station"];
        let next = order.iter().find(|k| !done(k)).copied();
        let sub = if next.is_some() {
            view! { "A few steps, each saved as you go. Come back to this page any time." }
                .into_any()
        } else {
            view! { "All set. Everything here can be changed on "<A to="/settings">"Settings"</A>", "<A to="/stations">"Station Profiles"</A>" and "<A to="/station">"Station Computer"</A>"." }.into_any()
        };
        let prof_n = steps["profile"]["stations"].as_i64().unwrap_or(0);
        let on_saved =
            Callback::new(move |_: (Vec<api::setup::Setting>, Vec<String>)| reload.run(()));
        view! {
            <div style="display: flex; flex-direction: column; gap: 14px; max-width: 820px">
                <PageHeader title="Set up W1GIV" sub_node=sub />
                <Step n=1 title="Before you transmit" done=d_op open=next == Some("operator")>
                    {if d_op { view! { <p style="margin: 0">"Read and accepted on "{op_at}". License class and PSK Reporter can be changed on "<A to="/settings">"Settings"</A>" and the Digital page."</p> }.into_any() }
                     else { view! { <OperatorStep class0=op_cls psk0=op_psk on_done=reload /> }.into_any() }}
                </Step>
                <Step n=2 title="Your station" done=d_pr open=next == Some("profile")>
                    {if d_pr { view! { <p style="margin: 0">{prof_n}" profile"{if prof_n == 1 { "" } else { "s" }}" for "{prof_call}". "<A to="/stations">"Station Profiles"</A></p> }.into_any() } else { view! { <ProfileStep on_done=reload /> }.into_any() }}
                </Step>
                <Step n=3 title="Logbook of The World login" done=d_lo open=next == Some("lotw")>
                    <p style="margin: 0">"W1GIV downloads every QSO and QSL from LoTW each night, and uploads what LoTW is missing."</p>
                    <SettingsForm settings=l1 keys=vec!["LOTW_USERNAME", "LOTW_PASSWORD"] on_saved=on_saved />
                    {d_lo.then(|| view! { <LotwTest /> })}
                </Step>
                <Step n=4 title="LoTW certificate" done=d_ce open=next == Some("certificate")><CertificateStep steps=steps_c on_done=reload /></Step>
                <Step n=5 title="Station computer" done=d_st open=next == Some("station")>
                    {d_st.then(|| view! { <p style="margin: 0">{ag}" paired, "{on}" online. "<A to="/station">"Station Computer"</A></p> })}
                    <StationPair />
                </Step>
                <Step n=6 title="QRZ, Club Log, HamQTH and World Radio League" done=d_opt optional=true open=false>
                    <SettingsForm settings=l2 keys=vec!["QRZ_USERNAME", "QRZ_PASSWORD", "CLUBLOG_TOKEN", "HAMQTH_API_KEY", "HAMQTH_USERNAME", "HAMQTH_PASSWORD", "WRL_API_KEY"] on_saved=on_saved />
                    <p style="margin: 0">"QRZ Logbook keys, one per station profile, are on "<A to="/settings">"Settings"</A>"."</p>
                </Step>
            </div> }.into_any()
    }
}
