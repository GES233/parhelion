use std::collections::BTreeMap;

use num_bigint::BigInt;
use parhelion::pin::PinNote;
use parhelion::pin_lifecycle::{
    PinBase, PinPayload, SegmentDuration, derive_base, describe_payload_with_channels, pin_channel,
};
use parhelion::seam::{ChannelDecl, SeamInputSlot, SeamIssue, SeamSchema, TrackSeam};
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

type SourceProbeBox =
    Box<dyn Fn(&str, Option<GenerationGraphRef>, &str, &[NoteView]) -> TrackPhonemeProbe>;
type SchemaLookupBox = Box<dyn Fn(&str, Option<GenerationGraphRef>) -> Option<SeamSchema>>;
type SourcePhBox = Box<dyn Fn(&str, Option<GenerationGraphRef>, &str) -> Option<Option<String>>>;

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
            source_probe: Box::new(|_, _, source, notes| source_probe(source, notes)),
            schema_lookup: Box::new(move |_, graph_ref| {
                graph_ref.and_then(|r| schemas.get(&r).cloned())
            }),
            source_ph: Box::new(|_, _, s| match s {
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

    let failing_probe =
        |_: &str, _: Option<GenerationGraphRef>, source: &str, notes: &[NoteView]| {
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
    let missing_key_ph = |_: &str, _: Option<GenerationGraphRef>, s: &str| {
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

#[test]
fn exploration_graph_switch_keeps_track_seam_and_reports_schema_mismatch_nonfatally() {
    let g_base = GenerationGraphRef {
        graph_id: 61,
        revision: 0,
    };
    let g_wrong_id = GenerationGraphRef {
        graph_id: 61,
        revision: 1,
    };
    let g_wrong_ver = GenerationGraphRef {
        graph_id: 61,
        revision: 2,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(g_base, default_schema());
    let mut wrong_id = default_schema();
    wrong_id.id = "other-seam".to_owned();
    schemas.insert(g_wrong_id, wrong_id);
    let mut wrong_ver = default_schema();
    wrong_ver.version = 2;
    schemas.insert(g_wrong_ver, wrong_ver);
    let kit = HostKit::new(schemas);
    let host = kit.host();

    let run_case = |target_graph: GenerationGraphRef, expected_issue: SeamIssue| {
        let mut session = session_with_notes();
        session
            .set_generation_graph(session.history_pin(), "lead", Some(g_base))
            .unwrap();
        // 先在未绑定接缝时挂 pitch pin（随后成为未声明渠道 pin），再绑定只含 duration 的 TrackSeam
        session
            .upsert_pin(
                session.history_pin(),
                "lead",
                "n2",
                PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 60_000)]),
                &host,
            )
            .unwrap();
        session
            .bind_track_seam(
                session.history_pin(),
                "lead",
                Some(track_seam(&[(pin_channel::DURATION, "dur_in")])),
                Some(g_base),
            )
            .unwrap();
        session
            .upsert_pin(
                session.history_pin(),
                "lead",
                "n1",
                duration_draft(0, 160),
                &host,
            )
            .unwrap();
        let bound_seam = session
            .snapshot()
            .track("lead")
            .unwrap()
            .seam
            .clone()
            .unwrap();
        let dur_digest_before = session
            .inspect_pins("lead", &host)
            .unwrap()
            .pin_by_channel(pin_channel::DURATION)
            .base_digest
            .clone();

        let pin_before_switch = session.history_pin();
        let edges_before = session.history_nodes().len();
        let switched = session
            .set_generation_graph(pin_before_switch, "lead", Some(target_graph))
            .unwrap();
        assert!(switched.changed);
        assert_eq!(
            session.history_nodes().len(),
            edges_before + 1,
            "单独换图只落 1 条边"
        );
        let track = session.snapshot().track("lead").unwrap().clone();
        assert_eq!(track.generation_graph, Some(target_graph));
        assert_eq!(
            track.seam.as_ref(),
            Some(&bound_seam),
            "换图不自动改写 TrackSeam/routes"
        );

        // 毒化默认 digest、默认 probe、来源 digest/probe：任何分支都不能偷调
        let poison_phonemes: TrackPhonemeProbeFn<'_> =
            std::sync::Arc::new(|_, _| panic!("默认 host.phonemes 不得被失配 pin 调用"));
        let poison_digest =
            |_: &PinBase| -> String { panic!("host.digest 不得被失配 pin 调用") };
        let poison_source_ph =
            |_: &str, _: Option<GenerationGraphRef>, _: &str| -> Option<Option<String>> {
                panic!("失配渠道不得查询 source_phonology")
            };
        let poison_source_probe = |_: &str,
                                   _: Option<GenerationGraphRef>,
                                   _: &str,
                                   _: &[NoteView]|
         -> TrackPhonemeProbe {
            panic!("失配渠道不得调用 source_phonemes")
        };
        let poison_host = PinHost {
            digest: &poison_digest,
            phonemes: poison_phonemes,
            seam_schema_for: Some(&*kit.schema_lookup),
            source_phonology: Some(&poison_source_ph),
            source_phonemes: Some(&poison_source_probe),
            ..kit.host()
        };
        let report = session.inspect_pins("lead", &poison_host).unwrap();
        assert!(!report.track_passed);
        assert_eq!(report.effective_count(), 0);
        assert!(report.lowered_durations.is_empty() && report.lowered_score_pitch.is_empty());
        let dur_pin = report.pin_by_channel(pin_channel::DURATION);
        assert_eq!(dur_pin.status, PinStatus::NeedsReview);
        assert_eq!(
            dur_pin.reasons,
            vec![PinIssueReason::SeamIncompatible(vec![expected_issue])]
        );
        assert_eq!(
            dur_pin.base_digest, dur_digest_before,
            "pin base_digest 原样保留"
        );
        assert_eq!(
            report.pin_by_channel(pin_channel::PITCH).reasons,
            vec![PinIssueReason::SeamChannelUnrouted(
                pin_channel::PITCH.to_owned()
            )],
            "未声明渠道在全局失配时仍报 SeamChannelUnrouted"
        );

        // 失配下对受管失配 channel upsert 仍积极拒绝，0 边、patches 不变
        let pin_at_bad = session.history_pin();
        assert!(matches!(
            session.upsert_pin(
                pin_at_bad,
                "lead",
                "n1",
                duration_draft(0, 180),
                &poison_host,
            ),
            Err(AppError::Rejected(_))
        ));
        assert_eq!(session.history_pin(), pin_at_bad);
        assert_eq!(session.history_nodes().len(), edges_before + 1);

        // 历史失配节点经 inspect_pins_at 同样返回 Ok 结构化报告
        let past_bad = session
            .inspect_pins_at(pin_at_bad, "lead", &poison_host)
            .unwrap();
        assert_eq!(past_bad, report);
        let past_good = session
            .inspect_pins_at(pin_before_switch, "lead", &host)
            .unwrap();
        assert_eq!(
            past_good.pin_by_channel(pin_channel::DURATION).status,
            PinStatus::Effective,
            "历史节点仍按当时图引用 schema 判定"
        );

        let undone = session.undo(session.history_pin()).unwrap();
        assert_eq!(undone.history_pin, pin_before_switch);
        assert_eq!(
            session
                .inspect_pins("lead", &host)
                .unwrap()
                .pin_by_channel(pin_channel::DURATION)
                .status,
            PinStatus::Effective,
            "一次 undo 回旧图引用后恢复 Effective"
        );
    };

    run_case(
        g_wrong_id,
        SeamIssue::SchemaIdMismatch {
            expected: "mix-seam".to_owned(),
            actual: "other-seam".to_owned(),
        },
    );
    run_case(
        g_wrong_ver,
        SeamIssue::SchemaVersionMismatch {
            expected: 1,
            actual: 2,
        },
    );
}

fn two_channel_track_seam(duration_target: &str, pitch_target: &str) -> TrackSeam {
    track_seam(&[
        (pin_channel::DURATION, duration_target),
        (pin_channel::PITCH, pitch_target),
    ])
}

#[test]
fn partial_route_mismatch_keeps_healthy_channel_and_upsert_and_routes_repair() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let g_a = GenerationGraphRef {
        graph_id: 71,
        revision: 0,
    };
    let g_b = GenerationGraphRef {
        graph_id: 71,
        revision: 1,
    };
    let g_missing_req = GenerationGraphRef {
        graph_id: 72,
        revision: 0,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(
        g_a,
        seam_schema(vec![
            slot("dur_a_in", "dur/v1", Some("srcA")),
            slot("pitch_b_in", "pitch/v1", Some("srcB")),
        ]),
    );
    // 图 B：dur_a_in 槽消失（duration 路由局部 UnknownTargetSlot），pitch_b_in 健康，另有可修复目标 dur_fixed
    schemas.insert(
        g_b,
        seam_schema(vec![
            slot("dur_fixed", "dur/v1", Some("srcA")),
            slot("pitch_b_in", "pitch/v1", Some("srcB")),
        ]),
    );
    // 图 C：所有路由目标都存在，但多出一个未接线的 required 槽
    schemas.insert(
        g_missing_req,
        seam_schema(vec![
            slot("dur_a_in", "dur/v1", Some("srcA")),
            slot("pitch_b_in", "pitch/v1", Some("srcB")),
            SeamInputSlot {
                name: "extra_required".to_owned(),
                value_schema: "dur/v1".to_owned(),
                required: true,
                source: Some("srcA".to_owned()),
            },
        ]),
    );
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    let seam_ab = two_channel_track_seam("dur_a_in", "pitch_b_in");
    session
        .bind_track_seam(
            session.history_pin(),
            "lead",
            Some(seam_ab.clone()),
            Some(g_a),
        )
        .unwrap();
    let host = kit.host();
    session
        .upsert_pins(
            session.history_pin(),
            vec![
                PinUpsert::new("lead", "n1", duration_draft(0, 150)),
                PinUpsert::new(
                    "lead",
                    "n2",
                    PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 62_000)]),
                ),
            ],
            &host,
        )
        .unwrap();
    let before_report = session.inspect_pins("lead", &host).unwrap();
    assert!(before_report.track_passed && before_report.effective_count() == 2);
    let dur_id = before_report
        .pin_by_channel(pin_channel::DURATION)
        .id
        .clone();
    let dur_digest_saved = before_report
        .pin_by_channel(pin_channel::DURATION)
        .base_digest
        .clone();

    // 单独 set_generation_graph 换到图 B：落 1 条边、TrackSeam 原样保留、局部失配不连坐
    let pin_before_g_b = session.history_pin();
    let switch_b = session
        .set_generation_graph(pin_before_g_b, "lead", Some(g_b))
        .unwrap();
    assert!(switch_b.changed);
    let snap_b = session.snapshot();
    assert_eq!(snap_b.track("lead").unwrap().seam.as_ref(), Some(&seam_ab));
    assert_eq!(snap_b.track("lead").unwrap().generation_graph, Some(g_b));

    let queried_ph_sources: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let probed_sources: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let ph_log = queried_ph_sources.clone();
    let probe_log = probed_sources.clone();
    let logging_ph =
        move |_: &str, _: Option<GenerationGraphRef>, s: &str| -> Option<Option<String>> {
            ph_log.borrow_mut().push(s.to_owned());
            match s {
                "srcA" => Some(Some("ph/srcA".to_owned())),
                "srcB" => Some(Some("ph/srcB".to_owned())),
                _ => None,
            }
        };
    let logging_probe = move |_: &str,
                              _: Option<GenerationGraphRef>,
                              s: &str,
                              notes: &[NoteView]|
          -> TrackPhonemeProbe {
        probe_log.borrow_mut().push(s.to_owned());
        source_probe(s, notes)
    };
    let poison_default_probe: TrackPhonemeProbeFn<'_> = std::sync::Arc::new(|_, _| {
        panic!("partial 失配测试无 source=None 路由，不得调用默认 probe")
    });
    let partial_host = PinHost {
        phonemes: poison_default_probe,
        source_phonology: Some(&logging_ph),
        source_phonemes: Some(&logging_probe),
        ..kit.host()
    };

    let report_b = session.inspect_pins("lead", &partial_host).unwrap();
    assert!(!report_b.track_passed);
    let dur_pin_b = report_b.pin_by_channel(pin_channel::DURATION);
    assert_eq!(dur_pin_b.status, PinStatus::NeedsReview);
    assert_eq!(
        dur_pin_b.reasons,
        vec![PinIssueReason::SeamIncompatible(vec![
            SeamIssue::UnknownTargetSlot("dur_a_in".to_owned())
        ])]
    );
    assert_eq!(dur_pin_b.base_digest, dur_digest_saved);
    let pitch_pin_b = report_b.pin_by_channel(pin_channel::PITCH);
    assert_eq!(
        pitch_pin_b.status,
        PinStatus::Effective,
        "健康 pitch 路由不被 duration 失配连坐"
    );
    assert_eq!(
        report_b.lowered_score_pitch.len(),
        1,
        "健康来源 lowering 保留"
    );
    assert!(
        !queried_ph_sources.borrow().iter().any(|s| s == "srcA")
            && !probed_sources.borrow().iter().any(|s| s == "srcA"),
        "失配的 srcA 路由既不查询 source_phonology 也不运行 probe，实际查询 {:?}",
        queried_ph_sources.borrow()
    );
    assert!(queried_ph_sources.borrow().iter().any(|s| s == "srcB"));

    // 失配状态下：不兼容目标 channel upsert 拒绝，且同批混入健康 channel 也整批原子失败
    let pin_before_bad_upsert = session.history_pin();
    let nodes_before_bad_upsert = session.history_nodes().len();
    assert!(matches!(
        session.upsert_pin(
            pin_before_bad_upsert,
            "lead",
            "n1",
            duration_draft(0, 140),
            &partial_host,
        ),
        Err(AppError::Rejected(_))
    ));
    assert!(matches!(
        session.upsert_pins(
            pin_before_bad_upsert,
            vec![
                PinUpsert::new(
                    "lead",
                    "n1",
                    PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 60_000)]),
                ),
                PinUpsert::new("lead", "n2", duration_draft(0, 120)),
            ],
            &partial_host,
        ),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(session.history_pin(), pin_before_bad_upsert);
    assert_eq!(session.history_nodes().len(), nodes_before_bad_upsert);

    // 0 边且 patches 未变化（报告与失配后初次读取一致）
    let report_after_failed_batch = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(report_after_failed_batch, report_b);

    // 只 upsert 健康 channel（n1 的 pitch）在部分失配下允许正常挂载落 1 条边
    let healthy_upsert = session
        .upsert_pin(
            pin_before_bad_upsert,
            "lead",
            "n1",
            PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 60_000)]),
            &partial_host,
        )
        .unwrap();
    assert!(healthy_upsert.changed);

    // 修复 routes：set_track_seam 指向图 B 的兼容槽 dur_fixed（同为 srcA 来源 digest），落恰好 1 条边
    let pin_before_repair = session.history_pin();
    let edges_before_repair = session.history_nodes().len();
    let repaired_seam = two_channel_track_seam("dur_fixed", "pitch_b_in");
    let repaired = session
        .set_track_seam(pin_before_repair, "lead", Some(repaired_seam.clone()))
        .unwrap();
    assert!(repaired.changed);
    assert_eq!(session.history_nodes().len(), edges_before_repair + 1);
    assert_eq!(
        session.snapshot().track("lead").unwrap().seam.as_ref(),
        Some(&repaired_seam)
    );
    let report_repaired = session.inspect_pins("lead", &host).unwrap();
    assert!(
        report_repaired.track_passed && report_repaired.effective_count() == 3,
        "修复到同源兼容槽后 pins 全部恢复 Effective: {:?}",
        report_repaired.issues
    );
    assert_eq!(
        report_repaired
            .pins
            .iter()
            .find(|p| p.id == dur_id)
            .expect("原 duration pin 未被替换")
            .base_digest,
        dur_digest_saved,
        "修复到同来源槽位原 pin 直接恢复 Effective 且未重签"
    );

    // 历史栈逐步回退：一次 undo 回到 routes 修改前（仍是图 B 的部分失配），再一次 undo 回到 upsert 前
    session.undo(session.history_pin()).unwrap();
    assert_eq!(session.history_pin(), pin_before_repair);
    assert_eq!(
        session
            .inspect_pins("lead", &host)
            .unwrap()
            .pin_by_channel(pin_channel::DURATION)
            .status,
        PinStatus::NeedsReview
    );
    session.undo(session.history_pin()).unwrap();
    assert_eq!(session.history_pin(), pin_before_bad_upsert);
    assert_eq!(
        session.snapshot().track("lead").unwrap().seam.as_ref(),
        Some(&seam_ab)
    );

    // MissingRequiredSlot：不阻断兼容路由 pin（仍 Effective），但 track_passed=false
    let pin_before_req = session.history_pin();
    session
        .set_generation_graph(pin_before_req, "lead", Some(g_missing_req))
        .unwrap();
    let report_req = session.inspect_pins("lead", &host).unwrap();
    assert!(
        !report_req.track_passed,
        "MissingRequiredSlot 令 track_passed=false"
    );
    let dur_req = report_req.pin_by_channel(pin_channel::DURATION);
    assert_eq!(
        dur_req.status,
        PinStatus::Effective,
        "MissingRequiredSlot 不打死健康 pin"
    );
    assert!(dur_req.reasons.is_empty());
    assert!(!report_req.lowered_durations.is_empty());

    // 历史失配节点 inspect_pins_at 不污染当前快照
    let current_pin = session.history_pin();
    let past_partial = session
        .inspect_pins_at(switch_b.history_pin, "lead", &host)
        .unwrap();
    assert_eq!(past_partial, report_b);
    assert_eq!(session.history_pin(), current_pin);
}

#[test]
fn repatch_rejects_incompatible_target_and_allows_healthy_target_without_wrong_sign() {
    let g_a = GenerationGraphRef {
        graph_id: 81,
        revision: 0,
    };
    let g_b = GenerationGraphRef {
        graph_id: 81,
        revision: 1,
    };
    let mut schemas = BTreeMap::new();
    schemas.insert(
        g_a,
        seam_schema(vec![
            slot("dur_in", "dur/v1", Some("srcA")),
            slot("pitch_b_in", "pitch/v1", Some("srcB")),
        ]),
    );
    schemas.insert(
        g_b,
        seam_schema(vec![slot("pitch_b_in", "pitch/v1", Some("srcB"))]),
    );
    let kit = HostKit::new(schemas);

    let mut session = session_with_notes();
    session
        .bind_track_seam(
            session.history_pin(),
            "lead",
            Some(two_channel_track_seam("dur_in", "pitch_b_in")),
            Some(g_a),
        )
        .unwrap();
    let host = kit.host();
    session
        .upsert_pins(
            session.history_pin(),
            vec![
                PinUpsert::new("lead", "n1", duration_draft(0, 150)),
                PinUpsert::new(
                    "lead",
                    "n2",
                    PinDraft::ScorePitch(vec![LocalPoint::from_midi_milli(0, 62_000)]),
                ),
            ],
            &host,
        )
        .unwrap();
    let before = session.inspect_pins("lead", &host).unwrap();
    let dur_id = before.pin_by_channel(pin_channel::DURATION).id.clone();
    let dur_digest = before
        .pin_by_channel(pin_channel::DURATION)
        .base_digest
        .clone();

    session
        .set_generation_graph(session.history_pin(), "lead", Some(g_b))
        .unwrap();
    // 健康 srcB 的 pitch pin 当前仍 Effective；对其选中 repatch 也应正常规划并换新 patch id
    let stale_report = session.inspect_pins("lead", &host).unwrap();
    assert_eq!(
        stale_report.pin_by_channel(pin_channel::PITCH).status,
        PinStatus::Effective
    );
    assert_eq!(
        stale_report.pin_by_channel(pin_channel::DURATION).reasons,
        vec![PinIssueReason::SeamIncompatible(vec![
            SeamIssue::UnknownTargetSlot("dur_in".to_owned())
        ])]
    );

    let good_pitch_id = stale_report.pin_by_channel(pin_channel::PITCH).id.clone();
    let mixed_ids = vec![dur_id.clone(), good_pitch_id.clone()];
    let pin_before_mixed = session.history_pin();
    let nodes_before_mixed = session.history_nodes().len();
    assert!(matches!(
        session.preview_repatch(pin_before_mixed, "lead", &mixed_ids, &host),
        Err(AppError::Rejected(_))
    ));
    assert!(matches!(
        session.apply_repatch(pin_before_mixed, "lead", &mixed_ids, &host),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(session.history_pin(), pin_before_mixed);
    assert_eq!(session.history_nodes().len(), nodes_before_mixed);

    let good_ids = vec![good_pitch_id];
    let outcome = session
        .apply_repatch(pin_before_mixed, "lead", &good_ids, &host)
        .unwrap();
    assert!(outcome.edit.changed);
    assert_eq!(
        session.history_nodes().len(),
        nodes_before_mixed + 1,
        "健康目标 pin 单独重适配落一条原子边"
    );
    let after = session.inspect_pins("lead", &host).unwrap();
    let pitch_after = after.pin_by_channel(pin_channel::PITCH);
    assert_eq!(
        pitch_after.status,
        PinStatus::Effective,
        "健康目标 pin 重签后保持 Effective"
    );
    assert_ne!(
        pitch_after.id,
        stale_report.pin_by_channel(pin_channel::PITCH).id,
        "健康目标 pin 已被替换为新生成的重签 patch"
    );
    let dur_after = after.pin_by_channel(pin_channel::DURATION);
    assert_eq!(dur_after.id, dur_id, "失配目标 pin 未被卸载或替换");
    assert_eq!(dur_after.base_digest, dur_digest, "失配目标 pin 未被重签");
    assert!(matches!(
        dur_after.reasons.as_slice(),
        [PinIssueReason::SeamIncompatible(_)]
    ));

    // TrackSeam schema_version 与图 schema 不匹配：受管 pin 统一 SeamIncompatible，upsert 拒绝 0 边，repatch 零边不重签
    let mut wrong_ver_seam = two_channel_track_seam("dur_in", "pitch_b_in");
    wrong_ver_seam.schema_version = 2;
    session
        .set_track_seam(session.history_pin(), "lead", Some(wrong_ver_seam))
        .unwrap();
    let ver_report = session.inspect_pins("lead", &host).unwrap();
    assert!(!ver_report.track_passed);
    assert_eq!(
        ver_report.pin_by_channel(pin_channel::DURATION).reasons,
        vec![PinIssueReason::SeamIncompatible(vec![
            SeamIssue::SchemaVersionMismatch {
                expected: 2,
                actual: 1,
            },
            SeamIssue::UnknownTargetSlot("dur_in".to_owned()),
        ])]
    );
    let pin_before = session.history_pin();
    let nodes_before = session.history_nodes().len();
    assert!(matches!(
        session.upsert_pin(pin_before, "lead", "n1", duration_draft(0, 130), &host,),
        Err(AppError::Rejected(_))
    ));
    let ver_ids = vec![dur_after.id.clone()];
    assert!(matches!(
        session.preview_repatch(pin_before, "lead", &ver_ids, &host),
        Err(AppError::Rejected(_))
    ));
    assert!(matches!(
        session.apply_repatch(pin_before, "lead", &ver_ids, &host),
        Err(AppError::Rejected(_))
    ));
    assert_eq!(session.history_pin(), pin_before);
    assert_eq!(session.history_nodes().len(), nodes_before);
    assert_eq!(
        session
            .inspect_pins("lead", &host)
            .unwrap()
            .pin_by_channel(pin_channel::DURATION)
            .base_digest,
        dur_digest,
        "version 失配下绝不重签 pin"
    );
}

#[test]
fn public_resolve_seam_channel_source_matches_single_channel_rules() {
    use parhelion_app::resolve_seam_channel_source;

    let mut schema = default_schema();
    schema.inputs.push(slot("required_idle", "dur/v1", None));
    schema.inputs.last_mut().unwrap().required = true;
    let seam = track_seam(&[("duration", "dur_in"), ("pitch", "pitch_b")]);

    assert_eq!(
        resolve_seam_channel_source(&seam, &schema, "duration"),
        Ok(Some("srcA".to_owned())),
        "MissingRequiredSlot 不阻断健康路由 channel"
    );
    assert_eq!(
        resolve_seam_channel_source(&seam, &schema, "pitch"),
        Ok(Some("srcB".to_owned()))
    );
    assert_eq!(
        resolve_seam_channel_source(&seam, &schema, "pitch_offset"),
        Err(PinIssueReason::SeamChannelUnrouted(
            "pitch_offset".to_owned()
        ))
    );

    let mut unknown_target = seam.clone();
    unknown_target
        .routes
        .push(("pitch_offset".into(), "no_slot".into()));
    unknown_target.channels.push(ChannelDecl {
        id: "pitch_offset".into(),
        value_schema: "pitch/v1".into(),
    });
    assert!(matches!(
        resolve_seam_channel_source(&unknown_target, &schema, "pitch_offset"),
        Err(PinIssueReason::SeamIncompatible(_))
    ));

    let mut wrong_vs = seam.clone();
    wrong_vs.channels[0].value_schema = "other/v9".into();
    assert!(matches!(
        resolve_seam_channel_source(&wrong_vs, &schema, "duration"),
        Err(PinIssueReason::SeamIncompatible(_))
    ));
}
