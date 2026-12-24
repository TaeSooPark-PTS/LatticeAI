//! The probe in a process of its own, since it reads what the session told it.
#![cfg(target_os = "linux")]

use std::process::Command;
use std::time::{Duration, Instant};

use lattice_desktop_linux::probe::LinuxDesktopProbe;
use serde_json::Value;

const MARK: &str = "REPORT ";

/// Runs the probe with nothing but `told` in its environment.
fn report(told: &[(&str, &str)]) -> Value {
    let this = std::env::current_exe().expect("this program");
    let output = Command::new(this)
        .args(["--exact", "say_what_is_here", "--ignored", "--nocapture"])
        .env_clear()
        .envs(told.iter().copied())
        .output()
        .expect("the probe runs");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    let line = text
        .lines()
        .find_map(|line| line.split_once(MARK))
        .expect("a report")
        .1;
    serde_json::from_str(line).expect("json")
}

fn keys(report: &Value) -> Vec<&str> {
    let advice = report["advice"].as_array().expect("a list");
    advice
        .iter()
        .filter_map(|advice| advice["explanation"]["key"].as_str())
        .filter_map(|key| key.strip_prefix("desktop.linux."))
        .collect()
}

#[test]
#[ignore = "run by the other tests in a process of its own"]
fn say_what_is_here() {
    let report = LinuxDesktopProbe::from_env().run();
    println!("{MARK}{}", serde_json::to_string(&report).expect("json"));
}

#[test]
fn nothing_told_means_no_desktop() {
    let report = report(&[]);
    assert_eq!(report["session"], "none");
    assert_eq!(report["highest"], Value::Null);
    assert_eq!(keys(&report), ["no_desktop"]);
}

#[test]
fn a_desktop_that_is_not_there_is_reported_and_stops_nothing() {
    let begun = Instant::now();
    let nowhere = [
        ("XDG_RUNTIME_DIR", "/nonexistent"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus"),
    ];
    let mut wayland = nowhere.to_vec();
    wayland.push(("WAYLAND_DISPLAY", "wayland-404"));
    let mut x11 = nowhere.to_vec();
    x11.push(("DISPLAY", ":404"));
    let mut broken = wayland.clone();
    broken.push(("XDG_CURRENT_DESKTOP", "GNOME"));
    broken[1].1 = "not an address";
    for told in [wayland, x11, broken] {
        let report = report(&told);
        assert_eq!(report["session"], "silent", "{told:?}");
        assert_eq!(keys(&report), ["desktop_silent"], "{told:?}");
    }
    assert!(begun.elapsed() < Duration::from_secs(20));
}

fn here() -> Value {
    let told: Vec<(String, String)> = std::env::vars().collect();
    let told: Vec<(&str, &str)> = told
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let first = report(&told);
    println!("{first:#}");
    assert_eq!(first, report(&told), "the same session, the same report");
    first
}

#[test]
#[ignore = "needs a GNOME session"]
fn in_gnome() {
    let report = here();
    assert_eq!(report["session"], "wayland");
    assert_eq!(report["compositor"], "gnome");
    assert_eq!(report["highest"], "A2");
    assert_eq!(report["layer_shell"], false);
    assert_eq!(report["wayland"]["control_actions"], true);
    let has_keys = !report["shortcuts"].is_null();
    assert_eq!(report["wayland"]["holding"], has_keys);
    assert_eq!(keys(&report).contains(&"no_shortcuts"), !has_keys);
}

#[test]
#[ignore = "needs a Sway session"]
fn in_sway() {
    let report = here();
    assert_eq!(report["compositor"], "sway");
    assert_eq!(report["layer_shell"], true);
    assert_eq!(report["wayland"]["control_actions"], false);
    assert_eq!(report["wayland"]["pointing"], "never");
    assert_ne!(report["highest"], "A2");
    assert!(keys(&report).contains(&"watch_only"));
}

#[test]
#[ignore = "needs an X11 session"]
fn in_x11() {
    let report = here();
    assert_eq!(report["session"], "x11");
    assert_eq!(report["highest"], "A2");
    assert!(keys(&report).contains(&"x11_no_isolation"));
}
