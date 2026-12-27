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

/// "Claws can be Dual Wielded with another Claw, but cannot be combined with
/// other equipped items in the off hand"; "Spears cannot be Dual Wielded";
/// "you cannot Dual Wield two Sceptres". Nothing beside anything is a flail:
/// the game has none yet (`pricer_core::items::NOT_IN_GAME`).
#[test]
#[ignore = "needs a clone of PathOfBuilding-PoE2 (POE2_PRICER_POB_DIR)"]
fn only_hands_the_game_allows_are_offered() {
    let held = ["Shield", "Buckler", "Focus", "Sceptre"];
    assert_eq!(beside("Crude Claw"), ["Claw"]);
    assert_eq!(beside("Hardwood Spear"), held);
    let dagger = beside("Glass Shank");
    assert!(dagger.iter().any(|k| k == "Dagger") && dagger.iter().any(|k| k == "One Hand Sword"));
    for not in ["Claw", "Flail", "Spear"] {
        assert!(!dagger.iter().any(|k| k == not), "{not} beside a dagger");
    }
    assert_eq!(beside("Rattling Sceptre"), ["Shield", "Buckler", "Focus"]);
}

/// The game has no flails yet (Ches, 2026-12-27), though PoB's data has 13:
/// none is a base PoB lists, makes or can put in a hand.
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
