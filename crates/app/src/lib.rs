#![forbid(unsafe_code)]

//! Parhelion 的 SVS 应用层。
//!
//! 这一层把已形式化的编辑内核包装成编辑器实际使用的用例：打开一个工程级声乐会话、
//! 插入或修改音符、undo/redo，以及读取界面快照。领域对象的泛型参数、底层
//! `SvsCommand` 的构造、版本旁表和 `History` 重放入口都留在门内。
//!
//! 当前已覆盖多轨音符编辑、时值/手势（拆/合/跨轨拖动与预检）、速度事件与拍号写入及精确时间轴映射、
//! 经 [`PinHost`] 显式注入的手调（pin）检查/挂载/重适配/越界比例重排，以及
//! 历史节点投影与游标跳转。

use std::fmt;

mod archive;
mod pins;
mod score_edit;
mod timeline;
pub use archive::SessionArchive;
pub use parhelion::editing::workspace::{TimeSig, TimeSigEvent};
pub use parhelion::pin_lifecycle::GenerationGraphRef;
pub use parhelion::seam::{SeamIssue, TrackSeam};
pub use timeline::{MeterMap, MeterPosition, TempoMap, TimelineEventChange};

pub use pins::{
    CurvePoint, DurationSegmentView, LocalPoint, LoweredValuePointBuckets, PinCheckReport,
    PinDraft, PinHost, PinIssueReason, PinIssueView, PinKind, PinStatus, PinUpsert, PinView,
    RepatchAction, RepatchItemView, RepatchOutcome, RepatchPreview, SeamSchemaForFn,
    SourcePhonemeProbeFn, SourcePhonologyFn, TrackPhonemeProbe, TrackPhonemeProbeFn,
    note_member_index, resolve_seam_channel_source,
};
pub use score_edit::{
    GesturePreview, GestureRequest, HistoryNodeView, InitialTrack, NoteAddress, NoteRetime,
};

use num_bigint::BigInt;
use parhelion::{
    editing::{
        command::execute_replay_default,
        track::{Delta, SideChanges, TrackElement, TrackKind},
        workspace::{TrackBatch, WorkspaceError},
    },
    gestures::GestureError,
    history::{DEFAULT_CHECKPOINT_INTERVAL, DEFAULT_MAX_EDGES, HistoryError},
    pin::PinNote,
    pin_lifecycle::{
        CurveChannelContext, CurvePointV2, LifecycleError, PinPayload, SegmentDuration, SvsCommand,
        SvsCurveSpec, SvsExtras, SvsHistory, SvsTrack, SvsWorkspace, default_curve_channels,
        pin_channel,
    },
    pitch::Pitch,
    temporal::{coord::Coord, op::Op},
};

/// History 当前游标的稳定名称。
///
/// 应用层用它在每次写入时表达“我看到的还是这一次历史状态”。它只标识历史节点，
/// 不是干预 pin 的身份，也不包含编辑版本、时间或界面选中状态。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HistoryPin(u64);

impl HistoryPin {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for HistoryPin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// 音符的应用层内容。`pitch` 保存精确抽象音高，界面只在画布/音频边界投影。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteContent {
    pub pitch: Pitch,
    pub lyric: Option<String>,
    pub explicit_phonemes: Option<Vec<(String, String)>>,
    pub melisma_flag: bool,
}

impl NoteContent {
    pub fn new(pitch: impl Into<Pitch>) -> Self {
        Self {
            pitch: pitch.into(),
            lyric: None,
            explicit_phonemes: None,
            melisma_flag: false,
        }
    }
}

/// 插入音符所需的完整应用层输入。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewNote {
    pub id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub content: NoteContent,
    /// 指定新音符紧跟在哪个现有音符之后；`None` 沿用身份空间的规则，插入轨首。
    pub after_id: Option<String>,
}

impl NewNote {
    pub fn new(
        id: impl Into<String>,
        start_tick: u64,
        end_tick: u64,
        pitch: impl Into<Pitch>,
    ) -> Self {
        Self {
            id: id.into(),
            start_tick,
            end_tick,
            content: NoteContent::new(pitch),
            after_id: None,
        }
    }
}

/// 应用层读取的音符投影，不包含领域层的 `BigInt` 或身份空间类型。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteView {
    pub id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub content: NoteContent,
}

impl NoteView {
    pub fn content(&self) -> NoteContent {
        self.content.clone()
    }
}

/// 声乐轨投影；音符 ID 只在所属轨道内定位。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackView {
    pub generation_graph: Option<GenerationGraphRef>,
    pub seam: Option<TrackSeam>,
    pub id: String,
    pub name: Option<String>,
    pub notes: Vec<NoteView>,
}

impl TrackView {
    pub fn note(&self, note_id: &str) -> Option<&NoteView> {
        self.notes.iter().find(|note| note.id == note_id)
    }
}

/// 工程速度事件。120 BPM 表示为 120_000，不引入浮点。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TempoEvent {
    pub tick: u64,
    pub milli_bpm: u64,
}

/// 工程乐谱时间轴。音符 tick 不随速度或拍号变化而重写。
///
/// tempo_events 直接投影内核全局速度轨；空列表表示尚未设置速度，
/// 不隐式补 120 BPM。time_sigs 直接投影内核拍号事件 `(小节号(从 1 起), (分子, 分母))`。
/// 试听倍率与播放游标属于宿主，不进入此快照。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelineSnapshot {
    pub tpqn: u64,
    pub tempo_events: Vec<TempoEvent>,
    pub time_sigs: Vec<TimeSigEvent>,
}

/// 一次读取得到的不可变工程快照。选中轨和界面缩放由 UI 持有。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub history_pin: HistoryPin,
    pub tracks: Vec<TrackView>,
    pub timeline: TimelineSnapshot,
    pub can_undo: bool,
    pub can_redo: bool,
}

impl SessionSnapshot {
    pub fn track(&self, track_id: &str) -> Option<&TrackView> {
        self.tracks.iter().find(|track| track.id == track_id)
    }

    pub fn note(&self, track_id: &str, note_id: &str) -> Option<&NoteView> {
        self.track(track_id)?.note(note_id)
    }
}

/// 一次内容编辑的完整地址；可在一个用例中提交多轨修改。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteEdit {
    pub track_id: String,
    pub note_id: String,
    pub content: NoteContent,
}

/// 一次成功写入的应用层结果。
///
/// `changed == false` 只用于幂等的无变化编辑：历史游标不变，也没有新增历史边。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EditOutcome {
    pub history_pin: HistoryPin,
    pub changed: bool,
}

/// 应用层错误。领域错误在边界处收拢成编辑器能够处理的类别。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppError {
    StaleHistory {
        expected: HistoryPin,
        current: HistoryPin,
    },
    TrackNotFound {
        track_id: String,
    },
    NoteNotFound {
        track_id: String,
        note_id: String,
    },
    NothingToUndo,
    NothingToRedo,
    Pin(LifecycleError),
    Gesture(GestureError),
    Rejected(String),
    InvariantViolation(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleHistory { expected, current } => write!(
                formatter,
                "expected history {} but the current history is {current}",
                expected
            ),
            Self::TrackNotFound { track_id } => write!(formatter, "track {track_id} was not found"),
            Self::NoteNotFound { track_id, note_id } => write!(
                formatter,
                "note {note_id} was not found in track {track_id}"
            ),
            Self::NothingToUndo => formatter.write_str("there is nothing to undo"),
            Self::NothingToRedo => formatter.write_str("there is nothing to redo"),
            Self::Pin(error) => write!(formatter, "pin operation was rejected: {error:?}"),
            Self::Gesture(error) => write!(formatter, "gesture was rejected: {error:?}"),
            Self::Rejected(reason) => write!(formatter, "the edit was rejected: {reason}"),
            Self::InvariantViolation(reason) => {
                write!(formatter, "application invariant was violated: {reason}")
            }
        }
    }
}

impl std::error::Error for AppError {}

/// 工程级 SVS 编辑会话。所有声乐轨共享一份原子 History。
///
/// 会话是应用层唯一持有的编辑状态；界面拿到的是 [`SessionSnapshot`]，提交的是
/// [`NewNote`] / [`NoteContent`] 这类用例输入。所有修改都以 `expected` 指定的
/// 历史节点为前提，成功提交后才推进游标。
/// 曲线通道运行语义纯数据指纹：不哈希闭包指针、不含 IO，只记录纯元数据字段与固定代表样本上
/// 纯回调 `matches`/`describe`/`expressible`/`lower` 的确定性结果编码，用于会话内拒绝同 channel id 偷换闭包。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelSpecSignature {
    pub support_anchor_key: String,
    pub requires_probe: bool,
    pub matches_samples: Vec<bool>,
    pub describe_samples: Vec<String>,
    pub expressible_samples: Vec<String>,
    pub lower_samples: Vec<String>,
}

/// 用固定代表样本计算 `SvsCurveSpec` 的纯运行签名（纯回调试算，不读外部状态）。
pub fn channel_spec_signature(spec: &SvsCurveSpec) -> ChannelSpecSignature {
    let i60 = Coord::new(BigInt::from(60), BigInt::from(1));
    let i62 = Coord::new(BigInt::from(62), BigInt::from(1));
    let payloads = vec![
        PinPayload::ScorePitchV2(vec![
            (BigInt::from(0), Pitch::Midi(i60.clone())),
            (BigInt::from(120), Pitch::Midi(i62)),
        ]),
        PinPayload::PitchOffsetV2(vec![
            (
                BigInt::from(0),
                Coord::new(BigInt::from(1), BigInt::from(2)),
            ),
            (
                BigInt::from(120),
                Coord::new(BigInt::from(3), BigInt::from(4)),
            ),
        ]),
        PinPayload::PitchCurveV2(vec![CurvePointV2 {
            offset_tick: BigInt::from(0),
            value: Pitch::Midi(i60.clone()),
            handle_left: None,
            handle_right: None,
        }]),
        PinPayload::PhonemeDurationV2(vec![SegmentDuration {
            segment: parhelion::phonology::phonology_ref::SegmentRef {
                unit: "sig_note".to_owned(),
                member: 0,
                index: 0,
            },
            duration_tick: BigInt::from(108),
        }]),
    ];
    let ph_len = |_: &str| Some(3usize);
    let ctx = CurveChannelContext {
        track_id: "sig_track".to_owned(),
        notes: vec![PinNote {
            id: "sig_note".to_owned(),
            start_tick: 0,
            end_tick: 480,
            pitch: Pitch::Midi(i60),
            lyric: Some("啊".to_owned()),
            explicit_phonemes: None,
            melisma_flag: false,
        }],
        phoneme_length: &ph_len,
        ..Default::default()
    };
    let mut matches_samples = Vec::with_capacity(payloads.len());
    let mut describe_samples = Vec::with_capacity(payloads.len());
    let mut expressible_samples = Vec::with_capacity(payloads.len());
    let mut lower_samples = Vec::with_capacity(payloads.len());
    for payload in &payloads {
        matches_samples.push((spec.matches)(payload));
        describe_samples.push(format!("{:?}", (spec.describe)(payload)));
        expressible_samples.push(format!(
            "{:?}",
            (spec.expressible)(&ctx, "sig_note", payload)
        ));
        lower_samples.push(format!("{:?}", (spec.lower)(&ctx, "sig_note", payload)));
    }
    ChannelSpecSignature {
        support_anchor_key: spec.support_anchor_key.clone(),
        requires_probe: spec.requires_probe,
        matches_samples,
        describe_samples,
        expressible_samples,
        lower_samples,
    }
}

pub(crate) fn channel_spec_signatures_of(
    channels: &[SvsCurveSpec],
) -> std::collections::BTreeMap<String, ChannelSpecSignature> {
    channels
        .iter()
        .map(|spec| (spec.id.clone(), channel_spec_signature(spec)))
        .collect()
}

#[derive(Clone, Debug)]
pub struct SvsSession {
    history: SvsHistory,
    curve_channels: Vec<SvsCurveSpec>,
    channel_spec_signatures: std::collections::BTreeMap<String, ChannelSpecSignature>,
}

impl PartialEq for SvsSession {
    fn eq(&self, other: &Self) -> bool {
        self.history == other.history
            && self.channel_spec_signatures == other.channel_spec_signatures
            && self
                .curve_channels
                .iter()
                .map(|spec| &spec.id)
                .collect::<Vec<_>>()
                == other
                    .curve_channels
                    .iter()
                    .map(|spec| &spec.id)
                    .collect::<Vec<_>>()
    }
}

impl Eq for SvsSession {}

impl SvsSession {
    /// 新建一个只含空声乐轨的会话。
    pub fn new(
        workspace_id: impl Into<String>,
        track_id: impl Into<String>,
        tpqn: u64,
    ) -> Result<Self, AppError> {
        if tpqn == 0 {
            return Err(AppError::Rejected("tpqn must be positive".to_owned()));
        }
        let workspace =
            SvsWorkspace::empty(workspace_id.into(), (), SvsExtras::default(), tpqn, None);
        let track_id = track_id.into();
        let track = SvsTrack::new(track_id.clone(), TrackKind::Vocal, (), SvsExtras::default());
        let present = workspace.add_track(track).map_err(map_workspace_error)?;
        let history = SvsHistory::new(present, DEFAULT_CHECKPOINT_INTERVAL, DEFAULT_MAX_EDGES);
        let curve_channels = default_curve_channels();
        let channel_spec_signatures = channel_spec_signatures_of(&curve_channels);
        Ok(Self {
            history,
            curve_channels,
            channel_spec_signatures,
        })
    }

    /// 当前会话注册的曲线通道完整列表（自定义通道 + 内置三通道）。
    pub fn curve_channels(&self) -> &[SvsCurveSpec] {
        &self.curve_channels
    }

    /// 拼接自定义曲线 spec 与默认三通道，供传给 [`Self::set_curve_channels`] 或
    /// [`Self::from_archive_with_channels`]。
    pub fn with_custom_curve_channels(custom: Vec<SvsCurveSpec>) -> Vec<SvsCurveSpec> {
        let mut channels = custom;
        channels.extend(default_curve_channels());
        channels
    }

    /// 替换会话的曲线通道注册表。列表必须是 `with_custom_curve_channels(custom)` 的形状：
    /// id 非空且不重复，末尾按序保留内置 `pitch` / `pitch_offset` / `duration` 三个通道。
    /// 同 channel id 一旦登记过运行语义签名，后续重装只有签名相同才幂等通过；签名不同拒绝且不修改任何状态。
    pub fn set_curve_channels(&mut self, channels: Vec<SvsCurveSpec>) -> Result<(), AppError> {
        let mut seen = std::collections::HashSet::new();
        for spec in &channels {
            if spec.id.trim().is_empty() {
                return Err(AppError::Rejected("曲线通道 id 不能为空".to_owned()));
            }
            if !seen.insert(spec.id.as_str()) {
                return Err(AppError::Rejected(format!("曲线通道 id 重复: {}", spec.id)));
            }
        }
        let builtin_ids = [
            pin_channel::PITCH,
            pin_channel::PITCH_OFFSET,
            pin_channel::DURATION,
        ];
        let has_builtin_tail = channels.len() >= builtin_ids.len()
            && channels[channels.len() - builtin_ids.len()..]
                .iter()
                .zip(builtin_ids)
                .all(|(spec, id)| spec.id == id);
        if !has_builtin_tail {
            return Err(AppError::Rejected(
                "曲线注册表必须以默认内置通道 pitch/pitch_offset/duration 结尾；自定义通道请用 with_custom_curve_channels 拼接且不得占用内置 id".to_owned(),
            ));
        }
        let mut next_signatures = self.channel_spec_signatures.clone();
        for spec in &channels {
            let sig = channel_spec_signature(spec);
            if let Some(existing) = next_signatures.get(&spec.id) {
                if existing != &sig {
                    return Err(AppError::Rejected(format!(
                        "曲线通道 {} 的运行语义签名与已注册版本不一致，拒绝同 id 偷换闭包；换语义请使用新的 channel id",
                        spec.id
                    )));
                }
            } else {
                next_signatures.insert(spec.id.clone(), sig);
            }
        }
        self.curve_channels = channels;
        self.channel_spec_signatures = next_signatures;
        Ok(())
    }

    /// 当前历史游标。
    pub fn history_pin(&self) -> HistoryPin {
        HistoryPin::new(self.history.cursor)
    }

    /// 读取当前工程在应用层可见的投影。
    pub fn snapshot(&self) -> SessionSnapshot {
        project_snapshot(
            &self.history.present,
            self.history_pin(),
            self.history.cursor > self.history.root_seq,
            self.history.cursor < self.history.seq,
        )
    }

    /// 插入一个音符。新音符必须带非空时间跨度。
    pub fn insert_note(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note: NewNote,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.vocal_track(track_id)?;
        if note.start_tick >= note.end_tick {
            return Err(AppError::Rejected(
                "a note must end after it starts".to_owned(),
            ));
        }

        let id = note.id.clone();
        let domain_note = PinNote {
            id: note.id,
            start_tick: note.start_tick,
            end_tick: note.end_tick,
            pitch: note.content.pitch,
            lyric: note.content.lyric,
            explicit_phonemes: note.content.explicit_phonemes,
            melisma_flag: note.content.melisma_flag,
        };
        let changes = SideChanges {
            elements: vec![(
                id.clone(),
                Delta::Upsert(TrackElement::Content(domain_note)),
            )],
            span_snapshot: vec![(
                id.clone(),
                Delta::Upsert((coord(note.start_tick), coord(note.end_tick))),
            )],
            patches_remove: Vec::new(),
            patches_add: Vec::new(),
        };
        let command = SvsCommand::Batch {
            batches: vec![(
                track_id.to_owned(),
                vec![Op::Insert {
                    id,
                    after_id: note.after_id,
                }],
                changes,
            )],
            label: "insert_note".to_owned(),
        };
        self.submit(expected, command, "insert_note")
    }

    /// 添加声乐轨；与音符修改共用工程历史，可撤销。
    pub fn add_vocal_track(
        &mut self,
        expected: HistoryPin,
        track_id: impl Into<String>,
    ) -> Result<EditOutcome, AppError> {
        self.submit(
            expected,
            SvsCommand::AddTrack {
                track: Box::new(SvsTrack::new(
                    track_id.into(),
                    TrackKind::Vocal,
                    (),
                    SvsExtras::default(),
                )),
                label: "add_vocal_track".to_owned(),
            },
            "add_vocal_track",
        )
    }

    pub fn rename_vocal_track(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        name: Option<String>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.vocal_track(track_id)?;
        self.submit(
            expected,
            SvsCommand::RenameTrack {
                track_id: track_id.to_owned(),
                name,
                label: "rename_vocal_track".to_owned(),
            },
            "rename_vocal_track",
        )
    }

    pub fn remove_vocal_track(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        self.vocal_track(track_id)?;
        self.submit(
            expected,
            SvsCommand::RemoveTrack {
                track_id: track_id.to_owned(),
                label: "remove_vocal_track".to_owned(),
            },
            "remove_vocal_track",
        )
    }

    /// 替换音符的声明内容，保持身份与乐谱时间跨度不变。
    pub fn update_note(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        note_id: &str,
        content: NoteContent,
    ) -> Result<EditOutcome, AppError> {
        self.update_notes(
            expected,
            vec![NoteEdit {
                track_id: track_id.to_owned(),
                note_id: note_id.to_owned(),
                content,
            }],
        )
    }

    /// 原子修改多个轨道的音符内容；失败不改状态，无变化不落边。
    /// 同一音符地址重复出现会明确拒绝，避免隐式覆盖。
    pub fn update_notes(
        &mut self,
        expected: HistoryPin,
        edits: Vec<NoteEdit>,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        let mut batches: Vec<TrackBatch<PinNote, parhelion::pin_lifecycle::PinPayload>> =
            Vec::new();
        for (index, edit) in edits.iter().enumerate() {
            if edits[..index].iter().any(|previous| {
                previous.track_id == edit.track_id && previous.note_id == edit.note_id
            }) {
                return Err(AppError::Rejected("duplicate note edit address".to_owned()));
            }
            let track = self.vocal_track(&edit.track_id)?;
            let current =
                note_by_id(track, &edit.note_id).ok_or_else(|| AppError::NoteNotFound {
                    track_id: edit.track_id.clone(),
                    note_id: edit.note_id.clone(),
                })?;
            let next = PinNote {
                pitch: edit.content.pitch.clone(),
                lyric: edit.content.lyric.clone(),
                explicit_phonemes: edit.content.explicit_phonemes.clone(),
                melisma_flag: edit.content.melisma_flag,
                ..current.clone()
            };
            if &next == current {
                continue;
            }
            let element = (
                edit.note_id.clone(),
                Delta::Upsert(TrackElement::Content(next)),
            );
            if let Some((_, _, changes)) =
                batches.iter_mut().find(|(id, _, _)| id == &edit.track_id)
            {
                changes.elements.push(element);
            } else {
                batches.push((
                    edit.track_id.clone(),
                    Vec::new(),
                    SideChanges {
                        elements: vec![element],
                        span_snapshot: Vec::new(),
                        patches_remove: Vec::new(),
                        patches_add: Vec::new(),
                    },
                ));
            }
        }
        if batches.is_empty() {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        self.submit(
            expected,
            SvsCommand::Batch {
                batches,
                label: "update_notes".to_owned(),
            },
            "update_notes",
        )
    }

    fn vocal_track(&self, track_id: &str) -> Result<&SvsTrack, AppError> {
        self.history
            .present
            .tracks
            .iter()
            .find(|(id, _)| id == track_id)
            .map(|(_, track)| track)
            .ok_or_else(|| AppError::TrackNotFound {
                track_id: track_id.to_owned(),
            })
    }

    /// 撤销一步历史。与写入一样，调用方必须给出它当前看到的历史游标。
    pub fn undo(&mut self, expected: HistoryPin) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if self.history.cursor <= self.history.root_seq {
            return Err(AppError::NothingToUndo);
        }
        let history = self
            .history
            .undo(execute_replay_default)
            .map_err(map_history_error)?;
        self.history = history;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed: true,
        })
    }

    /// 重做一步历史。重放的是历史中记录的已解析命令，不会重新选择 ID。
    pub fn redo(&mut self, expected: HistoryPin) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        if self.history.cursor >= self.history.seq {
            return Err(AppError::NothingToRedo);
        }
        let history = self
            .history
            .redo(execute_replay_default)
            .map_err(map_history_error)?;
        self.history = history;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed: true,
        })
    }

    pub fn set_generation_graph(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        target: Option<GenerationGraphRef>,
    ) -> Result<EditOutcome, AppError> {
        use parhelion::generation_graph::{self, Error};
        let next = generation_graph::set(&self.history, expected.value(), track_id, target)
            .map_err(|reason| match reason {
                Error::History(error) => map_history_error(error),
                Error::NotVocal(id) => AppError::Rejected(format!("非人声轨道: {id}")),
            })?;
        let changed = next.cursor != self.history.cursor;
        self.history = next;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed,
        })
    }

    /// 设置或清除人声轨的接缝声明，只更新 `SvsExtras.seam`，一次变更落一条历史边。
    pub fn set_track_seam(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        target: Option<TrackSeam>,
    ) -> Result<EditOutcome, AppError> {
        let next = parhelion::seam::set(&self.history, expected.value(), track_id, target)
            .map_err(map_seam_error)?;
        let changed = next.cursor != self.history.cursor;
        self.history = next;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed,
        })
    }

    /// 同一条历史边原子写入轨道接缝声明与生成图引用；undo/redo 两者一起回退/恢复。
    pub fn bind_track_seam(
        &mut self,
        expected: HistoryPin,
        track_id: &str,
        target_seam: Option<TrackSeam>,
        target_graph: Option<GenerationGraphRef>,
    ) -> Result<EditOutcome, AppError> {
        let next = parhelion::seam::bind(
            &self.history,
            expected.value(),
            track_id,
            target_seam,
            target_graph,
        )
        .map_err(map_seam_error)?;
        let changed = next.cursor != self.history.cursor;
        self.history = next;
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed,
        })
    }

    fn ensure_current(&self, expected: HistoryPin) -> Result<(), AppError> {
        let current = self.history_pin();
        if expected == current {
            Ok(())
        } else {
            Err(AppError::StaleHistory { expected, current })
        }
    }

    fn submit(
        &mut self,
        expected: HistoryPin,
        command: SvsCommand,
        label: &str,
    ) -> Result<EditOutcome, AppError> {
        self.ensure_current(expected)?;
        let (next, resolved) =
            execute_replay_default(&self.history.present, &command).map_err(map_workspace_error)?;
        if next == self.history.present {
            return Ok(EditOutcome {
                history_pin: expected,
                changed: false,
            });
        }
        self.history = self.history.commit(
            resolved,
            next,
            Some(label.to_owned()),
            execute_replay_default,
        );
        Ok(EditOutcome {
            history_pin: self.history_pin(),
            changed: true,
        })
    }
}

fn project_snapshot(
    workspace: &SvsWorkspace,
    history_pin: HistoryPin,
    can_undo: bool,
    can_redo: bool,
) -> SessionSnapshot {
    let tracks = workspace
        .tracks
        .iter()
        .map(|(id, track)| TrackView {
            generation_graph: track.extras.generation_graph,
            seam: track.extras.seam.clone(),
            id: id.clone(),
            name: track.name.clone(),
            notes: track
                .space
                .ids
                .iter()
                .filter_map(|id| note_by_id(track, id))
                .map(note_view)
                .collect(),
        })
        .collect();
    SessionSnapshot {
        history_pin,
        tracks,
        timeline: TimelineSnapshot {
            tpqn: workspace.tpqn,
            tempo_events: workspace
                .current_tempo_steps()
                .into_iter()
                .map(|(tick, milli_bpm)| TempoEvent { tick, milli_bpm })
                .collect(),
            time_sigs: workspace.time_sigs.clone(),
        },
        can_undo,
        can_redo,
    }
}

fn coord(value: u64) -> Coord {
    Coord::from_integer(BigInt::from(value))
}

fn note_by_id<'a>(track: &'a SvsTrack, note_id: &str) -> Option<&'a PinNote> {
    track
        .elements_by_id
        .iter()
        .find_map(|(id, element)| match element {
            TrackElement::Content(note) if id == note_id => Some(note),
            TrackElement::Content(_) | TrackElement::Tempo(_) => None,
        })
}

fn note_view(note: &PinNote) -> NoteView {
    NoteView {
        id: note.id.clone(),
        start_tick: note.start_tick,
        end_tick: note.end_tick,
        content: NoteContent {
            pitch: note.pitch.clone(),
            lyric: note.lyric.clone(),
            explicit_phonemes: note.explicit_phonemes.clone(),
            melisma_flag: note.melisma_flag,
        },
    }
}

fn map_workspace_error(error: WorkspaceError) -> AppError {
    AppError::Rejected(format!("{error:?}"))
}

fn map_seam_error(error: parhelion::seam::Error) -> AppError {
    match error {
        parhelion::seam::Error::History(error) => map_history_error(error),
        parhelion::seam::Error::NotVocal(track_id) => {
            AppError::Rejected(format!("接缝操作只支持人声轨道: {track_id}"))
        }
        parhelion::seam::Error::InvalidSeam(issues) => {
            AppError::Rejected(format!("非法接缝声明: {issues:?}"))
        }
    }
}

fn map_history_error(error: HistoryError<WorkspaceError>) -> AppError {
    match error {
        HistoryError::StalePin { pin, current } => AppError::StaleHistory {
            expected: HistoryPin::new(pin),
            current: HistoryPin::new(current),
        },
        HistoryError::NothingToUndo => AppError::NothingToUndo,
        HistoryError::NothingToRedo => AppError::NothingToRedo,
        HistoryError::ExecFailed(error) => map_workspace_error(error),
        other => AppError::InvariantViolation(format!("{other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(pitch: i64, lyric: &str, melisma_flag: bool) -> NoteContent {
        NoteContent {
            pitch: Pitch::from(pitch),
            lyric: Some(lyric.to_owned()),
            explicit_phonemes: None,
            melisma_flag,
        }
    }

    fn session() -> SvsSession {
        SvsSession::new("ui-session", "lead", 480).unwrap()
    }

    #[test]
    fn graph_binding_follows_history_and_rejects_stale_writes() {
        let mut session = SvsSession::new("project", "lead", 480).unwrap();
        let root = session.history_pin();
        let first = GenerationGraphRef {
            graph_id: 7,
            revision: 1,
        };
        let second = GenerationGraphRef {
            revision: 2,
            ..first
        };
        let left = session
            .set_generation_graph(root, "lead", Some(first))
            .unwrap()
            .history_pin;
        assert!(
            !session
                .set_generation_graph(left, "lead", Some(first))
                .unwrap()
                .changed
        );
        assert!(matches!(
            session.set_generation_graph(root, "lead", Some(first)),
            Err(AppError::StaleHistory { .. })
        ));
        assert!(
            session
                .set_generation_graph(left, "global:tempo", Some(first))
                .is_err()
        );
        assert_eq!(session.history_pin(), left);
        session.undo(left).unwrap();
        assert_eq!(
            session.snapshot().track("lead").unwrap().generation_graph,
            None
        );
        let right = session
            .set_generation_graph(root, "lead", Some(second))
            .unwrap()
            .history_pin;
        assert_eq!(
            session
                .snapshot_at(left)
                .unwrap()
                .track("lead")
                .unwrap()
                .generation_graph,
            Some(first)
        );
        assert_eq!(
            session.snapshot().track("lead").unwrap().generation_graph,
            Some(second)
        );
        session.jump_to(right, left).unwrap();
        assert_eq!(
            session.snapshot().track("lead").unwrap().generation_graph,
            Some(first)
        );
        assert_eq!(session.history_nodes().len(), 3);
    }

    #[test]
    fn timeline_projects_global_tempo_and_follows_history() {
        use parhelion::editing::workspace::TEMPO_GLOBAL_ID;

        let mut session = session();
        session
            .insert_note(
                session.history_pin(),
                "lead",
                NewNote::new("n1", 0, 960, 60),
            )
            .unwrap();
        let before = session.snapshot();
        // Exercise the existing kernel tempo representation without exposing raw commands to UI.
        let command = SvsCommand::Batch {
            batches: vec![(
                TEMPO_GLOBAL_ID.to_owned(),
                vec![
                    Op::Insert {
                        id: "t0".to_owned(),
                        after_id: None,
                    },
                    Op::Insert {
                        id: "t1".to_owned(),
                        after_id: Some("t0".to_owned()),
                    },
                ],
                SideChanges {
                    elements: vec![
                        ("t0".to_owned(), Delta::Upsert(TrackElement::Tempo(120_000))),
                        ("t1".to_owned(), Delta::Upsert(TrackElement::Tempo(90_000))),
                    ],
                    span_snapshot: vec![
                        ("t0".to_owned(), Delta::Upsert((coord(0), coord(1)))),
                        ("t1".to_owned(), Delta::Upsert((coord(480), coord(481)))),
                    ],
                    patches_remove: vec![],
                    patches_add: vec![],
                },
            )],
            label: "tempo_test".to_owned(),
        };
        session
            .submit(session.history_pin(), command, "tempo_test")
            .unwrap();
        let after = session.snapshot();
        assert_eq!(
            after.timeline.tempo_events,
            vec![
                TempoEvent {
                    tick: 0,
                    milli_bpm: 120_000
                },
                TempoEvent {
                    tick: 480,
                    milli_bpm: 90_000
                },
            ]
        );
        assert_eq!(after.tracks, before.tracks);
        session.undo(session.history_pin()).unwrap();
        assert_eq!(session.snapshot().timeline, before.timeline);
        session.redo(session.history_pin()).unwrap();
        assert_eq!(session.snapshot(), after);
    }

    #[test]
    fn a_new_session_is_an_empty_one_track_snapshot() {
        let session = session();
        let snapshot = session.snapshot();

        assert_eq!(snapshot.history_pin, HistoryPin::new(0));
        assert_eq!(snapshot.tracks[0].id, "lead");
        assert_eq!(snapshot.timeline.tpqn, 480);
        assert!(snapshot.tracks[0].notes.is_empty());
        assert!(!snapshot.can_undo);
        assert!(!snapshot.can_redo);
    }

    #[test]
    fn insert_update_and_undo_redo_use_only_application_inputs_and_views() {
        let mut session = session();
        let initial = session.history_pin();
        let mut note = NewNote::new("n1", 0, 480, 60);
        note.content = NoteContent {
            pitch: Pitch::from(60_i64),
            lyric: Some("la".to_owned()),
            explicit_phonemes: Some(vec![("zh".to_owned(), "l".to_owned())]),
            melisma_flag: false,
        };

        let inserted = session.insert_note(initial, "lead", note).unwrap();
        assert!(inserted.changed);
        assert_eq!(session.history.seq, 1);
        let after_insert = session.snapshot();
        assert_eq!(after_insert.history_pin, inserted.history_pin);
        assert_eq!(after_insert.tracks[0].notes.len(), 1);
        assert_eq!(after_insert.tracks[0].notes[0].id, "n1");
        assert_eq!(
            after_insert.tracks[0].notes[0].content.pitch,
            Pitch::from(60_i64)
        );
        assert_eq!(
            after_insert.tracks[0].notes[0].content.explicit_phonemes,
            Some(vec![("zh".to_owned(), "l".to_owned())])
        );
        assert!(after_insert.can_undo);
        assert!(!after_insert.can_redo);

        let edited_content = content(62, "li", true);
        let edited = session
            .update_note(inserted.history_pin, "lead", "n1", edited_content.clone())
            .unwrap();
        assert!(edited.changed);
        let after_edit = session.snapshot();
        assert_eq!(
            after_edit.note("lead", "n1").unwrap().content,
            edited_content.clone()
        );
        assert_eq!(after_edit.tracks[0].notes[0].start_tick, 0);
        assert_eq!(after_edit.tracks[0].notes[0].end_tick, 480);

        let undone = session.undo(edited.history_pin).unwrap();
        assert!(undone.changed);
        let after_undo = session.snapshot();
        assert_eq!(
            after_undo.tracks[0].notes[0].content.pitch,
            Pitch::from(60_i64)
        );
        assert_eq!(
            after_undo.tracks[0].notes[0].content.lyric.as_deref(),
            Some("la")
        );
        assert!(after_undo.can_redo);

        let redone = session.redo(after_undo.history_pin).unwrap();
        assert!(redone.changed);
        assert_eq!(
            session.snapshot().note("lead", "n1").unwrap().content,
            edited_content
        );
    }

    #[test]
    fn unchanged_content_does_not_create_a_history_edge() {
        let mut session = session();
        let initial = session.history_pin();
        let mut note = NewNote::new("n1", 0, 480, 60);
        note.content.lyric = Some("la".to_owned());
        let inserted = session.insert_note(initial, "lead", note).unwrap();

        let before = session.snapshot();
        let outcome = session
            .update_note(inserted.history_pin, "lead", "n1", content(60, "la", false))
            .unwrap();

        assert!(!outcome.changed);
        assert_eq!(outcome.history_pin, inserted.history_pin);
        assert_eq!(session.history.seq, 1);
        assert_eq!(session.snapshot(), before);
    }

    #[test]
    fn stale_missing_and_invalid_edits_are_rejected_without_changing_state() {
        let mut session = session();
        let initial = session.history_pin();
        let inserted = session
            .insert_note(initial, "lead", NewNote::new("n1", 0, 480, 60))
            .unwrap();
        let before = session.snapshot();

        let stale = session
            .update_note(initial, "lead", "n1", content(62, "li", false))
            .unwrap_err();
        assert_eq!(
            stale,
            AppError::StaleHistory {
                expected: initial,
                current: inserted.history_pin,
            }
        );
        assert_eq!(session.snapshot(), before);

        let missing = session
            .update_note(
                inserted.history_pin,
                "lead",
                "missing",
                content(62, "li", false),
            )
            .unwrap_err();
        assert_eq!(
            missing,
            AppError::NoteNotFound {
                track_id: "lead".to_owned(),
                note_id: "missing".to_owned(),
            }
        );
        assert_eq!(session.snapshot(), before);

        let invalid = session
            .insert_note(
                inserted.history_pin,
                "lead",
                NewNote::new("n2", 240, 240, 62),
            )
            .unwrap_err();
        assert!(matches!(invalid, AppError::Rejected(_)));
        assert_eq!(session.snapshot(), before);
        assert_eq!(session.history.seq, 1);
    }

    #[test]
    fn undo_and_redo_boundaries_are_explicit() {
        let mut session = session();
        let initial = session.history_pin();

        assert_eq!(session.undo(initial).unwrap_err(), AppError::NothingToUndo);
        assert_eq!(session.redo(initial).unwrap_err(), AppError::NothingToRedo);
        assert_eq!(session.snapshot().history_pin, initial);

        let inserted = session
            .insert_note(initial, "lead", NewNote::new("n1", 0, 480, 60))
            .unwrap();
        assert_eq!(
            session.redo(inserted.history_pin).unwrap_err(),
            AppError::NothingToRedo
        );
        let undone = session.undo(inserted.history_pin).unwrap();
        assert!(session.snapshot().tracks[0].notes.is_empty());
        assert_eq!(
            session.undo(undone.history_pin).unwrap_err(),
            AppError::NothingToUndo
        );
        let redone = session.redo(undone.history_pin).unwrap();
        assert_eq!(redone.history_pin, inserted.history_pin);
        assert_eq!(session.snapshot().tracks[0].notes.len(), 1);
    }

    #[test]
    fn after_id_controls_note_order_without_exposing_space_operations() {
        let mut session = session();
        let pin0 = session.history_pin();
        let first = session
            .insert_note(pin0, "lead", NewNote::new("n1", 0, 240, 60))
            .unwrap();
        let mut third = NewNote::new("n3", 480, 720, 64);
        third.after_id = Some("n1".to_owned());
        let second = session
            .insert_note(first.history_pin, "lead", third)
            .unwrap();
        let mut middle = NewNote::new("n2", 240, 480, 62);
        middle.after_id = Some("n1".to_owned());
        let third = session
            .insert_note(second.history_pin, "lead", middle)
            .unwrap();

        let snapshot = session.snapshot();
        assert_eq!(snapshot.history_pin, third.history_pin);
        assert_eq!(
            snapshot.tracks[0]
                .notes
                .iter()
                .map(|note| note.id.as_str())
                .collect::<Vec<_>>(),
            ["n1", "n2", "n3"]
        );
    }
}
