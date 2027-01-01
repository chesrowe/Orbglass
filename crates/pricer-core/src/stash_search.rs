//! Text for the game's own search box, over a stash tab or a vendor's
//! window: what it matches lights up. "Waystones with at least 40% item
//! rarity" (Ches, 2026-12-26) becomes `"item rarity:.*([4-9]\d|\d\d\d)%"`.
//!
//! What the box understands (guides read 2026-12-26: Exiled Bench,
//! poepricecheck.eu, Mobalytics, vulkk.com):
//!
//! - Text in double quotes is a regular expression, matched against the
//!   item's lines as its tooltip shows them, capitals or not.
//! - Several quoted parts must all match; one starting with `!` must not.
//! - It takes [`LIMIT`] characters, and cuts off the rest without a word.
//!
//! The limit is why this is more than gluing words together. A mod is named
//! by the shortest run of its words that no other waystone mod has, one run
//! standing for several mods where it can ("temporal chains" for the curse
//! and its periodic kind). Whole words are tried first, since they can't
//! turn up in a rare's made-up name; only a search that wouldn't fit is
//! squeezed into bits of words ([`Squeeze`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::waystone::same;

/// The most characters the game's search box takes.
pub const LIMIT: usize = 250;

/// The highest tier a waystone has.
pub const TOP_TIER: u32 = 16;

/// The bonuses in a waystone's header, each the sum of what its mods pay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bonus {
    ItemRarity,
    PackSize,
    MonsterRarity,
    MonsterEffectiveness,
    DropChance,
}

impl Bonus {
    pub const ALL: [Bonus; 5] = [
        Bonus::ItemRarity,
        Bonus::PackSize,
        Bonus::MonsterRarity,
        Bonus::MonsterEffectiveness,
        Bonus::DropChance,
    ];

    /// Its name on the waystone.
    pub fn label(self) -> &'static str {
        match self {
            Bonus::ItemRarity => "Item Rarity",
            Bonus::PackSize => "Pack Size",
            Bonus::MonsterRarity => "Monster Rarity",
            Bonus::MonsterEffectiveness => "Monster Effectiveness",
            Bonus::DropChance => "Waystone Drop Chance",
        }
    }

    /// The end of its name, enough to tell it from the others.
    fn short(self) -> &'static str {
        match self {
            Bonus::ItemRarity => "m rarity",
            Bonus::PackSize => "k size",
            Bonus::MonsterRarity => "r rarity",
            Bonus::MonsterEffectiveness => "eness",
            Bonus::DropChance => "p chance",
        }
    }
}

/// Every mod a waystone can have, as `stats.ndjson` words them (poe2db's
/// waystone page, read 2026-12-26): what the mods to avoid and to want are
/// picked from, and what a mod's words mustn't be mistaken for.
pub const MODS: &[&str] = &[
    "#% increased Monster Damage",
    "Monsters deal #% of Damage as Extra Fire",
    "Monsters deal #% of Damage as Extra Cold",
    "Monsters deal #% of Damage as Extra Lightning",
    "Monsters deal #% of Damage as Extra Chaos",
    "Monster Damage Penetrates #% Elemental Resistances",
    "Monsters have #% increased Critical Hit Chance",
    "Monsters have #% increased Attack, Cast and Movement Speed",
    "Monsters have #% increased Accuracy Rating",
    "Monsters have #% increased Area of Effect",
    "Monsters fire # additional Projectiles",
    "Monsters have #% chance to Poison on Hit",
    "Monsters have #% chance to inflict Bleeding on Hit",
    "Monsters Break Armour equal to #% of Physical Damage dealt",
    "Monsters have #% increased Stun Buildup",
    "Monster have #% increased Elemental Ailment Application",
    "Monsters inflict # Grasping Vine on Hit",
    "#% more Monster Life",
    "#% Monster Elemental Resistances",
    "Monsters are Armoured",
    "Monsters are Evasive",
    "Monsters gain #% of maximum Life as Extra maximum Energy Shield",
    "Monsters have #% increased Ailment Threshold",
    "Monsters have #% increased Stun Threshold",
    "Monsters take #% reduced Extra Damage from Critical Hits",
    "#% less effect of Curses on Monsters",
    "#% maximum Player Resistances",
    "Players gain #% reduced Flask Charges",
    "Players have #% less Recovery Rate of Life and Energy Shield",
    "Players have #% less Cooldown Recovery Rate",
    "Players are periodically Cursed with Enfeeble",
    "Players are periodically Cursed with Temporal Chains",
    "Players are periodically Cursed with Elemental Weakness",
    "Area has patches of Ignited Ground",
    "Area has patches of Chilled Ground",
    "Area has patches of Shocked Ground",
    "Area has patches of Mana Siphoning Ground",
    "Natural Rare Monsters in Area Eat the Souls of slain Monsters in their Presence",
    "Players in Area are #% Delirious",
];

/// The rest of a waystone's tooltip. A mod's words mustn't be in it either,
/// or the search would leave out (or light up) every waystone.
const ALWAYS_THERE: &[&str] = &[
    "Waystone (Tier 15)",
    "Revives Available: 2",
    "Item Rarity: +40%",
    "Pack Size: +30%",
    "Magic Monsters: +30%",
    "Rare Monsters: +30%",
    "Monster Rarity: +30%",
    "Monster Effectiveness: +30%",
    "Waystone Drop Chance: +75%",
    "Item Level: 80",
    "Can be used in a Map Device, allowing you to enter a Map. Waystones can only be used once.",
    "Corrupted",
    "Unidentified",
];

/// What to look for in a tab of waystones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Waystones {
    /// The lowest tier; 0: any.
    pub tier: u32,
    /// The least of each bonus, in percent; one missing or 0: any.
    pub least: BTreeMap<Bonus, u32>,
    /// Leave out the ones with a mod to avoid (the waystone check's list).
    pub leave_out: bool,
    /// Only the ones with at least one of the mods wanted (its other list).
    pub must_have: bool,
}

impl Default for Waystones {
    /// Ches's own example, so the window opens with a search that works.
    fn default() -> Self {
        Waystones {
            tier: 0,
            least: BTreeMap::from([(Bonus::ItemRarity, 40)]),
            leave_out: true,
            must_have: false,
        }
    }
}

/// A mod to look for on gear, at a vendor or in a tab.
pub struct GearMod {
    /// What the kept settings call it: never changed.
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// Its line, as `stats.ndjson` has it: its one number first.
    pub line: &'static str,
    /// The start of what follows the number, enough to tell it from the
    /// other mods.
    short: &'static str,
    /// The least looked for until the player says otherwise.
    pub usual: u32,
    /// Whether the number is a percentage.
    pub percent: bool,
}

const fn gear(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    line: &'static str,
    short: &'static str,
    usual: u32,
    percent: bool,
) -> GearMod {
    GearMod {
        id,
        group,
        label,
        line,
        short,
        usual,
        percent,
    }
}

/// The gear mods offered, by group: what any class looks for at a vendor.
/// Only mods whose whole worth is in one number at the start of the line.
#[rustfmt::skip]
pub const GEAR: &[GearMod] = &[
    gear("movement", "Boots", "Movement speed", "#% increased Movement Speed", "% increased mov", 30, true),
    gear("life", "Life and defence", "Life", "# to maximum Life", " to maximum l", 60, false),
    gear("mana", "Life and defence", "Mana", "# to maximum Mana", " to maximum m", 60, false),
    gear("energy_shield", "Life and defence", "Energy shield", "# to maximum Energy Shield", " to maximum e", 40, false),
    gear("spirit", "Life and defence", "Spirit", "# to Spirit", " to spi", 30, false),
    gear("fire", "Resistances", "Fire resistance", "#% to Fire Resistance", "% to fir", 25, true),
    gear("cold", "Resistances", "Cold resistance", "#% to Cold Resistance", "% to col", 25, true),
    gear("lightning", "Resistances", "Lightning resistance", "#% to Lightning Resistance", "% to lig", 25, true),
    gear("all_elemental", "Resistances", "All elemental resistances", "#% to all Elemental Resistances", "% to all e", 10, true),
    gear("chaos", "Resistances", "Chaos resistance", "#% to Chaos Resistance", "% to chaos r", 10, true),
    gear("strength", "Attributes", "Strength", "# to Strength", " to str", 20, false),
    gear("dexterity", "Attributes", "Dexterity", "# to Dexterity", " to dex", 20, false),
    gear("intelligence", "Attributes", "Intelligence", "# to Intelligence", " to int", 20, false),
    gear("physical", "Attacks", "Increased physical damage", "#% increased Physical Damage", "% increased ph", 50, true),
    gear("attack_speed", "Attacks", "Attack speed", "#% increased Attack Speed", "% increased attack s", 10, true),
    gear("critical", "Attacks", "Critical hit chance", "#% increased Critical Hit Chance", "% increased critical h", 20, true),
    gear("melee_levels", "Attacks", "Levels of melee skills", "# to Level of all Melee Skills", " to level of all me", 1, false),
    gear("projectile_levels", "Attacks", "Levels of projectile skills", "# to Level of all Projectile Skills", " to level of all pr", 1, false),
    gear("spell_damage", "Spells and minions", "Spell damage", "#% increased Spell Damage", "% increased spell d", 30, true),
    gear("cast_speed", "Spells and minions", "Cast speed", "#% increased Cast Speed", "% increased cast", 10, true),
    gear("spell_levels", "Spells and minions", "Levels of spell skills", "# to Level of all Spell Skills", " to level of all sp", 1, false),
    gear("minion_levels", "Spells and minions", "Levels of minion skills", "# to Level of all Minion Skills", " to level of all mi", 1, false),
    gear("rarity", "Loot", "Rarity of items found", "#% increased Rarity of Items found", "% increased ra", 10, true),
];

/// What to look for on gear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gear {
    /// The [`GEAR`] ticked, by id, each with the least of it.
    pub least: BTreeMap<String, u32>,
    /// An item needs every one of them, not just one.
    pub all: bool,
}

impl Default for Gear {
    fn default() -> Self {
        Gear {
            least: BTreeMap::from([("movement".to_owned(), 30)]),
            all: false,
        }
    }
}

/// A modifier to look for on tablets.
pub struct TabletMod {
    /// What the kept settings call it: never changed.
    pub id: &'static str,
    /// The tablet it is on ([`TABLETS`]); [`ANY_TABLET`] for all of them.
    pub group: &'static str,
    pub label: &'static str,
    /// Every way the game words it, as `stats.ndjson` has them: "an
    /// additional Shrine" is two Shrines on another tablet. The words
    /// searched by are the first's that are in all of them, so the one that
    /// gives whole words comes first ("Shrine", not "Shrines").
    pub lines: &'static [&'static str],
    /// What it rolls between; none where the player would take any.
    pub rolls: Option<(u32, u32)>,
}

impl TabletMod {
    /// Whether its number is a percentage.
    pub fn percent(&self) -> bool {
        self.lines.iter().any(|l| l.contains("#%"))
    }
}

/// The kinds of tablet, by the first word of their names. An Irradiated one
/// has no modifiers of its own.
pub const TABLETS: &[&str] = &[
    "Abyss",
    "Breach",
    "Delirium",
    "Expedition",
    "Irradiated",
    "Overseer",
    "Ritual",
    "Temple",
];

/// The group of the modifiers every kind of tablet can have.
pub const ANY_TABLET: &str = "Any tablet";

/// How many maps a new tablet lasts.
pub const TABLET_USES: u32 = 10;

const fn tablet(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    rolls: Option<(u32, u32)>,
    lines: &'static [&'static str],
) -> TabletMod {
    TabletMod {
        id,
        group,
        label,
        lines,
        rolls,
    }
}

/// Every modifier a tablet that isn't unique can have, and what it rolls
/// (The Hidden Gaming Lair's and CFNBoost's lists for 1.0, which agree, read
/// 2027-01-01; worded as `stats.ndjson` does). One that two kinds share is
/// here once.
#[rustfmt::skip]
pub const TABLET_MODS: &[TabletMod] = &[
    tablet("rare_monsters", ANY_TABLET, "More rare monsters", Some((25, 35)), &["Map has #% increased number of Rare Monsters"]),
    tablet("magic_monsters", ANY_TABLET, "More magic monsters", Some((30, 40)), &["Map has #% increased Magic Monsters"]),
    tablet("pack_size", ANY_TABLET, "Pack size", Some((5, 7)), &["#% increased Pack Size in Map"]),
    tablet("effectiveness", ANY_TABLET, "Monster effectiveness", Some((10, 15)), &["Monsters have #% increased Effectiveness"]),
    tablet("monster_rarity", ANY_TABLET, "Monster rarity", Some((15, 20)), &["Map has #% increased Monster Rarity"]),
    tablet("item_rarity", ANY_TABLET, "Item rarity", Some((8, 12)), &["#% increased Rarity of Items found in Map"]),
    tablet("waystones", ANY_TABLET, "Waystones found", Some((30, 40)), &["#% increased Quantity of Waystones found in Map"]),
    tablet("gold", ANY_TABLET, "Gold found", Some((25, 35)), &["#% increased Gold found in Map"]),
    tablet("experience", ANY_TABLET, "Experience", Some((12, 18)), &["#% increased Experience gain in Map"]),
    tablet("map_modifier", ANY_TABLET, "Extra map modifier", None, &["Map has # additional random Modifier"]),
    tablet("unique_monsters", ANY_TABLET, "Unique monsters have an extra modifier", None, &["Unique Monsters have # additional Rare Modifier"]),
    tablet("rare_chests", ANY_TABLET, "Extra rare chests", None, &["Map contains an additional Rare Chest", "Map contains # additional Rare Chests"]),
    tablet("shrines", ANY_TABLET, "Extra shrines", None, &["Map contains an additional Shrine", "Map contains # additional Shrines"]),
    tablet("strongboxes", ANY_TABLET, "Extra strongboxes", None, &["Map contains an additional Strongbox", "Map contains # additional Strongboxes"]),
    tablet("essences", ANY_TABLET, "Extra essences", None, &["Map contains an additional Essence", "Map contains # additional Essences"]),
    tablet("spirits", ANY_TABLET, "Extra Azmeri spirits", None, &["Map contains an additional Azmeri Spirit", "Map contains # additional Azmeri Spirit", "Map contains # additional Azmeri Spirits"]),
    tablet("exiles", ANY_TABLET, "Extra rogue exile", None, &["Map is inhabited by # additional Rogue Exile"]),
    tablet("circle", ANY_TABLET, "Extra summoning circle", None, &["Map contains an additional Summoning Circle"]),
    tablet("shrine_chance", ANY_TABLET, "Chance of shrines", Some((70, 100)), &["Map has #% increased chance to contain Shrines"]),
    tablet("strongbox_chance", ANY_TABLET, "Chance of strongboxes", Some((70, 100)), &["Map has #% increased chance to contain Strongboxes"]),
    tablet("essence_chance", ANY_TABLET, "Chance of essences", Some((70, 100)), &["Map has #% increased chance to contain Essences"]),
    tablet("spirit_chance", ANY_TABLET, "Chance of Azmeri spirits", Some((70, 100)), &["Map has #% increased chance to contain Azmeri Spirits"]),
    tablet("exile_chance", ANY_TABLET, "Chance of rogue exiles", Some((70, 100)), &["Map has #% increased chance to contain Rogue Exiles"]),
    tablet("circle_chance", ANY_TABLET, "Chance of a summoning circle", Some((70, 100)), &["Map has #% increased chance to contain a Summoning Circle"]),

    tablet("abyss_rewards", "Abyss", "Pits twice as likely to have rewards", None, &["Abyss Pits in Map are twice as likely to have Rewards"]),
    tablet("abyss_currency", "Abyss", "Chance of desecrated currency", Some((20, 30)), &["#% increased chance for Desecrated Currency from Abysses in Map"]),
    tablet("abyss_four", "Abyss", "Chance of four extra Abysses", Some((20, 40)), &["Map has #% chance to contain four additional Abysses"]),
    tablet("abyss_one", "Abyss", "Extra Abyss", None, &["Map contains an additional Abyss"]),
    tablet("abyss_depths", "Abyss", "Chance of an Abyssal Depths", Some((10, 20)), &["Abysses in Map have #% increased chance to lead to an Abyssal Depths"]),
    tablet("abyss_monsters", "Abyss", "More monsters from Abysses", Some((20, 30)), &["Abysses in Map spawn #% increased Monsters"]),
    tablet("abyss_rares", "Abyss", "Extra rare monsters from Abysses", None, &["# additional Rare Monsters are spawned from Abysses in Map"]),
    tablet("abyss_effectiveness", "Abyss", "Stronger monsters for each closed pit", Some((8, 12)), &["Abyssal Monsters have #% increased Effectiveness for each closed Pit, up to 100%"]),
    tablet("abyss_modifiers", "Abyss", "Chance of Abyssal modifiers on monsters", Some((20, 30)), &["#% increased chance for Abyssal monsters in Map to have Abyssal Modifiers"]),

    tablet("breach_wombgifts", "Breach", "Wombgifts found", Some((30, 60)), &["#% increased Quantity of Wombgifts found in Map"]),
    tablet("breach_wombgift_level", "Breach", "Chance of Wombgifts a level higher", Some((10, 30)), &["Wombgifts have #% chance to drop one Level higher in Map"]),
    tablet("breach_hiveblood", "Breach", "Hiveblood found", Some((30, 60)), &["#% increased Quantity of Hiveblood found in Map"]),
    tablet("breach_pack_size", "Breach", "Breach pack size", Some((5, 15)), &["Breaches in Map have #% increased Pack Size"]),
    tablet("breach_rares", "Breach", "Extra rare monsters when stabilised", None, &["Unstable Breaches in Map spawn an additional Rare Monster when Stabilised", "Unstable Breaches in Map spawn # additional Rare Monsters when Stabilised"]),
    tablet("breach_effectiveness", "Breach", "Stronger rare Breach monsters", Some((5, 20)), &["#% increased Effectiveness of Rare Breach Monsters in Map"]),
    tablet("breach_vruun", "Breach", "Chance of Vruun", Some((20, 50)), &["Unstable Breaches in Map have #% increased chance to contain Vruun, Marshal of Xesht"]),

    tablet("delirium_splinters", "Delirium", "Simulacrum splinters", Some((15, 30)), &["#% increased Stack size of Simulacrum Splinters found in Map"]),
    tablet("delirium_pack_size", "Delirium", "Delirium pack size", Some((15, 30)), &["Delirium Monsters in Map have #% increased Pack Size"]),
    tablet("delirium_players", "Delirium", "More deliriousness", Some((15, 30)), &["Delirium Fog in Map applies #% increased Deliriousness to Players"]),
    tablet("delirium_mirrors", "Delirium", "Fracturing mirrors", Some((15, 30)), &["Delirium Fog in Map spawns #% increased Fracturing Mirrors"]),
    // The trade site's list has no space in it; whatever the game shows, it is found.
    tablet("delirium_shards", "Delirium", "Mirror shards", Some((12, 26)), &["Delirium Fog in Map spawns #% increased Mirror Shards", "Delirium Fog in Map spawns #% increased MirrorShards"]),
    tablet("delirium_bosses", "Delirium", "Chance of unique bosses", Some((15, 30)), &["Delirium Encounters in Map are #% more likely to spawn Unique Bosses"]),
    tablet("delirium_slower", "Delirium", "Fog dissipates slower", Some((20, 30)), &["Delirium Fog in Map dissipates #% slower"]),
    tablet("delirium_seconds", "Delirium", "Fog lasts longer (seconds)", Some((6, 12)), &["Delirium Fog in Map lasts # additional seconds before dissipating"]),
    tablet("delirium_pause", "Delirium", "Rare kills pause the timer (seconds)", Some((3, 5)), &["Slaying Rare Monsters in Map pauses the Delirium Mirror Timer for # seconds"]),

    tablet("expedition_remnant", "Expedition", "Chance of an extra Verisium Remnant", Some((30, 40)), &["Expeditions have +#% Surpassing chance to contain an additional Verisium Remnant"]),
    tablet("expedition_verisium", "Expedition", "Verisium dropped", Some((15, 25)), &["Monsters from Verisium Remnants drop #% increased Verisium"]),
    tablet("expedition_logbooks", "Expedition", "Logbooks dropped", Some((15, 25)), &["#% increased Quantity of Expedition Logbooks dropped by Runic Monsters in Map"]),
    tablet("expedition_markers", "Expedition", "More runic monster markers", Some((15, 25)), &["Map contains #% increased number of Runic Monster Markers"]),
    tablet("expedition_duplicate", "Expedition", "Chance to duplicate runic monsters", Some((30, 40)), &["Expeditions have +#% Surpassing chance to Duplicate Runic Monsters in Map"]),
    tablet("expedition_runic", "Expedition", "Chance of an extra runic modifier", Some((25, 35)), &["Verisium Remnants have +#% chance to add an additional Runic Modifier in Map"]),
    tablet("expedition_rarity", "Expedition", "Expedition monster rarity", Some((15, 25)), &["#% increased Expedition Monster Rarity in Map"]),
    tablet("expedition_first", "Expedition", "First runic monsters are rare", None, &["The first unearthed Runic Monster will be a Rare Monster in Map", "The first # unearthed Runic Monsters will be Rare Monsters in Map"]),
    tablet("expedition_boss", "Expedition", "Extra boss encased in ice", None, &["Expeditions contain 1 Additional Boss encased in ice in Map"]),
    tablet("expedition_sentries", "Expedition", "Extra Verisium sentries", None, &["Expeditions contain 1 Additional Verisium Sentry in Map", "Expeditions contain # Additional Verisium Sentries in Map"]),
    tablet("expedition_strongboxes", "Expedition", "Buried strongboxes", None, &["Expeditions contain 1 buried Strongbox in Map", "Expeditions contain # buried Strongboxes in Map"]),
    tablet("expedition_relics", "Expedition", "Vaal relics", None, &["Expeditions contain 1 Vaal Relic in Map", "Expeditions contain # Vaal Relics in Map"]),
    tablet("expedition_area", "Expedition", "Larger explosions", Some((5, 10)), &["#% increased Expedition Explosive Area of Effect in Map"]),

    tablet("boss_waystones", "Overseer", "Waystones from map bosses", Some((18, 30)), &["#% increased Quantity of Waystones dropped by Map Bosses"]),
    tablet("boss_quantity", "Overseer", "Items from map bosses", Some((13, 20)), &["#% increased Quantity of Items dropped by Map Bosses"]),
    tablet("boss_rarity", "Overseer", "Item rarity from map bosses", Some((35, 60)), &["#% increased Rarity of Items dropped by Map Bosses"]),
    tablet("boss_experience", "Overseer", "Experience from map bosses", Some((40, 80)), &["Map Bosses grant #% increased Experience"]),

    tablet("ritual_omens", "Ritual", "Chance of omens", Some((35, 70)), &["Ritual Favours in Map have #% increased chance to be Omens"]),
    tablet("ritual_tribute", "Ritual", "Tribute from sacrifices", Some((18, 30)), &["Monsters Sacrificed at Ritual Altars in Map grant #% increased Tribute"]),
    tablet("ritual_rerolls", "Ritual", "Extra rerolls", None, &["Ritual Altars in Map allow rerolling Favours an additional time", "Ritual Altars in Map allow rerolling Favours # additional times"]),
    tablet("ritual_reroll_cost", "Ritual", "Cheaper rerolls", Some((20, 30)), &["Rerolling Favours at Ritual Altars in Map costs #% reduced Tribute"]),
    tablet("ritual_free_rerolls", "Ritual", "Chance of free rerolls", Some((3, 6)), &["Favours Rerolled at Ritual Altars in Map have #% chance to cost no Tribute"]),
    tablet("ritual_defer_cost", "Ritual", "Cheaper deferring", Some((20, 30)), &["Deferring Favours at Ritual Altars in Map costs #% reduced Tribute"]),
    tablet("ritual_sooner", "Ritual", "Deferred favours return sooner", Some((25, 40)), &["Favours Deferred at Ritual Altars in Map reappear #% sooner"]),
    tablet("ritual_magic", "Ritual", "Chance revived monsters are magic", Some((35, 70)), &["Revived Monsters from Ritual Altars in Map have #% increased chance to be Magic"]),
    tablet("ritual_rare", "Ritual", "Chance revived monsters are rare", Some((25, 40)), &["Revived Monsters from Ritual Altars in Map have #% increased chance to be Rare"]),

    tablet("temple_crystal", "Temple", "Chance of an extra crystal", Some((5, 10)), &["#% chance to gain an additional Crystal from Vaal Beacons in Map"]),
    tablet("temple_unique", "Temple", "Chance of a Vaal Beacon unique monster", Some((10, 25)), &["#% chance to add a Vaal Beacon Unique Monster to the Map"]),
    tablet("temple_chests", "Temple", "Chance of rare Vaal Beacon chests", Some((30, 60)), &["#% increased chance Vaal Beacon Chests are Rare in Map"]),
    tablet("temple_pack_size", "Temple", "Vaal Beacon pack size", Some((10, 30)), &["#% increased Pack Size for Monsters around Vaal Beacons in Map"]),
    // One always there, or a chance of one: two modifiers to the game, the
    // same wish to the player.
    tablet("temple_packs", "Temple", "Extra packs around Vaal Beacons", None, &["# extra pack of Monsters around Vaal Beacons in Map", "#% chance for an extra packs of Monsters around Vaal Beacons in Map"]),
    tablet("temple_monsters", "Temple", "Chance of more monsters from Vaal Beacons", Some((25, 50)), &["#% increased chance Vaal Beacons summon additional Monsters in Map"]),
];

/// The rest of a tablet's tooltip, which no modifier may be known by.
const ON_TABLETS: &[&str] = &[
    "Abyss Tablet",
    "Breach Tablet",
    "Delirium Tablet",
    "Expedition Tablet",
    "Irradiated Tablet",
    "Overseer Tablet",
    "Ritual Tablet",
    "Temple Tablet",
    "Item Level: 80",
    "Adds Abysses to a Map",
    "Adds an Otherworldy Breach to a Map",
    "Adds a Mirror of Delirium to a Map",
    "Adds a Kalguuran Expedition to a Map",
    "Adds Irradiated to a Map",
    "Empowers the Map Boss of a Map",
    "Adds Ritual Altars to a Map",
    "Adds Vaal Beacons to a Map",
    "10 uses remaining",
    "Can be used in a personal Map Device to add modifiers to a Map.",
    "Corrupted",
    "Unidentified",
];

/// What to look for in a tab of tablets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tablets {
    /// The [`TABLETS`] looked for; none: every kind.
    pub kinds: BTreeSet<String>,
    /// The least maps it must still last; 0: any.
    pub uses: u32,
    /// The [`TABLET_MODS`] ticked, by id, each with the least of it (0 where
    /// it has no number to choose).
    pub least: BTreeMap<String, u32>,
    /// A tablet needs every one of them, not just one.
    pub all: bool,
}

impl Tablets {
    /// Whether a modifier is one the kinds looked for can have. One that
    /// isn't is neither shown nor searched for, and keeps its tick for when
    /// its tablet is looked for again.
    pub fn offers(&self, m: &TabletMod) -> bool {
        m.group == ANY_TABLET || self.kinds.is_empty() || self.kinds.contains(m.group)
    }
}

/// How much the search is shortened, from not at all on: the first that
/// fits [`LIMIT`] is used.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Squeeze {
    /// Two whole words or more: no rare waystone's name has them.
    Words,
    /// Any run of at least this many characters.
    Bits(usize),
}

const SQUEEZES: [Squeeze; 3] = [
    Squeeze::Words,
    Squeeze::Bits(6),
    // No shorter: four characters ("ed c") turn up in a rare's name or by
    // chance across two words of another line.
    Squeeze::Bits(5),
];

/// The search text for waystones; empty when nothing is asked for. It can
/// come out longer than [`LIMIT`], which the caller must say.
pub fn waystones(ask: &Waystones, avoid: &[String], want: &[String]) -> String {
    let avoid: &[String] = if ask.leave_out { avoid } else { &[] };
    let want: &[String] = if ask.must_have { want } else { &[] };
    fitting(|squeeze| {
        let mut parts = Vec::new();
        if ask.tier > 0 {
            parts.push(tier(ask.tier));
        }
        for (bonus, least) in ask.least.iter().filter(|(_, least)| **least > 0) {
            let name = match squeeze {
                Squeeze::Words => bonus.label().to_lowercase(),
                Squeeze::Bits(_) => bonus.short().to_owned(),
            };
            // `.*` for the plus sign, and whatever else GGG puts there.
            parts.push(format!("{name}:.*{}%", at_least(*least)));
        }
        let wanted = names(want, squeeze);
        if !wanted.is_empty() {
            parts.push(wanted.join("|"));
        }
        let avoided = names(avoid, squeeze);
        // "None of these" alone is true of everything else in a mixed tab.
        if !avoided.is_empty() && parts.is_empty() {
            parts.push("waystone".to_owned());
        }
        if !avoided.is_empty() {
            parts.push(format!("!{}", avoided.join("|")));
        }
        quoted(&parts)
    })
}

/// The search text for gear; empty when nothing is ticked.
pub fn gear_search(ask: &Gear) -> String {
    fitting(|squeeze| {
        // In the window's order, whatever order they are kept in.
        let mods: Vec<String> = GEAR
            .iter()
            .filter_map(|m| Some((m, *ask.least.get(m.id)?)))
            .map(|(m, least)| {
                let after = match squeeze {
                    Squeeze::Words => m.line.trim_start_matches('#').to_lowercase(),
                    Squeeze::Bits(_) => m.short.to_owned(),
                };
                format!("{}{after}", at_least(least))
            })
            .collect();
        match ask.all {
            true => quoted(&mods),
            false if mods.is_empty() => String::new(),
            false => quoted(&[mods.join("|")]),
        }
    })
}

/// The search text for tablets; empty when nothing is asked for.
pub fn tablets(ask: &Tablets) -> String {
    fitting(|squeeze| {
        let mut parts = Vec::new();
        let kinds: Vec<String> = TABLETS
            .iter()
            .filter(|kind| ask.kinds.contains(**kind))
            .map(|kind| kind.to_lowercase())
            .collect();
        // "Tablet" is always asked for: the short words that tell one tablet
        // modifier from another say nothing of what else is in the tab.
        match kinds.as_slice() {
            [] => parts.push("tablet".to_owned()),
            [one] => parts.push(format!("{one} tablet")),
            _ => parts.push(format!("({}) tablet", kinds.join("|"))),
        }
        if ask.uses > 1 {
            parts.push(format!("{} uses rem", at_least(ask.uses)));
        }
        let mods: Vec<String> = TABLET_MODS
            .iter()
            .filter(|m| ask.offers(m))
            .filter_map(|m| Some(tablet_mod(m, *ask.least.get(m.id)?, squeeze)))
            .collect();
        match ask.all {
            true => parts.extend(mods),
            false if mods.is_empty() => {}
            false => parts.push(mods.join("|")),
        }
        if parts.len() == 1 && kinds.is_empty() {
            return String::new();
        }
        quoted(&parts)
    })
}

/// A pattern for one tablet modifier: the shortest words that are in each of
/// its wordings and in no other modifier's, and its number if only a higher
/// roll will do.
fn tablet_mod(m: &TabletMod, least: u32, squeeze: Squeeze) -> String {
    let lower =
        |lines: &[&str]| -> Vec<String> { lines.iter().map(|l| l.to_lowercase()).collect() };
    let own = lower(m.lines);
    let others: Vec<String> = TABLET_MODS
        .iter()
        .filter(|other| other.id != m.id)
        .flat_map(|other| lower(other.lines))
        .chain(lower(ON_TABLETS))
        .collect();
    let first = own.first().map_or("", String::as_str);
    let shortest = |squeeze| {
        runs(first, squeeze)
            .into_iter()
            .filter(|run| own.iter().all(|line| line.contains(run.as_str())))
            .filter(|run| !others.iter().any(|line| line.contains(run.as_str())))
            .min_by_key(String::len)
    };
    let run = shortest(squeeze)
        // "Verisium Sentry" and "Verisium Sentries" share no two whole words
        // that are theirs alone.
        .or_else(|| shortest(Squeeze::Bits(6)))
        // "Monsters have 12% increased Effectiveness" is the end of what an
        // Abyss tablet says of Abyssal Monsters: only where it starts tells
        // them apart. (`^` is a line's start in the box: devilcatpoe.com's
        // searches for 1.0 use it so.)
        .unwrap_or_else(|| {
            let start = parts(first).into_iter().next().unwrap_or_default();
            format!("^{start}")
        });
    // The lowest roll or less is every roll: no number to spell out.
    if m.rolls.is_none_or(|(lowest, _)| least <= lowest) {
        return run;
    }
    let number = match m.percent() {
        true => format!("{}%", at_least(least)),
        false => at_least(least),
    };
    // The words may stand on either side of the number.
    match (first.find('#'), first.find(run.trim_start_matches('^'))) {
        (Some(number_at), Some(run_at)) if run_at < number_at => format!("{run}.*{number}"),
        _ => format!("{number}.*{run}"),
    }
}

/// How long a search is, as the game's box counts it.
pub fn length(search: &str) -> usize {
    search.chars().count()
}

/// The least squeezed text that fits, or the most squeezed.
fn fitting(build: impl Fn(Squeeze) -> String) -> String {
    let mut text = String::new();
    for squeeze in SQUEEZES {
        text = build(squeeze);
        if length(&text) <= LIMIT {
            break;
        }
    }
    text
}

fn quoted(parts: &[String]) -> String {
    let parts: Vec<String> = parts.iter().map(|p| format!("\"{p}\"")).collect();
    parts.join(" ")
}

/// `Waystone (Tier 15)` of this tier or a higher one.
fn tier(least: u32) -> String {
    let least = least.min(TOP_TIER);
    let ones = |from: u32, to: u32| match from == to {
        true => from.to_string(),
        false => format!("[{from}-{to}]"),
    };
    let teens = format!("1{}", ones(least.max(10) - 10, TOP_TIER - 10));
    match least {
        0..10 => format!(r"tier ({}|{teens})\)", ones(least.max(1), 9)),
        _ => format!(r"tier {teens}\)"),
    }
}

/// A pattern for whole numbers from `least` up (to 999). It isn't told
/// where the number starts, which is no matter: a longer number ending in
/// one big enough is bigger still.
fn at_least(least: u32) -> String {
    let least = least.clamp(1, 999);
    let digits: Vec<u32> = least
        .to_string()
        .chars()
        .filter_map(|c| c.to_digit(10))
        .collect();
    let class = |from: u32| match from {
        0 => r"\d".to_owned(),
        9 => "9".to_owned(),
        _ => format!("[{from}-9]"),
    };
    // 45 is 4[5-9] or [5-9]\d. 40 is [4-9]\d alone: after its last digit
    // that isn't 0 come any.
    let last = digits.iter().rposition(|d| *d != 0).unwrap_or(0);
    let mut kinds: Vec<String> = Vec::new();
    for at in (0..=last).rev() {
        let from = if at == last {
            digits[at]
        } else {
            digits[at] + 1
        };
        if from > 9 {
            continue;
        }
        let before: String = digits[..at].iter().map(u32::to_string).collect();
        let after = r"\d".repeat(digits.len() - at - 1);
        kinds.push(format!("{before}{}{after}", class(from)));
    }
    if digits.len() < 3 {
        kinds.push(r"\d".repeat(digits.len() + 1));
    }
    match kinds.as_slice() {
        [one] => one.clone(),
        _ => format!("({})", kinds.join("|")),
    }
}

/// Words that name each of these mods and no other mod, fewest first: a
/// run that several of them share stands for them all.
fn names(mods: &[String], squeeze: Squeeze) -> Vec<String> {
    let lower = |s: &str| s.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut left: Vec<String> = Vec::new();
    for m in mods {
        match in_header(m) {
            Some(name) if !out.iter().any(|o| o == name) => out.push(name.to_owned()),
            Some(_) => {}
            None => left.push(lower(m)),
        }
    }
    let others: Vec<String> = MODS
        .iter()
        .filter(|m| !mods.iter().any(|marked| same(marked, m)))
        .chain(ALWAYS_THERE)
        .map(|m| lower(m))
        .collect();
    while let Some(first) = left.first().cloned() {
        let covered = |run: &str| left.iter().filter(|m| m.contains(run)).count();
        let best = runs(&first, squeeze)
            .into_iter()
            .filter(|run| !others.iter().any(|o| o.contains(run)))
            // The first of the best: `min_by_key` keeps the earliest.
            .min_by_key(|run| (std::cmp::Reverse(covered(run)), run.len()));
        // All of its words are in another mod too: its longest part, which
        // then takes that mod along.
        let name = best.unwrap_or_else(|| {
            parts(&first)
                .into_iter()
                .max_by_key(|p| p.len())
                .unwrap_or_default()
        });
        left.retain(|m| *m != first && (name.is_empty() || !m.contains(&name)));
        if !name.is_empty() {
            out.push(name);
        }
    }
    out
}

/// "Map has #% increased number of Rare Monsters" and its like aren't
/// written among a waystone's mods: they are sums in its header.
fn in_header(template: &str) -> Option<&'static str> {
    const HEADER: [(&str, &str); 3] = [
        (
            "Map has #% increased number of Rare Monsters",
            "rare monsters:",
        ),
        ("Map has #% increased Magic Monsters", "magic monsters:"),
        ("Map has #% increased Monster Rarity", "monster rarity:"),
    ];
    HEADER
        .iter()
        .find(|(line, _)| same(line, template))
        .map(|(_, name)| *name)
}

/// A mod's text between its numbers. Only letters, spaces and commas: the
/// rest would have to be escaped, or (a line break) can't be matched.
fn parts(lower: &str) -> Vec<String> {
    lower
        .split(|c: char| !(c.is_ascii_lowercase() || c == ' ' || c == ','))
        .map(|p| p.trim_matches([' ', ',']).to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The runs of a mod's text that may name it.
fn runs(lower: &str, squeeze: Squeeze) -> Vec<String> {
    let mut out = Vec::new();
    for part in parts(lower) {
        match squeeze {
            Squeeze::Words => {
                let words: Vec<&str> = part.split(' ').collect();
                for from in 0..words.len() {
                    for to in from + 2..=words.len() {
                        out.push(words[from..to].join(" "));
                    }
                }
            }
            Squeeze::Bits(least) => {
                // ASCII only (see `parts`), so bytes are characters.
                for from in 0..part.len() {
                    for to in from + least..=part.len() {
                        let run = &part[from..to];
                        if run.trim() == run {
                            out.push(run.to_owned());
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waystone::{AVOID, WANT};

    fn owned(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Whether the game's box, as the guides describe it, lights an item.
    fn lights(search: &str, item: &str) -> bool {
        assert!(!search.is_empty());
        search
            .split('"')
            .filter(|p| !p.trim().is_empty())
            .all(|part| {
                let (not, pattern) = match part.strip_prefix('!') {
                    Some(rest) => (true, rest),
                    None => (false, part),
                };
                let re = regex::Regex::new(&format!("(?im){pattern}")).unwrap();
                re.is_match(item) != not
            })
    }

    fn fixture(name: &str) -> String {
        let path = format!("{}/../../fixtures/items/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(path).unwrap()
    }

    fn waystone(rarity: u32, mods: &[&str]) -> String {
        format!(
            "Blasted Control\nWaystone (Tier 15)\nRevives Available: 0\nPack Size: +20%\n\
             Item Rarity: +{rarity}%\nMonster Rarity: +32%\nWaystone Drop Chance: +90%\n\
             Item Level: 79\n{}\nCan be used in a Map Device, allowing you to enter a Map. \
             Waystones can only be used once.\nCorrupted",
            mods.join("\n").replace('#', "24")
        )
    }

    fn only(bonus: Bonus, least: u32) -> Waystones {
        Waystones {
            tier: 0,
            least: BTreeMap::from([(bonus, least)]),
            leave_out: false,
            must_have: false,
        }
    }

    #[test]
    fn a_number_from_the_least_up_matches_and_no_smaller_one() {
        for least in 1..=999 {
            let re = regex::Regex::new(&format!("^a:.*{}%$", at_least(least))).unwrap();
            for n in 1..=999 {
                assert_eq!(re.is_match(&format!("a: +{n}%")), n >= least, "{least} {n}");
            }
        }
    }

    #[test]
    fn at_least_40_item_rarity_is_chess_example() {
        let search = waystones(&only(Bonus::ItemRarity, 40), &[], &[]);
        assert_eq!(search, r#""item rarity:.*([4-9]\d|\d\d\d)%""#);
        assert!(!lights(&search, &waystone(39, &[])));
        assert!(lights(&search, &waystone(40, &[])));
        assert!(lights(&search, &waystone(104, &[])));
        // Its Monster Rarity (32%) is another line; so is 17% on a real one.
        assert!(!lights(
            &search,
            &fixture("ee2_rare_map_fake_all_props.txt")
        ));
    }

    #[test]
    fn a_bonus_is_told_from_the_others_short_or_long() {
        let real = fixture("ee2_rare_map_fake_all_props.txt");
        for (bonus, has) in [
            (Bonus::ItemRarity, 17),
            (Bonus::PackSize, 20),
            (Bonus::MonsterRarity, 32),
            (Bonus::MonsterEffectiveness, 45),
            (Bonus::DropChance, 90),
        ] {
            assert!(lights(&waystones(&only(bonus, has), &[], &[]), &real));
            assert!(!lights(&waystones(&only(bonus, has + 1), &[], &[]), &real));
            let short = |least| format!("\"{}:.*{}%\"", bonus.short(), at_least(least));
            assert!(lights(&short(has), &real));
            assert!(!lights(&short(has + 1), &real), "{bonus:?}");
        }
    }

    #[test]
    fn a_tier_and_higher() {
        for least in 1..=TOP_TIER {
            let ask = Waystones {
                tier: least,
                least: BTreeMap::new(),
                leave_out: false,
                must_have: false,
            };
            let search = waystones(&ask, &[], &[]);
            for t in 1..=TOP_TIER {
                let item = format!("Waystone (Tier {t})\nItem Level: 80");
                assert_eq!(lights(&search, &item), t >= least, "{search} {t}");
            }
        }
    }

    /// Any one mod avoided leaves out the maps with it and no others, at
    /// every length of search.
    #[test]
    fn each_mod_is_told_from_every_other() {
        for squeeze in SQUEEZES {
            for m in MODS {
                let name = names(&owned(&[m]), squeeze);
                assert_eq!(name.len(), 1, "{m}");
                let search = format!("\"{}\"", name[0]);
                for other in MODS {
                    assert_eq!(
                        lights(&search, &waystone(50, &[other])),
                        m == other,
                        "{search} for {m:?} on {other:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_default_marks_leave_out_what_they_name() {
        let ask = Waystones::default();
        let search = waystones(&ask, &owned(AVOID), &owned(WANT));
        assert!(length(&search) <= LIMIT, "{search}");
        for m in MODS {
            let avoided = AVOID.contains(m);
            assert_eq!(lights(&search, &waystone(60, &[m])), !avoided, "{m}");
        }
        // Both kinds of the curse go by the words they share.
        assert_eq!(search.matches("temporal").count(), 1, "{search}");
    }

    #[test]
    fn every_mod_avoided_still_says_what_it_can() {
        let all = owned(MODS);
        let search = waystones(&Waystones::default(), &all, &[]);
        for m in MODS {
            assert!(!lights(&search, &waystone(60, &[m])), "{m}");
        }
        // 20 of them fit: far more than a build avoids.
        let half = waystones(&Waystones::default(), &all[..20], &[]);
        assert!(length(&half) <= LIMIT, "{} {half}", length(&half));
        for (i, m) in MODS.iter().enumerate() {
            assert_eq!(lights(&half, &waystone(60, &[m])), i >= 20, "{half} {m}");
        }
    }

    #[test]
    fn avoiding_alone_lights_only_waystones() {
        let ask = Waystones {
            least: BTreeMap::new(),
            ..Waystones::default()
        };
        let search = waystones(&ask, &owned(AVOID), &[]);
        assert!(lights(&search, &waystone(5, &[])));
        assert!(!lights(&search, "Ruby Ring\n+30% to Cold Resistance"));
        assert_eq!(waystones(&ask, &[], &[]), "", "nothing asked for");
    }

    #[test]
    fn a_wanted_mod_must_be_there() {
        let ask = Waystones {
            must_have: true,
            leave_out: false,
            least: BTreeMap::new(),
            tier: 0,
        };
        let want = owned(&[WANT[0], "Monsters are Armoured"]);
        let search = waystones(&ask, &[], &want);
        // More rare monsters is a line of the header, not a mod's.
        assert!(lights(&search, &fixture("ee2_rare_map.txt")));
        assert!(lights(&search, &waystone(5, &["Monsters are Armoured"])));
        assert!(!lights(&search, &waystone(5, &["Monsters are Evasive"])));
    }

    #[test]
    fn every_line_is_one_the_game_writes() {
        let index = crate::stats::index();
        for line in MODS.iter().copied().chain(GEAR.iter().map(|g| g.line)) {
            // By its wording, not its stat's name: "less" is the "more"
            // stat's other way round.
            assert!(
                index.lookup(line).next().is_some(),
                "{line:?} isn't in stats.ndjson"
            );
        }
    }

    /// Each gear mod's short text finds its own line, and among the other
    /// gear mods offered no other.
    #[test]
    fn a_gear_mod_is_told_from_the_others_short_or_long() {
        for g in GEAR {
            let full = gear_search(&Gear {
                least: BTreeMap::from([(g.id.to_owned(), 20)]),
                all: false,
            });
            let short = format!("\"{}{}\"", at_least(20), g.short);
            for other in GEAR {
                let on = |n: &str| format!("Test Coil\n{}", other.line.replace('#', n));
                for search in [&full, &short] {
                    assert_eq!(lights(search, &on("25")), g.id == other.id, "{search}");
                    assert!(!lights(search, &on("19")), "{search}");
                }
            }
        }
    }

    #[test]
    fn any_or_all_of_the_gear_mods() {
        let ring = "Ruby Ring\n+80 to maximum Life\n+30% to Cold Resistance";
        let mut ask = Gear {
            least: BTreeMap::from([("life".to_owned(), 70), ("fire".to_owned(), 20)]),
            all: false,
        };
        assert!(lights(&gear_search(&ask), ring));
        ask.all = true;
        assert!(!lights(&gear_search(&ask), ring));
        ask.least = BTreeMap::from([("life".to_owned(), 70), ("cold".to_owned(), 30)]);
        assert!(lights(&gear_search(&ask), ring));
        // One from a newer version of the app, or none: no search at all.
        ask.least = BTreeMap::from([("not_known".to_owned(), 1)]);
        assert_eq!(gear_search(&ask), "");
        ask.all = false;
        assert_eq!(gear_search(&ask), "");
    }

    #[test]
    fn boots_with_30_movement_speed() {
        let search = gear_search(&Gear::default());
        assert_eq!(search, r#""([3-9]\d|\d\d\d)% increased movement speed""#);
        assert!(lights(&search, "Boots\n30% increased Movement Speed"));
        assert!(!lights(&search, "Boots\n25% increased Movement Speed"));
    }

    #[test]
    fn a_long_gear_list_is_shortened_to_fit() {
        let ask = Gear {
            least: GEAR
                .iter()
                .take(8)
                .map(|g| (g.id.to_owned(), g.usual))
                .collect(),
            all: false,
        };
        let search = gear_search(&ask);
        assert!(length(&search) <= LIMIT, "{} {search}", length(&search));
    }

    /// A tablet as its tooltip shows it, with one modifier's line.
    fn tablet_with(kind: &str, line: &str) -> String {
        format!(
            "Planar Challenge\n{kind} Tablet\nItem Level: 80\nAdds Ritual Altars to a Map\n\
             7 uses remaining\n{line}\n\
             Can be used in a personal Map Device to add modifiers to a Map."
        )
    }

    fn tablets_with(mods: &[(&str, u32)]) -> Tablets {
        Tablets {
            least: mods.iter().map(|(id, n)| ((*id).to_owned(), *n)).collect(),
            ..Tablets::default()
        }
    }

    /// At every length of search, in every wording the game has for it.
    #[test]
    fn each_tablet_mod_is_told_from_every_other() {
        for squeeze in SQUEEZES {
            for m in TABLET_MODS {
                let run = tablet_mod(m, 0, squeeze);
                assert!(run.len() >= 5, "{}: {run:?}", m.id);
                let search = format!("\"{run}\"");
                assert!(!lights(&search, &tablet_with("Ritual", "")), "{search}");
                for line in m.lines {
                    let item = tablet_with("Ritual", &line.replace('#', "33"));
                    assert!(lights(&search, &item), "{search} on {line:?}");
                }
                // All the others on one tablet: quicker than one by one.
                let others: Vec<&str> = TABLET_MODS
                    .iter()
                    .filter(|other| other.id != m.id)
                    .flat_map(|other| other.lines.iter().copied())
                    .collect();
                let item = tablet_with("Ritual", &others.join("\n").replace('#', "33"));
                assert!(!lights(&search, &item), "{search} for {}", m.id);
            }
        }
    }

    #[test]
    fn a_tablet_mods_least_roll_is_held_to() {
        for m in TABLET_MODS {
            let Some((lowest, highest)) = m.rolls else {
                continue;
            };
            for squeeze in SQUEEZES {
                for least in [lowest + 1, highest] {
                    let search = format!("\"{}\"", tablet_mod(m, least, squeeze));
                    for n in [lowest, least - 1, least, highest] {
                        let line = m.lines[0].replace('#', &n.to_string());
                        assert_eq!(
                            lights(&search, &tablet_with("Ritual", &line)),
                            n >= least,
                            "{search} on {line:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tablets_by_kind_and_uses_left() {
        let mut ask = Tablets::default();
        assert_eq!(tablets(&ask), "", "nothing asked for");
        ask.kinds.insert("Breach".into());
        assert_eq!(tablets(&ask), r#""breach tablet""#);
        ask.kinds.insert("Ritual".into());
        let search = tablets(&ask);
        for kind in TABLETS {
            let wanted = ["Breach", "Ritual"].contains(kind);
            assert_eq!(lights(&search, &tablet_with(kind, "")), wanted, "{kind}");
        }
        ask.uses = 7;
        assert!(lights(&tablets(&ask), &tablet_with("Ritual", "")));
        ask.uses = 8;
        assert!(!lights(&tablets(&ask), &tablet_with("Ritual", "")));
        let new = tablet_with("Ritual", "").replace("7 uses", "10 uses");
        assert!(lights(&tablets(&ask), &new));
    }

    #[test]
    fn any_or_all_of_the_tablet_mods() {
        let one = tablet_with("Ritual", "6% increased Pack Size in Map");
        let both = tablet_with(
            "Ritual",
            "6% increased Pack Size in Map\nMap has 31% increased number of Rare Monsters",
        );
        let mut ask = tablets_with(&[("pack_size", 6), ("rare_monsters", 30)]);
        assert!(lights(&tablets(&ask), &one));
        ask.all = true;
        assert!(!lights(&tablets(&ask), &one));
        assert!(lights(&tablets(&ask), &both));
        // One from a newer version of the app: not searched for.
        assert_eq!(tablets(&tablets_with(&[("not_known", 1)])), "");
    }

    /// A Breach modifier's tick says nothing once only Ritual tablets are
    /// looked for: its row isn't on screen to be taken off.
    #[test]
    fn a_mod_of_a_tablet_not_looked_for_is_left_out() {
        let mut ask = tablets_with(&[("breach_hiveblood", 0), ("pack_size", 0)]);
        assert!(tablets(&ask).contains("hiveblood"));
        ask.kinds.insert("Ritual".into());
        let search = tablets(&ask);
        assert!(!search.contains("hiveblood"), "{search}");
        assert!(search.contains("size in"), "{search}");
    }

    #[test]
    fn a_long_tablet_list_is_shortened_to_fit() {
        let ask = Tablets {
            least: TABLET_MODS
                .iter()
                .take(16)
                .map(|m| (m.id.to_owned(), 0))
                .collect(),
            ..Tablets::default()
        };
        let search = tablets(&ask);
        assert!(length(&search) <= LIMIT, "{} {search}", length(&search));
    }

    #[test]
    fn the_tablet_list_holds_together() {
        let index = crate::stats::index();
        let site = fixture("../http/lists/stats-recorded.json");
        let mut ids = BTreeSet::new();
        for m in TABLET_MODS {
            assert!(ids.insert(m.id), "{} twice", m.id);
            assert!(
                m.group == ANY_TABLET || TABLETS.contains(&m.group),
                "{}",
                m.id
            );
            // EE2's list lacks one that the trade site's own has.
            assert!(
                m.lines.iter().any(|l| index.lookup(l).next().is_some()
                    || site.contains(&format!("\"text\":\"{l}\""))),
                "{:?} isn't a line of the game's",
                m.lines
            );
        }
        let names: BTreeSet<String> = TABLETS.iter().map(|k| format!("{k} Tablet")).collect();
        for name in &names {
            let quoted = format!("\"name\": \"{name}\"");
            assert!(crate::data::ITEMS_NDJSON.contains(&quoted), "{name}");
        }
    }
}
