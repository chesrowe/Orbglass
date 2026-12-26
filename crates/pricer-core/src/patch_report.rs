//! The patch day report: what a new version of Path of Building's numbers
//! (the game's patch, and what PoB itself put right) did to the character,
//! and which of its gems and passives it came from.
//!
//! From the ideas list Ches approved (2026-12-26): "After a game or Path of
//! Building update, says what it did to your build: 'Boss damage -4%, from
//! this support'". The build is the same on both sides, so any difference is
//! the update's.
//!
//! **Where it came from.** A piece whose text differs between the two
//! versions is one the patch changed. What that came to is measured, not
//! guessed from the text: the damage is worked out with and without the
//! piece in both versions, and how much more (or less) the piece multiplies
//! it by now is its share. What the shares don't add up to is said as such:
//! it is the skills' own numbers, or a mistake PoB has put right, and no one
//! support or passive's doing.
//!
//! Pure: pricer-app asks the two versions and keeps the reports.

use serde::{Deserialize, Serialize};

use crate::build_compare::{RotationRow, Row};
use crate::pob::dps_number;

/// What a piece of the build is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Skill,
    Support,
    Passive,
    Item,
}

/// A gem, a passive or an item of the build, as one version has it (the
/// helper's `pieces`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub kind: Kind,
    pub name: String,
    /// The skill a support is for, or the slot an item is worn in.
    #[serde(default)]
    pub of: Option<String>,
    /// A gem's socket group and its place in it, from 1.
    #[serde(default)]
    pub group: Option<u32>,
    #[serde(default)]
    pub place: Option<u32>,
    /// A passive's id.
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub lines: Vec<String>,
}

impl Piece {
    /// The same piece in the other version: a gem and a passive by where
    /// they are (a patch can rename one), an item by its slot.
    fn is(&self, other: &Piece) -> bool {
        self.kind == other.kind
            && (self.group, self.place, self.id) == (other.group, other.place, other.id)
            && (self.kind != Kind::Item || self.of == other.of)
    }
}

/// A piece the patch changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    /// As the newer version has it (the older, for one the newer lacks).
    pub piece: Piece,
    pub gone: Vec<String>,
    pub new: Vec<String>,
    /// The version that doesn't know it: its numbers were without it.
    #[serde(default)]
    pub unknown_to: Option<Which>,
    /// What the change does to the damage, in percent. None: not measured
    /// (a skill can't be taken out of its own damage, nor an item out of a
    /// character's defences alone).
    #[serde(default)]
    pub effect: Option<f64>,
}

impl Changed {
    /// A piece whose words are the same, to be measured all the same.
    pub fn same_words(piece: &Piece) -> Changed {
        Changed {
            piece: piece.clone(),
            gone: Vec::new(),
            new: Vec::new(),
            unknown_to: None,
            effect: None,
        }
    }

    /// The words are the same, and only how it is counted differs.
    pub fn counted_anew(&self) -> bool {
        self.unknown_to.is_none() && self.gone.is_empty() && self.new.is_empty()
    }

    /// Neither its words nor what it does changed.
    pub fn is_nothing(&self) -> bool {
        self.counted_anew() && self.effect.is_none_or(|e| e.abs() < WORTH)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Which {
    Before,
    After,
}

/// The lines of `a` that `b` hasn't, each as often as it is there more.
fn beyond(a: &[String], b: &[String]) -> Vec<String> {
    let mut rest: Vec<&String> = b.iter().collect();
    a.iter()
        .filter(|l| match rest.iter().position(|r| r == l) {
            Some(at) => {
                rest.swap_remove(at);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

/// The pieces that aren't the same in both versions, skills first. A passive
/// taken many times over (small ones of one name and text) is said once.
pub fn changed(before: &[Piece], after: &[Piece]) -> Vec<Changed> {
    let mut out: Vec<Changed> = Vec::new();
    for now in after {
        let was = before.iter().find(|p| p.is(now));
        let c = match was {
            Some(was) => Changed {
                piece: now.clone(),
                gone: beyond(&was.lines, &now.lines),
                new: beyond(&now.lines, &was.lines),
                unknown_to: None,
                effect: None,
            },
            None => Changed {
                piece: now.clone(),
                gone: Vec::new(),
                new: Vec::new(),
                unknown_to: Some(Which::Before),
                effect: None,
            },
        };
        if c.unknown_to.is_some() || !c.gone.is_empty() || !c.new.is_empty() {
            out.push(c);
        }
    }
    for was in before {
        if !after.iter().any(|p| p.is(was)) {
            out.push(Changed {
                piece: was.clone(),
                gone: Vec::new(),
                new: Vec::new(),
                unknown_to: Some(Which::After),
                effect: None,
            });
        }
    }
    out.sort_by(|a, b| (a.piece.kind, &a.piece.name).cmp(&(b.piece.kind, &b.piece.name)));
    out
}

/// What a piece's change does to the damage, in percent, from the damage
/// `[with it, without it]` in each version. None when a side has none to
/// compare by.
pub fn effect(before: [f64; 2], after: [f64; 2]) -> Option<f64> {
    let worth = |[with, without]: [f64; 2]| {
        (with > 0.0 && without > 0.0 && with.is_finite() && without.is_finite())
            .then_some(with / without)
    };
    Some((worth(after)? / worth(before)? - 1.0) * 100.0)
}

/// What a patch did to the character.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// The versions it is between.
    pub from: String,
    pub to: String,
    /// When it was made (unix seconds).
    pub at: u64,
    /// The build file it is of, and the character's level then.
    pub build: String,
    pub level: u32,
    /// What the damage is of: a rotation's name, or none for the main skill
    /// alone.
    pub damage_of: Option<String>,
    /// The damage before and after, and why one is missing.
    pub damage: [Option<f64>; 2],
    pub problem: Option<String>,
    /// PoB's effective hit pool.
    pub toughness: [Option<f64>; 2],
    /// Each rotation of the build.
    pub rotations: Vec<RotationRow>,
    /// Every stat of the character's sheet that differs.
    pub rows: Vec<Row>,
    pub unchanged: usize,
    /// The skill those rows' damage is of.
    pub skill: Option<String>,
    pub changed: Vec<Changed>,
}

/// Less than this (percent) is no change worth telling: the simulated
/// rotations round here and there.
pub const WORTH: f64 = 0.05;

/// The change from `a` to `b` in percent.
fn percent([a, b]: [Option<f64>; 2]) -> Option<f64> {
    let (a, b) = (a?, b?);
    (a > 0.0 && b.is_finite()).then_some((b / a - 1.0) * 100.0)
}

/// `-3.4%`, or `the same`.
pub fn percent_words(p: f64) -> String {
    if p.abs() < WORTH {
        "the same".to_owned()
    } else {
        format!("{p:+.1}%")
    }
}

/// `412k to 398k`, or the one number when nothing moved.
pub fn from_to([a, b]: [Option<f64>; 2]) -> String {
    let word = |v: Option<f64>| v.map_or("?".to_owned(), dps_number);
    let (a, b) = (word(a), word(b));
    if a == b { b } else { format!("{a} to {b}") }
}

impl Report {
    pub fn damage_change(&self) -> Option<f64> {
        percent(self.damage)
    }

    pub fn toughness_change(&self) -> Option<f64> {
        percent(self.toughness)
    }

    /// The change in damage no measured piece accounts for, in percent;
    /// none when it is too little to tell or nothing was measured.
    pub fn rest(&self) -> Option<f64> {
        let total = 1.0 + self.damage_change()? / 100.0;
        let told: f64 = self
            .changed
            .iter()
            .filter_map(|c| c.effect)
            .map(|e| 1.0 + e / 100.0)
            .product();
        let rest = (total / told - 1.0) * 100.0;
        // Shares multiply only roughly (two supports can lean on each
        // other): under a tenth of a percent it isn't worth a line.
        (rest.is_finite() && rest.abs() >= 0.1).then_some(rest)
    }

    /// The pieces with a share in the damage, the biggest first.
    pub fn causes(&self) -> Vec<&Changed> {
        let mut out: Vec<&Changed> = self
            .changed
            .iter()
            .filter(|c| c.effect.is_some_and(|e| e.abs() >= WORTH))
            .collect();
        let size = |c: &Changed| c.effect.unwrap_or(0.0).abs();
        out.sort_by(|a, b| size(b).total_cmp(&size(a)));
        out
    }

    /// The pieces changed with no share in the damage.
    pub fn others(&self) -> Vec<&Changed> {
        self.changed
            .iter()
            .filter(|c| c.effect.is_none_or(|e| e.abs() < WORTH))
            .collect()
    }

    /// Nothing about the character moved, in any number.
    pub fn nothing(&self) -> bool {
        self.rows.is_empty()
            && self.rotations.iter().all(|r| match (&r.before, &r.after) {
                (Ok(b), Ok(a)) => b.round() == a.round(),
                (b, a) => b == a,
            })
            && self.damage_change().is_none_or(|d| d.abs() < WORTH)
    }
}

/// Reports kept, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reports {
    pub reports: Vec<Report>,
}

/// More than a season of PoB versions, for a few characters.
const KEPT: usize = 60;

impl Reports {
    /// Puts a report in, in place of one of the same two versions and build.
    pub fn add(&mut self, r: Report) {
        self.reports
            .retain(|o| (&o.from, &o.to, &o.build) != (&r.from, &r.to, &r.build));
        self.reports.push(r);
        let over = self.reports.len().saturating_sub(KEPT);
        self.reports.drain(..over);
    }

    /// A build's, newest first.
    pub fn of<'a>(&'a self, build: &'a str) -> impl Iterator<Item = &'a Report> {
        self.reports.iter().rev().filter(move |r| r.build == build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn support(name: &str, place: u32, lines: &[&str]) -> Piece {
        Piece {
            kind: Kind::Support,
            name: name.into(),
            of: Some("Viper Strike".into()),
            group: Some(1),
            place: Some(place),
            id: None,
            lines: lines.iter().map(|l| (*l).to_owned()).collect(),
        }
    }

    #[test]
    fn a_piece_the_patch_changed_is_told_by_its_lines() {
        let before = [
            support("Multitrap", 2, &["30% less Damage", "Support"]),
            support("Swift Affliction", 3, &["20% more Damage over Time"]),
        ];
        let after = [
            support("Multitrap", 2, &["20% less Damage", "Support"]),
            before[1].clone(),
        ];
        let c = changed(&before, &after);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].piece.name, "Multitrap");
        assert_eq!(c[0].gone, ["30% less Damage"]);
        assert_eq!(c[0].new, ["20% less Damage"]);
        assert!(changed(&before, &before).is_empty());
    }

    /// A new item base, say: the older version's numbers were without it,
    /// and the drop or gain is no patch's.
    #[test]
    fn a_piece_one_version_doesnt_know_is_said() {
        let known = [support("Multitrap", 2, &[])];
        let c = changed(&[], &known);
        assert_eq!(c[0].unknown_to, Some(Which::Before));
        let c = changed(&known, &[]);
        assert_eq!(c[0].unknown_to, Some(Which::After));
    }

    #[test]
    fn a_share_is_what_the_piece_multiplies_by_now_against_then() {
        // Worth 20% more before and 10% more now, whatever else moved.
        let e = effect([120.0, 100.0], [220.0, 200.0]).unwrap();
        assert!((e - (1.1 / 1.2 - 1.0) * 100.0).abs() < 1e-9);
        assert_eq!(effect([120.0, 0.0], [220.0, 200.0]), None);
    }

    fn report(damage: [f64; 2], effects: &[f64]) -> Report {
        Report {
            damage: damage.map(Some),
            changed: effects
                .iter()
                .map(|e| Changed {
                    piece: support("Multitrap", 2, &[]),
                    gone: Vec::new(),
                    new: Vec::new(),
                    unknown_to: None,
                    effect: Some(*e),
                })
                .collect(),
            ..Report::default()
        }
    }

    #[test]
    fn what_the_pieces_dont_account_for_is_left_over() {
        // 0.9 x 0.8 = 0.72 of 100: all told.
        assert_eq!(report([100.0, 72.0], &[-10.0, -20.0]).rest(), None);
        let rest = report([100.0, 81.0], &[-10.0]).rest().unwrap();
        assert!((rest + 10.0).abs() < 1e-9);
        let r = report([100.0, 72.0], &[-10.0, 0.0, -20.0]);
        let order: Vec<_> = r.causes().iter().map(|c| c.effect.unwrap()).collect();
        assert_eq!(order, [-20.0, -10.0]);
        assert_eq!(r.others().len(), 1);
    }

    /// PoB's own mistake put right: a support with the same words that does
    /// less now is told, one that does the same isn't.
    #[test]
    fn a_support_counted_anew_is_told_only_when_it_does_something_else() {
        let mut c = Changed::same_words(&support("Swift Affliction", 3, &["20% more"]));
        assert!(c.is_nothing());
        c.effect = Some(0.01);
        assert!(c.is_nothing());
        c.effect = Some(-0.7);
        assert!(!c.is_nothing() && c.counted_anew());
        c.new.push("30% more".into());
        assert!(!c.counted_anew());
    }

    #[test]
    fn numbers_in_words() {
        assert_eq!(percent_words(-3.44), "-3.4%");
        assert_eq!(percent_words(0.01), "the same");
        assert_eq!(from_to([Some(100.0), Some(100.0)]), "100");
        assert!(report([100.0, 100.0], &[]).nothing());
        assert!(!report([100.0, 99.0], &[]).nothing());
    }

    #[test]
    fn a_report_made_again_takes_the_old_ones_place() {
        let mut all = Reports::default();
        let of = |to: &str, build: &str, at| Report {
            to: to.into(),
            build: build.into(),
            at,
            ..Report::default()
        };
        all.add(of("1", "a", 1));
        all.add(of("2", "a", 2));
        all.add(of("1", "b", 3));
        all.add(of("1", "a", 4));
        let at: Vec<_> = all.of("a").map(|r| r.at).collect();
        assert_eq!(at, [4, 2]);
    }
}
