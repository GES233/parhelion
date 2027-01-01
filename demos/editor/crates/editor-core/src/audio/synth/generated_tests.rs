use super::*;
use crate::{
    pipeline::PitchEngineKind,
    project::generated::{Fact, GeneratedArchive, Source},
};
use parhelion_app::{NewNote, NoteContent, SvsSession};

fn context() -> RenderContext {
    RenderContext {
        current: SvsSession::new("isolation", "lead", 480)
            .unwrap()
            .snapshot(),
        preview: None,
        graphs: Vec::new(),
        body: VoiceBody::Female,
        pitch: PitchEngineKind::Portamento,
        rate_bits: 1.0f32.to_bits(),
    }
}

fn ready(player: &mut AudioPlayer) -> Sender<Result<MultiRenderOut, String>> {
    let (tx, rx) = mpsc::channel();
    player.pending = Some(PendingRender {
        rx,
        cancel: Arc::new(AtomicBool::new(false)),
    });
    tx
}

fn output() -> MultiRenderOut {
    MultiRenderOut {
        generated: Vec::new(),
        interleaved: vec![0.1, 0.1],
        peaks: vec![0.1],
        duration_sec: 1.0 / SAMPLE_RATE as f64,
        summary: "test".into(),
        caches: HashMap::new(),
    }
}

#[test]
fn late_success_and_failure_cannot_publish_after_branch_graph_or_control_changes() {
    let original = context();
    let mut branch = original.clone();
    branch.preview = Some(original.current.clone());
    let mut graph = original.clone();
    graph
        .graphs
        .push(("lead".into(), Err("graph revision changed".into())));
    let mut voice = original.clone();
    voice.body = VoiceBody::Male;
    let mut rate = original.clone();
    rate.rate_bits = 1.2f32.to_bits();
    let mut pitch = original.clone();
    pitch.pitch = PitchEngineKind::SteppedAutoTune;
    let mut session = SvsSession::new("isolation", "lead", 480).unwrap();
    session
        .insert_note(session.history_pin(), "lead", NewNote::new("n", 0, 120, 60))
        .unwrap();
    let mut edited = original.clone();
    edited.current = session.snapshot();
    for changed in [branch, graph, voice, rate, pitch, edited] {
        for success in [false, true] {
            let mut player = AudioPlayer::offline_only();
            player.synchronize(original.clone());
            let tx = ready(&mut player);
            tx.send(if success {
                Ok(output())
            } else {
                Err("old failure".into())
            })
            .ok()
            .unwrap();
            assert!(player.synchronize(changed.clone()));
            assert!(player.poll().is_none());
            assert!(!player.has_rendered_audio());
            assert!(player.peaks().is_empty());
            assert!(player.generated().is_empty());
            assert!(tx.send(Ok(output())).is_err());
            let current = ready(&mut player);
            current.send(Ok(output())).ok().unwrap();
            assert!(player.poll().unwrap().is_ok());
            assert!(player.has_rendered_audio());
            player.synchronize(original.clone());
            assert!(!player.has_rendered_audio());
        }
    }
}

fn complete(player: &mut AudioPlayer) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(result) = player.poll() {
            result.unwrap();
            return;
        }
        assert!(std::time::Instant::now() < deadline, "render timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn generated_facts_keep_submission_sources_across_edits_cache_hits_and_clears() {
    let mut session = SvsSession::new("generated", "lead", 480).unwrap();
    session
        .insert_note(session.history_pin(), "lead", NewNote::new("n", 0, 120, 60))
        .unwrap();
    let submitted = session.snapshot();
    let job = RenderJob {
        graph: None,
        notes: submitted.track("lead").unwrap().notes.clone(),
        tpqn: 480,
        bpm: 120.0,
        tempo: crate::RenderTempoMap::constant(480, 120.0, 0),
        body: VoiceBody::Female,
        pitch_engine: PitchEngineKind::Portamento,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: Vec::new(),
        start_tick: 0,
        port_deliveries: None,
    };
    let mut player = AudioPlayer::offline_only();
    player
        .start_render_tracks(vec![("lead".into(), job.clone())], Some(submitted.clone()))
        .unwrap();
    session
        .update_note(session.history_pin(), "lead", "n", NoteContent::new(67))
        .unwrap();
    complete(&mut player);
    assert_eq!(player.generated().len(), 4);
    for candidate in player.generated() {
        assert_eq!(
            candidate.source.history_pin,
            Some(submitted.history_pin.value())
        );
        assert_eq!(
            candidate.source.input["notes"][0]["pitch"],
            crate::pitch_support::pitch_json(&parhelion::pitch::Pitch::from(60))
        );
    }
    let mut cold = GeneratedArchive::default();
    cold.retain(player.generated()).unwrap();
    let audio = player
        .generated()
        .iter()
        .find(|c| matches!(c.fact, Fact::Audio { .. }))
        .unwrap()
        .clone();
    let mut selective = GeneratedArchive::default();
    selective.retain(&[audio]).unwrap();
    assert_eq!(selective.entries().count(), 1);
    let mut wrong = Source::capture("lead", &job);
    wrong.input["start_tick"] = 480.into();
    assert!(player.caches["lead"].generated(&wrong).is_err());
    player
        .start_render_tracks(vec![("lead".into(), job.clone())], Some(submitted.clone()))
        .unwrap();
    complete(&mut player);
    let mut warm = GeneratedArchive::default();
    warm.retain(player.generated()).unwrap();
    assert_eq!(cold, warm);
    player
        .start_render_tracks(vec![("lead".into(), job)], Some(submitted))
        .unwrap();
    player.clear_project();
    assert!(player.poll().is_none());
    assert!(player.generated().is_empty());
    assert!(!player.has_rendered_audio());
    assert_eq!(selective.entries().count(), 1);
    cold.validate().unwrap();
}
