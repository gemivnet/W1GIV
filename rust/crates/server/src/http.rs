//! The HTTP clients of this server. They behave as Node's `fetch` does for the TypeScript server: no proxy taken from the
//! environment (the internal token and the services' keys go only where the address says) and no `Referer` on a redirect
//! (some addresses hold a password in the query). Every client starts here; the test below keeps it so.

pub fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder().no_proxy().referer(false)
}

pub fn blocking() -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .referer(false)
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
}
