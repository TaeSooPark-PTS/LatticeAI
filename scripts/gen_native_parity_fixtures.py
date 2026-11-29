from __future__ import annotations

import json
import os
import re
from datetime import datetime
from pathlib import Path
from zipfile import ZipFile

from docx import Document
from openpyxl import Workbook
from pptx import Presentation

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/fixtures/native_parity"


def write_json(path: Path, value: object) -> None:
    if isinstance(value, list):
        rows = ",\n".join(f"  {json.dumps(row, ensure_ascii=False)}" for row in value)
        path.write_text(f"[\n{rows}\n]\n", "utf-8")
    else:
        path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", "utf-8")


def extraction_cases() -> list[dict[str, object]]:
    os.environ["LATTICEAI_LLM_EXTRACTION"] = "false"
    from lattice_brain.graph._kg_common.extraction import _extract_concepts_rules
    from lattice_brain.graph._kg_common.extraction_triples import _extract_triples_rules
    from latticeai.api.worker_compute import EXTRACT_LIMITS, format_extract_reply

    def rules_reply(text: str, kind: str) -> dict:
        concepts = _extract_concepts_rules(text, EXTRACT_LIMITS[kind])
        return format_extract_reply(
            text, concepts, _extract_triples_rules(text, concepts)
        )

    dataset = json.loads((ROOT / "datasets/rag_eval_v1.json").read_text("utf-8"))
    templates = {
        "en": (
            "{topic} depends on {peer} for deployment.",
            "{topic} was replaced by {peer}. Decision: retain the audit history.",
            "{topic} contains {peer}. TODO: verify the dependency.",
            "The {topic} protocol is used by the {peer} service.",
        ),
        "ko": (
            "{ko_topic}은 {ko_peer}에 의존한다.",
            "{ko_topic}이 {ko_peer}로 대체되었다. 결정: 이력을 보존한다.",
            "{ko_topic}에는 {ko_peer}가 포함된다. 할 일: 결과를 확인한다.",
            "{ko_topic}과 {ko_peer}의 관계를 검증한다.",
        ),
        "mixed": (
            "{topic} 서비스는 {ko_peer}를 사용한다. {peer} owns the API.",
            "{ko_topic}은 {peer}에 의존한다. Decision: retain {topic}.",
            "{topic}과 {ko_topic} — Café, naïve, Straße, 🧠.",
            "프로젝트 {topic}: {peer} replaced {ko_peer}. TODO: 검사.",
        ),
        "code": (
            "from {peer} import {topic}\nclass {topic}Client: pass",
            "const {topic} = await {peer}.open();\n// TODO: handle timeout",
            "fn {topic}() -> {peer} {{ {peer}::new() }}",
            "```sql\nSELECT {topic}.id FROM {peer} JOIN {topic};\n```",
        ),
    }
    domains = (
        ("Atlas", "SQLite", "아틀라스", "데이터베이스"),
        ("Orion", "FastAPI", "오리온", "서버"),
        ("Lattice", "GraphWriter", "격자", "그래프"),
        ("Search", "VectorStore", "검색", "벡터저장소"),
        ("Worker", "Runtime", "작업자", "실행환경"),
        ("Relay", "WebSocket", "중계기", "연결"),
        ("Archive", "BlobStore", "아카이브", "첨부파일"),
        ("Notebook", "Markdown", "노트북", "마크다운"),
    )
    cases = [("rag", document["text"]) for document in dataset["documents"]]
    cases.extend(("rag", query["query"]) for query in dataset["queries"][:132])
    for category, patterns in templates.items():
        for topic, peer, ko_topic, ko_peer in domains:
            cases.extend(
                (
                    category,
                    pattern.format(
                        topic=topic, peer=peer, ko_topic=ko_topic, ko_peer=ko_peer
                    ),
                )
                for pattern in patterns
            )
    return [
        {
            "id": f"{category}-{index:03}",
            "kind": kind,
            "text": text,
            "expected": rules_reply(text, kind),
        }
        for index, (category, text) in enumerate(cases)
        for kind in ["document" if index % 2 else "message"]
    ]


def canonicalize_office(path: Path) -> None:
    from zipfile import ZIP_DEFLATED, ZipInfo

    with ZipFile(path) as archive:
        members = [(name, archive.read(name)) for name in archive.namelist()]
    with ZipFile(path, "w") as archive:
        for name, content in members:
            if name == "docProps/core.xml":
                content = re.sub(
                    rb"(<dcterms:(?:created|modified)\b[^>]*>)[^<]+",
                    rb"\g<1>2026-01-15T00:00:00Z",
                    content,
                )
            archive.writestr(ZipInfo(name), content, compress_type=ZIP_DEFLATED)


def parse_cases(directory: Path) -> None:
    from latticeai.tools.documents import read_document

    directory.mkdir(parents=True, exist_ok=True)
    html = directory / "article.html"
    html.write_text(
        "<!doctype html><html><head><title>Atlas &amp; 오리온</title>"
        "<style>body{color:red}</style></head><body><h1>Résumé 🧠</h1>"
        "<p>첫 문장 &amp; <b>second</b><br>third&nbsp;line</p>"
        "<script>hidden()</script><ul><li>한글</li><li>日本語</li></ul>"
        '<a href="https://example.com">link</a></body></html>',
        "utf-8",
    )
    docx = directory / "paragraphs.docx"
    doc = Document()
    doc.add_heading("Résumé 🧠", 0)
    doc.add_paragraph("첫 문장\nNext line\t日本語")
    doc.add_paragraph("")
    doc.add_table(1, 1).cell(0, 0).text = "Table text"
    doc.add_paragraph("é가🧠" * 17_000)
    doc.save(str(docx))
    xlsx = directory / "sparse.xlsx"
    book = Workbook()
    book.active.title = "기록"
    book.active.append(["Label", "Date", "Count", "Flag"])
    book.active.append(["한글 🧠", datetime(2026, 1, 15, 9, 30), 42, True])
    book.active["D8"] = "=SUM(C2:C7)"
    book.create_sheet("Sparse")["G9"] = "最後"
    book.create_sheet("Empty")
    book.save(xlsx)
    with ZipFile(xlsx) as archive:
        members = {name: archive.read(name) for name in archive.namelist()}
    sheet = "xl/worksheets/sheet1.xml"
    members[sheet] = members[sheet].replace(
        b"<f>SUM(C2:C7)</f><v></v>", b"<f>SUM(C2:C7)</f><v>42</v>"
    )
    with ZipFile(xlsx, "w") as archive:
        for name, content in members.items():
            archive.writestr(name, content)
    tall = directory / "cells-50000.xlsx"
    large = Workbook(write_only=True)
    large_sheet = large.create_sheet("50k Cells")
    for row in range(1000):
        large_sheet.append([row * 50 + col for col in range(50)])
    large.save(tall)
    pptx = directory / "slides.pptx"
    deck = Presentation()
    first = deck.slides.add_slide(deck.slide_layouts[1])
    first.shapes.title.text = "Atlas 아틀라스"
    first.placeholders[1].text = "First 🧠\nDeuxième"
    deck.slides.add_slide(deck.slide_layouts[6])
    third = deck.slides.add_slide(deck.slide_layouts[5])
    third.shapes.title.text = "마지막"
    deck.save(str(pptx))
    for file in (html, docx, xlsx, tall, pptx):
        if file != html:
            canonicalize_office(file)
        reply = read_document(str(file))
        del reply["path"]
        reply["filename"] = file.name
        write_json(directory / f"{file.name}.json", reply)


def main() -> None:
    FIXTURES.mkdir(parents=True, exist_ok=True)
    write_json(FIXTURES / "extract.json", extraction_cases())
    parse_cases(FIXTURES / "parse")


if __name__ == "__main__":
    main()
