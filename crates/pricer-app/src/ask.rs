//! The hands of the chat with Claude: runs the app's own commands as its
//! tools, and `poe2-pricer ask`, the same chat for agents.
//!
//! A tool is this very program started again with a command, not a call
//! into the overlay. The commands were made for agents (JSON in and out, a
//! stated error, nothing left behind), they start in a moment, they share
//! the trade site's limits with the overlay through the cache folder, and
//! one that hangs is stopped without the overlay noticing.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use pricer_core::ask::cost::{Brain, dollars_text};
#[cfg_attr(not(windows), allow(unused_imports))]
use pricer_core::ask::goods::{Good, Goods};
use pricer_core::ask::memory::Memory;
use pricer_core::ask::report::redact;
use pricer_core::ask::rotation::{RotationAsk, Rotations, settings_words, step_words};
use pricer_core::ask::{Proposal, Run, Step, doing};
use pricer_core::ask::{bound, compact::compact};
use pricer_core::pob::Change;
use pricer_core::rotation::{Rotation, RotationWorked};
use pricer_net::claude::{API, Chat, Claude, Event, Hands, Key};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The variables a key could be in. Taken out of a tool's environment: no
/// command needs it, and one that crashed could print what it was given.
const KEY_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

/// Where Claude's API is: Anthropic's, or a test's stand-in.
pub fn url() -> String {
    std::env::var("POE2_PRICER_CLAUDE_URL").unwrap_or_else(|_| API.into())
}

/// Where bug reports go (empty: nowhere yet).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn relay() -> String {
    std::env::var("POE2_PRICER_REPORT_URL").unwrap_or_else(|_| pricer_net::report::RELAY.to_owned())
}

/// Where what the agent remembers of the player is kept: beside the cache
/// folder, as the key is, and never in the config, which people send around.
/// Readable, not sealed like the key: it is the player's own words, and
/// theirs to look into.
pub fn memory_file(cache_dir: &Path) -> PathBuf {
    let beside = cache_dir.parent().unwrap_or(cache_dir);
    beside.join("agent-memory.json")
}

/// What is remembered; nothing when there is no file, or none that reads.
pub fn load_memory(file: &Path) -> Memory {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Memory::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "what the agent remembers can't be read");
        // Saving over it would lose it for good.
        let _ = std::fs::rename(file, file.with_extension("json.bad"));
        Memory::default()
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn save_memory(file: &Path, memory: &Memory) -> Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::config_file::write_atomically(file, &serde_json::to_vec_pretty(memory)?)
}

/// What running the app's commands takes.
#[derive(Debug, Clone)]
pub struct Tools {
    pub config: PathBuf,
    pub cache_dir: PathBuf,
    /// The build in use (`None`: the command finds it, as the overlay
    /// would).
    pub build: Option<PathBuf>,
}

impl Tools {
    /// Runs one of the app's commands: its answer, cut down to size, or
    /// what went wrong. Dropping the future stops the command.
    pub async fn run(&self, run: &Run) -> Result<String, String> {
        self.raw(run).await.map(|out| for_claude(&out))
    }

    /// [`Tools::run`], and the items in the answer, for the chat's links:
    /// taken from the whole of it, as what Claude gets is cut short.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub async fn run_and_learn(&self, run: &Run) -> Result<(String, Vec<Good>), String> {
        let out = self.raw(run).await?;
        Ok((for_claude(&out), Goods::learn(&out)))
    }

    async fn raw(&self, run: &Run) -> Result<String, String> {
        let exe = crate::pob_calc::process::helper_exe().map_err(|e| format!("{e:#}"))?;
        let mut command = tokio::process::Command::new(exe);
        command
            .args(&run.args)
            .arg(glued("--config=", &self.config))
            .arg(glued("--cache-dir=", &self.cache_dir))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let (Some(flag), Some(build)) = (run.build, &self.build) {
            command.arg(glued(&format!("--{flag}="), build));
        }
        for var in KEY_VARS {
            command.env_remove(var);
        }
        #[cfg(windows)]
        command.creation_flags(crate::pob_calc::process::CREATE_NO_WINDOW);
        let mut child = command
            .spawn()
            .map_err(|e| format!("the app's command couldn't be started: {e}"))?;
        // Closing the overlay ends it, whatever it is in the middle of.
        #[cfg(windows)]
        if let Some(handle) = child.raw_handle()
            && let Err(e) = crate::pob_calc::process::bind_handle_to_us(handle)
        {
            tracing::warn!(error = %format!("{e:#}"), "a tool isn't tied to the app");
        }
        let mut stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        // All at once: a command that fills one pipe while the app waits on
        // another would wait for ever.
        let all = async {
            let write = async {
                if let (Some(pipe), Some(text)) = (&mut stdin, &run.stdin) {
                    // One that doesn't read it all says why itself.
                    let _ = pipe.write_all(text.as_bytes()).await;
                }
                drop(stdin.take());
            };
            let (_, a, b) = tokio::join!(
                write,
                stdout.read_to_end(&mut out),
                stderr.read_to_end(&mut err)
            );
            a.and(b)?;
            child.wait().await
        };
        let Ok(ended) = tokio::time::timeout(Duration::from_secs(run.seconds), all).await else {
            return Err(format!(
                "it took longer than {} seconds and was stopped",
                run.seconds
            ));
        };
        let ended = ended.map_err(|e| format!("the app's command broke off: {e}"))?;
        let out = String::from_utf8_lossy(&out).into_owned();
        if ended.success() {
            return Ok(out);
        }
        Err(why(&out, &String::from_utf8_lossy(&err)))
    }

    /// What changes would really do, from the app: their lines in words,
    /// and the numbers that move. `Err`: they can't be made.
    pub async fn preview(&self, changes: &[Change]) -> Result<Preview, String> {
        let (words, tried) = (Run::describe(changes), Run::try_out(changes));
        let (words, tried) = tokio::join!(self.raw(&words), self.raw(&tried));
        // The try first: its error says what's wrong with a change, the
        // other's only that a name is missing.
        let effects = effects(&tried?)?;
        let lines: Vec<String> = serde_json::from_str(&words?)
            .map_err(|e| format!("the changes couldn't be put in words: {e}"))?;
        Ok(Preview { lines, effects })
    }

    /// The rotation Claude proposes, worked out by the app, for the player
    /// to look at. `Err`: it can't be set up, and why, for Claude to put
    /// right; the player isn't asked.
    ///
    /// Everything shown is read back from the code the player would get,
    /// never from what Claude said.
    pub async fn preview_rotation(
        &self,
        rotation: &RotationAsk,
        replaces: Option<&str>,
    ) -> Result<RotationPreview, String> {
        let (code, kept) = (Run::rotation_code(rotation), Run::rotations());
        let (code, kept) = tokio::join!(self.raw(&code), self.raw(&kept));
        let code = code?.trim().to_owned();
        let kept: Rotations =
            serde_json::from_str(&kept?).map_err(|e| format!("the rotations kept: {e}"))?;
        let rotation = Rotation::from_code(&code).map_err(|e| e.to_string())?;
        // By the name it will have (a long one is cut in the code).
        let was = kept.place(&rotation.name, replaces)?.cloned();
        // One after the other: each is a Path of Building of its own, and
        // the player may be in the game.
        let now = worked(&self.raw(&Run::work_code(&code)).await?)?;
        let (dps, pack) = damage(&rotation, now)?;
        // The old one may no longer work (a gem taken out since): then only
        // the new one's damage is shown.
        let before = match replaces {
            Some(old) => self
                .raw(&Run::work_kept(old))
                .await
                .and_then(|out| worked(&out))
                .ok()
                .and_then(|w| w.result),
            None => None,
        };
        let mut effects = vec![format!("Damage: {} per second", whole(dps))];
        if let Some(pack) = pack {
            effects.push(format!("Damage to them all: {} per second", whole(pack)));
        }
        if let Some(b) = before {
            effects.push(format!("As it is now: {} per second", whole(b.dps)));
        }
        Ok(RotationPreview {
            steps: rotation
                .steps
                .iter()
                .map(|s| step_words(&rotation, s))
                .collect(),
            settings: settings_words(&rotation),
            // "Viper Strike x3": the plus signs are for the tools.
            was: was
                .map(|w| w.steps.iter().map(|s| s.replace('+', " ")).collect())
                .unwrap_or_default(),
            name: rotation.name,
            effects,
            code,
        })
    }
}

fn worked(answer: &str) -> Result<RotationWorked, String> {
    serde_json::from_str(answer).map_err(|e| format!("the rotation's numbers can't be read: {e}"))
}

/// The damage of a rotation worked out, to the main enemy and, against
/// several, to them all; or why the build can't use it.
fn damage(rotation: &Rotation, worked: RotationWorked) -> Result<(f64, Option<f64>), String> {
    let skills: Vec<&str> = worked
        .build
        .skills
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    // The traps set before a fight too: one the build lacks counts for
    // nothing there, without a word.
    let traps = rotation.opener.iter().flat_map(|o| &o.traps);
    let mut missing = rotation.missing_skills(&skills);
    missing.extend(
        traps
            .map(|t| t.skill.as_str())
            .filter(|t| !skills.contains(t)),
    );
    if !missing.is_empty() {
        return Err(format!(
            "The build doesn't have {}, so the player was not asked. Its skills, spelled as they must be: {}.",
            missing.join(", "),
            skills.join(", ")
        ));
    }
    match (worked.result, worked.problem) {
        (Some(r), _) => Ok((r.dps, (r.pack > 1).then_some(r.pack_dps))),
        (None, problem) => Err(problem.unwrap_or_else(|| "it couldn't be worked out".into())),
    }
}

/// What the player is shown before a rotation is set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RotationPreview {
    pub name: String,
    /// Each step in words, its skill in double brackets.
    pub steps: Vec<String>,
    /// The other settings, a line each.
    pub settings: Vec<String>,
    /// The steps of the one it replaces.
    pub was: Vec<String>,
    pub effects: Vec<String>,
    /// The rotation itself ([`Rotation::code`]).
    pub code: String,
}

/// A command's answer as Claude gets it: the runes that can never be taken
/// out marked (before the cut, which could part a rune from its item), cut
/// down to size, and names taken out.
fn for_claude(out: &str) -> String {
    redact(&compact(&bound::mark(out)), &[])
}

fn glued(flag: &str, path: &std::path::Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from(flag);
    arg.push(path);
    arg
}

/// Why a command failed: what it printed for it. From its "error:" on, as
/// the lines before are its log's; the last few, when it crashed.
fn why(out: &str, err: &str) -> String {
    let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines
        .iter()
        .rposition(|l| l.starts_with("error:"))
        .unwrap_or(lines.len().saturating_sub(6));
    let tail = lines[from..].join("\n");
    // Said for the command line; the player has no use for a command.
    let tail = tail.replace(
        crate::pob::CLI_NO_BUILD,
        " The player has to import their character first: any of the build windows (Check-up, Items...) has a button for it.",
    );
    // `compare` prints its answer whole and fails when a variant did.
    let out = compact(out);
    let said = match (out.is_empty(), tail.is_empty()) {
        (true, true) => "it failed without saying why".into(),
        (true, false) => tail,
        (false, true) => out,
        (false, false) => format!("{out}\n{tail}"),
    };
    redact(&said, &[])
}

/// What the player is shown before a change to the build is made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    /// Each change in words.
    pub lines: Vec<String>,
    /// "Damage: 14,200 to 15,900 (+12%)".
    pub effects: Vec<String>,
}

/// The numbers of `compare`'s answer that move.
fn effects(answer: &str) -> Result<Vec<String>, String> {
    let v: Value =
        serde_json::from_str(answer).map_err(|e| format!("the comparison can't be read: {e}"))?;
    let (base, after) = (&v["variants"][0], &v["variants"][1]);
    if let Some(e) = after["error"].as_str() {
        return Err(e.to_owned());
    }
    // Never put to the player: they would spend currency on a build that
    // can't be. Claude is told instead, and can put it right or say so.
    let broken: Vec<&str> = after["not_allowed"]
        .as_array()
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !broken.is_empty() {
        return Err(format!(
            "The game wouldn't allow the build after these changes, so the player was not asked: \
             {}. Propose changes that put this right too, or tell the player why it can't be done. \
             If they want it all the same, they can make it themselves in the My character window.",
            broken.join("; ")
        ));
    }
    let mut out = Vec::new();
    let mut add = |label: &str, a: &Value, b: &Value| {
        let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) else {
            return;
        };
        // Under a two-hundredth is a change nobody would feel.
        if (a - b).abs() <= a.abs() * 0.005 {
            return;
        }
        let percent = if a > 0.0 {
            format!(" ({:+.0}%)", (b / a - 1.0) * 100.0)
        } else {
            String::new()
        };
        out.push(format!("{label}: {} to {}{percent}", whole(a), whole(b)));
    };
    add(
        "Skill rotation's damage",
        &base["rotation"]["dps"],
        &after["rotation"]["dps"],
    );
    for (label, key) in [
        ("Damage", "dps"),
        ("Life", "Life"),
        ("Energy shield", "EnergyShield"),
        ("Effective HP", "TotalEHP"),
    ] {
        add(label, &base["values"][key], &after["values"][key]);
    }
    Ok(out)
}

/// 14200.4 -> "14,200".
fn whole(n: f64) -> String {
    let digits = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n <= -0.5 { format!("-{out}") } else { out }
}

pub struct Request {
    pub contact: String,
    pub tools: Tools,
    pub question: String,
    pub brain: Brain,
}

/// `ask`'s own hands: tools run, but there is no player to agree to
/// anything, so what Claude proposes is printed and turned down.
struct Cli(Tools);

impl Hands for Cli {
    async fn take(&mut self, step: Step) -> Result<String, String> {
        match step {
            Step::Run(run) => self.0.run(&run).await,
            Step::Ask(proposal) => {
                let told = match &proposal {
                    Proposal::Build { why, changes } => {
                        let preview = self.0.preview(changes).await?;
                        format!("{why}\n{:#?}", preview)
                    }
                    Proposal::Rotation {
                        why,
                        replaces,
                        rotation,
                    } => {
                        let preview = self
                            .0
                            .preview_rotation(rotation, replaces.as_deref())
                            .await?;
                        format!("{why}\nreplaces: {replaces:?}\n{preview:#?}")
                    }
                    Proposal::Remember(remember) => format!("{remember:?}"),
                    Proposal::Report(report) => {
                        format!(
                            "{}\n\n{}",
                            report.title(&[]),
                            report.body(pricer_net::VERSION, &[])
                        )
                    }
                };
                eprintln!("proposed, not done:\n{told}");
                Err("This was asked from the command line, where nobody can agree to it. Nothing was changed or sent.".into())
            }
        }
    }
}

pub fn run(req: Request) -> Result<()> {
    let key = std::env::var(KEY_VARS[0]).unwrap_or_default();
    let key = Key::new(&key).context("set ANTHROPIC_API_KEY to an Anthropic API key first")?;
    let claude = Claude::new(&key, &req.contact, &url())?
        .playing(crate::pob_copy::game_version(&req.tools.cache_dir))
        .knowing(load_memory(&memory_file(&req.tools.cache_dir)).words());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut chat = Chat::default();
    let mut answer = String::new();
    let mut sources = String::new();
    let done = runtime.block_on(claude.answer(
        &mut chat,
        Some(&req.question),
        req.brain,
        &mut Cli(req.tools),
        |event| match event {
            Event::Reply if !answer.is_empty() => answer.push_str("\n\n"),
            Event::Text(t) => answer.push_str(&t),
            Event::Tool(t) => eprintln!("{} ({t})", doing(&t)),
            Event::Source { title, url } => sources.push_str(&format!("\nSource: {title} {url}")),
            Event::ToolDone { tool, ok: false } => eprintln!("  {tool} failed"),
            _ => {}
        },
    ));
    println!("{answer}{sources}");
    eprintln!("cost: {}", dollars_text(chat.spent));
    done?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_are_the_numbers_that_move() {
        let answer = serde_json::json!({ "variants": [
            { "values": { "dps": 14200.4, "Life": 1200, "TotalEHP": 9000, "EnergyShield": 0 } },
            { "values": { "dps": 15904.4, "Life": 1201, "TotalEHP": 8100, "EnergyShield": 50 } },
        ]});
        assert_eq!(
            effects(&answer.to_string()).unwrap(),
            [
                "Damage: 14,200 to 15,904 (+12%)",
                "Energy shield: 0 to 50",
                "Effective HP: 9,000 to 8,100 (-10%)",
            ]
        );
        let bad = serde_json::json!({ "variants": [{}, { "error": "the tree has no passive 9" }] });
        assert_eq!(
            effects(&bad.to_string()),
            Err("the tree has no passive 9".into())
        );
    }

    /// Numbers or no numbers, the player isn't asked about it.
    #[test]
    fn a_change_the_game_doesnt_allow_goes_back_to_claude() {
        let answer = serde_json::json!({ "variants": [
            { "values": { "dps": 100 } },
            { "values": { "dps": 200 }, "not_allowed": ["You do not meet the Strength requirement"] },
        ]});
        let why = effects(&answer.to_string()).unwrap_err();
        assert!(
            why.contains("the player was not asked: You do not meet the Strength"),
            "{why}"
        );
    }

    /// A skill the build lacks, a step's or a trap's, goes back to Claude
    /// with the ones it has; the player isn't asked.
    #[test]
    fn a_rotation_the_build_cant_use_goes_back_to_claude() {
        let build = serde_json::json!({ "build": {
            "level": 90, "main": null,
            "skills": [{ "name": "Viper Strike", "group": 1, "active": 1 }],
        }, "result": null, "problem": null, "alone": [], "unknown_settings": [], "skill_parts": [] });
        let build = || worked(&build.to_string()).unwrap();
        let mut rotation = Rotation {
            steps: vec![pricer_core::rotation::Step::new("Cyclone")],
            ..Rotation::default()
        };
        let why = damage(&rotation, build()).unwrap_err();
        assert!(
            why.contains("doesn't have Cyclone") && why.contains("must be: Viper Strike"),
            "{why}"
        );
        rotation.steps[0].skill = "Viper Strike".into();
        rotation.opener = Some(pricer_core::rotation::Opener::parse("Poison Trap").unwrap());
        let why = damage(&rotation, build()).unwrap_err();
        assert!(why.contains("doesn't have Poison Trap"), "{why}");
    }

    #[test]
    fn what_is_remembered_is_there_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = memory_file(&dir.path().join("cache"));
        assert_eq!(load_memory(&file), Memory::default());
        let mut memory = Memory::default();
        let wish = pricer_core::ask::memory::Remember::new(Some("Likes shields".into()), None);
        memory.apply(&wish.unwrap()).unwrap();
        save_memory(&file, &memory).unwrap();
        assert_eq!(load_memory(&file), memory);
        // One that can't be read is put aside, not written over.
        std::fs::write(&file, "{ half").unwrap();
        assert_eq!(load_memory(&file), Memory::default());
        assert!(file.with_extension("json.bad").exists());
    }

    #[test]
    fn a_failure_is_told_without_the_command_line() {
        let err = format!(
            "WARN a log line\nerror: no build for your character yet{}\n",
            crate::pob::CLI_NO_BUILD
        );
        let said = why("", &err);
        assert!(
            said.contains("import their character") && !said.contains("--file"),
            "{said}"
        );
        assert_eq!(why("", ""), "it failed without saying why");
    }
}
