//! A window of the app's own around one of its screens: its title bar, the
//! row of tabs where it holds several (`menu::Entry::TABBED`), where it was
//! left, its folding, and when it takes the keyboard.
//!
//! Every screen used to have a window of its own and its own copy of all
//! this. Ches (2026-12-26) asked for as few windows as possible, so related
//! screens are tabs of one ([`crate::window_tabs`] has the rules), moved
//! here a window at a time.
//!
//! **Presses wait for the next frame.** A press (a tab, a menu row, a
//! hotkey) is only noted ([`Act`]) and done before the next frame's windows
//! are drawn. The screens are drawn one after another, so a press done at
//! once could have two of them drawn in the same window in one frame, or
//! none, and a window not drawn for one frame is closed and made again by
//! egui: a flicker, and its place lost.

use super::*;

/// What is asked of a screen or a window with tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    /// Its menu row or hotkey: opens it, or closes it when open.
    Press,
    /// Shown, whether it was or not.
    Show,
    /// A tab lifted out into a window of its own.
    Lift,
    /// ... and back into the window's tabs.
    PutBack,
    /// The close button of the window it is in.
    Close,
}

/// A tab in the row.
pub(super) struct Tab {
    pub entry: menu::Entry,
    /// It is what the window shows.
    pub current: bool,
    /// It is in a window of its own.
    pub out: bool,
    pub news: usize,
    pub note: Option<&'static str>,
    pub keys: String,
}

impl Tab {
    /// As it is drawn; `lift`: the current one has the arrow.
    fn face(&self, lift: bool) -> Face {
        let mut tip = if self.out {
            "In a window of its own. Click to bring it back here".to_owned()
        } else {
            self.entry.tip().to_owned()
        };
        if !self.keys.is_empty() {
            tip = format!("{tip} ({})", self.keys);
        }
        Face {
            name: self.entry.tab_label(),
            icon: self.entry.icon(),
            tip,
            current: self.current,
            out: self.out,
            lift,
            news: self.news,
            note: self.note,
        }
    }
}

/// An open window, from one frame to the next.
#[derive(Default)]
pub(super) struct Kept {
    placed: Placed,
    /// It has the exe's icon.
    iconed: bool,
    /// It has the keyboard, for a box typed in.
    keyboard: bool,
    /// Drawn this frame; one that isn't was closed.
    drawn: bool,
}

/// How a window looks and where it is kept.
struct Frame {
    title: &'static str,
    /// In points: its size when it has never been given one, and its least.
    size: [f32; 2],
    min: [f32; 2],
    place: Place,
}

/// Where a window's place is kept.
enum Place {
    /// In the config.
    Config(fn(&mut Config) -> [&mut i32; 4]),
    /// Until the app closes, opened here at first: for tabs seldom lifted
    /// out, which aren't worth four settings each.
    Run([i32; 2]),
}

/// What a window's bar says: how the screen in it is doing (`told`) while the
/// window is folded up to that bar, the window's name otherwise. `told` can be
/// no more than the screen's own name (`own`), which would hide what window
/// it is a tab of.
fn bar_name<'a>(folded: bool, told: Option<&'a str>, own: &str, window: &'a str) -> &'a str {
    told.filter(|t| folded && *t != own).unwrap_or(window)
}

/// The window as Windows is asked for it. Apart from [`App::draw_window`] so
/// that a test can look at it.
fn builder(look: &Frame, fold: &mut title_bar::Fold) -> egui::ViewportBuilder {
    title_bar::undecorated(egui::ViewportBuilder::default())
        .with_title(look.title)
        // Over the game: a window that isn't opens behind it, and the menu
        // seems to do nothing at the first click (PR 193).
        .with_always_on_top()
        // The game keeps the keyboard (but while a box is typed in).
        .with_active(false)
        .with_inner_size(look.size)
        .with_min_inner_size(fold.least(look.min))
}

/// The window `entry` is drawn in when it is its own (a window with tabs,
/// or a tab lifted out).
fn frame(entry: menu::Entry) -> Frame {
    match entry {
        menu::Entry::Character => Frame {
            title: menu::Entry::Character.label(),
            // The passive tree (900 wide in a window of its own) with the
            // character's sheet beside it.
            size: [1280.0, 860.0],
            min: [560.0, 420.0],
            place: Place::Config(|c| {
                [
                    &mut c.character_window_x,
                    &mut c.character_window_y,
                    &mut c.character_window_width,
                    &mut c.character_window_height,
                ]
            }),
        },
        menu::Entry::Upgrades => Frame {
            title: menu::Entry::Upgrades.label(),
            // Wide enough for the Trader's rows, tall enough for the
            // optimizer's set-up (720 and 820 in windows of their own).
            size: [740.0, 840.0],
            min: [480.0, 380.0],
            place: Place::Config(|c| {
                [
                    &mut c.upgrades_window_x,
                    &mut c.upgrades_window_y,
                    &mut c.upgrades_window_width,
                    &mut c.upgrades_window_height,
                ]
            }),
        },
        menu::Entry::Crafting => Frame {
            title: menu::Entry::Crafting.label(),
            // The advisor's item beside its steps, as in the picture Ches
            // approved.
            size: [1000.0, 740.0],
            min: [420.0, 360.0],
            place: Place::Config(|c| {
                [
                    &mut c.crafting_window_x,
                    &mut c.crafting_window_y,
                    &mut c.crafting_window_width,
                    &mut c.crafting_window_height,
                ]
            }),
        },
        menu::Entry::Advisor => Frame {
            title: menu::Entry::Advisor.label(),
            size: [1000.0, 700.0],
            min: [420.0, 360.0],
            place: Place::Run([660, 120]),
        },
        menu::Entry::Making => Frame {
            title: menu::Entry::Making.label(),
            size: [1000.0, 700.0],
            min: [420.0, 360.0],
            place: Place::Run([670, 130]),
        },
        menu::Entry::Craft => Frame {
            title: craft::WINDOW_TITLE,
            size: [560.0, 760.0],
            min: [420.0, 360.0],
            place: Place::Run([680, 140]),
        },
        menu::Entry::Checkup => Frame {
            title: checkup::WINDOW_TITLE,
            size: [440.0, 640.0],
            min: checkup::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.checkup_window_x,
                    &mut c.checkup_window_y,
                    &mut c.checkup_window_width,
                    &mut c.checkup_window_height,
                ]
            }),
        },
        menu::Entry::Sheet => Frame {
            title: sheet::WINDOW_TITLE,
            size: [360.0, 800.0],
            min: sheet::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.sheet_window_x,
                    &mut c.sheet_window_y,
                    &mut c.sheet_window_width,
                    &mut c.sheet_window_height,
                ]
            }),
        },
        menu::Entry::Items => Frame {
            title: items::WINDOW_TITLE,
            size: [560.0, 720.0],
            min: items::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.items_window_x,
                    &mut c.items_window_y,
                    &mut c.items_window_width,
                    &mut c.items_window_height,
                ]
            }),
        },
        menu::Entry::Skills => Frame {
            title: skills::WINDOW_TITLE,
            size: [640.0, 760.0],
            min: skills::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.skills_window_x,
                    &mut c.skills_window_y,
                    &mut c.skills_window_width,
                    &mut c.skills_window_height,
                ]
            }),
        },
        menu::Entry::Tree => Frame {
            title: tree::WINDOW_TITLE,
            size: [900.0, 800.0],
            min: tree::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.pob_tree_window_x,
                    &mut c.pob_tree_window_y,
                    &mut c.pob_tree_window_width,
                    &mut c.pob_tree_window_height,
                ]
            }),
        },
        menu::Entry::Rotation => Frame {
            title: rotation::WINDOW_TITLE,
            size: [640.0, 620.0],
            min: rotation::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.rotation_window_x,
                    &mut c.rotation_window_y,
                    &mut c.rotation_window_width,
                    &mut c.rotation_window_height,
                ]
            }),
        },
        menu::Entry::PobConfig => Frame {
            title: pob_config::WINDOW_TITLE,
            size: [460.0, 820.0],
            min: pob_config::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.pob_config_window_x,
                    &mut c.pob_config_window_y,
                    &mut c.pob_config_window_width,
                    &mut c.pob_config_window_height,
                ]
            }),
        },
        menu::Entry::Calcs => Frame {
            title: calcs::WINDOW_TITLE,
            size: [560.0, 820.0],
            min: calcs::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.calcs_window_x,
                    &mut c.calcs_window_y,
                    &mut c.calcs_window_width,
                    &mut c.calcs_window_height,
                ]
            }),
        },
        menu::Entry::Build => Frame {
            title: build::WINDOW_TITLE,
            size: [520.0, 560.0],
            min: build::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.build_window_x,
                    &mut c.build_window_y,
                    &mut c.build_window_width,
                    &mut c.build_window_height,
                ]
            }),
        },
        menu::Entry::Optimizer => Frame {
            title: optimizer::WINDOW_TITLE,
            // Wide enough for two change toggles side by side and the
            // results' columns (the mockup Ches approved is 600 wide).
            size: [600.0, 820.0],
            min: optimizer::MIN_SIZE,
            place: Place::Config(|c| {
                [
                    &mut c.optimizer_window_x,
                    &mut c.optimizer_window_y,
                    &mut c.optimizer_window_width,
                    &mut c.optimizer_window_height,
                ]
            }),
        },
        menu::Entry::Trader => Frame {
            title: trader::WINDOW_TITLE,
            size: [720.0, 760.0],
            min: [480.0, 320.0],
            place: Place::Config(|c| {
                [
                    &mut c.trader_window_x,
                    &mut c.trader_window_y,
                    &mut c.trader_window_width,
                    &mut c.trader_window_height,
                ]
            }),
        },
        menu::Entry::Progress => Frame {
            title: menu::Entry::Progress.label(),
            // Its six tabs in one row, their words at full size.
            size: [720.0, 760.0],
            min: [400.0, 300.0],
            place: Place::Config(|c| {
                [
                    &mut c.road_window_x,
                    &mut c.road_window_y,
                    &mut c.road_window_width,
                    &mut c.road_window_height,
                ]
            }),
        },
        menu::Entry::Setup => Frame {
            title: menu::Entry::Setup.label(),
            size: [600.0, 760.0],
            min: [420.0, 360.0],
            place: Place::Config(|c| {
                [
                    &mut c.settings_window_x,
                    &mut c.settings_window_y,
                    &mut c.settings_window_width,
                    &mut c.settings_window_height,
                ]
            }),
        },
        menu::Entry::History => Frame {
            title: menu::Entry::History.label(),
            size: [640.0, 720.0],
            min: build::MIN_SIZE,
            place: Place::Run([700, 180]),
        },
        menu::Entry::Campaign => Frame {
            title: campaign::WINDOW_TITLE,
            size: [520.0, 700.0],
            min: [360.0, 300.0],
            place: Place::Run([560, 180]),
        },
        menu::Entry::Road => Frame {
            title: road::WINDOW_TITLE,
            size: [440.0, 540.0],
            min: road::MIN_SIZE,
            place: Place::Run([580, 200]),
        },
        menu::Entry::Maps => Frame {
            title: menu::Entry::Maps.label(),
            size: [440.0, 540.0],
            min: road::MIN_SIZE,
            place: Place::Run([600, 220]),
        },
        menu::Entry::Deaths => Frame {
            title: menu::Entry::Deaths.label(),
            size: [440.0, 540.0],
            min: road::MIN_SIZE,
            place: Place::Run([620, 240]),
        },
        menu::Entry::BossTimes => Frame {
            title: menu::Entry::BossTimes.label(),
            size: [440.0, 540.0],
            min: road::MIN_SIZE,
            place: Place::Run([640, 260]),
        },
        menu::Entry::Story => Frame {
            title: menu::Entry::Story.label(),
            // The whole page but its last lines, for a picture of it.
            size: [640.0, 860.0],
            min: road::MIN_SIZE,
            place: Place::Run([660, 120]),
        },
        menu::Entry::Settings => Frame {
            title: settings::WINDOW_TITLE,
            size: [560.0, 680.0],
            min: settings::MIN_SIZE,
            place: Place::Run([660, 160]),
        },
        menu::Entry::LootFilter => Frame {
            title: loot_filter::WINDOW_TITLE,
            size: [560.0, 760.0],
            min: [420.0, 320.0],
            place: Place::Run([680, 140]),
        },
        // The others have their own code in `app_windows.rs` still.
        other => unreachable!("{} isn't drawn here", other.label()),
    }
}

/// The window with tabs that `entry` is one of.
pub(super) fn group_of(entry: menu::Entry) -> Option<menu::Entry> {
    menu::Entry::TABBED
        .iter()
        .find_map(|(window, tabs)| tabs.contains(&entry).then_some(*window))
}

/// Whether what `entry`'s row or key does is worked out here.
pub(super) fn is_asked(entry: menu::Entry) -> bool {
    let window = menu::Entry::TABBED.iter().any(|(w, _)| *w == entry);
    window || entry == menu::Entry::Sheet || group_of(entry).is_some()
}

/// Whether a tab of My character has the plan's Save and Drop on it (the
/// character's sheet beside it has them for the others).
fn has_plan(tab: menu::Entry) -> bool {
    use menu::Entry::{Calcs, Checkup, Items, Skills, Tree};
    matches!(tab, Checkup | Items | Skills | Tree | Calcs)
}

impl App {
    /// Whether `entry`, one of the screens drawn here, is on screen.
    fn open_flag(&mut self, entry: menu::Entry) -> Option<&mut bool> {
        match entry {
            menu::Entry::Optimizer => Some(&mut self.optimizer.open),
            menu::Entry::Trader => Some(&mut self.trader.open),
            menu::Entry::Checkup => Some(&mut self.checkup.open),
            menu::Entry::Items => Some(&mut self.items.open),
            menu::Entry::Skills => Some(&mut self.skills.open),
            menu::Entry::Tree => Some(&mut self.pob_tree.open),
            menu::Entry::Rotation => Some(&mut self.rotation.open),
            menu::Entry::PobConfig => Some(&mut self.pob_config.open),
            menu::Entry::Calcs => Some(&mut self.calcs.open),
            menu::Entry::Build => Some(&mut self.build_win.open),
            menu::Entry::Campaign => Some(&mut self.campaign.open),
            menu::Entry::Road => Some(&mut self.road.open),
            menu::Entry::LootFilter => Some(&mut self.loot_filter.open),
            menu::Entry::Craft => Some(&mut self.craft.open),
            menu::Entry::Advisor => Some(&mut self.advisor.open),
            menu::Entry::Making => Some(&mut self.maker.open),
            _ => None,
        }
    }

    /// Shows a screen, opening its window if needed; never closes it.
    pub(super) fn show_entry(&mut self, entry: menu::Entry) {
        if self.harness.is_some() && self.in_panel() {
            // In the panel, where a pick always opens.
            self.menu_pick(entry);
        } else {
            self.window_asks.push((entry, Act::Show));
        }
    }

    /// The tab the window `window` shows, or would open on.
    pub(super) fn last_tab(&self, window: menu::Entry) -> menu::Entry {
        self.tabbed
            .iter()
            .find(|(w, _)| *w == window)
            .map_or(window, |(_, tabs)| tabs.last())
    }

    /// Does what was pressed since the last frame, and tells each screen
    /// whether it is on screen for this one. A preview or harness run has
    /// its screens in the panel, opened there.
    pub(super) fn do_window_asks(&mut self, ctx: &egui::Context) {
        if self.in_panel() {
            self.window_asks.clear();
            return;
        }
        let mut settings_closed = false;
        for (entry, mut act) in std::mem::take(&mut self.window_asks) {
            // The Settings' key and row never close them, half typed in as
            // they may be. They only bring them up.
            let up = match entry {
                menu::Entry::Settings => self.on_screen(entry),
                menu::Entry::Setup => self.shown_tab(entry).is_some(),
                _ => false,
            };
            if act == Act::Press && up {
                act = Act::Show;
            }
            settings_closed |= entry == menu::Entry::Settings && act == Act::Close;
            if entry == menu::Entry::Sheet {
                self.do_sheet_ask(act);
                continue;
            }
            let Some((window, tabs)) = self
                .tabbed
                .iter_mut()
                .find(|(w, tabs)| *w == entry || tabs.has(entry))
            else {
                continue;
            };
            match act {
                Act::Press if *window == entry => tabs.press_window(),
                Act::Press => tabs.press(entry),
                Act::Show => tabs.show(entry),
                Act::Lift => tabs.lift(entry),
                Act::PutBack => tabs.put_back(entry),
                Act::Close => tabs.close(entry),
            }
            // Something is to be seen in it: a folded window opens out. (A
            // lifted tab leaves its window folded or not, as it was.)
            if matches!(act, Act::Press | Act::Show | Act::PutBack) {
                let at = if tabs.is_out(entry) { entry } else { *window };
                if let Some(kept) = self.kept_windows.get_mut(&at) {
                    kept.placed.fold.open_out();
                }
            }
        }
        let shown: Vec<(menu::Entry, bool)> = menu::Entry::TABBED
            .iter()
            .zip(&self.tabbed)
            .flat_map(|((_, all), (_, tabs))| all.iter().map(|e| (*e, tabs.on_screen(*e))))
            .collect();
        for (entry, on) in shown {
            if let Some(open) = self.open_flag(entry) {
                *open = on;
            }
        }
        // The history is kept in the Build screen's state.
        self.build_win.open |= self.on_screen(menu::Entry::History);
        self.keep_settings(ctx, settings_closed);
        // (Worked out while the window is folded or on any tab: it is a
        // glance away, and PoB answers it with the tab's own numbers.)
        self.sheet.open = self.sheet_out || self.sheet_beside();
    }

    /// The character's sheet isn't one of My character's tabs but beside
    /// whichever is shown, so its key and buttons have rules of their own:
    /// as a tab's, they show it where it is or put it away.
    fn do_sheet_ask(&mut self, act: Act) {
        let window = menu::Entry::Character;
        match act {
            Act::Press if self.sheet_out => self.sheet_out = false,
            Act::Press if self.sheet_beside() => self.press_window(window),
            Act::Close => self.sheet_out = false,
            Act::Lift => self.sheet_out = true,
            Act::Show if self.sheet_out => {}
            Act::Press | Act::Show | Act::PutBack => {
                self.sheet_out = false;
                self.show_sidebar(true);
                if self.shown_tab(window).is_none() {
                    self.press_window(window);
                }
            }
        }
        if matches!(act, Act::Press | Act::Show | Act::PutBack) {
            let at = if self.sheet_out {
                menu::Entry::Sheet
            } else {
                window
            };
            if let Some(kept) = self.kept_windows.get_mut(&at) {
                kept.placed.fold.open_out();
            }
        }
    }

    fn press_window(&mut self, window: menu::Entry) {
        for (w, tabs) in &mut self.tabbed {
            if *w == window {
                tabs.press_window();
            }
        }
    }

    /// Whether `entry`, a tab, is drawn somewhere.
    pub(super) fn on_screen(&self, entry: menu::Entry) -> bool {
        self.tabbed.iter().any(|(_, tabs)| tabs.on_screen(entry))
    }

    /// The Settings are made when they are first shown, and saved and dropped
    /// when they are closed, on whichever tab their window was. (Not when
    /// only the tab beside them is shown: they are half done then.) What
    /// can't be saved brings them back up, saying why.
    fn keep_settings(&mut self, ctx: &egui::Context, closed: bool) {
        let settings = menu::Entry::Settings;
        if self.on_screen(settings) {
            if self.settings.is_none() {
                self.new_settings();
            }
            return;
        }
        let window = self.shown_tab(menu::Entry::Setup).is_some();
        // Closed with the window still up: they had one of their own.
        if (closed || !window) && !self.leave_settings(ctx) {
            for (_, tabs) in &mut self.tabbed {
                if tabs.has(settings) {
                    tabs.show(settings);
                }
            }
        }
    }

    /// The tab a window with tabs is open on.
    fn shown_tab(&self, window: menu::Entry) -> Option<menu::Entry> {
        let (_, tabs) = self.tabbed.iter().find(|(w, _)| *w == window)?;
        tabs.shown()
    }

    /// The character's sheet is on screen beside My character's tabs.
    fn sheet_beside(&self) -> bool {
        let open = self.shown_tab(menu::Entry::Character).is_some();
        open && !self.sheet_out && self.config().sheet_sidebar
    }

    /// My character, or anything that is part of it, is open.
    pub(super) fn character_open(&self) -> bool {
        self.sheet.open
            || self.checkup.open
            || self.items.open
            || self.skills.open
            || self.pob_tree.open
            || self.rotation.open
            || self.pob_config.open
            || self.calcs.open
            || self.build_win.open
    }

    fn show_sidebar(&mut self, on: bool) {
        if self.config().sheet_sidebar != on {
            self.change_config("the character's sheet beside the tabs", |c| {
                c.sheet_sidebar = on;
            });
        }
    }

    /// The row of tabs of the window `entry` is in, `entry` its current one.
    pub(super) fn tabs_of(&self, entry: menu::Entry) -> Vec<Tab> {
        let config = self.config();
        let window = group_of(entry);
        self.tabbed
            .iter()
            .zip(menu::Entry::TABBED)
            .filter(|((w, _), _)| Some(*w) == window)
            .flat_map(|((_, tabs), (_, all))| all.iter().map(move |e| (*e, tabs.is_out(*e))))
            .map(|(tab, out)| {
                let row = self.menu_row(tab, &config);
                Tab {
                    entry: tab,
                    current: tab == entry,
                    out,
                    news: row.news,
                    note: row.note,
                    keys: row.keys,
                }
            })
            .collect()
    }

    /// Draws `entry` (on screen this frame) with `draw`, in the window it is
    /// a tab of or in its own. `folded` is what the bar says while the
    /// window is folded up to it, where that is more than its title.
    pub(super) fn draw_window(
        &mut self,
        ctx: &egui::Context,
        entry: menu::Entry,
        folded: Option<String>,
        draw: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let window = match entry {
            // Drawn here only when lifted out of it.
            menu::Entry::Sheet => Some(menu::Entry::Character),
            _ => group_of(entry),
        };
        let tabs = self.tabs_of(entry);
        let out = tabs.is_empty() || tabs.iter().any(|t| t.current && t.out);
        let at = window.filter(|_| !out).unwrap_or(entry);
        let look = frame(at);
        let mut kept = self.kept_windows.remove(&at).unwrap_or_default();
        let fold = &mut kept.placed.fold;
        let builder = builder(&look, fold);
        let mut draw = Some(draw);
        let mut typing = false;
        let ((), hold) = title_bar::app_moved(ctx, || {
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(look.title),
                builder,
                |ui, _class| {
                    let own = frame(entry).title;
                    let title = bar_name(fold.folded(), folded.as_deref(), own, look.title);
                    let bar = title_bar::show(ui, title, fold);
                    if bar.closed {
                        self.window_asks.push((entry, Act::Close));
                    }
                    if bar.folded {
                        if folded.is_some() {
                            // The bar may count seconds.
                            ui.ctx().request_repaint_after(Duration::from_secs(1));
                        }
                        // No box to type in: the game gets the keyboard back.
                        return;
                    }
                    // Across the whole window, over the character's sheet
                    // too: My character's nine tabs don't fit beside it.
                    if window.is_some() && !out {
                        let pressed = on_ground(ui, |ui| strip(ui, &tabs, true));
                        self.window_asks.extend(pressed);
                    }
                    if at == menu::Entry::Character {
                        self.sheet_side(ui, entry);
                    }
                    framed(egui::CentralPanel::default(), ui, |ui| {
                        if let Some(window) = window.filter(|_| out) {
                            self.window_asks.extend(put_back(ui, entry, window));
                        }
                        // The screens share the window: without a name of
                        // its own each would scroll to where the last was.
                        ui.push_id(entry.label(), |ui| {
                            if let Some(draw) = draw.take() {
                                look::across(ui, |ui| draw(self, ui));
                            }
                        });
                    });
                    title_bar::resize_edges(ui);
                    if let Some((_, shot)) = self.window_shot.as_ref().filter(|(w, _)| *w == at) {
                        read_painted(ui.ctx(), shot);
                    }
                    typing = ui.ctx().text_edit_focused();
                },
            );
        });
        if !self.window_asks.is_empty() {
            // Done before the next frame's windows: there must be one.
            ctx.request_repaint();
        }
        kept.placed.follow_fold(look.title);
        let saved = match look.place {
            Place::Config(of) => of(&mut self.config()).map(|v| *v),
            Place::Run([x, y]) => *self.run_places.entry(at).or_insert([x, y, 0, 0]),
        };
        let saved = self.for_run(look.title, saved);
        let min = points_to_pixels(ctx, look.min);
        if let Some(place) = kept.placed.keep(true, look.title, saved, hold, min) {
            self.note_run_place(look.title, place);
            match look.place {
                Place::Config(of) => self.change_config("where a window is", |c| {
                    for (now, to) in of(c).into_iter().zip(place) {
                        *now = to;
                    }
                }),
                Place::Run(_) => {
                    self.run_places.insert(at, place);
                }
            }
        }
        if kept.placed.busy() {
            ctx.request_repaint();
        }
        if let Some(found) = win::find(look.title) {
            self.keyboard_while_typing(found, typing, &mut kept.keyboard);
            if !kept.iconed {
                kept.iconed = win::use_exe_icon(found);
            }
        }
        kept.drawn = true;
        self.kept_windows.insert(at, kept);
    }

    /// The character's sheet down the side of My character, on its tab
    /// `tab`; put away, a button to bring it back.
    fn sheet_side(&mut self, ui: &mut egui::Ui, tab: menu::Entry) {
        if self.sheet_out {
            return;
        }
        if !self.config().sheet_sidebar {
            let shown = egui::Panel::left("sheet put away")
                .resizable(false)
                .default_size(38.0)
                .show(ui, |ui| {
                    side_arrow(ui, false, "Show your character's stats here")
                });
            if shown.inner {
                self.window_asks.push((menu::Entry::Sheet, Act::Show));
            }
            return;
        }
        // Never so wide that the tab beside it is squeezed out.
        let most = (ui.available_width() * 0.45).max(200.0);
        egui::Panel::left("sheet beside")
            .resizable(true)
            .default_size(330.0)
            .size_range(200.0..=most)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if side_arrow(ui, true, "Put your character's stats away") {
                        self.show_sidebar(false);
                    }
                    let tip = "Open the stats in a window of their own (closing it puts them back)";
                    let (at, lift) =
                        ui.allocate_exact_size(egui::Vec2::splat(20.0), egui::Sense::click());
                    lift.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, "Stats in own window")
                    });
                    let colour = if lift.hovered() {
                        Color32::WHITE
                    } else {
                        panel::MUTED
                    };
                    let at = egui::Rect::from_center_size(at.center(), egui::Vec2::splat(ARROW));
                    out_arrow(ui, at, colour);
                    if lift.on_hover_text(tip).clicked() {
                        self.window_asks.push((menu::Entry::Sheet, Act::Lift));
                    }
                });
                look::separator(ui);
                look::across(ui, |ui| {
                    let beside = sheet::Beside::Tab {
                        plan: has_plan(tab),
                    };
                    sheet::contents(ui, &mut self.sheet, f32::INFINITY, beside);
                });
            });
    }

    /// Whether the screens are drawn in the panel: a preview's and a harness
    /// run's are, unless the script asked for the real window (`window`).
    pub(super) fn in_panel(&self) -> bool {
        self.preview.is_some() || (self.harness.is_some() && !self.real_windows)
    }

    /// A harness run's `window` step: from now on the app's real windows,
    /// `name`'s (a window or a tab of one) up. Whether there is such a one.
    pub(super) fn show_real_window(&mut self, name: &str) -> bool {
        // It has tabs of its own kind and draws itself (`market::window`).
        if name == menu::Entry::Market.label() {
            self.real_windows = true;
            self.market.open = true;
            return true;
        }
        // Nor has this one tabs of the usual kind.
        if name == menu::Entry::Ask.label() {
            self.real_windows = true;
            self.ask.open = true;
            return true;
        }
        // No tab but beside them: its own window is what is meant.
        if name == menu::Entry::Sheet.label() {
            self.real_windows = true;
            self.window_asks.push((menu::Entry::Sheet, Act::Lift));
            return true;
        }
        let tabs = menu::Entry::TABBED.iter().flat_map(|(_, tabs)| *tabs);
        let Some(entry) = tabs.copied().find(|e| e.tab_label() == name) else {
            return false;
        };
        self.real_windows = true;
        self.show_entry(entry);
        true
    }

    /// A harness run's `close_real_window` step: what the close button of the
    /// real window named `name` (as [`App::windows_up`] has it) asks for.
    /// Whether that window is up.
    pub(super) fn close_real_window(&mut self, name: &str) -> bool {
        // The two that draw themselves.
        for (entry, open) in [
            (menu::Entry::Market, &mut self.market.open),
            (menu::Entry::Ask, &mut self.ask.open),
        ] {
            if entry.label() == name {
                return std::mem::take(open);
            }
        }
        let Some(at) = self
            .kept_windows
            .keys()
            .copied()
            .find(|e| e.label() == name)
        else {
            return false;
        };
        // A window of tabs is closed by the tab it shows, as its bar does.
        let entry = self.shown_tab(at).unwrap_or(at);
        self.window_asks.push((entry, Act::Close));
        true
    }

    /// Every real window that is up, by name, and where it is kept: the
    /// ones drawn here and the two that draw themselves.
    fn real_windows_up(&self) -> impl Iterator<Item = (&'static str, &Placed)> {
        let own = [
            (menu::Entry::Market, &self.market_window),
            (menu::Entry::Ask, &self.ask_window),
        ];
        let kept = self.kept_windows.iter().map(|(e, k)| (*e, &k.placed));
        kept.chain(own)
            .filter(|(_, placed)| placed.window.is_some())
            .map(|(e, placed)| (e.label(), placed))
    }

    /// The arrow of the real window named `name`, for a harness run: folds
    /// it or opens it out. Whether that window is up.
    pub(super) fn fold_real_window(&mut self, name: &str) -> bool {
        if !self.real_windows_up().any(|(n, _)| n == name) {
            return false;
        }
        let own = [
            (menu::Entry::Market, &mut self.market_window),
            (menu::Entry::Ask, &mut self.ask_window),
        ];
        let kept = self.kept_windows.iter_mut();
        let mut all = kept.map(|(e, k)| (*e, &mut k.placed)).chain(own);
        let found = all.find(|(e, _)| e.label() == name);
        found.map(|(_, placed)| placed.fold.toggle()).is_some()
    }

    /// The real window named `name` moved to `at` on the run's screen, as a
    /// drag leaves it, for a harness run. Whether that window is up.
    pub(super) fn move_real_window(&mut self, name: &str, at: [i32; 2]) -> bool {
        let up = self.real_windows_up().find(|(n, _)| *n == name);
        let window = up.and_then(|(_, placed)| placed.window);
        let Some((window, (w, h))) = window.and_then(|w| Some((w, win::window_size(w)?))) else {
            return false;
        };
        win::place(window, self.stage.0 + at[0], self.stage.1 + at[1], w, h);
        true
    }

    /// Where the real windows are on the run's screen (x, y) and how big,
    /// by name, for a harness run's state.
    pub(super) fn window_places(&self) -> serde_json::Map<String, serde_json::Value> {
        let stage = self.stage;
        let place = |placed: &Placed| {
            let window = placed.window?;
            let ((x, y), (w, h)) = (win::window_at(window)?, win::window_size(window)?);
            Some(serde_json::json!([x - stage.0, y - stage.1, w, h]))
        };
        self.real_windows_up()
            .filter_map(|(name, placed)| Some((name.to_owned(), place(placed)?)))
            .collect()
    }

    /// Where a window (titled `title`) was left, `saved` as x, y, width,
    /// height: in a harness run on that run's own screen, not in the user's
    /// way, and after that where the run itself left it, so that closing and
    /// opening one is tried as it is for the user.
    pub(super) fn for_run(&self, title: &'static str, saved: [i32; 4]) -> [i32; 4] {
        if self.harness.is_none() {
            return saved;
        }
        let first = [self.stage.0 + 40, self.stage.1 + 40];
        let [x, y] = self.run_left.get(title).copied().unwrap_or(first);
        [x, y, saved[2], saved[3]]
    }

    /// Notes where a harness run left a window, for [`App::for_run`].
    pub(super) fn note_run_place(&mut self, title: &'static str, [x, y, ..]: [i32; 4]) {
        if self.harness.is_some() {
            self.run_left.insert(title, [x, y]);
        }
    }

    /// The real windows drawn here that are up, by name, for a harness
    /// run's state: one too many can be seen there, not in the panel.
    pub(super) fn windows_up(&self) -> Vec<&'static str> {
        let mut up: Vec<_> = self.kept_windows.keys().map(|e| e.label()).collect();
        up.sort_unstable();
        up
    }

    /// The window with the tab `name` as it is drawn: asked for at the first
    /// call, there a frame or so later, then forgotten. Taken from what the
    /// app paints, not from the screen, which is white while the monitors
    /// are asleep (so were the first pictures, on Ches's PC).
    pub(super) fn window_picture(&mut self, name: &str) -> Option<egui::ColorImage> {
        // The prices beside the game's page are a window without a tab.
        if name == super::rune_page::TITLE {
            return self.rune_page.picture();
        }
        let window = if name == menu::Entry::Market.label() {
            menu::Entry::Market
        } else {
            let mut all = menu::Entry::TABBED.iter();
            all.find(|(_, tabs)| tabs.iter().any(|e| e.tab_label() == name))?
                .0
        };
        let (_, shot) = self
            .window_shot
            .get_or_insert_with(|| (window, WindowShot::default()));
        let picture = shot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        self.window_shot = None;
        Some(picture)
    }

    /// The window with the tab `name`, as egui knows it: for a harness run
    /// to press the camera in, whose clicks reach the panel's window alone.
    pub(super) fn window_of_tab(name: &str) -> Option<egui::ViewportId> {
        let (window, _) = menu::Entry::TABBED
            .iter()
            .find(|(_, tabs)| tabs.iter().any(|e| e.tab_label() == name))?;
        Some(egui::ViewportId::from_hash_of(frame(*window).title))
    }

    /// After every window of a frame: those closed since are forgotten, and
    /// one closed while a box in it was typed in gives the game the
    /// keyboard back.
    pub(super) fn drop_closed_windows(&mut self) {
        let mut had_keyboard = false;
        self.kept_windows.retain(|_, kept| {
            let drawn = std::mem::take(&mut kept.drawn);
            had_keyboard |= !drawn && kept.keyboard;
            drawn
        });
        if had_keyboard && let Some(game) = self.game {
            win::activate(game);
        }
    }
}

/// Where a window's picture is put once it is painted.
pub(super) type WindowShot = std::sync::Arc<std::sync::Mutex<Option<egui::ColorImage>>>;

/// Reads the picture of the window being drawn into `shot` when all of it is
/// painted (a harness run's, and the camera button's in `picture.rs`): eframe
/// takes `ViewportCommand::Screenshot` for the panel's window alone, not for
/// the ones shown from within it. So a paint of its own, over everything else.
pub(super) fn read_painted(ctx: &egui::Context, shot: &WindowShot) {
    let shot = shot.clone();
    let read = eframe::egui_glow::CallbackFn::new(move |info, painter| {
        let picture = painter.read_screen_rgba(info.screen_size_px);
        *shot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(picture);
    });
    let top = egui::LayerId::new(egui::Order::Debug, egui::Id::unique("window shot"));
    ctx.layer_painter(top).add(egui::PaintCallback {
        rect: ctx.content_rect(),
        callback: std::sync::Arc::new(read),
    });
}

/// The tab shown, its line, and one the mouse is over.
const CURRENT: Color32 = Color32::from_rgb(40, 34, 24);
const LINE: Color32 = Color32::from_rgb(200, 180, 130);
const HOVERED: Color32 = Color32::from_rgb(58, 48, 30);
const TAB_HEIGHT: f32 = 28.0;
/// With the game's art: its tab, and the picture on it.
const ART_TAB_HEIGHT: f32 = 34.0;
const ICON: f32 = 22.0;
/// Room at each side of a tab's words, and between them and its marks.
const PAD: f32 = 12.0;
const GAP: f32 = 6.0;
/// The arrow that lifts a tab out, and its count's circle.
const ARROW: f32 = 12.0;

/// The dark band under a window's title bar that its tabs stand on.
pub(super) fn on_ground<R>(ui: &mut egui::Ui, tabs: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let ground = egui::Frame::new()
        .fill(look::TAB_GROUND)
        .inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 6,
            bottom: 0,
        });
    egui::Panel::top("tabs")
        .resizable(false)
        .show_separator_line(false)
        .frame(ground)
        .show(ui, tabs)
        .inner
}

/// What a window shows, in the game's heavy frame with its corners when its
/// art is there.
pub(super) fn framed<R>(
    panel: egui::CentralPanel,
    ui: &mut egui::Ui,
    draw: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    /// From the frame's outer edge to what it holds: its side is 8 points
    /// thick, and its corners' ornaments reach over a little more.
    const IN: f32 = 14.0;
    if look::current(ui.ctx()).is_none() {
        return panel.show(ui, draw).inner;
    }
    let margin = egui::Frame::new().fill(look::GROUND).inner_margin(IN + 4.0);
    let shown = panel.frame(margin).show(ui, |ui| {
        let edge = ui.max_rect().expand(IN);
        look::paint_piece(ui, "frame-ornate", "normal", edge, Color32::WHITE);
        draw(ui)
    });
    shown.inner
}

/// The row of tabs across the top of a window. `lift`: the current one has
/// the arrow that lifts it out (not in the panel, for a harness run).
pub(super) fn strip(ui: &mut egui::Ui, tabs: &[Tab], lift: bool) -> Option<(menu::Entry, Act)> {
    let faces: Vec<Face> = tabs.iter().map(|t| t.face(lift)).collect();
    let (at, press) = row_of(ui, &faces)?;
    let tab = &tabs[at];
    let act = match press {
        Press::Lift => Act::Lift,
        Press::Tab if tab.out => Act::PutBack,
        Press::Tab => Act::Show,
    };
    Some((tab.entry, act))
}

/// A tab as it is drawn, whatever it opens: a window's screens (`strip`), or
/// the Market's own tabs, which can't be lifted out.
#[derive(Default)]
pub(super) struct Face {
    pub name: &'static str,
    /// The picture on it, by its name in `ui_art.txt`.
    pub icon: &'static str,
    pub tip: String,
    /// It is what the window shows.
    pub current: bool,
    /// It is in a window of its own.
    pub out: bool,
    /// It has the arrow that lifts it out.
    pub lift: bool,
    pub news: usize,
    /// What it is doing ("working").
    pub note: Option<&'static str>,
}

/// What of a tab was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    Tab,
    Lift,
}

/// Draws `tabs` in a row. Which was pressed, by its place in it, if any.
pub(super) fn row_of(ui: &mut egui::Ui, tabs: &[Face]) -> Option<(usize, Press)> {
    let mut asked = None;
    let art = look::current(ui.ctx()).is_some();
    let row = ui.horizontal_wrapped(|ui| {
        // The game's tab is clear at both its ends: closer, so that they
        // stand as they do in the stash.
        let between = if art { -8.0 } else { 2.0 };
        ui.spacing_mut().item_spacing = egui::vec2(between, 2.0);
        let size = TabSize::to_fit(ui, tabs, art, between);
        for (at, tab) in tabs.iter().enumerate() {
            asked = one_tab(ui, tab, size).map(|press| (at, press)).or(asked);
        }
    });
    if art {
        // The game's tabs stand on what they open, with no line between.
        return asked;
    }
    let line = row.response.rect;
    ui.painter().hline(
        ui.max_rect().x_range(),
        line.bottom() + 1.0,
        egui::Stroke::new(1.0, Color32::from_rgb(70, 58, 36)),
    );
    ui.add_space(6.0);
    asked
}

/// How big the tabs of a row are drawn.
#[derive(Clone, Copy)]
struct TabSize {
    font: f32,
    icon: f32,
    pad: f32,
}

impl TabSize {
    const PLAIN: Self = Self {
        font: 14.0,
        icon: 0.0,
        pad: PAD,
    };

    /// With the game's art, its words `font` points high.
    fn art(font: f32) -> Self {
        let scale = font / 16.0;
        Self {
            font,
            icon: ICON * scale,
            // The art's own rounded ends take some of the room.
            pad: (PAD + 3.0) * scale,
        }
    }

    /// As big as lets all of `tabs` stand in one row, down to words that
    /// still read well: My character's nine don't fit the window's usual
    /// width full size. In less room yet they take a second row.
    fn to_fit(ui: &egui::Ui, tabs: &[Face], art: bool, between: f32) -> Self {
        if !art {
            return Self::PLAIN;
        }
        let room = ui.available_width();
        // Half a point at a time: the font is drawn anew for each size.
        (25..=32)
            .rev()
            .map(|half| Self::art(half as f32 / 2.0))
            .find(|size| {
                let wide = tabs.iter().map(|t| size.width(ui, t) + between);
                wide.sum::<f32>() <= room
            })
            .unwrap_or(Self::art(12.5))
    }

    fn font(self) -> egui::FontId {
        if self.icon > 0.0 {
            egui::FontId::new(self.font, look::small_caps())
        } else {
            egui::FontId::proportional(self.font)
        }
    }

    fn width(self, ui: &egui::Ui, tab: &Face) -> f32 {
        let wide = |text: &str, font| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                .size()
                .x
        };
        let mut width = 2.0 * self.pad + wide(tab.name, self.font());
        width += if self.icon > 0.0 {
            self.icon + GAP
        } else {
            0.0
        };
        if let Some(note) = tab.note.filter(|_| !tab.current) {
            width += GAP + wide(note, egui::FontId::proportional(NOTE_FONT));
        }
        width += if tab.news > 0 { GAP + ARROW } else { 0.0 };
        width += if has_arrow(tab) { GAP + ARROW } else { 0.0 };
        width
    }
}

/// What a tab is doing ("working"), in small words.
const NOTE_FONT: f32 = 11.0;

/// Moves it out, or (muted, on one already out) says it is.
fn has_arrow(tab: &Face) -> bool {
    tab.out || (tab.lift && tab.current)
}

fn one_tab(ui: &mut egui::Ui, tab: &Face, size: TabSize) -> Option<Press> {
    let name = tab.name;
    let art = look::current(ui.ctx()).is_some();
    // On the game's art, the colours it writes on its stash tabs: dark on
    // the open one, which is light.
    let colour = if art && tab.current {
        Color32::from_rgb(59, 44, 27)
    } else if art && !tab.out {
        Color32::from_rgb(227, 205, 151)
    } else if tab.current {
        Color32::from_rgb(255, 226, 150)
    } else if tab.out {
        panel::MUTED
    } else {
        panel::PRICE
    };
    let words = ui
        .painter()
        .layout_no_wrap(name.to_owned(), size.font(), colour);
    // What it is doing is only news while it isn't the one looked at.
    let note = tab.note.filter(|_| !tab.current).map(|note| {
        ui.painter().layout_no_wrap(
            note.to_owned(),
            egui::FontId::proportional(NOTE_FONT),
            panel::PRICE,
        )
    });
    let arrow = has_arrow(tab);
    let width = size.width(ui, tab);
    let height = if art { ART_TAB_HEIGHT } else { TAB_HEIGHT };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, tab.current, name));
    let painter = ui.painter();
    if art {
        // The game's tab is white, made to be coloured: its own two colours,
        // and one between them under the pointer.
        let tint = if tab.current {
            Color32::from_rgb(227, 205, 151)
        } else if response.hovered() {
            Color32::from_rgb(135, 114, 77)
        } else {
            Color32::from_rgb(98, 82, 54)
        };
        look::paint_piece(ui, "tab", "normal", rect, tint);
    } else if response.hovered() || tab.current {
        let fill = if tab.current { CURRENT } else { HOVERED };
        painter.rect_filled(rect, 3.0, fill);
    }
    if tab.current && !art {
        painter.hline(rect.x_range(), rect.bottom(), egui::Stroke::new(2.0, LINE));
    }
    let mut x = rect.left() + size.pad;
    let y = rect.center().y;
    if art {
        // Dark on the light tab, as its words are. Not the Market's
        // coin, the one picture here with colours of its own (the rest are
        // plain white): darkened, it was a brown blob.
        let tint = if tab.current && tab.icon != "coin" {
            Color32::from_rgb(70, 54, 34)
        } else {
            Color32::WHITE
        };
        let at = egui::Rect::from_min_size(
            egui::pos2(x, y - size.icon / 2.0),
            egui::Vec2::splat(size.icon),
        );
        look::paint_piece(ui, tab.icon, "normal", at, tint);
        x += size.icon + GAP;
    }
    let mut put = |galley: std::sync::Arc<egui::Galley>| {
        let size = galley.size();
        painter.galley(egui::pos2(x, y - size.y / 2.0), galley, colour);
        x += size.x + GAP;
    };
    put(words);
    if let Some(note) = note {
        put(note);
    }
    if tab.news > 0 {
        let at = egui::pos2(x + ARROW / 2.0, y);
        painter.circle_filled(at, 7.5, Color32::from_rgb(196, 64, 48));
        painter.text(
            at,
            egui::Align2::CENTER_CENTER,
            tab.news.min(99).to_string(),
            egui::FontId::proportional(10.0),
            Color32::WHITE,
        );
        x += ARROW + GAP;
    }
    let mut asked = None;
    if arrow {
        let at =
            egui::Rect::from_min_size(egui::pos2(x, y - ARROW / 2.0), egui::Vec2::splat(ARROW));
        if tab.out {
            out_arrow(ui, at, colour);
        } else {
            // Its own button over the tab's end, a little bigger than drawn.
            let button = ui
                .interact(
                    at.expand(5.0),
                    response.id.with("own window"),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Open this tab in a window of its own (closing it puts it back)");
            button
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Own window"));
            let colour = if button.hovered() && !art {
                Color32::WHITE
            } else {
                colour
            };
            out_arrow(ui, at, colour);
            if button.clicked() {
                asked = Some(Press::Lift);
            }
        }
    }
    if response.on_hover_text(&tab.tip).clicked() && asked.is_none() && !tab.current {
        asked = Some(Press::Tab);
    }
    asked
}

/// The button that puts the side panel away (`shown`) or brings it back: a
/// painted chevron pointing where it goes (the game's fonts have none).
fn side_arrow(ui: &mut egui::Ui, shown: bool, tip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(20.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let colour = if response.hovered() {
        Color32::WHITE
    } else {
        panel::PRICE
    };
    let way = if shown { -3.0 } else { 3.0 };
    let at = rect.center();
    ui.painter().add(egui::Shape::line(
        vec![
            at + egui::vec2(-way, -6.0),
            at + egui::vec2(way, 0.0),
            at + egui::vec2(-way, 6.0),
        ],
        egui::Stroke::new(1.6, colour),
    ));
    response.on_hover_text(tip).clicked()
}

/// An arrow leaving a box, as programs mark "opens in its own window"
/// (painted: the game's fonts have none).
fn out_arrow(ui: &egui::Ui, at: egui::Rect, colour: Color32) {
    let stroke = egui::Stroke::new(1.3, colour);
    let point = |x: f32, y: f32| at.min + egui::vec2(x, y) * (ARROW / 12.0);
    let painter = ui.painter();
    painter.add(egui::Shape::line(
        vec![
            point(5.0, 2.5),
            point(1.0, 2.5),
            point(1.0, 11.0),
            point(9.5, 11.0),
            point(9.5, 7.0),
        ],
        stroke,
    ));
    painter.line_segment([point(5.0, 7.0), point(11.0, 1.0)], stroke);
    painter.add(egui::Shape::line(
        vec![point(7.0, 1.0), point(11.0, 1.0), point(11.0, 5.0)],
        stroke,
    ));
}

/// In a tab's own window: the way back into the one it came from.
fn put_back(
    ui: &mut egui::Ui,
    entry: menu::Entry,
    window: menu::Entry,
) -> Option<(menu::Entry, Act)> {
    ui.small_button(format!("Put back in {}", window.label()))
        .clicked()
        .then_some((entry, Act::PutBack))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screens checked this themselves until they became tabs (PR 307),
    /// which left it unchecked; the independent auditor noticed.
    #[test]
    fn only_a_folded_window_says_how_its_screen_is_doing() {
        let told = Some("Passive tree: ready");
        assert_eq!(
            bar_name(true, told, "Passive tree", "My character"),
            "Passive tree: ready"
        );
        assert_eq!(
            bar_name(false, told, "Passive tree", "My character"),
            "My character"
        );
        // Nothing to tell but its own name.
        assert_eq!(
            bar_name(true, Some("Passive tree"), "Passive tree", "My character"),
            "My character"
        );
        assert_eq!(
            bar_name(true, None, "Passive tree", "My character"),
            "My character"
        );
    }

    /// The Settings once opened behind the game and took two clicks (PR 193).
    /// Their test went when they became a tab of this window (PR 307), with
    /// nothing in its place, so it is asked of every window with tabs now.
    #[test]
    fn every_window_stays_on_top_of_the_game() {
        for (window, tabs) in menu::Entry::TABBED {
            for entry in std::iter::once(window).chain(tabs.iter().copied()) {
                assert_eq!(
                    builder(&frame(entry), &mut title_bar::Fold::default()).window_level,
                    Some(egui::WindowLevel::AlwaysOnTop),
                    "{}",
                    entry.label()
                );
            }
        }
    }
}
