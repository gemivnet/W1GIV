//! Client for src/features/part97.ts: 47 CFR Part 97 from the eCFR, cached by the server.
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SectionRef {
    pub num: String,
    pub heading: String,
    pub reserved: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SubpartList {
    pub id: String,
    pub title: String,
    pub sections: Vec<SectionRef>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Part97List {
    pub as_of: Option<String>,
    pub fetched_at: Option<String>,
    pub error: Option<String>,
    pub source: String,
    pub subparts: Vec<SubpartList>,
}
/// Paragraph text carries italics between U+E000 and U+E001.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "k")]
pub enum Block {
    #[serde(rename = "p")]
    P { level: i64, text: String },
    #[serde(rename = "note")]
    Note { text: String },
    #[serde(rename = "table")]
    Table {
        head: Vec<Vec<String>>,
        rows: Vec<Vec<String>>,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubpartRef {
    pub id: String,
    pub title: String,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Section {
    pub num: String,
    pub heading: String,
    pub subpart: SubpartRef,
    pub reserved: bool,
    pub blocks: Vec<Block>,
    pub citation: String,
    pub note: String,
    pub ecfr_url: String,
    pub as_of: Option<String>,
    pub fetched_at: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hit {
    pub num: String,
    pub heading: String,
    pub snippet: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Hits {
    results: Vec<Hit>,
}

pub async fn list() -> ApiResult<Part97List> {
    get("/api/part97").await
}
pub async fn section(num: &str) -> ApiResult<Section> {
    get(&format!("/api/part97/section/{}", enc(num))).await
}
pub async fn search(q: &str) -> ApiResult<Vec<Hit>> {
    Ok(get::<Hits>(&format!("/api/part97/search?q={}", enc(q)))
        .await?
        .results)
}
