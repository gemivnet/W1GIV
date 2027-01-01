use super::*;

fn facts() -> Facts {
    Facts {
        call: "K1ABC".into(),
        ..Facts::default()
    }
}
fn words(w: &str) -> Facts {
    Facts {
        qslmgr: Some((w.into(), "2026-01-02".into())),
        ..facts()
    }
}
fn mark(yes: bool) -> Option<Mark> {
    Some(Mark {
        via: None,
        yes,
        date: "2026-03-01T00:00:00.000Z".into(),
        reason: String::new(),
    })
}
fn late(days: i64, overseas: bool) -> Option<Unanswered> {
    Some(Unanswered {
        mailed: "2025-01-01T00:00:00.000Z".into(),
        days,
        overseas,
    })
}
fn v(f: Facts) -> Verdict {
    judge(&f).verdict
}

#[test]
fn nothing_known_is_unknown() {
    assert_eq!(v(facts()), Verdict::Unknown);
    assert_eq!(v(words("QRZ, LOTW, EQSL")), Verdict::Unknown);
    assert_eq!(
        v(Facts {
            has_address: Some(false),
            ..facts()
        }),
        Verdict::Unknown
    );
}

#[test]
fn his_mark_beats_every_other_source() {
    let yes = Facts {
        mark: mark(true),
        ..words("VIA LOTW ONLY NO CARDS PLEASE")
    };
    assert_eq!(v(yes), Verdict::ConfirmedYes);
    let no = Facts {
        mark: mark(false),
        ..words("DIRECT")
    };
    assert_eq!(v(no), Verdict::ConfirmedNo);
    let envelope = Facts {
        mark: mark(true),
        ..words("SASE ONLY")
    };
    assert_eq!(v(envelope), Verdict::ConfirmedYes);
    let late_but_marked = Facts {
        mark: mark(true),
        unanswered: late(900, false),
        ..facts()
    };
    assert_eq!(v(late_but_marked), Verdict::ConfirmedYes);
}

#[test]
fn a_later_paper_card_clears_a_no_and_says_so() {
    let f = Facts {
        mark: mark(false),
        paper_from_them: Some("2026-04-01".into()),
        ..facts()
    };
    let j = judge(&f);
    assert_eq!(j.verdict, Verdict::Replies);
    assert!(j.mark_cleared);
    assert!(j.evidence[0].words.contains("cleared"));
    // a card that came before he made up his mind does not
    let f = Facts {
        mark: mark(false),
        paper_from_them: Some("2026-02-01".into()),
        ..facts()
    };
    let j = judge(&f);
    assert_eq!(j.verdict, Verdict::ConfirmedNo);
    assert!(!j.mark_cleared);
}

#[test]
fn their_card_outweighs_their_words() {
    let f = Facts {
        paper_from_them: Some("2025-05-05".into()),
        ..words("LOTW ONLY")
    };
    assert_eq!(v(f), Verdict::Replies);
}

#[test]
fn words_outweigh_the_bio_the_flag_and_the_licence() {
    let f = Facts {
        bio: vec!["No paper cards please.".into()],
        ..words("DIRECT")
    };
    assert_eq!(v(f), Verdict::Replies);
    let f = Facts {
        mqsl: Some(true),
        ..words("VIA LOTW ONLY")
    };
    assert_eq!(v(f), Verdict::SuspectedNo);
    let f = Facts {
        mqsl: Some(false),
        ..words("DIRECT")
    };
    assert_eq!(v(f), Verdict::Replies);
}

#[test]
fn the_bio_speaks_when_the_line_says_nothing() {
    let f = Facts {
        bio: vec!["Please send your QSL card direct.".into()],
        ..words("SEE BIO")
    };
    assert_eq!(v(f), Verdict::Replies);
    let f = Facts {
        bio: vec!["I do not collect paper cards.".into()],
        ..facts()
    };
    assert_eq!(v(f), Verdict::SuspectedNo);
    let f = Facts {
        bio: vec!["Cards need an SASE.".into()],
        ..facts()
    };
    assert_eq!(v(f), Verdict::Envelope);
}

#[test]
fn the_flag_alone_is_weak() {
    assert_eq!(
        v(Facts {
            mqsl: Some(true),
            ..facts()
        }),
        Verdict::Probably
    );
    assert_eq!(
        v(Facts {
            mqsl: Some(false),
            ..facts()
        }),
        Verdict::Unknown
    );
}

#[test]
fn a_dead_licence_only_suspects() {
    let f = Facts {
        license_status: Some("Expired".into()),
        ..facts()
    };
    assert_eq!(v(f), Verdict::SuspectedNo);
}

#[test]
fn the_limits_are_six_months_at_home_and_twelve_overseas() {
    let f = |d, o| Facts {
        unanswered: late(d, o),
        ..facts()
    };
    assert_eq!(v(f(182, false)), Verdict::Unknown);
    assert_eq!(v(f(183, false)), Verdict::SuspectedNo);
    assert_eq!(v(f(364, true)), Verdict::Unknown);
    assert_eq!(v(f(365, true)), Verdict::SuspectedNo);
    assert!(judge(&f(183, false)).overdue);
    assert!(!judge(&f(182, false)).overdue);
}

#[test]
fn no_answer_does_not_overrule_their_words_to_a_no() {
    let f = Facts {
        unanswered: late(400, false),
        ..words("DIRECT")
    };
    let j = judge(&f);
    assert_eq!(j.verdict, Verdict::Probably);
    assert!(j.overdue);
    // a card from them since is an answer
    let f = Facts {
        unanswered: late(400, false),
        paper_from_them: Some("2025-06-01".into()),
        ..facts()
    };
    let j = judge(&f);
    assert_eq!(j.verdict, Verdict::Replies);
    assert!(!j.overdue);
}

#[test]
fn the_evidence_keeps_the_exact_words_and_date() {
    let j = judge(&words("  Via LoTW only, no cards please  "));
    assert_eq!(j.evidence[0].words, "Via LoTW only, no cards please");
    assert_eq!(j.evidence[0].date.as_deref(), Some("2026-01-02"));
    assert_eq!(j.evidence[0].says, "no");
}

#[test]
fn the_manager_comes_from_the_line() {
    let j = judge(&words("VIA K9ZZ DIRECT"));
    assert_eq!(j.verdict, Verdict::Manager);
    assert_eq!(j.manager.as_deref(), Some("K9ZZ"));
}

#[test]
fn a_few_cards_never_outweigh_the_words() {
    let j = |s: &str| judge(&words(s));
    let bad = Rate {
        mailed: 40,
        answered: 0,
    };
    let good = Rate {
        mailed: 40,
        answered: 40,
    };
    // the best record for a "probably" never passes the worst record for a "replies"
    assert!(score(&j("100% QSL"), true, good, good) < score(&j("DIRECT"), false, bad, bad));
    assert!(
        score(&j("DIRECT"), true, good, Rate::default())
            > score(&j("DIRECT"), true, bad, Rate::default())
    );
    assert_eq!(learned(Rate::default()), 0);
    assert!(
        learned(Rate {
            mailed: 1,
            answered: 1
        }) <= 1
    );
    assert!(
        learned(Rate {
            mailed: 1000,
            answered: 1000
        }) <= 9
    );
}
#[test]
fn a_contradictory_line_is_not_settled_by_one_bio_sentence() {
    // a refusal and an acceptance in one line, and one of something not understood beside a card
    for line in ["NO CARDS. DIRECT OK", "NO PRINTER, CARDS LATER"] {
        assert!(read_qslmgr(line, "K1ABC").contradicts(), "{line}");
        for bio in [
            "Please send your QSL card direct.",
            "I do not collect paper cards.",
        ] {
            let f = Facts {
                bio: vec![bio.into()],
                ..words(line)
            };
            let j = judge(&f);
            assert_eq!(j.verdict, Verdict::Unknown, "{line} / {bio}");
            let from: Vec<&str> = j.evidence.iter().map(|e| e.source).collect();
            assert_eq!(from, ["QRZ QSL info", "QRZ bio"], "{line} / {bio}");
        }
    }
}
