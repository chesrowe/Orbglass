//! Numbers put into words on the screens: `1 gem`, `3 gems`.
//!
//! Here and not in the windows that say them, so that they are tested on any
//! system, and so that two windows saying the same thing (the crafting
//! advisor and "Make an item") can't come to say it differently.

/// `1 socket`, `3 sockets`: for a word whose plural only adds an s.
pub fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What the build optimizer may do with the passive tree, from the points it
/// may spend and those it may refund and spend elsewhere (`swaps`). `used`:
/// the points the tree has now, when known.
pub fn points_and_swaps(points: u32, swaps: u32, used: Option<u32>) -> String {
    let spend = count(points as usize, "point");
    match (points, swaps) {
        (0, 0) => "nothing to spend or swap".to_owned(),
        (_, 0) => format!("{spend}, no swaps"),
        (0, r) => format!("swaps only, up to {r}"),
        (_, r) if used.is_some_and(|u| r >= u) => format!("{spend}, may swap all {r}"),
        (_, r) => format!("{spend}, may swap {r}"),
    }
}

/// How many currencies [`currencies_unpriced`] names before it only counts.
const NAMED: usize = 3;

/// Under a crafting window's advice: the currencies left out of it, by name
/// (Ches had to ask which the note meant while it only counted them,
/// 2026-12-29). Only the first few when there are many: the window lists them
/// all on hover.
pub fn currencies_unpriced(names: &[String]) -> String {
    let said = &names[..names.len().min(NAMED)];
    let more = match names.len() - said.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "Not suggested, because poe.ninja has no price: {}{more}.",
        said.join(", ")
    )
}

/// Under two builds compared: the numbers not listed.
pub fn same_stats(n: usize) -> String {
    let are = if n == 1 { "is" } else { "are" };
    format!("{} {are} the same.", count(n, "other stat"))
}

/// The hover of the long search's "Put in plan".
pub fn put_in_plan(changes: usize) -> String {
    let what = match changes {
        1 => "change".to_owned(),
        n => format!("{n} changes"),
    };
    format!(
        "Make its {what} in the build's plan to try it; save or discard the plan after. The \
         search goes on meanwhile"
    )
}

/// A rotation's note: Path of Building didn't answer for `n` of the
/// settings its steps are used under.
pub fn settings_unanswered(n: usize) -> String {
    // One setting may be that of many uses.
    let (are, them) = if n == 1 {
        ("wasn't", "it")
    } else {
        ("weren't", "them")
    };
    format!(
        "{} {are} worked out by Path of Building in time: uses under {them} count the closest settings' numbers.",
        count(n, "step setting")
    )
}

/// `1 enemy`, `3 enemies`.
pub fn enemies(n: usize) -> String {
    match n {
        1 => "1 enemy".to_owned(),
        n => format!("{n} enemies"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of these said "1 points", "1 currencies have", "Make its 1
    /// changes" and so on when there was one of what it counts.
    #[test]
    fn one_of_a_thing_is_no_plural() {
        assert_eq!(count(1, "gem"), "1 gem");
        assert_eq!(points_and_swaps(1, 0, None), "1 point, no swaps");
        assert_eq!(points_and_swaps(1, 8, Some(8)), "1 point, may swap all 8");
        assert_eq!(points_and_swaps(1, 8, Some(90)), "1 point, may swap 8");
        assert_eq!(
            currencies_unpriced(&["Chaos Orb".to_owned()]),
            "Not suggested, because poe.ninja has no price: Chaos Orb."
        );
        assert_eq!(same_stats(1), "1 other stat is the same.");
        assert_eq!(enemies(1), "1 enemy");
        assert!(settings_unanswered(1).starts_with("1 step setting wasn't worked out"));
        assert!(put_in_plan(1).starts_with("Make its change in the build's plan"));
    }

    #[test]
    fn more_or_none_of_a_thing_is() {
        assert_eq!(count(0, "gem"), "0 gems");
        assert_eq!(count(2, "gem"), "2 gems");
        assert_eq!(points_and_swaps(0, 0, None), "nothing to spend or swap");
        assert_eq!(points_and_swaps(0, 5, None), "swaps only, up to 5");
        assert_eq!(points_and_swaps(3, 5, None), "3 points, may swap 5");
        assert_eq!(
            currencies_unpriced(&["A", "B", "C", "D", "E"].map(String::from)),
            "Not suggested, because poe.ninja has no price: A, B, C and 2 more."
        );
        assert_eq!(same_stats(12), "12 other stats are the same.");
        assert_eq!(enemies(3), "3 enemies");
        assert!(settings_unanswered(2).starts_with("2 step settings weren't worked out"));
        assert!(put_in_plan(4).starts_with("Make its 4 changes in the build's plan"));
    }
}
