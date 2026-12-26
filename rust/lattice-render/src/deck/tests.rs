use std::io::{Cursor, Read};

use super::*;

fn point(text: &str) -> Point {
    Point {
        text: text.into(),
        ..Point::default()
    }
}

fn slide(title: &str, points: Vec<Point>) -> DeckSlide {
    DeckSlide {
        title: title.into(),
        points,
        ..DeckSlide::default()
    }
}

fn part(deck: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(deck)).unwrap();
    let mut text = String::new();
    let mut part = archive.by_name(name).unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

fn slide_text(deck: &RenderedDeck) -> String {
    let mut text = String::new();
    for number in 1..=deck.slides {
        let xml = part(&deck.bytes, &format!("ppt/slides/slide{number}.xml"));
        for piece in xml.split("<a:t>").skip(1) {
            text.push_str(piece.split("</a:t>").next().unwrap());
            text.push(' ');
        }
    }
    text
}

/// Letters without spaces, because a line break may take the place of one.
fn letters(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A repeatable source of odd numbers for tests.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn text(&mut self, words: u64) -> String {
        const WORDS: [&str; 12] = [
            "매출",
            "분기별",
            "성장률이",
            "Architecture",
            "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
            "a",
            "2026",
            "12.5%",
            "データセンター構築計画",
            "https://example.com/a/very/long/address/without/any/space/that/has/to/be/cut/somewhere",
            "증가했습니다",
            "\u{1f680}",
        ];
        let text: Vec<&str> = (0..words)
            .map(|_| WORDS[usize::try_from(self.roll(12)).unwrap()])
            .collect();
        text.join(" ")
    }
}

#[test]
fn no_text_leaves_its_place_and_none_is_lost() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for _ in 0..150 {
        let count = dice.roll(20);
        let points: Vec<Point> = (0..count)
            .map(|_| {
                let words = 1 + dice.roll(80);
                point(&dice.text(words))
            })
            .collect();
        let words = 1 + dice.roll(30);
        let made = slide(&dice.text(words), points.clone());
        let deck = render_deck("표지", &[], &[made]).unwrap();
        assert_eq!(overflowing_text(&deck.bytes).unwrap(), Vec::new());
        assert_eq!(deck.slides, 2 + deck.continued);
        let shown = letters(&slide_text(&deck));
        for point in &points {
            for piece in point.text.split(' ') {
                assert!(shown.contains(piece) || deck.continued > 0, "{piece}");
            }
        }
        let wanted: usize = points.iter().map(|point| letters(&point.text).len()).sum();
        assert!(shown.len() >= wanted);
    }
}

#[test]
fn a_long_paragraph_goes_on_and_every_word_is_there_in_order() {
    let words: Vec<String> = (0..900).map(|number| format!("낱말{number}")).collect();
    let deck = render_deck(
        "긴 글",
        &[],
        &[slide("본문", vec![point(&words.join(" "))])],
    )
    .unwrap();
    assert!(deck.continued > 0);
    let shown = letters(&slide_text(&deck).replace("본문", ""));
    let mut at = 0;
    for word in &words {
        at += shown[at..].find(word.as_str()).unwrap() + word.len();
    }
    let second = part(&deck.bytes, "ppt/slides/slide3.xml");
    assert!(second.contains(&format!("본문 (2/{})", deck.continued + 1)));
}

#[test]
fn the_check_finds_text_that_does_not_fit() {
    let deck = render_deck("Deck", &[], &[slide("One", vec![point("short")])]).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(&deck.bytes)).unwrap();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let (name, mut bytes) = (part.name().unwrap().to_string(), Vec::new());
        part.read_to_end(&mut bytes).unwrap();
        if name == "ppt/slides/slide2.xml" {
            let text = String::from_utf8(bytes).unwrap();
            bytes = text.replace("short", &"too long ".repeat(400)).into_bytes();
        }
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, &bytes).unwrap();
    }
    let changed = writer.finish().unwrap().into_inner();
    assert_eq!(
        overflowing_text(&changed).unwrap(),
        [Overflow {
            slide: 2,
            place: "1".into()
        }]
    );
}

#[test]
fn every_claim_names_its_source_in_the_notes_and_open_numbers_are_marked() {
    let source = DeckSource {
        id: "doc:42".into(),
        revision: "ab12".into(),
        title: "3분기 보고서".into(),
        quote: "매출 120억원".into(),
    };
    let points = vec![
        Point {
            text: "매출은 120억원".into(),
            sources: vec![source],
            undecided: Vec::new(),
        },
        Point {
            text: "내년에는 200억원".into(),
            sources: Vec::new(),
            undecided: vec!["200억".into()],
        },
        point("끝"),
    ];
    let deck = render_deck("보고", &[], &[slide("실적", points)]).unwrap();
    let shown = part(&deck.bytes, "ppt/slides/slide2.xml");
    assert!(shown.contains(" [확인 필요: 200억]"));
    assert!(!shown.contains("doc:42"));
    let notes = part(&deck.bytes, "ppt/notesSlides/notesSlide2.xml");
    for expected in [
        "1. 매출은 120억원",
        "3분기 보고서 (doc:42) @ab12 “매출 120억원”",
        "2. 내년에는 200억원",
        "출처 없음",
        "확인 필요: 200억",
    ] {
        assert!(notes.contains(expected), "{expected}");
    }
    assert!(!notes.contains("끝"));
    assert!(part(&deck.bytes, "ppt/_rels/presentation.xml.rels").contains("notesMaster1.xml"));
}

#[test]
fn a_chart_keeps_its_numbers_and_leaves_open_ones_out() {
    let chart = Chart {
        title: "Revenue".into(),
        categories: vec!["Q1".into(), "Q2".into()],
        series: vec![Series {
            name: "2026".into(),
            values: vec![Some(12.5), None],
        }],
        undecided: vec!["Q2 99".into()],
        ..Chart::default()
    };
    let made = DeckSlide {
        title: "Results".into(),
        points: vec![point("Up")],
        chart: Some(chart),
        ..DeckSlide::default()
    };
    let deck = render_deck("Report", &[], &[made]).unwrap();
    let xml = part(&deck.bytes, "ppt/charts/chart1.xml");
    assert!(xml.contains(r#"<c:pt idx="0"><c:v>12.5</c:v></c:pt>"#));
    assert!(!xml.contains(">99<"));
    let shown = part(&deck.bytes, "ppt/slides/slide2.xml");
    assert!(shown.contains("[unverified: Q2 99]"));
    let mut archive = zip::ZipArchive::new(Cursor::new(&deck.bytes)).unwrap();
    let mut book = Vec::new();
    let mut held = archive.by_name("ppt/embeddings/chart1.xlsx").unwrap();
    held.read_to_end(&mut book).unwrap();
    assert!(book.starts_with(b"PK"));
}

#[test]
fn charts_that_cannot_be_read_are_refused() {
    let good = Chart {
        categories: vec!["a".into()],
        series: vec![Series {
            name: "s".into(),
            values: vec![Some(1.0)],
        }],
        ..Chart::default()
    };
    let refused = |change: &dyn Fn(&mut Chart)| {
        let mut chart = good.clone();
        change(&mut chart);
        let made = DeckSlide {
            chart: Some(chart),
            ..DeckSlide::default()
        };
        matches!(
            render_deck("d", &[], &[made]),
            Err(RenderError::InvalidInput(_))
        )
    };
    assert!(!refused(&|_| {}));
    assert!(refused(&|chart| chart.categories.clear()));
    assert!(refused(&|chart| chart.series.clear()));
    assert!(refused(&|chart| chart.series[0].values.push(Some(2.0))));
    assert!(refused(
        &|chart| chart.series[0].values = vec![Some(f64::NAN)]
    ));
    assert!(refused(&|chart| chart.categories = vec!["x".repeat(25)]));
}

#[test]
fn titles_name_numbers_that_no_source_confirms() {
    let open = |number: &str| vec![number.to_string()];
    let made = DeckSlide {
        title_undecided: open("40"),
        ..slide("Up by 40", vec![point("Fine")])
    };
    let deck = render_deck("Report 2031", &open("2031"), &[made]).unwrap();
    assert!(slide_text(&deck).contains("Report 2031 [unverified]"));
    assert!(slide_text(&deck).contains("Up by 40 [unverified]"));
    assert!(part(&deck.bytes, "ppt/notesSlides/notesSlide1.xml").contains("2031"));
    assert!(part(&deck.bytes, "ppt/notesSlides/notesSlide2.xml").contains("40"));
}

#[test]
fn a_slide_is_found_where_it_came_to_stand() {
    let long: Vec<Point> = (0..60)
        .map(|n| point(&format!("Point {n} says a little more than one word")))
        .collect();
    let deck = render_deck("T", &[], &[slide("A", long), slide("B", vec![point("x")])]).unwrap();
    assert_eq!(deck.starts[0], 2);
    assert!(deck.starts[1] > 3);
    let last = part(
        &deck.bytes,
        &format!("ppt/slides/slide{}.xml", deck.starts[1]),
    );
    assert!(last.contains(">B<"));
}
