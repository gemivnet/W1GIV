//! What a job reads before it changes anything and puts back after (`readPtt`, `readShift`, `snapshotVfo`,
//! `restoreVfo`, `readLive` of `src/features/rigs/index.ts`).

use super::rig_client::{Link, RigErr};
use super::rig_watch::{num_line, num_value};
use w1giv_core::jsutil;
use w1giv_core::radio::{Reply, unsupported};

/// One `t` as answered, which may be out of Hamlib's memory: "0" = receiving, None when it cannot be read.
fn ptt_answer(c: &dyn Link) -> Option<String> {
    let r = c.command("t").ok()?;
    let v = r.value("PTT").map_or_else(|| r.first(), String::from);
    let v = jsutil::trim(&v);
    (v.len() == 1 && v.as_bytes()[0].is_ascii_digit()).then(|| v.to_string())
}

/// PTT as the rig reports it ("0" = receiving), or None when it cannot be read. While a `T` command of this server is
/// unanswered, a "0" is only passed on once it is the radio's own (see [`own_word`]).
pub fn read_ptt(c: &dyn Link) -> Option<String> {
    let v = ptt_answer(c)?;
    if v != "0" || super::lk(&c.ptt_sets()).unanswered() == 0 {
        return Some(v);
    }
    own_word(c)
}

/// The radio says it is receiving.
pub fn receiving(c: &dyn Link) -> bool {
    read_ptt(c).as_deref() == Some("0")
}

/// A "0" just read on this link can be taken as it is, or the radio's own word says so too.
pub fn believed(c: &dyn Link) -> bool {
    super::lk(&c.ptt_sets()).unanswered() == 0 || says_receiving(c)
}

/// Hamlib answers PTT from memory for 500 ms after a `T` or a `t`, and calls its own unkey a success even when the radio
/// did not follow (rig.c, rig_set_ptt and rig_get_ptt, 4.7.1): only a reading later than that comes from the radio.
pub const PTT_FRESH: std::time::Duration = std::time::Duration::from_millis(600);

/// The most extra readings unanswered `T` commands cost.
const LATE_MOST: u32 = 4;

/// The radio's own answer to `t`. Read `PTT_FRESH` after the last keying command of any connection to its rigctld, and
/// thrown away when another one went out meanwhile. A `T` that got no answer may be carried out at any later time and
/// put a false "0" into Hamlib's memory, where it masks at most one reading: with N of them outstanding, "0" is
/// believed only after N+1 readings, each more than `PTT_FRESH` after the one before. Only that clears the count. Once
/// the link is back the late ones run one after the other, so four more readings are enough, however many there are.
///
/// Not closed: another program sending `T 0` on the same rigctld fools this the same way, and nothing here can see it.
pub fn own_word(c: &dyn Link) -> Option<String> {
    let sets = c.ptt_sets();
    let most = super::lk(&sets).unanswered();
    let end = std::time::Instant::now()
        + std::time::Duration::from_secs(5)
        + (PTT_FRESH + std::time::Duration::from_millis(100))
            .saturating_mul(most.min(LATE_MOST).saturating_add(1));
    let (mut zeros, mut tally) = (0u32, 0u64);
    while std::time::Instant::now() < end {
        let (wait, before, unanswered) = {
            let s = super::lk(&sets);
            (s.wait(PTT_FRESH), s.count(), s.unanswered())
        };
        if !wait.is_zero() {
            std::thread::sleep(wait);
            continue;
        }
        if before != tally {
            (zeros, tally) = (0, before);
        }
        let v = ptt_answer(c);
        let mut s = super::lk(&sets);
        if s.count() != before {
            continue;
        }
        if v.as_deref() != Some("0") {
            return v;
        }
        zeros += 1;
        if zeros > unanswered.min(LATE_MOST) {
            // one that went unanswered while this was read raised the count: go on
            if s.unanswered() <= unanswered {
                s.confirmed();
                return v;
            }
            continue;
        }
        drop(s);
        std::thread::sleep(PTT_FRESH);
    }
    None
}

/// The radio's own word that it receives.
pub fn says_receiving(c: &dyn Link) -> bool {
    own_word(c).as_deref() == Some("0")
}

/// Unkey until the radio itself says it is receiving: up to 3 times `T 0`, the first at once, each read back once the
/// answer is the radio's own. False when it did not.
pub fn unkey_confirmed(c: &dyn Link) -> bool {
    (0..3).any(|_| {
        let _ = c.command("T 0");
        says_receiving(c)
    })
}

/// Wait until the radio says it is receiving, `within` at most (one reading is always made). False when it still
/// transmits or cannot be read: at once when it has no PTT reading at all, and after three tries when the link is gone.
/// A reading counts `PTT_FRESH` after this server's last keying command, and N+1 of them as in [`own_word`].
pub fn wait_receiving(
    c: &dyn Link,
    within: std::time::Duration,
    step: std::time::Duration,
) -> bool {
    let sets = c.ptt_sets();
    let end = std::time::Instant::now() + within;
    let mut lost = 0;
    loop {
        let wait = super::lk(&sets).wait(PTT_FRESH);
        std::thread::sleep(wait);
        match c.command("t") {
            Ok(r) => {
                lost = 0;
                let v = r.value("PTT").map_or_else(|| r.first(), String::from);
                if jsutil::trim(&v) == "0" && believed(c) {
                    return true;
                }
            }
            Err(e) if e.code.is_some_and(unsupported) => return false,
            Err(e) if e.said_no() => {}
            Err(_) => {
                lost += 1;
                if lost >= 3 {
                    return false;
                }
            }
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(step);
    }
}

/// The rig's repeater shift: "+", "-", "None", or None when it cannot say.
pub fn read_shift(c: &dyn Link) -> Option<String> {
    let r = c.command("\\get_rptr_shift").ok()?;
    let v = r.value("Repeater Shift").or(r.line(0)).unwrap_or("");
    let v = jsutil::trim(v);
    matches!(v, "+" | "-" | "None").then(|| v.to_string())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Side {
    pub freq: f64,
    pub mode: Option<String>,
    pub passband: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The selected VFO before the job.
    pub vfo: Option<String>,
    pub split: Option<(bool, String)>,
    pub a: Side,
    pub shift: Option<String>,
    pub offset: Option<f64>,
    pub tone: Option<String>,
    pub tsql: Option<String>,
    pub ctcss: Option<String>,
    pub ctcss_sql: Option<String>,
    pub b: Option<Side>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Snap {
    pub vfo: bool,
    pub b: bool,
    pub memory: bool,
}

/// A read the rig may not have: None when it says no.
fn soft(c: &dyn Link, cmd: &str) -> Result<Option<Reply>, RigErr> {
    match c.command(cmd) {
        Ok(r) => Ok(Some(r)),
        Err(e) if e.said_no() => Ok(None),
        Err(e) => Err(e),
    }
}

fn side(c: &dyn Link) -> Result<Side, RigErr> {
    let fr = c.command("f")?;
    let f = jsutil::round(match fr.value("Frequency") {
        Some(v) => jsutil::number(v),
        None => jsutil::number(&fr.first()),
    });
    if f.is_nan() || f <= 0.0 {
        // (the radio answered: not a link failure, but nothing could be put back)
        return Err(RigErr {
            message: "could not read the rig's frequency, so it could not be put back afterwards"
                .into(),
            code: None,
            halted: false,
        });
    }
    let mut out = Side {
        freq: f,
        mode: None,
        passband: None,
    };
    if let Some(m) = soft(c, "m")? {
        let mode = m
            .value("Mode")
            .map(String::from)
            .or_else(|| m.line(0).map(|l| jsutil::trim(l).to_string()));
        out.mode = mode.filter(|x| !x.is_empty());
        let pb = num_value(&m, "Passband", 1);
        if pb.is_finite() && pb >= 0.0 {
            out.passband = Some(jsutil::round(pb));
        }
    }
    Ok(out)
}

/// Record what a job is about to change. Err when the frequency cannot be read or the link is gone.
pub fn snapshot(c: &dyn Link, o: Snap) -> Result<Snapshot, RigErr> {
    let mut snap = Snapshot::default();
    if o.vfo || o.b {
        if let Some(v) = soft(c, "v")? {
            let vv = v.value("VFO").map_or_else(|| v.first(), String::from);
            if !vv.is_empty() {
                snap.vfo = Some(vv);
            }
        }
        if let Some(sp) = soft(c, "s")? {
            let on = jsutil::trim(sp.value("Split").or(sp.line(0)).unwrap_or("")).to_string();
            let tx = jsutil::trim(sp.value("TX VFO").or(sp.line(1)).unwrap_or("")).to_string();
            if on == "0" || on == "1" {
                let tx = if tx.is_empty() { "VFOB".into() } else { tx };
                snap.split = Some((on == "1", tx));
            }
        }
        soft(c, "V VFOA")?;
    }
    snap.a = side(c)?;
    if o.memory {
        let val = |cmd: &str| -> Result<Option<String>, RigErr> {
            Ok(soft(c, cmd)?.map(|r| r.first()).filter(|x| !x.is_empty()))
        };
        snap.shift = val("\\get_rptr_shift")?;
        if let Some(off) = soft(c, "\\get_rptr_offs")? {
            let f = off.first();
            let n = jsutil::number(&f);
            if !f.is_empty() && n.is_finite() {
                snap.offset = Some(jsutil::round(n));
            }
        }
        snap.tone = val("\\get_func TONE")?;
        snap.tsql = val("\\get_func TSQL")?;
        snap.ctcss = val("\\get_ctcss_tone")?;
        snap.ctcss_sql = val("\\get_ctcss_sql")?;
    }
    if o.b && soft(c, "V VFOB")?.is_some() {
        match side(c) {
            Ok(b) => snap.b = Some(b),
            Err(e) if e.said_no() => {}
            Err(e) => return Err(e),
        }
        soft(c, "V VFOA")?;
    }
    Ok(snap)
}

/// How putting the rig back went.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub ok: bool,
    pub warnings: Vec<String>,
}

impl Restored {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({ "ok": self.ok, "warnings": self.warnings })
    }

    pub fn failed(warning: impl Into<String>) -> Restored {
        Restored {
            ok: false,
            warnings: vec![warning.into()],
        }
    }
}

fn n(x: f64) -> String {
    jsutil::number_to_string(x)
}

/// Put back what [`snapshot`] recorded, checked by reading VFO A's frequency. The caller has seen the radio receive.
pub fn restore(c: &dyn Link, snap: &Snapshot, split_off: bool) -> Restored {
    let mut warnings: Vec<String> = vec![];
    let mut ok = true;
    let r = (|| -> Result<(), RigErr> {
        let soft = |cmd: String, what: &str, warnings: &mut Vec<String>| -> Result<bool, RigErr> {
            match c.command(&cmd) {
                Ok(_) => Ok(true),
                Err(e) if e.said_no() => {
                    warnings.push(format!("{what} could not be put back ({})", e.message));
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        };
        let w = &mut warnings;
        if split_off {
            soft("S 0 VFOA".into(), "split off", w)?;
        }
        if let Some(b) = &snap.b
            && soft("V VFOB".into(), "VFO B", w)?
        {
            soft(format!("F {}", n(b.freq)), "VFO B frequency", w)?;
            if let Some(m) = &b.mode {
                soft(
                    format!("M {m} {}", n(b.passband.unwrap_or(0.0))),
                    "VFO B mode",
                    w,
                )?;
            }
        }
        if snap.vfo.is_some() || snap.b.is_some() {
            soft("V VFOA".into(), "VFO A", w)?;
        }
        let a = &snap.a;
        soft(format!("F {}", n(a.freq)), "frequency", w)?;
        if let Some(m) = &a.mode {
            soft(format!("M {m} {}", n(a.passband.unwrap_or(0.0))), "mode", w)?;
        }
        if let Some(x) = &snap.shift {
            soft(format!("\\set_rptr_shift {x}"), "repeater shift", w)?;
        }
        if let Some(x) = snap.offset {
            soft(format!("\\set_rptr_offs {}", n(x)), "repeater offset", w)?;
        }
        if let Some(x) = snap.ctcss.as_ref().filter(|x| jsutil::number(x) > 0.0) {
            soft(format!("\\set_ctcss_tone {x}"), "CTCSS tone", w)?;
        }
        if let Some(x) = snap.ctcss_sql.as_ref().filter(|x| jsutil::number(x) > 0.0) {
            soft(format!("\\set_ctcss_sql {x}"), "CTCSS squelch tone", w)?;
        }
        if let Some(x) = &snap.tone {
            soft(format!("\\set_func TONE {}", u8::from(x == "1")), "TONE", w)?;
        }
        if let Some(x) = &snap.tsql {
            soft(format!("\\set_func TSQL {}", u8::from(x == "1")), "TSQL", w)?;
        }
        let back = jsutil::round(jsutil::number(&c.command("f")?.first()));
        if back != a.freq {
            ok = false;
            w.push(format!(
                "the rig reads {} Hz after the restore, not {} Hz: check the radio",
                n(back),
                n(a.freq)
            ));
        }
        if let Some((on, tx)) = &snap.split
            && (*on || !split_off)
        {
            soft(format!("S {} {tx}", u8::from(*on)), "split", w)?;
        }
        if let Some(v) = snap.vfo.as_ref().filter(|v| v.as_str() != "VFOA") {
            soft(format!("V {v}"), "the selected VFO", w)?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        ok = false;
        warnings.push(format!(
            "the link dropped while putting the rig back ({}): check the radio",
            e.message
        ));
    }
    let ok = ok && !warnings.iter().any(|w| w.contains("frequency could not"));
    Restored { ok, warnings }
}

/// What the radio says right now.
#[derive(Debug, Clone)]
pub struct Live {
    pub freq: f64,
    pub mode: Option<String>,
    pub ptt: Option<String>,
    pub level: Option<f64>,
}

pub fn read_live(c: &dyn Link) -> Result<Live, RigErr> {
    let fr = c.command("f")?;
    let freq = jsutil::round(match fr.value("Frequency") {
        Some(v) => jsutil::number(v),
        None => jsutil::number(&fr.first()),
    });
    if freq.is_nan() || freq <= 0.0 {
        return Err(RigErr::link("could not read the radio's frequency"));
    }
    let mut out = Live {
        freq,
        mode: None,
        ptt: read_ptt(c),
        level: None,
    };
    if let Some(m) = soft(c, "m")? {
        let v = jsutil::trim(m.value("Mode").or(m.line(0)).unwrap_or("")).to_uppercase();
        if !v.is_empty() {
            out.mode = Some(v);
        }
    }
    if let Some(l) = soft(c, "l RFPOWER")? {
        let v = jsutil::number(&l.first());
        if v.is_finite() {
            out.level = Some(v);
        }
    }
    Ok(out)
}

/// `Number(r.lines[0])` of a level, when the rig has it.
pub fn level(c: &dyn Link, cmd: &str) -> Option<f64> {
    let v = num_line(&c.command(cmd).ok()?, 0);
    v.is_finite().then_some(v)
}
