//! "Make an item" between its sums (`pricer_core::craft::making`) and its
//! screen (`gui/maker.rs`): what is to be made, what is in hand, what is
//! asked of poe.ninja and the trade site, and the plans kept.
//!
//! How it goes: the player says what the item should have, by picking a
//! base and its modifiers, or by pressing the price check key on an item to
//! copy (one on sale, say). The cheapest way shows as steps, beside what
//! buying such an item costs. The player does the steps in the game and
//! presses the price check key on the item: what came up is read, and the
//! next steps show, from the same plans, so at once.
//!
//! Nothing here draws or touches the network, so its rules are tested on
//! any system.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pricer_core::craft::advisor::Costs;
use pricer_core::craft::advisor_words::Step;
use pricer_core::craft::kit::Kit;
use pricer_core::craft::making::{self, Goal, No, Plans, Wanted};
use pricer_core::craft::making_words::{self as words, Might};
use pricer_core::craft::session::Session;
use pricer_core::craft::{BaseDef, ModDef, orbs, priced};
use pricer_core::price::{Money, Rates};
use pricer_core::shop::Worth;
use pricer_core::{ParsedItem, craft::pool};

use crate::craft_advisor::{Ask, DOWN_WAIT, FRESH, Follow, Priced, Refused, Reply, shown};

/// Bases are bought at the endgame's usual level when the player names none.
const LEVEL: u32 = 82;
/// What a Normal base costs until the trade site has said: nobody lists one
/// under an Exalted Orb.
const PLAIN_BASE: f64 = 1.0;

/// One way to make it, ready to show. Sums are in Exalted Orbs.
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub average: f64,
    pub half: f64,
    pub most: f64,
    /// What it uses on average, each with its price; the bases last.
    pub uses: Vec<(String, f64, f64)>,
    pub steps: Vec<Step>,
    pub mights: Vec<Might>,
}

#[derive(Debug, Clone, Default)]
pub struct Answer {
    /// The cheapest first.
    pub ways: Vec<Row>,
    pub unpriced: Vec<String>,
    /// What wasn't tried, there being too much to work out.
    pub left_out: Option<&'static str>,
    /// Why there is no way.
    pub cannot: Option<String>,
}

/// What one thread works out.
struct Question {
    goal: Goal,
    /// The item on the way; `None` before there is one.
    hand: Option<Session>,
    costs: Arc<Costs>,
    base_cost: f64,
    /// Made for this very goal and these prices, by an earlier question.
    plans: Option<Arc<Plans>>,
    key: String,
}

type Done = Option<(Answer, Option<Arc<Plans>>)>;

fn work_out(kit: &Kit, q: &Question, stop: &(dyn Fn() -> bool + Sync)) -> Done {
    // The same luck every time: the answer changes with the item and the
    // prices, never by itself.
    const SEED: u64 = 1;
    let session = q.hand.clone().unwrap_or_else(|| q.goal.fresh());
    let pool = kit.pool(&q.goal.base);
    let bench = making::bench(kit, &pool, &q.goal, &session);
    let known = q.plans.clone().filter(|p| p.know(&session.item));
    let plans = match known {
        Some(p) => p,
        None => match Plans::new(&bench, &q.goal, &session, &q.costs, q.base_cost, SEED, stop) {
            Ok(p) => Arc::new(p),
            Err(No::Stopped) => return None,
            Err(No::Cannot(why, unpriced)) => {
                let answer = Answer {
                    cannot: Some(why),
                    unpriced,
                    ..Answer::default()
                };
                return Some((answer, None));
            }
        },
    };
    let ways = plans.ways(&bench, &session, SEED, stop);
    if stop() {
        return None;
    }
    let ways = ways
        .iter()
        .map(|w| {
            let mut uses: Vec<(String, f64, f64)> = w
                .uses
                .iter()
                .map(|(n, times)| (n.clone(), *times, q.costs.get(n).copied().unwrap_or(0.0)))
                .collect();
            // The first base is bought too, while there is none in hand.
            let bases = w.bases + if q.hand.is_none() { 1.0 } else { 0.0 };
            if bases >= 0.05 {
                uses.push((q.goal.base.name.clone(), bases, q.base_cost));
            }
            let first = if q.hand.is_none() { q.base_cost } else { 0.0 };
            Row {
                name: words::name(w),
                average: w.average + first,
                half: w.half + first,
                most: w.most + first,
                uses,
                steps: words::steps(
                    w,
                    &q.goal,
                    &session,
                    &bench,
                    kit,
                    &q.costs,
                    q.base_cost,
                    q.hand.is_some(),
                    &q.key,
                ),
                mights: words::mights(w, &q.goal, kit),
            }
        })
        .collect();
    let answer = Answer {
        ways,
        unpriced: plans.unpriced.clone(),
        left_out: match (plans.no_fixing, plans.no_bones) {
            (_, true) => Some("Fracturing Orbs, Forgemarks and desecration"),
            (true, false) => Some("Fracturing Orbs and Forgemarks"),
            _ => None,
        },
        cannot: None,
    };
    Some((answer, Some(plans)))
}

/// Whether an item's rolls are still about what `m` gives: within half as
/// much again of its best and half of its least. A tier that was reworked
/// altogether kept only its name, and isn't what the player saw.
fn near(m: &ModDef, lines: &[String]) -> bool {
    let rolls: Vec<f64> = lines
        .iter()
        .flat_map(|l| pricer_core::numbers::numbers(l))
        .map(|n| n.value.abs())
        .collect();
    rolls.len() == m.stats.len()
        && m.stats.iter().zip(&rolls).all(|(s, &roll)| {
            // "20% reduced" is a negative roll shown without its sign.
            let (a, b) = (s.min.unsigned_abs() as f64, s.max.unsigned_abs() as f64);
            roll >= a.min(b) * 0.5 && roll <= a.max(b) * 1.5
        })
}

struct Working {
    stop: Arc<AtomicBool>,
    done: Arc<Mutex<Option<Done>>>,
}

impl Drop for Working {
    /// Nobody waits for it any more: what is wanted changed.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What the trade site has said within the hour, so that taking a modifier
/// out and putting it back, or making the same again, costs no search. A
/// friend of Ches's ran into the site's limits crafting (2026-12-27).
#[derive(Debug, Clone, Default)]
struct Known {
    /// What buying one costs (`None`: nobody sells one), by base and
    /// modifiers. Not by item level: nobody buying a finished item minds it.
    bought: HashMap<(String, Vec<String>), Bought>,
    /// What a Normal base costs, by its item level.
    bases: HashMap<(String, u32), (f64, Instant)>,
}

/// What buying one costs.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Buy {
    #[default]
    NotAsked,
    Asking(u64),
    /// `None`: nobody sells one.
    Found(Option<f64>),
}

/// What the trade site said of buying one, and when.
#[derive(Debug, Clone)]
struct Bought {
    price: Option<f64>,
    rests: Rests,
    at: Instant,
}

/// How far a buying price can be trusted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rests {
    /// "1 seller"; empty when there is no price.
    pub on: String,
    /// On few sellers, or prices far apart: once the cheap one is sold, buying
    /// may cost many times as much.
    pub unsure: bool,
}

/// Whether to buy one or to make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    /// Nobody sells one.
    OnlyMaking,
    Making,
    Buying,
}

impl Better {
    /// Close calls go to buying: making one can take many times its average.
    pub fn of(buy: Option<f64>, make: f64) -> Better {
        match buy {
            None => Better::OnlyMaking,
            Some(buy) if make < buy * 0.8 => Better::Making,
            Some(_) => Better::Buying,
        }
    }
}

pub struct Maker {
    /// Its tab is on screen.
    pub open: bool,
    pub base: Option<BaseDef>,
    pub item_level: u32,
    /// The least of each modifier that will do, by the game's id.
    pub picks: Vec<String>,
    /// Lines of the item to copy that couldn't be asked for: shown, or the
    /// plan would quietly be for another item.
    pub not_copied: Vec<String>,
    /// The base search's text.
    pub find: String,
    /// The base whose picture was asked for.
    pub pictured: Option<String>,
    waiting: Option<ParsedItem>,
    /// The item on the way.
    hand: Option<Session>,
    pub problem: Option<String>,
    priced: Option<Priced>,
    /// The base whose currencies' prices were asked for, while they are:
    /// another item can be brought before the answer comes.
    costs_asked: Option<String>,
    /// What a Normal base costs, once the trade site has said.
    pub base_cost: Option<f64>,
    base_asked: Option<u64>,
    pub buy: Buy,
    /// What [`Maker::buy`]'s price rests on.
    pub buy_rests: Rests,
    known: Known,
    /// The goal is still being put together: nothing is searched for before
    /// this, or each modifier added would take a search of its own.
    rests: Option<Instant>,
    count: u64,
    not_before: Option<Instant>,
    pause: Duration,
    /// The sums aren't begun yet, and the trade site is asked meanwhile: for
    /// who can show nothing until all of it is known (`make-item`). The
    /// window never sets it: its steps show while the prices come, and the
    /// sums, up to most of a minute, run again if the base's price changes
    /// them.
    pub hold: bool,
    pub note: Option<String>,
    plans: Option<Arc<Plans>>,
    stale: bool,
    working: Option<Working>,
    pub answer: Option<Answer>,
    /// Which way's steps are shown.
    pub shown: usize,
}

impl Maker {
    /// `pause`: between two trade searches (`crate::shop::pause`).
    pub fn new(pause: Duration) -> Maker {
        Maker {
            open: false,
            base: None,
            item_level: LEVEL,
            picks: Vec::new(),
            not_copied: Vec::new(),
            find: String::new(),
            pictured: None,
            waiting: None,
            hand: None,
            problem: None,
            priced: None,
            costs_asked: None,
            base_cost: None,
            base_asked: None,
            buy: Buy::NotAsked,
            buy_rests: Rests::default(),
            known: Known::default(),
            rests: None,
            count: 0,
            not_before: None,
            pause,
            hold: false,
            note: None,
            plans: None,
            stale: false,
            working: None,
            answer: None,
            shown: 0,
        }
    }

    /// An item copied while the tab is on screen: the one to make another
    /// of, or the one being made as a step left it.
    pub fn bring(&mut self, item: ParsedItem) {
        self.waiting = Some(item);
    }

    /// Which copied items are for it now; `None` while it isn't on screen.
    pub fn follow(&self) -> Option<Follow> {
        self.open.then(|| match &self.base {
            None => Follow::Any,
            Some(b) => Follow::Base(b.name.clone()),
        })
    }

    /// Everything put away, for another item.
    pub fn start_over(&mut self) {
        let (pause, open) = (self.pause, self.open);
        let priced = self.priced.take();
        let known = std::mem::take(&mut self.known);
        // The wait the trade site asked for outlives what was asked, and
        // the currencies' prices on their way still come.
        let wait = self.not_before;
        let costs_asked = self.costs_asked.take();
        *self = Maker {
            open,
            priced,
            known,
            not_before: wait,
            costs_asked,
            count: self.count,
            hold: self.hold,
            ..Maker::new(pause)
        };
    }

    pub fn set_base(&mut self, base: BaseDef) {
        self.base = Some(base);
        self.picks.clear();
        self.not_copied.clear();
        self.hand = None;
        self.base_changed();
        self.goal_changed();
    }

    /// Another base, or the same at another level: its price is another too,
    /// and one still on its way says nothing about it.
    fn base_changed(&mut self) {
        self.base_asked = None;
        self.base_cost = self.base.as_ref().and_then(|b| {
            let (cost, at) = self.known.bases.get(&(b.name.clone(), self.item_level))?;
            (at.elapsed() < FRESH).then_some(*cost)
        });
    }

    /// What buying one is remembered by.
    fn wanted(&self) -> Option<(String, Vec<String>)> {
        let mut picks = self.picks.clone();
        picks.sort();
        Some((self.base.as_ref()?.name.clone(), picks))
    }

    /// The item level it should have (the box, or the item on its way).
    pub fn set_level(&mut self, level: u32) {
        if level == self.item_level {
            return;
        }
        self.item_level = level;
        self.base_changed();
        self.goal_changed();
    }

    /// The modifiers or the item level were changed.
    pub fn goal_changed(&mut self) {
        self.plans = None;
        let known = self
            .wanted()
            .and_then(|w| self.known.bought.get(&w))
            .filter(|b| b.at.elapsed() < FRESH);
        (self.buy, self.buy_rests) = match known {
            Some(b) => (Buy::Found(b.price), b.rests.clone()),
            None => Default::default(),
        };
        // A third of the wait between two searches: ten seconds.
        self.rests = Some(Instant::now() + self.pause / 3);
        self.shown = 0;
        self.answer = None;
        self.changed();
    }

    fn changed(&mut self) {
        self.stale = true;
        self.working = None;
    }

    pub fn in_hand(&self) -> Option<&Session> {
        self.hand.as_ref()
    }

    /// The item in hand is given up on: from a new base again.
    pub fn no_hand(&mut self) {
        self.hand = None;
        self.shown = 0;
        self.answer = None;
        self.changed();
    }

    /// Every modifier that can be asked for, prefixes first, each kind's
    /// tiers together, the best first.
    pub fn choices<'a>(&self, kit: &'a Kit) -> Vec<&'a ModDef> {
        let Some(base) = &self.base else {
            return Vec::new();
        };
        let mut out = making::choices(kit, &kit.pool(base), base);
        out.sort_by(|a, b| {
            (a.affix as u8, pool::kind(a).1, pool::kind(a).2)
                .cmp(&(b.affix as u8, pool::kind(b).1, pool::kind(b).2))
                .then(b.level.cmp(&a.level))
        });
        out
    }

    /// The goal, once there is something to make.
    pub fn goal(&self, kit: &Kit) -> Option<Goal> {
        let base = self.base.clone()?;
        if self.picks.is_empty() {
            return None;
        }
        let all = making::choices(kit, &kit.pool(&base), &base);
        Some(Goal {
            wanted: self
                .picks
                .iter()
                .filter_map(|id| Some(Wanted::at_least(kit.find(id)?, &all)))
                .collect(),
            base,
            item_level: self.item_level,
        })
    }

    pub fn working(&self) -> bool {
        self.working.is_some() || (self.stale && !self.picks.is_empty())
    }

    /// Called each frame while the tab is on screen: takes in an item or an
    /// answer, and starts working one out.
    pub fn tick(&mut self, kit: &Arc<Kit>, key: &str, wake: impl Fn() + Send + 'static) {
        if let Some(item) = self.waiting.take() {
            self.take(kit, &item);
        }
        let done = self
            .working
            .as_ref()
            .and_then(|w| w.done.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(done) = done {
            self.working = None;
            if let Some((answer, plans)) = done {
                self.answer = Some(answer);
                self.plans = plans;
            }
        }
        if !self.stale || self.working.is_some() {
            return;
        }
        let (Some(goal), Some(p)) = (self.goal(kit), &self.priced) else {
            return;
        };
        if !p.holds(&goal.base.name) {
            return;
        }
        // Said at once, without the prices of anything.
        if let Some(why) = goal.impossible(kit) {
            self.stale = false;
            self.answer = Some(Answer {
                cannot: Some(why),
                ..Answer::default()
            });
            return;
        }
        if self.hold {
            return;
        }
        let q = Question {
            goal,
            hand: self.hand.clone(),
            costs: Arc::clone(&p.costs),
            base_cost: self.base_cost.unwrap_or(PLAIN_BASE),
            plans: self.plans.clone(),
            key: key.to_owned(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(Mutex::new(None));
        let (kit, stopped, out) = (Arc::clone(kit), Arc::clone(&stop), Arc::clone(&done));
        let started = std::thread::Builder::new()
            .name("make an item".into())
            .spawn(move || {
                let got = work_out(&kit, &q, &|| stopped.load(Ordering::Relaxed));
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

    fn take(&mut self, kit: &Kit, item: &ParsedItem) {
        let session = match kit.open(item) {
            Ok((session, _)) => session,
            Err(e) => {
                self.problem = Some(e);
                return;
            }
        };
        self.problem = None;
        if self
            .base
            .as_ref()
            .is_some_and(|b| b.name == session.base.name)
            && !self.picks.is_empty()
        {
            // On its way. Its own level decides what it can roll, so the
            // next base should be as good.
            self.set_level(session.item.item_level);
            if self.hand.as_ref().is_some_and(|h| h.item == session.item) {
                return;
            }
            self.hand = Some(session);
            self.shown = 0;
            self.answer = None;
            self.changed();
            return;
        }
        // The one to make another of.
        let level = session.item.item_level;
        self.set_base(session.base.clone());
        self.item_level = level;
        let known = self.choices(kit);
        let (mut picks, mut lost) = (Vec::new(), Vec::new());
        for m in &session.item.mods {
            let exact = known.iter().find(|k| m.id.as_ref() == Some(&k.id));
            // An item from before a patch can have rolls its tier no longer
            // gives. What is wanted is a new one, so the tier of that name
            // as it is today will do, when the name means only one kind and
            // its rolls are still about as good.
            let named = || {
                let mut same = known
                    .iter()
                    .filter(|k| !m.name.is_empty() && k.affix == m.affix && k.name == m.name);
                same.next()
                    .filter(|k| same.next().is_none() && near(k, &m.lines))
            };
            match exact.or_else(named) {
                Some(k) => picks.push(k.id.clone()),
                None => lost.extend(m.lines.iter().cloned()),
            }
        }
        self.picks = picks;
        self.not_copied = lost;
        // Known already, perhaps; and it came whole, so nothing is waited
        // for.
        self.base_changed();
        self.goal_changed();
        self.rests = None;
        if self.picks.is_empty() && self.not_copied.is_empty() {
            // Nothing to copy: a base to start from.
            self.hand = Some(session);
        }
    }

    /// What to ask the network now, noted as asked.
    pub fn ask(&mut self, kit: &Kit) -> Option<Ask> {
        if !self.open || self.not_before.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        let base = self.base.clone()?;
        if !self.priced.as_ref().is_some_and(|p| p.holds(&base.name)) {
            if self.costs_asked.is_some() {
                return None;
            }
            self.costs_asked = Some(base.name.clone());
            let blank = Session::new(making::blank(&base, self.item_level), base);
            return Some(Ask::Costs(making::currencies(kit, &blank)));
        }
        if self.rests.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        // One search at a time, and nothing is out while the sums run either.
        if self.base_asked.is_some()
            || matches!(self.buy, Buy::Asking(_))
            || (self.working() && !self.hold)
        {
            return None;
        }
        let goal = self.goal(kit)?;
        let blank = making::checked(&base, self.item_level).ok()?;
        self.count += 1;
        // What one costs to buy first: it may settle the question.
        if self.buy == Buy::NotAsked {
            let entries = kit.entries(&kit.pool(&base));
            let tier = |id: &str| Some(orbs::tier(kit.find(id)?, &entries) as u32);
            let item = priced::as_checked(&blank, &goal.least(kit), tier);
            self.buy = Buy::Asking(self.count);
            return Some(Ask::Buy(self.count, Box::new(item)));
        }
        // What can't be made can still be bought; only its base is no use.
        if self.base_cost.is_none() && goal.impossible(kit).is_none() {
            self.base_asked = Some(self.count);
            return Some(Ask::Price(self.count, Box::new(blank)));
        }
        None
    }

    /// Something is out or due.
    fn asking(&self) -> bool {
        self.costs_asked.is_some()
            || self.base_asked.is_some()
            || matches!(self.buy, Buy::Asking(_))
            || (!self.picks.is_empty()
                && (self.buy == Buy::NotAsked
                    || (self.base_cost.is_none()
                        && self.answer.as_ref().is_none_or(|a| a.cannot.is_none()))))
    }

    /// How long until it may ask again, to be woken then.
    pub fn wake(&self) -> Option<Duration> {
        let next = self.not_before.max(self.rests)?;
        next.checked_duration_since(Instant::now())
    }

    pub fn costs_answered(&mut self, result: Result<(Costs, Rates), Refused>) {
        let asked = self.costs_asked.take();
        match result {
            Ok((costs, rates)) => {
                self.note = None;
                // For the base they were asked for, not the one picked
                // since: that one's own are asked for next.
                if let Some(base) = asked {
                    self.priced = Some(Priced {
                        costs: Arc::new(costs),
                        rates,
                        base,
                        at: Instant::now(),
                    });
                }
                self.plans = None;
                self.changed();
            }
            Err(e) => self.refused(e),
        }
    }

    /// The trade site's answer to question `n`: `None` inside when nothing
    /// like it is on sale.
    pub fn price_answered(&mut self, n: u64, result: Result<Option<Worth>, Refused>) {
        let base = self.base_asked == Some(n);
        if !base && self.buy != Buy::Asking(n) {
            // What was wanted has changed since.
            return;
        }
        let worth = match result {
            Ok(w) => {
                self.note = None;
                w
            }
            Err(e) if e.this_item => {
                self.note = Some(e.why);
                None
            }
            Err(e) => {
                // Asked again after the wait.
                if base {
                    self.base_asked = None;
                } else {
                    self.buy = Buy::NotAsked;
                }
                return self.refused(e);
            }
        };
        self.not_before = Some(Instant::now() + self.pause);
        let rests = worth.as_ref().map_or_else(Rests::default, |w| Rests {
            on: w.basis.clone(),
            unsure: w.unsure,
        });
        // What one can be had for now, not what a patient seller gets.
        let cost = worth.map(|w| if w.worthless { PLAIN_BASE } else { w.fast });
        if base {
            self.base_asked = None;
            let cost = cost.unwrap_or(PLAIN_BASE).max(PLAIN_BASE);
            self.base_cost = Some(cost);
            if let Some(b) = &self.base {
                let key = (b.name.clone(), self.item_level);
                self.known.bases.insert(key, (cost, Instant::now()));
            }
            // The plans hang on it, but for the price already taken.
            if (cost - PLAIN_BASE).abs() > 0.05 {
                self.plans = None;
                self.changed();
            }
        } else {
            self.buy = Buy::Found(cost);
            if let Some(w) = self.wanted() {
                let kept = Bought {
                    price: cost,
                    rests: rests.clone(),
                    at: Instant::now(),
                };
                self.known.bought.insert(w, kept);
            }
            self.buy_rests = rests;
        }
    }

    /// The network's answer to what [`Maker::ask`] asked.
    pub fn answered(&mut self, reply: Reply) {
        match reply {
            Reply::Costs(r) => self.costs_answered(r.map_err(|e| Refused::from(&e))),
            Reply::Worth(n, r) => self.price_answered(n, r.map_err(|e| Refused::from(&e))),
        }
    }

    /// Nothing more is asked until the wait is over (rule 4).
    fn refused(&mut self, e: Refused) {
        let wait = e.wait.map_or(DOWN_WAIT, |w| w + self.pause);
        self.not_before = Some(Instant::now() + wait);
        self.note = Some(e.why);
    }

    pub fn has_costs(&self) -> bool {
        self.base
            .as_ref()
            .is_some_and(|b| self.priced.as_ref().is_some_and(|p| p.holds(&b.name)))
    }

    pub fn money(&self, exalted: f64) -> Money {
        shown(exalted, self.priced.as_ref().map(|p| &p.rates))
    }

    /// Nothing is out or due: what is on screen stays as it is.
    pub fn settled(&self) -> bool {
        !self.open
            || (self.waiting.is_none()
                && (self.base.is_none()
                    || (self.costs_asked.is_none()
                        && self.has_costs()
                        && !self.working()
                        && !self.asking())
                    || self.wake().is_some()))
    }

    /// For the harness.
    pub fn state(&self) -> serde_json::Value {
        let step = |s: &Step| serde_json::json!({"title": s.title, "note": s.note, "cost": s.cost});
        serde_json::json!({
            "base": self.base.as_ref().map(|b| &b.name),
            "item_level": self.item_level,
            "picks": self.picks,
            "not_copied": self.not_copied,
            "problem": self.problem,
            "note": self.note,
            "working": self.working(),
            "in_hand": self.hand.as_ref().map(|s| s.item.mods.iter()
                .map(|m| m.lines.join(" / ")).collect::<Vec<_>>()),
            "base_cost": self.base_cost,
            "buy": match &self.buy {
                Buy::NotAsked | Buy::Asking(_) => serde_json::Value::Null,
                Buy::Found(price) => serde_json::json!({
                    "price": price,
                    "rests_on": self.buy_rests.on,
                    "unsure": self.buy_rests.unsure,
                }),
            },
            "answer": self.answer.as_ref().map(|a| serde_json::json!({
                "cannot": a.cannot,
                "unpriced": a.unpriced,
                "ways": a.ways.iter().map(|w| serde_json::json!({
                    "name": w.name,
                    "average": w.average,
                    "half": w.half,
                    "most": w.most,
                    "uses": w.uses,
                    "steps": w.steps.iter().map(step).collect::<Vec<_>>(),
                    "mights": w.mights.iter().map(|m| serde_json::json!({
                        "good": m.good, "share": m.share, "what": m.what, "then": m.then,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })),
            "shown": self.shown,
        })
    }
}

/// The item level's box while it is typed in or dragged. The new level is
/// used only once the box is let go: every change starts the sums over.
#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct LevelBox(Option<u32>);

#[cfg_attr(not(windows), allow(dead_code))]
impl LevelBox {
    /// What the box is drawn with, where `now` is the level in use. Not
    /// `now` itself while another is typed: the box says a level only when it
    /// differs from what it was drawn with, so typing back to `now` would go
    /// unnoticed.
    pub fn shown(self, now: u32) -> u32 {
        self.0.unwrap_or(now)
    }

    /// The box holds `level` after this frame; `changing` while it is still
    /// typed in or dragged. The level to use from here on, if it is another.
    pub fn holds(&mut self, level: u32, now: u32, changing: bool) -> Option<u32> {
        if level != self.shown(now) {
            self.0 = Some(level);
        }
        if changing {
            return None;
        }
        self.0.take().filter(|new| *new != now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft_advisor::tests::{CHAOS, kit, rates, ring};

    fn settle(m: &mut Maker, kit: &Arc<Kit>) {
        for _ in 0..500 {
            m.tick(kit, "Ctrl+D", || {});
            if !m.working() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("still working it out");
    }

    fn costs() -> Costs {
        [("Orb of Transmutation", 1.0), ("Chaos Orb", 2.0)]
            .map(|(n, c)| (n.to_owned(), c))
            .into()
    }

    fn worth(fast: f64) -> Worth {
        Worth {
            fast,
            fair: fast * 2.0,
            unsure: false,
            at_least: false,
            capped: false,
            worthless: false,
            basis: String::new(),
        }
    }

    /// A price from one seller is shown as that, also when it is told again
    /// without a search.
    #[test]
    fn a_buying_price_says_how_many_sellers_it_rests_on() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
        m.costs_answered(Ok((costs(), rates())));
        settle(&mut m, &kit);
        while let Some(Ask::Buy(id, _) | Ask::Price(id, _)) = m.ask(&kit) {
            let one = Worth {
                unsure: true,
                basis: "1 seller".into(),
                ..worth(30.0)
            };
            m.price_answered(id, Ok(Some(one)));
            settle(&mut m, &kit);
        }
        let told = Rests {
            on: "1 seller".into(),
            unsure: true,
        };
        assert_eq!(m.buy_rests, told);
        let picks = std::mem::take(&mut m.picks);
        m.goal_changed();
        assert_eq!(m.buy_rests, Rests::default(), "nothing is wanted");
        m.picks = picks;
        m.goal_changed();
        assert_eq!(m.buy_rests, told);
    }

    /// A modifier taken out and put back, or the same thing made once more,
    /// is priced from what the trade site said the first time; and a goal
    /// still being put together isn't searched for at every modifier added.
    #[test]
    fn what_was_searched_for_is_not_searched_for_again() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
        m.costs_answered(Ok((costs(), rates())));
        let searches = |m: &mut Maker| {
            let mut n = 0;
            loop {
                settle(m, &kit);
                let Some(Ask::Buy(id, _) | Ask::Price(id, _)) = m.ask(&kit) else {
                    return n;
                };
                m.price_answered(id, Ok(Some(worth(30.0))));
                n += 1;
            }
        };
        assert_eq!(searches(&mut m), 2, "one to buy, and the base");
        let picks = std::mem::take(&mut m.picks);
        m.goal_changed();
        m.picks = picks;
        m.goal_changed();
        assert_eq!(searches(&mut m), 0);
        assert_eq!(m.buy, Buy::Found(Some(30.0)));
        m.start_over();
        m.bring(ring(80, CHAOS));
        assert_eq!(searches(&mut m), 0);
        assert_eq!(
            (m.buy.clone(), m.base_cost),
            (Buy::Found(Some(30.0)), Some(30.0))
        );

        // Against the real site: brought whole, it is asked at once; picked
        // by hand, only once it has rested.
        m.known = Known::default();
        m.pause = Duration::from_secs(30);
        m.not_before = None;
        m.goal_changed();
        settle(&mut m, &kit);
        assert_eq!(m.ask(&kit), None);
        assert!(m.wake().is_some());
        m.start_over();
        m.known = Known::default();
        m.not_before = None;
        m.bring(ring(80, CHAOS));
        settle(&mut m, &kit);
        assert!(matches!(m.ask(&kit), Some(Ask::Buy(..))));
    }

    /// Each base has essences and bones of its own: prices asked for one
    /// don't hold for the base picked while they were on their way, not
    /// after starting over either.
    #[test]
    fn prices_that_come_after_another_base_was_picked_are_not_its_own() {
        let kit = kit();
        for start_over in [false, true] {
            let mut m = Maker::new(Duration::ZERO);
            m.open = true;
            let iron = kit.data.bases[0].clone();
            m.set_base(iron.clone());
            assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
            if start_over {
                m.start_over();
            }
            m.set_base(BaseDef {
                name: "Gold Ring".into(),
                ..iron
            });
            m.costs_answered(Ok((costs(), rates())));
            assert!(!m.has_costs(), "the Iron Ring's: {start_over}");
            assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))), "its own");
        }
    }

    /// From an item to copy to the item done, as a player goes.
    #[test]
    fn an_item_is_copied_priced_and_made() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        assert_eq!(m.follow(), None);
        m.open = true;
        assert_eq!(m.follow(), Some(Follow::Any));
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert_eq!(m.picks, ["Life1", "Chaos1"]);
        assert_eq!(m.follow(), Some(Follow::Base("Iron Ring".into())));
        // Only the one modifier, after all.
        m.picks.remove(0);
        m.goal_changed();
        assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
        assert_eq!(m.ask(&kit), None);
        m.costs_answered(Ok((costs(), rates())));
        settle(&mut m, &kit);
        let steps = |m: &Maker| m.answer.as_ref().unwrap().ways[0].steps.clone();
        assert_eq!(steps(&m)[0].title, "Get a Normal Iron Ring");
        // What one costs to buy is asked with what was picked and no more.
        let Some(Ask::Buy(n, item)) = m.ask(&kit) else {
            panic!("nothing asked");
        };
        assert_eq!(item.mods.len(), 1);
        assert_eq!(m.ask(&kit), None);
        m.price_answered(n, Ok(Some(worth(30.0))));
        assert_eq!(m.buy, Buy::Found(Some(30.0)));
        // Then the base, and the plan again with its price.
        let Some(Ask::Price(n, _)) = m.ask(&kit) else {
            panic!("no base price asked");
        };
        m.price_answered(n, Ok(Some(worth(8.0))));
        settle(&mut m, &kit);
        assert_eq!(steps(&m)[0].cost, Some(8.0));
        assert_eq!(m.ask(&kit), None);
        assert!(m.settled());
        // A ring of the base with something else on it: on its way.
        m.bring(ring(80, ""));
        settle(&mut m, &kit);
        assert_eq!(steps(&m)[0].title, "Use a Chaos Orb on the ring");
        m.bring(ring(80, CHAOS));
        settle(&mut m, &kit);
        assert_eq!(steps(&m)[0].title, "The ring is done");
    }

    /// What a base costs goes by its item level: another level asks again,
    /// and an answer for the level before isn't taken for the new one's.
    #[test]
    fn another_item_level_has_a_base_price_of_its_own() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
        m.costs_answered(Ok((costs(), rates())));
        // The next search is the base's, once what buying one costs is known.
        let base_asked = |m: &mut Maker| loop {
            settle(m, &kit);
            match m.ask(&kit) {
                Some(Ask::Buy(n, _)) => m.price_answered(n, Ok(None)),
                Some(Ask::Price(n, item)) => return Some((n, item.item_level)),
                _ => return None,
            }
        };
        let (old, level) = base_asked(&mut m).unwrap();
        assert_eq!(level, Some(80));
        // Changed while that is on its way.
        m.set_level(75);
        let (n, level) = base_asked(&mut m).unwrap();
        assert_eq!(level, Some(75));
        m.price_answered(old, Ok(Some(worth(8.0))));
        assert_eq!(m.base_cost, None);
        m.price_answered(n, Ok(Some(worth(3.0))));
        assert_eq!(m.base_cost, Some(3.0));
        assert_eq!(base_asked(&mut m), None);
        // Changed once it is known, by the item on its way as well.
        m.bring(ring(82, CHAOS));
        let (_, level) = base_asked(&mut m).unwrap();
        assert_eq!(level, Some(82));
    }

    /// A roll from before a patch still names its tier; a modifier nothing
    /// known adds is said, or the plan would quietly be for another ring.
    #[test]
    fn an_item_to_copy_says_what_it_leaves_out() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(
            80,
            "{ Suffix Modifier \"Chaos1\" (Tier: 1) }\n+24 to Chaos Resistance\n\
             { Suffix Modifier \"of Old\" (Tier: 1) }\n+9 to Spirit\n",
        ));
        m.tick(&kit, "Ctrl+D", || {});
        assert_eq!(m.picks, ["Life1", "Chaos1"]);
        assert_eq!(m.not_copied, ["+9 to Spirit"]);
        m.start_over();
        assert!(m.not_copied.is_empty());
        // Four times what the tier gives now: no longer the same thing.
        m.bring(ring(
            80,
            "{ Suffix Modifier \"Chaos1\" (Tier: 1) }\n+80 to Chaos Resistance\n",
        ));
        m.tick(&kit, "Ctrl+D", || {});
        assert_eq!(m.picks, ["Life1"]);
        assert_eq!(m.not_copied, ["+80 to Chaos Resistance"]);
    }

    /// Buying one is priced all the same where no way to make it is known: it
    /// showed as being looked up for ever.
    #[test]
    fn an_item_nothing_known_makes_can_still_be_bought() {
        let mut kit = kit();
        for m in &mut Arc::get_mut(&mut kit).unwrap().data.mods {
            m.level = 72;
        }
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(67, ""));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(matches!(m.ask(&kit), Some(Ask::Costs(_))));
        m.costs_answered(Ok((costs(), rates())));
        settle(&mut m, &kit);
        assert!(m.answer.as_ref().unwrap().cannot.is_some());
        assert!(!m.settled());
        let Some(Ask::Buy(n, _)) = m.ask(&kit) else {
            panic!("no price asked");
        };
        m.price_answered(n, Ok(Some(worth(30.0))));
        assert_eq!(m.buy, Buy::Found(Some(30.0)));
        assert_eq!(m.ask(&kit), None);
        assert!(m.settled());
    }

    /// Nothing can be made of a Normal ring when none of the orbs that begin
    /// it has a price: those are named, or it looks as if the game can't.
    #[test]
    fn the_currencies_without_a_price_are_named_when_there_is_no_way() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(m.ask(&kit).is_some());
        m.costs_answered(Ok((Costs::new(), rates())));
        settle(&mut m, &kit);
        let answer = m.answer.as_ref().unwrap();
        assert!(answer.ways.is_empty() && answer.cannot.is_some());
        assert!(
            answer.unpriced.iter().any(|n| n == "Orb of Transmutation"),
            "{:?}",
            answer.unpriced
        );
    }

    #[test]
    fn a_refused_search_waits_as_long_as_the_site_said() {
        let kit = kit();
        let mut m = Maker::new(Duration::ZERO);
        m.open = true;
        m.bring(ring(80, CHAOS));
        m.tick(&kit, "Ctrl+D", || {});
        assert!(m.ask(&kit).is_some());
        m.costs_answered(Ok((costs(), rates())));
        settle(&mut m, &kit);
        let Some(Ask::Buy(n, _)) = m.ask(&kit) else {
            panic!("nothing asked");
        };
        m.price_answered(
            n,
            Err(Refused {
                why: "Rate limited".into(),
                wait: Some(Duration::from_secs(40)),
                this_item: false,
            }),
        );
        assert_eq!(m.ask(&kit), None);
        assert!(m.wake().unwrap() > Duration::from_secs(35));
        // Another item doesn't get around the wait.
        m.start_over();
        assert!(m.wake().is_some());
    }

    /// Typing the level that is already in use goes past others on the way
    /// ("8", then "82"). The box once kept the last one that differed, so
    /// typing 82 over 82 made it level 8.
    #[test]
    fn the_same_level_typed_again_changes_nothing() {
        let mut held = LevelBox::default();
        assert_eq!(held.holds(8, 82, true), None);
        assert_eq!(held.holds(82, 82, true), None);
        assert_eq!(held.holds(held.shown(82), 82, false), None);
        // Another level is used once the box is let go, and only once.
        assert_eq!(held.holds(7, 82, true), None);
        assert_eq!(held.holds(75, 82, true), None);
        assert_eq!(held.holds(held.shown(82), 82, false), Some(75));
        assert_eq!(held.holds(held.shown(75), 75, false), None);
    }
}
