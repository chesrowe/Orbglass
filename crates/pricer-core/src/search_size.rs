//! How big a trade search is, as the trade site counts it, and a price
//! check's search made to fit.
//!
//! On 2026-12-30 the site began to refuse all but small searches from someone
//! who isn't signed in ("Query is too complex"). It publishes neither how it
//! counts nor the limit. The sums below were worked out by ExileWorth's
//! developer (github.com/wild-butterfly/ExileWorth, pull request 43) and held
//! against twelve searches of our own the same day: every one of up to 100
//! was taken, every one of 105 refused. They measured 50 that morning, so the
//! limit moves: [`VISITOR_LIMIT`] is where a check starts, and the site's own
//! answer goes before it (`pricer_net`'s `Pricer` remembers a lower one).
//!
//! Only *leaving out* is done here, in this order, and only as far as needed:
//!
//! 1. what the search says twice: a unique's name already says its rarity and
//!    its kind, a base says its kind, and an empty group of mods says nothing;
//! 2. "one listing per seller": the panel puts a seller's repeats together
//!    itself, so that costs a fetch or two at worst;
//! 3. mods, the least telling first. Never one the player chose
//!    ([`QueryPlan::by_hand`]), and never the last one.

use std::cmp::Reverse;

use serde_json::Value;

use crate::item::ModKind;
use crate::query::{QueryPlan, StatFilter};
use crate::trade::{TradeFilters, TradeRequest, TypeFilters};

/// The biggest search the site took from a visitor on 2026-12-30.
pub const VISITOR_LIMIT: u32 = 100;

/// Any search at all, and each group of mods, even an empty one.
const LARGE: u32 = 10;
/// Everything else that is counted: a name, a base, a mod, a filter, a
/// section of filters, and having filters at all.
const SMALL: u32 = 5;

/// What the site counts for a search (its JSON, `{"query": ...}`).
pub fn score(request: &Value) -> u32 {
    let query = &request["query"];
    let count = |v: &Value| match v {
        Value::Array(a) => u32::try_from(a.len()).unwrap_or(u32::MAX),
        Value::Object(o) => u32::try_from(o.len()).unwrap_or(u32::MAX),
        _ => 0,
    };
    let mut score = LARGE;
    for key in ["name", "type"] {
        if !query[key].is_null() {
            score += SMALL;
        }
    }
    for group in query["stats"].as_array().into_iter().flatten() {
        score += LARGE + SMALL * count(&group["filters"]);
    }
    if let Some(sections) = query["filters"].as_object().filter(|s| !s.is_empty()) {
        score += SMALL;
        for section in sections.values() {
            score += SMALL + SMALL * count(&section["filters"]);
        }
    }
    score
}

/// [`score`] of a request as it will be sent.
pub fn score_of(request: &TradeRequest) -> u32 {
    serde_json::to_value(request).map_or(0, |v| score(&v))
}

/// A price check's search, made to fit.
#[derive(Debug, Clone, PartialEq)]
pub struct Fitted {
    pub request: TradeRequest,
    pub score: u32,
    /// The lines of the mods left out (off in the plan now, too).
    pub left_out: Vec<String>,
}

impl QueryPlan {
    /// The plan's search in at most `most` points, or as near as leaving
    /// out can bring it. The mods it had to leave out are turned off in the
    /// plan, so the panel shows what was searched.
    pub fn fitted(&mut self, most: u32) -> Fitted {
        let mut left_out = Vec::new();
        loop {
            let (request, score) = self.trimmed(most);
            let next = (score > most).then(|| self.least_telling()).flatten();
            let Some(i) = next else {
                return Fitted {
                    request,
                    score,
                    left_out,
                };
            };
            self.stats[i].enabled = false;
            left_out.push(self.stats[i].text.clone());
        }
    }

    /// The request with every mod that is on, without what can go unnoticed
    /// (steps 1 and 2 above).
    fn trimmed(&self, most: u32) -> (TradeRequest, u32) {
        let mut request = self.to_request();
        let steps: [fn(&mut TradeRequest); 3] = [
            |r| r.query.stats.retain(|g| !g.filters.is_empty()),
            |r| {
                let named = r.query.name.is_some();
                let based = named || r.query.type_.is_some();
                let filters = &mut r.query.filters.type_filters;
                if let Some(section) = filters {
                    if based {
                        section.filters.category = None;
                    }
                    if named {
                        section.filters.rarity = None;
                    }
                    if section.filters == TypeFilters::default() {
                        *filters = None;
                    }
                }
            },
            |r| {
                let filters = &mut r.query.filters.trade_filters;
                if let Some(section) = filters {
                    section.filters.collapse = None;
                    if section.filters == TradeFilters::default() {
                        *filters = None;
                    }
                }
            },
        ];
        let mut score = score_of(&request);
        for step in steps {
            if score <= most {
                break;
            }
            step(&mut request);
            score = score_of(&request);
        }
        (request, score)
    }

    /// The mod that says least of the price, to be left out first. `None`:
    /// only one is left (without any, every item of the kind would match),
    /// or the player chose them.
    fn least_telling(&self) -> Option<usize> {
        if self.by_hand {
            return None;
        }
        let on = |s: &&StatFilter| s.enabled && s.searchable();
        if self.stats.iter().filter(on).count() < 2 {
            return None;
        }
        (0..self.stats.len())
            .filter(|&i| on(&&self.stats[i]))
            .min_by_key(|&i| {
                let s = &self.stats[i];
                // On a unique, a line without a number is nearly always one
                // that every copy has (some are matched as a 0).
                let rolled = s.option.is_some() || s.value.is_some_and(|v| v != 0.0);
                // In tenths, as only whole numbers can be put in order. A
                // mod without a rating is a middling one.
                let worth = s.worth.map_or(50, |w| (w * 10.0).round() as i64);
                let own = s.kind != ModKind::Implicit;
                (worth, rolled, own, Reverse(s.tier), Reverse(i))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::query::{QueryOptions, build};
    use serde_json::json;

    fn plan(fixture: &str) -> QueryPlan {
        let text = std::fs::read_to_string(format!(
            "{}/../../fixtures/items/{fixture}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let item = crate::parse(&text).unwrap();
        build(&item, &QueryOptions::from_config(&Config::default(), None))
    }

    /// "Search exact rolls": every mod on.
    fn exact(fixture: &str) -> QueryPlan {
        let mut p = plan(fixture);
        for s in &mut p.stats {
            s.enabled = s.searchable();
        }
        p
    }

    fn ids(r: &TradeRequest) -> Vec<&str> {
        let groups = r.query.stats.iter();
        groups
            .flat_map(|g| g.filters.iter().map(|f| f.id.as_str()))
            .collect()
    }

    /// The searches sent to the site on 2026-12-30, each with what it said.
    #[test]
    fn a_search_counts_as_the_trade_site_counted_it() {
        let mods = |n: usize| vec![json!({"id": "x"}); n];
        let and = |n| json!({"type": "and", "filters": mods(n)});
        let two = json!({"type": "count", "value": {"min": 1}, "filters": mods(2)});
        let one = json!({"filters": {"a": 1}});
        let kind = json!({"filters": {"rarity": 1, "category": 1}});
        let ring = |stats: Vec<Value>| {
            json!({"query": {"name": "n", "type": "t", "stats": stats, "filters":
                {"type_filters": kind, "misc_filters": one, "trade_filters": one}}})
        };
        let bare = |n| {
            json!({"query": {"name": "n", "type": "t", "stats": [and(n)], "filters":
                {"misc_filters": one, "trade_filters": one}}})
        };
        let waystone = |n| {
            json!({"query": {"stats": [and(n)], "filters": {"type_filters": kind,
                "map_filters": one, "misc_filters": one, "trade_filters": one}}})
        };
        // Taken.
        for (search, points) in [
            (ring(vec![and(1)]), 75),
            (ring(vec![and(4)]), 90),
            (ring(vec![and(6)]), 100),
            (ring(vec![and(2), two.clone()]), 100),
            (bare(7), 90),
            (waystone(6), 100),
        ] {
            assert_eq!(score(&search), points, "{search}");
        }
        // Refused.
        for search in [
            ring(vec![and(7)]),
            ring(vec![and(3), two]),
            bare(10),
            waystone(7),
        ] {
            assert_eq!(score(&search), VISITOR_LIMIT + 5, "{search}");
        }
    }

    /// The ring Ches was refused (2026-12-30): it fits without losing a mod,
    /// as its name says the rest.
    #[test]
    fn a_unique_s_rolls_fit_by_dropping_what_its_name_says() {
        let mut p = exact("unique_blistering_bond.txt");
        let whole = p.to_request();
        assert_eq!(score_of(&whole), 105);
        let f = p.fitted(VISITOR_LIMIT);
        assert_eq!(ids(&f.request), ids(&whole));
        assert!(f.left_out.is_empty());
        assert!(f.request.query.filters.type_filters.is_none());
        assert!(f.request.query.filters.trade_filters.is_some());
        assert_eq!(f.score, 90);
        // Room enough: nothing is touched.
        assert_eq!(p.fitted(105).request, whole);
    }

    #[test]
    fn past_that_the_lines_every_copy_has_go_first() {
        let mut p = exact("unique_blistering_bond.txt");
        let f = p.fitted(65);
        assert_eq!(f.score, 65);
        assert_eq!(f.left_out.len(), 3, "{:?}", f.left_out);
        assert!(f.left_out.iter().all(|t| t.contains("Fire Damage")));
        // What was left out is off in the plan the panel shows.
        let on = p.stats.iter().filter(|s| s.enabled).count();
        assert_eq!(on, ids(&f.request).len());
    }

    #[test]
    fn mods_chosen_by_hand_and_the_last_one_are_never_left_out() {
        let mut p = exact("unique_blistering_bond.txt");
        p.by_hand = true;
        let f = p.fitted(30);
        assert_eq!(ids(&f.request).len(), 7);
        assert!(f.score > 30, "the site will say so");
        p.by_hand = false;
        assert_eq!(ids(&p.fitted(0).request).len(), 1);
    }

    #[test]
    fn a_waystone_keeps_its_kind_and_tier() {
        let mut p = plan("waystone_dangerous.txt");
        assert_eq!(p.fitted(VISITOR_LIMIT).score, 100, "it fits as it is");
        let f = p.fitted(70);
        assert!(f.score <= 70);
        let filters = &f.request.query.filters;
        let kind = &filters.type_filters.as_ref().unwrap().filters;
        assert!(kind.category.is_some() && filters.map_filters.is_some());
    }
}
