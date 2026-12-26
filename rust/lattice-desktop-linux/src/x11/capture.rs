//! Reading the screen: a monitor, or what one application shows on it.
//!
//! A picture of an application is put together from its own windows, so no
//! other program is ever in it, not even one that lies in front.

use std::collections::HashMap;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_harness_api::computer::{DisplayInfo, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{self, Redirect};
use x11rb::protocol::damage::{self, Damage, ReportLevel};
use x11rb::protocol::xfixes::{self, Region};
use x11rb::protocol::xproto::{
    Atom, ChangeWindowAttributesAux, ConnectionExt, EventMask, Pixmap, Rectangle, Window,
};
use x11rb::protocol::Event;

use super::server::{failed, shared, Server};
use super::shared::Reader;
use super::window::Placed;
use super::{display, hud};
use crate::geometry::{self, overlap, Pixel};
use crate::patches::patches;
use crate::pixels::Picture;
use crate::ring;
use crate::worker::Worker;

const GRAB_LIMIT: Duration = Duration::from_secs(5);
/// How long an application gets to draw what another window used to cover.
const REDRAW: Duration = Duration::from_millis(300);
const POLL: Duration = Duration::from_millis(10);
const ALL_REGIONS: Region = 0;

/// Captures from a thread of its own, which keeps the last picture and reads
/// only what has changed since.
pub struct ScreenCapture {
    worker: Worker<Screens>,
}

impl ScreenCapture {
    pub fn new() -> HarnessResult<Self> {
        Ok(Self {
            worker: Worker::start("lattice-capture", Screens::open)?,
        })
    }
}

struct Screens {
    server: Server,
    reader: Reader,
    root: Option<Kept>,
    windows: HashMap<Window, Backing>,
    changed: Region,
    composited: Atom,
}

/// The last picture of a drawable and the record of what changed since.
struct Kept {
    picture: Picture,
    damage: Option<Damage>,
    /// Whether the picture holds everything as it was some time ago.
    is_read: bool,
}

/// A window that the server keeps whole while others cover it.
struct Backing {
    pixmap: Pixmap,
    kept: Kept,
    redirected: bool,
    /// Parts that may still show what lay in front before.
    foreign: Region,
}

fn rect(from: Rectangle) -> PixelRect {
    PixelRect {
        x: i64::from(from.x),
        y: i64::from(from.y),
        width: u32::from(from.width),
        height: u32::from(from.height),
    }
}

fn plain(from: PixelRect) -> Rectangle {
    Rectangle {
        x: from.x as i16,
        y: from.y as i16,
        width: from.width as u16,
        height: from.height as u16,
    }
}

impl Screens {
    fn open() -> HarnessResult<Self> {
        let server = Server::connect()?;
        for extension in [composite::X11_EXTENSION_NAME, damage::X11_EXTENSION_NAME] {
            if !server.has(extension) {
                return Err(HarnessError::unsupported(format!(
                    "an X server without {extension}"
                )));
            }
        }
        let changed = server
            .x
            .generate_id()
            .map_err(failed("prepare the capture"))?;
        xfixes::create_region(&server.x, changed, &[]).map_err(failed("prepare the capture"))?;
        let composited = server.atom(&format!("_NET_WM_CM_S{}", server.screen))?;
        Ok(Self {
            server,
            reader: Reader::default(),
            root: None,
            windows: HashMap::new(),
            changed,
            composited,
        })
    }

    /// Drops the windows that were hidden since. The server throws their
    /// pictures away.
    fn hear_events(&mut self) {
        while let Ok(Some(event)) = self.server.x.poll_for_event() {
            if let Event::UnmapNotify(gone) = event {
                if let Some(backing) = self.windows.remove(&gone.window) {
                    backing.end(&self.server.x, gone.window);
                }
            }
        }
    }

    /// Whether a compositing manager paints the screen. What it paints is not
    /// reported as a change of the windows.
    fn is_composited(&self) -> HarnessResult<bool> {
        self.server
            .x
            .get_selection_owner(self.composited)
            .map_err(failed("look for a compositor"))?
            .reply()
            .map(|reply| reply.owner != 0)
            .map_err(failed("look for a compositor"))
    }

    fn watch(&self, drawable: u32) -> HarnessResult<Damage> {
        let id = self
            .server
            .x
            .generate_id()
            .map_err(failed("watch for changes"))?;
        damage::create(&self.server.x, id, drawable, ReportLevel::NON_EMPTY)
            .map_err(failed("watch for changes"))?
            .check()
            .map_err(failed("watch for changes"))?;
        Ok(id)
    }

    /// Takes what changed out of the record and names it. A change that comes
    /// later stays for the next time.
    fn take_changes(&self, record: Damage) -> HarnessResult<Vec<PixelRect>> {
        damage::subtract(&self.server.x, record, ALL_REGIONS, self.changed)
            .map_err(failed("list changes"))?;
        self.region(self.changed)
    }

    fn region(&self, region: Region) -> HarnessResult<Vec<PixelRect>> {
        xfixes::fetch_region(&self.server.x, region)
            .map_err(failed("list changes"))?
            .reply()
            .map(|reply| reply.rectangles.into_iter().map(rect).collect())
            .map_err(failed("list changes"))
    }

    fn read_into(&mut self, kept: &mut Kept, from: u32, parts: &[PixelRect]) -> HarnessResult<()> {
        for part in parts {
            self.reader.read(&self.server, from, *part, |rows| {
                kept.picture.paste(*part, rows)
            })?;
        }
        kept.is_read = true;
        Ok(())
    }

    /// What a monitor shows now.
    fn screen(&mut self, part: PixelRect) -> HarnessResult<Frame> {
        self.hear_events();
        let bounds = display::screen(&self.server)?;
        let about = &self.server.x.setup().roots[self.server.screen];
        if !self.server.is_plain(about.root_depth, about.root_visual) {
            return Err(unfit());
        }
        if overlap(part, bounds) != Some(part) {
            return Err(HarnessError::invalid("a region outside of the screen"));
        }
        let root = self.server.root;
        if self.is_composited()? {
            self.drop_root();
            let mut fresh = Kept {
                picture: Picture::new(part.width, part.height),
                damage: None,
                is_read: false,
            };
            let whole = fresh.picture.bounds();
            self.reader.read(&self.server, root, part, |rows| {
                fresh.picture.paste(whole, rows)
            })?;
            return fresh.picture.frame(fresh.picture.bounds());
        }
        let known = self
            .root
            .take()
            .filter(|kept| kept.picture.bounds() == bounds);
        let (mut kept, parts) = match known {
            Some(kept) => {
                let drawn = match kept.damage {
                    Some(record) => self.take_changes(record)?,
                    None => vec![bounds],
                };
                (kept, patches(bounds, &drawn))
            }
            None => (
                Kept {
                    picture: Picture::new(bounds.width, bounds.height),
                    damage: Some(self.watch(root)?),
                    is_read: false,
                },
                vec![bounds],
            ),
        };
        self.read_into(&mut kept, root, &parts)?;
        let frame = kept.picture.frame(part);
        self.root = Some(kept);
        frame
    }

    fn drop_root(&mut self) {
        if let Some(record) = self.root.take().and_then(|kept| kept.damage) {
            let _ = damage::destroy(&self.server.x, record);
        }
    }

    /// What the windows of `app` show in `part` of the screen.
    fn application(&mut self, app: &str, part: PixelRect) -> HarnessResult<Frame> {
        self.hear_events();
        let mut all = self.server.of_app(app)?;
        if all.is_empty() {
            return Err(HarnessError::not_found(format!(
                "a visible window of {app}"
            )));
        }
        all.retain(|window| overlap(window.bounds, part).is_some());
        self.forget_windows(&all);
        let mut whole = Picture::new(part.width, part.height);
        for window in all.iter().rev() {
            let mut backing = self.backing(window)?;
            let drawn = self.refresh(window, &mut backing);
            let place = (window.bounds.x - part.x, window.bounds.y - part.y);
            whole.draw(&backing.kept.picture, place);
            self.windows.insert(window.frame, backing);
            drawn?;
        }
        whole.frame(whole.bounds())
    }

    fn forget_windows(&mut self, shown: &[Placed]) {
        let x = &self.server.x;
        self.windows.retain(|frame, backing| {
            let stays = shown.iter().any(|window| {
                window.frame == *frame
                    && (window.bounds.width, window.bounds.height)
                        == (backing.kept.picture.width, backing.kept.picture.height)
            });
            if !stays {
                backing.end(x, *frame);
            }
            stays
        });
    }

    /// The backing of a window, made now if there is none.
    fn backing(&mut self, window: &Placed) -> HarnessResult<Backing> {
        if let Some(known) = self.windows.remove(&window.frame) {
            return Ok(known);
        }
        if !self.server.is_plain(window.depth, window.visual) {
            return Err(unfit());
        }
        let x = &self.server.x;
        let foreign = x.generate_id().map_err(failed("keep a window whole"))?;
        xfixes::create_region(x, foreign, &[]).map_err(failed("keep a window whole"))?;
        let heard = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        x.change_window_attributes(window.frame, &heard)
            .map_err(failed("keep a window whole"))?;
        let record = self.watch(window.frame)?;
        let (pixmap, redirected) = match self.name(window.frame) {
            Ok(pixmap) => (pixmap, false),
            Err(_) => (self.redirect(window, foreign)?, true),
        };
        Ok(Backing {
            pixmap,
            kept: Kept {
                picture: Picture::new(window.bounds.width, window.bounds.height),
                damage: Some(record),
                is_read: false,
            },
            redirected,
            foreign,
        })
    }

    fn name(&self, frame: Window) -> HarnessResult<Pixmap> {
        let pixmap = self
            .server
            .x
            .generate_id()
            .map_err(failed("keep a window whole"))?;
        composite::name_window_pixmap(&self.server.x, frame, pixmap)
            .map_err(failed("keep a window whole"))?
            .check()
            .map_err(failed("keep a window whole"))?;
        Ok(pixmap)
    }

    /// Asks the server to keep the window apart. It starts with what the
    /// screen shows there, other windows included, so their places are written
    /// down while nothing can move.
    fn redirect(&self, window: &Placed, foreign: Region) -> HarnessResult<Pixmap> {
        let x = &self.server.x;
        let _still = Still::hold(x)?;
        let over: Vec<Rectangle> = self
            .server
            .above(window.frame)?
            .into_iter()
            .filter_map(|other| overlap(other, window.bounds))
            .map(|part| {
                plain(PixelRect {
                    x: part.x - window.bounds.x,
                    y: part.y - window.bounds.y,
                    ..part
                })
            })
            .collect();
        xfixes::set_region(x, foreign, &over).map_err(failed("keep a window whole"))?;
        composite::redirect_window(x, window.frame, Redirect::AUTOMATIC)
            .map_err(failed("keep a window whole"))?
            .check()
            .map_err(failed("keep a window whole"))?;
        self.name(window.frame)
    }

    /// Reads what changed, and waits a moment for the parts that others used
    /// to cover. What is not drawn by then stays black.
    fn refresh(&mut self, window: &Placed, backing: &mut Backing) -> HarnessResult<()> {
        let border = i64::from(window.border);
        let whole = backing.kept.picture.bounds();
        let deadline = Instant::now() + REDRAW;
        let first = !backing.kept.is_read;
        let mut drawn = Vec::new();
        let foreign = loop {
            if let Some(record) = backing.kept.damage {
                drawn.extend(self.take_changes(record)?);
            }
            let x = &self.server.x;
            if border != 0 {
                xfixes::translate_region(x, self.changed, border as i16, border as i16)
                    .map_err(failed("list changes"))?;
            }
            xfixes::subtract_region(x, backing.foreign, self.changed, backing.foreign)
                .map_err(failed("list changes"))?;
            let foreign = self.region(backing.foreign)?;
            if foreign.is_empty() || !first || Instant::now() >= deadline {
                break foreign;
            }
            std::thread::sleep(POLL);
        };
        let parts = if first {
            vec![whole]
        } else {
            let moved: Vec<PixelRect> = drawn
                .iter()
                .map(|part| PixelRect {
                    x: part.x + border,
                    y: part.y + border,
                    ..*part
                })
                .collect();
            patches(whole, &moved)
        };
        self.read_into(&mut backing.kept, backing.pixmap, &parts)?;
        for part in foreign.iter().filter_map(|part| overlap(*part, whole)) {
            backing.kept.picture.blacken(part);
        }
        Ok(())
    }
}

impl Backing {
    fn end(&self, x: &impl Connection, frame: Window) {
        if let Some(record) = self.kept.damage {
            let _ = damage::destroy(x, record);
        }
        let _ = xfixes::destroy_region(x, self.foreign);
        let _ = x.free_pixmap(self.pixmap);
        if self.redirected {
            let _ = composite::unredirect_window(x, frame, Redirect::AUTOMATIC);
        }
        let _ = x.flush();
    }
}

/// Keeps every other program from changing anything while it lives.
struct Still<'a, C: Connection>(&'a C);

impl<'a, C: Connection> Still<'a, C> {
    fn hold(x: &'a C) -> HarnessResult<Self> {
        x.grab_server().map_err(failed("hold the server"))?;
        Ok(Self(x))
    }
}

impl<C: Connection> Drop for Still<'_, C> {
    fn drop(&mut self) {
        let _ = self.0.ungrab_server();
        let _ = self.0.flush();
    }
}

fn unfit() -> HarnessError {
    HarnessError::unsupported("a screen without 24-bit colors")
}

impl FrameSource for ScreenCapture {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        display::displays(shared()?)
    }

    fn app_region(&self, app: &str) -> HarnessResult<LogicalRect> {
        let server = shared()?;
        let window = server.main_of(app)?;
        server.visible_bounds(&window).map(geometry::logical)
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        let part = PixelRect {
            x: plan.display.logical.x as i64 + plan.native.x,
            y: plan.display.logical.y as i64 + plan.native.y,
            ..plan.native
        };
        if let Some(app) = plan.app_bundle_id.clone() {
            return self
                .worker
                .run(GRAB_LIMIT, move |screens| screens.application(&app, part));
        }
        let place = hud::PLACE.lock().unwrap_or_else(PoisonError::into_inner);
        let mut frame = self
            .worker
            .run(GRAB_LIMIT, move |screens| screens.screen(part))?;
        if let Some(center) = *place {
            let corner = Pixel {
                x: part.x,
                y: part.y,
            };
            ring::erase(&mut frame, corner, center);
        }
        Ok(frame)
    }
}
