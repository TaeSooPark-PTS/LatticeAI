//! A ring where the assistant is about to act. It takes neither clicks nor the
//! focus.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;

use lattice_control_core::port::PointerCue;
use lattice_harness_api::HarnessResult;
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xproto::{
    ClipOrdering, ConfigureWindowAux, ConnectionExt, CreateWindowAux, Rectangle, StackMode, Window,
    WindowClass,
};
use x11rb::COPY_DEPTH_FROM_PARENT;

use super::server::{failed, Server};
use crate::geometry::Pixel;
use crate::ring;

const COLOR: u32 = 0x00ff_7a1a;
const QUEUED: usize = 32;

/// Where the ring is on the screen now. Whoever takes a picture holds this, so
/// that the ring stands still.
pub(crate) static PLACE: Mutex<Option<Pixel>> = Mutex::new(None);
static CUES: OnceLock<Option<SyncSender<PointerCue>>> = OnceLock::new();

/// Shows or hides the ring.
pub(crate) fn cue(cue: PointerCue) {
    let cues = CUES.get_or_init(|| {
        let (cues, queue) = sync_channel(QUEUED);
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
    let Ok(ring) = Ring::create() else {
        return;
    };
    while let Ok(cue) = queue.recv() {
        let mut place = PLACE.lock().unwrap_or_else(PoisonError::into_inner);
        *place = match cue {
            PointerCue::Hide => {
                let _ = ring.hide();
                None
            }
            PointerCue::Show(at) => {
                let center = Pixel {
                    x: at.x as i64,
                    y: at.y as i64,
                };
                let _ = ring.show(center);
                Some(center)
            }
        };
    }
}

struct Ring {
    server: Server,
    window: Window,
}

impl Ring {
    fn create() -> HarnessResult<Self> {
        let server = Server::connect()?;
        let x = &server.x;
        let window = x.generate_id().map_err(failed("make the ring"))?;
        let edge = ring::EDGE as u16;
        let look = CreateWindowAux::new()
            .background_pixel(COLOR)
            .border_pixel(0)
            .override_redirect(1);
        x.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            server.root,
            0,
            0,
            edge,
            edge,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &look,
        )
        .map_err(failed("make the ring"))?
        .check()
        .map_err(failed("make the ring"))?;
        let spans: Vec<Rectangle> = ring::spans()
            .iter()
            .map(|span| Rectangle {
                x: span.x as i16,
                y: span.y as i16,
                width: span.width as u16,
                height: 1,
            })
            .collect();
        for (kind, parts) in [(SK::BOUNDING, &spans[..]), (SK::INPUT, &[])] {
            shape::rectangles(
                x,
                SO::SET,
                kind,
                ClipOrdering::UNSORTED,
                window,
                0,
                0,
                parts,
            )
            .map_err(failed("make the ring"))?
            .check()
            .map_err(failed("make the ring"))?;
        }
        Ok(Self { server, window })
    }

    fn show(&self, center: Pixel) -> HarnessResult<()> {
        let place = ConfigureWindowAux::new()
            .x((center.x - ring::RADIUS) as i32)
            .y((center.y - ring::RADIUS) as i32)
            .stack_mode(StackMode::ABOVE);
        let x = &self.server.x;
        x.configure_window(self.window, &place)
            .map_err(failed("move the ring"))?;
        x.map_window(self.window).map_err(failed("move the ring"))?;
        self.server.settle()
    }

    fn hide(&self) -> HarnessResult<()> {
        self.server
            .x
            .unmap_window(self.window)
            .map_err(failed("hide the ring"))?;
        self.server.settle()
    }
}
