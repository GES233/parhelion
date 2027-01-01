use std::collections::BTreeMap;

use num_bigint::BigInt;
use parhelion::pin::PinNote;
use parhelion::pin_lifecycle::{
    PinPayload, SegmentDuration, derive_base, describe_payload_with_channels, pin_channel,
};
use parhelion::seam::{ChannelDecl, SeamInputSlot, SeamSchema, TrackSeam};
use parhelion_app::{
    AppError, GenerationGraphRef, LocalPoint, NewNote, NoteView, PinCheckReport, PinDraft, PinHost,
    PinIssueReason, PinStatus, PinUpsert, SourcePhonologyFn, SvsSession, TrackPhonemeProbe,
    TrackPhonemeProbeFn,
};
use parhelion_host::{WorkspaceScopedMinter, pin_base_digest};

fn slot(name: &str, vs: &str, source: Option<&str>) -> SeamInputSlot {
    SeamInputSlot {
        name: name.to_owned(),
        value_schema: vs.to_owned(),
        required: false,
        source: source.map(str::to_owned),
    }
}

fn seam_schema(inputs: Vec<SeamInputSlot>) -> SeamSchema {
    SeamSchema {
        id: "mix-seam".to_owned(),
        version: 1,
        inputs,
    }
}

fn default_schema() -> SeamSchema {
    seam_schema(vec![
        slot("dur_in", "dur/v1", Some("srcA")),
        slot("dur_b", "dur/v1", Some("srcB")),
        slot("dur_default", "dur/v1", None),
        slot("pitch_default", "pitch/v1", None),
        slot("pitch_b", "pitch/v1", Some("srcB")),
    ])
}

fn track_seam(routes: &[(&str, &str)]) -> TrackSeam {
    let mut channels: Vec<ChannelDecl> = Vec::new();
    let mut pairs = Vec::new();
    for (ch, target) in routes {
        let vs = if *ch == pin_channel::DURATION {
            "dur/v1"
        } else {
            "pitch/v1"
        };
        if !channels.iter().any(|c| c.id == *ch) {
            channels.push(ChannelDecl {
                id: (*ch).to_owned(),
                value_schema: vs.to_owned(),
            });
        }
        pairs.push(((*ch).to_owned(), (*target).to_owned()));
    }
    TrackSeam {
        schema_id: "mix-seam".to_owned(),
        schema_version: 1,
        channels,
        routes: pairs,
    }
}

fn pin_note(view: &NoteView) -> PinNote {
    PinNote {
        id: view.id.clone(),
        start_tick: view.start_tick,
        end_tick: view.end_tick,
        pitch: view.content.pitch.clone(),
        lyric: view.content.lyric.clone(),
        explicit_phonemes: view.content.explicit_phonemes.clone(),
        melisma_flag: view.content.melisma_flag,
    }
}

type SourceProbeBox = Box<dyn Fn(&str, &str, &[NoteView]) -> TrackPhonemeProbe>;
type SchemaLookupBox = Box<dyn Fn(&str, Option<GenerationGraphRef>) -> Option<SeamSchema>>;
type SourcePhBox = Box<dyn Fn(&str) -> Option<Option<String>>>;

struct HostKit {
    default_probe: TrackPhonemeProbeFn<'static>,
    source_probe: SourceProbeBox,
    schema_lookup: SchemaLookupBox,
    source_ph: SourcePhBox,
    mint: Box<dyn Fn(u64, u64) -> String>,
}

impl HostKit {
    fn new(schemas: BTreeMap<GenerationGraphRef, SeamSchema>) -> Self {
        let minter = WorkspaceScopedMinter::new("seam-app-test").unwrap();
        Self {
            default_probe: std::sync::Arc::new(|_, notes: &[NoteView]| {
                let mut out = TrackPhonemeProbe::default();
                for note in notes {
                    out.by_note
                        .insert(note.id.clone(), vec!["d0".to_owned(), "d1".to_owned()]);
                }
                out
            }),
            source_probe: Box::new(|_, source, notes| source_probe(source, notes)),
            schema_lookup: Box::new(move |_, graph_ref| {
                graph_ref.and_then(|r| schemas.get(&r).cloned())
            }),
            source_ph: Box::new(|s| match s {
                "srcA" => Some(Some("ph/srcA".to_owned())),
                "srcB" => Some(Some("ph/srcB".to_owned())),
                _ => None,
            }),
            mint: Box::new(move |seq, idx| minter.mint(seq, idx)),
        }
    }

    fn host(&self) -> PinHost<'_> {
        self.host_with(Some(&*self.source_ph), true)
    }

    fn host_with<'a>(
        &'a self,
        source_ph: Option<SourcePhonologyFn<'a>>,
        source_cb_enabled: bool,
    ) -> PinHost<'a> {
        PinHost {
            digest: &pin_base_digest,
            voicebank_digest: Some("vb/test"),
            phonology_digest: Some("ph/default"),
            phonemes: self.default_probe.clone(),
            seam_schema_for: Some(&*self.schema_lookup),
            source_phonology: source_ph,
            source_phonemes: if source_cb_enabled {
                Some(&*self.source_probe)
            } else {
                None
            },
            mint_id: &*self.mint,
        }
    }
}

fn source_probe(source: &str, notes: &[NoteView]) -> TrackPhonemeProbe {
    let mut out = TrackPhonemeProbe::default();
    for note in notes {
        let seq = match source {
            "srcA" => vec!["a0".to_owned(), "a1".to_owned()],
            "srcB" => vec!["b0".to_owned(), "b1".to_owned(), "b2".to_owned()],
            _ => Vec::new(),
        };
        out.by_note.insert(note.id.clone(), seq);
    }
    out
}

fn session_with_notes() -> SvsSession {
    let mut session = SvsSession::new("seam-ws", "lead", 480).unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n1", 0, 480, 60),
        )
        .unwrap();
    session
        .insert_note(
            session.history_pin(),
            "lead",
            NewNote::new("n2", 480, 960, 62),
        )
        .unwrap();
    session
}

fn duration_draft(index: u64, tick: i64) -> PinDraft {
    PinDraft::Duration {
        index,
        duration_tick: tick,
    }
}

fn expected_duration_digest(
    session: &SvsSession,
    phonology: &str,
    note_id: &str,
    index: u64,
    tick: i64,
) -> String {
    let view = session.snapshot();
    let notes: Vec<PinNote> = view
        .track("lead")
        .unwrap()
        .notes
        .iter()
        .map(pin_note)
        .collect();
    let payload = PinPayload::PhonemeDurationV2(vec![SegmentDuration {
        segment: parhelion::phonology::phonology_ref::SegmentRef {
            unit: note_id.to_owned(),
            member: 0,
            index,
        },
        duration_tick: BigInt::from(tick),
    }]);
    let desc =
        describe_payload_with_channels(pin_channel::DURATION, &payload, session.curve_channels())
            .unwrap();
    let base = derive_base(
        "lead",
        &notes,
        Some("vb/test"),
        Some(phonology),
        note_id,
        &desc,
    )
    .unwrap();
    pin_base_digest(&base)
}

trait ReportExt {
    fn pin_by_channel(&self, channel: &str) -> &parhelion_app::PinView;
}

impl ReportExt for PinCheckReport {
    fn pin_by_channel(&self, channel: &str) -> &parhelion_app::PinView {
        self.pins
            .iter()
            .find(|p| p.channel == channel)
            .unwrap_or_else(|| panic!("pin on channel {channel} present"))
    }
}

#[test]
fn a1_bind_track_seam_is_atomic_undoable_and_rejects_stale_or_invalid() {
    let mut session = session_with_notes();
    let graph1 = GenerationGraphRef {
        graph_id: 11,
        revision: 0,
    };
    let graph2 = GenerationGraphRef {
        graph_id: 12,
        revision: 3,
    };
    session
        .set_generation_graph(session.history_pin(), "lead", Some(graph1))
        .unwrap();
    let base_pin = session.history_pin();
    let base_nodes = session.history_nodes().len();

    let seam = track_seam(&[("duration", "dur_in")]);
    let bound = session
        .bind_track_seam(base_pin, "lead", Some(seam.clone()), Some(graph2))
        .unwrap();
    assert!(bound.changed);
    assert_eq!(session.history_nodes().len(), base_nodes + 1);
    let track = session.snapshot().track("lead").unwrap().clone();
    assert_eq!(track.seam.as_ref(), Some(&seam));
    assert_eq!(track.generation_graph, Some(graph2));

    session.undo(bound.history_pin).unwrap();
    let undone = session.snapshot().track("lead").unwrap().clone();
    assert_eq!(undone.seam, None);
    assert_eq!(undone.generation_graph, Some(graph1));

    session.redo(session.history_pin()).unwrap();
    assert_eq!(session.history_pin(), bound.history_pin);

    let before_noop = session.snapshot();
    let nodes_before_noop = session.history_nodes().len();
    let noop = session
        .bind_track_seam(bound.history_pin, "lead", Some(seam.clone()), Some(graph2))
        .unwrap();
    assert!(!noop.changed);
    assert_eq!(noop.history_pin, bound.history_pin);
    assert_eq!(session.history_nodes().len(), nodes_before_noop);
    assert_eq!(session.snapshot(), before_noop);

    let stale = session
        .bind_track_seam(base_pin, "lead", Some(seam.clone()), Some(graph2))
        .unwrap_err();
    assert_eq!(
        stale,
        AppError::StaleHistory {
            expected: base_pin,
            current: bound.history_pin,
        }
    );
    assert_eq!(session.snapshot(), before_noop);

    let mut bad = seam.clone();
    bad.schema_id.clear();
    assert!(matches!(
        session.set_track_seam(bound.history_pin, "lead", Some(bad.clone())),
        Err(AppError::Rejected(_))
    ));
    assert!(matches!(
        session.bind_track_seam(bound.history_pin, "lead", Some(bad), Some(graph1)),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(session.snapshot(), before_noop);

    let updated = session
        .set_track_seam(
            bound.history_pin,
            "lead",
            Some(track_seam(&[("duration", "dur_b")])),
        )
        .unwrap();
    assert!(updated.changed);
    assert_eq!(
        session.snapshot().track("lead").unwrap().generation_graph,
        Some(graph2)
    );
}

#[test]
fn a2_channel_sources_decide_digest_and_probe_and_undo_restores_binding() {
    let graph = GenerationGraphRef {
        graph_id: 21,
        revision: 0,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(graph, default_schema());
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    let seam_a = track_seam(&[
        (pin_channel::DURATION, "dur_in"),
        (pin_channel::PITCH, "pitch_default"),
    ]);
    session
        .bind_track_seam(
            session.history_pin(),
            "lead",
            Some(seam_a.clone()),
            Some(graph),
        )
        .unwrap();

    let host = kit.host();
    session
        .upsert_pin(
            session.history_pin(),
            "lead",
            "n1",
            duration_draft(0, 180),
            &host,
        )
        .unwrap();
    session
        .upsert_pin(
            session.history_pin(),
            "lead",
            "n1",
            PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(10, 60_000)]),
            &host,
        )
        .unwrap();

    let report_a = session.inspect_pins("lead", &host).unwrap();
    assert!(report_a.track_passed, "issues: {:?}", report_a.issues);
    assert_eq!(report_a.effective_count(), 2);
    let dur_a = report_a.pin_by_channel(pin_channel::DURATION);
    let expected_a = expected_duration_digest(&session, "ph/srcA", "n1", 0, 180);
    assert_eq!(
        dur_a.base_digest, expected_a,
        "挂载签名用 srcA phonology digest"
    );
    assert_ne!(
        dur_a.base_digest,
        expected_duration_digest(&session, "ph/srcB", "n1", 0, 180)
    );
    assert_ne!(
        dur_a.base_digest,
        expected_duration_digest(&session, "ph/default", "n1", 0, 180)
    );
    let saved_digest = dur_a.base_digest.clone();
    assert!(
        !session
            .upsert_pin(
                session.history_pin(),
                "lead",
                "n1",
                duration_draft(0, 180),
                &host,
            )
            .unwrap()
            .changed,
        "同来源同草稿幂等，证明挂载 digest 与检查 digest 一致"
    );

    // srcA probe 只有 2 个音素，index 2 不可表达而拒绝挂载
    let idx2_res = session.upsert_pin(
        session.history_pin(),
        "lead",
        "n1",
        duration_draft(2, 100),
        &host,
    );
    assert!(
        matches!(idx2_res, Err(AppError::Pin(_))),
        "idx2_res={idx2_res:?}"
    );

    // 切到 source = Some("srcB") 的槽位 dur_b：pin 底料失配进入复核，base_digest 不重签
    let seam_b = track_seam(&[
        (pin_channel::DURATION, "dur_b"),
        (pin_channel::PITCH, "pitch_default"),
    ]);
    session
        .set_track_seam(session.history_pin(), "lead", Some(seam_b))
        .unwrap();

    let report_b = session.inspect_pins("lead", &host).unwrap();
    assert!(!report_b.track_passed);
    let dur_b = report_b.pin_by_channel(pin_channel::DURATION);
    assert_eq!(dur_b.status, PinStatus::NeedsReview);
    assert_eq!(dur_b.reasons, vec![PinIssueReason::BaseChanged]);
    assert_eq!(dur_b.base_digest, saved_digest, "切来源绝不自动重签");
    assert_eq!(
        report_b.pin_by_channel(pin_channel::PITCH).status,
        PinStatus::Effective,
        "source=None 渠道仍用默认 digest/probe"
    );

    // srcB probe 有 3 个音素，index 2 现在可表达并按 srcB digest 重挂载
    session
        .upsert_pin(
            session.history_pin(),
            "lead",
            "n1",
            duration_draft(2, 100),
            &host,
        )
        .unwrap();
    let report_b2 = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(
        report_b2.pin_by_channel(pin_channel::DURATION).status,
        PinStatus::Effective
    );
    assert_eq!(
        report_b2.pin_by_channel(pin_channel::DURATION).base_digest,
        expected_duration_digest(&session, "ph/srcB", "n1", 2, 100)
    );

    // 第一次 undo 只撤销 index 2 重挂载（旧 index 0 pin 在 srcB 下仍失配），第二次 undo 连来源切回 srcA
    session.undo(session.history_pin()).unwrap();
    assert_eq!(
        session
            .inspect_pins("lead", &host)
            .unwrap()
            .pin_by_channel(pin_channel::DURATION)
            .status,
        PinStatus::NeedsReview
    );
    session.undo(session.history_pin()).unwrap();
    let dur_undo = session
        .inspect_pins("lead", &host)
        .unwrap()
        .pin_by_channel(pin_channel::DURATION)
        .clone();
    assert_eq!(dur_undo.status, PinStatus::Effective);
    assert_eq!(dur_undo.base_digest, saved_digest);
}

#[test]
fn a3_source_isolation_unknown_source_and_unrouted_channel_fail_explicitly() {
    let graph = GenerationGraphRef {
        graph_id: 31,
        revision: 0,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(graph, default_schema());
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    let seam = track_seam(&[
        (pin_channel::DURATION, "dur_in"),
        (pin_channel::PITCH, "pitch_b"),
    ]);
    session
        .bind_track_seam(
            session.history_pin(),
            "lead",
            Some(seam.clone()),
            Some(graph),
        )
        .unwrap();

    let failing_probe = |_: &str, source: &str, notes: &[NoteView]| {
        let mut out = source_probe(source, notes);
        if source == "srcA" {
            out.by_note.remove("n1");
            out.failed_notes
                .insert("n1".to_owned(), "srcA G2P 失败".to_owned());
            out.model_errors.push("srcA 模型探针失败".to_owned());
        }
        out
    };
    let healthy_host = kit.host();
    let host = PinHost {
        source_phonemes: Some(&failing_probe),
        ..kit.host()
    };

    session
        .upsert_pins(
            session.history_pin(),
            vec![
                PinUpsert::new("lead", "n1", duration_draft(0, 150)),
                PinUpsert::new(
                    "lead",
                    "n1",
                    PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(20, 60_100)]),
                ),
            ],
            &healthy_host,
        )
        .unwrap();

    let report = session.inspect_pins("lead", &host).unwrap();
    assert!(!report.track_passed);
    let dur_pin = report.pin_by_channel(pin_channel::DURATION);
    assert_ne!(dur_pin.status, PinStatus::Effective);
    assert!(matches!(
        dur_pin.reasons.first(),
        Some(PinIssueReason::ModelProbe(msg)) if msg == "srcA G2P 失败"
    ));
    let pitch_pin = report.pin_by_channel(pin_channel::PITCH);
    assert_eq!(
        pitch_pin.status,
        PinStatus::Effective,
        "srcA 失败不连坐 srcB pin"
    );
    assert_eq!(report.lowered_score_pitch.len(), 1, "srcB lowering 仍生效");
    assert!(report.issues.iter().any(|issue| {
        issue.patch_id.is_none()
            && matches!(&issue.reason, PinIssueReason::ModelProbe(m) if m == "srcA 模型探针失败")
    }));

    // 显式来源缺 source_phonology 键：不得回退默认 phonology_digest
    let missing_key_ph = |s: &str| {
        if s == "srcB" {
            Some(Some("ph/srcB".to_owned()))
        } else {
            None
        }
    };
    let host_missing_key = kit.host_with(Some(&missing_key_ph), true);
    let report_missing = session.inspect_pins("lead", &host_missing_key).unwrap();
    let dur_missing = report_missing.pin_by_channel(pin_channel::DURATION);
    assert_eq!(
        dur_missing.reasons,
        vec![PinIssueReason::UnknownSeamSource("srcA".to_owned())]
    );
    assert_ne!(dur_missing.status, PinStatus::Effective);
    assert_eq!(
        report_missing.pin_by_channel(pin_channel::PITCH).status,
        PinStatus::Effective
    );
    let before = session.snapshot();
    assert!(matches!(
        session.upsert_pin(
            session.history_pin(),
            "lead",
            "n2",
            duration_draft(0, 100),
            &host_missing_key,
        ),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(session.snapshot(), before, "未知来源 upsert 失败不落历史边");

    // source_phonology 回调整个缺失也不得回退
    let no_source_cb = kit.host_with(None, true);
    assert!(matches!(
        session.upsert_pin(
            session.history_pin(),
            "lead",
            "n2",
            duration_draft(0, 100),
            &no_source_cb,
        ),
        Err(AppError::Rejected(_))
    ));
    // source_phonemes 缺失时用 unsupported probe 而不是默认 host.phonemes
    let no_source_probe_cb = kit.host_with(Some(&*kit.source_ph), false);
    let report_no_src_probe = session.inspect_pins("lead", &no_source_probe_cb).unwrap();
    assert_ne!(
        report_no_src_probe
            .pin_by_channel(pin_channel::DURATION)
            .status,
        PinStatus::Effective,
        "report_no_src_probe={report_no_src_probe:#?}"
    );

    // 未声明/未接线 channel 上的 pin：不悄悄按默认来源生效
    let only_duration_seam = track_seam(&[(pin_channel::DURATION, "dur_default")]);
    session
        .set_track_seam(session.history_pin(), "lead", Some(only_duration_seam))
        .unwrap();
    let report_unrouted = session.inspect_pins("lead", &healthy_host).unwrap();
    let pitch_unrouted = report_unrouted.pin_by_channel(pin_channel::PITCH);
    assert_ne!(pitch_unrouted.status, PinStatus::Effective);
    assert_eq!(
        pitch_unrouted.reasons,
        vec![PinIssueReason::SeamChannelUnrouted(
            pin_channel::PITCH.to_owned()
        )]
    );
    assert!(matches!(
        session.upsert_pin(
            session.history_pin(),
            "lead",
            "n2",
            PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 60_000)]),
            &healthy_host,
        ),
        Err(AppError::Rejected(_))
    ));

    // schema 缺失：显式失败，不退回轨道默认 digest/probe
    let no_schema_host = PinHost {
        seam_schema_for: None,
        ..kit.host()
    };
    let report_no_schema = session.inspect_pins("lead", &no_schema_host).unwrap();
    assert!(!report_no_schema.track_passed);
    assert!(report_no_schema.pins.iter().all(|p| matches!(
        p.reasons.first(),
        Some(PinIssueReason::SeamSchemaUnavailable(_))
    )));
    assert!(report_no_schema.lowered_durations.is_empty());
    assert!(matches!(
        session.upsert_pin(
            session.history_pin(),
            "lead",
            "n2",
            duration_draft(0, 100),
            &no_schema_host,
        ),
        Err(AppError::Rejected(_))
    ));
}

#[test]
fn a4_inspect_pins_at_uses_historical_graph_reference_schema() {
    let g1 = GenerationGraphRef {
        graph_id: 41,
        revision: 1,
    };
    let g2 = GenerationGraphRef {
        graph_id: 41,
        revision: 2,
    };
    // 两份 schema 只有槽位 source 不同（id/version/slot 名/value_schema 完全一致）
    let mut schemas = BTreeMap::new();
    schemas.insert(
        g1,
        seam_schema(vec![slot("dur_in", "dur/v1", Some("srcA"))]),
    );
    schemas.insert(
        g2,
        seam_schema(vec![slot("dur_in", "dur/v1", Some("srcB"))]),
    );
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    let seam = track_seam(&[(pin_channel::DURATION, "dur_in")]);
    session
        .bind_track_seam(session.history_pin(), "lead", Some(seam.clone()), Some(g1))
        .unwrap();
    let host = kit.host();
    session
        .upsert_pin(
            session.history_pin(),
            "lead",
            "n1",
            duration_draft(0, 160),
            &host,
        )
        .unwrap();
    let historical_pin = session.history_pin();
    let base_signed = session.inspect_pins("lead", &host).unwrap().pins[0]
        .base_digest
        .clone();

    session
        .bind_track_seam(session.history_pin(), "lead", Some(seam.clone()), Some(g2))
        .unwrap();

    let current = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(current.pins[0].status, PinStatus::NeedsReview);
    assert_eq!(current.pins[0].reasons, vec![PinIssueReason::BaseChanged]);
    assert_eq!(current.pins[0].base_digest, base_signed);

    let past = session
        .inspect_pins_at(historical_pin, "lead", &host)
        .unwrap();
    assert_eq!(past.pins[0].status, PinStatus::Effective);
    assert_eq!(past.pins[0].base_digest, base_signed);
    assert_eq!(
        session
            .snapshot_at(historical_pin)
            .unwrap()
            .track("lead")
            .unwrap()
            .generation_graph,
        Some(g1)
    );
}

#[test]
fn a5_archive_restores_seam_history_without_host_and_repatch_uses_source_digest() {
    let graph = GenerationGraphRef {
        graph_id: 51,
        revision: 0,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(graph, default_schema());
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    let seam = track_seam(&[
        (pin_channel::DURATION, "dur_in"),
        (pin_channel::PITCH, "pitch_b"),
    ]);
    session
        .bind_track_seam(
            session.history_pin(),
            "lead",
            Some(seam.clone()),
            Some(graph),
        )
        .unwrap();
    let host = kit.host();
    session
        .upsert_pins(
            session.history_pin(),
            vec![
                PinUpsert::new("lead", "n1", duration_draft(0, 170)),
                PinUpsert::new(
                    "lead",
                    "n2",
                    PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 62_000)]),
                ),
            ],
            &host,
        )
        .unwrap();

    let archive = session.archive();
    let mut restored = SvsSession::from_archive(archive).unwrap();
    assert_eq!(restored, session);
    assert_eq!(restored.snapshot().track("lead").unwrap().seam, Some(seam));

    let bare_host = PinHost {
        seam_schema_for: None,
        source_phonology: None,
        source_phonemes: None,
        ..kit.host()
    };
    let bare_report = restored.inspect_pins("lead", &bare_host).unwrap();
    assert!(!bare_report.track_passed);
    assert_eq!(bare_report.effective_count(), 0);

    assert_eq!(
        restored.inspect_pins("lead", &host).unwrap(),
        session.inspect_pins("lead", &host).unwrap()
    );

    // 改词使 pin 底料变化后重适配：各按本来源 digest 重签，一次 undo 恢复
    let mut content = restored
        .snapshot()
        .note("lead", "n1")
        .unwrap()
        .content
        .clone();
    content.lyric = Some("新词".to_owned());
    restored
        .update_note(restored.history_pin(), "lead", "n1", content)
        .unwrap();
    let ids: Vec<String> = restored
        .inspect_pins("lead", &host)
        .unwrap()
        .pins
        .iter()
        .map(|p| p.id.clone())
        .collect();
    let preview = restored
        .preview_repatch(restored.history_pin(), "lead", &ids, &host)
        .unwrap();
    assert_eq!(preview.applicable_count, 2, "{preview:?}");
    let nodes_before = restored.history_nodes().len();
    let outcome = restored
        .apply_repatch(restored.history_pin(), "lead", &ids, &host)
        .unwrap();
    assert!(outcome.edit.changed);
    assert_eq!(restored.history_nodes().len(), nodes_before + 1);
    let after_repatch = restored.inspect_pins("lead", &host).unwrap();
    assert!(
        after_repatch
            .pins
            .iter()
            .all(|p| p.status == PinStatus::Effective),
        "after repatch: {:?}",
        after_repatch.issues
    );
    restored.undo(restored.history_pin()).unwrap();
}
