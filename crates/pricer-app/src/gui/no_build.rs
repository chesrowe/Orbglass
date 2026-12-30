//! What a build window shows while there is no build: why, and the button
//! that gets one. The app makes builds itself by importing the character
//! being played, so nothing here sends anyone to Path of Building (Ches,
//! 2026-12-23: nothing may expect it to be installed or used).
//!
//! Every build window shows this and none has the importer, so the app
//! leaves its state in egui's memory (shared by every window) each frame
//! ([`tell`]) and picks the press up from there ([`take_press`]).

use eframe::egui::{self, Id, RichText, Ui};

use super::panel::{BAD, MUTED};

/// The importer, as the button needs it.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Import {
    pub signed_in: bool,
    pub busy: bool,
    /// How the last sign-in or import went (may be empty).
    pub status: String,
}

fn state_id() -> Id {
    Id::unique("no build: the importer")
}

fn press_id() -> Id {
    Id::unique("no build: import pressed")
}

/// Leaves the importer's state for the windows drawn this frame.
pub fn tell(ctx: &egui::Context, import: Import) {
    ctx.data_mut(|d| d.insert_temp(state_id(), import));
}

/// Whether the button was pressed since this was last asked.
pub fn take_press(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(press_id()))
        .unwrap_or_default()
}

/// The button's words: what the press will do.
fn label(signed_in: bool) -> &'static str {
    if signed_in {
        "Import my character"
    } else {
        "Sign in to import"
    }
}

/// Whether the app is signed in to GGG.
pub fn signed_in(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Import>(state_id()))
        .unwrap_or_default()
        .signed_in
}

/// [`crate::pob::SIGN_IN_PAGE`] with a link for whoever wonders what Path of
/// Building is (Ches, 2026-12-30): beside every button that signs in.
pub fn sign_in_page(ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(crate::pob::SIGN_IN_PAGE).small().color(MUTED));
        let url = format!("https://github.com/{}", pricer_core::pob_copy::REPO);
        ui.hyperlink_to(RichText::new("What is Path of Building?").small(), &url)
            .on_hover_text(url);
    });
}

/// What the button does, on hover.
fn hover(signed_in: bool) -> String {
    if signed_in {
        "Brings in your character's items, skills and passive tree from your GGG account".into()
    } else {
        format!(
            "Opens the Settings, where you sign in to GGG under Character import. {}",
            crate::pob::SIGN_IN_PAGE
        )
    }
}

/// The button that signs in (or, signed in, imports), for a window that
/// needs GGG's answers but no build.
pub fn sign_in_button(ui: &mut Ui) {
    let signed_in = signed_in(ui.ctx());
    let pressed = ui
        .button(label(signed_in))
        .on_hover_text(hover(signed_in))
        .clicked();
    if pressed {
        ui.ctx().data_mut(|d| d.insert_temp(press_id(), true));
        ui.ctx().request_repaint();
    }
}

/// `problem` (why there is no build), and the way to one.
pub fn show(ui: &mut Ui, problem: &str) {
    let import: Import = ui
        .ctx()
        .data(|d| d.get_temp(state_id()))
        .unwrap_or_default();
    ui.add(egui::Label::new(RichText::new(problem).color(BAD)).wrap());
    if import.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(&import.status).color(MUTED));
        });
        return;
    }
    let pressed = ui
        .button(label(import.signed_in))
        .on_hover_text(hover(import.signed_in))
        .clicked();
    if !import.signed_in {
        sign_in_page(ui);
    }
    if pressed {
        ui.ctx().data_mut(|d| d.insert_temp(press_id(), true));
        ui.ctx().request_repaint();
    }
    // Only a failure: "Signed in." says nothing the button doesn't.
    if crate::pob_import::is_problem(&import.status) {
        ui.add(egui::Label::new(RichText::new(&import.status).small().color(BAD)).wrap());
    }
}
