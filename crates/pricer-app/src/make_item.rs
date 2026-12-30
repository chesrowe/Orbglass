//! `poe2-pricer make-item`: what making an item takes, for the Orbglass
//! Agent (`ask`) and for agents: the odds and the cost of crafting it,
//! beside what buying one costs.
//!
//! Every number is "Make an item"'s: this drives the very [`Maker`] behind
//! that tab of the Crafting window, so the chat and the window can't give
//! two answers to one question. What is added here is only how it is asked
//! (a base's name, modifiers in words, an item's text) and the answer as
//! JSON.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use pricer_core::Config;
use pricer_core::craft::advisor_words::ODDS;
use pricer_core::craft::kit::Kit;
use pricer_core::craft::{Affix, BaseDef, ModDef, making_words as words, orbs, wish};
use pricer_net::Pricer;
use serde::Serialize;

use crate::craft_advisor::{Ask, Reply};
use crate::craft_maker::{Better, Buy, Maker, Row};

/// How many ways besides the cheapest are named.
const OTHERS: usize = 3;
/// How many bases are named when a name fits several.
const NAMED: usize = 15;

pub struct Request {
    pub config: Config,
    pub cache_dir: PathBuf,
    pub base: Option<String>,
    /// A file with an item's text (`-`: standard input).
    pub item: Option<PathBuf>,
    /// Or the slot it is worn in, in the build `file`.
    pub slot: Option<String>,
    pub file: Option<PathBuf>,
    pub item_level: Option<u32>,
    pub want: Vec<String>,
}

pub fn run(req: Request) -> Result<()> {
    // Before the kit: a wrong slot shouldn't wait for Craft of Exile.
    let item = match (&req.base, &req.item, &req.slot) {
        (Some(_), ..) => None,
        (None, None, None) => bail!("give --base, --item or --slot"),
        _ => Some(
            crate::item_takes::given(
                req.item.as_deref(),
                req.slot.as_deref(),
                req.file.as_deref(),
                &req.cache_dir,
            )?
            .0,
        ),
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let pob = crate::pob_calc::resolve(&req.cache_dir).ok();
    let kit = runtime
        .block_on(crate::craft_data::kit(
            req.config.game_dir.clone(),
            req.config.contact_email.clone(),
            req.cache_dir.clone(),
            pob,
        ))
        .map_err(anyhow::Error::msg)?
        .kit;
    let kit = Arc::new(kit);

    // No pause between its two searches: the limiter keeps the site's own
    // rules, and there is no next one.
    let mut maker = Maker::new(Duration::ZERO);
    maker.open = true;
    maker.hold = true;
    let answer = match start(&mut maker, &kit, item, &req)? {
        Start::List => serde_json::to_value(can_have(&maker, &kit))?,
        Start::Make => {
            let pricer = Pricer::new(&req.config, &req.cache_dir, &crate::check::endpoints())
                .map(|p| crate::check::signed_in(p, &req.config, &req.cache_dir))
                .map_err(|e| e.to_string());
            let pricer = pricer.as_ref();
            let notes =
                runtime.block_on(work_out(&mut maker, &kit, &req.config.hotkey, |ask| {
                    ask.answer(pricer.map_err(String::clone))
                }))?;
            serde_json::to_value(told(&maker, &kit, notes))?
        }
    };
    println!("{}", serde_json::to_string_pretty(&answer)?);
    Ok(())
}

enum Start {
    /// Nothing is wanted yet: say what the base can have.
    List,
    Make,
}

/// Puts what was asked for into the maker, as the player would in the tab.
fn start(
    maker: &mut Maker,
    kit: &Arc<Kit>,
    item: Option<pricer_core::ParsedItem>,
    req: &Request,
) -> Result<Start> {
    if let Some(name) = &req.base {
        maker.set_base(base(kit, name)?.clone());
    }
    let copy = item.is_some() && req.want.is_empty();
    if let Some(item) = &item {
        if copy {
            // The one to make another of: the maker reads what it has.
            maker.bring(item.clone());
            maker.tick(kit, "", || {});
            if let Some(why) = &maker.problem {
                bail!("{why}");
            }
        } else {
            let (session, _) = kit.open(item).map_err(anyhow::Error::msg)?;
            maker.set_base(session.base.clone());
            maker.set_level(session.item.item_level);
        }
    }
    if let Some(level) = req.item_level {
        if !(1..=100).contains(&level) {
            bail!("an item level is from 1 to 100");
        }
        maker.set_level(level);
    }
    if !req.want.is_empty() {
        let kinds = wish::kinds(&maker.choices(kit));
        let mut picks = Vec::new();
        let mut wrong = Vec::new();
        for w in &req.want {
            match wish::find(w, &kinds, kit, maker.item_level) {
                Ok(m) => picks.push(m.id.clone()),
                Err(e) => wrong.push(e),
            }
        }
        // All of them at once, or each would take a call of its own.
        if !wrong.is_empty() {
            bail!("{}", wrong.join("\n"));
        }
        picks.dedup();
        maker.picks = picks;
        maker.goal_changed();
        if let Some(item) = item {
            // The one in hand, on its way to what is wanted.
            maker.bring(item);
            maker.tick(kit, "", || {});
            if let Some(why) = &maker.problem {
                bail!("{why}");
            }
        }
    }
    if maker.picks.is_empty() {
        if !maker.not_copied.is_empty() {
            bail!(
                "the app doesn't know what adds any of this item's modifiers: {}",
                maker.not_copied.join("; ")
            );
        }
        return Ok(Start::List);
    }
    Ok(Start::Make)
}

/// The base of that name, or what there is that has it in its name.
fn base<'a>(kit: &'a Kit, name: &str) -> Result<&'a BaseDef> {
    let name = name.trim();
    let bases = &kit.data.bases;
    if let Some(b) = bases.iter().find(|b| b.name.eq_ignore_ascii_case(name)) {
        return Ok(b);
    }
    let part = name.to_lowercase();
    let mut like: Vec<&str> = bases
        .iter()
        .filter(|b| b.name.to_lowercase().contains(&part))
        .map(|b| b.name.as_str())
        .collect();
    like.dedup();
    match like[..] {
        [] => bail!("the game has no base called \"{name}\""),
        _ => {
            like.truncate(NAMED);
            bail!(
                "the game has no base called \"{name}\"; there is: {}",
                like.join(", ")
            )
        }
    }
}

/// Runs the maker to its end: prices asked for and answered, then the sums.
/// Gives what went wrong on the way, for beside the answer; `Err` when
/// nothing can be said without it.
async fn work_out<F: Future<Output = Reply>>(
    maker: &mut Maker,
    kit: &Arc<Kit>,
    key: &str,
    ask: impl Fn(Ask) -> F,
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    // Every price first, so that the sums run once.
    maker.hold = true;
    let mut buying_unknown = false;
    loop {
        maker.tick(kit, key, || {});
        let Some(question) = maker.ask(kit) else {
            break;
        };
        let buying = matches!(question, Ask::Buy(..));
        maker.answered(ask(question).await);
        let Some(note) = maker.note.take() else {
            continue;
        };
        if !maker.has_costs() {
            bail!("the currencies' prices couldn't be looked up: {note}");
        }
        buying_unknown |= buying;
        notes.push(format!(
            "{} {note}",
            if buying {
                "What buying one costs couldn't be looked up:"
            } else {
                "What the base costs couldn't be looked up, so it is counted as costing next to nothing:"
            }
        ));
        // Asking on would only be refused again (rule 4), and the price is
        // one part of the answer: the rest is told without it. A search
        // refused for its own sake leaves the other one worth making.
        if maker.wake().is_some_and(|w| !w.is_zero()) {
            break;
        }
    }
    maker.hold = false;
    let done = Arc::new(tokio::sync::Notify::new());
    loop {
        let wake = Arc::clone(&done);
        maker.tick(kit, key, move || wake.notify_one());
        if let Some(note) = &maker.note {
            bail!("{note}");
        }
        if !maker.working() {
            break;
        }
        done.notified().await;
    }
    if buying_unknown {
        // The maker takes a search the site won't have for "nobody sells
        // one"; to Claude that would be news about the market.
        maker.buy = Buy::NotAsked;
    }
    Ok(notes)
}

/// A modifier wanted, and what it was taken for: the words may have been
/// meant otherwise.
#[derive(Serialize)]
struct Wanted {
    reads: String,
    side: &'static str,
    least: String,
    item_level_needed: u32,
}

#[derive(Serialize)]
struct Uses {
    what: String,
    each: String,
}

#[derive(Serialize)]
struct Step {
    step: String,
    how: String,
    cost: Option<String>,
}

#[derive(Serialize)]
struct Chance {
    chance: String,
    result: String,
    then: String,
}

/// What a way costs, told three ways: an average alone hides how much worse
/// it can go.
#[derive(Serialize)]
struct Cost {
    average: String,
    half_the_time_under: String,
    one_time_in_ten_over: String,
}

#[derive(Serialize)]
struct Cheapest {
    way: String,
    cost: Cost,
    uses_on_average: Vec<Uses>,
    steps: Vec<Step>,
    next_step_may_give: Vec<Chance>,
}

#[derive(Serialize)]
struct Other {
    way: String,
    cost: Cost,
}

#[derive(Serialize)]
struct Told {
    base: String,
    item_level: u32,
    wanted: Vec<Wanted>,
    /// Lines of the item to copy that the plan leaves out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    not_counted: Vec<String>,
    starts_from: &'static str,
    to_buy_one: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    better: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cheapest_way: Option<Cheapest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    other_ways: Vec<Other>,
    #[serde(skip_serializing_if = "Option::is_none")]
    no_way_known: Option<String>,
    /// What bears on how far to trust it, in sentences.
    notes: Vec<String>,
}

fn cost(m: &Maker, row: &Row) -> Cost {
    let money = |sum| m.money(sum).to_string();
    Cost {
        average: money(row.average),
        half_the_time_under: money(row.half),
        one_time_in_ten_over: money(row.most),
    }
}

fn percent(share: f64) -> String {
    match share * 100.0 {
        p if p < 0.1 => "under 0.1%".into(),
        p if p < 10.0 => format!("{p:.1}%"),
        p => format!("{p:.0}%"),
    }
}

fn told(m: &Maker, kit: &Kit, mut notes: Vec<String>) -> Told {
    let base = m.base.as_ref().expect("something is made");
    let pool = kit.pool(base);
    let entries = kit.entries(&pool);
    let money = |sum| m.money(sum).to_string();
    let answer = m.answer.clone().unwrap_or_default();
    let mut ways = answer.ways.iter();
    let cheapest = ways.next();
    let bought = match m.buy {
        Buy::Found(price) => Some(price),
        Buy::NotAsked | Buy::Asking(_) => None,
    };
    if matches!(bought, Some(Some(_))) && m.buy_rests.unsure {
        notes.push("The buying price is unsure: it rests on few sellers, or on prices far apart. Say so, and that buying may cost much more once the cheap ones are gone.".into());
    }
    notes.push(ODDS.into());
    if let Some(what) = answer.left_out {
        notes.push(format!(
            "With this many modifiers {what} weren't tried: there may be a cheaper way with them."
        ));
    }
    if !answer.unpriced.is_empty() {
        notes.push(format!(
            "No price is known for these, so no way uses them: {}.",
            answer.unpriced.join(", ")
        ));
    }
    notes.push(
        "Any roll of a wanted tier counts as done. Vaal Orbs, Orbs of Chance, Divine Orbs and Upgrading Forgemarks are never tried. The next step hangs on what each one gave: the player can paste the item here after it, and this tool, asked again with that item and the same modifiers wanted, goes on from there. Or they follow it in the Crafting simulator window's tab Make an item, which is what a step means by \"here\".".into(),
    );
    Told {
        base: base.name.clone(),
        item_level: m.item_level,
        wanted: m
            .picks
            .iter()
            .filter_map(|id| kit.find(id))
            .map(|d| Wanted {
                reads: words::line(d, kit),
                side: d.affix.label(),
                least: format!("{} or better", words::origin(d, &entries, kit)),
                item_level_needed: d.level,
            })
            .collect(),
        not_counted: m.not_copied.clone(),
        starts_from: if m.in_hand().is_some() {
            "the item given, as it is now"
        } else {
            "a new Normal base, its price counted"
        },
        to_buy_one: match bought {
            Some(Some(price)) => match m.buy_rests.on.as_str() {
                "" => money(price),
                on => format!("{} (from {on})", money(price)),
            },
            Some(None) => "nobody sells one now".into(),
            None => "not known".into(),
        },
        // Nothing to weigh up without both sides.
        better: bought
            .zip(cheapest)
            .map(|(buy, make)| match Better::of(buy, make.average) {
                Better::OnlyMaking => "making it is the only way now",
                Better::Making => "making it",
                Better::Buying => "buying one (making it costs as much or more, with more risk)",
            }),
        cheapest_way: cheapest.map(|row| Cheapest {
            way: row.name.clone(),
            cost: cost(m, row),
            uses_on_average: row
                .uses
                .iter()
                .map(|(name, times, each)| Uses {
                    what: words::how_many(*times, name),
                    each: money(*each),
                })
                .collect(),
            steps: row
                .steps
                .iter()
                .map(|s| Step {
                    step: s.title.clone(),
                    how: s.note.clone(),
                    cost: s.cost.map(money),
                })
                .collect(),
            next_step_may_give: row
                .mights
                .iter()
                .map(|x| Chance {
                    chance: percent(x.share),
                    result: x.what.clone(),
                    then: x.then.clone(),
                })
                .collect(),
        }),
        other_ways: ways
            .take(OTHERS)
            .map(|row| Other {
                way: row.name.clone(),
                cost: cost(m, row),
            })
            .collect(),
        no_way_known: answer.cannot.map(|why| {
            format!(
                "The app knows no way to make this, which doesn't mean that there is none: {why}"
            )
        }),
        notes,
    }
}

/// What a base can have, a line for each modifier.
#[derive(Serialize)]
struct CanHave {
    base: String,
    class: String,
    item_level: u32,
    most_prefixes: usize,
    most_suffixes: usize,
    prefixes: Vec<String>,
    suffixes: Vec<String>,
}

fn can_have(m: &Maker, kit: &Kit) -> CanHave {
    let base = m.base.as_ref().expect("a base was given");
    let pool = kit.pool(base);
    let entries = kit.entries(&pool);
    let choices = m.choices(kit);
    let kinds = wish::kinds(&choices);
    let tier = |t: &ModDef| {
        format!(
            "{} ({}, item level {})",
            words::line(t, kit),
            words::origin(t, &entries, kit),
            t.level
        )
    };
    let side = |side: Affix| {
        kinds
            .iter()
            .filter(|k| k[0].affix == side)
            // The best and the least, not all ten between them: Claude reads
            // this again with every later question.
            .map(|k| match k[..] {
                [only] => tier(only),
                [best, .., least] => {
                    format!("{} down to {}", tier(best), words::line(least, kit))
                }
                [] => String::new(),
            })
            .collect()
    };
    let allowed = orbs::Allowed::of_base(&base.name);
    CanHave {
        base: base.name.clone(),
        class: base.class.clone(),
        item_level: m.item_level,
        most_prefixes: allowed.slots(Affix::Prefix, orbs::Rarity::Rare),
        most_suffixes: allowed.slots(Affix::Suffix, orbs::Rarity::Rare),
        prefixes: side(Affix::Prefix),
        suffixes: side(Affix::Suffix),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft_advisor::tests::{CHAOS, kit, rates, ring};
    use pricer_core::shop::Worth;
    use pricer_net::NetError;

    fn asked(base: Option<&str>, want: &[&str]) -> Request {
        Request {
            config: Config::default(),
            cache_dir: PathBuf::new(),
            base: base.map(str::to_owned),
            item: None,
            slot: None,
            file: None,
            item_level: None,
            want: want.iter().map(|w| (*w).to_owned()).collect(),
        }
    }

    fn worth(fast: f64) -> Worth {
        Worth {
            fast,
            fair: fast,
            unsure: false,
            at_least: false,
            capped: false,
            worthless: false,
            basis: String::new(),
        }
    }

    fn costs() -> pricer_core::craft::advisor::Costs {
        [
            ("Orb of Transmutation", 1.0),
            ("Orb of Augmentation", 1.0),
            ("Regal Orb", 2.0),
            ("Chaos Orb", 2.0),
        ]
        .map(|(n, c)| (n.to_owned(), c))
        .into()
    }

    /// The whole of it but for the network: prices by `trade`.
    fn made(
        req: &Request,
        item: Option<pricer_core::ParsedItem>,
        trade: impl Fn(bool) -> Result<Option<Worth>, NetError>,
    ) -> Result<serde_json::Value> {
        let kit = kit();
        let mut maker = Maker::new(Duration::ZERO);
        maker.open = true;
        if let Start::List = start(&mut maker, &kit, item, req)? {
            return Ok(serde_json::to_value(can_have(&maker, &kit))?);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let answer = |ask: Ask| {
            let reply = match ask {
                Ask::Costs(_) => Reply::Costs(Ok((costs(), rates()))),
                Ask::Buy(n, _) => Reply::Worth(n, trade(true)),
                Ask::Price(n, _) => Reply::Worth(n, trade(false)),
            };
            std::future::ready(reply)
        };
        let notes = runtime.block_on(work_out(&mut maker, &kit, "Ctrl+D", answer))?;
        Ok(serde_json::to_value(told(&maker, &kit, notes))?)
    }

    fn sells(buy: f64) -> impl Fn(bool) -> Result<Option<Worth>, NetError> {
        move |buying| Ok(Some(worth(if buying { buy } else { 3.0 })))
    }

    /// The window on the same goal and prices says the same numbers.
    #[test]
    fn a_wish_in_words_gets_the_windows_answer() {
        let got = made(
            &asked(Some("iron ring"), &["chaos resistance=15"]),
            None,
            sells(9000.0),
        )
        .unwrap();
        assert_eq!(got["base"], "Iron Ring");
        assert_eq!(got["item_level"], 82);
        assert_eq!(got["wanted"][0]["reads"], "+(10-20) to Chaos Resistance");
        assert_eq!(got["better"], "making it");

        let kit = kit();
        let mut window = Maker::new(Duration::ZERO);
        window.open = true;
        window.set_base(kit.data.bases[0].clone());
        window.picks = vec!["Chaos1".into()];
        window.goal_changed();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let run = |w: &mut Maker| {
            runtime.block_on(async {
                loop {
                    w.tick(&kit, "Ctrl+D", || {});
                    match w.ask(&kit) {
                        Some(Ask::Costs(_)) => w.costs_answered(Ok((costs(), rates()))),
                        Some(Ask::Buy(n, _)) => w.price_answered(n, Ok(Some(worth(9000.0)))),
                        Some(Ask::Price(n, _)) => w.price_answered(n, Ok(Some(worth(3.0)))),
                        None if w.settled() => break,
                        None => std::thread::sleep(Duration::from_millis(2)),
                    }
                }
            });
        };
        run(&mut window);
        let way = &window.answer.as_ref().unwrap().ways[0];
        let cost = &got["cheapest_way"]["cost"];
        assert_eq!(cost["average"], window.money(way.average).to_string());
        assert_eq!(
            cost["one_time_in_ten_over"],
            window.money(way.most).to_string()
        );
        assert_eq!(got["cheapest_way"]["steps"][0]["step"], way.steps[0].title);
    }

    /// An item alone is one to make another of; with modifiers wanted, it is
    /// the one worked on.
    #[test]
    fn an_item_is_copied_or_worked_on() {
        let got = made(&asked(None, &[]), Some(ring(80, CHAOS)), sells(1.0)).unwrap();
        assert_eq!(got["wanted"].as_array().unwrap().len(), 2);
        assert_eq!(got["item_level"], 80);
        assert!(got["better"].as_str().unwrap().starts_with("buying one"));
        assert!(
            got["starts_from"]
                .as_str()
                .unwrap()
                .contains("new Normal base")
        );
        let got = made(
            &asked(None, &["chaos resistance"]),
            Some(ring(80, "")),
            sells(1.0),
        )
        .unwrap();
        let first = &got["cheapest_way"]["steps"][0]["step"];
        assert_ne!(first, "Get a Normal Iron Ring", "there is one in hand");
        assert!(
            got["starts_from"]
                .as_str()
                .unwrap()
                .contains("the item given")
        );
    }

    #[test]
    fn a_base_alone_says_what_it_can_have() {
        let got = made(&asked(Some("Iron Ring"), &[]), None, sells(1.0)).unwrap();
        assert_eq!(got["most_prefixes"], 3);
        assert_eq!(
            got["prefixes"][0],
            "+(10-20) to maximum Life (tier 1, item level 1)"
        );
        assert_eq!(got["suffixes"].as_array().unwrap().len(), 2);
        let why = made(&asked(Some("Iron"), &[]), None, sells(1.0)).unwrap_err();
        assert!(why.to_string().contains("there is: Iron Ring"), "{why}");
        // Every wrong wish is named at once.
        let why = made(
            &asked(Some("Iron Ring"), &["spirit", "maximum life=900"]),
            None,
            sells(1.0),
        );
        let why = why.unwrap_err().to_string();
        assert!(
            why.contains("spirit") && why.contains("more than this base"),
            "{why}"
        );
    }

    /// The trade site's refusal takes the buying price away, not the odds;
    /// it isn't asked again, and never told as "nobody sells one".
    #[test]
    fn a_refused_search_leaves_the_odds() {
        let count = std::cell::Cell::new(0);
        let got = made(
            &asked(Some("Iron Ring"), &["chaos resistance"]),
            None,
            |_| {
                count.set(count.get() + 1);
                Err(NetError::RateLimited {
                    retry_in: Duration::from_secs(40),
                })
            },
        )
        .unwrap();
        assert_eq!(count.get(), 1);
        assert_eq!(got["to_buy_one"], "not known");
        assert!(got["cheapest_way"]["cost"]["average"].is_string());
        assert!(got["better"].is_null());
        assert!(
            got["notes"][0]
                .as_str()
                .unwrap()
                .contains("buying one costs")
        );
        // Nobody sells one: that is an answer.
        let none = |_| Ok(None);
        let got = made(&asked(Some("Iron Ring"), &["chaos resistance"]), None, none).unwrap();
        assert_eq!(got["to_buy_one"], "nobody sells one now");
        assert_eq!(got["better"], "making it is the only way now");
    }

    #[test]
    fn small_chances_dont_read_as_none() {
        assert_eq!(percent(0.0004), "under 0.1%");
        assert_eq!(percent(0.034), "3.4%");
        assert_eq!(percent(0.25), "25%");
    }
}
