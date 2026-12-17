mod common;

use std::{cell::RefCell, collections::BTreeSet};

use common::svs::{bool_json, bool_value, pin_note};
use common::{
    arguments, array, load_suite, object, replay_suite_with_id, required, string, tag, tagged,
    version,
};
use parhelion::{
    generic::{
        artifact::Candidate,
        cascade::{Cascade, run_cascade, run_cascade_graph},
        check_pipeline::{CheckPipeline, PipelineOutcome, run_check_pipeline},
        content_cache::{
            BlobRef, CachePolicy, CacheState, DehydratedOutcome, KvStore, MetaEntry, StepKey,
            cached_run,
        },
        dependency_graph::{DependencyGraph, stage_chain},
        protocol::{BoundIntent, CheckResult, bind, check, execute_all},
        repatch::{RepatchBatch, RepatchPolicy, plan_replacements, replace_items},
        stage_graph::{StageOutcome, StageSpec},
    },
    instances::{
        body_model::{
            self, AllocatedImpl, AllocatedState, Body, BodyDependencyView, ExplicitImpl,
            ExplicitState, Failure,
        },
        computation_examples::{body_host, body_view, graph as example_graph, score_view},
        score_adapter::{ScoreDependencyView, State as ScoreState, Target as ScoreTarget},
    },
    pin::ScoreRegionV1,
};
use serde_json::{Value, json};

// ============================================================
// 共享编码：bool、Verified、StageOutcome、Candidate
// ============================================================

fn verified_json(value: u64) -> Value {
    json!({"value": value})
}

fn stage_outcome_json(outcome: &StageOutcome<u64, String>) -> Value {
    match outcome {
        Ok(verified) => json!({"ok": verified_json(verified.value)}),
        Err(issues) => json!({"error": issues}),
    }
}

fn result_json<T>(result: &Result<T, Vec<String>>, encode: impl Fn(&T) -> Value) -> Value {
    match result {
        Ok(value) => json!({"ok": encode(value)}),
        Err(issues) => json!({"error": issues}),
    }
}

fn candidate(value: &Value) -> Result<Candidate<u64, String>, String> {
    let fields = object(value)?;
    Ok(Candidate {
        value: version(required(fields, "value")?)?,
        issues: array(required(fields, "issues")?)?
            .iter()
            .map(string)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

// ============================================================
// 管线、批量重签与级联测试夹具
// ============================================================

fn pipeline_of(name: &str) -> CheckPipeline<u64, u64, String, String> {
    match name {
        "static" => CheckPipeline::new(
            || vec!["s1".to_owned(), "s2".to_owned()],
            || Err("resolve".to_owned()),
            |n: &u64| Ok(*n + 1),
            |error: &String| format!("lower:{error}"),
            || vec!["identity".to_owned()],
            |_| Vec::new(),
        ),
        "resolve" => CheckPipeline::new(
            Vec::new,
            || Err("resolve".to_owned()),
            |n: &u64| Ok(*n + 1),
            |error: &String| format!("lower:{error}"),
            || vec!["identity".to_owned()],
            |_| Vec::new(),
        ),
        "lower" => CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |_: &u64| Err("bad".to_owned()),
            |error: &String| format!("lower:{error}"),
            || vec!["i1".to_owned(), "i2".to_owned()],
            |_| vec!["model".to_owned()],
        ),
        "model" => CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |n: &u64| Ok(*n + 1),
            |error: &String| format!("lower:{error}"),
            || vec!["i1".to_owned(), "i2".to_owned()],
            |_| vec!["m".to_owned(), "m".to_owned()],
        ),
        _ => CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |n: &u64| Ok(*n + 1),
            |error: &String| format!("lower:{error}"),
            Vec::new,
            |_| Vec::new(),
        ),
    }
}

fn pipeline_outcome_json(outcome: &PipelineOutcome<u64, String>) -> Value {
    match outcome {
        PipelineOutcome::Passed(value) => tag(
            "NeumeCore.Generic.PipelineOutcome.passed",
            vec![json!(value)],
        ),
        PipelineOutcome::Failed(issues) => tag(
            "NeumeCore.Generic.PipelineOutcome.failed",
            vec![json!(issues)],
        ),
    }
}

type ReplacePolicy = RepatchPolicy<u64, u64, u64, u64, (u64, bool), String>;

fn replace_policy() -> ReplacePolicy {
    RepatchPolicy::new(
        |input: &u64| {
            if *input == 0 {
                Err("zero".to_owned())
            } else {
                Ok(*input + 10)
            }
        },
        |input: &u64| *input,
        |candidate: &u64| *candidate,
        |input: &u64, _candidate: &u64| (*input, true),
        |input: &u64, _error: &String| (*input, false),
    )
}

fn plan_json(batch: &RepatchBatch<u64, u64, (u64, bool)>) -> Value {
    json!({
        "discards": batch.discards,
        "attaches": batch.attaches,
        "reports": batch.reports.iter().map(|(input, ok)| {
            json!([input, bool_json(*ok)])
        }).collect::<Vec<_>>(),
    })
}

type Packet = (u64, Vec<String>);

fn cascade_of(name: &str) -> Cascade<Packet, String> {
    let base = || {
        Cascade::new(
            || Ok((2, Vec::new())),
            |packet: &Packet| (packet.0 + 1, packet.1.clone()),
            |packet: &Packet| Ok((packet.0 * 2, packet.1.clone())),
            |_prepared: &Packet, result: &Packet| result.clone(),
            |packet: &Packet, error: &String| {
                let mut issues = packet.1.clone();
                issues.push(error.clone());
                (packet.0, issues)
            },
            |packet: &Packet| packet.clone(),
        )
    };
    match name {
        "secondFail" => {
            let _ = base;
            Cascade::new(
                || Ok((2, Vec::new())),
                |packet: &Packet| (packet.0 + 1, packet.1.clone()),
                |_packet: &Packet| Err("failed".to_owned()),
                |_prepared: &Packet, result: &Packet| result.clone(),
                |packet: &Packet, error: &String| {
                    let mut issues = packet.1.clone();
                    issues.push(error.clone());
                    (packet.0, issues)
                },
                |packet: &Packet| packet.clone(),
            )
        }
        "firstFail" => {
            let _ = base;
            Cascade::new(
                || Err("first".to_owned()),
                |packet: &Packet| (packet.0 + 1, packet.1.clone()),
                |packet: &Packet| Ok((packet.0 * 2, packet.1.clone())),
                |_prepared: &Packet, result: &Packet| result.clone(),
                |packet: &Packet, error: &String| {
                    let mut issues = packet.1.clone();
                    issues.push(error.clone());
                    (packet.0, issues)
                },
                |packet: &Packet| packet.clone(),
            )
        }
        _ => base(),
    }
}

fn cascade_result_json(result: Result<Packet, String>) -> Value {
    match result {
        Ok((value, issues)) => json!({"ok": [value, issues]}),
        Err(error) => json!({"error": error}),
    }
}

// ============================================================
// PipeSpec / PipeContext 测试夹具
// ============================================================

#[derive(Clone, Debug, Eq, PartialEq)]
struct PipeContext {
    base: u64,
    factor: u64,
    offset: u64,
    strict: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PipeFacts {
    Base(u64),
    Factor(u64),
    Output { offset: u64, strict: bool },
}

fn pipe_context(value: &Value) -> Result<PipeContext, String> {
    let fields = object(value)?;
    Ok(PipeContext {
        base: version(required(fields, "base")?)?,
        factor: version(required(fields, "factor")?)?,
        offset: version(required(fields, "offset")?)?,
        strict: bool_value(required(fields, "strict")?)?,
    })
}

fn pipe_spec() -> StageSpec<PipeContext, PipeFacts, u64, String> {
    StageSpec::new(
        2,
        |ctx: &PipeContext, node: usize| {
            if node == 0 {
                PipeFacts::Base(ctx.base)
            } else if node == 1 {
                PipeFacts::Factor(ctx.factor)
            } else {
                PipeFacts::Output {
                    offset: ctx.offset,
                    strict: ctx.strict,
                }
            }
        },
        |node: usize, facts: &PipeFacts, parents: &[StageOutcome<u64, String>]| {
            if node == 0 {
                match facts {
                    PipeFacts::Base(n) => Candidate {
                        value: n * 2,
                        issues: Vec::new(),
                    },
                    _ => Candidate {
                        value: 0,
                        issues: vec!["badFacts".to_owned()],
                    },
                }
            } else {
                match (parents, facts) {
                    ([Ok(previous)], PipeFacts::Factor(factor)) => Candidate {
                        value: previous.value * factor,
                        issues: Vec::new(),
                    },
                    ([Ok(previous)], PipeFacts::Output { offset, strict }) => {
                        let value = previous.value + offset;
                        let issues = if *strict && value > 20 {
                            vec!["tooLarge".to_owned()]
                        } else {
                            Vec::new()
                        };
                        Candidate { value, issues }
                    }
                    ([Err(errors)], _) => Candidate {
                        value: 0,
                        issues: errors.clone(),
                    },
                    _ => Candidate {
                        value: 0,
                        issues: vec!["badParent".to_owned()],
                    },
                }
            }
        },
        |node: usize, value: &u64| {
            if node == 2 && *value > 100 {
                vec!["overflow".to_owned()]
            } else {
                Vec::new()
            }
        },
    )
}

fn pipe_facts_digest(facts: &PipeFacts) -> u64 {
    match facts {
        PipeFacts::Base(n) => 3 * n,
        PipeFacts::Factor(n) => 3 * n + 1,
        PipeFacts::Output { offset, strict } => 1000 + 3 * offset + if *strict { 2 } else { 0 },
    }
}

type PipePolicy = CachePolicy<PipeContext, PipeFacts, u64, String, u64, u64>;
type PipeCache = CacheState<u64, u64, String>;

fn pipe_policy(name: &str) -> PipePolicy {
    let prefix = if name == "v2" { "v2" } else { "v1" }.to_owned();
    CachePolicy::new(
        move |node| format!("{prefix}:stage{node}"),
        pipe_facts_digest,
        |value: &u64| *value,
        |issues: &[String]| 100 + issues.len() as u64,
        |ctx: &PipeContext, node: usize| if node == 1 { ctx.factor } else { 0 },
        |opts: &u64| *opts,
    )
}

fn step_key_json(key: &StepKey<u64>) -> Value {
    json!({
        "impl": key.impl_id,
        "factsDigest": key.facts_digest,
        "parentDigests": key.parent_digests,
        "optsDigest": key.opts_digest,
    })
}

fn step_key(value: &Value) -> Result<StepKey<u64>, String> {
    let fields = object(value)?;
    Ok(StepKey {
        impl_id: string(required(fields, "impl")?)?,
        facts_digest: version(required(fields, "factsDigest")?)?,
        parent_digests: array(required(fields, "parentDigests")?)?
            .iter()
            .map(version)
            .collect::<Result<Vec<_>, _>>()?,
        opts_digest: version(required(fields, "optsDigest")?)?,
    })
}

fn blob_ref_json(reference: &BlobRef<u64>) -> Value {
    json!({"storeId": reference.store_id, "hash": reference.hash})
}

fn blob_ref(value: &Value) -> Result<BlobRef<u64>, String> {
    let fields = object(value)?;
    Ok(BlobRef {
        store_id: string(required(fields, "storeId")?)?,
        hash: version(required(fields, "hash")?)?,
    })
}

fn dehydrated_json(outcome: &DehydratedOutcome<u64, String>) -> Value {
    match outcome {
        DehydratedOutcome::Verified(reference) => tag(
            "NeumeCore.Generic.DehydratedOutcome.verified",
            vec![blob_ref_json(reference)],
        ),
        DehydratedOutcome::Rejected(issues) => tag(
            "NeumeCore.Generic.DehydratedOutcome.rejected",
            vec![json!(issues)],
        ),
    }
}

fn dehydrated(value: &Value) -> Result<DehydratedOutcome<u64, String>, String> {
    let (name, args) = tagged(value)?;
    match (name, args) {
        ("NeumeCore.Generic.DehydratedOutcome.verified", [reference]) => {
            Ok(DehydratedOutcome::Verified(blob_ref(reference)?))
        }
        ("NeumeCore.Generic.DehydratedOutcome.rejected", [issues]) => {
            Ok(DehydratedOutcome::Rejected(
                array(issues)?
                    .iter()
                    .map(string)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        _ => Err(format!("unknown DehydratedOutcome: {value}")),
    }
}

fn meta_entry_json(entry: &MetaEntry<u64, String>) -> Value {
    json!({
        "key": step_key_json(&entry.key),
        "output": dehydrated_json(&entry.output),
    })
}

fn meta_entry(value: &Value) -> Result<MetaEntry<u64, String>, String> {
    let fields = object(value)?;
    Ok(MetaEntry {
        key: step_key(required(fields, "key")?)?,
        output: dehydrated(required(fields, "output")?)?,
    })
}

fn cache_json(cache: &PipeCache) -> Value {
    json!({
        "storeId": cache.store_id,
        "metaStore": {
            "entries": cache.meta_store.entries.iter().map(|(key, entry)| {
                json!([step_key_json(key), meta_entry_json(entry)])
            }).collect::<Vec<_>>()
        },
        "blobs": {
            "entries": cache.blobs.entries.iter().map(|(key, value)| {
                json!([key, value])
            }).collect::<Vec<_>>()
        },
    })
}

fn cache(value: &Value) -> Result<PipeCache, String> {
    let fields = object(value)?;
    let meta_fields = object(required(fields, "metaStore")?)?;
    let blob_fields = object(required(fields, "blobs")?)?;
    Ok(CacheState {
        store_id: string(required(fields, "storeId")?)?,
        meta_store: KvStore {
            entries: array(required(meta_fields, "entries")?)?
                .iter()
                .map(|entry| {
                    let [key, value] = arguments(entry)?;
                    Ok((step_key(key)?, meta_entry(value)?))
                })
                .collect::<Result<Vec<_>, String>>()?,
        },
        blobs: KvStore {
            entries: array(required(blob_fields, "entries")?)?
                .iter()
                .map(|entry| {
                    let [key, value] = arguments(entry)?;
                    Ok((version(key)?, version(value)?))
                })
                .collect::<Result<Vec<_>, String>>()?,
        },
    })
}

// ============================================================
// 实例状态与依赖编解码
// ============================================================

fn body_state(value: &Value) -> Result<ExplicitState, String> {
    let fields = object(value)?;
    let body_fields = object(required(fields, "body")?)?;
    Ok(ExplicitState {
        body: Body {
            capacity: version(required(body_fields, "capacity")?)?,
            drive: version(required(body_fields, "drive")?)?,
        },
        annotation: string(required(fields, "annotation")?)?,
    })
}

fn explicit_state_json(state: &ExplicitState) -> Value {
    json!({
        "body": {"capacity": state.body.capacity, "drive": state.body.drive},
        "annotation": state.annotation,
    })
}

fn body_only(value: &Value) -> Result<Body, String> {
    let fields = object(value)?;
    Ok(Body {
        capacity: version(required(fields, "capacity")?)?,
        drive: version(required(fields, "drive")?)?,
    })
}

fn allocated_state(value: &Value) -> Result<AllocatedState, String> {
    let fields = object(value)?;
    Ok(AllocatedState {
        remaining: version(required(fields, "remaining")?)?,
        active: version(required(fields, "active")?)?,
    })
}

fn allocated_state_json(state: &AllocatedState) -> Value {
    json!({"remaining": state.remaining, "active": state.active})
}

fn score_state(value: &Value) -> Result<ScoreState, String> {
    let fields = object(value)?;
    Ok(ScoreState {
        track: string(required(fields, "track")?)?,
        note: pin_note(required(fields, "note")?)?,
    })
}

fn score_region_json(region: &ScoreRegionV1) -> Value {
    json!({
        "trackId": region.track_id,
        "noteId": region.note_id,
        "coordinates": region.coordinates,
    })
}

fn score_region(value: &Value) -> Result<ScoreRegionV1, String> {
    let fields = object(value)?;
    Ok(ScoreRegionV1 {
        track_id: string(required(fields, "trackId")?)?,
        note_id: string(required(fields, "noteId")?)?,
        coordinates: string(required(fields, "coordinates")?)?,
    })
}

fn score_target(value: &Value) -> Result<ScoreTarget, String> {
    let [track, note] = arguments(value)?;
    Ok((string(track)?, string(note)?))
}

fn body_failure_json(failure: &Failure) -> Value {
    match failure {
        Failure::InsufficientCapacity => tag(
            "NeumeCore.Instances.BodyModel.Failure.insufficientCapacity",
            vec![],
        ),
    }
}

fn explicit_result(result: Result<ExplicitState, Failure>) -> Value {
    match result {
        Ok(state) => json!({"ok": explicit_state_json(&state)}),
        Err(failure) => json!({"error": body_failure_json(&failure)}),
    }
}

fn allocated_result(result: Result<AllocatedState, Failure>) -> Value {
    match result {
        Ok(state) => json!({"ok": allocated_state_json(&state)}),
        Err(failure) => json!({"error": body_failure_json(&failure)}),
    }
}

fn check_result_json(result: CheckResult) -> Value {
    let name = match result {
        CheckResult::Accepted => "accepted",
        CheckResult::BaseChanged => "baseChanged",
        CheckResult::Inapplicable => "inapplicable",
    };
    tag(&format!("NeumeCore.Generic.CheckResult.{name}"), vec![])
}

// ============================================================
// Dispatcher
// ============================================================

fn diamond() -> DependencyGraph {
    DependencyGraph::new(vec![Vec::new(), vec![0], vec![0], vec![1, 2], Vec::new()])
        .expect("diamond fixture is acyclic")
}

fn diamond_inputs(name: &str) -> impl Fn(usize) -> u64 + '_ {
    move |node| match name {
        "plus1" => node as u64 + 1,
        _ => {
            if node == 0 {
                10
            } else {
                node as u64 + 1
            }
        }
    }
}

fn diamond_flags(name: &str) -> Vec<bool> {
    let graph = diamond();
    let changed = |node: usize| match name {
        "root" => node == 0,
        "leaf" => node == 3,
        "indep" => node == 4,
        _ => false,
    };
    (0..graph.size())
        .map(|node| graph.affected(changed, node))
        .collect()
}

fn flags_json(flags: &[bool]) -> Value {
    Value::Array(flags.iter().map(|flag| bool_json(*flag)).collect())
}

fn arg(items: &[Value], index: usize) -> Result<&Value, String> {
    items
        .get(index)
        .ok_or_else(|| format!("missing argument at index {index}"))
}

fn affected_flags(items: &[Value]) -> Result<Value, String> {
    let name = string(arg(items, 0)?)?;
    match name.as_str() {
        "diamond" => Ok(flags_json(&diamond_flags(&string(arg(items, 1)?)?))),
        "cascade" => {
            let name = string(arg(items, 1)?)?;
            let graph = stage_chain(1);
            let flags = (0..graph.size())
                .map(|node| {
                    graph.affected(
                        |candidate| {
                            if name == "root" {
                                candidate == 0
                            } else {
                                candidate == 1
                            }
                        },
                        node,
                    )
                })
                .collect::<Vec<_>>();
            Ok(flags_json(&flags))
        }
        "bodyView" => {
            let before = body_state(arg(items, 1)?)?;
            let after = body_state(arg(items, 2)?)?;
            let view = body_view();
            let direct = |node: usize| view.changed(&before, &after, node);
            let flags = (0..view.graph.size())
                .map(|node| view.graph.affected(direct, node))
                .collect::<Vec<_>>();
            Ok(flags_json(&flags))
        }
        "scoreView" => {
            let before = score_state(arg(items, 1)?)?;
            let after = score_state(arg(items, 2)?)?;
            let view = score_view();
            let direct = |node: usize| view.changed(&before, &after, node);
            let flags = (0..view.graph.size())
                .map(|node| view.graph.affected(direct, node))
                .collect::<Vec<_>>();
            Ok(flags_json(&flags))
        }
        "pipeSpec" => {
            let before = pipe_context(arg(items, 1)?)?;
            let after = pipe_context(arg(items, 2)?)?;
            let spec = pipe_spec();
            let view = spec.view();
            let direct = |node: usize| view.changed(&before, &after, node);
            let flags = (0..view.graph.size())
                .map(|node| view.graph.affected(direct, node))
                .collect::<Vec<_>>();
            Ok(flags_json(&flags))
        }
        _ => Err(format!("unknown affected fixture `{name}`")),
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.Generic.affected" => {
            let items = array(value)?;
            affected_flags(items)
        }
        "NeumeCore.Generic.bind" => {
            let items = array(value)?;
            match string(arg(items, 0)?)?.as_str() {
                "score" => {
                    let state = score_state(arg(items, 1)?)?;
                    let target = (string(arg(items, 2)?)?, string(arg(items, 3)?)?);
                    let bound = bind(&ScoreDependencyView, &state, target);
                    Ok(json!({
                        "intent": [bound.intent.0, bound.intent.1],
                        "base": score_region_json(&bound.base),
                    }))
                }
                "body" => {
                    let state = body_only(arg(items, 1)?)?;
                    let intent = version(arg(items, 2)?)?;
                    let bound = bind(&BodyDependencyView, &state, intent);
                    Ok(json!({"intent": bound.intent, "base": bound.base}))
                }
                other => Err(format!("unknown bind fixture `{other}`")),
            }
        }
        "NeumeCore.Generic.check" => {
            let items = array(value)?;
            match string(arg(items, 0)?)?.as_str() {
                "score" => {
                    let state = score_state(arg(items, 1)?)?;
                    let fields = object(arg(items, 2)?)?;
                    let intent = score_target(required(fields, "intent")?)?;
                    let base = score_region(required(fields, "base")?)?;
                    Ok(check_result_json(check(
                        &ScoreDependencyView,
                        &state,
                        &BoundIntent { intent, base },
                    )))
                }
                "body" => {
                    let state = body_only(arg(items, 1)?)?;
                    let fields = object(arg(items, 2)?)?;
                    let bound = BoundIntent {
                        intent: version(required(fields, "intent")?)?,
                        base: version(required(fields, "base")?)?,
                    };
                    Ok(check_result_json(check(
                        &BodyDependencyView,
                        &state,
                        &bound,
                    )))
                }
                other => Err(format!("unknown check fixture `{other}`")),
            }
        }
        "NeumeCore.Generic.executeAll" => {
            let [implementation, state, actions] = arguments(value)?;
            let actions = array(actions)?
                .iter()
                .map(version)
                .collect::<Result<Vec<_>, _>>()?;
            match string(implementation)?.as_str() {
                "allocatedImpl" => {
                    let state = allocated_state(state)?;
                    match execute_all(&AllocatedImpl, &state, &actions) {
                        Ok(state) => Ok(json!({"ok": allocated_state_json(&state)})),
                        Err(failure) => Ok(json!({"error": body_failure_json(&failure)})),
                    }
                }
                "explicitImpl" => {
                    let state = body_state(state)?;
                    match execute_all(&ExplicitImpl, &state, &actions) {
                        Ok(state) => Ok(json!({"ok": explicit_state_json(&state)})),
                        Err(failure) => Ok(json!({"error": body_failure_json(&failure)})),
                    }
                }
                other => Err(format!("unknown implementation fixture `{other}`")),
            }
        }
        "NeumeCore.Instances.BodyModel.explicitStep" => {
            let [state, request] = arguments(value)?;
            Ok(explicit_result(body_model::explicit_step(
                &body_state(state)?,
                version(request)?,
            )))
        }
        "NeumeCore.Instances.BodyModel.allocatedStep" => {
            let [state, request] = arguments(value)?;
            Ok(allocated_result(body_model::allocated_step(
                &allocated_state(state)?,
                version(request)?,
            )))
        }
        "NeumeCore.Instances.BodyModel.explicitObserver.observe" => {
            match body_model::explicit_observe(&body_state(value)?) {
                Ok(value) => Ok(json!({"ok": value})),
                Err(failure) => Ok(json!({"error": body_failure_json(&failure)})),
            }
        }
        "NeumeCore.Generic.evaluate" => {
            let items = array(value)?;
            match string(arg(items, 0)?)?.as_str() {
                "diamond" => {
                    let graph = diamond();
                    let name = string(arg(items, 1)?)?;
                    let result = (0..graph.size())
                        .map(|node| {
                            graph.evaluate(
                                diamond_inputs(&name),
                                |_node, input: &u64, parents: &[u64]| {
                                    input + parents.iter().sum::<u64>()
                                },
                                node,
                            )
                        })
                        .collect::<Vec<_>>();
                    Ok(json!(result))
                }
                "bodyHost" => {
                    let state = body_state(arg(items, 1)?)?;
                    let graph = example_graph();
                    let result = (0..graph.size())
                        .map(|node| {
                            graph.evaluate(
                                |_| &state,
                                |node, state: &&ExplicitState, parents: &[u64]| {
                                    body_host(node, state, parents)
                                },
                                node,
                            )
                        })
                        .collect::<Vec<_>>();
                    Ok(json!(result))
                }
                other => Err(format!("unknown evaluate fixture `{other}`")),
            }
        }
        "NeumeCore.Generic.evaluateAll" => {
            let items = array(value)?;
            match string(arg(items, 0)?)?.as_str() {
                "diamond" => {
                    let graph = diamond();
                    let name = string(arg(items, 1)?)?;
                    let result = graph.evaluate_all(
                        diamond_inputs(&name),
                        |_node, input: &u64, parents: &[u64]| input + parents.iter().sum::<u64>(),
                    );
                    Ok(json!(result))
                }
                "pipeSpec" => {
                    let context = pipe_context(arg(items, 1)?)?;
                    let spec = pipe_spec();
                    let graph = stage_chain(2);
                    let result = graph.evaluate_all(
                        |_| &context,
                        |node, context: &&PipeContext, parents: &[StageOutcome<u64, String>]| {
                            spec.host(node, context, parents)
                        },
                    );
                    Ok(Value::Array(
                        result.iter().map(stage_outcome_json).collect(),
                    ))
                }
                other => Err(format!("unknown evaluateAll fixture `{other}`")),
            }
        }
        "NeumeCore.Generic.ComputationView.run" => {
            let [view_name, context, node] = arguments(value)?;
            let node = version(node)? as usize;
            match string(view_name)?.as_str() {
                "bodyView" => Ok(json!(body_view().run(&body_state(context)?, node))),
                "pipeSpec.view" => {
                    let context = pipe_context(context)?;
                    let spec = pipe_spec();
                    let view = spec.view();
                    Ok(stage_outcome_json(&view.run(&context, node)))
                }
                other => Err(format!("unknown ComputationView run fixture `{other}`")),
            }
        }
        "NeumeCore.Generic.Candidate.promote" => {
            let result = candidate(value)?.promote();
            Ok(result_json(&result, |verified| {
                verified_json(verified.value)
            }))
        }
        "NeumeCore.Generic.Candidate.verify" => {
            let [check_name, candidate_value] = arguments(value)?;
            let check_name = string(check_name)?;
            let candidate = candidate(candidate_value)?;
            let result = candidate.verify(|value| {
                if check_name == "tooBig" && *value > 10 {
                    vec!["tooBig".to_owned()]
                } else {
                    Vec::new()
                }
            });
            Ok(result_json(&result, |verified| {
                verified_json(verified.value)
            }))
        }
        "NeumeCore.Generic.StageSpec.result" => {
            let context = pipe_context(value)?;
            Ok(stage_outcome_json(&pipe_spec().result(&context)))
        }
        "NeumeCore.Generic.StageSpec.run" => {
            let [context, node] = arguments(value)?;
            let context = pipe_context(context)?;
            Ok(stage_outcome_json(
                &pipe_spec().run(&context, version(node)? as usize),
            ))
        }
        "NeumeCore.Generic.runCheckPipeline" => {
            let name = string(value)?;
            Ok(pipeline_outcome_json(&run_check_pipeline(&pipeline_of(
                &name,
            ))))
        }
        "NeumeCore.Generic.planReplacements" => {
            let inputs = array(value)?
                .iter()
                .map(version)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(plan_json(&plan_replacements(&replace_policy(), &inputs)))
        }
        "NeumeCore.Generic.replaceItems" => {
            let [items, discards, attaches] = arguments(value)?;
            let items = array(items)?
                .iter()
                .map(version)
                .collect::<Result<Vec<_>, _>>()?;
            let discards = array(discards)?
                .iter()
                .map(version)
                .collect::<Result<Vec<_>, _>>()?;
            let attaches = array(attaches)?
                .iter()
                .map(version)
                .collect::<Result<Vec<_>, _>>()?;
            let result = replace_items(|item: &u64| *item, &items, &discards, attaches);
            Ok(json!(result))
        }
        "NeumeCore.Generic.runCascade" => {
            let name = string(value)?;
            Ok(cascade_result_json(run_cascade(&cascade_of(&name))))
        }
        "NeumeCore.Generic.runCascadeGraph" => {
            let name = string(value)?;
            Ok(cascade_result_json(run_cascade_graph(&cascade_of(&name))))
        }
        "NeumeCore.Generic.cachedRun" => {
            let [policy_name, context, node, cache_value] = arguments(value)?;
            let policy_name = string(policy_name)?;
            let context = pipe_context(context)?;
            let node = version(node)? as usize;
            let cache = cache(cache_value)?;
            let spec = pipe_spec();
            let policy = pipe_policy(&policy_name);
            let (outcome, next_cache, hit) = cached_run(&spec, &policy, &context, node, &cache);
            Ok(json!([
                stage_outcome_json(&outcome),
                cache_json(&next_cache),
                bool_json(hit),
            ]))
        }
        _ => Err(format!("unknown Generic test operation `{op}`")),
    }
}

#[test]
fn generic_vectors_pass() {
    let consumed_ops = RefCell::new(BTreeSet::new());
    let (op_count, trace_count) = replay_suite_with_id("Generic", 61, |_, op, args| {
        consumed_ops.borrow_mut().insert(op.to_owned());
        call(op, args)
    });
    assert_eq!((op_count, trace_count), (0, 61));

    let expected_ops = [
        "NeumeCore.Generic.Candidate.promote",
        "NeumeCore.Generic.Candidate.verify",
        "NeumeCore.Generic.ComputationView.run",
        "NeumeCore.Generic.StageSpec.result",
        "NeumeCore.Generic.StageSpec.run",
        "NeumeCore.Generic.affected",
        "NeumeCore.Generic.bind",
        "NeumeCore.Generic.cachedRun",
        "NeumeCore.Generic.check",
        "NeumeCore.Generic.evaluate",
        "NeumeCore.Generic.evaluateAll",
        "NeumeCore.Generic.executeAll",
        "NeumeCore.Generic.planReplacements",
        "NeumeCore.Generic.replaceItems",
        "NeumeCore.Generic.runCascade",
        "NeumeCore.Generic.runCascadeGraph",
        "NeumeCore.Generic.runCheckPipeline",
        "NeumeCore.Instances.BodyModel.allocatedStep",
        "NeumeCore.Instances.BodyModel.explicitObserver.observe",
        "NeumeCore.Instances.BodyModel.explicitStep",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    assert_eq!(consumed_ops.into_inner(), expected_ops);

    let vectors = load_suite("Generic");
    let expected_fixtures = [
        "score",
        "body",
        "bodyView",
        "scoreView",
        "bodyHost",
        "diamond",
        "pipeSpec",
        "pipeSpec.view",
        "cascade",
        "candidateCheck",
    ];
    for vector in &vectors {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("Generic vector must declare fixtures");
        let actual = fixtures
            .iter()
            .map(string)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(actual, expected_fixtures, "unexpected fixture list");
    }
    let step_count = vectors
        .iter()
        .map(|vector| {
            vector
                .get("steps")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        })
        .sum::<usize>();
    eprintln!("Generic: 61/61 vectors, {step_count} steps, 20/20 operations");
}

#[test]
fn malformed_generic_inputs_fail_loudly() {
    assert!(call("NeumeCore.Unknown", &json!([])).is_err());
    assert!(call("NeumeCore.Generic.bind", &json!([])).is_err());
    assert!(
        call(
            "NeumeCore.Generic.bind",
            &json!(["score", null, "track", "note"])
        )
        .is_err()
    );
    assert!(call("NeumeCore.Generic.check", &json!(["body", {}, {}])).is_err());
    assert!(call("NeumeCore.Generic.affected", &json!(["diamond"])).is_err());
    assert!(call("NeumeCore.Generic.affected", &json!(["missing", "root"])).is_err());
    assert!(call("NeumeCore.Generic.evaluate", &json!(["missing", "root"])).is_err());
    assert!(call("NeumeCore.Generic.Candidate.promote", &json!({"value": 1})).is_err());
    assert!(call("NeumeCore.Generic.Candidate.verify", &json!(["tooBig"])).is_err());
    assert!(
        call(
            "NeumeCore.Generic.StageSpec.result",
            &json!({"base": "bad"})
        )
        .is_err()
    );
    assert!(call("NeumeCore.Generic.runCheckPipeline", &json!(1)).is_err());
    assert!(call("NeumeCore.Generic.cachedRun", &json!(["v1", {}, 0, {}])).is_err());
    assert!(
        call(
            "NeumeCore.Generic.executeAll",
            &json!(["missingImpl", {}, []])
        )
        .is_err()
    );
    assert!(call("NeumeCore.Generic.replaceItems", &json!([[], [], []])).is_ok());
    assert!(
        call(
            "NeumeCore.Generic.replaceItems",
            &json!([[1, "bad"], [], []])
        )
        .is_err()
    );
}
