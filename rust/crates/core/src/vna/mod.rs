//! NanoVNA scans: the RF maths, the antenna profiles, what a scan says and what changed, and the reading and storing
//! forms of a scan. Ports of `src/features/vna/{rf,profiles,analysis,device}.ts` and the pure parts of `index.ts`,
//! with the same doubles and the same text as the TypeScript (see [`v8math`] and [`js`]).
//!
//! Anything this port cannot answer exactly as JavaScript would (stored data of an unusual shape, a name that is a
//! property of every JavaScript object) is [`Stop::Unsupported`]: the server then passes the request on.

pub mod analysis;
pub mod cal;
pub mod import;
pub mod js;
pub mod profiles;
pub mod rf;
pub use crate::v8math;

/// Why there is no answer from here.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// The request is refused (422, `Bad` in the TypeScript).
    Refused(String),
    /// Not answered exactly by this code: the TypeScript server's.
    Unsupported,
}

pub type R<T> = Result<T, Stop>;

/// Whether `k` is a property every JavaScript object has, so that `TABLE[k]` finds something that is not an entry.
pub fn inherited_key(k: &str) -> bool {
    matches!(
        k,
        "__proto__"
            | "constructor"
            | "toString"
            | "toLocaleString"
            | "valueOf"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "__defineGetter__"
            | "__defineSetter__"
            | "__lookupGetter__"
            | "__lookupSetter__"
    )
}
