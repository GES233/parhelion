//! 接缝 Schema 校验、来源槽解析与轨道接缝绑定历史操作。
//!
//! `TrackSeam` 存于 `SvsExtras.seam` 随 `History` 回退；`SeamSchema` 作为纯数据参数传入。

#![allow(clippy::too_many_arguments)]

use crate::{
    editing::{command::execute_replay_default, track::TrackKind, workspace::WorkspaceError},
    history::{HistoryError, NodeId},
    pin::{Descriptor, PinNote},
    pin_lifecycle::{
        GenerationGraphRef, LifecycleError, PinBase, SvsCommand, SvsExtras, SvsHistory,
        SvsWorkspace, derive_base,
    },
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChannelDecl {
    pub id: String,
    pub value_schema: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SeamInputSlot {
    pub name: String,
    pub value_schema: String,
    pub required: bool,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SeamSchema {
    pub id: String,
    pub version: u64,
    pub inputs: Vec<SeamInputSlot>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TrackSeam {
    pub schema_id: String,
    pub schema_version: u64,
    pub channels: Vec<ChannelDecl>,
    pub routes: Vec<(String, String)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeamIssue {
    EmptyTrackSchemaId,
    EmptySchemaId,
    SchemaIdMismatch {
        expected: String,
        actual: String,
    },
    SchemaVersionMismatch {
        expected: u64,
        actual: u64,
    },
    EmptySlotName,
    DuplicateSlot(String),
    SlotValueSchemaEmpty(String),
    EmptyChannelId,
    DuplicateChannel(String),
    ChannelValueSchemaEmpty(String),
    UnknownRouteChannel(String),
    DuplicateRouteChannel(String),
    DuplicateRouteTarget(String),
    UnknownTargetSlot(String),
    ValueSchemaMismatch {
        channel: String,
        slot: String,
        expected: String,
        actual: String,
    },
    MissingRequiredSlot(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeamError {
    UnknownChannel(String),
    UnroutedChannel(String),
    UnknownSlot(String),
    UnknownSource(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedRoute {
    pub channel: String,
    pub slot: String,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    History(HistoryError<WorkspaceError>),
    NotVocal(String),
    InvalidSeam(Vec<SeamIssue>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BaseError {
    Resolution(SeamError),
    Lifecycle(LifecycleError),
}

pub fn validate_schema(schema: &SeamSchema) -> Vec<SeamIssue> {
    let mut issues = Vec::new();
    if schema.id.is_empty() {
        issues.push(SeamIssue::EmptySchemaId);
    }
    let mut seen: Vec<&str> = Vec::new();
    for slot in &schema.inputs {
        if slot.name.is_empty() {
            issues.push(SeamIssue::EmptySlotName);
        }
        if slot.value_schema.is_empty() {
            issues.push(SeamIssue::SlotValueSchemaEmpty(slot.name.clone()));
        }
        if !slot.name.is_empty() && seen.contains(&slot.name.as_str()) {
            issues.push(SeamIssue::DuplicateSlot(slot.name.clone()));
        }
        seen.push(&slot.name);
    }
    issues
}

pub fn validate_track_seam(seam: &TrackSeam) -> Vec<SeamIssue> {
    let mut issues = Vec::new();
    if seam.schema_id.is_empty() {
        issues.push(SeamIssue::EmptyTrackSchemaId);
    }
    let mut seen_channels: Vec<&str> = Vec::new();
    for channel in &seam.channels {
        if channel.id.is_empty() {
            issues.push(SeamIssue::EmptyChannelId);
        }
        if channel.value_schema.is_empty() {
            issues.push(SeamIssue::ChannelValueSchemaEmpty(channel.id.clone()));
        }
        if !channel.id.is_empty() && seen_channels.contains(&channel.id.as_str()) {
            issues.push(SeamIssue::DuplicateChannel(channel.id.clone()));
        }
        seen_channels.push(&channel.id);
    }
    let mut seen_routes: Vec<&str> = Vec::new();
    let mut seen_targets: Vec<&str> = Vec::new();
    for (ch, target) in &seam.routes {
        if !seam.channels.iter().any(|c| &c.id == ch) {
            issues.push(SeamIssue::UnknownRouteChannel(ch.clone()));
        }
        if seen_routes.contains(&ch.as_str()) {
            issues.push(SeamIssue::DuplicateRouteChannel(ch.clone()));
        }
        if seen_targets.contains(&target.as_str()) {
            issues.push(SeamIssue::DuplicateRouteTarget(target.clone()));
        }
        seen_routes.push(ch);
        seen_targets.push(target);
    }
    issues
}

pub fn check_compatibility(seam: &TrackSeam, schema: &SeamSchema) -> Vec<SeamIssue> {
    let mut issues = validate_track_seam(seam);
    issues.extend(validate_schema(schema));
    if seam.schema_id != schema.id {
        issues.push(SeamIssue::SchemaIdMismatch {
            expected: seam.schema_id.clone(),
            actual: schema.id.clone(),
        });
    }
    if seam.schema_version != schema.version {
        issues.push(SeamIssue::SchemaVersionMismatch {
            expected: seam.schema_version,
            actual: schema.version,
        });
    }
    for (ch, target) in &seam.routes {
        match schema.inputs.iter().find(|s| &s.name == target) {
            None => issues.push(SeamIssue::UnknownTargetSlot(target.clone())),
            Some(slot) => {
                if let Some(decl) = seam.channels.iter().find(|c| &c.id == ch) {
                    if decl.value_schema != slot.value_schema {
                        issues.push(SeamIssue::ValueSchemaMismatch {
                            channel: ch.clone(),
                            slot: target.clone(),
                            expected: decl.value_schema.clone(),
                            actual: slot.value_schema.clone(),
                        });
                    }
                }
            }
        }
    }
    for slot in &schema.inputs {
        if slot.required && !seam.routes.iter().any(|r| r.1 == slot.name) {
            issues.push(SeamIssue::MissingRequiredSlot(slot.name.clone()));
        }
    }
    issues
}

pub fn resolve_routes(
    seam: &TrackSeam,
    schema: &SeamSchema,
) -> Result<Vec<ResolvedRoute>, Vec<SeamIssue>> {
    let issues = check_compatibility(seam, schema);
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(seam
        .routes
        .iter()
        .map(|(ch, target)| ResolvedRoute {
            channel: ch.clone(),
            slot: target.clone(),
            source: schema
                .inputs
                .iter()
                .find(|s| &s.name == target)
                .and_then(|s| s.source.clone()),
        })
        .collect())
}

pub fn resolve_slot_source(
    seam: &TrackSeam,
    schema: &SeamSchema,
    channel_id: &str,
) -> Result<Option<String>, SeamError> {
    if !seam.channels.iter().any(|c| c.id == channel_id) {
        return Err(SeamError::UnknownChannel(channel_id.to_owned()));
    }
    let (_, target) = seam
        .routes
        .iter()
        .find(|(ch, _)| ch == channel_id)
        .ok_or_else(|| SeamError::UnroutedChannel(channel_id.to_owned()))?;
    let slot = schema
        .inputs
        .iter()
        .find(|s| &s.name == target)
        .ok_or_else(|| SeamError::UnknownSlot(target.clone()))?;
    Ok(slot.source.clone())
}

pub fn resolve_probe_source(
    seam: &TrackSeam,
    schema: &SeamSchema,
    channel_id: &str,
) -> Result<Option<String>, SeamError> {
    resolve_slot_source(seam, schema, channel_id)
}

pub fn resolve_phonology_digest(
    seam: &TrackSeam,
    schema: &SeamSchema,
    channel_id: &str,
    default_phonology: Option<&str>,
    source_phonology: &[(String, Option<String>)],
) -> Result<Option<String>, SeamError> {
    match resolve_slot_source(seam, schema, channel_id)? {
        None => Ok(default_phonology.map(str::to_owned)),
        Some(source_name) => match source_phonology.iter().find(|(key, _)| *key == source_name) {
            Some((_, digest)) => Ok(digest.clone()),
            None => Err(SeamError::UnknownSource(source_name)),
        },
    }
}

pub fn vocal_extras<'a>(
    workspace: &'a SvsWorkspace,
    track_id: &str,
) -> Result<&'a SvsExtras, Error> {
    let track = workspace
        .fetch_track(track_id)
        .map_err(|reason| Error::History(HistoryError::ExecFailed(reason)))?;
    if track.kind != TrackKind::Vocal {
        return Err(Error::NotVocal(track_id.to_owned()));
    }
    Ok(&track.extras)
}

pub fn read(workspace: &SvsWorkspace, track_id: &str) -> Result<Option<TrackSeam>, Error> {
    Ok(vocal_extras(workspace, track_id)?.seam.clone())
}

pub fn target_issues(target: &Option<TrackSeam>) -> Vec<SeamIssue> {
    target.as_ref().map(validate_track_seam).unwrap_or_default()
}

pub fn set(
    history: &SvsHistory,
    expected: NodeId,
    track_id: &str,
    target: Option<TrackSeam>,
) -> Result<SvsHistory, Error> {
    let extras = vocal_extras(&history.present, track_id)?;
    history.check_pin(Some(expected)).map_err(Error::History)?;
    let issues = target_issues(&target);
    if !issues.is_empty() {
        return Err(Error::InvalidSeam(issues));
    }
    if extras.seam == target {
        return Ok(history.clone());
    }
    let label = "SetTrackSeam".to_owned();
    let command = SvsCommand::PutTrackExtras {
        track_id: track_id.to_owned(),
        extras: SvsExtras {
            seam: target,
            ..extras.clone()
        },
        label: label.clone(),
    };
    history
        .run(
            execute_replay_default,
            &command,
            Some(expected),
            Some(label),
        )
        .map_err(Error::History)
}

pub fn bind(
    history: &SvsHistory,
    expected: NodeId,
    track_id: &str,
    target_seam: Option<TrackSeam>,
    target_graph: Option<GenerationGraphRef>,
) -> Result<SvsHistory, Error> {
    let extras = vocal_extras(&history.present, track_id)?;
    history.check_pin(Some(expected)).map_err(Error::History)?;
    let issues = target_issues(&target_seam);
    if !issues.is_empty() {
        return Err(Error::InvalidSeam(issues));
    }
    if extras.seam == target_seam && extras.generation_graph == target_graph {
        return Ok(history.clone());
    }
    let label = "BindTrackSeam".to_owned();
    let command = SvsCommand::PutTrackExtras {
        track_id: track_id.to_owned(),
        extras: SvsExtras {
            seam: target_seam,
            generation_graph: target_graph,
            ..extras.clone()
        },
        label: label.clone(),
    };
    history
        .run(
            execute_replay_default,
            &command,
            Some(expected),
            Some(label),
        )
        .map_err(Error::History)
}

pub fn derive_channel_base(
    seam: &TrackSeam,
    seam_schema: &SeamSchema,
    channel_id: &str,
    track_id: &str,
    notes: &[PinNote],
    voicebank_digest: Option<&str>,
    default_phonology: Option<&str>,
    source_phonology: &[(String, Option<String>)],
    note_id: &str,
    desc: &Descriptor,
) -> Result<PinBase, BaseError> {
    let ph_digest = resolve_phonology_digest(
        seam,
        seam_schema,
        channel_id,
        default_phonology,
        source_phonology,
    )
    .map_err(BaseError::Resolution)?;
    derive_base(
        track_id,
        notes,
        voicebank_digest,
        ph_digest.as_deref(),
        note_id,
        desc,
    )
    .map_err(BaseError::Lifecycle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editing::track::TrackKind,
        history::{DEFAULT_CHECKPOINT_INTERVAL, DEFAULT_MAX_EDGES},
        pin::{BaseSchema, Carrier, Descriptor, PayloadSchema},
        pin_lifecycle::GenerationGraphRef,
        pitch::Pitch,
    };

    fn decl(id: &str, schema: &str) -> ChannelDecl {
        ChannelDecl {
            id: id.to_owned(),
            value_schema: schema.to_owned(),
        }
    }

    fn slot(name: &str, value_schema: &str, required: bool, source: Option<&str>) -> SeamInputSlot {
        SeamInputSlot {
            name: name.to_owned(),
            value_schema: value_schema.to_owned(),
            required,
            source: source.map(str::to_owned),
        }
    }

    fn schema_a() -> SeamSchema {
        SeamSchema {
            id: "mix-seam".to_owned(),
            version: 1,
            inputs: vec![
                slot("pitch_in", "value_points_v1", true, Some("slotA")),
                slot("dur_in", "phoneme_duration_v2", true, Some("slotB")),
                slot("tension_in", "value_points_v1", false, None),
            ],
        }
    }

    fn seam_a() -> TrackSeam {
        TrackSeam {
            schema_id: "mix-seam".to_owned(),
            schema_version: 1,
            channels: vec![
                decl("pitch", "value_points_v1"),
                decl("duration", "phoneme_duration_v2"),
            ],
            routes: vec![
                ("pitch".to_owned(), "pitch_in".to_owned()),
                ("duration".to_owned(), "dur_in".to_owned()),
            ],
        }
    }

    fn source_ph(entries: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn phonology_digest_distinguishes_missing_key_from_explicit_none() {
        let seam = seam_a();
        let schema = schema_a();
        let default_ph = Some("ph/default");

        let with_none = source_ph(&[("slotA", Some("ph/a")), ("slotB", None)]);
        assert_eq!(
            resolve_phonology_digest(&seam, &schema, "duration", default_ph, &with_none),
            Ok(None)
        );
        assert_eq!(
            resolve_phonology_digest(&seam, &schema, "pitch", default_ph, &with_none),
            Ok(Some("ph/a".to_owned()))
        );

        let missing_key = source_ph(&[("otherSlot", Some("ph/x"))]);
        assert_eq!(
            resolve_phonology_digest(&seam, &schema, "pitch", default_ph, &missing_key),
            Err(SeamError::UnknownSource("slotA".to_owned()))
        );

        let unrouted = TrackSeam {
            routes: Vec::new(),
            ..seam
        };
        assert_eq!(
            resolve_phonology_digest(&unrouted, &schema, "pitch", default_ph, &with_none),
            Err(SeamError::UnroutedChannel("pitch".to_owned()))
        );
    }

    #[test]
    fn phonology_digest_uses_default_only_when_slot_source_is_none() {
        let mut seam = seam_a();
        seam.channels.push(decl("expr", "value_points_v1"));
        seam.routes
            .push(("expr".to_owned(), "tension_in".to_owned()));
        let sources = source_ph(&[("slotA", Some("ph/a"))]);
        assert_eq!(
            resolve_phonology_digest(&seam, &schema_a(), "expr", Some("ph/default"), &sources),
            Ok(Some("ph/default".to_owned()))
        );
        assert_eq!(resolve_probe_source(&seam, &schema_a(), "expr"), Ok(None));
    }

    #[test]
    fn compatibility_aggregates_in_lean_order_without_short_circuit() {
        let seam = TrackSeam {
            schema_id: "other".to_owned(),
            schema_version: 9,
            channels: vec![decl("pitch", "value_points_v1"), decl("pitch", "")],
            routes: vec![
                ("pitch".to_owned(), "missing_a".to_owned()),
                ("pitch".to_owned(), "missing_b".to_owned()),
            ],
        };
        let schema = SeamSchema {
            id: "mix-seam".to_owned(),
            version: 1,
            inputs: vec![slot("req", "value_points_v1", true, None)],
        };
        assert_eq!(
            check_compatibility(&seam, &schema),
            vec![
                SeamIssue::ChannelValueSchemaEmpty("pitch".to_owned()),
                SeamIssue::DuplicateChannel("pitch".to_owned()),
                SeamIssue::DuplicateRouteChannel("pitch".to_owned()),
                SeamIssue::SchemaIdMismatch {
                    expected: "other".to_owned(),
                    actual: "mix-seam".to_owned(),
                },
                SeamIssue::SchemaVersionMismatch {
                    expected: 9,
                    actual: 1,
                },
                SeamIssue::UnknownTargetSlot("missing_a".to_owned()),
                SeamIssue::UnknownTargetSlot("missing_b".to_owned()),
                SeamIssue::MissingRequiredSlot("req".to_owned()),
            ]
        );
    }

    fn vocal_history(extras: SvsExtras) -> SvsHistory {
        let mut workspace =
            SvsWorkspace::empty("w".to_owned(), (), SvsExtras::default(), 480, None);
        workspace = workspace
            .add_track(crate::pin_lifecycle::SvsTrack::new(
                "lead".to_owned(),
                TrackKind::Vocal,
                (),
                extras,
            ))
            .expect("add lead track");
        SvsHistory::new(workspace, DEFAULT_CHECKPOINT_INTERVAL, DEFAULT_MAX_EDGES)
    }

    #[test]
    fn bind_commits_one_edge_and_undo_restores_seam_graph_and_extras() {
        let graph_base = GenerationGraphRef {
            graph_id: 3,
            revision: 1,
        };
        let graph_b = GenerationGraphRef {
            graph_id: 7,
            revision: 2,
        };
        let h0 = vocal_history(SvsExtras {
            unimplemented: vec!["kept".to_owned()],
            generation_graph: Some(graph_base),
            seam: None,
        });
        let h1 = set(&h0, h0.cursor, "lead", Some(seam_a())).expect("set seam");
        assert_eq!((h1.seq, h1.cursor), (1, 1));

        let mut seam_b = seam_a();
        seam_b.schema_version = 2;
        let h2 = bind(&h1, h1.cursor, "lead", Some(seam_b.clone()), Some(graph_b))
            .expect("bind seam and graph");
        assert_eq!((h2.seq, h2.cursor), (2, 2));

        let back = h2.undo(execute_replay_default).expect("undo bind");
        assert_eq!(back.cursor, 1);
        assert_eq!(back.present, h1.present);
        let extras = vocal_extras(&back.present, "lead").unwrap();
        assert_eq!(extras.seam.as_ref(), Some(&seam_a()));
        assert_eq!(extras.generation_graph, Some(graph_base));
        assert_eq!(extras.unimplemented, vec!["kept".to_owned()]);

        // stale no-op 也必须拒绝
        assert_eq!(
            bind(&h2, h1.cursor, "lead", Some(seam_b.clone()), Some(graph_b)),
            Err(Error::History(HistoryError::StalePin {
                pin: 1,
                current: 2
            }))
        );
        // 未变化不落边
        let noop = set(&back, back.cursor, "lead", Some(seam_a())).expect("no-op set");
        assert_eq!(noop, back);

        // 非法 seam 不落边且不依赖 pin 之后的写入
        let bad = TrackSeam {
            schema_id: String::new(),
            ..seam_a()
        };
        assert_eq!(
            set(&h2, h2.cursor, "lead", Some(bad)),
            Err(Error::InvalidSeam(vec![SeamIssue::EmptyTrackSchemaId]))
        );
        assert_eq!(
            vocal_extras(&h2.present, "lead").unwrap().seam.as_ref(),
            Some(&seam_b)
        );
    }

    #[test]
    fn derive_channel_base_uses_resolved_digest_for_correspondence() {
        let desc = Descriptor {
            payload_schema: PayloadSchema::from("phonemeDurationV2"),
            base_schema: BaseSchema::from("phonemeCorrespondenceV1"),
            carrier: Carrier::from("correspondence"),
        };
        let notes = vec![PinNote {
            id: "n1".to_owned(),
            start_tick: 0,
            end_tick: 480,
            pitch: Pitch::Midi(crate::temporal::coord::Coord::from_integer(60.into())),
            lyric: Some("あ".to_owned()),
            explicit_phonemes: None,
            melisma_flag: false,
        }];
        let sources = source_ph(&[("slotA", Some("ph/digestA")), ("slotB", Some("ph/digestB"))]);
        let base_a = derive_channel_base(
            &seam_a(),
            &schema_a(),
            "pitch",
            "lead",
            &notes,
            None,
            Some("ph/default"),
            &sources,
            "n1",
            &desc,
        )
        .unwrap();
        let base_b = derive_channel_base(
            &seam_a(),
            &schema_a(),
            "duration",
            "lead",
            &notes,
            None,
            Some("ph/default"),
            &sources,
            "n1",
            &desc,
        )
        .unwrap();
        assert_ne!(base_a, base_b);
    }
}
