//! The question a person answers, shown by the desktop itself. No web view and
//! no page can reach it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use lattice_control_core::panel::{self, PanelText};
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{PanelAnswer, Question};
use lattice_harness_api::{HarnessError, HarnessResult};
use zbus::zvariant::Value;
use zbus::Connection;

use crate::bus::{self, failed};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const OPEN: Duration = Duration::from_secs(55);
/// A press this early was meant for something else.
const SETTLE: Duration = Duration::from_millis(500);
const LONGEST: usize = 1_500;
const CRITICAL: u8 = 2;
const REFUSE: &str = "refuse";
const ALLOW: &str = "allow";

const NOBODY: PanelAnswer = PanelAnswer {
    approved: false,
    input: InputOrigin::Own,
};

/// Whether the first language of the session is Korean.
fn korean(setting: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(setting)
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("ko"))
}

/// Bodies are read as markup by some desktops, so nothing in one may count as
/// a tag.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn call<B, T>(bus: &Connection, method: &str, body: &B) -> HarnessResult<T>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    T: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    bus.call_method(Some(NAME), PATH, Some(NAME), method, body)
        .await
        .and_then(|reply| reply.body().deserialize())
        .map_err(failed("show the question"))
}

async fn show(text: &PanelText, by_hand: &(dyn Fn() -> bool + Sync)) -> HarnessResult<PanelAnswer> {
    let bus = bus::session().await?;
    let can: Vec<String> = call(&bus, "GetCapabilities", &()).await?;
    let has = |name: &str| can.iter().any(|own| own == name);
    if !has("actions") || !has("body") {
        return Err(HarnessError::unsupported(
            "a desktop whose messages have no buttons",
        ));
    }
    let owner: String = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &NAME,
        )
        .await
        .and_then(|reply| reply.body().deserialize())
        .map_err(failed("show the question"))?;
    let mut answers = bus::signals(&bus, &owner, NAME).await?;
    let body = if has("body-markup") {
        escaped(&text.body)
    } else {
        text.body.clone()
    };
    let hints: HashMap<&str, Value<'_>> = HashMap::from([
        ("urgency", Value::from(CRITICAL)),
        ("transient", Value::from(true)),
    ]);
    let actions = [REFUSE, text.refuse, ALLOW, text.allow];
    let shown: u32 = call(
        &bus,
        "Notify",
        &(
            "Lattice AI",
            0u32,
            "dialog-question",
            text.title.as_str(),
            body.as_str(),
            &actions[..],
            hints,
            0i32,
        ),
    )
    .await?;
    let since = Instant::now();
    let answer = async {
        while let Some(signal) = bus::next(&mut answers).await {
            let header = signal.header();
            let name = header.member().map(|name| name.as_str()).unwrap_or("");
            match name {
                "ActionInvoked" => {
                    let Ok((id, action)) = signal.body().deserialize::<(u32, String)>() else {
                        continue;
                    };
                    if id != shown {
                        continue;
                    }
                    let approved = action == ALLOW;
                    if approved && since.elapsed() < SETTLE {
                        return NOBODY;
                    }
                    let foreign = !approved || by_hand();
                    return PanelAnswer {
                        approved,
                        input: if foreign {
                            InputOrigin::Foreign
                        } else {
                            InputOrigin::Own
                        },
                    };
                }
                "NotificationClosed"
                    if signal
                        .body()
                        .deserialize::<(u32, u32)>()
                        .is_ok_and(|(id, _)| id == shown) =>
                {
                    return NOBODY;
                }
                _ => {}
            }
        }
        NOBODY
    };
    let answer = tokio::time::timeout(OPEN, answer).await.unwrap_or(NOBODY);
    let _: HarnessResult<()> = call(&bus, "CloseNotification", &shown).await;
    Ok(answer)
}

/// Asks and waits. `by_hand` tells whether the last press came from a real
/// device. Closing the message or leaving it alone is a refusal.
pub(crate) fn ask(
    question: &Question,
    by_hand: &(dyn Fn() -> bool + Sync),
) -> HarnessResult<PanelAnswer> {
    let text = panel::text(question, korean(|name| std::env::var(name).ok()));
    if text.body.chars().count() > LONGEST {
        return Err(HarnessError::invalid("the question is too long to show"));
    }
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("lattice-question".into())
            .spawn_scoped(scope, || bus::runtime()?.block_on(show(&text, by_hand)))
            .map_err(|error| HarnessError::internal(format!("ask the question: {error}")))?
            .join()
            .map_err(|_| HarnessError::internal("the question ended early"))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_language_setting_that_is_filled_in_decides() {
        let with = |all: &'static str, lang: &'static str| {
            korean(move |name| {
                Some(match name {
                    "LC_ALL" => all.to_string(),
                    "LANG" => lang.to_string(),
                    _ => return None,
                })
            })
        };
        assert!(with("", "ko_KR.UTF-8"));
        assert!(!with("C.UTF-8", "ko_KR.UTF-8"));
        assert!(!with("", "en_US.UTF-8"));
        assert!(!korean(|_| None));
    }

    #[test]
    fn nothing_in_the_question_is_markup() {
        assert_eq!(escaped("<b>1 & 2</b>"), "&lt;b&gt;1 &amp; 2&lt;/b&gt;");
    }
}
