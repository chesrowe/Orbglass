//! The items an answer names, as links (Ches, 2026-12-27: "the chat should
//! be able to link items"): pointing at one shows what it is, and a click
//! goes where that item can be bought or priced.
//!
//! Claude writes only words, and is never asked for a link: it could get
//! one wrong, or be talked into one by a listing's text. The links are the
//! app's own. Every tool's answer goes past [`Goods::learn`], whole, before
//! it is cut down for Claude, and what is found there (listings, prices,
//! what the character wears) is kept by name. An answer that says "Sol
//! Bane" is then matched against those names, and what the app doesn't know
//! stays plain words.
//!
//! Two ways a name is found in an answer ([`linked`]):
//!
//! - Marked, `[[Sol Bane]]`, as the instructions ask. A marked name may also
//!   be one no tool gave: a unique, a rune or a currency out of the game's
//!   own list.
//! - Unmarked, when a tool named it. Models forget marks, and the first
//!   answer Ches wanted links in had none. Never for a bare base type
//!   ("Ruby Ring"): in a sentence that means the kind of item, not the one
//!   listing that happened to be found.

use std::collections::HashMap;

use serde_json::Value;

use super::{Line, Piece};
use crate::item::Rarity;
use crate::items::{self, Namespace};
use crate::price::amount_text;
use crate::trade::{FetchResult, ModGroup};
use crate::{category, debuffs, socketables};

/// The only site a tool's answer may send the player to. The addresses in
/// one are the app's own, but they stand beside words sellers wrote.
const TRADE_SITE: &str = "https://www.pathofexile.com/";

/// What an item is, for the colour of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Unique,
    Rare,
    Magic,
    Normal,
    /// Currency, runes and whatever else is sold by the stack.
    Stack,
}

/// What a click on the item's name does.
#[derive(Debug, Clone, PartialEq)]
pub enum Click {
    /// Opens this very listing on the trade site.
    Listing(Box<FetchResult>),
    /// Opens the trade search it was found in.
    Page(String),
    /// Shows it among the character's items.
    Items,
    /// Checks its price in the app: the item's text, as if copied.
    Price(String),
    /// Nothing to open: a plain base type.
    Nothing,
}

impl Click {
    /// What the click does, said under the tooltip.
    pub fn words(&self) -> Option<&'static str> {
        match self {
            Click::Listing(_) => Some("Click to open this listing on the trade site"),
            Click::Page(_) => Some("Click to open the search it was found in"),
            Click::Items => Some("Click to see it on My character's Items tab"),
            Click::Price(_) => Some("Click to check its price"),
            Click::Nothing => None,
        }
    }
}

/// An item an answer may name.
#[derive(Debug, Clone, PartialEq)]
pub struct Good {
    /// Its own name, or its base type when it has none.
    pub name: String,
    /// Its base type (or what sort of thing it is); empty when that is all
    /// `name` says.
    pub base: String,
    pub kind: Kind,
    /// Its picture in the game's files.
    pub art: Option<String>,
    /// "3 divine", "You wear it: Ring 1"...
    pub notes: Vec<String>,
    /// What it does, a line each.
    pub lines: Vec<String>,
    pub click: Click,
    /// The trade site's own listing of it, when it is one for sale: what
    /// the "Travel to hideout" button needs, whatever a click opens.
    pub listing: Option<Box<FetchResult>>,
}

/// Where a command's answer has a listing as the trade site gave it, beside
/// the app's own summary of it (`trade-search --whole`). For the window
/// alone: [`super::compact`] leaves it out of what Claude reads.
pub const WHOLE: &str = "site_listing";

impl Good {
    /// Whether its name is only a kind of item, as a plain base type's is.
    fn nameless(&self) -> bool {
        self.base.is_empty() && self.kind != Kind::Stack
    }
}

/// The items this chat has met, by name.
#[derive(Debug, Clone, Default)]
pub struct Goods {
    by_name: HashMap<String, Good>,
    /// The names that may be linked unmarked, by their first word, the
    /// longest first: an answer is looked through on every frame it shows.
    by_word: HashMap<String, Vec<String>>,
}

/// The name as it is looked up: models like curly apostrophes, and a name
/// may open a sentence or not.
fn key(name: &str) -> String {
    name.trim().replace('\u{2019}', "'").to_lowercase()
}

/// A skill or a debuff, which the window draws with its icon.
fn has_icon(name: &str) -> bool {
    debuffs::named(name).is_some()
        || items::skill_art(name).is_some()
        || items::index()
            .find(name)
            .any(|i| i.namespace == Namespace::Gem)
}

impl Goods {
    /// Takes in what a tool answered (its whole JSON): the items in it, for
    /// [`Goods::add`].
    pub fn learn(answer: &str) -> Vec<Good> {
        let mut out = Vec::new();
        if let Ok(value) = serde_json::from_str::<Value>(answer) {
            walk(&value, None, None, &mut out);
        }
        out
    }

    /// Adds one answer's items. The newest answer is the one being talked
    /// about, so its items take the place of others of the same name. Within
    /// an answer the first stays: lists come best first.
    pub fn add(&mut self, found: Vec<Good>) {
        let mut seen = std::collections::HashSet::new();
        for good in found {
            let key = key(&good.name);
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            // A line of the Market is less than a listing, or than the one
            // the character wears.
            if matches!(good.click, Click::Price(_))
                && self
                    .by_name
                    .get(&key)
                    .is_some_and(|g| !matches!(g.click, Click::Price(_)))
            {
                continue;
            }
            if !good.nameless() && !has_icon(&good.name) {
                let first = first_word(&good.name).to_owned();
                let names = self.by_word.entry(first).or_default();
                if !names.contains(&good.name) {
                    names.push(good.name.clone());
                    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
                }
            }
            self.by_name.insert(key, good);
        }
    }

    /// The item a marked name means: one a tool gave, else one of the
    /// game's list. "Sol Bane, Storm Dagger" finds it too.
    pub fn find(&self, name: &str) -> Option<Good> {
        let name = name.trim().replace('\u{2019}', "'");
        let short = name.split(", ").next().unwrap_or(&name);
        self.by_name
            .get(&key(&name))
            .or_else(|| self.by_name.get(&key(short)))
            .cloned()
            .or_else(|| known(&name))
            .or_else(|| known(short))
    }

    /// The learned name that starts here and is a whole word at its end.
    fn starts(&self, text: &str) -> Option<&str> {
        self.by_word
            .get(first_word(text))?
            .iter()
            .find(|n| {
                text.strip_prefix(n.as_str())
                    .is_some_and(|after| !after.starts_with(char::is_alphanumeric))
            })
            .map(String::as_str)
    }
}

/// Letters up to the first that is none ("Farrul" of "Farrul's Rune"), so
/// that a curly apostrophe or a comma after a name makes no difference.
fn first_word(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_alphanumeric())
        .unwrap_or(text.len());
    &text[..end]
}

/// An answer's text as lines to draw, as [`super::lines`], with the items in
/// it as [`Piece::Item`].
pub fn linked(text: &str, goods: &Goods) -> Vec<Line> {
    let mut lines = super::lines(text);
    for line in &mut lines {
        let pieces = std::mem::take(&mut line.pieces);
        for piece in pieces {
            match piece {
                Piece::Named(n) if !has_icon(&n) && goods.find(&n).is_some() => {
                    line.pieces.push(Piece::Item(n));
                }
                Piece::Text(t) => split(&t, goods, Piece::Text, &mut line.pieces),
                Piece::Bold(t) => split(&t, goods, Piece::Bold, &mut line.pieces),
                other => line.pieces.push(other),
            }
        }
    }
    lines
}

/// The learned names in `text` as pieces of their own, the rest as `plain`.
fn split(text: &str, goods: &Goods, plain: fn(String) -> Piece, out: &mut Vec<Piece>) {
    let mut from = 0;
    let mut at = 0;
    let mut in_word = false;
    while let Some(c) = text[at..].chars().next() {
        if !in_word
            && c.is_alphanumeric()
            && let Some(name) = goods.starts(&text[at..])
        {
            if from < at {
                out.push(plain(text[from..at].to_owned()));
            }
            out.push(Piece::Item(name.to_owned()));
            at += name.len();
            from = at;
            continue;
        }
        in_word = c.is_alphanumeric();
        at += c.len_utf8();
    }
    if from < text.len() {
        out.push(plain(text[from..].to_owned()));
    }
}

/// Everything in a tool's answer that is an item, wherever it stands: the
/// tools' answers have a dozen shapes, and an item looks the same in all.
/// `url` is the nearest search page around it, `score` how much better than
/// what is worn it is.
fn walk(v: &Value, url: Option<&str>, score: Option<f64>, out: &mut Vec<Good>) {
    let o = match v {
        Value::Array(list) => {
            for v in list {
                walk(v, url, None, out);
            }
            return;
        }
        Value::Object(o) => o,
        _ => return,
    };
    let url = v["url"]
        .as_str()
        .filter(|u| u.starts_with(TRADE_SITE))
        .or(url);
    if v["id"].is_string() && v["listing"].is_object() && v["item"].is_object() {
        out.extend(listing(v, score));
        return;
    }
    if let Some(title) = v["details"]["title"].as_str()
        && let Some(price) = money(&v["price"])
    {
        let whole = serde_json::from_value(v[WHOLE].clone()).ok();
        out.push(summary(title, &v["details"], price, url, whole));
        return;
    }
    if let Some(slot) = v["slot"].as_str()
        && v["item"].is_object()
    {
        out.extend(owned(&v["item"], &format!("You wear it: {slot}")));
        return;
    }
    if v["goes_in"].is_array() {
        out.extend(owned(v, "In your build, not worn"));
        return;
    }
    if let Some(name) = v["name"].as_str()
        && let Some(price) = money(&v["price"])
        && let Some(mut good) = known(name)
        && matches!(good.click, Click::Price(_))
    {
        good.notes.push(format!("About {price}"));
        out.push(good);
    }
    let own_score = v["score"]["score"].as_f64();
    for v in o.values() {
        walk(v, url, own_score, out);
    }
}

fn money(v: &Value) -> Option<String> {
    let currency = v["currency"].as_str().filter(|c| !c.is_empty())?;
    Some(format!("{} {currency}", amount_text(v["amount"].as_f64()?)))
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_owned()
}

/// The name shown, and the base beside it.
fn names(name: String, base: String) -> (String, String) {
    if name.is_empty() || name == base {
        (base, String::new())
    } else {
        (name, base)
    }
}

/// A listing as the trade site gave it.
fn listing(v: &Value, score: Option<f64>) -> Option<Good> {
    let result: FetchResult = serde_json::from_value(v.clone()).ok()?;
    let details = result.item.details();
    let (name, base) = names(
        result.item.name.trim().to_owned(),
        result.item.type_line.trim().to_owned(),
    );
    let mut notes = Vec::new();
    // Without the seller: it is bought from the listing itself.
    if let Some(p) = &result.listing.price {
        notes.push(format!("{} {}", amount_text(p.amount), p.currency));
    }
    if let Some(s) = score {
        notes.push(format!(
            "{} against what you wear",
            crate::trader::score_text(s)
        ));
    }
    notes.extend(socketables::bound_warning(
        details
            .mods
            .iter()
            .filter(|m| m.kind == ModGroup::Rune)
            .map(|m| m.text.as_str()),
    ));
    let kind = match result.item.rarity.as_deref() {
        Some("Unique") => Kind::Unique,
        Some("Rare") => Kind::Rare,
        Some("Magic") => Kind::Magic,
        _ => Kind::Normal,
    };
    Some(Good {
        name,
        base,
        kind,
        art: details.art,
        notes,
        lines: [
            details.properties,
            details.mods.into_iter().map(|m| m.text).collect(),
        ]
        .concat(),
        listing: Some(Box::new(result.clone())),
        click: Click::Listing(Box::new(result)),
    })
}

/// A listing as the app's own summaries have it: the item, but not what the
/// trade site finds that one listing by. The search it came from is the
/// nearest there is.
/// `whole` is that one, where the answer has it too.
fn summary(
    title: &str,
    d: &Value,
    price: String,
    url: Option<&str>,
    whole: Option<FetchResult>,
) -> Good {
    let own = text(&d["name"]);
    let base = title
        .strip_prefix(own.as_str())
        .map_or(title, |rest| rest.trim_start_matches(", "))
        .to_owned();
    let (name, base) = names(own, base);
    let kind = if base.is_empty() {
        Kind::Normal
    } else if items::index()
        .find(&name)
        .any(|i| i.namespace == Namespace::Unique)
    {
        Kind::Unique
    } else {
        Kind::Rare
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mods = list(&d["mods"]);
    Good {
        name,
        base,
        kind,
        art: d["art"].as_str().map(str::to_owned),
        notes: std::iter::once(price)
            .chain(socketables::bound_warning(
                mods.iter()
                    .filter(|m| m["kind"] == "rune")
                    .filter_map(|m| m["text"].as_str()),
            ))
            .collect(),
        lines: list(&d["properties"])
            .iter()
            .map(text)
            .chain(mods.iter().map(|m| text(&m["text"])))
            .collect(),
        click: url.map_or(Click::Nothing, |u| Click::Page(u.to_owned())),
        listing: whole.map(Box::new),
    }
}

/// An item of the character's own, as the build has it.
fn owned(v: &Value, note: &str) -> Option<Good> {
    let (name, base) = names(text(&v["name"]), text(&v["base"]));
    if name.is_empty() {
        return None;
    }
    let kind = match v["rarity"].as_str().unwrap_or_default() {
        r if r.eq_ignore_ascii_case("unique") => Kind::Unique,
        r if r.eq_ignore_ascii_case("rare") => Kind::Rare,
        r if r.eq_ignore_ascii_case("magic") => Kind::Magic,
        _ => Kind::Normal,
    };
    let index = items::index();
    let art = index
        .find(&name)
        .chain(index.find(&base))
        .find_map(|i| i.art.clone());
    let lines = if let Some(mods) = v["mods"].as_array() {
        mods.iter()
            .flat_map(|m| m["lines"].as_array().cloned().unwrap_or_default())
            .map(|l| text(&l["text"]))
            .collect()
    } else {
        // The build's own text of it: what it does stands after the line
        // that counts the implicits, each with marks for the calculator.
        text(&v["text"])
            .lines()
            .skip_while(|l| !l.starts_with("Implicits:"))
            .skip(1)
            .map(|l| l.rsplit('}').next().unwrap_or(l).trim().to_owned())
            .collect()
    };
    Some(Good {
        name,
        base,
        kind,
        art,
        notes: vec![note.to_owned()],
        lines,
        click: Click::Items,
        listing: None,
    })
}

/// An item the player pasted into the question, as the game copied it: shown
/// as its name, so that thirty lines of it don't bury the question. `None`
/// for anything else, which stays the words it is.
///
/// Only a paste that is one item and nothing more: with words round it, or a
/// second item after it, folding it up would hide what was written.
pub fn pasted(copied: &str) -> Option<Good> {
    let starts = |l: &&str| l.starts_with("Item Class:") || l.starts_with("Rarity:");
    let first = copied.lines().map(str::trim).find(|l| !l.is_empty())?;
    let rarities = copied
        .lines()
        .filter(|l| l.trim_start().starts_with("Rarity:"));
    if !starts(&first) || rarities.count() != 1 {
        return None;
    }
    let item = crate::parse::parse(copied).ok()?;
    let kind = match item.rarity {
        Rarity::Unique => Kind::Unique,
        Rarity::Rare => Kind::Rare,
        Rarity::Magic => Kind::Magic,
        Rarity::Normal | Rarity::Quest => Kind::Normal,
        Rarity::Gem | Rarity::Currency | Rarity::DivinationCard => Kind::Stack,
        Rarity::Other(_) => return None,
    };
    let (name, base) = names(
        item.name.trim().to_owned(),
        item.base_type.clone().unwrap_or_default(),
    );
    if name.is_empty() {
        return None;
    }
    let index = items::index();
    let art = index
        .find(&name)
        .chain(index.find(&base))
        .find_map(|i| i.art.clone());
    // The part under the names holds its damage or defences, when it has any.
    let properties = copied
        .split("--------")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Requires") && !l.starts_with("Item Level"));
    let mods = item.mods.iter().flat_map(|m| &m.lines).map(|l| &*l.text);
    let mut lines: Vec<String> = properties.chain(mods).map(str::to_owned).collect();
    if item.mods.is_empty() {
        // A rune's copy says what it does in prose; the game's list has it
        // a line for each kind of item.
        lines.extend(known(&name).into_iter().flat_map(|g| g.lines));
    }
    Some(Good {
        name,
        base,
        kind,
        art,
        notes: Vec::new(),
        lines,
        click: Click::Price(copied.to_owned()),
        listing: None,
    })
}

/// The question as Claude gets it: what was typed, then the whole text of
/// each item pasted with it. Only the window folds an item up to its name.
pub fn with_items(typed: &str, copied: &[&str]) -> String {
    let mut out = typed.trim().to_owned();
    for text in copied {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(text.trim());
    }
    out
}

/// An item of the game's list by its exact name: a unique, anything sold by
/// the stack (currency, a rune, an omen), or a base type.
fn known(name: &str) -> Option<Good> {
    let index = items::index();
    if let Some(u) = index.find(name).find(|i| i.namespace == Namespace::Unique) {
        let base = u.unique_base.clone().unwrap_or_default();
        // The app prices what is copied in the game, so it is handed what
        // the game would copy, as far as a price needs it.
        let class = category::of_base(&base).and_then(category::class_for);
        return Some(Good {
            name: u.name.clone(),
            kind: Kind::Unique,
            art: u.art.clone(),
            notes: Vec::new(),
            lines: Vec::new(),
            click: class.map_or(Click::Nothing, |class| {
                Click::Price(format!(
                    "Item Class: {class}\nRarity: Unique\n{name}\n{base}\n--------\nItem Level: 80\n"
                ))
            }),
            base,
            listing: None,
        });
    }
    let item = index.base(name)?;
    let gear = category::of_base(name).is_some();
    if gear || item.category.as_deref() == Some("QuestItem") {
        return Some(Good {
            name: item.name.clone(),
            base: String::new(),
            kind: Kind::Normal,
            art: item.art.clone(),
            notes: Vec::new(),
            lines: Vec::new(),
            click: Click::Nothing,
            listing: None,
        });
    }
    let mut base = String::new();
    let mut lines = Vec::new();
    if let Some(s) = socketables::find(name) {
        base = s.kind.label().to_owned();
        for e in &s.effects {
            lines.push(format!("{}: {}", e.categories.join(", "), e.text()));
        }
        if socketables::is_bound(name) {
            lines.push("Once in a socket, it can never be taken out".into());
        }
        lines.extend(socketables::limit(name).map(|l| l.text()));
    }
    Some(Good {
        name: item.name.clone(),
        base,
        kind: Kind::Stack,
        art: item.art.clone(),
        notes: Vec::new(),
        lines,
        click: Click::Price(format!(
            "Item Class: Stackable Currency\nRarity: Currency\n{name}\n--------\nStack Size: 1/20\n"
        )),
        listing: None,
    })
}

/// The listings for sale an answer names, each once, in its order: shown
/// under it as the items they are, with their "Travel to hideout" button.
pub fn for_sale(text: &str, goods: &Goods) -> Vec<Good> {
    let mut out: Vec<Good> = Vec::new();
    for piece in linked(text, goods).into_iter().flat_map(|l| l.pieces) {
        if let Piece::Item(name) = piece
            && let Some(good) = goods.find(&name)
            && good.listing.is_some()
            && !out.iter().any(|g| g.listing == good.listing)
        {
            out.push(good);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{Route, route};
    use serde_json::json;

    const PAGE: &str = "https://www.pathofexile.com/trade2/search/poe2/Standard/abc";

    fn sol_bane(price: f64) -> Value {
        json!({
            "id": "l1",
            "listing": { "account": { "name": "Somebody#1" },
                         "price": { "amount": price, "currency": "divine" } },
            "item": { "name": "Sol Bane", "typeLine": "Storm Dagger", "baseType": "Storm Dagger",
                      "rarity": "Rare", "explicitMods": ["20% increased [Attack|Attack] Speed"] },
        })
    }

    fn goods(answers: &[Value]) -> Goods {
        let mut goods = Goods::default();
        for a in answers {
            goods.add(Goods::learn(&a.to_string()));
        }
        goods
    }

    fn item(name: &str) -> Piece {
        Piece::Item(name.into())
    }

    #[test]
    fn a_pasted_item_is_its_name_and_claude_gets_all_of_it() {
        let bow = include_str!("../../../../fixtures/items/ee2_rare_item.txt");
        let good = pasted(bow).unwrap();
        assert_eq!(
            (good.name.as_str(), good.base.as_str(), good.kind),
            ("Oblivion Strike", "Rider Bow", Kind::Rare)
        );
        for line in [
            "Attacks per Second: 1.20",
            "Adds 5 to 82 Lightning Damage",
            "+57 to Accuracy Rating",
        ] {
            assert!(good.lines.iter().any(|l| l == line), "{:?}", good.lines);
        }
        assert_eq!(good.click, Click::Price(bow.into()));
        assert_eq!(
            with_items(" Is this good? ", &[bow, "two"]),
            format!("Is this good?\n\n{}\n\ntwo", bow.trim())
        );
        assert_eq!(with_items("", &["two"]), "two");
        // An answer that names it links it too.
        let mut goods = Goods::default();
        goods.add(vec![good]);
        assert_eq!(
            linked("Keep Oblivion Strike", &goods)[0].pieces[1],
            item("Oblivion Strike")
        );
        // Windows' line ends, and a unique.
        let unique = include_str!("../../../../fixtures/items/ee2_unique_item.txt");
        let good = pasted(&unique.replace('\n', "\r\n")).unwrap();
        assert_eq!(good.kind, Kind::Unique);
        assert!(good.art.is_some());
    }

    #[test]
    fn only_a_paste_that_is_one_item_is_folded_up() {
        let bow = include_str!("../../../../fixtures/items/ee2_rare_item.txt");
        for words in [
            "",
            "Is this bow good?",
            "Rarity: what does it do?",
            &format!("Which is better?\n{bow}"),
            &format!("{bow}\n{bow}"),
        ] {
            assert_eq!(pasted(words), None, "{words}");
        }
    }

    #[test]
    fn a_listing_a_tool_found_is_linked_where_the_answer_names_it() {
        let goods = goods(&[json!({ "url": PAGE, "listings": [
            { "result": sol_bane(3.0), "text": "x", "score": { "score": 12.3 } },
            { "result": sol_bane(9.0), "text": "x", "score": { "score": 1.0 } },
        ]})]);
        // The answer Ches sent a picture of: no marks at all.
        let line = linked(
            "Buy the **Sol Bane** dagger (Storm Dagger), Sol Baneful",
            &goods,
        )
        .remove(0);
        assert_eq!(
            line.pieces,
            [
                Piece::Text("Buy the ".into()),
                item("Sol Bane"),
                Piece::Text(" dagger (Storm Dagger), Sol Baneful".into()),
            ]
        );
        assert_eq!(linked("[[Sol Bane]]", &goods)[0].pieces, [item("Sol Bane")]);
        assert_eq!(
            linked("**Take Sol Bane now**", &goods)[0].pieces,
            [
                Piece::Bold("Take ".into()),
                item("Sol Bane"),
                Piece::Bold(" now".into())
            ]
        );
        let good = goods.find("Sol Bane, Storm Dagger").unwrap();
        assert_eq!(
            (good.base.as_str(), good.kind),
            ("Storm Dagger", Kind::Rare)
        );
        assert_eq!(good.notes, ["3 divine", "+12.3% against what you wear"]);
        assert_eq!(good.lines, ["20% increased Attack Speed"]);
        // Best first: the first of two with one name.
        let Click::Listing(l) = &good.click else {
            panic!("{:?}", good.click)
        };
        assert_eq!(l.listing.price.as_ref().unwrap().amount, 3.0);
    }

    #[test]
    fn a_search_answer_opens_its_page_and_only_the_trade_sites() {
        let answer = |url: &str| {
            json!({ "url": url, "summary": { "listings": [{
                "price": { "amount": 20.0, "currency": "exalted" }, "account": "A#1",
                "details": { "title": "Grim Sever, Glass Shank", "name": "Grim Sever",
                             "base_type": "Glass Shank", "properties": ["Dagger"],
                             "mods": [{ "text": "+5 to Strength" }] },
            }]}})
        };
        let good = goods(&[answer(PAGE)]).find("Grim Sever").unwrap();
        assert_eq!(good.click, Click::Page(PAGE.into()));
        assert_eq!(good.lines, ["Dagger", "+5 to Strength"]);
        assert_eq!(good.notes, ["20 exalted"]);
        let good = goods(&[answer("https://www.pathofexile.com.evil.example/")])
            .find("Grim Sever")
            .unwrap();
        assert_eq!(good.click, Click::Nothing);
    }

    #[test]
    fn worn_items_open_the_items_tab() {
        let goods = goods(&[
            json!({ "equipped": [{ "slot": "Gloves", "item": { "rarity": "RARE",
                "name": "Grim Grasp", "base": "Cultist Gauntlets",
                "mods": [{ "kind": "explicit", "lines": [{ "text": "+40 to maximum Life" }] }] } }] }),
            json!({ "worn": [{ "slot": "Belt", "item": null }], "not_worn": [{ "id": 4,
                "name": "Doom Loop", "base": "Ruby Ring", "rarity": "RARE", "goes_in": ["Ring 1"],
                "text": "Rarity: RARE\nDoom Loop\nRuby Ring\nImplicits: 1\n{rune}+30% to Fire Resistance\n+9 to Dexterity" }] }),
        ]);
        let gloves = goods.find("grim grasp").unwrap();
        assert_eq!(gloves.click, Click::Items);
        assert_eq!(gloves.notes, ["You wear it: Gloves"]);
        assert_eq!(gloves.lines, ["+40 to maximum Life"]);
        let ring = goods.find("Doom Loop").unwrap();
        assert_eq!(ring.notes, ["In your build, not worn"]);
        assert_eq!(ring.lines, ["+30% to Fire Resistance", "+9 to Dexterity"]);
    }

    #[test]
    fn names_the_game_knows_are_linked_when_marked() {
        let none = Goods::default();
        // Marked, with the curly apostrophe models like.
        let rune = none.find("Farrul\u{2019}s Rune of the Hunt").unwrap();
        assert_eq!(rune.name, "Farrul's Rune of the Hunt");
        assert!(!rune.lines.is_empty());
        for (name, exchange) in [
            ("Farrul's Rune of the Hunt", true),
            ("Exalted Orb", true),
            ("Andvarius", false),
        ] {
            assert_eq!(
                linked(&format!("[[{name}]]"), &none)[0].pieces,
                [item(name)]
            );
            // Unmarked and in no tool's answer: words.
            assert_eq!(linked(name, &none)[0].pieces, [Piece::Text(name.into())]);
            let Click::Price(text) = none.find(name).unwrap().click else {
                panic!("{name}")
            };
            // The app's own price check takes the text made for it.
            let route = route(&crate::parse(&text).unwrap());
            match route {
                Route::Exchange { name: n, .. } if exchange => assert_eq!(n, name),
                Route::Unique { name: n, .. } if !exchange => assert_eq!(n, name),
                other => panic!("{name}: {other:?}"),
            }
        }
        // Skills and debuffs keep their icons, and what nobody knows is bold.
        for name in ["Viper Strike", "Withered", "Nonsense Thing"] {
            assert_eq!(
                linked(&format!("[[{name}]]"), &none)[0].pieces,
                [Piece::Named(name.into())]
            );
        }
        assert_eq!(none.find("Ruby Ring").unwrap().click, Click::Nothing);
    }

    #[test]
    fn a_base_type_in_a_sentence_is_not_one_listing() {
        let goods = goods(&[json!({ "url": PAGE, "listings": [{
            "id": "x", "listing": {}, "item": { "typeLine": "Ruby Ring", "rarity": "Normal" } }] })]);
        assert_eq!(
            linked("Any Ruby Ring will do", &goods)[0].pieces,
            [Piece::Text("Any Ruby Ring will do".into())]
        );
        assert_eq!(
            linked("[[Ruby Ring]]", &goods)[0].pieces,
            [item("Ruby Ring")]
        );
    }

    #[test]
    fn the_newest_answer_wins_but_a_market_price_replaces_no_listing() {
        let market = json!({ "board": { "rows": [
            { "name": "Andvarius", "price": { "amount": 2.0, "currency": "divine" } },
            { "name": "Not an Item", "price": { "amount": 2.0, "currency": "divine" } },
        ]}});
        let worn = json!({ "slot": "Ring 1", "item": { "name": "Andvarius", "base": "Gold Ring",
            "rarity": "UNIQUE", "mods": [] } });
        let g = goods(std::slice::from_ref(&market));
        let ring = g.find("Andvarius").unwrap();
        assert_eq!(ring.notes, ["About 2 divine"]);
        assert!(g.find("Not an Item").is_none());
        assert_eq!(linked("Buy Andvarius.", &g)[0].pieces[1], item("Andvarius"));
        let g = goods(&[market.clone(), worn, market]);
        assert_eq!(g.find("Andvarius").unwrap().click, Click::Items);
        let g = goods(&[json!([sol_bane(3.0)]), json!([sol_bane(5.0)])]);
        assert_eq!(g.find("Sol Bane").unwrap().notes, ["5 divine"]);
    }

    /// Each item for sale an answer names is shown once, and can be
    /// travelled to; what isn't for sale is only a link.
    #[test]
    fn the_listings_an_answer_names_are_the_ones_shown_under_it() {
        let mut found = sol_bane(3.0);
        found["listing"]["fee"] = json!(9);
        found["item"]["runeMods"] = json!(["Can have 1 additional Crafted Modifier"]);
        let details = serde_json::from_value::<FetchResult>(found.clone())
            .unwrap()
            .item
            .details();
        let searched = json!({ "url": PAGE, "summary": { "listings": [{
            "price": { "amount": 3.0, "currency": "divine" }, "details": details, WHOLE: found,
        }]}});
        for answer in [searched, json!([found])] {
            let goods = goods(&[answer]);
            let shown = for_sale(
                "[[Sol Bane]] for 3 divine, not [[Andvarius]]. Sol Bane!",
                &goods,
            );
            assert_eq!(shown.len(), 1, "{shown:?}");
            let listing = shown[0].listing.as_deref().unwrap();
            assert!(crate::hideout::can_travel(listing));
            assert_eq!(
                shown[0].notes,
                [
                    "3 divine",
                    "Astrid's Creativity can never be taken out of it"
                ]
            );
        }
    }
}
