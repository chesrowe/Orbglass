//! `poe2-pricer shop`: the user's own items for sale, as the trade site
//! lists them (`pricer_core::shop`). For agents, like the rest of the
//! command line, and the first proof that a shop can be read at all.

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use pricer_core::Config;
use pricer_core::flip_book::Book;
use pricer_core::history::History;
use pricer_core::price::{age_text, listing_age};
use pricer_core::shop::{Reading, Shop, Shops};
use pricer_net::NetError;
use pricer_net::pricer::{Pricer, ShopQuote};

/// The pause before each request after the first: the overlay's own pace for
/// the shop. The published limits would allow more, but collectors at 2 to
/// 7 s drew 600 s penalties from a limit GGG doesn't publish (2026-12-19),
/// and so did the flip finder's 16th search at 10 s (2026-12-26). It blocks
/// the player's own price checks too.
const PAUSE: Duration = Duration::from_secs(30);

/// [`PAUSE`]; none against a stand-in, which has no limits to be gentle
/// with.
pub fn pause() -> Duration {
    if crate::check::trade_is_a_stand_in() {
        Duration::ZERO
    } else {
        PAUSE
    }
}

/// Whether a failed price check says something of the item alone (the site
/// is up and refused the search made for it), so that the others are still
/// worth asking about.
pub fn about_the_item(e: &NetError) -> bool {
    match e {
        NetError::Api { .. } | NetError::TooComplex { .. } | NetError::NotExchanged { .. } => true,
        // 403 blocks the app and 429 counts its requests, whatever was asked.
        NetError::Status { status, .. } => {
            (400..500).contains(status) && ![401, 403, 429].contains(status)
        }
        _ => false,
    }
}

/// Lists `account`'s items; the signed-in account's when none is given.
pub fn run(
    config: &Config,
    cache_dir: &Path,
    account: Option<String>,
    league: Option<String>,
    price: bool,
    json: bool,
) -> Result<()> {
    let Some(account) = account.or_else(|| signed_in_account(cache_dir)) else {
        bail!(
            "whose shop? Name the account (--account Name#1234), or sign in to GGG under Settings > Character import"
        );
    };
    let pricer = Pricer::new(config, cache_dir, &crate::check::endpoints())
        .context("can't read the shop")?;
    let mut pricer = crate::check::signed_in(pricer, config, cache_dir);
    if let Some(league) = league {
        pricer = pricer.with_league(league);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let shop = runtime.block_on(pricer.shop(&account, pause()))?;
    if price {
        // As the Market's tab does it, one at a time and as slowly. An item
        // the site refuses is listed with why; any other failure would meet
        // the next item too, so it ends the pricing, and what was priced by
        // then is still printed.
        let mut failed = std::collections::HashMap::new();
        let now = SystemTime::now();
        let mut kept = pricer_core::shop::Shop::default();
        kept.update(
            Reading {
                listings: shop.listings.clone(),
                missing: shop.missing,
                divine: shop.divine,
            },
            now,
        );
        let mut cost = 0;
        for (i, (listing, _)) in shop.listings.iter().enumerate() {
            if i > 0 {
                // A pause for each request the last item took, as the tab.
                std::thread::sleep(pause() * u32::try_from(cost).unwrap_or(u32::MAX));
            }
            // The user's own price checks go first: wait for room besides
            // one (once; if there is none even then, the check says so).
            if let Err(NetError::RateLimited { retry_in }) = pricer.watch_room() {
                std::thread::sleep(retry_in);
            }
            let before = pricer.requests_sent();
            let priced = runtime.block_on(pricer.shop_worth(listing));
            cost = pricer.requests_sent() - before;
            match priced {
                Ok((worth, url)) => kept.priced(&listing.id, worth, url, now),
                Err(e) => {
                    failed.insert(listing.id.clone(), e.to_string());
                    if !about_the_item(&e) {
                        break;
                    }
                }
            }
        }
        let judged: Vec<_> = kept
            .judged(now)
            .into_iter()
            .map(|(item, judged)| {
                serde_json::json!({
                    "title": item.title(),
                    "ask": item.ask,
                    "worth": item.worth.clone().flatten(),
                    "verdict": judged.verdict,
                    "suggest": judged.suggest,
                    "url": item.url,
                    "failed": failed.get(&item.listing.id),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&judged)?);
    } else if json {
        println!("{}", serde_json::to_string_pretty(&shop)?);
    } else {
        print!("{}", describe(&shop, &account, SystemTime::now()));
    }
    eprintln!("({} requests sent)", pricer.requests_sent());
    Ok(())
}

/// What the player really sold, beside what the app had said of each: how
/// far off its prices are, for whoever tunes them. Read with the login saved
/// in the app, and with the overlay's own files; those are left as they are,
/// as the overlay may be writing them.
pub fn run_sales(config: &Config, cache_dir: &Path, league: Option<String>) -> Result<()> {
    let Some(session) = saved_session(cache_dir) else {
        bail!("no trade site login is saved: log in under Settings in the app first");
    };
    let mut pricer = Pricer::new(config, cache_dir, &crate::check::endpoints())
        .context("can't read the sales")?;
    if let Some(league) = league {
        pricer = pricer.with_league(league);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let quote = runtime.block_on(pricer.sales(&session))?;
    let read = |name: &str| std::fs::read_to_string(cache_dir.join(name)).unwrap_or_default();
    let history = History::from_json(&read("history.json"));
    let book: Book = serde_json::from_str(&read(pricer_core::flip_book::FILE)).unwrap_or_default();
    let mut known = history.known(&quote.rates);
    known.extend(book.known(&quote.rates));
    // Only the signed-in account's shop may hold these sales.
    let mut shops = Shops::from_json(&read(pricer_core::shop::FILE)).unwrap_or_default();
    let account = signed_in_account(cache_dir).unwrap_or_default();
    let shop = shops.of(&account, &quote.league);
    let unread = quote.unread;
    shop.take_history(quote.sales, &known, SystemTime::now());
    let sales: Vec<_> = shop
        .site_sales()
        .map(|(sale, site)| {
            serde_json::json!({
                "title": sale.title,
                "kind": site.kind,
                "at": sale.at,
                "price": site.price.to_string(),
                "price_exalted": sale.ask,
                "guess": site.guess,
                "from_shop": site.from_shop,
                "mods": site.item.as_ref().map(|i| {
                    i.details().mods.into_iter().map(|m| m.text).collect::<Vec<_>>()
                }),
            })
        })
        .collect();
    let out = serde_json::json!({
        "league": quote.league,
        "unread": unread,
        "compared": shop.compared(),
        "sales": sales,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

/// The trade site session saved in the app, which only Windows can open.
#[cfg(windows)]
fn saved_session(cache_dir: &Path) -> Option<pricer_net::live::Session> {
    crate::gui::session::load(&crate::gui::session::file(cache_dir))
}

#[cfg(not(windows))]
fn saved_session(_cache_dir: &Path) -> Option<pricer_net::live::Session> {
    None
}

/// The account's name, as GGG gave it with the sign-in: so nobody has to
/// type it, and it can't be mistyped into somebody else's shop.
#[cfg(windows)]
pub fn signed_in_account(cache_dir: &Path) -> Option<String> {
    crate::pob_import::account_name(cache_dir)
}

/// The sign-in is kept with Windows' own encryption, so only there.
#[cfg(not(windows))]
pub fn signed_in_account(_cache_dir: &Path) -> Option<String> {
    None
}

/// Whose shop is the player's: the account typed in the Settings, else the
/// signed-in one.
pub fn own_account(config: &Config, cache_dir: &Path) -> Option<String> {
    match config.shop_account.trim() {
        "" => signed_in_account(cache_dir),
        typed => Some(typed.to_owned()),
    }
}

/// The player's shop among those kept, as last read; an empty one when it
/// never was (its name still says which listings are the player's own).
pub fn own_shop(config: &Config, cache_dir: &Path, shops: &Shops) -> Option<Shop> {
    let account = own_account(config, cache_dir)?;
    let read = shops.latest(&account).cloned();
    Some(read.unwrap_or_else(|| Shop {
        account,
        ..Shop::default()
    }))
}

fn describe(shop: &ShopQuote, account: &str, now: SystemTime) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{account} in {}: {} for sale, {} read, {} missing, {} of other sellers",
        shop.league,
        shop.total,
        shop.listings.len(),
        shop.missing,
        shop.others
    );
    if let Some(why) = &shop.stopped {
        let _ = writeln!(out, "  stopped early: {why}");
    }
    for (l, _) in &shop.listings {
        let price = l.listing.price.as_ref().map_or_else(
            || "no price".to_owned(),
            |p| format!("{} {}", p.amount, p.currency),
        );
        let age = listing_age(l.listing.indexed.as_deref(), now).map_or("?".into(), age_text);
        // A fee is what marks an instant buyout.
        let how = if l.listing.fee.is_some() {
            "instant"
        } else {
            "in person"
        };
        let _ = writeln!(
            out,
            "  {price:>16}  {age:>4}  {how:<9}  {}",
            l.item.details().title
        );
    }
    out
}
