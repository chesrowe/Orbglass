//! A skill's cooldown, followed on the skill bar as the screen shows it, so
//! that the overlay can flash the skill at the cursor when it is ready again
//! (Ches, 2026-12-28: "so you don't have to look away from the action").
//!
//! Nothing but the picture says when that is: the game's log has no word of
//! skills, and its memory is never read. What the picture shows, measured on
//! paused videos of the game's 1.0 (2026-12-28):
//!
//! - A skill on cooldown goes dark, then turns bright again *clockwise* from
//!   12 o'clock, as a clock's hand would uncover it.
//! - A skill with several uses (a trap) has one such layer for each use it
//!   lacks, one over the other, each leaving about 0.76 of the light. So it
//!   is as bright as ever only once every use is back, and the last layer
//!   still uncovers it clockwise.
//! - A skill dark all over is one that can't be used now, for whatever
//!   reason. That alone says nothing of a cooldown: too little mana could
//!   look like it, and would flash all the time.
//!
//! So a skill is told of when its icon is bright all over *after* the hand
//! was seen going round it ([`Watch::see`]). How bright "bright" is has to
//! be learnt for each icon, since they are pictures of every colour: an icon
//! that stays as it is for a second is kept as that skill's look, until a
//! brighter one of the same picture is seen.
//!
//! In stealth the game swaps some skills' icons for others and holds every
//! cooldown still for as long as it lasts, so an icon that stays as it is
//! can be one half covered. Which skill an icon is, and whether it is about
//! as light as it should be, is therefore looked up in the game's own files
//! where they are at hand ([`Files`]). (Measured in the game, 2026-12-28.)
//!
//! The number on an icon isn't gone by: it isn't always uses (a skill can
//! show 0 and be ready).
//!
//! The pictures are taken by the app (`gui/skill_flash.rs` there); here is
//! only what they mean.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use crate::boss_watch::Spot;

/// The skills on the bar as mouse and keyboard show it: three on top (the
/// mouse's), five under them. A controller's bar is another one, with its
/// skills elsewhere, and isn't followed.
pub const SLOTS: usize = 8;
/// How many of them are in the top row.
pub const TOP: usize = 3;
/// How many are in the lower row. The top row's are over its last ones.
pub const LOWER: usize = SLOTS - TOP;

/// Each slot's name in the config (`skill_flash_skip`): by its place, as the
/// key on it is the player's to change.
pub const NAMES: [&str; SLOTS] = [
    "top 1", "top 2", "top 3", "lower 1", "lower 2", "lower 3", "lower 4", "lower 5",
];

// Where the icons are, as parts of the screen's *height*: the game sizes its
// interface by that, and keeps this bar at the right side (`boss_watch` has
// the same finding for the rest of it).
//
// Measured in the game itself, on Ches's 3840x2160 screen (2026-12-28), to
// the pixel. The first numbers came from videos and were some 24 pixels too
// far right and 17 too low there: each spot had a strip of the icon's frame
// in it, which no cooldown darkens, so no hand was ever seen going round.

/// An icon's side, its frame left out.
const SIDE: f64 = 0.0400;
/// From one icon to the next.
const STEP: f64 = 0.0475;
/// The lower row's first icon, from the screen's right side.
const FROM_RIGHT: f64 = 0.4509;
/// The top of each row.
const ROWS: [f64; 2] = [0.8838, 0.9440];

/// Where slot `i` is in the lower row's columns, and its row.
fn place(i: usize) -> (usize, usize) {
    if i < TOP {
        (i + LOWER - TOP, 0)
    } else {
        (i - TOP, 1)
    }
}

/// The part of a screen of this size that has every icon in it: one picture
/// for them all, as each costs the game a moment.
pub fn bar_spot(width: i32, height: i32) -> Spot {
    let h = f64::from(height);
    let left = (f64::from(width) - FROM_RIGHT * h).floor() as i32;
    let top = (ROWS[0] * h).floor() as i32;
    let across = STEP * (LOWER - 1) as f64 + SIDE;
    Spot {
        x: left,
        y: top,
        width: (across * h).ceil() as i32 + 1,
        height: ((ROWS[1] + SIDE) * h).ceil() as i32 - top,
    }
}

/// Where slot `i`'s icon is in a picture of [`bar_spot`].
pub fn icon_spot(i: usize, height: i32) -> Spot {
    let h = f64::from(height);
    let (column, row) = place(i);
    let side = (SIDE * h).round() as i32;
    Spot {
        x: (STEP * h * column as f64).round() as i32,
        y: ((ROWS[row] - ROWS[0]) * h).round() as i32,
        width: side,
        height: side,
    }
}

/// The part of an icon worth showing on its own: a square without the plate
/// of its key, which covers the bottom's middle. `icon` as from [`icon_spot`].
pub fn art_spot(icon: Spot) -> Spot {
    let side = (f64::from(icon.width) * 0.84).round() as i32;
    Spot {
        x: icon.x + (icon.width - side) / 2,
        y: icon.y,
        width: side,
        height: side,
    }
}

/// An icon is looked at as this many squares each way: enough to know a
/// picture by, few enough to be done with in no time.
const GRID: usize = 24;
/// The clock's face, in this many parts.
const PARTS: usize = 8;

/// The part of the clock's face a square is in, 0 beginning at 12 o'clock;
/// none for the squares that aren't the skill's picture: the number of uses
/// (top left), the key's plate (bottom middle), and the frame's shadow.
fn part(x: usize, y: usize) -> Option<usize> {
    let edge = |v: usize| v == 0 || v == GRID - 1;
    let number = x < 9 && y < 10;
    let key = y >= 17 && (7..17).contains(&x);
    if edge(x) || edge(y) || number || key {
        return None;
    }
    Some((turn(x, y) * PARTS as f64) as usize % PARTS)
}

/// How far round the clock a square is, 0 to 1.
fn turn(x: usize, y: usize) -> f64 {
    let middle = (GRID as f64 - 1.0) / 2.0;
    let (dx, dy) = (x as f64 - middle, y as f64 - middle);
    (dx.atan2(-dy) / std::f64::consts::TAU).rem_euclid(1.0)
}

/// Each square's [`part`], and whether it is in the last bit ([`LAST`]),
/// worked out once: every look asks for them thousands of times.
static FACE: LazyLock<Vec<(Option<usize>, bool)>> = LazyLock::new(|| {
    let square = |i| {
        let (x, y) = (i % GRID, i / GRID);
        let part = part(x, y);
        (part, part.is_some() && turn(x, y) >= LAST)
    };
    (0..GRID * GRID).map(square).collect()
});

/// From here round to 12 o'clock is what the hand uncovers last. It is
/// looked at on its own ([`Icon::beside`]): the last eighth as a whole is
/// bright enough on average while the hand still has some way to go, and on
/// a long cooldown that would be a second too soon.
const LAST: f64 = 15.0 / 16.0;

/// A skill's picture, by how light each of its squares is: what it is known
/// by, on the bar and in the game's own files ([`Files`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// How light each part of the clock's face is on average.
    parts: [f32; PARTS],
    /// How each square stands out within its part, all of them together of
    /// length 1. So the hand going round, which darkens whole parts, changes
    /// little, and two pictures compare in one sum ([`Face::alike`]).
    shape: Box<[f32; GRID * GRID]>,
}

/// One icon as it was seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    face: Face,
    /// The same in red, green and blue: what a cooldown is told by.
    colours: [[f32; 3]; GRID * GRID],
    /// Whether a colour of a square is as bright as a picture can have it.
    ///
    /// With HDR on, the game draws brighter than an ordinary picture of the
    /// screen can say, and Windows cuts all of that off at 255: 10 to 41% of
    /// a ready icon's pixels on Ches's screen (2026-12-28). A layer that
    /// takes a quarter of the light leaves such a spot at 255 still, so a
    /// trap lacking a use would look ready. The other colours of the same
    /// square mostly still tell (a yellow has little blue), so only the one
    /// that is cut off is left out ([`Icon::beside`]).
    full: [[bool; 3]; GRID * GRID],
}

/// A colour this bright may have been cut off.
const FULL: u8 = 250;

/// The fewest colours of squares a part of the face is judged by. With
/// fewer left (a skill that is white there), the cut off ones count too.
const ENOUGH: usize = 6;

/// Under this an icon's picture has next to nothing on it: an empty slot,
/// or a black screen.
const LEAST_LIGHT: f32 = 6.0;

/// How alike two pictures must be to be the same skill's, from -1 to 1. The
/// same icon half uncovered stays over 0.9, two different ones are near 0.
const ALIKE: f32 = 0.7;

impl Icon {
    /// The icon at `spot` in a picture `width` pixels wide (RGBA). None if
    /// it isn't wholly in it.
    pub fn of(spot: Spot, width: usize, rgba: &[u8]) -> Option<Icon> {
        let at = |v: i32| usize::try_from(v).ok();
        let (left, top) = (at(spot.x)?, at(spot.y)?);
        let (w, h) = (at(spot.width)?, at(spot.height)?);
        if w < GRID / 2 || left + w > width || (top + h) * width * 4 > rgba.len() {
            return None;
        }
        let mut icon = Icon {
            face: Face::of(&[0.0; GRID * GRID]),
            colours: [[0.0; 3]; GRID * GRID],
            full: [[false; 3]; GRID * GRID],
        };
        let mut light = [0.0; GRID * GRID];
        for i in 0..GRID * GRID {
            // Every pixel the square covers, and at least one: on a small
            // screen an icon has hardly more pixels than squares.
            let span = |n: usize, size: usize| {
                let from = n * size / GRID;
                from..((n + 1) * size / GRID).max(from + 1)
            };
            let (mut sums, mut full, mut pixels) = ([0.0; 3], [0.0; 3], 0.0);
            for y in span(i / GRID, h) {
                for x in span(i % GRID, w) {
                    let p = ((top + y) * width + left + x) * 4;
                    for c in 0..3 {
                        sums[c] += f32::from(rgba[p + c]);
                        full[c] += f32::from(rgba[p + c] >= FULL);
                    }
                    pixels += 1.0;
                }
            }
            let [r, g, b] = sums.map(|sum| sum / pixels);
            icon.colours[i] = [r, g, b];
            light[i] = lightness([r, g, b]);
            // One pixel in ten moves the square's average too little to
            // matter.
            icon.full[i] = full.map(|n| n > 0.1 * pixels);
        }
        icon.face = Face::of(&light);
        Some(icon)
    }

    /// How light it is beside `look`, the same skill's icon when ready: each
    /// part of the clock's face, and the very last bit before 12 o'clock.
    fn beside(&self, look: &Icon) -> Light {
        // Now and when ready, of the squares `of` picks: those not cut off
        // when ready ([`Icon::full`]), and all of them.
        let compare = |of: &dyn Fn(usize) -> bool| {
            let (mut told, mut all) = ((0.0, 0.0, 0), (0.0, 0.0, 0));
            for i in (0..GRID * GRID).filter(|i| of(*i)) {
                for c in 0..3 {
                    let (now, ready) = (self.colours[i][c], look.colours[i][c]);
                    let add = |sums: &mut (f32, f32, usize)| {
                        *sums = (sums.0 + now, sums.1 + ready, sums.2 + 1);
                    };
                    add(&mut all);
                    if !look.full[i][c] {
                        add(&mut told);
                    }
                }
            }
            let (now, ready, n) = if told.2 >= ENOUGH { told } else { all };
            // Where the picture itself is black, nothing can be told.
            if n == 0 || ready / (n as f32) < LEAST_LIGHT {
                1.0
            } else {
                now / ready
            }
        };
        let face = &*FACE;
        Light {
            parts: std::array::from_fn(|p| compare(&|i| face[i].0 == Some(p))),
            last: compare(&|i| face[i].1),
        }
    }
}

/// How much more alike a picture of the game's files must be to the one on the
/// bar than the next best to be its skill's. The right ones were at 0.89 to
/// 0.95 on Ches's screen, HDR and all (2026-12-28).
const CLEARLY: f32 = 0.05;
/// Two of the game's files this alike are the same picture.
const SAME_PICTURE: f32 = 0.95;

impl Face {
    fn of(light: &[f32; GRID * GRID]) -> Face {
        let squares = || light.iter().zip(&*FACE).map(|(v, (part, _))| (*v, *part));
        let mut sums = [(0.0, 0.0); PARTS];
        for (v, part) in squares() {
            if let Some(part) = part {
                sums[part].0 += v;
                sums[part].1 += 1.0;
            }
        }
        let parts = sums.map(|(sum, n)| sum / n);
        let mut shape = Box::new([0.0; GRID * GRID]);
        for (out, (v, part)) in shape.iter_mut().zip(squares()) {
            *out = part.map_or(0.0, |part| v / parts[part].max(1.0) - 1.0);
        }
        let length = shape.iter().map(|v| v * v).sum::<f32>().sqrt();
        // A picture of one flat colour is like no other.
        shape
            .iter_mut()
            .for_each(|v| *v /= length.max(f32::EPSILON));
        Face { parts, shape }
    }

    /// A whole picture as [`Face::from_light`] takes it, to be kept: reading
    /// every one out of the game's files takes a while.
    pub fn light_of(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
        let (width, height) = (width as usize, height as usize);
        if width < GRID || height < GRID || rgba.len() < width * height * 4 {
            return None;
        }
        let square = |i: usize| {
            let ys = (i / GRID) * height / GRID..(i / GRID + 1) * height / GRID;
            let xs = (i % GRID) * width / GRID..(i % GRID + 1) * width / GRID;
            let n = (ys.len() * xs.len()) as f32;
            let sum: f32 = ys
                .flat_map(|y| xs.clone().map(move |x| (y * width + x) * 4))
                .map(|p| lightness([rgba[p], rgba[p + 1], rgba[p + 2]].map(f32::from)))
                .sum();
            (sum / n) as u8
        };
        Some((0..GRID * GRID).map(square).collect())
    }

    pub fn from_light(light: &[u8]) -> Option<Face> {
        let light: &[u8; GRID * GRID] = light.try_into().ok()?;
        Some(Face::of(&light.map(f32::from)))
    }

    fn is_empty(&self) -> bool {
        self.parts.iter().all(|v| *v < LEAST_LIGHT)
    }

    /// Whether both are the same picture, however light or dark each part of
    /// the clock's face is.
    fn like(&self, other: &Face) -> bool {
        self.alike(other) > ALIKE
    }

    /// From -1 to 1, as [`ALIKE`] says.
    fn alike(&self, other: &Face) -> f32 {
        self.shape
            .iter()
            .zip(&*other.shape)
            .map(|(a, b)| a * b)
            .sum()
    }

    /// Whether this can't be the skill of the game's file `file` ready to be
    /// used: much darker as a whole, or in one part than in another. Only
    /// roughly, as a screen shows the file's picture lighter with HDR on, and
    /// darker or lighter by the game's own setting.
    fn covered(&self, file: &Face) -> bool {
        let beside = || {
            let both = self.parts.iter().zip(&file.parts);
            both.filter(|(_, f)| **f >= LEAST_LIGHT).map(|(v, f)| v / f)
        };
        let whole = self.parts.iter().sum::<f32>() / file.parts.iter().sum::<f32>().max(1.0);
        let (least, most) = (
            beside().fold(f32::MAX, f32::min),
            beside().fold(0.0, f32::max),
        );
        whole < 0.6 || least < 0.6 * most
    }
}

fn lightness([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

/// The skills' icons in the game's own files.
#[derive(Debug, Default)]
pub struct Files {
    all: Vec<(String, Face)>,
    /// For each, the same skill's icon when not in stealth: itself for most.
    plain: Vec<usize>,
    /// For each, its other icon, if it has one.
    other: Vec<Option<usize>>,
}

/// What the game adds to the name of the icon a skill has in stealth:
/// `ShadowVirulentStrike.dds`, `ShadowVirulentStrikeStealth.dds`.
const STEALTH: &str = "stealth.dds";

impl Files {
    /// Each icon's path in the game's files, and the picture.
    pub fn new(all: Vec<(String, Face)>) -> Files {
        let lower: Vec<String> = all.iter().map(|(art, _)| art.to_lowercase()).collect();
        let at: HashMap<&str, usize> = lower.iter().map(String::as_str).zip(0..).collect();
        let mut files = Files {
            plain: (0..all.len()).collect(),
            other: vec![None; all.len()],
            all,
        };
        for (i, art) in lower.iter().enumerate() {
            let plain = art.strip_suffix(STEALTH).map(|a| format!("{a}.dds"));
            if let Some(plain) = plain.and_then(|p| at.get(p.as_str())) {
                files.plain[i] = *plain;
                files.other[i] = Some(*plain);
                files.other[*plain] = Some(i);
            }
        }
        files
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The one of `these` that is most like `face`, if one is like it at all.
    fn best(&self, face: &Face, these: impl Iterator<Item = usize>) -> Option<(f32, usize)> {
        these
            .map(|i| (face.alike(&self.all[i].1), i))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(score, _)| *score >= ALIKE)
    }

    /// The one that is this picture, if one clearly is.
    fn find(&self, face: &Face) -> Option<usize> {
        let (score, found) = self.best(face, 0..self.all.len())?;
        // The game has some pictures twice, under two names. Either will do:
        // only another picture as near makes this a guess. The skill's own
        // other icon doesn't: the two are told apart at every look.
        let rival = |i: &usize| {
            Some(*i) != self.other[found] && self.all[*i].1.alike(&self.all[found].1) < SAME_PICTURE
        };
        let next = self.best(face, (0..self.all.len()).filter(rival));
        next.is_none_or(|(next, _)| score - next >= CLEARLY)
            .then_some(found)
    }
}

/// See [`Icon::beside`].
#[derive(Debug)]
struct Light {
    parts: [f32; PARTS],
    last: f32,
}

/// A part of the face at least this light is uncovered. Those measured were
/// 0.93 and up when uncovered, 0.79 and less under a single layer.
const UNCOVERED: f32 = 0.88;

/// The last bit before 12 o'clock is at most this light while the hand is
/// on its way: one layer leaves 0.76 to 0.79.
const COVERED: f32 = 0.82;
/// Darker than this all over, a hand can't be told from specks.
const DIMMEST: f32 = 0.35;

/// Two looks this near each other are of a picture that stays as it is.
const SAME: f32 = 0.04;

impl Light {
    fn ready(&self) -> bool {
        self.parts.iter().all(|v| *v >= UNCOVERED) && self.last >= UNCOVERED
    }

    /// The hand is going round: uncovered from 12 o'clock up to somewhere,
    /// and covered from there on. Anything else that darkens an icon does so
    /// all over, and can do so at the same time (a skill that can't be used
    /// for the moment was at 0.56 with its cooldown running). So "covered" is
    /// beside the part the hand uncovers first, not beside the skill's look.
    fn sweeping(&self) -> bool {
        let first = self.parts[0];
        let open = |v: &f32| *v >= UNCOVERED * first;
        let uncovered = self.parts.iter().take_while(|v| open(v)).count();
        first > DIMMEST
            && self.last < COVERED * first
            && self.parts[uncovered..].iter().all(|v| !open(v))
    }

    /// Darker all over than a skill that merely can't be used for the moment
    /// (0.56): 0.27 and 0.11 were seen as a cooldown began, with the hand not
    /// yet on its way.
    fn dark(&self) -> bool {
        self.parts.iter().sum::<f32>() / (PARTS as f32) < 0.45
    }

    fn steady(&self) -> bool {
        let near = |v: &f32| (v - 1.0).abs() <= SAME;
        self.parts.iter().all(near) && near(&self.last)
    }

    /// Nowhere darker, and clearly lighter somewhere.
    fn brighter(&self) -> bool {
        let all = self.parts.iter().chain([&self.last]);
        all.clone().all(|v| *v >= 1.0 - SAME) && all.clone().any(|v| *v > 1.0 + 2.0 * SAME)
    }
}

/// How long an icon has to stay as it is to be taken for a skill's look: a
/// press lights an icon's frame up for a moment, and a window opened over
/// the bar fades in.
const SETTLED: Duration = Duration::from_secs(1);

/// A skill not seen for this long (a window over the bar, a loading screen,
/// another skill in its slot) is begun with anew: flashing it when it comes
/// back would tell of a moment long past.
const FORGOTTEN: Duration = Duration::from_secs(2);

/// How often the hand must have been seen before the icon's being bright
/// means the end of a cooldown. Once could be a spell's light on the glass.
const SWEEPS: u32 = 2;

/// How many skills are remembered for one slot: the game changes what a slot
/// shows with the weapons in hand and in some forms.
const LOOKS: usize = 4;

/// How long until a picture that is no skill's is looked for again among all
/// of the game's files: a window over the bar shows such pictures all along.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// Which skill a picture is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skill {
    /// The one of this icon in [`Files`] (its plain one).
    File(usize),
    /// None of the game's files, known only by how it looked: the n-th.
    Unnamed(u32),
}

/// One icon a slot shows, as it is when ready.
#[derive(Debug)]
struct Look {
    icon: Icon,
    skill: Skill,
    /// Which of the game's files it is.
    file: Option<usize>,
    seen: Instant,
}

/// A skill's cooldown. Apart from its looks: in stealth the same cooldown
/// goes on under another icon.
#[derive(Debug)]
struct Cooldown {
    skill: Skill,
    seen: Instant,
    /// How often the hand was seen since the skill was last ready.
    sweeps: u32,
}

#[derive(Debug, Default)]
struct Slot {
    looks: Vec<Look>,
    cooldowns: Vec<Cooldown>,
    /// The icon as it has been, unchanged, since then.
    still: Option<(Icon, Instant)>,
    /// The game's files seen here so far, and their other icons.
    files: Vec<usize>,
    /// When all of them may be searched again.
    search_from: Option<Instant>,
    unnamed: u32,
    /// The skill last seen, by its file.
    shows: Option<usize>,
}

/// What a slot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Nothing, or nothing known yet.
    Nothing,
    /// A skill that can't be used, for whatever reason.
    Waiting,
    /// A skill on cooldown for sure: the hand is going round, or it is as
    /// dark as only a cooldown makes it.
    Cooling,
    /// A skill that can be used.
    Ready,
    /// A skill whose cooldown ended with this look: the one to flash.
    JustReady,
}

impl Slot {
    /// Which of the game's files this picture is.
    fn file_of(&mut self, at: Instant, face: &Face, files: &Files) -> Option<usize> {
        if let Some((_, file)) = files.best(face, self.files.iter().copied()) {
            return Some(file);
        }
        if self.search_from.is_some_and(|from| at < from) {
            return None;
        }
        let Some(file) = files.find(face) else {
            self.search_from = Some(at + LOOK_AGAIN);
            return None;
        };
        self.files.push(file);
        self.files.extend(files.other[file]);
        Some(file)
    }

    /// The cooldown of `skill`, seen now: forgotten if it wasn't for a while.
    fn cooldown(&mut self, at: Instant, skill: Skill) -> &mut Cooldown {
        let old = |c: &Cooldown| at.saturating_duration_since(c.seen) > FORGOTTEN;
        self.cooldowns.retain(|c| !old(c));
        let i = self
            .cooldowns
            .iter()
            .position(|c| c.skill == skill)
            .unwrap_or_else(|| {
                self.cooldowns.push(Cooldown {
                    skill,
                    seen: at,
                    sweeps: 0,
                });
                self.cooldowns.len() - 1
            });
        self.cooldowns[i].seen = at;
        &mut self.cooldowns[i]
    }

    /// Keeps `icon` as how a skill looks when ready.
    fn learn(&mut self, at: Instant, icon: Icon, file: Option<usize>, files: &Files) {
        if self.looks.len() == LOOKS {
            // The one longest out of sight makes room.
            let oldest = (0..LOOKS).min_by_key(|i| self.looks[*i].seen);
            self.looks.remove(oldest.unwrap_or(0));
        }
        self.unnamed += 1;
        self.looks.push(Look {
            icon,
            skill: file.map_or(Skill::Unnamed(self.unnamed), |f| {
                Skill::File(files.plain[f])
            }),
            file,
            seen: at,
        });
    }

    fn see(&mut self, at: Instant, icon: Option<Icon>, files: &Files) -> Seen {
        let Some(icon) = icon.filter(|i| !i.face.is_empty()) else {
            self.still = None;
            return Seen::Nothing;
        };
        let since = match &self.still {
            // Compared with the first of them, not the last: a slow change
            // is a change too.
            Some((first, since)) if icon.face.like(&first.face) && icon.beside(first).steady() => {
                *since
            }
            _ => {
                self.still = Some((icon.clone(), at));
                at
            }
        };
        let settled = at.saturating_duration_since(since) >= SETTLED;
        let file = self.file_of(at, &icon.face, files);
        self.shows = file.map(|f| files.plain[f]);
        let known = (0..self.looks.len())
            .filter(|i| self.looks[*i].file == file)
            .map(|i| (icon.face.alike(&self.looks[i].icon.face), i))
            // One of the game's files is known already; only the others go by
            // how alike they are.
            .filter(|(alike, _)| file.is_some() || *alike > ALIKE)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, i)) = known else {
            // The skill is there, if not in a look that says how it's doing.
            if let Some(f) = file {
                self.cooldown(at, Skill::File(files.plain[f]));
            }
            // In stealth cooldowns stand still too: not to be learnt so.
            if settled && file.is_none_or(|f| !icon.face.covered(&files.all[f].1)) {
                self.learn(at, icon, file, files);
            }
            return Seen::Nothing;
        };
        let look = &mut self.looks[i];
        look.seen = at;
        let skill = look.skill;
        let light = icon.beside(&look.icon);
        if settled && light.brighter() {
            // It was learnt while covered. From here on it's known better,
            // and what was made of it until now was wrong.
            look.icon = icon;
            self.cooldown(at, skill).sweeps = 0;
            return Seen::Ready;
        }
        let cooldown = self.cooldown(at, skill);
        if light.ready() {
            let ended = std::mem::take(&mut cooldown.sweeps) >= SWEEPS;
            return if ended { Seen::JustReady } else { Seen::Ready };
        }
        if light.sweeping() {
            cooldown.sweeps += 1;
            return Seen::Cooling;
        }
        if light.dark() {
            return Seen::Cooling;
        }
        // Dark all over keeps the sweeps: with several uses gone that's how
        // the rest of the cooldown looks, and without the mana for it the
        // skill is told of once it can be used.
        Seen::Waiting
    }
}

/// What becomes of a slot's popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popup {
    Up,
    Down,
}

/// What a row of looks makes of each skill: whether its popup may be up, from
/// the end of a cooldown until the skill is used (Ches, 2026-12-28; it fades
/// after a few seconds anyway, which is up to whoever draws it), and whether
/// it can be used right now, for the life bar.
#[derive(Debug, Default)]
pub struct Popups {
    up: [Option<Doubts>; SLOTS],
    ready: [Option<Doubts>; SLOTS],
}

/// How many looks in a row said that a skill isn't ready any more.
#[derive(Debug, Default)]
struct Doubts {
    cooling: u32,
    missing: u32,
    dimmed: u32,
}

/// For how many looks in a row a skill has to be dimmed not to be ready: 0.3
/// seconds, as a spell's shadow can fall on one. The game dims a skill for as
/// long as its condition isn't met (Ches's warcry until ten metres are
/// walked, which sat on the life bar as ready, 2026-12-29), and for three
/// looks before a cooldown began in recorded play.
const DIMMED: u32 = 3;

impl Doubts {
    /// Whether the skill was used, or is out of sight, by one more look.
    fn gone(&mut self, seen: Seen) -> bool {
        match seen {
            Seen::Cooling => self.cooling += 1,
            Seen::Nothing => self.missing += 1,
            // Dimmed (out of mana, or in the middle of another skill)
            // isn't used.
            Seen::Waiting => {
                *self = Doubts {
                    dimmed: self.dimmed + 1,
                    ..Doubts::default()
                }
            }
            Seen::Ready | Seen::JustReady => *self = Doubts::default(),
        }
        // Twice, as one look can fall on a spell's shadow. Out of sight
        // for two seconds: other weapons, or a loading screen.
        self.cooling >= 2 || self.missing >= 2 * LOOKS_A_SECOND
    }
}

impl Popups {
    /// A look at the bar at `LOOKS_A_SECOND`; what changes with it.
    pub fn look(&mut self, seen: &[Seen; SLOTS]) -> [Option<Popup>; SLOTS] {
        std::array::from_fn(|i| {
            let ready = &mut self.ready[i];
            if matches!(seen[i], Seen::Ready | Seen::JustReady) {
                *ready = Some(Doubts::default());
            } else if ready
                .as_mut()
                .is_some_and(|r| r.gone(seen[i]) || r.dimmed >= DIMMED)
            {
                *ready = None;
            }
            let up = &mut self.up[i];
            if seen[i] == Seen::JustReady {
                *up = Some(Doubts::default());
                return Some(Popup::Up);
            }
            up.as_mut()?.gone(seen[i]).then(|| {
                *up = None;
                Popup::Down
            })
        })
    }

    /// Which skills are ready, by the looks so far.
    pub fn ready(&self) -> [bool; SLOTS] {
        std::array::from_fn(|i| self.ready[i].is_some())
    }
}

/// How often the bar is to be looked at. A tenth of a second late is hardly
/// noticed; more often would only cost the game more.
pub const LOOKS_A_SECOND: u32 = 10;

/// Follows the whole bar from look to look.
#[derive(Debug, Default)]
pub struct Watch {
    slots: [Slot; SLOTS],
    files: Files,
}

impl Watch {
    /// With the game's own icons. None of them (they couldn't be read) will
    /// do too: each icon that stays as it is for a second is then taken for
    /// a skill's look, which goes wrong now and then.
    pub fn new(files: Files) -> Watch {
        Watch {
            files,
            ..Watch::default()
        }
    }

    /// The path of the icon of the skill slot `i` last showed, in the game's
    /// files: the plain one, in stealth too.
    pub fn art(&self, i: usize) -> Option<&str> {
        let file = self.slots[i].shows?;
        Some(&self.files.all[file].0)
    }

    /// What each slot shows in the picture taken `at`: one of [`bar_spot`]
    /// on a screen `height` pixels high, in rows of `width` RGBA pixels.
    pub fn see(&mut self, at: Instant, height: i32, width: usize, rgba: &[u8]) -> [Seen; SLOTS] {
        let mut seen = [Seen::Nothing; SLOTS];
        for (i, slot) in self.slots.iter_mut().enumerate() {
            seen[i] = slot.see(at, Icon::of(icon_spot(i, height), width, rgba), &self.files);
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i32 = 1440;

    /// A made-up skill's picture: blotches, others for each `skill`.
    fn drawn(skill: u32, x: f64, y: f64) -> f64 {
        let k = f64::from(skill) * 1.7 + 5.0;
        let wave = (x * k + f64::from(skill)).sin() * (y * (k + 2.3)).cos();
        130.0 + 90.0 * wave
    }

    /// The whole bar: in each slot a skill and, by how far round the clock a
    /// pixel is (0 to 1), how much of its light is left.
    fn bar(height: i32, light: impl Fn(usize, f64) -> Option<(u32, f64)>) -> (usize, Vec<u8>) {
        let spot = bar_spot(height * 16 / 9, height);
        let (w, h) = (spot.width as usize, spot.height as usize);
        let mut rgba = [20, 20, 20, 255].repeat(w * h);
        for i in 0..SLOTS {
            let s = icon_spot(i, height);
            for y in 0..s.height {
                for x in 0..s.width {
                    let half = f64::from(s.width) / 2.0;
                    let (dx, dy) = (f64::from(x) + 0.5 - half, f64::from(y) + 0.5 - half);
                    let turn = (dx.atan2(-dy) / std::f64::consts::TAU).rem_euclid(1.0);
                    let v = light(i, turn).map_or(2.0, |(skill, left)| {
                        drawn(skill, f64::from(x) / half, f64::from(y) / half) * left
                    });
                    let p = ((s.y + y) as usize * w + (s.x + x) as usize) * 4;
                    rgba[p..p + 3].fill(v as u8);
                }
            }
        }
        (w, rgba)
    }

    /// A bar looked at ten times a second.
    struct Game {
        watch: Watch,
        at: Instant,
        height: i32,
    }

    impl Game {
        fn new(height: i32) -> Game {
            Game {
                watch: Watch::default(),
                at: Instant::now(),
                height,
            }
        }

        fn look(&mut self, light: impl Fn(usize, f64) -> Option<(u32, f64)>) -> [Seen; SLOTS] {
            self.at += Duration::from_millis(100);
            let (width, rgba) = bar(self.height, light);
            self.watch.see(self.at, self.height, width, &rgba)
        }

        /// `looks` looks at skill 4 of slot 4 alone, `light(turn, t)` left of
        /// it (`t` from 0 to 1 over them): at which of them it was told of.
        fn slot4(&mut self, looks: u32, light: impl Fn(f64, f64) -> f64) -> Vec<u32> {
            (0..looks)
                .filter(|n| {
                    let t = f64::from(*n) / f64::from(looks);
                    let seen = self.look(|i, turn| (i == 4).then(|| (4, light(turn, t))));
                    seen[4] == Seen::JustReady
                })
                .collect()
        }

        fn ready(&mut self, looks: u32) -> Vec<u32> {
            self.slot4(looks, |_, _| 1.0)
        }
    }

    /// A cooldown `t` of the way through, leaving `dark` of the light where
    /// the hand has yet to pass.
    fn hand(turn: f64, t: f64, dark: f64) -> f64 {
        if turn < t { 1.0 } else { dark }
    }

    #[test]
    fn a_skill_is_told_of_once_as_its_cooldown_ends() {
        for height in [1080, 1440, 2160] {
            let mut game = Game::new(height);
            assert!(game.ready(15).is_empty());
            // Eight seconds: told of in its last quarter second, or right after.
            let early = game.slot4(80, |turn, t| hand(turn, t, 0.3));
            assert!(early.iter().all(|n| *n >= 77), "{height}: {early:?}");
            let after = game.ready(20);
            assert_eq!(
                early.len() + after.len(),
                1,
                "{height}: {early:?} {after:?}"
            );
            assert!(after.iter().all(|n| *n == 0), "{height}: {after:?}");
        }
    }

    #[test]
    fn a_trap_is_told_of_when_every_use_is_back() {
        let mut game = Game::new(H);
        game.ready(15);
        // Two uses gone: the second layer begins as the first is half through.
        let told = game.slot4(100, |turn, t| {
            hand(turn, t / 0.6, 0.76) * hand(turn, (t - 0.35) / 0.65, 0.76)
        });
        assert!(told.iter().all(|n| *n >= 97), "{told:?}");
        assert_eq!(told.len() + game.ready(10).len(), 1);
    }

    #[test]
    fn a_skill_dark_all_over_for_a_while_isnt_told_of() {
        let mut game = Game::new(H);
        game.ready(15);
        // Too little mana, as far as anyone can tell from the picture.
        assert!(game.slot4(30, |_, _| 0.4).is_empty());
        assert!(game.ready(10).is_empty());
        // Nor is one lit up for a moment by a press.
        assert!(game.slot4(3, |_, _| 1.15).is_empty());
        assert!(game.ready(10).is_empty());
    }

    #[test]
    fn a_cooldown_that_ends_without_the_mana_is_told_of_when_it_can_be_used() {
        let mut game = Game::new(H);
        game.ready(15);
        // Out of mana halfway through.
        let short = |t: f64| if t > 0.5 { 0.5 } else { 1.0 };
        assert!(
            game.slot4(60, |turn, t| hand(turn, t, 0.3) * short(t))
                .is_empty()
        );
        assert!(game.slot4(20, |_, _| 0.5).is_empty());
        assert_eq!(game.ready(10), [0]);
    }

    #[test]
    fn a_skill_first_seen_on_cooldown_is_learnt_when_it_is_ready() {
        let mut game = Game::new(H);
        // A long one, so that it stands still long enough to be mistaken.
        assert!(game.slot4(300, |turn, t| hand(turn, t, 0.3)).is_empty());
        assert!(game.ready(20).is_empty());
        let told = game.slot4(50, |turn, t| hand(turn, t, 0.3)).len();
        assert_eq!(told + game.ready(5).len(), 1);
    }

    #[test]
    fn a_window_over_the_bar_tells_of_nothing() {
        let mut game = Game::new(H);
        game.ready(15);
        assert!(
            game.slot4(40, |turn, t| hand(turn, t * 0.5, 0.3))
                .is_empty()
        );
        // Another picture where the bar was, for three seconds; by then the
        // cooldown ended long ago.
        for _ in 0..30 {
            let seen = game.look(|i, _| Some((20 + i as u32, 1.0)));
            assert!(!seen.contains(&Seen::JustReady));
        }
        assert!(game.ready(10).is_empty());
    }

    #[test]
    fn a_slot_that_shows_two_skills_in_turn_knows_both() {
        let mut game = Game::new(H);
        let swapped = |game: &mut Game, looks| {
            for _ in 0..looks {
                game.look(|i, _| (i == 4).then_some((9, 1.0)));
            }
        };
        game.ready(15);
        swapped(&mut game, 15);
        game.slot4(20, |turn, t| hand(turn, t * 0.8, 0.3));
        // The other set's weapon for a second, while this one ends.
        swapped(&mut game, 10);
        assert_eq!(game.ready(5), [0]);
    }

    #[test]
    fn every_slot_is_followed_on_its_own() {
        let mut game = Game::new(H);
        for _ in 0..15 {
            game.look(|i, _| Some((i as u32 + 1, 1.0)));
        }
        let mut told = Vec::new();
        // The higher the slot, the sooner it's ready.
        for n in 0..100 {
            let seen = game.look(|i, turn| {
                let t = f64::from(n) / f64::from(90 - 10 * i as i32);
                Some((i as u32 + 1, hand(turn, t, 0.3)))
            });
            told.extend((0..SLOTS).filter(|i| seen[*i] == Seen::JustReady));
        }
        assert_eq!(told, [7, 6, 5, 4, 3, 2, 1, 0]);
    }

    /// The game's files: `skills` by number, each lighter than the screen
    /// shows it by `lighter`.
    fn files(skills: &[(u32, &str)], lighter: f64) -> Files {
        let face = |skill| {
            let (width, rgba) = bar(H, |i, _| (i == 4).then_some((skill, lighter)));
            Icon::of(icon_spot(4, H), width, &rgba).unwrap().face
        };
        let all = skills.iter().map(|(n, art)| (art.to_string(), face(*n)));
        Files::new(all.collect())
    }

    const STRIKE: &str = "Art/2DArt/SkillIcons/Strike.dds";
    const IN_STEALTH: &str = "Art/2DArt/SkillIcons/StrikeStealth.dds";

    #[test]
    fn a_skill_is_known_by_the_games_own_picture() {
        let names: Vec<String> = (0..30).map(|n| format!("{n}.dds")).collect();
        let mut skills: Vec<(u32, &str)> = (0..30).zip(names.iter().map(String::as_str)).collect();
        // The game has some pictures twice.
        skills.push((9, "again.dds"));
        // Darker than on the screen, as with HDR.
        let mut watch = Watch::new(files(&skills, 0.6));
        let mut art = |skill| {
            let (width, rgba) = bar(H, |i, _| (i == 4).then_some((skill, 1.0)));
            watch.see(Instant::now() + LOOK_AGAIN * skill, H, width, &rgba);
            watch.art(4).map(str::to_owned)
        };
        assert_eq!(art(12).as_deref(), Some("12.dds"));
        assert!(matches!(art(9).as_deref(), Some("9.dds" | "again.dds")));
        assert_eq!(art(40), None);
    }

    /// As recorded in the game (2026-12-28): a skill used in stealth has
    /// another icon, and its cooldown stands still for over a second.
    #[test]
    fn stealth_neither_ends_nor_hides_a_cooldown() {
        let mut game = Game::new(H);
        // 23 is much like 4, but not it: the game's two are, too.
        game.watch = Watch::new(files(&[(4, STRIKE), (23, IN_STEALTH)], 0.6));
        let show = |game: &mut Game, looks, skill, t: f64| {
            let mut told = 0;
            for _ in 0..looks {
                let seen = game.look(|i, turn| (i == 4).then(|| (skill, hand(turn, t, 0.27))));
                told += u32::from(seen[4] == Seen::JustReady);
                if t == 1.0 {
                    assert_eq!(game.watch.art(4), Some(STRIKE));
                }
            }
            told
        };
        assert_eq!(show(&mut game, 20, 4, 1.0), 0);
        for t in [0.1, 0.2, 0.3] {
            assert_eq!(show(&mut game, 1, 4, t), 0);
        }
        // Never seen ready in stealth, and not to be taken for it.
        assert_eq!(show(&mut game, 30, 23, 0.4), 0);
        for t in [0.5, 0.7, 0.9] {
            assert_eq!(show(&mut game, 1, 4, t), 0);
        }
        assert_eq!(show(&mut game, 10, 4, 1.0), 1);
        // The next one just the same.
        assert_eq!(show(&mut game, 5, 4, 0.5) + show(&mut game, 5, 4, 1.0), 1);
    }

    #[test]
    fn a_skill_first_seen_standing_still_on_cooldown_isnt_learnt_so() {
        let mut game = Game::new(H);
        game.watch = Watch::new(files(&[(4, STRIKE)], 0.6));
        // Dark all over for two seconds, then the hand sets off.
        assert!(game.slot4(20, |_, _| 0.27).is_empty());
        assert!(game.slot4(20, |turn, t| hand(turn, t, 0.27)).is_empty());
        assert!(game.ready(15).is_empty());
        let told = game.slot4(30, |turn, t| hand(turn, t, 0.27)).len();
        assert_eq!(told + game.ready(5).len(), 1);
    }

    /// Also as recorded: a skill that can't be used for the moment is dimmed
    /// as a whole while its cooldown runs, until both end together.
    #[test]
    fn a_dimmed_skills_cooldown_is_seen() {
        let mut game = Game::new(H);
        game.ready(15);
        assert!(
            game.slot4(30, |turn, t| 0.56 * hand(turn, t, 0.3))
                .is_empty()
        );
        assert!(game.slot4(8, |_, _| 0.56).is_empty());
        assert_eq!(game.ready(10), [0]);
    }

    #[test]
    fn a_skill_is_ready_from_the_first_look_until_it_is_used() {
        let mut popups = Popups::default();
        let mut look = |now: Seen| {
            popups.look(&[now; SLOTS]);
            popups.ready()[2]
        };
        assert!(!look(Seen::Nothing) && !look(Seen::Waiting));
        // No cooldown seen before: it is there to be used all the same.
        assert!(look(Seen::Ready));
        assert!(look(Seen::Waiting) && look(Seen::Cooling), "one look");
        assert!(!look(Seen::Cooling));
        // Dimmed for want of mana doesn't make it ready.
        assert!(!look(Seen::Waiting));
        assert!(look(Seen::JustReady));
    }

    /// Ches's warcry: greyed out until ten metres are walked.
    #[test]
    fn a_skill_greyed_out_is_ready_again_once_it_can_be_used() {
        let mut popups = Popups::default();
        let mut look = |now: Seen, times: usize| {
            (0..times).for_each(|_| _ = popups.look(&[now; SLOTS]));
            popups.ready()[2]
        };
        assert!(look(Seen::Ready, 1));
        // Dimmed for a moment, over and over: no flicker.
        for _ in 0..10 {
            assert!(look(Seen::Waiting, 2) && look(Seen::Ready, 1));
        }
        assert!(!look(Seen::Waiting, 3));
        assert!(!look(Seen::Waiting, 100));
        assert!(look(Seen::Ready, 1));
    }

    #[test]
    fn a_popup_is_taken_down_when_its_skill_is_used() {
        let mut popups = Popups::default();
        let mut look = |now: Seen| {
            let mut seen = [Seen::Ready; SLOTS];
            seen[4] = now;
            let changes = popups.look(&seen);
            assert!((0..SLOTS).all(|i| i == 4 || changes[i].is_none()));
            changes[4]
        };
        // Nothing to take down yet.
        assert_eq!([look(Seen::Cooling), look(Seen::Cooling)], [None; 2]);
        assert_eq!(look(Seen::JustReady), Some(Popup::Up));
        // Ready for a minute, dimmed at times, hidden for a moment, and once
        // in a spell's shadow.
        for i in 0..600 {
            let seen = match i % 100 {
                10..40 => Seen::Waiting,
                50..60 => Seen::Nothing,
                70 => Seen::Cooling,
                _ => Seen::Ready,
            };
            assert_eq!(look(seen), None, "{i}");
        }
        assert_eq!(look(Seen::Cooling), None);
        assert_eq!(look(Seen::Cooling), Some(Popup::Down));
        assert_eq!(look(Seen::Cooling), None);
        // The next one goes when its skill is out of sight for good.
        assert_eq!(look(Seen::JustReady), Some(Popup::Up));
        let down = (1..=30).find(|_| look(Seen::Nothing) == Some(Popup::Down));
        assert_eq!(down, Some(20));
    }

    /// The two ways a used skill was seen to look at once: covered but for
    /// the start, and dark all over (its cooldown held still by stealth).
    #[test]
    fn a_used_skill_is_told_from_a_dimmed_one() {
        let mut game = Game::new(H);
        game.ready(15);
        let mut seen = |light: &dyn Fn(f64) -> f64| {
            let light = |i, turn| (i == 4).then(|| (4, light(turn)));
            game.look(light)[4]
        };
        assert_eq!(seen(&|_| 0.56), Seen::Waiting);
        assert_eq!(seen(&|_| 0.27), Seen::Cooling);
        assert_eq!(seen(&|turn| hand(turn, 0.15, 0.76)), Seen::Cooling);
    }

    #[test]
    fn an_empty_bar_and_a_picture_cut_short_show_nothing() {
        let mut game = Game::new(H);
        for _ in 0..20 {
            assert_eq!(game.look(|_, _| None), [Seen::Nothing; SLOTS]);
        }
        let seen = game.watch.see(game.at, H, 300, &[0; 4000]);
        assert_eq!(seen, [Seen::Nothing; SLOTS]);
    }

    /// Measured in the running game on Ches's 3840x2160 screen (2026-12-28):
    /// the left and top edge of each icon's picture.
    #[test]
    fn the_icons_are_where_the_game_draws_them() {
        let measured = [
            (3071, 1909),
            (3174, 1909),
            (3276, 1909),
            (2866, 2039),
            (2969, 2039),
            (3071, 2039),
            (3174, 2039),
            (3276, 2039),
        ];
        let bar = bar_spot(3840, 2160);
        for (i, (left, top)) in measured.into_iter().enumerate() {
            let s = icon_spot(i, 2160);
            let at = (bar.x + s.x, bar.y + s.y);
            assert!(
                (at.0 - left).abs() <= 1 && (at.1 - top).abs() <= 1,
                "{}: {at:?}",
                NAMES[i]
            );
            assert!((86..=87).contains(&s.width), "{}", s.width);
        }
        // On a wider screen it stays at the right side.
        assert_eq!(bar_spot(5120, 2160).x - bar.x, 1280);
    }

    /// With HDR on, what the game draws brighter than white is cut off at
    /// 255 in the picture ([`Icon::full`]): under a trap's last layer such a
    /// spot is as bright as ever.
    #[test]
    fn a_picture_cut_off_by_hdr_still_tells_a_cooldown() {
        // A yellow skill, up to twice as bright as white.
        let look = |light: &dyn Fn(f64) -> f64| {
            let spot = icon_spot(4, H);
            let n = spot.width;
            let half = f64::from(n) / 2.0;
            let mut rgba = Vec::new();
            for i in 0..n * n {
                let (x, y) = (f64::from(i % n) - half, f64::from(i / n) - half);
                let turn = (x.atan2(-y) / std::f64::consts::TAU).rem_euclid(1.0);
                let v = 2.0 * drawn(4, x / half, y / half) * light(turn);
                rgba.extend([v, 0.9 * v, 0.25 * v, 255.0].map(|v| v.min(255.0) as u8));
            }
            Icon::of(Spot { x: 0, y: 0, ..spot }, n as usize, &rgba)
        };
        let mut slot = Slot::default();
        let mut at = Instant::now();
        let mut told = Vec::new();
        for n in 0..100 {
            at += Duration::from_millis(100);
            // Ready for two seconds, then one use short for seven.
            let t = (f64::from(n) - 20.0) / 70.0;
            let covered = |turn: f64| if t < 0.0 { 1.0 } else { hand(turn, t, 0.76) };
            if slot.see(at, look(&covered), &Files::default()) == Seen::JustReady {
                told.push(n);
            }
        }
        assert!(told.len() == 1 && (87..=90).contains(&told[0]), "{told:?}");
    }

    /// The number, the key and the frame are nobody's; every part of the
    /// clock's face, the last bit too, has squares left.
    #[test]
    fn every_part_of_the_face_can_be_seen() {
        let all = (0..GRID * GRID).filter_map(|i| part(i % GRID, i / GRID));
        let mut count = [0; PARTS];
        all.for_each(|p| count[p] += 1);
        assert!(count.iter().all(|n| *n >= 15), "{count:?}");
        let last = (0..GRID * GRID)
            .filter(|i| part(i % GRID, i / GRID).is_some() && turn(i % GRID, i / GRID) >= LAST);
        assert!(last.count() >= 8);
    }
}
