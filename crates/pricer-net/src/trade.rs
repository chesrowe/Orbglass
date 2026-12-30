//! The trade site client: leagues, the stat list, search and fetch, and the
//! bulk exchange.
//!
//! These are the endpoints the trade website itself calls; they can change
//! without notice. Everything above talks to them through [`TradeClient`].
//! Every request waits on its policy's [`Limiter`]; a wait over
//! [`MAX_WAIT`] is refused rather than queued, and a 429 blocks the policy
//! (and those the site counts as one with it, [`Policy::shared`]) until its
//! `Retry-After`. Nothing is retried. The limits are kept on disk and read
//! back before each request, so programs sharing a cache folder count each
//! other's requests and blocks.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use pricer_core::hideout::Lookup;
use pricer_core::trade::{
    CurrencyList, ErrorBody, ExchangeRequest, ExchangeResponse, FetchResponse, FetchResult, League,
    LeaguesResponse, SearchResult, TradeRequest, TradeStatList, TradeTags,
};
use reqwest::{Method, StatusCode, Url};
use serde::de::DeserializeOwned;
use tokio::time::Instant;

use crate::cache::{DiskCache, DiskEntry, TtlCache};
use crate::error::NetError;
use crate::http::{self, network};
use crate::live::Session;
use crate::rate_limit::{INITIAL_RULE, Limiter, Rule, Snapshot, parse_retry_after, read_headers};

pub(crate) const SERVICE: &str = "the trade site";

pub const BASE_URL: &str = "https://www.pathofexile.com";

/// Where searches are posted, before the league. Sources disagree between
/// this and `/api/trade2/search/{league}` (EE2); this one matches the
/// website's own URL. `tests/live.rs`'s `probe_search_paths` checks both.
pub const SEARCH_PATH: &[&str] = &["api", "trade2", "search", "poe2"];
pub const FETCH_PATH: &[&str] = &["api", "trade2", "fetch"];
/// "Travel to Hideout" (and the site's direct whisper, which the app never
/// sends): `POST` with a listing's token.
pub const WHISPER_PATH: &[&str] = &["api", "trade2", "whisper"];
/// What the player sold lately, before the league: what the site's own
/// "History" page asks for. Only with the player's session.
pub const HISTORY_PATH: &[&str] = &["api", "trade2", "history", "poe2"];
/// The bulk exchange, before the league (checked live on 2026-12-12; EE2
/// leaves out the `poe2`).
pub const EXCHANGE_PATH: &[&str] = &["api", "trade2", "exchange", "poe2"];
pub const LEAGUES_PATH: &[&str] = &["api", "trade2", "data", "leagues"];
pub const STATS_PATH: &[&str] = &["api", "trade2", "data", "stats"];
pub const STATIC_PATH: &[&str] = &["api", "trade2", "data", "static"];
/// Every base type and unique (`poe2-pricer trade-search` fills a
/// unique's base from it).
pub const ITEMS_PATH: &[&str] = &["api", "trade2", "data", "items"];

/// The longest a request may wait for the rate limit before it is refused.
pub const MAX_WAIT: Duration = Duration::from_secs(10);
/// The most one price check sends (CLAUDE.md, rule 8: three searches, and
/// fetches of ten up to a hundred listings): what everything that isn't a
/// price check leaves free of the site's limits, so that a press of the
/// hotkey always finds room.
pub const CHECK_SEARCHES: u32 = 3;
pub const CHECK_FETCHES: u32 = 10;
/// The pace of everything the app looks up by itself (the flip finder, My
/// shop, the upgrade watch, Kalguuran gems, the exceptional bases' scan): a
/// look begins only while fewer than this many requests, of anyone's, went
/// in the last [`BACKGROUND_PERIOD`].
///
/// One pace for all of them. Each used to keep its own, safe alone: on
/// 2026-12-27 a player's flip finder and shop ran together, and the site
/// blocked every price check for ten minutes, well within its published
/// limits. The number is the pace that never drew such a block in days of
/// scanning, a search and a fetch a minute (2026-12-19). The player's own
/// requests count too: after a busy minute of price checks the background
/// waits, instead of adding to them.
pub const BACKGROUND_REQUESTS: usize = 10;
pub const BACKGROUND_PERIOD: Duration = Duration::from_secs(5 * 60);
/// How long a search's or fetch's result is reused: a check of the same
/// item (or a press of Search with the same filters) within it sends
/// nothing. Ten minutes since 2026-12-19, as mrw-overlay-poe2 keeps its own
/// (Ches compared the two and chose to match it): five was the spec's, and
/// the search limit (about 30 every 5 minutes) is what a re-check spends.
/// Listings older than that are rarely gone, and the price moves slower.
pub const RESULT_TTL: Duration = Duration::from_secs(10 * 60);
/// The most result ids one fetch may ask for.
pub const FETCH_BATCH: usize = 10;
/// How long the league and stat lists are kept on disk.
pub const LEAGUES_MAX_AGE: Duration = Duration::from_secs(60 * 60);
pub const STATS_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The limiters' file in the trade cache folder, so that the next program
/// (another `check` or `preview`) knows what this one used.
pub const LIMITS_FILE: &str = "rate_limits.json";

/// Held while [`LIMITS_FILE`] is read, reserved in and written, so that two
/// copies of the app can't both take the last request there is.
const LIMITS_LOCK: &str = "rate_limits.lock";

/// Each site's (by base URL) limiters, by policy, as [`LIMITS_FILE`] holds
/// them. Read an entry at a time ([`merge_saved`]): copies of the app of
/// different versions run side by side (a long search keeps its own exe), and
/// one must not lose the whole file, its blocks too, over a policy only a
/// newer one has (`history` did that, 2026-12-30). What it can't read it
/// writes back as it was.
type SavedLimits = BTreeMap<String, BTreeMap<String, serde_json::Value>>;

/// Forgets the league and stat lists kept in the cache folder `cache_dir`,
/// so they are fetched again ("Reload data"). The rate limits kept beside
/// them stay: a block is the site's, not a copy of something to fetch.
pub fn forget_lists(cache_dir: &std::path::Path) -> std::io::Result<()> {
    let missing_is_fine = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(e),
    };
    let files = match std::fs::read_dir(cache_dir.join("trade")) {
        Ok(files) => files,
        Err(e) => return missing_is_fine(e),
    };
    for file in files {
        let file = file?;
        if file.file_name() != LIMITS_FILE && file.file_name() != LIMITS_LOCK {
            std::fs::remove_file(file.path()).or_else(missing_is_fine)?;
        }
    }
    Ok(())
}

/// A refusal from a limiter, as the error it is: the server's penalty
/// still running, or this program pacing itself.
pub(crate) fn limited(l: crate::rate_limit::Limited, service: &'static str) -> NetError {
    if l.penalty {
        NetError::Penalized {
            service,
            retry_in: l.retry_in,
        }
    } else {
        NetError::RateLimited {
            retry_in: l.retry_in,
        }
    }
}

/// Which limits a request counts against.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Search,
    Fetch,
    /// The bulk exchange (the site's `trade-exchange-request-limit`).
    Exchange,
    /// The league and stat lists.
    Data,
    /// Fetches with the user's session (live alerts' tokens). Kept apart
    /// from anonymous fetches: GGG may add an `Account` rule to these
    /// answers, which an anonymous fetch's rules would otherwise replace.
    /// But the site counts both as its `trade-fetch-request-limit`: each
    /// one's hits count against the other, and a block of either (a 429,
    /// a penalty) stops both ([`Policy::shared`]).
    SessionFetch,
    /// Searches with the user's session: "Travel to Hideout" finding its
    /// listing again ([`HttpTradeClient::hideout_token`]). Kept apart from
    /// anonymous searches as [`Policy::SessionFetch`] is from fetches, and
    /// counted as one with them ([`Policy::shared`]).
    SessionSearch,
    /// The whisper endpoint, which "Travel to Hideout" presses: its own
    /// policy on the site (`trade-whisper-request-limit`, as other tools
    /// that press it name it), apart from searches and fetches.
    Whisper,
    /// The player's sales history: a policy of its own on the site
    /// (`trade-history`), counted by account, and by far its tightest.
    History,
}

/// The history's limit until the server tells it: other tools report 15 in
/// 3 hours, then an hour shut out. A few under, as the site's own page and
/// other programs of the player's count too, and nothing here shows them.
const HISTORY_RULE: Rule = Rule {
    max_hits: 12,
    period: Duration::from_secs(3 * 3600),
    penalty: Duration::from_secs(3600),
};

impl Policy {
    /// What a 429 without any rules stops: everything asked of the trade
    /// site but the whisper endpoint, which has a limit of its own and whose
    /// press the player is waiting for.
    const WHOLE_SITE: &[Policy] = &[
        Policy::Search,
        Policy::Fetch,
        Policy::Exchange,
        Policy::Data,
        Policy::SessionFetch,
        Policy::SessionSearch,
        Policy::History,
    ];

    /// The policies the site counts as one with this one (itself first).
    pub fn shared(self) -> &'static [Policy] {
        match self {
            Policy::Fetch => &[Policy::Fetch, Policy::SessionFetch],
            Policy::SessionFetch => &[Policy::SessionFetch, Policy::Fetch],
            Policy::Search => &[Policy::Search, Policy::SessionSearch],
            Policy::SessionSearch => &[Policy::SessionSearch, Policy::Search],
            Policy::Whisper => &[Policy::Whisper],
            Policy::History => &[Policy::History],
            Policy::Exchange => &[Policy::Exchange],
            Policy::Data => &[Policy::Data],
        }
    }

    fn initial_limiter(self) -> Limiter {
        match self {
            // Until the server says otherwise, EE2's one per 5 s.
            Policy::Search
            | Policy::Fetch
            | Policy::SessionFetch
            | Policy::SessionSearch
            | Policy::Whisper
            | Policy::Exchange => Limiter::default(),
            Policy::History => Limiter::new(vec![HISTORY_RULE]),
            // Start-up reads two lists; don't make it wait 5 s between them.
            Policy::Data => Limiter::new(vec![Rule {
                max_hits: 4,
                period: Duration::from_secs(10),
                penalty: Duration::ZERO,
            }]),
        }
    }
}

/// Every site's limiters as [`LIMITS_FILE`] holds them now (none if it
/// can't be read).
fn read_limits(disk: &DiskCache) -> SavedLimits {
    let Some(text) = disk.read_file(LIMITS_FILE) else {
        return SavedLimits::new();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "the saved rate limits can't be read; starting afresh");
        SavedLimits::new()
    })
}

/// The wall clock's time at `now`, a moment ago.
fn wall_at(now: Instant) -> SystemTime {
    let wall = SystemTime::now();
    wall.checked_sub(now.elapsed()).unwrap_or(wall)
}

/// Takes in what the programs on this cache folder (a `check` or `preview`
/// beside the overlay, or one before it) kept for `base`: their blocks and
/// hits count here too ([`Limiter::merge`]); a policy this program hasn't
/// used yet is theirs as it is. Returns the whole file, read.
///
/// The wall clock's time goes with `now`, not with the end of the reading:
/// taken after it, each hit moved by however long the disk took.
fn merge_saved(
    disk: &DiskCache,
    base: &str,
    limiters: &mut HashMap<Policy, Limiter>,
    now: Instant,
) -> SavedLimits {
    let saved = read_limits(disk);
    let wall = wall_at(now);
    for (name, kept) in saved.get(base).into_iter().flatten() {
        let Ok(policy) = serde_json::from_value::<Policy>(name.as_str().into()) else {
            continue;
        };
        let snapshot = match serde_json::from_value::<Snapshot>(kept.clone()) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, ?policy, "its saved rate limits can't be read");
                continue;
            }
        };
        match limiters.get_mut(&policy) {
            Some(limiter) => {
                let before = limiter.blocked_until(now);
                limiter.merge(&snapshot, now, wall);
                // Said, as this program's own log has no refusal to show for
                // it. (A second's slack: the file keeps whole milliseconds.)
                if let Some(until) = limiter.blocked_until(now)
                    && before.is_none_or(|b| until > b + Duration::from_secs(1))
                {
                    tracing::info!(
                        ?policy,
                        wait = ?(until - now),
                        "blocked by the trade site: another copy of this app was refused"
                    );
                }
            }
            None => {
                limiters.insert(policy, Limiter::restore(&snapshot, now, wall));
            }
        }
    }
    saved
}

/// Holds the limits' file for this copy of the app ([`LIMITS_LOCK`]). `None`
/// where a folder can't lock (some network drives): then two copies may at
/// worst both take the last request, which the spare tenth allows for.
fn hold_limits(disk: &DiskCache) -> Option<std::fs::File> {
    disk.hold(LIMITS_LOCK)
        .inspect_err(|e| tracing::debug!(error = %e, "the rate limits' file can't be held"))
        .ok()
}

/// The limiters other programs kept for `base`.
fn load_limiters(disk: &DiskCache, base: &str) -> HashMap<Policy, Limiter> {
    let mut limiters = HashMap::new();
    merge_saved(disk, base, &mut limiters, Instant::now());
    limiters
}

/// Keeps `limiters` on disk for the other programs, after taking in what
/// they kept meanwhile (so neither's block or hits are lost); other sites'
/// are kept.
fn save_limiters(
    disk: &DiskCache,
    base: &str,
    limiters: &mut HashMap<Policy, Limiter>,
    now: Instant,
) -> std::io::Result<()> {
    let mut saved = merge_saved(disk, base, limiters, now);
    let wall = wall_at(now);
    let mut snapshots = Vec::new();
    let site = saved.entry(base.to_owned()).or_default();
    for (policy, limiter) in limiters.iter_mut() {
        let name = serde_json::to_value(policy)?;
        let snapshot = limiter.snapshot(now, wall);
        let kept = serde_json::to_value(&snapshot)?;
        site.insert(name.as_str().unwrap_or_default().to_owned(), kept);
        snapshots.push((limiter, snapshot));
    }
    let written = serde_json::to_vec(&saved)
        .map_err(std::io::Error::other)
        .and_then(|bytes| disk.write_file(LIMITS_FILE, &bytes));
    match &written {
        // Only now: see `Limiter::note_kept`.
        Ok(()) => {
            for (limiter, snapshot) in snapshots {
                limiter.note_kept(&snapshot);
            }
        }
        Err(e) => tracing::warn!(error = %e, "the rate limits could not be saved"),
    }
    written
}

/// One site's limiters, shared by every client of it in this program.
type Limiters = Arc<Mutex<HashMap<Policy, Limiter>>>;

/// When `policy` is blocked until, by its own block or one of a policy the
/// site counts as the same ([`Policy::shared`]).
fn blocked_until(
    limiters: &HashMap<Policy, Limiter>,
    policy: Policy,
    now: Instant,
) -> Option<Instant> {
    policy
        .shared()
        .iter()
        .filter_map(|p| limiters.get(p)?.blocked_until(now))
        .max()
}

/// The limiters every client of `base` shares: a client made while another
/// lives (the overlay's reload, while live alerts hold the old one) gets the
/// same ones, so a 429 either sees stops both. The first is read from disk.
fn shared_limiters(base: &Url, disk: Option<&DiskCache>) -> Limiters {
    type Registry = Mutex<HashMap<String, Weak<Mutex<HashMap<Policy, Limiter>>>>>;
    static SHARED: LazyLock<Registry> = LazyLock::new(Mutex::default);
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    shared.retain(|_, l| l.strong_count() > 0);
    if let Some(live) = shared.get(base.as_str()).and_then(Weak::upgrade) {
        return live;
    }
    let limiters = Arc::new(Mutex::new(
        disk.map(|d| load_limiters(d, base.as_str()))
            .unwrap_or_default(),
    ));
    shared.insert(base.as_str().to_owned(), Arc::downgrade(&limiters));
    limiters
}

/// A reserved hit not yet sent: given back if the request never goes (its
/// check stopped while waiting, or a penalty came first).
struct Reservation<'a> {
    limiters: &'a Limiters,
    policy: Policy,
    at: Instant,
    sent: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        let mut limiters = self.limiters.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(limiter) = limiters.get_mut(&self.policy) {
            limiter.cancel(self.at);
        }
    }
}

/// What came back from one request, once its limits were taken.
struct Answer {
    status: StatusCode,
    body: String,
}

/// Sends `request` and takes its answer's limits (and a 429's block) into
/// `limiters`, kept on disk; then reads the body. Runs as a task of its own,
/// so it finishes even if the check that sent it is stopped.
async fn answer(
    request: reqwest::RequestBuilder,
    policy: Policy,
    reserved_at: Instant,
    limiters: Limiters,
    disk: Option<DiskCache>,
    base: String,
) -> Result<Answer, NetError> {
    let response = request.send().await;
    // Counted from the answer (or the failure), not the reservation: see
    // `Limiter::settle`. A failed request may still have arrived.
    if let Some(limiter) = limiters.lock().unwrap().get_mut(&policy) {
        limiter.settle(reserved_at, Instant::now());
    }
    let response = response.map_err(network(SERVICE))?;

    let headers = response.headers();
    let limits = read_headers(|name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });
    let retry_after = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_retry_after);
    let too_many = response.status() == StatusCode::TOO_MANY_REQUESTS;
    // One line a request, always: which part of the app spent the limits
    // couldn't be told from a player's log without it (2026-12-27).
    tracing::info!(
        ?policy,
        status = response.status().as_u16(),
        used = limits.as_ref().map(used).unwrap_or_default(),
        "trade request"
    );
    let retry_in = {
        // The file before the limiters, always, here and in `send_as`: the
        // other order in one of them could have each wait for the other.
        let _held = disk.as_ref().and_then(hold_limits);
        let now = Instant::now();
        let mut limiters = limiters.lock().unwrap();
        let limiter = limiters
            .entry(policy)
            .or_insert_with(|| policy.initial_limiter());
        if let Some(limits) = &limits {
            let others = limiter.update(limits, now);
            // The site counts by internet address. Requests of another
            // program, or of someone sharing the address, use up the same
            // limits, and nothing else in the log would show it.
            if !others.is_empty() {
                let others: Vec<String> = others
                    .iter()
                    .map(|(hits, period)| format!("{hits} in {} s", period.as_secs()))
                    .collect();
                tracing::info!(
                    ?policy,
                    others = others.join(", "),
                    "the trade site counted requests this app didn't send"
                );
            }
        }
        if too_many {
            // Without a Retry-After, wait out the longest penalty we know of.
            let penalty = limiter
                .rules()
                .iter()
                .map(|r| r.penalty)
                .max()
                .unwrap_or_default();
            limiter.block_for(
                retry_after.unwrap_or(penalty.max(Duration::from_secs(60))),
                now,
            );
        }
        // A block stops the policies the site counts as this one too. One
        // that names no rules isn't a policy's at all: it covers the whole
        // trade site for this address. Seen in a player's log (2026-12-19 and
        // 12-27): a search sent minutes after a refused fetch was refused
        // with exactly what was left of the same 600 s, and so were the lists.
        if let Some(until) = limiter.blocked_until(now) {
            let stopped = if too_many && limits.is_none() && policy != Policy::Whisper {
                Policy::WHOLE_SITE
            } else {
                &policy.shared()[1..]
            };
            for other in stopped {
                limiters
                    .entry(*other)
                    .or_insert_with(|| other.initial_limiter())
                    .block_until(until);
            }
        }
        let retry_in = blocked_until(&limiters, policy, now).map_or(Duration::ZERO, |b| {
            b.saturating_duration_since(Instant::now())
        });
        if let Some(disk) = &disk {
            let _ = save_limiters(disk, &base, &mut limiters, now);
        }
        retry_in
    };
    if too_many {
        // All the server said, so a penalty can be traced afterwards.
        tracing::warn!(
            ?policy,
            ?retry_in,
            ?retry_after,
            ?limits,
            "rate limited (429)"
        );
        return Err(NetError::Penalized {
            service: SERVICE,
            retry_in,
        });
    }
    let (status, body) = http::read_body(SERVICE, response).await?;
    Ok(Answer { status, body })
}

/// A site's counts in short, for the log: `3/30 in 300 s, 9/600 in 21600 s`.
fn used(limits: &crate::rate_limit::ServerLimits) -> String {
    let counts: Vec<String> = limits
        .rules
        .iter()
        .filter_map(|(rule, state)| {
            let hits = state.as_ref()?.hits;
            Some(format!(
                "{hits}/{} in {} s",
                rule.max_hits,
                rule.period.as_secs()
            ))
        })
        .collect();
    counts.join(", ")
}

/// What the price check needs from the trade site.
pub trait TradeClient {
    fn leagues(&self) -> impl Future<Output = Result<Vec<League>, NetError>> + Send;
    fn stat_list(&self) -> impl Future<Output = Result<TradeStatList, NetError>> + Send;
    fn search(
        &self,
        league: &str,
        request: &TradeRequest,
    ) -> impl Future<Output = Result<SearchResult, NetError>> + Send;
    /// Fetches up to [`FETCH_BATCH`] results; `null` entries are left out.
    fn fetch(
        &self,
        search_id: &str,
        ids: &[String],
    ) -> impl Future<Output = Result<Vec<FetchResult>, NetError>> + Send;
    /// [`Self::fetch`] for what a live alert announced: only into the room
    /// a price check leaves.
    fn fetch_announced(
        &self,
        search_id: &str,
        ids: &[String],
    ) -> impl Future<Output = Result<Vec<FetchResult>, NetError>> + Send;
    /// Fetches a live alert's token as [`Self::fetch`] does, but with the
    /// user's session and `realm=poe2`: the site refuses a token fetched
    /// without the session it was sent to ("Token is invalid", seen
    /// 2026-12-14; PoE2 live tools send it too). The user allowed this use
    /// of the POESESSID on 2026-12-14 (rule 7); nothing else sends it.
    fn fetch_live(
        &self,
        search_id: &str,
        token: &str,
        session: &Session,
    ) -> impl Future<Output = Result<Vec<FetchResult>, NetError>> + Send;
}

/// Who a request goes as: anonymous unless the user's own session (a live
/// alert's token fetch, Travel, the sales history) or GGG sign-in (the
/// Trader, a signed-in player's price checks and other searches) goes with
/// it (rule 7).
#[derive(Clone, Copy)]
enum Auth<'a> {
    Anonymous,
    Session(&'a Session),
    Bearer(&'a Bearer),
}

/// The user's GGG sign-in (an OAuth access token with `account:trade`), for
/// the searches and fetches of the Trader, of price checks and of the app's
/// other trade searches. Never printed: its `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Bearer(String);

impl Bearer {
    pub fn new(access_token: &str) -> Self {
        Self(access_token.to_owned())
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Bearer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bearer(hidden)")
    }
}

pub struct HttpTradeClient {
    http: reqwest::Client,
    base: Url,
    limiters: Limiters,
    searches: Mutex<TtlCache<String, SearchResult>>,
    fetches: Mutex<TtlCache<String, Vec<FetchResult>>>,
    exchanges: Mutex<TtlCache<String, ExchangeResponse>>,
    disk: Option<DiskCache>,
    sent: AtomicU64,
    /// Whether [`BACKGROUND_REQUESTS`] holds: on the real site. A stand-in
    /// has no hidden limit, and scripted runs would wait minutes for it.
    paced: bool,
}

impl HttpTradeClient {
    /// A client for `base_url` (normally [`BASE_URL`]). Refused without a
    /// contact email. `disk` keeps the league and stat lists between runs.
    pub fn new(
        contact_email: &str,
        base_url: &str,
        disk: Option<DiskCache>,
    ) -> Result<Self, NetError> {
        let base = Url::parse(base_url).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: format!("bad base URL: {e}"),
        })?;
        let limiters = shared_limiters(&base, disk.as_ref());
        let paced = base.host_str() == Url::parse(BASE_URL).ok().as_ref().and_then(Url::host_str);
        Ok(Self {
            paced,
            http: http::limited_client(contact_email)?,
            base,
            limiters,
            searches: Mutex::new(TtlCache::new(RESULT_TTL)),
            fetches: Mutex::new(TtlCache::new(RESULT_TTL)),
            exchanges: Mutex::new(TtlCache::new(RESULT_TTL)),
            disk,
            sent: AtomicU64::new(0),
        })
    }

    /// Keeps the background's pace against a stand-in too, for a test of it.
    pub fn with_background_pace(mut self) -> Self {
        self.paced = true;
        self
    }

    /// The site this client talks to.
    pub fn base(&self) -> &str {
        self.base.as_str()
    }

    /// How many requests this client has sent.
    pub fn requests_sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    /// How long a request under `policy` would wait now.
    pub fn wait_needed(&self, policy: Policy) -> Duration {
        let limiters = self.limiters.lock().unwrap();
        let now = Instant::now();
        let own = limiters
            .get(&policy)
            .map_or(Duration::ZERO, |l| l.wait_needed(now));
        let blocked = blocked_until(&limiters, policy, now).map_or(Duration::ZERO, |b| b - now);
        own.max(blocked)
    }

    /// How long until a request nobody is waiting for may go under `policy`
    /// and still leave room for a price check's `keep`
    /// ([`Limiter::spare_wait`]). What the app's other programs sent (the
    /// long search, the command line) is read from disk first, as before
    /// any request: they share the site's limits.
    pub fn spare_wait(&self, policy: Policy, keep: u32) -> Duration {
        let mut limiters = self.limiters.lock().unwrap();
        let now = Instant::now();
        if let Some(disk) = &self.disk {
            merge_saved(disk, self.base.as_str(), &mut limiters, now);
        }
        let own = limiters
            .entry(policy)
            .or_insert_with(|| policy.initial_limiter())
            .spare_wait(now, keep);
        let blocked = blocked_until(&limiters, policy, now).map_or(Duration::ZERO, |b| b - now);
        own.max(blocked)
    }

    /// Whether something the app does by itself may begin a look now: last in
    /// the queue. The order, for every window and every copy of the app:
    ///
    /// 1. a price check, or a press of one button: goes at once, or waits
    ///    only for the site's own limits;
    /// 2. what a press set going in bulk ([`Self::leave_room`]): goes while a
    ///    whole price check still fits, so one never waits behind it;
    /// 3. this: as 2, and only at the pace of [`BACKGROUND_REQUESTS`].
    ///
    /// Asked once a look, not once a request: a search whose fetch was then
    /// refused would be spent for nothing. [`NetError::RateLimited`] says when
    /// to ask again; nothing is sent or reserved.
    pub fn background_turn(&self) -> Result<(), NetError> {
        let room = self
            .spare_wait(Policy::Search, CHECK_SEARCHES)
            .max(self.spare_wait(Policy::Fetch, CHECK_FETCHES));
        let wait = room.max(self.pace_wait());
        if wait.is_zero() {
            Ok(())
        } else {
            Err(NetError::RateLimited { retry_in: wait })
        }
    }

    /// How long until fewer than [`BACKGROUND_REQUESTS`] went lately.
    fn pace_wait(&self) -> Duration {
        if !self.paced {
            return Duration::ZERO;
        }
        // (`spare_wait` has just read what other copies of the app sent.)
        let limiters = self.limiters.lock().unwrap();
        let now = Instant::now();
        // The session's are counted under these too (`Policy::shared`).
        let mut went: Vec<Instant> = [
            Policy::Search,
            Policy::Fetch,
            Policy::Exchange,
            Policy::History,
        ]
        .iter()
        .filter_map(|p| limiters.get(p))
        .flat_map(|l| l.counted_since(BACKGROUND_PERIOD, now))
        .collect();
        went.sort();
        // Room again once all but the newest nine are old enough.
        match went.len().checked_sub(BACKGROUND_REQUESTS) {
            Some(i) => (went[i] + BACKGROUND_PERIOD).saturating_duration_since(now),
            None => Duration::ZERO,
        }
    }

    /// Waits until a request under `policy` leaves a price check's room
    /// ([`Self::spare_wait`]), or refuses it when that takes longer than
    /// [`MAX_WAIT`], as any request is.
    ///
    /// For what the player did ask for, but in bulk (the optimizer, the
    /// Trader's "Find best", live alerts): until 2026-12-27 these took the
    /// limits' last request, and every price check for the next minutes was
    /// refused. Unlike the background watches they wait a short while: the
    /// site's shortest windows empty in seconds, and giving up at once would
    /// lose half the slots of a search.
    async fn leave_room(&self, policy: Policy, keep: u32) -> Result<(), NetError> {
        let until = Instant::now() + MAX_WAIT;
        loop {
            let wait = self.spare_wait(policy, keep);
            if wait.is_zero() {
                return Ok(());
            }
            let now = Instant::now();
            // The site's own block is told as what it is, not as our pacing:
            // the optimizer stops asking at the one and not at the other.
            let blocked = blocked_until(&self.limiters.lock().unwrap(), policy, now);
            if let Some(b) = blocked {
                return Err(NetError::Penalized {
                    service: SERVICE,
                    retry_in: b - now,
                });
            }
            if now + wait > until {
                tracing::info!(?policy, retry_in = ?wait, "not sent: the rest is kept for price checks");
                return Err(NetError::RateLimited { retry_in: wait });
            }
            // Looked at again after: a price check may have gone meanwhile.
            tokio::time::sleep(wait).await;
        }
    }

    fn url(&self, segments: &[&str], last: &[&str]) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("an http URL")
            .pop_if_empty()
            .extend(segments)
            .extend(last);
        url
    }

    /// Sends one request under `policy`'s limits and reads the JSON answer.
    /// Anonymous: no cookie (rule 7).
    async fn send<T: DeserializeOwned>(
        &self,
        policy: Policy,
        method: Method,
        url: Url,
        body: Option<String>,
    ) -> Result<T, NetError> {
        self.send_as(policy, method, url, body, Auth::Anonymous)
            .await
    }

    /// [`Self::send`], with the user's session as a cookie (only for a live
    /// alert's token fetch, [`TradeClient::fetch_live`]) or their GGG
    /// sign-in as a bearer token (only for searches and fetches) when given.
    async fn send_as<T: DeserializeOwned>(
        &self,
        policy: Policy,
        method: Method,
        url: Url,
        body: Option<String>,
        auth: Auth<'_>,
    ) -> Result<T, NetError> {
        let reserved_at = {
            let mut limiters = self.limiters.lock().unwrap();
            let now = Instant::now();
            // What other programs on this cache folder kept meanwhile (a
            // 429 above all) counts before this request is reserved.
            if let Some(disk) = &self.disk {
                merge_saved(disk, self.base.as_str(), &mut limiters, now);
            }
            if let Some(until) = blocked_until(&limiters, policy, now) {
                return Err(NetError::Penalized {
                    service: SERVICE,
                    retry_in: until - now,
                });
            }
            let limiter = limiters
                .entry(policy)
                .or_insert_with(|| policy.initial_limiter());
            let now = Instant::now();
            now + limiter
                .reserve(now, MAX_WAIT)
                .map_err(|l| {
                    // Said in the log too: a player who is refused often can
                    // send it, and it tells our own pacing from a block.
                    tracing::info!(?policy, retry_in = ?l.retry_in, "not sent: no room in the site's limits");
                    limited(l, SERVICE)
                })?
        };
        let mut reservation = Reservation {
            limiters: &self.limiters,
            policy,
            at: reserved_at,
            sent: false,
        };
        let started = Instant::now();
        let mut reserved_at = reserved_at;
        loop {
            let wait = reserved_at.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            // From here to the end of the turn that sends, no other copy of
            // the app reads or writes the limits: until 2026-12-27 two could
            // each find room for one request, and both send it.
            let _held = self.disk.as_ref().and_then(hold_limits);
            let now = Instant::now();
            let mut limiters = self.limiters.lock().unwrap();
            if let Some(disk) = &self.disk {
                merge_saved(disk, self.base.as_str(), &mut limiters, now);
            }
            // A 429 another request got while this one waited blocks it too.
            if let Some(until) = blocked_until(&limiters, policy, now) {
                return Err(NetError::Penalized {
                    service: SERVICE,
                    retry_in: until - now,
                });
            }
            let Some(limiter) = limiters.get_mut(&policy) else {
                break;
            };
            // Limits an answer brought while this one waited may leave no
            // room at its time after all: it waits again, within what is
            // left of the longest wait, or is refused.
            let left = MAX_WAIT.saturating_sub(now - started);
            let again = limiter
                .recheck(reserved_at, now, left)
                .map_err(|l| limited(l, SERVICE));
            match again {
                Ok(again) => {
                    reserved_at = now + again;
                    reservation.at = reserved_at;
                    if !again.is_zero() {
                        continue;
                    }
                    // The next run must be able to learn of this request and of a
                    // 429 it may bring (rule 4): if the limits can't be kept, it
                    // isn't sent.
                    if let Some(disk) = &self.disk
                        && let Err(e) = save_limiters(disk, self.base.as_str(), &mut limiters, now)
                    {
                        return Err(NetError::CacheUnwritable {
                            service: SERVICE,
                            message: format!("{}: {e}", disk.dir().display()),
                        });
                    }
                    // Another program's 429, read in that save, stops it still.
                    if let Some(until) = blocked_until(&limiters, policy, now) {
                        return Err(NetError::Penalized {
                            service: SERVICE,
                            retry_in: until - now,
                        });
                    }
                    // The site counts it against the policies it shares, too: once
                    // the server has told their rules (until then, its state on
                    // their first answer counts it).
                    for other in &policy.shared()[1..] {
                        if let Some(limiter) = limiters.get_mut(other)
                            && limiter.rules() != [INITIAL_RULE]
                        {
                            limiter.count_hit(reserved_at);
                        }
                    }
                    break;
                }
                Err(e) => {
                    // `recheck` already gave the hit back.
                    reservation.sent = true;
                    return Err(e);
                }
            }
        }
        let mut request = self
            .http
            .request(method, url)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        if policy == Policy::Whisper {
            // The headers the site's own page sends with "Travel to
            // Hideout": the endpoint is the page's, and other tools that
            // press it send these too. The Origin is this client's site
            // (a stand-in's own in tests), never a made-up one.
            request = request.header("X-Requested-With", "XMLHttpRequest").header(
                reqwest::header::ORIGIN,
                self.base.origin().ascii_serialization(),
            );
        }
        if let Auth::Bearer(bearer) = auth {
            let mut value =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {}", bearer.expose()))
                    .map_err(|_| NetError::Unexpected {
                        service: SERVICE,
                        message: "the sign-in can't go in a header".into(),
                    })?;
            // Kept out of any debug print of the request.
            value.set_sensitive(true);
            request = request.header(reqwest::header::AUTHORIZATION, value);
        }
        if let Auth::Session(session) = auth {
            let mut cookie =
                reqwest::header::HeaderValue::from_str(&format!("POESESSID={}", session.expose()))
                    .map_err(|_| NetError::Unexpected {
                        service: SERVICE,
                        message: "the session can't go in a cookie".into(),
                    })?;
            // Kept out of any debug print of the request.
            cookie.set_sensitive(true);
            request = request.header(reqwest::header::COOKIE, cookie);
        }
        self.sent.fetch_add(1, Ordering::Relaxed);
        reservation.sent = true;
        // Sent and answered in a task of its own: a check stopped meanwhile
        // (a new hotkey press stops the last) must not lose the answer's
        // limits, a 429 above all.
        let answered = tokio::spawn(answer(
            request,
            policy,
            reserved_at,
            Arc::clone(&self.limiters),
            self.disk.clone(),
            self.base.as_str().to_owned(),
        ))
        .await
        .map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: format!("the request failed: {e}"),
        })??;
        let Answer { status, body } = answered;
        if let Ok(ErrorBody { error: Some(e) }) = serde_json::from_str(&body) {
            return Err(NetError::Api {
                service: SERVICE,
                code: e.code,
                message: e.message,
            });
        }
        if !status.is_success() {
            return Err(NetError::Status {
                service: SERVICE,
                status: status.as_u16(),
            });
        }
        serde_json::from_str(&body).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })
    }

    /// The currency list (ids, names, icon art), kept on disk like the stat list.
    pub async fn currency_list(&self) -> Result<CurrencyList, NetError> {
        let body = self.data("static", STATIC_PATH, STATS_MAX_AGE).await?;
        CurrencyList::from_json(&body).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })
    }

    /// Every id the static list has, by name (what the exchange takes).
    pub async fn trade_tags(&self) -> Result<TradeTags, NetError> {
        let body = self.data("static", STATIC_PATH, STATS_MAX_AGE).await?;
        TradeTags::from_json(&body).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })
    }

    /// A bulk exchange search; its answer holds the offers themselves, so
    /// nothing is fetched after it. Reused for [`RESULT_TTL`] like a search.
    pub async fn exchange(
        &self,
        league: &str,
        request: &ExchangeRequest,
    ) -> Result<ExchangeResponse, NetError> {
        let body = serde_json::to_string(request).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })?;
        let key = format!("{league}\n{body}");
        if let Some(hit) = self.exchanges.lock().unwrap().get(&key) {
            return Ok(hit);
        }
        let response: ExchangeResponse = self
            .send(
                Policy::Exchange,
                Method::POST,
                self.url(EXCHANGE_PATH, &[league]),
                Some(body),
            )
            .await?;
        self.exchanges.lock().unwrap().insert(key, response.clone());
        Ok(response)
    }

    /// A data list, from disk while it is younger than `max_age`.
    async fn data(&self, key: &str, path: &[&str], max_age: Duration) -> Result<String, NetError> {
        let cached = self.disk.as_ref().and_then(|d| d.get(key));
        if let Some(entry) = &cached
            && entry.is_fresh(max_age)
        {
            return Ok(entry.body.clone());
        }
        let fetched: Result<serde_json::Value, NetError> = self
            .send(Policy::Data, Method::GET, self.url(path, &[]), None)
            .await;
        match fetched {
            Ok(value) => {
                let body = value.to_string();
                if let Some(disk) = &self.disk {
                    let entry = DiskEntry {
                        body: body.clone(),
                        etag: None,
                        fetched_at: std::time::SystemTime::now(),
                    };
                    if let Err(e) = disk.put(key, &entry) {
                        tracing::warn!(key, error = %e, "could not cache");
                    }
                }
                Ok(body)
            }
            // An old list beats none.
            Err(e) => cached.map(|c| c.body).ok_or(e),
        }
    }
}

impl HttpTradeClient {
    /// The stat list as the site sent it (kept on disk a day, as
    /// [`TradeClient::stat_list`]'s): a backtest sample keeps a copy, so it
    /// replays with the ids of the day it was taken.
    pub async fn stat_list_json(&self) -> Result<String, NetError> {
        self.data("stats", STATS_PATH, STATS_MAX_AGE).await
    }

    /// The item list (every base and unique), kept on disk a day like the
    /// stat list: it changes only with a patch.
    pub async fn item_list(&self) -> Result<pricer_core::free_search::TradeItemList, NetError> {
        let body = self.data("items", ITEMS_PATH, STATS_MAX_AGE).await?;
        pricer_core::free_search::TradeItemList::from_json(&body).map_err(|e| {
            NetError::Unexpected {
                service: SERVICE,
                message: e.to_string(),
            }
        })
    }

    /// A search with a request already made: PoB's weighted search for the
    /// Trader (its JSON as PoB built it).
    /// With `bearer` (the user's GGG sign-in) it goes signed in, as PoB's
    /// own Trader sends it: the site refuses a weighted search from anyone
    /// else. The caller sends `bearer` only to the real site (rule 7).
    pub async fn search_value(
        &self,
        league: &str,
        request: &serde_json::Value,
        bearer: Option<&Bearer>,
    ) -> Result<SearchResult, NetError> {
        let auth = bearer.map_or(Auth::Anonymous, Auth::Bearer);
        self.search_body(league, request.to_string(), auth).await
    }

    /// [`TradeClient::search`], signed in with `bearer` when given: a price
    /// check of a player who is (`Pricer::with_sign_in`).
    pub async fn search_signed_in(
        &self,
        league: &str,
        request: &TradeRequest,
        bearer: Option<&Bearer>,
    ) -> Result<SearchResult, NetError> {
        let body = serde_json::to_string(request).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })?;
        let auth = bearer.map_or(Auth::Anonymous, Auth::Bearer);
        self.search_body(league, body, auth).await
    }

    /// [`TradeClient::fetch`], signed in with `bearer` when given: the
    /// Trader's fetches, as PoB's go, and a signed-in price check's.
    pub async fn fetch_signed_in(
        &self,
        search_id: &str,
        ids: &[String],
        bearer: Option<&Bearer>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let auth = bearer.map_or(Auth::Anonymous, Auth::Bearer);
        self.fetch_as(search_id, ids, auth).await
    }

    /// [`Self::search_value`], sent only into the room a price check leaves
    /// ([`Self::leave_room`]). An answer still kept needs no room.
    pub async fn search_sparing(
        &self,
        league: &str,
        request: &serde_json::Value,
        bearer: Option<&Bearer>,
    ) -> Result<SearchResult, NetError> {
        let kept = search_key(league, &request.to_string());
        if self.searches.lock().unwrap().get(&kept).is_none() {
            self.leave_room(Policy::Search, CHECK_SEARCHES).await?;
        }
        self.search_value(league, request, bearer).await
    }

    /// [`Self::fetch_signed_in`], as [`Self::search_sparing`].
    pub async fn fetch_sparing(
        &self,
        search_id: &str,
        ids: &[String],
        bearer: Option<&Bearer>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let ids = &ids[..ids.len().min(FETCH_BATCH)];
        let kept = fetch_key(search_id, ids);
        if !ids.is_empty() && self.fetches.lock().unwrap().get(&kept).is_none() {
            self.leave_room(Policy::Fetch, CHECK_FETCHES).await?;
        }
        self.fetch_signed_in(search_id, ids, bearer).await
    }

    /// [`Self::search_value`], never from memory: what the
    /// site says now. For the user's own shop, where an answer some minutes
    /// old would show what has sold since as still there, and miss a price
    /// changed because the app said to.
    pub async fn search_now(
        &self,
        league: &str,
        request: &serde_json::Value,
        bearer: Option<&Bearer>,
    ) -> Result<SearchResult, NetError> {
        self.send_as(
            Policy::Search,
            Method::POST,
            self.url(SEARCH_PATH, &[league]),
            Some(request.to_string()),
            bearer.map_or(Auth::Anonymous, Auth::Bearer),
        )
        .await
    }

    /// The fetch for [`Self::search_now`]'s ids, never from memory either.
    pub async fn fetch_now(
        &self,
        search_id: &str,
        ids: &[String],
        bearer: Option<&Bearer>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let auth = bearer.map_or(Auth::Anonymous, Auth::Bearer);
        self.fetch_sent(search_id, ids, auth).await
    }

    async fn fetch_as(
        &self,
        search_id: &str,
        ids: &[String],
        auth: Auth<'_>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let ids = &ids[..ids.len().min(FETCH_BATCH)];
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let key = fetch_key(search_id, ids);
        if let Some(hit) = self.fetches.lock().unwrap().get(&key) {
            return Ok(hit);
        }
        let results = self.fetch_sent(search_id, ids, auth).await?;
        self.fetches.lock().unwrap().insert(key, results.clone());
        Ok(results)
    }

    /// The fetch itself, of at most [`FETCH_BATCH`] ids.
    async fn fetch_sent(
        &self,
        search_id: &str,
        ids: &[String],
        auth: Auth<'_>,
    ) -> Result<Vec<FetchResult>, NetError> {
        let joined = ids[..ids.len().min(FETCH_BATCH)].join(",");
        let mut url = self.url(FETCH_PATH, &[&joined]);
        url.query_pairs_mut().append_pair("query", search_id);
        let response: FetchResponse = self
            .send_as(Policy::Fetch, Method::GET, url, None, auth)
            .await?;
        Ok(response.result.into_iter().flatten().collect())
    }

    /// "Travel to Hideout"'s first step: `result`'s listing found again
    /// with the user's session, for the token the site gives only to a
    /// signed-in fetch ([`pricer_core::hideout`]). One search for that
    /// listing alone (`trader::listing_search`: its seller, base, item
    /// level and price) and one fetch of it, both with the session; neither
    /// kept (the token lapses in five minutes, and a session's answer is
    /// never handed to an anonymous caller).
    ///
    /// A new search rather than the one that found it: the optimizer's and
    /// the Trader's searches may be hours old, long past the site keeping
    /// them, and one path for every window is one path to test.
    pub async fn hideout_token(
        &self,
        league: &str,
        result: &FetchResult,
        session: &Session,
    ) -> Result<Lookup, NetError> {
        let body = pricer_core::trader::listing_search(result).to_string();
        let found: SearchResult = self
            .send_as(
                Policy::SessionSearch,
                Method::POST,
                self.url(SEARCH_PATH, &[league]),
                Some(body),
                Auth::Session(session),
            )
            .await?;
        let Some(id) = pricer_core::hideout::find_listing(&found.result, &result.id) else {
            return Ok(Lookup::Gone);
        };
        let mut url = self.url(FETCH_PATH, &[id]);
        url.query_pairs_mut()
            .append_pair("query", &found.id)
            .append_pair("realm", "poe2");
        let response: FetchResponse = self
            .send_as(
                Policy::SessionFetch,
                Method::GET,
                url,
                None,
                Auth::Session(session),
            )
            .await?;
        // A listing taken down between the two requests comes back null.
        let Some(fetched) = response
            .result
            .into_iter()
            .flatten()
            .find(|r| r.id == result.id)
        else {
            return Ok(Lookup::Gone);
        };
        Ok(match fetched.listing.hideout_token {
            Some(token) if !token.is_empty() => Lookup::Token(token),
            // Bought in person now: no hideout to go to, whoever asks.
            _ if fetched.listing.fee.is_none() => Lookup::Gone,
            _ => Lookup::NoToken,
        })
    }

    /// The player's last sales (about a hundred), as the site's own History
    /// page shows them: one request, with the player's session, which says
    /// whose sales they are. Ches allowed the session for this on 2026-12-30
    /// (rule 7), for players who turn it on. The endpoint isn't documented:
    /// what it answers is read by [`pricer_core::sales::read`].
    pub async fn sales_history(
        &self,
        league: &str,
        session: &Session,
    ) -> Result<serde_json::Value, NetError> {
        self.send_as(
            Policy::History,
            Method::GET,
            self.url(HISTORY_PATH, &[league]),
            None,
            Auth::Session(session),
        )
        .await
    }

    /// "Travel to Hideout"'s press: `token` sent to the whisper endpoint
    /// with the user's session, `anyway` only on the second press of a
    /// listing the site said is in demand. One request; never retried.
    pub async fn travel(
        &self,
        token: &str,
        anyway: bool,
        session: &Session,
    ) -> Result<pricer_core::hideout::Answer, NetError> {
        let answer: serde_json::Value = self
            .send_as(
                Policy::Whisper,
                Method::POST,
                self.url(WHISPER_PATH, &[]),
                Some(pricer_core::hideout::request_body(token, anyway)),
                Auth::Session(session),
            )
            .await?;
        Ok(pricer_core::hideout::read_answer(&answer.to_string()))
    }

    async fn search_body(
        &self,
        league: &str,
        body: String,
        auth: Auth<'_>,
    ) -> Result<SearchResult, NetError> {
        let key = search_key(league, &body);
        if let Some(hit) = self.searches.lock().unwrap().get(&key) {
            return Ok(hit);
        }
        let result: SearchResult = self
            .send_as(
                Policy::Search,
                Method::POST,
                self.url(SEARCH_PATH, &[league]),
                Some(body),
                auth,
            )
            .await?;
        self.searches.lock().unwrap().insert(key, result.clone());
        Ok(result)
    }
}

impl TradeClient for HttpTradeClient {
    async fn leagues(&self) -> Result<Vec<League>, NetError> {
        let body = self.data("leagues", LEAGUES_PATH, LEAGUES_MAX_AGE).await?;
        let response: LeaguesResponse =
            serde_json::from_str(&body).map_err(|e| NetError::Unexpected {
                service: SERVICE,
                message: e.to_string(),
            })?;
        Ok(response.result)
    }

    async fn stat_list(&self) -> Result<TradeStatList, NetError> {
        let body = self.data("stats", STATS_PATH, STATS_MAX_AGE).await?;
        TradeStatList::from_json(&body).map_err(|e| NetError::Unexpected {
            service: SERVICE,
            message: e.to_string(),
        })
    }

    async fn search(&self, league: &str, request: &TradeRequest) -> Result<SearchResult, NetError> {
        self.search_signed_in(league, request, None).await
    }

    async fn fetch(&self, search_id: &str, ids: &[String]) -> Result<Vec<FetchResult>, NetError> {
        self.fetch_as(search_id, ids, Auth::Anonymous).await
    }

    async fn fetch_announced(
        &self,
        search_id: &str,
        ids: &[String],
    ) -> Result<Vec<FetchResult>, NetError> {
        self.fetch_sparing(search_id, ids, None).await
    }

    async fn fetch_live(
        &self,
        search_id: &str,
        token: &str,
        session: &Session,
    ) -> Result<Vec<FetchResult>, NetError> {
        // A busy alert announces many, and each is a fetch of its own.
        self.leave_room(Policy::SessionFetch, CHECK_FETCHES).await?;
        // A token is new each time: nothing to reuse, nothing kept.
        let mut url = self.url(FETCH_PATH, &[token]);
        url.query_pairs_mut()
            .append_pair("query", search_id)
            .append_pair("realm", "poe2");
        let response: FetchResponse = self
            .send_as(
                Policy::SessionFetch,
                Method::GET,
                url,
                None,
                Auth::Session(session),
            )
            .await?;
        Ok(response.result.into_iter().flatten().collect())
    }
}

/// What a search's answer is kept under.
fn search_key(league: &str, body: &str) -> String {
    format!("{league}\n{body}")
}

/// What a fetch's answer is kept under.
fn fetch_key(search_id: &str, ids: &[String]) -> String {
    format!("{search_id}\n{}", ids.join(","))
}

/// The trade site's page for a search, to open in a browser.
pub fn search_page_url(league: &str, search_id: &str) -> String {
    let mut url = Url::parse(BASE_URL).expect("a valid constant");
    url.path_segments_mut()
        .expect("an http URL")
        .extend(["trade2", "search", "poe2", league, search_id]);
    url.to_string()
}

/// The trade site's page for a bulk exchange search.
pub fn exchange_page_url(league: &str, query_id: &str) -> String {
    let mut url = Url::parse(BASE_URL).expect("a valid constant");
    url.path_segments_mut()
        .expect("an http URL")
        .extend(["trade2", "exchange", "poe2", league, query_id]);
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leagues_are_encoded_in_urls() {
        assert_eq!(
            search_page_url("Conquerors of Wraeclast", "Ab3dE"),
            "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast/Ab3dE"
        );
    }

    /// Copies of the app (a long search beside the overlay) asking at the
    /// same moment for the one request left: one gets it. Until 2026-12-27
    /// each read the kept limits, found room, and sent. Ten rounds of eight
    /// copies on threads of their own, as one round may miss by luck.
    #[test]
    fn two_copies_never_both_take_the_last_request() {
        for _ in 0..10 {
            let dir = tempfile::tempdir().unwrap();
            let server = tokio::runtime::Runtime::new().unwrap();
            let site = server.block_on(async {
                let site = wiremock::MockServer::start().await;
                let answer = wiremock::ResponseTemplate::new(200)
                    .set_body_raw(r#"{"id":"Q","total":0,"result":[]}"#, "application/json")
                    // Nobody has the answer before everyone has asked.
                    .set_delay(Duration::from_millis(200));
                wiremock::Mock::given(wiremock::matchers::any())
                    .respond_with(answer)
                    .mount(&site)
                    .await;
                site
            });
            let start = Arc::new(std::sync::Barrier::new(8));
            let copies: Vec<_> = (0..8)
                .map(|n| {
                    let disk = DiskCache::new(dir.path().to_owned());
                    let mut trade =
                        HttpTradeClient::new("tester@example.com", &site.uri(), Some(disk))
                            .unwrap();
                    // Clients in one program share their limiters; copies of
                    // the program share only the file. One a minute here, so
                    // that nobody waits for the next turn.
                    trade.limiters = Arc::new(Mutex::new(HashMap::from([(
                        Policy::Search,
                        Limiter::new(vec![Rule {
                            max_hits: 1,
                            period: Duration::from_secs(60),
                            penalty: Duration::from_secs(60),
                        }]),
                    )])));
                    let start = Arc::clone(&start);
                    std::thread::spawn(move || {
                        let runtime = tokio::runtime::Runtime::new().unwrap();
                        start.wait();
                        let query = serde_json::json!({ "query": n });
                        runtime.block_on(trade.search_value("Standard", &query, None))
                    })
                })
                .collect();
            let answers: Vec<_> = copies.into_iter().map(|c| c.join().unwrap()).collect();
            let sent = server.block_on(site.received_requests()).unwrap().len();
            assert_eq!(sent, 1, "{answers:?}");
            for refused in answers.iter().filter_map(|a| a.as_ref().err()) {
                assert!(
                    matches!(refused, NetError::RateLimited { .. }),
                    "{refused:?}"
                );
            }
        }
    }

    /// Audit (2026-12-26): "Reload data" deleted the rate limits with the
    /// lists, as they share a folder. Pressed during a block and followed by
    /// a restart (what one tries when prices don't come), the next program
    /// asked again before the site's Retry-After had passed (hard rule 4).
    #[test]
    fn forgetting_the_lists_keeps_the_rate_limits() {
        let dir = tempfile::tempdir().unwrap();
        forget_lists(dir.path()).unwrap(); // nothing kept yet
        let disk = DiskCache::new(dir.path().join("trade"));
        let list = crate::cache::DiskEntry {
            body: "{}".into(),
            etag: None,
            fetched_at: SystemTime::now(),
        };
        disk.put("stats", &list).unwrap();
        let mut limiters = HashMap::new();
        let mut blocked = Limiter::default();
        blocked.block_until(Instant::now() + Duration::from_secs(600));
        limiters.insert(Policy::Search, blocked);
        save_limiters(&disk, BASE_URL, &mut limiters, Instant::now()).unwrap();
        forget_lists(dir.path()).unwrap();
        assert!(disk.get("stats").is_none(), "the list is gone");
        let kept = load_limiters(&disk, BASE_URL);
        assert!(blocked_until(&kept, Policy::Search, Instant::now()).is_some());
    }

    #[test]
    fn no_client_without_a_contact() {
        assert!(matches!(
            HttpTradeClient::new("", BASE_URL, None),
            Err(NetError::NoContact)
        ));
    }
}
