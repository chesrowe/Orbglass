//! The Settings window: a normal window (it takes the keyboard) for the
//! config, a page for each kind of setting, with the app's version and its
//! updates above them and Save below.

use eframe::egui::{self, RichText};
use pricer_core::{Config, ListingStatus};

use super::skill_flash::SkillFlash;
use crate::paths::Paths;

pub struct Settings {
    pub(super) config: Config,
    /// The page shown.
    pub page: Page,
    /// How tall Save and the lines beside it were when last drawn.
    footer: f32,
    pub status: String,
    /// What couldn't be saved when they were closed, so they stayed open:
    /// closed again with just this in them, it is dropped.
    pub refused: Option<Config>,
    /// A session is saved for live search alerts.
    pub session_saved: bool,
    /// The session being pasted (cleared once saved).
    session_input: String,
    pub session_status: String,
    /// A session file this Windows account can't open is there (looked at
    /// once, when first drawn; `None` again after a save or Forget).
    pub session_unreadable: Option<bool>,
    /// What the update check found, and the release's page if newer.
    pub update_note: Option<(String, Option<String>)>,
    /// A newer release this program can install ("Update now").
    pub update_offer: Option<pricer_core::update::Release>,
    /// What an empty Game folder means here: the install found, or that
    /// none was (looked for once, when the window opens).
    /// The Path of Building build in use, or why there is none (looked
    /// for once, when the window opens).
    pob_found: String,
    /// The app's PoB copy: which version is used, and which was before.
    pub pob_copy: PobCopyLine,
    /// What came of its Update or Go back, shown beside those buttons (not
    /// on top with the app's own updates, where it read as one of them).
    pub pob_note: Option<String>,
    /// The GGG sign-in for importing the character into PoB: the account
    /// (`Some("")`: signed in, name unknown), and the last thing done.
    pub pob_account: Option<String>,
    /// The sign-in may search the trade site (the Trader).
    pub pob_can_trade: bool,
    pub pob_import_status: String,
    /// An import or sign-in is running.
    pub pob_import_busy: bool,
}

/// The Settings' pages. What is needed first is on the first; a page is
/// named for what a player would look for, and other screens' words point to
/// them by name ("Settings > Character import").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Basics,
    Prices,
    InGame,
    Import,
    Travel,
    Phone,
}

impl Page {
    pub const ALL: [Page; 6] = [
        Page::Basics,
        Page::Prices,
        Page::InGame,
        Page::Import,
        Page::Travel,
        Page::Phone,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Basics => "Basics",
            Page::Prices => "Price checks",
            Page::InGame => "In game",
            Page::Import => "Character import",
            Page::Travel => "Travel",
            Page::Phone => "Phone",
        }
    }
}

/// The colour of what needs the user's attention.
const NOTICE: egui::Color32 = egui::Color32::from_rgb(232, 196, 104);

pub enum Outcome {
    Open,
    Saved(Box<Config>),
    /// Save this POESESSID (encrypted) for live search alerts.
    SaveSession(String),
    /// Open the login window, which brings a new POESESSID (`login.rs`).
    LogIn,
    /// Delete the saved POESESSID and the login window's own login.
    ForgetSession,
    /// Open this page (a release).
    OpenUrl(String),
    /// Turn the phone page on or off now.
    PhonePage(bool),
    /// Show who the app's borrowed parts come from (`credits.rs`).
    OpenCredits,
    /// Ask GitHub now whether a newer release is out.
    CheckForUpdates,
    /// Fetch and check PoB's newest release now, even one held back.
    PobUpdateNow,
    /// Go back to the PoB copy used before.
    PobGoBack,
    /// Install this release and restart into it.
    UpdateNow(Box<pricer_core::update::Release>),
    /// Sign in to GGG (as Path of Building does), for the import.
    PobSignIn,
    PobSignOut,
    /// Import the character into the PoB build now (with the settings as
    /// shown, saved or not).
    PobImportNow(Box<Config>),
}

impl Settings {
    /// `session_saved`: a POESESSID is saved for live alerts.
    pub fn new(config: &Config, session_saved: bool, cache_dir: &std::path::Path) -> Self {
        Self {
            config: config.clone(),
            page: Page::Basics,
            footer: 0.0,
            status: String::new(),
            refused: None,
            session_saved,
            session_input: String::new(),
            session_status: String::new(),
            session_unreadable: None,
            update_note: None,
            update_offer: None,
            pob_found: pob_hint(&crate::pob::place()),
            pob_copy: pob_copy_line(cache_dir),
            pob_note: None,
            pob_account: None,
            pob_can_trade: false,
            pob_import_status: String::new(),
            pob_import_busy: false,
        }
    }
}

/// The Settings' "Build" line: the build in use and its
/// character, or why there is none.
fn pob_hint(setting: &str) -> String {
    let mut watched = crate::pob::Watched::default();
    match watched.current(setting) {
        Some(build) => {
            let file = watched
                .path()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("using {file}: {}", crate::pob::character(&build))
        }
        None => watched
            .problem
            .unwrap_or_else(|| crate::pob::NO_BUILD.to_owned()),
    }
}

/// The grey text in an empty Game folder field.
/// The game's install as found, looked for once (`look_for_game`): every
/// drive is tried, and a disconnected network drive can take seconds, which
/// the Settings mustn't wait on.
static GAME_FOUND: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Starts looking for the game's install, beside the app (at its start).
pub fn look_for_game() {
    std::thread::spawn(|| {
        let _ = GAME_FOUND.set(game_found_hint(
            pricer_bundle::locate::find(None).as_deref(),
        ));
    });
}

/// The grey text under the game folder field.
pub(super) fn game_found() -> String {
    GAME_FOUND
        .get()
        .cloned()
        .unwrap_or_else(|| "looking for the game's install...".to_owned())
}

fn game_found_hint(found: Option<&std::path::Path>) -> String {
    match found {
        Some(dir) => format!("found: {}", dir.display()),
        None => "no Steam install found: type the folder".to_owned(),
    }
}

const STATUSES: [(ListingStatus, &str); 4] = [
    (ListingStatus::Securable, "instant buyout"),
    (ListingStatus::Available, "available"),
    (ListingStatus::Online, "online"),
    (ListingStatus::Any, "any"),
];

/// The title of the window they have when lifted out of Settings.
pub const WINDOW_TITLE: &str = "General settings";
pub const MIN_SIZE: [f32; 2] = [420.0, 360.0];

/// The screen: the app's version and updates on top, then the pages' names,
/// then the picked page, then Save. Only the page scrolls: the version and
/// "Check for updates" (Ches, 2026-12-27: "right there at the top") and Save
/// were each reached by scrolling when all of this was one long list.
/// `height`: the room for all of it, in points.
#[allow(clippy::too_many_arguments)]
pub(super) fn contents(
    ui: &mut egui::Ui,
    headed: bool,
    s: &mut Settings,
    phone: &mut super::phone::PhonePage,
    flash: &SkillFlash,
    paths: &Paths,
    hotkey_status: &str,
    height: f32,
) -> Outcome {
    let mut outcome = Outcome::Open;
    // Dressed as currency, in the game's look: header bars and separators.
    super::look::set_dress(ui.ctx(), None);
    let top = ui.cursor().top();
    if headed {
        let title = super::look::heading(ui, "Settings");
        super::panel::drag_handle(ui, title);
    }
    version(ui, s, &mut outcome);
    super::look::separator(ui);
    ui.horizontal_wrapped(|ui| {
        for page in Page::ALL {
            ui.selectable_value(&mut s.page, page, page.label());
        }
    });
    ui.add_space(4.0);
    // What the page may take: all but what is above it and Save below, whose
    // height (its words can wrap) is known from when it was last drawn.
    let room = (height - (ui.cursor().top() - top) - s.footer).max(80.0);
    egui::ScrollArea::vertical()
        // Each page scrolled on its own: a new one starts at its top.
        .id_salt(("settings", s.page.label()))
        .max_height(room)
        // In a window Save stays at its bottom, whatever the page's length.
        .auto_shrink([false, headed])
        .show(ui, |ui| match s.page {
            Page::Basics => basics(ui, s, paths, &mut outcome),
            Page::Prices => price_checks(ui, &mut s.config),
            Page::InGame => in_game(ui, &mut s.config, flash),
            Page::Import => character_import(ui, s, &mut outcome),
            Page::Travel => travel_login(ui, s, paths, &mut outcome),
            Page::Phone => super::phone::section(ui, phone, &s.config, &mut outcome),
        });
    let page_end = ui.cursor().top();
    footer(ui, s, hotkey_status, &mut outcome);
    let footer = ui.cursor().top() - page_end;
    if (footer - s.footer).abs() > 0.5 {
        s.footer = footer;
        ui.ctx().request_repaint();
    }
    outcome
}

/// Which version this is, and everything about newer ones.
fn version(ui: &mut egui::Ui, s: &mut Settings, outcome: &mut Outcome) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Orbglass {}", pricer_net::VERSION)).strong());
        if ui
            .button("Check for updates")
            .on_hover_text("Asks GitHub now whether a newer version is out.")
            .clicked()
        {
            *outcome = Outcome::CheckForUpdates;
        }
        ui.checkbox(&mut s.config.auto_update, "Install updates automatically")
            .on_hover_text(
                "Looks for a new release on GitHub at start and every 30 minutes, \
                 installs it, and restarts into it once no panel or window is open.",
            );
        ui.checkbox(&mut s.config.update_alert, "Tell me about new versions")
            .on_hover_text(
                "A note at the top of the game's screen, once for each version, only in a town \
                 or your hideout. It lists what's new, with a button to update.",
            );
    });
    if let Some((note, url)) = &s.update_note {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(note).strong());
            if let Some(release) = &s.update_offer
                && ui.button("Update now").clicked()
            {
                *outcome = Outcome::UpdateNow(Box::new(release.clone()));
            }
            if let Some(url) = url
                && ui.button("Open the release page").clicked()
            {
                *outcome = Outcome::OpenUrl(url.clone());
            }
        });
    }
}

/// Save and what came of it, under every page.
fn footer(ui: &mut egui::Ui, s: &mut Settings, hotkey_status: &str, outcome: &mut Outcome) {
    super::look::separator(ui);
    ui.horizontal_wrapped(|ui| {
        let save = ui
            .button("Save")
            .on_hover_text("Uses your changes now. Closing this window saves them too.");
        if save.clicked() {
            match s.config.validate() {
                Ok(()) => *outcome = Outcome::Saved(Box::new(s.config.clone())),
                Err(e) => s.status = e.to_string(),
            }
        }
        if s.refused.as_ref() == Some(&s.config) {
            ui.label(
                RichText::new(format!(
                    "{} Fix it, or close this window again to discard your changes.",
                    s.status
                ))
                .color(NOTICE),
            );
        } else {
            ui.label(&s.status);
        }
    });
    ui.label(RichText::new(hotkey_status).small());
}

/// What a new user sets, and what is about the app as a whole.
fn basics(ui: &mut egui::Ui, s: &mut Settings, paths: &Paths, outcome: &mut Outcome) {
    if s.config.contact().is_none() {
        ui.label(
            RichText::new(
                "Welcome! Set a contact email below and press Save: the trade site and \
                 poe.ninja ask every tool for one, and nothing is sent until it is set. \
                 Then hover an item in game and press the hotkey.",
            )
            .color(NOTICE),
        );
    }
    let c = &mut s.config;
    egui::Grid::new("settings")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Contact email")
                .on_hover_text("Sent along with every request to the trade site and poe.ninja, because both ask for it");
            ui.text_edit_singleline(&mut c.contact_email);
            ui.end_row();
            ui.label("League")
                .on_hover_text("Leave empty for the current league");
            ui.text_edit_singleline(&mut c.league);
            ui.end_row();
            ui.label("Price check hotkey")
                .on_hover_text("For example Ctrl+D, Ctrl+Shift+D or F5");
            ui.text_edit_singleline(&mut c.hotkey);
            ui.end_row();
            ui.label("Game folder").on_hover_text(
                "Where Path of Exile 2 is installed (the folder holding Bundles2); the app reads \
                 icons and game data from it. Leave empty to find the Steam install by itself",
            );
            ui.add(egui::TextEdit::singleline(&mut c.game_dir).hint_text(game_found()));
            ui.end_row();
            ui.label("Game window title");
            ui.text_edit_singleline(&mut c.window_title);
            ui.end_row();
            ui.label("Size on screen").on_hover_text(
                "How big the panel, the Settings, the Market and the crafting window \
                 are drawn: text, buttons and pictures alike. Applied when you press Save \
                 or close this window",
            );
            ui.add(
                egui::Slider::new(&mut c.ui_scale_pct, pricer_core::config::UI_SCALE_PCT)
                    .step_by(5.0)
                    .suffix("%"),
            );
            ui.end_row();
            // Not named after Path of Building: a "PoB folder" here read as
            // a program to install (Ches, 2026-12-23). Only its version is
            // the user's business, for when an update breaks a number.
            ui.label("Build calculations").on_hover_text(
                "What works out your build's damage and defences. The app fetches it and \
                 keeps it up to date by itself",
            );
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(&s.pob_copy.version);
                    if ui
                        .small_button("Update")
                        .on_hover_text(
                            "Looks for a newer version now, and uses it if it passes the app's \
                             checks. (The app does this by itself too.)",
                        )
                        .clicked()
                    {
                        *outcome = Outcome::PobUpdateNow;
                    }
                    // Only offered with a version to go back to.
                    if let Some(previous) = &s.pob_copy.previous
                        && ui
                            .small_button("Go back")
                            .on_hover_text(format!(
                                "Goes back to {previous}, the version before the last update"
                            ))
                            .clicked()
                    {
                        *outcome = Outcome::PobGoBack;
                    }
                });
            });
            ui.end_row();
        });
    // Under the grid, not in it: a grid's cells don't wrap, so a sentence
    // there stretched the page past the window.
    if let Some(why) = &s.pob_copy.held_back {
        ui.label(RichText::new(why).small().weak());
    }
    if let Some(note) = &s.pob_note {
        ui.label(RichText::new(note).small());
    }
    ui.checkbox(&mut c.game_look, "Use the game's fonts and tooltip frames")
        .on_hover_text("Read from the game's files, like the icons. Off: the plain look.");

    super::look::separator(ui);
    ui.label(RichText::new(format!("Settings file: {}", paths.config_file.display())).small());
    ui.label(RichText::new(format!("Logs: {}", paths.log_dir.display())).small());
    ui.label(RichText::new(crate::NOT_AFFILIATED).small().weak());
    if ui
        .small_button("Credits and licences")
        .on_hover_text("Whose work this app is built on, and the licences it comes under.")
        .clicked()
    {
        *outcome = Outcome::OpenCredits;
    }
}

/// What a price check looks for, and what it shows.
fn price_checks(ui: &mut egui::Ui, c: &mut Config) {
    egui::Grid::new("settings: price checks")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Search range %")
                .on_hover_text("How far below your item's rolls a search also looks. At 10, a roll of 50 finds items with 45 or more");
            ui.add(egui::DragValue::new(&mut c.stat_range_pct).range(0..=100));
            ui.end_row();
            ui.label("Listings");
            egui::ComboBox::from_id_salt("status")
                .selected_text(
                    STATUSES
                        .iter()
                        .find(|(st, _)| *st == c.listing_status)
                        .map_or("", |(_, l)| l),
                )
                .show_ui(ui, |ui| {
                    for (status, label) in STATUSES {
                        ui.selectable_value(&mut c.listing_status, status, label);
                    }
                });
            ui.end_row();
            ui.label("Show prices in")
                .on_hover_text("The currency prices are shown in: exalted, chaos, divine...");
            ui.text_edit_singleline(&mut c.display_currency);
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.checkbox(
        &mut c.match_base_type,
        "Search rares by their base type too",
    );
    ui.checkbox(
        &mut c.collapse_listings,
        "One listing per seller (off: show them all)",
    );
    ui.checkbox(
        &mut c.wait_for_search,
        "Rares, magic items and most gems wait for Search",
    )
    .on_hover_text(
        "On: these wait until you press Search, which saves trade searches. Uniques, \
         unidentified items, charms, normal bases and Kalguuran gems are still searched \
         right away. Off: every item is searched right away.",
    );
    ui.checkbox(
        &mut c.price_checks_signed_in,
        "Use my GGG sign-in for trade searches",
    )
    .on_hover_text(
        "The trade site refuses all but small searches from someone who isn't signed in. \
         On: price checks and the app's other trade searches (Flips, My shop, the optimizer, \
         the agent) use the sign-in from Settings > Character import, so GGG can see that they \
         are yours. Without a sign-in, or with this off, they stay anonymous, and price checks \
         ask for fewer modifiers.",
    );
    ui.checkbox(
        &mut c.price_copied_items,
        "Price items copied in the game (Ctrl+C)",
    )
    .on_hover_text(
        "When the game puts an item's text on the clipboard by itself \
         (Ctrl+C, or the market's copy button), \
         the panel prices it: no hotkey needed",
    );
    ui.checkbox(
        &mut c.restore_clipboard,
        "Put back what was on the clipboard",
    );
}

/// What the app puts over the game, and the keys it takes there.
fn in_game(ui: &mut egui::Ui, c: &mut Config, flash: &SkillFlash) {
    super::look::heading(ui, "Menu button and hotkeys");
    ui.checkbox(
        &mut c.menu_button,
        "Show the menu button (drag it to move it)",
    )
    .on_hover_text(
        "One button over the game that opens each of the app's windows. Off: \
         the tray icon's menu (and the window hotkeys below) still open them.",
    );
    window_hotkeys(ui, c);

    super::look::heading(ui, "Boss timer");
    ui.checkbox(
        &mut c.boss_timer_button,
        "Show the boss timer's hourglass (drag it to move it)",
    )
    .on_hover_text(
        "Click it when the boss can first be hurt and again at the kill. The times and your \
         average are in the Boss times, in Progress.",
    );
    ui.horizontal(|ui| {
        ui.label("Boss timer key");
        ui.add(egui::TextEdit::singleline(&mut c.boss_timer_hotkey).desired_width(140.0))
            .on_hover_text(
                "Starts and stops the boss timer, e.g. F6 or Ctrl+T, while the game is in \
                 front. Pick one the game doesn't use. Empty: only the hourglass.",
            );
    });
    ui.checkbox(
        &mut c.boss_timer_auto,
        "Start and stop the boss timer automatically (new)",
    )
    .on_hover_text(
        "Still being tested. Starts at the first hit on a boss and stops when it \
             dies. In maps, the app looks at the boss's health bar at the top of the \
             screen four times a second, and counts the fight only if \"Map \
             Completed\" follows. No picture is kept. The game has to be in English. \
             Pressing by hand still works.",
    );

    super::skill_flash::section(ui, c, flash);

    super::rune_page::section(ui, &mut c.rune_page);

    super::look::heading(ui, "Death journal");
    ui.checkbox(
        &mut c.death_pictures,
        "After a death, ask for a picture of the death summary",
    )
    .on_hover_text(
        "The app reads what killed you off it, for the Death journal. Off: the \
         journal still has when and where you died.",
    );
    ui.horizontal(|ui| {
        ui.label("Death picture key");
        ui.add(egui::TextEdit::singleline(&mut c.recap_hotkey).desired_width(140.0))
            .on_hover_text(
                "Takes that picture. The app holds this key only while its note after a \
                 death is up. Empty: use the note's button.",
            );
    });
}

/// The sign-in that brings the character in, and how that went.
fn character_import(ui: &mut egui::Ui, s: &mut Settings, outcome: &mut Outcome) {
    super::look::heading(ui, "Character import");
    ui.label(
        "Brings in your character's items, skills and passive tree, so \"vs your\" gear, DPS \
         and every build window are about the character you're playing. Sign in to GGG \
         (in your browser) and it happens by itself. GGG ends each sign-in after 7 days, \
         and the app then asks you to sign in again.",
    );
    // Before the button and while the browser is open: when the page is seen.
    if s.pob_account.is_none() {
        super::no_build::sign_in_page(ui);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(match &s.pob_account {
            Some(a) if !a.is_empty() => format!("Signed in as {a}."),
            Some(_) => "Signed in.".to_owned(),
            None => "Not signed in.".to_owned(),
        });
        let idle = !s.pob_import_busy;
        if s.pob_account.is_none() {
            if ui
                .add_enabled(
                    idle && s.config.contact().is_some(),
                    egui::Button::new("Sign in"),
                )
                .on_hover_text("Opens GGG's sign-in page in your browser")
                .on_disabled_hover_text("Set a contact email under Basics first")
                .clicked()
            {
                *outcome = Outcome::PobSignIn;
            }
        } else {
            if ui
                .add_enabled(idle, egui::Button::new("Import now"))
                .clicked()
            {
                *outcome = Outcome::PobImportNow(Box::new(s.config.clone()));
            }
            if ui
                .add_enabled(idle, egui::Button::new("Sign out"))
                .clicked()
            {
                *outcome = Outcome::PobSignOut;
            }
        }
    });
    if s.pob_account.is_some() && !s.pob_can_trade {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "This sign-in can't search the trade site: sign out and in again so that \
                     Trade for items can use it.",
                )
                .small(),
            )
            .wrap(),
        );
    }
    if !s.pob_import_status.is_empty() {
        ui.add(egui::Label::new(RichText::new(&s.pob_import_status).small()).wrap());
    }
    // Only says which: the app follows the character being played, so there is
    // nothing to pick (Ches, 2026-12-23). A line that wraps, not a grid's row:
    // a long character name made the page wider than the window.
    ui.horizontal_wrapped(|ui| {
        ui.label("Build").on_hover_text(
            "The build of the character you're playing. The app makes it when it \
             imports them",
        );
        ui.label(RichText::new(&s.pob_found).small());
    });
    egui::Grid::new("settings: import")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Import every").on_hover_text(
                "Once you are signed in, your character is imported at \
                 start and then this often while the game is open. \
                 0: only when you press Import now",
            );
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut s.config.pob_import_minutes).range(0..=1440));
                ui.label("minutes (0 = by hand)");
            });
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "The sign-in uses Path of Building's own GGG client, which GGG's rules don't allow \
             other tools to use. It is also used for the searches in Trade for items (the trade \
             site allows those only when signed in) and for price checks (it allows bigger ones \
             then; Settings > Price checks turns that off), and for nothing else. It is kept encrypted \
             for your Windows account only. An import replaces the character's build (a copy of \
             the old one is kept).",
        )
        .small()
        .weak(),
    );
}

/// The login Travel to Hideout needs (2026-12-19). The words about live
/// alerts are there only while those are offered (`LIVE_ALERTS`).
fn travel_login(ui: &mut egui::Ui, s: &mut Settings, paths: &Paths, outcome: &mut Outcome) {
    let live = super::live_shown();
    super::look::heading(ui, "pathofexile.com session");
    ui.label(if live {
        "\"Travel\" by an instant-buyout listing takes you to the seller's hideout, and a \
         trade search's \"Live alert\" tells you as new listings appear. The trade site \
         does both only for a logged-in account: log in below."
    } else {
        "\"Travel\" by an instant-buyout listing (price checks, Trade for items, the build \
         optimizer) takes you to the seller's hideout, as the trade site's \"Travel to \
         Hideout\" does. The site does that only for a logged-in account: log in below."
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Log in to pathofexile.com")
            .on_hover_text(
                "Opens a small browser window on pathofexile.com. Log in there: the app \
                 never sees your password, only the session (POESESSID) the site gives \
                 once you're in. The window then closes by itself.",
            )
            .clicked()
        {
            *outcome = Outcome::LogIn;
        }
        ui.label(if s.session_saved {
            "A session is saved."
        } else {
            "No session saved."
        });
        if ui
            .add_enabled(s.session_saved, egui::Button::new("Forget"))
            .on_hover_text("Deletes the session, and the login window's own login.")
            .clicked()
        {
            *outcome = Outcome::ForgetSession;
        }
    });
    if !s.session_status.is_empty() {
        ui.label(RichText::new(&s.session_status).small());
    }
    ui.label(
        RichText::new(
            "When the site stops taking the session, pressing Travel opens that window by \
             itself.",
        )
        .small()
        .weak(),
    );
    ui.label(
        RichText::new(
            "Anyone with the session can act as you on pathofexile.com, and GGG's terms don't \
             allow giving it to tools, so using it is your choice. It is kept encrypted for your \
             Windows account only, never in the config or the logs, and sent only to \
             pathofexile.com, with Travel presses (and live searches).",
        )
        .small()
        .color(NOTICE),
    );
    // By hand, for when the login window can't be used: folded, as the
    // button above does it all.
    session_guide(ui, &mut s.session_input, outcome);
    // Looked at once while the Settings are open (it decrypts the file).
    let unreadable = !s.session_saved
        && *s.session_unreadable.get_or_insert_with(|| {
            super::session::unreadable(&super::session::file(&paths.cache_dir))
        });
    if unreadable {
        ui.label(
            RichText::new(
                "A POESESSID is saved, but this Windows account can't open it (it was saved on \
             another PC or account): log in again.",
            )
            .small()
            .color(NOTICE),
        );
    }
}

/// The page the guide's button opens: the trade site's login.
const LOGIN_URL: &str = "https://www.pathofexile.com/login";

/// The guide's steps, in order, for finding the POESESSID in a browser.
const SESSION_STEPS: [&str; 5] = [
    "In your web browser, log in to pathofexile.com with the account you trade on \
     (the button below opens the login page).",
    "With a pathofexile.com page open, press F12: the browser's developer tools open.",
    "Chrome, Edge, Brave or Opera: open the Application tab (behind the >> if it's hidden), \
     then on the left Cookies, then https://www.pathofexile.com. \
     Firefox: the Storage tab, then Cookies, then https://www.pathofexile.com.",
    "Find the row whose Name is POESESSID. Double-click its Value (32 letters and digits), \
     press Ctrl+A, then Ctrl+C to copy it.",
    "Click the box below, press Ctrl+V, then Save session. You can close the developer tools.",
];

/// "Or paste your POESESSID by hand": the steps for finding it in a
/// browser, and the box for it.
fn session_guide(ui: &mut egui::Ui, input: &mut String, outcome: &mut Outcome) {
    egui::CollapsingHeader::new("Or paste your POESESSID by hand")
        .default_open(false)
        .show(ui, |ui| {
            for (n, step) in SESSION_STEPS.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(format!("{}.", n + 1)).strong());
                    ui.add(egui::Label::new(*step).wrap());
                });
            }
            if ui.button("Open the pathofexile.com login").clicked() {
                *outcome = Outcome::OpenUrl(LOGIN_URL.to_owned());
            }
            ui.label(
                RichText::new(
                    "It lasts until you log out of pathofexile.com in that browser (closing \
                     the tab or the browser is fine). If Travel stops being accepted, \
                     log in again and paste the new one.",
                )
                .small()
                .weak(),
            );
            // Wrapped: on a narrow panel the button goes to a second line,
            // not under the scrollbar.
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(input)
                        .password(true)
                        .hint_text("paste POESESSID")
                        .desired_width(200.0),
                );
                if ui
                    .add_enabled(!input.trim().is_empty(), egui::Button::new("Save session"))
                    .clicked()
                {
                    *outcome = Outcome::SaveSession(std::mem::take(input));
                }
            });
        });
}

/// The windows' hotkeys: one box each (empty: none), saved with the rest.
fn window_hotkeys(ui: &mut egui::Ui, c: &mut Config) {
    ui.collapsing("Window hotkeys", |ui| {
        ui.label(
            RichText::new(
                "Open and close each window while the game is in front, e.g. Ctrl+M or F7. \
                 They are taken only while the game (or one of the app's windows) is in \
                 front. Empty: none.",
            )
            .small(),
        );
        egui::Grid::new("window hotkeys")
            .num_columns(2)
            .show(ui, |ui| {
                let boxes: [(&str, &mut String); 18] = [
                    ("Market at a glance", &mut c.market_hotkey),
                    ("Settings: Loot filter", &mut c.loot_filter_hotkey),
                    ("Progress: Campaign", &mut c.campaign_hotkey),
                    ("My character: Check-up", &mut c.checkup_hotkey),
                    ("Progress: Road to 100", &mut c.road_hotkey),
                    ("My character: stats", &mut c.sheet_hotkey),
                    ("My character: Calcs", &mut c.calcs_hotkey),
                    ("My character: Skill rotation", &mut c.rotation_hotkey),
                    ("My character: Configuration", &mut c.pob_config_hotkey),
                    ("My character: Skills", &mut c.skills_hotkey),
                    ("My character: Items", &mut c.items_hotkey),
                    ("My character: Passive tree", &mut c.pob_tree_hotkey),
                    ("My character: Notes and share", &mut c.build_hotkey),
                    ("Upgrades: Optimizer", &mut c.optimizer_hotkey),
                    ("Upgrades: Trade for items", &mut c.trader_hotkey),
                    ("Crafting", &mut c.craft_hotkey),
                    (super::ask::WINDOW_TITLE, &mut c.ask_hotkey),
                    ("Settings", &mut c.settings_hotkey),
                ];
                for (name, keys) in boxes {
                    ui.label(name);
                    ui.add(egui::TextEdit::singleline(keys).desired_width(140.0));
                    ui.end_row();
                }
            });
    });
}

/// The app's PoB copy, as the Settings' "Build calculations" row says it.
pub struct PobCopyLine {
    pub version: String,
    /// The version "Go back" goes to.
    pub previous: Option<String>,
    /// A newer version that failed the app's checks, and why.
    pub held_back: Option<String>,
}

pub fn pob_copy_line(cache_dir: &std::path::Path) -> PobCopyLine {
    let state = crate::pob_copy::load_state(cache_dir);
    PobCopyLine {
        version: match crate::pob_copy::in_use(cache_dir) {
            Some((v, _)) => format!("version {v}"),
            None => "not fetched yet".to_owned(),
        },
        previous: state.previous,
        held_back: state
            .held_back
            .map(|h| format!("version {} isn't used: {}", h.version, h.reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_game_folder_says_what_was_found() {
        assert_eq!(
            game_found_hint(Some(std::path::Path::new(
                r"F:\SteamLibrary\steamapps\common\Path of Exile 2"
            ))),
            r"found: F:\SteamLibrary\steamapps\common\Path of Exile 2"
        );
        assert_eq!(
            game_found_hint(None),
            "no Steam install found: type the folder"
        );
    }
}
