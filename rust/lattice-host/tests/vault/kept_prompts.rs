//! A conversation goes on after a restart without the model reading all of it again, and nothing
//! of it is left readable on the disk.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::home::{Home, Running};
use axum::http::Method;
use serde_json::{json, Value};

const SECRET: &str = "the violet otter 5521 sleeps under pier nine";

/// Answers like llama.cpp, keeps a prompt for each slot, and writes down what it was asked.
const MODEL_SERVER: &str = r#"#!/usr/bin/env python3
import http.server, json, sys
here = "HERE"
args = sys.argv[1:]
if "--help" in args:
    sys.stdout.write(open("HELP").read())
    sys.exit(0)
if "--version" in args:
    print("version: 1.1.1 (build 12977, commit 1579b0254)")
    sys.exit(0)
value = lambda flag: args[args.index(flag) + 1]
slots = {}
def note(what):
    with open(here + "/asked", "a") as asked:
        asked.write(json.dumps(what) + chr(10))
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def reply(self, body, kind="application/json"):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_GET(self):
        models = {"status": "ok", "data": [{"id": value("--alias")}]}
        self.reply(json.dumps(models).encode())
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.startswith("/slots/"):
            slot, action = self.path[len("/slots/"):].split("?action=")
            file = value("--slot-save-path") + "/" + body["filename"]
            if action == "save":
                open(file, "w").write(slots[slot])
            else:
                slots[slot] = open(file).read()
            note([action, slots[slot]])
            return self.reply(json.dumps({"n_saved": 5000, "n_restored": 5000}).encode())
        slot = str(body.get("id_slot"))
        slots[slot] = json.dumps(body["messages"], ensure_ascii=False)
        note(["read", slots[slot]])
        if body.get("stream"):
            piece = {"choices": [{"delta": {"content": "fine"}}]}
            lines = ["data: " + json.dumps(piece), "", "data: [DONE]", "", ""]
            return self.reply(chr(10).join(lines).encode(), "text/event-stream")
        self.reply(json.dumps({"choices": [{"message": {"content": "OK"}}]}).encode())
http.server.HTTPServer(("127.0.0.1", int(value("--port"))), Handler).serve_forever()
"#;

/// As much of a model file as it takes to plan its launch.
fn model_file(name: &str) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, text: &str) {
        out.extend((text.len() as u64).to_le_bytes());
        out.extend(text.as_bytes());
    }
    let mut out = b"GGUF".to_vec();
    out.extend(3_u32.to_le_bytes());
    out.extend(1_u64.to_le_bytes());
    out.extend(7_u64.to_le_bytes());
    for (key, value) in [("general.architecture", "qwen3"), ("general.name", name)] {
        text(&mut out, key);
        out.extend(8_u32.to_le_bytes());
        text(&mut out, value);
    }
    for (key, value) in [
        ("qwen3.block_count", 2_u32),
        ("qwen3.context_length", 8192),
        ("qwen3.embedding_length", 256),
        ("qwen3.attention.head_count", 4),
        ("qwen3.attention.head_count_kv", 2),
    ] {
        text(&mut out, key);
        out.extend(4_u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    text(&mut out, "blk.0.ffn_up.weight");
    out.extend(1_u32.to_le_bytes());
    out.extend(256_u64.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    out.extend(0_u64.to_le_bytes());
    out
}

fn install_model_server(home: &Home) {
    let folder = home.programs();
    std::fs::create_dir_all(&folder).unwrap();
    let help = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lattice-backends/tests/fixtures/llama_server/help-9270.txt"
    );
    let program = folder.join("llama-server");
    let script = MODEL_SERVER
        .replace("HERE", &home.folder().to_string_lossy())
        .replace("HELP", help);
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(home.folder().join("model")).unwrap();
    std::fs::write(home.folder().join("model/tiny.gguf"), model_file("first")).unwrap();
}

/// What the model server was asked since the last look: what happened, and the prompt.
fn asked(home: &Home) -> Vec<(String, String)> {
    let file = home.folder().join("asked");
    let lines = std::fs::read_to_string(&file).unwrap_or_default();
    std::fs::write(file, "").unwrap();
    lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn happened(home: &Home, what: &str) -> Vec<String> {
    let all = asked(home).into_iter();
    all.filter(|(happened, _)| happened == what)
        .map(|(_, prompt)| prompt)
        .collect()
}

async fn with_model(home: &Home) -> Running {
    let running = home.start().await;
    let model = format!("llamacpp:{}", home.folder().join("model").display());
    let load = json!({"model_id": model, "allow_download": false});
    running.ok(Method::POST, "/models/load", load).await;
    running
}

async fn say_in(running: &Running, conversation: &str, text: &str) {
    let turn = json!({"message": text, "conversation_id": conversation, "stream": false});
    let answer = running.ok(Method::POST, "/chat", turn).await;
    assert_eq!(answer["response"], "fine");
}

async fn say(running: &Running, text: &str) {
    say_in(running, "pier", text).await;
}

fn kept_files(folder: &Path) -> usize {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .map(|path| if path.is_dir() { kept_files(&path) } else { 1 })
        .sum()
}

#[tokio::test]
async fn a_conversation_goes_on_after_a_restart_from_an_encrypted_copy() {
    let home = Home::new().await;
    install_model_server(&home);
    let kept = home.data().join("kv_cache");

    let plain = with_model(&home).await;
    say(
        &plain,
        "nothing is kept while the folder is open to everyone",
    )
    .await;
    plain
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    assert_eq!(plain.vault().await["pending"], "protect");
    plain.stop().await;
    assert_eq!(happened(&home, "save").len(), 0);
    assert_eq!(kept_files(&kept), 0);

    let first = with_model(&home).await;
    say(&first, SECRET).await;
    first.stop().await;
    let saved = happened(&home, "save");
    assert!(saved.len() == 1 && saved[0].contains(SECRET), "{saved:?}");
    assert_eq!(kept_files(&kept), 1);
    assert_eq!(home.files_with(SECRET), Vec::<String>::new());

    let second = with_model(&home).await;
    say(&second, "and what does it eat?").await;
    second.stop().await;
    assert_eq!(happened(&home, "restore"), saved);

    let third = with_model(&home).await;
    say_in(&third, "boat", "a boat that nobody needs").await;
    let forget = "/history/conversations/boat";
    third.ok(Method::DELETE, forget, Value::Null).await;
    asked(&home);
    say(&third, "is the pier open?").await;
    third.stop().await;
    assert_eq!(happened(&home, "restore").len(), 0);
    assert_eq!(kept_files(&kept), 1);

    std::fs::write(home.folder().join("model/tiny.gguf"), model_file("another")).unwrap();
    let other = with_model(&home).await;
    say(&other, "who are you now?").await;
    other.stop().await;
    assert_eq!(happened(&home, "restore").len(), 0);
    assert_eq!(kept_files(&kept), 2);
}
