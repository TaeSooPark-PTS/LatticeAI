use crate::events::{Clef, Holding, Length, Meter, Stem, QUARTER};
use crate::net::Net;
use crate::page::Picture;
use crate::paper::Paper;
use crate::piece::{self, Carry, Line};
use crate::score::{Doubt, Item, Measure, Score, Tone};
use crate::signs::Kind;
use crate::{staves, xml, Problem};

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIRST: &[u8] = include_bytes!("../pack/cases/minuet-1.png");
const SECOND: &[u8] = include_bytes!("../pack/cases/minuet-2.png");

fn page(bytes: &[u8], carry: Carry) -> Fallible<Score> {
    let mut carry = carry;
    let sheet = piece::read(&Net::trained()?, &Picture::open(bytes)?, &mut carry)?;
    Ok(Score::page(&sheet, carry))
}

#[test]
fn a_pdf_is_drawn_like_its_picture() -> Fallible {
    let bytes = include_bytes!("../pack/cases/minuets.pdf");
    assert!(Paper::is(bytes) && !Paper::is(FIRST));
    let paper = Paper::open(bytes.to_vec())?;
    assert_eq!(paper.pages(), 3);
    let (drawn, picture) = (paper.draw(1)?, Picture::open(FIRST)?);
    assert_eq!((drawn.wide, drawn.high), (1_291, 344));
    let dark = |own: &Picture| {
        own.grey.iter().filter(|shade| **shade < 128).count() as f64 / own.grey.len() as f64
    };
    assert!((dark(&drawn) - dark(&picture)).abs() < 0.02);
    assert!(paper.draw(3).is_err());
    assert!(Paper::open(b"%PDF-1.7 and nothing else".to_vec()).is_err());
    Ok(())
}

/// The notes of a staff, bar by bar: key of the piano and quarters.
fn staff(score: &Score, staff: usize) -> Vec<Vec<(i32, f64)>> {
    let bars = score.measures.iter().map(|bar| {
        let mut items: Vec<&Item> = bar.staves[staff].iter().flatten().collect();
        items.sort_by_key(|item| item.start);
        let notes = items.iter().flat_map(|item| {
            let quarters = (item.length.ticks() as f64 / QUARTER as f64 * 100.0).round() / 100.0;
            let own: Vec<_> = item
                .notes
                .iter()
                .map(|tone| (tone.midi(), quarters))
                .collect();
            if own.is_empty() {
                vec![(0, quarters)]
            } else {
                own
            }
        });
        notes.collect()
    });
    bars.collect()
}

#[test]
fn a_printed_page_is_read_note_by_note() -> Fallible {
    let score = page(FIRST, Carry::default())?;
    assert_eq!((score.staves, score.joined.clone()), (2, vec![true]));
    let high = vec![
        vec![(69, 1.0)],
        vec![(66, 1.0), (69, 1.0), (74, 1.0)],
        vec![(73, 0.5), (71, 0.5), (69, 2.0)],
        vec![(74, 0.33), (76, 0.33), (78, 0.33), (80, 1.0), (81, 1.0)],
        vec![(81, 3.0)],
        vec![(81, 1.0), (78, 0.5), (74, 0.5), (71, 1.0)],
        vec![(66, 2.0), (74, 2.0)],
    ];
    assert_eq!(staff(&score, 0), high);
    let low = vec![
        vec![(0, 1.0)],
        vec![(50, 3.0), (57, 3.0)],
        vec![(52, 1.0), (55, 1.0), (57, 1.0)],
        vec![(47, 2.0), (49, 1.0)],
        vec![(50, 1.0), (54, 1.0), (58, 1.0)],
        vec![(43, 1.0), (0, 1.0), (45, 1.0)],
        vec![(38, 2.0)],
    ];
    assert_eq!(staff(&score, 1), low);
    let verdicts = score.verdicts();
    let numbers: Vec<usize> = verdicts.iter().map(|own| own.number).collect();
    assert_eq!(numbers, [0, 1, 2, 3, 4, 5, 6]);
    assert!(verdicts.iter().all(|own| own.doubts.is_empty()));
    let last = score.measures.last().ok_or("no bars")?;
    assert!(last.after.back && last.after.heavy);
    Ok(())
}

#[test]
fn a_tie_is_one_sound_and_a_repeat_is_played_twice() -> Fallible {
    let score = page(FIRST, Carry::default())?;
    let (sounds, played) = score.sounds();
    let long: Vec<_> = sounds
        .iter()
        .filter(|own| own.key == 81 && own.long > 3 * QUARTER)
        .collect();
    assert_eq!(long.len(), 2);
    assert_eq!(long[0].long, 4 * QUARTER);
    assert_eq!(long[1].start - long[0].start, 18 * QUARTER);
    let order: Vec<usize> = played.iter().map(|(bar, _)| *bar).collect();
    assert_eq!(order, [0, 1, 2, 3, 4, 5, 6, 0, 1, 2, 3, 4, 5, 6]);
    Ok(())
}

#[test]
fn a_crooked_next_page_goes_on_and_its_short_bar_is_found() -> Fallible {
    let mut score = page(FIRST, Carry::default())?;
    let next = page(SECOND, score.carry.clone())?;
    score.add(next);
    let after: Vec<_> = staff(&score, 0).split_off(7);
    let high = vec![
        vec![(74, 1.0), (76, 1.0), (78, 1.0)],
        vec![(79, 1.0), (78, 1.0)],
        vec![(76, 1.0), (73, 2.0)],
        vec![(74, 3.0)],
    ];
    assert_eq!(after, high);
    let doubts: Vec<_> = score
        .verdicts()
        .into_iter()
        .filter(|own| !own.doubts.is_empty())
        .collect();
    assert_eq!(doubts.len(), 1);
    assert_eq!(
        (doubts[0].number, &*doubts[0].doubts),
        (8, &[Doubt::Short][..])
    );
    Ok(())
}

#[test]
fn a_page_without_staves_says_so() -> Fallible {
    let blank = Picture {
        wide: 800,
        high: 600,
        grey: vec![255; 800 * 600],
    };
    let bytes = blank.small(400)?;
    let small = Picture::open(&bytes)?;
    assert_eq!((small.wide, small.high), (400, 300));
    assert!(small.grey.iter().all(|shade| *shade == 255));
    let empty = Net::trained()
        .and_then(|net| piece::read(&net, &small, &mut Carry::default()))
        .map(|sheet| sheet.bars.len());
    assert!(matches!(empty, Err(Problem::NoMusic(_))));
    let cut = Picture::open(&FIRST[..4000]);
    assert!(matches!(cut, Err(Problem::Unreadable(_))));
    Ok(())
}

fn tone(pitch: i32) -> Tone {
    Tone {
        pitch,
        alter: 0,
        sign: None,
        tie_on: false,
        tie_back: false,
        at: [0.0; 2],
        sure: 1.0,
    }
}

/// Bars of quarter notes on two staves, in four quarters.
fn bars(lengths: &[(i64, i64)]) -> Score {
    let voice = |count: i64| {
        let item = |index: i64| Item {
            start: index * QUARTER,
            length: Length {
                level: 2,
                dots: 0,
                group: None,
            },
            notes: vec![tone(28)],
            graces: Vec::new(),
            stem: Stem::Up,
        };
        vec![(0..count).map(item).collect()]
    };
    let holding = Holding {
        clef: Clef::TREBLE,
        key: 0,
    };
    let measure = |(high, low): &(i64, i64)| Measure {
        page: 0,
        place: [0.0; 4],
        staves: vec![voice(*high), voice(*low)],
        holding: vec![holding; 2],
        clefs: vec![Vec::new(); 2],
        meter: Some(Meter { beats: 4, unit: 4 }),
        before: Line::default(),
        after: Line::default(),
        starts_line: false,
        changed: 0,
        length: *high.max(low) * QUARTER,
        even: high == low,
    };
    Score {
        pages: vec![[100, 100]],
        staves: 2,
        joined: vec![false],
        measures: lengths.iter().map(measure).collect(),
        carry: Carry::default(),
    }
}

fn doubts(score: &Score) -> Vec<(usize, Vec<Doubt>)> {
    let verdicts = score.verdicts().into_iter();
    verdicts
        .filter(|own| !own.doubts.is_empty())
        .map(|own| (own.number, own.doubts))
        .collect()
}

#[test]
fn a_pickup_is_no_mistake_but_a_missing_beat_is() {
    let pickup = bars(&[(1, 1), (4, 4), (4, 4), (3, 3)]);
    assert_eq!(doubts(&pickup), []);
    assert_eq!(pickup.verdicts()[0].number, 0);
    let phrases = bars(&[(1, 1), (4, 4), (3, 3), (1, 1), (4, 4), (3, 3)]);
    assert_eq!(doubts(&phrases), []);
    let numbers: Vec<usize> = phrases.verdicts().iter().map(|own| own.number).collect();
    assert_eq!(numbers, [0, 1, 2, 2, 3, 4]);
    let mut split = bars(&[(4, 4), (2, 2), (2, 2), (4, 4)]);
    assert_eq!(
        doubts(&split),
        [(2, vec![Doubt::Short]), (3, vec![Doubt::Short])]
    );
    split.measures[1].after.back = true;
    assert_eq!(doubts(&split), []);
    let wrong = bars(&[(1, 2), (4, 4), (3, 3), (5, 5), (4, 3), (2, 2)]);
    let expected = [
        (1, vec![Doubt::Uneven]),
        (3, vec![Doubt::Short]),
        (4, vec![Doubt::Long]),
        (5, vec![Doubt::Uneven]),
        (6, vec![Doubt::Short]),
    ];
    assert_eq!(doubts(&wrong), expected);
}

#[test]
fn the_file_keeps_groups_ties_and_both_staves_of_a_piano() -> Fallible {
    let score = page(FIRST, Carry::default())?;
    let text = xml::write(&score, &score.verdicts(), "Tom & <Jerry>");
    let count = |part: &str| text.matches(part).count();
    assert!(text.contains("<work-title>Tom &amp; &lt;Jerry&gt;</work-title>"));
    assert_eq!((count("<score-part "), count("<staves>2</staves>")), (1, 1));
    assert_eq!(
        (
            count("<tie type=\"start\"/>"),
            count("<tie type=\"stop\"/>")
        ),
        (1, 1)
    );
    assert_eq!(
        (
            count("<tuplet type=\"start\"/>"),
            count("<tuplet type=\"stop\"/>")
        ),
        (1, 1)
    );
    assert_eq!(count("<repeat direction=\"backward\"/>"), 1);
    assert_eq!(count("<fifths>2</fifths>"), 1);
    assert_eq!(count("<accidental>"), 2);
    assert!(text.contains("<measure number=\"0\" implicit=\"yes\">"));
    assert!(text.contains("<divisions>6</divisions>"));
    Ok(())
}

#[test]
fn a_blurred_page_with_grey_lines_keeps_its_staves() -> Fallible {
    let sharp = Picture::open(FIRST)?;
    let mut soft = Picture::open(FIRST)?;
    for y in 2..sharp.high - 2 {
        for x in 0..sharp.wide {
            let near = (y - 2..=y + 2).map(|row| u32::from(sharp.grey[row * sharp.wide + x]));
            soft.grey[y * sharp.wide + x] = (near.sum::<u32>() / 5) as u8;
        }
    }
    let count =
        |picture: &Picture| -> Fallible<usize> { Ok(staves::find(&picture.level()?.0).len()) };
    assert_eq!((count(&sharp)?, count(&soft)?), (2, 2));
    Ok(())
}

#[test]
fn a_leaning_scan_keeps_both_staves_of_a_piano_together() -> Fallible {
    let straight = Picture::open(FIRST)?;
    let mut leaning = straight.clone();
    for y in 0..straight.high {
        let by = y / 20;
        for x in 0..straight.wide {
            let from = y * straight.wide + x.saturating_sub(by);
            leaning.grey[y * straight.wide + x] = straight.grey[from];
        }
    }
    let (page, _) = leaning.level()?;
    assert_eq!(staves::systems(&page, &staves::find(&page)), [[0, 1]]);
    Ok(())
}

#[test]
fn a_faint_clef_at_the_start_of_a_line_counts() -> Fallible {
    let net = Net::trained()?;
    let mut carry = Carry::default();
    let faint = |page: &crate::page::Page, staff: &staves::Staff| {
        let mut signs = crate::signs::find(&net, &staff.straight(page), 0.08);
        for sign in &mut signs {
            sign.x = staff.start() + sign.x * staff.size;
            if matches!(sign.kind, Kind::ClefG | Kind::ClefF) {
                sign.sure = sign.sure.min(0.1);
            }
        }
        signs
    };
    let sheet = piece::read_by(&Picture::open(FIRST)?, &mut carry, faint)?;
    let clefs: Vec<Kind> = carry.holding.iter().map(|held| held.clef.kind).collect();
    assert_eq!((sheet.staves, clefs), (2, vec![Kind::ClefG, Kind::ClefF]));
    Ok(())
}
