//! The station app (station/src): its WSJT-X.ini editor, the noise meter's numbers, the rigctld model list, and the
//! agent's rules (radio watch, the drive presses, the control-link Halt, updates only when idle) against a fake
//! computer and a fake server. Ported from test/station-app.test.ts, assertion for assertion. Invented data only.
mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use w1giv_station::agent::{
    Agent, HelloAnswer, JobsConfig, SstvJobInfo, SstvState, StationConfig, VersionRef, WsjtxConfig,
};
use w1giv_station::client::Client;
use w1giv_station::home::read_pairing;
use w1giv_station::ini::{
    WsjtxWants, change_value, edit_ini, ini_value, js_trim, variants, wanted_settings,
};
use w1giv_station::noise::{BLOCK, NoiseMeter, RATE, analyse};
use w1giv_station::pair::{pair, station_name_with};
use w1giv_station::platform::Proc;
use w1giv_station::release_key::{
    RELEASE_PUBLIC_KEY, parse_public_key, public_key_pem, release_signed,
};
use w1giv_station::rigctl::{RigHealth, RigModel, parse_models, rig_health};

// ── WSJT-X.ini ─────────────────────────────────────────────────────────────────────────────────────────────────
const INI: &str = "[Configuration]\r\nMyCall=N0CALL\r\nRig=None\r\nMacros=TNX 73 GL, RR73\r\n\r\n[Common]\r\nMode=FT8\r\nHoldTxFreq=false\r\n\r\n[MainWindow]\r\ngeometry=@ByteArray(\\x1\\xd9\\xd0\\xcb)\r\n";

fn kv(a: &[(&str, &str)]) -> Vec<(String, String)> {
    a.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn ini_changes_only_the_keys_asked_for_keeps_every_other_line_and_the_crlf_endings() {
    let changes = vec![
        (
            "Configuration".to_string(),
            kv(&[
                ("Rig", "Hamlib NET rigctl"),
                ("CATNetworkPort", "127.0.0.1:4532"),
            ]),
        ),
        ("Common".to_string(), kv(&[("HoldTxFreq", "true")])),
    ];
    let (text, changed) = edit_ini(INI, &changes);
    assert_eq!(
        changed,
        vec![
            "Configuration/Rig",
            "Configuration/CATNetworkPort",
            "Common/HoldTxFreq"
        ]
    );
    assert!(text.contains("Macros=TNX 73 GL, RR73\r\n"));
    assert!(text.contains("geometry=@ByteArray(\\x1\\xd9\\xd0\\xcb)\r\n"));
    assert_eq!(
        ini_value(&text, "Configuration", "Rig").as_deref(),
        Some("Hamlib NET rigctl")
    );
    assert_eq!(
        ini_value(&text, "Configuration", "CATNetworkPort").as_deref(),
        Some("127.0.0.1:4532")
    );
    assert_eq!(
        ini_value(&text, "Common", "HoldTxFreq").as_deref(),
        Some("true")
    );
    // no bare LF
    let b = text.as_bytes();
    assert!(
        !(1..b.len()).any(|i| b[i] == b'\n' && b[i - 1] != b'\r'),
        "no bare LF"
    );
    // the new key sits inside its section, before the blank line
    assert!(text.find("CATNetworkPort").unwrap() < text.find("[Common]").unwrap());
}

#[test]
fn ini_nothing_to_change_gives_the_same_text_and_no_changes_a_missing_file_gets_both_sections() {
    let w = |call: Option<&str>| WsjtxWants {
        rigctld_port: 4532,
        call: call.map(str::to_string),
        ..Default::default()
    };
    let once = edit_ini(INI, &wanted_settings(&w(Some("N0CALL")))).0;
    let again = edit_ini(&once, &wanted_settings(&w(Some("N0CALL"))));
    assert!(again.1.is_empty());
    assert_eq!(again.0, once);
    let fresh = edit_ini(
        "",
        &wanted_settings(&WsjtxWants {
            rigctld_port: 4600,
            udp_host: Some("192.0.2.10".into()),
            udp_port: Some(2237),
            ..Default::default()
        }),
    )
    .0;
    assert_eq!(
        ini_value(&fresh, "Configuration", "CATNetworkPort").as_deref(),
        Some("127.0.0.1:4600")
    );
    assert_eq!(
        ini_value(&fresh, "Configuration", "UDPServer").as_deref(),
        Some("192.0.2.10")
    );
    assert_eq!(
        ini_value(&fresh, "Common", "AutoSeq").as_deref(),
        Some("true")
    );
}

#[test]
fn ini_the_station_sets_what_the_server_relies_on_psk_reporter_off_the_server_spots() {
    let w = wanted_settings(&WsjtxWants {
        rigctld_port: 4532,
        ..Default::default()
    });
    assert_eq!(
        change_value(&w, "Configuration", "AcceptUDPRequests"),
        Some("true")
    );
    assert_eq!(
        change_value(&w, "Configuration", "PSKReporter"),
        Some("false")
    );
    assert_eq!(
        change_value(&w, "Configuration", "PTTMethod"),
        Some(variants::PTT_CAT)
    );
    assert_eq!(change_value(&w, "Common", "HoldTxFreq"), Some("true"));
    // Qt's encoding as WSJT-X 3.0 writes it itself (checked byte for byte against a real WSJT-X.ini)
    assert_eq!(
        variants::PTT_CAT,
        "@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::PTTMethod\\0\\0\\0\\0\\xfPTT_method_CAT\\0)"
    );
}

// ── noise meter ────────────────────────────────────────────────────────────────────────────────────────────────
#[test]
fn noise_a_full_scale_1_khz_tone_reads_minus_3_dbfs_rms_and_0_dbfs_peak_silence_reads_the_floor() {
    let tone: Vec<i16> = (0..BLOCK)
        .map(|i| {
            (32767.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / RATE as f64).sin()).round()
                as i16
        })
        .collect();
    let w1giv_station::noise::NoiseBlock(start, med, rms, peak) = analyse(&tone, 10_050);
    assert_eq!(start, 10_000);
    assert!((rms - -3.0).abs() < 0.2, "rms {rms}");
    assert!(peak.abs() < 0.1, "peak {peak}");
    assert!(med < -40.0, "one tone is not the median of the passband");
    let quiet = analyse(&vec![0i16; BLOCK], 0);
    assert!(quiet.1 < -150.0 && quiet.2 < -150.0);
}

#[test]
fn noise_the_meter_cuts_a_byte_stream_into_50_ms_blocks_and_keeps_at_most_1200() {
    let mut m = NoiseMeter::new();
    m.push(&vec![0u8; BLOCK * 2 * 20 + 100], 5_000); // one second and a bit
    let out = m.drain();
    assert_eq!(out.len(), 20);
    assert_eq!(out[19].0, 5_000 - 50);
    assert_eq!(m.drain().len(), 0);
    m.push(&vec![0u8; BLOCK * 2 * 1300], 9_000);
    assert_eq!(m.drain().len(), 1200);
}

#[test]
fn noise_keeps_the_12_khz_tap_four_samples_averaged_across_odd_chunks() {
    let mut m = NoiseMeter::new();
    // samples 4, 8, 12, 16 -> one value 10; the bytes arrive split in the middle of a sample
    let bytes: Vec<u8> = [4i16, 8, 12, 16]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    m.push(&bytes[..3], 0);
    m.push(&bytes[3..], 0);
    assert_eq!(m.drain_pcm(), 10i16.to_le_bytes().to_vec());
    assert!(m.drain_pcm().is_empty());
}

// ── rigctld -l ─────────────────────────────────────────────────────────────────────────────────────────────────
#[test]
fn models_reads_hamlib_4_7_rigctld_l() {
    let text = [
        " Rig #  Mfg                    Model                   Version         Status      Macro",
        "     1  Hamlib                 Dummy                   20240709.0      Stable      RIG_MODEL_DUMMY",
        "     5  TRXManager             TRXManager 5.7.630+     20210613.0      Stable      RIG_MODEL_TRXMANAGER_RIG",
        "  3070  Icom                   IC-7100                 20250517.8      Stable      RIG_MODEL_IC7100",
        "  3094  Icom                   IC-7300MK2              20250517.14     Beta        RIG_MODEL_IC7300MK2",
    ]
    .join("\n");
    let m = |model, maker: &str, name: &str| RigModel {
        model,
        maker: maker.into(),
        name: name.into(),
    };
    assert_eq!(
        parse_models(&text),
        vec![
            m(1, "Hamlib", "Dummy"),
            m(5, "TRXManager", "TRXManager 5.7.630+"),
            m(3070, "Icom", "IC-7100"),
            m(3094, "Icom", "IC-7300MK2")
        ]
    );
    assert!(parse_models("garbage").is_empty());
}

// ── the agent against a fake computer and a fake server ────────────────────────────────────────────────────────
const WSJTX: &str = "/usr/bin/wsjtx";

#[tokio::test]
async fn agent_every_call_carries_the_write_header_and_the_station_token() {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    let seen = c.srv.seen();
    assert_eq!(seen[0].path, "/api/station/hello");
    assert_eq!(seen[0].headers["x-w1giv"], "1");
    assert_eq!(seen[0].headers["authorization"], "Bearer tok");
    assert_eq!(c.a.st().config.radio.as_ref().map(|r| r.model), Some(3070));
}

#[tokio::test]
async fn agent_the_radio_counts_as_connected_only_after_two_polls_in_a_row_disconnect_stops_the_helpers_before_wsjtx()
 {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.present.store(true, Ordering::SeqCst);
    c.a.watch_step().await.unwrap();
    assert!(!c.a.st().radio_present, "one poll is not enough");
    c.a.watch_step().await.unwrap();
    assert!(c.a.st().radio_present);
    assert!(c.a.st().station_on);
    c.p.present.store(false, Ordering::SeqCst);
    c.a.watch_step().await.unwrap();
    c.a.watch_step().await.unwrap();
    assert!(!c.a.st().radio_present);
    assert!(!c.a.st().station_on);
    assert_eq!(
        c.p.calls_where(|x| x == "noiseStop" || x == "closeWsjtx"),
        vec!["noiseStop", "closeWsjtx"]
    );
}

#[tokio::test]
async fn agent_a_disconnect_says_what_went_the_port_the_sound_card_or_every_sound_card_remote_desktop()
 {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    let port = c.a.st().config.radio.as_ref().unwrap().port.clone();
    let dev = |path: &str| w1giv_station::platform::SerialDevice {
        path: path.into(),
        vid: Some("10C4".into()),
        pid: Some("EA60".into()),
        name: None,
    };
    *c.p.devs.lock().unwrap() = w1giv_station::platform::Devices {
        serial: vec![],
        playback: vec!["radio-out".into()],
        capture: vec!["radio-in".into()],
    };
    assert_eq!(c.a.why_gone(&port).await, format!("{port} gone"));
    *c.p.devs.lock().unwrap() = w1giv_station::platform::Devices {
        serial: vec![dev(&port)],
        playback: vec!["speakers".into()],
        capture: vec!["webcam".into()],
    };
    assert_eq!(
        c.a.why_gone(&port).await,
        format!("{port} is still there, the radio's sound card is not")
    );
    *c.p.devs.lock().unwrap() = w1giv_station::platform::Devices {
        serial: vec![dev(&port)],
        playback: vec![],
        capture: vec![],
    };
    assert!(
        c.a.why_gone(&port)
            .await
            .contains("no sound cards at all; Remote Desktop takes them")
    );
}

fn reply_cell(v: Value) -> Arc<Mutex<Value>> {
    Arc::new(Mutex::new(v))
}

#[tokio::test]
async fn agent_drive_sets_the_level_and_presses_only_what_the_server_asks_for() {
    let reply = reply_cell(json!({ "volume": null, "pollMs": 2000 }));
    let r2 = reply.clone();
    let c = agent_with(with_hello(hello(), move |_, _| {
        Reply::Json(r2.lock().unwrap().clone())
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    assert_eq!(c.a.drive_step().await.unwrap(), 2000);
    assert!(c.p.calls().is_empty(), "nothing asked, nothing pressed");
    *reply.lock().unwrap() =
        json!({ "volume": 0.55, "tickHold": true, "txDf": 1234, "enableTx": true });
    c.a.drive_step().await.unwrap();
    assert_eq!(
        c.p.calls(),
        vec!["volume 0.55", "tickHold", "txdf 1234", "enableTx"]
    );
}

#[tokio::test]
async fn agent_start_wsjtx_from_the_site_starts_it_when_it_is_not_running_and_nothing_else() {
    let reply = reply_cell(json!({ "volume": null, "pollMs": 5000, "startWsjtx": true }));
    let r2 = reply.clone();
    let c = agent_with(with_hello(hello(), move |_, _| {
        Reply::Json(r2.lock().unwrap().clone())
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.a.st().station_on = true;
    c.a.drive_step().await.unwrap();
    assert_eq!(
        c.p.calls(),
        vec!["startWsjtx"],
        "not running: started, no Halt, no close"
    );
    *reply.lock().unwrap() = json!({ "volume": null, "pollMs": 5000 });
    c.p.clear_calls();
    c.a.drive_step().await.unwrap();
    assert!(c.p.calls().is_empty(), "taken once");
}

#[tokio::test]
async fn agent_start_wsjtx_on_one_that_runs_without_sending_halts_it_closes_it_then_starts_it() {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({ "volume": null, "pollMs": 5000, "startWsjtx": true }))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.a.st().station_on = true;
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    c.p.close_stops.store(true, Ordering::SeqCst);
    c.a.drive_step().await.unwrap();
    assert_eq!(
        c.p.calls(),
        vec!["haltTx", "closeWsjtx", "startWsjtx"],
        "Halt first, so nothing is left keyed"
    );
}

#[tokio::test]
async fn agent_start_wsjtx_is_ignored_when_wsjtx_is_run_by_hand() {
    let mut h = hello();
    h.config.wsjtx = Some(WsjtxConfig {
        manage: Some(false),
        path: None,
    });
    let c = agent_with(with_hello(h, |_, _| {
        Reply::Json(json!({ "volume": null, "pollMs": 5000, "startWsjtx": true }))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.a.st().station_on = true;
    c.a.drive_step().await.unwrap();
    assert!(c.p.calls().is_empty());
}

#[tokio::test]
async fn agent_wsjtx_that_quit_by_itself_is_reported_not_left_as_started_and_not_started_again() {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.present.store(true, Ordering::SeqCst);
    c.a.watch_step().await.unwrap();
    c.a.watch_step().await.unwrap();
    assert_eq!(c.a.st().jobs["wsjtx"].detail.as_deref(), Some("started"));
    c.p.wsjtx_running.store(false, Ordering::SeqCst); // closed or crashed
    c.tick(31_000);
    c.a.watch_step().await.unwrap();
    assert_eq!(c.a.st().jobs["wsjtx"].state, "off");
    assert!(
        c.a.st().jobs["wsjtx"]
            .detail
            .as_deref()
            .unwrap_or("")
            .contains("not running")
    );
    assert_eq!(
        c.p.calls_where(|x| x == "startWsjtx"),
        vec!["startWsjtx"],
        "only the start when the radio came"
    );
}

#[tokio::test]
async fn agent_wsjtx_already_running_when_the_app_starts_is_watched_too_its_quitting_later_is_reported()
 {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    c.a.start_station().await.unwrap();
    assert_eq!(
        c.a.st().jobs["wsjtx"].detail.as_deref(),
        Some("already running")
    );
    assert!(
        c.p.calls_where(|x| x == "startWsjtx").is_empty(),
        "not started twice"
    );
    c.p.wsjtx_running.store(false, Ordering::SeqCst);
    c.tick(31_000);
    c.a.check_wsjtx_running().await;
    assert_eq!(c.a.st().jobs["wsjtx"].state, "off");
}

#[tokio::test]
async fn agent_drive_does_nothing_while_the_radio_is_off() {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = false;
    c.a.drive_step().await.unwrap();
    assert_eq!(c.srv.count("/api/wsjtx/audio"), 0);
    assert!(c.p.calls().is_empty());
}

fn up_or_down(
    up: Arc<AtomicBool>,
) -> impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static {
    move |_, _| {
        if up.load(Ordering::SeqCst) {
            Reply::Json(hello_json(&hello()))
        } else {
            Reply::Err(502, "down".into())
        }
    }
}

#[tokio::test]
async fn agent_with_the_server_gone_for_over_60_s_while_wsjtx_runs_halt_tx_is_pressed_once() {
    let up = Arc::new(AtomicBool::new(true));
    let c = agent_with(up_or_down(up.clone())).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    up.store(false, Ordering::SeqCst);
    c.tick(30_000);
    c.a.hello_step().await.unwrap();
    c.a.link_step().await.unwrap();
    assert!(c.p.calls().is_empty(), "30 s is a restart, not a lost link");
    c.tick(31_000);
    c.a.link_step().await.unwrap();
    c.a.link_step().await.unwrap();
    assert_eq!(c.p.calls(), vec!["haltTx"], "pressed once");
    up.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    c.tick(120_000);
    assert_eq!(
        c.p.calls(),
        vec!["haltTx"],
        "nothing pressed again when the server is back"
    );
}

#[tokio::test]
async fn agent_a_quiet_station_keeps_its_link_by_the_beat_so_no_halt_while_the_server_answers() {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    for _ in 0..40 {
        c.tick(5000);
        c.a.link_step().await.unwrap(); // 200 s with no hello, drive or noise call
    }
    assert!(c.p.calls().is_empty(), "no Halt while the server answers");
    assert!(c.srv.count("/api/station/beat") >= 10, "the beat went out");
}

#[tokio::test]
async fn agent_a_halt_that_fails_during_an_outage_is_pressed_again_until_it_works() {
    let up = Arc::new(AtomicBool::new(true));
    let c = agent_with(up_or_down(up.clone())).await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    up.store(false, Ordering::SeqCst);
    c.p.halt_fails.store(2, Ordering::SeqCst);
    c.tick(61_000);
    for _ in 0..5 {
        c.a.link_step().await.unwrap();
        c.tick(5000);
    }
    assert_eq!(
        c.p.calls(),
        vec!["haltTx", "haltTx", "haltTx"],
        "two failures, then it worked, then no more"
    );
}

#[tokio::test]
async fn agent_wsjtx_open_with_settings_to_change_is_restarted_once_only_while_the_station_is_idle()
{
    let idle = Arc::new(AtomicBool::new(false));
    let i2 = idle.clone();
    let rig = fake_rigctld().await;
    let port = rig.port;
    let c = agent_with(move |_, _| {
        let i = i2.load(Ordering::SeqCst);
        Reply::Json(hello_json(&hello_with(|h| {
            h.config.radio.as_mut().unwrap().rigctld_port = Some(port);
            h.idle = w1giv_station::agent::IdleAnswer {
                idle: i,
                reason: if i {
                    "no transmission for 45 min".into()
                } else {
                    "transmitted 1 min ago".into()
                },
            }
        })))
    })
    .await;
    *c.p.wsjtx_found.lock().unwrap() = Some(w1giv_station::platform::WsjtxInfo {
        exe: WSJTX.into(),
        version: Some("3.0.2".into()),
    });
    c.p.wsjtx_running.store(true, Ordering::SeqCst);
    c.a.st().station_on = true;
    c.a.hello_step().await.unwrap();
    assert!(c.p.calls().is_empty(), "not idle: WSJT-X is left alone");
    assert!(
        serde_json::to_string(&c.a.st().jobs["wsjtx"].detail)
            .unwrap()
            .contains("wait until the station is idle")
    );
    idle.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    assert_eq!(
        c.p.calls(),
        vec!["haltTx", "closeWsjtx", "startWsjtx"],
        "idle: closed and started again with its settings"
    );
    c.a.hello_step().await.unwrap();
    assert_eq!(
        c.p.calls(),
        vec!["haltTx", "closeWsjtx", "startWsjtx"],
        "the same settings are never tried twice"
    );
}

#[tokio::test]
async fn agent_no_halt_when_wsjtx_is_not_running() {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    c.tick(120_000);
    c.a.link_step().await.unwrap();
    assert!(c.p.calls().is_empty());
}

fn update_hello(
    idle: Arc<AtomicBool>,
) -> impl Fn(&str, Option<&Value>) -> Reply + Send + Sync + 'static {
    move |_, _| {
        let i = idle.load(Ordering::SeqCst);
        Reply::Json(hello_json(&hello_with(|h| {
            h.server = VersionRef {
                version: "1.3.0".into(),
            };
            h.update = Some(VersionRef {
                version: "1.3.0".into(),
            });
            h.idle = w1giv_station::agent::IdleAnswer {
                idle: i,
                reason: if i {
                    "no transmission for 45 min".into()
                } else {
                    "transmitted 1 min ago".into()
                },
            };
        })))
    }
}

#[tokio::test]
async fn agent_an_update_waits_while_the_station_is_not_idle_on_linux_it_hands_the_version_to_the_host_updater()
 {
    let idle = Arc::new(AtomicBool::new(false));
    let c = agent_with(update_hello(idle.clone())).await;
    c.a.hello_step().await.unwrap();
    assert_eq!(c.a.st().update_state.state, "waiting");
    assert!(
        c.a.st()
            .update_state
            .detail
            .clone()
            .unwrap()
            .contains("until the station is idle")
    );
    assert!(!c.home.path().join("desired-version").exists());
    idle.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(c.home.path().join("desired-version"))
            .unwrap()
            .trim(),
        "1.3.0"
    );
}

#[tokio::test]
async fn agent_a_version_that_did_not_install_waits_after_a_restart_and_longer_after_three_tries() {
    let c = agent_with(update_hello(Arc::new(AtomicBool::new(true)))).await;
    let desired = c.home.path().join("desired-version");
    let clock = Arc::new(AtomicI64::new(1_000_000));
    // a new app on the same computer: the app, and whether it tried to install
    let restarted = async |ms: i64| {
        clock.fetch_add(ms, Ordering::SeqCst);
        let _ = std::fs::remove_file(&desired);
        let now = clock.clone();
        let a = Agent::with_clock(
            c.p.clone(),
            Client::new(&format!("{}/", c.srv.url()), Some("tok")),
            "1.2.0",
            c.home.path(),
            Arc::new(move || now.load(Ordering::SeqCst)),
        );
        a.no_sleep.store(true, Ordering::SeqCst);
        a.hello_step().await.unwrap();
        let tried = desired.exists();
        (a, tried)
    };
    assert!(restarted(0).await.1);
    assert!(!restarted(60_000).await.1);
    let (a, tried) = restarted(600_000).await;
    assert!(!tried);
    assert_eq!(a.st().update_state.state, "failed");
    a.hello_step().await.unwrap();
    assert!(
        a.st()
            .problems
            .iter()
            .any(|m| m.contains("1.3.0 did not work")),
        "shown as a problem"
    );
    assert!(restarted(3_600_000).await.1);
    assert!(restarted(3_600_000).await.1);
    assert!(!restarted(3_600_000).await.1, "three tries: now a day");
    assert!(restarted(86_400_000).await.1);
}

#[tokio::test]
async fn agent_a_version_that_was_put_back_is_not_installed_again() {
    let c = agent_with(update_hello(Arc::new(AtomicBool::new(true)))).await;
    std::fs::write(c.home.path().join("failed-version"), "1.3.0\n").unwrap();
    c.a.hello_step().await.unwrap();
    assert!(!c.home.path().join("desired-version").exists());
    assert_eq!(c.a.st().update_state.state, "failed");
    c.a.hello_step().await.unwrap();
    assert!(
        c.a.st()
            .problems
            .iter()
            .any(|m| m.contains("did not stay running")),
        "{:?}",
        c.a.st().problems
    );
    // a newer release than the one that failed is installed
    std::fs::write(c.home.path().join("failed-version"), "1.2.9\n").unwrap();
    c.a.hello_step().await.unwrap();
    assert!(c.home.path().join("desired-version").exists());
}

#[tokio::test]
async fn agent_with_updates_off_a_newer_release_is_never_downloaded_or_installed() {
    let idle = Arc::new(AtomicBool::new(true));
    let c = agent_with(update_hello(idle)).await;
    c.a.no_update.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    assert_eq!(c.a.st().update_state.state, "current");
    assert!(
        c.a.st()
            .update_state
            .detail
            .clone()
            .unwrap()
            .contains("off")
    );
    assert!(!c.home.path().join("desired-version").exists());
}

#[tokio::test]
async fn agent_never_updates_to_a_version_that_is_not_a_release() {
    let c = agent_with(|_, _| {
        Reply::Json(hello_json(&hello_with(|h| {
            h.update = Some(VersionRef {
                version: "1.3.0-dev; rm -rf /".into(),
            });
            h.idle = w1giv_station::agent::IdleAnswer {
                idle: true,
                reason: "radio off".into(),
            };
        })))
    })
    .await;
    c.a.hello_step().await.unwrap();
    assert_eq!(c.a.st().update_state.state, "current");
    assert!(!c.home.path().join("desired-version").exists());
}

fn test_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

#[tokio::test]
async fn agent_a_windows_installer_is_run_only_from_sha256sums_signed_by_the_release_key_with_a_matching_checksum()
 {
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    // a throwaway key stands in for the release key; the real private key never leaves the Actions secret and the vault
    let key = test_key(7);
    c.a.st().release_key = public_key_pem(&key.verifying_key().to_bytes());
    let signed = |text: &str| STANDARD.encode(key.sign(text.as_bytes()).to_bytes());
    const P: &str = "/gemivnet/W1GIV/releases/download/v1.3.0/";
    let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    files.lock().unwrap().insert(
        format!("{P}W1GIV-Station-Rust-Setup-1.3.0.exe"),
        b"not the real installer".to_vec(),
    );
    let f2 = files.clone();
    let host = fake_server(Arc::new(move |path, _| {
        match f2.lock().unwrap().get(path) {
            Some(b) => Reply::Status(200, b.clone()),
            None => Reply::Status(404, b"missing".to_vec()),
        }
    }))
    .await;
    let sums = |text: &str, sig: String| {
        files
            .lock()
            .unwrap()
            .insert(format!("{P}SHA256SUMS"), text.as_bytes().to_vec());
        files
            .lock()
            .unwrap()
            .insert(format!("{P}SHA256SUMS.sig"), sig.into_bytes());
    };
    let err = |r: anyhow::Result<std::path::PathBuf>| r.unwrap_err().to_string();

    let t = format!("{}  W1GIV-Station-Rust-Setup-1.3.0.exe\n", "0".repeat(64));
    sums(&t, signed(&t));
    assert!(
        err(c.a.update_windows("1.3.0", &host.url()).await).contains("does not match its checksum")
    );
    // a release with only the TypeScript installer: the Rust app takes nothing from it
    let ts = format!("{}  W1GIV-Station-Setup-1.3.0.exe\n", "0".repeat(64));
    sums(&ts, signed(&ts));
    assert!(err(c.a.update_windows("1.3.0", &host.url()).await).contains("does not list"));
    sums("abc  other.exe\n", signed("abc  other.exe\n"));
    assert!(err(c.a.update_windows("1.3.0", &host.url()).await).contains("does not list"));
    // the right checksum, but the file was changed after signing, or signed by another key, or not signed at all
    let real: String = Sha256::digest(b"not the real installer")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let good = format!("{real}  W1GIV-Station-Rust-Setup-1.3.0.exe\n");
    sums(
        &good,
        signed(&format!(
            "{}  W1GIV-Station-Rust-Setup-1.3.0.exe\n",
            "1".repeat(64)
        )),
    );
    assert!(
        err(c.a.update_windows("1.3.0", &host.url()).await)
            .contains("not signed by the W1GIV release key")
    );
    sums(
        &good,
        STANDARD.encode(test_key(9).sign(good.as_bytes()).to_bytes()),
    );
    assert!(err(c.a.update_windows("1.3.0", &host.url()).await).contains("not signed"));
    files.lock().unwrap().remove(&format!("{P}SHA256SUMS.sig"));
    assert!(err(c.a.update_windows("1.3.0", &host.url()).await).contains("not signed"));
}

#[test]
fn release_key_the_pinned_key_is_a_valid_ed25519_public_key() {
    assert!(parse_public_key(RELEASE_PUBLIC_KEY).is_some());
    assert!(!release_signed(b"x", "AAAA", RELEASE_PUBLIC_KEY));
    // a key made here round-trips through the PEM form
    let k = test_key(3);
    let pem = public_key_pem(&k.verifying_key().to_bytes());
    assert!(release_signed(
        b"data",
        &STANDARD.encode(k.sign(b"data").to_bytes()),
        &pem
    ));
    assert!(!release_signed(
        b"other",
        &STANDARD.encode(k.sign(b"data").to_bytes()),
        &pem
    ));
}

#[tokio::test]
async fn pair_a_folder_it_cannot_write_stops_it_before_the_code_is_used_the_name_comes_from_w1giv_station_name()
 {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a-file"), "").unwrap();
    let called = Arc::new(Mutex::new(0));
    let c2 = called.clone();
    let srv = fake_server(Arc::new(move |_, _| {
        *c2.lock().unwrap() += 1;
        Reply::Json(json!({ "id": 1, "token": "t", "name": "x" }))
    }))
    .await;
    let r = pair(
        &format!("{}/", srv.url()),
        "ABCD-EFGH",
        &dir.path().join("a-file").join("home"),
        "1.0.0",
        "shack",
    )
    .await;
    assert!(r.is_err());
    assert_eq!(*called.lock().unwrap(), 0, "the server never saw the code");
    assert_eq!(
        station_name_with(None, Some("shack-pi"), "host"),
        "shack-pi"
    );
    assert_eq!(
        station_name_with(Some("  "), Some("shack-pi"), "host"),
        "shack-pi"
    );
    assert_eq!(
        station_name_with(Some("Attic"), Some("shack-pi"), "host"),
        "Attic",
        "--name wins"
    );
    assert_eq!(station_name_with(None, None, "host"), "host");
}

#[tokio::test]
async fn pair_stores_the_server_and_the_token() {
    let home = tempfile::tempdir().unwrap();
    let srv = fake_server(Arc::new(|_, _| {
        Reply::Json(json!({ "id": 7, "token": "secret-token", "name": "shack" }))
    }))
    .await;
    let url = format!("{}/", srv.url());
    let m = pair(&url, "ABCD-EFGH", home.path(), "1.0.0", "shack")
        .await
        .unwrap();
    let s = srv.seen();
    assert_eq!(s[0].path, "/api/station/pair");
    assert_eq!(s[0].body.as_ref().unwrap()["code"], "ABCD-EFGH");
    assert_eq!(m, format!("paired with {} as \"shack\"", srv.url()));
    let p = read_pairing(home.path()).unwrap();
    assert_eq!(p.token, "secret-token");
    assert_eq!(p.server, srv.url());
    std::fs::write(home.path().join("pairing.json"), "{\"server\":\"\"}").unwrap();
    assert!(read_pairing(home.path()).is_none());
}

// ── rigctld health ─────────────────────────────────────────────────────────────────────────────────────────────
#[tokio::test]
async fn rig_health_a_frequency_is_ok_an_error_answer_is_the_radio_no_listener_is_dead() {
    async fn serve(answer: &'static str) -> (u16, tokio::task::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut b = [0u8; 64];
                    let _ = c.read(&mut b).await;
                    let _ = c.write_all(answer.as_bytes()).await;
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                });
            }
        });
        (port, h)
    }
    let (ok, h1) = serve("14074000\n").await;
    assert_eq!(rig_health(ok).await, RigHealth::Ok);
    h1.abort();
    let (bad, h2) = serve("RPRT -5\n").await;
    assert_eq!(rig_health(bad).await, RigHealth::Radio);
    h2.abort();
    assert_eq!(rig_health(1).await, RigHealth::Dead);
}

// ── the CI-V bus through the agent ─────────────────────────────────────────────────────────────────────────────
#[tokio::test]
async fn agent_the_civ_bus_serves_each_radio_on_its_own_port_says_which_answer_and_lets_the_port_go_when_removed()
 {
    use w1giv_station::agent::{CivConfig, CivRadioConfig};
    let civ = CivConfig {
        port: "/dev/ttyUSB1".into(),
        baud: None,
        radios: vec![
            CivRadioConfig {
                model: "IC-R7100".into(),
                address: None,
                tcp: 0,
            },
            CivRadioConfig {
                model: "IC-735".into(),
                address: None,
                tcp: 0,
            },
        ],
    };
    let config = Arc::new(Mutex::new(StationConfig {
        civ: Some(civ),
        ..Default::default()
    }));
    let c2 = config.clone();
    let c = agent_with(move |_, _| {
        Reply::Json(hello_json(&hello_with(|h| {
            h.config = c2.lock().unwrap().clone()
        })))
    })
    .await;
    c.a.civ_step().await.unwrap();
    assert_eq!(
        c.a.st().jobs["civ"].state,
        "off",
        "nothing before the server has said what to run"
    );
    c.a.hello_step().await.unwrap();
    c.a.civ_step().await.unwrap();
    assert_eq!(c.a.st().civ_radios.len(), 2);
    assert_eq!(c.a.st().civ_radios[0].radio.state().answering, Some(true));
    assert_eq!(c.a.st().civ_radios[1].radio.state().answering, Some(false));
    assert_eq!(c.a.st().jobs["civ"].state, "warn");
    assert_eq!(
        c.a.st().jobs["civ"].detail.as_deref(),
        Some("1 of 2 answering on /dev/ttyUSB1; IC-735: radio 04h: no answer")
    );
    let r = c.a.report(false).await;
    let radios: Vec<(String, String, bool)> = r["civ"]["radios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["model"].as_str().unwrap().into(),
                x["address"].as_str().unwrap().into(),
                x["answering"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        radios,
        vec![
            ("IC-R7100".into(), "34".into(), true),
            ("IC-735".into(), "04".into(), false)
        ]
    );
    // nothing asked again within a minute
    let n = c.p.calls_where(|x| x.starts_with("serial ")).len();
    c.a.civ_step().await.unwrap();
    assert_eq!(c.p.calls_where(|x| x.starts_with("serial ")).len(), n);
    *config.lock().unwrap() = StationConfig::default();
    c.a.hello_step().await.unwrap();
    c.a.civ_step().await.unwrap();
    assert_eq!(c.a.st().jobs["civ"].state, "off");
    assert!(
        c.p.calls()
            .contains(&"serialClose /dev/ttyUSB1".to_string())
    );
    assert_eq!(c.a.st().civ_radios.len(), 0);
}

// ── SSTV ───────────────────────────────────────────────────────────────────────────────────────────────────────
fn sstv_wav(samples: usize) -> Vec<u8> {
    let mut b = vec![0u8; 44 + samples * 2];
    b[0..4].copy_from_slice(b"RIFF");
    b[4..8].copy_from_slice(&(36 + samples as u32 * 2).to_le_bytes());
    b[8..16].copy_from_slice(b"WAVEfmt ");
    b[16..20].copy_from_slice(&16u32.to_le_bytes());
    b[20..22].copy_from_slice(&1u16.to_le_bytes());
    b[22..24].copy_from_slice(&1u16.to_le_bytes());
    b[24..28].copy_from_slice(&12000u32.to_le_bytes());
    b[28..32].copy_from_slice(&24000u32.to_le_bytes());
    b[32..34].copy_from_slice(&2u16.to_le_bytes());
    b[34..36].copy_from_slice(&16u16.to_le_bytes());
    b[36..40].copy_from_slice(b"data");
    b[40..44].copy_from_slice(&(samples as u32 * 2).to_le_bytes());
    for i in 0..samples {
        b[44 + i * 2..46 + i * 2].copy_from_slice(&20000i16.to_le_bytes());
    }
    b
}

#[tokio::test]
async fn agent_sstv_listening_starts_the_capture_without_the_noise_job_and_posts_the_audio_at_12_khz()
 {
    let listen = Arc::new(AtomicBool::new(true));
    let audio: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
    let (l2, a2) = (listen.clone(), audio.clone());
    let mut h = hello();
    h.config.jobs = Some(JobsConfig {
        noise: Some(false),
        ..Default::default()
    });
    let c = agent_with(with_hello(h, move |path, body| match path {
        "/api/sstv/agent" => Reply::Json(json!({ "listen": l2.load(Ordering::SeqCst) })),
        "/api/sstv/agent/audio" => {
            a2.lock().unwrap().push(body.cloned().unwrap());
            Reply::Json(json!({ "took": 1 }))
        }
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.noise_step().await.unwrap();
    assert!(
        !c.p.calls().contains(&"noiseStart".to_string()),
        "nothing to capture for yet"
    );
    c.a.sstv_step().await.unwrap();
    assert!(c.a.st().sstv_listen);
    c.a.noise_step().await.unwrap();
    assert!(
        c.p.calls().contains(&"noiseStart".to_string()),
        "the capture runs for SSTV"
    );
    *c.p.pcm.lock().unwrap() = vec![1, 0, 2, 0];
    c.a.sstv_step().await.unwrap();
    assert_eq!(
        *audio.lock().unwrap(),
        vec![json!({ "rate": 12000, "pcm": STANDARD.encode([1u8, 0, 2, 0]) })]
    );
    listen.store(false, Ordering::SeqCst);
    c.a.sstv_step().await.unwrap();
    c.a.noise_step().await.unwrap();
    assert!(
        c.p.calls().contains(&"noiseStop".to_string()),
        "and stops when SSTV no longer listens"
    );
}

fn rig_hello(port: u16) -> HelloAnswer {
    hello_with(|h| h.config.radio.as_mut().unwrap().rigctld_port = Some(port))
}

#[tokio::test]
async fn agent_an_unkey_is_not_believed_out_of_rigctlds_memory() {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    assert!(c.a.ptt(false).await);
    rig.ptt.store(1, Ordering::SeqCst);
    rig.deaf.store(true, Ordering::SeqCst);
    assert!(!c.a.ptt(false).await);
}

#[tokio::test]
async fn agent_an_sstv_picture_keys_the_radio_plays_at_wsjtxs_level_unkeys_at_the_end_and_reports_it_once()
 {
    let rig = fake_rigctld().await;
    let reports: Arc<Mutex<Vec<Option<Value>>>> = Arc::new(Mutex::new(vec![]));
    let job = Arc::new(Mutex::new(Some(json!({ "id": 5, "seconds": 2 }))));
    let (r2, j2) = (reports.clone(), job.clone());
    let c = agent_with(with_hello(
        rig_hello(rig.port),
        move |path, body| match path {
            "/api/sstv/agent" => {
                r2.lock()
                    .unwrap()
                    .push(body.and_then(|b| b.get("playing")).cloned());
                let j = j2.lock().unwrap().take();
                Reply::Json(match j {
                    Some(j) => json!({ "listen": false, "job": j }),
                    None => json!({ "listen": false }),
                })
            }
            "/api/sstv/agent/wav/5" => Reply::Bytes(sstv_wav(100)),
            _ => Reply::Json(json!({})),
        },
    ))
    .await;
    // WSJT-X's Pwr slider at -6.0 dB
    let ini = c.home.path().join("WSJT-X.ini");
    std::fs::write(&ini, "[Common]\nOutAttenuation=60\n").unwrap();
    *c.p.ini.lock().unwrap() = ini;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1, "keyed");
    assert_eq!(
        c.p.calls_where(|x| x.starts_with("play ")),
        vec!["play radio-out"]
    );
    let played = c.p.played.lock().unwrap().clone().unwrap();
    assert_eq!(
        i16::from_le_bytes([played[44], played[45]]) as f64,
        (20000.0 * 10f64.powf(-6.0 / 20.0)).round(),
        "the samples are scaled to WSJT-X's level"
    );
    c.a.sstv_step().await.unwrap();
    assert_eq!(
        rig.ptt.load(Ordering::SeqCst),
        1,
        "still keyed while it plays"
    );
    c.p.playing.store(false, Ordering::SeqCst);
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0, "unkeyed when it ends");
    c.a.sstv_step().await.unwrap();
    let r = reports.lock().unwrap().clone();
    assert_eq!(
        r[..5].to_vec(),
        vec![
            None,
            // asked once more just before keying, then the normal poll
            Some(json!({ "id": 5, "state": "playing" })),
            Some(json!({ "id": 5, "state": "playing" })),
            Some(json!({ "id": 5, "state": "done" })),
            None
        ]
    );
}

#[tokio::test]
async fn agent_an_sstv_picture_stops_on_a_cancel_from_the_server_and_after_10_s_without_it() {
    let rig = fake_rigctld().await;
    let answer: Arc<Mutex<Result<Value, ()>>> = Arc::new(Mutex::new(Ok(
        json!({ "listen": false, "job": { "id": 7, "seconds": 60 } }),
    )));
    let a2 = answer.clone();
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| {
        if path == "/api/sstv/agent" {
            return match &*a2.lock().unwrap() {
                Ok(v) => Reply::Json(v.clone()),
                Err(()) => Reply::Err(502, "down".into()),
            };
        }
        if path.starts_with("/api/sstv/agent/wav/") {
            return Reply::Bytes(sstv_wav(100));
        }
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    *answer.lock().unwrap() = Ok(json!({ "listen": false, "cancel": 7 }));
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0, "cancel unkeys");
    assert!(c.p.calls().contains(&"playStop".to_string()));
    // a new picture, then the server goes away
    *answer.lock().unwrap() = Ok(json!({ "listen": false, "job": { "id": 8, "seconds": 60 } }));
    c.a.sstv_step().await.unwrap();
    c.a.sstv_step().await.unwrap();
    assert_eq!(c.a.st().sstv.as_ref().map(|s| s.id), Some(8));
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    *answer.lock().unwrap() = Err(());
    c.tick(5000);
    c.a.sstv_step().await.unwrap();
    assert_eq!(
        rig.ptt.load(Ordering::SeqCst),
        1,
        "a few seconds without the server are not enough"
    );
    c.tick(6000);
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0, "over 10 s: unkeyed");
    assert_eq!(
        c.a.st().sstv.as_ref().map(|s| s.state),
        Some(SstvState::Stopped)
    );
}

#[tokio::test]
async fn agent_an_sstv_picture_unkeys_when_the_app_stops_and_when_it_runs_past_its_length() {
    let rig = fake_rigctld().await;
    let jobs = Arc::new(Mutex::new(2));
    let c = agent_with(with_hello(
        rig_hello(rig.port),
        move |path, body| match path {
            // the server hands out the picture twice (the second after the first was stopped), then nothing
            "/api/sstv/agent" => {
                let mut n = jobs.lock().unwrap();
                if *n > 0 && body.and_then(|b| b.get("playing")).is_none() {
                    *n -= 1;
                    Reply::Json(json!({ "listen": false, "job": { "id": 11, "seconds": 3 } }))
                } else {
                    Reply::Json(json!({ "listen": false }))
                }
            }
            "/api/sstv/agent/wav/11" => Reply::Bytes(sstv_wav(100)),
            _ => Reply::Json(json!({})),
        },
    ))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    // the app is stopping: never leave the radio keyed
    c.a.sstv_abort().await;
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
    assert_eq!(
        c.a.st().sstv.as_ref().map(|s| s.state),
        Some(SstvState::Stopped)
    );
    // a picture that plays on past its length plus 10 s
    c.a.st().sstv = None;
    c.a.st().sstv_stopping = false;
    c.a.sstv_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    c.tick(14_000);
    c.a.sstv_step().await.unwrap();
    assert_eq!(
        rig.ptt.load(Ordering::SeqCst),
        0,
        "unkeyed past its length plus 10 s"
    );
}

#[tokio::test]
async fn agent_an_sstv_picture_is_not_sent_when_the_radio_cannot_be_keyed() {
    let c = agent_with(with_hello(hello(), |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 12, "seconds": 3 } }))
        }
        "/api/sstv/agent/wav/12" => Reply::Bytes(sstv_wav(100)),
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    // no rigctld listens: the radio cannot be keyed, so nothing is played
    c.a.sstv_step().await.unwrap();
    let s = c.a.st().sstv.clone().unwrap();
    assert_eq!(s.state, SstvState::Error);
    assert_eq!(
        s.error.as_deref(),
        Some("the radio did not key (rigctld); the radio did not confirm it went back to receive")
    );
    assert!(c.p.calls_where(|x| x.starts_with("play ")).is_empty());
}

#[test]
fn ini_a_leading_byte_order_mark_does_not_hide_the_first_section_header() {
    // JS trim() strips U+FEFF: without it a second [Configuration] section would be added
    let text = "\u{feff}[Configuration]\r\nMyCall=N0CALL\r\n";
    let (out, changed) = edit_ini(
        text,
        &vec![("Configuration".to_string(), kv(&[("MyCall", "K1ABC")]))],
    );
    assert_eq!(changed, vec!["Configuration/MyCall"]);
    assert_eq!(out.matches("[Configuration]").count(), 1);
    assert!(out.contains("MyCall=K1ABC"));
    assert_eq!(
        ini_value(text, "Configuration", "MyCall").as_deref(),
        Some("N0CALL")
    );
}

#[tokio::test]
async fn agent_an_unreadable_wsjtx_ini_is_never_written_over_and_a_non_utf8_byte_keeps_every_other_line()
 {
    let c = agent_with(with_hello(hello_with(|_| {}), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    // a path that exists but cannot be read as a file: not "missing", so not empty
    let dir = c.home.path().join("WSJT-X.ini");
    std::fs::create_dir(&dir).unwrap();
    *c.p.ini.lock().unwrap() = dir.clone();
    assert!(c.a.wsjtx_settings_edit().is_err());
    assert!(c.a.apply_wsjtx_settings().await.is_err());
    assert!(dir.is_dir(), "left alone");
    assert_eq!(c.a.wsjtx_gain(), 1.0);
    // missing: empty
    let missing = c.home.path().join("none.ini");
    *c.p.ini.lock().unwrap() = missing;
    assert!(c.a.wsjtx_settings_edit().unwrap().1.is_empty());
    // a byte that is not UTF-8 in a comment keeps every other line
    let odd = c.home.path().join("odd.ini");
    let mut bytes = b"[Common]\nOutAttenuation=60\nNote=caf".to_vec();
    bytes.push(0xE9);
    bytes.extend_from_slice(b"\nKeep=yes\n");
    std::fs::write(&odd, &bytes).unwrap();
    *c.p.ini.lock().unwrap() = odd;
    let (_, text, next, _) = c.a.wsjtx_settings_edit().unwrap();
    assert!(
        text.contains("Keep=yes")
            && next.contains("Keep=yes")
            && next.contains("OutAttenuation=60")
    );
    assert!((c.a.wsjtx_gain() - 10f64.powf(-0.3)).abs() < 1e-9);
}

#[tokio::test]
async fn agent_an_sstv_picture_still_being_fetched_when_the_app_stops_never_keys_the_radio() {
    let rig = fake_rigctld().await;
    let agent: Arc<Mutex<Option<Arc<w1giv_station::agent::Agent>>>> = Arc::new(Mutex::new(None));
    let a2 = agent.clone();
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 9, "seconds": 60 } }))
        }
        // the stop signal arrives while the WAV is on its way
        "/api/sstv/agent/wav/9" => {
            let a = a2.lock().unwrap().clone().unwrap();
            tokio::spawn(async move { a.sstv_abort().await });
            Reply::Bytes(sstv_wav(100))
        }
        _ => Reply::Json(json!({})),
    }))
    .await;
    *agent.lock().unwrap() = Some(c.a.clone());
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    assert!(
        !rig.log.lock().unwrap().iter().any(|l| l == "T 1"),
        "never keyed"
    );
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
    assert!(
        !c.p.calls().iter().any(|x| x.starts_with("play ")),
        "nothing played"
    );
}

/// A picture whose job is taken, with the site answering `last` to what the app asks after it has the file. Gives the
/// case, the radio and every SSTV poll.
async fn asked_before_keying(
    last: impl Fn() -> Reply + Send + Sync + 'static,
) -> (common::Ctx, common::FakeRigctld, Arc<Mutex<Vec<Value>>>) {
    let rig = fake_rigctld().await;
    let polls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
    let fetched = Arc::new(AtomicBool::new(false));
    let (p2, f2) = (polls.clone(), fetched.clone());
    let c = agent_with(with_hello(
        rig_hello(rig.port),
        move |path, body| match path {
            "/api/sstv/agent" => {
                p2.lock().unwrap().push(body.cloned().unwrap());
                if f2.swap(false, Ordering::SeqCst) {
                    last()
                } else if p2.lock().unwrap().len() == 1 {
                    Reply::Json(json!({ "listen": true, "job": { "id": 9, "seconds": 60 } }))
                } else {
                    Reply::Json(json!({ "listen": false }))
                }
            }
            "/api/sstv/agent/wav/9" => {
                fetched.store(true, Ordering::SeqCst);
                Reply::Bytes(sstv_wav(100))
            }
            _ => Reply::Json(json!({})),
        },
    ))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    // listening for pictures, as after a poll that asked for it
    c.a.st().sstv_listen = true;
    c.a.st().noise_started = true;
    c.a.sstv_step().await.unwrap();
    (c, rig, polls)
}

fn never_keyed(c: &common::Ctx, rig: &common::FakeRigctld) {
    assert!(
        !rig.log.lock().unwrap().iter().any(|l| l == "T 1"),
        "never keyed"
    );
    assert!(
        !c.p.calls().iter().any(|x| x.starts_with("play ")),
        "nothing played"
    );
}

#[tokio::test]
async fn agent_a_stop_pressed_while_the_picture_was_fetched_keys_nothing() {
    let (c, rig, polls) =
        asked_before_keying(|| Reply::Json(json!({ "listen": false, "cancel": 9 }))).await;
    never_keyed(&c, &rig);
    c.a.sstv_step().await.unwrap();
    assert_eq!(
        polls.lock().unwrap().last().unwrap()["playing"],
        json!({ "id": 9, "state": "stopped", "error": "stopped from the site" })
    );
}

#[tokio::test]
async fn agent_without_the_servers_word_just_before_keying_nothing_keys() {
    let (c, rig, polls) = asked_before_keying(|| Reply::Err(502, "down".into())).await;
    never_keyed(&c, &rig);
    c.a.sstv_step().await.unwrap();
    let said = polls.lock().unwrap().last().unwrap()["playing"].clone();
    assert_eq!((&said["id"], &said["state"]), (&json!(9), &json!("error")));
    let why = said["error"].as_str().unwrap();
    assert!(
        why.starts_with("the server did not say it may still go out"),
        "{why}"
    );
}

#[tokio::test]
async fn agent_the_question_before_keying_says_what_a_normal_poll_says() {
    let (_c, _rig, polls) = asked_before_keying(|| Reply::Json(json!({ "listen": false }))).await;
    let all = polls.lock().unwrap().clone();
    let (first, ask) = (&all[0], &all[1]);
    for k in ["listening", "canPlay", "device"] {
        assert_eq!(ask[k], first[k], "{k}");
    }
    assert_eq!(
        (&ask["listening"], &ask["canPlay"]),
        (&json!(true), &json!(true))
    );
}

#[tokio::test]
async fn agent_a_rigctld_with_an_unreadable_command_line_counts_as_running_but_is_never_killed() {
    let c = agent_with(with_hello(hello_with(|_| {}), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    *c.p.rigctld_procs.lock().unwrap() = vec![Proc {
        pid: 777,
        cmd: String::new(),
    }];
    assert!(
        c.a.rigctld_running().await,
        "it may hold the port: no second one is started"
    );
    assert!(c.a.rigctld_pids().await.is_empty(), "not shown to be ours");
    c.a.stop_rigctld().await;
    assert!(
        !c.p.calls().iter().any(|x| x.starts_with("kill ")),
        "never killed"
    );
    // one that is readable and ours is stopped
    *c.p.rigctld_procs.lock().unwrap() = vec![Proc {
        pid: 778,
        cmd: format!("rigctld -m 1 -t {}", c.a.rig_port()),
    }];
    assert_eq!(c.a.rigctld_pids().await, vec![778]);
    c.a.stop_rigctld().await;
    assert!(c.p.calls().contains(&"kill 778".to_string()));
}

#[test]
fn ini_trim_matches_js_white_space_not_next_line() {
    // JS trim(): U+FEFF and the exotic spaces count, U+0085 does not
    assert_eq!(js_trim("\u{feff}\u{a0}\u{2003}[A]\u{3000}\u{2028}"), "[A]");
    assert_eq!(js_trim("[A]\u{85}"), "[A]\u{85}");
    let (out, _) = edit_ini(
        "[Configuration]\u{85}\n",
        &vec![("Configuration".to_string(), kv(&[("MyCall", "K1ABC")]))],
    );
    assert_eq!(
        out.matches("[Configuration]").count(),
        2,
        "not the same header: U+0085 is not trimmed"
    );
}

#[tokio::test]
async fn agent_an_abort_while_a_picture_is_inside_its_t_1_ends_with_t_0() {
    let rig = fake_rigctld().await;
    rig.delay_t1_ms.store(400, Ordering::SeqCst);
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 12, "seconds": 60 } }))
        }
        "/api/sstv/agent/wav/12" => Reply::Bytes(sstv_wav(100)),
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    let a2 = c.a.clone();
    let step = tokio::spawn(async move { a2.sstv_step().await });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(c.a.st().sstv_starting, "inside the start");
    c.a.sstv_abort().await;
    let _ = step.await;
    let last = rig
        .log
        .lock()
        .unwrap()
        .iter()
        .rfind(|l| l.starts_with("T "))
        .cloned();
    assert_eq!(last.as_deref(), Some("T 0"));
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
    assert!(
        !c.p.calls().iter().any(|x| x.starts_with("play ")),
        "nothing played"
    );
}

#[test]
fn lock_a_poisoned_mutex_still_opens() {
    use w1giv_station::LockExt;
    let m = Arc::new(Mutex::new(5));
    let m2 = m.clone();
    let _ = std::thread::spawn(move || {
        let _g = m2.lock().unwrap();
        panic!("poison");
    })
    .join();
    assert!(m.is_poisoned());
    assert_eq!(*m.locked(), 5);
}

#[tokio::test]
async fn agent_a_t_1_with_no_answer_is_not_sent_again() {
    let rig = fake_rigctld().await;
    rig.drop_keys.store(1, Ordering::SeqCst);
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    assert!(!c.a.ptt(true).await, "the radio never keyed");
    let sent = rig
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| *l == "T 1")
        .count();
    assert_eq!(sent, 1);
}

#[tokio::test]
async fn agent_a_radio_that_keys_late_after_a_t_1_with_no_answer_is_unkeyed_and_reported_not_sure()
{
    let rig = fake_rigctld().await;
    rig.drop_keys.store(1, Ordering::SeqCst);
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 12, "seconds": 60 } }))
        }
        "/api/sstv/agent/wav/12" => Reply::Bytes(sstv_wav(100)),
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    let a2 = c.a.clone();
    let step = tokio::spawn(async move { a2.sstv_step().await });
    let log = rig.log.clone();
    let count = |what: &str| log.lock().unwrap().iter().filter(|l| *l == what).count();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    // the three readings are over: the watch is on
    while count("t") < 3 {
        assert!(std::time::Instant::now() < end, "never read");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let before = count("T 0");
    rig.ptt.store(1, Ordering::SeqCst);
    while count("T 0") == before {
        assert!(std::time::Instant::now() < end, "not unkeyed");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let _ = step.await;
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
    let error =
        c.a.st()
            .sstv
            .as_ref()
            .and_then(|s| s.error.clone())
            .unwrap_or_default();
    assert!(error.contains("not sure"), "{error}");
}

// a rigctld that swallows 'T 1' and 't' (the radio may be keyed all the same) but takes 'T 0'
#[tokio::test]
async fn agent_an_unanswered_key_command_is_unkeyed_before_the_watch_and_a_stop_ends_the_watch() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l2 = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let log = l2.clone();
            tokio::spawn(async move {
                let mut b = [0u8; 256];
                loop {
                    let n = s.read(&mut b).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let t = String::from_utf8_lossy(&b[..n]).trim().to_string();
                    log.lock().unwrap().push(t.clone());
                    if t == "T 0" {
                        let _ = s.write_all(b"RPRT 0\n").await;
                    }
                }
            });
        }
    });
    let c = agent_with(with_hello(rig_hello(port), move |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 12, "seconds": 60 } }))
        }
        "/api/sstv/agent/wav/12" => Reply::Bytes(sstv_wav(100)),
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    let a2 = c.a.clone();
    let step = tokio::spawn(async move { a2.sstv_step().await });
    let count = |what: &str| log.lock().unwrap().iter().filter(|l| *l == what).count();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while count("T 0") == 0 {
        assert!(std::time::Instant::now() < end, "never unkeyed");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // the two readings before the unkey, none of the watch's yet
    let since_key = |what: &str| {
        let log = log.lock().unwrap();
        let at = log.iter().position(|l| l == "T 1").unwrap();
        log[at..].iter().filter(|l| *l == what).count()
    };
    let first: Vec<String> = log.lock().unwrap().clone();
    let at = first.iter().position(|l| l == "T 1").unwrap();
    assert_eq!(&first[at..at + 4], ["T 1", "t", "t", "T 0"]);
    c.a.st().sstv_stopping = true;
    let at = std::time::Instant::now();
    let _ = step.await;
    // left: at most the watch's reading under way and the three of the unkey before the report, not the rest of its 5 s
    assert!(since_key("t") <= 2 + 1 + 3, "{}", since_key("t"));
    assert!(at.elapsed() < std::time::Duration::from_millis(15_500));
}

#[tokio::test]
async fn agent_after_a_stop_keying_makes_no_new_try_so_no_t_1_reaches_the_radio_after_the_last_unkey()
 {
    let rig = fake_rigctld().await;
    // the radio does not answer the first two T 1s: without the stop, the next try would key it about 3 s later
    rig.drop_keys.store(2, Ordering::SeqCst);
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| match path {
        "/api/sstv/agent" => {
            Reply::Json(json!({ "listen": false, "job": { "id": 11, "seconds": 60 } }))
        }
        "/api/sstv/agent/wav/11" => Reply::Bytes(sstv_wav(100)),
        _ => Reply::Json(json!({})),
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    let a2 = c.a.clone();
    let step = tokio::spawn(async move { a2.sstv_step().await });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(c.a.st().sstv_starting);
    c.a.sstv_abort().await;
    let at = rig.log.lock().unwrap().len();
    let _ = step.await;
    tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
    let log = rig.log.lock().unwrap().clone();
    assert_eq!(
        log.iter().filter(|l| *l == "T 1").count(),
        1,
        "no second try at keying"
    );
    assert!(
        !log[at..].iter().any(|l| l == "T 1"),
        "nothing keyed after the stop finished"
    );
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
}

// ── parity with the TypeScript app ──────────────────────────────────────────────────────────────────────────────
#[tokio::test]
async fn agent_an_answer_before_keying_that_cannot_be_read_keys_nothing() {
    // what a proxy or a captive portal gives: 200 and not the server's answer
    for body in [&b"<html>sign in</html>"[..], b"", b"null", b"true"] {
        let body = body.to_vec();
        let (c, rig, _) = asked_before_keying(move || Reply::Status(200, body.clone())).await;
        never_keyed(&c, &rig);
        let sent = c.a.st().sstv.clone();
        assert_eq!(
            sent.map(|s| (s.state, s.error.clone().unwrap_or_default())),
            Some((
                w1giv_station::agent::SstvState::Error,
                "the server did not say it may still go out: its answer cannot be read".to_string()
            )),
        );
    }
}

#[tokio::test]
async fn agent_the_answer_before_keying_counts_for_the_control_link() {
    let rig = fake_rigctld().await;
    let clock: Arc<std::sync::OnceLock<Arc<std::sync::atomic::AtomicI64>>> = Default::default();
    let c2 = clock.clone();
    let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| match path {
        "/api/sstv/agent" => Reply::Json(json!({ "job": { "id": 9, "seconds": 60 } })),
        // a slow download: the last poll is 30 s old when the app asks again
        "/api/sstv/agent/wav/9" => {
            c2.get().unwrap().fetch_add(30_000, Ordering::SeqCst);
            Reply::Bytes(sstv_wav(100))
        }
        _ => Reply::Json(json!({})),
    }))
    .await;
    clock.set(c.clock.clone()).unwrap();
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    assert_eq!(c.a.st().last_server_ok, c.a.now());
}

#[tokio::test]
async fn agent_an_empty_udp_host_from_the_server_writes_no_udp_server() {
    for (host, want) in [
        (Some(""), None),
        (None, Some("UDPServer=127.0.0.1")),
        (Some("192.0.2.9"), Some("UDPServer=192.0.2.9")),
    ] {
        let h = hello_with(|h| {
            h.udp = Some(w1giv_station::agent::UdpInfo {
                host: host.map(str::to_string),
                port: Some(2237),
            })
        });
        let c = agent_with(with_hello(h, |_, _| Reply::Json(json!({})))).await;
        c.a.hello_step().await.unwrap();
        let (_, _, next, _) = c.a.wsjtx_settings_edit().unwrap();
        assert_eq!(
            next.lines().find(|l| l.starts_with("UDPServer=")),
            want,
            "{host:?}"
        );
    }
}

#[test]
fn a_serial_port_is_named_once() {
    use w1giv_station::platform::port_label;
    assert_eq!(
        port_label(Some("USB Serial Port (COM6)"), "COM6"),
        "USB Serial Port (COM6)"
    );
    assert_eq!(port_label(Some("CP210x"), "COM6"), "CP210x (COM6)");
    assert_eq!(port_label(None, "COM1"), "Serial Port (COM1)");
}

#[tokio::test]
async fn agent_a_picture_ended_while_the_server_was_asked_keeps_how_it_ended() {
    let agent: Arc<std::sync::OnceLock<Arc<w1giv_station::agent::Agent>>> = Default::default();
    let a2 = agent.clone();
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(
        rig_hello(rig.port),
        move |path, body| match path {
            "/api/sstv/agent" => match a2.get() {
                Some(a) if body.is_some_and(|b| b["playing"]["state"] == "playing") => {
                    // it ended (Halt, the app stopping) before the answer, and the site says cancel too
                    if let Some(s) = a.st().sstv.as_mut() {
                        s.state = w1giv_station::agent::SstvState::Stopped;
                        s.error = Some("the station app stopped".into());
                    }
                    Reply::Json(json!({ "cancel": 9 }))
                }
                _ => Reply::Json(json!({ "job": { "id": 9, "seconds": 60 } })),
            },
            "/api/sstv/agent/wav/9" => Reply::Bytes(sstv_wav(100)),
            _ => Reply::Json(json!({})),
        },
    ))
    .await;
    let _ = agent.set(c.a.clone());
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.sstv_step().await.unwrap();
    never_keyed(&c, &rig);
    assert_eq!(
        c.a.st().sstv.clone().unwrap().error.as_deref(),
        Some("the station app stopped")
    );
}

#[tokio::test]
async fn agent_a_wsjtx_path_set_on_the_site_is_looked_for_at_once() {
    let c = agent_with(with_hello(
        hello_with(|h| {
            h.config.wsjtx = Some(w1giv_station::agent::WsjtxConfig {
                path: Some("/opt/wsjtx/bin/wsjtx".into()),
                manage: None,
            })
        }),
        |_, _| Reply::Json(json!({})),
    ))
    .await;
    let want = vec![None, Some("/opt/wsjtx/bin/wsjtx".to_string())];
    c.a.hello_step().await.unwrap();
    assert_eq!(*c.p.wsjtx_hints.lock().unwrap(), want);
    c.a.hello_step().await.unwrap();
    assert_eq!(*c.p.wsjtx_hints.lock().unwrap(), want, "the same path once");
}

#[tokio::test]
async fn agent_a_failed_or_hung_look_for_wsjtx_never_holds_up_the_halt() {
    for broken in [1, 2] {
        let up = Arc::new(AtomicBool::new(true));
        let u2 = up.clone();
        let c = agent_with(move |_, _| {
            if u2.load(Ordering::SeqCst) {
                Reply::Json(hello_json(&hello()))
            } else {
                Reply::Err(502, "down".into())
            }
        })
        .await;
        c.a.hello_step().await.unwrap();
        c.a.st().wsjtx_exe = Some(WSJTX.into());
        c.p.procs_broken.store(broken, Ordering::SeqCst);
        up.store(false, Ordering::SeqCst);
        c.tick(61_000);
        tokio::time::timeout(std::time::Duration::from_secs(5), c.a.link_step())
            .await
            .expect("the Halt waited for the look")
            .unwrap();
        assert_eq!(c.p.calls(), vec!["haltTx"], "look {broken}");
    }
}

// a picture ended while rigctld could not unkey: the radio is left keyed
async fn left_keyed() -> (common::Ctx, common::FakeRigctld) {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    assert!(c.a.ptt(true).await);
    rig.stuck.store(true, Ordering::SeqCst);
    assert!(!c.a.ptt(false).await);
    rig.stuck.store(false, Ordering::SeqCst);
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    rig.log.lock().unwrap().clear();
    (c, rig)
}

#[tokio::test]
async fn agent_an_unkey_that_failed_is_sent_again_until_the_radio_reads_receive() {
    let (c, rig) = left_keyed().await;
    rig.stuck.store(true, Ordering::SeqCst);
    for _ in 0..4 {
        c.a.unkey_step().await.unwrap();
    }
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 1);
    rig.stuck.store(false, Ordering::SeqCst);
    c.a.unkey_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
    assert!(!rig.log.lock().unwrap().iter().any(|l| l == "T 1"));
    rig.log.lock().unwrap().clear();
    c.a.unkey_step().await.unwrap();
    assert!(rig.log.lock().unwrap().is_empty(), "done: nothing more");
}

#[tokio::test]
async fn agent_a_radio_that_may_be_keyed_is_unkeyed_when_rigctld_starts_and_when_the_radio_returns()
{
    let (c, rig) = left_keyed().await;
    c.a.st().rigctld_exe = Some("/nonexistent/rigctld".into());
    c.p.rigctld_procs.lock().unwrap().push(Proc {
        pid: 7,
        cmd: format!("rigctld -t {}", rig.port),
    });
    c.a.start_rigctld().await.unwrap();
    for _ in 0..200 {
        if rig.ptt.load(Ordering::SeqCst) == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0, "rigctld started");

    let (c, rig) = left_keyed().await;
    rig.healthy.store(true, Ordering::SeqCst);
    c.p.rigctld_procs.lock().unwrap().push(Proc {
        pid: 7,
        cmd: format!("rigctld -t {}", rig.port),
    });
    {
        let mut s = c.a.st();
        s.station_on = true;
        s.rig_wanted = true;
        s.radio_down = true;
    }
    c.a.rig_step().await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0, "the radio is back");
}

#[tokio::test]
async fn agent_a_picture_that_cannot_be_played_never_keys() {
    for no_speaker in [false, true] {
        let rig = fake_rigctld().await;
        let c = agent_with(with_hello(rig_hello(rig.port), move |path, _| {
            Reply::Bytes(if path == "/api/sstv/agent/wav/5" {
                let mut w = sstv_wav(100);
                if !no_speaker {
                    w[16] = 200; // a chunk length that runs past the samples
                }
                w
            } else {
                b"{}".to_vec()
            })
        }))
        .await;
        c.a.hello_step().await.unwrap();
        c.p.no_speaker.store(no_speaker, Ordering::SeqCst);
        c.a.sstv_start(&SstvJobInfo {
            id: 5,
            seconds: 2.0,
        })
        .await;
        assert!(
            !rig.log.lock().unwrap().iter().any(|l| l == "T 1"),
            "no_speaker {no_speaker}"
        );
        assert!(c.p.calls_where(|x| x.starts_with("play ")).is_empty());
    }
}

#[tokio::test]
async fn agent_a_restart_of_wsjtx_takes_ptt_off_after_closing_it() {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({}))
    }))
    .await;
    c.a.hello_step().await.unwrap();
    c.a.st().wsjtx_exe = Some(WSJTX.into());
    rig.ptt.store(1, Ordering::SeqCst); // a WSJT-X that was killed while it keyed
    c.a.restart_wsjtx("test", true).await.unwrap();
    assert_eq!(rig.ptt.load(Ordering::SeqCst), 0);
}

#[test]
fn the_nanovna_port_asks_for_the_read_buffer_host_ps1_asks_for() {
    let ps = include_str!("../../../../station/windows/host.ps1");
    assert!(ps.contains("$p.ReadBufferSize = 1048576"));
    let rs = include_str!("../src/platform/windows/serial.rs");
    assert!(rs.contains("SetupComm(HANDLE(p.as_raw_handle()), 1 << 20,"));
}

#[cfg(unix)]
#[tokio::test]
async fn agent_the_installer_is_started_as_a_step_the_watch_waits_out_unless_the_radio_may_transmit()
 {
    use sha2::{Digest, Sha256};
    let c = agent_with(|_, _| Reply::Json(hello_json(&hello()))).await;
    let key = test_key(9);
    c.a.st().release_key = public_key_pem(&key.verifying_key().to_bytes());
    let exe = b"not a program".to_vec();
    let sum: String = Sha256::digest(&exe)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sums = format!("{sum}  W1GIV-Station-Rust-Setup-1.3.0.exe\n");
    let sig = STANDARD.encode(key.sign(sums.as_bytes()).to_bytes());
    let host = fake_server(Arc::new(move |path, _| {
        let body = if path.ends_with(".sig") {
            sig.clone().into_bytes()
        } else if path.ends_with("SUMS") {
            sums.clone().into_bytes()
        } else {
            exe.clone()
        };
        Reply::Status(200, body)
    }))
    .await;
    // the watch's end of the pipe, written down
    let said = c.home.path().join("pipe");
    let mut cat = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("cat > '{}'", said.display()))
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    c.a.beat.attach(cat.stdin.take());
    let _ = c.a.update_windows("1.3.0", &host.url()).await;
    c.a.st().may_be_keyed = true;
    let _ = c.a.update_windows("1.3.0", &host.url()).await;
    c.a.beat.attach(None);
    cat.wait().unwrap();
    assert_eq!(std::fs::read_to_string(said).unwrap(), "L.");
}

// ── audio: the sound card that stops sending ─────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn audio_dead_restarts_the_sound_card_after_45_s_then_waits_and_stops_at_3_an_hour() {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({ "pollMs": 1000 }))
    }))
    .await;
    *c.p.card.lock().unwrap() = Some(String::new());
    c.p.present.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.noise_step().await.unwrap(); // starts listening
    c.a.noise_step().await.unwrap(); // the clock starts
    let n = |c: &Ctx| {
        c.p.calls()
            .iter()
            .filter(|x| *x == "restartSoundCard")
            .count()
    };
    c.tick(30_000);
    c.a.noise_step().await.unwrap();
    assert_eq!(n(&c), 0, "not before 45 s");
    c.tick(16_000);
    c.a.noise_step().await.unwrap();
    assert_eq!(n(&c), 1);
    let calls = c.p.calls();
    let at = |w: &str| calls.iter().position(|x| x == w).unwrap();
    assert!(
        at("noiseStop") < at("restartSoundCard"),
        "the capture let go of it first"
    );
    assert!(
        rig.log.lock().unwrap().iter().any(|l| l == "T 0"),
        "the radio was told to receive first"
    );
    assert_eq!(
        c.a.st().jobs["audio"].state,
        "restarted",
        "ok only once audio comes again"
    );
    assert!(!c.a.st().recovering);
    c.p.audio.store(true, Ordering::SeqCst);
    c.a.noise_step().await.unwrap(); // listens again
    c.a.noise_step().await.unwrap();
    let j = c.a.st().jobs["audio"].clone();
    assert_eq!(j.state, "ok");
    assert!(j.detail.unwrap().contains("receive audio back"));
    c.p.audio.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        c.tick(60_000);
        c.a.noise_step().await.unwrap();
    }
    assert_eq!(n(&c), 1, "not again within 10 min");
    for want in [2, 3, 3] {
        c.tick(11 * 60_000);
        c.a.noise_step().await.unwrap();
        c.a.noise_step().await.unwrap();
        c.tick(46_000);
        c.a.noise_step().await.unwrap();
        assert_eq!(n(&c), want);
    }
    let j = c.a.st().jobs["audio"].clone();
    assert_eq!(j.state, "error");
    assert!(j.detail.unwrap().contains("turn the radio off and on"));
}

#[tokio::test]
async fn audio_dead_never_restarts_with_the_radio_keyed_or_while_keying() {
    let rig = fake_rigctld().await;
    rig.stuck.store(true, Ordering::SeqCst);
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({ "pollMs": 1000 }))
    }))
    .await;
    *c.p.card.lock().unwrap() = Some(String::new());
    c.p.present.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    c.a.noise_step().await.unwrap();
    c.a.noise_step().await.unwrap();
    c.a.st().keying = true;
    c.tick(50_000);
    c.a.noise_step().await.unwrap();
    c.a.st().keying = false;
    assert!(!c.p.calls().iter().any(|x| x == "restartSoundCard"));
    rig.ptt.store(1, Ordering::SeqCst);
    c.a.noise_step().await.unwrap();
    assert!(
        !c.p.calls().iter().any(|x| x == "restartSoundCard"),
        "keyed: left alone"
    );
    let j = c.a.st().jobs["audio"].clone();
    assert_eq!(j.state, "error");
    assert!(
        j.detail
            .unwrap()
            .contains("did not confirm it is on receive")
    );
}

#[tokio::test]
async fn audio_dead_keys_nothing_while_the_card_restarts_and_leaves_wsjtx_alone_where_it_cannot() {
    let rig = fake_rigctld().await;
    let c = agent_with(with_hello(rig_hello(rig.port), |_, _| {
        Reply::Json(json!({ "pollMs": 1000 }))
    }))
    .await;
    c.p.present.store(true, Ordering::SeqCst);
    c.a.hello_step().await.unwrap();
    c.a.st().station_on = true;
    // a computer that cannot restart a sound card (Linux): nothing is closed or unkeyed for it
    c.a.noise_step().await.unwrap();
    c.a.noise_step().await.unwrap();
    let before = c.p.calls().len();
    c.tick(50_000);
    c.a.noise_step().await.unwrap();
    assert!(
        !c.p.calls()[before..]
            .iter()
            .any(|x| x == "noiseStop" || x.starts_with("close")),
        "{:?}",
        &c.p.calls()[before..]
    );
    assert!(!c.a.st().jobs.contains_key("audio"));
    // while a restart runs, nothing this app does keys the radio (an SSTV picture that comes in then fails)
    c.a.st().recovering = true;
    assert!(!c.a.ptt(true).await);
    assert!(!rig.log.lock().unwrap().iter().any(|l| l == "T 1"));
    c.a.st().recovering = false;
}

#[test]
fn audio_the_restart_tasks_answer_is_read_not_taken_for_granted() {
    use w1giv_station::platform::card_result as r;
    assert_eq!(r("result 0\r\n"), "");
    assert!(r("missing").contains("not set up"));
    assert!(r("timeout").contains("90 s"));
    assert!(r("notstarted 1").contains("did not start (schtasks ended with 1)"));
    assert!(r("result 3010").contains("3010"));
    assert!(
        r("result -2147024891")
            .contains("pnputil ended with -2147024891: if the radio is on another USB port")
    );
    assert!(r("").contains("could not be checked: no answer"));
    assert!(
        r("Get-ScheduledTask : Access is denied\n  at line 3")
            .contains("could not be checked: Get-ScheduledTask : Access is denied at line 3")
    );
    assert!(r("result 1; Remove-Item").contains("could not be checked"));
    assert!(r("result ").contains("could not be checked"));
    assert!(r("result -").contains("could not be checked"));
}
