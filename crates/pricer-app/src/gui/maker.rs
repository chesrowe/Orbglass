//! "Make an item": the Crafting window's tab that goes from the item wanted
//! to the steps. On the left what it should have and what one costs to buy;
//! on the right the cheapest way to make it, drawn as the advisor's steps
//! are (`advisor.rs`), since the player follows both the same way.
//!
//! What it shows is worked out in `craft_maker.rs`.

use eframe::egui::{self, Color32, RichText, Ui, vec2};
use pricer_core::craft::advisor_words::{Picture, in_ten};
use pricer_core::craft::kit::Kit;
use pricer_core::craft::making_words as words;
use pricer_core::craft::{Affix, ModDef, orbs, pool};

use super::advisor::{
    GOOD, HEADING, LEFT, SIDE_BY_SIDE, WHITE, boxed, button, caps, picture, right_side, row,
    secret_odds, step,
};
use super::craft::{self, Craft, item_art};
use super::panel::{BAD, MUTED, PRICE, money};
use super::textures::Icons;
use super::{dropdown, look};
use crate::craft_maker::{Answer, Buy, LevelBox, Maker, Row};

/// A new modifier is asked for at this tier or better: good enough to want,
/// without the price of the very best.
const USUAL_TIER: usize = 3;
/// How wide the base search is: its box and the item level fill it.
const SEARCH: f32 = 330.0;

pub fn contents(ui: &mut Ui, m: &mut Maker, c: &mut Craft, icons: &mut Icons, height: f32) {
    if !craft::loaded_or_says(ui, c) {
        return;
    }
    let Some(kit) = c.kit() else { return };
    // The base's picture, once for each base.
    let base = m.base.as_ref().map(|b| b.name.clone());
    if base != m.pictured {
        c.more_art.extend(base.as_deref().and_then(item_art));
        m.pictured = base;
    }
    egui::ScrollArea::vertical()
        .id_salt("maker")
        .max_height(height)
        .auto_shrink([false, height.is_finite()])
        .show(ui, |ui| {
            if m.base.is_none() {
                no_base(ui, m, &kit);
                return;
            }
            // Taken out while it is drawn: what is pressed changes `m`.
            let answer = m.answer.take();
            let mut act = Act::default();
            if ui.available_width() >= SIDE_BY_SIDE {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(LEFT);
                        left(ui, m, &kit, answer.as_ref(), icons, &mut act);
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        right(ui, m, answer.as_ref(), icons, &mut act);
                    });
                });
            } else {
                left(ui, m, &kit, answer.as_ref(), icons, &mut act);
                ui.add_space(10.0);
                right(ui, m, answer.as_ref(), icons, &mut act);
            }
            m.answer = answer;
            done(m, act);
        });
}

/// What was clicked in one frame.
#[derive(Default)]
struct Act {
    /// The modifiers wanted, changed.
    picks: Option<Vec<String>>,
    level: Option<u32>,
    show: Option<usize>,
    another: bool,
    new_base: bool,
}

fn done(m: &mut Maker, act: Act) {
    if let Some(i) = act.show {
        m.shown = i;
    }
    if act.new_base {
        m.no_hand();
    }
    if let Some(picks) = act.picks {
        m.picks = picks;
        m.goal_changed();
    }
    if let Some(level) = act.level {
        m.set_level(level);
    }
    if act.another {
        m.start_over();
    }
}

fn no_base(ui: &mut Ui, m: &mut Maker, kit: &Kit) {
    if let Some(why) = &m.problem {
        ui.colored_label(BAD, why);
        ui.add_space(6.0);
    }
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        look::art_icon(ui, "icon-search", 48.0);
        ui.add_space(8.0);
        ui.label(caps(ui, "What do you want to make?", 22.0).color(HEADING));
        ui.label(
            RichText::new(
                "See an item you'd like? Hover it, on sale or in your stash, and press your price check key.",
            )
            .size(15.0)
            .color(WHITE),
        );
        ui.label(RichText::new("Or pick its base here, and then what it should have.").color(MUTED));
    });
    ui.add_space(12.0);
    let mut level = m.item_level;
    // In the middle, under what it goes with.
    let wide = SEARCH.min(ui.available_width());
    let picked = ui
        .horizontal_top(|ui| {
            ui.add_space((ui.available_width() - wide) / 2.0);
            ui.vertical(|ui| {
                ui.set_width(wide);
                craft::base_list(ui, &mut m.find, &mut level, kit)
            })
            .inner
        })
        .inner;
    m.item_level = level;
    if let Some(base) = picked {
        m.set_base(base);
    }
    ui.add_space(16.0);
}

/// What it should have, and what one costs to buy.
fn left(
    ui: &mut Ui,
    m: &Maker,
    kit: &Kit,
    answer: Option<&Answer>,
    icons: &mut Icons,
    act: &mut Act,
) {
    let Some(base) = &m.base else { return };
    if let Some(why) = &m.problem {
        ui.colored_label(BAD, why);
    }
    ui.horizontal(|ui| {
        let (at, _) = ui.allocate_exact_size(vec2(48.0, 48.0), egui::Sense::hover());
        look::paint_slot(ui, at);
        picture(ui, &Picture::Item(base.name.clone()), at.shrink(4.0), icons);
        ui.vertical(|ui| {
            ui.label(caps(ui, &base.name, 19.0).color(HEADING));
            ui.horizontal(|ui| {
                ui.label(RichText::new("item level").color(MUTED));
                let id = egui::Id::unique("making level");
                let mut held: LevelBox = ui.data(|d| d.get_temp(id)).unwrap_or_default();
                let mut level = held.shown(m.item_level);
                let level_box = ui
                    .add(egui::DragValue::new(&mut level).range(1..=100))
                    .on_hover_text("The best tiers need a high item level: most of them 75 to 82");
                // Not at each step of a drag: every change starts the sums
                // over.
                let changing = level_box.dragged() || level_box.has_focus();
                act.level = held.holds(level, m.item_level, changing);
                ui.data_mut(|d| d.insert_temp(id, held));
            });
        });
    });
    look::separator(ui);
    wanted(ui, m, kit, act);
    if !m.not_copied.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("Left out, because no known way of crafting can add it:").color(BAD),
        );
        for line in &m.not_copied {
            ui.label(RichText::new(line).color(MUTED));
        }
    }
    look::separator(ui);
    // Nothing is priced before something is asked for.
    if !m.picks.is_empty() {
        prices(ui, m, answer, icons);
    }
    ui.add_space(8.0);
    let wide = vec2(ui.available_width(), 34.0);
    if m.in_hand().is_some()
        && button(ui, "button", wide, "I start with a new base")
            .on_hover_text("Forgets the item you brought and starts the steps from a Normal base")
            .clicked()
    {
        act.new_base = true;
    }
    if button(ui, "button", wide, "Make something else").clicked() {
        act.another = true;
    }
    if let Some(note) = &m.note {
        ui.label(RichText::new(note).small().color(BAD));
    }
    if let Some(a) = answer.filter(|a| !a.unpriced.is_empty()) {
        ui.label(
            RichText::new(pricer_core::words::currencies_unpriced(a.unpriced.len()))
                .small()
                .color(MUTED),
        )
        .on_hover_text(a.unpriced.join("\n"));
    }
    if let Some(what) = answer.and_then(|a| a.left_out) {
        ui.label(
            RichText::new(format!(
                "{what} weren't considered: with this many modifiers there are too many ways to \
                 try them all."
            ))
            .small()
            .color(MUTED),
        );
    }
}

/// What one costs to buy and to make, and which is cheaper.
fn prices(ui: &mut Ui, m: &Maker, answer: Option<&Answer>, icons: &mut Icons) {
    row(ui, |ui| {
        ui.label(caps(ui, "Buying one", 15.0).color(PRICE));
        ui.with_layout(right_side(), |ui| match &m.buy {
            Buy::Found(Some(price)) => {
                money(ui, icons, &m.money(*price), WHITE, Some(17.0));
                ui.label(RichText::new("about").color(MUTED));
            }
            Buy::Found(None) => {
                ui.label(RichText::new("nobody sells one").color(MUTED))
                    .on_hover_text("No instant buyout on the trade site has all of these");
            }
            _ => {
                ui.spinner();
            }
        });
    });
    let best = answer.and_then(|a| a.ways.first());
    row(ui, |ui| {
        ui.label(caps(ui, "Making one", 15.0).color(PRICE));
        ui.with_layout(right_side(), |ui| {
            if let Some(w) = best {
                money(ui, icons, &m.money(w.average), WHITE, Some(17.0));
                ui.label(RichText::new("on average").color(MUTED));
            } else if m.working() {
                ui.spinner();
            } else if answer.is_some_and(|a| a.cannot.is_some()) {
                ui.label(RichText::new("no known way").color(MUTED));
            }
        });
    });
    if let (Buy::Found(price), Some(w)) = (&m.buy, best) {
        let (text, colour) = verdict(*price, w.average, m.in_hand().is_some());
        ui.label(caps(ui, text, 17.0).color(colour));
    }
}

/// Buy or make, in a line. Close calls go to buying: making one can take
/// many times its average.
fn verdict(buy: Option<f64>, make: f64, in_hand: bool) -> (&'static str, Color32) {
    match buy {
        None => ("Making it is the only way now", GOOD),
        Some(buy) if make < buy * 0.8 => ("Making it is cheaper", GOOD),
        Some(_) if in_hand => ("From here, buying one is cheaper", BAD),
        Some(_) => ("Buying it is cheaper", BAD),
    }
}

/// The modifiers wanted, each with its least tier, and one more to add.
fn wanted(ui: &mut Ui, m: &Maker, kit: &Kit, act: &mut Act) {
    let choices = m.choices(kit);
    let base_pool = m.base.as_ref().map(|b| kit.pool(b));
    let entries = base_pool.map(|p| kit.entries(&p)).unwrap_or_default();
    // A modifier's tiers, the best first.
    let tiers = |of: &ModDef| -> Vec<&ModDef> {
        choices
            .iter()
            .copied()
            .filter(|c| pool::kind(c) == pool::kind(of))
            .collect()
    };
    let allowed = m
        .base
        .as_ref()
        .map(|b| orbs::Allowed::of_base(&b.name))
        .unwrap_or_default();
    for side in [Affix::Prefix, Affix::Suffix] {
        let most = allowed.slots(side, orbs::Rarity::Rare);
        let here: Vec<&ModDef> = m
            .picks
            .iter()
            .filter_map(|id| kit.find(id))
            .filter(|d| d.affix == side)
            .collect();
        ui.label(caps(ui, words::heading(side), 14.0).color(MUTED));
        for d in &here {
            let words = ui.horizontal(|ui| {
                if ui
                    .small_button("x")
                    .on_hover_text("Take it off the list")
                    .clicked()
                {
                    act.picks = Some(m.picks.iter().filter(|p| **p != d.id).cloned().collect());
                }
                ui.add(
                    egui::Label::new(RichText::new(words::line(d, kit)).color(craft::MAGIC)).wrap(),
                )
                .rect
                .left()
            });
            // Its tier stands under its words, and ends where "Add a prefix"
            // does.
            let indent = words.inner - words.response.rect.left();
            let all = tiers(d);
            let label = |t: &ModDef| format!("{} or better", words::origin(t, &entries, kit));
            if all.len() < 2 {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    let tier = RichText::new(words::origin(d, &entries, kit));
                    ui.label(tier.small().color(MUTED));
                });
                continue;
            }
            ui.horizontal(|ui| {
                ui.add_space(indent);
                dropdown::combo(
                    ui,
                    ("making tier", &d.id),
                    all.len(),
                    |b| b.selected_text(label(d)).width(LEFT - 30.0 - indent),
                    |ui, search| {
                        for t in &all {
                            let text = format!(
                                "{}: {} (level {})",
                                words::origin(t, &entries, kit),
                                words::line(t, kit),
                                t.level
                            );
                            if search.row(ui, t.id == d.id, text).is_some_and(|r| r.picked) {
                                act.picks = Some(
                                    m.picks
                                        .iter()
                                        .map(|p| if *p == d.id { &t.id } else { p }.clone())
                                        .collect(),
                                );
                            }
                        }
                    },
                );
            });
        }
        if here.len() >= most {
            continue;
        }
        // One row for each kind: its tier is picked afterwards.
        let mut kinds: Vec<&ModDef> = Vec::new();
        for c in choices.iter().filter(|c| c.affix == side) {
            let taken = m
                .picks
                .iter()
                .filter_map(|id| kit.find(id))
                .chain(
                    kinds
                        .iter()
                        .copied()
                        .filter(|k| pool::kind(k) == pool::kind(c)),
                )
                .any(|p| p.families.iter().any(|f| c.families.contains(f)));
            if !taken {
                kinds.push(c);
            }
        }
        let add = match side {
            Affix::Prefix => "Add a prefix",
            Affix::Suffix => "Add a suffix",
        };
        dropdown::combo(
            ui,
            ("making add", add),
            kinds.len(),
            |b| b.selected_text(add).width(LEFT - 30.0),
            |ui, search| {
                for k in &kinds {
                    if search
                        .row(ui, false, words::line(k, kit))
                        .is_some_and(|r| r.picked)
                    {
                        let mut picks = m.picks.clone();
                        picks.push(usual(&tiers(k), m.item_level).id.clone());
                        act.picks = Some(picks);
                    }
                }
            },
        );
    }
}

/// The tier a new modifier starts at, of its `tiers` (the best first).
fn usual<'a>(tiers: &[&'a ModDef], item_level: u32) -> &'a ModDef {
    let can: Vec<&&ModDef> = tiers.iter().filter(|t| t.level <= item_level).collect();
    can.get(USUAL_TIER - 1)
        .or(can.last())
        .copied()
        .unwrap_or(&tiers[0])
}

/// The cheapest way as steps, what they may give, what it takes, and the
/// other ways.
fn right(ui: &mut Ui, m: &Maker, answer: Option<&Answer>, icons: &mut Icons, act: &mut Act) {
    if m.picks.is_empty() {
        boxed(ui, |ui| {
            ui.label(caps(ui, "Pick what it should have", 20.0).color(HEADING));
            ui.label(
                RichText::new(
                    "Add prefixes and suffixes on the left: the cheapest way shows here.",
                )
                .color(PRICE),
            );
        });
        return;
    }
    let Some(answer) = answer else {
        boxed(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if m.has_costs() {
                    "Trying every way to make it. With many modifiers this can take half a minute..."
                } else {
                    "Reading what the currencies cost..."
                });
            });
        });
        return;
    };
    let Some(way) = answer.ways.get(m.shown).or(answer.ways.first()) else {
        boxed(ui, |ui| {
            // Not "can't be made": the item copied may well exist, made in a
            // way the app doesn't know.
            ui.label(caps(ui, "I don't know a way to make this", 20.0).color(HEADING));
            ui.label(
                answer
                    .cannot
                    .as_deref()
                    .unwrap_or("There is no known way to make it."),
            );
            if !answer.unpriced.is_empty() {
                let missing = format!("Without a price: {}.", answer.unpriced.join(", "));
                ui.label(RichText::new(missing).color(MUTED));
            }
        });
        return;
    };
    boxed(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(caps(ui, "Do this", 22.0).color(HEADING));
            if m.working() {
                ui.spinner();
            }
        });
        look::separator(ui);
        for (i, s) in way.steps.iter().enumerate() {
            step(ui, i + 1, s, s.cost.map(|c| m.money(c)), icons);
        }
        if !way.mights.is_empty() {
            look::separator(ui);
            ui.label(caps(ui, "What you might roll", 15.0).color(MUTED));
            for might in &way.mights {
                may(ui, might);
            }
        }
    });
    if !way.uses.is_empty() {
        shopping(ui, m, way, icons);
    }
    others(ui, m, answer, icons, act);
    ui.add_space(6.0);
    secret_odds(ui);
}

fn may(ui: &mut Ui, might: &words::Might) {
    ui.horizontal(|ui| {
        let (sign, mark, colour) = match (might.good, might.bad) {
            (true, _) => ("tick", "+", GOOD),
            (_, true) => ("cross", "-", BAD),
            // Neither: a cross beside "nothing lost" says two things at once.
            _ => ("", "", MUTED),
        };
        if sign.is_empty() {
            ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
        } else if look::art_icon(ui, sign, 18.0).is_none() {
            ui.colored_label(colour, mark);
        }
        ui.add_sized(
            vec2(70.0, 20.0),
            egui::Label::new(caps(ui, &in_ten(might.share), 14.0).color(WHITE)),
        );
        ui.with_layout(right_side(), |ui| {
            ui.label(caps(ui, &might.then, 13.0).color(MUTED));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&might.what).color(PRICE)).wrap())
                    .on_hover_text(&might.what);
            });
        });
    });
}

/// What to have ready, and what it comes to.
fn shopping(ui: &mut Ui, m: &Maker, way: &Row, icons: &mut Icons) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(caps(ui, "What you'll need", 17.0).color(HEADING));
        ui.with_layout(right_side(), |ui| {
            ui.label(RichText::new("on average").color(MUTED));
            money(ui, icons, &m.money(way.average), WHITE, Some(15.0));
        });
    });
    // Put in rows by hand: egui's wrapping row gives a picture with its words
    // all the room left and never breaks before it, so the list ran off the
    // window's edge.
    const SLOT: f32 = 30.0;
    const APART: f32 = 14.0;
    let space = ui.spacing().item_spacing.x;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let room = ui.available_width();
    let mut rows: Vec<Vec<(&str, String, f64)>> = Vec::new();
    let mut used = f32::INFINITY;
    for (name, times, each) in &way.uses {
        let words = words::how_many(*times, name);
        let galley = ui
            .painter()
            .layout_no_wrap(words.clone(), font.clone(), PRICE);
        let wide = SLOT + space * 2.0 + galley.size().x + APART;
        if used + wide > room {
            rows.push(Vec::new());
            used = 0.0;
        }
        used += wide;
        if let Some(last) = rows.last_mut() {
            last.push((name, words, *each));
        }
    }
    for uses in rows {
        ui.horizontal(|ui| {
            // Or each picture would push the row's middle a little lower.
            ui.set_min_height(SLOT);
            for (name, words, each) in uses {
                let price = m.money(each);
                let hint = format!("{} {} each", price.amount, price.currency);
                let (at, slot) = ui.allocate_exact_size(vec2(SLOT, SLOT), egui::Sense::hover());
                look::paint_slot(ui, at);
                picture(ui, &Picture::Item(name.to_owned()), at.shrink(3.0), icons);
                slot.on_hover_text(&hint);
                ui.label(RichText::new(words).color(PRICE))
                    .on_hover_text(hint);
                ui.add_space(APART);
            }
        });
    }
    for (words, sum) in [
        ("Half the time it costs less than", way.half),
        ("1 time in 10 it costs more than", way.most),
    ] {
        ui.horizontal(|ui| {
            ui.label(RichText::new(words).color(MUTED));
            money(ui, icons, &m.money(sum), WHITE, None);
        });
    }
}

fn others(ui: &mut Ui, m: &Maker, answer: &Answer, icons: &mut Icons, act: &mut Act) {
    if answer.ways.len() < 2 {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(caps(ui, "Other ways", 17.0).color(HEADING));
        ui.with_layout(right_side(), |ui| {
            ui.label(RichText::new("click one to see its steps").color(MUTED));
        });
    });
    for (i, w) in answer
        .ways
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != m.shown)
    {
        let response = super::advisor::way_row(ui, &w.name, |ui| {
            for (name, ..) in w.uses.iter().take(3) {
                let (at, _) = ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::hover());
                look::paint_slot(ui, at);
                picture(ui, &Picture::Item(name.clone()), at.shrink(3.0), icons);
            }
            ui.with_layout(right_side(), |ui| {
                ui.label(caps(ui, "on average", 13.0).color(MUTED));
                money(ui, icons, &m.money(w.average), WHITE, Some(15.0));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let name = egui::Label::new(caps(ui, &w.name, 15.0).color(WHITE));
                    ui.add(name.wrap().selectable(false));
                });
            });
        });
        if response.clicked() {
            act.show = Some(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn making_is_advised_only_when_clearly_cheaper() {
        assert_eq!(verdict(Some(100.0), 70.0, false).0, "Making it is cheaper");
        assert_eq!(verdict(Some(100.0), 95.0, false).0, "Buying it is cheaper");
        assert_eq!(verdict(None, 95.0, true).0, "Making it is the only way now");
    }
}
