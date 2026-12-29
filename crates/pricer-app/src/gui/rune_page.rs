//! Prices beside the rewards of the game's Runeshape Combinations page, for
//! as long as it is open (Ches, 2026-12-29: looking each one up in the
//! Market, "even going to that tab", got annoying).
//!
//! [`watch`] looks for the page on the screen and reads its rewards;
//! `pricer_core::rune_page` says where they are and which. The prices are
//! the Market's Runeshape Rewards tab's own, asked for when the page opens
//! ([`RunePage::open`]), so the two never disagree. [`RunePage::show`] draws
//! them in a window that clicks go through, just right of the list: there it
//! covers neither a name nor what the next look reads.
//!
//! Only ordinary pictures of those parts of the screen are taken, with the
//! game in front, and none is kept but the last, in memory. Nothing is read
//! from the game or sent to it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Ui, pos2, vec2};
use pricer_core::market::{Board, KeyRates, Row};
use pricer_core::price::{Money, amount_text};
use pricer_core::rune_page::{self, PRICES_LEFT, Reward};
use pricer_net::pricer::MarketQuote;

use super::panel::{MUTED, PRICE};
use super::shell::WindowShot;
use super::textures::Icons;
use super::win::{self, Window};

/// How often the page is looked for, or looked at: closing it has to take the
/// prices away before they are in the way.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// How often it's asked whether to look at all, while not.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// A price's box, in parts of the screen's height, as the page itself: about
/// as tall as a row's name line, and at least as wide as the page's edge and a
/// little more. All are as wide as the widest needs ([`boxes_wide`]).
const WIDE: f32 = 0.056;
const TALL: f32 = 0.035;
/// Its number's size, and the smaller words'.
const NUMBER: f32 = 0.0165;
const WORDS: f32 = 0.0115;
/// The currency's picture's side.
const ORB: f32 = 0.0185;
/// What is left clear at each side of them, the box's edge included.
const MARGIN: f32 = 0.007;

pub(super) const TITLE: &str = "Orbglass reward prices";
const GROUND: Color32 = Color32::from_rgba_premultiplied(17, 15, 11, 238);
const EDGE: Color32 = Color32::from_rgb(92, 78, 54);
const GOLD: Color32 = Color32::from_rgb(233, 200, 119);

/// The open page, as last seen.
#[derive(Debug, Clone, PartialEq)]
struct Page {
    rewards: Vec<Reward>,
    /// The top left corner of what the game draws in, on the screen, and how
    /// tall that is, in pixels.
    corner: (i32, i32),
    height: i32,
}

/// What the watching thread and the window share.
#[derive(Default)]
struct Known {
    /// The game's window title while the page is to be looked for.
    watching: Option<String>,
    page: Option<Page>,
}

/// The watching thread's end.
#[derive(Clone)]
pub struct Teller {
    known: Arc<Mutex<Known>>,
    ctx: egui::Context,
}

impl Teller {
    fn tell(&self, page: Option<Page>) {
        let mut k = self.known.lock().unwrap();
        // Turned off while the picture was being read.
        let page = page.filter(|_| k.watching.is_some());
        if k.page != page {
            k.page = page;
            self.ctx.request_repaint();
        }
    }
}

/// Starts the thread that looks for the page, for as long as the program
/// runs.
pub fn watch(tell: Teller) {
    let looks = move || {
        // The list as it was last read: reading takes far longer than there
        // is between two looks.
        let mut read: Option<(Vec<u8>, Page)> = None;
        loop {
            let title = tell.known.lock().unwrap().watching.clone();
            let Some(title) = title else {
                read = None;
                std::thread::sleep(ASK_EVERY);
                continue;
            };
            std::thread::sleep(LOOK_EVERY);
            read = look(&title, read);
            tell.tell(read.as_ref().map(|(_, page)| page.clone()));
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("rune-page".into())
        .spawn(looks)
    {
        tracing::error!(error = %e, "the Runeshape page won't show prices");
    }
}

/// One look at the screen: the page's list and what is on it, if the page is
/// open. `before` is the last look's.
fn look(title: &str, before: Option<(Vec<u8>, Page)>) -> Option<(Vec<u8>, Page)> {
    let game = win::foreground().filter(|(_, t)| t == title);
    let inside = game.and_then(|(window, _)| win::inside_of(window))?;
    let height = inside.bottom - inside.top;
    let corner = (inside.left, inside.top);
    let take = |spot: pricer_core::boss_watch::Spot| {
        crate::recap::screen(
            corner.0 + spot.x,
            corner.1 + spot.y,
            spot.width,
            spot.height,
        )
    };
    let band = take(rune_page::title_spot(height))?;
    if !rune_page::is_open(band.width as usize, &band.rgba) {
        return None;
    }
    let list = take(rune_page::list_spot(height))?;
    if let Some((picture, page)) = before
        && (page.corner, page.height) == (corner, height)
        && !rune_page::changed(&picture, &list.rgba)
    {
        return Some((picture, page));
    }
    let rewards = crate::recap::page_rewards(&list, height);
    tracing::info!(?rewards, "the Runeshape page");
    let page = Page {
        rewards,
        corner,
        height,
    };
    Some((list.rgba, page))
}

pub struct RunePage {
    tell: Teller,
    /// The prices' window, once found, and how big it was made, in points: a
    /// builder that changed with each frame would have egui size it too.
    window: Option<Window>,
    opened: egui::Vec2,
    /// Whether some price ran out of its box, or onto its edge, when last
    /// drawn: for a harness run, which can have the game's letters but no eyes.
    cut_off: Option<bool>,
    /// The prices a harness run gave in place of the Market's, and where the
    /// window's picture goes once it asks for one.
    given: Option<Vec<Tag>>,
    shot: Option<WindowShot>,
}

impl RunePage {
    pub fn new(ctx: &egui::Context) -> RunePage {
        RunePage {
            tell: Teller {
                known: Arc::default(),
                ctx: ctx.clone(),
            },
            window: None,
            opened: egui::Vec2::ZERO,
            cut_off: None,
            given: None,
            shot: None,
        }
    }

    /// A harness run's `rune_prices` step: the page as if it were open on a
    /// screen `height` pixels high whose corner is `corner`, with these
    /// prices from the top down (`None`: no price), the first the best.
    pub fn give(&mut self, corner: (i32, i32), height: i32, prices: Vec<Option<Money>>) {
        let list = rune_page::list_spot(height);
        // As far apart as the game's rows are (measured on Ches's page).
        let apart = 0.044 * height as f32;
        let rewards = (0..prices.len()).map(|i| Reward {
            name: None,
            middle: list.y as f32 + apart * (i as f32 + 0.5),
        });
        let page = Page {
            rewards: rewards.collect(),
            corner,
            height,
        };
        self.tell.known.lock().unwrap().page = Some(page);
        let tag = |(i, price): (usize, Option<Money>)| match price {
            Some(price) => Tag::Price {
                price,
                unsure: false,
                best: i == 0,
            },
            None => Tag::None,
        };
        self.given = Some(prices.into_iter().enumerate().map(tag).collect());
        self.cut_off = None;
    }

    /// Whether a harness run has given it prices to show.
    pub fn given(&self) -> bool {
        self.given.is_some()
    }

    /// The window as painted: asked for by the first call, there a frame or
    /// so later (`App::window_picture`, for a harness run).
    pub fn picture(&mut self) -> Option<egui::ColorImage> {
        let shot = self.shot.get_or_insert_with(WindowShot::default);
        let picture = shot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        self.shot = None;
        Some(picture)
    }

    pub fn teller(&self) -> Teller {
        self.tell.clone()
    }

    /// Looks for the page in the window of this title, or not at all.
    pub fn watch_for(&self, title: Option<&str>) {
        let mut k = self.tell.known.lock().unwrap();
        if k.watching.as_deref() != title {
            k.watching = title.map(str::to_owned);
            k.page = None;
        }
    }

    /// Whether the page is open: the prices are wanted now.
    pub fn open(&self) -> bool {
        self.tell.known.lock().unwrap().page.is_some()
    }

    pub fn state(&self) -> serde_json::Value {
        let k = self.tell.known.lock().unwrap();
        serde_json::json!({
            "watching": k.watching.is_some(),
            "rewards": k.page.as_ref().map(|p| &p.rewards),
            "cut_off": self.cut_off,
        })
    }

    /// Called every frame: the prices beside the open page. `prices` is the
    /// Runeshape Rewards tab's; an error says why there is none, and
    /// nothing that it's on its way.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        over_game: bool,
        prices: Result<Option<&MarketQuote>, ()>,
        icons: &mut Icons,
    ) {
        let page = self.tell.known.lock().unwrap().page.clone();
        let Some(page) = page.filter(|p| over_game && !p.rewards.is_empty()) else {
            // Not drawn this frame, so egui closes its window.
            self.window = None;
            return;
        };
        let rates = prices.ok().flatten().and_then(|q| q.key_rates);
        let board = prices.map(|q| q.map(|q| &q.board));
        let tags = match &self.given {
            Some(given) => given.clone(),
            None => tags(&page.rewards, board, rates.as_ref()),
        };
        let high = page.height as f32;
        // The page is in pixels, whatever the app's own size.
        let wide = boxes_wide(ctx, high / ctx.pixels_per_point(), &tags, icons);
        let wide = (wide * ctx.pixels_per_point()).ceil();
        let list = rune_page::list_spot(page.height);
        // Half a box above and below the list: a name at its very edge has
        // its price beside it all the same.
        let spare = (TALL * high / 2.0).ceil() as i32;
        let at = (
            page.corner.0 + (PRICES_LEFT * f64::from(page.height)).round() as i32,
            page.corner.1 + list.y - spare,
        );
        let size = (wide as i32, list.height + 2 * spare);
        if self.window.is_none() {
            self.opened = vec2(size.0 as f32, size.1 as f32) / ctx.pixels_per_point();
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false)
            .with_resizable(false)
            // The page's scroll bar and its edge are under it.
            .with_mouse_passthrough(true)
            .with_inner_size(self.opened);
        let mut cut_off = false;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            builder,
            |ui, _class| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        // This window's own scale: it may be on another
                        // monitor than the panel, which `ctx` above is.
                        let scale = ui.ctx().pixels_per_point();
                        let (points, wide) = (high / scale, wide / scale);
                        for (reward, tag) in page.rewards.iter().zip(&tags) {
                            let middle = reward.middle - (list.y - spare) as f32;
                            let middle = middle / high * points;
                            let fits = paint(ui, middle, (wide, points), tag, icons);
                            cut_off |= !fits;
                        }
                    });
                if let Some(shot) = &self.shot {
                    super::shell::read_painted(ui.ctx(), shot);
                }
            },
        );
        self.cut_off = Some(cut_off);
        if self.window.is_none() {
            self.window = win::find(TITLE);
        }
        if let Some(window) = self.window {
            win::set_styles(window, true);
            win::place(window, at.0, at.1, size.0, size.1);
        }
    }
}

/// What stands beside a reward.
#[derive(Debug, Clone, PartialEq)]
enum Tag {
    Price {
        price: Money,
        /// It may be off: hardly traded, or few on sale.
        unsure: bool,
        /// None on the page is worth more, and some are worth less.
        best: bool,
    },
    /// The prices are on their way.
    Waiting,
    /// It has none, or they couldn't be had.
    None,
}

/// Each reward's tag. With `rates`, each price is in the currency it reads
/// best in, not the one of the Settings: Ches's is chaos, and three Exalted
/// Orbs were "0.15" of one (2026-12-29). Which is best goes by their worth.
fn tags(
    rewards: &[Reward],
    prices: Result<Option<&Board>, ()>,
    rates: Option<&KeyRates>,
) -> Vec<Tag> {
    let board = prices.unwrap_or_default();
    let row = |reward: &Reward| -> Option<&Row> {
        let name = reward.name.as_deref()?;
        board?
            .rows
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name))
    };
    let rows: Vec<Option<&Row>> = rewards.iter().map(row).collect();
    let worth = |r: &&Row| r.divines.unwrap_or(0.0);
    let priced = rows.iter().flatten();
    let most = priced.clone().map(worth).fold(0.0, f64::max);
    // One price alone, or all the same: there is nothing to choose.
    let choice = priced.map(worth).any(|w| w < most);
    let tag = |(reward, row): (&Reward, &Option<&Row>)| match row {
        Some(r) => Tag::Price {
            price: r
                .divines
                .and_then(|d| rates?.reads_best(d))
                .unwrap_or_else(|| r.price.clone()),
            unsure: r.thin,
            best: choice && worth(r) >= most,
        },
        None if reward.name.is_some() && prices == Ok(None) => Tag::Waiting,
        None => Tag::None,
    };
    rewards.iter().zip(&rows).map(tag).collect()
}

/// What a tag says, laid out: words, and the currency's picture after them.
struct Line {
    text: Arc<egui::Galley>,
    icon: Option<egui::TextureHandle>,
    /// The picture's side, and what is between it and the words.
    side: f32,
    gap: f32,
}

impl Line {
    /// On a screen `high` points high.
    fn new(ctx: &egui::Context, high: f32, tag: &Tag, icons: &mut Icons) -> Line {
        let lay = |text: String, size: f32, color: Color32| {
            let font = FontId::proportional(size * high);
            ctx.fonts_mut(|f| f.layout_no_wrap(text, font, color))
        };
        let words = |text: &str| Line {
            text: lay(text.to_owned(), WORDS, MUTED),
            icon: None,
            side: 0.0,
            gap: 0.0,
        };
        let (price, unsure) = match tag {
            Tag::Price { price, unsure, .. } => (price, *unsure),
            Tag::Waiting => return words("..."),
            Tag::None => return words("no price"),
        };
        let color = if unsure { MUTED } else { PRICE };
        match icons.get(ctx, &price.currency) {
            Some(icon) => Line {
                text: lay(amount_text(price.amount), NUMBER, color),
                icon: Some(icon),
                side: ORB * high,
                gap: 3.0,
            },
            // Without the currency's picture its name is said.
            None => Line {
                text: lay(price.to_string(), WORDS, color),
                ..words("")
            },
        }
    }

    fn width(&self) -> f32 {
        self.text.size().x + self.gap + self.side
    }
}

/// How wide the boxes are, in points, on a screen `high` points high: one
/// width for all of them, that the widest price fits in.
///
/// Measured, not a set width: that was right in egui's own letters, but the
/// game's are wider, and in those the ends of the longer prices were cut off
/// (Ches, 2026-12-29).
fn boxes_wide(ctx: &egui::Context, high: f32, tags: &[Tag], icons: &mut Icons) -> f32 {
    let widths = tags
        .iter()
        .map(|t| Line::new(ctx, high, t, icons).width() + 2.0 * MARGIN * high);
    widths.fold(WIDE * high, f32::max)
}

/// One price, its middle `middle` points down the window, in a box `wide`
/// points wide; the screen is `high` points high. Whether it fits:
/// all of it inside the box's edge, and the box inside the window.
fn paint(ui: &Ui, middle: f32, (wide, high): (f32, f32), tag: &Tag, icons: &mut Icons) -> bool {
    let room = ui.max_rect();
    let size = vec2(wide, TALL * high) - vec2(2.0, 0.0);
    let rect = Rect::from_center_size(pos2(room.center().x, room.top() + middle), size);
    let best = matches!(tag, Tag::Price { best: true, .. });
    let (edge, thick) = if best { (GOLD, 2.0) } else { (EDGE, 1.0) };
    let painter = ui.painter();
    painter.rect(
        rect,
        4.0,
        GROUND,
        egui::Stroke::new(thick, edge),
        egui::StrokeKind::Inside,
    );
    let line = Line::new(ui.ctx(), high, tag, icons);
    // Room for "best" below it.
    let up = if best { size.y * 0.13 } else { 0.0 };
    let across = rect.center().y - up;
    let left = rect.center().x - line.width() / 2.0;
    // The words are measured across only: their height has room for accents.
    let drawn =
        Rect::from_center_size(pos2(rect.center().x, across), vec2(line.width(), line.side));
    let fits = rect.shrink(thick).contains_rect(drawn) && room.x_range().contains(rect.left());
    let fits = fits && room.x_range().contains(rect.right());
    let after = left + line.text.size().x + line.gap;
    let top = across - line.text.size().y / 2.0;
    // Its color is in it: this one is for text that has none.
    painter.galley(pos2(left, top), line.text, PRICE);
    if let Some(icon) = line.icon {
        let side = line.side;
        let at = Rect::from_min_size(pos2(after, across - side / 2.0), vec2(side, side));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(icon.id(), at, whole, Color32::WHITE);
    }
    if best {
        let at = pos2(rect.center().x, rect.bottom() - size.y * 0.2);
        let font = FontId::proportional(WORDS * high);
        painter.text(at, Align2::CENTER_CENTER, "best", font, GOLD);
    }
    fits
}

/// Its part of the Settings.
pub fn section(ui: &mut Ui, on: &mut bool) {
    super::look::heading(ui, "Runeshape rewards");
    ui.checkbox(on, "Show prices on the Runeshape Combinations page (new)")
        .on_hover_text(
            "Still being tested. When you open that page in the game, each reward's price \
             shows beside it, in exalted, chaos or divine, whichever reads best, and the \
             most valuable is marked \"best\". The prices are the ones in the Market, under \
             Runeshape Rewards; a grey one may be off. The app \
             looks for the page at the left of the screen five times a second, and keeps no \
             picture. The game has to be in English.",
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, divines: f64, thin: bool) -> Row {
        Row {
            id: name.into(),
            name: name.into(),
            price: Money {
                amount: divines * 100.0,
                currency: "exalted".into(),
            },
            divines: Some(divines),
            value: None,
            change: None,
            sparkline: None,
            volume: None,
            thin,
            base: None,
            looked_up: None,
        }
    }

    fn reward(name: Option<&str>) -> Reward {
        Reward {
            name: name.map(str::to_owned),
            middle: 0.0,
        }
    }

    /// Whether each is the best; `None` for one that isn't priced.
    fn best(tags: &[Tag]) -> Vec<Option<bool>> {
        tags.iter()
            .map(|t| match t {
                Tag::Price { best, .. } => Some(*best),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_most_valuable_reward_is_the_best_one() {
        let board = Board {
            rows: vec![
                row("Vorana's Saga", 0.4, false),
                row("3x Greater Exalted Orb", 0.1, true),
                row("Olroth's Saga", 0.4, false),
            ],
        };
        let page = [
            reward(Some("3x Greater Exalted Orb")),
            reward(None),
            reward(Some("Vorana's Saga")),
        ];
        let shown = tags(&page, Ok(Some(&board)), None);
        assert_eq!(best(&shown), [Some(false), None, Some(true)]);
        assert!(matches!(shown[0], Tag::Price { unsure: true, .. }));
        assert_eq!(shown[1], Tag::None);
        // Nothing to choose between.
        assert_eq!(
            best(&tags(&page[2..], Ok(Some(&board)), None)),
            [Some(false)]
        );
        let same = [reward(Some("Vorana's Saga")), reward(Some("Olroth's Saga"))];
        assert_eq!(best(&tags(&same, Ok(Some(&board)), None)), [Some(false); 2]);
    }

    #[test]
    fn a_price_on_its_way_is_not_called_missing() {
        let page = [reward(Some("Aldur's Saga")), reward(None)];
        assert_eq!(tags(&page, Ok(None), None), [Tag::Waiting, Tag::None]);
        assert_eq!(tags(&page, Err(()), None), [Tag::None, Tag::None]);
        let board = Board { rows: Vec::new() };
        assert_eq!(tags(&page, Ok(Some(&board)), None), [Tag::None, Tag::None]);
    }

    /// Whatever the Settings show prices in, and the best by worth, not by
    /// number.
    #[test]
    fn each_price_is_in_the_currency_it_reads_best_in() {
        let board = Board {
            rows: vec![
                row("Aldur's Saga", 0.1, false),
                row("3x Exalted Orb", 0.01, false),
            ],
        };
        let rates = KeyRates {
            divine_in_exalted: Some(400.0),
            divine_in_chaos: Some(20.0),
            exalted_in_chaos: Some(0.05),
        };
        let page = [reward(Some("3x Exalted Orb")), reward(Some("Aldur's Saga"))];
        let shown = tags(&page, Ok(Some(&board)), Some(&rates));
        let prices: Vec<String> = shown
            .iter()
            .map(|t| match t {
                Tag::Price { price, .. } => price.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(prices, ["4 ex", "2 c"]);
        assert_eq!(best(&shown), [Some(false), Some(true)]);
    }

    /// Ches, 2026-12-29: the ends of the longer prices were cut off.
    #[test]
    fn the_boxes_are_as_wide_as_the_widest_price() {
        let ctx = egui::Context::default();
        let mut icons = Icons::new(std::path::PathBuf::new());
        let price = |amount: f64| Tag::Price {
            price: Money {
                amount,
                currency: "exalted".into(),
            },
            unsure: false,
            best: false,
        };
        let high = 1080.0;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let ctx = ui.ctx();
            let short = boxes_wide(ctx, high, &[price(3.0), Tag::Waiting], &mut icons);
            assert_eq!(short, WIDE * high);
            let long = [price(3.0), price(123_456_789_012.0), Tag::Waiting];
            let wide = boxes_wide(ctx, high, &long, &mut icons);
            assert!(wide > short, "{wide} for {short}");
            for tag in &long {
                let line = Line::new(ctx, high, tag, &mut icons).width();
                assert!(line + 2.0 * MARGIN * high <= wide, "{tag:?}: {line}");
            }
        });
        // egui panics when a frame's textures are dropped unlooked at.
        output.textures_delta.clear();
    }
}
