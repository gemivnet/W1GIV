//! What `src/cli.ts` prints about itself, word for word (`tests/alone_answers.rs` compares), and when it does.

/// (the command words, its help)
#[rustfmt::skip]
const HELP: &[(&str, &str)] = &[
    (
        "",
        r#"Usage: w1giv [options] [command]

Ham station manager backend: local log, LoTW sync, API

Options:
  -V, --version      output the version number
  -h, --help         display help for command

Commands:
  serve              run the API and the nightly LoTW sync
  inbox              install any new certificate file from the inbox folder now
  sync [options]     pull from LoTW, upload what it is missing, pull again
  pull               download new QSOs and QSLs from LoTW
  requeue [options]  put QSOs TQSL called uploaded, but LoTW never showed, back
                     in the queue
  upload [options]   sign and upload QSOs LoTW does not have yet
  import <files...>  import ADIF files into the log (duplicates merge)
  status [options]   per-station summary
  qsos [options]     list QSOs, newest first
  export [options]   write QSOs as ADIF to stdout
  stations           show station profiles and write TQSL station locations
  reassign           re-run station assignment after editing stations.yaml
  qrz                QRZ Logbook: one logbook per station profile (keys in
                     QRZ_LOGBOOKS)
  clublog            Club Log: every QSO to the log of its profile's callsign
                     (token in CLUBLOG_TOKEN)
  wrl                World Radio League: every QSO to one logbook of the account
                     (WRL_API_KEY)
  hamqth             HamQTH: every QSO to the log of its profile's callsign
                     (HAMQTH_API_KEY, or HAMQTH_USERNAME and HAMQTH_PASSWORD)
  cert               LoTW callsign certificate
  help [command]     display help for command"#,
    ),
    (
        "inbox",
        r#"Usage: w1giv inbox [options]

install any new certificate file from the inbox folder now

Options:
  -h, --help  display help for command"#,
    ),
    (
        "sync",
        r#"Usage: w1giv sync [options]

pull from LoTW, upload what it is missing, pull again

Options:
  --no-upload  only pull
  -h, --help   display help for command"#,
    ),
    (
        "requeue",
        r#"Usage: w1giv requeue [options]

put QSOs TQSL called uploaded, but LoTW never showed, back in the queue

Options:
  --hours <n>  only those uploaded more than this long ago (default: "48")
  -h, --help   display help for command"#,
    ),
    (
        "upload",
        r#"Usage: w1giv upload [options]

sign and upload QSOs LoTW does not have yet

Options:
  --dry-run   only count them
  -h, --help  display help for command"#,
    ),
    (
        "import",
        r#"Usage: w1giv import [options] <files...>

import ADIF files into the log (duplicates merge)

Options:
  -h, --help  display help for command"#,
    ),
    (
        "status",
        r#"Usage: w1giv status [options]

per-station summary

Options:
  --json
  -h, --help  display help for command"#,
    ),
    (
        "qsos",
        r#"Usage: w1giv qsos [options]

list QSOs, newest first

Options:
  -s, --station <id>
  -n, --limit <n>     how many (default: "20")
  --call <call>
  -h, --help          display help for command"#,
    ),
    (
        "export",
        r#"Usage: w1giv export [options]

write QSOs as ADIF to stdout

Options:
  -s, --station <id>
  -h, --help          display help for command"#,
    ),
    (
        "stations",
        r#"Usage: w1giv stations [options]

show station profiles and write TQSL station locations

Options:
  -h, --help  display help for command"#,
    ),
    (
        "reassign",
        r#"Usage: w1giv reassign [options]

re-run station assignment after editing stations.yaml

Options:
  -h, --help  display help for command"#,
    ),
    (
        "serve",
        r#"Usage: w1giv serve [options]

run the API and the nightly LoTW sync

Options:
  -h, --help  display help for command"#,
    ),
    (
        "pull",
        r#"Usage: w1giv pull [options]

download new QSOs and QSLs from LoTW

Options:
  -h, --help  display help for command"#,
    ),
    (
        "qrz",
        r#"Usage: w1giv qrz [options] [command]

QRZ Logbook: one logbook per station profile (keys in QRZ_LOGBOOKS)

Options:
  -h, --help        display help for command

Commands:
  sync [options]    upload what each linked QRZ logbook is missing, then pull
                    its confirmations
  status [options]  per station: linked or not, QSOs uploaded, confirmed,
                    waiting, refused
  help [command]    display help for command"#,
    ),
    (
        "qrz sync",
        r#"Usage: w1giv qrz sync [options]

upload what each linked QRZ logbook is missing, then pull its confirmations

Options:
  -s, --station <id>  only this station
  --retry-errors      send QSOs QRZ refused before again
  -h, --help          display help for command"#,
    ),
    (
        "qrz status",
        r#"Usage: w1giv qrz status [options]

per station: linked or not, QSOs uploaded, confirmed, waiting, refused

Options:
  --json
  -h, --help  display help for command"#,
    ),
    (
        "clublog",
        r#"Usage: w1giv clublog [options] [command]

Club Log: every QSO to the log of its profile's callsign (token in
CLUBLOG_TOKEN)

Options:
  -h, --help        display help for command

Commands:
  sync [options]    upload what Club Log is missing or has an old version of,
                    take off what left the log, read matches
  status [options]  linked or not, QSOs uploaded, waiting, refused, matched
  help [command]    display help for command"#,
    ),
    (
        "clublog sync",
        r#"Usage: w1giv clublog sync [options]

upload what Club Log is missing or has an old version of, take off what left the
log, read matches

Options:
  --retry-errors   send QSOs Club Log refused before again
  --allow-deletes  take many QSOs off Club Log in one run (more than 25 or 5%
                   are held, in case a profile was dropped by mistake)
  -h, --help       display help for command"#,
    ),
    (
        "hamqth",
        r#"Usage: w1giv hamqth [options] [command]

HamQTH: every QSO to the log of its profile's callsign (HAMQTH_API_KEY, or
HAMQTH_USERNAME and HAMQTH_PASSWORD)

Options:
  -h, --help        display help for command

Commands:
  sync [options]    upload what HamQTH is missing or has an old version of, take
                    off what left the log, look for our QSOs in the other
                    stations' logs
  status [options]  linked or not, QSOs uploaded, waiting, refused, found in the
                    other log
  help [command]    display help for command"#,
    ),
    (
        "hamqth sync",
        r#"Usage: w1giv hamqth sync [options]

upload what HamQTH is missing or has an old version of, take off what left the
log, look for our QSOs in the other stations' logs

Options:
  --retry-errors   send QSOs HamQTH refused before again
  --allow-deletes  take many QSOs off HamQTH in one run (more than 25 or 5% are
                   held, in case a profile was dropped by mistake)
  --replace        replace the whole log on HamQTH with this one, even a log
                   W1GIV did not put there
  -h, --help       display help for command"#,
    ),
    (
        "wrl",
        r#"Usage: w1giv wrl [options] [command]

World Radio League: every QSO to one logbook of the account (WRL_API_KEY)

Options:
  -h, --help        display help for command

Commands:
  sync [options]    upload what World Radio League is missing or has an old
                    version of, take off what left the log
  status [options]  linked or not, QSOs uploaded, waiting, refused
  help [command]    display help for command"#,
    ),
    (
        "cert",
        r#"Usage: w1giv cert [options] [command]

LoTW callsign certificate

Options:
  -h, --help         display help for command

Commands:
  list
  request <out.tq5>  make a new key pair and a .tq5 request for ARRL (fields
                     from CRQ_* env)
  import <file>      install the .tq6 ARRL sends back (or a .p12 backup)
  backup <out.p12>   export certificate + key as .p12 (password from
                     P12_PASSWORD)
  help [command]     display help for command"#,
    ),
    (
        "cert backup",
        r#"Usage: w1giv cert backup [options] <out.p12>

export certificate + key as .p12 (password from P12_PASSWORD)

Options:
  -h, --help  display help for command"#,
    ),
    (
        "cert request",
        r#"Usage: w1giv cert request [options] <out.tq5>

make a new key pair and a .tq5 request for ARRL (fields from CRQ_* env)

Options:
  -h, --help  display help for command"#,
    ),
    (
        "cert import",
        r#"Usage: w1giv cert import [options] <file>

install the .tq6 ARRL sends back (or a .p12 backup)

Options:
  -h, --help  display help for command"#,
    ),
    (
        "clublog status",
        r#"Usage: w1giv clublog status [options]

linked or not, QSOs uploaded, waiting, refused, matched

Options:
  --json
  -h, --help  display help for command"#,
    ),
    (
        "wrl sync",
        r#"Usage: w1giv wrl sync [options]

upload what World Radio League is missing or has an old version of, take off
what left the log

Options:
  --retry-errors   send QSOs World Radio League refused before again
  --allow-deletes  take many QSOs off World Radio League in one run (more than
                   25 or 5% are held, in case a profile was dropped by mistake)
  -h, --help       display help for command"#,
    ),
    (
        "wrl status",
        r#"Usage: w1giv wrl status [options]

linked or not, QSOs uploaded, waiting, refused

Options:
  --json
  -h, --help  display help for command"#,
    ),
    (
        "hamqth status",
        r#"Usage: w1giv hamqth status [options]

linked or not, QSOs uploaded, waiting, refused, found in the other log

Options:
  --json
  -h, --help  display help for command"#,
    ),
    (
        "cert list",
        r#"Usage: w1giv cert list [options]

Options:
  -h, --help  display help for command"#,
    ),
];

/// Help to print and where: asked for (stdout, exit 0), or instead of what is missing (stderr, exit 1).
pub struct Said {
    pub text: &'static str,
    pub asked: bool,
}

fn of(path: &str) -> Option<&'static str> {
    HELP.iter().find(|(p, _)| *p == path).map(|(_, t)| *t)
}

/// The command the first words name, as far as they do.
fn path_of(words: &[&str]) -> String {
    let mut path = String::new();
    for w in words {
        let next = format!("{path} {w}").trim_start().to_string();
        if of(&next).is_none() {
            break;
        }
        path = next;
    }
    path
}

fn said(path: &str, asked: bool) -> Option<Said> {
    of(path).map(|text| Said { text, asked })
}

/// Whether these words are answered with help alone.
pub fn wanted(words: &[String]) -> Option<Said> {
    let words: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .take_while(|w| *w != "--")
        .collect();
    let plain: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| !w.starts_with('-'))
        .collect();
    let group = |p: &str| {
        HELP.iter()
            .any(|(k, _)| k.strip_prefix(p).is_some_and(|r| r.starts_with(' ')))
    };
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return said(&path_of(&plain), true);
    }
    match words.as_slice() {
        [] => said("", false),
        // `help x y` is the help of `x`; of a word there is none, the program's, as an error
        ["help", rest @ ..] => match rest.first() {
            None => said("", true),
            Some(w) => said(w, true).or_else(|| said("", false)),
        },
        [g] if group(g) => said(g, false),
        [g, "help", rest @ ..] if group(g) => match rest.first() {
            None => said(g, true),
            Some(w) => said(&format!("{g} {w}"), true).or_else(|| said(g, false)),
        },
        _ => None,
    }
}
