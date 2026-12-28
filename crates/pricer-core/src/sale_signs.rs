//! Signs in the game's log that something in the player's shop sold.
//!
//! The game shows a note with the item and the price, and logs neither
//! (looked for on 2026-12-28 in a year and a half of one player's log). What
//! it does log is Ange, who runs the shop, saying one of a few lines
//! ([`LINES`]), and the buyer coming and going: buying from a shop takes the
//! buyer to the seller's hideout.
//!
//! How far to trust that, out of that log's December: of 70 such lines 33
//! came within two minutes of somebody arriving, and in 30 of those the
//! visitor left again within two minutes. 58 more visitors came and Ange
//! said nothing: they only looked, so a visit alone means nothing. The
//! player, asked, said the same: her line, somebody in and out again, and an
//! item gone from the shop is a sale. That is a [`Sign`] that is `sure`; the
//! item gone is [`crate::shop::Shop::take_signs`]'s part.
//!
//! Most of the other lines came as the player got home: sold while they were
//! away, it seems. Nobody is seen then, and Ange also runs the currency
//! exchange, so those may be about an order: not `sure`, and only ever a hint.
//!
//! No name is kept: who bought it is nobody's business but the game's.

use crate::client_log::{Event, Line, LogTime};

/// Who speaks for the shop.
const SPEAKER: &str = "Ange";

/// What she says when something sold. Her other lines are about listing an
/// item, changing its price or placing an order. English only, as is all
/// the app reads of the log.
///
/// "Shipment... sent!" sounds like something else, but in that log it came
/// just as the others do: 10 of 22 times seconds after somebody arrived.
const LINES: [&str; 5] = [
    "Sold it!",
    "I have a buyer!",
    "Good news!",
    "Good news for you!",
    "Shipment... sent!",
];

/// A visitor who came at most this long before the line is taken for the
/// buyer. Most lines came within ten seconds, the slowest known sale 88
/// seconds after. A friend sharing the hideout has mostly been there longer.
const JUST_CAME: i64 = 120;

/// Something seems to have sold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sign {
    /// When Ange said so, by the log's clock.
    pub at: LogTime,
    /// The buyer was seen to come and go.
    pub sure: bool,
}

/// Reads the log's lines, in order, for signs.
#[derive(Debug, Default)]
pub struct Reader {
    /// Who is in the player's area, and since when.
    here: Vec<(String, i64)>,
    /// Ange's lines whose visitor, one of these, is still here.
    waiting: Vec<(LogTime, Vec<String>)>,
}

impl Reader {
    /// The signs this line completes: a sale is `sure` only once the buyer
    /// has left, so it comes some seconds after Ange's line.
    pub fn line(&mut self, line: &Line) -> Vec<Sign> {
        let Some(at) = line.time else {
            return Vec::new();
        };
        match &line.event {
            Event::Joined { name } => {
                self.here.retain(|(n, _)| n != name);
                self.here.push((name.clone(), at.seconds()));
            }
            Event::Left { name } => {
                self.here.retain(|(n, _)| n != name);
                // One visitor buys one thing at a time, but may buy several
                // in one visit: every line waiting for them is answered.
                let (done, still) = std::mem::take(&mut self.waiting)
                    .into_iter()
                    .partition(|(_, who)| who.contains(name));
                self.waiting = still;
                return signs(done, true);
            }
            // The player went elsewhere (or the game was started again): who
            // came and went after that isn't seen, so it stays a hint.
            Event::AreaGenerated { .. } | Event::GameStarted => {
                self.here.clear();
                return signs(std::mem::take(&mut self.waiting), false);
            }
            Event::Speech { speaker, text }
                if speaker == SPEAKER && LINES.contains(&text.trim()) =>
            {
                let now = at.seconds();
                let came: Vec<String> = (self.here.iter())
                    .filter(|(_, since)| (0..=JUST_CAME).contains(&(now - since)))
                    .map(|(name, _)| name.clone())
                    .collect();
                if came.is_empty() {
                    return vec![Sign { at, sure: false }];
                }
                self.waiting.push((at, came));
            }
            _ => {}
        }
        Vec::new()
    }
}

fn signs(said: Vec<(LogTime, Vec<String>)>, sure: bool) -> Vec<Sign> {
    said.into_iter().map(|(at, _)| Sign { at, sure }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_log::parse_line;

    /// The signs in log lines, each `time message`, as (time, sure).
    fn read(lines: &[&str]) -> Vec<(String, bool)> {
        let mut reader = Reader::default();
        lines
            .iter()
            .flat_map(|l| {
                let (time, message) = l.split_once(' ').unwrap();
                let level = if message.starts_with("Generating") {
                    "DEBUG"
                } else {
                    "INFO"
                };
                let line = format!("2026/12/26 {time} 1 a [{level} Client 1] {message}");
                reader.line(&parse_line(&line).unwrap())
            })
            .map(|s| (s.at.to_string()[11..].to_owned(), s.sure))
            .collect()
    }

    /// The one sale the player had confirmed when this was written, as the
    /// log has it (the buyer's name changed).
    #[test]
    fn a_buyer_in_and_out_is_a_sure_sign() {
        let seen = read(&[
            "19:42:16 : Some_Buyer has joined the area.",
            "19:43:44 Ange: Good news for you!",
            "19:44:00 : Some_Buyer has left the area.",
        ]);
        assert_eq!(seen, [("19:43:44".to_owned(), true)]);
    }

    #[test]
    fn a_visitor_who_only_looks_is_no_sign() {
        let seen = read(&[
            "10:00:00 : Looker has joined the area.",
            "10:00:20 : Looker has left the area.",
            // About listing something, not selling it.
            "10:01:00 Ange: Someone is bound to buy that.",
            // Somebody else, saying the same words.
            "10:02:00 Doryani: Good news!",
        ]);
        assert_eq!(seen, []);
    }

    #[test]
    fn a_sale_nobody_was_seen_for_is_only_a_hint() {
        let seen = read(&[
            // Home, and told at once.
            "10:00:00 Generating level 65 area \"HideoutFelled\" with seed 1",
            "10:00:01 Ange: Sold it!",
            // A friend here all along isn't the buyer, though they leave.
            "11:00:00 : Friend has joined the area.",
            "11:30:00 Ange: I have a buyer!",
            "11:30:05 : Friend has left the area.",
            // The player leaves before the visitor does.
            "12:00:00 : Buyer has joined the area.",
            "12:00:05 Ange: Shipment... sent!",
            "12:00:20 Generating level 80 area \"MapRazedFields\" with seed 2",
            "12:00:30 : Buyer has left the area.",
        ]);
        let hint = |t: &str| (t.to_owned(), false);
        assert_eq!(seen, [hint("10:00:01"), hint("11:30:00"), hint("12:00:05")]);
    }

    /// Two buyers at once: each line waits for one who could have bought.
    #[test]
    fn two_sales_are_two_signs() {
        let seen = read(&[
            "10:00:00 : One has joined the area.",
            "10:00:03 Ange: Sold it!",
            "10:00:04 : Two has joined the area.",
            "10:00:05 : One has left the area.",
            "10:00:07 Ange: Good news!",
            "10:00:09 : Two has left the area.",
        ]);
        let sure = |t: &str| (t.to_owned(), true);
        assert_eq!(seen, [sure("10:00:03"), sure("10:00:07")]);
    }
}
