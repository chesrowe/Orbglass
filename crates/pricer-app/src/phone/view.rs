//! What the phone page shows, in words, made from the files the app keeps:
//! the long searches', My shop's, the upgrade watch's and the flip finder's.
//! Read each time it is asked for, so the page is right whichever program
//! wrote them (a long search runs in one of its own).
//!
//! Everything is put in words here and not in the page's script: the rules
//! (what is too cheap, what a gain is over) are the app's own and tested.
//! Fields are named one by one, never a whole listing passed on: a listing
//! can hold what isn't the page's to tell.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use pricer_core::Config;
use pricer_core::flips;
use pricer_core::long_search::{Find, LongState, Status};
use pricer_core::price::{Money, age_text};
use pricer_core::shop::{self, Judged, Shop, Shops, Verdict};
use pricer_core::trade::FetchedItem;
use pricer_core::upgrade_watch::{self, Budget};
use serde::Serialize;

use crate::long_search::{self, ago, clock, stage_label};

/// The finds shown of a search, and the sales of a shop: a phone's screen
/// or two, the rest is for the app's windows.
const FINDS: usize = 3;
const SALES: usize = 10;
/// A reading asked for from the phone that hasn't come after this long
/// isn't said to be on its way any more.
const READING: u64 = 180;
/// A search takes this long to start at most: PoB loads first.
const STARTING: u64 = 180;

/// What was asked for from the phone and takes a while, with when (Unix
/// seconds), so that the page says it is on its way.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    /// The shop read.
    pub shop: u64,
    /// Searches started again, by id.
    pub started: BTreeMap<String, u64>,
}

impl Asked {
    pub fn starting(&self, id: &str, now: u64) -> bool {
        let at = self.started.get(id);
        at.is_some_and(|at| now.saturating_sub(*at) < STARTING)
    }
}

/// A long search as it is kept, with what its files beside it say.
struct Kept {
    id: String,
    state: LongState,
    runs: bool,
    /// Asked to stop, or to hold, and yet to take it up or not.
    stop: bool,
    pause: bool,
    starting: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct View {
    cards: Vec<Card>,
    searches: Vec<Search>,
    shop: ShopView,
    upgrades: Finds,
    flips: Finds,
}

/// A line of the first screen, which opens a screen of its own.
#[derive(Debug, Serialize)]
struct Card {
    id: &'static str,
    name: &'static str,
    /// The game's picture beside it (`server::ART`).
    picture: &'static str,
    say: String,
    more: String,
    /// How many things there wait for a look.
    new: usize,
}

#[derive(Debug, Serialize)]
struct Search {
    id: String,
    name: String,
    goal: String,
    state: &'static str,
    /// Nothing is wrong with it.
    ok: bool,
    trouble: Option<String>,
    gain: Option<String>,
    time: String,
    last: String,
    step: Option<String>,
    finds: Vec<Found>,
    can: Vec<Can>,
}

#[derive(Debug, Serialize)]
struct Found {
    gain: String,
    kind: String,
    items: Vec<String>,
}

/// A button: what it says and what the page sends for it.
#[derive(Debug, Serialize)]
struct Can {
    #[serde(rename = "do")]
    act: &'static str,
    words: &'static str,
}

#[derive(Debug, Default, Serialize)]
struct ShopView {
    gone: Vec<Sold>,
    items: Vec<ForSale>,
    sales: Vec<Sold>,
    /// When it was read.
    read: String,
    /// Said when nothing is for sale.
    none: String,
}

#[derive(Debug, Serialize)]
struct ForSale {
    title: String,
    rarity: &'static str,
    ask: String,
    verdict: String,
    /// The verdict's colour: `.good`, `.bad` or none.
    mood: &'static str,
    up: String,
}

#[derive(Debug, Serialize)]
struct Sold {
    id: Option<String>,
    title: String,
    rarity: &'static str,
    ask: String,
    when: String,
}

#[derive(Debug, Default, Serialize)]
struct Finds {
    say: String,
    finds: Vec<Offer>,
}

#[derive(Debug, Serialize)]
struct Offer {
    new: bool,
    /// The slot an upgrade is for.
    over: Option<String>,
    title: String,
    rarity: &'static str,
    price: String,
    gain: String,
    more: String,
    when: String,
}

/// Everything, read from the files.
pub fn gather(cache_dir: &Path, config: &Config, asked: &Asked) -> View {
    let now = long_search::now();
    let searches = long_search::states(cache_dir)
        .into_iter()
        .map(|(file, state)| {
            let id = search_id(&file);
            let runs = long_search::runs(&state, now);
            Kept {
                runs,
                stop: long_search::stop_path(&file).exists(),
                pause: long_search::pause_path(&file).exists(),
                starting: !runs && asked.starting(&id, now),
                id,
                state,
            }
        })
        .collect();
    let read = |file: &str| std::fs::read_to_string(cache_dir.join(file)).ok();
    let shops = read(shop::FILE)
        .and_then(|t| Shops::from_json(&t).ok())
        .unwrap_or_default();
    // As the My shop tab has it; the league set, else the one read last.
    let account = crate::shop::own_account(config, cache_dir);
    let league = config.league.trim();
    let shop = account
        .as_deref()
        .and_then(|a| shops.latest(a))
        .filter(|s| league.is_empty() || s.league == league);
    // The character being played, as the watch itself has it.
    let upgrades = crate::trader::build_path(None)
        .map(|build| crate::upgrade_watch::kept(cache_dir, &build))
        .unwrap_or_default();
    let flips = read(flips::FILE).map_or_else(Default::default, |t| flips::Watch::from_json(&t));
    view(
        searches,
        shop,
        account.is_some(),
        &upgrades,
        &flips,
        config,
        asked.shop,
        now,
    )
}

#[allow(clippy::too_many_arguments)] // One of each file, and it has one caller.
fn view(
    mut searches: Vec<Kept>,
    shop: Option<&Shop>,
    account: bool,
    upgrades: &upgrade_watch::Watch,
    flips: &flips::Watch,
    config: &Config,
    asked: u64,
    now: u64,
) -> View {
    // The one that runs first, then the one heard of last.
    searches.sort_by_key(|k| std::cmp::Reverse((k.runs, k.starting, k.state.heartbeat)));
    View {
        cards: vec![
            search_card(searches.first(), now),
            shop_card(shop, account, now),
            upgrades_card(upgrades, config),
            flips_card(flips, config),
        ],
        searches: searches.iter().map(|k| search(k, now)).collect(),
        shop: shop_view(shop, account, asked, now),
        upgrades: Finds {
            say: watching(
                config.upgrade_watch,
                &config.upgrade_budget,
                "Trade for items",
            ),
            finds: upgrades.finds.iter().map(|f| upgrade(f, now)).collect(),
        },
        flips: Finds {
            say: watching(config.flip_watch, &config.flip_spend, "the Market's Flips"),
            finds: flips.finds.iter().map(|f| flip(f, now)).collect(),
        },
    }
}

/// What a search is called on the page: its file's name, which is a hash.
pub fn search_id(file: &Path) -> String {
    let name = file.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// "Running", and whether that is as it should be.
fn state_words(k: &Kept) -> (&'static str, bool) {
    let s = &k.state;
    if k.runs {
        // What was asked for is taken up at the search's next step, some
        // minutes later at worst; the button must not look dead till then.
        return match s.status {
            _ if k.stop => ("Stopping", true),
            _ if k.pause && !s.on_hold => ("Pausing", true),
            _ if s.on_hold && !k.pause => ("Resuming", true),
            _ if s.on_hold => ("Paused", true),
            Status::Paused => ("Waiting for the game", true),
            _ if s.trouble.is_some() => ("Held up", false),
            _ => ("Running", true),
        };
    }
    match s.status {
        _ if k.starting => ("Starting", true),
        Status::Failed => ("Failed", false),
        Status::Stopped => ("Stopped", true),
        // It says it runs, and its program is gone: the PC restarted, say.
        Status::Running | Status::Paused => ("Stopped unexpectedly", false),
    }
}

/// The buttons a search has as it stands: none while it is taking one up.
fn can(k: &Kept) -> Vec<Can> {
    let button = |act, words| Can { act, words };
    if !k.runs {
        return if k.starting {
            Vec::new()
        } else {
            vec![button("continue", "Continue")]
        };
    }
    if k.stop || k.pause != k.state.on_hold {
        return Vec::new();
    }
    let mut can = Vec::new();
    if k.state.on_hold {
        can.push(button("resume", "Resume"));
    } else if k.state.takes_pause {
        // One started by an older version would never take it up.
        can.push(button("pause", "Pause"));
    }
    can.push(button("stop", "Stop"));
    can
}

fn best_gain(s: &LongState) -> Option<String> {
    s.best()
        .and_then(|b| s.gain_text(b))
        .filter(|g| g.starts_with('+') && g != "+0.0%")
}

/// When a better build was last found (a line of the tally with a note is
/// something else that happened).
fn last_best(s: &LongState, now: u64) -> Option<String> {
    let at = s.tally.iter().filter(|t| t.note.is_none()).map(|t| t.at);
    at.max().map(|at| ago(at, now))
}

fn search_card(k: Option<&Kept>, now: u64) -> Card {
    let (say, more) = match k {
        None => (
            "No long search yet".into(),
            "Start one in the app's Upgrades window".into(),
        ),
        Some(k) => {
            let s = &k.state;
            let (state, _) = state_words(k);
            (
                match best_gain(s) {
                    Some(gain) => format!("{state}, {gain} over your build"),
                    None => format!("{state}, nothing better yet"),
                },
                match last_best(s, now) {
                    Some(ago) => format!("Last new best {ago}"),
                    None => format!("Searched for {}", clock(s.seconds as u64)),
                },
            )
        }
    };
    Card {
        id: "search",
        name: "Long search",
        picture: "icon-statistics.normal",
        say,
        more,
        new: 0,
    }
}

fn search(k: &Kept, now: u64) -> Search {
    let s = &k.state;
    let (state, ok) = state_words(k);
    let name = Path::new(&s.build).file_stem().unwrap_or_default();
    Search {
        id: k.id.clone(),
        name: name.to_string_lossy().into_owned(),
        goal: s.goal_label.clone(),
        state,
        ok,
        trouble: s.trouble.clone().filter(|_| k.runs).or(s.error.clone()),
        gain: best_gain(s),
        time: clock(s.seconds as u64),
        last: last_best(s, now).unwrap_or_else(|| "none yet".into()),
        step: s.step().filter(|_| k.runs).map(|step| {
            let steps = pricer_core::steps::long_steps(&s.ask);
            pricer_core::steps::line(&steps, step)
        }),
        finds: if s.top.is_empty() {
            // The build changed and nothing is found on it yet: what there
            // was before, each marked so, not an empty page.
            s.earlier()
                .into_iter()
                .take(FINDS)
                .map(|f| found(s, f))
                .collect()
        } else {
            s.top.iter().take(FINDS).map(|f| found(s, f)).collect()
        },
        can: can(k),
    }
}

fn found(s: &LongState, f: &Find) -> Found {
    let mut items = f.items();
    // Dozens of passives read as one line; their names are for the tree.
    let count = |kinds: &[&str]| {
        let of = |m: &&pricer_core::optimize::Move| kinds.contains(&m.kind.as_str());
        f.moves.iter().filter(of).count()
    };
    for (n, one) in [
        (count(&["passive", "respec"]), "passive change"),
        (count(&["gem"]), "support gem change"),
        (count(&["socket", "anoint"]), "rune or anoint change"),
    ] {
        if n > 0 {
            items.push(format!("{n} {one}{}", plural(n)));
        }
    }
    let kind = stage_label(&f.stage);
    Found {
        gain: s.gain_of(f).unwrap_or_default(),
        kind: if s.build_of(f) == s.build_hash {
            kind.to_owned()
        } else {
            format!("{kind}, before your build changed")
        },
        items,
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn at(now: u64) -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(now)
}

/// Items to act on, as the My shop tab puts them first.
fn wrong(v: Verdict) -> bool {
    matches!(
        v,
        Verdict::TooCheap | Verdict::TooDear | Verdict::Sitting | Verdict::Worthless
    )
}

fn shop_card(shop: Option<&Shop>, account: bool, now: u64) -> Card {
    let (say, more) = match shop {
        None if account => ("Not read yet".into(), "Open it to read your shop".into()),
        None => (
            "Whose shop isn't known".into(),
            "Sign in to GGG in the app's Settings".into(),
        ),
        Some(s) => {
            let left = s.gone.len();
            let for_sale = match s.items.len() {
                0 => "Nothing for sale".to_owned(),
                n => format!("{n} for sale"),
            };
            let judged = s.judged(at(now));
            let off = judged.iter().filter(|(_, j)| wrong(j.verdict)).count();
            let prices = match off {
                0 => String::new(),
                1 => "1 price to change".into(),
                n => format!("{n} prices to change"),
            };
            match (left, prices.is_empty()) {
                (0, true) => (for_sale, read_words(s, now)),
                (0, false) => (for_sale, prices),
                (1, _) => ("1 item left your shop. Did it sell?".into(), for_sale),
                (n, _) => (
                    format!("{n} items left your shop. Did they sell?"),
                    for_sale,
                ),
            }
        }
    };
    Card {
        id: "shop",
        name: "My shop",
        picture: "icon-bag.normal",
        say,
        more,
        new: shop.map_or(0, |s| s.gone.len()),
    }
}

fn read_words(s: &Shop, now: u64) -> String {
    format!("Read {}", ago(s.read, now))
}

/// What a listing asks: by the price it was read at, else as the seller
/// wrote it (a currency the rates don't know).
fn asked_for(shop: &Shop, item: &shop::Item) -> String {
    let tag = item.listing.listing.price.as_ref().map(|p| Money {
        amount: p.amount,
        currency: p.currency.clone(),
    });
    tag.or_else(|| item.ask.map(|a| shop.shown(a)))
        .map_or_else(|| "no price".into(), |m| m.to_string())
}

fn shop_view(shop: Option<&Shop>, account: bool, asked: u64, now: u64) -> ShopView {
    let coming = asked > shop.map_or(0, |s| s.read) && now.saturating_sub(asked) < READING;
    let Some(s) = shop else {
        return ShopView {
            none: if account {
                "Your shop hasn't been read yet. Press the button at the top right."
            } else {
                "The app doesn't know whose shop to show: sign in to GGG in its Settings."
            }
            .into(),
            read: if coming { "Reading your shop..." } else { "" }.into(),
            ..ShopView::default()
        };
    };
    let up = |secs: u64| age_text(Duration::from_secs(secs));
    ShopView {
        gone: (s.gone.iter().rev())
            .map(|g| Sold {
                id: Some(g.item.listing.id.clone()),
                title: g.item.title(),
                rarity: rarity(&g.item.listing.item),
                ask: asked_for(s, &g.item),
                when: format!("Gone since {}", ago(g.missed, now)),
            })
            .collect(),
        items: (s.judged(at(now)).into_iter())
            .map(|(item, judged)| ForSale {
                title: item.title(),
                rarity: rarity(&item.listing.item),
                ask: asked_for(s, item),
                verdict: verdict_words(s, judged),
                mood: match judged.verdict {
                    v if wrong(v) => ".bad",
                    Verdict::Fine => ".good",
                    _ => "",
                },
                up: match up(item.up_for(now).as_secs()).as_str() {
                    "now" => "just listed".into(),
                    t => format!("listed {t} ago"),
                },
            })
            .collect(),
        sales: (s.sales.iter().rev().take(SALES))
            .map(|sale| Sold {
                id: None,
                title: sale.title.clone(),
                rarity: "normal",
                ask: sale
                    .ask
                    .map_or_else(String::new, |a| s.shown(a).to_string()),
                when: match sale.up_for() {
                    Some(up) => format!(
                        "{}, after {} on sale",
                        ago(sale.at, now),
                        clock(up.as_secs())
                    ),
                    None => ago(sale.at, now),
                },
            })
            .collect(),
        read: if coming {
            "Reading your shop...".into()
        } else if s.missing > 0 {
            format!(
                "{}. {} more couldn't be read.",
                read_words(s, now),
                s.missing
            )
        } else {
            format!("{}.", read_words(s, now))
        },
        none: "Nothing for sale.".into(),
    }
}

fn verdict_words(s: &Shop, j: Judged) -> String {
    match j.suggest {
        Some(better) => format!("{}: list it for {}", j.verdict.label(), s.shown(better)),
        None => j.verdict.label().to_owned(),
    }
}

/// The page's class for an item's name.
fn rarity(item: &FetchedItem) -> &'static str {
    match item.rarity.as_deref() {
        Some("Unique") => "unique",
        Some("Rare") => "rare",
        Some("Magic") => "magic",
        _ => "normal",
    }
}

/// What a watch is doing, above its finds.
fn watching(on: bool, most: &str, place: &str) -> String {
    match Budget::parse(most) {
        _ if !on => format!("Not looking. Turn it on in the app, under {place}."),
        None => format!("Set the most you'd spend first, in the app under {place}."),
        Some(most) => format!("Looks while the game is open, up to {}.", most.text()),
    }
}

fn watch_card(on: bool, most: &str) -> String {
    match Budget::parse(most) {
        _ if !on => "Turned off in the app".into(),
        None => "Set the most you'd spend, in the app".into(),
        Some(most) => format!("Up to {}, while the game is open", most.text()),
    }
}

fn upgrades_card(w: &upgrade_watch::Watch, config: &Config) -> Card {
    let best = w.finds.iter().max_by(|a, b| a.score.total_cmp(&b.score));
    Card {
        id: "upgrades",
        name: "Upgrades",
        picture: "icon-level-up.normal",
        say: best.map_or_else(
            || "None found right now".into(),
            |f| format!("Best: {} for {}", gain(f.score), price(f.price())),
        ),
        more: watch_card(config.upgrade_watch, &config.upgrade_budget),
        new: w.unseen(),
    }
}

fn flips_card(w: &flips::Watch, config: &Config) -> Card {
    let best = w.finds.iter().max_by(|a, b| a.gain.total_cmp(&b.gain));
    Card {
        id: "flips",
        name: "Flips",
        picture: "coin.normal",
        say: best.map_or_else(
            || "None found right now".into(),
            |f| format!("Best: makes {}", f.makes()),
        ),
        more: watch_card(config.flip_watch, &config.flip_spend),
        new: w.unseen(),
    }
}

fn gain(percent: f64) -> String {
    format!("{percent:+.1}%")
}

fn price(money: Option<Money>) -> String {
    money.map_or_else(|| "no price".into(), |m| m.to_string())
}

fn upgrade(f: &upgrade_watch::Find, now: u64) -> Offer {
    Offer {
        new: !f.seen,
        over: Some(f.label.clone()),
        title: f.title.clone(),
        rarity: rarity(&f.listing.item),
        price: price(f.price()),
        gain: gain(f.score),
        more: f.changes(),
        when: format!("Found {}", ago(f.at, now)),
    }
}

fn flip(f: &flips::Find, now: u64) -> Offer {
    Offer {
        new: !f.seen,
        over: None,
        title: f.name.clone(),
        rarity: rarity(&f.listing.item),
        price: price(f.price()),
        gain: format!("Makes {}", f.makes()),
        more: format!(
            "List it for {}. The next cheapest one costs {}.",
            f.resale, f.next
        ),
        when: format!("Found {}", ago(f.at, now)),
    }
}

#[cfg(test)]
mod tests {
    use pricer_core::shop::{Gone, Item, Worth};
    use serde_json::{Value, json};

    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn shown(
        searches: Vec<Kept>,
        shop: Option<&Shop>,
        flips: &flips::Watch,
        config: &Config,
        asked: u64,
    ) -> Value {
        let none = upgrade_watch::Watch::default();
        json!(view(searches, shop, true, &none, flips, config, asked, NOW))
    }

    fn find(score: f64) -> Find {
        serde_json::from_value(json!({
            "combo": {}, "stage": "gear", "score": score, "worker": 0, "after": null,
            "moves": [], "tried": 1, "tree_alloc": [], "tree_chosen": {}, "found_at": 1,
            "start": 100.0,
        }))
        .unwrap()
    }

    fn state(status: Status, heard: u64) -> LongState {
        LongState {
            build: "C:/Builds/Poison Shadow.xml".into(),
            goal_label: "Skill rotation DPS".into(),
            status,
            heartbeat: NOW - heard,
            seconds: 7500.0,
            seed: Some(find(110.0)),
            top: vec![find(138.2)],
            tally: serde_json::from_value(json!([
                {"at": NOW - 2520, "seconds": 1.0, "stage": "gear", "score": 138.2, "items": []},
            ]))
            .unwrap(),
            ..LongState::default()
        }
    }

    fn kept(state: LongState) -> Kept {
        Kept {
            id: "ab12".into(),
            runs: state.alive(NOW),
            state,
            stop: false,
            pause: false,
            starting: false,
        }
    }

    fn searches(status: Status, heard: u64) -> Vec<Kept> {
        vec![kept(state(status, heard))]
    }

    /// Each state's words and buttons.
    #[test]
    fn the_buttons_fit_how_a_search_stands() {
        let of = |change: &dyn Fn(&mut Kept)| {
            let mut k = kept(state(Status::Running, 5));
            k.state.takes_pause = true;
            change(&mut k);
            let can: Vec<_> = can(&k).iter().map(|c| c.act).collect();
            (state_words(&k).0, can.join(" "))
        };
        assert_eq!(of(&|_| ()), ("Running", "pause stop".into()));
        assert_eq!(of(&|k| k.state.takes_pause = false).1, "stop");
        assert_eq!(of(&|k| k.pause = true), ("Pausing", String::new()));
        assert_eq!(of(&|k| k.stop = true), ("Stopping", String::new()));
        let held = |k: &mut Kept| {
            k.pause = true;
            k.state.on_hold = true;
            k.state.status = Status::Paused;
        };
        assert_eq!(of(&held), ("Paused", "resume stop".into()));
        let resumed = |k: &mut Kept| {
            held(k);
            k.pause = false;
        };
        assert_eq!(of(&resumed), ("Resuming", String::new()));
        // Paused for the game: it goes on by itself.
        let game = of(&|k| k.state.status = Status::Paused);
        assert_eq!(game, ("Waiting for the game", "pause stop".into()));
        let ended = |k: &mut Kept| k.runs = false;
        assert_eq!(of(&ended), ("Stopped unexpectedly", "continue".into()));
        let again = |k: &mut Kept| {
            ended(k);
            k.starting = true;
        };
        assert_eq!(of(&again), ("Starting", String::new()));
    }

    #[test]
    fn a_running_search_says_its_best_and_can_be_stopped() {
        let none = flips::Watch::default();
        let v = shown(
            searches(Status::Running, 5),
            None,
            &none,
            &Config::default(),
            0,
        );
        assert_eq!(v["cards"][0]["say"], "Running, +38.2% over your build");
        assert_eq!(v["cards"][0]["more"], "Last new best 42m 00s ago");
        assert_eq!(v["searches"][0]["name"], "Poison Shadow");
        assert_eq!(v["searches"][0]["id"], "ab12");
        assert_eq!(v["searches"][0]["can"][0]["do"], "stop");
    }

    /// The build changed and nothing is found on it yet: the finds from
    /// before, marked so, each told against the build it was found on.
    #[test]
    fn finds_from_before_the_build_changed_are_shown_till_there_are_others() {
        let mut k = kept(state(Status::Paused, 5));
        for f in &mut k.state.top {
            f.start = Some(f.score / 1.5);
            f.moves = vec![
                serde_json::from_value(json!({
                    "kind": "item", "text": "Belt", "gain": "", "score_after": f.score,
                    "change": {"kind": "alloc", "node": 1},
                }))
                .unwrap(),
            ];
        }
        let now = super::search(&k, 0).finds;
        assert!(!now.is_empty() && !now[0].kind.contains("changed"));
        k.state.build_changed("another".into(), 5);
        let before = super::search(&k, 0).finds;
        assert!(before[0].kind.ends_with(", before your build changed"));
        assert_eq!(before[0].gain, "+50.0%");
    }

    #[test]
    fn a_search_not_heard_of_for_long_has_ended() {
        let none = flips::Watch::default();
        let v = shown(
            searches(Status::Running, 9000),
            None,
            &none,
            &Config::default(),
            0,
        );
        assert_eq!(v["searches"][0]["state"], "Stopped unexpectedly");
        assert_eq!(v["searches"][0]["ok"], false);
        assert_eq!(v["searches"][0]["can"][0]["do"], "continue");
    }

    fn item(id: &str, ask: f64, worth: Option<Worth>) -> Item {
        let listing = serde_json::from_value(json!({
            "id": id,
            "listing": {
                "price": {"type": "~price", "amount": ask, "currency": "exalted"},
                "hideout_token": "a-token",
                "account": {"name": "Me#1234"},
            },
            "item": {"name": "Grim Sever", "typeLine": "Glass Shank", "rarity": "Rare"},
        }))
        .unwrap();
        Item {
            listing,
            ask: Some(ask),
            since: NOW - 7200,
            worth: Some(worth),
            priced: NOW,
            url: None,
        }
    }

    fn a_shop() -> Shop {
        let worth = Worth {
            fast: 90.0,
            fair: 100.0,
            unsure: false,
            at_least: false,
            capped: false,
            worthless: false,
            basis: String::new(),
        };
        Shop {
            read: NOW - 720,
            items: vec![item("a", 10.0, Some(worth))],
            gone: vec![Gone {
                item: item("b", 5.0, None),
                last_seen: NOW - 7200,
                missed: NOW - 3600,
                hinted: false,
            }],
            ..Shop::default()
        }
    }

    #[test]
    fn the_shop_asks_what_sold_and_says_what_to_ask() {
        let none = flips::Watch::default();
        let v = shown(vec![], Some(&a_shop()), &none, &Config::default(), 0);
        assert_eq!(v["cards"][1]["say"], "1 item left your shop. Did it sell?");
        assert_eq!(v["cards"][1]["new"], 1);
        assert_eq!(v["shop"]["gone"][0]["id"], "b");
        let item = &v["shop"]["items"][0];
        assert_eq!(item["verdict"], "Too cheap: list it for 90 ex");
        assert_eq!(item["mood"], ".bad");
        assert_eq!(item["up"], "listed 2h ago");
        assert_eq!(v["shop"]["read"], "Read 12m 00s ago.");
    }

    #[test]
    fn a_reading_asked_for_shows_until_it_came() {
        let none = flips::Watch::default();
        let read = |asked| {
            let v = shown(vec![], Some(&a_shop()), &none, &Config::default(), asked);
            v["shop"]["read"].clone()
        };
        assert_eq!(read(NOW - 20), "Reading your shop...");
        // Read since; and one that never came.
        assert_eq!(read(NOW - 800), "Read 12m 00s ago.");
        assert_eq!(read(NOW - 300), "Read 12m 00s ago.");
    }

    /// The page is read away from home: nothing that acts for the player's
    /// account may be on it, whatever a listing holds.
    #[test]
    fn no_token_account_or_contact_is_on_the_page() {
        let config = Config {
            contact_email: "me@example.com".into(),
            ..Config::default()
        };
        let none = flips::Watch::default();
        let v = shown(
            searches(Status::Running, 5),
            Some(&a_shop()),
            &none,
            &config,
            0,
        )
        .to_string();
        for secret in ["a-token", "Me#1234", "me@example.com", "C:/Builds"] {
            assert!(!v.contains(secret), "{secret}");
        }
    }

    #[test]
    fn a_watch_says_whether_it_looks() {
        let mut config = Config::default();
        let say = |c: &Config| {
            let v = shown(vec![], None, &flips::Watch::default(), c, 0);
            v["flips"]["say"].as_str().unwrap().to_owned()
        };
        assert!(say(&config).starts_with("Not looking."));
        config.flip_watch = true;
        assert!(say(&config).starts_with("Set the most you'd spend first"));
        config.flip_spend = "5 divine".into();
        assert_eq!(
            say(&config),
            "Looks while the game is open, up to 5 divine."
        );
    }
}
