use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use lattice_auth::TrustLabel;
use lattice_control_core::ScreenOutline;
use lattice_harness_api::computer::{InputEvent, LogicalPoint, MouseButton};
use serde_json::{json, Map, Value};

use crate::tools::args;
use crate::tools::host::CallScope;
use crate::tools::native_readonly::{bool_arg, int_arg, str_arg};
use crate::tools::sandbox::ToolError;

pub const NO_POINTER_CONTROL: &str = "데스크톱 포인터 제어를 사용할 수 없습니다.";

pub const POINTER_TOOLS: [&str; 6] = [
    "computer_click",
    "computer_drag",
    "computer_key",
    "computer_move",
    "computer_scroll",
    "computer_type",
];

const TYPED_PREVIEW_CHARS: usize = 60;

pub type PointerFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// For whom a desktop action runs, and what the decision to run it rests on.
#[derive(Debug, Clone, Copy)]
pub struct OnBehalf<'a> {
    pub scope: &'a CallScope,
    pub origin: TrustLabel,
}

/// One desktop action asked of the actuator.
#[derive(Debug, Clone)]
pub struct PointerRequest<'a> {
    pub intent: &'a str,
    pub event: InputEvent,
    pub behalf: OnBehalf<'a>,
}

pub trait PointerActuator: std::fmt::Debug + Send + Sync {
    fn status(&self) -> Value;
    fn screenshot(&self) -> lattice_harness_api::BoxFuture<'_, Result<Value, ToolError>> {
        Box::pin(crate::tools::native_readonly::computer_screenshot())
    }
    /// What is in front on the desktop, without any screen text besides the window title.
    fn ui_state(&self) -> lattice_harness_api::BoxFuture<'_, Option<Value>> {
        Box::pin(async { None })
    }
    /// The window in front as named elements, when a control helper can read it.
    fn outline(&self) -> lattice_harness_api::BoxFuture<'_, Option<ScreenOutline>> {
        Box::pin(async { None })
    }
    fn actuate<'a>(&'a self, request: PointerRequest<'a>) -> PointerFuture<'a>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct PointerAction {
    pub event: InputEvent,
    pub result: Value,
}

fn point(x: i64, y: i64) -> LogicalPoint {
    LogicalPoint {
        x: x as f64,
        y: y as f64,
    }
}

fn button(name: &str) -> MouseButton {
    match name {
        "right" => MouseButton::Right,
        "middle" => MouseButton::Middle,
        _ => MouseButton::Left,
    }
}

fn typed_preview(text: &str) -> String {
    if text.chars().count() > TYPED_PREVIEW_CHARS {
        let head: String = text.chars().take(TYPED_PREVIEW_CHARS).collect();
        format!("{head}...")
    } else {
        text.to_string()
    }
}

pub fn pointer_action(tool: &str, args: &Map<String, Value>) -> Result<PointerAction, ToolError> {
    let x = int_arg(args, "x", 0);
    let y = int_arg(args, "y", 0);
    match tool {
        "computer_click" => {
            let name = str_arg(args, "button", "left");
            let double = bool_arg(args, "double", false);
            Ok(PointerAction {
                event: InputEvent::Click {
                    at: point(x, y),
                    button: button(&name),
                    count: if double { 2 } else { 1 },
                },
                result: json!({"action": "click", "x": x, "y": y, "button": name, "double": double}),
            })
        }
        "computer_type" => {
            let text = lattice_base::pystr::py_str(args::required(args, "text")?);
            Ok(PointerAction {
                result: json!({
                    "action": "type",
                    "text": typed_preview(&text),
                    "chars": text.chars().count(),
                }),
                event: InputEvent::Type { text },
            })
        }
        "computer_key" => {
            let key = lattice_base::pystr::py_str(args::required(args, "key")?);
            let chord = key.split('+').map(str::to_string).collect();
            Ok(PointerAction {
                event: InputEvent::Key { chord },
                result: json!({"action": "key", "key": key}),
            })
        }
        "computer_scroll" => {
            let direction = str_arg(args, "direction", "down");
            let clicks = int_arg(args, "clicks", 3);
            let amount = i32::try_from(clicks).unwrap_or(i32::MAX);
            Ok(PointerAction {
                event: InputEvent::Scroll {
                    at: point(x, y),
                    dx: 0,
                    dy: if direction == "down" { -amount } else { amount },
                },
                result: json!({
                    "action": "scroll",
                    "x": x,
                    "y": y,
                    "direction": direction,
                    "clicks": clicks,
                }),
            })
        }
        "computer_move" => Ok(PointerAction {
            event: InputEvent::Move { to: point(x, y) },
            result: json!({"action": "move", "x": x, "y": y}),
        }),
        "computer_drag" => {
            let (x1, y1) = (int_arg(args, "x1", 0), int_arg(args, "y1", 0));
            let (x2, y2) = (int_arg(args, "x2", 0), int_arg(args, "y2", 0));
            Ok(PointerAction {
                event: InputEvent::Drag {
                    from: point(x1, y1),
                    to: point(x2, y2),
                },
                result: json!({"action": "drag", "from": [x1, y1], "to": [x2, y2]}),
            })
        }
        other => Err(ToolError::tool(format!("Unknown tool: {other}"))),
    }
}

pub async fn pointer_tool(
    actuator: Option<&Arc<dyn PointerActuator>>,
    tool: &str,
    args: &Map<String, Value>,
    behalf: OnBehalf<'_>,
) -> Result<Value, ToolError> {
    let action = pointer_action(tool, args)?;
    let Some(actuator) = actuator else {
        return Err(ToolError::tool(NO_POINTER_CONTROL));
    };
    actuator
        .actuate(PointerRequest {
            intent: tool,
            event: action.event,
            behalf,
        })
        .await
        .map_err(ToolError::tool)?;
    Ok(action.result)
}

pub fn pointer_status(actuator: Option<&Arc<dyn PointerActuator>>) -> Value {
    match actuator {
        Some(actuator) => actuator.status(),
        None => json!({"available": false, "reason": "native pointer control is not configured"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    fn typed_by_the_user(scope: &CallScope) -> OnBehalf<'_> {
        OnBehalf {
            scope,
            origin: TrustLabel::UserDirect,
        }
    }

    #[derive(Debug, Default)]
    struct Recording {
        events: Mutex<Vec<(String, InputEvent)>>,
        refuse: Option<String>,
    }

    impl PointerActuator for Recording {
        fn status(&self) -> Value {
            json!({"available": self.refuse.is_none()})
        }

        fn actuate<'a>(&'a self, request: PointerRequest<'a>) -> PointerFuture<'a> {
            Box::pin(async move {
                if let Some(reason) = &self.refuse {
                    return Err(reason.clone());
                }
                self.events
                    .lock()
                    .expect("lock")
                    .push((request.intent.to_string(), request.event));
                Ok(())
            })
        }
    }

    #[test]
    fn every_pointer_tool_maps_to_one_input_event() {
        let click = pointer_action(
            "computer_click",
            &args(json!({"x": 5, "y": "7", "button": "right", "double": true})),
        )
        .expect("click");
        assert_eq!(
            click.event,
            InputEvent::Click {
                at: point(5, 7),
                button: MouseButton::Right,
                count: 2
            }
        );
        assert_eq!(
            click.result,
            json!({"action": "click", "x": 5, "y": 7, "button": "right", "double": true})
        );
        let key =
            pointer_action("computer_key", &args(json!({"key": "cmd+shift+t"}))).expect("key");
        assert_eq!(
            key.event,
            InputEvent::Key {
                chord: vec!["cmd".into(), "shift".into(), "t".into()]
            }
        );
        let scroll = pointer_action(
            "computer_scroll",
            &args(json!({"x": 1, "y": 2, "direction": "up"})),
        )
        .expect("scroll");
        assert_eq!(
            scroll.event,
            InputEvent::Scroll {
                at: point(1, 2),
                dx: 0,
                dy: 3
            }
        );
        let down = pointer_action("computer_scroll", &Map::new()).expect("down");
        assert!(matches!(down.event, InputEvent::Scroll { dy: -3, .. }));
        let drag = pointer_action(
            "computer_drag",
            &args(json!({"x1": 1, "y1": 2, "x2": 3, "y2": 4})),
        )
        .expect("drag");
        assert_eq!(drag.result["from"], json!([1, 2]));
        assert_eq!(drag.result["to"], json!([3, 4]));
        let moved = pointer_action("computer_move", &args(json!({"x": 9, "y": 8}))).expect("move");
        assert_eq!(moved.event, InputEvent::Move { to: point(9, 8) });
        let middle =
            pointer_action("computer_click", &args(json!({"button": "middle"}))).expect("middle");
        assert!(matches!(
            middle.event,
            InputEvent::Click {
                button: MouseButton::Middle,
                count: 1,
                ..
            }
        ));
        assert!(pointer_action("computer_open_app", &Map::new()).is_err());
    }

    #[test]
    fn typed_text_is_previewed_and_counted_in_characters() {
        let long = "가".repeat(61);
        let typed = pointer_action("computer_type", &args(json!({"text": long}))).expect("type");
        assert_eq!(typed.result["chars"], 61);
        assert_eq!(
            typed.result["text"].as_str().expect("text").chars().count(),
            63
        );
        let short = pointer_action("computer_type", &args(json!({"text": "hi"}))).expect("short");
        assert_eq!(short.result["text"], "hi");
    }

    #[tokio::test]
    async fn the_two_typed_pointer_tools_read_their_argument_first() {
        assert_eq!(
            pointer_tool(
                None,
                "computer_type",
                &Map::new(),
                typed_by_the_user(&CallScope::default())
            )
            .await
            .expect_err("missing")
            .message,
            "'text'"
        );
        assert_eq!(
            pointer_tool(
                None,
                "computer_key",
                &Map::new(),
                typed_by_the_user(&CallScope::default())
            )
            .await
            .expect_err("missing")
            .message,
            "'key'"
        );
        for tool in POINTER_TOOLS {
            let filled = args(json!({"text": "hi", "key": "return", "x": 1, "y": 2}));
            assert_eq!(
                pointer_tool(
                    None,
                    tool,
                    &filled,
                    typed_by_the_user(&CallScope::default())
                )
                .await
                .expect_err("unavailable")
                .message,
                NO_POINTER_CONTROL,
                "{tool}"
            );
        }
    }

    #[tokio::test]
    async fn a_configured_actuator_receives_the_event_and_its_refusal_is_the_error() {
        let recording: Arc<dyn PointerActuator> = Arc::new(Recording::default());
        let result = pointer_tool(
            Some(&recording),
            "computer_move",
            &args(json!({"x": 3, "y": 4})),
            typed_by_the_user(&CallScope::default()),
        )
        .await
        .expect("moved");
        assert_eq!(result, json!({"action": "move", "x": 3, "y": 4}));
        assert_eq!(pointer_status(Some(&recording)), json!({"available": true}));
        let refusing: Arc<dyn PointerActuator> = Arc::new(Recording {
            refuse: Some("denied: the focused element is a credential surface".into()),
            ..Recording::default()
        });
        assert_eq!(
            pointer_tool(
                Some(&refusing),
                "computer_type",
                &args(json!({"text": "pw"})),
                typed_by_the_user(&CallScope::default()),
            )
            .await
            .expect_err("refused")
            .message,
            "denied: the focused element is a credential surface"
        );
        assert_eq!(pointer_status(None)["available"], false);
    }
}
