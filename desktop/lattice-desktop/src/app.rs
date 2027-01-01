//! The state of the application. It lives as long as the process, with or without a window.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::widget::operate;
use iced::futures::channel::mpsc::{channel, Sender};
use iced::futures::{stream, SinkExt, Stream};
use iced::keyboard::{self, key::Named, Key};
use iced::stream::channel as flow;
use iced::widget::operation::{focus, snap_to_end, AbsoluteOffset};
use iced::widget::{text_editor, Id};
use iced::{event, system, task, window, Event, Point, Size, Subscription, Task};
use lattice_egress::Method;
use lattice_ui_a11y::{self as a11y, Ask, Page};
use lattice_ui_core::chat::{Piece, Reply, Resumed, Talk};
use lattice_ui_core::discovery::{data_dir, Host};
use lattice_ui_core::gateway::{Gateway, GatewayError};
use lattice_ui_core::handoff::{studio_route, Handoff};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::light::Light;
use lattice_ui_core::prefs::Prefs;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::{News, Wish};
use lattice_ui_core::window::{Place, LEAST, USUAL};
use lattice_ui_wgpu::{Model, Scene};

use serde_json::Value;

use crate::panel::Places;
use crate::smoke::{self, Smoke};
use crate::tray::{Command, Tray};
use crate::voice::{self, Failure, Phase, Voice};
use crate::{screens, view};

const ICON: &[u8] = include_bytes!("../../../static/icons/icon-192.png");
const NAME: &str = "Lattice AI";
const BRAIN: &[u8] = include_bytes!("../../../frontend/src/assets/spatial/brain-core.glb");
/// How long to wait before a host that did not answer is asked again.
const AGAIN: Duration = Duration::from_secs(5);
/// How far the measured graph turns in a second.
const SPIN: f32 = 0.6;
/// Answers only to an installation that the host knows, and says whether a person is signed in.
const WHO: &str = "/account/profile";
/// How long a browser gets to read the page that leads it to Web Studio.
const BROWSER: Duration = Duration::from_secs(30);
/// Wishes from the tray or a screen reader that may wait at the same time.
const WISHES: usize = 8;
/// Parts of an answer that may wait for the screen.
const PIECES: usize = 64;

#[derive(Debug, Clone)]
pub enum Message {
    Opened(window::Id),
    Window(window::Event),
    Hide { maximized: bool },
    Tray(Command),
    Go(Route),
    Scrolled(&'static str, AbsoluteOffset, bool),
    Edit(text_editor::Action),
    Send,
    Heard(Vec<Piece>),
    Answered(Result<(), GatewayError>),
    StopAnswer,
    Voice(voice::Event),
    Decide { turn: usize, approve: bool },
    Decided(usize, Result<Resumed, GatewayError>),
    SwitchLanguage,
    SwitchShade,
    Copy(usize),
    ToggleDetails,
    CheckHost,
    Checked(Result<(), GatewayError>),
    Graphics(String),
    OpenStudio(Route),
    StudioOpened(u64),
    Dismiss,
    Shoot,
    Shot(window::Screenshot),
    Light(Option<Light>),
    Focus { forward: bool },
    Read(Page<Message>),
    Asked(Ask),
    Measure(bool),
    Frame(Instant),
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
    pub talk: Talk,
    pub details: bool,
    pub host: HostState,
    pub graphics: Option<String>,
    pub voice: Voice,
    /// The answer that was copied last.
    pub copied: Option<usize>,
    /// The screen of Web Studio where a security key can approve what was refused here.
    pub needs_key: Option<Route>,
    pub notice: Option<Text>,
    answer: Option<task::Handle>,
    /// Whether the conversation stays at its end while it grows.
    follows: bool,
    dir: Option<PathBuf>,
    window: Option<window::Id>,
    position: Option<Point>,
    gateway: Option<Arc<Gateway>>,
    places: Places,
    tray: Option<Tray>,
    wishes: Option<Sender<Command>>,
    handoff: Option<Handoff>,
    handoffs: u64,
    smoke: Option<Smoke>,
    light: Option<Light>,
    watch: Option<task::Handle>,
    scale: f32,
    page: Option<Page<Message>>,
    asks: Option<Sender<Ask>>,
    /// Invented nodes, only for a measurement.
    pub scene: Option<Arc<Scene>>,
    frames: Option<Vec<Instant>>,
}

/// Asks the host what it does to this computer, and again as soon as that changed. Without an
/// answer it says so every few seconds.
fn watch(gateway: Option<Arc<Gateway>>) -> impl Stream<Item = Option<Light>> {
    stream::unfold((None, false), move |(known, rests)| {
        let gateway = gateway.clone();
        async move {
            if rests {
                tokio::time::sleep(AGAIN).await;
            }
            let light = match gateway {
                Some(gateway) => {
                    let question = Light::question(known);
                    let answer = gateway.send(Method::GET, &question, None).await;
                    answer.ok().and_then(Light::read)
                }
                None => None,
            };
            let rests = light.is_none();
            let known = light.as_ref().map(|light| light.seq);
            Some((light, (known, rests)))
        }
    })
}

/// Passes an answer on to the screen as it arrives.
async fn relay(
    gateway: &Gateway,
    question: &Value,
    tell: &mut Sender<Message>,
) -> Result<(), GatewayError> {
    let mut reply = Reply::ask(gateway, question).await?;
    while let Some(pieces) = reply.next().await? {
        // WHY: the receiver goes away only together with this task.
        let _ = tell.send(Message::Heard(pieces)).await;
    }
    Ok(())
}

/// Reads the window again for the screen reader, after `before`.
fn read_after(before: Task<Page<Message>>) -> Task<Message> {
    before.chain(operate(a11y::read())).map(Message::Read)
}

impl App {
    /// The state without a window, a tray or a file.
    pub fn blank() -> Self {
        Self {
            prefs: Prefs::default(),
            size: Size::new(USUAL.0, USUAL.1),
            draft: text_editor::Content::new(),
            talk: Talk::default(),
            details: true,
            host: HostState::Checking,
            graphics: None,
            voice: Voice::default(),
            needs_key: None,
            notice: None,
            answer: None,
            copied: None,
            follows: true,
            dir: None,
            window: None,
            position: None,
            gateway: None,
            places: Places::default(),
            tray: None,
            wishes: None,
            handoff: None,
            handoffs: 0,
            smoke: None,
            light: None,
            watch: None,
            scale: 1.0,
            page: None,
            asks: None,
            scene: None,
            frames: None,
        }
    }

    pub fn start() -> (Self, Task<Message>) {
        let dir = data_dir();
        let (sender, receiver) = channel(WISHES);
        let (asks, asked) = channel(WISHES);
        let mut app = Self {
            prefs: dir.as_deref().map(Prefs::load).unwrap_or_default(),
            dir,
            wishes: Some(sender),
            asks: Some(asks),
            smoke: smoke::asked().map(Smoke::new),
            ..Self::blank()
        };
        if let Some(count) = smoke::sample() {
            app.load(count);
        }
        if let Some(question) = smoke::question() {
            app.draft = text_editor::Content::with_text(&question);
        }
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
            Task::run(asked, Message::Asked),
        ];
        (app, Task::batch(tasks))
    }

    pub fn events(&self) -> Subscription<Message> {
        let events = event::listen_with(|event, status, _| match event {
            Event::Window(
                event @ (window::Event::CloseRequested
                | window::Event::Moved(_)
                | window::Event::Resized(_)
                | window::Event::Rescaled(_)
                | window::Event::Focused
                | window::Event::Unfocused),
            ) => Some(Message::Window(event)),
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modifiers,
                ..
            }) if status == event::Status::Ignored => match key {
                Named::Tab => Some(Message::Focus {
                    forward: !modifiers.shift(),
                }),
                Named::Escape => Some(Message::Dismiss),
                _ => None,
            },
            _ => None,
        });
        if self.frames.is_some() {
            Subscription::batch([events, window::frames().map(Message::Frame)])
        } else {
            events
        }
    }

    fn asks_something(&self) -> bool {
        self.needs_key.is_some() || self.notice.is_some()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let changes = !matches!(
            message,
            Message::Read(_) | Message::Frame(_) | Message::Light(_)
        );
        let asked = self.asks_something();
        let task = self.handle(message);
        if !changes || self.window.is_none() {
            return task;
        }
        let first = if self.asks_something() && !asked {
            operate(a11y::step::<Message, _>(true))
        } else {
            Task::none()
        };
        Task::batch([task, read_after(first)])
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Light(light) => {
                let lost = light.is_none();
                self.shine(light);
                let known = self.gateway.as_ref().map(|gateway| gateway.host());
                if lost && Host::find().as_ref() != known {
                    return self.check_host();
                }
            }
            Message::Focus { forward } => {
                return read_after(operate(a11y::step::<Message, _>(forward)));
            }
            Message::Read(page) => {
                a11y::show(page.update(NAME, self.scale));
                self.page = Some(page);
            }
            Message::Asked(Ask::Press(node)) => {
                let message = self.page.as_ref().and_then(|page| page.press(node));
                return message.map_or_else(Task::none, |message| self.handle(message));
            }
            Message::Asked(Ask::Focus(node)) => {
                let place = self.page.as_ref().and_then(|page| page.place(node));
                return place.map_or_else(Task::none, |place| {
                    read_after(operate(a11y::focus_at(place)))
                });
            }
            Message::Measure(on) => self.measure(on),
            Message::Frame(at) => {
                if let Some(frames) = &mut self.frames {
                    frames.push(at);
                }
            }
            Message::Opened(id) => return self.opened(id),
            Message::Window(event) => return self.window_event(event),
            Message::Hide { maximized } => return self.hide(maximized),
            Message::Tray(Command::Open) => return self.show(),
            Message::Tray(Command::Quit) => return self.quit(),
            Message::Go(route) => {
                self.prefs.route = route;
                return self.places.restore();
            }
            Message::Scrolled(id, offset, ends) => {
                let before = self.places.keep(id, offset);
                if id == Route::Brain.path() {
                    // WHY: new words also move the end away, and only a person moves back.
                    self.follows = ends || (self.follows && offset.y >= before.y);
                }
            }
            Message::Edit(action) => self.draft.perform(action),
            Message::Send => return self.send(),
            Message::Heard(pieces) => {
                if let Some(smoke) = &self.smoke {
                    smoke.heard(&pieces);
                }
                self.talk.hear(pieces);
                return self.follow();
            }
            Message::Answered(result) => {
                let trouble = result.err().map(|error| self.trouble(error));
                let task = self.finish(trouble);
                self.read_aloud();
                return task;
            }
            Message::Voice(event) => return self.voice_event(event),
            Message::StopAnswer => {
                if self.talk.is_answering() {
                    return self.finish(Some(self.say(Text::Stopped)));
                }
            }
            Message::Decide { turn, approve } => return self.decide(turn, approve),
            Message::Decided(turn, result) => {
                let result = result.map_err(|error| Some(self.trouble(error)));
                self.talk.decided(turn, result);
                return self.follow();
            }
            Message::SwitchShade => self.prefs.shade = self.prefs.shade.other(),
            Message::Copy(at) => {
                if let Some(turn) = self.talk.turns.get(at) {
                    self.copied = Some(at);
                    return iced::clipboard::write(turn.text.clone());
                }
            }
            Message::SwitchLanguage => {
                self.prefs.language = self.prefs.language.other();
                self.tell_tray();
                if let Some(gateway) = &self.gateway {
                    gateway.speak(self.prefs.language);
                }
            }
            Message::ToggleDetails => self.details = !self.details,
            Message::CheckHost => return self.check_host(),
            Message::Checked(result) => self.checked(result),
            Message::Graphics(graphics) => {
                if let Some(smoke) = &self.smoke {
                    smoke.drawn_by(&graphics);
                }
                self.graphics = Some(graphics);
            }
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
            return window::minimize(id, false).chain(window::gain_focus(id));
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
            visible: false,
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
        self.tell_tray();
        if let Some(smoke) = &self.smoke {
            smoke.opened(self.tray.is_some());
        }
        let asks = self.asks.clone();
        // WHY: Windows accepts the tree of a window only before it is visible.
        let visible = window::run(id, move |window| {
            asks.is_some_and(|asks| a11y::attach(window, asks))
        })
        .discard()
        .chain(window::set_mode(id, window::Mode::Windowed))
        .chain(window::gain_focus(id));
        Task::batch([
            visible,
            window::scale_factor(id).map(|scale| Message::Window(window::Event::Rescaled(scale))),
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
            window::Event::Rescaled(scale) => self.scale = scale,
            window::Event::Focused => a11y::focused(true),
            window::Event::Unfocused => {
                a11y::focused(false);
                self.voice.hold(false);
            }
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
        self.voice.end(None);
        self.keep_place(maximized);
        if self.tray.is_none() && self.smoke.is_none() {
            return self.quit();
        }
        if let Some(smoke) = &self.smoke {
            smoke.hidden(self.size, self.position);
        }
        self.save();
        a11y::detach();
        self.page = None;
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
        self.watch = None;
        a11y::detach();
        self.tray = None;
        iced::exit()
    }

    fn send(&mut self) -> Task<Message> {
        let text = self.draft.text();
        let text = text.trim();
        if text.is_empty() || self.talk.is_answering() {
            return Task::none();
        }
        self.draft = text_editor::Content::new();
        self.ask(text, false)
    }

    fn ask(&mut self, text: &str, spoken: bool) -> Task<Message> {
        let question = self.talk.begin(text, spoken);
        self.voice.answers = spoken;
        self.follows = true;
        let Some(gateway) = self.gateway.clone() else {
            let trouble = self.trouble(GatewayError::Unreachable);
            return self.finish(Some(trouble));
        };
        let answer = flow(PIECES, async move |mut tell: Sender<Message>| {
            let result = relay(&gateway, &question, &mut tell).await;
            let _ = tell.send(Message::Answered(result)).await;
        });
        let (answer, handle) = Task::stream(answer).abortable();
        self.answer = Some(handle.abort_on_drop());
        Task::batch([answer, self.follow()])
    }

    /// Ends the answer, also on the host if it still writes.
    fn finish(&mut self, trouble: Option<String>) -> Task<Message> {
        self.answer = None;
        if let Some(smoke) = &self.smoke {
            smoke.answered(trouble.as_deref());
        }
        self.talk.end(trouble);
        self.follow()
    }

    fn follow(&self) -> Task<Message> {
        if self.follows {
            snap_to_end(Id::new(Route::Brain.path()))
        } else {
            Task::none()
        }
    }

    fn decide(&mut self, turn: usize, approve: bool) -> Task<Message> {
        let Some(gateway) = self.gateway.clone() else {
            return Task::none();
        };
        let Some(approval) = self.talk.decide(turn) else {
            return Task::none();
        };
        Task::perform(
            async move { approval.answer(&gateway, approve).await },
            move |result| Message::Decided(turn, result),
        )
    }

    /// Lets the host read the answer to a spoken question.
    fn read_aloud(&mut self) {
        if !std::mem::take(&mut self.voice.answers) {
            return;
        }
        if let Some(answer) = self.talk.last_answer() {
            self.voice.wish(Wish::Speak {
                text: answer.to_owned(),
                conversation: self.talk.id().map(ToOwned::to_owned),
            });
        }
    }

    fn voice_event(&mut self, event: voice::Event) -> Task<Message> {
        match event {
            voice::Event::Start if self.voice.is_off() => {
                let Some(gateway) = self.gateway.clone() else {
                    self.voice.end(Some(Text::HostMissing));
                    return Task::none();
                };
                let started = self.voice.start(gateway, self.prefs.language);
                return started.map(Message::Voice);
            }
            voice::Event::Start => {}
            voice::Event::End => self.voice.end(None),
            voice::Event::TalkKey(down) => self.voice.hold(down),
            voice::Event::GoOn => self.voice.wish(Wish::GoOn),
            voice::Event::News(news) => return self.news(news),
            voice::Event::Ended(result) => {
                let notice = result.err().map(|failure| {
                    if let Failure::Host(error) = &failure {
                        let _ = self.trouble(error.clone());
                    }
                    failure.words()
                });
                self.voice.end(notice);
            }
        }
        Task::none()
    }

    fn news(&mut self, news: News) -> Task<Message> {
        match news {
            News::Level(level) => self.voice.level = level,
            News::On(echo) => self.voice.phase = Phase::On(echo),
            News::Hearing(hearing) => {
                self.voice.hearing = hearing;
                if hearing {
                    self.voice.partial.clear();
                    self.voice.notice = None;
                    self.voice.answers = false;
                    return self.handle(Message::StopAnswer);
                }
            }
            News::Partial(words) => self.voice.partial = words,
            News::Said(words) => {
                self.voice.partial.clear();
                if !self.talk.is_answering() {
                    return self.ask(&words, true);
                }
            }
            News::Stopped(stopped) => self.voice.stopped = stopped,
            News::Dead => self.voice.notice = Some(Text::VoiceDead),
            News::NotHeard => self.voice.notice = Some(Text::VoiceNotHeard),
            News::NotSpoken => self.voice.notice = Some(Text::VoiceNotSpoken),
        }
        Task::none()
    }

    fn say(&self, words: Text) -> String {
        words.of(self.prefs.language).to_owned()
    }

    /// What to tell about an error. Whatever needs a security key goes on in the browser.
    fn trouble(&mut self, error: GatewayError) -> String {
        match error {
            GatewayError::NeedsSecurityKey { path } => {
                self.needs_key = Some(studio_route(&path));
                self.say(Text::KeyTitle)
            }
            GatewayError::Refused(refusal) if !refusal.detail.is_empty() => refusal.detail,
            GatewayError::Refused(refusal) => {
                let code = refusal.code.unwrap_or_default();
                format!("{} {} {code}", self.say(Text::Broken), refusal.status)
            }
            GatewayError::Unreachable => self.say(Text::HostMissing),
            GatewayError::NotPaired => self.say(Text::HostRefused),
            GatewayError::SignInRequired => self.say(Text::SignIn),
            GatewayError::Interrupted => self.say(Text::Interrupted),
            GatewayError::Malformed => self.say(Text::Broken),
        }
    }

    fn check_host(&mut self) -> Task<Message> {
        self.host = HostState::Checking;
        self.gateway = Host::find()
            .and_then(|host| Gateway::new(host).ok())
            .inspect(|gateway| gateway.speak(self.prefs.language))
            .map(Arc::new);
        let (light, watch) = Task::run(watch(self.gateway.clone()), Message::Light).abortable();
        self.watch = Some(watch.abort_on_drop());
        let Some(gateway) = self.gateway.clone() else {
            self.host = HostState::Missing;
            return light;
        };
        let who = Task::perform(
            async move { gateway.send(Method::GET, WHO, None).await.map(|_| ()) },
            Message::Checked,
        );
        Task::batch([who, light])
    }

    fn shine(&mut self, light: Option<Light>) {
        if light == self.light {
            return;
        }
        self.light = light;
        if let Some(smoke) = &self.smoke {
            smoke.shines(self.light.as_ref());
        }
        self.tell_tray();
    }

    fn tell_tray(&self) {
        let words = self.light.as_ref().map_or(Text::LightUnknown, Light::words);
        let mark = self.light.as_ref().and_then(Light::mark);
        if let Some(tray) = &self.tray {
            tray.show(self.prefs.language, words, mark);
        }
    }

    fn load(&mut self, count: usize) {
        self.scene = Model::read(BRAIN)
            .ok()
            .map(|brain| Arc::new(Scene::sample(count, brain)));
        self.prefs.route = Route::Memory;
    }

    /// How far the measured graph has turned by now.
    pub fn turn(&self) -> f32 {
        let began = self.frames.as_ref().and_then(|frames| frames.first());
        began.map_or(0.0, |began| began.elapsed().as_secs_f32() * SPIN)
    }

    fn measure(&mut self, on: bool) {
        if on {
            self.load(smoke::NODES);
            self.frames = Some(Vec::new());
            return;
        }
        let frames = self.frames.take().unwrap_or_default();
        if let (Some(smoke), Some(scene)) = (&self.smoke, &self.scene) {
            smoke.measured(scene.len(), &frames);
        }
        self.scene = None;
        self.prefs.route = Route::Brain;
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
                GatewayError::NotPaired
                | GatewayError::Refused(_)
                | GatewayError::Interrupted
                | GatewayError::Malformed,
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
