//! Who sends a card back: one verdict per station with the evidence behind it, strongest first.
//! The operator's own mark beats everything, then a paper card from them, then their words (QRZ qslmgr, then the bio),
//! then the licence, the QRZ paper flag and a card of ours left unanswered. Nothing here marks anyone: a suspicion is
//! only shown and asked about.

use crate::qsl_words::{Said, Signals, read_bio, read_qslmgr};

/// Days without an answer before the page asks: at home, and overseas.
pub const LIMIT_DAYS: (i64, i64) = (183, 365);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    ConfirmedYes,
    Replies,
    Manager,
    Probably,
    Unknown,
    /// Only electronic services named, and QRZ says no paper: a card is a long shot.
    Electronic,
    Envelope,
    /// Cards are asked for online (OQRS).
    Online,
    Bureau,
    SuspectedNo,
    ConfirmedNo,
}

impl Verdict {
    pub fn id(self) -> &'static str {
        match self {
            Verdict::ConfirmedYes => "confirmed_yes",
            Verdict::Replies => "replies",
            Verdict::Manager => "manager",
            Verdict::Probably => "probably",
            Verdict::Unknown => "unknown",
            Verdict::Electronic => "electronic",
            Verdict::Online => "online",
            Verdict::Envelope => "envelope",
            Verdict::Bureau => "bureau",
            Verdict::SuspectedNo => "suspected_no",
            Verdict::ConfirmedNo => "confirmed_no",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Verdict::ConfirmedYes => "Does direct QSL",
            Verdict::Replies => "Replies",
            Verdict::Manager => "Via a manager",
            Verdict::Probably => "Probably replies",
            Verdict::Unknown => "Unknown",
            Verdict::Electronic => "Electronic only, unlikely",
            Verdict::Online => "Asks online (OQRS)",
            Verdict::Envelope => "Needs an envelope",
            Verdict::Bureau => "Bureau only",
            Verdict::SuspectedNo => "May not reply",
            Verdict::ConfirmedNo => "Does not direct QSL",
        }
    }
    /// Worth a postcard: it is answered, or nothing says it is not.
    pub fn takes_postcard(self) -> bool {
        matches!(
            self,
            Verdict::ConfirmedYes
                | Verdict::Replies
                | Verdict::Manager
                | Verdict::Probably
                | Verdict::Unknown
                | Verdict::Electronic
        )
    }
    /// "Replies direct": something says so (not merely that nothing says otherwise).
    pub fn replies(self) -> bool {
        matches!(
            self,
            Verdict::ConfirmedYes | Verdict::Replies | Verdict::Manager | Verdict::Probably
        )
    }
    fn base(self) -> i64 {
        match self {
            Verdict::ConfirmedYes => 100,
            Verdict::Replies => 80,
            Verdict::Manager => 70,
            Verdict::Probably => 55,
            Verdict::Unknown => 30,
            Verdict::Electronic => 22,
            Verdict::Online => 18,
            Verdict::Envelope => 20,
            Verdict::Bureau => 15,
            Verdict::SuspectedNo => 5,
            Verdict::ConfirmedNo => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub source: &'static str,
    /// The exact words, or a plain statement of the fact.
    pub words: String,
    /// `YYYY-MM-DD`.
    pub date: Option<String>,
    /// yes, no, envelope, manager, bureau or "" (says nothing).
    pub says: &'static str,
}

#[derive(Debug, Clone)]
pub struct Mark {
    /// true: "Does direct QSL" or by way of a manager; false: "Does not direct QSL".
    pub yes: bool,
    /// "Does QSL via manager": the manager's call.
    pub via: Option<String>,
    pub date: String,
    pub reason: String,
}

impl Mark {
    /// What the API calls it: "yes", "no" or "via CALL".
    pub fn word(&self) -> String {
        match &self.via {
            Some(v) => format!("via {v}"),
            None if self.yes => "yes".into(),
            None => "no".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Unanswered {
    pub mailed: String,
    pub days: i64,
    pub overseas: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub call: String,
    pub mark: Option<Mark>,
    /// The newest paper card received from them, `YYYY-MM-DD`.
    pub paper_from_them: Option<String>,
    /// (words, date they were fetched)
    pub qslmgr: Option<(String, String)>,
    pub bio: Vec<String>,
    pub bio_date: Option<String>,
    /// QRZ mqsl.
    pub mqsl: Option<bool>,
    /// Our oldest mailed card with nothing back since.
    pub unanswered: Option<Unanswered>,
    /// Some(false): looked up, and there is no street to write to.
    pub has_address: Option<bool>,
    /// FCC licence status when it is not Active.
    pub license_status: Option<String>,
    /// (the log's QSL_VIA, the date of that contact)
    pub logged_via: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub verdict: Verdict,
    pub evidence: Vec<Evidence>,
    /// A card of ours is past the limit.
    pub overdue: bool,
    /// The call a card goes through.
    pub manager: Option<String>,
    /// A "no" mark that a later card cleared.
    pub mark_cleared: bool,
}

fn said_word(s: Said) -> &'static str {
    match s {
        Said::Replies | Said::Probably => "yes",
        Said::Envelope => "envelope",
        Said::Manager => "manager",
        Said::Bureau => "bureau",
        Said::Online => "online",
        Said::No => "no",
        Said::Nothing => "",
    }
}

fn of_said(s: Said) -> Option<Verdict> {
    Some(match s {
        Said::Replies => Verdict::Replies,
        Said::Probably => Verdict::Probably,
        Said::Envelope => Verdict::Envelope,
        Said::Manager => Verdict::Manager,
        Said::Bureau => Verdict::Bureau,
        Said::Online => Verdict::Online,
        Said::No => Verdict::SuspectedNo,
        Said::Nothing => return None,
    })
}

impl Signals {
    /// The words say both yes and no, or refuse something not understood: no verdict either way.
    pub(crate) fn contradicts(&self) -> bool {
        self.unsure || (self.said() == Said::Nothing && (self.no_paper || self.no_direct))
    }
}

pub fn judge(f: &Facts) -> Judgement {
    let mut ev = vec![];
    let mut verdict: Option<Verdict> = None;
    let mut mark_cleared = false;
    let mut manager = None;
    let mut electronic = false;

    let paper = f.paper_from_them.as_deref();
    if let Some(m) = &f.mark {
        // a card that arrived after a "no" says otherwise, and wins
        if !m.yes && paper.is_some_and(|p| p > m.date.get(..10).unwrap_or(&m.date)) {
            mark_cleared = true;
            ev.push(Evidence {
                source: "your mark",
                words: "You marked them as not sending cards; their card arrived later, so the mark is cleared"
                    .into(),
                date: Some(m.date.clone()),
                says: "",
            });
        } else {
            verdict = Some(if m.yes {
                Verdict::ConfirmedYes
            } else {
                Verdict::ConfirmedNo
            });
            let mut words = if let Some(via) = &m.via {
                format!("You marked: does QSL via {via}")
            } else if m.yes {
                "You marked: does direct QSL".to_string()
            } else {
                "You marked: does not direct QSL".to_string()
            };
            if !m.reason.is_empty() {
                words = format!("{words} ({})", m.reason);
            }
            ev.push(Evidence {
                source: "your mark",
                words,
                date: Some(m.date.clone()),
                says: if m.yes { "yes" } else { "no" },
            });
        }
    }
    if let Some(p) = paper {
        verdict.get_or_insert(Verdict::Replies);
        ev.push(Evidence {
            source: "paper card",
            words: "Their paper card arrived".into(),
            date: Some(p.into()),
            says: "yes",
        });
    }
    if let Some((words, date)) = f.qslmgr.as_ref().filter(|(w, _)| !w.trim().is_empty()) {
        let s = read_qslmgr(words, &f.call);
        let said = s.said();
        manager = s.manager.clone();
        electronic = s.electronic && said == Said::Nothing && !s.contradicts();
        if verdict.is_none() {
            // a line that says both is left open: nothing looser than it may close it
            verdict = if s.contradicts() {
                Some(Verdict::Unknown)
            } else {
                of_said(said)
            };
        }
        ev.push(Evidence {
            source: "QRZ QSL info",
            words: words.trim().to_string(),
            date: Some(date.clone()),
            says: said_word(said),
        });
    }
    if !f.bio.is_empty() {
        let s = read_bio(&f.bio);
        let said = s.said();
        if verdict.is_none() {
            // a bio is looser writing than the QSL line: its manager is not taken from it
            verdict = of_said(said);
        }
        ev.push(Evidence {
            source: "QRZ bio",
            words: f.bio.join(" "),
            date: f.bio_date.clone(),
            says: said_word(said),
        });
    }
    if let Some((words, date)) = &f.logged_via {
        // a bare callsign there is the manager's
        let bare = words.len() >= 3
            && words.len() <= 12
            && words.bytes().any(|b| b.is_ascii_digit())
            && words
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'/');
        let text = if bare {
            format!("QSL VIA {words}")
        } else {
            words.clone()
        };
        let s = read_qslmgr(&text, &f.call);
        let said = s.said();
        if manager.is_none() {
            manager = s.manager.clone();
        }
        if verdict.is_none() {
            verdict = of_said(said);
        }
        ev.push(Evidence {
            source: "your log",
            words: words.clone(),
            date: Some(date.clone()),
            says: said_word(said),
        });
    }
    if let Some(st) = &f.license_status {
        verdict.get_or_insert(Verdict::SuspectedNo);
        ev.push(Evidence {
            source: "licence",
            words: format!("FCC licence is {}", st.to_lowercase()),
            date: None,
            says: "no",
        });
    }
    if let Some(m) = f.mqsl {
        if m {
            verdict.get_or_insert(Verdict::Probably);
        } else if electronic {
            verdict.get_or_insert(Verdict::Electronic);
        }
        ev.push(Evidence {
            source: "QRZ flag",
            words: if m {
                "QRZ says they return paper cards".into()
            } else {
                "QRZ says they do not return paper cards (many never set this)".into()
            },
            date: f.qslmgr.as_ref().map(|q| q.1.clone()),
            says: if m { "yes" } else { "" },
        });
    }
    let mut overdue = false;
    if let Some(u) = &f.unanswered {
        let limit = if u.overseas {
            LIMIT_DAYS.1
        } else {
            LIMIT_DAYS.0
        };
        // a card from them since then is an answer
        let answered = paper.is_some_and(|p| p >= u.mailed.get(..10).unwrap_or(&u.mailed));
        if u.days >= limit && !answered {
            overdue = true;
            ev.push(Evidence {
                source: "your card",
                words: format!("Your card has had no answer for {} days", u.days),
                date: Some(u.mailed.clone()),
                says: "no",
            });
            verdict = match verdict {
                None | Some(Verdict::Unknown | Verdict::Electronic) => Some(Verdict::SuspectedNo),
                Some(Verdict::Replies | Verdict::Manager) if paper.is_none() => {
                    Some(Verdict::Probably)
                }
                v => v,
            };
        }
    }
    if f.has_address == Some(false) {
        ev.push(Evidence {
            source: "address",
            words: "No mailing address found".into(),
            date: None,
            says: "",
        });
    }
    let verdict = verdict.unwrap_or(Verdict::Unknown);
    // his word on the manager beats what their words name
    if let Some(v) = f.mark.as_ref().and_then(|m| m.via.clone()) {
        manager = Some(v);
    }
    Judgement {
        verdict,
        evidence: ev,
        overdue,
        manager,
        mark_cleared,
    }
}

/// What has been seen of cards mailed: answered of mailed, for one group (a country, a verdict, all).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rate {
    pub mailed: u32,
    pub answered: u32,
}

/// How much the record moves a score: at most 9 either way, less than the gap between two verdicts, and pulled toward
/// the middle until there are many cards.
pub fn learned(rate: Rate) -> i64 {
    if rate.mailed == 0 {
        return 0;
    }
    let shrunk = (rate.answered as f64 + 5.0) / (rate.mailed as f64 + 10.0);
    ((shrunk - 0.5) * 18.0).round().clamp(-9.0, 9.0) as i64
}

/// Higher sorts first. `country` and `verdict_rate` are what was learned.
pub fn score(j: &Judgement, has_address: bool, country: Rate, verdict_rate: Rate) -> i64 {
    let learned = (learned(country) + learned(verdict_rate)).clamp(-9, 9);
    // "does not return cards" is weak evidence (many never set it), but it does sort after nothing said at all
    let flag = j.verdict == Verdict::Unknown
        && j.evidence
            .iter()
            .any(|e| e.source == "QRZ flag" && e.says.is_empty());
    j.verdict.base() + learned + i64::from(has_address) - 4 * i64::from(flag)
}

#[cfg(test)]
#[path = "qsl_who_tests.rs"]
mod tests;
