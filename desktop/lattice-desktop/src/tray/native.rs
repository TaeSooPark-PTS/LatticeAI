use std::sync::Arc;

use iced::futures::channel::mpsc::Sender;
use lattice_ui_core::i18n::{Language, Text};
use lattice_ui_core::light::Mark;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::{tell, Command, Picture};

pub struct Tray {
    icon: TrayIcon,
    plain: Picture,
    light: MenuItem,
    open: MenuItem,
    quit: MenuItem,
}

fn drawn(picture: &Picture, mark: Option<Mark>) -> Result<Icon, String> {
    let picture = picture.marked(mark);
    Icon::from_rgba(picture.rgba, picture.width, picture.height).map_err(|error| error.to_string())
}

impl Tray {
    pub(super) fn build(
        picture: Picture,
        language: Language,
        sender: Sender<Command>,
    ) -> Result<Self, String> {
        let words = |text: Text| MenuItem::new(text.of(language), true, None);
        let (open, quit) = (words(Text::TrayOpen), words(Text::TrayQuit));
        let light = MenuItem::new(Text::LightUnknown.of(language), false, None);
        let menu = Menu::new();
        menu.append_items(&[&light, &open, &quit])
            .map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(drawn(&picture, None)?)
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
            icon,
            plain: picture,
            light,
            open,
            quit,
        })
    }

    pub fn show(&self, language: Language, light: Text, mark: Option<Mark>) {
        // WHY: the words in the menu still tell what an icon that could not be changed does not.
        let _ = self.icon.set_icon(drawn(&self.plain, mark).ok());
        let light = light.of(language);
        let _ = self.icon.set_tooltip(Some(format!("Lattice AI · {light}")));
        self.light.set_text(light);
        self.open.set_text(Text::TrayOpen.of(language));
        self.quit.set_text(Text::TrayQuit.of(language));
    }
}
