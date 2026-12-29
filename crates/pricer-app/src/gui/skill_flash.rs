//! The skills that are ready, shown where the player looks in a fight anyway,
//! rather than down at the skill bar. One of two ways, by the Settings:
//!
//! - On the character's own life bar, as small icons that are there for as
//!   long as their skill is ready (Ches, 2026-12-29). [`ride`] finds that bar.
//! - Beside the cursor: a skill pops up when its cooldown ends (Ches,
//!   2026-12-28), and fades after a few seconds, or goes at once when it is
//!   used.
//!
//! [`watch`] looks at that bar on the screen, `pricer_core::skill_flash`
//! says what a look means, and [`SkillFlash::show`] draws the skills. What
//! it draws is the skill's own icon from the game's files, found by comparing
//! the bar's picture with all of them. The bar's picture itself is washed out
//! with HDR on (Ches, 2026-12-28), and only stands in for a skill not known by
//! its icon.
//!
//! Only pictures of those two parts of the screen are taken (the life bar's
//! frame by frame, as Windows gives them to a screen recorder: [`Eyes`]), with
//! the game in front, and none is kept but the last look of each icon (in
//! memory, for the Settings). Nothing is read from the game or sent to it:
//! using the skill stays the player's press.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Rect, Ui, pos2, vec2};
use pricer_core::Config;
use pricer_core::boss_watch::Spot;
use pricer_core::config::{SKILL_FLASH_AT, SKILL_FLASH_FAR, SKILL_FLASH_SECONDS};
use pricer_core::life_bar::{self, Camera, Rest, Row, View};
use pricer_core::skill_flash::{
    self, Files, LOOKS_A_SECOND, LOWER, NAMES, Popup, Popups, SLOTS, Seen, TOP, Watch,
};

use super::frames::Frames;
use super::gem_icons;
use super::win::{self, Window};
use crate::recap::Picture;

/// How often the bar is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(1000 / LOOKS_A_SECOND as u64);

/// How often it's asked whether to look at all, while not.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// How old an icon's kept picture gets before a new one replaces it.
const PICTURE_EVERY: Duration = Duration::from_secs(10);

/// How long a popup takes to fade when its time is up, and when its skill was
/// used: then it is in the way.
const FADES_FOR: f32 = 1.0;
const USED_FADES_FOR: f32 = 0.15;
/// How long it takes to shrink to its size: the small jump is what catches
/// the eye.
const POPS_FOR: f32 = 0.12;
/// How long its glow is bright. After that it is there to be looked at, not
/// to call.
const GLOWS_FOR: f32 = 0.8;
/// News older than this is of a moment that is gone (no frame was drawn).
const STALE: Duration = Duration::from_secs(1);

/// The icon's side, in points: about what it is on the bar at 4K.
const SIDE: f32 = 46.0;
/// Room for each icon, its glow and the jump at the start included.
const CELL: f32 = 70.0;
/// The popups are in rows of this many.
const ROW: usize = 4;
const ROWS: usize = SLOTS.div_ceil(ROW);

/// How often the popups are put beside the cursor again, while there are any.
const FOLLOW_EVERY: Duration = Duration::from_millis(8);

/// How long the example beside the cursor stays after its place was last
/// changed in the Settings.
const EXAMPLE_FOR: Duration = Duration::from_secs(1);

/// How often it is asked whether to look for the life bar, while not.
const RIDE_ASKS: Duration = Duration::from_millis(160);
/// The least time from one look for the life bar to the next: every frame of a
/// 144 Hz screen, and not each one of a faster one.
const RIDE_EVERY: Duration = Duration::from_millis(6);
/// The same where only ordinary pictures can be had: these cost far more, and
/// tell little more for being taken more often.
const RIDE_EVERY_PICTURE: Duration = Duration::from_millis(20);
/// How long a new frame is waited for: the game shows them all the time.
const FRAME_WAIT: Duration = Duration::from_millis(100);
/// How long ordinary pictures do after frames failed: a change of resolution
/// is over by then, and what never works isn't tried all the time.
const FRAMES_AGAIN: Duration = Duration::from_secs(2);
/// How long the icons' window stays open, clear, without the life bar: in a
/// fight the bar is covered for moments all the time, and a new window each
/// time would flicker.
const KEPT_OPEN: Duration = Duration::from_secs(2);
/// Room round the icons for their glow, in pixels at 4K.
const GLOW: f32 = 9.0 / 172.0;

const TITLE: &str = "Orbglass skill ready";
/// The window on the life bar. A name of its own, as it can open in the same
/// moment as the other closes.
const BAR_TITLE: &str = "Orbglass ready skills";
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
    news: Vec<(usize, Skill, Instant)>,
    /// Whether the skills go on the life bar rather than to the cursor.
    on_bar: bool,
    /// Since when each slot's skill is ready, if it is. Long ago for one not
    /// seen on cooldown before: it is no news.
    ready: [Option<Instant>; SLOTS],
    /// The life bar as the icons take it, on the screen; none while it isn't
    /// to be seen.
    bar: Option<Bar>,
    /// The icons' window, and where it is from the bar's top left corner.
    riding: Option<(Window, (i32, i32))>,
    /// Slots whose skill was used, still on screen.
    used: Vec<usize>,
    /// The popups' window, while it is to follow the cursor.
    follow: Option<Follow>,
    /// Each slot's skill as last seen ready, not yet taken by the window.
    skills: [Option<Skill>; SLOTS],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Bar {
    x: i32,
    y: i32,
    width: i32,
}

/// The watching thread's end.
#[derive(Clone)]
pub struct Teller {
    known: Arc<Mutex<Known>>,
    ctx: egui::Context,
}

/// Starts the thread that looks at the skill bar, for as long as the program
/// runs.
pub fn watch(tell: Teller, cache_dir: std::path::PathBuf) {
    follow(tell.clone());
    ride(tell.clone());
    let looks = move || {
        // Begun with the first look, once the game's icons are read.
        let mut watch: Option<Watch> = None;
        let mut popups = Popups::default();
        let mut kept: [Option<(Instant, Option<String>)>; SLOTS] = Default::default();
        // A slow picture would show in the game; said once, to be found.
        let mut slow = false;
        loop {
            let (title, game_dir) = {
                let k = tell.known.lock().unwrap();
                (k.watching.clone(), k.game_dir.clone())
            };
            let Some(title) = title else {
                std::thread::sleep(ASK_EVERY);
                continue;
            };
            let watch = watch.get_or_insert_with(|| Watch::new(icons(&game_dir, &cache_dir)));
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
            let changes = popups.look(&seen);
            tell.ready(at, popups.ready(), &seen);
            for (i, seen) in seen.into_iter().enumerate() {
                if changes[i] == Some(Popup::Down) {
                    tell.used(i);
                }
                let art = watch.art(i).map(str::to_owned);
                // Another skill in its place (other weapons in hand) at once.
                let old = kept[i]
                    .as_ref()
                    .is_none_or(|(then, was)| at - *then >= PICTURE_EVERY || *was != art);
                if !(seen == Seen::JustReady || seen == Seen::Ready && old) {
                    continue;
                }
                let spot = skill_flash::icon_spot(i, height);
                if let Some(picture) = crate::recap::cut_spot(&bar, skill_flash::art_spot(spot)) {
                    kept[i] = Some((at, art.clone()));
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

/// Keeps the popups' window beside the cursor, on a thread of its own: it is
/// up for much of a fight, and moving it with each frame of the whole app
/// would have all of that drawn over and over, and lag behind.
fn follow(tell: Teller) {
    let steps = move || {
        loop {
            let to_follow = tell.known.lock().unwrap().follow;
            let Some(to_follow) = to_follow else {
                std::thread::sleep(FOLLOW_EVERY * 4);
                continue;
            };
            let to = to_follow.beside_cursor();
            if win::window_at(to_follow.window) != Some(to) {
                win::move_soon(to_follow.window, to);
            }
            std::thread::sleep(FOLLOW_EVERY);
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("skill-follow".into())
        .spawn(steps)
    {
        tracing::error!(error = %e, "the skills that are ready don't follow the cursor");
    }
}

/// Finds the character's life bar, and keeps the icons' window on it, on a
/// thread of its own: it looks far more often than the skill bar needs, and
/// drawing the app must not hold it up.
fn ride(tell: Teller) {
    let looks = move || {
        let (mut rest, mut camera) = (Rest::default(), Camera::default());
        let mut eyes = Eyes::default();
        // Where the last look found the bar.
        let mut place = None;
        // Said once, to be found when the icons don't come up.
        let mut said = false;
        loop {
            let title = {
                let mut k = tell.known.lock().unwrap();
                let wanted = k.on_bar && k.ready.iter().any(Option::is_some);
                if !wanted {
                    k.bar = None;
                }
                k.watching.clone().filter(|_| wanted)
            };
            let game = title.and_then(|title| win::foreground().filter(|(_, t)| *t == title));
            let Some(inside) = game.and_then(|(window, _)| win::inside_of(window)) else {
                (rest, place) = (Rest::default(), None);
                eyes = Eyes::default();
                tell.bar(None);
                std::thread::sleep(RIDE_ASKS);
                continue;
            };
            let (width, height) = (inside.right - inside.left, inside.bottom - inside.top);
            let usual = life_bar::usual(width, height);
            let begun = Instant::now();
            let last = tell.known.lock().unwrap().bar;
            // Nothing new on the screen: the bar is where it was.
            if let Some(found) = eyes.look(inside, &mut camera, last.map(|b| (b.x, b.y))) {
                place = found;
            }
            let at = Instant::now();
            let bar = rest.look(at, height, place).map(|(x, y)| Bar {
                x,
                y,
                width: usual.width,
            });
            tracing::trace!(?place, ?bar, took = ?begun.elapsed(), "the life bar");
            if let Some(bar) = bar
                && !said
            {
                said = true;
                tracing::info!(?bar, "the character's life bar is found");
            }
            tell.bar(bar);
            std::thread::sleep(eyes.every().saturating_sub(begun.elapsed()));
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("skill-ride".into())
        .spawn(looks)
    {
        tracing::error!(error = %e, "the skills that are ready can't sit on the life bar");
    }
}

/// How [`ride`] sees the screen.
#[derive(Default)]
struct Eyes {
    /// Frame by frame, where that works.
    frames: Option<Frames>,
    /// Ordinary pictures until then.
    pictures_until: Option<Instant>,
    /// When the frame last looked at was shown, by Windows' counter.
    shown: Option<i64>,
    /// How long the graphics card took to hand that frame over.
    copied_in: Duration,
}

impl Eyes {
    /// Looks for the bar in the game's window, `last` where it was: where it
    /// is, or none if nowhere, all on the desktop. None at all if the screen
    /// shows nothing new.
    fn look(
        &mut self,
        inside: win::Area,
        camera: &mut Camera,
        last: Option<(i32, i32)>,
    ) -> Option<Option<(i32, i32)>> {
        let size = (inside.right - inside.left, inside.bottom - inside.top);
        let last = last.map(|(x, y)| (x - inside.left, y - inside.top));
        let on_desktop =
            |at: Option<(i32, i32)>| at.map(|(x, y)| (inside.left + x, inside.top + y));
        let part = |spot: Spot| win::Area {
            left: inside.left + spot.x,
            top: inside.top + spot.y,
            right: inside.left + spot.x + spot.width,
            bottom: inside.top + spot.y + spot.height,
        };
        self.open(inside);
        if let Some(frames) = &mut self.frames {
            // Every place the camera may ask for, as one part of the frame.
            let [first, middle, end] = [View::Left, View::Middle, View::Right].map(|view| {
                part(life_bar::around(
                    life_bar::home(size.0, size.1, view),
                    size.1,
                ))
            });
            let all = win::Area {
                left: first.left,
                right: end.right,
                ..middle
            };
            let failed = match frames.next(all, FRAME_WAIT) {
                Ok(None) => return None,
                Ok(Some(shot)) => {
                    self.shown = Some(shot.shown);
                    self.copied_in = shot.copied_in;
                    let cut = |spot| shot.cut(part(spot));
                    return Some(on_desktop(camera.look(
                        Instant::now(),
                        size,
                        last,
                        |spot, near, known| {
                            // Hardly ever far from where it was a frame ago.
                            let close = life_bar::close_to(near, size.1);
                            let found = bar_in(&cut, close, size.1, near, known);
                            // One without mana: there may be one with it.
                            found
                                .filter(|(_, mana)| *mana)
                                .or_else(|| bar_in(&cut, spot, size.1, near, known))
                        },
                    )));
                }
                Err(e) => e,
            };
            tracing::debug!(error = %failed, "no frames of the screen for a while");
            self.frames = None;
            self.pictures_until = Some(Instant::now() + FRAMES_AGAIN);
        }
        self.shown = None;
        let cut = |spot| {
            let p = part(spot);
            crate::recap::screen(p.left, p.top, spot.width, spot.height)
        };
        let look = |spot, near, known| bar_in(&cut, spot, size.1, near, known);
        Some(on_desktop(camera.look(Instant::now(), size, last, look)))
    }

    /// Has the frames of the screen the game is on, if they can be had.
    fn open(&mut self, inside: win::Area) {
        let (x, y) = (
            (inside.left + inside.right) / 2,
            (inside.top + inside.bottom) / 2,
        );
        if self
            .pictures_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        if self.frames.as_ref().is_none_or(|f| !f.has(x, y)) {
            // Let go first: a screen's frames are given out once a program.
            self.frames = None;
            match Frames::at(x, y) {
                Ok(frames) => self.frames = Some(frames),
                Err(e) => {
                    tracing::debug!(error = %e, "no frames of the screen: pictures instead");
                    self.pictures_until = Some(Instant::now() + FRAMES_AGAIN);
                }
            }
        }
    }

    fn every(&self) -> Duration {
        if self.frames.is_some() {
            RIDE_EVERY
        } else {
            RIDE_EVERY_PICTURE
        }
    }
}

/// The bar in one part of the game's window, nearest `near`, and whether it
/// has mana.
fn bar_in(
    cut: &impl Fn(Spot) -> Option<Picture>,
    spot: Spot,
    height: i32,
    near: (i32, i32),
    known: bool,
) -> Option<((i32, i32), bool)> {
    let corner = (spot.x, spot.y);
    let picture = cut(spot)?;
    let near = (near.0 - corner.0, near.1 - corner.1);
    let (wide, rgba) = (picture.width as usize, &picture.rgba);
    let (bar, mana) = if known {
        life_bar::find_known(height, wide, rgba, near)?
    } else {
        (life_bar::find(height, wide, rgba, near)?, true)
    };
    Some(((corner.0 + bar.x, corner.1 + bar.y), mana))
}

/// `poe2-pricer skill-flash --time SECONDS`: how fast the life bar is looked
/// for while the game is in front, frame by frame and by ordinary pictures,
/// and how many frames the screen gets meanwhile and with no look at all, for
/// a third of the time each, as JSON. For telling what a change costs, in the
/// real game; nothing is shown or kept.
pub fn time_looks(seconds: u32, title: &str) -> anyhow::Result<()> {
    let game = win::foreground().filter(|(_, t)| t == title);
    let Some(inside) = game.and_then(|(window, _)| win::inside_of(window)) else {
        anyhow::bail!("{title:?} isn't in front");
    };
    let part = Duration::from_secs(u64::from(seconds.max(3)) / 3);
    let mut said = serde_json::Map::new();
    for way in ["frames", "pictures", "no_looks"] {
        let mut eyes = Eyes::default();
        // Frames are given out once a program: where the eyes don't have
        // them, they are only counted, which costs next to nothing.
        let mut counted = None;
        if way != "frames" {
            eyes.pictures_until = Some(Instant::now() + part * 2);
            counted = Frames::at(
                (inside.left + inside.right) / 2,
                (inside.top + inside.bottom) / 2,
            )
            .ok();
        }
        let (mut camera, mut last, mut found) = (Camera::default(), None, 0);
        let (mut took, mut age, mut copied) = (Vec::new(), Vec::new(), Vec::new());
        let (started, busy) = (Instant::now(), win::busy_for());
        while started.elapsed() < part {
            if let Some(frames) = &mut counted {
                frames.count()?;
            }
            if way == "no_looks" {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            let begun = Instant::now();
            if let Some(place) = eyes.look(inside, &mut camera, last) {
                last = place;
                found += usize::from(place.is_some());
                took.push(begun.elapsed().as_secs_f64() * 1000.0);
                if let Some(shown) = eyes.shown {
                    age.push(win::ms_since(shown));
                    copied.push(eyes.copied_in.as_secs_f64() * 1000.0);
                }
            }
            std::thread::sleep(eyes.every().saturating_sub(begun.elapsed()));
        }
        let ran = started.elapsed().as_secs_f64();
        let busy = (win::busy_for() - busy).as_secs_f64();
        let shown = eyes.frames.as_ref().or(counted.as_ref()).map(|f| f.shown);
        // The middle one, one in ten and one in a hundred.
        let spread = |mut all: Vec<f64>| {
            all.sort_by(f64::total_cmp);
            [0.5, 0.9, 0.99].map(|part| all.get((all.len() as f64 * part) as usize).copied())
        };
        said.insert(
            way.into(),
            serde_json::json!({
                "by_frames": eyes.frames.is_some(),
                // What the game shows, as far as the screen keeps up with it.
                "screen_frames_a_second": shown.map(|n| n as f64 / ran),
                "looks_a_second": took.len() as f64 / ran,
                "found": found,
                "looks": took.len(),
                // From asking for a frame (and so waiting for it) to its bar.
                "took_ms": spread(took),
                // The part of that the graphics card took to hand it over.
                "copied_ms": spread(copied),
                // From the frame's being shown to its bar's being known.
                "behind_ms": spread(age),
                "share_of_a_core": busy / ran,
            }),
        );
    }
    println!("{}", serde_json::to_string_pretty(&said)?);
    Ok(())
}

/// Where the popups are to be.
#[derive(Clone, Copy)]
struct Follow {
    window: Window,
    /// How many there are.
    popups: usize,
    /// Of the first one's middle, from the cursor, in points.
    at: (i32, i32),
    /// Pixels to a point.
    scale: f32,
}

impl Follow {
    fn beside_cursor(&self) -> (i32, i32) {
        let cursor = win::cursor();
        self.beside(cursor, win::work_area_at(cursor.0, cursor.1))
    }

    /// The window's top left corner with the cursor there, on a screen with
    /// that much room.
    fn beside(&self, cursor: (i32, i32), room: Option<win::Area>) -> (i32, i32) {
        let cell = CELL * self.scale;
        // The popups grow away from the cursor: to the left when left of it.
        let start = |cursor: i32, at: i32, cells: usize| {
            let middle = cursor as f32 + at as f32 * self.scale;
            if at >= 0 {
                middle - cell / 2.0
            } else {
                middle + cell / 2.0 - cell * cells as f32
            }
        };
        let (across, down) = (self.popups.min(ROW), self.popups.div_ceil(ROW));
        let mut to = (
            start(cursor.0, self.at.0, across).round() as i32,
            start(cursor.1, self.at.1, down).round() as i32,
        );
        // Only what is drawn on has to stay on the screen, not the whole
        // window.
        if let Some(room) = room {
            let size = (cell * across as f32, cell * down as f32);
            to = win::keep_inside(to, (size.0 as i32, size.1 as i32), room);
        }
        let empty = |at: i32, all: usize, cells: usize| {
            if at >= 0 {
                0
            } else {
                (cell * (all - cells) as f32).round() as i32
            }
        };
        (
            to.0 - empty(self.at.0, ROW, across),
            to.1 - empty(self.at.1, ROWS, down),
        )
    }
}

/// The middle of popup `i` in the window, in points.
fn cell(i: usize, at: (i32, i32)) -> egui::Pos2 {
    let place = |n: usize, all: usize, at: i32| {
        let n = if at >= 0 { n } else { all - 1 - n };
        CELL * (n as f32 + 0.5)
    };
    pos2(place(i % ROW, ROW, at.0), place(i / ROW, ROWS, at.1))
}

/// `poe2-pricer skill-flash --life-bar --pictures FOLDER`: where the life bar
/// is found in each picture (PNG, in order of their names) of the middle of a
/// screen `height` pixels high, and how long a look takes, as JSON.
pub fn replay_life_bar(folder: &std::path::Path, height: i32) -> anyhow::Result<()> {
    let mut near = None;
    let (mut found, mut took) = (Vec::new(), Vec::new());
    for file in pictures(folder)? {
        let ([width, high], rgba) =
            super::textures::png_rgba(&std::fs::read(&file)?).map_err(anyhow::Error::msg)?;
        let started = Instant::now();
        // They are of the part searched, so the bar's home is in the middle.
        let bar = life_bar::usual(width as i32, height);
        let home = (bar.x, (high as i32 - bar.height) / 2);
        let bar = life_bar::find(height, width as usize, &rgba, near.unwrap_or(home));
        took.push(started.elapsed().as_secs_f64() * 1000.0);
        near = bar.map(|b| (b.x, b.y)).or(near);
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        found.push(serde_json::json!([name, bar.map(|b| [b.x, b.y])]));
    }
    took.sort_by(f64::total_cmp);
    println!(
        "{}",
        serde_json::json!({
            "found": found,
            "middle_ms": took.get(took.len() / 2),
            "most_ms": took.last(),
        })
    );
    Ok(())
}

/// The PNGs of a folder, by name.
fn pictures(folder: &std::path::Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut files: Vec<_> = std::fs::read_dir(folder)?
        .filter_map(|f| Some(f.ok()?.path()))
        .filter(|f| f.extension().is_some_and(|e| e == "png"))
        .collect();
    files.sort();
    Ok(files)
}

/// The game's own icons, or none if they can't be read: the bar is watched
/// all the same, less surely.
fn icons(game_dir: &str, cache_dir: &std::path::Path) -> Files {
    let started = Instant::now();
    let files = crate::icons::skill_faces(game_dir, cache_dir).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "skills flash as the screen shows them");
        Files::default()
    });
    tracing::info!(icons = files.len(), took = ?started.elapsed(), "watching the skill bar");
    files
}

/// `poe2-pricer skill-flash --pictures FOLDER`: what the watch makes of a row
/// of pictures (PNG, by name, one each tenth of a second) of the bottom right
/// corner of a screen `height` pixels high, as JSON. For trying a change on
/// pictures of the real game without playing.
pub fn replay(
    folder: &std::path::Path,
    height: i32,
    game_dir: &str,
    cache_dir: &std::path::Path,
) -> anyhow::Result<()> {
    let files = pictures(folder)?;
    let files_read = crate::icons::skill_faces(game_dir, cache_dir)?;
    let icons_known = files_read.len();
    let mut watch = Watch::new(files_read);
    let (mut popups, mut shown) = (Popups::default(), Vec::new());
    let started = Instant::now();
    let (mut before, mut changes) = ([Seen::Nothing; SLOTS], Vec::new());
    let mut skills: Vec<std::collections::BTreeSet<Option<String>>> =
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
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        for (i, change) in popups.look(&seen).into_iter().enumerate() {
            if let Some(change) = change {
                shown.push(serde_json::json!([name, NAMES[i], format!("{change:?}")]));
            }
        }
        for (i, now) in seen.into_iter().enumerate() {
            if now != before[i] {
                changes.push(serde_json::json!([name, NAMES[i], format!("{now:?}")]));
            }
            if matches!(now, Seen::Ready | Seen::JustReady) {
                skills[i].insert(watch.art(i).map(str::to_owned));
            }
        }
        before = seen;
    }
    println!(
        "{}",
        serde_json::json!({
            "pictures": files.len(),
            "icons_known": icons_known,
            "skills": NAMES.iter().zip(&skills).collect::<Vec<_>>(),
            "changes": changes,
            "popups": shown,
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
            k.news.push((i, skill.clone(), at));
            self.ctx.request_repaint();
        }
        k.skills[i] = Some(skill);
    }

    /// Which skills are ready, by a look `at`.
    fn ready(&self, at: Instant, ready: [bool; SLOTS], seen: &[Seen; SLOTS]) {
        let mut k = self.known.lock().unwrap();
        let mut changed = false;
        for i in 0..SLOTS {
            let since = match (k.ready[i], ready[i]) {
                (_, false) => None,
                (_, true) if seen[i] == Seen::JustReady => Some(at),
                (Some(since), true) => Some(since),
                // Longer ago than a glow lasts.
                (None, true) => Some(at.checked_sub(Duration::from_secs(60)).unwrap_or(at)),
            };
            changed |= since != k.ready[i];
            k.ready[i] = since;
        }
        if changed && k.on_bar {
            self.ctx.request_repaint();
        }
    }

    /// Where the life bar is, or that it isn't to be seen.
    fn bar(&self, bar: Option<Bar>) {
        let mut k = self.known.lock().unwrap();
        // Only its coming and going is drawn anew. Its window is moved here,
        // at once.
        if k.bar.is_some() != bar.is_some() || k.bar.map(|b| b.width) != bar.map(|b| b.width) {
            self.ctx.request_repaint();
        }
        k.bar = bar;
        if let (Some(bar), Some((window, by))) = (bar, k.riding) {
            let to = (bar.x + by.0, bar.y + by.1);
            if win::window_at(window) != Some(to) {
                win::move_soon(window, to);
            }
        }
    }

    fn used(&self, i: usize) {
        tracing::debug!(slot = NAMES[i], "a skill was used");
        self.known.lock().unwrap().used.push(i);
        self.ctx.request_repaint();
    }
}

/// One popup on screen.
struct Up {
    slot: usize,
    icon: Drawn,
    since: Instant,
    /// Since when it is going, and how many seconds that takes.
    going: Option<(Instant, f32)>,
}

impl Up {
    /// How much of it is gone, 0 to 1.
    fn gone(&self) -> f32 {
        self.going.map_or(0.0, |(since, takes)| {
            (since.elapsed().as_secs_f32() / takes).min(1.0)
        })
    }
}

pub struct SkillFlash {
    tell: Teller,
    up: Vec<Up>,
    /// Where the Settings are just putting the popups, and since when: shown
    /// beside the real cursor, as only there it can be judged.
    example: Mutex<Option<((i32, i32), Instant)>>,
    /// The popups' window, once found.
    window: Option<Window>,
    /// Where it opened, in points: where it goes from there is set by hand
    /// each frame, and a builder that changed with it would have egui move
    /// it as well.
    opened: egui::Pos2,
    /// The window on the life bar, once found; its pixels to a point, and
    /// the bar it was last drawn for, and when.
    bar_window: Option<Window>,
    bar_scale: Option<f32>,
    /// Where it opened, in points: as `opened`.
    bar_opened: egui::Pos2,
    bar_seen: Option<(Bar, Instant)>,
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
            example: Mutex::default(),
            window: None,
            opened: egui::Pos2::ZERO,
            bar_window: None,
            bar_scale: None,
            bar_opened: egui::Pos2::ZERO,
            bar_seen: None,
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
        k.on_bar = config.skill_flash_life_bar;
        k.skip = NAMES.map(|name| config.skill_flash_skip.iter().any(|s| s == name));
    }

    pub fn state(&self) -> serde_json::Value {
        let k = self.tell.known.lock().unwrap();
        serde_json::json!({
            "watching": k.watching.is_some(),
            "on_life_bar": k.on_bar,
            "skip": k.skip,
        })
    }

    /// Takes in what the watching thread told.
    fn update(&mut self, ctx: &egui::Context, config: &Config) {
        let (news, used) = {
            let mut k = self.tell.known.lock().unwrap();
            (std::mem::take(&mut k.news), std::mem::take(&mut k.used))
        };
        let now = Instant::now();
        let stays = config.skill_flash_seconds;
        let stays = stays.clamp(*SKILL_FLASH_SECONDS.start(), *SKILL_FLASH_SECONDS.end());
        let stays = Duration::from_secs(stays.into());
        // Before the news: a skill used and ready again since the last frame
        // is up.
        for up in &mut self.up {
            if used.contains(&up.slot) {
                up.going = Some((now, USED_FADES_FOR));
            } else if up.going.is_none() && up.since.elapsed() >= stays {
                up.going = Some((now, FADES_FOR));
            }
        }
        for (slot, skill, at) in news {
            if at.elapsed() < STALE {
                self.up.retain(|u| u.slot != slot);
                self.up.push(Up {
                    slot,
                    icon: Drawn::new(ctx, "skill-ready", skill),
                    since: now,
                    going: None,
                });
            }
        }
        let off = |u: &Up| config.skill_flash_skip.iter().any(|s| s == NAMES[u.slot]);
        self.up
            .retain(|u| config.skill_flash && u.gone() < 1.0 && !off(u));
    }

    /// Called every frame: draws the skills that are ready, where the
    /// Settings have them.
    pub fn show(&mut self, ctx: &egui::Context, over_game: bool, config: &Config) {
        // Asked for as soon as a skill is seen, so that its icon is there by
        // the time it pops up.
        for i in 0..SLOTS {
            if let Some(drawn) = self.drawn(ctx, i) {
                _ = drawn.icon(ctx);
            }
        }
        self.update(ctx, config);
        let on_bar = config.skill_flash && config.skill_flash_life_bar;
        self.show_on_bar(ctx, on_bar && over_game, config);
        if on_bar {
            // For the bar, not to pop up if the cursor is chosen next.
            self.up.clear();
        }
        let example = *self.example.lock().unwrap();
        let example = example.filter(|(_, at)| at.elapsed() < EXAMPLE_FOR);
        let at = example.map_or((config.skill_flash_x, config.skill_flash_y), |(at, _)| at);
        let at = {
            let near = |v: i32| v.clamp(-SKILL_FLASH_FAR, SKILL_FLASH_FAR);
            (near(at.0), near(at.1))
        };
        // Each icon (none: a skill yet to be seen), how long it is up, and
        // how much of it is gone.
        let icons: Vec<(Option<egui::TextureHandle>, f32, f32)> = if example.is_some() {
            let seen = (0..SLOTS).find_map(|i| self.drawn(ctx, i));
            vec![(seen.map(|d| d.icon(ctx)), GLOWS_FOR, 0.0)]
        } else if over_game {
            let popup = |u: &Up| {
                let up_for = u.since.elapsed().as_secs_f32();
                (Some(u.icon.icon(ctx)), up_for, u.gone())
            };
            self.up.iter().map(popup).collect()
        } else {
            // Kept for when the game is back in front.
            Vec::new()
        };
        if icons.is_empty() {
            // Not drawn this frame, so egui closes its window.
            self.window = None;
            self.tell.known.lock().unwrap().follow = None;
            return;
        }
        if self.window.is_none() {
            let (ppp, cursor) = (ctx.pixels_per_point(), win::cursor());
            self.opened = pos2(cursor.0 as f32 / ppp, cursor.1 as f32 / ppp);
        }
        // Always as big as it ever gets, so it needn't change its size with
        // each popup; what isn't drawn on is clear, and clicks go through.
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
            .with_inner_size([CELL * ROW as f32, CELL * ROWS as f32])
            .with_position(self.opened);
        let scale = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            builder,
            |ui, _class| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        for (i, (icon, t, gone)) in icons.iter().enumerate() {
                            let middle = ui.max_rect().min + cell(i, at).to_vec2();
                            paint(ui, middle, icon.as_ref(), *t, *gone);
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
            let follow = Follow {
                window,
                popups: icons.len(),
                at,
                scale,
            };
            win::move_to(window, follow.beside_cursor());
            self.tell.known.lock().unwrap().follow = Some(follow);
        }
        // Drawn over and over only while something moves in it; the cursor is
        // followed without that.
        let moving = icons
            .iter()
            .any(|(_, t, gone)| *t < GLOWS_FOR || *gone > 0.0);
        if moving {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// The skills on the character's life bar, each in a place of its own, so
    /// that the player learns where to look.
    fn show_on_bar(&mut self, ctx: &egui::Context, wanted: bool, config: &Config) {
        let (bar, ready) = {
            let k = self.tell.known.lock().unwrap();
            (k.bar, k.ready)
        };
        if let Some(bar) = bar {
            self.bar_seen = Some((bar, Instant::now()));
        }
        let last = self.bar_seen.filter(|(_, at)| at.elapsed() < KEPT_OPEN);
        let skills: Vec<(Drawn, Option<Instant>)> = places(config)
            .filter_map(|i| Some((self.drawn(ctx, i)?, ready[i])))
            .collect();
        let Some((last, _)) = last.filter(|_| wanted && !skills.is_empty()) else {
            // Not drawn this frame, so egui closes its window.
            self.bar_window = None;
            self.tell.known.lock().unwrap().riding = None;
            return;
        };
        let row = life_bar::row(skills.len(), last.width);
        let glow = (GLOW * last.width as f32).ceil() as i32;
        // As big as it ever gets, so that its size stays with other skills.
        let most = life_bar::row(SLOTS, last.width);
        let wide = SLOTS as i32 * (most.side + most.gap) + 2 * glow;
        let high = life_bar::row(1, last.width).side + 2 * glow;
        let by = ((last.width - wide) / 2, row.top - glow);
        let scale = self.bar_scale.unwrap_or(ctx.pixels_per_point());
        // On its place from the start, or it would show in a corner of the
        // screen first. As good as that can be told: another monitor's scale
        // is only known once it is there, so nothing is drawn in it until it
        // was put right by the pixel.
        let placed = self.bar_window.is_some();
        if !placed {
            let at = (last.x + by.0, last.y + by.1);
            self.bar_opened = pos2(at.0 as f32, at.1 as f32) / scale;
            win::next_opens_at(at, (wide, high));
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(BAR_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false)
            .with_resizable(false)
            // It is over the middle of the fight.
            .with_mouse_passthrough(true)
            .with_inner_size([wide as f32 / scale, high as f32 / scale])
            .with_position(self.bar_opened);
        let mut glows = false;
        let scale = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(BAR_TITLE),
            builder,
            |ui, _class| {
                let scale = ui.ctx().pixels_per_point();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        // Clear while the bar isn't to be seen.
                        for (n, (drawn, since)) in skills.iter().enumerate() {
                            let Some(since) = since.filter(|_| placed && bar.is_some()) else {
                                continue;
                            };
                            let t = since.elapsed().as_secs_f32();
                            glows |= t < GLOWS_FOR;
                            let rect = icon_rect(n, row, by.0, glow, scale);
                            let rect = rect.translate(ui.max_rect().min.to_vec2());
                            paint_ready(ui, rect, &drawn.icon(ui.ctx()), t);
                        }
                    });
                scale
            },
        );
        win::opened();
        self.bar_scale = Some(scale);
        if self.bar_window.is_none() {
            self.bar_window = win::find(BAR_TITLE);
        }
        if let Some(window) = self.bar_window {
            win::set_styles(window, true);
            // Where it is by now, which may be past what was drawn for.
            let at = self.tell.known.lock().unwrap().bar.unwrap_or(last);
            win::move_to(window, (at.x + by.0, at.y + by.1));
            self.tell.known.lock().unwrap().riding = Some((window, by));
        }
        if glows || !placed {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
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

/// The slots that go on the life bar, in order: the skill bar's lower row and
/// then its top one, less those turned off.
fn places(config: &Config) -> impl Iterator<Item = usize> {
    let off = |i: &usize| config.skill_flash_skip.iter().any(|s| s == NAMES[*i]);
    (TOP..SLOTS).chain(0..TOP).filter(move |i| !off(i))
}

/// Where the `n`-th icon of a row is in its window, in points. The window
/// begins `from` pixels from the bar's left, and has `glow` round the row.
fn icon_rect(n: usize, row: Row, from: i32, glow: i32, scale: f32) -> Rect {
    let left = row.left - from + n as i32 * (row.side + row.gap);
    let side = row.side as f32;
    Rect::from_min_size(
        pos2(left as f32, glow as f32) / scale,
        vec2(side, side) / scale,
    )
}

/// A skill on the life bar, `t` seconds after it was ready: a glow at first,
/// then only the icon in a thin dark frame, as the bar has.
fn paint_ready(ui: &Ui, rect: Rect, icon: &egui::TextureHandle, t: f32) {
    let (_, glow, _) = stage(t, 0.0);
    let line = rect.width() / 24.0;
    for ring in 1..=4 {
        let ring = ring as f32;
        ui.painter().rect_stroke(
            rect.expand(ring * line),
            2.0 + ring * line,
            egui::Stroke::new(line * 1.2, GOLD.gamma_multiply(glow * 0.7 / ring)),
            egui::StrokeKind::Outside,
        );
    }
    paint_icon(ui, rect, icon, Color32::WHITE);
    let edge = if glow > 0.0 {
        GOLD
    } else {
        Color32::from_rgb(26, 21, 18)
    };
    ui.painter().rect_stroke(
        rect,
        line,
        egui::Stroke::new(line * 1.2, edge),
        egui::StrokeKind::Inside,
    );
}

/// How big a popup is beside its size at rest, how bright its glow is and how
/// much of it shows, `t` seconds in and with that much of it `gone`.
fn stage(t: f32, gone: f32) -> (f32, f32, f32) {
    let jump = 1.0 - (t / POPS_FOR).clamp(0.0, 1.0);
    let glow = 1.0 - (t / GLOWS_FOR).clamp(0.0, 1.0);
    (1.0 + 0.2 * jump, glow, 1.0 - gone)
}

/// One popup; without an icon, only its frame.
fn paint(ui: &Ui, middle: egui::Pos2, icon: Option<&egui::TextureHandle>, t: f32, gone: f32) {
    let (size, glow, shows) = stage(t, gone);
    let rect = Rect::from_center_size(middle, vec2(SIDE, SIDE) * size);
    // The glow, brightest at the start: rings that thin out.
    for ring in 1..=4 {
        let faint = glow * shows * 0.35 / ring as f32 * size;
        ui.painter().rect_stroke(
            rect.expand(ring as f32 * 1.2),
            4.0 + ring as f32,
            egui::Stroke::new(1.5, GOLD.gamma_multiply(faint.min(1.0))),
            egui::StrokeKind::Outside,
        );
    }
    match icon {
        Some(icon) => paint_icon(ui, rect, icon, Color32::WHITE.gamma_multiply(shows)),
        None => {
            _ = ui
                .painter()
                .rect_filled(rect, 3.0, Color32::from_rgb(12, 12, 14))
        }
    }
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
        "Show which skills are ready to use (new)",
    )
    .on_hover_text(
        "Still being tested. The app looks at the skill bar at the bottom right of the \
         screen, and shows the icons of the skills you can use where you look in a fight \
         anyway. A skill with several uses shows once all of them are back. Works with the \
         mouse and keyboard skill bar, not a controller's.",
    );
    if !c.skill_flash {
        return;
    }
    ui.horizontal(|ui| {
        ui.radio_value(
            &mut c.skill_flash_life_bar,
            true,
            "On your character's life bar",
        )
        .on_hover_text("A small icon for each skill, there for as long as the skill is ready.");
        ui.radio_value(&mut c.skill_flash_life_bar, false, "At the cursor")
            .on_hover_text("A skill pops up when its cooldown ends, and fades.");
    });
    if c.skill_flash_life_bar {
        ui.label(
            "The icons sit on the small life and mana bar over your character. They need that \
             bar turned on in the game's options, and hide while it is covered. Turn off the \
             skills that have no cooldown below, as they are always ready.",
        );
    } else {
        cursor_section(ui, c, flash);
    }
    ui.add_space(4.0);
    let icons: [_; SLOTS] =
        std::array::from_fn(|i| flash.drawn(ui.ctx(), i).map(|d| d.icon(ui.ctx())));
    ui.label(if icons.iter().any(Option::is_some) {
        "Click a skill to turn it on or off. They are placed as on your skill bar."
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
        let now = if on { "shows" } else { "doesn't show" };
        response.on_hover_text(format!("{}: {now}. Click to change it.", place(i)));
    }
}

/// How long a popup at the cursor stays, and where it is.
fn cursor_section(ui: &mut Ui, c: &mut Config, flash: &SkillFlash) {
    ui.horizontal(|ui| {
        ui.label("It fades after");
        ui.add(egui::Slider::new(&mut c.skill_flash_seconds, SKILL_FLASH_SECONDS).text("seconds"));
        ui.label("or as soon as you use the skill.");
    });
    ui.label("Where it shows, from the tip of your cursor (move a slider to see it there):");
    let far = -SKILL_FLASH_FAR..=SKILL_FLASH_FAR;
    let across = egui::Slider::new(&mut c.skill_flash_x, far.clone()).text("to the right");
    let across = ui.add(across).on_hover_text("Below 0, it is to the left.");
    let down = egui::Slider::new(&mut c.skill_flash_y, far).text("down");
    let down = ui
        .add(down)
        .on_hover_text("Below 0, it is above the cursor.");
    let usual = (SKILL_FLASH_AT, SKILL_FLASH_AT);
    let moved = (c.skill_flash_x, c.skill_flash_y) != usual;
    let reset = ui.add_enabled(moved, egui::Button::new("Back to the usual place"));
    if reset.clicked() {
        (c.skill_flash_x, c.skill_flash_y) = usual;
    }
    if reset.clicked() || [&across, &down].iter().any(|r| r.dragged() || r.changed()) {
        let at = (c.skill_flash_x, c.skill_flash_y);
        *flash.example.lock().unwrap() = Some((at, Instant::now()));
        ui.ctx().request_repaint_after(EXAMPLE_FOR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_jumps_out_stays_and_fades_when_it_goes() {
        assert_eq!(stage(0.0, 0.0), (1.2, 1.0, 1.0));
        assert_eq!(stage(1.0, 0.0), (1.0, 0.0, 1.0));
        assert_eq!(stage(5.0, 0.25), (1.0, 0.0, 0.75));
        assert_eq!(stage(5.0, 1.0), (1.0, 0.0, 0.0));
        // Even at its biggest it stays in its own room, glow and all.
        const { assert!(SIDE * 1.2 / 2.0 + 4.0 * 1.2 + 1.5 <= CELL / 2.0) };
    }

    #[test]
    fn popups_are_where_they_were_put_on_every_side_of_the_cursor() {
        let room = win::Area {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        };
        for scale in [1.0, 1.5] {
            for at in [(49, 49), (-120, 60), (200, -80), (-49, -49)] {
                for popups in 1..=SLOTS {
                    let window = Window(0);
                    let follow = Follow {
                        window,
                        popups,
                        at,
                        scale,
                    };
                    // Where popup `i`'s middle comes to be on the screen.
                    let middle = |i, cursor| {
                        let corner = follow.beside(cursor, Some(room));
                        let cell = cell(i, at);
                        (
                            corner.0 as f32 + cell.x * scale,
                            corner.1 as f32 + cell.y * scale,
                        )
                    };
                    let (x, y) = middle(0, (1900, 1000));
                    let wanted = (1900.0 + at.0 as f32 * scale, 1000.0 + at.1 as f32 * scale);
                    assert!(
                        (x - wanted.0).abs() <= 1.0 && (y - wanted.1).abs() <= 1.0,
                        "{at:?}, {popups} at {scale}: {x} {y}"
                    );
                    // And all of them on the screen, in every corner of it.
                    for cursor in [(0, 0), (3839, 0), (0, 2159), (3839, 2159)] {
                        for i in 0..popups {
                            let (x, y) = middle(i, cursor);
                            let half = CELL * scale / 2.0 - 1.0;
                            assert!(x >= half && x <= 3840.0 - half, "{at:?} {cursor:?}: {x}");
                            assert!(y >= half && y <= 2160.0 - half, "{at:?} {cursor:?}: {y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_popup_goes_when_its_skill_is_used_or_its_time_is_up() {
        let ctx = egui::Context::default();
        let mut flash = SkillFlash::new(&ctx);
        let mut config = Config {
            skill_flash: true,
            ..Config::default()
        };
        let skill = Skill {
            art: None,
            picture: Picture {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            },
        };
        let ready = |f: &SkillFlash, i| f.tell.tell(i, skill.clone(), Some(Instant::now()));
        let going = |f: &SkillFlash| -> Vec<(usize, bool)> {
            f.up.iter().map(|u| (u.slot, u.going.is_some())).collect()
        };
        ready(&flash, 1);
        ready(&flash, 4);
        flash.update(&ctx, &config);
        flash.up[0].since -= Duration::from_secs(3);
        flash.update(&ctx, &config);
        assert_eq!(going(&flash), [(1, false), (4, false)]);
        flash.tell.used(4);
        flash.update(&ctx, &config);
        assert_eq!(going(&flash), [(1, false), (4, true)]);
        // Ready again before it was gone.
        ready(&flash, 4);
        flash.update(&ctx, &config);
        assert_eq!(going(&flash), [(1, false), (4, false)]);
        // Four seconds, until the player says otherwise.
        flash.up[0].since -= Duration::from_secs(1);
        flash.update(&ctx, &config);
        assert_eq!(going(&flash), [(1, true), (4, false)]);
        assert_eq!(flash.up[0].going.unwrap().1, FADES_FOR);
        // Used while it fades: gone at once.
        flash.tell.used(1);
        flash.update(&ctx, &config);
        assert_eq!(flash.up[0].going.unwrap().1, USED_FADES_FOR);
        config.skill_flash_skip = vec![NAMES[4].into()];
        flash.update(&ctx, &config);
        assert_eq!(going(&flash), [(1, true)]);
        config.skill_flash = false;
        flash.update(&ctx, &config);
        assert!(flash.up.is_empty());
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

    #[test]
    fn the_icons_on_the_life_bar_keep_their_places() {
        let config = Config {
            skill_flash_skip: vec![NAMES[0].into(), NAMES[TOP + 2].into()],
            ..Config::default()
        };
        let places: Vec<_> = places(&config).map(|i| NAMES[i]).collect();
        assert_eq!(
            places,
            ["lower 1", "lower 2", "lower 4", "lower 5", "top 2", "top 3"]
        );
        // Whatever the scale, a row stays inside of its window, glow and all.
        for (skills, scale) in [(1, 1.0), (5, 1.5), (SLOTS, 1.25)] {
            let row = life_bar::row(skills, 172);
            let most = life_bar::row(SLOTS, 172);
            let glow = (GLOW * 172.0).ceil() as i32;
            let wide = SLOTS as i32 * (most.side + most.gap) + 2 * glow;
            let from = (172 - wide) / 2;
            let first = icon_rect(0, row, from, glow, scale);
            let last = icon_rect(skills - 1, row, from, glow, scale);
            assert!(first.left() * scale >= glow as f32 - 1.0, "{first:?}");
            assert!(
                last.right() * scale <= (wide - glow) as f32 + 1.0,
                "{last:?}"
            );
            // And over the bar's middle.
            let middle = (first.left() + last.right()) / 2.0 * scale + from as f32;
            assert!((middle - 86.0).abs() <= 1.0, "{middle}");
        }
    }

    #[test]
    fn a_skill_is_on_the_bar_while_it_is_ready_and_glows_only_as_news() {
        let ctx = egui::Context::default();
        let flash = SkillFlash::new(&ctx);
        let since = |ready: bool, seen: Seen| {
            let at = Instant::now();
            flash.tell.ready(at, [ready; SLOTS], &[seen; SLOTS]);
            let since = flash.tell.known.lock().unwrap().ready[3];
            since.map(|s| at - s)
        };
        let long = Duration::from_secs_f32(GLOWS_FOR);
        assert_eq!(since(false, Seen::Nothing), None);
        assert!(since(true, Seen::Ready).unwrap() > long);
        assert!(since(true, Seen::Ready).unwrap() > long);
        assert_eq!(since(false, Seen::Cooling), None);
        assert_eq!(since(true, Seen::JustReady), Some(Duration::ZERO));
        assert!(since(true, Seen::Waiting).unwrap() < long);
    }
}
