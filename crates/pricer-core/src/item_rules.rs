//! What the game lets an item hold, in one place: how many rune sockets, how
//! many modifiers, whether it can still be worked on, and how many Kalguuran
//! supports a character may use.
//!
//! Every part of the app asks here: the crafting simulator and its advisor,
//! the price check, the flip finder, the loot filter's scan, and (through
//! `pob_calc::host`, which hands these very functions to the Lua side as
//! `POE2_PRICER_RULES`) the optimizer, the Check-up, the Trader and the Items
//! window. Ches, 2026-12-27: Bejewelled swords had been put right in the
//! optimizer long before the crafting simulator offered them a rune socket,
//! because each kept a rule of its own; the Items window and the Vaal Orb
//! still had it wrong when this file was made. So: a new rule about items
//! goes in here, never beside the screen that needs it first, and a new
//! screen asks here.
//!
//! Path of Building's data holds some of the same facts and can move ahead
//! of this file with a patch. `pob_calc/tests/game_rules.rs` compares the
//! two over every base, so a new version of it that disagrees fails a test.
//!
//! Rules with a home of their own already:
//! - which kinds of gear the game has: [`crate::items::NOT_IN_GAME`];
//! - a socketable's limit per character, which can't be taken out: Path of
//!   Building's data, copied to `data/pob/` by `scripts/` (compared too);
//! - what may be done to an item in what order (desecrated once, no
//!   fracturing of a desecrated modifier...): the simulator's `Session`,
//!   which the advisor and "Make an item" play through;
//! - what an off hand can hold, and which supports go together: the Lua
//!   driver's `hands` and `gem_rules`, the only place that needs them.
//!
//! What Claude is told of all this is prose (`ask/game-rules.md`); a test
//! below holds its numbers to these.

use crate::item::{ModKind, ParsedItem};

/// Kinds of gear that hold two rune sockets: two-handed weapons and body
/// armour. By EE2's category, Path of Building's base type and the class
/// names no category stands for, whichever a caller has.
const TWO_SOCKETS: &[&str] = &[
    "Body Armour",
    "Bow",
    "Crossbow",
    "Staff",
    "Warstaff",
    "Quarterstaff",
    "Warstaves",
    "Two Hand Sword",
    "Two Hand Axe",
    "Two Hand Mace",
    "Talisman",
    "Trap",
    "TrapTool",
    "Fishing Rod",
];

/// Kinds of gear that hold one: the other weapons and armour.
const ONE_SOCKET: &[&str] = &[
    "Helmet",
    "Gloves",
    "Boots",
    // Before 1.0.1 every shield but a buckler was a "Shield"; Path of
    // Building names the three it was split into, EE2 only the targe.
    "Shield",
    "Tower Shield",
    "Crest Shield",
    "Targe",
    "Buckler",
    "Focus",
    "Wand",
    "Sceptre",
    "Claw",
    "Dagger",
    "Flail",
    "Spear",
    "One Hand Sword",
    "One Hand Axe",
    "One Hand Mace",
];

/// The most rune sockets gear of this kind holds without a Vaal Orb:
/// Artificer's Orbs stop there. None on jewellery and the rest. `kind` is the
/// game's class (`Body Armours`), EE2's category or Path of Building's type
/// (`Body Armour`). For an actual item ask [`rune_sockets`]: its base can
/// rule them out.
pub fn sockets_of_kind(kind: &str) -> u32 {
    let kind = crate::category::of_class(kind).unwrap_or(kind);
    if TWO_SOCKETS.contains(&kind) {
        2
    } else if ONE_SOCKET.contains(&kind) {
        1
    } else {
        0
    }
}

/// The bases whose implicit is always `Bejewelled` (Path of Building's data,
/// 1.0.1). Named here for what has only a base's name to go by: a new base in
/// the simulator, the loot filter's scan. Not `Montante`: the game has two
/// bases of that name, one Bejewelled and one with "increased Area of Effect
/// for Attacks" that takes runes, and only their implicit tells them apart.
/// (It was on the simulator's own list, which so refused runes to both.)
const BEJEWELLED: [&str; 3] = ["Twilight Longsword", "Ornate Longsword", "Primordial Blade"];

/// Whether an item is Bejewelled: by its implicit lines, and by its base only
/// where there are none to read. The game's words:
/// "Bejewelled items have one or more Jewel Sockets and cannot gain Augment
/// Sockets", so no rune, soul core or idol goes in one.
pub fn is_bejewelled<'a>(base: &str, implicits: impl IntoIterator<Item = &'a str>) -> bool {
    let mut any = false;
    for line in implicits {
        if line.trim() == "Bejewelled" {
            return true;
        }
        any = true;
    }
    !any && BEJEWELLED.contains(&base)
}

/// The most rune sockets this item holds without a Vaal Orb; `kind` as
/// [`sockets_of_kind`] takes it. 0: no orb gives it one (a unique can come with
/// one its kind doesn't have, and that takes runes).
pub fn rune_sockets<'a>(
    kind: &str,
    base: &str,
    implicits: impl IntoIterator<Item = &'a str>,
) -> u32 {
    if is_bejewelled(base, implicits) {
        0
    } else {
        sockets_of_kind(kind)
    }
}

/// How many more (or fewer) prefixes and suffixes an item holds than its
/// rarity gives it: the `-1 Prefix Modifier allowed` of a Gloam Ring. The
/// game's words for it: such changes "are applied to the base limit imposed
/// by the item's Rarity", so they count on Magic items as on Rare ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Allowed {
    pub prefixes: i32,
    pub suffixes: i32,
}

/// The bases that change it (Path of Building's data, 1.0.1), for a base with
/// no lines to read; an item's own lines come first.
const CHANGED: [(&str, i32, i32); 13] = [
    ("Dusk Ring", 1, -1),
    ("Gloam Ring", -1, 1),
    ("Penumbra Ring", 2, -2),
    ("Tenebrous Ring", -2, 2),
    ("Dusk Amulet", 1, -1),
    ("Gloam Amulet", -1, 1),
    ("Penumbra Amulet", 2, -2),
    ("Tenebrous Amulet", -2, 2),
    ("Lament Amulet", -1, 0),
    ("Portent Amulet", 0, -1),
    ("Absent Amulet", -1, -1),
    ("Twisted Amulet", -1, 0),
    ("Distorted Amulet", 0, -1),
];

impl Allowed {
    pub fn of_base(name: &str) -> Allowed {
        CHANGED.iter().find(|(base, ..)| *base == name).map_or_else(
            Allowed::default,
            |&(_, prefixes, suffixes)| Allowed { prefixes, suffixes },
        )
    }

    /// What these lines change; `None` when none of them is about it.
    pub fn of_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<Allowed> {
        let mut out: Option<Allowed> = None;
        for line in lines {
            let Some((n, what)) = line.trim().split_once(' ') else {
                continue;
            };
            let Ok(n) = n.parse::<i32>() else { continue };
            let (prefixes, suffixes) = match what {
                "Prefix Modifier allowed" | "Prefix Modifiers allowed" => (n, 0),
                "Suffix Modifier allowed" | "Suffix Modifiers allowed" => (0, n),
                _ => continue,
            };
            let sum = out.get_or_insert_default();
            sum.prefixes += prefixes;
            sum.suffixes += suffixes;
        }
        out
    }

    /// What an item's implicit modifiers change. By its own lines, so a base a
    /// patch brings is right too; one made up here (a new base) has none, and
    /// goes by the base.
    pub fn of_implicits(item: &ParsedItem, base: &str) -> Allowed {
        Allowed::of_lines(lines_of(item, ModKind::Implicit))
            .unwrap_or_else(|| Allowed::of_base(base))
    }

    /// What everything on a copied item changes: its implicits and the runes
    /// in it (Serle's Triumph: a suffix more), by the lines they add.
    pub fn of_item(item: &ParsedItem) -> Allowed {
        let base = item.base_type.as_deref().unwrap_or_default();
        let own = Allowed::of_implicits(item, base);
        let runes = Allowed::of_lines(lines_of(item, ModKind::Rune)).unwrap_or_default();
        Allowed {
            prefixes: own.prefixes + runes.prefixes,
            suffixes: own.suffixes + runes.suffixes,
        }
    }

    /// How many prefixes and suffixes fit where the rarity gives `most`
    /// ([`affixes_a_side`]) of each.
    pub fn room(self, most: usize) -> (usize, usize) {
        (
            most.saturating_add_signed(self.prefixes as isize),
            most.saturating_add_signed(self.suffixes as isize),
        )
    }
}

/// Whether a copied item is Bejewelled ([`is_bejewelled`]).
pub fn is_item_bejewelled(item: &ParsedItem) -> bool {
    let base = item.base_type.as_deref().unwrap_or_default();
    is_bejewelled(base, lines_of(item, ModKind::Implicit))
}

/// The text of an item's modifiers of one kind.
fn lines_of(item: &ParsedItem, kind: ModKind) -> impl Iterator<Item = &str> {
    item.mods
        .iter()
        .filter(move |m| m.kind == kind)
        .flat_map(|m| m.lines.iter().map(|l| l.text.as_str()))
}

/// How many prefixes, and how many suffixes, a Magic (`rare` false) or Rare
/// item holds before what [`Allowed`] changes: one, three, and two on a rare
/// jewel.
pub fn affixes_a_side(rare: bool, jewel: bool) -> usize {
    match (rare, jewel) {
        (false, _) => 1,
        (true, true) => 2,
        (true, false) => 3,
    }
}

/// Whether nothing can be changed on an item any more: no orb, no quality, no
/// anoint. ("Most methods of item crafting and modification cannot be used on
/// Sanctified items"; the same goes for Corrupted and Mirrored ones.) A rune
/// still goes into an empty socket, and the few currencies made for corrupted
/// items are the simulator's own business. `unmodifiable` is the copy's own
/// line; the trade site and Path of Building don't have it.
pub fn is_finished(corrupted: bool, mirrored: bool, sanctified: bool, unmodifiable: bool) -> bool {
    corrupted || mirrored || sanctified || unmodifiable
}

/// "The number of Kalguuran Support Gems you can use is limited by your
/// character level" (the game's words): from each of these on, one more.
const KALGUURAN_LEVELS: [u32; 6] = [1, 17, 33, 45, 65, 80];

/// How many Kalguuran supports a character of this level can use, over all
/// its skills.
pub fn kalguuran_supports(level: u32) -> usize {
    KALGUURAN_LEVELS.iter().filter(|l| level >= **l).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The class, the category and Path of Building's type are one kind.
    #[test]
    fn a_kind_is_known_by_any_of_its_names() {
        for (class, category, most) in [
            ("Body Armours", "Body Armour", 2),
            ("Quarterstaves", "Warstaff", 2),
            ("Traps", "TrapTool", 2),
            ("Crest Shields", "Crest Shield", 1),
            ("Foci", "Focus", 1),
            ("Rings", "Ring", 0),
            ("Quivers", "Quiver", 0),
        ] {
            assert_eq!(sockets_of_kind(class), most, "{class}");
            assert_eq!(sockets_of_kind(category), most, "{category}");
        }
    }

    #[test]
    fn a_bejewelled_item_is_known_by_its_line_or_its_base() {
        let kind = "Two Hand Swords";
        assert_eq!(rune_sockets(kind, "Corroded Longsword", []), 2);
        // Two bases of one name.
        let area = "17% increased Area of Effect for Attacks";
        assert_eq!(rune_sockets(kind, "Montante", ["Bejewelled"]), 0);
        assert_eq!(rune_sockets(kind, "Montante", [area]), 2);
        assert_eq!(rune_sockets(kind, "Twilight Longsword", []), 0);
        assert_eq!(rune_sockets(kind, "Next Patch's Sword", ["Bejewelled"]), 0);
    }

    /// Claude is told some of these in words: the numbers in them are these.
    #[test]
    fn what_claude_is_told_has_the_same_numbers() {
        let told = crate::ask::INSTRUCTIONS;
        let levels: Vec<String> = KALGUURAN_LEVELS
            .iter()
            .map(|l| match kalguuran_supports(*l) {
                1 => format!("1 from level {l}"),
                n => format!("{n} from {l}"),
            })
            .collect();
        assert!(told.contains(&levels.join(", ")), "{levels:?}");
        assert!(told.contains("A Bejewelled item can't gain rune sockets"));
        assert_eq!((kalguuran_supports(16), kalguuran_supports(100)), (1, 6));
    }

    /// And that a kind of gear isn't in the game, until it is.
    #[test]
    fn claude_is_told_what_the_game_doesnt_have() {
        for kind in crate::items::NOT_IN_GAME {
            // "Two Hand Axe" is told as "axes".
            let plural = format!("{}s", kind.rsplit(' ').next().unwrap().to_lowercase());
            let told = crate::ask::INSTRUCTIONS
                .lines()
                .map(str::to_lowercase)
                .any(|l| l.contains("in the game yet") && l.contains(&plural));
            assert!(told, "game-rules.md doesn't say there are no {plural}");
        }
    }
}
