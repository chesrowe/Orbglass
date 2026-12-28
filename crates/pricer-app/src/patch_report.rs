//! The patch day report's work: the character scored by the Path of Building
//! from before an update and by the one after it, what differs, and which
//! gem or passive it came from (`pricer_core::patch_report` says how that is
//! told). The versions are `crate::pob_copy`'s, which keeps the older copy
//! until the report is made or not wanted.
//!
//! It takes a minute or more (a skill rotation is ten seconds and more, and
//! each changed gem is one more in each version) and 1 GB beside the game,
//! so it is only made when the player says so (Ches, 2026-12-26: "ask
//! whether to rerun the numbers rather than doing it unasked"), at a low
//! priority, and with one PoB at a time.

// The overlay uses all of it, the command line some.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, bail};
use pricer_core::Config;
use pricer_core::build_compare::{RotationRow, Stat, rows};
use pricer_core::gems::GemPlace;
use pricer_core::patch_report::{Changed, Kind, Piece, Report, Reports, changed, effect};
use pricer_core::pob::{CalcBuild, SkillAt};
use pricer_core::rotation::{Rotation, Step};

use crate::build_history::{MAIN_SKILL, NEEDS_MB, choose};
use crate::pob_calc::{Calc, files};
use crate::pob_copy::Versions;

/// Changed gems and passives measured one by one, at most. Each costs seconds
/// in each version; past this many (a patch that rewrote the game) the report
/// lists them without a share, and says what is left over in one number.
const MEASURED: usize = 12;

/// Supports whose words the patch left alone, measured besides when the
/// damage moved by [`MOVED`] and more: PoB puts its own mistakes right too
/// (0.28.0 stopped counting Swift Affliction's shorter poisons twice), and
/// only the damage without the support shows which one that was. Not more:
/// each is some 10 seconds of a long rotation in each version.
const SAME_WORDS: usize = 12;

/// Percent. Under it the supports are left alone: Ches's -0.7% from 0.27.0
/// to 0.28.0 took ten minutes to come out as eight supports with 0.05% to
/// 0.2% each, which told nobody anything.
const MOVED: f64 = 3.0;

/// Percent a support with the same words must have moved the damage by to be
/// named: under it, it is the others' change seen through it.
const SAME_WORDS_TOLD: f64 = 1.0;

/// What the report is of.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub cache_dir: PathBuf,
    pub build: PathBuf,
    /// The skill PoB's numbers are for (`pob_skill`).
    pub skill: String,
    /// What the damage is of, as the build history's (`Ask::damage_of`
    /// there): the two show the same number.
    pub damage_of: Option<String>,
    pub versions: Versions,
}

pub fn store(cache_dir: &Path) -> PathBuf {
    cache_dir.join("patch-reports.json")
}

/// The reports kept (none: none yet, or the file is damaged; they can be
/// made no more, but losing them costs nothing the player has now).
pub fn load(cache_dir: &Path) -> Reports {
    std::fs::read(store(cache_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn keep(cache_dir: &Path, report: Report) -> Result<()> {
    let mut all = load(cache_dir);
    all.add(report);
    files::write_replacing(&store(cache_dir), &serde_json::to_string_pretty(&all)?)
}

/// One version's numbers.
struct Side {
    stats: Vec<Stat>,
    rotations: Vec<Result<f64, String>>,
    /// The main skill's own damage.
    main_dps: Option<f64>,
    skill: Option<String>,
    pieces: Vec<Piece>,
}

/// One version of PoB with the build loaded.
struct Loaded {
    calc: Calc,
    build: CalcBuild,
    main: Option<SkillAt>,
}

/// The work, and whom to tell how far it is.
struct Work<'a> {
    ask: &'a Ask,
    /// The build's text: a copy, so that an import in the middle of it
    /// doesn't give the two sides two characters.
    xml: String,
    rotations: Vec<Rotation>,
    tell: &'a dyn Fn(String),
    stop: &'a AtomicBool,
}

/// What a measured piece is taken out of the build by.
enum Out {
    Gem(GemPlace),
    Passive(u32),
}

fn way_out(p: &Piece) -> Option<Out> {
    match p.kind {
        Kind::Support => Some(Out::Gem(GemPlace {
            group: p.group?,
            target: p.place?,
            gem: String::new(),
        })),
        Kind::Passive => Some(Out::Passive(p.id?)),
        // A skill taken out leaves no damage to compare; an item is taken
        // off with everything on it, which the patch didn't touch.
        Kind::Skill | Kind::Item => None,
    }
}

fn played(r: Result<pricer_core::rotation::RotationWorked>) -> Result<f64, String> {
    match r {
        Ok(w) => match (w.result, w.problem) {
            (Some(r), _) => Ok(r.pack_dps),
            (None, p) => Err(p.unwrap_or_else(|| "no result".to_owned())),
        },
        Err(e) => Err(format!("{e:#}")),
    }
}

impl Work<'_> {
    fn say(&self, what: String) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        (self.tell)(what);
        Ok(())
    }

    fn start(&self, (version, dir): &(String, PathBuf)) -> Result<Loaded> {
        self.say(format!("Starting version {version}"))?;
        let ask = self.ask;
        let mut calc = Calc::start_with(dir, &ask.cache_dir.join("pob-calc"), true)
            .with_context(|| format!("build calculations {version}"))?;
        calc.scratch();
        calc.copy_of(&ask.build);
        let folder = tempfile::Builder::new()
            .prefix("poe2-pricer-patch-")
            .tempdir()
            .context("making a scratch folder")?;
        let copy = folder.path().join("build.xml");
        std::fs::write(&copy, &self.xml).with_context(|| format!("writing {}", copy.display()))?;
        let build = calc.reload(&copy)?.clone();
        let main = build.skill_named(&ask.skill);
        Ok(Loaded { calc, build, main })
    }

    fn side(&self, l: &mut Loaded, version: &str) -> Result<Side> {
        let stats = l.calc.stat_values(l.main)?;
        let (main_build, _) = l.calc.output(&[], false, l.main)?;
        let mut rotations = Vec::new();
        for r in &self.rotations {
            self.say(format!("{} in version {version}", r.shown_name()))?;
            rotations.push(played(l.calc.work_rotation(&l.build, r, l.main)));
        }
        let skill = l
            .main
            .map(|_| self.ask.skill.clone())
            .or_else(|| l.build.main_name().map(str::to_owned));
        Ok(Side {
            stats,
            rotations,
            main_dps: main_build.dps,
            skill,
            pieces: l.calc.pieces()?,
        })
    }

    /// The damage with each piece and without it.
    fn worths(
        &self,
        l: &mut Loaded,
        version: &str,
        by: &Rotation,
        changed: &[Changed],
        wanted: &[usize],
    ) -> Result<Vec<Option<[f64; 2]>>> {
        let mut out = Vec::new();
        for &i in wanted {
            let piece = &changed[i].piece;
            self.say(format!("What {} does in version {version}", piece.name))?;
            out.push(match way_out(piece) {
                Some(Out::Gem(place)) => l.calc.support_worth(&place, l.main, by).ok(),
                // Its own scale: a passive's numbers are the rotation's DPS
                // and not a pack's, on both of its sides.
                Some(Out::Passive(id)) => l
                    .calc
                    .node_rotation(id, l.main, by)
                    .filter(|c| c.taking_back)
                    .and_then(|c| Some([c.base, c.after?])),
                None => None,
            });
        }
        Ok(out)
    }

    fn run(&mut self) -> Result<Report> {
        let ask = self.ask;
        let Versions { from, to } = &ask.versions;
        let mut old = self.start(from)?;
        // Both versions fight the boss the older one's numbers give, where
        // it's only known by how long it takes.
        for r in &mut self.rotations {
            if let Ok(fought) = old.calc.with_its_boss(&old.build, r, old.main) {
                *r = fought;
            }
        }
        let before = self.side(&mut old, &from.0)?;
        // One at a time: each holds 1 GB beside the game.
        drop(old);
        let mut new = self.start(to)?;
        let after = self.side(&mut new, &to.0)?;

        let picked = match self.ask.damage_of.as_deref() {
            Some(MAIN_SKILL) => None,
            Some(name) => self
                .rotations
                .iter()
                .position(|r| r.shown_name() == name)
                .or_else(|| self.boss()),
            None => self.boss(),
        };
        let ok = |r: &Result<f64, String>| r.as_ref().ok().copied();
        let (damage, problem) = match picked {
            Some(i) => {
                let (b, a) = (&before.rotations[i], &after.rotations[i]);
                let why = b.as_ref().err().or(a.as_ref().err()).cloned();
                ([ok(b), ok(a)], why)
            }
            None => ([before.main_dps, after.main_dps], None),
        };
        let mut changed = changed(&before.pieces, &after.pieces);
        // Without a rotation the shares are told by the main skill used over
        // and over: the same thing, asked the one way the helper answers
        // for both gems and passives.
        let by = match picked {
            Some(i) => Some(self.rotations[i].clone()),
            None => after.skill.as_deref().map(|s| Rotation {
                steps: vec![Step::new(s)],
                ..Rotation::default()
            }),
        };
        let mut wanted: Vec<usize> = changed
            .iter()
            .enumerate()
            .filter(|(_, c)| c.unknown_to.is_none() && way_out(&c.piece).is_some())
            .map(|(i, _)| i)
            .take(MEASURED)
            .collect();
        let told = changed.len();
        let moved = match damage {
            [Some(b), Some(a)] if b > 0.0 => (a / b - 1.0).abs() * 100.0 >= MOVED,
            _ => false,
        };
        if let Some(by) = by.as_ref().filter(|_| moved) {
            let used = |p: &Piece| by.steps.iter().any(|s| p.of.as_ref() == Some(&s.skill));
            let mut same: Vec<&Piece> = after
                .pieces
                .iter()
                .filter(|p| p.kind == Kind::Support && !changed.iter().any(|c| c.piece == **p))
                .collect();
            // Those of the skills used first: a herald's or an aura's can
            // matter too, but there may be too many for them all.
            same.sort_by_key(|p| !used(p));
            same.truncate(SAME_WORDS);
            wanted.extend(told..told + same.len());
            let same: Vec<Changed> = same.into_iter().map(Changed::same_words).collect();
            changed.extend(same);
        }
        if let Some(by) = by.filter(|_| !wanted.is_empty()) {
            let now = self.worths(&mut new, &to.0, &by, &changed, &wanted)?;
            drop(new);
            let mut old = self.start(from)?;
            let was = self.worths(&mut old, &from.0, &by, &changed, &wanted)?;
            for ((i, was), now) in wanted.into_iter().zip(was).zip(now) {
                changed[i].effect = was
                    .zip(now)
                    .and_then(|(b, a)| effect(b, a))
                    .filter(|e| i < told || e.abs() >= SAME_WORDS_TOLD);
            }
        }
        changed.retain(|c| !c.is_nothing());
        let toughness = |side: &Side| {
            side.stats
                .iter()
                .find(|s| s.key.starts_with("player|TotalEHP|"))
                .and_then(|s| s.value)
        };
        let (rows, unchanged) = rows(&before.stats, &after.stats);
        Ok(Report {
            from: from.0.clone(),
            to: to.0.clone(),
            at: crate::upgrade_watch::unix_now(),
            build: crate::rotation::build_key(&self.ask.build),
            level: pricer_core::build_history::facts(&self.xml).map_or(0, |f| f.level),
            damage_of: picked.map(|i| self.rotations[i].shown_name()),
            damage,
            problem,
            toughness: [toughness(&before), toughness(&after)],
            rotations: self
                .rotations
                .iter()
                .zip(before.rotations.into_iter().zip(after.rotations))
                .map(|(r, (before, after))| RotationRow {
                    name: r.shown_name(),
                    before,
                    after,
                })
                .collect(),
            rows,
            unchanged,
            skill: after.skill,
            changed,
        })
    }

    fn boss(&self) -> Option<usize> {
        let picked = choose(&self.rotations)?;
        self.rotations.iter().position(|r| r == picked)
    }
}

/// Makes the report. `tell` hears what it is at; `stop` ends it between two
/// steps, as an error.
pub fn make(ask: &Ask, tell: &dyn Fn(String), stop: &AtomicBool) -> Result<Report> {
    if crate::free_memory::left_mb().is_some_and(|mb| mb < NEEDS_MB) {
        bail!("the PC is short of memory right now: try again when there is room");
    }
    let xml = std::fs::read_to_string(&ask.build)
        .with_context(|| format!("reading {}", ask.build.display()))?;
    let kept = crate::rotation::read_kept(&crate::rotation::store(&ask.cache_dir));
    Work {
        ask,
        xml,
        rotations: kept.with_steps(&crate::rotation::build_key(&ask.build)),
        tell,
        stop,
    }
    .run()
}

/// How a report in the making stands.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// What it is at; none once it has ended.
    pub at: Option<String>,
    pub ended: Option<Result<Report, String>>,
}

/// A report being made on a thread of its own; dropping it stops it.
pub struct Making {
    pub ask: Ask,
    state: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Making {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn locked(state: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Making {
    /// `wake`: called when there is something new to show.
    pub fn start(ask: Ask, wake: impl Fn() + Send + 'static) -> Making {
        let state = Arc::new(Mutex::new(Progress {
            at: Some("Starting".to_owned()),
            ended: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let making = Making {
            ask: ask.clone(),
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
        };
        let theirs = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name("patch-report".into())
            .spawn(move || {
                let tell = |at: String| {
                    locked(&theirs).at = Some(at);
                    wake();
                };
                let made = make(&ask, &tell, &stop).map_err(|e| format!("{e:#}"));
                if let Err(e) = &made {
                    tracing::warn!(error = %e, "the patch day report");
                }
                *locked(&theirs) = Progress {
                    at: None,
                    ended: Some(made),
                };
                wake();
            });
        if let Err(e) = spawned {
            *locked(&state) = Progress {
                at: None,
                ended: Some(Err(e.to_string())),
            };
        }
        making
    }

    pub fn progress(&self) -> Progress {
        locked(&self.state).clone()
    }
}

pub struct Request {
    pub config: Config,
    pub cache_dir: PathBuf,
    pub file: Option<PathBuf>,
    /// The PoB folders to compare (none: the update waiting for a report).
    pub from: Option<PathBuf>,
    pub to: Option<PathBuf>,
    pub rotation: Option<String>,
}

/// `poe2-pricer patch-report`: for agents, as JSON. Nothing is kept, and the
/// player is still asked.
pub fn run(req: Request) -> Result<()> {
    let waiting = crate::pob_copy::to_compare(&req.cache_dir);
    let named = |dir: Option<PathBuf>| dir.map(|d| crate::pob_copy::named_copy(&d)).transpose();
    let nothing = "no update waits for a report: name the folders with --from and --to";
    let from = match named(req.from)? {
        Some(v) => v,
        None => waiting.as_ref().context(nothing)?.from.clone(),
    };
    let to = match named(req.to)? {
        Some(v) => v,
        None => crate::pob_copy::named_copy(&crate::pob_calc::resolve(&req.cache_dir)?)?,
    };
    let ask = Ask {
        build: crate::trader::build_path(req.file.as_deref())?,
        cache_dir: req.cache_dir,
        skill: req.config.pob_skill,
        damage_of: req
            .rotation
            .or(Some(req.config.build_history_damage).filter(|d| !d.is_empty())),
        versions: Versions { from, to },
    };
    let report = make(&ask, &|at| eprintln!("{at}"), &AtomicBool::new(false))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PoB at `dir` (a clone) as if it were of before a patch, in
    /// `to`: every file linked to the clone's, but Rapid Attacks I with
    /// `speed`% more of its own, and version 0.1.0.
    fn before_the_patch(dir: &Path, to: &Path, speed: &str) {
        fn link(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap() {
                let e = e.unwrap();
                let there = to.join(e.file_name());
                if e.path().is_dir() {
                    link(&e.path(), &there);
                } else if std::fs::hard_link(e.path(), &there).is_err() {
                    std::fs::copy(e.path(), &there).unwrap();
                }
            }
        }
        for part in ["src", "runtime/lua"] {
            link(&dir.join(part), &to.join(part));
        }
        let gems = to.join("src/Data/Skills/sup_dex.lua");
        let text = std::fs::read_to_string(&gems).unwrap();
        let gem = text.find("label = \"Rapid Attacks I\",").unwrap();
        let stat = "{ \"attack_speed_+%\", 15 }";
        let at = gem + text[gem..].find(stat).expect("Rapid Attacks I's speed");
        let was = format!("{{ \"attack_speed_+%\", {speed} }}");
        // Taken away first: writing into it would write the clone's.
        std::fs::remove_file(&gems).unwrap();
        std::fs::write(
            &gems,
            format!("{}{was}{}", &text[..at], &text[at + stat.len()..]),
        )
        .unwrap();
        std::fs::write(
            to.join("manifest.xml"),
            "<PoBVersion><Version number=\"0.1.0\"/>\
             <File name=\"Launch.lua\" part=\"program\" sha1=\"0\"/></PoBVersion>",
        )
        .unwrap();
    }

    /// The whole of it on a real PoB against the same with one support as a
    /// patch found it: that support is named, with its words of before and
    /// after, and nothing is left over for "everything else".
    #[test]
    #[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
    fn a_copy_of_pobs_source_names_the_support_a_patch_changed() {
        let pob = PathBuf::from(std::env::var_os("POE2_PRICER_POB_DIR").expect("a PoB"));
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        before_the_patch(&pob, &before, "30");
        let active = "variantId=\"FragmentationRounds\" level=\"20\" quality=\"0\" enabled=\"true\" \
                      enableGlobal1=\"true\" enableGlobal2=\"false\" count=\"1\"/>";
        let xml = include_str!("../../../fixtures/pob/build.xml");
        assert!(xml.contains(active));
        let build = temp.path().join("Hero.xml");
        std::fs::write(
            &build,
            xml.replace(
                active,
                &format!(
                    "{active}<Gem nameSpec=\"Rapid Attacks I\" skillId=\"SupportRapidAttacksPlayer\" \
                     gemId=\"Metadata/Items/Gems/SkillGemRapidAttacksSupport\" \
                     variantId=\"RapidAttacksSupport\" level=\"1\" quality=\"0\" enabled=\"true\" \
                     enableGlobal1=\"true\" enableGlobal2=\"false\" count=\"1\"/>"
                ),
            ),
        )
        .unwrap();
        let ask = Ask {
            cache_dir: temp.path().join("cache"),
            build,
            skill: String::new(),
            damage_of: None,
            versions: Versions {
                from: crate::pob_copy::named_copy(&before).unwrap(),
                to: crate::pob_copy::named_copy(&pob).unwrap(),
            },
        };
        let said = Mutex::new(Vec::new());
        let r = make(
            &ask,
            &|at| said.lock().unwrap().push(at),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(r.from, "0.1.0");
        assert!(r.damage_change().unwrap() < -5.0, "{r:?}");
        let causes = r.causes();
        assert_eq!(causes.len(), 1, "{causes:?}");
        assert_eq!(causes[0].piece.name, "Rapid Attacks I");
        assert_eq!(causes[0].piece.of.as_deref(), Some("Fragmentation Rounds"));
        assert!(causes[0].gone[0].contains("30%"), "{causes:?}");
        assert!(causes[0].new[0].contains("15%"), "{causes:?}");
        assert!(r.rest().is_none(), "{:?}", r.rest());
        assert_eq!(r.toughness_change(), Some(0.0));
        // Kept, and read back as it was.
        keep(&ask.cache_dir, r.clone()).unwrap();
        assert_eq!(load(&ask.cache_dir).reports, [r]);

        // The same version on both sides says that nothing changed.
        let same = Ask {
            versions: Versions {
                from: ask.versions.to.clone(),
                to: ask.versions.to.clone(),
            },
            ..ask
        };
        let r = make(&same, &|_| {}, &AtomicBool::new(false)).unwrap();
        assert!(r.nothing(), "{r:?}");
    }

    #[test]
    fn a_stopped_report_makes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let build = temp.path().join("Hero.xml");
        std::fs::write(&build, include_str!("../../../fixtures/pob/build.xml")).unwrap();
        let v = ("1".to_owned(), temp.path().to_owned());
        let ask = Ask {
            cache_dir: temp.path().to_owned(),
            build,
            skill: String::new(),
            damage_of: None,
            versions: Versions {
                from: v.clone(),
                to: v,
            },
        };
        let e = make(&ask, &|_| panic!("it went on"), &AtomicBool::new(true)).unwrap_err();
        assert_eq!(e.to_string(), "stopped");
    }
}
