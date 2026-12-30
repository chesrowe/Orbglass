//! The advisor's answer in words: a craft as numbered steps, and what its
//! first step might give.
//!
//! Ches's ask (2026-12-26): "very clear, simple laid out steps", such as
//! "activate this omen, and then use this orb". So a step is one thing the
//! player does with one thing in hand, in the order the game needs them:
//! omens first, for they only change what is used after them. A step says
//! what it does in a sentence, for someone new to crafting.
//!
//! The steps end where the player has rolled something: what to do next
//! hangs on what came up, so the plan for after it is not written out as if
//! it were known. The price check key brings the item back as it is then,
//! and the advisor is asked again.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::abyss::BoneTier;
use super::advisor::{Advice, Bench, Costs, Market, Move, Proven, Run, Then, Use};
use super::forge::Mark;
use super::kit::Kit;
use super::omens::OmenKind;
use super::orbs::{self, CraftItem, OrbKind, Rarity};
use super::pool::ItemMod;
use super::session::{BoneTakes, Session, omen_name};
use super::{Affix, CraftData};
use crate::quick;

/// The picture beside a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    /// The item of this name (an orb, an omen...).
    Item(String),
    /// Looking at the item: the price check key.
    Look,
    /// The Well of Souls, where a desecrated modifier is revealed.
    Well,
    /// The Reforging Bench.
    Bench,
    /// Selling it.
    Sell,
    /// The same again.
    Again,
}

/// One numbered step.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub picture: Picture,
    pub title: String,
    /// What to press, and what it does.
    pub note: String,
    /// What it uses up, in Exalted Orbs; `None` for a step that costs
    /// nothing.
    pub cost: Option<f64>,
}

/// Where the crafting chances come from, said beside every one of them.
pub const ODDS: &str =
    "The chances are players' estimates (Craft of Exile): the game keeps the real ones secret.";

/// What a person calls an item of the game's `class`: "Rings" is "ring".
pub fn noun(class: &str) -> String {
    match class {
        // Worn in pairs: "the boots" is right as it is.
        "Boots" | "Gloves" => class.to_lowercase(),
        "Foci" => "focus".into(),
        "Quarterstaves" => "quarterstaff".into(),
        "Staves" => "staff".into(),
        "" => "item".into(),
        other => {
            let word = other.to_lowercase();
            word.strip_suffix('s').map(str::to_owned).unwrap_or(word)
        }
    }
}

/// Words that go with an item's `noun`: one ring is "this ring" and "is", but
/// boots and gloves are "these boots" and "are". `(this, is)`.
pub fn this_is(noun: &str) -> (&'static str, &'static str) {
    if matches!(noun, "boots" | "gloves") {
        ("these", "are")
    } else {
        ("this", "is")
    }
}

/// "a" or "an" before `word`.
fn a(word: &str) -> &'static str {
    match word.chars().next() {
        Some('A' | 'E' | 'I' | 'O' | 'U') => "an",
        _ => "a",
    }
}

fn side_word(side: Affix) -> &'static str {
    match side {
        Affix::Prefix => "prefix",
        Affix::Suffix => "suffix",
    }
}

/// What an omen does to the step after it, in a sentence.
fn omen_does(omen: OmenKind) -> &'static str {
    use OmenKind as O;
    match omen {
        O::Whittling => "The next orb then removes the modifier of the lowest level.",
        O::SinistralErasure => "The next orb then removes a prefix, never a suffix.",
        O::DextralErasure => "The next orb then removes a suffix, never a prefix.",
        O::SinistralAlchemy => "The next orb then adds as many prefixes as it can.",
        O::DextralAlchemy => "The next orb then adds as many suffixes as it can.",
        O::SinistralCoronation | O::SinistralExaltation => "The next orb then adds a prefix.",
        O::DextralCoronation | O::DextralExaltation => "The next orb then adds a suffix.",
        O::HomogenisingCoronation | O::HomogenisingExaltation => {
            "The next orb then adds a modifier of a kind the item already has."
        }
        O::GreaterExaltation => "The next orb then adds two modifiers.",
        O::GreaterAnnulment => "The next orb then removes two modifiers.",
        O::SinistralAnnulment => "The next orb then removes a prefix.",
        O::DextralAnnulment => "The next orb then removes a suffix.",
        O::SinistralCrystallisation => "The essence then replaces a prefix.",
        O::DextralCrystallisation => "The essence then replaces a suffix.",
        O::Corruption => "The next Vaal Orb then always changes the item.",
        O::Light => "The next orb then removes the desecrated modifier.",
        O::AbyssalEchoes => "At the Well of Souls you can then roll the choices again once.",
        O::Sovereign => "One of the choices at the Well of Souls is then Ulaman's.",
        O::Liege => "One of the choices at the Well of Souls is then Amanamu's.",
        O::Blackblooded => "One of the choices at the Well of Souls is then Kurgal's.",
        O::Putrefaction => "The bone then replaces every modifier.",
        O::SinistralNecromancy => "The bone then adds a prefix.",
        O::DextralNecromancy => "The bone then adds a suffix.",
    }
}

/// What an orb with no omen does to the item, in a sentence.
fn orb_does(kind: OrbKind, omens: &[OmenKind]) -> String {
    let side = omens.iter().find_map(|o| o.side()).map(side_word);
    let one = side.unwrap_or("modifier");
    match kind {
        OrbKind::Transmutation => "It makes the item Magic, with one modifier.".into(),
        OrbKind::Augmentation => "It adds the second modifier.".into(),
        OrbKind::Regal => format!("It makes the item Rare and adds one new {one}."),
        OrbKind::Alchemy => "It makes the item Rare, with four new modifiers.".into(),
        OrbKind::Exalted if omens.contains(&OmenKind::GreaterExaltation) => {
            let two = match omens.iter().find_map(|o| o.side()) {
                Some(Affix::Prefix) => "prefixes",
                Some(Affix::Suffix) => "suffixes",
                None => "modifiers",
            };
            format!("It adds two new {two}.")
        }
        OrbKind::Exalted => format!("It adds one new {one}."),
        OrbKind::Chaos if omens.contains(&OmenKind::Whittling) => {
            "It replaces the modifier of the lowest level with a new one.".into()
        }
        OrbKind::Chaos => format!("It replaces one {one} at random with a new one."),
        OrbKind::Annulment => format!("It removes one {one} at random."),
        // The planner's (`making.rs`).
        OrbKind::Fracturing => {
            "It locks one modifier at random: nothing can remove it any more.".into()
        }
        // Not tried by either.
        _ => String::new(),
    }
}

/// The craft `first`, step by step, up to the one that shows what came up.
/// `key`: the price check hotkey as the player set it.
pub fn steps(
    first: &Move,
    session: &Session,
    bench: &Bench,
    kit: &Kit,
    costs: &Costs,
    results: &[Outcome],
    key: &str,
) -> Vec<Step> {
    let mut out = craft_steps(first, session, bench, kit, costs, wanted(results));
    let item = noun(&session.base.class);
    out.push(Step {
        picture: Picture::Look,
        title: format!("Hover the {item} and press your price check key ({key})"),
        note: "The app reads what you rolled and shows the next step here.".into(),
        cost: None,
    });
    out
}

/// The craft itself: the omens to activate, what to use, where to take it.
/// `pick`: what to choose at the Well of Souls, the best first.
pub fn craft_steps(
    first: &Move,
    session: &Session,
    bench: &Bench,
    kit: &Kit,
    costs: &Costs,
    pick: Option<String>,
) -> Vec<Step> {
    let data = &kit.data;
    let item = noun(&session.base.class);
    let cost = |name: &str| costs.get(name).copied();
    let omen = |o: OmenKind| omen_step(o, data, costs);
    let mut out: Vec<Step> = Vec::new();
    // The omens of the reveal have no part in the bone's own use, but are
    // active either way: all of them first keeps the order simple.
    out.extend(first.omens.iter().filter_map(|&o| omen(o)));
    let mut using = |name: &str, note: String| {
        out.push(Step {
            picture: Picture::Item(name.to_owned()),
            title: format!("Use {} {name} on the {item}", a(name)),
            note,
            cost: cost(name),
        });
    };
    let at_the_well = || Step {
        picture: Picture::Well,
        title: format!("Take the {item} to the Well of Souls"),
        note: match &pick {
            Some(best) => format!("Reveal it, and pick the first of these you see: {best}."),
            None => "Reveal it, and pick the choice you like best.".into(),
        },
        cost: None,
    };
    let at_the_bench = || Step {
        picture: Picture::Bench,
        title: format!("Put the {item} in the Reforging Bench"),
        note: "The mark turns into a new modifier that can never be removed.".into(),
        cost: None,
    };
    match &first.what {
        Use::Orb(orb) => using(&orb.name(), orb_does(orb.kind, &first.omens)),
        Use::Essence(def) => {
            let removes = kit.coe.essence(&def.id).is_some_and(|e| e.removes);
            let note = if removes {
                "It takes one modifier away and adds its own."
            } else {
                "It makes the item Rare and adds its own modifier."
            };
            using(&def.name, note.into());
        }
        Use::Bone(def, bone) => {
            using(&def.name, bone_does(session, bone.tier, &first.omens));
            out.push(at_the_well());
        }
        Use::Reforge(def, material) => {
            let on = bench
                .to_mark(session, *material)
                .map(|i| session.item.mods[i].lines.join(", "))
                .unwrap_or_default();
            let note = match material.mark {
                Mark::Upgrade => format!("Mark \"{on}\": it goes up a tier."),
                _ => format!("Mark \"{on}\": that modifier is the one given up."),
            };
            using(&def.name, note);
            out.push(at_the_bench());
        }
        Use::Reveal => out.push(at_the_well()),
        Use::Bench => out.push(at_the_bench()),
    }
    out
}

/// The last step of a craft done again and again: until when. `None` for one
/// that is done once. `say` writes a sum of Exalted Orbs as prices are shown.
///
/// All of it is said before the first orb is used: where to stop is part of
/// deciding to begin. The player needn't work out what the item sells for, as
/// the price check key tells them after each orb.
pub fn again_step(
    advice: &Advice,
    session: &Session,
    market: &Market,
    say: &dyn Fn(f64) -> String,
) -> Option<Step> {
    let Then::Again(stop) = advice.then else {
        return None;
    };
    let item = noun(&session.base.class);
    let (it, sells, falls) = match this_is(&item).1 {
        "are" => ("they", "sell", "fall"),
        _ => ("it", "sells", "falls"),
    };
    let omens = match advice.first.omens.len() {
        0 => "",
        1 => ", with a new omen each time",
        _ => ", with new omens each time",
    };
    // What such an item sells for: with listings to go by it hangs on which
    // modifiers those are, so it is read off the rolls that ended there.
    let sells_at = |score: f64, up: bool| {
        let curve = market.curve();
        let ended = advice.runs.iter().map(|r| &r.look);
        let mut there: Vec<f64> = ended
            .filter(|l| {
                if up {
                    l.score >= score
                } else {
                    l.score < score
                }
            })
            .map(|l| curve.of(l))
            .collect();
        there.sort_by(f64::total_cmp);
        say(match there.get(there.len() / 2) {
            Some(price) if market.has_listings() => *price,
            _ => curve.of(&advice.own.at(score)),
        })
    };
    let below = stop
        .below
        .map(|b| format!(", or if {it} {falls} under {}", sells_at(b, false)))
        .unwrap_or_default();
    Some(Step {
        picture: Picture::Again,
        title: format!(
            "Do it again until {it} {sells} for about {}",
            sells_at(stop.at, true)
        ),
        note: format!(
            "It takes about {:.0} on average{omens}. Stop after {} at the latest \
             ({} altogether){below}.",
            advice.times().max(1.0),
            stop.most,
            say(advice.cost * stop.most as f64),
        ),
        cost: None,
    })
}

fn omen_step(omen: OmenKind, data: &CraftData, costs: &Costs) -> Option<Step> {
    let name = omen_name(omen, data)?;
    Some(Step {
        title: format!("Activate the {name}"),
        note: format!("Right-click it in your inventory. {}", omen_does(omen)),
        cost: costs.get(&name).copied(),
        picture: Picture::Item(name),
    })
}

/// What the prices rest on: real searches, and listings of other items.
pub fn priced_from(searches: usize, listings: usize) -> String {
    let of = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        _ => format!("{n} {many}"),
    };
    let searches = (searches > 0).then(|| of(searches, "real trade search", "real trade searches"));
    let listings = (listings > 0).then(|| of(listings, "listing", "listings"));
    match (searches, listings) {
        (Some(a), Some(b)) => format!("Priced from {a} and {b}."),
        (Some(a), None) => format!("Priced from {a}."),
        (None, Some(b)) => format!("Priced from {b}, no search for this item yet."),
        (None, None) => "No real trade search yet: prices are typical ones.".into(),
    }
}

/// The one step left when what was used on the item so far leaves too little
/// of the budget for anything more. Not [`sell_step`]: more orbs might still
/// pay, and the player is told that it is their own limit that ends it.
pub fn spent_step(session: &Session, now: f64) -> Step {
    Step {
        note: "You've used what you wanted to spend on it. To go on, raise \"Spend at most\"."
            .into(),
        ..sell_step(session, now)
    }
}

/// The one step left when no craft makes money.
pub fn sell_step(session: &Session, now: f64) -> Step {
    let item = noun(&session.base.class);
    let (this, is) = this_is(&item);
    let it = if is == "are" { "they" } else { "it" };
    // Under an Exalted Orb nobody bothers to list it (`Market`).
    let (title, note) = if now > 0.0 {
        (
            format!("Sell the {item} as {it} {is}"),
            "Anything you could use on it costs more than it adds, on average.",
        )
    } else {
        (
            format!("Leave {this} {item}"),
            "It sells for next to nothing, and nothing within your budget changes that.",
        )
    };
    Step {
        picture: Picture::Sell,
        title,
        note: note.into(),
        cost: None,
    }
}

/// The one step left when a craft might make money, but no price found on the
/// trade site bears it out. Selling is what loses nothing.
pub fn unsure_step(session: &Session, now: f64) -> Step {
    Step {
        note:
            "The crafts under \"Other ways\" might make money, but only if the estimates of what \
               the results sell for are right. No prices on the trade site show that they are."
                .into(),
        ..sell_step(session, now)
    }
}

/// One thing the first step can leave the player with.
#[derive(Debug, Clone)]
pub struct Landed {
    /// The item then, its lines written out.
    pub item: CraftItem,
    /// The lines it got, or what it lost.
    pub what: String,
    /// How often, 0 to 1.
    pub share: f64,
}

/// Results of the first step that mean the same for the player.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// Whether it is worth using more on it then.
    pub keep_going: bool,
    /// Whether it ends better off than selling the item before the craft.
    pub gain: bool,
    /// How often it comes up, 0 to 1.
    pub share: f64,
    /// What the item sells for in the end, on average, in Exalted Orbs.
    pub worth: f64,
    /// Whether `worth` rests on searches for such items ([`Proven`]), and not
    /// on estimates.
    pub sure: bool,
    /// The kinds of modifier it is about, the best first ("Rarity of Items
    /// found"); empty when nothing buyers look for came up.
    pub kinds: Vec<String>,
    /// Every result in it, the likeliest first.
    pub landed: Vec<Landed>,
}

/// How many kinds an [`Outcome`] names.
const NAMED: usize = 3;

/// A modifier's line as a person names it: without its numbers.
fn kind(line: &str) -> String {
    let text = quick::mod_wording(&[line]);
    let text = text.replace(['#', '%', '+'], " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    // "Adds # to # Fire Damage to Attacks" is "added Fire Damage to Attacks".
    let (lead, rest) = match words.as_slice() {
        ["Adds" | "adds", "to", rest @ ..] => ("added ", rest),
        ["to" | "increased", rest @ ..] => ("", rest),
        all => ("", all),
    };
    let named = rest.join(" ");
    let named = named.strip_prefix("maximum ").unwrap_or(&named);
    format!("{lead}{named}")
}

/// The modifiers `after` has that `before` doesn't, by place in `after`.
fn new_mods<'a>(before: &CraftItem, after: &'a CraftItem) -> Vec<&'a ItemMod> {
    let mut old: Vec<Option<&str>> = before.mods.iter().map(|m| m.id.as_deref()).collect();
    after
        .mods
        .iter()
        .filter(|m| {
            let at = old.iter().position(|o| *o == m.id.as_deref());
            if let Some(at) = at {
                old.remove(at);
            }
            at.is_none()
        })
        .collect()
}

/// What a craft can take away from the item: modifiers worth having.
#[derive(Debug, Clone, PartialEq)]
pub struct Risk {
    /// How often one of them is gone after the first step, 0 to 1.
    pub share: f64,
    /// The ones it can take, the worthiest first, as the item shows them.
    pub mods: Vec<String>,
    /// What the item typically sells for when that happens: the middle result,
    /// for the average of nine ruined amulets and a jackpot is a price none of
    /// them has. (Ches's said that losing a modifier made one of 4 divines
    /// sell for 37, 2026-12-29.)
    pub then: f64,
}

/// Which of the item's good modifiers the first step of `advice` can take,
/// and what that costs. `None`: they are all safe.
///
/// The average profit has the bad runs in it, but an average hides them: a
/// Swift Alloy ("removes a random modifier") was the advice for Ches's ring of
/// about 131 divines (2026-12-29), took the modifier that sold it, and the
/// steps had not said that it could.
pub fn risk(advice: &Advice, session: &Session, bench: &Bench, market: &Market) -> Option<Risk> {
    let good: Vec<(&ItemMod, f64)> = session
        .item
        .mods
        .iter()
        .map(|m| (m, bench.worth(m)))
        .filter(|(_, worth)| *worth >= quick::FLOOR)
        .collect();
    let mut taken = vec![false; good.len()];
    let mut sells = Vec::new();
    let prices = market.curve();
    for r in &advice.runs {
        let mut any = false;
        for (gone, (m, worth)) in taken.iter_mut().zip(&good) {
            // A better tier of the same modifier in its place isn't a loss.
            let kept = r.after.mods.iter().any(|n| {
                (n.id == m.id && (m.id.is_some() || n.lines == m.lines))
                    || (n.families.iter().any(|f| m.families.contains(f))
                        && bench.worth(n) >= *worth)
            });
            *gone |= !kept;
            any |= !kept;
        }
        if any {
            sells.push(prices.of(&bench.look(&r.after)));
        }
    }
    if sells.is_empty() {
        return None;
    }
    sells.sort_by(f64::total_cmp);
    let mut mods: Vec<(&ItemMod, f64)> = good
        .into_iter()
        .zip(taken)
        .filter_map(|(m, gone)| gone.then_some(m))
        .collect();
    mods.sort_by(|a, b| b.1.total_cmp(&a.1));
    Some(Risk {
        share: sells.len() as f64 / advice.runs.len() as f64,
        mods: mods.iter().map(|(m, _)| m.lines.join(", ")).collect(),
        then: sells[sells.len() / 2],
    })
}

/// [`Risk`] in the player's words. `say` writes a sum as prices are shown.
pub fn risk_line(risk: &Risk, session: &Session, now: f64, say: &dyn Fn(f64) -> String) -> String {
    let item = noun(&session.base.class);
    let sells = if this_is(&item).1 == "are" {
        "sell"
    } else {
        "sells"
    };
    let often = match in_times(risk.share).as_str() {
        "always" => "This always takes away".to_owned(),
        share => format!("{share} this takes away"),
    };
    let what = match risk.mods.as_slice() {
        [one] => format!("\"{one}\""),
        many => format!("one of the modifiers worth having ({})", many.join("; ")),
    };
    // Worth next to nothing either way: the modifier is all there is to say.
    // Nor is there a fall to warn of when what comes instead is as good.
    let then = if now <= 0.0 || risk.then >= now {
        String::new()
    } else if risk.then <= 0.0 {
        format!(
            " The {item} then mostly {sells} for next to nothing, not {}.",
            say(now)
        )
    } else {
        format!(
            " The {item} then mostly {sells} for about {}, not {}.",
            say(risk.then),
            say(now)
        )
    };
    format!("{often} {what}.{then}")
}

/// What the first step of `advice` might give, the results that mean the
/// same together: the ones to go on with first, then those that sell for
/// more than before, then the ones that lose.
pub fn outcomes(
    advice: &Advice,
    session: &Session,
    bench: &Bench,
    kit: &Kit,
    market: &Market,
    now: f64,
) -> Vec<Outcome> {
    let runs = &advice.runs;
    let prices = market.curve();
    let proven = Proven::new(&prices, &session.item, &advice.own, now);
    let all = runs.len().max(1) as f64;
    // The runs by what the first step left: the modifiers' ids say it (a
    // roll within a tier is the same result).
    let mut by_result: HashMap<Vec<String>, Vec<&Run>> = HashMap::new();
    for r in runs {
        let mut ids: Vec<String> = r
            .after
            .mods
            .iter()
            .map(|m| m.id.clone().unwrap_or_else(|| m.lines.join("\n")))
            .collect();
        ids.sort();
        by_result.entry(ids).or_default().push(r);
    }
    struct Group<'a> {
        runs: usize,
        worth: f64,
        /// How many of the runs a search says the price of.
        sure: usize,
        /// The kinds seen: how much each is worth times how often, and the
        /// kinds the item lost for it.
        kinds: HashMap<String, (f64, BTreeSet<String>)>,
        landed: Vec<(&'a Run, usize)>,
    }
    let mut groups: HashMap<(bool, bool), Group> = HashMap::new();
    for same in by_result.values() {
        let n = same.len() as f64;
        let sells: f64 = same.iter().map(|r| prices.of(&r.look)).sum::<f64>();
        let spent: f64 = same.iter().map(|r| r.spent).sum::<f64>();
        // The same item is always gone on with or not, but for the budget
        // running out: the greater part says it.
        let on = same.iter().filter(|r| r.went_on).count() * 2 > same.len();
        let gain = (sells - spent) / n > now;
        let g = groups.entry((on, gain)).or_insert_with(|| Group {
            runs: 0,
            worth: 0.0,
            sure: 0,
            kinds: HashMap::new(),
            landed: Vec::new(),
        });
        g.runs += same.len();
        g.worth += sells;
        g.sure += same.iter().filter(|r| proven.sure(&r.look)).count();
        // A modifier worth having, by its kind.
        let named = |m: &ItemMod| {
            let def = m.id.as_deref().and_then(|id| kit.find(id));
            let lines = def.map_or_else(
                || m.lines.clone(),
                |def| orbs::range_lines(def, &kit.descriptions),
            );
            (bench.worth(m) >= quick::FLOOR).then(|| lines.first().map(|l| kind(l)))?
        };
        let lost: Vec<String> = new_mods(&same[0].after, &session.item)
            .into_iter()
            .filter_map(named)
            .collect();
        for m in new_mods(&session.item, &same[0].after) {
            if let Some(kind) = named(m) {
                let (much, without) = g.kinds.entry(kind).or_default();
                *much += bench.worth(m) * n;
                without.extend(lost.iter().cloned());
            }
        }
        g.landed.push((same[0], same.len()));
    }
    // One modifier can be good news or bad, by which one went for it: "Level
    // of all Skills" stood in both lists of Ches's amulet with nothing to tell
    // them apart. The bad news then says what is gone.
    let good_news: HashSet<String> = groups
        .iter()
        .filter(|((_, gain), _)| *gain)
        .flat_map(|(_, g)| g.kinds.keys().cloned())
        .collect();
    let mut out: Vec<Outcome> = groups
        .into_iter()
        .map(|((keep_going, gain), mut g)| {
            g.landed
                .sort_by(|a, b| b.1.cmp(&a.1).then(b.0.score.total_cmp(&a.0.score)));
            let mut kinds: Vec<(String, f64)> = g
                .kinds
                .into_iter()
                .map(|(kind, (much, without))| {
                    let without: Vec<String> = without.into_iter().collect();
                    let both = !gain && !without.is_empty() && good_news.contains(&kind);
                    let gone = without.join(" or ");
                    (
                        if both {
                            format!("{kind} (without {gone})")
                        } else {
                            kind
                        },
                        much,
                    )
                })
                .collect();
            kinds.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            Outcome {
                keep_going,
                gain,
                share: g.runs as f64 / all,
                worth: g.worth / g.runs as f64,
                sure: g.sure * 2 > g.runs,
                kinds: kinds.into_iter().take(NAMED).map(|(k, _)| k).collect(),
                landed: g
                    .landed
                    .into_iter()
                    .map(|(r, n)| {
                        let item = super::advisor::worded(&r.after, kit);
                        Landed {
                            what: what_changed(&session.item, &item),
                            item,
                            share: n as f64 / all,
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let rank = |o: &Outcome| (!o.gain, !o.keep_going);
        rank(a).cmp(&rank(b))
    });
    out
}

/// What a step changed, for the list the player picks from.
pub fn what_changed(before: &CraftItem, after: &CraftItem) -> String {
    let named = |mods: Vec<&ItemMod>| {
        mods.iter()
            .map(|m| m.lines.join(", "))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let got = named(new_mods(before, after));
    let lost = named(new_mods(after, before));
    match (got.is_empty(), lost.is_empty()) {
        (false, true) => got,
        (false, false) if before.rarity == after.rarity => format!("{got}, instead of {lost}"),
        (false, false) => got,
        (true, false) => format!("Lost {lost}"),
        (true, true) => "Nothing changed".into(),
    }
}

/// The modifiers to hope for at the Well of Souls, the best first.
fn wanted(results: &[Outcome]) -> Option<String> {
    // The dearest first, not the group to go on with: three modifiers that come
    // up 3 times in 100 filled the list, and the one that made the craft wasn't
    // on it (Ches's amulet, 2026-12-29).
    let mut good: Vec<&Outcome> = results.iter().filter(|o| o.gain).collect();
    good.sort_by(|a, b| b.worth.total_cmp(&a.worth));
    // Each once: the results to go on from and those to stop at can be about
    // the same modifier.
    let mut kinds: Vec<&str> = Vec::new();
    for kind in good.iter().flat_map(|o| &o.kinds) {
        if !kinds.contains(&kind.as_str()) {
            kinds.push(kind);
        }
    }
    kinds.truncate(NAMED);
    (!kinds.is_empty()).then(|| kinds.join(", "))
}

/// A share as a number of times: "2 times in 10", "1 time in 100".
pub fn in_times(share: f64) -> String {
    let said = in_ten(share);
    let times = if said.starts_with("1 ") {
        " time in "
    } else {
        " times in "
    };
    said.replace(" in ", times)
}

/// A share as people say it: "2 in 10".
pub fn in_ten(share: f64) -> String {
    match (share * 10.0).round() as u32 {
        // Never said to be impossible, or certain, when it isn't.
        0 if share <= 0.0 => "never".into(),
        0 => format!("{} in 100", ((share * 100.0).round() as u32).max(1)),
        10 if share >= 1.0 => "always".into(),
        10 => "9 in 10".into(),
        n => format!("{n} in 10"),
    }
}

/// The craft in a few words, for the list of other ways.
pub fn short_name(first: &Move, data: &CraftData) -> String {
    let with = match first.omens.len() {
        0 => "",
        1 => " with an omen",
        2 => " with two omens",
        _ => " with three omens",
    };
    match &first.what {
        Use::Reveal => format!("Reveal it at the Well of Souls{with}"),
        Use::Bench => "The Reforging Bench".into(),
        _ => format!("{}{with}", first.uses(data)[0]),
    }
}

/// How the item reads in a line under its name: "Rare Sapphire Ring, item
/// level 82".
pub fn described(item: &CraftItem) -> String {
    let rarity = match item.rarity {
        Rarity::Normal => "Normal",
        Rarity::Magic => "Magic",
        Rarity::Rare => "Rare",
        Rarity::Unique => "Unique",
    };
    format!("{rarity} {}, item level {}", item.base, item.item_level)
}

/// What a bone of `tier` does to the item in `session` with `omens` active.
fn bone_does(session: &Session, tier: BoneTier, omens: &[OmenKind]) -> String {
    let adds = match tier {
        BoneTier::Ancient => "It adds a hidden modifier, one of the better ones.",
        _ => "It adds a hidden modifier.",
    };
    // What goes is said, since it can cost the player the best one. The
    // session answers it, so the words can't differ from what a bone does.
    match session.bone_takes(omens) {
        BoneTakes::Nothing => adds.to_owned(),
        BoneTakes::Everything => "Every modifier becomes a hidden one.".into(),
        BoneTakes::Mark(_) => {
            format!("{adds} It takes the place of the Mark of the Abyssal Lord.")
        }
        BoneTakes::One(None) => {
            format!("{adds} The item is full, so one modifier at random goes.")
        }
        BoneTakes::One(Some(side)) => {
            let side = match side {
                Affix::Prefix => "prefixes",
                Affix::Suffix => "suffixes",
            };
            format!("{adds} The {side} are full, so one of them at random goes.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_prices_rest_on_is_said() {
        for (searches, listings, is) in [
            (0, 0, "No real trade search yet: prices are typical ones."),
            (1, 0, "Priced from 1 real trade search."),
            (3, 84, "Priced from 3 real trade searches and 84 listings."),
            (
                0,
                40,
                "Priced from 40 listings, no search for this item yet.",
            ),
        ] {
            assert_eq!(priced_from(searches, listings), is);
        }
    }

    #[test]
    fn a_class_and_a_share_are_said_as_people_say_them() {
        for (class, is) in [
            ("Rings", "ring"),
            ("Body Armours", "body armour"),
            ("Boots", "boots"),
            ("Quarterstaves", "quarterstaff"),
            ("", "item"),
        ] {
            assert_eq!(noun(class), is);
        }
        for (share, is) in [
            (0.0, "never"),
            (0.004, "1 in 100"),
            (0.03, "3 in 100"),
            (0.21, "2 in 10"),
            (0.97, "9 in 10"),
            (1.0, "always"),
        ] {
            assert_eq!(in_ten(share), is, "{share}");
        }
    }

    /// The good results are told in two groups, those to go on from and those
    /// to stop at, and both can be about the same modifier: the list said it
    /// twice, and the third one was left out.
    #[test]
    fn a_modifier_to_hope_for_is_named_once() {
        let group = |keep_going, worth, kinds: &[&str]| Outcome {
            keep_going,
            gain: true,
            share: 0.1,
            worth,
            sure: false,
            kinds: kinds.iter().map(|k| (*k).to_owned()).collect(),
            landed: Vec::new(),
        };
        let results = [
            group(true, 90.0, &["Life", "Spirit"]),
            group(false, 60.0, &["Life", "Cold Resistance"]),
        ];
        assert_eq!(
            wanted(&results).as_deref(),
            Some("Life, Spirit, Cold Resistance")
        );
    }

    /// The step said "Leave this boots" and "The boots is done".
    #[test]
    fn boots_and_gloves_are_spoken_of_as_a_pair() {
        assert_eq!(this_is(&noun("Boots")), ("these", "are"));
        assert_eq!(this_is(&noun("Gloves")), ("these", "are"));
        assert_eq!(this_is(&noun("Rings")), ("this", "is"));
        // One of these, though the word ends in an "s" too.
        assert_eq!(this_is(&noun("Foci")), ("this", "is"));
    }

    #[test]
    fn a_modifier_is_named_without_its_numbers() {
        for (line, is) in [
            ("+(10-20) to maximum Life", "Life"),
            (
                "(6-15)% increased Rarity of Items found",
                "Rarity of Items found",
            ),
            (
                "Adds (1-2) to (3-4) Fire Damage to Attacks",
                "added Fire Damage to Attacks",
            ),
            ("+(20-30)% to Cold Resistance", "Cold Resistance"),
        ] {
            assert_eq!(kind(line), is);
        }
    }

    /// The two halves of the warning: which modifiers a step can take, and
    /// what is left. A step that only adds takes none.
    #[test]
    fn a_step_that_can_take_a_good_modifier_says_so() {
        let kit = with::kit(&[("Kill1", 300), ("Light1", 100)]);
        let s = with::session(&kit, Rarity::Rare, &["Life1", "Regen1", "Chaos1"]);
        let market = with::market();
        let costs = with::costs(&[("Chaos Orb", 2.0), ("Exalted Orb", 1.0)]);
        let got = with::ask(&kit, &s, &costs, &market, 20.0);
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let of = |uses: &str| {
            let a = got.crafts.iter().find(|a| a.uses == [uses]).unwrap();
            risk(a, &s, &bench, &market)
        };
        assert_eq!(of("Exalted Orb"), None, "it only adds");
        let chaos = of("Chaos Orb").expect("it takes a random modifier");
        assert!(chaos.share > 0.2 && chaos.share < 0.9, "{chaos:?}");
        assert!(
            chaos.mods.iter().any(|m| m.contains("Chaos Resistance")),
            "{chaos:?}"
        );
        let say = |x: f64| format!("{x:.0} ex");
        let one = Risk {
            share: 0.34,
            mods: vec!["+12 to Chaos Resistance".into()],
            then: 4.0,
        };
        assert_eq!(
            risk_line(&one, &s, 131.0, &say),
            "3 times in 10 this takes away \"+12 to Chaos Resistance\". \
             The ring then mostly sells for about 4 ex, not 131 ex."
        );
        let two = Risk {
            share: 1.0,
            mods: vec!["A".into(), "B".into()],
            then: 0.0,
        };
        assert_eq!(
            risk_line(&two, &s, 131.0, &say),
            "This always takes away one of the modifiers worth having (A; B). \
             The ring then mostly sells for next to nothing, not 131 ex."
        );
    }

    /// Ches's amulet (2026-12-29): sold for about 4 divines, "then sells for
    /// about 37.4", the average with the few good results in it; and the same
    /// modifier stood under the good results and the bad ones.
    #[test]
    fn a_loss_is_told_by_what_it_mostly_comes_to() {
        let kit = with::kit(&[("Kill1", 100), ("Light1", 100), ("Chaos1", 100)]);
        let s = with::session(&kit, Rarity::Rare, &["Life1", "Regen1", "Chaos1"]);
        let mut market = with::market();
        let costs = with::costs(&[("Chaos Orb", 2.0)]);
        let got = with::ask(&kit, &s, &costs, &market, 2.0);
        let mut a = got.crafts[0].clone();
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        // Of the runs that lost the good suffix, a few come out as a fortune.
        market.learn(40.0, 90_000.0);
        let worth = |r: &Run| bench.score(&r.after);
        a.runs.retain(|r| worth(r) < 10.0);
        a.runs.truncate(9);
        let mut lucky = a.runs[0].clone();
        lucky.after.mods.clear();
        for id in ["Life1", "Mana1", "Thorns1"] {
            lucky
                .after
                .add(kit.find(id).unwrap(), &[], &kit.descriptions);
        }
        a.runs.push(lucky);
        let told = risk(&a, &s, &bench, &market).unwrap();
        let mut each: Vec<f64> = a
            .runs
            .iter()
            .map(|r| market.curve().of(&bench.look(&r.after)))
            .collect();
        each.sort_by(f64::total_cmp);
        assert_eq!(told.then, each[each.len() / 2]);
        // No fall, nothing said of one.
        let say = |x: f64| format!("{x:.0} ex");
        let up = Risk { then: 9.0, ..told };
        let line = risk_line(&up, &s, 4.0, &say);
        assert!(!line.contains("ex"), "{line}");
    }

    use super::super::CurrencyDef;
    use super::super::advisor::tests as with;
    use super::super::orbs::{Orb, Tier};

    /// An Exalted Orb behind an omen, on a ring whose suffix comes up good
    /// 1 time in 4: the omen first, then the orb, then the key; and the two
    /// results, the good one to be kept.
    #[test]
    fn a_craft_is_told_step_by_step_with_what_it_might_give() {
        let mut kit = with::kit(&[("Life1", 1), ("Kill1", 300), ("Chaos1", 100)]);
        kit.data.omens.push(CurrencyDef {
            id: OmenKind::DextralExaltation.id().into(),
            name: "Omen of Dextral Exaltation".into(),
            text: String::new(),
        });
        let mods = ["Life1", "Mana1", "Light1", "Regen1"];
        let s = with::session(&kit, Rarity::Rare, &mods);
        let costs = with::costs(&[("Exalted Orb", 5.0), ("Omen of Dextral Exaltation", 2.0)]);
        let market = with::market();
        let got = with::ask(&kit, &s, &costs, &market, 7.0);
        let a = got
            .crafts
            .iter()
            .find(|a| a.first.omens.len() == 1)
            .unwrap();
        let pool = kit.pool(&s.base);
        let bench = Bench::new(&kit, &s, &pool);
        let out = outcomes(a, &s, &bench, &kit, &market, got.now);
        assert_eq!(out.len(), 2);
        assert!(out[0].gain && !out[1].gain);
        assert_eq!(out[0].kinds, ["Chaos Resistance"]);
        assert!((out[0].share - 0.25).abs() < 0.06, "{}", out[0].share);
        assert!((out[0].share + out[1].share - 1.0).abs() < 1e-9);
        assert!(out[0].landed[0].what.contains("to Chaos Resistance"));
        assert_eq!(out[0].landed[0].item.mods.len(), 5);

        let told = steps(&a.first, &s, &bench, &kit, &costs, &out, "Ctrl+D");
        let titles: Vec<&str> = told.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Activate the Omen of Dextral Exaltation",
                "Use an Exalted Orb on the ring",
                "Hover the ring and press your price check key (Ctrl+D)",
            ]
        );
        assert_eq!(
            told.iter().map(|s| s.cost).collect::<Vec<_>>(),
            [Some(2.0), Some(5.0), None]
        );
        assert_eq!(told[1].note, "It adds one new suffix.");
        let orb = Move {
            what: Use::Orb(Orb::new(OrbKind::Chaos, Tier::Greater)),
            omens: Vec::new(),
        };
        assert_eq!(short_name(&orb, &kit.data), "Greater Chaos Orb");
    }

    /// Where to stop is said before the first orb, in things the player can
    /// see: what it sells for, how many orbs, and what they cost.
    #[test]
    fn a_row_of_chaos_orbs_says_when_to_stop() {
        let kit = with::kit(&[("Kill1", 300), ("Light1", 100), ("Chaos1", 100)]);
        let s = with::session(&kit, Rarity::Rare, &["Life1", "Regen1"]);
        let costs = with::costs(&[("Chaos Orb", 2.0)]);
        let market = with::market();
        let got = with::ask(&kit, &s, &costs, &market, 20.0);
        let mut a = got.crafts[0].clone();
        let say = |x: f64| format!("{x:.0} ex");
        let stop = super::super::advisor::Stop {
            at: 12.5,
            below: None,
            most: 10,
        };
        a.then = Then::Again(stop);
        let times = format!("{:.0}", a.times());
        let told = again_step(&a, &s, &market, &say).unwrap();
        let sum = say(market.price(12.5));
        assert_eq!(
            told.title,
            format!("Do it again until it sells for about {sum}")
        );
        assert_eq!(
            told.note,
            format!(
                "It takes about {times} on average. Stop after 10 at the latest (20 ex altogether)."
            )
        );
        a.first.omens = vec![OmenKind::Whittling];
        a.then = Then::Again(super::super::advisor::Stop {
            below: Some(6.5),
            ..stop
        });
        let note = again_step(&a, &s, &market, &say).unwrap().note;
        assert!(note.contains("with a new omen each time"), "{note}");
        assert!(note.ends_with("or if it falls under 1 ex."), "{note}");
        a.then = Then::Sell;
        assert_eq!(again_step(&a, &s, &market, &say), None);
    }

    /// What a bone takes off is said as the bone does it: only when the
    /// side it adds to has no room, only from that side with a side's omen,
    /// and never a random modifier when the Mark of the Abyssal Lord is
    /// there to be replaced.
    #[test]
    fn a_bone_says_what_it_takes_off() {
        let kit = with::kit(&[]);
        let does = |s: &Session, omens: &[OmenKind]| bone_does(s, BoneTier::Preserved, omens);
        let left = OmenKind::SinistralNecromancy;
        // Three prefixes and one suffix: room for a suffix only.
        let mut s = with::session(&kit, Rarity::Rare, &["Life1", "Mana1", "Thorns1", "Light1"]);
        assert_eq!(does(&s, &[]), "It adds a hidden modifier.");
        assert_eq!(
            does(&s, &[left]),
            "It adds a hidden modifier. The prefixes are full, so one of them at random goes."
        );
        assert_eq!(
            does(&s, &[OmenKind::DextralNecromancy]),
            "It adds a hidden modifier."
        );
        for id in ["Regen1", "Chaos1"] {
            s.item.add(kit.find(id).unwrap(), &[], &kit.descriptions);
        }
        assert_eq!(
            does(&s, &[]),
            "It adds a hidden modifier. The item is full, so one modifier at random goes."
        );
        assert_eq!(
            does(&s, &[OmenKind::DextralNecromancy]),
            "It adds a hidden modifier. The suffixes are full, so one of them at random goes."
        );
        // The omen's own step says that everything goes.
        assert_eq!(
            does(&s, &[OmenKind::Putrefaction]),
            "Every modifier becomes a hidden one."
        );
        s.item.mods[4].id = Some("EssenceAbyssSuffix".into());
        let mark = "It adds a hidden modifier. It takes the place of the Mark of the Abyssal Lord.";
        assert_eq!(does(&s, &[]), mark);
        assert_eq!(does(&s, &[left]), mark);
    }
}
