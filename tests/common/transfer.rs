//! PinTransfer 向量的 Session、来源、注解与 Generation 编解码。

use num_bigint::BigInt;
use parhelion::{
    editing::{
        annotation::{Annotation, SourceStatus},
        operation_archive::{OperationArchive, Origin as FactOrigin},
    },
    history::{NodeId, TreeNode},
    pin_lifecycle::{PinBase, ResolvedPin, SvsCommand, SvsWorkspace},
    pin_transfer::*,
    temporal::coord::Coord,
};
use serde_json::{Value, json};

use super::svs::*;
use super::{
    arguments, array, coord_json, coord_value, id_list, object, required, string, tag, tagged,
    tagged_arguments, version,
};

pub fn address(value: &Value) -> Result<Address, String> {
    let fields = object(value)?;
    Ok(Address {
        node: version(required(fields, "node")?)?,
        track: string(required(fields, "track")?)?,
        patch: string(required(fields, "patch")?)?,
    })
}

pub fn address_json(address: &Address) -> Value {
    json!({
        "node": address.node,
        "track": address.track,
        "patch": address.patch,
    })
}

pub fn point_kind(value: &Value) -> Result<PointKind, String> {
    match tagged(value)? {
        ("NeumeCore.PinTransfer.PointKind.absolutePitch", []) => Ok(PointKind::AbsolutePitch),
        ("NeumeCore.PinTransfer.PointKind.pitchOffset", []) => Ok(PointKind::PitchOffset),
        (name, _) => Err(format!("unknown PointKind constructor: `{name}`")),
    }
}

pub fn point_kind_json(kind: PointKind) -> Value {
    tag(
        match kind {
            PointKind::AbsolutePitch => "NeumeCore.PinTransfer.PointKind.absolutePitch",
            PointKind::PitchOffset => "NeumeCore.PinTransfer.PointKind.pitchOffset",
        },
        vec![],
    )
}

pub fn points(value: &Value) -> Result<Points, String> {
    array(value)?
        .iter()
        .map(|point| {
            let [offset, value] = arguments(point)?;
            Ok((super::big_int(offset)?, pitch_value(value)?))
        })
        .collect()
}

pub fn points_json(points: &Points) -> Value {
    Value::Array(
        points
            .iter()
            .map(|(offset, value)| json!([integer_json(offset), pitch_value_json(value)]))
            .collect(),
    )
}

pub fn coord_points(value: &Value) -> Result<Vec<(BigInt, Coord)>, String> {
    array(value)?
        .iter()
        .map(|entry| {
            let [offset, value] = arguments(entry)?;
            Ok((super::big_int(offset)?, coord_value(value)?))
        })
        .collect()
}

pub fn coord_points_json(points: &[(BigInt, Coord)]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|(offset, value)| json!([integer_json(offset), coord_json(value)]))
            .collect(),
    )
}

pub fn slice_value(value: &Value) -> Result<Slice, String> {
    let fields = object(value)?;
    Ok(Slice {
        kind: point_kind(required(fields, "kind")?)?,
        points: points(required(fields, "points")?)?,
    })
}

pub fn slice_json(slice: &Slice) -> Value {
    json!({"kind": point_kind_json(slice.kind), "points": points_json(&slice.points)})
}

pub fn mode(value: &Value) -> Result<Mode, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.PinTransfer.Mode.replace" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Mode::Replace)
        }
        "NeumeCore.PinTransfer.Mode.merge" => {
            let [tolerance] = tagged_arguments(value, name)?;
            Ok(Mode::Merge(coord_value(tolerance)?))
        }
        _ => Err(format!("unknown PinTransfer Mode constructor: `{name}`")),
    }
}

pub fn mode_json(mode: &Mode) -> Value {
    match mode {
        Mode::Replace => tag("NeumeCore.PinTransfer.Mode.replace", vec![]),
        Mode::Merge(tolerance) => tag(
            "NeumeCore.PinTransfer.Mode.merge",
            vec![coord_json(tolerance)],
        ),
    }
}

pub fn request(value: &Value) -> Result<Request, String> {
    let fields = object(value)?;
    Ok(Request {
        tag: string(required(fields, "tag")?)?,
        cursor: version(required(fields, "cursor")?)?,
        track: string(required(fields, "track")?)?,
        note: string(required(fields, "note")?)?,
        fresh: string(required(fields, "fresh")?)?,
        mode: mode(required(fields, "mode")?)?,
    })
}

pub fn request_json(request: &Request) -> Value {
    json!({
        "tag": request.tag,
        "cursor": request.cursor,
        "track": request.track,
        "note": request.note,
        "fresh": request.fresh,
        "mode": mode_json(&request.mode),
    })
}

pub fn requests(value: &Value) -> Result<Vec<Request>, String> {
    array(value)?.iter().map(request).collect()
}

pub fn transfer_origin(value: &Value) -> Result<TransferOrigin, String> {
    let fields = object(value)?;
    Ok(TransferOrigin {
        source: address(required(fields, "source")?)?,
        target: address(required(fields, "target")?)?,
        previous: match required(fields, "previous")? {
            Value::Null => None,
            value => Some(address(value)?),
        },
        request: request(required(fields, "request")?)?,
    })
}

pub fn transfer_origin_json(origin: &TransferOrigin) -> Value {
    json!({
        "source": address_json(&origin.source),
        "target": address_json(&origin.target),
        "previous": origin.previous.as_ref().map(address_json),
        "request": request_json(&origin.request),
    })
}

pub fn transfer_origins_json(origins: &[TransferOrigin]) -> Value {
    Value::Array(origins.iter().map(transfer_origin_json).collect())
}

pub fn tag_value(value: &Value) -> Result<Tag, String> {
    let fields = object(value)?;
    Ok(Tag {
        name: string(required(fields, "name")?)?,
        annotation: string(required(fields, "annotation")?)?,
        source: address(required(fields, "source")?)?,
        snapshot: workspace(required(fields, "snapshot")?)?,
    })
}

pub fn tag_json(tag: &Tag) -> Value {
    json!({
        "name": tag.name,
        "annotation": tag.annotation,
        "source": address_json(&tag.source),
        "snapshot": workspace_json(&tag.snapshot),
    })
}

pub fn fragment(value: &Value) -> Result<Fragment, String> {
    let fields = object(value)?;
    Ok(Fragment {
        track: string(required(fields, "track")?)?,
        notes: id_list(required(fields, "notes")?)?,
        channels: match required(fields, "channels")? {
            Value::Null => None,
            value => Some(
                array(value)?
                    .iter()
                    .map(pin_channel)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        },
    })
}

pub fn fragment_json(fragment: &Fragment) -> Value {
    json!({
        "track": fragment.track,
        "notes": fragment.notes,
        "channels": fragment.channels.as_ref().map(|channels| {
            channels.iter().copied().map(pin_channel_json).collect::<Vec<_>>()
        }),
    })
}

pub fn fragment_ref(value: &Value) -> Result<FragmentRef, String> {
    let fields = object(value)?;
    Ok(FragmentRef {
        node: version(required(fields, "node")?)?,
        fragment: fragment(required(fields, "fragment")?)?,
    })
}

pub fn fragment_ref_json(reference: &FragmentRef) -> Value {
    json!({"node": reference.node, "fragment": fragment_json(&reference.fragment)})
}

pub fn node_annotation(value: &Value) -> Result<Annotation<NodeId>, String> {
    let fields = object(value)?;
    Ok(Annotation {
        text: string(required(fields, "text")?)?,
        source: match required(fields, "source")? {
            Value::Null => None,
            value => Some(version(value)?),
        },
    })
}

pub fn node_annotation_json(annotation: &Annotation<NodeId>) -> Value {
    json!({"text": annotation.text, "source": annotation.source})
}

pub fn fragment_annotation(value: &Value) -> Result<Annotation<FragmentRef>, String> {
    let fields = object(value)?;
    Ok(Annotation {
        text: string(required(fields, "text")?)?,
        source: match required(fields, "source")? {
            Value::Null => None,
            value => Some(fragment_ref(value)?),
        },
    })
}

pub fn fragment_annotation_json(annotation: &Annotation<FragmentRef>) -> Value {
    json!({
        "text": annotation.text,
        "source": annotation.source.as_ref().map(fragment_ref_json),
    })
}

fn source_status_json<Ref>(status: &SourceStatus<Ref>, encode: impl Fn(&Ref) -> Value) -> Value {
    let prefix = "NeumeCore.Editing.SourceStatus";
    match status {
        SourceStatus::Unspecified => tag(&format!("{prefix}.unspecified"), vec![]),
        SourceStatus::Available(source) => {
            tag(&format!("{prefix}.available"), vec![encode(source)])
        }
        SourceStatus::Unavailable(source) => {
            tag(&format!("{prefix}.unavailable"), vec![encode(source)])
        }
    }
}

pub fn node_status_json(status: &SourceStatus<NodeId>) -> Value {
    source_status_json(status, |node| json!(node))
}

pub fn fragment_status_json(status: &SourceStatus<FragmentRef>) -> Value {
    source_status_json(status, fragment_ref_json)
}

fn node(value: &Value) -> Result<(NodeId, TreeNode<SvsWorkspace, SvsCommand>), String> {
    let [id, node] = arguments(value)?;
    let fields = object(node)?;
    let parent = required(fields, "parent")?;
    let record = required(fields, "record")?;
    let checkpoint = required(fields, "checkpoint")?;
    Ok((
        version(id)?,
        TreeNode {
            parent: if parent.is_null() {
                None
            } else {
                Some(version(parent)?)
            },
            record: if record.is_null() {
                None
            } else {
                Some(command(record)?)
            },
            checkpoint: if checkpoint.is_null() {
                None
            } else {
                Some(workspace(checkpoint)?)
            },
            label: optional_string(required(fields, "label")?)?,
        },
    ))
}

fn node_json(entry: &(NodeId, TreeNode<SvsWorkspace, SvsCommand>)) -> Value {
    let (id, node) = entry;
    json!([
        id,
        {
            "parent": node.parent,
            "record": node.record.as_ref().map(command_json),
            "checkpoint": node.checkpoint.as_ref().map(workspace_json),
            "label": node.label,
        }
    ])
}

fn archive(value: &Value) -> Result<OperationArchive<SvsWorkspace, SvsCommand>, String> {
    let fields = object(value)?;
    Ok(OperationArchive {
        nodes: array(required(fields, "nodes")?)?
            .iter()
            .map(node)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn archive_json(archive: &OperationArchive<SvsWorkspace, SvsCommand>) -> Value {
    json!({"nodes": archive.nodes.iter().map(node_json).collect::<Vec<_>>()})
}

pub fn session(value: &Value) -> Result<Session, String> {
    let fields = object(value)?;
    Ok(Session {
        history: history(required(fields, "history")?)?,
        tags: array(required(fields, "tags")?)?
            .iter()
            .map(tag_value)
            .collect::<Result<Vec<_>, _>>()?,
        origins: array(required(fields, "origins")?)?
            .iter()
            .map(transfer_origin)
            .collect::<Result<Vec<_>, _>>()?,
        archive: archive(required(fields, "archive")?)?,
        annotations: array(required(fields, "annotations")?)?
            .iter()
            .map(|entry| {
                let [subject, annotation] = arguments(entry)?;
                Ok((version(subject)?, node_annotation(annotation)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        fragment_notes: array(required(fields, "fragmentNotes")?)?
            .iter()
            .map(|entry| {
                let [subject, annotation] = arguments(entry)?;
                Ok((fragment_ref(subject)?, fragment_annotation(annotation)?))
            })
            .collect::<Result<Vec<_>, String>>()?,
    })
}

pub fn session_json(session: &Session) -> Value {
    json!({
        "history": history_json(&session.history),
        "tags": session.tags.iter().map(tag_json).collect::<Vec<_>>(),
        "origins": transfer_origins_json(&session.origins),
        "archive": archive_json(&session.archive),
        "annotations": session.annotations.iter().map(|(subject, annotation)| {
            json!([subject, node_annotation_json(annotation)])
        }).collect::<Vec<_>>(),
        "fragmentNotes": session.fragment_notes.iter().map(|(subject, annotation)| {
            json!([fragment_ref_json(subject), fragment_annotation_json(annotation)])
        }).collect::<Vec<_>>(),
    })
}

pub fn acceptance(value: &Value) -> Result<Acceptance, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.PinTransfer.Acceptance.exact" => {
            let [] = tagged_arguments(value, name)?;
            Ok(Acceptance::Exact)
        }
        "NeumeCore.PinTransfer.Acceptance.within" => {
            let [tolerance] = tagged_arguments(value, name)?;
            Ok(Acceptance::Within(coord_value(tolerance)?))
        }
        _ => Err(format!("unknown Acceptance constructor: `{name}`")),
    }
}

pub fn fact(value: &Value) -> Result<Fact, String> {
    let (name, _) = tagged(value)?;
    match name {
        "NeumeCore.PinTransfer.Fact.input" => {
            let [track, note, digest] = tagged_arguments(value, name)?;
            Ok(Fact::Input {
                track: string(track)?,
                note: string(note)?,
                digest: string(digest)?,
            })
        }
        "NeumeCore.PinTransfer.Fact.seed" => {
            let [stage, value] = tagged_arguments(value, name)?;
            Ok(Fact::Seed {
                stage: string(stage)?,
                value: version(value)?,
            })
        }
        "NeumeCore.PinTransfer.Fact.intervention" => {
            let [address_value] = tagged_arguments(value, name)?;
            Ok(Fact::Intervention(address(address_value)?))
        }
        "NeumeCore.PinTransfer.Fact.output" => {
            let [track, note, channel] = tagged_arguments(value, name)?;
            Ok(Fact::Output {
                track: string(track)?,
                note: string(note)?,
                channel: pin_channel(channel)?,
            })
        }
        _ => Err(format!("unknown Fact constructor: `{name}`")),
    }
}

pub fn fact_json(fact: &Fact) -> Value {
    let prefix = "NeumeCore.PinTransfer.Fact";
    match fact {
        Fact::Input {
            track,
            note,
            digest,
        } => tag(
            &format!("{prefix}.input"),
            vec![json!(track), json!(note), json!(digest)],
        ),
        Fact::Seed { stage, value } => {
            tag(&format!("{prefix}.seed"), vec![json!(stage), json!(value)])
        }
        Fact::Intervention(address) => tag(
            &format!("{prefix}.intervention"),
            vec![address_json(address)],
        ),
        Fact::Output {
            track,
            note,
            channel,
        } => tag(
            &format!("{prefix}.output"),
            vec![json!(track), json!(note), pin_channel_json(*channel)],
        ),
    }
}

pub fn facts_json(facts: &[Fact]) -> Value {
    Value::Array(facts.iter().map(fact_json).collect())
}

pub fn fact_origin_json(origin: FactOrigin) -> Value {
    let prefix = "NeumeCore.Editing.OperationArchive.Origin";
    match origin {
        FactOrigin::ChangedAt(node) => tag(&format!("{prefix}.changedAt"), vec![json!(node)]),
        FactOrigin::Baseline(node) => tag(&format!("{prefix}.baseline"), vec![json!(node)]),
        FactOrigin::Mismatch => tag(&format!("{prefix}.mismatch"), vec![]),
        FactOrigin::Unavailable => tag(&format!("{prefix}.unavailable"), vec![]),
        FactOrigin::Derived => tag(&format!("{prefix}.derived"), vec![]),
    }
}

pub fn input_origins_json(rows: &[(Fact, FactOrigin)]) -> Value {
    Value::Array(
        rows.iter()
            .map(|(fact, origin)| json!([fact_json(fact), fact_origin_json(*origin)]))
            .collect(),
    )
}

pub fn fragment_inputs_json(rows: &[(usize, Fact, FactOrigin)]) -> Value {
    Value::Array(
        rows.iter()
            .map(|(node, fact, origin)| json!([node, fact_json(fact), fact_origin_json(*origin)]))
            .collect(),
    )
}

pub fn resolved_pin_json(pin: &ResolvedPin) -> Value {
    json!({
        "patchId": pin.patch_id,
        "channel": pin_channel_json(pin.channel),
        "noteId": pin.note_id,
        "descriptor": descriptor_json(&pin.descriptor),
        "baseDigest": pin.base_digest,
        "anchorVersion": pin.anchor_version,
        "payload": pin_payload_json(&pin.payload),
    })
}

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.escape_default())
}

/// 与 Lean `reprStr` 的当前 PinBase 布局逐字节一致。
pub fn signature(base: &PinBase) -> String {
    match base {
        PinBase::ScoreRegionV1(base) => format!(
            "NeumeCore.PinLifecycle.PinBase.scoreRegionV1\n  {{ trackId := {}, noteId := {}, coordinates := {} }}",
            quoted(&base.track_id),
            quoted(&base.note_id),
            quoted(&base.coordinates),
        ),
        PinBase::PhonemeCorrespondenceV1(base) => {
            let members = base
                .members
                .iter()
                .map(|member| {
                    format!(
                        "{{ noteId := {}, lyric := {}, phonemes := {} }}",
                        quoted(&member.note_id),
                        member.lyric.as_ref().map_or_else(
                            || "none".to_owned(),
                            |value| { format!("some {}", quoted(value)) }
                        ),
                        member
                            .phonemes
                            .as_ref()
                            .map_or_else(|| "none".to_owned(), |value| format!("some {value:?}"),),
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "NeumeCore.PinLifecycle.PinBase.phonemeCorrespondenceV1\n  {{ trackId := {},\n    noteId := {},\n    unitHead := {},\n    members := [{}],\n    phonologyDigest := {} }}",
                quoted(&base.track_id),
                quoted(&base.note_id),
                quoted(&base.unit_head),
                members,
                base.phonology_digest.as_ref().map_or_else(
                    || "none".to_owned(),
                    |value| format!("some {}", quoted(value)),
                ),
            )
        }
    }
}

pub fn transfer_error_json(error: &TransferError) -> Value {
    let prefix = "NeumeCore.PinTransfer.Error";
    match error {
        TransferError::DuplicateTag(name) => {
            tag(&format!("{prefix}.duplicateTag"), vec![json!(name)])
        }
        TransferError::UnknownTag(name) => tag(&format!("{prefix}.unknownTag"), vec![json!(name)]),
        TransferError::History(error) => tag(
            &format!("{prefix}.history"),
            vec![history_error_json(error)],
        ),
        TransferError::Workspace(error) => tag(
            &format!("{prefix}.workspace"),
            vec![workspace_error_json(error)],
        ),
        TransferError::Pin(error) => {
            tag(&format!("{prefix}.pin"), vec![lifecycle_error_json(error)])
        }
        TransferError::Unsupported(id) => tag(&format!("{prefix}.unsupported"), vec![json!(id)]),
        TransferError::StaleBase(id) => tag(&format!("{prefix}.staleBase"), vec![json!(id)]),
        TransferError::AmbiguousTarget => tag(&format!("{prefix}.ambiguousTarget"), vec![]),
        TransferError::InvalidPoints => tag(&format!("{prefix}.invalidPoints"), vec![]),
        TransferError::InvalidTolerance => tag(&format!("{prefix}.invalidTolerance"), vec![]),
        TransferError::Conflict(offset) => {
            tag(&format!("{prefix}.conflict"), vec![integer_json(offset)])
        }
        TransferError::NotAtTip => tag(&format!("{prefix}.notAtTip"), vec![]),
        TransferError::ShortHistory => tag(&format!("{prefix}.shortHistory"), vec![]),
        TransferError::IncompatibleGrid => tag(&format!("{prefix}.incompatibleGrid"), vec![]),
        TransferError::CorrespondenceUnavailable(note) => tag(
            &format!("{prefix}.correspondenceUnavailable"),
            vec![json!(note)],
        ),
        TransferError::CorrespondenceMismatch(note) => tag(
            &format!("{prefix}.correspondenceMismatch"),
            vec![json!(note)],
        ),
        TransferError::DuplicateSegment(index) => {
            tag(&format!("{prefix}.duplicateSegment"), vec![json!(index)])
        }
        TransferError::NoParent(node) => tag(&format!("{prefix}.noParent"), vec![json!(node)]),
        TransferError::MissingObservation(node) => {
            tag(&format!("{prefix}.missingObservation"), vec![json!(node)])
        }
        TransferError::Incomparable => tag(&format!("{prefix}.incomparable"), vec![]),
        TransferError::EmptySelection => tag(&format!("{prefix}.emptySelection"), vec![]),
    }
}
