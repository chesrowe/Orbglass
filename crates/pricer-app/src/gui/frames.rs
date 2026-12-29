//! Each frame of a monitor as Windows puts it on the screen, for what has to
//! keep up with the game (the skills on the life bar).
//!
//! An ordinary picture of the screen (`recap::screen`) takes 31 ms while the
//! game runs, on Ches's PC (2026-12-29): some 20 looks a second, on a screen
//! that shows 144, and each is old by the time it is there. Windows' Desktop
//! Duplication, which screen recorders use, hands over a frame as it is shown,
//! and only the small part asked for leaves the graphics card.
//!
//! It is still only a picture of the screen, made by Windows: nothing is
//! hooked into the game or read from it. It doesn't work everywhere (a
//! turned screen, some remote desktops), so whoever uses it needs the
//! ordinary picture to fall back on.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_FLAG_DO_NOT_WAIT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_ERROR_WAS_STILL_DRAWING, DXGI_OUTDUPL_FRAME_INFO, IDXGIDevice, IDXGIFactory1,
    IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::{Interface, Result};

use super::win::Area;
use crate::recap::Picture;

/// How often it is asked whether the graphics card has copied a frame's part.
const COPIED_ASKS: Duration = Duration::from_micros(500);
/// How long it has for that: far more than it needs with a game running.
const COPIED_WITHIN: Duration = Duration::from_millis(200);

/// The frames of one monitor. It costs a little as long as it is there, so it
/// is let go when nothing is looked for.
pub struct Frames {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    frames: IDXGIOutputDuplication,
    monitor: Area,
    /// Where a frame's part is copied to, to be read; as big as that part.
    copy: Option<(ID3D11Texture2D, (u32, u32))>,
    /// How many frames the monitor has shown so far, looked at or not.
    pub shown: u64,
}

/// Part of a frame, readable until this is dropped.
pub struct Shot<'a> {
    context: &'a ID3D11DeviceContext,
    copy: &'a ID3D11Texture2D,
    pixels: D3D11_MAPPED_SUBRESOURCE,
    /// Which part of the desktop it is.
    pub part: Area,
    /// When Windows showed it, by its performance counter.
    pub shown: i64,
    /// How long the graphics card took to hand it over.
    pub copied_in: Duration,
}

impl Frames {
    /// Of the monitor that has this point.
    pub fn at(x: i32, y: i32) -> Result<Frames> {
        // SAFETY: plain calls into Direct3D, each result checked; what they
        // make is let go by its own type.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for a in 0.. {
                // Past the last one this is the error returned.
                let adapter = factory.EnumAdapters1(a)?;
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else {
                        break;
                    };
                    let desc = output.GetDesc()?;
                    let r = desc.DesktopCoordinates;
                    let monitor = Area {
                        left: r.left,
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    };
                    if !holds(monitor, x, y) {
                        continue;
                    }
                    // A turned screen's frames come unturned.
                    if ![DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED]
                        .contains(&desc.Rotation)
                    {
                        return Err(DXGI_ERROR_UNSUPPORTED.into());
                    }
                    // Frames are only given to the card the monitor is on.
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_FLAG(0),
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                    let (Some(device), Some(context)) = (device, context) else {
                        return Err(DXGI_ERROR_UNSUPPORTED.into());
                    };
                    // The game keeps the card busy all the time, and a copy
                    // that queued up behind its work came some 10 ms late.
                    // It is a tiny one, so it may go first. (Refused, it
                    // only takes longer.)
                    if let Err(e) = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7) {
                        tracing::debug!(error = %e, "the frames' copies wait their turn");
                    }
                    let frames = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                    return Ok(Frames {
                        device,
                        context,
                        frames,
                        monitor,
                        copy: None,
                        shown: 0,
                    });
                }
            }
        }
        Err(DXGI_ERROR_NOT_FOUND.into())
    }

    /// Whether this point is on its monitor.
    pub fn has(&self, x: i32, y: i32) -> bool {
        holds(self.monitor, x, y)
    }

    /// The next frame's `part` of the desktop, or as much of it as is on this
    /// monitor; none if the screen shows nothing new within `wait`. After an
    /// error (another resolution, the lock screen) it has to be made anew.
    pub fn next(&mut self, part: Area, wait: Duration) -> Result<Option<Shot<'_>>> {
        let m = self.monitor;
        let part = Area {
            left: part.left.clamp(m.left, m.right),
            top: part.top.clamp(m.top, m.bottom),
            right: part.right.clamp(m.left, m.right),
            bottom: part.bottom.clamp(m.top, m.bottom),
        };
        let (width, height) = (part.right - part.left, part.bottom - part.top);
        if width <= 0 || height <= 0 {
            return Ok(None);
        }
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut frame: Option<IDXGIResource> = None;
        // SAFETY: valid out-pointers; the frame is given back below, whatever
        // became of the copy, and only the copy is read afterwards.
        unsafe {
            match self
                .frames
                .AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut frame)
            {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                other => other?,
            }
            self.shown += u64::from(info.AccumulatedFrames);
            // Zero: only the mouse has moved.
            let new = info.LastPresentTime != 0;
            let copied = match &frame {
                Some(frame) if new => self.take(frame, part, (width as u32, height as u32)),
                _ => Ok(()),
            };
            drop(frame);
            self.frames.ReleaseFrame()?;
            copied?;
            let Some((copy, _)) = self.copy.as_ref().filter(|_| new) else {
                return Ok(None);
            };
            // Asked again and again with a sleep between: left to wait by
            // itself, `Map` keeps a processor core busy all the while (0.83
            // of one on Ches's PC, 2026-12-29).
            let mut pixels = D3D11_MAPPED_SUBRESOURCE::default();
            let asked = Instant::now();
            let no_wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
            // Sent off now, not whenever there is more to do.
            self.context.Flush();
            loop {
                match self
                    .context
                    .Map(copy, 0, D3D11_MAP_READ, no_wait, Some(&mut pixels))
                {
                    Err(e)
                        if e.code() == DXGI_ERROR_WAS_STILL_DRAWING
                            && asked.elapsed() < COPIED_WITHIN =>
                    {
                        std::thread::sleep(COPIED_ASKS);
                    }
                    other => break other?,
                }
            }
            Ok(Some(Shot {
                context: &self.context,
                copy,
                pixels,
                part,
                shown: info.LastPresentTime,
                copied_in: asked.elapsed(),
            }))
        }
    }

    /// Counts the frames shown since the last call, and reads none of them:
    /// how fast the game runs while it is left alone.
    pub fn count(&mut self) -> Result<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut frame: Option<IDXGIResource> = None;
        // SAFETY: valid out-pointers; the frame is given back at once.
        unsafe {
            match self.frames.AcquireNextFrame(0, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
                other => other?,
            }
            drop(frame);
            self.frames.ReleaseFrame()?;
        }
        self.shown += u64::from(info.AccumulatedFrames);
        Ok(())
    }

    /// Copies `part` of a frame to where it can be read.
    fn take(&mut self, frame: &IDXGIResource, part: Area, size: (u32, u32)) -> Result<()> {
        let frame: ID3D11Texture2D = frame.cast()?;
        if self.copy.as_ref().is_none_or(|(_, was)| *was != size) {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: a valid out-pointer.
            unsafe { frame.GetDesc(&mut desc) };
            // [`Shot::cut`] reads it as that. Windows hands frames over so
            // with HDR on too.
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(DXGI_ERROR_UNSUPPORTED.into());
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut copy = None;
            // SAFETY: a whole description and a valid out-pointer.
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut copy)) }?;
            self.copy = copy.map(|copy| (copy, size));
        }
        let Some((copy, _)) = &self.copy else {
            return Err(DXGI_ERROR_UNSUPPORTED.into());
        };
        let left = (part.left - self.monitor.left) as u32;
        let top = (part.top - self.monitor.top) as u32;
        let from = D3D11_BOX {
            left,
            top,
            front: 0,
            right: left + size.0,
            bottom: top + size.1,
            back: 1,
        };
        // SAFETY: both textures live; the box is inside the monitor's frame,
        // as `part` was cut to it, and as big as the copy.
        unsafe {
            self.context
                .CopySubresourceRegion(copy, 0, 0, 0, 0, &frame, 0, Some(&from));
        }
        Ok(())
    }
}

impl Shot<'_> {
    /// A part of it, by its place on the desktop. What it doesn't have is
    /// black.
    pub fn cut(&self, at: Area) -> Option<Picture> {
        let (width, height) = (at.right - at.left, at.bottom - at.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let mut rgba = [0, 0, 0, 255].repeat((width * height) as usize);
        let (left, right) = (at.left.max(self.part.left), at.right.min(self.part.right));
        let (top, bottom) = (at.top.max(self.part.top), at.bottom.min(self.part.bottom));
        let columns = (right - left).max(0) as usize;
        for y in top..bottom {
            let row = (y - self.part.top) as usize * self.pixels.RowPitch as usize;
            let first = row + (left.max(self.part.left) - self.part.left) as usize * 4;
            if columns == 0 {
                break;
            }
            // SAFETY: mapped until `self` is dropped, in rows of `RowPitch`
            // bytes; `y` and the columns are inside of `part`, which it holds.
            let from = unsafe {
                std::slice::from_raw_parts(self.pixels.pData.cast::<u8>().add(first), columns * 4)
            };
            let to = (((y - at.top) * width + left - at.left) * 4) as usize;
            let to = &mut rgba[to..to + columns * 4];
            for (to, from) in to
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<4>().0)
            {
                *to = [from[2], from[1], from[0], 255];
            }
        }
        Some(Picture {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}

impl Drop for Shot<'_> {
    fn drop(&mut self) {
        // SAFETY: mapped by `Frames::next`, once.
        unsafe { self.context.Unmap(self.copy, 0) };
    }
}

fn holds(area: Area, x: i32, y: i32) -> bool {
    (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
}
