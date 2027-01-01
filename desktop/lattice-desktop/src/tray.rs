//! The icon in the menu bar or the notification area, which outlives every window.

use iced::futures::channel::mpsc::Sender;
use lattice_ui_core::i18n::Language;
use lattice_ui_core::light::{dotted, Mark};

#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "tray/native.rs")]
mod platform;

pub use platform::Tray;

const ICON: &[u8] = include_bytes!("../../../static/icons/favicon-32.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    Quit,
}

#[derive(Clone)]
struct Picture {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

fn picture() -> Result<Picture, String> {
    let icon = image::load_from_memory(ICON).map_err(|error| error.to_string())?;
    let icon = icon.into_rgba8();
    let (width, height) = icon.dimensions();
    Ok(Picture {
        rgba: icon.into_raw(),
        width,
        height,
    })
}

impl Picture {
    fn marked(&self, mark: Option<Mark>) -> Self {
        Self {
            rgba: dotted(&self.rgba, self.width, self.height, mark),
            ..*self
        }
    }
}

/// Tells the application. A full queue means that it already has the same wish.
fn tell(sender: &Sender<Command>, command: Command) {
    let _ = sender.clone().try_send(command);
}

impl Tray {
    /// Must be called on the main thread while the event loop runs.
    pub fn new(language: Language, sender: Sender<Command>) -> Result<Self, String> {
        Self::build(picture()?, language, sender)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_can_be_drawn() {
        let picture = picture().unwrap();
        assert_eq!(
            picture.rgba.len(),
            (picture.width * picture.height * 4) as usize
        );
    }
}
