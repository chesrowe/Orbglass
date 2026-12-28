//! Doom Blast, which a supported Curse leaves behind
//! ([`TriggerKind::CurseEnds`]): Imminent Doom's goes off "shortly after
//! their Curses are removed from targets", Impending Doom's "when Cursed
//! targets die".
//!
//! PoB works the blast out as a skill of its own, so until 2026-12-28 a
//! rotation left it out unless the player added a "Doom Blast" step by
//! hand, and Imminent Doom looked worth nothing (Ches asked what it does
//! for a build). A step by hand also took it to go off at once, on every
//! cast; here it waits for the Curse to end.
//!
//! A Curse ends when its time is up or when another takes its place: the
//! same skill cast again, or a different Curse past the enemy's limit. That
//! is PoB's reading too (CalcTriggers' `doomBlastRate`: "when they expire,
//! when they are replaced"). So a Curse cast faster than it lasts blasts
//! once a cast. Hexblast, which also takes Curses off, isn't played out.
//!
//! On a pack, one blast is counted on each enemy for each Curse. Every
//! Cursed enemy sets off its own, so those standing close may be hit by
//! their neighbours' too, but whether the game lets them all hit isn't
//! known, and this can't promise too much.

use super::*;

/// Seconds between a Curse ending and its blast. The gem says "shortly
/// after", its data `vicious_hex_explosion_delay_ms_maximum` 400: taken as
/// anything up to 0.4 s, so half of it on average.
const BLAST_DELAY: f64 = 0.2;

#[derive(Debug)]
pub(super) struct DoomBlast {
    /// Doom Blast's step.
    blast: usize,
    /// The Curses on the enemies, the oldest first.
    up: Vec<Curse>,
    /// Some Curse of the rotation has Impending Doom.
    on_death: bool,
}

#[derive(Debug)]
struct Curse {
    skill: String,
    mark: bool,
    zone: bool,
    ends: f64,
    /// The enemies it is on ([`Target`]'s id).
    on: Vec<u64>,
    doom: Option<Doom>,
    /// Its blast's place in [`Play::later`]: the time it is due.
    due: Option<f64>,
}

impl DoomBlast {
    /// None without a Doom Blast the rotation sets off by itself.
    pub(super) fn new(numbers: &[StepAnswer], triggered: &[Triggered]) -> Option<Self> {
        let blast = triggered
            .iter()
            .find(|t| t.kind == TriggerKind::CurseEnds)?
            .step;
        let on_death = numbers
            .iter()
            .flat_map(|a| &a.variants)
            .filter_map(|n| n.curse.as_ref())
            .any(|c| c.doom == Some(Doom::Death));
        Some(DoomBlast {
            blast,
            up: Vec::new(),
            on_death,
        })
    }

    /// Takes the blast due at `due` off the schedule. False: it has gone
    /// off already.
    fn unschedule(&self, play: &mut Play<'_>, due: f64) -> bool {
        let at = play
            .later
            .iter()
            .position(|&(when, step)| step == self.blast && when == due);
        at.map(|k| play.later.remove(k)).is_some()
    }

    /// `old` is taken off at `at`, before its time: its blast comes sooner.
    fn replaced(&self, play: &mut Play<'_>, old: &Curse, at: f64) {
        if let Some(due) = old.due.filter(|&due| due > at + BLAST_DELAY)
            && self.unschedule(play, due)
        {
            play.later.push((at + BLAST_DELAY, self.blast));
        }
    }
}

impl Mechanic for DoomBlast {
    /// A Curse lands. From this hook rather than `triggers`, as only here
    /// are the enemies it reached known.
    fn landed(&mut self, play: &mut Play<'_>, u: &Use<'_>, landing: &Landing) {
        let Some(c) = &u.numbers.curse else { return };
        // It takes hold once its delay is over: an old Curse stays till then.
        let from = u.now + c.delay.max(0.0);
        self.up.retain(|x| x.ends > from);
        let skill = &play.steps[u.step].skill;
        if !c.zone {
            while let Some(k) = self.up.iter().position(|x| x.skill == *skill) {
                let old = self.up.remove(k);
                self.replaced(play, &old, from);
            }
            let limit = c.limit.max(1.0) as usize;
            let rivals = |x: &Curse| !x.zone && x.mark == c.mark;
            while self.up.iter().filter(|x| rivals(x)).count() >= limit {
                let Some(k) = self.up.iter().position(rivals) else {
                    break;
                };
                let old = self.up.remove(k);
                self.replaced(play, &old, from);
            }
        }
        let ends = from + c.lasts;
        let due = (c.doom == Some(Doom::Removed)).then_some(ends + BLAST_DELAY);
        if let Some(due) = due {
            play.later.push((due, self.blast));
        }
        let on = landing.targets.iter().map(|&k| play.enemies[k].id);
        self.up.push(Curse {
            skill: skill.clone(),
            mark: c.mark,
            zone: c.zone,
            ends,
            on: on.collect(),
            doom: c.doom,
            due,
        });
    }

    /// The dead enemy's Curses go with it. One that was on nobody else
    /// leaves no blast for the next pack; whether Imminent Doom counts a
    /// death as its Curse being removed isn't known, so it isn't counted.
    /// Impending Doom blasts around the enemy, on whoever is left.
    fn died(&mut self, play: &mut Play<'_>, dead: &Target, now: f64) {
        let mut up = std::mem::take(&mut self.up);
        let mut blasts = false;
        for c in up.iter_mut().filter(|c| c.on.contains(&dead.id)) {
            blasts |= c.doom == Some(Doom::Death) && c.ends > now;
            c.on.retain(|id| *id != dead.id);
            if let Some(due) = c.due.filter(|_| c.on.is_empty()) {
                self.unschedule(play, due);
            }
        }
        up.retain(|c| !c.on.is_empty());
        self.up = up;
        // Impending Doom's has a cooldown (0.15 s, 3 stored uses), so a
        // pack that dies at once doesn't blast for every enemy. Those due
        // now haven't started theirs yet, so they are counted here.
        let waiting = play.later.iter().filter(|l| l.1 == self.blast).count();
        let stored = play.numbers[self.blast]
            .variants
            .first()
            .map_or(1, super::super::play::stored_uses);
        if blasts
            && !play.enemies.is_empty()
            && waiting < stored
            && play.ready_at(self.blast) <= now + 1e-9
        {
            play.later.push((now, self.blast));
        }
    }

    fn notes(&self, play: &Play<'_>, _cycles: usize, notes: &mut Vec<String>) {
        if self.on_death && play.life.is_none() {
            notes.push(
                "Impending Doom's Doom Blast goes off only when a Cursed enemy dies: tick \
                 \"Enemies die\" to count it."
                    .into(),
            );
        }
    }
}
