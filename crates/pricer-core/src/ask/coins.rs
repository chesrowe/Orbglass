//! The currency an answer speaks of, so that the window can draw its orb
//! beside the word (Ches, 2026-12-27: "whenever it referred to different
//! types of currency, if it could draw the orb there as well... that would
//! also help new players memorizing").
//!
//! Prices are written the way players say them, "two divines", "5 div",
//! "30 ex", and Claude marks none of those as a name. Half of the short
//! words are also other words of the game (chaos damage, an exalted item, a
//! Vaal area), so those count only right after an amount, and not when
//! what they belong to follows.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::items;

/// What players call a currency, and its name in the game. `true`: the word
/// means nothing else, so it needs no amount before it.
const SHORT: [(&str, &str, bool); 30] = [
    ("div", "Divine Orb", false),
    ("divs", "Divine Orb", true),
    ("divine", "Divine Orb", false),
    ("divines", "Divine Orb", true),
    ("ex", "Exalted Orb", false),
    ("exs", "Exalted Orb", false),
    ("exalt", "Exalted Orb", false),
    ("exalts", "Exalted Orb", true),
    ("exalted", "Exalted Orb", false),
    ("exalteds", "Exalted Orb", true),
    ("chaos", "Chaos Orb", false),
    ("regal", "Regal Orb", false),
    ("regals", "Regal Orb", true),
    ("annul", "Orb of Annulment", false),
    ("annuls", "Orb of Annulment", true),
    ("mirror", "Mirror of Kalandra", false),
    ("mirrors", "Mirror of Kalandra", false),
    ("vaal", "Vaal Orb", false),
    ("vaals", "Vaal Orb", true),
    ("alch", "Orb of Alchemy", false),
    ("alchs", "Orb of Alchemy", true),
    ("aug", "Orb of Augmentation", false),
    ("augs", "Orb of Augmentation", true),
    ("transmute", "Orb of Transmutation", false),
    ("transmutes", "Orb of Transmutation", false),
    ("chance", "Orb of Chance", false),
    ("annulment", "Orb of Annulment", false),
    ("alchemy", "Orb of Alchemy", false),
    ("augmentation", "Orb of Augmentation", false),
    ("transmutation", "Orb of Transmutation", false),
];

/// Amounts in words, as far as a price is written so.
const AMOUNTS: [&str; 18] = [
    "a", "an", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve", "fifteen", "twenty", "half", "few",
];

/// After one of the short words, what makes it that word's and no price:
/// "20 chaos damage", "a divine shrine".
const NOT_A_PRICE: [&str; 18] = [
    "damage",
    "dot",
    "dps",
    "res",
    "resist",
    "resistance",
    "resistances",
    "skill",
    "skills",
    "spell",
    "shrine",
    "item",
    "area",
    "side",
    "image",
    "images",
    "modifier",
    "mod",
];

/// `text` in parts, each with the currency it ends on (its name in the
/// game's list), or none.
pub fn coins(text: &str) -> Vec<(&str, Option<&'static str>)> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next().expect("not at the end");
        let starts = c.is_alphabetic() && !text[..at].ends_with(|b: char| b.is_alphabetic());
        if !starts {
            at += c.len_utf8();
            continue;
        }
        if let Some((len, name)) = full(rest).or_else(|| short(&text[..at], rest)) {
            at += len;
            out.push((&text[from..at], Some(name)));
            from = at;
        } else {
            at += word(rest).len();
        }
    }
    if from < text.len() {
        out.push((&text[from..], None));
    }
    out
}

/// The letters `text` starts with.
fn word(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(text.len());
    &text[..end]
}

/// A currency's whole name at the start of `text`, one or more of it: how
/// long it is there, and the name.
fn full(text: &str) -> Option<(usize, &'static str)> {
    static BY_WORD: OnceLock<HashMap<String, Vec<(String, &'static str)>>> = OnceLock::new();
    let names = BY_WORD.get_or_init(|| {
        let mut by_word: HashMap<String, Vec<(String, &'static str)>> = HashMap::new();
        for item in items::index().currencies() {
            let name = item.name.as_str();
            // One word alone could be any word.
            if !name.contains(' ') {
                continue;
            }
            let lower = name.to_lowercase();
            // "Orbs of Annulment", "Divine Orbs".
            let many = match lower.split_once("orb of ") {
                Some((before, after)) => format!("{before}orbs of {after}"),
                None => format!("{lower}s"),
            };
            for written in [many, lower] {
                by_word
                    .entry(word(&written).to_owned())
                    .or_default()
                    .push((written, name));
            }
        }
        for names in by_word.values_mut() {
            names.sort_by_key(|(written, _)| std::cmp::Reverse(written.len()));
        }
        by_word
    });
    names
        .get(&word(text).to_lowercase())?
        .iter()
        .find_map(|(written, name)| {
            // A curly apostrophe, as models like them, is three bytes for one.
            let mut len = 0;
            let mut found = text.chars();
            for w in written.chars() {
                let c = found.next()?;
                let same = c.to_lowercase().eq(w.to_lowercase()) || (w == '\'' && c == '\u{2019}');
                if !same {
                    return None;
                }
                len += c.len_utf8();
            }
            (!found.next().is_some_and(char::is_alphabetic)).then_some((len, *name))
        })
}

/// A short word for a currency at the start of `text`, with an amount at the
/// end of `before` where it needs one.
fn short(before: &str, text: &str) -> Option<(usize, &'static str)> {
    let said = word(text);
    let lower = said.to_lowercase();
    let (_, name, plain) = SHORT.iter().find(|(s, ..)| *s == lower)?;
    // "a non-div item", "the ex-owner".
    let after = &text[said.len()..];
    let joined = after.strip_prefix(['-', '\'', '\u{2019}']);
    if joined.is_some_and(|rest| rest.starts_with(char::is_alphabetic)) {
        return None;
    }
    // "a chance to Poison" is in half of the game's own lines, so an amount in
    // words says nothing here.
    if lower == "chance" && !before.trim_end().ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if !plain && !amount(before) {
        return None;
    }
    let next = word(after.trim_start()).to_lowercase();
    (!NOT_A_PRICE.contains(&next.as_str())).then_some((said.len(), *name))
}

/// Whether `before` ends in an amount: "5 ", "2.5", "1,200 ", "two ".
fn amount(before: &str) -> bool {
    let before = before.trim_end();
    if before.ends_with(|c: char| c.is_ascii_digit()) {
        return true;
    }
    let start = before.rfind(|c: char| !c.is_alphabetic()).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    AMOUNTS.contains(&before[start..].to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&'static str> {
        let parts = coins(text);
        assert_eq!(
            parts.iter().map(|p| p.0).collect::<String>(),
            text,
            "nothing is lost"
        );
        parts.into_iter().filter_map(|p| p.1).collect()
    }

    #[test]
    fn a_price_has_its_orb_however_it_is_written() {
        for text in [
            "I found this for two divines.",
            "It costs 5 div",
            "about 2.5 divine, instantly",
            "5div each",
            "Save up your divines",
            "a Divine Orb",
            "three divine orbs",
            "one div more",
        ] {
            assert_eq!(found(text), ["Divine Orb"], "{text}");
        }
        assert_eq!(
            found("20 to 30 ex, 1,200 exalted or 3 chaos; Orbs of Annulment"),
            [
                "Exalted Orb",
                "Exalted Orb",
                "Chaos Orb",
                "Orb of Annulment"
            ]
        );
        // The longest name, and an apostrophe of either kind.
        assert_eq!(found("Greater Exalted Orbs"), ["Greater Exalted Orb"]);
        assert_eq!(
            found("Hinekora\u{2019}s Lock, Artificer's Orb"),
            ["Hinekora's Lock", "Artificer's Orb"]
        );
        // The orb comes right after its word.
        assert_eq!(
            coins("Pay 2 div now"),
            [("Pay 2 div", Some("Divine Orb")), (" now", None)]
        );
    }

    #[test]
    fn the_same_words_meaning_something_else_have_none() {
        for text in [
            "+17% to Chaos Resistance",
            "20 chaos damage",
            "Adds 5 to 9 Chaos damage",
            "a Vaal side area",
            "ex-Templar",
            "an example",
            "10% chance",
            "individual div",
            "Mirror images",
            "Divine Shield",
            "",
        ] {
            assert_eq!(found(text), Vec::<&str>::new(), "{text}");
        }
    }

    /// Models write curly apostrophes, which are three bytes long: looking one
    /// byte past it broke off the drawing, and the overlay with it.
    #[test]
    fn a_curly_apostrophe_after_a_short_word_is_no_trouble() {
        for text in [
            "2 divine\u{2019}s worth",
            "the ex\u{2019}s",
            "5 chaos\u{2019}",
        ] {
            found(text);
        }
        assert_eq!(found("5 div\u{2019}, no more"), ["Divine Orb"]);
        assert_eq!(found("the vaals\u{2019} price"), ["Vaal Orb"]);
    }

    /// "a chance" is in half of the game's own lines, and is never an orb.
    #[test]
    fn a_chance_to_do_something_is_no_orb() {
        for text in [
            "It gives you a chance to Poison on hit",
            "there's a chance of it",
            "One chance is all you get",
        ] {
            assert_eq!(found(text), Vec::<&str>::new(), "{text}");
        }
        assert_eq!(found("an Orb of Chance"), ["Orb of Chance"]);
    }

    /// Each has a picture to draw.
    #[test]
    fn every_currency_named_is_in_the_games_list_with_its_picture() {
        for (_, name, _) in SHORT {
            let item = items::index().base(name);
            assert!(item.is_some_and(|i| i.art.is_some()), "{name}");
        }
    }
}
