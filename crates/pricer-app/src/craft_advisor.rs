//! The crafting advisor's part between its sums (`pricer_core::craft::
//! advisor`) and its screen (`gui/advisor.rs`): which item is being crafted,
//! what is asked of the trade site and when, and the answer worked out again
//! as prices come in.
//!
//! How it goes, as Ches asked for it (2026-12-26): an item is brought in, by
//! the price check key while the advisor is on screen or from a price check's
//! Craft button. The crafts show at once, by estimates; then a few real trade
//! searches, the first few quickly, settle what the results that matter sell
//! for, and a craft is advised once those show that it pays. The player does
//! the steps in the game and presses the price check key on the item: it is
//! known as the one being crafted ([`Follow`]), so no price check opens; its
//! new modifiers are read and the next steps show. Nothing waits for a
//! Path of Building import.
//!
//! Nothing here draws, and only [`Ask::answer`] touches the network, so its
//! rules are tested on any system.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pricer_core::craft::advisor::{self, Bench, Costs, Look, Market};
use pricer_core::craft::advisor_words::{self as words, Outcome, Step};
use pricer_core::craft::item::copy_text;
use pricer_core::craft::kit::{Kit, Pool};
use pricer_core::craft::listings::Listed;
use pricer_core::craft::orbs::{self, CraftItem};
use pricer_core::craft::pool;
use pricer_core::craft::session::Session;
use pricer_core::item::Rarity;
use pricer_core::price::{Money, Rates};
use pricer_core::shop::Worth;
use pricer_core::upgrade_watch::Budget;
use pricer_core::{ParsedItem, craft::priced};
use pricer_net::{NetError, Pricer};

/// How many real prices the answer for a base rests on at most. Each is a
/// whole price check, against limits that hold for all the player does. It
/// was six until a friend who kept running into them (2026-12-27) had each
/// item use four or more, then three and four. Six again since a craft is
/// advised only once a search has shown that it pays (2026-12-29): they stop as
/// soon as none could show a better one, so few items take them all, and only
/// the first go quickly, while the trade site has had few requests
/// ([`Advisor::heard`]).
const CHECKS: usize = 6;
/// Between two trade searches while few requests went lately. A person
/// checking prices by hand is no slower.
const QUICK: Duration = Duration::from_secs(4);
/// How long prices are believed, the currencies' and the items'.
pub(crate) const FRESH: Duration = Duration::from_secs(3600);
/// After a failure that names no wait of its own.
pub(crate) const DOWN_WAIT: Duration = Duration::from_secs(60);

/// Which items copied in the game go to the advisor, not to a price check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Follow {
    /// Nothing is being crafted: the first piece of gear copied is it.
    Any,
    /// The item being crafted, as it comes back after a step. The game's
    /// copy has nothing that names one item for sure, so it is known by
    /// what no currency changes: its base and item level.
    Only { base: String, item_level: u32 },
    /// Something is being made ("Make an item"): any item of its base.
    Base(String),
}

impl Follow {
    /// Whether `item` is for the advisor.
    pub fn takes(&self, item: &ParsedItem) -> bool {
        // What the simulator can't craft is price checked as ever.
        let gear = matches!(item.rarity, Rarity::Normal | Rarity::Magic | Rarity::Rare)
            && item.item_level.is_some()
            && pricer_core::category::trade_category(item)
                .is_some_and(|c| !pricer_core::pob::slots_for(c).is_empty());
        gear && match self {
            Follow::Any => true,
            Follow::Only { base, item_level } => {
                item.base_type.as_deref() == Some(base.as_str())
                    && item.item_level == Some(*item_level)
            }
            Follow::Base(base) => item.base_type.as_deref() == Some(base.as_str()),
        }
    }
}

/// One craft, ready to show. Sums are in Exalted Orbs.
#[derive(Debug, Clone)]
pub struct Craft {
    pub name: String,
    /// What the first step uses up, by the game's names.
    pub uses: Vec<String>,
    pub cost: f64,
    /// The first step is done several times: `cost` is each one's.
    pub repeats: bool,
    /// The average profit over selling the item as it is, by the estimates.
    pub profit: f64,
    /// The same by prices searches really found: what the steps are advised
    /// for.
    pub low: f64,
    /// How often it ends worse off, 0 to 1.
    pub losing: f64,
    pub spend_most: f64,
    pub steps: Vec<Step>,
    pub results: Vec<Outcome>,
    /// Which of the item's good modifiers it can take, and what that costs,
    /// in words; `None` when they are all safe.
    pub risk: Option<String>,
    /// That it usually loses money, and what its average rests on, in words;
    /// `None` for one that doesn't ([`words::long_shot`]).
    pub long_shot: Option<String>,
}

/// Where the price of the item in hand comes from. The advice stands on it:
/// what a craft makes is counted from there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// A trade search for this very item, by the price check's own rules.
    Searched,
    /// None was made yet: an estimate, from other items' prices.
    NotYet,
    /// One was, and nothing like it is on sale: an estimate too.
    NobodySells,
}

/// The advisor's answer for the item as it is.
#[derive(Debug, Clone)]
pub struct Answer {
    /// What it sells for now.
    pub now: f64,
    pub crafts: Vec<Craft>,
    /// The step instead of a craft, when none is shown to make money by real
    /// prices.
    pub sell: Option<Step>,
    /// One might, by the estimates alone.
    pub unsure: bool,
    /// Currencies with no price: what uses them isn't tried.
    pub unpriced: Vec<String>,
    pub over_budget: usize,
    /// What `now` rests on.
    pub own: Own,
    /// How many listings of other items the prices rest on besides the
    /// searches.
    pub listings: usize,
    /// The item whose real price would settle the most, and its look.
    to_price: Option<(Look, CraftItem)>,
    /// The item's own look.
    look: Look,
}

impl Answer {
    /// Which craft's steps go under "Do this", when `opened` is the one the
    /// player opened: `None` while the thing to do is to sell.
    pub fn doing(&self, opened: Option<usize>) -> Option<usize> {
        opened.or(self.sell.is_none().then_some(0))
    }

    /// Whether the steps of `craft` wait for the item's own price: they can
    /// take a good modifier, and until that price is in nobody knows what is
    /// at stake. (By the ratings alone Ches's ring of 131 divines looked like
    /// 69 Exalted Orbs, and the advice was the step that ruined it.)
    pub fn holds_back(&self, craft: &Craft) -> bool {
        craft.risk.is_some() && self.own == Own::NotYet
    }
}

/// What one answer is worked out from.
struct Question {
    /// Every rare the app saw on sale lately.
    seen: Arc<Vec<Listed>>,
    session: Session,
    pool: Pool,
    costs: Arc<Costs>,
    market: Market,
    /// What is left of it, in Exalted Orbs, and what went on the item before.
    budget: f64,
    spent: f64,
    rates: Rates,
    key: String,
}

fn answer(kit: &Kit, q: &Question, stop: &dyn Fn() -> bool) -> Option<Answer> {
    let bench = Bench::new(kit, &q.session, &q.pool);
    let look = bench.look(&q.session.item);
    let mut known = q.market.clone();
    let listings = known.learn_listings(&q.seen, &bench, &look);
    // Against the whole budget: what is left of it shrinks with each step, and
    // the item is no dearer for that.
    let market = known.guarded(&q.session.item, &look, q.budget + q.spent);
    // The same luck every time: the answer changes with the prices, never
    // by itself.
    const SEED: u64 = 1;
    let got = advisor::advise(&bench, &q.session, &q.costs, &market, q.budget, SEED, stop)?;
    let sell = got.sell().then(|| {
        // Nothing left that the budget pays for, because of what went before.
        if got.crafts.is_empty() && got.over_budget > 0 && q.spent > 0.0 {
            words::spent_step(&q.session, got.now)
        } else if got.unsure() {
            words::unsure_step(&q.session, got.now)
        } else {
            words::sell_step(&q.session, got.now)
        }
    });
    let say = |exalted: f64| shown(exalted, Some(&q.rates)).to_string();
    let unsure = got.unsure();
    let to_price = got.to_price(&known).map(|item| {
        let item = advisor::worded(&item, kit);
        (bench.look(&item), item)
    });
    let crafts = got
        .crafts
        .iter()
        .map(|a| {
            let results = words::outcomes(a, &q.session, &bench, kit, &market, got.now);
            let mut steps = words::steps(
                &a.first, &q.session, &bench, kit, &q.costs, &results, &q.key,
            );
            let again = words::again_step(a, &q.session, &market, &say);
            let mut name = words::short_name(&a.first, &kit.data);
            let repeats = again.is_some();
            if repeats {
                name += ", several times";
            }
            steps.extend(again);
            let risk = words::risk(a, &q.session, &bench, &market)
                .map(|r| words::risk_line(&r, &q.session, got.now, &say));
            let long_shot = words::long_shot(a.losing)
                .then(|| words::long_shot_line(a.losing, a.profit, &results, &say));
            Craft {
                name,
                uses: a.uses.clone(),
                cost: a.cost,
                repeats,
                profit: a.profit,
                low: a.low,
                losing: a.losing,
                spend_most: a.spend_most,
                steps,
                results,
                risk,
                long_shot,
            }
        })
        .collect();
    Some(Answer {
        now: got.now,
        crafts,
        sell,
        unsure,
        unpriced: got.unpriced,
        over_budget: got.over_budget,
        to_price,
        own: match q.market.own_price(&q.session.item, &look) {
            Some(Some(_)) => Own::Searched,
            Some(None) => Own::NobodySells,
            None => Own::NotYet,
        },
        look,
        listings,
    })
}

/// An item's modifiers in one line, for the log.
fn mods_of(item: &CraftItem) -> String {
    let mods: Vec<String> = item.mods.iter().map(|m| m.lines.join(" / ")).collect();
    format!("[{}]", mods.join("; "))
}

/// The item being crafted.
struct Brought {
    /// As it was last copied.
    found: ParsedItem,
    session: Session,
    pool: Pool,
    /// Its own price was asked for, or needn't be.
    own_asked: bool,
    /// Changed since by a result picked in the window: the copy is older.
    by_hand: bool,
    /// What the steps done on it have cost so far, in Exalted Orbs. The
    /// budget is for one item altogether: without this every orb of a row of
    /// them would find it whole again, and the row would never end.
    spent: f64,
    /// What it really sold for before it last changed ([`Own::Searched`]),
    /// to say so when a step made it worth less ([`Advisor::lost_from`]).
    sold_for: Option<f64>,
}

/// An answer being worked out on a thread of its own.
struct Working {
    stop: Arc<AtomicBool>,
    done: Arc<Mutex<Option<Option<Answer>>>>,
}

impl Drop for Working {
    /// Nobody waits for it any more: the item or the budget changed.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A question for the network, answered with its number.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// What these currencies cost.
    Costs(Vec<String>),
    /// What this item sells for.
    Price(u64, Box<ParsedItem>),
    /// What one with everything this item has would cost to buy.
    Buy(u64, Box<ParsedItem>),
}

/// Why a question has no answer, and when to ask again (the wait the server
/// named, if it did).
#[derive(Debug, Clone)]
pub struct Refused {
    pub why: String,
    pub wait: Option<Duration>,
    /// It is about this item alone: the others are still worth asking for.
    pub this_item: bool,
}

impl From<&NetError> for Refused {
    fn from(e: &NetError) -> Refused {
        Refused {
            why: e.to_string(),
            wait: match e {
                NetError::RateLimited { retry_in }
                | NetError::Penalized { retry_in, .. }
                | NetError::FailedRecently { retry_in, .. } => Some(*retry_in),
                _ => None,
            },
            this_item: crate::shop::about_the_item(e),
        }
    }
}

/// The network's answer to an [`Ask`].
pub enum Reply {
    Costs(Result<(Costs, Rates), NetError>),
    /// With the question's number; `None` inside: nothing like it is on sale.
    Worth(u64, Result<Option<Worth>, NetError>),
}

impl Ask {
    /// Asks poe.ninja or the trade site. The one place that says which
    /// question goes where, for the window and for `make-item`. `Err`: no
    /// request can be sent, and why.
    pub async fn answer(self, pricer: Result<&Pricer, String>) -> Reply {
        let pricer = pricer.map_err(NetError::NotReady);
        match self {
            Ask::Costs(names) => Reply::Costs(match pricer {
                Ok(p) => p.exalted_prices(&names).await,
                Err(e) => Err(e),
            }),
            Ask::Buy(n, item) => Reply::Worth(
                n,
                match pricer {
                    Ok(p) => p.buy_worth(&item).await,
                    Err(e) => Err(e),
                },
            ),
            Ask::Price(n, item) => Reply::Worth(
                n,
                match pricer {
                    Ok(p) => p.craft_worth(&item).await,
                    Err(e) => Err(e),
                },
            ),
        }
    }
}

/// What the currencies cost.
pub(crate) struct Priced {
    pub costs: Arc<Costs>,
    pub rates: Rates,
    /// For which base (each uses its own essences and bones), and when.
    pub base: String,
    pub at: Instant,
}

impl Priced {
    /// Whether it still holds for `base`.
    pub fn holds(&self, base: &str) -> bool {
        self.base == base && self.at.elapsed() < FRESH
    }
}

/// An amount of Exalted Orbs as prices are shown: in divines once it is
/// worth one. Its sign goes with it.
pub(crate) fn shown(exalted: f64, rates: Option<&Rates>) -> Money {
    let shown = rates.and_then(|r| {
        let value = r.to_primary(exalted.abs(), "exalted")?;
        r.show(value, "exalted")
    });
    let mut money = shown.unwrap_or(Money {
        amount: exalted.abs(),
        currency: "exalted".into(),
    });
    // Whole orbs: these are averages, and a decimal would claim more.
    if money.currency == "exalted" && money.amount >= 10.0 {
        money.amount = money.amount.round();
    } else if money.amount >= 0.1 {
        money.amount = (money.amount * 10.0).round() / 10.0;
    }
    // Less than that is shown as it is (0.021): a plain orb rounded to 0
    // read as free.
    money.amount *= exalted.signum();
    money
}

pub struct Advisor {
    /// Its tab is on screen.
    pub open: bool,
    /// The most to spend, as the config writes it: `1 divine`.
    pub budget: String,
    waiting: Option<ParsedItem>,
    item: Option<Brought>,
    /// Why the item brought can't be crafted.
    pub problem: Option<String>,
    priced: Option<Priced>,
    /// The base whose currencies' prices were asked for, while they are:
    /// another item can be brought before the answer comes.
    costs_asked: Option<String>,
    /// What each base's items sell for, learned from real prices, and since
    /// when.
    markets: HashMap<String, (Market, Instant)>,
    /// The item asked about: its number, base, look and itself.
    asking: Option<(u64, String, Look, CraftItem)>,
    count: u64,
    /// Every rare the app saw on sale lately, the ordinary price checks' too
    /// ([`Pricer::listings_seen`]).
    seen: Arc<Vec<Listed>>,
    /// Few requests went to the trade site lately: the next may follow soon.
    quick: bool,
    /// Nothing is asked before this.
    not_before: Option<Instant>,
    /// Between two trade searches.
    pause: Duration,
    /// Why the last question went unanswered.
    pub note: Option<String>,
    /// Something changed since the answer was worked out.
    stale: bool,
    working: Option<Working>,
    pub answer: Option<Answer>,
    /// The craft the player opened to see its steps; `None` for the best
    /// thing to do, whatever that is ([`Answer::doing`]).
    pub shown: Option<usize>,
    /// Which of its results is open, for the player to pick what came up.
    pub picking: Option<usize>,
}

impl Advisor {
    /// `pause`: between two trade searches (`crate::shop::pause`).
    pub fn new(budget: &str, pause: Duration) -> Advisor {
        Advisor {
            open: false,
            budget: budget.to_owned(),
            waiting: None,
            item: None,
            problem: None,
            priced: None,
            costs_asked: None,
            markets: HashMap::new(),
            asking: None,
            count: 0,
            seen: Arc::default(),
            quick: false,
            not_before: None,
            pause,
            note: None,
            stale: false,
            working: None,
            answer: None,
            shown: None,
            picking: None,
        }
    }

    /// An item to craft, or the one being crafted as a step left it. Opened
    /// once the simulator's data is in ([`Self::tick`]).
    pub fn bring(&mut self, item: ParsedItem) {
        self.waiting = Some(item);
    }

    /// Puts the item away, for another to be brought.
    pub fn put_away(&mut self) {
        self.waiting = None;
        self.item = None;
        self.problem = None;
        self.changed();
        self.answer = None;
    }

    /// Which copied items are for it now; `None` while it isn't on screen.
    pub fn follow(&self) -> Option<Follow> {
        self.open.then(|| match &self.item {
            None => Follow::Any,
            Some(b) => Follow::Only {
                base: b.session.base.name.clone(),
                item_level: b.session.item.item_level,
            },
        })
    }

    pub fn session(&self) -> Option<&Session> {
        self.item.as_ref().map(|b| &b.session)
    }

    /// The base's pool, for the tiers.
    pub fn entries<'a>(&self, kit: &'a Kit) -> Vec<pool::Entry<'a>> {
        self.item
            .as_ref()
            .map(|b| kit.entries(&b.pool))
            .unwrap_or_default()
    }

    /// The item's picture and name plate come from the copy.
    pub fn found(&self) -> Option<&ParsedItem> {
        self.item.as_ref().map(|b| &b.found)
    }

    /// The item as it is now, for the simulator to open.
    pub fn to_simulate(&self) -> Option<ParsedItem> {
        let b = self.item.as_ref()?;
        let mut item = b.found.clone();
        if b.by_hand {
            item = priced::as_checked(&b.found, &b.session.item, |_| None);
            item.copied = copy_text(&b.found.copied, &b.session.item);
        }
        Some(item)
    }

    /// The answer no longer fits: it is worked out again.
    fn changed(&mut self) {
        self.stale = true;
        self.working = None;
    }

    pub fn set_budget(&mut self, text: String) {
        if self.budget != text {
            self.budget = text;
            self.changed();
        }
    }

    /// The player opens a craft's steps (`None`: back to the best thing to
    /// do). The best craft isn't kept open when it is what the app would
    /// show by itself: a better one found later takes its place.
    pub fn show(&mut self, craft: Option<usize>) {
        let best = self.answer.as_ref().and_then(|a| a.doing(None));
        self.shown = craft.filter(|_| craft != best);
        self.picking = None;
    }

    /// What was done on the item so far, by the steps shown each time it came
    /// back changed, in Exalted Orbs.
    pub fn spent(&self) -> f64 {
        self.item.as_ref().map_or(0.0, |b| b.spent)
    }

    /// What the step on screen costs: what the player used when the item
    /// comes back changed. (They may have done something else. The game's
    /// copy doesn't say, and the step they were told is the best guess.)
    fn step_cost(&self) -> f64 {
        self.answer
            .as_ref()
            .and_then(|a| a.crafts.get(a.doing(self.shown)?))
            .map_or(0.0, |c| c.cost)
    }

    /// The log's lines about the crafting: enough to trace afterwards what the
    /// player was told, what they had then, and what they had next. (Ches
    /// asked for them on 2026-12-29: how a ring of about 131 divines was
    /// ruined had to be pieced together from the prices it left behind.)
    fn advice_line(&self) -> Option<String> {
        let (b, a) = (self.item.as_ref()?, self.answer.as_ref()?);
        let told = match (&a.sell, a.crafts.first()) {
            (Some(s), _) => s.title.clone(),
            (None, Some(c)) => c.uses.join(" + "),
            (None, None) => "nothing within the budget".into(),
        };
        let others: Vec<String> = a
            .crafts
            .iter()
            .map(|c| {
                format!(
                    "{} (costs {:.1}, profit {:.1} to {:.1}, loses {:.2}{})",
                    c.uses.join(" + "),
                    c.cost,
                    c.low,
                    c.profit,
                    c.losing,
                    c.risk
                        .as_ref()
                        .map(|r| format!(", {r}"))
                        .unwrap_or_default(),
                )
            })
            .collect();
        Some(format!(
            "advice for {}: {told}. Now {:.1} exalted ({:?}, {} searches, {} listings). Budget {}, spent {:.1}. \
             Crafts: {}",
            mods_of(&b.session.item),
            a.now,
            a.own,
            self.checks(),
            a.listings,
            self.budget,
            b.spent,
            others.join("; "),
        ))
    }

    /// The item as the step left it, beside what it was and what the player
    /// had been told to use.
    fn change_line(&self, after: &CraftItem, how: &str) -> String {
        let told = self
            .answer
            .as_ref()
            .and_then(|a| match a.doing(self.shown) {
                Some(i) => a.crafts.get(i).map(|c| c.uses.join(" + ")),
                None => a.sell.as_ref().map(|s| s.title.clone()),
            });
        // Another item altogether has no "before".
        let before = self
            .item
            .as_ref()
            .map(|b| &b.session.item)
            .filter(|b| b.base == after.base && b.item_level == after.item_level);
        format!(
            "{} (item level {}) {how}. Told: {}. Sold for {:?} exalted. Before {}. After {}. {}",
            after.base,
            after.item_level,
            told.as_deref().unwrap_or("nothing yet"),
            self.real_price(),
            before.map_or("not known".into(), mods_of),
            mods_of(after),
            before
                .map(|b| words::what_changed(b, after))
                .unwrap_or_default(),
        )
    }

    /// What the item in hand really sells for, or did before its last changes
    /// if it was changed faster than it could be searched for. An estimate
    /// never counts: a "loss" from one would only be the guess put right.
    fn real_price(&self) -> Option<f64> {
        match &self.answer {
            Some(a) if a.own == Own::Searched => Some(a.now),
            _ => self.item.as_ref()?.sold_for,
        }
    }

    /// What the item sold for before, when it now sells for clearly less.
    /// Both are real prices. (Ches's ring, 2026-12-29: a step took it from
    /// about 131 divines to 4, and the window didn't say a word.)
    ///
    /// The answer is given: the window takes it out of the advisor while it
    /// draws, and asked for here it was never there, so nothing was said.
    pub fn lost_from(&self, a: &Answer) -> Option<f64> {
        // Two searches for one item differ by some: sellers come and go.
        const CLEARLY: f64 = 0.75;
        let b = self.item.as_ref()?;
        b.sold_for
            .filter(|before| a.own == Own::Searched && a.now < before * CLEARLY)
    }

    /// The player says which result came up, instead of copying the item.
    pub fn got(&mut self, item: CraftItem) {
        let cost = self.step_cost();
        let sold_for = self.real_price();
        tracing::info!("crafting: {}", self.change_line(&item, "picked by hand"));
        if let Some(b) = &mut self.item {
            b.sold_for = sold_for;
            b.spent += cost;
            b.session = Session::new(item, b.session.base.clone());
            b.own_asked = false;
            b.by_hand = true;
        }
        self.shown = None;
        self.picking = None;
        self.answer = None;
        self.changed();
    }

    /// A budget in Exalted Orbs; `None` when none is set, or no rate says.
    fn budget_exalted(&self) -> Option<f64> {
        let rates = self.priced.as_ref().map(|p| &p.rates);
        Budget::parse(&self.budget)?.exalted(rates)
    }

    fn market(&self) -> Market {
        self.session()
            .and_then(|s| self.markets.get(&s.base.name))
            .filter(|(_, since)| since.elapsed() < FRESH)
            .map(|(m, _)| m.clone())
            .unwrap_or_default()
    }

    /// How many real trade searches the prices rest on.
    pub fn checks(&self) -> usize {
        self.market().checks()
    }

    /// What it costs to know: the currencies' prices are in.
    pub fn has_costs(&self) -> bool {
        self.priced.is_some()
    }

    pub fn has_budget(&self) -> bool {
        Budget::parse(&self.budget).is_some()
    }

    pub fn working(&self) -> bool {
        self.working.is_some() || self.stale
    }

    /// A trade search is out, or another will follow.
    pub fn pricing(&self) -> bool {
        self.asking.is_some() || self.next_price().is_some()
    }

    /// Called each frame while the tab is on screen: takes in an item or an
    /// answer, and starts working one out. `wake` is called from the thread
    /// once it is done.
    pub fn tick(&mut self, kit: &Arc<Kit>, key: &str, wake: impl Fn() + Send + 'static) {
        if let Some(item) = self.waiting.take() {
            self.open_item(kit, item);
        }
        let done = self
            .working
            .as_ref()
            .and_then(|w| w.done.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(answer) = done {
            self.working = None;
            if let Some(answer) = answer {
                // The same craft stays open when the order changed under it.
                let open = self.answer.as_ref().and_then(|a| a.crafts.get(self.shown?));
                // By what it uses, not its name: whether it is done once or
                // several times can change with the prices.
                self.shown = open.and_then(|c| answer.crafts.iter().position(|n| n.uses == c.uses));
                self.answer = Some(answer);
                if let Some(line) = self.advice_line() {
                    tracing::info!("crafting: {line}");
                }
            }
        }
        if !self.stale || self.working.is_some() {
            return;
        }
        let (Some(b), Some(p), Some(budget)) = (&self.item, &self.priced, self.budget_exalted())
        else {
            return;
        };
        if p.base != b.session.base.name {
            return;
        }
        let q = Question {
            seen: Arc::clone(&self.seen),
            session: b.session.clone(),
            pool: b.pool.clone(),
            costs: Arc::clone(&p.costs),
            market: self.market(),
            budget: (budget - b.spent).max(0.0),
            spent: b.spent,
            rates: p.rates.clone(),
            key: key.to_owned(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(Mutex::new(None));
        let (kit, stopped, out) = (Arc::clone(kit), Arc::clone(&stop), Arc::clone(&done));
        let started = std::thread::Builder::new()
            .name("craft advisor".into())
            .spawn(move || {
                let got = answer(&kit, &q, &|| stopped.load(Ordering::Relaxed));
                *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(got);
                wake();
            });
        match started {
            Ok(_) => {
                self.stale = false;
                self.working = Some(Working { stop, done });
            }
            Err(e) => self.note = Some(format!("The calculation couldn't be started: {e}")),
        }
    }

    fn open_item(&mut self, kit: &Kit, item: ParsedItem) {
        self.problem = None;
        let cost = self.step_cost();
        let sold_for = self.real_price();
        self.shown = None;
        match kit.open(&item) {
            Ok((session, pool)) => {
                // Copied again with nothing changed: nothing to work out.
                if self
                    .item
                    .as_ref()
                    .is_some_and(|b| b.session.item == session.item)
                {
                    return;
                }
                tracing::info!("crafting: {}", self.change_line(&session.item, "copied"));
                self.answer = None;
                self.picking = None;
                // The one being crafted, by what `Follow` knows it by; a
                // Craft button can bring any other.
                let same = self.item.as_ref().filter(|b| {
                    b.session.base.name == session.base.name
                        && b.session.item.item_level == session.item.item_level
                });
                // After a result picked by hand, the same modifiers only bring
                // the item's real rolls: that step is counted already, and the
                // next one isn't done. (No step the advisor tells of changes
                // the rolls alone.)
                let same_mods = |b: &&Brought| {
                    let ids = |i: &CraftItem| {
                        let mut ids: Vec<_> = i.mods.iter().map(|m| m.id.clone()).collect();
                        ids.sort();
                        ids
                    };
                    b.by_hand
                        && b.session.item.rarity == session.item.rarity
                        && ids(&b.session.item) == ids(&session.item)
                };
                let cost = if same.filter(same_mods).is_some() {
                    0.0
                } else {
                    cost
                };
                let spent = same.map_or(0.0, |b| b.spent + cost);
                let sold_for = same.and(sold_for);
                self.item = Some(Brought {
                    found: item,
                    session,
                    pool,
                    own_asked: false,
                    by_hand: false,
                    spent,
                    sold_for,
                });
                self.changed();
            }
            Err(e) => {
                self.item = None;
                self.answer = None;
                self.problem = Some(e);
            }
        }
    }

    /// The next item to price: the one in hand first (all else is judged
    /// against it), then those the answer hangs on.
    fn next_price(&self) -> Option<(Look, CraftItem)> {
        let (b, a) = (self.item.as_ref()?, self.answer.as_ref()?);
        // Each step of a craft brings the item back changed, and each new
        // base brings another: a search for one whose good modifiers weren't
        // searched for within the hour. By its score alone, a ring that had
        // just lost its best modifier went on at the old price
        // ([`Market::own_price`]).
        if !b.own_asked && a.own == Own::NotYet {
            return Some((a.look.clone(), b.session.item.clone()));
        }
        if self.market().searches() >= CHECKS {
            return None;
        }
        a.to_price.clone()
    }

    /// What to ask the network now, noted as asked.
    pub fn ask(&mut self, kit: &Kit) -> Option<Ask> {
        if !self.open || self.not_before.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        let b = self.item.as_ref()?;
        let base = &b.session.base.name;
        let costs = self.priced.as_ref().is_some_and(|p| p.holds(base));
        if !costs {
            if self.costs_asked.is_some() {
                return None;
            }
            self.costs_asked = Some(base.clone());
            return Some(Ask::Costs(advisor::currencies(kit, &b.session)));
        }
        // Not while an answer is being worked out: it may want another item.
        if self.asking.is_some() || self.working() {
            return None;
        }
        let (look, item) = self.next_price()?;
        let b = self.item.as_mut()?;
        let entries = kit.entries(&b.pool);
        let tier = |id: &str| Some(orbs::tier(kit.find(id)?, &entries) as u32);
        let checked = priced::as_checked(&b.found, &item, tier);
        b.own_asked = true;
        self.count += 1;
        self.asking = Some((self.count, b.session.base.name.clone(), look, item));
        Some(Ask::Price(self.count, Box::new(checked)))
    }

    /// How long until it may ask again, to be woken then.
    pub fn wake(&self) -> Option<Duration> {
        self.not_before?.checked_duration_since(Instant::now())
    }

    pub fn costs_answered(&mut self, result: Result<(Costs, Rates), Refused>) {
        let asked = self.costs_asked.take();
        match result {
            Ok((costs, rates)) => {
                self.note = None;
                // For the base they were asked for, not the one in hand:
                // another may have been brought meanwhile, and then its
                // own are asked for next.
                if let Some(base) = asked {
                    self.priced = Some(Priced {
                        costs: Arc::new(costs),
                        rates,
                        base,
                        at: Instant::now(),
                    });
                }
                self.changed();
            }
            Err(e) => self.refused(e),
        }
    }

    /// What came with an answer, told before it: the rares the app has seen on
    /// sale, and whether few requests went to the trade site lately. The first
    /// searches then follow each other at once, where each used to wait half a
    /// minute: the advice stood on one search for as long (Ches, 2026-12-29).
    /// After those the slow pace holds, which never drew a block
    /// ([`crate::shop::pause`]).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn heard(&mut self, seen: Arc<Vec<Listed>>, quick: bool) {
        self.seen = seen;
        self.quick = quick;
    }

    /// What the item asked about as `n` sells for, in Exalted Orbs; `None`
    /// inside: nothing like it is on sale.
    pub fn price_answered(&mut self, n: u64, result: Result<Option<f64>, Refused>) {
        let Some((_, base, look, item)) = self.asking.take_if(|(asked, ..)| *asked == n) else {
            return;
        };
        let answered = match result {
            Ok(price) => {
                self.note = None;
                price
            }
            // The site couldn't take this one: as good as no price.
            Err(e) if e.this_item => {
                self.note = Some(e.why);
                None
            }
            Err(e) => {
                // Asked again after the wait: the item in hand too.
                if let Some(b) = &mut self.item {
                    b.own_asked = false;
                }
                return self.refused(e);
            }
        };
        let (market, _) = match self.markets.get_mut(&base) {
            Some(kept) if kept.1.elapsed() < FRESH => kept,
            _ => {
                self.markets
                    .insert(base.clone(), (Market::default(), Instant::now()));
                self.markets.get_mut(&base).expect("just put in")
            }
        };
        // What it was searched as, and the answer: the whole advice is worked
        // out from these few prices.
        tracing::info!(
            base,
            mods = %mods_of(&item),
            score = look.score,
            exalted = ?answered,
            "crafting: priced by a trade search"
        );
        market.learn_item(&item, look, answered);
        let pause = if self.quick {
            self.pause.min(QUICK)
        } else {
            self.pause
        };
        self.not_before = Some(Instant::now() + pause);
        self.changed();
    }

    /// Nothing more is asked until the wait is over (rule 4: never retried
    /// in a loop).
    fn refused(&mut self, e: Refused) {
        let wait = e.wait.map_or(DOWN_WAIT, |w| w + self.pause);
        self.not_before = Some(Instant::now() + wait);
        self.note = Some(e.why);
    }

    /// An amount of Exalted Orbs as prices are shown.
    pub fn money(&self, exalted: f64) -> Money {
        shown(exalted, self.priced.as_ref().map(|p| &p.rates))
    }

    /// Nothing is out or due: what is on screen stays as it is.
    pub fn settled(&self) -> bool {
        if !self.open || (self.item.is_none() && self.waiting.is_none()) {
            return true;
        }
        self.waiting.is_none()
            && self.costs_asked.is_none()
            && self.asking.is_none()
            && (self.wake().is_some()
                || !self.has_budget()
                || (self.priced.is_some() && !self.working() && self.next_price().is_none()))
    }

    /// For the harness.
    pub fn state(&self) -> serde_json::Value {
        let step = |s: &Step| serde_json::json!({"title": s.title, "note": s.note, "cost": s.cost});
        serde_json::json!({
            "budget": self.budget,
            "spent": self.spent(),
            "lost_from": self.answer.as_ref().and_then(|a| self.lost_from(a)),
            "problem": self.problem,
            "note": self.note,
            "checks": self.checks(),
            "working": self.working(),
            "item": self.session().map(|s| serde_json::json!({
                "base": s.base.name,
                "rarity": format!("{:?}", s.item.rarity),
                "mods": s.item.mods.iter().map(|m| m.lines.join(" / ")).collect::<Vec<_>>(),
            })),
            "answer": self.answer.as_ref().map(|a| serde_json::json!({
                "now": a.now,
                "own": format!("{:?}", a.own),
                "listings": a.listings,
                "sell": a.sell.as_ref().map(step),
                "unsure": a.unsure,
                "unpriced": a.unpriced,
                "over_budget": a.over_budget,
                "crafts": a.crafts.iter().map(|c| serde_json::json!({
                    "name": c.name,
                    "uses": c.uses,
                    "cost": c.cost,
                    "profit": c.profit,
                    "low": c.low,
                    "losing": c.losing,
                    "risk": c.risk,
                    "long_shot": c.long_shot,
                    "waits": a.holds_back(c),
                    "spend_most": c.spend_most,
                    "steps": c.steps.iter().map(step).collect::<Vec<_>>(),
                    "results": c.results.iter().map(|r| serde_json::json!({
                        "keep_going": r.keep_going,
                        "gain": r.gain,
                        "share": r.share,
                        "worth": r.worth,
                        "sure": r.sure,
                        "kinds": r.kinds,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })),
            // Nothing while the thing to do is to sell.
            "shown": self.answer.as_ref().and_then(|a| a.doing(self.shown)),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pricer_core::craft::coe::CoeData;
    use pricer_core::craft::{Affix, BaseDef, CraftData, ModDef, StatRange, desc};

    /// An Iron Ring that rolls life, and one good suffix 1 time in 4.
    pub fn kit() -> Arc<Kit> {
        let def = |id: &str, affix, family: &str| ModDef {
            id: id.into(),
            name: id.into(),
            affix,
            level: 1,
            families: vec![family.into()],
            stats: vec![StatRange {
                id: format!("{family}_stat"),
                min: 10,
                max: 20,
            }],
            enchant: false,
        };
        let words = [
            ("Life", "to maximum Life"),
            ("Chaos", "to Chaos Resistance"),
            ("Kill", "Life gained on Kill"),
        ];
        let text: String = words
            .iter()
            .map(|(f, w)| format!("description\n\t1 {f}_stat\n\t1\n\t\t# \"{{0:+d}} {w}\"\n"))
            .collect();
        let data = CraftData {
            mods: vec![
                def("Life1", Affix::Prefix, "Life"),
                def("Chaos1", Affix::Suffix, "Chaos"),
                def("Kill1", Affix::Suffix, "Kill"),
            ],
            bases: vec![BaseDef {
                id: "Ring1".into(),
                name: "Iron Ring".into(),
                class: "Rings".into(),
                drop_level: 1,
            }],
            descriptions: desc::parse(&text, |_| true),
            ..CraftData::default()
        };
        let mut coe = CoeData::default();
        coe.base_class.insert("Ring1".into(), 1);
        coe.class_mods.insert(
            1,
            [("Life1", 100), ("Chaos1", 100), ("Kill1", 300)]
                .map(|(id, w)| (id.to_owned(), w))
                .to_vec(),
        );
        Arc::new(Kit::new(data, coe))
    }

    pub fn ring(level: u32, mods: &str) -> ParsedItem {
        pricer_core::parse(&format!(
            "Item Class: Rings\nRarity: Rare\nDusk Loop\nIron Ring\n--------\n\
             Item Level: {level}\n--------\n\
             {{ Prefix Modifier \"Life1\" (Tier: 1) }}\n+15 to maximum Life\n{mods}"
        ))
        .unwrap()
    }

    pub const CHAOS: &str = "{ Suffix Modifier \"Chaos1\" (Tier: 1) }\n+12 to Chaos Resistance\n";

    pub fn rates() -> Rates {
        Rates::from_overview(
            &serde_json::from_str(include_str!(
                "../../../fixtures/http/ninja/exchange_currency.json"
            ))
            .unwrap(),
        )
        .unwrap()
    }

    /// Ticks until nothing is being worked out.
    fn settle(a: &mut Advisor, kit: &Arc<Kit>) {
        for _ in 0..500 {
            a.tick(kit, "Ctrl+D", || {});
            if !a.working() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no answer: {}", a.state());
    }

    fn with_costs(kit: &Arc<Kit>) -> Advisor {
        let mut a = Advisor::new("1 divine", Duration::ZERO);
        a.open = true;
        a.bring(ring(80, ""));
        a.tick(kit, "Ctrl+D", || {});
        let Some(Ask::Costs(names)) = a.ask(kit) else {
            panic!("the currencies' prices come first");
        };
        assert!(names.contains(&"Exalted Orb".to_owned()));
        assert_eq!(a.ask(kit), None, "asked once");
        a.costs_answered(Ok((
            Costs::from([("Exalted Orb".to_owned(), 1.0)]),
            rates(),
        )));
        settle(&mut a, kit);
        a
    }

    /// Each base has essences and bones of its own: prices asked for one
    /// don't hold for the item brought while they were on their way.
    #[test]
    fn prices_that_come_after_another_base_was_brought_are_not_its_own() {
        let kit = kit();
        let mut a = Advisor::new("1 divine", Duration::ZERO);
        a.open = true;
        a.bring(ring(80, ""));
        a.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(a.ask(&kit), Some(Ask::Costs(_))));
        // (The tests' game has one base: another by name is enough.)
        a.item.as_mut().unwrap().session.base.name = "Gold Ring".into();
        a.costs_answered(Ok((Costs::new(), rates())));
        assert!(matches!(a.ask(&kit), Some(Ask::Costs(_))), "its own");
    }

    #[test]
    fn it_prices_the_item_then_what_it_could_become_one_search_at_a_time() {
        let kit = kit();
        let mut a = with_costs(&kit);
        // Steps at once, before any trade search.
        assert!(!a.answer.as_ref().unwrap().crafts.is_empty());
        assert_eq!(a.checks(), 0);
        let mut asked = Vec::new();
        while let Some(Ask::Price(n, item)) = a.ask(&kit) {
            assert_eq!(a.ask(&kit), None, "one at a time");
            asked.push(item.mods.len());
            let good = item
                .mods
                .iter()
                .any(|m| m.lines.iter().any(|l| l.text.contains("Chaos")));
            a.price_answered(n, Ok(Some(if good { 200.0 } else { 2.0 })));
            settle(&mut a, &kit);
        }
        assert_eq!(asked[0], 1, "the item itself first: {asked:?}");
        assert!((2..=CHECKS + 1).contains(&asked.len()), "{asked:?}");
        assert!(a.settled());
        let got = a.answer.as_ref().unwrap();
        assert!(got.sell.is_none() && got.crafts[0].profit > 0.0);
        assert_eq!(got.crafts[0].uses, ["Exalted Orb"]);
        assert_eq!(a.state()["answer"]["crafts"][0]["name"], "Exalted Orb");
    }

    /// Ches's Exceptional Hexed Blade (2026-12-29): with no modifiers it sold
    /// for 57 as a base to craft on, and nobody pays that for the same dagger
    /// with a poor modifier on it. Its price was one more point of the curve,
    /// so it was shown as selling for about half of it once a poor result was
    /// priced, and every poor result as selling for what the base did before.
    #[test]
    fn a_plain_bases_price_is_its_own_and_not_what_poor_results_sell_for() {
        let kit = kit();
        let mut a = Advisor::new("1 divine", Duration::ZERO);
        a.open = true;
        a.bring(
            pricer_core::parse(
                "Item Class: Rings\nRarity: Normal\nIron Ring\n--------\nItem Level: 80\n",
            )
            .unwrap(),
        );
        a.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(a.ask(&kit), Some(Ask::Costs(_))));
        let costs = [("Orb of Transmutation", 0.3), ("Exalted Orb", 1.0)];
        let costs = costs.map(|(n, c)| (n.to_owned(), c));
        a.costs_answered(Ok((Costs::from(costs), rates())));
        settle(&mut a, &kit);
        let Some(Ask::Price(n, item)) = a.ask(&kit) else {
            panic!("its own price is due");
        };
        assert!(item.mods.is_empty(), "the ring itself first");
        a.price_answered(n, Ok(Some(57.0)));
        settle(&mut a, &kit);
        let got = a.answer.as_ref().unwrap();
        assert!((got.now - 57.0).abs() < 1e-9, "{}", got.now);
        assert!(got.sell.is_some(), "{}", a.state());
        while let Some(Ask::Price(n, item)) = a.ask(&kit) {
            assert!(!item.mods.is_empty(), "the plain ring is asked for once");
            a.price_answered(n, Ok(Some(1.0)));
            settle(&mut a, &kit);
        }
        let got = a.answer.as_ref().unwrap();
        assert!((got.now - 57.0).abs() < 1e-9, "{}", got.now);
        // What an orb leaves sells for 1: all but that is lost.
        assert!(got.crafts.iter().all(|c| c.profit < -50.0), "{}", a.state());
    }

    /// Every step of a craft brings the item back, and every base after it
    /// another much like the first: a friend of Ches's (2026-12-27) had a
    /// search made for each.
    #[test]
    fn items_like_one_priced_within_the_hour_take_no_search() {
        let kit = kit();
        let mut a = with_costs(&kit);
        let mut searches = 0;
        let mut price_all = |a: &mut Advisor| {
            settle(a, &kit);
            while let Some(Ask::Price(n, _)) = a.ask(&kit) {
                searches += 1;
                // Nobody selling one is an answer that took a search too.
                a.price_answered(n, Ok((searches % 2 == 1).then_some(5.0)));
                settle(a, &kit);
            }
            searches
        };
        let first = price_all(&mut a);
        assert!((1..=CHECKS).contains(&first), "{first}");
        // The same steps again on ten more rings.
        for _ in 0..10 {
            let ring = a.found().unwrap().clone();
            a.put_away();
            a.bring(ring);
            assert_eq!(price_all(&mut a), first);
        }
        assert!(a.answer.is_some());
    }

    /// Ches's ring (2026-12-29) sold for about 131 divines, until an alloy took
    /// its best modifier and left another worth as much by the score. It was
    /// never searched for again: the window went on saying 131 beside a price
    /// check that said 4, and had him buy omens and a bone on the strength of it.
    #[test]
    fn an_item_that_lost_its_best_modifier_is_priced_anew() {
        // Worth about as much as the chaos resistance, by the ratings.
        const SPEED: &str = "{ Suffix Modifier \"Stars\" (Tier: 1) }\n8% increased Attack Speed\n";
        let kit = kit();
        let mut a = with_costs(&kit);
        a.bring(ring(80, CHAOS));
        settle(&mut a, &kit);
        while let Some(Ask::Price(n, _)) = a.ask(&kit) {
            a.price_answered(n, Ok(Some(5000.0)));
            settle(&mut a, &kit);
        }
        assert!((a.answer.as_ref().unwrap().now - 5000.0).abs() < 500.0);
        // The good suffix gone, and another there instead.
        a.bring(ring(80, SPEED));
        settle(&mut a, &kit);
        let now = a.answer.as_ref().unwrap().now;
        assert!(now < 500.0, "not at the lost modifier's price: {now}");
        let Some(Ask::Price(n, item)) = a.ask(&kit) else {
            panic!("its own price is asked for: {}", a.state());
        };
        assert!(item.mods.iter().any(|m| m.name.as_deref() == Some("Stars")));
        a.price_answered(n, Ok(Some(20.0)));
        settle(&mut a, &kit);
        let got = a.answer.as_ref().unwrap();
        assert_eq!(got.now, 20.0, "the search's own answer");
        // And it says that the step cost it that: Ches had to find out from
        // a price check.
        assert_eq!(a.lost_from(got), Some(5000.0));
        // Another ring altogether lost nothing.
        a.bring(ring(79, ""));
        settle(&mut a, &kit);
        assert_eq!(a.lost_from(a.answer.as_ref().unwrap()), None);
    }

    /// A step that can take a good modifier waits for the item's own price: the
    /// guess before it made light of Ches's ring (2026-12-29). What was told,
    /// and what the item was before and after, can be read in the log.
    #[test]
    fn a_risky_step_waits_for_the_price_and_the_log_tells_the_story() {
        let kit = kit();
        let mut a = Advisor::new("1 divine", Duration::ZERO);
        a.open = true;
        a.bring(ring(80, CHAOS));
        a.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(a.ask(&kit), Some(Ask::Costs(_))));
        a.costs_answered(Ok((Costs::from([("Chaos Orb".to_owned(), 1.0)]), rates())));
        settle(&mut a, &kit);
        let craft = a.answer.as_ref().unwrap().crafts[0].clone();
        let risk = craft.risk.as_ref().expect("a Chaos Orb takes one");
        assert!(risk.contains("+12 to Chaos Resistance"), "{risk}");
        assert!(
            a.answer.as_ref().unwrap().holds_back(&craft),
            "nobody knows yet what is at stake"
        );
        let Some(Ask::Price(n, _)) = a.ask(&kit) else {
            panic!("its own price is due");
        };
        a.price_answered(n, Ok(Some(5000.0)));
        settle(&mut a, &kit);
        let got = a.answer.clone().unwrap();
        assert!(!got.holds_back(&got.crafts[0]));
        assert!(got.sell.is_some(), "dearer than the budget: {}", a.state());

        let told = a.advice_line().unwrap();
        let had = "[+15 to maximum Life; +12 to Chaos Resistance]";
        for words in [had, "5000.0 exalted (Searched", "Chaos Orb (costs 1.0"] {
            assert!(told.contains(words), "{words}: {told}");
        }
        let CraftItem { mut mods, .. } = a.session().unwrap().item.clone();
        mods.pop();
        let after = CraftItem {
            mods,
            ..a.session().unwrap().item.clone()
        };
        let line = a.change_line(&after, "copied");
        for words in [
            "Sold for Some(5000.0)",
            &format!("Before {had}. After [+15 to maximum Life]. Lost +12"),
        ] {
            assert!(line.contains(words), "{words}: {line}");
        }
    }

    /// The first searches follow each other soon while the trade site had few
    /// requests, and at the slow pace once it had many.
    #[test]
    fn the_first_prices_come_quickly_while_the_trade_site_has_room() {
        let kit = kit();
        let mut a = with_costs(&kit);
        a.pause = Duration::from_secs(30);
        let mut waits = Vec::new();
        for quick in [true, false] {
            a.not_before = None;
            let Some(Ask::Price(n, _)) = a.ask(&kit) else {
                panic!("a price is due: {}", a.state());
            };
            a.heard(Arc::default(), quick);
            a.price_answered(n, Ok(Some(5.0)));
            waits.push(a.wake().expect("never at once").as_secs());
            settle(&mut a, &kit);
        }
        assert!(waits[0] <= 4 && waits[1] >= 29, "{waits:?}");
    }

    /// While it says to sell, the best craft is the first of the other ways:
    /// clicking that row went on saying to sell.
    #[test]
    fn the_best_craft_can_be_looked_at_while_the_advice_is_to_sell() {
        let kit = kit();
        let mut a = with_costs(&kit);
        while let Some(Ask::Price(n, item)) = a.ask(&kit) {
            // The ring as it is is worth more than anything made of it.
            let alone = item.mods.len() == 1;
            a.price_answered(n, Ok(Some(if alone { 200.0 } else { 2.0 })));
            settle(&mut a, &kit);
        }
        let got = a.answer.clone().unwrap();
        assert!(got.sell.is_some() && !got.crafts.is_empty());
        assert_eq!(got.doing(a.shown), None, "it says to sell");
        a.show(Some(0));
        assert_eq!(got.doing(a.shown), Some(0));
        a.show(None);
        assert_eq!(got.doing(a.shown), None, "and back");
    }

    #[test]
    fn the_item_copied_again_goes_on_and_others_are_price_checked() {
        let kit = kit();
        let mut a = Advisor::new("1 divine", Duration::ZERO);
        assert_eq!(
            a.follow(),
            None,
            "not on screen: every copy is a price check"
        );
        a.open = true;
        assert!(a.follow().unwrap().takes(&ring(80, "")));
        let orb = pricer_core::parse(
            "Item Class: Stackable Currency\nRarity: Currency\nExalted Orb\n--------\n\
             Stack Size: 1/20\n",
        )
        .unwrap();
        assert!(!a.follow().unwrap().takes(&orb));

        let mut a = with_costs(&kit);
        let follow = a.follow().unwrap();
        assert!(follow.takes(&ring(80, CHAOS)));
        assert!(!follow.takes(&ring(79, CHAOS)), "another ring");
        assert_eq!(a.session().unwrap().item.mods.len(), 1);
        a.bring(ring(80, CHAOS));
        settle(&mut a, &kit);
        assert_eq!(a.session().unwrap().item.mods.len(), 2);
        // Put away, any item is the next one.
        a.put_away();
        assert_eq!(a.follow(), Some(Follow::Any));
    }

    /// "Spend at most" is for the item altogether: each step that brings it
    /// back takes from it, and with nothing left it says to stop.
    #[test]
    fn what_was_used_on_the_item_comes_off_the_budget() {
        let kit = kit();
        let mut a = with_costs(&kit);
        // An orb is 1 Exalted Orb here.
        a.set_budget("2 exalted".into());
        settle(&mut a, &kit);
        a.show(Some(0));
        assert_eq!(a.spent(), 0.0);
        a.bring(ring(80, ""));
        settle(&mut a, &kit);
        assert_eq!(a.spent(), 0.0, "copied again as it was");
        // (That closed the steps opened by hand.)
        a.show(Some(0));
        a.bring(ring(80, CHAOS));
        settle(&mut a, &kit);
        assert_eq!(a.spent(), 1.0);
        a.show(Some(0));
        let landed = a.answer.as_ref().unwrap().crafts[0].results[0].landed[0]
            .item
            .clone();
        a.got(landed);
        settle(&mut a, &kit);
        assert_eq!(a.spent(), 2.0);
        let got = a.answer.as_ref().unwrap();
        assert!(got.crafts.is_empty() && got.over_budget > 0);
        assert!(got.sell.as_ref().unwrap().note.contains("Spend at most"));
        // More to spend, and it goes on; another item starts anew.
        a.set_budget("5 exalted".into());
        settle(&mut a, &kit);
        assert!(!a.answer.as_ref().unwrap().crafts.is_empty());
        a.bring(ring(79, CHAOS));
        settle(&mut a, &kit);
        assert_eq!(a.spent(), 0.0);
    }

    /// The player says what came up, and then copies the item itself to have
    /// its real rolls. That is no second step: nothing was used in between.
    #[test]
    fn copying_the_item_after_picking_its_result_uses_nothing_more() {
        let kit = kit();
        let mut a = with_costs(&kit);
        a.set_budget("9 exalted".into());
        settle(&mut a, &kit);
        a.show(Some(0));
        let landed = a.answer.as_ref().unwrap().crafts[0].results[0].landed[0]
            .item
            .clone();
        let mut really = landed.clone();
        a.got(landed);
        settle(&mut a, &kit);
        let spent = a.spent();
        assert!(spent > 0.0);
        a.show(Some(0));

        // The same modifiers, one rolled otherwise.
        let new = really.mods.last_mut().unwrap();
        let line = new.lines[0].clone();
        let rolled: String = line.chars().filter(char::is_ascii_digit).collect();
        let other = rolled.parse::<u32>().unwrap() + 1;
        new.lines[0] = line.replace(&rolled, &other.to_string());
        let found = a.found().unwrap().clone();
        let mut item = priced::as_checked(&found, &really, |_| None);
        item.copied = copy_text(&found.copied, &really);
        a.bring(pricer_core::parse(&item.copied).unwrap());
        settle(&mut a, &kit);
        assert!(
            a.session().unwrap().item.mods.last().unwrap().lines[0].contains(&other.to_string()),
            "the real roll is taken"
        );
        assert_eq!(a.spent(), spent);

        // The next one that changes the modifiers is a step again.
        a.show(Some(0));
        a.bring(ring(80, ""));
        settle(&mut a, &kit);
        assert!(a.spent() > spent);
    }

    /// A row of Chaos Orbs comes with the step that says where it ends.
    #[test]
    fn chaos_orbs_in_a_row_say_where_to_stop() {
        let kit = kit();
        let mut a = with_costs(&kit);
        a.bring(ring(
            80,
            "{ Suffix Modifier \"Kill1\" (Tier: 1) }\n+12 Life gained on Kill\n",
        ));
        settle(&mut a, &kit);
        let now = a.answer.as_ref().unwrap().look.score;
        a.costs_asked = Some("Iron Ring".into());
        let costs = Costs::from([("Chaos Orb".to_owned(), 1.0)]);
        a.costs_answered(Ok((costs, rates())));
        // The ring it has sells for little, one with the good suffix for a lot.
        let (market, _) = a
            .markets
            .entry("Iron Ring".into())
            .or_insert_with(|| (Market::default(), Instant::now()));
        market.learn(now, 1.0);
        market.learn(now + 6.0, 200.0);
        settle(&mut a, &kit);
        let got = a.answer.as_ref().unwrap();
        let c = &got.crafts[0];
        assert_eq!(c.name, "Chaos Orb, several times");
        assert!(c.repeats);
        let last = c.steps.last().unwrap();
        assert!(
            last.title
                .starts_with("Do it again until it sells for about")
        );
        assert!(last.note.contains("Stop after"), "{}", last.note);
        assert!(got.sell.is_none());
    }

    #[test]
    fn a_result_picked_by_hand_becomes_the_item() {
        let kit = kit();
        let mut a = with_costs(&kit);
        let c = &a.answer.as_ref().unwrap().crafts[0];
        let landed = c.results[0].landed[0].item.clone();
        let mods = landed.mods.len();
        a.got(landed);
        settle(&mut a, &kit);
        assert_eq!(a.session().unwrap().item.mods.len(), mods);
        let again = pricer_core::parse(&a.to_simulate().unwrap().copied).unwrap();
        assert_eq!(again.mods.len(), mods);
    }

    #[test]
    fn a_refusal_is_waited_out_and_asked_again() {
        let kit = kit();
        let mut a = with_costs(&kit);
        let Some(Ask::Price(n, _)) = a.ask(&kit) else {
            panic!("a price is due");
        };
        a.price_answered(
            n,
            Err(Refused {
                why: "rate limited".into(),
                wait: Some(Duration::from_secs(20)),
                this_item: false,
            }),
        );
        assert_eq!(a.ask(&kit), None);
        assert!(a.wake().is_some_and(|w| w > Duration::from_secs(15)));
        a.not_before = None;
        assert!(matches!(a.ask(&kit), Some(Ask::Price(m, _)) if m == n + 1));
        // An answer to a question nobody waits for changes nothing.
        a.price_answered(n, Ok(Some(5.0)));
        assert_eq!(a.checks(), 0);
    }
}
