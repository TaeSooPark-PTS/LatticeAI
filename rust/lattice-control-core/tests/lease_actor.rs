use lattice_control_core::actor::PermitRefusal;
use lattice_control_core::lease::LeaseFault;
use lattice_control_core::physical::PhysicalYield;
use lattice_control_core::target::WindowAtPoint;
use lattice_control_core::*;
use lattice_harness_api::computer::{InputEvent, LogicalPoint, MouseButton};

const BOOT: [u8; 16] = [9; 16];

fn at(ms: u64) -> BootMs {
    BootMs::new(BOOT, ms)
}

fn process() -> ProcessIdentity {
    ProcessIdentity {
        pid: 7,
        started: 100,
        signature: "team.notes".into(),
    }
}

fn surface() -> SurfacePin {
    SurfacePin::Native {
        process: process(),
        window: 3,
        element: [5; 32],
    }
}

fn lease() -> ActionLease {
    ActionLease {
        id: "lease".into(),
        principal: "me".into(),
        workspace: "personal".into(),
        session: "s".into(),
        targets: vec![TargetPin {
            app: "Notes".into(),
            process: process(),
            window: Some(3),
            origins: Vec::new(),
            documents: Vec::new(),
        }],
        flows: vec![FlowEdgeV2 {
            from: DataSource::UserDirect,
            to: SinkKind::Search,
        }],
        mechanisms: [
            Mechanism::Activate,
            Mechanism::CoordinateClick,
            Mechanism::SetText,
            Mechanism::Drag,
            Mechanism::KeyChord,
        ]
        .into_iter()
        .collect(),
        effects: EffectSet::EMPTY
            .with(Effect::LocalUi)
            .with(Effect::Search)
            .with(Effect::Send),
        budget: LeaseBudget::default(),
        not_after: at(600_000),
        policy_epoch: 4,
        revocation_generation: 1,
        intent_sha256: [0; 32],
    }
}

fn press() -> PreparedAction {
    PreparedAction {
        surface: surface(),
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
    }
}

fn typed(text: &str) -> PreparedAction {
    PreparedAction {
        mechanism: Mechanism::SetText,
        event: Some(InputEvent::Type { text: text.into() }),
        effects: EffectSet::EMPTY.with(Effect::Search),
        flow: Some(FlowEdgeV2 {
            from: DataSource::UserDirect,
            to: SinkKind::Search,
        }),
        ..press()
    }
}

fn grounding() -> Grounding {
    Grounding {
        candidates: 1,
        observed: surface(),
        topmost: Vec::new(),
        stability: StabilityEvidence::STABLE,
        text_proof: Some(TextSinkProof {
            element: [5; 32],
            value_settable: true,
            readback_matches: true,
            secure: false,
            submits_while_typing: false,
        }),
        drag_cancel_proven: false,
        surface_generation: 11,
        policy_epoch: 4,
        physical_input: false,
        guard_healthy: true,
        a4_confirmed: None,
    }
}

fn live(ms: u64) -> LiveState {
    LiveState {
        now: at(ms),
        surface_generation: 11,
        policy_epoch: 4,
    }
}

#[derive(Default)]
struct Hand(Vec<InputEvent>);

impl Actuator for Hand {
    type Error = String;
    fn actuate(&mut self, event: &InputEvent, allowed: &dyn Fn() -> bool) -> Result<(), String> {
        if !allowed() {
            return Err("stopped".into());
        }
        self.0.push(event.clone());
        Ok(())
    }
}

fn actor() -> LeaseActor {
    LeaseActor::activate(lease(), at(0)).unwrap()
}

#[test]
fn a_grounded_press_is_performed_once_and_costs_one_action() {
    let mut actor = actor();
    let mut hand = Hand::default();
    let (permit, grade) = actor.permit(press(), &grounding(), at(1)).unwrap();
    assert_eq!(grade, ActionGrade::A2);
    assert_eq!(
        actor.permit(press(), &grounding(), at(2)).unwrap_err(),
        PermitRefusal::Busy
    );
    let digest = *permit.action_digest();
    assert_eq!(dispatch(permit, &live(2), &mut hand), Ok(digest));
    assert_eq!(hand.0.len(), 1);
    assert_eq!(actor.snapshot(at(2)).actions_left, 199);
}

#[test]
fn a_dropped_or_refused_permit_gives_its_action_back() {
    let mut actor = actor();
    let mut hand = Hand::default();
    drop(actor.permit(press(), &grounding(), at(1)).unwrap());
    let refusals: [(LiveState, DispatchRefusal<String>); 4] = [
        (live(251), DispatchRefusal::Expired),
        (
            LiveState {
                now: BootMs::new([1; 16], 2),
                ..live(2)
            },
            DispatchRefusal::Expired,
        ),
        (
            LiveState {
                surface_generation: 12,
                ..live(2)
            },
            DispatchRefusal::SurfaceChanged,
        ),
        (
            LiveState {
                policy_epoch: 5,
                ..live(2)
            },
            DispatchRefusal::PolicyChanged,
        ),
    ];
    for (index, (state, expected)) in refusals.into_iter().enumerate() {
        let issued = 2_000 * (index as u64 + 1);
        let (permit, _) = actor.permit(press(), &grounding(), at(issued)).unwrap();
        let state = LiveState {
            now: BootMs {
                ms: state.now.ms + issued,
                ..state.now
            },
            ..state
        };
        assert_eq!(dispatch(permit, &state, &mut hand).unwrap_err(), expected);
    }
    assert!(hand.0.is_empty());
    assert_eq!(actor.snapshot(at(9_000)).actions_left, 200);
}

#[test]
fn a_physical_event_voids_an_open_permit_and_the_whole_lease() {
    let mut actor = actor();
    let mut hand = Hand::default();
    let person = PhysicalYield::new(actor.stop_handle(), 77);
    let (permit, _) = actor.permit(press(), &grounding(), at(1)).unwrap();
    assert!(!person.observe(77, at(1)));
    assert!(person.observe(0, at(2)));
    assert!(person.is_active(at(100), 200));
    assert_eq!(
        dispatch(permit, &live(3), &mut hand).unwrap_err(),
        DispatchRefusal::Aborted
    );
    assert_eq!(
        actor.permit(press(), &grounding(), at(4)).unwrap_err(),
        PermitRefusal::Revoked
    );
    assert!(hand.0.is_empty());
    assert!(!actor.snapshot(at(4)).active);
}

#[test]
fn an_actuator_is_told_to_stop_in_the_middle_of_a_gesture() {
    struct Slow(StopHandle, u32);
    impl Actuator for Slow {
        type Error = ();
        fn actuate(&mut self, _: &InputEvent, allowed: &dyn Fn() -> bool) -> Result<(), ()> {
            while allowed() {
                self.1 += 1;
                if self.1 == 3 {
                    self.0.stop();
                }
            }
            Err(())
        }
    }
    let mut actor = actor();
    let mut slow = Slow(actor.stop_handle(), 0);
    let (permit, _) = actor.permit(press(), &grounding(), at(1)).unwrap();
    assert_eq!(
        dispatch(permit, &live(2), &mut slow),
        Err(DispatchRefusal::Actuator(()))
    );
    assert_eq!(slow.1, 3);
}

fn refused(change: impl FnOnce(&mut PreparedAction, &mut Grounding)) -> Predicate {
    let (mut action, mut seen) = (press(), grounding());
    change(&mut action, &mut seen);
    match actor().permit(action, &seen, at(1)) {
        Err(PermitRefusal::Predicate(predicate)) => predicate,
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_condition_refuses_on_its_own() {
    assert_eq!(
        refused(|_, g| g.observed = SurfacePin::Native {
            process: ProcessIdentity {
                started: 101,
                ..process()
            },
            window: 3,
            element: [5; 32]
        }),
        Predicate::ProcessIdentity
    );
    assert_eq!(
        refused(|_, g| g.observed = SurfacePin::Native {
            process: process(),
            window: 4,
            element: [5; 32]
        }),
        Predicate::WindowIdentity
    );
    let click = InputEvent::Click {
        at: LogicalPoint { x: 1.0, y: 1.0 },
        button: MouseButton::Left,
        count: 1,
    };
    assert_eq!(
        refused(|a, _| {
            a.mechanism = Mechanism::CoordinateClick;
            a.event = Some(click.clone());
        }),
        Predicate::TopmostWindowAtPoint
    );
    assert_eq!(
        refused(|a, g| {
            a.surface = SurfacePin::Ide {
                adapter: "x".into(),
                document: "secret".into(),
                revision: 1,
                workspace_trusted: true,
            };
            g.observed = a.surface.clone();
        }),
        Predicate::OriginAllowed
    );
    assert_eq!(
        refused(|a, _| a.mechanism = Mechanism::SetText),
        Predicate::MechanismAllowed
    );
    assert_eq!(
        refused(|a, _| a.effects = EffectSet::EMPTY.with(Effect::Delete)),
        Predicate::EffectAuthorized
    );
    assert_eq!(
        refused(|a, _| {
            *a = typed("x");
            a.flow = Some(FlowEdgeV2 {
                from: DataSource::ScreenRegion { window: 3 },
                to: SinkKind::Search,
            });
        }),
        Predicate::FlowAuthorized
    );
    assert_eq!(
        refused(|a, g| {
            *a = typed("x");
            g.text_proof = None;
        }),
        Predicate::SinkAuthorized
    );
    assert_eq!(refused(|a, _| *a = typed("x\n")), Predicate::SinkAuthorized);
    assert_eq!(
        refused(|a, _| a.effects = EffectSet::EMPTY.with(Effect::Send)),
        Predicate::GradeAllowed
    );
    assert_eq!(
        refused(|a, _| a.protected_surface = true),
        Predicate::GradeAllowed
    );
    assert_eq!(refused(|_, g| g.policy_epoch = 5), Predicate::Epochs);
    assert_eq!(refused(|_, g| g.candidates = 2), Predicate::UniqueGrounding);
    assert_eq!(
        refused(|_, g| g.stability.hit_target_stable = false),
        Predicate::Stability
    );
    assert_eq!(
        refused(|_, g| g.physical_input = true),
        Predicate::PhysicalInputAbsent
    );
    assert_eq!(
        refused(|_, g| g.guard_healthy = false),
        Predicate::GuardHealthy
    );
}

#[test]
fn a_drag_needs_proof_that_escape_cancels_it() {
    let drag = PreparedAction {
        mechanism: Mechanism::Drag,
        event: Some(InputEvent::Drag {
            from: LogicalPoint { x: 1.0, y: 1.0 },
            to: LogicalPoint { x: 9.0, y: 9.0 },
        }),
        ..press()
    };
    let hit = |x, y| WindowAtPoint {
        at: LogicalPoint { x, y },
        process: process(),
        window: 3,
    };
    let mut seen = Grounding {
        topmost: vec![hit(1.0, 1.0), hit(9.0, 9.0)],
        ..grounding()
    };
    assert_eq!(
        actor().permit(drag.clone(), &seen, at(1)).unwrap_err(),
        PermitRefusal::Predicate(Predicate::MechanismAllowed)
    );
    seen.drag_cancel_proven = true;
    assert!(actor().permit(drag, &seen, at(1)).is_ok());
}

#[test]
fn a_confirmation_covers_one_exact_action_only() {
    let send = PreparedAction {
        effects: EffectSet::EMPTY.with(Effect::Send),
        ..press()
    };
    let mut seen = grounding();
    seen.a4_confirmed = Some(press().digest().unwrap());
    assert!(actor().permit(send.clone(), &seen, at(1)).is_err());
    seen.a4_confirmed = Some(send.digest().unwrap());
    let (_permit, grade) = actor().permit(send, &seen, at(1)).unwrap();
    assert_eq!(grade, ActionGrade::A4);
}

#[test]
fn rate_text_idle_time_and_expiry_end_the_lease() {
    let mut actor = actor();
    let mut hand = Hand::default();
    let mut act = |actor: &mut LeaseActor, action, ms| {
        let (permit, _) = actor.permit(action, &grounding(), at(ms))?;
        dispatch(permit, &live(ms), &mut hand).unwrap();
        Ok::<_, PermitRefusal>(())
    };
    for ms in 1..=4 {
        act(&mut actor, press(), ms).unwrap();
    }
    assert_eq!(act(&mut actor, press(), 5), Err(PermitRefusal::RateLimited));
    act(&mut actor, typed(&"a".repeat(1_999)), 1_100).unwrap();
    assert_eq!(
        act(&mut actor, typed("ab"), 1_200),
        Err(PermitRefusal::CharsExhausted)
    );
    assert_eq!(act(&mut actor, press(), 61_100), Err(PermitRefusal::Idle));
    assert_eq!(
        act(&mut actor, press(), 61_200),
        Err(PermitRefusal::Revoked)
    );
}

#[test]
fn a_lease_beyond_the_ceiling_or_from_another_boot_never_starts() {
    let start = |change: fn(&mut ActionLease)| {
        let mut lease = lease();
        change(&mut lease);
        LeaseActor::activate(lease, at(0)).map(|_| ())
    };
    assert_eq!(start(|_| ()), Ok(()));
    assert_eq!(
        start(|l| l.budget.actions = 201),
        Err(LeaseFault::BudgetAboveCeiling)
    );
    assert_eq!(
        start(|l| l.not_after.ms += 1),
        Err(LeaseFault::DeadlineBeyondTtl)
    );
    assert_eq!(
        start(|l| l.not_after.boot_id = [1; 16]),
        Err(LeaseFault::Expired)
    );
    assert_eq!(start(|l| l.targets.clear()), Err(LeaseFault::TargetCount));
    assert_eq!(
        start(|l| l.workspace = " ".into()),
        Err(LeaseFault::MissingIdentity)
    );
}
