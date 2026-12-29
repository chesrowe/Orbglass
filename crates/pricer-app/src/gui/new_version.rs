//! The alert that a newer version of the app is out (Ches, 2026-12-29): its
//! words, its buttons, and which versions were told of. When and where it
//! comes up is [`super::game_alerts`]'s, looking for releases the worker's
//! (`Worker::watch_releases`).
//!
//! With "Install updates automatically" on, a new version is installed
//! without a word and starts once nothing is open, which may take hours with
//! a window left open or a long search going: then the note offers to
//! restart at once. With it off, the note offers to install it.
//!
//! **Once a version.** There are days with several releases, and the app
//! starts anew in between, so the last one told of is written down.

use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};
use pricer_core::update::{Release, whats_changed};
use serde_json::{Value, json};

use super::news_note::NewsNote;
use super::panel::{BAD, MUTED, PRICE};

pub const NOTE_TITLE: &str = "Orbglass: a new version";
pub const NOTE_WIDTH: f32 = 420.0;

/// How many of its changes the note lists; its page has them all.
const LISTED: usize = 3;
/// The most letters of one: the note lies over the game.
const LETTERS: usize = 140;

/// What a press in the note asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Update,
    Restart,
    Page,
    Close,
}

/// How far the version told of has come.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// It is out, and nothing was done about it.
    Out,
    /// "Update now" was pressed.
    Downloading,
    /// It is in place, and starts once nothing in the app is open.
    Installed,
    /// It couldn't be installed: why.
    Failed(String),
}

pub struct NewVersion {
    release: Option<Release>,
    step: Step,
    /// This copy can be replaced: not a developer's build.
    can_install: bool,
    /// The last version told of (its tag).
    told: Option<String>,
    /// Where that is kept; none in a trial run on the player's own files.
    told_file: Option<PathBuf>,
    news: NewsNote<Press>,
}

impl NewVersion {
    pub fn new(cache_dir: &std::path::Path, keep: bool) -> NewVersion {
        let file = cache_dir.join("version-told.txt");
        NewVersion {
            release: None,
            step: Step::Out,
            can_install: false,
            told: std::fs::read_to_string(&file)
                .ok()
                .map(|t| t.trim().to_owned()),
            told_file: keep.then_some(file),
            news: NewsNote::default(),
        }
    }

    /// `release` is newer than this copy, and out. Said again at every look.
    pub fn found(&mut self, release: Release, can_install: bool) {
        // The same one as before: a download going on isn't started over.
        if self.release.as_ref().map(|r| &r.tag_name) == Some(&release.tag_name) {
            return;
        }
        self.can_install = can_install;
        self.take(release, Step::Out);
    }

    /// `release` was installed by itself and waits to be started.
    pub fn was_installed(&mut self, release: Release) {
        self.take(release, Step::Installed);
    }

    /// `release` came but couldn't be put in this copy's place.
    pub fn not_installed(&mut self, release: Release, why: String) {
        self.can_install = true;
        self.take(release, Step::Failed(why));
    }

    fn take(&mut self, release: Release, step: Step) {
        // One release at a time: an older one's note is out of date.
        self.news.clear();
        if self.told.as_ref() != Some(&release.tag_name) {
            self.news.tell([release.tag_name.clone()]);
        }
        self.step = step;
        self.release = Some(release);
    }

    /// "Update now" was pressed: what to download.
    pub fn download(&mut self) -> Option<Release> {
        let release = self.release.clone()?;
        self.step = Step::Downloading;
        Some(release)
    }

    /// The download asked for ended without an update. Said even though the
    /// version was told of: the player waits for it.
    pub fn failed(&mut self, why: &str) {
        // Settings' own "Update now" says so there.
        if self.step != Step::Downloading {
            return;
        }
        self.step = Step::Failed(why.to_owned());
        if !self.news.is_up()
            && let Some(r) = &self.release
        {
            self.news.tell([r.tag_name.clone()]);
        }
    }

    /// Nothing to tell any more: the alert was turned off, or the player
    /// asked for the update elsewhere.
    pub fn forget(&mut self) {
        self.news.clear();
    }

    /// Whether what there is to tell of only waits to be started.
    pub fn installed(&self) -> bool {
        self.step == Step::Installed
    }

    pub fn page(&self) -> Option<String> {
        self.release.as_ref().map(|r| r.html_url.clone())
    }

    /// Whether the note is on screen (see [`NewsNote::noting`]).
    pub fn noting(&mut self, free: bool) -> bool {
        let was_up = self.news.is_up();
        let tag = self.release.as_ref().map(|r| r.tag_name.as_str());
        let this = |id: &str| tag == Some(id);
        let up = self.news.noting(free, this, this);
        if up && !was_up {
            // Now, not when it was found: one still waiting for a town when
            // the app closes is told of next time.
            self.told = tag.map(str::to_owned);
            if let (Some(file), Some(tag)) = (&self.told_file, tag)
                && let Err(e) = std::fs::write(file, tag)
            {
                tracing::warn!(error = %e, "couldn't write down which version was told of");
            }
        }
        up
    }

    pub fn has_note(&self) -> bool {
        self.news.is_up()
    }

    pub fn close_note(&mut self) {
        self.news.close();
    }

    pub fn pressed(&mut self, press: Option<Press>) {
        self.news.pressed(press);
    }

    pub fn take_press(&mut self) -> Option<Press> {
        self.news.take_press()
    }

    pub fn state(&self) -> Value {
        json!({
            "version": self.release.as_ref().map(|r| &r.tag_name),
            "step": match &self.step {
                Step::Out => "out",
                Step::Downloading => "downloading",
                Step::Installed => "installed",
                Step::Failed(_) => "failed",
            },
            "waiting": self.news.waiting(),
            "note": self.news.is_up(),
            "told": self.told,
        })
    }
}

/// `text`, cut at a word's end when it is long.
fn short(text: &str) -> String {
    if text.chars().count() <= LETTERS {
        return text.to_owned();
    }
    let cut: String = text.chars().take(LETTERS).collect();
    let end = cut.rfind(' ').unwrap_or(cut.len());
    format!("{}...", cut[..end].trim_end_matches([',', '.', ':', ';']))
}

/// The note's words and buttons.
pub fn note(ui: &mut Ui, v: &mut NewVersion) -> Option<Press> {
    let release = v.release.as_ref()?;
    let version = release.tag_name.trim_start_matches(['v', 'V']);
    let mut press = None;
    ui.horizontal(|ui| {
        let title = match v.step {
            Step::Installed => format!("Orbglass {version} is ready"),
            _ => format!("Orbglass {version} is out"),
        };
        ui.label(RichText::new(title).strong().size(16.0).color(PRICE));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let later = if v.installed() {
                "It still starts by itself later"
            } else {
                "\"Check for updates\" in Settings finds it again"
            };
            if ui.small_button("x").on_hover_text(later).clicked() {
                press = Some(Press::Close);
            }
        });
    });
    let changes = whats_changed(release.body.as_deref().unwrap_or_default());
    for change in changes.iter().take(LISTED) {
        ui.add(egui::Label::new(format!("- {}", short(change))).wrap());
    }
    if changes.len() > LISTED {
        let more = format!("and {} more", changes.len() - LISTED);
        ui.label(RichText::new(more).color(MUTED));
    }
    let have = format!("You have {}.", pricer_net::VERSION);
    let (words, colour) = match &v.step {
        Step::Out => (have, MUTED),
        Step::Downloading => (
            "Downloading. The app restarts into it when it is done.".to_owned(),
            MUTED,
        ),
        Step::Installed => (
            "It starts by itself once no window of the app is open and nothing is running in it."
                .to_owned(),
            MUTED,
        ),
        Step::Failed(why) => (format!("It couldn't be installed: {why}"), BAD),
    };
    ui.add(egui::Label::new(RichText::new(words).color(colour)).wrap());
    ui.horizontal(|ui| {
        let main = match v.step {
            Step::Out if v.can_install => Some(("Update now", Press::Update)),
            Step::Failed(_) if v.can_install => Some(("Try again", Press::Update)),
            Step::Installed => Some(("Restart now", Press::Restart)),
            _ => None,
        };
        if v.step == Step::Downloading {
            ui.spinner();
        }
        if let Some((label, asks)) = main {
            let plain = egui::Button::new(label);
            if super::look::main_button(ui, true, label, plain).clicked() {
                press = Some(asks);
            }
        }
        if ui
            .button("What's new")
            .on_hover_text("Opens this version's page in your browser")
            .clicked()
        {
            press = Some(Press::Page);
        }
    });
    v.news.stay(ui);
    press
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.to_owned(),
            html_url: format!("https://example.com/{tag}"),
            assets: Vec::new(),
            body: None,
        }
    }

    #[test]
    fn each_version_is_told_of_once_even_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = NewVersion::new(dir.path(), true);
        v.found(release("v9.0.1"), true);
        assert!(!v.noting(false), "in a map");
        // Closed before it was told of: told of by the next run.
        let mut v = NewVersion::new(dir.path(), true);
        v.found(release("v9.0.1"), true);
        assert!(v.noting(true));
        v.close_note();
        v.found(release("v9.0.1"), true);
        assert!(!v.noting(true), "found again at the next look");
        let mut v = NewVersion::new(dir.path(), true);
        v.found(release("v9.0.1"), true);
        assert!(!v.noting(true), "and by the next run");
        v.found(release("v9.0.2"), true);
        assert!(v.noting(true), "the one after it is news");
    }

    #[test]
    fn a_newer_one_takes_the_place_of_one_still_waiting() {
        let mut v = NewVersion::new(std::path::Path::new("none"), false);
        v.found(release("v9.0.1"), true);
        v.found(release("v9.0.2"), true);
        assert!(v.noting(true));
        assert_eq!(v.page().unwrap(), "https://example.com/v9.0.2");
        v.close_note();
        assert!(!v.noting(true), "one note, not two");
    }

    #[test]
    fn a_download_that_fails_is_said_though_the_version_was_told_of() {
        let mut v = NewVersion::new(std::path::Path::new("none"), false);
        v.found(release("v9.0.1"), true);
        // Settings' own update failed: said there.
        v.failed("no connection");
        assert_eq!(v.step, Step::Out);
        assert!(v.noting(true));
        assert!(v.download().is_some());
        v.close_note();
        // The next look finds the same one: the download goes on.
        v.found(release("v9.0.1"), true);
        assert_eq!(v.step, Step::Downloading);
        v.failed("no connection");
        assert!(v.noting(true));
        assert_eq!(v.step, Step::Failed("no connection".to_owned()));
    }

    #[test]
    fn a_long_change_is_cut_at_a_word() {
        assert_eq!(short("Short."), "Short.");
        let long = short(&"word ".repeat(60));
        assert!(long.ends_with("word..."), "{long}");
        assert!(long.chars().count() <= LETTERS + 3);
    }
}
