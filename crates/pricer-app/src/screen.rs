//! Where a `harness` or `preview` run shows the panel: on a monitor other
//! than the main one, off every screen, or on the main one. A scripted run
//! lays the panel out as if on the main monitor (so `--at`, a saved
//! `panel_x`, and the window's place in `state` read the same everywhere)
//! and only the window is moved, by the offset chosen here.

/// Which screen a scripted run's panel goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Screen {
    /// A monitor other than the main one; off every screen when there is
    /// only one.
    #[default]
    Other,
    /// Off every screen, beside the desktop: never seen.
    Off,
    /// The main monitor, where the panel opens for the user.
    Main,
}

/// A monitor's rectangle, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Room left between the desktop and a panel put off every screen.
#[cfg_attr(not(windows), allow(dead_code))]
const OFF_GAP: i32 = 2000;

/// How far to move the panel's window from where it would be on the main
/// monitor (`main`), given the other monitors and the whole desktop.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn offset(screen: Screen, main: Rect, others: &[Rect], desktop: Rect) -> (i32, i32) {
    let to = |r: Rect| (r.left - main.left, r.top - main.top);
    match screen {
        Screen::Main => (0, 0),
        Screen::Other if !others.is_empty() => {
            // The biggest, so a panel laid out for the main one fits best.
            let area = |r: &&Rect| i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            others.iter().max_by_key(area).copied().map_or((0, 0), to)
        }
        // Right of everything: no monitor shows any of it.
        Screen::Other | Screen::Off => {
            (desktop.right + OFF_GAP - main.left, desktop.top - main.top)
        }
    }
}

/// Which edges of a window a drag resizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// A window at `at`, `size` big, resized by dragging `edges` by `delta`
/// (pixels): its new place and size, never under `min`. A dragged left or
/// top edge moves the corner; the opposite edge stays put.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn resized(
    at: (i32, i32),
    size: (i32, i32),
    edges: Edges,
    delta: (i32, i32),
    min: (i32, i32),
) -> ((i32, i32), (i32, i32)) {
    let axis = |start: i32, len: i32, low: bool, high: bool, d: i32, min: i32| {
        if low {
            let len2 = (len - d).max(min);
            (start + len - len2, len2)
        } else if high {
            (start, (len + d).max(min))
        } else {
            (start, len)
        }
    };
    let (x, w) = axis(at.0, size.0, edges.left, edges.right, delta.0, min.0);
    let (y, h) = axis(at.1, size.1, edges.top, edges.bottom, delta.1, min.1);
    ((x, y), (w, h))
}

/// Where a tip of `size` goes beside `button`: to its right, or to its left
/// where the right has no room, `gap` away and level with its middle, all of
/// it in `area` (pixels). Not below it: the menu's list opens there, and the
/// boss timer starts there.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn beside(button: Rect, (w, h): (i32, i32), gap: i32, area: Rect) -> (i32, i32) {
    let right = button.right + gap;
    let x = if right + w <= area.right {
        right
    } else {
        (button.left - gap - w).max(area.left)
    };
    let middle = (button.top + button.bottom - h) / 2;
    // The top edge wins on a screen too low for both.
    (x, middle.min(area.bottom - h).max(area.top))
}

/// A window put somewhere else than it was left, so that all of it is on
/// the screen: a bar left low on it opens out up the screen. It is still
/// wanted where it was left until the user moves it, so folding it again,
/// or closing and opening it, puts it back there. (Without this every such
/// round moved the bar, and bars stacked neatly ended up over one another:
/// Ches, 2026-12-27.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Moved {
    wanted: (i32, i32),
    put: (i32, i32),
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Moved {
    /// A window wanted at `wanted` and put at `put`; none where it fitted.
    pub fn new(wanted: (i32, i32), put: (i32, i32)) -> Option<Self> {
        (wanted != put).then_some(Self { wanted, put })
    }

    /// Where a window that is at `now` is wanted: where it was left while it
    /// is still where it was put, else (the user moved it) where it is.
    pub fn wanted(moved: Option<Self>, now: (i32, i32)) -> (i32, i32) {
        moved.filter(|m| m.put == now).map_or(now, |m| m.wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    const MAIN: Rect = Rect {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1400,
    };

    #[test]
    fn a_tip_goes_beside_its_button_and_stays_on_the_screen() {
        let size = (300, 60);
        // Room at the right: there, level with the button's middle.
        let button = rect(100, 500, 140, 540);
        assert_eq!(beside(button, size, 6, MAIN), (146, 490));
        // At the screen's right edge: at its left.
        let button = rect(2500, 500, 2540, 540);
        assert_eq!(beside(button, size, 6, MAIN), (2194, 490));
        // In the corners it slides along the edge, never over the button.
        assert_eq!(beside(rect(0, 0, 40, 40), size, 6, MAIN), (46, 0));
        let button = rect(2520, 1360, 2560, 1400);
        assert_eq!(beside(button, size, 6, MAIN), (2214, 1340));
        // A screen left of the main one.
        let left = rect(-1920, 0, 0, 1040);
        let button = rect(-60, 100, -20, 140);
        assert_eq!(beside(button, size, 6, left), (-366, 90));
    }

    #[test]
    fn the_main_screen_moves_nothing() {
        let desktop = rect(-1920, 0, 2560, 1440);
        assert_eq!(
            offset(Screen::Main, MAIN, &[rect(-1920, 0, 0, 1040)], desktop),
            (0, 0)
        );
    }

    #[test]
    fn another_monitor_takes_the_panel_there() {
        let left = rect(-1920, 200, 0, 1240);
        let desktop = rect(-1920, 0, 2560, 1440);
        assert_eq!(offset(Screen::Other, MAIN, &[left], desktop), (-1920, 200));
        // Of several, the biggest.
        let small = rect(2560, 0, 3840, 1024);
        assert_eq!(
            offset(Screen::Other, MAIN, &[small, left], desktop),
            (-1920, 200)
        );
    }

    #[test]
    fn with_one_monitor_the_panel_goes_off_every_screen() {
        let desktop = rect(0, 0, 2560, 1440);
        let (dx, dy) = offset(Screen::Other, MAIN, &[], desktop);
        assert_eq!((dx, dy), (2560 + OFF_GAP, 0));
        // Wherever on the main monitor it would be, it is right of the desktop.
        assert!(MAIN.left + dx > desktop.right);
    }

    #[test]
    fn off_screen_clears_every_monitor() {
        let desktop = rect(-1920, -300, 5120, 1440);
        let (dx, _) = offset(Screen::Off, MAIN, &[rect(2560, 0, 5120, 1440)], desktop);
        assert!(MAIN.left + dx > desktop.right);
    }

    #[test]
    fn a_resize_moves_only_the_dragged_edges() {
        let e = |left, right, top, bottom| Edges {
            left,
            right,
            top,
            bottom,
        };
        let at = (100, 200);
        let size = (600, 400);
        let min = (300, 200);
        // Bottom-right corner: the size grows, the corner stays.
        assert_eq!(
            resized(at, size, e(false, true, false, true), (50, -30), min),
            ((100, 200), (650, 370))
        );
        // Left edge dragged right: narrower, the right edge stays at 700.
        assert_eq!(
            resized(at, size, e(true, false, false, false), (100, 0), min),
            ((200, 200), (500, 400))
        );
        // Never under the least size, the far edge still fixed.
        assert_eq!(
            resized(at, size, e(true, false, true, false), (500, 500), min),
            ((400, 400), (300, 200))
        );
    }

    /// Folded again it goes back where it was left, however often; moved by
    /// the user meanwhile, it stays where they put it.
    #[test]
    fn a_window_moved_to_fit_goes_back_where_it_was_left() {
        let (bar, open) = ((100, 1900), (100, 1080));
        let moved = Moved::new(bar, open);
        assert_eq!(Moved::wanted(moved, open), bar);
        // The user dragged it.
        assert_eq!(Moved::wanted(moved, (300, 400)), (300, 400));
        // It fitted where it was: nothing to go back from.
        assert_eq!(Moved::new(bar, bar), None);
        assert_eq!(Moved::wanted(None, bar), bar);
    }
}
