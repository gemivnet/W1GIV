//! WSJT-X's settings file (WSJT-X.ini, Qt's INI format). WSJT-X reads it once at start and writes it back when it
//! closes, so the station app changes it only while WSJT-X is closed, and only the keys the station depends on.
//! Every other line is kept byte for byte. The first change keeps a copy beside it (.before-w1giv-station).

/// Qt's @Variant encoding of WSJT-X's enum settings, as WSJT-X 3.0 writes them itself.
pub mod variants {
    pub const PTT_CAT: &str = "@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::PTTMethod\\0\\0\\0\\0\\xfPTT_method_CAT\\0)";
    pub const DATA_MODE_DATA: &str = "@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x18\\x43onfiguration::DataMode\\0\\0\\0\\0\\xf\\x64\\x61ta_mode_data\\0)";
    pub const SPLIT_NONE: &str = "@Variant(\\0\\0\\0\\x7f\\0\\0\\0\\x1eTransceiverFactory::SplitMode\\0\\0\\0\\0\\x10split_mode_none\\0)";
}

/// `{ section: { key: value } }`, in the order given.
pub type IniChanges = Vec<(String, Vec<(String, String)>)>;

/// One value out of changes (tests, and anything that wants to know what would be set).
pub fn change_value<'a>(c: &'a IniChanges, section: &str, key: &str) -> Option<&'a str> {
    c.iter()
        .find(|(s, _)| s == section)?
        .1
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn is_section_line(t: &str) -> bool {
    t.len() >= 2 && t.starts_with('[') && t.ends_with(']')
}

/// JS `trim()`: white space and the byte order mark (U+FEFF), which a file saved with one starts with.
fn is_js_space(c: char) -> bool {
    // ECMAScript WhiteSpace and LineTerminator: not U+0085, which Rust's is_whitespace counts
    matches!(c,
        '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}'
        | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// Apply `changes` to INI text. Returns the new text and the keys that changed (`Section/Key`).
pub fn edit_ini(text: &str, changes: &IniChanges) -> (String, Vec<String>) {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if text.is_empty() {
        vec![]
    } else {
        text.split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect()
    };
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut changed = vec![];
    for (section, kv) in changes {
        let header = format!("[{section}]");
        let mut start = match lines.iter().position(|l| js_trim(l) == header) {
            Some(i) => i,
            None => {
                if !lines.is_empty() {
                    lines.push(String::new());
                }
                lines.push(header.clone());
                lines.len() - 1
            }
        };
        let mut end = lines
            .iter()
            .enumerate()
            .position(|(i, l)| i > start && is_section_line(js_trim(l)))
            .unwrap_or(lines.len());
        for (key, value) in kv {
            let prefix = format!("{key}=");
            let found = (start + 1..end).find(|&j| lines[j].starts_with(&prefix));
            let want = format!("{key}={value}");
            if let Some(i) = found {
                if lines[i] == want {
                    continue;
                }
                lines[i] = want;
            } else {
                // after the section's last key, before its trailing blank lines
                let mut at = end;
                while at > start + 1 && js_trim(&lines[at - 1]).is_empty() {
                    at -= 1;
                }
                lines.insert(at, want);
                end += 1;
            }
            changed.push(format!("{section}/{key}"));
        }
        let _ = &mut start;
    }
    (lines.join(eol) + eol, changed)
}

/// Read one key's value, or None.
pub fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    let header = format!("[{section}]");
    let prefix = format!("{key}=");
    for l in text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        let t = js_trim(l);
        if t.len() >= 2 && t.starts_with('[') && t.ends_with(']') {
            inside = t == header;
            continue;
        }
        if inside && l.starts_with(&prefix) {
            return Some(l[prefix.len()..].to_string());
        }
    }
    None
}

#[derive(Default, Clone, Debug)]
pub struct WsjtxWants {
    pub call: Option<String>,
    pub grid: Option<String>,
    pub rigctld_port: u16,
    pub udp_host: Option<String>,
    pub udp_port: Option<u16>,
    pub sound_in: Option<String>,
    pub sound_out: Option<String>,
}

/// What the station needs from WSJT-X: rig control through the local rigctld with PTT over CAT, its UDP link to the
/// server with "Accept UDP requests" on, logging by itself, PSK Reporter left to the server (it spots for WSJT-X), Hold
/// Tx Freq, auto sequence and RR73. Each is why something in the server works; docs/wsjtx.md says which.
pub fn wanted_settings(w: &WsjtxWants) -> IniChanges {
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    let mut cfg = vec![
        s("Rig", "Hamlib NET rigctl"),
        (
            "CATNetworkPort".to_string(),
            format!("127.0.0.1:{}", w.rigctld_port),
        ),
        s("PTTMethod", variants::PTT_CAT),
        s("DataMode", variants::DATA_MODE_DATA),
        s("AcceptUDPRequests", "true"),
        s("PSKReporter", "false"),
        s("AutoLog", "true"),
        s("PromptToLog", "false"),
        s("AudioInputChannel", "Mono"),
        s("AudioOutputChannel", "Mono"),
    ];
    // JavaScript's truthiness: an empty string is not set
    let non_empty = |o: &Option<String>| o.clone().filter(|v| !v.is_empty());
    if let Some(v) = non_empty(&w.call) {
        cfg.push(("MyCall".into(), v));
    }
    if let Some(v) = non_empty(&w.grid) {
        cfg.push(("MyGrid".into(), v));
    }
    if let Some(v) = non_empty(&w.udp_host) {
        cfg.push(("UDPServer".into(), v));
    }
    if let Some(v) = w.udp_port.filter(|p| *p != 0) {
        cfg.push(("UDPServerPort".into(), v.to_string()));
    }
    if let Some(v) = non_empty(&w.sound_in) {
        cfg.push(("SoundInName".into(), v));
    }
    if let Some(v) = non_empty(&w.sound_out) {
        cfg.push(("SoundOutName".into(), v));
    }
    vec![
        ("Configuration".into(), cfg),
        (
            "Common".into(),
            vec![
                s("AutoSeq", "true"),
                s("HoldTxFreq", "true"),
                s("RR73", "true"),
            ],
        ),
    ]
}
