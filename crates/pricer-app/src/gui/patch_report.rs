//! The patch day report on screen: the note that asks whether to work the
//! character's numbers out again after an update, the note with what came of
//! it, and the report whole, at the top of My character's History tab.
//!
//! No window of its own, as every new screen: Ches wants as few as possible
//! (2026-12-26). The History tab, because the report is one more answer to
//! "why did my numbers change", and the charts below it are counted anew by
//! each update too.
//!
//! The app asks and never starts by itself (Ches, the same day): the work
//! takes minutes and 1 GB beside the game. The notes have the manners of the
//! other ones over the game (`super::news_note`: in town only, gone by
//! themselves); what they told stays in the tab. The work itself is
//! [`crate::patch_report`]'s.

use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};
use pricer_core::patch_report::{Changed, Kind, Report, Reports, Which, from_to, percent_words};
use serde_json::{Value, json};

use super::gem_icons::skill_label;
use super::news_note::NewsNote;
use super::optimizer::compare::{rotation_rows, sides_table};
use super::panel::{BAD, MUTED, PRICE, RISING};
use crate::patch_report::{Ask, Making};
use crate::pob_copy::Versions;

/// How the note's window is found; never seen.
const NOTE_TITLE: &str = "Orbglass: after a patch";
const NOTE_WIDTH: f32 = 420.0;

/// Causes the note names; the tab has them all.
const NOTED: usize = 2;

/// What is pressed in a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Compare,
    NotNow,
    See,
    Close,
}

/// What a note is of.
const ASKING: &str = "ask";
const DONE: &str = "done";

pub struct PatchDay {
    cache_dir: PathBuf,
    /// Reports are written: not in a trial run on the player's own files.
    keep: bool,
    /// The update there is no report of yet.
    waiting: Option<Versions>,
    /// Its question was answered in this run of the app, by its version: a
    /// trial run writes no answer down.
    answered: Option<String>,
    making: Option<Making>,
    failed: Option<String>,
    reports: Reports,
    /// A report made and not looked at yet.
    unseen: bool,
    /// "Compare" was pressed, for the app to start it with the build in use.
    wanted: bool,
    /// The report shown, by its versions (none: the newest).
    picked: Option<(String, String)>,
    /// The report was asked for: open when the tab is next drawn.
    unfold: bool,
    news: NewsNote<Press>,
}

impl PatchDay {
    pub fn new(cache_dir: PathBuf, keep: bool) -> PatchDay {
        let mut p = PatchDay {
            reports: crate::patch_report::load(&cache_dir),
            cache_dir,
            keep,
            waiting: None,
            answered: None,
            making: None,
            failed: None,
            unseen: false,
            wanted: false,
            picked: None,
            unfold: false,
            news: NewsNote::default(),
        };
        p.look();
        p
    }

    /// Looks whether an update waits for its report: at the start, and when
    /// the build calculations changed version.
    pub fn look(&mut self) {
        let waiting = crate::pob_copy::to_compare(&self.cache_dir)
            .filter(|v| self.answered.as_ref() != Some(&v.to.0));
        if waiting == self.waiting {
            return;
        }
        self.failed = None;
        self.news.clear();
        if waiting.is_some() {
            self.news.tell([ASKING.to_owned()]);
        }
        self.waiting = waiting;
    }

    /// The player answered for the update to `version`: it isn't asked
    /// about again.
    fn answer(&mut self, version: &str) {
        if self.keep
            && let Err(e) = crate::pob_copy::compared(&self.cache_dir, version)
        {
            tracing::warn!(error = format!("{e:#}"), "the patch report's answer");
        }
        self.answered = Some(version.to_owned());
        self.waiting = None;
        // One more came while this one was worked out: its turn.
        self.look();
    }

    /// Starts the report, if "Compare" was pressed. `ask`: the build in use
    /// and how it is counted; none without a build.
    pub fn start_wanted(&mut self, ctx: &egui::Context, ask: impl FnOnce(Versions) -> Option<Ask>) {
        if !std::mem::take(&mut self.wanted) || self.making.is_some() {
            return;
        }
        let Some(versions) = self.waiting.clone() else {
            return;
        };
        self.failed = None;
        match ask(versions) {
            Some(ask) => {
                let ctx = ctx.clone();
                self.making = Some(Making::start(ask, move || ctx.request_repaint()));
            }
            None => self.failed = Some("there is no build to compare yet".to_owned()),
        }
    }

    /// Takes in a report that is done.
    pub fn poll(&mut self) {
        let Some(ended) = self.making.as_ref().and_then(|m| m.progress().ended) else {
            return;
        };
        self.making = None;
        match ended {
            Ok(report) => {
                let to = report.to.clone();
                if self.keep
                    && let Err(e) = crate::patch_report::keep(&self.cache_dir, report.clone())
                {
                    tracing::warn!(error = format!("{e:#}"), "the patch report wasn't kept");
                }
                self.reports.add(report);
                self.picked = None;
                self.unseen = true;
                self.unfold = true;
                self.answer(&to);
                self.news.tell([DONE.to_owned()]);
            }
            // Still waiting: it can be tried again.
            Err(e) => self.failed = Some(e),
        }
    }

    pub fn busy(&self) -> bool {
        self.making.is_some() || self.wanted
    }

    /// Counted on the menu: a question, or a report not looked at.
    pub fn count(&self) -> usize {
        usize::from(self.unseen || self.waiting.is_some() && self.making.is_none())
    }

    /// Whether a note is on screen (see [`NewsNote::noting`]). `build`:
    /// there is a build to ask about.
    pub fn noting(&mut self, free: bool, build: bool) -> bool {
        let asks = self.waiting.is_some() && self.making.is_none();
        let unseen = self.unseen;
        let holds = move |id: &str| if id == DONE { unseen } else { asks };
        // Held back, not dropped, until there is one.
        self.news.noting(free && (build || !asks), holds, holds)
    }

    pub fn has_note(&self) -> bool {
        self.news.is_up()
    }

    pub fn pressed(&mut self, press: Option<Press>) {
        self.news.pressed(press);
    }

    pub fn take_press(&mut self) -> Option<Press> {
        self.news.take_press()
    }

    /// Does what was pressed; true when the History tab is to be opened.
    pub fn act(&mut self, press: Press) -> bool {
        self.news.close();
        match press {
            Press::Compare => self.wanted = true,
            // The question stays in the tab, and on the menu's count.
            Press::NotNow | Press::Close => {}
            Press::See => {
                self.unfold = true;
                return true;
            }
        }
        false
    }

    pub fn state(&self) -> Value {
        let at = self.making.as_ref().and_then(|m| m.progress().at);
        json!({
            "waiting": self.waiting.as_ref().map(|v| [&v.from.0, &v.to.0]),
            "making": at,
            "failed": self.failed,
            "unseen": self.unseen,
            "note": self.news.ids().first(),
            "reports": self.reports.reports,
        })
    }

    /// The report of `build` to show.
    fn report<'a>(&'a self, build: &'a str) -> Option<&'a Report> {
        let picked = |r: &&Report| {
            self.picked
                .as_ref()
                .is_some_and(|(from, to)| *from == r.from && *to == r.to)
        };
        self.reports
            .of(build)
            .find(picked)
            .or_else(|| self.reports.of(build).next())
    }
}

fn colour(change: f64) -> egui::Color32 {
    match percent_words(change).as_bytes()[0] {
        b'+' => RISING,
        b'-' => BAD,
        _ => MUTED,
    }
}

/// `Damage, Bossing with knives`.
fn damage_label(r: &Report) -> String {
    let of = r.damage_of.as_deref().or(r.skill.as_deref());
    of.map_or("Damage".to_owned(), |of| format!("Damage, {of}"))
}

/// The two numbers a character is told by, before and after.
fn headline(ui: &mut Ui, id: &str, r: &Report) {
    egui::Grid::new(id).num_columns(3).show(ui, |ui| {
        let rows = [
            (damage_label(r), r.damage, r.damage_change()),
            ("Toughness".to_owned(), r.toughness, r.toughness_change()),
        ];
        for (label, sides, change) in rows {
            ui.label(label);
            ui.label(from_to(sides));
            if let Some(c) = change {
                ui.label(RichText::new(percent_words(c)).strong().color(colour(c)));
            }
            ui.end_row();
        }
    });
    if let Some(why) = &r.problem {
        ui.label(
            RichText::new(format!("No damage to compare: {why}"))
                .small()
                .color(BAD),
        );
    }
}

/// `Multitrap (Poison Trap)`.
fn name_of(c: &Changed) -> String {
    match &c.piece.of {
        Some(of) => format!("{} ({of})", c.piece.name),
        None => c.piece.name.clone(),
    }
}

/// A piece's line, with its picture where it is a gem.
fn piece_label(ui: &mut Ui, c: &Changed, text: RichText) {
    match c.piece.kind {
        Kind::Skill | Kind::Support => {
            skill_label(ui, &c.piece.name, text);
        }
        Kind::Passive | Kind::Item => {
            ui.label(text);
        }
    }
}

/// The note's words and buttons.
pub fn note(ui: &mut Ui, p: &mut PatchDay) -> Option<Press> {
    let mut press = None;
    let done = p.news.ids().first().is_some_and(|id| id == DONE);
    let title = |ui: &mut Ui, text: String| {
        let mut x = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).strong().size(16.0).color(PRICE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                x = ui
                    .small_button("x")
                    .on_hover_text("It stays in My character, History")
                    .clicked();
            });
        });
        x
    };
    if done {
        let r = p.reports.reports.last()?;
        if title(ui, format!("Your character after {}", r.to)) {
            press = Some(Press::Close);
        }
        if r.nothing() {
            ui.label("The update changed none of your numbers.");
        } else {
            headline(ui, "patch-note", r);
            for c in r.causes().into_iter().take(NOTED) {
                let effect = c.effect.unwrap_or(0.0);
                ui.horizontal(|ui| {
                    piece_label(ui, c, RichText::new(name_of(c)));
                    ui.label(RichText::new(percent_words(effect)).color(colour(effect)));
                });
            }
        }
        ui.horizontal(|ui| {
            if ui.small_button("See what changed").clicked() {
                press = Some(Press::See);
            }
        });
    } else {
        let v = p.waiting.as_ref()?;
        if title(
            ui,
            format!("Damage and defence numbers updated for version {}", v.to.0),
        ) {
            press = Some(Press::NotNow);
        }
        ui.add(
            egui::Label::new(
                "See what the update did to your character? It takes a few minutes in the \
                 background, and you can keep playing.",
            )
            .wrap(),
        );
        ui.horizontal(|ui| {
            let plain = egui::Button::new("Compare");
            if super::look::main_button(ui, true, "Compare", plain).clicked() {
                press = Some(Press::Compare);
            }
            if ui.button("Not now").clicked() {
                press = Some(Press::NotNow);
            }
        });
    }
    p.news.stay(ui);
    press
}

/// The note in its own small window at the top of the game's screen.
pub fn note_window(ctx: &egui::Context, p: &mut PatchDay, game_title: &str) -> Option<Press> {
    let mut on = p.news.on;
    let press = super::placed::top_note(ctx, NOTE_TITLE, NOTE_WIDTH, &mut on, game_title, |ui| {
        note(ui, p)
    });
    p.news.on = on;
    press
}

/// The top of the History tab: the question, the work going on, and the
/// report of `build`. Nothing when there is none of them.
pub fn section(ui: &mut Ui, p: &mut PatchDay, build: &str) {
    let mut drawn = false;
    if let Some(making) = &p.making {
        drawn = true;
        let Versions { from, to } = &making.ask.versions;
        let at = making.progress().at.unwrap_or_default();
        let mut stop = false;
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.label(format!(
                "Comparing your character in {} and {}",
                from.0, to.0
            ));
            stop = ui.small_button("Stop").clicked();
        });
        ui.label(RichText::new(at).small().color(MUTED));
        if stop {
            p.making = None;
        }
    } else if let Some(v) = &p.waiting {
        drawn = true;
        let (from, to) = (v.from.0.clone(), v.to.0.clone());
        ui.label(
            RichText::new(format!(
                "The build numbers were updated from {from} to {to}."
            ))
            .strong(),
        );
        ui.label(
            RichText::new(
                "See what it did to your character, and which gem or passive it came from. It \
                 takes a few minutes in the background.",
            )
            .color(MUTED),
        );
        if let Some(e) = &p.failed {
            ui.colored_label(BAD, format!("It didn't work: {e}"));
        }
        ui.horizontal(|ui| {
            let plain = egui::Button::new("Compare");
            if super::look::main_button(ui, true, "Compare", plain).clicked() {
                p.wanted = true;
                p.news.close();
            }
            if ui
                .button("Don't compare this time")
                .on_hover_text("The app asks again after the next update")
                .clicked()
            {
                p.answer(&to);
            }
        });
    }
    if let Some(r) = p.report(build).cloned() {
        if drawn {
            super::look::separator(ui);
        }
        drawn = true;
        let change = match r.damage_change() {
            _ if r.nothing() => "nothing changed for you".to_owned(),
            Some(c) => format!("damage {}", percent_words(c)),
            None => "what changed for you".to_owned(),
        };
        // Folded once it was looked at: the tab is for the charts below.
        let open = std::mem::take(&mut p.unfold).then_some(true);
        let folded = egui::CollapsingHeader::new(
            RichText::new(format!("After the update to {}: {change}", r.to)).strong(),
        )
        .id_salt("patch-report")
        .open(open)
        .show(ui, |ui| {
            older(ui, p, build, &r);
            whole(ui, &r);
        });
        if folded.openness > 0.5 {
            p.unseen = false;
        }
    }
    if drawn {
        super::look::separator(ui);
    }
}

/// The reports before, when there are any.
fn older(ui: &mut Ui, p: &mut PatchDay, build: &str, shown: &Report) {
    let all: Vec<(String, String)> = p
        .reports
        .of(build)
        .map(|r| (r.from.clone(), r.to.clone()))
        .collect();
    if all.len() < 2 {
        return;
    }
    let words = |from: &str, to: &str| format!("{from} to {to}");
    egui::ComboBox::from_id_salt("patch-reports")
        .selected_text(words(&shown.from, &shown.to))
        .show_ui(ui, |ui| {
            for (from, to) in all {
                let on = shown.from == from && shown.to == to;
                if ui.selectable_label(on, words(&from, &to)).clicked() {
                    p.picked = Some((from, to));
                }
            }
        });
}

/// A report whole.
fn whole(ui: &mut Ui, r: &Report) {
    if r.nothing() {
        ui.label(format!(
            "Version {} counts your character just as {} did.",
            r.to, r.from
        ));
    } else {
        headline(ui, "patch-headline", r);
        // The one the headline is of is said.
        let rest: Vec<_> = r
            .rotations
            .iter()
            .filter(|x| Some(&x.name) != r.damage_of.as_ref())
            .cloned()
            .collect();
        if !rest.is_empty() {
            rotation_rows(ui, "patch-rotations", [&r.from, &r.to], &rest);
        }
    }
    causes(ui, r);
    let others = r.others();
    if !others.is_empty() {
        let title = match others.len() {
            1 => "1 other thing you use changed".to_owned(),
            n => format!("{n} other things you use changed"),
        };
        egui::CollapsingHeader::new(title)
            .id_salt("patch-others")
            .show(ui, |ui| {
                for c in others {
                    piece_label(ui, c, RichText::new(name_of(c)));
                    lines(ui, r, c);
                }
            });
    }
    if !r.rows.is_empty() {
        egui::CollapsingHeader::new(format!("Every stat that changed ({})", r.rows.len()))
            .id_salt("patch-stats")
            .show(ui, |ui| {
                sides_table(ui, "patch-stats-table", [&r.from, &r.to], &r.rows);
                if let Some(skill) = &r.skill {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("The damage lines are of")
                                .small()
                                .color(MUTED),
                        );
                        skill_label(ui, skill, RichText::new(skill).small());
                    });
                }
            });
    }
}

/// Which gems and passives the change in damage came from.
fn causes(ui: &mut Ui, r: &Report) {
    let causes = r.causes();
    let rest = r.rest();
    if causes.is_empty() && rest.is_none() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Where the damage changed").strong());
    for c in &causes {
        let effect = c.effect.unwrap_or(0.0);
        ui.horizontal(|ui| {
            piece_label(ui, c, RichText::new(name_of(c)));
            ui.label(
                RichText::new(percent_words(effect))
                    .strong()
                    .color(colour(effect)),
            );
        });
        lines(ui, r, c);
    }
    if let Some(rest) = rest {
        ui.horizontal(|ui| {
            ui.label(if causes.is_empty() {
                "No one support or passive"
            } else {
                "Everything else"
            });
            ui.label(
                RichText::new(percent_words(rest))
                    .strong()
                    .color(colour(rest)),
            );
        })
        .response
        .on_hover_text(
            "The skills' own numbers changed, or the app now counts something more exactly than \
             before",
        );
    }
}

/// A piece's words before and after, each with its sign so that nobody has
/// to tell the colours apart.
fn lines(ui: &mut Ui, r: &Report, c: &Changed) {
    ui.indent(
        ("patch-lines", &c.piece.name, c.piece.place, c.piece.id),
        |ui| {
            if let Some(which) = c.unknown_to {
                let version = match which {
                    Which::Before => &r.from,
                    Which::After => &r.to,
                };
                ui.label(
                    RichText::new(format!(
                        "Version {version} doesn't know it: counted without it"
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            if c.counted_anew() {
                ui.label(
                    RichText::new("Its text is the same, but it's counted differently now")
                        .small()
                        .color(MUTED),
                );
            }
            for l in &c.gone {
                ui.label(RichText::new(format!("- {l}")).small().color(BAD));
            }
            for l in &c.new {
                ui.label(RichText::new(format!("+ {l}")).small().color(RISING));
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> PatchDay {
        let mut p = PatchDay::new(PathBuf::from("none"), false);
        let v = |s: &str| (s.to_owned(), PathBuf::from(s));
        p.waiting = Some(Versions {
            from: v("0.27.0"),
            to: v("0.28.0"),
        });
        p.news.tell([ASKING.to_owned()]);
        p
    }

    #[test]
    fn the_question_waits_for_a_free_way_and_a_build_and_stays_in_the_tab() {
        let mut p = asked();
        assert!(!p.noting(false, true));
        assert!(!p.noting(true, false), "nobody to ask about yet");
        assert!(p.noting(true, true));
        assert!(!p.act(Press::NotNow));
        assert!(!p.noting(true, true), "asked once");
        assert_eq!(p.count(), 1, "still counted on the menu");
        p.answer("0.28.0");
        assert_eq!(p.count(), 0);
    }

    #[test]
    fn a_report_brings_up_its_note_until_it_is_seen() {
        let mut p = asked();
        p.reports.add(Report {
            to: "0.28.0".into(),
            ..Report::default()
        });
        p.unseen = true;
        p.answer("0.28.0");
        p.news.tell([DONE.to_owned()]);
        assert!(p.noting(true, true));
        assert!(p.act(Press::See), "opens the tab");
        p.unseen = false;
        assert_eq!(p.count(), 0);
    }
}
