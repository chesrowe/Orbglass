//! `poe2-pricer backtest`: how well the pricer prices real rares.
//!
//! `collect` takes a sample of rare listings from the trade site, once,
//! and keeps it in a folder (`sample.json`, `stats.json`); `run` replays a
//! check for every item of it against the rest, offline, and prints how
//! close the estimates came to the asks ([`pricer_core::backtest`] says how
//! and why it works so).
//!
//! The collector is gentle with GGG's limits (rules 4 and 5): every
//! request goes through the pricer's own client (its contact in the
//! User-Agent, its header-driven limiter, the limits' state shared with the
//! overlay through the cache), and it paces itself further: a request every
//! [`PAUSE`], and only when the app's background work may send one
//! ([`HttpTradeClient::background_turn`]), so a price check never waits for
//! it. When its own limiter
//! says to wait, it waits before sending (nothing was sent, so this isn't a
//! retry); when the server itself blocks (a 429 or a penalty) or answers
//! with an error, it stops, keeping what it has. It saves after each
//! search's listings, and a run started again carries on where it stopped.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use pricer_core::Config;
use pricer_core::backtest::{self, Entry, Mode, OBSERVED_FILE, Outcome, SAMPLE_FILE, Sample};
use pricer_core::trade::{
    Choice, Filters, Group, Num, PriceFilter, Query, Sort, StatGroup, StatGroupKind, TradeFilters,
    TradeRequest, TradeStatList, TypeFilters,
};
use pricer_net::pricer::How;
use pricer_net::trade::HttpTradeClient;
use pricer_net::{NetError, Pricer};

use crate::check::endpoints;

/// The categories sampled by default: every gear slot a rare sells in, and
/// the weapons the league plays most (bows, daggers, quarterstaves; see
/// project notes on the meta). Each costs a search per price bracket.
pub const CATEGORIES: &[&str] = &[
    "armour.chest",
    "armour.helmet",
    "armour.gloves",
    "armour.boots",
    "armour.focus",
    "accessory.ring",
    "accessory.amulet",
    "accessory.belt",
    "weapon.bow",
    "weapon.dagger",
    "weapon.warstaff",
];

/// Price brackets, in exalted orbs (the site's default price unit), each
/// half again the last: a search sorted by price returns its cheapest
/// listings, and most sit at a round floor price, so wide brackets gave a
/// sample priced at 1, 2, 8, 30 and 120 ex and nothing between (the first
/// run, 2026-12-19). Narrow brackets, ten listings each, spread the sample
/// evenly over every price level instead.
///
/// They stopped at 500 until 2026-12-29, about a divine and a half by then:
/// everything the crafting advisor hopes to make lay in the one open bracket
/// above, ten listings at its floor.
const BRACKETS: &[(Option<f64>, Option<f64>)] = &[
    (None, Some(1.5)),
    (Some(1.5), Some(2.0)),
    (Some(2.0), Some(3.0)),
    (Some(3.0), Some(4.0)),
    (Some(4.0), Some(6.0)),
    (Some(6.0), Some(8.0)),
    (Some(8.0), Some(12.0)),
    (Some(12.0), Some(16.0)),
    (Some(16.0), Some(24.0)),
    (Some(24.0), Some(32.0)),
    (Some(32.0), Some(48.0)),
    (Some(48.0), Some(64.0)),
    (Some(64.0), Some(96.0)),
    (Some(96.0), Some(128.0)),
    (Some(128.0), Some(200.0)),
    (Some(200.0), Some(300.0)),
    (Some(300.0), Some(500.0)),
    (Some(500.0), Some(750.0)),
    (Some(750.0), Some(1100.0)),
    (Some(1100.0), Some(1600.0)),
    (Some(1600.0), Some(2400.0)),
    (Some(2400.0), Some(3600.0)),
    (Some(3600.0), Some(5400.0)),
    (Some(5400.0), Some(8000.0)),
    (Some(8000.0), Some(12_000.0)),
    (Some(12_000.0), Some(18_000.0)),
    (Some(18_000.0), Some(27_000.0)),
    (Some(27_000.0), Some(40_000.0)),
    (Some(40_000.0), None),
];

/// Pauses after each request, on top of the limiter's. GGG publishes, for
/// fetches, 12 per 4 s, 16 per 12 s, 50 per 300 s and 1000 per 6 h; for
/// searches 5 per 10 s, 15 per 60 s, 30 per 300 s and 600 per 6 h
/// (2026-12-19). Yet two runs, fetching every 2 s and then every 6 s, were
/// each blocked for 10 minutes (a 429 without limit headers, a penalty
/// none of those rules has) after 20 to 25 fetches in a few minutes, with
/// every published rule at half or less. Something unpublished counts
/// fetches over a few minutes. So the collector sends one request a minute,
/// far under what tripped it and half of what the app's background work may
/// send, and stops at the first block. The user's overlay shares the same
/// limits.
const PAUSE: Duration = Duration::from_secs(60);
/// The longest the collector waits for its turn before giving up. Long: while
/// the player checks prices, all of the background waits, and that is no
/// fault to stop for.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

/// Which listings to sample.
pub struct Wanted {
    pub categories: Vec<String>,
    /// How many of each price bracket, the cheapest first.
    pub per_bracket: usize,
    /// Leaves out the brackets that end at or below this many exalted: what a
    /// craft is made for isn't among them.
    pub at_least: f64,
    /// Only what can be bought at once: the seller of an in-person listing
    /// may not mean the price.
    pub instant: bool,
}

const STATS_FILE: &str = "stats.json";

/// Takes a sample into `out`: per category and price bracket, the cheapest
/// rare listings.
pub fn collect(
    config: &Config,
    cache_dir: &Path,
    out: &Path,
    wanted: &Wanted,
    league: Option<String>,
) -> Result<()> {
    std::fs::create_dir_all(out).with_context(|| format!("can't make {}", out.display()))?;
    let pricer = Pricer::new(config, cache_dir, &endpoints()).context("can't search")?;
    let mut pricer = crate::check::signed_in(pricer, config, cache_dir);
    if let Some(league) = league {
        pricer = pricer.with_league(league);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let league = pricer.league().await?;
        let path = out.join(SAMPLE_FILE);
        let mut sample = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let sample: Sample = serde_json::from_str(&text)
                    .with_context(|| format!("can't read {}", path.display()))?;
                if sample.league != league {
                    bail!(
                        "{} was taken in {}, not {league}: use another folder",
                        path.display(),
                        sample.league
                    );
                }
                eprintln!(
                    "carrying on: {} listings, {} searches done",
                    sample.entries.len(),
                    sample.done.len()
                );
                sample
            }
            Err(_) => Sample {
                league: league.clone(),
                ..Default::default()
            },
        };
        // The rates and the time are the latest searches': a resumed
        // sample is taken within the hour, and its ages count to its end.
        sample.rates = Some(
            pricer
                .current_rates()
                .await
                .context("no currency rates from poe.ninja")?,
        );
        let stats = pricer.trade_client().stat_list_json().await?;
        std::fs::write(out.join(STATS_FILE), stats)?;

        let trade = pricer.trade_client();
        let mut seen: HashSet<String> =
            sample.entries.iter().map(|e| e.result.id.clone()).collect();
        for category in &wanted.categories {
            for &(min, max) in BRACKETS {
                if max.is_some_and(|m| m <= wanted.at_least) {
                    continue;
                }
                let key = format!("{category} {min:?}-{max:?}");
                if sample.done.contains(&key) {
                    continue;
                }
                let request = request(category, min, max, wanted.instant);
                let request = serde_json::to_value(&request)?;
                let search = || pricer.search_as_player(&league, &request, How::Kept);
                let (found, _) = paced(trade, search).await?;
                tokio::time::sleep(PAUSE).await;
                let ids = &found.result[..found.result.len().min(wanted.per_bracket)];
                let mut got = 0;
                for batch in ids.chunks(10) {
                    // Not with the search's sign-in: that was minutes ago, and
                    // it may have run out since.
                    let results = paced(trade, || pricer.fetch_as_player(&found.id, batch)).await?;
                    tokio::time::sleep(PAUSE).await;
                    for result in results {
                        if seen.insert(result.id.clone()) {
                            got += 1;
                            sample.entries.push(Entry {
                                category: category.clone(),
                                result,
                                seen_at: None,
                                league: None,
                            });
                        }
                    }
                }
                eprintln!("{key}: {got} listings ({} matched)", found.total);
                sample.done.push(key);
                sample.taken_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                save(&path, &sample)?;
            }
        }
        eprintln!(
            "{} listings in {} ({} requests sent)",
            sample.entries.len(),
            path.display(),
            trade.requests_sent()
        );
        Ok(())
    })
}

/// Rare items of `category` priced between `min` and `max` exalted,
/// cheapest first.
fn request(category: &str, min: Option<f64>, max: Option<f64>, instant: bool) -> TradeRequest {
    TradeRequest {
        query: Query {
            status: Choice::new(if instant { "securable" } else { "available" }),
            name: None,
            type_: None,
            stats: vec![StatGroup {
                kind: StatGroupKind::And,
                value: None,
                filters: Vec::new(),
            }],
            filters: Filters {
                type_filters: Some(Group {
                    filters: TypeFilters {
                        rarity: Some(Choice::new("rare")),
                        category: Some(Choice::new(category)),
                        ..Default::default()
                    },
                }),
                trade_filters: Some(Group {
                    filters: TradeFilters {
                        price: Some(PriceFilter {
                            option: None,
                            min: min.map(Num),
                            max: max.map(Num),
                        }),
                        ..Default::default()
                    },
                }),
                ..Default::default()
            },
        },
        sort: Sort::default(),
    }
}

/// Sends a request once it is the background's turn and the limiter allows it. Only the limiter's own
/// "wait" (nothing sent) is waited out; any answer from the server, a
/// block included, is returned as it is.
async fn paced<T, F, Fut>(trade: &HttpTradeClient, mut send: F) -> Result<T, NetError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, NetError>>,
{
    let mut waited = Duration::ZERO;
    loop {
        let answer = match trade.background_turn() {
            Ok(()) => send().await,
            Err(e) => Err(e),
        };
        match answer {
            Err(NetError::RateLimited { retry_in }) if waited < LONGEST_WAIT => {
                let wait = retry_in + Duration::from_secs(1);
                eprintln!("pacing: waiting {}s for the trade limits", wait.as_secs());
                tokio::time::sleep(wait).await;
                waited += wait;
            }
            other => return other,
        }
    }
}

/// Writes the sample whole, through a temporary file, so a stop mid-write
/// never leaves half a sample.
fn save(path: &Path, sample: &Sample) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(sample)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Replays every item of the sample in `dir` with top mods and all mods,
/// and prints how each did beside the category-median baseline.
/// `outcomes` (optional) gets every replayed check as JSON lines.
pub fn run(config: &Config, dir: &Path, outcomes: Option<&Path>) -> Result<()> {
    let path = dir.join(SAMPLE_FILE);
    let mut sample: Sample = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .with_context(|| format!("can't read {}", path.display()))?,
    )
    .with_context(|| format!("can't read {}", path.display()))?;
    // Listings the overlay kept from its own checks, when this is that
    // folder (or a collected sample they were copied beside).
    if let Ok(text) = std::fs::read_to_string(dir.join(OBSERVED_FILE)) {
        sample.add_lines(&text);
    }
    let stats = std::fs::read_to_string(dir.join(STATS_FILE))
        .ok()
        .and_then(|t| TradeStatList::from_json(&t).ok());
    if stats.is_none() {
        eprintln!("no {STATS_FILE}: a stat with local and global ids matches either");
    }
    let top = backtest::replay(&sample, stats.as_ref(), config, Mode::Top);
    let all = backtest::replay(&sample, stats.as_ref(), config, Mode::All);
    let base = backtest::baseline(&top);
    println!(
        "{} listings, {} in {}; errors in doublings (1.00 = off by 2x)\n",
        sample.entries.len(),
        sample.league,
        dir.display()
    );
    print!(
        "{}",
        backtest::report(&[
            ("category median", &base),
            (Mode::Top.name(), &top),
            (Mode::All.name(), &all),
        ])
    );
    println!(
        "\nWhat each mod does to asks (lift: median ask with it / without it; T1-2 vs: \
         its tier 1-2 items / lower tiers; median in {}):",
        sample
            .rates
            .as_ref()
            .map_or("the listed currency", |r| r.primary())
    );
    print!(
        "{}",
        backtest::evidence_report(
            &backtest::signals(&sample),
            &backtest::mod_evidence(&sample)
        )
    );
    if let Some(file) = outcomes {
        let mut text = String::new();
        for (mode, list) in [(Mode::Top, &top), (Mode::All, &all)] {
            for o in list.iter() {
                text.push_str(&serde_json::to_string(&Line { mode, outcome: o })?);
                text.push('\n');
            }
        }
        std::fs::write(file, text)?;
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct Line<'a> {
    mode: Mode,
    #[serde(flatten)]
    outcome: &'a Outcome,
}
