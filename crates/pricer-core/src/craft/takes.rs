//! "Can this item take that?": what an item holds, and whether a rune, an
//! orb, an essence, a bone, an omen or a reforging material can be used on it
//! now. For the chat with Claude, which had told Ches to replace a rune that
//! can never be taken out (2026-12-27): asked here, it gets the very answers
//! the crafting simulator, the optimizer and the Items window go by.
//!
//! No rule of the game is written in this file. Runes are asked of
//! [`CraftItem::socket_refuses`], currency of the simulator's [`Session`],
//! room for modifiers of [`crate::item_rules`]: this puts their answers side
//! by side. Where they can't tell (the game's files aren't there, a unique
//! that isn't corrupted), the answer is [`Can::NotKnown`] and says why. A
//! guess here would be worse than none: it would be taken for the app's word.

use serde::Serialize;

use super::abyss::Bone;
use super::forge::Material;
use super::kit::{Kit, Pool};
use super::omens::{OmenKind, Target};
use super::orbs::{Orb, OrbKind, Rarity, Sockets, Tier, range_lines};
use super::session::{self, Session};
use super::vaal::Corrupting;
use super::{CraftData, CurrencyDef, orbs::CraftItem};
use crate::item::{self, Affix, ModKind, ParsedItem};
use crate::item_rules::{Allowed, affixes_a_side};
use crate::socketables;

/// What an item holds, and what of the things asked about it can take.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Answer {
    pub item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub rarity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_level: Option<u32>,
    /// Why it can't be crafted on any more: "corrupted".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
    pub rune_sockets: RuneSockets,
    /// Only of what modifiers can be crafted on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<Modifiers>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<Use>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RuneSockets {
    pub has: u32,
    /// The most an Artificer's Orb brings it to; 0 for what takes none.
    pub most: u32,
    pub empty: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runes: Vec<InSocket>,
    /// Lines of runes the app doesn't know: one of the sockets counted
    /// empty holds it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown_runes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InSocket {
    pub name: String,
    /// It can never be taken out or replaced.
    pub permanent: bool,
}

/// Room for modifiers. Where the text doesn't say which are prefixes, only
/// the most it can hold is known.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Modifiers {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefixes: Option<usize>,
    pub most_prefixes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suffixes: Option<usize>,
    pub most_suffixes: usize,
    pub crafted: usize,
    pub most_crafted: usize,
    /// An item is desecrated once at most.
    pub desecrated: bool,
    pub fractured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Can {
    Yes,
    No,
    NotKnown,
}

/// One thing asked about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Use {
    pub name: String,
    pub can: Can,
    /// Why not, or why it can't be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What it does, in the game's words, where the game's files are read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
    /// The modifiers an essence may add (one of them).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub adds_one_of: Vec<String>,
    /// What the player should hear before they do it: what can't be undone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl Use {
    fn new(name: &str, can: Can, why: impl Into<Option<String>>) -> Use {
        Use {
            name: name.to_owned(),
            can,
            why: why.into(),
            does: None,
            adds_one_of: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// As the simulator says it: a reason not to, or none.
    fn told(name: &str, refused: Option<String>) -> Use {
        let can = if refused.is_some() { Can::No } else { Can::Yes };
        Use::new(name, can, refused)
    }

    fn unknown(name: &str, why: impl Into<String>) -> Use {
        Use::new(name, Can::NotKnown, why.into())
    }

    /// Warned of only where it can be done.
    fn warn(mut self, warning: Option<impl Into<String>>) -> Use {
        if self.can == Can::Yes {
            self.warnings.extend(warning.map(Into::into));
        }
        self
    }
}

/// An item's text as anything in the app writes one: the game's copy, or
/// Path of Building's (`Rarity: RARE`, in capitals).
pub fn read(text: &str) -> Result<ParsedItem, String> {
    let text = text.trim();
    let pobs = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("Rarity: "))
        .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_uppercase()));
    if pobs && let Some(item) = crate::pob::parse_item(text, None) {
        return Ok(item.parsed());
    }
    crate::parse(text).map_err(|e| e.to_string())
}

/// The runes named in an item Path of Building wrote, each in its socket.
/// From the lines alone two runes can look the same.
pub fn runes_named(text: &str) -> Option<Vec<Option<String>>> {
    let item = crate::pob::parse_item(text.trim(), None)?;
    (!item.runes.is_empty()).then_some(item.runes)
}

/// Whether the game's crafting data is needed to answer for `names`: not for
/// a rune, nor for an item nothing can be changed on. Reading it takes a
/// second or two, and Craft of Exile's part may have to be fetched.
pub fn needs_kit(item: &ParsedItem, names: &[String]) -> bool {
    let shut = finished(item).is_some_and(|state| state != CORRUPTED);
    !shut && names.iter().any(|n| rune(n).is_none())
}

/// What an item's text says that no item can be, a line each: Claude writes
/// one out when it proposes to wear it, and Path of Building takes any. Only
/// what is surely wrong: a text that can't be read is Path of Building's to
/// refuse, and an odd number of sockets can be a corrupted item's.
pub fn impossible(text: &str) -> Vec<String> {
    let Ok(item) = read(text) else {
        return Vec::new();
    };
    let runes = runes_named(text);
    let bare = bare(&item, runes);
    let mut out = Vec::new();
    if let Some(m) = modifiers(&item, &bare) {
        for (side, has, most) in [
            ("prefixes", m.prefixes, m.most_prefixes),
            ("suffixes", m.suffixes, m.most_suffixes),
        ] {
            // A Normal item's room is what it would have as a Rare.
            if let Some(has) = has.filter(|has| *has > most) {
                out.push(format!("it has {has} {side} and can hold {most}"));
            }
        }
        if m.crafted > m.most_crafted {
            out.push(format!(
                "it has {} crafted modifiers and can hold {}",
                m.crafted, m.most_crafted
            ));
        }
    }
    let filled: Vec<&str> = bare
        .sockets
        .filled
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    // (A unique can have a socket its kind never gets.)
    if bare.sockets.max == 0 && !filled.is_empty() && item.rarity != item::Rarity::Unique {
        out.push(format!(
            "it has {} in it and can have no rune sockets",
            filled.join(", ")
        ));
    } else if let Some(category) = bare.sockets.category.as_deref() {
        for name in &filled {
            if socketables::find(name).is_some_and(|s| !s.fits(category)) {
                out.push(format!("{name} does nothing in this item"));
            }
        }
    }
    if let Some(name) = socketables::over_limit(filled.iter().copied())
        && let Some(limit) = socketables::limit(name)
    {
        out.push(format!("{name} is in it too often: {}", limit.text()));
    }
    out
}

/// A name as typed: an apostrophe can be a curly one.
fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.trim().replace('’', "'").to_lowercase();
    plain(a) == plain(b)
}

fn rune(name: &str) -> Option<&'static str> {
    let all = socketables::all().iter();
    all.map(|s| s.name.as_str()).find(|n| same(n, name))
}

/// What `item` holds, and whether each of `names` can be used on it. `runes`:
/// what's in its sockets by name, where that is known ([`runes_named`]).
/// `kit`: the game's crafting data, or why it isn't there.
pub fn answer(
    item: &ParsedItem,
    runes: Option<Vec<Option<String>>>,
    names: &[String],
    kit: Result<&Kit, &str>,
) -> Answer {
    let bare = bare(item, runes);
    let crafts = Crafts::new(item, &bare, kit);
    Answer {
        item: item.name.clone(),
        base: item.base_type.clone(),
        rarity: item.rarity.as_str().to_owned(),
        item_level: item.item_level,
        finished: finished(item).map(str::to_owned),
        rune_sockets: sockets(&bare),
        modifiers: modifiers(item, &bare),
        uses: names
            .iter()
            .map(|n| match rune(n) {
                Some(name) => take_rune(&bare, item, name),
                None => crafts.take(n),
            })
            .collect(),
    }
}

/// The one state a few currencies are made for.
const CORRUPTED: &str = "corrupted";

fn finished(item: &ParsedItem) -> Option<&'static str> {
    let f = &item.flags;
    if !f.finished() {
        return None;
    }
    Some(if f.mirrored {
        "mirrored"
    } else if f.sanctified {
        "sanctified"
    } else if f.corrupted {
        CORRUPTED
    } else {
        "can't be modified"
    })
}

/// The item with its sockets and no modifiers: enough to ask about runes,
/// for any item (the simulator itself opens no uniques).
fn bare(item: &ParsedItem, runes: Option<Vec<Option<String>>>) -> CraftItem {
    let base = item.base_type.clone().unwrap_or_else(|| item.name.clone());
    let mut sockets: Sockets = super::item::sockets_of(item);
    // Path of Building names what is in every socket. None named, but lines
    // of runes on the item: it is the game's layout, which has only those,
    // and `sockets_of` has worked them out.
    let named = |runes: &Vec<Option<String>>| {
        runes.iter().any(Option::is_some) || !item.mods.iter().any(|m| m.kind == ModKind::Rune)
    };
    if let Some(runes) = runes.filter(named) {
        sockets.own = sockets.own.max(runes.len() as u32);
        sockets.filled = runes;
        sockets.other_lines.clear();
    }
    // Some copies have no "Item Class:" line.
    let kind = item
        .class
        .as_deref()
        .or_else(|| crate::items::index().category_of_base(&base))
        .unwrap_or_default();
    sockets.of_base(kind, &base);
    CraftItem {
        item_level: item.item_level.unwrap_or(1),
        rarity: match item.rarity {
            item::Rarity::Normal => Rarity::Normal,
            item::Rarity::Magic => Rarity::Magic,
            item::Rarity::Unique => Rarity::Unique,
            _ => Rarity::Rare,
        },
        mods: Vec::new(),
        corrupted: item.flags.corrupted,
        twice_corrupted: item.flags.twice_corrupted,
        unique: None,
        destroyed: false,
        enchants: Vec::new(),
        added_sockets: 0,
        sockets,
        unique_lines: Vec::new(),
        weapon: None,
        allowed: Allowed::of_implicits(item, &base),
        base,
    }
}

fn sockets(bare: &CraftItem) -> RuneSockets {
    let filled = bare.sockets.filled.iter().flatten();
    let runes: Vec<InSocket> = filled
        .map(|name| InSocket {
            name: name.clone(),
            permanent: socketables::is_bound(name),
        })
        .collect();
    RuneSockets {
        has: bare.socket_count(),
        most: bare.sockets.max,
        empty: bare.socket_count().saturating_sub(runes.len() as u32),
        runes,
        unknown_runes: bare.sockets.other_lines.clone(),
    }
}

/// The modifiers that take a prefix's or a suffix's place.
fn rolled(item: &ParsedItem) -> impl Iterator<Item = &item::ParsedMod> {
    item.mods.iter().filter(|m| {
        !m.unique
            && !m.from_corruption
            && !matches!(
                m.kind,
                ModKind::Implicit | ModKind::Rune | ModKind::Enchant | ModKind::Pseudo
            )
    })
}

/// Whether the text says of every modifier which side it is on. Path of
/// Building's doesn't, nor does the game's short copy.
fn sides_known(item: &ParsedItem) -> bool {
    rolled(item).all(|m| m.affix.is_some())
}

fn modifiers(item: &ParsedItem, bare: &CraftItem) -> Option<Modifiers> {
    let rare = match item.rarity {
        // What a Normal one would hold as a Rare.
        item::Rarity::Normal | item::Rarity::Rare => true,
        item::Rarity::Magic => false,
        _ => return None,
    };
    // Gear and jewels only: a waystone holds more, a charm fewer, and no rule
    // of the app says how many.
    let category = crate::category::of_base(&bare.base)?;
    let jewel = category.starts_with("jewel");
    if !(jewel
        || ["weapon", "armour", "accessory"]
            .iter()
            .any(|k| category.starts_with(k)))
    {
        return None;
    }
    let (most_prefixes, most_suffixes) = Allowed::of_item(item).room(affixes_a_side(rare, jewel));
    let count = |side: Affix| {
        sides_known(item).then(|| rolled(item).filter(|m| m.affix == Some(side)).count())
    };
    let has = |kind: ModKind| rolled(item).filter(|m| m.kind == kind).count();
    Some(Modifiers {
        prefixes: count(Affix::Prefix),
        most_prefixes,
        suffixes: count(Affix::Suffix),
        most_suffixes,
        crafted: has(ModKind::Crafted),
        most_crafted: bare.crafted_slots(),
        desecrated: has(ModKind::Desecrated) > 0,
        fractured: has(ModKind::Fractured) > 0,
    })
}

/// A rune, soul core or idol: into an empty socket if there is one, else in
/// place of one that can go.
fn take_rune(bare: &CraftItem, item: &ParsedItem, name: &'static str) -> Use {
    let sockets = bare.socket_count() as usize;
    if sockets == 0 {
        // The first socket's answer would only be that there is none.
        let why = if bare.sockets.max == 0 {
            "This item can't have rune sockets".to_owned()
        } else if let Some(state) = finished(item) {
            format!("It has no rune socket, and none can be added: it is {state}")
        } else {
            format!(
                "It has no rune socket yet; an Artificer's Orb adds one (it can have {})",
                bare.sockets.max
            )
        };
        return Use::new(name, Can::No, why);
    }
    let refused: Vec<Option<String>> = (0..sockets).map(|i| bare.socket_refuses(i, name)).collect();
    let open = |i: &usize| refused[*i].is_none();
    let empty = (0..sockets).find(|i| open(i) && bare.in_socket(*i).is_none());
    let warned = |u: Use| {
        u.warn(
            socketables::is_bound(name)
                .then(|| format!("Once in, {name} can never be taken out or replaced")),
        )
        .warn(socketables::limit(name).map(|l| {
            format!(
                "{}, over everything worn: check that no other item has one",
                l.text()
            )
        }))
    };
    if empty.is_some() {
        let unknown = &bare.sockets.other_lines;
        if !unknown.is_empty() {
            return Use::unknown(
                name,
                format!(
                    "A rune the app doesn't know (\"{}\") is in one of its sockets, so whether one \
                     is empty can't be told",
                    unknown.join("\", \"")
                ),
            );
        }
        return warned(Use::new(name, Can::Yes, None));
    }
    let mut goes: Vec<&str> = (0..sockets)
        .filter(open)
        .filter_map(|i| bare.in_socket(i))
        .collect();
    goes.dedup();
    if goes.is_empty() {
        // Each socket's own reason (one permanent, one past its limit).
        let mut why: Vec<String> = refused.into_iter().flatten().collect();
        why.dedup();
        return Use::new(name, Can::No, why.join(". "));
    }
    warned(Use::new(name, Can::Yes, None).warn(Some(format!(
        "No socket is empty: it takes the place of {}, which is destroyed",
        goes.join(" or ")
    ))))
}

/// What the simulator says of currency on the item.
struct Crafts<'a> {
    item: &'a ParsedItem,
    bare: &'a CraftItem,
    /// Why it can't say.
    open: Result<Open<'a>, String>,
}

struct Open<'a> {
    kit: &'a Kit,
    session: Session,
    pool: Pool,
}

impl<'a> Crafts<'a> {
    fn new(item: &'a ParsedItem, bare: &'a CraftItem, kit: Result<&'a Kit, &str>) -> Self {
        let open = kit.map_err(str::to_owned).and_then(|kit| {
            if !sides_known(item) {
                return Err(
                    "This text doesn't say which modifiers are prefixes and which are suffixes. \
                     The game's own copy does (Ctrl+Alt+C over the item)"
                        .to_owned(),
                );
            }
            let (session, pool) = kit.open(item)?;
            Ok(Open { kit, session, pool })
        });
        Crafts { item, bare, open }
    }

    fn take(&self, name: &str) -> Use {
        let orb = session::orbs().into_iter().find(|o| same(&o.name(), name));
        // What is told of a finished item needs none of the game's files.
        if let Some(state) = finished(self.item) {
            return self.on_finished(name, orb, state);
        }
        let open = match &self.open {
            Ok(open) => open,
            Err(why) => return Use::unknown(name, why.clone()),
        };
        if let Some(orb) = orb {
            let refused = open.session.item.refuses(orb, &open.kit.data);
            return Use::told(&orb.name(), refused).warn(cant_undo(orb.kind));
        }
        let data = &open.kit.data;
        let named = |list: &'a [CurrencyDef]| list.iter().find(|d| same(&d.name, name));
        let of = |def: &CurrencyDef, u: Use| Use {
            does: Some(def.text.clone()).filter(|t| !t.is_empty()),
            ..u
        };
        if let Some(def) = named(&data.essences) {
            return of(def, open.essence(def));
        }
        if let Some(def) = named(&data.omens) {
            return of(def, open.omen(def));
        }
        if let Some(def) = named(&data.currencies) {
            return of(def, open.other(def));
        }
        Use::unknown(
            name,
            "The app has no rules for this. Check the spelling, or look it up",
        )
    }

    /// Corrupted, mirrored or sanctified: only an Architect's Orb and the
    /// Orbs of Sacrifice are for (corrupted) items like it.
    fn on_finished(&self, name: &str, orb: Option<Orb>, state: &str) -> Use {
        // Mirrored and sanctified ones the simulator never opens.
        if state != CORRUPTED {
            return Use::new(
                name,
                Can::No,
                format!("The item is {state}: nothing can be changed on it"),
            );
        }
        if let Some(orb) = orb {
            // No game data: a corrupted item is refused, or taken, before
            // the orb's own level is looked at.
            let refused = self.bare.refuses(orb, &CraftData::default());
            return Use::told(&orb.name(), refused).warn(cant_undo(orb.kind));
        }
        if let Ok(open) = &self.open {
            let list = &open.kit.data.currencies;
            if let Some(def) = list.iter().find(|d| same(&d.name, name)) {
                return Use {
                    does: Some(def.text.clone()).filter(|t| !t.is_empty()),
                    ..open.other(def)
                };
            }
        }
        Use::unknown(
            name,
            "The item is corrupted, and almost nothing can be used on a corrupted item",
        )
    }
}

impl Open<'_> {
    fn essence(&self, def: &CurrencyDef) -> Use {
        let (coe, data) = (&self.kit.coe, &self.kit.data);
        let Some(e) = coe.essence(&def.id) else {
            return Use::unknown(
                &def.name,
                "What this essence adds isn't in the crafting data the app has",
            );
        };
        match self.session.essence_mods(e, coe, data) {
            Err(why) => Use::told(&def.name, Some(why)),
            Ok(mods) => Use {
                adds_one_of: mods
                    .iter()
                    .filter_map(|id| data.mod_by_id(id))
                    .map(|m| range_lines(m, &self.kit.descriptions).join(" / "))
                    .collect(),
                ..Use::told(&def.name, None)
            }
            .warn(
                e.removes
                    .then_some("It first removes a modifier at random, which can be a good one"),
            ),
        }
    }

    /// A bone, a corrupting orb or a reforging material.
    fn other(&self, def: &CurrencyDef) -> Use {
        let (coe, data) = (&self.kit.coe, &self.kit.data);
        if let Some(bone) = Bone::from_id(&def.id) {
            return Use::told(&def.name, self.session.bone_refuses(bone, coe)).warn(Some(
                "An item can be desecrated only once. With no room for another modifier, one is \
                 removed at random",
            ));
        }
        if let Some(material) = Material::from_id(&def.id) {
            let entries = self.kit.entries(&self.pool);
            let refused = self.session.material_refuses(material, data, coe, &entries);
            return Use::told(&def.name, refused);
        }
        match Corrupting::from_id(&def.id) {
            Some(Corrupting::Sacrifice(slot)) => {
                Use::told(&def.name, self.session.sacrifice_refuses(slot, coe)).warn(Some(
                    "It also removes a modifier at random, which can be a good one",
                ))
            }
            _ => Use::unknown(&def.name, "The app has no rules for this"),
        }
    }

    /// An omen is of use when what it changes can be used on the item.
    fn omen(&self, def: &CurrencyDef) -> Use {
        let (coe, data) = (&self.kit.coe, &self.kit.data);
        let Some(omen) = OmenKind::from_id(&def.id) else {
            return Use::unknown(&def.name, "The app has no rules for this omen");
        };
        let refused = match omen.target() {
            Target::Orb(kind) => {
                // Played out on a copy of the item: the simulator knows, say,
                // that an omen for suffixes needs room for one.
                let mut session = self.session.clone();
                session.toggle_omen(omen, data);
                let entries = self.kit.entries(&self.pool);
                let orb = Orb::new(kind, Tier::Normal);
                session.use_orb(orb, data, &entries).err()
            }
            Target::Essence => {
                let essences = data.essences.iter().filter_map(|d| coe.essence(&d.id));
                let mut tried = essences
                    .filter(|e| e.removes)
                    .map(|e| self.session.essence_mods(e, coe, data));
                (!tried.any(|t| t.is_ok()))
                    .then(|| "No essence it changes can be used on the item".to_owned())
            }
            // A reveal needs an Unrevealed modifier, which only a bone gives.
            Target::Reveal if self.session.item.mods.iter().any(|m| m.veil.is_some()) => None,
            Target::Reveal | Target::Desecration => {
                let bones = data.currencies.iter().filter_map(|d| Bone::from_id(&d.id));
                let of_slot =
                    bones.filter(|b| coe.bone_slot(&self.session.base.id) == Some(b.slot));
                // By the bone that goes with it: a lord's omen has its own say.
                let refused: Vec<Option<String>> = of_slot
                    .map(|b| {
                        self.session
                            .bone_refuses(b, coe)
                            .or_else(|| self.session.omens_refuse(b, &[omen], data, coe))
                    })
                    .collect();
                match refused.iter().any(Option::is_none) {
                    true => None,
                    false => Some(
                        refused
                            .into_iter()
                            .flatten()
                            .next()
                            .unwrap_or_else(|| "No bone can be used on the item".into()),
                    ),
                }
            }
        };
        Use::told(&def.name, refused).warn(
            (omen == OmenKind::Putrefaction)
                .then_some("It replaces every modifier and corrupts the item, for good"),
        )
    }
}

/// What using an orb can cost that nothing gives back. The simulator plays
/// these out ([`Orb::steps`], [`super::vaal`]); here they are only said.
fn cant_undo(kind: OrbKind) -> Option<&'static str> {
    match kind {
        OrbKind::Vaal => Some(
            "It corrupts the item for good, with a result left to chance: almost nothing can be \
             changed on it after",
        ),
        OrbKind::Architect => Some("It can destroy the item"),
        OrbKind::Chance => Some("It destroys the item unless it becomes a unique"),
        OrbKind::Chaos | OrbKind::Annulment => {
            Some("It removes a modifier at random, which can be a good one")
        }
        OrbKind::Divine => Some("The rolls can come out lower than they are"),
        OrbKind::Fracturing => {
            Some("It locks one modifier at random, for good, which can be a bad one")
        }
        OrbKind::Transmutation
        | OrbKind::Augmentation
        | OrbKind::Regal
        | OrbKind::Alchemy
        | OrbKind::Exalted
        | OrbKind::Artificer => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft::advisor::tests::full;

    const NO_KIT: Result<&Kit, &str> = Err("the game isn't there");

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    /// Asked about a text, as the command does.
    fn ask(text: &str, about: &[&str], kit: Result<&Kit, &str>) -> Answer {
        let item = read(text).expect("an item");
        answer(&item, runes_named(text), &names(about), kit)
    }

    fn dagger(sockets: &str, more: &str) -> String {
        format!(
            "Rarity: RARE\nSol Bane\nStorm Dagger\nUnique ID: 1\nItem Level: 80\n{sockets}\
             Implicits: 0\n+20 to maximum Life\n{more}"
        )
    }

    fn ring(mods: &str, last: &str) -> String {
        format!(
            "Item Class: Rings\nRarity: Rare\nDoom Loop\nIron Ring\n--------\nItem Level: 80\n\
             --------\n{mods}{last}"
        )
    }

    fn three(side: &str) -> String {
        ["Life", "Mana", "Thorns"]
            .map(|n| format!("{{ {side} Modifier \"{n}\" (Tier: 1) }}\n+15 to {n}\n"))
            .concat()
    }

    /// Ches's dagger (2026-12-27): Claude said to replace this very rune.
    #[test]
    fn a_permanent_rune_isnt_replaced() {
        let text = dagger("Sockets: S\nRune: Astrid's Creativity\n", "");
        let got = ask(&text, &["Farrul's Rune of the Hunt"], NO_KIT);
        assert!(got.rune_sockets.runes[0].permanent);
        assert_eq!((got.rune_sockets.has, got.rune_sockets.empty), (1, 0));
        assert_eq!(got.modifiers.as_ref().unwrap().most_crafted, 2);
        assert_eq!(got.uses[0].can, Can::No);
        let why = got.uses[0].why.as_deref().unwrap();
        assert!(why.contains("can't be taken out"), "{why}");
        assert!(got.uses[0].warnings.is_empty());
    }

    /// The game's layout names no runes, only their lines. Written without its
    /// "Item Class:" line it was read as Path of Building's, whose sockets
    /// say what is in them: every socket then read as empty, and a rune was
    /// said to go in where a permanent one is.
    #[test]
    fn runes_told_only_by_their_lines_still_fill_their_sockets() {
        let text = "Rarity: Rare\nSol Bane\nStorm Dagger\n--------\nSockets: S\n--------\n\
                    Item Level: 80\n--------\nCan have 1 additional Crafted Modifier (rune)\n\
                    --------\n+20 to maximum Life\n";
        let got = ask(text, &["Farrul's Rune of the Hunt"], NO_KIT);
        assert_eq!((got.rune_sockets.has, got.rune_sockets.empty), (1, 0));
        assert!(got.rune_sockets.runes[0].permanent);
        assert_eq!(got.uses[0].can, Can::No);
    }

    /// "Bejewelled items ... cannot gain Augment Sockets", and no orb gives
    /// jewellery one: a text with a rune in such an item was taken as good.
    #[test]
    fn an_item_that_takes_no_runes_cant_be_written_with_one() {
        let with = |base: &str, implicits: &str, rarity: &str| {
            impossible(&format!(
                "Rarity: {rarity}\nSol Bane\n{base}\nItem Level: 80\nSockets: S\n\
                 Rune: Greater Iron Rune\n{implicits}"
            ))
        };
        let sword = with("Ornate Longsword", "Implicits: 1\nBejewelled\n", "RARE");
        assert_eq!(sword.len(), 1, "{sword:?}");
        assert!(with("Storm Dagger", "Implicits: 0\n", "RARE").is_empty());
        // A unique can come with a socket its kind never has.
        assert!(
            !with("Gold Ring", "Implicits: 0\n", "UNIQUE")
                .iter()
                .any(|l| l.contains("no rune sockets"))
        );
    }

    #[test]
    fn a_rune_goes_in_an_empty_socket_or_takes_anothers_place() {
        let rune = "Farrul's Rune of the Hunt";
        // As typed on a phone.
        let empty = ask(
            &dagger("Sockets: S\nRune: None\n", ""),
            &["farrul’s rune of the hunt"],
            NO_KIT,
        );
        assert_eq!(
            (empty.uses[0].can, empty.uses[0].name.as_str()),
            (Can::Yes, rune)
        );
        assert!(
            !empty.uses[0]
                .warnings
                .iter()
                .any(|w| w.contains("destroyed"))
        );

        let taken = dagger("Sockets: S\nRune: Greater Iron Rune\n", "Corrupted\n");
        let taken = ask(&taken, &[rune, "Astrid's Creativity"], NO_KIT);
        assert_eq!(taken.finished.as_deref(), Some("corrupted"));
        assert_eq!(
            taken.uses[0].can,
            Can::Yes,
            "corrupted items still take runes"
        );
        assert!(taken.uses[0].warnings[0].contains("Greater Iron Rune, which is destroyed"));
        let bound = &taken.uses[1];
        assert!(
            bound
                .warnings
                .iter()
                .any(|w| w.contains("never be taken out")),
            "{bound:?}"
        );
    }

    #[test]
    fn no_socket_and_no_way_to_one_are_told_apart() {
        let why = |text: &str| {
            ask(text, &["Greater Iron Rune"], NO_KIT).uses[0]
                .why
                .clone()
                .unwrap()
        };
        assert!(why(&dagger("", "")).contains("Artificer's Orb adds one"));
        assert!(why(&dagger("", "Corrupted\n")).contains("none can be added"));
        assert_eq!(why(&ring("", "")), "This item can't have rune sockets");
        let sword =
            "Rarity: RARE\nDoom\nTwilight Longsword\nItem Level: 80\nImplicits: 1\nBejewelled\n";
        assert_eq!(why(sword), "This item can't have rune sockets");
    }

    /// The bow of the fixture is read from the game's copy: its runes are
    /// known by their lines, its sides by their headers.
    #[test]
    fn the_games_copy_is_read_too() {
        let text = include_str!("../../../../fixtures/items/ee2_bow_three_augments.txt");
        let got = ask(
            text,
            &["Exalted Orb", "Architect's Orb", "Essence of the Body"],
            NO_KIT,
        );
        assert_eq!((got.rune_sockets.has, got.rune_sockets.most), (3, 2));
        let m = got.modifiers.unwrap();
        assert_eq!((m.prefixes, m.suffixes), (Some(3), Some(3)));
        assert!(m.desecrated && m.crafted == 1 && !m.fractured);
        let can: Vec<Can> = got.uses.iter().map(|u| u.can).collect();
        assert_eq!(can, [Can::No, Can::Yes, Can::NotKnown]);
        assert!(got.uses[1].warnings[0].contains("destroy"));
    }

    #[test]
    fn crafting_goes_by_the_simulator() {
        let kit = full();
        let text = ring(&three("Suffix"), "");
        let got = ask(
            &text,
            &[
                "Exalted Orb",
                "DextralExaltation",
                "SinistralExaltation",
                "Orb of Alchemy",
                "Vaal Orb",
                "Gobbledygook",
            ],
            Ok(&kit),
        );
        let can: Vec<Can> = got.uses.iter().map(|u| u.can).collect();
        // Three suffixes: an omen that adds one more has no room.
        assert_eq!(
            can,
            [
                Can::Yes,
                Can::No,
                Can::Yes,
                Can::No,
                Can::Yes,
                Can::NotKnown
            ],
            "{:?}",
            got.uses
        );
        assert_eq!(
            got.uses[3].why.as_deref(),
            Some("Needs a Normal or Magic item")
        );
        assert!(got.uses[4].warnings[0].contains("for good"));
    }

    /// Nothing is guessed: without the game's files, without the sides, or
    /// for a unique, the answer is that it isn't known.
    #[test]
    fn what_cant_be_told_is_said_so() {
        let kit = full();
        let one = |text: &str, kit| ask(text, &["Exalted Orb"], kit).uses[0].clone();
        let none = one(&ring(&three("Suffix"), ""), NO_KIT);
        assert_eq!(
            (none.can, none.why.as_deref()),
            (Can::NotKnown, Some("the game isn't there"))
        );
        let pobs = one(
            "Rarity: RARE\nDoom Loop\nIron Ring\nItem Level: 80\nImplicits: 0\n+20 to maximum Life\n",
            Ok(&kit),
        );
        assert_eq!(pobs.can, Can::NotKnown);
        assert!(pobs.why.unwrap().contains("Ctrl+Alt+C"));
        // Mirrored: no question of the game's files.
        let mirrored = one(&ring(&three("Suffix"), "--------\nMirrored\n"), NO_KIT);
        assert_eq!(mirrored.can, Can::No);
    }

    /// An item Claude writes out to try has to be one there can be.
    #[test]
    fn an_item_that_cant_be_is_told() {
        let suffix = "{ Suffix Modifier \"of Nought\" (Tier: 1) }\n+15 to Nought\n";
        assert!(impossible(&ring(&three("Suffix"), "")).is_empty());
        let four = ring(&three("Suffix"), suffix);
        assert_eq!(impossible(&four), ["it has 4 suffixes and can hold 3"]);
        let two = "Sockets: S S\nRune: Astrid's Creativity\nRune: Astrid's Creativity\n";
        assert!(impossible(&dagger(two, ""))[0].contains("too often"));
        // Every item there is, on the other hand, can be.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/items");
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|x| x == "txt") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert_eq!(impossible(&text), Vec::<String>::new(), "{path:?}");
            }
        }
    }

    #[test]
    fn the_games_files_are_read_only_when_needed() {
        let item = |text: &str| read(text).unwrap();
        let plain = item(&ring("", ""));
        assert!(!needs_kit(&plain, &names(&["Greater Iron Rune"])));
        assert!(needs_kit(
            &plain,
            &names(&["Greater Iron Rune", "Exalted Orb"])
        ));
        let mirrored = item(&ring("", "--------\nMirrored\n"));
        assert!(!needs_kit(&mirrored, &names(&["Exalted Orb"])));
    }
}
