use super::*;
use crate::adapter::{PortSpec, PortType};

fn template() -> DagSpec {
    DagSpec {
        stages: vec![
            StageNodeSpec {
                dependency: None,
                id: "pitch".into(),
                kind: "linear".into(),
                label: "Pitch".into(),
                params: Default::default(),
                supported_pins: vec![],
                inputs: vec![
                    PortSpec::score_input(),
                    PortSpec::optional("guide", PortType::PitchCurve),
                ],
                outputs: vec![PortSpec::required("curve", PortType::PitchCurve)],
            },
            StageNodeSpec {
                dependency: None,
                id: "voice".into(),
                kind: "synth".into(),
                label: "Voice".into(),
                params: Default::default(),
                supported_pins: vec![],
                inputs: vec![PortSpec::required("f0", PortType::PitchCurve)],
                outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
            },
        ],
        edges: vec![DagEdge {
            from_stage: "pitch".into(),
            from_port: "curve".into(),
            to_stage: "voice".into(),
            to_port: "f0".into(),
        }],
        terminal_stage: "voice".into(),
        terminal_port: "pcm".into(),
        seam: None,
    }
}

fn tension(value: Option<ExtraValue>) -> Edit {
    Edit::Parameter {
        stage: "pitch".into(),
        key: "tension".into(),
        value,
    }
}

#[test]
fn replace_rewire_and_replay_one_batch_without_mutating_siblings() {
    let original = template();
    let mut lead = original.instantiate().unwrap();
    let harmony = original.instantiate().unwrap();
    let mut predictor = original.stages[0].clone();
    predictor.kind = "neural".into();
    predictor.outputs[0].name = "prediction".into();
    let edge = original.edges[0].clone();
    let changes = lead
        .commit(vec![
            Edit::Disconnect(edge.clone()),
            Edit::Replace(predictor),
            tension(Some(ExtraValue::Float(0.25))),
            Edit::Connect(DagEdge {
                from_port: "prediction".into(),
                ..edge
            }),
        ])
        .unwrap()
        .unwrap();
    assert_eq!(changes.edits().len(), 4);
    assert_eq!(lead.spec().stages[0].id, "pitch");
    assert_eq!(lead.spec().stages[0].kind, "neural");
    assert_eq!(
        lead.spec().stages[0].params["tension"],
        ExtraValue::Float(0.25)
    );
    let mut restored = original.instantiate().unwrap();
    changes.replay(&mut restored).unwrap();
    assert_eq!(restored.spec(), lead.spec());
    assert!(changes.replay(&mut restored).is_err());
    assert_eq!(restored.spec(), lead.spec());
    assert_eq!(harmony.spec(), &original);
    assert_eq!(original, template());
}

#[test]
fn insert_same_kind_twice_then_remove_old_terminal_with_its_edges() {
    let original = template();
    let mut graph = original.instantiate().unwrap();
    let mut second = original.stages[1].clone();
    second.id = "second".into();
    let edge = DagEdge {
        to_stage: second.id.clone(),
        ..original.edges[0].clone()
    };
    graph
        .commit(vec![Edit::Add(second), Edit::Connect(edge.clone())])
        .unwrap()
        .unwrap();
    let first = original.edges[0].clone();
    assert!(
        graph
            .commit(vec![Edit::Disconnect(first.clone()), Edit::Connect(first)])
            .unwrap()
            .is_none()
    );
    graph
        .commit(vec![
            Edit::Remove("voice".into()),
            Edit::Terminal {
                stage: "second".into(),
                port: "pcm".into(),
            },
        ])
        .unwrap()
        .unwrap();
    assert_eq!(graph.spec().edges, vec![edge]);
    assert_eq!(graph.spec().terminal_stage, "second");
}

#[test]
fn empty_and_cancelled_batches_emit_nothing() {
    let mut graph = template().instantiate().unwrap();
    assert!(graph.commit(vec![]).unwrap().is_none());
    assert!(
        graph
            .commit(vec![tension(Some(ExtraValue::Float(0.5))), tension(None)])
            .unwrap()
            .is_none()
    );
    assert_eq!(graph.spec(), &template());
}

#[test]
fn invalid_edits_and_invalid_final_graphs_roll_back_the_whole_batch() {
    let original = template();
    let mut graph = original.instantiate().unwrap();
    let edge = original.edges[0].clone();
    let mut duplicate = original.stages[1].clone();
    duplicate.inputs.push(duplicate.inputs[0].clone());
    for (edit, location) in [
        (Edit::Remove("missing".into()), "missing"),
        (Edit::Add(original.stages[0].clone()), "pitch"),
        (Edit::Replace(duplicate), "voice.f0"),
        (Edit::Disconnect(edge.clone()), "voice.f0"),
        (Edit::Connect(edge.clone()), "voice.f0"),
        (
            Edit::Connect(DagEdge {
                to_stage: "pitch".into(),
                to_port: "guide".into(),
                ..edge.clone()
            }),
            "pitch",
        ),
        (
            Edit::Connect(DagEdge {
                from_port: "missing".into(),
                ..edge
            }),
            "missing",
        ),
        (
            Edit::Terminal {
                stage: "pitch".into(),
                port: "curve".into(),
            },
            "pitch.curve",
        ),
        (tension(Some(ExtraValue::Float(f64::NAN))), "pitch.tension"),
    ] {
        let error = graph
            .commit(vec![tension(Some(ExtraValue::Float(0.3))), edit])
            .unwrap_err();
        assert!(error.contains(location), "{error}");
        assert_eq!(graph.spec(), &original);
    }
}
