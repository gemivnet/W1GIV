//! No new place may turn stored JSON this server cannot read into a default. serde refuses what `JSON.parse` reads (half
//! a surrogate pair, from a text cut through an emoji), so `serde_json::from_str(x).ok()` and friends silently read a
//! setting, a lock or a record as nothing. Read with `db::js_value`, or fail or forward the request; a place that may
//! default is listed here with why.

use std::path::Path;

/// (file, text on the line of the parse, why defaulting is right there)
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "digital/pending.rs",
        "serde_json::from_str(adif).ok()",
        "a damaged held contact: listed without its details, never logged and never deleted by a retry",
    ),
    (
        "state.rs",
        ".and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())",
        "package.json, a file of this build",
    ),
    (
        "src/sats.rs",
        "serde_json::from_str(text)",
        "a downloaded feed, not stored text; a failure is the fetch's error",
    ),
    (
        "routes/basic.rs",
        "return serde_json::from_str::<Value>(&raw).ok();",
        "None hands the request back",
    ),
    (
        "routes/reminders.rs",
        "serde_json::from_str(&text).ok()?",
        "a request body; None hands it back",
    ),
    (
        "routes/nets.rs",
        "let freqs: Value",
        "None hands the request back",
    ),
    (
        "routes/nets.rs",
        "let rule = Rule::from_json",
        "None hands the request back",
    ),
    (
        "routes/services.rs",
        "Some(v) => serde_json::from_str::<Value>(&v).ok().map(norm)",
        "None hands the request back",
    ),
    (
        "routes/lookup.rs",
        ".and_then(|t| serde_json::from_str::<Value>(&t).ok())",
        "the license build's manifest: a build id and two counts the build script writes",
    ),
    (
        "routes/lookup.rs",
        "Arc::new(serde_json::from_str::<Value>(&text).ok()?)",
        "a license build file; None hands the lookup back",
    ),
    (
        "routes/lookup.rs",
        "serde_json::from_str::<Value>(data.as_deref()?)",
        "an unreadable cached answer is None, which hands the lookup back",
    ),
    (
        "routes/setup.rs",
        "match serde_json::from_str::<Value>(&String::from_utf8_lossy(body)).ok()? {",
        "a request body; None hands it back",
    ),
    (
        "routes/perf.rs",
        ".and_then(|t| serde_json::from_str::<Value>(t).ok())",
        "a request body; None passes the request on",
    ),
    ("routes/part97.rs", "include_str!", "a file compiled in"),
    (
        "routes/sats.rs",
        "RawValue::from_string(rate)",
        "a number printed here, not stored text",
    ),
    (
        "routes/status.rs",
        "Some(t) if !t.is_empty() => serde_json::from_str::<Value>(&t).ok()?",
        "None hands the request back",
    ),
    (
        "routes/awards.rs",
        "let readable =",
        "the check that hands the request back",
    ),
    (
        "routes/awards.rs",
        "!d.contains(",
        "the check that hands the request back",
    ),
    (
        "src/db.rs",
        "match serde_json::from_str::<Value>(text) {",
        "parse_record: unreadable is CorruptJson, an error",
    ),
    (
        "src/importer.rs",
        "IgnoredAny",
        "a syntax check only (it takes a lone surrogate); the text is kept as it is",
    ),
    (
        "core/src/sats.rs",
        "serde_json::from_str(data).ok()?",
        "None hands the request back",
    ),
    (
        "core/src/rigs/fit.rs",
        "serde_json::from_str::<Value>(t)",
        "stored_profile: unreadable is Refusal::Forward",
    ),
    (
        "core/src/jsutil.rs",
        "serde_json::from_str(text)",
        "js_value itself",
    ),
    (
        "core/src/jsutil.rs",
        ".or_else(|| serde_json::from_str(&js_text(text)).ok())",
        "js_value itself",
    ),
    (
        "core/src/awards.rs",
        "let Ok(v) = serde_json::from_str::<Value>(data) else",
        "routes/awards.rs hands back first when a row is one TypeScript reads",
    ),
];

const DEFAULTS: &[&str] = &[
    ".ok()",
    "unwrap_or",
    "if let Ok",
    "let Ok(",
    "Err(_) =>",
    "_ =>",
    ".is_ok",
    "map_or",
];

/// The statement (or `match` head and arms) around line `n`: back to the line that ended the one before, and on until
/// the brackets it opened are closed and it ends.
fn statement(lines: &[&str], n: usize) -> String {
    let ends = |l: &str| {
        let l = l.trim_end();
        l.ends_with(';') || l.ends_with('{') || l.ends_with('}') || l.trim().is_empty()
    };
    let mut from = n;
    while from > 0 && !ends(lines[from - 1]) {
        from -= 1;
    }
    // `if let` and `match` heads sit on the line that opens the block
    let mut out = String::new();
    let mut depth = 0i32;
    for l in &lines[from..lines.len().min(n + 14)] {
        out.push_str(l);
        out.push('\n');
        for ch in l.chars() {
            match ch {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 && ends(l) {
            break;
        }
    }
    out
}

/// The parses in `text` that default, as (line number, line).
fn defaulting(text: &str) -> Vec<(usize, String)> {
    let text = text.split("#[cfg(test)]").next().unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .filter(|(_, l)| {
            [
                "serde_json::from_str",
                "serde_json::from_slice",
                "serde_json::from_reader",
                "yaml_serde::from_str",
                "parse::<Value>",
                "RawValue::from_string",
            ]
            .iter()
            .any(|p| l.contains(p))
        })
        .filter(|(n, _)| {
            let s = statement(&lines, *n);
            DEFAULTS.iter().any(|d| s.contains(d))
        })
        .map(|(n, l)| (n + 1, l.trim().to_string()))
        .collect()
}

fn walk(dir: &Path, out: &mut Vec<(String, usize, String)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let name = p
                .to_string_lossy()
                .split("/crates/")
                .last()
                .unwrap()
                .to_string();
            for (n, l) in defaulting(&std::fs::read_to_string(&p).unwrap()) {
                out.push((name.clone(), n, l));
            }
        }
    }
}

#[test]
fn no_stored_json_is_read_as_a_default() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hits = vec![];
    walk(&here.join("src"), &mut hits);
    walk(&here.join("../core/src"), &mut hits);
    let mut used = vec![false; ALLOWED.len()];
    let new: Vec<String> = hits
        .iter()
        .filter(|(file, _, line)| {
            match ALLOWED
                .iter()
                .position(|(f, t, _)| file.ends_with(f) && line.contains(t))
            {
                Some(i) => {
                    used[i] = true;
                    false
                }
                None => true,
            }
        })
        .map(|(f, n, l)| format!("{f}:{n}: {l}"))
        .collect();
    assert!(
        new.is_empty(),
        "stored JSON read as a default (use db::js_value, fail or forward, or list it with why):\n{}",
        new.join("\n")
    );
    let stale: Vec<&str> = ALLOWED
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|((_, t, _), _)| *t)
        .collect();
    assert!(stale.is_empty(), "allowed places that are gone: {stale:?}");
}

#[test]
fn the_guard_sees_the_usual_shapes() {
    for bad in [
        "let v = serde_json::from_str::<Value>(&t).ok();",
        "let v: Value = serde_json::from_str(&t)\n    .unwrap_or_default();",
        "let v = x\n    .and_then(|t| serde_json::from_str::<Value>(&t).ok())\n    .unwrap_or(Value::Null);",
        "if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(text) {\n}",
        "let Ok(v) = serde_json::from_str::<Value>(data) else {\n    continue;\n};",
        "match serde_json::from_str::<Value>(t) {\n    Ok(Value::Object(m)) => m,\n    _ => Map::new(),\n}",
    ] {
        assert_eq!(defaulting(bad).len(), 1, "{bad}");
    }
    for good in [
        "let v: Value = serde_json::from_str(&t)?;",
        "serde_json::from_str(t).map_err(|_| E::Forward)",
        "let v = db::js_value(&t).unwrap_or_default();",
    ] {
        assert!(defaulting(good).is_empty(), "{good}");
    }
}
