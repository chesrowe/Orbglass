//! `poe2-pricer flips`: the flip finder's looks by hand, for agents
//! (`pricer_core::flips` has the rules; the overlay's tab is `gui::flips`).
//! Nothing is kept: the overlay's own finds and pace stay as they are.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use pricer_core::Config;
use pricer_core::flips::{EVERY, Find, Watch};
use pricer_core::shop::{self, Shops};
use pricer_core::upgrade_watch::Budget;
use pricer_net::pricer::Pricer;

use crate::upgrade_watch::unix_now;

pub struct Request<'a> {
    pub config: &'a Config,
    pub cache_dir: &'a Path,
    /// How many looks, one after the other; 0: the currency list instead.
    pub looks: u8,
    pub json: bool,
}

/// Looks by the config's limits, or lists the currency exchange's gaps.
pub fn run(req: &Request) -> Result<()> {
    let pricer = Pricer::new(req.config, req.cache_dir, &crate::check::endpoints())
        .context("can't look for flips")?;
    let pricer = crate::check::signed_in(pricer, req.config, req.cache_dir);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if req.looks == 0 {
        let quote = runtime.block_on(pricer.currency_flips(&req.config.flip_spend))?;
        if req.json {
            println!("{}", serde_json::to_string_pretty(&quote)?);
            return Ok(());
        }
        for g in &quote.flips.gaps {
            let Some(l) = &g.lot else { continue };
            println!(
                "{}: buy {n} for {}, sell {n} for {} (makes {}, +{:.0}%; about {:.0} a day; \
                 one: {} and {})",
                g.name,
                l.pay,
                l.get,
                l.gain,
                l.percent,
                g.daily,
                g.buy,
                g.sell,
                n = l.count,
            );
        }
        for m in &quote.flips.moves {
            println!(
                "{}: {} now, usually {} ({:+.0}%)",
                m.name, m.now, m.usual, m.percent
            );
        }
        return Ok(());
    }
    if Budget::parse(&req.config.flip_spend).is_none() {
        bail!("set the most to spend first: --spend \"5 divine\"");
    }
    // As the overlay looks: the player's own sales move the prices.
    let shops = std::fs::read_to_string(req.cache_dir.join(shop::FILE))
        .ok()
        .and_then(|text| Shops::from_json(&text).ok())
        .unwrap_or_default();
    let own = crate::shop::own_shop(req.config, req.cache_dir, &shops);
    let mut watch = Watch::default();
    let mut shown_before = BTreeSet::new();
    for i in 0..req.looks {
        // The overlay's own pace, however long the run: at 10 s the 16th
        // look had the site block every price check for ten minutes
        // (2026-12-26). A stand-in has no such limit.
        if i > 0 && !crate::check::trade_is_a_stand_in() {
            std::thread::sleep(Duration::from_secs(EVERY));
        }
        let (after, result) = runtime.block_on(pricer.flip_look(
            watch,
            &req.config.flip_spend,
            &req.config.flip_profit,
            own.as_ref(),
            unix_now(),
        ));
        watch = after;
        let Some(look) = result? else {
            eprintln!("Everything had its turn.");
            break;
        };
        if req.json {
            println!("{}", serde_json::json!({ "look": look }));
        } else {
            println!(
                "{:?} (strictness {}): {} found, {} read",
                look.what, look.level, look.total, look.fetched
            );
            // Why it came to nothing: what it asks beside what they do.
            let shown = |m: &Option<_>| {
                m.as_ref()
                    .map_or("?".to_owned(), |m: &pricer_core::price::Money| {
                        m.to_string()
                    })
            };
            let asks: Vec<_> = look.read.iter().map(|r| shown(&r.ask)).collect();
            println!("  asks {}; they ask {}", shown(&look.ask), asks.join(", "));
        }
        // At once, not at the end: an error in a later look mustn't lose it.
        for f in &watch.finds {
            if shown_before.insert(f.listing.id.clone()) {
                print_find(f, req.json);
            }
        }
    }
    eprintln!("({} requests sent)", pricer.requests_sent());
    Ok(())
}

/// A find, its mods and the others' too with `json`.
fn print_find(f: &Find, json: bool) {
    if json {
        println!("{}", serde_json::json!({ "find": f }));
        return;
    }
    let price = f.price().map_or_else(String::new, |p| p.to_string());
    println!(
        "FLIP {}: buy for {price}, sell for {} (makes {}; next ask {}) {}",
        f.name,
        f.resale,
        f.makes(),
        f.next,
        f.url
    );
}
