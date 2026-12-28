//! A fight to watch: the rotation played out once, start to end, with what
//! happened when kept as it goes, so the Skill rotation tab can play it
//! back on its pack layout (Ches, 2026-12-26: a play button on the layout
//! that's already there, to see why one rotation clears faster).
//!
//! It is not a second simulation. The same [`Play`] that works the numbers
//! out is run with a [`Film`] in it, so what is watched is what is counted:
//! a skill that seems to miss half the pack does miss it in the DPS too.
//!
//! Two things differ from the numbers beside it, and the window says so.
//! It is one fight, where the numbers of a rotation that kills average 41
//! lives around the one set ([`super::lives`]). And it is the start of the
//! fighting, where the long-run DPS leaves the ramp-up out.
//!
//! What the play-out simplifies, the replay shows as it is: a use's hit
//! lands as the use begins, enemies stand still, you are at once where a
//! skill is used from ([`Play::stand`]; drawn as a quick step there), and
//! counts of debuffs are averages (a 50% chance to poison leaves half a
//! poison).

use super::*;

/// Between two looks at the enemies, at most, in seconds. Life between two
/// looks is drawn along a straight line ([`Replay::moment`]), which ailments
/// follow closely, so this needs to be no finer than what the eye follows.
const LOOK: f64 = 0.1;

/// Enemies that die: watched for at least this long and this many packs.
/// The first pack alone would show only the opening (cooldowns all ready,
/// nothing poisoned), and packs that die in half a second go by too fast
/// to tell anything from one.
const LEAST_SECONDS: f64 = 6.0;
const LEAST_PACKS: usize = 3;

/// Past this, one whole pack is enough.
const LONG_ENOUGH: f64 = 30.0;

/// The longest replay of enemies that die, whether or not they did.
const LONGEST: f64 = 60.0;

/// Enemies that never die: two cycles (the second starts with poisons
/// still on), but between these. Without a length for the fight there is
/// no end to play to.
const CYCLES: usize = 2;
const CYCLES_RANGE: (f64, f64) = (10.0, 30.0);

/// How long before a use you are drawn on your way to where it is made
/// from, in seconds. Only to be seen: long enough to follow by eye, short
/// enough to belong to that use.
const STEP: f64 = 0.15;

/// A count of a debuff worth drawing. Counts are averages: under half of
/// one, it more likely isn't there.
const LIKELY: f64 = 0.5;

/// A fight as it went.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Replay {
    /// How long it is.
    pub seconds: f64,
    /// Each enemy's life (the tough one's is [`ReplayEnemy::life`]); none:
    /// they never die.
    pub life: Option<f64>,
    /// Every enemy that stood there, pack after pack.
    pub enemies: Vec<ReplayEnemy>,
    /// When each pack stood there first.
    pub packs: Vec<f64>,
    /// How long each pack that died took, from its standing there to its
    /// last death.
    pub cleared: Vec<f64>,
    /// What you used, in order.
    pub uses: Vec<ReplayUse>,
    /// What landed, in order: your own uses and all they set off.
    pub strikes: Vec<ReplayStrike>,
    /// It was stopped at the longest a replay is ([`LONGEST`]), its enemies
    /// still standing.
    pub cut_short: bool,
    /// Where you stood, in order: at the start, for each pack, and wherever
    /// a use took you.
    pub stands: Vec<ReplayStand>,
    looks: Vec<Look>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReplayEnemy {
    /// Its pack, from 0.
    pub pack: usize,
    pub at: Point,
    /// The pack's tough one ([`Rotation::tough`]).
    pub tough: bool,
    pub life: Option<f64>,
    pub died: Option<f64>,
}

/// A step you used: what your hands did.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayUse {
    pub at: f64,
    /// Seconds it took.
    pub takes: f64,
    pub skill: String,
}

/// You standing somewhere new.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayStand {
    pub at: f64,
    pub place: Point,
    /// You went there from the place before; false: a fresh pack, met from
    /// the start again.
    pub walked: bool,
}

/// Something landing on the enemies.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayStrike {
    pub at: f64,
    pub skill: String,
    /// It went off by itself (a triggered skill, a trap set off, a burst
    /// from an enemy's death), not as the use of a moment ago.
    pub by_itself: bool,
    pub centre: Point,
    /// Its area, in metres; none: it reaches by count.
    pub radius: Option<f64>,
    /// Whom it reached, by their place in [`Replay::enemies`].
    pub reached: Vec<usize>,
}

/// A debuff on an enemy.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayDebuff {
    /// As [`crate::debuffs`] names it, so its symbol can be drawn.
    pub name: &'static str,
    /// How many, as an average.
    pub count: f64,
}

/// The fight at one moment ([`Replay::moment`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moment {
    /// The pack standing there, from 0.
    pub pack: usize,
    /// Its enemies, the dead too, in the order of the layout's spots.
    pub enemies: Vec<Standing>,
    /// Damage dealt to every enemy so far.
    pub dealt: f64,
}

/// An enemy at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    /// Its place in [`Replay::enemies`].
    pub enemy: usize,
    /// It is the one aimed at.
    pub main: bool,
    pub dead: bool,
    /// The share of its life left; none: it never dies.
    pub left: Option<f64>,
    pub debuffs: Vec<ReplayDebuff>,
}

/// The enemies standing, looked at.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    at: f64,
    /// Damage dealt so far, to these and to all before them.
    dealt: f64,
    /// The main target first.
    enemies: Vec<Seen>,
}

#[derive(Debug, Clone, PartialEq)]
struct Seen {
    enemy: usize,
    left: Option<f64>,
    debuffs: Vec<ReplayDebuff>,
}

impl Replay {
    /// The fight `at` seconds in (kept within it).
    pub fn moment(&self, at: f64) -> Moment {
        let at = at.clamp(0.0, self.seconds);
        // The last look at that very moment: a use's landing is looked at
        // right after a look at the time it landed.
        let k = self.looks.partition_point(|l| l.at <= at);
        let Some(look) = k.checked_sub(1).and_then(|k| self.looks.get(k)) else {
            return Moment::default();
        };
        let next = self.looks.get(k);
        let way = next.map_or(0.0, |n| {
            ((at - look.at) / (n.at - look.at).max(1e-9)).clamp(0.0, 1.0)
        });
        let between = |a: f64, b: f64| a + (b - a) * way;
        let pack = self.packs.partition_point(|p| *p <= at).saturating_sub(1);
        let enemies = self
            .enemies
            .iter()
            .enumerate()
            .filter(|(_, e)| e.pack == pack)
            .map(|(i, e)| {
                let dead = e.died.is_some_and(|d| d <= at);
                let seen = look.enemies.iter().find(|s| s.enemy == i).filter(|_| !dead);
                let then = next.and_then(|n| n.enemies.iter().find(|s| s.enemy == i));
                Standing {
                    enemy: i,
                    main: !dead && look.enemies.first().is_some_and(|m| m.enemy == i),
                    dead,
                    left: match (seen.and_then(|s| s.left), then.and_then(|s| s.left)) {
                        (Some(a), Some(b)) => Some(between(a, b)),
                        (Some(a), None) => Some(a),
                        (None, _) => e.life.map(|_| 0.0),
                    },
                    debuffs: seen.map(|s| s.debuffs.clone()).unwrap_or_default(),
                }
            })
            .collect();
        Moment {
            pack,
            enemies,
            dealt: next.map_or(look.dealt, |n| between(look.dealt, n.dealt)),
        }
    }

    /// The use going on `at` seconds in; none: a wait for a cooldown.
    pub fn using(&self, at: f64) -> Option<&ReplayUse> {
        let k = self.uses.partition_point(|u| u.at <= at);
        self.uses[..k].last().filter(|u| at < u.at + u.takes)
    }

    /// Where you are `at` seconds in.
    pub fn you(&self, at: f64) -> Point {
        let k = self.stands.partition_point(|s| s.at <= at);
        let Some(here) = k.checked_sub(1).and_then(|k| self.stands.get(k)) else {
            return pack_layout::PLAYER;
        };
        let Some(next) = self.stands.get(k).filter(|n| n.walked) else {
            return here.place;
        };
        // On the way for the last of the time here.
        let way = STEP.min(next.at - here.at).max(1e-9);
        let gone = (1.0 - (next.at - at) / way).clamp(0.0, 1.0);
        let between = |a: f64, b: f64| a + (b - a) * gone;
        Point::new(
            between(here.place.x, next.place.x),
            between(here.place.y, next.place.y),
        )
    }

    /// The enemies that had died by `at`.
    pub fn dead_by(&self, at: f64) -> usize {
        let died = |e: &&ReplayEnemy| e.died.is_some_and(|d| d <= at);
        self.enemies.iter().filter(died).count()
    }
}

/// What a play-out being watched keeps as it goes: its hooks are called by
/// [`Play`] at the moments they are named for.
#[derive(Debug, Default)]
pub(super) struct Film {
    replay: Replay,
    /// Played no further than this.
    limit: f64,
    /// It's over: whatever the play-out still does (it stops only between
    /// steps) isn't seen.
    done: bool,
    /// What the enemies already gone had taken.
    taken_by_dead: f64,
    /// A use held back is landing now, not the one being used.
    pub(super) set_off: bool,
}

impl Film {
    fn new(life: Option<f64>, limit: f64) -> Film {
        Film {
            replay: Replay {
                life,
                packs: vec![0.0],
                stands: vec![ReplayStand {
                    at: 0.0,
                    place: pack_layout::PLAYER,
                    walked: false,
                }],
                ..Replay::default()
            },
            limit,
            ..Film::default()
        }
    }

    /// The next look on the way from `at` to `until`; none before then.
    pub(super) fn next_look(&self, at: f64, until: f64) -> Option<f64> {
        if self.done {
            return None;
        }
        // Exactly at its end too, so the last picture is of that moment.
        let next = (at + LOOK).min(if at < self.limit {
            self.limit
        } else {
            f64::INFINITY
        });
        (next < until).then_some(next)
    }

    /// A new enemy joins ([`Target::id`] counts them from 0 over the whole
    /// play-out, so it is the enemy's place in the list).
    pub(super) fn enemy(&mut self, e: &Target) {
        if self.done {
            return;
        }
        self.replay.enemies.push(ReplayEnemy {
            pack: self.replay.packs.len() - 1,
            at: e.at,
            tough: e.tough,
            life: e.life,
            died: None,
        });
    }

    /// You stand at `place` from `now`.
    pub(super) fn stands(&mut self, place: Point, now: f64, walked: bool) {
        if !self.done {
            self.replay.stands.push(ReplayStand {
                at: now,
                place,
                walked,
            });
        }
    }

    pub(super) fn died(&mut self, dead: &Target, now: f64) {
        if self.done {
            return;
        }
        // Not what it was dealt past its life: "dealt so far" then ends at
        // the lives of all who died.
        self.taken_by_dead += dead.life.map_or(dead.taken, |l| dead.taken.min(l));
        if let Some(e) = self.replay.enemies.get_mut(dead.id as usize) {
            e.died = Some(dead.died.unwrap_or(now));
        }
    }

    /// The whole pack is dead, a fresh one about to stand there: the
    /// replay's natural end once there is enough of it.
    pub(super) fn pack_cleared(&mut self, now: f64) {
        if self.done {
            return;
        }
        let r = &mut self.replay;
        let pack = r.packs.len() - 1;
        let last = r
            .enemies
            .iter()
            .filter(|e| e.pack == pack)
            .filter_map(|e| e.died)
            .fold(0.0, f64::max);
        r.cleared.push((last - r.packs[pack]).max(0.0));
        if (now >= LEAST_SECONDS && r.cleared.len() >= LEAST_PACKS) || now >= LONG_ENOUGH {
            // The last picture: everything dealt, nobody left.
            r.looks.push(Look {
                at: now,
                dealt: self.taken_by_dead,
                enemies: Vec::new(),
            });
            self.end(now);
        } else {
            r.packs.push(now);
        }
    }

    fn end(&mut self, now: f64) {
        self.done = true;
        self.replay.seconds = now;
    }
}

/// The debuffs on `e` at `now`, the likely ones. Read, not expired: looking
/// must leave the play-out as it was.
fn debuffs_on(e: &Target, now: f64) -> Vec<ReplayDebuff> {
    let mut on: Vec<ReplayDebuff> = Vec::new();
    let mut add = |kind: &str, count: f64| {
        // One without a symbol of the game's has no name to draw it by.
        let Some(d) = crate::debuffs::find(kind) else {
            return;
        };
        match on.iter_mut().find(|o| o.name == d.name) {
            Some(o) => o.count += count,
            None => on.push(ReplayDebuff {
                name: d.name,
                count,
            }),
        }
    };
    for i in e.on.iter().filter(|i| i.ends > now + 1e-12) {
        add(&kind_name(i), i.weight);
    }
    add("Impaled", e.impales.iter().map(|i| i.weight).sum());
    let withered = e.withered.iter().filter(|w| w.0 > now + 1e-12);
    add("Withered", withered.map(|w| w.1).sum());
    on.retain(|d| d.count >= LIKELY);
    // In the list's own order, so a symbol keeps its place as others come
    // and go.
    on.sort_by_key(|d| crate::debuffs::ALL.iter().position(|a| a.name == d.name));
    on
}

/// Whether a use of `step` does anything to an enemy it reaches: Shroud, a
/// warcry or a stance "reaches" the main target as every step does, but
/// drawing it land there would say something untrue.
fn touches(step: &Step, n: &StepNumbers) -> bool {
    n.hit.is_some_and(|h| h > 0.0)
        || !n.ailments.is_empty()
        || n.impales.is_some()
        || step.necrotic
        || step.effects.iter().any(|e| e.setting == PARRIED)
}

/// What the play-out tells its film; nothing without one.
impl Play<'_> {
    /// The enemies are looked at.
    pub(super) fn look(&mut self, now: f64) {
        let Some(film) = self.film.as_mut().filter(|f| !f.done) else {
            return;
        };
        let taken = |e: &Target| e.life.map_or(e.taken, |l| e.taken.min(l));
        // `taken` holds all of it whether or not they can die: hits,
        // ailments, bursts and Impales each go through it.
        film.replay.looks.push(Look {
            at: now,
            dealt: film.taken_by_dead + self.enemies.iter().map(taken).sum::<f64>(),
            enemies: self
                .enemies
                .iter()
                .map(|e| Seen {
                    enemy: e.id as usize,
                    left: e.life.map(|l| (1.0 - e.taken / l).clamp(0.0, 1.0)),
                    debuffs: debuffs_on(e, now),
                })
                .collect(),
        });
        if now >= film.limit {
            film.end(now);
        }
    }

    /// Step `i` is used, for `takes` seconds.
    pub(super) fn film_use(&mut self, i: usize, takes: f64, now: f64) {
        // One that takes no time went off by itself: only its landing.
        if self.steps[i].free {
            return;
        }
        if let Some(film) = self.film.as_mut().filter(|f| !f.done) {
            film.replay.uses.push(ReplayUse {
                at: now,
                takes,
                skill: self.steps[i].skill.clone(),
            });
        }
    }

    /// Step `i` lands on the enemies `ids`, round the main target.
    pub(super) fn film_strike(&mut self, i: usize, n: &StepNumbers, ids: &[u64], now: f64) {
        let Some(film) = &self.film else {
            return;
        };
        let step = &self.steps[i];
        if ids.is_empty() || !touches(step, n) {
            return;
        }
        let by_itself = step.free || film.set_off;
        // A pack on one spot is reached by count: a circle round it would
        // hold enemies the use didn't reach.
        let radius = self
            .area_of(i, n)
            .filter(|_| self.grid || self.enemies.len() == 1);
        let skill = step.skill.clone();
        let centre = self.enemies[0].at;
        self.film_landing(ReplayStrike {
            at: now,
            skill,
            by_itself,
            centre,
            radius,
            reached: ids.iter().map(|&id| id as usize).collect(),
        });
    }

    /// Something of a mechanic's own lands, round `centre`: a burst or a
    /// spread from a death, a link round the player. `reached` by their
    /// place in the pack.
    pub(super) fn film_burst(
        &mut self,
        skill: &str,
        by_itself: bool,
        centre: Point,
        radius: f64,
        reached: &[usize],
        now: f64,
    ) {
        // One that found nobody (the last of a pack to die) is no news.
        if self.film.is_none() || reached.is_empty() {
            return;
        }
        let reached = reached
            .iter()
            .map(|&k| self.enemies[k].id as usize)
            .collect();
        self.film_landing(ReplayStrike {
            at: now,
            skill: skill.to_owned(),
            by_itself,
            centre,
            radius: Some(radius).filter(|r| self.grid && r.is_finite()),
            reached,
        });
    }

    fn film_landing(&mut self, strike: ReplayStrike) {
        if let Some(film) = self.film.as_mut().filter(|f| !f.done) {
            film.replay.strikes.push(strike);
        }
    }

    fn watched(&self) -> bool {
        self.film.as_ref().is_some_and(|f| !f.done)
    }
}

/// `rotation` played once to be watched ([`Rotation::played_with`] gives
/// `played`), with PoB's numbers `known`: until a few packs have died when
/// its enemies die, over its fight's length when it has one, else a couple
/// of cycles.
pub fn replay(
    rotation: &Rotation,
    played: &Played,
    known: &[StepAnswer],
) -> Result<Replay, String> {
    let steps = &played.steps;
    let cycle = rotation.steps.len().min(steps.len());
    can_play(steps, known, cycle)?;
    let life = match rotation.kills {
        true => Some(life_played(rotation, known)?),
        false => None,
    };
    // Until the boss is dead: as long as the numbers say it takes, so the
    // film and the words over it agree.
    let fight = match rotation.boss_fight() {
        Some(BossFight::Life(_)) => simulate_rotation(rotation, played, known)?
            .fight
            .map(|f| f.seconds.min(FIGHT_RANGE.1)),
        Some(BossFight::Seconds(s)) => Some(s),
        None => None,
    };
    let limit = match (life, fight) {
        (Some(_), _) => LONGEST,
        (None, Some(seconds)) => seconds,
        (None, None) => CYCLES_RANGE.1,
    };
    let mut play = Play::new(
        steps,
        known,
        &played.triggered,
        played.filler_unpoisoned,
        rotation.layout(),
        life,
        rotation.tough_given(),
        rotation.enemy,
        // The film ends it; the numbers' own marks aren't wanted.
        Length::Settled(0.0),
    );
    let mut film = Film::new(life, limit);
    for e in &play.enemies {
        film.enemy(e);
    }
    play.film = Some(Box::new(film));
    play.look(0.0);
    if rotation.opener_given().is_some() {
        play.open(&played.opener);
    }
    let mut cycles = 0;
    'fight: while play.watched() {
        let began = play.now;
        for (i, step) in steps[..cycle].iter().enumerate() {
            for _ in 0..step.times.max(1) {
                play.next(i, played.filler);
                if !play.watched() {
                    break 'fight;
                }
            }
        }
        play.until_ready(0, played.filler);
        if play.now <= began {
            return Err("the rotation takes no time".into());
        }
        cycles += 1;
        let now = play.now;
        if life.is_none() && fight.is_none() && cycles >= CYCLES && now >= CYCLES_RANGE.0 {
            play.look(now);
            if let Some(film) = play.film.as_mut().filter(|f| !f.done) {
                film.end(now);
            }
        }
    }
    let film = play.film.take().ok_or("the fight wasn't kept")?;
    let mut replay = film.replay;
    replay.cut_short = life.is_some() && replay.packs.len() > replay.cleared.len();
    Ok(replay)
}
