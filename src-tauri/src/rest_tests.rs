use super::*;

const SCREENS: [[f64; 4]; 2] = [[0.0, 0.0, 1728.0, 1117.0], [1728.0, -200.0, 2560.0, 1440.0]];

fn place(x: f64, y: f64) -> Place {
    Place {
        x,
        y,
        width: 1200.0,
        height: 800.0,
        maximized: false,
        fullscreen: false,
    }
}

#[test]
fn a_page_goes_only_when_it_says_so_and_hands_over_its_state() {
    let page = given(r##"{"hold":false,"page":{"route":"/brain"}}"##);
    assert_eq!(page, Some(json!({ "route": "/brain" })));
    for stays in [
        r#"{"hold":true}"#,
        r#"{"hold":true,"page":{"route":"/brain"}}"#,
        r#"{"hold":false}"#,
        r#"{"page":{}}"#,
        "null",
        "",
    ] {
        assert_eq!(given(stays), None, "{stays}");
    }
}

#[test]
fn only_the_app_at_its_own_address_is_asked() {
    let origin = "http://127.0.0.1:4825";
    let asked = |url: &str| is_app(&Url::parse(url).unwrap(), origin);
    assert!(asked("http://127.0.0.1:4825/app?local=1#/brain"));
    assert!(!asked("http://127.0.0.1:4825/unlock"));
    assert!(!asked("http://127.0.0.1:4826/app"));
    assert!(!asked("tauri://localhost/index.html"));
}

#[test]
fn the_state_is_given_as_data_to_the_app_only() {
    let page = json!({ "conversation": { "draft": "\"); alert(1); (\"\n</script>" } });
    let script = resume("http://127.0.0.1:4825/", 7, &page, true);
    let (guard, state) = script.split_once(" window.__LATTICE_RESUME__ = ").unwrap();
    assert_eq!(
        guard,
        r#"if (location.origin === "http://127.0.0.1:4825" && location.pathname === "/app")"#
    );
    let state: Value = serde_json::from_str(state.strip_suffix(';').unwrap()).unwrap();
    assert_eq!(state, json!({ "id": "7", "page": page, "command": true }));
}

#[test]
fn a_window_goes_back_only_to_a_screen_that_is_still_there() {
    assert!(reachable(&place(100.0, 50.0), &SCREENS));
    assert!(reachable(&place(2000.0, -150.0), &SCREENS));
    assert!(!reachable(&place(2000.0, -150.0), &SCREENS[..1]));
    assert!(!reachable(&place(100.0, 1200.0), &SCREENS));
    assert!(!reachable(&place(100.0, 50.0), &[]));
}

#[test]
fn wishes_made_while_a_window_is_made_are_joined() {
    let command = Wish {
        route: None,
        command: true,
    };
    let route = |route: &str| Wish {
        route: Some(route.into()),
        command: false,
    };
    assert!(Wish::default().is_plain());
    let joined = Wish::default()
        .and(route("/brain"))
        .and(command)
        .and(route("/capture"));
    assert_eq!(joined.route.as_deref(), Some("/capture"));
    assert!(joined.command);
}
