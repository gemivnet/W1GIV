//! Station performance (src/features/perf.ts): antenna variants, what is being collected, and comparisons judged against
//! the neighbors (web/src/api/perf.ts).
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Variant {
    pub id: i64,
    pub station: String,
    pub antenna_id: Option<i64>,
    pub name: String,
    pub details: String,
    pub bands: Vec<String>,
    pub effective: String,
    pub notes: String,
    pub until: Option<String>,
    pub current: bool,
}
/// Standing against the neighbors, with its evidence. `ok` false: too few neighbors or hours for a number.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Judged {
    pub db: Option<f64>,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub pct: Option<f64>,
    pub word: Option<String>,
    pub ok: bool,
    pub pairs: i64,
    pub neighbors: Vec<String>,
    pub hours: i64,
    pub receivers: i64,
    pub needed: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Change {
    pub change: Option<f64>,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub word: Option<String>,
    pub neighbors: Vec<String>,
    pub bands: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Power {
    pub measured: i64,
    pub set_only: i64,
    pub none: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TxStats {
    pub minutes: Option<f64>,
    pub watts: Option<f64>,
    pub fwd: Option<f64>,
    pub swr: Option<f64>,
    pub swr_peak: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CompareSide {
    pub psk: Judged,
    pub wspr: Judged,
    pub rx: Judged,
    pub tx: TxStats,
    #[serde(rename = "psk_")]
    pub psk_: HeardS,
    #[serde(rename = "rbn")]
    pub rbn: HeardS,
    #[serde(rename = "wspr_")]
    pub wspr_: HeardS,
    #[serde(rename = "rx_")]
    pub rx_: HeardS,
    pub qsos: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeardS {
    pub stations: i64,
    pub median_snr100_w: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Solar {
    pub sfi: Option<f64>,
    #[serde(rename = "kMax")]
    pub k_max: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Side {
    pub solar: Solar,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Changes {
    pub psk: Change,
    pub wspr: Change,
    pub rx: Change,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CmpBand {
    pub band: String,
    pub a: CompareSide,
    pub b: CompareSide,
    pub change: Changes,
    pub same_hours: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Compare {
    pub a: Side,
    pub b: Side,
    pub bands: Vec<CmpBand>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Day {
    pub day: String,
    pub source: String,
    pub tx: Judged,
    pub rx: Judged,
    pub tx_minutes: f64,
    pub watts: Option<f64>,
    pub swr: Option<f64>,
    pub qsos: f64,
    pub heard_by: f64,
    pub sfi: Option<f64>,
    pub k_max: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DailyReply {
    pub days: Vec<Day>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Dist {
    pub key: String,
    pub label: String,
    pub tx: Judged,
    pub rx: Judged,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Sector {
    pub sector: String,
    pub tx: Judged,
    pub rx: Judged,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Previous {
    pub label: String,
    pub source: String,
    pub tx: Change,
    pub near: Change,
    pub far: Change,
    pub rx: Change,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct BandScore {
    pub band: String,
    pub source: String,
    pub tx: Judged,
    pub rx: Judged,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Unplaced {
    pub tx: i64,
    pub rx: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Scorecard {
    pub source: String,
    pub tx: Judged,
    pub psk: Judged,
    pub wspr: Judged,
    pub rx: Judged,
    pub power: Power,
    pub distance: Vec<Dist>,
    pub unplaced: Unplaced,
    pub sectors: Vec<Sector>,
    pub previous: Option<Previous>,
    pub bands: Vec<BandScore>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SourceStatus {
    pub source: String,
    pub rows: f64,
    pub last: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StatusReply {
    pub sources: Vec<SourceStatus>,
}

pub async fn variants() -> ApiResult<Vec<Variant>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct R {
        variants: Vec<Variant>,
    }
    Ok(get::<R>("/api/perf/variants").await?.variants)
}
pub async fn add_variant(v: &Value) -> ApiResult<Value> {
    post("/api/perf/variants", v).await
}
pub async fn save_variant(id: i64, v: &Value) -> ApiResult<Value> {
    put(&format!("/api/perf/variants/{id}"), v).await
}
pub async fn delete_variant(id: i64) -> ApiResult<Value> {
    delete(&format!("/api/perf/variants/{id}")).await
}
pub async fn status() -> ApiResult<StatusReply> {
    get("/api/perf/status").await
}
pub async fn compare(a: &str, b: &str) -> ApiResult<Compare> {
    get(&format!("/api/perf/compare?a={}&b={}", enc(a), enc(b))).await
}
pub async fn score(p: &str, band: &str) -> ApiResult<Scorecard> {
    get(&format!(
        "/api/perf/score?p={}{}",
        enc(p),
        if band.is_empty() {
            String::new()
        } else {
            format!("&band={}", enc(band))
        }
    ))
    .await
}
pub async fn daily(band: &str, days: i64) -> ApiResult<DailyReply> {
    get(&format!("/api/perf/daily?band={}&days={days}", enc(band))).await
}

fn js(x: f64) -> String {
    format!("{x}")
}
pub fn sdb(x: Option<f64>, unit: &str) -> String {
    match x {
        None => "–".into(),
        Some(x) => format!("{}{}{unit}", if x > 0.0 { "+" } else { "" }, js(x)),
    }
}
pub fn standing(w: &Option<String>) -> &'static str {
    match w.as_deref() {
        Some("ahead") => "Stronger than your neighbors",
        Some("behind") => "Weaker than your neighbors",
        Some("even") => "Even with your neighbors",
        _ => "No clear difference from your neighbors yet",
    }
}
pub fn not_enough(j: &Judged) -> String {
    if j.pairs == 0 {
        return "No comparisons yet.".into();
    }
    let n = j.neighbors.len() as i64;
    let pl = |x: i64| if x == 1 { "" } else { "s" };
    let mut more: Vec<String> = vec![];
    if n < 6 {
        more.push(format!("{} more neighbor{}", 6 - n, pl(6 - n)));
    }
    if j.hours < 3 {
        more.push(format!("{} more hour{}", 3 - j.hours, pl(3 - j.hours)));
    }
    if let Some(nd) = j.needed.filter(|x| *x != 0) {
        more.push(format!("{nd} more comparison{}", pl(nd)));
    }
    format!(
        "Not enough yet: {} comparison{}, {n} neighbor{}, {} hour{}{}",
        j.pairs,
        pl(j.pairs),
        pl(n),
        j.hours,
        pl(j.hours),
        if more.is_empty() {
            ".".to_string()
        } else {
            format!(". Needs {}.", more.join(", "))
        }
    )
}
pub fn evidence(j: &Judged) -> String {
    format!(
        "{} comparisons · {} hours · {} stations · vs {}{}",
        j.pairs,
        j.hours,
        j.receivers,
        j.neighbors
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
        if j.neighbors.len() > 6 {
            format!(" and {} more", j.neighbors.len() - 6)
        } else {
            String::new()
        }
    )
}
/// Plain words for a change between two periods: (text, tone good|bad|none).
pub fn verdict(s: &Change) -> (String, &'static str) {
    let Some(ch) = s.change else {
        return ("No neighbor heard in both periods yet".into(), "none");
    };
    let sg = |x: f64| format!("{}{}", if x > 0.0 { "+" } else { "" }, js(x));
    let v = format!("{} dB", sg(ch));
    let pl = if s.neighbors.len() == 1 { "" } else { "s" };
    let (Some(lo), Some(hi), Some(w)) = (s.lo, s.hi, s.word.as_deref()) else {
        return (
            format!(
                "{v}, from {} neighbor{pl} in both periods: too few to tell",
                s.neighbors.len()
            ),
            "none",
        );
    };
    let range = format!(
        "95% range {} to {}, {} neighbors",
        sg(lo),
        sg(hi),
        s.neighbors.len()
    );
    match w {
        "ahead" => (
            format!("Better by {} ({range})", v.replacen('+', "", 1)),
            "good",
        ),
        "behind" => (
            format!("Worse by {} ({range})", v.replacen('-', "", 1)),
            "bad",
        ),
        "even" => (format!("The same within 1 dB ({range})"), "none"),
        _ => (format!("No clear difference: {v} ({range})"), "none"),
    }
}
