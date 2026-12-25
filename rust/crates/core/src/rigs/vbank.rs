//! The pure part of virtual banks (`src/features/rigs/vbanks.ts`): which entry could make room, the names of the first
//! banks, and the repacking of a radio's banks.

use super::fit::{Profile, bank_index, channel_label};
use super::{MAX_SAFE, Refusal, bad, cut, ns, truthy_f};
use crate::jsutil;
use std::collections::{HashMap, HashSet};

/// Free channels a layout keeps at the end of each virtual bank.
pub const SPARE: f64 = 2.0;

#[derive(Debug, Clone)]
pub struct Bank {
    pub id: f64,
    pub name: String,
    pub first: f64,
    pub last: f64,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub id: f64,
    pub channel: f64,
    pub name: String,
    pub verified: bool,
}

/// The last entry nobody verified.
pub fn last_unverified(members: &[Member]) -> Option<&Member> {
    members.iter().rev().find(|m| !m.verified)
}

/// "2M" as "2 m".
fn pretty_band(b: &str) -> String {
    let lower = b.to_ascii_lowercase();
    let unit = ["cm", "mm", "m"].into_iter().find(|u| lower.ends_with(u));
    if let Some(u) = unit {
        let n = &b[..b.len() - u.len()];
        let number = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        if match n.split_once('.') {
            Some((a, f)) => number(a) && number(f),
            None => number(n),
        } {
            return format!("{n} {u}");
        }
    }
    b.to_string()
}

/// One channel of a radio's plan: the channel, its entry's Category and band ('' outside every band).
pub struct SeedSlot {
    pub channel: f64,
    pub group: String,
    pub band: String,
}

/// The first virtual banks of a radio: name, first and last channel, in channel order. Slots must be by channel.
pub fn seed_runs(profile: &Profile, slots: &[SeedSlot]) -> Vec<(String, f64, f64)> {
    let mut runs: Vec<(String, String, f64, f64)> = vec![];
    for s in slots {
        let g = if s.group.is_empty() {
            "Uncategorized"
        } else {
            &s.group
        };
        match runs.last_mut() {
            Some(cur)
                if cur.0 == g
                    && cur.1 == s.band
                    && bank_index(profile, cur.2) == bank_index(profile, s.channel) =>
            {
                cur.3 = s.channel
            }
            _ => runs.push((g.to_string(), s.band.clone(), s.channel, s.channel)),
        }
    }
    let mut bands: HashMap<&str, HashSet<&str>> = HashMap::new();
    for r in &runs {
        bands.entry(&r.0).or_default().insert(&r.1);
    }
    let mut used: HashSet<String> = HashSet::new();
    runs.iter()
        .map(|r| {
            let base = if bands[r.0.as_str()].len() > 1 && !r.1.is_empty() {
                format!("{} {}", r.0, pretty_band(&r.1))
            } else {
                r.0.clone()
            };
            let mut name = cut(&base, 40);
            let mut k = 2;
            while used.contains(&name.to_lowercase()) {
                name = format!("{} {k}", jsutil::slice16(&base, 0, 36));
                k += 1;
            }
            used.insert(name.to_lowercase());
            (name, r.2, r.3)
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct Planned {
    pub bank: Bank,
    pub first: f64,
    pub last: f64,
    /// Its entries, in their order.
    pub order: Vec<Member>,
    pub taken_out: Vec<Member>,
}

/// The stretch of channels a bank is packed into: its radio bank, or the whole radio.
fn span(p: &Profile, channels: Option<f64>, b: &Bank) -> (f64, f64) {
    let all = channels.unwrap_or(MAX_SAFE);
    match (bank_index(p, b.first), p.bank_size.filter(|n| truthy_f(*n))) {
        (Some(i), Some(size)) => (i * size + 1.0, ((i + 1.0) * size).min(all)),
        _ => (1.0, all),
    }
}

/// Repack a radio's virtual banks (`banks` by first channel, each with its members by channel) with `spare` free
/// channels at the end of each. `occupied` is every channel of the radio that holds an entry, in order.
pub fn layout(
    p: &Profile,
    channels: Option<f64>,
    spare: f64,
    banks: Vec<(Bank, Vec<Member>)>,
    occupied: &[f64],
) -> Result<Vec<Planned>, Refusal> {
    // a negative channel count would not survive the TypeScript's "lo-hi" text key
    if channels.is_some_and(|c| c < 0.0) {
        return Err(Refusal::Forward);
    }
    type Group = Vec<(Bank, Vec<Member>)>;
    let mut groups: Vec<((f64, f64), Group)> = vec![];
    for b in banks {
        let k = span(p, channels, &b.0);
        match groups.iter_mut().find(|g| g.0 == k) {
            Some(g) => g.1.push(b),
            None => groups.push((k, vec![b])),
        }
    }
    let mut plan = vec![];
    for ((lo, hi), list) in groups {
        let loose: Vec<f64> = occupied
            .iter()
            .copied()
            .filter(|c| *c >= lo && *c <= hi)
            .filter(|c| !list.iter().any(|(b, _)| *c >= b.first && *c <= b.last))
            .collect();
        if !loose.is_empty() {
            let shown: Vec<String> = loose.iter().take(8).map(|c| channel_label(p, *c)).collect();
            let more = if loose.len() > 8 {
                format!(" and {} more", loose.len() - 8)
            } else {
                String::new()
            };
            return bad(format!(
                "channels not in any virtual bank: {}{more}. Put them in one first",
                shown.join(", ")
            ));
        }
        let (rows, mut members): (Vec<Bank>, Vec<Vec<Member>>) = list.into_iter().unzip();
        let mut over =
            members.iter().map(|m| m.len() as f64 + spare).sum::<f64>() - (hi - lo + 1.0);
        let mut out: Vec<Vec<Member>> = rows.iter().map(|_| vec![]).collect();
        // how many could come out, so a refusal does not wait for a huge count
        while over > 0.0 {
            let mut pick = None;
            let mut most = 0;
            for (i, m) in members.iter().enumerate() {
                let n = m.iter().filter(|x| !x.verified).count();
                if n >= most && n > 0 {
                    most = n;
                    pick = Some(i);
                }
            }
            let Some(i) = pick else {
                return bad(format!(
                    "{}-{} is {} channel{} short for {} free in every virtual bank, and every entry left is verified",
                    channel_label(p, lo),
                    channel_label(p, hi),
                    ns(over),
                    if over == 1.0 { "" } else { "s" },
                    ns(spare),
                ));
            };
            let at = members[i].iter().rposition(|x| !x.verified).unwrap_or(0);
            let gone = members[i].remove(at);
            out[i].push(gone);
            over -= 1.0;
        }
        let mut cur = lo;
        for ((bank, order), taken_out) in rows.into_iter().zip(members).zip(out) {
            let first = cur;
            let last = cur + order.len() as f64 + spare - 1.0;
            cur = last + 1.0;
            plan.push(Planned {
                bank,
                first,
                last,
                order,
                taken_out,
            });
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_radio_gives_up_the_last_unverified_entry() {
        let bank = Bank {
            id: 1.0,
            name: "A".into(),
            first: 1.0,
            last: 3.0,
        };
        let m = |i: f64, v: bool| Member {
            id: i,
            channel: i,
            name: format!("e{i}"),
            verified: v,
        };
        let members = vec![m(1.0, false), m(2.0, false), m(3.0, true)];
        let p = Profile::default();
        let plan = layout(
            &p,
            Some(4.0),
            2.0,
            vec![(bank.clone(), members.clone())],
            &[1.0, 2.0, 3.0],
        )
        .unwrap();
        assert_eq!(plan[0].taken_out[0].id, 2.0);
        assert_eq!((plan[0].first, plan[0].last), (1.0, 4.0));
        assert!(layout(&p, Some(2.0), 2.0, vec![(bank, members)], &[1.0, 2.0, 3.0]).is_err());
    }

    #[test]
    fn band_names() {
        assert_eq!(pretty_band("70CM"), "70 cm");
        assert_eq!(pretty_band("1.25M"), "1.25 m");
    }
}
