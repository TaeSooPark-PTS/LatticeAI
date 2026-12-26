//! Which key of this keyboard gives which symbol.

use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::Connection;
use x11rb::protocol::xkb;
use x11rb::protocol::xproto::{ConnectionExt, Keycode, ModMask};

use super::server::{failed, Server};
use crate::keys::{self, Key};

const NOTHING: u32 = 0;
/// The core keyboard, whatever device feeds it.
const CORE: u16 = 0x100;
/// The first two columns are the plain and the shifted symbol.
const PLAIN: usize = 0;
const SHIFTED: usize = 1;

/// The symbols of every key, as they were read last.
#[derive(Debug, Clone)]
pub(crate) struct Keymap {
    first: Keycode,
    width: usize,
    symbols: Vec<u32>,
}

impl Keymap {
    pub(crate) fn read(server: &Server) -> HarnessResult<Self> {
        let setup = server.x.setup();
        let first = setup.min_keycode;
        let map = server
            .x
            .get_keyboard_mapping(first, setup.max_keycode - first + 1)
            .map_err(failed("read the keyboard"))?
            .reply()
            .map_err(failed("read the keyboard"))?;
        Ok(Self {
            first,
            width: usize::from(map.keysyms_per_keycode).max(1),
            symbols: map.keysyms,
        })
    }

    fn rows(&self) -> impl Iterator<Item = (Keycode, &[u32])> {
        (self.first..=Keycode::MAX).zip(self.symbols.chunks_exact(self.width))
    }

    /// The symbol of a key without any modifier.
    pub(crate) fn plain(&self, code: Keycode) -> Option<u32> {
        self.rows()
            .find(|(own, _)| *own == code)
            .map(|(_, row)| row[PLAIN])
            .filter(|symbol| *symbol != NOTHING)
    }

    fn with(&self, symbol: u32, column: usize) -> Option<Keycode> {
        self.rows()
            .find(|(_, row)| row.get(column) == Some(&symbol))
            .map(|(code, _)| code)
    }

    /// The key that gives a symbol without a modifier. A layout without the
    /// symbol still has a key at that place.
    pub(crate) fn code(&self, key: Key) -> HarnessResult<Keycode> {
        self.with(key.symbol, PLAIN)
            .or_else(|| Keycode::try_from(key.evdev + keys::X11_OFFSET).ok())
            .ok_or_else(|| HarnessError::unsupported("this key on this keyboard"))
    }

    /// The key for a character, and whether it needs the shift key.
    pub(crate) fn typed(&self, symbol: u32) -> Option<(Keycode, bool)> {
        self.with(symbol, PLAIN)
            .map(|code| (code, false))
            .or_else(|| self.with(symbol, SHIFTED).map(|code| (code, true)))
    }

    /// Keys that do nothing, which can stand for any character for a while.
    fn spare(&self) -> Vec<Keycode> {
        self.rows()
            .filter(|(_, row)| row.iter().all(|symbol| *symbol == NOTHING))
            .map(|(code, _)| code)
            .collect()
    }
}

/// The keys for one stretch of text. Characters without a key of their own
/// borrow one that does nothing.
pub(crate) struct Typing<'a> {
    server: &'a Server,
    map: Keymap,
    spare: Vec<Keycode>,
    borrowed: Vec<(u32, Keycode)>,
}

impl<'a> Typing<'a> {
    pub(crate) fn new(server: &'a Server) -> HarnessResult<Self> {
        let map = Keymap::read(server)?;
        let spare = map.spare();
        Ok(Self {
            server,
            map,
            spare,
            borrowed: Vec::new(),
        })
    }

    /// How many characters without a key fit into one stretch.
    pub(crate) fn room(&self) -> usize {
        self.spare.len()
    }

    pub(crate) fn needs_key(&self, symbol: u32) -> bool {
        self.map.typed(symbol).is_none()
    }

    /// Finds or makes the keys for all of `symbols`. The ones that earlier
    /// stretches borrowed are given back when they are needed again.
    pub(crate) fn keys(&mut self, symbols: &[u32]) -> HarnessResult<Vec<(Keycode, bool)>> {
        let mut taken: Vec<(u32, Keycode)> = Vec::new();
        for symbol in symbols {
            if self.map.typed(*symbol).is_some() || taken.iter().any(|(own, _)| own == symbol) {
                continue;
            }
            let known = self.borrowed.iter().find(|(own, _)| own == symbol).copied();
            if let Some(known) = known {
                taken.push(known);
            }
        }
        for symbol in symbols {
            if self.map.typed(*symbol).is_some() || taken.iter().any(|(own, _)| own == symbol) {
                continue;
            }
            let code = self
                .spare
                .iter()
                .find(|code| !taken.iter().any(|(_, used)| used == *code))
                .copied()
                .ok_or_else(|| {
                    HarnessError::unsupported("typing characters that this keyboard has no key for")
                })?;
            assign(self.server, code, *symbol)?;
            taken.push((*symbol, code));
            self.borrowed.retain(|(_, used)| *used != code);
            self.borrowed.push((*symbol, code));
        }
        self.server.settle()?;
        symbols
            .iter()
            .map(|symbol| {
                self.map
                    .typed(*symbol)
                    .or_else(|| {
                        let found = taken.iter().find(|(own, _)| own == symbol)?;
                        Some((found.1, false))
                    })
                    .ok_or_else(|| HarnessError::internal("a character without a key"))
            })
            .collect()
    }

    pub(crate) fn has_borrowed(&self) -> bool {
        !self.borrowed.is_empty()
    }
}

impl Drop for Typing<'_> {
    fn drop(&mut self) {
        for (_, code) in self.borrowed.drain(..) {
            let _ = assign(self.server, code, NOTHING);
        }
        let _ = self.server.settle();
    }
}

fn assign(server: &Server, code: Keycode, symbol: u32) -> HarnessResult<()> {
    server
        .x
        .change_keyboard_mapping(1, code, 2, &[symbol, symbol])
        .map(|_| ())
        .map_err(failed("lend a key"))
}

/// Turns caps lock off and picks the first layout, and puts both back.
pub(crate) struct Neutral<'a> {
    server: &'a Server,
    before: Option<(ModMask, xkb::Group)>,
}

impl<'a> Neutral<'a> {
    pub(crate) fn hold(server: &'a Server) -> HarnessResult<Self> {
        let state = xkb::get_state(&server.x, CORE)
            .map_err(failed("read the keyboard state"))?
            .reply()
            .map_err(failed("read the keyboard state"))?;
        let caps = state.locked_mods & ModMask::LOCK;
        let is_plain = caps == ModMask::from(0u16) && state.locked_group == xkb::Group::M1;
        let neutral = Self {
            server,
            before: (!is_plain).then_some((caps, state.locked_group)),
        };
        if neutral.before.is_some() {
            neutral.lock(ModMask::from(0u16), xkb::Group::M1)?;
            server.settle()?;
        }
        Ok(neutral)
    }

    fn lock(&self, caps: ModMask, group: xkb::Group) -> HarnessResult<()> {
        let none = ModMask::from(0u16);
        xkb::latch_lock_state(
            &self.server.x,
            CORE,
            ModMask::LOCK,
            caps,
            true,
            group,
            none,
            false,
            0,
        )
        .map(|_| ())
        .map_err(failed("set the keyboard state"))
    }
}

impl Drop for Neutral<'_> {
    fn drop(&mut self) {
        if let Some((caps, group)) = self.before {
            let _ = self.lock(caps, group);
            let _ = self.server.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_found_by_its_symbol_and_else_by_its_place() {
        let map = Keymap {
            first: 38,
            width: 2,
            symbols: vec![0x71, 0x51, 0, 0, 0x61, 0x41, 0x31, 0x21],
        };
        let letter = |symbol, evdev| Key { symbol, evdev };
        assert_eq!(map.code(letter(0x61, 30)).expect("a"), 40);
        assert_eq!(map.code(letter(0x7a, 44)).expect("z"), 52);
        assert_eq!(map.typed(0x41), Some((40, true)));
        assert_eq!(map.typed(0x21), Some((41, true)));
        assert_eq!(map.typed(0xd55c), None);
        assert_eq!(map.spare(), [39]);
        assert_eq!(map.plain(39), None);
        assert_eq!(map.plain(38), Some(0x71));
    }
}
