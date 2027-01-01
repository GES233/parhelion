use super::*;
use parhelion_app::NoteContent;

fn sample_notes() -> Vec<NoteView> {
    ["风", "吹", "过", "窗", "边", "的", "云"]
        .into_iter()
        .enumerate()
        .map(|(i, lyric)| NoteView {
            id: format!("n{i}"),
            start_tick: i as u64 * 480,
            end_tick: (i as u64 + 1) * 480,
            content: NoteContent {
                pitch: (60 + (i as i64 % 5)).into(),
                lyric: Some(lyric.into()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        })
        .collect()
}

fn base_job() -> RenderJob {
    RenderJob {
        graph: None,
        notes: sample_notes(),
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
    }
}

#[test]
fn graph_replacement_changes_pcm_without_changing_job_controls() {
    use crate::adapter::{AcousticAdapter, chimera::ChimeraAdapter, graph::Edit};
    let cancel = AtomicBool::new(false);
    let mut job = base_job();
    job.notes.truncate(2);
    let first = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();
    assert_eq!(first.invoked.len(), 6);
    let mut graph = ChimeraAdapter::new().dag_spec().instantiate().unwrap();
    let mut predictor = graph
        .spec()
        .stages
        .iter()
        .find(|node| node.id == "pitch_stage")
        .unwrap()
        .clone();
    predictor.kind = "chimera.stepped".into();
    graph
        .commit(vec![Edit::Replace(predictor)])
        .unwrap()
        .unwrap();
    job.graph = Some(graph);
    let modified = run_pipeline(&job, first.cache, &cancel).unwrap();
    assert_eq!(modified.invoked, ["pitch_stage", "vocal_tract_render"]);
    assert_ne!(modified.samples, first.samples);
    assert!(run_pipeline(&job, modified.cache.clone(), &AtomicBool::new(true)).is_err());
    let warm = run_pipeline(&job, modified.cache, &cancel).unwrap();
    assert!(warm.invoked.is_empty());
    assert_eq!(warm.samples, modified.samples);
    job.duration_overrides
        .push((job.notes[0].id.clone(), 0, 110));
    let timed = run_pipeline(&job, warm.cache, &cancel).unwrap();
    assert_eq!(timed.invoked[0], "timeline");
    assert!(!timed.invoked.iter().any(|id| id == "duration_predict"));
    assert_ne!(timed.samples, modified.samples);
}

#[test]
fn switching_pitch_stage_reuses_artic_cache_and_changes_audio() {
    let notes = sample_notes();
    assert_eq!(
        syllable_for_note(&notes[0].content)
            .onset
            .first()
            .map(|s| s.ipa.as_str()),
        Some("f")
    );

    let cancel = AtomicBool::new(false);
    let first = run_pipeline(&base_job(), PipelineCache::default(), &cancel)
        .expect("first render succeeds");
    assert!(!first.summary.contains("缓存命中"));
    assert!(first.samples.iter().all(|s| s.is_finite()));

    let mut second_job = base_job();
    second_job.pitch_engine = PitchEngineKind::SteppedAutoTune;
    let second = run_pipeline(&second_job, first.cache, &cancel).expect("second render succeeds");
    assert!(second.summary.contains("缓存命中"));
    assert!(second.samples.iter().all(|s| s.is_finite()));
    assert_ne!(first.samples, second.samples);
}

#[test]
fn melisma_and_duration_overrides_invalidate_artic_cache_and_change_audio() {
    let cancel = AtomicBool::new(false);
    let mut job = base_job();
    let base = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();

    job.notes[1].content.melisma_flag = true;
    let melisma = run_pipeline(&job, base.cache, &cancel).unwrap();
    assert!(!melisma.summary.contains("缓存命中"));
    assert_ne!(base.samples, melisma.samples);

    job.notes[1].content.melisma_flag = false;
    job.duration_overrides = vec![(job.notes[0].id.clone(), 0, 110)];
    let dur = run_pipeline(&job, melisma.cache, &cancel).unwrap();
    assert!(!dur.summary.contains("缓存命中"));
    assert_ne!(melisma.samples, dur.samples);
}

#[test]
fn pitch_offset_pin_changes_audio_only_when_supplied() {
    let cancel = AtomicBool::new(false);
    let mut plain = base_job();
    let a = run_pipeline(&plain, PipelineCache::default(), &cancel).unwrap();
    plain.pitch_offsets = vec![(
        "n3".to_owned(),
        vec![
            CurvePoint {
                tick: 1480,
                value: crate::pitch_support::offset_value_milli(-1200),
            },
            CurvePoint {
                tick: 1620,
                value: crate::pitch_support::offset_value_milli(1500),
            },
        ],
    )];
    let b = run_pipeline(&plain, a.cache, &cancel).unwrap();
    assert!(b.summary.contains("缓存命中"));
    assert_ne!(a.samples, b.samples);
}

fn studio_notes() -> Vec<NoteView> {
    let spec = [
        ("n_feng", "风", 0, 480, 62, false),
        ("n_chui", "吹", 480, 960, 64, false),
        ("n_guo", "过", 960, 1200, 66, false),
        ("n_chuang", "窗", 1200, 1680, 69, false),
        ("n_bian", "边", 1920, 2400, 67, false),
        ("n_de", "的", 2400, 2880, 64, false),
        ("n_yun", "云", 2880, 3840, 62, false),
    ];
    spec.into_iter()
        .map(|(id, lyric, s, e, pitch, mel)| NoteView {
            id: id.to_owned(),
            start_tick: s,
            end_tick: e,
            content: NoteContent {
                pitch: pitch.into(),
                lyric: Some(lyric.to_owned()),
                explicit_phonemes: None,
                melisma_flag: mel,
            },
        })
        .collect()
}

fn median_f0_around(samples: &[f32], center_sec: f64, win_sec: f64) -> f64 {
    use chimera::analysis::pitch::{YinOpts, yin_pitch};
    let win = ((win_sec * FS) as usize).max(2048);
    let half = win / 2;
    let c = (center_sec * FS) as usize;
    let mut vals = Vec::new();
    let step = (FS * 0.01) as usize;
    let start = c.saturating_sub(win / 4);
    let end = (c + win / 4).min(samples.len().saturating_sub(win));
    let mut s0 = start;
    while s0 <= end && s0 + win <= samples.len() {
        let frame: Vec<f64> = samples[s0..s0 + win]
            .iter()
            .map(|v| f64::from(*v))
            .collect();
        let rms = (frame.iter().map(|x| x * x).sum::<f64>() / win as f64).sqrt();
        if rms > 0.003 {
            let p = yin_pitch(
                &frame,
                FS,
                YinOpts {
                    min_f0: Some(90.0),
                    max_f0: Some(900.0),
                    threshold: Some(0.18),
                },
            );
            if p.f0 > 0.0 && p.f0.is_finite() {
                vals.push(p.f0);
            }
        }
        s0 += step;
    }
    let _ = half;
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    vals[vals.len() / 2]
}

#[test]
fn pitch_pin_is_actually_sung_and_matches_curve() {
    use crate::curve::{OffsetTrackSec, offset_value_at};
    let cancel = AtomicBool::new(false);
    let notes = studio_notes();
    let mut plain = RenderJob {
        graph: None,
        notes: notes.clone(),
        tpqn: 480,
        bpm: 112.0,
        tempo: crate::RenderTempoMap::constant(480, 112.0, 0),
        body: VoiceBody::Female,
        pitch_engine: PitchEngineKind::Portamento,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: Vec::new(),
        start_tick: 0,
        port_deliveries: None,
    };
    let base_out = run_pipeline(&plain, PipelineCache::default(), &cancel).unwrap();

    plain.pitch_offsets = vec![(
        "n_yun".to_owned(),
        vec![
            CurvePoint {
                tick: 2880 + 48,
                value: crate::pitch_support::offset_value_milli(-250),
            },
            CurvePoint {
                tick: 2880 + 240,
                value: crate::pitch_support::offset_value_milli(150),
            },
            CurvePoint {
                tick: 2880 + 560,
                value: crate::pitch_support::offset_value_milli(450),
            },
            CurvePoint {
                tick: 2880 + 840,
                value: crate::pitch_support::offset_value_milli(1050),
            },
        ],
    )];
    let pin_out = run_pipeline(&plain, base_out.cache.clone(), &cancel).unwrap();

    let beat_sec = 60.0 / 112.0;
    let sec_at = |tick: f64| LEAD_IN_SEC + tick / 480.0 * beat_sec;
    let track = OffsetTrackSec {
        start_sec: sec_at(2880.0),
        end_sec: sec_at(3840.0),
        points: vec![
            (sec_at(2880.0 + 48.0), -0.25),
            (sec_at(2880.0 + 240.0), 0.15),
            (sec_at(2880.0 + 560.0), 0.45),
            (sec_at(2880.0 + 840.0), 1.05),
        ],
    };
    // 逐窗对比「实际发声 F0 比值」与「屏幕金线偏移曲线的窗口均值」：真正的所见即所听。
    let mut errs_cents = Vec::new();
    for tick in (2960..=3720).step_by(40) {
        let center = sec_at(tick as f64);
        let fb = median_f0_around(&base_out.samples, center, 0.08);
        let fp = median_f0_around(&pin_out.samples, center, 0.08);
        assert!(fb > 200.0 && fp > 200.0);
        let measured_cents = 1200.0 * (fp / fb).log2();
        let mut sum = 0.0;
        let n = 200;
        for k in 0..n {
            let t = center - 0.03 + 0.06 * (k as f64 / (n - 1) as f64);
            sum += f64::from(offset_value_at(&track, t));
        }
        let target_cents = sum / n as f64 * 100.0;
        errs_cents.push((target_cents - measured_cents).abs());
    }
    errs_cents.sort_by(|a, b| a.total_cmp(b));
    let mean_err = errs_cents.iter().sum::<f64>() / errs_cents.len() as f64;
    let p90_err = errs_cents[errs_cents.len() * 9 / 10];
    eprintln!(
        "sung vs drawn curve cents error: mean={mean_err:.2}, p90={p90_err:.2}, max={:.2}",
        errs_cents[errs_cents.len() - 1]
    );
    assert!(mean_err < 15.0, "mean error {mean_err:.2} cents too large");
    assert!(p90_err < 25.0, "p90 error {p90_err:.2} cents too large");

    // 尾音 +1.05 半音设计点实测必须显著抬高（不再是 61.96 接近零偏移）。
    let f_base = median_f0_around(&base_out.samples, sec_at(3720.0), 0.05);
    let f_pin = median_f0_around(&pin_out.samples, sec_at(3720.0), 0.05);
    let tail_shift_st = 12.0 * (f_pin / f_base).log2();
    eprintln!("YUN tail narrow-window shift = {tail_shift_st:.3} st");
    assert!(
        tail_shift_st > 0.85,
        "tail bend too weak: {tail_shift_st:.3} st"
    );
}

#[test]
fn duration_overrides_change_realized_durations_for_onset_nucleus_and_melisma() {
    let mut notes = studio_notes();
    let beat_sec = 60.0 / 112.0;
    // 1) 声母 ch（index 0）
    let durs = planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        VoiceBody::Female,
        &[("n_chuang".to_owned(), 0, 96)],
    )
    .unwrap()
    .durations_sec;
    let chuang = durs.iter().find(|(id, _)| id == "n_chuang").unwrap();
    let tokens = crate::phonetics::note_tokens(&notes[3]);
    assert_eq!(
        chuang.1.len(),
        tokens.len(),
        "tokens={:?}",
        tokens.iter().map(|t| &t.code).collect::<Vec<_>>()
    );
    let want_sec = 96.0 / 480.0 * beat_sec;
    eprintln!("chuang durations={:?}, ch target={want_sec:.4}", chuang.1);
    assert!(
        (chuang.1[0] - want_sec).abs() < 0.003,
        "onset dur mismatch: {} vs {}",
        chuang.1[0],
        want_sec
    );

    // 2) 韵母 nucleus（index == onset.len()）与 melisma 韵母（index 0）
    let onset_len = syllable_for_note(&notes[3].content).onset.len();
    let durs_nuc = planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        VoiceBody::Female,
        &[("n_chuang".to_owned(), onset_len as u64, 200)],
    )
    .unwrap()
    .durations_sec;
    let chuang_nuc = &durs_nuc.iter().find(|(id, _)| id == "n_chuang").unwrap().1;
    let want_nuc = 200.0 / 480.0 * beat_sec;
    eprintln!("chuang nucleus durations={chuang_nuc:?}, target={want_nuc:.4}");
    assert!(
        (chuang_nuc[onset_len] - want_nuc).abs() < 0.004,
        "nucleus dur mismatch: {} vs {}",
        chuang_nuc[onset_len],
        want_nuc
    );

    notes[4].content.melisma_flag = true; // 「边」改为连音延续
    let durs_mel = planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        VoiceBody::Female,
        &[("n_bian".to_owned(), 0, 120)],
    )
    .unwrap()
    .durations_sec;
    let bian = &durs_mel.iter().find(|(id, _)| id == "n_bian").unwrap().1;
    let want_mel = 120.0 / 480.0 * beat_sec;
    eprintln!("melisma durations={bian:?}, target={want_mel:.4}");
    assert_eq!(bian.len(), 1);
    assert!(
        (bian[0] - want_mel).abs() < 0.003,
        "melisma dur mismatch: {} vs {}",
        bian[0],
        want_mel
    );

    // 音频 PCM 也必须随之改变。
    let cancel = AtomicBool::new(false);
    let mut job = RenderJob {
        graph: None,
        notes: notes.clone(),
        tpqn: 480,
        bpm: 112.0,
        tempo: crate::RenderTempoMap::constant(480, 112.0, 0),
        body: VoiceBody::Female,
        pitch_engine: PitchEngineKind::Portamento,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: vec![],
        start_tick: 0,
        port_deliveries: None,
    };
    let a = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();
    job.duration_overrides = vec![("n_bian".to_owned(), 0, 120)];
    let b = run_pipeline(&job, a.cache.clone(), &cancel).unwrap();
    assert_ne!(a.samples, b.samples);
}

#[test]
fn preutterance_segments_lead_beat_and_vowel_lands_on_beat() {
    chimera::init();
    let mk_syl = |lyric: &str, pitch: i64| {
        let mut c = crate::phonetics::syllable_for_note(&parhelion_app::NoteContent {
            lyric: Some(lyric.to_owned()),
            pitch: pitch.into(),
            explicit_phonemes: None,
            melisma_flag: false,
        });
        c.phrase_end = false;
        c
    };
    let notes_s = vec![
        SungNote {
            midi: 64.0,
            beats: 1.0,
            syl: mk_syl("吹", 64),
        },
        SungNote {
            midi: 69.0,
            beats: 1.0,
            syl: mk_syl("窗", 69),
        },
        SungNote {
            midi: 67.0,
            beats: 1.0,
            syl: mk_syl("边", 67),
        },
    ];
    let bpm = 112.0;
    let beat_sec = 60.0 / bpm;
    let t0 = LEAD_IN_SEC + beat_sec;
    let chuang_beat = t0 + beat_sec;
    let plan = plan_song(
        &notes_s,
        &SongOptions {
            body: "female".into(),
            bpm,
            t0,
            vibrato: 26.0,
        },
    );
    // 窗 token 槽位：slot 0 = tʂ (声母)，其后 slot 含 u̠ 滑音与 ɑ 主韵母
    let chuang_segs: Vec<_> = plan
        .segments
        .iter()
        .filter(|s| s.t0 >= t0 + 0.1 && s.t1 <= chuang_beat + 0.001)
        .collect();
    assert!(
        chuang_segs.len() >= 3,
        "expected chuang segments, got {}",
        chuang_segs.len()
    );
    let ch_seg = chuang_segs
        .iter()
        .find(|s| s.kind == "affricate" || s.kind == "stop" || s.kind == "fricative")
        .expect("chuang onset consonant");
    assert!(
        ch_seg.t0 < chuang_beat - 0.05,
        "consonant must start well before beat: t0={} beat={}",
        ch_seg.t0,
        chuang_beat
    );
    assert!(
        ch_seg.t1 <= chuang_beat + 1e-6,
        "consonant ends at/before vowel start, never after beat: t1={}",
        ch_seg.t1
    );
    // 主韵母 ɑ 必须精确落在拍点上（误差 < 0.5ms）
    let main_vowel = plan
        .segments
        .iter()
        .find(|s| s.ipa == "ɑ" && (s.t0 - chuang_beat).abs() < 0.01)
        .expect("main vowel on beat");
    assert!(
        (main_vowel.t0 - chuang_beat).abs() < 0.0005,
        "main vowel must land on beat: {} vs {}",
        main_vowel.t0,
        chuang_beat
    );

    // planned_tokens 的 timings 与音符拍点关系：声母 token 0 的区间在字首拍点之前。
    let notes = studio_notes();
    let tmap: std::collections::HashMap<_, _> = planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        VoiceBody::Female,
        &[],
    )
    .unwrap()
    .timings
    .into_iter()
    .collect();
    let chuang_n = notes.iter().find(|n| n.id == "n_chuang").unwrap();
    let ch_t = &tmap["n_chuang"];
    assert!(
        ch_t[0].t0_tick < chuang_n.start_tick as f64 - 20.0,
        "onset token must extend left of note start (preutterance): {:?} start={}",
        ch_t[0],
        chuang_n.start_tick
    );
    assert!(ch_t[0].t1_tick <= chuang_n.start_tick as f64 + 2.0);

    // 改声母时长（前发声）：段宽精确等于目标 tick，且右边界 b 不动、字首拍点不动、后续拍点不动。
    let before = &tmap["n_chuang"];
    let ov = vec![("n_chuang".to_owned(), 0u64, 150i64)];
    let after_map: std::collections::HashMap<_, _> = planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        VoiceBody::Female,
        &ov,
    )
    .unwrap()
    .timings
    .into_iter()
    .collect();
    let after = &after_map["n_chuang"];
    let got_w = after[0].t1_tick - after[0].t0_tick;
    assert!(
        (got_w - 150.0).abs() < 0.5,
        "preutterance width must equal target ticks: {got_w} vs 150"
    );
    assert!(
        (after[0].t1_tick - before[0].t1_tick).abs() < 1e-5,
        "vowel-side boundary b moved: {} -> {}",
        before[0].t1_tick,
        after[0].t1_tick
    );
    assert!(
        (after[1].t0_tick - before[1].t0_tick).abs() < 1e-5,
        "next token start moved unexpectedly"
    );
    // 其他音符的声母左端/拍点不动性由 with_moved_endpoint 固定锚点保证，直接测 LinearWarp：
    let anchors = vec![1.0, 2.0, 3.0, 4.0];
    let g = LinearWarp::with_moved_endpoint(1.2, 1.3, (1.5, 1.5), &anchors, 20.0);
    for bt in [0.0, 1.0, 2.0, 3.0, 4.0, 20.0] {
        assert!(
            (g.eval(bt) - bt).abs() < 1e-9,
            "anchor {bt} moved by g: {}",
            g.eval(bt)
        );
    }
    assert!((g.eval(1.5) - 1.5).abs() < 1e-9, "partner must stay fixed");
    assert!(
        (g.eval(1.2) - 1.3).abs() < 1e-9,
        "moving endpoint hits target"
    );
    let g_clamp = LinearWarp::with_moved_endpoint(1.2, 1.7, (1.5, 1.5), &anchors, 20.0);
    assert!(
        g_clamp.eval(1.2) < 1.5,
        "clamped endpoint never crosses stationary partner b"
    );
    for pair in g_clamp.knots.windows(2) {
        assert!(
            pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1,
            "knots strictly increasing"
        );
    }
}

#[test]
fn token_limits_keep_model_bounds_without_fixed_720_or_7680_cap() {
    assert_eq!(super::token_duration_limits_ticks(0, 500), (1, 500));
    assert_eq!(super::token_duration_limits_ticks(2, 20000), (2, 20000));
    assert_eq!(super::token_duration_limits_ticks(100, 40), (100, 100));
}

#[test]
fn planned_tokens_runs_once_and_reads_duration_in_ticks_not_seconds() {
    assert_eq!(
        super::planned_duration_ticks(&super::TokenTiming {
            index: 0,
            t0_tick: 100.0,
            t1_tick: 580.0,
            min_dur_tick: 1,
            max_dur_tick: 20000,
        }),
        480
    );
    let notes = studio_notes();
    let planned = super::planned_tokens(
        &notes,
        &crate::RenderTempoMap::constant(480, 112.0, 0),
        super::VoiceBody::Female,
        &[],
    )
    .unwrap();
    assert!(!planned.timings.is_empty());
    assert_eq!(planned.durations_sec.len(), planned.timings.len());
    for ((id_d, secs), (id_t, ticks)) in planned.durations_sec.iter().zip(planned.timings.iter()) {
        assert_eq!(id_d, id_t);
        assert_eq!(secs.len(), ticks.len());
    }
    assert!(
        super::planned_tokens(
            &[],
            &crate::RenderTempoMap::constant(480, 112.0, 0),
            super::VoiceBody::Female,
            &[],
        )
        .unwrap()
        .timings
        .is_empty()
    );
}

#[test]
fn variable_tempo_maps_note_seconds_and_duration_pin_ticks_after_change() {
    use parhelion_app::{TempoEvent, TimelineSnapshot};
    let notes = vec![
        NoteView {
            id: "n_before".into(),
            start_tick: 8640,
            end_tick: 9120,
            content: parhelion_app::NoteContent {
                pitch: 64.into(),
                lyric: Some("窗".into()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        },
        NoteView {
            id: "n_after".into(),
            start_tick: 9120,
            end_tick: 9600,
            content: parhelion_app::NoteContent {
                pitch: 67.into(),
                lyric: Some("云".into()),
                explicit_phonemes: None,
                melisma_flag: false,
            },
        },
    ];
    let timeline = TimelineSnapshot {
        tpqn: 480,
        tempo_events: vec![
            TempoEvent {
                tick: 0,
                milli_bpm: 120_000,
            },
            TempoEvent {
                tick: 9120,
                milli_bpm: 90_000,
            },
        ],
        time_sigs: vec![(1, (4, 4)), (5, (3, 4))],
    };
    let map = crate::RenderTempoMap::from_timeline(&timeline, 0, 1.0, 112_000).unwrap();
    assert!(((map.sec_at_tick(9600) - map.sec_at_tick(8640)) - 7.0 / 6.0).abs() < 1e-12);

    let ov = vec![("n_after".to_owned(), 0u64, 150i64)];
    let planned = super::planned_tokens(&notes, &map, VoiceBody::Female, &ov).unwrap();
    let after_t = planned
        .timings
        .iter()
        .find(|(id, _)| id == "n_after")
        .map(|(_, t)| t)
        .expect("timings for n_after");
    let width = after_t[0].t1_tick - after_t[0].t0_tick;
    assert!(
        (width - 150.0).abs() < 1.0,
        "onset duration override width after tempo change must be 150 ticks: {width}"
    );
    assert!(
        (after_t[0].t0_tick - 9120.0).abs() < 0.05,
        "score beat at 9120 must stay fixed as anchor tick: {}",
        after_t[0].t0_tick
    );

    let const_map = crate::RenderTempoMap::constant(480, 120.0, 0);
    let base = RenderJob {
        graph: None,
        notes: notes.clone(),
        tpqn: 480,
        bpm: 120.0,
        tempo: map.clone(),
        body: VoiceBody::Female,
        pitch_engine: PitchEngineKind::Portamento,
        pitch_offsets: Vec::new(),
        score_pitches: Vec::new(),
        duration_overrides: Vec::new(),
        start_tick: 0,
        port_deliveries: None,
    };
    let cancel = AtomicBool::new(false);
    let var_out = run_pipeline(&base, PipelineCache::default(), &cancel).unwrap();
    let const_out = run_pipeline(
        &base.with_tempo_map(const_map),
        PipelineCache::default(),
        &cancel,
    )
    .unwrap();
    let diff = var_out.duration_sec - const_out.duration_sec;
    assert!(
        diff > 0.08 && diff < 0.28,
        "audio duration should lengthen by ~1/6s across 120->90 change, got {diff}"
    );
}

#[test]
fn non_chimera_g2p_stage_executes_via_adapter_registry_without_central_match() {
    use crate::adapter::execution::{Identity, Registry, Stage};
    use crate::adapter::{
        AcousticAdapter, DagEdge, DagSpec, ExtraInputSpec, PortSpec, PortType, RenderRequest,
        StageNodeSpec, WaveformOutput,
    };
    use crate::pipeline::graph::run_pipeline_with_adapters;
    use crate::pipeline::{RenderJob, Value};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct MockG2pStage;
    impl Stage<Value> for MockG2pStage {
        fn identity(&self) -> Identity {
            Identity {
                version: "mock-g2p.v1".into(),
                resources: BTreeMap::from([("lexicon".into(), "mock-v1".into())]),
            }
        }
        fn validate(&self, node: &StageNodeSpec) -> Result<(), String> {
            if node.inputs.len() == 1 && node.outputs.len() == 1 {
                Ok(())
            } else {
                Err("mock g2p ports mismatch".into())
            }
        }
        fn run(
            &self,
            _node: &StageNodeSpec,
            inputs: &BTreeMap<&str, &Value>,
            _cancel: &AtomicBool,
        ) -> Result<BTreeMap<String, Value>, String> {
            let Some(Data::Score(score)) = inputs.get("score").map(|v| &*v.0) else {
                return Err("missing score".into());
            };
            let syl =
                chimera::phonetics::mandarin::pinyin_syllable("a1", "啊").ok_or("valid pinyin")?;
            let syllables: Vec<_> = score.clipped.iter().map(|_| syl.clone()).collect();
            Ok(BTreeMap::from([(
                "phones".into(),
                Value(Arc::new(Data::Phones(vec![syllables]))),
            )]))
        }
    }

    struct MockPcmStage;
    impl Stage<Value> for MockPcmStage {
        fn identity(&self) -> Identity {
            Identity {
                version: "mock-pcm.v1".into(),
                resources: BTreeMap::from([("synth".into(), "mock-v1".into())]),
            }
        }
        fn validate(&self, _node: &StageNodeSpec) -> Result<(), String> {
            Ok(())
        }
        fn run(
            &self,
            _node: &StageNodeSpec,
            _inputs: &BTreeMap<&str, &Value>,
            _cancel: &AtomicBool,
        ) -> Result<BTreeMap<String, Value>, String> {
            Ok(BTreeMap::from([(
                "pcm".into(),
                Value(Arc::new(Data::Pcm(vec![0.25; 512]))),
            )]))
        }
    }

    struct MockAdapter;
    impl AcousticAdapter for MockAdapter {
        fn id(&self) -> &'static str {
            "mock.g2p_engine"
        }
        fn display_name(&self) -> &'static str {
            "Mock G2P 引擎"
        }
        fn dag_spec(&self) -> DagSpec {
            DagSpec {
                stages: vec![
                    StageNodeSpec {
                        id: "g2p".into(),
                        kind: "mock.lyrics_to_phonemes".into(),
                        dependency: self
                            .installed_dependency("mock.lyrics_to_phonemes")
                            .unwrap(),
                        params: Default::default(),
                        label: "Mock G2P".into(),
                        inputs: vec![PortSpec::score_input()],
                        outputs: vec![PortSpec::required("phones", PortType::Phonemes)],
                        supported_pins: vec![],
                    },
                    StageNodeSpec {
                        id: "pcm".into(),
                        kind: "mock.phonemes_to_pcm".into(),
                        dependency: self.installed_dependency("mock.phonemes_to_pcm").unwrap(),
                        params: Default::default(),
                        label: "Mock PCM".into(),
                        inputs: vec![PortSpec::required("phones", PortType::Phonemes)],
                        outputs: vec![PortSpec::required("pcm", PortType::Waveform)],
                        supported_pins: vec![],
                    },
                ],
                edges: vec![DagEdge {
                    from_stage: "g2p".into(),
                    from_port: "phones".into(),
                    to_stage: "pcm".into(),
                    to_port: "phones".into(),
                }],
                terminal_stage: "pcm".into(),
                terminal_port: "pcm".into(),
                seam: None,
            }
        }
        fn extra_inputs(&self) -> Vec<ExtraInputSpec> {
            vec![]
        }
        fn voicebank_digest(&self) -> Option<String> {
            None
        }
        fn phonology_digest(&self) -> Option<String> {
            Some("mock-ph".into())
        }
        fn render_waveform(
            &self,
            _r: &RenderRequest,
            _c: &AtomicBool,
        ) -> Result<WaveformOutput, String> {
            Err("unused".into())
        }
        fn register_stages(&self, _job: &RenderJob, registry: &mut Registry<Value>) {
            registry.insert("mock.lyrics_to_phonemes".into(), Box::new(MockG2pStage));
            registry.insert("mock.phonemes_to_pcm".into(), Box::new(MockPcmStage));
        }
        fn installed_dependency(&self, kind: &str) -> Result<Option<Identity>, String> {
            match kind {
                "mock.lyrics_to_phonemes" => Ok(Some(Identity {
                    version: "mock-g2p.v1".into(),
                    resources: BTreeMap::from([("lexicon".into(), "mock-v1".into())]),
                })),
                "mock.phonemes_to_pcm" => Ok(Some(Identity {
                    version: "mock-pcm.v1".into(),
                    resources: BTreeMap::from([("synth".into(), "mock-v1".into())]),
                })),
                _ => Ok(None),
            }
        }
    }

    let mut adapters = crate::adapter::AdapterRegistry::new();
    adapters
        .register(Arc::new(crate::adapter::chimera::ChimeraAdapter::new()))
        .unwrap();
    adapters.register(Arc::new(MockAdapter)).unwrap();

    let graph = Arc::new(MockAdapter).dag_spec().instantiate().unwrap();
    let mut job = base_job();
    job.graph = Some(graph);
    job.notes = vec![sample_notes()[0].clone()];
    let out =
        run_pipeline_with_adapters(&job, &adapters, Default::default(), &AtomicBool::new(false))
            .unwrap();
    assert_eq!(out.samples, vec![0.25; 512]);

    // 未注册算子 kind 明确失败
    let mut unknown = MockAdapter.dag_spec();
    unknown.stages[0].kind = "mock.uninstalled_g2p".into();
    let mut bad_job = base_job();
    bad_job.graph = Some(unknown.instantiate().unwrap());
    assert!(
        run_pipeline_with_adapters(
            &bad_job,
            &adapters,
            Default::default(),
            &AtomicBool::new(false)
        )
        .is_err()
    );
}

fn seam_delivery_fixture(
    track_seam: &parhelion::seam::TrackSeam,
    seam_spec: &crate::adapter::GraphBoundarySpec,
) -> (
    parhelion_app::SvsSession,
    parhelion_app::PinCheckReport,
    RenderJob,
) {
    use parhelion_app::{GenerationGraphRef, LocalPoint, NewNote, PinDraft, PinHost, SvsSession};
    use parhelion_host::pin_base_digest;

    let mut session = SvsSession::new("seam-delivery-pcm", "lead", 480).unwrap();
    for (id, start, lyric, pitch) in [
        ("n0", 0_u64, "风", 60),
        ("n1", 480_u64, "吹", 64),
        ("n2", 960_u64, "过", 67),
    ] {
        let mut note = NewNote::new(id, start, start + 480, pitch);
        note.content.lyric = Some(lyric.to_owned());
        session
            .insert_note(session.history_pin(), "lead", note)
            .unwrap();
    }
    session
        .set_track_seam(session.history_pin(), "lead", Some(track_seam.clone()))
        .unwrap();

    let kernel_schema = seam_spec.to_kernel();
    let schema_for = move |_: &str, _: Option<GenerationGraphRef>| Some(kernel_schema.clone());
    let mint = |seq: u64, idx: u64| format!("seam-pcm-{seq}-{idx}");
    let host = PinHost {
        digest: &pin_base_digest,
        voicebank_digest: None,
        phonology_digest: Some("ph/seam-pcm"),
        phonemes: crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes),
        seam_schema_for: Some(&schema_for),
        source_phonology: None,
        source_phonemes: None,
        mint_id: &mint,
    };
    session
        .upsert_pins(
            session.history_pin(),
            vec![
                parhelion_app::PinUpsert::new(
                    "lead",
                    "n0",
                    PinDraft::PitchOffset(vec![
                        LocalPoint::from_offset_milli(0, 900),
                        LocalPoint::from_offset_milli(240, -1100),
                    ]),
                ),
                parhelion_app::PinUpsert::new(
                    "lead",
                    "n1",
                    PinDraft::Duration {
                        index: 0,
                        duration_tick: 96,
                    },
                ),
            ],
            &host,
        )
        .unwrap();

    let check = session.inspect_pins("lead", &host).unwrap();
    let notes = session.snapshot().track("lead").unwrap().notes.clone();
    let dag = crate::adapter::chimera::ChimeraAdapter::new().seam_dag_spec();
    let job = RenderJob {
        graph: Some(dag.instantiate().unwrap()),
        notes,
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
    (session, check, job)
}

fn full_builtin_track_seam() -> parhelion::seam::TrackSeam {
    use crate::adapter::SeamDeliveryKind;
    use parhelion::seam::ChannelDecl;
    parhelion::seam::TrackSeam {
        schema_id: "chimera.main.seam".into(),
        schema_version: 1,
        channels: vec![
            ChannelDecl {
                id: "pitch_offset".into(),
                value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
            },
            ChannelDecl {
                id: "duration".into(),
                value_schema: SeamDeliveryKind::DurationOverrides.expected_value_schema(),
            },
        ],
        routes: vec![
            ("pitch_offset".into(), "pitch_offset_in".into()),
            ("duration".into(), "duration_in".into()),
        ],
    }
}

#[test]
fn chimera_seam_template_declares_delivery_and_default_template_stays_unseamed() {
    use crate::adapter::{
        AcousticAdapter, SeamChannelDelivery, SeamDeliveryKind, graph::Edit, project_seam_delivery,
    };
    let adapter = crate::adapter::chimera::ChimeraAdapter::new();
    let default_dag = adapter.dag_spec();
    assert!(default_dag.seam.is_none());
    assert!(
        serde_json::to_value(&default_dag)
            .unwrap()
            .get("seam")
            .is_none()
    );

    let seam_dag = adapter.seam_dag_spec();
    seam_dag.validate().unwrap();
    assert_eq!(seam_dag.seam.as_ref().unwrap().id, "chimera.main.seam");

    let mut instance = default_dag.instantiate().unwrap();
    assert!(
        instance
            .commit(vec![Edit::Seam(seam_dag.seam.clone())])
            .unwrap()
            .is_some()
    );
    assert_eq!(instance.spec().seam, seam_dag.seam);

    assert_eq!(default_dag.stages.len(), 6);
    assert_eq!(seam_dag.stages.len(), 6);
    assert!(!seam_dag.stages.iter().any(|s| s.kind.contains("pins")));

    let mut bad_stage = seam_dag.clone();
    bad_stage.seam.as_mut().unwrap().inputs[0]
        .delivery
        .as_mut()
        .unwrap()
        .node = "missing_node".into();
    assert!(bad_stage.validate().is_err());
    assert!(bad_stage.instantiate().is_err());
    assert!(
        default_dag
            .instantiate()
            .unwrap()
            .commit(vec![Edit::Seam(bad_stage.seam.clone())])
            .is_err()
    );

    let mut wrong_consumer = seam_dag.clone();
    {
        let delivery = wrong_consumer.seam.as_mut().unwrap().inputs[0]
            .delivery
            .as_mut()
            .unwrap();
        delivery.node = "duration_predict".into();
        delivery.port = "raw".into();
    }
    assert!(
        wrong_consumer.validate().is_err(),
        "音高偏移 delivery 指向 DurationPlan 端口应拒绝"
    );

    let mut wrong_schema = seam_dag.clone();
    wrong_schema.seam.as_mut().unwrap().inputs[2].value_schema =
        SeamDeliveryKind::PitchOffsets.expected_value_schema();
    assert!(wrong_schema.validate().is_err());

    // `project_seam_delivery` 的非内置 channel 配内置 delivery 走 Incompatible 分支（纯投影防御）
    let mut custom_channel_seam = full_builtin_track_seam();
    custom_channel_seam
        .channels
        .push(parhelion::seam::ChannelDecl {
            id: "energy".into(),
            value_schema: SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        });
    custom_channel_seam
        .routes
        .push(("energy".into(), "score_pitch_in".into()));
    // energy 的 value_schema 与 score_pitch_in 不同 -> Incompatible（路由不兼容）
    let (_, check, _) =
        seam_delivery_fixture(&full_builtin_track_seam(), seam_dag.seam.as_ref().unwrap());
    let projection = project_seam_delivery(
        &custom_channel_seam,
        seam_dag.seam.as_ref().unwrap(),
        &check,
    );
    assert_eq!(
        projection.channels.get("energy"),
        Some(&SeamChannelDelivery::Incompatible)
    );
}

#[test]
fn seam_delivery_controls_pcm_and_distinguishes_effective_from_delivered() {
    use crate::adapter::{SeamChannelDelivery, SeamInputSlotSpec, project_seam_delivery};

    let track_seam = full_builtin_track_seam();
    let seam_spec = crate::adapter::chimera::ChimeraAdapter::new()
        .seam_dag_spec()
        .seam
        .unwrap();
    let (_, check, base_job) = seam_delivery_fixture(&track_seam, &seam_spec);
    assert_eq!(
        check.effective_count(),
        2,
        "两笔 pin 内核准入全部 Effective"
    );
    assert!(!check.lowered_pitch_offsets.is_empty());
    assert!(!check.lowered_durations.is_empty());

    let cancel = AtomicBool::new(false);
    let base = run_pipeline(&base_job, PipelineCache::default(), &cancel).unwrap();
    assert_eq!(base.invoked.len(), 6);
    assert!(
        base.port_outputs
            .contains_key(&("pitch_stage".to_owned(), "base".to_owned()))
    );
    assert!(
        base.port_outputs
            .contains_key(&("duration_predict".to_owned(), "raw".to_owned()))
    );

    // 1. 音高交付投影 -> 端口合并作用于 pitch_stage.base 输出并改变 PCM；内部基底预测器命中缓存不重跑
    let mut pitch_only_seam = track_seam.clone();
    pitch_only_seam.channels.truncate(1);
    pitch_only_seam.routes.truncate(1);
    let pitch_proj = project_seam_delivery(&pitch_only_seam, &seam_spec, &check);
    assert_eq!(
        pitch_proj.channels.get("pitch_offset"),
        Some(&SeamChannelDelivery::Delivered)
    );
    assert!(pitch_proj.duration_overrides.is_empty());
    let mut pitch_job = base_job.clone();
    pitch_job.pitch_offsets = pitch_proj.pitch_offsets;
    pitch_job.port_deliveries = Some(pitch_proj.deliveries);
    let pitch_out = run_pipeline(&pitch_job, base.cache.clone(), &cancel).unwrap();
    assert_eq!(pitch_out.invoked, vec!["vocal_tract_render".to_owned()]);
    assert_ne!(pitch_out.samples, base.samples);
    let pitch_port = ("pitch_stage".to_owned(), "base".to_owned());
    assert!(
        pitch_out.inner_port_outputs.contains_key(&pitch_port)
            && pitch_out.inner_port_outputs.get(&pitch_port)
                == base.inner_port_outputs.get(&pitch_port),
        "端口干预后 inner 切面仍保留未干预的原始基底曲线"
    );
    assert!(
        pitch_out.port_outputs.get(&pitch_port) != base.port_outputs.get(&pitch_port),
        "端口干预后 effective 切面反映合并后的生效音高曲线"
    );

    // 2. 时长交付投影 -> 端口合并作用于 duration_predict.raw 输出并改变 PCM；duration_predict 本身不重跑
    let mut dur_only_seam = track_seam.clone();
    dur_only_seam.channels.remove(0);
    dur_only_seam.routes.remove(0);
    let dur_proj = project_seam_delivery(&dur_only_seam, &seam_spec, &check);
    assert_eq!(
        dur_proj.channels.get("duration"),
        Some(&SeamChannelDelivery::Delivered)
    );
    assert!(dur_proj.pitch_offsets.is_empty());
    assert_eq!(dur_proj.duration_overrides.len(), 1);
    let mut dur_job = base_job.clone();
    dur_job.duration_overrides = dur_proj.duration_overrides;
    dur_job.port_deliveries = Some(dur_proj.deliveries);
    let dur_out = run_pipeline(&dur_job, pitch_out.cache, &cancel).unwrap();
    assert!(
        !dur_out
            .invoked
            .iter()
            .any(|id| id == "duration_predict" || id.contains("pins"))
    );
    assert!(dur_out.invoked.iter().any(|id| id == "vocal_tract_render"));
    assert_ne!(dur_out.samples, base.samples);

    // 3. pin 仍 Effective 且 check.lowered_* 非空，但路由到 delivery=None 的兼容槽 -> NoDeliveryTarget，PCM 回基线
    let mut alt_slot_spec = seam_spec.clone();
    alt_slot_spec.inputs.push(SeamInputSlotSpec {
        name: "pitch_offset_plain".into(),
        value_schema: crate::adapter::SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        required: false,
        source: None,
        delivery: None,
    });
    alt_slot_spec.inputs.push(SeamInputSlotSpec {
        name: "duration_plain".into(),
        value_schema: crate::adapter::SeamDeliveryKind::DurationOverrides.expected_value_schema(),
        required: false,
        source: None,
        delivery: None,
    });

    let mut unrouted_delivery_seam = track_seam.clone();
    unrouted_delivery_seam.routes[0].1 = "pitch_offset_plain".into();
    unrouted_delivery_seam.routes[1].1 = "duration_plain".into();
    let none_proj = project_seam_delivery(&unrouted_delivery_seam, &alt_slot_spec, &check);
    assert_eq!(
        none_proj.channels.get("pitch_offset"),
        Some(&SeamChannelDelivery::NoDeliveryTarget)
    );
    assert_eq!(
        none_proj.channels.get("duration"),
        Some(&SeamChannelDelivery::NoDeliveryTarget)
    );
    assert!(none_proj.pitch_offsets.is_empty());
    assert!(none_proj.duration_overrides.is_empty());
    let mut undelivered_job = base_job.clone();
    undelivered_job.pitch_offsets = none_proj.pitch_offsets;
    undelivered_job.duration_overrides = none_proj.duration_overrides;
    undelivered_job.port_deliveries = Some(none_proj.deliveries);
    let undelivered = run_pipeline(&undelivered_job, dur_out.cache, &cancel).unwrap();
    assert_eq!(undelivered.samples, base.samples);

    // 槽位 delivery 直接置 None 同样 NoDeliveryTarget 且不注入
    let mut slot_none_spec = seam_spec.clone();
    for slot in &mut slot_none_spec.inputs {
        slot.delivery = None;
    }
    let slot_none_proj = project_seam_delivery(&track_seam, &slot_none_spec, &check);
    assert!(
        slot_none_proj
            .channels
            .values()
            .all(|s| s == &SeamChannelDelivery::NoDeliveryTarget)
    );
    assert!(slot_none_proj.pitch_offsets.is_empty());

    // 4. 未知目标槽 / 非预期 channel 配内置 delivery -> Incompatible 且不注入
    let mut unknown_target = track_seam.clone();
    unknown_target.routes[0].1 = "does_not_exist".into();
    let unknown_proj = project_seam_delivery(&unknown_target, &seam_spec, &check);
    assert_eq!(
        unknown_proj.channels.get("pitch_offset"),
        Some(&SeamChannelDelivery::Incompatible)
    );
    assert!(unknown_proj.pitch_offsets.is_empty());
    assert_eq!(
        unknown_proj.channels.get("duration"),
        Some(&SeamChannelDelivery::Delivered)
    );

    let mut mismatched_channel = track_seam.clone();
    mismatched_channel
        .channels
        .push(parhelion::seam::ChannelDecl {
            id: "custom_pitch_like".into(),
            value_schema: crate::adapter::SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        });
    // 第二个路由目标同 pitch_offset_in 会 DuplicateRouteTarget，改用独立同 schema delivery 槽
    let mut extra_delivery_spec = seam_spec.clone();
    extra_delivery_spec.inputs.push(SeamInputSlotSpec {
        name: "pitch_offset_extra".into(),
        value_schema: crate::adapter::SeamDeliveryKind::PitchOffsets.expected_value_schema(),
        required: false,
        source: None,
        delivery: Some(crate::adapter::SeamDeliverySpec {
            kind: crate::adapter::SeamDeliveryKind::PitchOffsets,
            node: "pitch_stage".into(),
            port: "base".into(),
        }),
    });
    mismatched_channel
        .routes
        .push(("custom_pitch_like".into(), "pitch_offset_extra".into()));
    let mismatch_proj = project_seam_delivery(&mismatched_channel, &extra_delivery_spec, &check);
    assert_eq!(
        mismatch_proj.channels.get("custom_pitch_like"),
        Some(&SeamChannelDelivery::Incompatible)
    );
    assert_eq!(
        mismatch_proj.pitch_offsets.len(),
        check.lowered_pitch_offsets.len(),
        "仅 pitch_offset 自身 Delivered 桶注入一次"
    );
}

#[test]
fn seam_delivery_pipeline_cache_reexecutes_and_recovers_baseline() {
    use crate::adapter::project_seam_delivery;

    let track_seam = full_builtin_track_seam();
    let seam_spec = crate::adapter::chimera::ChimeraAdapter::new()
        .seam_dag_spec()
        .seam
        .unwrap();
    let (_, check, base_job) = seam_delivery_fixture(&track_seam, &seam_spec);
    let projection = project_seam_delivery(&track_seam, &seam_spec, &check);

    let cancel = AtomicBool::new(false);
    let base = run_pipeline(&base_job, PipelineCache::default(), &cancel).unwrap();

    let mut delivered_job = base_job.clone();
    delivered_job.pitch_offsets = projection.pitch_offsets.clone();
    delivered_job.duration_overrides = projection.duration_overrides.clone();
    delivered_job.port_deliveries = Some(projection.deliveries);
    let delivered = run_pipeline(&delivered_job, base.cache, &cancel).unwrap();
    assert!(
        delivered
            .invoked
            .iter()
            .any(|id| id == "vocal_tract_render")
    );
    assert_ne!(delivered.samples, base.samples);

    let cached_hit = run_pipeline(&delivered_job, delivered.cache, &cancel).unwrap();
    assert!(
        cached_hit.invoked.is_empty(),
        "同参数命中缓存不重新执行节点"
    );
    assert_eq!(cached_hit.samples, delivered.samples);

    let restored = run_pipeline(&base_job, cached_hit.cache, &cancel).unwrap();
    assert_eq!(restored.samples, base.samples);
}

#[test]
fn delivery_targets_renamed_producer_port_by_portref_without_pin_nodes() {
    use crate::adapter::{SeamChannelDelivery, project_seam_delivery};
    let track_seam = full_builtin_track_seam();
    let adapter = crate::adapter::chimera::ChimeraAdapter::new();
    let mut dag = adapter.seam_dag_spec();
    for node in &mut dag.stages {
        if node.id == "pitch_stage" {
            node.id = "pitch_pred_custom".into();
        }
    }
    for edge in &mut dag.edges {
        if edge.from_stage == "pitch_stage" {
            edge.from_stage = "pitch_pred_custom".into();
        }
        if edge.to_stage == "pitch_stage" {
            edge.to_stage = "pitch_pred_custom".into();
        }
    }
    for slot in &mut dag.seam.as_mut().unwrap().inputs {
        if let Some(delivery) = &mut slot.delivery
            && delivery.node == "pitch_stage"
        {
            delivery.node = "pitch_pred_custom".into();
            delivery.port = "base".into();
        }
    }
    dag.validate().unwrap();
    assert!(!dag.stages.iter().any(|s| s.id == "pitch_pins"));
    let seam = dag.seam.as_ref().unwrap();

    let (_, check, base_job) = seam_delivery_fixture(&track_seam, seam);
    let cancel = AtomicBool::new(false);
    let proj = project_seam_delivery(&track_seam, seam, &check);
    assert_eq!(
        proj.channels.get("pitch_offset"),
        Some(&SeamChannelDelivery::Delivered)
    );
    assert!(
        proj.deliveries
            .iter()
            .any(|(pr, _)| pr.node == "pitch_pred_custom" && pr.port == "base")
    );
    let mut job = base_job;
    job.graph = Some(dag.instantiate().unwrap());
    job.pitch_offsets = proj.pitch_offsets;
    job.duration_overrides = proj.duration_overrides;
    job.port_deliveries = Some(proj.deliveries);
    let out = run_pipeline(&job, PipelineCache::default(), &cancel).unwrap();
    let mut baseline_job = job.clone();
    baseline_job.pitch_offsets = Vec::new();
    baseline_job.duration_overrides = Vec::new();
    baseline_job.port_deliveries = Some(Vec::new());
    let baseline = run_pipeline(&baseline_job, PipelineCache::default(), &cancel).unwrap();
    assert_ne!(out.samples, baseline.samples);
    assert!(
        out.port_outputs
            .contains_key(&("pitch_pred_custom".to_owned(), "base".to_owned()))
    );
}
