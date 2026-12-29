//! Where the rows of the game's Runeshape Combinations page are, found in its
//! picture by the names' own ink: [`rows`].
//!
//! Why not leave that to Windows' text reading, as at first: it guesses how
//! far a picture is tilted from everything on it. On a page of two rows the
//! drawings on the empty parchment below outweighed the words, and it turned
//! the picture by 13 degrees before reading it: "1x Vorana's Saga" became
//! "lx Vorana's", which has no price, and the prices stood where the names
//! would have been on the turned page (Ches, 2026-12-29). So the app finds
//! the rows, shows Windows their names and nothing else, and puts the prices
//! by the rows, wherever Windows says the words were.
//!
//! What a row looks like, measured on Ches's 3840x2160 screenshots:
//! - every name ends at the same place, in black, on parchment lighter than
//!   the page;
//! - up to five runes stand in a line before the name, in frames of a fixed
//!   size at fixed places. Six runes have a line of their own above it.
//!
//! All of it is a part of the screen's height ([`Scale`]), as in
//! [`crate::rune_page`].

use crate::boss_watch::Spot;
use crate::rune_page::list_spot;

/// A name's last letters are here, from left to right, in a 4K screen's
/// pixels. Wide enough for a letter of any shape, and right of every rune.
const LAST_LETTERS: [f64; 2] = [1000.0, 1076.0];
/// Parchment that is beside, under and between any name's last words.
const PARCHMENT: [f64; 2] = [900.0, 1072.0];
/// How high the last letters are together: an "n" alone, or "ga" with an
/// apostrophe's height above. A row's dark edge is a pixel or three.
const LETTERS_HIGH: [f64; 2] = [14.0, 60.0];
/// A name with all its strokes, up and down from the middle of its last
/// letters.
const HALF_LINE: f64 = 30.0;
/// The middle of a capital, below the top of a name.
const HALF_CAPITAL: f64 = 13.0;
/// The runes' frames, whose places are the same in every row: the first one's
/// left and right edge, and the step to the next. Those before the third are
/// left of the part that is read.
const FRAME: [f64; 2] = [112.0, 181.0];
const FRAME_STEP: f64 = 81.0;
/// How far a frame's edge may be from there, a dearer rune's being larger.
const FRAME_SLACK: f64 = 7.0;
/// Half the height a frame has at least.
const HALF_FRAME: f64 = 33.0;
/// How much of its edge has to be darker than what is beside it. A letter
/// that happens to be there reached half.
const EDGE: f32 = 0.6;

/// One row, in the pixels of the picture it was found in ([`list_spot`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// Its name, with the parchment around it and no rune.
    pub name: Spot,
    /// How far down the name's middle is: a capital's, so that it doesn't
    /// depend on which letters go below the line.
    pub middle: f32,
}

/// How dark an edge is at most, as a share of what is beside it: darker than
/// the parchment's own streaks.
const BESIDE: f32 = 0.9;
/// The same where the parchment came out pure white, as on a bright (HDR)
/// picture: there a brown edge is little darker, but no streak is left.
const BESIDE_WHITE: f32 = 0.96;

/// 4K pixels to those of a screen this high.
#[derive(Clone, Copy)]
struct Scale(f64);

impl Scale {
    fn px(self, v: f64) -> i32 {
        (v * self.0).round() as i32
    }
}

/// The picture in grey, read outside itself as nothing.
struct Grey {
    width: usize,
    lights: Vec<u8>,
}

impl Grey {
    fn new(width: usize, rgba: &[u8]) -> Self {
        let light = |&[r, g, b, _]: &[u8; 4]| {
            ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000) as u8
        };
        Self {
            width,
            lights: rgba.as_chunks::<4>().0.iter().map(light).collect(),
        }
    }

    fn height(&self) -> i32 {
        (self.lights.len() / self.width.max(1)) as i32
    }

    /// The pixels of a line from `x0` up to `x1`, as far as there are any.
    fn line(&self, y: i32, x0: i32, x1: i32) -> &[u8] {
        if y < 0 || y >= self.height() {
            return &[];
        }
        let x = |x: i32| (x.max(0) as usize).min(self.width);
        let start = y as usize * self.width;
        &self.lights[start + x(x0)..start + x(x1).max(x(x0))]
    }
}

/// The light a fifth of these are lighter than: the parchment's, whatever is
/// written on it.
fn parchment(line: &[u8]) -> f32 {
    let mut sorted = line.to_vec();
    sorted.sort_unstable();
    sorted
        .get(sorted.len() * 4 / 5)
        .copied()
        .map_or(0.0, f32::from)
}

/// Whether a pixel is ink on parchment this light. A share of it, not so much
/// darker: the same on a screen of any brightness.
fn is_ink(v: u8, parchment: f32) -> bool {
    f32::from(v) < parchment * 0.5
}

/// The rows of the page, top to bottom, in the picture (RGBA, `width` pixels
/// across) of [`list_spot`] of a screen `height` pixels high. One cut off by
/// the list's edge isn't there: its name can't be read.
pub fn rows(width: usize, rgba: &[u8], height: i32) -> Vec<Row> {
    let scale = Scale(f64::from(height) / 2160.0);
    let left = list_spot(height).x;
    let at = |v: f64| scale.px(v) - left;
    let grey = Grey::new(width, rgba);
    let paper: Vec<f32> = (0..grey.height())
        .map(|y| parchment(grey.line(y, at(PARCHMENT[0]), at(PARCHMENT[1]))))
        .collect();
    // Whether a line of pixels goes through somebody's last letters. One
    // dark pixel is a speck on a large screen.
    let least = scale.px(2.0).max(1) as usize;
    let written = |y: i32| {
        let line = grey.line(y, at(LAST_LETTERS[0]), at(LAST_LETTERS[1]));
        let ink = line.iter().filter(|v| is_ink(**v, paper[y as usize]));
        ink.count() >= least
    };
    let mut found = Vec::new();
    let mut letters: Option<[i32; 2]> = None;
    // One past the end, for a name that ends with the picture.
    for y in 0..=grey.height() {
        if y < grey.height() && written(y) {
            letters.get_or_insert([y, y])[1] = y;
            continue;
        }
        // The dot of an "i" is a few pixels above it.
        let done = |[_, last]: &[i32; 2]| y == grey.height() || y - last > scale.px(8.0);
        if let Some([first, last]) = letters.take_if(|l| done(l)) {
            let high = scale.px(LETTERS_HIGH[0])..=scale.px(LETTERS_HIGH[1]);
            if high.contains(&(last + 1 - first)) {
                found.extend(row(&grey, &paper, (first + last + 1) / 2, scale, left));
            }
        }
    }
    found
}

/// The row whose last letters have their middle at `y`.
fn row(grey: &Grey, paper: &[f32], y: i32, scale: Scale, left: i32) -> Option<Row> {
    let at = |v: f64| scale.px(v) - left;
    let half = scale.px(HALF_LINE);
    if y < half || y + half > grey.height() {
        return None;
    }
    // Only the row's own parchment: its dark edge just below would be read as
    // a stroke.
    let around: Vec<u8> = (y - half..y + half)
        .flat_map(|y| grey.line(y, at(PARCHMENT[0]), at(PARCHMENT[1])).to_vec())
        .collect();
    let light = parchment(&around);
    let light_there = |y: &i32| paper[*y as usize] > light * 0.75;
    let top = (y - half..y).rev().take_while(light_there).last()?;
    let bottom = (y..y + half).take_while(light_there).last()? + 1;
    let start = after_runes(grey, y, scale, left);
    let end = at(1084.0);
    // The first line with ink in it, over the whole name: its last letters
    // may all be small ones.
    let least = scale.px(2.0).max(1) as usize;
    let first = (top..bottom).find(|y| {
        let ink = grey.line(*y, start, at(LAST_LETTERS[1])).iter();
        ink.filter(|v| is_ink(**v, light)).count() >= least
    })?;
    Some(Row {
        name: Spot {
            x: start,
            y: top,
            width: end - start,
            height: bottom - top,
        },
        middle: first as f32 + (HALF_CAPITAL * scale.0) as f32,
    })
}

/// Where a name can begin: after the last rune in line with it, which is the
/// start of the picture in a tall row.
fn after_runes(grey: &Grey, y: i32, scale: Scale, left: i32) -> i32 {
    let mut start = 0;
    for rune in 2..5 {
        let edge = |v: f64| scale.px(v + FRAME_STEP * f64::from(rune)) - left;
        let [from, to] = FRAME.map(edge);
        if !(is_edge(grey, from, y, scale) && is_edge(grey, to, y, scale)) {
            break;
        }
        start = to + scale.px(FRAME_SLACK).max(1);
    }
    start
}

/// Whether a frame's edge is about `x` in the row at `y`: a line from top to
/// bottom, darker than what is on both sides of it.
fn is_edge(grey: &Grey, x: i32, y: i32, scale: Scale) -> bool {
    let half = scale.px(HALF_FRAME);
    let beside = scale.px(8.0).max(3);
    let lightest = |line: &[u8]| line.iter().copied().max().map_or(0.0, f32::from);
    let slack = scale.px(FRAME_SLACK);
    (x - slack..=x + slack).any(|x| {
        let darker = (y - half..y + half).filter(|y| {
            let here = lightest(grey.line(*y, x, x + 1));
            let least = lightest(grey.line(*y, x - beside, x - 1)).min(lightest(grey.line(
                *y,
                x + 2,
                x + beside + 1,
            )));
            let share = if least > 250.0 { BESIDE_WHITE } else { BESIDE };
            here < least * share
        });
        darker.count() as f32 >= EDGE * 2.0 * half as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture's pixels in grey, and its width.
    fn fixture(name: &str) -> (usize, Vec<f32>) {
        let file = format!(
            "{}/../../fixtures/rune_page/{name}-4k.png",
            env!("CARGO_MANIFEST_DIR")
        );
        let file = std::io::BufReader::new(std::fs::File::open(file).unwrap());
        let mut png = png::Decoder::new(file).read_info().unwrap();
        let mut rgb = vec![0; png.output_buffer_size().unwrap()];
        let info = png.next_frame(&mut rgb).unwrap();
        let grey = |p: &[u8; 3]| p.iter().map(|v| f32::from(*v)).sum::<f32>() / 765.0;
        let lights = rgb.as_chunks::<3>().0.iter().map(grey).collect();
        (info.width as usize, lights)
    }

    /// [`list_spot`] of it on a screen `height` pixels high, `gain` times as
    /// light: its width and pixels.
    fn list((across, page): &(usize, Vec<f32>), height: i32, gain: f32) -> (usize, Vec<u8>) {
        let spot = list_spot(height);
        let step = 2160.0 / f64::from(height);
        // The 4K pixels a smaller screen's one stands for.
        let range = |v: i32| {
            let from = (f64::from(v) * step) as usize;
            from..((f64::from(v + 1) * step) as usize).max(from + 1)
        };
        let mut rgba = Vec::with_capacity((spot.width * spot.height * 4) as usize);
        for y in spot.y..spot.y + spot.height {
            for x in spot.x..spot.x + spot.width {
                let (mut sum, mut n) = (0.0, 0.0f32);
                for y in range(y) {
                    for x in range(x).filter(|x| x < across) {
                        sum += page.get(y * across + x).copied().unwrap_or(0.0);
                        n += 1.0;
                    }
                }
                // About how a screen's light goes with a picture's numbers.
                let v = (sum / n.max(1.0)).powf(2.2) * gain;
                let v = (v.min(1.0).powf(1.0 / 2.2) * 255.0) as u8;
                rgba.extend([v, v, v, 255]);
            }
        }
        (spot.width as usize, rgba)
    }

    /// A short row, by its number of runes, and one of six.
    const SHORT: f64 = 95.0;
    const TALL: f64 = 162.0;

    /// Every kind of row, alone and mixed, with the mouse on it and not, at
    /// every size and brightness: each is found, its name is level with it,
    /// and no rune is left in the part to read.
    #[test]
    fn every_row_is_found_where_it_is() {
        // Each page's rows, by how many runes they have.
        let pages: [(&str, &[i32]); 10] = [
            ("one", &[3]),
            ("two", &[6, 6]),
            ("tall", &[6, 6]),
            ("long", &[6]),
            ("long-page", &[6]),
            ("sagas", &[6; 4]),
            ("ten", &[3; 10]),
            ("five", &[5, 5, 4, 4, 4, 4, 4, 4]),
            ("five-hover", &[5, 5, 4, 4, 4, 4, 4, 4]),
            ("mixed", &[3, 6, 5, 6, 4, 6, 5]),
        ];
        let mut wrong = Vec::new();
        for (name, runes) in pages {
            let page = fixture(name);
            for height in [2160, 1440, 1080] {
                for gain in [0.5, 1.0, 2.0, 3.0] {
                    let (width, rgba) = list(&page, height, gain);
                    let found = rows(width, &rgba, height);
                    let px = f64::from(height) / 2160.0;
                    let spot = list_spot(height);
                    let mut top = 304.0;
                    let want: Vec<(f64, f64)> = runes
                        .iter()
                        .map(|&runes| {
                            let tall = runes == 6;
                            let middle = top + if tall { 113.0 } else { 40.0 };
                            top += if tall { TALL } else { SHORT };
                            let start = if tall || runes < 3 {
                                f64::from(spot.x) / px
                            } else {
                                181.0 + 81.0 * f64::from(runes - 1)
                            };
                            (middle, start)
                        })
                        .collect();
                    let seen: Vec<(f64, f64)> = found
                        .iter()
                        .map(|r| {
                            (
                                (f64::from(r.middle) + f64::from(spot.y)) / px,
                                f64::from(r.name.x + spot.x) / px,
                            )
                        })
                        .collect();
                    let same = seen.len() == want.len()
                        && seen.iter().zip(&want).all(|(s, w)| {
                            (s.0 - w.0).abs() < 6.0 && (0.0..11.0).contains(&(s.1 - w.1))
                        });
                    if !same {
                        wrong.push(format!(
                            "{name}, {height}, {gain}: {seen:.0?}, not {want:.0?}"
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn nothing_is_found_where_no_page_is() {
        let height = 1080;
        let spot = list_spot(height);
        let (width, pixels) = (spot.width as usize, (spot.width * spot.height) as usize);
        assert_eq!(rows(width, &vec![90; pixels * 4], height), []);
        assert_eq!(rows(width, &vec![0; pixels * 4], height), []);
        assert_eq!(rows(width, &[], height), []);
        assert_eq!(rows(0, &[], height), []);
    }
}
