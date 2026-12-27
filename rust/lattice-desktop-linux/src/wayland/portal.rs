//! Questions that the desktop itself puts to the person.
//!
//! Every method answers with a request, and the request ends with one signal.
//! The signal can come before the answer, so it is listened to first.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::Serialize;
use zbus::{
    Connection, DynamicType, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant,
};

use crate::bus::{self, failed};
use crate::caps::{CURSOR_METADATA, DEVICE_KEYBOARD, DEVICE_POINTER, SOURCE_WINDOW};
use crate::random;

pub(super) const PORTAL: &str = "org.freedesktop.portal.Desktop";
pub(super) const PATH: &str = "/org/freedesktop/portal/desktop";
pub(super) const REQUEST: &str = "org.freedesktop.portal.Request";
pub(super) const SESSION: &str = "org.freedesktop.portal.Session";
pub(super) const SCREEN_CAST: &str = "org.freedesktop.portal.ScreenCast";
pub(super) const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
pub(super) const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

/// How long the portal may take to take a question.
const TAKES: Duration = Duration::from_secs(10);
/// How long a step may take that shows nothing to the person.
const QUIET: Duration = Duration::from_secs(20);
/// How long a question may stay open.
const PERSON: Duration = Duration::from_secs(120);
const UNTIL_REVOKED: u32 = 2;
const NO_PARENT: &str = "";

pub(super) type Options<'a> = HashMap<&'a str, Variant<'a>>;
type Results = HashMap<String, OwnedVariant>;

/// One shared window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shared {
    /// The stream's number at the picture service.
    pub(crate) node: u32,
    /// The size of the window as the compositor counts it.
    pub(crate) size: Option<(i32, i32)>,
    /// Names the same area at the input server.
    pub(crate) mapping: Option<String>,
}

/// What the person allowed.
pub(crate) struct Granted {
    pub(crate) window: Shared,
    pub(crate) pictures: OwnedFd,
    pub(crate) input: Option<OwnedFd>,
    pub(crate) token: Option<String>,
}

/// What the person agreed to.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Keys {
    pub(super) hold: bool,
    pub(super) stop: bool,
}

pub(super) struct Portal {
    pub(super) bus: Connection,
    pub(super) owner: String,
    answers: MessageStream,
    name: String,
    asked: u32,
}

fn refused(reason: &str) -> HarnessError {
    HarnessError::denied("screen_share", reason)
}

fn text(results: &Results, name: &str) -> Option<String> {
    results
        .get(name)
        .and_then(|value| <&str>::try_from(value).ok())
        .map(str::to_string)
}

fn number(results: &Results, name: &str) -> Option<u32> {
    results
        .get(name)
        .and_then(|value| u32::try_from(value).ok())
}

impl Portal {
    pub(super) async fn open() -> HarnessResult<Self> {
        let bus = bus::session_within(TAKES).await?;
        let owner = owner(&bus).await?;
        let answers = bus::signals(&bus, &owner, REQUEST).await?;
        Ok(Self {
            bus,
            owner,
            answers,
            name: format!("lattice_{:x}", random::nonce()?.unsigned_abs()),
            asked: 0,
        })
    }

    fn next_token(&mut self) -> String {
        self.asked += 1;
        format!("{}_{}", self.name, self.asked)
    }

    /// Asks one question and waits for its end.
    pub(super) async fn ask<B: Serialize + DynamicType>(
        &mut self,
        (interface, method): (&str, &str),
        limit: Duration,
        body: impl FnOnce(String) -> B,
    ) -> HarnessResult<Results> {
        let token = self.next_token();
        let own = self
            .bus
            .unique_name()
            .map(|name| name.trim_start_matches(':').replace('.', "_"))
            .ok_or_else(|| HarnessError::internal("the bus gave this program no name"))?;
        let expected = format!("{PATH}/request/{own}/{token}");
        let path: OwnedObjectPath = self
            .bus
            .call_method(
                Some(self.owner.as_str()),
                PATH,
                Some(interface),
                method,
                &body(token),
            )
            .await
            .and_then(|reply| reply.body().deserialize())
            .map_err(failed(method))?;
        let answers = &mut self.answers;
        let answer = async {
            while let Some(signal) = bus::next(answers).await {
                let header = signal.header();
                let from = header.path().map(|path| path.as_str()).unwrap_or("");
                if (from == path.as_str() || from == expected)
                    && header.member().is_some_and(|name| name == "Response")
                {
                    return signal.body().deserialize::<(u32, Results)>().ok();
                }
            }
            None
        };
        match tokio::time::timeout(limit, answer).await {
            Ok(Some((0, results))) => Ok(results),
            Ok(Some((1, _))) => Err(refused("the person did not allow it")),
            Ok(_) => Err(HarnessError::backend(
                "portal",
                format!("{method} was ended by the desktop"),
                true,
            )),
            Err(_) => {
                let _ = self.close(&path, REQUEST).await;
                Err(refused("nobody answered the question"))
            }
        }
    }

    pub(super) async fn close(&self, path: &ObjectPath<'_>, interface: &str) -> HarnessResult<()> {
        self.bus
            .call_method(
                Some(self.owner.as_str()),
                path,
                Some(interface),
                "Close",
                &(),
            )
            .await
            .map(|_| ())
            .map_err(failed("close"))
    }

    pub(super) async fn session(&mut self, interface: &str) -> HarnessResult<OwnedObjectPath> {
        let results = self
            .ask((interface, "CreateSession"), QUIET, |token| {
                (Options::from([
                    ("session_handle_token", Variant::from(format!("{token}_s"))),
                    ("handle_token", Variant::from(token)),
                ]),)
            })
            .await?;
        text(&results, "session_handle")
            .and_then(|path| OwnedObjectPath::try_from(path).ok())
            .ok_or_else(|| HarnessError::backend("portal", "a session without a name", true))
    }

    async fn pipe(
        &self,
        (interface, method): (&str, &str),
        session: &OwnedObjectPath,
    ) -> HarnessResult<OwnedFd> {
        self.bus
            .call_method(
                Some(self.owner.as_str()),
                PATH,
                Some(interface),
                method,
                &(session, Options::new()),
            )
            .await
            .and_then(|reply| reply.body().deserialize::<zbus::OwnedFd>())
            .map(OwnedFd::from)
            .map_err(failed(method))
    }

    /// Lets the person pick one window. With `input`, the same question also
    /// covers the keyboard and the pointer.
    pub(super) async fn share(
        &mut self,
        session: &OwnedObjectPath,
        input: bool,
        token: Option<String>,
    ) -> HarnessResult<Granted> {
        let remembered = |request: String| {
            let mut options = Options::from([
                ("handle_token", Variant::from(request)),
                ("persist_mode", Variant::from(UNTIL_REVOKED)),
            ]);
            if let Some(token) = token {
                options.insert("restore_token", Variant::from(token));
            }
            options
        };
        let source = |options: &mut Options<'_>| {
            options.insert("types", Variant::from(SOURCE_WINDOW));
            options.insert("multiple", Variant::from(false));
            options.insert("cursor_mode", Variant::from(CURSOR_METADATA));
        };
        let interface = if input { REMOTE_DESKTOP } else { SCREEN_CAST };
        if input {
            self.ask((REMOTE_DESKTOP, "SelectDevices"), QUIET, |request| {
                let mut options = remembered(request);
                options.insert("types", Variant::from(DEVICE_KEYBOARD | DEVICE_POINTER));
                (session, options)
            })
            .await?;
            self.ask((SCREEN_CAST, "SelectSources"), QUIET, |request| {
                let mut options = Options::from([("handle_token", Variant::from(request))]);
                source(&mut options);
                (session, options)
            })
            .await?;
        } else {
            self.ask((SCREEN_CAST, "SelectSources"), QUIET, |request| {
                let mut options = remembered(request);
                source(&mut options);
                (session, options)
            })
            .await?;
        }
        let results = self
            .ask((interface, "Start"), PERSON, |request| {
                (
                    session,
                    NO_PARENT,
                    Options::from([("handle_token", Variant::from(request))]),
                )
            })
            .await?;
        let both = DEVICE_KEYBOARD | DEVICE_POINTER;
        let may_act =
            input && number(&results, "devices").is_some_and(|given| given & both == both);
        Ok(Granted {
            window: only_window(&results)?,
            pictures: self
                .pipe((SCREEN_CAST, "OpenPipeWireRemote"), session)
                .await?,
            input: if may_act {
                self.pipe((REMOTE_DESKTOP, "ConnectToEIS"), session)
                    .await
                    .ok()
            } else {
                None
            },
            token: text(&results, "restore_token"),
        })
    }

    /// Asks for a key that the person holds down while the pointer may move,
    /// and for a shortcut that stops everything.
    pub(super) async fn keys(&mut self, session: &OwnedObjectPath) -> HarnessResult<Keys> {
        let key = |about: &'static str, keys: &'static str| {
            Options::from([
                ("description", Variant::from(about)),
                ("preferred_trigger", Variant::from(keys)),
            ])
        };
        let wanted = vec![
            (HOLD, key("Lattice AI: hold to let it click", "Pause")),
            (STOP, key("Lattice AI: stop at once", STOP_KEYS)),
        ];
        let results = self
            .ask((SHORTCUTS, "BindShortcuts"), PERSON, |request| {
                (
                    session,
                    wanted,
                    NO_PARENT,
                    Options::from([("handle_token", Variant::from(request))]),
                )
            })
            .await?;
        let bound = results
            .get("shortcuts")
            .and_then(|value| value.try_clone().ok())
            .and_then(|value| Vec::<(String, Results)>::try_from(value).ok())
            .unwrap_or_default();
        let has = |wanted: &str| bound.iter().any(|(id, _)| id == wanted);
        Ok(Keys {
            hold: has(HOLD),
            stop: has(STOP),
        })
    }
}

/// The name of the key that has to be held down.
pub(super) const HOLD: &str = "hold-to-point";
/// The name of the shortcut that stops everything.
pub(super) const STOP: &str = "stop-at-once";
/// The same keys as on the other platforms, as a desktop spells them.
const STOP_KEYS: &str = "CTRL+ALT+LOGO+Escape";

async fn owner(bus: &Connection) -> HarnessResult<String> {
    let name = Some("org.freedesktop.DBus");
    let path = "/org/freedesktop/DBus";
    bus.call_method(name, path, name, "StartServiceByName", &(PORTAL, 0u32))
        .await
        .map_err(failed("find the desktop portal"))?;
    bus.call_method(name, path, name, "GetNameOwner", &PORTAL)
        .await
        .and_then(|reply| reply.body().deserialize())
        .map_err(failed("find the desktop portal"))
}

/// Refuses everything but one window. A desktop may ignore what was asked for.
fn only_window(results: &Results) -> HarnessResult<Shared> {
    let mut streams = results
        .get("streams")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Vec::<(u32, Results)>::try_from(value).ok())
        .unwrap_or_default();
    let (Some((node, about)), true) = (streams.pop(), streams.is_empty()) else {
        return Err(refused("not exactly one window was shared"));
    };
    if number(&about, "source_type") != Some(SOURCE_WINDOW) {
        return Err(refused("something other than a window was shared"));
    }
    Ok(Shared {
        node,
        size: about
            .get("size")
            .and_then(|value| value.try_clone().ok())
            .and_then(|value| <(i32, i32)>::try_from(value).ok()),
        mapping: text(&about, "mapping_id"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(kinds: &[Option<u32>]) -> Results {
        let streams: Vec<(u32, Options<'_>)> = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                let mut about = Options::from([
                    ("size", Variant::from((640i32, 480i32))),
                    ("mapping_id", Variant::from("area")),
                ]);
                if let Some(kind) = kind {
                    about.insert("source_type", Variant::from(*kind));
                }
                (index as u32 + 40, about)
            })
            .collect();
        let value = OwnedVariant::try_from(Variant::from(streams)).expect("value");
        Results::from([("streams".to_string(), value)])
    }

    #[test]
    fn one_window_is_taken_with_its_size_and_its_area() {
        let window = only_window(&results(&[Some(SOURCE_WINDOW)])).expect("window");
        assert_eq!(
            window,
            Shared {
                node: 40,
                size: Some((640, 480)),
                mapping: Some("area".into()),
            }
        );
    }

    /// The expected bytes come from zbus 5.19, which versions before 16.1.1 used.
    #[test]
    fn the_portal_gets_the_same_bytes_as_before() {
        fn sent<B: Serialize + DynamicType>(body: &B) -> (String, String) {
            let message = zbus::Message::method_call("/", "Any").build(body);
            let body = message.expect("message").body();
            let bytes = body.data().bytes().iter();
            let bytes: Vec<String> = bytes.map(|byte| format!("{byte:02x}")).collect();
            (body.signature().to_string(), bytes.concat())
        }
        let session = OwnedObjectPath::try_from("/a/b").expect("path");
        let request = Options::from([("handle_token", Variant::from("t_1".to_string()))]);
        let about = Options::from([("description", Variant::from("Lattice AI"))]);
        assert_eq!(
            sent(&(&session, vec![(STOP, about)], NO_PARENT, request)),
            (
                "(oa(sa{sv})sa{sv})".to_string(),
                concat!(
                    "040000002f612f62000000003b0000000c00000073746f702d61742d6f6e63650000000023000000",
                    "0b0000006465736372697074696f6e00017300000a0000004c617474696365204149000000000000",
                    "000000001c0000000c00000068616e646c655f746f6b656e0001730003000000745f3100",
                )
                .to_string()
            )
        );
        let kinds = Options::from([("types", Variant::from(SOURCE_WINDOW))]);
        assert_eq!(
            sent(&(&session, kinds)),
            (
                "(oa{sv})".to_string(),
                "040000002f612f6200000000140000000500000074797065730001750000000002000000"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_monitor_or_several_windows_are_refused() {
        const MONITOR: u32 = 1;
        const VIRTUAL: u32 = 4;
        for kinds in [
            &[][..],
            &[None],
            &[Some(MONITOR)],
            &[Some(VIRTUAL)],
            &[Some(SOURCE_WINDOW), Some(SOURCE_WINDOW)],
        ] {
            let error = only_window(&results(kinds)).expect_err("refused");
            assert!(!error.is_transient(), "{kinds:?}");
        }
        assert!(only_window(&Results::new()).is_err());
    }
}
