//! The same refusals as `guard` in `src/server.ts`: the app has no login, so a request that changes anything must prove
//! it came from this app's own page, and another site's page may not read the API.

use crate::settings::Settings;
use axum::http::{HeaderMap, Method};

/// A refusal: status and message, or None to go on.
pub fn guard(
    method: &Method,
    url: &str,
    headers: &HeaderMap,
    settings: &Settings,
) -> Option<(u16, String)> {
    // as Node reads a header (Latin-1): a byte outside ASCII must not make a Host or Origin read as absent
    let h = |k: &str| {
        headers
            .get(k)
            .map(|v| v.as_bytes().iter().map(|&b| b as char).collect::<String>())
    };
    // two of one of these: which one counts differs between servers, so neither does
    for k in ["host", "origin", "x-w1giv", "sec-fetch-site"] {
        if headers.get_all(k).iter().count() > 1 {
            return Some((400, format!("repeated {k} header")));
        }
    }
    let host = h("host").unwrap_or_default().to_lowercase();
    // None: the settings file is there and cannot be read, and never could: the site names are not known
    let hosts = settings.checked("W1GIV_HOSTS");
    let allowed: Vec<String> = hosts
        .clone()
        .unwrap_or_default()
        .unwrap_or_default()
        .split(',')
        .map(|x| x.trim().to_lowercase())
        .filter(|x| !x.is_empty())
        .collect();
    // hostName = host.replace(/:\d+$/, '')
    let host_name = match host.rsplit_once(':') {
        Some((a, p)) if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) => a.to_string(),
        _ => host.clone(),
    };
    if hosts.is_err() && !["localhost", "127.0.0.1", "[::1]"].contains(&host_name.as_str()) {
        return Some((503, "the settings cannot be read".into()));
    }
    if !allowed.is_empty()
        && !["localhost", "127.0.0.1", "172.17.0.1", ""].contains(&host_name.as_str())
        && !allowed.contains(&host_name)
    {
        return Some((421, format!("unknown host {host_name}")));
    }
    let reads = *method == Method::GET || *method == Method::HEAD;
    // another site's page may link here, but not load the log (or start the radio's sound) from its own
    let api = url.trim_start_matches('/').starts_with("api/") && url.starts_with('/');
    if h("sec-fetch-site").as_deref() == Some("cross-site") && (!reads || api) {
        return Some((403, "cross-site request refused".into()));
    }
    if reads {
        return None;
    }
    match h("origin").as_deref() {
        Some("null") => return Some((403, "opaque origin refused".into())),
        Some(origin) if !origin.is_empty() => match url::Url::parse(origin) {
            Ok(u) => {
                let mut o = u.host_str().unwrap_or("").to_lowercase();
                if let Some(p) = u.port() {
                    o = format!("{o}:{p}");
                }
                if o != host {
                    return Some((403, "cross-origin request refused".into()));
                }
            }
            Err(_) => return Some((403, "bad Origin".into())),
        },
        _ => {}
    }
    if h("x-w1giv").as_deref() != Some("1") {
        return Some((
            403,
            "changes need the X-W1GIV: 1 header (the web app sends it)".into(),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn s(hosts: Option<&str>) -> Settings {
        let mut env = HashMap::new();
        if let Some(h) = hosts {
            env.insert("W1GIV_HOSTS".to_string(), h.to_string());
        }
        Settings::new(env, std::path::PathBuf::from("/nonexistent"))
    }
    fn hm(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        m
    }

    #[test]
    fn a_host_with_a_byte_outside_ascii_is_still_unknown() {
        let mut m = HeaderMap::new();
        m.insert(
            "host",
            axum::http::HeaderValue::from_bytes(b"evil\xe9.example").unwrap(),
        );
        let r = guard(&Method::GET, "/api/settings", &m, &s(Some("w1giv.example")));
        assert_eq!(r.unwrap().0, 421);
    }

    #[test]
    fn a_repeated_header_is_refused() {
        for k in ["host", "origin", "x-w1giv", "sec-fetch-site"] {
            let mut m = hm(&[("host", "w1giv.example"), ("x-w1giv", "1")]);
            let name = axum::http::HeaderName::from_static(k);
            m.append(name.clone(), "1".parse().unwrap());
            m.append(name, "0".parse().unwrap());
            let r = guard(&Method::GET, "/api/x", &m, &s(None));
            assert_eq!(r, Some((400, format!("repeated {k} header"))));
        }
    }

    #[test]
    fn settings_that_cannot_be_read_never_mean_any_host() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let settings = Settings::new(HashMap::new(), dir.path().to_path_buf());
        let evil = hm(&[("host", "evil.example")]);
        let ask = |m: &HeaderMap| guard(&Method::GET, "/api/x", m, &settings).map(|r| r.0);
        std::fs::write(&file, "{ cut off").unwrap();
        assert_eq!(ask(&evil), Some(503));
        for h in ["localhost:8080", "127.0.0.1", "[::1]:8080"] {
            assert_eq!(ask(&hm(&[("host", h)])), None, "{h}");
        }
        // gone, having never been read: still not known
        std::fs::remove_file(&file).unwrap();
        assert_eq!(ask(&evil), Some(503));
        // read once: kept through a file that goes bad, cannot be read, or goes away
        std::fs::write(&file, r#"{"values":{"W1GIV_HOSTS":"w1giv.example"}}"#).unwrap();
        assert_eq!(ask(&evil), Some(421));
        for bad in ["", "[]", r#"{"values":{"W1GIV_HOSTS":5}}"#] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(ask(&evil), Some(421), "{bad}");
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(ask(&evil), Some(421));
        std::fs::remove_dir(&file).unwrap();
        assert_eq!(ask(&evil), Some(421));
        assert_eq!(ask(&hm(&[("host", "w1giv.example")])), None);
        // no file and there never was one: no settings, any host
        let none = tempfile::tempdir().unwrap();
        let settings = Settings::new(HashMap::new(), none.path().to_path_buf());
        assert_eq!(guard(&Method::GET, "/api/x", &evil, &settings), None);
    }

    #[test]
    fn hosts_cross_site_origin_and_the_header() {
        assert_eq!(
            guard(
                &Method::GET,
                "/api/qsos",
                &hm(&[("host", "w1giv.example:8080")]),
                &s(Some("w1giv.example"))
            ),
            None
        );
        assert_eq!(
            guard(
                &Method::GET,
                "/api/qsos",
                &hm(&[("host", "evil.example")]),
                &s(Some("w1giv.example"))
            ),
            Some((421, "unknown host evil.example".into()))
        );
        assert_eq!(
            guard(
                &Method::GET,
                "/",
                &hm(&[("host", "localhost:8080")]),
                &s(Some("w1giv.example"))
            ),
            None
        );
        assert_eq!(
            guard(
                &Method::GET,
                "/api/x",
                &hm(&[("sec-fetch-site", "cross-site")]),
                &s(None)
            )
            .unwrap()
            .0,
            403
        );
        assert_eq!(
            guard(
                &Method::GET,
                "/page",
                &hm(&[("sec-fetch-site", "cross-site")]),
                &s(None)
            ),
            None
        );
        assert_eq!(
            guard(
                &Method::GET,
                "//api/x",
                &hm(&[("sec-fetch-site", "cross-site")]),
                &s(None)
            )
            .unwrap()
            .0,
            403
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[("host", "a.example")]),
                &s(None)
            )
            .unwrap()
            .1,
            "changes need the X-W1GIV: 1 header (the web app sends it)"
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[("host", "a.example"), ("x-w1giv", "1")]),
                &s(None)
            ),
            None
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[
                    ("host", "a.example"),
                    ("x-w1giv", "1"),
                    ("origin", "http://b.example")
                ]),
                &s(None)
            )
            .unwrap()
            .1,
            "cross-origin request refused"
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[
                    ("host", "a.example"),
                    ("x-w1giv", "1"),
                    ("origin", "http://a.example")
                ]),
                &s(None)
            ),
            None
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[("origin", "null")]),
                &s(None)
            )
            .unwrap()
            .1,
            "opaque origin refused"
        );
        assert_eq!(
            guard(
                &Method::POST,
                "/api/x",
                &hm(&[("origin", "::bad")]),
                &s(None)
            )
            .unwrap()
            .1,
            "bad Origin"
        );
    }
}
