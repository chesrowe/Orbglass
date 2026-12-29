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
//! The number on an icon isn't gone by: it isn't always uses (a skill can
//! show 0 and be ready).
//!
//! The pictures are taken by the app (`gui/skill_flash.rs` there); here is
//! only what they mean.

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

/// From here round to 12 o'clock is what the hand uncovers last. It is
/// looked at on its own ([`Icon::beside`]): the last eighth as a whole is
/// bright enough on average while the hand still has some way to go, and on
/// a long cooldown that would be a second too soon.
const LAST: f64 = 15.0 / 16.0;

/// A skill's picture, by how light each of its squares is: what it is known
/// by, on the bar and in the game's own files ([`Face::among`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Face([f32; GRID * GRID]);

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
            face: Face([0.0; GRID * GRID]),
            colours: [[0.0; 3]; GRID * GRID],
            full: [[false; 3]; GRID * GRID],
        };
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
            icon.face.0[i] = 0.3 * r + 0.59 * g + 0.11 * b;
            // One pixel in ten moves the square's average too little to
            // matter.
            icon.full[i] = full.map(|n| n > 0.1 * pixels);
        }
        Some(icon)
    }

    /// The skill's picture, to know it by.
    pub fn face(&self) -> &Face {
        &self.face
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
        let part = |i: usize| part(i % GRID, i / GRID);
        Light {
            parts: std::array::from_fn(|p| compare(&|i| part(i) == Some(p))),
            last: compare(&|i| part(i).is_some() && turn(i % GRID, i / GRID) >= LAST),
        }
    }
}

/// How alike a picture of the game's files must be to the one on the bar to
/// be its skill's, and how much more than the next best. The right one was
/// at 0.93 on Ches's screen, HDR and all (2026-12-28).
const KNOWN: f32 = 0.7;
const CLEARLY: f32 = 0.05;
/// Two of the game's files this alike are the same picture.
const SAME_PICTURE: f32 = 0.95;

impl Face {
    /// The one of `known` that is this picture, if one clearly is.
    pub fn among<'a, T>(&self, known: &'a [(T, Face)]) -> Option<&'a T> {
        let scored = || known.iter().map(|k| (self.alike(&k.1), k));
        let by_score = |a: &(f32, _), b: &(f32, _)| a.0.total_cmp(&b.0);
        let (best, found) = scored().max_by(by_score)?;
        // The game has some pictures twice, under two names. Either will do:
        // only another picture as near makes this a guess.
        let next = scored()
            .filter(|(_, other)| other.1.alike(&found.1) < SAME_PICTURE)
            .map(|(score, _)| score)
            .fold(-1.0, f32::max);
        (best >= KNOWN && best - next >= CLEARLY).then_some(&found.0)
    }

    /// Every square of the skill's picture: its place, its part of the
    /// clock's face, and how light it is.
    fn squares(&self) -> impl Iterator<Item = (usize, usize, f32)> {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some((i, part(i % GRID, i / GRID)?, *v)))
    }

    /// How light each part of the clock's face is on average.
    fn parts(&self) -> [f32; PARTS] {
        let mut sums = [(0.0, 0.0); PARTS];
        for (_, part, v) in self.squares() {
            sums[part].0 += v;
            sums[part].1 += 1.0;
        }
        sums.map(|(sum, n)| sum / n)
    }

    fn is_empty(&self) -> bool {
        self.parts().iter().all(|v| *v < LEAST_LIGHT)
    }

    /// Whether both are the same picture, however light or dark each part of
    /// the clock's face is: within a part, the same squares stand out.
    pub fn like(&self, other: &Face) -> bool {
        self.alike(other) > ALIKE
    }

    /// From -1 to 1, as [`ALIKE`] says.
    fn alike(&self, other: &Face) -> f32 {
        let (mine, theirs) = (self.parts(), other.parts());
        let (mut both, mut a2, mut b2) = (0.0, 0.0, 0.0);
        for ((_, part, a), (_, _, b)) in self.squares().zip(other.squares()) {
            let a = a / mine[part].max(1.0) - 1.0;
            let b = b / theirs[part].max(1.0) - 1.0;
            both += a * b;
            a2 += a * a;
            b2 += b * b;
        }
        // A picture of one flat colour is like no other.
        both / (a2 * b2).sqrt().max(f32::EPSILON)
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

/// Two looks this near each other are of a picture that stays as it is.
const SAME: f32 = 0.04;

impl Light {
    fn ready(&self) -> bool {
        self.parts.iter().all(|v| *v >= UNCOVERED) && self.last >= UNCOVERED
    }

    /// The hand is going round: uncovered from 12 o'clock up to somewhere,
    /// and covered from there on. Anything else that darkens an icon does so
    /// all over.
    fn sweeping(&self) -> bool {
        let uncovered = self.parts.iter().take_while(|v| **v >= UNCOVERED).count();
        uncovered > 0 && !self.ready() && self.parts[uncovered..].iter().all(|v| *v < UNCOVERED)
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

/// One skill in one slot.
#[derive(Debug)]
struct Look {
    icon: Icon,
    seen: Instant,
    /// How often the hand was seen since the skill was last ready.
    sweeps: u32,
}

#[derive(Debug, Default)]
struct Slot {
    looks: Vec<Look>,
    /// The icon as it has been, unchanged, since then.
    still: Option<(Icon, Instant)>,
}

/// What a slot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Nothing, or nothing known yet.
    Nothing,
    /// A skill on cooldown, or one that can't be used.
    Waiting,
    /// A skill that can be used.
    Ready,
    /// A skill whose cooldown ended with this look: the one to flash.
    JustReady,
}

impl Slot {
    fn see(&mut self, at: Instant, icon: Option<Icon>) -> Seen {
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
        let Some(look) = self.looks.iter_mut().find(|l| icon.face.like(&l.icon.face)) else {
            if settled {
                if self.looks.len() == LOOKS {
                    // The one longest out of sight makes room.
                    let oldest = (0..LOOKS).min_by_key(|i| self.looks[*i].seen);
                    self.looks.remove(oldest.unwrap_or(0));
                }
                self.looks.push(Look {
                    icon,
                    seen: at,
                    sweeps: 0,
                });
            }
            return Seen::Nothing;
        };
        if at.saturating_duration_since(look.seen) > FORGOTTEN {
            look.sweeps = 0;
        }
        look.seen = at;
        let light = icon.beside(&look.icon);
        if settled && light.brighter() {
            // It was learnt while covered. From here on it's known better,
            // and what was made of it until now was wrong.
            look.icon = icon;
            look.sweeps = 0;
            return Seen::Ready;
        }
        if light.ready() {
            let ended = std::mem::take(&mut look.sweeps) >= SWEEPS;
            return if ended { Seen::JustReady } else { Seen::Ready };
        }
        if light.sweeping() {
            look.sweeps += 1;
        }
        // Dark all over keeps the sweeps: with several uses gone that's how
        // the rest of the cooldown looks, and without the mana for it the
        // skill is told of once it can be used.
        Seen::Waiting
    }
}

/// Follows the whole bar from look to look.
#[derive(Debug, Default)]
pub struct Watch {
    slots: [Slot; SLOTS],
}

impl Watch {
    /// What each slot shows in the picture taken `at`: one of [`bar_spot`]
    /// on a screen `height` pixels high, in rows of `width` RGBA pixels.
    pub fn see(&mut self, at: Instant, height: i32, width: usize, rgba: &[u8]) -> [Seen; SLOTS] {
        let mut seen = [Seen::Nothing; SLOTS];
        for (i, slot) in self.slots.iter_mut().enumerate() {
            seen[i] = slot.see(at, Icon::of(icon_spot(i, height), width, rgba));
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

    #[test]
    fn a_skill_is_known_by_the_games_own_picture() {
        let icon = |skill, light: f64| {
            let (width, rgba) = bar(H, |i, _| (i == 4).then_some((skill, light)));
            Icon::of(icon_spot(4, H), width, &rgba).unwrap()
        };
        let known: Vec<(u32, Face)> = (0..30).map(|n| (n, icon(n, 1.0).face)).collect();
        // Lighter on the screen than in the files, as with HDR.
        assert_eq!(icon(9, 1.15).face().among(&known), Some(&9));
        assert_eq!(icon(40, 1.0).face().among(&known), None);
        // The same picture under two names is still that picture.
        let twice = [known[9].clone(), (10, known[9].1.clone())];
        assert!(icon(9, 1.0).face().among(&twice).is_some());
        assert_eq!(icon(9, 1.0).face().among::<u32>(&[]), None);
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
            if slot.see(at, look(&covered)) == Seen::JustReady {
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
