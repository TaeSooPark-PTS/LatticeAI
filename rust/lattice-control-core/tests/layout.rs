use std::cell::Cell;

use lattice_control_core::coords::PixelRect;
use lattice_control_core::layout::{
    LayoutError, LayoutFault, LayoutRefusal, LayoutSignal, NormalizedPoint,
};
use lattice_control_core::{
    Actuator, DisplayLayout, DisplaySnapshot, LayoutBound, LayoutEpoch, LayoutTracker,
};
use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, LogicalPoint, LogicalRect, MouseButton, PixelPoint,
};

fn display(id: u32, x: f64, y: f64, size: (f64, f64), scale: f64) -> DisplaySnapshot {
    DisplaySnapshot::from_info(
        &DisplayInfo {
            display_id: id,
            scale_factor: scale,
            logical: LogicalRect {
                x,
                y,
                width: size.0,
                height: size.1,
            },
            pixel_width: (size.0 * scale).round() as u32,
            pixel_height: (size.1 * scale).round() as u32,
        },
        1,
    )
}

fn main_display() -> DisplaySnapshot {
    display(1, 0.0, 0.0, (1440.0, 900.0), 2.0)
}

fn left() -> DisplaySnapshot {
    display(2, -1920.0, -100.0, (1920.0, 1080.0), 1.0)
}

fn layout(displays: &[DisplaySnapshot]) -> DisplayLayout {
    DisplayLayout::new(displays.to_vec()).expect("layout")
}

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint { x, y }
}

fn click(x: f64, y: f64) -> InputEvent {
    InputEvent::Click {
        at: at(x, y),
        button: MouseButton::Left,
        count: 1,
    }
}

fn observe(tracker: &mut LayoutTracker, layout: DisplayLayout) -> LayoutEpoch {
    let listed_at = tracker.signal().epoch();
    tracker.observe(listed_at, layout).expect("observed")
}

#[derive(Default)]
struct Hand(Vec<InputEvent>);

impl Actuator for Hand {
    type Error = &'static str;
    fn actuate(
        &mut self,
        event: &InputEvent,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(), &'static str> {
        if !allowed() {
            return Err("stopped");
        }
        self.0.push(event.clone());
        Ok(())
    }
}

#[test]
fn points_map_across_negative_origins_and_mixed_scales() {
    let both = layout(&[left(), main_display()]);
    let place = both.pixel_of(at(-10.0, 0.0)).expect("left");
    assert_eq!(place.display_id, 2);
    assert_eq!(place.on_display, PixelPoint { x: 1910, y: 100 });
    assert_eq!(place.on_desktop, PixelPoint { x: -10, y: 0 });
    let edge = both.pixel_of(at(0.0, 0.0)).expect("main");
    assert_eq!((edge.display_id, edge.on_display.x), (1, 0));
    assert_eq!(both.pixel_of(at(100.0, -50.0)), None);
    for point in [
        at(-1920.0, -100.0),
        at(-0.5, 979.0),
        at(720.25, 450.5),
        at(1439.0, 899.0),
    ] {
        let normalized = both.normalize(point).expect("on a display");
        let back = both.locate(normalized).expect("located").logical;
        assert!((back.x - point.x).abs() < 1e-6 && (back.y - point.y).abs() < 1e-6);
    }
    let center = both.normalize(at(720.0, 450.0)).expect("main");
    assert_eq!((center.x, center.y), (0.5, 0.5));
    for wrong in [
        NormalizedPoint { x: 1.0, ..center },
        NormalizedPoint {
            x: f64::NAN,
            ..center
        },
        NormalizedPoint {
            space_id: 2,
            ..center
        },
        NormalizedPoint {
            display_id: 9,
            ..center
        },
    ] {
        assert_eq!(both.locate(wrong), None);
    }
}

#[test]
fn arrangements_that_make_a_point_ambiguous_are_refused() {
    let fault = |displays: &[DisplaySnapshot]| DisplayLayout::new(displays.to_vec()).err();
    assert_eq!(fault(&[]), Some(LayoutFault::NoDisplay));
    assert_eq!(
        fault(&[main_display(), main_display()]),
        Some(LayoutFault::DuplicateDisplay(1))
    );
    let shifted = display(2, 1400.0, 0.0, (800.0, 600.0), 1.0);
    assert_eq!(
        fault(&[main_display(), shifted]),
        Some(LayoutFault::Overlap(1, 2))
    );
    let mut wrong = main_display();
    wrong.scale_factor = 1.0;
    assert_eq!(fault(&[wrong]), Some(LayoutFault::InconsistentDisplay(1)));
    wrong.scale_factor = f64::NAN;
    assert_eq!(fault(&[wrong]), Some(LayoutFault::InconsistentDisplay(1)));
    let odd = DisplaySnapshot {
        physical_rect: PixelRect {
            x: 0,
            y: 0,
            width: 2049,
            height: 1152,
        },
        ..display(3, 0.0, 0.0, (1366.0, 768.0), 1.5)
    };
    assert_eq!(fault(&[odd]), None);
}

#[test]
fn any_change_starts_a_new_epoch_and_the_same_displays_do_not() {
    let mut tracker = LayoutTracker::default();
    assert_eq!(tracker.current().err(), Some(LayoutRefusal::Unsettled));
    let first = observe(&mut tracker, layout(&[main_display(), left()]));
    assert_eq!(
        observe(&mut tracker, layout(&[left(), main_display()])),
        first
    );
    let mut seen = vec![first];
    let mut other_space = main_display();
    other_space.space_id = 2;
    for changed in [
        layout(&[main_display()]),
        layout(&[main_display(), left()]),
        layout(&[
            main_display(),
            display(2, 1440.0, 0.0, (1920.0, 1080.0), 1.0),
        ]),
        layout(&[display(1, 0.0, 0.0, (1440.0, 900.0), 1.0)]),
        layout(&[other_space]),
    ] {
        let epoch = observe(&mut tracker, changed);
        assert!(!seen.contains(&epoch));
        seen.push(epoch);
    }
}

#[test]
fn a_signal_ends_the_epoch_before_the_new_arrangement_is_known() {
    let mut tracker = LayoutTracker::default();
    let old = observe(&mut tracker, layout(&[main_display()]));
    let signal = tracker.signal();
    let listed_at = signal.epoch();
    std::thread::spawn(move || signal.invalidate())
        .join()
        .expect("signal");
    assert_eq!(tracker.current().err(), Some(LayoutRefusal::Unsettled));
    assert_eq!(
        tracker.bind(&click(1.0, 1.0), old),
        Err(LayoutRefusal::Unsettled)
    );
    for stale in [layout(&[main_display()]), layout(&[main_display(), left()])] {
        assert_eq!(tracker.observe(listed_at, stale), Err(LayoutRefusal::Stale));
    }
    let new = observe(&mut tracker, layout(&[main_display()]));
    assert_ne!(new, old);
    assert_eq!(
        tracker.bind(&click(1.0, 1.0), old),
        Err(LayoutRefusal::Stale)
    );
    assert_eq!(
        tracker.bind(&click(-5.0, 1.0), new),
        Err(LayoutRefusal::OffScreen)
    );
    let bound = tracker.bind(&click(1.0, 1.0), new).expect("bound");
    assert_eq!(bound.places()[0].on_display, PixelPoint { x: 2, y: 2 });
}

#[test]
fn only_the_bound_event_is_performed() {
    let mut tracker = LayoutTracker::default();
    let epoch = observe(&mut tracker, layout(&[main_display()]));
    let bound = tracker.bind(&click(1.0, 1.0), epoch).expect("bound");
    let mut hand = Hand::default();
    let mut guarded = LayoutBound::new(&mut hand, tracker.signal(), bound);
    assert_eq!(
        guarded.actuate(&click(2.0, 1.0), &|| true),
        Err(LayoutError::Refused(LayoutRefusal::OtherEvent))
    );
    assert_eq!(
        guarded.actuate(&click(1.0, 1.0), &|| false),
        Err(LayoutError::Actuator("stopped"))
    );
    assert_eq!(guarded.actuate(&click(1.0, 1.0), &|| true), Ok(()));
    assert_eq!(hand.0, [click(1.0, 1.0)]);
}

struct SlowDrag<'a> {
    unplug_after: usize,
    signal: &'a LayoutSignal,
    steps: Cell<usize>,
}

impl Actuator for SlowDrag<'_> {
    type Error = &'static str;
    fn actuate(&mut self, _: &InputEvent, allowed: &dyn Fn() -> bool) -> Result<(), &'static str> {
        for step in 0..10 {
            if step == self.unplug_after {
                self.signal.invalidate();
            }
            if !allowed() {
                return Err("let go");
            }
            self.steps.set(step + 1);
        }
        Ok(())
    }
}

#[test]
fn unplugging_a_display_stops_a_running_drag() {
    let mut tracker = LayoutTracker::default();
    let epoch = observe(&mut tracker, layout(&[main_display(), left()]));
    let drag = InputEvent::Drag {
        from: at(10.0, 10.0),
        to: at(-10.0, 10.0),
    };
    let bound = tracker.bind(&drag, epoch).expect("bound");
    assert_eq!(bound.places().len(), 2);
    let signal = tracker.signal();
    let mut slow = SlowDrag {
        unplug_after: 4,
        signal: &signal,
        steps: Cell::new(0),
    };
    let result = LayoutBound::new(&mut slow, tracker.signal(), bound).actuate(&drag, &|| true);
    assert_eq!(result, Err(LayoutError::Actuator("let go")));
    assert_eq!(slow.steps.get(), 4);
}

#[test]
fn no_click_lands_elsewhere_while_displays_come_and_go() {
    let arrangements = [
        layout(&[main_display()]),
        layout(&[main_display(), left()]),
        layout(&[
            main_display(),
            display(2, 1440.0, 0.0, (1920.0, 1080.0), 1.0),
        ]),
        layout(&[left()]),
        layout(&[display(1, 0.0, 0.0, (1024.0, 640.0), 2.0), left()]),
    ];
    let mut seed = 11u64;
    let mut random = |limit: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % limit
    };
    let (mut performed, mut refused) = (0, 0);
    let mut tracker = LayoutTracker::default();
    let mut real = 0usize;
    observe(&mut tracker, arrangements[real].clone());
    for _ in 0..20_000 {
        let (epoch, seen) = tracker
            .current()
            .map(|(e, l)| (e, l.clone()))
            .expect("settled");
        let point = at(random(5_000) as f64 - 2_200.0, random(1_400) as f64 - 200.0);
        let moment = random(4);
        let next = random(arrangements.len() as u64) as usize;
        let mut change = |tracker: &mut LayoutTracker| {
            if next != real {
                real = next;
                tracker.signal().invalidate();
                observe(tracker, arrangements[next].clone());
            }
        };
        if moment == 0 {
            change(&mut tracker);
        }
        let bound = tracker.bind(&click(point.x, point.y), epoch);
        if moment == 1 {
            change(&mut tracker);
        }
        let mut hand = Hand::default();
        let done = bound.is_ok_and(|bound| {
            LayoutBound::new(&mut hand, tracker.signal(), bound)
                .actuate(&click(point.x, point.y), &|| true)
                .is_ok()
        });
        assert_eq!(done, hand.0.len() == 1);
        if done {
            performed += 1;
            assert_eq!(seen.pixel_of(point), arrangements[real].pixel_of(point));
            assert!(seen.pixel_of(point).is_some());
        } else {
            refused += 1;
        }
    }
    assert!(
        performed > 1_000 && refused > 1_000,
        "{performed} {refused}"
    );
}
