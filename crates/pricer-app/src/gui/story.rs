//! The season story, a tab of Progress: one page of a character's whole
//! season, whole at level 100 and "so far" until then
//! (`pricer_core::story` tells it, and says where each part is from).
//!
//! It keeps nothing. The hours and levels come from the log's one reader
//! (`road.rs`), the rest from the other tabs' own lists as they are in
//! memory; only the build history is read from its files, on a thread. The
//! page is for sending to a friend too: the title bar's camera takes it,
//! with the character's name covered.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Ui};
use pricer_core::boss_times;
use pricer_core::road::{self, MAX_LEVEL};
use pricer_core::shop::Shops;
use pricer_core::story::{self, Lived, Mark, Missing, Sources, Story, Upgrade, date};

use super::boss_timer::BossTimer;
use super::deaths::{self, DeathJournal};
use super::look;
use super::maps::MapTracker;
use super::panel::{BAD, MUTED, PRICE};
use super::road::RoadWindow;

/// How often the page is put together again, at most: it goes through every
/// map and death, and the log has news every few seconds of play.
const AGAIN: Duration = Duration::from_secs(1);

/// How often the build history's files are looked at again.
const HISTORY_AGAIN: Duration = Duration::from_secs(60);

/// The levels' line, and the line where the maps began.
const LINE: Color32 = look::TITLE;
const MAPS_LINE: Color32 = Color32::from_rgb(120, 150, 120);
const GRID: Color32 = Color32::from_rgb(52, 45, 36);

/// What the story is told from, the other tabs' own.
pub struct Kept<'a> {
    pub road: &'a RoadWindow,
    pub maps: &'a MapTracker,
    pub deaths: &'a DeathJournal,
    pub bosses: &'a BossTimer,
    pub shops: &'a Shops,
}

/// The biggest upgrade, looked for on a thread.
#[derive(Default)]
struct Looked {
    /// Whose it is; none until the first is in.
    of: Option<String>,
    upgrade: Option<Upgrade>,
    busy: bool,
    /// Counts up with every answer.
    version: u64,
}

pub struct StoryTab {
    cache_dir: PathBuf,
    /// The character picked in the tab; none: the one played last.
    character: Option<String>,
    looked: Arc<Mutex<Looked>>,
    looked_at: Option<Instant>,
    /// Everyone with a story, the one played last first.
    names: Vec<String>,
    story: Option<Story>,
    /// When it was put together, and with which answer about the upgrade.
    told: Option<(Instant, u64)>,
}

impl StoryTab {
    pub fn new(cache_dir: PathBuf) -> StoryTab {
        StoryTab {
            cache_dir,
            character: None,
            looked: Arc::default(),
            looked_at: None,
            names: Vec::new(),
            story: None,
            told: None,
        }
    }

    /// Nothing is being looked for (a harness's "ready"). Before the tab was
    /// ever drawn there is nothing to wait for either.
    pub fn settled(&self) -> bool {
        !self.looked.lock().unwrap().busy
    }

    pub fn state(&self) -> serde_json::Value {
        serde_json::json!({ "names": self.names, "story": self.story })
    }

    /// Puts the page together again when it is due.
    fn refresh(&mut self, ctx: &egui::Context, kept: &Kept<'_>) {
        let version = self.looked.lock().unwrap().version;
        if let Some((at, with)) = self.told {
            let left = AGAIN.saturating_sub(at.elapsed());
            if with == version && !left.is_zero() {
                // Whatever this frame was drawn for may be news: shown when
                // the second is over. That frame asks for no other, so an
                // open tab doesn't keep the app drawing.
                ctx.request_repaint_after(left);
                return;
            }
        }
        self.told = Some((Instant::now(), version));
        let lives = kept.road.lives();
        self.names = lives.iter().map(|l| l.name.clone()).collect();
        let picked = self.character.as_deref();
        let who = lives
            .iter()
            .find(|l| Some(l.name.as_str()) == picked)
            .or(lives.first());
        self.story = who.and_then(|who| {
            self.look_for_upgrade(ctx, &who.name);
            self.tell(who, kept)
        });
    }

    fn tell(&self, who: &Lived, kept: &Kept<'_>) -> Option<Story> {
        let upgrade = {
            let looked = self.looked.lock().unwrap();
            looked
                .upgrade
                .clone()
                .filter(|_| looked.of.as_deref() == Some(who.name.as_str()))
        };
        kept.maps.with_journal(|maps| {
            kept.deaths.with_journal(|deaths| {
                kept.bosses.with_times(|bosses| {
                    story::tell(Sources {
                        who,
                        maps,
                        deaths,
                        bosses,
                        shops: kept.shops,
                        upgrade,
                        local: &crate::build_history::local,
                    })
                })
            })
        })
    }

    /// Looks through `name`'s build history, unless it was just now.
    fn look_for_upgrade(&mut self, ctx: &egui::Context, name: &str) {
        let mut looked = self.looked.lock().unwrap();
        let theirs = looked.of.as_deref() == Some(name);
        let fresh = self.looked_at.is_some_and(|t| t.elapsed() < HISTORY_AGAIN);
        if looked.busy || (theirs && fresh) {
            return;
        }
        self.looked_at = Some(Instant::now());
        looked.busy = true;
        let shared = Arc::clone(&self.looked);
        let (dir, name, ctx) = (self.cache_dir.clone(), name.to_owned(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("season story".into())
            .spawn(move || {
                let upgrade = crate::story::upgrade(&dir, &name);
                let mut looked = shared.lock().unwrap();
                *looked = Looked {
                    of: Some(name),
                    upgrade,
                    busy: false,
                    version: looked.version + 1,
                };
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "the build history wasn't looked through");
            looked.busy = false;
        }
    }
}

/// The tab's contents, at most `height` tall.
pub fn contents(ui: &mut Ui, tab: &mut StoryTab, kept: &Kept<'_>, height: f32) {
    if let Some(problem) = kept.road.problem() {
        ui.add(egui::Label::new(RichText::new(problem).color(BAD)).wrap());
    } else if !kept.road.settled() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Reading the game's log...");
        });
        return;
    }
    tab.refresh(ui.ctx(), kept);
    let Some(s) = &tab.story else {
        if kept.road.problem().is_none() {
            ui.label("Your story starts with your character's first level-up.");
        }
        return;
    };
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt("season story")
        .max_height(height)
        .show(ui, |ui| {
            picked = heading(ui, s, &tab.names);
            ui.add_space(4.0);
            tiles(ui, s);
            ui.add_space(8.0);
            section(ui, "Your levels, by hours played");
            chart(ui, s);
            ui.add_space(6.0);
            moments(ui, s);
            missing(ui, s);
        });
    if let Some(name) = picked {
        tab.character = Some(name);
        // At once, not when the second is over.
        tab.told = None;
        ui.ctx().request_repaint();
    }
}

fn section(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(17.0)
            .family(look::small_caps())
            .color(look::TITLE),
    );
}

/// Who, and from when to when; the name picked when there are others.
fn heading(ui: &mut Ui, s: &Story, names: &[String]) -> Option<String> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(&s.name)
                .size(24.0)
                .family(look::small_caps())
                .color(look::TITLE),
        );
        let class = s
            .class
            .as_deref()
            .map_or(String::new(), |c| format!("{c}, "));
        ui.label(RichText::new(format!("{class}level {}", s.level)).color(MUTED));
        ui.label(
            RichText::new(match (date(s.began), date(s.until)) {
                (from, to) if from == to => from,
                (from, to) => format!("{from} to {to}"),
            })
            .color(MUTED),
        );
        if names.len() > 1 {
            egui::ComboBox::from_id_salt("whose story")
                .selected_text("Another character")
                .show_ui(ui, |ui| {
                    for name in names {
                        if ui.selectable_label(*name == s.name, name).clicked() {
                            picked = Some(name.clone());
                        }
                    }
                });
        }
    });
    if let Some(r) = s.hundred {
        let text = format!(
            "Level {MAX_LEVEL} on {}, after {} of play. You made it!",
            date(r.at),
            road::duration(r.played as f64)
        );
        ui.add(egui::Label::new(RichText::new(text).size(17.0).color(PRICE)).wrap());
    }
    if let Some(level) = s.from_level {
        let text =
            format!("The game's log begins at your level {level}: what came before isn't counted.");
        ui.add(egui::Label::new(RichText::new(text).color(MUTED)).wrap());
    }
    picked
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The four numbers everyone asks for.
fn tiles(ui: &mut Ui, s: &Story) {
    let deaths = match s.omens {
        0 => if s.deaths == 1 { "death" } else { "deaths" }.to_owned(),
        n => format!("deaths, {n} with an omen"),
    };
    // Four beside each other only while their words fit; else two by two.
    let across = if ui.available_width() < 480.0 { 2 } else { 4 };
    let all = [
        (
            road::duration(s.played as f64),
            format!("played, on {}", count(s.days, "day")),
            "The time in the game, your hideout included. Time away and out of the game isn't counted.",
        ),
        (
            s.maps.to_string(),
            if s.maps == 1 { "map" } else { "maps" }.to_owned(),
            "As the Maps tab counts them",
        ),
        (
            s.deaths.to_string(),
            deaths,
            "The campaign's too. The Death journal has each of them.",
        ),
        (
            // Rounded down: 100% is for the one who is there.
            format!("{}%", s.road_percent.floor()),
            format!("of the XP to level {MAX_LEVEL}"),
            "Level 92 is about halfway",
        ),
    ];
    for row in all.chunks(across) {
        ui.columns(across, |columns| {
            for (ui, (number, words, tip)) in columns.iter_mut().zip(row) {
                egui::Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(ui.visuals().window_stroke)
                    .inner_margin(egui::Margin::symmetric(4, 8))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(number)
                                    .size(26.0)
                                    .family(look::small_caps())
                                    .strong(),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(words).small().color(MUTED)).wrap(),
                            );
                        });
                    })
                    .response
                    .on_hover_text(*tip);
            }
        });
    }
}

/// Hours between the marks under the chart: some five of them.
fn hours_apart(hours: f64) -> usize {
    [1, 2, 5, 10, 20, 50, 100, 200, 500]
        .into_iter()
        .find(|step| hours / *step as f64 <= 6.0)
        .unwrap_or(1000)
}

/// The levels against the hours played, a dot for each death.
fn chart(ui: &mut Ui, s: &Story) {
    const TALL: f32 = 170.0;
    const LEFT: f32 = 34.0;
    const HOURS: f32 = 20.0;
    const DOT: f32 = 3.5;
    let size = egui::vec2(ui.available_width(), TALL + HOURS + 8.0);
    let (area, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Levels by hours"));
    let plot = egui::Rect::from_min_max(
        egui::pos2(area.left() + LEFT, area.top() + 8.0),
        egui::pos2(area.right() - 12.0, area.top() + 8.0 + TALL),
    );
    // An hour at least: a character just made would stretch a minute across.
    let whole = s.played.max(3600) as f32;
    let at = |played: i64, level: f64| {
        egui::pos2(
            plot.left() + plot.width() * played as f32 / whole,
            plot.bottom() - plot.height() * level as f32 / MAX_LEVEL as f32,
        )
    };
    let painter = ui.painter_at(area);
    let small = egui::TextStyle::Small.resolve(ui.style());
    for level in (20..=MAX_LEVEL).step_by(20) {
        let y = at(0, f64::from(level)).y;
        painter.hline(plot.x_range(), y, egui::Stroke::new(1.0, GRID));
        painter.text(
            egui::pos2(plot.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            level,
            small.clone(),
            MUTED,
        );
    }
    let hours = f64::from(whole) / 3600.0;
    for hour in (0..=hours as usize).step_by(hours_apart(hours)) {
        painter.text(
            egui::pos2(at(hour as i64 * 3600, 0.0).x, plot.bottom() + 5.0),
            egui::Align2::CENTER_TOP,
            format!("{hour} h"),
            small.clone(),
            MUTED,
        );
    }
    if let Some(played) = s.maps_from {
        let x = at(played, 0.0).x;
        painter.extend(egui::Shape::dashed_line(
            &[egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            egui::Stroke::new(1.0, MAPS_LINE),
            4.0,
            4.0,
        ));
        // Low, where the line of levels has long left; on the side with
        // the room.
        let (side, gap) = if x < plot.center().x {
            (egui::Align2::LEFT_BOTTOM, 5.0)
        } else {
            (egui::Align2::RIGHT_BOTTOM, -5.0)
        };
        painter.text(
            egui::pos2(x + gap, plot.bottom() - 4.0),
            side,
            format!("Maps began, {} in", road::duration(played as f64)),
            small.clone(),
            MAPS_LINE,
        );
    }
    let mut line: Vec<egui::Pos2> = Vec::with_capacity(s.levels.len() + 2);
    if s.from_level.is_none() {
        line.push(at(0, 1.0));
    }
    line.extend(s.levels.iter().map(|r| at(r.played, f64::from(r.level))));
    // On to now, flat: how far into the level it is moves too little to see.
    line.push(at(s.played, f64::from(s.level)));
    painter.add(egui::Shape::line(line, egui::Stroke::new(2.0, LINE)));
    let hovered = response.hover_pos().and_then(|mouse| {
        s.marks
            .iter()
            .map(|m| (m, at(m.played, m.level).distance(mouse)))
            .filter(|(_, away)| *away <= 10.0)
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(m, _)| m)
    });
    let edge = egui::Stroke::new(1.0, look::GROUND);
    for m in &s.marks {
        painter.circle(at(m.played, m.level), DOT, BAD, edge);
    }
    if let Some(m) = hovered {
        painter.circle(at(m.played, m.level), DOT + 2.0, BAD, edge);
        response.on_hover_ui_at_pointer(|ui| death_tip(ui, m));
    }
    if !s.marks.is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(9.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), DOT, BAD);
            ui.label(
                RichText::new("A death. Point at one to see where, and what did it.")
                    .small()
                    .color(MUTED),
            );
        });
    }
}

fn death_tip(ui: &mut Ui, m: &Mark) {
    ui.label(RichText::new(m.place.as_deref().unwrap_or("A death")).strong());
    ui.label(format!(
        "{}, level {}, {} in",
        date(m.at),
        m.level.floor(),
        road::duration(m.played as f64)
    ));
    if let Some(kind) = m.killer {
        ui.horizontal(|ui| {
            look::art_icon(ui, deaths::symbol_name(kind), 18.0);
            ui.label(
                RichText::new(format!("Mostly {}", kind.name().to_lowercase()))
                    .color(deaths::colour(kind)),
            );
        });
    }
}

/// A share as it is told of an upgrade: `+38%`, `-2%`, `the same`.
fn percent(share: f64) -> String {
    match (share * 100.0).round() {
        0.0 => "the same".to_owned(),
        n => format!("{n:+}%"),
    }
}

/// A line of the moments: its picture, what it is, the answer, and a word
/// about it.
fn moment(ui: &mut Ui, icon: &str, what: &str, answer: RichText, about: &str) {
    const ICON: f32 = 30.0;
    const WHAT: f32 = 190.0;
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            // The whole row, however short its words.
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                look::art_icon(ui, icon, ICON);
                // Beside each other while there is room for both; in a narrow
                // window what it is stands over the answer.
                let narrow = ui.available_width() < 2.0 * WHAT;
                if !narrow {
                    let size = egui::vec2(WHAT, ICON);
                    let centred = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, centred, |ui| {
                        ui.set_min_width(WHAT);
                        ui.label(RichText::new(what).color(MUTED));
                    });
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if narrow {
                        ui.label(RichText::new(what).small().color(MUTED));
                    }
                    ui.add(egui::Label::new(answer.size(16.0).strong()).wrap());
                    ui.add(egui::Label::new(RichText::new(about).small().color(MUTED)).wrap());
                });
            });
        });
}

fn moments(ui: &mut Ui, s: &Story) {
    let some = s.deadliest.is_some()
        || s.killer.is_some()
        || s.streak.is_some()
        || s.upgrade.is_some()
        || s.sale.is_some()
        || s.boss.is_some()
        || s.longest_day.is_some();
    if !some {
        return;
    }
    section(ui, "The moments");
    ui.spacing_mut().item_spacing.y = 4.0;
    let text = |t: &str| RichText::new(t);
    if let Some(d) = &s.deadliest {
        let about = format!("{} deaths in {}", d.deaths, count(d.runs, "map"));
        moment(
            ui,
            "menu-map",
            "The map that killed you most",
            text(&d.map),
            &about,
        );
    }
    if let Some(k) = &s.killer {
        let about = match k.of {
            1 => "most of the damage in the one death summary read".to_owned(),
            of => format!(
                "most of the damage in {} of the {of} death summaries read",
                k.deaths
            ),
        };
        moment(
            ui,
            deaths::symbol_name(k.damage),
            "What killed you most",
            text(k.damage.name()).color(deaths::colour(k.damage)),
            &about,
        );
    }
    let span = |from, to| match (date(from), date(to)) {
        (from, to) if from == to => from,
        (from, to) => format!("{from} to {to}"),
    };
    if let Some(r) = &s.streak {
        moment(
            ui,
            "menu-trophy",
            "Longest without dying",
            text(&count(r.maps, "map")),
            &span(r.from, r.to),
        );
    }
    if let Some(u) = &s.upgrade {
        let about = format!(
            "{}: damage {}, toughness {}",
            date(u.at),
            percent(u.damage),
            percent(u.toughness)
        );
        moment(
            ui,
            "icon-level-up",
            "Biggest upgrade",
            text(&u.what),
            &about,
        );
    }
    if let Some(sale) = &s.sale {
        let answer = format!("{}, {}", sale.title, sale.price);
        moment(
            ui,
            "menu-market",
            "Best sale",
            text(&answer),
            &date(sale.at),
        );
    }
    if let Some(b) = &s.boss {
        let mut about = b.area.as_ref().map_or(String::new(), |a| format!("{a}, "));
        about.push_str(&format!("{}, of {} timed", date(b.at), b.of));
        moment(
            ui,
            "menu-events",
            "Fastest boss",
            text(&boss_times::shown(b.seconds)),
            &about,
        );
    }
    if let Some(d) = &s.longest_day {
        let mut about = date(d.at);
        if d.maps > 0 {
            about.push_str(&format!(", {}", count(d.maps, "map")));
        }
        if let Some((from, to)) = d.levels {
            about.push_str(&format!(", level {from} to {to}"));
        }
        moment(
            ui,
            "icon-journal",
            "Longest day",
            text(&road::duration(d.secs as f64)),
            &about,
        );
    }
}

/// What would fill the page further, in small print: there is something the
/// player can do about each.
fn missing(ui: &mut Ui, s: &Story) {
    if s.missing.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.label(RichText::new("Not here yet").color(MUTED));
    for m in &s.missing {
        let text = match m {
            Missing::Killer => {
                "What killed you most: take a picture of a death summary when the note asks (Death journal)."
            }
            Missing::Upgrade => {
                "Your biggest upgrade: import your character as it grows, and open My character's History once in a while to have the numbers worked out."
            }
            Missing::Sale => "Your best sale: say what sold when the Market's My shop asks.",
            Missing::Boss => "Your fastest boss: time your kills with the hourglass (Boss times).",
        };
        ui.add(egui::Label::new(RichText::new(text).small().color(MUTED)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_have_some_five_marks() {
        for (hours, apart) in [(1.0, 1), (9.0, 2), (31.0, 10), (96.0, 20), (400.0, 100)] {
            assert_eq!(hours_apart(hours), apart, "{hours}");
        }
    }

    #[test]
    fn a_change_is_told_with_its_sign() {
        assert_eq!(percent(0.384), "+38%");
        assert_eq!(percent(-0.02), "-2%");
        assert_eq!(percent(0.001), "the same");
        assert_eq!(percent(-0.001), "the same");
    }
}
