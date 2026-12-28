//! A skill rotation between Claude and the app: the words Claude sets one
//! up in, a kept rotation told in those same words, and how it is put to the
//! player.
//!
//! One type goes both ways on purpose. A rotation Claude changes is given
//! back whole, so whatever it can read of one it must be able to say again,
//! and the other way round: with a list of settings for each direction, one
//! left out of either would be lost from the player's rotation without a
//! word. The tests hold it to that, setting by setting.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pack_layout::Preset;
use crate::rotation::{BossFight, Enemy, Kept, Rotation, Step};

/// A rotation as Claude reads and writes it. Every setting left out is as a
/// new rotation in the Skill rotation tab has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RotationAsk {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// As [`Step::parse`] reads them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enemy: Option<Enemy>,
    /// The boss's life ([`Rotation::boss_life`]), or how long it takes to
    /// die now, which the app works the life out from: never both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boss_life: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fight_seconds: Option<f64>,
    /// As [`crate::pack_layout::Layout::parse`] reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filler: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filler_unpoisoned: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    /// As [`crate::rotation::Opener::parse`] reads them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traps_first: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub enemies_die: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enemy_life: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tough_enemy: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_triggers: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serpent_targets: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub serpent_needs_heavy_poison: bool,
}

impl RotationAsk {
    /// A kept rotation in Claude's words. What counts for nothing as the
    /// rotation is set (a filler while cooldowns are waited out, traps
    /// before a fight without a length) is left out: the command refuses
    /// it, and Claude would take it for something that counts.
    pub fn of(r: &Rotation) -> Self {
        let layout = r.layout.and_then(|l| l.spec());
        RotationAsk {
            name: Some(r.shown_name()),
            steps: r.steps.iter().map(Step::spec).collect(),
            enemy: r.enemy,
            boss_life: r.boss_life,
            fight_seconds: r.fight.filter(|_| r.boss_life.is_none()),
            pack: (layout.is_none() && r.pack() > 1).then(|| r.pack()),
            layout,
            filler: r.filler.clone().filter(|_| !r.wait),
            filler_unpoisoned: r.filler_unpoisoned.clone().filter(|_| !r.wait),
            wait: r.wait,
            traps_first: r.opener_given().map(|o| o.label()),
            enemies_die: r.kills,
            enemy_life: r.life_given(),
            tough_enemy: r.tough_given(),
            no_triggers: r.no_triggers,
            serpent_targets: (r.serpent_targets > 0).then_some(r.serpent_targets),
            serpent_needs_heavy_poison: r.serpent_threshold,
        }
    }

    /// The options of the `rotation` command that say the same, each value
    /// glued to its flag.
    pub fn args(&self) -> Vec<String> {
        fn arg(flag: &str, value: impl std::fmt::Display) -> Option<String> {
            Some(format!("--{flag}={value}"))
        }
        let on = |flag: &str, set: bool| set.then(|| format!("--{flag}"));
        let mut out: Vec<String> = self.steps.iter().filter_map(|s| arg("step", s)).collect();
        // A life or a tougher enemy says that they die, so leaving out
        // `enemies_die` beside one isn't answered with the wrong numbers.
        let die = self.enemies_die || self.enemy_life.is_some() || self.tough_enemy.is_some();
        let life = self.enemy_life.map_or("pob".into(), |l| l.to_string());
        out.extend(
            [
                self.name.as_ref().and_then(|v| arg("name", v)),
                self.enemy.and_then(|v| arg("enemy", v.name())),
                self.fight_seconds.and_then(|v| arg("fight", v)),
                self.boss_life.and_then(|v| arg("boss-life", v)),
                self.layout.as_ref().and_then(|v| arg("layout", v)),
                self.pack.and_then(|v| arg("pack", v)),
                self.filler.as_ref().and_then(|v| arg("filler", v)),
                self.filler_unpoisoned
                    .as_ref()
                    .and_then(|v| arg("filler-unpoisoned", v)),
                on("wait", self.wait),
                self.traps_first.as_ref().and_then(|v| arg("opener", v)),
                die.then(|| format!("--kills={life}")),
                self.tough_enemy.and_then(|v| arg("tough", v)),
                on("no-triggers", self.no_triggers),
                self.serpent_targets.and_then(|v| match v {
                    0 => arg("serpent-targets", "all"),
                    n => arg("serpent-targets", n),
                }),
                on("serpent-threshold", self.serpent_needs_heavy_poison),
            ]
            .into_iter()
            .flatten(),
        );
        out
    }

    /// The schema's properties, for the tools that take one. `name` says
    /// something else in each.
    pub(super) fn schema(name: &str) -> Value {
        let text = |about: &str| json!({ "type": "string", "description": about });
        let whole = |about: &str| json!({ "type": "integer", "description": about });
        let number = |about: &str| json!({ "type": "number", "description": about });
        let yes = |about: &str| json!({ "type": "boolean", "description": about });
        json!({
            "name": text(name),
            "steps": { "type": "array", "items": { "type": "string" }, "description": STEPS },
            "enemy": {
                "type": "string",
                "enum": Enemy::ALL.map(Enemy::name),
                "description": "What it is used on. Left out: as the build's Configuration has it.",
            },
            "fight_seconds": number("About how many seconds the player's bosses take to die now, with the build as it is (3 to 120). The app works out the boss's life from it, once, and every change is then measured against that same boss: a stronger build kills it sooner. Give this when the player knows the time, boss_life when a life is known already; not both. With neither: the long run, a boss that never dies. Counts for nothing when enemies_die."),
            "boss_life": number("The boss's life. The fight lasts until the rotation has dealt that much, so slow damage counts only as far as it is dealt by then. A rotation you change has it already: leave it as it is unless the player's bosses are tougher or weaker now, or the player asks for a longer fight (more life). It is in the app's own damage, not the number the game would show."),
            "layout": text("Where the enemies stand: boss (one alone), clump (6 close together), loose (8 over 3 m, an ordinary map pack), line (6 in a corridor), adds (a boss and 4 around it). @1.5 after it stretches the gaps. Each skill then reaches what its area reaches. Better than pack."),
            "pack": whole("Instead of layout: how many enemies stand on one spot, 1 to 50, each step reaching as many as its targets= says."),
            "filler": text("The skill used while a step waits for its cooldown: one of the steps' skills. Left out: the last step's."),
            "filler_unpoisoned": text("The skill used instead of the filler while the enemy isn't Poisoned: one of the steps' skills."),
            "wait": yes("Wait out cooldowns, using nothing meanwhile (then no filler)."),
            "traps_first": text("Traps set before the boss wakes, which cost the fight no time, the first named thrown first: \"Shrapnel Trap x4, Poison Trap x3\". Needs boss_life or fight_seconds."),
            "enemies_die": yes("The enemies die and a fresh pack follows, as in a map. Left out: they never die, as a boss."),
            "enemy_life": number("Each one's life when they die. Left out: a normal monster's."),
            "tough_enemy": number("When they die: the nearest one has this many times the others' life, as a rare among a pack."),
            "no_triggers": yes("Leave out the skills the steps set off by themselves."),
            "serpent_targets": whole("How many enemies the serpent of Viper's Bite reaches. Left out: all of the pack."),
            "serpent_needs_heavy_poison": yes("Viper's Bite lures its serpent only on a heavily Poisoned enemy. Left out: on any Poisoned one."),
        })
    }
}

/// What a step looks like in words.
const STEPS: &str = "The skills in the order they are used, over and over, each spelled as the build has it, with optional settings after plus signs: x2 (twice in a row), ambush (always Ambushing), poisoned or not-poisoned (whatever the rotation did), distance=7 (metres to the enemy), targets=3 or targets=all (enemies of a pack reached), spread=all or spread=none (who gets the strongest poison), part2 (the skill's second part), triggered (takes no time), then=SETTING/HOW (what it leaves for later steps; SETTING such as \"enemy Maimed\", \"enemy Blinded\", \"enemy Parried\", \"enemy Intimidated\", \"enemy Armour Broken\"; HOW is next for until the next attack, or a number of seconds), no-effects. For example [\"Shroud\", \"Viper Strike+x3\", \"Viper's Bite\"]. What a skill always does (Shroud's Stealth, Viper's Bite turning poison Necrotic) is set by itself.";

/// The build's rotations, for Claude to look at: `build-part`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rotations {
    /// The one the Skill rotation tab shows and everything ranks by.
    pub in_use: Option<String>,
    pub rotations: Vec<RotationAsk>,
}

impl Rotations {
    pub fn of(kept: &Kept, key: &str) -> Self {
        let rotations: Vec<RotationAsk> =
            kept.with_steps(key).iter().map(RotationAsk::of).collect();
        Rotations {
            in_use: kept
                .builds
                .get(key)
                .filter(|r| !r.steps.is_empty())
                .map(Rotation::shown_name),
            rotations,
        }
    }

    fn named(&self, name: &str) -> Option<&RotationAsk> {
        self.rotations
            .iter()
            .find(|r| r.name.as_deref() == Some(name))
    }

    /// Whether a rotation called `name` can be put beside these, or in the
    /// place of the one called `replaces`; the one it replaces. An error is
    /// for Claude. The player's own is never taken for another: a name they
    /// have already is said, not numbered, so that what the box shows is
    /// what the tab will.
    pub fn place(
        &self,
        name: &str,
        replaces: Option<&str>,
    ) -> Result<Option<&RotationAsk>, String> {
        let old = match replaces {
            None => None,
            Some(old) => Some(self.named(old).ok_or_else(|| {
                let names: Vec<&str> = self
                    .rotations
                    .iter()
                    .filter_map(|r| r.name.as_deref())
                    .collect();
                if names.is_empty() {
                    "the build has no rotations to change: leave replaces out".to_owned()
                } else {
                    format!(
                        "the build has no rotation named {old:?}; it has: {}",
                        names.join(", ")
                    )
                }
            })?),
        };
        if replaces != Some(name) && self.named(name).is_some() {
            return Err(format!(
                "the build has a rotation named {name:?} already: give this one another name, or set replaces to change that one"
            ));
        }
        Ok(old)
    }
}

/// A step for the player, its skill marked for its icon:
/// `[[Viper Strike]] x3 · Always Ambushing`.
pub fn step_words(r: &Rotation, step: &Step) -> String {
    let mut out = format!("[[{}]]", step.skill);
    if step.times > 1 {
        out += &format!(" x{}", step.times);
    }
    // Where the enemies stand, each step's area decides what it reaches, as
    // the Skill rotation tab has it.
    let pack = if r.layout.is_some_and(|l| l.spec().is_some()) {
        1
    } else {
        r.pack()
    };
    let more = step.summary(pack);
    if !more.is_empty() {
        out += &format!(" · {more}");
    }
    out
}

/// The rest of the rotation's settings for the player, a line each: only
/// those that aren't as a new rotation has them.
pub fn settings_words(r: &Rotation) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(e) = r.enemy {
        out.push(format!("Against: {}", e.label()));
    }
    match r.boss_fight() {
        Some(BossFight::Life(l)) => {
            out.push(format!("The boss has {} life", crate::pob::short_number(l)));
        }
        Some(BossFight::Seconds(s)) => {
            out.push(format!("Your bosses die in about {s} seconds now"));
        }
        None => {}
    }
    if r.pack() > 1 {
        out.push(match r.layout {
            Some(l) if !matches!(l.preset, Preset::Stacked { .. }) => {
                format!("Enemies: {} ({} of them)", l.label(), r.pack())
            }
            _ => format!("Enemies: {} on one spot", r.pack()),
        });
    }
    if r.kills {
        let life = r
            .life_given()
            .map_or("a normal monster's life".into(), |l| format!("{l} life"));
        out.push(match r.tough_given() {
            Some(t) => format!("They die, with {life} each, and the nearest has {t} times that"),
            None => format!("They die, with {life} each"),
        });
    }
    if let Some(o) = r.opener_given() {
        let traps: Vec<String> = o
            .traps
            .iter()
            .map(|t| format!("[[{}]] x{}", t.skill, t.count))
            .collect();
        out.push(format!("Set before the boss wakes: {}", traps.join(", ")));
    }
    if r.wait {
        out.push("Cooldowns are waited out".into());
    } else {
        if let Some(f) = &r.filler {
            out.push(format!("While a cooldown runs: [[{f}]]"));
        }
        if let Some(f) = &r.filler_unpoisoned {
            out.push(format!(
                "While a cooldown runs and the enemy isn't Poisoned: [[{f}]]"
            ));
        }
    }
    if r.no_triggers {
        out.push("Without the skills the steps set off by themselves".into());
    }
    if r.serpent_targets > 0 {
        out.push(format!(
            "The serpent of [[Viper's Bite]] reaches {}",
            r.serpent_targets
        ));
    }
    if r.serpent_threshold {
        out.push("[[Viper's Bite]] lures its serpent only on a heavily Poisoned enemy".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool's schema and the type that reads it, name for name.
    #[test]
    fn every_setting_offered_is_read_and_passed_on() {
        let input = json!({
            "name": "Boss", "steps": ["Viper Strike"], "enemy": "pinnacle", "fight_seconds": 12,
            "boss_life": 20000000,
            "layout": "adds", "pack": 5, "filler": "Viper Strike", "filler_unpoisoned": "Viper Strike",
            "wait": true, "traps_first": "Poison Trap", "enemies_die": true, "enemy_life": 5000,
            "tough_enemy": 8, "no_triggers": true, "serpent_targets": 2, "serpent_needs_heavy_poison": true,
        });
        let schema = RotationAsk::schema("");
        let names = |v: &Value| {
            let mut n: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            n.sort();
            n
        };
        assert_eq!(names(&schema), names(&input));
        let ask: RotationAsk = serde_json::from_value(input.clone()).unwrap();
        // Each has an option of the command's; the life goes into `--kills`.
        assert_eq!(ask.args().len(), names(&input).len() - 1);
        assert_eq!(names(&serde_json::to_value(&ask).unwrap()), names(&input));
    }

    #[test]
    fn a_name_is_never_taken_for_another() {
        let named = |n: &str| RotationAsk {
            name: Some(n.into()),
            ..RotationAsk::default()
        };
        let has = Rotations {
            in_use: Some("Bossing".into()),
            rotations: vec![named("Bossing"), named("Maps")],
        };
        assert_eq!(has.place("New", None), Ok(None));
        assert_eq!(
            has.place("Bossing", Some("Bossing")),
            Ok(Some(&named("Bossing")))
        );
        assert_eq!(
            has.place("Bosses", Some("Bossing")),
            Ok(Some(&named("Bossing")))
        );
        assert!(has.place("Maps", None).unwrap_err().contains("already"));
        assert!(
            has.place("Maps", Some("Bossing"))
                .unwrap_err()
                .contains("already")
        );
        assert!(
            has.place("X", Some("Gone"))
                .unwrap_err()
                .contains("it has: Bossing, Maps")
        );
    }

    #[test]
    fn the_player_reads_every_setting() {
        let r = Rotation {
            steps: vec![
                Step::parse("Shroud").unwrap(),
                Step::parse("Viper Strike+x3+targets=2").unwrap(),
            ],
            pack: 5,
            enemy: Some(Enemy::Rare),
            kills: true,
            tough: Some(8.0),
            filler: Some("Viper Strike".into()),
            ..Rotation::default()
        };
        assert_eq!(
            step_words(&r, &r.steps[1]),
            "[[Viper Strike]] x3 · Reaches 2 enemies"
        );
        assert_eq!(
            settings_words(&r),
            [
                "Against: Rare monster",
                "Enemies: 5 on one spot",
                "They die, with a normal monster's life each, and the nearest has 8 times that",
                "While a cooldown runs: [[Viper Strike]]",
            ]
        );
        assert!(settings_words(&Rotation::default()).is_empty());
        let mut boss = Rotation {
            fight: Some(12.0),
            ..Rotation::default()
        };
        assert_eq!(
            settings_words(&boss),
            ["Your bosses die in about 12 seconds now"]
        );
        // Its life said once it's known, and that alone given back.
        boss.boss_life = Some(21.4e6);
        assert_eq!(settings_words(&boss), ["The boss has 21.4M life"]);
        let ask = RotationAsk::of(&boss);
        assert_eq!((ask.boss_life, ask.fight_seconds), (Some(21.4e6), None));
    }
}
