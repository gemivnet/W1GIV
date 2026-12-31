//! The table of real and made-up `qslmgr` lines and what each must come to. K1ABC and W9ZZZ are invented.

use super::*;

const OWN: &str = "W9ZZZ";

fn check(cases: &[&str], want: Said) {
    let mut wrong = vec![];
    for c in cases {
        let s = read_qslmgr(c, OWN);
        if s.said() != want {
            wrong.push(format!("{c:?} -> {:?} {s:?}", s.said()));
        }
    }
    assert!(wrong.is_empty(), "wanted {want:?}:\n{}", wrong.join("\n"));
}

#[test]
fn direct_and_paper_replies() {
    check(
        &[
            "LOTW, DIRECT",
            "DIRECT",
            "Direct",
            "QSL DIRECT",
            "VIA DIRECT",
            "YES PAPER OR EQSL",
            "VIA DIRECT. NO SASE NEEDED. LOTW PREFERRED",
            "SASE IS APPRECIATED",
            "QSL DIRECT (SASE APPRECIATED, NOT REQUIRED)",
            "QRZ, LOTW, DIRECT (NO SASE REQUIRED) NO BUREAU PLS",
            "QRZ / LOTW / WILL REPLY TO PAPER QSL'S",
            "PSE NO EQSL, QSL VIA W2 BURO, DIRECT, OR LOTW",
            "DIRECT OR BURO",
            "BURO OR DIRECT",
            "DIRECT, BUREAU, LOTW, EQSL",
            "PAPER CARDS WELCOME",
            "I REPLY TO ALL PAPER CARDS",
            "ALL CARDS ANSWERED",
            "DIRECT ONLY",
            "ONLY DIRECT",
            "QSL ONLY DIRECT OR LOTW",
            "SASE NOT REQUIRED",
            "SASE IS NOT NEEDED",
            "NO SASE NECESSARY, PAPER CARDS WELCOME",
            "SASE OPTIONAL",
            "NO NEED FOR SASE, DIRECT IS FINE",
            "TARJETA DIRECTA",
            "QSL VIA DIRECTA O LOTW",
            "QSL DIRETTA",
            "PER QSL DIRETTA O BUREAU",
            "QSL DIREKT ODER BÜRO",
            "QSL EN DIRECTE OU BUREAU",
            "QSL VIA DIRETO OU LOTW",
            "LOTW AND PAPER QSL",
            "DIRECT, NO EQSL",
            "NO EQSL. DIRECT OK",
            "PAPER QSL: YES",
            "PAPEL O LOTW",
            "DIRECT/LOTW/EQSL",
            "DIRECT QSL ONLY WITH NO SASE REQUIRED",
            "DX SEND 2 GS. US STATIONS DIRECT IS FINE",
            "QSL VIA BURO DIRECT LOTW EQSL",
        ],
        Said::Replies,
    );
}

#[test]
fn an_envelope_or_money_is_asked_for() {
    check(
        &[
            "USE LOTW AS PRIMARY, BUT WILL QSL UPON RECEIPT OF YOURS W/SASE",
            "SEND SASE WILL RESPOND.",
            "SASE ONLY - USE EMAIL TO REQUEST ADDRESS",
            "QRZ, LOTW, OR SASE",
            "QRZ / LOTW / ( DIRECT $2USD)",
            "PREFER LOTW, SASE PLEASE, NO E QSL, NO BUREAU",
            "OQRS OR SAE + 3 GREEN STAMPS",
            "DIRECT WITH SASE",
            "DIRECT W/ SASE",
            "DIRECT + SASE",
            "SASE",
            "PLEASE INCLUDE SASE",
            "S.A.S.E. REQUIRED",
            "S.A.E. + 2 IRC",
            "DIRECT WITH SELF ADDRESSED STAMPED ENVELOPE",
            "DIRECT: 2$",
            "DIRECT 3 USD",
            "QSL DIRECT WITH 2 GREENSTAMPS",
            "DIRECT + RETURN ENVELOPE",
            "DIRECT, DOLLAR FOR POSTAGE",
            "NO PAPER UNLESS SASE",
            "DIRECTA CON SOBRE AUTODIRIGIDO",
            "DIRETTA CON BUSTA PREAFFRANCATA",
            "DIREKT MIT FRANKIERTEM RÜCKUMSCHLAG",
            "DIRECT AVEC ENVELOPPE TIMBREE",
            "DIRETO COM ENVELOPE SELADO",
            "IRC REQUIRED",
            "SASE OR NO REPLY",
            "DIRECT US$2",
            "5 EURO FOR DIRECT",
            "STAMPED SELF-ADDRESSED ENVELOPE",
        ],
        Said::Envelope,
    );
}

#[test]
fn through_a_manager() {
    check(
        &[
            "K1ABC TRUSTEE",
            "VIA K1ABC BURO- DIRECT- LOTW",
            "QSL VIA K1ABC (ONLY DIRECT)",
            "K1ABC",
            "VIA K1ABC",
            "QSL VIA K1ABC",
            "MGR K1ABC",
            "QSL MANAGER K1ABC",
            "PSE QSL VIA K1ABC",
            "QSL VIA EA5ZZ DIRECT",
            "K1ABC IS MY QSL MANAGER",
        ],
        Said::Manager,
    );
    assert_eq!(
        read_qslmgr("VIA K1ABC BURO- DIRECT- LOTW", OWN)
            .manager
            .as_deref(),
        Some("K1ABC")
    );
    assert_eq!(
        read_qslmgr("K1ABC TRUSTEE", OWN).manager.as_deref(),
        Some("K1ABC")
    );
}

#[test]
fn a_call_that_is_not_a_manager() {
    // its own call, a district bureau, a call only mentioned in passing
    for c in [
        "VIA W9ZZZ",
        "QSL VIA W2 BURO",
        "I ALSO OPERATE AS K1ABC FROM THE CABIN",
        "DIRECT OR LOTW",
    ] {
        assert_eq!(read_qslmgr(c, OWN).manager, None, "{c}");
    }
}

#[test]
fn bureau_only() {
    check(
        &[
            "VIA BURO",
            "VIA BUREAU",
            "QSL VIA BUREAU ONLY",
            "BURO ONLY",
            "VIA BURO OR LOTW",
            "BUREAU, NO DIRECT",
            "NO DIRECT, BURO OK",
            "100% QSL VIA BUREAU",
            "NUR BÜRO",
            "SOLO BURO",
            "QSL VIA DARC BUERO",
        ],
        Said::Bureau,
    );
}

#[test]
fn plain_refusals() {
    check(
        &[
            "VIA LOTW ONLY NO CARDS PLEASE",
            "VIA LOTW ONLY",
            "LOTW ONLY",
            "ONLY LOTW",
            "QRZ & LOTW ONLY FOR CONFIRMATIONS - NO PAPER - NO E-CARDS",
            "NO PAPER CARDS",
            "NO CARDS PLEASE",
            "NO QSL CARDS",
            "NO PAPER QSL",
            "NO PAPER, LOTW ONLY",
            "EQSL ONLY",
            "LOTW AND EQSL ONLY",
            "ONLY VIA LOTW",
            "DO NOT SEND CARDS",
            "DON'T SEND PAPER CARDS",
            "PLEASE DO NOT SEND ME A CARD",
            "I DO NOT COLLECT QSL CARDS",
            "PAPER CARDS NOT ACCEPTED",
            "CARDS NO LONGER ACCEPTED",
            "NO LONGER SENDING CARDS",
            "NO QSL",
            "NO QSL PLEASE",
            "NO DIRECT",
            "PAPERLESS - LOTW",
            "ELECTRONIC QSL ONLY - LOTW",
            "SOLO LOTW",
            "SOLO LOTW Y EQSL",
            "NO TARJETAS",
            "NO ENVIAR TARJETAS, SOLO LOTW",
            "SOLO LOTW, NIENTE CARTOLINE",
            "NO QSL CARTACEE",
            "NUR LOTW",
            "KEINE QSL KARTEN",
            "KEINE PAPIERKARTEN",
            "UNIQUEMENT LOTW",
            "PAS DE CARTES PAPIER",
            "SEULEMENT LOTW ET EQSL",
            "SOMENTE LOTW",
            "APENAS LOTW E EQSL",
            "NAO ENVIE CARTOES",
            "SEM CARTOES",
            "SILENT KEY",
            "LOTW ONLY. NO SASE, NO CARDS",
            "I DONT DO PAPER. LOTW OR EQSL",
        ],
        Said::No,
    );
}

#[test]
fn nothing_said_is_never_a_no() {
    check(
        &[
            "",
            "QRZ, LOTW, EQSL",
            "LOTW",
            "LOTW PREFERRED",
            "PREFER LOTW",
            "EQSL",
            "SEE QSL POLICY BELOW.",
            "SEE BIO",
            "NONE",
            "N/A",
            "-",
            "73",
            "NO EQSL",
            "NO BUREAU",
            "NO BUREAU PLEASE",
            "NO E-QSL",
            "PSE NO EQSL",
            "QSL INFO ON MY PAGE",
            "LOTW + CLUBLOG",
            "UPLOADS TO LOTW DAILY",
            "NOT SURE YET",
            "NO PROBLEM, LOTW",
            "THANKS FOR THE CONTACT",
            "Ünïcödé 無線 ✓",
            "NO DIRECT CARDS... ACTUALLY DIRECT IS OK",
        ],
        Said::Nothing,
    );
}

#[test]
fn friendly_words_are_only_probably() {
    check(
        &["100% QSL", "QSL 100%", "PSE QSL", "100% QSL LOTW EQSL"],
        Said::Probably,
    );
}

#[test]
fn a_bio_reads_only_sentences_about_confirming() {
    let b = |s: &[&str]| read_bio(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>()).said();
    assert_eq!(b(&["I have no direct family in the hobby."]), Said::Nothing);
    assert_eq!(
        b(&["My SD card died and the sound card too."]),
        Said::Nothing
    );
    assert_eq!(
        b(&["I have a wall of QSL cards from the old days."]),
        Said::Probably
    );
    assert_eq!(b(&["I reply to every paper card I get."]), Said::Replies);
    assert_eq!(b(&["QSL direct or via the bureau."]), Said::Replies);
    assert_eq!(
        b(&["Please, no paper cards.", "I upload to LoTW."]),
        Said::No
    );
    assert_eq!(b(&["For a card send an SASE."]), Said::Envelope);
    assert_eq!(b(&["I upload every contact to LoTW."]), Said::Nothing);
    assert_eq!(b(&[]), Said::Nothing);
}

#[test]
fn odd_text_never_panics() {
    for c in [
        "\0\0\0",
        "((((",
        "----",
        "NO NO NO NO",
        "ONLY ONLY",
        "$$$$",
        "ß ŒÆ ñ",
        "🙂 QSL 🙂",
        &"NO ".repeat(2000),
    ] {
        let _ = read_qslmgr(c, "").said();
        let _ = read_bio(&[c.to_string()]).said();
    }
}

#[test]
fn how_far_a_refusal_reaches() {
    // a word that is not about cards ends it, and so does the next ONLY
    for c in ["NO PROBLEM WITH CARDS", "NO LOTW ONLY CARDS"] {
        assert_ne!(read_qslmgr(c, "N0CALL").said(), Said::No, "{c}");
        assert!(!read_qslmgr(c, "N0CALL").no_paper, "{c}");
    }
    for c in ["NOT VIA K1ABC", "PLEASE NO VIA K1ABC"] {
        assert_eq!(read_qslmgr(c, "N0CALL").manager, None, "{c}");
    }
}

#[test]
fn saying_no_to_lotw() {
    for c in [
        "NO LOTW",
        "Direct only, no LoTW please",
        "I DO NOT USE LOTW",
        "no eQSL or LoTW",
        "LOTW NOT USED",
        "LoTW not supported",
        "DONT UPLOAD TO LOTW",
        "NO USO LOTW",
    ] {
        assert!(refuses_lotw(c), "{c}");
    }
    for c in [
        "LOTW, DIRECT",
        "LOTW NOT DIRECT",
        "NO PAPER LOTW ONLY",
        "NO CARDS, LOTW",
        "NOT ONLY LOTW",
        "no problem, LOTW is fine",
        "",
    ] {
        assert!(!refuses_lotw(c), "{c}");
    }
}

fn bio(text: &str) -> Signals {
    read_bio(&[text.to_string()])
}

/// The review's examples: a "no" ends at the channel it stands with.
#[test]
fn a_no_stays_with_its_channel() {
    check(
        &[
            "NO BUREAU DIRECT ONLY",
            "NO BURO DIRECT ONLY PLEASE",
            "NOT VIA BURO DIRECT PLEASE",
            "NO LOTW CARD PLEASE",
            "NO EQSL PAPER CARDS ONLY",
            "DO NOT USE LOTW PAPER CARDS ONLY",
            "NO E-QSL PLEASE SEND CARD",
            "NO CARD NECESSARY BUT WILL REPLY TO YOURS",
            "KEINE EQSL BITTE KARTE",
            "PAS DE BUREAU DIRECT SEULEMENT",
            "BURO: NO DIRECT: YES",
        ],
        Said::Replies,
    );
    check(&["BUREAU CARDS NOT ACCEPTED"], Said::Nothing);
}

#[test]
fn refusals_the_review_found_read_as_yes() {
    check(
        &[
            "PAPER: NO",
            "DIRECT: NO, LOTW: YES",
            "NOT ANSWERING CARDS",
            "NOT INTERESTED IN PAPER CARDS",
            "OUT OF CARDS",
            "NO ENVIO TARJETAS",
            "NO CONTESTO TARJETAS",
            "NON INVIO QSL CARTACEE",
            "JE NE REPONDS PAS AUX CARTES",
            "NAO ENVIO CARTAO",
        ],
        Said::No,
    );
    assert_eq!(
        bio("I no longer respond to paper QSL cards.").said(),
        Said::No
    );
    assert_eq!(
        bio("Cards sent via the bureau will not be answered.").said(),
        Said::Nothing
    );
}

#[test]
fn no_reply_without_an_envelope() {
    check(
        &[
            "NO SASE NO QSL",
            "NO REPLY WITHOUT SASE",
            "NO QSL WITHOUT SASE",
            "NO SASE = NO REPLY",
        ],
        Said::Envelope,
    );
}

#[test]
fn only_beside_a_service() {
    for t in [
        "I work only FT8 and upload to LoTW.",
        "I only upload to LoTW once a week.",
    ] {
        assert_eq!(bio(t).said(), Said::Nothing, "{t}");
    }
    assert_eq!(
        bio("I only use LoTW for contests, otherwise paper cards.").said(),
        Said::Replies
    );
}

#[test]
fn managers_named_and_refused() {
    assert_eq!(
        read_qslmgr("QSL MGR IS K4ZZZ", OWN).manager.as_deref(),
        Some("K4ZZZ")
    );
    assert_eq!(read_qslmgr("NO QSL VIA K1ABC", OWN).manager, None);
}

#[test]
fn must_stay_as_they_are() {
    check(
        &[
            "DIRECT",
            "LOTW, DIRECT",
            "QSL Direct, Bureau, QRZ, eQSL, email",
            "DIRECT NO POSTAGE NEEDED LOTW EQSL QRZED",
            "LOTW AND DIRECT QSL CARDS, NO SASE NEEDED. NO BUREAU PLEASE.",
            "PSE NO EQSL, QSL VIA W2 BURO, DIRECT, OR LOTW",
            "QRZ / LOTW / WILL REPLY TO PAPER QSL'S",
            "DIRECT - NO SASE REQUIRED",
            "VIA DIRECT. NO SASE NEEDED. LOTW PREFERRED. SWL REPORTS WELCOME",
        ],
        Said::Replies,
    );
    check(
        &["LOTW, QRZ, EQSL, ONLY. SORRY NO CARDS/ NO EMAIL CARDS"],
        Said::No,
    );
}

/// Made-up lines as stations write them: several languages, odd spacing, lower case, typos.
const WRITTEN: &[(Said, &[&str])] = &[
    (
        Said::Replies,
        &[
            "direct",
            "  QSL    DIRECT  ",
            "qsl direct or buro",
            "QSL: DIRECT, BURO, LOTW",
            "Direct!!!",
            "DIRECT...LOTW...EQSL",
            "pse qsl direct",
            "QSL direct to the address on QRZ",
            "Cards direct are welcome.",
            "I answer 100% of cards received.",
            "All QSL cards will be answered.",
            "I will reply to every card.",
            "Paper QSL cards are always welcome!",
            "I love paper cards",
            "Cards are welcome, no envelope needed.",
            "no sase needed, just send your card",
            "SASE not necessary",
            "No need to include an SASE, direct is fine",
            "Direct cards welcome. No money required.",
            "QSL direct. No IRC needed.",
            "no green stamps required, direct ok",
            "No bureau, direct only please",
            "Not a bureau member, direct is fine",
            "No buro. QSL direct.",
            "no e-qsl, direct or lotw",
            "I don't use eQSL. Paper cards welcome.",
            "No LoTW here, paper cards only",
            "NO LOTW, DIRECT OK",
            "not on lotw, send a card",
            "I do not use LoTW or eQSL, paper only",
            "No Club Log, QSL direct",
            "DIRECT: YES",
            "Direct: OK, LoTW: OK",
            "PAPER QSL: YES, EQSL: NO",
            "BUREAU: NO, DIRECT: YES",
            "LOTW: NO, DIRECT: YES",
            "EQSL - NO, PAPER - YES",
            "Buro: yes. Direct: yes.",
            "DIRECT? YES",
            "LOTW/DIRECT/BURO",
            "Direct or via bureau, both are fine",
            "Paper, LoTW and eQSL all accepted",
            "I accept cards direct and via the bureau",
            "QSL 100% direct",
            "tarjeta directa o por bureau",
            "Contesto todas las tarjetas",
            "QSL directa, sin sobre no hay problema",
            "No uso eQSL, tarjetas directas si",
            "Rispondo a tutte le cartoline",
            "QSL diretta o via bureau",
            "Niente eQSL, solo cartoline dirette",
            "Ich beantworte jede Karte",
            "QSL direkt oder über Büro",
            "Kein eQSL, Karten direkt sind willkommen",
            "Je réponds à toutes les cartes QSL",
            "QSL en direct ou via bureau",
            "Pas de LoTW, cartes en direct",
            "QSL via direto ou bureau",
            "Cartão QSL direto é bem-vindo",
            "Não uso eQSL, cartão direto",
            "no problem sending direct",
            "No worries, I answer all cards",
            "QRZ, LOTW, EQSL, DIRECT, BURO",
            "Direct without SASE is fine",
            "DIRECT, NO EMAIL REQUESTS",
            "no e mail cards, direct only",
            "Direct preferred, bureau very slow",
            "I no longer use eQSL, but I do answer paper cards",
            "cards: yes",
        ],
    ),
    (
        Said::Envelope,
        &[
            "direct with sase please",
            "Direct + SAE + $2",
            "QSL direct, please include return postage",
            "Cards without SASE will not be answered.",
            "Without SASE no QSL",
            "No SASE, no card.",
            "no sase - no reply",
            "no card without sase",
            "Direct requests without return postage will not be answered",
            "SASE required for a direct reply",
            "Please send $3 for postage",
            "Direct: 1 green stamp",
            "2 IRC or 3 USD",
            "DIRECT ONLY WITH SASE",
            "sase or via bureau",
            "I reply direct only if you include an SASE",
            "Sin SASE no contesto",
            "QSL directa con SASE",
            "Senza SASE non rispondo",
            "Direkt nur mit SASE",
            "Sans SASE pas de réponse",
            "Direto somente com SASE",
            "pse sase",
            "S A S E required",
            "Envelope and postage: include 2$",
        ],
    ),
    (
        Said::Manager,
        &[
            "qsl via k4zzz",
            "QSL MGR: K4ZZZ",
            "Manager is K4ZZZ",
            "My QSL manager is K4ZZZ, please send cards there",
            "All cards via K4ZZZ",
            "QSL mgr K4ZZZ (direct or buro)",
            "K4ZZZ manager",
            "Please QSL via EA5ZZ",
            "qsl info: via K4ZZZ",
        ],
    ),
    (
        Said::Bureau,
        &[
            "qsl via bureau",
            "Buro only please",
            "Cards via the bureau only",
            "No direct cards, use the bureau",
            "Direct: NO, Bureau: YES",
            "solo via bureau",
            "Nur über Büro",
            "QSL uniquement via bureau",
            "Somente via bureau",
            "bureau, not direct",
        ],
    ),
    (
        Said::No,
        &[
            "lotw only",
            "LoTW only!",
            "Only LoTW and eQSL.",
            "eQSL.cc only",
            "I use LoTW only.",
            "We only accept LoTW",
            "Confirmations by LoTW only",
            "Electronic QSL only",
            "no cards",
            "No cards, thanks.",
            "NO PAPER CARDS!!!",
            "no paper qsl please",
            "No paper, no bureau, no direct.",
            "I do not send or receive paper cards",
            "I don't exchange paper QSLs",
            "We do not reply to paper cards",
            "Paper cards are not answered",
            "QSL cards are not accepted.",
            "paper cards not wanted",
            "Please don't send cards, I won't reply",
            "I have stopped sending QSL cards",
            "I am no longer accepting direct cards",
            "I can not answer paper cards",
            "Sorry, unable to send cards",
            "Cards: NO",
            "QSL direct: no",
            "PAPER - NO, LOTW - YES",
            "no qsl cards pse, lotw or eqsl only",
            "QRZ Logbook and LoTW only",
            "Club Log, LoTW only",
            "I never send paper cards",
            "No direct or bureau cards",
            "no envio qsl en papel",
            "No mando tarjetas",
            "No acepto tarjetas, solo LoTW",
            "Solo eQSL y LoTW",
            "No contesto tarjetas QSL",
            "Non rispondo alle cartoline",
            "Non invio cartoline, solo LoTW",
            "No QSL cartacea",
            "Ich verschicke keine QSL Karten",
            "Keine Karten bitte",
            "Karten werden nicht beantwortet",
            "Nur LoTW und eQSL",
            "Pas de cartes QSL",
            "Je n'envoie pas de cartes",
            "Seulement LoTW",
            "Não envio cartões QSL",
            "Não respondo cartões",
            "Apenas LoTW",
            "Nunca envío tarjetas",
            "Neither direct nor bureau",
            "lotw.  no cards.",
            "NO  QSL   CARDS",
        ],
    ),
    (
        Said::Probably,
        &["100% qsl", "pls qsl", "I QSL 100%.", "PSE QSL, 73"],
    ),
    (
        Said::Nothing,
        &[
            "lotw",
            "LoTW and eQSL",
            "lotw preferred, ask me about anything else",
            "I upload to LoTW after every session",
            "Log uploaded to LoTW, eQSL and Club Log",
            "only QRP, LoTW uploads weekly",
            "I only operate CW. LoTW.",
            "Only on weekends, log goes to LoTW",
            "LoTW only for contests",
            "Email only for questions about the club",
            "No eQSL",
            "no bureau cards",
            "not a member of the bureau",
            "No bureau, sorry",
            "no lotw",
            "no eqsl cards",
            "Cards are not needed",
            "No card needed, but nice to have",
            "No need to send a card",
            "Paper cards? Ask me.",
            "I am not sure I still have cards",
            "Cards are slow these days, I do not promise anything",
            "Direct cards welcome. No paper cards.",
            "NO CARDS. DIRECT OK.",
            "I don't usually refuse a card",
            "See my page for QSL information",
            "qsl info soon",
            "tnx fer qso 73",
            "My antenna is a dipole",
            "not active at the moment",
            "",
            "???",
            "QSL?",
            "LOTV",
        ],
    ),
];

#[test]
fn as_stations_write_it() {
    let mut wrong = vec![];
    let mut n = 0;
    for (want, texts) in WRITTEN.iter().chain(WRITTEN_LATER) {
        for t in *texts {
            n += 1;
            let got = read_qslmgr(t, OWN).said();
            if got != *want {
                wrong.push(format!("{t:?} wanted {want:?} got {got:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "wrong {} of {n}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A second batch, written after the rules had settled.
const WRITTEN_LATER: &[(Said, &[&str])] = &[
    (
        Said::Replies,
        &[
            "Send your card direct, I will answer",
            "no need for sase, direct cards answered",
            "No QRZ confirmations please, paper cards and direct are fine",
            "LoTW no, direct yes",
            "EQSL: NO, DIRECT: YES",
            "not using eqsl anymore. direct or bureau.",
            "I don't do electronic QSLs, paper only",
            "No e-mail cards please. Direct only.",
            "Tarjetas directas bienvenidas, no hace falta sobre",
            "Keine eQSL, QSL direkt gerne",
            "Pas d'eQSL, carte directe OK",
            "Bureau too slow, send direct",
            "NO SASE, NO PROBLEM, CARDS WELCOME",
            "NO SASE. NO WORRIES I ANSWER ALL CARDS",
            "No card will go unanswered",
            "No need to ask, cards are answered",
        ],
    ),
    (
        Said::Envelope,
        &[
            "Direct: SASE or no card",
            "No card unless you send SASE",
            "Cards are answered only with SASE",
            "without an SASE i will not reply",
            "Return envelope and postage required",
        ],
    ),
    (
        Said::No,
        &[
            "I do not QSL by mail, no paper cards",
            "paper cards: no thanks",
            "Paper QSL - no",
            "No longer printing cards",
            "I don't have any QSL cards",
            "No incoming or outgoing cards",
            "lotw/eqsl only, no cards",
            "Ich sende keine Karten mehr",
            "No respondo tarjetas de papel",
            "Non accetto cartoline",
            "Je ne réponds plus aux cartes",
            "Não aceito cartões",
        ],
    ),
    (
        Said::Nothing,
        &[
            "I upload to LoTW only after contests",
            "Only CW, never FT8. LoTW and eQSL.",
            "No contacts are confirmed by e-mail",
            "My cards are still at the printer",
            "Do you want a card?",
            "Why not send a card?",
            "I never refuse a QSL card",
            "Not all cards are answered",
            "No eQSL. No LoTW.",
        ],
    ),
];

/// Cheap repeatable noise.
fn noise(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn read_all(text: &str) {
    let _ = read_qslmgr(text, OWN).said();
    let _ = read_bio(&[text.to_string()]).said();
    let _ = refuses_lotw(text);
}

#[test]
fn random_bytes_and_word_salad_never_panic() {
    const BITS: &[&str] = &[
        "NO", "ONLY", "SASE", "CARD", "PAPER", "DIRECT", "BURO", "LOTW", "EQSL", "QSL", "VIA",
        "K1ABC", "MGR", "IS", "WITHOUT", "REPLY", "FOR", "OR", "BE", "REQ", "THE", ":", "?", "/",
        "-", ",", ".", " ", "  ", "\n", "$", "2", "é", "ß", "無", "🙂", "\u{0}", "W/",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..1500 {
        let n = (noise(&mut seed) % 40) as usize;
        let bytes: Vec<u8> = (0..n * 3).map(|_| noise(&mut seed) as u8).collect();
        read_all(&String::from_utf8_lossy(&bytes));
        let salad: String = (0..n)
            .map(|_| {
                let w = BITS[(noise(&mut seed) as usize) % BITS.len()];
                if noise(&mut seed).is_multiple_of(3) {
                    w.to_string()
                } else {
                    format!("{w} ")
                }
            })
            .collect();
        read_all(&salad);
    }
}

#[test]
fn very_long_text_takes_linear_time() {
    // 200 KB each: anything quadratic in here runs for minutes
    for unit in [
        "NO ",
        "ONLY ",
        "CARD ",
        "NO CARD OR ",
        "NO SASE ",
        "CARD NO ",
        "DIRECT QSL ",
        "LOTW: NO, ",
        "K1ABC ",
        "NO QSL VIA ",
        "1",
        "1 ",
        "-",
        " ",
        "?",
        "PAPER: ",
        ", ONLY ",
        "A",
        "É無",
    ] {
        let text = unit.repeat(200_000 / unit.len());
        let t = std::time::Instant::now();
        read_all(&text);
        let took = t.elapsed();
        assert!(took.as_secs() < 8, "{unit:?}: {took:?}");
    }
}

/// Phrases seen in real QSL lines: the post as a channel, bureau cards, "not needed" lists.
const SEEN: &[(Said, &[&str])] = &[
    (
        Said::Replies,
        &[
            "MAIL",
            "LOTW, MAIL",
            "MAIL QTH OR LOTW",
            "EQSL, LOTW AND SNAIL MAIL",
            "100% VIA US MAIL LOTW",
            "RETURN BY MAIL ONCE RECEIVED",
            "MAIL QSL ALWAYS WELCOME",
            "LOTW, EQSL, BUREAU, BY MAIL ON REQUEST",
            "LOTW, MAIL, BUREAU",
            "U QSL ME I QSL U. SNAIL MAIL.",
            "LOTW, QRZ, PHYSICAL OR ELECTRONIC CARDS",
            "POSTAL MAIL",
            "regular mail or old style mail",
            "U.S. MAIL",
            "HARD COPY OK",
            "PHYSICAL CARDS",
            "via the postal service",
            "MAIL OR EMAIL DIGITAL",
            "DIRECT ONLY - ( NO IRC, $ OR SASE NEEDED)",
            "BUREAU DIRECT (NO SASE $ IRC REQUIRED)",
            "DIRECT NO RETURN POSTAGE NEEDED/ QSL BUREAU",
            "BUREAU DIRECT(NEED NOT , IRCS) ,LOTW",
            "EQSL, LOTW, SEND A CARD, GET A CARD. DX $2 PLEASE",
            "QSLDIRECT",
            "DIREKT",
        ],
    ),
    (
        Said::No,
        &[
            "QRZ/LOTW (NO EMAIL/MAIL/BUREAU)",
            "LOTW AND QRZ. NO HARD COPY QSL CARDS",
            "QRZ, LOTW AND CLUBLOG ONLY. NO ELECTRONIC OR PAPER QSLS",
            "ALL SENT TO QRZ & LOTW / NO EQSL AND NO PAPER",
            "I DO NOT SEND OUT CARDS IF YOU SEND ONE THEY ARE APPRECIATED",
            "LOTW AND QRZ LOGBOOK, CEASING POSTAL QSL CARDS",
            "LOTW. STOPPED POSTAL QSL CARDS",
            "LOTW. PAPER CARDS DISCONTINUED",
            "LOTW-QRZ-NO-CARDS-PSE",
            "ONLY OQRS VIA CLUB LOG - NO NEED TO SEND US YOUR QSL CARD",
            "LOTW. NO MORE PAPER QSL. GIVE YOUR MONEY TO DXPEDITIONS",
            "no snail mail",
            "no cards by mail",
        ],
    ),
    (
        Said::Envelope,
        &[
            "QSL DIRECT 4 US$ VIA PAYPAL FOR FAST REPLY",
            "SASE ONLY, NO POST CARDS",
        ],
    ),
    (
        Said::Bureau,
        &[
            "PAPER QSL VIA BUREAU THANKS",
            "QSL CARD VIA BURO, EQSL, LOTW",
            "CARD OR DX VIA THE ARRL BUREAU",
            "INCOMING QSL CARD BUREAU",
            "cards via bureau",
            "QSL cards via the bureau",
        ],
    ),
    (
        Said::Nothing,
        &[
            "VIA EMAIL",
            "NO EMAIL QSL",
            "NO EMAIL QSL CARDS. THEY HAVE NO USEFUL PURPOSE",
            "REGULAR E-MAIL ATTACHMENT",
            "E MAIL",
            concat!("MAIL: someone", "@", "example"),
            "QRZ, LOTW, EQSL, QSL CARD VIA EMAIL",
            "I PREFER NOT TO DO CARDS, BUT WILL IF YOU NEED",
            "HF QSLS LOTW ONLY, EME QSLS 100%",
            "PREFERABLY LOTW, NO IRC PLEASE",
            "PREFERABLY LOTW - NO BUREAU - NO IRC",
        ],
    ),
];

#[test]
fn as_real_lines_put_it() {
    let mut wrong = vec![];
    for (want, texts) in SEEN {
        for t in *texts {
            let got = read_qslmgr(t, OWN).said();
            if got != *want {
                wrong.push(format!("{t:?} wanted {want:?} got {got:?}"));
            }
        }
    }
    let postal = read_qslmgr("POSTAL QSL BY EMAIL REQUEST", OWN).said();
    assert!(
        matches!(postal, Said::Nothing | Said::Probably),
        "{postal:?}"
    );
    assert!(
        wrong.is_empty(),
        "wrong {}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn texts_the_second_check_found_misread() {
    check(
        &[
            "DIRECT CARDS WILL GO UNANSWERED",
            "I REFUSE PAPER CARDS",
            "PAPER CARDS ARE DISCARDED",
            "NO CARDS, SASE OR NOT",
        ],
        Said::No,
    );
    check(
        &[
            "NO CARD WILL BE IGNORED",
            "I HAVE NOT GIVEN UP ON PAPER CARDS",
        ],
        Said::Replies,
    );
    // a refusal refused is left open, not turned into a promise or a no
    check(&["I NEVER REFUSE A CARD"], Said::Nothing);
    for bio in [
        "Paper cards received will not be answered.",
        "Sorry but I have given up on paper cards.",
    ] {
        assert_eq!(read_bio(&[bio.to_string()]).said(), Said::No, "{bio}");
    }
    for text in [
        "LOTW IS NOT USED HERE",
        "I am not a member of LoTW.",
        "I do not participate in LoTW.",
        "NO ELECTRONIC QSL (LOTW, EQSL)",
    ] {
        assert!(refuses_lotw(text), "{text}");
    }
    for text in ["NO ELECTRONIC QSL EXCEPT LOTW", "I AM A MEMBER OF LOTW"] {
        assert!(!refuses_lotw(text), "{text}");
    }
}

/// Cards asked for online, refusals beside something else, an address written out: what the 2026-12-31 audit found.
#[test]
fn online_requests_and_plain_refusals_are_told_apart() {
    check(
        &[
            "OQRS only",
            "ClubLog OQRS",
            "NO IRCS -OQRS CLUBLOG-",
            "LoTW, Direct via OQRS, NO eQSL",
        ],
        Said::Online,
    );
    check(
        &[
            "NO all sent to QRZ & LOTW / no EQSL and no paper",
            "I do not send QSL. Please don't either",
            "I do not send QSL please don't either",
        ],
        Said::No,
    );
    check(
        &["12 Invented Rd, Sampletown OK 74000 or BUREAU"],
        Said::Replies,
    );
    check(&["Direct/OQRS Clublog (paypal: ask me)"], Said::Envelope);
    let via = read_qslmgr("QSL Via ONLY N0CALL ANN Thank you", OWN);
    assert_eq!(
        (via.said(), via.manager.as_deref()),
        (Said::Manager, Some("N0CALL"))
    );
}
