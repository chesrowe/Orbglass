//! The player's own looks and sounds for the loot filter's drops, over the
//! built-in ones (`styles.rs`).
//!
//! A [`Look`] holds only what the player changed; everything else follows
//! the built-in look. That is on purpose: the defaults stay as they are for
//! everyone who changes nothing, a later version's better default still
//! reaches a player who changed one colour, and a kind of currency keeps its
//! own colours until the player picks one for all of them.
//!
//! What the game accepts (sizes, colour words, shapes, sounds 1 to 16) is
//! from GGG's own page, pathofexile.com/item-filter/about. It refuses a
//! whole filter over one bad value, so the choices are enums and ranges
//! here, not free text, and [`Look::normalize`] checks the rest.

use serde::{Deserialize, Serialize};

use super::settings::{Settings, Slider};
use super::styles::{self, MAX_FONT, MAX_VOLUME, MIN_FONT, Style};

/// How many alert sounds the game has of its own (`PlayAlertSound 1`..).
pub const GAME_SOUNDS: u8 = 16;
/// The sound files the game plays, by their ending.
pub const SOUND_ENDINGS: [&str; 3] = ["mp3", "wav", "ogg"];

/// Red, green, blue and how solid.
pub type Rgba = [u8; 4];

/// The colours the game has for a beam and a minimap icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colour {
    Red,
    Green,
    Blue,
    Brown,
    White,
    Yellow,
    Cyan,
    Grey,
    Orange,
    Pink,
    Purple,
}

impl Colour {
    pub const ALL: [Colour; 11] = [
        Colour::Red,
        Colour::Orange,
        Colour::Yellow,
        Colour::Green,
        Colour::Cyan,
        Colour::Blue,
        Colour::Purple,
        Colour::Pink,
        Colour::White,
        Colour::Grey,
        Colour::Brown,
    ];

    /// The filter's word for it, which is the window's too.
    pub fn word(self) -> &'static str {
        match self {
            Colour::Red => "Red",
            Colour::Green => "Green",
            Colour::Blue => "Blue",
            Colour::Brown => "Brown",
            Colour::White => "White",
            Colour::Yellow => "Yellow",
            Colour::Cyan => "Cyan",
            Colour::Grey => "Grey",
            Colour::Orange => "Orange",
            Colour::Pink => "Pink",
            Colour::Purple => "Purple",
        }
    }

    /// About what it looks like in the game, for the window's preview.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Colour::Red => [240, 50, 45],
            Colour::Green => [60, 210, 80],
            Colour::Blue => [70, 120, 255],
            Colour::Brown => [165, 110, 60],
            Colour::White => [240, 240, 240],
            Colour::Yellow => [250, 220, 60],
            Colour::Cyan => [60, 225, 240],
            Colour::Grey => [150, 150, 150],
            Colour::Orange => [250, 145, 40],
            Colour::Pink => [250, 120, 200],
            Colour::Purple => [175, 80, 240],
        }
    }

    fn read(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.word() == word)
    }
}

/// The minimap icon's shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Circle,
    Diamond,
    Hexagon,
    Square,
    Star,
    Triangle,
    Cross,
    Moon,
    Raindrop,
    Kite,
    Pentagon,
    UpsideDownHouse,
}

impl Shape {
    pub const ALL: [Shape; 12] = [
        Shape::Star,
        Shape::Circle,
        Shape::Diamond,
        Shape::Square,
        Shape::Triangle,
        Shape::Pentagon,
        Shape::Hexagon,
        Shape::Cross,
        Shape::Moon,
        Shape::Raindrop,
        Shape::Kite,
        Shape::UpsideDownHouse,
    ];

    /// The filter's word.
    pub fn word(self) -> &'static str {
        match self {
            Shape::Circle => "Circle",
            Shape::Diamond => "Diamond",
            Shape::Hexagon => "Hexagon",
            Shape::Square => "Square",
            Shape::Star => "Star",
            Shape::Triangle => "Triangle",
            Shape::Cross => "Cross",
            Shape::Moon => "Moon",
            Shape::Raindrop => "Raindrop",
            Shape::Kite => "Kite",
            Shape::Pentagon => "Pentagon",
            Shape::UpsideDownHouse => "UpsideDownHouse",
        }
    }

    /// The window's words.
    pub fn label(self) -> &'static str {
        match self {
            Shape::UpsideDownHouse => "House",
            other => other.word(),
        }
    }

    fn read(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.word() == word)
    }
}

/// The beam of light over a drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Beam {
    None,
    /// There until the item is picked up.
    Lasting(Colour),
    /// Only as the item drops (the filter's `Temp`).
    Brief(Colour),
}

/// The icon on the minimap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    None,
    Shown {
        /// The filter's size: 0 the largest, 2 the smallest.
        size: u8,
        colour: Colour,
        shape: Shape,
    },
}

/// The sound a drop makes besides its usual one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    None,
    /// One of the game's own, 1 to [`GAME_SOUNDS`].
    Game(u8),
    /// A file of the player's, by its name in the filter's folder.
    File(String),
}

/// What the player changed of a look; `None` follows the built-in one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Rgba>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beam: Option<Beam>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<Sound>,
    /// 0 to [`MAX_VOLUME`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<u16>,
}

impl Look {
    /// Whether nothing is changed.
    pub fn is_usual(&self) -> bool {
        *self == Look::default()
    }

    /// Brings a hand-edited file's values to what the game takes.
    pub fn normalize(&mut self) {
        self.font = self.font.map(|f| f.clamp(MIN_FONT, MAX_FONT));
        self.volume = self.volume.map(|v| v.min(MAX_VOLUME));
        if let Some(Icon::Shown { size, .. }) = &mut self.icon {
            *size = (*size).min(2);
        }
        match &mut self.sound {
            Some(Sound::Game(n)) => *n = (*n).clamp(1, GAME_SOUNDS),
            Some(Sound::File(name)) if !is_sound_file(name) => self.sound = None,
            _ => {}
        }
    }

    /// The whole look: `usual` with the player's changes over it.
    pub fn over(&self, usual: &Style) -> Dressed {
        let usual = Dressed::from(usual);
        Dressed {
            font: self.font.unwrap_or(usual.font),
            text: self.text.unwrap_or(usual.text),
            border: self.border.unwrap_or(usual.border),
            background: self.background.unwrap_or(usual.background),
            beam: self.beam.unwrap_or(usual.beam),
            icon: self.icon.unwrap_or(usual.icon),
            // What plays if the player's file is gone.
            spare_sound: usual.spare_sound,
            sound: self.sound.clone().unwrap_or(usual.sound),
            volume: self.volume.unwrap_or(usual.volume),
        }
    }
}

/// Whether `name` can go in the filter as a sound: a plain file name with an
/// ending the game plays. A quote would end the name early, the game reads
/// `;` as "or this file", and a path would point out of the folder.
pub fn is_sound_file(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(stem, e)| (stem.trim(), e));
    ending.is_some_and(|(stem, e)| {
        !stem.is_empty() && SOUND_ENDINGS.iter().any(|s| e.eq_ignore_ascii_case(s))
    }) && !name
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | ';' | '/' | '\\' | ':'))
}

/// A look with everything settled: what a rule writes and the window draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dressed {
    pub font: u8,
    pub text: Rgba,
    pub border: Rgba,
    pub background: Rgba,
    pub beam: Beam,
    pub icon: Icon,
    pub sound: Sound,
    /// The game's own sound to play should [`Sound::File`]'s be missing.
    pub spare_sound: Option<u8>,
    pub volume: u16,
}

impl From<&Style> for Dressed {
    fn from(s: &Style) -> Self {
        let sound = s.sound.parse().ok();
        Self {
            font: s.font.clamp(MIN_FONT, MAX_FONT),
            text: rgba(s.text),
            border: rgba(s.border),
            background: rgba(s.bg),
            beam: Colour::read(s.beam).map_or(Beam::None, Beam::Lasting),
            icon: icon(s.icon).unwrap_or(Icon::None),
            sound: sound.map_or(Sound::None, Sound::Game),
            spare_sound: sound,
            volume: MAX_VOLUME,
        }
    }
}

/// A built-in look's "R G B A". They are all whole (a test reads each one).
fn rgba(text: &str) -> Rgba {
    let mut out = [0, 0, 0, 255];
    for (to, from) in out.iter_mut().zip(text.split_whitespace()) {
        *to = from.parse().unwrap_or(0);
    }
    out
}

/// A built-in look's "size colour shape".
fn icon(text: &str) -> Option<Icon> {
    let mut parts = text.split_whitespace();
    Some(Icon::Shown {
        size: parts.next()?.parse().ok()?,
        colour: Colour::read(parts.next()?)?,
        shape: Shape::read(parts.next()?)?,
    })
}

impl Dressed {
    /// Its filter lines, without indent, in the order NeverSink writes them.
    pub fn lines(&self) -> Vec<String> {
        let colour = |[r, g, b, a]: Rgba| format!("{r} {g} {b} {a}");
        let mut out = vec![
            format!("SetFontSize {}", self.font),
            format!("SetTextColor {}", colour(self.text)),
            format!("SetBorderColor {}", colour(self.border)),
            format!("SetBackgroundColor {}", colour(self.background)),
        ];
        match self.beam {
            Beam::None => {}
            Beam::Lasting(c) => out.push(format!("PlayEffect {}", c.word())),
            Beam::Brief(c) => out.push(format!("PlayEffect {} Temp", c.word())),
        }
        if let Icon::Shown {
            size,
            colour,
            shape,
        } = self.icon
        {
            out.push(format!(
                "MinimapIcon {size} {} {}",
                colour.word(),
                shape.word()
            ));
        }
        match &self.sound {
            Sound::None => {}
            Sound::Game(n) => out.push(format!("PlayAlertSound {n} {}", self.volume)),
            // "Optional": with the file gone the game skips this line and
            // plays the line before it. The plain `CustomAlertSound` would
            // leave a valuable drop silent.
            Sound::File(name) => {
                if let Some(n) = self.spare_sound {
                    out.push(format!("PlayAlertSound {n} {}", self.volume));
                }
                out.push(format!(
                    "CustomAlertSoundOptional \"{name}\" {}",
                    self.volume
                ));
            }
        }
        out
    }
}

/// The drops whose look the player can change, the player's groups aside
/// (each group carries its own [`Look`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Divine,
    Apex,
    High,
    Unique,
    Exceptional,
    Dim,
    Rare,
    RareJewel,
    Waystone,
    UncutGem,
    Pinnacle,
    Quality,
    Unpriced,
    Chance,
    ShownCurrency,
    Keep,
}

impl Kind {
    /// Those that go by an item's price, loudest first.
    pub const BY_PRICE: [Kind; 6] = [
        Kind::Divine,
        Kind::Apex,
        Kind::High,
        Kind::Unique,
        Kind::Exceptional,
        Kind::Dim,
    ];
    pub const OTHERS: [Kind; 10] = [
        Kind::Rare,
        Kind::RareJewel,
        Kind::Waystone,
        Kind::UncutGem,
        Kind::Pinnacle,
        Kind::Quality,
        Kind::Unpriced,
        Kind::Chance,
        Kind::ShownCurrency,
        Kind::Keep,
    ];

    pub fn all() -> impl Iterator<Item = Kind> {
        Self::BY_PRICE.into_iter().chain(Self::OTHERS)
    }

    /// Its name in the settings' file.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Divine => "divine",
            Kind::Apex => "worth_a_divine",
            Kind::High => "above_threshold",
            Kind::Unique => "unique",
            Kind::Exceptional => "exceptional",
            Kind::Dim => "below_threshold",
            Kind::Rare => "rare",
            Kind::RareJewel => "rare_jewel",
            Kind::Waystone => "waystone",
            Kind::UncutGem => "uncut_gem",
            Kind::Pinnacle => "pinnacle_key",
            Kind::Quality => "quality",
            Kind::Unpriced => "exceptional_unpriced",
            Kind::Chance => "chance_base",
            Kind::ShownCurrency => "shown_currency",
            Kind::Keep => "always_show",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Divine => "Divine Orb",
            Kind::Apex => "Worth a divine or more",
            Kind::High => "Worth your minimum or more",
            Kind::Unique => "Valuable uniques",
            Kind::Exceptional => "Valuable bases",
            Kind::Dim => "Dimmed drops",
            Kind::Rare => "Rare equipment",
            Kind::RareJewel => "Rare jewels",
            Kind::Waystone => "Waystones",
            Kind::UncutGem => "Uncut gems",
            Kind::Pinnacle => "Pinnacle keys",
            Kind::Quality => "Gear with quality",
            Kind::Unpriced => "Bases with no price",
            Kind::Chance => "Chance bases",
            Kind::ShownCurrency => "Cheap, shown anyway",
            Kind::Keep => "Always shown",
        }
    }

    /// When a drop gets it, in a sentence.
    pub fn about(self) -> &'static str {
        match self {
            Kind::Divine => "Every Divine Orb.",
            Kind::Apex => {
                "Currency and other stackables worth a divine or more. Each kind of currency \
                 keeps its own colours until you pick one here for all of them."
            }
            Kind::High => {
                "Currency and other stackables worth your \"Worth at least\" price or more. Each \
                 kind of currency keeps its own colours until you pick one here for all of them."
            }
            Kind::Unique => "Uniques whose base could be one worth your \"Worth at least\" price.",
            Kind::Exceptional => {
                "Gear with extra sockets or 21%+ quality worth your \"Worth at least\" price or \
                 more."
            }
            Kind::Dim => {
                "What is worth less than your \"Worth at least\" price, with cheaper drops on \"Dim\"."
            }
            Kind::Rare => "Unidentified rares of the tier you picked and up.",
            Kind::RareJewel => "Rare jewels of the tier you picked and up.",
            Kind::Waystone => "Waystones of the tier you picked and up.",
            Kind::UncutGem => "Uncut gems of the level you picked and up.",
            Kind::Pinnacle => "Keys to the pinnacle bosses.",
            Kind::Quality => "Gear with the quality you picked and up.",
            Kind::Unpriced => {
                "Gear with extra sockets or 21%+ quality that has no price yet, with every \
                 other equipment hidden."
            }
            Kind::Chance => "Normal bases on your chance list.",
            Kind::ShownCurrency => {
                "Cheap currency you chose to show. Each kind keeps its own colours until you \
                 pick one here for all of them."
            }
            Kind::Keep => "What is on your \"Always show\" list.",
        }
    }

    /// An item to show the look on.
    pub fn example(self) -> &'static str {
        match self {
            Kind::Divine => "Divine Orb",
            Kind::Apex => "Perfect Exalted Orb",
            Kind::High => "Orb of Annulment",
            Kind::Unique => "Heavy Belt",
            Kind::Exceptional | Kind::Unpriced => "Shortbow",
            Kind::Dim | Kind::ShownCurrency => "Regal Orb",
            Kind::Rare => "Gold Ring",
            Kind::RareJewel => "Sapphire",
            Kind::Waystone => "Waystone (Tier 15)",
            Kind::UncutGem => "Uncut Skill Gem",
            Kind::Pinnacle => "Simulacrum",
            Kind::Quality => "Leather Vest",
            Kind::Chance => "Utility Belt",
            Kind::Keep => "Albino Rhoa Feather",
        }
    }

    /// Its built-in look under `s`; currency's in the plain orbs' colours
    /// (the rules give each kind of currency its own).
    pub fn usual(self, s: &Settings) -> Style {
        match self {
            Kind::Divine => styles::DIVINE,
            Kind::Apex => styles::currency_looks("currency").0,
            Kind::High => styles::currency_looks("currency").1,
            Kind::Unique => styles::UNIQUE,
            Kind::Exceptional => styles::EXCEPTIONAL_VALUABLE,
            Kind::Dim => styles::DIM,
            Kind::Rare => styles::RARE,
            // Only the top tier alone is worth a beam and a sound.
            Kind::RareJewel => match s.rare_jewel_tier {
                Slider::From(n) if n < super::settings::MAX_RARE_TIER => styles::RARE_JEWEL_QUIET,
                _ => styles::RARE_JEWEL,
            },
            Kind::Waystone => styles::WAYSTONE,
            Kind::UncutGem => styles::UNCUT_GEM,
            Kind::Pinnacle => styles::PINNACLE,
            Kind::Quality => styles::QUALITY,
            Kind::Unpriced => styles::EXCEPTIONAL,
            Kind::Chance => styles::CHANCE,
            Kind::ShownCurrency => styles::shown_currency_look("currency"),
            Kind::Keep => styles::KEEP,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in look, currency's in each kind's colours.
    fn built_in() -> Vec<Style> {
        let s = Settings::default();
        let mut all: Vec<Style> = Kind::all().map(|k| k.usual(&s)).collect();
        all.extend([styles::GROUP, styles::RARE_JEWEL_QUIET]);
        for (key, _) in styles::CATEGORY_THEMES {
            let (apex, high) = styles::currency_looks(key);
            all.extend([apex, high, styles::shown_currency_look(key)]);
        }
        all
    }

    /// The defaults must stay as they are for everyone who changes nothing:
    /// each built-in look, taken apart and written, says what it spells out.
    #[test]
    fn an_unchanged_look_writes_the_built_in_one() {
        for style in built_in() {
            let mut want = vec![
                format!("SetFontSize {}", style.font),
                format!("SetTextColor {}", style.text),
                format!("SetBorderColor {}", style.border),
                format!("SetBackgroundColor {}", style.bg),
            ];
            if !style.beam.is_empty() {
                want.push(format!("PlayEffect {}", style.beam));
            }
            if !style.icon.is_empty() {
                want.push(format!("MinimapIcon {}", style.icon));
            }
            if !style.sound.is_empty() {
                want.push(format!("PlayAlertSound {} 300", style.sound));
            }
            assert_eq!(Look::default().over(&style).lines(), want);
        }
    }

    #[test]
    fn only_what_was_changed_is_replaced() {
        let look = Look {
            text: Some([1, 2, 3, 255]),
            beam: Some(Beam::Brief(Colour::Pink)),
            icon: Some(Icon::None),
            volume: Some(150),
            ..Look::default()
        };
        assert_eq!(
            look.over(&styles::DIVINE).lines(),
            [
                "SetFontSize 45",
                "SetTextColor 1 2 3 255",
                "SetBorderColor 255 255 255 255",
                "SetBackgroundColor 0 200 230 255",
                "PlayEffect Pink Temp",
                "PlayAlertSound 6 150",
            ]
        );
    }

    #[test]
    fn a_missing_file_leaves_the_usual_sound() {
        let look = Look {
            sound: Some(Sound::File("big drop.mp3".into())),
            ..Look::default()
        };
        let lines = look.over(&styles::DIVINE).lines();
        assert_eq!(
            lines[lines.len() - 2..],
            [
                "PlayAlertSound 6 300",
                "CustomAlertSoundOptional \"big drop.mp3\" 300"
            ]
        );
        // One that is silent by itself has nothing to fall back to.
        let lines = look.over(&styles::KEEP).lines();
        assert!(!lines.iter().any(|l| l.starts_with("PlayAlertSound")));
        let silent = Look {
            sound: Some(Sound::None),
            ..Look::default()
        };
        let lines = silent.over(&styles::DIVINE).lines();
        assert!(!lines.iter().any(|l| l.contains("Sound")), "{lines:?}");
    }

    #[test]
    fn only_plain_sound_files_get_in() {
        for good in ["drop.mp3", "Big Drop.WAV", "a.b.ogg"] {
            assert!(is_sound_file(good), "{good}");
        }
        for bad in [
            "drop.txt",
            ".mp3",
            "mp3",
            "..\\x.mp3",
            "a/b.mp3",
            "C:x.wav",
            "a;b.mp3",
            "a\"b.mp3",
            "a\nb.mp3",
        ] {
            assert!(!is_sound_file(bad), "{bad}");
        }
    }
}
