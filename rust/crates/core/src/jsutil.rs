//! Small helpers that reproduce what JavaScript's `trim`, `Number`, `toFixed` and `Math.round` do, so ported code
//! behaves the same on odd input.

use serde::{Serialize, Serializer};

/// JavaScript's `String.prototype.trim` (white space and line terminators, plus U+FEFF; not U+0085).
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JavaScript's `trimEnd`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// JavaScript's `s.slice(from, to)`: positions count UTF-16 code units, as `length` does. A cut inside a surrogate
/// pair leaves a lone surrogate, which becomes U+FFFD here.
pub fn slice16(s: &str, from: usize, to: usize) -> String {
    let u: Vec<u16> = s.encode_utf16().collect();
    let to = to.min(u.len());
    let from = from.min(to);
    String::from_utf16_lossy(&u[from..to])
}

/// JavaScript's `s.length`.
pub fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JavaScript's `trimStart`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// JavaScript's `Number(string)`: trimmed, empty is 0, `0x`/`0o`/`0b` prefixes, otherwise a decimal literal; NaN when it
/// is none of them.
pub fn number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> Option<f64> {
        let rest = t
            .strip_prefix(p)
            .or_else(|| t.strip_prefix(&p.to_uppercase()))?;
        if rest.is_empty() {
            return Some(f64::NAN);
        }
        let mut v = 0f64;
        for c in rest.chars() {
            v = v * r as f64 + c.to_digit(r)? as f64;
        }
        Some(v)
    };
    for (p, r) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if t.as_bytes()
            .get(..2)
            .is_some_and(|h| h.eq_ignore_ascii_case(p.as_bytes()))
        {
            return radix(p, r).unwrap_or(f64::NAN);
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // Rust also accepts "inf", "nan", "infinity" in any case, which JavaScript does not.
    if t.chars()
        .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
        || t.contains('_')
    {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// JavaScript's `Math.round`: halves go up.
pub fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// JavaScript's `Number.prototype.toFixed(digits)` for finite numbers below 1e21: exact decimal value, a tie goes to
/// the larger number.
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return if x.is_nan() {
            "NaN".into()
        } else if x > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let neg = x < 0.0;
    let exact = format!("{:.*}", digits + 40, x.abs());
    let (int, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut digs: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).collect();
    if frac.as_bytes().get(digits).is_some_and(|d| *d >= b'5') {
        let mut i = digs.len();
        loop {
            if i == 0 {
                digs.insert(0, b'1');
                break;
            }
            i -= 1;
            if digs[i] == b'9' {
                digs[i] = b'0';
            } else {
                digs[i] += 1;
                break;
            }
        }
    }
    let split = digs.len() - digits;
    let mut out = String::new();
    // the sign stays when the digits round to zero: (-0.001).toFixed(2) is "-0.00" (only -0 itself has none)
    if neg {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&digs[..split]).unwrap());
    if digits > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&digs[split..]).unwrap());
    }
    out
}

/// `String(n)` for a number, as JavaScript writes it (shortest digits; exponent form from 1e21 and below 1e-6).
pub fn number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if n == 0.0 {
        return "0".into();
    }
    let a = n.abs();
    // Rust's shortest digits break a tie between two equally short candidates upward, JavaScript's (ECMA-262
    // Number::toString) take the one closest to the value and, when two are as close, the even one: so use the
    // correctly rounded (ties to even) text of that many digits whenever it reads back as the same number.
    let sci = {
        let short = format!("{a:e}");
        let k = short.split_once('e').map_or(short.as_str(), |x| x.0);
        let k = k.chars().filter(char::is_ascii_digit).count();
        let exact = format!("{:.*e}", k.saturating_sub(1), a);
        if exact.parse::<f64>().ok() == Some(a) {
            exact
        } else {
            short
        }
    };
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let pt = exp.parse::<i32>().unwrap_or(0) + 1; // the decimal point sits after `pt` digits
    let body = if k <= pt && pt <= 21 {
        format!("{digits}{}", "0".repeat((pt - k) as usize))
    } else if 0 < pt && pt <= 21 {
        format!("{}.{}", &digits[..pt as usize], &digits[pt as usize..])
    } else if -6 < pt && pt <= 0 {
        format!("0.{}{digits}", "0".repeat((-pt) as usize))
    } else {
        let e = pt - 1;
        let sign = if e < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{digits}e{sign}{}", e.abs())
        } else {
            format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    if n < 0.0 { format!("-{body}") } else { body }
}

/// A JavaScript number that serializes the way `JSON.stringify` writes it: whole numbers without `.0`, NaN and
/// infinities as `null`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Num(pub f64);

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let n = self.0;
        if !n.is_finite() {
            s.serialize_none()
        } else if n == n.trunc() && n.abs() < 9.007_199_254_740_992e15 {
            s.serialize_i64(n as i64)
        } else {
            s.serialize_f64(n)
        }
    }
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&number_to_string(self.0))
    }
}

// ── JSON.stringify ─────────────────────────────────────────────────────────────────────────────────────────────

/// serde_json's compact form with numbers as `JSON.stringify` writes them. serde_json itself writes `1e-6` for
/// `0.000001`, `1e+20` for `100000000000000000000` and `5.0` for a whole double.
struct JsFormatter;

impl serde_json::ser::Formatter for JsFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f64) -> std::io::Result<()> {
        // serde_json writes null itself for NaN and the infinities and never gets here with one
        w.write_all(number_to_string(v).as_bytes())
    }

    /// A kept half goes out as `JSON.stringify` writes a lone one: its escape.
    fn write_string_fragment<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> std::io::Result<()> {
        // every kept half starts F4 8D in UTF-8
        if !fragment.as_bytes().windows(2).any(|b| b == [0xf4, 0x8d]) {
            return w.write_all(fragment.as_bytes());
        }
        for c in fragment.chars() {
            match half_of(c) {
                Some(h) => write!(w, "\\u{h:04x}")?,
                None => w.write_all(c.encode_utf8(&mut [0; 4]).as_bytes())?,
            }
        }
        Ok(())
    }
}

/// `JSON.stringify(v)` as bytes. Every JSON text this program writes (a response, a stored or hashed value, a request
/// to a service) goes through this or `to_json`, never `serde_json::to_string`, `to_vec` or a `Value`'s `to_string`.
pub fn to_json_vec<T: Serialize + ?Sized>(v: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    v.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out,
        JsFormatter,
    ))?;
    Ok(out)
}

/// `JSON.stringify(v)`.
pub fn to_json<T: Serialize + ?Sized>(v: &T) -> serde_json::Result<String> {
    // serde_json only writes UTF-8
    to_json_vec(v).map(|b| String::from_utf8(b).unwrap_or_default())
}

// ── String.prototype.localeCompare ─────────────────────────────────────────────────────────────────────────────

/// ICU root collation order of the ASCII punctuation and symbols (all before digits, which are before letters).
const PUNCT_ORDER: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Latin-1 letters with an accent: the base letter and a secondary weight (an unaccented letter sorts first).
fn accent_of(c: char) -> Option<(char, u32)> {
    const TABLE: &[(&str, char)] = &[
        ("àáâãäå", 'a'),
        ("ç", 'c'),
        ("èéêë", 'e'),
        ("ìíîï", 'i'),
        ("ñ", 'n'),
        ("òóôõö", 'o'),
        ("ùúûü", 'u'),
        ("ýÿ", 'y'),
    ];
    let lower = c.to_lowercase().next().unwrap_or(c);
    for (set, base) in TABLE {
        if let Some(i) = set.chars().position(|x| x == lower) {
            return Some((*base, i as u32 + 1));
        }
    }
    None
}

/// `a.localeCompare(b)` as Node's ICU (root/en-US, default options) gives it, for the text this program compares:
/// ASCII, plus Latin-1 letters with accents. Punctuation is not ignored and sorts before digits, digits before
/// letters, letters without regard to case first, then accents, then case (lower before upper). Any other character
/// sorts after the letters by code point, which is NOT what ICU does for every script (not checked for those).
pub fn locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    fn keys(s: &str) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
        let (mut p, mut sec, mut t) = (vec![], vec![], vec![]);
        for c in s.chars() {
            let (base, acc) = accent_of(c).unwrap_or((c, 0));
            let lower = base.to_lowercase().next().unwrap_or(base);
            let rank = if let Some(i) = PUNCT_ORDER.chars().position(|x| x == lower) {
                i as u32
            } else if lower.is_ascii_digit() {
                100 + lower as u32 - '0' as u32
            } else if lower.is_ascii_lowercase() {
                200 + lower as u32 - 'a' as u32
            } else {
                1000 + lower as u32
            };
            p.push(rank);
            sec.push(acc);
            t.push(u32::from(c != c.to_lowercase().next().unwrap_or(c)));
        }
        (p, sec, t)
    }
    let (ka, kb) = (keys(a), keys(b));
    ka.0.cmp(&kb.0)
        .then_with(|| ka.1.cmp(&kb.1))
        .then_with(|| ka.2.cmp(&kb.2))
}

/// Stored JSON with each half of a surrogate pair that stands alone (a text cut through an emoji) read as U+FFFD, the
/// bytes JavaScript writes for it when the text leaves JSON. serde refuses such an escape; `JSON.parse` does not.
pub fn js_text(text: &str) -> std::borrow::Cow<'_, str> {
    replace_halves(text, |_| '\u{fffd}')
}

/// Stored JSON with each lone half's escape replaced by the character `with` gives for it; borrowed when there is none.
pub fn replace_halves(text: &str, with: impl Fn(u16) -> char) -> std::borrow::Cow<'_, str> {
    let half = |at: usize| -> Option<u16> {
        let hex = text.get(at..at + 6)?.strip_prefix("\\u")?;
        u16::from_str_radix(hex, 16)
            .ok()
            .filter(|u| (0xd800..0xe000).contains(u))
    };
    let mut out = String::new();
    let (mut done, mut i) = (0, 0);
    while let Some(found) = text[i..].find('\\') {
        let at = i + found;
        match half(at) {
            Some(u) if u < 0xdc00 && half(at + 6).is_some_and(|l| l >= 0xdc00) => i = at + 12,
            Some(u) => {
                out.push_str(&text[done..at]);
                out.push(with(u));
                (done, i) = (at + 6, at + 6);
            }
            // any other escape: the backslash and what follows it
            None => i = at + 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8),
        }
    }
    if done == 0 {
        return text.into();
    }
    out.push_str(&text[done..]);
    out.into()
}

// ── half a surrogate pair, kept ───────────────────────────────────────────────────────────────────────────────────
// A QSO's text cut through an emoji is stored as `\ud83c`. `JSON.parse` reads it, `JSON.stringify` writes it back as
// the same escape, and it becomes U+FFFD only where the text leaves as UTF-8. A Rust string cannot hold the half, so
// each one is carried as one private-use character (U+10D800 to U+10DFFF): `from_js` puts it there, `to_json` writes
// the escape back, `unhalf` gives the U+FFFD for everything that is not JSON. The one text this changes: a character of
// U+10D800 to U+10DFFF itself (private use, no meaning assigned), which is taken for a half.

const HALF: u32 = 0x10_0000;

/// The character that stands for one half.
pub fn mark(half: u16) -> char {
    char::from_u32(HALF + u32::from(half)).unwrap_or('\u{fffd}')
}

/// The half a character stands for.
pub fn half_of(c: char) -> Option<u16> {
    let u = u32::from(c).checked_sub(HALF)?;
    (0xd800..0xe000).contains(&u).then_some(u as u16)
}

/// JSON read as `JSON.parse` reads it, each lone half kept (see above).
pub fn from_js<T: serde::de::DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(text).or_else(|e| match replace_halves(text, mark) {
        std::borrow::Cow::Owned(t) => serde_json::from_str(&t),
        std::borrow::Cow::Borrowed(_) => Err(e),
    })
}

/// The text as it is written where it is not JSON (ADIF, a form, an SQL column): U+FFFD for each half.
pub fn unhalf(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.chars().any(|c| half_of(c).is_some()) {
        return s.into();
    }
    s.chars()
        .map(|c| if half_of(c).is_some() { '\u{fffd}' } else { c })
        .collect::<String>()
        .into()
}

/// The UTF-16 units of the text as JavaScript counts them: a kept half is one.
pub fn utf16_units(s: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        match half_of(c) {
            Some(h) => out.push(h),
            None => out.extend_from_slice(c.encode_utf16(&mut [0; 2])),
        }
    }
    out
}

/// The text of UTF-16 units, a lone half kept.
pub fn from_utf16_keep(u: &[u16]) -> String {
    char::decode_utf16(u.iter().copied())
        .map(|c| c.unwrap_or_else(|e| mark(e.unpaired_surrogate())))
        .collect()
}

/// Stored JSON as `JSON.parse` reads it (see `js_text`). For reading, never to write back. None when JavaScript could
/// not read it either.
pub fn js_value(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str(text)
        .ok()
        .or_else(|| serde_json::from_str(&js_text(text)).ok())
}

#[cfg(test)]
#[allow(clippy::excessive_precision)] // the exact doubles whose JavaScript text is being checked
mod tests {
    use super::*;

    #[test]
    fn number_like_js() {
        assert_eq!(number(""), 0.0);
        assert_eq!(number(" 7.074 "), 7.074);
        assert_eq!(number("0x10"), 16.0);
        assert!(number("abc").is_nan());
        assert!(number("inf").is_nan());
        assert!(number("1_0").is_nan());
        assert_eq!(number("1e3"), 1000.0);
        assert_eq!(number("Infinity"), f64::INFINITY);
    }

    #[test]
    fn string_of_numbers() {
        for (n, t) in [
            (0.0, "0"),
            (100.0, "100"),
            (100.5, "100.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (123456789012345680000.0, "123456789012345680000"),
            (-2.5, "-2.5"),
            (1e-7, "1e-7"),
            // two shortest candidates equally close: the even digit, as V8 prints
            (-892711554188281.25, "-892711554188281.2"),
            (-28001791518181.5625, "-28001791518181.562"),
            (9007199254740993.0, "9007199254740992"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ] {
            assert_eq!(number_to_string(n), t);
        }
    }

    #[test]
    fn fixed_like_js() {
        assert_eq!(to_fixed(14.03125, 4), "14.0313");
        assert_eq!(to_fixed(7.0, 4), "7.0000");
        assert_eq!(to_fixed(0.00004, 4), "0.0000");
        assert_eq!(to_fixed(-0.001, 2), "-0.00");
        assert_eq!(to_fixed(-0.0, 2), "0.00");
        assert_eq!(to_fixed(9.99996, 4), "10.0000");
        assert_eq!(round(-0.5), 0.0);
        assert_eq!(round(2.5), 3.0);
    }

    #[test]
    fn text_that_is_not_ascii_never_panics() {
        for t in [
            "1é",
            "7½",
            "€14",
            "é",
            "0é",
            "0x€",
            "\u{1F600}1",
            "1\u{1F600}",
        ] {
            let _ = number(t);
        }
        assert!(number("1é").is_nan());
        assert!(number("€14").is_nan());
        assert_eq!(number("0x1f"), 31.0);
    }

    #[test]
    fn slices_count_utf16_units() {
        assert_eq!(slice16("héllo", 0, 3), "hél");
        assert_eq!(slice16("a\u{1F600}b", 0, 3), "a\u{1F600}");
        assert_eq!(len16("a\u{1F600}"), 3);
        assert_eq!(slice16("abc", 2, 10), "c");
        assert_eq!(slice16("abc", 5, 10), "");
    }

    /// The shortest digits Rust writes break a tie upward; V8's take the even one (both read back as the number).
    #[test]
    fn number_strings_break_ties_like_v8() {
        assert_eq!(number_to_string(-892711554188281.25), "-892711554188281.2");
        assert_eq!(
            number_to_string(-2069055209867.65625),
            "-2069055209867.6562"
        );
        assert_eq!(number_to_string(1327291205525398.25), "1327291205525398.2");
        assert_eq!(number_to_string(28001791518181.5625), "28001791518181.562");
        assert_eq!(number_to_string(0.5), "0.5");
        assert_eq!(number_to_string(123456789.125), "123456789.125");
    }

    #[test]
    fn num_json() {
        assert_eq!(serde_json::to_string(&Num(291.0)).unwrap(), "291");
        assert_eq!(serde_json::to_string(&Num(f64::NAN)).unwrap(), "null");
        assert_eq!(serde_json::to_string(&Num(1.5)).unwrap(), "1.5");
    }
}
