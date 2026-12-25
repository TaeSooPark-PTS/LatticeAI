use std::collections::BTreeSet;

use crate::tree::{lengthen, pack, place, shorten, unpack, Dot, Node, MOST_IN_TILE};
use crate::{build, Facts, Paint, Problem, MOST_POINTS};

type Fallible<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(1);
        super::scattered(self.0) as f64 / u64::MAX as f64
    }
}

/// A point of a made-up scan: steps of a millimetre, colour, intensity and class.
type Sample = ([i32; 3], [u16; 3], u16, u8);

fn hills(count: usize) -> Vec<Sample> {
    let mut dice = Dice(7);
    (0..count)
        .map(|index| {
            let (x, y) = (dice.next() * 900_000.0, dice.next() * 500_000.0);
            let z = 20_000.0 * (x / 90_000.0).sin() * (y / 70_000.0).cos() + dice.next() * 30.0;
            let shade = (dice.next() * 65_535.0) as u16;
            (
                [x as i32, y as i32, z as i32],
                [shade, 65_535 - shade, 1_000],
                (index % 4_000) as u16,
                (index % 9) as u8,
            )
        })
        .collect()
}

fn las(kind: u8, samples: &[Sample]) -> Vec<u8> {
    const LENGTHS: [usize; 11] = [20, 28, 26, 34, 57, 63, 30, 36, 38, 59, 67];
    let extra = 2;
    let length = LENGTHS[usize::from(kind)] + extra;
    let long = kind >= 6;
    let size = if long { 375 } else { 227 };
    let mut bytes = vec![0; size];
    bytes[..4].copy_from_slice(b"LASF");
    bytes[24] = 1;
    bytes[25] = if long { 4 } else { 2 };
    bytes[94..96].copy_from_slice(&(size as u16).to_le_bytes());
    bytes[96..100].copy_from_slice(&(size as u32).to_le_bytes());
    bytes[104] = kind;
    bytes[105..107].copy_from_slice(&(length as u16).to_le_bytes());
    if long {
        bytes[247..255].copy_from_slice(&(samples.len() as u64).to_le_bytes());
    } else {
        bytes[107..111].copy_from_slice(&(samples.len() as u32).to_le_bytes());
    }
    for axis in 0..3 {
        bytes[131 + axis * 8..139 + axis * 8].copy_from_slice(&0.001f64.to_le_bytes());
        let offset = [300_000.0f64, 4_100_000.0, 50.0][axis];
        bytes[155 + axis * 8..163 + axis * 8].copy_from_slice(&offset.to_le_bytes());
    }
    for (at, colour, intensity, class) in samples {
        let from = bytes.len();
        bytes.resize(from + length, 0);
        let point = &mut bytes[from..];
        for axis in 0..3 {
            point[axis * 4..axis * 4 + 4].copy_from_slice(&at[axis].to_le_bytes());
        }
        point[12..14].copy_from_slice(&intensity.to_le_bytes());
        point[if long { 16 } else { 15 }] = *class;
        let place = [
            None,
            None,
            Some(20),
            Some(28),
            None,
            Some(28),
            None,
            Some(30),
            Some(30),
            None,
            Some(30),
        ][usize::from(kind)];
        if let Some(place) = place {
            for (part, value) in colour.iter().enumerate() {
                point[place + part * 2..place + part * 2 + 2].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    bytes
}

struct Built {
    facts: Facts,
    nodes: Vec<Node>,
    tiles: Vec<(Node, Vec<Dot>)>,
}

fn built(bytes: &[u8], most: u64) -> Result<Built, Problem> {
    let mut tiles = Vec::new();
    let (facts, nodes) = build(&bytes, most, &mut |node, dots| {
        tiles.push((*node, dots.to_vec()));
        Ok(())
    })?;
    Ok(Built {
        facts,
        nodes,
        tiles,
    })
}

fn problem(bytes: &[u8]) -> Option<Problem> {
    built(bytes, MOST_POINTS).err()
}

#[test]
fn every_point_is_in_one_tile_and_keeps_its_place() -> Fallible {
    let samples = hills(200_000);
    let built = built(&las(3, &samples), MOST_POINTS)?;
    assert!(built.facts.exact);
    assert_eq!((built.facts.points, built.facts.kept), (200_000, 200_000));
    let millimetres = |value: f64, offset: f64| ((value - offset) * 1000.0).round() as i32;
    let mut found = Vec::new();
    for (node, dots) in &built.tiles {
        assert!(dots.len() <= MOST_IN_TILE);
        let bytes = pack(node, dots);
        for ((at, paint), dot) in unpack(node, &bytes).zip(dots) {
            assert_eq!(at, place(dot));
            for axis in 0..3 {
                assert!((node.corner[axis]..node.corner[axis] + node.width()).contains(&at[axis]));
            }
            let [x, y, z] = built.facts.frame.place(at);
            found.push((
                [
                    millimetres(x, 300_000.0),
                    millimetres(y, 4_100_000.0),
                    millimetres(z, 50.0),
                ],
                paint,
            ));
        }
    }
    let mut wanted: Vec<_> = samples
        .iter()
        .map(|(at, colour, _, class)| {
            let [red, green, blue] = colour.map(|value| (value >> 8) as u8);
            (*at, [red, green, blue, *class])
        })
        .collect();
    found.sort_unstable();
    wanted.sort_unstable();
    assert!(found == wanted);
    Ok(())
}

#[test]
fn the_tree_survives_its_short_form() -> Fallible {
    let built = built(&las(0, &hills(120_000)), MOST_POINTS)?;
    assert!(built.nodes.len() > 20);
    let again = lengthen(&shorten(&built.nodes)).ok_or("no tree")?;
    assert!(again == built.nodes);
    let handed: Vec<u16> = built
        .tiles
        .iter()
        .map(|(_, dots)| dots.len() as u16)
        .collect();
    let written: Vec<u16> = built.nodes.iter().map(|node| node.count).collect();
    assert_eq!(handed, written);
    assert!(lengthen(&[1, 0, 0]).is_none());
    assert!(lengthen(&[0, 0, 0, 0, 0, 0]).is_none());
    assert!(lengthen(&[0, 0]).is_none());
    Ok(())
}

#[test]
fn the_first_tile_shows_the_whole_cloud() -> Fallible {
    let built = built(&las(0, &hills(300_000)), MOST_POINTS)?;
    let (root, dots) = &built.tiles[0];
    let cells: BTreeSet<[u32; 2]> = dots
        .iter()
        .map(|dot| {
            let [x, y, _] = place(dot);
            [x, y].map(|value| value / (root.width() / 16))
        })
        .collect();
    let facts = &built.facts;
    let across = |axis: usize| {
        let steps = (facts.highest[axis] - facts.lowest[axis]) / facts.frame.step;
        (steps / f64::from(root.width() / 16)).ceil() as usize
    };
    assert!(dots.len() > 1_500);
    assert_eq!(cells.len(), across(0) * across(1));
    Ok(())
}

#[test]
fn all_point_formats_of_las_are_read() -> Fallible {
    let samples = hills(50);
    for kind in 0..=10 {
        let built = built(&las(kind, &samples), MOST_POINTS)?;
        let coloured = matches!(kind, 2 | 3 | 5 | 7 | 8 | 10);
        let paint = if coloured {
            Paint::Colour
        } else {
            Paint::Intensity
        };
        assert_eq!(built.facts.paint, paint, "point format {kind}");
        assert_eq!(built.facts.kept, 50);
        assert_eq!(built.facts.classes, (0..9).collect::<Vec<u8>>());
        assert_eq!(built.facts.strongest, 49);
    }
    Ok(())
}

#[test]
fn small_and_missing_colours_are_noticed() -> Fallible {
    let mut samples = hills(50);
    for (index, sample) in samples.iter_mut().enumerate() {
        sample.1 = [index as u16 + 200, 3, 4];
        sample.1[0] = sample.1[0].min(255);
    }
    let small = built(&las(2, &samples), MOST_POINTS)?;
    let reds: BTreeSet<u8> = small.tiles[0]
        .1
        .iter()
        .map(|dot| dot[2].to_le_bytes()[0])
        .collect();
    assert_eq!(reds.last(), Some(&249));
    samples.iter_mut().for_each(|sample| sample.1 = [0; 3]);
    let none = built(&las(2, &samples), MOST_POINTS)?;
    assert_eq!(none.facts.paint, Paint::Intensity);
    Ok(())
}

#[test]
fn withdrawn_points_are_left_out() -> Fallible {
    let samples = hills(10);
    let mut old = las(0, &samples);
    old[227 + 15] |= 0x80;
    assert_eq!(built(&old, MOST_POINTS)?.facts.left_out, 1);
    let mut new = las(6, &samples);
    new[375 + 15] |= 0x04;
    let facts = built(&new, MOST_POINTS)?.facts;
    assert_eq!((facts.left_out, facts.points), (1, 9));
    Ok(())
}

#[test]
fn a_large_cloud_is_thinned_evenly() -> Fallible {
    let built = built(&las(0, &hills(200_000)), 50_000)?;
    assert_eq!((built.facts.points, built.facts.kept), (200_000, 50_000));
    let half = built.facts.frame.place([0; 3])[0] + 450.0;
    let left = built
        .tiles
        .iter()
        .flat_map(|(_, dots)| dots)
        .filter(|dot| built.facts.frame.place(place(dot))[0] < half)
        .count();
    assert!((24_000..26_000).contains(&left), "{left}");
    Ok(())
}

#[test]
fn points_on_one_place_do_not_grow_the_tree_without_end() -> Fallible {
    let mut samples = hills(9_000);
    let same = samples[0];
    samples.extend(std::iter::repeat_n(same, 20_000));
    let built = built(&las(0, &samples), MOST_POINTS)?;
    let kept: u64 = built.nodes.iter().map(|node| u64::from(node.count)).sum();
    assert_eq!(kept + built.facts.merged, 29_000);
    assert!(built.facts.merged > 10_000);
    assert!(built.nodes.len() < 60);
    let one = self::built(&las(0, &[same]), MOST_POINTS)?;
    assert_eq!(one.nodes.len(), 1);
    Ok(())
}

#[test]
fn a_wide_cloud_says_that_places_were_rounded() -> Fallible {
    let far = ([2_000_000_000, 5, 5], [0; 3], 0, 0);
    let built = built(&las(0, &[([0; 3], [0; 3], 0, 0), far]), MOST_POINTS)?;
    assert!(!built.facts.exact);
    let ends: Vec<f64> = built.tiles[0]
        .1
        .iter()
        .map(|dot| built.facts.frame.place(place(dot))[0])
        .collect();
    assert!((ends[1] - ends[0] - 2_000_000.0).abs() <= built.facts.frame.step);
    Ok(())
}

#[test]
fn broken_files_are_refused_with_their_reason() {
    let whole = las(3, &hills(20));
    let changed = |at: usize, value: u8| {
        let mut bytes = whole.clone();
        bytes[at] = value;
        problem(&bytes)
    };
    assert_eq!(changed(104, 0x83), Some(Problem::Compressed));
    assert_eq!(changed(104, 0x43), Some(Problem::Compressed));
    assert!(matches!(changed(104, 11), Some(Problem::Unsupported(_))));
    assert!(matches!(changed(25, 5), Some(Problem::Unsupported(_))));
    assert_eq!(changed(107, 0), Some(Problem::Empty));
    assert!(matches!(changed(108, 1), Some(Problem::Damaged(_))));
    assert!(matches!(changed(105, 20), Some(Problem::Damaged(_))));
    assert!(matches!(changed(138, 0xff), Some(Problem::Damaged(_))));
    assert!(matches!(
        problem(&whole[..whole.len() - 1]),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(problem(&whole[..100]), Some(Problem::Damaged(_))));
    assert_eq!(problem(b"hello world"), Some(Problem::Unknown));
    assert_eq!(problem(b""), Some(Problem::Unknown));
}

const CORNERS: [[f64; 3]; 4] = [
    [0.0, 0.0, 0.0],
    [2.0, 0.0, 0.0],
    [2.0, 1.0, 0.0],
    [0.0, 1.0, 0.0],
];

fn text_mesh() -> String {
    let mut text = "ply\nformat ascii 1.0\ncomment made up\nelement vertex 4\nproperty float x\n\
         property float y\nproperty float z\nproperty uchar red\nproperty uchar green\n\
         property uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n"
        .to_owned();
    for [x, y, z] in CORNERS {
        text.push_str(&format!(
            "{x} {y} {z} {} 0 7\n",
            if x > 0.0 { 200 } else { 0 }
        ));
    }
    text.push_str("4 0 1 2 3\n");
    text
}

fn binary_mesh(big: bool) -> Vec<u8> {
    let order = if big { "big" } else { "little" };
    let mut bytes = text_mesh()
        .split("end_header\n")
        .next()
        .unwrap_or_default()
        .replace("ascii", &format!("binary_{order}_endian"))
        .into_bytes();
    bytes.extend_from_slice(b"end_header\n");
    let mut add = |mut part: Vec<u8>| {
        if big {
            part.reverse();
        }
        bytes.extend(part);
    };
    for corner in CORNERS {
        for value in corner {
            add((value as f32).to_le_bytes().to_vec());
        }
        for value in [if corner[0] > 0.0 { 200 } else { 0 }, 0, 7] {
            add(vec![value]);
        }
    }
    add(vec![4]);
    for index in 0..4i32 {
        add(index.to_le_bytes().to_vec());
    }
    bytes
}

#[test]
fn a_mesh_gets_points_on_its_faces() -> Fallible {
    for bytes in [
        text_mesh().into_bytes(),
        binary_mesh(false),
        binary_mesh(true),
    ] {
        let built = built(&bytes, MOST_POINTS)?;
        assert_eq!((built.facts.triangles, built.facts.laid), (2, 400_000));
        assert_eq!(built.facts.points, 400_004);
        let mut quarters = [0; 4];
        for dot in built.tiles.iter().flat_map(|(_, dots)| dots) {
            let [x, y, z] = built.facts.frame.place(place(dot));
            assert!(z == 0.0 && (0.0..=2.001).contains(&x) && (0.0..=1.001).contains(&y));
            quarters[usize::from(x > 1.0) * 2 + usize::from(y > 0.5)] += 1;
            let red = f64::from(dot[2].to_le_bytes()[0]);
            assert!((red - x * 100.0).abs() < 1.0, "{red} at {x}");
        }
        assert!(
            quarters
                .iter()
                .all(|count| (99_000..101_000).contains(count)),
            "{quarters:?}"
        );
    }
    Ok(())
}

#[test]
fn broken_ply_files_are_refused() {
    let text = text_mesh();
    let with = |from: &str, to: &str| problem(text.replace(from, to).as_bytes());
    assert!(matches!(
        with("4 0 1 2 3\n", "4 0 1 2 9\n"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("4 0 1 2 3\n", "4 0 1\n"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("4 0 1 2 3\n", "99999 0 1\n"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("float x", "float w"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("float x", "quad x"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("2 1 0", "2 one 0"),
        Some(Problem::Damaged(_))
    ));
    assert!(matches!(
        with("end_header", "end"),
        Some(Problem::Damaged(_))
    ));
    assert_eq!(
        with("element vertex", "element corner"),
        Some(Problem::Empty)
    );
}

#[test]
fn a_ply_point_without_a_place_is_left_out() -> Fallible {
    let text = "ply\nformat ascii 1.0\nelement vertex 3\nproperty double x\nproperty double y\n\
                property double z\nproperty float intensity\nend_header\n\
                1 2 3 0.5\nnan 0 0 1\n4 5 6 1";
    let built = built(text.as_bytes(), MOST_POINTS)?;
    assert_eq!((built.facts.points, built.facts.left_out), (2, 1));
    assert_eq!(built.facts.paint, Paint::Intensity);
    assert_eq!(built.facts.strongest, 65_535);
    Ok(())
}
