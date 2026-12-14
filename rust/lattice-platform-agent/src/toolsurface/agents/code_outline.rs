use super::{detail, require_user, AgentsState, HeaderMap, Response, State, StatusCode};
use axum::response::IntoResponse;
use lattice_code_grammar::{CodeLanguage, Parser};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub(super) struct Selection {
    filename: String,
    text: String,
    first_line: u32,
}

fn outline(selection: Selection) -> Option<Value> {
    let language = CodeLanguage::from_filename(&selection.filename)?;
    let mut parser = Parser::new();
    parser.set_language(&language.language()).ok()?;
    let tree = parser.parse(selection.text.as_bytes(), None)?;
    let root = tree.root_node();
    let mut cursor = root.walk();
    let spans: Vec<_> = root
        .named_children(&mut cursor)
        .take(40)
        .map(|node| {
            let start = node.start_position();
            let end = node.end_position();
            let last = end
                .row
                .saturating_sub(usize::from(end.column == 0))
                .max(start.row);
            json!({
                "kind": node.kind(),
                "start": selection.first_line as usize + start.row,
                "end": selection.first_line as usize + last,
            })
        })
        .collect();
    Some(json!({"language": language.label(), "partial": root.has_error(), "spans": spans}))
}

pub(super) async fn inspect(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(response) = require_user(&state.auth, &headers) {
        return response;
    }
    let Ok(selection) = serde_json::from_slice::<Selection>(&body) else {
        return detail(StatusCode::BAD_REQUEST, "invalid selection");
    };
    if selection.text.len() > 65536 || selection.first_line == 0 {
        return detail(StatusCode::BAD_REQUEST, "invalid selection range");
    }
    match tokio::task::spawn_blocking(move || outline(selection)).await {
        Ok(Some(result)) => axum::Json(result).into_response(),
        Ok(None) => detail(StatusCode::UNPROCESSABLE_ENTITY, "unsupported code grammar"),
        Err(_) => detail(StatusCode::INTERNAL_SERVER_ERROR, "code parsing failed"),
    }
}

#[test]
fn selection_lines_are_absolute_and_source_text_is_not_echoed() {
    let result = outline(Selection {
        filename: "example.rs".into(),
        first_line: 42,
        text: "fn example() {\n let secret = 1;\n}".into(),
    })
    .unwrap();
    assert_eq!(
        result["spans"][0],
        json!({"kind":"function_item","start":42,"end":44})
    );
    assert!(!result.to_string().contains("secret"));
}
