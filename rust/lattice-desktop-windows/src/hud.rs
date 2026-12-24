//! A ring where the assistant is about to act. It never takes a click, never
//! takes the focus and never shows in a capture.

use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use lattice_control_core::port::PointerCue;
use lattice_harness_api::computer::LogicalPoint;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::display::{self, PerMonitor};
use crate::geometry;

const RADIUS: f64 = 18.0;
const THICKNESS: f64 = 4.0;
const COLOR: [u8; 3] = [0xFF, 0x7A, 0x1A];
const PUMP: Duration = Duration::from_millis(30);

static CUES: OnceLock<Option<SyncSender<PointerCue>>> = OnceLock::new();

/// Shows or hides the ring. A desktop that cannot keep it out of a capture
/// shows none.
pub(crate) fn cue(cue: PointerCue) {
    let cues = CUES.get_or_init(|| {
        let (cues, queue) = sync_channel(32);
        thread::Builder::new()
            .name("lattice-pointer".into())
            .spawn(move || draw(&queue))
            .ok()
            .map(|_| cues)
    });
    if let Some(cues) = cues {
        let _ = cues.try_send(cue);
    }
}

fn draw(queue: &Receiver<PointerCue>) {
    let Ok(_aware) = PerMonitor::enter() else {
        return;
    };
    let mut ring: Option<Ring> = None;
    loop {
        let next = match &ring {
            Some(_) => queue.recv_timeout(PUMP),
            None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(PointerCue::Hide) => ring = None,
            Ok(PointerCue::Show(at)) => {
                if ring.is_none() {
                    ring = Ring::create();
                }
                if let Some(ring) = &ring {
                    ring.show(at);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let mut message = MSG::default();
        // SAFETY: `message` is writable and comes from the queue of this thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }
}

struct Ring(HWND);

impl Ring {
    fn create() -> Option<Self> {
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        // SAFETY: The class belongs to Windows, and the window belongs to this thread.
        unsafe {
            let ring = Self(
                CreateWindowExW(
                    style,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
                .ok()?,
            );
            SetWindowDisplayAffinity(ring.0, WDA_EXCLUDEFROMCAPTURE).ok()?;
            Some(ring)
        }
    }

    fn show(&self, at: LogicalPoint) {
        let Ok(displays) = display::displays() else {
            return;
        };
        let Ok(pixel) = geometry::pixel_of(&displays, None, at) else {
            return;
        };
        let scale = displays
            .iter()
            .find(|display| display.contains(at))
            .map_or(1.0, |display| display.scale_factor);
        let side = (2.0 * (RADIUS + THICKNESS) * scale).ceil() as i32;
        let half = side / 2;
        let place = POINT {
            x: pixel.x as i32 - half,
            y: pixel.y as i32 - half,
        };
        self.paint(place, side, &pixels(side as usize, scale));
    }

    fn paint(&self, place: POINT, side: i32, pixels: &[u32]) {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE { cx: side, cy: side };
        // SAFETY: The bitmap holds `side` times `side` pixels, exactly what is copied, and everything made here is freed here.
        unsafe {
            let context = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            if let Ok(bitmap) =
                CreateDIBSection(Some(context), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                if !bits.is_null() {
                    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
                }
                let before = SelectObject(context, bitmap.into());
                let _ = UpdateLayeredWindow(
                    self.0,
                    None,
                    Some(&place),
                    Some(&size),
                    Some(context),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                SelectObject(context, before);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(context);
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: The window belongs to this thread and is destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// A smooth ring with its color multiplied by its opacity.
fn pixels(side: usize, scale: f64) -> Vec<u32> {
    let middle = side as f64 / 2.0;
    (0..side * side)
        .map(|index| {
            let x = (index % side) as f64 + 0.5 - middle;
            let y = (index / side) as f64 + 0.5 - middle;
            let away = (x.hypot(y) - RADIUS * scale).abs();
            let cover = (THICKNESS * scale / 2.0 + 0.5 - away).clamp(0.0, 1.0);
            let alpha = (cover * 255.0).round() as u32;
            let part = |color: u8| u32::from(color) * alpha / 255;
            alpha << 24 | part(COLOR[0]) << 16 | part(COLOR[1]) << 8 | part(COLOR[2])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_empty_inside_and_outside() {
        let side = 44;
        let drawn = pixels(side, 1.0);
        assert_eq!(drawn[side * 22 + 22], 0);
        assert_eq!(drawn[0], 0);
        assert_eq!(drawn[side * 22 + 40] >> 24, 255);
        assert!(drawn.iter().all(|pixel| {
            let alpha = pixel >> 24;
            [16, 8, 0]
                .iter()
                .all(|shift| (pixel >> shift & 0xFF) <= alpha)
        }));
    }
}
