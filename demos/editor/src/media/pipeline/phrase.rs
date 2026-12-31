use super::*;

#[test]
fn duration_edits_reuse_untouched_prediction() {
    chimera::init();
    let note = NoteView {
        id: "lead".into(),
        start_tick: 0,
        end_tick: 480,
        content: parhelion_app::NoteContent {
            pitch: 60.into(),
            lyric: Some("风".into()),
            explicit_phonemes: None,
            melisma_flag: false,
        },
    };
    let tempo = RenderTempoMap::constant(480, 120.0, 0);
    let raw = predict_phrase(
        &[&note],
        &[syllable_for_note(&note.content)],
        &tempo,
        VoiceBody::Female,
    );
    let original = articulate(&raw, intervene_duration(&raw, &[]));
    let edited = articulate(&raw, intervene_duration(&raw, &[(note.id.clone(), 0, 160)]));
    assert_ne!(edited.token_spans_sec, original.token_spans_sec);
    let restored = articulate(&raw, intervene_duration(&raw, &[]));
    assert_eq!(restored.token_spans_sec, original.token_spans_sec);
    assert_eq!(restored.end_sec, original.end_sec);
}

fn expanded_ipas(ipa: &str) -> Vec<String> {
    match expand(ipa) {
        Some(parts) => parts.iter().map(|p| (*p).to_owned()).collect(),
        None => vec![ipa.to_owned()],
    }
}

#[derive(Clone, Debug)]
struct TokenSlot {
    note_local: usize,
    token_index: usize,
    ipa: String,
}

fn chain_head_syllable(syls: &[Syllable], mut k: usize) -> (usize, &Syllable) {
    while k > 0 && syls[k].melisma == Some(true) {
        k -= 1;
    }
    (k, &syls[k])
}

/// 按 `sing.rs` 段拼装顺序列出 `plan.segments` 应有的 `(音符局部序号, token 下标, IPA)` 序列。
fn push_slot_for(slots: &mut Vec<TokenSlot>, owner: usize, tok: usize, ipa_src: &str) {
    for ipa in expanded_ipas(ipa_src) {
        slots.push(TokenSlot {
            note_local: owner,
            token_index: tok,
            ipa,
        });
    }
}

fn expected_token_slots(syls: &[Syllable]) -> Vec<TokenSlot> {
    let n = syls.len();
    let mut slots = Vec::new();
    for k in 0..n {
        let syl = &syls[k];
        let mel = syl.melisma == Some(true);
        let onset_len = syl.onset.len();
        let nuc_tok = if mel { 0 } else { onset_len };
        if !mel {
            for (ci, c) in syl.onset.iter().enumerate() {
                push_slot_for(&mut slots, k, ci, &c.ipa);
            }
        }
        if !mel && let Some(a) = onglide(&syl.nucleus.ipa) {
            push_slot_for(&mut slots, k, nuc_tok, a);
        }
        let next_melisma = k + 1 < n && syls[k + 1].melisma == Some(true);
        let nuc = syl.nucleus.ipa.as_str();
        match offglide(nuc).filter(|_| !next_melisma) {
            Some(b) => {
                push_slot_for(&mut slots, k, nuc_tok, held_vowel(nuc));
                push_slot_for(&mut slots, k, nuc_tok, b);
            }
            None => push_slot_for(&mut slots, k, nuc_tok, held_vowel(nuc)),
        }
        if !next_melisma {
            let (head_idx, head_syl) = chain_head_syllable(syls, k);
            let head_tokens = tokens_for_syllable(head_syl, head_syl.melisma == Some(true));
            for (ci, c) in head_syl.coda.iter().enumerate() {
                let tok_idx = head_syl.onset.len() + 1 + ci;
                // melisma 首音符自身 token 表只含韵母时，韵尾段不计入它的 token 时长表，但仍占时间轴位置。
                let owner_tok = if tok_idx < head_tokens.len() {
                    tok_idx
                } else {
                    usize::MAX
                };
                push_slot_for(&mut slots, head_idx, owner_tok, &c.ipa);
            }
        }
    }
    slots
}

fn apply_warp_to_gestures(gestures: &mut [Gesture], warp: &LinearWarp) {
    for g in gestures.iter_mut() {
        g.t0 = warp.eval(g.t0);
        g.t1 = warp.eval(g.t1).max(g.t0);
        let span = (g.t1 - g.t0).max(0.0);
        if g.ramp_in > span {
            g.ramp_in = span;
        }
        if g.ramp_out > span {
            g.ramp_out = span;
        }
    }
}

struct PhraseArtic {
    gestures: Vec<Gesture>,
    end_sec: f64,
    token_durations: Vec<Vec<f64>>,
    /// 每个 token 当前扭曲后的真实秒数区间 `(u, v)`（plan 时间坐标，可早于字首拍点）。
    token_spans_sec: Vec<Vec<(f64, f64)>>,
    /// 每个 token 拖动可动边界时避免时间折叠的 `(min_dur_sec, max_dur_sec)`。
    token_limits_sec: Vec<Vec<(f64, f64)>>,
}

pub(crate) struct RawPhrase {
    gestures: Vec<Gesture>,
    end_sec: f64,
    bounds: Vec<Vec<Option<(f64, f64)>>>,
    beat_origins: Vec<f64>,
    horizon: f64,
    matched: bool,
    tempo: RenderTempoMap,
    roles: Vec<Vec<SegmentRole>>,
    note_ids: Vec<String>,
}

fn predict_phrase(
    notes: &[&NoteView],
    syls: &[Syllable],
    tempo: &RenderTempoMap,
    body: VoiceBody,
) -> RawPhrase {
    let phrase_start_tick = notes[0].start_tick;
    let bpm_ref = tempo.effective_bpm_at(i64_tick(phrase_start_tick));
    let beat_sec_ref = 60.0 / bpm_ref;
    // `plan_song` 内部只把 `beats` 乘以参考 `beat` 得到秒数，按真实秒长折算 `beats`
    // 可让它在分段变速下仍把字首/字尾锚在速度映射的真实秒位置。
    let sung_notes: Vec<SungNote> = notes
        .iter()
        .zip(syls)
        .map(|(n, s)| {
            let note_sec =
                tempo.sec_at_tick(i64_tick(n.end_tick)) - tempo.sec_at_tick(i64_tick(n.start_tick));
            SungNote {
                midi: crate::pitch_support::semitone_f64(&n.content.pitch),
                beats: note_sec / beat_sec_ref,
                syl: s.clone(),
            }
        })
        .collect();
    let t0 = tempo.sec_at_tick(i64_tick(phrase_start_tick));
    let plan = plan_song(
        &sung_notes,
        &SongOptions {
            body: body.chimera_name().into(),
            bpm: bpm_ref,
            t0,
            vibrato: 26.0,
        },
    );
    let roles: Vec<Vec<SegmentRole>> = notes
        .iter()
        .zip(syls)
        .map(|(note, syllable)| {
            tokens_for_syllable(syllable, note.content.melisma_flag)
                .into_iter()
                .map(|token| token.role)
                .collect()
        })
        .collect();
    let token_counts: Vec<_> = roles.iter().map(Vec::len).collect();
    let slots = expected_token_slots(syls);

    // 逐 slot 匹配 plan.segments 的 IPA 序列，成功时得到每个 token 的真实规划起止秒。
    let mut matched = plan.segments.len() == slots.len();
    let mut slot_bounds: Vec<Option<(f64, f64)>> = vec![None; slots.len()];
    if matched {
        for (i, slot) in slots.iter().enumerate() {
            if plan.segments[i].ipa != slot.ipa {
                #[cfg(test)]
                eprintln!(
                    "SLOT MISMATCH at {}: expected '{}' got '{}' (slots={} segs={})",
                    i,
                    slot.ipa,
                    plan.segments[i].ipa,
                    slots.len(),
                    plan.segments.len()
                );
                matched = false;
                break;
            }
            slot_bounds[i] = Some((plan.segments[i].t0, plan.segments[i].t1));
        }
    }

    let mut cur_bounds: Vec<Vec<Option<(f64, f64)>>> =
        token_counts.iter().map(|&cnt| vec![None; cnt]).collect();
    if matched {
        for (slot, bound) in slots.iter().zip(slot_bounds.iter()) {
            if slot.token_index == usize::MAX
                || slot.token_index >= cur_bounds[slot.note_local].len()
            {
                continue;
            }
            let entry = &mut cur_bounds[slot.note_local][slot.token_index];
            *entry = Some(match (*entry, *bound) {
                (Some((a, b)), Some((c, d))) => (a.min(c), b.max(d)),
                (None, Some(b)) => b,
                (x, _) => x.unwrap_or((t0, t0)),
            });
        }
    }

    // 拍点锚点：所有音符的 score 拍点在真实速度映射下永不移动。
    let beat_origins: Vec<f64> = notes
        .iter()
        .map(|n| tempo.sec_at_tick(i64_tick(n.start_tick)))
        .collect();
    let mut horizon = plan.end.max(t0 + 1.0) + 20.0;
    for &b in &beat_origins {
        horizon = horizon.max(b + 20.0);
    }

    if !matched {
        // 兜底：按 token 默认权重均分字长，保证界面与时长仍有限合理。
        for i in 0..notes.len() {
            let n = notes[i];
            let s0 = beat_origins[i];
            let e0 = tempo.sec_at_tick(i64_tick(n.end_tick));
            let span = (e0 - s0).max(0.05);
            let cnt = token_counts[i].max(1);
            for (t, cell) in cur_bounds[i].iter_mut().enumerate().take(token_counts[i]) {
                let a = s0 + span * (t as f64 / cnt as f64);
                let b = s0 + span * ((t + 1) as f64 / cnt as f64);
                *cell = Some((a, b));
            }
        }
    }
    RawPhrase {
        gestures: plan.gestures,
        end_sec: plan.end,
        bounds: cur_bounds,
        beat_origins,
        horizon,
        matched,
        tempo: tempo.clone(),
        roles,
        note_ids: notes.iter().map(|note| note.id.clone()).collect(),
    }
}

#[derive(Clone)]
pub(crate) struct PhraseTimeline {
    warp: LinearWarp,
    bounds: Vec<Vec<Option<(f64, f64)>>>,
}

fn intervene_duration(
    raw: &RawPhrase,
    duration_overrides: &[(String, u64, i64)],
) -> PhraseTimeline {
    let mut cur_bounds = raw.bounds.clone();
    let beat_origins = raw.beat_origins.as_slice();
    let horizon = raw.horizon;
    let mut warp = LinearWarp::identity(horizon, beat_origins);
    if raw.matched {
        // 按音符与 token 下标顺序依次应用时长覆盖：
        // - 声母（前发声）移动左端 `a`、右端 `b` 不动（改前发声长度而韵母/滑音落拍不动）；
        // - 韵母/韵尾移动右端 `b`、左端 `a` 不动；
        // - 所有 score 拍点 `beat_origins` 在每次局部扭曲中都是显式不动点。
        let mut overrides: Vec<(usize, usize, i64)> = Vec::new();
        for (note_idx, id) in raw.note_ids.iter().enumerate() {
            for (ov_id, index, dur_tick) in duration_overrides {
                if ov_id == id && *dur_tick > 0 && (*index as usize) < raw.roles[note_idx].len() {
                    overrides.push((note_idx, *index as usize, *dur_tick));
                }
            }
        }
        overrides.sort_by_key(|(ni, ti, _)| (*ni, *ti));
        for (note_idx, tok_idx, dur_tick) in overrides {
            let Some((a, b)) = cur_bounds[note_idx][tok_idx] else {
                continue;
            };
            if b <= a {
                continue;
            }
            let is_onset = raw.roles[note_idx]
                .get(tok_idx)
                .is_some_and(|r| *r == SegmentRole::Onset);
            let (anchor, moved) = if is_onset {
                let b_tick = raw.tempo.tick_at_sec(b);
                let a_target = raw.tempo.sec_at_tick_f64(b_tick - dur_tick as f64);
                let dur_sec = (b - a_target).clamp(0.012, 1.2);
                (b, b - dur_sec)
            } else {
                let a_tick = raw.tempo.tick_at_sec(a);
                let b_target = raw.tempo.sec_at_tick_f64(a_tick + dur_tick as f64);
                let dur_sec = (b_target - a).clamp(0.012, 1.2);
                (a, a + dur_sec)
            };
            let g = if is_onset {
                LinearWarp::with_moved_endpoint(a, moved, (anchor, anchor), beat_origins, horizon)
            } else {
                LinearWarp::with_moved_endpoint(b, moved, (anchor, anchor), beat_origins, horizon)
            };
            warp = warp.compose(&g);
            for row in &mut cur_bounds {
                for cell in row.iter_mut() {
                    if let Some((u, v)) = *cell {
                        *cell = Some((g.eval(u), g.eval(v)));
                    }
                }
            }
        }
        #[cfg(test)]
        for &bt in beat_origins {
            debug_assert!(
                (warp.eval(bt) - bt).abs() < 1e-7,
                "beat anchor moved: {} -> {}",
                bt,
                warp.eval(bt)
            );
        }
    }

    #[cfg(test)]
    if raw.matched {
        for (row0, row1) in raw.bounds.iter().zip(cur_bounds.iter()) {
            for (b0, b1) in row0.iter().zip(row1.iter()) {
                if let (Some((ou, ov)), Some((u, v))) = (b0, b1) {
                    assert!(
                        (warp.eval(*ou) - *u).abs() < 1e-5 && (warp.eval(*ov) - *v).abs() < 1e-5,
                        "cur_bounds diverged from cumulative warp on gestures: warp(ou)={} u={} warp(ov)={} v={}",
                        warp.eval(*ou),
                        u,
                        warp.eval(*ov),
                        v
                    );
                }
            }
        }
    }

    PhraseTimeline {
        warp,
        bounds: cur_bounds,
    }
}

fn articulate(raw: &RawPhrase, timeline: PhraseTimeline) -> PhraseArtic {
    let PhraseTimeline {
        warp,
        bounds: cur_bounds,
    } = timeline;
    let token_counts: Vec<_> = raw.roles.iter().map(Vec::len).collect();
    let beat_origins = &raw.beat_origins;
    let horizon = raw.horizon;
    let mut token_spans_sec = Vec::with_capacity(token_counts.len());
    let mut token_limits_sec = Vec::with_capacity(token_counts.len());
    for i in 0..token_counts.len() {
        let roles_i = &raw.roles[i];
        let mut spans = Vec::with_capacity(token_counts[i]);
        let mut lims = Vec::with_capacity(token_counts[i]);
        for (cell, role_opt) in cur_bounds[i]
            .iter()
            .zip(roles_i.iter())
            .take(token_counts[i])
        {
            let (u, v) = (*cell).unwrap_or((beat_origins[i], beat_origins[i] + 0.05));
            spans.push((u, v));
            lims.push(LinearWarp::movable_duration_limits_sec(
                *role_opt == SegmentRole::Onset,
                u,
                v,
                beat_origins,
                horizon,
            ));
        }
        token_spans_sec.push(spans);
        token_limits_sec.push(lims);
    }

    let mut gestures = raw.gestures.clone();
    apply_warp_to_gestures(&mut gestures, &warp);
    let end_sec = warp.eval(raw.end_sec);
    let mut token_durations = Vec::with_capacity(token_counts.len());
    for row in &cur_bounds {
        token_durations.push(
            row.iter()
                .map(|b| b.map_or(0.08, |(u, v)| (v - u).max(0.01)))
                .collect(),
        );
    }

    PhraseArtic {
        gestures,
        end_sec,
        token_durations,
        token_spans_sec,
        token_limits_sec,
    }
}

/// 按与旧 `phonemize` 完全相同的分句规则把与音符一一对应的音节组装成乐句。
pub(crate) fn group_resolved_phrases(
    sorted: &[&NoteView],
    syllables: &[Syllable],
) -> Vec<Vec<Syllable>> {
    debug_assert_eq!(sorted.len(), syllables.len());
    let mut phrases = Vec::new();
    let mut current: Vec<Syllable> = Vec::new();
    let mut previous = None;
    for (note, syllable) in sorted.iter().zip(syllables.iter()) {
        if previous.is_some_and(|end: u64| note.start_tick > end)
            || current.last().is_some_and(|s| s.phrase_end)
        {
            phrases.push(std::mem::take(&mut current));
        }
        current.push(syllable.clone());
        previous = Some(note.end_tick);
    }
    if !current.is_empty() {
        phrases.push(current);
    }
    phrases
}

pub(crate) fn phonemize(sorted: &[&NoteView]) -> Vec<Vec<Syllable>> {
    chimera::init();
    let owned: Vec<NoteView> = sorted.iter().map(|n| (*n).clone()).collect();
    let g2p = crate::phonetics::g2p_track(&owned);
    let syllables: Vec<Syllable> = g2p
        .syllables
        .into_iter()
        .zip(sorted.iter())
        .map(|(syl, note)| syl.unwrap_or_else(|| syllable_for_note(&note.content)))
        .collect();
    group_resolved_phrases(sorted, &syllables)
}

pub(crate) fn predict(
    sorted: &[&NoteView],
    phones: &[Vec<Syllable>],
    tempo: &RenderTempoMap,
    body: VoiceBody,
) -> Result<Vec<RawPhrase>, String> {
    let mut notes = sorted;
    let mut predictions = Vec::new();
    for syllables in phones {
        if syllables.is_empty() || syllables.len() > notes.len() {
            return Err("乐句与音符数量不匹配".into());
        }
        let (phrase, rest) = notes.split_at(syllables.len());
        predictions.push(predict_phrase(phrase, syllables, tempo, body));
        notes = rest;
    }
    if !notes.is_empty() || predictions.is_empty() {
        return Err("没有有效乐句或音符未对齐".into());
    }
    Ok(predictions)
}

pub(crate) fn intervene(
    predictions: &[RawPhrase],
    overrides: &[(String, u64, i64)],
) -> Vec<PhraseTimeline> {
    predictions
        .iter()
        .map(|raw| intervene_duration(raw, overrides))
        .collect()
}

pub(crate) fn project(
    predictions: &[RawPhrase],
    timelines: &[PhraseTimeline],
    first_midi: f64,
) -> Result<ArticPlan, String> {
    let mut gestures = Vec::new();
    let mut note_token_durations = Vec::new();
    let mut note_token_timings = Vec::new();
    let mut end_sec = 0.0;
    if predictions.len() != timelines.len() {
        return Err("手势与时间轴未对齐".into());
    }
    for (raw, timeline) in predictions.iter().zip(timelines) {
        let pa = articulate(raw, timeline.clone());
        gestures.extend(pa.gestures);
        for (id, d) in raw.note_ids.iter().zip(pa.token_durations.into_iter()) {
            note_token_durations.push((id.clone(), d));
        }
        let to_tick = |sec: f64| -> f64 { raw.tempo.tick_at_sec(sec) };
        for ((id, spans), lims) in raw
            .note_ids
            .iter()
            .zip(pa.token_spans_sec.into_iter())
            .zip(pa.token_limits_sec.into_iter())
        {
            let list = spans
                .into_iter()
                .zip(lims)
                .enumerate()
                .map(|(idx, ((u, v), (min_s, max_s)))| {
                    let t0 = to_tick(u);
                    let t1 = to_tick(v);
                    let spt = raw.tempo.sec_at_tick_f64(t0 + 1.0) - raw.tempo.sec_at_tick_f64(t0);
                    let min_tick = (min_s / spt).ceil() as i64 + 1;
                    let max_tick = (max_s / spt).floor() as i64 - 1;
                    let (min_dur_tick, max_dur_tick) =
                        crate::pipeline::token_duration_limits_ticks(min_tick, max_tick);
                    TokenTiming {
                        index: idx as u64,
                        t0_tick: t0,
                        t1_tick: t1.max(t0 + 1.0),
                        min_dur_tick,
                        max_dur_tick,
                    }
                })
                .collect();
            note_token_timings.push((id.clone(), list));
        }
        end_sec = js_max(end_sec, pa.end_sec);
    }
    if end_sec <= 0.0 {
        return Err("没有有效时长的音符".into());
    }
    Ok(ArticPlan {
        gestures,
        end_sec,
        first_midi,
        note_token_durations,
        note_token_timings,
    })
}

pub(crate) fn end_time(raw: &[RawPhrase], timelines: &[PhraseTimeline]) -> f64 {
    raw.iter()
        .zip(timelines)
        .fold(0.0, |end, (phrase, timing)| {
            js_max(end, timing.warp.eval(phrase.end_sec))
        })
}

pub(crate) fn plan_articulation_parts(
    tempo: &RenderTempoMap,
    body: VoiceBody,
    overrides: &[(String, u64, i64)],
    sorted: &[&NoteView],
) -> Result<ArticPlan, String> {
    let sorted: Vec<_> = sorted
        .iter()
        .copied()
        .filter(|note| note.end_tick > note.start_tick)
        .collect();
    let raw = predict(&sorted, &phonemize(&sorted), tempo, body)?;
    project(
        &raw,
        &intervene(&raw, overrides),
        crate::pitch_support::semitone_f64(&sorted[0].content.pitch),
    )
}
