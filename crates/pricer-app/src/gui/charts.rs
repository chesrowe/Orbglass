//! The Market window's "Price charts" tab: one item of the game's currency
//! exchange, what it cost and how many were traded each day since the
//! league began (`pricer_core::price_history` has the sums and where they
//! come from). Its layout is the mockup Ches was shown on 2026-12-26.
//!
//! An item is picked from the list, or by the small chart beside it on any
//! other tab. The three currencies are told apart in a table, because "it
//! went up" is often only one of them going down; the row clicked is the
//! one charted.
//!
//! Price and amount are two charts over the same days, never one with two
//! scales: where two such lines cross would mean nothing (as in the build
//! history's tab).
//!
//! Each item is one request to poe.ninja (and one an hour for the divine's
//! rates), sent when it is shown and kept an hour, as the boards are.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Ui};
use pricer_core::build_history::day_and_time;
use pricer_core::market;
use pricer_core::pob::thousands;
use pricer_core::price::{Money, age_text, amount_text};
use pricer_core::price_history::{Market, Point, PriceHistory, round_top};
use pricer_core::road::short;
use pricer_net::NetError;
use pricer_net::pricer::HistoryQuote;
use serde_json::{Value, json};

use super::panel::{BAD, MUTED, PRICE, RISING, money};
use super::textures::Icons;

/// The item shown at first: what every other price is counted in.
const FIRST: &str = "Currency:divine";
/// An answer is asked for again once this old; one that failed, after less.
const GOOD_FOR: Duration = Duration::from_secs(3600);
const FAILED_FOR: Duration = Duration::from_secs(5 * 60);
/// Days in the short view, today's among them.
const WEEK: i64 = 7;

const LINE: Color32 = Color32::from_rgb(217, 160, 60);
const BARS: Color32 = Color32::from_rgb(76, 145, 214);
const GRID: Color32 = Color32::from_gray(60);
/// The headline's size.
const HEAD: f32 = 20.0;

/// An item to ask poe.ninja about, with the league setting it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub key: String,
    pub kind: &'static str,
    pub id: String,
    pub league: String,
}

pub struct ChartsTab {
    /// The item shown (`market::favourite_key`).
    pub key: String,
    /// The list of items is open: the tabs not read yet are wanted for it.
    pub picking: bool,
    /// The currency clicked in the table; `None`: the item's own best. Kept
    /// from one item to the next.
    currency: Option<String>,
    /// All of the league, or its last week.
    whole: bool,
    /// The `league` setting all of this is for.
    league: String,
    asking: Option<String>,
    got: HashMap<String, (HistoryQuote, Instant)>,
    failed: HashMap<String, (String, Instant)>,
}

impl Default for ChartsTab {
    fn default() -> Self {
        Self {
            key: FIRST.to_owned(),
            picking: false,
            currency: None,
            whole: true,
            league: String::new(),
            asking: None,
            got: HashMap::new(),
            failed: HashMap::new(),
        }
    }
}

impl ChartsTab {
    /// Another league has other prices.
    pub fn use_league(&mut self, league: &str) {
        if self.league != league {
            league.clone_into(&mut self.league);
            self.asking = None;
            self.got.clear();
            self.failed.clear();
        }
    }

    /// What to ask poe.ninja now, if anything (then marked as asked for):
    /// called while the tab is on screen.
    pub fn next_ask(&mut self, now: Instant) -> Option<Ask> {
        let old = |at: Instant, limit| now.saturating_duration_since(at) >= limit;
        // An answer can come old already (the copy on disk, when poe.ninja
        // is down or our requests to it are used up). It is still left a
        // while, or it would be asked for again the moment it came, every
        // frame.
        let good_for = |age| GOOD_FOR.saturating_sub(age).max(FAILED_FOR);
        let kept = self.got.get(&self.key);
        if self.asking.is_some()
            || kept.is_some_and(|(q, at)| !old(*at, good_for(q.age)))
            || (self.failed.get(&self.key)).is_some_and(|(_, at)| !old(*at, FAILED_FOR))
        {
            return None;
        }
        let (tab, id) = market::favourite(&self.key)?;
        self.asking = Some(self.key.clone());
        Some(Ask {
            key: self.key.clone(),
            kind: tab.kind,
            id: id.to_owned(),
            league: self.league.clone(),
        })
    }

    pub fn came(&mut self, ask: &Ask, result: Result<HistoryQuote, NetError>, now: Instant) {
        if ask.league != self.league {
            // Of a league since left, whose asks are forgotten.
            return;
        }
        if self.asking.as_ref() == Some(&ask.key) {
            self.asking = None;
        }
        match result {
            Ok(quote) => {
                self.failed.remove(&ask.key);
                self.got.insert(ask.key.clone(), (quote, now));
            }
            // An older chart stays, with why there is no newer one.
            Err(e) => {
                self.failed.insert(ask.key.clone(), (e.to_string(), now));
            }
        }
    }

    /// The pricer was made again: what failed for want of one is due.
    pub fn retry(&mut self) {
        self.failed.clear();
    }

    pub fn settled(&self) -> bool {
        self.asking.is_none()
            && (self.got.contains_key(&self.key) || self.failed.contains_key(&self.key))
    }

    /// The tab's state, for the harness.
    pub fn state(&self) -> Value {
        let shown = self.got.get(&self.key).map(|(q, _)| q);
        let market = shown.and_then(|q| q.history.market(self.currency.as_deref()));
        json!({
            "key": self.key,
            "whole": self.whole,
            "failed": self.failed.get(&self.key).map(|(why, _)| why),
            "currency": market.map(|m| &m.currency),
            "change": market.and_then(Market::change),
            "history": shown.map(|q| &q.history),
        })
    }
}

/// An item that can be picked: its key and name.
pub type Choice = (String, String);

/// The tab's contents, at most `height` tall. `choices`: the rows of the
/// boards read so far; `waiting`: how many boards are still to come.
pub fn contents(
    ui: &mut Ui,
    c: &mut ChartsTab,
    choices: &[Choice],
    waiting: usize,
    icons: &mut Icons,
    height: f32,
) {
    egui::ScrollArea::vertical()
        .id_salt("price-charts")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            pick(ui, c, choices, waiting);
            let failed = c.failed.get(&c.key).map(|(why, _)| why.clone());
            if let Some(why) = &failed {
                let mut again = false;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(why).color(BAD));
                    again = ui.small_button("Try again").clicked();
                });
                if again {
                    c.failed.remove(&c.key);
                }
            }
            let Some((quote, at)) = c.got.get(&c.key) else {
                if failed.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Asking poe.ninja...");
                    });
                }
                return;
            };
            let Some(market) = quote.history.market(c.currency.as_deref()) else {
                ui.label("Nobody has traded this on the exchange yet this league.");
                return;
            };
            headline(ui, market, icons);
            let picked = table(ui, &quote.history, market, icons);
            ui.add_space(6.0);
            let mut whole = c.whole;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut whole, false, "Last 7 days");
                ui.selectable_value(&mut whole, true, "Whole league");
            });
            charts(ui, &quote.history, market, whole);
            let age = match age_text(quote.age + at.elapsed()).as_str() {
                "now" => "just fetched".to_owned(),
                a => format!("{a} old"),
            };
            ui.label(
                RichText::new(format!(
                    "What was really traded on the game's currency exchange, day by day. \
                     poe.ninja, {}, {age}",
                    quote.league
                ))
                .small()
                .color(MUTED),
            );
            c.whole = whole;
            if picked.is_some() {
                c.currency = picked;
            }
        });
}

/// The list of items.
fn pick(ui: &mut Ui, c: &mut ChartsTab, choices: &[Choice], waiting: usize) {
    let name = choices
        .iter()
        .find(|(key, _)| *key == c.key)
        .map(|(_, name)| name.clone())
        .or_else(|| Some(c.got.get(&c.key)?.0.history.name.clone()))
        .unwrap_or_else(|| "Pick an item".to_owned());
    let shown = super::dropdown::combo(
        ui,
        "price-charts-item",
        // Always with its search box, though the first boards are few rows.
        choices.len().max(super::dropdown::SEARCH_FROM),
        |b| b.selected_text(name).width(260.0).height(360.0),
        |ui, search| {
            if waiting > 0 {
                ui.label(
                    RichText::new(format!(
                        "{} to read...",
                        pricer_core::words::count(waiting, "more tab")
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            for (key, name) in choices {
                search.value(ui, &mut c.key, key.clone(), name);
            }
        },
    );
    c.picking = shown.inner.is_some();
}

/// "+15%" and its colour; whole percents, under half of one is no change.
fn percent(change: f64) -> (String, Color32) {
    match change.round() {
        0.0 => ("0%".to_owned(), MUTED),
        c if c > 0.0 => (format!("{c:+}%"), RISING),
        c => (format!("{c:+}%"), BAD),
    }
}

/// "15% above its usual price this week (13)".
fn against(m: &Market) -> Option<(String, Color32)> {
    let (change, usual) = (m.change()?, m.usual?);
    let off = change.round();
    let (_, colour) = percent(change);
    let usual = amount_text(usual);
    let words = if off == 0.0 {
        format!("its usual price this week ({usual})")
    } else {
        let side = if off > 0.0 { "above" } else { "below" };
        format!("{}% {side} its usual price this week ({usual})", off.abs())
    };
    Some((words, colour))
}

fn headline(ui: &mut Ui, m: &Market, icons: &mut Icons) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let now = Money {
            amount: m.now,
            currency: m.currency.clone(),
        };
        money(ui, icons, &now, PRICE, Some(HEAD));
        if let Some((words, colour)) = against(m) {
            ui.label(RichText::new(words).color(colour))
                .on_hover_text("The average of the seven days before today");
        }
    });
    ui.add_space(4.0);
}

/// A currency's name in the table.
fn paid_in(currency: &str) -> &str {
    match currency {
        "divine" => "Divine",
        "exalted" => "Exalted",
        "chaos" => "Chaos",
        other => other,
    }
}

/// How many: "5,214", and few as few.
fn count(v: f64) -> String {
    if v > 0.0 && v < 1.0 {
        "under 1".to_owned()
    } else {
        thousands(v)
    }
}

/// A row for each currency; the one clicked.
fn table(ui: &mut Ui, h: &PriceHistory, shown: &Market, icons: &mut Icons) -> Option<String> {
    let mut picked = None;
    egui::Grid::new("price-charts-table")
        .num_columns(4)
        .spacing([24.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for head in [
                "Paid with",
                "Price now",
                "Compared with its week",
                "Traded per day",
            ] {
                ui.label(RichText::new(head).small().color(MUTED));
            }
            ui.end_row();
            for m in &h.markets {
                let row = ui
                    .selectable_label(m.currency == shown.currency, paid_in(&m.currency))
                    .on_hover_text("Chart its price in this");
                if row.clicked() {
                    picked = Some(m.currency.clone());
                }
                let now = Money {
                    amount: m.now,
                    currency: m.currency.clone(),
                };
                money(ui, icons, &now, PRICE, None);
                let (text, colour) = m.change().map_or((String::new(), MUTED), percent);
                ui.label(RichText::new(text).color(colour));
                ui.label(m.daily.map_or("?".to_owned(), count));
                ui.end_row();
            }
        });
    picked
}

/// "21 Dec".
fn date(day: i64) -> String {
    day_and_time(day * 86_400).1
}

/// Where the days and values of both charts go.
struct Scale {
    plot: egui::Rect,
    first: i64,
    days: i64,
    top: f64,
}

impl Scale {
    /// The middle of a day's own strip, so that the first and last bars
    /// don't hang over the edges.
    fn x(&self, day: i64) -> f32 {
        self.plot.left() + self.strip() * ((day - self.first) as f32 + 0.5)
    }

    fn strip(&self) -> f32 {
        self.plot.width() / self.days as f32
    }

    fn y(&self, v: f64) -> f32 {
        self.plot.bottom() - self.plot.height() * (v / self.top) as f32
    }

    fn day_at(&self, x: f32) -> i64 {
        let along = ((x - self.plot.left()) / self.strip()).floor() as i64;
        self.first + along.clamp(0, self.days - 1)
    }

    /// The lines at nothing, half and the top, with their numbers. From
    /// nothing up, so that twice as high is twice as much.
    fn grid(&self, painter: &egui::Painter, font: &egui::FontId, text: fn(f64) -> String) {
        for part in [0.0, 0.5, 1.0] {
            let y = self.y(self.top * part);
            painter.hline(self.plot.x_range(), y, egui::Stroke::new(1.0, GRID));
            painter.text(
                egui::pos2(self.plot.left() - 6.0, y),
                egui::Align2::RIGHT_CENTER,
                text(self.top * part),
                font.clone(),
                MUTED,
            );
        }
    }
}

/// The points from `first` on.
fn since(points: &[Point], first: i64) -> Vec<Point> {
    points.iter().copied().filter(|p| p.day >= first).collect()
}

fn highest(points: &[Point]) -> f64 {
    points.iter().map(|p| p.value).fold(0.0, f64::max)
}

/// The price's line, and below it the amount's bars over the same days. The
/// mouse anywhere on either tells of that day on both.
fn charts(ui: &mut Ui, h: &PriceHistory, m: &Market, whole: bool) {
    const PRICE_TALL: f32 = 130.0;
    const AMOUNT_TALL: f32 = 74.0;
    const TITLE: f32 = 24.0;
    // Between the charts: the upper one's "0" is centred on its lowest
    // line, so half of it hangs below, where the next title starts.
    const GAP: f32 = 12.0;
    const LEFT: f32 = 50.0;
    const DATES: f32 = 18.0;
    let Some((from, last)) = h.span() else {
        return;
    };
    let first = if whole {
        from
    } else {
        from.max(last + 1 - WEEK)
    };
    let price = since(&m.days, first);
    let traded = since(&h.traded, first);
    // The amounts need the divine's page: without it, no empty chart.
    let amounts = !traded.is_empty();
    let below = if amounts {
        GAP + TITLE + AMOUNT_TALL
    } else {
        0.0
    };
    let size = egui::vec2(ui.available_width(), TITLE + PRICE_TALL + below + DATES);
    let (area, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let title = format!("Price of one, in {}", m.currency);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &title));
    let across = (area.left() + LEFT)..=(area.right() - 8.0);
    let scale = |top: f32, tall: f32, highest: f64| Scale {
        plot: egui::Rect::from_x_y_ranges(across.clone(), top..=(top + tall)),
        first,
        days: last - first + 1,
        top: round_top(highest),
    };
    let up = scale(area.top() + TITLE, PRICE_TALL, highest(&price));
    let down = scale(
        up.plot.bottom() + GAP + TITLE,
        if amounts { AMOUNT_TALL } else { 0.0 },
        highest(&traded),
    );
    let painter = ui.painter_at(area);
    let small = egui::TextStyle::Small.resolve(ui.style());
    let body = egui::TextStyle::Body.resolve(ui.style());
    let words = ui.visuals().text_color();
    let head = |y: f32, text: &str| {
        painter.text(
            egui::pos2(area.left(), y - TITLE / 2.0),
            egui::Align2::LEFT_CENTER,
            text,
            body.clone(),
            words,
        );
    };
    head(up.plot.top() - 3.0, &title);
    up.grid(&painter, &small, amount_text);
    let hovered = response.hover_pos().map(|p| up.day_at(p.x));
    let bottom = if amounts {
        head(down.plot.top() - 3.0, "How many are traded a day");
        down.grid(&painter, &small, short);
        down.plot.bottom()
    } else {
        up.plot.bottom()
    };
    for p in &traded {
        let half = (up.strip() * 0.3).max(1.0);
        let bar = egui::Rect::from_x_y_ranges(
            (down.x(p.day) - half)..=(down.x(p.day) + half),
            down.y(p.value)..=down.plot.bottom(),
        );
        painter.rect_filled(
            bar,
            egui::CornerRadius {
                nw: 2,
                ne: 2,
                sw: 0,
                se: 0,
            },
            BARS,
        );
    }
    if let Some(day) = hovered {
        painter.vline(
            up.x(day),
            up.plot.top()..=bottom,
            egui::Stroke::new(1.0, MUTED),
        );
    }
    let line: Vec<egui::Pos2> = price
        .iter()
        .map(|p| egui::pos2(up.x(p.day), up.y(p.value)))
        .collect();
    painter.add(egui::Shape::line(
        line.clone(),
        egui::Stroke::new(2.0, LINE),
    ));
    for (p, at) in price.iter().zip(line) {
        // Months of days are a line, not a string of beads.
        if up.strip() >= 14.0 || hovered == Some(p.day) {
            let r = if hovered == Some(p.day) { 4.5 } else { 3.0 };
            painter.circle_filled(at, r, LINE);
        }
    }
    // As many dates as there is room for, counted back from the latest.
    let every = (46.0 / up.strip()).ceil().max(1.0) as i64;
    for day in (first..=last)
        .rev()
        .step_by(usize::try_from(every).unwrap_or(1))
    {
        let text = painter.layout_no_wrap(date(day), small.clone(), MUTED);
        let wide = text.size().x;
        let left = (up.x(day) - wide / 2.0).clamp(area.left(), area.right() - wide);
        painter.galley(egui::pos2(left, bottom + 3.0), text, MUTED);
    }
    if let Some(day) = hovered {
        let on = |points: &[Point]| points.iter().find(|p| p.day == day).map(|p| p.value);
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(date(day)).strong());
            ui.label(match on(&price) {
                Some(v) => format!("{} {} each", amount_text(v), m.currency),
                None => format!("No sales in {} that day", m.currency),
            });
            if let Some(v) = on(&traded) {
                ui.label(format!("{} traded", count(v)));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(age: u64) -> HistoryQuote {
        HistoryQuote {
            league: "L".into(),
            history: PriceHistory::default(),
            age: Duration::from_secs(age),
        }
    }

    #[test]
    fn an_item_is_asked_for_once_an_hour_and_sooner_when_it_failed() {
        let mut c = ChartsTab::default();
        c.use_league("L");
        let now = Instant::now();
        let ask = c.next_ask(now).unwrap();
        assert_eq!((ask.kind, ask.id.as_str()), ("Currency", "divine"));
        assert_eq!(c.next_ask(now), None, "on its way");
        // Already 50 minutes old on disk when it came.
        c.came(&ask, Ok(quote(3000)), now);
        assert!(c.settled());
        assert_eq!(c.next_ask(now + Duration::from_secs(500)), None);
        let later = now + Duration::from_secs(700);
        assert_eq!(c.next_ask(later), Some(ask.clone()));
        c.came(&ask, Err(NetError::NotReady("down".into())), later);
        assert!(c.got.contains_key(&ask.key), "the old chart stays");
        assert_eq!(c.next_ask(later + Duration::from_secs(10)), None);
        assert!(c.next_ask(later + FAILED_FOR).is_some());
    }

    /// With poe.ninja down the kept answer comes back, hours old: asking for
    /// a newer one at once would go round for ever.
    #[test]
    fn an_answer_that_came_old_isnt_asked_for_again_at_once() {
        let mut c = ChartsTab::default();
        c.use_league("L");
        let now = Instant::now();
        let ask = c.next_ask(now).unwrap();
        c.came(&ask, Ok(quote(3 * 3600)), now);
        assert_eq!(c.next_ask(now + Duration::from_secs(1)), None);
        assert!(c.next_ask(now + FAILED_FOR).is_some());
    }

    #[test]
    fn a_league_left_takes_its_answers_with_it() {
        let mut c = ChartsTab::default();
        c.use_league("Old");
        let now = Instant::now();
        let old = c.next_ask(now).unwrap();
        c.use_league("New");
        let new = c.next_ask(now).unwrap();
        c.came(&old, Ok(quote(0)), now);
        assert!(!c.settled(), "the old league's answer isn't the new one's");
        c.came(&new, Ok(quote(0)), now);
        assert!(c.settled());
    }

    #[test]
    fn a_price_is_told_against_its_week() {
        let mut m = Market {
            currency: "divine".into(),
            now: 15.0,
            usual: Some(10.0),
            daily: None,
            days: Vec::new(),
        };
        let told = |m: &Market| against(m).map(|(words, _)| words);
        assert_eq!(
            told(&m).unwrap(),
            "50% above its usual price this week (10)"
        );
        m.now = 5.0;
        assert_eq!(
            told(&m).unwrap(),
            "50% below its usual price this week (10)"
        );
        m.now = 10.01;
        assert_eq!(told(&m).unwrap(), "its usual price this week (10)");
        m.usual = None;
        assert_eq!(told(&m), None);
        assert_eq!(
            (count(0.4), count(5214.0)),
            ("under 1".into(), "5,214".into())
        );
        assert_eq!(date(20_808), "21 Dec");
    }
}
