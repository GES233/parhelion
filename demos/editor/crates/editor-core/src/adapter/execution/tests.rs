use super::*;
use crate::adapter::{PortSpec, graph::Edit};
use parhelion_generic::pin_binding::Decision;
use runtime::Runtime;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Sample(PortType, i32);

impl Artifact for Sample {
    fn port_type(&self) -> PortType {
        self.0.clone()
    }
}

type Calls = Rc<RefCell<Vec<String>>>;

struct Probe(Calls);

impl Stage<Sample> for Probe {
    fn identity(&self) -> Identity {
        Identity {
            version: "1".into(),
            resources: BTreeMap::new(),
        }
    }
    fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
        if !node.params.is_empty() {
            return Err("unexpected parameters".into());
        }
        Ok(())
    }

    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Sample>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Sample>, String> {
        self.0.borrow_mut().push(node.id.clone());
        let mut value = inputs.values().map(|sample| sample.1).sum::<i32>();
        let mut kind = node.outputs[0].port_type.clone();
        match node.kind.as_str() {
            "double" => value *= 2,
            "increment" => value += 1,
            "cancel" => cancel.store(true, Ordering::Release),
            "fail" => return Err("broken".into()),
            "wrong" => kind = PortType::Score,
            "empty" => return Ok(BTreeMap::new()),
            _ => {}
        }
        Ok(BTreeMap::from([("out".into(), Sample(kind, value))]))
    }
}

fn registry(calls: &Calls) -> Registry<Sample> {
    let mut registry = Registry::new();
    for kind in [
        "read",
        "double",
        "increment",
        "mix",
        "cancel",
        "fail",
        "wrong",
        "empty",
    ] {
        registry.insert(kind.into(), Box::new(Probe(calls.clone())));
    }
    registry
}

fn edge(from: &str, to: &str, port: &str) -> DagEdge {
    DagEdge {
        from_stage: from.into(),
        from_port: "out".into(),
        to_stage: to.into(),
        to_port: port.into(),
    }
}

fn diamond() -> DagSpec {
    let input = |name: &str| PortSpec::required(name, PortType::PitchCurve);
    let node = |id: &str, kind: &str, inputs, output| StageNodeSpec {
        dependency: Some(Identity {
            version: "1".into(),
            resources: BTreeMap::new(),
        }),
        id: id.into(),
        kind: kind.into(),
        label: id.into(),
        inputs,
        outputs: vec![PortSpec::required("out", output)],
        params: Default::default(),
        supported_pins: vec![],
    };
    DagSpec {
        stages: vec![
            node(
                "source",
                "read",
                vec![PortSpec::score_input()],
                PortType::PitchCurve,
            ),
            node(
                "right",
                "increment",
                vec![input("in")],
                PortType::PitchCurve,
            ),
            node("left", "double", vec![input("in")], PortType::PitchCurve),
            node(
                "synth",
                "mix",
                vec![input("first"), input("second")],
                PortType::Waveform,
            ),
        ],
        edges: vec![
            edge("source", "right", "in"),
            edge("source", "left", "in"),
            edge("left", "synth", "first"),
            edge("right", "synth", "second"),
        ],
        terminal_stage: "synth".into(),
        terminal_port: "out".into(),
        seam: None,
    }
}

const SCORE: Sample = Sample(PortType::Score, 3);

#[test]
fn dependencies_are_target_local_and_checked_even_with_warm_cache() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let mut graph = diamond();
    let cancel = AtomicBool::new(false);
    let mut cache = Cache::new();
    assert!(
        graph
            .compile(Target::Terminal, &registry)
            .unwrap()
            .cached(&SCORE, &cancel, &mut cache)
            .output
            .is_ok()
    );
    calls.take();
    graph.stages[3]
        .dependency
        .as_mut()
        .unwrap()
        .resources
        .insert("voice".into(), "missing-content".into());
    assert!(
        graph
            .compile(Target::Terminal, &registry)
            .err()
            .unwrap()
            .contains("synth")
    );
    let analysis = graph
        .compile(Target::Output("left", "out"), &registry)
        .unwrap()
        .cached(&SCORE, &cancel, &mut cache);
    assert_eq!(analysis.output, Ok(curve(6)));
    assert!(calls.borrow().is_empty());
    graph.stages[0].dependency = None;
    assert!(
        graph
            .compile(Target::Output("left", "out"), &registry)
            .err()
            .unwrap()
            .contains("锁定")
    );
    assert!(calls.borrow().is_empty());
}

struct InstalledProbe {
    probe: Probe,
    installed: Rc<RefCell<Identity>>,
}

impl Stage<Sample> for InstalledProbe {
    fn identity(&self) -> Identity {
        self.installed.borrow().clone()
    }
    fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
        self.probe.validate(node)
    }
    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Sample>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Sample>, String> {
        self.probe.run(node, inputs, cancel)
    }
}

#[test]
fn changed_installation_rejects_old_plan_and_explicit_upgrade_keeps_pin_pending() {
    let calls = Calls::default();
    let mut registry = registry(&calls);
    let installed = Rc::new(RefCell::new(Probe(calls.clone()).identity()));
    registry.insert(
        "double".into(),
        Box::new(InstalledProbe {
            probe: Probe(calls.clone()),
            installed: installed.clone(),
        }),
    );
    let graph = diamond();
    let cancel = AtomicBool::new(false);
    let plan = graph.compile(Target::Terminal, &registry).unwrap();
    installed.borrow_mut().version = "2".into();
    let result = plan.execute(&SCORE, &cancel);
    assert!(matches!(result.output, Err(Failure::Invalid(_))));
    assert!(calls.borrow().is_empty());
    drop(plan);
    let mut runtime = Runtime::new(graph.instantiate().unwrap(), SCORE, registry);
    let address = ("left".into(), "out".into());
    runtime
        .attach(address.clone(), curve(6), curve(90))
        .unwrap();
    let mut node = graph.stages[2].clone();
    node.dependency = Some(installed.borrow().clone());
    runtime.commit(vec![Edit::Replace(node)]).unwrap();
    assert_eq!(runtime.review(&address), Ok(None));
    assert!(calls.borrow().is_empty());
    runtime.preview(&cancel).unwrap();
    assert_eq!(runtime.review(&address), Ok(None));
    assert_eq!(runtime.check(&address, &cancel), Ok(Decision::Accepted));
    assert_eq!(graph.stages[2].dependency.as_ref().unwrap().version, "1");
}

fn curve(number: i32) -> Sample {
    Sample(PortType::PitchCurve, number)
}

#[test]
fn raw_render_reviews_only_visited_outputs_even_with_warm_sibling_cache() {
    let cancel = AtomicBool::new(false);
    let mut session = Runtime::new(
        diamond().instantiate().unwrap(),
        SCORE,
        registry(&Calls::default()),
    );
    let left = ("left".into(), "out".into());
    let right = ("right".into(), "out".into());
    session.attach(left.clone(), curve(6), curve(99)).unwrap();
    session.attach(right.clone(), curve(4), curve(99)).unwrap();
    assert!(
        session
            .render_raw(Target::Terminal, &cancel)
            .unwrap()
            .output
            .is_ok()
    );
    assert_eq!(session.review(&right), Ok(Some(Decision::Accepted)));
    session.set_score(Sample(PortType::Score, 4));
    let run = session
        .render_raw(Target::Output("left", "out"), &cancel)
        .unwrap();
    assert_eq!(run.output, Ok(curve(8)));
    assert_eq!(session.review(&left), Ok(Some(Decision::NeedsRebind)));
    assert_eq!(session.review(&right), Ok(None));
}

#[test]
fn preview_short_circuits_but_only_raw_probe_can_confirm_or_reject() {
    let calls = Calls::default();
    let cancel = AtomicBool::new(false);
    let mut session = Runtime::new(diamond().instantiate().unwrap(), SCORE, registry(&calls));
    let address = ("left".into(), "out".into());
    session
        .attach(address.clone(), curve(6), curve(80))
        .unwrap();
    assert_eq!(session.check(&address, &cancel), Ok(Decision::Accepted));
    calls.take();
    let mut source = session.spec().stages[0].clone();
    source.kind = "mix".into();
    let (_, affected) = session
        .commit(vec![Edit::Replace(source)])
        .unwrap()
        .unwrap();
    assert_eq!(affected.len(), 4);
    assert_eq!(session.review(&address), Ok(None));
    assert!(calls.borrow().is_empty());
    let preview = session.preview(&cancel).unwrap();
    assert_eq!(preview.output, Ok(Sample(PortType::Waveform, 84)));
    assert_eq!(calls.take(), ["source", "right", "synth"]);
    assert_eq!(session.review(&address), Ok(None));
    for cold in [false, true] {
        if cold {
            session.clear_cache();
        }
        assert_eq!(session.check(&address, &cancel), Ok(Decision::Accepted));
        assert_eq!(calls.take().len(), if cold { 2 } else { 0 });
    }
    session.set_score(Sample(PortType::Score, 5));
    session.set_score(Sample(PortType::Score, 40));
    assert!(calls.borrow().is_empty());
    assert_eq!(session.review(&address), Ok(None));
    assert_eq!(
        session.preview(&cancel).unwrap().output,
        Ok(Sample(PortType::Waveform, 121))
    );
    assert_eq!(session.review(&address), Ok(None));
    for cold in [false, false, true] {
        if cold {
            session.clear_cache();
        }
        assert_eq!(session.check(&address, &cancel), Ok(Decision::NeedsRebind));
        assert!(session.preview(&cancel).is_err());
    }
    session.set_score(SCORE);
    assert_eq!(session.check(&address, &cancel), Ok(Decision::Accepted));
    assert!(session.detach(&address));
    assert_eq!(
        session.preview(&cancel).unwrap().output,
        Ok(Sample(PortType::Waveform, 10))
    );
}

#[test]
fn failed_probe_stays_pending_and_does_not_publish_cache_or_touch_sibling() {
    let calls = Calls::default();
    let cancel = AtomicBool::new(false);
    let mut session = Runtime::new(diamond().instantiate().unwrap(), SCORE, registry(&calls));
    let left = ("left".into(), "out".into());
    let right = ("right".into(), "out".into());
    for (address, value) in [(&left, 6), (&right, 4)] {
        session
            .attach(address.clone(), curve(value), curve(11))
            .unwrap();
        assert_eq!(session.check(address, &cancel), Ok(Decision::Accepted));
    }
    let mut broken = session.spec().stages[2].clone();
    broken.kind = "fail".into();
    session
        .commit(vec![Edit::Replace(broken)])
        .unwrap()
        .unwrap();
    assert_eq!(session.review(&right), Ok(Some(Decision::Accepted)));
    session.clear_cache();
    calls.take();
    assert_eq!(
        session.preview(&cancel).unwrap().output,
        Ok(Sample(PortType::Waveform, 22))
    );
    assert_eq!(calls.take(), ["synth"]);
    for _ in 0..2 {
        assert!(matches!(
            session.check(&left, &cancel),
            Err(Failure::Invalid(_))
        ));
        assert_eq!(calls.take(), ["source", "left"]);
        assert_eq!(session.review(&left), Ok(None));
    }
    assert!(session.preview(&cancel).unwrap().invoked.is_empty());
    session.detach(&right);
    assert_eq!(
        session.preview(&cancel).unwrap().output,
        Ok(Sample(PortType::Waveform, 15))
    );
    assert_eq!(calls.take(), ["source", "right", "synth"]);
}

#[test]
fn cached_node_requires_matching_version_resources_config_and_inputs() {
    let node = diamond().stages.remove(0);
    let identity = Probe(Calls::default()).identity();
    let entry = Entry {
        context: None,
        node: node.clone(),
        identity: identity.clone(),
        inputs: BTreeMap::from([("score".into(), SCORE)]),
        inner_outputs: BTreeMap::new(),
        outputs: BTreeMap::new(),
        intervention_key: String::new(),
    };
    let inputs = BTreeMap::from([("score", &SCORE)]);
    assert!(entry.matches(&node, &identity, &inputs));
    let mut changed = identity.clone();
    changed.version = "2".into();
    assert!(!entry.matches(&node, &changed, &inputs));
    changed = identity.clone();
    changed.resources.insert("voice".into(), "v2".into());
    assert!(!entry.matches(&node, &changed, &inputs));
    assert!(!entry.matches(&node, &identity, &BTreeMap::new()));
    let mut configured = node.clone();
    configured
        .params
        .insert("mode".into(), crate::adapter::ExtraValue::Bool(true));
    assert!(!entry.matches(&configured, &identity, &inputs));
}

#[test]
fn analysis_ignores_unavailable_synthesis_and_validates_only_selected_nodes() {
    let calls = Calls::default();
    let mut registry = registry(&calls);
    registry.remove("mix");
    let mut graph = diamond();
    let plan = graph
        .compile(Target::Output("left", "out"), &registry)
        .unwrap();
    let run = plan.execute(&SCORE, &AtomicBool::new(false));
    assert_eq!(run.output, Ok(Sample(PortType::PitchCurve, 6)));
    assert_eq!(*calls.borrow(), ["source", "left"]);
    assert!(graph.compile(Target::Terminal, &registry).is_err());
    assert!(
        graph
            .compile(Target::Output("left", "in"), &registry)
            .is_err()
    );
    graph.stages[0]
        .params
        .insert("bad".into(), crate::adapter::ExtraValue::Bool(true));
    assert!(
        graph
            .compile(Target::Output("left", "out"), &registry)
            .is_err()
    );
}

#[test]
fn deterministic_fanout_runs_once_per_request_and_rewiring_changes_output() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let cancel = AtomicBool::new(false);
    let mut spec = diamond();
    let expected = ["source", "left", "right", "synth"];
    for _ in 0..2 {
        let plan = spec.compile(Target::Terminal, &registry).unwrap();
        assert_eq!(plan.stages().collect::<Vec<_>>(), expected);
        let run = plan.execute(&SCORE, &cancel);
        assert_eq!(run.output, Ok(Sample(PortType::Waveform, 10)));
        assert_eq!(run.invoked, expected);
        assert_eq!(calls.take(), expected);
        spec.stages.reverse();
        spec.edges.reverse();
    }
    let mut graph = spec.instantiate().unwrap();
    graph
        .commit(vec![
            Edit::Disconnect(edge("right", "synth", "second")),
            Edit::Connect(edge("left", "synth", "second")),
        ])
        .unwrap()
        .unwrap();
    let run = graph
        .spec()
        .compile(Target::Terminal, &registry)
        .unwrap()
        .execute(&SCORE, &cancel);
    assert_eq!(run.output, Ok(Sample(PortType::Waveform, 12)));
    assert_eq!(calls.take(), ["source", "left", "synth"]);
}

#[test]
fn cancellation_and_bad_outputs_never_publish_partial_results() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let mut graph = diamond();
    let run = graph
        .compile(Target::Terminal, &registry)
        .unwrap()
        .execute(&SCORE, &AtomicBool::new(true));
    assert_eq!(run.output, Err(Failure::Cancelled));
    assert!(calls.borrow().is_empty());
    for kind in ["cancel", "fail", "wrong", "empty"] {
        graph.stages[2].kind = kind.into();
        let run = graph
            .compile(Target::Terminal, &registry)
            .unwrap()
            .execute(&SCORE, &AtomicBool::new(false));
        assert_eq!(run.invoked, ["source", "left"]);
        assert_eq!(calls.take(), run.invoked);
        match run.output.unwrap_err() {
            Failure::Cancelled => assert_eq!(kind, "cancel"),
            Failure::Invalid(reason) => assert!(kind != "cancel" && reason.contains("left")),
        }
    }
    graph.stages[2].kind = "double".into();
    graph.stages[3].kind = "cancel".into();
    let run = graph
        .compile(Target::Terminal, &registry)
        .unwrap()
        .execute(&SCORE, &AtomicBool::new(false));
    assert_eq!(run.output, Err(Failure::Cancelled));
    assert_eq!(calls.take().last().unwrap(), "synth");
}

#[test]
fn port_override_on_producer_output_short_circuits_and_leaves_raw_cache_clean() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let graph = diamond();
    let cancel = AtomicBool::new(false);
    let mut cache = Cache::new();
    let mut interventions = PortInterventions::new();
    interventions.insert(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("pin:test-offset", curve(40)),
    );
    let plan = graph
        .compile_intervened(Target::Terminal, &registry, interventions)
        .unwrap();
    assert!(!plan.stages().any(|id| id == "left"));
    let run = plan.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run.output, Ok(Sample(PortType::Waveform, 44)));
    assert_eq!(calls.take(), vec!["source", "right", "synth"]);
    assert!(!cache.contains_key("left"), "短路节点不应写入原始缓存");
    assert_eq!(
        run.port_outputs.get(&("left".to_owned(), "out".to_owned())),
        Some(&curve(40)),
        "端口产物表暴露覆盖后的生效端口值"
    );
    assert_eq!(
        run.port_outputs
            .get(&("right".to_owned(), "out".to_owned())),
        Some(&curve(4))
    );

    let plain = graph.compile(Target::Terminal, &registry).unwrap();
    let restored = plain.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(restored.output, Ok(Sample(PortType::Waveform, 10)));
}

#[test]
fn port_merge_reuses_cached_inner_and_memoizes_merge_result() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering as AOrdering};

    let calls = Calls::default();
    let registry = registry(&calls);
    let graph = diamond();
    let cancel = AtomicBool::new(false);
    let mut cache = Cache::new();
    graph
        .compile(Target::Terminal, &registry)
        .unwrap()
        .cached(&SCORE, &cancel, &mut cache);
    assert_eq!(calls.take(), vec!["source", "left", "right", "synth"]);

    let merge_calls = Arc::new(AtomicUsize::new(0));
    let make_plan = |offset: i32, counter: Arc<AtomicUsize>| {
        let mut interventions = PortInterventions::new();
        interventions.insert(
            ("left".to_owned(), "out".to_owned()),
            PortIntervention::merge(
                format!("offset:{offset}"),
                Arc::new(move |inner: &Sample| -> Result<Sample, String> {
                    counter.fetch_add(1, AOrdering::Relaxed);
                    Ok(Sample(PortType::PitchCurve, inner.1 + offset))
                }),
            ),
        );
        graph
            .compile_intervened(Target::Terminal, &registry, interventions)
            .unwrap()
    };

    let plan = make_plan(7, merge_calls.clone());
    let run = plan.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run.output, Ok(Sample(PortType::Waveform, 17)));
    assert_eq!(
        run.invoked,
        vec!["synth".to_owned()],
        "merge 作用于缓存 inner，只有消费合并值的下游重跑"
    );
    assert_eq!(calls.take(), vec!["synth"]);
    assert_eq!(merge_calls.load(AOrdering::Relaxed), 1);
    assert_eq!(
        run.port_outputs.get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 13)),
        "探针从端口产物表读到合并后的端口产物"
    );

    let run2 = plan.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run2.output, Ok(Sample(PortType::Waveform, 17)));
    assert!(run2.invoked.is_empty());
    assert_eq!(
        merge_calls.load(AOrdering::Relaxed),
        1,
        "同 key 命中合并缓存不重复合并"
    );

    let plan3 = make_plan(10, merge_calls.clone());
    let run3 = plan3.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run3.output, Ok(Sample(PortType::Waveform, 20)));
    assert_eq!(run3.invoked, vec!["synth".to_owned()]);
    assert_eq!(
        merge_calls.load(AOrdering::Relaxed),
        2,
        "merge key 改变只重跑 merge，不重跑 inner run"
    );
    assert_eq!(calls.take(), vec!["synth"]);
}

#[test]
fn port_intervention_rejects_bad_targets_keys_and_result_types_explicitly() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let graph = diamond();
    let cancel = AtomicBool::new(false);

    let wrong_target = PortInterventions::from(BTreeMap::from([(
        ("left".to_owned(), "missing".to_owned()),
        PortIntervention::override_value("k1", curve(5)),
    )]));
    assert!(
        graph
            .compile_intervened(Target::Terminal, &registry, wrong_target)
            .is_err()
    );

    let wrong_type = PortInterventions::from(BTreeMap::from([(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("k2", Sample(PortType::Score, 5)),
    )]));
    assert!(
        graph
            .compile_intervened(Target::Terminal, &registry, wrong_type)
            .is_err()
    );

    let empty_key = PortInterventions::from(BTreeMap::from([(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("", curve(5)),
    )]));
    assert!(
        graph
            .compile_intervened(Target::Terminal, &registry, empty_key)
            .is_err()
    );

    let mut merge_then_override = PortInterventions::new();
    merge_then_override.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "m1",
            std::sync::Arc::new(|inner: &Sample| Ok(Sample(PortType::PitchCurve, inner.1 + 1))),
        ),
    );
    merge_then_override.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("o2", curve(9)),
    );
    assert!(
        graph
            .compile_intervened(Target::Terminal, &registry, merge_then_override)
            .is_err(),
        "非首位 Override 冲突必须显式拒绝"
    );

    let mut double_override = PortInterventions::new();
    double_override.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("o1", curve(8)),
    );
    double_override.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("o2", curve(9)),
    );
    assert!(
        graph
            .compile_intervened(Target::Terminal, &registry, double_override)
            .is_err(),
        "重复 Override 冲突必须显式拒绝"
    );

    let mut merge_bad_type = PortInterventions::new();
    merge_bad_type.insert(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "bad-merge",
            std::sync::Arc::new(|_: &Sample| -> Result<Sample, String> {
                Ok(Sample(PortType::Score, 99))
            }),
        ),
    );
    let mut cache = Cache::new();
    let run = graph
        .compile_intervened(Target::Terminal, &registry, merge_bad_type)
        .unwrap()
        .cached(&SCORE, &cancel, &mut cache);
    assert!(matches!(run.output, Err(Failure::Invalid(_))));
    assert!(run.port_outputs.is_empty(), "失败执行不发布端口产物");
    assert!(
        run.inner_port_outputs.is_empty(),
        "失败执行不发布原始端口产物"
    );
    assert!(cache.is_empty(), "失败执行不写入缓存");
    assert!(!calls.borrow().contains(&"synth".to_string()));
}

#[test]
fn evaluate_port_reads_target_subgraph_without_running_terminal_synthesis() {
    let calls = Calls::default();
    let registry = registry(&calls);
    let graph = diamond();
    let mut cache = Cache::new();
    let mut interventions = PortInterventions::new();
    interventions.insert(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "probe-off",
            std::sync::Arc::new(|inner: &Sample| -> Result<Sample, String> {
                Ok(Sample(PortType::PitchCurve, inner.1 + 100))
            }),
        ),
    );
    let eval = graph
        .evaluate_port(
            ("left", "out"),
            &SCORE,
            &registry,
            interventions,
            &mut cache,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(eval.effective, Sample(PortType::PitchCurve, 106));
    assert_eq!(eval.inner, Some(Sample(PortType::PitchCurve, 6)));
    assert_eq!(eval.port_outputs.len(), 2);
    assert_eq!(eval.inner_port_outputs.len(), 2);
    assert_eq!(calls.take(), vec!["source", "left"]);

    // 纯 Override 短路时 inner 为 None，effective 为覆盖值且不重跑 left
    let mut over = PortInterventions::new();
    over.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::override_value("over-1", curve(50)),
    );
    over.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "merge-after-over",
            std::sync::Arc::new(|v: &Sample| Ok(Sample(PortType::PitchCurve, v.1 + 5))),
        ),
    );
    let short_eval = graph
        .evaluate_port(
            ("left", "out"),
            &SCORE,
            &registry,
            over,
            &mut cache,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(short_eval.effective, Sample(PortType::PitchCurve, 55));
    assert_eq!(short_eval.inner, None);
    assert!(calls.take().is_empty());
}

#[test]
fn ordered_multi_merge_stack_preserves_inner_and_reuses_cache() {
    use std::sync::Arc;

    let calls = Calls::default();
    let registry = registry(&calls);
    let graph = diamond();
    let cancel = AtomicBool::new(false);
    let mut cache = Cache::new();
    graph
        .compile(Target::Terminal, &registry)
        .unwrap()
        .cached(&SCORE, &cancel, &mut cache);
    assert_eq!(calls.take(), vec!["source", "left", "right", "synth"]);

    // (6 + 10) * 2 = 32
    let mut stack_ab = PortInterventions::new();
    stack_ab.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "add10",
            Arc::new(|v: &Sample| Ok(Sample(PortType::PitchCurve, v.1 + 10))),
        ),
    );
    stack_ab.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "mul2",
            Arc::new(|v: &Sample| Ok(Sample(PortType::PitchCurve, v.1 * 2))),
        ),
    );
    let plan_ab = graph
        .compile_intervened(Target::Terminal, &registry, stack_ab)
        .unwrap();
    let run_ab = plan_ab.cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run_ab.output, Ok(Sample(PortType::Waveform, 36)));
    assert_eq!(run_ab.invoked, vec!["synth".to_owned()]);
    assert_eq!(
        run_ab
            .inner_port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 6)),
        "inner 切面始终保留干预前原始产物"
    );
    assert_eq!(
        run_ab
            .port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 32)),
        "effective 切面为有序叠加结果"
    );

    // 命中 effective 缓存时也完整返回 inner 与 effective 双切面
    let run_ab_hit = plan_ab.cached(&SCORE, &cancel, &mut cache);
    assert!(run_ab_hit.invoked.is_empty());
    assert_eq!(
        run_ab_hit
            .inner_port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 6))
    );
    assert_eq!(
        run_ab_hit
            .port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 32))
    );

    // 调换顺序：(6 * 2) + 10 = 22，不同顺序命中不同 key、不重跑 left
    let mut stack_ba = PortInterventions::new();
    stack_ba.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "mul2",
            Arc::new(|v: &Sample| Ok(Sample(PortType::PitchCurve, v.1 * 2))),
        ),
    );
    stack_ba.push(
        ("left".to_owned(), "out".to_owned()),
        PortIntervention::merge(
            "add10",
            Arc::new(|v: &Sample| Ok(Sample(PortType::PitchCurve, v.1 + 10))),
        ),
    );
    let run_ba = graph
        .compile_intervened(Target::Terminal, &registry, stack_ba)
        .unwrap()
        .cached(&SCORE, &cancel, &mut cache);
    assert_eq!(run_ba.output, Ok(Sample(PortType::Waveform, 26)));
    assert_eq!(run_ba.invoked, vec!["synth".to_owned()]);
    assert_eq!(
        run_ba
            .inner_port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 6))
    );
    assert_eq!(
        run_ba
            .port_outputs
            .get(&("left".to_owned(), "out".to_owned())),
        Some(&Sample(PortType::PitchCurve, 22))
    );
}
