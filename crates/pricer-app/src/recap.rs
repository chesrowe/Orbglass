//! Takes the picture of the game's Death Summary and has Windows read the
//! text in it. What the words mean is `pricer_core::death`'s.
//!
//! The picture is of the screen, as any screenshot tool takes it: nothing
//! is read from the game itself, and nothing is sent to it.
//!
//! Windows' own text reading (`Windows.Media.Ocr`, there since Windows 10)
//! is used rather than a library of our own: it needs nothing downloaded,
//! works offline, and read every number of a real summary right at the
//! sizes 4K, 1440p and 1080p screens show (2026-12-26). Two things it does
//! badly are worked around here: small letters (the picture is enlarged)
//! and a digit standing alone, which it passes over (see [`count_hits`]).

use pricer_core::death::Area;
#[cfg(windows)]
use pricer_core::death::{self, Found, Recap, Text};

/// A picture: 8-bit RGBA.
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Picture {
    /// The part of it `area` covers, as far as it reaches.
    fn cut(&self, area: Area) -> Option<Picture> {
        let clamp = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
        let (x0, y0) = (clamp(area.x, self.width), clamp(area.y, self.height));
        let x1 = clamp((area.x + area.w).ceil(), self.width);
        let y1 = clamp((area.y + area.h).ceil(), self.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let row = |y: u32| {
            let at = |x: u32| (y as usize * self.width as usize + x as usize) * 4;
            &self.rgba[at(x0)..at(x1)]
        };
        Some(Picture {
            width: x1 - x0,
            height: y1 - y0,
            rgba: (y0..y1).flat_map(row).copied().collect(),
        })
    }

    /// The same picture `by` times as big (or small, under 1), smoothly:
    /// letters enlarged in blocks read worse than small ones.
    pub fn scaled(&self, by: f32) -> Picture {
        let to = |v: u32| ((v as f32 * by).round() as u32).max(1);
        // One direction at a time, turning the picture over in between.
        let wide = stretch(self, to(self.width));
        let tall = stretch(&turned(&wide), to(self.height));
        turned(&tall)
    }

    /// Dark letters on a light page made black on white, however bright the
    /// screen is. With HDR on, Windows gives a picture of the screen much
    /// lighter than it looks, its lightest parts cut off at white, and the
    /// thin "1" of the Runeshape page's "1x" was lost at some brightnesses
    /// (Ches, 2026-12-29). Only darkening it back read worse than leaving it.
    ///
    /// The page is more than half of such a picture and the letters far
    /// less, so the middle light, and a little over, is the page's own: it
    /// becomes white, with its stains, and the darkest becomes black.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn black_on_white(&self) -> Picture {
        let light = |&[r, g, b, _]: &[u8; 4]| {
            ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000) as u8
        };
        let lights: Vec<u8> = self.rgba.as_chunks::<4>().0.iter().map(light).collect();
        let mut count = [0usize; 256];
        for &v in &lights {
            count[usize::from(v)] += 1;
        }
        // The light that `percent` of the picture is no lighter than.
        let at = |percent: usize| {
            let mut so_far = 0;
            let reached = count.iter().position(|n| {
                so_far += n;
                so_far * 100 >= lights.len() * percent
            });
            reached.unwrap_or(0) as f32
        };
        let (black, white) = (at(2), at(60));
        let stretch = 255.0 / (white - black).max(1.0);
        let rgba = lights
            .iter()
            .flat_map(|&v| {
                let v = ((f32::from(v) - black) * stretch).round().clamp(0.0, 255.0) as u8;
                [v, v, v, 255]
            })
            .collect();
        Picture { rgba, ..*self }
    }

    /// Whether it shows nothing: one colour all over. That is what Windows
    /// gives for a game in exclusive fullscreen.
    pub fn is_blank(&self) -> bool {
        let first = self.rgba.first_chunk::<4>();
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| Some(p) == first)
    }
}

/// `p` with every row stretched to `width`, each new pixel weighing the old
/// ones it covers (or lies between) by how near they are.
fn stretch(p: &Picture, width: u32) -> Picture {
    let ratio = p.width as f32 / width as f32;
    let reach = ratio.max(1.0);
    // The same for every row, so worked out once.
    let weights: Vec<Vec<(usize, f32)>> = (0..width)
        .map(|x| {
            let centre = (x as f32 + 0.5) * ratio - 0.5;
            let from = (centre - reach).ceil().max(0.0) as u32;
            let to = ((centre + reach).floor() as u32).min(p.width - 1);
            let near: Vec<_> = (from..=to)
                .map(|i| (i as usize * 4, 1.0 - (i as f32 - centre).abs() / reach))
                .filter(|(_, w)| *w > 0.0)
                .collect();
            let all: f32 = near.iter().map(|(_, w)| w).sum();
            near.into_iter().map(|(i, w)| (i, w / all)).collect()
        })
        .collect();
    let mut rgba = Vec::with_capacity(width as usize * p.height as usize * 4);
    for row in p.rgba.chunks_exact(p.width as usize * 4) {
        for near in &weights {
            let mut sum = [0.0f32; 4];
            for (i, w) in near {
                for (s, v) in sum.iter_mut().zip(&row[*i..*i + 4]) {
                    *s += f32::from(*v) * w;
                }
            }
            rgba.extend(sum.map(|s| s.round() as u8));
        }
    }
    Picture {
        width,
        height: p.height,
        rgba,
    }
}

/// `p` with its rows and columns swapped.
fn turned(p: &Picture) -> Picture {
    let (w, h) = (p.width as usize, p.height as usize);
    let mut rgba = Vec::with_capacity(p.rgba.len());
    for x in 0..w {
        for y in 0..h {
            let at = (y * w + x) * 4;
            rgba.extend_from_slice(&p.rgba[at..at + 4]);
        }
    }
    Picture {
        width: p.height,
        height: p.width,
        rgba,
    }
}

/// Two pictures of one height side by side.
fn beside(a: &Picture, b: &Picture) -> Picture {
    let height = a.height.min(b.height);
    let row = |p: &Picture, y: u32| {
        let w = p.width as usize * 4;
        p.rgba[y as usize * w..][..w].to_vec()
    };
    Picture {
        width: a.width + b.width,
        height,
        rgba: (0..height)
            .flat_map(|y| [row(a, y), row(b, y)].concat())
            .collect(),
    }
}

/// Why no summary was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Problem {
    /// There is none in the picture: not opened, or covered.
    NoSummary,
    /// The screen came out as one colour.
    Blank,
    /// Windows has no language to read text in.
    NoReader,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Problem::NoSummary => "No death summary on the screen. Open it, then try again.",
            Problem::Blank => {
                "The picture came out black. Set the game to Windowed Fullscreen in its graphics options."
            }
            Problem::NoReader => {
                "Windows can't read text here. Add English under Windows' Settings > Time & language."
            }
        })
    }
}

/// Under this height (a 1440p screen's and less) the letters are small
/// enough that Windows reads them better at twice the size.
#[cfg(windows)]
const SMALL: u32 = 1800;

/// Whether the "Map Completed" notice is in `picture`, a part of the screen
/// (`pricer_core::boss_watch::notice_spot`).
#[cfg(windows)]
pub fn map_completed(picture: &Picture) -> bool {
    let Some(reader) = reader() else {
        return false;
    };
    // Its letters are about a tenth of this spot's height: at 1080p and
    // 1440p too small to be read surely as they are.
    let by = if picture.height < SMALL / 5 { 2.0 } else { 1.0 };
    let lines = text(&reader, picture, by);
    tracing::debug!(?lines, "where the notice comes up");
    lines
        .iter()
        .any(|line| pricer_core::boss_watch::says_completed(&line.text))
}

/// The lines of the map's objectives in `picture`, a part of the screen
/// (`pricer_core::boss_watch::list_spot`), top to bottom.
#[cfg(windows)]
pub fn objectives(picture: &Picture) -> Vec<String> {
    let Some(reader) = reader() else {
        return Vec::new();
    };
    // The spot is 0.45 of the screen's height, and its letters are half as
    // tall as the Death Summary's: enlarged on the same screens as those,
    // and there with more to win.
    let by = if picture.height * 100 < SMALL * 45 {
        2.0
    } else {
        1.0
    };
    let mut lines = text(&reader, picture, by);
    // Windows gives them in an order of its own.
    lines.sort_by(|a, b| a.area.y.total_cmp(&b.area.y));
    tracing::debug!(?lines, "the map's objectives");
    lines.into_iter().map(|line| line.text).collect()
}

/// Whether that list says that the map's boss is dead.
#[cfg(windows)]
pub fn list_boss_dead(picture: &Picture) -> bool {
    pricer_core::boss_watch::boss_dead(&objectives(picture))
}

/// The names of these rows of the Runeshape page, black on white, where they
/// are in `list`, and nothing else: no rune to be read as a letter, no
/// drawing to be taken for writing on a slant.
#[cfg_attr(not(windows), allow(dead_code))]
fn names_only(list: &Picture, rows: &[pricer_core::rune_rows::Row]) -> Picture {
    let mut page = Picture {
        rgba: vec![255; list.rgba.len()],
        ..*list
    };
    for row in rows {
        // Each by its own light: the one under the mouse is lighter.
        let Some(name) = cut_spot(list, row.name).map(|n| n.black_on_white()) else {
            continue;
        };
        let (from, to) = (name.width as usize * 4, page.width as usize * 4);
        for (y, line) in name.rgba.chunks_exact(from).enumerate() {
            let at = (row.name.y as usize + y) * to + row.name.x as usize * 4;
            page.rgba[at..at + from].copy_from_slice(line);
        }
    }
    page
}

/// The rewards of the game's Runeshape Combinations page in `list`, the part
/// of a screen `height` pixels high that `pricer_core::rune_page::list_spot`
/// is.
#[cfg(windows)]
pub fn page_rewards(list: &Picture, height: i32) -> Vec<pricer_core::rune_page::Reward> {
    let Some(reader) = reader() else {
        return Vec::new();
    };
    use pricer_core::{rune_page, rune_rows};
    let rows = rune_rows::rows(list.width as usize, &list.rgba, height);
    if rows.is_empty() {
        return Vec::new();
    }
    // Tried on every page Ches sent, at eight brightnesses: with these, no
    // amount was lost at any size; as they are, one in ten was. More isn't
    // better: at three times its size a 4K screen's lost some again.
    let by = if height < SMALL as i32 { 3.0 } else { 1.5 };
    let lines = text(&reader, &names_only(list, &rows), by);
    // In the log as read: when a price is missing, that is the first thing to
    // know. It comes only when the list changes.
    tracing::info!(?lines, "the Runeshape page's list");
    let again = |row: &rune_rows::Row| {
        // By itself and larger: Windows sees other letters then. White above
        // and below, as letters at an edge are read badly.
        let from = (row.name.y - row.name.height).max(0) as f32;
        let alone = names_only(list, std::slice::from_ref(row)).cut(Area {
            x: 0.0,
            y: from,
            w: list.width as f32,
            h: 3.0 * row.name.height as f32,
        });
        let mut lines = text(&reader, &alone?, by + 1.0);
        for line in &mut lines {
            line.area.y += from;
        }
        tracing::info!(?lines, "a row of the Runeshape page, by itself");
        Some(rune_page::read(&lines, row, height))
    };
    rows.iter()
        .map(|row| {
            let mut read = rune_page::read(&lines, row, height);
            if read == rune_page::Read::Unsure {
                read = again(row).unwrap_or(read);
            }
            rune_page::reward(row, read, height)
        })
        .collect()
}

/// What the overlay makes of the Runeshape page in a picture of a screen
/// `height` pixels high, or of its top left: `None` when it isn't open.
#[cfg(windows)]
pub fn rune_page(screen: &Picture, height: i32) -> Option<Vec<pricer_core::rune_page::Reward>> {
    use pricer_core::rune_page::{is_open, list_spot, title_spot};
    let title = cut_spot(screen, title_spot(height))?;
    if !is_open(title.width as usize, &title.rgba) {
        return None;
    }
    Some(page_rewards(&cut_spot(screen, list_spot(height))?, height))
}

/// The name on a boss's bar, as text; empty when it can't be read.
#[cfg(windows)]
pub fn bar_name(name: &pricer_core::boss_watch::Name) -> String {
    let letters = name.picture();
    let height = letters.len() / (name.width * 4).max(1);
    let Some(reader) = reader().filter(|_| height > 0) else {
        return String::new();
    };
    // White above and below, as tall as the line itself: Windows refuses a
    // picture under 40 pixels high, and reads letters at an edge badly.
    let margin = vec![255; letters.len()];
    let page = Picture {
        width: name.width as u32,
        height: 3 * height as u32,
        rgba: [margin.as_slice(), &letters, &margin].concat(),
    };
    // To the height a line is read best at, as in `count_hits`.
    let mut read = text(&reader, &page, (90.0 / height as f32).max(1.0));
    // A wide gap between words makes two lines of them.
    read.sort_by(|a, b| a.area.x.total_cmp(&b.area.x));
    let read: Vec<String> = read.into_iter().map(|t| t.text).collect();
    let read = read.join(" ");
    tracing::debug!(?read, "the name on the boss's bar");
    read
}

/// The part of a picture that `spot` is.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn cut_spot(screen: &Picture, spot: pricer_core::boss_watch::Spot) -> Option<Picture> {
    screen.cut(Area {
        x: spot.x as f32,
        y: spot.y as f32,
        w: spot.width as f32,
        h: spot.height as f32,
    })
}

/// Whose bar is up in a picture of the whole screen: the name on it as read,
/// the map's boss as the objectives name it, and what that makes of it. None
/// when no bar is up.
#[cfg(windows)]
pub fn boss_names(
    screen: &Picture,
) -> Option<(String, Option<String>, pricer_core::boss_watch::Who)> {
    use pricer_core::boss_watch::{bar_in, bars_spot, boss_named, list_spot, whose};
    let (width, height) = (screen.width as i32, screen.height as i32);
    let strip = cut_spot(screen, bars_spot(width, height))?;
    let bar = bar_in(strip.width as usize, &strip.rgba)?;
    let name = bar_name(&bar.name);
    let list = cut_spot(screen, list_spot(width, height)).map(|p| objectives(&p));
    let boss = list.and_then(|lines| boss_named(&lines));
    let who = whose(&name, boss.as_deref());
    Some((name, boss, who))
}

/// What a picture of the whole screen says of a boss fight, as the overlay
/// sees it: the life left, if a boss's bar is up, and whether the map's
/// boss is dead, by the notice or by the list of objectives.
#[cfg(windows)]
pub fn boss_fight(screen: &Picture) -> (Option<f64>, bool) {
    use pricer_core::boss_watch::{bars_spot, life_in_bars, list_spot, notice_spot};
    let (width, height) = (screen.width as i32, screen.height as i32);
    let cut = |spot| cut_spot(screen, spot);
    let life = cut(bars_spot(width, height)).and_then(|p| life_in_bars(p.width as usize, &p.rgba));
    let completed = cut(notice_spot(width, height)).is_some_and(|p| map_completed(&p))
        || cut(list_spot(width, height)).is_some_and(|p| list_boss_dead(&p));
    (life, completed)
}

/// Reads the Death Summary in a picture of the screen; what it says, and
/// the picture cut to it.
#[cfg(windows)]
pub fn read(screen: &Picture) -> Result<(Recap, Picture), Problem> {
    if screen.is_blank() {
        return Err(Problem::Blank);
    }
    let reader = reader().ok_or(Problem::NoReader)?;
    let by = if screen.height < SMALL { 2.0 } else { 1.0 };
    let found = death::read(&text(&reader, screen, by)).ok_or(Problem::NoSummary)?;
    let Some(cut) = found.panel.and_then(|p| screen.cut(p)) else {
        return Ok((counted(&reader, screen, found), screen.clone()));
    };
    // Once more on the summary alone, larger: the first look was to find it.
    let again = death::read(&text(&reader, &cut, 2.0));
    let (recap, hits_in) = match again {
        Some(again) if again.recap.sure || !found.recap.sure => (again, &cut),
        _ => (found, screen),
    };
    Ok((counted(&reader, hits_in, recap), cut))
}

/// `found`'s recap with the hits counted, from the picture it was read in.
#[cfg(windows)]
fn counted(reader: &windows::Media::Ocr::OcrEngine, picture: &Picture, found: Found) -> Recap {
    Recap {
        hits: found
            .hits
            .and_then(|areas| count_hits(reader, picture, areas)),
        ..found.recap
    }
}

/// The number under "Hits Taken:". Windows passes over a digit alone (it
/// did at every size tried), but reads one that ends a line of words: so
/// the words and the number are put side by side and read as one line.
#[cfg(windows)]
fn count_hits(
    reader: &windows::Media::Ocr::OcrEngine,
    picture: &Picture,
    [words, number]: [Area; 2],
) -> Option<u32> {
    let line = beside(&picture.cut(words)?, &picture.cut(number)?);
    // To about the height read best above.
    let by = (90.0 / line.height as f32).max(1.0);
    let read = text(reader, &line, by);
    tracing::debug!(?read, "the hits taken");
    let mut read = read;
    read.sort_by(|a, b| a.area.x.total_cmp(&b.area.x));
    let read: Vec<String> = read.into_iter().map(|t| t.text).collect();
    death::hits(&read.join(" "))
}

/// Windows' text reading, in English if it has it (the game's text is),
/// else in the user's own language: the digits are the same.
#[cfg(windows)]
fn reader() -> Option<windows::Media::Ocr::OcrEngine> {
    use windows::Globalization::Language;
    use windows::Media::Ocr::OcrEngine;
    Language::CreateLanguage(&windows::core::HSTRING::from("en-US"))
        .and_then(|english| OcrEngine::TryCreateFromLanguage(&english))
        .or_else(|_| OcrEngine::TryCreateFromUserProfileLanguages())
        .inspect_err(|e| tracing::warn!(error = %e, "Windows has no text reading"))
        .ok()
}

/// The lines of text in `picture`, read at `by` times its size, and where
/// they are in it as it is.
#[cfg(windows)]
fn text(reader: &windows::Media::Ocr::OcrEngine, picture: &Picture, by: f32) -> Vec<Text> {
    let larger = if by == 1.0 {
        picture.clone()
    } else {
        picture.scaled(by)
    };
    recognize(reader, &larger, by).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "Windows' text reading failed");
        Vec::new()
    })
}

#[cfg(windows)]
fn recognize(
    reader: &windows::Media::Ocr::OcrEngine,
    p: &Picture,
    by: f32,
) -> windows::core::Result<Vec<Text>> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Security::Cryptography::CryptographicBuffer;
    // It takes blue first.
    let mut bgra = p.rgba.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &CryptographicBuffer::CreateFromByteArray(&bgra)?,
        BitmapPixelFormat::Bgra8,
        p.width as i32,
        p.height as i32,
    )?;
    let result = reader.RecognizeAsync(&bitmap)?.join()?;
    // None when it found nothing to tell it by.
    let tilt = result.TextAngle().and_then(|angle| angle.Value());
    let tilt = tilt.unwrap_or(0.0) as f32;
    if tilt.abs() > 1.0 {
        tracing::info!(tilt, "Windows took a picture's words for tilted");
    }
    let middle = [p.width as f32 / by / 2.0, p.height as f32 / by / 2.0];
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut area: Option<Area> = None;
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            let (x, y, w, h) = (r.X / by, r.Y / by, r.Width / by, r.Height / by);
            area = Some(area.map_or(Area { x, y, w, h }, |a| {
                let right = (a.x + a.w).max(x + w);
                let bottom = (a.y + a.h).max(y + h);
                let (x, y) = (a.x.min(x), a.y.min(y));
                Area {
                    x,
                    y,
                    w: right - x,
                    h: bottom - y,
                }
            }));
        }
        if let Some(area) = area {
            lines.push(Text {
                text: line.Text()?.to_string_lossy(),
                area: turned_back(area, tilt, middle),
            });
        }
    }
    Ok(lines)
}

/// A box Windows found, where it is in the picture as given. Windows turns a
/// picture whose words it takes for tilted (by `degrees`, clockwise) level
/// about its `middle` before reading it, and its boxes are of the turned one.
#[cfg_attr(not(windows), allow(dead_code))]
fn turned_back(area: Area, degrees: f32, middle: [f32; 2]) -> Area {
    if degrees == 0.0 {
        return area;
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    let x = area.x + area.w / 2.0 - middle[0];
    let y = area.y + area.h / 2.0 - middle[1];
    Area {
        x: middle[0] + x * cos - y * sin - area.w / 2.0,
        y: middle[1] + x * sin + y * cos - area.h / 2.0,
        ..area
    }
}

/// A picture of the screen from `left`, `top` (physical pixels).
#[cfg(windows)]
pub fn screen(left: i32, top: i32, width: i32, height: i32) -> Option<Picture> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the top row first.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: GDI objects made, used and let go here; `rgba` holds
    // `height` rows of `width` 4-byte pixels, as `info` says.
    let rows = unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(dc, bitmap.into());
        let copied = BitBlt(dc, 0, 0, width, height, Some(screen), left, top, SRCCOPY);
        // GetDIBits wants the bitmap out of the DC.
        SelectObject(dc, old);
        let rows = copied.map(|()| {
            GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(rgba.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        });
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        rows
    };
    if rows.unwrap_or(0) != height {
        return None;
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        // GDI leaves this at 0, which a picture takes for see-through.
        pixel[3] = 255;
    }
    Some(Picture {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `width` x `height`, each pixel from its place.
    fn picture(width: u32, height: u32, at: impl Fn(u32, u32) -> u8) -> Picture {
        Picture {
            width,
            height,
            rgba: (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .flat_map(|(x, y)| [at(x, y), 0, 0, 255])
                .collect(),
        }
    }

    fn reds(p: &Picture) -> Vec<u8> {
        p.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn cut_keeps_to_the_picture() {
        let p = picture(4, 3, |x, y| (10 * y + x) as u8);
        let area = |x, y, w, h| Area { x, y, w, h };
        let c = p.cut(area(2.0, 1.0, 9.0, 9.0)).unwrap();
        assert_eq!((c.width, c.height), (2, 2));
        assert_eq!(reds(&c), [12, 13, 22, 23]);
        assert!(p.cut(area(5.0, 0.0, 2.0, 2.0)).is_none());
    }

    #[test]
    fn scaled_blends_and_keeps_the_picture_upright() {
        let p = picture(2, 1, |x, _| 100 * x as u8);
        let big = p.scaled(2.0);
        assert_eq!((big.width, big.height), (4, 2));
        assert_eq!(reds(&big)[..4], [0, 25, 75, 100]);
        assert!(big.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        let small = picture(4, 2, |x, _| if x < 2 { 0 } else { 200 }).scaled(0.5);
        assert_eq!((small.width, small.height), (2, 1));
        assert!(reds(&small)[0] < 50 && reds(&small)[1] > 150);
    }

    #[test]
    fn beside_joins_the_rows() {
        let a = picture(1, 2, |_, y| y as u8);
        let b = picture(2, 2, |x, y| (10 + 10 * y + x) as u8);
        assert_eq!(reds(&beside(&a, &b)), [0, 10, 11, 1, 20, 21]);
    }

    #[test]
    fn a_black_screen_is_blank() {
        assert!(picture(3, 3, |_, _| 0).is_blank());
        assert!(!picture(3, 3, |x, _| x as u8).is_blank());
    }

    /// The boss's bar and the notice in a drawn screen, at the sizes a 4K, a
    /// 1440p and a 1080p screen show them.
    #[cfg(windows)]
    #[test]
    fn a_boss_fights_end_is_read_at_every_size() {
        let png = include_bytes!("../../../fixtures/boss_watch/drawn-1440p.png");
        let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
        let whole = Picture {
            width,
            height,
            rgba,
        };
        for by in [1.5, 1.0, 0.75] {
            let shown = whole.scaled(by);
            let (life, completed) = boss_fight(&shown);
            let life = life.unwrap_or_else(|| panic!("no bar at {by}"));
            assert!((life - 0.4).abs() < 0.03, "{life} at {by}");
            assert!(completed, "no notice at {by}");
        }
        // The Death Summary's words aren't the notice's.
        let png = include_bytes!("../../../fixtures/recap/summary-4k.png");
        let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
        assert!(!map_completed(&Picture {
            width,
            height,
            rgba,
        }));
    }

    /// The same since 1.0: the bar higher and green with poison, and only
    /// the list at the right to say that the map is completed. Then the list
    /// before the kill, which names the boss.
    #[cfg(windows)]
    #[test]
    fn the_list_of_objectives_is_read_at_every_size() {
        let read = |png: &[u8], by: f32| {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            boss_fight(&whole.scaled(by))
        };
        for by in [1.5, 1.0, 0.75] {
            let png = include_bytes!("../../../fixtures/boss_watch/drawn-list-1440p.png");
            let (life, completed) = read(png, by);
            let life = life.unwrap_or_else(|| panic!("no bar at {by}"));
            assert!((life - 0.83).abs() < 0.03, "{life} at {by}");
            assert!(completed, "the list isn't read at {by}");
            let png = include_bytes!("../../../fixtures/boss_watch/drawn-list-before-1440p.png");
            assert!(!read(png, by).1, "not completed yet, at {by}");
        }
    }

    /// The boss died before enough of the map's rares had.
    #[cfg(windows)]
    #[test]
    fn rares_left_to_kill_are_read_at_every_size() {
        let png = include_bytes!("../../../fixtures/boss_watch/drawn-rares-1440p.png");
        let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
        let whole = Picture {
            width,
            height,
            rgba,
        };
        for by in [1.5, 1.0, 0.75] {
            assert!(boss_fight(&whole.scaled(by)).1, "at {by}");
        }
    }

    /// The name on the bar against the one in the list of objectives. In the
    /// third picture nothing names the boss any more.
    #[cfg(windows)]
    #[test]
    fn the_maps_boss_is_known_by_its_name_at_every_size() {
        use pricer_core::boss_watch::Who;
        let read = |png: &[u8], by: f32| {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            boss_names(&whole.scaled(by)).expect("a bar")
        };
        let boss = include_bytes!("../../../fixtures/boss_watch/drawn-list-before-1440p.png");
        let exile = include_bytes!("../../../fixtures/boss_watch/drawn-exile-1440p.png");
        let done = include_bytes!("../../../fixtures/boss_watch/drawn-list-1440p.png");
        for by in [1.5, 1.0, 0.75] {
            let seen = read(boss, by);
            assert_eq!(seen.2, Who::Boss, "{seen:?} at {by}");
            let seen = read(exile, by);
            assert_eq!(seen.2, Who::Other, "{seen:?} at {by}");
            let seen = read(done, by);
            assert_eq!((seen.1.as_deref(), seen.2), (None, Who::Unknown), "at {by}");
        }
    }

    /// The Runeshape page in Ches's own screenshots, at the sizes a 4K, a
    /// 1440p and a 1080p screen show it.
    #[cfg(windows)]
    #[test]
    fn the_runeshape_pages_rewards_are_read_at_every_size() {
        let two: &[u8] = include_bytes!("../../../fixtures/rune_page/two-4k.png");
        let ten: &[u8] = include_bytes!("../../../fixtures/rune_page/ten-4k.png");
        let sagas: &[u8] = include_bytes!("../../../fixtures/rune_page/sagas-4k.png");
        let pages: [(&[u8], &[Option<&str>]); 3] = [
            (
                two,
                &[Some("Vorana's Saga"), Some("3x Greater Exalted Orb")],
            ),
            (
                ten,
                &[
                    None, // Verisium Pile
                    Some("Rain of Blades"),
                    Some("Runic Infusion"),
                    Some("Runic Extraction"),
                    Some("Fist Of Kalguur"),
                    Some("Wardbound Minions"),
                    Some("Voltaic Barrier"),
                    Some("Hollow Shell"),
                    Some("Explosive Transmutation"),
                    Some("Animus Splinters"),
                ],
            ),
            (
                sagas,
                &[
                    Some("Olroth's Saga"),
                    Some("Vorana's Saga"),
                    Some("Uhtred's Saga"),
                    Some("Medved's Saga"),
                ],
            ),
        ];
        for (png, names) in pages {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            for by in [1.0, 0.6667, 0.5] {
                let high = (2160.0_f32 * by).round() as i32;
                let found = rune_page(&whole.scaled(by), high)
                    .unwrap_or_else(|| panic!("the page isn't seen at {by}"));
                let read: Vec<_> = found.iter().map(|r| r.name.as_deref()).collect();
                assert_eq!(read, names, "at {by}");
            }
        }
    }

    /// As the log had it on Ches's page of two rows (2026-12-29), where the
    /// name was at 526 to 691 across and about 119 down.
    #[test]
    fn a_box_of_a_turned_picture_is_put_back() {
        let seen = Area {
            x: 616.7,
            y: 145.3,
            w: 181.3,
            h: 59.3,
        };
        let back = turned_back(seen, -13.5, [412.0, 558.5]);
        let (x, y) = (back.x + back.w / 2.0, back.y + back.h / 2.0);
        assert!(
            (x - 608.5).abs() < 6.0 && (y - 119.0).abs() < 6.0,
            "{x}, {y}"
        );
        assert_eq!(turned_back(seen, 0.0, [412.0, 558.5]), seen);
    }

    #[test]
    fn letters_are_black_on_white_however_bright_the_picture() {
        // A page of 200, stained to 180 here and there, letters of 40.
        let page = |light: fn(f32) -> f32| Picture {
            width: 100,
            height: 10,
            rgba: (0..1000)
                .map(|i| match i % 20 {
                    0 => 40.0,
                    1..4 => 180.0,
                    _ => 200.0,
                })
                .flat_map(|v| {
                    let v = light(v).min(255.0) as u8;
                    [v, v, v, 255]
                })
                .collect(),
        };
        for p in [page(|v| v), page(|v| v * 0.5), page(|v| v * 1.6)] {
            let clear = p.black_on_white();
            assert_eq!((clear.width, clear.height), (100, 10));
            assert_eq!(clear.rgba[..4], [0, 0, 0, 255], "a letter");
            assert_eq!(clear.rgba[16..20], [255; 4], "the page");
            assert!(clear.rgba[4] >= 220, "a stain: {}", clear.rgba[4]);
        }
        // Nothing on it: nothing to divide by.
        let blank = Picture {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 0, 0, 0, 255],
        };
        assert_eq!(blank.black_on_white().rgba.len(), 8);
    }

    /// Rows of five runes have the reward's name right beside the last one.
    /// Ches saw no price at "Claws" until the mouse was on it, which draws a
    /// light around the row (the second picture).
    #[cfg(windows)]
    #[test]
    fn a_name_right_beside_five_runes_is_read_with_the_mouse_there_or_not() {
        for (what, png) in [
            (
                "no mouse",
                &include_bytes!("../../../fixtures/rune_page/five-4k.png")[..],
            ),
            (
                "the mouse on it",
                &include_bytes!("../../../fixtures/rune_page/five-hover-4k.png")[..],
            ),
        ] {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            for by in [1.0, 0.6667, 0.5] {
                let high = (2160.0_f32 * by).round() as i32;
                let found = rune_page(&whole.scaled(by), high)
                    .unwrap_or_else(|| panic!("the page isn't seen at {by}, {what}"));
                let read: Vec<_> = found.iter().map(|r| r.name.as_deref()).collect();
                let mut names = vec![
                    Some("The Greatwolf's Rune of Willpower"),
                    Some("The Greatwolf's Rune of Claws"),
                ];
                // Six random uniques, which have no price.
                names.resize(8, None);
                assert_eq!(read, names, "at {by}, {what}");
            }
        }
    }

    /// The page as a brighter (or dimmer) screen gives it: `gain` times the light, cut off
    /// where a picture's colours end. An HDR screen's pictures come out so.
    #[cfg(windows)]
    fn brighter(p: &Picture, gain: f32) -> Picture {
        let table: Vec<u8> = (0..=255u8)
            .map(|v| {
                let v = f32::from(v) / 255.0;
                let light = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                let light = (light * gain).min(1.0);
                let v = if light <= 0.003_130_8 {
                    light * 12.92
                } else {
                    1.055 * light.powf(1.0 / 2.4) - 0.055
                };
                (v * 255.0).round() as u8
            })
            .collect();
        let mut p = p.clone();
        for pixel in p.rgba.as_chunks_mut::<4>().0 {
            for v in &mut pixel[..3] {
                *v = table[usize::from(*v)];
            }
        }
        p
    }

    /// Every page Ches sent, at every size and brightness: the amounts are
    /// what Windows loses first ("x" for "1x").
    #[cfg(windows)]
    #[test]
    fn the_runeshape_page_is_read_at_every_brightness() {
        let pages: [(&str, &[u8], &[&str]); 5] = [
            (
                "two",
                include_bytes!("../../../fixtures/rune_page/two-4k.png"),
                &["Vorana's Saga", "3x Greater Exalted Orb"],
            ),
            (
                "sagas",
                include_bytes!("../../../fixtures/rune_page/sagas-4k.png"),
                &[
                    "Olroth's Saga",
                    "Vorana's Saga",
                    "Uhtred's Saga",
                    "Medved's Saga",
                ],
            ),
            (
                "five",
                include_bytes!("../../../fixtures/rune_page/five-4k.png"),
                &[
                    "The Greatwolf's Rune of Willpower",
                    "The Greatwolf's Rune of Claws",
                ],
            ),
            (
                "five, the mouse on it",
                include_bytes!("../../../fixtures/rune_page/five-hover-4k.png"),
                &[
                    "The Greatwolf's Rune of Willpower",
                    "The Greatwolf's Rune of Claws",
                ],
            ),
            // Its "1" was left of the part that was read.
            (
                "long",
                include_bytes!("../../../fixtures/rune_page/long-4k.png"),
                &["Hedgewitch Assandra's Rune of Wisdom"],
            ),
        ];
        // All of them, not only the first that is wrong.
        let mut wrong = Vec::new();
        for (what, png, names) in pages {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            for gain in [0.5, 1.0, 1.5, 2.0, 3.0, 4.0] {
                for by in [1.0, 0.6667, 0.5] {
                    let high = (2160.0_f32 * by).round() as i32;
                    let found = rune_page(&brighter(&whole, gain).scaled(by), high);
                    let read: Option<Vec<_>> = (found.as_ref())
                        .map(|f| f.iter().filter_map(|r| r.name.as_deref()).collect());
                    if read.as_deref() != Some(names) {
                        wrong.push(format!("{what} at {by}, {gain} times the light: {found:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Whole pages with every kind of row, alone and mixed, with the mouse on
    /// one and not, their empty part's drawings and all: Windows once took
    /// such drawings for tilted writing, and turned the page before reading
    /// it (Ches, 2026-12-29). Each price stands level with its name too.
    #[cfg(windows)]
    #[test]
    fn every_kind_of_row_is_read_and_its_price_is_level_with_it() {
        const CLAWS: &str = "The Greatwolf's Rune of Claws";
        const WISDOM: &str = "Hedgewitch Assandra's Rune of Wisdom";
        const ORBS: &str = "3x Greater Exalted Orb";
        // How far down the middle of each name is on a 4K screen.
        type Rows<'a> = &'a [(Option<&'a str>, f32)];
        let pages: [(&str, &[u8], Rows); 4] = [
            (
                "one short row",
                include_bytes!("../../../fixtures/rune_page/one-4k.png"),
                &[(Some("Rain of Blades"), 344.0)],
            ),
            (
                "one tall row",
                include_bytes!("../../../fixtures/rune_page/long-page-4k.png"),
                &[(Some(WISDOM), 417.0)],
            ),
            (
                "two tall rows",
                include_bytes!("../../../fixtures/rune_page/tall-4k.png"),
                &[(Some("Vorana's Saga"), 417.0), (Some(ORBS), 579.0)],
            ),
            (
                "all kinds",
                include_bytes!("../../../fixtures/rune_page/mixed-4k.png"),
                &[
                    (Some("Rain of Blades"), 344.0),
                    (Some("Vorana's Saga"), 512.0),
                    (Some(CLAWS), 601.0),
                    (Some(WISDOM), 769.0),
                    (None, 858.0), // A random unique.
                    (Some(ORBS), 1026.0),
                    (Some(CLAWS), 1115.0),
                ],
            ),
        ];
        let mut wrong = Vec::new();
        for (what, png, rows) in pages {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let whole = Picture {
                width,
                height,
                rgba,
            };
            for gain in [0.5, 1.0, 1.5, 2.0, 3.0] {
                for by in [1.0, 0.6667, 0.5] {
                    let high = (2160.0_f32 * by).round() as i32;
                    let found = rune_page(&brighter(&whole, gain).scaled(by), high);
                    let found = found.unwrap_or_default();
                    let same = found.len() == rows.len()
                        && found.iter().zip(rows).all(|(f, (name, middle))| {
                            f.name.as_deref() == *name && (f.middle / by - middle).abs() < 7.0
                        });
                    if !same {
                        wrong.push(format!("{what} at {by}, {gain} times the light: {found:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Another panel at the left of the screen isn't it.
    #[cfg(windows)]
    #[test]
    fn no_other_picture_is_taken_for_the_runeshape_page() {
        for png in [
            &include_bytes!("../../../fixtures/recap/summary-4k.png")[..],
            &include_bytes!("../../../fixtures/boss_watch/drawn-1440p.png")[..],
        ] {
            let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
            let picture = Picture {
                width,
                height,
                rgba,
            };
            assert_eq!(rune_page(&picture, height as i32), None);
        }
    }

    /// Windows' own reading of a real summary, at the sizes a 4K, a 1440p
    /// and a 1080p screen show it.
    #[cfg(windows)]
    #[test]
    fn windows_reads_a_real_summary_at_every_size() {
        let png = include_bytes!("../../../fixtures/recap/summary-4k.png");
        let ([width, height], rgba) = crate::gui::png_rgba(png).unwrap();
        let whole = Picture {
            width,
            height,
            rgba,
        };
        for by in [1.0, 0.667, 0.5] {
            let shown = if by == 1.0 {
                whole.clone()
            } else {
                whole.scaled(by)
            };
            let (recap, cut) =
                read(&shown).unwrap_or_else(|e| panic!("{by}: {e} ({:?})", reader().is_some()));
            assert_eq!(
                recap,
                Recap {
                    total: 7301,
                    seconds: Some(8.6),
                    damage: [846, 3381, 0, 3074, 0],
                    hits: Some(5),
                    attackers: Vec::new(),
                    sure: true,
                },
                "at {by}"
            );
            // Cut to the panel: the screen's right edge is gone.
            assert!(cut.width < shown.width && cut.height < shown.height);
        }
        // Without it: only the panel's lower half.
        let half = whole.cut(Area {
            x: 0.0,
            y: 500.0,
            w: 1483.0,
            h: 464.0,
        });
        assert_eq!(read(&half.unwrap()).err(), Some(Problem::NoSummary));
    }
}
