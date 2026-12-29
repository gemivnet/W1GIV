//! The card manager's settings, kept in the log's `state` under `qsl.` (an older W1GIV ignores them): postcard
//! postage, the stamps left, the card's layout and the switch for reading QRZ pages in the background.

use crate::routes::feature::{Cx, R, bad};
use serde_json::{Map, Value, json};
use w1giv_core::qsl_card::Layout;

/// US postcard and international postage, cents.
pub const POSTAGE: (i64, i64) = (65, 175);

pub struct Settings {
    pub stock_us: Option<i64>,
    pub stock_intl: Option<i64>,
    pub postage_us: i64,
    pub postage_intl: i64,
    pub layout: Layout,
    /// A layout is saved and cannot be used: the common one stands in, and the saved one is left as it is.
    pub layout_damaged: bool,
    pub fetch: bool,
}

pub fn load(cx: &Cx) -> Settings {
    let n = |k: &str| {
        cx.log
            .get_state(k)
            .and_then(|v| v.trim().parse::<i64>().ok())
    };
    let price = |k: &str, d: i64| n(k).filter(|v| *v > 0 && *v < 10_000).unwrap_or(d);
    let saved = cx.log.get_state("qsl.layout").filter(|t| !t.is_empty());
    let read = saved.as_deref().map(w1giv_core::jsutil::from_js::<Layout>);
    let layout = match read {
        Some(Ok(l)) if l.check().is_ok() => Some(l),
        _ => None,
    };
    let layout_damaged = saved.is_some() && layout.is_none();
    Settings {
        stock_us: n("qsl.stock.us"),
        stock_intl: n("qsl.stock.intl"),
        postage_us: price("qsl.postcard.us", POSTAGE.0),
        postage_intl: price("qsl.postcard.intl", POSTAGE.1),
        layout: layout.unwrap_or_default(),
        layout_damaged,
        fetch: cx.log.get_state("qsl.fetch").as_deref() != Some("off"),
    }
}

impl Settings {
    pub fn json(&self) -> Value {
        json!({
            "stockUs": self.stock_us, "stockIntl": self.stock_intl,
            "postageUs": self.postage_us, "postageIntl": self.postage_intl,
            "layout": self.layout, "layoutDamaged": self.layout_damaged, "fetch": self.fetch,
        })
    }
}

/// Change what the body names; everything is checked before anything is saved.
pub fn save(cx: &Cx, b: &Map<String, Value>) -> R<()> {
    let mut set: Vec<(&str, String)> = vec![];
    for (k, key, low, high) in [
        ("stockUs", "qsl.stock.us", 0, 100_000),
        ("stockIntl", "qsl.stock.intl", 0, 100_000),
        ("postageUs", "qsl.postcard.us", 1, 9_999),
        ("postageIntl", "qsl.postcard.intl", 1, 9_999),
    ] {
        let Some(v) = b.get(k) else { continue };
        // null: not counted
        if v.is_null() && k.starts_with("stock") {
            set.push((key, String::new()));
            continue;
        }
        let Some(n) = v.as_i64().filter(|n| (low..=high).contains(n)) else {
            return bad(format!("{k} is a whole number from {low} to {high}"));
        };
        set.push((key, n.to_string()));
    }
    if let Some(l) = b.get("layout") {
        if l.is_null() {
            set.push(("qsl.layout", String::new()));
        } else {
            let Ok(layout) = serde_json::from_value::<Layout>(l.clone()) else {
                return bad("that is not a card layout");
            };
            if let Err(e) = layout.check() {
                return bad(e);
            }
            let Ok(text) = serde_json::to_string(&layout) else {
                return bad("that is not a card layout");
            };
            set.push(("qsl.layout", text));
        }
    }
    if let Some(v) = b.get("fetch") {
        let Some(on) = v.as_bool() else {
            return bad("fetch is true or false");
        };
        set.push(("qsl.fetch", if on { "on" } else { "off" }.into()));
    }
    for (k, v) in set {
        cx.log.set_state(k, &v)?;
    }
    Ok(())
}
