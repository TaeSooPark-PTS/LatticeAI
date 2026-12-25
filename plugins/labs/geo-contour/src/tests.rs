use super::heights::Basis;
use super::ink::{Area, Ink};
use super::tidy::{self, Line, Meeting, PARTS};
use super::*;

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WIDE: usize = 420;
const HIGH: usize = 300;

/// Two hills and a hollow, from 100 to about 200.
fn ground(x: f64, y: f64) -> f64 {
    let bump = |cx: f64, cy: f64, size: f64, high: f64| {
        high * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * size * size)).exp()
    };
    102.0 + bump(130.0, 140.0, 60.0, 95.0) + bump(320.0, 170.0, 45.0, 58.0)
        - bump(320.0, 60.0, 30.0, 25.0)
}

fn png(width: usize, height: usize, grey: &[u8]) -> Fallible<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(grey)?;
    writer.finish()?;
    Ok(out)
}

/// Draws the contours of the ground as a pen of three pixels would.
fn drawn(interval: f64, erased: &[(f64, f64, f64)]) -> Fallible<Vec<u8>> {
    let grey: Vec<u8> = (0..WIDE * HIGH)
        .map(|index| {
            let (x, y) = ((index % WIDE) as f64, (index / WIDE) as f64);
            let z = ground(x, y);
            let slope = (ground(x + 0.5, y) - ground(x - 0.5, y))
                .hypot(ground(x, y + 0.5) - ground(x, y - 0.5));
            let level = (z / interval).round() * interval;
            let far = (z - level).abs() / slope.max(1e-6);
            let gone = erased
                .iter()
                .any(|(cx, cy, size)| (x - cx).hypot(y - cy) < *size);
            if gone {
                255
            } else {
                (((far - 1.0).clamp(0.0, 1.0)) * 215.0 + 40.0) as u8
            }
        })
        .collect();
    png(WIDE, HIGH, &grey)
}

fn read_all(png: &[u8], ask: &Ask) -> Fallible<Map> {
    Ok(read(png, ask, &mut |_, _| true)?)
}

/// Counts meetings of lines without any of the shortcuts of the library.
fn meetings(lines: &[Line]) -> usize {
    let pieces: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .flat_map(|(k, line)| (0..line.segments()).map(move |s| (k, s)))
        .collect();
    let mut count = 0;
    for (index, (a, s)) in pieces.iter().enumerate() {
        for (b, t) in &pieces[index + 1..] {
            let all = lines[*a].segments();
            let next = a == b && (s + 1 == *t || (lines[*a].closed && *s == 0 && t + 1 == all));
            let met = tidy::meeting(lines[*a].segment(*s), lines[*b].segment(*t));
            count += usize::from(!next && met != Meeting::Apart);
        }
    }
    count
}

fn given(x: f64, y: f64, height: f64) -> Label {
    Label { x, y, height }
}

#[test]
fn contours_become_closed_lines_with_the_heights_of_the_ground() -> Fallible {
    let ask = Ask {
        labels: vec![given(
            130.0,
            84.0,
            (ground(130.0, 84.0) / 10.0).round() * 10.0,
        )],
        cell: Some(1.0),
        ..Ask::default()
    };
    let map = read_all(&drawn(10.0, &[])?, &ask)?;
    assert_eq!(map.crossings, 0);
    assert_eq!(meetings(&map.lines), 0);
    assert!(map.lines.iter().all(|line| !line.unfinished));
    assert_eq!(map.lines.len(), 15);
    for (index, line) in map.lines.iter().enumerate() {
        if !matches!(map.heights[index].basis, Basis::Label | Basis::Certain) {
            continue;
        }
        let height = map.height_of(index).ok_or("missing")?;
        for (x, y) in &line.places {
            let real = ground(*x as f64 / PARTS as f64, *y as f64 / PARTS as f64);
            assert!((real - height).abs() < 5.0, "{height} at {real}");
        }
    }
    Ok(())
}

#[test]
fn a_height_that_only_seems_likely_says_that_it_is_assumed() -> Fallible {
    let ask = Ask {
        labels: vec![given(
            130.0,
            84.0,
            (ground(130.0, 84.0) / 10.0).round() * 10.0,
        )],
        ..Ask::default()
    };
    let map = read_all(&drawn(10.0, &[])?, &ask)?;
    let wrong = map.lines.iter().enumerate().filter(|(index, line)| {
        let (x, y) = line.places[0];
        let real = ground(x as f64 / PARTS as f64, y as f64 / PARTS as f64);
        map.height_of(*index)
            .is_some_and(|height| (real - height).abs() > 5.0)
    });
    for (index, _) in wrong {
        assert_eq!(map.heights[index].basis, Basis::Assumed);
    }
    assert!(map.count(Basis::Assumed) > 0);
    Ok(())
}

#[test]
fn a_map_without_any_height_stays_undecided() -> Fallible {
    let map = read_all(&drawn(10.0, &[])?, &Ask::default())?;
    assert_eq!(map.count(Basis::Undecided), map.lines.len());
    assert!(map.grid.is_none());
    assert!(geojson(&map).contains("\"basis\":\"undecided\""));
    Ok(())
}

#[test]
fn the_ground_between_the_contours_is_rebuilt() -> Fallible {
    let level = |x: f64, y: f64| given(x, y, (ground(x, y) / 5.0).round() * 5.0);
    let ask = Ask {
        interval: 5.0,
        labels: vec![
            level(130.0, 100.0),
            level(130.0, 60.0),
            level(320.0, 150.0),
            level(320.0, 62.0),
        ],
        cell: Some(1.0),
        ..Ask::default()
    };
    let map = read_all(&drawn(5.0, &[])?, &ask)?;
    let grid = map.grid.as_ref().ok_or("missing")?;
    let mut sum = 0.0;
    for (index, value) in grid.heights.iter().enumerate() {
        let (x, y) = (index % grid.columns, index / grid.columns);
        sum += (f64::from(*value) - ground(x as f64, y as f64)).powi(2);
    }
    let error = (sum / grid.heights.len() as f64).sqrt();
    assert!(error < 5.0, "{error}");
    Ok(())
}

#[test]
fn a_gap_is_closed_and_named() -> Fallible {
    let y = (0..140)
        .map(f64::from)
        .find(|y| ground(130.0, *y) >= 130.0)
        .ok_or("missing")?;
    let whole = read_all(&drawn(10.0, &[])?, &Ask::default())?;
    let broken = read_all(&drawn(10.0, &[(130.0, y, 6.0)])?, &Ask::default())?;
    assert_eq!(whole.lines.len(), broken.lines.len());
    assert_eq!(
        whole.lines.iter().filter(|line| line.closed).count(),
        broken.lines.iter().filter(|line| line.closed).count()
    );
    assert!(broken.lines.iter().any(|line| !line.gaps.is_empty()));
    assert!(whole.lines.iter().all(|line| line.gaps.is_empty()));
    Ok(())
}

#[test]
fn a_label_that_contradicts_the_ones_before_is_refused() -> Fallible {
    let ask = Ask {
        labels: vec![
            given(130.0, 84.0, (ground(130.0, 84.0) / 10.0).round() * 10.0),
            given(130.0, 60.0, 400.0),
            given(130.0, 40.0, 133.0),
        ],
        ..Ask::default()
    };
    let map = read_all(&drawn(10.0, &[])?, &ask)?;
    let states: Vec<State> = map.labels.iter().take(3).map(|label| label.state).collect();
    assert_eq!(
        states,
        [State::Used, State::Contradicts, State::OffInterval]
    );
    Ok(())
}

/// A generator whose numbers are the same on every machine.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % most as u64) as i64
    }
}

#[test]
fn any_tangle_ends_without_a_crossing() {
    for seed in 1..=60 {
        let mut dice = Dice(seed * 7_919);
        let mut lines: Vec<Line> = (0..12)
            .map(|k| {
                let (mut x, mut y) = (dice.below(200) * PARTS, dice.below(200) * PARTS);
                let places = (0..30)
                    .map(|_| {
                        x += (dice.below(41) - 20) * PARTS / 2;
                        y += (dice.below(41) - 20) * PARTS / 2;
                        (x, y)
                    })
                    .collect();
                Line {
                    places,
                    closed: k % 3 == 0,
                    unfinished: false,
                    gaps: Vec::new(),
                }
            })
            .collect();
        assert!(meetings(&lines) > 0);
        let report = tidy::untangle(&mut lines);
        assert!(report.found > 0);
        assert_eq!(meetings(&lines), 0, "seed {seed}");
        assert_eq!(tidy::clashes(&lines).len(), 0);
        tidy::simplify(&mut lines, 0.6 * PARTS as f64);
        assert_eq!(meetings(&lines), 0, "seed {seed} after simplifying");
    }
}

#[test]
fn numbers_on_a_map_are_read_and_the_line_goes_on_under_them() -> Fallible {
    let png = include_bytes!("../pack/cases/hill.png");
    let map = read_all(png, &Ask::default())?;
    let mut heights: Vec<f64> = map.labels.iter().filter_map(|label| label.height).collect();
    heights.sort_by(f64::total_cmp);
    assert_eq!(heights, [110.0, 130.0, 160.0]);
    assert!(map.labels.iter().all(|label| label.state == State::Used));
    assert_eq!(map.lines.len(), 10);
    assert_eq!(meetings(&map.lines), 0);
    Ok(())
}

#[test]
fn a_part_of_the_map_and_a_colour_can_be_chosen() -> Fallible {
    let png = include_bytes!("../pack/cases/hill.png");
    let ask = Ask {
        ink: Ink::Colour([140, 85, 40]),
        area: Some(Area {
            left: 230,
            top: 210,
            width: 80,
            height: 70,
        }),
        ..Ask::default()
    };
    let map = read_all(png, &ask)?;
    assert_eq!((map.width, map.height), (80, 70));
    assert!(map.lines.iter().any(|line| line.closed));
    Ok(())
}

#[test]
fn places_in_the_world_follow_the_frame() -> Fallible {
    let ask = Ask {
        labels: vec![given(
            130.0,
            84.0,
            (ground(130.0, 84.0) / 10.0).round() * 10.0,
        )],
        cell: Some(2.0),
        frame: Some(Frame {
            left: 1_000.0,
            top: 5_000.0,
            pixel: 2.5,
        }),
        ..Ask::default()
    };
    let map = read_all(&drawn(10.0, &[])?, &ask)?;
    let text = geojson(&map);
    let value: serde_json::Value = serde_json::from_str(&text)?;
    for feature in value["features"].as_array().ok_or("missing")? {
        for place in feature["geometry"]["coordinates"]
            .as_array()
            .ok_or("missing")?
        {
            let (x, y) = (
                place[0].as_f64().ok_or("missing")?,
                place[1].as_f64().ok_or("missing")?,
            );
            assert!((1_000.0..=1_000.0 + 2.5 * WIDE as f64).contains(&x));
            assert!((5_000.0 - 2.5 * HIGH as f64..=5_000.0).contains(&y));
        }
    }
    let grid = ascii_grid(map.grid.as_ref().ok_or("missing")?, &map);
    assert!(grid.contains("cellsize 5\n"));
    assert!(grid.starts_with("ncols 210\nnrows 150\nxllcorner 1000\nyllcorner 4250\n"));
    Ok(())
}

#[test]
fn what_is_no_map_is_refused() -> Fallible {
    let quiet = &mut |_: u32, _: &str| true;
    assert!(read(b"no picture", &Ask::default(), quiet).is_err());
    let black = png(64, 64, &[0; 64 * 64])?;
    let ask = Ask {
        interval: 0.0,
        ..Ask::default()
    };
    assert!(read(&black, &ask, quiet).is_err());
    let outside = Ask {
        area: Some(Area {
            left: 60,
            top: 0,
            width: 10,
            height: 10,
        }),
        ..Ask::default()
    };
    assert!(read(&black, &outside, quiet).is_err());
    let mut calls = 0;
    let stop = &mut |_: u32, _: &str| {
        calls += 1;
        calls < 3
    };
    assert!(read(&drawn(10.0, &[])?, &Ask::default(), stop).is_err());
    Ok(())
}
