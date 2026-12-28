//! The boss timer: a small hourglass over the game (drag it anywhere) and a
//! key. A press when the boss can first be hurt, another at the kill, and the time is
//! kept. The "Boss times" tab of the Progress window (`shell.rs` draws the
//! window) lists them with the average, which a boss rotation can go by
//! (`rotation.rs`, "Use my boss timer").
//!
//! The game's log can't start or stop the clock; why is in
//! [`pricer_core::boss_times`]. Read once for this whole window, it says
//! where the fight is and when it's over without a kill ([`Teller`]).
//! With "Start and stop by itself" on (off by default), [`watch`] looks for
//! the boss's own health bar on the screen. A press always goes first.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, Rect, RichText, Ui, pos2, vec2};
use pricer_core::boss_times::{
    AVERAGE_OVER, Average, Averages, BossTimes, Dropped, ENOUGH, Kill, Kind, Showing, Timer, shown,
};
use pricer_core::boss_watch::{self, Bar, Name, Seen, Watch, Who};

use super::menu::{ButtonUse, Floating};
use super::panel::{BAD, MUTED, PRICE};

/// The hourglass over the game.
pub const BUTTON: Floating = Floating {
    title: "Orbglass boss timer",
    id: "boss-timer",
    tip: "Boss timer: click when the boss can first be hurt, and again at the kill.\nDrag to move it.",
    tip_news: "",
};

/// The hourglass's own square, in points: as tall as the menu button, so
/// the two sit together.
const SIDE: f32 = super::menu::BUTTON_SIZE[1];
/// The time's size beside it.
const TIME_SIZE: f32 = 18.0;
/// Room on each side of the time.
const TIME_PAD: f32 = 8.0;

/// How often a running time is drawn again: its tenths.
const TICK: Duration = Duration::from_millis(100);

/// What the sand takes to run through when there's no average yet.
const SAND_SECONDS: f64 = 10.0;

/// Kills listed until "Show older" is pressed.
const LISTED: usize = 50;

const GOLD: Color32 = Color32::from_rgb(214, 176, 98);
const SAND: Color32 = Color32::from_rgb(240, 212, 140);

/// What the log's reader and the window share.
#[derive(Default)]
struct Known {
    timer: Timer,
    times: BossTimes,
    /// Who is playing, as far as the log has named them.
    playing: Option<String>,
    /// The area's id, and its name once the log gave it.
    place: Option<(String, Option<String>)>,
    /// [`pricer_core::road::Road::moves`] at the last look.
    moves: u64,
    /// The game's window title while the screen may be looked at; none:
    /// "Start and stop by itself" is off, and no picture is taken.
    watching: Option<String>,
    watch: Watch,
    /// The clock that runs was started by [`watch`], not by a press.
    by_itself: bool,
    /// It isn't known yet whether the map was completed before this fight.
    unsure: bool,
    /// This map's boss is dead: whatever is fought in it now isn't its boss.
    done: bool,
    /// This map's boss, once the list of objectives has named it. Kept: the
    /// list stops naming it at its death.
    boss: Option<String>,
    /// The names met on bars in this area.
    met: Vec<Met>,
}

/// A name seen on a bar, and whose it is: read as text once, then known by
/// its look, as reading takes far longer than there is between two looks.
struct Met {
    name: Name,
    who: Who,
    /// When it was last read, and how often.
    read: Instant,
    reads: u32,
}

/// The least time between two readings of a name: a bar fading in looks like
/// another name at every look.
const READ_EVERY: Duration = Duration::from_secs(1);

/// How often a name is read that can't be made out, or that nothing names
/// the boss to compare with (the list is covered by a window, or turned off).
const READS: u32 = 5;

impl Known {
    /// Whether the clock that runs is one the player shouldn't see
    /// ([`Watch::quiet`]).
    fn quiet(&self, at: Instant) -> bool {
        self.by_itself && self.timer.running() && self.watch.quiet(at)
    }

    /// Whose bar has `name` on it, as far as it's known.
    fn who(&self, name: &Name) -> Who {
        let id = self.place.as_ref().map_or("", |(id, _)| id);
        if Kind::of(id) == Kind::Pinnacle {
            // Nobody else is in there.
            return Who::Boss;
        }
        let met = self.met.iter().find(|m| m.name.like(name));
        met.map_or(Who::Unknown, |m| m.who)
    }

    /// A kill `seconds` long, here and now.
    fn kill(&mut self, seconds: f64) {
        let (id, name) = self.place.clone().unwrap_or_default();
        let kill = Kill {
            at: now_unix(),
            seconds,
            kind: Kind::of(&id),
            area: name,
            character: self.playing.clone(),
        };
        tracing::info!(seconds, kind = ?kill.kind, by_itself = self.by_itself, "a boss kill timed");
        self.times.add(kill);
    }
}

/// The log reader's end.
#[derive(Clone)]
pub struct Teller {
    known: Arc<Mutex<Known>>,
    ctx: egui::Context,
    /// Where the times are kept; none on a run that must leave the user's
    /// files alone.
    cache_dir: Option<PathBuf>,
}

impl Teller {
    /// Where the player is now, and whether they `died` since the last
    /// look. A clock running through a death or a change of area was a
    /// fight without a kill, or one whose end went unpressed: either way
    /// its time says nothing.
    pub fn tell(
        &self,
        playing: Option<&str>,
        place: Option<(&str, Option<&str>)>,
        moves: u64,
        died: bool,
    ) {
        let mut k = self.known.lock().unwrap();
        k.playing = playing.map(str::to_owned);
        k.place = place.map(|(id, name)| (id.to_owned(), name.map(str::to_owned)));
        let moved = std::mem::replace(&mut k.moves, moves) != moves;
        let quiet = k.quiet(Instant::now());
        if moved || died {
            // The bar seen there is of no fight here.
            k.watch.reset();
        }
        if moved {
            // Perhaps back into the same map: the list is read again.
            k.done = false;
            k.boss = None;
            k.met.clear();
        }
        if quiet && (moved || died) {
            // The player never saw it run: nothing to say of its end.
            k.timer.forget();
            k.by_itself = false;
        }
        let why = match (died, moved) {
            (true, _) => Dropped::Died,
            (false, true) => Dropped::Left,
            (false, false) => return,
        };
        if k.timer.drop_it(why, Instant::now()) {
            k.by_itself = false;
            self.ctx.request_repaint();
        }
    }

    fn write(&self, times: &BossTimes) {
        let Some(cache_dir) = &self.cache_dir else {
            return;
        };
        if let Err(e) = crate::boss_times::save(cache_dir, times) {
            tracing::warn!(error = format!("{e:#}"), "the boss times couldn't be kept");
        }
    }

    /// The game's window title, when the screen is worth looking at: asked
    /// to, in a map or a pinnacle boss's arena (only they are ever
    /// "completed"), and no clock of the player's own running.
    fn may_look(&self) -> Option<String> {
        let k = self.known.lock().unwrap();
        let (id, _) = k.place.as_ref()?;
        let fights = id.starts_with("Map") || Kind::of(id) == Kind::Pinnacle;
        let by_hand = k.timer.running() && !k.by_itself;
        k.watching.clone().filter(|_| fights && !by_hand)
    }

    /// Finds out whose the bar with `name` is, when that isn't known yet.
    /// `read` reads the name as text and `list` the objectives; both are
    /// called only then, and with nothing locked, as they take a while.
    fn identify(
        &self,
        at: Instant,
        name: &Name,
        read: impl FnOnce() -> String,
        list: impl FnOnce() -> Vec<String>,
    ) {
        let (moves, mut boss) = {
            let k = self.known.lock().unwrap();
            let known = k.met.iter().find(|m| m.name.like(name));
            let settled = known.is_some_and(|m| m.who != Who::Unknown || m.reads >= READS);
            let last = k.met.iter().map(|m| m.read).max();
            let soon = last.is_some_and(|last| at.saturating_duration_since(last) < READ_EVERY);
            // After the map's boss nobody's name matters: nothing counts.
            if k.done || settled || soon || k.who(name) == Who::Boss {
                return;
            }
            (k.moves, k.boss.clone())
        };
        let read = read();
        let mut done = false;
        if boss.is_none() {
            let lines = list();
            done = boss_watch::boss_dead(&lines);
            boss = boss_watch::boss_named(&lines);
        }
        let who = boss_watch::whose(&read, boss.as_deref());
        tracing::info!(name = read, boss, ?who, "a boss's bar");
        let mut k = self.known.lock().unwrap();
        if k.moves != moves {
            // Another area by now.
            return;
        }
        k.done |= done;
        k.boss = boss;
        if let Some(m) = k.met.iter_mut().find(|m| m.name.like(name)) {
            (m.who, m.read, m.reads) = (who, at, m.reads + 1);
        } else {
            k.met.push(Met {
                name: name.clone(),
                who,
                read: at,
                reads: 1,
            });
        }
    }

    /// The boss's bar as looked at `at` ([`boss_watch::bar_in`]); whether the
    /// notice is to be looked for now.
    fn bar(&self, at: Instant, bar: Option<&Bar>) -> bool {
        self.look(at, |k| {
            let bar = bar.map(|b| (b, k.who(&b.name)));
            k.watch.see(at, bar)
        })
    }

    /// What a look at `at` changes; `see` gives it to the [`Watch`].
    fn look(&self, at: Instant, see: impl FnOnce(&mut Known) -> Option<Seen>) -> bool {
        let mut k = self.known.lock().unwrap();
        // Pressed, or turned off, since the picture was taken.
        if k.watching.is_none() || (k.timer.running() && !k.by_itself) {
            return false;
        }
        match see(&mut k) {
            // The list of objectives says so too, but it can be covered.
            Some(Seen::Start(_)) if k.done => k.watch.skip(at),
            Some(Seen::Start(start)) => {
                k.timer.forget();
                k.timer.press(start);
                k.by_itself = true;
                k.unsure = true;
                self.ctx.request_repaint();
            }
            Some(Seen::Over) if k.by_itself => {
                k.timer.forget();
                k.by_itself = false;
                self.ctx.request_repaint();
            }
            Some(Seen::Over) | None => {}
        }
        k.by_itself && k.watch.wants_notice(at)
    }

    /// Whether to read the list of objectives for a fight that just began.
    /// It says "Map Completed" for good, so what it says at the end means
    /// something only if it didn't say so at the start.
    fn unsure(&self) -> bool {
        let k = self.known.lock().unwrap();
        k.by_itself && k.unsure
    }

    /// Whether the list said that the map's boss is dead at `at`, when the fight had
    /// only begun. If so it isn't the map's boss, and its clock goes.
    fn began(&self, at: Instant, completed: bool) {
        let mut k = self.known.lock().unwrap();
        k.unsure = false;
        k.done |= completed;
        if completed && k.by_itself {
            k.watch.skip(at);
            k.timer.forget();
            k.by_itself = false;
            self.ctx.request_repaint();
        }
    }

    /// Whether the list of objectives is to be read now for the fight that
    /// just ended.
    fn wants_list(&self, at: Instant) -> bool {
        let k = self.known.lock().unwrap();
        k.by_itself && k.watch.wants_list(at)
    }

    /// The notice or the list ([`boss_watch::boss_dead`]) said so at `at`: the
    /// fight that just ended was the map's boss, and counts.
    fn completed(&self, at: Instant) {
        let mut k = self.known.lock().unwrap();
        let died = k.watch.completed(at);
        // The player may have pressed while the words were being read.
        if !k.by_itself {
            return;
        }
        let Some(seconds) = died.and_then(|died| k.timer.finish(died)) else {
            return;
        };
        k.kill(seconds);
        k.by_itself = false;
        k.done = true;
        self.write(&k.times);
        self.ctx.request_repaint();
    }
}

/// How often the bar is looked at. Each end of a fight is then known to an
/// eighth of a second, and a look is a copy of a strip 60 pixels high.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// How often it's asked whether to look at all, while not.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// A press this soon after the clock started by itself means its start, not
/// the kill.
const JUST_STARTED: Duration = Duration::from_secs(2);

/// How often the list of objectives is read once a fight's bar has gone. It
/// stays as it is, so there's no hurry, and reading text takes a while.
const LIST_EVERY: Duration = Duration::from_secs(1);

/// Starts the thread that looks at the screen for the boss's bar and for
/// "Map Completed", for as long as the program runs. It takes ordinary
/// pictures of three small parts of the screen ([`crate::recap::screen`]), only with the
/// game in front, and keeps none of them; nothing is read from the game or
/// sent to it.
pub fn watch(tell: Teller) {
    let looks = move || {
        // A slow picture would show in the game; said once, to be found.
        let mut slow = false;
        let mut list_read: Option<Instant> = None;
        loop {
            let Some(title) = tell.may_look() else {
                std::thread::sleep(ASK_EVERY);
                continue;
            };
            std::thread::sleep(LOOK_EVERY);
            let game = super::win::foreground().filter(|(_, t)| *t == title);
            let Some(inside) = game.and_then(|(window, _)| super::win::inside_of(window)) else {
                continue;
            };
            let (width, height) = (inside.right - inside.left, inside.bottom - inside.top);
            let picture = |s: boss_watch::Spot| {
                crate::recap::screen(inside.left + s.x, inside.top + s.y, s.width, s.height)
            };
            let at = Instant::now();
            let Some(bar) = picture(boss_watch::bars_spot(width, height)) else {
                continue;
            };
            let took = at.elapsed();
            if took > LOOK_EVERY / 4 && !slow {
                slow = true;
                tracing::warn!(?took, "a look at the boss's bar is slow");
            }
            let bar = boss_watch::bar_in(bar.width as usize, &bar.rgba);
            tracing::trace!(?bar, ?took, "the boss's bar");
            if let Some(bar) = &bar {
                // Mostly while it's still talking, before the first hit.
                tell.identify(
                    at,
                    &bar.name,
                    || crate::recap::bar_name(&bar.name),
                    || {
                        picture(boss_watch::list_spot(width, height))
                            .map(|p| crate::recap::objectives(&p))
                            .unwrap_or_default()
                    },
                );
            }
            let notice_too = tell.bar(at, bar.as_ref());
            let listed = || {
                picture(boss_watch::list_spot(width, height))
                    .is_some_and(|p| crate::recap::list_boss_dead(&p))
            };
            if tell.unsure() {
                // Right after the look that saw the first hit, before the
                // boss can be dead.
                tell.began(at, listed());
                continue;
            }
            let at = Instant::now();
            let list_due = list_read.is_none_or(|then| at - then >= LIST_EVERY);
            let completed = if tell.wants_list(at) && list_due {
                list_read = Some(at);
                listed()
            } else {
                false
            };
            // The notice as well: the list can be covered, or turned off.
            let completed = completed
                || notice_too
                    && picture(boss_watch::notice_spot(width, height))
                        .is_some_and(|p| crate::recap::map_completed(&p));
            if completed {
                tell.completed(at);
            }
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("boss-watch".into())
        .spawn(looks)
    {
        tracing::error!(error = %e, "the boss timer can't start by itself");
    }
}

pub struct BossTimer {
    tell: Teller,
    older: bool,
    /// Its key, as the config has it (empty: none).
    pub key: String,
    /// Why the key isn't in place.
    pub key_problem: Option<String>,
}

impl BossTimer {
    /// Every kill timed, for the season story.
    pub fn with_times<R>(&self, look: impl FnOnce(&BossTimes) -> R) -> R {
        look(&self.tell.known.lock().unwrap().times)
    }

    /// `save`: whether to keep the times (not on a run on the user's own
    /// cache that must not write it).
    pub fn new(ctx: &egui::Context, cache_dir: &Path, save: bool) -> BossTimer {
        BossTimer {
            tell: Teller {
                known: Arc::new(Mutex::new(Known {
                    times: crate::boss_times::load(cache_dir),
                    ..Known::default()
                })),
                ctx: ctx.clone(),
                cache_dir: save.then(|| cache_dir.to_owned()),
            },
            older: false,
            key: String::new(),
            key_problem: None,
        }
    }

    pub fn teller(&self) -> Teller {
        self.tell.clone()
    }

    /// The key or the hourglass, pressed at `at`: starts the clock, or
    /// stops it and keeps the kill.
    pub fn press(&mut self, at: Instant) {
        let mut k = self.tell.known.lock().unwrap();
        if k.quiet(at) {
            // No clock is shown, so this press starts one.
            k.timer.forget();
            k.by_itself = false;
        }
        // The player pressed for the start, as always, and the screen was
        // quicker: that press must not end the fight it meant to begin.
        if k.by_itself
            && matches!(k.timer.showing(at), Showing::Running(s) if s < JUST_STARTED.as_secs_f64())
        {
            return;
        }
        let ended = k.timer.press(at);
        // The player's from here on, whoever started it: this boss isn't
        // to be timed a second time by itself.
        k.by_itself = false;
        k.watch.skip(at);
        let Some(seconds) = ended else {
            return;
        };
        k.kill(seconds);
        self.tell.write(&k.times);
    }

    /// Whether to start and stop by itself, by the screen: the game's
    /// window title if so.
    pub fn watch_for(&mut self, game: Option<&str>) {
        let mut k = self.tell.known.lock().unwrap();
        if k.watching.as_deref() == game {
            return;
        }
        k.watching = game.map(str::to_owned);
        k.watch.reset();
        if game.is_none() && k.by_itself {
            k.timer.forget();
            k.by_itself = false;
        }
    }

    /// A right click: this fight doesn't count.
    pub fn cancel(&mut self) {
        let mut k = self.tell.known.lock().unwrap();
        let now = Instant::now();
        if !k.quiet(now) && k.timer.drop_it(Dropped::Cancelled, now) {
            k.by_itself = false;
            k.watch.skip(now);
        }
    }

    /// The averages of the character playing.
    pub fn averages(&self) -> Averages {
        let k = self.tell.known.lock().unwrap();
        k.times.averages(k.playing.as_deref())
    }

    fn showing(&self) -> Showing {
        let mut k = self.tell.known.lock().unwrap();
        let now = Instant::now();
        if k.quiet(now) {
            return Showing::Idle;
        }
        k.timer.showing(now)
    }

    /// The clock runs, or has just stopped.
    pub fn showing_something(&self) -> bool {
        self.showing() != Showing::Idle
    }

    /// Called every frame: a clock that runs is drawn again for its tenths,
    /// and one just stopped goes from the screen in its time.
    pub fn tick(&self, ctx: &egui::Context) {
        match self.showing() {
            Showing::Idle => {}
            Showing::Running(_) => ctx.request_repaint_after(TICK),
            Showing::Done(_) | Showing::Dropped(_) => ctx.request_repaint_after(TICK * 5),
        }
    }

    pub fn state(&self) -> serde_json::Value {
        let showing = self.showing();
        let k = self.tell.known.lock().unwrap();
        serde_json::json!({
            "showing": showing,
            "place": k.place,
            "playing": k.playing,
            "kills": k.times.kills,
            "averages": k.times.averages(k.playing.as_deref()),
            "by_itself": k.watching.is_some(),
            "key_problem": crate::boss_times::key_trouble(&self.key, self.key_problem.as_deref()),
        })
    }

    /// What the hourglass's tip says now.
    pub fn tip(&self) -> &'static str {
        match self.showing() {
            Showing::Running(_) => "Click at the kill.\nRight-click if this fight shouldn't count.",
            _ => BUTTON.tip,
        }
    }

    /// The hourglass in its own window over the game, at `at` (unscaled
    /// points).
    pub fn floating(&self, ctx: &egui::Context, at: (i32, i32)) -> ButtonUse {
        let showing = self.showing();
        let sand = sand(&showing, &self.averages());
        let size = [SIDE + time_width(ctx, &showing), SIDE];
        super::menu::floating(ctx, &BUTTON, at, size, |ui, rect, response| {
            paint(ui, rect, response.hovered(), &showing, sand);
        })
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// How far the sand has run, 0 to 1: through when the fight has lasted the
/// player's average.
fn sand(showing: &Showing, averages: &Averages) -> f32 {
    match showing {
        Showing::Running(s) => {
            let whole = averages.map.map_or(SAND_SECONDS, |a| a.seconds.max(1.0));
            (s / whole).clamp(0.0, 1.0) as f32
        }
        Showing::Done(_) => 1.0,
        Showing::Idle | Showing::Dropped(_) => 0.0,
    }
}

/// The words beside the hourglass, and their colour.
fn words(showing: &Showing) -> Option<(String, Color32)> {
    match showing {
        Showing::Idle => None,
        Showing::Running(s) => Some((shown(*s), Color32::WHITE)),
        Showing::Done(s) => Some((shown(*s), PRICE)),
        Showing::Dropped(why) => Some((why.words().to_owned(), MUTED)),
    }
}

fn time_font(ctx: &egui::Context) -> egui::FontId {
    if super::look::current(ctx).is_some() {
        egui::FontId::new(TIME_SIZE, super::look::small_caps())
    } else {
        egui::FontId::proportional(TIME_SIZE)
    }
}

/// How wide the time beside the hourglass is, its padding included. A
/// running time is measured as its widest, not as it is: the window would
/// change its size with every digit.
fn time_width(ctx: &egui::Context, showing: &Showing) -> f32 {
    let Some((mut text, _)) = words(showing) else {
        return 0.0;
    };
    if let Showing::Running(s) | Showing::Done(s) = showing {
        text = if *s < 59.95 { "00.0 s" } else { "00:00.0" }.to_owned();
    }
    let font = time_font(ctx);
    let width = ctx.fonts_mut(|f| f.layout_no_wrap(text, font, Color32::PLACEHOLDER).size().x);
    (width + 2.0 * TIME_PAD).ceil()
}

/// The button: the hourglass in the game's gold-cornered slot (a plain
/// gold-edged one without the game's art), and the time on a dark plate.
fn paint(ui: &Ui, rect: Rect, lit: bool, showing: &Showing, sand: f32) {
    let painter = ui.painter();
    let square = Rect::from_min_size(rect.min, vec2(SIDE, SIDE));
    if let Some((text, colour)) = words(showing) {
        let plate = Rect::from_min_max(pos2(square.right() - 2.0, rect.top() + 3.0), {
            pos2(rect.right(), rect.bottom() - 3.0)
        });
        painter.rect(
            plate,
            2.0,
            Color32::from_rgb(16, 15, 18),
            egui::Stroke::new(1.0, Color32::from_rgb(120, 96, 50)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            plate.center(),
            egui::Align2::CENTER_CENTER,
            text,
            time_font(ui.ctx()),
            colour,
        );
    }
    if !super::look::paint_slot(ui, square) {
        painter.rect(
            square.shrink(1.0),
            4.0,
            Color32::from_rgb(22, 22, 27),
            egui::Stroke::new(1.5, Color32::from_rgb(120, 96, 50)),
            egui::StrokeKind::Inside,
        );
    }
    if lit {
        painter.rect_filled(square.shrink(3.0), 0.0, Color32::from_white_alpha(18));
    }
    hourglass(painter, square.shrink(SIDE * 0.2), sand);
}

/// The hourglass in `rect`, its sand `ran` of the way through (0 to 1).
///
/// Drawn rather than taken from the game: the game's own hourglass (its
/// revive timer's) is dark grey and nearly gone at this size (looked at on
/// 2026-12-26).
fn hourglass(painter: &egui::Painter, rect: Rect, ran: f32) {
    let (cx, cy) = (rect.center().x, rect.center().y);
    // The glass: two cones meeting at a neck, between two caps.
    let half = rect.width() * 0.36;
    let neck = rect.width() * 0.05;
    let (top, bottom) = (rect.top() + 2.0, rect.bottom() - 2.0);
    let tall = cy - top;
    // How far out the glass is at `up` of the way from the neck to a cap.
    let out = |up: f32| neck + (half - neck) * up;
    let quad = |a: (f32, f32), b: (f32, f32), colour| {
        egui::Shape::convex_polygon(
            vec![
                pos2(cx - a.1, a.0),
                pos2(cx + a.1, a.0),
                pos2(cx + b.1, b.0),
                pos2(cx - b.1, b.0),
            ],
            colour,
            egui::Stroke::NONE,
        )
    };
    let glass = Color32::from_rgba_unmultiplied(150, 170, 190, 40);
    painter.add(quad((top, half), (cy, neck), glass));
    painter.add(quad((cy, neck), (bottom, half), glass));
    // The sand left above sinks towards the neck; what fell piles up below.
    let left = (1.0 - ran).clamp(0.0, 1.0) * 0.8;
    if left > 0.02 {
        painter.add(quad((cy - tall * left, out(left)), (cy, neck), SAND));
    }
    let pile = ran.clamp(0.0, 1.0) * 0.7;
    if pile > 0.02 {
        let up = 1.0 - pile;
        painter.add(quad((cy + tall * up, out(up) * 0.7), (bottom, half), SAND));
    }
    if ran > 0.0 && ran < 1.0 {
        painter.vline(cx, cy..=bottom, egui::Stroke::new(1.0, SAND));
    }
    let edge = egui::Stroke::new(1.4, GOLD);
    for side in [-1.0, 1.0] {
        painter.add(egui::Shape::line(
            vec![
                pos2(cx + side * half, top),
                pos2(cx + side * neck, cy),
                pos2(cx + side * half, bottom),
            ],
            edge,
        ));
    }
    for y in [top, bottom] {
        let cap = Rect::from_center_size(pos2(cx, y), vec2(rect.width() * 0.92, 3.0));
        painter.rect_filled(cap, 1.0, GOLD);
    }
}

/// The tab's contents, the list at most `height` tall.
pub fn contents(ui: &mut Ui, b: &mut BossTimer, height: f32) {
    clock(ui, b);
    super::look::separator(ui);
    let known = Arc::clone(&b.tell.known);
    let mut k = known.lock().unwrap();
    let playing = k.playing.clone();
    if k.times.of(playing.as_deref()).next().is_none() {
        ui.add(egui::Label::new("No kills timed yet.").wrap());
        return;
    }
    let averages = k.times.averages(playing.as_deref());
    average_line(ui, "Map bosses", averages.map);
    average_line(ui, "Pinnacle bosses", averages.pinnacle);
    ui.add(
        egui::Label::new(
            RichText::new(
                "To set your bosses' life by your own average, tick \"Use my boss timer\" under \
                 The fight in the Skill rotation tab.",
            )
            .small()
            .color(MUTED),
        )
        .wrap(),
    );
    super::look::separator(ui);
    let changed = egui::ScrollArea::vertical()
        .id_salt("boss times")
        .max_height(height)
        .show(ui, |ui| {
            list(ui, &k.times, playing.as_deref(), &mut b.older)
        })
        .inner;
    match changed {
        None => return,
        Some(Change::Remove(at)) => {
            k.times.kills.remove(at);
        }
        Some(Change::Kind(at)) => {
            let kill = &mut k.times.kills[at];
            kill.kind = kill.kind.other();
        }
    }
    b.tell.write(&k.times);
}

/// The hourglass itself in the tab, and what it takes to use it: it works
/// here too, with the one over the game turned off.
fn clock(ui: &mut Ui, b: &mut BossTimer) {
    ui.horizontal(|ui| {
        let showing = b.showing();
        let averages = b.averages();
        let size = vec2(SIDE + time_width(ui.ctx(), &showing), SIDE);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let running = matches!(showing, Showing::Running(_));
        // Named as what a click does, for screen readers and the harness.
        let name = if running { "Stop: boss dead" } else { "Start boss timer" };
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        paint(
            ui,
            rect,
            response.hovered(),
            &showing,
            sand(&showing, &averages),
        );
        if response.clicked() {
            b.press(Instant::now());
        }
        if response.secondary_clicked() {
            b.cancel();
        }
        let how = match (running, b.key.is_empty()) {
            (true, _) => "Click at the kill. Right-click: don't count this fight.".to_owned(),
            (false, false) => format!(
                "Press {} or click the hourglass when the boss can first be hurt, and again at the kill.",
                b.key
            ),
            (false, true) => "Click the hourglass when the boss can first be hurt, and again at the kill. Settings can give it a key.".to_owned(),
        };
        ui.add(egui::Label::new(RichText::new(how).color(MUTED)).wrap());
    });
    if let Some(problem) = crate::boss_times::key_trouble(&b.key, b.key_problem.as_deref()) {
        let text = format!("{problem}. Pick another in Settings.");
        ui.add(egui::Label::new(RichText::new(text).color(BAD)).wrap());
    }
}

/// `Map bosses: 9.4 s on average`, and what it's over.
fn average_line(ui: &mut Ui, what: &str, average: Option<Average>) {
    let Some(a) = average else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{what}:"));
        ui.label(
            RichText::new(format!("{} on average", shown(a.seconds)))
                .strong()
                .size(16.0)
                .color(PRICE),
        );
        let over = match a.kills {
            1 => "1 kill".to_owned(),
            n if n == AVERAGE_OVER => format!("your last {n} kills"),
            n => format!("{n} kills"),
        };
        let mut text = over;
        if a.kills > 1 {
            text.push_str(&format!(", {} to {}", shown(a.fastest), shown(a.slowest)));
        }
        ui.label(RichText::new(format!("({text})")).color(MUTED))
            .on_hover_text(format!(
                "The average of your last {AVERAGE_OVER} kills at most, so it keeps up as your \
                 build improves. A skill rotation can use it once you have {ENOUGH} kills."
            ));
    });
}

/// What was clicked in the list: the kill's place in [`BossTimes::kills`].
enum Change {
    Remove(usize),
    Kind(usize),
}

fn list(
    ui: &mut Ui,
    times: &BossTimes,
    character: Option<&str>,
    older: &mut bool,
) -> Option<Change> {
    let mut change = None;
    let now = now_unix();
    let all = times.of(character).count();
    let listed = if *older { all } else { LISTED };
    egui::Grid::new("boss kills")
        .num_columns(5)
        .striped(true)
        .show(ui, |ui| {
            for (at, kill) in times.of(character).take(listed) {
                ui.label(RichText::new(shown(kill.seconds)).strong().color(PRICE));
                ui.label(kill.area.as_deref().unwrap_or("Unknown area"));
                let (kind, tip) = match kill.kind {
                    Kind::Map => ("Map boss", "Click to count it with your pinnacle bosses"),
                    Kind::Pinnacle => ("Pinnacle", "Click to count it with your map bosses"),
                };
                if ui.small_button(kind).on_hover_text(tip).clicked() {
                    change = Some(Change::Kind(at));
                }
                let ago = pricer_core::history::ago(now.saturating_sub(kill.at));
                ui.label(RichText::new(ago).small().color(MUTED));
                if ui
                    .small_button("Remove")
                    .on_hover_text("Delete this time, if you pressed too early or too late")
                    .clicked()
                {
                    change = Some(Change::Remove(at));
                }
                ui.end_row();
            }
        });
    if all > listed && ui.button("Show older").clicked() {
        *older = true;
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer(dir: &Path) -> BossTimer {
        BossTimer::new(&egui::Context::default(), dir, true)
    }

    #[test]
    fn a_kill_has_its_place_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = timer(dir.path());
        let t0 = Instant::now();
        b.teller().tell(
            Some("Hero"),
            Some(("MapUberBoss_Monolith", Some("The Burning Monolith"))),
            1,
            false,
        );
        b.press(t0);
        b.press(t0 + Duration::from_secs(42));
        let kept = crate::boss_times::load(dir.path());
        let kill = &kept.kills[0];
        assert_eq!((kill.seconds, kill.kind), (42.0, Kind::Pinnacle));
        assert_eq!(kill.area.as_deref(), Some("The Burning Monolith"));
        assert_eq!(kill.character.as_deref(), Some("Hero"));
        assert_eq!(b.averages().pinnacle.unwrap().kills, 1);
        // Somebody else playing: not their average.
        b.teller().tell(Some("Alt"), None, 1, false);
        assert_eq!(b.averages(), Averages::default());
    }

    #[test]
    fn a_death_or_another_area_ends_the_fight_uncounted() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = timer(dir.path());
        let place = Some(("MapOasis", None));
        let tell = b.teller();
        tell.tell(Some("Hero"), place, 1, false);
        let long_ago = Instant::now() - Duration::from_secs(20);
        b.press(long_ago);
        tell.tell(Some("Hero"), place, 1, false);
        assert!(matches!(b.showing(), Showing::Running(_)));
        // The same map gone back into: a move, though the place is the same.
        tell.tell(Some("Hero"), place, 2, false);
        assert_eq!(b.showing(), Showing::Dropped(Dropped::Left));
        b.press(long_ago);
        tell.tell(Some("Hero"), place, 2, true);
        assert_eq!(b.showing(), Showing::Dropped(Dropped::Died));
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());
    }

    fn at(from: Instant, seconds: f64) -> Instant {
        from + Duration::from_secs_f64(seconds)
    }

    /// A timer in a map, watching, and a bar seen full at the time given.
    fn watching(dir: &Path) -> (BossTimer, Instant) {
        let mut b = timer(dir);
        b.watch_for(Some("Path of Exile 2"));
        b.teller()
            .tell(Some("Hero"), Some(("MapOasis", Some("Oasis"))), 1, false);
        // In the past, so nothing here is timed in the future.
        let t0 = Instant::now() - Duration::from_secs(60);
        assert!(!b.teller().saw(t0, Some(1.0)));
        (b, t0)
    }

    impl Teller {
        /// A look that saw a bar with this much life, and no name.
        fn saw(&self, at: Instant, life: Option<f64>) -> bool {
            self.look(at, |k| k.watch.look(at, life))
        }

        /// A look at a bar whose name, set in letters `letter` pixels wide,
        /// reads `name`, with `list` at the right of the screen.
        fn met(&self, at: Instant, letter: usize, name: &str, list: &[&str], life: f64) {
            let width = 975;
            let pixel = |x: usize| match x as f64 / width as f64 {
                at if (0.38..0.62).contains(&at) && x % letter < letter / 3 => [214, 150, 80, 255],
                at if at < life => [150, 20, 20, 255],
                _ => [8, 8, 8, 255],
            };
            let strip: Vec<u8> = (0..60).flat_map(|_| (0..width).flat_map(pixel)).collect();
            let bar = boss_watch::bar_in(width, &strip).expect("a bar");
            let list = || list.iter().map(|l| (*l).to_owned()).collect();
            self.identify(at, &bar.name, || name.to_owned(), list);
            self.bar(at, Some(&bar));
        }
    }

    /// Ches, 2026-12-28: rogue exiles and league bosses started the clock,
    /// and nothing stopped it.
    #[test]
    fn only_the_maps_own_boss_starts_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let (mut b, t0) = watching(dir.path());
        let tell = b.teller();
        let list = ["Map Objectives", "Defeat Hask, the Fallen Son"];
        let exile = |t, life| tell.met(at(t0, t), 31, "DRUSIAN THE ARTILLERIST", &list, life);
        let boss = |t, life| tell.met(at(t0, t), 23, "HASK, THE FALLEN SON", &list, life);
        exile(5.0, 1.0);
        exile(5.5, 0.8);
        assert_eq!(b.showing(), Showing::Idle);
        assert!(!b.showing_something());
        // It dies, and the boss is met half a second later.
        exile(9.0, 0.1);
        tell.bar(at(t0, 9.25), None);
        boss(9.5, 1.0);
        boss(10.0, 0.9);
        assert!(matches!(b.showing(), Showing::Running(_)));
        boss(18.0, 0.1);
        assert!(tell.bar(at(t0, 18.5), None));
        tell.completed(at(t0, 19.0));
        let kills = crate::boss_times::load(dir.path()).kills;
        assert_eq!((kills.len(), kills[0].seconds), (1, 8.5));

        // In the next map: a press during an exile's fight starts a clock,
        // as none is seen to run.
        tell.tell(Some("Hero"), Some(("MapChannel", None)), 2, false);
        exile(30.0, 1.0);
        exile(30.5, 0.8);
        b.press(at(t0, 31.0));
        assert!(matches!(b.showing(), Showing::Running(_)));
        assert_eq!(crate::boss_times::load(dir.path()).kills.len(), 1);
    }

    /// The boss died first, and the map wants its rares killed: one with a
    /// bar of its own isn't the boss.
    #[test]
    fn nobody_is_timed_once_only_rares_are_left() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        let list = ["Map Objectives", "Kill all Rare Monsters", "Map Content"];
        let seen = |t, life| tell.met(at(t0, t), 31, "DRUSIAN THE ARTILLERIST", &list, life);
        seen(5.0, 1.0);
        seen(5.5, 0.8);
        assert_eq!(b.showing(), Showing::Idle);
        tell.bar(at(t0, 9.0), None);
        tell.completed(at(t0, 9.5));
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());
    }

    /// With the list covered it can't be known, so the clock runs; it goes
    /// soon after an enemy whose death completes nothing, and leaving the
    /// map says nothing of it.
    #[test]
    fn a_clock_for_who_knows_whom_does_not_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        let seen = |t, life| tell.met(at(t0, t), 31, "DRUSIAN THE ARTILLERIST", &[], life);
        seen(5.0, 1.0);
        seen(5.5, 0.8);
        assert!(matches!(b.showing(), Showing::Running(_)));
        tell.bar(at(t0, 9.0), None);
        // Now is most of a minute later.
        assert_eq!(b.showing(), Showing::Idle);
        tell.tell(Some("Hero"), Some(("MapChannel", None)), 2, false);
        assert_eq!(b.showing(), Showing::Idle);
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());
    }

    /// Reading takes long: a name is read once, and one that can't be told a
    /// few times.
    #[test]
    fn a_name_is_not_read_at_every_look() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        let reads = |k: &BossTimer| k.tell.known.lock().unwrap().met[0].reads;
        for look in 0..80 {
            let t = at(t0, 5.0 + f64::from(look) * 0.25);
            tell.met(t, 31, "DRUSIAN THE ARTILLERIST", &[], 1.0);
        }
        assert_eq!(reads(&b), READS);
        tell.tell(Some("Hero"), Some(("MapChannel", None)), 2, false);
        for look in 0..80 {
            let t = at(t0, 30.0 + f64::from(look) * 0.25);
            let list = ["Map Objectives", "Defeat Hask, the Fallen Son"];
            tell.met(t, 31, "DRUSIAN THE ARTILLERIST", &list, 1.0);
        }
        assert_eq!(reads(&b), 1);
    }

    #[test]
    fn a_fight_seen_on_the_screen_counts_once_the_map_is_completed() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        assert!(!tell.saw(at(t0, 0.5), Some(0.9)));
        assert!(matches!(b.showing(), Showing::Running(_)));
        assert!(!tell.saw(at(t0, 8.0), Some(0.1)));
        assert!(tell.saw(at(t0, 8.5), None), "now look for the notice");
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());
        tell.completed(at(t0, 9.0));
        let kept = crate::boss_times::load(dir.path());
        // From 0.25 s (between two looks) to 8.25 s.
        assert_eq!((kept.kills.len(), kept.kills[0].seconds), (1, 8.0));
        assert_eq!(kept.kills[0].area.as_deref(), Some("Oasis"));
    }

    #[test]
    fn another_unique_is_dropped_without_a_word() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        tell.saw(at(t0, 0.5), Some(0.9));
        tell.saw(at(t0, 1.0), None);
        tell.saw(at(t0, 40.0), None);
        assert_eq!(b.showing(), Showing::Idle);
        tell.completed(at(t0, 40.5));
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());
    }

    /// The list says "Map Completed" for good once it does: a unique met
    /// after that isn't the map's boss.
    #[test]
    fn a_unique_fought_in_a_completed_map_is_not_its_boss() {
        let dir = tempfile::tempdir().unwrap();
        let (b, t0) = watching(dir.path());
        let tell = b.teller();
        assert!(!tell.unsure());
        tell.saw(at(t0, 0.5), Some(0.9));
        assert!(tell.unsure(), "the list is read once at the start");
        tell.began(at(t0, 0.5), true);
        assert_eq!(b.showing(), Showing::Idle);
        tell.saw(at(t0, 5.0), Some(0.1));
        assert!(!tell.saw(at(t0, 5.5), None));
        assert!(!tell.wants_list(at(t0, 6.0)));
        tell.completed(at(t0, 6.0));
        assert!(crate::boss_times::load(dir.path()).kills.is_empty());

        // The next map's boss, then a unique of that map with the list
        // covered: known from the kill.
        tell.tell(Some("Hero"), Some(("MapChannel", None)), 2, false);
        tell.saw(at(t0, 10.0), Some(1.0));
        tell.saw(at(t0, 10.5), Some(0.9));
        tell.began(at(t0, 10.5), false);
        assert!(!tell.unsure() && matches!(b.showing(), Showing::Running(_)));
        tell.saw(at(t0, 14.0), Some(0.1));
        tell.saw(at(t0, 14.5), None);
        // The list was covered while the notice showed.
        tell.saw(at(t0, 25.0), None);
        assert!(tell.wants_list(at(t0, 25.0)));
        tell.completed(at(t0, 25.0));
        let seconds = |dir: &Path| -> Vec<f64> {
            let kills = crate::boss_times::load(dir).kills;
            kills.iter().map(|k| k.seconds).collect()
        };
        assert_eq!(seconds(dir.path()), [4.0]);
        tell.saw(at(t0, 30.0), Some(1.0));
        tell.saw(at(t0, 30.5), Some(0.9));
        assert!(!tell.unsure());
        assert!(!matches!(b.showing(), Showing::Running(_)));
    }

    /// A press goes before what's seen, and the kill isn't counted twice.
    #[test]
    fn a_press_takes_the_clock_over() {
        let dir = tempfile::tempdir().unwrap();
        let (mut b, t0) = watching(dir.path());
        let tell = b.teller();
        tell.saw(at(t0, 0.5), Some(0.9));
        // The habit of pressing at the start: it runs already.
        b.press(at(t0, 1.5));
        assert!(matches!(b.showing(), Showing::Running(_)));
        b.press(at(t0, 7.25));
        assert!(!tell.saw(at(t0, 7.5), Some(0.1)), "its bar is still up");
        assert!(!tell.saw(at(t0, 8.0), None));
        tell.completed(at(t0, 8.5));
        let kills = crate::boss_times::load(dir.path()).kills;
        assert_eq!((kills.len(), kills[0].seconds), (1, 7.0));
        // Started by hand: not looked at until it's stopped.
        b.press(at(t0, 20.0));
        assert_eq!(tell.may_look(), None);
        assert!(!tell.saw(at(t0, 21.0), None));
        assert!(matches!(b.showing(), Showing::Running(_)));
    }

    #[test]
    fn the_screen_is_looked_at_only_when_asked_and_in_a_map() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = timer(dir.path());
        let tell = b.teller();
        tell.tell(None, Some(("MapOasis", None)), 1, false);
        assert_eq!(tell.may_look(), None, "off unless turned on");
        b.watch_for(Some("Path of Exile 2"));
        assert_eq!(tell.may_look().as_deref(), Some("Path of Exile 2"));
        tell.tell(None, Some(("HideoutFelled", None)), 2, false);
        assert_eq!(tell.may_look(), None);
        tell.tell(None, Some(("Abyss_Pinnacle", None)), 3, false);
        assert!(tell.may_look().is_some());
        // Turned off in a fight: its clock goes too.
        let t0 = Instant::now() - Duration::from_secs(10);
        tell.saw(t0, Some(1.0));
        tell.saw(at(t0, 0.5), Some(0.9));
        b.watch_for(None);
        assert_eq!(b.showing(), Showing::Idle);
    }

    #[test]
    fn the_sand_runs_out_at_the_average() {
        let averages = Averages {
            map: Some(Average {
                seconds: 8.0,
                kills: 5,
                fastest: 7.0,
                slowest: 9.0,
            }),
            pinnacle: None,
        };
        assert_eq!(sand(&Showing::Running(4.0), &averages), 0.5);
        assert_eq!(sand(&Showing::Running(30.0), &averages), 1.0);
        assert_eq!(sand(&Showing::Running(5.0), &Averages::default()), 0.5);
        assert_eq!(sand(&Showing::Idle, &averages), 0.0);
    }

    #[test]
    fn the_time_keeps_its_width_as_it_runs() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            let at = |s| time_width(ctx, &Showing::Running(s));
            assert_eq!(at(1.1), at(48.8));
            assert!(at(61.0) >= at(9.0));
            assert_eq!(time_width(ctx, &Showing::Idle), 0.0);
        });
        // egui panics when a frame's textures are dropped unlooked at.
        output.textures_delta.clear();
    }
}
