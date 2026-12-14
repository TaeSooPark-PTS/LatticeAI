use lattice_base::tokens::TokenPrefix;
use lattice_code_grammar::ast::{ast_segments, CodeLanguage};
use lattice_ingest_pipeline::parse::{native_parse_bytes, pdf, ParseError};
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document, Object, Stream};

fn pdf_fixture(page_count: usize, rows: &[&[&str]]) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let root = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let mut operations = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 10.into()]),
    ];
    for (row, cells) in rows.iter().enumerate() {
        for (column, text) in cells.iter().enumerate() {
            operations.push(Operation::new(
                "Tm",
                vec![
                    1.into(),
                    0.into(),
                    0.into(),
                    1.into(),
                    (50 + column as i32 * 150).into(),
                    (780 - row as i32 * 16).into(),
                ],
            ));
            operations.push(Operation::new("Tj", vec![Object::string_literal(*text)]));
        }
    }
    operations.push(Operation::new("ET", vec![]));
    let encoded = Content { operations }.encode().unwrap();
    let mut page_ids = Vec::new();
    for _ in 0..page_count {
        let content = doc.add_object(Stream::new(dictionary! {}, encoded.clone()));
        page_ids.push(Object::Reference(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => root, "Contents" => content,
        })));
    }
    doc.objects.insert(root, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Kids" => page_ids, "Count" => page_count as i32, "Resources" => resources,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    }));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    doc.compress();
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn native_pdf_exposes_page_boundaries_and_column_grids() {
    let bytes = pdf_fixture(
        2,
        &[&["Item", "Count"], &["Apples", "12"], &["Pears", "25"]],
    );
    let parsed = pdf::parse(&bytes).unwrap();
    assert_eq!(parsed.pages.len(), 2);
    assert_eq!(parsed.pages[1].page, 2);
    assert!(!parsed.needs_ocr_fallback);
    assert_eq!(parsed.tables[0].rows[1], ["Apples", "12"]);
    assert_eq!(parsed.tables[1].page, 2);
    assert_eq!(
        parsed.text,
        format!("{}\n\n{}", parsed.pages[0].text, parsed.pages[1].text)
    );
    let document = native_parse_bytes("upload.bin", &bytes).unwrap().unwrap();
    assert_eq!(document["pages"][0]["chars"], parsed.pages[0].chars);
    assert_eq!(document["tables"][0]["rows"][2][0], "Pears");
}

#[test]
fn blank_pages_signal_ocr_and_page_count_is_bounded() {
    let blank = pdf::parse(&pdf_fixture(1, &[])).unwrap();
    assert!(blank.needs_ocr_fallback);
    assert!(blank.text.is_empty());
    let broken = b"%PDF-1.4\n";
    assert!(matches!(pdf::parse(broken), Err(ParseError::Pdf(_))));
    let capture = native_parse_bytes("broken.pdf", broken).unwrap().unwrap();
    assert_eq!(capture["needs_ocr_fallback"], true);
    assert_eq!(capture["content"], "");
    assert!(matches!(
        pdf::parse(&pdf_fixture(pdf::MAX_PAGES + 1, &[])),
        Err(ParseError::Limit)
    ));
}

#[test]
fn go_java_cpp_and_json_produce_symbol_segments() {
    for (name, source, expected) in [
        ("model.go", "package p\nfunc read() {}\n", "function read"),
        (
            "Model.java",
            "class Model { int read() { return 1; } }",
            "class Model",
        ),
        ("model.cpp", "int read(int x) { return x; }", "def read"),
        (
            "model.json",
            r#"{"first":{"label":"한글"},"second":[1,2,3]}"#,
            r#"pair "second""#,
        ),
    ] {
        let language = CodeLanguage::from_filename(name).unwrap();
        let chars = source.chars().collect::<Vec<_>>();
        let prefix = TokenPrefix::new(&chars);
        let segments = ast_segments(&chars, &prefix, language, 100).unwrap();
        assert_eq!(segments.first().unwrap().start, 0);
        assert_eq!(segments.last().unwrap().end, chars.len());
        assert!(
            segments
                .iter()
                .any(|segment| segment.symbol_path.as_deref() == Some(expected)),
            "{name}: {segments:?}"
        );
    }
}

#[test]
#[ignore = "requires pdfplumber for the comparison"]
fn native_pdf_throughput_compared_to_pdfplumber() {
    let bytes = pdf_fixture(48, &[&["Item and amount", "Total quantity"][..]; 40]);
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("synthetic.pdf");
    std::fs::write(&fixture, &bytes).unwrap();
    assert_eq!(pdf::parse(&bytes).unwrap().pages.len(), 48);
    let mut native = [0.0; 3];
    for time in &mut native {
        let start = std::time::Instant::now();
        assert_eq!(pdf::parse(&bytes).unwrap().pages.len(), 48);
        *time = start.elapsed().as_secs_f64();
    }
    native.sort_by(f64::total_cmp);
    let output = std::process::Command::new(std::env::var("PYTHON").unwrap_or_else(|_| "python3".into()))
        .args(["-c", "import pdfplumber,sys,time,statistics\nr=[]\nfor _ in range(3):\n s=time.perf_counter()\n with pdfplumber.open(sys.argv[1]) as pdf:\n  assert len([p.extract_text() for p in pdf.pages])==48\n r.append(time.perf_counter()-s)\nprint(statistics.median(r))"])
        .arg(fixture)
        .output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let python: f64 = std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let speedup = python / native[1];
    println!(
        "Rust {:.3} s, pdfplumber {:.3} s, speedup {:.2}x",
        native[1], python, speedup
    );
    assert!(speedup >= 5.0);
}

fn form_fixture(with_image: bool, garbled: bool) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let root = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let cmap = doc.add_object(Stream::new(
        dictionary! {},
        b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n1 beginbfrange\n<01> <04> <E001>\nendbfrange\nendcmap\nend\nend\n".to_vec(),
    ));
    let legacy = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "LegacyErp", "ToUnicode" => cmap,
    });
    let form_ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 10.into()]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                50.into(),
                700.into(),
            ],
        ),
        Operation::new(
            "Tj",
            vec![Object::string_literal("Invoice total 1,200,000")],
        ),
        Operation::new("ET", vec![]),
    ];
    let inner = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
        Content {
            operations: form_ops,
        }
        .encode()
        .unwrap(),
    ));
    let outer = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Inner" => inner } },
        },
        Content {
            operations: vec![Operation::new("Do", vec!["Inner".into()])],
        }
        .encode()
        .unwrap(),
    ));
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
        },
        vec![0u8],
    ));
    let mut page_ops = vec![Operation::new("Do", vec!["Outer".into()])];
    if garbled {
        page_ops = vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F2".into(), 10.into()]),
            Operation::new(
                "Tj",
                vec![Object::String(
                    vec![1, 2, 3, 4],
                    lopdf::StringFormat::Hexadecimal,
                )],
            ),
            Operation::new("ET", vec![]),
        ];
    }
    if with_image {
        page_ops.push(Operation::new("Do", vec!["Img".into()]));
    }
    let content = doc.add_object(Stream::new(
        dictionary! {},
        Content {
            operations: page_ops,
        }
        .encode()
        .unwrap(),
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font, "F2" => legacy },
        "XObject" => dictionary! { "Outer" => outer, "Img" => image },
    });
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => root, "Contents" => content, "Resources" => resources,
    });
    doc.objects.insert(
        root,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn nested_form_xobjects_contribute_their_text() {
    let parsed = pdf::parse(&form_fixture(false, false)).unwrap();
    assert_eq!(parsed.pages[0].text, "Invoice total 1,200,000");
    assert_eq!(parsed.pages[0].forms, 2);
    assert_eq!(parsed.layer, pdf::PdfLayer::Text);
    assert!(!parsed.needs_ocr_fallback);
    let document = native_parse_bytes("forms.pdf", &form_fixture(false, false))
        .unwrap()
        .unwrap();
    assert_eq!(document["pdf_layer"], "text");
    assert_eq!(document["pages"][0]["layer"], "text");
}

#[test]
fn image_regions_and_garbled_glyphs_route_to_ocr_classes() {
    let mixed = pdf::parse(&form_fixture(true, false)).unwrap();
    assert_eq!(mixed.pages[0].images, 1);
    assert_eq!(mixed.layer, pdf::PdfLayer::Mixed);
    assert!(!mixed.needs_ocr_fallback);
    let garbled = pdf::parse(&form_fixture(true, true)).unwrap();
    assert!(garbled.pages[0].broken_glyph_ratio() > pdf::BROKEN_GLYPH_LIMIT);
    assert_eq!(garbled.layer, pdf::PdfLayer::Scanned);
    assert!(garbled.needs_ocr_fallback);
    assert_eq!(pdf::classify_page(100, 50, 0), pdf::PdfLayer::Scanned);
    assert_eq!(pdf::classify_page(100, 10, 0), pdf::PdfLayer::Text);
    assert_eq!(pdf::classify_page(0, 0, 0), pdf::PdfLayer::Empty);
    assert_eq!(pdf::classify_page(0, 0, 2), pdf::PdfLayer::Scanned);
    assert!(lattice_ingest_pipeline::parse::pdf_walk::is_broken_glyph(
        '\u{E001}'
    ));
    assert!(lattice_ingest_pipeline::parse::pdf_walk::is_broken_glyph(
        '\u{FFFD}'
    ));
    assert!(!lattice_ingest_pipeline::parse::pdf_walk::is_broken_glyph(
        '가'
    ));
}
