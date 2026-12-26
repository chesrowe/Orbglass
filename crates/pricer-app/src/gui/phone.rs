//! The phone page's side of the overlay (`crate::phone` has the page and the
//! reasons): it is served while the setting is on, its presses on the shop
//! are handed to the My shop tab, and a section of the Settings walks a
//! newcomer through it, Tailscale included (Ches, 2026-12-26: "whoever's
//! using it", and say plainly that it takes a download of its own).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use pricer_core::Config;
use serde_json::{Value, json};

use super::App;
use super::panel::{BAD, MUTED, PRICE};
use super::settings::Outcome;
use crate::phone::tailscale::{self, Standing};
use crate::phone::{Desk, Page, Press, Reply, SignIn};

/// Tailscale's own page, where the visitor picks their system.
const DOWNLOAD: &str = "https://tailscale.com/download";
/// How often Tailscale is asked how it stands while its steps are on screen:
/// the player is just installing it or signing in.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// The page that couldn't start is tried again: an update's restart can find
/// the program before it still holding the port.
const START_AGAIN: Duration = Duration::from_secs(5);

pub struct PhonePage {
    sign_in: Arc<Mutex<SignIn>>,
    page: Option<Page>,
    /// Why it isn't up, and when it was last tried.
    failed: Option<(String, Instant)>,
    sender: Sender<(Press, Reply)>,
    pressed: Receiver<(Press, Reply)>,
    tailscale: Tailscale,
    /// The square picture shown, and the address in it: made once.
    square: Option<(String, qrcode::QrCode)>,
    /// A harness run: any free port, and a made-up Tailscale.
    scripted: bool,
    /// May be served at all: not in a scripted run over the user's own files.
    may_serve: bool,
    /// What the last press on the shop was answered, for the harness.
    answered: Option<Result<(), String>>,
}

impl PhonePage {
    pub fn new(cache_dir: &std::path::Path, scripted: bool, read_only: bool) -> Self {
        let (sender, pressed) = channel();
        Self {
            sign_in: Arc::new(Mutex::new(SignIn::load(cache_dir))),
            page: None,
            failed: None,
            sender,
            pressed,
            tailscale: Tailscale::new(scripted),
            square: None,
            scripted,
            may_serve: !(scripted && read_only),
            answered: None,
        }
    }

    /// The presses that came in since the last frame.
    pub fn presses(&mut self) -> Vec<(Press, Reply)> {
        self.pressed.try_iter().collect()
    }

    pub fn answer(&mut self, reply: Reply, how: Result<(), String>) {
        self.answered = Some(how.clone());
        // The phone may have hung up meanwhile.
        let _ = reply.send(how);
    }

    /// A press as the phone's, for the harness.
    pub fn press(&self, press: Press) {
        let (reply, _) = tokio::sync::oneshot::channel();
        let _ = self.sender.send((press, reply));
    }

    pub fn state(&self) -> Value {
        json!({
            "on": self.page.is_some(),
            "failed": self.failed.as_ref().map(|(why, _)| why),
            "phones": self.sign_in.lock().unwrap().phones(),
            "code": self.sign_in.lock().unwrap().code().is_some(),
            // A click is judged by whether anything here moved: opening the
            // download page has a made-up Tailscale come up.
            "tailscale": format!("{:?}", self.tailscale.known()),
            // "" went through; otherwise why not.
            "answered": self.answered.as_ref().map(|a| a.clone().err().unwrap_or_default()),
        })
    }
}

impl App {
    /// Starts and stops the page with its setting. Called every frame.
    pub(super) fn keep_phone_page(&mut self, ctx: &egui::Context) {
        let (on, port) = {
            let config = self.shared.config.lock().unwrap();
            (config.phone_page, config.phone_port)
        };
        let phone = &mut self.phone;
        if !on || !phone.may_serve {
            if phone.page.take().is_some() {
                tracing::info!("the phone page is off");
                phone.tailscale.turn_off(port);
            }
            phone.failed = None;
            return;
        }
        if phone.page.is_some() {
            return;
        }
        if let Some((_, at)) = &phone.failed
            && at.elapsed() < START_AGAIN
        {
            ctx.request_repaint_after(START_AGAIN);
            return;
        }
        let shared = Arc::clone(&self.shared);
        let (send, waker) = (phone.sender.clone(), ctx.clone());
        let desk = Desk {
            config_file: self.paths.config_file.clone(),
            cache_dir: self.paths.cache_dir.clone(),
            config: Box::new(move || shared.config.lock().unwrap().clone()),
            sign_in: Arc::clone(&phone.sign_in),
            overlay: Arc::new(move |press, reply| {
                let _ = send.send((press, reply));
                // An overlay with nothing on screen doesn't look by itself.
                waker.request_repaint();
            }),
        };
        match crate::phone::start(desk, if phone.scripted { 0 } else { port }) {
            Ok(page) => {
                phone.page = Some(page);
                phone.failed = None;
                // Tailscale remembers what it passes on; asked again all the
                // same, for a port changed by hand while the app was closed.
                phone.tailscale.look(Some(port), ctx);
            }
            Err(e) => {
                let why = format!("{e:#}");
                tracing::warn!(error = %why, "the phone page couldn't start");
                phone.failed = Some((why, Instant::now()));
            }
        }
    }
}

/// How Tailscale stands on this PC. Its command takes a moment, so it is
/// asked on a thread and the last answer shown meanwhile.
struct Tailscale {
    known: Arc<Mutex<Option<Result<Standing, String>>>>,
    busy: Arc<AtomicBool>,
    looked: Option<Instant>,
    made_up: bool,
}

impl Tailscale {
    fn new(made_up: bool) -> Self {
        Self {
            known: Arc::new(Mutex::new(made_up.then_some(Ok(Standing::NotInstalled)))),
            busy: Arc::default(),
            looked: None,
            made_up,
        }
    }

    fn known(&self) -> Option<Result<Standing, String>> {
        self.known.lock().unwrap().clone()
    }

    /// Asks it again, and has it pass `port` on once it is signed in.
    fn look(&mut self, port: Option<u16>, ctx: &egui::Context) {
        if self.made_up || self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.looked = Some(Instant::now());
        let (known, busy, ctx) = (Arc::clone(&self.known), Arc::clone(&self.busy), ctx.clone());
        std::thread::spawn(move || {
            let mut now = tailscale::standing();
            // Each time, not once: the player can reset Tailscale, and
            // asking for what it does already changes nothing.
            if let (Ok(Standing::On(_)), Some(port)) = (&now, port)
                && let Err(why) = tailscale::pass_on(port)
            {
                now = Err(why);
            }
            if let Err(why) = &now {
                tracing::warn!(%why, "Tailscale");
            }
            *known.lock().unwrap() = Some(now);
            busy.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    fn turn_off(&mut self, port: u16) {
        if self.made_up {
            return;
        }
        std::thread::spawn(move || {
            // Not there, or signed out: nothing is passed on anyway.
            if let Err(why) = tailscale::stop(port) {
                tracing::debug!(%why, "Tailscale wasn't told to stop");
            }
        });
    }
}

/// The Settings' "Phone page" section. `c`: the settings as shown, whose
/// switch for it is saved at once (`Outcome::PhonePage`), as its buttons do
/// something at once.
pub fn section(ui: &mut egui::Ui, phone: &mut PhonePage, c: &Config, outcome: &mut Outcome) {
    super::look::separator(ui);
    super::look::heading(ui, "Phone page");
    ui.label(
        "See your long search, shop, upgrades and flips on your phone, wherever you are, \
         while this PC is on.",
    );
    ui.label(
        "It needs Tailscale, a separate free program that doesn't come with this app. It \
         links your own PC and phone privately, so nobody else can reach the page.",
    );
    if !c.phone_page {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Turn on the phone page").clicked() {
                *outcome = Outcome::PhonePage(true);
            }
            if ui.button("Get Tailscale").clicked() {
                *outcome = get_tailscale(phone);
            }
        });
        return;
    }
    if let Some((why, _)) = &phone.failed {
        ui.colored_label(BAD, format!("The page couldn't start: {why}."));
    }
    let due = |at: Instant| at.elapsed() >= LOOK_AGAIN;
    if phone.page.is_some() && phone.tailscale.looked.is_none_or(due) {
        phone.tailscale.look(Some(c.phone_port), ui.ctx());
    }
    ui.ctx().request_repaint_after(LOOK_AGAIN);

    let standing = phone.tailscale.known();
    let name = match &standing {
        Some(Ok(Standing::On(name))) => Some(name.clone()),
        _ => None,
    };
    step(ui, 1, name.is_some(), |ui| match &standing {
        None => {
            ui.label("Looking for Tailscale on this PC...");
        }
        Some(Ok(Standing::NotInstalled)) => {
            ui.label("Get Tailscale on this PC and sign in to it.");
            if ui
                .button("Get Tailscale")
                .on_hover_text("Opens Tailscale's own download page in your browser")
                .clicked()
            {
                *outcome = get_tailscale(phone);
            }
        }
        Some(Ok(Standing::Off)) => {
            ui.label(
                "Tailscale is on this PC but not connected. Click its icon by the clock and \
                 sign in.",
            );
        }
        Some(Ok(Standing::On(_))) => {
            ui.label("Tailscale is on and signed in on this PC.");
        }
        Some(Err(why)) => {
            ui.colored_label(BAD, why);
        }
    });
    let phones = phone.sign_in.lock().unwrap().phones();
    step(ui, 2, phones > 0, |ui| {
        ui.label(
            "Get the Tailscale app on your phone (App Store or Google Play) and sign in with \
             the same account.",
        );
    });
    step(ui, 3, phones > 0, |ui| {
        ui.label(match phones {
            0 => "Add your phone:".to_owned(),
            1 => "One phone is signed in.".to_owned(),
            n => format!("{n} phones are signed in."),
        });
        let ready = name.is_some() && phone.page.is_some();
        let add = if phones == 0 {
            "Add a phone"
        } else {
            "Add another phone"
        };
        if ui
            .add_enabled(ready, egui::Button::new(add))
            .on_disabled_hover_text("First Tailscale on this PC (step 1)")
            .clicked()
            && let Err(e) = phone.sign_in.lock().unwrap().new_code()
        {
            tracing::warn!(error = %e, "no code");
        }
        if phones > 0
            && ui
                .button("Forget all phones")
                .on_hover_text("Every phone has to be added again")
                .clicked()
            && let Err(e) = phone.sign_in.lock().unwrap().forget_all()
        {
            tracing::warn!(error = format!("{e:#}"), "phones not forgotten on disk");
        }
    });
    if let Some(name) = &name {
        // The PC's short name: easier to type, and Chrome warns of a plain
        // http page only under a full name (Tailscale encrypts it anyway).
        let short = name.split('.').next().unwrap_or(name);
        let address = tailscale::address(short, c.phone_port);
        add_a_phone(ui, phone, &address);
        ui.horizontal_wrapped(|ui| {
            ui.label("On your phone, the page is at");
            ui.label(RichText::new(&address).color(PRICE).strong())
                .on_hover_text(format!(
                    "If that doesn't open, try {}",
                    tailscale::address(name, c.phone_port)
                ));
        });
    }
    if ui.button("Turn off the phone page").clicked() {
        *outcome = Outcome::PhonePage(false);
    }
}

/// The button both states show. A scripted run opens no page: its made-up
/// Tailscale is there and signed in from then on.
fn get_tailscale(phone: &PhonePage) -> Outcome {
    if phone.scripted {
        *phone.tailscale.known.lock().unwrap() =
            Some(Ok(Standing::On("my-pc.tail1234.ts.net".into())));
    }
    Outcome::OpenUrl(DOWNLOAD.to_owned())
}

/// A step's number, grey once it is done, and what is in it.
fn step(ui: &mut egui::Ui, n: u8, done: bool, contents: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_wrapped(|ui| {
        let number = RichText::new(format!("{n}.")).strong();
        ui.label(if done { number.color(MUTED) } else { number });
        contents(ui);
    });
}

/// While a code lasts: the square for the phone's camera, which opens the
/// page and signs in, and the code for typing.
fn add_a_phone(ui: &mut egui::Ui, phone: &mut PhonePage, address: &str) {
    let Some((code, left)) = phone.sign_in.lock().unwrap().code() else {
        phone.square = None;
        return;
    };
    // The time left, and the phone coming in.
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    // After the `#`: a part of the address no browser sends anywhere.
    let whole = format!("{address}/#code={code}");
    if phone.square.as_ref().is_none_or(|(of, _)| *of != whole) {
        phone.square = qrcode::QrCode::new(&whole).ok().map(|q| (whole, q));
    }
    if let Some((_, square)) = &phone.square {
        draw(ui, square);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Point your phone's camera at the square, or open the page and type");
        let code = ui.label(RichText::new(code).monospace().strong().size(18.0));
        // Not in a picture of the Settings sent to someone: it adds a phone.
        super::picture::cover(ui.ctx(), code.rect);
    });
    let minutes = left.as_secs().div_ceil(60);
    ui.label(
        RichText::new(format!(
            "For one phone, for {minutes} more minute{}.",
            if minutes == 1 { "" } else { "s" }
        ))
        .color(MUTED),
    );
}

/// Dark on white with the white edge cameras need, whatever the app's look.
fn draw(ui: &mut egui::Ui, square: &qrcode::QrCode) {
    const DOT: f32 = 5.0;
    const EDGE: usize = 4;
    let across = square.width() + 2 * EDGE;
    let side = egui::Vec2::splat(across as f32 * DOT);
    let (rect, _) = ui.allocate_exact_size(side, egui::Sense::hover());
    // It holds the code, which a picture sent to someone mustn't.
    super::picture::cover(ui.ctx(), rect);
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    for (i, colour) in square.to_colors().into_iter().enumerate() {
        if colour == qrcode::Color::Dark {
            let (x, y) = (i % square.width() + EDGE, i / square.width() + EDGE);
            let at = rect.min + egui::vec2(x as f32, y as f32) * DOT;
            let dot = egui::Rect::from_min_size(at, egui::Vec2::splat(DOT));
            painter.rect_filled(dot, 0.0, Color32::BLACK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_the_settings_doesnt_give_away_the_code_that_adds_a_phone() {
        let folder = tempfile::tempdir().unwrap();
        let mut phone = PhonePage::new(folder.path(), true, true);
        let ctx = egui::Context::default();
        let mut told = Vec::new();
        for with_code in [false, true] {
            if with_code {
                phone.sign_in.lock().unwrap().new_code().unwrap();
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                add_a_phone(ui, &mut phone, "http://my-pc:8471");
            });
            output.textures_delta.clear();
            told.push(super::super::picture::told_to_cover(&ctx));
        }
        assert!(told[0].is_empty(), "no code, nothing to hide: {told:?}");
        // The square a camera reads it from, and the code to type.
        assert_eq!(told[1].len(), 2, "{told:?}");
        assert!(told[1][0].width() > 100.0, "the whole square: {told:?}");
    }
}
