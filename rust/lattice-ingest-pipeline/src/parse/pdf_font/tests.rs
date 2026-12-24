use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

use super::super::{parse_document_bytes, ParsedDocument};
use crate::doc_ir::DocIR;

const CELL_MAP: &str = "1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
    5 beginbfchar\n<01> <0001>\n<0F> <002E>\n<44> <0063>\n<46> <0065>\n<4D> <006C>\nendbfchar\n\
    1 beginbfrange\n<11> <1A> <0030>\nendbfrange\n";
const KOREAN_MAP: &str = "1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
    2 beginbfchar\n<4B> <AC12>\n<C0> <D45C>\nendbfchar\n";

fn cmap(body: &str) -> Vec<u8> {
    format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n{body}endcmap\n\
         CMapName currentdict /CMap defineresource pop\nend\nend"
    )
    .into_bytes()
}

fn names(codes: &[(i64, &str)]) -> Dictionary {
    let differences = codes
        .iter()
        .flat_map(|(code, name)| {
            [
                Object::Integer(*code),
                Object::Name(name.as_bytes().to_vec()),
            ]
        })
        .collect::<Vec<_>>();
    dictionary! { "Type" => "Encoding", "Differences" => differences }
}

/// A Type 3 font as Chrome writes it: glyph names such as `g44`, with the text in `ToUnicode`.
fn chrome_font(doc: &mut Document, map: &str, width: i64) -> Dictionary {
    let map = doc.add_object(Stream::new(Dictionary::new(), cmap(map)));
    let mut widths = vec![Object::Integer(width); 256];
    widths[1] = 263.into();
    dictionary! {
        "Type" => "Font",
        "Subtype" => "Type3",
        "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), (-0.001).into(), 0.into(), 0.into()],
        "FirstChar" => 0,
        "LastChar" => 255,
        "Widths" => widths,
        "Encoding" => names(&[(0, "g0"), (0x44, "g44"), (0x46, "g46"), (0x4D, "g4D")]),
        "ToUnicode" => map,
    }
}

fn tj(bytes: &[u8]) -> Operation {
    Operation::new("Tj", vec![Object::string_literal(bytes)])
}

fn font(name: &str) -> Operation {
    Operation::new("Tf", vec![name.into(), 12.into()])
}

fn step(x: f32) -> Operation {
    Operation::new("Td", vec![x.into(), 0.into()])
}

fn start(x: i64, y: i64) -> Vec<Operation> {
    let matrix = [1, 0, 0, -1, x, y].map(Object::Integer).to_vec();
    vec![Operation::new("BT", vec![]), Operation::new("Tm", matrix)]
}

fn end() -> Operation {
    Operation::new("ET", vec![])
}

fn chrome_space(name: &str, x: f32) -> Vec<Operation> {
    let text = Object::string_literal(b"\xFE\xFF\x00 ".to_vec());
    vec![
        Operation::new(
            "BDC",
            vec!["Span".into(), dictionary! { "ActualText" => text }.into()],
        ),
        font(name),
        step(x),
        tj(&[0x01]),
        Operation::new("EMC", vec![]),
    ]
}

/// Draws `cell 2.0` in the pieces Chrome uses for it.
fn chrome_cell(x: i64, y: i64) -> Vec<Operation> {
    let mut operations = start(x, y);
    operations.insert(1, font("Latin"));
    operations.extend([
        tj(b"\x44"),
        step(6.0),
        tj(b"\x46\x4D"),
        step(12.0),
        tj(b"\x4D"),
    ]);
    operations.extend(chrome_space("Latin", 6.0));
    operations.extend([step(3.2), tj(b"\x13"), step(6.0), tj(b"\x0F")]);
    operations.extend([step(6.0), tj(b"\x11"), end()]);
    operations
}

fn read(mut doc: Document, fonts: Dictionary, operations: Vec<Operation>) -> ParsedDocument {
    let content = Content { operations }.encode().expect("content");
    let content = doc.add_object(Stream::new(Dictionary::new(), content));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages,
        "Contents" => content,
        "Resources" => dictionary! { "Font" => fonts },
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
    });
    let tree = dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 };
    doc.objects.insert(pages, tree.into());
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("save");
    parse_document_bytes("page.pdf", &bytes)
        .expect("parse")
        .expect("supported")
}

fn text(parsed: &ParsedDocument) -> &str {
    parsed.fields["content"].as_str().expect("content")
}

fn one_font(font: Dictionary, doc: Document, bytes: &[u8]) -> ParsedDocument {
    let mut operations = start(40, 700);
    operations.extend([self::font("F"), tj(bytes), end()]);
    read(doc, dictionary! { "F" => font }, operations)
}

#[test]
fn chrome_type3_text_reads_as_cell_and_not_as_its_glyph_codes() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! { "Latin" => chrome_font(&mut doc, CELL_MAP, 500) };
    let parsed = read(doc, fonts, chrome_cell(40, 700));
    assert_eq!(text(&parsed), "cell 2.0");
    assert_eq!(parsed.fields["pages"][0]["broken_glyphs"], 0);
}

#[test]
fn chrome_korean_text_joins_the_latin_font_that_draws_its_spaces() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! {
        "Latin" => chrome_font(&mut doc, CELL_MAP, 500),
        "Korean" => chrome_font(&mut doc, KOREAN_MAP, 1000),
    };
    let mut operations = start(40, 700);
    operations.extend([font("Korean"), tj(b"\xC0"), step(12.0), tj(b"\x4B")]);
    operations.extend(chrome_space("Latin", 12.0));
    operations.extend([step(3.2), tj(b"\x13"), end()]);
    assert_eq!(text(&read(doc, fonts, operations)), "표값 2");
}

#[test]
fn table_cells_keep_the_space_chrome_draws_on_its_own() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! { "Latin" => chrome_font(&mut doc, CELL_MAP, 500) };
    let mut operations = Vec::new();
    for x in [30, 130, 230] {
        operations.push(Operation::new("m", vec![x.into(), 660.into()]));
        operations.push(Operation::new("l", vec![x.into(), 720.into()]));
    }
    for y in [660, 690, 720] {
        operations.push(Operation::new("m", vec![30.into(), y.into()]));
        operations.push(Operation::new("l", vec![230.into(), y.into()]));
    }
    operations.push(Operation::new("S", vec![]));
    for (x, y) in [(40, 700), (140, 700), (40, 670), (140, 670)] {
        operations.extend(chrome_cell(x, y));
    }
    let parsed = read(doc, fonts, operations);
    let [DocIR::Table(table)] = parsed.blocks.as_slice() else {
        panic!("one table expected: {:?}", parsed.blocks);
    };
    let cells: Vec<_> = table
        .cells()
        .iter()
        .map(|cell| cell.text.as_str())
        .collect();
    assert_eq!(cells, ["cell 2.0"; 4]);
}

#[test]
fn codes_missing_from_the_map_use_known_glyph_names_or_count_as_broken() {
    let mut doc = Document::with_version("1.4");
    let mut font = chrome_font(&mut doc, CELL_MAP, 500);
    font.set(
        "Encoding",
        names(&[(0x44, "g44"), (0x61, "eacute"), (0x62, "g62")]),
    );
    let parsed = one_font(font, doc, b"\x44\x61\x62");
    assert_eq!(text(&parsed), "c\u{e9}\u{fffd}");
    assert_eq!(parsed.fields["pages"][0]["broken_glyphs"], 1);
}

#[test]
fn fonts_the_library_can_read_do_not_change() {
    let known = names(&[(0x44, "D"), (0x46, "F"), (0x4D, "M")]);
    for encoding in [Object::from("WinAnsiEncoding"), known.into()] {
        let mut doc = Document::with_version("1.4");
        let mut font = chrome_font(&mut doc, CELL_MAP, 500);
        font.set("Encoding", encoding);
        assert_eq!(text(&one_font(font, doc, b"DFMM")), "DFMM");
    }
}

#[test]
fn unusable_unicode_maps_keep_the_earlier_reading() {
    for map in [None, Some(""), Some("1 beginbfchar\n<01")] {
        let mut doc = Document::with_version("1.4");
        let mut font = chrome_font(&mut doc, map.unwrap_or_default(), 500);
        if map.is_none() {
            font.remove(b"ToUnicode");
        }
        assert_eq!(text(&one_font(font, doc, b"DFMM")), "DFMM");
    }
}

#[test]
fn named_encodings_the_library_lacks_are_read_through_the_unicode_map() {
    let mut doc = Document::with_version("1.4");
    let map = "1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        2 beginbfchar\n<B0AA> <AC12>\n<C7A5> <D45C>\nendbfchar\n";
    let mut font = chrome_font(&mut doc, map, 1000);
    font.set("Subtype", "Type0");
    font.set("Encoding", "KSCms-UHC-H");
    assert_eq!(text(&one_font(font, doc, b"\xC7\xA5\xB0\xAA")), "표값");
}

/// A font of two-byte glyph numbers without `ToUnicode`, as macOS writes its Korean system font.
fn collection_font(doc: &mut Document, ordering: &str, encoding: &str) -> Dictionary {
    let system = dictionary! {
        "Registry" => Object::string_literal("Adobe"),
        "Ordering" => Object::string_literal(ordering),
        "Supplement" => 0,
    };
    let descendant = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType0",
        "BaseFont" => "Gothic",
        "CIDSystemInfo" => system,
        "DW" => 1000,
        "W" => vec![1.into(), 95.into(), 500.into(), 1086.into(), vec![900.into(), 900.into()].into()],
    });
    dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "Gothic",
        "Encoding" => encoding,
        "DescendantFonts" => vec![descendant.into()],
    }
}

fn at(x: f32) -> Operation {
    let matrix = vec![1.into(), 0.into(), 0.into(), 1.into(), x.into(), 700.into()];
    Operation::new("Tm", matrix)
}

#[test]
fn korean_glyph_numbers_are_read_without_a_unicode_map() {
    let mut doc = Document::with_version("1.4");
    let font = collection_font(&mut doc, "Korea1", "Identity-H");
    let parsed = one_font(font, doc, b"\x07\x7A\x04\x3E\x00\x01\x00\x22\x24\x75");
    assert_eq!(text(&parsed), "명가 A갂");
    assert_eq!(parsed.fields["pages"][0]["broken_glyphs"], 0);
    for (encoding, bytes) in [
        ("KSCms-UHC-H", &b"\xC7\xA5\xB0\xAA A"[..]),
        ("UniKS-UCS2-H", b"\xD4\x5C\xAC\x12\x00 \x00A"),
    ] {
        let mut doc = Document::with_version("1.4");
        let font = collection_font(&mut doc, "Korea1", encoding);
        assert_eq!(text(&one_font(font, doc, bytes)), "표값 A", "{encoding}");
    }
}

#[test]
fn glyph_numbers_that_only_the_font_knows_ask_for_text_recognition() {
    let mut doc = Document::with_version("1.4");
    let font = collection_font(&mut doc, "Identity", "Identity-H");
    let parsed = one_font(font, doc, b"\x07\x7A\x04\x3E");
    assert_eq!(text(&parsed), "");
    assert_eq!(parsed.fields["pages"][0]["layer"], "scanned");
}

#[test]
fn font_widths_decide_between_letters_words_and_columns() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! { "K" => collection_font(&mut doc, "Korea1", "KSCms-UHC-H") };
    let mut operations = vec![Operation::new("BT", vec![]), font("K")];
    let mut x = 40.0;
    for (gap, syllable) in [
        (0.0, b"\xC7\xA5"),
        (0.5, b"\xC7\xA5"),
        (4.0, b"\xC7\xA5"),
        (40.0, b"\xC7\xA5"),
    ] {
        x += gap;
        operations.extend([at(x), tj(syllable)]);
        x += 12.0;
    }
    operations.push(end());
    assert_eq!(text(&read(doc, fonts, operations)), "표표 표  표");
}

#[test]
fn letter_spacing_is_not_taken_for_spaces() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! { "K" => collection_font(&mut doc, "Korea1", "KSCms-UHC-H") };
    let mut operations = vec![Operation::new("BT", vec![]), font("K")];
    operations.push(Operation::new("Tc", vec![6.into()]));
    operations.extend([at(40.0), tj(b"\xC7\xA5"), at(58.0), tj(b"\xC7\xA5"), end()]);
    assert_eq!(text(&read(doc, fonts, operations)), "표표");
}

#[test]
fn a_guessed_space_gives_way_to_a_drawn_one() {
    let mut doc = Document::with_version("1.4");
    let fonts = dictionary! { "K" => collection_font(&mut doc, "Korea1", "KSCms-UHC-H") };
    let pieces = vec![
        Object::string_literal(&b"\xC7\xA5"[..]),
        (-300).into(),
        Object::string_literal(&b" "[..]),
        (-300).into(),
        Object::string_literal(&b"\xC7\xA5"[..]),
        (-300).into(),
        Object::string_literal(&b"\xC7\xA5"[..]),
    ];
    let mut operations = start(40, 700);
    operations.extend([font("K"), Operation::new("TJ", vec![pieces.into()]), end()]);
    assert_eq!(text(&read(doc, fonts, operations)), "표 표 표");
}
