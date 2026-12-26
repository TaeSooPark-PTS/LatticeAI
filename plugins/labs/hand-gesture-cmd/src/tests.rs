use super::*;

const WIDTH: usize = 96;
const HEIGHT: usize = 72;
const LIGHT: [u8; 3] = [224, 172, 140];
const BROWN: [u8; 3] = [150, 98, 70];
const DARK: [u8; 3] = [92, 58, 42];

struct Scene {
    rgb: Vec<u8>,
}

impl Scene {
    fn new(background: [u8; 3], noise: u8) -> Self {
        let mut seed = 7_u32;
        let mut rgb = Vec::with_capacity(WIDTH * HEIGHT * 3);
        for _ in 0..WIDTH * HEIGHT {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let shade = ((seed >> 24) as u8) % noise.max(1);
            rgb.extend(background.map(|part| part.saturating_add(shade)));
        }
        Self { rgb }
    }

    fn paint(&mut self, colour: [u8; 3], covers: impl Fn(f32, f32) -> bool) {
        for at in 0..WIDTH * HEIGHT {
            if covers((at % WIDTH) as f32, (at / WIDTH) as f32) {
                self.rgb[at * 3..at * 3 + 3].copy_from_slice(&colour);
            }
        }
    }

    fn line(&mut self, colour: [u8; 3], from: (f32, f32), to: (f32, f32), thick: f32) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        self.paint(colour, |x, y| {
            let along = ((x - from.0) * dx + (y - from.1) * dy) / (dx * dx + dy * dy);
            let along = along.clamp(0.0, 1.0);
            (x - from.0 - along * dx).hypot(y - from.1 - along * dy) <= thick
        });
    }

    fn face(mut self, colour: [u8; 3], x: f32, y: f32) -> Self {
        self.paint(colour, |px, py| {
            ((px - x) / 9.0).hypot((py - y) / 12.0) <= 1.0
        });
        self
    }

    /// A hand with its fingers up. `size` is the radius of the palm in pixels.
    fn hand(mut self, colour: [u8; 3], x: f32, y: f32, size: f32, fingers: &[f32]) -> Self {
        self.paint(colour, |px, py| (px - x).hypot(py - y) <= size);
        for degrees in fingers {
            let angle = degrees.to_radians();
            let tip = (x + 2.3 * size * angle.cos(), y - 2.3 * size * angle.sin());
            self.line(colour, (x, y), tip, size * 0.21);
        }
        self.line(colour, (x, y), (x, y + 2.6 * size), size * 0.6);
        self
    }

    fn picture(&self) -> Option<Picture<'_>> {
        Picture::new(WIDTH, HEIGHT, &self.rgb)
    }
}

const SPREAD: [f32; 5] = [30.0, 65.0, 90.0, 115.0, 150.0];

fn told(scenes: &[Scene]) -> Option<Movement> {
    let pictures: Vec<Picture> = scenes.iter().filter_map(Scene::picture).collect();
    assert_eq!(pictures.len(), scenes.len());
    movement(&pictures)
}

/// Eight pictures of an open hand on its way.
fn moving(colour: [u8; 3], from: (f32, f32), to: (f32, f32)) -> Vec<Scene> {
    (0..8)
        .map(|step| {
            let part = step as f32 / 7.0;
            let x = from.0 + (to.0 - from.0) * part;
            let y = from.1 + (to.1 - from.1) * part;
            Scene::new([60, 80, 110], 12).hand(colour, x, y, 7.0, &SPREAD)
        })
        .collect()
}

#[test]
fn fingers_are_counted_and_a_face_has_none() {
    for colour in [LIGHT, BROWN, DARK] {
        for count in 0..=5 {
            let scene =
                Scene::new([60, 80, 110], 12).hand(colour, 48.0, 36.0, 8.0, &SPREAD[..count]);
            let seen: Vec<usize> = scene
                .picture()
                .map(|picture| hands(&picture).iter().map(|hand| hand.fingers).collect())
                .unwrap_or_default();
            assert_eq!(seen, [count], "{colour:?}");
        }
        let face = Scene::new([60, 80, 110], 12).face(colour, 48.0, 36.0);
        let seen = face
            .picture()
            .map(|picture| hands(&picture))
            .unwrap_or_default();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].is_open());
    }
}

#[test]
fn an_open_hand_moves_in_four_directions_as_the_person_sees_it() {
    let ways = [
        ((20.0, 40.0), (76.0, 40.0), Movement::Left),
        ((76.0, 40.0), (20.0, 40.0), Movement::Right),
        ((48.0, 50.0), (48.0, 20.0), Movement::Up),
        ((48.0, 20.0), (48.0, 50.0), Movement::Down),
    ];
    for colour in [LIGHT, BROWN, DARK] {
        for (from, to, expected) in ways {
            assert_eq!(
                told(&moving(colour, from, to)),
                Some(expected),
                "{colour:?}"
            );
        }
    }
}

#[test]
fn a_still_open_hand_holds_even_next_to_a_face() {
    let scenes: Vec<Scene> = (0..8)
        .map(|_| {
            Scene::new([60, 80, 110], 12)
                .face(LIGHT, 20.0, 24.0)
                .hand(LIGHT, 66.0, 40.0, 7.0, &SPREAD)
        })
        .collect();
    assert_eq!(told(&scenes), Some(Movement::Hold));
}

#[test]
fn everything_else_is_no_movement() {
    let empty = || Scene::new([60, 80, 110], 12);
    let nobody: Vec<Scene> = (0..8).map(|_| empty()).collect();
    let face: Vec<Scene> = (0..8)
        .map(|step| empty().face(LIGHT, 15.0 + 8.0 * step as f32, 36.0))
        .collect();
    let fist: Vec<Scene> = (0..8)
        .map(|step| empty().hand(LIGHT, 20.0 + 8.0 * step as f32, 36.0, 7.0, &[]))
        .collect();
    let pointing: Vec<Scene> = (0..8)
        .map(|step| empty().hand(LIGHT, 20.0 + 8.0 * step as f32, 36.0, 7.0, &[90.0]))
        .collect();
    let waving: Vec<Scene> = (0..8)
        .map(|step| {
            empty().hand(
                LIGHT,
                if step % 2 == 0 { 30.0 } else { 62.0 },
                40.0,
                7.0,
                &SPREAD,
            )
        })
        .collect();
    let short = moving(LIGHT, (40.0, 40.0), (56.0, 40.0));
    let slanted = moving(LIGHT, (22.0, 22.0), (70.0, 52.0));
    let passing: Vec<Scene> = moving(LIGHT, (20.0, 40.0), (76.0, 40.0))
        .into_iter()
        .take(3)
        .collect();
    let cases = [
        ("nobody", nobody),
        ("face", face),
        ("fist", fist),
        ("pointing", pointing),
        ("waving", waving),
        ("short", short),
        ("slanted", slanted),
        ("passing", passing),
    ];
    for (name, scenes) in cases {
        assert_eq!(told(&scenes), None, "{name}");
    }
}

#[test]
fn a_picture_needs_all_its_bytes() {
    assert!(Picture::new(4, 4, &[0; 48]).is_some());
    assert!(Picture::new(4, 4, &[0; 47]).is_none());
    assert!(Picture::new(0, 4, &[]).is_none());
    assert_eq!(movement(&[]), None);
}
