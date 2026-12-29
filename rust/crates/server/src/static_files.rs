//! The web app's files (`serveStatic` of `src/http.ts`), from `web/dist` under the application folder: index.html for
//! the app's own pages, never cached and naming its script and stylesheet by content; a file asked for by its current
//! hash may be kept for a year. Without a built web app here the TypeScript server answers.
//!
//! The Leptos pages are served under `/next/` from `web/next` when they are built there, and with no TypeScript server
//! behind (`W1GIV_SERVER=rust-only`) at `/` too, unless `W1GIV_PAGES=react`. The same rules: index.html is checked again every time; a file whose name carries trunk's hash of
//! its content may be kept for a year. index.html holds one inline script (it loads the WebAssembly), so this page's
//! policy names that script by its hash and allows compiling WebAssembly; no other page's policy changes.

use crate::respond::{
    Asked, Encoding, Reply, SECURITY_HEADERS, compress, finish, pick_encoding, same_tag, tag_of,
};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Method, Response, StatusCode, header};
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

struct Cached {
    stamp: (SystemTime, u64),
    data: Vec<u8>,
    hash: String,
    br: std::sync::OnceLock<Option<Vec<u8>>>,
    gz: std::sync::OnceLock<Option<Vec<u8>>>,
}

static FILES: LazyLock<Mutex<HashMap<PathBuf, Arc<Cached>>>> = LazyLock::new(Mutex::default);

/// A file from memory, read again when it changes on disk.
fn cached(file: &Path) -> Option<Arc<Cached>> {
    let m = std::fs::metadata(file).ok()?;
    let stamp = (m.modified().ok()?, m.len());
    if let Some(c) = FILES.lock().unwrap().get(file).filter(|c| c.stamp == stamp) {
        return Some(c.clone());
    }
    let data = std::fs::read(file).ok()?;
    let c = Arc::new(Cached {
        stamp,
        hash: tag_of(&data),
        data,
        br: Default::default(),
        gz: Default::default(),
    });
    FILES.lock().unwrap().insert(file.to_path_buf(), c.clone());
    Some(c)
}

/// `join(root, path)` of a normalised absolute path: never above `root`. None for root itself.
fn under(root: &Path, path: &str) -> Option<PathBuf> {
    let mut parts: Vec<&str> = vec![];
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.iter().fold(root.to_path_buf(), |f, p| f.join(p)))
}

/// Which file answers a path: the file itself, else index.html. None: there is no web app.
fn file_for(root: &Path, path: &str) -> Option<PathBuf> {
    let index = root.join("index.html");
    if !index.exists() {
        return None;
    }
    let found = crate::routes::decode_component(path)
        // a trailing slash names a folder, which is no file
        .filter(|p| !p.contains('\0') && !p.ends_with('/'))
        .and_then(|p| under(root, &p))
        .filter(|f| f.is_file());
    Some(found.unwrap_or(index))
}

/// The index, its script and stylesheet named by content.
fn index_html(root: &Path, file: &Path) -> Option<String> {
    static REF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(src|href)="(/[A-Za-z0-9_./-]+\.(?:js|css))""#).unwrap());
    let c = cached(file)?;
    let html = String::from_utf8_lossy(&c.data);
    Some(
        REF.replace_all(&html, |m: &regex::Captures| {
            let named = under(root, &m[2]).and_then(|f| cached(&f));
            match named {
                Some(f) => format!("{}=\"{}?v={}\"", &m[1], &m[2], f.hash),
                None => m[0].to_string(),
            }
        })
        .into_owned(),
    )
}

fn content_type(file: &Path) -> &'static str {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    // `extname`: a name that starts with its only dot has none
    match name.rfind('.').filter(|i| *i > 0).map(|i| &name[i..]) {
        Some(".html") => "text/html; charset=utf-8",
        Some(".js") => "text/javascript; charset=utf-8",
        Some(".css") => "text/css; charset=utf-8",
        Some(".svg") => "image/svg+xml",
        Some(".png") => "image/png",
        Some(".ico") => "image/x-icon",
        Some(".json") => "application/json; charset=utf-8",
        Some(".map") => "application/json",
        Some(".webmanifest") => "application/manifest+json",
        Some(".woff2") => "font/woff2",
        Some(".txt") => "text/plain; charset=utf-8",
        Some(".wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn send_file(
    c: &Cached,
    ty: &str,
    version: Option<&str>,
    hashed_name: bool,
    asked: &Asked,
) -> Response<Body> {
    let tag = format!("W/\"{}\"", c.hash);
    let big = c.data.len() >= crate::respond::MIN_COMPRESS
        && (crate::respond::textual(ty) || ty == "application/wasm");
    let mut h: Vec<(HeaderName, String)> = SECURITY_HEADERS
        .iter()
        .map(|(k, v)| (HeaderName::from_static(k), (*v).to_string()))
        .collect();
    let keep = if hashed_name || version == Some(c.hash.as_str()) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    h.push((header::CACHE_CONTROL, keep.into()));
    h.push((header::ETAG, tag.clone()));
    if big {
        h.push((header::VARY, "Accept-Encoding".into()));
    }
    let mut status = StatusCode::OK;
    let mut body = vec![];
    if same_tag(asked.if_none_match.as_deref(), &tag) {
        status = StatusCode::NOT_MODIFIED;
    } else {
        let enc = big
            .then(|| pick_encoding(asked.accept_encoding.as_deref()))
            .flatten();
        // once per build and encoding, so worth a harder squeeze than an answer that is sent once
        let packed = enc.and_then(|e| {
            let (kept, name) = match e {
                Encoding::Br => (&c.br, "br"),
                Encoding::Gzip => (&c.gz, "gzip"),
            };
            Some((kept.get_or_init(|| compress(&c.data, e, 9)).as_ref()?, name))
        });
        match packed {
            Some((data, name)) => {
                h.push((header::CONTENT_ENCODING, name.into()));
                body = data.clone();
            }
            None => body = c.data.clone(),
        }
        h.push((header::CONTENT_TYPE, ty.into()));
        h.push((header::CONTENT_LENGTH, body.len().to_string()));
    }
    let mut res = Response::new(Body::from(body));
    *res.status_mut() = status;
    for (k, v) in h {
        if let Ok(v) = HeaderValue::from_str(&v) {
            res.headers_mut().insert(k, v);
        }
    }
    res
}

/// The answer to a GET or HEAD that is no route. None: not this server's (no web app here, or a route's path).
pub async fn serve(
    app: &Arc<AppState>,
    path_and_query: &str,
    asked: &Asked,
) -> Option<Response<Body>> {
    if asked.method != Method::GET && asked.method != Method::HEAD {
        return None;
    }
    // the path as `new URL` reads it
    let url = url::Url::parse(&format!("http://local{path_and_query}")).ok()?;
    // the routes outside /api/ are not files, also when this server had to leave one to the TypeScript server
    if url.path().starts_with("/api/")
        || matches!(url.path(), "/healthz" | "/licenses" | "/licenses/w1giv")
    {
        return None;
    }
    let version = url
        .query_pairs()
        .find(|(k, _)| k == "v")
        .map(|(_, v)| v.into_owned());
    let root = app.app_root.join("web").join("dist");
    let next = app.app_root.join("web").join("next");
    let asked = asked.clone();
    let path = url.path().to_string();
    let leptos = app.only && app.settings.var("W1GIV_PAGES") != Some("react");
    tokio::task::spawn_blocking(move || {
        if (path == "/next" || path.starts_with("/next/"))
            && let Some(res) = serve_next(&next, &path["/next".len()..], &asked)
        {
            return Some(res);
        }
        if leptos && let Some(res) = serve_at_root(&next, &root, &path, &asked) {
            return Some(res);
        }
        let file = file_for(&root, &path)?;
        if file.to_string_lossy().ends_with("index.html") {
            let html = index_html(&root, &file)?;
            return Some(finish(&asked, Reply::text(200, html, "text/html")));
        }
        Some(send_file(
            &*cached(&file)?,
            content_type(&file),
            version.as_deref(),
            false,
            &asked,
        ))
    })
    .await
    .ok()?
}

/// A file name that holds trunk's hash of the file's content: `name-0123abcd.js`, `name-0123abcd_bg.wasm`.
fn hashed_name(file: &Path) -> bool {
    static HASHED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"-[0-9a-f]{8,16}(_bg)?\.(js|wasm|css|svg)$").unwrap());
    file.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| HASHED.is_match(n))
}

/// The policy of a `/next/` page: the usual one, with its inline scripts named by hash and WebAssembly allowed.
fn next_policy(html: &str) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    static INLINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<script(?:\s[^>]*)?>(.*?)</script>").unwrap());
    let mut scripts = String::from("script-src 'self' 'wasm-unsafe-eval'");
    for c in INLINE.captures_iter(html) {
        if !c[1].is_empty() {
            let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&c[1]));
            scripts += &format!(" 'sha256-{hash}'");
        }
    }
    SECURITY_HEADERS
        .iter()
        .find(|(k, _)| *k == "content-security-policy")
        .map_or_else(String::new, |(_, v)| {
            v.replace("script-src 'self'", &scripts)
        })
}

/// The Leptos pages as the pages at `/`. They are built for `/next/`: index.html is answered with its own files named
/// from `/` (the app reads its base path from the address it was opened at), and the policy names the inline script as
/// it then reads. A file the build does not have (`tick.js`, an old bookmark's `favicon.svg`) comes from `web/dist`.
/// None when the pages are not built here.
fn serve_at_root(next: &Path, dist: &Path, path: &str, asked: &Asked) -> Option<Response<Body>> {
    let file = file_for(next, path)?;
    if !file.file_name().is_some_and(|n| n == "index.html") {
        return Some(send_file(
            &*cached(&file)?,
            content_type(&file),
            None,
            hashed_name(&file),
            asked,
        ));
    }
    if let Some(other) =
        file_for(dist, path).filter(|f| f.file_name().is_some_and(|n| n != "index.html"))
    {
        return Some(send_file(
            &*cached(&other)?,
            content_type(&other),
            None,
            false,
            asked,
        ));
    }
    let html = String::from_utf8_lossy(&cached(&file)?.data)
        .replace("\"/next/", "\"/")
        .replace("'/next/", "'/");
    Some(page(html, asked))
}

/// An index.html of the Leptos pages, under its own policy.
fn page(html: String, asked: &Asked) -> Response<Body> {
    let policy = next_policy(&html);
    let mut res = finish(asked, Reply::text(200, html, "text/html"));
    if let Ok(v) = HeaderValue::from_str(&policy) {
        res.headers_mut()
            .insert(HeaderName::from_static("content-security-policy"), v);
    }
    res
}

/// A path under `/next`: the file when there is one, else the app's index.html (a deep link). None when the pages are
/// not built here.
fn serve_next(root: &Path, path: &str, asked: &Asked) -> Option<Response<Body>> {
    let file = file_for(root, path)?;
    if file.file_name().is_some_and(|n| n == "index.html") {
        let html = String::from_utf8_lossy(&cached(&file)?.data).into_owned();
        return Some(page(html, asked));
    }
    Some(send_file(
        &*cached(&file)?,
        content_type(&file),
        None,
        hashed_name(&file),
        asked,
    ))
}
