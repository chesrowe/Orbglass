//! The season story: one page of a character's whole season, from its first
//! level to its hundredth (Ches, 2026-12-26: "hours, deaths, best sale,
//! biggest upgrade and the map that killed you most").
//!
//! Nearly all of it is already kept for something else, so it is only put
//! together here: the maps ([`crate::maps`]), the deaths
//! ([`crate::death`]), the boss times ([`crate::boss_times`]), the sales the
//! player confirmed ([`crate::shop`]) and the builds of each import
//! ([`crate::build_history`]). What nobody kept is how long the character
//! was played and when it reached each level: a [`Life`], which the log's one
//! reader ([`crate::road::Road`]) writes down.
//!
//! What isn't known is left out and said to be missing ([`Missing`]), with
//! what would fill it in, rather than shown as a nought.
//!
//! Times are seconds of the player's own clock, as the game's log has them
//! ([`crate::client_log::LogTime::seconds`]). The boss times, sales and imports are kept in
//! UTC, so the caller gives the way from one to the other.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::boss_times::BossTimes;
use crate::build_history::{Change, History, gist};
use crate::death::{Damage, Death, Journal as Deaths};
use crate::maps::Journal as Maps;
use crate::road::{ENDGAME, MAX_LEVEL, level_start};
use crate::shop::Shops;

/// A silence of the log this long wasn't play (seconds): the PC asleep, or
/// the game left standing. (A long crafting evening in the hideout is rarely
/// so quiet: trades, trips and the like are all in the log.)
const SILENCE: i64 = 60 * 60;

/// The game writes nothing when it is closed, so the time before it starts
/// again may have been spent out of it: no more than this counts.
const BEFORE_A_START: i64 = 5 * 60;

/// A day of play ends at this hour, not at midnight: an evening that ran to
/// 1 AM is one evening.
const DAY_ENDS: i64 = 5 * 3600;

const DAY: i64 = 86_400;

/// The day (counted from 1970) a moment of play belongs to.
fn day_of(at: i64) -> i64 {
    (at - DAY_ENDS).div_euclid(DAY)
}

/// A level reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    pub level: u32,
    /// The log's time, in seconds.
    pub at: i64,
    /// Seconds played by then.
    pub played: i64,
}

/// A character's time in the game, as the log tells it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Life {
    /// `Assassin`: as the last level-up had it.
    pub class: Option<String>,
    /// The first and the last moment of it seen.
    pub began: i64,
    pub until: i64,
    /// When it took over the name of an older character, if it did: what
    /// was before that isn't its own. (Not `began`, which can be a little
    /// late: the log names a character only when it levels, so its first
    /// map or two may come before.)
    pub anew: Option<i64>,
    /// Seconds in the game, towns and hideouts too, time away aside. Not
    /// the Road to 100's count, which is of the pace and so leaves out most
    /// of the time in the hideout: "hours played" is all of it.
    pub played: i64,
    /// The same by day ([`day_of`]).
    pub days: BTreeMap<i64, i64>,
    pub levels: Vec<Reached>,
    /// Each death's time, and the seconds played by then.
    pub deaths: Vec<(i64, i64)>,
    /// Seconds played when the first endgame map was entered.
    pub maps_from: Option<i64>,
}

impl Life {
    /// Time went from `before` to `now`. `starting`: the line that says so is
    /// the game's start or a login.
    pub fn pass(&mut self, before: i64, now: i64, starting: bool) {
        if self.began == 0 {
            (self.began, self.until) = (before, before);
        }
        let most = if starting { BEFORE_A_START } else { SILENCE };
        // From where it was counted to, not from the line before: a part of
        // the log read twice adds nothing. Another character's time in
        // between isn't this one's, hence the later of the two.
        let from = before.max(self.until);
        let passed = (now - from).max(0);
        self.until = self.until.max(now);
        let counted = match passed {
            p if p >= SILENCE => 0,
            p => p.min(most),
        };
        if counted > 0 {
            self.played += counted;
            *self.days.entry(day_of(from)).or_default() += counted;
        }
    }

    /// The log says it reached `level`; whether that is another character
    /// than before.
    pub fn reach(&mut self, level: u32, class: &str, at: i64) -> bool {
        let mut another = false;
        if let Some(last) = self.levels.last() {
            // Read before.
            if at <= last.at || level == last.level {
                return false;
            }
            if level < last.level {
                // A level is never lost: another character of that name,
                // made after the first was deleted (or a league later).
                *self = Life {
                    anew: Some(at),
                    ..Life::default()
                };
                another = true;
            }
        }
        if self.began == 0 {
            (self.began, self.until) = (at, at);
        }
        self.class = Some(class.to_owned());
        self.levels.push(Reached {
            level,
            at,
            played: self.played,
        });
        another
    }

    pub fn died(&mut self, at: i64) {
        if self.deaths.last().is_none_or(|(last, _)| *last < at) {
            self.deaths.push((at, self.played));
        }
    }

    pub fn entered_map(&mut self) {
        self.maps_from.get_or_insert(self.played);
    }

    /// How far along the levels it was after `played` seconds: between two
    /// level-ups, by the time between them. For the chart, where a death has
    /// to sit on the line.
    fn level_at(&self, played: i64) -> f64 {
        let after = self.levels.partition_point(|r| r.played <= played);
        let next = self.levels.get(after);
        let Some(last) = after.checked_sub(1).map(|i| self.levels[i]) else {
            return next.map_or(1.0, |r| f64::from(r.level));
        };
        let level = f64::from(last.level);
        let Some(next) = next else {
            return level;
        };
        let along = (played - last.played) as f64 / (next.played - last.played) as f64;
        level + along * f64::from(next.level - last.level)
    }
}

/// A character and what the log's reader knows of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lived {
    pub name: String,
    pub life: Life,
    /// The level and the whole experience, as last known.
    pub level: u32,
    pub experience: u64,
}

/// A change of the build that made the character stronger.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Upgrade {
    /// When it was imported.
    pub at: i64,
    /// What it was: the new items by name, or what changed in short.
    pub what: String,
    /// How much more than before, as shares: 0.38 is 38% more.
    pub damage: f64,
    pub toughness: f64,
}

/// Two imports next to each other, the later one the stronger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// The entries' times (unix), as the history has them.
    pub from: u64,
    pub to: u64,
    pub damage: f64,
    pub toughness: f64,
}

/// The step in a build history that made the character the most stronger,
/// damage and toughness counting alike. None before two imports have numbers
/// that compare.
///
/// Only the endgame's: in the campaign everything doubles every few levels,
/// and the best "upgrade" of a season would be an act 2 crossbow. And not a
/// step over several levels, which are most of what it gained then.
pub fn biggest_step(history: &History) -> Option<Step> {
    const LEVELS: u32 = 2;
    // Less than this is no upgrade to tell of.
    const LEAST: f64 = 0.01;
    let entries = &history.entries;
    // What the damage is of: whatever the most entries were worked out by,
    // or else a rotation tried once would decide it.
    let mut by: BTreeMap<&str, usize> = BTreeMap::new();
    for key in entries.iter().flat_map(|e| e.measures.keys()) {
        *by.entry(key).or_default() += 1;
    }
    let (key, _) = by.into_iter().max_by_key(|(_, n)| *n)?;
    let share = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => Some(b / a),
        _ => None,
    };
    entries
        .windows(2)
        .filter(|w| w[0].level >= ENDGAME && w[1].level.saturating_sub(w[0].level) <= LEVELS)
        .filter_map(|w| {
            let (a, b) = (w[0].measures.get(key)?, w[1].measures.get(key)?);
            // Worked out by another PoB or other settings: no comparison.
            if a.by != b.by {
                return None;
            }
            let (damage, toughness) =
                (share(a.damage, b.damage)?, share(a.toughness, b.toughness)?);
            let gain = damage * toughness;
            (gain >= 1.0 + LEAST).then_some((
                gain,
                Step {
                    from: w[0].at,
                    to: w[1].at,
                    damage: damage - 1.0,
                    toughness: toughness - 1.0,
                },
            ))
        })
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, step)| step)
}

/// What a step was, for its line: the new items by name, two at most, or
/// else the changes in short.
pub fn upgrade_words(changes: &[Change]) -> String {
    let new: Vec<&str> = changes
        .iter()
        .filter_map(|c| match c {
            // `Grim Grasp, Cultist Gauntlets`: the base says little here.
            Change::Item { now: Some(now), .. } => now.split(", ").next(),
            _ => None,
        })
        .collect();
    match new.as_slice() {
        [] => gist(changes),
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, _] => format!("{a}, {b} and another item"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more items", rest.len()),
    }
}

/// Everything the story is told from.
pub struct Sources<'a> {
    pub who: &'a Lived,
    pub maps: &'a Maps,
    pub deaths: &'a Deaths,
    pub bosses: &'a BossTimes,
    pub shops: &'a Shops,
    pub upgrade: Option<Upgrade>,
    /// Unix seconds as the player's clock has them.
    pub local: &'a dyn Fn(u64) -> i64,
}

/// A death on the chart.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mark {
    /// Seconds played by then, and how far along the levels.
    pub played: i64,
    pub level: f64,
    pub at: i64,
    /// Where, once the journal has it, and which damage did the most.
    pub place: Option<String>,
    pub killer: Option<Damage>,
}

/// The map that killed the most.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Deadliest {
    pub map: String,
    pub deaths: u32,
    pub runs: usize,
}

/// The damage that killed the most.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Killer {
    pub damage: Damage,
    /// It did the most damage in this many of the `of` deaths whose Death
    /// Summary was read.
    pub deaths: usize,
    pub of: usize,
}

/// Maps in a row without a death.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Streak {
    pub maps: usize,
    pub from: i64,
    pub to: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BestSale {
    pub title: String,
    /// `12 divine`.
    pub price: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FastestBoss {
    pub seconds: f64,
    pub area: Option<String>,
    pub at: i64,
    /// Of how many timed.
    pub of: usize,
}

/// The day most was played.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LongestDay {
    /// Its evening, for its date.
    pub at: i64,
    pub secs: i64,
    pub maps: usize,
    /// The levels it went from and to, when it gained any.
    pub levels: Option<(u32, u32)>,
}

/// Something the story has no word of yet, and that the player can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// No Death Summary was read.
    Killer,
    /// No two imports have numbers.
    Upgrade,
    /// No sale was confirmed.
    Sale,
    /// No boss was timed.
    Boss,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Story {
    pub name: String,
    pub class: Option<String>,
    pub level: u32,
    /// When level 100 was reached: the story is whole.
    pub hundred: Option<Reached>,
    pub began: i64,
    pub until: i64,
    /// The level the log begins at, when it lost the character's first ones
    /// (the file was deleted, or it was played on another PC).
    pub from_level: Option<u32>,
    pub played: i64,
    pub days: usize,
    pub maps: usize,
    pub deaths: usize,
    /// How many of them an Omen of Amelioration softened.
    pub omens: usize,
    /// Of all the experience level 100 takes, in percent.
    pub road_percent: f64,
    pub maps_from: Option<i64>,
    pub levels: Vec<Reached>,
    pub marks: Vec<Mark>,
    pub deadliest: Option<Deadliest>,
    pub killer: Option<Killer>,
    pub streak: Option<Streak>,
    pub upgrade: Option<Upgrade>,
    pub sale: Option<BestSale>,
    pub boss: Option<FastestBoss>,
    pub longest_day: Option<LongestDay>,
    pub missing: Vec<Missing>,
}

impl Story {
    /// The words under the number of deaths: "deaths, 2 with an omen", and one
    /// death isn't "1 deaths".
    pub fn deaths_words(&self) -> String {
        match (self.deaths, self.omens) {
            (1, 0) => "death".to_owned(),
            (1, _) => "death, with an omen".to_owned(),
            (_, 0) => "deaths".to_owned(),
            (_, n) => format!("deaths, {n} with an omen"),
        }
    }
}

/// Tells the story; none for a character the log never saw played.
pub fn tell(s: Sources<'_>) -> Option<Story> {
    let life = &s.who.life;
    if life.began == 0 {
        return None;
    }
    let name = s.who.name.as_str();
    // A name can have had another character before.
    let since = |at: i64| life.anew.is_none_or(|anew| at >= anew);
    let died: Vec<&Death> = s
        .deaths
        .of(name)
        .filter(|d| since(d.when.seconds()))
        .collect();
    // Oldest first.
    let mut runs: Vec<_> = s
        .maps
        .of(name)
        .filter(|r| r.counts() && since(r.when.seconds()))
        .collect();
    runs.reverse();

    let mut by_map: BTreeMap<&str, (u32, usize)> = BTreeMap::new();
    for run in &runs {
        let sum = by_map.entry(run.place()).or_default();
        sum.0 += run.deaths;
        sum.1 += 1;
    }
    // Of maps that killed alike, the one run less often is the deadlier.
    // Once isn't a pattern: every map died in would tie.
    let deadliest = by_map
        .into_iter()
        .filter(|(_, (deaths, _))| *deaths >= 2)
        .max_by_key(|(_, (deaths, n))| (*deaths, std::cmp::Reverse(*n)))
        .map(|(map, (deaths, runs))| Deadliest {
            map: map.to_owned(),
            deaths,
            runs,
        });

    let worst: Vec<Damage> = died
        .iter()
        .filter_map(|d| d.recap.as_ref()?.worst())
        .collect();
    let killer = Damage::ALL
        .into_iter()
        .map(|kind| (kind, worst.iter().filter(|w| **w == kind).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(_, n)| *n)
        .map(|(damage, deaths)| Killer {
            damage,
            deaths,
            of: worst.len(),
        });

    let streak = runs
        .split(|r| r.deaths > 0)
        .filter(|row| row.len() >= 2)
        .max_by_key(|row| row.len())
        .map(|row| Streak {
            maps: row.len(),
            from: row[0].when.seconds(),
            to: row[row.len() - 1].when.seconds(),
        });

    let kills: Vec<_> = s
        .bosses
        .of(Some(name))
        .map(|(_, k)| (k, (s.local)(k.at)))
        .filter(|(_, at)| since(*at))
        .collect();
    let boss = kills
        .iter()
        .min_by(|(a, _), (b, _)| a.seconds.total_cmp(&b.seconds))
        .map(|(kill, at)| FastestBoss {
            seconds: kill.seconds,
            area: kill.area.clone(),
            at: *at,
            of: kills.len(),
        });

    let sale = s
        .shops
        .shops
        .iter()
        .flat_map(|shop| shop.sales.iter().map(move |sale| (shop, sale)))
        .filter_map(|(shop, sale)| Some((shop, sale, sale.ask?, (s.local)(sale.at))))
        // The account's, whoever was played then: the shop doesn't know. So
        // only those since this character began.
        .filter(|(.., at)| *at >= life.began)
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(shop, sale, ask, at)| BestSale {
            title: sale.title.clone(),
            price: shop.shown(ask).to_string(),
            at,
        });

    let longest_day = life
        .days
        .iter()
        .max_by_key(|(_, secs)| **secs)
        .map(|(day, secs)| {
            let here = |at: i64| day_of(at) == *day;
            let after = life.levels.partition_point(|r| day_of(r.at) < *day);
            let last = life.levels.partition_point(|r| day_of(r.at) <= *day);
            // From the level the day began at, which the one before gave.
            let from = after.checked_sub(1).or((last > after).then_some(after));
            LongestDay {
                at: day * DAY + DAY / 2,
                secs: *secs,
                maps: runs.iter().filter(|r| here(r.when.seconds())).count(),
                levels: from
                    .zip(last.checked_sub(1))
                    .map(|(a, b)| (life.levels[a].level, life.levels[b].level))
                    .filter(|(a, b)| a < b),
            }
        });

    let marks = life
        .deaths
        .iter()
        .map(|(at, played)| {
            let told = died.iter().find(|d| d.when.seconds() == *at);
            Mark {
                played: *played,
                level: life.level_at(*played),
                at: *at,
                place: told.map(|d| d.place().to_owned()),
                killer: told.and_then(|d| d.recap.as_ref()?.worst()),
            }
        })
        .collect();

    let missing = [
        // Nothing killed it yet: nothing to read.
        (killer.is_none() && !died.is_empty(), Missing::Killer),
        (s.upgrade.is_none(), Missing::Upgrade),
        (sale.is_none(), Missing::Sale),
        (boss.is_none(), Missing::Boss),
    ];
    let level = s.who.level.max(life.levels.last().map_or(0, |r| r.level));
    Some(Story {
        name: name.to_owned(),
        class: life.class.clone(),
        level,
        hundred: life.levels.iter().find(|r| r.level >= MAX_LEVEL).copied(),
        began: life.began,
        until: life.until,
        from_level: life.levels.first().map(|r| r.level).filter(|l| *l > 2),
        played: life.played,
        days: life.days.len(),
        maps: runs.len(),
        deaths: life.deaths.len().max(died.len()),
        omens: died.iter().filter(|d| d.omen).count(),
        road_percent: s.who.experience as f64 / level_start(MAX_LEVEL) as f64 * 100.0,
        maps_from: life.maps_from,
        levels: life.levels.clone(),
        marks,
        deadliest,
        killer,
        streak,
        upgrade: s.upgrade,
        sale,
        boss,
        longest_day,
        missing: missing
            .into_iter()
            .filter_map(|(is, what)| is.then_some(what))
            .collect(),
    })
}

/// A moment's date, as the story writes it, as the rest of
/// Progress does: `Dec 26`.
pub fn date(at: i64) -> String {
    let (_, date, _) = crate::build_history::day_and_time(at);
    match date.split_once(' ') {
        Some((day, month)) => format!("{month} {day}"),
        None => date,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boss_times::{Kill, Kind};
    use crate::build_history::{Entry, Measure};
    use crate::client_log::parse_line;
    use crate::death::Recap;
    use crate::maps::Run;
    use crate::road::Road;
    use crate::shop::{Sale, Shop};

    /// Feeds the log's lines, `DD HH:MM:SS message`, all of them Hero's.
    fn log(road: &mut Road, lines: &[&str]) {
        for text in lines {
            let (day, rest) = text.split_once(' ').unwrap();
            let (time, message) = rest.split_once(' ').unwrap();
            let line = format!("2026/12/{day} {time} 1 a [INFO Client 1] {message}");
            let line = parse_line(&line).unwrap_or_else(|| panic!("not read: {line}"));
            road.apply(&line, Some("Hero"));
        }
    }

    fn hero(road: &Road) -> Lived {
        road.lived().into_iter().find(|l| l.name == "Hero").unwrap()
    }

    const HIDEOUT: &str = "Generating level 65 area \"HideoutFelled\" with seed 1";

    fn hideout(at: &str) -> String {
        format!("{at} {HIDEOUT}")
    }

    /// A story told from the log alone, with whatever else is given.
    fn told(road: &mut Road, more: impl FnOnce(&mut Deaths, &mut BossTimes, &mut Shops)) -> Story {
        let (mut maps, mut deaths) = (Maps::default(), Deaths::default());
        for run in road.take_runs() {
            maps.put(run);
        }
        for death in road.take_deaths() {
            deaths.add(death);
        }
        let (mut bosses, mut shops) = (BossTimes::default(), Shops::default());
        more(&mut deaths, &mut bosses, &mut shops);
        tell(Sources {
            who: &hero(road),
            maps: &maps,
            deaths: &deaths,
            bosses: &bosses,
            shops: &shops,
            upgrade: None,
            local: &|at| at as i64,
        })
        .unwrap()
    }

    /// Audit, sixth pass: a first death that used up an omen read "1 deaths,
    /// 1 with an omen".
    #[test]
    fn one_death_with_an_omen_is_no_plural() {
        let mut road = Road::default();
        log(
            &mut road,
            &[&hideout("24 10:00:00"), &hideout("24 11:00:00")],
        );
        let mut story = told(&mut road, |_, _, _| {});
        let mut words = |deaths, omens| {
            (story.deaths, story.omens) = (deaths, omens);
            story.deaths_words()
        };
        assert_eq!(words(1, 1), "death, with an omen");
        assert_eq!(words(1, 0), "death");
        assert_eq!(words(3, 1), "deaths, 1 with an omen");
        assert_eq!(words(0, 0), "deaths");
    }

    #[test]
    fn hours_are_the_whole_time_in_the_game_and_none_out_of_it() {
        let mut road = Road::default();
        log(
            &mut road,
            &[
                &hideout("24 10:00:00"),
                // 40 minutes of crafting count here, though not in the pace.
                "24 10:40:00 : Trade accepted.",
                "24 10:40:00 : AFK mode is now ON. Autoreply \"x\"",
                "24 11:30:00 : AFK mode is now OFF.",
                "24 11:40:00 : Trade accepted.",
                // The game closed some time before it was started again.
                "24 12:20:00 Connected to dal.login.pathofexile2.com in 47ms.",
                &hideout("24 12:21:00"),
                // The PC slept.
                "24 23:50:00 : Trade accepted.",
                "25 00:20:00 : Trade accepted.",
            ],
        );
        let life = hero(&road).life;
        assert_eq!(life.played, (40 + 10 + 5 + 30) * 60);
        // Past midnight is still the evening's day.
        assert_eq!(life.days.len(), 1);
    }

    #[test]
    fn a_part_of_the_log_read_again_adds_nothing() {
        let lines = [
            "24 10:00:00 Generating level 79 area \"MapOasis\" with seed 5",
            "24 10:10:00 : Hero (Assassin) is now level 90",
            "24 10:20:00 : Hero has been slain.",
            "24 10:30:00 : Hero (Assassin) is now level 91",
        ];
        let mut road = Road::default();
        log(&mut road, &lines);
        let once = hero(&road).life;
        assert_eq!((once.played, once.levels.len()), (1800, 2));
        log(&mut road, &lines);
        assert_eq!(hero(&road).life, once);
    }

    #[test]
    fn another_character_of_the_same_name_starts_anew() {
        let mut road = Road::default();
        log(
            &mut road,
            &[
                "20 10:00:00 Generating level 79 area \"MapOasis\" with seed 5",
                "20 10:10:00 : Hero has been slain.",
                "20 10:20:00 : Hero (Assassin) is now level 90",
                "24 10:00:00 Generating level 2 area \"G1_1\" with seed 1",
                "24 10:05:00 : Hero (Monk) is now level 2",
                "24 10:15:00 : Hero (Monk) is now level 3",
            ],
        );
        let story = told(&mut road, |_, _, _| {});
        assert_eq!((story.level, story.played), (3, 600));
        assert_eq!(story.class.as_deref(), Some("Monk"));
        assert_eq!((story.maps, story.deaths, story.maps_from), (0, 0, None));
        assert_eq!(story.from_level, None);
    }

    #[test]
    fn a_season_is_told_from_what_is_kept() {
        let mut road = Road::default();
        let map = |at: &str, area: &str, seed: u32| {
            format!("{at} Generating level 79 area \"Map{area}\" with seed {seed}")
        };
        let slain = |at: &str| format!("{at} : Hero has been slain.");
        log(
            &mut road,
            &[
                &map("24 10:00:00", "Oasis", 5),
                "24 10:00:02 [SCENE] Set Source [Oasis]",
                &slain("24 10:05:00"),
                &hideout("24 10:10:00"),
                "24 10:20:00 : Hero (Assassin) is now level 98",
                &map("24 10:30:00", "Oasis", 6),
                "24 10:30:02 [SCENE] Set Source [Oasis]",
                &slain("24 10:35:00"),
                &map("24 10:40:00", "Bog", 7),
                &map("24 10:50:00", "Bog", 8),
                &map("24 11:00:00", "Mesa", 9),
                "25 10:00:00 : Hero (Assassin) is now level 99",
                &map("25 10:10:00", "Bog", 10),
                &slain("25 10:15:00"),
                "25 10:20:00 : Hero (Assassin) is now level 100",
            ],
        );
        assert!(road.take_hundred());
        assert!(!road.take_hundred(), "told once");
        let story = told(&mut road, |deaths, bosses, shops| {
            for (death, fire) in deaths.deaths.iter_mut().zip([90, 80, 10]) {
                death.recap = Some(Recap {
                    total: 100,
                    damage: [0, fire, 100 - fire, 0, 0],
                    ..Recap::default()
                });
            }
            let at = |day: i64| (hero_day(day)) as u64;
            for (day, seconds) in [(24, 9.5), (25, 4.2)] {
                bosses.add(Kill {
                    at: at(day),
                    seconds,
                    kind: Kind::Map,
                    area: Some("Bog".into()),
                    character: Some("Hero".into()),
                });
            }
            let sale = |title: &str, ask, day| Sale {
                title: title.into(),
                ask: Some(ask),
                fair: None,
                took: 60,
                at: at(day),
                noticed: None,
                site: None,
            };
            shops.shops.push(Shop {
                divine: Some(100.0),
                sales: vec![
                    sale("Older", 9000.0, 20),
                    sale("Ring", 1200.0, 24),
                    sale("Belt", 30.0, 25),
                ],
                ..Shop::default()
            });
        });
        assert_eq!((story.level, story.hundred.unwrap().level), (100, 100));
        assert_eq!((story.deaths, story.road_percent), (3, 100.0));
        let d = story.deadliest.unwrap();
        assert_eq!((d.map.as_str(), d.deaths, d.runs), ("Oasis", 2, 2));
        let k = story.killer.unwrap();
        assert_eq!((k.damage, k.deaths, k.of), (Damage::Fire, 2, 3));
        assert_eq!(story.streak.unwrap().maps, 3);
        let b = story.boss.unwrap();
        assert_eq!((b.seconds, b.of), (4.2, 2));
        // The dearest of the season, not the older one.
        assert_eq!(story.sale.unwrap().price, "12 div");
        let day = story.longest_day.unwrap();
        assert_eq!(date(day.at), "Dec 24");
        assert_eq!((day.secs, day.maps), (3600, 5));
        assert_eq!(story.missing, [Missing::Upgrade]);
        // Each death sits on the line, told with its place.
        assert_eq!(story.marks[0].place.as_deref(), Some("Oasis"));
        assert_eq!(story.marks[0].level, 98.0);
        let last = story.marks[2].level;
        assert!((99.0..100.0).contains(&last), "{last}");
    }

    /// Noon of a day of December 2026.
    fn hero_day(day: i64) -> i64 {
        crate::client_log::LogTime {
            year: 2026,
            month: 12,
            day: day as u8,
            hour: 12,
            minute: 0,
            second: 0,
        }
        .seconds()
    }

    #[test]
    fn an_empty_season_says_what_would_fill_it() {
        let mut road = Road::default();
        log(
            &mut road,
            &[
                "24 10:00:00 Generating level 2 area \"G1_1\" with seed 1",
                "24 10:05:00 : Hero (Monk) is now level 40",
            ],
        );
        let story = told(&mut road, |_, _, _| {});
        assert_eq!(story.from_level, Some(40), "the log begins late");
        assert_eq!(
            story.missing,
            [Missing::Upgrade, Missing::Sale, Missing::Boss]
        );
        assert!(
            tell(Sources {
                who: &Lived::default(),
                maps: &Maps::default(),
                deaths: &Deaths::default(),
                bosses: &BossTimes::default(),
                shops: &Shops::default(),
                upgrade: None,
                local: &|_| 0,
            })
            .is_none()
        );
    }

    #[test]
    fn a_map_left_at_once_neither_counts_nor_breaks_a_streak() {
        let run = |minute: u8, secs, deaths| Run {
            when: crate::client_log::LogTime {
                year: 2026,
                month: 12,
                day: 24,
                hour: 10,
                minute,
                second: 0,
            },
            area: "MapBog".into(),
            seed: Some(u64::from(minute)),
            area_name: None,
            area_level: 79,
            character: "Hero".into(),
            secs,
            deaths,
            gained: 0.0,
            measured: 0,
            waystone: None,
            skipped: false,
        };
        let mut maps = Maps::default();
        for r in [run(1, 300, 0), run(2, 5, 0), run(3, 300, 0), run(4, 300, 1)] {
            maps.put(r);
        }
        let who = Lived {
            name: "Hero".into(),
            life: Life {
                began: 1,
                ..Life::default()
            },
            ..Lived::default()
        };
        let story = tell(Sources {
            who: &who,
            maps: &maps,
            deaths: &Deaths::default(),
            bosses: &BossTimes::default(),
            shops: &Shops::default(),
            upgrade: None,
            local: &|_| 0,
        })
        .unwrap();
        assert_eq!((story.maps, story.streak.unwrap().maps), (3, 2));
        assert_eq!(story.deadliest, None, "once is no pattern");
    }

    #[test]
    fn the_biggest_step_is_an_endgame_one_that_compares() {
        let entry = |at, level, by: &str, damage, toughness| Entry {
            at,
            level,
            measures: [(
                "Bossing".to_owned(),
                Measure {
                    by: by.into(),
                    damage: Some(damage),
                    toughness: Some(toughness),
                    ..Measure::default()
                },
            )]
            .into(),
            ..Entry::default()
        };
        let history = History {
            name: "Hero".into(),
            entries: vec![
                entry(1, 30, "a", 10.0, 10.0),
                // The campaign's leap, and one over many levels.
                entry(2, 32, "a", 90.0, 90.0),
                entry(3, 80, "a", 900.0, 100.0),
                entry(4, 81, "a", 1000.0, 100.0),
                // More damage for much less toughness is no upgrade.
                entry(5, 81, "a", 1500.0, 50.0),
                entry(6, 82, "a", 1500.0, 65.0),
                // Another rotation's or PoB's numbers.
                entry(7, 82, "b", 9000.0, 900.0),
            ],
        };
        let step = biggest_step(&history).unwrap();
        assert_eq!((step.from, step.to), (5, 6));
        assert!(step.damage.abs() < 1e-9 && (step.toughness - 0.3).abs() < 1e-9);
        assert_eq!(biggest_step(&History::default()), None);
    }

    #[test]
    fn an_upgrade_is_named_by_its_new_items() {
        let item = |now: &str| Change::Item {
            slot: "Ring".into(),
            was: None,
            now: Some(now.into()),
        };
        let level = Change::Level { from: 90, to: 91 };
        let all = [
            level.clone(),
            item("Grim Grasp, Cultist Gauntlets"),
            item("Viper's Bite"),
            item("Doom Loop, Breach Ring"),
        ];
        assert_eq!(upgrade_words(&all[..2]), "Grim Grasp");
        assert_eq!(upgrade_words(&all[..3]), "Grim Grasp and Viper's Bite");
        assert_eq!(
            upgrade_words(&all),
            "Grim Grasp, Viper's Bite and another item"
        );
        assert_eq!(upgrade_words(&[level]), "Level 91");
    }
}
