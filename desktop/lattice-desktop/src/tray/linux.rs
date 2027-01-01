use iced::futures::channel::mpsc::Sender;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use lattice_ui_core::i18n::{Language, Text};
use lattice_ui_core::light::Mark;

use super::{tell, Command, Picture};

struct Item {
    plain: Picture,
    mark: Option<Mark>,
    light: Text,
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
        let mut picture = self.plain.marked(self.mark);
        for pixel in picture.rgba.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1);
        }
        vec![ksni::Icon {
            width: picture.width as i32,
            height: picture.height as i32,
            data: picture.rgba,
        }]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Lattice AI".into(),
            description: self.light.of(self.language).into(),
            ..ksni::ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        tell(&self.sender, Command::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let light = StandardItem {
            label: self.light.of(self.language).into(),
            enabled: false,
            ..StandardItem::default()
        };
        let commands = [
            (Text::TrayOpen, Command::Open),
            (Text::TrayQuit, Command::Quit),
        ];
        let commands = commands.map(|(text, command)| StandardItem {
            label: text.of(self.language).into(),
            activate: Box::new(move |item: &mut Self, _| tell(&item.sender, command)),
            ..StandardItem::default()
        });
        std::iter::once(light)
            .chain(commands)
            .map(Into::into)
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
        let item = Item {
            plain: picture,
            mark: None,
            light: Text::LightUnknown,
            language,
            sender,
        };
        item.spawn().map(Self).map_err(|error| error.to_string())
    }

    pub fn show(&self, language: Language, light: Text, mark: Option<Mark>) {
        self.0.update(|item| {
            item.language = language;
            item.light = light;
            item.mark = mark;
        });
    }
}
