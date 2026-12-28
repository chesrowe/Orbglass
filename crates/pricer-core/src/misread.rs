//! Words that may be misread or mistyped, compared: the text Windows reads
//! off a picture ([`crate::death`], [`crate::boss_watch`]), and a stat's name
//! typed by hand ([`crate::free_search`]).

/// The letters of a text, as capitals: what is left to compare once the
/// marks and stray digits of a misread are gone.
pub fn letters(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// How many letters to change, add or drop to get from `a` to `b`.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let changed = corner + usize::from(ca != *cb);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
