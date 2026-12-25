//! Copies on an X server.

use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::grab::sensitive_app;
use lattice_harness_api::HarnessResult;
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{self, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt, CreateWindowAux, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

use super::{is_private, readable, Board, LONGEST, PATIENCE};
use crate::process;
use crate::x11::server::{failed, Server};

const PAUSE: Duration = Duration::from_millis(4);
const MOST_KINDS: u32 = 256;

x11rb::atom_manager! {
    Names:
    NamesCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
        UTF8_STRING,
        LATTICE_COPIED,
    }
}

pub(super) struct Copied {
    server: Server,
    names: Names,
    /// A window that nobody sees and that programs answer to.
    letterbox: Window,
    copies: i64,
}

impl Copied {
    pub(super) fn open() -> HarnessResult<Self> {
        let server = Server::connect()?;
        let names = Names::new(&server.x)
            .map_err(failed("look up names"))?
            .reply()
            .map_err(failed("look up names"))?;
        let letterbox = server.x.generate_id().map_err(failed("make a window"))?;
        server
            .x
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                letterbox,
                server.root,
                -1,
                -1,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )
            .map_err(failed("make a window"))?
            .check()
            .map_err(failed("make a window"))?;
        xfixes::select_selection_input(
            &server.x,
            letterbox,
            names.CLIPBOARD,
            SelectionEventMask::SET_SELECTION_OWNER,
        )
        .map_err(failed("follow the clipboard"))?
        .check()
        .map_err(failed("follow the clipboard"))?;
        Ok(Self {
            server,
            names,
            letterbox,
            copies: 0,
        })
    }

    /// The next answer of a program, or nothing when there is no event.
    fn next(&mut self) -> HarnessResult<Option<Option<Atom>>> {
        let event = self
            .server
            .x
            .poll_for_event()
            .map_err(failed("follow the clipboard"))?;
        Ok(match event {
            None => None,
            Some(Event::XfixesSelectionNotify(copy)) => {
                self.copies += i64::from(copy.selection == self.names.CLIPBOARD);
                Some(None)
            }
            Some(Event::SelectionNotify(answer)) if answer.requestor == self.letterbox => {
                Some(Some(answer.property))
            }
            Some(_) => Some(None),
        })
    }

    /// Has the program that copied hand over one kind of what it copied.
    fn ask_for(&mut self, kind: Atom, words: u32) -> HarnessResult<Option<(Atom, Vec<u8>)>> {
        let wrong = "read the clipboard";
        while self.next()?.is_some() {}
        let place = self.names.LATTICE_COPIED;
        let x = &self.server.x;
        x.delete_property(self.letterbox, place)
            .map_err(failed(wrong))?;
        x.convert_selection(
            self.letterbox,
            self.names.CLIPBOARD,
            kind,
            place,
            CURRENT_TIME,
        )
        .map_err(failed(wrong))?;
        x.flush().map_err(failed(wrong))?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            match self.next()? {
                Some(Some(answer)) if answer == NONE => return Ok(None),
                Some(Some(_)) => break,
                Some(None) => {}
                None if Instant::now() > deadline => return Ok(None),
                None => thread::sleep(PAUSE),
            }
        }
        let given = self
            .server
            .x
            .get_property(true, self.letterbox, place, AtomEnum::ANY, 0, words)
            .map_err(failed(wrong))?
            .reply()
            .map_err(failed(wrong))?;
        // WHY: what comes in parts is longer than anything that is kept.
        let whole = given.bytes_after == 0 && given.type_ != self.names.INCR;
        Ok(whole.then_some((given.type_, given.value)))
    }

    /// The names of the kinds in which the copy can be read.
    fn kinds(&mut self) -> HarnessResult<Vec<(Atom, String)>> {
        let Some((_, listed)) = self.ask_for(self.names.TARGETS, MOST_KINDS)? else {
            return Ok(Vec::new());
        };
        let asked: Vec<_> = listed
            .as_chunks()
            .0
            .iter()
            .map(|kind| Atom::from_ne_bytes(*kind))
            .filter(|kind| *kind != NONE)
            .map(|kind| Ok((kind, self.server.x.get_atom_name(kind)?)))
            .collect::<Result<_, x11rb::errors::ConnectionError>>()
            .map_err(failed("look up names"))?;
        Ok(asked
            .into_iter()
            .filter_map(|(kind, name)| {
                Some((
                    kind,
                    String::from_utf8_lossy(&name.reply().ok()?.name).into_owned(),
                ))
            })
            .collect())
    }

    /// The program that holds what was copied.
    fn holder(&self) -> HarnessResult<Option<String>> {
        let owner = self
            .server
            .x
            .get_selection_owner(self.names.CLIPBOARD)
            .map_err(failed("ask who copied"))?
            .reply()
            .map_err(failed("ask who copied"))?
            .owner;
        if owner == NONE {
            return Ok(None);
        }
        Ok(self.server.pid_of(owner).ok().map(process::app_id))
    }
}

impl Board for Copied {
    fn change(&mut self) -> HarnessResult<i64> {
        while self.next()?.is_some() {}
        Ok(self.copies)
    }

    fn front(&mut self) -> Option<String> {
        let front = self.server.front().ok()?;
        Some(process::app_id(front.pid))
    }

    fn text(&mut self) -> HarnessResult<Option<String>> {
        if self.holder()?.is_none_or(|holder| sensitive_app(&holder)) {
            return Ok(None);
        }
        let kinds = self.kinds()?;
        let text = self.names.UTF8_STRING;
        if is_private(kinds.iter().map(|(_, name)| name.as_str()))
            || !kinds.iter().any(|(kind, _)| *kind == text)
        {
            return Ok(None);
        }
        let words = u32::try_from(LONGEST / 4).unwrap_or(u32::MAX);
        let given = self.ask_for(text, words)?;
        Ok(given
            .filter(|(kind, _)| *kind == text)
            .and_then(|(_, bytes)| readable(bytes)))
    }
}
