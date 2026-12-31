//! Prices learned from every listing the trade site has shown lately, not only
//! from what each search came to.
//!
//! A search brings ten to fifty items, each with its modifiers and its price.
//! Until 2026-12-29 the crafting advisor kept one number of all that, what the
//! item searched for sells for, and guessed the price of everything a craft can
//! make from three such numbers (Ches: "crafting off such small samples has to
//! be contributing to the inaccurate prices"). The listings cost nothing more:
//! they are here already, those of the ordinary price checks too.
//!
//! [`Model`] is a Gaussian process, in plain words: an item is worth what its
//! rating says, put right by the listings that share modifiers with it, the
//! more the more they share. It was picked, with its constants, on 877 real
//! listings the overlay's own checks had kept (Ches's, 2026-12-19 to 29), each
//! check's priced from the checks before it:
//!
//! | priced from | within half to double | times off on average |
//! |---|---|---|
//! | one number a search, the last 3 | 25% | 8.2 |
//! | their listings, by this | 36% | 6.3 |
//! | the listings of the last 20 | 35% | 5.3 |
//!
//! (`how_well_listings_tell_prices` below prints it.)
//!
//! So it is better, and still far from sure: what someone asks for a rare hangs
//! on more than its modifiers' ratings. A search for the very item always goes
//! before it ([`super::advisor::Market::own_price`]).

use super::advisor::{Good, Look};
use super::kit::Kit;
use crate::trade::{FetchedItem, ModInfo, ModText};

/// A rare on sale, as some search of the app's found it.
#[derive(Debug, Clone)]
pub struct Listed {
    /// The trade site's name for the listing: one seen twice counts once.
    pub id: String,
    /// The trade category it was searched in (`accessory.ring`).
    pub category: String,
    pub item: FetchedItem,
    /// Its price in Exalted Orbs.
    pub exalted: f64,
}

/// How many listings a price rests on at most, those most like the item in
/// hand: more made no difference on the real ones, and each is gone through
/// for every item a craft might make.
pub const MOST: usize = 100;

/// A listed item as the simulator has one, or `None` for what it can't read.
/// By the same text a copy from the game is read from, so the two can't
/// differ.
pub fn item(listed: &Listed, kit: &Kit) -> Option<super::orbs::CraftItem> {
    let told = told_apart(&listed.item, kit);
    let text = crate::backtest::game_text(&listed.category, &told)?;
    let parsed = crate::parse(&text).ok()?;
    super::item::from_parsed(&parsed, &kit.data, &kit.coe, &kit.descriptions)
        .ok()
        .map(|(item, _)| item)
}

/// The listing with a line of its own for each modifier.
///
/// The site adds up what two modifiers give the same stat: a dagger with both
/// 80% increased Physical Damage and the hybrid of 24% and Accuracy shows
/// "104%", naming both. Left so, one of them is read with a roll the game
/// doesn't have and the other not at all; it was so for 4 in 10 helmets and 1 in
/// 11 daggers. How the sum was made up can't be known, so each is taken to have
/// rolled equally well, which is never far off: their ranges are narrow.
fn told_apart(item: &FetchedItem, kit: &Kit) -> FetchedItem {
    let mut item = item.clone();
    let named = kit.data.bases.iter().filter(|b| b.name == item.base_type);
    let ids = named.map(|b| kit.coe.mods_of(&b.id));
    let Some(ids) = ids.into_iter().find(|ids| !ids.is_empty()) else {
        return item;
    };
    for mods in [
        &mut item.explicit_mods,
        &mut item.fractured_mods,
        &mut item.desecrated_mods,
        &mut item.crafted_mods,
    ] {
        *mods = std::mem::take(mods)
            .into_iter()
            .flat_map(|m| parts(&m, ids, kit).unwrap_or_else(|| vec![m]))
            .collect();
    }
    item
}

/// A line's words with a `#` for each number, and the numbers. A plus stays
/// with the words, so that a line made of them again has it.
fn template(line: &str) -> (String, Vec<f64>) {
    let (mut words, mut at) = (String::new(), 0);
    let numbers = crate::numbers::numbers(line);
    for n in &numbers {
        words += &line[at..n.start];
        words += if line[n.start..].starts_with('+') {
            "+#"
        } else {
            "#"
        };
        at = n.end;
    }
    words += &line[at..];
    (words, numbers.iter().map(|n| n.value).collect())
}

/// A line several modifiers add up to, as one line of each. `None` for any
/// other, and for a sum the game's ranges can't make (an older patch's).
fn parts(m: &ModText, ids: &[(String, u32)], kit: &Kit) -> Option<Vec<ModText>> {
    let ModText::Rich { description, mods } = m else {
        return None;
    };
    if mods.len() < 2 {
        return None;
    }
    let line = crate::trade::plain_text(description);
    let (words, total) = template(&line);
    if total.is_empty() || total.iter().any(|t| t.fract() != 0.0) {
        return None;
    }
    // The least and the most each of them gives this very line.
    let range = |info: &ModInfo| {
        let side = match info.tier.as_deref()?.as_bytes().first()? {
            b'P' => super::Affix::Prefix,
            b'S' => super::Affix::Suffix,
            _ => return None,
        };
        let defs = ids.iter().filter_map(|(id, _)| kit.find(id));
        defs.filter(|d| d.affix == side && d.name == info.name)
            .find_map(|d| {
                let rolled = |of: fn(&super::StatRange) -> i64| {
                    let values: Vec<i64> = d.stats.iter().map(of).collect();
                    let lines = super::orbs::lines_of(d, &values, &kit.descriptions);
                    let mut lines = lines.iter().map(|l| template(l));
                    lines.find(|(w, _)| *w == words).map(|(_, n)| n)
                };
                Some((rolled(|s| s.min.min(s.max))?, rolled(|s| s.min.max(s.max))?))
            })
    };
    let ranges = mods.iter().map(range).collect::<Option<Vec<_>>>()?;
    // Each modifier's numbers, the numbers of the line one after the other.
    let mut each = vec![Vec::new(); mods.len()];
    for (n, &total) in total.iter().enumerate() {
        let sum = |r: &[(Vec<f64>, Vec<f64>)]| -> (f64, f64) {
            r.iter()
                .fold((0.0, 0.0), |s, r| (s.0 + r.0[n], s.1 + r.1[n]))
        };
        let (low, high) = sum(&ranges);
        if total < low || total > high {
            return None;
        }
        let good = if high > low {
            (total - low) / (high - low)
        } else {
            0.0
        };
        let mut left = total;
        for (i, (from, to)) in ranges.iter().enumerate() {
            let (rest_low, rest_high) = sum(&ranges[i + 1..]);
            // Whole numbers that still add up to what the line shows.
            let roll = (from[n] + good * (to[n] - from[n])).round();
            let roll = roll.max(left - rest_high).min(left - rest_low);
            each[i].push(roll);
            left -= roll;
        }
    }
    let one = |(info, rolls): (&ModInfo, Vec<f64>)| {
        let mut words = words.split('#');
        let mut line = words.next().unwrap_or_default().to_owned();
        for (roll, more) in rolls.iter().zip(words) {
            line += &format!("{roll}{more}");
        }
        ModText::Rich {
            description: line,
            mods: vec![info.clone()],
        }
    };
    Some(mods.iter().zip(each).map(one).collect())
}

// The constants that did best on the real listings; around them it hardly
// matters. Prices are natural logarithms here, so 0.7 is a factor of 2.

/// How far a whole kind of item (rings) may lie from the typical curve.
const KIND: f64 = 2.0;
/// How much one modifier may be worth more or less than its rating, per
/// (rating / 6) squared.
const MOD: f64 = 0.6 / 36.0;
/// How much an item may differ from what its modifiers say one by one: this
/// is what makes much the same items sell for much the same.
const TOGETHER: f64 = 2.0;
/// How alike "much the same" is: a good modifier (a rating of 6) more or less
/// leaves a third of it.
const ALIKE: f64 = 4.0;
/// How far one seller's price is from what such items go for.
const SELLER: f64 = 0.7;
/// The same for a price check's own answer, which weighed its sellers.
const CHECKED: f64 = 0.01;

/// See the module's own words.
#[derive(Debug, Clone)]
pub struct Model {
    looks: Vec<Look>,
    /// How much each says of an item it is like.
    says: Vec<f64>,
}

/// The modifiers two items share, by their ratings multiplied.
fn shared(a: &[Good], b: &[Good]) -> f64 {
    a.iter()
        .filter_map(|x| {
            let y = b.iter().find(|y| y.kind == x.kind)?;
            Some(x.worth * y.worth)
        })
        .sum()
}

/// How alike the prices of two items are thought to be.
fn alike(a: &Look, b: &Look) -> f64 {
    let (a, b) = (a.good(), b.good());
    let both = shared(a, b);
    let own = |x: &[Good]| x.iter().map(|g| g.worth * g.worth).sum::<f64>();
    let apart = (own(a) + own(b) - 2.0 * both).max(0.0);
    KIND + MOD * both + TOGETHER * (-apart / (2.0 * ALIKE * ALIKE)).exp()
}

/// How far apart two items are, for picking the listings most like one.
pub fn apart(a: &Look, b: &Look) -> f64 {
    a.missing_in(b) + b.missing_in(a)
}

impl Model {
    /// Learns from what price checks came to and from single listings, each as
    /// its look and how far the logarithm of its price is from the typical one.
    /// `None` when there is nothing to learn from, or it can't be solved.
    pub fn learn(checked: &[(Look, f64)], listed: &[(Look, f64)]) -> Option<Model> {
        let all = checked
            .iter()
            .map(|x| (x, CHECKED))
            .chain(listed.iter().map(|x| (x, SELLER)));
        let (known, noise): (Vec<&(Look, f64)>, Vec<f64>) = all.unzip();
        let n = known.len();
        if n == 0 {
            return None;
        }
        // Cholesky: the table of likenesses as a triangle times itself, then
        // the off-typical prices solved through it twice.
        let mut low = vec![vec![0.0; n]; n];
        for i in 0..n {
            for j in 0..=i {
                let own = if i == j { noise[i] } else { 0.0 };
                let done: f64 = (0..j).map(|k| low[i][k] * low[j][k]).sum();
                let left = alike(&known[i].0, &known[j].0) + own - done;
                low[i][j] = if i == j {
                    // The noise keeps it above 0, but for a rounding.
                    (left > 0.0).then(|| left.sqrt())?
                } else {
                    left / low[j][j]
                };
            }
        }
        let mut says: Vec<f64> = known.iter().map(|(_, off)| *off).collect();
        for i in 0..n {
            let done: f64 = (0..i).map(|k| low[i][k] * says[k]).sum();
            says[i] = (says[i] - done) / low[i][i];
        }
        for i in (0..n).rev() {
            let done: f64 = (i + 1..n).map(|k| low[k][i] * says[k]).sum();
            says[i] = (says[i] - done) / low[i][i];
        }
        Some(Model {
            looks: known.iter().map(|(look, _)| look.clone()).collect(),
            says,
        })
    }

    /// How far the logarithm of such an item's price is from the typical one.
    pub fn off(&self, look: &Look) -> f64 {
        let each = self.looks.iter().zip(&self.says);
        each.map(|(known, says)| says * alike(known, look)).sum()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::advisor::tests as with;
    use super::super::advisor::{Bench, Market};
    use super::*;
    use crate::craft::orbs::Rarity;
    use crate::craft::{Affix, BaseDef, CraftData, ModDef, StatRange, desc};

    /// A ring on sale, as the site sends one.
    fn ring(id: &str, mods: &[&str], exalted: f64) -> Listed {
        let words = |m: &str| match m {
            "Life1" => "+15 to maximum Life",
            "Mana1" => "+15 to maximum Mana",
            "Chaos1" => "+15 to Chaos Resistance",
            _ => "+15 Life gained on Kill",
        };
        let side = |m: &str| {
            if m == "Life1" || m == "Mana1" {
                "P1"
            } else {
                "S1"
            }
        };
        let explicit = mods.iter().map(|m| ModText::Rich {
            description: words(m).into(),
            mods: vec![ModInfo {
                name: (*m).into(),
                tier: Some(side(m).into()),
            }],
        });
        Listed {
            id: id.into(),
            category: "accessory.ring".into(),
            item: FetchedItem {
                name: "Dusk Loop".into(),
                type_line: "Iron Ring".into(),
                base_type: "Iron Ring".into(),
                ilvl: Some(80),
                rarity: Some("Rare".into()),
                explicit_mods: explicit.collect(),
                ..FetchedItem::default()
            },
            exalted,
        }
    }

    /// A dagger on sale whose damage two modifiers make up, as the site sends
    /// one: their sum on one line, and the hybrid's Accuracy further down.
    #[test]
    fn a_line_two_modifiers_add_up_to_is_told_apart() {
        let stat = |id: &str, min, max| StatRange {
            id: id.into(),
            min,
            max,
        };
        let def = |id: &str, name: &str, affix, stats| ModDef {
            id: id.into(),
            name: name.into(),
            affix,
            level: 1,
            families: vec![id.into()],
            stats,
            enchant: false,
        };
        let words = "description\n\t1 phys\n\t1\n\t\t# \"{0}% increased Physical Damage\"\n\
                     description\n\t1 acc\n\t1\n\t\t# \"{0:+d} to Accuracy Rating\"\n\
                     description\n\t1 crit\n\t1\n\t\t# \"{0:+d}% to Critical Damage Bonus\"\n";
        let mods = vec![
            def(
                "Pure",
                "Serrated",
                Affix::Prefix,
                vec![stat("phys", 65, 84)],
            ),
            def(
                "Hybrid",
                "Champion's",
                Affix::Prefix,
                vec![stat("phys", 25, 34), stat("acc", 98, 123)],
            ),
            def(
                "Crit",
                "of Ferocity",
                Affix::Suffix,
                vec![stat("crit", 20, 25)],
            ),
        ];
        let mut coe = crate::craft::coe::CoeData::default();
        coe.base_class.insert("Dagger1".into(), 1);
        let ids = mods.iter().map(|m| (m.id.clone(), 1)).collect();
        coe.class_mods.insert(1, ids);
        let kit = Kit::new(
            CraftData {
                mods,
                bases: vec![BaseDef {
                    id: "Dagger1".into(),
                    name: "Glass Shank".into(),
                    class: "Daggers".into(),
                    drop_level: 1,
                }],
                descriptions: desc::parse(words, |_| true),
                ..CraftData::default()
            },
            coe,
        );
        let line = |text: &str, of: &[(&str, &str)]| ModText::Rich {
            description: text.into(),
            mods: of
                .iter()
                .map(|(name, tier)| ModInfo {
                    name: (*name).into(),
                    tier: Some((*tier).into()),
                })
                .collect(),
        };
        let read = |phys: ModText| {
            let listed = Listed {
                id: "a".into(),
                category: "weapon.dagger".into(),
                item: FetchedItem {
                    name: "Grim Sever".into(),
                    type_line: "Glass Shank".into(),
                    base_type: "Glass Shank".into(),
                    ilvl: Some(80),
                    rarity: Some("Rare".into()),
                    explicit_mods: vec![
                        phys,
                        line("+22% to Critical Damage Bonus", &[("of Ferocity", "S1")]),
                        line(
                            "+110 to [Accuracy|Accuracy] Rating",
                            &[("Champion's", "P1")],
                        ),
                    ],
                    ..FetchedItem::default()
                },
                exalted: 1.0,
            };
            let item = item(&listed, &kit).unwrap();
            let told = item.mods.iter();
            told.map(|m| (m.id.clone().unwrap_or_default(), m.lines.join(", ")))
                .collect::<Vec<_>>()
        };
        let own = |id: &str, lines: &str| (id.to_owned(), lines.to_owned());
        let crit = own("Crit", "+22% to Critical Damage Bonus");
        // 90 is the least the two can give, 118 the most: 104 is halfway.
        let both = [("Champion's", "P1"), ("Serrated", "P1")];
        let got = read(line("104% increased [Physical] Damage", &both));
        let hybrid = "30% increased Physical Damage, +110 to Accuracy Rating";
        let pure = "74% increased Physical Damage";
        assert_eq!(
            got,
            [own("Hybrid", hybrid), own("Pure", pure), crit.clone()]
        );
        // The hybrid alone, its two lines apart.
        let got = read(line("30% increased [Physical] Damage", &both[..1]));
        assert_eq!(got, [own("Hybrid", hybrid), crit]);
        // A sum the two can't make stays as it was.
        let got = read(line("150% increased [Physical] Damage", &both));
        assert_eq!(got[0].0, "");
    }

    /// One modifier makes these rings dear, whatever its rating says. Twenty
    /// listings show it at once; one price a search could not.
    #[test]
    fn listings_show_which_modifier_is_paid_for() {
        let kit = with::kit(&[("Life1", 1), ("Chaos1", 1), ("Kill1", 1)]);
        let s = with::session(&kit, Rarity::Rare, &["Mana1", "Chaos1"]);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let mut listed = Vec::new();
        for i in 0..10 {
            listed.push(ring(
                &format!("a{i}"),
                &["Mana1", "Chaos1"],
                90.0 + f64::from(i),
            ));
            listed.push(ring(&format!("b{i}"), &["Mana1", "Kill1"], 2.0));
        }
        // Another kind of item says nothing of rings.
        let mut other = ring("c", &["Mana1", "Kill1"], 90_000.0);
        other.category = "accessory.amulet".into();
        listed.push(other);
        let look = |mods: &[&str]| bench.look(&with::session(&kit, Rarity::Rare, mods).item);
        let own = look(&["Mana1", "Chaos1"]);
        let mut market = Market::default();
        assert_eq!(market.learn_listings(&listed, &bench, &own), 20);
        let sells = |market: &Market, mods: &[&str]| market.curve().of(&look(mods));
        let dear = sells(&market, &["Mana1", "Chaos1"]);
        assert!((70.0..125.0).contains(&dear), "{dear}");
        let poor = sells(&market, &["Mana1", "Kill1"]);
        assert!((1.0..4.0).contains(&poor), "{poor}");
        assert_eq!(market.checks(), 0, "a listing is no price check");
        // The item's own search goes before all of them, and pulls the
        // others with it.
        let item = with::session(&kit, Rarity::Rare, &["Mana1", "Chaos1"]).item;
        market.learn_item(&item, own.clone(), Some(500.0));
        assert_eq!(market.price_of(&item, &own), 500.0);
        let near = sells(&market, &["Life1", "Chaos1"]);
        assert!(near > 300.0, "{near}");
        let near = sells(&market, &["Mana1", "Chaos1"]);
        assert!((499.0..501.0).contains(&near), "{near}");
        // With another good modifier on top it never sells for less, however
        // cheap most of the listings are, and without one never for more.
        let more = sells(&market, &["Mana1", "Chaos1", "Life1"]);
        assert!(more >= 500.0, "{more}");
        market.learn_item(&item, own.clone(), Some(1.0));
        let less = sells(&market, &["Chaos1"]);
        assert!(less <= 1.0, "{less}");
    }

    #[test]
    fn nothing_to_learn_from_is_no_model() {
        assert!(Model::learn(&[], &[]).is_none());
    }

    fn var(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
    }

    /// The app's own crafting tables, for the measurements run by hand.
    pub(in crate::craft) fn tables() -> Kit {
        let table = |name: &str| -> serde_json::Value {
            let text = std::fs::read_to_string(var(name)).unwrap();
            let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
            v["data"].take()
        };
        Kit::new(
            serde_json::from_value(table("POE2_CRAFT_TABLES")).unwrap(),
            serde_json::from_value(table("POE2_CRAFT_COE")).unwrap(),
        )
    }

    /// The app's tables, and the listings the overlay kept from its own checks
    /// (`<cache>/backtest/observed`), a check at a time. For the measurements
    /// below, run by hand after touching the constants:
    ///
    /// ```sh
    /// POE2_CRAFT_TABLES=craft.json POE2_CRAFT_COE=data.json OBSERVED=<folder> \
    ///   cargo test -p pricer-core --lib how_ -- --ignored --nocapture
    /// ```
    fn kept() -> (Kit, Vec<Vec<Listed>>) {
        let read = |path: String| std::fs::read_to_string(path).unwrap();
        let kit = tables();
        let dir = var("OBSERVED");
        let sample: crate::backtest::Sample =
            serde_json::from_str(&read(format!("{dir}/sample.json"))).unwrap();
        let rates = sample.rates.unwrap();
        // One check's listings come cheapest first: a fall begins another's.
        let mut checks: Vec<Vec<Listed>> = Vec::new();
        for line in read(format!("{dir}/observed.jsonl")).lines() {
            let e: crate::backtest::Entry = serde_json::from_str(line).unwrap();
            let price = e.result.listing.price.as_ref();
            let Some(exalted) = price.and_then(|p| crate::shop::asked(p, &rates)) else {
                continue;
            };
            let one = Listed {
                id: e.result.id,
                category: e.category,
                item: e.result.item,
                exalted,
            };
            match checks.last_mut() {
                Some(c)
                    if c[0].category == one.category
                        && c.last().unwrap().exalted * 0.8 <= exalted =>
                {
                    c.push(one);
                }
                _ => checks.push(vec![one]),
            }
        }
        (kit, checks)
    }

    /// How well prices are told: each check's, from those of the checks before
    /// it.
    #[test]
    #[ignore = "needs the app's tables and the listings it kept"]
    fn how_well_listings_tell_prices() {
        let (kit, checks) = kept();
        for back in [3, 20] {
            let mut misses: [Vec<f64>; 2] = Default::default();
            for (i, check) in checks.iter().enumerate().filter(|(_, c)| c.len() >= 4) {
                let kind = &check[0].category;
                let before: Vec<&Vec<Listed>> = checks[..i]
                    .iter()
                    .rev()
                    .filter(|c| c[0].category == *kind && c.len() >= 4)
                    .take(back)
                    .collect();
                let middle = |c: &[Listed]| c[c.len() / 2].clone();
                let of = |l: &Listed| {
                    let text = crate::backtest::game_text(&l.category, &l.item)?;
                    kit.open(&crate::parse(&text).ok()?).ok()
                };
                let Some((s, pool)) = of(&middle(check)) else {
                    continue;
                };
                if before.is_empty() {
                    continue;
                }
                let bench = Bench::new(&kit, &s, &pool);
                // One number a search, as it was; and every listing.
                let mut one = Market::default();
                for c in &before {
                    let m = middle(c);
                    if let Some(item) = item(&m, &kit) {
                        one.learn_item(&item, bench.look(&item), Some(m.exalted));
                    }
                }
                let mut all = Market::default();
                let listed: Vec<Listed> = before.into_iter().flatten().cloned().collect();
                all.learn_listings(&listed, &bench, &bench.look(&s.item));
                for (market, misses) in [&one, &all].into_iter().zip(&mut misses) {
                    let curve = market.curve();
                    for l in check {
                        let Some(item) = item(l, &kit) else { continue };
                        let says = curve.of(&bench.look(&item)).max(0.5);
                        misses.push((says / l.exalted.max(0.5)).ln().abs());
                    }
                }
            }
            for (name, m) in ["one number a search", "every listing"].iter().zip(misses) {
                let n = m.len() as f64;
                println!(
                    "{name}, the last {back}: {n} priced, {:.0}% within half to double, \
                     {:.1} times off on average",
                    m.iter().filter(|x| **x < 2f64.ln()).count() as f64 / n * 100.0,
                    (m.iter().sum::<f64>() / n).exp()
                );
            }
        }
    }

    /// What [`super::super::advisor::Proven`] counts on: how far under a
    /// search's price an item with all it was searched for sells, and how far
    /// under the model's estimate one nobody searched for does.
    #[test]
    #[ignore = "needs the app's tables and the listings it kept"]
    fn how_low_the_low_end_has_to_be() {
        let (kit, checks) = kept();
        let mut shares: [(&str, Vec<f64>); 4] = [
            ("has all of it", Vec::new()),
            ("a tier less", Vec::new()),
            ("half a good modifier less", Vec::new()),
            ("by the model", Vec::new()),
        ];
        let many = || checks.iter().enumerate().filter(|(_, c)| c.len() >= 4);
        for (i, check) in many() {
            let middle = &check[check.len() / 2];
            let text = crate::backtest::game_text(&middle.category, &middle.item);
            let parsed = text.and_then(|t| crate::parse(&t).ok());
            let Some((s, pool)) = parsed.and_then(|p| kit.open(&p).ok()) else {
                continue;
            };
            let bench = Bench::new(&kit, &s, &pool);
            let look = |l: &Listed| Some(bench.look(&item(l, &kit)?));
            let same_kind = |c: &[Listed]| c[0].category == middle.category;
            let mut market = Market::default();
            let before = checks[..i].iter().rev().filter(|c| same_kind(c));
            let before: Vec<Listed> = before.take(20).flatten().cloned().collect();
            if market.learn_listings(&before, &bench, &bench.look(&s.item)) > 0 {
                let curve = market.curve();
                for l in check {
                    let Some(look) = look(l) else { continue };
                    shares[3].1.push(l.exalted / curve.of(&look).max(0.5));
                }
            }
            // What was searched for isn't kept: it is what every answer has.
            let found: Vec<Look> = check.iter().filter_map(look).collect();
            let has = |l: &Look, g: &Good| {
                let it = l.good().iter().find(|o| o.kind == g.kind);
                it.map_or(0.0, |o| o.worth)
            };
            let wanted: Vec<Good> = found.first().map_or(Vec::new(), |first| {
                let all = |g: &&Good| found.iter().all(|l| has(l, g) >= g.worth * 0.75);
                first.good().iter().filter(all).copied().collect()
            });
            if wanted.len() < 2 {
                continue;
            }
            let price = check[check.len() / 4].exalted;
            for (_, other) in many().filter(|(j, c)| *j != i && same_kind(c)) {
                for l in other {
                    let Some(look) = look(l) else { continue };
                    let lacks: f64 = wanted
                        .iter()
                        .map(|g| (g.worth - has(&look, g)).max(0.0))
                        .sum();
                    let at = match lacks {
                        x if x <= 0.0 => 0,
                        x if x <= super::super::advisor::A_TIER => 1,
                        x if x <= 3.0 => 2,
                        _ => continue,
                    };
                    shares[at].1.push(l.exalted / price);
                }
            }
        }
        for (name, mut v) in shares {
            v.sort_by(f64::total_cmp);
            let at = |share: f64| v[((v.len() - 1) as f64 * share) as usize];
            println!(
                "{name}: {} listings, 1 in 10 under {:.2} of it, 1 in 5 under {:.2}, half under {:.2}",
                v.len(),
                at(0.1),
                at(0.2),
                at(0.5)
            );
        }
    }
}
