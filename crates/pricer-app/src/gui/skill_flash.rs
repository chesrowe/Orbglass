//! A skill flashes beside the cursor when its cooldown ends (Ches,
//! 2026-12-28), so the player needn't look down at the skill bar in a fight.
//!
//! [`watch`] looks at that bar on the screen, `pricer_core::skill_flash`
//! says what a look means, and [`SkillFlash::show`] draws the flash. It goes
//! up once and fades: an icon that stayed would cover the fight. What it
//! draws is the skill's own icon from the game's files, found by comparing
//! the bar's picture with all of them ([`Known::faces`]). The bar's picture
//! itself is washed out with HDR on (Ches, 2026-12-28), and only stands in
//! for a skill not known by its icon.
//!
//! Only ordinary pictures of that corner of the screen are taken, with the
//! game in front, and none is kept but the last look of each icon (in
//! memory, for the Settings). Nothing is read from the game or sent to it:
//! using the skill stays the player's press.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Rect, Ui, pos2, vec2};
use pricer_core::Config;
use pricer_core::skill_flash::{self, Face, Icon, LOWER, NAMES, SLOTS, Seen, TOP, Watch};

use super::gem_icons;
use super::win::{self, Window};
use crate::recap::Picture;

/// How often the bar is looked at. A tenth of a second late is hardly
/// noticed; more often would only cost the game more.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How often it's asked whether to look at all, while not.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// How old an icon's kept picture gets before a new one replaces it.
const PICTURE_EVERY: Duration = Duration::from_secs(10);

/// How long a flash is up, and from when on it fades.
const UP_FOR: f32 = 0.8;
const FADES_FROM: f32 = 0.4;
/// How long it takes to shrink to its size: the small jump is what catches
/// the eye.
const POPS_FOR: f32 = 0.12;

/// The icon's side, in points: about what it is on the bar at 4K.
const SIDE: f32 = 46.0;
/// Room for each icon, its glow and the jump at the start included.
const CELL: f32 = 70.0;
/// The most flashes side by side. More than this at once say nothing that
/// can be taken in at a glance.
const MOST: usize = 4;
/// Where the flash is from the cursor's tip, in points: clear of the cursor
/// itself, and of what it points at.
const BESIDE: f32 = 14.0;

const TITLE: &str = "Orbglass skill ready";
const GOLD: Color32 = Color32::from_rgb(233, 200, 119);

/// A skill on the bar, to be drawn.
#[derive(Clone)]
struct Skill {
    /// Its icon's path in the game's files, once it's known by that.
    art: Option<String>,
    /// The bar as it was, for one that isn't.
    picture: Picture,
}

/// What the watching thread and the window share.
#[derive(Default)]
struct Known {
    /// The game's window title while the bar is to be looked at.
    watching: Option<String>,
    game_dir: String,
    skip: [bool; SLOTS],
    /// Skills just ready, not yet on screen.
    news: Vec<(Skill, Instant)>,
    /// Each slot's skill as last seen ready, not yet taken by the window.
    skills: [Option<Skill>; SLOTS],
    /// Every skill's icon in the game's files, once read.
    faces: Option<Arc<Vec<(String, Face)>>>,
}

/// The watching thread's end.
#[derive(Clone)]
pub struct Teller {
    known: Arc<Mutex<Known>>,
    ctx: egui::Context,
}

/// Starts the thread that looks at the skill bar, for as long as the program
/// runs.
pub fn watch(tell: Teller) {
    let looks = move || {
        let mut watch = Watch::default();
        let mut kept: [Option<Instant>; SLOTS] = [None; SLOTS];
        let mut names = Names::default();
        // A slow picture would show in the game; said once, to be found.
        let mut slow = false;
        loop {
            let title = tell.known.lock().unwrap().watching.clone();
            let Some(title) = title else {
                std::thread::sleep(ASK_EVERY);
                continue;
            };
            std::thread::sleep(LOOK_EVERY);
            let game = win::foreground().filter(|(_, t)| *t == title);
            let Some(inside) = game.and_then(|(window, _)| win::inside_of(window)) else {
                continue;
            };
            let (width, height) = (inside.right - inside.left, inside.bottom - inside.top);
            let spot = skill_flash::bar_spot(width, height);
            let at = Instant::now();
            let Some(bar) = crate::recap::screen(
                inside.left + spot.x,
                inside.top + spot.y,
                spot.width,
                spot.height,
            ) else {
                continue;
            };
            let took = at.elapsed();
            if took > LOOK_EVERY / 2 && !slow {
                slow = true;
                tracing::warn!(?took, "a look at the skill bar is slow");
            }
            let seen = watch.see(at, height, bar.width as usize, &bar.rgba);
            tracing::trace!(?seen, ?took, "the skill bar");
            for (i, seen) in seen.into_iter().enumerate() {
                let old = kept[i].is_none_or(|then| at - then >= PICTURE_EVERY);
                if !(seen == Seen::JustReady || seen == Seen::Ready && old) {
                    continue;
                }
                let spot = skill_flash::icon_spot(i, height);
                let art = Icon::of(spot, bar.width as usize, &bar.rgba)
                    .and_then(|icon| names.art_of(icon.face(), &tell));
                if let Some(picture) = crate::recap::cut_spot(&bar, skill_flash::art_spot(spot)) {
                    kept[i] = Some(at);
                    let skill = Skill { art, picture };
                    tell.tell(i, skill, (seen == Seen::JustReady).then_some(at));
                }
            }
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("skill-watch".into())
        .spawn(looks)
    {
        tracing::error!(error = %e, "skills can't flash when they are ready");
    }
}

/// Which skill a picture on the bar is, for the watching thread.
#[derive(Default)]
struct Names {
    /// Whether the game's icons are being read, or were.
    asked: bool,
    /// Those looked up, each compared with hundreds only once.
    found: Vec<(Face, Option<String>)>,
}

impl Names {
    fn art_of(&mut self, face: &Face, tell: &Teller) -> Option<String> {
        if let Some((_, art)) = self.found.iter().find(|(f, _)| f.like(face)) {
            return art.clone();
        }
        let (faces, game_dir) = {
            let k = tell.known.lock().unwrap();
            (k.faces.clone(), k.game_dir.clone())
        };
        let Some(faces) = faces else {
            // On a thread of its own: it takes seconds, and the bar is to be
            // watched meanwhile. Not before the game's tables are read, which
            // name the icons.
            if !self.asked && !pricer_core::items::all_skill_art().is_empty() {
                self.asked = true;
                read_faces(game_dir, tell.clone());
            }
            return None;
        };
        let art = face.among(&faces).cloned();
        tracing::debug!(?art, "a skill on the bar");
        self.found.push((face.clone(), art.clone()));
        art
    }
}

fn read_faces(game_dir: String, tell: Teller) {
    let read = move || {
        let started = Instant::now();
        let faces = crate::icons::skill_faces(&game_dir).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "skills flash as the screen shows them");
            Vec::new()
        });
        tracing::debug!(icons = faces.len(), took = ?started.elapsed(), "skills' icons read");
        tell.known.lock().unwrap().faces = Some(Arc::new(faces));
    };
    if let Err(e) = std::thread::Builder::new()
        .name("skill-icons".into())
        .spawn(read)
    {
        tracing::warn!(error = %e, "skills flash as the screen shows them");
    }
}

/// `poe2-pricer skill-flash --pictures FOLDER`: what the watch makes of a row
/// of pictures (PNG, by name, one each tenth of a second) of the bottom right
/// corner of a screen `height` pixels high, as JSON. For trying a change on
/// pictures of the real game without playing.
pub fn replay(folder: &std::path::Path, height: i32, game_dir: &str) -> anyhow::Result<()> {
    let mut files: Vec<_> = std::fs::read_dir(folder)?
        .filter_map(|f| Some(f.ok()?.path()))
        .filter(|f| f.extension().is_some_and(|e| e == "png"))
        .collect();
    files.sort();
    let faces = crate::icons::skill_faces(game_dir)?;
    let mut watch = Watch::default();
    let started = Instant::now();
    let (mut before, mut changes) = ([Seen::Nothing; SLOTS], Vec::new());
    let mut skills: Vec<std::collections::BTreeSet<Option<&String>>> =
        vec![Default::default(); SLOTS];
    for (n, file) in files.iter().enumerate() {
        let ([width, high], rgba) =
            super::textures::png_rgba(&std::fs::read(file)?).map_err(anyhow::Error::msg)?;
        let corner = Picture {
            width,
            height: high,
            rgba,
        };
        let mut spot = skill_flash::bar_spot(width as i32, height);
        spot.y -= height - high as i32;
        let Some(bar) = crate::recap::cut_spot(&corner, spot) else {
            anyhow::bail!("{} is too small for the skill bar", file.display());
        };
        let at = started + LOOK_EVERY * n as u32;
        let seen = watch.see(at, height, bar.width as usize, &bar.rgba);
        for (i, now) in seen.into_iter().enumerate() {
            if now != before[i] {
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                changes.push(serde_json::json!([name, NAMES[i], format!("{now:?}")]));
            }
            if matches!(now, Seen::Ready | Seen::JustReady)
                && let Some(icon) = Icon::of(
                    skill_flash::icon_spot(i, height),
                    bar.width as usize,
                    &bar.rgba,
                )
            {
                skills[i].insert(icon.face().among(&faces));
            }
        }
        before = seen;
    }
    println!(
        "{}",
        serde_json::json!({
            "pictures": files.len(),
            "icons_known": faces.len(),
            "skills": NAMES.iter().zip(&skills).collect::<Vec<_>>(),
            "changes": changes,
        })
    );
    Ok(())
}

impl Teller {
    /// Slot `i` shows `skill`; `ready`: since when, if its cooldown just
    /// ended.
    fn tell(&self, i: usize, skill: Skill, ready: Option<Instant>) {
        let mut k = self.known.lock().unwrap();
        if let Some(at) = ready
            && !k.skip[i]
        {
            tracing::debug!(slot = NAMES[i], "a skill is ready");
            k.news.push((skill.clone(), at));
            self.ctx.request_repaint();
        }
        k.skills[i] = Some(skill);
    }
}

/// One flash on screen.
struct Flash {
    icon: Drawn,
    since: Instant,
}

pub struct SkillFlash {
    tell: Teller,
    up: Vec<Flash>,
    /// The flash's window, once found.
    window: Option<Window>,
    /// Where it opened, in points: where it goes from there is set by hand
    /// each frame, and a builder that changed with it would have egui move
    /// it as well.
    opened: egui::Pos2,
    /// Each slot's icon, for the Settings.
    icons: Mutex<[Option<Drawn>; SLOTS]>,
}

/// A skill ready to be drawn.
#[derive(Clone)]
struct Drawn {
    art: Option<String>,
    /// As the bar showed it.
    seen: egui::TextureHandle,
}

impl Drawn {
    fn new(ctx: &egui::Context, name: &str, skill: Skill) -> Drawn {
        Drawn {
            seen: texture(ctx, name, &skill.picture),
            art: skill.art,
        }
    }

    /// The game's own icon, once the worker has it out of the game's files.
    fn icon(&self, ctx: &egui::Context) -> egui::TextureHandle {
        let art = self.art.as_deref();
        art.and_then(|art| gem_icons::art_texture(ctx, art))
            .unwrap_or_else(|| self.seen.clone())
    }
}

impl SkillFlash {
    pub fn new(ctx: &egui::Context) -> SkillFlash {
        SkillFlash {
            tell: Teller {
                known: Arc::default(),
                ctx: ctx.clone(),
            },
            up: Vec::new(),
            window: None,
            opened: egui::Pos2::ZERO,
            icons: Mutex::default(),
        }
    }

    pub fn teller(&self) -> Teller {
        self.tell.clone()
    }

    /// Whether to look at the bar, and which skills flash, by the settings.
    pub fn watch_for(&self, config: &Config) {
        let mut k = self.tell.known.lock().unwrap();
        let wanted = config.skill_flash.then_some(config.window_title.as_str());
        if k.watching.as_deref() != wanted {
            k.watching = wanted.map(str::to_owned);
        }
        if k.game_dir != config.game_dir {
            k.game_dir.clone_from(&config.game_dir);
        }
        k.skip = NAMES.map(|name| config.skill_flash_skip.iter().any(|s| s == name));
    }

    pub fn state(&self) -> serde_json::Value {
        let k = self.tell.known.lock().unwrap();
        serde_json::json!({
            "watching": k.watching.is_some(),
            "skip": k.skip,
        })
    }

    /// Called every frame: draws the flashes that are up beside the cursor.
    pub fn show(&mut self, ctx: &egui::Context, over_game: bool) {
        // Asked for as soon as a skill is seen, so that its icon is there by
        // the time it flashes.
        for i in 0..SLOTS {
            if let Some(drawn) = self.drawn(ctx, i) {
                _ = drawn.icon(ctx);
            }
        }
        let news = std::mem::take(&mut self.tell.known.lock().unwrap().news);
        for (skill, at) in news {
            // Not one that waited while no frame was drawn: it would tell of
            // a moment that is gone.
            if at.elapsed().as_secs_f32() < UP_FOR && self.up.len() < MOST {
                self.up.push(Flash {
                    icon: Drawn::new(ctx, "skill-ready", skill),
                    since: Instant::now(),
                });
            }
        }
        self.up.retain(|f| f.since.elapsed().as_secs_f32() < UP_FOR);
        if self.up.is_empty() || !over_game {
            // Not drawn this frame, so egui closes its window.
            self.up.clear();
            self.window = None;
            return;
        }
        let cursor = win::cursor();
        if self.window.is_none() {
            let ppp = ctx.pixels_per_point();
            self.opened = pos2(
                cursor.0 as f32 / ppp + BESIDE,
                cursor.1 as f32 / ppp + BESIDE,
            );
        }
        // Always as wide as it ever gets, so it needn't change its size with
        // each flash; what isn't drawn on is clear, and clicks go through.
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false)
            .with_resizable(false)
            // The cursor runs into it all the time: a click there has to
            // reach the game.
            .with_mouse_passthrough(true)
            .with_inner_size([CELL * MOST as f32, CELL])
            .with_position(self.opened);
        let up = &self.up;
        let ppp = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            builder,
            |ui, _class| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        for (i, flash) in up.iter().enumerate() {
                            let left = ui.max_rect().left() + CELL * (i as f32 + 0.5);
                            let middle = pos2(left, ui.max_rect().top() + CELL / 2.0);
                            let icon = flash.icon.icon(ui.ctx());
                            paint(ui, middle, &icon, flash.since.elapsed().as_secs_f32());
                        }
                    });
                ui.ctx().pixels_per_point()
            },
        );
        if self.window.is_none() {
            self.window = win::find(TITLE);
        }
        if let Some(window) = self.window {
            win::set_styles(window, true);
            let beside = (BESIDE * ppp).round() as i32;
            let mut to = (cursor.0 + beside, cursor.1 + beside);
            // Only what is drawn on has to stay on the screen.
            let size = (CELL * ppp).round() as i32;
            if let Some(area) = win::work_area_at(cursor.0, cursor.1) {
                to = win::keep_inside(to, (size * up.len() as i32, size), area);
            }
            if win::window_at(window) != Some(to) {
                win::move_to(window, to);
            }
        }
        // It fades and follows the cursor.
        ctx.request_repaint();
    }

    /// Slot `i`'s skill as last seen, if one was.
    fn drawn(&self, ctx: &egui::Context, i: usize) -> Option<Drawn> {
        let new = self.tell.known.lock().unwrap().skills[i].take();
        let icon = &mut self.icons.lock().unwrap()[i];
        if let Some(skill) = new {
            *icon = Some(Drawn::new(ctx, NAMES[i], skill));
        }
        icon.clone()
    }
}

fn texture(ctx: &egui::Context, name: &str, picture: &Picture) -> egui::TextureHandle {
    let size = [picture.width as usize, picture.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

/// How big a flash is beside its size at rest, and how much of it shows,
/// `t` seconds in.
fn stage(t: f32) -> (f32, f32) {
    let jump = 1.0 - (t / POPS_FOR).clamp(0.0, 1.0);
    let gone = ((t - FADES_FROM) / (UP_FOR - FADES_FROM)).clamp(0.0, 1.0);
    (1.0 + 0.2 * jump, 1.0 - gone)
}

/// One flash, `t` seconds in.
fn paint(ui: &Ui, middle: egui::Pos2, icon: &egui::TextureHandle, t: f32) {
    let (size, shows) = stage(t);
    let rect = Rect::from_center_size(middle, vec2(SIDE, SIDE) * size);
    // The glow, brightest at the start: rings that thin out.
    for ring in 1..=4 {
        let faint = shows * 0.35 / ring as f32 * size;
        ui.painter().rect_stroke(
            rect.expand(ring as f32 * 1.2),
            4.0 + ring as f32,
            egui::Stroke::new(1.5, GOLD.gamma_multiply(faint.min(1.0))),
            egui::StrokeKind::Outside,
        );
    }
    paint_icon(ui, rect, icon, Color32::WHITE.gamma_multiply(shows));
    ui.painter().rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(2.0, GOLD.gamma_multiply(shows)),
        egui::StrokeKind::Outside,
    );
}

fn paint_icon(ui: &Ui, rect: Rect, icon: &egui::TextureHandle, tint: Color32) {
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(icon.id(), rect, whole, tint);
}

/// A place on the bar in the player's words, for its tooltip.
fn place(i: usize) -> String {
    if i < TOP {
        format!("Top row, skill {}", i + 1)
    } else {
        format!("Bottom row, skill {}", i - TOP + 1)
    }
}

/// An icon's side in the Settings, and the room between two.
const PICK: f32 = 40.0;
const PICK_GAP: f32 = 6.0;

/// Its part of the Settings: on or off, and which skills.
pub fn section(ui: &mut Ui, c: &mut Config, flash: &SkillFlash) {
    super::look::heading(ui, "Skill cooldowns");
    ui.checkbox(
        &mut c.skill_flash,
        "Flash a skill at the cursor when its cooldown ends (new)",
    )
    .on_hover_text(
        "Still being tested. The app looks at the skill bar at the bottom right of the \
         screen ten times a second, and shows a skill's icon beside the cursor for a \
         moment when it can be used again. A skill with several uses flashes once all \
         of them are back. Works with the mouse and keyboard skill bar, not a \
         controller's.",
    );
    if !c.skill_flash {
        return;
    }
    let icons: [_; SLOTS] =
        std::array::from_fn(|i| flash.drawn(ui.ctx(), i).map(|d| d.icon(ui.ctx())));
    ui.label(if icons.iter().any(Option::is_some) {
        "Click a skill to turn its flash on or off. They are placed as on your skill bar."
    } else {
        "Your skills show here once the app has seen your skill bar: save, then play for a \
         few seconds."
    });
    ui.add_space(4.0);
    let step = PICK + PICK_GAP;
    let size = vec2(step * LOWER as f32, step * 2.0);
    let (all, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    for (i, icon) in icons.iter().enumerate() {
        // The top row's are over the lower row's last ones, as in the game.
        let (column, row) = if i < TOP {
            (i + LOWER - TOP, 0)
        } else {
            (i - TOP, 1)
        };
        let at = all.min + vec2(column as f32, row as f32) * step;
        let rect = Rect::from_min_size(at, vec2(PICK, PICK));
        let on = !c.skill_flash_skip.iter().any(|s| s == NAMES[i]);
        let id = ui.scope_id().with(("skill flash", i));
        let response = ui.interact(rect, id, egui::Sense::click());
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, place(i)));
        ui.painter()
            .rect_filled(rect, 3.0, Color32::from_rgb(12, 12, 14));
        if let Some(icon) = icon {
            let tint = if on { 255 } else { 70 };
            paint_icon(ui, rect, icon, Color32::from_gray(tint));
        }
        let edge = match (on, response.hovered()) {
            (true, _) => GOLD,
            (false, true) => Color32::from_gray(150),
            (false, false) => Color32::from_gray(70),
        };
        ui.painter().rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.5, edge),
            egui::StrokeKind::Inside,
        );
        if response.clicked() {
            if on {
                c.skill_flash_skip.push(NAMES[i].to_owned());
            } else {
                c.skill_flash_skip.retain(|s| s != NAMES[i]);
            }
        }
        let now = if on { "flashes" } else { "doesn't flash" };
        response.on_hover_text(format!("{}: {now}. Click to change it.", place(i)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flash_jumps_out_rests_and_fades_away() {
        assert_eq!(stage(0.0), (1.2, 1.0));
        assert_eq!(stage(0.3), (1.0, 1.0));
        let (size, shows) = stage(0.6);
        assert!(size == 1.0 && (0.4..0.6).contains(&shows), "{shows}");
        assert_eq!(stage(UP_FOR), (1.0, 0.0));
        // Even at its biggest it stays in its own room, glow and all.
        const { assert!(SIDE * 1.2 / 2.0 + 4.0 * 1.2 + 1.5 <= CELL / 2.0) };
    }

    #[test]
    fn only_the_skills_left_on_are_told_of() {
        let ctx = egui::Context::default();
        let flash = SkillFlash::new(&ctx);
        let config = Config {
            skill_flash: true,
            skill_flash_skip: vec!["lower 2".into()],
            ..Config::default()
        };
        flash.watch_for(&config);
        let skill = Skill {
            art: None,
            picture: Picture {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        };
        let told = |i| {
            let tell = flash.teller();
            tell.tell(i, skill.clone(), Some(Instant::now()));
            std::mem::take(&mut tell.known.lock().unwrap().news).len()
        };
        assert_eq!(told(TOP), 1);
        assert_eq!(told(TOP + 1), 0, "turned off");
        // Its picture is still kept, to be turned on by.
        assert!(flash.teller().known.lock().unwrap().skills[TOP + 1].is_some());
    }
}
