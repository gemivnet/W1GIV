//! The page's own version, shown beside the server's: package.json's, as in web/build.mjs.
fn main() {
    let path = "../../../package.json";
    println!("cargo:rerun-if-changed={path}");
    println!("cargo:rerun-if-env-changed=W1GIV_VERSION_OVERRIDE");
    let version = std::env::var("W1GIV_VERSION_OVERRIDE")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            let text = std::fs::read_to_string(path).ok()?;
            let line = text
                .lines()
                .find(|l| l.trim_start().starts_with("\"version\":"))?;
            Some(line.split('"').nth(3)?.to_string())
        })
        .unwrap_or_else(|| "dev".into());
    println!("cargo:rustc-env=W1GIV_CLIENT_VERSION={version}");
}
