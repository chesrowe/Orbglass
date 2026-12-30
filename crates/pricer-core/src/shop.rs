//! The shop helper: the user's own items for sale, as the trade site lists
//! them.
//!
//! Why the trade site's search and nothing else: GGG's account API has no
//! PoE2 stashes (its developer reference marks them PoE1 only, read
//! 2026-12-26) and the game's files hold none, so the one allowed way to
//! see a shop is to ask the public trade search for one seller, as anybody
//! can on the site's page ("Seller Account"). It needs only the account's
//! name, never a session.
//!
//! The search answers at most [`MAX_IDS`] listings but says how many there
//! are, so a larger shop is asked for in parts ([`next_search`]) and what
//! still couldn't be seen is counted, never hidden: a list that silently
//! left items out would make the app think they had sold.
//!
//! What is done with the list: each item is priced as a price check would
//! ([`parsed`], [`Worth`]) and its asking price judged against that
//! ([`Shop::judge`]). An item that leaves the shop is asked about once
//! ([`Shop::gone`]): only the user knows whether it sold, unless the game's
//! log shows a buyer coming and going ([`Shop::take_signs`]). These sales
//! ([`Sale`]) are the one place the app sees real sales, not asking prices,
//! and move its suggestions ([`Shop::lean`]). With the player's login the
//! trade site tells of them itself ([`crate::sales`], [`Shop::take_history`]).

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::category;
use crate::estimate::{Confidence, SURE_SHARE};
use crate::item::ParsedItem;
use crate::price::{Money, Rates, Summary};
use crate::sales::{self, Compared, Guess, Known, OnSite, Reported};
use crate::trade::{FetchResult, FetchedItem, Price, plain_text};

/// The most listings one search answers.
pub const MAX_IDS: usize = 100;

/// One search of a shop: which end of the prices it starts from, and the
/// rarity it is kept to (`None`: all of them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub rarity: Option<&'static str>,
    pub dearest_first: bool,
}

/// The searches a shop may take, in order. Two ends of the prices show 200
/// listings; kept to one rarity at a time, 200 of each. More than that is
/// left out and said so: every further search is taken from the user's own
/// price checks, which share the limit.
const PARTS: [Part; 10] = {
    const fn part(rarity: Option<&'static str>, dearest_first: bool) -> Part {
        Part {
            rarity,
            dearest_first,
        }
    }
    [
        part(None, false),
        part(None, true),
        part(Some("rare"), false),
        part(Some("rare"), true),
        part(Some("unique"), false),
        part(Some("unique"), true),
        part(Some("magic"), false),
        part(Some("magic"), true),
        part(Some("normal"), false),
        part(Some("normal"), true),
    ]
};

/// The trade search for `account`'s listings on instant buyout, which are for
/// sale whether or not the seller is in the game (`securable`). Not `any`: a
/// public tab priced for whispers is a place to keep things as often as to
/// sell them, and a user with one didn't want it judged (2026-12-27). Leaving
/// it out here, not after reading, also spares its fetches.
pub fn request(account: &str, part: Part) -> Value {
    let mut filters = json!({
        "trade_filters": { "filters": { "account": { "input": account } } }
    });
    if let Some(rarity) = part.rarity {
        filters["type_filters"] = json!({ "filters": { "rarity": { "option": rarity } } });
    }
    json!({
        "query": {
            "status": { "option": "securable" },
            "stats": [{ "type": "and", "filters": [] }],
            "filters": filters,
        },
        "sort": { "price": if part.dearest_first { "desc" } else { "asc" } },
    })
}

/// The listings found so far, over a shop's searches.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// Each listing once, in the order found.
    pub ids: Vec<String>,
    /// How many the site says there are (its first, unnarrowed answer).
    pub total: u64,
    seen: HashSet<String>,
    asked: usize,
}

impl Found {
    /// The search to send next; `None` once every listing is in hand or no
    /// part is left.
    pub fn next_search(&self) -> Option<Part> {
        if self.asked > 0 && self.missing() == 0 {
            return None;
        }
        PARTS.get(self.asked).copied()
    }

    /// Takes the answer to [`Self::next_search`].
    pub fn take(&mut self, ids: &[String], total: u64) {
        if self.asked == 0 {
            self.total = total;
        }
        self.asked += 1;
        for id in ids {
            if self.seen.insert(id.clone()) {
                self.ids.push(id.clone());
            }
        }
    }

    /// Listings the site counts and none of the searches showed.
    pub fn missing(&self) -> u64 {
        self.total.saturating_sub(self.ids.len() as u64)
    }
}

/// Whether a listing is `account`'s. Checked on every one fetched, though
/// the search asked for that seller alone: were the site ever to ignore the
/// filter, somebody else's items must not be shown as the user's. Case is
/// ignored, as the site's own box does.
pub fn is_own(listing: &FetchResult, account: &str) -> bool {
    listing
        .listing
        .account
        .name
        .trim()
        .eq_ignore_ascii_case(account.trim())
}

/// Under this name in the cache folder: every shop read, with its sales.
pub const FILE: &str = "shop.json";
/// An open window reads the shop again once the last reading is this old.
pub const READ_AGAIN: Duration = Duration::from_secs(15 * 60);
/// An item is priced again once its price is this old. Longer than a
/// price check's answer lives: a whole shop priced again every hour would
/// eat the searches the user's own checks share.
pub const PRICE_AGAIN: Duration = Duration::from_secs(12 * 3600);
/// Up at one price for this long, an item is sitting: things priced to
/// sell mostly go within a day or two.
const SITTING: Duration = Duration::from_secs(3 * 24 * 3600);
/// How far off the market an asking price may be before it is called too
/// cheap or too dear. An estimate of low confidence needs a wider miss: a
/// firm "too cheap" out of two odd listings would cost the user money.
const MARGIN: f64 = 1.25;
const MARGIN_UNSURE: f64 = 2.0;
/// Sales needed before they move a suggestion, and how many (the latest)
/// count: a handful of luck is no pattern, and last month's market is gone.
const SALES_MIN: usize = 5;
const SALES_COUNTED: usize = 20;
/// The most sales may move a suggestion either way.
const LEAN: std::ops::RangeInclusive<f64> = 0.6..=1.4;
/// Sold within this time at less than the app's figure, an item says only
/// that it was cheap, not what buyers would have paid.
const SOLD_AT_ONCE: Duration = Duration::from_secs(3600);
/// Items asked about at most; the oldest are let go unanswered.
const GONE_KEPT: usize = 40;
/// The site may still show an item for a while after it sold: a sign this
/// long before the last reading that had the item can be of its sale.
const SITE_LAG: Duration = Duration::from_secs(15 * 60);
/// A sale the log gave away can be taken back for a day. It is kept twice as
/// long, so that its sign stays known while the log's end still has it.
const NOTICED_SHOWN: Duration = Duration::from_secs(24 * 3600);
const NOTICED_KEPT: Duration = Duration::from_secs(48 * 3600);
/// Ange's line and the site's time for one sale are this close at most.
const SAME_SALE: Duration = Duration::from_secs(3 * 60);
/// Sales kept.
const SALES_KEPT: usize = 500;

/// Unix seconds.
fn unix(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A listed item as the app's own checks read one: rebuilt as the game's
/// copy, then parsed. `None` for one that can't be (no name).
///
/// The fetch answer doesn't say the item's class, but the class only
/// matters for what has a trade category, and that is known by the base.
pub fn parsed(item: &FetchedItem) -> Option<ParsedItem> {
    let base = plain_text(&item.base_type);
    let class = category::of_base(&base).and_then(category::class_for);
    // Stackables, coins and gems have no rarity of their own there; the
    // frame's name is what the game calls it.
    let rarity = item
        .rarity
        .as_deref()
        .or(item.frame_type_id.as_deref())
        .unwrap_or("Normal");
    crate::parse(&crate::backtest::copy_text(class, rarity, item)).ok()
}

/// What an item is worth today, as a price check had it. Amounts are kept
/// in exalted orbs, so that any two compare; [`shown`] writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worth {
    /// Sells soon at this; and the fair price.
    pub fast: f64,
    pub fair: f64,
    /// The prices behind it are few or far apart.
    pub unsure: bool,
    /// The listings compared are of lesser items: worth at least this.
    pub at_least: bool,
    /// `fair` is what a better one (or the same item) asks right now, for anyone to buy: a
    /// firm top, however far apart the other prices are.
    #[serde(default)]
    pub capped: bool,
    /// Hardly sells at all, whatever it asks.
    pub worthless: bool,
    /// What it rests on: "7 sellers", "poe.ninja".
    pub basis: String,
}

/// A search that finds about this many has hit the most the site counts
/// (10,000), and what it then shows as cheapest isn't: two such searches for
/// Djinn Baryas began at 2 and at 5 exalted, the wider one at 5
/// (2026-12-26). A little under, since the user's own are taken off.
const TOO_MANY: u64 = 9_900;

/// A fair price this many times what sells soon isn't known well, though
/// each seller's price may be a normal one: a real coin came out at "139 to
/// 341 exalted" from 6 sellers (2026-12-26).
const WIDE: f64 = 2.0;

/// [`Worth::basis`] of a price poe.ninja quotes.
const NINJA: &str = "poe.ninja";

impl Worth {
    /// From a trade search's listings; `None` when they say nothing (none
    /// found, or no rates).
    pub fn from_summary(summary: &Summary, rates: &Rates) -> Option<Worth> {
        let e = summary.estimate.as_ref()?;
        let (fast, fair) = (exalted(&e.fast, rates)?, exalted(&e.fair, rates)?);
        Some(Worth {
            fast,
            fair,
            unsure: e.confidence == Confidence::Low
                || summary.total >= TOO_MANY
                || fair >= fast * WIDE,
            at_least: e.at_least,
            capped: e.capped,
            worthless: summary.worthless,
            basis: e.basis(),
        })
    }

    /// poe.ninja's one price (for the whole stack): what the item trades
    /// at, so both what sells and what's fair.
    pub fn from_ninja(price: &Money, thin: bool, rates: &Rates) -> Option<Worth> {
        let value = exalted(price, rates)?;
        Some(Worth {
            fast: value,
            fair: value,
            unsure: thin,
            at_least: false,
            capped: false,
            worthless: false,
            basis: NINJA.into(),
        })
    }

    /// What to ask for it when it goes up for sale: what sells soon. `None`
    /// for what hardly sells at any price.
    ///
    /// Not the fair price, the middle of what others ask: those are the ones
    /// still standing there, and the cheaper ones go first. Until 2026-12-30
    /// it was, and flips told to sell for up to 5 divines went for a few
    /// Chaos Orbs (Ches: "most of the flips don't even end up selling for
    /// much profit at all").
    ///
    /// The one place this is decided, for My shop's "too cheap" items and
    /// for the flip finder's "sell for" ([`crate::flips`]): the two had each
    /// their own rule, and named two prices for one item (Ches, 2026-12-27).
    ///
    /// `lean`: how the player's own sales went ([`Shop::leaning`]), as a
    /// share of the *fair* price. What sells soon is under that already:
    /// lowered by a low share as well, it would be lowered twice, and the
    /// sales made at it would lower the next one again.
    /// `divine`: one in exalted orbs.
    pub fn to_ask(&self, lean: f64, divine: Option<f64>) -> Option<f64> {
        let soon = (self.fast * lean.max(1.0)).min(self.fair * lean);
        (!self.hardly_sells()).then(|| tidy(soon, divine))
    }

    /// The careful end of `price`, an asking price of this worth: what it
    /// brings when the sale goes badly. A price made from other people's
    /// asks is cut to the share the crafting advice goes by too
    /// ([`SURE_SHARE`]); poe.ninja's price of something traded all day is
    /// what such a thing sells for, and stays.
    pub fn careful(&self, price: f64) -> f64 {
        if self.basis == NINJA && !self.unsure {
            price
        } else {
            price * SURE_SHARE
        }
    }

    /// A price to type in: what sells `soon`, or the fair one.
    fn asking(&self, soon: bool, lean: f64, divine: Option<f64>) -> f64 {
        tidy(if soon { self.fast } else { self.fair } * lean, divine)
    }

    /// Worthless, and not only beside lesser items.
    fn hardly_sells(&self) -> bool {
        self.worthless && !self.at_least
    }
}

/// An amount in exalted orbs.
pub fn exalted(m: &Money, rates: &Rates) -> Option<f64> {
    let value = rates.to_primary(m.amount, &m.currency)?;
    Some(rates.from_primary(value, "exalted")?.amount)
}

/// An asking price in exalted orbs; none for one with no rate.
pub fn asked(price: &Price, rates: &Rates) -> Option<f64> {
    exalted(
        &Money {
            amount: price.amount,
            currency: price.currency.clone(),
        },
        rates,
    )
}

/// [`Item::worth`] where the file has one, `null` included.
fn checked<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Worth>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// An item in the shop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub listing: FetchResult,
    /// The asking price in exalted orbs, by the rates when it was read.
    pub ask: Option<f64>,
    /// Up at this price since then, Unix seconds.
    pub since: u64,
    /// Its last price check: `None` for one never made. (The inner `None`:
    /// made, and nothing like it was for sale.)
    /// Kept as nothing at all and as `null`: serde alone reads both back as
    /// never checked, and the search would be spent again at every start.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "checked"
    )]
    pub worth: Option<Option<Worth>>,
    /// When that was, and its search on the trade site.
    #[serde(default)]
    pub priced: u64,
    #[serde(default)]
    pub url: Option<String>,
}

impl Item {
    pub fn title(&self) -> String {
        self.listing.item.details().title
    }

    pub fn up_for(&self, now: u64) -> Duration {
        Duration::from_secs(now.saturating_sub(self.since))
    }

    /// Whether `other` is the same item under another id (moved to another
    /// tab, taken out and put back).
    fn same_item(&self, other: &FetchedItem) -> bool {
        same_thing(&self.listing.item, other)
    }
}

/// Whether two listings show one item: everything it is, its price aside.
/// Compared as a whole, so two rolls of one base never pass for each other.
pub fn same_thing(a: &FetchedItem, b: &FetchedItem) -> bool {
    // The note is the price tag, and the pseudo lines are the search's: the
    // same item found by another search has others.
    let bare = |i: &FetchedItem| FetchedItem {
        note: None,
        pseudo_mods: Vec::new(),
        ..i.clone()
    };
    // Names first: this is asked for a whole shop at a time.
    a.name == b.name && a.base_type == b.base_type && bare(a) == bare(b)
}

/// An item that left the shop: sold, or taken out. Only the user knows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gone {
    pub item: Item,
    /// Between these two readings, Unix seconds.
    pub last_seen: u64,
    pub missed: u64,
    /// The game's log hints that something sold in that time.
    #[serde(default)]
    pub hinted: bool,
}

/// Something seems to have sold: [`crate::sale_signs::Sign`], by the clock
/// the shop goes by (Unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sign {
    pub at: u64,
    pub sure: bool,
}

/// A sale: the user said so, or the game's log did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sale {
    pub title: String,
    /// What it asked, and what the app's last check said was fair, in
    /// exalted orbs.
    pub ask: Option<f64>,
    pub fair: Option<f64>,
    /// How long it was up at that price, at most: until the reading that
    /// missed it.
    pub took: u64,
    pub at: u64,
    /// For one the game's log gave away, the item, while the user may still
    /// say it hadn't sold ([`Shop::unsell`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noticed: Option<Box<Item>>,
    /// What the trade site's own history says of it ([`crate::sales`]):
    /// then its price and time are the real ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Box<OnSite>>,
}

impl Sale {
    /// How long it was up at that price, at most; `None` for a sale only the
    /// site told of.
    pub fn up_for(&self) -> Option<Duration> {
        let known = self.site.as_ref().is_none_or(|s| s.from_shop);
        known.then(|| Duration::from_secs(self.took))
    }
}

/// What to say of an asking price.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Not priced yet.
    Waiting,
    TooCheap,
    TooDear,
    /// The price looks right, yet nobody has bought it.
    Sitting,
    Fine,
    /// Hardly sells at any price.
    Worthless,
    /// Nothing to compare it with, or its own price can't be read.
    Unknown,
}

impl Verdict {
    /// The shop's order: what to act on comes first.
    pub fn rank(self) -> u8 {
        match self {
            Self::TooCheap => 0,
            Self::TooDear => 1,
            Self::Sitting => 2,
            Self::Worthless => 3,
            Self::Unknown => 4,
            Self::Waiting => 5,
            Self::Fine => 6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Not priced yet",
            Self::TooCheap => "Too cheap",
            Self::TooDear => "Too expensive",
            Self::Sitting => "Not selling",
            Self::Fine => "Good price",
            Self::Worthless => "Not worth selling",
            Self::Unknown => "Can't tell",
        }
    }
}

/// A verdict, with the price to ask instead (exalted orbs) when there is a
/// better one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Judged {
    pub verdict: Verdict,
    pub suggest: Option<f64>,
}

/// One account's shop in one league.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shop {
    pub league: String,
    pub account: String,
    /// The last reading, Unix seconds.
    #[serde(default)]
    pub read: u64,
    /// Listings the site counts that the last reading couldn't show.
    #[serde(default)]
    pub missing: u64,
    /// A divine orb in exalted orbs, for writing prices.
    #[serde(default)]
    pub divine: Option<f64>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub gone: Vec<Gone>,
    #[serde(default)]
    pub sales: Vec<Sale>,
    /// When the log's signs were that the user said were of no sale: they
    /// must not be taken for another item's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<u64>,
    /// When the trade site's sales history was last read, Unix seconds.
    #[serde(default)]
    pub history_read: u64,
    /// Read since only instant buyouts are asked for ([`request`]). Before
    /// that (0.1.284 and older) a shop also held its whispers' tabs.
    #[serde(default)]
    pub instant_only: bool,
}

/// A reading of the shop, for [`Shop::update`].
#[derive(Debug, Clone, Default)]
pub struct Reading {
    /// Each listing, with its asking price in exalted orbs.
    pub listings: Vec<(FetchResult, Option<f64>)>,
    /// Listings the site counts and the reading hasn't got.
    pub missing: u64,
    pub divine: Option<f64>,
}

impl Shop {
    /// Takes a new reading. An item no longer there is asked about, unless
    /// the reading was incomplete: then it is kept, as it may only be among
    /// those not seen.
    pub fn update(&mut self, reading: Reading, now: SystemTime) {
        let now = unix(now);
        if !self.instant_only {
            // What an older version read out of a whispers' tab isn't in this
            // reading because it isn't asked for: it hasn't sold. (A fee is
            // what marks an instant buyout.)
            self.items.retain(|i| i.listing.listing.fee.is_some());
            self.gone.retain(|g| g.item.listing.listing.fee.is_some());
            self.instant_only = true;
        }
        let mut before = std::mem::take(&mut self.items);
        let mut items: Vec<Item> = Vec::with_capacity(reading.listings.len());
        // Two passes, ids first: a moved item must not take the place of a
        // twin that is still there under its own id.
        let mut fresh = Vec::new();
        for (listing, ask) in reading.listings {
            match before.iter().position(|i| i.listing.id == listing.id) {
                Some(at) => items.push(carried(before.swap_remove(at), listing, ask, now)),
                None => fresh.push((listing, ask)),
            }
        }
        for (listing, ask) in fresh {
            let same = |i: &Item| i.listing.id == listing.id || i.same_item(&listing.item);
            let old = if let Some(at) = before.iter().position(same) {
                Some(before.swap_remove(at))
            } else {
                // Asked about, and back: it hadn't sold.
                self.gone
                    .iter()
                    .position(|g| same(&g.item))
                    .map(|at| self.gone.remove(at).item)
            };
            items.push(match old {
                Some(old) => carried(old, listing, ask, now),
                None => Item {
                    since: listed(&listing, now),
                    listing,
                    ask,
                    worth: None,
                    priced: 0,
                    url: None,
                },
            });
        }
        if reading.missing > 0 {
            items.append(&mut before);
        } else {
            // In the order they were in (`swap_remove` mixes them).
            before.sort_by_key(|i| i.since);
            for item in before {
                self.gone.push(Gone {
                    item,
                    last_seen: self.read,
                    missed: now,
                    hinted: false,
                });
            }
            let over = self.gone.len().saturating_sub(GONE_KEPT);
            self.gone.drain(..over);
        }
        self.items = items;
        self.read = now;
        self.missing = reading.missing;
        if reading.divine.is_some() {
            self.divine = reading.divine;
        }
        // The history may have told of the sale before the shop missed it.
        self.settle_gone();
    }

    /// Takes the trade site's own list of what sold, each with its price in
    /// exalted orbs; `known`: what the app said of items elsewhere. Those not
    /// known before are returned, for whoever else follows them (the flips).
    ///
    /// The site is believed over the player's answer and the log's signs: it
    /// is the one that took the money.
    pub fn take_history(
        &mut self,
        history: Vec<(Reported, Option<f64>)>,
        known: &[Known],
        now: SystemTime,
    ) -> Vec<Reported> {
        let mut new = Vec::new();
        for (told, ask) in history {
            let is_it = |s: &Sale| {
                let site = s.site.as_ref();
                site.is_some_and(|o| o.id == told.id) && s.at == told.at
            };
            if self.sales.iter().any(is_it) {
                continue;
            }
            let Some(mut site) = OnSite::new(&told) else {
                continue;
            };
            site.guess = sales::guess_before(known, &site.key, told.at);
            let title = told.item.details().title;
            // Known already, from the player's answer or the log? It is the
            // same sale when it is the same item in the time it left in.
            let same = |s: &Sale| {
                let lag = SITE_LAG.as_secs();
                let from = s.at.saturating_sub(s.took + lag);
                s.site.is_none() && s.title == title && (from..=s.at + lag).contains(&told.at)
            };
            if let Some(sale) = self.sales.iter_mut().find(|s| same(s)) {
                site.from_shop = true;
                if let Some(item) = sale.noticed.take() {
                    // Its sign stays used up ([`Self::known_signs`]).
                    self.refused.push(sale.at);
                    site.guess = guess_of(&item, told.at).or(site.guess);
                }
                sale.took = sale.took.saturating_sub(sale.at.saturating_sub(told.at));
                sale.at = told.at;
                sale.ask = ask.or(sale.ask);
                sale.site = Some(Box::new(site));
                continue;
            }
            self.sales.push(Sale {
                title,
                ask,
                fair: None,
                took: 0,
                at: told.at,
                noticed: None,
                site: Some(Box::new(site)),
            });
            new.push(told);
        }
        self.settle_gone();
        self.history_read = unix(now);
        self.tidy_sales();
        new
    }

    /// Items asked about ("Did these sell?") that the trade site says sold:
    /// answered, and what the shop knew of each put with its sale.
    fn settle_gone(&mut self) {
        let lag = SITE_LAG.as_secs();
        let open = |s: &Sale| s.site.as_ref().is_some_and(|o| !o.from_shop);
        if self.gone.is_empty() || !self.sales.iter().any(open) {
            return;
        }
        // Read once each, not once a sale.
        let keys: Vec<Option<String>> = (self.gone.iter())
            .map(|g| sales::key_of(&g.item.listing.item))
            .collect();
        let mut gone: Vec<Option<Gone>> = self.gone.drain(..).map(Some).collect();
        // By the listing's own id first: of two items alike, the one that
        // sold must not be answered for by its twin.
        for by_id in [true, false] {
            for sale in self.sales.iter_mut().filter(|s| open(s)) {
                let Some(site) = sale.site.as_deref_mut() else {
                    continue;
                };
                let is_it = |(g, key): (&Option<Gone>, &Option<String>)| {
                    g.as_ref().is_some_and(|g| {
                        let up = g.item.since.saturating_sub(lag)..=g.missed + lag;
                        let same = if by_id {
                            g.item.listing.id == site.id
                        } else {
                            key.as_ref() == Some(&site.key)
                        };
                        same && up.contains(&sale.at)
                    })
                };
                let Some(at) = gone.iter().zip(&keys).position(is_it) else {
                    continue;
                };
                let Some(g) = gone[at].take() else { continue };
                site.from_shop = true;
                if let Some(guess) = guess_of(&g.item, sale.at) {
                    // What was said last before the sale, wherever.
                    let later = site.guess.as_ref().is_some_and(|b| b.at > guess.at);
                    if !later {
                        site.guess = Some(guess);
                    }
                }
                sale.took = sale.at.saturating_sub(g.item.since);
                sale.fair = taught(&g.item);
            }
        }
        self.gone = gone.into_iter().flatten().collect();
    }

    /// The sales in the order they were made (the latest are the ones that
    /// count), no more than are kept, whole items only of the latest.
    fn tidy_sales(&mut self) {
        self.sales.sort_by_key(|s| s.at);
        let over = self.sales.len().saturating_sub(SALES_KEPT);
        self.sales.drain(..over);
        let sites = self.sales.iter_mut().rev().filter_map(|s| s.site.as_mut());
        for site in sites.skip(sales::ITEMS_KEPT) {
            site.item = None;
        }
    }

    /// A sale to price now, as nothing was said of the item before it sold:
    /// the latest first, whose market is most like today's. As a listing,
    /// for the check the shop's own items get.
    pub fn next_sold(&self, now: SystemTime, skip: impl Fn(&str) -> bool) -> Option<FetchResult> {
        let from = unix(now).saturating_sub(sales::LATE_WITHIN.as_secs());
        self.sales
            .iter()
            .rev()
            .take_while(|s| s.at >= from)
            .filter_map(|s| s.site.as_deref())
            .filter(|site| site.guess.is_none() && !site.tried)
            .filter_map(|site| sales::listing(site, &self.account))
            .find(|l| !skip(&l.id))
    }

    /// Keeps the price check [`Self::next_sold`] asked for, by that listing's
    /// id. It never counts for the suggestions ([`Self::lean`]): it says what
    /// others ask after the sale, not what this one was priced by.
    pub fn sold_priced(&mut self, id: &str, worth: Option<&Worth>, now: SystemTime) {
        let Some(id) = sales::sold_id(id) else { return };
        let site = self.sales.iter_mut().rev().filter_map(|s| s.site.as_mut());
        let waiting = |o: &&mut Box<OnSite>| o.id == id && o.guess.is_none() && !o.tried;
        if let Some(site) = site.into_iter().find(waiting) {
            site.tried = true;
            site.guess = worth.map(|w| Guess::of(w, unix(now)));
        }
    }

    /// The sales the trade site told of, the latest first.
    pub fn site_sales(&self) -> impl Iterator<Item = (&Sale, &OnSite)> {
        let sales = self.sales.iter().rev();
        sales.filter_map(|s| Some((s, s.site.as_deref()?)))
    }

    /// How those sales went beside what the app had said.
    pub fn compared(&self) -> Option<Compared> {
        sales::compared(&self.sales)
    }

    /// The item to price next: one never priced, the dearest first (a wrong
    /// price costs most there), else the one priced longest ago once that
    /// is [`PRICE_AGAIN`]. `skip`: those to leave for now.
    pub fn next(&self, now: SystemTime, skip: impl Fn(&str) -> bool) -> Option<&Item> {
        let now = unix(now);
        let due = |i: &&Item| {
            !skip(&i.listing.id)
                && (i.worth.is_none() || now.saturating_sub(i.priced) >= PRICE_AGAIN.as_secs())
        };
        let ask = |i: &Item| i.ask.unwrap_or(0.0);
        self.items.iter().filter(due).min_by(|a, b| {
            a.priced
                .cmp(&b.priced)
                .then_with(|| ask(b).total_cmp(&ask(a)))
        })
    }

    /// Keeps an item's price check.
    pub fn priced(&mut self, id: &str, worth: Option<Worth>, url: Option<String>, now: SystemTime) {
        if let Some(i) = self.items.iter_mut().find(|i| i.listing.id == id) {
            i.worth = Some(worth);
            i.priced = unix(now);
            i.url = url;
        }
    }

    /// The user's answer about an item that left: sold, or not.
    pub fn answer(&mut self, id: &str, sold: bool) {
        let Some(at) = self.gone.iter().position(|g| g.item.listing.id == id) else {
            return;
        };
        let gone = self.gone.remove(at);
        if sold {
            let when = gone.missed;
            self.sold(gone.item, when, false);
        }
    }

    /// Goes through the items asked about with what the game's log gave away
    /// (`signs`, any order, old ones included: each counts once). Those it
    /// says sold are kept as sales, and returned.
    ///
    /// The log never says which item sold, so it is believed only when there
    /// is nothing to choose: as many sure signs as items that left between
    /// the same two readings. With fewer, one of them was taken out by hand,
    /// and a guess would teach the suggestions a price nobody paid: those are
    /// still asked about, marked as [`Gone::hinted`].
    pub fn take_signs(&mut self, signs: &[Sign]) -> Vec<Item> {
        let mut out = Vec::new();
        let mut readings: Vec<u64> = self.gone.iter().map(|g| g.missed).collect();
        readings.dedup();
        for missed in readings {
            let left = |g: &Gone| g.missed == missed;
            let Some(seen) = self.gone.iter().find(|g| left(g)).map(|g| g.last_seen) else {
                continue;
            };
            let known: Vec<u64> = self.known_signs().collect();
            let mut about: Vec<Sign> = (signs.iter().copied())
                .filter(|s| (seen.saturating_sub(SITE_LAG.as_secs())..=missed).contains(&s.at))
                .filter(|s| !known.contains(&s.at) && !self.told_by_site(s.at))
                .collect();
            if about.is_empty() {
                continue;
            }
            about.sort_by_key(|s| s.at);
            let sure: Vec<u64> = about.iter().filter(|s| s.sure).map(|s| s.at).collect();
            let count = self.gone.iter().filter(|g| left(g)).count();
            if sure.len() < count {
                self.gone
                    .iter_mut()
                    .filter(|g| left(g))
                    .for_each(|g| g.hinted = true);
                continue;
            }
            let (sold, kept): (Vec<_>, Vec<_>) =
                std::mem::take(&mut self.gone).into_iter().partition(left);
            self.gone = kept;
            // Which of several is which isn't known, only that all sold: the
            // latest signs, as an earlier one may be of something listed and
            // sold between the readings.
            let times = &sure[sure.len() - count..];
            for (gone, at) in sold.into_iter().zip(times) {
                out.push(gone.item.clone());
                self.sold(gone.item, *at, true);
            }
        }
        out
    }

    /// The signs already taken for a sale, so that none counts twice (the
    /// log's end is read again at each start).
    fn known_signs(&self) -> impl Iterator<Item = u64> {
        let noticed = self.sales.iter().filter(|s| s.noticed.is_some());
        noticed.map(|s| s.at).chain(self.refused.iter().copied())
    }

    /// Whether the site itself told of a sale at about that time: Ange's
    /// line was of that one, and says nothing of another item gone since.
    fn told_by_site(&self, sign: u64) -> bool {
        let told = self.site_sales().map(|(s, _)| s.at);
        told.into_iter()
            .any(|at| at.abs_diff(sign) <= SAME_SALE.as_secs())
    }

    /// The sales the log gave away that the user may still take back, the
    /// latest first.
    pub fn noticed(&self, now: SystemTime) -> impl Iterator<Item = (&Item, u64)> {
        let since = unix(now).saturating_sub(NOTICED_SHOWN.as_secs());
        let sales = self.sales.iter().rev().filter(move |s| s.at >= since);
        sales.filter_map(|s| Some((s.noticed.as_deref()?, s.at)))
    }

    /// An item the log said sold hadn't: the sale is forgotten. The item, if
    /// there was such a sale.
    pub fn unsell(&mut self, id: &str) -> Option<Item> {
        let of = |s: &Sale| s.noticed.as_ref().is_some_and(|i| i.listing.id == id);
        let at = self.sales.iter().rposition(of)?;
        let sale = self.sales.remove(at);
        let old = sale.at.saturating_sub(NOTICED_KEPT.as_secs());
        self.refused.retain(|at| *at >= old);
        self.refused.push(sale.at);
        sale.noticed.map(|i| *i)
    }

    /// Keeps a sale.
    fn sold(&mut self, item: Item, at: u64, noticed: bool) {
        // Whole items are kept only as long as they can be shown.
        let old = at.saturating_sub(NOTICED_KEPT.as_secs());
        for s in self.sales.iter_mut().filter(|s| s.at < old) {
            s.noticed = None;
        }
        self.sales.push(Sale {
            title: item.title(),
            ask: item.ask,
            fair: taught(&item),
            took: at.saturating_sub(item.since),
            at,
            noticed: noticed.then(|| Box::new(item)),
            site: None,
        });
        self.tidy_sales();
    }

    /// What the user's sales went for, as a share of the app's fair price
    /// (0.85: 15% under it), and how many sales say so. Suggestions are
    /// moved by it. `None` until [`SALES_MIN`] do.
    ///
    /// The middle one of the latest, so a slip or a lucky sale changes
    /// little. One sold at once below the app's figure isn't counted: it
    /// says the price was low, not that buyers wouldn't pay more, and
    /// counting it would talk every suggestion down.
    pub fn lean(&self) -> Option<(f64, usize)> {
        let mut shares: Vec<f64> = self
            .sales
            .iter()
            .rev()
            .filter_map(|s| {
                let share = s.ask? / s.fair.filter(|f| *f > 0.0)?;
                (share >= 1.0 || s.took > SOLD_AT_ONCE.as_secs()).then_some(share)
            })
            .take(SALES_COUNTED)
            .collect();
        if shares.len() < SALES_MIN {
            return None;
        }
        shares.sort_by(f64::total_cmp);
        let middle = shares[shares.len() / 2];
        Some((middle.clamp(*LEAN.start(), *LEAN.end()), shares.len()))
    }

    /// [`Self::lean`]'s share; 1 while too few sales say anything.
    pub fn leaning(&self) -> f64 {
        self.lean().map_or(1.0, |(share, _)| share)
    }

    /// Judges an item's asking price.
    pub fn judge(&self, item: &Item, now: SystemTime) -> Judged {
        let only = |verdict| Judged {
            verdict,
            suggest: None,
        };
        let Some(worth) = &item.worth else {
            return only(Verdict::Waiting);
        };
        let (Some(worth), Some(ask)) = (worth, item.ask) else {
            return only(Verdict::Unknown);
        };
        let lean = self.leaning();
        let (fast, fair) = (worth.fast * lean, worth.fair * lean);
        let margin = if worth.unsure { MARGIN_UNSURE } else { MARGIN };
        // A better one on sale for less is no guess, whatever the rest ask.
        let margin_dear = if worth.capped { MARGIN } else { margin };
        let sitting = item.up_for(unix(now)) >= SITTING;
        let verdict = if worth.hardly_sells() {
            // A suggestion would only move it from one price it won't sell
            // at to another.
            return only(Verdict::Worthless);
        } else if ask * margin < fast {
            Verdict::TooCheap
        } else if worth.at_least {
            // Compared with lesser items: nothing says it is too dear.
            return only(Verdict::Unknown);
        } else if ask > fair * margin_dear {
            Verdict::TooDear
        } else if ask * MARGIN < fast || ask > fair * MARGIN {
            // Off by enough to say so, were the figures sure: calling it a
            // good price would be as much of a guess.
            return only(Verdict::Unknown);
        } else if sitting && ask > fast {
            Verdict::Sitting
        } else {
            return only(Verdict::Fine);
        };
        // One that nobody bought for days goes to what sells soon. One too
        // cheap is priced as if it went up now.
        let suggest = match verdict {
            Verdict::TooCheap => worth.to_ask(lean, self.divine),
            _ => Some(worth.asking(sitting, lean, self.divine)),
        };
        let Some(suggest) = suggest else {
            return only(verdict);
        };
        // "Sitting" at the very price that sells: rounding left no better.
        let better = match verdict {
            Verdict::TooCheap => suggest > ask,
            _ => suggest < ask,
        };
        match (better, verdict) {
            (true, _) => Judged {
                verdict,
                suggest: Some(suggest),
            },
            (false, Verdict::Sitting) => only(Verdict::Fine),
            (false, _) => only(verdict),
        }
    }

    /// The items with their verdicts, what to act on first, the dearest of
    /// each first.
    pub fn judged(&self, now: SystemTime) -> Vec<(&Item, Judged)> {
        let mut out: Vec<_> = self.items.iter().map(|i| (i, self.judge(i, now))).collect();
        out.sort_by(|(a, x), (b, y)| {
            let ask = |i: &Item| i.ask.unwrap_or(0.0);
            (x.verdict.rank().cmp(&y.verdict.rank())).then_with(|| ask(b).total_cmp(&ask(a)))
        });
        out
    }

    /// An amount in exalted orbs as it is written: divines from one up.
    pub fn shown(&self, value: f64) -> Money {
        shown(value, self.divine)
    }
}

/// The fair price an item's sale teaches something about ([`Shop::lean`]).
/// An unsure figure would teach nothing.
fn taught(item: &Item) -> Option<f64> {
    let worth = item.worth.as_ref()?.as_ref()?;
    (!worth.unsure && !worth.at_least && !worth.worthless).then_some(worth.fair)
}

/// What the shop had said of an item that sold `at`, if it was priced before.
fn guess_of(item: &Item, at: u64) -> Option<Guess> {
    let worth = item.worth.as_ref()?.as_ref()?;
    (item.priced <= at).then(|| Guess::of(worth, item.priced))
}

/// When a listing went up: the site's own time for it.
fn listed(listing: &FetchResult, now: u64) -> u64 {
    listing
        .listing
        .indexed
        .as_deref()
        .and_then(crate::price::parse_time)
        .map_or(now, unix)
}

/// An item seen before, with its new listing: what was known of it stays.
/// Its time at this price does too while the price is the same, though the
/// site dates a listing anew when it is only moved.
fn carried(old: Item, listing: FetchResult, ask: Option<f64>, now: u64) -> Item {
    let same_price = old.listing.listing.price == listing.listing.price;
    let up = listed(&listing, now);
    Item {
        since: if same_price { old.since.min(up) } else { up },
        listing,
        ask,
        ..old
    }
}

/// [`Shop::shown`], with a divine's worth in exalted orbs.
pub fn shown(value: f64, divine: Option<f64>) -> Money {
    match divine.filter(|d| *d > 0.0 && value >= *d) {
        Some(d) => Money {
            amount: value / d,
            currency: "divine".into(),
        },
        None => Money {
            amount: value,
            currency: "exalted".into(),
        },
    }
}

/// A price as a seller would type it (the game takes whole orbs): whole
/// divines when that is within a tenth of it, else exalted orbs to two
/// figures, never under one.
fn tidy(value: f64, divine: Option<f64>) -> f64 {
    if let Some(d) = divine.filter(|d| *d > 0.0) {
        let whole = (value / d).round();
        if whole >= 1.0 && (whole * d - value).abs() <= value * 0.1 {
            return whole * d;
        }
    }
    if value < 10.0 {
        return value.round().max(1.0);
    }
    let unit = 10f64.powf(value.log10().floor() - 1.0);
    (value / unit).round() * unit
}

/// Every shop kept, by account and league: a second account or an old
/// league's sales don't mix, and none is lost by looking at another.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shops {
    pub shops: Vec<Shop>,
}

impl Shops {
    /// Reads the kept file. `Err` with one that isn't: its sales are the
    /// user's own answers, so the caller keeps it aside instead of writing
    /// over it.
    pub fn from_json(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    /// The shop, made empty when it is new.
    pub fn of(&mut self, account: &str, league: &str) -> &mut Shop {
        let same = |s: &Shop| s.account.eq_ignore_ascii_case(account) && s.league == league;
        let at = self.shops.iter().position(same).unwrap_or_else(|| {
            self.shops.push(Shop {
                league: league.to_owned(),
                account: account.to_owned(),
                ..Shop::default()
            });
            self.shops.len() - 1
        });
        &mut self.shops[at]
    }

    /// The account's shop read last, to show before a new reading comes.
    pub fn latest(&self, account: &str) -> Option<&Shop> {
        self.shops
            .iter()
            .filter(|s| s.account.eq_ignore_ascii_case(account))
            .max_by_key(|s| s.read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;
    /// A made-up "now", in Unix seconds.
    const NOW: u64 = 1_800_000_000;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn listing(id: &str, base: &str, ask: f64) -> (FetchResult, Option<f64>) {
        let json = json!({
            "id": id,
            "listing": {
                "account": { "name": "Me#1" },
                "price": { "amount": ask, "currency": "exalted" },
            },
            "item": { "typeLine": base, "baseType": base, "rarity": "Normal" },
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

    /// A shop with one ring asking `ask`, priced at `worth`, read `up`
    /// seconds after it was first seen.
    fn ring(ask: f64, w: Worth, up: u64) -> Judged {
        let mut shop = Shop::default();
        shop.update(reading(vec![listing("a", "Ruby Ring", ask)]), at(NOW));
        shop.priced("a", Some(w), None, at(NOW));
        shop.judge(&shop.items[0], at(NOW + up))
    }

    /// An item nothing compares to, and one never checked, are told apart
    /// after a restart: only the second is due.
    #[test]
    fn what_was_checked_survives_the_file() {
        let mut shops = Shops::default();
        let shop = shops.of("Me#1", "L");
        let two = vec![
            listing("a", "Ruby Ring", 9.0),
            listing("b", "Iron Ring", 5.0),
        ];
        shop.update(reading(two), at(NOW));
        shop.priced("a", None, None, at(NOW));
        let kept = Shops::from_json(&serde_json::to_string(&shops).unwrap()).unwrap();
        assert_eq!(kept, shops);
        let next = kept.shops[0].next(at(NOW), |_| false).unwrap();
        assert_eq!(next.listing.id, "b");
        assert_eq!(kept.shops[0].items[0].worth, Some(None));
    }

    /// A Prospero's Coin as the trade site lists one (its details from a
    /// real listing): no properties or requirements after its name. It is
    /// searched for by its base, with its mods.
    #[test]
    fn an_item_with_nothing_after_its_name_keeps_its_base() {
        let coin = json!({
            "name": "", "typeLine": " Prospero's Coin - Harmony Within",
            "baseType": "Prospero's Coin", "ilvl": 81, "identified": true,
            "corrupted": true, "rarity": "Magic", "frameTypeId": "Magic",
            "properties": [{ "name": "[AssassinCoin|Coin]", "values": [], "displayMode": 0 }],
            "explicitMods": [
                { "description": "+11 to [Dexterity|Dexterity]",
                  "mods": [{ "name": "", "tier": "P2" }] },
                { "description": "37% of Damage is taken from Mana before Life",
                  "mods": [{ "name": "- Harmony Within", "tier": "S1" }] },
            ],
        });
        let item = parsed(&serde_json::from_value(coin).unwrap()).unwrap();
        assert_eq!(item.base_type.as_deref(), Some("Prospero's Coin"));
        assert_eq!(item.item_level, Some(81));
        assert_eq!(item.mods.len(), 2);
        // The same with a level needed: that line isn't the base either.
        let ring = json!({
            "name": "", "typeLine": "Ruby Ring", "baseType": "Ruby Ring", "ilvl": 80,
            "rarity": "Normal",
            "requirements": [{ "name": "Level", "values": [["60", 0]] }],
        });
        let item = parsed(&serde_json::from_value(ring).unwrap()).unwrap();
        assert_eq!(item.base_type.as_deref(), Some("Ruby Ring"));
        assert_eq!(item.item_level, Some(80));
    }

    #[test]
    fn a_price_is_judged_against_what_sells() {
        let says = |j: Judged| (j.verdict, j.suggest);
        assert_eq!(
            says(ring(10.0, worth(40.0, 50.0), 0)),
            (Verdict::TooCheap, Some(40.0))
        );
        assert_eq!(
            says(ring(90.0, worth(40.0, 50.0), 0)),
            (Verdict::TooDear, Some(50.0))
        );
        assert_eq!(
            says(ring(50.0, worth(40.0, 50.0), 0)),
            (Verdict::Fine, None)
        );
        // Days later the same fair price has not sold: down to what does.
        assert_eq!(
            says(ring(50.0, worth(40.0, 50.0), 80 * HOUR)),
            (Verdict::Sitting, Some(40.0))
        );
        assert_eq!(
            says(ring(40.0, worth(40.0, 50.0), 80 * HOUR)),
            (Verdict::Fine, None)
        );
    }

    #[test]
    fn an_unsure_or_lower_bound_estimate_says_less() {
        let unsure = Worth {
            unsure: true,
            ..worth(40.0, 50.0)
        };
        // Off, but not by enough to say so on such figures: not "good".
        assert_eq!(ring(30.0, unsure.clone(), 0).verdict, Verdict::Unknown);
        assert_eq!(ring(80.0, unsure.clone(), 0).verdict, Verdict::Unknown);
        assert_eq!(ring(45.0, unsure.clone(), 0).verdict, Verdict::Fine);
        // Far too cheap even so: up to what sells soon, not to the top.
        let j = ring(10.0, unsure.clone(), 0);
        assert_eq!((j.verdict, j.suggest), (Verdict::TooCheap, Some(40.0)));
        // A better one on sale for the fair price settles "too dear".
        let capped = Worth {
            capped: true,
            ..unsure
        };
        let j = ring(80.0, capped, 0);
        assert_eq!((j.verdict, j.suggest), (Verdict::TooDear, Some(50.0)));
        let least = Worth {
            at_least: true,
            ..worth(40.0, 50.0)
        };
        assert_eq!(ring(500.0, least.clone(), 0).verdict, Verdict::Unknown);
        assert_eq!(ring(10.0, least, 0).verdict, Verdict::TooCheap);
    }

    #[test]
    fn an_item_that_left_is_asked_about_once() {
        let mut shop = Shop::default();
        let both = vec![
            listing("a", "Ruby Ring", 50.0),
            listing("b", "Gold Ring", 5.0),
        ];
        shop.update(reading(both), at(NOW));
        shop.priced("a", Some(worth(40.0, 50.0)), None, at(NOW));
        shop.update(
            reading(vec![listing("b", "Gold Ring", 5.0)]),
            at(NOW + 2 * HOUR),
        );
        assert_eq!(shop.gone.len(), 1);
        shop.answer("a", true);
        assert_eq!((shop.gone.len(), shop.sales.len()), (0, 1));
        let sale = &shop.sales[0];
        assert_eq!(
            (sale.ask, sale.fair, sale.took),
            (Some(50.0), Some(50.0), 2 * HOUR)
        );
        // Taken out, not sold: nothing learnt.
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        shop.answer("b", false);
        assert_eq!((shop.gone.len(), shop.sales.len()), (0, 1));
    }

    fn sure(at: u64) -> Sign {
        Sign { at, sure: true }
    }

    /// A shop that had these rings, and the next reading two hours later
    /// that has only the last.
    fn all_but_the_last_left(names: &[&str]) -> Shop {
        let all = || names.iter().map(|n| listing(n, n, 50.0));
        let mut shop = Shop::default();
        shop.update(reading(all().collect()), at(NOW));
        shop.update(
            reading(all().next_back().into_iter().collect()),
            at(NOW + 2 * HOUR),
        );
        shop
    }

    #[test]
    fn a_buyer_seen_and_an_item_gone_is_a_sale() {
        let mut shop = all_but_the_last_left(&["Ruby Ring", "Gold Ring"]);
        // Of another time: before the item was last seen, and not just.
        assert_eq!(shop.take_signs(&[sure(NOW - HOUR)]), []);
        assert!(!shop.gone[0].hinted);
        let signs = [sure(NOW + HOUR)];
        let sold = shop.take_signs(&signs);
        assert_eq!(sold[0].title(), "Ruby Ring");
        assert_eq!((shop.gone.len(), shop.sales.len()), (0, 1));
        // When it sold, not when it was missed.
        assert_eq!((shop.sales[0].at, shop.sales[0].took), (NOW + HOUR, HOUR));

        // The same line read again is no second sale.
        shop.update(reading(vec![]), at(NOW + 2 * HOUR + 60));
        assert_eq!(shop.take_signs(&signs), []);
        assert_eq!((shop.gone.len(), shop.sales.len()), (1, 1));

        // Taken back, within the day.
        let noticed = |s: &Shop, h| s.noticed(at(NOW + h * HOUR)).count();
        assert_eq!((noticed(&shop, 3), noticed(&shop, 30)), (1, 0));
        assert_eq!(shop.unsell("Ruby Ring").unwrap().title(), "Ruby Ring");
        assert_eq!(shop.unsell("Ruby Ring"), None);
        assert_eq!(shop.sales, []);
        // Nor is its sign another item's.
        assert_eq!(shop.take_signs(&signs), []);
        assert!(!shop.gone[0].hinted);
    }

    /// One buyer and two items gone: which one sold is the user's to say.
    /// Nor is a line heard with nobody seen enough.
    #[test]
    fn what_the_log_leaves_open_is_asked() {
        let mut shop = all_but_the_last_left(&["Ruby Ring", "Iron Ring", "Gold Ring"]);
        assert_eq!(shop.take_signs(&[sure(NOW + HOUR)]), []);
        assert_eq!(shop.gone.iter().filter(|g| g.hinted).count(), 2);
        assert_eq!(shop.sales, []);
        // The second sign comes later: then both sold.
        let both = [sure(NOW + HOUR), sure(NOW + HOUR + 60)];
        assert_eq!(shop.take_signs(&both).len(), 2);

        let mut shop = all_but_the_last_left(&["Ruby Ring", "Gold Ring"]);
        let heard = Sign {
            at: NOW + HOUR,
            sure: false,
        };
        assert_eq!(shop.take_signs(&[heard]), []);
        assert!(shop.gone[0].hinted);
    }

    /// A shop an older version kept, whispers' tab and all: the first
    /// reading of instant buyouts alone asks only about what was one.
    #[test]
    fn a_whispers_tab_read_before_is_dropped_not_asked_about() {
        let listing = |id: &str, base: &str, fee: bool| {
            let mut l = listing(id, base, 9.0);
            l.0.listing.fee = fee.then_some(120.0);
            l
        };
        let mut shop = Shop::default();
        shop.update(
            reading(vec![
                listing("a", "Ruby Ring", true),
                listing("b", "Iron Ring", false),
                listing("c", "Gold Ring", true),
            ]),
            at(NOW),
        );
        shop.instant_only = false;
        shop.update(
            reading(vec![listing("a", "Ruby Ring", true)]),
            at(NOW + HOUR),
        );
        let gone: Vec<_> = shop.gone.iter().map(|g| g.item.title()).collect();
        assert_eq!(gone, ["Gold Ring"]);
        assert_eq!(shop.items.len(), 1);
    }

    #[test]
    fn a_reading_with_listings_missing_calls_nothing_sold() {
        let mut shop = Shop::default();
        shop.update(reading(vec![listing("a", "Ruby Ring", 50.0)]), at(NOW));
        let partial = Reading {
            missing: 1,
            ..Reading::default()
        };
        shop.update(partial, at(NOW + HOUR));
        assert_eq!((shop.items.len(), shop.gone.len()), (1, 0));
    }

    #[test]
    fn an_item_moved_repriced_or_put_back_is_the_same_one() {
        let mut shop = Shop::default();
        shop.update(reading(vec![listing("a", "Ruby Ring", 50.0)]), at(NOW));
        shop.priced("a", Some(worth(40.0, 50.0)), None, at(NOW));
        // Another id, the same item and price: still the same time on sale.
        shop.update(
            reading(vec![listing("a2", "Ruby Ring", 50.0)]),
            at(NOW + HOUR),
        );
        assert_eq!((shop.gone.len(), shop.items[0].since), (0, NOW));
        assert!(shop.items[0].worth.is_some());
        // Repriced: the clock starts again, its check stays.
        shop.update(
            reading(vec![listing("a2", "Ruby Ring", 45.0)]),
            at(NOW + 2 * HOUR),
        );
        assert_eq!(shop.items[0].since, NOW + 2 * HOUR);
        assert!(shop.items[0].worth.is_some());
        // Out and back in: the question goes away.
        shop.update(reading(vec![]), at(NOW + 3 * HOUR));
        assert_eq!(shop.gone.len(), 1);
        shop.update(
            reading(vec![listing("a3", "Ruby Ring", 45.0)]),
            at(NOW + 4 * HOUR),
        );
        assert_eq!((shop.gone.len(), shop.items.len()), (0, 1));
    }

    #[test]
    fn the_dearest_unpriced_item_comes_first_then_the_oldest_price() {
        let mut shop = Shop::default();
        let all = vec![
            listing("a", "Ruby Ring", 5.0),
            listing("b", "Gold Ring", 50.0),
            listing("c", "Iron Ring", 20.0),
        ];
        shop.update(reading(all), at(NOW));
        let next = |s: &Shop, t: u64| s.next(at(t), |_| false).map(|i| i.listing.id.clone());
        assert_eq!(next(&shop, NOW).as_deref(), Some("b"));
        shop.priced("b", None, None, at(NOW));
        assert_eq!(next(&shop, NOW).as_deref(), Some("c"));
        shop.priced("c", None, None, at(NOW + 60));
        shop.priced("a", None, None, at(NOW + 120));
        assert_eq!(next(&shop, NOW + HOUR), None);
        assert_eq!(next(&shop, NOW + 13 * HOUR).as_deref(), Some("b"));
    }

    fn sale(ask: f64, fair: f64, took: u64) -> Sale {
        Sale {
            title: "x".into(),
            ask: Some(ask),
            fair: Some(fair),
            took,
            at: NOW,
            noticed: None,
            site: None,
        }
    }

    #[test]
    fn confirmed_sales_move_the_suggestions() {
        let mut shop = Shop::default();
        shop.update(reading(vec![listing("a", "Ruby Ring", 100.0)]), at(NOW));
        shop.priced("a", Some(worth(90.0, 100.0)), None, at(NOW));
        shop.sales = vec![sale(80.0, 100.0, 5 * HOUR); 4];
        assert_eq!(shop.lean(), None, "four are no pattern");
        // Sold at once, cheap: no word on what buyers would have paid.
        shop.sales.push(sale(10.0, 100.0, 60));
        assert_eq!(shop.lean(), None);
        shop.sales.push(sale(60.0, 100.0, 5 * HOUR));
        assert_eq!(shop.lean(), Some((0.8, 5)));
        let j = shop.judge(&shop.items[0], at(NOW + 80 * HOUR));
        assert_eq!((j.verdict, j.suggest), (Verdict::Sitting, Some(72.0)));
    }

    /// Sales are told as shares of the fair price, and what sells soon is
    /// under that already: a low share mustn't come off it a second time.
    #[test]
    fn what_to_ask_isnt_lowered_twice() {
        let w = worth(40.0, 50.0);
        assert_eq!(w.to_ask(1.0, None), Some(40.0));
        assert_eq!(w.to_ask(0.8, None), Some(40.0), "0.8 of 50 is 40 already");
        assert_eq!(w.to_ask(0.6, None), Some(30.0));
        assert_eq!(
            w.to_ask(1.2, None),
            Some(48.0),
            "buyers pay this player more"
        );
    }

    #[test]
    fn only_a_quoted_price_is_taken_as_it_is() {
        let w = worth(40.0, 50.0);
        assert_eq!(w.careful(100.0), 100.0 * SURE_SHARE);
        let quoted = Worth {
            basis: NINJA.into(),
            ..w
        };
        assert_eq!(quoted.careful(100.0), 100.0);
        // Hardly traded: its price is a few old trades.
        let thin = Worth {
            unsure: true,
            ..quoted
        };
        assert_eq!(thin.careful(100.0), 100.0 * SURE_SHARE);
    }

    #[test]
    fn suggestions_are_prices_a_seller_would_type() {
        assert_eq!(tidy(0.3, Some(200.0)), 1.0);
        assert_eq!(tidy(7.4, Some(200.0)), 7.0);
        assert_eq!(tidy(137.0, Some(200.0)), 140.0);
        assert_eq!(tidy(190.0, Some(200.0)), 200.0, "a divine");
        assert_eq!(tidy(300.0, Some(200.0)), 300.0, "one and a half");
        assert_eq!(tidy(1010.0, Some(200.0)), 1000.0, "five divines");
        assert_eq!(shown(1000.0, Some(200.0)).to_string(), "5 div");
    }

    /// A search that found more than the site sorts is no sure price.
    #[test]
    fn too_many_found_or_far_apart_is_unsure() {
        let rates = crate::price::tests::rates();
        let found: Vec<FetchResult> = (0..10)
            .map(|i| {
                serde_json::from_value(json!({
                    "id": format!("i{i}"),
                    "listing": {
                        "account": { "name": format!("S{i}#1") }, "fee": 9,
                        "price": { "amount": 5, "currency": "exalted" },
                    },
                    "item": { "typeLine": "Djinn Barya", "baseType": "Djinn Barya" },
                }))
                .unwrap()
            })
            .collect();
        let summary = |total| {
            crate::price::summarize(
                &found,
                total,
                false,
                Some(&rates),
                "exalted",
                at(NOW),
                Default::default(),
            )
        };
        let unsure = |total| Worth::from_summary(&summary(total), &rates).unwrap().unsure;
        assert!(!unsure(40));
        assert!(unsure(10_000));

        // Six sellers whose prices each look normal, yet the fair price is
        // far over what sells soon.
        let wide = |fast: f64| {
            let mut s = summary(40);
            let e = s.estimate.as_mut().unwrap();
            e.fast.amount = fast;
            e.fair.amount = 341.0;
            Worth::from_summary(&s, &rates).unwrap().unsure
        };
        assert!(wide(139.0));
        assert!(!wide(200.0));
    }

    #[test]
    fn listed_items_read_as_a_price_check_reads_them() {
        use crate::item::Rarity;
        use crate::route::{Route, route};
        let read = |v: Value| parsed(&serde_json::from_value(v).unwrap()).unwrap();
        let barya = read(json!({
            "typeLine": "Djinn Barya", "baseType": "Djinn Barya", "ilvl": 81,
            "frameTypeId": "Currency",
            "properties": [
                { "name": "Area Level", "values": [["80", 0]], "displayMode": 0 },
                { "name": "Number of Trials", "values": [["4", 0]], "displayMode": 0 },
            ],
        }));
        assert_eq!(
            (barya.name.as_str(), &barya.rarity),
            ("Djinn Barya", &Rarity::Currency)
        );
        // Among those that open as high an area: the campaign's are others.
        let options = crate::query::QueryOptions::from_config(&crate::Config::default(), None);
        let request = crate::query::build(&barya, &options).to_request();
        let request = serde_json::to_value(request).unwrap();
        assert_eq!(
            request["query"]["filters"]["misc_filters"]["filters"]["area_level"]["min"],
            80.0
        );
        let orbs = read(json!({
            "typeLine": "Chaos Orb", "baseType": "Chaos Orb", "frameTypeId": "Currency",
            "properties": [
                { "name": "[StackSize|Stack Size]", "values": [["7/20", 0]], "displayMode": 0 },
            ],
        }));
        assert_eq!(orbs.stack_size.as_ref().unwrap().value, 7);
        assert!(matches!(route(&orbs), Route::Exchange { .. }));
        let recorded: crate::trade::FetchResponse = serde_json::from_str(include_str!(
            "../../../fixtures/http/trade/fetch_recorded.json"
        ))
        .unwrap();
        let dagger = parsed(&recorded.result[0].as_ref().unwrap().item).unwrap();
        assert_eq!(category::trade_category(&dagger), Some("weapon.dagger"));
        assert_eq!(dagger.mods.len(), 4);
    }

    #[test]
    fn shops_are_kept_apart_by_account_and_league() {
        let mut shops = Shops::default();
        shops.of("Me#1", "A").read = 5;
        shops.of("me#1", "B").read = 9;
        shops.of("Them#2", "A").read = 99;
        assert_eq!(shops.shops.len(), 3);
        assert_eq!(shops.latest("ME#1").unwrap().league, "B");
        let json = serde_json::to_string(&shops).unwrap();
        assert_eq!(Shops::from_json(&json).unwrap(), shops);
    }

    fn ids(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("id{i}")).collect()
    }

    #[test]
    fn the_search_names_the_seller_and_nothing_narrower() {
        let found = Found::default();
        let request = request("Seller#1234", found.next_search().unwrap());
        assert_eq!(
            request,
            json!({
                "query": {
                    "status": { "option": "securable" },
                    "stats": [{ "type": "and", "filters": [] }],
                    "filters": {
                        "trade_filters": { "filters": { "account": { "input": "Seller#1234" } } }
                    },
                },
                "sort": { "price": "asc" },
            })
        );
    }

    #[test]
    fn a_small_shop_takes_one_search_and_an_empty_one_too() {
        let mut found = Found::default();
        found.take(&ids(0..37), 37);
        assert_eq!((found.next_search(), found.missing()), (None, 0));
        let mut none = Found::default();
        none.take(&[], 0);
        assert_eq!((none.next_search(), none.missing()), (None, 0));
    }

    #[test]
    fn a_large_shop_is_asked_for_from_both_ends_without_doubles() {
        let mut found = Found::default();
        found.take(&ids(0..100), 150);
        let next = found.next_search().unwrap();
        assert_eq!(request("a", next)["sort"]["price"], "desc");
        let mut dearest = ids(50..150);
        dearest.reverse();
        found.take(&dearest, 150);
        assert_eq!((found.ids.len(), found.next_search()), (150, None));
    }

    #[test]
    fn what_no_search_shows_is_counted() {
        let mut found = Found::default();
        while found.next_search().is_some() {
            found.take(&ids(0..100), 1000);
        }
        assert_eq!(found.missing(), 900);
    }
}
