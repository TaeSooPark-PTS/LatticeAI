use super::*;

const TEXT: &str = "보고서 제목: 옛 한글 파일입니다. ㄱㅏ ※ 金額 100원\r\n둘째 줄, 뷁·똠방각하";
const JOHAB: &[u8] = &[
    0xA5, 0xA1, 0x89, 0xA1, 0xAC, 0xE1, 0x20, 0xB9, 0x41, 0xA1, 0xA2, 0x3A, 0x20, 0xB5, 0x95, 0x20,
    0xD0, 0x65, 0x8B, 0x69, 0x20, 0xCC, 0x61, 0xB7, 0xA9, 0xB7, 0xB3, 0x93, 0xA1, 0x94, 0x61, 0x2E,
    0x20, 0x88, 0x41, 0x84, 0x61, 0x20, 0xD9, 0x68, 0x20, 0xE3, 0xD1, 0xED, 0xA0, 0x20, 0x31, 0x30,
    0x30, 0xB6, 0xA5, 0x0D, 0x0A, 0x96, 0x89, 0xBC, 0x81, 0x20, 0xBA, 0x89, 0x2C, 0x20, 0xA6, 0xCA,
    0xD9, 0x34, 0x99, 0xB1, 0xA4, 0x77, 0x88, 0x62, 0xD0, 0x61,
];
const CP949: &[u8] = &[
    0xBA, 0xB8, 0xB0, 0xED, 0xBC, 0xAD, 0x20, 0xC1, 0xA6, 0xB8, 0xF1, 0x3A, 0x20, 0xBF, 0xBE, 0x20,
    0xC7, 0xD1, 0xB1, 0xDB, 0x20, 0xC6, 0xC4, 0xC0, 0xCF, 0xC0, 0xD4, 0xB4, 0xCF, 0xB4, 0xD9, 0x2E,
    0x20, 0xA4, 0xA1, 0xA4, 0xBF, 0x20, 0xA1, 0xD8, 0x20, 0xD1, 0xD1, 0xE4, 0xFE, 0x20, 0x31, 0x30,
    0x30, 0xBF, 0xF8, 0x0D, 0x0A, 0xB5, 0xD1, 0xC2, 0xB0, 0x20, 0xC1, 0xD9, 0x2C, 0x20, 0x94, 0xEE,
    0xA1, 0xA4, 0x8C, 0x63, 0xB9, 0xE6, 0xB0, 0xA2, 0xC7, 0xCF,
];

fn read(bytes: &[u8]) -> (String, TextEncoding) {
    let decoded = decode_text(bytes);
    (decoded.text.into_owned(), decoded.encoding)
}

#[test]
fn the_old_korean_encodings_are_told_apart() {
    assert_eq!(read(CP949), (TEXT.to_string(), TextEncoding::Cp949));
    assert_eq!(read(JOHAB), (TEXT.to_string(), TextEncoding::Johab));
}

#[test]
fn every_syllable_of_the_combining_code_is_read() {
    let mut codes = Vec::new();
    for lead in LEADS {
        for vowel in VOWELS {
            for tail in TAILS {
                let code = 0x8000 | u16::from(lead) << 10 | u16::from(vowel) << 5 | u16::from(tail);
                codes.extend(code.to_be_bytes());
            }
        }
    }
    let expected: String = ('가'..='힣').collect();
    assert_eq!(johab(&codes).as_deref(), Some(expected.as_str()));
}

#[test]
fn unicode_files_keep_their_encoding() {
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend("가나".bytes());
    assert_eq!(read(&marked), ("가나".to_string(), TextEncoding::Utf8));
    let little: Vec<u8> = "\u{FEFF}가 A"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let big: Vec<u8> = "\u{FEFF}가 A"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(read(&little), ("가 A".to_string(), TextEncoding::Utf16));
    assert_eq!(read(&big), ("가 A".to_string(), TextEncoding::Utf16));
    let cut = &"안녕하세요".as_bytes()[..13];
    assert_eq!(
        read(cut),
        ("안녕하세\u{FFFD}".to_string(), TextEncoding::Utf8)
    );
}

#[test]
fn a_file_cut_inside_a_character_is_still_read() {
    let whole = CP949.iter().position(|byte| *byte == 0x20).unwrap();
    assert_eq!(
        read(&CP949[..whole - 1]),
        ("보고".to_string(), TextEncoding::Cp949)
    );
}

#[test]
fn other_bytes_are_not_taken_for_korean() {
    for bytes in [
        &b"caf\xe9 au lait \xe0 Paris"[..],
        b"\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x83\x65\x83\x4c\x83\x58\x83\x67",
        b"\xd6\xd0\xce\xc4\xce\xc4\xb1\xbe\xb2\xe2\xca\xd4\xb9\xfa\xbc\xca",
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\xff\xd8",
    ] {
        assert_eq!(
            decode_text(bytes).encoding,
            TextEncoding::Unknown,
            "{bytes:?}"
        );
        assert_eq!(readable_text(bytes), None);
    }
}

#[test]
fn a_lenient_reading_leaves_out_what_it_cannot_read() {
    assert_eq!(lenient_text(b"a\xffb"), "ab");
    assert_eq!(lenient_text(&"회의".as_bytes()[..5]), "회");
    assert_eq!(lenient_text(CP949), TEXT);
}

#[test]
fn places_in_the_standard_go_both_ways() {
    assert_eq!(ks_x_1001(16, 1), Some('가'));
    assert_eq!(ks_x_1001(42, 1), Some('伽'));
    assert_eq!(ks_x_1001(95, 1), None);
    assert_eq!(ks_x_1001_place('힝'), Some((40, 94)));
    assert_eq!(ks_x_1001_place('뷁'), None);
}
