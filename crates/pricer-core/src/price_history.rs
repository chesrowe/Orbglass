//! The Market window's "Price charts": what one exchange item cost and how
//! many of it changed hands, day by day since the league began (roadmap
//! item 12, Ches 2026-12-26: "Prices and volumes from real trades").
//!
//! **Why poe.ninja's page of the item** and not GGG's own hourly file, which
//! the idea named: both tell of the same trades on the game's exchange, but
//! GGG's holds every league and every pair for one hour, so a league's chart
//! would take hundreds of downloads, and names items by the game's internal
//! paths. poe.ninja gives an item's whole league in one small answer.
//!
//! **Days, not hours**, since that is what it keeps.
//!
//! **Counting items.** poe.ninja gives a day's trade as what it was worth in
//! divines. How many items that is depends on what the currency paid was
//! worth *on that day*: an exalted orb began this league worth ten times
//! what it is now, so today's rate would be tenfold off. The divine's own
//! page has the rates of each day.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::currency_flips::{Details, PAID_IN, Pair, usual};
use crate::ninja::ExchangeItem;
use crate::price::parse_time;

/// An item's price in each currency, and how many were traded.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PriceHistory {
    /// The trade site's id, for its picture, and the name.
    pub id: String,
    pub name: String,
    /// One for each currency it was traded for: divine, exalted, chaos.
    pub markets: Vec<Market>,
    /// How many were traded over all the markets, by day ([`Point::day`]).
    /// A day whose rates aren't known is left out, never shown as nothing.
    pub traded: Vec<Point>,
}

/// What it costs in one currency.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Market {
    /// The currency's id: `divine`.
    pub currency: String,
    /// How many of it one item costs now.
    pub now: f64,
    /// The average of the week before today; `None` with too few days.
    pub usual: Option<f64>,
    /// How many were traded for it on the latest day.
    pub daily: Option<f64>,
    /// The price by day, the oldest first.
    pub days: Vec<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Point {
    /// Days since 1970 (UTC, as poe.ninja's days are).
    pub day: i64,
    pub value: f64,
}

impl Market {
    /// How far the price is from its week's, in percent.
    pub fn change(&self) -> Option<f64> {
        Some((self.now / self.usual? - 1.0) * 100.0)
    }
}

fn is_price(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

fn day_of(timestamp: &str) -> Option<i64> {
    let at = parse_time(timestamp)?;
    let secs = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs / 86_400).ok()
}

/// How many of each currency a divine brought, by day.
type Rates<'a> = BTreeMap<(&'a str, i64), f64>;

fn rates_by_day(divine: Option<&Details>) -> Rates<'_> {
    let mut out = Rates::new();
    for pair in divine.iter().flat_map(|d| &d.pairs) {
        for d in &pair.history {
            if let Some(day) = day_of(&d.timestamp).filter(|_| is_price(d.rate)) {
                out.insert((pair.id.as_str(), day), d.rate);
            }
        }
    }
    out
}

/// How many items of `pair` were traded on each day.
fn amounts(pair: &Pair, rates: &Rates) -> BTreeMap<i64, f64> {
    pair.history
        .iter()
        .filter_map(|d| {
            let day = day_of(&d.timestamp)?;
            let per_divine = if pair.id == "divine" {
                1.0
            } else {
                *rates.get(&(pair.id.as_str(), day))?
            };
            // The day's trade in divines, over one item's price in divines.
            let amount = d.volume_primary_value * per_divine / d.rate;
            (is_price(d.rate) && amount.is_finite() && amount >= 0.0).then_some((day, amount))
        })
        .collect()
}

impl PriceHistory {
    /// From poe.ninja's page of the item and the divine's (for each day's
    /// rates; `None`: only prices).
    pub fn of(item: &ExchangeItem, page: &Details, divine: Option<&Details>) -> PriceHistory {
        let rates = rates_by_day(divine);
        let mut traded: BTreeMap<i64, f64> = BTreeMap::new();
        let mut unknown = Vec::new();
        let mut markets = Vec::new();
        for currency in PAID_IN {
            let Some(pair) = page
                .pairs
                .iter()
                // A currency nobody has paid with yet comes with no rate.
                .find(|p| p.id == currency && p.id != item.id && is_price(p.rate))
            else {
                continue;
            };
            let mut days: Vec<Point> = pair
                .history
                .iter()
                .filter(|d| is_price(d.rate))
                .filter_map(|d| {
                    Some(Point {
                        day: day_of(&d.timestamp)?,
                        value: d.rate,
                    })
                })
                .collect();
            days.sort_by_key(|p| p.day);
            let amounts = amounts(pair, &rates);
            unknown.extend(
                days.iter()
                    .map(|p| p.day)
                    .filter(|day| !amounts.contains_key(day)),
            );
            for (day, amount) in &amounts {
                *traded.entry(*day).or_default() += amount;
            }
            markets.push(Market {
                currency: currency.to_owned(),
                now: pair.rate,
                usual: usual(pair),
                daily: days.last().and_then(|p| amounts.get(&p.day)).copied(),
                days,
            });
        }
        // Part of a day's trade would look like a quiet day.
        for day in unknown {
            traded.remove(&day);
        }
        PriceHistory {
            id: item.id.clone(),
            name: item.name.clone(),
            markets,
            traded: traded
                .into_iter()
                .map(|(day, value)| Point { day, value })
                .collect(),
        }
    }

    /// The market in `currency`, or the one to show first: the busiest whose
    /// price is a whole one or more ("1.2 chaos" says more than "0.05
    /// divine"), else the busiest.
    pub fn market(&self, currency: Option<&str>) -> Option<&Market> {
        let named = currency.and_then(|c| self.markets.iter().find(|m| m.currency == c));
        named.or_else(|| {
            self.markets.iter().max_by(|a, b| {
                let key = |m: &Market| (m.now >= 1.0, m.daily.unwrap_or(0.0));
                let ((a, x), (b, y)) = (key(a), key(b));
                a.cmp(&b).then(x.total_cmp(&y))
            })
        })
    }

    /// The first and last day of anything here.
    pub fn span(&self) -> Option<(i64, i64)> {
        let days = || {
            self.markets
                .iter()
                .flat_map(|m| &m.days)
                .chain(&self.traded)
                .map(|p| p.day)
        };
        Some((days().min()?, days().max()?))
    }
}

/// A round number at or above `v`, for the top of a chart whose middle line
/// is labelled too: halves of these are short to write.
pub fn round_top(v: f64) -> f64 {
    if !is_price(v) {
        return 1.0;
    }
    let unit = 10f64.powf(v.log10().floor());
    [1.0, 1.6, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0]
        .into_iter()
        .map(|step| step * unit)
        // A hair of room for how powers of ten round.
        .find(|top| *top >= v * (1.0 - 1e-9))
        .unwrap_or(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str) -> ExchangeItem {
        ExchangeItem {
            id: id.into(),
            name: id.into(),
            ..ExchangeItem::default()
        }
    }

    /// Each market: the currency, then a rate and a volume in divines for
    /// each day, the latest (26 December) first, as poe.ninja has them.
    fn page(markets: &[(&str, &[(f64, f64)])]) -> Details {
        let pairs: Vec<_> = markets
            .iter()
            .map(|(id, days)| {
                let history: Vec<_> = days
                    .iter()
                    .enumerate()
                    .map(|(i, (rate, volume))| {
                        json!({ "timestamp": format!("2026-12-{:02}T00:00:00Z", 26 - i),
                                "rate": rate, "volumePrimaryValue": volume })
                    })
                    .collect();
                json!({ "id": id, "rate": days[0].0, "volumePrimaryValue": days[0].1,
                        "history": history })
            })
            .collect();
        serde_json::from_value(json!({ "item": {}, "pairs": pairs })).unwrap()
    }

    fn values(points: &[Point]) -> Vec<f64> {
        points.iter().map(|p| p.value.round()).collect()
    }

    /// The exalted fell from 100 to 400 to the divine: 10 divines' worth of
    /// trade at 200 exalted each was 5 items then, and is 20 now.
    #[test]
    fn amounts_go_by_the_rates_of_their_own_day() {
        let divine = page(&[("exalted", &[(400.0, 1.0), (100.0, 1.0)])]);
        let omen = page(&[
            ("exalted", &[(200.0, 10.0), (200.0, 10.0)]),
            ("divine", &[(0.5, 50.0), (2.0, 50.0)]),
        ]);
        let h = PriceHistory::of(&item("omen"), &omen, Some(&divine));
        assert_eq!(
            values(&h.traded),
            [5.0 + 25.0, 20.0 + 100.0],
            "oldest first"
        );
        let exalted = h.market(Some("exalted")).unwrap();
        assert_eq!(exalted.daily, Some(20.0));
        assert_eq!(h.markets[0].currency, "divine", "always in one order");
        assert_eq!(h.span().map(|(a, b)| b - a), Some(1));
    }

    #[test]
    fn a_day_whose_rates_arent_known_has_no_amount() {
        let omen = page(&[
            ("exalted", &[(200.0, 10.0), (200.0, 10.0)]),
            ("divine", &[(0.5, 50.0)]),
        ]);
        let h = PriceHistory::of(&item("omen"), &omen, None);
        assert_eq!(h.traded, [], "divines alone would look like a quiet day");
        assert_eq!(h.markets.len(), 2, "the prices are still there");
        assert_eq!(h.market(Some("exalted")).unwrap().daily, None);
    }

    #[test]
    fn the_week_leaves_today_out() {
        let omen = page(&[(
            "divine",
            &[(15.0, 1.0), (10.0, 1.0), (12.0, 1.0), (8.0, 1.0)],
        )]);
        let h = PriceHistory::of(&item("omen"), &omen, None);
        assert_eq!(h.markets[0].usual, Some(10.0));
        assert_eq!(h.markets[0].change().map(f64::round), Some(50.0));
        let new = page(&[("divine", &[(15.0, 1.0), (10.0, 1.0)])]);
        let h = PriceHistory::of(&item("omen"), &new, None);
        assert_eq!(h.markets[0].change(), None, "one day is no week");
    }

    /// As poe.ninja has the Mirror of Kalandra: an exalted market without a
    /// rate, and one market only.
    #[test]
    fn a_market_nobody_uses_is_left_out() {
        let mut mirror = page(&[("divine", &[(2078.0, 132_310.0)])]);
        mirror.pairs.push(Pair {
            id: "exalted".into(),
            ..Pair::default()
        });
        let h = PriceHistory::of(&item("mirror"), &mirror, None);
        assert_eq!(h.markets.len(), 1);
        assert_eq!(h.market(Some("exalted")).unwrap().currency, "divine");
        let none = PriceHistory::of(&item("x"), &Details::default(), None);
        assert_eq!((none.market(None), none.span()), (None, None));
    }

    /// An uncut gem at 0.06 divines or 1.2 chaos: chaos, though more is
    /// traded for divines.
    #[test]
    fn the_market_shown_first_has_a_price_of_one_or_more() {
        let divine = page(&[("chaos", &[(25.0, 1.0)])]);
        let gem = page(&[("divine", &[(0.06, 900.0)]), ("chaos", &[(1.2, 100.0)])]);
        let h = PriceHistory::of(&item("gem"), &gem, Some(&divine));
        assert_eq!(h.market(None).unwrap().currency, "chaos");
        assert_eq!(h.market(Some("divine")).unwrap().currency, "divine");
        let cheap = page(&[("divine", &[(0.003, 900.0)]), ("chaos", &[(0.07, 100.0)])]);
        let h = PriceHistory::of(&item("orb"), &cheap, Some(&divine));
        assert_eq!(h.market(None).unwrap().currency, "divine", "the busiest");
    }

    #[test]
    fn a_charts_top_is_a_round_number_above_everything() {
        let tops = [15.03, 7043.0, 0.064, 100.0, 1.0, 0.0].map(round_top);
        let want = [16.0, 8000.0, 0.08, 100.0, 1.0, 1.0];
        for (top, want) in tops.iter().zip(want) {
            assert!((top - want).abs() < 1e-9 * want, "{tops:?}");
        }
    }
}
