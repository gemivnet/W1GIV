//! What a station's own words say about paper cards: the QRZ `qslmgr` line and the QSL sentences of a bio page.
//! Pure text in, [`Signals`] out. The words are canonicalised (several languages to one token each), cut into
//! clauses, and each clause read for what it asks for and what it refuses. A refusal stays with the channel it stands
//! beside (LoTW, eQSL, the bureau, paper, direct) and ends there. When in doubt nothing is said: a station is only
//! ever called a likely "no" for plain refusals.

use regex::Regex;
use std::sync::LazyLock;

/// What a text says. Every field false or empty means it says nothing about paper.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    /// Direct cards are accepted ("DIRECT", "DIRECTA").
    pub direct: bool,
    /// Paper cards are accepted or answered.
    pub paper: bool,
    /// "100% QSL", "PSE QSL": a friendly sign, not a promise about paper.
    pub friendly: bool,
    /// Plain refusal of paper ("NO CARDS", "LOTW ONLY", "NO PAPER").
    pub no_paper: bool,
    /// "NO DIRECT".
    pub no_direct: bool,
    /// The bureau is named (and not refused).
    pub bureau: bool,
    /// A return envelope or money is asked for (not merely appreciated).
    pub envelope: bool,
    /// An envelope is mentioned as welcome or not needed: a postcard is fine.
    pub envelope_optional: bool,
    /// Another call the card goes through.
    pub manager: Option<String>,
    pub silent_key: bool,
    /// A refusal of something not understood stands beside a card: no verdict either way.
    pub unsure: bool,
    /// Cards are asked for online (OQRS), and nothing else about paper is said.
    pub online: bool,
    /// Electronic services are named.
    pub electronic: bool,
}

/// What the words alone come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Replies,
    Probably,
    Envelope,
    Manager,
    Bureau,
    /// Asked for online (OQRS), usually paid: a postcard is not what they answer.
    Online,
    No,
    Nothing,
}

impl Signals {
    pub fn said(&self) -> Said {
        if self.silent_key {
            return Said::No;
        }
        if self.envelope {
            return Said::Envelope;
        }
        let yes = self.direct || self.paper || self.envelope_optional;
        if self.no_paper {
            // a refusal and an acceptance in one text: not sure either way
            return if self.direct || self.paper || self.bureau || self.unsure {
                Said::Nothing
            } else {
                Said::No
            };
        }
        if self.unsure {
            return Said::Nothing;
        }
        if self.manager.is_some() {
            return Said::Manager;
        }
        if self.no_direct {
            return if self.direct {
                Said::Nothing
            } else if self.bureau {
                Said::Bureau
            } else if self.paper {
                Said::Nothing
            } else {
                Said::No
            };
        }
        if self.direct {
            return Said::Replies;
        }
        if self.bureau && !self.paper {
            return Said::Bureau;
        }
        if yes {
            return Said::Replies;
        }
        if self.online {
            return Said::Online;
        }
        if self.friendly {
            return Said::Probably;
        }
        Said::Nothing
    }

    fn add(&mut self, o: Signals) {
        self.direct |= o.direct;
        self.paper |= o.paper;
        self.friendly |= o.friendly;
        self.no_paper |= o.no_paper;
        self.no_direct |= o.no_direct;
        self.bureau |= o.bureau;
        self.envelope |= o.envelope;
        self.envelope_optional |= o.envelope_optional;
        self.silent_key |= o.silent_key;
        self.unsure |= o.unsure;
        self.online |= o.online;
        self.electronic |= o.electronic;
        if self.manager.is_none() {
            self.manager = o.manager;
        }
    }
}

fn unaccent(c: char) -> char {
    match c {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'Ñ' => 'N',
        'Ç' => 'C',
        c => c,
    }
}

/// Phrases to one token each, in this order.
static REWRITES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"['’`´]", ""),
        // an address is e-mail, whatever stands before it
        (r"(\b(E[- ]?)?MAIL( ME)?( AT| TO)? *[:=]? *)?[^\s,;()]*@[^\s,;()]*", " EMAIL "),
        (r"\bQSL(DIRECT|DIREKT)", " QSL DIRECT "),
        // "DIRECT VIA OQRS" is the online request, not a card in the post
        (r"\b(DIRECTLY|DIRECT|DIRECTA|DIREKT)( +(QSL|CARDS?))? +(VIA|BY|THROUGH|ON|USING) +(CLUB ?LOG +)?OQRS\b", " OQRS "),
        // "LOTW-NO-CARDS": a dash that joins words, not one that parts clauses
        (r"\bNO-+", "NO "),
        (r"\bSEND(ING)? +(US|ME)\b", " SEND "),
        (r"\bW/O\b", " WITHOUT "),
        (r"\bW/", " WITH "),
        (r"\bQRZ\.COM\b", " QRZ "),
        (r"\bE[-. ]?QSL(S|CC|\.CC)?\b", " EQSL "),
        (r"\bPHYSICAL (QSL )?(CARDS?|COPY|COPIES|QSLS?)\b|\bHARD[- ]?COP(Y|IES)\b", " XPOST "),
        (r"\bPHYSICAL (OR|AND)\b", " XPOST ${1} "),
        (r"\b(E|E[- ]?MAIL(ED)?|ELECTRONIC|DIGITAL)[- ]?(QSL )?CARDS?\b|\b(ELECTRONIC|DIGITAL)[- ]QSLS?\b", " EQSL "),
        (r"\bE[- ]?MAILS?\b", " EMAIL "),
        (r"\b(SOUND|SD|VIDEO|GRAPHICS|MEMORY|CREDIT|INTERFACE|SIM|BUSINESS|ID|MICRO SD)[- ]CARDS?\b", " DEVICE "),
        (r"\bLOG ?BOOK OF THE WORLD\b|\bARRL LOG ?BOOK\b|\bLO ?TW\b", " LOTW "),
        (r"\bCLUB ?LOG\b", " CLUBLOG "),
        (r"\bPAPERLESS\b", " NO PAPER "),
        (r"\bS A S E\b|\bS\.\s?A\.\s?S\.\s?E\.?|\bS\.\s?A\.\s?E\.?|\bSAE\b|\bSASE?S\b", " SASE "),
        (r"\bSELF[- ]?ADDRESSED([, ]+(AND )?STAMPED)?[- ]+ENVELOPES?\b|\bSTAMPED[, ]+(AND )?SELF[- ]?ADDRESSED[- ]+ENVELOPES?\b|\bRETURN ENVELOPES?\b", " SASE "),
        (r"\bSOBRE (AUTODIRIGIDO|PREFRANQUEADO|PREPAGADO|FRANQUEADO|CON SELLOS?)\b", " SASE "),
        (r"\bBUSTA (PRE)?(AFFRANCATA|INDIRIZZATA)\b", " SASE "),
        (r"\b(FRANKIERTE[RMN]? )?(RU(E)?CK|FREI)UMSCHLA(E)?GE?\b", " SASE "),
        (r"\bENVELOPPE (PRE[- ]?)?(TIMBREE|AFFRANCHIE|SELF[- ]?ADDRESSEE)\b", " SASE "),
        (r"\bENVELOPE (PRE[- ]?)?(SELADO|ENDERECADO|FRANQUEADO)\b", " SASE "),
        (r"\b[0-9]+([.,][0-9]+)? ?US *\$", " XMONEY "),
        (r"\bGREEN ?STAMPS?\b|\b[0-9]+([.,][0-9]+)? ?(US\$|USD|GS|IRCS?|EUROS?|EUR|DOLLARS?|BUCKS?)\b|(US\$|\$|€) ?[0-9]+([.,][0-9]+)? ?(USD|EUR)?|\b[0-9]+ ?\$|\b(IRCS?|USD|DOLLARS?|DOLARES?|GREENSTAMPS?|POSTAGE MONEY|POSTAGE|PAYPAL)\b", " XMONEY "),
        (r"\b(BUREAUS?|BUREAUX|BUROS?|BUEROS?|BURAU|BURO-SERVICE)\b", " BURO "),
        (r"\b(DIRECTLY|DIRECTAS?|DIRECTOS?|DIRETTA|DIRETTO|DIREKT|DIRECTE|DIRETO|DIRETA|DIRECT)\b", " DIRECT "),
        (r"\bQSL[- ]?(CARDS?|KARTEN?|POSTCARDS?)\b|\b(CARDS?|CARTES?( QSL)?|TARJETAS?( QSL)?|CARTOLIN[AE]( QSL)?|CARTAO|CARTOES|KARTEN?|POSTCARDS?)\b", " CARD "),
        (r"\b(PAPER|PAPEL|PAPIER(E|KARTE[N]?)?|CARTACE[OEA]S?|PRINTED)\b", " PAPER "),
        // a card by e-mail is an e-card
        (r"\b(QSL +)?CARD +(VIA|BY|THROUGH|PER) +EMAIL\b", " EQSL "),
        // every MAIL left is the post
        (r"\b((US|U\.S\.|POSTAL|SNAIL|REGULAR|NORMAL|ORDINARY|TRADITIONAL|OLD[- ]STYLE|OLD[- ]FASHIONED|SURFACE|AIR)[- ]?)?MAIL\b|\bPOSTAL (SERVICE|QSLS?)\b", " XPOST "),
        (r"\b(ELECTRONIC|DIGITAL)\b", " EQSL "),
        (r"\bOUT OF( QSL| PAPER)? +CARD\b", " NEG CARD "),
        (r"\b(NO|NOT A SINGLE) +(QSL +)?CARD +(WILL +)?(GOE?S?|BE|IS)( +LEFT)? +(UNANSWERED|IGNORED|DISCARDED)\b", " ALL CARD ACT "),
        (r"\bWILL (REPLY|QSL|ANSWER)( TO)? YOURS\b", " CARD OKAY "),
        (r"\b(NEVER|NOT|DONT) +(REFUSE|REJECT|IGNORE|DISCARD)\b", " UNSURE "),
        (r"\b(NEVER|NOT) +(GIVEN|GIVE|GAVE) +UP( +ON)?\b", " "),
        (r"\b(WILL +(GO|BE|REMAIN|STAY)|SHALL +BE|ARE|IS|GET) +(UNANSWERED|IGNORED|DISCARDED|BINNED|THROWN +(AWAY|OUT))\b", " NEG ACT "),
        (r"\b(GIVEN|GAVE) +UP( +ON)?\b|\b(REFUSE|REFUSING|REJECT|REJECTING)\b", " NEG "),
        // "SASE OR NOT": the envelope changes nothing
        (r"\bSASE +OR +(NOT|WITHOUT)\b", " SASE SOFT "),
        (r"\bNE ([A-Z]+) PLUS\b", " NEG ${1} "),
        (r"\b(NOT|NO) (LONGER|MORE|ANY ?MORE)\b", " NEG "),
        (r"\b(DO ?NOT|DONT|DOES NOT|DOESNT|WILL NOT|WONT|CAN ?NOT|CANT|NEVER|NINGUNA?S?|NESSUNA?|NIENTE|KEINE?[NMRS]?|NICHT|NOT|NAO|NON|NO|SIN|SEM|PAS|WITHOUT|STOPPED|QUIT|NOR|NEITHER|NEIN|NUNCA|JAMAIS|NIEMALS|NINGUN|NENHUMA?|AUCUNE?|ARENT|ISNT|HAVENT|CANNOT|UNABLE|DECLINE|CEASE|CEASED|CEASING|DISCONTINUE|DISCONTINUED|DISCONTINUING|STOPPING)\b", " NEG "),
        (r"\b(ONLY|SOLO|SOLAMENTE|UNICAMENTE|NUR|SEULEMENT|UNIQUEMENT|SOMENTE|SOLTANTO|APENAS|EXCLUSIVELY|EXCLUSIVAMENTE)\b", " ONLY "),
        (r"\b(APPRECIATED|APPRECIATE|APRECIADO|OPTIONAL|NICE|WELCOME|WELCOMED|HELPFUL)\b", " SOFT "),
        (r"\b(REQUIRED|REQUIRE|NEEDED|NEED|NECESSARY|MANDATORY|NOTWENDIG|ERFORDERLICH|NECESARIO|NECESSARIO|OBLIGATOIRE|OBLIGATORIO)\b", " REQ "),
        (r"\b(ACCEPTED|ACCEPT|WANTED|WANT|COLLECT|COLLECTED|SUPPORTED|AVAILABLE|ANSWERED|ANSWERING|ACCEPTING|SENDING|COLLECTING|REPLIED|BEANTWORTE[NT]?|SENT|SEND)\b", " ACT "),
    ]
    .iter()
    .map(|(p, r)| (Regex::new(p).expect("a fixed pattern"), *r))
    .collect()
});

fn canonical(text: &str) -> String {
    let mut s: String = text.to_uppercase().chars().map(unaccent).collect();
    for (re, to) in REWRITES.iter() {
        if re.is_match(&s) {
            s = re.replace_all(&s, *to).into_owned();
        }
    }
    static UNNEEDED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\bNEG(?: *(?:[,/&$]|\bOR\b|\bAND\b|\bXMONEY\b|\bSASE\b|\bRETURN\b|\bNEG\b))+ *REQ\b|\bREQ +NEG *,? *(?:XMONEY|SASE)\b",
        )
        .expect("a fixed pattern")
    });
    labels(UNNEEDED.replace_all(&s, " NEG SASE REQ ").into_owned())
}

/// "PAPER: NO" and "LOTW - YES" turned into words that stand together, and "LOTW, ONLY." into one clause.
fn labels(s: String) -> String {
    const CHANNEL: &str = r"(DIRECT|PAPER|CARD|XPOST|BURO|LOTW|EQSL)((?: +(?:QSLS?|CARD))*)";
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"\b{CHANNEL} *(?:[:=?] *| -+ +)(NEG|YES|SI|JA|OUI|OKAY|OK)\b"
        ))
        .expect("a fixed pattern")
    });
    // the answer is the whole answer: the text ends, or the next label starts
    static ENDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^\s*(?:(?:THANK YOU|THANKS|TNX|THX|PLEASE|PSE|PLS)\b\s*)?(?:$|[.,;!|/]|-\s|(?:QSL +)?{CHANNEL} *[:=?])"
        ))
        .expect("a fixed pattern")
    });
    static LAST_ONLY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r", *ONLY *($|[.;!])").expect("a fixed pattern"));
    let s = LAST_ONLY.replace_all(&s, " ONLY ${1}");
    let s = LABEL.replace_all(&s, |c: &regex::Captures| {
        let all = c.get(0).expect("the match");
        if !ENDS.is_match(&s[all.end()..]) {
            return all.as_str().to_string();
        }
        let no = if &c[3] == "NEG" { "NEG " } else { "" };
        format!(" ; {no}{}{} ; ", &c[1], &c[2])
    });
    // "PAPER CARDS?" states nothing
    static QUESTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^.;!?\n]*\?+").expect("a fixed pattern"));
    QUESTION.replace_all(&s, " ; ").into_owned()
}

/// A clause as words. A "/" reads as "OR".
fn clauses(canon: &str) -> Vec<Vec<&str>> {
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"[.;!?|\n\r()\[\]{},:*]|\s-+\s|-\s|\s-|\b(BUT|HOWEVER|PERO|ABER|MAIS|UNLESS|EXCEPT)\b",
        )
        .expect("a fixed pattern")
    });
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Z0-9%]+|/").expect("a fixed pattern"));
    SPLIT
        .split(canon)
        .map(|c| {
            WORD.find_iter(c)
                .map(|m| if m.as_str() == "/" { "OR" } else { m.as_str() })
                .collect()
        })
        .filter(|c: &Vec<&str>| !c.is_empty())
        .collect()
}

/// Words a refusal reads over on its way to what it refuses.
const FILLER: &[&str] = &[
    "QSL",
    "QSLS",
    "PSE",
    "PLS",
    "PLEASE",
    "VIA",
    "BY",
    "THE",
    "A",
    "AN",
    "ANY",
    "OR",
    "AND",
    "Y",
    "O",
    "E",
    "ET",
    "OU",
    "UND",
    "ODER",
    "TO",
    "FOR",
    "OF",
    "DE",
    "DES",
    "DI",
    "DA",
    "EN",
    "ME",
    "I",
    "WE",
    "DO",
    "DOES",
    "AM",
    "BE",
    "ACT",
    "USE",
    "USING",
    "REPLY",
    "REPLYING",
    "ANSWER",
    "RESPOND",
    "RESPONDING",
    "INCOMING",
    "OUTGOING",
    "REAL",
    "ACTUAL",
    "POSTAL",
    "POST",
    "INTERESTED",
    "IN",
    "HAVE",
    "HAS",
    "EXCHANGE",
    "EXCHANGING",
    "PRINT",
    "PRINTING",
    "PROCESS",
    "MY",
    "YOUR",
    "SORRY",
    "MORE",
    "ENVIAR",
    "ENVIE",
    "ENVIEN",
    "ENVIO",
    "ENVOYER",
    "ENVOYEZ",
    "ENVOIE",
    "SENDEN",
    "SCHICKEN",
    "SENDE",
    "VERSENDE",
    "VERSCHICKE",
    "ICH",
    "BITTE",
    "POR",
    "PER",
    "FAVOR",
    "INVIATE",
    "INVIARE",
    "INVIO",
    "INVIAMO",
    "MANDARE",
    "MANDAR",
    "MANDO",
    "SPEDIRE",
    "CONTESTO",
    "CONTESTAMOS",
    "RESPONDO",
    "RESPONDEMOS",
    "RISPONDO",
    "REPONDS",
    "REPOND",
    "REPONDONS",
    "JE",
    "NE",
    "AUX",
    "LES",
    "LE",
    "LA",
    "LAS",
    "LOS",
    "ACEPTO",
    "ACEPTAMOS",
    "ACCETTO",
    "ACEITO",
    "RECEIVE",
    "RECEIVING",
    "MEMBER",
    "ALLE",
    "ALLA",
    "AL",
    "OUT",
];
/// After a refusal these make it no refusal at all ("NO PROBLEM").
const HARMLESS: &[&str] = &[
    "PROBLEM", "PROBLEMS", "PROB", "WORRIES", "WORRY", "MATTER", "JUST", "ONLY", "NEG",
];
const ELECTRONIC: &[&str] = &[
    "LOTW", "EQSL", "QRZ", "CLUBLOG", "HRDLOG", "HAMQTH", "OQRS", "EMAIL",
];
/// Services a plain "ONLY" beside them turns into no paper. OQRS sends paper, and "email only" is about writing.
const ONLY_SERVICES: &[&str] = &["LOTW", "EQSL", "QRZ", "CLUBLOG", "HRDLOG", "HAMQTH"];

/// Paper by post. "XPOST" is any mail that is not e-mail.
fn card_word(w: &str) -> bool {
    matches!(w, "CARD" | "PAPER" | "XPOST")
}

/// Cards that are the bureau's ("CARDS VIA THE ARRL BUREAU", "BUREAU CARDS"): they say nothing about the post.
fn buro_cards(words: &[&str], neg: &mut [bool]) {
    let between = |w: &str| {
        matches!(
            w,
            "VIA"
                | "BY"
                | "THE"
                | "THROUGH"
                | "FROM"
                | "ARRL"
                | "DARC"
                | "RSGB"
                | "QSL"
                | "QSLS"
                | "OR"
                | "DX"
                | "ONLY"
                | "IS"
                | "ARE"
                | "SOFT"
        )
    };
    let card = |w: &str| matches!(w, "CARD" | "PAPER");
    for i in 0..words.len() {
        if words[i] != "BURO" {
            continue;
        }
        let mut j = i;
        while j > 0 && (between(words[j - 1]) || card(words[j - 1])) {
            j -= 1;
            if card(words[j]) {
                neg[j] = true;
            }
        }
        let mut j = i + 1;
        while j < words.len() && matches!(words[j], "QSL" | "QSLS" | "CARD") {
            neg[j] = true;
            j += 1;
        }
    }
}

/// Whether the words from `at` say "via the bureau", and where the bureau is.
fn via_buro(words: &[&str], at: usize) -> Option<usize> {
    match (words.get(at), words.get(at + 1), words.get(at + 2)) {
        (Some(&("VIA" | "BY" | "FROM")), Some(&"BURO"), _) => Some(at + 1),
        (Some(&("VIA" | "BY" | "FROM")), Some(&"THE"), Some(&"BURO")) => Some(at + 2),
        _ => None,
    }
}

/// What one refusal ("NEG ...") reaches, starting after it: the channel it stands with, and no further unless "OR"
/// joins another. Returns whether it took anything, and whether the refusal is accounted for.
fn refused(words: &[&str], at: usize, s: &mut Signals, neg: &mut [bool]) -> (bool, bool) {
    let mut hit = false;
    let mut saw_qsl = false;
    // "NO NEED TO SEND A CARD" refuses nothing
    let mut need = false;
    let mut i = at + 1;
    while i < words.len() {
        let w = words[i];
        // the words that go with the one refused ("DIRECT CARDS", "BUREAU CARDS")
        let tail: &[&str] = match w {
            "CARD" | "PAPER" | "XPOST" => &["CARD", "PAPER", "XPOST", "QSL", "QSLS"],
            "DIRECT" => &["CARD", "PAPER", "QSL", "QSLS"],
            "BURO" => &["CARD", "QSL", "QSLS"],
            "EQSL" | "EMAIL" => &["CARD"],
            _ => &[],
        };
        let target = matches!(w, "DIRECT" | "BURO" | "SASE" | "XMONEY")
            || card_word(w)
            || ELECTRONIC.contains(&w);
        if !target {
            match w {
                "REQ" => need = true,
                "NEG" | "ONLY" => break,
                w if FILLER.contains(&w) => saw_qsl |= w == "QSL" || w == "QSLS",
                // a word that is not about cards ends what the refusal reaches
                _ => return (hit, hit || need || HARMLESS.contains(&w)),
            }
            i += 1;
            continue;
        }
        hit = true;
        neg[i] = true;
        let mut end = i + 1;
        let in_tail = |j: usize| words.get(j).is_some_and(|w| tail.contains(w));
        // "TARJETAS DE PAPEL"
        while in_tail(end)
            || matches!(words.get(end), Some(&("DE" | "DI" | "DA"))) && in_tail(end + 1)
        {
            neg[end] = true;
            end += 1;
        }
        // "NO CARDS BY MAIL"
        if card_word(w)
            && matches!(words.get(end), Some(&("VIA" | "BY" | "THROUGH")))
            && words.get(end + 1) == Some(&"XPOST")
        {
            neg[end + 1] = true;
            end += 2;
        }
        // "NO CARD NECESSARY": not needed is not refused
        let need = need || words.get(end) == Some(&"REQ");
        match w {
            // only "not needed" says a card alone will do: "NO IRC PLEASE" does not
            "SASE" | "XMONEY" => s.envelope_optional |= need,
            "DIRECT" if !need => s.no_direct = true,
            "CARD" | "PAPER" | "XPOST" if !need => match via_buro(words, end) {
                Some(b) => {
                    neg[b] = true;
                    end = b + 1;
                }
                None => s.no_paper = true,
            },
            _ => {}
        }
        // "NO CARDS OR EQSL" refuses both
        if words.get(end) != Some(&"OR") {
            return (true, true);
        }
        i = end + 1;
    }
    // "NO QSL", "NO QSL PLEASE": refusing QSLs and nothing narrower ("I DO NOT SEND QSL, PLEASE DONT EITHER")
    let ends = i >= words.len()
        || words[i] == "NEG" && matches!(words.get(i + 1), Some(&("EITHER" | "TOO")));
    if !hit && !need && saw_qsl && ends {
        s.no_paper = true;
    }
    (hit, true)
}

/// "CARDS NOT ACCEPTED", "SASE NOT REQUIRED", "PAPER NO LONGER SENT": the refusal follows its object.
fn refused_before(words: &[&str], at: usize, s: &mut Signals, neg: &mut [bool]) -> bool {
    let skip = usize::from(words.get(at + 1) == Some(&"BE"));
    let after = words.get(at + 1 + skip).copied().unwrap_or("");
    if !matches!(after, "REQ" | "ACT" | "" | "SOFT") {
        return false;
    }
    let mut found = vec![];
    let mut j = at;
    while j > 0 {
        j -= 1;
        match words[j] {
            "SASE" | "XMONEY" => {
                s.envelope_optional |= matches!(after, "REQ" | "SOFT");
                neg[j] = true;
                return true;
            }
            "CARD" | "PAPER" | "XPOST" | "DIRECT" | "BURO" | "EQSL" => found.push(j),
            "QSL" | "QSLS" | "IS" | "ARE" | "WERDEN" | "WIRD" | "SIND" | "SONT" | "WILL"
            | "VIA" | "BY" | "FROM" | "THE" | "ACT" | "RECEIVED" => {}
            _ => break,
        }
    }
    if found.is_empty() || !matches!(after, "ACT" | "") {
        // not needed is not refused, and not asked for either
        for &j in &found {
            neg[j] = true;
        }
        return after == "REQ" || after == "SOFT";
    }
    for &j in &found {
        neg[j] = true;
    }
    // bureau cards and e-cards are a narrower thing than paper
    if !found.iter().any(|&j| matches!(words[j], "BURO" | "EQSL")) {
        if found.iter().any(|&j| words[j] == "DIRECT") {
            s.no_direct = true;
        } else {
            s.no_paper = true;
        }
    }
    true
}

/// What one clause says, and whether it names paper in a way that is not refused.
fn read_clause(words: &[&str], conditional: &[bool]) -> (Signals, bool) {
    let mut s = Signals::default();
    let mut neg = vec![false; words.len()];
    let mut unread = false;
    let mut rather_not = false;
    for i in 0..words.len() {
        if words[i] != "NEG" || conditional[i] {
            continue;
        }
        // "I PREFER NOT TO, BUT WILL" refuses nothing for certain
        if i > 0 && matches!(words[i - 1], "PREFER" | "RATHER") {
            rather_not = true;
            continue;
        }
        // what follows the refusal first, then what stands before it
        let (took, known) = refused(words, i, &mut s, &mut neg);
        if !took && !refused_before(words, i, &mut s, &mut neg) && !known {
            unread = true;
        }
    }
    // "I DO NOT PROMISE ANYTHING" takes back whatever stands around it
    let hedged = words
        .windows(2)
        .any(|w| w[0] == "NEG" && matches!(w[1], "PROMISE" | "GUARANTEE"));
    // "POSTAL QSL BY EMAIL REQUEST": on request only
    let on_request = ["XPOST", "EMAIL", "REQUEST"]
        .iter()
        .all(|w| words.contains(w));
    s.unsure = words.contains(&"PRINTER")
        || words.contains(&"UNSURE")
        || on_request
        || rather_not
        || hedged
        // (a card that is itself refused is not in doubt: "NOT ALL SENT TO LOTW, NO PAPER")
        || unread
            && words
                .iter()
                .enumerate()
                .any(|(i, w)| {
                    let clear = neg[i] && words[..i].iter().any(|w| ELECTRONIC.contains(w));
                    !clear && (card_word(w) || matches!(*w, "DIRECT"))
                });
    let live = |w: &str| words.iter().enumerate().any(|(i, x)| *x == w && !neg[i]);
    let dx_only = words.contains(&"DX")
        && !words
            .iter()
            .any(|w| matches!(*w, "US" | "USA" | "STATESIDE" | "ALL"));
    let money = live("SASE") || live("XMONEY");
    if money {
        let soft =
            words.contains(&"SOFT") || words.windows(2).any(|w| w[0] == "NEG" && w[1] == "REQ");
        if soft {
            s.envelope_optional = true;
        } else if !dx_only {
            s.envelope = true;
        }
    }
    s.direct |= live("DIRECT");
    s.bureau |= live("BURO");
    buro_cards(words, &mut neg);
    let live = |w: &str| words.iter().enumerate().any(|(i, x)| *x == w && !neg[i]);
    s.paper |= live("PAPER") || live("CARD") || live("XPOST");
    s.online = live("OQRS");
    s.electronic = ELECTRONIC.iter().any(|w| *w != "EMAIL" && live(w));
    if words.contains(&"100%") && words.iter().any(|w| matches!(*w, "QSL" | "QSLS"))
        || words
            .windows(2)
            .any(|w| (w[0] == "PSE" || w[0] == "PLS") && w[1] == "QSL")
    {
        s.friendly = true;
    }
    let named = s.direct || s.bureau || s.paper || money;
    (s, named)
}

/// "HF QSLS LOTW ONLY" leaves the other bands open.
const BANDS: &[&str] = &["HF", "VHF", "UHF", "EME", "SATELLITE", "SAT"];

/// "ONLY" right beside an electronic service: "LOTW ONLY", "ONLY VIA LOTW". Not "ONLY FT8, AND LOTW".
fn only_a_service(words: &[&str]) -> bool {
    // "LOTW ONLY FOR CONTESTS" and "ONLY AFTER CONTESTS" say when, not what about cards
    let narrowed = words.windows(2).any(|w| {
        matches!(w[0], "FOR" | "AFTER" | "BEFORE" | "DURING" | "WHEN")
            && !matches!(
                w[1],
                "QSL"
                    | "QSLS"
                    | "QSO"
                    | "QSOS"
                    | "ALL"
                    | "CONFIRM"
                    | "CONFIRMATION"
                    | "CONFIRMATIONS"
            )
    });
    if narrowed || words.iter().any(|w| BANDS.contains(w)) {
        return false;
    }
    let service = |w: Option<&&str>| w.is_some_and(|w| ONLY_SERVICES.contains(w));
    words.iter().enumerate().any(|(i, w)| {
        if *w != "ONLY" || (i > 0 && words[i - 1] == "NEG") {
            return false;
        }
        let left = words[..i].iter().rev().find(|w| {
            !matches!(
                **w,
                "OR" | "AND" | "Y" | "E" | "ET" | "UND" | "QSL" | "QSLS"
            )
        });
        let right = words[i + 1..].iter().find(|w| {
            !matches!(
                **w,
                "VIA"
                    | "BY"
                    | "THROUGH"
                    | "THE"
                    | "ON"
                    | "PER"
                    | "PAR"
                    | "POR"
                    | "QSL"
                    | "QSLS"
                    | "USE"
                    | "USO"
                    | "UTILIZO"
                    | "UTILIZZO"
                    | "ACT"
            )
        });
        service(left) || service(right)
    })
}

/// "NO SASE NO QSL", "NO REPLY WITHOUT SASE": a condition, not two refusals. Marks both "NEG"s.
fn conditions(words: &[&str]) -> Vec<bool> {
    let reply = |w: &str| {
        matches!(
            w,
            "REPLY"
                | "ANSWER"
                | "ACT"
                | "QSL"
                | "QSLS"
                | "CARD"
                | "PAPER"
                | "XPOST"
                | "RESPONSE"
                | "RESPOND"
                | "RESPONDO"
                | "CONTESTO"
                | "RISPOSTA"
                | "RESPUESTA"
                | "ANTWORT"
                | "REPONSE"
        )
    };
    let envelope = |i: usize| {
        words[i.min(words.len())..]
            .iter()
            .take(3)
            .find(|w| !matches!(**w, "RETURN" | "A" | "AN" | "ANY"))
            .is_some_and(|w| matches!(*w, "SASE" | "XMONEY"))
    };
    // the reply word a refusal at `i` is about
    let refuses_reply = |i: usize| {
        words[i + 1..]
            .iter()
            .take(4)
            .take_while(|w| {
                reply(w)
                    || matches!(
                        **w,
                        "BE" | "A" | "AN" | "ANY" | "HAY" | "THE" | "WILL" | "MY"
                    )
            })
            .position(|w| reply(w))
            .map(|k| i + 1 + k)
    };
    let mut out = vec![false; words.len()];
    for i in 0..words.len() {
        if words[i] != "NEG" {
            continue;
        }
        if envelope(i + 1) {
            // "NO SASE, NO REPLY"
            for j in i + 2..words.len().min(i + 8) {
                if matches!(words[j], "REQ" | "SOFT") {
                    break;
                }
                if words[j] == "NEG" {
                    if refuses_reply(j).is_some() {
                        out[i] = true;
                        out[j] = true;
                    }
                    break;
                }
            }
        } else if let Some(r) = refuses_reply(i) {
            // "NO REPLY WITHOUT SASE"
            if let Some(j) = (r + 1..words.len().min(r + 3)).find(|j| words[*j] == "NEG")
                && envelope(j + 1)
                && !matches!(words.get(j + 2), Some(&("REQ" | "SOFT")))
            {
                out[i] = true;
                out[j] = true;
            }
        }
    }
    out
}

/// Every clause of one text together.
fn read_canon(canon: &str) -> Signals {
    let cs = clauses(canon);
    let only = cs.iter().any(|c| only_a_service(c));
    let flat: Vec<&str> = cs.iter().flatten().copied().collect();
    let has = |w: &str| flat.contains(&w);
    // "LOTW ONLY" for one band, something else for another: not sure either way
    let one_band = has("ONLY") && BANDS.iter().any(|b| has(b));
    // "ONLY OQRS" alone still sends paper; with "NO NEED TO SEND A CARD" it does not
    let oqrs_no_card = flat.windows(2).any(|w| w == ["ONLY", "OQRS"])
        && flat.windows(2).any(|w| w == ["NEG", "REQ"])
        && has("CARD");
    // beside a plain "LOTW ONLY", "NO SASE, NO CARDS" is one more refusal
    let conditional = if only {
        vec![false; flat.len()]
    } else {
        conditions(&flat)
    };
    let mut s = Signals {
        envelope: conditional.contains(&true),
        ..Signals::default()
    };
    let mut named = false;
    let mut at = 0;
    for c in &cs {
        let (one, n) = read_clause(c, &conditional[at..at + c.len()]);
        s.add(one);
        named |= n;
        at += c.len();
    }
    if (only || oqrs_no_card) && !named {
        s.no_paper = true;
    }
    s.unsure |= one_band;
    // money in a text that refuses paper ("GIVE IT TO DXPEDITIONS") asks for no envelope
    if s.no_paper && !s.direct && !s.paper && !has("SASE") {
        s.envelope = false;
    }
    s
}

/// A callsign as hams write one. Not "W2" (a district) and not a grid.
static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Z0-9]{1,3}/)?(?:[A-Z]{1,2}[0-9]{1,2}|[0-9][A-Z][0-9]?)[A-Z]{1,4}(?:/[A-Z0-9]{1,3})?$")
        .expect("a fixed pattern")
});

pub fn is_call(s: &str) -> bool {
    CALL.is_match(s)
}

/// The call a text sends cards through: named after "VIA", "MGR" or "MANAGER", before "TRUSTEE", or standing alone.
/// A "." in `words` is the end of a sentence.
fn manager_in(words: &[&str], own: &str) -> Option<String> {
    let ok = |w: &str| is_call(w) && w != own && !matches!(w, "SASE" | "BURO");
    let named = words.iter().any(|w| matches!(*w, "MANAGER" | "MGR"));
    for (i, w) in words.iter().enumerate() {
        if !ok(w) {
            continue;
        }
        let before = words[..i]
            .iter()
            .rev()
            .take(3)
            .find(|w| !matches!(**w, "." | "ONLY"))
            .copied()
            .unwrap_or("");
        let after = words.get(i + 1).copied().unwrap_or("");
        // the words as written, so the refusals are spelled out: "NO QSL VIA K1ABC"
        let refused = words[..i]
            .iter()
            .rev()
            .take(5)
            .find(|w| {
                !matches!(
                    **w,
                    "QSL"
                        | "QSLS"
                        | "VIA"
                        | "CARD"
                        | "CARDS"
                        | "MGR"
                        | "MANAGER"
                        | "IS"
                        | "BY"
                        | "THE"
                        | "TO"
                        | "THROUGH"
                        | "SEND"
                )
            })
            .is_some_and(|w| {
                matches!(
                    *w,
                    "NO" | "NOT" | "DONT" | "NEVER" | "NICHT" | "NON" | "PAS"
                )
            });
        if !refused
            && (matches!(before, "VIA" | "MGR" | "MANAGER" | "QSL")
                || matches!(after, "TRUSTEE" | "MGR" | "MANAGER")
                || ((before == "IS" || after == "IS") && named))
        {
            return Some(w.to_string());
        }
    }
    let rest: Vec<&&str> = words
        .iter()
        .filter(|w| {
            !matches!(
                **w,
                "." | "QSL"
                    | "VIA"
                    | "PSE"
                    | "PLS"
                    | "PLEASE"
                    | "DIRECT"
                    | "ONLY"
                    | "MGR"
                    | "MANAGER"
            )
        })
        .take(2)
        .collect();
    match rest.as_slice() {
        [one] if ok(one) => Some(one.to_string()),
        _ => None,
    }
}

/// Whether a text says they do not use LoTW ("NO LOTW", "LOTW NOT USED").
pub fn refuses_lotw(text: &str) -> bool {
    // words a refusal reads over on its way to LoTW; cards, paper and direct end it
    const BETWEEN: &[&str] = &[
        "USE",
        "USING",
        "USO",
        "UTILIZO",
        "UTILIZZO",
        "DO",
        "REQ",
        "ACT",
        "THE",
        "VIA",
        "QSL",
        "QSLS",
        "EQSL",
        "QRZ",
        "CLUBLOG",
        "OR",
        "AND",
        "A",
        "AN",
        "ANY",
        "ON",
        "TO",
        "UPLOAD",
        "HAVE",
        "MEMBER",
        "OF",
        "PARTICIPATE",
        "IN",
        "SUPPORT",
        "I",
        "AM",
    ];
    // refusing everything electronic refuses LoTW, unless LoTW is the exception
    static ELECTRONIC_REFUSED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(NO|NOT) +(ELECTRONIC|E)[- ]?QSL(S|ING)?\b[^.;!?\n]*")
            .expect("a fixed pattern")
    });
    static EXCEPTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(EXCEPT|BUT|ONLY|OTHER THAN)\b.*\b(LOTW|LOGBOOK OF THE WORLD)\b")
            .expect("a fixed pattern")
    });
    let upper = text.to_uppercase();
    if ELECTRONIC_REFUSED
        .find(&upper)
        .is_some_and(|m| !EXCEPTED.is_match(m.as_str()))
        && upper.contains("LOTW")
    {
        return true;
    }
    clauses(&canonical(text)).iter().any(|words| {
        words.iter().enumerate().any(|(i, w)| match *w {
            "NEG" => words[i + 1..]
                .iter()
                .find(|w| !BETWEEN.contains(w))
                .is_some_and(|w| *w == "LOTW"),
            "LOTW" => {
                // "LOTW IS NOT USED HERE"
                let i = i + usize::from(matches!(words.get(i + 1), Some(&("IS" | "ARE"))));
                words.get(i + 1) == Some(&"NEG")
                    && matches!(
                        words.get(i + 2).copied(),
                        None | Some("ACT" | "USE" | "USED" | "REQ")
                    )
            }
            _ => false,
        })
    })
}

/// The `qslmgr` line of a QRZ record (`own`: the station's call, never its own manager).
pub fn read_qslmgr(text: &str, own: &str) -> Signals {
    let trimmed = text.trim();
    let mut s = Signals::default();
    if trimmed.is_empty() {
        return s;
    }
    let canon = canonical(trimmed);
    s.silent_key = canon.contains("SILENT KEY");
    s.add(read_canon(&canon));
    // a manager's call is read from the text as written: the rewrites above leave calls alone
    let raw = trimmed.to_uppercase();
    static RAW_WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Z0-9/]+|[.;!?\n]").expect("a fixed pattern"));
    let words: Vec<&str> = RAW_WORD
        .find_iter(&raw)
        .map(|m| match m.as_str() {
            ";" | "!" | "?" | "\n" => ".",
            w => w,
        })
        .collect();
    s.manager = manager_in(&words, &own.to_uppercase());
    // an address written out beside the bureau is an address to write to
    static STREET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\bP\.? ?O\.? ?BOX +[0-9]|^[0-9]+ .*\b[A-Z]{2},? +[0-9]{5}\b")
            .expect("a fixed pattern")
    });
    if s.bureau && !s.no_direct && !s.no_paper && STREET.is_match(&raw) {
        s.direct = true;
    }
    s
}

/// Whether a bio sentence is about confirming at all.
pub fn about_qsl(sentence: &str) -> bool {
    static ABOUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(QSL|QSLS|CARD|PAPER|SASE|LOTW|EQSL|BURO)\b").expect("a fixed pattern")
    });
    ABOUT.is_match(&canonical(sentence))
}

/// The QSL sentences of a bio. Only sentences about confirming are read at all.
pub fn read_bio(sentences: &[String]) -> Signals {
    let mut s = Signals::default();
    for text in sentences {
        if !about_qsl(text) {
            continue;
        }
        let canon = canonical(text);
        let mut one = read_canon(&canon);
        // "a wall of cards" says nothing about answering one
        if !one.direct
            && one.paper
            && !canon.contains("PAPER")
            && !clauses(&canon)
                .iter()
                .flatten()
                .any(|w| matches!(*w, "ACT" | "REPLY" | "OKAY"))
        {
            one.paper = false;
            one.friendly = true;
        }
        s.add(one);
    }
    s
}

#[cfg(test)]
#[path = "qsl_words_tests.rs"]
mod tests;
