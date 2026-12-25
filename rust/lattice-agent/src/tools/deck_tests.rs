use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::tools::host::CallScope;
use crate::tools::sandbox::Workspace;
use crate::tools::sources::{Lender, SourceBook, SourceText, SourceUse};

#[derive(Debug, Default)]
struct Book {
    bound: Mutex<Vec<(String, Vec<SourceUse>)>>,
}

impl SourceBook for Book {
    fn find(&self, _: &str, _: usize, _: &CallScope) -> Result<Vec<SourceText>, String> {
        Ok(Vec::new())
    }

    fn read(&self, id: &str, _: &CallScope) -> Result<Option<SourceText>, String> {
        Ok((id == "n1").then(|| SourceText {
            id: "n1".into(),
            revision: "r1".into(),
            title: "Sales log".into(),
            text: "Sales were 100 in Q1 and 120 in Q2. The share rose to 35%. 비용은 1.5억이다."
                .into(),
        }))
    }

    fn bind(&self, path: &str, _: &str, uses: &[SourceUse], _: &CallScope) -> Result<(), String> {
        self.bound
            .lock()
            .unwrap()
            .push((path.into(), uses.to_vec()));
        Ok(())
    }
}

fn made(title: &str, slides: &Value, whole: &Value) -> Result<Composed, ToolError> {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("facts.txt"), "The plan has 7 steps.").unwrap();
    let workspace = Workspace::new(temp.path()).unwrap();
    let book = Book::default();
    let scope = CallScope::default();
    let mut sources = Sources::new(Lender {
        workspace: &workspace,
        formats: None,
        book: Some(&book),
        scope: &scope,
        role: "user",
    });
    compose(
        title,
        slides.as_array().unwrap(),
        Some(whole),
        &mut sources,
        &Checked::default(),
    )
}

#[test]
fn numbers_are_held_against_the_sources_of_their_own_point() {
    let deck = made(
        "Sales",
        &json!([{"title": "Growth", "bullets": [
            {"text": "Sales rose to 120", "sources": ["n1"]},
            {"text": "Sales rose to 130", "sources": [{"id": "n1", "quote": "120 in Q2"}]},
            {"text": "The share is 35%", "sources": ["n1"]},
            {"text": "The team is 35", "sources": ["n1"]},
            {"text": "The plan has 7 steps", "sources": ["facts.txt"]},
            {"text": "The plan has 7 steps", "sources": ["n1"]},
            {"text": "Without a source: 120"},
        ]}]),
        &Value::Null,
    )
    .unwrap();
    let open: Vec<_> = deck.slides[0]
        .points
        .iter()
        .map(|point| point.undecided.join(","))
        .collect();
    assert_eq!(open, ["", "130", "", "35", "", "7", "120"]);
    assert_eq!(deck.open, ["130", "35", "7", "120"]);
    assert_eq!(deck.slides[0].points[0].sources.len(), 1);
}

#[test]
fn a_point_rests_on_the_sources_of_its_slide_and_deck() {
    let deck = made(
        "Sales 120 of 2031",
        &json!([
            {"title": "Up to 100", "bullets": ["Sales were 100"], "sources": ["n1"]},
            {"title": "Later", "content": "Sales were 120\nSales were 121"},
        ]),
        &json!(["n1"]),
    )
    .unwrap();
    assert_eq!(deck.title_undecided, ["2031"]);
    assert!(deck.slides[0].title_undecided.is_empty());
    assert!(deck.slides[0].points[0].undecided.is_empty());
    assert_eq!(deck.slides[1].points[1].undecided, ["121"]);
}

#[test]
fn a_deck_without_sources_is_left_as_written_and_told() {
    let deck = made(
        "T",
        &json!([{"title": "A", "bullets": ["Up 40"]}]),
        &json!([]),
    )
    .unwrap();
    assert!(deck.slides[0].points[0].undecided.is_empty());
    assert_eq!(deck.open, ["40"]);
}

#[test]
fn chart_values_that_no_source_holds_are_left_out() {
    let deck = made(
        "T",
        &json!([{"title": "A", "chart": {
            "type": "line", "title": "Sales", "labels": ["Q1", "Q2", "Q3", "Q4"],
            "series": [{"name": "Sales", "values": ["100", 120, 140, null]},
                       {"name": "비용", "values": [1.5, null, null, null]}],
            "sources": ["n1"]}}]),
        &Value::Null,
    )
    .unwrap();
    let chart = deck.slides[0].chart.as_ref().unwrap();
    assert_eq!(chart.kind, ChartKind::Line);
    assert_eq!(
        chart.series[0].values,
        [Some(100.0), Some(120.0), None, None]
    );
    assert_eq!(chart.series[1].values[0], Some(1.5));
    assert_eq!(chart.undecided, ["Sales Q3 140"]);
}

#[test]
fn a_source_that_is_not_there_stops_the_deck() {
    for named in [
        json!(["gone"]),
        json!(["../outside.txt"]),
        json!([{"id": "n1", "quote": "Sales were 900"}]),
    ] {
        let slides = json!([{"title": "A", "bullets": [{"text": "x", "sources": named}]}]);
        assert!(made("T", &slides, &Value::Null).is_err(), "{slides}");
    }
}
