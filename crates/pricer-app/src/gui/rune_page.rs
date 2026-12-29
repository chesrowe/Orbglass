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
use pricer_core::market::{Board, Row};
use pricer_core::price::{Money, amount_text};
use pricer_core::rune_page::{self, PRICES_LEFT, Reward};

use super::panel::{MUTED, PRICE};
use super::textures::Icons;
use super::win::{self, Window};

/// How often the page is looked for, or looked at: closing it has to take the
/// prices away before they are in the way.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// How often it's asked whether to look at all, while not.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// A price's box, in parts of the screen's height, as the page itself: about
/// as tall as a row's name line, and as wide as the page's edge and a little
/// more.
const WIDE: f32 = 0.056;
const TALL: f32 = 0.035;
/// Its number's size, and the smaller words'.
const NUMBER: f32 = 0.0165;
const WORDS: f32 = 0.0115;

const TITLE: &str = "Orbglass reward prices";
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
        }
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
        })
    }

    /// Called every frame: the prices beside the open page. `prices` is the
    /// Runeshape Rewards tab's board; an error says why there is none, and
    /// nothing that it's on its way.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        over_game: bool,
        prices: Result<Option<&Board>, ()>,
        icons: &mut Icons,
    ) {
        let page = self.tell.known.lock().unwrap().page.clone();
        let Some(page) = page.filter(|p| over_game && !p.rewards.is_empty()) else {
            // Not drawn this frame, so egui closes its window.
            self.window = None;
            return;
        };
        let tags = tags(&page.rewards, prices);
        let high = page.height as f32;
        let list = rune_page::list_spot(page.height);
        // Half a box above and below the list: a name at its very edge has
        // its price beside it all the same.
        let spare = (TALL * high / 2.0).ceil() as i32;
        let at = (
            page.corner.0 + (PRICES_LEFT * f64::from(page.height)).round() as i32,
            page.corner.1 + list.y - spare,
        );
        let size = ((WIDE * high).ceil() as i32, list.height + 2 * spare);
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
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(TITLE),
            builder,
            |ui, _class| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        // The page is in pixels, whatever the app's own size.
                        let points = high / ui.ctx().pixels_per_point();
                        for (reward, tag) in page.rewards.iter().zip(&tags) {
                            let middle = reward.middle - (list.y - spare) as f32;
                            let middle = middle / high * points;
                            paint(ui, middle, points, tag, icons);
                        }
                    });
            },
        );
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

/// Each reward's tag.
fn tags(rewards: &[Reward], prices: Result<Option<&Board>, ()>) -> Vec<Tag> {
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
            price: r.price.clone(),
            unsure: r.thin,
            best: choice && worth(r) >= most,
        },
        None if reward.name.is_some() && prices == Ok(None) => Tag::Waiting,
        None => Tag::None,
    };
    rewards.iter().zip(&rows).map(tag).collect()
}

/// One price, its middle `middle` points down the window; the screen is
/// `high` points high.
fn paint(ui: &Ui, middle: f32, high: f32, tag: &Tag, icons: &mut Icons) {
    let room = ui.max_rect();
    let size = vec2(WIDE, TALL) * high - vec2(2.0, 0.0);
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
    let words = |text: &str, at: egui::Pos2, color: Color32| {
        let font = FontId::proportional(WORDS * high);
        painter.text(at, Align2::CENTER_CENTER, text, font, color);
    };
    let (price, unsure) = match tag {
        Tag::Price { price, unsure, .. } => (price, *unsure),
        Tag::Waiting => return words("...", rect.center(), MUTED),
        Tag::None => return words("no price", rect.center(), MUTED),
    };
    let color = if unsure { MUTED } else { PRICE };
    let icon = icons.get(ui.ctx(), &price.currency);
    let text = match icon {
        Some(_) => amount_text(price.amount),
        None => price.to_string(),
    };
    // Without the currency's picture its name has to fit in.
    let number = if icon.is_some() { NUMBER } else { WORDS };
    let text = painter.layout_no_wrap(text, FontId::proportional(number * high), color);
    let side = icon.as_ref().map_or(0.0, |_| NUMBER * 1.3 * high);
    let gap = if icon.is_some() { 3.0 } else { 0.0 };
    let up = if best { size.y * 0.16 } else { 0.0 };
    let line = rect.center().y - up;
    let left = rect.center().x - (text.size().x + gap + side) / 2.0;
    let after = left + text.size().x + gap;
    painter.galley(pos2(left, line - text.size().y / 2.0), text, color);
    if let Some(icon) = icon {
        let at = Rect::from_min_size(pos2(after, line - side / 2.0), vec2(side, side));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(icon.id(), at, whole, Color32::WHITE);
    }
    if best {
        let at = pos2(rect.center().x, rect.bottom() - size.y * 0.21);
        words("best", at, GOLD);
    }
}

/// Its part of the Settings.
pub fn section(ui: &mut Ui, on: &mut bool) {
    super::look::heading(ui, "Runeshape rewards");
    ui.checkbox(on, "Show prices on the Runeshape Combinations page (new)")
        .on_hover_text(
            "Still being tested. When you open that page in the game, each reward's price \
             shows beside it, and the most valuable is marked \"best\". The prices are the \
             ones in the Market, under Runeshape Rewards; a grey one may be off. The app \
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
        let shown = tags(&page, Ok(Some(&board)));
        assert_eq!(best(&shown), [Some(false), None, Some(true)]);
        assert!(matches!(shown[0], Tag::Price { unsure: true, .. }));
        assert_eq!(shown[1], Tag::None);
        // Nothing to choose between.
        assert_eq!(best(&tags(&page[2..], Ok(Some(&board)))), [Some(false)]);
        let same = [reward(Some("Vorana's Saga")), reward(Some("Olroth's Saga"))];
        assert_eq!(best(&tags(&same, Ok(Some(&board)))), [Some(false); 2]);
    }

    #[test]
    fn a_price_on_its_way_is_not_called_missing() {
        let page = [reward(Some("Aldur's Saga")), reward(None)];
        assert_eq!(tags(&page, Ok(None)), [Tag::Waiting, Tag::None]);
        assert_eq!(tags(&page, Err(())), [Tag::None, Tag::None]);
        let board = Board { rows: Vec::new() };
        assert_eq!(tags(&page, Ok(Some(&board))), [Tag::None, Tag::None]);
    }
}
