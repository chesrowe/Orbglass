//! Where the small life and mana bar over the player's own character is on
//! the screen, so that the skills that are ready can sit on it (Ches,
//! 2026-12-29: "I find myself focusing my eyes on my character more than
//! anything because of those bars").
//!
//! The game keeps the character in the middle of its camera, so the bar has a
//! usual place: pixel for pixel the same in two of Ches's screenshots of
//! different maps, one with a page open at the left. In two minutes of play
//! recorded there it was at home for most looks, but fights threw it aside
//! for a third of a second at a time, by up to 206 pixels, and now and then
//! it shook up and down by 15. So [`find`] looks for it round its home, and
//! [`Rest`] says where the icons go: still through a shake, and along with it
//! on anything more, as icons left behind would belong to nothing.
//!
//! What it is known by is what no other bar near the character has: a life
//! bar right over a mana bar, in frames of just that size. A monster's, a
//! minion's and a boss's have no mana bar under them. Colours are only
//! compared with each other, never with fixed ones, as a picture of the
//! screen is much lighter with HDR on.
//!
//! The pictures are taken by the app (`gui/skill_flash.rs` there); here is
//! only what they mean.

use std::time::{Duration, Instant};

use crate::boss_watch::Spot;

// Measured on Ches's 3840x2160 screen (2026-12-29), as parts of its height:
// by that the game sizes all of its interface (`boss_watch`).

const H: f64 = 2160.0;
/// The whole bar, both frames included.
const WIDTH: f64 = 172.0 / H;
const HEIGHT: f64 = 31.0 / H;
/// Its usual top. Its middle is the screen's.
const TOP: f64 = 722.0 / H;
/// Rows from the bar's top: the middle of the life, the frame between the two
/// bars, the middle of the mana, and the frame at the bottom.
const LIFE: f64 = 8.0 / H;
const BETWEEN: f64 = 16.0 / H;
const MANA: f64 = 22.0 / H;
/// The frame there is two rows, 28 and 29. Read a row too low, the bar fitted
/// only a little too high, where a bright flash shines through the line
/// between the bars (8 looks of 1,530 in recorded play).
const BOTTOM: f64 = 28.0 / H;
/// Where the colours begin, from the bar's left.
const INSIDE: f64 = 3.0 / H;

/// How far from its usual place the bar is looked for, across and down.
/// The farthest it was seen: 206 and 95.
const REACH: (f64, f64) = (230.0 / H, 110.0 / H);

/// The part of a screen of this size to look for the bar in.
pub fn search_spot(width: i32, height: i32) -> Spot {
    let usual = usual(width, height);
    let h = f64::from(height);
    let (across, down) = ((REACH.0 * h) as i32, (REACH.1 * h) as i32);
    Spot {
        x: usual.x - across,
        y: usual.y - down,
        width: usual.width + 2 * across,
        height: usual.height + 2 * down,
    }
}

/// The row its last line is looked for in, and how many it has. The first row
/// wholly past the mana: on a small screen the nearest one is still blue.
fn bottom_and_height(height: i32) -> (usize, usize) {
    let h = f64::from(height);
    let bottom = (BOTTOM * h - 0.01).ceil() as usize;
    (bottom, ((HEIGHT * h).round() as usize).max(bottom + 1))
}

/// Where the bar is while nothing moves it.
pub fn usual(width: i32, height: i32) -> Spot {
    let h = f64::from(height);
    let wide = (WIDTH * h).round() as i32;
    Spot {
        x: (width - wide) / 2,
        y: (TOP * h).round() as i32,
        width: wide,
        height: bottom_and_height(height).1 as i32,
    }
}

/// A frame is at most this light beside the life it goes round.
const FRAME: f32 = 0.6;
/// How much of a frame's line has to be so dark: a spell can cross it.
const LINE: f32 = 0.8;

/// The bar in a picture of [`search_spot`] on a screen `height` pixels high:
/// its place in that picture. Of several, the one nearest `near`, the bar's
/// last place: another player's bar looks the same.
pub fn find(height: i32, width: usize, rgba: &[u8], near: (i32, i32)) -> Option<Spot> {
    let h = f64::from(height);
    let rows = rgba.len() / 4 / width.max(1);
    let px = |part: f64| (part * h).round() as usize;
    let (bottom, high) = bottom_and_height(height);
    let wide = px(WIDTH);
    // Under this its lines are too thin to be told apart.
    if width < wide || rows < high || high < 8 {
        return None;
    }
    let at = |x: usize, y: usize| -> [f32; 3] {
        let p = (y * width + x) * 4;
        [rgba[p], rgba[p + 1], rgba[p + 2]].map(f32::from)
    };
    let light = |[r, g, b]: [f32; 3]| 0.3 * r + 0.59 * g + 0.11 * b;
    let green = |[r, g, b]: [f32; 3]| g > 60.0 && g > 1.25 * r && g > 1.15 * b;
    let blue = |[r, g, b]: [f32; 3]| b > 60.0 && b > 1.25 * g && b > 1.6 * r;
    let mut fits: Vec<(i32, i32)> = Vec::new();
    // How many of the fits have mana to be seen.
    let mut full = 0;
    for y in 0..=rows - high {
        for x in 0..=width - wide {
            // Both begin at the left however little of them is left, so only
            // their first bit is asked for. The cheapest question first: it
            // leaves next to nothing for the rest.
            let first = x + px(INSIDE) + 1;
            let life = at(first, y + px(LIFE));
            if !green(life) {
                continue;
            }
            let frame = |v: [f32; 3]| light(v) < FRAME * light(life);
            let mana = at(first, y + px(MANA));
            if !(blue(mana) || frame(mana)) {
                continue;
            }
            // The left end: frame outside of the colour, on both bars.
            if !(frame(at(x + px(INSIDE) / 3, y + px(LIFE)))
                && frame(at(x + px(INSIDE) / 3, y + px(MANA))))
            {
                continue;
            }
            // The frames' lines go all the way, life or not. The top one
            // isn't asked for: the icons sit right on it.
            let line = |row: usize| {
                let dark = (x..x + wide).filter(|x| frame(at(*x, row))).count();
                dark as f32 >= LINE * wide as f32
            };
            if !(line(y + px(BETWEEN)) && line(y + bottom)) {
                continue;
            }
            // Moss over dark ground can pass for a bar out of mana, and did in
            // recorded play. So such a one counts only while there is none
            // with mana: then something covers the bar's end, or it is out.
            if blue(mana) && full == 0 {
                fits.clear();
            } else if !blue(mana) && full > 0 {
                continue;
            }
            full += usize::from(blue(mana));
            fits.push((x as i32, y as i32));
        }
    }
    let far = |(x, y): (i32, i32)| (x - near.0).abs() + (y - near.1).abs();
    let nearest = fits.iter().copied().min_by_key(|at| far(*at))?;
    // The lines are a few pixels thick, so a bar fits in a few places next to
    // each other. Their middle is the same at every look, whatever `near` is.
    let close = high as i32 / 4;
    fits.retain(|(x, y)| (x - nearest.0).abs() <= close && (y - nearest.1).abs() <= close);
    let middle = |of: fn(&(i32, i32)) -> i32| {
        let sum: i32 = fits.iter().map(of).sum();
        (f64::from(sum) / fits.len() as f64).round() as i32
    };
    Some(Spot {
        x: middle(|at| at.0),
        y: middle(|at| at.1),
        width: wide as i32,
        height: high as i32,
    })
}

/// Moves this small, across and down, leave the icons where they are: the
/// screen shakes the bar up and down, not sideways.
const SMALL: (f64, f64) = (4.0 / H, 16.0 / H);
/// How long the bar has to be in one place to be at rest there.
const RESTS: Duration = Duration::from_millis(300);
/// How long the icons stay without the bar: a flash hides it for a look or
/// two, a menu for longer.
const LOST: Duration = Duration::from_millis(250);

/// Where the icons take the bar to be, from look to look.
#[derive(Debug, Default)]
pub struct Rest {
    at: Option<(i32, i32)>,
    /// Whether it is on the move: then every look counts, however small the
    /// step.
    moving: bool,
    /// Where it was last seen to stay, and since when.
    still: Option<((i32, i32), Instant)>,
    seen: Option<Instant>,
}

impl Rest {
    /// A look at `now` on a screen `height` pixels high, with the bar's top
    /// left corner there; none if it wasn't found.
    pub fn look(
        &mut self,
        now: Instant,
        height: i32,
        found: Option<(i32, i32)>,
    ) -> Option<(i32, i32)> {
        let Some(at) = found else {
            let lost = |seen| now.saturating_duration_since(seen) >= LOST;
            if self.seen.is_none_or(lost) {
                *self = Rest::default();
            }
            return self.at;
        };
        self.seen = Some(now);
        let near = |to: (i32, i32), by: (i32, i32)| {
            (at.0 - to.0).abs() <= by.0 && (at.1 - to.1).abs() <= by.1
        };
        let since = match self.still {
            Some((place, since)) if near(place, (1, 1)) => since,
            _ => {
                self.still = Some((at, now));
                now
            }
        };
        let rests = now.saturating_duration_since(since) >= RESTS;
        let px = |part: f64| ((part * f64::from(height)).round() as i32).max(1);
        let small = (px(SMALL.0), px(SMALL.1));
        self.moving = !rests && (self.moving || self.at.is_some_and(|held| !near(held, small)));
        if self.moving || rests || self.at.is_none() {
            self.at = Some(at);
        }
        self.at
    }

    /// Whether the bar is on the move, and worth looking at more often.
    pub fn moving(&self) -> bool {
        self.moving
    }
}

/// The icons on the bar, in pixels: their side and the gap between two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub side: i32,
    pub gap: i32,
    /// Where the first one begins, from the bar's left; negative when the
    /// row is wider than the bar.
    pub left: i32,
    /// Where their top is, from the bar's top.
    pub top: i32,
}

/// How big an icon gets beside the bar's width: five of them are as wide as
/// it is. More make them smaller, down to [`SMALLEST`] of that, and then the
/// row wider than the bar.
const ICON: f64 = 32.0 / 172.0;
const GAP: f64 = 3.0 / 172.0;
const SMALLEST: f64 = 0.8;

/// `icons` of them on a bar this wide, over its middle and right on top of
/// it: the game's own marks are higher up.
pub fn row(icons: usize, bar_width: i32) -> Row {
    let wide = f64::from(bar_width);
    let n = icons.max(1) as f64;
    let gap = (GAP * wide).round().max(1.0);
    let most = ICON * wide;
    let side = ((wide + gap) / n - gap)
        .clamp(SMALLEST * most, most)
        .floor();
    let all = n * (side + gap) - gap;
    Row {
        side: side as i32,
        gap: gap as i32,
        left: ((wide - all) / 2.0).round() as i32,
        top: -(side + gap) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of Ches's own screenshots, the part round the bar, `by` times as
    /// big: a smaller screen's.
    fn picture(png: &[u8], by: f64) -> (usize, Vec<u8>) {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::ALPHA);
        let mut reader = decoder.read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        let (w, h) = (info.width as usize, info.height as usize);
        let to = |v: usize| (v as f64 * by) as usize;
        // Each new pixel is the average of the old ones it covers.
        let covers = |n: usize, all: usize| {
            let from = (n as f64 / by) as usize;
            from..(((n + 1) as f64 / by).ceil() as usize).min(all)
        };
        let mut small = Vec::new();
        for y in 0..to(h) {
            for x in 0..to(w) {
                for c in 0..4 {
                    let (mut sum, mut n) = (0, 0);
                    for y in covers(y, h) {
                        for x in covers(x, w) {
                            sum += u32::from(rgba[(y * w + x) * 4 + c]);
                            n += 1;
                        }
                    }
                    small.push((sum / n) as u8);
                }
            }
        }
        (to(w), small)
    }

    const DARK: &[u8] = include_bytes!("../../../fixtures/life_bar/dark.png");
    const LIGHT: &[u8] = include_bytes!("../../../fixtures/life_bar/light.png");

    #[test]
    fn the_bar_is_found_on_light_and_dark_ground_and_smaller_screens() {
        for png in [DARK, LIGHT] {
            for height in [2160, 1440, 1080] {
                let by = f64::from(height) / 2160.0;
                let (width, rgba) = picture(png, by);
                let found = find(height, width, &rgba, (0, 0)).unwrap();
                let near = |v: i32, at_4k: f64| (f64::from(v) - at_4k * by).abs() <= 1.0;
                assert!(near(found.x, 74.0) && near(found.y, 42.0), "{found:?}");
                assert!(near(found.width, 172.0), "{found:?}");
            }
        }
    }

    /// Where the fixtures were cut from says that the usual place is it.
    #[test]
    fn its_usual_place_is_where_the_screenshots_have_it() {
        let usual = usual(3838, 2158);
        assert!(
            (usual.x - 1833).abs() <= 1 && (usual.y - 721).abs() <= 1,
            "{usual:?}"
        );
        // By the height alone, on a wider screen too.
        let wide = super::usual(3440, 1440);
        assert!((wide.x + wide.width / 2 - 1720).abs() <= 1);
        let around = search_spot(3840, 2160);
        assert!(around.x < 1834 - 206 && around.y < 722 - 95);
    }

    #[test]
    fn a_bar_nearly_out_of_life_or_mana_is_still_the_bar() {
        let (width, whole) = picture(LIGHT, 1.0);
        // Rows of the life (44 on) and of the mana (60 on), emptied from some
        // way in.
        for (life, mana) in [(8, 160), (160, 0), (8, 0)] {
            let mut rgba = whole.clone();
            for (rows, left) in [(44..57, life), (60..70, mana)] {
                for y in rows {
                    for x in 77 + left..77 + 166 {
                        rgba[(y * width + x) * 4..][..3].copy_from_slice(&[18, 14, 14]);
                    }
                }
            }
            assert!(find(2160, width, &rgba, (0, 0)).is_some(), "{life} {mana}");
        }
    }

    /// Drawn with plain colours, as the stand-in game's test draws it.
    #[test]
    fn a_plain_bar_is_found_on_every_height_of_screen() {
        for height in (660..=2160).step_by(20) {
            let (around, bar) = (search_spot(height * 2, height), usual(height * 2, height));
            let (left, top) = (bar.x - around.x, bar.y - around.y);
            let mut rgba = Vec::new();
            for i in 0..around.width * around.height {
                let (x, y) = (i % around.width - left, i / around.width - top);
                let row = f64::from(y) * 2160.0 / f64::from(height);
                let on = (0..bar.width).contains(&x) && (0..bar.height).contains(&y);
                let inside = (1..bar.width - 1).contains(&x);
                rgba.extend(match row {
                    _ if !on => [160, 150, 132, 255],
                    2.0..14.0 if inside => [56, 161, 68, 255],
                    18.0..26.5 if inside => [32, 80, 184, 255],
                    _ => [38, 31, 29, 255],
                });
            }
            let found = find(height, around.width as usize, &rgba, (left, top));
            let near = |f: &Spot| (f.x - left).abs() <= 1 && (f.y - top).abs() <= 1;
            assert!(
                found.as_ref().is_some_and(near),
                "{height}: {found:?}, {left} {top}"
            );
        }
    }

    /// Seen in Ches's game: green over dark ground, nearer to where the bar was
    /// last than the bar is by now.
    #[test]
    fn a_bar_with_mana_goes_before_one_that_seems_out_of_it() {
        let (width, whole) = picture(LIGHT, 1.0);
        let row = |y: usize| y * width * 4;
        // The ground above, twice as high, with the bar's own rows copied in
        // over it and its mana gone.
        let mut rgba = whole[..row(38)].to_vec();
        rgba.extend_from_slice(&whole[row(38)..row(78)]);
        for y in 60..70 {
            for x in 76..245 {
                rgba[(y * width + x) * 4..][..3].copy_from_slice(&[24, 20, 18]);
            }
        }
        rgba.extend_from_slice(&whole);
        let found = find(2160, width, &rgba, (74, 42)).unwrap();
        assert!((found.y - 78 - 42).abs() <= 1, "{found:?}");
    }

    #[test]
    fn nothing_else_is_taken_for_it() {
        // The bar covered, as a menu does, and a monster's bar: no mana.
        let (width, whole) = picture(LIGHT, 1.0);
        for rows in [40..75, 57..75] {
            let mut rgba = whole.clone();
            for y in rows {
                for x in 70..250 {
                    rgba[(y * width + x) * 4..][..3].copy_from_slice(&[150, 140, 120]);
                }
            }
            assert_eq!(find(2160, width, &rgba, (74, 42)), None);
        }
        assert_eq!(find(2160, 0, &[], (0, 0)), None);
    }

    #[test]
    fn the_icons_stay_through_a_shake_and_follow_a_dodge() {
        let start = Instant::now();
        let mut rest = Rest::default();
        let mut look = |ms: u64, at| rest.look(start + Duration::from_millis(ms), 2160, at);
        let home = Some((1834, 722));
        assert_eq!(look(0, None), None, "not seen yet");
        for i in 0..20 {
            assert_eq!(look(i * 40, home), home);
        }
        // Shaking: up and down by 15.
        for (i, y) in [735, 712, 737, 707, 722].into_iter().enumerate() {
            assert_eq!(look(800 + i as u64 * 40, Some((1834, y))), home);
        }
        // Thrown aside, and back: every step of it, the last small ones too.
        for (i, x) in [1880, 1960, 2030, 1990, 1900, 1840, 1836, 1834]
            .into_iter()
            .enumerate()
        {
            let at = Some((x, 722));
            assert_eq!(look(1000 + i as u64 * 40, at), at);
        }
        // Not found for a look or two, then for good.
        assert_eq!(look(1400, None), home);
        assert_eq!(look(1440, home), home);
        assert_eq!(look(1500, None), home);
        assert_eq!(look(1700, None), None);
        // Come to rest a little off: there, once it is sure.
        assert_eq!(look(1800, home), home);
        let off = Some((1836, 730));
        assert_eq!(look(1840, off), home);
        assert_eq!(look(2200, off), off);
    }

    #[test]
    fn five_icons_are_as_wide_as_the_bar_and_more_get_smaller() {
        let five = row(5, 172);
        assert_eq!((five.side, five.left), (32, 0));
        assert_eq!(five.top, -35);
        // Fewer aren't bigger, and are over its middle.
        assert_eq!((row(1, 172).side, row(1, 172).left), (32, 70));
        let eight = row(8, 172);
        assert_eq!(eight.side, 25);
        assert_eq!(eight.left, -25, "as far over it on both sides");
        assert_eq!(row(5, 86).side, 15);
    }
}
