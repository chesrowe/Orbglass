//! The real overlay, hotkey and all, against a stand-in game: a window of
//! this test's own, titled as the config's `window_title` says, that answers
//! Ctrl+Alt+C as the game does (it puts an item's text on the clipboard).
//! Windows only, and `#[ignore]`d because it presses keys and moves the
//! foreground for about a quarter of a minute: GitHub runs it on every pull
//! request (ci.yml's `test` job), on a machine nobody is using. By hand:
//!
//! ```text
//! cargo test -p pricer-app --test standin_game -- --ignored --nocapture
//! ```
//!
//! It refuses to run while Path of Exile 2 itself is open. The overlay runs
//! from the test build with a scratch config, cache and log, against the
//! stand-in sites (`scripts/mock_sites.py`, so Python is needed); its
//! panels and the stand-in windows go on a monitor other than the main one
//! when there is one. What it checks, from docs/manual-checks.md (M5, M6):
//!
//! - the hotkey over the game copies the item once and the panel shows it,
//!   while the game keeps the foreground;
//! - what was on the clipboard (text and a format of its own) is back after;
//! - the hotkey again with the panel up prices the new item;
//! - Ctrl held through two presses prices twice;
//! - Shift held through the copy sends nothing, and says so;
//! - another window in front: nothing is sent to it ("hotkey ignored"), even
//!   with the pointer over the game;
//! - one of the overlay's windows in front: with the pointer over the game the
//!   hotkey brings the game back and prices the item, with one copy; with the
//!   pointer over that window it does nothing;
//! - a switch to another window before the copy goes sends it nothing;
//! - with nothing under the cursor the clipboard isn't written at all
//!   (finding 19);
//! - an item the game copies by itself (the market's copy button) is
//!   priced, with no keys sent; chat text, or an item copied while another
//!   program is in front, isn't;
//! - the loot filter's reload after a loading screen puts an item that was
//!   on the clipboard back without pricing it again;
//! - the menu button shows over the game and hides within a moment once
//!   another program is in front;
//! - the menu button's tip shows whole beside it, in a window of its own,
//!   without taking the foreground, and goes with the pointer;
//! - Windows draws no frame, outline or shadow of its own round the overlay's
//!   windows;
//! - the panel and the Settings window draw (not a blank window);
//! - a first start with no config opens the Settings;
//! - a skill whose cooldown ends on the stand-in's skill bar flashes at the
//!   cursor, once, without taking the foreground or a click, and goes;
//! - the Runeshape Combinations page in the stand-in (Ches's screenshot) gets
//!   its prices beside it by themselves, and they go when it closes.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use pricer_core::life_bar::View;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
    GetDIBits, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
    SetDIBitsToDevice,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_F6, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows,
    FindWindowW, GWLP_USERDATA, GetClientRect, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, MINMAXINFO, MSG,
    RegisterClassW, SW_SHOW, SWP_NOZORDER, SetCursorPos, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_SYSKEYDOWN, WNDCLASSW, WS_OVERLAPPEDWINDOW, WindowFromPoint,
};
use windows::core::{HSTRING, PCWSTR, w};

const GAME_TITLE: &str = "poe2-pricer stand-in game";
const OTHER_TITLE: &str = "poe2-pricer stand-in other";
const HOTKEY: &str = "Ctrl+F6";
const CF_UNICODETEXT: u32 = 13;

/// Ctrl+Alt+C seen by each stand-in window (0: the game, 1: the other).
static COPIES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// What the stand-in game copies (`None`: nothing under the cursor).
static ITEM: Mutex<Option<String>> = Mutex::new(None);
static WINDOWS: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];

const RARE: &str = include_str!("../../../fixtures/items/ee2_rare_item.txt");
const UNIQUE: &str = include_str!("../../../fixtures/items/ee2_unique_item.txt");

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: plain Win32 calls on this thread's own window.
    unsafe {
        if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN)
            && wp.0 == usize::from(VK_C.0)
            && GetKeyState(i32::from(VK_CONTROL.0)) < 0
            && GetKeyState(i32::from(VK_MENU.0)) < 0
        {
            let which = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
            COPIES[which].fetch_add(1, Ordering::SeqCst);
            if which == 0
                && let Some(text) = ITEM.lock().unwrap().clone()
            {
                set_clipboard(Some(hwnd), &text, None);
            }
            return LRESULT(0);
        }
        // Windows keeps a window to the screen's size, and GitHub's is
        // smaller than any game's: the last check needs a taller one.
        if msg == WM_GETMINMAXINFO {
            DefWindowProcW(hwnd, msg, wp, lp);
            (*(lp.0 as *mut MINMAXINFO)).ptMaxTrackSize = POINT { x: 4000, y: 4000 };
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// The stand-in windows on a thread of their own, with its message loop.
fn open_windows(at: RECT) {
    std::thread::spawn(move || {
        // SAFETY: window creation and the message loop on this thread.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: w!("poe2-pricer-standin"),
                ..Default::default()
            };
            RegisterClassW(&class);
            for (i, title) in [GAME_TITLE, OTHER_TITLE].into_iter().enumerate() {
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("poe2-pricer-standin"),
                    &HSTRING::from(title),
                    WS_OVERLAPPEDWINDOW,
                    at.left + 40 + 340 * i as i32,
                    at.bottom - 260,
                    320,
                    200,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, i as isize);
                let _ = ShowWindow(hwnd, SW_SHOW);
                WINDOWS[i].store(hwnd.0 as isize, Ordering::SeqCst);
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    let started = Instant::now();
    while WINDOWS[1].load(Ordering::SeqCst) == 0 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the stand-in windows never opened"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn window(i: usize) -> HWND {
    HWND(WINDOWS[i].load(Ordering::SeqCst) as *mut _)
}

/// Puts `text` (and `extra`'s bytes under the test's own format) on the clipboard.
fn set_clipboard(owner: Option<HWND>, text: &str, extra: Option<&[u8]>) {
    // SAFETY: the clipboard is opened, filled with moveable memory handed
    // over to it, and closed.
    unsafe {
        let started = Instant::now();
        while OpenClipboard(owner).is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "the clipboard stayed busy"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        EmptyClipboard().unwrap();
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        put(CF_UNICODETEXT, bytemuck_u16(&wide));
        if let Some(bytes) = extra {
            put(own_format(), bytes);
        }
        CloseClipboard().unwrap();
    }
}

fn bytemuck_u16(v: &[u16]) -> &[u8] {
    // SAFETY: u16s are plain bytes, read only.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), v.len() * 2) }
}

unsafe fn put(format: u32, bytes: &[u8]) {
    // SAFETY: called with the clipboard open; the memory goes to it.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
        let p = GlobalLock(mem).cast::<u8>();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        SetClipboardData(format, Some(HANDLE(mem.0))).unwrap();
    }
}

fn own_format() -> u32 {
    // SAFETY: a plain registration.
    unsafe { RegisterClipboardFormatW(w!("poe2-pricer test bytes")) }
}

/// The clipboard's text and the test's own format's bytes.
fn clipboard() -> (Option<String>, Option<Vec<u8>>) {
    // SAFETY: the clipboard is opened, read and closed.
    unsafe {
        let started = Instant::now();
        while OpenClipboard(None).is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "the clipboard stayed busy"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let read = |format: u32| -> Option<Vec<u8>> {
            let h = GetClipboardData(format).ok()?;
            let mem = HGLOBAL(h.0);
            let size = GlobalSize(mem);
            let p = GlobalLock(mem).cast::<u8>();
            if p.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(mem);
            Some(bytes)
        };
        let text = read(CF_UNICODETEXT).map(|b| {
            let wide: Vec<u16> = b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&wide)
                .trim_end_matches('\0')
                .to_owned()
        });
        let own = read(own_format());
        let _ = CloseClipboard();
        (text, own)
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

fn send(keys: &[INPUT]) {
    // SAFETY: a valid array of keyboard inputs.
    let sent = unsafe { SendInput(keys, size_of::<INPUT>() as i32) };
    assert_eq!(sent as usize, keys.len(), "SendInput was refused");
}

/// The hotkey, as a person presses it: Ctrl down, F6 down and up, Ctrl up.
fn press_hotkey() {
    send(&[
        key(VK_CONTROL, false),
        key(VK_F6, false),
        key(VK_F6, true),
        key(VK_CONTROL, true),
    ]);
}

/// Brings a window to the front (an Alt tap first: Windows lets the process
/// that sent the last input take the foreground).
fn bring(hwnd: HWND) -> bool {
    for _ in 0..20 {
        send(&[key(VK_MENU, false), key(VK_MENU, true)]);
        // SAFETY: plain window calls.
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            std::thread::sleep(Duration::from_millis(50));
            if GetForegroundWindow() == hwnd {
                return true;
            }
        }
    }
    false
}

fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: a valid buffer.
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
}

/// The top-level windows of process `pid`: handle, title, visible.
fn windows_of(pid: u32) -> Vec<(HWND, String, bool)> {
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: `data` is the vector below, alive for the call.
        unsafe {
            let out = &mut *(data.0 as *mut Vec<HWND>);
            out.push(hwnd);
        }
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback runs only during the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut all as isize)) };
    all.into_iter()
        .filter(|&h| {
            let mut p = 0u32;
            // SAFETY: a valid out pointer.
            unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
            p == pid
        })
        // SAFETY: a plain query.
        .map(|h| (h, title_of(h), unsafe { IsWindowVisible(h).as_bool() }))
        .filter(|(_, t, _)| !t.is_empty())
        .collect()
}

/// How many colours the screen shows where a window is (a blank window
/// has one or two).
fn colours(hwnd: HWND) -> usize {
    // SAFETY: GDI objects made, used and deleted here.
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).unwrap();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return 0;
        }
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bitmap.into());
        // What the screen shows there (the overlay's windows are on top).
        let _ = BitBlt(dc, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u32; (w * h) as usize];
        GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        pixels.sort_unstable();
        pixels.dedup();
        pixels.len()
    }
}

/// What the screen shows in `r`, a value per pixel, row by row.
fn screen_in(r: RECT) -> Vec<u32> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let mut pixels = vec![0u32; (w * h) as usize];
    // SAFETY: GDI objects made, used and deleted here; the buffer holds
    // `h` rows of `w` pixels, as the header says.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bitmap.into());
        let _ = BitBlt(dc, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
    pixels
}

/// How many pixels differ between two pictures of the same place.
fn changed(a: &[u32], b: &[u32]) -> usize {
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// How far a window's inside is from its outside: left, top, right, bottom.
/// All zero when no part of it is left for Windows to draw a frame in.
fn frame_of(hwnd: HWND) -> [i32; 4] {
    let (mut outer, mut inner, mut corner) = (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: valid out-pointers.
    unsafe {
        GetWindowRect(hwnd, &mut outer).unwrap();
        GetClientRect(hwnd, &mut inner).unwrap();
        let _ = ClientToScreen(hwnd, &mut corner);
    }
    [
        corner.x - outer.left,
        corner.y - outer.top,
        outer.right - corner.x - inner.right,
        outer.bottom - corner.y - inner.bottom,
    ]
}

/// Draws the game's skill bar where the game has it: one skill, the first of
/// the lower row, uncovered by its cooldown's hand up to `turn` (0 to 1).
fn draw_bar(hwnd: HWND, turn: f64) {
    use pricer_core::skill_flash::{TOP, bar_spot, icon_spot};
    // SAFETY: a window of this test's; the pixels outlive the call that
    // reads them, and are as many as `info` says.
    unsafe {
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r).unwrap();
        let bar = bar_spot(r.right, r.bottom);
        let icon = icon_spot(TOP, r.bottom);
        let half = f64::from(icon.width) / 2.0;
        let pixels: Vec<u32> = (0..icon.width * icon.width)
            .map(|i| {
                let x = (f64::from(i % icon.width) + 0.5) / half - 1.0;
                let y = (f64::from(i / icon.width) + 0.5) / half - 1.0;
                let at = (x.atan2(-y) / std::f64::consts::TAU).rem_euclid(1.0);
                let light = if at < turn { 1.0 } else { 0.3 };
                let v = ((130.0 + 100.0 * (x * 7.0).sin() * (y * 9.0).cos()) * light) as u32;
                (v << 16) | ((v * 3 / 4) << 8) | (v / 2)
            })
            .collect();
        draw(hwnd, (bar.x + icon.x, bar.y + icon.y), icon.width, &pixels);
    }
}

/// Draws the character's life and mana bar where the game has it, `aside`
/// pixels to the right of that; `None`: the ground there instead.
fn draw_life_bar(hwnd: HWND, aside: Option<i32>) {
    draw_life_bar_in(hwnd, View::Middle, aside);
}

/// The same where the game has it with a panel open at a side.
fn draw_life_bar_in(hwnd: HWND, view: View, aside: Option<i32>) {
    use pricer_core::life_bar::{around, home};
    let mut r = RECT::default();
    // SAFETY: a window of this test's and a valid out-pointer.
    unsafe { GetClientRect(hwnd, &mut r) }.unwrap();
    let bar = home(r.right, r.bottom, view);
    let around = around(bar, r.bottom);
    let left = bar.x - around.x + aside.unwrap_or(0);
    let top = bar.y - around.y;
    let pixels: Vec<u32> = (0..around.width * around.height)
        .map(|i| {
            let (x, y) = (i % around.width - left, i / around.width - top);
            let on = (0..bar.width).contains(&x) && (0..bar.height).contains(&y);
            if aside.is_none() || !on {
                return 0x00a0_9684;
            }
            // Rows as the game shares them out, measured at 4K.
            let row = f64::from(y) * 2160.0 / f64::from(r.bottom);
            let inside = (1..bar.width - 1).contains(&x);
            match row {
                2.0..14.0 if inside => 0x0038_a144,
                18.0..26.5 if inside => 0x0020_50b8,
                _ => 0x0026_1f1d,
            }
        })
        .collect();
    draw(hwnd, (around.x, around.y), around.width, &pixels);
}

/// Draws `pixels`, rows of `width`, in the window from `at`.
fn draw(hwnd: HWND, at: (i32, i32), width: i32, pixels: &[u32]) {
    let height = pixels.len() as i32 / width;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a window of this test's; the pixels outlive the call that
    // reads them, and are as many as `info` says.
    unsafe {
        let dc = GetDC(Some(hwnd));
        SetDIBitsToDevice(
            dc,
            at.0,
            at.1,
            width as u32,
            height as u32,
            0,
            0,
            0,
            height as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(Some(hwnd), dc);
    }
}

/// The Runeshape page of a 4K screenshot (`fixtures/rune_page`), at half its
/// size, as a 1080p screen shows it: its width, and its pixels.
fn rune_page() -> (i32, Vec<u32>) {
    let png = include_bytes!("../../../fixtures/rune_page/ten-4k.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&png[..]))
        .read_info()
        .unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    let (width, height) = (info.width as usize, info.height as usize);
    let at = |x: usize, y: usize, c: usize| u32::from(rgb[(y * width + x) * 3 + c]);
    let mut half = Vec::new();
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let mix =
                |c| (at(x, y, c) + at(x + 1, y, c) + at(x, y + 1, c) + at(x + 1, y + 1, c)) / 4;
            half.push((mix(0) << 16) | (mix(1) << 8) | mix(2));
        }
    }
    (width as i32 / 2, half)
}

/// A monitor's work area other than the main one's, if there is one; else the main one's.
fn side_monitor() -> RECT {
    unsafe extern "system" fn each(
        m: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `data` is the vector below; `info` has its size set.
        unsafe {
            if GetMonitorInfoW(m, &mut info).as_bool() {
                (*(data.0 as *mut Vec<(RECT, bool)>)).push((info.rcWork, info.dwFlags & 1 != 0));
            }
        }
        true.into()
    }
    let mut all: Vec<(RECT, bool)> = Vec::new();
    // SAFETY: the callback runs only during the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut all as isize)) };
    all.iter()
        .find(|(_, primary)| !primary)
        .or_else(|| all.first())
        .map(|(r, _)| *r)
        .expect("a monitor")
}

/// A child process killed when dropped.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The stand-in sites on a free port: their address.
fn mock_sites() -> (Killed, String) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = Command::new("python")
        .arg(repo().join("scripts/mock_sites.py"))
        .args(["--port", &port.to_string(), "--scenario", "varied"])
        .spawn()
        .expect("python runs scripts/mock_sites.py");
    let started = Instant::now();
    // A minute: Python's first start on one of GitHub's Windows machines took
    // 19 seconds (PRs 365 and 366, 2026-12-27, failed at 15 with the sites up
    // two seconds later). It is no part of what is tested, and a script that
    // doesn't start at all still fails here.
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the stand-in sites never answered"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    (Killed(child), format!("http://127.0.0.1:{port}"))
}

/// The overlay with this scratch folder's config and cache (its log in
/// `<cache>/logs`), every site it knows replaced by the stand-ins at `url`:
/// no test reaches a live server (rule 9).
fn overlay(dir: &Path, url: &str) -> Killed {
    let mut command = Command::new(env!("CARGO_BIN_EXE_poe2-pricer"));
    command
        .arg("--config")
        .arg(dir.join("config.toml"))
        .arg("--cache-dir")
        .arg(dir.join("cache"))
        .env("POE2_PRICER_LOG", "info,poe2_pricer=debug")
        .env("POE2_PRICER_TRADE_URL", url)
        .env("POE2_PRICER_NINJA_URL", url)
        .env("POE2_PRICER_GITHUB_URL", url)
        // With no PoB copy yet the overlay fetches one at its start: the
        // stand-in has none, so it goes without.
        .env("POE2_PRICER_POB_RAW_URL", url)
        // The loot filter: made from the stand-ins, written to the
        // scratch folder, and reloaded by a scratch game log. Never
        // the player's own filter or log.
        .env("POE2_PRICER_NEVERSINK_URL", format!("{url}/neversink/"))
        .env("POE2_PRICER_FILTER_DIR", dir.join("filter"))
        .env("POE2_PRICER_CLIENT_LOG", client_log(dir));
    Killed(command.spawn().expect("the overlay starts"))
}

/// The stand-in game's `Client.txt`.
fn client_log(dir: &Path) -> PathBuf {
    dir.join("Client.txt")
}

fn log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("cache/logs/poe2-pricer.log")).unwrap_or_default()
}

/// Waits until the log holds `text` `n` times; whether it did.
fn wait_log(dir: &Path, text: &str, n: usize, within: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < within {
        if log(dir).matches(text).count() >= n {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

fn wait_for(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < within {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

#[test]
#[ignore = "presses keys and moves the foreground (Windows; CI runs it)"]
fn the_overlay_against_a_stand_in_game() {
    // SAFETY: a plain query.
    let game_open = unsafe { FindWindowW(PCWSTR::null(), w!("Path of Exile 2")) }.is_ok();
    assert!(
        !game_open,
        "Path of Exile 2 is open: close it first (this test presses keys)"
    );
    // Window rects and the screen capture in real pixels, as the overlay
    // (per-monitor aware) sees them, not scaled for a DPI-unaware test.
    // SAFETY: a plain process setting, made before any window.
    let _ = unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    let area = side_monitor();
    open_windows(area);
    let (_mock, url) = mock_sites();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(
        d.join("config.toml"),
        format!(
            "contact_email = \"tester@example.com\"\nleague = \"Standard\"\nhotkey = \"{HOTKEY}\"\n\
             window_title = \"{GAME_TITLE}\"\nrestore_clipboard = true\nmenu_button = true\n\
             game_look = false\ngame_dir = {:?}\npanel_x = {}\npanel_y = {}\nmenu_x = {}\nmenu_y = {}\n",
            d.join("no-game").display().to_string(),
            area.left + 700,
            area.top + 40,
            area.left + 20,
            area.top + 20,
        ),
    )
    .unwrap();
    // The loot filter on, for its reload in step 8b. The log exists from
    // the start: the overlay reads only what is added to it after.
    std::fs::write(d.join("loot_filter.json"), r#"{"enabled": true}"#).unwrap();
    std::fs::create_dir_all(d.join("filter")).unwrap();
    std::fs::write(client_log(d), "").unwrap();
    let app = overlay(d, &url);
    let pid = app.0.id();
    assert!(
        wait_log(d, "Orbglass is running", 1, Duration::from_secs(30)),
        "the overlay didn't start: {}",
        log(d)
    );
    assert!(
        log(d).contains(&format!("Hotkey {HOTKEY} is ready")),
        "{}",
        log(d)
    );

    let mut failed: Vec<String> = Vec::new();
    let mut check = |ok: bool, what: String| {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failed.push(what);
        }
    };
    let game = window(0);
    let other = window(1);

    // 1. The hotkey over the game: one copy, priced, the clipboard put back,
    //    the game still in front.
    *ITEM.lock().unwrap() = Some(RARE.to_owned());
    let before = (
        "before the check: some text".to_owned(),
        vec![1u8, 2, 3, 250, 0, 7],
    );
    set_clipboard(None, &before.0, Some(&before.1));
    check(bring(game), "the stand-in game came to the front".into());
    let pressed = Instant::now();
    press_hotkey();
    let captured = wait_log(d, "captured", 1, Duration::from_secs(5));
    let took = pressed.elapsed();
    check(
        captured,
        format!("the hotkey copied the item ({took:?} to the log line)"),
    );
    check(
        took < Duration::from_millis(1500),
        format!("captured within 1.5 s: {took:?}"),
    );
    check(
        COPIES[0].load(Ordering::SeqCst) == 1,
        format!(
            "one Ctrl+Alt+C reached the game: {}",
            COPIES[0].load(Ordering::SeqCst)
        ),
    );
    std::thread::sleep(Duration::from_millis(500));
    let (text, own) = clipboard();
    check(
        text.as_deref() == Some(before.0.as_str())
            && own.as_deref().is_some_and(|b| b.starts_with(&before.1)),
        format!("the clipboard is back, text and the test's own format: {text:?}, {own:?}"),
    );
    let panel = wait_for(Duration::from_secs(10), || {
        windows_of(pid)
            .iter()
            .any(|(_, t, v)| t == "Orbglass" && *v)
    });
    check(panel, format!("the panel shows: {:?}", windows_of(pid)));
    // SAFETY: a plain query.
    check(
        unsafe { GetForegroundWindow() } == game,
        "the game kept the foreground".into(),
    );
    std::thread::sleep(Duration::from_secs(2));
    if let Some((h, ..)) = windows_of(pid)
        .into_iter()
        .find(|(_, t, v)| t == "Orbglass" && *v)
    {
        let n = colours(h);
        check(n > 20, format!("the panel draws ({n} colours)"));
        let frame = frame_of(h);
        check(
            frame == [0; 4],
            format!("the panel has no frame: {frame:?}"),
        );
    }
    let panels_before: Vec<isize> = windows_of(pid)
        .iter()
        .filter(|(_, t, v)| t == "Orbglass" && *v)
        .map(|(h, ..)| h.0 as isize)
        .collect();

    // 2. Again with the panel up, over another item: priced in the same panel.
    *ITEM.lock().unwrap() = Some(UNIQUE.to_owned());
    check(bring(game), "the game in front again".into());
    press_hotkey();
    check(
        wait_log(d, "The Eternal Spark", 1, Duration::from_secs(5)),
        "the hotkey with the panel up priced the new item".into(),
    );
    std::thread::sleep(Duration::from_millis(500));
    let panels_after: Vec<isize> = windows_of(pid)
        .iter()
        .filter(|(_, t, v)| t == "Orbglass" && *v)
        .map(|(h, ..)| h.0 as isize)
        .collect();
    check(
        panels_after == panels_before,
        format!("the same panel: {panels_before:?} then {panels_after:?}"),
    );

    // 3. Ctrl held through two presses of F6: two checks.
    let n = log(d).matches("captured").count();
    check(bring(game), "the game in front again".into());
    send(&[key(VK_CONTROL, false), key(VK_F6, false), key(VK_F6, true)]);
    std::thread::sleep(Duration::from_millis(900));
    send(&[key(VK_F6, false), key(VK_F6, true)]);
    std::thread::sleep(Duration::from_millis(900));
    send(&[key(VK_CONTROL, true)]);
    check(
        wait_log(d, "captured", n + 2, Duration::from_secs(5)),
        format!(
            "Ctrl held: two presses, two checks ({} more)",
            log(d).matches("captured").count() - n
        ),
    );

    // 4. Shift held through the copy: nothing sent, and it says so.
    let copies = COPIES[0].load(Ordering::SeqCst);
    check(bring(game), "the game in front again".into());
    send(&[
        key(VK_CONTROL, false),
        key(VK_F6, false),
        key(VK_SHIFT, false),
    ]);
    send(&[key(VK_F6, true), key(VK_CONTROL, true)]);
    std::thread::sleep(Duration::from_millis(800));
    send(&[key(VK_SHIFT, true)]);
    check(
        wait_log(d, "Shift or Win was still held", 1, Duration::from_secs(3)),
        "Shift held: the log says so".into(),
    );
    check(
        COPIES[0].load(Ordering::SeqCst) == copies,
        "Shift held: no copy keys sent".into(),
    );

    // 5. Another window in front: nothing sent to it.
    check(bring(other), "the other window in front".into());
    press_hotkey();
    check(
        wait_log(d, "hotkey ignored", 1, Duration::from_secs(3)),
        "another window in front: hotkey ignored".into(),
    );

    // 5b. One of the overlay's own windows in front (clicked, then forgotten):
    //     the hotkey with the pointer over the game brings the game back and
    //     prices (Ches, 2026-12-29). Not from another program, and not with
    //     the pointer over the overlay's window.
    let middle = |hwnd: HWND| {
        let mut r = RECT::default();
        // SAFETY: a valid out-pointer.
        unsafe { GetWindowRect(hwnd, &mut r) }.unwrap();
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    };
    let point_at = |hwnd: HWND| {
        let (x, y) = middle(hwnd);
        // SAFETY: plain calls.
        unsafe {
            SetCursorPos(x, y).unwrap();
            WindowFromPoint(POINT { x, y }) == hwnd
        }
    };
    check(point_at(game), "the pointer is over the game".into());
    let ignored = log(d).matches("hotkey ignored").count();
    press_hotkey();
    check(
        wait_log(d, "hotkey ignored", ignored + 1, Duration::from_secs(3)),
        "another program in front, the pointer over the game: hotkey ignored".into(),
    );
    // SAFETY: a plain query.
    check(
        unsafe { GetForegroundWindow() } == other,
        "the other program kept the foreground".into(),
    );
    let panel = windows_of(pid)
        .into_iter()
        .find(|(_, t, v)| t == "Orbglass" && *v)
        .map(|(h, ..)| h);
    check(panel.is_some(), "the panel is still up".into());
    if let Some(panel) = panel {
        let copies = COPIES[0].load(Ordering::SeqCst);
        check(bring(panel), "the panel in front".into());
        check(point_at(panel), "the pointer is over the panel".into());
        press_hotkey();
        check(
            wait_log(d, "hotkey ignored", ignored + 2, Duration::from_secs(3)),
            "the pointer over the panel: hotkey ignored".into(),
        );
        check(
            COPIES[0].load(Ordering::SeqCst) == copies,
            "the pointer over the panel: no copy keys sent".into(),
        );
        // Once with the keys let go at once, once with Ctrl held throughout.
        for (i, held) in [false, true].into_iter().enumerate() {
            let n = log(d).matches("captured").count();
            check(bring(panel), "the panel in front again".into());
            check(point_at(game), "the pointer is over the game".into());
            if held {
                send(&[key(VK_CONTROL, false), key(VK_F6, false), key(VK_F6, true)]);
            } else {
                press_hotkey();
            }
            let priced = wait_log(d, "captured", n + 1, Duration::from_secs(5));
            if held {
                send(&[key(VK_CONTROL, true)]);
            }
            check(
                priced,
                format!(
                    "the panel in front, the pointer over the game: priced (Ctrl held: {held})"
                ),
            );
            // SAFETY: a plain query.
            check(
                unsafe { GetForegroundWindow() } == game,
                "the game is back in front".into(),
            );
            check(
                log(d)
                    .lines()
                    .filter(|l| l.contains("the game brought back to the front"))
                    .nth(i)
                    .is_some_and(|l| l.contains("keyboard=true")),
                "the overlay saw the game take the keyboard before the copy".into(),
            );
            let sent = COPIES[0].load(Ordering::SeqCst) - copies;
            check(
                sent == i as u32 + 1,
                format!("one Ctrl+Alt+C a press: {sent} after {} presses", i + 1),
            );
        }
    }

    // 6. A switch to another window after the press, before the copy: the
    //    hotkey's own key is still held, so the overlay is waiting for it,
    //    and must look again at who is in front before it sends anything.
    //    (Until 2026-12-26 the switch came with the key already let go. That
    //    raced the overlay for the same millisecond: GitHub's machine lost it
    //    3 times in 4, with the copy sent before the switch.)
    let ignored = log(d).matches("hotkey ignored").count();
    check(bring(game), "the game in front again".into());
    send(&[key(VK_CONTROL, false), key(VK_F6, false)]);
    // SAFETY: a plain call. Allowed: this process sent the last input. (Not
    // `bring`, whose Alt tap would be one more key held in the copy's way.)
    unsafe {
        let _ = SetForegroundWindow(other);
    }
    let switched = wait_for(Duration::from_millis(500), || {
        // SAFETY: a plain query.
        unsafe { GetForegroundWindow() == other }
    });
    send(&[key(VK_F6, true), key(VK_CONTROL, true)]);
    check(switched, "switched while the hotkey was held".into());
    check(
        wait_log(d, "hotkey ignored", ignored + 1, Duration::from_secs(3)),
        "switched away before the copy: hotkey ignored".into(),
    );
    std::thread::sleep(Duration::from_millis(500));
    check(
        COPIES[1].load(Ordering::SeqCst) == 0,
        format!(
            "the other window never got the copy keys ({})",
            COPIES[1].load(Ordering::SeqCst)
        ),
    );

    // 7. Nothing under the cursor: the clipboard isn't touched (finding 19).
    *ITEM.lock().unwrap() = None;
    set_clipboard(None, &before.0, Some(&before.1));
    // SAFETY: a plain query.
    let sequence = unsafe { GetClipboardSequenceNumber() };
    check(bring(game), "the game in front again".into());
    // Counted from here: an earlier step's line must not end this wait early
    // (the next step would then copy while this press is still waiting).
    let nothing = log(d).matches("no item under the cursor").count();
    press_hotkey();
    check(
        wait_log(
            d,
            "no item under the cursor",
            nothing + 1,
            Duration::from_secs(4),
        ),
        "nothing copied: the log says so".into(),
    );
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: a plain query.
    let after = unsafe { GetClipboardSequenceNumber() };
    check(
        after == sequence,
        format!("nothing copied: the clipboard wasn't written ({sequence} -> {after})"),
    );

    // 8. The game copies an item by itself (the trade market's copy button):
    //    priced with no hotkey. The hotkey's own copies above weren't.
    check(
        !log(d).contains("copied in the game"),
        "the hotkey's copies weren't priced a second time".into(),
    );
    let copies = COPIES[0].load(Ordering::SeqCst);
    check(bring(game), "the game in front again".into());
    set_clipboard(Some(game), RARE, None);
    check(
        wait_log(d, "copied in the game", 1, Duration::from_secs(3)),
        "an item the game copied by itself was priced".into(),
    );
    check(
        COPIES[0].load(Ordering::SeqCst) == copies,
        "no keys sent for it".into(),
    );
    set_clipboard(Some(game), "a line from the chat", None);
    check(bring(other), "the other window in front".into());
    set_clipboard(Some(other), UNIQUE, None);
    std::thread::sleep(Duration::from_millis(800));
    check(
        log(d).matches("copied in the game").count() == 1,
        "chat text, and an item copied in another program, weren't priced".into(),
    );

    // 8b. A loading screen ends with a filter waiting to be reloaded: the
    //     overlay borrows the clipboard for the chat line, then puts back
    //     what was there. When that was an item (the last one the player
    //     copied), putting it back looked like a new copy, and its price
    //     window opened again in the new zone (Ches, 2026-12-21).
    check(
        wait_log(d, "stackables", 1, Duration::from_secs(30)),
        "the loot filter was written".into(),
    );
    check(bring(game), "the game in front again".into());
    set_clipboard(Some(game), UNIQUE, None);
    check(
        wait_log(d, "copied in the game", 2, Duration::from_secs(3)),
        "the item copied before the zone change was priced once".into(),
    );
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(client_log(d))
            .unwrap();
        writeln!(
            file,
            "2026/12/12 18:36:04 348804000 2caa1679 [INFO Client 26404] [LOADING SCREEN] \
             (Clearfell Encampment) Duration = 4.1637 seconds"
        )
        .unwrap();
    }
    check(
        wait_log(
            d,
            "told to reload the loot filter",
            1,
            Duration::from_secs(8),
        ),
        "the filter was reloaded after the loading screen".into(),
    );
    // Several of the clipboard watcher's looks (150 ms apart).
    std::thread::sleep(Duration::from_millis(1000));
    let (text, _) = clipboard();
    check(
        text.as_deref() == Some(UNIQUE),
        format!("the item is back on the clipboard: {text:?}"),
    );
    let priced = log(d).matches("copied in the game").count();
    check(
        priced == 2,
        format!("the item put back wasn't priced again ({priced} priced, 2 expected)"),
    );
    // The watcher still works after it: a real copy is priced.
    set_clipboard(Some(game), RARE, None);
    check(
        wait_log(d, "copied in the game", priced + 1, Duration::from_secs(3)),
        "an item copied after the reload was priced".into(),
    );

    // 9. The menu button: over the game, gone behind another program (egui
    // closes its window, so "hidden" is no visible button window).
    let button = |visible: bool| {
        windows_of(pid)
            .iter()
            .any(|(_, t, v)| t == "Orbglass menu button" && *v)
            == visible
    };
    check(bring(game), "the game in front again".into());
    check(
        wait_for(Duration::from_secs(3), || button(true)),
        "the menu button shows over the game".into(),
    );
    check(bring(other), "the other window in front".into());
    let hid = Instant::now();
    let gone = wait_for(Duration::from_secs(2), || button(false));
    check(gone, format!("the menu button hid ({:?})", hid.elapsed()));
    check(
        hid.elapsed() < Duration::from_millis(600),
        format!("within a moment: {:?}", hid.elapsed()),
    );
    check(bring(game), "the game in front again".into());
    check(
        wait_for(Duration::from_secs(2), || button(true)),
        "the menu button back over the game".into(),
    );

    // 9b. Its tip. It was drawn inside the button's own window, so nearly
    // all of it was cut off (Ches, 2026-12-27).
    let shown = |title: &str| {
        let (h, ..) = windows_of(pid)
            .into_iter()
            .find(|(_, t, v)| t == title && *v)?;
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r) }.ok()?;
        Some((h, r))
    };
    // Windows shows a new window at a size and place of its own choosing for
    // an instant, before winit gives it its own: measured then (2 times in 40
    // on GitHub), the pointer below went to the middle of that one, beside
    // the button. winit gives it its size first and its place after that, so
    // one with its own size may still be about to move: it has to stay where
    // it is for a moment too.
    check(
        wait_for(Duration::from_secs(2), || {
            let Some((_, was)) = shown("Orbglass menu button") else {
                return false;
            };
            std::thread::sleep(Duration::from_millis(100));
            was.right - was.left < 200
                && shown("Orbglass menu button").is_some_and(|(_, b)| b == was)
        }),
        "the menu button has its own size".into(),
    );
    if let Some((button, b)) = shown("Orbglass menu button") {
        let frame = frame_of(button);
        check(
            frame == [0; 4],
            format!("the menu button has no frame: {frame:?}"),
        );
        // Two moves: a pointer put down on a window tells it nothing until
        // it moves over it.
        let (x, y) = ((b.left + b.right) / 2, (b.top + b.bottom) / 2);
        unsafe { SetCursorPos(x - 3, y) }.unwrap();
        std::thread::sleep(Duration::from_millis(100));
        unsafe { SetCursorPos(x, y) }.unwrap();
        let up = wait_for(Duration::from_secs(3), || shown("Orbglass tip").is_some());
        let now = shown("Orbglass menu button").map(|(_, b)| b);
        check(
            up,
            format!("the menu button's tip shows (pointer at {x}, {y}; button {now:?})"),
        );
        std::thread::sleep(Duration::from_millis(300));
        if let Some((h, t)) = shown("Orbglass tip") {
            check(
                t.right - t.left > 3 * (b.right - b.left),
                format!("the tip is wider than its button: {t:?}, {b:?}"),
            );
            check(
                t.left >= b.right || t.right <= b.left,
                format!("the tip is beside its button: {t:?}, {b:?}"),
            );
            let n = colours(h);
            check(n > 5, format!("the tip draws ({n} colours)"));
        }
        check(
            unsafe { GetForegroundWindow() } == game,
            "the game keeps the foreground under the tip".into(),
        );
        unsafe { SetCursorPos(x, b.bottom + 200) }.unwrap();
        check(
            wait_for(Duration::from_secs(2), || shown("Orbglass tip").is_none()),
            "the tip goes when the pointer leaves".into(),
        );
    }
    drop(app);

    // 10. A first start: no config, so the Settings open (and draw).
    let fresh = tempfile::tempdir().unwrap();
    let first = overlay(fresh.path(), &url);
    let settings = wait_for(Duration::from_secs(20), || {
        windows_of(first.0.id())
            .iter()
            .any(|(_, t, v)| t == "Settings" && *v)
    });
    check(
        settings,
        format!(
            "a first start opens the Settings: {:?}",
            windows_of(first.0.id())
        ),
    );
    std::thread::sleep(Duration::from_secs(2));
    if let Some((h, ..)) = windows_of(first.0.id())
        .into_iter()
        .find(|(_, t, v)| t == "Settings" && *v)
    {
        let n = colours(h);
        check(n > 20, format!("the Settings draw ({n} colours)"));
        let frame = frame_of(h);
        check(
            frame == [0; 4],
            format!("the Settings have no frame: {frame:?}"),
        );
    }
    drop(first);

    // 11. A skill's cooldown ends (Ches, 2026-12-28). An overlay of its own:
    // the first one's price window could lie over the bar.
    let flash = tempfile::tempdir().unwrap();
    let f = flash.path();
    std::fs::write(
        f.join("config.toml"),
        format!(
            "contact_email = \"tester@example.com\"\nleague = \"Standard\"\n\
             window_title = \"{GAME_TITLE}\"\nmenu_button = false\nboss_timer_button = false\n\
             game_look = false\ngame_dir = {:?}\nskill_flash = true\n\
             skill_flash_life_bar = false\n",
            f.join("no-game").display().to_string(),
        ),
    )
    .unwrap();
    std::fs::write(client_log(f), "").unwrap();
    let app = overlay(f, &url);
    let pid = app.0.id();
    check(
        wait_log(f, "Orbglass is running", 1, Duration::from_secs(30)),
        "the overlay for the skill bar started".into(),
    );
    // Big enough for icons with something on them.
    // SAFETY: this test's own window; then a plain call.
    unsafe {
        SetWindowPos(
            game,
            None,
            area.left,
            area.top,
            900.min(area.right - area.left),
            700.min(area.bottom - area.top),
            SWP_NOZORDER,
        )
        .unwrap();
        SetCursorPos(area.left + 200, area.top + 200).unwrap();
    }
    check(bring(game), "the game in front again".into());
    let flashing = || {
        windows_of(pid)
            .into_iter()
            .find(|(_, t, v)| t == "Orbglass skill ready" && *v)
            .map(|(h, ..)| h)
    };
    // Draws the bar for `lasts`, the hand of the first skill's clock going
    // from `from` to `to`; the flash's window, if one came up.
    let play = |lasts: Duration, from: f64, to: f64| {
        let started = Instant::now();
        let mut up = None;
        while started.elapsed() < lasts {
            let t = started.elapsed().as_secs_f64() / lasts.as_secs_f64();
            draw_bar(game, from + (to - from) * t);
            up = up.or_else(flashing);
            std::thread::sleep(Duration::from_millis(30));
        }
        up
    };
    // Its look is learnt first: a second as it is, and one to spare, after
    // the up to a second it takes the overlay to begin looking.
    check(
        play(Duration::from_secs(4), 1.0, 1.0).is_none(),
        "a skill that is ready doesn't flash".into(),
    );
    check(
        play(Duration::from_millis(2500), 0.0, 0.9).is_none(),
        "nor does one still on cooldown".into(),
    );
    // Then it ends.
    let started = Instant::now();
    let mut up = None;
    while up.is_none() && started.elapsed() < Duration::from_secs(3) {
        draw_bar(game, 1.0);
        up = flashing();
        std::thread::sleep(Duration::from_millis(20));
    }
    check(
        up.is_some(),
        format!("a skill just ready flashes ({:?})", started.elapsed()),
    );
    // Round the flash's window and in its clear half, with the flash up.
    let mut clear = None;
    if let Some(up) = up {
        // Past its first frames, before it fades.
        std::thread::sleep(Duration::from_millis(150));
        let mut r = RECT::default();
        // SAFETY: valid out-pointers and plain queries.
        let (front, under) = unsafe {
            let _ = GetWindowRect(up, &mut r);
            let icon = POINT {
                x: r.left + 30,
                y: r.top + 30,
            };
            (GetForegroundWindow(), WindowFromPoint(icon))
        };
        // One skill flashes, at the left of a window with room for four: its
        // right half is clear, so nothing may show there or just outside it.
        // Windows drew a grey outline and a shadow (Ches, 2026-12-29).
        let half = RECT {
            left: (r.left + r.right) / 2,
            top: r.top - 12,
            right: r.right + 12,
            bottom: r.bottom + 12,
        };
        clear = Some((half, screen_in(half)));
        let frame = frame_of(up);
        check(
            frame == [0; 4],
            format!("the flash has no frame: {frame:?}"),
        );
        let n = colours(up);
        let near = |a: i32, b: i32| (0..60).contains(&(a - b));
        check(
            near(r.left, area.left + 200) && near(r.top, area.top + 200),
            format!("the flash is beside the cursor: {r:?}"),
        );
        check(n > 20, format!("the flash draws ({n} colours)"));
        check(front == game, "the game keeps the foreground".into());
        check(under != up, "a click there goes through the flash".into());
    }
    // It stays a few seconds, beside the cursor (Ches, 2026-12-28).
    play(Duration::from_secs(2), 1.0, 1.0);
    // SAFETY: a plain call.
    unsafe { SetCursorPos(area.left + 420, area.top + 260).unwrap() };
    std::thread::sleep(Duration::from_millis(300));
    let at = flashing().map(|up| {
        let mut r = RECT::default();
        // SAFETY: a valid out-pointer.
        _ = unsafe { GetWindowRect(up, &mut r) };
        (r.left - area.left - 420, r.top - area.top - 260)
    });
    check(
        at.is_some_and(|(x, y)| (0..60).contains(&x) && (0..60).contains(&y)),
        format!("it stays and follows the cursor: {at:?}"),
    );
    check(
        wait_for(Duration::from_secs(6), || {
            draw_bar(game, 1.0);
            flashing().is_none()
        }),
        "the flash goes by itself".into(),
    );
    if let Some((half, with)) = clear {
        // A moment for the screen to be drawn without it.
        std::thread::sleep(Duration::from_millis(200));
        let n = changed(&with, &screen_in(half));
        check(
            n == 0,
            format!("nothing is drawn round the flash ({n} pixels were)"),
        );
    }
    check(
        play(Duration::from_secs(2), 1.0, 1.0).is_none(),
        "and comes only once".into(),
    );
    // The next one goes as soon as the skill is used.
    play(Duration::from_millis(1500), 0.0, 0.9);
    check(
        wait_for(Duration::from_secs(2), || {
            draw_bar(game, 1.0);
            flashing().is_some()
        }),
        "the next cooldown's end flashes too".into(),
    );
    let used = Instant::now();
    let gone = wait_for(Duration::from_secs(3), || {
        draw_bar(game, 0.0);
        flashing().is_none()
    });
    check(
        gone && used.elapsed() < Duration::from_millis(1500),
        format!("it goes when the skill is used ({:?})", used.elapsed()),
    );
    drop(app);

    // 11b. The same on the character's life bar (Ches, 2026-12-29).
    let riding = tempfile::tempdir().unwrap();
    let b = riding.path();
    std::fs::write(
        b.join("config.toml"),
        format!(
            "contact_email = \"tester@example.com\"\nleague = \"Standard\"\n\
             window_title = \"{GAME_TITLE}\"\nmenu_button = false\nboss_timer_button = false\n\
             game_look = false\ngame_dir = {:?}\nskill_flash = true\n",
            b.join("no-game").display().to_string(),
        ),
    )
    .unwrap();
    std::fs::write(client_log(b), "").unwrap();
    let app = overlay(b, &url);
    let pid = app.0.id();
    check(
        wait_log(b, "Orbglass is running", 1, Duration::from_secs(30)),
        "the overlay for the life bar started".into(),
    );
    check(bring(game), "the game in front once more".into());
    // The icons' window: its middle, from the bar's, and its bottom from the
    // bar's top.
    let on_bar = || {
        let (h, ..) = windows_of(pid)
            .into_iter()
            .find(|(_, t, v)| t == "Orbglass ready skills" && *v)?;
        let (mut w, mut inside) = (RECT::default(), RECT::default());
        let mut corner = POINT::default();
        // SAFETY: valid out-pointers and plain queries.
        unsafe {
            GetWindowRect(h, &mut w).ok()?;
            GetClientRect(game, &mut inside).ok()?;
            ClientToScreen(game, &mut corner).ok().ok()?;
        }
        let bar = pricer_core::life_bar::usual(inside.right, inside.bottom);
        Some((
            (w.left + w.right) / 2 - corner.x - bar.x - bar.width / 2,
            w.bottom - corner.y - bar.y,
        ))
    };
    let ready = wait_for(Duration::from_secs(8), || {
        draw_bar(game, 1.0);
        draw_life_bar(game, Some(0));
        on_bar().is_some()
    });
    let at = on_bar();
    check(
        ready && at.is_some_and(|(x, y)| x.abs() <= 2 && (-3..=6).contains(&y)),
        format!("a ready skill sits on the life bar: {at:?}"),
    );
    let mut at = None;
    let followed = wait_for(Duration::from_secs(2), || {
        draw_bar(game, 1.0);
        draw_life_bar(game, Some(30));
        at = on_bar();
        at.is_some_and(|(x, _)| (28..=32).contains(&x))
    });
    check(followed, format!("it goes along with the bar: {at:?}"));
    // The inventory opens and closes: the bar goes left and back with it.
    let side = |view| {
        let mut inside = RECT::default();
        // SAFETY: a window of this test's and a valid out-pointer.
        unsafe { GetClientRect(game, &mut inside) }.unwrap();
        let home = |view| pricer_core::life_bar::home(inside.right, inside.bottom, view).x;
        home(view) - home(View::Middle)
    };
    for view in [View::Left, View::Middle] {
        let mut at = None;
        let moved = wait_for(Duration::from_secs(3), || {
            draw_bar(game, 1.0);
            for other in [View::Left, View::Middle] {
                draw_life_bar_in(game, other, (other == view).then_some(0));
            }
            at = on_bar();
            at.is_some_and(|(x, _)| (x - side(view)).abs() <= 2)
        });
        check(
            moved,
            format!("it goes along with a panel ({view:?}): {at:?}"),
        );
    }
    // The bar covered, or turned off in the game's options.
    check(
        wait_for(Duration::from_secs(5), || {
            draw_bar(game, 1.0);
            draw_life_bar(game, None);
            on_bar().is_none()
        }),
        "without the bar there are no icons".into(),
    );
    check(
        wait_for(Duration::from_secs(2), || {
            draw_bar(game, 1.0);
            draw_life_bar(game, Some(0));
            on_bar().is_some()
        }),
        "they come back with it".into(),
    );
    drop(app);

    // 12. The Runeshape Combinations page opens (Ches, 2026-12-29), in a game
    // as tall as a 1080p screen: its lower part is off this one.
    let runes = tempfile::tempdir().unwrap();
    let r = runes.path();
    std::fs::write(
        r.join("config.toml"),
        format!(
            "contact_email = \"tester@example.com\"\nleague = \"Standard\"\n\
             window_title = \"{GAME_TITLE}\"\nmenu_button = false\nboss_timer_button = false\n\
             game_look = false\ngame_dir = {:?}\nrune_page = true\n",
            r.join("no-game").display().to_string(),
        ),
    )
    .unwrap();
    std::fs::write(client_log(r), "").unwrap();
    let app = overlay(r, &url);
    let pid = app.0.id();
    check(
        wait_log(r, "Orbglass is running", 1, Duration::from_secs(30)),
        "the overlay for the Runeshape page started".into(),
    );
    let [left, top, right, bottom] = frame_of(game);
    // SAFETY: this test's own window.
    unsafe {
        SetWindowPos(
            game,
            None,
            area.left,
            area.top,
            900 + left + right,
            1080 + top + bottom,
            SWP_NOZORDER,
        )
        .unwrap();
    }
    let inside = {
        let mut inside = RECT::default();
        // SAFETY: a valid out-pointer.
        unsafe { GetClientRect(game, &mut inside).unwrap() };
        inside.bottom
    };
    check(inside == 1080, format!("the game is 1080 high: {inside}"));
    check(bring(game), "the game in front for the page".into());
    let prices = || {
        windows_of(pid)
            .into_iter()
            .find(|(_, t, v)| t == "Orbglass reward prices" && *v)
            .map(|(h, ..)| h)
    };
    std::thread::sleep(Duration::from_secs(2));
    check(prices().is_none(), "no page, no prices".into());
    let (width, page) = rune_page();
    draw(game, (0, 0), width, &page);
    let opened = Instant::now();
    check(
        wait_for(Duration::from_secs(10), || prices().is_some()),
        format!("the page's prices come up ({:?})", opened.elapsed()),
    );
    check(
        wait_log(r, "Some(\"Rain of Blades\")", 1, Duration::from_secs(1)),
        "its rewards were read".into(),
    );
    // The gems are looked up one by one, at once from the stand-in.
    std::thread::sleep(Duration::from_secs(8));
    if let Some(up) = prices() {
        let mut at = RECT::default();
        // SAFETY: a valid out-pointer and plain queries.
        let (front, under) = unsafe {
            let _ = GetWindowRect(up, &mut at);
            let on = POINT {
                x: (at.left + at.right) / 2,
                y: at.top + 40,
            };
            (GetForegroundWindow(), WindowFromPoint(on))
        };
        // Right of the rows, which end at 543 there.
        let x = at.left - area.left - left;
        check(
            (543..560).contains(&x) && at.top > area.top + top,
            format!("the prices are beside the rows: {at:?}"),
        );
        let n = colours(up);
        check(n > 20, format!("the prices draw ({n} colours)"));
        check(front == game, "the game keeps the foreground".into());
        check(under != up, "a click there goes through the prices".into());
        // Clear round its boxes, so an outline of Windows' would show.
        let frame = frame_of(up);
        check(
            frame == [0; 4],
            format!("the prices have no frame: {frame:?}"),
        );
    }
    // Closed.
    let blank = vec![0; page.len()];
    draw(game, (0, 0), width, &blank);
    let closed = Instant::now();
    let gone = wait_for(Duration::from_secs(3), || prices().is_none());
    check(
        gone && closed.elapsed() < Duration::from_millis(1500),
        format!("they go with the page ({:?})", closed.elapsed()),
    );
    drop(app);

    assert!(
        failed.is_empty(),
        "failed: {failed:#?}\n\nthe overlay's log:\n{}",
        log(d)
    );
}
