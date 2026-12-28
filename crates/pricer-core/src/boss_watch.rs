//! The boss timer started and stopped by itself: what a look at the screen
//! says of the boss's own health bar, and of the "Map Completed" notice.
//!
//! The game's log tells neither end of a fight ([`crate::boss_times`] says
//! why), but the screen shows both. A boss (any unique enemy) has a bar of
//! its own at the top of the screen, unlike the small ones over the rest:
//!
//! - It comes up while the boss still talks and can't be hurt, so the fight
//!   starts when the bar first *drops*, not when it appears (Ches,
//!   2026-12-26).
//! - It goes from the screen at the kill, all at once.
//! - Other uniques have the same bar. The map's own boss is the one whose
//!   death completes the map, so a fight counts only if the notice follows
//!   it (Ches's rule, 2026-12-26). A pinnacle boss's arena is a map too and
//!   shows the notice as well (the Arbiter of Ash's does).
//!
//! - The list of the map's objectives, under the small map at the right, says
//!   "Map Completed" too (Ches, 2026-12-27). It does so in the same half
//!   second as the bar goes, before the notice is there, and it stays. So it
//!   is the surer sign: a quest's own notice can take the big one's place
//!   (the Arbiter of Divinity's says "Speak to Doryani"). But because it
//!   stays, it says nothing of a fight that began after it: such a unique
//!   isn't the map's boss ([`Watch::skip`]).
//! - Until then that list names the map's boss ("Defeat Hask, the Fallen
//!   Son"), and the bar has its enemy's name on it, letter for letter the
//!   same. So a rogue exile or a league's boss is told from it at the first
//!   look, and starts no clock (Ches, 2026-12-28: they did, and nothing
//!   stopped it).
//!
//! Where they are was measured on paused videos of 3840x2160, 2560x1440,
//! 1920x1080 and 3440x1440 screens (2026-12-26 and 27): the game sizes its
//! interface by the screen's *height* and keeps it in the middle or at a
//! side, so no table of resolutions is needed.
//!
//! The pictures are taken by the app (`boss_watch.rs` there), a few a
//! second; here is only what they mean.

use std::time::{Duration, Instant};

use crate::misread::{distance, letters};

/// A part of the screen, in pixels from its top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Half the bar's inside, as a part of the screen's height.
const BAR_HALF: f64 = 0.3385;
/// The bar's inside from top to bottom, its shaded edges left out, as it was
/// before 1.0 (videos of May and August 2026). Still looked at: what moved it
/// isn't known, so it may yet be there on somebody's screen.
const BAR_ROWS: (f64, f64) = (0.044, 0.065);
/// The same since 1.0 (three videos of December 2026, at three sizes). Only
/// its middle: a boss's energy shield is drawn as a blue edge along the top.
const RAISED_BAR_ROWS: (f64, f64) = (0.028, 0.038);

/// Where the name is in each of the two places: its letters are taller than
/// the rows the life is read from.
const NAME_ROWS: (f64, f64) = (0.043, 0.065);
const RAISED_NAME_ROWS: (f64, f64) = (0.022, 0.044);
/// The part of the bar's width a name is looked for in: the longest leave
/// some of the bar free on both sides.
const NAME_ACROSS: (f64, f64) = (0.15, 0.85);
/// All of it that's taken a picture of.
const BARS_ROWS: (f64, f64) = (RAISED_NAME_ROWS.0, BAR_ROWS.1);

/// Half the width the notice is looked for in. Wider than its words, which
/// are all that's read.
const NOTICE_HALF: f64 = 0.30;
/// From top to bottom: it sits at 0.78 of the height, and at 0.70 with a
/// controller, whose skill bar is in the middle.
const NOTICE_ROWS: (f64, f64) = (0.64, 0.86);

/// How far the list of objectives reaches from the screen's right side.
const LIST_WIDTH: f64 = 0.32;
/// From top to bottom. Its line is at 0.31 of the height under the small
/// map (0.33 with the gold shown too), at 0.27 with the large map open, and
/// at 0.47 and lower when that lists the map's modifiers. Then "Map
/// Complete" also stands above them, at 0.18.
const LIST_ROWS: (f64, f64) = (0.16, 0.62);

fn spot(width: i32, height: i32, half: f64, rows: (f64, f64)) -> Spot {
    let h = f64::from(height);
    // Not past the sides of a screen narrower than the interface expects.
    let half = (half * h).min(f64::from(width) / 2.0);
    let left = (f64::from(width) / 2.0 - half).round() as i32;
    let top = (rows.0 * h).round() as i32;
    Spot {
        x: left,
        y: top,
        width: (2.0 * half).round() as i32,
        height: (rows.1 * h).round() as i32 - top,
    }
}

/// Where the inside of a boss's bar is on a screen of this size.
pub fn bar_spot(width: i32, height: i32) -> Spot {
    spot(width, height, BAR_HALF, BAR_ROWS)
}

/// The part of the screen that has a boss's bar in it, in either of its two
/// places ([`life_in_bars`]): one picture, as each costs the game a moment.
pub fn bars_spot(width: i32, height: i32) -> Spot {
    spot(width, height, BAR_HALF, BARS_ROWS)
}

/// A boss's bar as it was seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// How much life is left, 0 to 1.
    pub life: f64,
    pub name: Name,
}

/// The bar in a picture of [`bars_spot`]: rows of `width` RGBA pixels. None
/// when there's none.
pub fn bar_in(width: usize, rgba: &[u8]) -> Option<Bar> {
    let height = rgba.len() / (width * 4).max(1);
    let (top, bottom) = BARS_ROWS;
    let rows = |rows: (f64, f64)| {
        let at = |row: f64| ((row - top) / (bottom - top) * height as f64).round() as usize;
        &rgba[at(rows.0) * width * 4..at(rows.1) * width * 4]
    };
    let places = [(RAISED_BAR_ROWS, RAISED_NAME_ROWS), (BAR_ROWS, NAME_ROWS)];
    places.into_iter().find_map(|(life, name)| {
        Some(Bar {
            life: life_left(width, rows(life))?,
            name: Name::read(width, rows(name)),
        })
    })
}

/// How much of the boss's life is left, read off a picture of [`bars_spot`].
pub fn life_in_bars(width: usize, rgba: &[u8]) -> Option<f64> {
    bar_in(width, rgba).map(|bar| bar.life)
}

/// The name on a bar, as a picture of its letters alone: what's behind them
/// changes all through a fight, and they don't.
///
/// Compared as it is, a name is known again at every look; Windows has to
/// read it as text only once.
#[derive(Clone, PartialEq)]
pub struct Name {
    pub width: usize,
    /// For each pixel, how much of a letter it is, by rows of `width`.
    ink: Vec<u8>,
}

/// Not the pixels: they'd fill a log.
impl std::fmt::Debug for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Name({} wide)", self.width)
    }
}

impl Name {
    /// From the name's rows of the bar's whole width.
    fn read(width: usize, rgba: &[u8]) -> Name {
        let from = (NAME_ACROSS.0 * width as f64) as usize;
        let to = (NAME_ACROSS.1 * width as f64) as usize;
        let ink = rgba
            .chunks_exact(width * 4)
            .flat_map(|row| row[from * 4..to * 4].as_chunks::<4>().0)
            // The letters are gold: more red than green, more green than
            // blue, and a good deal of blue, which neither the red nor the
            // green of the life has. An energy shield's edge is bluest.
            .map(|&[r, g, b, _]| if r > g && g > b { b } else { 0 })
            .collect();
        Name {
            width: to - from,
            ink,
        }
    }

    /// How much ink there is across the name, in so many steps.
    fn profile(&self) -> [f64; 160] {
        /// Less than this is the life's red or green, not a letter.
        const LETTER: u8 = 50;
        let mut across = [0.0; 160];
        if self.ink.is_empty() {
            return across;
        }
        let each = 160.0 / self.ink.len() as f64;
        for row in self.ink.chunks_exact(self.width) {
            for (x, ink) in row.iter().enumerate() {
                if *ink > LETTER {
                    across[x * 160 / self.width] += each;
                }
            }
        }
        across
    }

    /// Whether it's the same name. The same one differed by under a tenth
    /// through a real fight, from all red to nearly dead.
    pub fn like(&self, other: &Name) -> bool {
        let (a, b) = (self.profile(), other.profile());
        let apart: f64 = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).sum();
        let ink: f64 = a.iter().zip(&b).map(|(a, b)| a.max(*b)).sum();
        // No letters in either: nothing to tell them apart by.
        apart <= 0.35 * ink
    }

    /// Black on white, as RGBA, for reading it.
    pub fn picture(&self) -> Vec<u8> {
        self.ink
            .iter()
            .flat_map(|ink| {
                let v = 255 - (f32::from(ink.saturating_sub(25)) * 3.4).min(255.0) as u8;
                [v, v, v, 255]
            })
            .collect()
    }
}

/// Whose bar it is. In this order: the bar follows the enemy aimed at, and a
/// fight with the map's boss isn't ended by a look at another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    /// Not the map's boss: a rogue exile, a league's boss.
    Other,
    /// The name or the list couldn't be read.
    #[default]
    Unknown,
    Boss,
}

/// The map's boss, as the list of objectives names it: from the lines read
/// off [`list_spot`], top to bottom. None when it isn't there: covered, or
/// the boss is dead.
pub fn boss_named(lines: &[String]) -> Option<String> {
    let named = objective(lines).concat();
    // The mark before it can be taken for a letter or two.
    let at = (0..=2).find(|at| {
        let word = named.get(*at..at + DEFEAT.len());
        word.is_some_and(|w| distance(w, DEFEAT) <= 1)
    })?;
    let name = &named[at + DEFEAT.len()..];
    (name.len() >= SHORTEST).then(|| name.to_owned())
}

/// The letters of the map's objective, a line each: what's between the list's
/// two headings. Two lines at most, for a long name or two bosses. The quests
/// under the list say "Defeat" too, so nothing past its end.
fn objective(lines: &[String]) -> Vec<String> {
    let head = |line: &str, words: &str| distance(line, words) <= 3;
    lines
        .iter()
        .map(|l| letters(l))
        .skip_while(|l| !head(l, "MAPOBJECTIVES"))
        .skip(1)
        .take(2)
        .take_while(|l| !head(l, "MAPCONTENT"))
        .collect()
}

/// Whether the list of objectives says that the map's boss is dead: the map
/// is completed, or only its rare monsters are left to kill. The game asks for
/// those when the boss died before enough of them had (Ches, 2026-12-28).
pub fn boss_dead(lines: &[String]) -> bool {
    /// The mark before it can be taken for a letter or two, besides a few
    /// misread ones.
    const WRONG: usize = 5;
    lines.iter().any(|l| says_completed(l))
        || boss_named(lines).is_none()
            && objective(lines)
                .iter()
                .any(|l| distance(l, "KILLALLRAREMONSTERS") <= WRONG)
}

const DEFEAT: &str = "DEFEAT";
/// Fewer letters than this are no name, but bits of one.
const SHORTEST: usize = 4;

/// Whose bar has `name` on it (as read), when the map's boss is `boss`
/// ([`boss_named`]).
pub fn whose(name: &str, boss: Option<&str>) -> Who {
    let name = letters(name);
    let Some(boss) = boss.filter(|_| name.len() >= SHORTEST) else {
        return Who::Unknown;
    };
    // One in the other, and not the same: the list may name two bosses.
    let (long, short) = if name.len() > boss.len() {
        (name.as_str(), boss)
    } else {
        (boss, name.as_str())
    };
    let found = (0..=long.len() - short.len())
        .any(|at| distance(&long[at..at + short.len()], short) <= short.len() / 4);
    if found { Who::Boss } else { Who::Other }
}

/// Where the list of the map's objectives is: at the right.
pub fn list_spot(width: i32, height: i32) -> Spot {
    let list = spot(width, height, LIST_WIDTH / 2.0, LIST_ROWS);
    Spot {
        x: width - list.width,
        ..list
    }
}

/// Where the "Map Completed" notice comes up.
pub fn notice_spot(width: i32, height: i32) -> Spot {
    spot(width, height, NOTICE_HALF, NOTICE_ROWS)
}

/// The bar is looked at in this many columns: each is a little under 1% of
/// the boss's life.
const COLUMNS: usize = 120;

/// The bar's middle third holds the boss's name, over the life. So whether
/// it's a bar at all is judged by the columns outside it.
const NAME: std::ops::Range<usize> = COLUMNS / 3..COLUMNS * 2 / 3;

/// How many of those columns have to look like a bar's. Not all: a mark or
/// the mouse can cover a few.
const SURE: f64 = 0.9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    /// Life left: red, or green where poison is about to take it (since 1.0
    /// the bar shows that; on a poison character most of it is green).
    Life,
    /// Life left that something else is about to take: a dark, blotched red
    /// between two bright edges.
    Fading,
    /// Life gone: nearly black.
    Gone,
    Other,
}

fn column(rgb: [f32; 3]) -> Column {
    let [r, g, b] = rgb;
    // The red is far from grey: a brown or orange scene seen where the bar
    // would be has a good deal of green in it. The poison's green has next
    // to no blue, which leaves have.
    let red = r > 2.0 * g && r > 2.0 * b;
    if (red && r > 50.0) || (g > 30.0 && g > r && g > 3.0 * b) {
        Column::Life
    } else if red && r > 8.0 {
        Column::Fading
    } else if r < 40.0 && g < 40.0 && b < 40.0 {
        Column::Gone
    } else {
        Column::Other
    }
}

/// How many columns the boss's name covers at the least, seen on black.
const NAME_AT_LEAST: usize = 3;

/// How much of the boss's life is left (0 to 1), read off a picture of the
/// bar's inside: rows of `width` RGBA pixels. None when there's no such bar
/// in it.
///
/// Careful rather than keen: a dark scene is as black as an empty bar, and
/// something red can be anywhere. So a bar has colour from its left end on,
/// then black to its right end, and nothing else but the name.
pub fn life_left(width: usize, rgba: &[u8]) -> Option<f64> {
    if width < COLUMNS || rgba.len() < width * 4 {
        return None;
    }
    let height = rgba.len() / (width * 4);
    let columns: Vec<Column> = (0..COLUMNS)
        .map(|c| {
            let (from, to) = (c * width / COLUMNS, (c + 1) * width / COLUMNS);
            let mut sum = [0u32; 3];
            for y in 0..height {
                let row = &rgba[(y * width + from) * 4..(y * width + to) * 4];
                for pixel in row.as_chunks::<4>().0 {
                    for (s, p) in sum.iter_mut().zip(pixel) {
                        *s += u32::from(*p);
                    }
                }
            }
            let pixels = ((to - from) * height) as f32;
            column(sum.map(|s| s as f32 / pixels))
        })
        .collect();

    // The first column can hold some of the frame.
    if !columns[..2].contains(&Column::Life) {
        return None;
    }
    // Where the colour ends is where most columns are what they should be on
    // both sides of it. Not simply the last coloured one: a letter of the
    // name on black, or the frame's edge, can pass for life.
    let outside = || (0..COLUMNS).filter(|c| !NAME.contains(c));
    let fits = |left: usize| {
        outside()
            .filter(|&c| match columns[c] {
                Column::Life | Column::Fading => c < left,
                Column::Gone => c >= left,
                Column::Other => false,
            })
            .count()
    };
    // The first of equals: past it are only columns that are neither.
    let mut left = 1;
    for end in 2..=COLUMNS {
        if fits(end) > fits(left) {
            left = end;
        }
    }
    if (fits(left) as f64) < SURE * outside().count() as f64 {
        return None;
    }
    if left == NAME.start && columns[NAME.end] == Column::Gone {
        // It may end anywhere under the name, to a letter or so.
        let under = columns[NAME].iter().rposition(|c| *c == Column::Life);
        left += under.map_or(0, |c| c + 1);
    } else if !columns[left.saturating_sub(2)..left].contains(&Column::Life) {
        // What fades ends in a bright edge; a dark red scene doesn't.
        return None;
    }
    // The end of the colour has to be seen, not guessed: behind something,
    // the life would look lower than it is, and a full bar like the first
    // hit. (Under the name it can't always be; a few columns matter less
    // there.) One column in between can be neither: the life ends inside it.
    if !NAME.contains(&left)
        && columns.get(left) == Some(&Column::Other)
        && columns.get(left + 1) == Some(&Column::Other)
    {
        return None;
    }
    // Every boss has a name: without one, it's a dark scene with something
    // red in it.
    if left <= NAME.start {
        let name = columns[NAME].iter().filter(|c| **c != Column::Gone);
        if name.count() < NAME_AT_LEAST {
            return None;
        }
    }
    Some(left as f64 / COLUMNS as f64)
}

/// Whether a line of text read off [`notice_spot`] or [`list_spot`] says that
/// the map is completed ("Map Complete" is what the large map's own lines
/// say). The text reading takes a letter for another now and then, so two may
/// be wrong.
/// English only, as every text the app reads off the game.
pub fn says_completed(line: &str) -> bool {
    const WORDS: &[u8] = b"mapcomplete";
    let letters: Vec<u8> = line
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    letters
        .windows(WORDS.len())
        .any(|w| w.iter().zip(WORDS).filter(|(a, b)| a != b).count() <= 2)
}

/// A bar this full hasn't been hit. Two columns short of whole, as the
/// frame's edge can hide one.
const FULL: f64 = (COLUMNS - 2) as f64 / COLUMNS as f64;

/// A bar unseen this long is another's when it's back full: bosses met one
/// after the other. Sooner, it's the same fight: the bar follows the enemy
/// aimed at, so two bosses at once take turns in it.
const ANOTHER: Duration = Duration::from_secs(2);

/// How long after the bar went the notice can still be its boss's (it came
/// within about 0.6 s in the videos).
const NOTICE_WITHIN: Duration = Duration::from_secs(5);

/// A bar gone this long with no notice: a unique that isn't the map's boss
/// is dead, or was left behind. Long enough for a boss that hides between
/// two phases of its fight.
const GIVEN_UP: Duration = Duration::from_secs(30);

/// A fight counts if the list says "Map Completed" within this time of the bar
/// going. Longer than for the notice, as it stays: it's still there once the
/// player closes a window that covered it. Not longer than [`GIVEN_UP`],
/// when the fight is let go.
const LISTED_WITHIN: Duration = GIVEN_UP;

/// What a look at the bar changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// The first hit landed, at this time.
    Start(Instant),
    /// The fight that ran counts for nothing.
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum State {
    #[default]
    Nothing,
    /// A bar not hit yet, last seen then.
    Full(Instant),
    /// A bar already hit when it was first seen, then. One look isn't
    /// believed: a red and black scene could pass for it once.
    Hurt(Instant),
    /// A fight that isn't this one's to time; its bar last seen then.
    Skipped(Instant),
    Fight {
        seen: Instant,
        /// When the bar went from the screen, if it has.
        gone: Option<Instant>,
    },
}

/// Follows the bar from look to look.
#[derive(Debug, Default)]
pub struct Watch {
    state: State,
    /// The name on the bar followed, and whose it is.
    name: Option<Name>,
    who: Who,
}

/// Halfway between two looks: what happened between them did so at any time
/// with the same chance, so this is wrong by half the gap at most, and by
/// nothing on average.
fn between(a: Instant, b: Instant) -> Instant {
    a + b.saturating_duration_since(a) / 2
}

impl State {
    /// When the bar was last up.
    fn seen(self) -> Option<Instant> {
        match self {
            State::Nothing => None,
            State::Full(at) | State::Hurt(at) | State::Skipped(at) => Some(at),
            State::Fight { seen, .. } => Some(seen),
        }
    }
}

impl Watch {
    /// A look at `at`, with the bar if one was there and whose it is. What
    /// [`Watch::look`] makes of it, but for the enemy followed alone.
    pub fn see(&mut self, at: Instant, bar: Option<(&Bar, Who)>) -> Option<Seen> {
        let Some((bar, who)) = bar else {
            return self.look(at, None);
        };
        let same = self.name.as_ref().is_none_or(|n| n.like(&bar.name));
        let Some(seen) = self.state.seen().filter(|_| !same) else {
            self.name = Some(bar.name.clone());
            self.who = who;
            return self.look(at, Some(bar.life));
        };
        if who < self.who {
            // Another enemy's in front of it.
            return self.look(at, None);
        }
        let fighting = matches!(self.state, State::Fight { .. });
        if who == Who::Boss && self.who == who && fighting {
            // A map with two bosses: one fight, though the second is whole
            // when the first is dead.
            self.name = Some(bar.name.clone());
            return self.look(at, Some(bar.life.min(0.5)));
        }
        if who == self.who && at.saturating_duration_since(seen) < ANOTHER {
            // Two at once, taking turns in the bar.
            self.name = Some(bar.name.clone());
            return self.look(at, Some(bar.life));
        }
        self.reset();
        self.name = Some(bar.name.clone());
        self.who = who;
        let seen = self.look(at, Some(bar.life));
        seen.or(fighting.then_some(Seen::Over))
    }

    /// Whether the fight followed is one the player shouldn't see a clock
    /// for: with somebody else, or perhaps so and long over. It's still
    /// followed, and counts if "Map Completed" comes right after it: names
    /// can be misread.
    pub fn quiet(&self, at: Instant) -> bool {
        match (self.state, self.who) {
            (State::Fight { .. }, Who::Other) => true,
            (State::Fight { gone: Some(g), .. }, Who::Unknown) => {
                at.saturating_duration_since(g) >= NOTICE_WITHIN
            }
            _ => false,
        }
    }

    /// A look at `at`, with the life left if a boss's bar was there.
    pub fn look(&mut self, at: Instant, life: Option<f64>) -> Option<Seen> {
        let full = life.is_some_and(|l| l >= FULL);
        let since = |then: Instant| at.saturating_duration_since(then);
        let fight = |start| {
            (
                State::Fight {
                    seen: at,
                    gone: None,
                },
                Some(Seen::Start(start)),
            )
        };
        let (state, seen) = match (self.state, life) {
            (State::Fight { gone: Some(g), .. }, Some(_)) if full && since(g) >= ANOTHER => {
                (State::Full(at), Some(Seen::Over))
            }
            (State::Fight { .. }, Some(_)) => (
                State::Fight {
                    seen: at,
                    gone: None,
                },
                None,
            ),
            (State::Fight { gone: Some(g), .. }, None) if since(g) >= GIVEN_UP => {
                (State::Nothing, Some(Seen::Over))
            }
            (State::Fight { seen, gone }, None) => {
                let gone = gone.or(Some(between(seen, at)));
                (State::Fight { seen, gone }, None)
            }
            (State::Skipped(_), Some(_)) => (State::Skipped(at), None),
            (State::Skipped(then), None) if since(then) < ANOTHER => (self.state, None),
            (_, Some(_)) if full => (State::Full(at), None),
            // Unseen for longer than this, when it was hit isn't known.
            (State::Full(then), Some(_)) if since(then) < ANOTHER => fight(between(then, at)),
            (State::Hurt(then), Some(_)) => fight(then),
            (_, Some(_)) => (State::Hurt(at), None),
            (State::Full(then), None) if since(then) < ANOTHER => (self.state, None),
            (_, None) => (State::Nothing, None),
        };
        self.state = state;
        seen
    }

    /// Whether the notice is to be looked for: only once a fight's bar has
    /// gone, as reading text is much dearer than looking at colours.
    pub fn wants_notice(&self, at: Instant) -> bool {
        matches!(self.state, State::Fight { gone: Some(g), .. }
            if at.saturating_duration_since(g) < NOTICE_WITHIN)
    }

    /// Whether the list of objectives is still worth reading for this fight.
    pub fn wants_list(&self, at: Instant) -> bool {
        // Somebody else's fight has no such time: the longer, the likelier
        // that it's another's death that completed the map.
        let within = match self.who {
            Who::Other => NOTICE_WITHIN,
            Who::Unknown | Who::Boss => LISTED_WITHIN,
        };
        matches!(self.state, State::Fight { gone: Some(g), .. }
            if at.saturating_duration_since(g) < within)
    }

    /// The notice showed at `at`, or the list turned to "Map Completed" in
    /// this fight: when the boss died. None if no fight had just ended.
    pub fn completed(&mut self, at: Instant) -> Option<Instant> {
        if !self.wants_list(at) {
            return None;
        }
        let State::Fight { gone, .. } = std::mem::take(&mut self.state) else {
            return None;
        };
        gone
    }

    /// This fight is being timed by hand, or was: nothing until its bar has
    /// gone. Otherwise a kill noted a second early would start another
    /// clock on the same boss, and count it twice. Also for a fight that
    /// began with the map already completed.
    pub fn skip(&mut self, at: Instant) {
        self.state = State::Skipped(at);
    }

    /// Forgets what was seen: another area, or a death.
    pub fn reset(&mut self) {
        *self = Watch::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [120, 24, 26];
    const BLACK: [u8; 3] = [6, 5, 7];
    const NAME_GOLD: [u8; 3] = [214, 150, 80];

    /// A bar as the game draws one, `width` by 45, `life` of it left: drawn
    /// here, as the videos the places were measured on are other people's.
    fn bar(width: usize, life: f64) -> Vec<u8> {
        picture(width, |x| {
            let at = x as f64 / width as f64;
            // The letters of a name, with gaps between them.
            if (0.38..0.62).contains(&at) && x % 23 < 9 {
                NAME_GOLD
            } else if at < life {
                RED
            } else {
                BLACK
            }
        })
    }

    fn picture(width: usize, at: impl Fn(usize) -> [u8; 3]) -> Vec<u8> {
        (0..45 * width)
            .flat_map(|i| {
                let [r, g, b] = at(i % width);
                [r, g, b, 255]
            })
            .collect()
    }

    #[test]
    fn the_spots_follow_the_height_and_the_middle() {
        let wide = bar_spot(3840, 2160);
        // Measured on a 4K picture: 1189 to 2651, rows 88 to 145.
        assert!((wide.x - 1189).abs() <= 2 && (wide.x + wide.width - 2651).abs() <= 2);
        assert!(wide.y >= 88 && wide.y + wide.height <= 145);
        // An ultrawide screen of the same height: only moved aside.
        let ultra = bar_spot(3440, 1440);
        let plain = bar_spot(2560, 1440);
        assert_eq!((ultra.width, ultra.y), (plain.width, plain.y));
        assert_eq!(ultra.x - plain.x, (3440 - 2560) / 2);
        // A narrow one: never off the screen.
        let narrow = bar_spot(900, 1600);
        assert!(narrow.x >= 0 && narrow.x + narrow.width <= 900);
        let notice = notice_spot(3440, 1440);
        assert!(notice.y < 1440 * 7 / 10 && notice.y + notice.height > 1440 * 8 / 10);
    }

    #[test]
    fn the_life_left_is_read_at_every_size() {
        // The bar's width at 1080p, 1440p and 4K.
        for width in [731, 975, 1462] {
            for life in [1.0, 0.97, 0.7, 0.31, 0.08, 0.02] {
                let read = life_left(width, &bar(width, life)).expect("a bar");
                assert!((read - life).abs() < 0.015, "{width}: {life} read {read}");
            }
            // Under the name, to a letter or so.
            let read = life_left(width, &bar(width, 0.5)).unwrap();
            assert!((read - 0.5).abs() < 0.03, "{read}");
        }
    }

    #[test]
    fn a_scene_is_no_bar() {
        let none = |at: &dyn Fn(usize) -> [u8; 3]| life_left(975, &picture(975, at)).is_none();
        assert!(none(&|_| BLACK), "a dark scene, or an empty bar");
        assert!(none(&|_| [96, 84, 80]), "a grey one");
        assert!(none(&|_| [150, 90, 50]), "a fire's orange");
        assert!(
            none(&|x| if x > 700 { RED } else { BLACK }),
            "red elsewhere"
        );
        assert!(none(&|x| if x / 100 % 2 == 0 { RED } else { BLACK }));
        assert!(life_left(10, &bar(10, 1.0)).is_none(), "too small to tell");
        assert!(life_left(975, &[]).is_none());
    }

    const POISON: [u8; 3] = [70, 94, 0];

    /// What poison will take is still life, and is drawn green (since 1.0):
    /// from the bar's right end, then all of it. The shares are a real
    /// fight's.
    #[test]
    fn a_poisoned_bar_is_read_to_the_end_of_the_green() {
        for (red, life) in [(0.92, 1.0), (0.64, 0.94), (0.33, 0.83), (0.0, 0.2)] {
            let poisoned = picture(975, |x| {
                let at = x as f64 / 975.0;
                if (0.38..0.62).contains(&at) && x % 23 < 9 {
                    NAME_GOLD
                } else if at < red {
                    RED
                } else if at < life {
                    POISON
                } else {
                    BLACK
                }
            });
            let read = life_left(975, &poisoned).expect("a bar");
            assert!((read - life).abs() < 0.015, "{red} {life} read {read}");
        }
    }

    /// Other harm to come fades from red to blotched near-black, up to a
    /// bright edge: that is where the life ends.
    #[test]
    fn a_fading_part_is_still_life() {
        let faded = |life: f64, edge: bool| {
            picture(975, move |x| {
                let at = x as f64 / 975.0;
                if (0.38..0.62).contains(&at) && x % 23 < 9 {
                    NAME_GOLD
                } else if at < 0.14 || (edge && at < life && at > life - 0.02) {
                    [124, 12, 22]
                } else if at < life {
                    [if x / 20 % 2 == 0 { 45 } else { 13 }, 1, 3]
                } else {
                    BLACK
                }
            })
        };
        let read = life_left(975, &faded(0.31, true)).expect("a bar");
        assert!((read - 0.31).abs() < 0.015, "{read}");
        // A dark red cave with something bright at the bar's left end.
        assert_eq!(life_left(975, &faded(1.0, false)), None);
    }

    /// The letters of a name on black aren't life, however red they look.
    #[test]
    fn the_name_is_not_taken_for_life() {
        let low = picture(975, |x| match x {
            0..100 => RED,
            372..604 if x % 23 < 14 => [150, 60, 30],
            _ => BLACK,
        });
        let read = life_left(975, &low).expect("a bar");
        assert!((read - 100.0 / 975.0).abs() < 0.015, "{read}");
        // No name, no boss.
        let nameless = picture(975, |x| if x < 100 { RED } else { BLACK });
        assert_eq!(life_left(975, &nameless), None);
    }

    /// The bar has been in two places; a picture of both is read either way.
    #[test]
    fn the_bar_is_found_in_either_place() {
        for (width, height) in [(3840, 2160), (2560, 1440), (3440, 1440), (1920, 1080)] {
            let s = bars_spot(width, height);
            let (w, h) = (s.width as usize, f64::from(height));
            for rows in [(0.021, 0.045), (0.041, 0.067)] {
                let within = |y: usize| {
                    let y = f64::from(s.y) + y as f64;
                    (rows.0 * h..rows.1 * h).contains(&y)
                };
                let drawn = bar(w, 0.7);
                let strip: Vec<u8> = (0..s.height as usize)
                    .flat_map(|y| {
                        if within(y) {
                            drawn[..w * 4].to_vec()
                        } else {
                            [90, 84, 70, 255].repeat(w)
                        }
                    })
                    .collect();
                let read = life_in_bars(w, &strip).expect("a bar");
                assert!((read - 0.7).abs() < 0.015, "{height} {rows:?}: {read}");
            }
            assert_eq!(life_in_bars(w, &[90, 84, 70, 255].repeat(w * 40)), None);
        }
        assert_eq!(life_in_bars(0, &[]), None);
    }

    /// Where the list's line was on paused videos, as parts of the height:
    /// from its left end to the side, and how far down.
    #[test]
    fn the_list_is_at_the_right_on_every_screen() {
        for (width, height) in [(3840, 2160), (2560, 1440), (3440, 1440), (1920, 1080)] {
            let s = list_spot(width, height);
            assert_eq!(s.x + s.width, width);
            let h = f64::from(height);
            assert!(f64::from(width - s.x) > 0.17 * h);
            for down in [0.18, 0.265, 0.307, 0.333, 0.473] {
                let y = down * h;
                assert!(f64::from(s.y) < y - 0.01 * h);
                assert!(f64::from(s.y + s.height) > y + 0.01 * h);
            }
        }
    }

    /// Something over the bar's right end isn't the first hit.
    #[test]
    fn a_covered_end_is_not_a_hit() {
        let covered = picture(975, |x| if x < 930 { RED } else { [200, 200, 220] });
        assert_eq!(life_left(975, &covered), None);
    }

    #[test]
    fn the_notice_is_told_by_its_words() {
        assert!(says_completed("MAP COMPLETED"));
        assert!(says_completed("Map C0mpleted"));
        assert!(says_completed(". MAP COMPLETEO -"));
        assert!(says_completed("+ Map Completed"));
        assert!(says_completed("Map Complete"));
        assert!(!says_completed("Map Objectives"));
        assert!(!says_completed("Map Content"));
        assert!(!says_completed("Defeat Hask, the Fallen Son"));
        assert!(!says_completed("Channel"));
        assert!(!says_completed("Waystone (Tier 15)"));
        assert!(!says_completed("Map"));
        assert!(!says_completed(""));
    }

    /// A bar with a name of its own: letters as wide and as far apart as
    /// `letter` says.
    fn named(letter: usize, life: f64) -> Bar {
        let width = 975;
        let strip: Vec<u8> = (0..60)
            .flat_map(|_| {
                (0..width).flat_map(move |x| {
                    let at = x as f64 / width as f64;
                    let [r, g, b] = if (0.38..0.62).contains(&at) && x % letter < letter / 3 {
                        NAME_GOLD
                    } else if at < life {
                        RED
                    } else {
                        BLACK
                    };
                    [r, g, b, 255]
                })
            })
            .collect();
        bar_in(width, &strip).expect("a bar")
    }

    #[test]
    fn a_name_is_known_again_whatever_is_behind_it() {
        let whole = named(23, 1.0);
        for life in [0.6, 0.45, 0.1] {
            assert!(named(23, life).name.like(&whole.name), "{life}");
            assert!(!named(31, life).name.like(&whole.name), "{life}");
        }
        let picture = whole.name.picture();
        assert_eq!(picture.len() % (whole.name.width * 4), 0);
        // Black letters on white.
        let is = |v: u8| picture.as_chunks::<4>().0.iter().any(|p| p[0] == v);
        assert!(is(255) && picture.iter().any(|v| *v < 80));
    }

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|l| (*l).to_owned()).collect()
    }

    /// The lists and bars of paused videos (2026-12-26 to 28).
    #[test]
    fn the_list_names_the_maps_boss() {
        let list = lines(&[
            "410,999",
            "MAP OBJECTIVES",
            "+ Defeat Hask, the Fallen Son",
            "MAP CONTENT",
            "Hilda's Hunting",
            "Defeat the third Great Beast",
        ]);
        let boss = boss_named(&list);
        assert_eq!(boss.as_deref(), Some("HASKTHEFALLENSON"));
        let whose = |name| whose(name, boss.as_deref());
        assert_eq!(whose("HASK, THE FALLEN SON"), Who::Boss);
        assert_eq!(whose("HASI<, THE FAIIEN SON"), Who::Boss, "misread");
        assert_eq!(whose("DRUSIAN THE ARTILLERIST"), Who::Other);
        assert_eq!(whose("GOZEN, REBELLIOUS RUSTLORD"), Who::Other);
        assert_eq!(whose(""), Who::Unknown);
        assert_eq!(super::whose("HASK, THE FALLEN SON", None), Who::Unknown);

        // Two bosses in one line, or in two.
        let two = lines(&["Map Objectives", "Defeat Ulfa and", "Brakka, Twins of Ash"]);
        let boss = boss_named(&two);
        assert_eq!(super::whose("BRAKKA", boss.as_deref()), Who::Boss);
        // Nothing to be named: done, cut off, or a quest's words alone.
        for list in [
            &["Map Objectives", "Map Completed", "Map Content"][..],
            &["Map Objectives"],
            &[
                "Map Objectives",
                "Map Content",
                "Defeat the third Great Beast",
            ],
            &["Defeat the Arbiter of Divinity"],
            &[],
        ] {
            assert_eq!(boss_named(&lines(list)), None, "{list:?}");
        }
    }

    /// Ches's screenshot of 2026-12-28: the boss died before enough rares.
    #[test]
    fn rares_left_to_kill_mean_the_boss_is_dead() {
        for list in [
            &["MAP OBJECTIVES", "+ Kill all Rare Monsters", "MAP CONTENT"][..],
            &["Map Objectives", "Ki11 all Rare Monsters"],
            &["Map Objectives", "Map Completed"],
        ] {
            assert!(boss_dead(&lines(list)), "{list:?}");
        }
        for list in [
            &["Map Objectives", "Defeat Precursor Separator"][..],
            // Both asked for: the boss is still to come.
            &["Map Objectives", "Defeat Hask", "Kill all Rare Monsters"],
            // A quest's words, not the map's.
            &["Map Objectives", "Map Content", "Kill all Rare Monsters"],
            &["Kill all Rare Monsters"],
            &[],
        ] {
            assert!(!boss_dead(&lines(list)), "{list:?}");
        }
    }

    /// Looks a quarter of a second apart, from the first on.
    struct Looks {
        watch: Watch,
        from: Instant,
        n: u32,
    }

    impl Looks {
        fn new() -> Looks {
            Looks {
                watch: Watch::default(),
                from: Instant::now(),
                n: 0,
            }
        }

        fn now(&self) -> Instant {
            self.from + Duration::from_millis(250) * self.n
        }

        /// The seconds from the first look to `at`.
        fn s(&self, at: Instant) -> f64 {
            at.duration_since(self.from).as_secs_f64()
        }

        /// `times` looks at `life`; what the last that said anything said.
        fn see(&mut self, times: u32, life: Option<f64>) -> Option<Seen> {
            let mut said = None;
            for _ in 0..times {
                said = self.watch.look(self.now(), life).or(said);
                self.n += 1;
            }
            said
        }
    }

    impl Looks {
        /// As [`Looks::see`], of the bar named by `letter`.
        fn meet(&mut self, times: u32, letter: usize, who: Who, life: f64) -> Option<Seen> {
            let bar = named(letter, life);
            let mut said = None;
            for _ in 0..times {
                said = self.watch.see(self.now(), Some((&bar, who))).or(said);
                self.n += 1;
            }
            said
        }
    }

    /// Ches, 2026-12-28: a rogue exile's clock ran on into the map's boss.
    #[test]
    fn another_uniques_fight_ends_where_the_bosss_begins() {
        for exile in [Who::Other, Who::Unknown] {
            let mut l = Looks::new();
            l.meet(2, 31, exile, 1.0);
            assert!(matches!(l.meet(8, 31, exile, 0.5), Some(Seen::Start(_))));
            assert_eq!(l.watch.quiet(l.now()), exile == Who::Other);
            l.see(12, None);
            // The boss, already hit when it's first seen.
            assert_eq!(l.meet(1, 23, Who::Boss, 0.9), Some(Seen::Over));
            let Some(Seen::Start(start)) = l.meet(4, 23, Who::Boss, 0.6) else {
                panic!("a clock of its own");
            };
            assert_eq!(l.s(start), 22.0 * 0.25);
            assert!(!l.watch.quiet(l.now()));
            l.see(1, None);
            assert!(l.watch.completed(l.now()).is_some());
        }
    }

    #[test]
    fn the_bosss_fight_goes_on_behind_anothers_bar() {
        let mut l = Looks::new();
        l.meet(2, 23, Who::Boss, 1.0);
        let Some(Seen::Start(_)) = l.meet(4, 23, Who::Boss, 0.8) else {
            panic!("the first hit");
        };
        // An exile joins in, whole, for longer than two bosses take turns.
        assert_eq!(l.meet(16, 31, Who::Other, 1.0), None);
        assert_eq!(l.meet(4, 23, Who::Boss, 0.3), None);
        // A second boss of the map: still one fight.
        l.see(12, None);
        assert_eq!(l.meet(4, 40, Who::Boss, 1.0), None);
        assert_eq!(l.meet(4, 40, Who::Boss, 0.2), None);
        l.see(1, None);
        let died = l.watch.completed(l.now()).unwrap();
        assert_eq!(l.s(died), 45.5 * 0.25);
    }

    /// Nothing is left running after somebody else's death.
    #[test]
    fn a_clock_nobody_confirms_is_hidden_soon() {
        let mut l = Looks::new();
        l.meet(2, 31, Who::Unknown, 1.0);
        l.meet(4, 31, Who::Unknown, 0.5);
        assert!(!l.watch.quiet(l.now()), "it may be the boss");
        l.see(22, None);
        assert!(l.watch.quiet(l.now()));
        assert!(l.watch.wants_list(l.now()), "it can still count");
        let mut l = Looks::new();
        l.meet(2, 31, Who::Other, 1.0);
        l.meet(4, 31, Who::Other, 0.5);
        l.see(8, None);
        assert!(l.watch.wants_list(l.now()), "names can be misread");
        l.see(16, None);
        assert_eq!(l.watch.completed(l.now()), None, "another's death");
    }

    #[test]
    fn a_fight_runs_from_the_first_hit_to_the_bar_going() {
        let mut l = Looks::new();
        // Ten seconds of talk at full life.
        assert_eq!(l.see(40, Some(1.0)), None);
        let Some(Seen::Start(start)) = l.see(1, Some(0.95)) else {
            panic!("the first hit");
        };
        // Between the look at 9.75 s and the one at 10 s.
        assert_eq!(l.s(start), 9.875);
        assert!(!l.watch.wants_notice(l.now()), "it's still up");
        assert_eq!(l.see(19, Some(0.4)), None);
        assert_eq!(l.see(2, None), None);
        assert!(l.watch.wants_notice(l.now()));
        let died = l.watch.completed(l.now()).unwrap();
        assert_eq!(died.duration_since(start), Duration::from_secs(5));
        assert_eq!(l.watch.completed(l.now()), None, "once");
    }

    #[test]
    fn a_unique_that_is_not_the_maps_boss_counts_for_nothing() {
        let mut l = Looks::new();
        l.see(4, Some(1.0));
        assert!(matches!(l.see(4, Some(0.5)), Some(Seen::Start(_))));
        // Dead, and no notice. The map's boss next, met full.
        l.see(12, None);
        assert_eq!(l.see(2, Some(1.0)), Some(Seen::Over));
        assert!(matches!(l.see(4, Some(0.5)), Some(Seen::Start(_))));
        l.see(1, None);
        assert!(l.watch.completed(l.now()).is_some());
        // Or none after it.
        l.see(4, Some(1.0));
        l.see(4, Some(0.5));
        assert_eq!(l.see(119, None), None);
        assert!(!l.watch.wants_notice(l.now()), "too late for a notice");
        assert_eq!(l.see(4, None), Some(Seen::Over));
    }

    /// The list stays, so it can tell late; not once the fight is let go.
    #[test]
    fn the_list_can_tell_after_the_notice_is_gone() {
        let mut l = Looks::new();
        l.see(2, Some(1.0));
        l.see(4, Some(0.5));
        assert!(!l.watch.wants_list(l.now()), "its bar is still up");
        l.see(60, None);
        assert!(!l.watch.wants_notice(l.now()) && l.watch.wants_list(l.now()));
        let died = l.watch.completed(l.now()).unwrap();
        assert_eq!(l.s(died), 1.375, "when the bar went, not when it was read");
        l.see(2, Some(1.0));
        l.see(4, Some(0.5));
        l.see(130, None);
        assert!(!l.watch.wants_list(l.now()));
        assert_eq!(l.watch.completed(l.now()), None);
    }

    #[test]
    fn a_bar_hidden_for_a_while_is_the_same_fight() {
        let mut l = Looks::new();
        l.see(2, Some(1.0));
        let Some(Seen::Start(start)) = l.see(2, Some(0.6)) else {
            panic!("the first hit");
        };
        // Hidden between two phases, then back as it was.
        assert_eq!(l.see(40, None), None);
        assert_eq!(l.see(8, Some(0.5)), None);
        // Two bosses taking turns: the other's still full.
        assert_eq!(l.see(1, Some(1.0)), None);
        assert_eq!(l.see(4, Some(0.1)), None);
        l.see(1, None);
        let died = l.watch.completed(l.now()).unwrap();
        // 4 looks, 40, 8, 1 and 4: the last at 14 s, gone by 14.25 s.
        assert_eq!(l.s(died), 14.125);
        assert_eq!(l.s(start), 0.375);
    }

    #[test]
    fn a_boss_already_hit_takes_two_looks() {
        let mut l = Looks::new();
        assert_eq!(l.see(1, Some(0.8)), None);
        assert_eq!(l.see(1, None), None, "one look could be anything");
        assert_eq!(l.see(1, Some(0.8)), None);
        let Some(Seen::Start(start)) = l.see(1, Some(0.7)) else {
            panic!("two in a row");
        };
        assert_eq!(l.s(start), 0.5);
        l.watch.reset();
        l.see(1, None);
        assert_eq!(l.watch.completed(l.now()), None);
    }

    #[test]
    fn a_fight_timed_by_hand_is_left_alone() {
        let mut l = Looks::new();
        l.see(2, Some(1.0));
        l.watch.skip(l.now());
        // Its bar is still up after the press at the kill, and flickers.
        assert_eq!(l.see(8, Some(0.2)), None);
        assert_eq!(l.see(3, None), None);
        assert_eq!(l.see(4, Some(0.1)), None);
        assert_eq!(l.see(12, None), None);
        assert_eq!(l.watch.completed(l.now()), None);
        // The next boss is its own again.
        l.see(2, Some(1.0));
        assert!(matches!(l.see(1, Some(0.9)), Some(Seen::Start(_))));
    }

    /// Only talked to and left: nothing ever ran.
    #[test]
    fn a_full_bar_that_goes_is_no_fight() {
        let mut l = Looks::new();
        assert_eq!(l.see(10, Some(1.0)), None);
        assert_eq!(l.see(20, None), None);
        assert_eq!(l.watch.completed(l.now()), None);
        // Out of sight for a moment, and hit by then.
        l.see(1, Some(1.0));
        l.see(2, None);
        assert!(matches!(l.see(1, Some(0.9)), Some(Seen::Start(_))));
    }
}
