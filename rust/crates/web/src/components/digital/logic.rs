//! What the Digital page decides from WSJT-X's data (web/src/components/digital/logic.ts), line for line: which rows
//! can be answered and how, who we are in a contact with, where that contact stands, and which chips a row shows.
use crate::api::digital::{CallAdvice, DigitalAdvice, Hears, QsoStrip, Rescue};
use crate::api::wsjtx::*;
use crate::util::now_ms;
use std::collections::HashMap;

/// Date.parse
pub fn ms(s: &str) -> f64 {
    js_sys::Date::parse(s)
}
fn ms_opt(s: Option<&str>) -> f64 {
    s.map(ms).unwrap_or(f64::NAN)
}
/// A call without the brackets WSJT-X puts round a hashed one.
pub fn bare(s: &str) -> String {
    s.replace(['<', '>'], "").trim().to_uppercase()
}
pub fn words_of(msg: &str) -> Vec<String> {
    msg.trim()
        .to_uppercase()
        .replace(['<', '>'], "")
        .split_whitespace()
        .map(String::from)
        .collect()
}
fn last_of(msg: &str) -> String {
    words_of(msg).pop().unwrap_or_default()
}
/// A number the way JS prints it.
pub fn num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}
fn digits2(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit())
}
/// /^[+-]\d{2}$/ (`r`: with an optional R in front)
fn rep(s: &str, r: bool) -> bool {
    let s = if r {
        s.strip_prefix('R').unwrap_or(s)
    } else {
        s
    };
    is_plain_report(s)
}
/// /^R[+-]\d{2}$/
fn rrep(s: &str) -> bool {
    s.strip_prefix('R').is_some_and(is_plain_report)
}
/// /^(R[+-]\d{2}|RR73|RRR)$/
fn rogerish(s: &str) -> bool {
    rrep(s) || s == "RR73" || s == "RRR"
}
fn is73(s: &str) -> bool {
    s == "RR73" || s == "73"
}
/// /^CQ\b/
fn starts_cq(s: &str) -> bool {
    s.starts_with("CQ")
        && !s[2..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// The CQ to send as free text: 13 characters is all it holds, so a longer call goes without its grid rather than with half of it.
pub fn cq_text(call: &str, grid: &str) -> String {
    if call.is_empty() {
        return String::new();
    }
    let g: String = grid.chars().take(4).collect();
    let full = format!("CQ {call} {g}").trim().to_string();
    if full.chars().count() <= 13 {
        full
    } else {
        format!("CQ {call}")
    }
}

/// A random: no grid known for the station, so its call to us, its CQ and its RR73 or 73 to someone else are not
/// listed. The station being worked always is.
pub fn unknown_caller(d: &WDecode, dx_call: Option<&str>) -> bool {
    d.no_grid
        && bare(d.call()) != bare(dx_call.unwrap_or(""))
        && (d.to_me || d.cq || is73(&last_of(&d.message)))
}
/// Worked this call on this band already (in any mode), from where it is now. An unknown band ('') says nothing.
pub fn worked_here(d: &WDecode) -> bool {
    d.call.as_deref().is_some_and(|c| !c.is_empty())
        && d.band.as_deref() != Some("")
        && !d.moved
        && matches!(d.needed.as_deref(), None | Some("mode"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTier {
    You,
    Must,
    Worth,
    Plain,
    Skip,
    Busy,
}
pub fn row_tier(d: &WDecode, action: Option<RowAction>, a: Option<&CallAdvice>) -> RowTier {
    if d.to_me {
        return RowTier::You;
    }
    if worked_here(d) || d.not_for_me.as_deref().is_some_and(|s| !s.is_empty()) {
        return RowTier::Skip;
    }
    if action.is_none() {
        return RowTier::Busy;
    }
    match a.and_then(|a| a.tier.as_deref()) {
        Some("must") => RowTier::Must,
        Some("worth") => RowTier::Worth,
        Some("plain") => RowTier::Plain,
        Some("skip") => RowTier::Skip,
        _ => {
            if d.needed.as_deref() == Some("entity") {
                RowTier::Must
            } else {
                RowTier::Plain
            }
        }
    }
}
pub fn tier_rank(t: RowTier) -> i32 {
    match t {
        RowTier::You => 0,
        RowTier::Must => 1,
        RowTier::Worth => 2,
        RowTier::Plain => 3,
        RowTier::Skip => 4,
        RowTier::Busy => 5,
    }
}
/// Two colours only (the operator, 2026-12-30): red calls you, blue is needed. Everything else is plain, in its order,
/// with every other period a shade apart.
pub fn row_color(t: RowTier, period: usize) -> Option<&'static str> {
    match t {
        RowTier::You => Some("var(--row-you)"),
        RowTier::Must => Some("var(--row-must)"),
        _ if period % 2 == 1 => Some("var(--row-alt)"),
        _ => None,
    }
}

/// Who each station is working now: its latest report, R-report or grid to another call, unless it called CQ again after that.
pub fn working_map(decodes: &[WDecode], now: f64) -> HashMap<String, (String, f64)> {
    let mut out: HashMap<String, (String, f64)> = HashMap::new();
    let mut v: Vec<(&WDecode, f64)> = decodes
        .iter()
        .map(|d| (d, period_start(&d.utc, now)))
        .collect();
    v.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    for (d, t) in v {
        let w = words_of(&d.message);
        if w.first().map(|s| s.as_str()) == Some("CQ") {
            if let Some(from) = d.call.as_deref().filter(|c| !c.is_empty()) {
                out.remove(&from.to_uppercase());
            }
            continue;
        }
        if w.len() < 3 {
            continue;
        }
        let last = &w[w.len() - 1];
        if last == "RR73" || !(rep(last, true) || is_grid4(last)) {
            continue;
        }
        out.insert(w[1].clone(), (w[0].clone(), t));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct RowCtx {
    pub now: f64,
    pub me: String,
    pub online: bool,
    pub working: HashMap<String, (String, f64)>,
    /// The newest decode number of each call.
    pub latest: HashMap<String, i64>,
    /// The station of a contact that has stalled.
    pub stalled: Option<String>,
    /// When each call was last logged here (ms).
    pub logged: HashMap<String, f64>,
    /// When we last sent each call something (ms).
    pub sent_to: HashMap<String, f64>,
    /// Who our transmissions go to now: the contact that is on.
    pub on: Option<String>,
}
/// When we last sent each call something, and who our transmissions go to now.
fn sent_to(inst: &WInstance) -> (HashMap<String, f64>, Option<String>) {
    let to = |m: &str| words_of(m).first().map(|w| bare(w)).unwrap_or_default();
    let mut out = HashMap::new();
    for s in &inst.sent {
        out.insert(to(&s.message), ms(s.at.as_deref().unwrap_or("")));
    }
    let st = inst.status.as_ref().filter(|s| {
        s.tx_enabled && !s.dx_call.is_empty() && !starts_cq(&s.tx_message.trim().to_uppercase())
    });
    // asked of WSJT-X since our last transmission began: its message still says the one before
    let begun = inst
        .sent
        .last()
        .map_or(f64::NEG_INFINITY, |s| ms(s.at.as_deref().unwrap_or("")));
    let asked = inst
        .asked
        .as_ref()
        .filter(|a| inst.status.as_ref().is_some_and(|s| s.tx_enabled) && ms(&a.at) > begun)
        .and_then(|a| a.call.as_deref());
    let on = asked
        .map(bare)
        .or_else(|| st.map(|s| bare(&s.dx_call)))
        .or_else(|| inst.sent.last().map(|s| to(&s.message)));
    (out, on)
}
/// Their R-report came after we went on to somebody else or to CQ: they still wait for our RR73 (2027-01-02). `at`: when
/// their period began, so one decoded late is not taken for a new one; the page is told of 8 transmissions, 2 min of FT4.
fn still_asks(
    call: &str,
    last: &str,
    at: f64,
    now: f64,
    sent: &HashMap<String, f64>,
    on: Option<&str>,
) -> bool {
    rrep(last)
        && now - at < 100_000.0
        && on.is_some_and(|o| o != call)
        && sent.get(call).is_none_or(|t| *t < at)
}
pub fn row_ctx(inst: &WInstance, now: f64, stalled: Option<&str>) -> RowCtx {
    let mut latest: HashMap<String, i64> = HashMap::new();
    for d in &inst.decodes {
        if d.call.as_deref().is_some_and(|c| !c.is_empty()) && !d.old() {
            let k = bare(d.call());
            let v = d.seq.max(*latest.get(&k).unwrap_or(&0));
            latest.insert(k, v);
        }
    }
    let mut logged = HashMap::new();
    for l in inst
        .logged
        .iter()
        .rev()
        .filter(|l| l.id.is_some_and(|i| i != 0))
    {
        logged.insert(bare(&l.call), ms(&l.at));
    }
    let (sent_to, on) = sent_to(inst);
    RowCtx {
        sent_to,
        on,
        now,
        me: bare(
            inst.status
                .as_ref()
                .map(|s| s.de_call.as_str())
                .unwrap_or(""),
        ),
        online: inst.online,
        working: working_map(&inst.decodes, now),
        latest,
        stalled: stalled.map(String::from),
        logged,
    }
}

/// The station a CQ caller has started working since ("→ working K1XYZ"), or null.
pub fn working_now(d: &WDecode, c: &RowCtx) -> Option<String> {
    if !d.cq || d.call.as_deref().is_none_or(|c| c.is_empty()) {
        return None;
    }
    let (other, t) = c.working.get(&bare(d.call()))?;
    (*t > period_start(&d.utc, c.now) && *other != c.me).then(|| other.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Answer,
    Tail,
    Rescue,
    Queue,
}
impl RowAction {
    pub fn name(self) -> &'static str {
        match self {
            RowAction::Answer => "answer",
            RowAction::Tail => "tail",
            RowAction::Rescue => "rescue",
            RowAction::Queue => "queue",
        }
    }
}
const MAX_AGE: f64 = 600_000.0;
const MAX_AGE_REPLAYED: f64 = 120_000.0;

/// What a click on a row does, or None for nothing.
pub fn row_action(d: &WDecode, c: &RowCtx) -> Option<RowAction> {
    if d.call.as_deref().is_none_or(|c| c.is_empty())
        || d.not_for_me.as_deref().is_some_and(|s| !s.is_empty())
        || d.wspr.is_some()
        || !c.online
    {
        return None;
    }
    if c.now - period_start(&d.utc, c.now) > if d.old() { MAX_AGE_REPLAYED } else { MAX_AGE } {
        return None;
    }
    if d.cq {
        return Some(if working_now(d, c).is_some() {
            RowAction::Queue
        } else {
            RowAction::Answer
        });
    }
    let w = words_of(&d.message);
    let last = w.last().cloned().unwrap_or_default();
    let call = bare(d.call());
    if d.to_me {
        let logged_at = c.logged.get(&call).copied().unwrap_or(f64::NEG_INFINITY);
        if logged_at >= ms(&d.at) {
            return None;
        }
        // in the log, and they still ask: our last message did not reach them
        if logged_at > c.now - MAX_AGE
            && !d.old()
            && c.latest.get(&call) == Some(&d.seq)
            && rogerish(&last)
        {
            return Some(RowAction::Rescue);
        }
        if opens_qso(&d.message) {
            return Some(RowAction::Answer);
        }
        return if c.stalled.as_deref() == Some(call.as_str()) && !d.old() && rogerish(&last) {
            Some(RowAction::Rescue)
        } else if !d.old()
            && c.latest.get(&call) == Some(&d.seq)
            && still_asks(
                &call,
                &last,
                period_start(&d.utc, c.now),
                c.now,
                &c.sent_to,
                c.on.as_deref(),
            )
        {
            Some(RowAction::Answer)
        } else {
            None
        };
    }
    // someone else's contact ending: the station that sent RR73 or 73 is free next, if that is the last we heard of it
    if !d.old()
        && w.len() == 3
        && is73(&last)
        && !worked_here(d)
        && c.latest.get(&call) == Some(&d.seq)
        && c.now - period_start(&d.utc, c.now) < 75_000.0
    {
        return match c.working.get(&call) {
            Some((_, t)) if *t > period_start(&d.utc, c.now) => None,
            _ => Some(RowAction::Tail),
        };
    }
    None
}

/// The station we are in a contact with right now (calling it counts), so a click on another one would drop it.
pub fn busy_with(inst: Option<&WInstance>, qso: Option<&QsoStrip>, now: f64) -> Option<String> {
    let st = inst.and_then(|i| i.status.as_ref());
    if let Some(st) = st {
        if (st.tx_enabled || st.transmitting)
            && !st.dx_call.is_empty()
            && !starts_cq(&st.tx_message.trim().to_uppercase())
        {
            return Some(bare(&st.dx_call));
        }
    }
    // WSJT-X's Tx message is the last one sent, so after a CQ it still says CQ when the server has switched to a
    // station whose report just came in: Enable Tx on for them means the rest of that contact goes out next
    let dx = bare(st.map(|s| s.dx_call.as_str()).unwrap_or(""));
    let p = inst.map(|i| i.period()).unwrap_or(15.0) * 1000.0;
    if let (Some(st), Some(inst)) = (st, inst) {
        if st.tx_enabled
            && !dx.is_empty()
            && inst.decodes.iter().any(|d| {
                d.to_me
                    && !d.old()
                    && bare(d.call()) == dx
                    && now - period_start(&d.utc, now) < 3.0 * p
                    && rep(&last_of(&d.message), true)
            })
        {
            return Some(dx);
        }
    }
    // TX paused between our last call and their answer: the contact is still on, until our RR73 has gone out
    let ours = inst
        .and_then(|i| i.sent.last())
        .map(|s| s.message.trim().to_uppercase())
        .unwrap_or_default();
    if let Some(q) = qso.filter(|_| !(ours.ends_with(" RR73") || ours.ends_with(" RRR"))) {
        if matches!(q.stage.as_str(), "answered" | "reports" | "rogers") {
            return Some(bare(&q.call));
        }
    }
    None
}

pub struct Unfinished {
    pub call: String,
    pub again: Option<WDecode>,
    pub moved_on: bool,
}
/// A contact we ended with RR73 that they may not have.
pub fn unfinished(inst: &WInstance, now: f64) -> Option<Unfinished> {
    let me = bare(
        inst.status
            .as_ref()
            .map(|s| s.de_call.as_str())
            .unwrap_or(""),
    );
    let p = inst.period() * 1000.0;
    let sent = &inst.sent;
    let mut i = sent.len() as isize - 1;
    while i >= 0 {
        let m = sent[i as usize].message.trim().to_uppercase();
        if m.ends_with(" RR73") || m.ends_with(" RRR") {
            break;
        }
        i -= 1;
    }
    if i < 0 || me.is_empty() {
        return None;
    }
    let last = &sent[i as usize];
    let call = bare(&words_of(&last.message).first().cloned().unwrap_or_default());
    let slot = (ms_opt(last.at.as_deref()) / p).floor() * p;
    let moved_on = sent[(i as usize + 1)..]
        .iter()
        .any(|x| bare(&words_of(&x.message).first().cloned().unwrap_or_default()) != call);
    let heard: Vec<&WDecode> = inst
        .decodes
        .iter()
        .filter(|d| !d.old() && bare(d.call()) == call && period_start(&d.utc, now) > slot)
        .collect();
    if let Some(d) = heard.last() {
        return if d.to_me
            && rrep(&last_of(&d.message))
            && now - period_start(&d.utc, now) < 180_000.0
        {
            Some(Unfinished {
                call,
                again: Some((*d).clone()),
                moved_on,
            })
        } else {
            None
        };
    }
    if now < slot + 2.0 * p && !moved_on {
        Some(Unfinished {
            call,
            again: None,
            moved_on,
        })
    } else {
        None
    }
}

// ── filters ──
pub type Awards<'a> = Option<&'a WAwards>;
/// New or unconfirmed for an award: by the server's reasons when it has them.
fn needs(d: &WDecode, f: &Filters, o: &PassCtx) -> bool {
    let a = o.advice.and_then(|a| a.calls.get(d.call()));
    if let Some(a) = a {
        return a.why.iter().any(|w| {
            w.kind != "call"
                && w.kind != "entity-band"
                && w.weak.is_none()
                && (w.kind != "grid-band-confirm" || f.looking == Looking::GridConfirm)
        });
    }
    d.needed.as_deref() == Some("entity")
        || !award_chips(
            d,
            o.inst.who.get(d.call()).and_then(|w| w.state.as_deref()),
            o.awards,
        )
        .is_empty()
}
/// A new country, zone or state, however weak.
fn rare(d: &WDecode, o: &PassCtx) -> bool {
    match o.advice.and_then(|a| a.calls.get(d.call())) {
        Some(a) => a.why.iter().any(|w| w.big),
        None => d.needed.as_deref() == Some("entity"),
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looking {
    Any,
    Award,
    Grid,
    GridBand,
    GridConfirm,
}
impl Looking {
    pub const ALL: [Looking; 5] = [
        Looking::Any,
        Looking::Award,
        Looking::Grid,
        Looking::GridBand,
        Looking::GridConfirm,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Looking::Any => "any",
            Looking::Award => "award",
            Looking::Grid => "grid",
            Looking::GridBand => "gridband",
            Looking::GridConfirm => "gridconfirm",
        }
    }
    pub fn parse(s: &str) -> Option<Looking> {
        Looking::ALL.into_iter().find(|l| l.name() == s)
    }
    fn idx(self) -> usize {
        Looking::ALL.iter().position(|l| *l == self).unwrap()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filters {
    pub cq_only: bool,
    pub looking: Looking,
    pub long_shots: bool,
    /// Hide other contacts' 73 and RR73 (tail-ending).
    pub hide_tail: bool,
}
pub const LONG_SHOT_SNR: f64 = -17.0;
pub const LONG_SHOT_PCT: f64 = 25.0;
pub fn seeking(f: &Filters) -> bool {
    f.looking != Looking::Any
}
/// The same, as the server's advice takes it.
pub fn suggest_only(f: &Filters) -> String {
    match f.looking {
        Looking::Any => String::new(),
        Looking::Award => "award".into(),
        l => format!("award,{}", l.name()),
    }
}
fn at_least(f: &Filters, l: Looking) -> bool {
    f.looking.idx() >= l.idx()
}
/// The grid a station would add, by what he is looking for.
pub fn new_grid(a: Option<&CallAdvice>, f: &Filters) -> Option<String> {
    let g = a?.grid.as_ref()?;
    ((at_least(f, Looking::Grid) && g.have == "no")
        || (at_least(f, Looking::GridBand) && g.have == "other-band"))
        .then(|| g.g.clone())
}
pub const KEY_CQ_ONLY: &str = "digital.cqOnly";
pub const KEY_LOOKING: &str = "digital.looking";
pub const KEY_LONG_SHOTS: &str = "digital.longShots";
pub const KEY_HIDE_TAIL: &str = "digital.hideTail";
/// Remembered in this browser; the seven filters before 2026-12-15 are read once into the three.
pub fn stored_filters() -> Filters {
    let get = |k: &str| crate::util::local_get(k);
    let l = get(KEY_LOOKING).and_then(|s| Looking::parse(&s));
    let ls = get(KEY_LONG_SHOTS);
    let old = get("digital.minSnr");
    let looking = l.unwrap_or_else(|| {
        if get("digital.gridBand").as_deref() == Some("1") {
            Looking::GridBand
        } else if get("digital.gridOnly").as_deref() == Some("1") {
            Looking::Grid
        } else if get("digital.needOnly").as_deref() == Some("1") {
            Looking::Award
        } else {
            Looking::Any
        }
    });
    Filters {
        cq_only: get(KEY_CQ_ONLY).as_deref() == Some("1"),
        looking,
        long_shots: match ls {
            Some(v) => v == "1",
            None => !old.is_some_and(|o| o.trim().parse::<f64>().unwrap_or(f64::NAN) <= -25.0),
        },
        hide_tail: get(KEY_HIDE_TAIL).as_deref() == Some("1"),
    }
}
/// A station unlikely to answer: a chance under 25%, or with none yet, copied weaker than -17.
pub fn long_shot(d: &WDecode, a: Option<&CallAdvice>) -> bool {
    match a.and_then(|a| a.chance.as_ref()) {
        Some(c) => c.pct < LONG_SHOT_PCT,
        None => d.snr < LONG_SHOT_SNR,
    }
}
pub struct PassCtx<'a> {
    pub inst: &'a WInstance,
    pub awards: Awards<'a>,
    pub advice: Option<&'a DigitalAdvice>,
    pub action: Option<RowAction>,
}
/// Whether the band activity filters let a row through.
pub fn passes(d: &WDecode, f: &Filters, o: &PassCtx) -> bool {
    let a = o.advice.and_then(|a| a.calls.get(d.call()));
    if d.to_me {
        return true;
    }
    let dx = o
        .inst
        .status
        .as_ref()
        .map(|s| s.dx_call.as_str())
        .unwrap_or("");
    let is_dx = d.call.as_deref().is_some_and(|c| !c.is_empty()) && bare(d.call()) == bare(dx);
    // someone else's 73 or RR73 shows only once the station has sent its own grid on the air; the station being called still shows
    if is73(&last_of(&d.message))
        && (a.and_then(|a| a.grid.as_ref()).is_none() || f.hide_tail)
        && !is_dx
    {
        return false;
    }
    (!f.long_shots || !long_shot(d, a) || d.wspr.is_some() || rare(d, o) || is_dx)
        && (!f.cq_only
            || (d.cq && !worked_here(d) && d.not_for_me.as_deref().is_none_or(|s| s.is_empty()))
            || o.action == Some(RowAction::Tail)
            || o.action == Some(RowAction::Rescue))
        && (!seeking(f) || needs(d, f, o) || new_grid(a, f).is_some())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Call,
    Report,
    RReport,
    Rr73,
    K73,
}
fn kind_of(msg: &str) -> Kind {
    let last = last_of(msg);
    if rrep(&last) {
        Kind::RReport
    } else if is_plain_report(&last) {
        Kind::Report
    } else if last == "RR73" || last == "RRR" {
        Kind::Rr73
    } else if last == "73" {
        Kind::K73
    } else {
        Kind::Call
    }
}
fn done(k: Kind) -> f64 {
    match k {
        Kind::Call => 1.0,
        Kind::Report => 2.0,
        Kind::RReport => 3.0,
        Kind::Rr73 => 4.0,
        Kind::K73 => 5.0,
    }
}
fn sending(k: Kind) -> &'static str {
    match k {
        Kind::Call => "Calling",
        Kind::Report => "Sending your report",
        Kind::RReport => "Sending your report back",
        Kind::Rr73 => "Sending RR73",
        Kind::K73 => "Sending 73",
    }
}
fn waiting(k: Kind) -> &'static str {
    match k {
        Kind::Call => "Waiting for their answer",
        Kind::Report => "Waiting for their R-report",
        Kind::RReport => "Waiting for their RR73",
        Kind::Rr73 => "Waiting for their 73",
        Kind::K73 => "All done",
    }
}
fn then(k: Kind) -> &'static str {
    match k {
        Kind::Call => "Then your report goes back",
        Kind::Report => "Then RR73",
        Kind::RReport => "Then 73, and it is logged",
        Kind::Rr73 | Kind::K73 => "WSJT-X logs it",
    }
}

/// Where the contact stands from WSJT-X's own status, for when the server's advice has not said (or is not there).
pub fn local_qso(inst: &WInstance, tries_limit: i64, now: f64, first: i64) -> Option<QsoStrip> {
    let st = inst.status.as_ref()?;
    if !inst.online {
        return None;
    }
    let on = st.tx_enabled || st.transmitting;
    let msg = st.tx_message.trim().to_uppercase();
    let base = QsoStrip {
        instance: inst.id.clone(),
        tries: 0,
        tries_limit,
        since_ms: now,
        hears: None,
        rescue: None,
        can_log: false,
        ..Default::default()
    };
    if on && starts_cq(&msg) {
        return Some(QsoStrip {
            call: String::new(),
            stage: "cq".into(),
            step: 0.0,
            now: if st.transmitting {
                "Calling CQ".into()
            } else {
                "Listening for answers to your CQ".into()
            },
            next: "The first station to answer gets a report by itself".into(),
            ..base
        });
    }
    let call = bare(&st.dx_call);
    if call.is_empty() {
        return None;
    }
    let sent_to: Vec<&WSent> = inst
        .sent
        .iter()
        .filter(|x| words_of(&x.message).first() == Some(&call))
        .collect();
    let last_sent = sent_to.last().copied();
    let theirs = inst.decodes.iter().rev().find(|d| {
        d.to_me
            && !d.old()
            && bare(d.call()) == call
            && (inst.band.as_deref().is_none_or(|b| b.is_empty()) || d.band == inst.band)
    });
    let at = |s: Option<&str>| ms_opt(s);
    let age = |s: Option<&str>| {
        let a = now - at(s);
        if a.is_finite() { a } else { f64::INFINITY }
    };
    let heard = theirs.is_some_and(|t| age(Some(&t.at)) < 600_000.0);
    let tries = match &inst.tries {
        Some(t) if bare(&t.call) == call => t.n,
        _ => 0,
    };
    let p_ms = inst.period() * 1000.0;
    if on {
        if words_of(&msg).first() != Some(&call) {
            return None;
        }
        let k = kind_of(&msg);
        let sent = last_sent.is_some_and(|l| l.message.trim().to_uppercase() == msg);
        let stage = match k {
            Kind::Call => "calling",
            Kind::Report => "answered",
            Kind::RReport => "reports",
            _ => "rogers",
        };
        return Some(QsoStrip {
            tries_limit: if k == Kind::Call { first } else { tries_limit },
            call,
            tries,
            stage: stage.into(),
            step: if sent && !st.transmitting {
                done(k)
            } else {
                done(k) - 1.0
            },
            now: if st.transmitting {
                sending(k).into()
            } else if sent {
                waiting(k).into()
            } else {
                format!("{} in the next period", sending(k))
            },
            next: then(k).into(),
            ..base
        });
    }
    let last_sent = last_sent?;
    if age(last_sent.at.as_deref()) > 600_000.0 {
        return None;
    }
    if inst
        .logged
        .iter()
        .any(|l| bare(&l.call) == call && age(Some(&l.at)) < 600_000.0)
    {
        return None;
    }
    let k = kind_of(&last_sent.message);
    let quiet =
        age(last_sent.at.as_deref()).min(theirs.map(|t| age(Some(&t.at))).unwrap_or(f64::INFINITY));
    if k == Kind::K73 || theirs.is_some_and(|t| kind_of(&t.message) == Kind::K73) {
        return None;
    }
    // they came back after our last transmission and nothing is set to answer them: that is the moment to pick it up
    let back = heard
        && at(Some(&theirs.unwrap().at)) > at(last_sent.at.as_deref()) + 1000.0
        && age(Some(&theirs.unwrap().at)) > 1200.0
        && k != Kind::Call;
    // they went to someone else: the notice says so, and there is no contact left to show
    if k == Kind::Call {
        if let Some(n) = &inst.notice {
            if age(Some(&n.at)) < 60_000.0 && n.text.starts_with(&format!("{call} is working")) {
                return None;
            }
        }
    }
    if !back && quiet < 2.4 * p_ms {
        return Some(QsoStrip {
            call,
            tries,
            stage: if k == Kind::Call {
                "calling".into()
            } else {
                "reports".into()
            },
            step: done(k),
            now: waiting(k).into(),
            next: if inst.tries.as_ref().is_some_and(|t| t.stopped) {
                "TX is off. It comes back on by itself if they answer".into()
            } else {
                "TX is off".into()
            },
            ..base
        });
    }
    if !heard {
        return None; // a call nobody answered: that is a failed try, not a stalled contact
    }
    let t = theirs.unwrap();
    Some(QsoStrip {
        step: done(k).max(done(kind_of(&t.message))),
        now: if back && age(Some(&t.at)) < 90_000.0 {
            format!("{call} came back")
        } else {
            format!("{call} went quiet")
        },
        next: format!("Their last message: {}", t.message),
        rescue: Some(Rescue {
            seq: t.seq,
            message: t.message.clone(),
        }),
        call,
        tries,
        stage: "stalled".into(),
        ..base
    })
}

/// The strip to show: the server's when it is about the same contact, else what WSJT-X's status says now.
pub fn pick_qso(local: Option<QsoStrip>, advice: Option<QsoStrip>) -> Option<QsoStrip> {
    let Some(local) = local else { return advice };
    match advice {
        Some(a)
            if bare(&a.call) == bare(&local.call) && (a.stage == "cq") == (local.stage == "cq") =>
        {
            Some(a)
        }
        _ => Some(local),
    }
}

/// Stations calling us that are still waiting: not the one we are working, not one logged since it called.
pub fn waiting_callers(
    inst: &WInstance,
    busy: Option<&str>,
    max_ms: f64,
    now: f64,
) -> Vec<WCaller> {
    let (sent, on) = sent_to(inst);
    inst.callers
        .iter()
        .filter(|c| {
            let m = c.message.trim();
            let tail_word = m
                .rsplit_once(char::is_whitespace)
                .map(|(_, w)| w)
                .is_some_and(|w| {
                    (rrep(w) || w == "RR73" || w == "RRR" || w == "73")
                        && !still_asks(
                            &bare(&c.call),
                            w,
                            period_start(&c.utc, now),
                            now,
                            &sent,
                            on.as_deref(),
                        )
                });
            Some(bare(&c.call).as_str()) != busy
                && !tail_word
                && now - ms(&c.at) < max_ms
                && !inst
                    .logged
                    .iter()
                    .any(|l| bare(&l.call) == bare(&c.call) && l.at >= c.at)
        })
        .cloned()
        .collect()
}
/// The caller's newest message a click can answer: on this band only (a decode kept from another band is not it).
pub fn caller_decode(inst: &WInstance, call: &str, c: &RowCtx) -> Option<WDecode> {
    let band = inst.band.as_deref().filter(|b| !b.is_empty())?;
    inst.decodes
        .iter()
        .rev()
        .find(|x| {
            x.call() == call
                && x.to_me
                && !x.old()
                && x.band.as_deref() == Some(band)
                && inst
                    .band_since
                    .as_deref()
                    .is_none_or(|b| b.is_empty() || x.at.as_str() >= b)
                && row_action(x, c).is_some()
        })
        .cloned()
}

// ── chips ──
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowChip {
    pub text: String,
    pub cls: String,
    pub title: Option<String>,
    pub color: Option<String>,
    pub bg: Option<String>,
}
fn chip(text: &str, cls: &str, title: Option<&str>) -> RowChip {
    RowChip {
        text: text.into(),
        cls: cls.into(),
        title: title.map(String::from),
        color: None,
        bg: None,
    }
}
/// Evidence that a station itself can hear us.
pub fn can_hear(h: Option<&Hears>) -> bool {
    h.is_some_and(|h| h.kind == "them" || h.kind == "neighbor")
}
fn why_short(k: &str) -> &'static str {
    match k {
        "entity" => "New DXCC",
        "entity-band" => "New DXCC on this band",
        "entity-confirm" => "Unconfirmed DXCC",
        "state" => "New state",
        "state-confirm" => "Unconfirmed state",
        "grid" => "New grid",
        "grid-confirm" => "Unconfirmed grid",
        "grid-band-confirm" => "Unconfirmed grid on this band",
        "zone" => "New CQ zone",
        "call" => "Never contacted",
        _ => "",
    }
}
/// Award flags from the page's own data.
pub fn award_chips(d: &WDecode, state: Option<&str>, a: Awards) -> Vec<RowChip> {
    let Some(a) = a else { return vec![] };
    if d.call.as_deref().is_none_or(|c| c.is_empty()) {
        return vec![];
    }
    let mut out = vec![];
    if let Some(x) = d.dxcc.filter(|x| *x != 0) {
        let k = x.to_string();
        if !a.dxcc.worked.contains(&k) {
            out.push(chip(
                "New DXCC",
                "ss-tag ss-info",
                Some("A DXCC entity you have never worked"),
            ));
        } else if !a.dxcc.confirmed.contains(&k) {
            out.push(chip(
                "Unconfirmed DXCC",
                "ss-tag ss-warn",
                Some("Worked, but not yet confirmed on both LoTW and QRZ"),
            ));
        }
    }
    if let Some(s) = state.filter(|s| !s.is_empty()) {
        if !a.states.worked.iter().any(|x| x == s) {
            out.push(chip(
                &format!("New state: {s}"),
                "ss-tag ss-info",
                Some(&format!("Worked All States: {s} never worked")),
            ));
        } else if !a.states.confirmed.iter().any(|x| x == s) {
            out.push(chip(
                &format!("Unconfirmed state: {s}"),
                "ss-tag ss-warn",
                Some(&format!(
                    "Worked All States: {s} worked, not yet confirmed on both LoTW and QRZ"
                )),
            ));
        }
    }
    out
}
/// Which award a row names first: new DXCC, CQ zone, state, grid, then the rest as they come.
fn label_rank(t: &str) -> i32 {
    if t.starts_with("New DXCC") && !t["New DXCC".len()..].starts_with(" on ") {
        0
    } else if t.starts_with("New CQ zone") {
        1
    } else if t.starts_with("New state") {
        2
    } else if t.starts_with("New grid") {
        3
    } else {
        4
    }
}
/// "CQ DX only", "CQ AS only": a CQ for others, said on the chip.
fn for_others(d: &WDecode) -> String {
    let w = words_of(&d.message);
    if w.first().map(|s| s.as_str()) == Some("CQ") && w.len() > 2 {
        format!("CQ {} only", w[1])
    } else {
        "Not for you".into()
    }
}
pub struct ChipOpts<'a> {
    pub action: Option<RowAction>,
    pub working: Option<String>,
    pub state: Option<String>,
    pub awards: Awards<'a>,
    pub advice: Option<&'a CallAdvice>,
    /// A grid being looked for.
    pub grid: Option<String>,
    /// This is the station's newest row.
    pub newest: bool,
    /// One of your HamAlert triggers fired for this station: what it said.
    pub hamalert: Option<String>,
}
/// The chips of a row: "Tail" on a tail-end, then two at most, the chance of an answer and one reason; everything else is in the tooltip.
pub fn row_chips(d: &WDecode, o: &ChipOpts) -> (Vec<RowChip>, String) {
    let a = o.advice;
    let worked = worked_here(d) && !d.to_me;
    let mut more: Vec<String> = vec![];
    let awards = award_chips(d, o.state.as_deref(), o.awards);
    let mut tagged: Vec<RowChip> = match a {
        Some(a) => a
            .why
            .iter()
            .filter(|w| w.kind != "call")
            .map(|w| RowChip {
                text: w
                    .short
                    .clone()
                    .unwrap_or_else(|| why_short(&w.kind).to_string()),
                cls: if w.big {
                    "ss-tag ss-info".into()
                } else if w.weak.is_some() || w.kind == "entity-band" {
                    "ss-tag".into()
                } else {
                    "ss-tag ss-warn".into()
                },
                title: Some(w.text.clone()),
                color: w.weak.is_some().then(|| "var(--muted)".to_string()),
                bg: None,
            })
            .collect(),
        None => {
            let mut v = vec![];
            if d.needed.as_deref() == Some("entity") && !awards.iter().any(|x| x.text == "New DXCC")
            {
                v.push(chip(needed_label("entity"), "ss-tag ss-info", None));
            }
            v.extend(awards.clone());
            v
        }
    };
    if let (Some(g), false) = (&o.grid, worked) {
        tagged.retain(|t| !t.text.starts_with("New grid"));
        let other = a
            .and_then(|a| a.grid.as_ref())
            .is_some_and(|g| g.have == "other-band");
        let band = d.band.as_deref().unwrap_or("");
        tagged.push(chip(
            &format!(
                "New grid{}: {g}",
                if other && !band.is_empty() {
                    format!(" {}", band.to_lowercase())
                } else {
                    String::new()
                }
            ),
            "ss-tag ss-info",
            Some(&if other {
                format!("Grid {g}: contacted on other bands, not on this one")
            } else {
                format!("Grid {g}: never contacted")
            }),
        ));
    }
    tagged.sort_by_key(|t| label_rank(&t.text));
    // the tooltip: all there is to say
    if let Some(a) = a {
        if let Some(l) = &a.lotw {
            match l {
                None => more.push(
                    "Not on the list of LoTW users: a contact is unlikely to be confirmed there"
                        .into(),
                ),
                Some(l) => {
                    let old = crate::util::now_ms() - ms(&l.last) > 365.0 * 86_400_000.0;
                    more.push(if old {
                        format!("Last sent anything to LoTW on {}", l.last)
                    } else {
                        format!("Uses LoTW, last upload {}", l.last)
                    });
                }
            }
        }
        if let Some(h) = &a.hears {
            let mut c = h.text.chars();
            if let Some(f) = c.next() {
                more.push(format!("{}{}", f.to_uppercase(), c.as_str()));
            }
        }
        if a.missed != 0.0 {
            more.push(format!(
                "Your calls on this band in the last day that got no contact: {}",
                num(a.missed)
            ));
        }
        if let Some(w) = &a.worked {
            more.push(format!(
                "Contacted {} time{}, last {}{}",
                w.n,
                if w.n == 1 { "" } else { "s" },
                w.last.chars().take(10).collect::<String>(),
                if w.bands.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", w.bands.join(", ").to_lowercase())
                }
            ));
        } else if !worked {
            more.push("Never contacted".into());
        }
    }
    let lotw_null = a.is_some_and(|a| matches!(a.lotw, Some(None)));
    let reason: Option<RowChip> = if let Some(w) = &o.working {
        Some(RowChip {
            text: format!("→ working {w}"),
            cls: "ss-tag".into(),
            color: Some("var(--ink-2)".into()),
            bg: None,
            title: Some(format!("{} is now in a QSO with {w}", d.call())),
        })
    } else if let Some(n) = d.not_for_me.as_deref().filter(|s| !s.is_empty()) {
        Some(RowChip {
            text: for_others(d),
            cls: "ss-tag".into(),
            color: Some("var(--muted)".into()),
            bg: None,
            title: Some(n.into()),
        })
    } else if worked {
        Some(RowChip {
            text: "Already contacted".into(),
            cls: "ss-tag".into(),
            color: Some("var(--muted)".into()),
            bg: None,
            title: Some(format!("You have contacted {} on this band", d.call())),
        })
    } else {
        tagged.first().map(|t| {
            let mut t = t.clone();
            if lotw_null && t.cls != "ss-tag" {
                t.text = format!("{} · no LoTW", t.text);
            }
            // blue is for what is needed; a lesser reason is only said
            if t.cls == "ss-tag ss-warn" {
                t.cls = "ss-tag".into();
            }
            t
        })
    };
    let ch = a.and_then(|a| a.chance.as_ref()).filter(|_| {
        !d.to_me
            && o.action.is_some()
            && !worked
            && d.not_for_me.as_deref().is_none_or(|s| s.is_empty())
    });
    let heard = ch.is_some()
        && a.and_then(|a| a.hears.as_ref())
            .is_some_and(|h| h.kind == "them");
    let odds: Option<RowChip> = ch.map(|c| RowChip {
        text: format!("{}%{}", num(c.pct), if heard { ", heard you" } else { "" }),
        cls: "ss-tag dg-odds".into(),
        color: None,
        bg: None,
        title: Some(c.why.clone()),
    });
    // `reason === tagged[0]` is never true in the React (reason is a copy), so the whole of `tagged` follows
    let mut title: Vec<String> = vec![];
    for c in odds.iter().chain(reason.iter()).chain(tagged.iter()) {
        title.push(c.title.clone().unwrap_or_else(|| c.text.clone()));
    }
    title.extend(more);
    // nothing to click, or an older row of the same station: no chips (the tooltip stays)
    let tail = (o.action == Some(RowAction::Tail)).then(|| chip("Tail", "ss-tag", None));
    // your own HamAlert trigger: flagged on the station's newest row, whatever else is said
    let ham = o.hamalert.as_ref().map(|t| {
        let words = format!("Your HamAlert alert: {t}");
        title.insert(0, words.clone());
        chip("HamAlert", "ss-tag ss-info", Some(&words))
    });
    let mut shown: Vec<RowChip> = if (o.action.is_some() || d.to_me) && o.newest {
        tail.into_iter().chain(odds).chain(reason).collect()
    } else {
        vec![]
    };
    if let Some(h) = ham.filter(|_| o.newest) {
        shown.insert(0, h);
    }
    (shown, title.join("\n"))
}

/// How a try went, with the station named: "DL1ZZB: answered someone else."
pub fn try_text(call: &str, text: &str) -> String {
    if text.to_uppercase().contains(&call.to_uppercase()) {
        text.into()
    } else {
        format!("{call}: {text}")
    }
}
/// "for 2 min", "for over an hour": never a raw count of seconds.
pub fn for_about(s: f64) -> String {
    if s < 90.0 {
        "for a minute".into()
    } else if s < 3600.0 {
        format!("for {} min", (s / 60.0).round())
    } else if s < 7200.0 {
        "for over an hour".into()
    } else {
        "for hours".into()
    }
}
/// The toast when Enable Tx comes on: what the server asked WSJT-X to send in the last minute, else nothing named.
pub fn tx_enabled_text(asked: Option<&WAsked>, now: f64) -> String {
    let x = asked.filter(|a| now - ms(&a.at) < 60_000.0);
    match x {
        Some(a) if a.cq => "TX enabled: calling CQ.".into(),
        Some(WAsked { call: Some(c), .. }) if !c.is_empty() => format!("TX enabled for {c}."),
        _ => "TX enabled.".into(),
    }
}

/// "050915" -> "05:09:15"
pub fn fmt_utc(u: &str) -> String {
    if u.len() == 6 && u.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}:{}:{}", &u[..2], &u[2..4], &u[4..])
    } else {
        u.to_string()
    }
}
/// 1234 -> "1,234" (toLocaleString('en-US') on a whole number)
pub fn commas(x: f64) -> String {
    let neg = x < 0.0;
    let s = format!("{}", x.abs().round() as i64);
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if neg { format!("-{out}") } else { out }
}
/// The last four periods on this band, ours (we transmitted, so decoded nothing) included, oldest first. A station
/// worked from where it is now on this band is never listed, whatever the filters.
pub fn recent_periods(inst: &WInstance) -> (Vec<String>, Vec<WDecode>, Vec<WSent>) {
    let since = inst
        .band_since
        .as_deref()
        .map(ms)
        .filter(|s| s.is_finite())
        .unwrap_or(0.0);
    let dx = inst.status.as_ref().map(|s| s.dx_call.as_str());
    let on: Vec<&WDecode> = inst
        .decodes
        .iter()
        .filter(|d| !d.dupe && !unknown_caller(d, dx) && (since == 0.0 || ms(&d.at) >= since))
        .collect();
    let sent: Vec<&WSent> = inst
        .sent
        .iter()
        .filter(|x| since == 0.0 || x.at.is_none() || ms(x.at.as_deref().unwrap()) >= since)
        .collect();
    let mut uniq: Vec<String> = vec![];
    for u in on
        .iter()
        .map(|d| d.utc.clone())
        .chain(sent.iter().map(|x| x.utc.clone()))
    {
        if !uniq.contains(&u) {
            uniq.push(u);
        }
    }
    let now = now_ms();
    uniq.sort_by(|a, b| {
        period_start(a, now)
            .partial_cmp(&period_start(b, now))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let periods: Vec<String> = if uniq.len() > 4 {
        uniq[uniq.len() - 4..].to_vec()
    } else {
        uniq
    };
    let recent = on
        .into_iter()
        .filter(|d| periods.contains(&d.utc))
        .cloned()
        .collect();
    let sent = sent
        .into_iter()
        .filter(|x| periods.contains(&x.utc))
        .cloned()
        .collect();
    (periods, recent, sent)
}

// ── the list holds still ──
/// A row in its place: `tall` is the two-line card of a phone, fixed when the row comes in, so no row changes height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub seq: i64,
    pub tall: bool,
}
/// One period as the list would show it now.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Want {
    pub u: String,
    /// The rows the filters pass, best first.
    pub rows: Vec<Place>,
    /// Every decode of the period still on the page, whatever the filters say.
    pub there: Vec<i64>,
    /// How many of our own transmissions it holds.
    pub sent: usize,
}
/// One period as the list shows it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Laid {
    pub u: String,
    pub rows: Vec<Place>,
    pub sent: usize,
}
/// All of it in the order wanted now.
pub fn lay_out(want: &[Want]) -> Vec<Laid> {
    want.iter()
        .filter(|w| !w.rows.is_empty() || w.sent > 0)
        .map(|w| Laid {
            u: w.u.clone(),
            rows: w.rows.clone(),
            sent: w.sent,
        })
        .collect()
}
/// A period with decodes that the list does not show yet has come in: the one moment the whole list is laid out anew.
pub fn arrived(old: &[Laid], want: &[Want]) -> bool {
    want.iter()
        .find(|w| !w.rows.is_empty())
        .is_some_and(|w| !old.iter().any(|o| o.u == w.u && !o.rows.is_empty()))
}
/// Until the next period comes in every row stays where it is: what is decoded late goes under its period, and a row
/// the filters would now hide waits for the next layout. Our own transmissions are not put in here either (see
/// `sent_since`).
pub fn settle(old: &[Laid], want: &[Want]) -> Vec<Laid> {
    old.iter()
        .filter_map(|o| {
            let w = want.iter().find(|w| w.u == o.u)?;
            let mut rows: Vec<Place> = o
                .rows
                .iter()
                .copied()
                .filter(|r| w.there.contains(&r.seq))
                .collect();
            for r in &w.rows {
                if !rows.iter().any(|x| x.seq == r.seq) {
                    rows.push(*r);
                }
            }
            let sent = o.sent.min(w.sent);
            (!rows.is_empty() || sent > 0).then(|| Laid {
                u: o.u.clone(),
                rows,
                sent,
            })
        })
        .collect()
}
/// Our newest transmission that the layout has no line for: the header of the newest period says it.
pub fn sent_since<'a>(laid: &[Laid], sent: &'a [WSent]) -> Option<&'a WSent> {
    let shown: usize = laid.iter().map(|l| l.sent).sum();
    (sent.len() > shown).then(|| sent.last()).flatten()
}

/// A station that answered our CQ and never sent a grid: the operator's own rule hides such calls ("no randoms",
/// 2026-12-17), but these followed his CQ, so they show in gray and a click answers them (his choice, 2027-01-02).
/// Nothing answers them by itself. Newest first.
pub fn gridless_callers(inst: &WInstance, max_ms: f64, now: f64) -> Vec<WDecode> {
    let p = inst.period() * 1000.0;
    let Some(band) = inst.band.as_deref().filter(|b| !b.is_empty()) else {
        return vec![];
    };
    let since = inst.band_since.as_deref().map(ms).filter(|s| s.is_finite());
    let cqs: Vec<f64> = inst
        .sent
        .iter()
        .filter(|s| starts_cq(&s.message.trim().to_uppercase()))
        .map(|s| period_start(&s.utc, now))
        .collect();
    let dx = bare(
        inst.status
            .as_ref()
            .map(|s| s.dx_call.as_str())
            .unwrap_or(""),
    );
    let mine: Vec<&WDecode> = inst
        .decodes
        .iter()
        .filter(|d| {
            d.to_me
                && d.no_grid
                && !d.dupe
                && !d.old()
                && d.call.as_deref().is_some_and(|c| !c.is_empty())
                && d.band.as_deref() == Some(band)
                && since.is_none_or(|s| ms(&d.at) >= s)
                && now - ms(&d.at) < max_ms
        })
        .collect();
    let mut out: Vec<WDecode> = vec![];
    for d in mine.iter().rev() {
        let c = bare(d.call());
        if c == dx || out.iter().any(|x| bare(x.call()) == c) {
            continue;
        }
        // one of its calls came in the two periods after a CQ of ours
        let answered_cq = mine.iter().filter(|x| bare(x.call()) == c).any(|x| {
            let at = period_start(&x.utc, now);
            cqs.iter().any(|q| at > *q && at - q < 2.5 * p)
        });
        if answered_cq {
            out.push((*d).clone());
        }
    }
    out
}

#[cfg(test)]
mod still_tests {
    use super::*;
    fn w(u: &str, rows: &[i64], there: &[i64], sent: usize) -> Want {
        Want {
            u: u.into(),
            rows: rows
                .iter()
                .map(|s| Place {
                    seq: *s,
                    tall: true,
                })
                .collect(),
            there: there.iter().chain(rows).copied().collect(),
            sent,
        }
    }
    fn seqs(l: &[Laid]) -> Vec<(String, Vec<i64>, usize)> {
        l.iter()
            .map(|g| (g.u.clone(), g.rows.iter().map(|r| r.seq).collect(), g.sent))
            .collect()
    }
    #[test]
    fn a_late_decode_goes_under_its_period_and_nothing_is_sorted_again() {
        let old = lay_out(&[w("15", &[3, 1, 2], &[], 0), w("00", &[9], &[], 0)]);
        let want = [w("15", &[7, 2, 3, 1], &[], 0), w("00", &[9], &[], 0)];
        assert!(!arrived(&old, &want));
        assert_eq!(
            seqs(&settle(&old, &want)),
            vec![
                ("15".into(), vec![3, 1, 2, 7], 0),
                ("00".into(), vec![9], 0)
            ]
        );
    }
    #[test]
    fn a_row_the_filters_drop_stays_until_the_next_period_and_a_cleared_one_goes() {
        let old = lay_out(&[w("15", &[3, 1, 2], &[], 0)]);
        assert_eq!(
            seqs(&settle(&old, &[w("15", &[2], &[3], 0)])),
            vec![("15".into(), vec![3, 2], 0)]
        );
        assert!(settle(&old, &[w("15", &[], &[], 0)]).is_empty());
        assert!(settle(&old, &[]).is_empty());
    }
    #[test]
    fn our_transmission_moves_nothing_until_the_next_period() {
        let old = lay_out(&[w("15", &[3], &[], 0)]);
        let want = [w("30", &[], &[], 1), w("15", &[3], &[], 0)];
        assert!(!arrived(&old, &want));
        let now = settle(&old, &want);
        assert_eq!(seqs(&now), vec![("15".into(), vec![3], 0)]);
        let sent = [WSent {
            utc: "30".into(),
            message: "K1ABC N0CALL DM79".into(),
            ..Default::default()
        }];
        assert!(sent_since(&now, &sent).is_some());
        let next = [
            w("45", &[8], &[], 0),
            w("30", &[], &[], 1),
            w("15", &[3], &[], 0),
        ];
        assert!(arrived(&now, &next));
        assert!(sent_since(&lay_out(&next), &sent).is_none());
    }
    #[test]
    fn the_first_rows_of_a_period_are_an_arrival() {
        assert!(arrived(&[], &[w("15", &[1], &[], 0)]));
        assert!(!arrived(&[], &[w("15", &[], &[], 1)]));
        assert!(!arrived(&[], &[]));
    }
}
