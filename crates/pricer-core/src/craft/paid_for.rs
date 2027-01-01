//! What buyers pay for on a kind of item, learned from real asking prices.
//!
//! The ratings ([`crate::quick`]) are somebody's judgement of what a modifier
//! is worth, the same for every item. On rings they are often wrong: asked to
//! price 236 rings the app had seen from sellers it had learned nothing of,
//! they were 8.9 times off on average (2026-12-30). So 690 rings were looked up
//! on the trade site, 30 in each of 23 price ranges from 8 Exalted Orbs to over
//! 100 Divine ones, and [`PaidFor`] is what those say of each kind of modifier.
//! The same 236 rings are then 6.2 times off, and in the right order far more
//! often (rank correlation 0.80 for 0.60).
//!
//! Amulets came next, 690 of them the same way (2026-12-31): 372 the app had
//! seen go from 9.5 times off to 5.4, and their rank correlation from 0.32 to
//! 0.57. What they are paid for is levels of skills above all: an amulet with 3
//! levels of melee skills that Ches, one orb later, sold for 13 Divine Orbs was
//! 7 Exalted Orbs by the ratings, and 319 by a trade search.
//!
//! Daggers, 688 of them (2027-01-01), are paid for by their damage per second:
//! 331 the app had seen went from 13 times off to 2.5, and their rank
//! correlation from 0.43 to 0.83. A weapon's table holds what its physical and
//! elemental damage add ([`PDPS`], [`EDPS`]), and nothing for the modifiers that
//! make it up, which would count twice. Each modifier for itself was 3.5 times
//! off, as added and increased damage multiply, and the two kinds of damage in
//! one sum 3.8: physical is paid for more.
//!
//! What was tried, and what it came to:
//!
//! - **By the square of the rating, not the rating.** A top tier is paid for,
//!   a middling one hardly: it did better in every setting tried.
//! - **Each kind adds its own; pairs add nothing.** Terms for two modifiers
//!   together (minion damage with minion speed, cast speed with spell damage)
//!   made unseen rings worse every time. 690 rings hold too few of any one pair.
//!   The live listings know about combinations ([`super::listings`]), and put
//!   this right for the item in hand.
//! - **Never less than nothing.** A modifier doesn't make a ring cheaper; the
//!   sample said so of a few only for want of rings.
//!
//! What it can't know: these are prices asked, not paid, and many a poor ring
//! asks for a fortune. It only stands in for the usual price
//! ([`super::advisor::Market`]) that real prices then bend, and a craft is
//! still advised only once a search found it pays.
//!
//! The table (`data/prices/`) is sums over the sample, with no listing and no
//! seller in it. To learn another kind of item, or these again: collect with
//! `poe2-pricer backtest collect`, then run `learns_what_is_paid_for` below.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::Affix;
use super::pool::Entry;

/// What each kind of modifier adds to the logarithm of a price in Exalted
/// Orbs, for one kind of item.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PaidFor {
    /// The trade category, `accessory.ring`.
    pub category: String,
    /// When and from how many listings, for whoever reads the file.
    pub learned: String,
    /// An item with nothing on it.
    pub start: f64,
    /// A modifier of a rating of 6 of a kind too rare to have been learned.
    pub other: f64,
    /// The same by kind ([`kind`]).
    pub kinds: BTreeMap<String, f64>,
}

/// The rating the table's numbers are for: a good modifier's.
const RATED: f64 = 6.0;

/// A weapon's physical damage per second, as a kind of its own in the table of
/// one: what the first 100 add.
pub(super) const PDPS: &str = "Weapon PhysicalDps";
/// Its elemental damage per second, the same.
pub(super) const EDPS: &str = "Weapon ElementalDps";

/// Up to here each further 100 damage per second is worth more than the last.
/// Beyond, the daggers' sellers ask about twice as much for 150 more, where the
/// square alone made it 25 times and put the best ones at 400 Divine Orbs.
const DPS_STEEP: f64 = 400.0;
/// What 100 more add beyond, of what the first 100 add.
const DPS_BEYOND: f64 = 2.0;

/// Damage per second as the rating the sums take it for, which they square: 100
/// counts as a good modifier's.
fn dps_worth(dps: f64) -> f64 {
    let steep = (dps.min(DPS_STEEP) / 100.0).powi(2);
    let beyond = (dps - DPS_STEEP).max(0.0) / 100.0 * DPS_BEYOND;
    (steep + beyond).sqrt() * RATED
}

/// A modifier's kind as the table names it: the game's families, and its side,
/// since rarity as a prefix and as a suffix are two.
pub(super) fn kind(affix: Affix, families: &[String]) -> String {
    let side = match affix {
        Affix::Prefix => "Prefix",
        Affix::Suffix => "Suffix",
    };
    format!("{side} {}", families.join("+"))
}

/// How much of a rating of 6 this one counts as.
fn share(worth: f64) -> f64 {
    (worth / RATED).powi(2)
}

impl PaidFor {
    /// The table for a trade category, if one was learned.
    pub fn of(category: &str) -> Option<&'static PaidFor> {
        static ALL: LazyLock<Vec<PaidFor>> = LazyLock::new(|| {
            [
                include_str!("../../../../data/prices/accessory.ring.json"),
                include_str!("../../../../data/prices/accessory.amulet.json"),
                include_str!("../../../../data/prices/weapon.dagger.json"),
            ]
            .map(|table| serde_json::from_str(table).expect("a test reads them"))
            .into()
        });
        ALL.iter().find(|p| p.category == category)
    }

    /// Whether it speaks of the modifiers this base has: half their kinds at
    /// least. A new league may name them anew, and a table that knows none of
    /// them would call every item the same; the ratings do better then.
    pub(super) fn fits(&self, pool: &[Entry]) -> bool {
        let kinds: BTreeSet<String> = pool
            .iter()
            .map(|e| kind(e.m.affix, &e.m.families))
            .collect();
        let known = kinds.iter().filter(|k| self.kinds.contains_key(*k));
        !kinds.is_empty() && known.count() * 2 >= kinds.len()
    }

    /// Whether it is a weapon's, told by its damage.
    pub(super) fn by_dps(&self) -> bool {
        self.kinds.contains_key(PDPS)
    }

    /// What a weapon's physical and elemental damage per second add.
    pub(super) fn of_dps(&self, (phys, ele): (f64, f64)) -> f64 {
        self.adds(PDPS, dps_worth(phys)) + self.adds(EDPS, dps_worth(ele))
    }

    /// What a modifier of this kind and rating adds.
    pub fn adds(&self, kind: &str, worth: f64) -> f64 {
        self.kinds.get(kind).copied().unwrap_or(self.other) * share(worth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rings_table_is_sane() {
        let rings = PaidFor::of("accessory.ring").unwrap();
        assert!(rings.kinds.len() > 30);
        // Nothing makes a ring cheaper, and no number slipped a digit (the
        // highest are of kinds whose ratings never come near 6).
        for (kind, adds) in &rings.kinds {
            assert!((0.0..12.0).contains(adds), "{kind}: {adds}");
        }
        // A tier 1 life ring asks more than a tier 6 one, and a poor one next
        // to nothing.
        let life = |worth| rings.adds("Prefix IncreasedLife", worth);
        assert!(life(6.5) > life(3.3) * 3.0);
        assert!(rings.start < 0.0);
        assert_eq!(rings.adds("Prefix Unheard", 6.0), rings.other);
        assert!(PaidFor::of("weapon.bow").is_none(), "not learned yet");
    }

    #[test]
    fn the_amulets_table_is_sane() {
        let amulets = PaidFor::of("accessory.amulet").unwrap();
        assert!(amulets.kinds.len() > 30);
        for (kind, adds) in &amulets.kinds {
            assert!((0.0..12.0).contains(adds), "{kind}: {adds}");
        }
        // 3 levels of a kind of skill (rated 10) are what one is bought for: far
        // more than the best life, or accuracy, which anyone passes over.
        let levels = amulets.adds("Suffix IncreaseSocketedGemLevel", 10.0);
        assert!(levels > 2.0 * amulets.adds("Prefix IncreasedLife", 6.5));
        assert!(levels > 5.0 * amulets.adds("Prefix IncreasedAccuracy", 3.0));
    }

    #[test]
    fn the_daggers_table_is_sane() {
        let daggers = PaidFor::of("weapon.dagger").unwrap();
        for (kind, adds) in &daggers.kinds {
            assert!((0.0..12.0).contains(adds), "{kind}: {adds}");
        }
        // What the damage counts already counts for nothing by itself.
        assert!(daggers.by_dps() && !PaidFor::of("accessory.ring").unwrap().by_dps());
        for kind in [
            "Prefix LocalPhysicalDamagePercent",
            "Prefix PhysicalDamage",
            "Suffix IncreasedAttackSpeed",
        ] {
            assert_eq!(daggers.adds(kind, 6.0), 0.0, "{kind}");
        }
        // 400 physical damage per second asks many times what 200 does, and
        // levels of skills are paid for besides.
        let more = daggers.of_dps((400.0, 50.0)) - daggers.of_dps((200.0, 50.0));
        assert!(more > 5f64.ln(), "{more}");
        assert!(daggers.adds("Suffix IncreaseSocketedGemLevel", 10.0) > 1.0);
    }

    /// One listing to learn from.
    struct Seen {
        seller: String,
        mods: Vec<(String, f64)>,
        /// The kinds among them that an essence or an alloy put there.
        crafted: Vec<String>,
        /// The kinds among them that a weapon's damage counts already.
        hits: Vec<String>,
        /// The logarithm of its price.
        price: f64,
    }

    /// A kind met less often than this isn't told from the others.
    const OFTEN: usize = 5;
    /// How strongly each kind is held to the usual one, in listings.
    const HOLD: f64 = 0.83;
    /// What a kind adds before anything is seen of it.
    const USUAL: f64 = 0.6;
    /// The most one modifier may add at the best tier seen, unless its kind was
    /// met [`WELL_KNOWN`] times: a few odd sellers of a rare kind must not make
    /// every craft that can hit it look like a fortune. It cost next to nothing
    /// on the rings held back.
    const MOST: f64 = 1.5;
    /// From here on it isn't a few odd sellers any more. Levels of skills, on
    /// nearly half of the amulets, are worth far more than [`MOST`] to a
    /// buyer: held to it, amulets of unseen sellers were 6.2 times off, for 5.4
    /// (and 5.4 for 4.8 within the sample; rings the same either way).
    const WELL_KNOWN: usize = 60;

    /// Least squares, each kind held to [`USUAL`] and never below nothing, one
    /// kind at a time until it settles.
    fn fit(seen: &[&Seen]) -> PaidFor {
        let mut often: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
        for (kind, worth) in seen.iter().flat_map(|s| &s.mods) {
            let (n, best) = often.entry(kind).or_default();
            *n += 1;
            *best = best.max(share(*worth));
        }
        let kinds: Vec<&str> = often.keys().copied().collect();
        // Each kind's listings, and how much of it each has.
        let has: Vec<Vec<(usize, f64)>> = kinds
            .iter()
            .map(|k| {
                let of = |s: &&Seen| -> f64 {
                    let same = s.mods.iter().filter(|(kind, _)| kind == k);
                    same.map(|(_, w)| share(*w)).sum()
                };
                let all = seen.iter().map(of).enumerate();
                all.filter(|(_, x)| *x > 0.0).collect()
            })
            .collect();
        let n = seen.len() as f64;
        let mut start = 0.0;
        let mut adds = vec![0.0; kinds.len()];
        let mut left: Vec<f64> = seen.iter().map(|s| s.price).collect();
        for _ in 0..3000 {
            let by = left.iter().sum::<f64>() / n;
            start += by;
            left.iter_mut().for_each(|l| *l -= by);
            for (k, has) in has.iter().enumerate() {
                let xx: f64 = has.iter().map(|(_, x)| x * x).sum();
                let xy: f64 = has.iter().map(|(i, x)| x * (left[*i] + x * adds[k])).sum();
                let new = ((xy + HOLD * USUAL) / (xx + HOLD)).max(0.0);
                has.iter()
                    .for_each(|(i, x)| left[*i] -= x * (new - adds[k]));
                adds[k] = new;
            }
        }
        // A kind that mostly comes from an essence goes by the usual one. Such
        // a mod is put on for a few Exalted Orbs, and people do it to rings
        // that are good already: the first table learned had it that a 7
        // Exalted Orb essence for maximum Mana makes any ring ten times
        // dearer, and the advice for every ring was that essence.
        let crafted = |k: &str| {
            let n = seen.iter().filter(|s| s.crafted.iter().any(|c| c == k));
            n.count() * 2 > often[k].0
        };
        // And a mod the game's files don't have has no families to go by.
        let told = |k: &str| often[k].0 >= OFTEN && !k.ends_with(' ') && !crafted(k);
        let kinds = kinds.iter().zip(adds).filter(|(k, _)| told(k));
        let hits = seen.iter().flat_map(|s| &s.hits).map(|k| (k.clone(), 0.0));
        PaidFor {
            start,
            other: USUAL,
            kinds: kinds
                .map(|(k, adds)| {
                    let (n, best) = often[k];
                    let most = if n < WELL_KNOWN { MOST / best } else { adds };
                    (k.to_string(), adds.min(most))
                })
                .chain(hits)
                .collect(),
            ..PaidFor::default()
        }
    }

    impl PaidFor {
        fn says(&self, mods: &[(String, f64)]) -> f64 {
            self.start + mods.iter().map(|(k, w)| self.adds(k, *w)).sum::<f64>()
        }

        /// Its height and steepness set by listings of ordinary price checks.
        /// The sample has as many dear rings as cheap ones, by design, so it
        /// can tell which is dearer but not by how much.
        fn set_by(mut self, seen: &[&Seen]) -> PaidFor {
            let n = seen.len() as f64;
            let at: Vec<(f64, f64)> = seen
                .iter()
                .map(|s| (self.says(&s.mods) - self.start, s.price))
                .collect();
            let mean = |f: fn(&(f64, f64)) -> f64| at.iter().map(f).sum::<f64>() / n;
            let (mx, my) = (mean(|a| a.0), mean(|a| a.1));
            let xy: f64 = at.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
            let xx: f64 = at.iter().map(|(x, _)| (x - mx).powi(2)).sum();
            let steep = xy / xx;
            self.start = my - steep * mx;
            self.other *= steep;
            self.kinds.values_mut().for_each(|a| *a *= steep);
            self
        }
    }

    /// Made-up rings: it finds what is paid for, and what isn't.
    #[test]
    fn learning_finds_what_is_paid_for() {
        let seen: Vec<Seen> = (0..200)
            .map(|i| {
                let has = |every: usize| i % every == 0;
                let mut mods = vec![("Filler".to_owned(), 6.0)];
                let mut price = 1.0 + f64::from(u8::from(has(7))) * 0.3;
                if has(2) {
                    mods.push(("Paid".into(), 6.0));
                    price += 1.2;
                }
                if has(3) {
                    mods.push(("Spoils".into(), 6.0));
                    price -= 0.5;
                }
                if i < 3 {
                    mods.push(("Rare".into(), 6.0));
                }
                if i % 5 == 0 {
                    mods.push(("Essence".into(), 6.0));
                    price += 3.0;
                }
                let crafted = if i % 5 == 0 {
                    vec!["Essence".into()]
                } else {
                    Vec::new()
                };
                Seen {
                    seller: String::new(),
                    hits: Vec::new(),
                    crafted,
                    mods,
                    price,
                }
            })
            .collect();
        let found = fit(&seen.iter().collect::<Vec<_>>());
        assert!((1.0..1.4).contains(&found.kinds["Paid"]), "{found:?}");
        assert_eq!(found.kinds["Spoils"], 0.0);
        assert!(!found.kinds.contains_key("Rare"), "too few to tell");
        assert!(!found.kinds.contains_key("Essence"), "anyone can add it");
        // Twice as steep and dearer by one.
        let dearer: Vec<Seen> = seen
            .iter()
            .map(|s| Seen {
                seller: String::new(),
                mods: s.mods.clone(),
                crafted: Vec::new(),
                hits: Vec::new(),
                price: found.says(&s.mods) * 2.0 + 1.0,
            })
            .collect();
        let set = found.clone().set_by(&dearer.iter().collect::<Vec<_>>());
        assert!((set.kinds["Paid"] - 2.0 * found.kinds["Paid"]).abs() < 1e-6);
        assert!((set.other - 2.0 * found.other).abs() < 1e-6);
    }

    /// Makes a table from a collected sample, and says how well it does on
    /// listings of sellers it never saw. By hand:
    ///
    /// ```sh
    /// POE2_CRAFT_TABLES=craft.json POE2_CRAFT_COE=data.json \
    ///   OBSERVED=<folder with sample.json and observed.jsonl> \
    ///   LEARN=accessory.ring LEARNED=$PWD/data/prices/accessory.ring.json \
    ///   SAYS="<when, and from what>" \
    ///   cargo test --release -p pricer-core --lib learns_what -- --ignored --nocapture
    /// ```
    ///
    /// The observed ones are the overlay's own price checks, a check at a time:
    /// each check is priced with the height and steepness the other checks
    /// give. Splitting one check's listings between learning and testing would
    /// flatter it, since they are all alike.
    #[test]
    #[ignore = "needs the app's tables, a collected sample and the kept listings"]
    fn learns_what_is_paid_for() {
        use crate::craft::advisor::Bench;
        use crate::craft::listings::{Listed, item, tests::tables};
        use crate::craft::pool::ItemMod;
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let (category, dir) = (var("LEARN"), var("OBSERVED"));
        let kit = tables();
        let read = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        let sample: crate::backtest::Sample = serde_json::from_str(&read("sample.json")).unwrap();
        let rates = sample.rates.unwrap();
        let seen = |e: crate::backtest::Entry| -> Option<Seen> {
            let price = crate::shop::asked(e.result.listing.price.as_ref()?, &rates)?;
            let seller = e.result.listing.account.name.clone();
            let listed = Listed {
                id: e.result.id,
                category: e.category,
                item: e.result.item,
                exalted: price,
            };
            if listed.category != category {
                return None;
            }
            let item = item(&listed, &kit)?;
            let text = crate::backtest::game_text(&listed.category, &listed.item)?;
            let (s, pool) = kit.open(&crate::parse(&text).ok()?).ok()?;
            let bench = Bench::new(&kit, &s, &pool);
            // The trade site doesn't mark them, so by the essences' own list.
            let essences: Vec<&String> = kit
                .coe
                .essences
                .iter()
                .flat_map(|e| kit.coe.essence_mods(e, &s.base.id))
                .collect();
            let from_one = |m: &&ItemMod| {
                let rolls = |id: &String| bench.entries.iter().any(|e| e.m.id == *id);
                m.id.as_ref()
                    .is_some_and(|id| essences.contains(&id) && !rolls(id))
            };
            // A weapon's damage in place of the modifiers it comes from.
            let mut mods = Vec::new();
            let mut hits = Vec::new();
            if let Some(dps) = bench.dps(&item, None) {
                mods.push((PDPS.to_owned(), dps_worth(dps.0)));
                mods.push((EDPS.to_owned(), dps_worth(dps.1)));
            }
            for m in &item.mods {
                let (kind, worth) = bench.kind_of(m);
                if item.weapon.is_some() && bench.hits(m).any() {
                    hits.push(kind);
                } else {
                    mods.push((kind, worth));
                }
            }
            Some(Seen {
                seller,
                hits,
                crafted: item
                    .mods
                    .iter()
                    .filter(from_one)
                    .map(|m| bench.kind_of(m).0)
                    .collect(),
                mods,
                price: price.max(0.5).ln(),
            })
        };
        let sample: Vec<Seen> = sample.entries.into_iter().filter_map(seen).collect();
        let mut checks: Vec<Vec<Seen>> = Vec::new();
        for line in read("observed.jsonl").lines() {
            let Some(one) = seen(serde_json::from_str(line).unwrap()) else {
                continue;
            };
            // One check's listings come cheapest first: a fall begins another's.
            match checks.last_mut() {
                Some(c) if c.last().unwrap().price <= one.price + 0.22 => c.push(one),
                _ => checks.push(vec![one]),
            }
        }
        for c in &mut checks {
            c.retain(|o| sample.iter().all(|s| s.seller != o.seller));
        }
        checks.retain(|c| !c.is_empty());
        let learned = fit(&sample.iter().collect::<Vec<_>>());
        let (mut off, mut near, mut n) = (0.0, 0, 0);
        for (i, check) in checks.iter().enumerate() {
            let apart = |s: &&Seen| check.iter().all(|c| c.seller != s.seller);
            let others = checks.iter().enumerate().filter(|(j, _)| *j != i);
            let others: Vec<&Seen> = others.flat_map(|(_, c)| c).filter(apart).collect();
            let table = learned.clone().set_by(&others);
            for s in check {
                let by = (table.says(&s.mods) - s.price).abs();
                off += by;
                near += usize::from(by < std::f64::consts::LN_2);
                n += 1;
            }
        }
        println!(
            "{} listings learned from; {n} of {} checks priced: {}% within half to double, \
             {:.1} times off on average",
            sample.len(),
            checks.len(),
            100 * near / n,
            (off / n as f64).exp()
        );
        let all: Vec<&Seen> = checks.iter().flatten().collect();
        let mut table = learned.set_by(&all);
        let round = |x: &mut f64| *x = (*x * 100.0).round() / 100.0;
        round(&mut table.start);
        round(&mut table.other);
        table.kinds.values_mut().for_each(round);
        table.category = category;
        table.learned = var("SAYS");
        let json = serde_json::to_string_pretty(&table).unwrap();
        std::fs::write(var("LEARNED"), json + "\n").unwrap();
    }
}
