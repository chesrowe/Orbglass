//! Runes that can never be taken out, said beside each item that has one.
//!
//! A few runes and soul cores are "socket-bound": once in a socket they
//! can't be removed or replaced. A listing gives a rune's line and never its
//! name, so nothing in it warns of that, and Claude once told Ches to buy a
//! dagger and replace just such a rune (2026-12-27). The rule is in Claude's
//! instructions too, but a rule has to be remembered and a rune recognised:
//! here the item itself says it, in every answer that shows one.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::{data, trade::plain_text};

/// What the note is called in an item: read by Claude, so it says what it
/// means.
const KEY: &str = "permanent_rune";

/// A command's answer with a note on each item that has a socket-bound rune.
/// One that isn't JSON (the history's text) shows no items and is left as
/// it is.
pub fn mark(output: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(output) else {
        return output.to_owned();
    };
    if walk(&mut value) {
        value.to_string()
    } else {
        output.to_owned()
    }
}

/// Notes the runes of each item in `value`; whether there were any.
fn walk(value: &mut Value) -> bool {
    match value {
        Value::Array(list) => list.iter_mut().fold(false, |any, v| walk(v) | any),
        Value::Object(map) => {
            let below = map.values_mut().fold(false, |any, v| walk(v) | any);
            let mut names: Vec<&str> = rune_lines(map).iter().filter_map(|l| rune(l)).collect();
            names.sort_unstable();
            names.dedup();
            if names.is_empty() {
                return below;
            }
            map.insert(KEY.into(), note(&names).into());
            true
        }
        _ => false,
    }
}

fn note(names: &[&str]) -> String {
    format!(
        "{}: already in a socket of this item and can never be taken out or replaced, so \
         that socket can't take another rune",
        names.join(" and ")
    )
}

/// The rune lines an object has itself, in each way the commands write an
/// item: the site's own listing, a price check's or a trade search's mods,
/// an item's text as Path of Building writes it (`{enchant}{rune}...`) or
/// as the game copies it (`... (rune)`).
fn rune_lines(map: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |text: &str| out.extend(text.lines().map(|l| plain_text(l.trim())));
    for (key, value) in map {
        match value {
            Value::Array(list) if key == "runeMods" => {
                for m in list {
                    let text = m.as_str().or_else(|| m["description"].as_str());
                    add(text.unwrap_or_default());
                }
            }
            Value::Array(list) => {
                for m in list.iter().filter(|m| m["kind"] == "rune") {
                    add(m["text"].as_str().unwrap_or_default());
                }
            }
            Value::String(text) => {
                for line in text.lines().map(str::trim) {
                    if let Some(line) = line.strip_suffix("(rune)") {
                        add(line);
                    } else if let Some((marks, line)) = line.rsplit_once('}')
                        && marks.contains("{rune")
                    {
                        add(line);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Said to the player of an item with these rune lines, if one is
/// socket-bound: they may be about to buy it for its socket.
pub fn warning<'a>(rune_lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut names: Vec<&str> = rune_lines.into_iter().filter_map(rune).collect();
    names.sort_unstable();
    names.dedup();
    (!names.is_empty()).then(|| format!("{} can never be taken out of it", names.join(" and ")))
}

/// The socket-bound rune a line on an item is of. Only for a line that no
/// rune which can be replaced gives as well.
fn rune(line: &str) -> Option<&'static str> {
    static BY_LINE: OnceLock<HashMap<String, String>> = OnceLock::new();
    BY_LINE
        .get_or_init(|| {
            let runes: HashMap<String, Vec<String>> =
                serde_json::from_str(data::SOCKET_BOUND_JSON).unwrap_or_default();
            let mut by_line: HashMap<String, Vec<String>> = HashMap::new();
            for (name, lines) in runes {
                for line in lines {
                    by_line.entry(line).or_default().push(name.clone());
                }
            }
            by_line
                .into_iter()
                .map(|(line, mut names)| {
                    // A few lines are of several of them: any of the names.
                    names.sort_unstable();
                    (line, names.join(" or "))
                })
                .collect()
        })
        .get(&without_numbers(line))
        .map(String::as_str)
}

/// `Can have 1 additional Crafted Modifier` ->
/// `Can have # additional Crafted Modifier`, as the list has it.
fn without_numbers(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.trim().chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_digit() {
            out.push(c);
            continue;
        }
        out.push('#');
        // The rest of the number, with its decimals; a full stop after it
        // isn't one of them.
        while let Some(&next) = chars.peek() {
            let decimal = next == '.' && {
                let mut ahead = chars.clone();
                ahead.next();
                ahead.next().is_some_and(|c| c.is_ascii_digit())
            };
            if !next.is_ascii_digit() && !decimal {
                break;
            }
            chars.next();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::FetchedItem;
    use serde_json::json;

    fn marked(answer: &Value) -> Value {
        serde_json::from_str(&mark(&answer.to_string())).unwrap()
    }

    /// The dagger Ches was told to buy and put another rune in.
    #[test]
    fn a_listing_says_that_its_rune_can_never_be_taken_out() {
        let line = "Can have 1 additional Crafted Modifier";
        let listed: FetchedItem = serde_json::from_value(json!({
            "name": "Skull Sever", "typeLine": "Hexed Blade", "baseType": "Hexed Blade",
            "sockets": [{ "group": 0 }], "runeMods": [line],
        }))
        .unwrap();
        assert_eq!(listed.details().sockets, 1);
        // As each command writes a listing, or an item.
        for item in [
            serde_json::to_value(listed.details()).unwrap(),
            json!({ "runeMods": ["Can have 1 additional [Crafted] Modifier"] }),
            json!({ "runeMods": [{ "description": line, "mods": [] }] }),
            json!({ "text": format!("Skull Sever\nHexed Blade\n{{enchant}}{{rune}}{line}") }),
            json!({ "text": format!("Skull Sever\nHexed Blade\n{line} (rune)") }),
        ] {
            let got = marked(&json!({ "listings": [{ "price": 5, "item": item }] }));
            let note = got["listings"][0]["item"][KEY].as_str();
            let note = note.unwrap_or_else(|| panic!("no note: {got}"));
            assert!(note.starts_with("Astrid's Creativity:"), "{note}");
            assert!(note.contains("never be taken out or replaced"), "{note}");
        }
    }

    #[test]
    fn a_rune_that_can_be_replaced_and_a_mod_of_the_item_get_no_note() {
        for item in [
            json!({ "mods": [{ "text": "+30 to maximum Life", "kind": "rune" }] }),
            // Crown of Thorns' own, not the rune made of it.
            json!({ "mods": [{ "text": "Pain Attunement", "kind": "explicit" }] }),
            json!({ "text": "Crown of Thorns\nPain Attunement" }),
        ] {
            let answer = item.to_string();
            assert_eq!(mark(&answer), answer);
        }
        assert_eq!(mark("two deaths"), "two deaths");
    }

    /// Every name is one of the game's socketables, and the lines are as
    /// lines are looked up.
    #[test]
    fn the_list_can_be_looked_up() {
        let runes: HashMap<String, Vec<String>> =
            serde_json::from_str(data::SOCKET_BOUND_JSON).unwrap();
        assert!(runes.len() > 80, "{}", runes.len());
        for (name, lines) in &runes {
            for line in lines {
                assert!(
                    rune(line).unwrap().contains(name.as_str()),
                    "{name}: {line}"
                );
            }
        }
        // It was read off Ches's own dagger: not one of these.
        assert!(!runes.contains_key("Farrul's Rune of the Hunt"));
        assert_eq!(
            without_numbers("Adds 1.5 to 12 per 3."),
            "Adds # to # per #."
        );
    }
}
