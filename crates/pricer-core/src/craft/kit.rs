//! Everything the simulator needs, loaded once: the game's data, its stat
//! descriptions ready to show, Craft of Exile's pools and weights, and an
//! index of the mods by id (a base's pool is looked up by it).

use std::collections::HashMap;

use super::coe::CoeData;
use super::desc::Descriptions;
use super::pool::{self, Entry};
use super::session::Session;
use super::{BaseDef, CraftData, ModDef};
use crate::item::ParsedItem;

pub struct Kit {
    pub data: CraftData,
    pub descriptions: Descriptions,
    pub coe: CoeData,
    /// Uniques' mods (Path of Building's list; empty without it).
    pub uniques: Vec<super::uniques::UniqueDef>,
    index: HashMap<String, usize>,
}

/// A base's pool, by place in [`Kit::data`]'s mods, with the weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pool {
    ids: Vec<(usize, u32)>,
    /// Craft of Exile's mods for the base that the game's files don't have
    /// as prefixes or suffixes (corruption and essence mods, say).
    pub missing: usize,
}

impl Pool {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

impl Kit {
    pub fn new(data: CraftData, coe: CoeData) -> Kit {
        let index = data
            .mods
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id.clone(), i))
            .collect();
        Kit {
            descriptions: Descriptions::new(data.descriptions.clone()),
            data,
            coe,
            uniques: Vec::new(),
            index,
        }
    }

    pub fn pool(&self, base: &BaseDef) -> Pool {
        let (entries, missing) = pool::pool_for(&self.data, &self.coe, base);
        Pool {
            ids: entries
                .iter()
                .filter_map(|e| Some((*self.index.get(&e.m.id)?, e.weight)))
                .collect(),
            missing,
        }
    }

    /// The game's mod with this id.
    pub fn find(&self, id: &str) -> Option<&ModDef> {
        self.data.mods.get(*self.index.get(id)?)
    }

    /// The pool's entries, to hand to the session.
    pub fn entries(&self, pool: &Pool) -> Vec<Entry<'_>> {
        pool.ids
            .iter()
            .map(|&(i, weight)| Entry {
                m: &self.data.mods[i],
                weight,
                tags: self.coe.tags_of(&self.data.mods[i].id),
            })
            .collect()
    }

    /// A session on a checked item, and its base's pool.
    pub fn open(&self, item: &ParsedItem) -> Result<(Session, Pool), String> {
        let (craft, base) =
            super::item::from_parsed(item, &self.data, &self.coe, &self.descriptions)?;
        let pool = self.pool(base);
        Ok((Session::new(craft, base.clone()), pool))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft::orbs::Rarity;
    use crate::craft::{Affix, StatRange, desc};

    /// An item of `base` as the game copies it, with these implicit lines
    /// and modifiers of the advisor's test kit.
    fn copy(base: &str, implicit: &str, prefixes: &[&str], suffixes: &[&str]) -> ParsedItem {
        let mut text = format!(
            "Item Class: Amulets\nRarity: Rare\nDoom Idol\n{base}\n--------\nItem Level: 80\n\
             --------\n{{ Implicit Modifier }}\n{implicit}\n--------\n"
        );
        for (side, names) in [("Prefix", prefixes), ("Suffix", suffixes)] {
            for name in names {
                let words = match *name {
                    "Life1" => "to maximum Life",
                    "Mana1" => "to maximum Mana",
                    "Thorns1" => "Thorns",
                    "Light1" => "increased Light Radius",
                    "Regen1" => "Life Regeneration",
                    "Chaos1" => "to Chaos Resistance",
                    _ => "Life gained on Kill",
                };
                text += &format!("{{ {side} Modifier \"{name}\" (Tier: 1) }}\n+15 {words}\n");
            }
        }
        crate::parse::parse(&text).expect("parses")
    }

    fn amulets(base: &str) -> Kit {
        let all = [
            "Life1", "Mana1", "Thorns1", "Light1", "Regen1", "Chaos1", "Kill1",
        ];
        let mut kit = crate::craft::advisor::tests::kit(&all.map(|m| (m, 100)));
        kit.data.bases[0].name = base.into();
        kit
    }

    /// A friend's craft (2026-12-27): with "-1 Prefix Modifier allowed" an
    /// amulet with two prefixes and three suffixes is full, and the advisor
    /// still said to use a Greater Exalted Orb on it.
    #[test]
    fn an_item_that_allows_a_prefix_less_is_full_with_five_modifiers() {
        use crate::craft::orbs::{Orb, OrbKind, Tier};
        let exalted = Orb::new(OrbKind::Exalted, Tier::Normal);
        let kit = amulets("Lament Amulet");
        let less = "-1 Prefix Modifier allowed (implicit)";
        let suffixes = ["Light1", "Regen1", "Chaos1"];
        let full = copy("Lament Amulet", less, &["Life1", "Mana1"], &suffixes);
        let (s, pool) = kit.open(&full).unwrap();
        assert_eq!(s.item.mods.len(), 5);
        assert_eq!(
            s.item.refuses(exalted, &kit.data).as_deref(),
            Some("The item has no room for another modifier")
        );
        // A prefix may go, and then there is room for one again.
        let (s, _) = kit
            .open(&copy("Lament Amulet", less, &["Life1"], &suffixes))
            .unwrap();
        assert_eq!(s.item.refuses(exalted, &kit.data), None);
        // Nor is it what the advisor says to do.
        let costs = crate::craft::advisor::tests::costs(&[("Exalted Orb", 0.001)]);
        let bench = crate::craft::advisor::Bench::new(&kit, &s, &pool);
        let (full, _) = kit.open(&full).unwrap();
        let market = Default::default();
        let tried = |s: &Session| {
            crate::craft::advisor::advise(&bench, s, &costs, &market, 100.0, 1, &|| false)
                .unwrap()
                .crafts
                .len()
        };
        assert_eq!(tried(&full), 0);
        assert!(tried(&s) > 0, "only the full one has nothing to do");
    }

    /// The same change to the other side, and one that gives room. A base the
    /// app has never heard of goes by its own lines.
    #[test]
    fn suffixes_and_added_room_count_too() {
        let kit = amulets("Some New Amulet");
        let slots = |implicit: &str| {
            let (s, _) = kit
                .open(&copy("Some New Amulet", implicit, &["Life1"], &["Light1"]))
                .unwrap();
            [Affix::Prefix, Affix::Suffix].map(|a| s.item.slots(a))
        };
        assert_eq!(slots("+10 to maximum Life (implicit)"), [3, 3]);
        assert_eq!(slots("-1 Suffix Modifier allowed (implicit)"), [3, 2]);
        assert_eq!(
            slots("+2 Prefix Modifiers allowed (implicit)\n-2 Suffix Modifiers allowed (implicit)"),
            [5, 1]
        );
    }

    #[test]
    fn a_checked_magic_ring_opens_with_its_mod_matched() {
        let strength = |id: &str, name: &str, level, min, max| ModDef {
            id: id.into(),
            name: name.into(),
            affix: Affix::Suffix,
            level,
            families: vec!["Strength".into()],
            stats: vec![StatRange {
                id: "additional_strength".into(),
                min,
                max,
            }],
            enchant: false,
        };
        let data = CraftData {
            mods: vec![
                strength("Strength1", "of the Brute", 1, 5, 8),
                strength("Strength2", "of the Wrestler", 11, 9, 12),
            ],
            bases: vec![BaseDef {
                id: "Metadata/Items/Rings/Ring1".into(),
                name: "Iron Ring".into(),
                class: "Rings".into(),
                drop_level: 1,
            }],
            descriptions: desc::parse(
                "description\n\t1 additional_strength\n\t1\n\t\t# \"{0:+d} to Strength\"\n",
                |_| true,
            ),
            orb_levels: vec![],
            omens: vec![],
            essences: vec![],
            currencies: vec![],
            blood: Default::default(),
        };
        let mut coe = CoeData::default();
        coe.base_class
            .insert("Metadata/Items/Rings/Ring1".into(), 7);
        coe.class_mods.insert(
            7,
            vec![
                ("Strength1".into(), 1000),
                ("Strength2".into(), 1000),
                ("Corrupted9".into(), 5),
            ],
        );
        let kit = Kit::new(data, coe);
        let item = crate::parse::parse(
            "Item Class: Rings\nRarity: Magic\nIron Ring of the Wrestler\n--------\n\
             Item Level: 40\n--------\n\
             { Suffix Modifier \"of the Wrestler\" (Tier: 1) }\n+11 to Strength\n",
        )
        .unwrap();
        let (session, pool) = kit.open(&item).unwrap();
        assert_eq!(pool.missing, 1);
        assert_eq!(kit.entries(&pool).len(), 2);
        assert_eq!(kit.find("Strength2").unwrap().name, "of the Wrestler");
        assert_eq!(session.item.rarity, Rarity::Magic);
        assert_eq!(session.item.item_level, 40);
        let m = &session.item.mods[0];
        assert_eq!(
            (m.id.as_deref(), m.values.as_slice()),
            (Some("Strength2"), &[11][..])
        );
    }
}
