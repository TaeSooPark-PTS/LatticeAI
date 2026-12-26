use lattice_control_core::delta::{
    frame_bounds, frame_interval_ms, DeltaGate, FrameRates, Pace, Planes, Region, TILE,
};

const W: usize = 256;
const H: usize = 128;

struct Screen {
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

impl Screen {
    fn new() -> Self {
        Self {
            luma: (0..W * H).map(|i| 80 + (i % 7) as u8).collect(),
            chroma: vec![128; W * H / 2],
        }
    }
    fn planes(&self) -> Planes<'_> {
        Planes::new((W, H), (&self.luma, W), (&self.chroma, W)).unwrap()
    }
    fn fill(&mut self, region: Region, value: u8) {
        for y in region.y..region.y + region.height {
            self.luma[y * W + region.x..][..region.width].fill(value);
        }
    }
}

fn region(x: usize, y: usize, width: usize, height: usize) -> Region {
    Region {
        x,
        y,
        width,
        height,
    }
}

fn started(screen: &Screen) -> DeltaGate {
    let mut gate = DeltaGate::default();
    assert_eq!(
        gate.observe(&screen.planes(), None, &[], 0).changed,
        [region(0, 0, W, H)]
    );
    gate.sent(&screen.planes());
    gate
}

#[test]
fn an_identical_frame_sends_nothing_and_a_small_glyph_sends_one_tile() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    assert!(gate
        .observe(&screen.planes(), None, &[], 1)
        .changed
        .is_empty());
    screen.fill(region(70, 40, 6, 8), 10);
    assert_eq!(
        gate.observe(&screen.planes(), None, &[], 2).changed,
        [region(64, 32, TILE, TILE)]
    );
}

#[test]
fn a_slow_fade_is_noticed_because_the_reference_is_the_last_sent_frame() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    let mut noticed = None;
    for step in 1..=20u64 {
        for value in &mut screen.luma {
            *value += 1;
        }
        if !gate
            .observe(&screen.planes(), None, &[], step)
            .changed
            .is_empty()
        {
            noticed = Some(step);
            break;
        }
    }
    assert_eq!(noticed, Some(12));
}

#[test]
fn a_color_change_without_a_brightness_change_is_noticed() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    for y in 0..TILE / 2 {
        screen.chroma[y * W..][..TILE].fill(150);
    }
    assert_eq!(
        gate.observe(&screen.planes(), None, &[], 1).changed,
        [region(0, 0, TILE, TILE)]
    );
}

#[test]
fn a_playing_video_is_suppressed_except_under_the_target() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    let video = region(0, 0, TILE, TILE);
    let play = |protected: &[Region], gate: &mut DeltaGate, screen: &mut Screen| {
        (0..200u64)
            .filter(|step| {
                screen.fill(video, if step % 2 == 0 { 20 } else { 200 });
                let delta = gate.observe(&screen.planes(), None, protected, 1 + step * 33);
                let sent = !delta.changed.is_empty();
                if sent {
                    gate.sent(&screen.planes());
                }
                sent
            })
            .count()
    };
    let open = play(&[], &mut gate, &mut screen);
    assert!(open < 40, "{open} of 200 frames were sent");
    let mut gate = started(&screen);
    assert_eq!(play(&[video], &mut gate, &mut screen), 200);
}

#[test]
fn the_last_state_of_a_suppressed_tile_still_arrives() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    let tile = region(0, 0, TILE, TILE);
    for step in 0..40u64 {
        screen.fill(tile, if step % 2 == 0 { 20 } else { 200 });
        if !gate
            .observe(&screen.planes(), None, &[], step * 33)
            .changed
            .is_empty()
        {
            gate.sent(&screen.planes());
        }
    }
    screen.fill(tile, 255);
    assert_eq!(
        gate.observe(&screen.planes(), None, &[], 60_000).changed,
        [tile]
    );
}

#[test]
fn a_waiting_difference_that_stands_still_is_not_an_animation() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    screen.fill(region(0, 0, TILE, TILE), 200);
    for step in 0..50 {
        let delta = gate.observe(&screen.planes(), None, &[], step * 33);
        assert_eq!((delta.changed.len(), delta.suppressed), (1, 0));
    }
}

#[test]
fn only_the_region_of_interest_is_compared() {
    let mut screen = Screen::new();
    let mut gate = started(&screen);
    screen.fill(region(200, 100, 16, 16), 0);
    let delta = gate.observe(&screen.planes(), Some(region(0, 0, 64, 64)), &[], 1);
    assert!(delta.changed.is_empty());
    assert_eq!(delta.compared_px, 64 * 64);
}

#[test]
fn planes_that_are_too_short_are_refused() {
    assert!(Planes::new((W, H), (&[0; 10], W), (&[0; 10], W)).is_err());
    assert!(Planes::new((W, H), (&vec![0; W * H], W - 1), (&vec![0; W * H], W)).is_err());
    assert!(Planes::new(
        (usize::MAX, 2),
        (&[0; 10], usize::MAX),
        (&[0; 10], usize::MAX)
    )
    .is_err());
}

#[test]
fn an_odd_frame_size_is_compared_to_its_last_pixel() {
    let (w, h) = (37, 35);
    let mut luma = vec![90u8; w * h];
    let chroma = vec![128u8; 38 * 18];
    let mut gate = DeltaGate::default();
    gate.sent(&Planes::new((w, h), (&luma, w), (&chroma, 38)).unwrap());
    luma[w * h - 1] = 255;
    let delta = gate.observe(
        &Planes::new((w, h), (&luma, w), (&chroma, 38)).unwrap(),
        None,
        &[],
        1,
    );
    assert_eq!(delta.changed, [region(32, 32, 5, 3)]);
}

#[test]
fn pacing_spends_nothing_when_idle_or_ambient_on_battery() {
    let rates = |ambient, region| FrameRates { ambient, region };
    let (mains, battery, overheated) = (rates(5, 30), rates(0, 15), rates(0, 0));
    assert_eq!(frame_interval_ms(Pace::Idle, mains), None);
    assert_eq!(frame_interval_ms(Pace::Ambient, mains), Some(200));
    assert_eq!(frame_interval_ms(Pace::Ambient, battery), None);
    assert_eq!(frame_interval_ms(Pace::ActiveTracking, mains), Some(33));
    assert_eq!(frame_interval_ms(Pace::ActiveTracking, battery), Some(66));
    for pace in [Pace::Ambient, Pace::ActiveTracking, Pace::PostAction] {
        assert_eq!(frame_interval_ms(pace, overheated), None);
    }
    let (w, h) = frame_bounds(Pace::ActiveTracking).unwrap();
    let per_second = |px: f64, interval: f64| px * 1000.0 / interval;
    let full = per_second(3840.0 * 2160.0, 1000.0 / 60.0);
    let tracked = per_second(f64::from(w * h), 1000.0 / 15.0);
    assert!((full / tracked - 506.25).abs() < 0.01);
}

#[test]
fn a_change_anywhere_on_a_large_screen_is_found_in_its_place() {
    let (width, height) = (3840, 2160);
    let mut luma = vec![80_u8; width * height];
    let chroma = vec![128_u8; width * height / 2];
    let mut gate = DeltaGate::default();
    let planes = Planes::new((width, height), (&luma, width), (&chroma, width)).unwrap();
    gate.observe(&planes, None, &[], 0);
    gate.sent(&planes);
    let places = [(0, 0), (64, 544), (1920, 1120), (3808, 1696), (320, 2144)];
    for (x, y) in places {
        for row in y..y + 16 {
            luma[row * width + x..][..32].fill(200);
        }
    }
    let planes = Planes::new((width, height), (&luma, width), (&chroma, width)).unwrap();
    let changed = gate.observe(&planes, None, &[], 16).changed;
    let expected = places.map(|(x, y)| region(x, y, TILE, TILE.min(height - y)));
    assert_eq!(changed, expected);
    let half = region(0, 1088, width, 64);
    let changed = gate.observe(&planes, Some(half), &[], 32).changed;
    assert_eq!(changed, [expected[2]]);
}
