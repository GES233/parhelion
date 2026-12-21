use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use chimera::anatomy::human::{BODY_CHILD, BODY_FEMALE, BODY_MALE, HumanBody};
use chimera::phonetics::mandarin::MandarinLexicon;
use parhelion_app::NoteView;
use rodio::{OutputStream, Sink, buffer::SamplesBuffer};

use crate::pipeline::{PipelineCache, PipelineOutput, PitchStage, run_pipeline};

pub const SAMPLE_RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

pub struct AudioPlayer {
    audio_tx: Sender<AudioCmd>,
    audio_err_rx: Receiver<String>,
    playing: Arc<AtomicBool>,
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

        thread::spawn(move || {
            let mut output: Option<(OutputStream, Sink)> = None;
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
                            sink.append(SamplesBuffer::new(1, SAMPLE_RATE, samples));
                            sink.play();
                            playing_worker.store(true, Ordering::Relaxed);
                        }
                    }
                    Ok(AudioCmd::Stop) => {
                        if let Some((_, sink)) = &output {
                            sink.stop();
                        }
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
