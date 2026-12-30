//! What the game lets be put together, where Path of Building lets more
//! through: PoB is a calculator and leaves some of these to the player, but
//! the app tells people what to buy and socket, so it has to know them (the
//! audit of 2026-12-27). The rules are the game's own words, from its
//! keyword texts (PoB's `Data/KeywordPopups.lua`), quoted at each test.
//!
//! All need a clone of PoB's source (`POE2_PRICER_POB_DIR`):
//! `cargo build -p pricer-app`, then `--ignored`.

use super::audit_optimizer::{Player, ask};
use pricer_core::optimize::OptimizeRequest;
use pricer_core::pob::Change;
use std::collections::BTreeMap;

/// The kinds of item the Trader offers for the off hand beside `main`.
fn beside(main: &str) -> Vec<String> {
    let mut p = Player::new(|x| x);
    // In both weapon sets: which one the window shows follows the skill.
    for slot in ["Weapon 1", "Weapon 1 Swap"] {
        p.wears(
            slot,
            &format!("Rarity: RARE\nTest Edge\n{main}\nImplicits: 0\n+30 to maximum Life\n"),
        );
    }
    let info = p.calc.trader(None, None).unwrap();
    let slot = info.slots.iter().find(|s| s.slot == "Weapon 2").unwrap();
    slot.hand.clone().expect("an off hand").kinds
}

/// "Spears cannot be Dual Wielded"; "you cannot Dual Wield two Sceptres".
/// Nothing beside anything is a flail, a claw or an axe: the game has none yet (`pricer_core::items::NOT_IN_GAME`).
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn only_hands_the_game_allows_are_offered() {
    let held = ["Shield", "Buckler", "Focus", "Sceptre"];
    assert_eq!(beside("Hardwood Spear"), held);
    let dagger = beside("Glass Shank");
    assert!(dagger.iter().any(|k| k == "Dagger") && dagger.iter().any(|k| k == "One Hand Sword"));
    for not in ["Claw", "Flail", "One Hand Axe", "Spear"] {
        assert!(!dagger.iter().any(|k| k == not), "{not} beside a dagger");
    }
    assert_eq!(beside("Rattling Sceptre"), ["Shield", "Buckler", "Focus"]);
}

/// The game has no flails, claws or axes yet (Ches, 2026-12-27), though PoB's
/// data has 13 of each: none is a base PoB lists, makes or can put in a hand.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn pob_offers_no_base_the_game_doesnt_have() {
    let mut p = Player::new(|x| x);
    for kind in pricer_core::items::NOT_IN_GAME {
        let db = p.calc.item_db("base", "", Some(kind)).unwrap();
        assert!(db.items.is_empty(), "{:?}", db.items);
        assert!(!db.types.iter().any(|t| t == kind), "{:?}", db.types);
    }
    // The rest is all there.
    let spears = p.calc.item_db("base", "", Some("Spear")).unwrap();
    assert!(spears.items.len() > 20, "{}", spears.items.len());
}

/// The categories of every support there is for a skill, by name.
type Categories = BTreeMap<String, Vec<String>>;

fn categories(info: &pricer_core::gems::GemsInfo) -> Categories {
    let split = |f: &Option<String>| -> Vec<String> {
        f.iter()
            .flat_map(|f| f.split(", "))
            .map(str::to_owned)
            .collect()
    };
    info.candidates
        .iter()
        .map(|c| (c.name.clone(), split(&c.family)))
        .collect()
}

/// A skill takes one support of a Category, and a support can have more than
/// one: Burst Nova is both "Additional Projectiles" and "Nova Projectiles".
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_support_of_two_categories_replaces_what_it_cant_be_beside() {
    let mut p = Player::new(|x| x);
    let at = p.uses("Spark", &[]);
    let all = categories(&p.calc.gems(Some(at), None).unwrap());
    assert_eq!(all["Multishot I"], ["Additional Projectiles"]);
    assert_eq!(
        all["Burst Nova"],
        ["Additional Projectiles", "Nova Projectiles"]
    );

    // One in the way: only in its place.
    let at = p.uses("Spark", &["Loyalty", "Multishot I"]);
    let info = p.calc.gems(Some(at), None).unwrap();
    let worn = info.supports.iter().find(|s| s.name == "Multishot I");
    let nova = info.candidates.iter().find(|c| c.name == "Burst Nova");
    let places: Vec<_> = nova.unwrap().tries.iter().map(|t| t.target).collect();
    assert_eq!(places, [worn.unwrap().index]);

    // Two in the way: no one place would do.
    let at = p.uses("Spark", &["Multishot I", "Nova Projectiles"]);
    let info = p.calc.gems(Some(at), None).unwrap();
    assert!(!info.candidates.iter().any(|c| c.name == "Burst Nova"));
}

/// The same of what the optimizer advises, for every pair of supports.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn the_optimizer_never_advises_two_supports_of_a_category() {
    for (skill, supports) in [
        ("Comet", &["Loyalty", "Magnified Area I"][..]),
        ("Fireball", &["Loyalty", "Magnified Area I", "Multishot I"]),
        ("Spark", &["Loyalty", "Unleash", "Multishot I"]),
    ] {
        let mut p = Player::new(|x| x);
        let at = p.uses(skill, &[]);
        let all = categories(&p.calc.gems(Some(at), None).unwrap());
        let at = p.uses(skill, supports);
        let req = OptimizeRequest {
            gems: true,
            ..ask(&[])
        };
        let advice = p.calc.optimize(&req, Some(at), &mut |_| {}).unwrap();
        for c in advice.changes() {
            p.does(&c);
        }
        let after = p.calc.gems(Some(at), None).unwrap();
        let names: Vec<&str> = after.supports.iter().map(|s| s.name.as_str()).collect();
        println!("{skill}: {names:?}");
        for (i, a) in names.iter().enumerate() {
            for b in &names[..i] {
                let both: Vec<_> = all[*a].iter().filter(|f| all[*b].contains(f)).collect();
                assert!(both.is_empty(), "{a} and {b} are both {both:?}");
            }
        }
    }
}

/// "The number of Kalguuran Support Gems you can use is limited by your
/// character level": 2 from level 17, 6 from level 80.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn no_more_kalguuran_supports_than_the_level_allows() {
    let offered = |level: u32| -> Vec<String> {
        let mut p = Player::new(|x| x.replacen("level=\"90\"", &format!("level=\"{level}\""), 1));
        // Two in use, the most a level 30 character can have.
        p.uses("Fireball", &["Scouring Flame"]);
        p.uses("Rolling Slam", &["Fist Of Kalguur"]);
        let at = p.uses("Boneshatter", &[]);
        let info = p.calc.gems(Some(at), None).unwrap();
        assert!(info.candidates.len() > 20);
        info.candidates
            .iter()
            .filter(|c| pricer_core::kalguuran::is_support(&c.name))
            .map(|c| c.name.clone())
            .collect()
    };
    let high = offered(90);
    assert!(high.iter().any(|n| n == "Runic Infusion"), "{high:?}");
    let low = offered(30);
    assert!(low.is_empty(), "a third at level 30: {low:?}");
}

/// "You cannot use multiple copies of the exact same [...] Supports that
/// grant global benefits to persistent reservation Skills": Clarity I on one
/// Herald can't be on another too, while Clarity II, another gem, can.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_support_that_helps_you_all_the_time_is_offered_once() {
    let mut p = Player::new(|x| x);
    p.uses("Herald of Ash", &["Clarity I"]);
    let at = p.uses("Herald of Ice", &["Vitality I"]);
    let info = p.calc.gems(Some(at), None).unwrap();
    let offered = |name: &str| info.candidates.iter().any(|c| c.name == name);
    assert!(offered("Clarity II") && offered("Precision I"));
    assert!(!offered("Clarity I"), "Herald of Ash has it already");
}

/// Some rings and amulets change how many modifiers fit: a Gloam Ring has
/// "-1 Prefix Modifier allowed" and "+1 Suffix Modifier allowed". A rare the
/// optimizer makes up on one has to be one that can exist, and may use the
/// room there is.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_made_up_rare_has_the_modifiers_its_base_allows() {
    use pricer_core::craft::orbs::Allowed;
    let mut roomier = 0;
    for goal in ["damage", "defence"] {
        let mut p = Player::new(|x| x);
        let req = OptimizeRequest {
            goal: goal.into(),
            items: false,
            rares: true,
            rares_from: pricer_core::optimize::RareSource::Craft,
            ..ask(&["Ring 1", "Ring 2"])
        };
        let advice = p.calc.optimize(&req, None, &mut |_| {}).unwrap();
        for rare in advice.moves.iter().filter_map(|m| m.rare.as_ref()) {
            let count = |kind| rare.mods.iter().filter(|m| m.kind == kind).count() as i32;
            let allowed = Allowed::of_base(&rare.base);
            let (pre, suf) = (count("prefix"), count("suffix"));
            println!(
                "{goal}: {} {allowed:?}: {pre} prefixes, {suf} suffixes",
                rare.base
            );
            assert!(pre <= 3 + allowed.prefixes && suf <= 3 + allowed.suffixes);
            roomier += i32::from(pre > 3 || suf > 3);
        }
    }
    // Attack damage on a ring is all prefixes, resistances all suffixes: five
    // of one kind beat three of each.
    assert!(
        roomier > 0,
        "none uses the room of a Penumbra or Tenebrous Ring"
    );
}

/// Half way through a list of buys a build can have what neither its start
/// nor its end does: the new support is in, and the one of its Category it
/// can't be beside isn't out yet. PoB works such a build out all the same,
/// so the facts have to say so ("Next five buys" goes by them).
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_build_the_game_doesnt_allow_is_told() {
    let mut p = Player::new(|x| x.replacen("level=\"90\"", "level=\"30\"", 1));
    let told = |p: &mut Player| p.calc.checkup(None).unwrap().forbidden;
    p.uses("Spark", &["Multishot I", "Scouring Flame"]);
    p.uses("Herald of Ash", &["Clarity I"]);
    p.uses("Herald of Ice", &["Clarity II"]);
    p.uses("Rolling Slam", &["Fist Of Kalguur"]);
    assert_eq!(told(&mut p), Vec::<String>::new());
    p.uses("Fireball", &["Multishot I", "Burst Nova"]);
    let one = told(&mut p);
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(one[0].contains("Fireball") && one[0].contains("Burst Nova"));
    p.uses("Boneshatter", &["Runic Infusion"]);
    p.uses("Herald of Thunder", &["Clarity I"]);
    let three = told(&mut p);
    assert_eq!(three.len(), 3, "{three:?}");
}

/// Claude proposed a change without being told that the character is too low
/// in level for it: Path of Building warns of attributes, not of levels.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn an_item_or_gem_above_the_characters_level_is_told() {
    use pricer_core::checkup::not_allowed;
    let mut p = Player::new(|x| x.replacen("level=\"90\"", "level=\"30\"", 1));
    let before = p.calc.checkup(None).unwrap();
    p.wears(
        "Helmet",
        "Rarity: RARE\nTest Crown\nGrand Visage\nImplicits: 0\n+30 to maximum Life\n",
    );
    let after = p.calc.checkup(None).unwrap();
    let told = not_allowed(&before, &after);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("Test Crown needs level "), "{told:?}");
    let before = after;
    p.uses("Spark", &[]);
    let gem = p.groups();
    p.does(&Change::Gem {
        group: gem,
        gem: 1,
        level: Some(20),
        quality: None,
        enabled: None,
    });
    let told = not_allowed(&before, &p.calc.checkup(None).unwrap());
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with("Spark at level 20 needs level "),
        "{told:?}"
    );
    // What isn't too high isn't told of.
    p.does(&Change::Level { level: 90 });
    assert_eq!(
        not_allowed(&before, &p.calc.checkup(None).unwrap()),
        Vec::<String>::new()
    );
}

/// A weapon with one socket, and Astrid's Creativity ("Limited to: 1") in it.
fn with_astrids(name: &str, base: &str) -> String {
    format!(
        "Rarity: RARE\n{name}\n{base}\nSockets: S\nRune: Astrid's Creativity\nImplicits: 0\n\
         +30 to maximum Life\n"
    )
}

/// The game counts a limited rune over both weapon sets: a player bought a
/// dagger with a second Astrid's Creativity on the agent's advice, and the
/// weapon of the other set stopped working (issue 413, 2026-12-29). Path of
/// Building looks at one weapon set at a time and says nothing.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_limited_rune_in_each_weapon_set_is_told() {
    use pricer_core::checkup::not_allowed;
    let mut p = Player::new(|x| x);
    let plain = "Rarity: RARE\nPlain Edge\nGlass Shank\nImplicits: 0\n+30 to maximum Life\n";
    p.wears("Weapon 1", plain);
    p.wears("Weapon 1 Swap", &with_astrids("Other Edge", "Glass Shank"));
    let before = p.calc.checkup(None).unwrap();

    // The Items window greys the rune out for the first set's weapon.
    let runes = p.calc.item_runes(plain, None).unwrap().runes;
    let astrids = runes.iter().find(|r| r.name == "Astrid's Creativity");
    assert_eq!(astrids.unwrap().elsewhere, Some(1));

    p.wears("Weapon 1", &with_astrids("New Edge", "Glass Shank"));
    let after = p.calc.checkup(None).unwrap();
    let told = not_allowed(&before, &after);
    assert_eq!(told, after.over_limits);
    assert_eq!(told.len(), 1, "{told:?}");
    for word in ["Astrid's Creativity", "New Edge", "Other Edge"] {
        assert!(told[0].contains(word), "{word}: {told:?}");
    }

    // One weapon held in both sets is one rune, not two.
    p.wears("Weapon 1", &with_astrids("Other Edge", "Glass Shank"));
    let one = p.calc.checkup(None).unwrap();
    assert_eq!(not_allowed(&before, &one), Vec::<String>::new());
}

/// What is offered for sale is held to the same: the Trader says that a
/// listing's rune is one too many, and copies none onto a listing that the
/// other set's weapon already has; the optimizer doesn't buy such a listing,
/// though without the other weapon it does.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_listing_with_a_limited_rune_of_the_other_set_is_told_and_not_bought() {
    use crate::pob_calc::RareListings;
    use pricer_core::trader::{Augments, SearchOptions};
    let mut p = Player::new(|x| x);
    let plain = "Rarity: RARE\nPlain Edge\nGlass Shank\nSockets: S\nImplicits: 0\n\
                 +30 to maximum Life\n";
    // The same weapon in both sets.
    let mine = with_astrids("My Edge", "Glass Shank");
    p.wears("Weapon 1", &mine);
    p.wears("Weapon 1 Swap", &mine);
    let options = SearchOptions {
        augments: Augments::CopyCurrent,
        ..crate::trader::options(&pricer_core::Config::default(), None)
    };
    let sold = with_astrids("Sold Edge", "Glass Shank");
    let score = |p: &mut Player, item: &str| {
        p.calc
            .trade_score("Weapon 1", &[item.to_owned()], &options, None, None)
            .unwrap()
            .remove(0)
    };
    let one = score(&mut p, &sold);
    assert!(one.error.is_none(), "{one:?}");
    let told = |s: &pricer_core::trader::Score| {
        s.lines
            .first()
            .is_some_and(|l| !l.good && l.text.contains("already wear Astrid's Creativity"))
    };
    assert!(told(&one), "{:?}", one.lines);
    let two = score(&mut p, plain);
    assert!(two.error.is_none() && !told(&two), "{two:?}");
    assert!(!two.text.unwrap().contains("Astrid's"));

    // A far better dagger, with the rune in it.
    let at = p.uses("Viper Strike", &[]);
    let listing: pricer_core::trade::FetchResult = serde_json::from_value(serde_json::json!({
        "id": "sold",
        "listing": {
            "account": { "name": "seller" },
            "price": { "amount": 1.0, "currency": "exalted", "type": "~price" },
        },
        "item": {
            "name": "Sold Edge", "typeLine": "Glass Shank", "baseType": "Glass Shank",
            "rarity": "Rare", "ilvl": 80, "identified": true,
            "sockets": [{ "group": 0, "type": "rune" }],
            // (A listing names no rune: PoB knows it by its line.)
            "runeMods": ["Can have 1 additional Crafted Modifier"],
            "explicitMods": ["Adds 100 to 200 Physical Damage"],
        },
    }))
    .unwrap();
    let req = OptimizeRequest {
        items: false,
        rares: true,
        rares_from: pricer_core::optimize::RareSource::Trade,
        ..ask(&["Weapon 1"])
    };
    let bought = |p: &mut Player| {
        let mut search = |_: &serde_json::Value, _: Option<f64>| {
            Ok(RareListings {
                listings: vec![(listing.clone(), Some(1.0))],
                url: "https://example.invalid/search".into(),
            })
        };
        let info = p
            .calc
            .optimize_with(&req, Some(at), &mut |_| {}, Some(&mut search))
            .unwrap();
        println!("{:#?} {:?}", info.moves, info.notes);
        info.moves.len()
    };
    assert_eq!(bought(&mut p), 0);
    p.wears("Weapon 1 Swap", plain);
    p.wears("Weapon 1", plain);
    assert_eq!(bought(&mut p), 1);
}

/// "You can Socket 2 additional copies of each Lineage Support Gem, in
/// different Skills" (Solus Ipse): a second and a third may be had then.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn an_item_can_allow_more_copies_of_a_lineage_support() {
    let mut p = Player::new(|x| x);
    let free = |p: &mut Player, at| {
        let info = p.calc.gems(Some(at), None).unwrap();
        let augury = info.candidates.iter().find(|c| c.name == "Uhtred's Augury");
        augury.expect("a support for it").used_by.is_none()
    };
    p.uses("Fireball", &["Uhtred's Augury"]);
    let spark = p.uses("Spark", &[]);
    assert!(!free(&mut p, spark), "one is all there is");
    p.wears(
        "Helmet",
        "Rarity: RARE\nTest Crown\nGrand Visage\nImplicits: 0\n\
         You can Socket an additional copy of each Lineage Support Gem, in different Skills\n",
    );
    assert!(free(&mut p, spark), "the crown allows another");
    p.uses("Arc", &["Uhtred's Augury"]);
    assert!(!free(&mut p, spark), "and no third");
}

/// "Most methods of item crafting and modification cannot be used on
/// Sanctified items": no Artificer's Orb or quality is asked for on one.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_sanctified_item_isnt_worked_on() {
    let mut p = Player::new(|x| x);
    let done = |p: &mut Player, last: &str| {
        let text = format!(
            "Rarity: RARE\nTest Crown\nGrand Visage\nImplicits: 0\n+30 to maximum Life\n{last}"
        );
        p.wears("Helmet", &text);
        let facts = p.calc.checkup(None).unwrap();
        let helmet = facts.slots.iter().find(|s| s.slot == "Helmet").unwrap();
        helmet.corrupted
    };
    assert!(!done(&mut p, ""));
    assert!(done(&mut p, "Corrupted\n"));
    assert!(done(&mut p, "Sanctified\n"));
}

/// "Bejewelled items have one or more Jewel Sockets and cannot gain Augment
/// Sockets": the Items window offered every rune for one, and made a new one
/// with three rune sockets. Any other new base starts with what the game
/// gives it without a Vaal Orb.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn the_items_window_puts_no_rune_in_a_bejewelled_sword() {
    use pricer_core::pob::NewItem;
    let mut p = Player::new(|x| x);
    let mut made = |name: &str| {
        let add = Change::AddItem {
            item: NewItem::Base { name: name.into() },
            wear: false,
            slot: None,
            active: false,
        };
        p.does(&add);
        let items = p.calc.items(None).unwrap().items;
        let new = |raw: &str| raw.starts_with("Rarity: NORMAL") && raw.contains(name);
        let item = items.iter().find(|i| new(&i.raw)).unwrap().raw.clone();
        let runes = p.calc.item_runes(&item, None).unwrap();
        (
            pricer_core::pob_items::sockets(&item).len(),
            runes.runes.len(),
            runes.socket_limit,
        )
    };
    assert_eq!(made("Twilight Longsword"), (0, 0, 0));
    let (sockets, runes, limit) = made("Corroded Longsword");
    assert!(
        sockets == 2 && runes > 20 && limit >= 2,
        "{sockets} {limit}"
    );
    assert_eq!(made("Glass Shank").0, 1);
    assert_eq!(made("Ruby Ring").0, 0);
}

/// One of the clone's data files, run, and what it returns.
fn pob_data(lua: &mlua::Lua, file: &str) -> mlua::Value {
    let dir = std::env::var("POE2_PRICER_POB_DIR").expect("POE2_PRICER_POB_DIR");
    let path = std::path::Path::new(&dir).join("src/Data").join(file);
    let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    lua.load(source).set_name(file).eval().unwrap()
}

/// `pricer_core::item_rules` against every base in PoB's data, which a patch
/// reaches first: which hold runes, which are Bejewelled, which change how
/// many modifiers fit. When this fails on a new PoB, the game (or its data)
/// changed: put `item_rules` right, and every screen is.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn the_item_rules_agree_with_every_base_pob_has() {
    use pricer_core::item_rules::{self, Allowed};
    let dir = std::env::var("POE2_PRICER_POB_DIR").expect("POE2_PRICER_POB_DIR");
    let lua = mlua::Lua::new();
    let bases = lua.create_table().unwrap();
    for file in std::fs::read_dir(std::path::Path::new(&dir).join("src/Data/Bases")).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        let mlua::Value::Function(fill) = pob_data(&lua, &format!("Bases/{name}")) else {
            panic!("{name} returns no function");
        };
        fill.call::<()>(&bases).unwrap();
    }
    let (mut seen, mut bejewelled, mut changed) = (0, 0, 0);
    let mut names: BTreeMap<String, (u32, Vec<u32>)> = BTreeMap::new();
    let mut wrong = Vec::new();
    for pair in bases.pairs::<String, mlua::Table>() {
        let base = pair.unwrap().1;
        let name: String = base.get("name").unwrap();
        let kind: String = base.get("type").unwrap();
        let implicit: Option<String> = base.get("implicit").unwrap();
        let implicit = implicit.unwrap_or_default();
        let limit: Option<u32> = base.get("socketLimit").unwrap();
        let tags: Option<mlua::Table> = base.get("tags").unwrap();
        let two_handed =
            tags.is_some_and(|t| t.get::<Option<bool>>("twohand").unwrap() == Some(true));
        seen += 1;
        // PoB gives a Bejewelled sword a limit too; the game's words don't.
        let own = implicit.lines().any(|l| l == "Bejewelled");
        bejewelled += u32::from(own);
        let expected = match limit {
            Some(_) if own => 0,
            Some(_) if two_handed || kind == "Body Armour" => 2,
            Some(_) => 1,
            None => 0,
        };
        let ours = item_rules::rune_sockets(&kind, &name, implicit.lines());
        if ours != expected {
            wrong.push(format!(
                "{name} ({kind}): {ours} rune sockets, not {expected}"
            ));
        }
        // By the name alone, as for a new base in the simulator: right for one
        // of the bases that share it (the game has two Montantes).
        let by_name = item_rules::rune_sockets(&kind, &name, []);
        let (told, real) = names.entry(name.clone()).or_insert((by_name, vec![]));
        assert_eq!(*told, by_name, "{name}");
        real.push(expected);
        let by_line = Allowed::of_lines(implicit.lines());
        changed += u32::from(by_line.is_some());
        if Allowed::of_base(&name) != by_line.unwrap_or_default() {
            wrong.push(format!(
                "{name}: {:?}, not {by_line:?}",
                Allowed::of_base(&name)
            ));
        }
    }
    for (name, (told, real)) in names {
        if !real.contains(&told) {
            wrong.push(format!("{name}: {told} by its name, not one of {real:?}"));
        }
    }
    println!("{seen} bases, {bejewelled} Bejewelled, {changed} with other room");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(seen > 1000 && bejewelled > 0 && changed > 0);
}

/// The two files copied out of PoB's runes for the Rust side
/// (`scripts/augment_limits.py`, `scripts/socket_bound.py`) say what PoB,
/// which the Lua side reads itself, says now. When this fails, run both.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn the_copies_of_pobs_rune_rules_are_up_to_date() {
    let lua = mlua::Lua::new();
    let mlua::Value::Table(runes) = pob_data(&lua, "ModRunes.lua") else {
        panic!("ModRunes.lua returns no table");
    };
    let bound: BTreeMap<String, Vec<String>> =
        serde_json::from_str(pricer_core::data::SOCKET_BOUND_JSON).unwrap();
    let (mut limited, mut wrong) = (0, Vec::new());
    for pair in runes.pairs::<String, mlua::Table>() {
        let (name, slots) = pair.unwrap();
        let (_, any) = slots
            .pairs::<String, mlua::Table>()
            .next()
            .unwrap()
            .unwrap();
        let limit: Option<u32> = any.get("limit").unwrap();
        let group: Option<String> = any.get("limitId").unwrap();
        let theirs = limit.map(|n| (group.unwrap_or_else(|| name.clone()), n));
        let ours = pricer_core::socketables::limit(&name).map(|l| (l.key.to_owned(), l.most));
        limited += u32::from(ours.is_some());
        let is_bound: Option<bool> = any.get("isSocketBound").unwrap();
        if ours != theirs || is_bound.unwrap_or(false) != bound.contains_key(&name) {
            wrong.push(format!(
                "{name}: {ours:?}, not {theirs:?}; bound {is_bound:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(limited > 100 && !bound.is_empty());
}

/// The Check-up sends a player short of an attribute to three kinds of gear:
/// each can roll it, and the belt it leaves out for two of them can't.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn attributes_roll_where_the_check_up_says() {
    let lua = mlua::Lua::new();
    let mlua::Value::Table(mods) = pob_data(&lua, "ModItem.lua") else {
        panic!("ModItem.lua returns no table");
    };
    let on = |attribute: &str| -> Vec<String> {
        let one: mlua::Table = mods.get(format!("{attribute}1")).unwrap();
        let keys: Vec<String> = one.get("weightKey").unwrap();
        let weights: Vec<f64> = one.get("weightVal").unwrap();
        let rolls = keys.into_iter().zip(weights).filter(|(_, w)| *w > 0.0);
        rolls.map(|(k, _)| k).collect()
    };
    for (attribute, kinds) in [
        ("Strength", ["ring", "amulet", "belt"]),
        ("Dexterity", ["ring", "amulet", "gloves"]),
        ("Intelligence", ["ring", "amulet", "helmet"]),
    ] {
        let rolls = on(attribute);
        assert!(
            kinds.iter().all(|k| rolls.iter().any(|r| r == k)),
            "{attribute}: {rolls:?}"
        );
        assert_eq!(rolls.iter().any(|r| r == "belt"), attribute == "Strength");
    }
}

/// Socket-bound runes "cannot be removed, replaced or extracted by any means":
/// with "Copy yours", the Trader scored a listing as if the player's own rune
/// could take such a one's place whenever PoB couldn't tell its name by its
/// numbers (Ches's friend paid 7 divines for an item to put his rune in,
/// 2026-12-30). Every one of those runes that its words tell, in each kind of
/// item, sold with numbers PoB doesn't know.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn a_listings_socket_bound_rune_is_never_replaced_by_the_players() {
    use pricer_core::pob_items::{set_sockets, sockets};
    use pricer_core::socketables::bound_by_line;
    use pricer_core::trader::{Augments, SearchOptions};
    let mut p = Player::new(|x| x);
    let options = SearchOptions {
        augments: Augments::CopyCurrent,
        ..crate::trader::options(&pricer_core::Config::default(), None)
    };
    let text = |base: &str, implicits: &[String]| {
        format!(
            "Rarity: RARE\nSold Thing\n{base}\nSockets: S S\nImplicits: {}\n{}\
             +30 to maximum Life\n",
            implicits.len(),
            implicits
                .iter()
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        )
    };
    let mut tried = 0;
    for (slot, base) in [
        ("Weapon 1", "Glass Shank"),
        ("Helmet", "Grand Visage"),
        ("Body Armour", "Vile Robe"),
        ("Gloves", "Stocky Mitts"),
        ("Boots", "Rawhide Boots"),
    ] {
        let runes = p.calc.item_runes(&text(base, &[]), None).unwrap().runes;
        // Two of the player's own, which can be copied onto anything.
        let mine = runes.iter().find(|r| !r.bound && r.limit.is_none());
        let mine = mine.unwrap().name.clone();
        let worn = set_sockets(&text(base, &[]), &[mine.clone(), mine.clone()]);
        let worn = p.calc.item_text(&worn).unwrap();
        p.wears(slot, &worn);
        let mut sold = Vec::new();
        for r in runes.iter().filter(|r| r.bound) {
            // Another number than the rune's own, as an item with a greater
            // effect of its augments shows.
            let line = r.lines.iter().find(|l| bound_by_line(l).is_some());
            let Some(line) = line else { continue };
            let line: String = line
                .chars()
                .map(|c| if c.is_ascii_digit() { '7' } else { c })
                .collect();
            sold.push((r.name.clone(), format!("{{enchant}}{{rune}}{line}")));
        }
        let items: Vec<String> = sold
            .iter()
            .map(|(_, line)| text(base, std::slice::from_ref(line)))
            .collect();
        let scores = p
            .calc
            .trade_score(slot, &items, &options, None, None)
            .unwrap();
        for ((name, line), score) in sold.iter().zip(scores) {
            assert!(score.error.is_none(), "{name}: {score:?}");
            let held = sockets(&score.text.unwrap());
            // (The same words can be of several, and then it's one of them.)
            let words = line.rsplit_once('}').unwrap().1;
            let names = bound_by_line(words).unwrap();
            assert!(
                held.iter().any(|h| names.contains(h.as_str())),
                "{name} ({line}) in {base} was replaced: {held:?}"
            );
            assert_eq!(held.len(), 2, "{name}: {held:?}");
            assert!(held.contains(&mine), "the other socket is free: {held:?}");
            assert_eq!(score.bound.len(), 1, "{name}: {:?}", score.bound);
            tried += 1;
        }
    }
    assert!(tried > 40, "{tried}");
}

/// "Remove" scores a listing without its runes, all but one that can't come
/// out; it used to score it with them all, as "Keep theirs" does. A listing
/// whose rune can be replaced has no warning, whatever is copied onto it.
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn removing_a_listings_runes_leaves_the_socket_bound_one() {
    use pricer_core::pob_items::sockets;
    use pricer_core::trader::{Augments, SearchOptions};
    let mut p = Player::new(|x| x);
    let sold = "Rarity: RARE\nSold Edge\nGlass Shank\nSockets: S S\nImplicits: 2\n\
                {enchant}{rune}16% increased Physical Damage\n\
                {enchant}{rune}Can have 1 additional Crafted Modifier\n+30 to maximum Life\n";
    let mut held = |augments| {
        let options = SearchOptions {
            augments,
            ..crate::trader::options(&pricer_core::Config::default(), None)
        };
        let score = p
            .calc
            .trade_score("Weapon 1", &[sold.to_owned()], &options, None, None)
            .unwrap()
            .remove(0);
        assert_eq!(score.bound, ["Astrid's Creativity"], "{score:?}");
        let mut held = sockets(&score.text.unwrap());
        held.sort();
        held
    };
    assert_eq!(held(Augments::Remove), ["Astrid's Creativity", "None"]);
    p.wears(
        "Weapon 1",
        &with_astrids("My Edge", "Glass Shank").replace("Astrid's Creativity", "Iron Rune"),
    );
    let options = SearchOptions {
        augments: Augments::CopyCurrent,
        ..crate::trader::options(&pricer_core::Config::default(), None)
    };
    let plain = "Rarity: RARE\nPlain Edge\nGlass Shank\nSockets: S\nImplicits: 1\n\
                 {enchant}{rune}14% increased Physical Damage\n+30 to maximum Life\n";
    let score = p
        .calc
        .trade_score("Weapon 1", &[plain.to_owned()], &options, None, None)
        .unwrap()
        .remove(0);
    assert!(score.bound.is_empty(), "{score:?}");
    assert_eq!(sockets(&score.text.unwrap()), ["Iron Rune"]);
}
