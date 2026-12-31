use super::*;

pub(crate) struct PitchControl {
    curve: PitchCurve,
    pins: PitchIntervention,
    strip_vibrato: bool,
}

impl PitchControl {
    pub(crate) fn new(base: &PitchCurve, pins: PitchIntervention, strip_vibrato: bool) -> Self {
        Self {
            curve: pins.apply(base),
            pins,
            strip_vibrato,
        }
    }
}

fn strip_pitch_gestures(gestures: &[Gesture], strip_vibrato: bool) -> Vec<Gesture> {
    gestures
        .iter()
        .cloned()
        .filter_map(|mut g| {
            g.targets.remove(ControlKey::F0);
            if strip_vibrato {
                g.targets.remove(ControlKey::VIBRATO);
            }
            if g.targets.is_empty() { None } else { Some(g) }
        })
        .collect()
}

pub(crate) fn synthesize(
    body: VoiceBody,
    artic: &ArticPlan,
    pitch: &PitchControl,
    cancel: &AtomicBool,
) -> Result<Vec<f32>, String> {
    let pitch_curve = &pitch.curve;
    let mut voice = HumanVoice::new(FS, body.human_body(), 2);
    let explicit_curve = pitch_curve.segments.is_some();
    let first_hz = pitch_curve
        .sample_at(LEAD_IN_SEC)
        .unwrap_or_else(|| midi_to_hz(artic.first_midi));
    if explicit_curve {
        // 基底与手调都在同一条显式曲线上：去掉 score 的 F0/颤音手势，直接驱动 source.f0。
        // 这样屏幕上的金线就是送入声道的目标 F0（只差 3ms 滑音平滑常数）。
        let strip_vib = pitch.strip_vibrato;
        let gestures = strip_pitch_gestures(&artic.gestures, strip_vib);
        voice.schedule(&gestures);
        voice.set_source(&SourcePatch {
            f0: Some(first_hz),
            glide: Some(0.003),
            vibrato_depth: Some(0.0),
            drift: Some(0.0),
            voiced: Some(true),
            pressure: Some(9.0),
            tension: Some(0.55),
            ..Default::default()
        });
    } else {
        voice.schedule(&artic.gestures);
        voice.set_source(&SourcePatch {
            f0: Some(first_hz),
            vibrato_depth: Some(0.0),
            voiced: Some(true),
            pressure: Some(9.0),
            tension: Some(0.55),
            ..Default::default()
        });
        voice.bend = 1.0;
        voice.bend_glide = Some(0.005);
    }

    let total_samples = js_round(FS * (artic.end_sec + 0.4)) as usize;
    let mut out = vec![0.0f32; total_samples];
    for block in out.chunks_mut(64) {
        if cancel.load(Ordering::Relaxed) {
            return Err("渲染已取消".into());
        }
        if explicit_curve {
            if let Some(f0) = pitch_curve.sample_at(voice.clock) {
                voice.set_source(&SourcePatch::f0(f0));
            }
        } else {
            voice.bend = pitch.pins.bend_ratio_at(voice.clock);
        }
        voice.render(block);
    }
    Ok(out)
}
