//! A modifier wanted, from words: "fire resistance=30" is the weakest tier
//! of "+(…)% to Fire Resistance" that is never under 30. For the Orbglass Agent
//! (`make-item`), which can only say what it wants; the "Make an item" tab
//! picks from the same choices with its lists, and starts a new modifier at
//! the same tier ([`usual`]).
//!
//! Words that fit several modifiers are never guessed at: a plan for another
//! modifier than the one meant costs the player currency. The ones that fit
//! are named instead, to choose from.

use super::kit::Kit;
use super::making_words::line;
use super::{Affix, ModDef, pool};

/// A new modifier is asked for at this tier or better: good enough to want,
/// without the price of the very best.
const USUAL_TIER: usize = 3;
/// How many are named when words fit several.
const NAMED: usize = 12;

/// The tiers of `of`'s type among `choices`, in their order.
pub fn tiers<'a>(choices: &[&'a ModDef], of: &ModDef) -> Vec<&'a ModDef> {
    choices
        .iter()
        .copied()
        .filter(|c| pool::kind(c) == pool::kind(of))
        .collect()
}

/// The choices (sorted, each type's best tier first) as one list a type.
pub fn kinds<'a>(choices: &[&'a ModDef]) -> Vec<Vec<&'a ModDef>> {
    let mut out: Vec<Vec<&ModDef>> = Vec::new();
    for c in choices {
        match out.iter_mut().find(|k| pool::kind(k[0]) == pool::kind(c)) {
            Some(kind) => kind.push(c),
            None => out.push(vec![c]),
        }
    }
    out
}

/// The tier a modifier starts at when none is named, of its `tiers` (the
/// best first).
pub fn usual<'a>(tiers: &[&'a ModDef], item_level: u32) -> &'a ModDef {
    let can: Vec<&&ModDef> = tiers.iter().filter(|t| t.level <= item_level).collect();
    can.get(USUAL_TIER - 1)
        .or(can.last())
        .copied()
        .unwrap_or(&tiers[0])
}

/// A wish in words: "fire resistance", "fire resistance=30", "prefix rarity
/// of items" (a ring can have that one on either side).
struct Wish {
    words: Vec<String>,
    side: Option<Affix>,
    /// The least it should roll.
    least: Option<f64>,
}

impl Wish {
    fn read(text: &str) -> Result<Wish, String> {
        let (what, least) = match text.rsplit_once('=') {
            Some((what, n)) => {
                // "30..", as `search_trade` writes its bounds.
                let n = n.trim().trim_end_matches("..").trim_end_matches('%');
                let least = n
                    .trim_start_matches('+')
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| {
                        format!("\"{text}\": after the equals sign there has to be one number")
                    })?;
                (what, Some(least.abs()))
            }
            None => (text, None),
        };
        // "+30% to Fire Resistance": the number is meant as one.
        let least = least.or(match rolls(what)[..] {
            [(_, one)] => Some(one),
            _ => None,
        });
        let mut words = bare(what);
        let mut side = None;
        for of in [Affix::Prefix, Affix::Suffix] {
            let name = of.label().to_lowercase();
            if words.contains(&name) {
                words.retain(|w| *w != name);
                side = Some(of);
            }
        }
        if words.is_empty() {
            return Err(format!("\"{text}\" names no modifier"));
        }
        Ok(Wish { words, side, least })
    }
}

/// A line's words without its numbers and signs, and without the little ones
/// people leave out. "+(10-20)% to Fire Resistance": fire, resistance.
fn bare(line: &str) -> Vec<String> {
    line.to_lowercase()
        .split(|c: char| !c.is_alphabetic() && c != '\'')
        .filter(|w| !matches!(*w, "" | "to" | "of" | "the" | "a" | "and" | "with"))
        .map(str::to_owned)
        .collect()
}

/// The least and the most each number of a line can be: "Adds (1-4) to (5-7)
/// Fire Damage" is 1 to 4 and 5 to 7. Without signs: "20% reduced" is -20 to the game and 20 to
/// whoever asks for it.
fn rolls(line: &str) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    // The number before was the start of a range: this one is its end.
    let mut range = false;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if !c.is_ascii_digit() {
            continue;
        }
        let mut end = at + 1;
        while let Some((i, c)) = chars.peek().copied() {
            let point = c == '.' && line[i + 1..].starts_with(|d: char| d.is_ascii_digit());
            if !c.is_ascii_digit() && !point {
                break;
            }
            end = i + 1;
            chars.next();
        }
        let n: f64 = line[at..end].parse().unwrap_or_default();
        match out.last_mut() {
            // "(-25--15)" goes down without its signs.
            Some((a, b)) if range => (*a, *b) = (n.min(*a), n.max(*b)),
            _ => out.push((n, n)),
        }
        range = !range && line[end..].starts_with(['-', '–', '—']);
    }
    out
}

/// The least and the most a tier rolls, each in one number: the first
/// line's, and the middle of "Adds 10 to 20", as a price check counts it.
fn reach(m: &ModDef, kit: &Kit) -> Option<(f64, f64)> {
    let lines = super::orbs::range_lines(m, &kit.descriptions);
    let rolls = rolls(lines.first()?);
    let n = rolls.len() as f64;
    let middle = |of: fn(&(f64, f64)) -> f64| rolls.iter().map(of).sum::<f64>() / n;
    (!rolls.is_empty()).then(|| (middle(|r| r.0), middle(|r| r.1)))
}

/// The least modifier that answers `wish`, of the `kinds` a base can have.
/// Errors are for whoever asked: what fits, or how good the best one is.
pub fn find<'a>(
    wish: &str,
    kinds: &[Vec<&'a ModDef>],
    kit: &Kit,
    item_level: u32,
) -> Result<&'a ModDef, String> {
    let asked = Wish::read(wish)?;
    let named: Vec<(Vec<String>, &Vec<&ModDef>)> =
        kinds.iter().map(|k| (bare(&line(k[0], kit)), k)).collect();
    let mut fit: Vec<_> = named
        .iter()
        .filter(|(words, k)| {
            asked.side.is_none_or(|s| s == k[0].affix)
                && asked.words.iter().all(|w| words.contains(w))
        })
        .collect();
    // "maximum life" is the plain one, not "increased maximum life".
    let exact = |words: &[String]| words.iter().all(|w| asked.words.contains(w));
    if fit.iter().any(|(words, _)| exact(words)) {
        fit.retain(|(words, _)| exact(words));
    }
    // One modifier can come from the orbs and, as a type of its own, from an
    // essence, reading the same: the one with the most tiers is the common
    // one, and which of them is meant can't be said in words.
    if fit.windows(2).all(|w| w[0].0 == w[1].0) {
        fit.sort_by_key(|(_, k)| std::cmp::Reverse(k.len()));
        fit.truncate(1);
    }
    let tiers = match fit[..] {
        [(_, tiers)] => tiers,
        [] => {
            return Err(format!(
                "nothing this base can have fits \"{wish}\". Ask with the base alone to see all it can have."
            ));
        }
        _ => {
            let mut names: Vec<String> = fit
                .iter()
                .take(NAMED)
                .map(|(_, k)| format!("\"{}\"", line(k[0], kit)))
                .collect();
            if fit.len() > NAMED {
                names.push(format!("and {} more", fit.len() - NAMED));
            }
            return Err(format!(
                "\"{wish}\" fits several modifiers, say which: {}",
                names.join(", ")
            ));
        }
    };
    let Some(least) = asked.least else {
        return Ok(usual(tiers, item_level));
    };
    // The weakest that will do is the cheapest to get. It has to do with any
    // roll: nothing here works on the rolls within a tier, so the odds of one
    // that only might reach it would be told as better than they are. Where
    // even the best tier isn't sure to, that one is the nearest there is.
    let sure = |m: &&&ModDef| reach(m, kit).is_some_and(|(low, _)| low >= least);
    let might = |m: &&&ModDef| reach(m, kit).is_some_and(|(_, high)| high >= least);
    let found = tiers.iter().rev().find(sure);
    found
        .or_else(|| tiers.iter().find(might))
        .copied()
        .ok_or_else(|| {
            format!(
                "\"{wish}\" is more than this base can roll: the best there is reads \"{}\"",
                line(tiers[0], kit)
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft::coe::CoeData;
    use crate::craft::{CraftData, StatRange, desc};

    /// Fire resistance in three tiers, life plain and as a percentage, and
    /// added damage: a line of each kind the words have to tell apart.
    fn kit() -> Kit {
        let tier = |id: &str, stats: &[(&str, i64, i64)], level| ModDef {
            id: id.into(),
            name: id.into(),
            affix: Affix::Suffix,
            level,
            families: vec![id.trim_end_matches(char::is_numeric).into()],
            stats: stats
                .iter()
                .map(|(id, min, max)| StatRange {
                    id: (*id).into(),
                    min: *min,
                    max: *max,
                })
                .collect(),
            enchant: false,
        };
        let text = "description\n\t1 fire\n\t1\n\t\t# \"{0:+d}% to Fire Resistance\"\n\
             description\n\t1 life\n\t1\n\t\t# \"{0:+d} to maximum Life\"\n\
             description\n\t1 more\n\t1\n\t\t# \"{0}% increased maximum Life\"\n\
             description\n\t2 low high\n\t1\n\t\t# # \"Adds {0} to {1} Cold Damage\"\n";
        let data = CraftData {
            mods: vec![
                tier("Fire3", &[("fire", 41, 45)], 82),
                tier("Fire2", &[("fire", 31, 35)], 60),
                tier("Fire1", &[("fire", 6, 10)], 1),
                tier("Life1", &[("life", 80, 99)], 1),
                tier("More1", &[("more", 5, 8)], 1),
                tier("Cold2", &[("low", 5, 8), ("high", 12, 16)], 40),
                tier("Cold1", &[("low", 1, 2), ("high", 3, 4)], 1),
            ],
            descriptions: desc::parse(text, |_| true),
            ..CraftData::default()
        };
        Kit::new(data, CoeData::default())
    }

    fn found(wish: &str, level: u32) -> Result<String, String> {
        let kit = kit();
        let all: Vec<&ModDef> = kit.data.mods.iter().collect();
        find(wish, &kinds(&all), &kit, level).map(|m| m.id.clone())
    }

    #[test]
    fn a_value_asks_for_the_weakest_tier_that_is_sure_to_reach_it() {
        for (wish, id) in [
            ("fire resistance=30", "Fire2"),
            ("Fire Resistance = 45%", "Fire3"),
            // 6 to 10 might be under it.
            ("+7% to Fire Resistance", "Fire2"),
            ("+6% to Fire Resistance", "Fire1"),
            ("fire resistance=36..", "Fire3"),
            // The middle of 5 and 12, and of 1 and 3.
            ("adds cold damage=8", "Cold2"),
            ("cold damage=2", "Cold1"),
        ] {
            assert_eq!(found(wish, 82).as_deref(), Ok(id), "{wish}");
        }
        let why = found("fire resistance=60", 82).unwrap_err();
        assert!(why.contains("+(41-45)% to Fire Resistance"), "{why}");
        assert!(found("fire resistance=lots", 82).is_err());
    }

    /// As in the window: the third tier the item level allows.
    #[test]
    fn without_a_value_it_starts_where_the_window_does() {
        assert_eq!(found("fire resistance", 82).as_deref(), Ok("Fire1"));
        assert_eq!(found("cold damage", 82).as_deref(), Ok("Cold1"));
    }

    #[test]
    fn words_that_fit_several_are_not_guessed_at() {
        // The plain one is named whole; the other holds more words.
        assert_eq!(found("maximum life", 82).as_deref(), Ok("Life1"));
        assert_eq!(found("increased life", 82).as_deref(), Ok("More1"));
        let why = found("life", 82).unwrap_err();
        assert!(
            why.contains("to maximum Life") && why.contains("increased maximum Life"),
            "{why}"
        );
        let why = found("spirit", 82).unwrap_err();
        assert!(why.contains("nothing this base can have"), "{why}");
        assert!(found("=30", 82).is_err());
        // Every one of the kit's is a suffix.
        assert_eq!(found("suffix maximum life", 82).as_deref(), Ok("Life1"));
        assert!(found("prefix maximum life", 82).is_err());
    }

    #[test]
    fn a_lines_most_is_read_off_its_words() {
        assert_eq!(
            rolls("Adds (1-4) to (5-7) Fire Damage"),
            [(1.0, 4.0), (5.0, 7.0)]
        );
        assert_eq!(
            rolls("(0.5-1.25)% of damage, 3 times"),
            [(0.5, 1.25), (3.0, 3.0)]
        );
        assert_eq!(rolls("nothing"), []);
    }
}
