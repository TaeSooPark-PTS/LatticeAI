mod editing;
mod reading;

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

use super::*;

const HEADER: &str = r#"<hh:head><hh:refList><hh:trackChanges itemCnt="2"><hh:trackChange type="Insert" date="2026-12-01T09:00:00Z" authorID="1" hide="0" id="7"/><hh:trackChange type="Delete" date="2026-12-02T09:00:00Z" authorID="1" hide="0" id="8"/></hh:trackChanges><hh:trackChangeAuthors itemCnt="1"><hh:trackChangeAuthor name="검토자" mark="1" id="1"/></hh:trackChangeAuthors></hh:refList></hh:head>"#;

const LINES: &str =
    r#"<hp:linesegarray><hp:lineseg textpos="0" vertpos="0" flags="393216"/></hp:linesegarray>"#;

fn p(inside: &str) -> String {
    format!(
        r#"<hp:p id="31" paraPrIDRef="3" styleIDRef="0" pageBreak="1" columnBreak="0" merged="0">{inside}{LINES}</hp:p>"#
    )
}

fn run(inside: &str) -> String {
    format!(r#"<hp:run charPrIDRef="5">{inside}</hp:run>"#)
}

fn t(text: &str) -> String {
    format!("<hp:t>{text}</hp:t>")
}

fn cell(address: (u32, u32), span: (u32, u32), inside: &str) -> String {
    format!(
        r#"<hp:tc name="" header="0"><hp:subList id="" textDirection="HORIZONTAL">{inside}</hp:subList><hp:cellAddr colAddr="{}" rowAddr="{}"/><hp:cellSpan colSpan="{}" rowSpan="{}"/><hp:cellSz width="1" height="1"/></hp:tc>"#,
        address.1, address.0, span.1, span.0
    )
}

fn section(inside: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hs:sec xmlns:hp="p" xmlns:hs="s">{inside}</hs:sec>"#
    )
}

fn package(sections: &[String], extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer.start_file("mimetype", stored).expect("entry");
    writer.write_all(b"application/hwp+zip").expect("body");
    let deflated = SimpleFileOptions::default();
    for (index, xml) in sections.iter().enumerate() {
        writer
            .start_file(format!("Contents/section{index}.xml"), deflated)
            .expect("entry");
        writer.write_all(xml.as_bytes()).expect("body");
    }
    for (name, body) in extra {
        writer.start_file(*name, deflated).expect("entry");
        writer.write_all(body).expect("body");
    }
    writer.finish().expect("package").into_inner()
}

fn entry(bytes: &[u8], name: &str) -> Vec<u8> {
    Archive::open(bytes)
        .expect("package")
        .part(name)
        .expect("entry")
}

/// A report with everything that has to survive: a section setup, a header, notes, a merged and
/// a nested table, a text box, an equation, a bookmark and tracked changes.
fn report() -> Vec<u8> {
    let nested = format!(
        "<hp:tbl><hp:tr>{}</hp:tr></hp:tbl>",
        cell((0, 0), (1, 1), &p(&run(&t("안쪽"))))
    );
    let table = format!(
        "<hp:tbl rowCnt=\"3\" colCnt=\"2\"><hp:caption><hp:subList>{}</hp:subList></hp:caption><hp:tr>{}{}</hp:tr><hp:tr>{}</hp:tr><hp:tr>{}</hp:tr></hp:tbl>",
        p(&run(&t("표 1"))),
        cell((0, 0), (2, 1), &(p(&run(&t("구분"))) + &p(&run(&t("(단위: 원)"))))),
        cell((0, 1), (1, 1), &p(&run(&t("금액")))),
        cell((1, 1), (1, 1), &p(&run("<hp:t/>"))),
        cell((2, 0), (1, 2), &(p(&run(&nested)) + &p(r#"<hp:run charPrIDRef="9"/>"#))),
    );
    let note = |name: &str, text: &str| {
        format!(
            "<hp:ctrl><hp:{name} number=\"1\"><hp:subList>{}</hp:subList></hp:{name}></hp:ctrl>",
            p(
                &(run("<hp:ctrl><hp:autoNum num=\"1\" numType=\"FOOTNOTE\"/></hp:ctrl>")
                    + &run(&t(text)))
            )
        )
    };
    let first = p(&(run(&format!(
        "<hp:secPr id=\"\"/><hp:ctrl><hp:colPr/></hp:ctrl><hp:ctrl><hp:header id=\"1\" applyPageType=\"BOTH\"><hp:subList>{}</hp:subList></hp:header></hp:ctrl>",
        p(&run(&t("머리말")))
    )) + &run(&t("보고서 &amp; 요약"))));
    let body = p(
        &(run(&(t("매출은 100억 원") + &note("footNote", "잠정치") + &t("이다.")))
            + r#"<hp:run charPrIDRef="6"><hp:t>굵은<hp:lineBreak/>글자</hp:t></hp:run>"#),
    );
    let tracked = p(&run(&t(
        "가격<hp:insertBegin Id=\"1\" TcId=\"7\"/>을 올려<hp:insertEnd Id=\"1\" TcId=\"7\" paraend=\"0\"/> 정함<hp:deleteBegin Id=\"2\" TcId=\"8\"/> 삭제",
    ))) + &p(&run(&t("이어짐<hp:deleteEnd Id=\"2\" TcId=\"8\" paraend=\"0\"/> 끝")));
    let objects = p(
        &(run("<hp:equation><hp:script>a over b</hp:script></hp:equation><hp:t/>")
            + &run(&format!(
                "<hp:rect><hp:drawText><hp:subList>{}</hp:subList></hp:drawText></hp:rect>",
                p(&run(&t("글상자")))
            ))
            + &run("<hp:ctrl><hp:bookmark name=\"b\"/></hp:ctrl><hp:t>책갈피</hp:t>")),
    );
    let sections = [
        section(&(first + &body + &p(&run(&(table + "<hp:t/>"))) + &tracked + &objects)),
        section(&p(&run(&t("둘째 구역")))),
    ];
    let master = "<hm:masterPage><hp:subList><hp:p><hp:run><hp:t>바탕쪽</hp:t></hp:run></hp:p></hp:subList></hm:masterPage>";
    let history = r#"<ha:history version="1"><ha:historyEntry revisionNumber="1" revisionDate="2026-11-30" revisionAuthor="작성자" revisionDesc="초안"/></ha:history>"#;
    package(
        &sections,
        &[
            ("Contents/header.xml", HEADER.as_bytes()),
            ("Contents/masterpage0.xml", master.as_bytes()),
            ("DocHistory/historylastdoc.xml", history.as_bytes()),
            ("Preview/PrvText.txt", "보고서".as_bytes()),
            ("BinData/image1.png", &[0, 159, 146, 150]),
        ],
    )
}
