//! What the player really sold, as the trade site's own "History" page has
//! it, held against what the app had said each item would go for.
//!
//! Everything else the app prices by is what people *ask*. A flip told to
//! sell for 5 divines went for 5 Chaos Orbs (Ches, 2026-12-30), and the app
//! only ever learnt of it when the player pressed "Sold it". The site keeps a
//! seller's last hundred or so sales, with the price each was bought at, so
//! with the player's own login the app can see them by itself (Ches allowed
//! that on 2026-12-30: CLAUDE.md rule 7).
//!
//! GGG documents none of this. The answer's shape is known from other
//! open tools that read it, `{"result": [{"time", "item_id", "price":
//! {"amount", "currency"}, "item": {...}}]}`, so it is read leniently: an
//! entry that can't be read is counted and left out, and only what is used
//! is kept. Whatever else the site says of a sale (who bought it) is dropped
//! here, before anything is written down.
//!
//! A sale becomes one of the shop's ([`crate::shop::Sale`]), so there is one
//! list of sales however each was learnt. What the app had said of the item
//! ([`Guess`]) is looked for in the shop's own price checks, the recent
//! checks and the flips; a sale with none can be priced afterwards, as long
//! as it is of the last days ([`LATE_WITHIN`]).
//!
//! What this moves: a sale the shop had priced counts for the shop's
//! suggestions, as one the player confirmed always did
//! ([`Shop::lean`](crate::shop::Shop::lean)). Nothing else: how far off the
//! app was ([`Compared`]) is shown, never used to change ratings or prices by
//! itself (Ches, 2026-12-19).

use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::item::{ModKind, ParsedItem};
use crate::price::Money;
use crate::shop::{self, Sale, Worth};
use crate::trade::{FetchResult, FetchedItem};

/// The history is read again by itself once the last reading is this old.
/// The site allows an account about 15 readings in 3 hours and shuts it out
/// for an hour after that (seen by other tools), and its own page and every
/// other program of the player's draw on the same 15.
pub const READ_AGAIN: Duration = Duration::from_secs(3600);
/// Sooner when an item has just left the shop, as the history says at once
/// whether it sold; but never sooner than this, whatever happens. That is 12
/// in 3 hours at the very most.
pub const READ_SOONER: Duration = Duration::from_secs(15 * 60);
/// A sale without a guess is priced afterwards only while it is this fresh:
/// an older price would be held against another week's market.
pub const LATE_WITHIN: Duration = Duration::from_secs(7 * 24 * 3600);
/// Sales whose whole item is kept (its picture, its mods, and what a late
/// price check needs). Two of the site's lists; older ones keep their name,
/// price and guess, so that the shop's file stays small.
pub const ITEMS_KEPT: usize = 200;
/// A sale within this much of the guess, either way, is a guess that held.
const CLOSE: f64 = 1.25;
/// Sales of one kind of item needed before it is spoken of.
const KIND_MIN: usize = 3;
/// The latest sales compared: a guess of last month's was another version's.
const COMPARED: usize = 100;
/// What marks a sale's id where listings' ids are used ([`listing`]).
const PREFIX: &str = "sale:";

/// One sale as the site reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reported {
    pub id: String,
    /// When it sold, Unix seconds.
    pub at: u64,
    pub price: Money,
    pub item: FetchedItem,
}

/// The site's answer, read: its sales, and how many entries couldn't be.
/// `Err`: it isn't a list of sales at all, which must be said and not taken
/// for "sold nothing".
pub fn read(answer: &Value) -> Result<(Vec<Reported>, usize), String> {
    let list = answer
        .get("result")
        .and_then(Value::as_array)
        .ok_or("the trade site's sales history isn't in the shape it used to be")?;
    let sales: Vec<Reported> = list.iter().filter_map(reported).collect();
    let unread = list.len() - sales.len();
    if sales.is_empty() && unread > 0 {
        return Err("none of the trade site's sales history could be read".into());
    }
    Ok((sales, unread))
}

fn reported(entry: &Value) -> Option<Reported> {
    let at = match entry.get("time")? {
        Value::String(text) => crate::price::parse_time(text)?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs(),
        number => number.as_u64()?,
    };
    let price = entry.get("price")?;
    let amount = price.get("amount")?.as_f64().filter(|a| *a > 0.0)?;
    Some(Reported {
        id: entry.get("item_id")?.as_str()?.to_owned(),
        at,
        price: Money {
            amount,
            currency: price.get("currency")?.as_str()?.to_owned(),
        },
        // (The site is said to leave an old sale's item out: `null`.)
        item: serde_json::from_value(entry.get("item")?.clone()).ok()?,
    })
}

/// What an item is told by, wherever the app met it: copied in the game,
/// listed on the site, or sold. Not [`shop::same_thing`], which compares
/// two of the site's listings whole: the history leaves some of a listing's
/// details out, and a copy from the game has others.
///
/// Runes are left out: they may have been put in after a price check.
pub fn key(item: &ParsedItem) -> String {
    let mut lines: Vec<&str> = item
        .mods
        .iter()
        .filter(|m| m.kind != ModKind::Rune)
        .flat_map(|m| &m.lines)
        .map(|l| l.text.trim())
        .collect();
    // A copy lists prefixes first; the site groups them its own way.
    lines.sort_unstable();
    format!(
        "{}|{}|{}|{}|{}|{}",
        item.name.trim(),
        item.base_type.as_deref().unwrap_or_default(),
        item.item_level.unwrap_or_default(),
        item.stack_size.as_ref().map_or(1, |s| s.value.max(1)),
        item.flags.corrupted,
        lines.join("|"),
    )
}

/// [`key`] of an item as the site gives one; `None` for one that can't be
/// read as an item.
pub fn key_of(item: &FetchedItem) -> Option<String> {
    shop::parsed(item).as_ref().map(key)
}

/// What the app had said an item would go for. In exalted orbs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guess {
    /// Sells soon at this: the figure the app tells a seller to ask
    /// ([`Worth::to_ask`]).
    pub soon: f64,
    pub fair: f64,
    /// When it said so, Unix seconds: after the sale for one priced
    /// afterwards.
    pub at: u64,
}

impl Guess {
    pub fn of(worth: &Worth, at: u64) -> Self {
        Self {
            soon: worth.fast,
            fair: worth.fair,
            at,
        }
    }
}

/// A guess the app made of an item somewhere else than in the shop.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub key: String,
    pub guess: Guess,
}

/// The last thing said of the item before it sold: what its price was
/// most likely set by.
pub(crate) fn guess_before(known: &[Known], key: &str, sold: u64) -> Option<Guess> {
    known
        .iter()
        .filter(|k| k.key == key && k.guess.at <= sold)
        .max_by_key(|k| k.guess.at)
        .map(|k| k.guess.clone())
}

/// What the site told of a sale, kept with it ([`Sale::site`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnSite {
    /// The site's id for the item sold. With the sale's time it tells one
    /// sale from another, as the history is read over and over.
    pub id: String,
    /// The price it was bought at, in the currency paid.
    pub price: Money,
    pub key: String,
    /// The kind of item, as the game names its class ("Rings").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// While it is one of the last [`ITEMS_KEPT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<FetchedItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guess: Option<Guess>,
    /// Priced afterwards, whether or not that found a price: once is enough.
    #[serde(default)]
    pub tried: bool,
    /// The shop had it for sale, so how long it was up is known.
    #[serde(default)]
    pub from_shop: bool,
}

impl OnSite {
    /// `None` for an item that can't be read.
    pub(crate) fn new(sale: &Reported) -> Option<Self> {
        let parsed = shop::parsed(&sale.item)?;
        Some(Self {
            id: sale.id.clone(),
            price: sale.price.clone(),
            key: key(&parsed),
            kind: parsed.class,
            item: Some(Box::new(sale.item.clone())),
            guess: None,
            tried: false,
            from_shop: false,
        })
    }
}

/// A sold item as a listing of `account`'s, for the same check the shop's
/// own items get ([`Worth`]). Its id says what it is ([`sold_id`]).
pub(crate) fn listing(site: &OnSite, account: &str) -> Option<FetchResult> {
    let item = site.item.as_deref()?;
    serde_json::from_value(serde_json::json!({
        "id": format!("{PREFIX}{}", site.id),
        "listing": {
            "account": { "name": account },
            "price": { "amount": site.price.amount, "currency": site.price.currency },
        },
        "item": item,
    }))
    .ok()
}

/// The sale's id in a listing's, when that is of a sale ([`listing`]).
pub fn sold_id(listing: &str) -> Option<&str> {
    listing.strip_prefix(PREFIX)
}

/// How a group of sales went beside the app's guesses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Miss {
    /// The kind of item; `None`: all of them.
    pub kind: Option<String>,
    pub sales: usize,
    /// The middle one's price, as a share of the guess (0.4: it went for
    /// 40% of what the app said).
    pub share: f64,
    /// How many went for about what the app said.
    pub close: usize,
}

impl Miss {
    /// `None` without any sales.
    fn of(kind: Option<String>, mut shares: Vec<f64>) -> Option<Self> {
        shares.sort_by(f64::total_cmp);
        Some(Self {
            kind,
            sales: shares.len(),
            share: *shares.get(shares.len() / 2)?,
            close: (shares.iter())
                .filter(|s| (1.0 / CLOSE..=CLOSE).contains(*s))
                .count(),
        })
    }
}

/// The player's sales beside what the app said of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Compared {
    pub all: Miss,
    /// The kinds of item sold often enough to say, the worst guessed first.
    pub kinds: Vec<Miss>,
    /// How many of the guesses were made after the sale.
    pub late: usize,
}

/// `None` while no sale has a guess.
///
/// A share under 1 can be a cheap price of the player's own making as well as
/// a guess too high: an item goes for what was asked of it. So the middle one
/// is told, and not a verdict on the app.
pub(crate) fn compared(sales: &[Sale]) -> Option<Compared> {
    let told: Vec<(&OnSite, f64, bool)> = sales
        .iter()
        .rev()
        .filter_map(|s| {
            let site = s.site.as_deref()?;
            let guess = site.guess.as_ref().filter(|g| g.soon > 0.0)?;
            Some((site, s.ask? / guess.soon, guess.at > s.at))
        })
        .take(COMPARED)
        .collect();
    let all = Miss::of(None, told.iter().map(|(_, share, _)| *share).collect())?;
    let mut by_kind = std::collections::BTreeMap::<&str, Vec<f64>>::new();
    for (site, share, _) in &told {
        if let Some(kind) = &site.kind {
            by_kind.entry(kind).or_default().push(*share);
        }
    }
    let mut kinds: Vec<Miss> = by_kind
        .into_iter()
        .filter(|(_, shares)| shares.len() >= KIND_MIN)
        .filter_map(|(kind, shares)| Miss::of(Some(kind.to_owned()), shares))
        .collect();
    // Half and double are as far off as each other.
    let off = |m: &Miss| m.share.ln().abs();
    kinds.sort_by(|a, b| off(b).total_cmp(&off(a)));
    Some(Compared {
        all,
        kinds,
        late: told.iter().filter(|(.., late)| *late).count(),
    })
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use serde_json::json;

    use super::*;
    use crate::flip_book::{Book, Bought};
    use crate::price::tests::rates;
    use crate::shop::{Reading, Shop, Sign};

    const HOUR: u64 = 3600;
    const NOW: u64 = 1_800_000_000;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// A ring as the site lists one.
    fn ring(life: u32) -> Value {
        json!({
            "name": "Horror Nail", "typeLine": "Topaz Ring", "baseType": "Topaz Ring",
            "rarity": "Rare", "ilvl": 80, "identified": true,
            "explicitMods": [
                { "description": format!("+{life} to maximum [Life|Life]"),
                  "mods": [{ "name": "Rapturous", "tier": "P1" }] },
                { "description": "+42% to [Resistances|Fire Resistance]",
                  "mods": [{ "name": "of the Volcano", "tier": "S1" }] },
            ],
            "extended": { "dps": 0 },
        })
    }

    /// The same as the history has it: plain lines, another order, less said.
    fn sold_ring(life: u32) -> Value {
        json!({
            "name": "Horror Nail", "typeLine": "Topaz Ring", "baseType": "Topaz Ring",
            "rarity": "Rare", "ilvl": 80, "identified": true,
            "explicitMods": [
                "+42% to [Resistances|Fire Resistance]",
                format!("+{life} to maximum [Life|Life]"),
            ],
        })
    }

    fn told(id: &str, secs: u64, amount: f64, item: Value) -> (Reported, Option<f64>) {
        let sale = Reported {
            id: id.into(),
            at: secs,
            price: Money {
                amount,
                currency: "exalted".into(),
            },
            item: serde_json::from_value(item).unwrap(),
        };
        (sale, Some(amount))
    }

    fn listed(id: &str, ask: f64, item: Value) -> (FetchResult, Option<f64>) {
        let json = json!({
            "id": id,
            "listing": {
                "account": { "name": "Me#1" }, "fee": 1,
                "price": { "amount": ask, "currency": "exalted" },
            },
            "item": item,
        });
        (serde_json::from_value(json).unwrap(), Some(ask))
    }

    fn reading(listings: Vec<(FetchResult, Option<f64>)>) -> Reading {
        Reading {
            listings,
            missing: 0,
            divine: Some(200.0),
        }
    }

    fn worth(fast: f64, fair: f64) -> Worth {
        Worth {
            fast,
            fair,
            unsure: false,
            at_least: false,
            capped: false,
            worthless: false,
            basis: "7 sellers".into(),
        }
    }

    /// The shop with one ring up at 50, said to sell at 90 to 100.
    fn shop_with_a_ring() -> Shop {
        let mut shop = Shop {
            account: "Me#1".into(),
            ..Shop::default()
        };
        shop.update(reading(vec![listed("a", 50.0, ring(90))]), at(NOW));
        shop.priced("a", Some(worth(90.0, 100.0)), None, at(NOW));
        shop
    }

    #[test]
    fn the_sites_answer_is_read_and_its_buyers_dropped() {
        let answer = json!({ "result": [
            { "time": "2027-01-15T08:00:00Z", "item_id": "x", "item": sold_ring(90),
              "price": { "amount": 5, "currency": "chaos" },
              "account": { "name": "Buyer#1" }, "buyer": "Buyer#1" },
            { "time": NOW, "item_id": "y", "item": sold_ring(80),
              "price": { "amount": 1.5, "currency": "divine" } },
            { "time": "2027-01-15T08:00:00Z", "item_id": "z", "item": null,
              "price": { "amount": 5, "currency": "chaos" } },
        ]});
        let (sales, unread) = read(&answer).unwrap();
        assert_eq!((sales.len(), unread), (2, 1));
        assert_eq!((sales[0].at, sales[1].at), (NOW, NOW));
        assert_eq!(sales[0].price.to_string(), "5 c");
        let mut shop = Shop::default();
        shop.take_history(sales.into_iter().map(|s| (s, None)).collect(), &[], at(NOW));
        let kept = serde_json::to_string(&shop).unwrap();
        assert!(
            kept.contains("Horror Nail") && !kept.contains("Buyer"),
            "{kept}"
        );
        // Nothing sold is an answer; another shape isn't.
        assert_eq!(read(&json!({ "result": [] })), Ok((Vec::new(), 0)));
        assert!(read(&json!({ "entries": [] })).is_err());
        assert!(read(&json!({ "result": [{ "when": 1 }] })).is_err());
    }

    #[test]
    fn a_sale_the_site_tells_answers_the_question_and_teaches() {
        let mut shop = shop_with_a_ring();
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        assert_eq!(shop.gone.len(), 1);
        // Under another id: known by what it is.
        let sale = told("other", NOW + 2 * HOUR, 50.0, sold_ring(90));
        let new = shop.take_history(vec![sale.clone()], &[], at(NOW + 3 * HOUR));
        assert_eq!((new.len(), shop.gone.len(), shop.sales.len()), (1, 0, 1));
        let s = &shop.sales[0];
        assert_eq!((s.ask, s.fair, s.took), (Some(50.0), Some(100.0), 2 * HOUR));
        let site = s.site.as_ref().unwrap();
        assert_eq!(site.guess.as_ref().map(|g| g.soon), Some(90.0));
        assert_eq!(site.kind.as_deref(), Some("Rings"));
        // Read again, with the file in between: nothing twice.
        let mut kept: Shop = serde_json::from_str(&serde_json::to_string(&shop).unwrap()).unwrap();
        assert_eq!(kept, shop);
        assert!(
            kept.take_history(vec![sale], &[], at(NOW + 4 * HOUR))
                .is_empty()
        );
        assert_eq!(kept.sales.len(), 1);
    }

    /// The history can be a step ahead of the public search.
    #[test]
    fn a_sale_told_before_the_shop_misses_the_item_is_not_asked_about() {
        let mut shop = shop_with_a_ring();
        shop.take_history(
            vec![told("a", NOW + HOUR, 50.0, sold_ring(90))],
            &[],
            at(NOW + HOUR),
        );
        assert_eq!(shop.sales[0].fair, None, "still listed: not known to be it");
        shop.update(reading(vec![]), at(NOW + 2 * HOUR));
        assert!(shop.gone.is_empty());
        assert_eq!((shop.sales.len(), shop.sales[0].fair), (1, Some(100.0)));
    }

    /// One taken out, and one like it sold last week or not alike at all.
    #[test]
    fn another_sale_does_not_answer_for_an_item() {
        let mut shop = shop_with_a_ring();
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        let others = vec![
            told("x", NOW - 90 * HOUR, 40.0, sold_ring(90)),
            told("y", NOW + 2 * HOUR, 40.0, sold_ring(91)),
        ];
        shop.take_history(others, &[], at(NOW + 3 * HOUR));
        assert_eq!((shop.gone.len(), shop.sales.len()), (1, 2));
        assert!(shop.lean().is_none() && shop.sales.iter().all(|s| s.fair.is_none()));
    }

    #[test]
    fn a_sale_already_known_is_not_counted_twice() {
        // The player said so.
        let mut shop = shop_with_a_ring();
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        shop.answer("a", true);
        let sale = told("a", NOW + HOUR, 50.0, sold_ring(90));
        assert!(
            shop.take_history(vec![sale.clone()], &[], at(NOW + 3 * HOUR))
                .is_empty()
        );
        assert_eq!(shop.sales.len(), 1);
        assert_eq!((shop.sales[0].at, shop.sales[0].took), (NOW + HOUR, HOUR));
        // The game's log did; its sign isn't free for another item after.
        let mut shop = shop_with_a_ring();
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        let sign = Sign {
            at: NOW + HOUR + 60,
            sure: true,
        };
        assert_eq!(shop.take_signs(&[sign]).len(), 1);
        assert!(
            shop.take_history(vec![sale], &[], at(NOW + 3 * HOUR))
                .is_empty()
        );
        assert_eq!(shop.sales.len(), 1);
        assert_eq!(
            shop.noticed(at(NOW + 3 * HOUR)).count(),
            0,
            "it is certain now"
        );
        let guess = shop.sales[0].site.as_ref().unwrap().guess.as_ref();
        assert_eq!(guess.map(|g| g.soon), Some(90.0));
        shop.update(
            reading(vec![listed("b", 9.0, ring(50))]),
            at(NOW + 3 * HOUR),
        );
        shop.update(reading(vec![]), at(NOW + 4 * HOUR));
        shop.gone[0].last_seen = NOW;
        assert!(shop.take_signs(&[sign]).is_empty());
    }

    /// The last thing said before the sale counts, wherever it was said; a
    /// price check in the game reads as the same item.
    #[test]
    fn guesses_are_found_among_checks_and_flips() {
        use crate::history::{Entry, Found, History};
        let copied = "Item Class: Rings\nRarity: Rare\nHorror Nail\nTopaz Ring\n--------\n\
            Item Level: 80\n--------\n\
            { Prefix Modifier \"Rapturous\" (Tier: 1) — Life }\n+90(85-99) to maximum Life\n\
            { Suffix Modifier \"of the Volcano\" (Tier: 1) — Fire, Resistance }\n\
            +42(41-45)% to Fire Resistance";
        let money = |amount| Money {
            amount,
            currency: "exalted".into(),
        };
        let mut history = History::default();
        history.record(Entry::new(
            &crate::parse(copied).unwrap(),
            Found::Trade {
                fast: Some(money(70.0)),
                fair: Some(money(80.0)),
                at_least: false,
                lowest: None,
                total: 9,
            },
            NOW,
        ));
        let mut book = Book {
            holding: vec![Bought {
                listing: listed("f", 1.0, ring(90)).0,
                name: "Horror Nail".into(),
                paid: money(1.0),
                guess: money(60.0),
                league: "L".into(),
                at: NOW - HOUR,
            }],
            ..Book::default()
        };
        let mut known = history.known(&rates());
        known.extend(book.known(&rates()));
        assert_eq!(known.len(), 2);
        assert_eq!(known[0].key, known[1].key);
        let soon = |sold: u64| {
            let key = key_of(&serde_json::from_value(sold_ring(90)).unwrap()).unwrap();
            guess_before(&known, &key, sold).map(|g| g.soon.round())
        };
        assert_eq!(soon(NOW + HOUR), Some(70.0));
        assert_eq!(soon(NOW - 60), Some(60.0));
        assert_eq!(soon(NOW - 2 * HOUR), None, "said only after it sold");
        // The flip is sold for what the site says; one sold before it was
        // bought was another.
        let early = told("e", NOW - 2 * HOUR, 9.0, sold_ring(90)).0;
        assert!(!book.sold_on_site(&early, None));
        let sale = told("s", NOW, 5.0, sold_ring(90)).0;
        assert!(book.sold_on_site(&sale, None));
        let sold = &book.sold[0];
        assert_eq!((sold.got.amount, sold.at, sold.in_shop), (5.0, NOW, true));
        assert!(!book.sold_on_site(&sale, None));
    }

    #[test]
    fn a_sale_without_a_guess_is_priced_once_while_fresh() {
        let mut shop = shop_with_a_ring();
        let old = NOW - LATE_WITHIN.as_secs() - 1;
        let sales = vec![
            told("new", NOW - HOUR, 5.0, sold_ring(70)),
            told("less new", NOW - 2 * HOUR, 5.0, sold_ring(60)),
            told("old", old, 5.0, sold_ring(50)),
        ];
        shop.take_history(sales, &[], at(NOW));
        let next = shop.next_sold(at(NOW), |_| false).unwrap();
        assert_eq!(
            (next.id.as_str(), sold_id(&next.id)),
            ("sale:new", Some("new"))
        );
        assert_eq!(
            next.listing.account.name, "Me#1",
            "so its own listings are left out"
        );
        shop.sold_priced(&next.id, Some(&worth(20.0, 25.0)), at(NOW));
        let next = shop.next_sold(at(NOW), |_| false).unwrap();
        assert_eq!(next.id, "sale:less new");
        shop.sold_priced(&next.id, None, at(NOW));
        assert_eq!(shop.next_sold(at(NOW), |_| false), None);
        // It is compared, and moves nothing.
        let c = shop.compared().unwrap();
        assert_eq!((c.all.sales, c.all.share, c.late), (1, 0.25, 1));
        assert!(shop.sales.iter().all(|s| s.fair.is_none()));
    }

    #[test]
    fn the_worst_guessed_kinds_come_first() {
        let mut shop = Shop::default();
        let belt = |ilvl: u32| {
            json!({ "typeLine": "Rawhide Belt", "baseType": "Rawhide Belt",
                    "rarity": "Normal", "ilvl": ilvl })
        };
        let mut sales = Vec::new();
        let mut known = Vec::new();
        for (i, share) in [0.2, 0.3, 1.0].into_iter().enumerate() {
            sales.push(told(
                &format!("r{i}"),
                NOW,
                share * 100.0,
                sold_ring(60 + i as u32),
            ));
            sales.push(told(&format!("b{i}"), NOW, 100.0, belt(70 + i as u32)));
        }
        // Two of a kind say nothing of it.
        for ilvl in [1, 2] {
            let bow = json!({ "typeLine": "Crude Bow", "baseType": "Crude Bow",
                              "rarity": "Normal", "ilvl": ilvl });
            sales.push(told(&format!("w{ilvl}"), NOW, 300.0, bow));
        }
        for (sale, _) in &sales {
            known.push(Known {
                key: key_of(&sale.item).unwrap(),
                guess: Guess::of(&worth(100.0, 100.0), NOW - 1),
            });
        }
        shop.take_history(sales, &known, at(NOW));
        let c = shop.compared().unwrap();
        assert_eq!((c.all.sales, c.all.close, c.late), (8, 4, 0));
        let kinds: Vec<_> = c
            .kinds
            .iter()
            .map(|m| (m.kind.as_deref(), m.share))
            .collect();
        assert_eq!(kinds, [(Some("Rings"), 0.3), (Some("Belts"), 1.0)]);
    }
}
