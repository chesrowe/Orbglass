//! The Market window's "My shop" tab: everything the user has for sale,
//! each asking price judged against today's, with a better one where there
//! is one; and what left the shop since, asked about ("Did it sell?"), so that the
//! suggestions learn from real sales (`pricer_core::shop` has the rules
//! and the reasons).
//!
//! The trade site's limits shape it. A whole shop is far more searches than
//! a price check, and both draw on the same limits, so: nothing is sent
//! while the tab isn't on screen; the shop is read when it is shown (if the
//! last reading is old) and then its items are priced one by one, dearest
//! first, each kept half a day. After each it waits half a minute for every
//! request that one took (a fixed half minute an item, however many it took,
//! used up the limits of a user with 19 items), longer once the site has
//! blocked the app, and it sends nothing the user's own price checks may
//! need the room for. The one thing read with the tab not on screen is what
//! the game's log calls for: when it says something sold
//! (`pricer_core::sale_signs`), the shop is read once more, a background
//! look like the others', to see which item that was. As with the Market's gems
//! (`gem_scan`), every step is started by the app's own tick, so a tab
//! left simply stops and one shown again carries on.
//!
//! The pricing can be switched off (`shop_auto_price`): for someone whose
//! limits are tight, or who only wants to see what sold. The shop is still
//! read, as that is one search now and then, and an item pressed for priced.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, RichText, Ui};
use pricer_core::item::Rarity;
use pricer_core::price::{Money, age_text};
use pricer_core::sales::{self, Known, Reported};
use pricer_core::shop::{self, Gone, Item, Judged, Reading, Shop, Shops, Sign, Verdict, Worth};
use pricer_core::trade::{FetchResult, FetchedItem};
use pricer_net::NetError;
use pricer_net::pricer::{SalesQuote, ShopQuote};
use serde_json::{Value, json};

use super::market::MarketUse;
use super::panel::{BAD, Failure, MUTED, PRICE, RISING};
use super::shop_sales::{self, Sales};
use super::textures::Icons;
use crate::phone::Press;

/// The pause for each request an item took, before the next is priced: the
/// pace the gem scan settled on after faster ones drew penalties.
const PAUSE: Duration = pricer_core::kalguuran::PAUSE;
/// How many times slower the pace gets, twice as slow each time the site
/// blocks the app: its unpublished limits aren't the same for everyone.
const SLOWEST: u32 = 8;
/// An item whose check failed is left this long, so that one the site
/// refuses neither holds up the others nor is asked for every minute.
const FAILED_WAIT: Duration = Duration::from_secs(3600);
/// After a failure that isn't one item's (the site is down).
const DOWN_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long a reading the phone asked for goes on with the tab not on screen:
/// time to price some forty items, and an end if something is stuck.
const UNSEEN: Duration = Duration::from_secs(60 * 60);
/// The phone gets no new reading this soon after the last: nothing would
/// have changed, and it is one press away from being pressed again and again.
const JUST_READ: u64 = 60;

/// After the log says something sold, the shop is read this much later: a
/// buyer often takes several things, and the site may need a moment.
const LOOK_AFTER: Duration = Duration::from_secs(60);
/// How long a sign is of use: a day, as the item it is of may be missed only
/// when the shop is next read.
const HEARD_FOR: Duration = Duration::from_secs(24 * 3600);
/// The site still had everything: one more look, after this. No third, as
/// the sign may have been of something else; the next reading catches it.
const LOOK_AGAIN: Duration = Duration::from_secs(10 * 60);

/// A request for the app to send.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// The shop of this account.
    Read(String),
    /// What this account sold lately, by the site's history.
    Sales(String),
    /// One item's price: one for sale, or one sold ([`sales::sold_id`]).
    Price(Box<FetchResult>),
}

pub struct ShopTab {
    /// Whose shop: typed, or the account signed in. `None`: neither.
    account: Option<String>,
    /// The name box, and whether it is shown to change a known name.
    typed: String,
    changing: bool,
    /// The `league` setting the shop was last read with: another one is
    /// another shop.
    league: Option<String>,
    shops: Shops,
    /// The account and league shown.
    shown: Option<(String, String)>,
    /// A reading under way, for this account and league setting.
    reading: Option<(String, String)>,
    /// When the last reading was asked for, this run.
    read_at: Option<Instant>,
    failed: Option<Failure>,
    /// The item being priced.
    pricing: Option<String>,
    /// Items the user wants priced now, out of turn.
    wanted: Vec<String>,
    not_before: Option<Instant>,
    /// Whether the item being priced was pressed for.
    pressed: bool,
    /// The requests the last item took ([`Self::spent`]).
    cost: Option<u64>,
    /// How many times slower than [`PAUSE`] it goes ([`SLOWEST`]).
    slower: u32,
    /// Nothing failed: the limits have no room besides the user's own price
    /// checks just now.
    making_way: bool,
    /// Items whose check failed: left until then, and why.
    skip: HashMap<String, (Instant, String)>,
    /// When the phone page last asked for a reading, until all is priced:
    /// the shop is then read and priced with the tab not on screen.
    unseen: Option<Instant>,
    /// Items the user said sold, with their asking prices, since
    /// [`Self::take_sold`]: the Flips tab may have bought one.
    sold: Vec<(FetchedItem, Money)>,
    /// Items that hadn't sold after all, since [`Self::take_unsold`].
    unsold: Vec<FetchedItem>,
    /// The player's real sales, read from the site's history.
    pub sales: Sales,
    /// What the log's follower found.
    pub signs: crate::sale_signs::Found,
    /// Signs that may yet be of an item the next reading misses.
    heard: Vec<Sign>,
    /// When to read the shop for them, and whether that is the second look.
    look_at: Option<(Instant, bool)>,
    /// The reading under way is such a look, and whether the second.
    looking: Option<bool>,
    pub pause: Duration,
    /// Whether items are priced by themselves (`shop_auto_price`, from the
    /// app each frame), or only the one pressed for.
    pub auto: bool,
    /// Whether requests may be sent: not from a harness or preview run on
    /// the real site (it would spend the user's quota).
    may_ask: bool,
    file: PathBuf,
    /// Whether what is learnt is written (not on a trial run over the
    /// user's own files).
    keep: bool,
}

impl ShopTab {
    pub fn new(cache_dir: &Path, scripted: bool, keep: bool) -> Self {
        let file = cache_dir.join(shop::FILE);
        let stand_in = crate::check::trade_is_a_stand_in();
        let shops = match std::fs::read_to_string(&file) {
            Ok(text) => Shops::from_json(&text).unwrap_or_else(|e| {
                // The user's own answers are in it: set aside, not lost.
                tracing::warn!(
                    error = e,
                    "the shop's file can't be read; kept as shop.json.bad"
                );
                if keep {
                    let _ = std::fs::rename(&file, file.with_extension("json.bad"));
                }
                Shops::default()
            }),
            Err(_) => Shops::default(),
        };
        Self {
            account: None,
            typed: String::new(),
            changing: false,
            league: None,
            shops,
            shown: None,
            reading: None,
            read_at: None,
            failed: None,
            pricing: None,
            wanted: Vec::new(),
            not_before: None,
            pressed: false,
            cost: None,
            slower: 1,
            making_way: false,
            skip: HashMap::new(),
            unseen: None,
            sold: Vec::new(),
            unsold: Vec::new(),
            sales: Sales::default(),
            signs: crate::sale_signs::Found::default(),
            heard: Vec::new(),
            look_at: None,
            looking: None,
            pause: if stand_in { Duration::ZERO } else { PAUSE },
            auto: true,
            may_ask: !scripted || stand_in,
            file,
            keep,
        }
    }

    /// Every shop kept, for the season story.
    pub fn shops(&self) -> &Shops {
        &self.shops
    }

    /// Whose shop and which league, from the app, each frame it is on screen.
    pub fn configure(&mut self, account: Option<String>, league: &str) {
        if self.account != account || self.league.as_deref() != Some(league) {
            // Another shop: shown as last read, then read.
            let last = account.as_deref().and_then(|a| self.shops.latest(a));
            self.shown = last
                .filter(|s| league.is_empty() || s.league == league)
                .map(|s| (s.account.clone(), s.league.clone()));
            self.account = account;
            self.league = Some(league.to_owned());
            self.read_at = None;
            self.failed = None;
            self.not_before = None;
            self.wanted.clear();
            self.sales.another_shop();
        }
    }

    fn shop(&self) -> Option<&Shop> {
        let (account, league) = self.shown.as_ref()?;
        self.shops
            .shops
            .iter()
            .find(|s| s.account == *account && s.league == *league)
    }

    fn shop_mut(&mut self) -> Option<&mut Shop> {
        let (account, league) = self.shown.as_ref()?;
        self.shops
            .shops
            .iter_mut()
            .find(|s| s.account == *account && s.league == *league)
    }

    /// Whether the shop is due to be read: asked for (`read_at` cleared
    /// and nothing kept that is fresh), or the last reading is old.
    fn read_due(&self, now: SystemTime) -> bool {
        if let Some(at) = self.read_at {
            return at.elapsed() >= shop::READ_AGAIN;
        }
        // Not asked this run: what was kept may still be fresh.
        let since_epoch = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.shop()
            .is_none_or(|s| since_epoch.saturating_sub(s.read) >= shop::READ_AGAIN.as_secs())
    }

    /// The request to send now, if any (marked as asked for). Called only
    /// while the tab is on screen.
    pub fn next_ask(&mut self, now: SystemTime) -> Option<Ask> {
        if !self.may_ask || self.reading.is_some() || self.pricing.is_some() || self.sales.asked {
            return None;
        }
        let account = self.account.clone()?;
        // What the user pressed for goes ahead of the pause, as a price
        // check does; the limiter refuses it if it must.
        let pressed = !self.wanted.is_empty();
        let waiting = self.not_before.is_some_and(|at| Instant::now() < at);
        if !pressed && waiting {
            return None;
        }
        // The press is for an item's price: it brings no reading forward.
        if !waiting && self.read_due(now) {
            self.reading = Some((account.clone(), self.league.clone().unwrap_or_default()));
            self.read_at = Some(Instant::now());
            return Some(Ask::Read(account));
        }
        // Then what sold: it may answer what the reading asked about.
        if !waiting && self.sales_due(now) {
            self.sales.ask();
            return Some(Ask::Sales(account));
        }
        let at = Instant::now();
        self.skip.retain(|_, (until, _)| *until > at);
        while let Some(id) = self.wanted.pop() {
            let found = self
                .shop()
                .and_then(|s| s.items.iter().find(|i| i.listing.id == id))
                .map(|i| i.listing.clone());
            if let Some(listing) = found {
                self.pressed = true;
                self.pricing = Some(id);
                return Some(Ask::Price(Box::new(listing)));
            }
        }
        let next = self.next_by_itself(now).map(|i| i.listing.clone());
        // What is for sale first: its price can still be changed. (What the
        // phone asked for is the shop: it isn't kept going for these.)
        let sold = || self.next_sold(now).filter(|_| self.unseen.is_none());
        let Some(listing) = next.or_else(sold) else {
            // All priced: what the phone asked for is done.
            self.unseen = None;
            return None;
        };
        self.pressed = false;
        self.pricing = Some(listing.id.clone());
        Some(Ask::Price(Box::new(listing)))
    }

    /// The item to price without a press: none with that switched off.
    fn next_by_itself(&self, now: SystemTime) -> Option<&Item> {
        let shop = self.shop().filter(|_| self.auto)?;
        shop.next(now, |id| self.skip.contains_key(id))
    }

    /// The item sold to price without a press.
    fn next_sold(&self, now: SystemTime) -> Option<FetchResult> {
        let shop = self.shop().filter(|_| self.auto && self.sales.on)?;
        shop.next_sold(now, |id| self.skip.contains_key(id))
    }

    /// Whether the sales history is due to be read. Once the shop was: its
    /// items are what the sales are matched with.
    fn sales_due(&self, now: SystemTime) -> bool {
        let sooner = self.waits(sales::READ_SOONER);
        self.shop().is_some_and(|s| self.sales.due(s, sooner, now))
    }

    /// The sales history read, or why not. `known`: what the app had said of
    /// items elsewhere.
    pub fn sales_read(
        &mut self,
        account: &str,
        league: &str,
        result: Result<SalesQuote, NetError>,
        known: &[Known],
        now: SystemTime,
    ) {
        let current =
            self.account.as_deref() == Some(account) && self.league.as_deref() == Some(league);
        // Turned off, or another shop shown meanwhile: the answer is still of
        // the login, not of that shop.
        if !current || !self.sales.on {
            self.sales.came();
            return;
        }
        match result {
            Ok(quote) => {
                self.sales.came();
                let shop = self.shops.of(account, &quote.league);
                let new = shop.take_history(quote.sales, known, now);
                self.sales.new.extend(new);
                self.save();
            }
            Err(e) => {
                tracing::warn!(error = %e, "the sales history couldn't be read");
                self.sales.refused(&e);
            }
        }
    }

    /// The sales the site told of since the last call, for the flips.
    pub fn take_site_sold(&mut self) -> Vec<Reported> {
        std::mem::take(&mut self.sales.new)
    }

    /// Whether the item [`Self::next_ask`] just named was pressed for.
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// Takes what the log's follower found. How long until the shop is to be
    /// read for it ([`Self::look`]); `None`: nothing to look for. Called
    /// every frame, whatever is on screen.
    pub fn follow_signs(&mut self, now: SystemTime) -> Option<Duration> {
        let new = self.signs.take();
        if !new.is_empty() {
            // Whose shop isn't known before the tab was shown this run: the
            // one read last, if any ever was.
            let read = match self.shop() {
                Some(s) => Some(s.read),
                None => self.shops.shops.iter().map(|s| s.read).max(),
            };
            // Older ones are of sales a reading has shown already.
            if new.iter().any(|s| read.is_some_and(|read| s.at >= read)) {
                self.look_at = Some((Instant::now() + self.waits(LOOK_AFTER), false));
            }
            self.heard.extend(new);
            // The matching wants the last hours' at most.
            let old = unix(now).saturating_sub(HEARD_FOR.as_secs());
            self.heard.retain(|s| s.at >= old);
        }
        if !self.may_ask {
            self.look_at = None;
        }
        let (at, _) =
            (self.look_at).filter(|_| self.reading.is_none() && self.pricing.is_none())?;
        // A wait the site asked for comes first.
        let at = self.not_before.map_or(at, |b| b.max(at));
        Some(at.saturating_duration_since(Instant::now()))
    }

    /// The account to read the shop of now (marked as asked for), as
    /// [`Self::follow_signs`] said it is time. `None` for a shop never read:
    /// there is nothing to compare with, and its owner may not want it read.
    pub fn look(&mut self) -> Option<String> {
        // Taken: a sign that comes during this reading starts a look anew.
        let (_, again) = self.look_at.take()?;
        let account = self.account.clone().filter(|_| self.shop().is_some())?;
        self.looking = Some(again);
        self.reading = Some((account.clone(), self.league.clone().unwrap_or_default()));
        Some(account)
    }

    /// `wait`, or none at all on a stand-in.
    fn waits(&self, wait: Duration) -> Duration {
        if self.pause.is_zero() {
            self.pause
        } else {
            wait
        }
    }

    /// After a reading: what the log says sold is kept as sold.
    fn use_signs(&mut self, looked: Option<bool>) {
        let heard = std::mem::take(&mut self.heard);
        let Some(shop) = self.shop_mut() else {
            self.heard = heard;
            return;
        };
        // Up again under its own listing: it hadn't sold.
        let up: Vec<String> = (shop.sales.iter())
            .filter_map(|s| Some(&s.noticed.as_ref()?.listing.id))
            .filter(|id| shop.items.iter().any(|i| i.listing.id == **id))
            .cloned()
            .collect();
        let back: Vec<Item> = up.iter().filter_map(|id| shop.unsell(id)).collect();
        // (An older hint still unanswered is no answer to a new sign.)
        let hinted = |shop: &Shop| shop.gone.iter().filter(|g| g.hinted).count();
        let before = hinted(shop);
        let sold = shop.take_signs(&heard);
        let found = !sold.is_empty() || hinted(shop) > before;
        self.heard = heard;
        self.unsold.extend(back.into_iter().map(|i| i.listing.item));
        self.sold.extend(
            sold.into_iter()
                .filter_map(|i| Some((i.listing.item.clone(), Money::of(&i.listing)?))),
        );
        if found {
            self.look_at = None;
        } else if looked == Some(false) && self.look_at.is_none() {
            self.look_at = Some((Instant::now() + self.waits(LOOK_AGAIN), true));
        }
    }

    /// The user says an item the log gave away hadn't sold.
    fn unsell(&mut self, id: &str) {
        if let Some(item) = self.shop_mut().and_then(|s| s.unsell(id)) {
            self.unsold.push(item.listing.item);
            self.save();
        }
    }

    /// The items that hadn't sold after all, since the last call.
    pub fn take_unsold(&mut self) -> Vec<FetchedItem> {
        std::mem::take(&mut self.unsold)
    }

    /// How many requests the item about to be [`Self::priced`] took.
    pub fn spent(&mut self, requests: u64) {
        self.cost = Some(requests);
    }

    /// The pause after what was just sent.
    fn rest(&mut self) -> Duration {
        // (None said: one. None sent, priced from memory or poe.ninja: the
        // next can go.)
        let requests = u32::try_from(self.cost.take().unwrap_or(1)).unwrap_or(u32::MAX);
        self.pause
            .saturating_mul(requests)
            .saturating_mul(self.slower)
    }

    /// Whether the phone page's reading is still going on.
    pub fn wanted_unseen(&self) -> bool {
        self.unseen.is_some_and(|at| at.elapsed() < UNSEEN)
    }

    /// A press on the phone page: done, or why not in words for the phone.
    pub fn press(&mut self, press: &Press) -> Result<(), String> {
        match press {
            Press::ReadShop => {
                if self.account.is_none() {
                    return Err("The app doesn't know whose shop to read yet. On your PC, \
                                open the Market's My shop tab once."
                        .into());
                }
                if !self.may_ask {
                    return Err("Not in a scripted run.".into());
                }
                // Not cut short from afar: the site's limits are the same.
                if let Some(f) = &self.failed
                    && self.not_before.is_some_and(|at| Instant::now() < at)
                {
                    return Err(f.text());
                }
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                if self
                    .shop()
                    .is_some_and(|s| now.saturating_sub(s.read) < JUST_READ)
                {
                    return Err("It was read just now. Try again in a minute.".into());
                }
                if self.reading.is_none() {
                    self.read_now();
                }
                self.unseen = Some(Instant::now());
                Ok(())
            }
            Press::Sold { id, sold } => {
                // Answered on the PC meanwhile, or another account's.
                if !self.answer(id, *sold) {
                    return Err("That item isn't asked about any more.".into());
                }
                Ok(())
            }
        }
    }

    /// The user's answer about an item that left the shop. Whether it was
    /// still asked about.
    fn answer(&mut self, id: &str, sold: bool) -> bool {
        let Some(shop) = self.shop_mut() else {
            return false;
        };
        let Some(gone) = shop.gone.iter().find(|g| g.item.listing.id == id) else {
            return false;
        };
        let listing = &gone.item.listing;
        // An instant buyout sells for just what it asks.
        let price = Money::of(listing);
        let told = price.filter(|_| sold).map(|p| (listing.item.clone(), p));
        shop.answer(id, sold);
        self.sold.extend(told);
        self.save();
        true
    }

    /// What the user said sold since the last call.
    pub fn take_sold(&mut self) -> Vec<(FetchedItem, Money)> {
        std::mem::take(&mut self.sold)
    }

    /// The items asked about, in the order [`Self::sold_elsewhere`] counts.
    pub fn gone(&self) -> impl Iterator<Item = &FetchedItem> {
        let gone = self.shop().into_iter().flat_map(|s| &s.gone);
        gone.map(|g| &g.item.listing.item)
    }

    /// The `at`th item asked about sold: the user said so in the Flips tab.
    pub fn sold_elsewhere(&mut self, at: usize) {
        let gone = self.shop().and_then(|s| s.gone.get(at));
        if let Some(id) = gone.map(|g| g.item.listing.id.clone()) {
            self.answer(&id, true);
        }
    }

    /// What the shop asks, or asked, for `item`.
    pub fn asks(&self, item: &FetchedItem) -> Option<Money> {
        let shop = self.shop()?;
        let left = shop.gone.iter().map(|g| &g.item);
        let own = shop
            .items
            .iter()
            .chain(left)
            .find(|i| shop::same_thing(&i.listing.item, item))?;
        Money::of(&own.listing)
    }

    /// A pressed button is one reading now, unless a wait is on.
    fn read_now(&mut self) {
        self.due_now();
        if self.failed.is_none() {
            self.not_before = None;
        }
    }

    /// The shop is due to be read, once no wait is on.
    fn due_now(&mut self) {
        self.read_at = Instant::now().checked_sub(shop::READ_AGAIN);
        if self.read_at.is_none()
            && let Some(shop) = self.shop_mut()
        {
            // A PC up for less than that long has no such instant.
            shop.read = 0;
        }
    }

    /// When to look again (an idle overlay doesn't redraw by itself).
    pub fn wake(&self) -> Option<Duration> {
        if !self.may_ask {
            return None;
        }
        if self.account.is_none() {
            // The user may be signing in just now.
            return Some(Duration::from_secs(5));
        }
        // The ages and a countdown shown move on meanwhile.
        let most = if self.failed.as_ref().is_some_and(Failure::counting) {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(30)
        };
        let left = self
            .not_before
            .map(|at| at.saturating_duration_since(Instant::now()))
            .filter(|d| !d.is_zero());
        Some(left.unwrap_or(most).min(most))
    }

    /// The shop read, or why not.
    pub fn read(
        &mut self,
        account: &str,
        league: &str,
        result: Result<ShopQuote, NetError>,
        now: SystemTime,
    ) {
        // Of an account or league changed since: the right one is asked
        // for next.
        let current =
            self.account.as_deref() == Some(account) && self.league.as_deref() == Some(league);
        self.reading = None;
        let looked = self.looking.take();
        if !current {
            return;
        }
        match result {
            // Not a background look's turn yet: nothing was sent, and nothing
            // is wrong.
            Err(NetError::RateLimited { retry_in }) if looked.is_some() => {
                let again = looked == Some(true);
                self.look_at = Some((Instant::now() + retry_in, again));
            }
            Ok(quote) => {
                if quote.others > 0 {
                    tracing::warn!(
                        others = quote.others,
                        "the shop search showed other sellers"
                    );
                }
                self.failed = quote.stopped.map(Failure::new);
                self.shown = Some((account.to_owned(), quote.league.clone()));
                let shop = self.shops.of(account, &quote.league);
                // Found under another spelling of the name: that one is it.
                shop.account = account.to_owned();
                shop.update(
                    Reading {
                        listings: quote.listings,
                        missing: quote.missing,
                        divine: quote.divine,
                    },
                    now,
                );
                self.read_at = Some(Instant::now());
                self.use_signs(looked);
                if self
                    .shop()
                    .is_some_and(|s| s.gone.iter().any(|g| g.missed == unix(now)))
                {
                    self.sales.item_left();
                }
                self.not_before = Some(Instant::now() + self.pause * self.slower);
                self.save();
            }
            Err(e) => {
                self.refused(&e);
                // Due again once that wait is over, not a quarter of an
                // hour after a reading that never came.
                self.due_now();
            }
        }
    }

    /// An item priced, or why not.
    pub fn priced(
        &mut self,
        id: &str,
        result: Result<(Option<Worth>, Option<String>), NetError>,
        now: SystemTime,
    ) {
        if self.pricing.as_deref() == Some(id) {
            self.pricing = None;
        }
        self.making_way = false;
        match result {
            // Its turn comes again: nothing is wrong.
            // (Refused halfway, what it did send is rested after as well.)
            Err(NetError::RateLimited { retry_in }) if !self.pressed => {
                self.failed = None;
                self.making_way = true;
                self.not_before = Some(Instant::now() + retry_in + self.rest());
            }
            Ok((worth, url)) => {
                self.failed = None;
                // By its id, so a shop changed to meanwhile ignores it.
                if let Some(s) = self.shop_mut() {
                    if sales::sold_id(id).is_some() {
                        s.sold_priced(id, worth.as_ref(), now);
                    } else {
                        s.priced(id, worth, url, now);
                    }
                }
                self.not_before = Some(Instant::now() + self.rest());
                self.save();
            }
            Err(e) => {
                let waits = matches!(
                    e,
                    NetError::RateLimited { .. }
                        | NetError::Penalized { .. }
                        | NetError::FailedRecently { .. }
                );
                if !waits {
                    let until = Instant::now() + FAILED_WAIT;
                    self.skip.insert(id.to_owned(), (until, e.to_string()));
                }
                if crate::shop::about_the_item(&e) {
                    // The others are still worth asking about, at the same
                    // pace: its row says why it has no price.
                    tracing::warn!(error = %e, item = self.title_of(id), "an item in the shop couldn't be priced");
                    self.failed = None;
                    self.not_before = Some(Instant::now() + self.rest());
                    // One that is sold isn't asked about every hour for a
                    // week. (Does nothing for one still for sale.)
                    if let Some(s) = self.shop_mut() {
                        s.sold_priced(id, None, now);
                    }
                } else {
                    self.refused(&e);
                }
            }
        }
    }

    fn title_of(&self, id: &str) -> Option<String> {
        let item = self.shop()?.items.iter().find(|i| i.listing.id == id)?;
        Some(item.title())
    }

    /// A request failed: nothing more is sent until the wait it names is
    /// over (rule 4: never retried in a loop).
    fn refused(&mut self, e: &NetError) {
        if matches!(e, NetError::Penalized { .. }) {
            self.slower = (self.slower * 2).min(SLOWEST);
        }
        self.cost = None;
        let wait = match e {
            NetError::RateLimited { retry_in }
            | NetError::Penalized { retry_in, .. }
            | NetError::FailedRecently { retry_in, .. } => *retry_in + self.pause,
            _ => DOWN_WAIT,
        };
        self.not_before = Some(Instant::now() + wait);
        self.failed = Some(Failure::of(e));
    }

    fn save(&self) {
        if !self.keep {
            return;
        }
        let written = serde_json::to_vec(&self.shops)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::config_file::write_atomically(&self.file, &bytes));
        if let Err(e) = written {
            tracing::warn!(error = format!("{e:#}"), "the shop couldn't be kept");
        }
    }

    /// Whether nothing is under way or about to be (a harness's "ready").
    pub fn settled(&self) -> bool {
        let now = SystemTime::now();
        let waiting = self.not_before.is_some_and(|at| Instant::now() < at);
        self.reading.is_none()
            && self.pricing.is_none()
            && !self.sales.asked
            && (self.account.is_none()
                || !self.may_ask
                || waiting
                || !(!self.wanted.is_empty()
                    || self.read_due(now)
                    || self.sales_due(now)
                    || self.next_by_itself(now).is_some()
                    || self.next_sold(now).is_some()))
    }

    /// The window's state, for the harness.
    pub fn state(&self) -> Value {
        let now = SystemTime::now();
        let shop = self.shop();
        json!({
            "account": self.account,
            "auto": self.auto,
            "league": shop.map(|s| &s.league),
            "failed": self.failed.as_ref().map(Failure::text),
            "missing": shop.map(|s| s.missing),
            "items": shop.map(|s| s.judged(now).iter().map(|(i, j)| json!({
                "id": i.listing.id,
                "title": i.title(),
                "ask": i.ask,
                "worth": i.worth.clone().flatten(),
                "verdict": j.verdict,
                "suggest": j.suggest,
                "failed": self.skip.get(&i.listing.id).map(|(_, why)| why),
            })).collect::<Vec<_>>()),
            "gone": shop.map(|s| s.gone.iter().map(|g| g.item.title()).collect::<Vec<_>>()),
            "hinted": shop.map(|s| s.gone.iter().filter(|g| g.hinted).count()),
            "noticed": shop.map(|s| s.noticed(now).map(|(i, _)| i.title()).collect::<Vec<_>>()),
            "sales": shop.map(|s| &s.sales),
            "history": self.sales.state(shop),
        })
    }
}

fn unix(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What a row's buttons were pressed for.
enum Used {
    PriceAgain(String),
    Open(String),
    Answer(String, bool),
    Unsell(String),
}

/// The tab's contents; the list is at most `height` tall.
pub fn contents(ui: &mut Ui, s: &mut ShopTab, icons: &mut Icons, height: f32) -> Option<MarketUse> {
    if s.account.is_none() || s.changing {
        return name_box(ui, s);
    }
    let now = SystemTime::now();
    let switched = head(ui, s, icons, now);
    if let Some(f) = &s.failed {
        ui.colored_label(BAD, f.text());
    }
    let Some(shop) = s.shop() else {
        if s.failed.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking up what you have for sale...");
            });
        }
        return switched;
    };
    if shop.missing > 0 {
        ui.label(
            RichText::new(format!(
                "{} more couldn't be read, so nothing is counted as sold this time.",
                shop.missing
            ))
            .color(MUTED),
        );
    }
    let mut used = None;
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if !shop.gone.is_empty() {
                super::look::separator(ui);
                ui.label(
                    RichText::new("Did these sell?")
                        .strong()
                        .size(16.0)
                        .color(PRICE),
                )
                .on_hover_text(
                    "They left your shop. What you really sold for makes the suggestions here \
                         better",
                );
                for g in shop.gone.iter().rev() {
                    gone(ui, shop, g, icons, &mut used);
                }
            }
            let mut noticed = shop.noticed(now).peekable();
            if noticed.peek().is_some() {
                super::look::separator(ui);
                ui.label(
                    RichText::new("Sold today")
                        .strong()
                        .size(16.0)
                        .color(RISING),
                )
                .on_hover_text(
                    "The game's log shows Ange announcing a sale and the buyer leaving, and then \
                     the item was gone",
                );
                for (item, at) in noticed {
                    sold_row(
                        ui,
                        shop,
                        item,
                        unix(now).saturating_sub(at),
                        icons,
                        &mut used,
                    );
                }
            }
            shop_sales::contents(ui, shop, icons, unix(now));
            if shop.items.is_empty() {
                super::look::separator(ui);
                ui.label("Nothing for sale on instant buyout.");
                ui.label(
                    RichText::new("An item just listed can take a few minutes to show.")
                        .color(MUTED),
                );
            }
            let mut heading = None;
            for (item, judged) in shop.judged(now) {
                if heading != Some(judged.verdict) {
                    heading = Some(judged.verdict);
                    super::look::separator(ui);
                    let text = RichText::new(judged.verdict.label()).strong().size(16.0);
                    ui.label(text.color(colour(judged.verdict)));
                }
                let working = s.pricing.as_deref() == Some(&item.listing.id);
                let why = s.skip.get(&item.listing.id).map(|(_, why)| why.as_str());
                row(
                    ui, shop, item, judged, working, why, s.auto, icons, now, &mut used,
                );
            }
            if let Some((share, sales)) = shop.lean() {
                super::look::separator(ui);
                ui.label(RichText::new(lean_text(share, sales)).small().color(MUTED));
            }
        });
    match used {
        Some(Used::PriceAgain(id)) => {
            s.skip.remove(&id);
            s.wanted.push(id);
        }
        Some(Used::Open(url)) => return Some(MarketUse::Open(url)),
        Some(Used::Answer(id, sold)) => {
            s.answer(&id, sold);
        }
        Some(Used::Unsell(id)) => s.unsell(&id),
        None => {}
    }
    switched
}

/// Whose shop it is, when the app doesn't know (or is told another).
fn name_box(ui: &mut Ui, s: &mut ShopTab) -> Option<MarketUse> {
    let mut used = None;
    ui.label("Whose shop? Type your account name, with its number:");
    let mut enter = false;
    ui.horizontal(|ui| {
        let edit = ui.add(
            egui::TextEdit::singleline(&mut s.typed)
                .hint_text("Name#1234")
                .desired_width(180.0),
        );
        enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // The number is part of the name: without it the site finds nobody,
        // which would look like an empty shop.
        let whole = whole_name(&s.typed);
        if ui
            .add_enabled(whole, egui::Button::new("Show it"))
            .clicked()
            || (enter && whole)
        {
            used = Some(MarketUse::ShopAccount(s.typed.trim().to_owned()));
            s.changing = false;
        }
        if s.changing && ui.button("Cancel").clicked() {
            s.changing = false;
        }
    });
    ui.horizontal_wrapped(|ui| {
        if s.changing {
            if ui.button("Use the account signed in").clicked() {
                used = Some(MarketUse::ShopAccount(String::new()));
                s.changing = false;
            }
        } else {
            ui.label(
                RichText::new("Or sign in to GGG in Settings, and it is found by itself.")
                    .color(MUTED),
            );
            if ui
                .small_button("Open Settings")
                .on_hover_text(crate::pob::SIGN_IN_PAGE)
                .clicked()
            {
                used = Some(MarketUse::Settings);
            }
        }
    });
    used
}

/// `Name#1234`.
fn whole_name(name: &str) -> bool {
    name.trim().rsplit_once('#').is_some_and(|(n, number)| {
        !n.trim().is_empty() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
    })
}

/// The first lines: whose shop, how much is in it, when it was read, and
/// whether it is priced by itself (a change of that is returned).
fn head(ui: &mut Ui, s: &mut ShopTab, icons: &mut Icons, now: SystemTime) -> Option<MarketUse> {
    let account = s.account.clone().unwrap_or_default();
    let mut read_again = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&account).strong());
        if ui
            .small_button("Change")
            .on_hover_text("Show another account's shop")
            .clicked()
        {
            s.typed.clone_from(&account);
            s.changing = true;
        }
        if s.reading.is_some() {
            ui.spinner();
            ui.label(RichText::new("reading...").color(MUTED));
        } else if let Some(shop) = s.shop() {
            let ago = now
                .duration_since(SystemTime::UNIX_EPOCH + Duration::from_secs(shop.read))
                .unwrap_or_default();
            let ago = match age_text(ago) {
                t if t == "now" => "just now".to_owned(),
                t => format!("{t} ago"),
            };
            ui.label(RichText::new(format!("read {ago}")).color(MUTED));
            read_again = ui
                .small_button("Read again")
                .on_hover_text("Look at the trade site for what you have for sale now")
                .clicked();
        }
    });
    if let Some(shop) = s.shop().filter(|s| !s.items.is_empty()) {
        let all: f64 = shop.items.iter().filter_map(|i| i.ask).sum();
        let left = shop.items.iter().filter(|i| i.worth.is_none()).count();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} for sale, priced at", shop.items.len()));
            super::panel::money(ui, icons, &shop.shown(all), PRICE, None);
            ui.label("in total.");
            if left > 0 && !s.auto {
                ui.label(RichText::new(format!("{left} not priced yet.")).color(MUTED));
            } else if left > 0 {
                let mut text = format!("{left} still to price, about one a minute.");
                if s.making_way {
                    text = format!("{left} still to price, once your own price checks leave room.");
                }
                ui.label(RichText::new(text).color(MUTED)).on_hover_text(
                    "While this tab is open, most expensive first. The trade site allows only so many \
                     searches, and your own price checks go first",
                );
            }
        });
    }
    let mut auto = s.auto;
    let switched = ui
        .checkbox(&mut auto, "Price them by itself")
        .on_hover_text(
            "While this tab is open. Off, the app looks no prices up here until you press \
             \"Price it\" on an item; it still shows what is for sale and asks about what left",
        )
        .changed();
    let sales = shop_sales::switch(ui, &mut s.sales);
    if read_again {
        s.read_now();
    }
    if switched {
        return Some(MarketUse::ShopAutoPrice(auto));
    }
    sales.map(MarketUse::ShopSales)
}

fn colour(v: Verdict) -> egui::Color32 {
    match v {
        Verdict::TooCheap | Verdict::TooDear => BAD,
        Verdict::Sitting => PRICE,
        Verdict::Fine => RISING,
        Verdict::Worthless | Verdict::Unknown | Verdict::Waiting => MUTED,
    }
}

/// How sales move the suggestions, in words.
fn lean_text(share: f64, sales: usize) -> String {
    let off = ((share - 1.0) * 100.0).round();
    if off == 0.0 {
        return format!("Your last {sales} sales were about what the app expected.");
    }
    let side = if off < 0.0 { "under" } else { "over" };
    format!(
        "Your last {sales} sales were about {:.0}% {side} what the app expected, so these \
         suggestions are adjusted to match.",
        off.abs()
    )
}

/// The item's picture and name (its mods in a hover).
pub(super) fn named(ui: &mut Ui, listed: &FetchedItem) {
    let side = 28.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let rarity = listed
        .rarity
        .as_deref()
        .or(listed.frame_type_id.as_deref())
        .unwrap_or("Normal");
    let art = pricer_core::inventory::art(
        &listed.name,
        Some(&listed.base_type),
        Some(&rarity.to_uppercase()),
    );
    if let Some(t) = art.and_then(|a| super::gem_icons::art_texture(ui.ctx(), &a)) {
        let size = t.resolution_vec2();
        let fit = (rect.width() / size.x).min(rect.height() / size.y);
        let at = egui::Rect::from_center_size(rect.center(), size * fit);
        egui::Image::new(&t).paint_at(ui, at);
    }
    let details = listed.details();
    let name =
        RichText::new(&details.title).color(super::look::dress(&Rarity::from_text(rarity)).colour);
    let label = ui.label(name);
    if !details.mods.is_empty() {
        label.on_hover_ui(|ui| {
            for m in &details.mods {
                ui.label(&m.text);
            }
        });
    }
}

/// [`named`], and the asking price.
fn item_line(ui: &mut Ui, shop: &Shop, item: &Item, icons: &mut Icons) {
    named(ui, &item.listing.item);
    match (item.ask, &item.listing.listing.price) {
        // As the seller wrote it, not as it converts.
        (_, Some(p)) => {
            let asked = Money {
                amount: p.amount,
                currency: p.currency.clone(),
            };
            super::panel::money(ui, icons, &asked, PRICE, None);
        }
        (Some(ask), None) => {
            super::panel::money(ui, icons, &shop.shown(ask), PRICE, None);
        }
        (None, None) => {
            ui.label(RichText::new("no price").color(MUTED));
        }
    }
}

/// An item that left the shop, and the question.
fn gone(ui: &mut Ui, shop: &Shop, g: &Gone, icons: &mut Icons, used: &mut Option<Used>) {
    let id = &g.item.listing.id;
    ui.push_id(("gone", id), |ui| {
        ui.horizontal_wrapped(|ui| {
            item_line(ui, shop, &g.item, icons);
            if ui.button("Sold").clicked() {
                *used = Some(Used::Answer(id.clone(), true));
            }
            if ui
                .button("Not sold")
                .on_hover_text("You took it out, or used it")
                .clicked()
            {
                *used = Some(Used::Answer(id.clone(), false));
            }
            if g.hinted {
                ui.label(RichText::new("Ange announced a sale").small().color(MUTED))
                    .on_hover_text(
                        "The game's log says something sold while this was up, but not what",
                    );
            }
        });
    });
}

/// An item the game's log gave away as sold, `ago` seconds ago, and the way
/// to say it wasn't.
fn sold_row(
    ui: &mut Ui,
    shop: &Shop,
    item: &Item,
    ago: u64,
    icons: &mut Icons,
    used: &mut Option<Used>,
) {
    let id = &item.listing.id;
    ui.push_id(("sold", id), |ui| {
        ui.horizontal_wrapped(|ui| {
            item_line(ui, shop, item, icons);
            let when = match age_text(Duration::from_secs(ago)) {
                t if t == "now" => "just now".to_owned(),
                t => format!("{t} ago"),
            };
            ui.label(RichText::new(when).small().color(MUTED));
            if ui
                .small_button("It didn't sell")
                .on_hover_text("You took it out, or used it: forget this sale")
                .clicked()
            {
                *used = Some(Used::Unsell(id.clone()));
            }
        });
    });
}

/// An item for sale: what it asks, for how long, what it is worth and what
/// to ask instead.
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut Ui,
    shop: &Shop,
    item: &Item,
    judged: Judged,
    working: bool,
    failed: Option<&str>,
    auto: bool,
    icons: &mut Icons,
    now: SystemTime,
    used: &mut Option<Used>,
) {
    let id = &item.listing.id;
    let secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    ui.push_id(id, |ui| {
        ui.horizontal_wrapped(|ui| item_line(ui, shop, item, icons));
        ui.indent("more", |ui| {
            if let Some(suggest) = judged.suggest {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("List it for").strong());
                    super::panel::money(ui, icons, &shop.shown(suggest), RISING, None);
                    ui.label(RichText::new("instead").strong());
                })
                .response
                .on_hover_text("Change the price in the game, in your shop tab. The app can't change it for you");
            }
            ui.horizontal_wrapped(|ui| {
                let mut facts = vec![match age_text(item.up_for(secs)) {
                    t if t == "now" => "just listed".to_owned(),
                    t => format!("listed {t} ago"),
                }];
                if let Some(tab) = &item.listing.listing.stash
                    && !tab.name.trim().is_empty()
                {
                    facts.push(format!("in \"{}\"", tab.name.trim()));
                }
                match &item.worth {
                    None => {}
                    Some(None) => facts.push("nothing similar for sale to compare with".to_owned()),
                    Some(Some(w)) => facts.push(worth_text(shop, w)),
                }
                // Priced by itself it is never over half a day old.
                if !auto && item.worth.is_some() {
                    let age = Duration::from_secs(secs.saturating_sub(item.priced));
                    facts.push(match age_text(age) {
                        t if t == "now" => "priced just now".to_owned(),
                        t => format!("priced {t} ago"),
                    });
                }
                ui.label(RichText::new(facts.join(" · ")).small().color(MUTED));
                if let Some(why) = failed {
                    ui.label(
                        RichText::new(format!("couldn't be priced: {why}"))
                            .small()
                            .color(BAD),
                    );
                }
                if working {
                    ui.spinner();
                } else if ui
                    .small_button(if item.worth.is_none() {
                        "Price it"
                    } else {
                        "Price again"
                    })
                    .on_hover_text("Search the trade site for this item now")
                    .clicked()
                {
                    *used = Some(Used::PriceAgain(id.clone()));
                }
                if let Some(url) = &item.url
                    && ui
                        .small_button("Compare")
                        .on_hover_text("Open the search it was priced by on the trade site")
                        .clicked()
                {
                    *used = Some(Used::Open(url.clone()));
                }
            });
        });
        ui.add_space(4.0);
    });
}

/// "sells at 40 to 50 ex (7 sellers)".
fn worth_text(shop: &Shop, w: &Worth) -> String {
    let (fast, fair) = (shop.shown(w.fast), shop.shown(w.fair));
    let price = if fast == fair {
        format!("{fair}")
    } else {
        format!("{fast} to {fair}")
    };
    let how = if w.at_least {
        "worth at least"
    } else if w.unsure {
        "worth roughly"
    } else {
        "worth"
    };
    format!("{how} {price} ({})", w.basis)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(ids: &[&str]) -> ShopQuote {
        let listing = |id: &&str| {
            let v = json!({
                "id": id,
                "listing": { "price": { "amount": 5.0, "currency": "exalted" } },
                "item": { "typeLine": "Ruby Ring", "baseType": "Ruby Ring", "ilvl": id.len() },
            });
            (serde_json::from_value(v).unwrap(), Some(5.0))
        };
        ShopQuote {
            league: "L".into(),
            listings: ids.iter().map(listing).collect(),
            divine: Some(200.0),
            total: ids.len() as u64,
            missing: 0,
            others: 0,
            stopped: None,
        }
    }

    fn opened(dir: &Path) -> ShopTab {
        let mut s = ShopTab::new(dir, false, true);
        s.pause = Duration::ZERO;
        s.configure(Some("Me#1".into()), "");
        s
    }

    /// The phone's reading goes on with the tab not shown, until every item
    /// is priced, and isn't started again within the minute.
    #[test]
    fn the_phone_has_the_shop_read_unseen_until_all_is_priced() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = ShopTab::new(dir.path(), false, true);
        s.pause = Duration::ZERO;
        assert!(s.press(&Press::ReadShop).is_err(), "whose shop?");
        s.configure(Some("Me#1".into()), "");
        assert!(!s.wanted_unseen());
        assert_eq!(s.press(&Press::ReadShop), Ok(()));
        let now = SystemTime::now();
        assert_eq!(s.next_ask(now), Some(Ask::Read("Me#1".into())));
        s.read("Me#1", "", Ok(quote(&["a"])), now);
        assert!(s.wanted_unseen(), "still to price");
        assert!(matches!(s.next_ask(now), Some(Ask::Price(_))));
        s.priced("a", Ok((None, None)), now);
        assert_eq!(s.next_ask(now), None);
        assert!(!s.wanted_unseen());
        assert!(s.press(&Press::ReadShop).is_err(), "just read");
        // It left: asked about, and answered once. (An id of another length
        // is another item level: an equal item would count as this one moved.)
        s.read("Me#1", "", Ok(quote(&["bb"])), now);
        let sold = Press::Sold {
            id: "a".into(),
            sold: true,
        };
        assert_eq!(s.press(&sold), Ok(()));
        assert!(s.press(&sold).is_err());
        assert!(!s.wanted_unseen(), "an answer sends nothing");
    }

    fn sign(sure: bool) -> Sign {
        Sign {
            at: unix(SystemTime::now()),
            sure,
        }
    }

    /// The log says something sold, with the tab not on screen: the shop is
    /// read once, and the one item gone is kept as sold. Said not to be, the
    /// sale is forgotten, and the Flips tab is told both.
    #[test]
    fn a_sale_the_log_shows_is_looked_for_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.next_ask(now);
        s.read("Me#1", "", Ok(quote(&["a", "bb"])), now);
        assert_eq!(s.follow_signs(now), None);

        // (Later than the reading, which was this very second.)
        let later = now + Duration::from_secs(60);
        let sold = Sign {
            at: unix(later),
            sure: true,
        };
        s.signs.add(vec![sold]);
        assert_eq!(s.follow_signs(later), Some(Duration::ZERO));
        assert_eq!(s.look(), Some("Me#1".into()));
        assert_eq!(s.follow_signs(later), None, "one at a time");
        // Not its turn yet: asked again when it is, with nothing said.
        let busy = NetError::RateLimited {
            retry_in: Duration::from_secs(90),
        };
        s.read("Me#1", "", Err(busy), later);
        assert!(s.failed.is_none());
        assert!(s.follow_signs(later) > Some(Duration::from_secs(80)));
        s.look_at = Some((Instant::now(), false));
        assert!(s.look().is_some());
        s.read("Me#1", "", Ok(quote(&["a"])), later);
        assert_eq!(s.gone().count(), 0, "not asked about");
        assert_eq!(s.shop().unwrap().sales.len(), 1);
        assert_eq!(s.take_sold().len(), 1);
        assert_eq!(s.follow_signs(later), None);

        s.unsell("bb");
        assert_eq!(s.shop().unwrap().sales, []);
        assert_eq!(s.take_unsold().len(), 1);
    }

    /// Everything is still for sale: one more look, and no third.
    #[test]
    fn a_sign_of_nothing_is_looked_into_twice() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        // Nobody's shop was ever read: not a reason to begin.
        s.signs.add(vec![sign(true)]);
        assert_eq!(s.follow_signs(now), None);
        s.next_ask(now);
        s.read("Me#1", "", Ok(quote(&["a"])), now);
        let later = now + Duration::from_secs(60);
        s.signs.add(vec![Sign {
            at: unix(later),
            sure: false,
        }]);
        for _ in 0..2 {
            assert!(s.follow_signs(later).is_some());
            assert!(s.look().is_some());
            s.read("Me#1", "", Ok(quote(&["a"])), later);
        }
        assert_eq!(s.follow_signs(later), None);
    }

    /// The shop is read once, then an item at a time.
    #[test]
    fn the_shop_is_read_then_priced_one_item_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        assert_eq!(s.next_ask(now), Some(Ask::Read("Me#1".into())));
        assert_eq!(s.next_ask(now), None, "one at a time");
        s.read("Me#1", "", Ok(quote(&["a", "bb"])), now);
        for id in ["a", "bb"] {
            let Some(Ask::Price(l)) = s.next_ask(now) else {
                panic!("an item to price");
            };
            assert_eq!(l.id, id);
            assert_eq!(s.next_ask(now), None);
            s.priced(id, Ok((None, None)), now);
        }
        assert_eq!(s.next_ask(now), None);
        assert!(s.settled());
        // Opened again soon after, the kept reading does.
        let mut again = opened(dir.path());
        assert_eq!(again.next_ask(now), None);
        assert_eq!(again.shop().unwrap().items.len(), 2);
    }

    /// A reading that failed is tried again when its wait is over, not only
    /// a quarter of an hour later: with no shop there is nothing to show
    /// meanwhile, nor a button to press.
    #[test]
    fn a_failed_reading_is_tried_again_after_its_wait() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        assert_eq!(s.next_ask(now), Some(Ask::Read("Me#1".into())));
        let limited = NetError::RateLimited {
            retry_in: Duration::from_secs(60),
        };
        s.read("Me#1", "", Err(limited), now);
        assert_eq!(s.next_ask(now), None, "the wait is kept");
        s.not_before = None;
        assert_eq!(s.next_ask(now), Some(Ask::Read("Me#1".into())));
    }

    /// A refused request stops them all until its wait is over; an item
    /// that fails is left for the others.
    #[test]
    fn a_refusal_is_waited_out() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.next_ask(now);
        s.read("Me#1", "", Ok(quote(&["a", "bb"])), now);
        s.next_ask(now);
        let limited = NetError::RateLimited {
            retry_in: Duration::from_secs(60),
        };
        s.priced("a", Err(limited), now);
        assert_eq!(s.next_ask(now), None);
        s.not_before = None;
        assert!(matches!(s.next_ask(now), Some(Ask::Price(l)) if l.id == "a"));
        let refused = NetError::Status {
            service: "trade",
            status: 400,
        };
        s.priced("a", Err(refused), now);
        // The site is up and refused only that item: the next goes on.
        assert!(s.failed.is_none());
        assert_eq!(s.skip["a"].1, "trade answered HTTP 400");
        assert!(matches!(s.next_ask(now), Some(Ask::Price(l)) if l.id == "bb"));
    }

    /// Each request an item took is paid for before the next, twice over
    /// once the site has blocked the app; an item that sent none costs
    /// nothing.
    #[test]
    fn an_item_that_took_more_requests_is_rested_after_longer() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.next_ask(now);
        s.read("Me#1", "", Ok(quote(&["a", "bb"])), now);
        s.pause = Duration::from_secs(30);
        let left = |s: &ShopTab| {
            let left = s
                .not_before
                .unwrap()
                .saturating_duration_since(Instant::now());
            left.as_secs_f64().ceil() as u64
        };
        for (requests, rest) in [(0, 0), (1, 30), (4, 120)] {
            s.spent(requests);
            s.priced("a", Ok((None, None)), now);
            assert_eq!(left(&s), rest, "{requests} requests");
        }
        let blocked = NetError::Penalized {
            service: "trade",
            retry_in: Duration::from_secs(600),
        };
        s.priced("a", Err(blocked), now);
        s.spent(2);
        s.priced("a", Ok((None, None)), now);
        assert_eq!(left(&s), 120);
    }

    /// Switched off, the shop is still read and an item pressed for priced,
    /// and nothing else; the phone's reading then ends with the shop read.
    #[test]
    fn switched_off_only_an_item_pressed_for_is_priced() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.auto = false;
        assert_eq!(s.press(&Press::ReadShop), Ok(()));
        assert_eq!(s.next_ask(now), Some(Ask::Read("Me#1".into())));
        s.read("Me#1", "", Ok(quote(&["a", "bb"])), now);
        assert_eq!(s.next_ask(now), None);
        assert!(s.settled() && !s.wanted_unseen());
        s.wanted.push("bb".into());
        assert!(!s.settled());
        assert!(matches!(s.next_ask(now), Some(Ask::Price(l)) if l.id == "bb"));
        s.priced("bb", Ok((None, None)), now);
        assert_eq!(s.next_ask(now), None);
        // On again, the other one's turn comes.
        s.auto = true;
        assert!(matches!(s.next_ask(now), Some(Ask::Price(l)) if l.id == "a"));
    }

    /// No room besides the user's own checks: waited for without a word of
    /// failure, and the same item asked for again. One pressed for says why.
    #[test]
    fn the_user_s_own_checks_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.next_ask(now);
        s.read("Me#1", "", Ok(quote(&["a"])), now);
        assert!(matches!(s.next_ask(now), Some(Ask::Price(_))));
        assert!(!s.pressed());
        let full = || NetError::RateLimited {
            retry_in: Duration::from_secs(60),
        };
        s.priced("a", Err(full()), now);
        assert!(s.failed.is_none() && s.making_way && s.skip.is_empty());
        assert_eq!(s.next_ask(now), None, "the wait is kept");
        s.wanted.push("a".into());
        assert!(matches!(s.next_ask(now), Some(Ask::Price(_))));
        assert!(s.pressed());
        s.priced("a", Err(full()), now);
        assert!(s.failed.is_some() && !s.making_way);
    }

    /// An answer for an account no longer shown is dropped, and the one
    /// shown is asked for.
    #[test]
    fn another_account_s_answer_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut s = opened(dir.path());
        s.next_ask(now);
        s.configure(Some("Other#2".into()), "");
        s.read("Me#1", "", Ok(quote(&["a"])), now);
        assert!(s.shop().is_none());
        assert_eq!(s.next_ask(now), Some(Ask::Read("Other#2".into())));
    }

    /// A trial run over the user's own files writes nothing, and a file
    /// that can't be read is set aside, not written over.
    #[test]
    fn the_kept_sales_are_never_lost() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(shop::FILE);
        std::fs::write(&file, "{ not json").unwrap();
        ShopTab::new(dir.path(), false, false);
        assert!(file.exists());
        ShopTab::new(dir.path(), false, true);
        assert!(dir.path().join("shop.json.bad").exists());
    }

    #[test]
    fn a_name_needs_its_number() {
        assert!(whole_name(" Me#1234 "));
        for bad in ["Me", "Me#", "#12", "Me#12a"] {
            assert!(!whole_name(bad), "{bad}");
        }
    }
}
