//! Everything the card manager knows, read once for a request: the contacts, the cards, the operator's marks, and what
//! the lookup cache (never the network) says of each station. Anything damaged in a row is passed over.

use crate::db::{self, QsoRow};
use crate::routes::feature::{Cx, R};
use crate::routes::lookup::{fcc_fields, home_call};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use w1giv_core::adif::iso_ms;
use w1giv_core::awards::US_STATES;
use w1giv_core::geo::{grid_to_lat_lon, path_to};
use w1giv_core::jsutil;
use w1giv_core::qsl::us_post;
use w1giv_core::qsl_card::{Address, Contact, moved};
use w1giv_core::qsl_who::{Facts, Judgement, LIMIT_DAYS, Mark, Unanswered, judge};

pub type Obj = Map<String, Value>;

#[derive(Clone)]
pub struct Q {
    pub row: QsoRow,
    pub fields: Obj,
    /// The licensed call (K1ABC for K1ABC/P).
    pub base: String,
    pub mode: String,
    pub dxcc: Option<i64>,
    pub entity: String,
    /// A US state of the fifty.
    pub state: Option<String>,
    /// Confirmed on LoTW or QRZ.
    pub confirmed: bool,
    /// Made by a station that is not an archive: what cards are suggested from.
    pub live: bool,
    /// Counts for Worked All States: made within 50 miles of the live station, whatever the profile.
    pub for_was: bool,
    /// Counts for DXCC: made by any profile in the live station's own entity.
    pub for_dxcc: bool,
    pub busted: bool,
    /// No state is logged, and the grid logged is far from home: (logged grid, home grid, home state). `state` is none
    /// then: the home state is not where the contact was made, and no list or award may count it.
    pub elsewhere: Option<(String, String, String)>,
}

#[derive(Clone, Default)]
pub struct Card {
    pub id: i64,
    pub qso_id: i64,
    pub extras: Vec<i64>,
    pub route: String,
    pub via: String,
    /// He emptied the manager by hand: none is put back.
    pub via_cleared: bool,
    pub reason: String,
    pub queued_at: Option<String>,
    pub sent_at: Option<String>,
    pub postage_cents: Option<i64>,
    pub rcvd_at: Option<String>,
    pub note: String,
    pub written_at: Option<String>,
    pub stamp: String,
    pub remark: Option<String>,
    pub verdict: String,
    pub no_reply: bool,
    /// The "PSE QSL VIA" boxes ticked by hand ("direct,lotw"); none: decided from the contacts.
    pub qsl_via: Option<String>,
    /// Mailing took a stamp from the count, and marked it written.
    pub took_stamp: bool,
    pub mail_wrote: bool,
    /// Theirs that answers this one came for another contact, so it is kept on a row of its own: (that row, its date).
    pub answer: Option<(i64, String)>,
    /// That row: it is shown as part of the card it answers.
    pub folded: bool,
    /// Taken away by the change under way (a card that only existed for a receipt since withdrawn).
    pub gone: bool,
}

impl Card {
    pub fn qsos(&self) -> impl Iterator<Item = i64> + '_ {
        std::iter::once(self.qso_id)
            .chain(self.extras.iter().copied().filter(|x| *x != self.qso_id))
    }
    /// The one stage a card is in: write (to be written), written (to be mailed), mailed (waiting), answered (ours went
    /// and theirs came), received (theirs only, none of ours owed), or none (an empty row, not a card). Every list and
    /// count of the page goes by this alone.
    pub fn state(&self) -> &'static str {
        let got = self.rcvd_at.is_some() || self.answer.is_some();
        match self.sent_at.is_some() {
            true if got => "answered",
            true => "mailed",
            // "no reply needed" is said of a card of theirs: without one it means nothing
            false if got && self.no_reply => "received",
            false if self.written_at.is_some() => "written",
            false if self.queued_at.is_some() => "write",
            false if got => "received",
            false => "none",
        }
    }
    /// The day theirs came.
    pub fn got_at(&self) -> Option<&String> {
        self.rcvd_at.as_ref().or(self.answer.as_ref().map(|a| &a.1))
    }
    /// Their card came first, and ours is still to go.
    pub fn owed(&self) -> bool {
        self.rcvd_at.is_some() && self.open()
    }
    /// Ours is still to go.
    pub fn open(&self) -> bool {
        matches!(self.state(), "write" | "written")
    }
}

/// What the cache and the license build say of a call.
#[derive(Default, Clone)]
pub struct Look {
    /// A provider answered for it at some time.
    pub looked: bool,
    pub qrz: Option<Obj>,
    pub raw: Option<Obj>,
    pub qrz_at: String,
    pub callook: Option<Obj>,
    pub fcc: Option<Obj>,
}

pub type Looks = Arc<HashMap<String, Look>>;

fn text(o: &Option<Obj>, k: &str) -> String {
    match o.as_ref().and_then(|o| o.get(k)) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

impl Look {
    pub fn sources(&self) -> [(&'static str, &Option<Obj>); 3] {
        [
            ("QRZ", &self.qrz),
            ("FCC", &self.fcc),
            ("callook", &self.callook),
        ]
    }
    /// The first that gives a field, by the lookup's own order.
    pub fn field(&self, k: &str) -> String {
        self.sources()
            .iter()
            .map(|(_, o)| text(o, k))
            .find(|v| !v.is_empty())
            .unwrap_or_default()
    }
    /// The mailing address, all from one provider, and which.
    pub fn address(&self) -> Option<(Address, &'static str)> {
        let (from, o) = self
            .sources()
            .into_iter()
            .find(|(_, o)| !text(o, "street").is_empty())?;
        let t = |k: &str| text(o, k);
        let name = if t("name").is_empty() {
            self.field("name")
        } else {
            t("name")
        };
        Some((
            Address {
                name,
                attn: t("attn"),
                street: t("street"),
                city: t("city"),
                state: t("state"),
                zip: t("zip"),
                country: t("country"),
            },
            from,
        ))
    }
    /// QRZ and the FCC (or callook) give a different state or ZIP.
    pub fn moved(&self) -> Option<String> {
        let other = if self.fcc.is_some() {
            &self.fcc
        } else {
            &self.callook
        };
        let (a, b) = (
            (text(&self.qrz, "state"), text(&self.qrz, "zip")),
            (text(other, "state"), text(other, "zip")),
        );
        if self.qrz.is_none() || !moved((&a.0, &a.1), (&b.0, &b.1)) {
            return None;
        }
        let say = |p: &(String, String)| format!("{} {}", p.0, p.1).trim().to_string();
        let who = if self.fcc.is_some() {
            "the FCC"
        } else {
            "callook"
        };
        Some(format!("QRZ says {}, {who} says {}", say(&a), say(&b)))
    }
    fn license_status(&self) -> Option<String> {
        let s = [
            text(&self.fcc, "licenseStatus"),
            text(&self.callook, "licenseStatus"),
        ]
        .into_iter()
        .find(|s| !s.is_empty())?;
        (s != "Active").then_some(s)
    }
}

#[derive(Clone)]
pub struct World {
    pub now: i64,
    /// `YYYY-MM-DD`.
    pub today: String,
    pub my_call: String,
    pub qsos: Vec<Q>,
    pub at: HashMap<i64, usize>,
    pub by_base: HashMap<String, Vec<usize>>,
    pub cards: Vec<Card>,
    pub card_of: HashMap<i64, usize>,
    pub cards_of_base: HashMap<String, Vec<usize>>,
    pub marks: HashMap<String, Mark>,
    /// (call, kind) to the time it ends.
    pub snoozes: HashMap<(String, String), String>,
    pub bios: HashMap<String, (String, Vec<String>)>,
    pub looks: Looks,
    /// Pictures that have their HEIC original beside them.
    pub originals: HashSet<i64>,
    /// (sent, received, cents) of cards whose contacts were all deleted.
    pub kept: Vec<(Option<String>, Option<String>, i64)>,
    /// Card to the contact their card came for.
    pub receipts: HashMap<i64, i64>,
    /// The contacts their card names, as he ticked them. None kept: a receipt from a picture, or from before.
    pub named: HashMap<i64, Vec<i64>>,
    /// Worked out before a change takes the log, for the stations it is about.
    pub briefs: HashMap<String, Brief>,
}

/// What a change records of a station.
#[derive(Clone)]
pub struct Brief {
    pub verdict: &'static str,
    pub manager: String,
    pub overseas: bool,
}

/// Hash all that `sqls` give into `h`. A table that is not there counts as empty.
pub(crate) fn digest(c: &rusqlite::Connection, h: &mut impl Hasher, sqls: &[&str]) {
    for sql in sqls {
        let Ok(mut st) = c.prepare_cached(sql) else {
            continue;
        };
        let columns = st.column_count();
        let Ok(mut rows) = st.query([]) else {
            continue;
        };
        sql.hash(h);
        while let Ok(Some(r)) = rows.next() {
            for i in 0..columns {
                use rusqlite::types::ValueRef as V;
                match r.get_ref(i) {
                    Ok(V::Integer(n)) => n.hash(h),
                    Ok(V::Real(f)) => f.to_bits().hash(h),
                    Ok(V::Text(t) | V::Blob(t)) => t.hash(h),
                    _ => 0u8.hash(h),
                }
            }
        }
    }
}

const CARD_TABLES: [&str; 9] = [
    "SELECT * FROM qsl_receipt_qsos",
    "SELECT * FROM qsl_cards",
    "SELECT * FROM qsl_card_qsos",
    "SELECT * FROM qsl_card_notes",
    "SELECT * FROM qsl_marks",
    "SELECT * FROM qsl_receipts",
    "SELECT * FROM qsl_snooze",
    "SELECT * FROM qsl_kept",
    "SELECT call, fetched_at, sentences FROM qsl_bio",
];
/// An answer is written with its time; its length says of one changed in place without reading it.
const LOOKUPS: &str = "SELECT call, source, at, found, octet_length(data) FROM lookup_cache";

/// A digest of everything a change may be based on (the log's contacts, the card tables, what is cached of stations).
pub fn stamp(c: &rusqlite::Connection) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    digest(
        c,
        &mut h,
        &[
            "SELECT id, station, call, band, mode, submode, ts, lotw_qsl, qrz_confirmed_at, fields FROM qsos",
            "SELECT id, card_id FROM qsl_scans",
            "SELECT * FROM qsl_files",
            LOOKUPS,
        ],
    );
    digest(c, &mut h, &CARD_TABLES);
    h.finish()
}

/// What was read last, kept while nothing it was read from has changed: reading it all takes a hundred times as long
/// as seeing that it is still so, and one page asks for it two or three times at once.
#[derive(Default)]
pub struct Kept {
    world: Mutex<Option<(u64, Arc<World>)>>,
    looks: Mutex<Option<(u64, Looks)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A digest of everything [`load`] reads, the time apart.
fn source(cx: &Cx) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    digest(
        cx.c(),
        &mut h,
        &[
            "SELECT * FROM qsos",
            LOOKUPS,
            "SELECT fetched_at FROM dxcc_cty",
        ],
    );
    digest(cx.c(), &mut h, &CARD_TABLES);
    format!("{:?}", cx.stations).hash(&mut h);
    cx.today().hash(&mut h);
    fcc_build(&fcc_dir(cx)).hash(&mut h);
    let mut kept: Vec<i64> = originals(cx).into_iter().collect();
    kept.sort_unstable();
    kept.hash(&mut h);
    h.finish()
}

/// How far the clock may move before what was kept takes the new time.
const SAME_TIME_MS: i64 = 60_000;

/// [`load`] for committed data, kept until something changes. Requests that come together wait for one reading.
pub fn shared(cx: &Cx) -> R<Arc<World>> {
    let mut kept = lock(&cx.app.qsl.kept.world);
    let from = source(cx);
    if let Some((k, w)) = kept.as_mut()
        && *k == from
    {
        if (0..SAME_TIME_MS).contains(&(cx.clock - w.now)) {
            return Ok(w.clone());
        }
        // the clock moved on: snoozes that ended go, the rest stays as it is
        if cx.clock > w.now
            && let Some(w) = Arc::get_mut(w)
        {
            w.now = cx.clock;
            w.today = iso(cx.clock).chars().take(10).collect();
            let now = iso(cx.clock);
            w.snoozes.retain(|_, until| *until > now);
            return Ok(kept.as_ref().map(|(_, w)| w.clone()).expect("just seen"));
        }
    }
    // the old one is not needed while the new one is made
    *kept = None;
    let w = Arc::new(load(cx)?);
    *kept = Some((from, w.clone()));
    Ok(w)
}

pub fn iso(ms: i64) -> String {
    w1giv_core::log::iso_from_ms(ms)
}

/// FCC answers, kept while the build stays the same (a list asks for thousands).
static FCC: LazyLock<Mutex<FccKept>> = LazyLock::new(Mutex::default);
/// The build it was read from, and the answers.
type FccKept = (String, HashMap<String, Option<Obj>>);
/// US states, then DXCC entities (with their name): the call whose card it was, and the day.
pub type Paper = (
    HashMap<String, (String, String)>,
    HashMap<i64, (String, String, String)>,
);

/// Which license build this server reads, if any.
pub fn build(app: &crate::state::AppState) -> Option<String> {
    fcc_build(&licences(app))
}

fn fcc_dir(cx: &Cx) -> String {
    licences(cx.app)
}

fn licences(app: &crate::state::AppState) -> String {
    jsutil::trim(app.settings.var("W1GIV_LICENSES_DIR").unwrap_or("")).to_string()
}

/// Which license build is installed; none without one.
fn fcc_build(dir: &str) -> Option<String> {
    if dir.is_empty() {
        return None;
    }
    std::fs::metadata(std::path::Path::new(dir).join("manifest.json"))
        .and_then(|m| m.modified())
        .map(|t| format!("{dir} {t:?}"))
        .ok()
}

fn fcc(dir: &str, call: &str) -> Option<Obj> {
    let stamp = fcc_build(dir)?;
    let mut g = FCC.lock().unwrap_or_else(|e| e.into_inner());
    if g.0 != stamp {
        *g = (stamp, HashMap::new());
    }
    g.1.entry(call.to_string())
        .or_insert_with(|| fcc_fields(dir, call))
        .clone()
}

fn object(text: &str) -> Obj {
    match jsutil::from_js::<Value>(text) {
        Ok(Value::Object(m)) => m,
        _ => Obj::new(),
    }
}

fn opt(r: &rusqlite::Row, k: &str) -> Option<String> {
    r.get_ref(k)
        .ok()
        .and_then(db::text)
        .filter(|s| !s.is_empty())
}

fn us_state(dxcc: Option<i64>, fields: &Obj) -> Option<String> {
    let st = fields
        .get("STATE")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_uppercase();
    match dxcc {
        Some(6) => Some("AK".into()),
        Some(110) => Some("HI".into()),
        // the District of Columbia counts as Maryland for Worked All States
        Some(291) if st == "DC" => Some("MD".into()),
        Some(291) => US_STATES.contains(&st.as_str()).then_some(st),
        _ => None,
    }
}

fn rows<T>(cx: &Cx, sql: &str, f: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>) -> R<Vec<T>> {
    let mut st = cx.c().prepare(sql)?;
    let out = st.query_map([], f)?.filter_map(Result::ok).collect();
    Ok(out)
}

/// Two grid squares further apart than neighbours are.
fn far_apart(logged: &str, home: &str) -> Option<(String, String)> {
    let four = |g: &str| g.trim().get(..4).map(str::to_uppercase);
    let (a, b) = (four(logged)?, four(home)?);
    let km = path_to(grid_to_lat_lon(&a)?, grid_to_lat_lon(&b)?).km;
    (km > 300.0).then_some((a, b))
}

/// (profiles within 50 miles of the live station, profiles in its DXCC entity): what counts for Worked All States
/// and for DXCC.
fn award_stations<'a>(
    all: &'a [w1giv_core::config::Station],
    here: Option<&'a w1giv_core::config::Station>,
) -> (HashSet<&'a str>, HashSet<&'a str>) {
    let Some(here) = here else {
        return Default::default();
    };
    let at = grid_to_lat_lon(&here.grid);
    let near = all
        .iter()
        .filter(|s| {
            s.id == here.id
                || at
                    .zip(grid_to_lat_lon(&s.grid))
                    .is_some_and(|(a, b)| path_to(a, b).km <= 80.4672)
        })
        .map(|s| s.id.as_str())
        .collect();
    let same = all
        .iter()
        .filter(|s| s.id == here.id || s.dxcc.0 == here.dxcc.0)
        .map(|s| s.id.as_str())
        .collect();
    (near, same)
}

/// What the cache and the license build say of every station; `us`: the calls the license build is read for. Kept like
/// [`shared`], on its own: a change to the cards or a new contact leaves the lookups as they were.
fn looks(cx: &Cx, us: &[&str]) -> R<Looks> {
    let dir = fcc_dir(cx);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    digest(cx.c(), &mut h, &[LOOKUPS]);
    us.hash(&mut h);
    fcc_build(&dir).hash(&mut h);
    let from = h.finish();
    let mut kept = lock(&cx.app.qsl.kept.looks);
    if let Some((k, l)) = kept.as_ref()
        && *k == from
    {
        return Ok(l.clone());
    }
    *kept = None;
    let mut looks: HashMap<String, Look> = HashMap::new();
    if db::has_table(cx.c(), "lookup_cache") {
        for (call, source, at, found, data) in rows(
            cx,
            "SELECT call, source, at, found, data FROM lookup_cache WHERE source IN ('qrz', 'callook')",
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )? {
            // an answer that cannot be read is a station not looked up, never one without an address
            let data = match (found, data) {
                (0, _) => None,
                (_, data) => match jsutil::from_js::<Value>(data.as_deref().unwrap_or("")) {
                    Ok(Value::Object(m)) => Some(m),
                    _ => continue,
                },
            };
            let l = looks.entry(call).or_default();
            l.looked = true;
            let Some(data) = data else { continue };
            let part = |k: &str| data.get(k).and_then(Value::as_object).cloned();
            if source == "qrz" {
                l.qrz = part("fields");
                l.raw = part("raw");
                l.qrz_at = at.chars().take(10).collect();
            } else {
                l.callook = part("fields");
            }
        }
    }
    for base in us {
        if let Some(f) = fcc(&dir, base) {
            let l = looks.entry(base.to_string()).or_default();
            l.looked = true;
            l.fcc = Some(f);
        }
    }
    let looks = Arc::new(looks);
    *kept = Some((from, looks.clone()));
    Ok(looks)
}

/// Pictures that have their HEIC original beside them.
fn originals(cx: &Cx) -> HashSet<i64> {
    std::fs::read_dir(cx.app.data_dir.join("qsl-files"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".heic")?.parse().ok())
        .collect()
}

/// Read everything anew, also what the transaction under way has written. A read of committed data takes [`shared`].
pub fn load(cx: &Cx) -> R<World> {
    let cty = cx.app.cty(cx.c());
    let now = cx.clock;
    let archive: HashSet<&str> = cx
        .stations
        .iter()
        .filter(|s| s.archive)
        .map(|s| s.id.as_str())
        .collect();
    let (home, scope) = w1giv_core::awards::award_scope(cx.stations, None, &cx.today());
    let scoped: Option<HashSet<String>> = home.map(|_| scope.dxcc.stations.into_iter().collect());
    let here = w1giv_core::stations::live_station(cx.stations, &cx.today()).or(cx.stations.first());
    let my_call = here.map_or(String::new(), |s| s.callsign.to_uppercase());
    let (near, same_entity) = award_stations(cx.stations, here);

    let mut resolved: HashMap<String, Option<(i64, String)>> = HashMap::new();
    let mut qsos = vec![];
    for row in rows(
        cx,
        "SELECT * FROM qsos ORDER BY ts DESC, id DESC",
        QsoRow::from_row,
    )? {
        let fields = object(&row.fields);
        let call = row.call.to_uppercase();
        let by_call = resolved
            .entry(call.clone())
            .or_insert_with(|| cty.resolve(&call).map(|r| (r.dxcc as i64, r.entity)));
        let logged = fields
            .get("DXCC")
            .and_then(Value::as_str)
            .map(jsutil::number)
            .filter(|n| *n > 0.0 && *n < 10_000.0)
            .map(|n| n as i64);
        let dxcc = logged.or_else(|| by_call.as_ref().map(|r| r.0));
        let country = fields
            .get("COUNTRY")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let entity = match by_call {
            Some((d, name)) if Some(*d) == dxcc => name.clone(),
            _ if !country.is_empty() => country,
            Some((_, name)) if logged.is_none() => name.clone(),
            _ => String::new(),
        };
        let live = !archive.contains(row.station.as_str())
            && scoped.as_ref().is_none_or(|s| s.contains(&row.station));
        qsos.push(Q {
            base: home_call(&call),
            mode: if row.submode.is_empty() {
                row.mode.clone()
            } else {
                row.submode.clone()
            },
            confirmed: row.lotw_qsl == 1
                || row
                    .qrz_confirmed_at
                    .as_deref()
                    .is_some_and(|x| !x.is_empty()),
            busted: fields.get("APP_W1GIV_BUSTED").and_then(Value::as_str) == Some("Y"),
            state: us_state(dxcc, &fields),
            dxcc,
            entity,
            live,
            // 60 m counts for neither (ARRL rules)
            for_was: near.contains(row.station.as_str()) && !row.band.eq_ignore_ascii_case("60M"),
            for_dxcc: same_entity.contains(row.station.as_str())
                && !row.band.eq_ignore_ascii_case("60M"),
            elsewhere: None,
            fields,
            row,
        });
    }
    let at: HashMap<i64, usize> = qsos
        .iter()
        .enumerate()
        .map(|(i, q)| (q.row.id, i))
        .collect();
    let mut by_base: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, q) in qsos.iter().enumerate() {
        if !q.busted {
            by_base.entry(q.base.clone()).or_default().push(i);
        }
    }

    let mut extras: HashMap<i64, Vec<i64>> = HashMap::new();
    for (card, qso) in rows(
        cx,
        "SELECT card_id, qso_id FROM qsl_card_qsos ORDER BY qso_id",
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )? {
        if at.contains_key(&qso) {
            extras.entry(card).or_default().push(qso);
        }
    }
    let mut cards = rows(
        cx,
        "SELECT c.*, n.written_at, n.stamp, n.remark, n.verdict, n.no_reply, n.qsl_via, n.took_stamp, n.mail_wrote, n.via_cleared FROM qsl_cards c LEFT JOIN qsl_card_notes n ON n.card_id = c.id ORDER BY c.id",
        |r| {
            Ok(Card {
                id: r.get("id")?,
                qso_id: r.get("qso_id")?,
                extras: vec![],
                route: opt(r, "route").unwrap_or_default(),
                via: opt(r, "via").unwrap_or_default(),
                via_cleared: r.get::<_, Option<i64>>("via_cleared").unwrap_or(None) == Some(1),
                reason: opt(r, "reason").unwrap_or_default(),
                queued_at: opt(r, "queued_at"),
                sent_at: opt(r, "sent_at"),
                postage_cents: r.get::<_, Option<i64>>("postage_cents").unwrap_or(None),
                rcvd_at: opt(r, "rcvd_at"),
                note: opt(r, "note").unwrap_or_default(),
                written_at: opt(r, "written_at"),
                stamp: opt(r, "stamp").unwrap_or_default(),
                remark: r.get_ref("remark").ok().and_then(db::text),
                verdict: opt(r, "verdict").unwrap_or_default(),
                no_reply: r.get::<_, Option<i64>>("no_reply").unwrap_or(None) == Some(1),
                qsl_via: r.get_ref("qsl_via").ok().and_then(db::text),
                took_stamp: r.get::<_, Option<i64>>("took_stamp").unwrap_or(None) == Some(1),
                mail_wrote: r.get::<_, Option<i64>>("mail_wrote").unwrap_or(None) == Some(1),
                answer: None,
                folded: false,
                gone: false,
            })
        },
    )?;
    cards.retain(|c| at.contains_key(&c.qso_id));
    let mut card_of = HashMap::new();
    let mut cards_of_base: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, c) in cards.iter_mut().enumerate() {
        c.extras = extras.remove(&c.id).unwrap_or_default();
        // a deleted contact's id may be used again: only the card's own station stays on it
        let main = &qsos[at[&c.qso_id]].base;
        c.extras
            .retain(|x| *x != c.qso_id && qsos[at[x]].base == *main);
        cards_of_base
            .entry(qsos[at[&c.qso_id]].base.clone())
            .or_default()
            .push(i);
    }
    // a card of its own beats being one of another's contacts, and any card beats an empty row
    for real in [false, true] {
        let some = || {
            let same = move |c: &&Card| (c.state() != "none") == real;
            cards.iter().enumerate().filter(move |(_, c)| same(c))
        };
        for (i, c) in some() {
            for q in &c.extras {
                card_of.insert(*q, i);
            }
        }
        for (i, c) in some() {
            card_of.insert(c.qso_id, i);
        }
    }

    let marks = rows(
        cx,
        "SELECT call, mark, reason, set_at FROM qsl_marks",
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                Mark {
                    yes: r.get::<_, String>(1)? != "no",
                    via: r
                        .get::<_, String>(1)?
                        .strip_prefix("via ")
                        .map(str::to_string),
                    reason: r.get(2)?,
                    date: r.get(3)?,
                },
            ))
        },
    )?
    .into_iter()
    .collect();
    let snoozes = rows(cx, "SELECT call, kind, until FROM qsl_snooze", |r| {
        Ok((
            (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
            r.get::<_, String>(2)?,
        ))
    })?
    .into_iter()
    .filter(|(_, until)| *until > iso(now))
    .collect();
    let bios = rows(cx, "SELECT call, fetched_at, sentences FROM qsl_bio", |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?
    .into_iter()
    // sentences that cannot be read are sentences not known: nothing is made of them
    .filter_map(|(call, at, s)| Some((call, (at, jsutil::from_js::<Vec<String>>(&s).ok()?))))
    .collect();

    let receipts = rows(cx, "SELECT card_id, qso_id FROM qsl_receipts", |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
    })?
    .into_iter()
    .collect();
    let mut named: HashMap<i64, Vec<i64>> = HashMap::new();
    for (card, qso) in rows(
        cx,
        "SELECT card_id, qso_id FROM qsl_receipt_qsos ORDER BY card_id, qso_id",
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )? {
        named.entry(card).or_default().push(qso);
    }
    // the license build is read for the calls that matter: US ones
    let mut us: Vec<&str> = by_base
        .iter()
        .filter(|(_, at)| {
            at.first()
                .and_then(|i| qsos[*i].dxcc)
                .is_some_and(|d| us_post(d as f64))
        })
        .map(|(base, _)| base.as_str())
        .collect();
    us.sort_unstable();
    let looks = looks(cx, &us)?;

    // a contact logged without a state takes the one the lookup gives for the same call at home
    for q in &mut qsos {
        if q.state.is_none() && q.dxcc == Some(291) && q.row.call.eq_ignore_ascii_case(&q.base) {
            q.state = looks
                .get(&q.base)
                .map(|l| l.field("state").trim().to_uppercase())
                .map(|s| if s == "DC" { "MD".into() } else { s })
                .filter(|s| US_STATES.contains(&s.as_str()));
            q.elsewhere = q.state.as_ref().and_then(|s| {
                let (logged, home) = far_apart(
                    &q.row.full_fields().get("GRIDSQUARE").cloned()?,
                    &looks.get(&q.base)?.field("grid"),
                )?;
                Some((logged, home, s.clone()))
            });
            if q.elsewhere.is_some() {
                q.state = None;
            }
        }
    }
    let mut w = World {
        now,
        today: iso(now).chars().take(10).collect(),
        my_call,
        qsos,
        at,
        by_base,
        cards,
        card_of,
        cards_of_base,
        marks,
        snoozes,
        bios,
        looks,
        originals: originals(cx),
        receipts,
        named,
        kept: rows(
            cx,
            "SELECT sent_at, rcvd_at, postage_cents FROM qsl_kept",
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                ))
            },
        )?,
        briefs: HashMap::new(),
    };
    w.settle();
    Ok(w)
}

/// What is known of one station.
pub struct Station<'a> {
    pub call: String,
    pub look: Option<&'a Look>,
    pub judgement: Judgement,
    pub moved: Option<String>,
    /// Where the card goes: the manager's when there is one.
    pub mail_to: String,
    pub address: Option<(Address, &'static str)>,
    /// None: not looked up yet.
    pub address_found: Option<bool>,
    /// The card needs an international stamp.
    pub overseas: bool,
    /// The FCC licence is not active.
    pub licence: Option<String>,
}

pub struct Destination {
    pub to: String,
    pub looked: bool,
    pub address: Option<(Address, &'static str)>,
    /// The card needs an international stamp.
    pub overseas: bool,
}

/// A country as an address writes it that takes US postage.
fn us_country(c: &str) -> bool {
    let c: String = c
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    matches!(
        c.as_str(),
        "us" | "usa"
            | "unitedstates"
            | "unitedstatesofamerica"
            | "alaska"
            | "hawaii"
            | "puertorico"
            | "guam"
            | "virginislands"
            | "usvirginislands"
            | "americansamoa"
            | "northernmarianaislands"
    )
}

/// Whether a card to `to` needs an international stamp. It goes where the address says: its country, else the home
/// call's (a station met portable abroad or at home is written to where it lives).
pub fn posts_abroad(
    to: &str,
    address: Option<&(Address, &'static str)>,
    cty: &w1giv_core::dxcc::Cty,
    contact: Option<i64>,
) -> bool {
    if let Some((a, from)) = address {
        let country = a.country.trim();
        if !country.is_empty() {
            return !us_country(country);
        }
        // the FCC's and callook's are licensees' own addresses
        if *from != "QRZ" {
            return false;
        }
    }
    match cty.resolve(to) {
        Some(r) => !us_post(r.dxcc),
        None => contact.is_some_and(|d| !us_post(d as f64)),
    }
}

impl World {
    pub fn q(&self, id: i64) -> Option<&Q> {
        self.at.get(&id).map(|i| &self.qsos[*i])
    }

    /// The contacts with a station, newest first; `live` only those of stations that are not archives.
    pub fn contacts(&self, base: &str, live: bool) -> Vec<&Q> {
        self.by_base
            .get(base)
            .into_iter()
            .flatten()
            .map(|i| &self.qsos[*i])
            .filter(|q| q.live || !live)
            .collect()
    }

    pub fn contact(q: &Q) -> Contact {
        Contact {
            id: q.row.id,
            ts: q.row.ts.clone(),
            band: q.row.band.clone(),
            mode: q.mode.clone(),
            confirmed: q.confirmed,
        }
    }

    pub fn cards_of(&self, base: &str) -> impl Iterator<Item = &Card> {
        self.cards_of_base
            .get(base)
            .into_iter()
            .flatten()
            .map(|i| &self.cards[*i])
    }

    pub fn station(&self, base: &str, cty: &w1giv_core::dxcc::Cty) -> Station<'_> {
        let look = self.looks.get(base);
        let dxcc = self.contacts(base, false).first().and_then(|q| q.dxcc);
        let own = look.and_then(|l| l.address());
        let cards: Vec<&Card> = self.cards_of(base).collect();
        let paper = cards.iter().filter_map(|c| c.rcvd_at.clone()).max();
        let unanswered = cards
            .iter()
            .filter(|c| c.got_at().is_none())
            .filter_map(|c| {
                let sent = c.sent_at.as_ref()?;
                let t = iso_ms(sent)?;
                Some(Unanswered {
                    mailed: sent.chars().take(10).collect(),
                    days: (self.now - t) / 86_400_000,
                    overseas: self.far(c),
                })
            })
            .max_by_key(|u| u.days);
        let raw = |k: &str| {
            look.and_then(|l| l.raw.as_ref())
                .and_then(|r| r.get(k))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let qrz_at = look.map(|l| l.qrz_at.clone()).unwrap_or_default();
        let bio = self.bios.get(base);
        let has_own_address = own.is_some();
        let facts = Facts {
            call: base.to_string(),
            mark: self.marks.get(base).cloned(),
            paper_from_them: paper.map(|p| p.chars().take(10).collect()),
            qslmgr: raw("qslmgr").map(|w| (w, qrz_at.clone())),
            bio: bio.map(|b| b.1.clone()).unwrap_or_default(),
            bio_date: bio.map(|b| b.0.chars().take(10).collect()),
            mqsl: match raw("mqsl")
                .unwrap_or_default()
                .trim()
                .to_uppercase()
                .as_str()
            {
                "1" | "Y" => Some(true),
                "0" | "N" => Some(false),
                _ => None,
            },
            unanswered,
            has_address: look.filter(|l| l.looked).map(|_| has_own_address),
            license_status: look.and_then(|l| l.license_status()),
            logged_via: self.contacts(base, false).iter().find_map(|q| {
                let v = q.fields.get("QSL_VIA")?.as_str()?.trim();
                (!v.is_empty()).then(|| (v.to_string(), q.row.ts.chars().take(10).collect()))
            }),
        };
        let judgement = judge(&facts);
        let mail_to = judgement
            .manager
            .clone()
            .unwrap_or_else(|| base.to_string());
        let target = self.looks.get(&mail_to);
        let address = target.and_then(|l| l.address());
        let overseas = posts_abroad(
            &mail_to,
            address.as_ref(),
            cty,
            dxcc.filter(|_| mail_to == base),
        );
        Station {
            call: base.to_string(),
            look,
            moved: look.and_then(|l| l.moved()),
            licence: look.and_then(|l| l.license_status()),
            address_found: target.filter(|l| l.looked).map(|_| address.is_some()),
            address,
            judgement,
            mail_to,
            overseas,
        }
    }

    /// Who a card goes to, and so its address and postage. The one place that decides it: the manager written on the
    /// card; nobody else when he emptied that by hand; else the manager their words name.
    pub fn destination(
        &self,
        c: &Card,
        base: &str,
        named: &str,
        cty: &w1giv_core::dxcc::Cty,
    ) -> Destination {
        let to = if !c.via.is_empty() {
            c.via.clone()
        } else if c.via_cleared || named.is_empty() {
            base.to_string()
        } else {
            named.to_string()
        };
        let target = self.looks.get(&to);
        let address = target.and_then(|l| l.address());
        let contact = self.contacts(base, false).first().and_then(|q| q.dxcc);
        let overseas = posts_abroad(&to, address.as_ref(), cty, contact.filter(|_| to == base));
        Destination {
            looked: target.is_some_and(|l| l.looked),
            to,
            address,
            overseas,
        }
    }

    /// The verdict is words and patterns: work it out for these before the log is taken.
    pub fn prepare(&mut self, bases: &[String], cty: &w1giv_core::dxcc::Cty) {
        for b in bases {
            if !self.briefs.contains_key(b) {
                let brief = self.work_out(b, cty);
                self.briefs.insert(b.clone(), brief);
            }
        }
    }

    fn work_out(&self, base: &str, cty: &w1giv_core::dxcc::Cty) -> Brief {
        let s = self.station(base, cty);
        Brief {
            verdict: s.judgement.verdict.id(),
            manager: s.judgement.manager.clone().unwrap_or_default(),
            overseas: s.overseas,
        }
    }

    pub fn brief(&self, base: &str, cty: &w1giv_core::dxcc::Cty) -> Brief {
        match self.briefs.get(base) {
            Some(b) => b.clone(),
            None => self.work_out(base, cty),
        }
    }

    /// The contacts a received card confirms: the one their card came for, and those on ours made from the same
    /// place (one card names one place).
    pub fn confirms(&self, c: &Card) -> Vec<&Q> {
        // what he ticked off their card counts, and nothing else (a deleted contact's id may be used again)
        let base = self.q(c.qso_id).map(|q| q.base.as_str());
        let named: Vec<&Q> = self
            .named
            .get(&c.id)
            .into_iter()
            .flatten()
            .filter_map(|id| self.q(*id))
            .filter(|q| !q.busted && Some(q.base.as_str()) == base)
            .collect();
        if !named.is_empty() {
            return named;
        }
        let theirs = self
            .receipts
            .get(&c.id)
            .and_then(|id| self.q(*id))
            .or_else(|| self.q(c.qso_id));
        let Some(theirs) = theirs else { return vec![] };
        let mut out = vec![theirs];
        out.extend(c.qsos().filter_map(|id| self.q(id)).filter(|q| {
            q.row.id != theirs.row.id && q.state == theirs.state && q.dxcc == theirs.dxcc
        }));
        out.retain(|q| !q.busted);
        out
    }

    /// (US states, DXCC entities) a paper card has confirmed, each with the call that sent it.
    pub fn paper(&self) -> Paper {
        let mut states = HashMap::new();
        let mut countries = HashMap::new();
        let mut cards: Vec<&Card> = self.cards.iter().filter(|c| c.rcvd_at.is_some()).collect();
        cards.sort_by(|a, b| a.rcvd_at.cmp(&b.rcvd_at));
        for c in cards {
            let date: String = c
                .rcvd_at
                .as_deref()
                .unwrap_or("")
                .chars()
                .take(10)
                .collect();
            for q in self.confirms(c) {
                if let Some(s) = q.state.as_ref().filter(|_| q.for_was) {
                    states
                        .entry(s.clone())
                        .or_insert_with(|| (q.base.clone(), date.clone()));
                }
                if let Some(d) = q.dxcc.filter(|_| q.for_dxcc) {
                    countries
                        .entry(d)
                        .or_insert_with(|| (q.entity.clone(), q.base.clone(), date.clone()));
                }
            }
        }
        (states, countries)
    }

    /// A card of ours in the mail is answered by theirs from the same place that came since, whichever contact it
    /// names. The receipt stays with the contact named (that is what the log services are told), and the two are one
    /// card in every list.
    fn settle(&mut self) {
        let day = |t: &str| t.chars().take(10).collect::<String>();
        for of in self.cards_of_base.clone().into_values() {
            let mut ours: Vec<usize> = of
                .iter()
                .copied()
                .filter(|i| self.cards[*i].state() == "mailed")
                .collect();
            ours.sort_by(|a, b| self.cards[*a].sent_at.cmp(&self.cards[*b].sent_at));
            for i in ours {
                let place = self
                    .confirms(&self.cards[i])
                    .first()
                    .map(|q| (q.state.clone(), q.dxcc));
                let sent = self.cards[i].sent_at.as_deref().map(day);
                let theirs = of.iter().copied().find(|j| {
                    let c = &self.cards[*j];
                    !c.folded
                        && c.sent_at.is_none()
                        && c.written_at.is_none()
                        && c.rcvd_at.as_deref().map(day) >= sent
                        && place.is_some()
                        && self.confirms(c).first().map(|q| (q.state.clone(), q.dxcc)) == place
                });
                if let Some(j) = theirs {
                    self.cards[j].folded = true;
                    let at = self.cards[j].rcvd_at.clone().unwrap_or_default();
                    self.cards[i].answer = Some((self.cards[j].id, at));
                }
            }
        }
    }

    /// It went abroad: by the stamp put on it, and without one (the bureau, an old record) by the contact's country.
    pub fn far(&self, c: &Card) -> bool {
        match c.stamp.as_str() {
            "intl" => true,
            "us" => false,
            _ => self
                .q(c.qso_id)
                .and_then(|q| q.dxcc)
                .is_some_and(|d| !us_post(d as f64)),
        }
    }

    /// Days a mailed card is given to be answered: the one rule for "no answer", here and in the replies counted.
    pub fn limit(&self, c: &Card) -> i64 {
        if self.far(c) {
            LIMIT_DAYS.1
        } else {
            LIMIT_DAYS.0
        }
    }

    /// A card of ours that may still bring a paper card back: to be written, or mailed and not yet past the waiting
    /// time; never one to a station he has marked as not sending cards.
    pub fn on_its_way(&self, c: &Card) -> bool {
        let Some(q) = self.q(c.qso_id) else {
            return false;
        };
        if self.marks.get(&q.base).is_some_and(|m| !m.yes) {
            return false;
        }
        match c.state() {
            "write" | "written" => true,
            "mailed" => {
                let limit = self.limit(c);
                c.sent_at
                    .as_deref()
                    .and_then(iso_ms)
                    .is_some_and(|t| (self.now - t) / 86_400_000 < limit)
            }
            _ => false,
        }
    }

    /// DXCC entities confirmed at all, by a contact from any of his stations: LoTW, QRZ or a paper card.
    pub fn confirmed_anywhere(&self) -> HashSet<i64> {
        let mut out: HashSet<i64> = self
            .qsos
            .iter()
            .filter(|q| !q.busted && q.confirmed)
            .filter_map(|q| q.dxcc)
            .collect();
        out.extend(self.paper().1.keys().copied());
        out
    }
}
