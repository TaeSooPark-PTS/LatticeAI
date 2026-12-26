//! What is kept between runs is used only while everything that it rests on is the same.

use serde_json::{json, Value};

use crate::{file, letters, printed, Fallible, Workspace};

const SALES: [&str; 5] = [
    "import csv\n세율 = 0.1",
    "with open('매출.csv', encoding='utf-8') as f:\n    매출 = [(줄['지역'], int(줄['금액'])) for 줄 in csv.DictReader(f)]\nlen(매출)",
    "합계 = {}\nfor 지역, 금액 in 매출:\n    합계[지역] = 합계.get(지역, 0) + 금액\n합계",
    "print(f\"세금 {sum(합계.values()) * 세율:,.0f}원\")",
    "import os\nos.makedirs('out', exist_ok=True)\nwith open('out/결과.csv', 'w', encoding='utf-8') as f:\n    for 지역, 금액 in sorted(합계.items()):\n        f.write(f'{지역},{금액}\\n')",
];
const DATA: &str = "지역,금액\n서울,1200000\n부산,800000\n서울,300000\n";

#[test]
fn changed_input_renews_exactly_what_rests_on_it() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let first = workspace.run(&SALES, &[("매출.csv", DATA.as_bytes())])?;
    assert_eq!(letters(&first), "rrrrr");
    assert!(printed(&first)?.contains("세금 230,000원"));
    assert_eq!(first.output["files"][0]["path"], "out/결과.csv");
    assert_eq!(
        file(&first, "out_결과.csv")?,
        "부산,800000\n서울,1500000\n".as_bytes()
    );

    let again = workspace.run(&SALES, &[("매출.csv", DATA.as_bytes())])?;
    assert_eq!(letters(&again), "ccccc");
    assert_eq!(again.output["run"], first.output["run"]);
    for name in ["분석.ipynb", "분석.graph.json", "out_결과.csv"] {
        assert_eq!(file(&again, name)?, file(&first, name)?, "{name}");
    }

    let more = DATA.replace("800000", "900000");
    let data: [(&str, &[u8]); 1] = [("매출.csv", more.as_bytes())];
    let plan = workspace.with("plan", &SALES, &data, json!({}))?;
    assert_eq!(letters(&plan), "cswww", "{:#}", plan.output);
    assert_eq!(
        plan.output["cells"][1]["reasons"][0]["text"],
        "파일 `매출.csv`의 내용이 바뀌었습니다"
    );
    let changed = workspace.run(&SALES, &data)?;
    assert_eq!(letters(&changed), "crrrr");
    assert!(printed(&changed)?.contains("세금 240,000원"));
    assert_eq!(
        file(&changed, "out_결과.csv")?,
        "부산,900000\n서울,1500000\n".as_bytes()
    );
    assert_ne!(changed.output["run"], first.output["run"]);
    assert_eq!(
        changed.output["run"],
        Workspace::default().run(&SALES, &data)?.output["run"]
    );

    let back = workspace.run(&SALES, &[("매출.csv", DATA.as_bytes())])?;
    assert_eq!(letters(&back), "ccccc");
    assert_eq!(back.output["run"], first.output["run"]);
    Ok(())
}

#[test]
fn an_unused_file_renews_nothing_and_a_new_line_order_stops_early() -> Fallible<()> {
    let mut workspace = Workspace::default();
    workspace.run(&SALES, &[("매출.csv", DATA.as_bytes()), ("메모.txt", b"1")])?;
    let other = workspace.run(&SALES, &[("매출.csv", DATA.as_bytes()), ("메모.txt", b"2")])?;
    assert_eq!(letters(&other), "ccccc");
    let swapped = "지역,금액\n서울,300000\n부산,800000\n서울,1200000\n";
    let swapped = workspace.run(
        &SALES,
        &[("매출.csv", swapped.as_bytes()), ("메모.txt", b"2")],
    )?;
    assert_eq!(letters(&swapped), "crrcc");
    Ok(())
}

#[test]
fn kept_and_fresh_runs_agree_on_tricky_cells() -> Fallible<()> {
    let books: [&[&str]; 8] = [
        &["a = [1, 2]\nb = a", "a.append(9)", "print(b)", "b.clear()\nprint(a)"],
        &["n = 1", "def f(x):\n    return x + n", "print(f(1))", "n = 5", "print(f(1))"],
        &["import random", "x = random.random()", "y = random.random()", "print(x, y)"],
        &["import numpy as np\ng = np.random.default_rng(3)", "p = g.normal(size=3)", "q = g.normal(size=3)", "print(p, q)"],
        &["class 상자:\n    def __init__(self):\n        self.안 = []", "s = 상자()", "s.안.append(1)", "s.안.append(2)\nprint(s.안)"],
        &["def 세기():\n    n = [0]\n    def 하나():\n        n[0] += 1\n        return n[0]\n    return 하나\nf = 세기()", "f()", "f()", "print(f())"],
        &["open('기록.txt', 'a').write('하나')", "open('기록.txt', 'a').write('둘')", "print(open('기록.txt').read())"],
        &["import os\nos.environ['나라'] = '한국'", "print(os.environ['나라'])", "del os.environ['나라']", "print('나라' in os.environ)"],
    ];
    std::thread::scope(|scope| {
        let runs: Vec<_> = books
            .iter()
            .map(|book| {
                scope.spawn(move || -> Result<(), String> {
                    let told = |error: Box<dyn std::error::Error>| format!("{}: {error}", book[0]);
                    let mut workspace = Workspace::default();
                    let mut cells: Vec<String> =
                        book.iter().map(|cell| (*cell).to_owned()).collect();
                    for change in 0..=book.len() {
                        if let Some(number) = change.checked_sub(1) {
                            cells[number].push_str("\n새것 = 1");
                        }
                        let list: Vec<&str> = cells.iter().map(String::as_str).collect();
                        let kept = workspace.run(&list, &[]).map_err(told)?;
                        let fresh = Workspace::default().run(&list, &[]).map_err(told)?;
                        if kept.output["run"] != fresh.output["run"] {
                            return Err(format!("{list:?}: {}", letters(&kept)));
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        for run in runs {
            run.join().map_err(|_| "a run broke")??;
        }
        Ok(())
    })
}

#[test]
fn seed_and_failures() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let cells = [
        "import random\nx = 1",
        "print(random.randint(0, 10**9))",
        "print(x)",
    ];
    let one = workspace.with("run", &cells, &[], json!({ "seed": 1 }))?;
    let two = workspace.with("run", &cells, &[], json!({ "seed": 2 }))?;
    assert_eq!(letters(&two), "crc");
    assert_eq!(two.output["cells"][1]["reasons"][0]["kind"], "chance");
    assert_ne!(printed(&one)?, printed(&two)?);
    assert_eq!(
        printed(&one)?,
        printed(&workspace.with("run", &cells, &[], json!({ "seed": 1 }))?)?
    );

    let cells = ["값 = '열둘'", "수 = 1\nint(값)", "print(수)"];
    let failed = workspace.run(&cells, &[])?;
    assert_eq!(letters(&failed), "rfn");
    assert_eq!(failed.output["cells"][1]["error"]["name"], "ValueError");
    assert_eq!(failed.output["cells"][1]["error"]["line"], 2);
    let mended = workspace.run(&["값 = '12'", cells[1], cells[2]], &[])?;
    assert_eq!(letters(&mended), "rrr");
    Ok(())
}

#[test]
fn damaged_or_lost_records_only_cost_time() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let data: [(&str, &[u8]); 1] = [("매출.csv", DATA.as_bytes())];
    let first = workspace.run(&SALES, &data)?;
    let whole = workspace.kept.clone();
    assert!(whole.len() > 3);
    let mut edited = SALES.map(str::to_owned);
    edited[2].push(' ');
    edited[3] = "print(len(합계), 세율)".into();
    let edited: Vec<&str> = edited.iter().map(String::as_str).collect();
    let right = Workspace::default().run(&edited, &data)?;
    for number in 0..whole.len() * 2 {
        workspace.kept.clone_from(&whole);
        let at = number / 2;
        if number % 2 == 0 {
            workspace.kept.remove(at);
        } else {
            let middle = workspace.kept[at].1.len() / 2;
            workspace.kept[at].1[middle] ^= 0x55;
        }
        let run = workspace.run(&edited, &data)?;
        assert_eq!(
            run.output["run"],
            right.output["run"],
            "{} {}",
            whole[at].0,
            letters(&run)
        );
        assert_eq!(file(&run, "out_결과.csv")?, file(&first, "out_결과.csv")?);
    }
    Ok(())
}

#[test]
fn scripts_and_saved_notebooks_keep_their_form() -> Fallible<()> {
    let mut workspace = Workspace::default();
    let script = "# %% [markdown]\n# # 제목\n# %%\na = 2\n# %%\nprint('값', a)\n";
    let outcome = workspace.call(
        "run",
        &[("notebook", "분석.py", script.as_bytes())],
        json!({}),
    )??;
    assert_eq!(letters(&outcome), "rr");
    assert!(printed(&outcome)?.contains("값 2"));
    let book = json!({
        "cells": [
            { "cell_type": "markdown", "metadata": { "tags": ["머리"] }, "source": ["# 제목\n", "설명"] },
            { "cell_type": "code", "id": "ab12", "execution_count": 7, "metadata": { "collapsed": true }, "outputs": [], "source": ["x = 3\n", "x"] },
        ],
        "metadata": { "kernelspec": { "name": "python3", "display_name": "Python 3" }, "내것": 1 },
        "nbformat": 4, "nbformat_minor": 5,
    });
    let bytes = book.to_string().into_bytes();
    let outcome = workspace.call("run", &[("notebook", "분석.ipynb", &bytes)], json!({}))??;
    let written: Value = serde_json::from_slice(file(&outcome, "분석.ipynb")?)?;
    assert_eq!(written["cells"][0], book["cells"][0]);
    assert_eq!(written["cells"][1]["id"], "ab12");
    assert_eq!(written["cells"][1]["metadata"]["collapsed"], true);
    assert_eq!(
        written["cells"][1]["outputs"][0]["output_type"],
        "execute_result"
    );
    assert_eq!(written["metadata"]["내것"], 1);
    Ok(())
}

/// What every random notebook begins with.
const START: &str = "a = [3]\nb = a\nc = {'목록': b}\nn = 5\nopen('기록.txt', 'w').close()\ndef f(): return n\nclass 점: 수 = 1\np = 점()\np.값 = [0]";

/// Statements that share, change, hide and rebind the same few names.
const POOL: [&str; 20] = [
    "a = [1, 2]",
    "b = a",
    "a.append(len(a))",
    "a = a + [7]",
    "c = {'목록': b}",
    "c['목록'].append('추가')",
    "b = 0",
    "n = n + 1 if 'n' in globals() else 1",
    "def f():\n    return (n, len(a))",
    "print(f())",
    "import random\nn = random.randint(0, 99)",
    "a = sorted(map(str, a))",
    "with open('기록.txt', 'a') as 파일:\n    파일.write(str(a))",
    "print(open('기록.txt').read())",
    "class 점:\n    수 = n",
    "p = 점()\np.값 = a",
    "p.값.append(점.수)",
    "print(p.값, 점.수)",
    "b = list(a)",
    "print(a, c)",
];

#[test]
fn random_notebooks_agree_with_fresh_runs() -> Fallible<()> {
    let run_one = |seed: u64| -> Result<(usize, usize), String> {
        let told = |error: Box<dyn std::error::Error>| format!("{seed}: {error}");
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut pick = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).unwrap_or(0) % below
        };
        let mut cells: Vec<&str> = vec![START];
        cells.extend((0..9).map(|_| POOL[pick(POOL.len())]));
        let mut workspace = Workspace::default();
        let (mut cached, mut all) = (0, 0);
        for _ in 0..4 {
            let kept = workspace.run(&cells, &[]).map_err(told)?;
            let fresh = Workspace::default().run(&cells, &[]).map_err(told)?;
            if kept.output["run"] != fresh.output["run"] {
                return Err(format!("{seed} {}: {cells:#?}", letters(&kept)));
            }
            cached += letters(&kept).matches('c').count();
            all += cells.len();
            let at = 1 + pick(cells.len() - 1);
            cells[at] = POOL[pick(POOL.len())];
        }
        Ok((cached, all))
    };
    let base = std::env::var("REPRO_SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or(1);
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4)
            .map(|lane| {
                scope.spawn(move || {
                    (0..3)
                        .map(|turn| run_one(base + lane * 3 + turn))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        let (mut cached, mut all) = (0, 0);
        for run in runs {
            for (one, whole) in run.join().map_err(|_| "a run broke")?? {
                cached += one;
                all += whole;
            }
        }
        eprintln!("{cached} of {all} cells came from the last run");
        assert!(cached * 5 > all, "{cached} of {all}");
        Ok(())
    })
}
