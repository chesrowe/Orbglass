//! The Skill rotation tab's "Play the fight": the rotation played back on
//! its pack layout like a small film, poisons spreading and enemies dying
//! (Ches, 2026-12-26: to see why one rotation clears faster than another).
//! It takes the place of the layout's still picture while it's open; it is
//! no window of its own.
//!
//! What happened is `pricer_core::rotation::replay`'s, made here when the
//! button is pressed: Path of Building's numbers came with the rotation's
//! outcome, so nothing is asked of the helper and there is nothing to wait
//! for. This file only draws a moment of it and moves the clock.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui};
use eframe::egui::{pos2, vec2};
use pricer_core::pack_layout::{PLAYER, Point};
use pricer_core::pob::dps_number;
use pricer_core::rotation::{
    EnemyThen, Moment, Replay, ReplayEnemy, ReplayStrike, ReplayUse, Rotation, RotationWorked,
    replay,
};
use serde_json::{Value, json};

use super::gem_icons;
use super::look;
use super::pack_grid::{AREA_EDGE, ENEMY_DOT, GRID, GRID_BACK, MAIN_RING, PLAYER_DOT, TOUGH_DOT};
use super::panel::{BAD, MUTED, RISING};

/// An enemy with any poison on it: seeing the colour spread over the pack
/// is the point of the picture.
const POISONED_DOT: Color32 = Color32::from_rgb(130, 180, 60);
/// The circle of what goes off by itself, apart from your own uses' gold.
const BY_ITSELF: Color32 = Color32::from_rgb(170, 200, 90);
const LIFE: Color32 = Color32::from_rgb(200, 60, 50);
const LIFE_GONE: Color32 = Color32::from_rgb(60, 24, 22);
const DEAD: Color32 = Color32::from_rgb(120, 114, 104);

/// The speeds offered. A pack of a strong build is dead in under a second,
/// so it starts slowed down.
const SPEEDS: [(f64, &str); 4] = [(0.25, "1/4"), (0.5, "1/2"), (1.0, "1x"), (2.0, "2x")];
const FIRST_SPEED: f64 = 0.5;

/// How long an area stays lit once it lands, in seconds of watching (so it
/// can be seen at any speed).
const LIT: f64 = 0.45;

/// The seconds of the fight the strip shows at once: more, and the icons
/// of quick skills run into each other.
const STRIP_SECONDS: f64 = 10.0;

/// The player on the tab: closed until "Play the fight" is pressed.
pub struct Player {
    showing: Option<Showing>,
    /// Kept while closed, so the next fight plays as the last did.
    speed: f64,
    /// Why there was nothing to play.
    problem: Option<String>,
}

struct Showing {
    replay: Replay,
    /// Seconds into the fight.
    at: f64,
    playing: bool,
    /// The clock at the last frame drawn, to know what time has passed.
    /// Not a frame's length: a frame can be laid out twice.
    clock: Option<f64>,
    /// Where the strip starts. Kept, as it must not move under a drag.
    strip_from: f64,
}

impl Player {
    pub fn new() -> Player {
        Player {
            showing: None,
            speed: FIRST_SPEED,
            problem: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.showing.is_some()
    }

    pub fn close(&mut self) {
        self.showing = None;
        self.problem = None;
    }

    /// Plays `rotation` from its start, with the numbers it was worked out
    /// with.
    fn play(&mut self, rotation: &Rotation, worked: &RotationWorked) {
        self.close();
        match replay(
            rotation,
            &rotation.played_with(&worked.build),
            &worked.numbers,
        ) {
            Ok(replay) => {
                self.showing = Some(Showing {
                    replay,
                    at: 0.0,
                    playing: true,
                    clock: None,
                    strip_from: 0.0,
                })
            }
            Err(e) => self.problem = Some(e),
        }
    }

    /// The rotation was worked out again (a step changed, another was
    /// picked): what's open plays the new one, so a change can be watched
    /// without opening it again.
    pub fn renew(&mut self, rotation: &Rotation, worked: Option<&RotationWorked>) {
        if !self.is_open() {
            // What was wrong was of the rotation before.
            self.problem = None;
            return;
        }
        match worked.filter(|w| w.result.is_some()) {
            Some(w) => self.play(rotation, w),
            None => self.close(),
        }
    }

    /// For the harness.
    pub fn state(&self) -> Value {
        let Some(s) = &self.showing else {
            return json!({ "open": false, "problem": self.problem });
        };
        let m = s.replay.moment(s.at);
        json!({
            "open": true,
            "problem": null,
            "at": s.at,
            "playing": s.playing,
            "speed": self.speed,
            "seconds": s.replay.seconds,
            "pack": m.pack,
            "standing": m.enemies.iter().filter(|e| !e.dead).count(),
            "dead": s.replay.dead_by(s.at),
            "died": s.replay.dead_by(s.replay.seconds),
            "packs_cleared": s.replay.cleared.len(),
            "uses": s.replay.uses.len(),
            "strikes": s.replay.strikes.len(),
            "cut_short": s.replay.cut_short,
            "dealt": m.dealt,
            "you": { "x": s.replay.you(s.at).x, "y": s.replay.you(s.at).y },
            "steps_taken": s.replay.stands.iter().filter(|x| x.walked).count(),
        })
    }
}

/// The button that opens it. `ready`: the numbers shown are this rotation's
/// (not an older one's, while Path of Building works a change out).
pub fn open_button(
    ui: &mut Ui,
    player: &mut Player,
    rotation: &Rotation,
    worked: &RotationWorked,
    ready: bool,
) {
    let plain = egui::Button::new("Play the fight");
    if look::main_button(ui, ready, "Play the fight", plain)
        .on_hover_text("Watch this rotation on the enemies above, blow by blow")
        .clicked()
    {
        player.play(rotation, worked);
    }
    if let Some(p) = &player.problem {
        ui.colored_label(BAD, format!("Can't play it: {p}"));
    }
}

/// The fight being watched, if it's open.
pub fn show(ui: &mut Ui, player: &mut Player) {
    let mut close = false;
    let speed = &mut player.speed;
    let Some(s) = &mut player.showing else {
        return;
    };
    tick(ui, s, *speed);
    let now = s.replay.moment(s.at);
    status(ui, s, &now);
    field(ui, s, &now, *speed);
    strip(ui, s);
    if s.replay.seconds > STRIP_SECONDS {
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 16.0).max(80.0);
            let whole = egui::Slider::new(&mut s.at, 0.0..=s.replay.seconds).show_value(false);
            if ui.add(whole).on_hover_text("The whole fight").dragged() {
                s.playing = false;
            }
        });
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let over = s.at >= s.replay.seconds;
        let word = if s.playing { "Pause" } else { "Play" };
        if look::main_button(ui, true, word, egui::Button::new(word)).clicked() {
            if over {
                s.at = 0.0;
            }
            s.playing = !s.playing;
        }
        if plate(ui, "Start over").clicked() {
            s.at = 0.0;
            s.playing = true;
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Speed").color(MUTED));
        for (times, words) in SPEEDS {
            if ui.selectable_label(*speed == times, words).clicked() {
                *speed = times;
            }
        }
        ui.add_space(8.0);
        close = plate(ui, "Close").clicked();
    });
    notes(ui, &s.replay);
    if close {
        player.close();
    }
}

/// Time passes, while it plays.
fn tick(ui: &Ui, s: &mut Showing, speed: f64) {
    let clock = ui.input(|i| i.time);
    let passed = s.clock.map_or(0.0, |was| clock - was);
    s.clock = Some(clock);
    if !s.playing {
        return;
    }
    // At most a tenth of a second at once: hidden behind another tab it
    // isn't drawn, and it goes on from where it was, not from where it
    // would have come to.
    s.at += passed.clamp(0.0, 0.1) * speed;
    if s.at >= s.replay.seconds {
        s.at = s.replay.seconds;
        s.playing = false;
    } else {
        ui.ctx().request_repaint();
    }
}

/// A button of the game's stone, or egui's own without its art.
fn plate(ui: &mut Ui, label: &str) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let words = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE)
        .size();
    let size = vec2(words.x + 44.0, 32.0);
    look::art_button(ui, "button", None, size, label).unwrap_or_else(|| ui.button(label))
}

/// What you're doing, how the pack stands, the time.
fn status(ui: &mut Ui, s: &Showing, now: &Moment) {
    ui.horizontal_wrapped(|ui| {
        // As tall as its picture from the start, so the line (and all below
        // it) stays put as skills come and go.
        ui.set_min_height(30.0);
        match s.replay.using(s.at) {
            Some(u) => {
                gem_icons::paint_skill(ui, &u.skill, 28.0);
                ui.label(RichText::new(&u.skill).size(17.0).strong());
                if let Some(text) = reach_words(&s.replay, u) {
                    ui.label(RichText::new(text).color(MUTED));
                }
            }
            None if s.at >= s.replay.seconds => {
                ui.label(RichText::new("The end").size(17.0).strong());
            }
            None => {
                ui.label(RichText::new("Waiting for a cooldown").size(17.0));
            }
        }
        ui.label(RichText::new("·").color(MUTED));
        ui.label(RichText::new(pack_words(now, s.replay.life.is_some())).strong());
        ui.label(RichText::new("·").color(MUTED));
        ui.label(
            RichText::new(format!("{:.2} s", s.at))
                .size(17.0)
                .strong()
                .color(MAIN_RING),
        );
    });
}

/// "hits 2 of 5": whom a use reached, of those standing then. None for one
/// that lands on nobody (Shroud), or later (a trap thrown in Stealth).
fn reach_words(r: &Replay, u: &ReplayUse) -> Option<String> {
    let strike = r
        .strikes
        .iter()
        .find(|x| !x.by_itself && x.skill == u.skill && (x.at - u.at).abs() < 1e-9)?;
    let pack = r.enemies.get(*strike.reached.first()?)?.pack;
    let standing = r
        .enemies
        .iter()
        .filter(|e| e.pack == pack && e.died.is_none_or(|d| d >= strike.at))
        .count();
    (standing > 1).then(|| format!("hits {} of {standing}", strike.reached.len()))
}

fn pack_words(now: &Moment, die: bool) -> String {
    if !die {
        return format!("{} damage dealt", dps_number(now.dealt));
    }
    let left = now.enemies.iter().filter(|e| !e.dead).count();
    match now.enemies.as_slice() {
        [one] => format!(
            "Enemy {}, {:.0}% life left",
            now.pack + 1,
            100.0 * one.left.unwrap_or(0.0)
        ),
        all => format!("Pack {}, {left} of {} left", now.pack + 1, all.len()),
    }
}

/// Where enemy `k` of `pack` is drawn, in metres. Enemies on one spot (a
/// rotation from before the layouts) are drawn a little apart, or there
/// would be one dot to look at.
fn drawn_at(e: &ReplayEnemy, k: usize, one_spot: bool) -> Point {
    if !one_spot {
        return e.at;
    }
    // A sunflower, as the loose pack stands: even, and the same each time.
    let r = 0.55 * (k as f64).sqrt();
    let a = 2.4 * k as f64;
    Point::new(e.at.x + r * a.sin(), e.at.y + r * a.cos())
}

/// The layout with the enemies as they are now.
fn field(ui: &mut Ui, s: &Showing, now: &Moment, speed: f64) {
    let r = &s.replay;
    let first: Vec<&ReplayEnemy> = r.enemies.iter().filter(|e| e.pack == 0).collect();
    let one_spot = first.len() > 1 && first.iter().all(|e| e.at == first[0].at);
    let spots: Vec<Point> = first
        .iter()
        .enumerate()
        .map(|(k, e)| drawn_at(e, k, one_spot))
        .collect();
    let width = ui.available_width();
    let height = (width * 0.45).clamp(220.0, 360.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, GRID_BACK);

    // You and every spot, with room for a life bar above and symbols beside.
    // Everywhere you go in the whole fight, so the picture doesn't change
    // size as you step back for a throw.
    let stood = || r.stands.iter().map(|s| s.place);
    let all = || spots.iter().copied().chain([PLAYER]).chain(stood());
    let (left, right) = (
        all().map(|p| p.x).fold(f64::INFINITY, f64::min) - 1.0,
        all().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max) + 1.0,
    );
    let (near, far) = (
        all().map(|p| p.y).fold(f64::INFINITY, f64::min) - 0.9,
        all().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max) + 0.9,
    );
    let scale = (width / (right - left) as f32)
        .min(height / (far - near) as f32)
        .min(64.0);
    let mid = Point::new((left + right) / 2.0, (near + far) / 2.0);
    // Metres to the picture: away from you goes up, as on the still one.
    let to = |p: Point| -> Pos2 {
        pos2(
            rect.center().x + (p.x - mid.x) as f32 * scale,
            rect.center().y - (p.y - mid.y) as f32 * scale,
        )
    };
    // A line every metre.
    let line = Stroke::new(1.0, GRID);
    let across = f64::from(width / scale / 2.0);
    for x in (mid.x - across).ceil() as i64..=(mid.x + across).floor() as i64 {
        painter.vline(to(Point::new(x as f64, 0.0)).x, rect.y_range(), line);
    }
    let up = f64::from(height / scale / 2.0);
    for y in (mid.y - up).ceil() as i64..=(mid.y + up).floor() as i64 {
        painter.hline(rect.x_range(), to(Point::new(0.0, y as f64)).y, line);
    }

    let spot_of = |enemy: usize| -> Option<Pos2> {
        let e = r.enemies.get(enemy)?;
        let k = enemy.checked_sub(first.len() * e.pack)?;
        Some(to(drawn_at(e, k, one_spot)))
    };
    // What landed just now: its area, or without one, whom it hit.
    let lit = LIT * speed;
    let landed = r.strikes.partition_point(|x| x.at <= s.at);
    let fresh: Vec<(&ReplayStrike, f32)> = r.strikes[..landed]
        .iter()
        .rev()
        .take_while(|x| s.at - x.at < lit)
        .map(|x| (x, (1.0 - (s.at - x.at) / lit) as f32))
        .collect();
    let dot = (0.2 * scale).clamp(5.0, 11.0);
    for (x, glow) in fresh.iter().rev() {
        let colour = if x.by_itself { BY_ITSELF } else { AREA_EDGE };
        if let Some(radius) = x.radius {
            let (c, radius) = (to(x.centre), radius as f32 * scale);
            painter.circle(
                c,
                radius,
                colour.gamma_multiply(0.18 * glow),
                Stroke::new(2.0, colour.gamma_multiply(*glow)),
            );
        }
        for p in x.reached.iter().filter_map(|&e| spot_of(e)) {
            painter.circle_filled(p, dot + 5.0, colour.gamma_multiply(0.45 * glow));
        }
    }

    // A pack killed at one blow is followed by the next at once: its last
    // deaths fade over the fresh one.
    for (i, e) in r.enemies.iter().enumerate() {
        let since = e.died.map(|d| s.at - d);
        let old = e.pack != now.pack;
        if let Some(since) = since.filter(|x| old && (0.0..lit).contains(x))
            && let Some(p) = spot_of(i)
        {
            cross(&painter, p, dot * 1.3, (1.0 - since / lit) as f32);
        }
    }
    // The dead first, so nobody standing is hidden by one.
    let mut order: Vec<&EnemyThen> = now.enemies.iter().collect();
    order.sort_by_key(|e| (!e.dead, e.main));
    let mut pointed = None;
    for e in order {
        let Some(p) = spot_of(e.enemy) else {
            continue;
        };
        if e.dead {
            cross(&painter, p, dot * 0.9, 0.8);
            continue;
        }
        let tough = r.enemies[e.enemy].tough;
        draw_enemy(ui, &painter, p, dot, e, tough);
        if response
            .hover_pos()
            .is_some_and(|at| at.distance(p) < dot + 8.0)
        {
            pointed = Some(e);
        }
    }
    let you = to(r.you(s.at));
    painter.circle_filled(you, dot * 0.85, PLAYER_DOT);
    let small = egui::TextStyle::Small.resolve(ui.style());
    painter.text(
        you + vec2(0.0, dot + 1.0),
        Align2::CENTER_TOP,
        "You",
        small,
        MUTED,
    );
    // What went off by itself is named by its picture, in the corner: on
    // the field it would cover the enemies it went off on.
    let mut at = rect.left_top() + vec2(8.0, 8.0);
    let mut named: Vec<&str> = Vec::new();
    for (x, glow) in fresh.iter().filter(|(x, _)| x.by_itself) {
        if named.contains(&x.skill.as_str()) {
            continue;
        }
        named.push(&x.skill);
        let icon = Rect::from_min_size(at, vec2(22.0, 22.0));
        paint_icon(ui, &painter, &x.skill, icon, *glow);
        painter.text(
            icon.right_center() + vec2(6.0, 0.0),
            Align2::LEFT_CENTER,
            &x.skill,
            egui::TextStyle::Body.resolve(ui.style()),
            BY_ITSELF.gamma_multiply(*glow),
        );
        at.y += 26.0;
    }
    if let Some(e) = pointed {
        response.on_hover_ui_at_pointer(|ui| enemy_words(ui, e));
    }
}

/// An enemy standing: its dot, life, and the debuffs on it.
fn draw_enemy(ui: &Ui, painter: &egui::Painter, p: Pos2, dot: f32, e: &EnemyThen, tough: bool) {
    let poisoned = e
        .debuffs
        .iter()
        .any(|d| matches!(d.name, "Poisoned" | "Necrotic Poison"));
    let dot = if tough { dot * 1.4 } else { dot };
    let colour = match (poisoned, tough) {
        (true, _) => POISONED_DOT,
        (false, true) => TOUGH_DOT,
        (false, false) => ENEMY_DOT,
    };
    painter.circle_filled(p, dot, colour);
    if tough && poisoned {
        // Still the tough one, whatever its colour.
        painter.circle_stroke(p, dot, Stroke::new(2.0, TOUGH_DOT));
    }
    if e.main {
        painter.circle_stroke(p, dot + 3.0, Stroke::new(1.5, MAIN_RING));
    }
    if let Some(left) = e.left {
        let bar = Rect::from_center_size(p - vec2(0.0, dot + 8.0), vec2(dot * 3.4, 4.0));
        painter.rect_filled(bar, 1.0, LIFE_GONE);
        let mut full = bar;
        full.set_width(bar.width() * left.clamp(0.0, 1.0) as f32);
        painter.rect_filled(full, 1.0, LIFE);
    }
    // Beside it, three to a column: the names are on hover.
    const SIDE: f32 = 15.0;
    let rows = e.debuffs.len().min(3) as f32;
    let start = p + vec2(dot + 6.0, -rows * (SIDE + 1.0) / 2.0);
    for (k, d) in e.debuffs.iter().enumerate() {
        let at = start + vec2((k / 3) as f32 * 30.0, (k % 3) as f32 * (SIDE + 1.0));
        let icon = Rect::from_min_size(at, vec2(SIDE, SIDE));
        let art = pricer_core::debuffs::find(d.name)
            .and_then(|found| gem_icons::art_texture(ui.ctx(), found.art));
        match art {
            Some(t) => {
                painter.image(t.id(), icon, WHOLE, Color32::WHITE);
            }
            // Without the game's files: its first letter, rather than a
            // number beside nothing.
            None => {
                painter.text(
                    icon.center(),
                    Align2::CENTER_CENTER,
                    &d.name[..1],
                    FontId::proportional(12.0),
                    POISONED_DOT,
                );
            }
        }
        let count = d.count.round();
        if count >= 2.0 {
            painter.text(
                icon.right_center() + vec2(2.0, 0.0),
                Align2::LEFT_CENTER,
                format!("{count:.0}"),
                FontId::proportional(11.0),
                Color32::from_gray(225),
            );
        }
    }
}

/// A picture's whole face, as `Painter::image` takes it.
const WHOLE: Rect = Rect {
    min: pos2(0.0, 0.0),
    max: pos2(1.0, 1.0),
};

fn paint_icon(ui: &Ui, painter: &egui::Painter, skill: &str, rect: Rect, glow: f32) {
    if let Some(t) = gem_icons::skill_texture(ui.ctx(), skill) {
        painter.image(t.id(), rect, WHOLE, Color32::WHITE.gamma_multiply(glow));
    } else {
        // Its place, until its picture is there.
        let edge = Stroke::new(1.0, AREA_EDGE.gamma_multiply(0.6 * glow));
        painter.rect_stroke(rect.shrink(1.0), 2.0, edge, egui::StrokeKind::Inside);
    }
}

/// An enemy's life and debuffs in words, under the pointer.
fn enemy_words(ui: &mut Ui, e: &EnemyThen) {
    if e.main {
        ui.label(RichText::new("The main target").strong());
    }
    if let Some(left) = e.left {
        ui.label(format!("{:.0}% life left", 100.0 * left));
    }
    for d in &e.debuffs {
        ui.horizontal(|ui| {
            if let Some(found) = pricer_core::debuffs::find(d.name) {
                gem_icons::paint_debuff(ui, found, 16.0);
            }
            ui.label(format!("{} x{:.1}", d.name, d.count));
        });
    }
    if e.debuffs.is_empty() {
        ui.label(RichText::new("Nothing on it").color(MUTED));
    }
}

fn cross(painter: &egui::Painter, p: Pos2, size: f32, glow: f32) {
    let stroke = Stroke::new(2.0, DEAD.gamma_multiply(glow));
    let d = vec2(size, size) * 0.6;
    painter.line_segment([p - d, p + d], stroke);
    let d = vec2(d.x, -d.y);
    painter.line_segment([p - d, p + d], stroke);
}

/// What happened when: what you use, what goes off by itself, the deaths.
/// Clicked or dragged, the fight is seen at that moment.
fn strip(ui: &mut Ui, s: &mut Showing) {
    let r = &s.replay;
    const ROW: f32 = 24.0;
    let lanes: &[&str] = if r.life.is_some() {
        &["You use", "Goes off", "Deaths"]
    } else {
        &["You use", "Goes off"]
    };
    let height = 10.0 + ROW * lanes.len() as f32;
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Fight timeline"));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, look::GROUND);
    let small = egui::TextStyle::Small.resolve(ui.style());
    let lane = |k: usize| rect.top() + 5.0 + ROW * (k as f32 + 0.5);
    let mut names = 0.0f32;
    for (k, name) in lanes.iter().enumerate() {
        let drawn = painter.text(
            pos2(rect.left() + 6.0, lane(k)),
            Align2::LEFT_CENTER,
            name,
            small.clone(),
            MUTED,
        );
        names = names.max(drawn.width());
    }
    let track = Rect::from_min_max(
        pos2(rect.left() + names + 16.0, rect.top()),
        pos2(rect.right() - 6.0, rect.bottom()),
    );
    let span = r.seconds.clamp(1e-6, STRIP_SECONDS);
    // It follows the fight, the moment watched a third of the way along;
    // not while dragged, or it would run away under the pointer.
    if !response.dragged() && !response.is_pointer_button_down_on() {
        s.strip_from = (s.at - span / 3.0).clamp(0.0, (r.seconds - span).max(0.0));
    }
    let from = s.strip_from;
    let per = track.width() / span as f32;
    let x_of = |t: f64| track.left() + (t - from) as f32 * per;
    let seen = |t: f64| t >= from - 1e-9 && t <= from + span + 1e-9;
    let track_painter = painter.with_clip_rect(track.expand2(vec2(5.0, 0.0)));

    for u in &r.uses {
        if u.at + u.takes < from || u.at > from + span {
            continue;
        }
        let end = (u.at + u.takes).min(r.seconds);
        let slot = Rect::from_min_max(
            pos2(x_of(u.at), lane(0) - 10.0),
            pos2((x_of(end) - 1.0).max(x_of(u.at) + 2.0), lane(0) + 10.0),
        );
        let on = s.at >= u.at && s.at < u.at + u.takes;
        let fill = if on {
            AREA_EDGE.gamma_multiply(0.45)
        } else {
            AREA_EDGE.gamma_multiply(0.12)
        };
        track_painter.rect(
            slot,
            2.0,
            fill,
            Stroke::new(1.0, AREA_EDGE.gamma_multiply(0.35)),
            egui::StrokeKind::Inside,
        );
        // Its picture only where it fits its own time.
        let side = slot.width().min(18.0);
        if side >= 9.0 {
            let icon = Rect::from_center_size(
                pos2(slot.left() + side / 2.0 + 1.0, lane(0)),
                vec2(side - 1.0, side - 1.0),
            );
            paint_icon(ui, &track_painter, &u.skill, icon, 1.0);
        }
    }
    // One picture for a skill that goes off again before the last one's is
    // past (a storm's hits, several traps at once).
    let mut last: Vec<(&str, f32)> = Vec::new();
    for x in r.strikes.iter().filter(|x| x.by_itself && seen(x.at)) {
        let at = x_of(x.at);
        if last.iter().any(|(k, p)| at - p < 17.0 && *k == x.skill) {
            continue;
        }
        // Two skills at one moment: side by side.
        let mut at_free = at;
        while last.iter().any(|(_, p)| (at_free - p).abs() < 16.5) {
            at_free += 17.0;
        }
        last.push((&x.skill, at_free));
        let icon = Rect::from_center_size(pos2(at_free, lane(1)), vec2(16.0, 16.0));
        paint_icon(ui, &track_painter, &x.skill, icon, 1.0);
    }
    for d in r.enemies.iter().filter_map(|e| e.died).filter(|d| seen(*d)) {
        cross(&track_painter, pos2(x_of(d), lane(2)), 7.0, 1.0);
    }
    for p in r.packs.iter().skip(1).filter(|p| seen(**p)) {
        let x = x_of(*p);
        track_painter.extend(egui::Shape::dashed_line(
            &[pos2(x, rect.top() + 3.0), pos2(x, rect.bottom() - 3.0)],
            Stroke::new(1.0, MUTED),
            4.0,
            4.0,
        ));
    }
    let x = x_of(s.at);
    track_painter.vline(x, rect.y_range(), Stroke::new(1.5, MAIN_RING));
    track_painter.circle_filled(pos2(x, rect.top() + 4.0), 4.0, MAIN_RING);

    if (response.dragged() || response.clicked())
        && let Some(at) = response.interact_pointer_pos()
    {
        s.at = (from + f64::from((at.x - track.left()) / per)).clamp(0.0, s.replay.seconds);
        // Looked for by hand: it stays there to be looked at.
        s.playing = false;
    } else if let Some(at) = response.hover_pos().filter(|p| track.contains(*p)) {
        let t = from + f64::from((at.x - track.left()) / per);
        let (used, own_row) = (s.replay.using(t), at.y < lane(0) + ROW / 2.0);
        let set_off = last.iter().find(|(_, p)| (p - at.x).abs() < 8.0);
        let skill = match (used, set_off) {
            (Some(u), _) if own_row => Some(u.skill.as_str()),
            (_, Some((skill, _))) if !own_row && at.y < lane(1) + ROW / 2.0 => Some(*skill),
            _ => None,
        };
        if let Some(skill) = skill.map(str::to_owned) {
            response.on_hover_ui_at_pointer(|ui| {
                gem_icons::skill_label(ui, &skill, skill.as_str());
            });
        }
    }
}

/// How the packs went, and how to read the picture.
fn notes(ui: &mut Ui, r: &Replay) {
    let alone = r.enemies.iter().filter(|e| e.pack == 0).count() == 1;
    let what = if alone { "Enemy" } else { "Pack" };
    if !r.cleared.is_empty() {
        // The first few say how the opening differs from what follows.
        const SAID: usize = 5;
        let mut parts: Vec<String> = r
            .cleared
            .iter()
            .take(SAID)
            .enumerate()
            .map(|(k, s)| match k {
                0 => format!("{what} 1 died in {s:.2} s"),
                _ => format!("{} {} in {s:.2} s", what.to_lowercase(), k + 1),
            })
            .collect();
        if r.cleared.len() > SAID {
            parts.push(format!("{} in {:.1} s", r.cleared.len(), r.seconds));
        }
        ui.label(RichText::new(parts.join(" · ")).color(RISING));
    }
    if r.cut_short {
        ui.label(format!(
            "Stopped after {:.0} s, the {} still standing.",
            r.seconds,
            what.to_lowercase()
        ));
    }
    let mut key = "1 m squares · the main target ringed · green once Poisoned".to_owned();
    if let Some(life) = r.life {
        key.push_str(&format!(
            " · a cross where one died · {} life each (the numbers above average more and less)",
            dps_number(life)
        ));
    }
    ui.label(RichText::new(key).small().color(MUTED));
}
