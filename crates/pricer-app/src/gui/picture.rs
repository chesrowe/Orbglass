//! The camera button: a picture of a window on the clipboard, ready to paste
//! to someone (roadmap, 2026-12-26: it replaces Ches's snipping tool).
//!
//! It is in every window's title bar and the price panel's title row, drawn
//! by [`button`], and a window's last call is [`finish`]. Both windows'
//! bars and that call are `title_bar.rs`'s, so a new window has it unasked.
//!
//! **The press only asks.** The picture is taken in the next frame, drawn
//! without the button's own tooltip and this file's note, which would
//! otherwise be in it. It is read from what the app painted, not from the
//! screen: a window behind another, or half off the screen, comes out whole.
//!
//! **Names are covered** unless the player asks for them ("Copy with
//! names"): [`crate::share_picture::names_in`] says what a name is, and they
//! are looked for in every text of the frame ([`covers`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Ui, pos2, vec2};

use crate::share_picture::{Part, Picture, names_in};

/// How long the note stays, once the pointer is off it.
const NOTE_STAYS: Duration = Duration::from_secs(10);
/// A picture that hasn't come by then won't: its window was closed.
const GIVE_UP: Duration = Duration::from_secs(3);
/// The most sellers' names remembered: a guard, far over what a day shows.
const MOST_NAMES: usize = 5000;

/// What the player pressed in the note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    /// Copy it again, its names shown (true) or covered.
    Copy(bool),
    Save,
    OpenFolder,
}

/// A picture asked for, until it is there.
struct Asked {
    window: egui::ViewportId,
    /// The frame of the press, which still has the button's tooltip.
    frame: u64,
    since: Instant,
    /// The player's own names (`None`: not told yet, so not taken yet).
    own: Option<Vec<String>>,
    /// The covers and the part of the window wanted, of the frame painted.
    covers: Vec<Part>,
    part: Part,
    /// Filled when the frame is painted.
    painted: super::shell::WindowShot,
}

/// A picture taken, with its note under the button.
struct Taken {
    window: egui::ViewportId,
    picture: Arc<Picture>,
    covers: Vec<Part>,
    /// The copy on the clipboard has its names.
    named: bool,
    says: String,
    bad: bool,
    file: Option<PathBuf>,
    until: Instant,
    pressed: Option<Press>,
}

#[derive(Default)]
struct State {
    asked: Option<Asked>,
    taken: Option<Taken>,
    /// Names drawn that may not look like one ([`name`]).
    names: HashSet<String>,
    /// Pictures drawn this frame that may hold names ([`cover`]).
    hidden: Vec<(egui::ViewportId, u64, Rect)>,
}

/// Kept in egui's memory, as the title bars that draw the button have no
/// other way to the app; shared, as the clipboard is written on a thread.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(egui::Id::unique("pictures"))
            .clone()
    })
}

/// Says that `name`, about to be drawn, is somebody's. For sellers: most are
/// found by their `#1234`, but not one with a space in it, nor (should GGG
/// send one) one without a number.
pub fn name(ctx: &egui::Context, name: &str) {
    let shared = shared(ctx);
    let mut state = shared.lock();
    if state.names.len() < MOST_NAMES && !state.names.contains(name) {
        state.names.insert(name.to_owned());
    }
}

/// Says that what is drawn in `rect` may have names in it that can't be
/// read, being a picture itself.
pub fn cover(ctx: &egui::Context, rect: Rect) {
    let (window, frame) = (ctx.viewport_id(), ctx.cumulative_frame_nr());
    let shared = shared(ctx);
    let mut state = shared.lock();
    state.hidden.retain(|(w, f, _)| *w != window || *f == frame);
    state.hidden.push((window, frame, rect));
}

/// What [`cover`] was told of the window being drawn, for tests elsewhere.
#[cfg(test)]
pub fn told_to_cover(ctx: &egui::Context) -> Vec<Rect> {
    let shared = shared(ctx);
    let state = shared.lock();
    state.hidden.iter().map(|(_, _, rect)| *rect).collect()
}

/// The camera, `side` points across, and under it the note about the last
/// picture of this window. Gives how far down the note reaches.
pub fn button(ui: &mut Ui, side: f32) -> Option<f32> {
    let ctx = ui.ctx().clone();
    let window = ctx.viewport_id();
    let shared = shared(&ctx);
    let taking = shared
        .lock()
        .asked
        .as_ref()
        .is_some_and(|a| a.window == window);
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Copy a picture"));
    let colour = if response.hovered() && !taking {
        Color32::WHITE
    } else {
        Color32::from_rgb(200, 180, 130)
    };
    paint_camera(ui, rect.shrink(side * 0.12), colour);
    if taking {
        // In the picture: no tooltip, no note.
        return None;
    }
    let clicked = response.clicked();
    response
        .on_hover_text("Copy a picture of this window, to paste to someone (names are covered)")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if clicked {
        ask(&ctx);
        return None;
    }
    note(ui, rect, &shared)
}

/// Asks for a picture of the window being drawn.
pub fn ask(ctx: &egui::Context) {
    ask_of(ctx, ctx.viewport_id());
}

/// Asks for a picture of `window`, drawn or not at the moment.
pub fn ask_of(ctx: &egui::Context, window: egui::ViewportId) {
    let shared = shared(ctx);
    let mut state = shared.lock();
    state.taken = None;
    state.asked = Some(Asked {
        window,
        frame: ctx.cumulative_frame_nr_for(window),
        since: Instant::now(),
        own: None,
        covers: Vec::new(),
        part: Part::default(),
        painted: Arc::default(),
    });
    // The window's next frame has the picture; the app's, which every
    // window is drawn in, tells the names first.
    ctx.request_repaint();
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// Whether one is on its way, or being copied.
pub fn asked(ctx: &egui::Context) -> bool {
    let shared = shared(ctx);
    let state = shared.lock();
    state.asked.is_some() || state.taken.is_some()
}

/// A camera in lines: the game's art has none.
fn paint_camera(ui: &Ui, rect: Rect, colour: Color32) {
    let at = |x: f32, y: f32| {
        pos2(
            rect.left() + x * rect.width(),
            rect.top() + y * rect.height(),
        )
    };
    let stroke = egui::Stroke::new((rect.width() * 0.08).max(1.2), colour);
    let outline = [
        (0.0, 0.26),
        (0.26, 0.26),
        (0.36, 0.1),
        (0.64, 0.1),
        (0.74, 0.26),
        (1.0, 0.26),
        (1.0, 0.88),
        (0.0, 0.88),
    ];
    let outline = outline.map(|(x, y)| at(x, y)).to_vec();
    ui.painter().add(Shape::closed_line(outline, stroke));
    ui.painter()
        .circle_stroke(at(0.5, 0.56), rect.width() * 0.18, stroke);
}

/// The note under the button at `button`: what became of the picture, and
/// what else can be done with it.
fn note(ui: &Ui, button: Rect, shared: &Shared) -> Option<f32> {
    let ctx = ui.ctx();
    let mut state = shared.lock();
    let taken = state
        .taken
        .as_mut()
        .filter(|t| t.window == ctx.viewport_id())?;
    let shown = egui::Area::new(egui::Id::unique("picture note"))
        // Over the window's own lists and tips, which it was opened after.
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(button.right_bottom() + vec2(0.0, 6.0))
        .constrain_to(ctx.content_rect())
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(21, 19, 15))
                .stroke(egui::Stroke::new(1.0, Color32::from_rgb(120, 96, 50)))
                .corner_radius(4.0)
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    let colour = if taken.bad {
                        super::panel::BAD
                    } else {
                        super::panel::PRICE
                    };
                    ui.colored_label(colour, &taken.says);
                    ui.horizontal(|ui| {
                        if taken.file.is_some() {
                            if ui.button("Open the folder").clicked() {
                                taken.pressed = Some(Press::OpenFolder);
                            }
                        } else if ui.button("Save as a file").clicked() {
                            taken.pressed = Some(Press::Save);
                        }
                        // Only where a name was covered: else both are the same.
                        if !taken.covers.is_empty() {
                            let label = if taken.named {
                                "Copy without names"
                            } else {
                                "Copy with names"
                            };
                            if ui.button(label).clicked() {
                                taken.pressed = Some(Press::Copy(!taken.named));
                            }
                        }
                    });
                });
        })
        .response;
    if ctx.rect_contains_pointer(shown.layer_id, shown.rect) {
        taken.until = taken.until.max(Instant::now() + Duration::from_secs(3));
    }
    if taken.pressed.is_some() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    let left = taken.until.saturating_duration_since(Instant::now());
    ctx.request_repaint_after(left);
    let bottom = shown.rect.bottom();
    if left.is_zero() && taken.pressed.is_none() {
        state.taken = None;
    }
    Some(bottom)
}

/// Called last by a window: takes the picture asked of it, of `part` (in
/// points; the price panel's window is larger than the panel).
///
/// Asked again on every pass until the picture is there: egui may throw a
/// pass away and draw the frame anew (the panel does when it moves in its
/// window), and what was asked to be painted goes with it.
pub fn finish(ctx: &egui::Context, part: Rect) {
    let shared = shared(ctx);
    let mut state = shared.lock();
    let State {
        asked,
        names,
        hidden,
        ..
    } = &mut *state;
    let Some(asked) = asked.as_mut().filter(|a| a.window == ctx.viewport_id()) else {
        return;
    };
    let frame = ctx.cumulative_frame_nr();
    let (true, Some(own)) = (frame > asked.frame, &asked.own) else {
        ctx.request_repaint();
        return;
    };
    let ppp = ctx.pixels_per_point();
    let names: Vec<String> = own.iter().chain(names.iter()).cloned().collect();
    let mut covered = covers(ctx, &names);
    let pictures = hidden
        .iter()
        .filter(|(w, f, _)| *w == asked.window && *f == frame);
    covered.extend(pictures.map(|(_, _, r)| *r));
    // To the nearest pixel, as egui paints it: rounded outwards like a cover,
    // the price panel (585.2 points high, say) had a row of nothing under it.
    asked.part = [
        part.left().max(0.0),
        part.top().max(0.0),
        part.right().min(ctx.content_rect().right()),
        part.bottom().min(ctx.content_rect().bottom()),
    ]
    .map(|v| (v * ppp).round() as usize);
    asked.covers = covered
        .iter()
        .map(|r| r.intersect(part))
        .filter(Rect::is_positive)
        .map(|r| pixels(r, ppp))
        .collect();
    let painted = Arc::clone(&asked.painted);
    drop(state);
    super::shell::read_painted(ctx, &painted);
    // The frame after is when the app picks it up.
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// Every pixel that `rect` (in points) touches: no edge of a name is left.
fn pixels(rect: Rect, ppp: f32) -> Part {
    let low = |v: f32| (v * ppp).floor().max(0.0) as usize;
    let high = |v: f32| (v * ppp).ceil().max(0.0) as usize;
    [
        low(rect.left()),
        low(rect.top()),
        high(rect.right()),
        high(rect.bottom()),
    ]
}

/// Where the names are in the frame drawn so far, in points: looked for in
/// each text of each layer (the window, and the lists and tips over it).
fn covers(ctx: &egui::Context, own: &[String]) -> Vec<Rect> {
    let mut layers: HashSet<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    // The window itself is no area of its own, so not among them.
    layers.insert(egui::LayerId::background());
    let mut found = Vec::new();
    for layer in layers {
        let to_window = ctx.layer_transform_to_global(layer).unwrap_or_default();
        ctx.graphics(|g| {
            for shape in g.get(layer).into_iter().flat_map(|l| l.all_entries()) {
                let before = found.len();
                in_shape(&shape.shape, own, &mut found);
                for rect in &mut found[before..] {
                    // Scrolled out of sight, there is nothing to cover.
                    *rect = to_window * rect.intersect(shape.clip_rect);
                }
            }
        });
    }
    found.retain(Rect::is_positive);
    found
}

fn in_shape(shape: &Shape, own: &[String], found: &mut Vec<Rect>) {
    match shape {
        Shape::Vec(shapes) => {
            for s in shapes {
                in_shape(s, own, found);
            }
        }
        Shape::Text(text) => {
            // The whole text, as laid out: one cut short with "..." still
            // shows the start of a name that would no longer look like one.
            let names = names_in(&text.galley.job.text, own);
            if names.is_empty() {
                return;
            }
            if text.angle != 0.0 {
                found.push(text.visual_bounding_rect());
                return;
            }
            let mut first = 0;
            for row in &text.galley.rows {
                let at = text.pos + row.pos.to_vec2();
                for name in &names {
                    // The name's part in this row: it may be split over two.
                    let from = name.start.max(first) - first;
                    let to = name.end.saturating_sub(first).min(row.glyphs.len());
                    let Some(glyphs) = row.glyphs.get(from..to).filter(|g| !g.is_empty()) else {
                        continue;
                    };
                    let left = glyphs[0].pos.x;
                    let last = &glyphs[glyphs.len() - 1];
                    let right = last.pos.x + last.advance_width;
                    let rect = Rect::from_min_max(
                        Pos2::new(at.x + left, at.y),
                        Pos2::new(at.x + right, at.y + row.size.y),
                    );
                    found.push(rect.expand(1.0));
                }
                first += row.glyphs.len() + usize::from(row.ends_with_newline);
            }
        }
        _ => {}
    }
}

impl super::App {
    /// Before a frame's windows: tells the names to cover for a picture
    /// asked for, puts one that was painted on the clipboard, and does what
    /// was pressed in its note.
    pub(super) fn keep_pictures(&mut self, ctx: &egui::Context) {
        let shared = shared(ctx);
        let mut state = shared.lock();
        let mut ready = None;
        if let Some(asked) = &mut state.asked {
            if asked.own.is_none() {
                asked.own = Some(self.own_names());
            }
            let image = asked
                .painted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(image) = image {
                let mut whole = from_painted(&image);
                whole.make_solid();
                let [left, top, ..] = asked.part;
                let covers = asked.covers.iter().map(|[l, t, r, b]| {
                    [
                        l.saturating_sub(left),
                        t.saturating_sub(top),
                        r.saturating_sub(left),
                        b.saturating_sub(top),
                    ]
                });
                ready = Some(Taken {
                    window: asked.window,
                    picture: Arc::new(whole.cut(asked.part)),
                    covers: covers.collect(),
                    named: false,
                    says: "Copying...".into(),
                    bad: false,
                    file: None,
                    until: Instant::now() + NOTE_STAYS,
                    pressed: Some(Press::Copy(false)),
                });
            } else if asked.since.elapsed() > GIVE_UP {
                tracing::warn!("no picture of the window came");
                state.asked = None;
            }
        }
        if ready.is_some() {
            state.asked = None;
            state.taken = ready;
        }
        let Some(taken) = &mut state.taken else {
            return;
        };
        let Some(press) = taken.pressed.take() else {
            return;
        };
        taken.until = Instant::now() + NOTE_STAYS;
        let folder = self.pictures_folder();
        if press == Press::OpenFolder {
            drop(state);
            self.open_link(folder.display().to_string());
            return;
        }
        if let Press::Copy(named) = press {
            taken.named = named;
        }
        let mut picture = (*taken.picture).clone();
        if !taken.named {
            picture.cover(&taken.covers);
        }
        let of = Arc::clone(&taken.picture);
        drop(state);
        // A harness run leaves the PC's clipboard alone.
        let clip = self
            .harness_clipboard
            .is_none()
            .then(|| Arc::clone(&self.shared));
        let ctx = ctx.clone();
        // Not in the frame: packing a large window's picture takes a while.
        std::thread::spawn(move || {
            let png = pricer_bundle::dds::to_png(&pricer_bundle::dds::Image {
                width: picture.width as u32,
                height: picture.height as u32,
                rgba: picture.rgba.clone(),
            })
            .map_err(|e| e.to_string());
            let done = png.and_then(|png| match press {
                Press::Save => save(&folder, &png).map(Some),
                _ => {
                    if let Some(app) = clip {
                        let _own = app.clip.own_writes();
                        super::clip::put_picture(&picture.dib(), &png)?;
                    }
                    Ok(None)
                }
            });
            let shared = self::shared(&ctx);
            let mut state = shared.lock();
            // Another may have been taken meanwhile.
            if let Some(t) = state
                .taken
                .as_mut()
                .filter(|t| Arc::ptr_eq(&t.picture, &of))
            {
                (t.says, t.bad) = match &done {
                    Ok(Some(_)) => (
                        "Saved in your Pictures, in the folder Orbglass.".into(),
                        false,
                    ),
                    Ok(None) if t.named => {
                        ("Copied with names. Paste it with Ctrl+V.".into(), false)
                    }
                    Ok(None) => ("Picture copied. Paste it with Ctrl+V.".into(), false),
                    Err(e) if press == Press::Save => (format!("Couldn't save it: {e}"), true),
                    Err(e) => (format!("Couldn't copy it: {e}"), true),
                };
                if let Ok(Some(file)) = done {
                    t.file = Some(file);
                }
            }
            drop(state);
            ctx.request_repaint();
        });
    }

    /// The names a picture mustn't give away unasked: the player's
    /// characters, account and Windows user (it is in the paths the
    /// Settings show).
    fn own_names(&self) -> Vec<String> {
        let cache = &self.paths.cache_dir;
        let mut names = self.campaign.characters();
        // The game's log knows only those played while the app was there.
        let account = crate::campaign::load_account(cache).unwrap_or_default();
        names.extend(account.into_iter().map(|c| c.name));
        let accounts = [
            Some(self.config().shop_account),
            crate::shop::signed_in_account(cache),
        ];
        for account in accounts.into_iter().flatten() {
            names.extend(crate::share_picture::with_bare_name(account.trim()));
        }
        names.extend(std::env::var("USERNAME").ok());
        names
    }

    /// Where pictures are saved: with the player's own, a harness run's
    /// among its files.
    fn pictures_folder(&self) -> PathBuf {
        let own = directories::UserDirs::new()
            .and_then(|d| Some(d.picture_dir()?.join("Orbglass")))
            .filter(|_| self.harness.is_none());
        own.unwrap_or_else(|| self.paths.cache_dir.join("pictures"))
    }

    /// For the harness: the last picture, as it was copied.
    pub(super) fn picture_copied(&self, ctx: &egui::Context) -> Option<egui::ColorImage> {
        let shared = shared(ctx);
        let state = shared.lock();
        let taken = state.taken.as_ref().filter(|t| t.pressed.is_none())?;
        let mut picture = (*taken.picture).clone();
        if !taken.named {
            picture.cover(&taken.covers);
        }
        Some(egui::ColorImage::from_rgba_unmultiplied(
            [picture.width, picture.height],
            &picture.rgba,
        ))
    }

    /// For the harness's `state`.
    pub(super) fn picture_state(&self, ctx: &egui::Context) -> serde_json::Value {
        let shared = shared(ctx);
        let state = shared.lock();
        serde_json::json!(state.taken.as_ref().map(|t| serde_json::json!({
            "says": t.says,
            "covered": t.covers.len(),
            "any_covered": !t.covers.is_empty(),
            "with_names": t.named,
            "width": t.picture.width,
            "height": t.picture.height,
            "saved": t.file.is_some(),
        })))
    }
}

/// The pixels as OpenGL gave them (egui's `ColorImage` only holds them).
fn from_painted(image: &egui::ColorImage) -> Picture {
    let [width, height] = image.resolution();
    let rgba = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    Picture {
        width,
        height,
        rgba,
    }
}

fn save(folder: &Path, png: &[u8]) -> Result<PathBuf, String> {
    // SAFETY: it only reads the clock.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let when = format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let file = crate::share_picture::free_file(folder, &when);
    std::fs::write(&file, png).map_err(|e| e.to_string())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a frame, and looks for names in it, with `own` known.
    fn covered(own: &[&str], mut draw: impl FnMut(&mut Ui)) -> Vec<Rect> {
        let own: Vec<String> = own.iter().map(|s| s.to_string()).collect();
        let ctx = egui::Context::default();
        let mut found = Vec::new();
        // Twice: egui sizes an area unseen in its first frame.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                draw(ui);
                found = covers(ui.ctx(), &own);
            });
            output.textures_delta.clear();
        }
        found
    }

    #[test]
    fn a_seller_is_covered_and_the_words_beside_it_arent() {
        let mut label = Rect::NOTHING;
        let found = covered(&[], |ui| {
            label = ui.label("5 exalted from Some_Seller#1234").rect;
        });
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(label.expand(2.0).contains_rect(found[0]));
        assert!(found[0].left() > label.left() + 20.0, "the price is left");
        assert!(found[0].right() >= label.right() - 1.0, "to its last digit");
    }

    #[test]
    fn a_name_split_over_two_rows_or_cut_short_is_covered() {
        let split = covered(&["Two Words"], |ui| {
            // Room for the longer word, not for both.
            ui.set_max_width(45.0);
            ui.label("Two Words");
        });
        assert_eq!(split.len(), 2, "{split:?}");
        let cut = covered(&[], |ui| {
            ui.set_max_width(60.0);
            ui.add(egui::Label::new("A_Very_Long_Seller_Name#1234").truncate());
        });
        assert_eq!(cut.len(), 1, "{cut:?}");
    }

    #[test]
    fn names_in_tips_and_typing_boxes_are_covered_and_none_out_of_sight() {
        let mut typed = "Me#1234".to_owned();
        assert_eq!(
            covered(&[], |ui| {
                ui.text_edit_singleline(&mut typed);
            })
            .len(),
            1
        );
        let over = covered(&[], |ui| {
            egui::Area::new(egui::Id::unique("a tip"))
                .order(egui::Order::Tooltip)
                .show(ui.ctx(), |ui| ui.label("Me#1234"));
        });
        assert_eq!(over.len(), 1);
        let scrolled = covered(&[], |ui| {
            egui::ScrollArea::vertical()
                .max_height(40.0)
                .show(ui, |ui| {
                    ui.add_space(200.0);
                    ui.label("Me#1234");
                });
        });
        assert!(scrolled.is_empty(), "{scrolled:?}");
    }

    #[test]
    fn a_picture_waits_for_the_frame_after_the_press_and_the_names() {
        let ctx = egui::Context::default();
        let frame = |own: bool| {
            if own && let Some(a) = &mut shared(&ctx).lock().asked {
                a.own = Some(Vec::new());
            }
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if !own {
                    ask(ui.ctx());
                }
                finish(ui.ctx(), Rect::EVERYTHING);
            });
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .any(|s| matches!(s.shape, Shape::Callback(_)))
        };
        assert!(!frame(false), "the frame of the press has the tooltip");
        assert!(frame(true));
        assert_eq!(
            shared(&ctx).lock().asked.as_ref().unwrap().part[2..],
            [400, 300]
        );
    }
}
