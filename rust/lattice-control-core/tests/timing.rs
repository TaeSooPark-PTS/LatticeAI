use std::time::{Duration, Instant};

use lattice_control_core::delta::{DeltaGate, Planes};
use lattice_control_core::*;
use lattice_harness_api::computer::InputEvent;

const BOOT: [u8; 16] = [9; 16];

fn percentile(samples: &mut [Duration], percent: usize) -> Duration {
    samples.sort_unstable();
    samples[(samples.len() * percent / 100).min(samples.len() - 1)]
}

#[test]
#[ignore = "measures time; run it alone with --release"]
fn a_permit_decision_takes_under_fifty_microseconds() {
    let process = ProcessIdentity {
        pid: 7,
        started: 100,
        signature: "team.notes".into(),
    };
    let surface = SurfacePin::Native {
        process: process.clone(),
        window: 3,
        element: [5; 32],
    };
    let lease = ActionLease {
        id: "lease".into(),
        principal: "me".into(),
        workspace: "personal".into(),
        session: "s".into(),
        targets: vec![TargetPin {
            app: "Notes".into(),
            process,
            window: Some(3),
            origins: Vec::new(),
            documents: Vec::new(),
        }],
        flows: Vec::new(),
        mechanisms: [Mechanism::Activate].into_iter().collect(),
        effects: EffectSet::EMPTY.with(Effect::LocalUi),
        budget: LeaseBudget::default(),
        not_after: BootMs::new(BOOT, 600_000),
        policy_epoch: 4,
        revocation_generation: 1,
        intent_sha256: [0; 32],
    };
    let grounding = Grounding {
        candidates: 1,
        observed: surface.clone(),
        topmost: Vec::new(),
        stability: StabilityEvidence::STABLE,
        text_proof: None,
        drag_cancel_proven: false,
        surface_generation: 11,
        policy_epoch: 4,
        physical_input: false,
        guard_healthy: true,
        a4_confirmed: None,
    };
    let mut samples = Vec::new();
    for _ in 0..200 {
        let mut actor = LeaseActor::activate(lease.clone(), BootMs::new(BOOT, 1)).unwrap();
        for step in 0..u64::from(lease.budget.actions.min(50)) {
            let action = PreparedAction {
                surface: surface.clone(),
                mechanism: Mechanism::Activate,
                event: Some(InputEvent::AxAction {
                    element_id: "ok".into(),
                    action: "AXPress".into(),
                }),
                effects: EffectSet::EMPTY.with(Effect::LocalUi),
                evidence: EffectEvidence::AppPack { id: "notes".into() },
                flow: None,
                host: HostClass::Ordinary,
                protected_surface: false,
            };
            let start = Instant::now();
            let permit = actor.permit(action, &grounding, BootMs::new(BOOT, 1_000 + step * 1_000));
            samples.push(start.elapsed());
            permit.unwrap();
        }
    }
    let p99 = percentile(&mut samples, 99);
    println!("permit p99 {p99:?} over {} decisions", samples.len());
    assert!(p99 <= Duration::from_micros(50), "{p99:?}");
}

/// Milliseconds the slowest of 95 in 100 comparisons may take. The product
/// target of 0.4 ms is for Apple Silicon and AVX2 desktops; a shared build
/// machine is held only to the measured browser build it replaced.
const BROWSER_BUILD: Duration = Duration::from_micros(1_270);
const PRODUCT_TARGET: Duration = Duration::from_micros(400);
const STILL_FRAME: Duration = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    PRODUCT_TARGET
} else {
    BROWSER_BUILD
};

fn four_k_p95(mut next: impl FnMut(&mut Vec<u8>, u64)) -> Duration {
    let (width, height) = (3840, 2160);
    let mut luma: Vec<u8> = (0..width * height).map(|i| (i % 251) as u8).collect();
    let chroma = vec![128u8; width * height / 2];
    let mut gate = DeltaGate::default();
    let planes = Planes::new((width, height), (&luma, width), (&chroma, width)).unwrap();
    gate.observe(&planes, None, &[], 0);
    gate.sent(&planes);
    let mut samples = Vec::new();
    for tick in 1..=300 {
        next(&mut luma, tick);
        let planes = Planes::new((width, height), (&luma, width), (&chroma, width)).unwrap();
        let start = Instant::now();
        std::hint::black_box(gate.observe(&planes, None, &[], tick * 16));
        samples.push(start.elapsed());
    }
    percentile(&mut samples, 95)
}

#[test]
#[ignore = "measures time; run it alone with --release"]
fn comparing_a_still_four_k_frame_is_faster_than_the_browser_build() {
    let p95 = four_k_p95(|_, _| {});
    println!("4K still frame p95 {p95:?}");
    assert!(p95 <= STILL_FRAME, "{p95:?}");
}

#[test]
#[ignore = "measures time; run it alone with --release"]
fn comparing_a_four_k_frame_with_noise_everywhere_is_bounded() {
    let p95 = four_k_p95(|luma, tick| {
        for value in luma.iter_mut().step_by(29) {
            *value ^= (tick & 1) as u8;
        }
    });
    println!("4K noisy frame p95 {p95:?}");
    assert!(p95 <= BROWSER_BUILD * 4, "{p95:?}");
}
