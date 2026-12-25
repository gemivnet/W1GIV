//! The station app's CI-V bus (src/civ.rs) on a simulated bus: no radio, no serial port. The fake behaves like a
//! CT-17's one wire: every frame written comes back as an echo, then the radio whose address it names answers (FB, FA
//! or data). Radios with invented state; nothing here is anyone's real setup. Ported from test/civ.test.ts.
use anyhow::anyhow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use w1giv_station::civ::*;

struct FakeRadio {
    address: u8,
    freq_bytes: usize,
    smeter: Option<u64>,
    max_mem: u64,
    vfo_cmd: Vec<u8>,
    freq: u64,
    mode: u8,
    mem: Option<u64>,
    memories: HashMap<u64, (u64, u8)>,
    seen: Vec<Vec<u8>>,
}

impl FakeRadio {
    fn new(address: u8) -> FakeRadio {
        FakeRadio {
            address,
            freq_bytes: 5,
            smeter: None,
            max_mem: 99,
            vfo_cmd: vec![0x07],
            freq: 145_000_000,
            mode: 0x05,
            mem: None,
            memories: HashMap::new(),
            seen: vec![],
        }
    }
    fn answer(&mut self, body: &[u8]) -> Vec<u8> {
        self.seen.push(body.to_vec());
        let (c, d) = (body[0], &body[1..]);
        match c {
            0x03 if d.is_empty() => {
                [vec![0x03], to_bcd_le(self.freq, self.freq_bytes).unwrap()].concat()
            }
            0x05 => {
                self.freq = from_bcd_le(d).unwrap();
                vec![0xfb]
            }
            0x04 if d.is_empty() => vec![0x04, self.mode, 0x01],
            0x06 => {
                self.mode = d[0];
                vec![0xfb]
            }
            0x07 => vec![if body == self.vfo_cmd.as_slice() {
                0xfb
            } else {
                0xfa
            }],
            0x08 => {
                let ch = from_bcd_be(d).unwrap();
                if ch > self.max_mem {
                    return vec![0xfa];
                }
                self.mem = Some(ch);
                vec![0xfb]
            }
            0x09 => {
                self.memories
                    .insert(self.mem.unwrap(), (self.freq, self.mode));
                vec![0xfb]
            }
            0x0a => match self.memories.get(&self.mem.unwrap()) {
                None => vec![0xfa],
                Some(&(f, m)) => {
                    self.freq = f;
                    self.mode = m;
                    vec![0xfb]
                }
            },
            0x15 if d.len() == 1 && d[0] == 0x02 && self.smeter.is_some() => [
                vec![0x15, 0x02],
                to_bcd_be(self.smeter.unwrap(), 2).unwrap(),
            ]
            .concat(),
            _ => vec![0xfa],
        }
    }
}

type R = Arc<Mutex<FakeRadio>>;
fn radio(r: FakeRadio) -> R {
    Arc::new(Mutex::new(r))
}

#[derive(Default, Clone)]
struct Opts {
    collide_first: usize,
    chatter: bool,
    no_echo: bool,
    down: Option<Arc<std::sync::atomic::AtomicBool>>,
}

struct Fake {
    bus: Arc<CivBus>,
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    closes: Arc<AtomicUsize>,
}

fn fake_bus(radios: Vec<R>, o: Opts) -> Fake {
    let writes = Arc::new(Mutex::new(vec![]));
    let collide = Arc::new(AtomicUsize::new(o.collide_first));
    let closes = Arc::new(AtomicUsize::new(0));
    let (w2, c2, cl2) = (writes.clone(), collide.clone(), closes.clone());
    let xfer: CivXfer = Arc::new(move |frame: Vec<u8>, _wait, until: Vec<u8>| {
        let (writes, collide, radios, o) = (w2.clone(), c2.clone(), radios.clone(), o.clone());
        Box::pin(async move {
            if o.down.as_ref().is_some_and(|d| d.load(Ordering::SeqCst)) {
                return Err(anyhow!("could not open port COM9"));
            }
            writes.lock().unwrap().push(frame.clone());
            if o.no_echo {
                return Ok(vec![]);
            }
            if collide.load(Ordering::SeqCst) > 0 {
                collide.fetch_sub(1, Ordering::SeqCst);
                return Ok([&frame[..5], &[0xfc, 0xfc, 0xfc, 0xfd]].concat());
            }
            let mut out = frame.clone();
            if o.chatter {
                out.extend(
                    [
                        vec![0xfe, 0xfe, 0x00, 0x14, 0x00],
                        to_bcd_le(432_100_000, 5).unwrap(),
                        vec![0xfd],
                    ]
                    .concat(),
                );
            }
            let mut answered = false;
            for r in &radios {
                let mut r = r.lock().unwrap();
                if r.address == frame[2] {
                    answered = true;
                    let a = r.answer(&frame[4..frame.len() - 1]);
                    out.extend([vec![0xfe, 0xfe, 0xe0, frame[2]], a, vec![0xfd]].concat());
                    break;
                }
            }
            assert_eq!(
                civ_reply_in(&out, &until),
                answered,
                "the transfer stops early exactly when the answer is in"
            );
            Ok(out)
        })
    });
    let close: ClosePort = Arc::new(move || {
        let cl = cl2.clone();
        Box::pin(async move {
            cl.fetch_add(1, Ordering::SeqCst);
        })
    });
    Fake {
        bus: Arc::new(CivBus::with(xfer, close, 300, 2, Arc::new(|| 0))),
        writes,
        closes,
    }
}

fn civ_radio(bus: &Arc<CivBus>, model: &str) -> CivRadio {
    CivRadio::new(bus.clone(), model, None, Arc::new(|| 0)).unwrap()
}

#[test]
fn civ_bcd_both_ways_and_the_s_meter_scale() {
    assert_eq!(
        to_bcd_le(14_074_000, 5).unwrap(),
        vec![0x00, 0x40, 0x07, 0x14, 0x00]
    );
    assert_eq!(
        from_bcd_le(&[0x00, 0x40, 0x07, 0x14, 0x00]).unwrap(),
        14_074_000
    );
    assert_eq!(
        to_bcd_le(1_296_100_000, 5).unwrap(),
        vec![0x00, 0x00, 0x10, 0x96, 0x12]
    );
    assert_eq!(to_bcd_be(123, 2).unwrap(), vec![0x01, 0x23]);
    assert!(to_bcd_le(1_296_100_000, 4).is_err());
    assert!(from_bcd_le(&[0x1a]).is_err());
    assert_eq!(smeter_db(0), -54);
    assert_eq!(smeter_db(120), 0);
    assert_eq!(smeter_db(241), 60);
}

#[test]
fn civ_frames_are_cut_out_of_the_bytes_read_extra_preambles_dropped_fc_is_a_collision() {
    let f = civ_frames(&[
        0x00, 0xfe, 0xfe, 0xfe, 0xe0, 0x34, 0xfb, 0xfd, 0xfe, 0xfe, 0x34, 0xe0, 0xfc, 0xfd, 0xfe,
        0xfe,
    ]);
    assert_eq!(f.len(), 2);
    assert_eq!(f[0], Frame::Data(vec![0xfe, 0xfe, 0xe0, 0x34, 0xfb, 0xfd]));
    assert_eq!(f[1], Frame::Collision);
}

#[tokio::test]
async fn civ_each_radio_answers_only_its_own_address() {
    let (a, b) = (
        radio(FakeRadio {
            smeter: Some(150),
            ..FakeRadio::new(0x34)
        }),
        radio(FakeRadio {
            freq: 144_200_000,
            ..FakeRadio::new(0x10)
        }),
    );
    let f = fake_bus(vec![a.clone(), b.clone()], Opts::default());
    let (r7100, r275) = (civ_radio(&f.bus, "IC-R7100"), civ_radio(&f.bus, "IC-275"));
    assert_eq!(r7100.get_freq().await.unwrap(), 145_000_000);
    assert_eq!(r275.get_freq().await.unwrap(), 144_200_000);
    r7100.set_freq(1_296_100_000).await.unwrap();
    assert_eq!(a.lock().unwrap().freq, 1_296_100_000);
    assert_eq!(b.lock().unwrap().freq, 144_200_000);
    assert_eq!(r7100.state().answering, Some(true));
}

#[tokio::test]
async fn civ_the_ic_735_uses_four_byte_frequencies() {
    let r = radio(FakeRadio {
        freq_bytes: 4,
        freq: 7_074_000,
        ..FakeRadio::new(0x04)
    });
    let f = fake_bus(vec![r], Opts::default());
    let x = civ_radio(&f.bus, "IC-735");
    assert_eq!(x.get_freq().await.unwrap(), 7_074_000);
    x.set_freq(14_074_000).await.unwrap();
    assert_eq!(
        f.writes.lock().unwrap().last().unwrap(),
        &vec![0xfe, 0xfe, 0x04, 0xe0, 0x05, 0x00, 0x40, 0x07, 0x14, 0xfd]
    );
}

#[tokio::test]
async fn civ_no_answer_is_an_error_after_the_retries_and_no_echo_says_the_interface_is_the_problem()
{
    let f = fake_bus(vec![], Opts::default());
    let r = civ_radio(&f.bus, "IC-475");
    let e = r.get_freq().await.unwrap_err();
    assert!(e.code == -5 && e.message.ends_with("14h: no answer"), "{e}");
    assert_eq!(f.writes.lock().unwrap().len(), 3);
    assert_eq!(r.state().answering, Some(false));
    let dead = fake_bus(
        vec![radio(FakeRadio::new(0x34))],
        Opts {
            no_echo: true,
            ..Default::default()
        },
    );
    assert!(
        civ_radio(&dead.bus, "IC-R7100")
            .get_freq()
            .await
            .unwrap_err()
            .message
            .contains("no echo from the CI-V interface")
    );
}

#[tokio::test]
async fn civ_a_collision_is_sent_again_another_radio_talking_at_the_same_time_is_ignored() {
    let c = fake_bus(
        vec![radio(FakeRadio::new(0x34))],
        Opts {
            collide_first: 1,
            ..Default::default()
        },
    );
    assert_eq!(
        civ_radio(&c.bus, "IC-R7100").get_freq().await.unwrap(),
        145_000_000
    );
    assert_eq!(c.writes.lock().unwrap().len(), 2);
    let t = fake_bus(
        vec![radio(FakeRadio::new(0x34))],
        Opts {
            chatter: true,
            ..Default::default()
        },
    );
    assert_eq!(
        civ_radio(&t.bus, "IC-R7100").get_freq().await.unwrap(),
        145_000_000
    );
}

#[tokio::test]
async fn civ_a_refusal_is_rprt_minus_9_and_still_counts_as_the_radio_answering() {
    let f = fake_bus(vec![radio(FakeRadio::new(0x34))], Opts::default());
    let r = civ_radio(&f.bus, "IC-R7100");
    assert!(
        handle_line(&r, "+E 500")
            .await
            .unwrap()
            .ends_with("RPRT -9\n")
    );
    assert_eq!(r.state().answering, Some(true));
}

#[tokio::test]
async fn civ_vfo_mode_falls_back_to_07_00() {
    let fr = radio(FakeRadio {
        vfo_cmd: vec![0x07, 0x00],
        ..FakeRadio::new(0x34)
    });
    let f = fake_bus(vec![fr.clone()], Opts::default());
    assert!(
        handle_line(&civ_radio(&f.bus, "IC-R7100"), "+V VFOA")
            .await
            .unwrap()
            .ends_with("RPRT 0\n")
    );
    assert_eq!(fr.lock().unwrap().seen.last().unwrap(), &vec![0x07, 0x00]);
}

#[tokio::test]
async fn civ_rigctld_the_replies_w1giv_parses() {
    let f = radio(FakeRadio {
        smeter: Some(120),
        ..FakeRadio::new(0x34)
    });
    let fb = fake_bus(
        vec![f.clone(), radio(FakeRadio::new(0x10))],
        Opts::default(),
    );
    let r = civ_radio(&fb.bus, "IC-R7100");
    let h = |l: &'static str| handle_line(&r, l);
    assert_eq!(
        h("+f").await.unwrap(),
        "get_freq:\nFrequency: 145000000\nRPRT 0\n"
    );
    assert_eq!(
        h("+F 162550000").await.unwrap(),
        "set_freq: 162550000\nRPRT 0\n"
    );
    assert_eq!(f.lock().unwrap().freq, 162_550_000);
    assert_eq!(h("+M AM 0").await.unwrap(), "set_mode: AM 0\nRPRT 0\n");
    assert_eq!(
        h("+m").await.unwrap(),
        "get_mode:\nMode: AM\nPassband: 0\nRPRT 0\n"
    );
    assert_eq!(
        h("+l STRENGTH").await.unwrap(),
        "get_level: STRENGTH\n0\nRPRT 0\n"
    );
    assert_eq!(h("+t").await.unwrap(), "get_ptt:\nPTT: 0\nRPRT 0\n");
    assert_eq!(h("+l RFPOWER").await.unwrap(), "l:\nRPRT -11\n");
    assert_eq!(h("+M DIGI 0").await.unwrap(), "M:\nRPRT -1\n");
    assert_eq!(h("+F banana").await.unwrap(), "F:\nRPRT -1\n");
    assert_eq!(
        h("f").await.unwrap(),
        "162550000\n",
        "the short form answers the value only"
    );
    assert_eq!(h("m").await.unwrap(), "AM\nPassband: 0\n");
    assert_eq!(h("q").await, None);
}

#[tokio::test]
async fn civ_rigctld_nothing_can_key() {
    let f = fake_bus(vec![radio(FakeRadio::new(0x34))], Opts::default());
    let r = civ_radio(&f.bus, "IC-R7100");
    for line in [
        "+T 1",
        "+\\set_ptt 1",
        "+T 0",
        "+\\send_morse CQ",
        "+L RFPOWER 1",
    ] {
        assert!(
            handle_line(&r, line).await.unwrap().ends_with("RPRT -11\n"),
            "{line}"
        );
    }
    assert_eq!(
        f.writes.lock().unwrap().len(),
        0,
        "nothing even reached the bus"
    );
}

#[tokio::test]
async fn civ_rigctld_no_s_meter_is_rprt_minus_11_memories_are_written_and_recalled() {
    let n = fake_bus(vec![radio(FakeRadio::new(0x10))], Opts::default());
    assert!(
        handle_line(&civ_radio(&n.bus, "IC-275"), "+l STRENGTH")
            .await
            .unwrap()
            .ends_with("RPRT -11\n")
    );
    let f = radio(FakeRadio {
        smeter: Some(120),
        ..FakeRadio::new(0x34)
    });
    let fb = fake_bus(vec![f.clone()], Opts::default());
    let r = civ_radio(&fb.bus, "IC-R7100");
    for line in [
        "+V VFOA",
        "+F 146520000",
        "+M FM 0",
        "+E 12",
        "+G FROM_VFO",
        "+F 100000000",
        "+G TO_VFO",
    ] {
        assert!(
            handle_line(&r, line).await.unwrap().ends_with("RPRT 0\n"),
            "{line}"
        );
    }
    assert_eq!(
        f.lock().unwrap().memories.get(&12),
        Some(&(146_520_000, 0x05))
    );
    assert_eq!(
        handle_line(&r, "+f").await.unwrap(),
        "get_freq:\nFrequency: 146520000\nRPRT 0\n"
    );
}

#[tokio::test]
async fn civ_rigctld_over_tcp_two_commands_in_one_packet_answered_in_order() {
    let fb = fake_bus(
        vec![radio(FakeRadio {
            smeter: Some(120),
            ..FakeRadio::new(0x34)
        })],
        Opts::default(),
    );
    let srv = serve_radio(Arc::new(civ_radio(&fb.bus, "IC-R7100")), "127.0.0.1", 0)
        .await
        .unwrap();
    let mut s = TcpStream::connect(srv.addr).await.unwrap();
    s.write_all(b"+f\n+l STRENGTH\n").await.unwrap();
    let mut out = String::new();
    let mut buf = [0u8; 256];
    while out.matches("RPRT").count() < 2 {
        let n = s.read(&mut buf).await.unwrap();
        assert!(n > 0, "closed early: {out:?}");
        out.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    assert_eq!(
        out,
        "get_freq:\nFrequency: 145000000\nRPRT 0\nget_level: STRENGTH\n0\nRPRT 0\n"
    );
    srv.close();
}

#[tokio::test]
async fn civ_the_adapter_unplugged_then_back() {
    // the fake bus is down while this flag is set
    let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let f = fake_bus(
        vec![radio(FakeRadio::new(0x34))],
        Opts {
            down: Some(down.clone()),
            ..Default::default()
        },
    );
    let r = civ_radio(&f.bus, "IC-R7100");
    assert!(handle_line(&r, "+f").await.unwrap().ends_with("RPRT -5\n"));
    assert!(
        f.closes.load(Ordering::SeqCst) > 0,
        "the port is let go after an error"
    );
    assert!(
        r.state()
            .detail
            .unwrap()
            .contains("serial port: could not open port COM9")
    );
    down.store(false, Ordering::SeqCst);
    assert_eq!(
        handle_line(&r, "+f").await.unwrap(),
        "get_freq:\nFrequency: 145000000\nRPRT 0\n"
    );
}

#[tokio::test]
async fn civ_one_exchange_at_a_time_even_when_two_clients_ask_at_once() {
    let (in_flight, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let fr = radio(FakeRadio::new(0x34));
    let (i2, m2) = (in_flight.clone(), most.clone());
    let xfer: CivXfer = Arc::new(move |frame: Vec<u8>, _w, _u| {
        let (i, m, fr) = (i2.clone(), m2.clone(), fr.clone());
        Box::pin(async move {
            let now = i.fetch_add(1, Ordering::SeqCst) + 1;
            m.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            i.fetch_sub(1, Ordering::SeqCst);
            let a = fr.lock().unwrap().answer(&frame[4..frame.len() - 1]);
            Ok([frame.clone(), vec![0xfe, 0xfe, 0xe0, 0x34], a, vec![0xfd]].concat())
        })
    });
    let bus = Arc::new(CivBus::with(
        xfer,
        Arc::new(|| Box::pin(async {})),
        300,
        0,
        Arc::new(|| 0),
    ));
    let r = civ_radio(&bus, "IC-R7100");
    let (a, b, c, d) = tokio::join!(
        r.get_freq(),
        r.get_mode(),
        r.set_freq(146_000_000),
        r.get_freq()
    );
    a.unwrap();
    b.unwrap();
    c.unwrap();
    d.unwrap();
    assert_eq!(most.load(Ordering::SeqCst), 1);
}

#[test]
fn civ_the_station_app_knows_the_radios_the_server_names() {
    // the server's list, read from src/features/station.ts as it is now; its config check (configProblem) moves with the
    // server
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../src/features/station.ts"
    ))
    .expect("src/features/station.ts");
    let line = src
        .lines()
        .find(|l| l.starts_with("export const CIV_MODEL_NAMES"))
        .expect("CIV_MODEL_NAMES");
    let inner = &line[line.find('[').unwrap() + 1..line.find(']').unwrap()];
    let mut want: Vec<&str> = inner
        .split(',')
        .map(|x| x.trim().trim_matches('\''))
        .collect();
    let mut got: Vec<&str> = CIV_MODELS.iter().map(|m| m.name).collect();
    assert_eq!(want.len(), 8, "{want:?}");
    want.sort();
    got.sort();
    assert_eq!(got, want);
    assert!(civ_model("IC-7300").is_none());
}
