//! One price check, start to end: where the price comes from, then poe.ninja
//! or a trade search within its budget.
//!
//! A trade check costs one search, then fetches of ten results, in order,
//! until they come from [`TARGET_SELLERS`] sellers or [`MAX_LISTINGS`] are
//! fetched; a fetch that fails after the first ends it, keeping what was
//! found. Two retries may add a search each:
//! - an instant-buyout (`securable`) search that finds fewer than
//!   [`MIN_SECURABLE`] is sent again as `available` (the spec's fallback);
//! - a search that finds nothing is tried once more without its lowest-tier
//!   mod.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use pricer_core::bulk::{self, BulkBook};
use pricer_core::currency_flips::{self, CurrencyFlips};
use pricer_core::estimate::SearchFacts;
use pricer_core::flips;
use pricer_core::item::ParsedItem;
use pricer_core::kalguuran;
use pricer_core::market;
use pricer_core::price::{self, Money, NinjaPrice, Rates, Summary};
use pricer_core::price_history::PriceHistory;
use pricer_core::query::{self, QueryOptions, QueryPlan};
use pricer_core::route::{Route, route};
use pricer_core::runeshape;
use pricer_core::sales::Reported;
use pricer_core::search_size;
use pricer_core::shop;
use pricer_core::trade::FetchResult;
use pricer_core::trader;
use pricer_core::{Config, ListingStatus};
use serde::Serialize;

use crate::cache::DiskCache;
use crate::error::NetError;
use crate::live::Session;
use crate::ninja::{self, NinjaClient};
use crate::trade::{self, Bearer, FETCH_BATCH, HttpTradeClient, TradeClient};

/// The most listings fetched for one check (EE2's ceiling).
pub const MAX_LISTINGS: usize = 10 * FETCH_BATCH;
/// Fetching stops once the listings come from this many sellers (the panel
/// shows one row a seller).
pub const TARGET_SELLERS: usize = 10;
/// For an item of the user's own shop, fetching stops at this many (six
/// others are what an estimate needs for its best confidence, and the user
/// may be the seventh) or after [`OWN_FETCHES`]. A shop is many items, and
/// nobody reads their listings: at a check's ten fetches each, nineteen
/// items used up a user's limits (2026-12-27).
const OWN_TARGET_SELLERS: usize = 7;
const OWN_FETCHES: usize = 2;
/// An instant-buyout search finding fewer than this is widened to
/// `available` (instant buyout and in person).
pub const MIN_SECURABLE: u64 = 5;

/// How long the challenge league found on the trade site is used before it
/// is looked up again (the trade client keeps the list as long).
pub const LEAGUE_MEMO: Duration = trade::LEAGUES_MAX_AGE;

/// Where the two sites are (other servers in tests).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub trade: String,
    pub ninja: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            trade: trade::BASE_URL.into(),
            ninja: ninja::BASE_URL.into(),
        }
    }
}

/// The loot filter's prices, and what they lack.
#[derive(Debug, Clone)]
pub struct LootFilterPrices {
    pub prices: pricer_core::loot_filter::Prices,
    /// The trade league they are for.
    pub league: String,
    /// poe.ninja categories that couldn't be had (their items are left to
    /// NeverSink this time).
    pub missing: Vec<String>,
    /// The Currency overview's rates (our exceptional-base scan converts
    /// listings' prices with them).
    pub rates: Rates,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum Check {
    Ninja(Box<NinjaQuote>),
    Trade(Box<TradeQuote>),
}

/// A price from poe.ninja.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NinjaQuote {
    /// poe.ninja's league.
    pub league: String,
    /// The overview it came from, e.g. `Currency` or `UniqueWeapons`.
    pub overview: &'static str,
    pub price: NinjaPrice,
    /// One item, in the display currency (or the overview's own).
    pub each: Money,
    pub stack_size: u32,
    /// The whole stack, when there is more than one.
    pub stack: Option<Money>,
    /// How much was traded, as poe.ninja counts it, in its own currency.
    pub volume: Option<Money>,
    /// How old poe.ninja's answer is.
    pub age: Duration,
}

/// The result of a trade search.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradeQuote {
    pub league: String,
    /// The search as sent: after a retry, without the mod that was dropped.
    pub plan: QueryPlan,
    pub search_id: String,
    /// The search on the trade site, to open in a browser.
    pub url: String,
    pub summary: Summary,
    /// The lines of the mod turned off when the first search found nothing.
    pub dropped: Vec<String>,
    /// The instant-buyout search found too few, so `plan.status` was widened
    /// from `securable` to `available`.
    pub widened: bool,
    /// Why poe.ninja didn't price it, when it might have.
    pub note: Option<String>,
    /// For a base search (a normal item, or "Price as a base"): good or not.
    pub base: Option<pricer_core::base::Verdict>,
    /// For an unidentified unique: the uniques it could be, with poe.ninja's
    /// prices, dearest first.
    pub could_be: Vec<CouldBe>,
}

/// The result of a free-form search (`poe2-pricer trade-search`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FreeQuote {
    pub league: String,
    /// The request as sent.
    pub request: serde_json::Value,
    pub search_id: String,
    /// The search on the trade site, to open in a browser.
    pub url: String,
    /// Whether it went with the player's GGG sign-in: the site takes bigger
    /// searches then, and more of them.
    pub signed_in: bool,
    /// Listings fetched, before the summary keeps one an account.
    pub fetched: usize,
    pub summary: Summary,
}

/// A unique an unidentified item could turn out to be.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CouldBe {
    pub name: String,
    /// poe.ninja's price, when it has one.
    pub price: Option<Money>,
    pub listing_count: Option<u32>,
}

/// The user's own listings ([`Pricer::shop`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShopQuote {
    pub league: String,
    /// Each with its asking price in exalted orbs, when there are rates.
    pub listings: Vec<(FetchResult, Option<f64>)>,
    /// A divine orb in exalted orbs.
    pub divine: Option<f64>,
    /// How many the trade site says the seller has.
    pub total: u64,
    /// How many of them weren't read: past what the searches can show, or
    /// a fetch that failed or was refused. One the search found and the
    /// fetch had nothing for isn't among them: it was taken down between
    /// the two.
    pub missing: u64,
    /// Listings the site answered that are another seller's: left out, and
    /// counted because any at all means its seller filter didn't hold.
    pub others: u64,
    /// Why the fetching ended early, if it did.
    pub stopped: Option<String>,
}

/// What the user sold lately ([`Pricer::sales`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SalesQuote {
    pub league: String,
    /// Each with its price in exalted orbs, by today's rates.
    pub sales: Vec<(Reported, Option<f64>)>,
    /// Entries of the site's that couldn't be read.
    pub unread: usize,
    /// Those rates, for what the app had said in other currencies.
    pub rates: Rates,
}

/// What the bulk exchange offers for a stackable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BulkQuote {
    pub league: String,
    /// The exchange search on the trade site, to open in a browser.
    pub url: String,
    pub book: BulkBook,
}

/// One "Market at a glance" tab: a poe.ninja category's board, and the
/// rates between the main currencies.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarketQuote {
    /// poe.ninja's league.
    pub league: String,
    pub tab: &'static market::Tab,
    pub board: market::Board,
    pub key_rates: Option<market::KeyRates>,
    /// How old poe.ninja's answer is (the Runeshape rewards: the oldest
    /// price, the gems' included).
    #[serde(skip)]
    pub age: Duration,
    /// On the Runeshape rewards' tab: which have no price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewards: Option<runeshape::Status>,
}

/// What the Trader's search found for a slot.
#[derive(Debug, Clone)]
pub struct TraderFound {
    pub league: String,
    pub search_id: String,
    /// The trade site's page for the (last) search.
    pub url: String,
    pub total: u64,
    pub searches: usize,
    /// Best first, as the site sorted them.
    pub results: Vec<FetchResult>,
    /// Why there may be fewer than asked for.
    pub note: Option<String>,
    pub rates: Option<Rates>,
}

/// The Flips tab's currency list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CurrencyQuote {
    pub flips: CurrencyFlips,
    /// How old the oldest answer in it is.
    #[serde(skip)]
    pub age: Duration,
}

/// The Price charts tab's answer for one item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryQuote {
    /// poe.ninja's league.
    pub league: String,
    pub history: PriceHistory,
    /// How old poe.ninja's answer is.
    #[serde(skip)]
    pub age: Duration,
}

/// Why a rare's look came to nothing when the trade site found its search too
/// complex: it is passed over, as its mods are what it is priced by. The
/// site's own words tell the player to use fewer filters and to log in, and
/// the flip finder has neither to offer (issue 427).
fn skipped(rare: &flips::Candidate, e: NetError) -> NetError {
    if !e.too_complex() {
        return e;
    }
    tracing::info!(error = %e, "a rare too complex to price");
    let name = flips::title(&rare.listing.item);
    NetError::NotReady(format!(
        "the trade site doesn't allow a search with as many modifiers as {name} needs, \
         so it was skipped. You don't need to do anything"
    ))
}

/// How a look of the flip finder went.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlipLook {
    pub what: FlipKind,
    /// It found a flip not told of before.
    pub new: bool,
    /// What the search found, and how many of them were read.
    pub total: u64,
    pub fetched: usize,
    /// How strict a hunt's search was (0 for any other look).
    pub level: u32,
    /// What the rare or unique asks itself, and what those read ask and
    /// rate: for an agent to see why a look came to nothing.
    pub ask: Option<Money>,
    pub read: Vec<FlipRead>,
}

/// A listing a look of the flip finder read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlipRead {
    pub ask: Option<Money>,
    /// `flips::rating`; `None` for a unique or gem too.
    pub rating: Option<f64>,
}

/// What a look of the flip finder was for.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlipKind {
    /// Cheap rares of this trade category.
    Hunt(&'static str),
    /// What others ask for this item.
    Priced(String),
}

/// Why the Trader can't search the real site: the sign-in it needs.
pub const TRADER_SIGN_IN: &str = "the trade site only takes these searches signed in: sign in again under Settings > Character import to allow trade searches";

/// Now, in Unix seconds.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether `base` is the real trade site.
fn is_real(base: &str) -> bool {
    base.trim_end_matches('/') == trade::BASE_URL.trim_end_matches('/')
}

/// Asks for the player's GGG sign-in, for one price check: renewed when it
/// has ended, `None` when they aren't signed in (or not for trade). Asked
/// each time, not kept here: a sign-in lasts hours and this program days, and
/// the player may sign out in between. Keeping and renewing it is the app's
/// business (DPAPI), which this crate knows nothing of.
pub type SignIn =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Bearer>> + Send>> + Send + Sync>;

pub struct Pricer {
    config: Config,
    league_override: Option<String>,
    trade: HttpTradeClient,
    ninja: NinjaClient,
    /// The challenge league found on the trade site, and when: looked up
    /// again after [`LEAGUE_MEMO`], so a league that starts while the
    /// overlay runs is seen.
    league: Mutex<Option<(String, std::time::Instant)>>,
    /// The trade league and poe.ninja's id for it, once found. "Not
    /// tracked" isn't kept: it may come from an old list read while
    /// poe.ninja was down, and the client keeps its list an hour anyway.
    ninja_league: Mutex<Option<(String, String)>>,
    /// Where live searches' sockets are opened: always the real trade site
    /// (the user's session goes nowhere else, rule 7), whatever stand-in
    /// `endpoints` names, unless `with_live_base` says otherwise.
    live_base: String,
    /// How many weighted mods the Trader's searches may hold, once the site
    /// has found one too complex (until then: all of PoB's when signed in,
    /// [`trader::START_MODS`] when not).
    trader_mods: Mutex<Option<usize>>,
    /// Limits on a search's size below what [`Self::search_limit`] assumes.
    limits_met: Mutex<LimitsMet>,
    /// Where a price check gets the player's GGG sign-in
    /// ([`Self::with_sign_in`]); `None`: they all go anonymously.
    sign_in: Option<SignIn>,
    /// The sign-in the site last refused (401), which isn't sent again: the
    /// app's own searches go on for hours, and each would cost two requests.
    /// One renewed or made anew is another, and is tried.
    refused_sign_in: Mutex<Option<Bearer>>,
    /// The GGG sign-in goes to a stand-in too: only for tests
    /// ([`Self::with_sign_in_anywhere`]).
    sign_in_anywhere: bool,
    /// Where listings this pricer fetched for rares are kept for the
    /// backtest (`<cache>/backtest/observed`), or `None` (tests, stand-ins).
    observed: Option<std::path::PathBuf>,
    /// The rares every check saw of late, for the crafting advisor's prices
    /// ([`Self::listings_seen`]). `None` until they are first asked for: only
    /// then is the kept file read.
    seen: Mutex<Option<Vec<pricer_core::backtest::Entry>>>,
    /// The Kalguuran gems' kept prices. Only read here: the overlay, which
    /// decides when to look one up, is the one writer.
    gem_scan: std::path::PathBuf,
    /// When the trade site last refused its item list to [`Self::price_gem`]:
    /// a good list is kept a day, but a failure isn't kept anywhere, so
    /// without this each of the thirty gems would ask for it again.
    items_refused: Mutex<Option<std::time::Instant>>,
}

/// How a search that isn't a price check's is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Answered from memory when asked lately ([`HttpTradeClient::search_value`]).
    Kept,
    /// As that, and only into the room a price check leaves
    /// ([`HttpTradeClient::search_sparing`]).
    Sparing,
    /// Always asked anew ([`HttpTradeClient::search_now`]).
    Now,
}

/// How long a smaller limit the trade site showed is kept to. It moved more
/// than once on 2026-12-30, so not for long: a check that finds it still
/// there costs one search more.
const LIMIT_MEMO: Duration = Duration::from_secs(3600);
/// The most searches one price check sends (rule 8).
const MOST_SEARCHES: u32 = 3;

/// The limits on a search's size the site has shown, and when: a visitor's
/// and a signed-in player's, which it says is higher.
#[derive(Default)]
struct LimitsMet {
    visitor: Option<(u32, std::time::Instant)>,
    signed_in: Option<(u32, std::time::Instant)>,
}

impl LimitsMet {
    fn of(&mut self, signed_in: bool) -> &mut Option<(u32, std::time::Instant)> {
        if signed_in {
            &mut self.signed_in
        } else {
            &mut self.visitor
        }
    }
}

/// How a price check's searching goes: the searches it may still send, and
/// the mods left out to make one fit.
struct Asked {
    left: u32,
    left_out: Vec<String>,
}

/// How long a refused item list is left before a gem asks for it again.
const ITEMS_RETRY: Duration = Duration::from_secs(6 * 3600);

/// The most the observed listings file may grow to: past it, nothing more
/// is added (a backtest needs thousands of listings, not an endless log).
const OBSERVED_MAX_BYTES: u64 = 50 * 1024 * 1024;

/// [`Pricer::seen`] once it is loaded.
struct SeenRares<'a>(MutexGuard<'a, Option<Vec<pricer_core::backtest::Entry>>>);

impl std::ops::Deref for SeenRares<'_> {
    type Target = Vec<pricer_core::backtest::Entry>;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("loaded")
    }
}

impl std::ops::DerefMut for SeenRares<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("loaded")
    }
}

/// How long a rare seen on sale says something of prices. A judgement: they
/// drift over days, but on ten days of real listings the older ones still
/// helped (`pricer_core::craft::listings`).
const SEEN_FOR: u64 = 7 * 24 * 3600;
/// How much of the end of the observed listings' file is read for them: some
/// 4,000 listings, more than a week of checks.
const SEEN_BYTES: u64 = 8 * 1024 * 1024;

impl Pricer {
    /// A pricer with the config's contact, league and search settings,
    /// keeping its caches under `cache_dir`. Refused without a contact email.
    pub fn new(config: &Config, cache_dir: &Path, endpoints: &Endpoints) -> Result<Self, NetError> {
        let contact = config.contact().ok_or(NetError::NoContact)?;
        Ok(Self {
            config: config.clone(),
            league_override: None,
            trade: HttpTradeClient::new(
                contact,
                &endpoints.trade,
                Some(DiskCache::new(cache_dir.join("trade"))),
            )?,
            ninja: NinjaClient::new(
                contact,
                &endpoints.ninja,
                DiskCache::new(cache_dir.join("ninja")),
            )?,
            league: Mutex::new(None),
            ninja_league: Mutex::new(None),
            live_base: trade::BASE_URL.to_owned(),
            trader_mods: Mutex::new(None),
            limits_met: Mutex::new(LimitsMet::default()),
            refused_sign_in: Mutex::new(None),
            sign_in: None,
            sign_in_anywhere: false,
            // Only listings from the real site are worth a backtest.
            observed: is_real(&endpoints.trade)
                .then(|| cache_dir.join("backtest").join("observed")),
            seen: Mutex::new(None),
            gem_scan: cache_dir.join(kalguuran::FILE),
            items_refused: Mutex::new(None),
        })
    }

    /// Keeps the rares it sees in `dir`, against a stand-in too: for a test.
    pub fn with_observed(mut self, dir: std::path::PathBuf) -> Self {
        self.observed = Some(dir);
        self
    }

    /// Keeps the background's pace against a stand-in too, for a test of it.
    pub fn with_background_pace(mut self) -> Self {
        self.trade = self.trade.with_background_pace();
        self
    }

    /// Has price checks' searches and fetches go with the player's GGG
    /// sign-in, when they are signed in and the config lets it
    /// (`price_checks_signed_in`). On 2026-12-30 the trade site cut what it
    /// takes from a visitor so far that a waystone or a unique's rolls were
    /// refused as "too complex", and it takes more from someone signed in
    /// (Ches chose this the same day).
    pub fn with_sign_in(mut self, sign_in: SignIn) -> Self {
        self.sign_in = Some(sign_in);
        self
    }

    /// The sign-in for one price check, or another trade search, or `None` to
    /// send it anonymously. Never for a stand-in (rule 7), so it isn't even
    /// asked for then.
    pub async fn player_bearer(&self) -> Option<Bearer> {
        let sign_in = self.sign_in.as_ref()?;
        let allowed = self.config.price_checks_signed_in
            && (self.trades_on_the_real_site() || self.sign_in_anywhere);
        if !allowed {
            return None;
        }
        let bearer = sign_in().await?;
        let refused = self.refused_sign_in.lock().unwrap();
        (refused.as_ref() != Some(&bearer)).then_some(bearer)
    }

    /// Notes that the site doesn't take the sign-in (taken back on GGG's
    /// side, say): what follows goes as a visitor's.
    fn sign_in_refused(&self, bearer: &Bearer) {
        tracing::warn!("the trade site refused the sign-in; searching without it");
        *self.refused_sign_in.lock().unwrap() = Some(bearer.clone());
    }

    /// One search that isn't a price check's, as the player (Ches,
    /// 2026-12-30: "make them all use it"): the flip finder's, a unique's
    /// listings, My shop, an agent's... Signed in when price checks are, and
    /// again without it when the site doesn't take the sign-in: better a
    /// visitor's answer than none. With it comes the sign-in it went with,
    /// for the fetches of what it found.
    pub async fn search_as_player(
        &self,
        league: &str,
        request: &serde_json::Value,
        how: How,
    ) -> Result<(pricer_core::trade::SearchResult, Option<Bearer>), NetError> {
        let bearer = self.player_bearer().await;
        match self.search_how(league, request, bearer.as_ref(), how).await {
            Err(NetError::Status { status: 401, .. }) if bearer.is_some() => {
                self.sign_in_refused(bearer.as_ref().expect("checked"));
                let found = self.search_how(league, request, None, how).await?;
                Ok((found, None))
            }
            other => Ok((other?, bearer)),
        }
    }

    /// Fetches listings [`Self::search_as_player`] found a while ago, with the
    /// sign-in of now. A sign-in lasts 10 hours: the one a search went with ran
    /// out before its last fetch, minutes later, and the backtest's collector
    /// ended there on a 401 (2026-12-31). One refused all the same is left out,
    /// once, as a search leaves it out.
    pub async fn fetch_as_player(
        &self,
        search_id: &str,
        ids: &[String],
    ) -> Result<Vec<FetchResult>, NetError> {
        let bearer = self.player_bearer().await;
        let fetched = self.trade.fetch_signed_in(search_id, ids, bearer.as_ref());
        match (fetched.await, bearer) {
            (Err(NetError::Status { status: 401, .. }), Some(bearer)) => {
                self.sign_in_refused(&bearer);
                self.trade.fetch_signed_in(search_id, ids, None).await
            }
            (fetched, _) => fetched,
        }
    }

    async fn search_how(
        &self,
        league: &str,
        request: &serde_json::Value,
        bearer: Option<&Bearer>,
        how: How,
    ) -> Result<pricer_core::trade::SearchResult, NetError> {
        match how {
            How::Kept => self.trade.search_value(league, request, bearer).await,
            How::Sparing => self.trade.search_sparing(league, request, bearer).await,
            How::Now => self.trade.search_now(league, request, bearer).await,
        }
    }

    /// Sends the GGG sign-in to whatever trade site `endpoints` named:
    /// only for tests against a stand-in, never the overlay (rule 7).
    pub fn with_sign_in_anywhere(mut self) -> Self {
        self.sign_in_anywhere = true;
        self
    }

    /// The trade client itself, for the backtest's collector
    /// (`poe2-pricer backtest collect`), which sends searches of its own
    /// through the same limiter and contact as every check.
    pub fn trade_client(&self) -> &HttpTradeClient {
        &self.trade
    }

    /// The trade site's stat list (kept on disk a day): the mods the
    /// Trader's searches can require, and a free-form search's stats named
    /// by their text.
    pub async fn trade_stats(&self) -> Result<pricer_core::trade::TradeStatList, NetError> {
        self.trade.stat_list().await
    }

    /// Whether searches go to the real trade site (not a stand-in).
    pub fn trades_on_the_real_site(&self) -> bool {
        is_real(self.trade.base())
    }

    /// Opens live searches' sockets at `base`: a stand-in, for tests and
    /// `preview --live` (with a made-up session), never the overlay.
    pub fn with_live_base(mut self, base: impl Into<String>) -> Self {
        self.live_base = base.into();
        self
    }

    /// Runs a live search for a search already made (its id), with the
    /// user's session, until its socket closes or fails; `report` hears
    /// what happens. Never reopens the socket by itself.
    pub async fn live(
        &self,
        search_id: &str,
        session: &crate::live::Session,
        report: impl Fn(crate::live::Event) + Send,
    ) {
        let ended = |e: NetError| crate::live::Event::Ended(Some(e.to_string()));
        // The session goes with the token fetches too, through the trade
        // client: with the socket at the real site but searches at a
        // stand-in, it would go to the stand-in (rule 7). Tests and `preview`
        // name both.
        if is_real(&self.live_base) && !is_real(self.trade.base()) {
            return report(crate::live::Event::Ended(Some(
                "live alerts need the real trade site, not a stand-in".into(),
            )));
        }
        let league = match self.league().await {
            Ok(league) => league,
            Err(e) => return report(ended(e)),
        };
        let agent = match crate::user_agent(self.config.contact().unwrap_or_default()) {
            Ok(agent) => agent,
            Err(e) => return report(ended(e)),
        };
        crate::live::run(
            &self.live_base,
            &agent,
            session,
            &league,
            search_id,
            &self.trade,
            report,
        )
        .await;
    }

    /// Makes what the Pricer remembers `by` older (for tests).
    #[cfg(test)]
    fn age_memos(&self, by: Duration) {
        if let Some((_, at)) = self.league.lock().unwrap().as_mut() {
            *at = at.checked_sub(by).expect("a clock that far back");
        }
    }

    /// Searches this league instead of the config's.
    pub fn with_league(mut self, league: impl Into<String>) -> Self {
        self.league_override = Some(league.into());
        self
    }

    /// Where live searches' sockets open.
    pub fn live_base(&self) -> &str {
        &self.live_base
    }

    /// The config it was made with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Requests sent to both sites so far.
    pub fn requests_sent(&self) -> u64 {
        self.trade.requests_sent() + self.ninja.requests_sent()
    }

    /// The trade site's currency list: ids, names and icon art.
    pub async fn currency_list(&self) -> Result<pricer_core::trade::CurrencyList, NetError> {
        self.trade.currency_list().await
    }

    /// The trade league: the one asked for, else the config's, else the
    /// current challenge league (the first that isn't Standard or hardcore).
    pub async fn league(&self) -> Result<String, NetError> {
        let chosen = self
            .league_override
            .clone()
            .or_else(|| Some(self.config.league.trim().to_owned()).filter(|l| !l.is_empty()));
        if let Some(league) = chosen {
            return Ok(league);
        }
        if let Some((league, at)) = self.league.lock().unwrap().clone()
            && at.elapsed() < LEAGUE_MEMO
        {
            return Ok(league);
        }
        let leagues = self.trade.leagues().await?;
        let softcore = |id: &str| {
            !matches!(id, "Standard" | "Hardcore")
                && !id.starts_with("HC ")
                && !id.starts_with("Hardcore ")
        };
        let league = leagues
            .iter()
            .map(|l| l.id.as_str())
            .find(|id| softcore(id))
            .unwrap_or("Standard")
            .to_owned();
        *self.league.lock().unwrap() = Some((league.clone(), std::time::Instant::now()));
        Ok(league)
    }

    /// Prices an item: poe.ninja when it has it, a trade search otherwise.
    pub async fn check(&self, item: &ParsedItem) -> Result<Check, NetError> {
        self.check_beside(item, None).await
    }

    /// [`Self::check`], for an item that is itself on sale when `own` is
    /// its listing: that seller's listings are left out, or the item would
    /// be priced by its own asking price.
    async fn check_beside(
        &self,
        item: &ParsedItem,
        own: Option<&FetchResult>,
    ) -> Result<Check, NetError> {
        let league = self.league().await?;
        let route = route(item);
        let mut note = None;
        if route != Route::Trade {
            match self.ninja_league(&league).await {
                Ok(Some(ninja_league)) => {
                    match self.ninja_quote(&ninja_league, &route, item).await {
                        Ok(Some(quote)) => return Ok(Check::Ninja(Box::new(quote))),
                        Ok(None) => {
                            note = Some(format!("not priced on poe.ninja ({ninja_league})"));
                        }
                        Err(e) => note = Some(format!("poe.ninja unavailable: {e}")),
                    }
                }
                Ok(None) => note = Some(format!("poe.ninja doesn't track the league {league:?}")),
                // Down, or its budget spent: not a league it doesn't track.
                Err(e) => note = Some(format!("poe.ninja unavailable: {e}")),
            }
        }
        let stats = self
            .trade
            .stat_list()
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "no trade stat list"))
            .ok();
        let plan = query::build(
            item,
            &QueryOptions::from_config(&self.config, stats.as_ref()),
        );
        let mut quote = self.search_in(&league, plan, own).await?;
        // poe.ninja's note first, then the search's own.
        quote.note = match (note, quote.note.take()) {
            (Some(a), Some(b)) => Some(format!("{a}; {b}")),
            (a, b) => a.or(b),
        };
        if item.rarity == pricer_core::item::Rarity::Unique && item.flags.unidentified {
            quote.could_be = self.could_be(&league, item).await;
        }
        Ok(Check::Trade(Box::new(quote)))
    }

    /// The uniques an unidentified unique could be, with poe.ninja's prices
    /// (from the overviews for its kind, kept an hour like any other). A
    /// failure leaves the prices out, never the check.
    async fn could_be(&self, league: &str, item: &ParsedItem) -> Vec<CouldBe> {
        let Some(base) = item.base_type.as_deref() else {
            return Vec::new();
        };
        let names = pricer_core::items::index().uniques_on(base);
        let mut out: Vec<CouldBe> = names
            .iter()
            .map(|n| CouldBe {
                name: (*n).to_owned(),
                price: None,
                listing_count: None,
            })
            .collect();
        let (Some(types), Some(ninja_league)) = (
            pricer_core::route::unique_types(item),
            self.ninja_league(league).await.ok().flatten(),
        ) else {
            return out;
        };
        let rates = self.rates_for(&ninja_league).await;
        let mut values: Vec<Option<f64>> = vec![None; out.len()];
        for kind in types {
            let overview = match self.ninja.uniques(&ninja_league, kind).await {
                Ok(o) => o,
                Err(e) => {
                    tracing::warn!(error = %e, kind, "no unique prices for an unidentified item");
                    continue;
                }
            };
            for (c, v) in out.iter_mut().zip(values.iter_mut()) {
                if v.is_some() {
                    continue;
                }
                if let Some(p) =
                    price::unique_price(&overview.value, &c.name, Some(base), item.flags.corrupted)
                {
                    c.listing_count = p.listing_count;
                    // In the overview's own primary: converted to the
                    // rates' (the Currency overview's) first, as
                    // `ninja_quote` does; the two may differ.
                    let primary = &overview.value.core.primary;
                    let value = rates.as_ref().and_then(|r| r.to_primary(p.value, primary));
                    *v = Some(value.unwrap_or(p.value));
                    c.price = value
                        .and_then(|v| rates.as_ref()?.show(v, &self.config.display_currency))
                        .or_else(|| {
                            Some(Money {
                                amount: p.value,
                                currency: primary.clone(),
                            })
                        });
                }
            }
        }
        let mut both: Vec<(CouldBe, Option<f64>)> = out.into_iter().zip(values).collect();
        both.sort_by(|a, b| b.1.unwrap_or(-1.0).total_cmp(&a.1.unwrap_or(-1.0)));
        both.into_iter().map(|(c, _)| c).collect()
    }

    /// poe.ninja's price of one of each socketable named (found in an
    /// item's sockets), in order: `None` for one it doesn't price, or all
    /// of them when poe.ninja can't be asked. Each overview is one request
    /// an hour at most, as for any stackable.
    pub async fn socketable_prices(&self, names: &[String]) -> Vec<Option<Money>> {
        let mut out = vec![None; names.len()];
        let Ok(league) = self.league().await else {
            return out;
        };
        let Some(ninja_league) = self.ninja_league(&league).await.ok().flatten() else {
            return out;
        };
        let rates = self.rates_for(&ninja_league).await;
        for (name, price) in names.iter().zip(out.iter_mut()) {
            let Route::Exchange { types, .. } = pricer_core::route::stackable(name) else {
                continue;
            };
            for kind in types {
                let overview = match self.ninja.exchange(&ninja_league, kind).await {
                    Ok(o) => o,
                    Err(e) => {
                        tracing::warn!(error = %e, kind, "no socketable prices");
                        continue;
                    }
                };
                if let Some(p) = price::exchange_price(&overview.value, name) {
                    let primary = &overview.value.core.primary;
                    *price = rates
                        .as_ref()
                        .and_then(|r| {
                            r.to_primary(p.value, primary)
                                .and_then(|v| r.show(v, &self.config.display_currency))
                        })
                        .or_else(|| {
                            Some(Money {
                                amount: p.value,
                                currency: primary.clone(),
                            })
                        });
                    break;
                }
            }
        }
        out
    }

    /// poe.ninja's price of every unique that can be worn (weapons,
    /// armour, jewellery, flasks, charms, jewels), and of every rune, soul
    /// core, idol, Distilled Emotion and Lineage support gem, in the display
    /// currency, for the build optimizer: twelve overviews at most
    /// (each kept an hour).
    pub async fn unique_prices(&self) -> Result<pricer_core::optimize::UniquePrices, NetError> {
        let league = self.league().await?;
        let Some(ninja_league) = self.ninja_league(&league).await? else {
            return Ok(pricer_core::optimize::UniquePrices::default());
        };
        let rates = self.rates_for(&ninja_league).await;
        let mut overviews = Vec::new();
        for kind in ["UniqueWeapons", "UniqueArmours", "UniqueAccessories"] {
            overviews.push(self.ninja.uniques(&ninja_league, kind).await?.value);
        }
        // The flasks', charms' and jewels' too, which the optimizer also
        // holds to a budget: until 2026-12-24 they weren't asked for, so
        // with a budget on those slots none was ever tried. As the
        // categories below, one that fails is only missing.
        for kind in ["UniqueFlasks", "UniqueCharms", "UniqueJewels"] {
            match self.ninja.uniques(&ninja_league, kind).await {
                Ok(o) => overviews.push(o.value),
                Err(e) => tracing::warn!(error = %e, kind, "no unique prices"),
            }
        }
        let mut prices = pricer_core::optimize::UniquePrices::from_overviews(
            &overviews,
            rates.as_ref(),
            &self.config.display_currency,
        );
        // The socketables and emotions too: the optimizer counts a rune,
        // soul core or idol it puts in a slot, and an anoint's emotions,
        // against the slot's budget. Not needed for
        // the uniques' prices, so a category that fails is only missing
        // (its socketables untried under a budget), not an error. Each is
        // kept an hour, as any exchange overview (rule 6).
        // Delirium: the Distilled Emotions an anoint takes, counted against
        // the amulet's budget the same way.
        // Lineage support gems: the ones that cost real money, which "Next
        // five buys" puts in their place by price.
        for kind in [
            "Runes",
            "SoulCores",
            "Idols",
            "Delirium",
            "LineageSupportGems",
        ] {
            match self.ninja.exchange(&ninja_league, kind).await {
                Ok(o) => prices.add_exchange(&o.value),
                Err(e) => tracing::warn!(error = %e, kind, "no socketable prices"),
            }
        }
        Ok(prices)
    }

    /// poe.ninja's prices for the loot filter (`pricer_core::loot_filter`):
    /// every exchange category and the droppable uniques' overviews, about
    /// twenty answers, each kept an hour like every poe.ninja answer, under
    /// its hourly budget (rule 6). The Currency overview is needed (its
    /// rates convert the rest to exalted); any other category that fails is
    /// left out and named in the answer, its items then left to NeverSink.
    pub async fn loot_filter_prices(&self) -> Result<LootFilterPrices, NetError> {
        let league = self.league().await?;
        let ninja_league = self
            .ninja_league(&league)
            .await?
            .ok_or(NetError::NoNinjaLeague {
                league: league.clone(),
            })?;
        let currency = self.ninja.exchange(&ninja_league, "Currency").await?.value;
        let rates = Rates::from_overview(&currency).ok_or_else(|| NetError::Unexpected {
            service: "poe.ninja",
            message: "its Currency overview has no rates".into(),
        })?;
        let mut missing = Vec::new();
        let mut exchange = Vec::new();
        for kind in pricer_core::ninja::EXCHANGE_TYPES
            .iter()
            .filter(|k| **k != "Currency")
        {
            match self.ninja.exchange(&ninja_league, kind).await {
                Ok(o) => exchange.push((*kind, o.value)),
                Err(e) => {
                    tracing::warn!(error = %e, kind, "loot filter: no prices for a category");
                    missing.push((*kind).to_owned());
                }
            }
        }
        let mut uniques = Vec::new();
        for kind in pricer_core::loot_filter::prices::UNIQUE_TYPES {
            match self.ninja.uniques(&ninja_league, kind).await {
                Ok(o) => uniques.push(o.value),
                Err(e) => {
                    tracing::warn!(error = %e, kind, "loot filter: no prices for a category");
                    missing.push((*kind).to_owned());
                }
            }
        }
        let mut all: Vec<(&str, &pricer_core::ninja::ExchangeOverview)> =
            vec![("Currency", &currency)];
        all.extend(exchange.iter().map(|(k, o)| (*k, o)));
        let uniques: Vec<&pricer_core::ninja::ItemOverview> = uniques.iter().collect();
        let prices = pricer_core::loot_filter::Prices::from_ninja(&rates, &all, &uniques)
            .ok_or_else(|| NetError::Unexpected {
                service: "poe.ninja",
                message: "no divine or exalted rate in its Currency overview".into(),
            })?;
        Ok(LootFilterPrices {
            prices,
            league,
            missing,
            rates,
        })
    }

    /// The trade search an item would get, every filter as `build` sets it
    /// (for the overlay to change: "Search exact rolls" on a unique).
    pub async fn plan(&self, item: &ParsedItem) -> QueryPlan {
        let stats = self.trade.stat_list().await.ok();
        query::build(
            item,
            &QueryOptions::from_config(&self.config, stats.as_ref()),
        )
    }

    /// Runs a trade search for a plan (as edited in the overlay).
    pub async fn search(&self, plan: QueryPlan) -> Result<TradeQuote, NetError> {
        let league = self.league().await?;
        self.search_in(&league, plan, None).await
    }

    /// One search of a price check, made to fit what the site takes
    /// ([`pricer_core::search_size`]). Refused as too big all the same, it is
    /// sent again smaller, while the check has searches `left` (rule 8), and
    /// the limit it met is kept for the next ones. The site's own words then
    /// ("reduce the amount of filters used", "logging in will increase this
    /// limit") say neither where to log in nor that a check has modifiers to
    /// untick, so the app's own are given instead.
    async fn ask(
        &self,
        league: &str,
        plan: &mut QueryPlan,
        bearer: Option<&Bearer>,
        asked: &mut Asked,
    ) -> Result<pricer_core::trade::SearchResult, NetError> {
        loop {
            let limit = self.search_limit(bearer.is_some());
            let fitted = plan.fitted(limit);
            asked.left_out.extend(fitted.left_out);
            asked.left = asked.left.saturating_sub(1);
            let answer = self
                .trade
                .search_signed_in(league, &fitted.request, bearer)
                .await;
            let e = match answer {
                Err(e) if e.too_complex() => e,
                other => return other,
            };
            tracing::info!(error = %e, score = fitted.score, limit, "a price check too complex");
            // One already bigger than the limit (mods ticked by hand) was only
            // sent in case the site takes more by now: its refusal teaches
            // nothing, and nothing more may be left out of it.
            let smaller = fitted.score <= limit;
            if smaller {
                let fewer = fitted.score * 2 / 3;
                *self.limits_met.lock().unwrap().of(bearer.is_some()) =
                    Some((fewer, std::time::Instant::now()));
            }
            if !smaller
                || asked.left == 0
                || plan
                    .clone()
                    .fitted(self.search_limit(bearer.is_some()))
                    .score
                    >= fitted.score
            {
                return Err(NetError::TooComplex {
                    signed_in: bearer.is_some(),
                });
            }
        }
    }

    /// The biggest search to send, by [`pricer_core::search_size::score`]:
    /// what the site last refused, for [`LIMIT_MEMO`], or else what it takes
    /// from a visitor. How much it takes from someone signed in isn't known,
    /// so there the site is asked first.
    fn search_limit(&self, signed_in: bool) -> u32 {
        let met = *self.limits_met.lock().unwrap().of(signed_in);
        match met {
            Some((limit, at)) if at.elapsed() < LIMIT_MEMO => limit,
            _ if signed_in => u32::MAX,
            _ => search_size::VISITOR_LIMIT,
        }
    }

    async fn search_in(
        &self,
        league: &str,
        mut plan: QueryPlan,
        own: Option<&FetchResult>,
    ) -> Result<TradeQuote, NetError> {
        let sent_before = self.trade.requests_sent();
        // The user's own listing matches its own search, and is no other
        // offer: without this, an item nothing else is like counted as
        // "one found" and was never searched for less strictly. Only an
        // instant buyout is sure to be among them (another shows by whether
        // the seller is online).
        let itself = u64::from(own.is_some_and(|o| o.listing.fee.is_some()));
        // One sign-in for the whole check: its later searches and its fetches
        // go as its first search did.
        let mut signed = self.player_bearer().await;
        let mut asked = Asked {
            left: MOST_SEARCHES,
            left_out: Vec::new(),
        };
        let first = self.ask(league, &mut plan, signed.as_ref(), &mut asked);
        let mut found = match first.await {
            // The site doesn't take the sign-in (taken back on GGG's side,
            // say): better a small search as a visitor than none at all.
            Err(NetError::Status { status: 401, .. }) if signed.is_some() => {
                self.sign_in_refused(signed.as_ref().expect("checked"));
                signed = None;
                self.ask(league, &mut plan, None, &mut asked).await?
            }
            other => other?,
        };
        let bearer = signed.as_ref();
        let mut note = None;
        let mut widened = plan.status == ListingStatus::Securable
            && found.total.saturating_sub(itself) < MIN_SECURABLE;
        // Only while it may still search: one made smaller has used some up.
        widened &= asked.left > 0;
        if widened {
            plan.status = ListingStatus::Available;
            match self.ask(league, &mut plan, bearer, &mut asked).await {
                Ok(more) => found = more,
                // What instant buyout found is still worth showing (when it
                // found anything: otherwise the error says more).
                Err(e) if found.total > 0 => {
                    tracing::warn!(error = %e, "the widened search failed; showing instant buyout's");
                    note = Some(format!("in-person listings couldn't be searched too: {e}"));
                    plan.status = ListingStatus::Securable;
                    widened = false;
                }
                Err(e) => return Err(e),
            }
        }
        let mut dropped = Vec::new();
        if found.total <= itself && asked.left > 0 {
            dropped = plan.drop_lowest_tier();
            if !dropped.is_empty() {
                found = self.ask(league, &mut plan, bearer, &mut asked).await?;
            }
        }

        if !asked.left_out.is_empty() {
            let mods = asked.left_out.join(" / ").replace('\n', ", ");
            let why = if bearer.is_some() {
                "the trade site found the whole search too big"
            } else {
                "the trade site only allows small searches from someone who isn't signed in \
                 (Settings > Character import)"
            };
            let said = format!("searched without {mods}: {why}");
            note = Some(match note {
                Some(n) => format!("{n}; {said}"),
                None => said,
            });
        }

        let (target, most) = if own.is_some() {
            (OWN_TARGET_SELLERS, OWN_FETCHES * FETCH_BATCH)
        } else {
            (TARGET_SELLERS, MAX_LISTINGS)
        };
        let ids = &found.result[..found.result.len().min(most)];
        let mut batches = ids.chunks(FETCH_BATCH);
        let mut results = match batches.next() {
            Some(first) => self.trade.fetch_signed_in(&found.id, first, bearer).await?,
            None => self.trade.fetch_signed_in(&found.id, &[], bearer).await?,
        };
        for batch in batches {
            if sellers(&results) >= target {
                break;
            }
            match self.trade.fetch_signed_in(&found.id, batch, bearer).await {
                Ok(more) => results.extend(more),
                // What was fetched is still worth showing.
                Err(e) => {
                    tracing::warn!(error = %e, "a later fetch failed; showing what was found");
                    break;
                }
            }
        }

        if let Some(own) = own {
            results.retain(|r| !shop::is_own(r, &own.listing.account.name));
            found.total = found.total.saturating_sub(itself);
        }

        // What each check cost the trade site's limits, so a penalty can be
        // traced from the log (other checks running beside it count too).
        tracing::info!(
            requests = self.trade.requests_sent() - sent_before,
            listings = results.len(),
            sellers = sellers(&results),
            total = found.total,
            "trade search"
        );
        let rates = self.rates(league).await;
        let summary = price::summarize(
            &results,
            found.total,
            found.inexact,
            rates.as_ref(),
            &self.config.display_currency,
            SystemTime::now(),
            SearchFacts {
                plan: Some(&plan),
                widened,
                relaxed: !dropped.is_empty(),
            },
        );
        self.observe(league, &plan, &results, rates.as_ref());
        let base =
            pricer_core::base::verdict(&plan, &summary, rates.as_ref(), self.config.good_base_min);
        Ok(TradeQuote {
            base,
            could_be: Vec::new(),
            league: league.to_owned(),
            url: trade::search_page_url(league, &found.id),
            search_id: found.id,
            plan,
            summary,
            dropped,
            widened,
            note,
        })
    }

    /// A free-form search, as an agent wrote it ([`pricer_core::free_search`]):
    /// one search, then fetches of ten, in order, until `want` listings,
    /// never past [`MAX_LISTINGS`] (rule 8's ceiling; a quick look needs no
    /// more than a check). It doesn't stop at [`TARGET_SELLERS`] sellers as
    /// a check does: an agent asking for 30 wants to see 30 (the default,
    /// 20, is two fetches). Not kept for the backtest: what an agent asks for
    /// by hand isn't a sample of the user's own checks.
    ///
    /// It goes with the player's GGG sign-in as a price check does (Ches,
    /// 2026-12-30: the site refuses a visitor all but small searches), by the
    /// same switch. Signed in or not it draws on the limits the player's own
    /// checks need, and an agent may send many in a row, so it only goes into
    /// the room a whole price check leaves.
    pub async fn free_search(
        &self,
        request: serde_json::Value,
        want: usize,
    ) -> Result<FreeQuote, NetError> {
        let league = self.league().await?;
        let (found, signed) = self
            .search_as_player(&league, &request, How::Sparing)
            .await?;
        let bearer = signed.as_ref();
        let want = want.clamp(1, MAX_LISTINGS);
        let ids = &found.result[..found.result.len().min(want)];
        let mut results = Vec::new();
        for (i, batch) in ids.chunks(FETCH_BATCH).enumerate() {
            match self.trade.fetch_sparing(&found.id, batch, bearer).await {
                Ok(more) => results.extend(more),
                // The first fetch failing is the answer; a later one ends the
                // fetching with what was found, as a check does.
                Err(e) if i == 0 => return Err(e),
                Err(e) => {
                    tracing::warn!(error = %e, "a later fetch failed; showing what was found");
                    break;
                }
            }
        }
        let rates = self.rates(&league).await;
        let summary = price::summarize(
            &results,
            found.total,
            found.inexact,
            rates.as_ref(),
            &self.config.display_currency,
            SystemTime::now(),
            SearchFacts::default(),
        );
        Ok(FreeQuote {
            url: trade::search_page_url(&league, &found.id),
            league,
            request,
            search_id: found.id,
            signed_in: signed.is_some(),
            fetched: results.len(),
            summary,
        })
    }

    /// Everything `account` has for sale ([`pricer_core::shop`]): a search
    /// (more for a shop of over a hundred), then fetches of ten, with
    /// `pause` before each request but the first. A whole shop is far more
    /// than a price check asks for, and faster collectors drew 600 s
    /// penalties (`kalguuran::PAUSE`), so the caller sets the pace.
    ///
    /// A failure after the first search keeps what was read and says so
    /// ([`ShopQuote::stopped`]): the caller must not take what is missing
    /// for sold.
    pub async fn shop(&self, account: &str, pause: Duration) -> Result<ShopQuote, NetError> {
        let league = self.league().await?;
        let mut found = shop::Found::default();
        let mut stopped = None;
        // The fetch names the search its ids came from: the first one's id
        // is right for all but a large shop's, whose ids are fetched under
        // the search that showed them.
        let mut batches: Vec<(String, Vec<String>, Option<Bearer>)> = Vec::new();
        let mut first = true;
        while let Some(part) = found.next_search() {
            if !first {
                tokio::time::sleep(pause).await;
            }
            let before = found.ids.len();
            match self
                .search_as_player(&league, &shop::request(account, part), How::Now)
                .await
            {
                Ok((answer, bearer)) => {
                    found.take(&answer.result, answer.total);
                    for batch in found.ids[before..].chunks(FETCH_BATCH) {
                        batches.push((answer.id.clone(), batch.to_vec(), bearer.clone()));
                    }
                }
                Err(e) if first => return Err(e),
                Err(e) => {
                    stopped = Some(e.to_string());
                    break;
                }
            }
            first = false;
        }
        let mut listings = Vec::new();
        let mut others = 0;
        let mut fetched = 0;
        for (search, ids, bearer) in &batches {
            tokio::time::sleep(pause).await;
            match self.trade.fetch_now(search, ids, bearer.as_ref()).await {
                Ok(results) => {
                    fetched += ids.len() as u64;
                    for r in results {
                        if shop::is_own(&r, account) {
                            listings.push(r);
                        } else {
                            others += 1;
                        }
                    }
                }
                Err(e) => {
                    stopped = Some(e.to_string());
                    break;
                }
            }
        }
        let rates = self.rates(&league).await;
        let listings: Vec<_> = listings
            .into_iter()
            .map(|l| {
                let price = l.listing.price.as_ref().zip(rates.as_ref());
                let ask = price.and_then(|(p, rates)| shop::asked(p, rates));
                (l, ask)
            })
            .collect();
        let divine = rates.as_ref().and_then(|r| {
            let one = Money {
                amount: 1.0,
                currency: "divine".into(),
            };
            shop::exalted(&one, r)
        });
        Ok(ShopQuote {
            league,
            divine,
            total: found.total,
            missing: found.total.saturating_sub(fetched),
            listings,
            others,
            stopped,
        })
    }

    /// What the user sold lately, by the trade site's own history
    /// ([`pricer_core::sales`]): one request, with their session.
    pub async fn sales(&self, session: &Session) -> Result<SalesQuote, NetError> {
        let league = self.league().await?;
        // The rates first, as for a price: without them one of the few
        // readings there are would be spent on sales with no value.
        let rates = self
            .rates(&league)
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        let answer = self.trade.sales_history(&league, session).await?;
        let (sales, unread) =
            pricer_core::sales::read(&answer).map_err(|message| NetError::Unexpected {
                service: trade::SERVICE,
                message,
            })?;
        if unread > 0 {
            tracing::warn!(unread, "some sales in the history couldn't be read");
        }
        let sales = sales
            .into_iter()
            .map(|sale| {
                let ask = shop::exalted(&sale.price, &rates);
                (sale, ask)
            })
            .collect();
        Ok(SalesQuote {
            league,
            sales,
            unread,
            rates,
        })
    }

    /// What one of the user's own listings is worth today, by the check the
    /// hotkey makes ([`Self::check`]), without the user's own listings; and
    /// its search's page. `None` when nothing says (nothing like it on
    /// sale, or an item the app can't read).
    pub async fn shop_worth(
        &self,
        listing: &FetchResult,
    ) -> Result<(Option<shop::Worth>, Option<String>), NetError> {
        let Some(item) = shop::parsed(&listing.item) else {
            return Ok((None, None));
        };
        // The rates first, as for a gem: without them the listings couldn't
        // be read, and the search would be spent for nothing.
        let league = self.league().await?;
        let rates = self
            .rates(&league)
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        Ok(match self.check_beside(&item, Some(listing)).await? {
            Check::Ninja(q) => {
                let price = q.stack.as_ref().unwrap_or(&q.each);
                let worth = shop::Worth::from_ninja(price, q.price.thin().is_some(), &rates);
                (worth, None)
            }
            Check::Trade(q) => (
                shop::Worth::from_summary(&q.summary, &rates),
                Some(q.url.clone()),
            ),
        })
    }

    /// What an item the crafting advisor made up would sell for, by the
    /// check the hotkey makes. Only while the limits leave room for a whole
    /// check besides, as the upgrade watch: the player is about to press the
    /// price check key, and must not wait for the advisor's own questions.
    /// `None`: nothing like it is on sale.
    pub async fn craft_worth(&self, item: &ParsedItem) -> Result<Option<shop::Worth>, NetError> {
        self.check_room()?;
        let rates = self
            .current_rates()
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        Ok(match self.check(item).await? {
            Check::Ninja(q) => shop::Worth::from_ninja(&q.each, q.price.thin().is_some(), &rates),
            Check::Trade(q) => shop::Worth::from_summary(&q.summary, &rates),
        })
    }

    /// What an item with every modifier of `item` costs to buy, for "Make an
    /// item" to set beside making it. Its own search, not the hotkey's: that
    /// one leaves out all but the mods a price hangs on, and here each was
    /// asked for by the player. `None`: nobody sells one. Only into room the
    /// limits have to spare, as [`Self::craft_worth`].
    pub async fn buy_worth(&self, item: &ParsedItem) -> Result<Option<shop::Worth>, NetError> {
        self.check_room()?;
        let rates = self
            .current_rates()
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        let mut plan = self.plan(item).await;
        plan.select(pricer_core::quick::Selection::All);
        let quote = self.search(plan).await?;
        // Found only by leaving a modifier out: not the item asked for.
        if !quote.dropped.is_empty() {
            return Ok(None);
        }
        Ok(shop::Worth::from_summary(&quote.summary, &rates))
    }

    /// What each of these currencies costs in Exalted Orbs, those that
    /// poe.ninja prices (its overviews, each kept an hour), and the rates.
    /// An error when nothing could be priced at all.
    pub async fn exalted_prices(
        &self,
        names: &[String],
    ) -> Result<(HashMap<String, f64>, Rates), NetError> {
        let rates = self
            .current_rates()
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        let prices = self.socketable_prices(names).await;
        let mut out: HashMap<String, f64> = names
            .iter()
            .zip(prices)
            .filter_map(|(name, price)| Some((name.clone(), shop::exalted(&price?, &rates)?)))
            .collect();
        // What everything is counted in; it may be missing from the list it
        // is the unit of.
        out.insert("Exalted Orb".into(), 1.0);
        Ok((out, rates))
    }

    /// The trade site's item list, for a free-form search's unique's base.
    pub async fn trade_item_list(
        &self,
    ) -> Result<pricer_core::free_search::TradeItemList, NetError> {
        self.trade.item_list().await
    }

    /// [`Self::seen`], read from the kept file the first time.
    fn seen_loaded(&self) -> SeenRares<'_> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.is_none() {
            let kept = self.observed.as_ref().and_then(|dir| {
                use std::io::{Read as _, Seek as _, SeekFrom};
                let path = dir.join(pricer_core::backtest::OBSERVED_FILE);
                let mut file = std::fs::File::open(path).ok()?;
                let from = file.metadata().ok()?.len().saturating_sub(SEEN_BYTES);
                file.seek(SeekFrom::Start(from)).ok()?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).ok()?;
                // The first line may be cut: it doesn't read, as any other
                // that doesn't.
                Some(
                    String::from_utf8_lossy(&bytes)
                        .lines()
                        .filter_map(|l| serde_json::from_str(l).ok())
                        .collect(),
                )
            });
            *seen = Some(kept.unwrap_or_default());
        }
        SeenRares(seen)
    }

    /// Every rare the app's own searches saw on sale in the last days, each
    /// at its latest price: the ordinary price checks' too. It asks the trade
    /// site for nothing.
    pub async fn listings_seen(&self) -> Vec<pricer_core::craft::listings::Listed> {
        let (Ok(league), Some(rates)) = (self.league().await, self.current_rates().await) else {
            return Vec::new();
        };
        let now = unix_now();
        let mut seen = self.seen_loaded();
        let fresh = |e: &pricer_core::backtest::Entry| match e.seen_at {
            Some(at) => now.saturating_sub(at) < SEEN_FOR,
            // Kept before the time was noted: when it was listed is the
            // nearest thing known.
            None => {
                let listed = e.result.listing.indexed.as_deref();
                price::listing_age(listed, SystemTime::now())
                    .is_some_and(|age| age.as_secs() < SEEN_FOR)
            }
        };
        seen.retain(fresh);
        let mut latest = HashMap::new();
        for e in seen.iter() {
            if e.league.as_ref().is_some_and(|l| *l != league) {
                continue;
            }
            let price = e.result.listing.price.as_ref();
            if let Some(exalted) = price.and_then(|p| shop::asked(p, &rates)) {
                latest.insert(
                    e.result.id.as_str(),
                    pricer_core::craft::listings::Listed {
                        id: e.result.id.clone(),
                        category: e.category.clone(),
                        item: e.result.item.clone(),
                        exalted,
                    },
                );
            }
        }
        let mut out: Vec<_> = latest.into_values().collect();
        // The same order every time, for the same advice every time.
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Whether the trade site had few enough requests lately for the next to
    /// follow at once ([`trade::BACKGROUND_REQUESTS`], everyone's counted).
    pub fn quiet(&self) -> bool {
        self.watch_room().is_ok()
    }

    /// Keeps the rare listings a check fetched, for the backtest
    /// (`poe2-pricer backtest run --sample <cache>/backtest/observed`): a
    /// sample that grows from the user's own checks and costs the trade
    /// site nothing more. The site penalised a collector that fetched more
    /// than about 20 times in a few minutes (2026-12-19), so this passive
    /// way is the only one with no risk to the user's limits. Best effort:
    /// a failure to write is logged and the check goes on.
    fn observe(
        &self,
        league: &str,
        plan: &QueryPlan,
        results: &[FetchResult],
        rates: Option<&Rates>,
    ) {
        let Some(category) = plan.category.as_deref() else {
            return;
        };
        let rares: Vec<pricer_core::backtest::Entry> = results
            .iter()
            .filter(|r| r.item.rarity.as_deref() == Some("Rare") && r.listing.price.is_some())
            .map(|r| pricer_core::backtest::Entry {
                category: category.to_owned(),
                result: r.clone(),
                seen_at: Some(unix_now()),
                league: Some(league.to_owned()),
            })
            .collect();
        if rares.is_empty() {
            return;
        }
        // The file is read first where there is one, or it would never be.
        self.seen_loaded().extend(rares.iter().cloned());
        let Some(dir) = &self.observed else { return };
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let path = dir.join(pricer_core::backtest::OBSERVED_FILE);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > OBSERVED_MAX_BYTES) {
                return Ok(());
            }
            let mut text = String::new();
            for entry in &rares {
                text.push_str(&serde_json::to_string(entry)?);
                text.push('\n');
            }
            use std::io::Write as _;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?
                .write_all(text.as_bytes())?;
            // The latest rates and time: a replay converts every price with
            // them (rates move slowly against a sample's spread of prices).
            let meta = pricer_core::backtest::Sample {
                league: league.to_owned(),
                taken_at: unix_now(),
                rates: rates.cloned(),
                entries: Vec::new(),
                done: Vec::new(),
            };
            std::fs::write(
                dir.join(pricer_core::backtest::SAMPLE_FILE),
                serde_json::to_vec(&meta)?,
            )
        };
        if let Err(e) = write() {
            tracing::warn!(error = %e, "could not keep the listings for the backtest");
        }
    }

    /// The bulk exchange's offers for a stackable: one request, sent only
    /// when asked for (the overlay's button, `check --bulk`).
    /// `minimum`: only sellers with at least this many in stock (EE2's
    /// stack-size filter).
    pub async fn bulk(
        &self,
        item: &ParsedItem,
        minimum: Option<u32>,
    ) -> Result<BulkQuote, NetError> {
        let name = match route(item) {
            Route::Exchange { name, .. } => name,
            _ => item.name.clone(),
        };
        let league = self.league().await?;
        let tags = self.trade.trade_tags().await?;
        let want = tags
            .id_for(&name)
            .ok_or_else(|| NetError::NotExchanged { name: name.clone() })?
            .to_owned();
        let request = bulk::request(
            &want,
            self.config.listing_status,
            minimum.filter(|&m| m > 0),
        );
        let response = self.trade.exchange(&league, &request).await?;
        Ok(BulkQuote {
            url: trade::exchange_page_url(&league, &response.id),
            book: bulk::summarize(&response, &want, SystemTime::now()),
            league,
        })
    }

    /// poe.ninja's id of the trade league: `None` if it doesn't track it
    /// (as its league list says now: asked again next time), an error if
    /// it couldn't be asked (down, its budget spent). An id found is kept.
    async fn ninja_league(&self, league: &str) -> Result<Option<String>, NetError> {
        if let Some((trade_league, id)) = self.ninja_league.lock().unwrap().clone()
            && trade_league == league
        {
            return Ok(Some(id));
        }
        match self.ninja.league_for(league).await {
            Ok(found) => {
                let id = found.map(|l| l.id);
                if let Some(id) = &id {
                    *self.ninja_league.lock().unwrap() = Some((league.to_owned(), id.clone()));
                }
                Ok(id)
            }
            Err(e) => {
                tracing::warn!(error = %e, "poe.ninja leagues unavailable");
                Err(e)
            }
        }
    }

    /// A "Market at a glance" tab: one poe.ninja request at most (answers are
    /// kept an hour), plus the Currency overview for the rates.
    pub async fn market(&self, tab: &'static market::Tab) -> Result<MarketQuote, NetError> {
        let league = self.league().await?;
        let ninja_league =
            self.ninja_league(&league)
                .await?
                .ok_or_else(|| NetError::NoNinjaLeague {
                    league: league.clone(),
                })?;
        if tab.kind == kalguuran::KIND {
            return self.reward_market(tab, league, ninja_league).await;
        }
        let overview = self.ninja.exchange(&ninja_league, tab.kind).await?;
        let rates = self.rates_for(&ninja_league).await;
        Ok(MarketQuote {
            board: market::board(
                &overview.value,
                rates.as_ref(),
                &self.config.display_currency,
            ),
            key_rates: rates.as_ref().map(market::KeyRates::of),
            age: overview.age(),
            league: ninja_league,
            tab,
            rewards: None,
        })
    }

    /// The Runeshape rewards' tab: the poe.ninja overviews that list them
    /// (each kept an hour and shared with its own tab, so seven requests at
    /// most and usually fewer), and the gems' prices kept so far. No trade
    /// request.
    async fn reward_market(
        &self,
        tab: &'static market::Tab,
        league: String,
        ninja_league: String,
    ) -> Result<MarketQuote, NetError> {
        let rates = self
            .rates_for(&ninja_league)
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        let scan = std::fs::read_to_string(&self.gem_scan)
            .map(|json| kalguuran::Scan::from_json(&json))
            .unwrap_or_default();
        // Without it only its two gems are missing (or the scan's), so the
        // rest are still shown.
        let ninja = self
            .ninja
            .exchange(&ninja_league, kalguuran::NINJA_KIND)
            .await
            .ok();
        let gems = kalguuran::board(
            &scan,
            &league,
            ninja.as_ref().map(|o| &o.value),
            &rates,
            &self.config.display_currency,
        );
        let mut age = (scan.league == league)
            .then(|| scan.prices.values().map(|p| p.at).min())
            .flatten()
            .map_or(Duration::ZERO, |at| {
                Duration::from_secs(unix_now().saturating_sub(at))
            });
        // One at a time, as the tabs are asked for. A category that fails
        // costs only its own rewards, and the tab says which are missing.
        let mut overviews = Vec::new();
        for kind in runeshape::ninja_kinds() {
            let answer = self.ninja.exchange(&ninja_league, kind).await;
            match &answer {
                Ok(o) => age = age.max(o.age()),
                Err(e) => {
                    tracing::info!(error = %e, kind, "rewards of this kind are missing");
                }
            }
            overviews.push((kind, answer.ok()));
        }
        let overviews: Vec<_> = overviews
            .iter()
            .map(|(kind, o)| (*kind, o.as_ref().map(|o| &o.value)))
            .collect();
        let (board, status) =
            runeshape::board(&overviews, gems, &rates, &self.config.display_currency);
        Ok(MarketQuote {
            board,
            key_rates: Some(market::KeyRates::of(&rates)),
            age,
            league: ninja_league,
            tab,
            rewards: Some(status),
        })
    }

    /// Looks up one Kalguuran gem on the trade site: one search, `pause`,
    /// then one fetch of the cheapest ten.
    /// The price is `None` for a gem poe.ninja lists: nothing is sent to
    /// the trade site for it. The league it is of comes with it.
    pub async fn price_gem(
        &self,
        name: &str,
        pause: Duration,
    ) -> Result<(String, Option<kalguuran::GemPrice>), NetError> {
        let league = self.league().await?;
        // The rates first: without them the listings couldn't be read, and
        // the search would be spent for nothing.
        let no_rates = || NetError::NotReady("no currency rates from poe.ninja yet".into());
        let ninja_league = self.ninja_league(&league).await?.ok_or_else(no_rates)?;
        let rates = self.rates_for(&ninja_league).await.ok_or_else(no_rates)?;
        if let Ok(o) = self
            .ninja
            .exchange(&ninja_league, kalguuran::NINJA_KIND)
            .await
            && price::exchange_price(&o.value, name).is_some()
        {
            return Ok((league, None));
        }
        self.watch_room()?;
        // The site takes only its own spelling, and the game's tables have
        // two for some ("Fragments Of The Past" / "of the Past"). Its list
        // is kept a day; without it, the gem's own name is tried.
        let refused = self
            .items_refused
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < ITEMS_RETRY);
        let mut spelled = name.to_owned();
        if !refused {
            match self.trade.item_list().await {
                Ok(list) => spelled = list.base(name).unwrap_or(spelled),
                Err(e) => {
                    tracing::info!(error = %e, "no item list; gems are searched by their own names");
                    *self.items_refused.lock().unwrap() = Some(std::time::Instant::now());
                }
            }
        }
        let request = kalguuran::search_request(&spelled);
        let (found, bearer) = self.search_as_player(&league, &request, How::Kept).await?;
        let listings = if found.result.is_empty() {
            Vec::new()
        } else {
            tokio::time::sleep(pause).await;
            let ids = &found.result[..found.result.len().min(FETCH_BATCH)];
            self.trade
                .fetch_signed_in(&found.id, ids, bearer.as_ref())
                .await?
        };
        let price = kalguuran::price(&listings, found.total, &rates, unix_now());
        Ok((league, Some(price)))
    }

    /// The trade site's page for one listing the Trader found: a search for
    /// just that listing ([`trader::listing_search`]), and its page. One
    /// search per click.
    pub async fn listing_page(&self, result: &FetchResult) -> Result<String, NetError> {
        let league = self.league().await?;
        let (found, _) = self
            .search_as_player(&league, &trader::listing_search(result), How::Kept)
            .await?;
        Ok(trade::search_page_url(&league, &found.id))
    }

    /// "Travel to Hideout" on `result`, an instant-buyout listing any
    /// window found (a price check's, the Trader's, the optimizer's): the
    /// listing found again with the user's session for its token, then the
    /// site's whisper endpoint pressed with it ([`pricer_core::hideout`]).
    /// At most one search, one fetch and one press per click; `anyway` is
    /// the user's second press of a listing the site said is in demand.
    ///
    /// The session goes only to the real trade site (rule 7): with the
    /// searches at a stand-in, only a run whose live socket is a stand-in
    /// too (a scripted run, with a made-up session) may send it there.
    pub async fn travel_to_hideout(
        &self,
        result: &FetchResult,
        session: &crate::live::Session,
        anyway: bool,
    ) -> Result<pricer_core::hideout::Outcome, NetError> {
        if !is_real(self.trade.base()) && is_real(&self.live_base) {
            return Err(NetError::NotReady(
                "Travel to Hideout needs the real trade site, not a stand-in".into(),
            ));
        }
        if !pricer_core::hideout::can_travel(result) {
            return Err(NetError::NotReady(
                "only instant-buyout listings can be travelled to".into(),
            ));
        }
        let league = self.league().await?;
        use pricer_core::hideout::{Lookup, Outcome};
        let token = match self.trade.hideout_token(&league, result, session).await? {
            Lookup::Token(token) => token,
            Lookup::NoToken => return Ok(Outcome::NoToken),
            Lookup::Gone => return Ok(Outcome::Gone),
        };
        let answer = self.trade.travel(&token, anyway, session).await?;
        Ok(Outcome::of(answer, anyway))
    }

    /// The Trader's "Find best" for one slot: PoB's weighted search (`query`,
    /// as the `pob-calc` helper made it) sent to the trade site, its least
    /// weight moved as PoB moves it when too few or too many match (at most
    /// [`trader::MAX_SEARCHES`] searches), then up to `want` listings
    /// fetched, ten at a time, best first. A fetch that fails after the
    /// first ends the fetching, keeping what was found.
    ///
    /// `bearer` is the user's GGG sign-in (with `account:trade`): the real
    /// site refuses a weighted search from anyone else, so there it is
    /// needed, and sent with these searches and fetches only. A stand-in
    /// never gets it (unless [`Self::with_sign_in_anywhere`]).
    pub async fn trader_search(
        &self,
        query: &serde_json::Value,
        want: usize,
        bearer: Option<&trade::Bearer>,
    ) -> Result<TraderFound, NetError> {
        if trader::search_body(query).is_none() {
            return Err(NetError::Unexpected {
                service: "Path of Building",
                message: "its search has no weighted mods".into(),
            });
        }
        let real = self.trades_on_the_real_site();
        if real && bearer.is_none() {
            return Err(NetError::NotReady(TRADER_SIGN_IN.into()));
        }
        let bearer = bearer.filter(|_| real || self.sign_in_anywhere);
        let league = self.league().await?;
        let want = want.clamp(1, trader::MAX_LISTINGS);
        let sent_before = self.trade.requests_sent();
        // As many of PoB's mods as the site takes: fewer after it said too
        // complex (and remembered for the next).
        let start = if bearer.is_some() {
            usize::MAX
        } else {
            trader::START_MODS
        };
        let told = *self.trader_mods.lock().unwrap();
        let mut keep = told.unwrap_or(start).min(trader::mod_count(query));
        let mut query = trader::trimmed(query, keep);
        let full = query.clone();
        let mut done = 0;
        let mut note = None;
        // A capped search's best ten, kept to fill a later search's few.
        let mut earlier: Vec<FetchResult> = Vec::new();
        let mut last: Option<pricer_core::trade::SearchResult> = None;
        let found = loop {
            let body = trader::search_body(&query).ok_or_else(|| NetError::Unexpected {
                service: "Path of Building",
                message: "its search has no weighted mods".into(),
            })?;
            let found = match self.trade.search_sparing(&league, &body, bearer).await {
                Ok(found) => found,
                Err(e) if e.too_complex() && done + 1 < trader::MAX_SEARCHES => {
                    done += 1;
                    let Some(fewer) = trader::fewer_mods(keep) else {
                        return Err(NetError::Unexpected {
                            service: "the trade site",
                            message: format!(
                                "it found the search too complex even with {keep} mods"
                            ),
                        });
                    };
                    tracing::info!(
                        from = keep,
                        to = fewer,
                        "the weighted search was too complex"
                    );
                    keep = fewer;
                    *self.trader_mods.lock().unwrap() = Some(fewer);
                    let min = trader::min_weight(&query);
                    query = trader::with_min_weight(&trader::trimmed(&full, keep), min);
                    continue;
                }
                // An earlier search's answer is still worth fetching.
                Err(e) if last.is_some() => {
                    tracing::warn!(error = %e, "a weight-moved search failed; using the one before");
                    note = Some(format!("not searched again: {e}"));
                    break last.take().expect("checked");
                }
                Err(e) => return Err(e),
            };
            done += 1;
            let min = trader::min_weight(&query);
            match trader::after_search(found.total, want, min, done) {
                trader::Next::Fetch => break found,
                trader::Next::Lower(min) => {
                    query = trader::with_min_weight(&query, min);
                    last = Some(found);
                }
                trader::Next::Raise => {
                    let first = &found.result[..found.result.len().min(FETCH_BATCH)];
                    let best = self.trade.fetch_sparing(&found.id, first, bearer).await?;
                    let top = best
                        .iter()
                        .filter_map(|r| trader::listed_weight(&r.item))
                        .fold(f64::NAN, f64::max);
                    if top.is_nan() {
                        break found;
                    }
                    earlier = best;
                    query = trader::with_min_weight(&query, trader::raised_min(min, top));
                    last = Some(found);
                }
            }
        };
        let ids = &found.result[..found.result.len().min(want)];
        let mut results: Vec<FetchResult> = Vec::new();
        for (i, batch) in ids.chunks(FETCH_BATCH).enumerate() {
            match self.trade.fetch_sparing(&found.id, batch, bearer).await {
                Ok(more) => results.extend(more),
                Err(e) if i == 0 && earlier.is_empty() => return Err(e),
                Err(e) => {
                    tracing::warn!(error = %e, "a later fetch failed; showing what was found");
                    note.get_or_insert_with(|| format!("some listings couldn't be loaded: {e}"));
                    break;
                }
            }
        }
        // Too few in the last search: the capped one's best fill in.
        for r in earlier {
            if results.len() >= want {
                break;
            }
            if !results.iter().any(|f| f.id == r.id) {
                results.push(r);
            }
        }
        tracing::info!(
            requests = self.trade.requests_sent() - sent_before,
            searches = done,
            listings = results.len(),
            total = found.total,
            "trader search"
        );
        let rates = self.rates(&league).await;
        Ok(TraderFound {
            url: trade::search_page_url(&league, &found.id),
            league,
            search_id: found.id,
            total: found.total,
            searches: done,
            results,
            note,
            rates,
        })
    }

    /// The upgrade watch's search: one, never a second. `query` is PoB's
    /// weighted query (`bearer` as for [`Self::trader_search`]) or a unique's
    /// (`unique`: with the sign-in only as [`Self::unique_listings`] has it).
    ///
    /// Nobody waits for it, so it only goes while a price check pressed right
    /// after would still find the limits free ([`trade::CHECK_SEARCHES`],
    /// [`trade::CHECK_FETCHES`]); else [`NetError::RateLimited`], with nothing sent.
    ///
    /// A search the site calls too complex isn't sent again smaller at once,
    /// as a "Find best" does: that it takes fewer mods is remembered (for the
    /// Trader too), and the next look asks with those.
    pub async fn watch_search(
        &self,
        query: &serde_json::Value,
        unique: bool,
        bearer: Option<&trade::Bearer>,
    ) -> Result<pricer_core::trade::SearchResult, NetError> {
        let real = self.trades_on_the_real_site();
        if real && !unique && bearer.is_none() {
            return Err(NetError::NotReady(TRADER_SIGN_IN.into()));
        }
        let bearer = bearer.filter(|_| !unique && (real || self.sign_in_anywhere));
        let league = self.league().await?;
        self.watch_room()?;
        if unique {
            let body = trader::unique_search_body(query);
            let found = self.search_as_player(&league, &body, How::Kept).await;
            return match found.map(|(found, _)| found) {
                // As in `unique_listings`: not for sale, no fault.
                Err(NetError::Api { message, .. }) if message.contains("Unknown item") => {
                    Ok(pricer_core::trade::SearchResult::default())
                }
                other => other,
            };
        }
        let start = if bearer.is_some() {
            usize::MAX
        } else {
            trader::START_MODS
        };
        let told = *self.trader_mods.lock().unwrap();
        let keep = told.unwrap_or(start).min(trader::mod_count(query));
        let body = trader::search_body(&trader::trimmed(query, keep)).ok_or_else(|| {
            NetError::Unexpected {
                service: "Path of Building",
                message: "its search has no weighted mods".into(),
            }
        })?;
        let found = self.trade.search_value(&league, &body, bearer).await;
        if let Err(e) = &found
            && e.too_complex()
            && let Some(fewer) = trader::fewer_mods(keep)
        {
            tracing::info!(
                from = keep,
                to = fewer,
                "the upgrade search was too complex"
            );
            *self.trader_mods.lock().unwrap() = Some(fewer);
        }
        found
    }

    /// The listings `ids` (ten at most) of a [`Self::watch_search`], under
    /// the same rule: only into room to spare.
    pub async fn watch_fetch(
        &self,
        search_id: &str,
        ids: &[String],
        unique: bool,
        bearer: Option<&trade::Bearer>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let real = self.trades_on_the_real_site();
        // A unique's search went with the price checks' sign-in, if any.
        let own = if unique {
            self.player_bearer().await
        } else {
            None
        };
        let bearer = bearer
            .filter(|_| !unique && (real || self.sign_in_anywhere))
            .or(own.as_ref());
        self.room_to_spare(trade::Policy::Fetch, trade::CHECK_FETCHES)?;
        self.trade.fetch_signed_in(search_id, ids, bearer).await
    }

    /// One look of the flip finder ([`pricer_core::flips`]), at `now` (unix
    /// seconds): `watch` as it is after it, and how it went. One search and
    /// one fetch, and like the upgrade watch's only into
    /// room to spare; what looks like a flip is then priced as My shop would
    /// ([`Self::shop_worth`]), mostly out of the same answers. The prices to
    /// go by are poe.ninja's overviews, kept an hour as any.
    ///
    /// `own`: the player's shop when known: its listings are no bargains,
    /// and its sales move the price to sell for. `Ok(None)`: nothing was due.
    pub async fn flip_look(
        &self,
        mut watch: flips::Watch,
        spend: &str,
        profit: &str,
        own: Option<&shop::Shop>,
        now: u64,
    ) -> (flips::Watch, Result<Option<FlipLook>, NetError>) {
        let result = self.flip_look_in(&mut watch, spend, profit, own, now).await;
        (watch, result)
    }

    async fn flip_look_in(
        &self,
        watch: &mut flips::Watch,
        spend: &str,
        profit: &str,
        own: Option<&shop::Shop>,
        now: u64,
    ) -> Result<Option<FlipLook>, NetError> {
        let league = self.league().await?;
        // Without the rates no two asking prices compare, so nothing is
        // searched for.
        let no_rates = || NetError::NotReady("no currency rates from poe.ninja yet".into());
        let ninja_league = self.ninja_league(&league).await?.ok_or_else(no_rates)?;
        let rates = self.rates_for(&ninja_league).await.ok_or_else(no_rates)?;
        let limits = flips::Limits::new(spend, profit, &rates).ok_or_else(|| {
            NetError::NotReady("the most to spend and the least profit aren't both set".into())
        })?;
        watch.settle(&format!("{league}|{spend}|{profit}"), now);
        watch.market = Some(flips::Market {
            league: league.clone(),
            rates: rates.clone(),
        });
        // Before poe.ninja is asked for more: no room, no look.
        self.watch_room()?;
        // A category that fails is only not looked for: the rares go on.
        let mut uniques = Vec::new();
        for kind in flips::UNIQUE_KINDS {
            match self.ninja.uniques(&ninja_league, kind).await {
                Ok(o) => uniques.push(o.value),
                Err(e) => tracing::info!(error = %e, kind, "no flips among these"),
            }
        }
        let gems = self
            .ninja
            .exchange(&ninja_league, flips::GEM_KIND)
            .await
            .inspect_err(|e| tracing::info!(error = %e, "no flips among the gems"))
            .ok();
        let targets = flips::targets(&uniques, gems.as_ref().map(|o| &o.value), &rates, limits);
        let Some(look) = watch.next(&targets, now) else {
            return Ok(None);
        };
        // From here on it counts, whatever the site answers: a search it
        // refuses must not be the next one too.
        watch.tried(&look, now);
        let rules = flips::Rules {
            limits,
            own: own.map(|s| s.account.as_str()),
            rates: &rates,
            display: &self.config.display_currency,
            now,
        };
        // Another league's sales say nothing of this one's.
        let lean = own
            .filter(|s| s.league == league)
            .map_or(1.0, shop::Shop::leaning);
        let bearer;
        let found = match &look {
            flips::Look::Hunt(hunt) => {
                let body = watch.search(hunt, limits.spend);
                match self.search_as_player(&league, &body, How::Now).await {
                    // Not sent again smaller at once: a look is one search.
                    Err(e) if e.too_complex() && watch.too_complex(hunt, now) => {
                        tracing::info!(
                            kind = hunt.category,
                            "too complex a hunt; the next has fewer mods"
                        );
                        return Ok(Some(FlipLook {
                            what: FlipKind::Hunt(hunt.category),
                            new: false,
                            total: 0,
                            fetched: 0,
                            level: watch.level(hunt),
                            ask: None,
                            read: Vec::new(),
                        }));
                    }
                    other => {
                        let (found, signed) = other?;
                        bearer = signed;
                        found
                    }
                }
            }
            flips::Look::Named(target) => {
                let search = target.search();
                let (found, signed) = self.search_as_player(&league, &search, How::Now).await?;
                bearer = signed;
                found
            }
            flips::Look::Rare(c) => {
                let stats = self.trade.stat_list().await.ok();
                let Some((item, _)) = flips::rating(&c.listing.item) else {
                    return Ok(None);
                };
                // Its best mods, whatever the player's own checks search
                // by, among what can be bought at once: the same sellers
                // it would stand beside.
                let mut options = QueryOptions::from_config(&self.config, stats.as_ref());
                options.quick_mods = true;
                options.collapse_listings = true;
                options.listing_status = ListingStatus::Securable;
                // Kept a few minutes, as a price check's: with the usual
                // settings this is the search My shop's price begins with
                // (`flip_priced`), which then costs none of its own.
                let mut plan = query::build(&item, &options);
                bearer = self.player_bearer().await;
                let request = plan.fitted(self.search_limit(bearer.is_some())).request;
                let found = self
                    .trade
                    .search_signed_in(&league, &request, bearer.as_ref())
                    .await;
                found.map_err(|e| skipped(c, e))?
            }
        };
        let ids = match &look {
            flips::Look::Hunt(_) => watch.unrated(&found.result, FETCH_BATCH),
            _ => found.result.iter().take(FETCH_BATCH).cloned().collect(),
        };
        let listings = match &look {
            _ if ids.is_empty() => Vec::new(),
            flips::Look::Rare(_) => {
                let bearer = bearer.as_ref();
                self.trade.fetch_signed_in(&found.id, &ids, bearer).await?
            }
            _ => {
                let bearer = bearer.as_ref();
                self.trade.fetch_now(&found.id, &ids, bearer).await?
            }
        };
        let url = trade::search_page_url(&league, &found.id);
        let price = |l: &pricer_core::trade::FetchResult| {
            l.listing.price.as_ref().map(|p| Money {
                amount: p.amount,
                currency: p.currency.clone(),
            })
        };
        let read = listings
            .iter()
            .map(|l| FlipRead {
                ask: price(l),
                rating: flips::rating(&l.item).map(|(_, r)| r),
            })
            .collect();
        let (mut level, mut ask) = (0, None);
        let (what, new) = match &look {
            flips::Look::Hunt(hunt) => {
                level = watch.level(hunt);
                let hunted = flips::Hunted {
                    listings: &listings,
                    cheapest: found.result.starts_with(&ids),
                    total: found.total,
                };
                let picked = watch.hunted(hunt, &hunted, &rules);
                tracing::info!(
                    kind = hunt.category,
                    level,
                    total = found.total,
                    rated = listings.len(),
                    picked,
                    "looked for cheap rares"
                );
                (FlipKind::Hunt(hunt.category), false)
            }
            flips::Look::Named(target) => {
                let find = flips::judge(target, &listings, found.total, &rules, &url);
                let find = self.flip_priced(find, lean, &rules).await?;
                tracing::info!(name = target.name, flip = find.is_some(), "priced a flip");
                (
                    FlipKind::Priced(target.name.clone()),
                    watch.found(&look, find, now),
                )
            }
            flips::Look::Rare(c) => {
                ask = price(&c.listing);
                let find = flips::judge_rare(c, &listings, found.total, &rules, &url);
                let find = match self.flip_priced(find, lean, &rules).await {
                    // Only no room now: its turn comes again, and what was
                    // asked already is still kept then.
                    Err(e @ (NetError::RateLimited { .. } | NetError::Penalized { .. })) => {
                        watch.again(&look);
                        return Err(e);
                    }
                    other => other.map_err(|e| skipped(c, e))?,
                };
                let name = flips::title(&c.listing.item);
                tracing::info!(
                    name,
                    rating = c.rating,
                    alike = found.total,
                    flip = find.is_some(),
                    "priced a rare as a flip"
                );
                (FlipKind::Priced(name), watch.found(&look, find, now))
            }
        };
        Ok(Some(FlipLook {
            what,
            new,
            total: found.total,
            fetched: listings.len(),
            level,
            ask,
            read,
        }))
    }

    /// A would-be flip with the price My shop would give it, asked the way
    /// My shop asks it, so that the two never name different prices for one
    /// item (Ches, 2026-12-27). Its seller's listings are left out, as the
    /// player's own will be once they have it. A unique or a gem is priced
    /// by poe.ninja there, which costs no trade request; a rare a search and
    /// two fetches at most in practice, as it has several others like it,
    /// and finds are few: that isn't asked for room apart, or the look
    /// already spent on it would be lost.
    async fn flip_priced(
        &self,
        find: Option<flips::Find>,
        lean: f64,
        rules: &flips::Rules<'_>,
    ) -> Result<Option<flips::Find>, NetError> {
        let Some(find) = find else {
            return Ok(None);
        };
        let (worth, _) = self.shop_worth(&find.listing).await?;
        let name = find.name.clone();
        let priced = find.sold_as_shop_says(worth.as_ref(), lean, rules);
        if priced.is_none() {
            tracing::info!(name, ?worth, "no flip at My shop's price");
        }
        Ok(priced)
    }

    /// Currency worth flipping on the game's exchange
    /// ([`pricer_core::currency_flips`]), among what costs no more than
    /// `spend` (`5 divine`; not set: anything). All of it poe.ninja's
    /// answers, kept an hour as any: no trade request.
    pub async fn currency_flips(&self, spend: &str) -> Result<CurrencyQuote, NetError> {
        let league = self.league().await?;
        let ninja_league =
            self.ninja_league(&league)
                .await?
                .ok_or_else(|| NetError::NoNinjaLeague {
                    league: league.clone(),
                })?;
        let mut overviews = Vec::new();
        for kind in currency_flips::KINDS {
            overviews.push((kind, self.ninja.exchange(&ninja_league, kind).await?));
        }
        let rates = self
            .rates_for(&ninja_league)
            .await
            .ok_or_else(|| NetError::NotReady("no currency rates from poe.ninja yet".into()))?;
        let spend = pricer_core::upgrade_watch::Budget::parse(spend)
            .and_then(|b| rates.to_primary(b.0.amount, &b.0.currency));
        let listed: Vec<_> = overviews.iter().map(|(k, o)| (*k, &o.value)).collect();
        let mut age = overviews.iter().map(|(_, o)| o.age()).max();
        let mut details = Vec::new();
        let mut failed = None;
        for ask in currency_flips::asks(&listed, spend) {
            match self
                .ninja
                .exchange_item(&ninja_league, ask.kind, &ask.details_id)
                .await
            {
                Ok(d) => {
                    age = age.max(Some(d.age()));
                    details.push(d.value);
                }
                Err(e) => {
                    tracing::info!(error = %e, item = ask.details_id, "no markets for this");
                    failed = Some(e);
                }
            }
        }
        // One page missing only leaves its item out; with none at all, an
        // empty list would read as "nothing to flip".
        match failed {
            Some(e) if details.is_empty() => Err(e),
            _ => Ok(CurrencyQuote {
                flips: currency_flips::find(&details, &rates).within(spend, &rates),
                age: age.unwrap_or_default(),
            }),
        }
    }

    /// What the item `id` of a poe.ninja category (`kind`) cost and how much
    /// of it was traded, day by day ([`pricer_core::price_history`]). Two
    /// pages of poe.ninja's at most, each kept an hour; no trade request.
    pub async fn price_history(&self, kind: &str, id: &str) -> Result<HistoryQuote, NetError> {
        let league = self.league().await?;
        let ninja_league =
            self.ninja_league(&league)
                .await?
                .ok_or_else(|| NetError::NoNinjaLeague {
                    league: league.clone(),
                })?;
        // Its page goes by another id than the item does. The overview is
        // the board the item was picked from, so it is nearly always kept.
        let overview = self.ninja.exchange(&ninja_league, kind).await?;
        let item = overview
            .value
            .items
            .iter()
            .chain(&overview.value.core.items)
            .find(|i| i.id == id && !i.details_id.is_empty())
            .cloned()
            .ok_or_else(|| NetError::NotReady("poe.ninja keeps no history of this".into()))?;
        let page = self
            .ninja
            .exchange_item(&ninja_league, kind, &item.details_id)
            .await?;
        // What the other currencies were worth on each day. Without it the
        // prices are still right; only the amounts of past days are left out.
        let divine = if id == "divine" {
            Some(page.value.clone())
        } else {
            self.ninja
                .exchange_item(&ninja_league, "Currency", "divine-orb")
                .await
                .inspect_err(|e| tracing::info!(error = %e, "no history of the divine"))
                .ok()
                .map(|d| d.value)
        };
        Ok(HistoryQuote {
            league: ninja_league,
            age: page.age(),
            history: PriceHistory::of(&item, &page.value, divine.as_ref()),
        })
    }

    /// Whether a [`Self::watch_search`] could go now, and its fetch: both,
    /// as a search whose listings can't be fetched is spent for nothing.
    ///
    /// For what the app looks up by itself: it goes last, at one pace for all
    /// of it ([`HttpTradeClient::background_turn`]).
    pub fn watch_room(&self) -> Result<(), NetError> {
        self.trade.background_turn()
    }

    /// Whether what the player set going in a window (the crafting advisor's
    /// prices) could go now and leave a price check's room. Not at the
    /// background's pace: they are waiting for it.
    fn check_room(&self) -> Result<(), NetError> {
        self.room_to_spare(trade::Policy::Search, trade::CHECK_SEARCHES)?;
        self.room_to_spare(trade::Policy::Fetch, trade::CHECK_FETCHES)
    }

    fn room_to_spare(&self, policy: trade::Policy, keep: u32) -> Result<(), NetError> {
        let retry_in = self.trade.spare_wait(policy, keep);
        if retry_in.is_zero() {
            Ok(())
        } else {
            Err(NetError::RateLimited { retry_in })
        }
    }

    /// A unique's listings for the Trader (`query`: [`trader::unique_query`]):
    /// one search and one fetch, the cheapest `want` of them (ten at most).
    ///
    /// It doesn't need the sign-in, as a weighted search does, but goes with
    /// it when price checks do (Ches, 2026-12-30).
    pub async fn unique_listings(
        &self,
        query: &serde_json::Value,
        want: usize,
    ) -> Result<TraderFound, NetError> {
        let league = self.league().await?;
        let body = trader::unique_search_body(query);
        let searched = self.search_as_player(&league, &body, How::Sparing).await;
        let (found, bearer) = match searched {
            Ok(found) => found,
            // PoB can know a unique the site doesn't (yet, or any more):
            // that one isn't for sale; the next may be.
            Err(NetError::Api { message, .. }) if message.contains("Unknown item") => {
                tracing::info!(name = %query["name"], "the trade site doesn't know this unique");
                (pricer_core::trade::SearchResult::default(), None)
            }
            Err(e) => return Err(e),
        };
        let ids = &found.result[..found.result.len().min(want).min(FETCH_BATCH)];
        let results = self
            .trade
            .fetch_sparing(&found.id, ids, bearer.as_ref())
            .await?;
        tracing::info!(
            name = %query["name"],
            listings = results.len(),
            total = found.total,
            "trader unique search"
        );
        let rates = self.rates(&league).await;
        Ok(TraderFound {
            url: trade::search_page_url(&league, &found.id),
            league,
            search_id: found.id,
            total: found.total,
            searches: 1,
            results,
            note: None,
            rates,
        })
    }

    /// The rates for the league in play (poe.ninja's currency overview,
    /// kept as every answer is): for a caller putting prices in one
    /// currency, such as the optimizer's budget for bought rares.
    pub async fn current_rates(&self) -> Option<Rates> {
        let league = self.league().await.ok()?;
        self.rates(&league).await
    }

    /// The display rates, from poe.ninja's currency overview for the league.
    async fn rates(&self, league: &str) -> Option<Rates> {
        let ninja_league = self.ninja_league(league).await.ok().flatten()?;
        self.rates_for(&ninja_league).await
    }

    async fn ninja_quote(
        &self,
        ninja_league: &str,
        route: &Route,
        item: &ParsedItem,
    ) -> Result<Option<NinjaQuote>, NetError> {
        let mut found = None;
        match route {
            Route::Exchange { name, types } => {
                for kind in types {
                    let overview = self.ninja.exchange(ninja_league, kind).await?;
                    if let Some(p) = price::exchange_price(&overview.value, name) {
                        found = Some((
                            *kind,
                            p,
                            overview.value.core.primary.clone(),
                            overview.age(),
                        ));
                        break;
                    }
                }
            }
            Route::Unique { name, base, types } => {
                for kind in types {
                    let overview = self.ninja.uniques(ninja_league, kind).await?;
                    if let Some(p) = price::unique_price(
                        &overview.value,
                        name,
                        base.as_deref(),
                        item.flags.corrupted,
                    ) {
                        found = Some((
                            *kind,
                            p,
                            overview.value.core.primary.clone(),
                            overview.age(),
                        ));
                        break;
                    }
                }
            }
            Route::Trade => {}
        }
        let Some((overview, price, primary, age)) = found else {
            return Ok(None);
        };
        let stack_size = item.stack_size.as_ref().map_or(1, |s| s.value.max(1));
        let rates = self.rates_for(ninja_league).await;
        let display = &self.config.display_currency;
        let show = |value: f64| -> Money {
            rates
                .as_ref()
                .and_then(|r| {
                    r.to_primary(value, &primary)
                        .and_then(|v| r.show(v, display))
                })
                .unwrap_or(Money {
                    amount: value,
                    currency: primary.clone(),
                })
        };
        Ok(Some(NinjaQuote {
            league: ninja_league.to_owned(),
            overview,
            each: show(price.value),
            stack: (stack_size > 1).then(|| show(price.value * f64::from(stack_size))),
            stack_size,
            volume: price.volume.map(|amount| Money {
                amount,
                currency: primary.clone(),
            }),
            price,
            age,
        }))
    }

    async fn rates_for(&self, ninja_league: &str) -> Option<Rates> {
        match self.ninja.exchange(ninja_league, "Currency").await {
            Ok(overview) => Rates::from_overview(&overview.value),
            Err(e) => {
                tracing::warn!(error = %e, "no currency rates");
                None
            }
        }
    }
}

/// How many accounts the listings come from.
fn sellers(results: &[FetchResult]) -> usize {
    results
        .iter()
        .map(|r| r.listing.account.name.as_str())
        .collect::<HashSet<_>>()
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// The challenge league found on the trade site is looked up again
    /// after a while, not kept for the Pricer's life: a new league starts
    /// while the overlay runs. Sixth audit, finding 4.
    #[tokio::test]
    async fn the_trade_league_found_is_looked_up_again_later() {
        let trade = MockServer::start().await;
        let leagues = |id: &str| {
            ResponseTemplate::new(200).set_body_raw(
                format!(r#"{{"result":[{{"id":"{id}","text":"{id}"}},{{"id":"Standard","text":"Standard"}}]}}"#),
                "application/json",
            )
        };
        Mock::given(method("GET"))
            .and(path("/api/trade2/data/leagues"))
            .respond_with(leagues("Old League"))
            .up_to_n_times(1)
            .mount(&trade)
            .await;
        let cache = tempfile::tempdir().unwrap();
        let config = Config {
            contact_email: "tester@example.com".into(),
            ..Config::default()
        };
        let endpoints = Endpoints {
            trade: trade.uri(),
            ninja: trade.uri(),
        };
        let pricer = Pricer::new(&config, cache.path(), &endpoints).unwrap();
        assert_eq!(pricer.league().await.unwrap(), "Old League");
        // Two hours on: the trade site's list (kept an hour) and what the
        // Pricer found are both old; the site now lists the new league.
        let two_hours = Duration::from_secs(2 * 60 * 60);
        let disk = DiskCache::new(cache.path().join("trade"));
        let mut kept = disk.get("leagues").unwrap();
        kept.fetched_at -= two_hours;
        disk.put("leagues", &kept).unwrap();
        pricer.age_memos(two_hours);
        Mock::given(method("GET"))
            .and(path("/api/trade2/data/leagues"))
            .respond_with(leagues("New League"))
            .mount(&trade)
            .await;
        assert_eq!(pricer.league().await.unwrap(), "New League");
    }

    /// The Trader's "Open" for a listing searches for that listing alone,
    /// anonymously, and opens that search's page (the site has no page
    /// for one listing).
    #[tokio::test]
    async fn a_listing_s_page_is_a_search_for_it_alone() {
        use wiremock::matchers::{body_partial_json, header_exists};
        let trade = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/trade2/data/leagues"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"result":[{"id":"Standard","text":"Standard"}]}"#,
                "application/json",
            ))
            .mount(&trade)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/trade2/search/poe2/Standard"))
            .and(body_partial_json(serde_json::json!({"query": {
                "type": "Prismatic Ring",
                "filters": {"trade_filters": {"filters": {"account": {"input": "Seller#1"}}}}
            }})))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"id":"One1","total":1,"result":["abc"]}"#,
                "application/json",
            ))
            .expect(1)
            .mount(&trade)
            .await;
        // Never signed in.
        Mock::given(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&trade)
            .await;
        let cache = tempfile::tempdir().unwrap();
        let config = Config {
            contact_email: "tester@example.com".into(),
            ..Config::default()
        };
        let endpoints = Endpoints {
            trade: trade.uri(),
            ninja: trade.uri(),
        };
        let pricer = Pricer::new(&config, cache.path(), &endpoints).unwrap();
        let result: FetchResult = serde_json::from_str(
            r#"{"id":"abc","listing":{"account":{"name":"Seller#1"},
                "price":{"amount":3,"currency":"exalted","type":"~price"}},
                "item":{"rarity":"Rare","name":"Sol Knot","typeLine":"Prismatic Ring",
                "baseType":"Prismatic Ring","ilvl":79}}"#,
        )
        .unwrap();
        assert_eq!(
            pricer.listing_page(&result).await.unwrap(),
            "https://www.pathofexile.com/trade2/search/poe2/Standard/One1"
        );
    }

    /// A free-form search sends the request as written, anonymously with no
    /// sign-in to send, then
    /// fetches only as many as asked (here 12: two fetches, the second of
    /// two), and its answer is summed up like a check's.
    #[tokio::test]
    async fn a_free_search_fetches_only_what_was_asked() {
        use wiremock::matchers::{body_json, header_exists, query_param};
        let trade = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/trade2/data/leagues"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"result":[{"id":"Standard","text":"Standard"}]}"#,
                "application/json",
            ))
            .mount(&trade)
            .await;
        let request = serde_json::json!({
            "query": {"status": {"option": "available"}, "name": "Seske's Spoon",
                      "type": "Crone Knife", "stats": [{"type": "and", "filters": []}]},
            "sort": {"price": "asc"}
        });
        let ids: Vec<String> = (0..30).map(|i| format!("id{i}")).collect();
        Mock::given(method("POST"))
            .and(path("/api/trade2/search/poe2/Standard"))
            .and(body_json(&request))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "Q1", "total": 30, "result": ids})),
            )
            .expect(1)
            .mount(&trade)
            .await;
        let listing = |i: usize| {
            serde_json::json!({"id": format!("id{i}"), "listing": {
                "account": {"name": format!("Seller#{i}")},
                "price": {"amount": i + 1, "currency": "exalted", "type": "~price"}},
                "item": {"rarity": "Unique", "name": "Seske's Spoon", "typeLine": "Crone Knife",
                         "baseType": "Crone Knife", "corrupted": true}})
        };
        let first: Vec<String> = (0..10).map(|i| format!("id{i}")).collect();
        Mock::given(method("GET"))
            .and(path(format!("/api/trade2/fetch/{}", first.join(","))))
            .and(query_param("query", "Q1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"result": (0..10).map(listing).collect::<Vec<_>>()}),
            ))
            .expect(1)
            .mount(&trade)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/trade2/fetch/id10,id11"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"result": (10..12).map(listing).collect::<Vec<_>>()}),
            ))
            .expect(1)
            .mount(&trade)
            .await;
        // Never signed in.
        Mock::given(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&trade)
            .await;
        let cache = tempfile::tempdir().unwrap();
        let config = Config {
            contact_email: "tester@example.com".into(),
            ..Config::default()
        };
        let endpoints = Endpoints {
            trade: trade.uri(),
            ninja: trade.uri(),
        };
        let pricer = Pricer::new(&config, cache.path(), &endpoints).unwrap();
        let quote = pricer.free_search(request.clone(), 12).await.unwrap();
        assert_eq!(quote.fetched, 12);
        assert_eq!(quote.summary.total, 30);
        assert_eq!(quote.summary.listings.len(), 12);
        assert_eq!(quote.summary.listings[0].price.amount, 1.0);
        assert!(quote.summary.listings[0].corrupted);
        assert_eq!(
            quote.url,
            "https://www.pathofexile.com/trade2/search/poe2/Standard/Q1"
        );
    }
}
