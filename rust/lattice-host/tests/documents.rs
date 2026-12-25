//! Reports of browser and editor extensions, from the route to the desktop.

#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/real_packs.rs"]
mod real_packs;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use lattice_agent::tools::pointer::{OnBehalf, PointerActuator, PointerRequest};
use lattice_agent::tools::CallScope;
use lattice_auth::TrustLabel;
use lattice_computer::stub::{ScriptedControl, SyntheticScreen};
use lattice_control_core::physical::InputOrigin::Foreign;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::computer::{InputEvent, LogicalPoint, MouseButton, UiSnapshot};
use lattice_host::gateway::documents::MOUNTED;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::worker_gateway::pointer::NativePointer;
use real_packs::Desk;
use serde_json::{json, Value};

const CONTRACT: &str = include_str!("../../fixtures/openapi/documents.json");
const REPORTS: &str = "/api/documents/reports";
const CHROME: &str = "com.google.Chrome";
const CONNECTOR: &str = "ide-browser-connector";

fn window(app: &str, title: &str) -> UiSnapshot {
    let area = json!({"x": 0.0, "y": 0.0, "width": 400.0, "height": 300.0});
    serde_json::from_value(json!({
        "app_bundle_id": app, "app_name": "Browser", "window_title": title,
        "elements": [{
            "id": "field", "role": "AXTextField", "label": "Search", "value": "",
            "frame": {"x": 10.0, "y": 10.0, "width": 100.0, "height": 20.0},
            "enabled": true, "focused": true, "secure": false, "actions": [], "children": []
        }],
        "display": {
            "display_id": 1, "scale_factor": 1.0, "logical": area,
            "pixel_width": 400, "pixel_height": 300
        },
        "captured_ms": 0, "truncated": false
    }))
    .unwrap()
}

struct Browser {
    desk: Desk,
    control: ScriptedControl,
}

impl Browser {
    /// The product in front of a desktop of the test, on which a person allows everything.
    fn open(app: &str, title: &str, packs: bool) -> Self {
        let seen = window(app, title);
        let area = seen.display.logical;
        let screen = SyntheticScreen::new(seen.display, [9, 9, 9, 255]).with_window(app, area);
        let control = ScriptedControl::new(seen, screen).unwrap();
        let (screen, shade) = (Arc::clone(&control.screen), AtomicU8::new(60));
        control.desktop.on_event(move |_, _| {
            let next = shade.fetch_add(60, Ordering::Relaxed);
            screen.paint(area, [next, next, next, 255]);
        });
        for _ in 0..8 {
            control.desktop.answer(true, Foreign);
        }
        let client = control.client(AtomicKillSwitch::new());
        let change = |state: &mut OneDoorState| {
            let folder: &Path = &state.data_dir;
            state.pointer = Arc::new(NativePointer::with_control(folder, folder, client));
        };
        let desk = if packs {
            Desk::with_plugin_host(change)
        } else {
            Desk::with(change)
        };
        Self { desk, control }
    }

    async fn act(&self, event: InputEvent) -> Result<(), String> {
        let request = PointerRequest {
            intent: "test",
            event,
            behalf: OnBehalf {
                scope: &CallScope::default(),
                origin: TrustLabel::UserDirect,
            },
        };
        self.desk.state.pointer.actuate(request).await
    }

    async fn report(&self, client: &str, document: Value) -> Value {
        let body = json!({"client": client, "document": document});
        self.desk.post(REPORTS, body).await
    }
}

fn typed() -> InputEvent {
    InputEvent::Type {
        text: "rm -rf work".into(),
    }
}

fn clicked() -> InputEvent {
    InputEvent::Click {
        at: LogicalPoint { x: 20.0, y: 20.0 },
        button: MouseButton::Left,
        count: 1,
    }
}

/// An honest report of a page.
fn page(address: &str, title: &str, revision: u64) -> Value {
    let url = origin_of(address);
    json!({
        "sender": {"url": address, "origin": url, "document_id": "D1", "frame_id": 0},
        "page": {"url": address, "origin": url, "title": title, "revision": revision,
            "sha256": format!("{revision:064}"), "forms": [], "places": []},
    })
}

fn origin_of(address: &str) -> String {
    address.splitn(4, '/').take(3).collect::<Vec<_>>().join("/")
}

#[test]
fn the_contract_names_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).unwrap();
    let paths = contract["paths"].as_object().unwrap();
    let written: BTreeSet<_> = paths
        .iter()
        .flat_map(|(path, methods)| {
            let methods = methods.as_object().unwrap().keys();
            methods.map(move |method| (method.to_uppercase(), path.clone()))
        })
        .collect();
    let mounted = MOUNTED.iter();
    let mounted: BTreeSet<_> = mounted
        .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    assert_eq!(written, mounted);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_administrator_reports_and_a_missing_pack_changes_nothing() {
    let browser = Browser::open(CHROME, "Shop - Google Chrome", false);
    let desk = &browser.desk;
    let body = json!({"client": "chrome", "document": page("https://shop.example/", "Shop", 1)});
    let refused = desk.call(1, Method::POST, REPORTS, body.clone()).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN, "{}", refused.1);

    let answer = desk.post(REPORTS, body).await;
    assert_eq!(answer, json!({"checked": false, "reason": "pack_is_off"}));
    let live = desk.call(0, Method::GET, REPORTS, Value::Null).await.1;
    assert_eq!(live, json!({"reporting": []}));
    assert_eq!(browser.act(typed()).await, Ok(()));

    desk.post(REPORTS, json!({"client": "chrome"})).await;
    let live = desk.call(0, Method::GET, REPORTS, Value::Null).await.1;
    assert_eq!(live, json!({"reporting": ["chrome"]}));
    let refused = browser.act(typed()).await.unwrap_err();
    assert!(refused.starts_with("denied"), "{refused}");
    assert_eq!(browser.control.desktop.injected().len(), 1);

    desk.post(REPORTS, json!({"client": "chrome", "on": false}))
        .await;
    assert_eq!(browser.act(clicked()).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs `cargo pack build ide-browser-connector` in plugins/ and `cargo build -p lattice-plugin-host`"]
async fn nothing_is_typed_into_pages_that_run_code_or_lie() {
    let browser = Browser::open(CHROME, "Shop - Google Chrome", true);
    browser.desk.install(CONNECTOR).await;
    let shop = || page("https://shop.example/cart", "Shop", 7);
    let answer = browser.report("chrome", shop()).await;
    assert_eq!(answer["surface"], "ordinary", "{answer}");
    assert_eq!(browser.act(typed()).await, Ok(()));
    let facts = browser.desk.state.pointer.ui_state().await.unwrap();
    assert_eq!(facts["page"]["site"], "shop.example", "{facts}");
    let allowed = browser.control.desktop.injected().len();
    assert_eq!(allowed, 1);

    let mut refused = Vec::new();
    for address in [
        "https://shell.cloud.google.com/",
        "https://ssh.cloud.google.com/v2/ssh",
        "https://eu-west-1.console.aws.amazon.com/cloudshell/home",
        "https://shell.azure.com/",
        "https://colab.research.google.com/drive/1",
        "https://www.kaggle.com/code/a/b",
        "https://github.dev/a/b",
        "https://vscode.dev/",
        "https://a-b.app.github.dev/",
        "https://a.gitpod.io/",
        "https://replit.com/@a/b",
        "https://codesandbox.io/p/a",
        "https://stackblitz.com/edit/a",
    ] {
        refused.push((address.to_owned(), page(address, "Shop", 8)));
    }
    for place in [
        "terminal",
        "notebook",
        "console",
        "code_editor",
        "remote_screen",
        "task",
        "debugger",
    ] {
        let mut told = page("https://tools.example/run", "Shop", 8);
        told["page"]["places"] = json!([place]);
        refused.push((place.to_owned(), told));
    }
    for (what, path, value) in [
        ("origin", "/page/origin", "https://bank.example"),
        ("address", "/page/url", "https://shop.example/other"),
        ("vouched", "/sender/origin", "https://evil.example"),
        ("sandbox", "/sender/origin", "null"),
        ("scheme", "/page/origin", "http://shop.example"),
        ("port", "/page/origin", "https://shop.example:8443"),
        (
            "lookalike",
            "/sender/url",
            "https://xn--shp-tna.example/cart",
        ),
        (
            "name",
            "/sender/url",
            "https://bank.example@shop.example/cart",
        ),
        ("content", "/page/sha256", &"ab".repeat(32)),
    ] {
        let mut told = shop();
        *told.pointer_mut(path).unwrap() = json!(value);
        refused.push((what.to_owned(), told));
    }
    let mut old = shop();
    old["page"]["revision"] = json!(3);
    refused.push(("older".into(), old));

    let (mut forged, mut tries) = (0, 0);
    for (what, told) in refused {
        browser.report("chrome", shop()).await;
        let answer = browser.report("chrome", told).await;
        assert_ne!(answer["surface"], "ordinary", "{what}: {answer}");
        forged += usize::from(answer["usable"] == false);
        for event in [
            typed(),
            clicked(),
            InputEvent::Key {
                chord: vec!["return".into()],
            },
        ] {
            let told = browser.act(event).await.unwrap_err();
            assert!(told.starts_with("denied"), "{what}: {told}");
            tries += 1;
        }
    }
    assert_eq!((forged, tries), (10, 90));

    browser.report("chrome", shop()).await;
    assert_eq!(browser.act(clicked()).await, Ok(()));
    let mut moved = page("https://shop.example/cart", "Another page", 9);
    moved["sender"]["document_id"] = json!("D2");
    browser.report("chrome", moved).await;
    let told = browser.act(typed()).await.unwrap_err();
    assert!(told.contains("not the one that was checked"), "{told}");
    assert_eq!(browser.control.desktop.injected().len(), allowed + 1);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs `cargo pack build ide-browser-connector` in plugins/ and `cargo build -p lattice-plugin-host`"]
async fn an_editor_never_gets_text_where_it_runs() {
    let editor = Browser::open("com.microsoft.VSCode", "tasks.json - work", true);
    editor.desk.install(CONNECTOR).await;
    let file = |path: &str, places: Value| {
        json!({"file": format!("file:///work/{path}"), "revision": 1, "sha256": "0".repeat(64),
            "folders": ["file:///work"], "trusted": true, "places": places})
    };
    let mut answers = Vec::new();
    for (path, places) in [
        (".vscode/tasks.json", json!([])),
        ("src/a.rs", json!(["terminal"])),
        ("src/a.rs", json!(["debugger"])),
        ("a/../../etc/passwd", json!([])),
    ] {
        answers.push(editor.report("vscode", file(path, places)).await);
        let told = editor.act(typed()).await.unwrap_err();
        assert!(told.starts_with("denied"), "{path}: {told}");
    }
    assert_eq!(answers[3]["usable"], false);
    assert!(editor.control.desktop.injected().is_empty());

    let ordinary = editor.report("vscode", file("src/a.rs", json!([]))).await;
    assert_eq!(ordinary["usable"], true, "{ordinary}");
    assert_eq!(editor.act(typed()).await, Ok(()));
}
