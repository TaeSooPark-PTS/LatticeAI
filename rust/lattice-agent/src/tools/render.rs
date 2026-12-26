use serde_json::{json, Map, Value};

use crate::tools::args;
use crate::tools::deck::{compose, text_of, Checked};
use crate::tools::sandbox::ToolError;
use crate::tools::sources::{cited, Lender, Sources};

const CREATORS: [(&str, &str, &str); 4] = [
    ("create_docx", "docx", "document.docx"),
    ("create_pdf", "pdf", "document.pdf"),
    ("create_pptx", "pptx", "presentation.pptx"),
    ("create_xlsx", "xlsx", "spreadsheet.xlsx"),
];
/// The place of a source that a whole document rests on.
const WHOLE: &str = "document";

fn cell_of(value: &Value) -> lattice_render::Cell {
    match value {
        Value::Number(number) => number
            .as_f64()
            .map_or(lattice_render::Cell::Empty, lattice_render::Cell::Number),
        Value::Null => lattice_render::Cell::Empty,
        other => lattice_render::Cell::Text(text_of(Some(other))),
    }
}

fn sections_of(
    arguments: &Map<String, Value>,
    checked: &Checked,
) -> Vec<lattice_render::DocSection> {
    listed(arguments, "sections")
        .unwrap_or_default()
        .iter()
        .map(|section| lattice_render::DocSection {
            heading: checked.text(section.get("heading").or_else(|| section.get("title"))),
            body: checked.text(section.get("body").or_else(|| section.get("content"))),
        })
        .collect()
}

fn render_native(
    kind: &str,
    request: &Map<String, Value>,
    arguments: &Map<String, Value>,
    checked: &Checked,
) -> Result<Vec<u8>, ToolError> {
    let title = checked.text(request.get("title"));
    let outcome = match kind {
        "docx" => lattice_render::render_docx(
            &title,
            &checked.text(request.get("body")),
            &sections_of(arguments, checked),
        ),
        "pdf" => lattice_render::render_pdf(&title, &checked.text(request.get("body"))),
        "xlsx" => {
            let rows: Vec<Vec<lattice_render::Cell>> = request
                .get("rows")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            row.as_array()
                                .map(|cells| cells.iter().map(cell_of).collect())
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            lattice_render::render_xlsx(&text_of(request.get("sheet_name")), &rows)
        }
        other => return Err(ToolError::tool(format!("unknown document kind '{other}'"))),
    };
    outcome.map_err(|error| ToolError::tool(error.to_string()))
}

pub fn is_creator(tool: &str) -> bool {
    CREATORS.iter().any(|(name, _, _)| *name == tool)
}

fn listed(args: &Map<String, Value>, key: &str) -> Result<Vec<Value>, ToolError> {
    let raw = match args.get(key) {
        None => return Ok(Vec::new()),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .map_err(|error| ToolError::tool(format!("{key} is not valid JSON: {error}")))?,
        Some(other) => other.clone(),
    };
    match raw {
        Value::Array(items) => Ok(items),
        Value::Null => Ok(Vec::new()),
        other => Ok(vec![other]),
    }
}

fn body_to_str(body: Option<&Value>) -> String {
    match body {
        Some(Value::Array(items)) => items
            .iter()
            .map(lattice_base::pystr::py_str)
            .collect::<Vec<_>>()
            .join("\n\n"),
        Some(value) if lattice_base::pystr::is_truthy(value) => lattice_base::pystr::py_str(value),
        _ => String::new(),
    }
}

/// Renders a deck and notes the sources of its places by the slide on which each came to stand.
fn render_slides(
    request: &Map<String, Value>,
    arguments: &Map<String, Value>,
    checked: &Checked,
    sources: &mut Sources<'_>,
) -> Result<(Vec<u8>, Map<String, Value>), ToolError> {
    let slides = request
        .get("slides")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let title = text_of(request.get("title"));
    let deck = compose(&title, &slides, arguments.get("sources"), sources, checked)?;
    let made = lattice_render::deck::render_deck(&deck.title, &deck.title_undecided, &deck.slides)
        .map_err(|error| ToolError::tool(error.to_string()))?;
    for (slide, place, cited) in &deck.places {
        let number = made.starts.get(*slide).copied().unwrap_or_default();
        sources.note(&format!("slide {number}: {place}"), cited);
    }
    let mut told = Map::new();
    told.insert("slides".into(), json!(made.slides));
    if !deck.open.is_empty() {
        let key = if sources.count() > 0 {
            "undecided_numbers"
        } else {
            "numbers_without_source"
        };
        told.insert(key.into(), json!(deck.open));
    }
    Ok((made.bytes, told))
}

pub fn create_document(
    lender: Lender<'_>,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let Some((_, kind, default_name)) = CREATORS.iter().find(|(name, _, _)| *name == tool) else {
        return Err(ToolError::tool(format!(
            "'{tool}' has no document output target."
        )));
    };
    let workspace = lender.workspace;
    let filename = args::defaulted_str(arguments, "filename", default_name);

    let mut request = Map::new();
    let mut extra: Option<(&str, usize)> = None;
    match *kind {
        "xlsx" => {
            let rows = listed(arguments, "rows")?;
            if !rows.iter().all(Value::is_array) {
                return Err(ToolError::tool("Rows must be a list of lists."));
            }
            extra = Some(("rows", rows.len()));
            request.insert("rows".into(), Value::Array(rows));
            request.insert(
                "sheet_name".into(),
                json!(args::defaulted_str(arguments, "sheet_name", "Sheet1")),
            );
        }
        "pptx" => {
            let slides = listed(arguments, "slides")?;
            request.insert("slides".into(), Value::Array(slides));
            request.insert(
                "title".into(),
                json!(args::defaulted_str(arguments, "title", "")),
            );
        }
        _ => {
            request.insert(
                "title".into(),
                json!(args::defaulted_str(arguments, "title", "")),
            );
            request.insert("body".into(), json!(body_to_str(arguments.get("body"))));
        }
    }

    let relative = crate::tools::documents::document_output_target(tool, &filename)
        .ok_or_else(|| ToolError::tool(format!("'{tool}' has no document output target.")))?;
    let _precheck = workspace.resolve(&relative)?;

    let checked = Checked::default();
    let mut sources = Sources::new(lender);
    let (content, told) = if *kind == "pptx" {
        render_slides(&request, arguments, &checked, &mut sources)?
    } else {
        let whole = cited(arguments.get("sources"))?;
        sources.check(&whole)?;
        sources.note(WHOLE, &whole);
        (
            render_native(kind, &request, arguments, &checked)?,
            Map::new(),
        )
    };

    let target = workspace.resolve(&relative)?;
    let written = crate::tools::safe_io::safe_write_bytes(workspace, &target, &content)?;
    let path = workspace.relative(&target);
    let title = match text_of(request.get("title")) {
        title if title.trim().is_empty() => filename,
        title => title,
    };
    sources.bind(&path, &title)?;

    let mut result = Map::new();
    result.insert("path".into(), json!(path));
    result.extend(told);
    if let Some((key, count)) = extra {
        result.insert(key.into(), json!(count));
    }
    result.insert("bytes".into(), json!(written));
    if sources.count() > 0 {
        result.insert("sources".into(), json!(sources.count()));
    }
    let calculations = checked.0.into_inner();
    if calculations.marked() > 0 {
        result.insert("calculations".into(), json!(calculations));
    }
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::host::CallScope;
    use crate::tools::sandbox::Workspace;

    fn create_document(
        workspace: &Workspace,
        tool: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let lender = Lender {
            workspace,
            formats: None,
            book: None,
            scope: &CallScope::default(),
            role: "user",
        };
        super::create_document(lender, tool, arguments)
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn the_four_creators_are_the_document_target_table() {
        for (tool, _, _) in CREATORS {
            assert!(is_creator(tool), "{tool}");
            assert!(
                crate::tools::documents::document_output_target(tool, "x").is_some(),
                "{tool}"
            );
        }
        assert!(!is_creator("write_file"));
        assert_eq!(CREATORS.len(), 4);
    }

    #[test]
    fn a_json_string_of_rows_is_parsed_the_way_the_handler_parses_it() {
        let rows = listed(&args(json!({"rows": "[[1, 2], [3]]"})), "rows").expect("rows");
        assert_eq!(rows, vec![json!([1, 2]), json!([3])]);
        assert_eq!(
            listed(&Map::new(), "rows").expect("absent"),
            Vec::<Value>::new()
        );
        assert_eq!(
            listed(&args(json!({"rows": null})), "rows").expect("null"),
            Vec::<Value>::new()
        );
        let error = listed(&args(json!({"rows": "not json"})), "rows").expect_err("broken");
        assert!(
            error.message.starts_with("rows is not valid JSON: "),
            "{}",
            error.message
        );
    }

    #[test]
    fn non_list_rows_fail_before_writing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path()).expect("workspace");
        let error = create_document(&workspace, "create_xlsx", &args(json!({"rows": [1, 2]})))
            .expect_err("not lists");
        assert_eq!(error.message, "Rows must be a list of lists.");
        assert!(!workspace.root().join("generated_spreadsheets").exists());
    }

    #[test]
    fn the_body_join_is_pythons() {
        assert_eq!(body_to_str(Some(&json!(["a", "b"]))), "a\n\nb");
        assert_eq!(body_to_str(Some(&json!([]))), "");
        assert_eq!(body_to_str(Some(&json!("plain"))), "plain");
        assert_eq!(body_to_str(Some(&json!(null))), "");
        assert_eq!(body_to_str(None), "");
        assert_eq!(body_to_str(Some(&json!([1, true]))), "1\n\nTrue");
    }

    #[test]
    fn a_falsy_filename_becomes_the_creators_artifact_fallback() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path()).expect("workspace");
        let result = create_document(
            &workspace,
            "create_pdf",
            &args(json!({"title": "t", "filename": null})),
        )
        .expect("pdf");
        assert_eq!(result["path"], "generated_pdfs/artifact.pdf");
    }

    #[test]
    fn arguments_map_onto_the_lattice_render_contract() {
        assert_eq!(cell_of(&json!(2.5)), lattice_render::Cell::Number(2.5));
        assert_eq!(cell_of(&json!(null)), lattice_render::Cell::Empty);
        assert_eq!(
            cell_of(&json!(true)),
            lattice_render::Cell::Text("True".into())
        );
        let sections = sections_of(
            &args(json!({"sections": [{"heading": "H", "body": "B"}]})),
            &Checked::default(),
        );
        assert_eq!(sections[0].heading, "H");
        assert!(render_native("odt", &Map::new(), &Map::new(), &Checked::default()).is_err());
    }

    #[test]
    fn all_four_creators_write_native_documents_and_report_counts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path()).expect("workspace");
        let arguments = args(json!({
            "title": "보고서", "body": ["one", "two"], "rows": [[1], [2]], "slides": ["Intro"],
            "filename": "../report",
        }));
        for (tool, path, magic) in [
            (
                "create_docx",
                "generated_documents/report.docx",
                b"PK".as_slice(),
            ),
            (
                "create_xlsx",
                "generated_spreadsheets/report.xlsx",
                b"PK".as_slice(),
            ),
            (
                "create_pptx",
                "generated_presentations/report.pptx",
                b"PK".as_slice(),
            ),
            (
                "create_pdf",
                "generated_pdfs/report.pdf",
                b"%PDF".as_slice(),
            ),
        ] {
            let result = create_document(&workspace, tool, &arguments).expect(tool);
            assert_eq!(result["path"], path);
            let written = std::fs::read(workspace.root().join(path)).expect("document bytes");
            assert!(written.starts_with(magic), "{tool}");
            assert_eq!(result["bytes"], written.len());
            if tool == "create_xlsx" {
                assert_eq!(result["rows"], 2);
            }
            if tool == "create_pptx" {
                assert_eq!(result["slides"], 2);
            }
        }
    }

    #[test]
    fn a_wrong_calculation_is_marked_in_the_document_and_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path()).expect("workspace");
        let write = |body: &str| {
            let arguments = args(json!({"title": "합계", "body": body}));
            create_document(&workspace, "create_docx", &arguments).expect("document")
        };
        let result = write("총 비용은 3 kg + 5 km = 8 kg 입니다.\n12 * 12 = 145");
        assert_eq!(result["calculations"]["unit_mismatch"], 1, "{result}");
        assert_eq!(result["calculations"]["wrong"], 1, "{result}");
        assert!(write("12 * 12 = 144").get("calculations").is_none());
    }
}
