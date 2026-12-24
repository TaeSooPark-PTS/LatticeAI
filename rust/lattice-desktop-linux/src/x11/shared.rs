//! Memory that the X server writes pictures into.

use std::os::raw::c_void;

use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::RequestConnection;
use x11rb::protocol::shm::{self, Seg};
use x11rb::protocol::xproto::{Drawable, ImageFormat};

use super::server::{failed, Server};
use lattice_control_core::coords::PixelRect;

const PIXEL: usize = 4;
const EVERY_PLANE: u32 = u32::MAX;

/// One block, shared with the server. Nobody else can find it, because it is
/// marked for removal as soon as both sides have it.
pub(crate) struct Segment {
    memory: *mut c_void,
    size: usize,
    seg: Seg,
}

impl Segment {
    pub(crate) fn new(server: &Server, size: usize) -> HarnessResult<Self> {
        let refused = || {
            HarnessError::backend(
                "x11",
                format!("share memory: {}", std::io::Error::last_os_error()),
                true,
            )
        };
        // SAFETY: The calls take plain values, and each result is checked before use.
        let (id, memory) = unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if id < 0 {
                return Err(refused());
            }
            (id, libc::shmat(id, std::ptr::null(), 0))
        };
        let seg = attach(server, id);
        // SAFETY: Removal takes effect once every side has let go of the block.
        unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
        if memory as isize == -1 {
            return Err(refused());
        }
        let segment = Self {
            memory,
            size,
            seg: seg.as_ref().copied().unwrap_or_default(),
        };
        seg.map(|_| segment)
    }

    /// Lets the server write `part` of a drawable here and hands the rows out.
    fn read(&mut self, server: &Server, from: Drawable, part: PixelRect) -> HarnessResult<&[u8]> {
        let refused = failed("read pixels");
        let length = part.width as usize * part.height as usize * PIXEL;
        if length > self.size {
            return Err(HarnessError::internal("a picture larger than its memory"));
        }
        shm::get_image(
            &server.x,
            from,
            part.x as i16,
            part.y as i16,
            part.width as u16,
            part.height as u16,
            EVERY_PLANE,
            ImageFormat::Z_PIXMAP.into(),
            self.seg,
            0,
        )
        .map_err(&failed("read pixels"))?
        .reply()
        .map_err(&refused)?;
        // SAFETY: The block has `size` readable bytes, and the server has finished writing before it answers.
        Ok(unsafe { std::slice::from_raw_parts(self.memory.cast::<u8>(), length) })
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        // SAFETY: The block was attached at this address by `new` and is let go of once.
        unsafe { libc::shmdt(self.memory) };
    }
}

fn attach(server: &Server, id: i32) -> HarnessResult<Seg> {
    use x11rb::connection::Connection;
    let seg = server
        .x
        .generate_id()
        .map_err(failed("share memory with the server"))?;
    shm::attach(&server.x, seg, id as u32, false)
        .map_err(failed("share memory with the server"))?
        .check()
        .map_err(failed("share memory with the server"))?;
    Ok(seg)
}

/// Reads pixels through shared memory, or through the connection when the
/// server runs where it cannot share any.
#[derive(Default)]
pub(crate) struct Reader {
    segment: Option<Segment>,
    alone: bool,
}

impl Reader {
    /// Reads `part` of a drawable and gives its rows to `take`.
    pub(crate) fn read(
        &mut self,
        server: &Server,
        from: Drawable,
        part: PixelRect,
        take: impl FnOnce(&[u8]),
    ) -> HarnessResult<()> {
        let length = part.width as usize * part.height as usize * PIXEL;
        if !self.alone && self.segment.as_ref().is_none_or(|own| own.size < length) {
            self.drop_segment(server);
            match server
                .has(shm::X11_EXTENSION_NAME)
                .then(|| Segment::new(server, length))
            {
                Some(Ok(segment)) => self.segment = Some(segment),
                _ => self.alone = true,
            }
        }
        if let Some(segment) = &mut self.segment {
            take(segment.read(server, from, part)?);
            return Ok(());
        }
        take(&slowly(server, from, part)?);
        Ok(())
    }

    fn drop_segment(&mut self, server: &Server) {
        if let Some(old) = self.segment.take() {
            let _ = shm::detach(&server.x, old.seg);
        }
    }
}

/// Sends the pixels through the connection, in strips that fit an answer.
fn slowly(server: &Server, from: Drawable, part: PixelRect) -> HarnessResult<Vec<u8>> {
    use x11rb::protocol::xproto::ConnectionExt;
    let row = part.width as usize * PIXEL;
    let most = server.x.maximum_request_bytes().max(row) / row;
    let mut rows = Vec::with_capacity(row * part.height as usize);
    let mut top = 0;
    while top < part.height {
        let height = (part.height - top).min(u32::try_from(most).unwrap_or(u32::MAX));
        let strip = server
            .x
            .get_image(
                ImageFormat::Z_PIXMAP,
                from,
                part.x as i16,
                (part.y + i64::from(top)) as i16,
                part.width as u16,
                height as u16,
                EVERY_PLANE,
            )
            .map_err(failed("read pixels"))?
            .reply()
            .map_err(failed("read pixels"))?;
        rows.extend_from_slice(&strip.data);
        top += height;
    }
    if rows.len() == row * part.height as usize {
        Ok(rows)
    } else {
        Err(HarnessError::backend(
            "x11",
            "the server sent another picture than asked for",
            true,
        ))
    }
}
