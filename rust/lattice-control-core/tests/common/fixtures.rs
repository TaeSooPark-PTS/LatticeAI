use super::*;

pub const BOOT: [u8; 16] = [9; 16];

pub fn at(ms: u64) -> BootMs {
    BootMs::new(BOOT, ms)
}

pub fn process() -> ProcessIdentity {
    ProcessIdentity {
        pid: 7,
        started: 100,
        signature: "team.notes".into(),
    }
}

pub fn surface() -> SurfacePin {
    SurfacePin::Native {
        process: process(),
        window: 3,
        element: [5; 32],
    }
}

pub fn lease() -> ActionLease {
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

pub fn press() -> PreparedAction {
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

pub fn grounding() -> Grounding {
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

pub fn live(ms: u64) -> LiveState {
    LiveState {
        now: at(ms),
        surface_generation: 11,
        policy_epoch: 4,
    }
}
