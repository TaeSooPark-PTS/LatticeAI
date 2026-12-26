use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::*;

fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

const TYPES: &str = r#"<Types xmlns="x"/>"#;
const ROOT: &str = r#"<Relationships><Relationship Id="r1" Type="x/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const STYLES: &str = r##"<styleSheet><numFmts><numFmt numFmtId="170" formatCode="#,##0&quot;원&quot;"/><numFmt numFmtId="171" formatCode="[$$-409]#,##0"/><numFmt numFmtId="172" formatCode=";;;"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="170"/><xf numFmtId="171"/><xf numFmtId="172"/></cellXfs></styleSheet>"##;

fn xlsx(workbook: &str, sheets: &[&str]) -> Vec<u8> {
    let mut relations = String::from(
        r#"<Relationships><Relationship Id="st" Type="x/styles" Target="styles.xml"/><Relationship Id="vba" Type="x/vbaProject" Target="vbaProject.bin"/>"#,
    );
    let mut parts = vec![
        ("[Content_Types].xml".to_string(), TYPES.to_string()),
        ("_rels/.rels".into(), ROOT.into()),
        ("xl/workbook.xml".into(), workbook.into()),
        ("xl/styles.xml".into(), STYLES.into()),
        ("xl/vbaProject.bin".into(), "never read".into()),
    ];
    for (index, sheet) in sheets.iter().enumerate() {
        relations.push_str(&format!(
            r#"<Relationship Id="s{index}" Type="x/worksheet" Target="worksheets/sheet{index}.xml"/>"#
        ));
        parts.push((
            format!("xl/worksheets/sheet{index}.xml"),
            format!("<worksheet>{sheet}</worksheet>"),
        ));
    }
    relations.push_str("</Relationships>");
    parts.push(("xl/_rels/workbook.xml.rels".into(), relations));
    let parts: Vec<(&str, &str)> = parts
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_str()))
        .collect();
    package(&parts)
}

fn audit(name: &str, bytes: &[u8]) -> AuditReport {
    audit_spreadsheet(name, bytes)
        .expect("readable")
        .expect("spreadsheet")
}

#[test]
fn xlsx_shared_array_and_formatted_cells_are_audited() {
    let workbook = r#"<workbook xmlns:r="r"><sheets><sheet name="Main" r:id="s0"/><sheet name="Notes" state="veryHidden" r:id="s1"/></sheets><definedNames><definedName name="rate">Notes!$A$1</definedName></definedNames></workbook>"#;
    let main = r#"<sheetData>
        <row r="1"><c r="A1" s="1"><v>1000</v></c><c r="B1" s="2"><v>3</v></c><c r="C1"><f t="shared" ref="C1:C3" si="0">A1+B1</f><v>1003</v></c><c r="D1"><f t="array" ref="D1:D2">A1:A2*2</f><v>2</v></c><c r="E1"><f>rate*A1</f><v>1</v></c></row>
        <row r="2"><c r="A2" s="1"><v>5</v></c><c r="B2" s="1"><v>6</v></c><c r="C2"><f t="shared" si="0"/><v>11</v></c><c r="D2"><v>10</v></c></row>
        <row r="3"><c r="C3" t="e"><f t="shared" si="0"/><v>#VALUE!</v></c></row>
        </sheetData>"#;
    let notes = r#"<sheetData><row r="1"><c r="A1"><v>0.3</v></c></row></sheetData>"#;
    let bytes = xlsx(workbook, &[main, notes]);
    let report = audit("book.xlsm", &bytes);
    assert_eq!(
        kinds(&report),
        ["C1 unit_mismatch", "E1 hidden_input", "C3 error_value"]
    );
    assert_eq!(report.macro_parts, ["xl/vbaProject.bin"]);
    assert_eq!((report.formulas, report.sheets), (6, 2));
    let third = report
        .findings
        .iter()
        .find(|finding| finding.at.cell == "C3")
        .expect("finding");
    assert_eq!(third.formula.as_deref(), Some("A3+B3"));
    assert_eq!(audit("book.xlsm", &bytes), report);
}

#[test]
fn excel_tables_resolve_their_columns() {
    let workbook =
        r#"<workbook xmlns:r="r"><sheets><sheet name="Main" r:id="s0"/></sheets></workbook>"#;
    let sheet = r#"<sheetData><row r="1"><c r="A1" t="str"><v>Qty</v></c><c r="B1" t="str"><v>Sum</v></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><f>T[[#This Row],[Sum]]+T[@Qty]</f><v>1</v></c></row><row r="3"><c r="B3"><f>SUM(T[Qty])+T[Gone]</f><v>1</v></c></row></sheetData><tableParts xmlns:r="r" count="1"><tablePart r:id="t1"/></tableParts>"#;
    let mut parts = xlsx(workbook, &[sheet]);
    let mut writer = zip::ZipWriter::new_append(Cursor::new(&mut parts)).expect("append");
    for (name, body) in [
        (
            "xl/worksheets/_rels/sheet0.xml.rels",
            r#"<Relationships><Relationship Id="t1" Type="x/table" Target="../tables/table1.xml"/></Relationships>"#,
        ),
        (
            "xl/tables/table1.xml",
            r#"<table displayName="T" ref="A1:B2"><tableColumns><tableColumn name="Qty"/><tableColumn name="Sum"/></tableColumns></table>"#,
        ),
    ] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(body.as_bytes()).expect("body");
    }
    writer.finish().expect("package");
    assert_eq!(
        kinds(&audit("a.xlsx", &parts)),
        ["B2 circular_reference", "B3 broken_reference"]
    );
}

fn ods(content: &str) -> Vec<u8> {
    let content = format!(
        r#"<office:document-content><office:automatic-styles><style:style style:name="off" style:family="table"><style:table-properties table:display="false"/></style:style></office:automatic-styles><office:body><office:spreadsheet>{content}</office:spreadsheet></office:body></office:document-content>"#
    );
    package(&[
        ("mimetype", "application/vnd.oasis.opendocument.spreadsheet"),
        ("content.xml", &content),
        ("Basic/Standard/Module1.xml", "Sub Main"),
    ])
}

#[test]
fn ods_repeats_errors_names_and_hidden_sheets_are_read() {
    let content = r#"<table:table table:name="본문"><table:table-column table:number-columns-repeated="3"/>
        <table:table-row><table:table-cell office:value-type="currency" office:currency="KRW" office:value="5"/><table:table-cell office:value-type="currency" office:currency="USD" office:value="2"/><table:table-cell table:formula="of:=[.A1]+[.B1]" office:value-type="float" office:value="7"><office:annotation><text:p>note</text:p></office:annotation><text:p>7</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="3"><table:table-cell table:number-columns-repeated="2"/></table:table-row>
        <table:table-row><table:table-cell table:formula="of:=[.A5]" office:value-type="string" office:string-value="" calcext:value-type="error"><text:p>Err:522</text:p></table:table-cell><table:table-cell table:formula="of:=rate*[$Hidden.A1]" office:value-type="float" office:value="1"/><table:table-cell table:formula="of:=[$Gone.A1]" office:value-type="string"><text:p>#REF!</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>
        <table:table table:name="Hidden" table:style-name="off"><table:table-row><table:table-cell office:value-type="float" office:value="3"/></table:table-row></table:table>
        <table:named-expressions><table:named-range table:name="Rate" table:cell-range-address="$Hidden.$A$1"/></table:named-expressions>"#;
    let report = audit("표.ods", &ods(content));
    assert_eq!(
        kinds(&report),
        [
            "C1 unit_mismatch",
            "A5 circular_reference",
            "A5 error_value",
            "B5 hidden_input",
            "C5 broken_reference",
            "C5 error_value"
        ]
    );
    assert_eq!(report.macro_parts, ["Basic/Standard/Module1.xml"]);
    assert!(report.notes.is_empty(), "{:?}", report.notes);
}

#[test]
fn other_damaged_and_oversized_files_are_refused() {
    assert!(audit_spreadsheet("a.docx", b"x")
        .expect("skipped")
        .is_none());
    assert!(audit_spreadsheet("a.xlsx", b"x").is_err());
    let row = r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384" office:value-type="float" office:value="1"/></table:table-row>"#;
    let bomb = ods(&format!(
        r#"<table:table table:name="a">{row}</table:table>"#
    ));
    assert!(audit_spreadsheet("a.ods", &bomb).is_err());
}

#[test]
fn repository_workbooks_are_read() {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/native_parity/parse");
    for name in ["cells-50000.xlsx", "sparse.xlsx"] {
        let bytes = std::fs::read(folder.join(name)).expect("fixture");
        let report = audit(name, &bytes);
        assert!(report.cells > 0);
    }
}
