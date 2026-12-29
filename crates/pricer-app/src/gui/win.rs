//! The few Windows calls the overlay needs: the foreground window and the
//! cursor, the monitor's work area, and the panel's styles and placement.
//! Coordinates are physical pixels throughout.

use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, FindWindowExW, GA_ROOT, GUITHREADINFO, GWL_EXSTYLE, GetAncestor, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HCBT_CREATEWND, HWND_TOPMOST,
    ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsZoomed, LR_DEFAULTCOLOR, LR_SHARED, LoadImageW,
    MONITORINFOF_PRIMARY, NCCALCSIZE_PARAMS, SM_CXICON, SM_CXSMICON, SM_CXVIRTUALSCREEN, SM_CYICON,
    SM_CYSMICON, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, WH_CBT,
    WINDOWPOS, WM_NCCALCSIZE, WM_NCDESTROY, WM_SETICON, WM_WINDOWPOSCHANGING, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WindowFromPoint,
};

/// A rectangle on the screen, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl From<RECT> for Area {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// A window, kept as a number so it can cross threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window(pub isize);

impl Window {
    fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// The exe's icon (resource 1) at `w` x `h`, shared: Windows keeps one
/// copy per size and hands it back each time, so asking again (each time
/// the Market opens) holds no more handles. Not one to destroy.
fn exe_icon(w: i32, h: i32) -> Option<HANDLE> {
    // SAFETY: the module of this process.
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    // SAFETY: resource 1 is build.rs's icon (MAKEINTRESOURCE), at a size
    // Windows draws icons at (LR_SHARED is for those).
    unsafe {
        LoadImageW(
            Some(HINSTANCE(module.0)),
            windows::core::PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            w,
            h,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
    }
    .ok()
}

/// Gives `window` the exe's own icon (resource 1, drawn at every size) at
/// the sizes Windows draws window icons at on this screen, instead of the
/// one 32 px picture eframe gives every window, which Windows stretches.
/// Gives whether it was set.
pub fn use_exe_icon(window: Window) -> bool {
    let mut set = false;
    for (which, cx, cy) in [
        (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
        (ICON_BIG, SM_CXICON, SM_CYICON),
    ] {
        // SAFETY: plain calls; resource 1 is build.rs's icon (MAKEINTRESOURCE).
        let (w, h) = unsafe { (GetSystemMetrics(cx), GetSystemMetrics(cy)) };
        if let Some(icon) = exe_icon(w, h) {
            tracing::debug!(?which, w, h, "the exe's icon set");
            // SAFETY: a window of ours and an icon handle that stays loaded.
            unsafe {
                SendMessageW(
                    window.hwnd(),
                    WM_SETICON,
                    Some(WPARAM(which as usize)),
                    Some(LPARAM(icon.0 as isize)),
                )
            };
            set = true;
        } else {
            tracing::warn!(
                ?which,
                "the exe's icon wasn't found; the window keeps its own"
            );
        }
    }
    set
}

/// This program's own top-level window with this exact title. Only its
/// own: another copy of the app running beside it (a test build beside the
/// user's overlay, 2026-12-23) has windows titled the same, and would have
/// them moved, sized and folded by this one.
pub fn find(title: &str) -> Option<Window> {
    let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut last = None;
    loop {
        // SAFETY: a valid, nul-terminated title; `last` is a window this
        // very loop found (gone meanwhile, the call fails and the loop ends).
        let hwnd = unsafe { FindWindowExW(None, last, None, windows::core::PCWSTR(wide.as_ptr())) }
            .ok()?;
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: a plain query with a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == std::process::id() {
            return Some(Window(hwnd.0 as isize));
        }
        last = Some(hwnd);
    }
}

/// Whether any program has a top-level window with this exact title (the
/// game, behind other windows or not). [`find`] is for this program's own.
pub fn is_open(title: &str) -> bool {
    let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` ends in a NUL and outlives the call; a window is only
    // looked for, nothing is sent to it.
    unsafe { FindWindowExW(None, None, None, windows::core::PCWSTR(wide.as_ptr())) }
        .is_ok_and(|hwnd| !hwnd.is_invalid())
}

/// The foreground window and its title.
pub fn foreground() -> Option<(Window, String)> {
    // SAFETY: plain Win32 queries with valid buffers.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        let title = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
        Some((Window(hwnd.0 as isize), title))
    }
}

/// Whether `window`'s own program has taken the keyboard. Being the
/// foreground window isn't it yet: Windows says that at once, while the
/// program takes the keyboard only when it next reads its messages. Keys that
/// come before then are lost.
pub fn has_keyboard(window: Window) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries; `info` is valid, with its size set.
    unsafe {
        let thread = GetWindowThreadProcessId(window.hwnd(), None);
        thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndFocus.is_invalid()
    }
}

/// The top-level window the pointer is over, if it is titled exactly
/// `title`. Whatever is on top there counts: with one of this program's
/// windows, or anyone else's, between the pointer and the game, it isn't the
/// game. Windows that let clicks through (the skill flash, the Runeshape
/// prices) are looked through, as a click would go through them.
pub fn under_cursor(title: &str) -> Option<Window> {
    let mut at = POINT::default();
    let mut buf = [0u16; 512];
    // SAFETY: plain Win32 queries with valid buffers.
    unsafe {
        GetCursorPos(&mut at).ok()?;
        // The innermost window there: its top-level one has the title.
        let hwnd = GetAncestor(WindowFromPoint(at), GA_ROOT);
        if hwnd.is_invalid() {
            return None;
        }
        let n = GetWindowTextW(hwnd, &mut buf);
        let found = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
        (found == title).then_some(Window(hwnd.0 as isize))
    }
}

/// Whether the foreground window is the game (titled exactly `game_title`)
/// or one of this program's own (the panel, the market window, Settings).
pub fn game_or_ours_in_front(game_title: &str) -> bool {
    ours_in_front() || foreground().is_some_and(|(_, title)| title == game_title)
}

/// Whether the foreground window is one of this program's own.
pub fn ours_in_front() -> bool {
    // SAFETY: plain Win32 queries with a valid out pointer.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == std::process::id()
    }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: a valid out pointer.
    if unsafe { GetCursorPos(&mut p) }.is_err() {
        return (0, 0);
    }
    (p.x, p.y)
}

/// The work area (the screen less the taskbar) of the monitor showing `window`.
pub fn work_area_of(window: Window) -> Option<Area> {
    // SAFETY: plain Win32 queries with a valid out struct.
    unsafe { monitor_area(MonitorFromWindow(window.hwnd(), MONITOR_DEFAULTTONEAREST)) }
}

/// A window's own rectangle.
pub fn area_of(window: Window) -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: a valid out pointer.
    unsafe { GetWindowRect(window.hwnd(), &mut r) }.ok()?;
    Some(r.into())
}

/// The inside of a window, on the screen: what the game draws in. Not
/// [`area_of`]: in a window with a title bar, everything the game shows
/// would be looked for that much too high.
pub fn inside_of(window: Window) -> Option<Area> {
    let mut r = RECT::default();
    let mut corner = POINT::default();
    // SAFETY: valid out pointers.
    unsafe {
        GetClientRect(window.hwnd(), &mut r).ok()?;
        ClientToScreen(window.hwnd(), &mut corner).ok().ok()?;
    }
    // Minimized, it has none.
    (r.right > 0 && r.bottom > 0).then_some(Area {
        left: corner.x,
        top: corner.y,
        right: corner.x + r.right,
        bottom: corner.y + r.bottom,
    })
}

/// How long this program has kept a processor busy so far.
pub fn busy_for() -> std::time::Duration {
    let mut times = [windows::Win32::Foundation::FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut times;
    // SAFETY: valid out-pointers; the handle of this very process needs no
    // closing.
    let asked = unsafe {
        windows::Win32::System::Threading::GetProcessTimes(
            windows::Win32::System::Threading::GetCurrentProcess(),
            made,
            ended,
            kernel,
            user,
        )
    };
    let hundreds = |t: windows::Win32::Foundation::FILETIME| {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    };
    let both = hundreds(times[2]) + hundreds(times[3]);
    std::time::Duration::from_nanos(if asked.is_ok() { both * 100 } else { 0 })
}

/// How many milliseconds ago Windows' performance counter was at `then`.
pub fn ms_since(then: i64) -> f64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut now, mut second) = (0, 0);
    // SAFETY: valid out-pointers.
    let asked = unsafe {
        QueryPerformanceCounter(&mut now).and_then(|()| QueryPerformanceFrequency(&mut second))
    };
    if asked.is_err() || second == 0 {
        return 0.0;
    }
    (now - then) as f64 * 1000.0 / second as f64
}

/// The work area of the monitor under a point.
pub fn work_area_at(x: i32, y: i32) -> Option<Area> {
    // SAFETY: as above.
    unsafe { monitor_area(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)) }
}

unsafe fn monitor_area(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<Area> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a valid MONITORINFO with its size set.
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then(|| info.rcWork.into())
}

/// How far a scripted run moves the panel's window from the main monitor
/// to land on `screen` (see `crate::screen`).
pub fn stage_offset(screen: crate::screen::Screen) -> (i32, i32) {
    use crate::screen::Rect;
    let rect = |a: Area| Rect {
        left: a.left,
        top: a.top,
        right: a.right,
        bottom: a.bottom,
    };
    let mut monitors: Vec<(Area, bool)> = Vec::new();
    unsafe extern "system" fn each(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `data` is the `monitors` vector below, alive for the call;
        // `info` is a valid MONITORINFO with its size set.
        unsafe {
            let monitors = &mut *(data.0 as *mut Vec<(Area, bool)>);
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                monitors.push((info.rcWork.into(), info.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
        }
        true.into()
    }
    // SAFETY: the callback only runs during this call, while `monitors` lives.
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut monitors as isize)) };
    let main = monitors
        .iter()
        .find(|(_, primary)| *primary)
        .map(|(a, _)| *a)
        .or_else(|| work_area_at(0, 0))
        .unwrap_or(Area {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        });
    let others: Vec<Rect> = monitors
        .iter()
        .filter(|(_, primary)| !primary)
        .map(|(a, _)| rect(*a))
        .collect();
    // SAFETY: plain metric queries.
    let desktop = unsafe {
        let (x, y) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        Rect {
            left: x,
            top: y,
            right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    crate::screen::offset(screen, rect(main), &others, desktop)
}

/// Keeps the panel out of the taskbar and Alt+Tab, on top, and (while
/// `no_activate`) from taking the keyboard when it appears or is clicked.
/// Applied every frame: the window library may rewrite the styles.
pub fn set_styles(window: Window, no_activate: bool) {
    let hwnd = window.hwnd();
    // SAFETY: reading and writing a window's extended style.
    unsafe {
        let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let mut new = old | (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        if no_activate {
            new |= WS_EX_NOACTIVATE.0 as isize;
        } else {
            new &= !(WS_EX_NOACTIVATE.0 as isize);
        }
        if new != old {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
        }
    }
}

/// Which of a window's subclasses is [`all_inside`] (any number of ours).
const NO_FRAME: usize = 1;

thread_local! {
    /// See [`next_opens_at`]: left, top, width, height.
    static OPENS_AT: std::cell::Cell<Option<[i32; 4]>> = const { std::cell::Cell::new(None) };
}

/// Has the next window this thread shows appear right there, in physical
/// pixels, until [`opened`].
///
/// The window library shows a new window first and moves it to its position
/// after that, so for a few milliseconds it is wherever Windows puts new ones.
/// (Making it hidden and showing it once it is in its place was tried: the
/// library then shows it after drawing in it, and it stays blank until it is
/// drawn again.)
pub fn next_opens_at((x, y): (i32, i32), (width, height): (i32, i32)) {
    OPENS_AT.set(Some([x, y, width, height]));
}

/// The window [`next_opens_at`] was for is there, or never came.
pub fn opened() {
    OPENS_AT.set(None);
}

/// Has Windows draw no frame of its own round the windows this thread (the
/// UI's) makes from now on: on Windows 11 a faint grey outline, rounded
/// corners and a shadow, seen most round what is clear over the game (Ches,
/// 2026-12-29). The windows draw their own edges (`title_bar`), or have none
/// on purpose.
///
/// The cause: egui asks winit for a shadow under every window without
/// decorations, and offers no setting for it. winit gets one by leaving
/// Windows a strip a pixel high of the window as its frame
/// (`WM_NCCALCSIZE`), and Windows then draws the outline with it. So its
/// answer to that one message is put right here: the whole window is its
/// inside. Colouring the outline away instead (`DWMWA_BORDER_COLOR`) would
/// leave the strip and the shadow.
///
/// Called once, before the first window, and told of each new one by Windows
/// (a hook on this one thread of our own: nothing of another program's is
/// touched). Looking for new windows after each drawing, as this did at
/// first, was too late: a window is on the screen before it is first drawn,
/// so the menu button came back with the outline for a moment each time the
/// game did. Done here rather than where each window is made, so that a new
/// kind of window can't be forgotten.
pub fn take_frames_away() {
    unsafe extern "system" fn told(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: Windows names a window this very thread is making, as
        // subclassing needs; the rest is passed on as it came.
        unsafe {
            if code == HCBT_CREATEWND as i32
                && !SetWindowSubclass(HWND(w.0 as *mut _), Some(all_inside), NO_FRAME, 0).as_bool()
            {
                tracing::warn!("a window keeps Windows' outline");
            }
            CallNextHookEx(None, code, w, l)
        }
    }
    // SAFETY: the callback has the right shape. Never taken off: it goes
    // with the thread, which has windows as long as it lives.
    let hook = unsafe { SetWindowsHookExW(WH_CBT, Some(told), None, GetCurrentThreadId()) };
    if let Err(e) = hook {
        tracing::warn!(error = %e, "the windows keep Windows' outline");
    }
}

/// Gives a window the strip winit leaves of it for a shadow, and leaves
/// everything else to winit. It is on every window of the thread, so it
/// goes by winit's answer: a real title bar, a maximized window (winit cuts
/// it down to the screen) and the hidden windows the tray and the hotkeys
/// work by have another one, which stays.
unsafe extern "system" fn all_inside(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: called by Windows with a message for this window, passed on
    // as it came. With `w` set, `WM_NCCALCSIZE` brings a rectangle to write
    // the inside in: the whole window going in.
    unsafe {
        match message {
            WM_NCCALCSIZE if w.0 != 0 => {
                let inside = &raw mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                let whole = *inside;
                let result = DefSubclassProc(hwnd, message, w, l);
                if is_winits_strip(whole.into(), (*inside).into()) {
                    *inside = whole;
                }
                return result;
            }
            // About to be shown for the first time: Windows takes the place
            // from here.
            WM_WINDOWPOSCHANGING => {
                let to = &mut *(l.0 as *mut WINDOWPOS);
                if to.flags.contains(SWP_SHOWWINDOW)
                    && let Some([x, y, width, height]) = OPENS_AT.take()
                {
                    (to.x, to.y, to.cx, to.cy) = (x, y, width, height);
                    to.flags &= !(SWP_NOMOVE | SWP_NOSIZE);
                }
            }
            // A subclass has to be taken off before its window is gone.
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(all_inside), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, w, l)
    }
}

/// Whether a window's inside is as big as the window but a pixel lower:
/// winit's window without decorations, with a shadow.
fn is_winits_strip(outer: Area, inner: Area) -> bool {
    inner
        == Area {
            top: outer.top + 1,
            bottom: outer.bottom + 1,
            ..outer
        }
}

/// Moves and sizes the panel without activating it.
pub fn place(window: Window, x: i32, y: i32, width: i32, height: i32) {
    // SAFETY: a window this process owns.
    let placed = unsafe {
        SetWindowPos(
            window.hwnd(),
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    };
    if let Err(e) = placed {
        tracing::warn!(error = %e, "could not place the panel");
    }
}

/// A window's top left corner.
pub fn window_at(window: Window) -> Option<(i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: a valid out-pointer.
    unsafe { GetWindowRect(window.hwnd(), &mut r) }.ok()?;
    Some((r.left, r.top))
}

/// Whether a window is neither minimized nor maximized (where it is then
/// is where it is left).
pub fn is_restored(window: Window) -> bool {
    // SAFETY: plain Win32 queries on a window handle.
    unsafe { !IsIconic(window.hwnd()).as_bool() && !IsZoomed(window.hwnd()).as_bool() }
}

/// A window's width and height.
pub fn window_size(window: Window) -> Option<(i32, i32)> {
    let mut r = RECT::default();
    // SAFETY: a valid out-pointer.
    unsafe { GetWindowRect(window.hwnd(), &mut r) }.ok()?;
    Some((r.right - r.left, r.bottom - r.top))
}

/// Moves a window, keeping its size and place in the z-order.
pub fn move_to(window: Window, (x, y): (i32, i32)) {
    // SAFETY: a window this process owns.
    let _ = unsafe {
        SetWindowPos(
            window.hwnd(),
            None,
            x,
            y,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
    };
}

/// [`move_to`] for a thread other than the window's own: it doesn't wait for
/// that one, which may be drawing.
pub fn move_soon(window: Window, (x, y): (i32, i32)) {
    // SAFETY: a window this process owns, or one just closed: then it fails.
    let _ = unsafe {
        SetWindowPos(
            window.hwnd(),
            None,
            x,
            y,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
        )
    };
}

/// Whether the primary mouse button (the left, unless swapped) is down.
pub fn primary_button_down() -> bool {
    // SAFETY: plain Win32 queries.
    unsafe {
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(vk.0)) < 0
    }
}

/// A window moved by hand: it follows the cursor while the primary button
/// is held. The app moves it itself rather than asking Windows to
/// (egui's `StartDrag`): for these windows, which never take the keyboard,
/// Windows' move never began, and winit then ignored every later drag.
pub struct Grab {
    window: Window,
    /// The cursor and the window's corner when the drag began.
    cursor: (i32, i32),
    origin: (i32, i32),
    /// Resizing by these edges (with the size it began at and the least
    /// it may be), rather than moving.
    resize: Option<Resize>,
}

/// A resize under way: the edges dragged, the size it began at, and the
/// least it may be.
struct Resize {
    edges: crate::screen::Edges,
    size: (i32, i32),
    min: (i32, i32),
}

/// Where a grabbed window is after a [`Grab::follow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grabbed {
    /// Still held: here for now.
    Moving((i32, i32)),
    /// Let go here.
    Dropped((i32, i32)),
}

impl Grab {
    /// Starts moving `window` with the cursor (None if it can't be read).
    /// `what` names it in the log.
    pub fn start(window: Window, what: &str) -> Option<Self> {
        let grab = Self {
            window,
            cursor: cursor(),
            origin: window_at(window)?,
            resize: None,
        };
        tracing::info!(what, at = ?grab.origin, "dragging");
        Some(grab)
    }

    /// Starts resizing `window` by `edges` with the cursor, never under
    /// `min` (pixels).
    pub fn start_resize(
        window: Window,
        edges: crate::screen::Edges,
        min: (i32, i32),
        what: &str,
    ) -> Option<Self> {
        let grab = Self {
            window,
            cursor: cursor(),
            origin: window_at(window)?,
            resize: Some(Resize {
                edges,
                size: window_size(window)?,
                min,
            }),
        };
        tracing::info!(what, ?edges, "resizing");
        Some(grab)
    }

    /// Moves the window by as much as the cursor has moved since the start,
    /// and says whether the button is still held.
    pub fn follow(&self) -> Grabbed {
        let now = cursor();
        let at = match &self.resize {
            None => {
                let at = dragged_to(self.origin, self.cursor, now);
                move_to(self.window, at);
                at
            }
            Some(r) => {
                let delta = (now.0 - self.cursor.0, now.1 - self.cursor.1);
                let (at, (w, h)) =
                    crate::screen::resized(self.origin, r.size, r.edges, delta, r.min);
                place(self.window, at.0, at.1, w, h);
                at
            }
        };
        if primary_button_down() {
            Grabbed::Moving(at)
        } else {
            tracing::info!(?at, "dropped");
            Grabbed::Dropped(at)
        }
    }
}

/// Where a window that was at `origin` goes when the cursor moves from
/// `from` to `to`.
fn dragged_to(origin: (i32, i32), from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    (origin.0 + to.0 - from.0, origin.1 + to.1 - from.1)
}

/// Gives a window the keyboard (the panel once clicked, the game after).
pub fn activate(window: Window) {
    // SAFETY: plain Win32 call; failure only means the focus stays.
    let _ = unsafe { SetForegroundWindow(window.hwnd()) };
}

/// `at` moved as little as it takes for a `size` window to fit in `area`.
pub fn keep_inside(at: (i32, i32), size: (i32, i32), area: Area) -> (i32, i32) {
    let (w, h) = size;
    let x = at.0.clamp(area.left, (area.right - w).max(area.left));
    let y = at.1.clamp(area.top, (area.bottom - h).max(area.top));
    (x, y)
}

/// Waits up to `limit` for process `pid` to end (at once if it already
/// has, or can't be looked at).
pub fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
    unsafe {
        WaitForSingleObject(process, ms);
        let _ = CloseHandle(process);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// USER handles this process holds now.
    fn user_handles() -> u32 {
        use windows::Win32::System::Threading::{
            GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };
        // SAFETY: plain queries of this process.
        unsafe { GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) }
    }

    /// A window made and shown as the window library does it. In a process of
    /// its own, as another test here counts this one's windows.
    #[test]
    fn a_window_opens_right_where_it_is_told_to() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE,
            WS_POPUP,
        };
        const ALONE: &str = "POE2_PRICER_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let name = std::thread::current().name().unwrap().to_owned();
            let alone = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name])
                .env(ALONE, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&alone.stdout);
            assert!(
                alone.status.success() && said.contains("1 passed"),
                "{said}"
            );
            return;
        }
        // The hook is for a thread's whole life.
        let shown = std::thread::spawn(|| {
            take_frames_away();
            // SAFETY: a window of this very thread, taken down here.
            let show = || unsafe {
                let class = windows::core::w!("Static");
                let style = WINDOW_EX_STYLE::default();
                let window = CreateWindowExW(
                    style, class, None, WS_POPUP, 5, 6, 70, 80, None, None, None, None,
                )
                .unwrap();
                _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                let mut r = RECT::default();
                GetWindowRect(window, &mut r).unwrap();
                DestroyWindow(window).unwrap();
                (r.left, r.top, r.right, r.bottom)
            };
            next_opens_at((40, 50), (300, 200));
            let told = show();
            let next = show();
            next_opens_at((40, 50), (300, 200));
            opened();
            [told, next, show()]
        });
        let own = (5, 6, 75, 86);
        assert_eq!(shown.join().unwrap(), [(40, 50, 340, 250), own, own]);
    }

    #[test]
    fn the_exe_icon_is_loaded_once_however_often_it_is_asked_for() {
        let before = user_handles();
        let first = exe_icon(32, 32);
        assert!(first.is_some(), "the test exe has the icon too");
        for _ in 0..50 {
            assert_eq!(exe_icon(32, 32), first, "the same shared icon");
        }
        assert!(
            user_handles() <= before + 1,
            "{before} -> {} USER handles",
            user_handles()
        );
    }

    #[test]
    fn a_grabbed_window_moves_as_far_as_the_cursor() {
        assert_eq!(dragged_to((16, 240), (40, 250), (340, 650)), (316, 640));
        assert_eq!(dragged_to((16, 240), (40, 250), (40, 250)), (16, 240));
        // Onto a screen left of the main one.
        assert_eq!(dragged_to((16, 240), (40, 250), (-1500, 100)), (-1524, 90));
    }

    #[test]
    fn a_saved_place_is_kept_on_the_screen() {
        let area = Area {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(keep_inside((1300, 120), (480, 600), area), (1300, 120));
        assert_eq!(keep_inside((1700, 900), (480, 600), area), (1440, 440));
        assert_eq!(keep_inside((-50, -20), (480, 600), area), (0, 0));
        // Bigger than the screen: its top left stays on it.
        assert_eq!(keep_inside((300, 300), (2000, 1200), area), (0, 0));
    }
}
