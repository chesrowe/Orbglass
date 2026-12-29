//! "What should I do with this item?": every next step the simulator knows,
//! played out many times, with what the item sells for at the end.
//!
//! Ches chose the order (2026-12-26): the best average profit first, among
//! the crafts that never spend more than a budget Ches sets, with each one's
//! chance of losing money beside it.
//!
//! How a craft is judged. It is played [`Session`] by [`Session`], the same
//! rolls the simulator makes, so there is one set of crafting rules in the
//! app and not a second one here. After the first step a run goes on by
//! simple rules a person can follow ([`Then`]), and stops to sell once one
//! more orb would cost more than it adds. Profit is what the item sells for
//! at the end, less what was spent, less what it sells for now: what
//! crafting adds over selling it as it is.
//!
//! Chaos Orbs are tried in a row too, with the point to stop at picked from
//! rows rolled for it ([`when_to_stop`]): a good enough item, a good modifier
//! lost, or the budget spent.
//!
//! What an item sells for is the hard part. Nobody can price the hundreds of
//! different items a craft can end in: that would be hundreds of trade
//! searches, against a limit of a few in a minute. So an item is given a
//! score, its best mods' ratings added up (the ratings the price check picks
//! a rare's mods by, [`crate::quick`]), and [`Market`] learns what each score
//! sells for from a few real price checks, of the items the answer hangs on
//! the most ([`Advice::to_price`]). Before any it goes by a typical curve,
//! and [`Market::checks`] lets the window say so.
//!
//! What it can't know, and the window says: the game's real odds (Craft of
//! Exile's estimates, as everywhere in the simulator), and what a buyer pays
//! for two mods that suit each other. Vaal Orbs, Divine Orbs, Fracturing Orbs
//! and Orbs of Chance aren't tried: their worth lies in what the score can't
//! see (sockets, rolls, a base to craft on, a unique).

use std::collections::{HashMap, HashSet};

use super::abyss::Bone;
use super::coe::BoneSlot;
use super::desc::Descriptions;
use super::forge::{Mark, Material};
use super::kit::{Kit, Pool};
use super::omens::{OmenKind, Target};
use super::orbs::{self, CraftItem, Orb, OrbKind, Rarity, Tier};
use super::pool::{self, Entry, ItemMod};
use super::session::{Ask, Dice, Session, omen_name};
use super::{CraftData, CurrencyDef};
use crate::quick;

/// How many times each craft is played at first, to find the promising ones.
const FIRST_LOOK: usize = 60;
/// How many times the promising ones are: enough that a 1 in 50 jackpot
/// comes up about a dozen times.
const CLOSER: usize = 700;
/// How many crafts get the closer look.
const PROMISING: usize = 10;
/// The most Chaos Orbs in a row that are thought through. With cheap orbs a
/// budget pays for hundreds; what comes after this many hardly changes which
/// craft is best, and each one is played out.
const IN_A_ROW: usize = 30;
/// How many rows of Chaos Orbs a stopping point is picked from.
const ROWS: usize = 80;
/// How many scores are tried as the one to stop at.
const STOPS: usize = 8;
/// How many times what the item sells for now a price to stop at has to be.
const CLEARLY_MORE: f64 = 1.1;
/// The most a run goes on for: no craft of an item takes this many steps.
const LONGEST: usize = 12;

/// What the item is used on it: one thing a person clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Use {
    Orb(Orb),
    /// An essence or alloy.
    Essence(CurrencyDef),
    /// A bone, and its reveal at the Well of Souls (the best of the options
    /// taken).
    Bone(CurrencyDef, Bone),
    /// A reforging material on the item's worst modifier it can mark, and
    /// the Reforging Bench.
    Reforge(CurrencyDef, Material),
    /// The Well of Souls, for an item that still has an Unrevealed modifier
    /// (copied between the bone and the reveal). Costs nothing by itself.
    Reveal,
    /// The Reforging Bench, for an item that already has a mark.
    Bench,
}

/// One step: what is used, with which omens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub what: Use,
    pub omens: Vec<OmenKind>,
}

impl Move {
    pub(super) fn orb(kind: OrbKind, tier: Tier, omens: &[OmenKind]) -> Move {
        Move {
            what: Use::Orb(Orb::new(kind, tier)),
            omens: omens.to_vec(),
        }
    }

    /// Everything it uses up, by the game's names, the currency first.
    pub fn uses(&self, data: &CraftData) -> Vec<String> {
        let first = match &self.what {
            Use::Orb(o) => Some(o.name()),
            Use::Essence(d) | Use::Bone(d, _) | Use::Reforge(d, _) => Some(d.name.clone()),
            Use::Reveal | Use::Bench => None,
        };
        first
            .into_iter()
            .chain(self.omens.iter().filter_map(|&o| omen_name(o, data)))
            .collect()
    }
}

/// How a run goes on after its first step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Then {
    /// Sold as it comes out.
    Sell,
    /// Made Rare and filled with Exalted Orbs, for as long as each one adds
    /// more than it costs. A Magic item scoring under `go_on` isn't worth
    /// that, and is sold as it is.
    Finish { go_on: f64 },
    /// The first step again and again (a Chaos Orb, with the omens it was
    /// used with), until [`Stop`] says so; then as [`Then::Finish`].
    Again(Stop),
}

/// When to stop doing the same step again: the first of the three that comes
/// true. All of them can be checked by a player with the item in hand, who
/// has to know beforehand where the gamble ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    /// The item's score is this good.
    pub at: f64,
    /// It fell under this score: what it was worth keeping for is gone, and
    /// more orbs would cost more than they bring back. `None`: going on pays
    /// however bad it gets.
    pub below: Option<f64>,
    /// It was done this many times, the first one counted: what the budget
    /// pays for.
    pub most: usize,
}

impl Stop {
    /// Whether to go on with an item of `score` after `done` times.
    fn goes_on(&self, score: f64, done: usize) -> bool {
        done < self.most && score < self.at && self.below.is_none_or(|b| score >= b)
    }
}

/// A mod's score at which a Magic item is worth going on with; each is
/// tried. 0: always; the others are a good mod (a T3 life), a top one, and
/// two good ones.
const GO_ON: [f64; 4] = [0.0, 5.0, 8.0, 11.0];

/// A good mod's worth: a T3 life. Options at a reveal worse than this are
/// rolled again, and the window names only better ones among the good news.
pub(super) const GOOD: f64 = 5.0;

/// What currencies cost, by the game's names, in Exalted Orbs.
pub type Costs = HashMap<String, f64>;

/// What an item of each score sells for, in Exalted Orbs: a curve through
/// the real prices found so far.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Market {
    /// (score, price) of each item priced.
    found: Vec<(f64, f64)>,
    /// Scores the trade site had no answer for: not asked about again.
    nobody: Vec<f64>,
    /// What an item with no modifiers sells for as it is, apart from the
    /// curve: that is the price of a base to craft on (its item level, its
    /// sockets), not of an item with modifiers nobody wants. On the curve it
    /// lifted every poor result to the base's own price, and a poor result's
    /// price pulled the base's down to half (Ches's Hexed Blade, 2026-12-29).
    /// `None` inside: nobody sells one.
    plain: Vec<(Plain, Option<f64>)>,
}

/// What tells one plain base from another of the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plain {
    item_level: u32,
    sockets: u32,
}

impl Plain {
    /// `None`: it has modifiers, so its score says what it sells for.
    fn of(item: &CraftItem) -> Option<Plain> {
        item.mods.is_empty().then_some(Plain {
            item_level: item.item_level,
            sockets: item.sockets.own + item.added_sockets,
        })
    }
}

impl Market {
    /// The curve before any check: ln(price) = START + SLOPE x score. A rare
    /// with nothing good is worth nothing, one with a top mod about an
    /// Exalted Orb, one with four about a Divine. A judgement, not a
    /// measurement: it only has to be sane until real prices bend it.
    const START: f64 = -1.2;
    const SLOPE: f64 = 0.25;
    /// How many checks the typical curve counts as: little for its height
    /// (kinds of item differ hugely), more for its slope.
    const TRUST_START: f64 = 0.2;
    const TRUST_SLOPE: f64 = 40.0;
    /// How near in score (about half a good mod) a check speaks for more
    /// than the curve.
    const NEAR: f64 = 3.0;
    /// How far past the best item checked the curve is believed. Prices grow
    /// by the multiple, so a curve followed far past what was seen makes any
    /// long shot look like a fortune.
    const BEYOND: f64 = 3.0;
    /// Under this an item isn't worth a listing: counted as nothing.
    const SELLS: f64 = 1.0;

    /// Learns what `item`, of this score, sells for; `None`: nobody sells
    /// one like it.
    pub fn learn_item(&mut self, item: &CraftItem, score: f64, price: Option<f64>) {
        match (Plain::of(item), price) {
            (Some(plain), _) => self.plain.push((plain, price)),
            (None, Some(price)) => self.learn(score, price),
            (None, None) => self.no_price(score),
        }
    }

    /// Whether `item`, of this score, needs no search of its own.
    pub fn knows_item(&self, item: &CraftItem, score: f64) -> bool {
        match Plain::of(item) {
            Some(plain) => self.plain.iter().any(|(p, _)| *p == plain),
            None => self.knows(score),
        }
    }

    /// What `item`, of this score, sells for as it is.
    pub fn price_of(&self, item: &CraftItem, score: f64) -> f64 {
        let own =
            Plain::of(item).and_then(|plain| self.plain.iter().rev().find(|(p, _)| *p == plain)?.1);
        match own {
            Some(price) if price < Self::SELLS => 0.0,
            Some(price) => price,
            None => self.price(score),
        }
    }

    /// Learns that an item of this score sells for `price`. One that sold
    /// for nothing teaches too: it counts as half an Exalted Orb.
    pub fn learn(&mut self, score: f64, price: f64) {
        if score.is_finite() && price.is_finite() {
            self.found.push((score, price.max(0.5)));
        }
    }

    /// Learns that nobody sells anything like an item of this score, so
    /// there is no price to learn: it isn't asked for again.
    pub fn no_price(&mut self, score: f64) {
        self.nobody.push(score);
    }

    /// Whether an item of `score` needs no search of its own: a real one (or
    /// its finding nobody selling any) was made of an item much like it.
    pub fn knows(&self, score: f64) -> bool {
        let mut asked = self.found.iter().map(|(s, _)| s).chain(&self.nobody);
        // Half as near as a check speaks for: this is the price everything
        // else is judged against.
        asked.any(|s| (s - score).abs() < Self::NEAR / 2.0)
    }

    /// How many searches it took, those that found nobody selling one too.
    pub fn searches(&self) -> usize {
        self.found.len() + self.nobody.len() + self.plain.len()
    }

    /// How many real prices it rests on.
    pub fn checks(&self) -> usize {
        self.found.len() + self.plain.iter().filter(|(_, p)| p.is_some()).count()
    }

    /// The curve's height and slope: the least squares through the prices'
    /// logarithms, pulled to the typical curve while there are few.
    fn line(&self) -> (f64, f64) {
        let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (
            Self::TRUST_START,
            0.0,
            Self::TRUST_START * Self::START,
            Self::TRUST_SLOPE,
            Self::TRUST_SLOPE * Self::SLOPE,
        );
        for &(x, price) in &self.found {
            let y = price.ln();
            n += 1.0;
            sx += x;
            sy += y;
            sxx += x * x;
            sxy += x * y;
        }
        // The trust in the slope is always there, so this never divides by 0.
        let slope = (n * sxy - sx * sy) / (n * sxx - sx * sx);
        // Better mods never make an item cheaper, whatever two odd listings
        // say.
        let slope = slope.max(0.03);
        ((sy - slope * sx) / n, slope)
    }

    /// [`Self::price`], with the curve worked out once for many scores.
    fn curve(&self) -> impl Fn(f64) -> f64 + '_ {
        let (start, slope) = self.line();
        let furthest = self
            .found
            .iter()
            .map(|(s, _)| *s)
            .reduce(f64::max)
            .map_or(f64::INFINITY, |s| s + Self::BEYOND);
        move |score: f64| {
            let score = score.min(furthest);
            let line = |s: f64| start + slope * s;
            // How far off the line the checks near this score were. The 0.1
            // is the line's own say: at a score that was checked, the real
            // price should all but win.
            let (mut off, mut weight) = (0.0, 0.1);
            for &(s, price) in &self.found {
                let w = (-((s - score) / Self::NEAR).powi(2)).exp();
                off += w * (price.ln() - line(s));
                weight += w;
            }
            let price = (line(score) + off / weight).exp();
            if price < Self::SELLS { 0.0 } else { price }
        }
    }

    /// What an item of `score` sells for.
    pub fn price(&self, score: f64) -> f64 {
        self.curve()(score)
    }
}

/// What the advisor works on: the item's kit cut down to its base (the
/// game's thousands of mods would be searched at every roll), and each mod's
/// rating.
pub struct Bench<'a> {
    pub(super) kit: &'a Kit,
    /// The mods that can come up on this base only.
    pub(super) data: CraftData,
    pub(super) entries: Vec<Entry<'a>>,
    /// Each mod's worth at its tier on this base, by the game's id. The
    /// planner (`making.rs`) puts its own here: what is wanted, or not.
    pub(super) worth: HashMap<String, f64>,
    category: String,
}

/// Mods are written out only for the items shown and priced: worked out for
/// every roll, their words would take most of the time.
pub(super) fn wordless() -> Descriptions {
    Descriptions::new(Vec::new())
}

/// How many of an item's mods its price hangs on (the price check's own
/// number).
const COUNTED: usize = quick::LIMIT;

fn score_of(mut worths: Vec<f64>) -> f64 {
    worths.retain(|w| *w >= quick::FLOOR);
    worths.sort_by(|a, b| b.total_cmp(a));
    worths.iter().take(COUNTED).sum()
}

impl<'a> Bench<'a> {
    pub fn new(kit: &'a Kit, session: &Session, pool: &Pool) -> Bench<'a> {
        let base = &session.base;
        let entries = kit.entries(pool);
        let mut ids: HashSet<&str> = kit
            .coe
            .mods_of(&base.id)
            .iter()
            .map(|(id, _)| id.as_str())
            .collect();
        for e in &kit.coe.essences {
            ids.extend(kit.coe.essence_mods(e, &base.id).iter().map(String::as_str));
        }
        ids.extend(kit.data.blood.pool(&base.id, None));
        ids.extend(session.item.mods.iter().filter_map(|m| m.id.as_deref()));
        let mods: Vec<_> = kit
            .data
            .mods
            .iter()
            .filter(|m| ids.contains(m.id.as_str()))
            .cloned()
            .collect();
        let category = crate::category::of_base(&base.name)
            .unwrap_or_default()
            .to_owned();
        let worth = mods
            .iter()
            .map(|m| {
                let lines = orbs::range_lines(m, &kit.descriptions).join("\n");
                // A mod no orb rolls (an essence's, a desecrated one) has no
                // tier: the ratings count it as a good one.
                let tier = entries
                    .iter()
                    .any(|e| e.m.id == m.id)
                    .then(|| orbs::tier(m, &entries) as u32);
                let worth = quick::base_worth(&lines, &category) * quick::tier_share(tier);
                (m.id.clone(), worth)
            })
            .collect();
        Bench {
            kit,
            data: CraftData {
                mods,
                bases: Vec::new(),
                descriptions: Vec::new(),
                orb_levels: kit.data.orb_levels.clone(),
                omens: kit.data.omens.clone(),
                essences: kit.data.essences.clone(),
                currencies: kit.data.currencies.clone(),
                blood: kit.data.blood.clone(),
            },
            entries,
            worth,
            category,
        }
    }

    /// A mod's worth on this base.
    pub(super) fn worth(&self, m: &ItemMod) -> f64 {
        match m.id.as_deref().and_then(|id| self.worth.get(id)) {
            Some(w) => *w,
            // A mark or an Unrevealed mod shows nothing to buy.
            None if m.veil.is_some() || m.forge.is_some() => 0.0,
            // A mod the game's files don't have: by its words.
            None => {
                quick::base_worth(&m.lines.join("\n"), &self.category) * quick::tier_share(None)
            }
        }
    }

    /// The item's score: its best mods' ratings added up.
    pub fn score(&self, item: &CraftItem) -> f64 {
        score_of(item.mods.iter().map(|m| self.worth(m)).collect())
    }

    /// The steps worth trying on the item now. Not every pair of omens is:
    /// only those a person would think of.
    pub fn moves(&self, session: &Session) -> Vec<Move> {
        use OmenKind as O;
        const TIERS: [Tier; 3] = [Tier::Normal, Tier::Greater, Tier::Perfect];
        // The omens nobody finds any more are still named with the orbs below,
        // and taken out here: one place to change when one comes back.
        let known = |m: &Move| {
            m.omens
                .iter()
                .all(|&o| o.still_drops() && omen_name(o, &self.data).is_some())
        };
        // Half way through a craft: that is finished first, or the item is
        // judged without the modifier it is about to have.
        let half_way = if session.can_reveal() {
            vec![
                Move {
                    what: Use::Reveal,
                    omens: Vec::new(),
                },
                Move {
                    what: Use::Reveal,
                    omens: vec![O::AbyssalEchoes],
                },
            ]
        } else if session.can_reforge() {
            vec![Move {
                what: Use::Bench,
                omens: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        if !half_way.is_empty() {
            return half_way.into_iter().filter(known).collect();
        }
        let mut out = Vec::new();
        let mut orbs = |kind: OrbKind, omens: &[&[OmenKind]]| {
            let tiers = if kind.tiered() {
                &TIERS[..]
            } else {
                &TIERS[..1]
            };
            for &tier in tiers {
                out.push(Move::orb(kind, tier, &[]));
                out.extend(omens.iter().map(|o| Move::orb(kind, tier, o)));
            }
        };
        let annul: [&[OmenKind]; 2] = [&[O::SinistralAnnulment], &[O::DextralAnnulment]];
        match session.item.rarity {
            Rarity::Normal => {
                orbs(OrbKind::Transmutation, &[]);
                orbs(
                    OrbKind::Alchemy,
                    &[&[O::SinistralAlchemy], &[O::DextralAlchemy]],
                );
            }
            Rarity::Magic => {
                orbs(OrbKind::Augmentation, &[]);
                orbs(
                    OrbKind::Regal,
                    &[
                        &[O::SinistralCoronation],
                        &[O::DextralCoronation],
                        &[O::HomogenisingCoronation],
                    ],
                );
                orbs(OrbKind::Annulment, &annul);
                // Starts over: for a Magic item with nothing worth keeping.
                orbs(
                    OrbKind::Alchemy,
                    &[&[O::SinistralAlchemy], &[O::DextralAlchemy]],
                );
            }
            Rarity::Rare => {
                orbs(
                    OrbKind::Exalted,
                    &[
                        &[O::SinistralExaltation],
                        &[O::DextralExaltation],
                        &[O::HomogenisingExaltation],
                        &[O::GreaterExaltation],
                        &[O::GreaterExaltation, O::SinistralExaltation],
                        &[O::GreaterExaltation, O::DextralExaltation],
                    ],
                );
                orbs(
                    OrbKind::Chaos,
                    &[
                        &[O::Whittling],
                        &[O::SinistralErasure],
                        &[O::DextralErasure],
                    ],
                );
                orbs(OrbKind::Annulment, &annul);
            }
            Rarity::Unique => {}
        }
        let mut out: Vec<Move> = out
            .into_iter()
            .filter(|m| match &m.what {
                Use::Orb(o) => session.item.refuses(*o, &self.data).is_none(),
                _ => true,
            })
            .collect();
        for def in &self.data.essences {
            let Some(e) = self.kit.coe.essence(&def.id) else {
                continue;
            };
            if session.essence_mods(e, &self.kit.coe, &self.data).is_err() {
                continue;
            }
            let mut add = |omens: &[OmenKind]| {
                out.push(Move {
                    what: Use::Essence(def.clone()),
                    omens: omens.to_vec(),
                });
            };
            add(&[]);
            if e.removes {
                add(&[O::SinistralCrystallisation]);
                add(&[O::DextralCrystallisation]);
            }
        }
        for def in &self.data.currencies {
            if let Some(bone) = Bone::from_id(&def.id) {
                if session.bone_refuses(bone, &self.kit.coe).is_none() {
                    let mut add = |omens: &[OmenKind]| {
                        out.push(Move {
                            what: Use::Bone(def.clone(), bone),
                            omens: omens.to_vec(),
                        });
                    };
                    add(&[]);
                    add(&[O::SinistralNecromancy]);
                    add(&[O::DextralNecromancy]);
                    add(&[O::AbyssalEchoes]);
                    // The lords' omens do nothing for armour. With the omen
                    // that keeps to suffixes and the one that rolls the
                    // options again: how the dearest modifiers are aimed at.
                    if bone.slot != BoneSlot::Rib {
                        for lord in [O::Sovereign, O::Liege, O::Blackblooded] {
                            add(&[lord]);
                            add(&[lord, O::SinistralNecromancy, O::AbyssalEchoes]);
                            add(&[lord, O::DextralNecromancy, O::AbyssalEchoes]);
                        }
                    }
                }
            } else if let Some(material) = Material::from_id(&def.id)
                && session
                    .material_refuses(material, &self.data, &self.kit.coe, &self.entries)
                    .is_none()
            {
                out.push(Move {
                    what: Use::Reforge(def.clone(), material),
                    omens: Vec::new(),
                });
            }
        }
        // An omen the game's files don't have can't be told about or priced.
        out.retain(known);
        out
    }

    /// Which modifier a reforging material goes on: the one worth least of
    /// those it can mark (an Upgrading one: the one a tier adds most to).
    pub fn to_mark(&self, session: &Session, material: Material) -> Option<usize> {
        let gain = |i: usize| {
            let m = &session.item.mods[i];
            if material.mark == Mark::Upgrade {
                self.worth(m)
            } else {
                -self.worth(m)
            }
        };
        session
            .markable(material, &self.entries)
            .into_iter()
            .max_by(|&a, &b| gain(a).total_cmp(&gain(b)))
    }

    /// Starts `m`, as far as nothing is left to chance: what the session
    /// asks next is for the caller to roll, or to follow every way. `Err`:
    /// it can't be done.
    pub(super) fn begin(&self, s: &mut Session, m: &Move) -> Result<(), String> {
        let (data, coe, pool) = (&self.data, &self.kit.coe, &self.entries[..]);
        s.omens.clone_from(&m.omens);
        match &m.what {
            Use::Orb(orb) => s.use_orb(*orb, data, pool)?,
            Use::Essence(def) => {
                let e = coe.essence(&def.id).ok_or("no such essence")?;
                s.use_essence(def, e, coe, data, pool)?;
            }
            Use::Bone(def, bone) => s.use_bone(def, *bone, data, coe, pool)?,
            Use::Reforge(def, material) => {
                let at = self.to_mark(s, *material).ok_or("nothing to mark")?;
                s.use_material(def, *material, data, coe, pool)?;
                s.mark(at, data, pool)?;
                s.start_reforge(data, pool)?;
            }
            Use::Reveal => {}
            Use::Bench => s.start_reforge(data, pool)?,
        }
        // An omen that didn't apply would stay for the next orb: nobody
        // would have it active.
        s.omens.clear();
        Ok(())
    }

    /// Does `m`, the game's rolls rolled. `Err`: it can't be done.
    pub(super) fn play(&self, s: &mut Session, m: &Move, dice: &mut Dice) -> Result<(), String> {
        self.begin(s, m)?;
        self.roll(s, dice)?;
        if matches!(m.what, Use::Bone(..) | Use::Reveal) && s.can_reveal() {
            self.reveal(s, m.omens.contains(&OmenKind::AbyssalEchoes), dice)?;
        }
        Ok(())
    }

    /// Reveals the Unrevealed modifier as the best of the options. With an
    /// Omen of Abyssal Echoes (`echoes`), poor options are rolled again.
    fn reveal(&self, s: &mut Session, echoes: bool, dice: &mut Dice) -> Result<(), String> {
        let (data, coe, pool) = (&self.data, &self.kit.coe, &self.entries[..]);
        if echoes {
            s.omens = vec![OmenKind::AbyssalEchoes];
        }
        s.start_reveal(data, coe)?;
        s.omens.clear();
        s.roll_reveal(data, dice)?;
        let best = |s: &Session| {
            s.reveal_offers(data)
                .into_iter()
                .map(|o| (self.worth[&o.m.id], o.m))
                .max_by(|a, b| a.0.total_cmp(&b.0))
        };
        let mut pick = best(s);
        if pick.is_some_and(|(worth, _)| worth < GOOD) && s.reveal_rolls_left() > 0 {
            s.roll_reveal(data, dice)?;
            pick = best(s);
        }
        let (_, m) = pick.ok_or("nothing to reveal")?;
        s.reveal(m, data, pool, &wordless(), dice)
    }

    /// Rolls whatever the step in use still asks.
    fn roll(&self, s: &mut Session, dice: &mut Dice) -> Result<(), String> {
        let (data, pool, d) = (&self.data, &self.entries[..], &wordless());
        loop {
            let went = match s.ask() {
                Ask::Orb => return Ok(()),
                Ask::Add | Ask::Choose => {
                    // `roll_add` gives the mod picked; choosing is the same
                    // even draw.
                    s.roll_add(data, pool, d, dice).is_some()
                }
                Ask::Remove | Ask::Fracture => s.roll_mod(data, pool, dice).is_some(),
                Ask::Side => s.roll_side(data, pool, dice).is_some(),
                Ask::Forge => s.roll_forge(data, pool, d, dice).is_some(),
                // Nothing tried here asks for these.
                Ask::Reroll
                | Ask::Chance
                | Ask::Outcome
                | Ask::Enchant
                | Ask::Reveal
                | Ask::Mark => false,
            };
            if !went {
                return Err("nothing could be rolled".into());
            }
        }
    }

    /// What one more plain step adds to the price on average, less its cost:
    /// worked out from the odds, not rolled.
    fn one_more(&self, item: &CraftItem, orb: Orb, price: &impl Fn(f64) -> f64) -> f64 {
        let offers = item.addable(&self.entries, &self.data, orb);
        let have: Vec<f64> = item.mods.iter().map(|m| self.worth(m)).collect();
        let now = price(score_of(have.clone()));
        offers
            .iter()
            .zip(pool::chances(&offers))
            .map(|(e, chance)| {
                let mut with = have.clone();
                with.push(self.worth[&e.m.id]);
                chance / 100.0 * (price(score_of(with)) - now)
            })
            .sum()
    }
}

/// One run of a craft: what the item ended as, and what it took.
#[derive(Debug, Clone)]
pub(super) struct Run {
    /// The item as the first step left it: what the player has in hand when
    /// the advisor is asked again.
    pub after: CraftItem,
    /// Whether more was used on it after that.
    pub went_on: bool,
    /// How many times the first step was done ([`Then::Again`]).
    pub times: usize,
    pub item: CraftItem,
    pub score: f64,
    pub spent: f64,
}

/// A craft, judged.
#[derive(Debug, Clone)]
pub struct Advice {
    pub first: Move,
    pub then: Then,
    /// What the first step uses up, by the game's names, and its cost, in
    /// Exalted Orbs like every sum here.
    pub uses: Vec<String>,
    pub cost: f64,
    /// The average profit over selling the item as it is.
    pub profit: f64,
    /// The share of runs that end worse off than selling it as it is.
    pub losing: f64,
    /// What it takes altogether: on average, and at the very most.
    pub spend: f64,
    pub spend_most: f64,
    /// A bad run (1 in 10 is worse) and a good one (1 in 10 is better).
    pub bad: f64,
    pub good: f64,
    pub(super) runs: Vec<Run>,
}

impl Advice {
    /// How many times the first step is done, on average.
    pub fn times(&self) -> f64 {
        let all: usize = self.runs.iter().map(|r| r.times).sum();
        all as f64 / self.runs.len().max(1) as f64
    }
}

/// The advisor's answer.
#[derive(Debug, Clone)]
pub struct Advised {
    /// What the item sells for as it is.
    pub now: f64,
    /// Crafts, the best average profit first; those that lose on average
    /// too (the window shows a few, to say why not).
    pub crafts: Vec<Advice>,
    /// Currencies nobody had a price for: the steps using them are left out.
    pub unpriced: Vec<String>,
    /// How many crafts cost more than the budget from the first step.
    pub over_budget: usize,
}

impl Advised {
    /// Whether to stop and sell: no craft makes money on average.
    pub fn sell(&self) -> bool {
        self.crafts.first().is_none_or(|a| a.profit <= 0.0)
    }

    /// The item whose real price would settle the most: of what the leading
    /// crafts end in, the scores most of the money comes from and the fewest
    /// prices are known near. `None` once every such score has one.
    pub fn to_price(&self, market: &Market) -> Option<CraftItem> {
        const LEADING: usize = 3;
        // As wide as a check speaks for.
        let width = Market::NEAR;
        let price = market.curve();
        let mut money: HashMap<i64, f64> = HashMap::new();
        // One left with no modifiers says nothing of the curve
        // ([`Market::learn_item`]).
        let runs = || {
            let leading = self.crafts.iter().take(LEADING).flat_map(|a| &a.runs);
            leading.filter(|r| !r.item.mods.is_empty())
        };
        for r in runs() {
            *money.entry((r.score / width) as i64).or_default() += price(r.score).max(0.1);
        }
        let checked = |band: i64| {
            let asked = market.found.iter().map(|(s, _)| s).chain(&market.nobody);
            asked.into_iter().any(|s| (s / width) as i64 == band)
        };
        let all: f64 = money.values().sum();
        let (band, _) = money
            .into_iter()
            // Bands that hardly matter aren't worth a search.
            .filter(|(band, m)| *m >= all * 0.05 && !checked(*band))
            // The band's number breaks ties, so the same item is asked for
            // every time.
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
        // The middle one of the band, for a typical item.
        let mut of_band: Vec<&Run> = runs()
            .filter(|r| (r.score / width) as i64 == band)
            .collect();
        of_band.sort_by(|a, b| a.score.total_cmp(&b.score));
        Some(of_band[of_band.len() / 2].item.clone())
    }
}

/// Writes out the lines of an item the advisor rolled (it rolls without the
/// words), so it can be shown and priced.
pub fn worded(item: &CraftItem, kit: &Kit) -> CraftItem {
    let mut item = item.clone();
    for m in item.mods.iter_mut().filter(|m| m.lines.is_empty()) {
        if let Some(def) = m.id.as_deref().and_then(|id| kit.find(id)) {
            m.lines = orbs::lines_of(def, &m.values, &kit.descriptions);
        }
    }
    item
}

/// Every currency the advisor could use on this base, from any state of the
/// item: what to ask prices of, once.
pub fn currencies(kit: &Kit, session: &Session) -> Vec<String> {
    let mut out: Vec<String> = super::session::orbs()
        .into_iter()
        .filter(|o| {
            !matches!(
                o.kind,
                OrbKind::Divine
                    | OrbKind::Fracturing
                    | OrbKind::Chance
                    | OrbKind::Vaal
                    | OrbKind::Architect
                    | OrbKind::Artificer
            )
        })
        .map(Orb::name)
        .collect();
    let slot = kit.coe.bone_slot(&session.base.id);
    out.extend(
        kit.data
            .omens
            .iter()
            .filter(|o| {
                OmenKind::from_id(&o.id).is_some_and(|k| {
                    k.still_drops()
                        && match k.target() {
                            Target::Orb(orb) => orb != OrbKind::Vaal,
                            Target::Essence => true,
                            // Putrefaction corrupts the item: a last resort
                            // nobody makes money by, as a Vaal Orb.
                            Target::Desecration => k != OmenKind::Putrefaction,
                            Target::Reveal => true,
                        }
                })
            })
            .map(|o| o.name.clone()),
    );
    out.extend(
        kit.data
            .essences
            .iter()
            .filter(|d| {
                kit.coe
                    .essence(&d.id)
                    .is_some_and(|e| !kit.coe.essence_mods(e, &session.base.id).is_empty())
            })
            .map(|d| d.name.clone()),
    );
    out.extend(
        kit.data
            .currencies
            .iter()
            .filter(|d| {
                Bone::from_id(&d.id).is_some_and(|b| Some(b.slot) == slot)
                    || Material::from_id(&d.id).is_some()
            })
            .map(|d| d.name.clone()),
    );
    out
}

/// The session without its history. Every run clones the one it starts from,
/// and every orb keeps the item before it, so a long history is slow.
fn fresh(session: &Session) -> Session {
    let mut s = Session::new(session.item.clone(), session.base.clone());
    s.item.sockets = session.item.sockets.clone();
    s
}

/// Judges every craft of the session's item that never costs more than
/// `budget` Exalted Orbs. `seed`: the same one gives the same answer.
/// `stop` is asked between crafts: `true` gives up (`None`).
pub fn advise(
    bench: &Bench,
    session: &Session,
    costs: &Costs,
    market: &Market,
    budget: f64,
    seed: u64,
    stop: &dyn Fn() -> bool,
) -> Option<Advised> {
    let price = market.curve();
    let now = market.price_of(&session.item, bench.score(&session.item));
    let mut unpriced = Vec::new();
    let mut over_budget = 0;
    let mut plans: Vec<(Move, Then, Vec<String>, f64)> = Vec::new();
    let start = fresh(session);
    if !session.item.corrupted && !session.item.destroyed {
        for m in bench.moves(&start) {
            let uses = m.uses(&bench.data);
            let missing: Vec<&String> = uses.iter().filter(|u| !costs.contains_key(*u)).collect();
            if !missing.is_empty() {
                for u in missing {
                    if !unpriced.contains(u) {
                        unpriced.push(u.clone());
                    }
                }
                continue;
            }
            let cost: f64 = uses.iter().map(|u| costs[u]).sum();
            if cost > budget {
                over_budget += 1;
                continue;
            }
            let thens = match session.item.rarity {
                // From a Rare on, "as long as it pays" covers selling at once.
                Rarity::Rare => vec![Then::Finish { go_on: 0.0 }],
                _ => std::iter::once(Then::Sell)
                    .chain(GO_ON.map(|go_on| Then::Finish { go_on }))
                    .collect(),
            };
            plans.extend(
                thens
                    .into_iter()
                    .map(|t| (m.clone(), t, uses.clone(), cost)),
            );
            // Chaos Orbs to be rid of a bad modifier (Ches, 2026-12-29): one
            // by itself says too little of them, for the first often misses.
            // Only these: they leave the item as full as it was, so the same
            // step can be done again.
            if matches!(&m.what, Use::Orb(o) if o.kind == OrbKind::Chaos) {
                if stop() {
                    return None;
                }
                // Rolls of its own: a stopping point picked on the rolls it
                // is judged by would look better than it is.
                let mut dice = Dice::new(!seed);
                let when = when_to_stop(bench, &start, &m, cost, budget, &price, &mut dice);
                plans.extend(when.map(|w| (m.clone(), Then::Again(w), uses.clone(), cost)));
            }
        }
    }
    let judge = |(first, then, uses, cost): &(Move, Then, Vec<String>, f64), runs: usize| {
        // The same rolls for every craft: they differ by what they do, not
        // by their luck.
        let mut dice = Dice::new(seed);
        let runs: Vec<Run> = (0..runs)
            .filter_map(|_| {
                run(
                    bench, &start, first, *then, *cost, costs, budget, &price, &mut dice,
                )
            })
            .collect();
        advice(first, *then, uses, *cost, runs, now, &price)
    };
    let mut looked = Vec::new();
    for (i, p) in plans.iter().enumerate() {
        if stop() {
            return None;
        }
        if let Some(a) = judge(p, FIRST_LOOK) {
            // By a good run as well as the average: in few runs a jackpot
            // may not have come up yet.
            looked.push((a.profit + a.good.max(0.0) * 0.1, i));
        }
    }
    looked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut crafts: Vec<Advice> = Vec::new();
    for (_, i) in looked.into_iter().take(PROMISING * 2) {
        if stop() {
            return None;
        }
        crafts.extend(judge(&plans[i], CLOSER));
    }
    crafts.sort_by(|a, b| b.profit.total_cmp(&a.profit));
    // One row for each first step: the ways to go on after it are a choice
    // for once it is done, when the advisor is asked again.
    let mut seen: Vec<Move> = Vec::new();
    crafts.retain(|a| {
        let new = !seen.contains(&a.first);
        if new {
            seen.push(a.first.clone());
        }
        new
    });
    crafts.truncate(PROMISING);
    Some(Advised {
        now,
        crafts,
        unpriced,
        over_budget,
    })
}

/// When to stop doing `m` again and again: the [`Stop`] that makes the most
/// on average. `None`: once is all the budget pays for, or no row of them
/// made the item sell for more.
///
/// The orbs are rolled once, in rows as long as the budget allows, and every
/// stopping point is tried on the same rows: what a row comes to under one is
/// read off where it would have ended. Rolling anew for each would take many
/// times as long, and tell them apart by luck.
fn when_to_stop(
    bench: &Bench,
    start: &Session,
    m: &Move,
    cost: f64,
    budget: f64,
    price: &impl Fn(f64) -> f64,
    dice: &mut Dice,
) -> Option<Stop> {
    // (A cost of 0 gives infinity, which is cut to the most there is.)
    let most = ((budget / cost) as usize).min(IN_A_ROW);
    if most < 2 {
        return None;
    }
    let now = bench.score(&start.item);
    let rows: Vec<Vec<f64>> = (0..ROWS)
        .map(|_| {
            let mut s = start.clone();
            let mut row = Vec::with_capacity(most);
            while row.len() < most && bench.play(&mut s, m, dice).is_ok() {
                s = fresh(&s);
                row.push(bench.score(&s.item));
            }
            row
        })
        .filter(|row| !row.is_empty())
        .collect();
    // A price to stop at has to read as more than the item sells for now:
    // "until it sells for about 49", of a ring that does already, tells
    // nobody when to stop.
    let clearly_more = price(now) * CLEARLY_MORE;
    // Scores that came up, evenly spread over how often they did: a score
    // nothing reached can't be told from never stopping.
    let mut better: Vec<f64> = rows
        .iter()
        .flatten()
        .copied()
        .filter(|&s| s > now && price(s) > clearly_more)
        .collect();
    better.sort_by(f64::total_cmp);
    let mut stops: Vec<f64> = (0..STOPS)
        .filter_map(|i| better.get(better.len() * i / STOPS).copied())
        .collect();
    stops.dedup();
    // Giving up once a modifier worth having is gone, or only once more than
    // one good one is. An item that sells for nothing has nothing to lose.
    let belows = [now, now - GOOD]
        .into_iter()
        .filter(|&b| price(b) > 0.0)
        .map(Some)
        .chain([None]);
    let tries = belows.flat_map(|below| stops.iter().map(move |&at| Stop { at, below, most }));
    let makes = |stop: &Stop| -> f64 {
        rows.iter()
            .map(|row| {
                let done = (1..row.len())
                    .find(|&n| !stop.goes_on(row[n - 1], n))
                    .unwrap_or(row.len());
                price(row[done - 1]) - done as f64 * cost
            })
            .sum()
    };
    tries
        .map(|s| (makes(&s), s))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
}

#[allow(clippy::too_many_arguments)]
fn run(
    bench: &Bench,
    start: &Session,
    first: &Move,
    then: Then,
    cost: f64,
    costs: &Costs,
    budget: f64,
    price: &impl Fn(f64) -> f64,
    dice: &mut Dice,
) -> Option<Run> {
    let mut s = start.clone();
    bench.play(&mut s, first, dice).ok()?;
    let after = s.item.clone();
    let mut spent = cost;
    let mut times = 1;
    if let Then::Again(stop) = then {
        // The budget is watched here too: `most` was worked out by dividing,
        // and a sum may round the other way.
        while stop.goes_on(bench.score(&s.item), times) && spent + cost <= budget {
            s = fresh(&s);
            if bench.play(&mut s, first, dice).is_err() {
                break;
            }
            spent += cost;
            times += 1;
        }
    }
    let mut went_on = times > 1;
    let go_on = match then {
        Then::Sell => None,
        Then::Finish { go_on } => Some(go_on),
        Then::Again(_) => Some(0.0),
    };
    if let Some(go_on) = go_on {
        for _ in 0..LONGEST {
            let Some((orb, cost)) = next(bench, &s, go_on, costs, budget - spent, price) else {
                break;
            };
            let step = Move::orb(orb.kind, orb.tier, &[]);
            if bench.play(&mut s, &step, dice).is_err() {
                break;
            }
            spent += cost;
            went_on = true;
        }
    }
    Some(Run {
        after,
        went_on,
        times,
        score: bench.score(&s.item),
        item: s.item,
        spent,
    })
}

/// The next orb of a run that goes on, and its cost; `None` to sell.
fn next(
    bench: &Bench,
    s: &Session,
    go_on: f64,
    costs: &Costs,
    left: f64,
    price: &impl Fn(f64) -> f64,
) -> Option<(Orb, f64)> {
    let affordable = |kind: OrbKind, tier: Tier| {
        let orb = Orb::new(kind, tier);
        let cost = *costs.get(&orb.name())?;
        (cost <= left && s.item.refuses(orb, &bench.data).is_none()).then_some((orb, cost))
    };
    match s.item.rarity {
        Rarity::Magic => {
            // An Augmentation costs next to nothing beside what follows.
            if let Some(aug) = affordable(OrbKind::Augmentation, Tier::Normal) {
                return Some(aug);
            }
            if bench.score(&s.item) < go_on {
                return None;
            }
            affordable(OrbKind::Regal, Tier::Normal)
        }
        Rarity::Rare => [Tier::Normal, Tier::Greater, Tier::Perfect]
            .into_iter()
            .filter_map(|tier| affordable(OrbKind::Exalted, tier))
            .map(|(orb, cost)| (bench.one_more(&s.item, orb, price) - cost, orb, cost))
            .filter(|(gain, ..)| *gain > 0.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, orb, cost)| (orb, cost)),
        Rarity::Normal | Rarity::Unique => None,
    }
}

fn advice(
    first: &Move,
    then: Then,
    uses: &[String],
    cost: f64,
    runs: Vec<Run>,
    now: f64,
    price: &impl Fn(f64) -> f64,
) -> Option<Advice> {
    if runs.is_empty() {
        return None;
    }
    let n = runs.len() as f64;
    let mut profits: Vec<f64> = runs
        .iter()
        .map(|r| price(r.score) - r.spent - now)
        .collect();
    profits.sort_by(f64::total_cmp);
    let at = |share: f64| profits[((profits.len() - 1) as f64 * share).round() as usize];
    Some(Advice {
        first: first.clone(),
        then,
        uses: uses.to_vec(),
        cost,
        profit: profits.iter().sum::<f64>() / n,
        losing: profits.iter().filter(|p| **p < 0.0).count() as f64 / n,
        spend: runs.iter().map(|r| r.spent).sum::<f64>() / n,
        spend_most: runs.iter().map(|r| r.spent).fold(0.0, f64::max),
        bad: at(0.1),
        good: at(0.9),
        runs,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::craft::coe::CoeData;
    use crate::craft::{Affix, BaseDef, ModDef, StatRange, desc};

    /// A mod of a ring: its family names its stat, and its line.
    fn m(id: &str, affix: Affix, level: u32, family: &str) -> ModDef {
        ModDef {
            id: id.into(),
            name: id.into(),
            affix,
            level,
            families: vec![family.into()],
            stats: vec![StatRange {
                id: format!("{family}_stat"),
                min: 10,
                max: 20,
            }],
            enchant: false,
        }
    }

    /// A ring with one good suffix (chaos resistance, worth 6) and plain
    /// ones, by weight.
    pub fn kit(weights: &[(&str, u32)]) -> Kit {
        let mods = vec![
            m("Life1", Affix::Prefix, 1, "Life"),
            m("Mana1", Affix::Prefix, 1, "Mana"),
            m("Thorns1", Affix::Prefix, 1, "Thorns"),
            m("Light1", Affix::Suffix, 1, "Light"),
            m("Regen1", Affix::Suffix, 1, "Regen"),
            m("Chaos1", Affix::Suffix, 1, "Chaos"),
            m("Kill1", Affix::Suffix, 1, "Kill"),
        ];
        let words = [
            ("Life", "to maximum Life"),
            ("Mana", "to maximum Mana"),
            ("Thorns", "Thorns"),
            ("Light", "increased Light Radius"),
            ("Regen", "Life Regeneration"),
            ("Chaos", "to Chaos Resistance"),
            ("Kill", "Life gained on Kill"),
        ];
        let text: String = words
            .iter()
            .map(|(f, w)| format!("description\n\t1 {f}_stat\n\t1\n\t\t# \"{{0:+d}} {w}\"\n"))
            .collect();
        let data = CraftData {
            mods,
            bases: vec![BaseDef {
                id: "Ring1".into(),
                name: "Iron Ring".into(),
                class: "Rings".into(),
                drop_level: 1,
            }],
            descriptions: desc::parse(&text, |_| true),
            ..CraftData::default()
        };
        let mut coe = CoeData::default();
        coe.base_class.insert("Ring1".into(), 1);
        coe.class_mods.insert(
            1,
            weights.iter().map(|(id, w)| ((*id).into(), *w)).collect(),
        );
        Kit::new(data, coe)
    }

    pub fn session(kit: &Kit, rarity: Rarity, mods: &[&str]) -> Session {
        let mut item = CraftItem {
            base: "Iron Ring".into(),
            item_level: 80,
            rarity,
            mods: Vec::new(),
            corrupted: false,
            twice_corrupted: false,
            unique: None,
            destroyed: false,
            enchants: Vec::new(),
            added_sockets: 0,
            sockets: Default::default(),
            unique_lines: Vec::new(),
            allowed: Default::default(),
        };
        for id in mods {
            item.add(kit.find(id).unwrap(), &[], &kit.descriptions);
        }
        Session::new(item, kit.data.bases[0].clone())
    }

    pub fn costs(list: &[(&str, f64)]) -> Costs {
        list.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect()
    }

    pub fn ask(kit: &Kit, s: &Session, costs: &Costs, market: &Market, budget: f64) -> Advised {
        let pool = kit.pool(&s.base);
        let bench = Bench::new(kit, s, &pool);
        advise(&bench, s, costs, market, budget, 7, &|| false).unwrap()
    }

    /// Two items priced: a plain one for 1, one with the good mod for 101.
    pub fn market() -> Market {
        let mut market = Market::default();
        market.learn(6.5, 1.0);
        market.learn(12.5, 101.0);
        market
    }

    #[test]
    fn a_real_price_wins_over_the_curve_and_better_mods_never_cost_less() {
        let typical = Market::default();
        assert_eq!(typical.price(0.0), 0.0);
        assert!(typical.price(20.0) > typical.price(10.0));
        let mut m = typical.clone();
        m.learn(20.0, 900.0);
        let near = m.price(20.0);
        assert!((750.0..1000.0).contains(&near), "{near}");
        // Past what was seen, no fortunes.
        assert_eq!(m.price(23.0), m.price(40.0));
        // Two listings the wrong way round don't turn the curve over.
        m.learn(28.0, 3.0);
        assert!(m.line().1 > 0.0);
    }

    /// One slot free, the good mod 1 time in 4: worth a quarter of what it
    /// adds, less the orb, and a loss the other three times.
    #[test]
    fn an_exalted_orb_is_worth_its_odds_times_what_it_adds() {
        let kit = kit(&[("Life1", 1), ("Kill1", 300), ("Chaos1", 100)]);
        // Prefixes full, and two suffixes: one slot left.
        let mods = ["Life1", "Mana1", "Thorns1", "Light1", "Regen1"];
        let s = session(&kit, Rarity::Rare, &mods);
        let market = market();
        let costs = costs(&[("Exalted Orb", 5.0)]);
        let got = ask(&kit, &s, &costs, &market, 100.0);
        assert_eq!(got.crafts.len(), 1);
        let a = &got.crafts[0];
        let adds = market.price(12.5) - market.price(6.5);
        let exact = adds / 4.0 - 5.0;
        assert!(
            (a.profit - exact).abs() < adds * 0.06,
            "{} {exact}",
            a.profit
        );
        assert!((a.losing - 0.75).abs() < 0.06, "{}", a.losing);
        assert_eq!((a.spend, a.spend_most, a.cost), (5.0, 5.0, 5.0));
        assert!(!got.sell());
        // The orb dearer than what it adds on average: sell.
        let dear = ask(
            &kit,
            &s,
            &self::costs(&[("Exalted Orb", 60.0)]),
            &market,
            100.0,
        );
        assert!(dear.sell() && dear.crafts[0].profit < 0.0);
    }

    /// A full ring with one suffix that could be better, and only prefixes
    /// nobody can lose: the omen keeps the Chaos Orb to the suffixes.
    fn one_bad_suffix() -> (Kit, Session) {
        // Every prefix that rolls is on the ring, so a Chaos Orb that takes
        // one puts the same back; the suffix comes up good 1 time in 5.
        let mut kit = kit(&[("Kill1", 300), ("Light1", 100), ("Chaos1", 100)]);
        kit.data.omens.push(CurrencyDef {
            id: OmenKind::DextralErasure.id().into(),
            name: "Omen of Dextral Erasure".into(),
            text: String::new(),
        });
        let s = session(&kit, Rarity::Rare, &["Life1", "Mana1", "Thorns1", "Regen1"]);
        (kit, s)
    }

    fn chaos_with_omen(got: &Advised) -> &Advice {
        let omen = [OmenKind::DextralErasure];
        got.crafts.iter().find(|a| a.first.omens == omen).unwrap()
    }

    /// Ches (2026-12-29): one Chaos Orb often misses the bad modifier or
    /// brings another, and that told him nothing of using several.
    #[test]
    fn chaos_orbs_go_on_until_the_bad_modifier_is_a_good_one() {
        let (kit, s) = one_bad_suffix();
        let costs = costs(&[("Chaos Orb", 3.0), ("Omen of Dextral Erasure", 1.0)]);
        let market = market();
        let got = ask(&kit, &s, &costs, &market, 100.0);
        let a = chaos_with_omen(&got);
        let Then::Again(stop) = a.then else {
            panic!("one orb only: {:?}", a.then);
        };
        assert_eq!(stop.most, 25);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let mods = ["Life1", "Mana1", "Thorns1", "Chaos1"];
        let good = bench.score(&session(&kit, Rarity::Rare, &mods).item);
        assert_eq!(stop.at, good, "the good suffix ends it");
        // Every run ended with it, or used all the budget pays for.
        assert!(a.runs.iter().all(|r| r.score >= stop.at || r.times == 25));
        assert!(a.runs.iter().all(|r| r.spent <= 100.0));
        // What it makes: the good suffix, less the orbs it takes. The suffix
        // it has can't come up again while it is there, but the other one
        // can: the odds are the same each time but the first.
        let each = a.spend / a.times();
        assert!((each - 4.0).abs() < 1e-9, "{each}");
        assert!((3.0..6.5).contains(&a.times()), "{}", a.times());
        let adds = market.price(good) - got.now;
        assert!((a.profit - (adds - a.spend)).abs() < adds * 0.03);
    }

    /// Dear orbs, or a budget for one: no row of them is advised.
    #[test]
    fn a_row_of_chaos_orbs_stays_within_the_budget() {
        let (kit, s) = one_bad_suffix();
        let costs = costs(&[("Chaos Orb", 3.0), ("Omen of Dextral Erasure", 1.0)]);
        let once = ask(&kit, &s, &costs, &market(), 7.9);
        assert!(!matches!(chaos_with_omen(&once).then, Then::Again(_)));
        assert!(once.crafts.iter().all(|a| a.spend_most <= 7.9));
        let thrice = ask(&kit, &s, &costs, &market(), 12.0);
        let a = chaos_with_omen(&thrice);
        assert!(matches!(a.then, Then::Again(Stop { most: 3, .. })));
        assert_eq!(a.spend_most, 12.0);
    }

    /// The good modifier can be the one a Chaos Orb takes. Once it is gone
    /// the item isn't worth more orbs, and the row ends there.
    #[test]
    fn a_row_ends_when_the_good_modifier_is_lost() {
        let kit = kit(&[("Kill1", 900), ("Light1", 900), ("Life1", 100)]);
        let s = session(&kit, Rarity::Rare, &["Chaos1", "Kill1"]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let now = bench.score(&s.item);
        // Life would make it better still; the good suffix never comes back.
        let best = bench.score(&session(&kit, Rarity::Rare, &["Chaos1", "Life1"]).item);
        assert!(best > now, "{best} {now}");
        let price = |score: f64| match score {
            s if s >= best => 400.0,
            s if s >= now => 100.0,
            _ => 0.0,
        };
        let m = Move::orb(OrbKind::Chaos, Tier::Normal, &[]);
        let got = when_to_stop(&bench, &s, &m, 5.0, 100.0, &price, &mut Dice::new(3)).unwrap();
        assert_eq!((got.at, got.below), (best, Some(now)));
        assert!(!got.goes_on(now - 1.0, 1), "lost");
        assert!(got.goes_on(now, 1) && !got.goes_on(now, 20) && !got.goes_on(best, 1));
    }

    /// Seen on a ring (2026-12-29): "sells now for about 49", and "do it
    /// again until it sells for about 49".
    #[test]
    fn a_price_to_stop_at_is_clearly_more_than_now() {
        let (kit, s) = one_bad_suffix();
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let now = bench.score(&s.item);
        let m = Move::orb(OrbKind::Chaos, Tier::Normal, &[]);
        let stop = |better: f64| {
            let price = |score: f64| if score > now { better } else { 49.0 };
            when_to_stop(&bench, &s, &m, 0.01, 100.0, &price, &mut Dice::new(3))
        };
        assert_eq!(stop(49.4), None);
        assert!(stop(60.0).is_some());
    }

    #[test]
    fn nothing_ever_spends_more_than_the_budget() {
        let kit = kit(&[
            ("Life1", 100),
            ("Mana1", 100),
            ("Thorns1", 100),
            ("Light1", 100),
            ("Regen1", 100),
            ("Chaos1", 100),
        ]);
        let s = session(&kit, Rarity::Magic, &["Chaos1"]);
        let costs = costs(&[
            ("Orb of Augmentation", 1.0),
            ("Regal Orb", 3.0),
            ("Exalted Orb", 4.0),
            ("Orb of Annulment", 50.0),
        ]);
        let got = ask(&kit, &s, &costs, &market(), 10.0);
        assert!(!got.crafts.is_empty());
        assert!(got.crafts.iter().all(|a| a.spend_most <= 10.0));
        // The Orb of Annulment costs more by itself; Greater orbs, whose
        // level the game's files here don't give, aren't offered at all.
        assert_eq!(got.over_budget, 1);
        assert_eq!(got.unpriced, ["Orb of Alchemy"]);
        // A corrupted item takes nothing.
        let mut done = s.clone();
        done.item.corrupted = true;
        assert!(ask(&kit, &done, &costs, &market(), 10.0).sell());
    }

    #[test]
    fn it_asks_for_prices_where_the_money_is_until_it_knows_them() {
        let kit = kit(&[("Life1", 1), ("Kill1", 300), ("Chaos1", 100)]);
        let mods = ["Life1", "Mana1", "Thorns1", "Light1", "Regen1"];
        let s = session(&kit, Rarity::Rare, &mods);
        let costs = costs(&[("Exalted Orb", 1.0)]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let mut market = Market::default();
        let mut asked = Vec::new();
        while let Some(item) = ask(&kit, &s, &costs, &market, 100.0).to_price(&market) {
            // Written out, to be priced: the rolls were made without words.
            let item = worded(&item, &kit);
            assert!(item.mods.iter().all(|m| !m.lines.is_empty()));
            asked.push(bench.score(&item));
            market.learn(bench.score(&item), 50.0);
            assert!(asked.len() < 5, "{asked:?}");
        }
        // The good item first: most of the money is in it.
        assert_eq!(asked[0], 12.5);
    }

    #[test]
    fn asked_to_stop_it_stops() {
        let kit = kit(&[("Life1", 1), ("Chaos1", 100)]);
        let s = session(&kit, Rarity::Rare, &["Life1"]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let costs = costs(&[("Exalted Orb", 1.0)]);
        let got = advise(&bench, &s, &costs, &market(), 9.0, 1, &|| true);
        assert!(got.is_none());
    }

    /// A ring's pool as full as the game's: 26 modifiers of 8 tiers, every
    /// orb tier and omen.
    pub fn full() -> Kit {
        let mut kit = kit(&[]);
        let mut list = Vec::new();
        for f in 0..26 {
            for t in 0..8u32 {
                let a = if f < 12 { Affix::Prefix } else { Affix::Suffix };
                let id = format!("F{f}T{t}");
                kit.data
                    .mods
                    .push(m(&id, a, 1 + t * 11, &format!("Fam{f}")));
                list.push((id, 1000 / (t + 1)));
            }
        }
        for t in [
            "Exalted Orb",
            "Regal Orb",
            "Chaos Orb",
            "Orb of Transmutation",
            "Orb of Augmentation",
        ] {
            kit.data.orb_levels.push((format!("Greater {t}"), 35));
            kit.data.orb_levels.push((format!("Perfect {t}"), 50));
        }
        for o in OmenKind::ALL {
            kit.data.omens.push(CurrencyDef {
                id: o.id().into(),
                name: format!("{o:?}"),
                text: String::new(),
            });
        }
        kit.coe.class_mods.insert(1, list);
        Kit::new(kit.data, kit.coe)
    }

    /// The game's files still have them, poe.ninja doesn't: a Rare item's
    /// advice said a currency had no price for an omen gone since 0.4.0.
    #[test]
    fn omens_that_no_longer_drop_are_neither_tried_nor_priced() {
        let mut kit = full();
        kit.data.omens = OmenKind::ALL
            .iter()
            .map(|o| CurrencyDef {
                id: o.id().into(),
                name: format!("{o:?}"),
                text: String::new(),
            })
            .collect();
        // Named here, not asked of `still_drops`: a list that lost one would
        // agree with itself.
        let gone = |name: &String| {
            [
                "SinistralAlchemy",
                "DextralAlchemy",
                "SinistralCoronation",
                "DextralCoronation",
                "HomogenisingCoronation",
                "HomogenisingExaltation",
                "GreaterAnnulment",
            ]
            .contains(&name.as_str())
        };
        for (rarity, mods) in [
            (Rarity::Normal, &[][..]),
            (Rarity::Magic, &["F1T7"]),
            (Rarity::Rare, &["F1T7", "F13T7"]),
        ] {
            let s = session(&kit, rarity, mods);
            let asked = currencies(&kit, &s);
            assert!(asked.iter().any(|n| n == "GreaterExaltation"));
            assert!(!asked.iter().any(gone), "{asked:?}");
            // Whatever is tried had its price asked for, so with those prices
            // the note has nothing to say.
            let tried: Vec<String> = Bench::new(&kit, &s, &kit.pool(&s.base))
                .moves(&s)
                .iter()
                .flat_map(|m| m.uses(&kit.data))
                .collect();
            assert!(!tried.is_empty());
            assert!(tried.iter().all(|n| asked.contains(n)), "{tried:?}");
        }
    }

    #[test]
    #[ignore = "a measurement: how long an answer takes on a full pool"]
    fn how_long_an_answer_takes() {
        let kit = full();
        for (rarity, mods) in [
            (Rarity::Normal, &[][..]),
            (Rarity::Magic, &["F1T7"]),
            (Rarity::Rare, &["F1T7", "F13T7"]),
        ] {
            let s = session(&kit, rarity, mods);
            let costs: Costs = currencies(&kit, &s).into_iter().map(|n| (n, 1.0)).collect();
            let at = std::time::Instant::now();
            let got = ask(&kit, &s, &costs, &market(), 300.0);
            println!(
                "{rarity:?}: {} crafts, {:?}, best {:?} {}",
                got.crafts.len(),
                at.elapsed(),
                got.crafts[0].uses,
                got.crafts[0].profit
            );
        }
    }
}
