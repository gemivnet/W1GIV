use super::*;

fn c(id: i64, ts: &str, band: &str, mode: &str, confirmed: bool) -> Contact {
    Contact {
        id,
        ts: ts.into(),
        band: band.into(),
        mode: mode.into(),
        confirmed,
    }
}

#[test]
fn contacts_are_picked_unconfirmed_first_then_newest() {
    let all = vec![
        c(1, "2026-01-01", "20M", "FT8", true),
        c(2, "2026-06-01", "20M", "FT8", false),
        c(3, "2025-01-01", "40M", "CW", false),
        c(4, "2026-05-01", "20M", "FT8", false),
    ];
    assert_eq!(pick_contacts(&all, 3), vec![3, 2, 4]);
    assert_eq!(pick_contacts(&all, 1), vec![3]);
    assert_eq!(pick_contacts(&[], 3), Vec::<i64>::new());
    // nothing confirmed: the newest, then another band or mode before a repeat
    let all = vec![
        c(1, "2026-03-01", "20M", "FT8", false),
        c(2, "2026-02-01", "20M", "FT8", false),
        c(3, "2026-01-01", "40M", "FT8", false),
    ];
    assert_eq!(pick_contacts(&all, 2), vec![1, 3]);
    let twice = vec![
        c(1, "2026-03-01", "2M", "FM", false),
        c(2, "2026-03-01", "2M", "FM", false),
    ];
    assert_eq!(pick_contacts(&twice, 3).len(), 1);
}

fn addr() -> Address {
    Address {
        name: "Pat  Example".into(),
        street: "12 Main St".into(),
        city: "Springfield".into(),
        state: "co".into(),
        zip: "80000".into(),
        country: "United States".into(),
        ..Address::default()
    }
}

#[test]
fn a_us_address_in_capitals_with_attention_first_and_no_country() {
    assert_eq!(
        address_lines(&addr(), "k1abc", false, 4),
        vec![
            "ATTN K1ABC",
            "PAT EXAMPLE",
            "12 MAIN ST",
            "SPRINGFIELD CO 80000"
        ]
    );
}

#[test]
fn overseas_the_country_is_last_and_in_english() {
    let a = Address {
        name: "Jan".into(),
        street: "Hauptstr. 1".into(),
        city: "Berlin".into(),
        zip: "10115".into(),
        country: "Fed. Rep. of Germany".into(),
        ..Address::default()
    };
    assert_eq!(
        address_lines(&a, "DL1XX", true, 5),
        vec![
            "ATTN DL1XX",
            "JAN",
            "HAUPTSTR. 1",
            "BERLIN, 10115",
            "GERMANY"
        ]
    );
    assert_eq!(postal_country("England"), "UNITED KINGDOM");
}

#[test]
fn too_many_lines_put_attention_on_the_name_and_drop_nothing() {
    let mut a = addr();
    assert_eq!(
        address_lines(&a, "K1ABC", false, 3),
        vec![
            "ATTN K1ABC, PAT EXAMPLE",
            "12 MAIN ST",
            "SPRINGFIELD CO 80000"
        ]
    );
    a.country = "Canada".into();
    assert_eq!(
        address_lines(&a, "K1ABC", true, 4),
        vec![
            "ATTN K1ABC, PAT EXAMPLE",
            "12 MAIN ST",
            "SPRINGFIELD, CO 80000",
            "CANADA"
        ]
    );
    a.attn = "Trustee".into();
    for max in [3, 4] {
        let l = address_lines(&a, "K1ABC", true, max);
        assert!(l.len() <= max, "{l:?}");
        assert!(l[0].starts_with("ATTN K1ABC"), "{l:?}");
        assert_eq!(l.last().map(String::as_str), Some("CANADA"));
        let all = l.join(", ");
        for kept in ["TRUSTEE", "12 MAIN ST", "SPRINGFIELD", "80000"] {
            assert!(all.contains(kept), "{kept} in {l:?}");
        }
    }
    a.name = String::new();
    a.attn = String::new();
    assert_eq!(address_lines(&a, "K1ABC", false, 3)[0], "ATTN K1ABC");
    a.street = String::new();
    assert!(address_lines(&a, "K1ABC", true, 4).is_empty());
}

#[test]
fn a_us_address_without_a_state_or_a_full_zip_is_short() {
    assert!(!short_us_address(&addr()));
    for (state, zip) in [("", "80000"), ("CO", "1000"), ("CO", ""), ("", "")] {
        let a = Address {
            state: state.into(),
            zip: zip.into(),
            ..addr()
        };
        assert!(short_us_address(&a), "{state} {zip}");
    }
}

#[test]
fn how_to_answer_direct_always_lotw_while_unconfirmed_bureau_never() {
    let v = QslVia::decide(true, false, None);
    assert_eq!((v.direct, v.buro, v.lotw), (true, false, true));
    // already confirmed there
    assert!(!QslVia::decide(false, false, None).lotw);
    // they said they do not use it
    assert!(!QslVia::decide(true, true, None).lotw);
    for u in [false, true] {
        assert!(QslVia::decide(u, false, None).direct);
        assert!(!QslVia::decide(u, false, None).buro);
    }
    // what was ticked by hand counts, each one by itself
    let v = QslVia::decide(true, true, Some("buro,lotw"));
    assert_eq!((v.direct, v.buro, v.lotw), (false, true, true));
    let v = QslVia::decide(true, false, Some(""));
    assert_eq!((v.direct, v.buro, v.lotw), (false, false, false));
}

#[test]
fn a_move_is_a_different_state_or_zip() {
    assert!(moved(("CO", "80000"), ("TX", "75000")));
    assert!(moved(("CO", "80000"), ("CO", "80001")));
    assert!(!moved(("co", "80000-1234"), ("CO", "80000")));
    assert!(!moved(("", ""), ("CO", "80000")));
    // states alone are enough
    assert!(moved(("CO", ""), ("TX", "")));
}

fn sheet() -> SheetData {
    let one = |ts: &str, band: &str, freq: &str| SheetContact {
        ts: ts.into(),
        band: band.into(),
        freq: freq.into(),
        mode: "FT8".into(),
        rst_sent: "-07".into(),
        rig: "Example 100".into(),
        antenna: "Dipole".into(),
        power: "40".into(),
        my_grid: "DM79".into(),
        ..SheetContact::default()
    };
    SheetData {
        call: "K1ABC".into(),
        contacts: vec![
            one("2026-12-28T14:32:00.000Z", "20M", "14.074000"),
            one("2026-12-27T01:05:00.000Z", "40M", ""),
        ],
        ..SheetData::default()
    }
}

fn lines(b: &[Box_], label: &str) -> Vec<String> {
    b.iter()
        .find(|x| x.label == label)
        .map(|x| x.lines.clone())
        .unwrap_or_default()
}

#[test]
fn the_boxes_are_filled_in_the_order_of_the_card() {
    let b = boxes(&Layout::default(), &sheet());
    assert_eq!(
        b.iter().map(|x| x.no).collect::<Vec<_>>(),
        [0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
    );
    assert_eq!(lines(&b, "To radio"), ["K1ABC"]);
    assert_eq!(lines(&b, "Via"), [""]);
    assert_eq!(lines(&b, "Date"), ["28 DEC 26", "27 DEC 26"]);
    assert_eq!(lines(&b, "UTC"), ["1432", "0105"]);
    assert_eq!(lines(&b, "Band / MHz"), ["20m 14.074", "40m"]);
    assert_eq!(lines(&b, "Rig"), ["Example 100"]);
    // the label already says W
    assert_eq!(lines(&b, "Pwr W"), ["40"]);
    let ticked = |l: &str| {
        b.iter()
            .find(|x| x.label == l)
            .unwrap()
            .ticks
            .iter()
            .filter(|t| t.on)
            .map(|t| t.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ticked("QSL"), ["PSE"]);
    assert_eq!(ticked("Pse QSL via"), ["DIRECT"]);
    assert!(b.iter().all(|x| !x.missing), "{b:?}");
}

#[test]
fn a_power_box_without_the_unit_writes_it() {
    let mut l = Layout::default();
    l.fields
        .iter_mut()
        .find(|f| f.value == "power")
        .unwrap()
        .label = "Power".into();
    assert_eq!(lines(&boxes(&l, &sheet()), "Power"), ["40 W"]);
}

#[test]
fn a_missing_report_is_said_and_thanks_replaces_please() {
    let mut d = sheet();
    d.contacts[1].rst_sent = String::new();
    d.answering = true;
    d.via = "K9ZZ".into();
    let b = boxes(&Layout::default(), &d);
    assert!(b.iter().find(|x| x.label == "Ur RST").unwrap().missing);
    assert_eq!(lines(&b, "QSL"), ["TNX"]);
    assert_eq!(lines(&b, "To radio"), ["K1ABC"]);
    assert_eq!(lines(&b, "Via"), ["K9ZZ"]);
    // a card without a box for the manager writes it after the call
    let mut l = Layout::default();
    l.fields.retain(|f| f.value != "via");
    assert_eq!(lines(&boxes(&l, &d), "To radio"), ["K1ABC via K9ZZ"]);
}

#[test]
fn preprinted_boxes_and_rows_over_the_card_are_left_out() {
    let mut l = Layout {
        contact_rows: 1,
        ..Default::default()
    };
    l.fields[0].preprinted = true;
    let b = boxes(&l, &sheet());
    assert!(b.iter().all(|x| x.label != "To radio"));
    assert_eq!(lines(&b, "Date"), ["28 DEC 26"]);
}

#[test]
fn dates_and_times_in_every_format() {
    let t = "2026-01-05T09:07:00.000Z";
    assert_eq!(date(t, "iso"), "2026-01-05");
    assert_eq!(date(t, "mdy"), "01/05/26");
    assert_eq!(date(t, "dmy"), "05/01/26");
    assert_eq!(date(t, "dd_mon_yyyy"), "05 JAN 2026");
    assert_eq!(date(t, ""), "05 JAN 26");
    assert_eq!(utc(t, "colon"), "09:07");
    assert_eq!(date("junk", ""), "");
    assert_eq!(date("2026-99-99T00:00", ""), "2026-99-99");
    assert_eq!(utc("é", ""), "");
}

#[test]
fn a_layout_out_of_range_is_refused() {
    assert!(Layout::default().check().is_ok());
    for bad in [
        Layout {
            contact_rows: 0,
            ..Layout::default()
        },
        Layout {
            contact_rows: 5,
            ..Layout::default()
        },
        Layout {
            width_in: f64::NAN,
            ..Layout::default()
        },
        Layout {
            fields: vec![Field {
                value: "nope".into(),
                ..Field::default()
            }],
            ..Layout::default()
        },
    ] {
        assert!(bad.check().is_err());
    }
}

#[test]
fn a_file_name_says_who_and_which_side() {
    let g = guess("K1ABC_front.jpg", "W9ZZZ");
    assert_eq!(
        (g.calls.clone(), g.side),
        (vec!["K1ABC".to_string()], "front")
    );
    assert_eq!(g.stem, guess("k1abc-BACK.png", "W9ZZZ").stem);
    assert_eq!(guess("IMG_1234.jpg", "W9ZZZ").calls, Vec::<String>::new());
    assert_eq!(
        guess("W9ZZZ to DL1XX eqsl.png", "W9ZZZ").calls,
        vec!["DL1XX"]
    );
    assert_eq!(guess("eqsl-K1ABC.jpg", "").source, "eqsl");
    assert_eq!(guess("", "").stem, "");
    assert_eq!(guess("../../etc/passwd", "").calls, Vec::<String>::new());
}

#[test]
fn a_page_becomes_its_qsl_sentences() {
    let html = "<html><style>.card{}</style><script>var direct='QSL';</script><body><h1>K1ABC</h1><p>I like dogs. \
                Please send your QSL card direct to my address on QRZ.com. No S.A.S.E. needed!</p><!-- QSL secret --></body></html>";
    let t = page_text(html, 5000);
    assert!(!t.contains("var direct") && !t.contains("secret") && !t.contains(".card"));
    let s = qsl_sentences(&t);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(s[0].starts_with("Please send"));
    assert_eq!(page_text("<p>é無 🙂</p>", 3).chars().count(), 3);
    assert_eq!(page_text("<unclosed", 100), "");
}

#[test]
fn a_card_says_ssb_not_the_sideband() {
    let mut s = sheet();
    for c in &mut s.contacts {
        c.mode = "USB".into();
    }
    let b = boxes(&Layout::default(), &s);
    assert!(lines(&b, "Mode").iter().all(|m| m == "SSB"));
}

#[test]
fn a_very_large_page_is_read_quickly_and_only_so_far() {
    // scripts by the thousand: one pass, not one per script
    let mut html = "<script>x</script><p>QSL direct.</p>".repeat(100_000);
    html.push_str(&"<p>nothing</p>".repeat(100_000));
    let began = std::time::Instant::now();
    let text = page_text(&html, 3_000_000);
    assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
    assert!(text.len() < 2_100_000);
    assert!(text.starts_with("QSL direct."));
}

#[test]
fn a_name_is_not_written_twice() {
    let line = |name: &str, attn: &str| {
        let a = Address {
            name: name.into(),
            attn: attn.into(),
            ..addr()
        };
        address_lines(&a, "K1ABC", false, 5)[1].clone()
    };
    for (name, attn) in [
        ("ANN B EXAMPLE", "Ann B Example"),
        ("Ann B Example", "ANN EXAMPLE"),
        ("Ann Example", "Dr. Ann B. Example"),
        ("Ann \"Annie\" Example", "Ann Example Jr"),
    ] {
        let l = line(name, attn);
        assert_eq!(l, name.to_uppercase(), "{attn}");
    }
    // another person or a club is kept
    assert_eq!(
        line("Sample Radio Club", "Ann Example"),
        "SAMPLE RADIO CLUB, ANN EXAMPLE"
    );
    assert_eq!(line("", "Ann Example"), "ANN EXAMPLE");
}
