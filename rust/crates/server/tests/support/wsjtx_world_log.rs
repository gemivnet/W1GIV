//! The made-up log, the same as in `support/wsjtx-stubs.ts`.

use w1giv_core::wsjtx::decodes::QthLog;
use w1giv_core::wsjtx::text::{Entity, bare};

/// FNV-1a, as `hash` in support/wsjtx-stubs.ts.
pub fn hash(s: &str) -> u32 {
    s.bytes().fold(2_166_136_261u32, |h, c| {
        (h ^ u32::from(c)).wrapping_mul(16_777_619)
    })
}

pub fn entity_dxcc(call: &str) -> f64 {
    [0.0, 291.0, 291.0, 1.0, 230.0, 6.0][(hash(&format!("e{}", bare(call))) % 6) as usize]
}

pub fn needed_for(call: &str) -> Option<&'static str> {
    [None, None, Some("mode"), Some("band"), Some("entity")]
        [(hash(&format!("n{}", bare(call))) % 5) as usize]
}

pub fn resolve_call(call: &str) -> Option<Entity> {
    let h = hash(&format!("r{}", bare(call)));
    (!h.is_multiple_of(7)).then(|| Entity {
        dxcc: [291, 291, 1, 230][(h % 4) as usize],
        cont: ["NA", "NA", "NA", "EU"][(h % 4) as usize].into(),
    })
}

pub fn recent_grid(call: &str) -> Option<String> {
    hash(&format!("g{call}"))
        .is_multiple_of(5)
        .then(|| "EM48".into())
}

pub struct Log;
impl QthLog for Log {
    fn pota_active(&self, call: &str) -> bool {
        hash(&format!("p{call}")).is_multiple_of(9)
    }
    fn recent_grid(&self, call: &str) -> Option<String> {
        recent_grid(call)
    }
    fn worked_from_here(&self, call: &str, band: &str, grid: Option<&str>, data: bool) -> bool {
        let mode = if data { "DATA" } else { "" };
        let h = hash(&format!("w{call}|{band}|{}|{mode}", grid.unwrap_or("")));
        h.is_multiple_of(if data { 6 } else { 3 })
    }
}
