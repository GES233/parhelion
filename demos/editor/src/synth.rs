use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use chimera::anatomy::human::{BODY_CHILD, BODY_FEMALE, BODY_MALE, HumanBody};
use chimera::phonetics::mandarin::MandarinLexicon;
use parhelion_app::NoteView;
use rodio::{OutputStream, Sink, Source};
use serde::{Deserialize, Serialize};

use crate::pipeline::{PipelineCache, PipelineOutput, PitchStage, run_pipeline};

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

pub enum PlaybackState {
    Idle,
    Rendering,
    Playing,
}

enum AudioCmd {
    Play(Vec<f32>),
    Stop,
}

struct PendingRender {
    rx: Receiver<Result<PipelineOutput, String>>,
    cancel: Arc<AtomicBool>,
}

/// 带采样计数器的单声道音频源：每真正向声卡输出一个采样就累加 `played_samples`。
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
        self.played_samples.fetch_add(1, Ordering::Relaxed);
        Some(sample)
    }
}

impl Source for TrackedSamples {
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.samples.len().saturating_sub(self.index))
    }

    fn channels(&self) -> u16 {
        1
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.samples.len() as f64 / self.sample_rate as f64,
        ))
    }
}

pub struct AudioPlayer {
    audio_tx: Sender<AudioCmd>,
    audio_err_rx: Receiver<String>,
    playing: Arc<AtomicBool>,
    played_samples: Arc<AtomicU64>,
    last_samples: Option<Vec<f32>>,
    pending: Option<PendingRender>,
    cache: PipelineCache,
}

impl AudioPlayer {
    /// 将 `rodio::OutputStream` 放到独立音频线程，避免与 Windows 上 winit/eframe 主线程的 STA COM 冲突。
    pub fn new() -> Self {
        let (audio_tx, cmd_rx) = mpsc::channel::<AudioCmd>();
        let (err_tx, audio_err_rx) = mpsc::channel::<String>();
        let playing = Arc::new(AtomicBool::new(false));
        let playing_worker = Arc::clone(&playing);
        let played_samples = Arc::new(AtomicU64::new(0));
        let played_worker = Arc::clone(&played_samples);

        thread::spawn(move || {
            // 启动时预热音频输出流，消除首次试听的设备冷启动延迟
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

        Self {
            audio_tx,
            audio_err_rx,
            playing,
            played_samples,
            last_samples: None,
            pending: None,
            cache: PipelineCache::default(),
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
        let _ = self.audio_tx.send(AudioCmd::Stop);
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

    pub fn export_last_wav(&self, path: &Path) -> Result<f64, String> {
        let Some(samples) = &self.last_samples else {
            return Err("请先点击“试听”渲染音频后再导出 WAV".into());
        };
        write_wav_pcm16(path, samples, SAMPLE_RATE)?;
        Ok(samples.len() as f64 / SAMPLE_RATE as f64)
    }

    pub fn start_render(
        &mut self,
        notes: Vec<NoteView>,
        tpqn: u64,
        bpm: f64,
        body: VoiceBody,
        pitch_stage: Arc<dyn PitchStage>,
    ) -> Result<(), String> {
        if notes.is_empty() {
            return Err("当前轨道没有可播放的音符".into());
        }
        self.stop();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let cache = std::mem::take(&mut self.cache);
        thread::spawn(move || {
            let result = run_pipeline(
                &notes,
                tpqn,
                bpm,
                body,
                pitch_stage.as_ref(),
                cache,
                &cancel_worker,
            );
            let _ = tx.send(result);
        });
        self.pending = Some(PendingRender { rx, cancel });
        Ok(())
    }

    /// 轮询后台渲染线程与音频线程错误；渲染完成时自动回填缓存并开始播放。
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        if let Ok(error) = self.audio_err_rx.try_recv() {
            return Some(Err(error));
        }
        let pending = self.pending.as_ref()?;
        match pending.rx.try_recv() {
            Ok(Ok(output)) => {
                self.pending = None;
                self.cache = output.cache;
                self.last_samples = Some(output.samples.clone());
                self.played_samples.store(0, Ordering::Relaxed);
                self.playing.store(true, Ordering::Relaxed);
                let _ = self.audio_tx.send(AudioCmd::Play(output.samples));
                Some(Ok(output.summary))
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

/// 内置轻量普通话词典（含默认示例乐句及常用字），并支持通过 `CHIMERA_MANDARIN_DICT` 加载完整词典。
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
啊\ta1
啦\tla1
喔\to1
哦\to2
";
    lex.load(BUILTIN_MANDARIN);
    if let Ok(path) = std::env::var("CHIMERA_MANDARIN_DICT")
        && let Ok(text) = std::fs::read_to_string(path)
    {
        lex.load(&text);
    }
    lex
}

/// 将单声道 f32 采样写入标准 16-bit PCM WAV 文件。
pub fn write_wav_pcm16(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * i16::MAX as f32).round() as i16;
        buf.extend_from_slice(&pcm.to_le_bytes());
    }
    std::fs::write(path, buf).map_err(|error| format!("写入 WAV 失败：{error}"))
}
