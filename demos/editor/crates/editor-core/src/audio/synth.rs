use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use chimera::anatomy::human::{BODY_CHILD, BODY_FEMALE, BODY_MALE, HumanBody};
use chimera::phonetics::mandarin::MandarinLexicon;
use rodio::{OutputStream, Sink, Source};
use serde::{Deserialize, Serialize};

use crate::audio::render_tracks_stereo;
use crate::pipeline::{PipelineCache, RenderJob};

pub const SAMPLE_RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum VoiceBody {
    Male,
    Female,
    Child,
}

impl VoiceBody {
    pub const ALL: [Self; 3] = [Self::Male, Self::Female, Self::Child];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Male => "男声",
            Self::Female => "女声",
            Self::Child => "童声",
        }
    }

    pub const fn chimera_name(self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
            Self::Child => "child",
        }
    }

    pub const fn human_body(self) -> HumanBody {
        match self {
            Self::Male => BODY_MALE,
            Self::Female => BODY_FEMALE,
            Self::Child => BODY_CHILD,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    Idle,
    Rendering,
    Playing,
}

/// UI submission context, including non-history audition controls and the viewed branch.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderContext {
    pub current: parhelion_app::SessionSnapshot,
    pub preview: Option<parhelion_app::SessionSnapshot>,
    pub graphs: Vec<(String, Result<Option<crate::adapter::DagSpec>, String>)>,
    pub body: VoiceBody,
    pub pitch: crate::pipeline::PitchEngineKind,
    pub rate_bits: u32,
}

enum AudioCmd {
    Play(Vec<f32>),
    Stop,
}

pub struct MultiRenderOut {
    pub generated: Vec<crate::project::generated::Candidate>,
    pub interleaved: Vec<f32>,
    pub peaks: Vec<f32>,
    pub duration_sec: f64,
    pub summary: String,
    pub caches: HashMap<String, PipelineCache>,
}

pub struct PendingRender {
    pub rx: Receiver<Result<MultiRenderOut, String>>,
    pub cancel: Arc<AtomicBool>,
}

/// 交错立体声 Source：`index` 按单个 sample 递增，每完成一对声道计一个 frame。
struct TrackedSamples {
    samples: Vec<f32>,
    index: usize,
    sample_rate: u32,
    played_samples: Arc<AtomicU64>,
}

impl Iterator for TrackedSamples {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = *self.samples.get(self.index)?;
        self.index += 1;
        if self.index.is_multiple_of(2) {
            self.played_samples.fetch_add(1, Ordering::Relaxed);
        }
        Some(sample)
    }
}

impl Source for TrackedSamples {
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.samples.len().saturating_sub(self.index) / 2)
    }

    fn channels(&self) -> u16 {
        2
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.samples.len() as f64 / 2.0 / self.sample_rate as f64,
        ))
    }
}

pub struct AudioPlayer {
    context: Option<RenderContext>,
    generated: Vec<crate::project::generated::Candidate>,
    audio_tx: Option<Sender<AudioCmd>>,
    audio_err_rx: Option<Receiver<String>>,
    playing: Arc<AtomicBool>,
    played_samples: Arc<AtomicU64>,
    pub last_samples: Option<Vec<f32>>,
    last_peaks: Vec<f32>,
    last_duration_sec: f64,
    last_start_tick: u64,
    archived_playback: bool,
    pub pending: Option<PendingRender>,
    caches: HashMap<String, PipelineCache>,
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioPlayer {
    /// 正常交互模式：后台音频线程持有声卡流，后台渲染线程跑 Chimera。
    pub fn new() -> Self {
        let (audio_tx, cmd_rx) = mpsc::channel::<AudioCmd>();
        let (err_tx, audio_err_rx) = mpsc::channel::<String>();
        let playing = Arc::new(AtomicBool::new(false));
        let playing_worker = Arc::clone(&playing);
        let played_samples = Arc::new(AtomicU64::new(0));
        let played_worker = Arc::clone(&played_samples);

        thread::spawn(move || {
            let mut output: Option<(OutputStream, Sink)> = OutputStream::try_default()
                .and_then(|(stream, handle)| {
                    Sink::try_new(&handle)
                        .map(|sink| (stream, sink))
                        .map_err(|_| rodio::StreamError::NoDevice)
                })
                .ok();
            loop {
                match cmd_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(AudioCmd::Play(samples)) => {
                        if output.is_none() {
                            match OutputStream::try_default().and_then(|(stream, handle)| {
                                Sink::try_new(&handle)
                                    .map(|sink| (stream, sink))
                                    .map_err(|_| rodio::StreamError::NoDevice)
                            }) {
                                Ok(pair) => output = Some(pair),
                                Err(error) => {
                                    playing_worker.store(false, Ordering::Relaxed);
                                    let _ = err_tx.send(format!(
                                        "音频设备不可用（请确认耳机/音箱已连接并设为系统默认输出后重试）：{error}"
                                    ));
                                    continue;
                                }
                            }
                        }
                        if let Some((_, sink)) = &output {
                            sink.stop();
                            played_worker.store(0, Ordering::Relaxed);
                            sink.append(TrackedSamples {
                                samples,
                                index: 0,
                                sample_rate: SAMPLE_RATE,
                                played_samples: Arc::clone(&played_worker),
                            });
                            sink.play();
                            playing_worker.store(true, Ordering::Relaxed);
                        }
                    }
                    Ok(AudioCmd::Stop) => {
                        if let Some((_, sink)) = &output {
                            sink.stop();
                        }
                        played_worker.store(0, Ordering::Relaxed);
                        playing_worker.store(false, Ordering::Relaxed);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some((_, sink)) = &output
                            && sink.empty()
                        {
                            playing_worker.store(false, Ordering::Relaxed);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        Self::with_channels(Some(audio_tx), Some(audio_err_rx), playing, played_samples)
    }

    /// 确定性录制/测试模式：只离线渲染 PCM，不打开声卡，不播放声音。
    pub fn offline_only() -> Self {
        Self::with_channels(
            None,
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU64::new(0)),
        )
    }

    fn with_channels(
        audio_tx: Option<Sender<AudioCmd>>,
        audio_err_rx: Option<Receiver<String>>,
        playing: Arc<AtomicBool>,
        played_samples: Arc<AtomicU64>,
    ) -> Self {
        Self {
            context: None,
            generated: Vec::new(),
            audio_tx,
            audio_err_rx,
            playing,
            played_samples,
            last_samples: None,
            last_peaks: Vec::new(),
            last_duration_sec: 0.0,
            last_start_tick: 0,
            archived_playback: false,
            pending: None,
            caches: HashMap::new(),
        }
    }

    pub fn state(&self) -> PlaybackState {
        if self.pending.is_some() {
            PlaybackState::Rendering
        } else if self.playing.load(Ordering::Relaxed) {
            PlaybackState::Playing
        } else {
            PlaybackState::Idle
        }
    }

    pub fn stop(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(tx) = &self.audio_tx {
            let _ = tx.send(AudioCmd::Stop);
        }
        self.playing.store(false, Ordering::Relaxed);
        self.played_samples.store(0, Ordering::Relaxed);
    }

    pub fn playback_seconds(&self) -> Option<f64> {
        if !self.playing.load(Ordering::Relaxed) {
            return None;
        }
        Some(self.played_samples.load(Ordering::Relaxed) as f64 / SAMPLE_RATE as f64)
    }

    pub fn has_rendered_audio(&self) -> bool {
        self.last_samples.is_some()
    }

    pub fn peaks(&self) -> &[f32] {
        &self.last_peaks
    }

    pub fn last_duration_sec(&self) -> f64 {
        self.last_duration_sec
    }

    pub fn last_start_tick(&self) -> u64 {
        self.last_start_tick
    }
    pub fn is_archived_playback(&self) -> bool {
        self.archived_playback
    }

    pub fn export_last_wav(&self, path: &Path) -> Result<f64, String> {
        let Some(samples) = &self.last_samples else {
            return Err("请先渲染试听，再导出 WAV".into());
        };
        write_wav_pcm16_channels(path, samples, SAMPLE_RATE, 2)?;
        Ok(samples.len() as f64 / 2.0 / SAMPLE_RATE as f64)
    }

    pub fn generated(&self) -> &[crate::project::generated::Candidate] {
        &self.generated
    }

    /// Drop the receiver as well as setting cancellation: a completed late worker cannot publish.
    pub fn synchronize(&mut self, context: RenderContext) -> bool {
        if self.context.as_ref() == Some(&context) {
            return false;
        }
        let changed = self.context.is_some();
        if changed && !self.archived_playback {
            self.clear_project();
        }
        self.context = Some(context);
        changed
    }

    /// Project boundaries discard transient results, never durable project archives.
    pub fn clear_project(&mut self) {
        self.stop();
        self.caches.clear();
        self.generated.clear();
        self.last_samples = None;
        self.last_peaks.clear();
        self.last_duration_sec = 0.0;
        self.last_start_tick = 0;
        self.archived_playback = false;
        self.context = None;
    }

    pub fn play_archived(
        &mut self,
        fact: &crate::project::generated::Fact,
        start_tick: u64,
    ) -> Result<(), String> {
        fact.validate()?;
        let samples = fact.stereo_samples().ok_or("所选归档不是音频")?;
        self.stop();
        self.generated.clear();
        self.last_duration_sec = samples.len() as f64 / 2.0 / SAMPLE_RATE as f64;
        self.last_samples = Some(samples.clone());
        self.last_start_tick = start_tick;
        self.archived_playback = true;
        self.last_peaks.clear();
        if let Some(tx) = &self.audio_tx {
            self.playing.store(true, Ordering::Relaxed);
            tx.send(AudioCmd::Play(samples))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn start_render_tracks(
        &mut self,
        jobs: Vec<(String, RenderJob)>,
        snapshot: Option<parhelion_app::SessionSnapshot>,
    ) -> Result<(), String> {
        if jobs.is_empty() || jobs.iter().all(|(_, j)| j.notes.is_empty()) {
            return Err("当前工程没有可播放的音符".into());
        }
        let sources = jobs
            .iter()
            .map(|(id, job)| {
                let mut source = crate::project::generated::Source::capture(id, job);
                if let Some(snapshot) = &snapshot {
                    let track = snapshot.track(id).ok_or("渲染来源轨道不存在")?;
                    if track.notes != job.notes {
                        return Err("渲染输入与历史来源不一致".to_owned());
                    }
                    source.history_pin = Some(snapshot.history_pin.value());
                    source.graph_ref = track.generation_graph.map(|r| (r.graph_id, r.revision));
                }
                Ok(source)
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.stop();
        self.archived_playback = false;
        self.generated.clear();
        self.last_samples = None;
        self.last_peaks.clear();
        self.last_duration_sec = 0.0;
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut caches = std::mem::take(&mut self.caches);
        let start_tick = jobs[0].1.start_tick;
        thread::spawn(move || {
            let result = render_tracks_stereo(&jobs, &mut caches, &cancel_worker).and_then(
                |(stereo, summary): (crate::audio::StereoPcm, String)| {
                    let generated = sources
                        .iter()
                        .map(|source| {
                            caches
                                .get(&source.track_id)
                                .ok_or("缺少成功渲染的轨道结果")?
                                .generated(source)
                        })
                        .collect::<Result<Vec<_>, String>>()?
                        .into_iter()
                        .flatten()
                        .collect();
                    let interleaved = stereo.to_interleaved();
                    let mut peaks = vec![0.0f32; 200];
                    let len = stereo.len().max(1);
                    let bucket_len = (len / 200).max(1);
                    for (b, start) in (0..len).step_by(bucket_len).enumerate().take(200) {
                        let end = (start + bucket_len).min(len);
                        peaks[b] = (start..end)
                            .map(|i| stereo.left[i].abs().max(stereo.right[i].abs()))
                            .fold(0.0f32, f32::max);
                    }
                    let max_peak = peaks.iter().fold(0.0f32, |a, b| a.max(*b)).max(1e-6);
                    for p in &mut peaks {
                        *p = (*p / max_peak).clamp(0.0, 1.0);
                    }
                    Ok(MultiRenderOut {
                        generated,
                        duration_sec: stereo.duration_sec(),
                        interleaved,
                        peaks,
                        summary,
                        caches,
                    })
                },
            );
            let _ = tx.send(result);
        });
        self.pending = Some(PendingRender { rx, cancel });
        self.last_start_tick = start_tick;
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        if let Some(rx) = &self.audio_err_rx
            && let Ok(error) = rx.try_recv()
        {
            return Some(Err(error));
        }
        let pending = self.pending.as_ref()?;
        match pending.rx.try_recv() {
            Ok(Ok(output)) => {
                self.generated = output.generated;
                self.pending = None;
                self.caches = output.caches;
                self.last_duration_sec = output.duration_sec;
                self.last_peaks = output.peaks;
                self.last_samples = Some(output.interleaved.clone());
                let should_play = self.audio_tx.is_some();
                if let Some(tx) = &self.audio_tx {
                    self.played_samples.store(0, Ordering::Relaxed);
                    self.playing.store(true, Ordering::Relaxed);
                    let _ = tx.send(AudioCmd::Play(output.interleaved));
                }
                let prefix = if should_play {
                    output.summary
                } else {
                    format!("离线渲染完成 · {}", output.summary)
                };
                Some(Ok(prefix))
            }
            Ok(Err(error)) => {
                self.pending = None;
                Some(Err(format!("管线渲染失败：{error}")))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                Some(Err("管线渲染线程异常退出".into()))
            }
        }
    }
}

fn default_lexicon_holder() -> &'static Arc<MandarinLexicon> {
    static LEXICON: std::sync::OnceLock<Arc<MandarinLexicon>> = std::sync::OnceLock::new();
    LEXICON.get_or_init(|| {
        let mut lex = MandarinLexicon::new();
        lex.load(include_str!("mandarin_full.tsv"));
        lex.load(include_str!("mandarin_builtin.tsv"));
        if let Ok(text) = crate::adapter::dependencies::dictionary() {
            lex.load(text);
        }
        Arc::new(lex)
    })
}

/// 进程级缓存的普通话词典：全量字表与词组（mozillazg MIT 数据）打底，内置歌词默认音叠加，
/// 再叠加 `CHIMERA_MANDARIN_DICT` 外部词典。返回只读引用，不在每个音符重建 HashMap。
pub fn load_mandarin_lexicon() -> &'static MandarinLexicon {
    default_lexicon_holder().as_ref()
}

/// 节点有效 overlay 文本：显式 `mandarin_overlay` 参数完全自包含（不叠环境词典）；
/// 无参数时回退进程默认 `CHIMERA_MANDARIN_DICT` 文本。
pub fn mandarin_overlay_for_node(node: &crate::adapter::StageNodeSpec) -> Result<String, String> {
    use crate::adapter::ExtraValue;
    match node.params.get("mandarin_overlay") {
        Some(ExtraValue::Text(text)) => Ok(text.clone()),
        None => crate::adapter::dependencies::dictionary().map(str::to_owned),
        Some(_) => Err(format!(
            "节点 {} 的 mandarin_overlay 必须是 ExtraValue::Text",
            node.id
        )),
    }
}

/// 按 overlay 内容哈希缓存的普通话词表（full + builtin + overlay_text），容量上限 32 项。
pub fn mandarin_lexicon_for_overlay(overlay_text: &str) -> Arc<MandarinLexicon> {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<BTreeMap<String, Arc<MandarinLexicon>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key =
        parhelion_host::tagged_sha256("parhelion.mandarin-overlay.v1", overlay_text.as_bytes());
    if let Some(lex) = cache.lock().ok().and_then(|guard| guard.get(&key).cloned()) {
        return lex;
    }

    let mut lex = MandarinLexicon::new();
    lex.load(include_str!("mandarin_full.tsv"));
    lex.load(include_str!("mandarin_builtin.tsv"));
    lex.load(overlay_text);
    let built = Arc::new(lex);
    if let Ok(mut guard) = cache.lock() {
        if let Some(existing) = guard.get(&key) {
            return existing.clone();
        }
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(key, built.clone());
    }
    built
}

/// 节点 G2P 词表：无 `mandarin_overlay` 参数直接复用进程默认静态词表（零重建开销）；
/// 有参数时用参数自带 TSV 构建/复用内容哈希缓存词表。
pub fn mandarin_lexicon_for_node(
    node: &crate::adapter::StageNodeSpec,
) -> Result<Arc<MandarinLexicon>, String> {
    use crate::adapter::ExtraValue;
    match node.params.get("mandarin_overlay") {
        None => Ok(Arc::clone(default_lexicon_holder())),
        Some(ExtraValue::Text(text)) => Ok(mandarin_lexicon_for_overlay(text)),
        Some(_) => Err(format!(
            "节点 {} 的 mandarin_overlay 必须是 ExtraValue::Text",
            node.id
        )),
    }
}

pub fn write_wav_pcm16_channels(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
) -> Result<(), String> {
    let ch = channels.max(1);
    let data_bytes = (samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&ch.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * u32::from(ch) * 2).to_le_bytes());
    buf.extend_from_slice(&(ch * 2).to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * i16::MAX as f32).round() as i16;
        buf.extend_from_slice(&pcm.to_le_bytes());
    }
    std::fs::write(path, buf).map_err(|error| format!("写入 WAV 失败：{error}"))
}

#[cfg(test)]
mod generated_tests;
