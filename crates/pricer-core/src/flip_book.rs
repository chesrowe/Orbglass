//! What the player made of the flip finder's finds (Ches, 2026-12-27): the
//! items they bought, waiting to be sold, and those they sold, with what
//! each made.
//!
//! Two steps, not a "Sold" button on the find alone: a find is listed for
//! two hours ([`crate::flips::FIND_KEPT`]) and gone with the next change of
//! the limits, while an item may wait days for its buyer. So "I bought it"
//! moves it here, where nothing ages.
//!
//! What the app guessed it would sell for is kept beside what it did. That
//! is for the player to look at: no price or suggestion is moved by it.
//!
//! An item sold from the shop is asked about there too ("Did these sell?",
//! [`crate::shop`]). One answer counts for both: [`Book::next_answered`] and
//! [`Book::sold_in_shop`].

use serde::{Deserialize, Serialize};

use crate::flips::Find;
use crate::price::{Money, Rates};
use crate::sales::{self, Guess, Known, Reported};
use crate::shop::{self, same_thing};
use crate::trade::{FetchResult, FetchedItem};

/// The book's file, in the cache folder. Not in the finds' own: that one is
/// thrown away freely, and these are the player's own answers.
pub const FILE: &str = "flip-book.json";
/// Sales kept: as many as the shop's.
const SOLD_KEPT: usize = 500;

/// A flip the player bought.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bought {
    /// As it was for sale: its picture, its mods, and what it is told by.
    pub listing: FetchResult,
    pub name: String,
    pub paid: Money,
    /// What the app said it would sell for.
    pub guess: Money,
    /// The league, as an orb of the last one is worth nothing in this;
    /// empty when it wasn't known yet ([`Book::in_league`]).
    pub league: String,
    /// When it was bought (unix seconds).
    pub at: u64,
}

/// A flip done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sold {
    pub bought: Bought,
    pub got: Money,
    /// What it made, in the currency it was sold for, by the day's rates;
    /// less than nothing for a loss. `None`: paid in a currency that had no
    /// rate then.
    pub made: Option<Money>,
    pub at: u64,
    /// The shop knows of it.
    pub in_shop: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    /// Bought and not sold yet, the latest last.
    pub holding: Vec<Bought>,
    /// Sold, the latest last.
    pub sold: Vec<Sold>,
}

/// `got` less `paid`, in `got`'s currency.
fn made(paid: &Money, got: &Money, rates: Option<&Rates>) -> Option<Money> {
    let paid = if paid.currency == got.currency {
        paid.amount
    } else {
        let rates = rates?;
        let value = rates.to_primary(paid.amount, &paid.currency)?;
        rates.from_primary(value, &got.currency)?.amount
    };
    Some(Money {
        amount: got.amount - paid,
        currency: got.currency.clone(),
    })
}

impl Book {
    /// The player bought `find`. An instant buyout costs exactly what it
    /// asks, so there is no price to type.
    pub fn buy(&mut self, find: &Find, league: &str, now: u64) {
        let known = |b: &Bought| b.listing.id == find.listing.id;
        let Some(paid) = find.price() else { return };
        if self.holding.iter().any(known) {
            return;
        }
        self.holding.push(Bought {
            listing: find.listing.clone(),
            name: find.name.clone(),
            paid,
            guess: find.resale.clone(),
            league: league.to_owned(),
            at: now,
        });
    }

    /// The league is known: what was bought before it was is of it.
    pub fn in_league(&mut self, league: &str) {
        let sold = self.sold.iter_mut().map(|s| &mut s.bought);
        for b in self.holding.iter_mut().chain(sold) {
            if b.league.is_empty() {
                league.clone_into(&mut b.league);
            }
        }
    }

    /// The item bought as listing `id` was sold for `got`. Whether there was
    /// such an item.
    pub fn sell(&mut self, id: &str, got: Money, rates: Option<&Rates>, now: u64) -> bool {
        let Some(at) = self.holding.iter().position(|b| b.listing.id == id) else {
            return false;
        };
        let bought = self.holding.remove(at);
        self.sold.push(Sold {
            made: made(&bought.paid, &got, rates),
            bought,
            got,
            at: now,
            in_shop: false,
        });
        let over = self.sold.len().saturating_sub(SOLD_KEPT);
        self.sold.drain(..over);
        true
    }

    /// Takes a sale back: the item waits to be sold again.
    pub fn unsell(&mut self, id: &str) {
        if let Some(at) = self.sold.iter().rposition(|s| s.bought.listing.id == id) {
            self.holding.push(self.sold.remove(at).bought);
        }
    }

    /// Takes an item off the list: kept for the player's own use, or never
    /// bought.
    pub fn drop_item(&mut self, id: &str) {
        self.holding.retain(|b| b.listing.id != id);
    }

    /// The player told the shop that `item` sold, for `got`: that is the
    /// flip's answer too. Whether it was one.
    pub fn sold_in_shop(
        &mut self,
        item: &FetchedItem,
        got: Money,
        rates: Option<&Rates>,
        now: u64,
    ) -> bool {
        let same = |b: &&Bought| same_thing(&b.listing.item, item);
        let Some(id) = self.holding.iter().find(same).map(|b| b.listing.id.clone()) else {
            return false;
        };
        self.sell(&id, got, rates, now);
        if let Some(s) = self.sold.last_mut() {
            s.in_shop = true;
        }
        true
    }

    /// The trade site's own history says `sale` was made ([`crate::sales`]):
    /// if it is of an item waiting to be sold, that is the flip's answer.
    /// Whether it was one.
    pub fn sold_on_site(&mut self, sale: &Reported, rates: Option<&Rates>) -> bool {
        let Some(key) = sales::key_of(&sale.item) else {
            return false;
        };
        // Not one just like it sold before this was bought.
        let same =
            |b: &&Bought| b.at <= sale.at && sales::key_of(&b.listing.item).as_ref() == Some(&key);
        let Some(id) = self.holding.iter().find(same).map(|b| b.listing.id.clone()) else {
            return false;
        };
        self.sell(&id, sale.price.clone(), rates, sale.at);
        if let Some(s) = self.sold.last_mut() {
            s.in_shop = true;
        }
        true
    }

    /// What each flip was said to sell for, for its sale to be held against
    /// ([`crate::sales`]).
    pub fn known(&self, rates: &Rates) -> Vec<Known> {
        let sold = self.sold.iter().map(|s| &s.bought);
        let said = |b: &Bought| {
            let guess = shop::exalted(&b.guess, rates)?;
            Some(Known {
                key: sales::key_of(&b.listing.item)?,
                guess: Guess {
                    soon: guess,
                    fair: guess,
                    at: b.at,
                },
            })
        };
        self.holding.iter().chain(sold).filter_map(said).collect()
    }

    /// The shop took `item` for sold and it wasn't: nor is the flip. Whether
    /// it was one.
    pub fn unsold_in_shop(&mut self, item: &FetchedItem) -> bool {
        let same = |s: &&Sold| s.in_shop && same_thing(&s.bought.listing.item, item);
        let Some(id) = (self.sold.iter().rev().find(same)).map(|s| s.bought.listing.id.clone())
        else {
            return false;
        };
        self.unsell(&id);
        true
    }

    /// Of the items the shop asks about, the first one sold here already
    /// (its place among `gone`). It counts once: a second item just like it
    /// is asked about.
    pub fn next_answered<'a>(
        &mut self,
        gone: impl Iterator<Item = &'a FetchedItem>,
    ) -> Option<usize> {
        for (at, item) in gone.enumerate() {
            let same = |s: &&mut Sold| !s.in_shop && same_thing(&s.bought.listing.item, item);
            if let Some(s) = self.sold.iter_mut().find(same) {
                s.in_shop = true;
                return Some(at);
            }
        }
        None
    }

    /// The flips sold in `league`, the latest first (every one, while the
    /// league isn't known).
    pub fn sold_in(&self, league: &str) -> impl Iterator<Item = &Sold> {
        let sold = self.sold.iter().rev();
        sold.filter(move |s| of_league(&s.bought, league))
    }

    /// The items to sell in `league`, the latest first.
    pub fn holding_in(&self, league: &str) -> impl Iterator<Item = &Bought> {
        let holding = self.holding.iter().rev();
        holding.filter(move |b| of_league(b, league))
    }

    /// What `league`'s flips made together, at today's rates; less than
    /// nothing for a loss. `None` with nothing to add up.
    pub fn total(&self, league: &str, rates: &Rates, display: &str) -> Option<Money> {
        let values: Vec<f64> = self
            .sold_in(league)
            .filter_map(|s| s.made.as_ref())
            .filter_map(|m| rates.to_primary(m.amount, &m.currency))
            .collect();
        if values.is_empty() {
            return None;
        }
        let sum: f64 = values.iter().sum();
        // Shown by its size, then signed: `show` takes a loss for something
        // under a divine however large.
        let shown = rates.show(sum.abs(), display)?;
        Some(Money {
            amount: shown.amount.copysign(sum),
            ..shown
        })
    }
}

fn of_league(b: &Bought, league: &str) -> bool {
    league.is_empty() || b.league.is_empty() || b.league == league
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::price::tests::rates;
    use serde_json::json;

    fn money(amount: f64, currency: &str) -> Money {
        Money {
            amount,
            currency: currency.into(),
        }
    }

    fn ring(roll: u32) -> serde_json::Value {
        json!({
            "name": "Horror Nail", "baseType": "Topaz Ring", "rarity": "Rare",
            "explicitMods": [{ "description": format!("+{roll} to maximum Life") }],
        })
    }

    fn find(id: &str, roll: u32, amount: f64, currency: &str) -> Find {
        serde_json::from_value(json!({
            "listing": {
                "id": id, "item": ring(roll),
                "listing": { "price": { "amount": amount, "currency": currency } },
            },
            "name": "Horror Nail, Topaz Ring", "others": [], "gain": 1.0,
            "profit": money(1.5, "divine"), "resale": money(1.9, "divine"),
            "next": money(2.0, "divine"), "for_sale": 75, "url": "", "at": 1,
        }))
        .unwrap()
    }

    fn item(roll: u32) -> FetchedItem {
        serde_json::from_value(ring(roll)).unwrap()
    }

    #[test]
    fn a_flip_is_bought_then_sold_and_says_what_it_made() {
        let mut book = Book::default();
        book.buy(&find("a", 90, 10.0, "chaos"), "L", 5);
        book.buy(&find("a", 90, 10.0, "chaos"), "L", 6);
        assert_eq!(book.holding.len(), 1, "pressed twice");
        assert!(!book.sell("b", money(25.0, "chaos"), None, 9));
        // One currency needs no rates.
        assert!(book.sell("a", money(25.0, "chaos"), None, 9));
        assert!(book.holding.is_empty());
        assert_eq!(book.sold[0].made, Some(money(15.0, "chaos")));
        assert_eq!(book.sold[0].bought.guess, money(1.9, "divine"));
        // Taken back, it waits again.
        book.unsell("a");
        assert_eq!((book.holding.len(), book.sold.len()), (1, 0));
        book.drop_item("a");
        assert_eq!(book, Book::default());
    }

    #[test]
    fn a_sale_in_another_currency_goes_by_the_rates() {
        let rates = rates();
        let of = |m: Money| rates.to_primary(m.amount, &m.currency).unwrap();
        let mut book = Book::default();
        book.buy(&find("a", 90, 10.0, "exalted"), "L", 5);
        book.sell("a", money(2.0, "divine"), Some(&rates), 9);
        let made = book.sold[0].made.clone().unwrap();
        assert_eq!(made.currency, "divine");
        let expected = of(money(2.0, "divine")) - of(money(10.0, "exalted"));
        assert!((of(made) - expected).abs() < 1e-9);
        // With no rates the sale is kept, and only what it made isn't known.
        book.buy(&find("b", 80, 10.0, "exalted"), "L", 5);
        assert!(book.sell("b", money(2.0, "divine"), None, 9));
        assert_eq!(book.sold[1].made, None);
    }

    #[test]
    fn the_total_is_of_one_league_and_counts_losses() {
        let rates = rates();
        let mut book = Book::default();
        for (id, league, got) in [("a", "L", 30.0), ("b", "L", 5.0), ("c", "Old", 90.0)] {
            book.buy(&find(id, 90, 10.0, "exalted"), league, 5);
            book.sell(id, money(got, "exalted"), Some(&rates), 9);
        }
        let total = |book: &Book, league| book.total(league, &rates, "exalted").unwrap();
        assert!((total(&book, "L").amount - 15.0).abs() < 1e-9);
        assert_eq!(book.sold_in("L").count(), 2);
        book.unsell("a");
        assert!((total(&book, "L").amount + 5.0).abs() < 1e-9, "a loss");
        assert_eq!(book.total("New", &rates, "exalted"), None);
    }

    #[test]
    fn what_was_bought_before_the_league_was_known_is_of_it() {
        let mut book = Book::default();
        book.buy(&find("a", 90, 10.0, "chaos"), "", 5);
        assert_eq!(book.holding_in("L").count(), 1);
        book.in_league("L");
        assert_eq!(book.holding_in("Next").count(), 0);
    }

    #[test]
    fn a_sale_told_to_the_shop_is_the_flip_s_too() {
        let mut book = Book::default();
        book.buy(&find("a", 90, 10.0, "chaos"), "L", 5);
        assert!(!book.sold_in_shop(&item(91), money(25.0, "chaos"), None, 9));
        // Its own listing there has a price tag, and none of the lines the
        // finder's search added.
        let mut own = item(90);
        own.note = Some("~price 25 chaos".into());
        book.holding[0].listing.item.pseudo_mods = own.explicit_mods.clone();
        assert!(book.sold_in_shop(&own, money(25.0, "chaos"), None, 9));
        assert_eq!(book.sold[0].made, Some(money(15.0, "chaos")));
        // Told there already: it answers nothing there again.
        assert_eq!(book.next_answered([&own].into_iter()), None);
    }

    #[test]
    fn a_flip_sold_here_answers_the_shop_once() {
        let mut book = Book::default();
        book.buy(&find("a", 90, 10.0, "chaos"), "L", 5);
        let gone = [item(91), item(90), item(90)];
        assert_eq!(book.next_answered(gone.iter()), None, "not sold yet");
        book.sell("a", money(25.0, "chaos"), None, 9);
        assert_eq!(book.next_answered(gone.iter()), Some(1));
        assert_eq!(book.next_answered(gone.iter()), None);
    }
}
