//! The live spot feed (DX cluster, POTA, optional RBN) marked against the log: src/features/spots.ts (web/src/api/spots.ts).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SpotNeed {
    pub award: String,
    pub key: String,
    pub name: String,
    pub status: String,
    pub band: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spot {
    pub source: String,
    pub call: String,
    /** kHz */
    pub freq: f64,
    pub band: String,
    pub mode: String,
    pub spotter: String,
    pub time: String,
    pub comment: String,
    pub entity: Option<String>,
    pub park: Option<String>,
    pub park_name: Option<String>,
    pub location: Option<String>,
    pub snr: Option<f64>,
    pub wpm: Option<f64>,
    pub count: i64,
    pub needed: Option<String>,
    pub new_call: bool,
    pub sources: Vec<String>,
    pub state: Option<String>,
    pub state_from: Option<String>,
    pub awards: Option<Vec<SpotNeed>>,
    pub entity_known: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceStatus {
    pub enabled: bool,
    pub connected: bool,
    pub target: Option<String>,
    pub last_spot: Option<String>,
    pub last_error: Option<String>,
    pub since: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpotsStatus {
    pub sources: BTreeMap<String, SourceStatus>,
    pub spots: i64,
    pub last_spot: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeardBand {
    pub band: String,
    pub reporters: i64,
    pub farthest_km: Option<f64>,
    pub best_snr: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Heard {
    pub enabled: bool,
    pub connected: bool,
    pub minutes: i64,
    pub bands: Vec<HeardBand>,
}
#[derive(Clone, Debug, Default)]
pub struct SpotQuery {
    pub band: String,
    pub mode: String,
    pub source: Option<Vec<String>>,
    pub needed: bool,
    pub new_calls: bool,
    pub limit: i64,
    pub award: String,
    pub status: String,
}
impl SpotQuery {
    fn qs(&self, with_band: bool) -> String {
        let mut p: Vec<(&str, String)> = vec![];
        if with_band {
            p.push(("band", self.band.clone()));
        }
        p.push(("mode", self.mode.clone()));
        if let Some(s) = &self.source {
            p.push(("source", s.join(",")));
        }
        if self.needed {
            p.push(("needed", "true".into()));
        }
        if self.new_calls {
            p.push(("newcalls", "true".into()));
        }
        p.push(("award", self.award.clone()));
        p.push(("status", self.status.clone()));
        if with_band && self.limit > 0 {
            p.push(("limit", self.limit.to_string()));
        }
        query(&p)
    }
}
/// Newest first. `source: Some([])` returns nothing; None for every source.
pub async fn list(q: &SpotQuery) -> ApiResult<Vec<Spot>> {
    if q.source.as_ref().map_or(false, |s| s.is_empty()) {
        return Ok(vec![]);
    }
    get(&format!("/api/spots{}", q.qs(true))).await
}
pub async fn status() -> ApiResult<SpotsStatus> {
    get("/api/spots/status").await
}
pub async fn bands(q: &SpotQuery) -> ApiResult<BTreeMap<String, i64>> {
    if q.source.as_ref().map_or(false, |s| s.is_empty()) {
        return Ok(BTreeMap::new());
    }
    get(&format!("/api/spots/bands{}", q.qs(false))).await
}
pub async fn heard() -> ApiResult<Heard> {
    get("/api/spots/heard").await
}

/// 28495 kHz -> "28495.0 kHz".
pub fn spot_freq(khz: f64) -> String {
    format!("{khz:.1} kHz")
}

pub fn need_label(n: &SpotNeed) -> String {
    let bt = |b: &Option<String>| {
        b.as_ref()
            .map(|b| crate::util::band(b).replace(' ', ""))
            .unwrap_or_default()
    };
    if n.status == "new" {
        if n.award == "DXCC" {
            return if n.band.is_some() {
                format!("Country new on {}", bt(&n.band))
            } else {
                "New DXCC".into()
            };
        }
        return match n.award.as_str() {
            "WAS" => format!("New state {}", n.key),
            "WAZ" => format!("New zone {}", n.key),
            _ => format!("New grid {}", n.key),
        };
    }
    let what = match n.award.as_str() {
        "WAZ" => format!("Zone {}", n.key),
        "DXCC" => "DXCC".into(),
        _ => n.key.clone(),
    };
    format!(
        "{what} not confirmed{}",
        if n.award == "DXCC" && n.band.is_some() {
            format!(" on {}", bt(&n.band))
        } else {
            String::new()
        }
    )
}
pub fn need_text(n: &SpotNeed) -> String {
    let name = match n.award.as_str() {
        "WAS" => "Worked All States",
        "WAZ" => "Worked All Zones",
        a => a,
    };
    format!(
        "{name}: {}{}, {}",
        n.name,
        n.band
            .as_ref()
            .map(|_| format!(
                " on {}",
                crate::util::band(n.band.as_ref().unwrap()).replace(' ', "")
            ))
            .unwrap_or_default(),
        if n.status == "new" {
            "never worked"
        } else {
            "worked but not confirmed in LoTW"
        }
    )
}
pub struct Why {
    pub label: String,
    pub cls: &'static str,
    pub title: Option<String>,
}
/// Label and chip class for the Why column.
pub fn why(s: &Spot) -> Why {
    let pota = s.source == "pota";
    let title = s
        .awards
        .as_ref()
        .filter(|a| !a.is_empty())
        .map(|a| a.iter().map(need_text).collect::<Vec<_>>().join("\n"));
    let t = |label: String, cls: &'static str| Why {
        label,
        cls,
        title: title.clone(),
    };
    let aw = s.awards.as_deref().unwrap_or(&[]);
    if let Some(f) = aw
        .iter()
        .find(|n| n.status == "new" && (n.band.is_none() || n.award == "VUCC"))
    {
        return t(need_label(f), "ss-tag ss-info");
    }
    let needed = s.needed.as_deref();
    if needed == Some("entity") {
        return t("New one".into(), "ss-tag ss-info");
    }
    if let Some(u) = aw
        .iter()
        .find(|n| n.status == "unconfirmed" && n.band.is_none())
    {
        return t(need_label(u), "ss-tag ss-warn");
    }
    let plain_ok = pota && s.awards.is_none();
    match needed {
        Some("call") => {
            return t(
                "Never contacted".into(),
                if pota { "ss-tag ss-good" } else { "ss-tag" },
            );
        }
        Some("band") => {
            return t(
                "Country new on band".into(),
                if plain_ok { "ss-tag ss-good" } else { "ss-tag" },
            );
        }
        Some("grid") => return t("New grid".into(), "ss-tag ss-info"),
        Some("mode") => {
            return t(
                "New mode".into(),
                if plain_ok { "ss-tag ss-good" } else { "ss-tag" },
            );
        }
        _ => {}
    }
    if let Some(f) = aw.first() {
        return t(need_label(f), "ss-tag ss-warn");
    }
    if s.new_call {
        return Why {
            label: "Never contacted".into(),
            cls: if pota { "ss-tag ss-good" } else { "ss-tag" },
            title: None,
        };
    }
    if s.entity_known == Some(true) {
        return Why {
            label: "Confirmed".into(),
            cls: "ss-tag ss-good",
            title: Some("Entity, state, zone and grid are all confirmed in LoTW".into()),
        };
    }
    if pota {
        Why {
            label: "POTA".into(),
            cls: "ss-tag ss-good",
            title: None,
        }
    } else {
        Why {
            label: "Worked".into(),
            cls: "ss-tag",
            title: None,
        }
    }
}
