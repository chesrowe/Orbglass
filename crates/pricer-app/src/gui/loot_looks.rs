//! The Loot filter tab's "Looks and sounds": every kind of drop drawn as the
//! game draws its label, and beside the list, the one picked with all that
//! can be changed of it (`pricer_core::loot_filter::looks`).
//!
//! One list and one set of controls, rather than controls under every kind:
//! there are sixteen kinds with nine settings each, and a player changes one
//! or two of them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use eframe::egui::{self, Color32, Mesh, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use pricer_core::loot_filter::Settings;
use pricer_core::loot_filter::looks::{
    Beam, Colour, Dressed, GAME_SOUNDS, Icon, Kind, Look, Rgba, Shape, Sound,
};
use pricer_core::loot_filter::settings::GroupMode;
use pricer_core::loot_filter::styles::{MAX_FONT, MAX_VOLUME, MIN_FONT};

use super::drop_sound::{self, Player};
use super::look;
use super::panel::{BAD, MUTED, PRICE};
use crate::loot_filter as lf;

/// Beside each other when the window is at least this wide; else the
/// controls go under the list.
const SIDE_BY_SIDE: f32 = 530.0;
/// How often the folder is looked at for sound files while this is on
/// screen: a file just put there shows up without the player asking.
const LOOK_FOR_FILES: Duration = Duration::from_secs(2);
/// The mark on a kind the player changed.
const CHANGED: Color32 = Color32::from_rgb(231, 180, 120);

/// What the controls are showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picked {
    Kind(Kind),
    /// One of the player's groups, by its place in their list.
    Group(usize),
}

pub struct Picker {
    picked: Picked,
    /// The sound files in the filter's folder, and when they were listed.
    files: Vec<String>,
    listed: Option<Instant>,
    player: Player,
    /// Why the last Play played nothing.
    error: Option<String>,
    /// Whether Play makes a sound and the folder may be opened: not on a
    /// harness or preview run, which says what it would have played.
    live: bool,
    /// The game's folder as the config has it (empty: looked for).
    pub game_dir: String,
    played: Option<String>,
}

impl Picker {
    pub fn new(live: bool) -> Self {
        Self {
            picked: Picked::Kind(Kind::Divine),
            files: Vec::new(),
            listed: None,
            player: Player::default(),
            error: None,
            live,
            game_dir: String::new(),
            played: None,
        }
    }

    /// For the harness.
    pub fn state(&self) -> serde_json::Value {
        serde_json::json!({
            "picked": match self.picked {
                Picked::Kind(k) => k.key().to_owned(),
                Picked::Group(i) => format!("group {i}"),
            },
            "files": self.files,
            "played": self.played,
            "error": self.error,
        })
    }

    fn list_files(&mut self) {
        if self.listed.is_none_or(|at| at.elapsed() >= LOOK_FOR_FILES) {
            self.files = lf::filter_dir()
                .map(|d| lf::sound_files(&d))
                .unwrap_or_default();
            self.listed = Some(Instant::now());
        }
    }

    fn play(&mut self, sound: &Sound, volume: u16) {
        self.error = None;
        self.played = Some(format!("{} at {volume}", sound_words(sound)));
        if !self.live {
            return;
        }
        if let Err(e) = self.try_play(sound, f64::from(volume) / f64::from(MAX_VOLUME)) {
            tracing::warn!(
                error = format!("{e:#}"),
                ?sound,
                "a drop's sound didn't play"
            );
            self.error = Some(format!("It didn't play: {e}"));
        }
    }

    fn try_play(&mut self, sound: &Sound, volume: f64) -> anyhow::Result<()> {
        match sound {
            Sound::None => Ok(()),
            // Read each time it is asked for: a fraction of a second, and
            // nothing kept in memory for a window that is rarely open.
            Sound::Game(n) => {
                let game = crate::icons::install(&self.game_dir)?;
                let wav = pricer_bundle::sounds::alert(&game, *n)?;
                self.player.play(&wav, drop_sound::WAV, volume)
            }
            Sound::File(name) => {
                let dir = lf::filter_dir().context("the filter's folder wasn't found")?;
                self.player.play_file(&dir.join(name), volume)
            }
        }
    }
}

/// The whole section.
pub fn contents(ui: &mut Ui, s: &mut Settings, picker: &mut Picker) {
    picker.list_files();
    // A group taken off, or turned into one that hides, has no look to show.
    if let Picked::Group(i) = picker.picked
        && s.groups.get(i).is_none_or(|g| g.mode == GroupMode::Hide)
    {
        picker.picked = Picked::Kind(Kind::Divine);
    }
    ui.label(
        RichText::new(
            "Pick a drop to change how it looks and sounds. What you don't change keeps its \
             usual look. Drops these rules leave to NeverSink keep his looks and sounds.",
        )
        .small()
        .color(MUTED),
    );
    let width = ui.available_width();
    if width >= SIDE_BY_SIDE {
        ui.horizontal_top(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let left = (width * 0.42).min(300.0);
            ui.allocate_ui_with_layout(
                vec2(left, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| list(ui, s, picker),
            );
            ui.allocate_ui_with_layout(
                vec2(width - left - gap, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| controls(ui, s, picker),
            );
        });
    } else {
        list(ui, s, picker);
        controls(ui, s, picker);
    }
    ui.add_space(4.0);
    let changed = s.looks.len() + s.groups.iter().filter(|g| !g.look.is_usual()).count();
    if changed > 0
        && ui
            .button("All back to the usual looks")
            .on_hover_text(format!("Forget the {changed} you changed, sounds too"))
            .clicked()
    {
        s.looks.clear();
        for g in &mut s.groups {
            g.look = Look::default();
        }
    }
}

/// Every kind of drop, then the player's groups.
fn list(ui: &mut Ui, s: &Settings, picker: &mut Picker) {
    ui.spacing_mut().item_spacing.y = 1.0;
    let part = |ui: &mut Ui, title: &str, kinds: &[Kind], picker: &mut Picker| {
        ui.label(RichText::new(title).small().color(MUTED));
        for &k in kinds {
            let changed = s.looks.get(k.key()).is_some_and(|l| !l.is_usual());
            let picked = Picked::Kind(k);
            if row(ui, k.label(), &s.look(k), changed, picker.picked == picked) {
                picker.picked = picked;
            }
        }
    };
    part(ui, "By price", &Kind::BY_PRICE, picker);
    part(ui, "Other drops", &Kind::OTHERS, picker);
    let mut groups = s
        .groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.mode != GroupMode::Hide)
        .peekable();
    if groups.peek().is_some() {
        ui.label(RichText::new("Your groups").small().color(MUTED));
    }
    for (i, g) in groups {
        let picked = Picked::Group(i);
        let on = picker.picked == picked;
        if row(ui, &g.name, &g.dressed(), !g.look.is_usual(), on) {
            picker.picked = picked;
        }
    }
}

/// One row of the list: the drop's label, and what is heard. True when
/// pressed.
fn row(ui: &mut Ui, name: &str, d: &Dressed, changed: bool, picked: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, name));
    let visuals = ui.style().interact_selectable(&response, picked);
    if picked || response.hovered() {
        ui.painter().rect_filled(rect, 2.0, visuals.weak_bg_fill);
    }
    let inner = rect.shrink2(vec2(5.0, 0.0));
    // All in one size here, or a dimmed drop's row couldn't be read; the
    // preview beside the list shows the real one.
    let galley = words(ui, name, d, 12.5, inner.width());
    let size = galley.size() + PAD * 2.0;
    let label = Rect::from_min_size(pos2(inner.left(), inner.center().y - size.y / 2.0), size);
    paint_label(ui, label, galley, d);
    let mut left = label.right() + 8.0;
    if changed {
        ui.painter()
            .circle_filled(pos2(left + 3.0, inner.center().y), 3.0, CHANGED);
        left += 11.0;
    }
    let room = inner.right() - left;
    if room > 24.0 {
        let heard = egui::WidgetText::from(RichText::new(sound_words(&d.sound)).small())
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                room,
                egui::TextStyle::Small,
            );
        let at = pos2(
            inner.right() - heard.size().x,
            inner.center().y - heard.size().y / 2.0,
        );
        ui.painter().galley(at, heard, MUTED);
    }
    let response = if changed {
        response.on_hover_text("You changed this one")
    } else {
        response
    };
    response.clicked()
}

fn sound_words(sound: &Sound) -> String {
    match sound {
        Sound::None => "silent".to_owned(),
        Sound::Game(n) => format!("sound {n}"),
        Sound::File(name) => name.clone(),
    }
}

/// The picked drop's preview and everything that can be changed of it.
fn controls(ui: &mut Ui, s: &mut Settings, picker: &mut Picker) {
    let (now, usual, title, about, example) = match picker.picked {
        Picked::Kind(k) => (
            s.look(k),
            Dressed::from(&k.usual(s)),
            k.label().to_owned(),
            k.about(),
            k.example(),
        ),
        Picked::Group(i) => {
            let g = &s.groups[i];
            (
                g.dressed(),
                pricer_core::loot_filter::settings::Group::default().dressed(),
                g.name.clone(),
                "Your own group: what it shows or how much it asks is set in Your groups.",
                "Your drop",
            )
        }
    };
    let mut look = match picker.picked {
        Picked::Kind(k) => s.looks.get(k.key()).cloned().unwrap_or_default(),
        Picked::Group(i) => s.groups[i].look.clone(),
    };
    let before = look.clone();
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        preview(ui, example, &now);
        ui.label(RichText::new(title).color(PRICE));
        ui.label(RichText::new(about).small().color(MUTED));
        // The boxes that drop down are told apart by the kind too, or one
        // left open would open the next kind's.
        let id = match picker.picked {
            Picked::Kind(k) => k.key().to_owned(),
            Picked::Group(i) => format!("group {i}"),
        };
        ui.push_id(id, |ui| {
            egui::Grid::new("look")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    colour_row(ui, "Words", now.text, &mut look.text);
                    colour_row(ui, "Border", now.border, &mut look.border);
                    colour_row(ui, "Background", now.background, &mut look.background);
                    ui.label("Size");
                    let mut font = now.font;
                    if ui
                        .add(egui::Slider::new(&mut font, MIN_FONT..=MAX_FONT))
                        .changed()
                    {
                        look.font = Some(font);
                    }
                    ui.end_row();
                    beam_row(ui, now.beam, &mut look);
                    icon_row(ui, now.icon, usual.icon, &mut look);
                    sound_rows(ui, &now, &mut look, picker);
                });
        });
        if let Sound::File(name) = &now.sound
            && !picker.files.contains(name)
        {
            let instead = match now.spare_sound {
                Some(n) => format!("the game's sound {n} plays"),
                None => "it is silent".to_owned(),
            };
            ui.label(
                RichText::new(format!(
                    "\"{name}\" isn't in the filter's folder: until it is, {instead}."
                ))
                .small()
                .color(BAD),
            );
        }
        if let Some(e) = &picker.error {
            ui.label(RichText::new(e).small().color(BAD));
        }
        ui.label(
            RichText::new(
                "For a sound of your own, put an mp3 or wav file in the filter's folder and \
                 pick it here.",
            )
            .small()
            .color(MUTED),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Open the folder").clicked() && picker.live {
                open_folder(picker);
            }
            if ui
                .add_enabled(
                    !look.is_usual(),
                    egui::Button::new("Back to its usual look"),
                )
                .clicked()
            {
                look = Look::default();
            }
        });
    });
    if look == before {
        return;
    }
    match picker.picked {
        // One with nothing changed is kept out of the file, as "By price"
        // is among the currencies.
        Picked::Kind(k) if look.is_usual() => {
            s.looks.remove(k.key());
        }
        Picked::Kind(k) => {
            s.looks.insert(k.key().to_owned(), look);
        }
        Picked::Group(i) => s.groups[i].look = look,
    }
}

fn open_folder(picker: &mut Picker) {
    picker.error = match lf::filter_dir() {
        None => Some("The game's folder for filters wasn't found.".to_owned()),
        // Made if need be: before the first filter there may be none.
        Some(dir) => std::fs::create_dir_all(&dir)
            .and_then(|()| open::that_detached(&dir))
            .err()
            .map(|e| format!("The folder didn't open: {e}")),
    };
}

fn colour_row(ui: &mut Ui, name: &str, now: Rgba, set: &mut Option<Rgba>) {
    let label = ui.label(name);
    let mut c = now;
    if ui
        .color_edit_button_srgba_unmultiplied(&mut c)
        .labelled_by(label.id)
        .changed()
    {
        *set = Some(c);
    }
    ui.end_row();
}

/// A drop-down of the game's colours. `None` offers and is `none`'s words.
fn colour_combo(
    ui: &mut Ui,
    id: &str,
    now: Option<Colour>,
    none: Option<&'static str>,
) -> Option<Colour> {
    let mut chosen = now;
    let words = now.map_or(none.unwrap_or_default(), Colour::word);
    egui::ComboBox::from_id_salt(id)
        .width(80.0)
        .selected_text(words)
        .show_ui(ui, |ui| {
            if let Some(none) = none {
                ui.selectable_value(&mut chosen, None, none);
            }
            for c in Colour::ALL {
                let [r, g, b] = c.rgb();
                ui.selectable_value(
                    &mut chosen,
                    Some(c),
                    RichText::new(c.word()).color(Color32::from_rgb(r, g, b)),
                );
            }
        });
    chosen
}

fn beam_row(ui: &mut Ui, now: Beam, look: &mut Look) {
    ui.label("Beam of light");
    ui.vertical(|ui| {
        let (colour, mut brief) = match now {
            Beam::None => (None, false),
            Beam::Lasting(c) => (Some(c), false),
            Beam::Brief(c) => (Some(c), true),
        };
        let chosen = colour_combo(ui, "beam", colour, Some("No beam"));
        ui.add_enabled(
            chosen.is_some(),
            egui::Checkbox::new(&mut brief, "Only as it drops"),
        );
        let new = match chosen {
            None => Beam::None,
            Some(c) if brief => Beam::Brief(c),
            Some(c) => Beam::Lasting(c),
        };
        if new != now {
            look.beam = Some(new);
        }
    });
    ui.end_row();
}

fn icon_row(ui: &mut Ui, now: Icon, usual: Icon, look: &mut Look) {
    ui.label("Map icon");
    ui.horizontal_wrapped(|ui| {
        let mut shape = match now {
            Icon::None => None,
            Icon::Shown { shape, .. } => Some(shape),
        };
        egui::ComboBox::from_id_salt("icon shape")
            .width(80.0)
            .selected_text(shape.map_or("No icon", Shape::label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut shape, None, "No icon");
                for s in Shape::ALL {
                    ui.selectable_value(&mut shape, Some(s), s.label());
                }
            });
        // An icon where there was none starts in the usual one's size and
        // colour, or a plain white one of the middle size.
        let (mut size, mut colour) = match (now, usual) {
            (Icon::Shown { size, colour, .. }, _)
            | (Icon::None, Icon::Shown { size, colour, .. }) => (size, colour),
            (Icon::None, Icon::None) => (1, Colour::White),
        };
        let new = match shape {
            None => Icon::None,
            Some(shape) => {
                colour = colour_combo(ui, "icon colour", Some(colour), None).unwrap_or(colour);
                const SIZES: [&str; 3] = ["Large", "Medium", "Small"];
                egui::ComboBox::from_id_salt("icon size")
                    .width(70.0)
                    .selected_text(SIZES[usize::from(size.min(2))])
                    .show_ui(ui, |ui| {
                        for (n, words) in (0u8..).zip(SIZES) {
                            ui.selectable_value(&mut size, n, words);
                        }
                    });
                Icon::Shown {
                    size,
                    colour,
                    shape,
                }
            }
        };
        if new != now {
            look.icon = Some(new);
        }
    });
    ui.end_row();
}

fn sound_rows(ui: &mut Ui, now: &Dressed, look: &mut Look, picker: &mut Picker) {
    ui.label("Sound");
    ui.horizontal_wrapped(|ui| {
        let mut sound = now.sound.clone();
        let named = |s: &Sound| match s {
            Sound::None => "No sound".to_owned(),
            Sound::Game(n) => format!("The game's {n}"),
            Sound::File(name) => name.clone(),
        };
        egui::ComboBox::from_id_salt("sound")
            .width(130.0)
            .truncate()
            .selected_text(named(&sound))
            .show_ui(ui, |ui| {
                let files = picker.files.iter().cloned().map(Sound::File);
                for choice in [Sound::None]
                    .into_iter()
                    .chain(files)
                    .chain((1..=GAME_SOUNDS).map(Sound::Game))
                {
                    let text = named(&choice);
                    ui.selectable_value(&mut sound, choice, text);
                }
            });
        if ui
            .add_enabled(sound != Sound::None, egui::Button::new("Play"))
            .on_hover_text("Hear it, as loud as it is set here")
            .clicked()
        {
            picker.play(&sound, now.volume);
        }
        if sound != now.sound {
            picker.error = None;
            look.sound = Some(sound);
        }
    });
    ui.end_row();
    ui.label("Volume");
    // The filter counts to 300; a player thinks in "as loud as it goes".
    let mut percent = (u32::from(now.volume) * 100 + 150) / u32::from(MAX_VOLUME);
    if ui
        .add_enabled(
            now.sound != Sound::None,
            egui::Slider::new(&mut percent, 0..=100).suffix("%"),
        )
        .changed()
    {
        look.volume = Some((percent * u32::from(MAX_VOLUME) / 100) as u16);
    }
    ui.end_row();
}

fn rgba([r, g, b, a]: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// The space around a label's words.
const PAD: egui::Vec2 = vec2(6.0, 3.0);

/// A label's words, `points` high, the label no wider than `room`.
fn words(ui: &Ui, name: &str, d: &Dressed, points: f32, room: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        egui::FontId::new(points, look::small_caps()),
        rgba(d.text),
    );
    // A group's name can be long: cut short rather than over its neighbour.
    job.wrap = egui::text::TextWrapping::truncate_at_width((room - PAD.x * 2.0).max(10.0));
    ui.painter().layout_job(job)
}

/// Draws a drop's label over `rect`, as the game does.
fn paint_label(ui: &Ui, rect: Rect, words: Arc<egui::Galley>, d: &Dressed) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, rgba(d.background));
    if d.border[3] > 0 {
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.5, rgba(d.border)),
            egui::StrokeKind::Inside,
        );
    }
    painter.galley(rect.min + PAD, words, rgba(d.text));
}

/// `name` as the game draws that drop's label, in the text's flow; what
/// can't be drawn there (beam, icon, sound) is said on hover.
pub fn sample(ui: &mut Ui, name: &str, d: &Dressed) {
    // The game's sizes run 18..45; drawn at a third, as a label on the
    // ground reads at a glance.
    let points = f32::from(d.font) / 3.0;
    let galley = words(ui, name, d, points, f32::INFINITY);
    let (rect, response) = ui.allocate_exact_size(galley.size() + PAD * 2.0, Sense::hover());
    paint_label(ui, rect, galley, d);
    let mut tip = Vec::new();
    match d.beam {
        Beam::None => {}
        Beam::Lasting(c) => tip.push(format!("{} beam", c.word())),
        Beam::Brief(c) => tip.push(format!("{} beam as it drops", c.word())),
    }
    if let Icon::Shown { colour, shape, .. } = d.icon {
        let (c, s) = (colour.word(), shape.label());
        tip.push(format!("minimap icon ({c} {s})"));
    }
    match &d.sound {
        Sound::None => {}
        Sound::Game(n) => tip.push(format!("alert sound {n}")),
        Sound::File(name) => tip.push(format!("plays {name}")),
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    if !tip.is_empty() {
        response.on_hover_text(tip.join(", "));
    }
}

/// The drop on dark ground, with its beam and its minimap icon.
fn preview(ui: &mut Ui, name: &str, d: &Dressed) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 2.0, Color32::from_rgb(38, 33, 27));
    let middle = pos2(rect.center().x, rect.bottom() - 34.0);
    if let Beam::Lasting(c) | Beam::Brief(c) = d.beam {
        let [r, g, b] = c.rgb();
        // Fading upward, and to both sides.
        let (top, bottom) = (rect.top(), middle.y);
        for (half, alpha) in [(9.0, 60), (3.5, 170)] {
            let mut mesh = Mesh::default();
            let strong = Color32::from_rgba_unmultiplied(r, g, b, alpha);
            for (y, c) in [(top, Color32::TRANSPARENT), (bottom, strong)] {
                mesh.colored_vertex(pos2(middle.x - half, y), c);
                mesh.colored_vertex(pos2(middle.x + half, y), c);
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(1, 2, 3);
            painter.add(mesh);
        }
    }
    // Half the game's size: near what a label is on a 1080p screen.
    let points = f32::from(d.font) / 2.0;
    let galley = words(ui, name, d, points, rect.width() - 8.0);
    let label = Rect::from_center_size(middle, galley.size() + PAD * 2.0);
    paint_label(ui, label, galley, d);
    if let Icon::Shown {
        size,
        colour,
        shape,
    } = d.icon
    {
        let radius = [11.0, 8.5, 6.5][usize::from(size.min(2))];
        let at = pos2(rect.right() - 20.0, rect.top() + 20.0);
        let [r, g, b] = colour.rgb();
        paint_shape(&painter, at, radius, shape, Color32::from_rgb(r, g, b));
    }
}

/// A minimap icon, near enough to know it by.
fn paint_shape(painter: &egui::Painter, at: Pos2, r: f32, shape: Shape, fill: Color32) {
    let edge = Stroke::new(1.0, Color32::from_black_alpha(200));
    match shape {
        Shape::Circle => {
            painter.circle(at, r * 0.9, fill, edge);
        }
        other => {
            let points: Vec<Pos2> = outline(other)
                .into_iter()
                .map(|(x, y)| at + vec2(x, y) * r)
                .collect();
            // A fan from a point inside: egui fills only outlines without
            // hollows, and a star has five.
            let hub = match other {
                // The moon's thick side; its middle is outside it.
                Shape::Moon => at + vec2(-0.6, 0.0) * r,
                _ => at,
            };
            let mut mesh = Mesh::default();
            mesh.colored_vertex(hub, fill);
            for p in &points {
                mesh.colored_vertex(*p, fill);
            }
            let n = points.len() as u32;
            for i in 0..n {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
            }
            painter.add(mesh);
            painter.add(egui::Shape::closed_line(points, edge));
        }
    }
}

/// A shape's corners around (0, 0), within 1 of it, y downward.
fn outline(shape: Shape) -> Vec<(f32, f32)> {
    use std::f32::consts::{PI, TAU};
    // `n` corners from the top, `inner` the radius of every other one.
    let ring = |n: usize, inner: f32| -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * TAU;
                let r = if i % 2 == 1 { inner } else { 1.0 };
                (a.sin() * r, -a.cos() * r)
            })
            .collect()
    };
    match shape {
        Shape::Circle => ring(24, 1.0),
        Shape::Diamond => ring(4, 1.0),
        Shape::Triangle => ring(3, 1.0),
        Shape::Pentagon => ring(5, 1.0),
        Shape::Hexagon => ring(6, 1.0),
        Shape::Star => ring(10, 0.42),
        Shape::Square => vec![(-0.8, -0.8), (0.8, -0.8), (0.8, 0.8), (-0.8, 0.8)],
        Shape::Kite => vec![(0.0, -1.0), (0.7, -0.3), (0.0, 1.0), (-0.7, -0.3)],
        Shape::UpsideDownHouse => vec![
            (-0.75, -0.8),
            (0.75, -0.8),
            (0.75, 0.2),
            (0.0, 1.0),
            (-0.75, 0.2),
        ],
        Shape::Cross => {
            let (a, b) = (0.33, 0.95);
            vec![
                (-a, -b),
                (a, -b),
                (a, -a),
                (b, -a),
                (b, a),
                (a, a),
                (a, b),
                (-a, b),
                (-a, a),
                (-b, a),
                (-b, -a),
                (-a, -a),
            ]
        }
        Shape::Raindrop => {
            // A point at the top, and most of a circle under it.
            let mut out = vec![(0.0, -1.0)];
            out.extend((0..=16).map(|i| {
                let a = -0.15 * PI + i as f32 / 16.0 * 1.3 * PI;
                (a.cos() * 0.65, 0.3 + a.sin() * 0.65)
            }));
            out
        }
        Shape::Moon => {
            // The outer edge down the left side, the inner one back up.
            let outer = (0..=16).map(|i| {
                let a = 0.3 * PI + i as f32 / 16.0 * 1.4 * PI;
                (a.cos() * 0.95, a.sin() * 0.95)
            });
            let inner = (1..16).map(|i| {
                let a = 1.65 * PI - i as f32 / 16.0 * 1.3 * PI;
                (0.35 + a.cos() * 0.75, a.sin() * 0.75)
            });
            outer.chain(inner).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_stays_in_its_place() {
        for shape in Shape::ALL {
            let points = outline(shape);
            assert!(points.len() >= 3, "{shape:?}");
            for (x, y) in points {
                assert!(x.hypot(y) <= 1.15, "{shape:?} at {x}, {y}");
            }
        }
    }

    /// The controls stay inside the window at its usual width, with the list
    /// beside them, and at its narrowest, with the list above them.
    #[test]
    fn it_fits_the_windows_width() {
        for width in [390.0, SIDE_BY_SIDE, 564.0] {
            let ctx = egui::Context::default();
            // As wide as the game's font, or wider.
            ctx.all_styles_mut(|style| {
                for font in style.text_styles.values_mut() {
                    font.size *= 1.15;
                }
            });
            let mut s = Settings::default();
            let mut picker = Picker::new(false);
            // A kind with a beam, a map icon and a sound: every row there.
            picker.picked = Picked::Kind(Kind::Divine);
            let mut used = 0.0;
            // The second frame is laid out with the first one's sizes known.
            for _ in 0..2 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.set_max_width(width);
                    let left = ui.min_rect().left();
                    contents(ui, &mut s, &mut picker);
                    used = ui.min_rect().right() - left;
                });
                // Nothing is drawn here; egui wants to be told so.
                output.textures_delta.clear();
            }
            assert!(used <= width + 0.5, "{used} wide in {width}");
        }
    }
}
