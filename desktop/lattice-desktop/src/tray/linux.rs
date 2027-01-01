use iced::futures::channel::mpsc::Sender;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use lattice_ui_core::i18n::{Language, Text};

use super::{tell, Command, Picture};

struct Item {
    icon: ksni::Icon,
    language: Language,
    sender: Sender<Command>,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "ai.lattice.desktop".into()
    }

    fn title(&self) -> String {
        "Lattice AI".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        tell(&self.sender, Command::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        [
            (Text::TrayOpen, Command::Open),
            (Text::TrayQuit, Command::Quit),
        ]
        .into_iter()
        .map(|(text, command)| {
            StandardItem {
                label: text.of(self.language).into(),
                activate: Box::new(move |item: &mut Self, _| tell(&item.sender, command)),
                ..StandardItem::default()
            }
            .into()
        })
        .collect()
    }
}

pub struct Tray(Handle<Item>);

impl Tray {
    pub(super) fn build(
        picture: Picture,
        language: Language,
        sender: Sender<Command>,
    ) -> Result<Self, String> {
        let mut data = picture.rgba;
        for pixel in data.chunks_exact_mut(4) {
            pixel.rotate_right(1);
        }
        let icon = ksni::Icon {
            width: picture.width as i32,
            height: picture.height as i32,
            data,
        };
        let item = Item {
            icon,
            language,
            sender,
        };
        item.spawn().map(Self).map_err(|error| error.to_string())
    }

    pub fn speak(&self, language: Language) {
        self.0.update(|item| item.language = language);
    }
}
