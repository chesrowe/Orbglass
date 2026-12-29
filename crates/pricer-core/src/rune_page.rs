//! The game's Runeshape Combinations page, seen on the screen: whether it is
//! open, and which rewards it lists where. The app then shows each one's
//! price beside it (`gui/rune_page.rs`), so that they needn't be looked up in
//! the Market's Runeshape Rewards tab one by one (Ches, 2026-12-29).
//!
//! Two steps, because reading words is slow and the page is rarely open:
//! [`is_open`] compares one small picture with the page's own title, which is
//! the same art every time, and only then are the words of the list read (by
//! Windows, in the app's `recap.rs`) and given to [`rewards`].
//!
//! Every place is a part of the screen's height: the game's interface grows
//! with that, and the page hangs at the left edge. Measured on Ches's
//! 3840x2160 screen (2026-12-29); a screenshot of a week before agrees to a
//! pixel. Not checked on a real screen of another shape.

use std::sync::OnceLock;

use crate::boss_watch::Spot;
use crate::death::Text;
use crate::misread::{distance, letters};
use crate::rune_rows::Row;
use crate::runeshape::{self, Listed};

/// The page's title, "Runeshape Combinations" on its stained band, in grey:
/// each number is the middle light of a small box. Compared by shape alone,
/// so a screen brighter or paler than Ches's (HDR) makes no difference.
#[rustfmt::skip]
const TITLE: [[u8; TITLE_ACROSS]; TITLE_DOWN] = [
    [99, 105, 113, 114, 100, 101, 108, 107, 113, 115, 114, 116, 128, 122, 103, 108, 109, 111, 117, 125, 120, 112, 121, 115, 111, 117, 97, 127, 129, 123, 119, 128, 129, 128, 116, 110, 111, 124, 124, 123, 124, 119, 129, 131, 122, 120, 118, 119, 117, 111, 107, 112, 129, 132, 132],
    [110, 110, 116, 124, 108, 105, 115, 117, 119, 117, 121, 124, 129, 121, 115, 124, 122, 122, 127, 128, 126, 125, 134, 127, 133, 129, 113, 130, 128, 126, 130, 134, 124, 124, 128, 124, 122, 116, 119, 122, 122, 126, 114, 119, 121, 131, 133, 130, 117, 121, 126, 127, 124, 132, 132],
    [129, 141, 148, 155, 155, 149, 129, 110, 156, 153, 158, 155, 153, 152, 150, 137, 135, 153, 151, 150, 148, 152, 149, 148, 152, 156, 132, 131, 151, 155, 153, 158, 161, 118, 157, 156, 157, 155, 156, 158, 150, 150, 148, 145, 150, 153, 152, 150, 145, 154, 155, 139, 142, 149, 137],
    [144, 156, 158, 157, 157, 165, 115, 121, 151, 158, 159, 160, 161, 149, 156, 140, 129, 151, 160, 152, 148, 141, 153, 152, 157, 155, 98, 143, 162, 159, 151, 159, 158, 117, 159, 141, 154, 154, 159, 161, 133, 104, 134, 154, 159, 155, 155, 158, 144, 157, 154, 149, 148, 148, 136],
    [155, 156, 159, 159, 159, 160, 111, 110, 127, 150, 89, 101, 145, 101, 113, 122, 96, 115, 147, 98, 126, 102, 103, 99, 140, 157, 120, 161, 108, 109, 114, 102, 118, 92, 97, 125, 99, 122, 136, 95, 146, 137, 128, 103, 108, 113, 107, 127, 133, 156, 153, 149, 156, 160, 146],
    [150, 151, 154, 151, 145, 151, 109, 105, 125, 113, 97, 93, 105, 113, 149, 112, 93, 107, 96, 118, 109, 104, 104, 111, 159, 152, 126, 127, 108, 123, 98, 98, 100, 102, 104, 112, 90, 106, 97, 106, 138, 131, 113, 115, 115, 99, 114, 113, 120, 158, 151, 155, 155, 155, 152],
    [142, 134, 137, 141, 140, 143, 109, 122, 112, 112, 119, 120, 118, 110, 110, 104, 131, 121, 112, 120, 100, 120, 142, 106, 133, 151, 96, 110, 102, 122, 119, 129, 115, 100, 130, 120, 114, 106, 101, 124, 126, 105, 122, 93, 129, 118, 120, 119, 110, 146, 144, 140, 137, 149, 142],
    [134, 127, 136, 137, 131, 136, 139, 138, 136, 135, 139, 138, 140, 138, 139, 140, 140, 136, 136, 136, 115, 109, 128, 141, 143, 142, 131, 139, 144, 135, 140, 138, 139, 138, 142, 139, 137, 139, 141, 138, 140, 141, 140, 143, 141, 141, 132, 133, 129, 130, 133, 132, 134, 139, 127],
    [101, 96, 100, 103, 104, 101, 105, 102, 101, 111, 101, 103, 111, 103, 105, 98, 95, 92, 97, 95, 96, 97, 101, 104, 109, 107, 98, 104, 106, 101, 106, 109, 118, 107, 107, 108, 108, 110, 113, 98, 103, 104, 107, 101, 98, 90, 97, 91, 92, 91, 99, 103, 106, 106, 105],
    [99, 100, 95, 101, 90, 101, 106, 105, 108, 107, 111, 136, 111, 142, 128, 107, 131, 109, 113, 116, 115, 113, 106, 108, 111, 100, 103, 113, 112, 110, 111, 107, 107, 114, 115, 114, 106, 109, 116, 114, 111, 113, 113, 107, 108, 110, 114, 108, 113, 112, 119, 120, 115, 114, 116],
];
const TITLE_ACROSS: usize = 55;
const TITLE_DOWN: usize = 10;

/// Where [`TITLE`] is, in parts of the screen's height: left, top, width,
/// height.
const TITLE_AT: [f64; 4] = [
    360.0 / 2160.0,
    226.0 / 2160.0,
    440.0 / 2160.0,
    76.0 / 2160.0,
];
/// How far it may be from there: a window's size rounds differently.
const TITLE_SLACK: f64 = 12.0 / 2160.0;
/// How alike it has to be, 1 being the same. The two real screenshots are
/// 0.99 alike; the likest other place on a whole screenshot was 0.56.
const ALIKE: f64 = 0.8;

/// Where the list's names are. A tall row (six runes) has its name below the
/// runes, and the longest one, "1x Hedgewitch Assandra's Rune of Wisdom",
/// begins at 0.157: this once began at 0.160, so its "1" was cut off and it
/// never had a price (Ches, 2026-12-29). It begins between the second rune
/// and the third, not further left: up to five runes have the name beside
/// them, and a rune read as letters may join it.
const LIST_AT: [f64; 4] = [0.1245, 0.138, 0.3815, 0.517];
/// The names' right end, which they are all lined up on.
const NAMES_END: f64 = 0.496;
/// How far from that a line may end and still be a name: the runes of a tall
/// row end far short of it.
const END_SLACK: f64 = 0.02;

/// Where the prices go: just right of the rows.
pub const PRICES_LEFT: f64 = 0.506;

fn spot(at: [f64; 4], height: i32) -> Spot {
    let part = |v: f64| (v * f64::from(height)).round() as i32;
    Spot {
        x: part(at[0]),
        y: part(at[1]),
        width: part(at[2]),
        height: part(at[3]),
    }
}

/// The part of a screen `height` pixels high to look at for [`is_open`].
pub fn title_spot(height: i32) -> Spot {
    let [x, y, w, h] = TITLE_AT;
    let by = TITLE_SLACK;
    spot([x - by, y - by, w + 2.0 * by, h + 2.0 * by], height)
}

/// The part with the rewards' names, for [`rewards`].
pub fn list_spot(height: i32) -> Spot {
    spot(LIST_AT, height)
}

/// Whether the page is open, by the picture (RGBA, `width` pixels across) of
/// [`title_spot`].
pub fn is_open(width: usize, rgba: &[u8]) -> bool {
    likeness(width, rgba) >= ALIKE
}

/// How alike the picture and the page's title are, where they are most alike.
fn likeness(width: usize, rgba: &[u8]) -> f64 {
    let pixels = rgba.as_chunks::<4>().0;
    let height = pixels.len() / width.max(1);
    let slack = TITLE_SLACK / (TITLE_AT[3] + 2.0 * TITLE_SLACK) * height as f64;
    let (across, down) = (
        (width as f64 - 2.0 * slack) / TITLE_ACROSS as f64,
        (height as f64 - 2.0 * slack) / TITLE_DOWN as f64,
    );
    if across < 1.0 || down < 1.0 {
        return 0.0;
    }
    // Sums from the top left corner, so that any box's is had at once.
    let mut sums = vec![0u64; (width + 1) * (height + 1)];
    for (y, row) in pixels.chunks_exact(width).enumerate() {
        let mut so_far = 0;
        for (x, &[r, g, b, _]) in row.iter().enumerate() {
            so_far += (299 * u64::from(r) + 587 * u64::from(g) + 114 * u64::from(b)) / 1000;
            sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + so_far;
        }
    }
    let sum = |x0: usize, y0: usize, x1: usize, y1: usize| {
        let at = |x: usize, y: usize| sums[y * (width + 1) + x];
        (at(x1, y1) + at(x0, y0) - at(x0, y1) - at(x1, y0)) as f64
    };
    let title: Vec<f64> = TITLE.iter().flatten().map(|&v| f64::from(v)).collect();
    let mut best = 0.0f64;
    // Every pixel on a small screen, every third on a 4K one: a box is
    // eight across there, and half a step off costs little.
    let step = (across / 3.0).max(1.0);
    let steps = (2.0 * slack / step) as usize;
    for dy in 0..=steps {
        for dx in 0..=steps {
            let (left, top) = (dx as f64 * step, dy as f64 * step);
            let mut seen = Vec::with_capacity(title.len());
            for j in 0..TITLE_DOWN {
                for i in 0..TITLE_ACROSS {
                    let x = |i: usize| ((left + i as f64 * across).round() as usize).min(width);
                    let y = |j: usize| ((top + j as f64 * down).round() as usize).min(height);
                    let (x0, y0, x1, y1) = (x(i), y(j), x(i + 1), y(j + 1));
                    let area = ((x1 - x0) * (y1 - y0)).max(1) as f64;
                    seen.push(sum(x0, y0, x1, y1) / area);
                }
            }
            best = best.max(alike(&title, &seen));
        }
    }
    best
}

/// How alike two pictures are in shape, 1 being the same but for how bright
/// and how pale.
fn alike(a: &[f64], b: &[f64]) -> f64 {
    let middle = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (ma, mb) = (middle(a), middle(b));
    let (mut both, mut sa, mut sb) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        let (a, b) = (a - ma, b - mb);
        both += a * b;
        sa += a * a;
        sb += b * b;
    }
    if sa * sb < 1e-6 {
        return 0.0;
    }
    both / (sa * sb).sqrt()
}

/// Whether the list looks different from when it was last read (two pictures
/// of [`list_spot`], RGBA): scrolled, or another remnant's. A few pixels don't
/// count: the smallest change to look for is one short name for another.
pub fn changed(before: &[u8], now: &[u8]) -> bool {
    if before.len() != now.len() {
        return true;
    }
    // One pixel in eleven: enough for a name, and no whole picture to go
    // through five times a second.
    let pairs = before.as_chunks::<4>().0.iter().zip(now.as_chunks::<4>().0);
    let (mut looked, mut differ) = (0, 0);
    for (a, b) in pairs.step_by(11) {
        looked += 1;
        differ += usize::from(a[1].abs_diff(b[1]) > 40);
    }
    differ * 2000 > looked
}

/// A reward on the page.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Reward {
    /// As the Runeshape Rewards tab names it ("3x Greater Exalted Orb");
    /// `None` for one without a price there: a random unique, or a name that
    /// couldn't be made out.
    pub name: Option<String>,
    /// The middle of its name, in pixels from the screen's top.
    pub middle: f32,
}

/// What the words read in a row of the page say.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    /// This reward, as [`Reward::name`] has it.
    Priced(String),
    /// One that has no price: a random unique, a Verisium Pile.
    Unpriced,
    /// Nobody can tell: worth another look.
    Unsure,
}

/// What `lines`, read in [`list_spot`] of a screen `height` pixels high, say
/// `row` is.
pub fn read(lines: &[Text], row: &Row, height: i32) -> Read {
    let inside = |l: &&Text| {
        let middle = l.area.y + l.area.h / 2.0 - row.name.y as f32;
        (0.0..row.name.height as f32).contains(&middle)
    };
    let own: Vec<Text> = lines.iter().filter(inside).cloned().collect();
    let name = rewards(&own, height).into_iter().find_map(|r| r.name);
    match name {
        Some(name) => Read::Priced(name),
        None if own.iter().any(|l| is_unpriced(&l.text)) => Read::Unpriced,
        None => Read::Unsure,
    }
}

/// `row` as a reward, `read` being what its words say. Its place is where the
/// row was found, not where Windows says the words were: that was off when it
/// took the page for tilted ([`crate::rune_rows`]).
pub fn reward(row: &Row, read: Read, height: i32) -> Reward {
    Reward {
        name: match read {
            Read::Priced(name) => Some(name),
            Read::Unpriced | Read::Unsure => None,
        },
        middle: list_spot(height).y as f32 + row.middle,
    }
}

/// The rewards in the lines read in [`list_spot`] of a screen `height`
/// pixels high, top to bottom.
pub fn rewards(lines: &[Text], height: i32) -> Vec<Reward> {
    let list = list_spot(height);
    let high = f64::from(height);
    let mut rewards: Vec<Reward> = lines
        .iter()
        .filter(|line| {
            let end = f64::from(list.x) + f64::from(line.area.x + line.area.w);
            (end / high - NAMES_END).abs() < END_SLACK
        })
        .filter_map(|line| {
            // Words that end where the names do are a row, even when nobody
            // can tell which: said to have no price, so that it doesn't look
            // forgotten. Less than a short word is a stain.
            let unknown = (letters(&line.text).len() >= 4).then_some(None);
            let alone = known(&line.text);
            // Only when it isn't enough by itself: what is before it may as
            // well be runes.
            let name = if matches!(alone, Some(Some(_))) {
                alone
            } else {
                let whole = known(&whole_row(line, lines, height)).filter(Option::is_some);
                whole.or(alone).or(unknown)
            };
            Some(Reward {
                name: name?,
                middle: list.y as f32 + line.area.y + line.area.h / 2.0,
            })
        })
        .collect();
    rewards.sort_by(|a, b| a.middle.total_cmp(&b.middle));
    rewards
}

/// A line's text with what else was read left of it in its row: "Skill:" is
/// a line of its own now and then.
fn whole_row(line: &Text, lines: &[Text], height: i32) -> String {
    let middle = |l: &Text| l.area.y + l.area.h / 2.0;
    // Rows are 0.043 of the screen's height apart.
    let near = height as f32 * 0.01;
    let mut row: Vec<&Text> = lines
        .iter()
        .filter(|l| (middle(l) - middle(line)).abs() < near && l.area.x <= line.area.x)
        .collect();
    row.sort_by(|a, b| a.area.x.total_cmp(&b.area.x));
    let texts: Vec<&str> = row.iter().map(|l| l.text.as_str()).collect();
    texts.join(" ")
}

/// Which reward a line of the page names, `Some(None)` for one that can't be
/// priced; `None` if it isn't a reward at all.
///
/// The page writes "3x Greater Exalted Orb", "Skill: Rain of Blades" and
/// "Support: Runic Infusion". A letter in six may be misread, but nothing is
/// guessed: a wrong price is worse than none, so a line two rewards fit
/// equally well, or an amount the page never gives, has no price.
///
/// Windows often reads the thin "1" of "1x" as nothing at all, depending on
/// how bright the picture is, and then the same row had a price only while
/// the mouse lit it up (Ches, 2026-12-29). The name is still enough where the
/// page gives that reward in one amount only.
fn known(line: &str) -> Option<Option<String>> {
    let words = words(line);
    let only = |l: &Listed| l.support.is_none() && l.amounts.len() == 1;
    let one_amount = |l: &Listed| runeshape::row_name(&l.name, l.amounts[0]);
    let mut unread = None;
    // Whatever was read before the amount or the kind is a rune.
    for (i, word) in words.iter().enumerate() {
        let rest = words[i + 1..].concat();
        if letters(&rest).len() < 3 {
            break;
        }
        let kind = letters(word);
        let gem = [("SKILL", false), ("SUPPORT", true)]
            .into_iter()
            .find(|(k, _)| distance(k, &kind) <= 1);
        if let Some((_, support)) = gem {
            return Some(closest(&rest, |l| l.support == Some(support)).map(|l| l.name.clone()));
        }
        // A rune before the amount can look like one: the last one counts.
        let another = words.get(i + 1).is_some_and(|w| amount(w).is_some());
        if let Some(amount) = amount(word).filter(|_| !another) {
            // "1x Uncut Skill Gem": the amount came first, so it's no gem.
            let found = closest(&rest, |l| l.support.is_none());
            return Some(
                found
                    .filter(|l| l.amounts.contains(&amount))
                    .map(|l| runeshape::row_name(&l.name, amount)),
            );
        }
        if unread_amount(word) {
            // Looked for among them all: "x Exalted Orb" must not become the
            // likest of those with one amount.
            let found = closest(&rest, |l| l.support.is_none()).filter(|l| only(l));
            if found.is_some() {
                return Some(found.map(one_amount));
            }
            // A rune may look like that too, so what follows still counts.
            unread = Some(None);
        }
    }
    // Not even the x: the whole line has to be the name then, and nothing may
    // be missing before it ("Farrul's" of "Farrul's Rune of the Hunt").
    let end_of_another = |l: &Listed| {
        (runeshape::listed().iter()).any(|o| o.name != l.name && o.name.ends_with(&l.name))
    };
    if let Some(found) = closest(line, |_| true).filter(|l| only(l) && !end_of_another(l)) {
        return Some(Some(one_amount(found)));
    }
    is_unpriced(line).then_some(None).or(unread)
}

/// Whether a line is one of the rewards that have no price, nor an amount
/// before them.
fn is_unpriced(line: &str) -> bool {
    let all = letters(line);
    ["VERISIUMPILE", "UNIQUE"].iter().any(|w| all.contains(w))
}

/// A line's words, with an amount apart from what follows it: "3xGreater"
/// and "3 x Greater" are read now and then.
fn words(line: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in line.split_whitespace() {
        // Its x is small and the name's first letter is a capital.
        let glued = word
            .find(['x', '×'])
            .map(|x| word.split_at(x + word[x..].chars().next().map_or(1, char::len_utf8)))
            .filter(|(n, _)| amount(n).is_some() || unread_amount(n))
            .filter(|(_, name)| name.starts_with(char::is_uppercase));
        if let Some((n, name)) = glued {
            words.extend([n.to_owned(), name.to_owned()]);
        } else if let (true, Some(last)) = (
            ["x", "X", "×"].contains(&word),
            // Not on to a rune.
            words.last_mut().filter(|w| digits(w).is_some()),
        ) {
            last.push('x');
        } else {
            words.push(word.to_owned());
        }
    }
    words
}

/// "3x" as a number. The game's old-style 1 and 0 look like letters, and are
/// read as such.
fn amount(word: &str) -> Option<u32> {
    // A speck before it is read as a quote mark.
    let word = word.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '|' && c != '!');
    let number = word.strip_suffix(['x', 'X', '×'])?;
    if number.is_empty() || number.chars().count() > 2 {
        return None;
    }
    digits(number)?.parse().ok()
}

/// Whether a word is an amount whose number wasn't read: "x", "?x".
fn unread_amount(word: &str) -> bool {
    amount(word).is_none()
        && word
            .strip_suffix(['x', 'X', '×'])
            .is_some_and(|number| number.chars().count() <= 2)
}

/// Digits, with the letters they are misread as put right.
fn digits(text: &str) -> Option<String> {
    text.chars()
        .map(|c| match c {
            '0'..='9' => Some(c),
            'l' | 'I' | 'i' | '|' | '!' => Some('1'),
            'o' | 'O' => Some('0'),
            _ => None,
        })
        .collect()
}

/// The level in "Thaumaturgic Flux (Level 18)": names that are the same but
/// for that aren't told apart by their letters.
fn level(name: &str) -> Option<u32> {
    let at = name.to_ascii_lowercase().rfind("level")?;
    let number: String = name[at + 5..]
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    digits(&number)?.parse().ok()
}

/// A name's letters to compare by. A small L and a capital I look the same in
/// print, and Windows mixes them up most.
fn key(name: &str) -> String {
    letters(name).replace('I', "L")
}

/// The one reward of those `wanted` whose name `read` is, if one is close
/// enough and no other is as close.
fn closest(read: &str, wanted: impl Fn(&Listed) -> bool) -> Option<&'static Listed> {
    static LISTED: OnceLock<Vec<(String, Option<u32>, Listed)>> = OnceLock::new();
    let listed = LISTED.get_or_init(|| {
        let all = runeshape::listed().into_iter();
        all.map(|l| (key(&l.name), level(&l.name), l)).collect()
    });
    let (read, read_level) = (key(read), level(read));
    let mut fits: Vec<(usize, &Listed)> = listed
        .iter()
        .filter(|(_, level, l)| wanted(l) && *level == read_level)
        .map(|(name, _, l)| (distance(name, &read), name.len(), l))
        .filter(|(far, long, _)| far * 6 <= *long)
        .map(|(far, _, l)| (far, l))
        .collect();
    fits.sort_by_key(|(far, _)| *far);
    match fits.as_slice() {
        [(a, _), (b, _), ..] if a == b => None,
        [(_, l), ..] => Some(l),
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::death::Area;

    /// The title as a picture for a screen `height` high, `off` parts of its
    /// size away from its place, each light changed by `look`.
    fn picture(height: i32, off: f64, look: impl Fn(f64) -> f64) -> (usize, Vec<u8>) {
        let spot = title_spot(height);
        let slack = TITLE_SLACK * f64::from(height);
        let (across, down) = (
            TITLE_AT[2] * f64::from(height) / TITLE_ACROSS as f64,
            TITLE_AT[3] * f64::from(height) / TITLE_DOWN as f64,
        );
        let mut rgba = Vec::new();
        for y in 0..spot.height {
            for x in 0..spot.width {
                let i = (f64::from(x) - slack * (1.0 + off)) / across;
                let j = (f64::from(y) - slack * (1.0 + off)) / down;
                let v = TITLE[(j.max(0.0) as usize).min(TITLE_DOWN - 1)]
                    [(i.max(0.0) as usize).min(TITLE_ACROSS - 1)];
                let v = look(f64::from(v)).clamp(0.0, 255.0) as u8;
                rgba.extend([v, v, v, 255]);
            }
        }
        (spot.width as usize, rgba)
    }

    #[test]
    fn the_title_is_known_at_every_size_and_brightness() {
        for height in [2160, 1440, 1080, 720] {
            for off in [-0.8, 0.0, 0.8] {
                let (width, rgba) = picture(height, off, |v| v);
                assert!(is_open(width, &rgba), "{height}, {off} off");
            }
            // As HDR shows it: paler, and the brightest cut off.
            let (width, rgba) = picture(height, 0.0, |v| 60.0 + v * 1.2);
            assert!(is_open(width, &rgba), "{height}, washed out");
            // Something else there: the same lights the wrong way round.
            let (width, mut rgba) = picture(height, 0.0, |v| v);
            rgba.reverse();
            assert!(!is_open(width, &rgba), "{height}, upside down");
            rgba.fill(90);
            assert!(!is_open(width, &rgba), "{height}, all one colour");
        }
        assert!(!is_open(0, &[]));
    }

    #[test]
    fn a_reward_is_known_by_its_words() {
        let name = |line| known(line).flatten();
        let is = |line, reward: &str| assert_eq!(name(line).as_deref(), Some(reward), "{line}");
        is("1x Vorana's Saga", "Vorana's Saga");
        is("3x Greater Exalted Orb", "3x Greater Exalted Orb");
        is("Skill: Rain of Blades", "Rain of Blades");
        is("Support: Fist Of Kalguur", "Fist Of Kalguur");
        // Misread, as words on a picture are.
        is("Ix Uhtred's Saga", "Uhtred's Saga");
        is("lx OIroth's Saga", "Olroth's Saga");
        is("IOx Divine Orb", "10x Divine Orb");
        is("3xGreater Exalted Orb", "3x Greater Exalted Orb");
        is("3 x Chaos Orb", "3x Chaos Orb");
        is("Skill Hollow SheII", "Hollow Shell");
        // A rune before it.
        is("% Yo Skill: Voltaic Barrier", "Voltaic Barrier");
        // Told apart by the level alone.
        is(
            "1x Thaumaturgic Flux (Level 18)",
            "Thaumaturgic Flux (Level 18)",
        );
        is(
            "1x Uncut Skill Gem (Level 20)",
            "Uncut Skill Gem (Level 20)",
        );
    }

    /// As Windows read Ches's own page, brightened: the "1" was gone.
    #[test]
    fn a_reward_whose_amount_was_not_read_is_known_where_there_is_only_one() {
        let is = |line, reward: Option<&str>| {
            assert_eq!(known(line), Some(reward.map(str::to_owned)), "{line}");
        };
        let claws = Some("The Greatwolf's Rune of Claws");
        is("x The Greatwolf's Rune of Claws", claws);
        is("?x The Greatwolf's Rune of Claws", claws);
        is("xThe Greatwolf's Rune of Claws", claws);
        is("%o x The Greatwolf's Rune of Claws", claws);
        is("The Greatwolf's Rune of Claws", claws);
        // By threes only.
        is("x Perfect Regal Orb", Some("3x Perfect Regal Orb"));
        // One, two, three or ten: not to be known.
        is("x Divine Orb", None);
        is("x Greater Exalted Orb", None);
        // A rune that looks like an x, before an amount that was read.
        is("x 3x Greater Exalted Orb", Some("3x Greater Exalted Orb"));
        // As Windows read the runes beside the name.
        is("•X lx The Greatwolf's Rune of Claws", claws);
        is("•X 'IX The Greatwolf's Rune of Claws", claws);
        is("lx 3x Greater Exalted Orb", Some("3x Greater Exalted Orb"));
        // "Farrul's Rune of the Hunt" is another one, and its start may be
        // what wasn't read.
        is("x Rune of the Hunt", Some("Rune of the Hunt"));
        assert_eq!(known("Rune of the Hunt"), None);
        is(
            "Fcrrvl's Rune of the Hunt",
            Some("Farrul's Rune of the Hunt"),
        );
    }

    #[test]
    fn a_row_nobody_can_read_still_has_a_place() {
        let list = list_spot(2160);
        let line = |text: &str| Text {
            text: text.into(),
            area: Area {
                x: 871.0 - list.x as f32,
                y: 40.0,
                w: 200.0,
                h: 30.0,
            },
        };
        let found = rewards(&[line("Gr##t w0lfs Runc cf")], 2160);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, None);
        assert_eq!(rewards(&[line("% lx")], 2160), []);
    }

    #[test]
    fn a_row_read_in_two_pieces_is_put_together() {
        let line = |text: &str, x: f32, y: f32| Text {
            text: text.into(),
            area: Area {
                x,
                y,
                w: 802.0 - x,
                h: 38.0,
            },
        };
        let lines = [
            line("Explosive Transmutation", 420.0, 600.0),
            // Its own height differs a little: other letters. (Its right end
            // doesn't matter here, only that it isn't the names'.)
            Text {
                area: Area {
                    w: 90.0,
                    ..line("", 310.0, 606.0).area
                },
                text: "Skill:".into(),
            },
            line("Skill: Hollow Shell", 480.0, 505.0),
        ];
        let found = rewards(&lines, 2160);
        let names: Vec<_> = found.iter().map(|r| r.name.as_deref()).collect();
        assert_eq!(
            names,
            [Some("Hollow Shell"), Some("Explosive Transmutation")]
        );
    }

    /// The rows say where the prices go, and what is read outside of them (a
    /// tooltip, the page's drawings) is nobody's.
    #[test]
    fn a_row_has_what_was_read_in_it_and_its_own_place() {
        let list = list_spot(2160);
        let line = |text: &str, middle: f32| Text {
            text: text.into(),
            area: Area {
                x: 871.0 - list.x as f32,
                y: middle - 15.0,
                w: 200.0,
                h: 30.0,
            },
        };
        let row = |y: i32| Row {
            name: Spot {
                x: 0,
                y,
                width: 815,
                height: 56,
            },
            middle: y as f32 + 20.0,
        };
        let lines = [
            line("lx Vorana's Saga", 126.0),
            line("3x Regal Orb", 200.0),
            line("Unique Sword", 288.0),
            line("Vor", 445.0),
        ];
        let saga = read(&lines, &row(100), 2160);
        assert_eq!(saga, Read::Priced("Vorana's Saga".into()));
        assert_eq!(read(&lines, &row(260), 2160), Read::Unpriced);
        assert_eq!(read(&lines, &row(420), 2160), Read::Unsure);
        assert_eq!(read(&lines, &row(600), 2160), Read::Unsure);
        let shown = reward(&row(100), saga, 2160);
        assert_eq!(shown.name.as_deref(), Some("Vorana's Saga"));
        assert_eq!(shown.middle, list.y as f32 + 120.0);
        assert_eq!(reward(&row(600), Read::Unsure, 2160).name, None);
    }

    /// The longest name there is, where it is on Ches's screen.
    #[test]
    fn the_longest_name_is_inside_the_part_that_is_read() {
        assert!(list_spot(2160).x < 340 - 5);
    }

    #[test]
    fn what_has_no_price_is_said_to_have_none_and_never_guessed() {
        let none = |line| assert_eq!(known(line), Some(None), "{line}");
        none("Verisium Pile");
        none("Unique Ring");
        none("5x Random Currency");
        // Which one can't be told.
        none("1x Uncut Skill Gem");
        none("1x Thaumaturgic Flux (Level 4)");
        // The page gives it by threes only: the amount was misread.
        none("1x Perfect Regal Orb");
        // As close to Stone as to Storm.
        none("1x Store Rune");
        // Not a reward.
        assert_eq!(known("Runeshape Combinations"), None);
        assert_eq!(known("% lx"), None);
        assert_eq!(known(""), None);
    }

    #[test]
    fn only_lines_that_end_with_the_names_are_rewards() {
        let list = list_spot(2160);
        let line = |text: &str, end: f32, y: f32| Text {
            text: text.into(),
            area: Area {
                x: end - 200.0 - list.x as f32,
                y,
                w: 200.0,
                h: 30.0,
            },
        };
        let lines = [
            line("3x Greater Exalted Orb", 1071.0, 270.0),
            line("1x Vorana's Saga", 1071.0, 105.0),
            // An item's tooltip over the page.
            line("1x Chaos Orb", 900.0, 400.0),
        ];
        let found = rewards(&lines, 2160);
        let names: Vec<_> = found.iter().map(|r| r.name.as_deref().unwrap()).collect();
        assert_eq!(names, ["Vorana's Saga", "3x Greater Exalted Orb"]);
        assert_eq!(found[0].middle, list.y as f32 + 120.0);
    }

    #[test]
    fn another_name_is_a_change_and_a_flicker_is_not() {
        let before = vec![200u8; 4 * 700 * 1000];
        assert!(!changed(&before, &before));
        let mut now = before.clone();
        now[..4 * 100].fill(0);
        assert!(!changed(&before, &now), "a hundred pixels");
        // A short name's letters.
        now[..4 * 1500].fill(0);
        assert!(changed(&before, &now));
        assert!(changed(&before, &before[..400]), "another size");
    }
}
