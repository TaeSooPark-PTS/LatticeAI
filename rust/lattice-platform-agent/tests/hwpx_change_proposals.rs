//! An agent reads office documents and changes an HWPX file only through a reviewed proposal.

#[allow(dead_code)]
mod review_queue_harness;

use std::io::{Cursor, Write};
use std::sync::Arc;

use lattice_agent::kernel::policy::ToolPolicy;
use lattice_agent::kernel::proposals::{Governor, Verdict};
use lattice_agent::seam::worker::{ToolOutcome, WorkerClient};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeCall, NativeTools, ToolConfig, ToolHost};
use lattice_auth::TrustLabel;
use lattice_ingest_pipeline::HwpxDocument;
use lattice_platform_agent::governance::document_edits::PipelineFormats;
use review_queue_harness::Install;
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;

fn package(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn report(paragraphs: &[&str]) -> Vec<u8> {
    let body: String = paragraphs
        .iter()
        .map(|text| {
            format!("<hp:p id=\"1\"><hp:run charPrIDRef=\"5\"><hp:t>{text}</hp:t></hp:run></hp:p>")
        })
        .collect();
    package(&[
        ("mimetype", "application/hwp+zip"),
        (
            "Contents/section0.xml",
            &format!("<hs:sec xmlns:hp=\"p\" xmlns:hs=\"s\">{body}</hs:sec>"),
        ),
        ("BinData/keep.txt", "untouched"),
    ])
}

fn workbook() -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>"),
        ("_rels/.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"),
        ("xl/workbook.xml", "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>"),
        ("xl/_rels/workbook.xml.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"),
        ("xl/worksheets/sheet1.xml", "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\"><f>B1</f><v>1</v></c><c r=\"B1\"><f>A1</f><v>1</v></c></row></sheetData></worksheet>"),
    ])
}

fn result(outcome: ToolOutcome) -> Value {
    match outcome {
        ToolOutcome::Result(value) => value,
        other => panic!("the tool did not answer: {other:?}"),
    }
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
}

fn policy() -> ToolPolicy {
    ToolPolicy {
        risk: "write".into(),
        ..ToolPolicy::default()
    }
}

fn review(install: &Install, workspace: &Workspace, tool: &str, asked: Value) -> Verdict {
    Governor {
        workspace,
        store: &install.gov,
        user_email: Some("owner@lattice.test"),
        workspace_id: Some("personal"),
        conversation_id: None,
        formats: Some(&PipelineFormats),
    }
    .review(tool, &args(asked), &policy())
}

fn proposed(verdict: Verdict) -> Value {
    match verdict {
        Verdict::Proposed { proposal, .. } => proposal,
        other => panic!("a change of a document must be staged: {other:?}"),
    }
}

async fn approve(install: &Install, proposal: &Value) -> (u16, Value) {
    let id = proposal["id"].as_str().expect("id");
    let answer = install
        .issue(
            "POST",
            &format!("/api/proposals/{id}/approve"),
            None,
            "session:owner",
        )
        .await;
    (
        answer.status,
        serde_json::from_str(&answer.body).expect("json"),
    )
}

#[tokio::test]
async fn the_reviewed_paragraph_and_nothing_else_is_changed_after_the_approval() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    let file = workspace.root().join("보고서.hwpx");
    let before = report(&["머리글", "매출은 100억 원이다."]);
    std::fs::write(&file, &before).expect("seed");
    let proposal = proposed(review(
        &install,
        &workspace,
        "edit_file",
        json!({"path": "보고서.hwpx", "old_string": "100억", "new_string": "120억"}),
    ));
    assert_eq!(std::fs::read(&file).expect("read"), before);
    assert_eq!(proposal["kind"], "hwpx_update");
    assert_eq!(
        proposal["payload"]["diff"],
        json!([
            "--- a/보고서.hwpx",
            "+++ b/보고서.hwpx",
            "@@ section0:1 @@",
            "-매출은 100억 원이다.",
            "+매출은 120억 원이다."
        ])
    );

    let (status, body) = approve(&install, &proposal).await;
    assert_eq!(status, 200, "{body}");
    let after = HwpxDocument::open(&std::fs::read(&file).expect("read")).expect("document");
    let texts: Vec<&str> = after
        .blocks()
        .iter()
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(texts, ["머리글", "매출은 120억 원이다."]);
    assert!(after
        .entries()
        .iter()
        .any(|name| name == "BinData/keep.txt"));
}

#[tokio::test]
async fn a_document_that_changed_or_disappeared_since_the_proposal_is_left_alone() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    let file = workspace.root().join("a.hwpx");
    let edit = json!({"path": "a.hwpx", "old_string": "하나", "new_string": "둘"});
    std::fs::write(&file, report(&["하나"])).expect("seed");
    let proposal = proposed(review(&install, &workspace, "edit_file", edit.clone()));
    let other = report(&["하나", "더"]);
    std::fs::write(&file, &other).expect("drift");
    let (status, body) = approve(&install, &proposal).await;
    assert_eq!(status, 400);
    assert_eq!(
        body["detail"],
        "change proposal conflict (file_modified_since_proposal): a.hwpx"
    );
    assert_eq!(std::fs::read(&file).expect("read"), other);

    let proposal = proposed(review(&install, &workspace, "edit_file", edit));
    std::fs::remove_file(&file).expect("remove");
    let (status, body) = approve(&install, &proposal).await;
    assert_eq!(status, 400);
    assert_eq!(
        body["detail"],
        "change proposal conflict (file_deleted_since_proposal): a.hwpx"
    );
    assert!(!file.exists());
}

#[tokio::test]
async fn an_edit_that_names_no_single_place_is_not_staged() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    std::fs::write(workspace.root().join("a.hwpx"), report(&["가나", "가나"])).expect("seed");
    for (tool, asked, reason) in [
        (
            "write_file",
            json!({"path": "a.hwpx", "content": "x"}),
            "not a text file",
        ),
        (
            "edit_file",
            json!({"path": "a.hwpx", "old_string": "", "new_string": "x"}),
            "must hold",
        ),
        (
            "edit_file",
            json!({"path": "a.hwpx", "old_string": "다", "new_string": "x"}),
            "was not found",
        ),
        (
            "edit_file",
            json!({"path": "a.hwpx", "old_string": "가", "new_string": "x"}),
            "2 times",
        ),
        (
            "edit_file",
            json!({"path": "a.hwpx", "old_string": "가", "new_string": "가", "replace_all": true}),
            "the same",
        ),
    ] {
        let verdict = review(&install, &workspace, tool, asked);
        assert!(
            matches!(&verdict, Verdict::Failed(error) if error.contains(reason)),
            "{reason}: {verdict:?}"
        );
    }
    let both = proposed(review(
        &install,
        &workspace,
        "edit_file",
        json!({"path": "a.hwpx", "old_string": "가", "new_string": "다", "replace_all": true}),
    ));
    assert_eq!(
        both["payload"]["change"]["changes"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
}

#[tokio::test]
async fn the_tools_read_documents_and_never_write_a_reviewed_format_themselves() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::new(dir.path().join("ws")).expect("workspace");
    let hwpx = report(&["첫 줄", "둘째 줄"]);
    std::fs::write(workspace.root().join("a.hwpx"), &hwpx).expect("seed");
    std::fs::write(workspace.root().join("b.xlsx"), workbook()).expect("seed");
    let tools = NativeTools::new(
        workspace.clone(),
        ToolConfig::default().with_native_readonly(true),
        WorkerClient::new("http://127.0.0.1:1"),
    )
    .with_formats(Arc::new(PipelineFormats));
    let scope = CallScope::default();
    let ask = async |tool: &str, asked: Value, risk: &str| {
        let policy = ToolPolicy {
            risk: risk.into(),
            ..ToolPolicy::default()
        };
        tools
            .execute(NativeCall {
                tool,
                args: &args(asked),
                policy: &policy,
                scope: &scope,
                origin: TrustLabel::UserDirect,
            })
            .await
    };
    let read = result(ask("read_document", json!({"path": "a.hwpx"}), "read").await);
    assert!(read["text"]
        .as_str()
        .is_some_and(|text| text.contains("둘째 줄")));
    assert_eq!(read["reader"], "native");
    let sheet = result(ask("read_document", json!({"path": "b.xlsx"}), "read").await);
    assert_eq!(sheet["sheet_audit"]["errors"], 1);
    assert!(sheet.get("merged_tables").is_none());
    std::fs::write(
        workspace.root().join("c.html"),
        "<table><tr><th rowspan=2>지역<th colspan=2>매출<tr><th>1분기<th>2분기<tr><td rowspan=2>서울<td>1<td>2<tr><td>3<td>4</table>",
    )
    .expect("seed");
    let page = result(ask("read_document", json!({"path": "c.html"}), "read").await);
    assert_eq!(
        page["merged_tables"],
        json!([{
            "table": 1,
            "columns": ["지역", "매출 / 1분기", "매출 / 2분기"],
            "rows": [["서울", "1", "2"], ["서울", "3", "4"]],
        }])
    );
    for (tool, asked) in [
        (
            "edit_file",
            json!({"path": "a.hwpx", "old_string": "첫", "new_string": "x"}),
        ),
        ("write_file", json!({"path": "a.hwpx", "content": "x"})),
        (
            "local_write",
            json!({"path": workspace.root().join("a.hwpx"), "content": "x"}),
        ),
    ] {
        let outcome = ask(tool, asked, "write").await;
        assert!(
            matches!(&outcome, ToolOutcome::Error(error) if error.contains("reviewed change proposal")),
            "{tool}: {outcome:?}"
        );
    }
    assert_eq!(
        std::fs::read(workspace.root().join("a.hwpx")).expect("read"),
        hwpx
    );
}
