//! `present_alert` from an admitted event to the exact core commands.
use motive_show_control::{
    actions::*,
    alerts::{AlertDefinition, AlertKind},
    model::{Error, Event, Payload, Scalar},
    runtime::*,
};
use std::collections::{BTreeMap, BTreeSet};

fn snapshot() -> ProductionSnapshot {
    ProductionSnapshot {
        pid: 9,
        revision: 4,
        active_scene: "scene-1".into(),
        sources: BTreeMap::from([("alert".into(), SourceReadiness::Ready)]),
        source_kinds: BTreeMap::from([("alert".into(), SourceKind::Alert)]),
        alert_definitions: BTreeMap::from([(
            "alert".into(),
            AlertDefinition {
                kind: AlertKind::Alert,
                title: "Vista previa".into(),
                subtitle: String::new(),
                width: 640,
                height: 160,
                background: 0,
                accent: 1,
                color: 2,
                opacity: 1.,
                duration_ms: 5000,
            },
        )]),
        layers: BTreeMap::from([(
            "layer-1".into(),
            LayerBinding {
                scene_id: "scene-1".into(),
                source_id: "alert".into(),
            },
        )]),
        ..ProductionSnapshot::default()
    }
}
fn slide() -> Animation {
    Animation {
        kind: AnimationKind::SlideIn,
        easing: Easing::EaseOut,
        duration_ms: 400,
        distance: 200.,
        scale_from: 0.8,
    }
}
fn config(minimum: i64) -> Config {
    Config {
        schema_version: 1,
        rules: vec![Rule {
            id: "social-bits".into(),
            enabled: true,
            event_kind: "motive.custom_event".into(),
            priority: 5,
            conditions: vec![
                Condition::Equals {
                    field: "name".into(),
                    value: Scalar::String("connect.bits".into()),
                },
                Condition::Numeric {
                    field: "amount".into(),
                    comparison: Comparison::GreaterEqual,
                    value: minimum,
                },
            ],
            actions: vec![Action::PresentAlert {
                source_id: "alert".into(),
                title: "{viewer}: {amount} Bits".into(),
                subtitle: "{message}".into(),
                animation: None,
            }],
            cooldown_ms: 0,
            debounce_ms: 0,
            timeout_ms: 5000,
            busy_policy: BusyPolicy::Reject,
            failure_policy: FailurePolicy::Stop,
        }],
        variables: BTreeMap::new(),
        queue_capacity: 8,
        rate_limit: 10,
        rate_window_ms: 1000,
        max_actions_per_event: 8,
    }
}
fn event(id: &str, amount: i64, simulated: bool) -> Event {
    Event {
        schema_version: 1,
        id: id.into(),
        origin: "motive.connect".into(),
        timestamp_ms: 1,
        correlation_id: id.into(),
        external_id: None,
        simulated,
        payload: Payload::CustomEvent {
            name: "connect.bits".into(),
            fields: BTreeMap::from([
                ("viewer".into(), Scalar::String("{message}".into())),
                ("amount".into(), Scalar::Int(amount)),
                ("message".into(), Scalar::String("hola\nmundo".into())),
            ]),
        },
    }
}
fn trust(live_simulation: bool) -> Trust {
    let origin = BTreeSet::from(["motive.connect".to_owned()]);
    Trust {
        authorized_origins: origin.clone(),
        live_simulation_origins: if live_simulation {
            origin
        } else {
            BTreeSet::new()
        },
        ..Trust::default()
    }
}
#[derive(Default)]
struct Live(Vec<PreparedAction>);
impl Backend for Live {
    fn snapshot(&self) -> ProductionSnapshot {
        snapshot()
    }
    fn simulated(&self) -> bool {
        false
    }
    fn dispatch(&mut self, action: &PreparedAction, _: &str) -> DispatchOutcome {
        self.0.push(action.clone());
        DispatchOutcome::Completed
    }
    fn poll(&mut self, _: &str) -> Completion {
        Completion::Unknown
    }
    fn request_cancel(&mut self, _: &str) -> Result<(), Error> {
        Ok(())
    }
}

#[test]
fn text_and_trigger_are_one_prepared_action() {
    let action = Action::PresentAlert {
        source_id: "alert".into(),
        title: "Ana".into(),
        subtitle: "".into(),
        animation: Some(slide()),
    };
    let prepared = prepare(&action, &snapshot(), Some(snapshot().version())).unwrap();
    assert!(matches!(
        &prepared.commands[..],
        [
            CoreCommand::UpdateOverlay { source_id, definition: CoreTextDefinition::Widget { widget } },
            CoreCommand::TriggerAnimatedWidget { layer_id, scene_id, .. },
        ] if source_id == "alert" && widget.title == "Ana" && widget.duration_ms == 5000
            && layer_id == "layer-1" && scene_id == "scene-1"
    ));
    let code = |change: fn(&mut ProductionSnapshot)| {
        let mut s = snapshot();
        change(&mut s);
        prepare(&action, &s, None).unwrap_err().code
    };
    assert_eq!(code(|s| s.active_scene = "other".into()), "ALERT_NOT_ON_SCENE");
    assert_eq!(code(|s| s.transition_active = true), "PRODUCTION_BUSY");
    assert_eq!(code(|s| s.alert_definitions.clear()), "INVALID_OVERLAY_ACTION");
    assert_eq!(
        code(|s| {
            let layer = s.layers["layer-1"].clone();
            s.layers.insert("layer-2".into(), layer);
        }),
        "SHARED_WIDGET_SOURCE"
    );
}

#[test]
fn a_live_job_carries_final_text_even_when_a_viewer_types_a_token() {
    let mut runtime = Runtime::new(config(0), ManualClock::default()).unwrap();
    let mut backend = Live::default();
    runtime
        .submit(event("e1", 100, false), &trust(false), &snapshot())
        .unwrap();
    runtime.tick(&mut backend);
    assert_eq!(runtime.jobs[0].state, JobState::Completed);
    assert!(matches!(&backend.0[0].action, Action::PresentAlert { title, subtitle, .. }
        if title == "{message}: 100 Bits" && subtitle == "hola mundo"));
}

#[test]
fn simulated_events_need_explicit_authority_on_a_live_backend() {
    for (allowed, state) in [(false, JobState::Rejected), (true, JobState::Completed)] {
        let mut runtime = Runtime::new(config(0), ManualClock::default()).unwrap();
        let mut backend = Live::default();
        runtime
            .submit(event("e1", 100, true), &trust(allowed), &snapshot())
            .unwrap();
        runtime.tick(&mut backend);
        assert_eq!(runtime.jobs[0].state, state);
        assert_eq!(backend.0.len(), usize::from(allowed));
    }
}

#[test]
fn wants_reads_conditions_without_admitting_anything() {
    let runtime = Runtime::new(config(100), ManualClock::default()).unwrap();
    assert!(runtime.wants(&event("a", 100, false), &trust(false), &snapshot()));
    assert!(!runtime.wants(&event("b", 99, false), &trust(false), &snapshot()));
    assert!(runtime.jobs.is_empty() && runtime.decisions.is_empty());
}

#[test]
fn a_rule_with_an_unknown_token_is_refused_when_configured() {
    let mut bad = config(0);
    bad.rules[0].actions = vec![Action::PresentAlert {
        source_id: "alert".into(),
        title: "{password}".into(),
        subtitle: "".into(),
        animation: None,
    }];
    assert_eq!(bad.validate().unwrap_err().code, "INVALID_ALERT_TEMPLATE");
}
