//! The live link against a peer that speaks the protocol of the add-on.
#![cfg(unix)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use blender_live_pack::link::Place;
use blender_live_pack::BlenderLive;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};

type Checked = Result<(), Box<dyn std::error::Error>>;
type Tested = BlenderLive<Here>;

thread_local! {
    static SOCKET: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
}

#[derive(Default)]
struct Here;

impl Place for Here {
    fn socket(&self) -> PathBuf {
        SOCKET.with_borrow(Clone::clone)
    }
}

/// A folder that only this user can enter, with a short name because sockets need one.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> std::io::Result<Self> {
        let folder = PathBuf::from(format!("/tmp/lbt-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
        SOCKET.with_borrow_mut(|socket| *socket = folder.join("live.sock"));
        Ok(Self(folder))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn object(name: &str, x: f64, selected: bool) -> Value {
    json!({"name": name, "kind": "mesh", "parent": null, "collections": ["모음"],
        "location": [x, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0],
        "size": [2.0, 2.0, 2.0], "selected": selected, "visible": true, "materials": ["나무"],
        "vertices": 8, "faces": 6})
}

fn scene(revision: &str, objects: &[Value]) -> Value {
    json!({"revision": revision, "file": "거실.blend", "scene": "Scene", "frame": 1,
        "first_frame": 1, "last_frame": 250, "mode": "object", "active": "의자", "camera": null,
        "objects": objects, "left_out": 0})
}

/// Plays Blender: gives one answer after the other and notes the requests.
fn peer(answers: Vec<String>) -> std::io::Result<Arc<Mutex<Vec<Value>>>> {
    let listener = SOCKET.with_borrow(|path| UnixListener::bind(path))?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let notes = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming().flatten() {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if let (Ok(mut notes), Ok(request)) = (notes.lock(), serde_json::from_str(&line)) {
                    notes.push(request);
                }
                let Some(answer) = answers.next() else {
                    return;
                };
                if writeln!(writer, "{answer}").is_err() {
                    break;
                }
            }
        }
    });
    Ok(seen)
}

fn ok(value: &Value) -> String {
    json!({"ok": value}).to_string()
}

fn refused(result: PackResult<Outcome>) -> PackError {
    match result {
        Err(error) => error,
        Ok(outcome) => panic!("it was not refused: {}", outcome.output),
    }
}

fn host() -> PackResult<MemoryHost> {
    MemoryHost::for_pack::<Tested>()
}

#[test]
fn selections_and_changes_arrive_while_watching() -> Checked {
    let _folder = Folder::new("watch")?;
    let before = scene(
        "a",
        &[object("의자", 0.0, true), object("책상", 1.0, false)],
    );
    let picked = scene(
        "b",
        &[object("의자", 0.0, false), object("책상", 1.0, true)],
    );
    let moved = scene(
        "c",
        &[object("책상", 5.0, true), object("전등", 0.0, false)],
    );
    let mut answers = vec![ok(&before), ok(&before), ok(&picked), ok(&moved)];
    answers.extend((0..10).map(|_| ok(&moved)));
    peer(answers)?;
    let host = host()?;
    let done = host.run::<Tested>("watch", json!({"seconds": 3}))?;
    assert_eq!(done.output["differences"], 2);
    let events = host.events();
    assert_eq!(events[0].1["selected"], json!(["책상"]));
    assert_eq!(events[0].1["changed"], json!([]));
    assert_eq!(events[1].1["added"], json!(["전등"]));
    assert_eq!(events[1].1["removed"], json!(["의자"]));
    assert_eq!(events[1].1["changed"], json!(["책상"]));
    Ok(())
}

#[test]
fn changes_need_an_approval_and_the_newest_scene() -> Checked {
    let _folder = Folder::new("change")?;
    let before = scene("a", &[object("의자", 0.0, false)]);
    let after = scene("b", &[object("의자", 2.0, true)]);
    let conflict = json!({"error": {"code": "conflict", "message": "changed"}}).to_string();
    let seen = peer(vec![
        ok(&before),
        ok(&after),
        ok(&before),
        ok(&before),
        ok(&before),
        conflict,
    ])?;
    let changes = json!([{"op": "move", "name": "의자", "to": [2, 0, 0]}, {"op": "select", "names": ["의자"]}]);
    let input = json!({"revision": "a", "changes": changes});
    let host = host()?;
    let done = host.run::<Tested>("change", input.clone())?;
    assert_eq!(done.output["difference"]["changed"], json!(["의자"]));
    let asked = host.authorized();
    assert_eq!(asked[0].payload["changes"], changes);
    assert!(asked[0].summary.contains("거실.blend"));
    let error = refused(
        crate::host()?
            .refusing()
            .run::<Tested>("change", input.clone()),
    );
    assert_eq!(error.code, ErrorCode::Denied);
    let error =
        refused(host.run::<Tested>("change", json!({"revision": "old", "changes": changes})));
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(
        host.authorized().len(),
        1,
        "nobody is asked about an old scene"
    );
    let error = refused(host.run::<Tested>("change", input));
    assert_eq!(
        error.code,
        ErrorCode::Conflict,
        "it changed while the owner decided"
    );
    let calls: Vec<Value> = seen.lock().map(|seen| seen.clone()).unwrap_or_default();
    let changed = calls.iter().filter(|call| call["call"] == "change");
    assert_eq!(changed.count(), 2);
    let odd = json!({"revision": "a", "changes": [{"op": "exec", "code": "1"}]});
    assert_eq!(
        refused(host.run::<Tested>("change", odd)).code,
        ErrorCode::InvalidInput
    );
    Ok(())
}

#[test]
fn a_peer_that_talks_nonsense_is_an_error() -> Checked {
    let _folder = Folder::new("odd")?;
    peer(vec![
        "안녕".into(),
        json!({"ok": {"revision": 1}}).to_string(),
        json!({"error": {"code": "denied", "message": "x"}}).to_string(),
        json!({"ok": {"png": "aGVsbG8=", "width": 1, "height": 1, "revision": "a"}}).to_string(),
    ])?;
    let host = host()?;
    for action in ["scene", "scene", "scene", "preview", "scene"] {
        let error = refused(host.run::<Tested>(action, json!({})));
        assert_eq!(error.code, ErrorCode::Unavailable, "{error}");
    }
    Ok(())
}

#[test]
fn a_folder_that_others_can_enter_is_not_trusted() -> Checked {
    let folder = Folder::new("open")?;
    peer(vec![ok(&scene("a", &[]))])?;
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        refused(host()?.run::<Tested>("scene", json!({}))).code,
        ErrorCode::Denied
    );
    let link = folder.0.with_extension("link");
    std::os::unix::fs::symlink(&folder.0, &link)?;
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o700))?;
    SOCKET.with_borrow_mut(|socket| *socket = link.join("live.sock"));
    let result = host()?.run::<Tested>("scene", json!({}));
    std::fs::remove_file(&link)?;
    assert_eq!(refused(result).code, ErrorCode::Denied);
    SOCKET.with_borrow_mut(|socket| *socket = folder.0.join("other/live.sock"));
    assert_eq!(
        refused(host()?.run::<Tested>("scene", json!({}))).code,
        ErrorCode::Unavailable
    );
    Ok(())
}
