//! N0NBH solar and band conditions (hamqsl.com), refreshed hourly by the server: src/features/solar.ts (web/src/api/solar.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SolarBand {
    pub band: String,
    pub day: Option<String>,
    pub night: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SolarVhf {
    pub name: String,
    pub location: String,
    pub value: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Solar {
    pub updated: Option<String>,
    pub updated_text: String,
    pub error: Option<String>,
    pub stale: Option<String>,
    pub sfi: Option<f64>,
    pub a: Option<f64>,
    pub k: Option<f64>,
    pub xray: String,
    pub sunspots: Option<f64>,
    pub geomag_field: String,
    pub signal_noise: String,
    pub bands: Vec<SolarBand>,
    pub vhf: Vec<SolarVhf>,
}
pub async fn get_solar() -> ApiResult<Solar> {
    get("/api/solar").await
}
pub fn condition_cls(c: Option<&str>) -> &'static str {
    match c {
        Some("Good") => "ss-tag ss-good",
        Some("Poor") => "ss-tag ss-warn",
        _ => "ss-tag",
    }
}
pub fn vhf_label(v: &SolarVhf) -> String {
    let name = match v.name.as_str() {
        "vhf-aurora" => "Aurora".to_string(),
        "E-Skip" => "E-skip".into(),
        n => n.to_string(),
    };
    let mut loc = v
        .location
        .replace("northern_hemi", "northern hemisphere")
        .replace("north_america", "North America")
        .replace("europe", "Europe");
    // _6m at the end -> " 6 m"
    if let Some(i) = loc.rfind('_') {
        let tail = &loc[i + 1..];
        if tail.len() >= 2
            && tail.ends_with('m')
            && tail[..tail.len() - 1].chars().all(|c| c.is_ascii_digit())
        {
            loc = format!("{} {} m", &loc[..i], &tail[..tail.len() - 1]);
        }
    }
    format!("{name}, {}", loc.replace('_', " "))
}
/// "80m-40m" -> "80 m to 40 m", the one way every screen writes a band range.
pub fn band_range(b: &str) -> String {
    let mut out = String::new();
    let cs: Vec<char> = b.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        // digits, optional spaces, then m at a word end -> "N m"
        if cs[i].is_ascii_digit() {
            let mut j = i;
            while j < cs.len() && cs[j].is_ascii_digit() {
                j += 1;
            }
            let mut k = j;
            while k < cs.len() && cs[k].is_whitespace() {
                k += 1;
            }
            if k < cs.len()
                && (cs[k] == 'm' || cs[k] == 'M')
                && cs
                    .get(k + 1)
                    .map_or(true, |c| !c.is_alphanumeric() && *c != '_')
            {
                out.extend(&cs[i..j]);
                out.push_str(" m");
                i = k + 1;
                continue;
            }
            out.extend(&cs[i..j]);
            i = j;
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    match out.find('-') {
        Some(p) => {
            let (l, r) = out.split_at(p);
            format!("{} to {}", l.trim_end(), r[1..].trim_start())
        }
        None => out,
    }
}
