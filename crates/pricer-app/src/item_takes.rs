//! `poe2-pricer item-takes`: "can this item take that?", for the chat with
//! Claude (`ask`) and for agents. The answer is `pricer_core::craft::takes`,
//! which asks the rules the crafting simulator and the optimizer go by; this
//! finds the item (a text, or what the character wears in a slot) and, only
//! when a craft is asked about, the simulator's data.

use std::path::PathBuf;

use anyhow::{Context, Result};
use pricer_core::Config;
use pricer_core::craft::takes;
use pricer_core::item::ParsedItem;
use pricer_core::pob;

pub struct Request {
    pub config: Config,
    pub cache_dir: PathBuf,
    /// A file with an item's text (`-`: standard input).
    pub item: Option<PathBuf>,
    /// Or the slot it is worn in, in the build `file`.
    pub slot: Option<String>,
    pub file: Option<PathBuf>,
    pub uses: Vec<String>,
}

pub fn run(req: Request) -> Result<()> {
    let (item, runes) = match &req.slot {
        Some(slot) => worn(&req, slot)?,
        None => {
            let path = req.item.as_deref().context("give --item or --slot")?;
            let text = if path.as_os_str() == "-" {
                std::io::read_to_string(std::io::stdin()).context("reading standard input")?
            } else {
                std::fs::read_to_string(path)
                    .with_context(|| format!("reading {}", path.display()))?
            };
            let item = takes::read(&text).map_err(anyhow::Error::msg)?;
            (item, takes::runes_named(&text))
        }
    };
    let kit = if takes::needs_kit(&item, &req.uses) {
        let pob = crate::pob_calc::resolve(&req.cache_dir).ok();
        tokio::runtime::Runtime::new()?.block_on(crate::craft_data::kit(
            req.config.game_dir.clone(),
            req.config.contact_email.clone(),
            req.cache_dir.clone(),
            pob,
        ))
    } else {
        Err("Not asked for".to_owned())
    };
    let kit = kit.as_ref().map(|k| &k.kit).map_err(String::as_str);
    let answer = takes::answer(&item, runes, &req.uses, kit);
    println!("{}", serde_json::to_string_pretty(&answer)?);
    Ok(())
}

/// What's worn in `slot`, with its runes by name. The build as the app's
/// windows show it: with its plan, if it has one.
fn worn(req: &Request, slot: &str) -> Result<(ParsedItem, Option<Vec<Option<String>>>)> {
    let path = crate::trader::build_path(req.file.as_deref())?;
    let path = std::path::absolute(&path).unwrap_or(path);
    let xml = match crate::pob_calc::plan_text(&req.cache_dir.join("pob-calc"), &path) {
        Some(plan) => plan,
        None => {
            std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?
        }
    };
    let build = pob::read(&xml)?;
    let worn = build.worn_in_every_set();
    let found = worn
        .iter()
        .find(|(s, _)| s.eq_ignore_ascii_case(slot.trim()));
    let Some((_, item)) = found else {
        let slots: Vec<&str> = worn.iter().map(|(s, _)| *s).collect();
        anyhow::bail!(
            "nothing is worn in a slot called {slot:?}; there is something in: {}",
            slots.join(", ")
        );
    };
    let runes = (!item.runes.is_empty()).then(|| item.runes.clone());
    Ok((item.parsed(), runes))
}
