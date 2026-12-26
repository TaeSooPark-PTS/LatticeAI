//! Which window is in front, and which one lies under a pixel.

use std::collections::HashMap;

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::protocol::res::{self, ClientIdMask, ClientIdSpec};
use x11rb::protocol::shape::{self, SK};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, InputFocus, MapState, Window};

use super::server::{failed, Server};
use crate::geometry::{covers, Pixel};

const MAX_DEPTH: usize = 32;
const SEARCHED: usize = 64;

/// A window of an application and the process it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) window: Window,
    pub(crate) pid: u32,
}

/// A window on the desktop with its place in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) seen: Seen,
    /// The window that the window manager put around it, or the same one.
    pub(crate) frame: Window,
    pub(crate) bounds: PixelRect,
    pub(crate) border: u32,
    pub(crate) depth: u8,
    pub(crate) visual: u32,
}

impl Server {
    fn parent(&self, window: Window) -> HarnessResult<Window> {
        self.x
            .query_tree(window)
            .map_err(failed("find a window"))?
            .reply()
            .map(|tree| tree.parent)
            .map_err(failed("find a window"))
    }

    fn children(&self, window: Window) -> Vec<Window> {
        self.x
            .query_tree(window)
            .ok()
            .and_then(|asked| asked.reply().ok())
            .map(|tree| tree.children)
            .unwrap_or_default()
    }

    /// Whether the window manager takes this window for one of an application.
    fn is_managed(&self, window: Window) -> bool {
        let state = self.atoms.WM_STATE;
        self.x
            .get_property(false, window, state, AtomEnum::ANY, 0, 0)
            .ok()
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|found| found.type_ != 0)
    }

    /// The application's window inside `frame`.
    fn managed_in(&self, frame: Window) -> Option<Window> {
        let mut searched = vec![frame];
        let mut next = 0;
        while next < searched.len() && next < SEARCHED {
            if self.is_managed(searched[next]) {
                return Some(searched[next]);
            }
            let inside = self.children(searched[next]);
            searched.extend(inside);
            next += 1;
        }
        None
    }

    /// The process that made a window, as the server knows it. What the window
    /// says about itself is not asked.
    pub(crate) fn pid_of(&self, window: Window) -> HarnessResult<u32> {
        let wanted = ClientIdSpec {
            client: window,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        res::query_client_ids(&self.x, &[wanted])
            .map_err(failed("ask who made a window"))?
            .reply()
            .map_err(failed("ask who made a window"))?
            .ids
            .iter()
            .find_map(|id| id.value.first().copied())
            .filter(|pid| *pid > 0)
            .ok_or_else(|| {
                HarnessError::denied(
                    "input",
                    "the X server does not tell which program made this window",
                )
            })
    }

    /// The window directly below the root that contains `window`.
    fn frame_of(&self, window: Window) -> HarnessResult<Window> {
        let mut current = window;
        for _ in 0..MAX_DEPTH {
            let parent = self.parent(current)?;
            if parent == self.root || parent == 0 {
                return Ok(current);
            }
            current = parent;
        }
        Err(HarnessError::not_found("the frame of a window"))
    }

    fn is_click_through(&self, window: Window) -> bool {
        shape::get_rectangles(&self.x, window, SK::INPUT)
            .ok()
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|input| input.rectangles.is_empty())
    }

    /// Every window that is shown, from the front to the back, without the
    /// ones of this process and the ones no click can hit.
    pub(crate) fn placed(&self) -> HarnessResult<Vec<Placed>> {
        let mut frames = self.children(self.root);
        frames.reverse();
        let asked: Vec<_> = frames
            .iter()
            .map(|frame| {
                Ok((
                    *frame,
                    self.x
                        .get_window_attributes(*frame)
                        .map_err(failed("list windows"))?,
                    self.x
                        .get_geometry(*frame)
                        .map_err(failed("list windows"))?,
                ))
            })
            .collect::<HarnessResult<_>>()?;
        let shown: Vec<_> = asked
            .into_iter()
            .filter_map(|(frame, about, place)| {
                let about = about.reply().ok()?;
                let place = place.reply().ok()?;
                (about.map_state == MapState::VIEWABLE).then_some((frame, about, place))
            })
            .collect();
        let own = std::process::id();
        let mut placed = Vec::new();
        for (frame, about, place) in shown {
            let window = self.managed_in(frame).unwrap_or(frame);
            let Ok(pid) = self.pid_of(window) else {
                continue;
            };
            if pid == own || self.is_click_through(frame) {
                continue;
            }
            let border = u32::from(place.border_width);
            placed.push(Placed {
                seen: Seen { window, pid },
                frame,
                bounds: PixelRect {
                    x: i64::from(place.x),
                    y: i64::from(place.y),
                    width: u32::from(place.width) + 2 * border,
                    height: u32::from(place.height) + 2 * border,
                },
                border,
                depth: place.depth,
                visual: about.visual,
            });
        }
        Ok(placed)
    }

    /// Where the windows in front of `frame` lie.
    pub(crate) fn above(&self, frame: Window) -> HarnessResult<Vec<PixelRect>> {
        let all = self.children(self.root);
        let after = all.iter().skip_while(|window| **window != frame).skip(1);
        let mut found = Vec::new();
        for window in after {
            let shown = self
                .x
                .get_window_attributes(*window)
                .map_err(failed("list windows"))?
                .reply()
                .is_ok_and(|about| about.map_state == MapState::VIEWABLE);
            let place = self
                .x
                .get_geometry(*window)
                .map_err(failed("list windows"))?
                .reply();
            if let (true, Ok(place)) = (shown, place) {
                let border = 2 * u32::from(place.border_width);
                found.push(PixelRect {
                    x: i64::from(place.x),
                    y: i64::from(place.y),
                    width: u32::from(place.width) + border,
                    height: u32::from(place.height) + border,
                });
            }
        }
        Ok(found)
    }

    /// The windows from the one below the root down to the one a click at `at`
    /// would reach, as the server resolves it.
    fn path_to(&self, at: Pixel) -> HarnessResult<Vec<Window>> {
        let nothing = || HarnessError::not_found(format!("a window at ({}, {})", at.x, at.y));
        let x = i16::try_from(at.x).map_err(|_| nothing())?;
        let y = i16::try_from(at.y).map_err(|_| nothing())?;
        let mut path = Vec::new();
        let mut current = self.root;
        while path.len() < MAX_DEPTH {
            let found = self
                .x
                .translate_coordinates(self.root, current, x, y)
                .map_err(failed("look below the pointer"))?
                .reply()
                .map_err(failed("look below the pointer"))?;
            if found.child == 0 {
                break;
            }
            path.push(found.child);
            current = found.child;
        }
        if path.is_empty() {
            Err(nothing())
        } else {
            Ok(path)
        }
    }

    /// The window that a click at `at` would reach. A frame belongs to the
    /// application inside it, and a part that another program put into a
    /// window belongs to that program.
    pub(crate) fn topmost_at(&self, at: Pixel) -> HarnessResult<Seen> {
        let path = self.path_to(at)?;
        let (frame, deepest) = (path[0], path[path.len() - 1]);
        if let Some(window) = path.iter().find(|window| self.is_managed(**window)) {
            return Ok(Seen {
                window: *window,
                pid: self.pid_of(deepest)?,
            });
        }
        let window = self.managed_in(frame).unwrap_or(frame);
        Ok(Seen {
            window,
            pid: self.pid_of(window)?,
        })
    }

    /// The window that would receive the next key.
    pub(crate) fn front(&self) -> HarnessResult<Seen> {
        let focus = self
            .x
            .get_input_focus()
            .map_err(failed("find the focus"))?
            .reply()
            .map_err(failed("find the focus"))?
            .focus;
        let nobody = [
            u32::from(InputFocus::NONE),
            u32::from(InputFocus::POINTER_ROOT),
            self.root,
        ];
        if nobody.contains(&focus) {
            return Err(HarnessError::backend("x11", "no window is in front", true));
        }
        let mut current = focus;
        for _ in 0..MAX_DEPTH {
            if self.is_managed(current) {
                return Ok(Seen {
                    window: current,
                    pid: self.pid_of(focus)?,
                });
            }
            let parent = self.parent(current)?;
            if parent == self.root || parent == 0 {
                break;
            }
            current = parent;
        }
        let window = self.managed_in(current).unwrap_or(current);
        Ok(Seen {
            window,
            pid: self.pid_of(focus)?,
        })
    }

    /// Whether another program covers all of the window in front, as a screen
    /// lock does while the focus stays where it was.
    pub(crate) fn is_covered(&self, front: Seen) -> HarnessResult<bool> {
        let bounds = self.bounds_of(self.frame_of(front.window)?)?;
        let center = Pixel {
            x: bounds.x + i64::from(bounds.width / 2),
            y: bounds.y + i64::from(bounds.height / 2),
        };
        let Ok(path) = self.path_to(center) else {
            return Ok(false);
        };
        let over = self.topmost_at(center)?;
        Ok(over.pid != front.pid && covers(self.bounds_of(path[0])?, bounds))
    }

    /// Where a window lies on the screen, without its border.
    pub(crate) fn bounds_of(&self, window: Window) -> HarnessResult<PixelRect> {
        let size = self
            .x
            .get_geometry(window)
            .map_err(failed("measure a window"))?
            .reply()
            .map_err(failed("measure a window"))?;
        let corner = self
            .x
            .translate_coordinates(window, self.root, 0, 0)
            .map_err(failed("measure a window"))?
            .reply()
            .map_err(failed("measure a window"))?;
        Ok(PixelRect {
            x: i64::from(corner.dst_x),
            y: i64::from(corner.dst_y),
            width: u32::from(size.width),
            height: u32::from(size.height),
        })
    }

    /// The part of a window that a person sees. Some toolkits draw a shadow
    /// around it inside the same window.
    pub(crate) fn visible_bounds(&self, placed: &Placed) -> HarnessResult<PixelRect> {
        let whole = self.bounds_of(placed.seen.window)?;
        let name = self.atoms._GTK_FRAME_EXTENTS;
        let margins: Vec<u32> = self
            .x
            .get_property(false, placed.seen.window, name, AtomEnum::CARDINAL, 0, 4)
            .map_err(failed("measure a window"))?
            .reply()
            .ok()
            .and_then(|found| Some(found.value32()?.collect()))
            .unwrap_or_default();
        let [left, right, top, bottom] = margins[..] else {
            return Ok(if placed.frame == placed.seen.window {
                whole
            } else {
                placed.bounds
            });
        };
        let width = whole.width.checked_sub(left.saturating_add(right));
        let height = whole.height.checked_sub(top.saturating_add(bottom));
        Ok(match (width, height) {
            (Some(width @ 1..), Some(height @ 1..)) => PixelRect {
                x: whole.x + i64::from(left),
                y: whole.y + i64::from(top),
                width,
                height,
            },
            _ => whole,
        })
    }

    pub(crate) fn title(&self, window: Window) -> String {
        let read = |name, kind| {
            let found = self
                .x
                .get_property(false, window, name, kind, 0, 1024)
                .ok()?
                .reply()
                .ok()?;
            (!found.value.is_empty()).then(|| String::from_utf8_lossy(&found.value).into_owned())
        };
        read(self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING)
            .or_else(|| read(AtomEnum::WM_NAME.into(), AtomEnum::ANY.into()))
            .unwrap_or_default()
    }

    /// The windows of one application, from the front to the back.
    pub(crate) fn of_app(&self, app: &str) -> HarnessResult<Vec<Placed>> {
        let mut owners: HashMap<u32, bool> = HashMap::new();
        Ok(self
            .placed()?
            .into_iter()
            .filter(|window| {
                *owners
                    .entry(window.seen.pid)
                    .or_insert_with(|| crate::process::app_id(window.seen.pid) == app)
            })
            .collect())
    }

    /// The window of an application that a person would call its main one now.
    pub(crate) fn main_of(&self, app: &str) -> HarnessResult<Placed> {
        let own = self.of_app(app)?;
        let front = self.front().ok();
        own.iter()
            .find(|window| front.is_some_and(|front| front.window == window.seen.window))
            .or_else(|| {
                own.iter()
                    .find(|window| self.is_managed(window.seen.window))
            })
            .or_else(|| own.first())
            .copied()
            .ok_or_else(|| HarnessError::not_found(format!("a visible window of {app}")))
    }
}
