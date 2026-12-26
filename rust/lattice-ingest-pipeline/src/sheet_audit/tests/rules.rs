use super::*;

fn issue<'a>(report: &'a AuditReport, cell: &str) -> &'a Issue {
    &report
        .findings
        .iter()
        .find(|finding| finding.at.cell == cell)
        .unwrap_or_else(|| panic!("no finding at {cell}: {:?}", report.findings))
        .issue
}

#[test]
fn circular_references_show_a_closed_path() {
    let report = audited(&[&["=B1", "=C1+1", "=SUM(A1:A3)", "=A1"], &["=A2"]]);
    assert_eq!(
        kinds(&report),
        ["A1 circular_reference", "A2 circular_reference"]
    );
    let Issue::CircularReference { path, members, .. } = issue(&report, "A1") else {
        panic!("cycle expected");
    };
    let cells: Vec<_> = path.iter().map(|at| at.cell.as_str()).collect();
    assert_eq!(cells, ["A1", "B1", "C1"]);
    assert_eq!(*members, 3);
}

#[test]
fn asking_for_a_position_is_not_a_circle() {
    assert!(kinds(&audited(&[&["=ROW(A1)+COLUMNS(A1:B1)"]])).is_empty());
}

#[test]
fn circles_through_names_tables_and_other_sheets_are_found() {
    let mut book = workbook(vec![
        sheet("One", &[&["=Two!A1"], &["Qty"], &["=total"]]),
        sheet("Two", &[&["=One!A1"]]),
    ]);
    book.names.push(DefinedName {
        name: "Total".into(),
        sheet: None,
        formula: "SUM(Data[Qty])".into(),
    });
    book.tables.push(NamedTable {
        name: "Data".into(),
        area: Area {
            sheet: 0,
            first_col: 0,
            last_col: 0,
            first_row: 1,
            last_row: 2,
        },
        columns: vec!["Qty".into()],
        header_rows: 1,
        totals_rows: 0,
    });
    let report = audit_workbook(&book, &BuiltinUnits);
    assert_eq!(
        kinds(&report),
        ["A1 circular_reference", "A3 circular_reference"]
    );
}

#[test]
fn random_graphs_agree_with_a_plain_search() {
    let mut state = 7u64;
    let mut random = |limit: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % limit
    };
    for _ in 0..400 {
        let size = 2 + random(10) as usize;
        let mut reads = vec![vec![false; size]; size];
        let mut rows = Vec::new();
        for reader in reads.iter_mut() {
            let from = random(size as u64) as usize;
            let to = (from + random(3) as usize).min(size - 1);
            if random(4) == 0 {
                rows.push("=1".to_string());
                continue;
            }
            reader[from..=to].fill(true);
            rows.push(format!("=SUM(A{}:A{})", from + 1, to + 1));
        }
        for middle in 0..size {
            for from in 0..size {
                for to in 0..size {
                    reads[from][to] |= reads[from][middle] && reads[middle][to];
                }
            }
        }
        let mut expected = 0;
        for (at, row) in reads.iter().enumerate() {
            let first = (0..at).all(|other| !(row[other] && reads[other][at]));
            expected += usize::from(row[at] && first);
        }
        let lines: Vec<Vec<&str>> = rows.iter().map(|text| vec![text.as_str()]).collect();
        let lines: Vec<&[&str]> = lines.iter().map(Vec::as_slice).collect();
        let report = audited(&lines);
        let mut found = 0;
        for finding in &report.findings {
            if let Issue::CircularReference { path, .. } = &finding.issue {
                found += 1;
                let at = |cell: &CellAddress| cell.cell[1..].parse::<usize>().expect("row") - 1;
                for (index, cell) in path.iter().enumerate() {
                    let next = &path[(index + 1) % path.len()];
                    let formula = &rows[at(cell)];
                    let (from, to) = formula[6..formula.len() - 1]
                        .split_once(":A")
                        .expect("range");
                    let range = from.parse::<usize>().expect("row")..=to.parse().expect("row");
                    assert!(range.contains(&(at(next) + 1)), "{rows:?}");
                }
            }
        }
        assert_eq!(found, expected, "{rows:?}");
    }
}

#[test]
fn errors_name_the_cell_they_came_from() {
    let mut book = workbook(vec![sheet(
        "S",
        &[&["#N/A", "=A1*2", "=SUM(B1:B2)"], &["=#REF!+1"]],
    )]);
    for at in [(0, 1), (0, 2)] {
        book.sheets[0].cells.get_mut(&at).expect("cell").value = CellValue::Error("#N/A".into());
    }
    let report = audit_workbook(&book, &BuiltinUnits);
    assert_eq!(
        kinds(&report),
        [
            "A1 error_value",
            "B1 error_value",
            "C1 error_value",
            "A2 broken_reference"
        ]
    );
    let Issue::ErrorValue { source, .. } = issue(&report, "C1") else {
        panic!("error expected");
    };
    assert_eq!(
        source.as_ref().map(ToString::to_string).as_deref(),
        Some("S!A1")
    );
    let missing = audited(&[&["=Gone!A1"]]);
    assert_eq!(kinds(&missing), ["A1 broken_reference"]);
}

#[test]
fn numbers_inside_formulas_are_listed_but_conversions_are_not() {
    let constants = |formula: &str| {
        let report = audited(&[&["1", formula]]);
        match report.findings.first().map(|finding| &finding.issue) {
            Some(Issue::HardcodedConstant { constants }) => constants.join(" "),
            _ => String::new(),
        }
    };
    assert_eq!(constants("=A1*1.1+5000"), "1.1 5000");
    assert_eq!(constants("=IF(A1>10,A1*(1-3.3%),0)"), "3.3%");
    assert_eq!(constants("=SUM(A1,250)"), "250");
    assert_eq!(constants("=A1/1000*12"), "");
    assert_eq!(constants("=ROUND(A1,2)+VLOOKUP(A1,A:A,3,0)"), "");
    assert_eq!(constants("=4200"), "4200");
}

#[test]
fn a_typed_number_or_another_formula_between_copies_is_reported() {
    let report = audited(&[
        &["1", "2", "=A1*B1"],
        &["1", "2", "=A2*B2"],
        &["1", "2", "777"],
        &["1", "2", "=A4*B4"],
        &["1", "2", "=A5+B5"],
        &["1", "2", "=A6*B6"],
        &["1", "2", "=SUM(C1:C6)"],
    ]);
    assert_eq!(
        kinds(&report),
        ["C3 overwritten_formula", "C5 inconsistent_formula"]
    );
    let Issue::OverwrittenFormula { value, expected } = issue(&report, "C3") else {
        panic!("overwritten formula expected");
    };
    assert_eq!((*value, expected.as_str()), (777.0, "A3*B3"));
}

#[test]
fn ranges_that_stop_short_are_reported_with_the_missing_cells() {
    let report = audited(&[
        &["Item", "Amount"],
        &["a", "10"],
        &["b", "20"],
        &["c", "30"],
        &["d", "40"],
        &["Total", "=SUM(B2:B3)"],
    ]);
    let Issue::RangeOmission { range, omitted } = issue(&report, "B6") else {
        panic!("omission expected");
    };
    assert_eq!(
        (range.cell.as_str(), omitted.cell.as_str()),
        ("B2:B3", "B4:B5")
    );
    let above = audited(&[&["10"], &["20"], &["30"], &["=SUM(A2:A3)"]]);
    assert_eq!(kinds(&above), ["A4 range_omission"]);
}

#[test]
fn complete_moving_and_split_ranges_are_not_omissions() {
    for rows in [
        &[&["2024"][..], &["10"], &["20"], &["=SUM(A2:A3)"]][..],
        &[
            &["1", ""],
            &["2", "=AVERAGE(A1:A2)"],
            &["3", "=AVERAGE(A2:A3)"],
            &["4", "=AVERAGE(A3:A4)"],
        ],
        &[
            &["1", "=SUM(A$1:A1)"],
            &["2", "=SUM(A$1:A2)"],
            &["3", "=SUM(A$1:A3)"],
        ],
        &[&["1"], &["2"], &["3"], &["4"], &["=SUM(A1:A2,A3:A4)"]],
        &[
            &["1"],
            &["2"],
            &["=SUM(A1:A2)"],
            &["4"],
            &["5"],
            &["=SUM(A4:A5)"],
        ],
    ] {
        assert!(kinds(&audited(rows)).is_empty(), "{rows:?}");
    }
}

#[test]
fn typed_numbers_that_cannot_be_seen_are_listed() {
    let mut book = workbook(vec![
        sheet(
            "Main",
            &[&["1", "=A1+Secret!A1"], &["5"], &["", "=SUM(A1:A2)"]],
        ),
        sheet("Secret", &[&["9"]]),
    ]);
    book.sheets[1].hidden = true;
    book.sheets[0].hidden_rows.push((1, 1));
    let report = audit_workbook(&book, &BuiltinUnits);
    assert_eq!(kinds(&report), ["B1 hidden_input", "B3 hidden_input"]);
    let Issue::HiddenInput { inputs, total } = issue(&report, "B1") else {
        panic!("hidden input expected");
    };
    assert_eq!((inputs[0].to_string().as_str(), *total), ("Secret!A1", 1));
}

#[test]
fn different_units_and_scales_are_never_added_silently() {
    let header = [
        "매출 (천원)",
        "비용 (원)",
        "무게 (kg)",
        "세율 (%)",
        "비용2 (천원)",
    ];
    let report = |formula: &str, title: &str| {
        let mut titles = header.to_vec();
        titles.push(title);
        let row = ["10", "2000", "3", "10", "4", formula];
        kinds(&audited(&[&titles, &row]))
    };
    assert_eq!(report("=A2-B2", ""), ["F2 unit_mismatch"]);
    assert_eq!(report("=A2+C2", ""), ["F2 unit_mismatch"]);
    assert_eq!(report("=SUM(A2:C2)", ""), ["F2 unit_mismatch"]);
    assert_eq!(report("=IF(A2>B2,1,0)", ""), ["F2 unit_mismatch"]);
    assert_eq!(report("=A2+D2", ""), ["F2 unit_mismatch"]);
    assert_eq!(report("=A2-E2", "이익 (원)"), ["F2 result_unit_mismatch"]);
    for (formula, title) in [
        ("=A2-E2", "이익 (천원)"),
        ("=A2*D2", "세금 (천원)"),
        ("=A2*1000-B2", "차이 (원)"),
        ("=A2/E2", "비율 (%)"),
        ("=A2*(1+10%)", "세후 (천원)"),
        ("=B2/C2", "단가"),
        ("=A2+5", ""),
    ] {
        assert!(report(formula, title).is_empty(), "{formula}");
    }
}

#[test]
fn units_follow_unlabelled_steps_and_sheet_captions() {
    let steps = audited(&[&["a (원)", "b", "c (kg)"], &["1", "=A2", "2", "=B2+C2"]]);
    assert_eq!(kinds(&steps), ["D2 unit_mismatch"]);
    let book = workbook(vec![
        sheet("1", &[&["(단위: 천원)"], &["", "매출"], &["", "5"]]),
        sheet("2", &[&["", "(단위: 원)"], &["매출"], &["7", "='1'!B3+A3"]]),
    ]);
    let report = audit_workbook(&book, &BuiltinUnits);
    assert_eq!(kinds(&report), ["B3 unit_mismatch"]);
}

#[test]
fn gaps_in_the_audit_are_stated() {
    let report = audited(&[&[
        "=A1:",
        "=[2]X!A1",
        "=INDIRECT(\"A\"&1)",
        "=nope+1",
        "=LET(x,1,x)",
    ]]);
    let notes: Vec<_> = report
        .notes
        .iter()
        .map(|note| serde_json::to_value(note).expect("json")["kind"].to_string())
        .collect();
    assert_eq!(
        notes,
        [
            "\"unread_formula\"",
            "\"external_reference\"",
            "\"dynamic_reference\"",
            "\"undefined_name\""
        ]
    );
}

#[test]
fn large_sheets_with_running_totals_stay_fast() {
    let mut data = Sheet {
        name: "S".into(),
        ..Sheet::default()
    };
    for row in 0..60_000u32 {
        data.cells.insert((row, 0), cell("3"));
        let running = format!("=SUM(A$1:A{0})+SUM(B$1:B{0})", row.max(1));
        data.cells
            .insert((row, 1), cell(if row == 0 { "=A1" } else { &running }));
    }
    let started = std::time::Instant::now();
    let report = audit_workbook(&workbook(vec![data]), &BuiltinUnits);
    assert!(kinds(&report).is_empty(), "{:?}", &report.findings[..1]);
    assert!(report.notes.is_empty());
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
