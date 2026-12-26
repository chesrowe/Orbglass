//! What goes into a picture of one of the app's windows, made to be sent to
//! someone: which words in it are names and are covered, and the picture as
//! the clipboard wants it. The camera button and the taking of the picture
//! are `gui/picture.rs`'s; this part has no window, so it is tested anywhere.
//!
//! Names are looked for in *the words as they are drawn*, whatever screen
//! drew them, rather than left out by each screen that shows one: a new
//! screen that forgot to would give a name away, and nobody would notice
//! until the picture was sent.

use std::ops::Range;

/// Where `text` has a name that a picture mustn't give away, in characters
/// (not bytes: a drawn text has a glyph for each). `own`: names known, such
/// as the player's characters, their account and the sellers shown.
///
/// Any account name is found by its shape (`Name#1234`, as GGG writes all
/// of them), and any email address by its own.
pub fn names_in(text: &str, own: &[String]) -> Vec<Range<usize>> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        if ends_word(chars[start]) {
            start += 1;
            continue;
        }
        let len = chars[start..]
            .iter()
            .take_while(|c| !ends_word(**c))
            .count();
        let word = &chars[start..start + len];
        if let Some(end) = account_end(word) {
            found.push(start..start + end);
        } else if is_email(word) {
            found.push(start..start + len);
        }
        start += len;
    }
    // Compared a character at a time so that the places stay right: some
    // letters are written with more than one in the other case.
    let lower = |c: &char| c.to_lowercase().next().unwrap_or(*c);
    let low: Vec<char> = chars.iter().map(lower).collect();
    for name in own {
        let name: Vec<char> = name.trim().chars().map(|c| lower(&c)).collect();
        // One letter would cover half the words there are.
        if name.len() < 2 {
            continue;
        }
        for (at, part) in low.windows(name.len()).enumerate() {
            // Whole words only: a character called Ash isn't in "Flash".
            let inside = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
            let before = at.checked_sub(1).and_then(|i| low.get(i));
            if part == name && !inside(before) && !inside(low.get(at + name.len())) {
                found.push(at..at + name.len());
            }
        }
    }
    found.sort_by_key(|r| (r.start, r.end));
    found
}

/// The account name without its number, which some lists leave out.
pub fn with_bare_name(account: &str) -> Vec<String> {
    let bare = account.split('#').next().unwrap_or_default();
    let mut names = vec![account.to_owned()];
    if bare != account {
        names.push(bare.to_owned());
    }
    names
}

/// What parts an account name or an email address from the words round it.
fn ends_word(c: char) -> bool {
    c.is_whitespace() || "\"'“”‘’()[]<>{},;:|/\\".contains(c)
}

/// Where the account name that `word` starts with ends: something, a `#`
/// and at least three digits (they have four today). A mod's `#% increased`
/// and an issue's `#312` are neither.
fn account_end(word: &[char]) -> Option<usize> {
    let hash = word.iter().rposition(|c| *c == '#').filter(|at| *at > 0)?;
    let digits = word[hash + 1..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    (digits >= 3).then_some(hash + 1 + digits)
}

fn is_email(word: &[char]) -> bool {
    word.iter().position(|c| *c == '@').is_some_and(|at| {
        let host = &word[at + 1..];
        // A dot with something on both its sides.
        at > 0 && host.len() > 2 && host[1..host.len() - 1].contains(&'.')
    })
}

/// A picture, four bytes a pixel (red, green, blue, opacity), top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// What is painted over a name: a plain bar, not a blur, which can be
/// undone well enough to read a short word.
const COVER: [u8; 4] = [74, 67, 54, 255];

/// What is put behind what is see-through: about the price panel's colour.
const GROUND: [u8; 3] = [21, 19, 15];

/// A part of a picture, in its pixels: left, top, right, bottom (the last
/// two not in it).
pub type Part = [usize; 4];

impl Picture {
    /// The part of it in `part`, as far as it has one.
    pub fn cut(&self, [left, top, right, bottom]: Part) -> Picture {
        let (right, bottom) = (right.min(self.width), bottom.min(self.height));
        let (left, top) = (left.min(right), top.min(bottom));
        let rgba = (top..bottom)
            .flat_map(|y| {
                let row = y * self.width;
                &self.rgba[(row + left) * 4..(row + right) * 4]
            })
            .copied()
            .collect();
        Picture {
            width: right - left,
            height: bottom - top,
            rgba,
        }
    }

    pub fn cover(&mut self, parts: &[Part]) {
        for [left, top, right, bottom] in parts {
            let (right, bottom) = ((*right).min(self.width), (*bottom).min(self.height));
            for y in *top..bottom {
                for x in *left..right {
                    let at = (y * self.width + x) * 4;
                    self.rgba[at..at + 4].copy_from_slice(&COVER);
                }
            }
        }
    }

    /// Nothing see-through left in it: a window has none, but the price
    /// panel's round corners do. Put on the panel's own dark, not on black:
    /// pasted on a white page, black corners looked like a fault (seen on
    /// Ches's PC). Its colours are already darkened by how see-through they
    /// are (as OpenGL has them), so only the ground's share is added.
    pub fn make_solid(&mut self) {
        for pixel in self.rgba.as_chunks_mut::<4>().0 {
            let through = 255 - u16::from(pixel[3]);
            for (colour, ground) in pixel.iter_mut().zip(GROUND) {
                *colour = colour.saturating_add((u16::from(ground) * through / 255) as u8);
            }
            pixel[3] = 255;
        }
    }

    /// As Windows' clipboard has pictures (`CF_DIB`): a header, then the
    /// rows from the bottom up, blue first, each padded to four bytes. With
    /// no opacity, as programs disagree about what it means there.
    pub fn dib(&self) -> Vec<u8> {
        let row = (self.width * 3).next_multiple_of(4);
        let size = row * self.height;
        let mut out = Vec::with_capacity(40 + size);
        out.extend(40u32.to_le_bytes());
        out.extend((self.width as i32).to_le_bytes());
        out.extend((self.height as i32).to_le_bytes());
        out.extend(1u16.to_le_bytes()); // planes, always one
        out.extend(24u16.to_le_bytes()); // bits a pixel
        out.extend(0u32.to_le_bytes()); // not packed
        out.extend((size as u32).to_le_bytes());
        // The print size (unsaid) and the palette (none).
        out.extend([0; 16]);
        for y in (0..self.height).rev() {
            let line = &self.rgba[y * self.width * 4..(y + 1) * self.width * 4];
            for [r, g, b, _] in line.as_chunks::<4>().0 {
                out.extend([*b, *g, *r]);
            }
            out.resize(out.len() + row - self.width * 3, 0);
        }
        out
    }
}

/// A file for a picture taken at `when` ("2026-12-26 13-05-09") in `folder`,
/// one that isn't there yet: two can be saved within a second.
pub fn free_file(folder: &std::path::Path, when: &str) -> std::path::PathBuf {
    let named = |n: u32| match n {
        1 => folder.join(format!("Orbglass {when}.png")),
        n => folder.join(format!("Orbglass {when} ({n}).png")),
    };
    (1..)
        .map(named)
        .find(|file| !file.exists())
        .unwrap_or_else(|| named(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words `names_in` finds in `text`.
    fn found(text: &str, own: &[&str]) -> Vec<String> {
        let own: Vec<String> = own.iter().map(|s| s.to_string()).collect();
        let chars: Vec<char> = text.chars().collect();
        names_in(text, &own)
            .into_iter()
            .map(|r| chars[r].iter().collect())
            .collect()
    }

    #[test]
    fn any_account_name_is_found_by_its_shape() {
        assert_eq!(found("sold by Some_Seller#1234", &[]), ["Some_Seller#1234"]);
        assert_eq!(found("(Séller#0042), 3 days", &[]), ["Séller#0042"]);
        assert_eq!(found("판매자#1234 5 ex", &[]), ["판매자#1234"]);
        // Not a mod with its number left out, a report's number, a colour.
        for none in ["#% increased Damage", "issue #312", "+# to # Life", "A#1"] {
            assert!(found(none, &[]).is_empty(), "{none}");
        }
    }

    #[test]
    fn email_addresses_are_found() {
        let text = "contact: someone.else@example.com, saved";
        assert_eq!(found(text, &[]), ["someone.else@example.com"]);
        for none in ["10 @ 5", "a@b", "@name", "10@."] {
            assert!(found(none, &[]).is_empty(), "{none}");
        }
    }

    #[test]
    fn names_known_are_found_as_whole_words_in_any_case() {
        assert_eq!(found("ash's Flash, Ash", &["Ash"]), ["ash", "Ash"]);
        assert_eq!(
            found(r"C:\Users\someone\AppData", &["Someone"]),
            ["someone"]
        );
        // A name with a space, which its shape alone would find only half of.
        assert!(found("by Two Words#1234", &["Two Words#1234"]).contains(&"Two Words#1234".into()));
        assert!(found("a 5 b", &["", " ", "a"]).is_empty());
        // İ in lower case is two characters: the places after it stay right.
        assert_eq!(found("İİ Hero", &["hero"]), ["Hero"]);
    }

    #[test]
    fn an_account_is_known_without_its_number_too() {
        assert_eq!(with_bare_name("Me#1234"), ["Me#1234", "Me"]);
        assert_eq!(with_bare_name("Me"), ["Me"]);
    }

    /// Each pixel its own colour: 0, 1, 2... in red.
    fn numbered(width: usize, height: usize) -> Picture {
        let rgba = (0..width * height)
            .flat_map(|i| [i as u8, 100, 200, 0])
            .collect();
        Picture {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn a_covered_part_has_nothing_left_of_what_was_there() {
        let mut p = numbered(4, 3);
        // Past the edges too: a name cut off by the window's side.
        p.cover(&[[1, 1, 3, 2], [3, 2, 9, 9]]);
        let covered: Vec<usize> = (0..12)
            .filter(|i| p.rgba[i * 4..i * 4 + 4] == COVER)
            .collect();
        assert_eq!(covered, [5, 6, 11]);
        assert_eq!(p.rgba[4 * 4], 4, "the pixel left of it is as it was");
    }

    #[test]
    fn a_part_is_cut_out_as_far_as_there_is_one() {
        let reds = |p: &Picture| p.rgba.iter().step_by(4).copied().collect::<Vec<_>>();
        let p = numbered(4, 3).cut([2, 1, 9, 9]);
        assert_eq!((p.width, p.height, reds(&p)), (2, 2, vec![6, 7, 10, 11]));
        let none = numbered(4, 3).cut([5, 5, 9, 9]);
        assert_eq!((none.width, none.height), (0, 0));
    }

    #[test]
    fn the_clipboards_picture_is_bottom_up_blue_first_and_padded() {
        let dib = numbered(1, 2).dib();
        assert_eq!(dib[..4], 40u32.to_le_bytes());
        assert_eq!(dib[40..], [200, 100, 1, 0, 200, 100, 0, 0]);
    }

    #[test]
    fn what_is_see_through_is_put_on_the_panels_dark() {
        let mut p = Picture {
            width: 3,
            height: 1,
            // Not there at all, half there, and solid.
            rgba: vec![0, 0, 0, 0, 100, 100, 100, 128, 7, 8, 9, 255],
        };
        p.make_solid();
        assert_eq!(p.rgba[..4], [21, 19, 15, 255]);
        assert_eq!(p.rgba[4..8], [110, 109, 107, 255]);
        assert_eq!(p.rgba[8..], [7, 8, 9, 255]);
    }

    #[test]
    fn a_second_picture_doesnt_replace_the_first() {
        let folder = tempfile::tempdir().unwrap();
        let first = free_file(folder.path(), "2026-12-26 13-05-09");
        assert!(first.ends_with("Orbglass 2026-12-26 13-05-09.png"));
        std::fs::write(&first, "").unwrap();
        let second = free_file(folder.path(), "2026-12-26 13-05-09");
        assert!(second.ends_with("Orbglass 2026-12-26 13-05-09 (2).png"));
    }
}
