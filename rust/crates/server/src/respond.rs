//! How answers go out, as `src/http.ts` does it: compressed when the client can read it, with an ETag so an unchanged
//! answer is not sent again, and the security headers of `src/server.ts` on every answer.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode, header};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::sync::LazyLock;

/// `SECURITY_HEADERS` of `src/server.ts`.
pub const SECURITY_HEADERS: [(&str, &str); 4] = [
    ("x-frame-options", "DENY"),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data: blob: https:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    ),
];

/// Under this many bytes the saving is not worth the work (one network packet either way).
pub const MIN_COMPRESS: usize = 1024;

static TEXTUAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(text/|application/(json|javascript|xml|manifest\+json)|image/svg\+xml)").unwrap()
});

/// Whether a type is worth compressing.
pub(crate) fn textual(content_type: &str) -> bool {
    TEXTUAL.is_match(content_type)
}

/// What a request asked, as far as an answer depends on it.
#[derive(Debug, Clone)]
pub struct Asked {
    pub method: Method,
    pub if_none_match: Option<String>,
    pub accept_encoding: Option<String>,
}

impl Asked {
    pub fn from_parts(method: &Method, headers: &HeaderMap) -> Self {
        let join = |k: HeaderName| {
            let v: Vec<&str> = headers
                .get_all(k)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .collect();
            if v.is_empty() {
                None
            } else {
                Some(v.join(", "))
            }
        };
        Asked {
            method: method.clone(),
            if_none_match: join(header::IF_NONE_MATCH),
            accept_encoding: join(header::ACCEPT_ENCODING),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Br,
    Gzip,
}

/// The encoding to answer in: brotli, else gzip, else none. "q=0" refuses one; "*" covers those not named.
pub fn pick_encoding(accept: Option<&str>) -> Option<Encoding> {
    let mut q: HashMap<String, f64> = HashMap::new();
    for part in accept.unwrap_or("").to_lowercase().split(',') {
        let mut it = part.split(';').map(|x| x.trim());
        let name = it.next().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let w = it.find(|x| x.starts_with("q="));
        let v = match w {
            Some(w) => {
                let n = w_trim(&w[2..]);
                if n.is_nan() || n == 0.0 { 0.0 } else { n }
            }
            None => 1.0,
        };
        q.insert(name.to_string(), v);
    }
    let of = |n: &str| q.get(n).or_else(|| q.get("*")).copied().unwrap_or(0.0);
    let (b, g) = (of("br"), of("gzip"));
    if b > 0.0 && b >= g {
        Some(Encoding::Br)
    } else if g > 0.0 {
        Some(Encoding::Gzip)
    } else {
        None
    }
}

fn w_trim(s: &str) -> f64 {
    w1giv_core::jsutil::number(s)
}

pub(crate) fn same_tag(header: Option<&str>, tag: &str) -> bool {
    let strip = |t: &str| t.strip_prefix("W/").unwrap_or(t).to_string();
    header.is_some_and(|h| {
        h.split(',')
            .any(|t| t.trim() == "*" || strip(t.trim()) == strip(tag))
    })
}

pub(crate) fn tag_of(data: &[u8]) -> String {
    use base64::Engine;
    let digest = Sha256::digest(data);
    let b = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    b[..20].to_string()
}

pub(crate) fn compress(data: &[u8], e: Encoding, quality: u32) -> Option<Vec<u8>> {
    match e {
        Encoding::Br => {
            let mut out = Vec::new();
            {
                let mut w = brotli::CompressorWriter::new(&mut out, 4096, quality, 22);
                w.write_all(data).ok()?;
            }
            Some(out)
        }
        Encoding::Gzip => {
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
            w.write_all(data).ok()?;
            w.finish().ok()
        }
    }
}

/// An answer being built: headers set by the route first (like `res.setHeader` before `send`).
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(status: u16, v: &serde_json::Value) -> Reply {
        // send() appends "; charset=utf-8" to whatever type it is given
        Reply {
            status,
            headers: vec![],
            content_type: "application/json; charset=utf-8".into(),
            body: w1giv_core::jsutil::to_json_vec(v).unwrap_or_default(),
        }
    }
    /// `send(res, code, text, type)`: the type gets "; charset=utf-8" added, even when it already has one.
    pub fn text(status: u16, text: String, ty: &str) -> Reply {
        Reply {
            status,
            headers: vec![],
            content_type: format!("{ty}; charset=utf-8"),
            // not JSON: half a character leaves as U+FFFD
            body: w1giv_core::jsutil::unhalf(&text).into_owned().into_bytes(),
        }
    }
    pub fn header(mut self, k: &str, v: &str) -> Reply {
        self.headers.push((k.into(), v.into()));
        self
    }
}

fn hv(v: &str) -> HeaderValue {
    HeaderValue::from_str(v).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// `sendBody`: compressed when it pays, 304 when the client already has it.
pub fn finish(asked: &Asked, r: Reply) -> Response<Body> {
    let mut h = HeaderMap::new();
    for (k, v) in SECURITY_HEADERS {
        h.insert(HeaderName::from_static(k), hv(v));
    }
    for (k, v) in &r.headers {
        if let Ok(name) = HeaderName::from_bytes(k.as_bytes()) {
            h.append(name, hv(v));
        }
    }
    h.insert(header::CONTENT_TYPE, hv(&r.content_type));
    let big = r.body.len() >= MIN_COMPRESS && TEXTUAL.is_match(&r.content_type);
    if big {
        h.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    let status = StatusCode::from_u16(r.status).unwrap_or(StatusCode::OK);
    if asked.method == Method::GET && r.status == 200 {
        // kept only to be checked again: an old count or a missed decode must never show as current
        if !h.contains_key(header::CACHE_CONTROL) {
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        if big {
            let tag = format!("W/\"{}\"", tag_of(&r.body));
            h.insert(header::ETAG, hv(&tag));
            if same_tag(asked.if_none_match.as_deref(), &tag) {
                h.remove(header::CONTENT_TYPE);
                let mut res = Response::new(Body::empty());
                *res.status_mut() = StatusCode::NOT_MODIFIED;
                *res.headers_mut() = h;
                return res;
            }
        }
    }
    let mut out = r.body;
    if big
        && let Some(e) = pick_encoding(asked.accept_encoding.as_deref())
        && let Some(c) = compress(&out, e, 4)
    {
        out = c;
        h.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(if e == Encoding::Br { "br" } else { "gzip" }),
        );
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(out.len()));
    let mut res = Response::new(Body::from(out));
    *res.status_mut() = status;
    *res.headers_mut() = h;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(pick_encoding(Some("gzip, deflate, br")), Some(Encoding::Br));
        assert_eq!(
            pick_encoding(Some("gzip;q=0.5, br;q=0.4")),
            Some(Encoding::Gzip)
        );
        assert_eq!(pick_encoding(Some("br;q=0, gzip")), Some(Encoding::Gzip));
        assert_eq!(pick_encoding(Some("*")), Some(Encoding::Br));
        assert_eq!(pick_encoding(Some("identity")), None);
        assert_eq!(pick_encoding(None), None);
    }

    #[test]
    fn small_answers_are_plain_big_ones_get_an_etag_and_compress() {
        let asked = Asked {
            method: Method::GET,
            if_none_match: None,
            accept_encoding: Some("gzip".into()),
        };
        let small = finish(&asked, Reply::json(200, &serde_json::json!({"ok": true})));
        assert!(small.headers().get(header::ETAG).is_none());
        assert_eq!(small.headers()[header::CACHE_CONTROL], "no-cache");
        assert_eq!(
            small.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        assert!(small.headers().contains_key("x-frame-options"));
        let big_json = serde_json::json!({"x": "a".repeat(3000)});
        let big = finish(&asked, Reply::json(200, &big_json));
        assert_eq!(big.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(big.headers()[header::VARY], "Accept-Encoding");
        let tag = big.headers()[header::ETAG].to_str().unwrap().to_string();
        let again = Asked {
            method: Method::GET,
            if_none_match: Some(tag),
            accept_encoding: None,
        };
        let nm = finish(&again, Reply::json(200, &big_json));
        assert_eq!(nm.status(), 304);
        assert!(nm.headers().get(header::CONTENT_TYPE).is_none());
    }
}
