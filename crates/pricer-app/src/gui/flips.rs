//! The Market window's "Flips" tab: things to buy and sell on at a profit
//! (`pricer_core::flips` has the rules and the reasons). Two lists:
//!
//! - **Items to buy**: instant buyouts under what others ask for the same
//!   or much the same item. While the tick is on and the game is open, the
//!   trade site is looked at every minute or two, and a find brings up a
//!   note over the game (`super::news_note`: in town only). The app only
//!   finds; travelling and buying are the player's.
//! - **Currency**: gaps between the currency exchange's markets
//!   (`pricer_core::currency_flips`), read from poe.ninja while the list is
//!   on screen. No note: the same gaps stand for days.
//!
//! Every find shows what the others ask, each with its mods in a hover,
//! because no rule can say what a rare is worth: the player looks before
//! travelling (told to Ches, 2026-12-26).
//!
//! What the player bought waits under "Yours to sell" until they say what it
//! sold for, and is then listed with what it made
//! (`pricer_core::flip_book`), also with the tick off.
//!
//! Each look is started by the app's own tick, like the Market's gems and
//! the shop, so a switch off, a changed limit or a wait the site asks for
//! simply counts from the next look on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Ui};
use pricer_core::Config;
use pricer_core::flip_book::{self, Book, Bought, Sold};
use pricer_core::flips::{self, Find, Market, Watch};
use pricer_core::history::ago;
use pricer_core::item::Rarity;
use pricer_core::price::{Money, age_text, amount_text};
use pricer_core::trade::FetchResult;
use pricer_core::upgrade_watch::Budget;
use pricer_net::NetError;
use pricer_net::pricer::{CurrencyQuote, FlipKind, FlipLook};
use serde_json::{Value, json};

use super::market::MarketUse;
use super::news_note::{NOTE_WITHIN, NewsNote};
use super::panel::{BAD, MUTED, PRICE, RISING, money};
use super::shop::ShopTab;
use super::textures::Icons;
use crate::upgrade_watch::unix_now;

/// The note's window. Never shown (it has no title bar): it is how the
/// window is found.
pub const NOTE_TITLE: &str = "Orbglass: a flip";
/// How wide the note is, in points.
pub const NOTE_WIDTH: f32 = 420.0;
/// The least pause after a look the trade site's limits had no room for.
const BUSY_WAIT: Duration = Duration::from_secs(60);
/// The pause after one that failed: the site or poe.ninja is down, or
/// refused the search, and asking every minute wouldn't help either.
const DOWN_WAIT: Duration = Duration::from_secs(5 * 60);
/// How often it is looked whether something is due. The overlay draws
/// nothing by itself while it is idle.
const TICK: Duration = Duration::from_secs(5);
/// How long the currency list is good for (poe.ninja's answers are kept an
/// hour, so asking sooner brings the same).
const CURRENCY_GOOD: Duration = Duration::from_secs(60 * 60);
/// After the currency list failed: asked for again then, or by hand.
const CURRENCY_AGAIN: Duration = Duration::from_secs(10 * 60);

/// What the tab sets, as the config keeps it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub on: bool,
    pub spend: String,
    pub profit: String,
}

impl Settings {
    fn of(config: &Config) -> Settings {
        Settings {
            on: config.flip_watch,
            spend: config.flip_spend.clone(),
            profit: config.flip_profit.clone(),
        }
    }

    pub fn put_in(&self, config: &mut Config) {
        config.flip_watch = self.on;
        config.flip_spend.clone_from(&self.spend);
        config.flip_profit.clone_from(&self.profit);
    }
}

/// What a press in the note asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Close,
    /// "Open Flips".
    Open,
}

/// Why no look is made now.
#[derive(Debug, Clone, PartialEq)]
enum Held {
    /// No room beside the player's own price checks, or a wait the site set.
    Busy,
    /// Everything had its turn lately.
    Done,
    Failed(String),
}

/// Which list is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Items,
    Currency,
}

/// The currency list: what came last, for which league and limit, and when.
#[derive(Default)]
struct Currency {
    asking: bool,
    /// What it was asked with (see [`FlipsTab::currency_asked_with`]).
    made_for: String,
    got: Option<CurrencyQuote>,
    failed: Option<String>,
    at: Option<Instant>,
}

/// A look to send: the worker hands the watch back changed.
pub struct Ask {
    pub watch: Watch,
    pub spend: String,
    pub profit: String,
    pub now: u64,
}

pub struct FlipsTab {
    watch: Watch,
    settings: Settings,
    /// The tab changed the settings, and the pointer is still down (a
    /// number being dragged): they go to the config once it is let go.
    edited: bool,
    changed: bool,
    /// When the look now going on began (unix seconds), and its limits.
    looking: Option<(u64, Settings)>,
    not_before: Option<Instant>,
    held: Option<Held>,
    /// What was looked at last, in words.
    last: Option<String>,
    game_open: bool,
    /// Whether requests may be sent: not from a harness or preview run on
    /// the real site (it would spend the user's quota).
    may_look: bool,
    /// The trade site is a stand-in: no pace to keep.
    stand_in: bool,
    file: PathBuf,
    /// What the player bought and sold, and its file.
    book: Book,
    book_file: PathBuf,
    /// What an item to sell goes for as typed, by listing id: until "Sold
    /// it" is pressed it is only a number on the screen.
    typed: BTreeMap<String, String>,
    /// What the player's shop asks for one of them, by listing id: a better
    /// first guess than the app's.
    asking: BTreeMap<String, Money>,
    /// The display currency, for the total.
    display: String,
    /// Whether what is found is written (not on a trial run over the user's
    /// own files).
    save: bool,
    list: List,
    currency: Currency,
    news: NewsNote<Press>,
}

impl FlipsTab {
    pub fn new(cache_dir: &Path, scripted: bool, save: bool) -> FlipsTab {
        let stand_in = crate::check::trade_is_a_stand_in();
        let file = cache_dir.join(flips::FILE);
        let book_file = cache_dir.join(flip_book::FILE);
        FlipsTab {
            // Nothing in it is worth more than an hour or two, so a file
            // that can't be read is simply a fresh start.
            watch: std::fs::read_to_string(&file)
                .map(|json| Watch::from_json(&json))
                .unwrap_or_default(),
            settings: Settings::default(),
            edited: false,
            changed: false,
            looking: None,
            not_before: None,
            held: None,
            last: None,
            game_open: false,
            may_look: !scripted || stand_in,
            stand_in,
            file,
            book: read_book(&book_file, save),
            book_file,
            typed: BTreeMap::new(),
            asking: BTreeMap::new(),
            display: String::new(),
            save,
            list: List::Items,
            currency: Currency::default(),
            news: NewsNote::default(),
        }
    }

    /// The tab's changes since the last call, for the config.
    pub fn take_changed(&mut self) -> Option<Settings> {
        std::mem::take(&mut self.changed).then(|| self.settings.clone())
    }

    /// Follows the config, unless the tab has a change on its way to it.
    pub fn use_settings(&mut self, config: &Config) {
        self.display.clone_from(&config.display_currency);
        let now = Settings::of(config);
        if self.edited || self.changed || self.settings == now {
            return;
        }
        // Other limits, or switched on again: tried now, whatever held the
        // last look up (the site's own waits are the limiter's to keep).
        self.not_before = None;
        self.held = None;
        if !now.on {
            self.news.clear();
        }
        self.settings = now;
    }

    fn limits_set(&self) -> bool {
        Budget::parse(&self.settings.spend).is_some()
            && Budget::parse(&self.settings.profit).is_some()
    }

    /// The look to send now, if one is due (marked as under way).
    /// `game_open` is asked only when all else says yes: it looks through
    /// every window on the desktop.
    pub fn next_look(&mut self, game_open: impl FnOnce() -> bool) -> Option<Ask> {
        if !self.may_look
            || !self.settings.on
            || self.looking.is_some()
            || !self.limits_set()
            || self.not_before.is_some_and(|at| Instant::now() < at)
            || (!self.stand_in && self.watch.due_in(unix_now()) > 0)
        {
            return None;
        }
        self.game_open = game_open();
        if !self.game_open {
            return None;
        }
        let now = unix_now();
        self.looking = Some((now, self.settings.clone()));
        Some(Ask {
            watch: self.watch.clone(),
            spend: self.settings.spend.clone(),
            profit: self.settings.profit.clone(),
            now,
        })
    }

    /// A look's end: the watch as it is after it, and what came of it.
    pub fn looked(&mut self, mut watch: Watch, result: Result<Option<FlipLook>, NetError>) {
        let Some((started, asked)) = self.looking.take() else {
            return;
        };
        if (&asked.spend, &asked.profit) != (&self.settings.spend, &self.settings.profit) {
            // Judged by limits changed since: only the pace is kept.
            self.watch.last = watch.last;
            self.watch.looks = watch.looks;
            self.keep();
            return;
        }
        // What the player put away or saw meanwhile stays so.
        watch.follow(&self.watch);
        self.watch = watch;
        if let Some(m) = &self.watch.market {
            self.book.in_league(&m.league);
        }
        self.held = None;
        match result {
            Ok(Some(look)) => {
                self.last = Some(match &look.what {
                    FlipKind::Hunt(category) => format!("cheap {}", kind_words(category)),
                    FlipKind::Priced(name) => name.clone(),
                });
                if look.new && self.settings.on {
                    let new = self.watch.finds.iter().filter(|f| f.at == started);
                    self.news.tell(new.map(|f| f.listing.id.clone()));
                }
            }
            Ok(None) => self.hold(Held::Done, BUSY_WAIT),
            Err(
                NetError::RateLimited { retry_in }
                | NetError::Penalized { retry_in, .. }
                | NetError::FailedRecently { retry_in, .. },
            ) => self.hold(Held::Busy, retry_in.max(BUSY_WAIT)),
            Err(e) => self.hold(Held::Failed(e.to_string()), DOWN_WAIT),
        }
        self.keep();
    }

    fn hold(&mut self, why: Held, wait: Duration) {
        tracing::info!(?why, ?wait, "no look for flips");
        self.not_before = Some(Instant::now() + wait);
        self.held = Some(why);
    }

    fn keep(&self) {
        self.write(&self.file, &self.watch);
    }

    fn keep_book(&self) {
        self.write(&self.book_file, &self.book);
    }

    fn write(&self, file: &Path, what: &impl serde::Serialize) {
        if !self.save {
            return;
        }
        let written = serde_json::to_vec(what)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::config_file::write_atomically(file, &bytes));
        if let Err(e) = written {
            tracing::warn!(error = format!("{e:#}"), "the flips couldn't be kept");
        }
    }

    /// The league the last look was made in; empty while none was.
    fn league(&self) -> &str {
        self.watch.market.as_ref().map_or("", |m| &m.league)
    }

    /// The player bought a find: it waits to be sold.
    fn bought(&mut self, id: &str) {
        if let Some(find) = self.watch.finds.iter().find(|f| f.listing.id == id) {
            let league = self.league().to_owned();
            self.book.buy(find, &league, unix_now());
            self.watch.dismiss(id);
            self.keep();
            self.keep_book();
        }
    }

    /// What "Sold it" would keep: as typed, else what the shop asks, else
    /// the app's guess.
    fn price_of(&self, b: &Bought) -> String {
        let id = &b.listing.id;
        self.typed.get(id).cloned().unwrap_or_else(|| {
            let known = self.asking.get(id).unwrap_or(&b.guess);
            // Nobody types a price finer than a tenth.
            let amount = (known.amount * 10.0).round() / 10.0;
            Budget(Money {
                amount,
                currency: known.currency.clone(),
            })
            .text()
        })
    }

    /// The player sold an item, for the price beside it.
    fn sold(&mut self, id: &str) {
        let Some(b) = self.book.holding.iter().find(|b| b.listing.id == id) else {
            return;
        };
        let Some(Budget(got)) = Budget::parse(&self.price_of(b)) else {
            return;
        };
        let rates = self.watch.market.as_ref().map(|m| &m.rates);
        self.book.sell(id, got, rates, unix_now());
        self.typed.remove(id);
        self.keep_book();
    }

    /// What the flips were said to sell for ([`Book::known`]).
    pub fn said(&self, rates: &pricer_core::price::Rates) -> Vec<pricer_core::sales::Known> {
        self.book.known(rates)
    }

    /// Brings this and My shop together: an item both know is asked about
    /// once, wherever the player answers first. Called every frame.
    pub fn follow_shop(&mut self, shop: &mut ShopTab, shown: bool) {
        let rates = self.watch.market.as_ref().map(|m| &m.rates);
        let mut changed = false;
        for (item, got) in shop.take_sold() {
            changed |= self.book.sold_in_shop(&item, got, rates, unix_now());
        }
        for sale in shop.take_site_sold() {
            changed |= self.book.sold_on_site(&sale, rates);
        }
        for item in shop.take_unsold() {
            changed |= self.book.unsold_in_shop(&item);
        }
        while let Some(at) = self.book.next_answered(shop.gone()) {
            shop.sold_elsewhere(at);
            // The answer was given here: not a second sale.
            shop.take_sold();
            changed = true;
        }
        if changed {
            self.keep_book();
        }
        if shown {
            let holding = self.book.holding.iter();
            self.asking = holding
                .filter_map(|b| Some((b.listing.id.clone(), shop.asks(&b.listing.item)?)))
                .collect();
        }
    }

    /// What the currency list depends on: the league, and the most to spend.
    pub fn currency_asked_with(config: &Config) -> String {
        format!("{}|{}", config.league, config.flip_spend)
    }

    /// Whether to ask for the currency list now (then marked as asked for):
    /// called while the tab is on screen.
    pub fn next_currency(&mut self, config: &Config) -> bool {
        let asked = Self::currency_asked_with(config);
        let c = &mut self.currency;
        if self.list != List::Currency || !self.may_look || c.asking {
            return false;
        }
        let good_for = if c.failed.is_some() {
            CURRENCY_AGAIN
        } else {
            CURRENCY_GOOD
        };
        if c.made_for == asked && c.at.is_some_and(|at| at.elapsed() < good_for) {
            return false;
        }
        // Another league's rates are no stand-in for this one's, neither
        // until the new ones come nor if they don't. (Another limit's are:
        // the same prices, cut elsewhere.)
        let league = |made_for: &str| made_for.rsplit_once('|').map(|(l, _)| l.to_owned());
        if league(&c.made_for) != league(&asked) {
            c.got = None;
            c.failed = None;
        }
        c.asking = true;
        c.made_for = asked;
        true
    }

    /// The currency list, or why not.
    pub fn currency_came(&mut self, made_for: &str, result: Result<CurrencyQuote, NetError>) {
        let c = &mut self.currency;
        c.asking = false;
        c.at = Some(Instant::now());
        if c.made_for != made_for {
            // Of another league or limit: asked for again.
            c.at = None;
            return;
        }
        match result {
            Ok(quote) => {
                c.failed = None;
                c.got = Some(quote);
            }
            // The last list stays, with why there is no newer one.
            Err(e) => c.failed = Some(e.to_string()),
        }
    }

    /// When to wake up next; `None` while switched off.
    pub fn wake(&self) -> Option<Duration> {
        (self.may_look && self.settings.on).then_some(TICK)
    }

    /// The finds not seen in the tab yet: the menu's count.
    pub fn unseen(&self) -> usize {
        if self.settings.on {
            self.watch.unseen()
        } else {
            0
        }
    }

    /// Whether nothing shown is still on its way (a harness's "ready"). The
    /// looks go on by themselves for as long as the tick is on.
    pub fn settled(&self) -> bool {
        match self.list {
            List::Items => self.looking.is_none(),
            List::Currency => {
                !self.currency.asking && (self.currency.at.is_some() || !self.may_look)
            }
        }
    }

    fn find(&self, id: &str) -> Option<&Find> {
        self.watch.finds.iter().find(|f| f.listing.id == id)
    }

    /// Whether the note is on screen, bringing it up when there is news and
    /// `free` (a town, and nothing else in the way).
    pub fn noting(&mut self, free: bool) -> bool {
        let now = unix_now();
        let finds = &self.watch.finds;
        let find = |id: &str| finds.iter().find(|f| f.listing.id == id);
        self.news.noting(
            free,
            |id| find(id).is_some_and(|f| !f.seen && now.saturating_sub(f.at) < NOTE_WITHIN),
            |id| find(id).is_some(),
        )
    }

    pub fn has_note(&self) -> bool {
        self.news.is_up()
    }

    /// Whether there is a find to tell of, on screen or held back until a
    /// town. A restart would forget it (the finds are kept, not which were
    /// told of), so an update waits: half an hour at most, as an older find
    /// isn't told of any more.
    pub fn has_news(&self) -> bool {
        self.has_note() || self.news.waiting() > 0
    }

    pub fn close_note(&mut self) {
        self.news.close();
    }

    pub fn pressed(&mut self, press: Option<Press>) {
        self.news.pressed(press);
    }

    pub fn take_press(&mut self) -> Option<Press> {
        self.news.take_press()
    }

    /// The note's "Open Flips": the finds, not the currency list.
    pub fn show_items(&mut self) {
        self.list = List::Items;
    }

    /// The finds are on screen: seen, and in need of no note.
    fn seen(&mut self) {
        self.news.told();
        if self.watch.unseen() > 0 {
            self.watch.see_all();
            self.keep();
        }
    }

    /// How it stands, in a line; whether that is trouble.
    fn status(&self) -> (String, bool) {
        let next = || {
            let pace = self.watch.due_in(unix_now());
            let held = self.not_before.map_or(0, |at| {
                at.saturating_duration_since(Instant::now()).as_secs()
            });
            match pace.max(held) {
                0..90 => "The next look is within a minute or two.".to_owned(),
                s => format!("The next look is in {} min.", s.div_ceil(60)),
            }
        };
        if !self.limits_set() {
            return (
                "Set the most you'd spend on one item to start.".into(),
                false,
            );
        }
        if self.looking.is_some() {
            return ("Looking now...".into(), false);
        }
        match &self.held {
            Some(Held::Busy) => {
                return (
                    format!(
                        "Waiting: your price checks come first at the trade site. {}",
                        next()
                    ),
                    false,
                );
            }
            Some(Held::Done) => {
                return (
                    format!(
                        "Everything was looked at in the last few minutes. {}",
                        next()
                    ),
                    false,
                );
            }
            Some(Held::Failed(why)) => {
                let why = why.trim_end_matches('.');
                return (format!("The last look failed: {why}. {}", next()), true);
            }
            None => {}
        }
        let last = match (&self.last, self.watch.last) {
            (Some(what), Some(at)) => {
                let ago = ago(unix_now().saturating_sub(at));
                format!("Last looked at {what}, {ago}. ")
            }
            _ => String::new(),
        };
        let next = if self.game_open || self.watch.due_in(unix_now()) > 0 {
            next()
        } else {
            "It looks while the game is open.".to_owned()
        };
        (format!("{last}{next}"), false)
    }

    /// What this league's flips made together.
    fn made(&self) -> Option<Money> {
        let Market { league, rates } = self.watch.market.as_ref()?;
        self.book.total(league, rates, &self.display)
    }

    /// For the harness's `state` dump.
    pub fn state(&self) -> Value {
        json!({
            "on": self.settings.on,
            "looking": self.looking.is_some(),
            "held": self.held.as_ref().map(|h| format!("{h:?}")),
            "last": self.last,
            "looks": self.watch.looks,
            "waiting": self.news.waiting(),
            "unseen": self.unseen(),
            "note": self.news.is_up().then(|| self.news.ids().len()),
            "finds": self.watch.finds.iter().map(|f| json!({
                "id": f.listing.id,
                "name": f.name,
                "price": f.price().map(|p| p.to_string()),
                "resale": f.resale.to_string(),
                "profit": f.profit.to_string(),
                "least": f.least.as_ref().map(|m| m.to_string()),
                "others": f.others.len(),
                "seen": f.seen,
            })).collect::<Vec<_>>(),
            "holding": self.book.holding_in(self.league()).map(|b| json!({
                "id": b.listing.id,
                "name": b.name,
                "paid": b.paid.to_string(),
                "guess": b.guess.to_string(),
                "price": self.price_of(b),
            })).collect::<Vec<_>>(),
            "sold": self.book.sold_in(self.league()).map(|s| json!({
                "id": s.bought.listing.id,
                "got": s.got.to_string(),
                "made": s.made.as_ref().map(|m| m.to_string()),
            })).collect::<Vec<_>>(),
            "made": self.made().map(|m| m.to_string()),
            "currency": self.currency.got.as_ref().map(|q| &q.flips),
            "currency_failed": self.currency.failed,
        })
    }
}

/// The player's flips; a file that can't be read is set aside, not lost,
/// as their own answers are in it.
fn read_book(file: &Path, save: bool) -> Book {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Book::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "the flips' book can't be read; kept as flip-book.json.bad");
        if save {
            let _ = std::fs::rename(file, file.with_extension("json.bad"));
        }
        Book::default()
    })
}

/// A trade category in a player's words ("accessory.ring": "rings").
fn kind_words(category: &str) -> String {
    match category.rsplit('.').next().unwrap_or(category) {
        "chest" => "body armours".into(),
        "onesword" => "one-handed swords".into(),
        "twosword" => "two-handed swords".into(),
        "warstaff" => "quarterstaves".into(),
        "staff" => "staves".into(),
        "focus" => "foci".into(),
        // Plural already.
        k @ ("gloves" | "boots") => k.into(),
        k => format!("{k}s"),
    }
}

/// What a row's buttons were pressed for.
enum Used {
    Open(String),
    Away(String),
    Bought(String),
    /// The price beside an item to sell was changed.
    Typed(String, String),
    Sold(String),
    Unsold(String),
    Drop(String),
}

/// The tab's contents; the list is at most `height` tall.
pub fn contents(
    ui: &mut Ui,
    f: &mut FlipsTab,
    icons: &mut Icons,
    height: f32,
) -> Option<MarketUse> {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut f.list, List::Items, "Items to buy")
            .on_hover_text("Items on instant buyout for less than similar ones");
        ui.selectable_value(&mut f.list, List::Currency, "Currency exchange")
            .on_hover_text("Things you can buy with one currency and sell for another at a profit");
    });
    match f.list {
        List::Items => items(ui, f, icons, height),
        List::Currency => {
            currency(ui, &mut f.currency, icons, height);
            None
        }
    }
}

/// The tick and the limits.
fn settings(ui: &mut Ui, f: &mut FlipsTab) {
    let mut now = f.settings.clone();
    ui.checkbox(&mut now.on, "Tell me when something is for sale too cheap")
        .on_hover_text(
            "While the game is open, looks at the trade site every minute or two, mostly at \
             rares. Your own price checks always come first. A note comes up in town or your \
             hideout when there is one, and you decide whether to travel.",
        );
    ui.horizontal_wrapped(|ui| {
        ui.label("Spend up to");
        let hint = "The most to pay for one item: click to type it";
        super::upgrade_watch::amount(ui, "flip-spend", &mut now.spend, hint);
        ui.label("and make at least");
        let hint = "The smallest profit worth telling you about, even if it sells for well under what others ask. Lower it to see more finds.";
        super::upgrade_watch::amount(ui, "flip-profit", &mut now.profit, hint);
    });
    // Dragged to nothing: a flip must make something, and the config takes
    // no other answer.
    if Budget::parse(&now.profit).is_none() {
        now.profit.clone_from(&f.settings.profit);
    }
    if now != f.settings {
        f.settings = now;
        f.edited = true;
    }
    // A number being dragged changes on every frame, and each change would
    // write the config file.
    if f.edited && !ui.input(|i| i.pointer.any_down()) {
        f.edited = false;
        f.changed = true;
    }
}

fn items(ui: &mut Ui, f: &mut FlipsTab, icons: &mut Icons, height: f32) -> Option<MarketUse> {
    settings(ui, f);
    let on = f.settings.on;
    if on {
        let (status, trouble) = f.status();
        let colour = if trouble { BAD } else { MUTED };
        ui.add(egui::Label::new(RichText::new(status).color(colour)).wrap());
        f.seen();
        super::travel::note(ui, f.watch.finds.iter().map(|f| f.listing.id.as_str()));
    }
    let mut used = None;
    egui::ScrollArea::vertical()
        .id_salt("flips")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Newest news first: a bargain lasts minutes, the player's own
            // items wait.
            if on {
                super::look::separator(ui);
                if f.watch.finds.is_empty() {
                    ui.label("Nothing yet. Anything found is listed here for two hours.");
                }
                for find in &f.watch.finds {
                    row(ui, find, icons, &mut used);
                    ui.add_space(8.0);
                }
            }
            book(ui, f, icons, &mut used);
        });
    match used? {
        Used::Open(url) => Some(MarketUse::Open(url)),
        Used::Away(id) => {
            f.watch.dismiss(&id);
            f.keep();
            None
        }
        Used::Bought(id) => {
            f.bought(&id);
            None
        }
        Used::Typed(id, price) => {
            f.typed.insert(id, price);
            None
        }
        Used::Sold(id) => {
            f.sold(&id);
            None
        }
        Used::Unsold(id) => {
            f.book.unsell(&id);
            f.keep_book();
            None
        }
        Used::Drop(id) => {
            f.book.drop_item(&id);
            f.typed.remove(&id);
            f.keep_book();
            None
        }
    }
}

/// The items bought and not sold yet, and the flips done with what they
/// made. Nothing while there are none.
fn book(ui: &mut Ui, f: &FlipsTab, icons: &mut Icons, used: &mut Option<Used>) {
    let heading = |text: &str| RichText::new(text).strong().size(16.0);
    let mut holding = f.book.holding_in(f.league()).peekable();
    if holding.peek().is_some() {
        super::look::separator(ui);
        ui.label(heading("Yours to sell"));
        for b in holding {
            to_sell(ui, b, f.price_of(b), icons, used);
            ui.add_space(8.0);
        }
    }
    let mut sold = f.book.sold_in(f.league()).peekable();
    if sold.peek().is_some() {
        super::look::separator(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(heading("Sold"));
            if let Some(total) = f.made() {
                ui.label("In total you");
                outcome(ui, icons, &total);
            }
        });
        for s in sold {
            done(ui, s, icons, used);
        }
    }
}

/// "made 15 chaos" or "lost 3 chaos".
fn outcome(ui: &mut Ui, icons: &mut Icons, m: &Money) {
    let (word, colour) = if m.amount < 0.0 {
        ("lost", BAD)
    } else {
        ("made", RISING)
    };
    ui.label(RichText::new(word).color(colour));
    let size = Money {
        amount: m.amount.abs(),
        currency: m.currency.clone(),
    };
    money(ui, icons, &size, colour, None);
}

/// An item to sell: what it cost, and what it sold for once it has.
fn to_sell(ui: &mut Ui, b: &Bought, mut price: String, icons: &mut Icons, used: &mut Option<Used>) {
    let id = &b.listing.id;
    ui.push_id(("to sell", id), |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("x")
                    .on_hover_text("Take it off this list: you kept it, or didn't get it")
                    .clicked()
                {
                    *used = Some(Used::Drop(id.clone()));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    name(ui, &b.listing, &b.name);
                });
            });
        });
        ui.indent("price", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Bought for");
                money(ui, icons, &b.paid, PRICE, None);
                ui.label(RichText::new("should sell for about").color(MUTED));
                money(ui, icons, &b.guess, MUTED, None);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Sold for");
                let before = price.clone();
                let hint = "What you got for it: click to type it";
                super::upgrade_watch::amount(ui, "flip-sold", &mut price, hint);
                let set = Budget::parse(&price).is_some();
                if price != before {
                    *used = Some(Used::Typed(id.clone(), price));
                }
                if ui.add_enabled(set, egui::Button::new("Sold it")).clicked() {
                    *used = Some(Used::Sold(id.clone()));
                }
            });
        });
    });
}

/// A flip done, in two lines: what it made, and the app's guess beside what
/// it went for.
fn done(ui: &mut Ui, s: &Sold, icons: &mut Icons, used: &mut Option<Used>) {
    let b = &s.bought;
    ui.push_id(("sold", &b.listing.id, s.at), |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("x")
                    .on_hover_text("Not sold after all: moves it back to \"Yours to sell\"")
                    .clicked()
                {
                    *used = Some(Used::Unsold(b.listing.id.clone()));
                }
                ui.label(
                    RichText::new(ago(unix_now().saturating_sub(s.at)))
                        .small()
                        .color(MUTED),
                );
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    name(ui, &b.listing, &b.name);
                });
            });
        });
        ui.indent("made", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Bought for");
                money(ui, icons, &b.paid, PRICE, None);
                ui.label("sold for");
                money(ui, icons, &s.got, PRICE, None);
                if let Some(m) = &s.made {
                    outcome(ui, icons, m);
                }
                ui.label(RichText::new("the app expected").color(MUTED));
                money(ui, icons, &b.guess, MUTED, None);
            });
        });
    });
}

/// A listing's own name and mods, for a hover.
fn mods(ui: &mut Ui, l: &FetchResult) {
    ui.set_max_width(420.0);
    let details = l.item.details();
    ui.label(RichText::new(&details.title).strong());
    for m in &details.mods {
        ui.label(&m.text);
    }
    super::travel::permanent_rune(ui, l.item.permanent_rune());
}

/// The item's picture and its name in its rarity's colour, the mods in a
/// hover.
fn name(ui: &mut Ui, listing: &FetchResult, name: &str) {
    let item = &listing.item;
    let rarity = item.rarity.as_deref().unwrap_or("Normal");
    let art = pricer_core::inventory::art(
        &item.name,
        Some(&item.base_type),
        Some(&rarity.to_uppercase()),
    );
    if let Some(t) = art.and_then(|a| super::gem_icons::art_texture(ui.ctx(), &a)) {
        ui.add(egui::Image::new(&t).max_size(egui::vec2(28.0, 28.0)));
    }
    let colour = super::look::dress(&Rarity::from_text(rarity)).colour;
    ui.add(
        egui::Label::new(RichText::new(name).strong().color(colour))
            .truncate()
            .sense(egui::Sense::hover()),
    )
    .on_hover_ui(|ui| mods(ui, listing));
}

/// What to do with it, and what the others ask: what a find is judged by.
fn worth(ui: &mut Ui, f: &Find, icons: &mut Icons) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Buy for");
        if let Some(p) = f.price() {
            money(ui, icons, &p, PRICE, None);
        }
        ui.label(if f.exchange {
            "and sell on the currency exchange for"
        } else {
            "and sell for"
        });
        money(ui, icons, &f.resale, PRICE, None);
        ui.label(RichText::new("to make").color(RISING));
        // Both ends, the careful one first: the first is what the find was
        // let through by, the second what it makes at the price named.
        if let Some(least) = f.low_end() {
            money(ui, icons, least, RISING, None)
                .on_hover_text("If it sells for well under what others ask, as rares often do");
            ui.label(RichText::new("to").color(RISING));
        }
        money(ui, icons, &f.profit, RISING, None);
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("The next cheapest ones cost").color(MUTED));
        for l in &f.others {
            if let Some(p) = Money::of(l) {
                money(ui, icons, &p, MUTED, None).on_hover_ui(|ui| mods(ui, l));
            }
        }
    });
}

/// One find; what was pressed goes to `used`.
fn row(ui: &mut Ui, f: &Find, icons: &mut Icons, used: &mut Option<Used>) {
    ui.push_id(&f.listing.id, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("x")
                    .on_hover_text("Remove this one from the list")
                    .clicked()
                {
                    *used = Some(Used::Away(f.listing.id.clone()));
                }
                super::travel::button(ui, &f.listing, "Travel to hideout");
                ui.label(
                    RichText::new(ago(unix_now().saturating_sub(f.at)))
                        .small()
                        .color(MUTED),
                );
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    name(ui, &f.listing, &f.name);
                });
            });
        });
        ui.indent("worth", |ui| {
            worth(ui, f, icons);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("I bought it")
                    .on_hover_text("Keeps it under \"Yours to sell\", to say what it sold for")
                    .clicked()
                {
                    *used = Some(Used::Bought(f.listing.id.clone()));
                }
                if ui
                    .small_button(format!("See all {} like it", f.for_sale))
                    .on_hover_text("Open the search it was compared by on the trade site")
                    .clicked()
                {
                    *used = Some(Used::Open(f.url.clone()));
                }
            });
        });
    });
}

/// The Currency list.
fn currency(ui: &mut Ui, c: &mut Currency, icons: &mut Icons, height: f32) {
    if c.asking {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Asking poe.ninja...").color(MUTED));
        });
    }
    if let Some(why) = &c.failed {
        ui.add(egui::Label::new(RichText::new(why).color(BAD)).wrap());
        if ui.button("Try again").clicked() {
            c.at = None;
        }
    }
    let Some(quote) = &c.got else {
        return;
    };
    let age = quote.age + c.at.map_or(Duration::ZERO, |at| at.elapsed());
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "poe.ninja's rates ({}). Check them on the exchange in the game before you buy: \
                 it takes a fee in gold, and big orders move the rate.",
                match age_text(age) {
                    t if t == "now" => "just in".to_owned(),
                    t => format!("{t} old"),
                }
            ))
            .color(MUTED),
        )
        .wrap(),
    );
    egui::ScrollArea::vertical()
        .id_salt("currency flips")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            super::look::separator(ui);
            ui.label(
                RichText::new("Buy with one currency, sell for another")
                    .strong()
                    .size(16.0),
            );
            if quote.flips.gaps.is_empty() {
                ui.label(RichText::new("Nothing with a profit right now.").color(MUTED));
            }
            for g in &quote.flips.gaps {
                let Some(l) = &g.lot else { continue };
                ui.horizontal_wrapped(|ui| {
                    currency_name(ui, icons, &g.id, &g.name);
                    ui.label(
                        RichText::new(format!("about {:.0} traded a day", g.daily))
                            .small()
                            .color(MUTED),
                    );
                });
                // What to type into the exchange, so whole orbs only.
                ui.indent((&g.id, "lot"), |ui| {
                    let line = ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Buy {} for", l.count));
                        money(ui, icons, &l.pay, PRICE, None);
                        ui.label(format!("then sell {} for", l.count));
                        money(ui, icons, &l.get, PRICE, None);
                    });
                    let each = format!("One costs {} and sells for {}", g.buy, g.sell);
                    line.response.on_hover_text(each);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("to make about").color(RISING));
                        money(ui, icons, &l.gain, RISING, None);
                        ui.label(RichText::new(format!("+{:.0}%", l.percent)).color(RISING));
                    });
                });
            }
            super::look::separator(ui);
            ui.label(
                RichText::new("Different from this week's average")
                    .strong()
                    .size(16.0),
            )
            .on_hover_text("It may go back to its usual rate, or keep moving");
            if quote.flips.moves.is_empty() {
                ui.label(RichText::new("Everything trades about as usual.").color(MUTED));
            }
            for m in &quote.flips.moves {
                ui.horizontal_wrapped(|ui| {
                    currency_name(ui, icons, &m.id, &m.name);
                    if m.now.amount < 1.0 {
                        // "0.13 div each" is no price anyone thinks in.
                        let one = Money {
                            amount: 1.0,
                            currency: m.now.currency.clone(),
                        };
                        let bought = |each: f64| amount_text(1.0 / each);
                        money(ui, icons, &one, PRICE, None);
                        ui.label(format!(
                            "buys {} now, usually {}; its price",
                            bought(m.now.amount),
                            bought(m.usual.amount)
                        ));
                    } else {
                        money(ui, icons, &m.now, PRICE, None);
                        ui.label("now, usually");
                        money(ui, icons, &m.usual, PRICE, None);
                    }
                    let (sign, colour) = if m.percent > 0.0 {
                        ("+", RISING)
                    } else {
                        ("", BAD)
                    };
                    ui.label(RichText::new(format!("{sign}{:.0}%", m.percent)).color(colour));
                });
            }
        });
}

/// A currency's icon and name.
fn currency_name(ui: &mut Ui, icons: &mut Icons, id: &str, name: &str) {
    if let Some(icon) = icons.get(ui.ctx(), id) {
        ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(20.0, 20.0)));
    }
    ui.label(RichText::new(name).strong());
}

/// The note's words and buttons: the best of what was found.
pub fn note(ui: &mut Ui, f: &mut FlipsTab, icons: &mut Icons) -> Option<Press> {
    let ids: Vec<&String> = f
        .news
        .ids()
        .iter()
        .filter(|id| f.find(id).is_some())
        .collect();
    let find = f.find(ids.first()?)?;
    let mut press = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("For sale too cheap")
                .strong()
                .size(16.0)
                .color(PRICE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("x")
                .on_hover_text("It stays listed in the Market's Flips tab")
                .clicked()
            {
                press = Some(Press::Close);
            }
        });
    });
    ui.horizontal(|ui| name(ui, &find.listing, &find.name));
    worth(ui, find, icons);
    let found = ago(unix_now().saturating_sub(find.at));
    let more = match ids.len() - 1 {
        0 => String::new(),
        n => format!(", and {n} more"),
    };
    ui.label(RichText::new(format!("Found {found}{more}")).color(MUTED));
    ui.horizontal(|ui| {
        super::travel::button(ui, &find.listing, "Travel to hideout");
        if ui.small_button("Open Flips").clicked() {
            press = Some(Press::Open);
        }
    });
    super::travel::note(ui, [find.listing.id.as_str()]);
    f.news.stay(ui);
    press
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab() -> FlipsTab {
        let mut f = FlipsTab::new(Path::new("no-such"), false, false);
        f.stand_in = false;
        f.settings = Settings {
            on: true,
            spend: "5 divine".into(),
            profit: "1 divine".into(),
        };
        f
    }

    /// A look that found the listing `id`.
    fn found(f: &mut FlipsTab, id: &str) {
        let ask = f.next_look(|| true).expect("a look is due");
        let one = |amount: f64| json!({"amount": amount, "currency": "divine"});
        let mut watch = ask.watch;
        watch.last = Some(ask.now);
        watch.finds.push(
            serde_json::from_value(json!({
                "listing": {"id": id}, "name": id, "others": [], "gain": 300.0,
                "profit": one(1.0), "resale": one(3.0), "next": one(3.2),
                "for_sale": 9, "url": "", "at": ask.now,
            }))
            .unwrap(),
        );
        // As the rules note what was told of; not public to write.
        let mut kept = serde_json::to_value(&watch).unwrap();
        kept["told"][id] = json!(ask.now);
        let watch = Watch::from_json(&kept.to_string());
        f.looked(
            watch,
            Ok(Some(FlipLook {
                what: FlipKind::Priced(id.into()),
                new: true,
                total: 9,
                fetched: 9,
                level: 0,
                ask: None,
                read: Vec::new(),
            })),
        );
    }

    #[test]
    fn a_look_waits_for_the_game_the_limits_and_its_pace() {
        let mut f = tab();
        assert!(f.next_look(|| false).is_none(), "the game is closed");
        f.settings.spend.clear();
        assert!(f.next_look(|| true).is_none(), "no limit set");
        assert!(f.status().0.starts_with("Set the most"));
        f.settings.spend = "5 divine".into();
        found(&mut f, "a");
        assert!(f.next_look(|| true).is_none(), "not at once again");
        assert!(f.noting(true));
        assert_eq!(f.unseen(), 1);
        f.seen();
        assert_eq!(f.unseen(), 0);
    }

    #[test]
    fn a_find_put_away_during_a_look_stays_away() {
        let mut f = tab();
        found(&mut f, "a");
        f.watch.last = None;
        let ask = f.next_look(|| true).unwrap();
        f.watch.dismiss("a");
        f.looked(ask.watch, Ok(None));
        assert!(f.watch.finds.is_empty());
        assert!(f.status().0.starts_with("Everything was looked at"));
    }

    #[test]
    fn no_room_is_a_wait_and_a_failure_is_told() {
        let mut f = tab();
        let ask = f.next_look(|| true).unwrap();
        let retry_in = Duration::from_secs(5);
        f.looked(ask.watch, Err(NetError::RateLimited { retry_in }));
        assert!(f.next_look(|| true).is_none());
        let (status, trouble) = f.status();
        assert!(status.contains("price checks come first") && !trouble);
        f.not_before = None;
        let ask = f.next_look(|| true).unwrap();
        f.looked(ask.watch, Err(NetError::NotReady("no rates".into())));
        assert!(f.status().1);
        assert!(f.next_look(|| true).is_none(), "not asked in a loop");
    }

    #[test]
    fn limits_changed_during_a_look_drop_what_it_found() {
        let mut f = tab();
        let ask = f.next_look(|| true).unwrap();
        let mut watch = ask.watch;
        watch.last = Some(ask.now);
        f.settings.spend = "1 divine".into();
        f.looked(watch, Ok(None));
        assert!(f.held.is_none());
        assert_eq!(f.watch.last, Some(ask.now), "the pace holds");
    }

    /// A listing priced in divines, with a mod to tell it by.
    fn priced(id: &str, amount: f64) -> Value {
        json!({
            "id": id,
            "item": {"name": "Horror Nail", "baseType": "Topaz Ring", "rarity": "Rare",
                     "explicitMods": [{"description": format!("{id} to maximum Life")}]},
            "listing": {"price": {"amount": amount, "currency": "divine"}},
        })
    }

    /// The tab with the find `id`, bought for a divine.
    fn with_bought(id: &str) -> FlipsTab {
        let mut f = tab();
        found(&mut f, id);
        f.watch.finds[0].listing = serde_json::from_value(priced(id, 1.0)).unwrap();
        f.bought(id);
        f
    }

    #[test]
    fn a_find_bought_waits_and_is_sold_for_the_price_beside_it() {
        let mut f = with_bought("a");
        assert!(f.watch.finds.is_empty());
        let price = |f: &FlipsTab| f.price_of(&f.book.holding[0]);
        assert_eq!(price(&f), "3 divine", "the app's guess");
        f.typed.insert("a".into(), String::new());
        f.sold("a");
        assert!(f.book.sold.is_empty(), "no price, no sale");
        f.typed.insert("a".into(), "2.5 divine".into());
        // Other limits throw the finds away, not what was bought.
        f.watch.settle("other limits", 9);
        f.sold("a");
        assert_eq!(f.book.sold[0].made.as_ref().unwrap().amount, 1.5);
    }

    /// One answer counts for both, whichever tab it is given in.
    #[test]
    fn a_flip_in_the_shop_is_asked_about_once() {
        let left = |dir: &Path| {
            let shops = json!({"shops": [{
                "league": "L", "account": "Me#1", "instant_only": true,
                "gone": [{"item": {"listing": priced("a", 4.0), "ask": 1.0, "since": 1},
                          "last_seen": 1, "missed": 2}],
            }]});
            std::fs::write(dir.join(pricer_core::shop::FILE), shops.to_string()).unwrap();
            let mut s = ShopTab::new(dir, true, false);
            s.configure(Some("Me#1".into()), "L");
            assert_eq!(s.gone().count(), 1);
            s
        };
        let dir = tempfile::tempdir().unwrap();

        // Told to the shop.
        let (mut f, mut shop) = (with_bought("a"), left(dir.path()));
        f.follow_shop(&mut shop, true);
        assert_eq!(f.price_of(&f.book.holding[0]), "4 divine", "what it asks");
        let sold = crate::phone::Press::Sold {
            id: "a".into(),
            sold: true,
        };
        shop.press(&sold).unwrap();
        f.follow_shop(&mut shop, true);
        assert_eq!(f.book.sold[0].made.as_ref().unwrap().amount, 3.0);

        // Told here.
        let (mut f, mut shop) = (with_bought("a"), left(dir.path()));
        f.sold("a");
        f.follow_shop(&mut shop, true);
        assert_eq!(shop.gone().count(), 0);
        assert_eq!(f.book.sold.len(), 1);

        // Taken out of the shop is no sale.
        let (mut f, mut shop) = (with_bought("a"), left(dir.path()));
        let kept = crate::phone::Press::Sold {
            id: "a".into(),
            sold: false,
        };
        shop.press(&kept).unwrap();
        f.follow_shop(&mut shop, true);
        assert_eq!(f.book.holding.len(), 1);
    }

    /// Audit (2026-12-26): after a change of league the old league's rates
    /// stayed on screen until the new ones came, and for as long as poe.ninja
    /// had none.
    #[test]
    fn another_leagues_rates_are_not_shown() {
        let mut f = tab();
        f.may_look = true;
        f.list = List::Currency;
        let mut config = Config {
            league: "Old League".into(),
            ..Config::default()
        };
        assert!(f.next_currency(&config));
        let quote = CurrencyQuote {
            flips: Default::default(),
            age: Duration::ZERO,
        };
        f.currency_came(&FlipsTab::currency_asked_with(&config), Ok(quote));
        assert!(f.currency.got.is_some());
        // Another limit: the same league's rates, good to look at meanwhile.
        config.flip_spend = "9 divine".into();
        assert!(f.next_currency(&config));
        assert!(f.currency.got.is_some());
        f.currency.asking = false;
        config.league = "New League".into();
        assert!(f.next_currency(&config));
        assert!(f.currency.got.is_none());
    }
}
