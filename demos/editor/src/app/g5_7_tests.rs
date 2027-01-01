//! Combined G5 acceptance. Synthetic providers avoid a sound card, model files and timing races.
//! Only the worker transport is controlled here; graph execution, history, UI context isolation,
//! project IO and durable archive playback use their production implementations.
use crate::{
    Editor, StatusKind,
    adapter::{
        DagEdge, DagSpec, PortSpec, PortType, StageNodeSpec,
        execution::{Artifact, Identity, Registry, Stage, Target},
        graph::Edit,
    },
    audio::synth::{AudioPlayer, MultiRenderOut, PendingRender, SAMPLE_RATE},
    pipeline::RenderJob,
    project::generated::{Candidate, Fact, Source as GeneratedSource},
};
use parhelion_app::{
    HistoryPin, LocalPoint, NewNote, NoteContent, PinDraft, SessionSnapshot, SvsSession,
};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Sender},
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Value(PortType, i64);

impl Artifact for Value {
    fn port_type(&self) -> PortType {
        self.0.clone()
    }
}

type Calls = Rc<RefCell<Vec<String>>>;
struct Provider {
    increment: i64,
    calls: Calls,
}

fn identity() -> Identity {
    Identity {
        version: "g5.7.fixture.v1".into(),
        resources: BTreeMap::from([(
            "fixture".into(),
            parhelion_host::tagged_sha256(
                "studio.g5.7.fixture",
                b"synthetic predictor and voice v1",
            ),
        )]),
    }
}

impl Stage<Value> for Provider {
    fn identity(&self) -> Identity {
        identity()
    }
    fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
        if !node.params.is_empty() {
            return Err("fixture does not accept parameters".into());
        }
        Ok(())
    }
    fn run(
        &self,
        node: &StageNodeSpec,
        inputs: &BTreeMap<&str, &Value>,
        _: &AtomicBool,
    ) -> Result<BTreeMap<String, Value>, String> {
        self.calls.borrow_mut().push(node.kind.clone());
        Ok(BTreeMap::from([(
            "out".into(),
            Value(
                node.outputs[0].port_type.clone(),
                inputs.values().map(|v| v.1).sum::<i64>() + self.increment,
            ),
        )]))
    }
}

fn providers(calls: &Calls) -> Registry<Value> {
    [
        ("fixture.predict.a", 10),
        ("fixture.predict.b", 20),
        ("fixture.voice", 30),
    ]
    .into_iter()
    .map(|(kind, increment)| {
        (
            kind.into(),
            Box::new(Provider {
                increment,
                calls: calls.clone(),
            }) as Box<dyn Stage<Value>>,
        )
    })
    .collect()
}

fn graph() -> DagSpec {
    let node = |id: &str, kind: &str, inputs, output| StageNodeSpec {
        id: id.into(),
        kind: kind.into(),
        label: id.into(),
        dependency: Some(identity()),
        params: BTreeMap::new(),
        inputs,
        outputs: vec![PortSpec::required("out", output)],
        supported_pins: Vec::new(),
    };
    DagSpec {
        stages: vec![
            node(
                "pitch_stage",
                "fixture.predict.a",
                vec![PortSpec::score_input()],
                PortType::PitchCurve,
            ),
            node(
                "voice",
                "fixture.voice",
                vec![PortSpec::required("pitch", PortType::PitchCurve)],
                PortType::Waveform,
            ),
        ],
        edges: vec![DagEdge {
            from_stage: "pitch_stage".into(),
            from_port: "out".into(),
            to_stage: "voice".into(),
            to_port: "pitch".into(),
        }],
        terminal_stage: "voice".into(),
        terminal_port: "out".into(),
        seam: None,
    }
}

fn set_lyric(editor: &mut Editor, lyric: &str) {
    let snapshot = editor.controller.session.snapshot();
    let mut content = snapshot.note("lead", "n").unwrap().content.clone();
    content.lyric = Some(lyric.into());
    editor
        .controller
        .session
        .update_note(snapshot.history_pin, "lead", "n", content)
        .unwrap();
    editor.sync_after_history_change();
}

fn pin(editor: &mut Editor, value: i64) {
    let host = editor.pin_host();
    editor
        .controller
        .session
        .upsert_pin(
            editor.controller.session.history_pin(),
            "lead",
            "n",
            PinDraft::PitchOffset(vec![LocalPoint::from_offset_milli(0, value)]),
            &host,
        )
        .unwrap();
    editor.sync_after_history_change();
}

fn jump(editor: &mut Editor, target: HistoryPin) {
    editor
        .controller
        .session
        .jump_to(editor.controller.session.history_pin(), target)
        .unwrap();
    editor.sync_after_history_change();
    editor.synchronize_render_context();
}

fn job(editor: &Editor, snapshot: &SessionSnapshot) -> RenderJob {
    let mut jobs = editor
        .build_track_jobs(snapshot, Some(snapshot.history_pin), false, 0)
        .unwrap();
    assert_eq!(jobs.len(), 1);
    jobs.remove(0).1
}

fn render(editor: &Editor, registry: &Registry<Value>) -> MultiRenderOut {
    let snapshot = editor.controller.session.snapshot();
    let job = job(editor, &snapshot);
    let graph = job.graph.as_ref().unwrap().spec();
    let score = Value(
        PortType::Score,
        crate::pitch_support::midi_key(&job.notes[0].content.pitch)
            + job
                .pitch_offsets
                .iter()
                .flat_map(|(_, points)| points)
                .map(crate::pitch_support::curve_milli)
                .sum::<i64>(),
    );
    let result = graph
        .compile(Target::Terminal, registry)
        .unwrap()
        .execute(&score, &AtomicBool::new(false));
    let amplitude = result.output.unwrap().1 as f32 / 10_000.0;
    let mut source = GeneratedSource::capture("lead", &job);
    source.history_pin = Some(snapshot.history_pin.value());
    source.graph_ref = snapshot
        .track("lead")
        .unwrap()
        .generation_graph
        .map(|r| (r.graph_id, r.revision));
    let actual = identity();
    MultiRenderOut {
        generated: vec![Candidate {
            source,
            stage: "voice".into(),
            port: "out".into(),
            implementation_version: actual.version,
            resources: actual.resources,
            fact: Fact::Audio {
                sample_rate: SAMPLE_RATE,
                samples: vec![amplitude.to_bits(); 16],
            },
        }],
        interleaved: vec![amplitude; 32],
        peaks: vec![amplitude.abs()],
        duration_sec: 16.0 / SAMPLE_RATE as f64,
        summary: format!("fixture history {}", snapshot.history_pin.value()),
        caches: HashMap::new(),
    }
}

fn pending(player: &mut AudioPlayer) -> (Sender<Result<MultiRenderOut, String>>, Arc<AtomicBool>) {
    player.stop();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    player.pending = Some(PendingRender {
        rx,
        cancel: cancel.clone(),
    });
    (tx, cancel)
}

struct ProjectPath(std::path::PathBuf);
impl ProjectPath {
    fn new() -> Self {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/g5-7-projects");
        std::fs::create_dir_all(&directory).unwrap();
        Self(directory.join(
            format!("parhelion-g57-{}-{}.json", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()),
        ))
    }
}
impl Drop for ProjectPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn g5_7_branches_missing_voice_archives_and_late_results_stay_isolated() {
    // Both already-buffered and later-arriving success/failure must be rejected.
    for buffered in [false, true] {
        for failure in [false, true] {
            let calls = Calls::default();
            let mut registry = providers(&calls);
            let mut editor = Editor::with_audio_mode(true);
            let mut session = SvsSession::new("g57", "lead", 480).unwrap();
            let mut note = NewNote::new("n", 0, 120, 60);
            note.content = NoteContent {
                lyric: Some("la".into()),
                ..NoteContent::new(60)
            };
            session
                .insert_note(session.history_pin(), "lead", note)
                .unwrap();
            editor.install_project(session, "lead".into(), "g57.json".into(), true);
            editor
                .controller
                .replace_template(editor.controller.session.history_pin(), "lead", &graph())
                .unwrap();

            // Edit lyrics, change predictor, and attach a hand edit on the first branch.
            set_lyric(&mut editor, "li");
            let fork = editor.controller.session.history_pin();
            let mut predictor = graph().stages.remove(0);
            predictor.kind = "fixture.predict.b".into();
            editor
                .controller
                .edit_graph(fork, "lead", vec![Edit::Replace(predictor)])
                .unwrap();
            pin(&mut editor, 100);
            let left = editor.controller.session.snapshot();
            let left_pins = editor
                .controller
                .session
                .inspect_pins("lead", &editor.pin_host())
                .unwrap()
                .pins;
            editor.synchronize_render_context();
            let old_output = render(&editor, &registry);
            let left_candidate = old_output.generated[0].clone();
            editor
                .files
                .generated
                .retain(std::slice::from_ref(&left_candidate))
                .unwrap();
            let (old_tx, old_cancel) = pending(&mut editor.playback.player);
            let mut late = Some(if failure {
                Err("old branch failure".into())
            } else {
                Ok(old_output)
            });
            if buffered {
                assert!(old_tx.send(late.take().unwrap()).is_ok());
            }

            // Revisit before the predictor change; fork with different lyrics and hand edits.
            jump(&mut editor, fork);
            assert!(old_cancel.load(Ordering::Relaxed));
            assert!(editor.playback.player.poll().is_none());
            assert!(
                editor
                    .controller
                    .session
                    .inspect_pins("lead", &editor.pin_host())
                    .unwrap()
                    .pins
                    .is_empty()
            );
            set_lyric(&mut editor, "lu");
            pin(&mut editor, -200);
            let right = editor.controller.session.snapshot();
            let right_pins = editor
                .controller
                .session
                .inspect_pins("lead", &editor.pin_host())
                .unwrap()
                .pins;
            assert_ne!(left_pins, right_pins);
            assert_ne!(
                left.track("lead").unwrap().generation_graph,
                right.track("lead").unwrap().generation_graph
            );
            editor.synchronize_render_context();
            let current_output = render(&editor, &registry);
            let expected_samples = current_output.interleaved.clone();
            let right_candidate = current_output.generated[0].clone();
            assert_ne!(left_candidate.fact, right_candidate.fact);
            let (current_tx, _) = pending(&mut editor.playback.player);
            assert!(current_tx.send(Ok(current_output)).is_ok());
            assert!(editor.playback.player.poll().unwrap().is_ok());
            if let Some(late) = late {
                assert!(old_tx.send(late).is_err());
            }
            assert!(editor.playback.player.poll().is_none());
            assert_eq!(
                editor.playback.player.last_samples.as_ref(),
                Some(&expected_samples)
            );
            assert_eq!(
                editor.playback.player.generated()[0].source,
                right_candidate.source
            );
            editor
                .files
                .generated
                .retain(editor.playback.player.generated())
                .unwrap();

            // Save, remove the installed voice, reopen through the UI's production load path.
            let path = ProjectPath::new();
            editor.save_to(path.0.to_string_lossy().into_owned());
            assert!(
                matches!(editor.feedback.status_kind, StatusKind::Good),
                "{}",
                editor.feedback.status
            );
            let saved_session = editor.controller.session.clone();
            let saved_facts = editor.files.generated.clone();
            registry.remove("fixture.voice").unwrap();
            calls.borrow_mut().clear();
            // An old project's queued output must also be discarded when reopening the file.
            let (pre_open_tx, pre_open_cancel) = pending(&mut editor.playback.player);
            assert!(pre_open_tx.send(Err("old project failure".into())).is_ok());
            editor.files.file_path_input = path.0.to_string_lossy().into_owned();
            editor.load_project_now();
            assert!(
                matches!(editor.feedback.status_kind, StatusKind::Good),
                "{}",
                editor.feedback.status
            );
            assert!(pre_open_cancel.load(Ordering::Relaxed));
            assert!(editor.playback.player.poll().is_none());
            assert!(!editor.playback.player.has_rendered_audio());
            assert_eq!(editor.controller.session, saved_session);
            assert_eq!(editor.files.generated, saved_facts);
            assert!(
                calls.borrow().is_empty(),
                "opening must not execute providers"
            );

            for (snapshot, pins, candidate) in [
                (&left, &left_pins, &left_candidate),
                (&right, &right_pins, &right_candidate),
            ] {
                jump(&mut editor, snapshot.history_pin);
                let restored = editor.controller.session.snapshot();
                assert_eq!(restored.tracks, snapshot.tracks);
                assert_eq!(
                    &editor
                        .controller
                        .session
                        .inspect_pins("lead", &editor.pin_host())
                        .unwrap()
                        .pins,
                    pins
                );
                let request = job(&editor, &restored);
                let restored_graph = request.graph.as_ref().unwrap().spec();
                assert_eq!(restored_graph, &candidate.source.graph);
                assert_eq!(
                    GeneratedSource::capture("lead", &request).input,
                    candidate.source.input
                );
                calls.borrow_mut().clear();
                let error = restored_graph
                    .compile(Target::Terminal, &registry)
                    .err()
                    .unwrap();
                assert!(error.contains("fixture.voice"));
                assert!(calls.borrow().is_empty());
                // Analysis still works without the downstream voice provider.
                let analysis = restored_graph
                    .compile(Target::Output("pitch_stage", "out"), &registry)
                    .unwrap()
                    .execute(&Value(PortType::Score, 60), &AtomicBool::new(false));
                assert!(analysis.output.is_ok());
                assert_eq!(calls.borrow().len(), 1);
                let (record, fact) = editor
                    .files
                    .generated
                    .entries()
                    .find(|(_, record, _)| {
                        record.source.history_pin == Some(snapshot.history_pin.value())
                    })
                    .map(|(_, record, fact)| (record.clone(), fact.clone()))
                    .unwrap();
                assert_eq!(record.source, candidate.source);
                let calls_before = calls.borrow().clone();
                editor.playback.player.play_archived(&fact, 0).unwrap();
                assert_eq!(editor.playback.player.last_samples, fact.stereo_samples());
                assert!(editor.playhead_tick().is_none());
                assert_eq!(*calls.borrow(), calls_before);
            }
            // Missing voice does not prevent another edit, save, or restoration of either old branch.
            set_lyric(&mut editor, "le");
            let continued = editor.controller.session.clone();
            editor.save_to(path.0.to_string_lossy().into_owned());
            assert!(
                matches!(editor.feedback.status_kind, StatusKind::Good),
                "{}",
                editor.feedback.status
            );
            editor.load_project_now();
            assert!(
                matches!(editor.feedback.status_kind, StatusKind::Good),
                "{}",
                editor.feedback.status
            );
            assert_eq!(editor.controller.session, continued);
            assert_eq!(editor.files.generated, saved_facts);
            assert_eq!(
                editor
                    .controller
                    .session
                    .snapshot_at(left.history_pin)
                    .unwrap()
                    .tracks,
                left.tracks
            );
            assert_eq!(
                editor
                    .controller
                    .session
                    .snapshot_at(right.history_pin)
                    .unwrap()
                    .tracks,
                right.tracks
            );
        }
    }
}
