//! An agent changes a Word document only through a reviewed proposal of tracked changes.

#[allow(dead_code)]
mod review_queue_harness;

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use lattice_agent::kernel::policy::ToolPolicy;
use lattice_agent::kernel::proposals::{Governor, Verdict};
use lattice_agent::seam::worker::{ToolOutcome, WorkerClient};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeCall, NativeTools, ToolConfig, ToolHost};
use lattice_auth::TrustLabel;
use lattice_ingest_pipeline::DocxDocument;
use lattice_platform_agent::governance::document_edits::PipelineFormats;
use review_queue_harness::Install;
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MAIN: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn package(entries: &[(&str, String)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:pPr><w:pStyle w:val=\"Body7\"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>{text}</w:t></w:r></w:p>")
}

fn report(paragraphs: &[&str]) -> Vec<u8> {
    let body: String = paragraphs.iter().map(|text| paragraph(text)).collect();
    package(&[
        ("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".into()),
        ("_rels/.rels", format!("<Relationships xmlns=\"{PACKAGE_RELS}\"><Relationship Id=\"r1\" Type=\"{RELS}/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
        ("word/_rels/document.xml.rels", format!("<Relationships xmlns=\"{PACKAGE_RELS}\"><Relationship Id=\"r1\" Type=\"{RELS}/footnotes\" Target=\"footnotes.xml\"/></Relationships>")),
        ("word/document.xml", format!("<w:document xmlns:w=\"{MAIN}\"><w:body>{body}<w:p><w:r><w:t>끝</w:t></w:r><w:r><w:footnoteReference w:id=\"1\"/></w:r></w:p><w:sectPr/></w:body></w:document>")),
        ("word/footnotes.xml", format!("<w:footnotes xmlns:w=\"{MAIN}\"><w:footnote w:id=\"1\"><w:p><w:r><w:t>각주</w:t></w:r></w:p></w:footnote></w:footnotes>")),
        ("word/styles.xml", format!("<w:styles xmlns:w=\"{MAIN}\"><w:style w:styleId=\"Body7\"/></w:styles>")),
        ("customXml/keep.xml", "<untouched/>".into()),
    ])
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("archive");
    let mut text = String::new();
    archive
        .by_name(name)
        .expect("part")
        .read_to_string(&mut text)
        .expect("text");
    text
}

fn texts(bytes: &[u8]) -> Vec<String> {
    DocxDocument::open(bytes)
        .expect("document")
        .blocks()
        .iter()
        .map(|block| block.text.clone())
        .collect()
}

fn policy() -> ToolPolicy {
    ToolPolicy {
        risk: "write".into(),
        ..ToolPolicy::default()
    }
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
}

struct Desk {
    install: Install,
    workspace: Workspace,
}

impl Desk {
    async fn with(paragraphs: &[&str]) -> Self {
        let install = Install::start().await;
        let workspace = Workspace::new(&install.agent_root).expect("workspace");
        std::fs::write(workspace.root().join("보고서.docx"), report(paragraphs)).expect("seed");
        Self { install, workspace }
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.workspace.root().join("보고서.docx")).expect("read")
    }

    fn review(&self, tool: &str, asked: Value) -> Verdict {
        Governor {
            workspace: &self.workspace,
            store: &self.install.gov,
            user_email: Some("owner@lattice.test"),
            workspace_id: Some("personal"),
            conversation_id: None,
            formats: Some(&PipelineFormats),
        }
        .review(tool, &args(asked), &policy())
    }

    fn edit(&self, old: &str, new: &str) -> Value {
        let asked = json!({"path": "보고서.docx", "old_string": old, "new_string": new});
        match self.review("edit_file", asked) {
            Verdict::Proposed { proposal, .. } => proposal,
            other => panic!("a change of a document must be staged: {other:?}"),
        }
    }

    async fn approve(&self, proposal: &Value) -> (u16, Value) {
        let id = proposal["id"].as_str().expect("id");
        let path = format!("/api/proposals/{id}/approve");
        let answer = self
            .install
            .issue("POST", &path, None, "session:owner")
            .await;
        let body = serde_json::from_str(&answer.body).expect("json");
        (answer.status, body)
    }
}

#[tokio::test]
async fn an_approved_edit_becomes_tracked_changes_and_keeps_styles_and_notes() {
    let desk = Desk::with(&["머리글", "매출은 100억 원이다."]).await;
    let before = desk.bytes();
    let proposal = desk.edit("100억", "120억");
    assert_eq!(desk.bytes(), before);
    assert_eq!(proposal["kind"], "docx_update");
    assert_eq!(
        proposal["payload"]["diff"],
        json!([
            "--- a/보고서.docx",
            "+++ b/보고서.docx",
            "@@ document:1 @@",
            "-매출은 100억 원이다.",
            "+매출은 120억 원이다."
        ])
    );

    let (status, body) = desk.approve(&proposal).await;
    assert_eq!(status, 200, "{body}");
    let after = desk.bytes();
    assert_eq!(texts(&after)[1], "매출은 120억 원이다.");
    let xml = part(&after, "word/document.xml");
    assert!(xml.contains("<w:delText xml:space=\"preserve\">0</w:delText>"));
    assert!(xml.contains("w:author=\"Lattice AI\""));
    assert_eq!(xml.matches("w:val=\"Body7\"").count(), 2);
    assert!(xml.contains("<w:footnoteReference w:id=\"1\"/>"));
    for name in [
        "word/footnotes.xml",
        "word/styles.xml",
        "customXml/keep.xml",
    ] {
        assert_eq!(part(&after, name), part(&before, name), "{name}");
    }

    let (status, _) = desk.approve(&proposal).await;
    assert_eq!(status, 400);
    assert_eq!(desk.bytes(), after);
}

#[tokio::test]
async fn paragraphs_can_be_added_merged_and_removed_in_one_edit() {
    for (old, new, expected) in [
        ("나", "나\n\n새 문단", vec!["가", "나", "새 문단", "다"]),
        ("나", "앞\n\n나", vec!["가", "앞", "나", "다"]),
        ("가\n\n나", "가와 나", vec!["가와 나", "다"]),
        ("가\n\n나\n\n다", "가\n\n다", vec!["가", "다"]),
        ("나", "", vec!["가", "다"]),
        (
            "가\n\n나",
            "가\n\n중간\n\n나",
            vec!["가", "중간", "나", "다"],
        ),
    ] {
        let desk = Desk::with(&["가", "나", "다"]).await;
        let (status, body) = desk.approve(&desk.edit(old, new)).await;
        assert_eq!(status, 200, "{body}");
        let texts = texts(&desk.bytes());
        assert_eq!(texts[..expected.len()], expected, "{old:?} {new:?}");
        assert_eq!(texts.len(), expected.len() + 2);
    }
}

#[tokio::test]
async fn a_document_that_changed_since_the_proposal_is_left_alone() {
    let desk = Desk::with(&["하나"]).await;
    let proposal = desk.edit("하나", "둘");
    let other = report(&["하나", "더"]);
    std::fs::write(desk.workspace.root().join("보고서.docx"), &other).expect("drift");
    let (status, body) = desk.approve(&proposal).await;
    assert_eq!(status, 400);
    assert_eq!(
        body["detail"],
        "change proposal conflict (file_modified_since_proposal): 보고서.docx"
    );
    assert_eq!(desk.bytes(), other);
}

#[tokio::test]
async fn an_edit_that_names_no_single_place_or_crosses_a_note_is_not_staged() {
    let desk = Desk::with(&["가나", "가나"]).await;
    for (old, new, reason) in [
        ("", "x", "must hold"),
        ("다", "x", "was not found"),
        ("나\n\n다", "x", "was not found"),
        ("가", "x", "2 times"),
        ("끝\u{FFFC}", "x", "object"),
    ] {
        let verdict = desk.review(
            "edit_file",
            json!({"path": "보고서.docx", "old_string": old, "new_string": new}),
        );
        assert!(
            matches!(&verdict, Verdict::Failed(error) if error.contains(reason)),
            "{reason}: {verdict:?}"
        );
    }
    let whole = desk.review("write_file", json!({"path": "보고서.docx", "content": "x"}));
    assert!(matches!(&whole, Verdict::Failed(error) if error.contains("not a text file")));
}

#[tokio::test]
async fn what_the_agent_reads_can_be_edited_and_the_tools_never_write_it_themselves() {
    let desk = Desk::with(&["첫 줄", "둘째 줄"]).await;
    let before = desk.bytes();
    let tools = NativeTools::new(
        desk.workspace.clone(),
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
    let ToolOutcome::Result(read) =
        ask("read_document", json!({"path": "보고서.docx"}), "read").await
    else {
        panic!("the document was not read");
    };
    let text = read["text"].as_str().expect("text");
    assert!(text.contains("첫 줄\n\n둘째 줄"), "{text}");
    let edit =
        json!({"path": "보고서.docx", "old_string": "첫 줄\n\n둘째 줄", "new_string": "한 줄"});
    for (tool, asked) in [
        ("edit_file", edit),
        ("write_file", json!({"path": "보고서.docx", "content": "x"})),
    ] {
        let outcome = ask(tool, asked, "write").await;
        assert!(
            matches!(&outcome, ToolOutcome::Error(error) if error.contains("reviewed change proposal")),
            "{tool}: {outcome:?}"
        );
    }
    assert_eq!(desk.bytes(), before);
    let (status, body) = desk.approve(&desk.edit("첫 줄\n\n둘째 줄", "한 줄")).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(texts(&desk.bytes())[0], "한 줄");
}
