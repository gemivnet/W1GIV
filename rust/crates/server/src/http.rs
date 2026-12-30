//! The HTTP clients of this server. They behave as Node's `fetch` does for the TypeScript server: no proxy taken from the
//! environment (the internal token and the services' keys go only where the address says) and no `Referer` on a redirect
//! (some addresses hold a password in the query). Every client starts here; the test below keeps it so.
//!
//! What answers is not trusted: a redirect may not lead into the house (or, for a request that carries a key or a
//! password, to any other host), and an answer is read only through [`read`] or [`read_blocking`], which stop at a
//! size, counted after decompression.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// Small XML and JSON answers (a lookup, solar, the contest calendar).
pub const SMALL: usize = 2 << 20;
/// Sheets, the country file, orbital elements, PSK Reporter, WSPR.
pub const FEED: usize = 20 << 20;
/// The eCFR and SatNOGS.
pub const BIG: usize = 40 << 20;
/// The list of LoTW users.
pub const USERS: usize = 60 << 20;
/// LoTW reports and logbook downloads: a big log is honest.
pub const LOG: usize = 200 << 20;

const MAX_HOPS: usize = 5;

fn private_v4(a: Ipv4Addr) -> bool {
    let o = a.octets();
    a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1]))
}

fn private_ip(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => private_v4(a),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(a) => private_v4(a),
            None => {
                let first = a.segments()[0];
                a.is_loopback()
                    || a.is_unspecified()
                    || a.is_multicast()
                    || first & 0xfe00 == 0xfc00
                    || first & 0xffc0 == 0xfe80
            }
        },
    }
}

/// An address or name that only means something on this machine or this network.
fn local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(a)) => private_ip(a.into()),
        Some(Host::Ipv6(a)) => private_ip(a.into()),
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            !d.contains('.')
                || [".localhost", ".local", ".internal", ".home.arpa"]
                    .iter()
                    .any(|s| d.ends_with(s))
        }
        None => true,
    }
}

/// Why a redirect from the last of `before` to `next` is not followed. `secret`: the request carries a key or password.
fn refused(next: &Url, before: &[Url], secret: bool) -> Option<&'static str> {
    let (Some(first), Some(last)) = (before.first(), before.last()) else {
        return Some("redirect from nowhere");
    };
    if before.len() > MAX_HOPS {
        return Some("too many redirects");
    }
    if last.scheme() == "https" && next.scheme() != "https" {
        return Some("redirect from https to http");
    }
    // the same host and port again is where the request was already sent, wherever that is
    let same = |a: &Url| {
        a.host() == next.host() && a.port_or_known_default() == next.port_or_known_default()
    };
    let upgrade = |a: &Url| {
        a.host() == next.host()
            && a.scheme() == "http"
            && a.port().is_none()
            && next.port().is_none()
    };
    if secret && !same(first) && !upgrade(first) {
        return Some("redirect to another host");
    }
    if local(next) && !same(last) && !upgrade(last) {
        return Some("redirect to a local address");
    }
    None
}

fn redirects(secret: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |a| match refused(a.url(), a.previous(), secret) {
        Some(why) => a.error(why),
        None => a.follow(),
    })
}

fn base() -> reqwest::ClientBuilder {
    reqwest::Client::builder().no_proxy().referer(false)
}

fn base_blocking() -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .referer(false)
}

pub fn client() -> reqwest::ClientBuilder {
    base().redirect(redirects(false))
}

pub fn blocking() -> reqwest::blocking::ClientBuilder {
    base_blocking().redirect(redirects(false))
}

/// For a request with a password, a key or a token in it: a redirect stays on the host it was sent to.
pub fn secret_client() -> reqwest::ClientBuilder {
    base().redirect(redirects(true))
}

pub fn secret_blocking() -> reqwest::blocking::ClientBuilder {
    base_blocking().redirect(redirects(true))
}

/// Why an answer was not read to its end.
#[derive(Debug)]
pub enum Cut {
    TooLarge(usize),
    Request(reqwest::Error),
    Broken,
}

impl Cut {
    /// The words shown: the caller's own for a failed request.
    pub fn words(self, request: impl FnOnce(&reqwest::Error) -> String) -> String {
        match self {
            Cut::TooLarge(max) => format!("the answer was too large (over {} MB)", max >> 20),
            Cut::Request(e) => request(&e),
            Cut::Broken => "terminated".into(),
        }
    }
}

/// The whole body, at most `max` bytes of it, never held past that.
pub async fn read(mut res: reqwest::Response, max: usize) -> Result<Vec<u8>, Cut> {
    let mut out = vec![];
    while let Some(part) = res.chunk().await.map_err(Cut::Request)? {
        if part.len() > max - out.len() {
            return Err(Cut::TooLarge(max));
        }
        out.extend_from_slice(&part);
    }
    Ok(out)
}

/// [`read`] for a blocking client. Its time limit counts per read, so the whole body gets `time` as well.
pub fn read_blocking(
    mut res: reqwest::blocking::Response,
    max: usize,
    time: Duration,
) -> Result<Vec<u8>, Cut> {
    let started = Instant::now();
    let mut out = vec![];
    let mut part = vec![0u8; 64 * 1024];
    loop {
        let n = match res.read(&mut part) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(e
                    .into_inner()
                    .and_then(|e| e.downcast::<reqwest::Error>().ok())
                    .map_or(Cut::Broken, |e| Cut::Request(*e)));
            }
        };
        if n == 0 {
            return Ok(out);
        }
        if n > max - out.len() || started.elapsed() > time {
            return Err(if n > max - out.len() {
                Cut::TooLarge(max)
            } else {
                Cut::Broken
            });
        }
        out.extend_from_slice(&part[..n]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push((
                    p.display().to_string(),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }

    #[test]
    fn every_client_starts_here() {
        let mut files = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 20);
        for (path, text) in files {
            if path.ends_with("src/http.rs") {
                continue;
            }
            for bad in [
                "reqwest::Client::new",
                "reqwest::Client::builder",
                "blocking::Client::new",
                "blocking::Client::builder",
                "reqwest::get(",
            ] {
                assert!(!text.contains(bad), "{path}: {bad}: use crate::http");
            }
        }
    }

    /// A stand-in proxy and a stand-in site: the request goes to the site, and the page it redirects to sees no Referer.
    #[test]
    fn no_proxy_and_no_referer() {
        use std::io::{Read, Write};
        let serve = |reply: fn(u16) -> String| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let mut s = s.unwrap();
                    let mut b = [0u8; 4096];
                    let n = s.read(&mut b).unwrap_or(0);
                    let text = String::from_utf8_lossy(&b[..n]).to_string();
                    let first = text.starts_with("GET /first");
                    let _ = tx.send(text);
                    let r = if first {
                        reply(port)
                    } else {
                        "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".into()
                    };
                    let _ = s.write_all(r.as_bytes());
                }
            });
            (port, rx)
        };
        let to_second = |port| {
            format!(
                "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{port}/second\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            )
        };
        let (proxy, asked_proxy) = serve(to_second);
        let (site, asked_site) = serve(to_second);
        // a client told of the proxy, as the environment would tell one, still goes straight when built as ours are
        let c = reqwest::blocking::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy}")).unwrap());
        c.build()
            .unwrap()
            .get(format!("http://127.0.0.1:{site}/x"))
            .send()
            .unwrap();
        assert!(asked_proxy.try_recv().is_ok(), "the stand-in proxy works");
        assert!(asked_site.try_recv().is_err());
        let r = super::blocking()
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{site}/first?password=invented"))
            .send()
            .unwrap();
        assert_eq!(r.text().unwrap(), "ok");
        assert!(asked_proxy.try_recv().is_err());
        assert!(asked_site.recv().unwrap().starts_with("GET /first"));
        let second = asked_site.recv().unwrap().to_lowercase();
        assert!(
            second.starts_with("get /second")
                && !second.contains("referer")
                && !second.contains("invented"),
            "{second}"
        );
    }

    /// A site that answers its first request with a redirect to `to`, and a second site that counts who came.
    fn redirected(to: impl Fn(u16) -> String) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other.local_addr().unwrap().port();
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/x", first.local_addr().unwrap().port());
        let to = to(other_port);
        std::thread::spawn(move || {
            for s in first.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes());
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in other.incoming() {
                let mut s = s.unwrap();
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&b[..n]).into_owned());
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                );
            }
        });
        (url, rx)
    }

    #[test]
    fn a_redirect_never_leads_into_the_house() {
        for host in ["127.0.0.1", "localhost", "[::1]", "[::ffff:127.0.0.1]"] {
            let (url, asked) = redirected(|p| format!("http://{host}:{p}/control"));
            let r = super::blocking().build().unwrap().get(url).send();
            assert!(r.is_err(), "{host}");
            assert!(asked.try_recv().is_err(), "{host}");
        }
    }

    #[test]
    fn which_redirects_are_followed() {
        let go = |from: &str, to: &str, secret| {
            super::refused(&to.parse().unwrap(), &[from.parse().unwrap()], secret).is_none()
        };
        // what honest feeds do
        assert!(go(
            "https://docs.google.com/a",
            "https://x.googleusercontent.com/b",
            false
        ));
        assert!(go(
            "https://celestrak.org/a",
            "https://www.celestrak.org/b",
            false
        ));
        assert!(go("http://example.com/a", "https://example.com/a", true));
        assert!(go(
            "http://192.168.1.9:8000/a",
            "http://192.168.1.9:8000/b",
            true
        ));
        assert!(go(
            "https://logbook.example.com/a",
            "https://logbook.example.com/b",
            true
        ));
        // into the house, or down to http, or a key to someone else
        for to in [
            "https://127.1/",
            "https://10.0.0.1/",
            "https://172.17.0.1/",
            "https://192.168.1.1/",
            "https://169.254.1.1/",
            "https://100.64.0.1/",
            "https://0.0.0.0/",
            "https://[fe80::1]/",
            "https://[fd00::1]/",
            "https://LOCALHOST./",
            "https://printer/",
            "https://tv.local/",
            "http://example.org/",
        ] {
            assert!(!go("https://example.com/", to, false), "{to}");
        }
        assert!(!go("https://example.com/", "https://example.org/", true));
        assert!(!go(
            "https://example.com/",
            "https://example.com:444/",
            true
        ));
        assert!(!go("http://127.0.0.1:1/", "http://127.0.0.1:2/", false));
        let hops = |n| vec!["https://example.com/".parse().unwrap(); n];
        let next = "https://example.com/n".parse().unwrap();
        assert!(super::refused(&next, &hops(5), false).is_none());
        assert!(super::refused(&next, &hops(6), false).is_some());
    }

    /// Ten kilobytes on the wire, 64 MB unpacked: cut off at the size asked, not held.
    #[test]
    fn a_packed_answer_is_counted_unpacked() {
        use std::io::{Read, Write};
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        for _ in 0..1024 {
            gz.write_all(&[0u8; 64 * 1024]).unwrap();
        }
        let body = gz.finish().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            }
        });
        let get = || super::blocking().build().unwrap().get(&url).send().unwrap();
        let time = std::time::Duration::from_secs(60);
        let cut = super::read_blocking(get(), super::SMALL, time).unwrap_err();
        assert_eq!(
            cut.words(|_| String::new()),
            "the answer was too large (over 2 MB)"
        );
        assert_eq!(
            super::read_blocking(get(), super::FEED * 4, time)
                .unwrap()
                .len(),
            64 << 20
        );
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let res = super::client()
                .build()
                .unwrap()
                .get(&url)
                .send()
                .await
                .unwrap();
            assert!(matches!(
                super::read(res, super::SMALL).await,
                Err(super::Cut::TooLarge(_))
            ));
        });
    }

    /// An answer is read only with its size limit.
    #[test]
    fn answers_are_read_only_here() {
        let mut files = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let mut bad = vec![];
        for (path, text) in files {
            // radio/hub*.rs asks only our own TypeScript server
            if path.ends_with("src/http.rs") || path.contains("src/radio/hub") {
                continue;
            }
            let code: String = text
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .flat_map(str::split_whitespace)
                .collect();
            let no = [
                ".bytes().await",
                ".text().await",
                ".json().await",
                ".json::<",
                ".chunk().await",
                ".bytes_stream(",
                "res.bytes()",
                "res.text()",
                "r.bytes()",
                "r.text()",
                // `r.json()` alone is also a value's own method
                "res.json()",
                "r.json().map_err",
                "r.json().ok()",
                "r.json()?",
            ];
            bad.extend(
                no.iter()
                    .filter(|n| code.contains(*n))
                    .map(|n| format!("{path}: {n}")),
            );
        }
        assert!(bad.is_empty(), "read with crate::http::read: {bad:#?}");
    }
}
