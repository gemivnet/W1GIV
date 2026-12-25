//! A QSO WSJT-X logged that the log could not take (`src/features/unlogged.ts`): WSJT-X sends it only once, so it is
//! kept in memory and as ADIF in `unlogged.adi`, and tried again.

use crate::adif::{AdifRecord, parse_adif, write_adif};

pub const FILE: &str = "unlogged.adi";
pub const RETRY_MS: u64 = 2000;
/// The field that says what a held one waits for; `await73` is the only value. It stays in `rec`.
pub const KIND: &str = "APP_W1GIV_KIND";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unlogged {
    pub rec: AdifRecord,
    pub instance: String,
    pub hold: Option<String>,
}

/// One record as it is appended to the file.
pub fn to_adif(u: &Unlogged) -> String {
    let mut rec = u.rec.clone();
    // what a held one waits for is written last, as the TypeScript does
    let kind = rec.shift_remove(KIND);
    rec.insert("APP_W1GIV_FROM".into(), u.instance.clone());
    if let Some(h) = u.hold.as_ref().filter(|h| !h.is_empty()) {
        rec.insert("APP_W1GIV_HOLD".into(), h.clone());
    }
    if let Some(k) = kind {
        rec.insert(KIND.into(), k);
    }
    // the header goes: all up to the first <EOH> and the space after it
    let text = write_adif(std::slice::from_ref(&rec), "w1giv");
    let at = text
        .to_ascii_uppercase()
        .find("<EOH>")
        .map_or(0, |i| i + "<EOH>".len());
    crate::jsutil::trim_start(&text[at..]).to_string()
}

fn from_record(mut rec: AdifRecord) -> Unlogged {
    let instance = rec.shift_remove("APP_W1GIV_FROM").unwrap_or_default();
    let hold = rec.shift_remove("APP_W1GIV_HOLD");
    Unlogged {
        rec,
        instance,
        hold,
    }
}

/// `JSON.stringify([CALL, QSO_DATE, TIME_ON, BAND])`: what makes two the same contact.
fn key(u: &Unlogged) -> [Option<&String>; 4] {
    ["CALL", "QSO_DATE", "TIME_ON", "BAND"].map(|k| u.rec.get(k))
}

/// Add what a file holds to the list, leaving out contacts already there.
pub fn load(list: &mut Vec<Unlogged>, file: &[u8]) {
    for r in parse_adif(file).records {
        let u = from_record(r);
        if !list.iter().any(|x| key(x) == key(&u)) {
            list.push(u);
        }
    }
}

/// The whole file for what is left.
pub fn file_text(list: &[Unlogged]) -> String {
    list.iter().map(to_adif).collect()
}

/// Try them in order until one fails (the log says the same about the next). True when the list changed: rewrite the
/// file.
pub fn drain(list: &mut Vec<Unlogged>, mut put: impl FnMut(&Unlogged) -> bool) -> bool {
    let done = list.iter().take_while(|u| put(u)).count();
    list.drain(..done);
    done > 0
}
