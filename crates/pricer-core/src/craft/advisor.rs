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
//! the most ([`Advised::to_price`]). Before any it goes by a typical curve,
//! and [`Market::checks`] lets the window say so.
//!
//! A score alone says too little, though: two rings of one score can sell for
//! 4 and for 131 divines, by one modifier. So what is priced is a [`Look`],
//! the score with the mods behind it. The item in hand goes by its own price
//! and nothing else's ([`Market::price_of`]), and a dear item says nothing
//! for one without the mods that make it dear ([`Curve`]).
//!
//! And a craft is advised only when it pays by prices that were really found
//! ([`Proven`]): the estimates say what to search for, never what to spend.
//!
//! What it can't know, and the window says: the game's real odds (Craft of
//! Exile's estimates, as everywhere in the simulator), and what a buyer pays
//! for two mods that suit each other. Vaal Orbs, Divine Orbs, Fracturing Orbs
//! and Orbs of Chance aren't tried: their worth lies in what the score can't
//! see (sockets, rolls, a base to craft on, a unique).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::ModDef;
use super::abyss::Bone;
use super::desc::Descriptions;
use super::forge::{Mark, Material};
use super::kit::{Kit, Pool};
use super::listings::{self, Listed, Model};
use super::omens::{OmenKind, Target};
use super::orbs::{self, CraftItem, Orb, OrbKind, Rarity, Tier};
use super::paid_for::{self, PaidFor};
use super::pool::{self, Entry, ItemMod};
use super::priced::Hits;
use super::session::{Ask, Dice, Session, omen_name};
use super::{Affix, CraftData, CurrencyDef};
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

/// A mod worth having, as a price sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Good {
    /// What it is: the same for every tier of it. A hash, as the names would
    /// be copied for every roll.
    pub(super) kind: u64,
    /// The mod itself, its tier with it.
    id: u64,
    pub(super) worth: f64,
}

/// What an item's price is told by: its score, and the mods behind it.
///
/// The score is the best mods' ratings added up or, for a kind of item whose
/// prices were learned ([`PaidFor`]), what those say of every mod it has.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    pub score: f64,
    /// Every mod worth having, the best first. The first [`COUNTED`] make the
    /// score. None at all for a score by itself ([`Market::learn`]).
    good: Vec<Good>,
}

impl Look {
    fn of(mut good: Vec<Good>) -> Look {
        good.retain(|g| g.worth >= quick::FLOOR);
        good.sort_by(|a, b| b.worth.total_cmp(&a.worth));
        Look {
            score: good.iter().take(COUNTED).map(|g| g.worth).sum(),
            good,
        }
    }

    /// Every mod worth having.
    pub(super) fn good(&self) -> &[Good] {
        &self.good
    }

    /// The mods its price hangs on.
    fn counted(&self) -> &[Good] {
        &self.good[..self.good.len().min(COUNTED)]
    }

    /// How much of what this item sells for `other` hasn't got: the worth of
    /// the counted mods it lacks, or has at a lower tier.
    pub(super) fn missing_in(&self, other: &Look) -> f64 {
        let has = |kind: u64| other.good.iter().find(|g| g.kind == kind);
        self.counted()
            .iter()
            .map(|g| (g.worth - has(g.kind).map_or(0.0, |o| o.worth)).max(0.0))
            .sum()
    }

    /// This item, were it scored `score`: for a price told by a score alone
    /// ([`Stop`]), among items much like this one.
    pub(super) fn at(&self, score: f64) -> Look {
        Look {
            score,
            good: self.good.clone(),
        }
    }

    /// The same item to a buyer: the same good mods at the same tiers.
    fn same(&self, other: &Look) -> bool {
        self.good.len() == other.good.len()
            && self
                .good
                .iter()
                .all(|g| other.good.iter().any(|o| o.id == g.id))
    }
}

/// What items sell for, in Exalted Orbs: the real prices found so far, and a
/// curve through them ([`Curve`]) for all the others.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Market {
    /// Each item priced, and its price.
    found: Vec<(Look, f64)>,
    /// Those the trade site had no answer for: not asked about again.
    nobody: Vec<Look>,
    /// What an item with no modifiers sells for as it is, apart from the
    /// curve: that is the price of a base to craft on (its item level, its
    /// sockets), not of an item with modifiers nobody wants. On the curve it
    /// lifted every poor result to the base's own price, and a poor result's
    /// price pulled the base's down to half (Ches's Hexed Blade, 2026-12-29).
    /// `None` inside: nobody sells one.
    plain: Vec<(Plain, Option<f64>)>,
    /// Items on sale and their prices, from every search of late
    /// ([`Self::learn_listings`]).
    listed: Vec<(Look, f64)>,
    /// Set for a dear item ([`Self::guarded`]): what it really sells for.
    guard: Option<f64>,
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

    /// Learns what `item`, which looks like `look`, sells for; `None`: nobody
    /// sells one like it.
    pub fn learn_item(&mut self, item: &CraftItem, look: Look, price: Option<f64>) {
        match (Plain::of(item), price) {
            (Some(plain), _) => self.plain.push((plain, price)),
            (None, Some(price)) => self.learn_look(look, price),
            (None, None) => self.nobody.push(look),
        }
    }

    /// The real price found for `item` itself. `None`: it wasn't searched for;
    /// `None` inside: nobody sells one like it.
    ///
    /// Only for the same good mods. Until 2026-12-29 another item of about the
    /// same score would do: an alloy took the minions' critical damage off
    /// Ches's ring and put attack speed there, a shade more by the score. The
    /// ring was never priced again, and "sells now for about 131 divine" stood
    /// beside a price check that said 4.
    pub fn own_price(&self, item: &CraftItem, look: &Look) -> Option<Option<f64>> {
        // The newest, should one be asked for twice.
        if let Some(plain) = Plain::of(item) {
            return Some(self.plain.iter().rev().find(|(p, _)| *p == plain)?.1);
        }
        let found = self.found.iter().rev().find(|(l, _)| l.same(look));
        found
            .map(|(_, price)| Some(*price))
            .or_else(|| self.nobody.iter().any(|l| l.same(look)).then_some(None))
    }

    /// What `item` sells for as it is: the real price of one like it, else by
    /// the curve.
    pub fn price_of(&self, item: &CraftItem, look: &Look) -> f64 {
        match self.own_price(item, look).flatten() {
            Some(price) if price < Self::SELLS => 0.0,
            Some(price) => price,
            None => self.curve().of(look),
        }
    }

    /// These prices, for work on `item`: one that sells for more than its
    /// owner means to spend on it, `budget`, is worked on only for prices that
    /// are real.
    ///
    /// All that is known of such an item is mostly its own price, and the
    /// curve past it is a guess. A few Exalted Orbs may be spent on a guess;
    /// but a craft puts the item itself at stake, and here that is more than
    /// the player said they would risk. With Ches's ring (131 divines,
    /// 2026-12-29) and nothing else priced, the guess promised 89 divines more
    /// from one more modifier. So a result sells for more than the item only
    /// when something it has all the good modifiers of really did.
    pub fn guarded(&self, item: &CraftItem, look: &Look, budget: f64) -> Market {
        let own = self.own_price(item, look).flatten();
        Market {
            guard: own.filter(|price| *price > budget),
            ..self.clone()
        }
    }

    fn learn_look(&mut self, look: Look, price: f64) {
        // One that sold for nothing teaches too: it counts as half an
        // Exalted Orb.
        if look.score.is_finite() && price.is_finite() {
            self.found.push((look, price.max(0.5)));
        }
    }

    /// Learns from items seen on sale, of the same kind as the one `bench` is
    /// for and `look` is the look of: those most like it. How many it learned
    /// from.
    pub fn learn_listings(&mut self, listed: &[Listed], bench: &Bench, look: &Look) -> usize {
        let mut looks: Vec<(Look, f64)> = listed
            .iter()
            .filter(|l| l.category == bench.category && l.exalted > 0.0)
            .filter_map(|l| {
                let item = listings::item(l, bench.kit)?;
                Some((bench.look(&item), l.exalted.max(0.5)))
            })
            .collect();
        looks.sort_by(|(a, _), (b, _)| {
            listings::apart(a, look).total_cmp(&listings::apart(b, look))
        });
        looks.truncate(listings::MOST);
        self.listed = looks;
        self.listed.len()
    }

    /// Whether its prices rest on listings too.
    pub fn has_listings(&self) -> bool {
        !self.listed.is_empty()
    }

    /// Learns that items of this score sell for `price`, whatever their mods.
    pub fn learn(&mut self, score: f64, price: f64) {
        let good = Vec::new();
        self.learn_look(Look { score, good }, price);
    }

    /// Whether a search of its own would say little new of an item: one of
    /// about its score, with nearly the same good mods, was searched for.
    fn covers(&self, look: &Look) -> bool {
        let found = self.found.iter().map(|(l, _)| l);
        found.chain(&self.nobody).any(|l| {
            (l.score - look.score).abs() < Self::NEAR
                && (l.good.is_empty() || l.missing_in(look).max(look.missing_in(l)) < Self::NEAR)
        })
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
    /// logarithms, pulled to the typical curve while there are few. `says`: how
    /// much each price counts.
    fn line_by(&self, says: impl Fn(&Look) -> f64) -> (f64, f64) {
        let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (
            Self::TRUST_START,
            0.0,
            Self::TRUST_START * Self::START,
            Self::TRUST_SLOPE,
            Self::TRUST_SLOPE * Self::SLOPE,
        );
        for (look, price) in &self.found {
            let (w, x, y) = (says(look), look.score, price.ln());
            n += w;
            sx += w * x;
            sy += w * y;
            sxx += w * x * x;
            sxy += w * x * y;
        }
        // The trust in the slope is always there, so this never divides by 0.
        let slope = (n * sxy - sx * sy) / (n * sxx - sx * sx);
        // Better mods never make an item cheaper, whatever two odd listings
        // say.
        let slope = slope.max(0.03);
        ((sy - slope * sx) / n, slope)
    }

    /// The line every price counts the same for.
    fn line(&self) -> (f64, f64) {
        self.line_by(|_| 1.0)
    }

    /// The logarithm of a price by the curve before any check.
    fn typical(score: f64) -> f64 {
        Self::START + Self::SLOPE * score
    }

    /// The score whose typical price has this logarithm: what was learned of a
    /// kind of item ([`PaidFor`]) told in the score's own measure, so that all
    /// that goes by scores goes by it.
    fn score_for(price: f64) -> f64 {
        (price - Self::START) / Self::SLOPE
    }

    /// The curve, its line worked out once for many items.
    pub fn curve(&self) -> Curve<'_> {
        let furthest = |known: &[(Look, f64)]| {
            known
                .iter()
                .map(|(l, _)| l.score)
                .reduce(f64::max)
                .map_or(f64::INFINITY, |s| s + Self::BEYOND)
        };
        let by_listings = (!self.listed.is_empty())
            .then(|| {
                let far = furthest(&self.listed);
                let far = if self.found.is_empty() {
                    far
                } else {
                    far.max(furthest(&self.found))
                };
                let off = |known: &[(Look, f64)]| -> Vec<(Look, f64)> {
                    let off = |l: &Look, p: f64| p.ln() - Self::typical(l.score.min(far));
                    known.iter().map(|(l, p)| (l.clone(), off(l, *p))).collect()
                };
                let model = Model::learn(&off(&self.found), &off(&self.listed))?;
                Some(ByListings {
                    model,
                    furthest: far,
                    known: RefCell::default(),
                })
            })
            .flatten();
        Curve {
            by_listings,
            market: self,
            line: self.line(),
            furthest: self
                .found
                .iter()
                .map(|(l, _)| l.score)
                .reduce(f64::max)
                .map_or(f64::INFINITY, |s| s + Self::BEYOND),
        }
    }

    /// What an item of `score` sells for, whatever its mods.
    pub fn price(&self, score: f64) -> f64 {
        self.curve().of(&Look {
            score,
            good: Vec::new(),
        })
    }
}

/// What the runs are priced by: [`Curve`], or in tests a plain function of the
/// score.
pub(super) trait Prices {
    fn of(&self, look: &Look) -> f64;
}

impl<F: Fn(f64) -> f64> Prices for F {
    fn of(&self, look: &Look) -> f64 {
        self(look.score)
    }
}

/// The curve through a [`Market`]'s prices.
///
/// An item goes by the lower of two: the curve through all the prices, and the
/// one where a price hardly counts for an item without the mods that were paid
/// for. The first alone sold every ring without the minions' critical damage
/// at the price of those with it. The second alone would let an item that lost
/// a good mod go by the typical curve, above what the item sold for with it.
/// The app advises spending money by this, so the doubt goes to the low side.
///
/// With listings to go by ([`Market::learn_listings`]), they say it instead:
/// they know what each modifier adds, which a line through a few sums can't.
pub struct Curve<'a> {
    by_listings: Option<ByListings>,
    market: &'a Market,
    line: (f64, f64),
    furthest: f64,
}

/// What the listings of late make of prices.
struct ByListings {
    model: Model,
    /// The best score it is believed to, as [`Curve::furthest`].
    furthest: f64,
    /// The looks asked about so far: a craft played out hundreds of times ends
    /// in the same few items over and over, and each means going through every
    /// listing. By the mods that tell its price.
    known: RefCell<HashMap<Vec<u64>, f64>>,
}

impl ByListings {
    fn of(&self, look: &Look) -> f64 {
        // The score goes with it: one can be asked about apart from the mods
        // ([`Look::at`]).
        let mut key = vec![look.score.to_bits()];
        key.extend(look.good.iter().map(|g| g.id));
        if let Some(price) = self.known.borrow().get(&key) {
            return *price;
        }
        let typical = Market::typical(look.score.min(self.furthest));
        let price = (typical + self.model.off(look)).exp();
        self.known.borrow_mut().insert(key, price);
        price
    }
}

impl Curve<'_> {
    /// What an item that looks like `look` sells for.
    pub fn of(&self, look: &Look) -> f64 {
        // How much each price says of this item: next to nothing once what it
        // was paid for and the item lacks is a good mod.
        let says = |found: &Look| (-(found.missing_in(look) / Market::NEAR).powi(2)).exp();
        let lacks = |(l, _): &(Look, f64)| l.missing_in(look) > 0.0;
        let price = if let Some(listings) = &self.by_listings {
            // One that was searched for itself sells for just that: a craft
            // that leaves the item as good as it was must not look like a
            // loss for the other sellers' sake.
            let found = || self.market.found.iter().rev();
            match found().find(|(l, _)| l.same(look)) {
                Some((_, price)) => *price,
                None => {
                    // Nor one that has all of an item's good modifiers and
                    // another: the further from what was searched for, the
                    // more the listings pull towards the usual price, which
                    // for a dear item is a fall. And the other way round, one
                    // that lost some of them never gains by it.
                    let most = found()
                        .filter(|(l, _)| look.missing_in(l) <= 0.0)
                        .map(|(_, p)| *p)
                        .fold(f64::INFINITY, f64::min);
                    let least = found()
                        .filter(|(l, _)| l.missing_in(look) <= 0.0)
                        .map(|(_, p)| *p)
                        .fold(0.0, f64::max);
                    listings.of(look).min(most).max(least)
                }
            }
        } else if self.market.found.iter().any(lacks) {
            let all = self.by(look.score, self.line, |_| 1.0);
            all.min(self.by(look.score, self.market.line_by(says), says))
        } else {
            self.by(look.score, self.line, |_| 1.0)
        };
        let price = match self.market.guard {
            Some(now) if price > now => {
                let shown = self.market.found.iter().filter(|x| !lacks(x));
                price.min(shown.map(|(_, p)| *p).fold(now, f64::max))
            }
            _ => price,
        };
        if price < Market::SELLS { 0.0 } else { price }
    }

    fn by(&self, score: f64, (start, slope): (f64, f64), says: impl Fn(&Look) -> f64) -> f64 {
        let score = score.min(self.furthest);
        let line = |s: f64| start + slope * s;
        // How far off the line the checks near this score were. The 0.1 is the
        // line's own say: at a score that was checked, the real price should
        // all but win.
        let (mut off, mut weight) = (0.0, 0.1);
        for (look, price) in &self.market.found {
            let near = (-((look.score - score) / Market::NEAR).powi(2)).exp();
            let w = near * says(look);
            off += w * (price.ln() - line(look.score));
            weight += w;
        }
        (line(score) + off / weight).exp()
    }
}

/// How far a modifier's rating falls from one tier to the next, at most, and a
/// hair more for the sums' rounding.
pub(super) const A_TIER: f64 = 0.7;

/// What an item sells for at the least, as far as anything really found on the
/// trade site says so.
///
/// Every price but a search's own is an estimate, off by five times on average
/// ([`listings`]), and a craft is picked because its estimate is high: the ones
/// at the top are the likeliest to be mistakes. Ches's amulet (2026-12-29) was
/// to make 38 divines on average, nearly all of it from a result estimated at
/// 153 that sellers ask 15 to 45 for. So the estimates pick what to search for
/// ([`Advised::to_price`]), and a craft is advised only once it pays by this.
///
/// An item goes by the dearest thing searched for that it has everything of.
/// The shares are measured on the 877 real listings the app kept
/// (`how_low_the_low_end_has_to_be`): 4 in 5 items sell for more.
pub(super) struct Proven<'a> {
    curve: &'a Curve<'a>,
    /// The item the craft is done to, and what it sells for. `None` for one
    /// whose price is a base's to craft on: that price is gone with the first
    /// orb.
    own: Option<(&'a Look, f64)>,
    now: f64,
}

impl<'a> Proven<'a> {
    /// Of what a search found, what an item with everything searched for is
    /// sure to bring.
    const HAS_ALL: f64 = crate::estimate::SURE_SHARE;
    /// The same when it has one modifier a tier lower. With more missing than
    /// that a search says nothing: 1 in 5 sold for a tenth.
    const A_TIER_LESS: f64 = 0.45;
    /// Of an estimate. It is never counted above what the item sells for now:
    /// a guess can make a craft look worse, not better.
    const GUESSED: f64 = 0.2;

    pub(super) fn new(
        curve: &'a Curve<'a>,
        item: &CraftItem,
        look: &'a Look,
        now: f64,
    ) -> Proven<'a> {
        // A Rare item with a poor modifier more is as good as it was. A Magic
        // one is bought to be made into something: as a Rare it is another
        // thing.
        let own = (item.rarity == Rarity::Rare && !item.mods.is_empty()).then_some((look, now));
        Proven { curve, own, now }
    }

    /// What an item that looks like `look` is sure to bring once `found` was
    /// found to sell for `price`. `None`: that says nothing of it.
    fn by(found: &Look, price: f64, look: &Look) -> Option<f64> {
        let lacks = if found.good.is_empty() {
            // A price told by a score alone ([`Market::learn`]).
            found.score - look.score
        } else {
            found.missing_in(look)
        };
        match lacks {
            x if x <= 0.0 => Some(price * Self::HAS_ALL),
            x if x <= A_TIER => Some(price * Self::A_TIER_LESS),
            _ => None,
        }
    }

    /// Whether a search says what it sells for, not an estimate.
    pub(super) fn sure(&self, look: &Look) -> bool {
        self.found(look).is_some()
    }

    fn found(&self, look: &Look) -> Option<f64> {
        let found = &self.curve.market.found;
        found
            .iter()
            .filter_map(|(l, price)| Self::by(l, *price, look))
            // As it is it sells for just what it does now: nothing off, or a
            // craft that leaves it alone would look like a loss.
            .chain(
                self.own
                    .filter(|(own, _)| own.missing_in(look) <= 0.0)
                    .map(|(_, now)| now),
            )
            .reduce(f64::max)
    }

    pub(super) fn of(&self, look: &Look) -> f64 {
        let guess = self.curve.of(look);
        let low = (guess * Self::GUESSED).min(self.now);
        // Never above the estimate, so the two make a range.
        self.found(look).map_or(low, |f| f.max(low)).min(guess)
    }
}

impl Prices for Curve<'_> {
    fn of(&self, look: &Look) -> f64 {
        Curve::of(self, look)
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
    /// The item's own mods that no currency gives this base (a Genesis Tree
    /// ring's minion mods), told by name: looked up once, since most items a
    /// craft makes still have them.
    named: HashMap<(Affix, String), Option<Named<'a>>>,
    category: String,
    /// What this kind of item is paid for, where it was learned, and what each
    /// mod that can come up adds by it (worked out once: every roll asks).
    paid: Option<&'static PaidFor>,
    adds: HashMap<String, f64>,
    /// The mods that change a weapon's own damage, where that is paid for.
    hitting: HashMap<String, &'a ModDef>,
}

/// A mod told by its name, where the simulator didn't recognise the roll.
#[derive(Clone, Copy)]
struct Named<'a> {
    m: &'a ModDef,
    worth: f64,
}

/// Mods are written out only for the items shown and priced: worked out for
/// every roll, their words would take most of the time.
pub(super) fn wordless() -> Descriptions {
    Descriptions::new(Vec::new())
}

/// How many of an item's mods its price hangs on (the price check's own
/// number).
const COUNTED: usize = quick::LIMIT;

/// A mod as a price sees it.
fn good(affix: Affix, families: &[String], id: &str, worth: f64) -> Good {
    let hash = |x: &dyn Fn(&mut DefaultHasher)| {
        let mut h = DefaultHasher::new();
        x(&mut h);
        h.finish()
    };
    Good {
        // A mod the game's files don't have has no families: it is one of its
        // own kind.
        kind: hash(&|h| match families {
            [] => id.hash(h),
            _ => (affix == Affix::Prefix, families).hash(h),
        }),
        id: hash(&|h| id.hash(h)),
        worth,
    }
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
        let paid = PaidFor::of(&category).filter(|p| p.fits(&entries));
        let mut bench = Bench {
            named: HashMap::new(),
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
            paid,
            adds: HashMap::new(),
            hitting: HashMap::new(),
            category,
        };
        if session.item.weapon.is_some() {
            let own = kit.data.mods.iter().filter(|m| ids.contains(m.id.as_str()));
            bench.hitting = own
                .filter(|m| Hits::of_rolls(m.stats.iter().map(|s| (s.id.as_str(), s.max))).any())
                .map(|m| (m.id.clone(), m))
                .collect();
        }
        if let Some(paid) = bench.paid {
            let adds = |m: &ModDef| {
                let kind = paid_for::kind(m.affix, &m.families);
                (m.id.clone(), paid.adds(&kind, bench.worth[&m.id]))
            };
            bench.adds = bench.data.mods.iter().map(adds).collect();
        }
        for m in session.item.mods.iter().filter(|m| m.id.is_none()) {
            let found = bench.find_named(m);
            bench.named.insert((m.affix, m.name.clone()), found);
        }
        bench
    }

    /// The game's mod of this name that says the same but for its numbers.
    ///
    /// Two kinds of mod on real items aren't in a base's pool, or not with
    /// their numbers: those only the Genesis Tree gives (every minion mod on a
    /// ring) and those a catalyst's quality has raised past their range. Until
    /// 2026-12-30 each was taken for a kind of its own by its whole line, so
    /// "Minions deal 28%" and "Minions deal 29%" had nothing to do with each
    /// other, and forty listings with minion mods taught nothing about a
    /// forty-first. The simulator itself still leaves them alone: it can't roll
    /// them, and a name alone may be an older patch's mod. For a price, what
    /// kind it is and how good its tier are all that counts.
    fn find_named(&self, m: &ItemMod) -> Option<Named<'a>> {
        if m.name.is_empty() || m.veil.is_some() || m.forge.is_some() {
            return None;
        }
        let kit = self.kit;
        let words = |lines: &[String]| {
            let mut all: Vec<String> = lines.iter().map(|l| quick::mod_wording(&[l])).collect();
            all.sort();
            all
        };
        let wanted = words(&m.lines);
        let says = |d: &ModDef| {
            let lowest: Vec<i64> = d.stats.iter().map(|s| s.min).collect();
            words(&orbs::lines_of(d, &lowest, &kit.descriptions)) == wanted
        };
        // This base's own first: another item's mod can have the same name.
        let own = self.entries.iter().map(|e| e.m);
        let found = own
            .chain(&kit.data.mods)
            .find(|d| d.affix == m.affix && d.name == m.name && says(d))?;
        let worth = self.worth.get(&found.id).copied().unwrap_or_else(|| {
            // Its tier among the game's mods like it, as the pool numbers its
            // own. One without tiers counts as a good one, as an essence's.
            let like = |o: &&ModDef| {
                o.affix == found.affix
                    && o.families == found.families
                    && o.stats
                        .iter()
                        .map(|s| &s.id)
                        .eq(found.stats.iter().map(|s| &s.id))
            };
            let all: Vec<&ModDef> = kit.data.mods.iter().filter(like).collect();
            let better: HashSet<u32> = all
                .iter()
                .map(|o| o.level)
                .filter(|&l| l > found.level)
                .collect();
            let tier = (all.len() > 1).then(|| 1 + better.len() as u32);
            quick::base_worth(&m.lines.join("\n"), &self.category) * quick::tier_share(tier)
        });
        Some(Named { m: found, worth })
    }

    /// The game's mod behind one the simulator has no id for.
    fn named(&self, m: &ItemMod) -> Option<Named<'a>> {
        match self.named.get(&(m.affix, m.name.clone())) {
            Some(found) => *found,
            None => self.find_named(m),
        }
    }

    /// A mod's worth on this base.
    pub(super) fn worth(&self, m: &ItemMod) -> f64 {
        match m.id.as_deref().and_then(|id| self.worth.get(id)) {
            Some(w) => *w,
            // A mark or an Unrevealed mod shows nothing to buy.
            None if m.veil.is_some() || m.forge.is_some() => 0.0,
            // By its name, or, a mod the game's files don't have, by its words.
            None => {
                if let Some(named) = self.named(m).filter(|_| m.id.is_none()) {
                    return named.worth;
                }
                quick::base_worth(&m.lines.join("\n"), &self.category) * quick::tier_share(None)
            }
        }
    }

    /// The item's score: its best mods' ratings added up.
    pub fn score(&self, item: &CraftItem) -> f64 {
        self.look(item).score
    }

    /// What the item's price is told by.
    pub fn look(&self, item: &CraftItem) -> Look {
        self.look_with(item, None)
    }

    /// The same with one mod more.
    fn look_with(&self, item: &CraftItem, more: Option<&ModDef>) -> Look {
        let mut goods = self.goods(item);
        goods.extend(more.map(|m| good(m.affix, &m.families, &m.id, self.worth[&m.id])));
        let look = Look::of(goods);
        // A weapon's prices go by its damage: one whose damage isn't known goes
        // by the ratings, as they at least count the mods that make it.
        let dps = self.dps(item, more);
        let Some(paid) = self.paid.filter(|p| dps.is_some() || !p.by_dps()) else {
            return look;
        };
        let damage = dps
            .filter(|_| paid.by_dps())
            .map_or(0.0, |dps| paid.of_dps(dps));
        let own = item.mods.iter().map(|m| self.adds(paid, m));
        let more = more.map_or(0.0, |m| self.adds[&m.id]);
        Look {
            score: Market::score_for(paid.start + damage + own.sum::<f64>() + more),
            ..look
        }
    }

    /// What a mod does for a weapon's damage.
    pub(super) fn hits(&self, m: &ItemMod) -> Hits {
        match m.id.as_deref() {
            Some(id) => self.hitting.get(id).map_or(Hits::default(), |d| {
                let stats = d.stats.iter().map(|s| s.id.as_str());
                Hits::of_rolls(stats.zip(m.values.iter().copied()))
            }),
            None => Hits::of_lines(m.lines.iter().map(String::as_str)),
        }
    }

    /// A weapon's physical and elemental damage per second, with one mod more
    /// at its middle rolls if given; `None` for anything else.
    pub(super) fn dps(&self, item: &CraftItem, more: Option<&ModDef>) -> Option<(f64, f64)> {
        let weapon = item.weapon?;
        let more = more.and_then(|m| self.hitting.get(&m.id)).map(|m| {
            let middle = m.stats.iter().map(|s| (s.id.as_str(), (s.min + s.max) / 2));
            Hits::of_rolls(middle)
        });
        Some(weapon.dps(item.mods.iter().map(|m| self.hits(m)).chain(more)))
    }

    /// A mod's kind as [`PaidFor`] names it, and its rating.
    pub(super) fn kind_of(&self, m: &ItemMod) -> (String, f64) {
        let kind = if m.id.is_some() {
            paid_for::kind(m.affix, &m.families)
        } else {
            let named = self.named(m);
            paid_for::kind(m.affix, named.map_or(&[], |n| &n.m.families))
        };
        (kind, self.worth(m))
    }

    fn adds(&self, paid: &PaidFor, m: &ItemMod) -> f64 {
        match m.id.as_deref().and_then(|id| self.adds.get(id)) {
            Some(adds) => *adds,
            None => {
                let (kind, worth) = self.kind_of(m);
                paid.adds(&kind, worth)
            }
        }
    }

    fn goods(&self, item: &CraftItem) -> Vec<Good> {
        item.mods
            .iter()
            .map(|m| (m, self.worth(m)))
            // Most aren't worth having: not looked at any further.
            .filter(|(_, worth)| *worth >= quick::FLOOR)
            .map(|(m, worth)| match &m.id {
                Some(id) => good(m.affix, &m.families, id, worth),
                None => match self.named(m) {
                    Some(n) => good(m.affix, &n.m.families, &n.m.id, worth),
                    None => good(
                        m.affix,
                        &[],
                        &quick::mod_wording(&[&m.lines.join("\n")]),
                        worth,
                    ),
                },
            })
            .collect()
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
                    // Not what the game refuses: a player who followed such a
                    // step bought omens for nothing (Ches, 2026-12-29).
                    let mut add = |omens: &[OmenKind]| {
                        if session
                            .omens_refuse(bone, omens, &self.data, &self.kit.coe)
                            .is_none()
                        {
                            out.push(Move {
                                what: Use::Bone(def.clone(), bone),
                                omens: omens.to_vec(),
                            });
                        }
                    };
                    add(&[]);
                    add(&[O::AbyssalEchoes]);
                    // An omen for a side only where it changes something:
                    // the game puts the modifier on the side with room anyway.
                    let sides: Vec<O> = [O::SinistralNecromancy, O::DextralNecromancy]
                        .into_iter()
                        .filter(|o| o.side().is_some_and(|a| session.necromancy_matters(a)))
                        .collect();
                    for &side in &sides {
                        add(&[side]);
                        add(&[side, O::AbyssalEchoes]);
                    }
                    // A lord's omen, with the one that keeps to a side and the
                    // one that rolls the options again: how the dearest
                    // modifiers are aimed at.
                    for lord in [O::Sovereign, O::Liege, O::Blackblooded] {
                        add(&[lord]);
                        add(&[lord, O::AbyssalEchoes]);
                        for &side in &sides {
                            add(&[lord, side, O::AbyssalEchoes]);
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
    fn one_more(&self, item: &CraftItem, orb: Orb, price: &impl Prices) -> f64 {
        let offers = item.addable(&self.entries, &self.data, orb);
        let now = price.of(&self.look(item));
        offers
            .iter()
            .zip(pool::chances(&offers))
            .map(|(e, chance)| {
                if self.worth[&e.m.id] < quick::FLOOR && self.paid.is_none() {
                    return 0.0;
                }
                chance / 100.0 * (price.of(&self.look_with(item, Some(e.m))) - now)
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
    pub look: Look,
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
    /// The average profit over selling the item as it is, by the estimates.
    pub profit: f64,
    /// The same by [`Proven`] prices: what it makes even if every price no
    /// search confirmed is a mistake. Never more than `profit`.
    pub low: f64,
    /// The share of runs that end worse off than selling it as it is.
    pub losing: f64,
    /// What it takes altogether: on average, and at the very most.
    pub spend: f64,
    pub spend_most: f64,
    /// A bad run (1 in 10 is worse) and a good one (1 in 10 is better).
    pub bad: f64,
    pub good: f64,
    pub(super) runs: Vec<Run>,
    /// The item it is done to, as its price sees it.
    pub(super) own: Look,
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
    /// Crafts: those that pay by prices really found first, the surest profit
    /// of them on top, then the others by their estimated profit; those that
    /// lose on average too (the window shows a few, to say why not).
    pub crafts: Vec<Advice>,
    /// The item, and its look.
    item: CraftItem,
    own: Look,
    /// Currencies nobody had a price for: the steps using them are left out.
    pub unpriced: Vec<String>,
    /// How many crafts cost more than the budget from the first step.
    pub over_budget: usize,
}

impl Advised {
    /// Whether to stop and sell: no craft makes money on average by prices that
    /// were really found.
    pub fn sell(&self) -> bool {
        self.crafts.first().is_none_or(|a| a.low <= 0.0)
    }

    /// Whether a profit is worth a search, or a word: an Exalted Orb more on an
    /// item of 4 divines is neither.
    fn matters(&self, profit: f64) -> bool {
        profit >= (self.now * 0.01).max(0.25)
    }

    /// Whether one might, by estimates nothing on the trade site bears out.
    pub fn unsure(&self) -> bool {
        self.sell() && self.crafts.iter().any(|a| self.matters(a.profit))
    }

    /// The item to search for next: the one that would prove the best craft, if
    /// it sells for what is thought. `None` once no search could show a better
    /// craft than the one found to pay.
    ///
    /// One search speaks for every result that has all of what was searched
    /// for ([`Proven`]), so an item with just the modifiers many good results
    /// share can say more than the dearest one.
    pub fn to_price(&self, market: &Market) -> Option<CraftItem> {
        /// How much better a craft has to look than one found to pay. Each
        /// search counts against limits that hold for all the player does.
        const BETTER: f64 = 1.25;
        /// What some of a craft's runs end in: how many of them, as a share,
        /// what it is thought to sell for, and what it is sure to.
        struct End<'a> {
            run: &'a Run,
            share: f64,
            sells: f64,
            least: f64,
        }
        let price = market.curve();
        let proven = Proven::new(&price, &self.item, &self.own, self.now);
        let sure = self.crafts.iter().map(|a| a.low).fold(0.0, f64::max);
        let mut best: Option<(f64, &Run)> = None;
        for a in &self.crafts {
            let n = a.runs.len() as f64;
            // The runs by what they end in: hundreds end in the same few.
            let mut ends: Vec<End> = Vec::new();
            let mut at: HashMap<Vec<u64>, usize> = HashMap::new();
            // Without the price of a base with nothing on it: that says
            // nothing of one with modifiers ([`Market::learn_item`]).
            for r in a.runs.iter().filter(|r| !r.item.mods.is_empty()) {
                let key = r.look.good.iter().map(|g| g.id).collect();
                let i = *at.entry(key).or_insert_with(|| {
                    ends.push(End {
                        run: r,
                        share: 0.0,
                        sells: price.of(&r.look),
                        least: proven.of(&r.look),
                    });
                    ends.len() - 1
                });
                ends[i].share += 1.0 / n;
            }
            let sum =
                |of: &dyn Fn(&End) -> f64| -> f64 { ends.iter().map(|e| e.share * of(e)).sum() };
            // By the prices as they are, not as `a` was judged: those can be
            // held down for a dear item ([`Market::guarded`]), and what it is
            // thought to be worth is just what a search should be spent on.
            let spent = a.spend + self.now;
            let might = sum(&|e| e.sells) - spent;
            if !self.matters(might) || might < sure * BETTER {
                continue;
            }
            let low = sum(&|e| e.least) - spent;
            // Shown to pay already: another search would only narrow it down.
            if low > 0.0 {
                continue;
            }
            for r in &ends {
                if r.sells <= r.least || market.covers(&r.run.look) {
                    continue;
                }
                let lift = sum(&|e| {
                    let then = Proven::by(&r.run.look, r.sells, &e.run.look).unwrap_or(0.0);
                    (then.min(e.sells) - e.least).max(0.0)
                });
                // The first of two equals, so the same one is asked for every
                // time.
                if lift > 0.0 && best.is_none_or(|(l, _)| low + lift > l) {
                    best = Some((low + lift, r.run));
                }
            }
        }
        best.map(|(_, r)| r.item.clone())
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
    let own = bench.look(&session.item);
    let now = market.price_of(&session.item, &own);
    let proven = Proven::new(&price, &session.item, &own, now);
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
        advice(first, *then, uses, *cost, runs, &own, now, &price, &proven)
    };
    let mut looked = Vec::new();
    for (i, p) in plans.iter().enumerate() {
        if stop() {
            return None;
        }
        if let Some(a) = judge(p, FIRST_LOOK) {
            // By a good run as well as the average: in few runs a jackpot
            // may not have come up yet. One that pays for sure goes before
            // those that are only thought to.
            let sure = a.low.max(0.0);
            looked.push((sure, a.profit + a.good.max(0.0) * 0.1, i));
        }
    }
    looked.sort_by(|a, b| {
        let by = b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1));
        by.then(a.2.cmp(&b.2))
    });
    let mut crafts: Vec<Advice> = Vec::new();
    for (.., i) in looked.into_iter().take(PROMISING * 2) {
        if stop() {
            return None;
        }
        crafts.extend(judge(&plans[i], CLOSER));
    }
    crafts.sort_by(|a, b| {
        let sure = |x: &Advice| x.low.max(0.0);
        let by = sure(b).total_cmp(&sure(a));
        by.then(b.profit.total_cmp(&a.profit))
    });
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
        item: session.item.clone(),
        own,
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
    price: &impl Prices,
    dice: &mut Dice,
) -> Option<Stop> {
    // (A cost of 0 gives infinity, which is cut to the most there is.)
    let most = ((budget / cost) as usize).min(IN_A_ROW);
    if most < 2 {
        return None;
    }
    let own = bench.look(&start.item);
    let now = own.score;
    // What each orb of each row left: its score, and what it sells for.
    let rows: Vec<Vec<(f64, f64)>> = (0..ROWS)
        .map(|_| {
            let mut s = start.clone();
            let mut row = Vec::with_capacity(most);
            while row.len() < most && bench.play(&mut s, m, dice).is_ok() {
                s = fresh(&s);
                let look = bench.look(&s.item);
                row.push((look.score, price.of(&look)));
            }
            row
        })
        .filter(|row| !row.is_empty())
        .collect();
    // A price to stop at has to read as more than the item sells for now:
    // "until it sells for about 49", of a ring that does already, tells
    // nobody when to stop.
    let clearly_more = price.of(&own) * CLEARLY_MORE;
    // Scores that came up, evenly spread over how often they did: a score
    // nothing reached can't be told from never stopping.
    let mut better: Vec<f64> = rows
        .iter()
        .flatten()
        .copied()
        .filter(|&(s, sells)| s > now && sells > clearly_more)
        .map(|(s, _)| s)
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
        .filter(|&b| price.of(&own.at(b)) > 0.0)
        .map(Some)
        .chain([None]);
    let tries = belows.flat_map(|below| stops.iter().map(move |&at| Stop { at, below, most }));
    let makes = |stop: &Stop| -> f64 {
        rows.iter()
            .map(|row| {
                let done = (1..row.len())
                    .find(|&n| !stop.goes_on(row[n - 1].0, n))
                    .unwrap_or(row.len());
                row[done - 1].1 - done as f64 * cost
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
    price: &impl Prices,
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
    let look = bench.look(&s.item);
    Some(Run {
        after,
        went_on,
        times,
        score: look.score,
        look,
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
    price: &impl Prices,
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

#[allow(clippy::too_many_arguments)]
fn advice(
    first: &Move,
    then: Then,
    uses: &[String],
    cost: f64,
    runs: Vec<Run>,
    own: &Look,
    now: f64,
    price: &impl Prices,
    proven: &Proven,
) -> Option<Advice> {
    if runs.is_empty() {
        return None;
    }
    let n = runs.len() as f64;
    let mut profits: Vec<f64> = runs
        .iter()
        .map(|r| price.of(&r.look) - r.spent - now)
        .collect();
    profits.sort_by(f64::total_cmp);
    let at = |share: f64| profits[((profits.len() - 1) as f64 * share).round() as usize];
    Some(Advice {
        first: first.clone(),
        then,
        uses: uses.to_vec(),
        cost,
        profit: profits.iter().sum::<f64>() / n,
        low: runs
            .iter()
            .map(|r| proven.of(&r.look) - r.spent - now)
            .sum::<f64>()
            / n,
        losing: profits.iter().filter(|p| **p < 0.0).count() as f64 / n,
        spend: runs.iter().map(|r| r.spent).sum::<f64>() / n,
        spend_most: runs.iter().map(|r| r.spent).fold(0.0, f64::max),
        bad: at(0.1),
        good: at(0.9),
        runs,
        own: own.clone(),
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
            weapon: None,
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

    /// Two rings of nearly one score, and one modifier between them that makes
    /// the price (Ches's ring, 2026-12-29: 131 divines with it, 4 without).
    #[test]
    fn a_dear_item_says_nothing_for_one_without_what_makes_it_dear() {
        let kit = kit(&[("Life1", 1), ("Chaos1", 1)]);
        let s = session(&kit, Rarity::Rare, &[]);
        let pool = kit.pool(&s.base);
        let mut bench = Bench::new(&kit, &s, &pool);
        for (id, worth) in [("Chaos1", 6.0), ("Kill1", 6.4), ("Life1", 6.0)] {
            bench.worth.insert(id.into(), worth);
        }
        let item = |mods: &[&str]| session(&kit, Rarity::Rare, mods).item;
        let (dear, lost) = (item(&["Mana1", "Chaos1"]), item(&["Mana1", "Kill1"]));
        let mut market = Market::default();
        market.learn_item(&dear, bench.look(&dear), Some(48_000.0));
        let look = bench.look(&lost);
        assert!(look.score > bench.score(&dear), "better by the score");
        assert_eq!(market.own_price(&lost, &look), None, "a search of its own");
        assert!(market.price_of(&lost, &look) < 100.0);
        // A result with the modifier back sells as the dear one did.
        let again = bench.look(&item(&["Thorns1", "Chaos1"]));
        assert!(market.curve().of(&again) > 20_000.0);
        // Its own price in, it is that to the orb, and what is made of it is
        // counted from there.
        market.learn_item(&lost, look.clone(), Some(1_500.0));
        assert_eq!(market.price_of(&lost, &look), 1_500.0);
        let more = bench.look(&item(&["Life1", "Kill1"]));
        let sells = market.curve().of(&more);
        assert!((1_500.0..15_000.0).contains(&sells), "{sells}");
        // An item that lost a good modifier never goes for more than it did.
        let mut poor = Market::default();
        poor.learn_item(&dear, bench.look(&dear), Some(2.0));
        assert!(poor.price_of(&lost, &look) < 3.0);
        // Nobody selling one is an answer too: not asked for again.
        poor.learn_item(&lost, look.clone(), None);
        assert_eq!(poor.own_price(&lost, &look), Some(None));
    }

    /// Ches's ring (2026-12-29), before and after, with the modifiers it had.
    /// It sold for about 131 divines (48,300 Exalted Orbs). The advice was a
    /// Swift Alloy, which takes a random modifier: the minions' critical damage
    /// went, and it sold for 4 (1,475).
    #[test]
    fn a_dear_ring_is_sold_and_not_gambled_with() {
        use crate::craft::coe::CoeEssence;
        let mut kit = kit(&[]);
        let ring = [
            ("Damage", Affix::Prefix, 5.0),
            ("Fire", Affix::Prefix, 5.0),
            ("Crit", Affix::Suffix, 5.0),
            ("Speed", Affix::Suffix, 6.0),
            ("CritDamage", Affix::Suffix, 5.6),
        ];
        let others = [
            ("AttackSpeed", Affix::Suffix, 6.4),
            ("Spell", Affix::Prefix, 6.0),
            ("Rarity", Affix::Prefix, 7.0),
        ];
        for (id, affix, _) in ring.iter().chain(&others) {
            kit.data.mods.push(m(id, *affix, 1, id));
        }
        let rolls = [
            "Damage",
            "Fire",
            "Crit",
            "Speed",
            "CritDamage",
            "Spell",
            "Rarity",
            "Mana1",
        ];
        let rolls = rolls.map(|id| (id.to_owned(), 100));
        kit.coe.class_mods.insert(1, rolls.to_vec());
        kit.data.essences.push(CurrencyDef {
            id: "Alloy".into(),
            name: "Swift Alloy".into(),
            text: String::new(),
        });
        kit.coe.essences.push(CoeEssence {
            item: "Alloy".into(),
            removes: true,
            mods: [(1, vec!["AttackSpeed".to_owned()])].into(),
        });
        let kit = Kit::new(kit.data, kit.coe);
        let costs = costs(&[
            ("Swift Alloy", 5.7),
            ("Exalted Orb", 1.0),
            ("Chaos Orb", 30.0),
            ("Orb of Annulment", 90.0),
        ]);
        let budget = 3_688.0;
        let before = ["Damage", "Fire", "Crit", "Speed", "CritDamage"];
        let after = ["Damage", "Fire", "Crit", "Speed", "AttackSpeed"];
        let told = |mods: &[&str], market: &mut Market, own: f64| -> Advised {
            let s = session(&kit, Rarity::Rare, mods);
            let pool = kit.pool(&s.base);
            let mut bench = Bench::new(&kit, &s, &pool);
            for (id, _, worth) in ring.iter().chain(&others) {
                bench.worth.insert((*id).into(), *worth);
            }
            let look = bench.look(&s.item);
            assert_eq!(
                market.own_price(&s.item, &look),
                None,
                "a search of its own"
            );
            market.learn_item(&s.item, look.clone(), Some(own));
            let guarded = market.guarded(&s.item, &look, budget);
            let got = advise(&bench, &s, &costs, &guarded, budget, 1, &|| false).unwrap();
            assert_eq!(got.now, own);
            got
        };
        let mut market = Market::default();
        let got = told(&before, &mut market, 48_300.0);
        assert!(got.sell(), "{:?}", got.crafts[0].uses);
        let alloy = got.crafts.iter().find(|a| a.uses == ["Swift Alloy"]);
        let alloy = alloy.expect("tried, and found to lose");
        assert!(alloy.profit < -10_000.0, "{}", alloy.profit);
        // What might pay is still looked up: a real price can change the mind.
        assert!(got.to_price(&market).is_some());
        // The ruined ring is known for one, whatever its score.
        // (`told` checks that its own search is due, and that its price wins.)
        told(&after, &mut market, 1_475.0);
    }

    /// The same ring by what rings were found to be paid for: every mod has its
    /// say then, not the best four alone, and none of the guards is lost.
    #[test]
    fn a_ring_is_told_by_what_rings_are_paid_for() {
        let mut kit = kit(&[]);
        let known = [
            ("Minion", Affix::Prefix, "MinionDamage"),
            ("Mana", Affix::Prefix, "IncreasedMana"),
            ("Accuracy", Affix::Prefix, "IncreasedAccuracy"),
            ("Crit", Affix::Suffix, "MinionCriticalStrikeChance"),
            ("Regen", Affix::Suffix, "LifeRegeneration"),
            ("Cold", Affix::Suffix, "ColdResistance"),
        ];
        kit.data.mods = known.map(|(id, a, family)| m(id, a, 1, family)).into();
        // Rated by their words, so they need some.
        let words = [
            "increased Minion Damage",
            "to maximum Mana",
            "to Accuracy Rating",
            "increased Minion Critical Hit Chance",
            "Life Regeneration per second",
            "to Cold Resistance",
        ];
        let text: String = known
            .iter()
            .zip(words)
            .map(|((.., f), w)| {
                format!("description\n\t1 {f}_stat\n\t1\n\t\t# \"{{0:+d}}% {w}\"\n")
            })
            .collect();
        kit.data.descriptions = desc::parse(&text, |_| true);
        let rolls = known.map(|(id, ..)| (id.to_owned(), 100));
        kit.coe.class_mods.insert(1, rolls.to_vec());
        let kit = Kit::new(kit.data, kit.coe);
        let s = session(&kit, Rarity::Rare, &["Minion", "Crit"]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        assert!(bench.paid.is_some());
        let look = |mods: &[&str]| bench.look(&session(&kit, Rarity::Rare, mods).item);
        let asks = |mods: &[&str]| look(mods).score;
        let paid = PaidFor::of("accessory.ring").unwrap();
        let by_hand: f64 = ["Prefix MinionDamage", "Suffix MinionCriticalStrikeChance"]
            .iter()
            .zip(["Minion", "Crit"])
            .map(|(kind, id)| paid.adds(kind, bench.worth[id]))
            .sum();
        let typical = Market::typical(asks(&["Minion", "Crit"]));
        assert!((typical - paid.start - by_hand).abs() < 1e-9);
        // One nobody pays for changes nothing, one they do makes it dearer.
        assert_eq!(
            asks(&["Minion", "Crit"]),
            asks(&["Minion", "Crit", "Regen"])
        );
        assert!(asks(&["Minion", "Crit", "Cold"]) > asks(&["Minion", "Crit"]));
        // An orb's odds count every mod that can come up, by the same sums.
        let price = |score: f64| score;
        let item = session(&kit, Rarity::Rare, &["Minion", "Crit"]).item;
        let now = bench.look(&item).score;
        let exalted = Orb {
            kind: OrbKind::Exalted,
            tier: Tier::Normal,
        };
        let more =
            ["Mana", "Accuracy", "Regen", "Cold"].map(|id| asks(&["Minion", "Crit", id]) - now);
        let one = bench.one_more(&item, exalted, &price);
        assert!((one - more.iter().sum::<f64>() / 4.0).abs() < 1e-9, "{one}");
        // What made it dear gone, the dear price says nothing of it.
        let mut market = Market::default();
        market.learn_item(&item, bench.look(&item), Some(48_000.0));
        let lost = market.curve().of(&look(&["Minion", "Cold"]));
        assert!(lost < 5_000.0, "{lost}");
    }

    /// A dagger is told by what it does, not by how good each of its mods is:
    /// increased damage is worth little on a weak one and much on a strong one.
    #[test]
    fn a_dagger_is_told_by_its_damage() {
        let stat = |id: &str, min, max| StatRange {
            id: id.into(),
            min,
            max,
        };
        let def = |id: &str, affix, family: &str, stats| ModDef {
            id: id.into(),
            name: id.into(),
            affix,
            level: 1,
            families: vec![family.into()],
            stats,
            enchant: false,
        };
        let flat = ["minimum", "maximum"]
            .map(|end| stat(&format!("local_{end}_added_physical_damage"), 40, 40));
        let mods = vec![
            def("Flat", Affix::Prefix, "PhysicalDamage", flat.to_vec()),
            def(
                "Percent",
                Affix::Prefix,
                "LocalPhysicalDamagePercent",
                vec![stat("local_physical_damage_+%", 150, 150)],
            ),
            def(
                "Leech",
                Affix::Suffix,
                "LifeLeech",
                vec![stat("leech", 8, 8)],
            ),
        ];
        let words = "description\n\t2 local_minimum_added_physical_damage \
                     local_maximum_added_physical_damage\n\t1\n\t\t# # \
                     \"Adds {0} to {1} Physical Damage\"\n\
                     description\n\t1 local_physical_damage_+%\n\t1\n\t\t# \
                     \"{0}% increased Physical Damage\"\n\
                     description\n\t1 leech\n\t1\n\t\t# \
                     \"Leeches {0}% of Physical Damage as Life\"\n";
        let base = BaseDef {
            id: "Dagger1".into(),
            name: "Glass Shank".into(),
            class: "Daggers".into(),
            drop_level: 1,
        };
        let mut coe = CoeData::default();
        coe.base_class.insert("Dagger1".into(), 1);
        let rolls = mods.iter().map(|m| (m.id.clone(), 100)).collect();
        coe.class_mods.insert(1, rolls);
        let kit = Kit::new(
            CraftData {
                mods,
                bases: vec![base],
                descriptions: desc::parse(words, |_| true),
                ..CraftData::default()
            },
            coe,
        );
        let copied = crate::parse(
            "Item Class: Daggers\nRarity: Normal\nGlass Shank\n--------\n\
             Physical Damage: 20-60\nAttacks per Second: 1.50\n--------\nItem Level: 80",
        )
        .unwrap();
        let (s, pool) = kit.open(&copied).unwrap();
        let dagger = |mods: &[&str]| {
            let mut item = s.item.clone();
            item.rarity = Rarity::Rare;
            for id in mods {
                item.add(kit.find(id).unwrap(), &[], &wordless());
            }
            item
        };
        let bench = Bench::new(&kit, &s, &pool);
        // 40 a hit, 20% quality, 1.5 a second: 72; with 40 more 144, and with
        // 150% on top 360.
        let dps = |mods: &[&str]| bench.dps(&dagger(mods), None).unwrap().0.round();
        assert_eq!(
            [dps(&[]), dps(&["Flat"]), dps(&["Flat", "Percent"])],
            [72.0, 144.0, 360.0]
        );
        let price = |mods: &[&str]| Market::typical(bench.look(&dagger(mods)).score);
        let paid = PaidFor::of("weapon.dagger").unwrap();
        let by_hand = paid.start + paid.of_dps((360.0, 0.0));
        assert!((price(&["Flat", "Percent"]) - by_hand).abs() < 1e-9);
        let on_weak = price(&["Percent"]) - price(&[]);
        let on_strong = price(&["Flat", "Percent"]) - price(&["Flat"]);
        assert!(on_strong > 3.0 * on_weak, "{on_strong} {on_weak}");
        // One mod more by an orb comes to the same as having it.
        let more = bench.look_with(&dagger(&["Flat"]), kit.find("Percent"));
        assert!((more.score - bench.look(&dagger(&["Flat", "Percent"])).score).abs() < 1e-9);
        // A copy without its damage goes by the ratings.
        let mut blind = dagger(&["Flat"]);
        blind.weapon = None;
        assert!(bench.look(&blind).score > 0.0);
    }

    /// Mods no orb gives a ring, and those a catalyst raised past their range,
    /// have no id: they are still the kind of mod their name says, whatever
    /// they rolled.
    #[test]
    fn a_mod_from_outside_the_pool_is_known_by_its_name() {
        let mut kit = kit(&[("Chaos1", 100)]);
        // Two tiers of a mod this ring can't roll.
        kit.data.mods.push(m("Kill2", Affix::Suffix, 50, "Kill"));
        let kit = Kit::new(kit.data, kit.coe);
        let s = session(&kit, Rarity::Rare, &[]);
        let pool = kit.pool(&s.base);
        let mut item = s.item.clone();
        item.mods = session(&kit, Rarity::Rare, &["Chaos1"]).item.mods;
        let mut stray = item.mods[0].clone();
        stray.id = None;
        stray.families = Vec::new();
        let named = |name: &str, line: &str| ItemMod {
            name: name.into(),
            lines: vec![line.into()],
            ..stray.clone()
        };
        let bench = Bench::new(&kit, &s, &pool);
        let kind = |m: &ItemMod| bench.kind_of(m);
        let (a, b) = (
            kind(&named("Kill2", "+12 Life gained on Kill")),
            kind(&named("Kill2", "+31 Life gained on Kill")),
        );
        assert_eq!(a, b, "the roll is no kind of its own");
        assert_eq!(a.0, "Suffix Kill");
        // A tier lower is rated a tier lower.
        let lower = kind(&named("Kill1", "+31 Life gained on Kill"));
        assert_eq!(lower.0, "Suffix Kill");
        assert!(lower.1 < a.1, "{} {}", lower.1, a.1);
        // This base's own, raised past its range: as good as it is unraised.
        let raised = kind(&named("Chaos1", "+31 to Chaos Resistance"));
        assert_eq!(raised, bench.kind_of(&item.mods[0]));
        // The name alone isn't enough: another line is another mod.
        let other = kind(&named("Kill2", "+31 Thorns"));
        assert_eq!(other.0, "Suffix ");
        // And one no file knows is one kind whatever it rolled.
        let look = |line: &str| {
            let mut i = item.clone();
            i.mods = vec![named("Unheard", line)];
            bench.look(&i)
        };
        let (x, y) = (
            look("+11% to Fire and Chaos Resistances"),
            look("+17% to Fire and Chaos Resistances"),
        );
        assert_eq!(x.good().len(), 1);
        assert_eq!(x.missing_in(&y), 0.0);
    }

    /// The bones' steps are ones the game takes, and use no omen for nothing.
    #[test]
    fn a_bone_is_advised_only_with_omens_that_go_with_it() {
        use crate::craft::coe::{Lich, ModKind};
        let mut kit = full();
        kit.data
            .mods
            .push(m("Kurgal1", Affix::Prefix, 65, "Kurgal"));
        let list = kit.coe.class_mods.get_mut(&1).unwrap();
        list.push(("Kurgal1".into(), 100));
        let lich = Some(Lich::Kurgal);
        kit.coe
            .mod_kinds
            .insert("Kurgal1".into(), ModKind::Desecrated { lich });
        kit.coe.class_group.insert(1, 5);
        for (id, name) in [("Breach", "Altered"), ("Jewellery", "Preserved")] {
            kit.data.currencies.push(CurrencyDef {
                id: format!("Metadata/Items/Currency/AbyssalBenchTicket{id}"),
                name: format!("{name} Collarbone"),
                text: String::new(),
            });
        }
        let kit = Kit::new(kit.data, kit.coe);
        let omens = |mods: &[&str], bone: &str| -> Vec<Vec<OmenKind>> {
            let s = session(&kit, Rarity::Rare, mods);
            let moves = Bench::new(&kit, &s, &kit.pool(&s.base)).moves(&s);
            let with = |m: Move| match m.what {
                Use::Bone(def, _) if def.name.starts_with(bone) => Some(m.omens),
                _ => None,
            };
            moves.into_iter().filter_map(with).collect()
        };
        use OmenKind as O;
        let lords = |all: &[Vec<OmenKind>]| -> Vec<OmenKind> {
            let mut l: Vec<_> = all.iter().flatten().copied().collect();
            l.retain(|o| o.lich().is_some());
            l.dedup();
            l
        };
        // Ches's ring: two prefixes and three suffixes.
        let his = ["F0T7", "F1T7", "F13T7", "F14T7", "F15T7"];
        let altered = omens(&his, "Altered");
        assert_eq!(lords(&altered), []);
        assert!(altered.contains(&vec![O::AbyssalEchoes]));
        let preserved = omens(&his, "Preserved");
        assert_eq!(lords(&preserved), [O::Blackblooded], "the others have none");
        assert!(preserved.contains(&vec![O::Blackblooded, O::AbyssalEchoes]));
        // The one slot free is a prefix's: no omen is needed for it.
        let needless =
            |all: &[Vec<OmenKind>]| all.iter().flatten().any(|o| *o == O::SinistralNecromancy);
        assert!(!needless(&altered) && !needless(&preserved));
        assert!(
            needless(&omens(&["F0T7", "F13T7"], "Preserved")),
            "either side"
        );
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

    /// Ches's amulet (2026-12-29): "+38.3 divines on average", all of it from a
    /// result estimated at 153 that sellers asked 15 to 45 for.
    #[test]
    fn a_craft_is_advised_only_once_a_search_shows_that_it_pays() {
        let kit = kit(&[("Kill1", 300), ("Chaos1", 100)]);
        let mods = ["Life1", "Mana1", "Thorns1", "Light1", "Regen1"];
        let s = session(&kit, Rarity::Rare, &mods);
        let costs = costs(&[("Exalted Orb", 5.0)]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let own = bench.look(&s.item);
        let result = {
            let mut with = s.item.clone();
            with.add(kit.find("Chaos1").unwrap(), &[], &kit.descriptions);
            bench.look(&with)
        };
        let mut market = Market::default();
        market.learn_item(&s.item, own, Some(10.0));
        // Listings that make the good suffix look like a fortune.
        market.listed = vec![(result.clone(), 900.0); 3];
        let guess = ask(&kit, &s, &costs, &market, 100.0);
        let a = &guess.crafts[0];
        assert!(a.profit > 50.0 && a.low < 0.0, "{} {}", a.low, a.profit);
        assert!(guess.sell() && guess.unsure());
        // The result that makes the money is what is searched for.
        let item = guess.to_price(&market).expect("it might pay");
        assert!(bench.look(&item).same(&result));
        // It sells for next to nothing more: no craft, and nothing left to ask.
        let mut poor = market.clone();
        poor.learn_item(&item, result.clone(), Some(12.0));
        let told = ask(&kit, &s, &costs, &poor, 100.0);
        assert!(told.sell() && !told.unsure());
        assert!(told.to_price(&poor).is_none());
        // It really sells for a lot: advised, with a range whose low end is
        // under the search's own price, and no more searches spent on it.
        let mut dear = market.clone();
        dear.learn_item(&item, result, Some(900.0));
        let told = ask(&kit, &s, &costs, &dear, 100.0);
        let a = &told.crafts[0];
        assert!(!told.sell() && a.low > 50.0 && a.low < a.profit * 0.8);
        assert!(told.to_price(&dear).is_none());
        // Nobody selling one is no price either.
        market.learn_item(&item, bench.look(&item), None);
        assert!(ask(&kit, &s, &costs, &market, 100.0).sell());
    }

    /// What a search says of other items: those with all it was for, for less
    /// than it found; a tier lower, for less again; else nothing.
    #[test]
    fn a_search_speaks_for_items_with_all_it_was_for() {
        let good = |kind: u64, worth: f64| Good {
            kind,
            id: kind * 100 + (worth * 10.0) as u64,
            worth,
        };
        let found = Look::of(vec![good(1, 8.0), good(2, 6.0)]);
        let by = |mods: Vec<Good>| Proven::by(&found, 100.0, &Look::of(mods));
        let all = by(vec![good(1, 8.0), good(2, 6.0), good(3, 5.0)]);
        assert_eq!(all, Some(60.0));
        assert_eq!(by(vec![good(1, 8.0), good(2, 5.4)]), Some(45.0));
        assert_eq!(by(vec![good(1, 8.0), good(3, 6.0)]), None);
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
