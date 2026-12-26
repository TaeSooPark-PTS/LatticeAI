//! Forged reports, replays and forms in many forms.

use ide_browser_connector_pack::IdeBrowserConnector;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

fn ask(action: &str, input: Value) -> PackResult<Value> {
    MemoryHost::for_pack::<IdeBrowserConnector>()?
        .run::<IdeBrowserConnector>(action, input)
        .map(|outcome| outcome.output)
}

fn page(sender: &str, url: &str, origin: &str) -> Value {
    json!({
        "browser": "firefox",
        "sender": {"url": sender, "document_id": "문서-1"},
        "page": {"url": url, "origin": origin, "revision": 5, "sha256": "0a".repeat(32)},
    })
}

/// Every pair of a true and a pretended origin is noticed, and only true ones pass.
#[test]
fn no_forged_origin_passes() -> PackResult<()> {
    let origins = [
        "https://bank.example",
        "http://bank.example",
        "https://bank.example:8443",
        "https://login.bank.example",
        "https://bank.example.evil.example",
        "https://한국은행.kr",
        "https://127.0.0.1",
        "http://localhost:3000",
    ];
    let mut passed = 0;
    for truth in origins {
        for claimed in origins {
            let url = format!("{truth}/a?b=1#c");
            let output = ask("browser", page(&url, &format!("{claimed}/a?b=1"), claimed))?;
            assert_eq!(output["usable"], truth == claimed, "{truth} {claimed}");
            let only_origin = ask("browser", page(&url, &url, claimed))?;
            assert_eq!(only_origin["usable"], truth == claimed, "{truth} {claimed}");
            let mut seen = page(&url, &url, truth);
            seen["window_url"] = json!(format!("{claimed}/"));
            let seen = ask("browser", seen)?;
            assert_eq!(seen["usable"], truth == claimed, "{truth} {claimed}");
            passed += usize::from(truth == claimed);
        }
    }
    assert_eq!(passed, origins.len());
    for odd in [
        "data:text/html,a",
        "blob:https://bank.example/1",
        "file:///a.html",
        "about:srcdoc",
        "없음",
    ] {
        let output = ask("browser", page(odd, odd, "https://bank.example"))?;
        assert_eq!(output["usable"], false, "{odd}");
        assert_eq!(output.get("document"), None);
    }
    Ok(())
}

#[test]
fn old_and_changed_states_are_noticed() -> PackResult<()> {
    let url = "https://docs.example/문서";
    let first = ask("browser", page(url, url, "https://docs.example"))?;
    let with = |revision: u64, sha256: String| {
        let mut input = page(url, url, "https://docs.example");
        input["before"] =
            json!({"id": first["document"]["id"], "revision": revision, "sha256": sha256});
        ask("browser", input)
    };
    assert_eq!(with(5, "0a".repeat(32))?["usable"], true);
    assert_eq!(with(4, "0b".repeat(32))?["usable"], true);
    assert_eq!(
        with(6, "0a".repeat(32))?["signs"],
        json!(["older_revision"])
    );
    assert_eq!(
        with(5, "0b".repeat(32))?["signs"],
        json!(["content_differs"])
    );
    Ok(())
}

#[test]
fn frames_say_who_is_around_them() -> PackResult<()> {
    let url = "https://pay.example/frame";
    let mut input = page(url, url, "https://pay.example");
    input["sender"]["frame_id"] = json!(3);
    input["around"] = json!(["https://shop.example"]);
    input["window_url"] = json!("https://shop.example/cart");
    let output = ask("browser", input.clone())?;
    assert_eq!(output["usable"], true);
    assert_eq!(output["signs"], json!(["inside_another_site"]));
    input["window_url"] = json!(url);
    assert_eq!(ask("browser", input)?["usable"], false);
    Ok(())
}

#[test]
fn forms_say_what_sending_does() -> PackResult<()> {
    for (label, kind, effect) in [
        ("결제하기", "text", json!(["pay"])),
        ("회원 탈퇴", "text", json!(["delete"])),
        ("댓글 등록", "text", json!(["publish"])),
        ("로그인", "password", json!(["sign_in"])),
        ("Submit", "text", json!(["send"])),
        ("", "text", json!(["send"])),
        ("검색", "search", json!(["search"])),
    ] {
        let url = "http://a.example/x/";
        let mut input = page(url, url, "http://a.example");
        input["page"]["base"] = json!("https://other.example/");
        input["page"]["forms"] = json!([{"id": "f", "action": "go", "submits": [label],
            "fields": [{"name": "a", "type": kind}, {"name": "주민등록번호", "type": "text"}]}]);
        if kind != "password" {
            input["page"]["forms"][0]["fields"] = json!([{"name": "a", "type": kind}]);
        }
        let form = ask("browser", input)?["forms"][0].clone();
        assert_eq!(form["effects"], effect, "{label}");
        assert_eq!(form["to"]["host"], "other.example");
        assert_eq!(form["leaves_site"], true);
        if kind == "password" {
            assert_eq!(form["fields"][1]["closed"], "secret");
        }
    }
    Ok(())
}

#[test]
fn pages_and_files_that_run_code_are_named() -> PackResult<()> {
    for (url, surface) in [
        ("https://colab.research.google.com/drive/1", "exec_surface"),
        ("https://my-app.github.dev/", "exec_surface"),
        (
            "https://console.aws.amazon.com/cloudshell/home",
            "exec_surface",
        ),
        ("https://console.aws.amazon.com/s3/home", "ordinary"),
        ("https://notgithub.dev/", "ordinary"),
    ] {
        let origin = url.split('/').take(3).collect::<Vec<_>>().join("/");
        assert_eq!(
            ask("browser", page(url, url, &origin))?["surface"],
            surface,
            "{url}"
        );
    }
    let file = |file: &str| {
        ask(
            "editor",
            json!({"editor": "jetbrains", "file": file, "revision": 1, "sha256": "0a".repeat(32),
                   "folders": ["file:///Users/me/%EC%9D%BC"]}),
        )
    };
    assert_eq!(
        file("file:///Users/me/일/package.json")?["runs_when_saved"],
        true
    );
    assert_eq!(file("file:///Users/me/일/메모.md")?["signs"], json!([]));
    assert_eq!(
        file("file:///Users/me/일기/메모.md")?["signs"],
        json!(["outside_workspace"])
    );
    assert_eq!(file("file:///Users/me/일/../.ssh/config")?["usable"], false);
    assert_eq!(file("https://a.example/a.rs")?["usable"], false);
    Ok(())
}
