//! Which pages the server that runs alone puts at `/`: the Leptos ones (built for `/next/`), or React's with
//! `W1GIV_PAGES=react`. The built files here are small invented ones in the shape trunk and esbuild give.

#[path = "support/alone.rs"]
mod alone;
#[path = "support/harness.rs"]
mod harness;

use alone::{Data, Kind, Running};
use base64::Engine;
use sha2::{Digest, Sha256};

const INLINE: &str = "\nimport init from '/next/app-0123abcd.js';\nawait init({ module_or_path: '/next/app-0123abcd_bg.wasm' });\n";

fn built() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let put = |f: &str, text: &str| {
        let p = d.path().join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put(
        "web/next/index.html",
        &format!(
            "<!doctype html><link rel=\"stylesheet\" href=\"/next/s-0123abcd.css\"><script type=\"module\">{INLINE}</script>"
        ),
    );
    put("web/next/app-0123abcd.js", "export default () => 1;");
    put("web/next/app-0123abcd_bg.wasm", "wasm");
    put("web/next/s-0123abcd.css", "body{}");
    put("web/next/maps/world.json", "{}");
    put(
        "web/dist/index.html",
        "<!doctype html><script type=\"module\" src=\"/app.js\"></script>",
    );
    put("web/dist/app.js", "react();");
    put("web/dist/tick.js", "tick();");
    put("web/dist/favicon.svg", "<svg/>");
    d
}

struct Got {
    status: u16,
    ty: String,
    cache: String,
    policy: String,
    body: String,
}

async fn get(s: &Running, path: &str) -> Got {
    let a = reqwest::Client::new()
        .get(format!("{}{path}", s.base))
        .send()
        .await
        .unwrap();
    let h = |k: &str| {
        a.headers()
            .get(k)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default()
    };
    Got {
        status: a.status().as_u16(),
        ty: h("content-type"),
        cache: h("cache-control"),
        policy: h("content-security-policy"),
        body: a.text().await.unwrap(),
    }
}

fn hash_of(script: &str) -> String {
    let h = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script));
    format!("'sha256-{h}'")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_leptos_pages_are_at_the_root_and_still_under_next() {
    let app = built();
    let data = Data::new(None);
    let root = app.path().to_string_lossy().into_owned();
    let s = data.start(Kind::Alone, &[("W1GIV_APP_ROOT", &root)]).await;
    let script = INLINE.replace("/next/", "/");
    for path in [
        "/",
        "/log",
        "/digital/sstv?x=1",
        "/index.html",
        "/nowhere.js",
    ] {
        let g = get(&s, path).await;
        assert_eq!(g.status, 200, "{path}");
        assert!(
            g.body.contains(&script) && !g.body.contains("/next/"),
            "{path}: {}",
            g.body
        );
        assert!(g.body.contains("href=\"/s-0123abcd.css\""), "{path}");
        assert!(
            g.policy.contains("'wasm-unsafe-eval'") && g.policy.contains(&hash_of(&script)),
            "{path}: {}",
            g.policy
        );
        assert_eq!(g.cache, "no-cache", "{path}");
    }
    for (path, ty) in [
        ("/app-0123abcd.js", "text/javascript; charset=utf-8"),
        ("/app-0123abcd_bg.wasm", "application/wasm"),
        ("/s-0123abcd.css", "text/css; charset=utf-8"),
        ("/next/app-0123abcd.js", "text/javascript; charset=utf-8"),
    ] {
        let g = get(&s, path).await;
        assert_eq!((g.status, g.ty.as_str()), (200, ty), "{path}");
        assert!(g.cache.contains("immutable"), "{path}: {}", g.cache);
    }
    // the clock the Digital page runs on and an old bookmark's icon are React's own files
    for (path, body) in [
        ("/tick.js", "tick();"),
        ("/favicon.svg", "<svg/>"),
        ("/maps/world.json", "{}"),
    ] {
        let g = get(&s, path).await;
        assert_eq!(g.body, body, "{path}");
        assert_eq!(g.cache, "no-cache", "{path}");
    }
    for path in ["/next", "/next/", "/next/log"] {
        let g = get(&s, path).await;
        assert!(g.body.contains(INLINE), "{path}: {}", g.body);
        assert!(g.policy.contains(&hash_of(INLINE)), "{path}");
    }
    s.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn react_is_at_the_root_when_set_and_when_leptos_is_not_built() {
    let app = built();
    let root = app.path().to_string_lossy().into_owned();
    for more in [Some("react"), None] {
        if more.is_none() {
            std::fs::remove_dir_all(app.path().join("web/next")).unwrap();
        }
        let data = Data::new(None);
        let mut env = vec![("W1GIV_APP_ROOT", root.as_str())];
        env.extend(more.map(|v| ("W1GIV_PAGES", v)));
        let s = data.start(Kind::Alone, &env).await;
        let g = get(&s, "/log").await;
        assert!(g.body.contains("src=\"/app.js?v="), "{}", g.body);
        assert!(!g.policy.contains("wasm"), "{}", g.policy);
        if more.is_some() {
            assert!(get(&s, "/next/log").await.body.contains(INLINE));
        }
        s.stop();
    }
}
