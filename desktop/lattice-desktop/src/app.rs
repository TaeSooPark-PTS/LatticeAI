//! The state of the application. It lives as long as the process, with or without a window.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iced::futures::channel::mpsc::{channel, Sender};
use iced::widget::operation::{focus, snap_to_end, AbsoluteOffset};
use iced::widget::{text_editor, Id};
use iced::{event, system, window, Event, Point, Size, Subscription, Task};
use lattice_egress::Method;
use lattice_ui_core::discovery::{data_dir, Host};
use lattice_ui_core::gateway::{Gateway, GatewayError};
use lattice_ui_core::handoff::{studio_route, Handoff};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::prefs::Prefs;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::{Cancellation, Microphone};
use lattice_ui_core::window::{Place, LEAST, USUAL};

use crate::panel::Places;
use crate::smoke::{self, Smoke};
use crate::tray::{Command, Tray};
use crate::{screens, view};

const ICON: &[u8] = include_bytes!("../../../static/icons/icon-192.png");
/// Answers only to an installation that the host knows, and says whether a person is signed in.
const WHO: &str = "/account/profile";
/// How long a browser gets to read the page that leads it to Web Studio.
const BROWSER: Duration = Duration::from_secs(30);
/// Whether a window is hidden instead of closed. wgpu-hal 27.0.4 never frees the layer of a closed
/// window on Metal, which costs its three pictures, 58 MB on a laptop screen, each time.
const KEEPS_WINDOW: bool = cfg!(target_os = "macos");
/// Wishes from the tray that may wait at the same time.
const WISHES: usize = 8;

#[derive(Debug, Clone)]
pub enum Message {
    Opened(window::Id),
    Window(window::Event),
    Hide { maximized: bool },
    Tray(Command),
    Go(Route),
    Scrolled(&'static str, AbsoluteOffset),
    Edit(text_editor::Action),
    Send,
    SwitchLanguage,
    ToggleDetails,
    CheckHost,
    Checked(Result<(), GatewayError>),
    Graphics(String),
    OpenStudio(Route),
    StudioOpened(u64),
    Dismiss,
    Shoot,
    Shot(window::Screenshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    Checking,
    Ready,
    Missing,
    Refused,
}

pub struct App {
    pub prefs: Prefs,
    pub size: Size,
    pub draft: text_editor::Content,
    pub messages: Vec<String>,
    pub details: bool,
    pub host: HostState,
    pub graphics: Option<String>,
    pub microphone: Microphone,
    /// The screen of Web Studio where a security key can approve what was refused here.
    pub needs_key: Option<Route>,
    pub notice: Option<Text>,
    dir: Option<PathBuf>,
    window: Option<window::Id>,
    hidden: bool,
    position: Option<Point>,
    gateway: Option<Arc<Gateway>>,
    places: Places,
    tray: Option<Tray>,
    wishes: Option<Sender<Command>>,
    handoff: Option<Handoff>,
    handoffs: u64,
    smoke: Option<Smoke>,
}

impl App {
    /// The state without a window, a tray or a file.
    pub fn blank() -> Self {
        Self {
            prefs: Prefs::default(),
            size: Size::new(USUAL.0, USUAL.1),
            draft: text_editor::Content::new(),
            messages: Vec::new(),
            details: true,
            host: HostState::Checking,
            graphics: None,
            microphone: Microphone::new(Cancellation::None),
            needs_key: None,
            notice: None,
            dir: None,
            window: None,
            hidden: false,
            position: None,
            gateway: None,
            places: Places::default(),
            tray: None,
            wishes: None,
            handoff: None,
            handoffs: 0,
            smoke: None,
        }
    }

    pub fn start() -> (Self, Task<Message>) {
        let dir = data_dir();
        let (sender, receiver) = channel(WISHES);
        let mut app = Self {
            prefs: dir.as_deref().map(Prefs::load).unwrap_or_default(),
            dir,
            wishes: Some(sender),
            smoke: smoke::asked().map(Smoke::new),
            ..Self::blank()
        };
        let script = if app.smoke.is_some() {
            smoke::script()
        } else {
            Task::none()
        };
        let tasks = [
            script,
            app.show(),
            app.check_host(),
            Task::run(receiver, Message::Tray),
        ];
        (app, Task::batch(tasks))
    }

    pub fn events(&self) -> Subscription<Message> {
        event::listen_with(|event, _, _| match event {
            Event::Window(
                event @ (window::Event::CloseRequested
                | window::Event::Moved(_)
                | window::Event::Resized(_)),
            ) => Some(Message::Window(event)),
            _ => None,
        })
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Opened(id) => return self.opened(id),
            Message::Window(event) => return self.window_event(event),
            Message::Hide { maximized } => return self.hide(maximized),
            Message::Tray(Command::Open) => return self.show(),
            Message::Tray(Command::Quit) => return self.quit(),
            Message::Go(route) => {
                self.prefs.route = route;
                return self.places.restore();
            }
            Message::Scrolled(id, offset) => self.places.keep(id, offset),
            Message::Edit(action) => self.draft.perform(action),
            Message::Send => return self.send(),
            Message::SwitchLanguage => {
                self.prefs.language = self.prefs.language.other();
                if let Some(tray) = &self.tray {
                    tray.speak(self.prefs.language);
                }
            }
            Message::ToggleDetails => self.details = !self.details,
            Message::CheckHost => return self.check_host(),
            Message::Checked(result) => self.checked(result),
            Message::Graphics(graphics) => self.graphics = Some(graphics),
            Message::OpenStudio(route) => return self.open_studio(route),
            Message::StudioOpened(turn) => {
                if turn == self.handoffs {
                    self.handoff = None;
                }
            }
            Message::Dismiss => {
                self.needs_key = None;
                self.notice = None;
            }
            Message::Shoot => {
                if let Some(id) = self.window {
                    return window::screenshot(id).map(Message::Shot);
                }
            }
            Message::Shot(picture) => {
                if let Some(smoke) = &mut self.smoke {
                    smoke.shot(&picture);
                }
            }
        }
        Task::none()
    }

    fn show(&mut self) -> Task<Message> {
        if let Some(id) = self.window {
            let back = if std::mem::take(&mut self.hidden) {
                if let Some(smoke) = &self.smoke {
                    smoke.returned();
                }
                window::set_mode(id, window::Mode::Windowed)
            } else {
                window::minimize(id, false)
            };
            return back.chain(window::gain_focus(id));
        }
        if let Some(smoke) = &mut self.smoke {
            smoke.asks_for_window();
        }
        let opening = Place::opening(self.prefs.place, &screens::all());
        self.size = opening.size.into();
        self.position = opening.position.map(Point::from);
        let (id, open) = window::open(window::Settings {
            size: self.size,
            min_size: Some(LEAST.into()),
            position: self
                .position
                .map_or(window::Position::Centered, window::Position::Specific),
            maximized: opening.maximized,
            exit_on_close_request: false,
            icon: window::icon::from_file_data(ICON, None).ok(),
            ..window::Settings::default()
        });
        self.window = Some(id);
        open.map(Message::Opened)
    }

    fn opened(&mut self, id: window::Id) -> Task<Message> {
        if let Some(sender) = self.wishes.take() {
            self.tray = Tray::new(self.prefs.language, sender).ok();
        }
        if let Some(smoke) = &self.smoke {
            smoke.opened(self.tray.is_some());
        }
        Task::batch([
            window::gain_focus(id),
            self.places.restore(),
            focus(Id::new(view::COMPOSER)),
            system::information().map(|found| {
                Message::Graphics(format!(
                    "{} · {}",
                    found.graphics_backend, found.graphics_adapter
                ))
            }),
        ])
    }

    fn window_event(&mut self, event: window::Event) -> Task<Message> {
        match event {
            window::Event::Moved(position) => self.position = Some(position),
            window::Event::Resized(size) => self.size = size,
            window::Event::CloseRequested => {
                if let Some(id) = self.window {
                    return window::is_maximized(id).map(|maximized| Message::Hide { maximized });
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// Lets the window go and stays in the tray. Without a tray nobody could come back, so then
    /// the application ends.
    fn hide(&mut self, maximized: bool) -> Task<Message> {
        self.keep_place(maximized);
        if self.tray.is_none() {
            return self.quit();
        }
        if let Some(smoke) = &self.smoke {
            smoke.hidden(self.size, self.position);
        }
        self.save();
        if KEEPS_WINDOW {
            self.hidden = true;
            return self
                .window
                .map_or_else(Task::none, |id| window::set_mode(id, window::Mode::Hidden));
        }
        self.window.take().map_or_else(Task::none, window::close)
    }

    fn keep_place(&mut self, maximized: bool) {
        // WHY: macOS calls a window that merely fills the screen maximized.
        let maximized = maximized && !cfg!(target_os = "macos");
        self.prefs.place = Some(match self.prefs.place {
            Some(place) if maximized => Place {
                maximized: true,
                ..place
            },
            _ => Place {
                position: self.position.map(|at| (at.x, at.y)),
                size: (self.size.width, self.size.height),
                maximized,
            },
        });
    }

    fn save(&mut self) {
        if let Some(dir) = &self.dir {
            // WHY: a lost window position is not worth a message to the person.
            let _ = self.prefs.save(dir);
        }
    }

    fn quit(&mut self) -> Task<Message> {
        if self.window.is_some() && self.tray.is_some() {
            self.keep_place(false);
        }
        self.save();
        self.handoff = None;
        self.tray = None;
        iced::exit()
    }

    fn send(&mut self) -> Task<Message> {
        let text = self.draft.text();
        let text = text.trim();
        if text.is_empty() {
            return Task::none();
        }
        self.messages.push(text.to_owned());
        self.draft = text_editor::Content::new();
        snap_to_end(Id::new(Route::Brain.path()))
    }

    fn check_host(&mut self) -> Task<Message> {
        self.host = HostState::Checking;
        self.gateway = Host::find()
            .and_then(|host| Gateway::new(host).ok())
            .map(Arc::new);
        let Some(gateway) = self.gateway.clone() else {
            self.host = HostState::Missing;
            return Task::none();
        };
        Task::perform(
            async move { gateway.send(Method::GET, WHO, None).await.map(|_| ()) },
            Message::Checked,
        )
    }

    fn checked(&mut self, result: Result<(), GatewayError>) {
        self.host = match result {
            Ok(()) | Err(GatewayError::SignInRequired) => HostState::Ready,
            Err(GatewayError::Unreachable) => HostState::Missing,
            Err(GatewayError::NeedsSecurityKey { path }) => {
                self.needs_key = Some(studio_route(&path));
                HostState::Ready
            }
            Err(
                GatewayError::NotPaired | GatewayError::Refused { .. } | GatewayError::Malformed,
            ) => HostState::Refused,
        };
    }

    fn open_studio(&mut self, route: Route) -> Task<Message> {
        self.needs_key = None;
        self.handoff = None;
        let (Some(dir), Some(gateway)) = (&self.dir, &self.gateway) else {
            self.notice = Some(Text::HostMissing);
            return Task::none();
        };
        let opened = Handoff::prepare(dir, gateway.host(), route)
            .and_then(|handoff| handoff.open().map(|()| handoff));
        match opened {
            Ok(handoff) => self.handoff = Some(handoff),
            Err(_) => {
                self.notice = Some(Text::StudioFailed);
                return Task::none();
            }
        }
        self.handoffs += 1;
        let turn = self.handoffs;
        Task::perform(tokio::time::sleep(BROWSER), move |()| {
            Message::StudioOpened(turn)
        })
    }
}

#[cfg(test)]
mod tests;
