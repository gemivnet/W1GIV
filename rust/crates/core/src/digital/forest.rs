//! The second opinion on the chance of an answer: a random forest over what was on the band when a call began, blended
//! half and half with the small logistic model of [`super::chance`]. Rust only; the same rows give the same trees.
//!
//! It went in because the blend's error was lower on the operator's own calls, each predicted from earlier ones only. How both do since is
//! counted on the Digital page.

use crate::v8math;

/// How many numbers describe a call (the server's `digital/forest.rs` fills them), before the old model's own opinion.
pub const INPUTS: usize = 38;
const WIDTH: usize = INPUTS + 1;
const TREES: usize = 300;
/// The fewest calls in a leaf.
const LEAF: usize = 10;
/// How many inputs each split may look at.
const LOOK: usize = 12;
/// Fewer calls than this say nothing yet.
pub const ENOUGH: usize = 300;

pub type Inputs = [f64; INPUTS];

#[derive(Debug, Clone, Copy)]
enum Node {
    /// Input, limit, and where "above" goes; "not above" is the next node.
    Split(u8, f64, u32),
    Leaf(f64),
}

#[derive(Debug, Clone)]
pub struct Forest {
    trees: Vec<Vec<Node>>,
}

/// xorshift64*: the same trees every time.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize) % n
    }
}

fn odds(p: f64) -> f64 {
    let p = p.clamp(0.02, 0.98);
    v8math::log(p / (1.0 - p))
}

fn row(x: &Inputs, old: f64) -> [f64; WIDTH] {
    let mut r = [0.0; WIDTH];
    for (to, from) in r.iter_mut().zip(x) {
        *to = if from.is_finite() { *from } else { 0.0 };
    }
    r[INPUTS] = if old.is_finite() { odds(old) } else { 0.0 };
    r
}

/// One call of the past: what was known, what the old model said, and whether it was answered.
#[derive(Debug, Clone)]
pub struct Past {
    pub x: Inputs,
    pub old: f64,
    pub answered: bool,
}

/// None with fewer than [`ENOUGH`] calls.
pub fn grow(past: &[Past]) -> Option<Forest> {
    if past.len() < ENOUGH {
        return None;
    }
    let rows: Vec<([f64; WIDTH], bool)> = past
        .iter()
        .map(|p| (row(&p.x, p.old), p.answered))
        .collect();
    let trees = (0..TREES)
        .map(|t| {
            let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ ((t as u64 + 1) << 20));
            let mut pick: Vec<u32> = (0..rows.len())
                .map(|_| dice.below(rows.len()) as u32)
                .collect();
            let mut out = Vec::new();
            split(&rows, &mut pick, &mut dice, &mut out);
            out
        })
        .collect();
    Some(Forest { trees })
}

fn split(rows: &[([f64; WIDTH], bool)], pick: &mut [u32], dice: &mut Dice, out: &mut Vec<Node>) {
    let n = pick.len();
    let yes = pick.iter().filter(|&&i| rows[i as usize].1).count();
    let leaf = Node::Leaf(yes as f64 / n.max(1) as f64);
    if n < 2 * LEAF || yes == 0 || yes == n {
        out.push(leaf);
        return;
    }
    // the split whose two sides are the purest (Gini): the most of sum(yes^2 + no^2)/n over both
    let pure = |y: usize, n: usize| {
        let (y, n) = (y as f64, n as f64);
        (y * y + (n - y) * (n - y)) / n
    };
    let (mut best, mut at) = (pure(yes, n) + 1e-9, None);
    let mut order: Vec<usize> = (0..WIDTH).collect();
    let mut sorted: Vec<(f64, bool)> = Vec::with_capacity(n);
    for k in 0..LOOK {
        let j = k + dice.below(WIDTH - k);
        order.swap(k, j);
        let f = order[k];
        sorted.clear();
        sorted.extend(pick.iter().map(|&i| {
            let r = &rows[i as usize];
            (r.0[f], r.1)
        }));
        sorted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut left = 0;
        for i in 1..n {
            left += usize::from(sorted[i - 1].1);
            if i < LEAF || n - i < LEAF || sorted[i].0 <= sorted[i - 1].0 {
                continue;
            }
            let v = pure(left, i) + pure(yes - left, n - i);
            if v > best {
                best = v;
                at = Some((f, (sorted[i - 1].0 + sorted[i].0) / 2.0));
            }
        }
    }
    let Some((f, limit)) = at else {
        out.push(leaf);
        return;
    };
    let mut low = 0;
    for i in 0..n {
        if rows[pick[i] as usize].0[f] <= limit {
            pick.swap(i, low);
            low += 1;
        }
    }
    if low == 0 || low == n {
        out.push(leaf); // two neighbours so close that their middle is one of them
        return;
    }
    let me = out.len();
    out.push(leaf);
    let (a, b) = pick.split_at_mut(low);
    split(rows, a, dice, out);
    let above = out.len() as u32;
    split(rows, b, dice, out);
    out[me] = Node::Split(f as u8, limit, above);
}

impl Forest {
    /// The chance of an answer, 0 to 1: the trees' mean and the old model's, half and half.
    pub fn chance(&self, x: &Inputs, old: f64) -> f64 {
        let r = row(x, old);
        let sum: f64 = self
            .trees
            .iter()
            .map(|t| {
                let mut i = 0;
                loop {
                    match t[i] {
                        Node::Leaf(p) => return p,
                        Node::Split(f, limit, above) => {
                            i = if r[f as usize] <= limit {
                                i + 1
                            } else {
                                above as usize
                            }
                        }
                    }
                }
            })
            .sum();
        let s = (odds(sum / self.trees.len() as f64) + r[INPUTS]) / 2.0;
        1.0 / (1.0 + v8math::exp(-s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_learns_a_rule_the_old_model_cannot_see_and_says_the_same_twice() {
        let mut d = Dice(7);
        let mut one = || {
            let mut x = [0.0; INPUTS];
            for v in &mut x {
                *v = d.below(100) as f64;
            }
            let answered = x[3] > 35.0 && x[9] > 35.0;
            Past {
                x,
                old: 0.4,
                answered,
            }
        };
        let past: Vec<Past> = (0..900).map(|_| one()).collect();
        assert!(grow(&past[..ENOUGH - 1]).is_none());
        let (a, b) = (grow(&past).unwrap(), grow(&past).unwrap());
        let tests: Vec<Past> = (0..300).map(|_| one()).collect();
        let right = tests
            .iter()
            .filter(|p| (a.chance(&p.x, 0.5) > 0.47) == p.answered)
            .count();
        assert!(right > 240, "{right} of 300");
        assert!(
            tests
                .iter()
                .all(|p| a.chance(&p.x, 0.5) == b.chance(&p.x, 0.5))
        );
        let mut bad = tests[0].x;
        bad[0] = f64::NAN;
        assert!((0.0..=1.0).contains(&a.chance(&bad, f64::NAN)));
    }
}
