use super::*;

fn source() -> TableSource {
    TableSource::new(TableFormat::Docx)
}

fn sales() -> Table {
    let cells = vec![
        Cell::new(0, 0, "2026 실적").spanning(1, 5),
        Cell::new(1, 0, "지역").spanning(2, 1),
        Cell::new(1, 1, "매출").spanning(1, 2),
        Cell::new(1, 3, "비용").spanning(1, 2),
        Cell::new(2, 1, "상반기"),
        Cell::new(2, 2, "하반기"),
        Cell::new(2, 3, "상반기"),
        Cell::new(2, 4, "하반기"),
        Cell::new(3, 0, "서울").spanning(2, 1),
        Cell::new(3, 1, "10"),
        Cell::new(3, 2, "20"),
        Cell::new(3, 3, "5").spanning(1, 2),
        Cell::new(4, 1, "11"),
        Cell::new(4, 2, "21"),
        Cell::new(4, 3, "6"),
        Cell::new(4, 4, "7"),
    ];
    Table::new(TableParts::new(source(), cells)).expect("table")
}

#[test]
fn merged_cells_keep_their_position_and_header_path() {
    let table = sales();
    assert_eq!((table.rows(), table.cols()), (5, 5));
    assert_eq!(table.cell_at(4, 0).map(|cell| cell.row), Some(3));
    assert_eq!(table.row(3), ["서울", "10", "20", "5", "5"]);
    assert_eq!(table.header_rows(), 3);
    assert_eq!(table.header_basis(), HeaderBasis::Inferred);
    assert_eq!(table.column_path(2), ["매출", "하반기"]);
    assert_eq!(
        table.column_labels(),
        [
            "지역",
            "매출 / 상반기",
            "매출 / 하반기",
            "비용 / 상반기",
            "비용 / 하반기"
        ]
    );
}

#[test]
fn chunks_repeat_merged_texts_with_full_column_names() {
    let chunks = table_chunks([&sales()]);
    assert_eq!(chunks.len(), 1);
    let text = &chunks[0].text;
    assert!(
        text.contains("지역=서울; 매출 / 상반기=11; 매출 / 하반기=21"),
        "{text}"
    );
    assert_eq!(chunks[0].fields["cell_range"], "R4C1:R4C5, R5C1:R5C5");
    assert_eq!(chunks[0].fields["header_rows"], 3);
}

#[test]
fn conflicting_or_oversized_cells_are_rejected() {
    let build = |cells| Table::new(TableParts::new(source(), cells));
    assert_eq!(build(Vec::new()), Err(TableError::Empty));
    assert_eq!(
        build(vec![
            Cell::new(0, 0, "a").spanning(2, 2),
            Cell::new(1, 1, "b")
        ]),
        Err(TableError::Overlap { row: 1, col: 1 })
    );
    assert_eq!(
        build(vec![Cell::new(0, 0, "a"), Cell::new(0, 0, "b")]),
        Err(TableError::Overlap { row: 0, col: 0 })
    );
    assert_eq!(
        build(vec![Cell::new(0, 0, "a").spanning(0, 1)]),
        Err(TableError::Span { row: 0, col: 0 })
    );
    assert_eq!(
        build(vec![Cell::new(u32::MAX, 0, "a").spanning(2, 1)]),
        Err(TableError::Span {
            row: u32::MAX,
            col: 0
        })
    );
    assert_eq!(
        build(vec![Cell::new(0, 0, "a").spanning(u32::MAX, u32::MAX)]),
        Err(TableError::TooLarge)
    );
    let long = "가".repeat(1_000_000);
    assert_eq!(
        build(vec![Cell::new(0, 0, long).spanning(100, 100)]),
        Err(TableError::TooLarge)
    );
}

#[test]
fn absent_positions_and_repeated_names_stay_distinct() {
    let cells = vec![
        Cell::new(0, 0, "금액"),
        Cell::new(0, 1, "금액"),
        Cell::new(1, 1, "3"),
        Cell::new(9, 3, "끝"),
    ];
    let table = Table::new(TableParts::new(source(), cells)).expect("table");
    assert_eq!(table.cell_at(1, 0), None);
    assert_eq!(table.filled_rows(), [0, 1, 9]);
    assert_eq!(
        table.column_labels(),
        ["금액", "금액 (2)", "Column 3", "Column 4"]
    );
}

#[test]
fn row_headers_and_sheet_references_are_available() {
    let mut cells = vec![
        Cell::new(0, 0, "구분"),
        Cell::new(0, 1, "값"),
        Cell::new(1, 0, "합"),
        Cell::new(1, 1, "1"),
    ];
    cells[2].header = true;
    let mut parts = TableParts::new(TableSource::new(TableFormat::Xlsx), cells);
    parts.source.origin = (2, 25);
    parts.header_rows = Some(1);
    let table = Table::new(parts).expect("table");
    assert_eq!(table.row_path(1), ["합"]);
    assert_eq!(table.header_basis(), HeaderBasis::Declared);
    assert_eq!(table.reference(0, 0), "Z3");
    assert_eq!(table.reference(1, 1), "AA4");
}

#[test]
fn stored_tables_round_trip_and_are_checked_on_load() {
    let block = DocIR::Table(sales());
    let encoded = serde_json::to_value(&block).expect("encode");
    assert_eq!(encoded["type"], "table");
    let decoded: DocIR = serde_json::from_value(encoded.clone()).expect("decode");
    assert_eq!(decoded, block);
    let mut broken = encoded;
    broken["cells"][1]["col_span"] = 2.into();
    assert!(serde_json::from_value::<DocIR>(broken).is_err());
}
