use std::sync::Arc;

use iced::futures::channel::mpsc::Sender;
use lattice_ui_core::i18n::{Language, Text};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::{tell, Command, Picture};

pub struct Tray {
    _icon: TrayIcon,
    open: MenuItem,
    quit: MenuItem,
}

impl Tray {
    pub(super) fn build(
        picture: Picture,
        language: Language,
        sender: Sender<Command>,
    ) -> Result<Self, String> {
        let words = |text: Text| MenuItem::new(text.of(language), true, None);
        let (open, quit) = (words(Text::TrayOpen), words(Text::TrayQuit));
        let menu = Menu::new();
        menu.append_items(&[&open, &quit])
            .map_err(|error| error.to_string())?;
        let icon = Icon::from_rgba(picture.rgba, picture.width, picture.height)
            .map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_tooltip("Lattice AI")
            .build()
            .map_err(|error| error.to_string())?;
        let (opens, quits) = (open.id().clone(), quit.id().clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == opens {
                tell(&sender, Command::Open);
            } else if event.id == quits {
                tell(&sender, Command::Quit);
            }
        })));
        Ok(Self {
            _icon: icon,
            open,
            quit,
        })
    }

    pub fn speak(&self, language: Language) {
        self.open.set_text(Text::TrayOpen.of(language));
        self.quit.set_text(Text::TrayQuit.of(language));
    }
}
