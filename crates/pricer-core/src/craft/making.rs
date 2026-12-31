//! "Make an item": from the modifiers wanted on a base, the cheapest way to
//! get them, and what it takes on average. The advisor (`advisor.rs`) goes
//! the other way, from an item to the most money.
//!
//! How the way is found. An item on its way there is boiled down to what
//! matters for the goal ([`Token`]): which of the wanted modifiers it has,
//! which it has at too low a tier (they stand in the way), and how many
//! others fill its prefixes and suffixes. That leaves some hundreds of
//! different states instead of billions of items. For each one, every orb,
//! omen, essence, bone and mark the simulator knows is followed to
//! everything it can do, with its odds; the rules are [`Session`]'s, so
//! there is one set of them in the app. Then the cheapest thing to do in
//! each state is worked out exactly, given that the item can always be
//! thrown away and another base bought (policy iteration, a standard method
//! for "what to do next" under chance).
//!
//! What a state leaves out can matter: which junk modifier it is decides
//! what an Omen of Whittling removes, say. So the plan is then played out
//! many times with the real, whole items, and the numbers shown are from
//! those runs. Several plans are made, with and without what the states are
//! vaguest about, and the runs say which is best.
//!
//! What it can't know: the game's real odds (Craft of Exile's estimates, as
//! everywhere in the simulator). Left out, and said so in the window: Vaal
//! Orbs, Orbs of Chance, Divine Orbs (the rolls within a tier are taken as
//! they come) and Upgrading Forgemarks.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::advisor::{Bench, Costs, Move, Use, wordless};
use super::coe::CoeData;
use super::desc::Descriptions;
use super::forge::{Mark, Material};
use super::kit::{Kit, Pool};
use super::omens::OmenKind;
use super::orbs::{self, CraftItem, OrbKind, Rarity, Tier};
use super::pool::{self, Entry, ItemMod};
use super::session::{Ask, Dice, Session};
use super::{Affix, BaseDef, ModDef};
use crate::item::ParsedItem;

/// How many different states are followed at most: past this the goal has
/// too many modifiers to work out in a few seconds.
const MOST_STATES: usize = 12_000;
/// How many of them are followed before what they led to is put together:
/// enough that the threads are kept busy, few enough to stop soon.
const BATCH: usize = 256;
/// How many times a reveal's options are drawn to learn its odds.
const REVEALS: usize = 1500;
/// How many times a plan is played out, and the steps all runs of one plan
/// may take together: an item 1 in 5,000 bases makes would take minutes.
const RUNS: usize = 400;
const STEPS: usize = 250_000;
/// Fewer finished runs than this say too little: the plan's own sums are
/// used instead.
const ENOUGH: usize = 40;
/// More than anything costs, for "no way there is known yet".
const FORTUNE: f64 = 1e9;

/// A modifier that is wanted, at a tier or better.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The least one that will do (the game's id).
    pub least: String,
    /// Every one that will do.
    pub mods: Vec<String>,
    pub affix: Affix,
    families: Vec<String>,
}

/// What is to be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub base: BaseDef,
    pub item_level: u32,
    pub wanted: Vec<Wanted>,
}

/// Every modifier that can come up on `base` one way or another, but for
/// corruption: orbs', essences', desecrated and Bloodforged ones.
pub fn choices<'a>(kit: &'a Kit, pool: &Pool, base: &BaseDef) -> Vec<&'a ModDef> {
    let mut out: Vec<&ModDef> = kit.entries(pool).iter().map(|e| e.m).collect();
    let other = kit
        .coe
        .mods_of(&base.id)
        .iter()
        .filter(|(id, _)| desecrated(&kit.coe, id))
        .map(|(id, _)| id.as_str())
        .chain(
            kit.coe
                .essences
                .iter()
                .flat_map(|e| kit.coe.essence_mods(e, &base.id))
                .map(String::as_str),
        )
        .chain(kit.data.blood.pool(&base.id, None));
    for id in other {
        if let Some(m) = kit.find(id)
            && !m.enchant
            // The Mark of the Abyss is a step on the way, nothing to want.
            && !super::abyss::ABYSS_MARKS.contains(&id)
            && !out.iter().any(|o| o.id == m.id)
        {
            out.push(m);
        }
    }
    out
}

fn desecrated(coe: &CoeData, id: &str) -> bool {
    matches!(
        coe.kind_of(id),
        super::coe::ModKind::Desecrated { .. } | super::coe::ModKind::Otherworldly
    )
}

impl Wanted {
    /// `least` or better, of `choices`.
    pub fn at_least(least: &ModDef, choices: &[&ModDef]) -> Wanted {
        // Which way a stat's rolls go as its tiers go up. "20% reduced
        // Attribute Requirements" is -20 to the game, and its best tier the
        // furthest below 0; a drawback's best is the nearest. The levels
        // tell which, by all pairs of tiers: an essence's own modifier can
        // have a level out of line with its roll.
        let falls: Vec<bool> = (0..least.stats.len())
            .map(|i| {
                let tiers: Vec<(u32, i64)> = choices
                    .iter()
                    .filter(|m| pool::kind(m) == pool::kind(least))
                    .map(|m| (m.level, m.stats[i].min + m.stats[i].max))
                    .collect();
                let mut up = 0i64;
                for (level, roll) in &tiers {
                    for (_, r) in tiers.iter().filter(|(l, _)| l > level) {
                        up += (r - roll).signum();
                    }
                }
                up < 0
            })
            .collect();
        // Tiers of one type, whatever adds them: an essence's life counts
        // as life. Better is a higher least roll of every stat.
        let better = |m: &ModDef| {
            pool::kind(m) == pool::kind(least)
                && m.stats
                    .iter()
                    .zip(&least.stats)
                    .zip(&falls)
                    .all(|((a, b), falls)| {
                        if *falls {
                            a.min.max(a.max) <= b.min.max(b.max)
                        } else {
                            a.min.min(a.max) >= b.min.min(b.max)
                        }
                    })
        };
        Wanted {
            least: least.id.clone(),
            mods: choices
                .iter()
                .filter(|m| better(m))
                .map(|m| m.id.clone())
                .collect(),
            affix: least.affix,
            families: least.families.clone(),
        }
    }
}

impl Goal {
    /// Why the app knows no way to make it, in words for the player; `None`
    /// when some craft might.
    pub fn impossible(&self, kit: &Kit) -> Option<String> {
        if self.wanted.is_empty() {
            return Some("Pick at least one modifier".into());
        }
        for side in [Affix::Prefix, Affix::Suffix] {
            let here: Vec<&Wanted> = self.wanted.iter().filter(|w| w.affix == side).collect();
            let most = orbs::Allowed::of_base(&self.base.name).slots(side, Rarity::Rare);
            if here.len() > most {
                let word = side.label().to_lowercase();
                return Some(match most {
                    3 => format!("An item has three {word} modifiers at most"),
                    n => format!("How many {word} modifiers a {} holds: {n}", self.base.name),
                });
            }
        }
        for (i, w) in self.wanted.iter().enumerate() {
            let same = |o: &Wanted| o.families.iter().any(|f| w.families.contains(f));
            if self.wanted[..i].iter().any(same) {
                return Some("Two of these modifiers never come on one item".into());
            }
            // An essence adds its own modifier whatever the item's level
            // (Ches's dagger, item level 67, has one of level 72); only what
            // is rolled at random is held to it.
            let given = |id: &str| {
                kit.coe
                    .essences
                    .iter()
                    .flat_map(|e| kit.coe.essence_mods(e, &self.base.id))
                    .any(|m| m == id)
            };
            let level = w
                .mods
                .iter()
                .filter_map(|id| kit.find(id))
                .map(|m| if given(&m.id) { 0 } else { m.level })
                .min();
            match level {
                Some(level) if level > self.item_level => {
                    let named = kit
                        .find(&w.least)
                        .map_or_else(String::new, |m| super::making_words::line(m, kit));
                    return Some(format!(
                        "As far as the app knows, \"{named}\" needs item level {level} or more."
                    ));
                }
                None => {
                    return Some("The app doesn't know what adds one of these modifiers.".into());
                }
                _ => {}
            }
        }
        None
    }

    /// Whether `item` has everything wanted.
    pub fn met(&self, item: &CraftItem) -> bool {
        self.wanted.iter().all(|w| {
            item.mods
                .iter()
                .any(|m| m.id.as_ref().is_some_and(|id| w.mods.contains(id)))
        })
    }

    /// A Normal base to start from.
    pub fn fresh(&self) -> Session {
        Session::new(blank(&self.base, self.item_level), self.base.clone())
    }

    /// The item to compare prices with: the wanted modifiers at the least
    /// that will do, and nothing else.
    pub fn least(&self, kit: &Kit) -> CraftItem {
        let mut item = blank(&self.base, self.item_level);
        item.rarity = Rarity::Rare;
        for m in self.wanted.iter().filter_map(|w| kit.find(&w.least)) {
            let values: Vec<i64> = m.stats.iter().map(|s| s.min).collect();
            item.add(m, &values, &kit.descriptions);
            // The trade site keeps these apart from what orbs add.
            if let Some(added) = item
                .mods
                .iter_mut()
                .find(|x| x.id.as_deref() == Some(&m.id))
            {
                added.desecrated = desecrated(&kit.coe, &m.id);
            }
        }
        item
    }
}

/// A Normal item of the base as a price check has it.
pub fn checked(base: &BaseDef, item_level: u32) -> Result<ParsedItem, String> {
    let text = format!(
        "Item Class: {}\nRarity: Normal\n{}\n--------\nItem Level: {item_level}\n",
        base.class, base.name
    );
    let mut item =
        crate::parse::parse(&text).map_err(|e| format!("{} couldn't be made: {e}", base.name))?;
    item.copied = text;
    Ok(item)
}

/// A Normal item of the base.
pub fn blank(base: &BaseDef, item_level: u32) -> CraftItem {
    CraftItem {
        base: base.name.clone(),
        item_level,
        rarity: Rarity::Normal,
        mods: Vec::new(),
        corrupted: false,
        twice_corrupted: false,
        unique: None,
        destroyed: false,
        enchants: Vec::new(),
        added_sockets: 0,
        sockets: orbs::Sockets::default(),
        unique_lines: Vec::new(),
        weapon: None,
        allowed: orbs::Allowed::of_base(&base.name),
    }
}

/// What a modifier is for the goal: which it is (below), and in the high
/// byte whether it is crafted, desecrated, fractured (an item holds one of
/// each at most, and the last can't be removed).
type Token = u16;

const JUNK: Token = 0; // + 1 for a suffix, as for the next two
const VEILED: Token = 2;
const MARKED: Token = 4;
const GOT: Token = 10; // + its place in the goal
const TOO_LOW: Token = 20;
const FRACTURED: Token = 1 << 10;

/// Which of the wanted modifiers a token is, when it is one.
fn got(t: Token) -> Option<usize> {
    let class = t & 0xFF;
    (GOT..TOO_LOW)
        .contains(&class)
        .then(|| usize::from(class - GOT))
}

fn class(goal: &Goal, id: Option<&str>, affix: Affix, families: &[String]) -> Token {
    let side = Token::from(affix == Affix::Suffix);
    if let Some(id) = id {
        for (i, w) in goal.wanted.iter().enumerate() {
            if w.mods.iter().any(|m| m == id) {
                return GOT + i as Token;
            }
        }
    }
    let blocks = goal
        .wanted
        .iter()
        .position(|w| w.affix == affix && w.families.iter().any(|f| families.contains(f)));
    match blocks {
        Some(i) => TOO_LOW + i as Token,
        None => JUNK + side,
    }
}

fn token(goal: &Goal, m: &ItemMod) -> Token {
    let side = Token::from(m.affix == Affix::Suffix);
    let class = if m.veil.is_some() {
        VEILED + side
    } else if m.forge.is_some() && m.id.is_none() {
        MARKED + side
    } else {
        class(goal, m.id.as_deref(), m.affix, &m.families)
    };
    class
        | Token::from(m.crafted) << 8
        | Token::from(m.desecrated) << 9
        | if m.fractured { FRACTURED } else { 0 }
}

/// The rarity and how many modifiers of each side it holds, then the
/// modifiers. The room is there because a rune can add to it (Serle's
/// Triumph: a suffix more): without it a full item read as the one with the
/// rune, and was told to take another Exalted Orb.
type Key = ([u8; 3], Vec<Token>);

/// Modifiers, and how likely each is.
type Odds = Vec<(ModDef, f64)>;

fn key(goal: &Goal, item: &CraftItem) -> Key {
    let mut tokens: Vec<Token> = item.mods.iter().map(|m| token(goal, m)).collect();
    tokens.sort_unstable();
    let room = |a: Affix| item.slots(a) as u8;
    let holds = [item.rarity as u8, room(Affix::Prefix), room(Affix::Suffix)];
    (holds, tokens)
}

/// How many of the wanted modifiers are there.
fn count(key: &Key) -> usize {
    key.1.iter().filter(|t| got(**t).is_some()).count()
}

/// One thing to do in a state: which move, what it costs, and where it
/// leads with what odds.
struct Choice {
    does: usize,
    cost: f64,
    to: Vec<(usize, f64)>,
}

struct State {
    key: Key,
    /// An item in this state: what is tried in it is tried on this one.
    session: Session,
    done: bool,
    choices: Vec<Choice>,
}

/// What a move belongs to: plans are made with and without some.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Plain,
    Omen,
    Essence,
    Bone,
    /// Fracturing Orbs and reforging materials.
    Fix,
    /// Omens whose effect hangs on what a state leaves out.
    Vague,
}

fn sort(m: &Move) -> Sort {
    match &m.what {
        Use::Essence(_) => Sort::Essence,
        Use::Bone(..) => Sort::Bone,
        Use::Reforge(..) => Sort::Fix,
        Use::Orb(o) if o.kind == OrbKind::Fracturing => Sort::Fix,
        // Finishing what was begun: always there.
        Use::Reveal | Use::Bench => Sort::Plain,
        Use::Orb(_) => match m.omens.first() {
            None => Sort::Plain,
            Some(
                OmenKind::Whittling
                | OmenKind::HomogenisingCoronation
                | OmenKind::HomogenisingExaltation,
            ) => Sort::Vague,
            Some(_) => Sort::Omen,
        },
    }
}

/// What to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// The item has everything wanted.
    Done,
    /// Use this on it.
    Do(Move),
    /// Not worth going on with: start over with another Normal base.
    Restart,
}

/// What the next step can lead to: everything that has the same meaning for
/// the player.
#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    /// The wanted modifiers it adds, by place in the goal.
    pub gains: Vec<usize>,
    /// Those it takes away.
    pub loses: Vec<usize>,
    pub share: f64,
    pub then: Next,
}

/// One way to make the item.
#[derive(Debug, Clone)]
pub struct Way {
    pub next: Next,
    /// What the next step can lead to, the likeliest first.
    pub branches: Vec<Branch>,
    /// What it takes from here on, in Exalted Orbs: on average, what half of
    /// all tries stay under, and what 9 in 10 do.
    pub average: f64,
    pub half: f64,
    pub most: f64,
    /// What is used up on average, by the game's names, the dearest
    /// altogether first; and how many Normal bases.
    pub uses: Vec<(String, f64)>,
    pub bases: f64,
}

/// Why there is no plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum No {
    /// Asked to stop.
    Stopped,
    /// In words for the player.
    /// Why, and the currencies that would have been tried if they had a
    /// price: what to look at when it should have been possible.
    Cannot(String, Vec<String>),
}

/// The bench for a goal: a wanted modifier is worth something and all else
/// nothing, so a reveal picks a wanted one and a mark goes on junk.
pub fn bench<'a>(kit: &'a Kit, pool: &Pool, goal: &Goal, session: &Session) -> Bench<'a> {
    let mut bench = Bench::new(kit, session, pool);
    let weights: HashMap<&str, u32> = kit
        .coe
        .mods_of(&goal.base.id)
        .iter()
        .map(|(id, w)| (id.as_str(), *w))
        .collect();
    for (id, worth) in &mut bench.worth {
        let wanted = goal.wanted.iter().any(|w| w.mods.contains(id));
        *worth = if wanted {
            // The rarer first, when a reveal offers two: the other is easier
            // to get another way. Over `advisor::GOOD`, so an Omen of
            // Abyssal Echoes keeps it.
            let weight = weights.get(id.as_str()).copied().unwrap_or(0);
            10.0 + 1.0 / f64::from(weight + 1)
        } else {
            0.0
        };
    }
    bench
}

/// How many threads the sums may use: half of the computer's, for the game
/// may be running beside them.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8))
}

struct Planner<'a, 'b> {
    bench: &'b Bench<'a>,
    goal: &'b Goal,
    moves: Vec<Move>,
    /// Their places, by what they use up.
    move_of: HashMap<Vec<String>, usize>,
    states: Vec<State>,
    index: HashMap<Key, usize>,
    unpriced: Vec<String>,
}

/// What follows moves from one state after another. Each thread has its own,
/// kept from batch to batch for what it remembers. Nothing it finds hangs on
/// which thread found it, so the same question gets the same answer.
struct Walker<'a, 'b> {
    bench: &'b Bench<'a>,
    goal: &'b Goal,
    costs: &'b Costs,
    /// Sorts of move not tried, when there is too much to work out.
    without: &'b [Sort],
    seed: u64,
    wordless: Descriptions,
    /// The odds of a reveal, by the bone and its omens, the hidden
    /// modifier's side and what else is on that side.
    reveals: HashMap<(Vec<String>, Vec<Token>), Odds>,
    /// What each modifier is for the goal, by id.
    classes: HashMap<String, Token>,
    dice: Dice,
    unpriced: Vec<String>,
}

/// A move from a state, and where it can lead.
struct Found {
    what: Move,
    /// What it uses up, which is also what tells it from other moves.
    uses: Vec<String>,
    cost: f64,
    ends: Vec<(Key, Session, f64)>,
}

impl Planner<'_, '_> {
    fn state(&mut self, session: Session) -> usize {
        let key = key(self.goal, &session.item);
        if let Some(&at) = self.index.get(&key) {
            return at;
        }
        // Fresh, without the history a session keeps for undoing.
        let mut fresh = Session::new(session.item, session.base);
        fresh.item.enchants.clear();
        let at = self.states.len();
        self.states.push(State {
            done: self.goal.met(&fresh.item),
            key: key.clone(),
            session: fresh,
            choices: Vec::new(),
        });
        self.index.insert(key, at);
        at
    }

    /// Follows every move from every state that can be come to. `Ok(false)`:
    /// there are too many.
    fn explore(
        &mut self,
        costs: &Costs,
        without: &[Sort],
        seed: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool, No> {
        // The first is the Normal base, the second what is in hand.
        let own = &self.states[self.states.len().min(2) - 1].key.1;
        let own_stuck = own.iter().any(stuck);
        let mut walkers: Vec<Walker> = (0..threads())
            .map(|_| Walker {
                bench: self.bench,
                goal: self.goal,
                costs,
                without,
                seed,
                wordless: wordless(),
                reveals: HashMap::new(),
                classes: HashMap::new(),
                dice: Dice::new(seed),
                unpriced: Vec::new(),
            })
            .collect();
        let mut from = 0;
        while from < self.states.len() {
            if stop() {
                return Err(No::Stopped);
            }
            if self.states.len() > MOST_STATES {
                return Ok(false);
            }
            // Side by side, a batch at a time; what they found is put
            // together in the states' order.
            let to = self.states.len().min(from + BATCH);
            let batch = &self.states[from..to];
            let next = AtomicUsize::new(0);
            let mut found: Vec<(usize, Vec<Found>)> = std::thread::scope(|scope| {
                let running: Vec<_> = walkers
                    .iter_mut()
                    .map(|w| {
                        let next = &next;
                        scope.spawn(move || {
                            let mut out = Vec::new();
                            while let i = next.fetch_add(1, Ordering::Relaxed)
                                && let Some(state) = batch.get(i)
                            {
                                // A fractured modifier can't be taken off:
                                // one that isn't wanted is in the way for
                                // good, so that item is left. Not when the
                                // player's own came with it.
                                let spoilt = !own_stuck && state.key.1.iter().any(stuck);
                                if !state.done && !spoilt {
                                    out.push((from + i, w.all(state, from + i)));
                                }
                            }
                            out
                        })
                    })
                    .collect();
                running
                    .into_iter()
                    .flat_map(|t| t.join().expect("a planner's thread"))
                    .collect()
            });
            found.sort_by_key(|(at, _)| *at);
            for (at, moves) in found {
                for f in moves {
                    let does = self.number(f.what, f.uses);
                    let to = f
                        .ends
                        .into_iter()
                        .map(|(_, s, p)| (self.state(s), p))
                        .collect();
                    self.states[at].choices.push(Choice {
                        does,
                        cost: f.cost,
                        to,
                    });
                }
            }
            from = to;
        }
        for name in walkers.into_iter().flat_map(|w| w.unpriced) {
            if !self.unpriced.contains(&name) {
                self.unpriced.push(name);
            }
        }
        self.unpriced.sort();
        Ok(true)
    }

    fn number(&mut self, m: Move, uses: Vec<String>) -> usize {
        *self.move_of.entry(uses).or_insert_with(|| {
            self.moves.push(m);
            self.moves.len() - 1
        })
    }
}

/// A fractured modifier that isn't wanted.
fn stuck(t: &Token) -> bool {
    t & FRACTURED != 0 && got(*t).is_none()
}

impl Walker<'_, '_> {
    /// The moves worth trying on the item.
    fn tried(&self, s: &Session) -> Vec<Move> {
        let mut out = self.bench.moves(s);
        // Not the advisor's: it can't put a price on a fractured modifier.
        // Here it is how one is kept while the rest is rolled again.
        let fracture = Move::orb(OrbKind::Fracturing, Tier::Normal, &[]);
        if let Use::Orb(orb) = &fracture.what
            && s.item.refuses(*orb, &self.bench.data).is_none()
        {
            out.push(fracture);
        }
        out.retain(|m| !self.without.contains(&sort(m)));
        out.retain(|m| match &m.what {
            // Only for its own modifier; as a dearer Regal it isn't.
            Use::Essence(def) => self.bench.kit.coe.essence(&def.id).is_some_and(|e| {
                self.bench
                    .kit
                    .coe
                    .essence_mods(e, &self.goal.base.id)
                    .iter()
                    .any(|id| self.goal.wanted.iter().any(|w| w.mods.contains(id)))
            }),
            Use::Reforge(_, Material { mark, .. }) => *mark != Mark::Upgrade,
            _ => true,
        });
        out
    }

    /// Every move from `state` (the `at`th), followed.
    fn all(&mut self, state: &State, at: usize) -> Vec<Found> {
        self.dice = Dice::new(self.seed ^ (at as u64) << 32);
        let have = count(&state.key);
        let mut out = Vec::new();
        for m in self.tried(&state.session) {
            let mut uses = m.uses(&self.bench.data);
            let mut cost = 0.0;
            let mut priced = true;
            for u in &uses {
                match self.costs.get(u) {
                    Some(c) => cost += c,
                    None => {
                        priced = false;
                        if !self.unpriced.contains(u) {
                            self.unpriced.push(u.clone());
                        }
                    }
                }
            }
            if !priced {
                continue;
            }
            // The two that use nothing up are told apart by name.
            match m.what {
                Use::Reveal => uses.insert(0, "reveal".into()),
                Use::Bench => uses.insert(0, "bench".into()),
                _ => {}
            }
            let Some(ends) = self.follow(&state.session, &m, &uses) else {
                continue;
            };
            // These are dear, and only for what they add: one that adds
            // nothing wanted only makes more states to work through.
            let adds = matches!(m.what, Use::Bone(..) | Use::Essence(_) | Use::Reforge(..));
            if adds && !ends.iter().any(|(k, ..)| count(k) > have) {
                continue;
            }
            out.push(Found {
                what: m,
                uses,
                cost,
                ends,
            });
        }
        out
    }

    /// Everything a move can do to the item, with the odds; `None` when it
    /// can't be done.
    fn follow(
        &mut self,
        from: &Session,
        m: &Move,
        uses: &[String],
    ) -> Option<Vec<(Key, Session, f64)>> {
        let mut s = from.clone();
        self.bench.begin(&mut s, m).ok()?;
        let mut ends = Vec::new();
        self.branch(s, 1.0, (m, uses), &mut ends)?;
        Some(ends)
    }

    fn end(&self, s: Session, p: f64, ends: &mut Vec<(Key, Session, f64)>) {
        let key = key(self.goal, &s.item);
        match ends.iter_mut().find(|(k, ..)| *k == key) {
            Some((.., share)) => *share += p,
            None => ends.push((key, s, p)),
        }
    }

    fn branch(
        &mut self,
        s: Session,
        p: f64,
        does: (&Move, &[String]),
        ends: &mut Vec<(Key, Session, f64)>,
    ) -> Option<()> {
        let bench = self.bench;
        let (data, pool) = (&bench.data, &bench.entries[..]);
        match s.ask() {
            Ask::Orb => {
                let hidden = matches!(does.0.what, Use::Bone(..) | Use::Reveal);
                if hidden && s.can_reveal() {
                    for (m, share) in self.revealed(&s, does)? {
                        let mut s = s.clone();
                        s.start_reveal(data, &bench.kit.coe).ok()?;
                        s.reveal(&m, data, pool, &self.wordless, &mut self.dice)
                            .ok()?;
                        self.end(s, p * share, ends);
                    }
                } else {
                    self.end(s, p, ends);
                }
            }
            Ask::Add | Ask::Choose | Ask::Forge => {
                let forging = s.ask() == Ask::Forge;
                let offers = if forging {
                    s.forge_offers(data, pool)
                } else {
                    s.addable(data, pool)
                };
                let groups = self.groups(&offers);
                if groups.is_empty() {
                    return None;
                }
                for (m, share) in groups {
                    let mut s = s.clone();
                    if forging {
                        s.forge(m, data, pool, &self.wordless, &mut self.dice)
                            .ok()?;
                    } else {
                        s.add(m, data, pool, &self.wordless, &mut self.dice).ok()?;
                    }
                    self.branch(s, p * share, does, ends)?;
                }
            }
            Ask::Remove | Ask::Fracture => {
                let picks = s.pick_candidates(data);
                let each = p / picks.len() as f64;
                // Two of a kind lead to the same state: followed once.
                let mut kinds: Vec<(Token, usize, usize)> = Vec::new();
                for i in picks {
                    let t = token(self.goal, &s.item.mods[i]);
                    match kinds.iter_mut().find(|(k, ..)| *k == t) {
                        Some((.., n)) => *n += 1,
                        None => kinds.push((t, i, 1)),
                    }
                }
                if kinds.is_empty() {
                    return None;
                }
                for (_, i, n) in kinds {
                    let mut s = s.clone();
                    s.pick_mod(i, data, pool).ok()?;
                    self.branch(s, each * n as f64, does, ends)?;
                }
            }
            Ask::Side => {
                for side in [Affix::Prefix, Affix::Suffix] {
                    let mut s = s.clone();
                    s.pick_side(side, data, pool).ok()?;
                    self.branch(s, p / 2.0, does, ends)?;
                }
            }
            // Nothing tried here asks for these.
            Ask::Reroll | Ask::Chance | Ask::Outcome | Ask::Enchant | Ask::Reveal | Ask::Mark => {
                return None;
            }
        }
        Some(())
    }

    /// [`class`], kept by modifier: it is asked for the whole pool at every
    /// step of every move.
    fn class_of(&mut self, m: &ModDef) -> Token {
        if let Some(&t) = self.classes.get(&m.id) {
            return t;
        }
        let t = class(self.goal, Some(&m.id), m.affix, &m.families);
        self.classes.insert(m.id.clone(), t);
        t
    }

    /// The modifiers offered, those that mean the same for the goal as one:
    /// the middle one by level stands for them all, with all their odds.
    fn groups<'e>(&mut self, offers: &[Entry<'e>]) -> Vec<(&'e ModDef, f64)> {
        let total = pool::total_weight(offers) as f64;
        let mut by_class: HashMap<Token, Vec<&Entry<'e>>> = HashMap::new();
        for e in offers.iter().filter(|e| e.weight > 0) {
            let class = self.class_of(e.m);
            by_class.entry(class).or_default().push(e);
        }
        let mut classes: Vec<_> = by_class.into_iter().collect();
        classes.sort_by_key(|(c, _)| *c);
        classes
            .into_iter()
            .map(|(_, mut of)| {
                of.sort_by(|a, b| (a.m.level, &a.m.id).cmp(&(b.m.level, &b.m.id)));
                let all: u64 = of.iter().map(|e| u64::from(e.weight)).sum();
                let mut sum = 0;
                let middle = of
                    .iter()
                    .find(|e| {
                        sum += u64::from(e.weight);
                        sum * 2 >= all
                    })
                    .unwrap_or(&of[0]);
                (middle.m, all as f64 / total)
            })
            .collect()
    }

    /// The odds of a reveal, the best option taken: drawn many times, since
    /// three different options drawn by weight have no short sum.
    fn revealed(&mut self, s: &Session, (m, uses): (&Move, &[String])) -> Option<Odds> {
        let at = s.item.mods.iter().position(|m| m.veil.is_some())?;
        let (hidden, side) = (&s.item.mods[at], s.item.mods[at].affix);
        let mut beside: Vec<Token> = s
            .item
            .mods
            .iter()
            .filter(|m| m.affix == side)
            .map(|m| token(self.goal, m) & 0xFF)
            .collect();
        beside.sort_unstable();
        let known = (uses.to_vec(), beside);
        if let Some(odds) = self.reveals.get(&known) {
            return Some(odds.clone());
        }
        let data = &self.bench.data;
        let lich = hidden.veil.and_then(|v| v.lich);
        let mut open = s.clone();
        open.start_reveal(data, &self.bench.kit.coe).ok()?;
        let offers = open.reveal_offers(data);
        let worth = |m: &ModDef| self.bench.worth[&m.id];
        // What is taken when nothing wanted comes up: the likeliest one.
        let dull = offers
            .iter()
            .filter(|o| worth(o.m) <= 0.0)
            .max_by_key(|o| (o.weight, &o.m.id))
            .map(|o| o.m);
        // Its own dice: whichever thread comes to it first, the same odds.
        let mut dice = Dice::new(format!("{known:?}").bytes().fold(self.seed, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
        }));
        let mut seen: Vec<(&ModDef, usize)> = Vec::new();
        if offers.iter().any(|o| worth(o.m) > 0.0) {
            for _ in 0..REVEALS {
                let best = super::abyss::roll_options(&offers, lich, &mut dice)
                    .into_iter()
                    .filter(|m| worth(m) > 0.0)
                    .max_by(|a, b| worth(a).total_cmp(&worth(b)));
                if let Some(m) = best {
                    // Tiers of one wanted modifier are the same thing.
                    let c = class(self.goal, Some(&m.id), m.affix, &m.families);
                    let same =
                        |o: &ModDef| class(self.goal, Some(&o.id), o.affix, &o.families) == c;
                    match seen.iter_mut().find(|(o, _)| same(o)) {
                        Some((_, n)) => *n += 1,
                        None => seen.push((m, 1)),
                    }
                }
            }
        }
        let share = |n: usize| n as f64 / REVEALS as f64;
        let mut none = 1.0 - seen.iter().map(|(_, n)| share(*n)).sum::<f64>();
        // Rolled again once when nothing wanted came up.
        let again = if m.omens.contains(&OmenKind::AbyssalEchoes) {
            1.0 + none
        } else {
            1.0
        };
        let mut odds: Vec<(ModDef, f64)> = seen
            .into_iter()
            .map(|(m, n)| (m.clone(), share(n) * again))
            .collect();
        if again > 1.0 {
            none *= none;
        }
        if let Some(m) = dull.filter(|_| none > 1e-9) {
            odds.push((m.clone(), none));
        }
        self.reveals.insert(known, odds.clone());
        Some(odds)
    }
}

/// The cheapest thing to do in each state.
struct Plan {
    /// By state: the place in its choices; `None` starts over.
    does: Vec<Option<usize>>,
    /// What it takes from each state on average.
    value: Vec<f64>,
    /// What starting over costs: another base and all that follows.
    restart: f64,
}

impl Choice {
    /// Its average cost from state `at`, given what the states cost. Coming
    /// back to the same state means doing the same again, so that is summed
    /// at once: 1 in 4 to get away is four tries.
    fn value(&self, at: usize, value: &[f64]) -> f64 {
        let (mut sum, mut stay) = (self.cost, 0.0);
        for &(to, p) in &self.to {
            if to == at {
                stay += p;
            } else {
                sum += p * value[to];
            }
        }
        if stay > 1.0 - 1e-9 {
            return f64::INFINITY;
        }
        sum / (1.0 - stay)
    }
}

/// The cheapest plan using only the moves `allowed`, starting over at state
/// `start` for `base_cost`. `None`: nothing gets there.
fn solve(
    states: &[State],
    allowed: &dyn Fn(usize) -> bool,
    start: usize,
    base_cost: f64,
) -> Option<Plan> {
    let n = states.len();
    let best = |at: usize, value: &[f64], restart: f64| {
        states[at]
            .choices
            .iter()
            .enumerate()
            .filter(|(_, c)| allowed(c.does))
            .map(|(i, c)| (Some(i), c.value(at, value)))
            .chain([(None, restart)])
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("starting over is always there")
    };
    // First any plan that gets there at all: with starting over at a
    // fortune, the way there is looked for whatever it costs.
    let mut value: Vec<f64> = states
        .iter()
        .map(|s| if s.done { 0.0 } else { FORTUNE })
        .collect();
    let mut does: Vec<Option<usize>> = vec![None; n];
    for _ in 0..300 {
        let mut moved = false;
        // From the far end: what is found late is nearer the goal.
        for at in (0..n).rev().filter(|&at| !states[at].done) {
            let (pick, v) = best(at, &value, FORTUNE);
            if v < value[at] * 0.999 {
                (does[at], value[at]) = (pick, v);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut restart = FORTUNE;
    // Then made better until nothing is: each round works out what the plan
    // really costs, and takes the cheapest choice of every state by that.
    for _ in 0..60 {
        // Cost and odds of starting over, until either end.
        let (mut cost, mut over) = (vec![0.0; n], vec![0.0; n]);
        for at in 0..n {
            if !states[at].done && does[at].is_none() {
                over[at] = 1.0;
            }
        }
        for _ in 0..4000 {
            let mut change = 0.0f64;
            for at in (0..n).rev() {
                let Some(c) = does[at].map(|i| &states[at].choices[i]) else {
                    continue;
                };
                let v = c.value(at, &cost);
                let (mut back, mut stay) = (0.0, 0.0);
                for &(to, p) in &c.to {
                    if to == at {
                        stay += p;
                    } else {
                        back += p * over[to];
                    }
                }
                let o = back / (1.0 - stay);
                change = change
                    .max((v - cost[at]).abs() / v.max(1.0))
                    .max((o - over[at]).abs());
                (cost[at], over[at]) = (v, o);
            }
            if change < 1e-7 {
                break;
            }
        }
        if over[start] > 1.0 - 1e-6 {
            return None;
        }
        restart = (base_cost + cost[start]) / (1.0 - over[start]);
        for at in 0..n {
            value[at] = cost[at] + over[at] * restart;
        }
        let mut better = false;
        for at in (0..n).filter(|&at| !states[at].done) {
            let (pick, v) = best(at, &value, restart);
            if v < value[at] * (1.0 - 1e-5) - 1e-9 && pick != does[at] {
                does[at] = pick;
                better = true;
            }
        }
        if !better {
            break;
        }
    }
    Some(Plan {
        does,
        value,
        restart,
    })
}

/// What playing a plan out many times took.
struct Played {
    costs: Vec<f64>,
    /// How often each move was used, altogether, and how many bases.
    used: Vec<usize>,
    bases: usize,
}

/// The plans for a goal, worked out for every state an item on its way
/// there can be in. Working them out takes some seconds; what to do with the
/// item after a roll is then read off them ([`Plans::ways`]), so the player
/// isn't kept waiting between two orbs.
pub struct Plans {
    goal: Goal,
    base_cost: f64,
    moves: Vec<Move>,
    /// What each move costs, by its place.
    costs: Costs,
    states: Vec<State>,
    index: HashMap<Key, usize>,
    /// Each plan, and the sorts of move it does without.
    plans: Vec<(&'static [Sort], Plan)>,
    /// Currencies nobody had a price for: what uses them isn't tried.
    pub unpriced: Vec<String>,
    /// Fracturing Orbs and reforging materials weren't tried: with that many
    /// modifiers there was too much to work out.
    pub no_fixing: bool,
    /// Nor was desecration.
    pub no_bones: bool,
}

/// What isn't tried when there is too much to work out: nothing at first,
/// then what makes the most states for the least use.
const LESS: [&[Sort]; 3] = [&[], &[Sort::Fix], &[Sort::Fix, Sort::Bone]];

/// So many wanted modifiers are always too much with everything tried.
const MANY: usize = 4;

/// Does the same with each of `all`, on as many threads as may be used, and
/// gives the answers in order.
fn side_by_side<T: Sync, R: Send>(all: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|scope| {
        let running: Vec<_> = (0..threads().min(all.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    while let i = next.fetch_add(1, Ordering::Relaxed)
                        && let Some(one) = all.get(i)
                    {
                        out.push((i, work(one)));
                    }
                    out
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|t| t.join().expect("a planner's thread"))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, r)| r).collect()
}

/// Plans are made from some of the moves: playing them out says which is
/// best, and the player may not have, or trust, everything the cheapest one
/// needs.
const WITHOUT: [&[Sort]; 7] = [
    &[],
    &[Sort::Vague],
    &[Sort::Vague, Sort::Bone],
    &[Sort::Vague, Sort::Essence],
    &[Sort::Vague, Sort::Fix],
    &[Sort::Vague, Sort::Omen],
    &[
        Sort::Vague,
        Sort::Omen,
        Sort::Bone,
        Sort::Fix,
        Sort::Essence,
    ],
];

impl Plans {
    /// Works out the plans for `goal`, from a Normal base and from
    /// `session`'s item (what is in hand). `base_cost`: what another Normal
    /// base costs. `seed`: the same one gives the same answer. `stop` is
    /// asked now and then: `true` gives up.
    pub fn new(
        bench: &Bench,
        goal: &Goal,
        session: &Session,
        costs: &Costs,
        base_cost: f64,
        seed: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<Plans, No> {
        if let Some(why) = goal.impossible(bench.kit) {
            return Err(No::Cannot(why, Vec::new()));
        }
        // Everything at first; what takes the most working out is left out
        // when that is too much. With four modifiers it always was, so that
        // isn't tried.
        let mut left = if goal.wanted.len() >= MANY {
            &LESS[1..]
        } else {
            &LESS[..]
        }
        .iter();
        let (p, start, left_out) = loop {
            let Some(&without) = left.next() else {
                return Err(No::Cannot(
                    "That is too much to work out at once. Ask for fewer modifiers.".into(),
                    Vec::new(),
                ));
            };
            let mut p = Planner {
                bench,
                goal,
                moves: Vec::new(),
                move_of: HashMap::new(),
                states: Vec::new(),
                index: HashMap::new(),
                unpriced: Vec::new(),
            };
            let start = p.state(goal.fresh());
            p.state(session.clone());
            if p.explore(costs, without, seed, stop)? {
                break (p, start, without);
            }
        };
        let sorts: Vec<Sort> = p.moves.iter().map(sort).collect();
        if stop() {
            return Err(No::Stopped);
        }
        let solved = side_by_side(&WITHOUT, |without| {
            let allowed = |does: usize| !without.contains(&sorts[does]);
            solve(&p.states, &allowed, start, base_cost)
        });
        if stop() {
            return Err(No::Stopped);
        }
        let mut plans: Vec<(&'static [Sort], Plan)> = Vec::new();
        for (without, plan) in WITHOUT.into_iter().zip(solved) {
            if let Some(plan) = plan
                // Without something the cheapest plan had no use for, it is
                // the same plan again.
                && !plans.iter().any(|(_, o)| o.does == plan.does)
            {
                plans.push((without, plan));
            }
        }
        if plans.is_empty() {
            let with = if p.unpriced.is_empty() {
                ""
            } else {
                " with the currencies that have a price"
            };
            return Err(No::Cannot(
                format!("No way to make this is known{with}."),
                p.unpriced,
            ));
        }
        Ok(Plans {
            goal: goal.clone(),
            base_cost,
            moves: p.moves,
            costs: costs.clone(),
            states: p.states,
            index: p.index,
            plans,
            unpriced: p.unpriced,
            no_fixing: left_out.contains(&Sort::Fix),
            no_bones: left_out.contains(&Sort::Bone),
        })
    }

    /// Whether the plans say what to do with this item: one of the base that
    /// came about another way may be in a state they never come to.
    pub fn know(&self, item: &CraftItem) -> bool {
        self.index.contains_key(&key(&self.goal, item))
    }

    /// The ways on from `session`'s item, the cheapest first; none when the
    /// plans don't know it, or `stop` said so.
    pub fn ways(
        &self,
        bench: &Bench,
        session: &Session,
        seed: u64,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Vec<Way> {
        let Some(&here) = self.index.get(&key(&self.goal, &session.item)) else {
            return Vec::new();
        };
        let mut ways: Vec<Way> = Vec::new();
        let mut doubtful: Vec<Way> = Vec::new();
        let played = side_by_side(&self.plans, |(without, plan)| {
            self.play(bench, without, plan, session, seed, stop)
        });
        for ((without, plan), played) in self.plans.iter().zip(played) {
            let Some(played) = played else {
                return Vec::new();
            };
            // The vague ones can be wrong: the plan takes the Omen of
            // Whittling to remove what stands in the way, and on the real
            // item it takes a wanted modifier each time. Such a plan's sums
            // look fine and its runs never end.
            let vague = !without.contains(&Sort::Vague);
            let runs = played.costs.len();
            let way = self.way(bench, plan, played, here);
            if vague && runs < ENOUGH {
                doubtful.push(way);
            } else {
                ways.push(way);
            }
        }
        if ways.is_empty() {
            ways = doubtful;
        }
        ways.sort_by(|a, b| a.average.total_cmp(&b.average));
        // One row for each different way: plans that use the same things
        // are one.
        let mut seen: Vec<Vec<String>> = Vec::new();
        ways.retain(|w| {
            let mut names: Vec<String> = w
                .uses
                .iter()
                // What comes up once in twenty tries doesn't make it
                // another way.
                .filter(|(_, n)| *n >= 0.05)
                .map(|(name, _)| name.clone())
                .collect();
            names.sort();
            let new = !seen.contains(&names);
            if new {
                seen.push(names);
            }
            new
        });
        ways
    }

    /// `None`: asked to stop.
    fn play(
        &self,
        bench: &Bench,
        without: &[Sort],
        plan: &Plan,
        session: &Session,
        seed: u64,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Option<Played> {
        let mut dice = Dice::new(seed);
        let mut out = Played {
            costs: Vec::new(),
            used: vec![0; self.moves.len()],
            bases: 0,
        };
        let fresh = self.goal.fresh();
        let own = Session::new(session.item.clone(), session.base.clone());
        // The choices of a state from the best on, worked out when first met:
        // a real item may refuse what the state's own one took.
        let mut orders: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut steps = 0;
        'runs: while out.costs.len() < RUNS {
            if stop() {
                return None;
            }
            let mut s = own.clone();
            let mut spent = 0.0;
            // Counted apart: a run cut short isn't one.
            let mut used: Vec<usize> = Vec::new();
            let mut bases = 0;
            while !self.goal.met(&s.item) {
                steps += 1;
                if steps > STEPS {
                    break 'runs;
                }
                let at = self.index.get(&key(&self.goal, &s.item)).copied();
                let next = at.filter(|&at| plan.does[at].is_some()).and_then(|at| {
                    let state = &self.states[at];
                    let order = orders.entry(at).or_insert_with(|| {
                        let mut all: Vec<(f64, usize)> = state
                            .choices
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| !without.contains(&sort(&self.moves[c.does])))
                            .map(|(i, c)| (c.value(at, &plan.value), i))
                            .filter(|(v, _)| *v < plan.restart)
                            .collect();
                        all.sort_by(|a, b| a.0.total_cmp(&b.0));
                        all.into_iter().map(|(_, i)| i).collect()
                    });
                    order.iter().find_map(|&i| {
                        let c = &state.choices[i];
                        let mut t = Session::new(s.item.clone(), s.base.clone());
                        bench.play(&mut t, &self.moves[c.does], &mut dice).ok()?;
                        Some((t, c))
                    })
                });
                match next {
                    Some((t, c)) => {
                        s = t;
                        spent += c.cost;
                        used.push(c.does);
                    }
                    None => {
                        s = fresh.clone();
                        spent += self.base_cost;
                        bases += 1;
                    }
                }
            }
            out.costs.push(spent);
            out.bases += bases;
            for u in used {
                out.used[u] += 1;
            }
        }
        Some(out)
    }

    fn way(&self, bench: &Bench, plan: &Plan, mut played: Played, here: usize) -> Way {
        let n = played.costs.len();
        played.costs.sort_by(f64::total_cmp);
        let (average, half, most) = if n >= ENOUGH {
            let at = |share: f64| played.costs[((n - 1) as f64 * share).round() as usize];
            (
                played.costs.iter().sum::<f64>() / n as f64,
                at(0.5),
                at(0.9),
            )
        } else {
            // So rare that few runs got there: by the plan's own sums. Waiting
            // for something rare is spread the same whatever it is: half the
            // tries take 0.69 of the average, 9 in 10 up to 2.3 times it.
            let v = plan.value[here];
            (v, v * std::f64::consts::LN_2, v * std::f64::consts::LN_10)
        };
        let mut uses: Vec<(String, f64)> = Vec::new();
        for (m, times) in self.moves.iter().zip(&played.used).filter(|(_, t)| **t > 0) {
            for name in m.uses(&bench.data) {
                let each = *times as f64 / n.max(1) as f64;
                match uses.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, t)) => *t += each,
                    None => uses.push((name, each)),
                }
            }
        }
        let total =
            |(name, times): &(String, f64)| self.costs.get(name).copied().unwrap_or(0.0) * times;
        uses.sort_by(|a, b| total(b).total_cmp(&total(a)).then(a.0.cmp(&b.0)));
        let next = |at: usize| {
            if self.states[at].done {
                return Next::Done;
            }
            match plan.does[at] {
                Some(i) => Next::Do(self.moves[self.states[at].choices[i].does].clone()),
                None => Next::Restart,
            }
        };
        let own = |key: &Key| -> Vec<usize> { key.1.iter().filter_map(|t| got(*t)).collect() };
        let have = own(&self.states[here].key);
        let mut branches: Vec<Branch> = Vec::new();
        if let Some(i) = plan.does[here] {
            for &(to, share) in &self.states[here].choices[i].to {
                let after = own(&self.states[to].key);
                let gone = |a: &[usize], b: &[usize]| -> Vec<usize> {
                    a.iter().filter(|i| !b.contains(i)).copied().collect()
                };
                let b = Branch {
                    gains: gone(&after, &have),
                    loses: gone(&have, &after),
                    share,
                    then: next(to),
                };
                let same =
                    |o: &Branch| (&o.gains, &o.loses, &o.then) == (&b.gains, &b.loses, &b.then);
                match branches.iter_mut().find(|o| same(o)) {
                    Some(o) => o.share += share,
                    None => branches.push(b),
                }
            }
        }
        branches.sort_by(|a, b| b.share.total_cmp(&a.share));
        Way {
            next: next(here),
            branches,
            average,
            half,
            most,
            uses,
            bases: played.bases as f64 / n.max(1) as f64,
        }
    }
}

/// Every currency the planner could use on the base: the advisor's, and the
/// Fracturing Orb.
pub fn currencies(kit: &Kit, session: &Session) -> Vec<String> {
    let mut out = super::advisor::currencies(kit, session);
    out.push("Fracturing Orb".into());
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::craft::advisor::tests::{costs, full, kit, session};

    pub fn goal(kit: &Kit, wanted: &[&str]) -> Goal {
        let base = kit.data.bases[0].clone();
        let pool = kit.pool(&base);
        let all = choices(kit, &pool, &base);
        Goal {
            wanted: wanted
                .iter()
                .map(|id| Wanted::at_least(kit.find(id).unwrap(), &all))
                .collect(),
            base,
            item_level: 80,
        }
    }

    pub fn make(
        kit: &Kit,
        g: &Goal,
        s: &Session,
        costs: &Costs,
        base: f64,
    ) -> Result<Vec<Way>, No> {
        let pool = kit.pool(&g.base);
        let bench = bench(kit, &pool, g, s);
        let plans = Plans::new(&bench, g, s, costs, base, 3, &|| false)?;
        let at = std::time::Instant::now();
        let ways = plans.ways(&bench, s, 3, &|| false);
        println!(
            "{} states, played in {:?}",
            plans.states.len(),
            at.elapsed()
        );
        Ok(ways)
    }

    /// "20% reduced Attribute Requirements" is -20 to the game: better is
    /// further below 0 there, and nearer to it for a drawback that shrinks
    /// as the tiers go up.
    #[test]
    fn a_better_tier_of_a_reduction_is_a_bigger_reduction() {
        let tier = |id: &str, level, min, max| ModDef {
            level,
            stats: vec![crate::craft::StatRange {
                id: "stat".into(),
                min,
                max,
            }],
            id: id.into(),
            name: id.into(),
            affix: Affix::Suffix,
            families: vec!["Family".into()],
            enchant: false,
        };
        let ids = |least: usize, tiers: &[ModDef]| {
            let all: Vec<&ModDef> = tiers.iter().collect();
            Wanted::at_least(&tiers[least], &all).mods
        };
        let reduced = [
            tier("low", 24, -15, -15),
            tier("middle", 32, -20, -20),
            tier("high", 40, -25, -25),
        ];
        assert_eq!(ids(1, &reduced), ["middle", "high"]);
        let drawback = [
            tier("low", 24, -15, -15),
            tier("middle", 32, -10, -10),
            tier("high", 40, -5, -5),
        ];
        assert_eq!(ids(1, &drawback), ["middle", "high"]);
        let rolls = [
            tier("low", 24, 10, 19),
            tier("middle", 32, 20, 29),
            tier("high", 40, 30, 39),
        ];
        assert_eq!(ids(1, &rolls), ["middle", "high"]);
    }

    /// Ches's dagger, item level 67, has an essence's modifier of level 72:
    /// an essence adds its own whatever the item's level, an orb doesn't.
    #[test]
    fn an_essences_modifier_needs_no_item_level() {
        use crate::craft::CurrencyDef;
        use crate::craft::coe::CoeEssence;
        let mut kit = kit(&[("Life1", 100), ("Kill1", 100)]);
        for id in ["Chaos1", "Kill1"] {
            kit.data.mods.iter_mut().find(|m| m.id == id).unwrap().level = 72;
        }
        let item = "Metadata/Items/Currency/Essence";
        kit.data.essences.push(CurrencyDef {
            id: item.into(),
            name: "Essence of Ruin".into(),
            text: String::new(),
        });
        kit.coe.essences.push(CoeEssence {
            item: item.into(),
            removes: false,
            mods: [(1, vec!["Chaos1".to_owned()])].into(),
        });
        let at_67 = |wanted: &str| Goal {
            item_level: 67,
            ..goal(&kit, &[wanted])
        };
        let g = at_67("Chaos1");
        assert_eq!(g.impossible(&kit), None);
        let costs = costs(&[("Orb of Transmutation", 1.0), ("Essence of Ruin", 1.0)]);
        let ways = make(&kit, &g, &g.fresh(), &costs, 2.0).unwrap();
        assert!(ways[0].uses.iter().any(|(n, _)| n == "Essence of Ruin"));
        let why = at_67("Kill1").impossible(&kit).unwrap();
        assert!(
            why.contains("72") && why.contains("Life gained on Kill"),
            "{why}"
        );
    }

    /// A rune that allows a suffix more goes with the item that has it: a
    /// plan for a full item must not read as one with room.
    #[test]
    fn an_item_with_room_for_more_is_told_from_one_without() {
        let kit = kit(&[("Chaos1", 100)]);
        let g = goal(&kit, &["Chaos1"]);
        let plain = session(&kit, Rarity::Rare, &["Light1", "Regen1", "Kill1"]).item;
        let mut runed = plain.clone();
        runed.sockets.other_lines = vec!["+1 Suffix Modifier allowed".into()];
        assert_ne!(key(&g, &plain), key(&g, &runed));
        // One wanting nothing said of it is the same state as before.
        assert_eq!(key(&g, &plain), key(&g, &plain.clone()));
    }

    /// One orb in four gives the modifier, and only another base another
    /// try: (1 + 2) x 4, less the base that is there.
    #[test]
    fn one_try_in_four_costs_four_tries() {
        let kit = kit(&[("Chaos1", 100), ("Kill1", 300)]);
        let g = goal(&kit, &["Chaos1"]);
        let s = session(&kit, Rarity::Normal, &[]);
        let costs = costs(&[("Orb of Transmutation", 1.0)]);
        let ways = make(&kit, &g, &s, &costs, 2.0).unwrap();
        assert_eq!(ways.len(), 1);
        let w = &ways[0];
        assert!((w.average - 10.0).abs() < 1.5, "{}", w.average);
        assert!((w.bases - 3.0).abs() < 0.5, "{}", w.bases);
        let shares: Vec<_> = w
            .branches
            .iter()
            .map(|b| (b.share, b.then.clone()))
            .collect();
        assert_eq!(shares, [(0.75, Next::Restart), (0.25, Next::Done)]);
    }

    #[test]
    #[ignore = "a measurement: how long a plan takes on a full pool"]
    fn how_long_a_plan_takes() {
        let kit = full();
        let s = session(&kit, Rarity::Normal, &[]);
        let costs: Costs = currencies(&kit, &s).into_iter().map(|n| (n, 2.0)).collect();
        // How many of the goals, the smallest first: `PLANS=3`.
        let goals = std::env::var("PLANS").ok().and_then(|n| n.parse().ok());
        for wanted in [
            &["F1T7"][..],
            &["F1T7", "F13T6"],
            &["F1T6", "F13T6", "F14T5"],
            &["F1T5", "F2T5", "F13T6", "F14T5"],
            &["F1T5", "F2T5", "F3T5", "F13T5", "F14T5"],
        ]
        .into_iter()
        .take(goals.unwrap_or(2))
        {
            let g = goal(&kit, wanted);
            let at = std::time::Instant::now();
            match make(&kit, &g, &s, &costs, 5.0) {
                Ok(ways) => {
                    println!("{wanted:?}: {:?}", at.elapsed());
                    for w in &ways {
                        println!(
                            "   {:.0} {:.0} {:.0} {:?}",
                            w.average, w.half, w.most, w.uses
                        );
                    }
                }
                Err(e) => println!("{wanted:?}: {:?} {e:?}", at.elapsed()),
            }
        }
    }

    /// The plans for real wishes, from the app's own files (its cache's
    /// `game/craft.json` and Craft of Exile's data), printed to be read:
    ///
    /// ```sh
    /// POE2_CRAFT_TABLES=craft.json POE2_CRAFT_COE=data.json WANT="Gold Ring:80:life=6;fire resistance=5" \
    ///   cargo test -p pricer-core --lib a_real_wish -- --ignored --nocapture
    /// ```
    ///
    /// Each wish is a mod's words and which tier it should be at least.
    /// Every currency costs the same unless `COSTS="Chaos Orb=30;..."` says.
    #[test]
    #[ignore = "needs the app's tables and Craft of Exile's data"]
    fn a_real_wish() {
        let read = |var: &str| -> serde_json::Value {
            let path = std::env::var(var).unwrap_or_else(|_| panic!("set {var}"));
            let mut v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            v["data"].take()
        };
        let kit = Kit::new(
            serde_json::from_value(read("POE2_CRAFT_TABLES")).unwrap(),
            serde_json::from_value(read("POE2_CRAFT_COE")).unwrap(),
        );
        let want = std::env::var("WANT").expect("set WANT");
        let mut parts = want.splitn(3, ':');
        let name = parts.next().unwrap();
        let item_level = parts.next().unwrap().parse().unwrap();
        let base = kit
            .data
            .bases
            .iter()
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("no base {name}"))
            .clone();
        let pool = kit.pool(&base);
        let all = choices(&kit, &pool, &base);
        let mut wanted = Vec::new();
        for w in parts.next().unwrap().split(';') {
            let (words, tier) = w.split_once('=').unwrap();
            let mut found: Vec<_> = all
                .iter()
                .filter(|m| {
                    super::super::making_words::line(m, &kit)
                        .to_lowercase()
                        .contains(words)
                })
                .collect();
            found.sort_by_key(|m| std::cmp::Reverse(m.level));
            for m in &found {
                println!(
                    "  {} {} {}",
                    m.id,
                    m.level,
                    super::super::making_words::line(m, &kit)
                );
            }
            let tier: usize = tier.parse().unwrap();
            wanted.push(Wanted::at_least(found[tier - 1], &all));
        }
        let g = Goal {
            base,
            item_level,
            wanted,
        };
        let s = Session::new(blank(&g.base, item_level), g.base.clone());
        let mut costs: Costs = currencies(&kit, &s).into_iter().map(|n| (n, 2.0)).collect();
        // ONLY=1: nothing but what COSTS names has a price.
        if std::env::var_os("ONLY").is_some() {
            costs.clear();
        }
        for c in std::env::var("COSTS").unwrap_or_default().split(';') {
            if let Some((n, v)) = c.split_once('=') {
                costs.insert(n.to_owned(), v.parse().unwrap());
            }
        }
        let at = std::time::Instant::now();
        match make(&kit, &g, &s, &costs, 5.0) {
            Ok(ways) => {
                println!("{:?}", at.elapsed());
                for w in &ways {
                    println!(
                        "{:?}\n   average {:.0} half {:.0} most {:.0} bases {:.1} {:?}",
                        w.next, w.average, w.half, w.most, w.bases, w.uses
                    );
                }
            }
            Err(e) => println!("{:?} {e:?}", at.elapsed()),
        }
    }
}
