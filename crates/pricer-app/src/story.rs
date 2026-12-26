//! The season story's files, shared by the overlay's tab (`gui/story.rs`)
//! and `poe2-pricer story` (for agents). `pricer_core::story` tells it; it
//! has no file of its own, since all of it is kept by what it is told from:
//! the Road to 100 (hours and levels, `road.json`), the map tracker, the
//! death journal, the boss timer, My shop and the build history.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use pricer_core::build_history::{changes, facts};
use pricer_core::shop::{self, Shops};
use pricer_core::story::{self, Lived, Sources, Upgrade};

/// The biggest upgrade in the build history of the character `name`. Reads
/// its list and at most two builds: quick, but files, so not for a frame.
pub fn upgrade(cache_dir: &Path, name: &str) -> Option<Upgrade> {
    let folders = std::fs::read_dir(cache_dir.join("build-history")).ok()?;
    // The folders are named by Path of Building's hash of a character, and
    // the list in each says who it is. More than one: a name used again,
    // and the one imported last is the one meant.
    let (character, history) = folders
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .map(|c| (c.clone(), crate::build_history::load(cache_dir, &c)))
        .filter(|(_, h)| h.name == name)
        .max_by_key(|(_, h)| h.entries.last().map(|e| e.at))?;
    let step = story::biggest_step(&history)?;
    let build = |at| {
        let text = crate::build_history::text(cache_dir, &character, at)?;
        anyhow::Ok(facts(&text)?)
    };
    let what = match (build(step.from), build(step.to)) {
        (Ok(a), Ok(b)) => story::upgrade_words(&changes(&a, &b)),
        (Err(e), _) | (_, Err(e)) => {
            tracing::warn!(error = format!("{e:#}"), "a kept build can't be read");
            // What the list said of it is still there.
            let entry = history.entries.iter().find(|e| e.at == step.to)?;
            entry.changed.clone()
        }
    };
    Some(Upgrade {
        at: crate::build_history::local(step.to),
        what,
        damage: step.damage,
        toughness: step.toughness,
    })
}

/// `poe2-pricer story`: the story as JSON. Writes nothing.
pub fn run(
    game_dir: &str,
    cache_dir: &Path,
    log: Option<PathBuf>,
    character: Option<&str>,
) -> Result<()> {
    let log = log
        .or_else(|| crate::campaign::find_log(game_dir))
        .context("no Path of Exile 2 log found: set game_dir in the config, or give --file")?;
    // The log as a whole: the overlay may not have run since the update that
    // began to keep the hours.
    let mut whole = crate::road::from_log(&log, cache_dir)?;
    whole.told(&crate::road::load_told(cache_dir));
    let mut maps = crate::maps::load(cache_dir).unwrap_or_default();
    for run in whole.road.take_runs() {
        maps.put(run);
    }
    let mut deaths = crate::deaths::load(cache_dir).unwrap_or_default();
    for death in whole.road.take_deaths() {
        deaths.add(death);
    }
    let shops = std::fs::read_to_string(cache_dir.join(shop::FILE))
        .ok()
        .and_then(|text| Shops::from_json(&text).ok())
        .unwrap_or_default();
    let lived = whole.road.lived();
    let who: &Lived = match character {
        Some(name) => lived
            .iter()
            .find(|l| l.name == name)
            .with_context(|| format!("the game's log has nothing of {name}"))?,
        None => lived.first().context("the log names no character yet")?,
    };
    let story = story::tell(Sources {
        who,
        maps: &maps,
        deaths: &deaths,
        bosses: &crate::boss_times::load(cache_dir),
        shops: &shops,
        upgrade: upgrade(cache_dir, &who.name),
        local: &crate::build_history::local,
    });
    println!("{}", serde_json::to_string_pretty(&story)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILD: &str = include_str!("../../../fixtures/pob/build.xml");

    #[test]
    fn the_biggest_upgrade_is_found_and_named() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(upgrade(dir.path(), "Hero"), None);
        let named = |xml: &str| {
            let with = xml.replace("<Import ", "<Import lastCharacterHash=\"ab12\" ");
            assert_ne!(with, xml);
            with
        };
        let before = named(BUILD);
        // One ring for another.
        let after = before.replace(
            "name=\"Ring 1\" itemId=\"22\"",
            "name=\"Ring 1\" itemId=\"30\"",
        );
        for (xml, at) in [(&before, 1000), (&after, 2000)] {
            assert!(crate::build_history::record(dir.path(), "Hero", xml, at).unwrap());
        }
        assert_eq!(upgrade(dir.path(), "Hero"), None, "no numbers yet");

        // The numbers, as the History tab would have worked them out.
        let list = dir.path().join("build-history/ab12/history.json");
        let mut history = crate::build_history::load(dir.path(), "ab12");
        for (entry, damage) in history.entries.iter_mut().zip([100.0, 138.0]) {
            entry.measures.insert(
                "Bossing".into(),
                pricer_core::build_history::Measure {
                    damage: Some(damage),
                    toughness: Some(50.0),
                    ..Default::default()
                },
            );
        }
        std::fs::write(&list, serde_json::to_string(&history).unwrap()).unwrap();
        let found = upgrade(dir.path(), "Hero").unwrap();
        assert_eq!(found.what, "Frostbound Band");
        assert!((found.damage - 0.38).abs() < 1e-9, "{found:?}");
        assert_eq!(found.toughness, 0.0);
        assert_eq!(upgrade(dir.path(), "Other"), None);
    }
}
