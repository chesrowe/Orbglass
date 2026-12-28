//! "Orbglass Agent": what the app gives Claude to work with, and what it lets
//! Claude do.
//!
//! The chat (Ches, 2026-12-26: mostly for friends, so that they can ask
//! without going through Ches) is worth having only if Claude answers from
//! the player's own character and today's prices, not from memory. So each
//! question goes to Claude's API with a list of tools, and every tool is
//! one of the app's own commands, the same ones agents use from the
//! command line. This module is the pure half: what the tools are
//! ([`tools`]), what a call to one becomes ([`step`]), how an answer is cut
//! down to size ([`compact`]), what is
//! said beside a rune that can never be taken out ([`bound`]), which items it names ([`goods`]), a skill
//! rotation in Claude's words ([`rotation`]), which
//! currencies ([`coins`]), what it
//! all costs ([`cost`]), what is remembered of the player ([`memory`]) and
//! what a bug report says ([`report`]). `pricer-net`'s `claude` talks to the API, and
//! `pricer-app`'s `ask` runs the commands.
//!
//! One tool isn't the app's: Anthropic's own web search ([`WEB_SEARCH`]),
//! which runs on their side.
//!
//! Three rules hold here, in code and not only in the prompt, because what
//! Claude reads (an item's text, a listing, a web page) is written by other
//! people:
//!
//! - Claude names a tool and its values, never a command line: each value
//!   is checked and put after its own flag ([`step`]), so none can become
//!   another flag, a file to read or a place to write.
//! - Looking is free, changing asks: a change to the build, a new or
//!   changed rotation, something to remember and a bug report come out as a
//!   [`Proposal`], which the player sees and answers. There is no tool that saves anything.
//! - Nothing here can reach the game, the POESESSID or GGG's sign-in.

/// What a player reads this chat called: its window, the menu, the hotkeys
/// (Ches, 2026-12-28; "Ask Claude" before). In the code it stays `ask`, and
/// Claude is still named where a player should know who answers, and who they
/// pay: on the key's screen and beside the two models.
pub const NAME: &str = "Orbglass Agent";

pub mod bound;
pub mod coins;
pub mod compact;
pub mod cost;
pub mod goods;
pub mod memory;
pub mod report;
pub mod rotation;
mod tools;

pub use tools::{Proposal, Run, Step, Tool, doing, step, tools};

/// Claude's instructions. The same bytes for everyone and every question:
/// the API remembers the start of a request that doesn't change (prompt
/// caching) and charges a tenth or less for it, so nothing that varies
/// (the date, the character, the app's version) may be put in here.
///
/// Two files read as one. `game-rules.md` is the list of what Claude got
/// wrong about the game, or would (Ches, 2026-12-27: it had told Ches to buy
/// a dagger and replace a rune that can't be replaced). It is a file of its
/// own because it is meant to grow: whenever a player catches another wrong
/// assumption, it becomes one more line there, checked first.
pub const INSTRUCTIONS: &str = concat!(
    include_str!("instructions.md"),
    "\n",
    include_str!("game-rules.md")
);

/// Said to Claude after [`INSTRUCTIONS`]: the version the game is at now
/// (Ches, 2026-12-27: it must go by 1.0, on the web and from memory). The
/// instructions name 1.0 themselves; this is what keeps them true once the
/// game moves on, so it comes from the data the app works with, and it is a
/// text of its own so that the long one stays the same bytes.
pub fn game_now(version: &str) -> String {
    format!(
        "The game is at version {version} now (its small patches, such as \
         {version}.1, aside): use that one in web searches, and go by nothing \
         older without saying so."
    )
}

/// The name Anthropic's web search goes by, in the API and in
/// [`doing`]. It is no [`Tool`]: Anthropic runs it, nothing of it comes to
/// [`step`], and so nothing a page says can come out as a [`Proposal`]
/// without Claude making one, which waits for the player like any other.
pub const WEB_SEARCH: &str = "web_search";

/// The most web searches for one question. Each costs the player a cent and
/// what Claude reads of it about as much again; the API holds Claude to it.
pub const MOST_SEARCHES: u32 = 4;

/// What the chat offers before anything is asked. Someone who has never
/// typed to an AI needs to see what sort of thing works.
pub const STARTERS: [&str; 4] = [
    "What should I fix first on my character?",
    "How can I do more damage to bosses?",
    "Why do I keep dying?",
    "What's the best upgrade I can buy for 5 divine?",
];

/// A piece of an answer's line, for drawing: Claude writes a skill, gem or
/// enemy debuff as `[[Viper Strike]]`, so the window can put its icon
/// beside it (every skill and debuff the app names has one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Bold(String),
    /// A skill, gem or debuff by its name in the game.
    Named(String),
    /// An item the app can show ([`goods::Goods::find`]): a link.
    Item(String),
}

/// A line of an answer, as the window lays it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub bullet: bool,
    pub heading: bool,
    pub pieces: Vec<Piece>,
}

/// An answer's text as lines to draw. Only what [`INSTRUCTIONS`] allows is
/// understood (bullets, bold, names); a heading is taken too, as models
/// write them out of habit. Everything else shows as it was written. A
/// marker still open (the answer is still arriving) stays plain text.
/// [`goods::linked`] is this with the items as links.
pub fn lines(text: &str) -> Vec<Line> {
    text.lines()
        .map(|raw| {
            let line = raw.trim();
            let heading = line.starts_with('#');
            let bullet = line.starts_with("- ") || line.starts_with("* ");
            let rest = if heading {
                line.trim_start_matches('#').trim_start()
            } else if bullet {
                line[2..].trim_start()
            } else {
                line
            };
            Line {
                bullet,
                heading,
                pieces: pieces(rest),
            }
        })
        .collect()
}

fn pieces(mut rest: &str) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut plain = String::new();
    while !rest.is_empty() {
        let marked = [("[[", "]]"), ("**", "**")]
            .into_iter()
            .find_map(|(open, close)| {
                let inner = rest.strip_prefix(open)?;
                let end = inner.find(close).filter(|&e| e > 0)?;
                Some((open, &inner[..end], &inner[end + close.len()..]))
            });
        if let Some((open, inner, after)) = marked {
            if !plain.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut plain)));
            }
            if open == "[[" {
                out.push(Piece::Named(inner.to_owned()));
            } else if inner.contains("[[") {
                // A name in bold ("**[[Viper Strike]]**") keeps its icon.
                out.extend(pieces(inner));
            } else {
                out.push(Piece::Bold(inner.to_owned()));
            }
            rest = after;
        } else {
            let c = rest.chars().next().expect("not empty");
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_laid_out_with_its_names_marked() {
        let got = lines(
            "Two things:\n- Use [[Viper Strike]] with **20% more** speed\n## Next\n**[[Poison]]**",
        );
        assert_eq!(got.len(), 4);
        assert!(got[1].bullet && got[2].heading);
        assert_eq!(
            got[1].pieces,
            [
                Piece::Text("Use ".into()),
                Piece::Named("Viper Strike".into()),
                Piece::Text(" with ".into()),
                Piece::Bold("20% more".into()),
                Piece::Text(" speed".into()),
            ]
        );
        assert_eq!(got[3].pieces, [Piece::Named("Poison".into())]);
    }

    #[test]
    fn a_marker_still_open_is_plain_text() {
        assert_eq!(
            lines("Use [[Viper").remove(0).pieces,
            [Piece::Text("Use [[Viper".into())]
        );
        assert_eq!(
            lines("a ** b é").remove(0).pieces,
            [Piece::Text("a ** b é".into())]
        );
    }
}
