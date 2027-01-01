//! 歌词、显式音素、内核音素序列与 Chimera 音节的单一事实桥。
//!
//! 规则：
//! - 非连音音符的序列是 `[onset..., nucleus, coda...]`；
//! - `melisma_flag = true` 的延续音符序列只有韵母（延续元音，不重唱声母）；
//! - 送气辅音在码中用后缀 `ʰ` 区分（如 `tʂʰ` 表示 `ipa="tʂ", aspirated=Some(true)`），
//!   与 NeumeCore 拼音/音素检查使用同一字符串序列长度做时长 pin 校验。

use std::sync::OnceLock;

use chimera::phonetics::Segment;
use chimera::phonetics::Syllable;
use chimera::phonetics::english::EnglishG2P;
use chimera::phonetics::inventory::consonant_symbols;
use chimera::phonetics::mandarin::{MandarinLexicon, is_han, pinyin_syllable};
use chimera::phonetics::syllables::{Lang, lyrics_in};
use parhelion_app::{NoteContent, NoteView};

use crate::synth::load_mandarin_lexicon;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SegmentRole {
    Onset,
    Nucleus,
    Coda,
}

impl SegmentRole {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Onset => "声母",
            Self::Nucleus => "韵母",
            Self::Coda => "韵尾",
        }
    }

    pub fn duration_label_zh(self) -> &'static str {
        match self {
            Self::Onset => "前发声声母",
            Self::Nucleus => "韵母",
            Self::Coda => "韵尾",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PhonemeToken {
    pub code: String,
    pub display: String,
    pub role: SegmentRole,
    pub dur_sec: Option<f64>,
}

pub fn segment_code(seg: &Segment) -> String {
    if seg.aspirated == Some(true) {
        format!("{}ʰ", seg.ipa)
    } else {
        seg.ipa.clone()
    }
}

fn templates() -> &'static Vec<Segment> {
    static TEMPLATES: OnceLock<Vec<Segment>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        let refs = [
            "ba1", "pa1", "ma1", "fa1", "da1", "ta1", "na1", "la1", "ga1", "ka1", "ha1", "ja1",
            "qa1", "xia1", "zha1", "cha1", "sha1", "ra1", "za1", "ca1", "sa1", "ya1", "wa1", "ba1",
            "li1", "ge1", "re4", "si1", "zi1",
        ];
        let mut out = Vec::new();
        for py in refs {
            if let Some(syl) = pinyin_syllable(py, py) {
                for seg in syl.onset {
                    if !out
                        .iter()
                        .any(|t: &Segment| t.ipa == seg.ipa && t.aspirated == seg.aspirated)
                    {
                        out.push(seg);
                    }
                }
            }
        }
        out
    })
}

fn segment_from_code(code: &str) -> Option<(Segment, bool)> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (base, aspirated) = match trimmed.strip_suffix('ʰ') {
        Some(b) if !b.is_empty() => (b, Some(true)),
        _ => (trimmed, None),
    };

    let is_consonant = consonant_symbols().contains(&base)
        || matches!(
            base,
            "j" | "w" | "ɥ" | "ʔ" | "ɻ" | "tɕ" | "tʂ" | "ts" | "ʂ" | "ɕ"
        );
    if is_consonant {
        let preferred = aspirated.or(Some(false));
        if let Some(tmpl) = templates()
            .iter()
            .find(|t| t.ipa == base && t.aspirated == preferred)
            .or_else(|| templates().iter().find(|t| t.ipa == base))
        {
            return Some((tmpl.clone(), false));
        }
        let mut seg = Segment::new(base);
        if aspirated == Some(true) {
            seg.aspirated = Some(true);
            seg.vot = Some(0.09);
        }
        return Some((seg, false));
    }

    let looks_vowel = trimmed.chars().any(|c| {
        matches!(
            c,
            'a' | 'e'
                | 'i'
                | 'o'
                | 'u'
                | 'y'
                | 'ə'
                | 'ɤ'
                | 'ɔ'
                | 'ɛ'
                | 'ɑ'
                | 'ʊ'
                | 'ɪ'
                | 'ɝ'
                | 'ɿ'
                | 'ʅ'
        )
    });
    if looks_vowel {
        Some((Segment::new(trimmed), true))
    } else {
        None
    }
}

fn pinyin_initial_label(ipa: &str, aspirated: Option<bool>) -> Option<&'static str> {
    match (ipa, aspirated) {
        ("p", Some(false)) => Some("b"),
        ("p", _) => Some("p"),
        ("t", Some(false)) => Some("d"),
        ("t", _) => Some("t"),
        ("k", Some(false)) => Some("g"),
        ("k", _) => Some("k"),
        ("tɕ", Some(false)) => Some("j"),
        ("tɕ", _) => Some("q"),
        ("tʂ", Some(false)) => Some("zh"),
        ("tʂ", _) => Some("ch"),
        ("ts", Some(false)) => Some("z"),
        ("ts", _) => Some("c"),
        ("x", None) => Some("h"),
        ("ɕ", None) => Some("x"),
        ("ʂ", None) => Some("sh"),
        ("ɻ", _) => Some("r"),
        _ => None,
    }
}

fn clean_vowel_label(ipa: &str) -> String {
    // 显示层去掉非音素性的 U+0320 下加竖线标记，内核 code 仍保留原精确 IPA 字符串。
    ipa.replace('\u{320}', "")
}

fn token_for(seg: &Segment, role: SegmentRole) -> PhonemeToken {
    let display = match role {
        SegmentRole::Onset => pinyin_initial_label(&seg.ipa, seg.aspirated)
            .map(str::to_owned)
            .unwrap_or_else(|| segment_code(seg)),
        SegmentRole::Nucleus | SegmentRole::Coda => clean_vowel_label(&seg.ipa),
    };
    PhonemeToken {
        code: segment_code(seg),
        display,
        role,
        dur_sec: seg.dur,
    }
}

fn default_syllable(lyric: Option<&str>) -> Syllable {
    let raw = lyric
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("a");
    let g2p = EnglishG2P::new();
    let zh = load_mandarin_lexicon();
    let syllables = lyrics_in(raw, &g2p, zh, Lang::En);
    if let Some(first) = syllables.into_iter().next() {
        return first;
    }
    lyrics_in("a", &g2p, zh, Lang::En)
        .into_iter()
        .next()
        .expect("built-in vowel syllable")
}

/// 由音符声明内容构造 Chimera 音节（单音符无上下文版本，供草稿预览与显式覆盖回退使用）。
pub fn syllable_for_note(content: &NoteContent) -> Syllable {
    finish_syllable(default_syllable(content.lyric.as_deref()), content)
}

fn finish_syllable(mut syl: Syllable, content: &NoteContent) -> Syllable {
    if let Some(explicit) = content.explicit_phonemes.as_ref().filter(|v| !v.is_empty()) {
        let mapped = explicit
            .iter()
            .map(|(_, code)| segment_from_code(code))
            .collect::<Option<Vec<_>>>();
        if let Some(mapped) = mapped
            && let Some((vowel_idx, _)) = mapped
                .iter()
                .enumerate()
                .find(|(_, (_, is_vowel))| *is_vowel)
        {
            let onset: Vec<Segment> = mapped[..vowel_idx]
                .iter()
                .map(|(seg, _)| seg.clone())
                .collect();
            let nucleus = mapped[vowel_idx].0.clone();
            let coda: Vec<Segment> = mapped[vowel_idx + 1..]
                .iter()
                .map(|(seg, _)| seg.clone())
                .collect();
            syl.voice_lag = onset
                .first()
                .and_then(|first| {
                    templates()
                        .iter()
                        .find(|t| t.ipa == first.ipa && t.aspirated == first.aspirated)
                })
                .and_then(|_| base_voice_lag_for(&syl, &onset[0]));
            syl.nasal_lead = if coda.is_empty() {
                None
            } else {
                syl.nasal_lead.or(Some(0.12))
            };
            syl.onset = onset;
            syl.nucleus = nucleus;
            syl.coda = coda;
        }
    }

    syl.melisma = if content.melisma_flag {
        Some(true)
    } else {
        None
    };
    if let Some(text) = &content.lyric {
        syl.text = text.clone();
    }
    syl
}

fn base_voice_lag_for(base: &Syllable, first: &Segment) -> Option<f64> {
    // 保持参考音节的辅音提前量语义；仅当声母送气属性改变时换用相近模板值。
    let base_first = base.onset.first();
    if base_first.map(|s| s.aspirated) == Some(first.aspirated) {
        base.voice_lag
    } else {
        match first.aspirated {
            Some(true) => Some(0.09),
            Some(false) => Some(0.017),
            None => Some(0.025),
        }
    }
}

impl PhonemeToken {
    /// IPA 模式标签：去掉非音素性的 U+0320 标记，保留精确 IPA（含送气 ʰ）。
    pub fn label(&self, ipa_mode: bool) -> String {
        if ipa_mode {
            self.ipa_label()
        } else {
            self.pinyin_label()
        }
    }

    pub fn ipa_label(&self) -> String {
        self.code.replace('\u{320}', "")
    }

    /// 拼音模式标签：声母用拼音声母，韵母/韵尾映射为对应拼音拼写成分（不混用 IPA 与拼音）。
    pub fn pinyin_label(&self) -> String {
        let code = self.code.replace('\u{320}', "");
        match self.role {
            SegmentRole::Onset => {
                if code == "ʔ" {
                    return "∅".to_owned();
                }
                self.display.clone()
            }
            SegmentRole::Nucleus => match code.as_str() {
                "ɤ" | "ə" => "e".to_owned(),
                "a" | "ɑ" => "a".to_owned(),
                "i" => "i".to_owned(),
                "u" | "ʊ" => "u".to_owned(),
                "y" => "ü".to_owned(),
                "o" | "ɔ" => "o".to_owned(),
                "uɔ" => "uo".to_owned(),
                "uɑ" => "ua".to_owned(),
                "ueɪ" | "uei" => "ui".to_owned(),
                "iɛ" => "ie".to_owned(),
                "ɿ" | "ʅ" => "i".to_owned(),
                "aɪ" => "ai".to_owned(),
                "aʊ" => "ao".to_owned(),
                "eɪ" => "ei".to_owned(),
                "iaʊ" => "iao".to_owned(),
                "iɑ" => "ia".to_owned(),
                "iəʊ" => "iou".to_owned(),
                "iʊ" => "iu".to_owned(),
                "uaɪ" => "uai".to_owned(),
                "uə" => "ue".to_owned(),
                "yɛ" => "üe".to_owned(),
                "əɝ" | "ɻ" => "er".to_owned(),
                "əʊ" => "ou".to_owned(),
                other => other.to_owned(),
            },
            SegmentRole::Coda => match code.as_str() {
                "ŋ" => "ng".to_owned(),
                "n" => "n".to_owned(),
                "m" => "m".to_owned(),
                "ɻ" => "r".to_owned(),
                other => other.to_owned(),
            },
        }
    }
}

/// 整轨上下文 G2P 结果：`syllables` 与输入 `notes` 等长同序；失败的音符为 `None` 并记录原因。
pub struct TrackG2p {
    pub syllables: Vec<Option<Syllable>>,
    pub model_errors: Vec<String>,
    pub failed_notes: std::collections::BTreeMap<String, String>,
}

fn is_pure_han_lyric(lyric: &str) -> bool {
    !lyric.is_empty() && lyric.chars().all(is_han)
}

/// 带跨字词组上下文的歌词 → 音节解析：连续汉字 run 走 `MandarinLexicon::read` 最长词组匹配，
/// 逐字 `pinyin_syllable` 保证 1 音符 1 音节（不做儿化合并），显式音素最后覆盖。
/// 词典未收录的汉字显式记入错误，绝不静默回退唱 `"a"`。
pub fn g2p_track(notes: &[NoteView]) -> TrackG2p {
    g2p_track_with_lexicon(notes, load_mandarin_lexicon())
}

/// 指定普通话词表的整轨上下文 G2P：节点级词表（含 `mandarin_overlay`）与来源 probe 共用同一实现。
pub fn g2p_track_with_lexicon(notes: &[NoteView], zh: &MandarinLexicon) -> TrackG2p {
    let mut out = TrackG2p {
        syllables: vec![None; notes.len()],
        model_errors: Vec::new(),
        failed_notes: std::collections::BTreeMap::new(),
    };
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|&i| (notes[i].start_tick, notes[i].id.clone()));

    let mut pos = 0;
    while pos < order.len() {
        let first = order[pos];
        let first_lyric = notes[first].content.lyric.as_deref().unwrap_or("").trim();
        if !is_pure_han_lyric(first_lyric) {
            out.syllables[first] = Some(syllable_for_note(&notes[first].content));
            pos += 1;
            continue;
        }
        let run_start = pos;
        let mut run_text = String::new();
        let mut offsets = Vec::new();
        let mut first_chars = Vec::new();
        let mut total_chars = 0usize;
        while pos < order.len() {
            let idx = order[pos];
            let lyric = notes[idx].content.lyric.as_deref().unwrap_or("").trim();
            if !is_pure_han_lyric(lyric) {
                break;
            }
            offsets.push(total_chars);
            first_chars.push(lyric.chars().next().unwrap_or('中'));
            total_chars += lyric.chars().count();
            run_text.push_str(lyric);
            pos += 1;
        }
        let readings = zh.read(&run_text);
        for (k, &idx) in order[run_start..pos].iter().enumerate() {
            let note = &notes[idx];
            let py = readings.get(offsets[k]).map(String::as_str).unwrap_or("");
            if py.is_empty() {
                if note
                    .content
                    .explicit_phonemes
                    .as_ref()
                    .is_some_and(|v| !v.is_empty())
                {
                    out.syllables[idx] = Some(syllable_for_note(&note.content));
                    continue;
                }
                let reason = format!(
                    "G2P 词典未收录汉字「{}」（音符 {}）",
                    first_chars[k], note.id
                );
                out.model_errors.push(reason.clone());
                out.failed_notes.insert(note.id.clone(), reason);
                continue;
            }
            match pinyin_syllable(py, &first_chars[k].to_string()) {
                Some(base) => out.syllables[idx] = Some(finish_syllable(base, &note.content)),
                None => {
                    let reason = format!(
                        "G2P 无法解析音节 {py}（汉字「{}」，音符 {}）",
                        first_chars[k], note.id
                    );
                    out.model_errors.push(reason.clone());
                    out.failed_notes.insert(note.id.clone(), reason);
                }
            }
        }
    }
    out
}

pub fn tokens_for_syllable(syl: &Syllable, melisma: bool) -> Vec<PhonemeToken> {
    if melisma {
        return vec![token_for(&syl.nucleus, SegmentRole::Nucleus)];
    }
    let mut tokens = Vec::new();
    for seg in &syl.onset {
        tokens.push(token_for(seg, SegmentRole::Onset));
    }
    tokens.push(token_for(&syl.nucleus, SegmentRole::Nucleus));
    for seg in &syl.coda {
        tokens.push(token_for(seg, SegmentRole::Coda));
    }
    tokens
}

pub fn note_tokens(note: &NoteView) -> Vec<PhonemeToken> {
    tokens_for_syllable(&syllable_for_note(&note.content), note.content.melisma_flag)
}

/// 整轨上下文音素 token 列表（供画布/时长泳道音素块与发声共享同一上下文读音）。
pub fn note_tokens_by_id(
    notes: &[NoteView],
) -> std::collections::HashMap<String, Vec<PhonemeToken>> {
    let g2p = g2p_track(notes);
    notes
        .iter()
        .zip(g2p.syllables.iter())
        .map(|(note, syl)| {
            let tokens = match syl {
                Some(syl) => tokens_for_syllable(syl, note.content.melisma_flag),
                None => note_tokens(note),
            };
            (note.id.clone(), tokens)
        })
        .collect()
}

pub fn kernel_phonemes(content: &NoteContent) -> Option<Vec<String>> {
    let syl = syllable_for_note(content);
    let tokens = tokens_for_syllable(&syl, content.melisma_flag);
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.into_iter().map(|t| t.code).collect())
    }
}

/// 测试用：把旧的逐音符音素闭包包装成 `PinHost.phonemes` 轨道级 probe 闭包。
pub fn probe_from_per_note<'a>(
    f: &'a (dyn Fn(&NoteContent) -> Option<Vec<String>> + Send + Sync),
) -> parhelion_app::TrackPhonemeProbeFn<'a> {
    std::sync::Arc::new(move |_, notes| {
        let mut out = parhelion_app::TrackPhonemeProbe::default();
        for note in notes {
            if let Some(seq) = f(&note.content) {
                out.by_note.insert(note.id.clone(), seq);
            }
        }
        out
    })
}

/// 从词表收集某汉字的候选带调拼音：默认音排第一，其余来自词组表里该字出现过的不同读音。
pub fn polyphone_candidates(ch: char) -> Vec<String> {
    static CANDS: std::sync::OnceLock<std::collections::BTreeMap<char, Vec<String>>> =
        std::sync::OnceLock::new();
    let map = CANDS.get_or_init(|| {
        let mut sets: std::collections::BTreeMap<char, std::collections::BTreeSet<String>> =
            std::collections::BTreeMap::new();
        for text in [
            include_str!("mandarin_full.tsv"),
            include_str!("mandarin_builtin.tsv"),
        ] {
            for line in text.lines() {
                let Some((word, py)) = line.split_once('\t') else {
                    continue;
                };
                let chars: Vec<char> = word.chars().collect();
                let syls: Vec<&str> = py.split(' ').filter(|s| !s.is_empty()).collect();
                if chars.len() < 2 || chars.len() != syls.len() {
                    continue;
                }
                for (c, s) in chars.into_iter().zip(syls) {
                    sets.entry(c).or_default().insert(s.to_owned());
                }
            }
        }
        let zh = load_mandarin_lexicon();
        let mut out = std::collections::BTreeMap::new();
        for (ch, set) in sets {
            let default = zh
                .read(&ch.to_string())
                .into_iter()
                .next()
                .unwrap_or_default();
            let mut list: Vec<String> = Vec::new();
            if !default.is_empty() {
                list.push(default.clone());
            }
            for py in set {
                if !list.contains(&py) {
                    list.push(py);
                }
            }
            if list.len() > 1 {
                out.insert(ch, list);
            }
        }
        out
    });
    map.get(&ch).cloned().unwrap_or_default()
}

/// 解析显式音素输入框内容：单个带数字调号或声调符号的拼音音节经 `pinyin_syllable` 转码；
/// 否则按空格分隔的 IPA 码原样保留（保持既有输入契约）。
pub fn explicit_phonemes_from_input(text: &str) -> Vec<(String, String)> {
    let trimmed = text.trim();
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() == 1 {
        let tok = tokens[0];
        let has_tone_digit = tok.chars().last().is_some_and(|c| ('1'..='5').contains(&c));
        let has_tone_mark = tok.chars().any(|c| {
            matches!(
                c,
                'ā' | 'á'
                    | 'ǎ'
                    | 'à'
                    | 'ē'
                    | 'é'
                    | 'ě'
                    | 'è'
                    | 'ī'
                    | 'í'
                    | 'ǐ'
                    | 'ì'
                    | 'ō'
                    | 'ó'
                    | 'ǒ'
                    | 'ò'
                    | 'ū'
                    | 'ú'
                    | 'ǔ'
                    | 'ù'
                    | 'ǖ'
                    | 'ǘ'
                    | 'ǚ'
                    | 'ǜ'
            )
        });
        if has_tone_digit && let Some(codes) = explicit_codes_for_pinyin(tok) {
            return codes;
        }
        if has_tone_mark {
            let zh = load_mandarin_lexicon();
            let syls = lyrics_in(tok, &EnglishG2P::new(), zh, Lang::En);
            if syls.len() == 1 {
                let s = &syls[0];
                return s
                    .onset
                    .iter()
                    .chain(std::iter::once(&s.nucleus))
                    .chain(s.coda.iter())
                    .map(|seg| ("zh".to_owned(), segment_code(seg)))
                    .collect();
            }
        }
    }
    tokens
        .iter()
        .map(|code| ("zh".to_owned(), (*code).to_owned()))
        .collect()
}

/// 用合法拼音音节生成显式音素覆盖（例如多音字 `chang2` 与 `zhang3`），可直接写入 `NoteContent.explicit_phonemes`。
pub fn explicit_codes_for_pinyin(py: &str) -> Option<Vec<(String, String)>> {
    let syl = pinyin_syllable(py, py)?;
    let mut segs = Vec::new();
    segs.extend(syl.onset.iter());
    segs.push(&syl.nucleus);
    segs.extend(syl.coda.iter());
    Some(
        segs.into_iter()
            .map(|seg| ("zh".to_owned(), segment_code(seg)))
            .collect(),
    )
}

/// 计算音素块在乐谱 tick 上的区间：时长 pin 指定的段保持精确 `duration_tick`，
/// 其余段优先按 `weights_sec`（Chimera `plan_song` 实测规划秒数）比例分配剩余跨度；
/// 未提供 `weights_sec` 时退回音素默认权重。
pub fn segment_tick_ranges_with_weights(
    start_tick: u64,
    end_tick: u64,
    tokens: &[PhonemeToken],
    duration_pin: Option<&[(u64, i64)]>,
    weights_sec: Option<&[f64]>,
) -> Vec<(u64, u64)> {
    let span = end_tick.saturating_sub(start_tick);
    if tokens.is_empty() || span == 0 {
        return Vec::new();
    }
    let mut raw = vec![0.0f64; tokens.len()];
    for (i, token) in tokens.iter().enumerate() {
        let from_plan = weights_sec
            .and_then(|w| w.get(i))
            .copied()
            .filter(|d| d.is_finite() && *d > 0.001);
        raw[i] = from_plan
            .or(token.dur_sec)
            .unwrap_or(if token.role == SegmentRole::Nucleus {
                0.28
            } else {
                0.07
            })
            .max(0.01);
    }
    let mut fixed = vec![None; tokens.len()];
    if let Some(pin) = duration_pin {
        for (index, duration_tick) in pin {
            let idx = *index as usize;
            if idx < fixed.len() && *duration_tick > 0 && (*duration_tick as u64) < span {
                fixed[idx] = Some(*duration_tick as u64);
            }
        }
    }
    let fixed_sum: u64 = fixed.iter().flatten().sum();
    let free_span = span.saturating_sub(fixed_sum);
    let free_weight: f64 = tokens
        .iter()
        .enumerate()
        .filter(|(i, _)| fixed[*i].is_none())
        .map(|(i, _)| raw[i])
        .sum();

    let mut out = Vec::with_capacity(tokens.len());
    let mut cursor = start_tick;
    let mut assigned_free: u64 = 0;
    for i in 0..tokens.len() {
        let width = if let Some(exact) = fixed[i] {
            exact
        } else {
            let frac = if free_weight > 0.0 {
                raw[i] / free_weight
            } else {
                1.0 / tokens.len() as f64
            };
            let w = ((frac * free_span as f64).round() as u64)
                .min(free_span.saturating_sub(assigned_free));
            assigned_free += w;
            w
        };
        let end = (cursor + width).min(end_tick);
        out.push((cursor, end));
        cursor = end;
    }
    out
}

#[cfg(test)]
pub fn segment_tick_ranges(
    start_tick: u64,
    end_tick: u64,
    tokens: &[PhonemeToken],
    duration_pin: Option<&[(u64, i64)]>,
) -> Vec<(u64, u64)> {
    segment_tick_ranges_with_weights(start_tick, end_tick, tokens, duration_pin, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_note_codes(content: &NoteContent) -> Vec<String> {
        tokens_for_syllable(&syllable_for_note(content), content.melisma_flag)
            .into_iter()
            .map(|t| t.code)
            .collect()
    }

    fn test_notes(lyrics: &[char]) -> Vec<NoteView> {
        lyrics
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                let mut content = NoteContent::new(60);
                content.lyric = Some(ch.to_string());
                NoteView {
                    id: format!("n_{i}"),
                    start_tick: i as u64 * 480,
                    end_tick: (i as u64 + 1) * 480,
                    content,
                }
            })
            .collect()
    }

    #[test]
    fn full_lexicon_covers_all_thirteen_test_lyric_chars_without_a_fallback() {
        let chars = [
            '坚', '强', '兼', '蒋', '介', '石', '汪', '精', '卫', '全', '面', '战', '争',
        ];
        let notes = test_notes(&chars);
        let g2p = g2p_track(&notes);
        assert!(
            g2p.model_errors.is_empty(),
            "errors: {:?}",
            g2p.model_errors
        );
        assert_eq!(g2p.syllables.len(), chars.len());
        for (i, syl) in g2p.syllables.iter().enumerate() {
            let syl = syl
                .as_ref()
                .unwrap_or_else(|| panic!("missing syllable {i}"));
            let codes = tokens_for_syllable(syl, false)
                .into_iter()
                .map(|t| t.code)
                .collect::<Vec<_>>();
            assert_ne!(
                codes,
                vec!["a".to_owned()],
                "char {} fell back to a",
                chars[i]
            );
        }
    }

    #[test]
    fn cross_note_phrase_disambiguation_and_explicit_override() {
        let notes = test_notes(&['银', '行']);
        let g2p = g2p_track(&notes);
        assert!(g2p.model_errors.is_empty());
        let hang = pinyin_syllable("hang2", "行").unwrap();
        let expected_codes = tokens_for_syllable(&hang, false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        let actual_codes = tokens_for_syllable(g2p.syllables[1].as_ref().unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        assert_eq!(actual_codes, expected_codes);

        let solo = g2p_track(&test_notes(&['行']));
        let solo_codes = tokens_for_syllable(solo.syllables[0].as_ref().unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        assert_ne!(solo_codes, actual_codes, "词组内外的行应读不同音");

        let yin_yue = g2p_track(&test_notes(&['音', '乐']));
        let le4_codes = tokens_for_syllable(&pinyin_syllable("le4", "乐").unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        let yue_codes = tokens_for_syllable(yin_yue.syllables[1].as_ref().unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        assert_ne!(yue_codes, le4_codes);

        let duo_jie = g2p_track(&test_notes(&['调', '节']));
        let tiao_codes = tokens_for_syllable(&pinyin_syllable("tiao2", "调").unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        let diao_codes = tokens_for_syllable(duo_jie.syllables[0].as_ref().unwrap(), false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        assert_eq!(tiao_codes, diao_codes);

        let mut explicit_notes = test_notes(&['银', '行']);
        explicit_notes[1].content.explicit_phonemes = explicit_codes_for_pinyin("xing2");
        let overridden = g2p_track(&explicit_notes);
        let overridden_syl = overridden.syllables[1].as_ref().unwrap();
        let overridden_codes = tokens_for_syllable(overridden_syl, false)
            .into_iter()
            .map(|t| t.code)
            .collect::<Vec<_>>();
        assert_eq!(overridden_codes, solo_codes);
    }

    #[test]
    fn polyphone_candidates_and_pinyin_text_input_work() {
        let cands = polyphone_candidates('乐');
        assert!(cands.len() >= 2, "expected >=2 readings for 乐: {cands:?}");
        assert!(cands.contains(&"le4".to_owned()) && cands.contains(&"yue4".to_owned()));
        assert!(polyphone_candidates('云').len() <= 1);

        let pinyin_codes = explicit_phonemes_from_input("yue4");
        assert_eq!(pinyin_codes, explicit_codes_for_pinyin("yue4").unwrap());
        let ipa_codes = explicit_phonemes_from_input("tʂʰ uɑ ŋ");
        assert_eq!(ipa_codes.len(), 3);
        assert_eq!(ipa_codes[0].1, "tʂʰ");
        let tone_mark_codes = explicit_phonemes_from_input("yuè");
        assert_eq!(tone_mark_codes, explicit_codes_for_pinyin("yue4").unwrap());
    }

    #[test]
    fn explicit_polyphone_codes_roundtrip_and_change_sequence_facts() {
        let mut content = NoteContent::new(62);
        content.lyric = Some("长".to_owned());
        let chang = syllable_for_note(&content);
        assert_eq!(chang.onset[0].aspirated, Some(true));

        content.explicit_phonemes = explicit_codes_for_pinyin("zhang3");
        let zhang = syllable_for_note(&content);
        assert_eq!(zhang.onset[0].aspirated, Some(false));
        assert_eq!(phoneme_len(&zhang), 3);

        let codes_chang = explicit_codes_for_pinyin("chang2").unwrap();
        let codes_zhang = explicit_codes_for_pinyin("zhang3").unwrap();
        assert_ne!(codes_chang, codes_zhang);
    }

    #[test]
    fn melisma_sequence_keeps_only_vowel_and_indices_match_duration_override() {
        let mut content = NoteContent::new(64);
        content.lyric = Some("窗".to_owned());
        let normal_codes = single_note_codes(&content);
        assert!(normal_codes.len() >= 2);
        content.melisma_flag = true;
        let melisma_codes = single_note_codes(&content);
        assert_eq!(melisma_codes.len(), 1);

        let tokens = note_tokens(&NoteView {
            id: "a".into(),
            start_tick: 100,
            end_tick: 340,
            content: NoteContent {
                melisma_flag: false,
                ..content.clone()
            },
        });
        let ranges = segment_tick_ranges(100, 340, &tokens, Some(&[(0, 96)]));
        assert_eq!(ranges[0], (100, 196));
        assert_eq!(ranges.last().unwrap().1, 340);
    }

    fn phoneme_len(syl: &Syllable) -> usize {
        syl.onset.len() + 1 + syl.coda.len()
    }

    #[test]
    fn pinyin_labels_never_leak_ipa_symbols() {
        let syls_text = "a ai an ang ao ba bai ban bang bao bei ben beng bi bian biao bie bin bing bo bu ca cai can cang cao ce ci cong cou cu cuan cui cun cuo da dai dan dang dao de di dian diao die ding dong dou du duan dui dun duo e er fa fan fang fei fen feng fo fu ga gai gan gang gao ge gei gen geng gong gou gu gua guai guan guang gui gun guo ha hai han hang hao he hei hen heng hong hou hu hua huai huan huang hui hun huo ji jia jian jiang jiao jie jin jing jiong jiu ju juan jue jun ka kai kan kang kao ke ken keng kong kou ku kua kuai kuan kuang kui kun kuo la lai lan lang lao le lei leng li lia lian liang liao lie lin ling liu long lou lu luan lue lun luo ma mai man mang mao me mei men meng mi mian miao mie min ming miu mo mou mu na nai nan nang nao ne nei nen neng ni nian niang niao nie nin ning niu nong nou nu nuan nue nuo nv nve ou pa pai pan pang pao pei pen peng pi pian piao pie pin ping po pou pu qi qia qian qiang qiao qie qin qing qiong qiu qu quan que qun ran rang rao re ren reng ri rong rou ru ruan rui run ruo sa sai san sang sao se sen seng sha shai shan shang shao she shei shen sheng shi shou shu shua shuai shuan shuang shui shun shuo si song sou su suan sui sun suo ta tai tan tang tao te teng ti tian tiao tie ting tong tou tu tuan tui tun tuo wa wai wan wang wei wen weng wo wu xi xia xian xiang xiao xie xin xing xiong xiu xu xuan xue xun ya yan yang yao ye yi yin ying yo yong you yu yuan yue yun za zai zan zang zao ze zei zen zeng zha zhai zhan zhang zhao zhe zhei zhen zheng zhi zhong zhou zhu zhua zhuai zhuan zhuang zhui zhun zhuo zi zong zou zu zuan zui zun zuo";
        let mut bad = std::collections::BTreeSet::new();
        let mut tested = 0;
        for py in syls_text.split_whitespace() {
            let code_py = format!("{py}1");
            if let Some(syl) = pinyin_syllable(&code_py, &code_py) {
                for tok in tokens_for_syllable(&syl, false)
                    .into_iter()
                    .chain(tokens_for_syllable(&syl, true))
                {
                    tested += 1;
                    let lbl = tok.pinyin_label();
                    if !lbl
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == 'ü' || c == '∅')
                    {
                        bad.insert((tok.code.clone(), lbl));
                    }
                }
            }
        }
        assert!(
            tested > 800,
            "expected broad syllable coverage, got {tested}"
        );
        assert!(bad.is_empty(), "pinyin labels leaked IPA symbols: {bad:?}");
    }
}
