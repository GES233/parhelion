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

struct MultiRenderOut {
    generated: Vec<crate::project::generated::Candidate>,
    interleaved: Vec<f32>,
    peaks: Vec<f32>,
    duration_sec: f64,
    summary: String,
    caches: HashMap<String, PipelineCache>,
}

struct PendingRender {
    rx: Receiver<Result<MultiRenderOut, String>>,
    cancel: Arc<AtomicBool>,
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
    last_samples: Option<Vec<f32>>,
    last_peaks: Vec<f32>,
    last_duration_sec: f64,
    last_start_tick: u64,
    archived_playback: bool,
    pending: Option<PendingRender>,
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
                                    let _ = err_tx.send(format!("音频设备不可用：{error}"));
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

/// 内置轻量普通话词典（含常用歌词用字、多音字词组），并支持 `CHIMERA_MANDARIN_DICT` 外部词典叠加。
pub fn load_mandarin_lexicon() -> MandarinLexicon {
    let mut lex = MandarinLexicon::new();
    const BUILTIN_MANDARIN: &str = "\
风\tfeng1
吹\tchui1
过\tguo4
窗\tchuang1
边\tbian1
的\tde5
云\tyun2
长\tchang2
亭\tting2
外\twai4
古\tgu3
道\tdao4
芳\tfang1
草\tcao3
碧\tbi4
连\tlian2
天\ttian1
晚\twan3
拂\tfu2
柳\tliu3
笛\tdi2
声\tsheng1
残\tcan2
夕\txi1
阳\tyang2
山\tshan1
我\two3
你\tni3
他\tta1
她\tta1
它\tta1
啊\ta1
啦\tla1
喔\to1
哦\to2
停\tting2
在\tzai4
里\tli3
夜\tye4
星\txing1
光\tguang1
梦\tmeng4
心\txin1
歌\tge1
雨\tyu3
雪\txue3
月\tyue4
海\thai3
河\the2
江\tjiang1
花\thua1
开\tkai1
落\tluo4
飞\tfei1
回\thui2
来\tlai2
去\tqu4
远\tyuan3
近\tjin4
明\tming2
暗\tan4
高\tgao1
低\tdi1
春\tchun1
秋\tqiu1
夏\txia4
冬\tdong1
晨\tchen2
昏\thun1
冷\tleng3
暖\tnuan3
清\tqing1
醒\txing3
睡\tshui4
眼\tyan3
泪\tlei4
笑\txiao4
等\tdeng3
候\thou4
知\tzhi1
记\tji4
忘\twang4
不\tbu4
别\tbie2
再\tzai4
见\tjian4
说\tshuo1
听\tting1
唱\tchang4
走\tzou3
路\tlu4
灯\tdeng1
街\tjie1
城\tcheng2
门\tmen2
白\tbai2
黑\thei1
蓝\tlan2
青\tqing1
金\tjin1
银\tyin2
灰\thui1
空\tkong1
灵\tling2
寂\tji4
静\tjing4
安\tan1
宁\tning2
温\twen1
柔\trou2
勇\tyong3
敢\tgan3
自\tzi4
由\tyou2
希\txi1
望\twang4
时\tshi2
间\tjian1
世\tshi4
人\tren2
尘\tchen2
故\tgu4
乡\txiang1
归\tgui1
船\tchuan2
帆\tfan1
潮\tchao2
浪\tlang4
沙\tsha1
滩\ttan1
火\thuo3
冰\tbing1
霜\tshuang1
露\tlu4
雾\twu4
虹\thong2
影\tying3
折\tzhe2
射\tshe4
幻\thuan4
日\tri4
把\tba3
让\trang4
守\tshou3
护\thu4
原\tyuan2
样\tyang4
丢\tdiu1
留\tliu2
缘\tyuan2
分\tfen1
重\tchong2
唱\tchang4
音乐\tyin1 yue4
快乐\tkuai4 le4
长大\tzhang3 da4
";
    lex.load(BUILTIN_MANDARIN);
    if let Ok(text) = crate::adapter::dependencies::dictionary() {
        lex.load(text);
    }
    lex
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
mod g5_7_tests;

#[cfg(test)]
mod generated_tests {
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
            body: VoiceBody::Female,
            pitch_engine: PitchEngineKind::Portamento,
            pitch_offsets: Vec::new(),
            score_pitches: Vec::new(),
            duration_overrides: Vec::new(),
            start_tick: 0,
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
}
