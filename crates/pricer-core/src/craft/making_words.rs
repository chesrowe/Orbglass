//! The planner's answer (`making.rs`) in words: what to do now as numbered
//! steps, what may come of it, and the names of what was asked for. The
//! same kind of steps as the advisor's (`advisor_words.rs`).

use super::abyss::Bone;
use super::advisor::{Bench, Costs, Use};
use super::advisor_words::{self as words, Picture, Step};
use super::forge::Material;
use super::kit::Kit;
use super::making::{Branch, Goal, Next, Way};
use super::orbs::{self, Rarity};
use super::pool::Entry;
use super::session::Session;
use super::{Affix, ModDef};

/// How many results are listed: the likeliest of those that help, and what
/// else there is.
const LISTED: usize = 6;

/// A modifier as the player picks it: "+(10-20) to Chaos Resistance".
pub fn line(m: &ModDef, kit: &Kit) -> String {
    let lines = orbs::range_lines(m, &kit.descriptions);
    if lines.is_empty() {
        m.name.clone()
    } else {
        lines.join(", ")
    }
}

/// Where a modifier stands or comes from: "tier 2", or what adds it.
pub fn origin(m: &ModDef, entries: &[Entry], kit: &Kit) -> String {
    use super::coe::ModKind;
    if entries.iter().any(|e| e.m.id == m.id) {
        return format!("tier {}", orbs::tier(m, entries));
    }
    if matches!(
        kit.coe.kind_of(&m.id),
        ModKind::Desecrated { .. } | ModKind::Otherworldly
    ) {
        return "desecrated".into();
    }
    let essence = kit
        .coe
        .essences
        .iter()
        .any(|e| e.mods.values().flatten().any(|id| *id == m.id));
    if essence {
        "from an essence".into()
    } else {
        "Bloodforged".into()
    }
}

/// What the wanted modifiers at these places read, one after the other.
fn named(which: &[usize], goal: &Goal, kit: &Kit) -> String {
    which
        .iter()
        .filter_map(|&i| kit.find(&goal.wanted[i].least))
        .map(|m| line(m, kit))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// One thing the next step may lead to.
#[derive(Debug, Clone, PartialEq)]
pub struct Might {
    /// It brings the item nearer to done.
    pub good: bool,
    /// It throws something back. Neither good nor bad: the plan just goes on.
    pub bad: bool,
    pub share: f64,
    pub what: String,
    /// What to do then, in a few words.
    pub then: String,
}

fn then(next: &Next, now: &Next, kit: &Kit) -> String {
    match next {
        Next::Done => "that's it, all done".into(),
        Next::Restart => "start over".into(),
        Next::Do(_) if next == now => "do the same again".into(),
        Next::Do(m) => match &m.what {
            Use::Reveal => "Well of Souls".into(),
            Use::Bench => "Reforging Bench".into(),
            _ => format!("next: {}", words::short_name(m, &kit.data)),
        },
    }
}

/// What may come of the next step, what helps first.
pub fn mights(way: &Way, goal: &Goal, kit: &Kit) -> Vec<Might> {
    let good = |b: &Branch| !b.gains.is_empty() || b.then == Next::Done;
    let mut out: Vec<Might> = way
        .branches
        .iter()
        .map(|b| {
            let got = named(&b.gains, goal, kit);
            let lost = named(&b.loses, goal, kit);
            let what = match (got.is_empty(), lost.is_empty()) {
                (false, true) => got,
                (false, false) => format!("{got}, but {lost} is lost"),
                (true, false) => format!("{lost} is lost"),
                (true, true) if matches!(b.then, Next::Do(_)) && b.then != way.next => {
                    // An annulled junk modifier, a Regal that added nothing
                    // wanted: the plan goes on.
                    "Not one you want, but nothing lost".into()
                }
                (true, true) => "None of what you want".into(),
            };
            Might {
                good: good(b),
                bad: !good(b) && (!b.loses.is_empty() || b.then == Next::Restart),
                share: b.share,
                what,
                then: then(&b.then, &way.next, kit),
            }
        })
        .collect();
    // The likeliest come first within each; the rest of a long list would
    // only be read by nobody.
    out.sort_by_key(|m| !m.good);
    out.truncate(LISTED);
    out
}

/// The item levels a base to buy may have, in words. `least` is what the
/// wanted modifiers were asked for at. Some of what the plan uses works on
/// low items only (Gnawed bones and plain Forgemarks: level 64 at most), and
/// "or more" sent the player to a base the plan then couldn't be followed on.
fn levels(least: u32, uses: &[(String, f64)], kit: &Kit) -> String {
    let most = uses
        .iter()
        .filter_map(|(name, _)| kit.data.currencies.iter().find(|c| c.name == *name))
        .filter_map(|c| {
            Bone::from_id(&c.id)
                .and_then(Bone::max_item_level)
                .or_else(|| Material::from_id(&c.id).and_then(Material::max_item_level))
        })
        .min();
    match most {
        None => format!("{least} or more"),
        // (Never under `least`: the plan was made at that level.)
        Some(most) if most <= least => least.to_string(),
        Some(most) => format!("{least} to {most}"),
    }
}

/// What to do now, step by step. `in_hand`: the player has an item on the
/// way; else a Normal base is bought first. `key`: the price check hotkey.
#[allow(clippy::too_many_arguments)]
pub fn steps(
    way: &Way,
    goal: &Goal,
    session: &Session,
    bench: &Bench,
    kit: &Kit,
    costs: &Costs,
    base_cost: f64,
    in_hand: bool,
    key: &str,
) -> Vec<Step> {
    let item = words::noun(&goal.base.class);
    let (this, is) = words::this_is(&item);
    let buy = |again: bool| Step {
        picture: Picture::Item(goal.base.name.clone()),
        title: format!(
            "Get {} Normal {}",
            if again { "another" } else { "a" },
            goal.base.name
        ),
        note: format!(
            "White, without modifiers, item level {}: from your stash or the trade site.",
            levels(goal.item_level, &way.uses, kit)
        ),
        cost: Some(base_cost),
    };
    let look = |title: String, note: &str| Step {
        picture: Picture::Look,
        title,
        note: note.into(),
        cost: None,
    };
    let mut out = Vec::new();
    match &way.next {
        Next::Done => out.push(Step {
            picture: Picture::Sell,
            title: format!("The {item} {is} done"),
            note: "It has everything you asked for.".into(),
            cost: None,
        }),
        Next::Restart => {
            out.push(Step {
                picture: Picture::Sell,
                title: format!("Put {this} {item} aside"),
                note: "Fixing it costs more than starting over. Sell it if someone wants it."
                    .into(),
                cost: None,
            });
            out.push(buy(true));
            out.push(look(
                format!("Hover the new {item} and press your price check key ({key})"),
                "The app shows what to use on it.",
            ));
        }
        Next::Do(m) => {
            if !in_hand && session.item.rarity == Rarity::Normal {
                out.push(buy(false));
            }
            let hoped = named(&hoped(way), goal, kit);
            let pick = (!hoped.is_empty()).then(|| hoped.clone());
            let mut craft = words::craft_steps(m, session, bench, kit, costs, pick);
            out.append(&mut craft);
            // Again and again with the same orb: said once, so the player
            // needn't bring the item here after each.
            let again: f64 = way
                .branches
                .iter()
                .filter(|b| b.then == way.next)
                .map(|b| b.share)
                .sum();
            if again >= 0.3 && !hoped.is_empty() {
                out.push(Step {
                    picture: Picture::Again,
                    title: "Do it again until you see one you want".into(),
                    note: format!("Stop as soon as this comes up: {hoped}."),
                    cost: None,
                });
            }
            out.push(look(
                format!("Hover the {item} and press your price check key ({key})"),
                "The app reads what you rolled and shows the next step here.",
            ));
        }
    }
    out
}

/// The wanted modifiers the next step can add, the likeliest first.
fn hoped(way: &Way) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for i in way.branches.iter().flat_map(|b| &b.gains) {
        if !out.contains(i) {
            out.push(*i);
        }
    }
    out
}

/// The way in a few words, for the list of others: what sets it apart is
/// what it spends the most on.
pub fn name(way: &Way) -> String {
    let mut names = way
        .uses
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| !n.starts_with("Omen "));
    match (names.next(), names.next()) {
        (Some(a), Some(b)) => format!("Mostly {a}, then {b}"),
        (Some(a), None) => format!("Only {a}"),
        _ => "A new base".into(),
    }
}

/// How many of something is used on average, for the shopping list: whole
/// ones from one on, "now and then" under it.
pub fn how_many(n: f64, name: &str) -> String {
    match n.round() {
        _ if n < 0.95 => format!("perhaps one {name}"),
        1.0 => format!("about 1 {name}"),
        many => format!("about {many} {}", several(name)),
    }
}

/// "Orbs of Alchemy", "Exalted Orbs": the game's names for more than one.
fn several(name: &str) -> String {
    let (what, of) = match name.split_once(" of ") {
        Some((what, of)) => (what, format!(" of {of}")),
        None => (name, String::new()),
    };
    let end = match what {
        w if w.ends_with("ss") => "es",
        // Gloves and boots are several already.
        w if w.ends_with('s') => "",
        _ => "s",
    };
    format!("{what}{end}{of}")
}

/// The side's name for a heading.
pub fn heading(side: Affix) -> &'static str {
    match side {
        Affix::Prefix => "Prefixes",
        Affix::Suffix => "Suffixes",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft::advisor::tests::{costs, kit, session};
    use crate::craft::making::tests::{goal, make};
    use crate::craft::making::{self};

    #[test]
    fn the_steps_buy_a_base_and_say_what_to_stop_at() {
        let kit = kit(&[("Life1", 100), ("Chaos1", 100), ("Kill1", 300)]);
        let g = goal(&kit, &["Chaos1"]);
        let c = costs(&[("Orb of Transmutation", 1.0), ("Chaos Orb", 1.0)]);
        let told = |s: &Session, in_hand: bool| {
            let way = make(&kit, &g, s, &c, 50.0).unwrap().remove(0);
            let pool = kit.pool(&g.base);
            let bench = making::bench(&kit, &pool, &g, s);
            let steps = steps(&way, &g, s, &bench, &kit, &c, 50.0, in_hand, "Ctrl+D");
            let titles: Vec<String> = steps.iter().map(|s| s.title.clone()).collect();
            (titles, mights(&way, &g, &kit))
        };
        let (titles, mights) = told(&session(&kit, Rarity::Normal, &[]), false);
        assert_eq!(
            titles,
            [
                "Get a Normal Iron Ring",
                "Use an Orb of Transmutation on the ring",
                "Hover the ring and press your price check key (Ctrl+D)",
            ]
        );
        assert_eq!(mights[0].what, "+(10-20) to Chaos Resistance");
        assert!(mights[0].good && (mights[0].share - 0.2).abs() < 1e-9);
        assert_eq!(mights[0].then, "that's it, all done");
        assert_eq!(mights[1].then, "start over");
        // A Rare one in hand: the same orb until it comes up.
        let (titles, mights) = told(&session(&kit, Rarity::Rare, &["Kill1"]), true);
        assert_eq!(
            titles,
            [
                "Use a Chaos Orb on the ring",
                "Do it again until you see one you want",
                "Hover the ring and press your price check key (Ctrl+D)",
            ]
        );
        assert_eq!(mights[1].then, "do the same again");
        let (titles, _) = told(&session(&kit, Rarity::Rare, &["Chaos1"]), true);
        assert_eq!(titles, ["The ring is done"]);
    }

    /// Gnawed bones work on items of level 64 at most: a plan that uses one
    /// must not send the player to buy a base of "item level 60 or more".
    #[test]
    fn a_base_for_low_level_currency_is_bought_low_enough() {
        let mut kit = kit(&[("Chaos1", 100)]);
        let currency = |id: &str, name: &str| crate::craft::CurrencyDef {
            id: id.into(),
            name: name.into(),
            text: String::new(),
        };
        kit.data.currencies = vec![
            currency(
                "Metadata/Items/Currency/AbyssalBenchTicketJewelleryLow",
                "Gnawed Collarbone",
            ),
            currency(
                "Metadata/Items/Currency/AbyssalBenchTicketJewellery",
                "Preserved Collarbone",
            ),
        ];
        let uses = |names: &[&str]| -> Vec<(String, f64)> {
            names.iter().map(|n| ((*n).to_owned(), 1.0)).collect()
        };
        assert_eq!(
            levels(60, &uses(&["Preserved Collarbone"]), &kit),
            "60 or more"
        );
        assert_eq!(
            levels(60, &uses(&["Regal Orb", "Gnawed Collarbone"]), &kit),
            "60 to 64"
        );
        assert_eq!(levels(64, &uses(&["Gnawed Collarbone"]), &kit), "64");
    }

    #[test]
    fn a_shopping_list_counts_whole_orbs() {
        assert_eq!(how_many(12.4, "Chaos Orb"), "about 12 Chaos Orbs");
        assert_eq!(how_many(33.0, "Orb of Alchemy"), "about 33 Orbs of Alchemy");
        assert_eq!(how_many(1.2, "Regal Orb"), "about 1 Regal Orb");
        assert_eq!(how_many(0.3, "Regal Orb"), "perhaps one Regal Orb");
        assert_eq!(how_many(2.0, "Vaal Cuirass"), "about 2 Vaal Cuirasses");
    }
}
