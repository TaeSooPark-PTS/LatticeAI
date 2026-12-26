//! Checks that a second run gives the same results, and says where and why it does not.

use serde_json::{json, Value};

use crate::{file, letters, notebook, Fallible, Workspace};

const STEADY: [&str; 4] = [
    "import random, json\n값 = [random.gauss(0, 1) for _ in range(1000)]",
    "평균 = sum(값) / len(값)\nprint(f'{평균:.12f}')",
    "묶음 = {'가', '나', '다', '라', '마'}\nprint(묶음)",
    "open('결과.json', 'w').write(json.dumps({'평균': 평균}))",
];

#[test]
fn a_steady_notebook_repeats() -> Fallible<()> {
    let outcome = Workspace::default().with("verify", &STEADY, &[], json!({}))?;
    assert_eq!(outcome.output["same"], true, "{:#}", outcome.output);
    assert_eq!(letters(&outcome), "ssss");
    assert_eq!(outcome.output["run"], outcome.output["other_run"]);
    let run = Workspace::default().run(&STEADY, &[])?;
    assert_eq!(run.output["run"], outcome.output["run"]);
    Ok(())
}

#[test]
fn unsteady_cells_are_named_with_their_cause() -> Fallible<()> {
    let cells = [
        "import time, uuid\na = 1",
        "지금 = time.time_ns()",
        "b = a + 1\nprint(b)",
        "print(지금)",
        "표 = uuid.uuid4().hex",
        "def 번호():\n    return time.perf_counter_ns()",
        "print(번호())",
    ];
    let outcome = Workspace::default().with("verify", &cells, &[], json!({}))?;
    assert_eq!(outcome.output["same"], false);
    assert_eq!(letters(&outcome), "sdsdssd", "{:#}", outcome.output);
    let causes = |cell: usize| outcome.output["cells"][cell]["causes"].to_string();
    assert!(causes(1).contains("clock"), "{}", causes(1));
    assert!(causes(3).contains("upstream"), "{}", causes(3));
    assert!(causes(6).contains("clock"), "{}", causes(6));
    Ok(())
}

#[test]
fn an_earlier_run_can_be_checked_on_its_own() -> Fallible<()> {
    let cells = [
        "금액 = [int(줄) for 줄 in open('금액.txt')]",
        "합 = sum(금액)\nprint(합)",
        "print('인사')",
    ];
    let data: [(&str, &[u8]); 1] = [("금액.txt", b"100\n200\n")];
    let run = Workspace::default().run(&cells, &data)?;
    let graph = file(&run, "분석.graph.json")?.to_vec();
    let source = notebook(&cells);
    let check = |amounts: &[u8], graph: &[u8]| -> Fallible<Value> {
        let files: [(&str, &str, &[u8]); 3] = [
            ("notebook", "분석.ipynb", &source),
            ("data", "금액.txt", amounts),
            ("record", "기록.json", graph),
        ];
        Ok(Workspace::default()
            .call("verify", &files, json!({}))??
            .output)
    };
    let same = check(b"100\n200\n", &graph)?;
    assert_eq!(
        (&same["same"], &same["against"], &same["record_intact"]),
        (&json!(true), &json!("record"), &json!(true))
    );
    let other = check(b"100\n201\n", &graph)?;
    assert_eq!(other["same"], false);
    assert_eq!(other["changed_data"], json!(["금액.txt"]));
    assert_eq!(other["cells"][0]["causes"], json!(["data"]));
    assert_eq!(other["cells"][1]["causes"], json!(["upstream"]));
    assert_eq!(other["cells"][2]["status"], "same");
    let forged = String::from_utf8(graph)?.replace("300", "999").into_bytes();
    let forged = check(b"100\n200\n", &forged)?;
    assert_eq!(
        (&forged["same"], &forged["record_intact"]),
        (&json!(false), &json!(false))
    );
    assert!(check(b"1", b"{}").is_err());
    Ok(())
}

#[test]
fn outputs_saved_in_the_notebook_are_compared() -> Fallible<()> {
    let cell = |source: &str, shown: &str| {
        json!({ "cell_type": "code", "execution_count": 1, "metadata": {}, "source": source,
            "outputs": [{ "output_type": "stream", "name": "stdout", "text": [shown] }] })
    };
    let book = json!({
        "cells": [cell("print(1 + 1)", "2\n"), cell("print(2 * 3)", "5\n"),
            { "cell_type": "code", "execution_count": null, "metadata": {}, "source": "x = 1", "outputs": [] }],
        "metadata": {}, "nbformat": 4, "nbformat_minor": 5,
    });
    let bytes = book.to_string().into_bytes();
    let outcome =
        Workspace::default().call("verify", &[("notebook", "분석.ipynb", &bytes)], json!({}))??;
    assert_eq!(outcome.output["same"], true);
    assert_eq!(outcome.output["saved_outputs_differ"], 1);
    assert_eq!(outcome.output["cells"][0]["as_saved"], true);
    assert_eq!(outcome.output["cells"][1]["as_saved"], false);
    assert_eq!(outcome.output["cells"][2]["as_saved"], Value::Null);
    Ok(())
}
