//! 每条 PinTransfer trace 的最终布尔断言；输入仅为重新计算的实际步骤值。

use num_bigint::BigInt;
use parhelion::{
    editing::{
        annotation::SourceStatus, operation_archive::Origin as FactOrigin, track::TrackError,
        workspace::WorkspaceError,
    },
    history::{HistoryError, NodeId},
    pin::{PayloadSchema, describe},
    pin_lifecycle::{
        LifecycleError, PinChannel, PinPayload, PitchValue, SegmentDuration, SvsHistory, SvsPatch,
        SvsTrack, SvsWorkspace, derive_base, mk_svs_patch, track_notes,
    },
    pin_transfer::*,
    pitch::Pitch,
    temporal::coord::Coord,
};
use serde_json::{Value, json};

use crate::common::{
    array, object, required,
    svs::{bool_value, history, track},
    transfer::*,
    version,
};

const BRANCH_NODE: NodeId = 2;
const TRANSFER_NODE: NodeId = 3;
const REVISED_NODE: NodeId = 5;
const COPY_NODE: NodeId = 7;

fn ok(value: &Value) -> Result<&Value, String> {
    value
        .get("ok")
        .ok_or_else(|| format!("expected successful actual result, got {value}"))
}

fn failed(value: &Value, expected: TransferError) -> bool {
    value.get("error") == Some(&transfer_error_json(&expected))
}

fn session_ok(value: &Value) -> Result<Session, String> {
    session(ok(value)?)
}

fn history_ok(value: &Value) -> Result<SvsHistory, String> {
    history(ok(value)?)
}

fn track_ok(value: &Value) -> Result<SvsTrack, String> {
    track(ok(value)?)
}

fn tag_ok(value: &Value) -> Result<Tag, String> {
    tag_value(ok(value)?)
}

fn slice_ok(value: &Value) -> Result<Slice, String> {
    slice_value(ok(value)?)
}

fn origins(value: &Value) -> Result<Vec<TransferOrigin>, String> {
    array(value)?.iter().map(transfer_origin).collect()
}

fn actual_bool(value: &Value) -> Result<bool, String> {
    bool_value(ok(value)?)
}

fn coord(value: i64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn pitch_values(values: &[(i64, i64)]) -> Vec<(BigInt, Pitch)> {
    values
        .iter()
        .map(|(offset, value)| (BigInt::from(*offset), Pitch::Midi(coord(*value))))
        .collect()
}

fn points(values: &[(i64, i64)]) -> Points {
    values
        .iter()
        .map(|(offset, value)| {
            (
                BigInt::from(*offset),
                PitchValue::Absolute(Pitch::Midi(coord(*value))),
            )
        })
        .collect()
}

fn pitch(id: &str, note: &str, values: &[(i64, i64)], at_version: u64) -> SvsPatch {
    mk_svs_patch(
        id,
        "lead",
        note,
        PinChannel::Pitch,
        &format!("lead/{note}"),
        PinPayload::ScorePitchV2(pitch_values(values)),
        at_version,
    )
}

fn offset(id: &str, note: &str, values: Vec<(BigInt, Coord)>, at_version: u64) -> SvsPatch {
    mk_svs_patch(
        id,
        "lead",
        note,
        PinChannel::PitchOffset,
        &format!("lead/{note}"),
        PinPayload::PitchOffsetV2(values),
        at_version,
    )
}

fn duration(id: &str, note: &str, ticks: i64, track: &SvsTrack) -> Result<SvsPatch, String> {
    let base = derive_base(
        "lead",
        &track_notes(track),
        None,
        Some("dict"),
        note,
        &describe(PayloadSchema::PhonemeDurationV2),
    )
    .map_err(|error| format!("duration base failed: {error:?}"))?;
    Ok(mk_svs_patch(
        id,
        "lead",
        note,
        PinChannel::Duration,
        &signature(&base),
        PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: parhelion::phonology::phonology_ref::SegmentRef {
                unit: note.to_owned(),
                member: 0,
                index: 0,
            },
            duration_tick: BigInt::from(ticks),
        }]),
        track.space.version,
    ))
}

fn original_edge(session: &Session) -> Result<TransferOrigin, String> {
    session
        .origins
        .iter()
        .find(|origin| origin.target.patch == "new")
        .cloned()
        .ok_or_else(|| "missing original transfer edge".to_owned())
}

fn copy_edge(session: &Session) -> Result<TransferOrigin, String> {
    session
        .origins
        .iter()
        .find(|origin| origin.target.patch == "copy")
        .cloned()
        .ok_or_else(|| "missing copied transfer edge".to_owned())
}

fn copied_chain(session: &Session) -> Result<Vec<TransferOrigin>, String> {
    Ok(vec![copy_edge(session)?, original_edge(session)?])
}

fn state_at(history: &SvsHistory, node: NodeId) -> Result<SvsWorkspace, String> {
    history
        .state_at(node, parhelion::editing::command::execute_replay_default)
        .map_err(|error| format!("history state_at failed: {error:?}"))
}

fn parent_state(history: &SvsHistory) -> Result<SvsWorkspace, String> {
    let parent = history
        .cursor
        .checked_sub(1)
        .ok_or_else(|| "history has no parent".to_owned())?;
    state_at(history, parent)
}

fn request_arg(vector: &Value, step: usize) -> Result<Request, String> {
    request(&vector["steps"][step]["args"][3])
}

fn fact_arg(vector: &Value, step: usize) -> Result<Fact, String> {
    fact(&vector["steps"][step]["args"][2])
}

fn intervention_address(fact: &Fact) -> Result<Address, String> {
    match fact {
        Fact::Intervention(address) => Ok(address.clone()),
        _ => Err("expected intervention fact".to_owned()),
    }
}

fn expected_generation_facts(seed: u64) -> Vec<Fact> {
    vec![
        Fact::Input {
            track: "lead".to_owned(),
            note: "a".to_owned(),
            digest: "lead/a".to_owned(),
        },
        Fact::Seed {
            stage: "curve".to_owned(),
            value: seed,
        },
        Fact::Intervention(Address {
            node: COPY_NODE,
            track: "lead".to_owned(),
            patch: "copy".to_owned(),
        }),
        Fact::Output {
            track: "lead".to_owned(),
            note: "a".to_owned(),
            channel: PinChannel::PitchOffset,
        },
        Fact::Output {
            track: "lead".to_owned(),
            note: "a".to_owned(),
            channel: PinChannel::Pitch,
        },
    ]
}

fn row_origins(rows: &Value) -> Result<Value, String> {
    Ok(Value::Array(
        array(rows)?
            .iter()
            .map(|row| {
                let fields = array(row)?;
                if fields.len() != 3 {
                    return Err("fragment input row must have three fields".to_owned());
                }
                Ok(json!([fields[1], fields[2]]))
            })
            .collect::<Result<Vec<_>, String>>()?,
    ))
}

pub fn evaluate(vector: &Value, steps: &[Value]) -> Result<bool, String> {
    let id = vector
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "trace is missing id".to_owned())?;
    match id {
        "PT01" => {
            let first = history_ok(&steps[0])?;
            let saved = session_ok(&steps[1])?;
            let tag = tag_ok(&steps[2])?;
            Ok(saved.history == first && tag.annotation == "opening")
        }
        "PT02" => Ok(failed(
            &steps[0],
            TransferError::DuplicateTag("take".to_owned()),
        )),
        "PT03" => Ok(failed(&steps[2], TransferError::Conflict(BigInt::from(10)))),
        "PT04" => Ok(failed(&steps[0], TransferError::InvalidTolerance)),
        "PT05" => {
            let track = track_ok(&steps[1])?;
            let expected = pitch(
                "new",
                "b",
                &[(0, 60), (5, 63), (10, 63)],
                track.space.version,
            );
            Ok(track.patches == [expected])
        }
        "PT06" => {
            let edge = transfer_origin(&steps[0])?;
            let source = Address {
                node: 1,
                track: "lead".to_owned(),
                patch: "src".to_owned(),
            };
            let previous = Address {
                node: BRANCH_NODE,
                track: "lead".to_owned(),
                patch: "dst".to_owned(),
            };
            Ok(edge.source == source
                && edge.previous == Some(previous)
                && origins(&steps[1])? == [edge])
        }
        "PT07" => {
            let before = history(&vector["steps"][0]["args"])?;
            let restored = history_ok(&steps[0])?;
            Ok(before.seq == BRANCH_NODE + 1 && restored.present == parent_state(&before)?)
        }
        "PT08" => {
            let restored = history(&vector["steps"][0]["args"])?;
            let replayed = history_ok(&steps[0])?;
            Ok(replayed.present == state_at(&restored, restored.cursor + 1)?)
        }
        "PT09" => {
            let result = session(&vector["steps"][0]["args"][0])?;
            let tag = tag_ok(&steps[0])?;
            let segment = slice_ok(&steps[1])?;
            Ok(result.history.root_seq > tag.source.node
                && segment.points == points(&[(0, 60), (10, 62)]))
        }
        "PT10" => {
            let session = session(&vector["steps"][0]["args"][2])?;
            let request = request_arg(vector, 0)?;
            Ok(failed(
                &steps[0],
                TransferError::History(HistoryError::StalePin {
                    pin: request.cursor,
                    current: session.history.cursor,
                }),
            ))
        }
        "PT11" => Ok(failed(
            &steps[0],
            TransferError::Pin(LifecycleError::PitchOffsetOutOfRange {
                note_id: "short".to_owned(),
                offset: BigInt::from(10),
                span: BigInt::from(10),
            }),
        )),
        "PT12" => Ok(failed(
            &steps[0],
            TransferError::History(HistoryError::ExecFailed(WorkspaceError::TrackInvalid(
                "lead".to_owned(),
                TrackError::DuplicatePatchId("dst".to_owned()),
            ))),
        )),
        "PT13" => {
            let track = track_ok(&steps[1])?;
            Ok(track.patches == [pitch("new", "b", &[(0, 60), (10, 62)], track.space.version)])
        }
        "PT14" => Ok(failed(
            &steps[0],
            TransferError::StaleBase("src".to_owned()),
        )),
        "PT15" => Ok(steps[0] == json!([0, 1, 2])),
        "PT16" => Ok(steps[0] == json!([0, 2])),
        "PT17" => {
            let track = track_ok(&steps[1])?;
            let expected = pitch(
                "new",
                "b",
                &[(0, 60), (5, 63), (10, 63)],
                track.space.version,
            );
            let again = pitch("again", "a", &[(0, 60), (10, 62)], track.space.version);
            Ok(track.patches == [expected, again] && origins(&steps[2])?.len() == 2)
        }
        "PT18" => Ok(failed(&steps[0], TransferError::NotAtTip)),
        "PT19" => {
            let track = track_ok(&steps[3])?;
            let offsets = vec![
                (BigInt::from(0), coord(-2)),
                (
                    BigInt::from(10),
                    parhelion::temporal::coord::div_int(BigInt::from(1), BigInt::from(2)),
                ),
            ];
            Ok(track.patches
                == [
                    pitch("dst", "b", &[(5, 63), (10, 63)], track.space.version),
                    offset("delta", "a", offsets.clone(), track.space.version),
                    offset("new", "b", offsets, track.space.version),
                ])
        }
        "PT20" => {
            let lowered = ok(&steps[1])?;
            let fields = object(lowered)?;
            let offset_values = vec![
                (BigInt::from(480), coord(-2)),
                (
                    BigInt::from(490),
                    parhelion::temporal::coord::div_int(BigInt::from(1), BigInt::from(2)),
                ),
            ];
            let pitch_values = vec![
                (BigInt::from(485), Pitch::Midi(coord(63))),
                (BigInt::from(490), Pitch::Midi(coord(63))),
            ];
            let offset_entry = array(required(fields, "pitchOffset")?)?
                .iter()
                .find(|entry| entry[0] == json!("b"));
            let pitch_entry = array(required(fields, "pitch")?)?
                .iter()
                .find(|entry| entry[0] == json!("b"));
            let expected_offset = json!([
                "b",
                crate::common::svs::lowered_payload_json(
                    &parhelion::pin_lifecycle::LoweredPayload::PitchOffsets(offset_values),
                )
            ]);
            let expected_pitch = json!([
                "b",
                crate::common::svs::lowered_payload_json(
                    &parhelion::pin_lifecycle::LoweredPayload::PitchPoints(pitch_values),
                )
            ]);
            Ok(offset_entry == Some(&expected_offset) && pitch_entry == Some(&expected_pitch))
        }
        "PT21" => Ok(steps[0].get("ok").is_none() && steps[1].get("ok").is_none()),
        "PT22" => {
            let moved = history(&vector["steps"][0]["args"])?;
            let back = history_ok(&steps[0])?;
            Ok(back.present == parent_state(&moved)?)
        }
        "PT23" => {
            let second = session(&vector["steps"][2]["args"][0])?;
            Ok(steps[2].is_null() && origins(&steps[3])? == [original_edge(&second)?])
        }
        "PT24" => {
            let chained = session(&vector["steps"][4]["args"][0])?;
            let copied = transfer_origin(&steps[3])?;
            Ok(chained.history.root_seq > copied.source.node
                && origins(&steps[4])? == copied_chain(&chained)?)
        }
        "PT25" => {
            let chained = session(&vector["steps"][1]["args"][0])?;
            let undone = history_ok(&steps[0])?;
            let later = chained
                .archive
                .revisit(
                    &chained.history,
                    COPY_NODE - 1,
                    parhelion::editing::command::execute_replay_default,
                )
                .map_err(|error| format!("later revisit failed: {error:?}"))?;
            Ok(undone.present == later && origins(&steps[1])? == copied_chain(&chained)?)
        }
        "PT38" => {
            let chained = session(&vector["steps"][1]["args"][0])?;
            let old_take = ok(&steps[1])?;
            let workspace = crate::common::svs::workspace(old_take)?;
            let track = workspace
                .fetch_track("lead")
                .map_err(|error| format!("{error:?}"))?;
            Ok(
                chained.history.root_seq > version(&vector["steps"][1]["args"][1])?
                    && track.patches
                        == [pitch(
                            "new",
                            "b",
                            &[(0, 60), (5, 63), (10, 63)],
                            track.space.version,
                        )],
            )
        }
        "PT39" => {
            let old_name = crate::common::svs::workspace(ok(&steps[0])?)?;
            Ok(steps[1] == json!([REVISED_NODE])
                && old_name
                    .fetch_track("lead")
                    .ok()
                    .and_then(|track| track.name.clone())
                    == Some("revision".to_owned()))
        }
        "PT40" => {
            let late = session_ok(&steps[0])?;
            let input = session(&vector["steps"][0]["args"][0])?;
            let tag = tag_ok(&steps[1])?;
            let saved = late
                .tags
                .iter()
                .find(|tag| tag.name == "retrospective")
                .ok_or_else(|| "missing retrospective tag".to_owned())?;
            Ok(late.history == input.history && tag.snapshot == saved.snapshot)
        }
        "PT43" => {
            let recent = &vector["steps"][1]["args"][1];
            let target = version(&recent[0])?;
            Ok(steps[1] == json!([target, REVISED_NODE]) && array(&steps[2])?.is_empty())
        }
        "PT44" => {
            let vague = node_annotation(&vector["steps"][0]["args"][2])?;
            Ok(steps[1] == json!([node_annotation_json(&vague)])
                && steps[2] == node_status_json(&SourceStatus::Unspecified))
        }
        "PT45" => {
            let linked = node_annotation(&vector["steps"][0]["args"][2])?;
            let noted = session(&vector["steps"][0]["args"][0])?;
            let vague = noted
                .annotations
                .last()
                .map(|(_, note)| note.clone())
                .ok_or_else(|| "missing prior free annotation".to_owned())?;
            Ok(
                steps[1] == json!([node_annotation_json(&linked), node_annotation_json(&vague)])
                    && steps[2]
                        == node_status_json(&SourceStatus::Available(
                            linked
                                .source
                                .ok_or_else(|| "linked source missing".to_owned())?,
                        )),
            )
        }
        "PT46" => {
            let dangling = node_annotation(&vector["steps"][0]["args"][2])?;
            let cited = session(&vector["steps"][0]["args"][0])?;
            let subject = version(&vector["steps"][0]["args"][1])?;
            let prior = cited
                .annotations
                .iter()
                .filter(|(node, _)| *node == subject)
                .map(|(_, note)| node_annotation_json(note))
                .collect::<Vec<_>>();
            let mut expected = vec![node_annotation_json(&dangling)];
            expected.extend(prior);
            Ok(steps[1]
                == node_status_json(&SourceStatus::Unavailable(
                    dangling
                        .source
                        .ok_or_else(|| "dangling source missing".to_owned())?,
                ))
                && steps[2] == Value::Array(expected))
        }
        "PT47" => {
            let unresolved = session(&vector["steps"][0]["args"][0])?;
            let chained = session(&vector["steps"][1]["args"][0])?;
            Ok(unresolved.history == chained.history
                && unresolved.archive == chained.archive
                && steps[0] == steps[1]
                && array(&steps[2])?.is_empty())
        }
        "PT48" => {
            let missing = version(&vector["steps"][0]["args"][1])?;
            Ok(failed(
                &steps[0],
                TransferError::History(HistoryError::UnknownNode(missing)),
            ))
        }
        "PT41" => {
            let sibling = session(&vector["steps"][0]["args"][0])?;
            Ok(ok(&steps[0])? == &crate::common::svs::workspace_json(&sibling.history.present))
        }
        "PT42" => {
            let missing = version(&vector["steps"][0]["args"][1])?;
            Ok(failed(
                &steps[0],
                TransferError::History(HistoryError::UnknownNode(missing)),
            ))
        }
        "PT26" => {
            let sibling = session(&vector["steps"][0]["args"][0])?;
            Ok(origins(&steps[0])?.is_empty() && origins(&steps[1])? == [original_edge(&sibling)?])
        }
        "PT27" => {
            let overwrite = session(&vector["steps"][1]["args"][0])?;
            let overwritten = transfer_origin(&steps[1])?;
            let observed = Address {
                node: version(&vector["steps"][0]["args"][3]["cursor"])?,
                track: "lead".to_owned(),
                patch: "new".to_owned(),
            };
            Ok(overwritten.previous == Some(observed)
                && origins(&steps[2])? == [overwritten]
                && origins(&steps[3])? == [original_edge(&overwrite)?])
        }
        "PT28" => {
            let final_session = session(&vector["steps"][4]["args"][0])?;
            Ok(steps[3] == facts_json(&expected_generation_facts(1))
                && origins(&steps[4])? == copied_chain(&final_session)?)
        }
        "PT29" => {
            let facts = expected_generation_facts(1);
            Ok(
                steps[0] == facts_json(&[facts[1].clone(), facts[3].clone(), facts[4].clone()])
                    && steps[1] == facts_json(&[facts[2].clone(), facts[4].clone()]),
            )
        }
        "PT49" => Ok(
            steps[0] == fact_origin_json(FactOrigin::ChangedAt(COPY_NODE - 1))
                && steps[1] == fact_origin_json(FactOrigin::Mismatch),
        ),
        "PT50" => Ok(
            steps[0] == fact_origin_json(FactOrigin::ChangedAt(REVISED_NODE))
                && steps[1] == fact_origin_json(FactOrigin::Mismatch),
        ),
        "PT51" => {
            let twin = intervention_address(&fact_arg(vector, 1)?)?;
            Ok(steps[0] == fact_origin_json(FactOrigin::Mismatch)
                && steps[1] == fact_origin_json(FactOrigin::ChangedAt(twin.node)))
        }
        "PT52" => {
            let unresolved = session(&vector["steps"][0]["args"][0])?;
            let introduced = original_edge(&unresolved)?.target.node;
            Ok(steps[0] == fact_origin_json(FactOrigin::ChangedAt(introduced)))
        }
        "PT53" => Ok(steps[0] == fact_origin_json(FactOrigin::Unavailable)
            && steps[1] == fact_origin_json(FactOrigin::Baseline(BRANCH_NODE))
            && steps[2] == fact_origin_json(FactOrigin::ChangedAt(REVISED_NODE))),
        "PT54" => {
            let facts = expected_generation_facts(1);
            let origins = [
                FactOrigin::Mismatch,
                FactOrigin::ChangedAt(REVISED_NODE),
                FactOrigin::ChangedAt(COPY_NODE),
                FactOrigin::Derived,
                FactOrigin::Derived,
            ];
            let expected = facts.into_iter().zip(origins).collect::<Vec<_>>();
            Ok(steps[0] == input_origins_json(&expected))
        }
        "PT55" => Ok(steps[0] == fact_origin_json(FactOrigin::Unavailable)),
        "PT61" => {
            let comparison = ok(&steps[0])?;
            Ok(comparison["before"] == json!("take two")
                && comparison["after"] == json!("revision"))
        }
        "PT62" => {
            let sibling = session(&vector["steps"][0]["args"][0])?;
            let twin = version(&vector["steps"][0]["args"][1])?;
            let parent = sibling
                .archive
                .parent_of(&sibling.history, twin)
                .ok_or_else(|| "missing twin parent".to_owned())?;
            let restored = sibling
                .archive
                .revisit(
                    &sibling.history,
                    parent,
                    parhelion::editing::command::execute_replay_default,
                )
                .map_err(|error| format!("{error:?}"))?;
            let result = sibling
                .archive
                .revisit(
                    &sibling.history,
                    TRANSFER_NODE,
                    parhelion::editing::command::execute_replay_default,
                )
                .map_err(|error| format!("{error:?}"))?;
            let comparison = ok(&steps[0])?;
            Ok(
                comparison["before"] == crate::common::svs::workspace_json(&restored)
                    && comparison["before"] != crate::common::svs::workspace_json(&result)
                    && comparison["after"]
                        == crate::common::svs::workspace_json(&sibling.history.present),
            )
        }
        "PT63" => {
            let half = parhelion::temporal::coord::div_int(BigInt::from(1), BigInt::from(2));
            let actual = crate::common::transfer::coord_points(ok(&steps[0])?)?;
            Ok(actual
                == vec![
                    (BigInt::from(0), half.clone()),
                    (BigInt::from(5), half.clone()),
                    (BigInt::from(10), half),
                ])
        }
        "PT64" => {
            let old = version(&vector["steps"][0]["args"][1]["node"])?;
            Ok(failed(&steps[0], TransferError::MissingObservation(old))
                && failed(&steps[1], TransferError::Incomparable))
        }
        "PT65" => {
            let citation = fragment_annotation(&vector["steps"][0]["args"][2])?;
            let old_ref = citation
                .source
                .clone()
                .ok_or_else(|| "citation source missing".to_owned())?;
            let inspired = session_ok(&steps[0])?;
            let chained = session(&vector["steps"][3]["args"][2])?;
            Ok(steps[1]
                == json!([[
                    fragment_annotation_json(&citation),
                    fragment_status_json(&SourceStatus::Available(old_ref),)
                ]])
                && inspired.history == chained.history
                && inspired.origins == chained.origins
                && steps[2] == steps[3])
        }
        "PT66" => {
            let uncertain = fragment_annotation(&vector["steps"][0]["args"][2])?;
            let lost = uncertain
                .source
                .clone()
                .ok_or_else(|| "uncertain source missing".to_owned())?;
            let inspired = session(&vector["steps"][0]["args"][0])?;
            let citation = inspired
                .fragment_notes
                .first()
                .map(|(_, note)| note.clone())
                .ok_or_else(|| "missing prior citation".to_owned())?;
            let old_ref = citation
                .source
                .clone()
                .ok_or_else(|| "prior citation source missing".to_owned())?;
            Ok(steps[1]
                == json!([
                    [
                        fragment_annotation_json(&uncertain),
                        fragment_status_json(&SourceStatus::Unavailable(lost),)
                    ],
                    [
                        fragment_annotation_json(&citation),
                        fragment_status_json(&SourceStatus::Available(old_ref),)
                    ],
                ])
                && failed(
                    &steps[2],
                    TransferError::Pin(LifecycleError::UnknownNote("absent".to_owned())),
                ))
        }
        "PT71" => {
            let tagged = session(&vector["steps"][0]["args"][2])?;
            let single = session_ok(&steps[0])?;
            let singleton = session_ok(&steps[1])?;
            let tags = |session: &Session| {
                session
                    .origins
                    .iter()
                    .map(|origin| origin.request.tag.clone())
                    .collect::<Vec<_>>()
            };
            Ok(single.history.present == singleton.history.present
                && single.history.seq == tagged.history.seq + 1
                && tags(&single) == tags(&singleton))
        }
        "PT67" => {
            let tagged = session(&vector["steps"][0]["args"][2])?;
            let group = session_ok(&steps[0])?;
            let track = track_ok(&steps[1])?;
            Ok(group.history.seq == tagged.history.seq + 1
                && group
                    .origins
                    .iter()
                    .map(|origin| origin.request.tag.as_str())
                    .eq(["take", "bend"])
                && track
                    .patches
                    .iter()
                    .map(SvsPatch::pid)
                    .eq(["delta", "abs", "rel"]))
        }
        "PT68" => {
            let group = history(&vector["steps"][0]["args"])?;
            let before = history_ok(&steps[0])?;
            let after = history_ok(&steps[1])?;
            Ok(before.present == parent_state(&group)? && after.present == group.present)
        }
        "PT69" => Ok(failed(&steps[0], TransferError::EmptySelection)
            && failed(&steps[1], TransferError::AmbiguousTarget)),
        "PT70" => Ok(failed(
            &steps[0],
            TransferError::UnknownTag("missing".to_owned()),
        )),
        "PT56" => {
            let ids = array(&steps[0])?
                .iter()
                .map(|row| version(&row[0]))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ids == [0, 1, 2, 3, 4] && row_origins(&steps[0])? == steps[1])
        }
        "PT57" => {
            let ids = array(&steps[0])?
                .iter()
                .map(|row| version(&row[0]))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ids == [0, 1, 3])
        }
        "PT58" => Ok(steps[0] == json!([1, 3, 4])),
        "PT59" => Ok(steps[0] == json!([2, 4]) && steps[1] == json!([])),
        "PT60" => Ok(steps[0] == json!([]) && steps[1] == json!([])),
        "PT30" => Ok(actual_bool(&steps[0])?),
        "PT31" => {
            Ok(!actual_bool(&steps[0])? && actual_bool(&steps[1])? && !actual_bool(&steps[2])?)
        }
        "PT32" => Ok(!actual_bool(&steps[0])? && !actual_bool(&steps[1])?),
        "PT33" => Ok(failed(&steps[0], TransferError::InvalidTolerance)
            && failed(&steps[1], TransferError::StaleBase("copy".to_owned()))),
        "PT34" => Ok(failed(
            &steps[2],
            TransferError::CorrespondenceUnavailable("a".to_owned()),
        ) && failed(
            &steps[3],
            TransferError::CorrespondenceMismatch("b".to_owned()),
        )),
        "PT35" => {
            let track = track_ok(&steps[1])?;
            Ok(track.patches
                == [
                    duration("dur", "a", 96, &track)?,
                    duration("newDur", "b", 96, &track)?,
                ])
        }
        "PT36" => {
            let replaced = history(&vector["steps"][0]["args"])?;
            let reverted = history_ok(&steps[0])?;
            Ok(reverted.present == parent_state(&replaced)? && origins(&steps[1])?.len() == 1)
        }
        "PT37" => {
            let track = track_ok(&steps[1])?;
            Ok(track.patches
                == [
                    duration("dur", "a", 96, &track)?,
                    duration("newDur", "b", 97, &track)?,
                ]
                && failed(&steps[2], TransferError::Conflict(BigInt::from(0))))
        }
        _ => Err(format!("unsupported PinTransfer trace `{id}`")),
    }
}
