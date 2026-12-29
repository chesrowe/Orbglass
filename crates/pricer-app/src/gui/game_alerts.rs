//! The alerts over the game: the one place that says when a background
//! watch may tell of something, where its note goes, and that only one is up
//! at a time. A new kind of alert is a row in [`Alert`] and an arm in each
//! `match` below; the compiler names every one that is missing.
//!
//! What each of them says and does stays with its own screen (`flips`,
//! `upgrade_watch`, `patch_report`, `new_version`), and how long one waits
//! and stays is [`super::news_note`]'s. Before this (2026-12-29) every watch
//! had a copy of all of it, and each copy had to name all the others to keep
//! out of their way.
//!
//! The note after a death isn't one of these: it comes up in a map, where
//! the player died, and stays until its picture is taken. These wait for it.
//! (`pricer_core::alerts` is another thing: which favourites' prices moved.)

use std::sync::atomic::Ordering;

use eframe::egui::{self, Ui};

use super::panel::Content;
use super::textures::Icons;
use super::{Anchor, App, Open, flips, market, menu, new_version, patch_report, placed};
use super::{upgrade_watch, win};

/// What there is to tell of. In order of who goes first when several wait: a
/// bargain is gone in minutes, a new version isn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Upgrade,
    Flip,
    Patch,
    Version,
}

impl Alert {
    pub const ALL: [Alert; 4] = [Alert::Upgrade, Alert::Flip, Alert::Patch, Alert::Version];

    /// Its window's title. Never seen (the window has no title bar): it is
    /// how the window is found.
    fn window_title(self) -> &'static str {
        match self {
            Alert::Upgrade => upgrade_watch::NOTE_TITLE,
            Alert::Flip => flips::NOTE_TITLE,
            Alert::Patch => patch_report::NOTE_TITLE,
            Alert::Version => new_version::NOTE_TITLE,
        }
    }

    /// How wide it is, in points. Its height is what its words take.
    fn width(self) -> f32 {
        match self {
            Alert::Upgrade => upgrade_watch::NOTE_WIDTH,
            Alert::Flip => flips::NOTE_WIDTH,
            Alert::Patch => patch_report::NOTE_WIDTH,
            Alert::Version => new_version::NOTE_WIDTH,
        }
    }

    /// Its name in the harness's `state` (`/panel/content/kind`).
    pub fn state_name(self) -> &'static str {
        match self {
            Alert::Upgrade => "upgrade_note",
            Alert::Flip => "flip_note",
            Alert::Patch => "patch_note",
            Alert::Version => "version_note",
        }
    }
}

/// Who has the words of each alert. Borrowed apart from the rest of the app,
/// as a scripted run draws them inside the panel.
pub struct Tellers<'a> {
    pub upgrades: &'a mut upgrade_watch::Upgrades,
    pub flips: &'a mut flips::FlipsTab,
    pub patch: &'a mut patch_report::PatchDay,
    pub version: &'a mut new_version::NewVersion,
    pub icons: &'a mut Icons,
}

/// Draws `alert`'s words and buttons. A press is kept by its teller, for
/// [`App::show_alerts`] to act on.
pub fn draw(ui: &mut Ui, alert: Alert, t: &mut Tellers<'_>) {
    match alert {
        Alert::Upgrade => {
            let press = upgrade_watch::note(ui, t.upgrades);
            t.upgrades.pressed(press);
        }
        Alert::Flip => {
            let press = flips::note(ui, t.flips, t.icons);
            t.flips.pressed(press);
        }
        Alert::Patch => {
            let press = patch_report::note(ui, t.patch);
            t.patch.pressed(press);
        }
        Alert::Version => {
            let press = new_version::note(ui, t.version);
            t.version.pressed(press);
        }
    }
}

impl App {
    /// Every alert that has something to tell, over the game (in the panel
    /// in a scripted run, which has no game), and what is pressed in it.
    /// Called each frame, after the watches took in what they found.
    pub(super) fn show_alerts(&mut self, ctx: &egui::Context) {
        let scripted = self.preview.is_some() || self.harness.is_some();
        for alert in Alert::ALL {
            self.show_alert(ctx, alert, scripted);
        }
        if !Alert::ALL.into_iter().any(|a| self.alert_up(a)) {
            // The next one finds the game's screen anew.
            self.alert_on = None;
        }
    }

    fn alert_up(&self, alert: Alert) -> bool {
        match alert {
            Alert::Upgrade => self.upgrades.has_note(),
            Alert::Flip => self.market.flips.has_note(),
            Alert::Patch => self.build_win.history.patch.has_note(),
            Alert::Version => self.new_version.has_note(),
        }
    }

    /// Whether `alert` may come up now: in a town or a hideout, with nothing
    /// else of the app's in the way. (With no log to tell where the player
    /// is, at once: better than never.)
    fn way_is_free(&self, alert: Alert, in_front: bool) -> bool {
        // What it would tell of is on screen already, or about to be.
        let needless = match alert {
            Alert::Upgrade => self.trader.open,
            Alert::Flip => self.market.shows_flips(),
            Alert::Patch => self.on_screen(menu::Entry::History),
            // An installed version starts by itself the moment nothing holds
            // it back: only one that is held back is worth a word.
            Alert::Version => self.new_version.installed() && self.idle(),
        };
        in_front
            && !needless
            && self.open.is_none()
            && !self.deaths.noting()
            && !Alert::ALL
                .into_iter()
                .any(|a| a != alert && self.alert_up(a))
            && self.road.resting() != Some(false)
    }

    fn show_alert(&mut self, ctx: &egui::Context, alert: Alert, scripted: bool) {
        let in_front = scripted || self.shared.game_in_front.load(Ordering::Relaxed);
        let free = self.way_is_free(alert, in_front);
        let up = match alert {
            Alert::Upgrade => self.upgrades.noting(free),
            Alert::Flip => self.market.flips.noting(free),
            Alert::Patch => {
                // As `show_patch_day` found it this frame.
                let build = self.pob.path().is_some();
                self.build_win.history.patch.noting(free, build)
            }
            Alert::Version => self.new_version.noting(free),
        };
        let in_panel =
            matches!(&self.open, Some(o) if matches!(o.content, Content::Alert(a) if a == alert));
        if !up {
            if in_panel {
                self.open = None;
            }
            return;
        }
        if scripted {
            if self.open.is_none() {
                let anchor = Anchor {
                    area: win::work_area_at(0, 0),
                };
                self.open = Some(Open::new(0, None, Content::Alert(alert), anchor));
            }
        } else if in_front {
            let game_title = self.config().window_title;
            let mut on = self.alert_on;
            let mut tellers = Tellers {
                upgrades: &mut self.upgrades,
                flips: &mut self.market.flips,
                patch: &mut self.build_win.history.patch,
                version: &mut self.new_version,
                icons: &mut self.icons,
            };
            let (title, width) = (alert.window_title(), alert.width());
            placed::top_note(ctx, title, width, &mut on, &game_title, |ui| {
                draw(ui, alert, &mut tellers);
            });
            self.alert_on = on;
        }
        self.act_on_alert(ctx, alert, in_panel);
    }

    /// Does what was pressed in `alert`, if anything.
    fn act_on_alert(&mut self, ctx: &egui::Context, alert: Alert, in_panel: bool) {
        // A window that opens takes the panel over in a scripted run, so the
        // panel the note was in mustn't be closed as well.
        let opened = match alert {
            Alert::Upgrade => {
                let Some(press) = self.upgrades.take_press() else {
                    return;
                };
                self.upgrades.close_note();
                let open = press == upgrade_watch::Press::Open;
                if open {
                    self.show_entry(menu::Entry::Trader);
                }
                open
            }
            Alert::Flip => {
                let Some(press) = self.market.flips.take_press() else {
                    return;
                };
                self.market.flips.close_note();
                let open = press == flips::Press::Open;
                if open {
                    self.market.flips.show_items();
                    self.market.open = false;
                    self.menu_pick(menu::Entry::Market);
                    self.market
                        .bring_up(market::FLIPS, &mut self.market_window.fold);
                }
                open
            }
            Alert::Patch => {
                let patch = &mut self.build_win.history.patch;
                let Some(press) = patch.take_press() else {
                    return;
                };
                let open = patch.act(press);
                if open {
                    self.show_entry(menu::Entry::History);
                }
                open
            }
            Alert::Version => {
                let Some(press) = self.new_version.take_press() else {
                    return;
                };
                self.new_version_press(ctx, press);
                // Reading what's new, or the download: the note stays.
                if self.new_version.has_note() {
                    return;
                }
                false
            }
        };
        if !opened && in_panel {
            self.open = None;
        }
    }

    fn new_version_press(&mut self, ctx: &egui::Context, press: new_version::Press) {
        use new_version::Press;
        match press {
            Press::Close => self.new_version.close_note(),
            Press::Page => {
                if let Some(url) = self.new_version.page() {
                    self.market_use(market::MarketUse::Open(url));
                }
            }
            Press::Update => {
                // Offered only where there is a program to replace.
                if let Some(exe) = self.exe.clone()
                    && let Some(release) = self.new_version.download()
                {
                    let contact = self.config().contact_email;
                    self.worker.install_update(contact, release, exe);
                }
            }
            Press::Restart => {
                self.new_version.close_note();
                // Read at the next frame's start.
                self.restart_now = true;
                ctx.request_repaint();
            }
        }
    }
}
