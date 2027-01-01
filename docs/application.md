# 工程级应用边界

`parhelion-app` 持有编辑状态。UI 可以选择显示哪一条声乐轨，但轨道选择属于 UI，
不能成为 Session 的隐式写入目标。所有轨道共用一份 History。

## 当前调用契约

```rust
use parhelion_app::{NewNote, NoteContent, NoteEdit, SvsSession};

fn demo() -> Result<(), parhelion_app::AppError> {
    let mut session = SvsSession::new("demo", "lead", 480)?;
    session.add_vocal_track(session.history_pin(), "harmony")?;
    for track in ["lead", "harmony"] {
        session.insert_note(session.history_pin(), track, NewNote::new("n1", 0, 480, 60))?;
    }
    let snapshot = session.snapshot();
    session.update_notes(snapshot.history_pin, vec![
        NoteEdit { track_id: "lead".into(), note_id: "n1".into(), content: NoteContent::new(62) },
        NoteEdit { track_id: "harmony".into(), note_id: "n1".into(), content: NoteContent::new(67) },
    ])?;
    session.undo(session.history_pin())?; // 两轨一起恢复
    Ok(())
}
```

音符地址是 `(track_id, note_id)`；`after_id` 只定位目标轨中的音符。
`SessionSnapshot.tracks` 按工程轨道顺序返回，轨内音符保持身份空间顺序，
不能假设按起始时间排序。`snapshot.note(track_id, note_id)` 用于定位音符。

所有写入与 `undo`/`redo` 都检查调用方提供的 `HistoryPin`（`ensure_current`），
失败抛 `AppError::StaleHistory` 且不改工程或游标。UI 应传入它所显示快照的游标，
不应在提交前重新读取游标掩盖陈旧输入；宿主内部脚本若已明确同步过状态，也应保证
传入的 `expected` 就是当前游标。空输入和全部无变化返回 `changed: false`，不落历史边。

## 乐谱手势、时值与速度

- `add_vocal_track` / `rename_vocal_track` / `remove_vocal_track` 管理声乐轨（改名只改显示名，删除可撤销重做；demo UI 另行限制至少保留一条轨）；
- `set_generation_graph(expected, track_id, target)` 设置或清除指定人声轨绑定的 `(graph_id, revision)`，走普通历史边；图内容与资源由宿主管理。
  它是单独换图探索入口：不做 `TrackSeam` 兼容性预检，也不改写或清空 `extras.seam`/`routes`，即使目标图
  接缝声明（或未声明 seam）与现有 `TrackSeam` 不兼容也正常落 1 条边并保留存量 pin（编辑器 `SessionController::edit_graph` /
  `replace_template` 内部同样走此入口）；失配由只读检查非致命呈现，可由一次 `undo` 真实回退；
- `set_track_seam(expected, track_id, target)` 设置或清除人声轨的 `Option<TrackSeam>` 接缝声明（只改
  `SvsExtras.seam`）；`bind_track_seam(expected, track_id, target_seam, target_graph)` 用同一条
  `PutTrackExtras`（label `"BindTrackSeam"`）原子更新 `seam` 与 `generation_graph`（label `"SetTrackSeam"` 对应单独设置），
  一次 `undo` 两者一起回退。stale `expected` 即使是 no-op 也抛 `AppError::StaleHistory`；非法 `TrackSeam`、
  非人声轨道抛 `AppError::Rejected`；内容与图引用均未变化返回 `changed: false` 不落边。`TrackView.seam`
  投影轨道当前的 `extras.seam`。
- `insert_note` / `update_note` / `update_notes` 编辑音符内容；`retime_notes` 一次原子
  调整横移、时值或音高，跨轨合并成一批提交；`delete_notes` 批量删除音符。
- `split_note`、`merge_notes`、`drag_note_across` 执行结构手势；`preview_gesture`
  用同一组 `PinHost` 端口只读预演手势（运输了多少手调、执行后非生效手调数、预检是否
  通过），供 UI 在落历史边前显示预检横幅。已提交的旧 `HistoryPin` 在预检后保持不变。
- `set_tempo_milli_bpm` / `set_tempo_at_milli_bpm` 通过同一 History 写入内核全局 tempo 轨
  （整数 milli-BPM，分别为 tick 0 初始速度与任意 tick 事件）；`remove_tempo_at` 删除非零
  tick 速度事件。不在应用层另存速度状态，无变化不落历史边。初始 `timeline.tempo_events`
  为空表示未设置速度，不隐式补默认 BPM；`from_score` 可显式给定初始速度。
- 拍号通过 `set_time_sig_at_bar` / `remove_time_sig_at_bar`（第 1 小节拍号只能改不能删）
  或整体替换 `set_time_sigs` 走 `SetTimeSigs` 命令提交，投影在 `timeline.time_sigs`
  （`(小节号从 1 起, (分子, 分母))`）。内核校验沿用：非空、第 1 小节起始、小节号严格递增、
  分子分母为正。`MeterMap` 与 `TempoMap` 提供精确的小节/tick/秒映射，`timeline_changes_at`
  只读返回某历史节点相对父节点的位置与新旧值差异。变拍、变速均不改写音符 tick。
- `timeline.tpqn` 必须大于零；宿主试听倍率、播放游标和音频调度不属于工程编辑状态。
  内核速度检查（非空阶梯首事件 tick 0、速度为正、位置严格递增）由底层复用：非空阶梯下
  首个非零 tick 写入若缺少 tick 0 初始速度会被拒绝。

## 手调、检查与重适配（显式宿主端口）

手调与底料计算需要宿主能力，全部通过 `PinHost` 显式参数进入，应用层自身不读全局状态、
不依赖 `parhelion-host`（测试开发依赖除外）或具体模型：

- `PinHost.digest`：稳定底料摘要函数；
- `PinHost.voicebank_digest` / `phonology_digest`：可选声库/音系摘要；
- `PinHost.phonemes`：轨道级音素 probe 端口（`TrackPhonemeProbeFn<'a>`，即
  `Arc<dyn Fn(&str, &[NoteView]) -> TrackPhonemeProbe + Send + Sync>`），参数为 `track_id` 与该轨
  音符列表，一次返回 `by_note`（按音符 id 的音素码序列）、`failed_notes`（失败原因）与
  `model_errors`。应用层每次检查预计算一次并复用为内核 `NotePhonemes` oracle：`model_errors`
  通过内核 `ProbeInput.model_errors` 生成显式 `ModelProbe` 检查项，失败音符上的时长手调判为
  非生效且原因映射为 `ModelProbe`（不误报音符不存在），其他健康手调照常准入 lowering。
  probe 由宿主按该轨绑定的引擎/图注入，底料推导本身不运行 G2P；
- `PinHost.mint_id`：workspace 作用域 patch ID 铸造函数（如 host 的 `WorkspaceScopedMinter`）。
- 接缝相关三个可选端口（仅在 `track.extras.seam == Some(_)` 时使用；未绑定接缝的轨道行为与未提供这三个字段时完全一致）：
  - `seam_schema_for: Option<&dyn Fn(&str, Option<GenerationGraphRef>) -> Option<SeamSchema>>`：参数为
    `(track_id, 该快照轨道记录的 generation_graph 引用)`，返回该图声明的 `SeamSchema`。
  - `source_phonology: Option<&dyn Fn(&str, Option<GenerationGraphRef>, &str) -> Option<Option<String>>>`：
    参数为 `(track_id, graph_ref, source_slot)`，`graph_ref` 是该快照轨道当前的 `extras.generation_graph`
    （历史检查时为历史工作区记录的引用），模拟关联表 `lookup`：外层 `None` 表示来源表无 `s` 键
    （对应内核 `SeamError::UnknownSource`）；`Some(inner)` 表示键存在，`inner` 是该来源的 `Option<String>`
    digest（`Some(None)` 表示显式无 digest，**不**触发默认 digest）。
  - `source_phonemes: Option<&dyn Fn(&str, Option<GenerationGraphRef>, &str, &[NoteView]) -> TrackPhonemeProbe>`：
    参数为 `(track_id, graph_ref, source_slot, notes)` 的来源专属音素 probe，`graph_ref` 与上面同源传入。

窄用例覆盖：

- `inspect_pins` / `inspect_pins_at`：逐笔状态（`Effective`、`NeedsReview`、`Inapplicable`、
  `Paused`）、原因标签、整轨 `track_passed` 和通过准入的 lowering 曲线/时长投影。
- `upsert_pin` / `upsert_pins`：按 `(track, note, channel)` 原子替换或挂载一笔/多笔手调，
  同一批同音符同通道重复会被拒绝；运行时入口不接受自带 `base_digest`（持久恢复走
  `from_score` / `PinDraft::DurationRef` 等显式持久入口，绝不静默重签旧冲突）。
- `note_member_index(notes, note_id)`：只读计算音符在当前轨音符序列中的成员下标
  （与内核 `memberships_of` 一致），宿主可在结构手势前记录成员归属与音素角色，供对账
  界面展示合并前引用去向；纯函数，不读全局状态。`PinKind::Duration` 的展示标签为
  `音素时长`；`PinDraft::Duration { index, duration_tick }` 的 `index` 对应
  `PinHost.phonemes` 序列下标，界面必须在宿主音素映射与内核查验之间保持一致。
- `discard_pins`：显式卸载；`preview_repatch` / `apply_repatch`：只读预演与显式重适配。
  全降级方案返回 `changed: false` 且游标、节点数、工程均不变；勾选部分时只提交所选可落项，
  整组一次 `undo` 退回。
- 越界音高曲线由用户显式确认后调用 `rescale_pitch_pin_into_note` 或
  `rescale_pitch_pins_into_notes`：多笔先算完全部草稿再一次 `upsert_pins` 提交，只落一条
  历史边；任一笔非法整批不改。内核从不自动截断或压缩越界点。

## 自定义曲线通道

`SvsSession` 持有一份曲线通道注册表（`curve_channels: Vec<SvsCurveSpec>`），默认是内置三通道
`pitch` / `pitch_offset` / `duration`（`pin_channel` 常量模块）。自定义标量曲线通道遵循以下契约：

- **草稿与载荷**：`PinDraft::Curve { channel, points }` 写入自定义标量曲线。`channel` 精确字符串
  匹配（不做大小写折叠），必须非空白且不等于内置三通道名；命名空间约定为 `"<来源>/<名称>"`
  （如 `"chimera/..."`、`"demo/detune"`），避免不同引擎各自定义同名而量纲不同的通道。`points` 是
  `(字内偏移 tick, 精确 Coord 值)` 序列，必须非空、偏移 `>= 0` 且严格递增不重复。
  SVS 自定义曲线统一以 `PinPayload::PitchOffsetV2(Vec<(BigInt, Coord)>)` 作载荷载体，`EditPatch.channel`
  写自定义通道名；同音符同通道槽位去重键为 `(track_id, note_id, channel)`，两个共用 `PitchOffsetV2`
  载体的不同自定义通道互不覆盖。
- **视图与坐标隔离**：`PinView.channel` 是精确通道名，`PinView.scalar_points` 填自定义曲线的
  `(字内偏移, 精确值)` 点列（内置 `pitch_offset` 的 `scalar_points` 为空、走 `points`）。自定义曲线
  的 `PinView.points` 为空、`kind()`/`PinView.kind` 返回 `PinKind::PitchOffset` 仅为兼容字段，
  消费方判断「是不是内置音高偏移 pin」必须比较 `channel == pin_channel::PITCH_OFFSET`，不能看 `kind`。
  `PinCheckReport.lowered_value_points` 收集 `Effective` 准入曲线的 `LoweredPayload::ValuePoints` 桶；
  `lowered_curve(channel)` 返回 `Vec<(note_id, Vec<(乐谱绝对 tick, Coord)>)>`（已由 `spec.lower` 加过
  `note.start_tick`，不要重复相加），不混入 `lowered_pitch_offsets` 等内置桶。`PinIssueView.channel`
  同样携带精确通道名。自定义曲线 pin 随历史撤销/重做往返（`upsert_pin` 一次至多一条历史边），
  其 `channel` 与 `PitchOffsetV2` 载荷也随 `archive` 持久化往返。
- **注册表 API**：`SvsSession::with_custom_curve_channels(custom: Vec<SvsCurveSpec>) -> Vec<SvsCurveSpec>`
  把自定义 spec 放在前、按序拼上 `default_curve_channels()` 内置三通道；`set_curve_channels(channels)`
  校验 id 非空白、不重复，且列表末尾三个 spec 的 id 依次是 `pitch`/`pitch_offset`/`duration`（自定义
  spec 不得占用内置 id），不合法时返回 `AppError::Rejected` 且不改变原注册表；`curve_channels()`
  只读返回当前注册表。
- **运行语义签名防偷换（`ChannelSpecSignature`）**：`SvsSession` 内部保存纯数据签名表
  `channel_spec_signatures: BTreeMap<String, ChannelSpecSignature>`（不进 `History`，`PartialEq` 一并比较纯签名）。
  `channel_spec_signature(spec)` 由纯字段 `support_anchor_key`、`requires_probe` 与固定代表 `PinPayload` 样本
  （非空 `ScorePitchV2`/`PitchOffsetV2`/`PitchCurveV2`/`PhonemeDurationV2`）在固定 `CurveChannelContext` 样本上调用
  `matches`/`describe`/`expressible`/`lower` 的确定性结果编码组成（纯值 Debug 编码，不哈希闭包指针、不用 sha2、不读 IO）。
  `set_curve_channels` 在改表前先做整表原子预检：任一 channel id（含内置三通道）已登记签名与新 spec 签名不同则整批返回
  `AppError::Rejected`，`curve_channels` 与签名表均不变；同签名重装幂等通过。新出现的 custom id（如 `from_archive` 后首次
  装回宿主 custom spec）直接登记；已删除后又重注册的 id 仍受会话内历史签名约束。要换闭包语义必须使用**新的 channel id**，
  保证历史预览 `inspect_pins_at` 不会拿新闭包错释旧 pin。`TrackSeam` 中 `ChannelDecl.value_schema` 对内置交付槽等于载荷
  payload schema 标签；自定义 channel 若允许宿主自定义标签，运行期 spec 闭包身份由上述签名表固定。
- **存档恢复硬契约（宿主必守）**：自定义 `SvsCurveSpec` 含闭包，**不进工程 JSON，也不进 `SessionArchive`**；
  存档只保存 pin 的 `channel` 与载荷。`SvsSession::from_archive`（以及 `new`）只装默认三通道，恢复含
  自定义 pin 的存档时必须用 `from_archive_with_channels(archive, SvsSession::with_custom_curve_channels(custom))`，
  或 `from_archive` 后立即 `set_curve_channels(...)` 重装**同一组** spec；漏装时内核按 channel
  解析 spec 会返回 `UnknownChannel`，自定义 pin 无法正常检查与 lowering。
- **`SvsCurveSpec` 约束**：`describe` 返回的 `base_schema` 只能选 `base_schema::SCORE_REGION_V1`
  （`score_region_v1`）或 `base_schema::PHONEME_CORRESPONDENCE_V1`（`phoneme_correspondence_v1`）——
  内核 `inspect_support` 只查固定 `base_support_keys()` 表，不支持自造底料 schema；`carrier` 用
  `carrier::SCORE`，`support_anchor_key` 用对应的 `SCORE_REGION_ANCHOR_KEY`（音素底料对齐默认音素通道），
  `derive_base` 用 `derive_base_with(&default_base_providers(), ctx, note_id, desc)`。
  `expressible` 对 `PitchOffsetV2` 值调用 `check_pitch_offsets` 检查 `0 <= offset_tick < note_span`；
  越界返回 `PitchOffsetOutOfRange`，应用层映射为 `PinIssueReason::PitchOutOfRange` 与
  `PinStatus::Inapplicable`（内核不新增自定义值域错误变体，量程上下限是宿主 UI 的显示/输入约束）。
  `spec.lower` 用 `lower_pitch_v2(note.start_tick, values)` 返回 `LoweredPayload::ValuePoints(channel_id, values)`。
- **按 channel 解析，避开 `DuplicateChannel`**：自定义 spec 的 `matches` 若匹配 `PitchOffsetV2(_)`，会与默认
  `pitch_offset` spec 谓词重叠。内核按载荷谓词猜 spec 的 `find_for_payload` 路径（`expressible_with_channels`、
  `prepare_repatch`/`run_repatch` 等）在多 spec 匹配时报 `DuplicateChannel`。`SvsSession` 内部已统一改走
  `expressible_on_channel` 与 `prepare_repatch_by_channel` / `run_repatch_by_channel`（按 `channel` 解析
  spec 后调用 `expressible`/`redirect` 回调），因此 `upsert_pin(s)`、`inspect_pins`、`preview_repatch`、
  `apply_repatch` 对多个共用 `PitchOffsetV2` 载体的自定义通道安全；宿主直接调内核 repatch 函数处理
  自定义注册表时也必须使用 `*_by_channel` 入口。
- **重排隔离与对账**：`rescale_pitch_pin_into_note` / `rescale_pitch_pins_into_notes` 只支持内置
  `pitch_offset` 通道（内部核对 `old.channel == pin_channel::PITCH_OFFSET`），传入自定义 pin id 返回
  `AppError::Rejected("只有音高偏移通道支持按比例收进音符时长")`，多笔批量时任一笔非 `pitch_offset`
  整批原子拒绝、不改状态。自定义曲线越界得到 `Inapplicable` 后由对账/卸载处理：
  `preview_repatch`/`apply_repatch` 按 `RepatchPlan` 自然给出 `Keep`/`Redirect`/`Degrade`（自定义 spec
  的 `redirect` 为 `None` 时不会伪造机械改挂目标），或 `discard_pins` 显式卸载；全 `Degrade` 仍零历史边。

### 接缝来源解析与来源隔离契约

核心区分：**显式原子绑定表单**与**新 pin 挂载**积极拒绝自相矛盾输入；**单独换图探索**允许在接缝不兼容时落一条历史边，
把存量 `TrackSeam`/`routes`/pin 作为既有意图原样保留，由只读检查非致命地给出结构化失配，让用户改路由修复或逐步 `undo`。

#### 绑定入口分级

- `SvsSession::bind_track_seam` / `set_track_seam`：纯数据原子历史操作（内核 `seam::bind` / `seam::set`），只校验 `TrackSeam`
  自身合法性、人声轨与 `expected` pin，不读取图档案 schema；stale（含 no-op）抛 `StaleHistory`，非法结构抛 `Rejected`。
- **分层与单一纯校验入口**：`SvsSession::bind_track_seam` 是内核纯数据原子写入（Lean `seam::bind` 向量语义，不查宿主图档案）；
  宿主完整图边界绑定校验只有一份纯函数 `editor-core::adapter::check_track_boundary_binding(track_seam, boundary: Option<&GraphBoundarySpec>) -> Vec<BoundaryBindingIssue>`：
  `boundary` 为 `None` 返回 `MissingBoundary`；否则先按序收集内核 `check_compatibility` 的全部问题为 `BoundaryBindingIssue::Contract(SeamIssue)`（非短路），
  再按 `track_seam.routes` 顺序追加目标槽带 `delivery` 且 channel 不等于 `delivery.kind.expected_channel()` 的
  `BoundaryBindingIssue::DeliveryChannelMismatch { channel, slot, expected_channel }`。
  编辑器 `DagSpec.seam` 的宿主类型名为 **`GraphBoundarySpec`**（消除与内核 `SeamSchema` 的同名错觉；serde JSON 键 `"seam"`/`id`/`version`/`inputs`/`sources`/`delivery` 完全不变，`SeamSchemaSpec` 已移除且无别名）。
- 编辑器表单事务 `SessionController::bind_track_seam`：当 `target_seam` 为 `Some` 时解析目标图 `GraphBoundarySpec` 并调用上述唯一纯函数
  `check_track_boundary_binding`，返回列表非空则 `Err(AppError::Rejected(中文可读详情))`——0 条历史边，`history_pin`、session 快照与
  `track_graphs` 全部不变；为空才调 `session.bind_track_seam`。Inspector 接缝表单草稿上的「草稿原子绑定预检」提示也调用同一个
  `check_track_boundary_binding`，与提交口径完全一致。`target_seam = None`（显式解绑）跳过宿主预检直接调 session 解绑。
- 单独换图/换适配器：`SvsSession::set_generation_graph`、`SessionController::edit_graph`、`replace_template` 不做接缝兼容性拦截，
  也不改写 `TrackSeam`/`routes`/pin `base_digest`；图编辑本身合法即落 1 条边（label `"SetGenerationGraph"`）。

#### 只读检查：非致命、结构化、按 channel 隔离

当轨道 `extras.seam` 为 `Some(track_seam)` 时，`inspect_pins` / `inspect_pins_at` 正常情况都返回 `Ok(PinCheckReport)`（未绑定接缝
`seam=None` 走完全未改动的 `inspect_default_pins`），绝不回退到默认 `phonology_digest` 或默认 `host.phonemes` 评估显式来源 pin：

- **候选 schema 单独获取**：只调 `host.seam_schema_for(track_id, track.extras.generation_graph)`，不跑全有或全无的 `resolve_routes`。
  拿不到候选 schema（缺回调、返回 `None`）时返回 `Ok(report)`：全部 pin `NeedsReview` + `PinIssueReason::SeamSchemaUnavailable(msg)`，
  `track_passed=false`、无 lowering。
- **单 channel 判定**：用 `seam::check_compatibility(track_seam, &schema)` 一次取得完整非短路 `all_issues`，再用共享纯函数
  对每个 channel 判定（`inspect_pins` 与 `upsert_pins` 共用同一私有判定函数，口径一致；外部纯查询可调公开函数
  `parhelion_app::resolve_seam_channel_source(track_seam, &schema, channel)`，内部同样先算 `check_compatibility`，
  `Ok(source)` 只表示该 channel 路由与槽契约兼容并给出来源命名空间，不代表每笔 pin 都 `Effective`）：
  * **未声明 / 未接线**：channel 不在 `track_seam.channels` 中或没有对应 route -> `PinIssueReason::SeamChannelUnrouted(channel)`，
    pin 非生效（`NeedsReview`），不进 probe/adjudicate/lowering（即使全局 schema 失配也优先按此报未声明渠道）。
  * **全局阻断 issue（仅阻断已声明的受管 pin）**：`SchemaIdMismatch`、`SchemaVersionMismatch`、`EmptyTrackSchemaId`、
    `EmptySchemaId`、以及槽名为空导致无法安全按名定位槽位的 `EmptySlotName` -> 受管 pin 非生效，原因 `PinIssueReason::SeamIncompatible(issues)`。
  * **局部 channel / route / slot 阻断 issue**：channel 自身的 `EmptyChannelId`、`DuplicateChannel`、`ChannelValueSchemaEmpty`、
    `DuplicateRouteChannel`、`UnknownRouteChannel`、`ValueSchemaMismatch`，其路由目标槽的 `UnknownTargetSlot`、
    `DuplicateRouteTarget`，以及目标槽名的 `DuplicateSlot(name)` / `SlotValueSchemaEmpty(name)` -> 只把**受影响 channel** 的 pin 标
    非生效 `SeamIncompatible(与该 channel 或目标槽相关的 SeamIssue 列表)`（全局 issue 也会一并列入该受管 channel 的列表，保持 `all_issues` 顺序）。
  * **健康路由不受影响**：其他路由与槽位契约兼容的 channel 照常解析来源并运行来源分组 digest/probe、`adjudicate_one_with_channels`、
    `expressible_on_channel` 与组内 `checked_probe_with_channels` lowering，可继续为 `Effective`。失配 pin 的显式来源不会查询
    `source_phonology`、不运行来源 probe，也不调用 `host.digest`/`host.phonemes`。
  * **`MissingRequiredSlot(slot)`**：不直接阻断任何已有路由上的 pin（健康 pin 仍 `Effective` 且有 lowering），但会使 `track_passed=false`。
- **`track_passed` 公式**：`all_issues.is_empty() && strict_passed && 全部 pin local_ok`。即只要 `check_compatibility` 还有任何未消除的
  `SeamIssue`（含 `MissingRequiredSlot` 或未连累到某 pin 的槽定义问题），或整轨 strict/逐 pin 检查未全过，`track_passed` 就为 `false`；
  各 `pin.status` 与各 lowering 桶只反映该 pin 自身的有效性。`PinIssueReason::SeamIncompatible` 属于非 `is_out_of_range` 原因，对应状态为 `NeedsReview`。
- **来源分组与 `source` 规则**（对判定兼容的 pin）：`resolve_probe_source` 给出 `Option<String>` 命名空间；`source = None` 用
  `host.phonology_digest` 与原 `host.phonemes`，`source = Some(s)` 用内核 `resolve_phonology_digest` 结合 `source_phonology` 表（外层
  `None` 缺键/缺回调报未知来源 `PinIssueReason::UnknownSeamSource(s)`、绝不回退默认 digest；`Some(None)` 是显式无 digest，按内核规则处理）
  和 `source_phonemes(track_id, track.extras.generation_graph, s, notes)`（缺回调/不支持时为 `unsupported`，不调默认 `phonemes`；
  `source_phonology` 同样按 `(track_id, track.extras.generation_graph, s)` 调用）。probe 只用于可表达性与模型错误归因，
  **pin 底料只含解析后的 `phonology_digest`**。兼容 pin 之间同样按来源隔离 probe/模型失败，同一 channel 只属于一个来源组，`lowered_curve` 等访问器照常工作。
- **历史快照**：`inspect_pins_at(pin, ...)` 用历史 `workspace` 中当时的 `track.extras.seam` 与 `track.extras.generation_graph` 解析 schema，
  并把该历史 `generation_graph` 作为 `graph_ref` 传给来源 digest 与 probe 回调，因此历史节点的来源节点映射、词表 probe 与 digest
  都对应历史图 revision（不串当前图 revision），历史失配节点也返回 `Ok` 结构化报告、不 panic、不移动或污染当前快照。

#### 写入与重适配在失配下的行为

- **`upsert_pins` / `upsert_pin`**：目标 channel 未声明、未接线、局部路由/槽位不兼容或遇全局 id/version/schema_id 失配时，在 `submit`
  之前返回 `Err(AppError::Rejected(具体原因))`——0 条历史边、`history_pin` 与 track patches 不变；同一批次只要混入一个失配/未接线
  channel，整批原子失败不落边。若仅**其他无关 channel** 的 route 局部失配而本次目标 channel 自身兼容（且其来源 digest/probe 齐备），
  允许对该兼容 channel 正常挂载并落 1 条边（`MissingRequiredSlot` 也不阻断兼容 channel 的新挂载）。
- **`preview_repatch` / `apply_repatch`**：候选 schema 本身取不到，或**所选目标 pin** 中有 channel 未接线/局部路由不兼容/全局 schema
  失配时，返回 `Err(AppError::Rejected(具体原因))`，0 条历史边、所有原 pin 与 `base_digest` 原样保留（不会把接缝失配伪装成
  `BaseChanged` 降级原因，也不会拿默认来源错签）。只选中健康目标 pin 时，它们按各自身份来源 `phonology_digest` 用
  `plan_repatch_one_by_channel` 规划并合并成一次原子 `RepatchPatches` 提交（label `"Repatch"`/`"repatch"`）；计划本身全降级仍
  `changed=false` 零边，一次 `undo` 回退整批。健康目标 pin 若来源 digest 键未知仍显式 `Err` 拒绝，绝不拿默认 digest 错签。

#### 持久恢复与图声明

- **持久恢复与宿主 JSON v6 编解码严格度**：`TrackSeam` 存于 `SvsExtras.seam`，随 `archive()` / `SessionArchive`（以及宿主工程 JSON v6 的 `SvsExtras` 编解码）持久化；
  `SvsSession::from_archive` 不需要 `PinHost`，不重签、不调用声库或 probe，恢复后传入含接缝端口的 `PinHost` 即得到一致检查。
  宿主工程 JSON v6（`editor-core/src/project/history.rs`）对 `SvsExtras` 手写编解码：编码端**总是显式写出 `"seam"` 键**（`None` 写 `null`）；
  解码端仅在 `"seam"` 键缺失时按 `None` 处理（兼容加入该键之前保存的旧 v6 档），键存在时仍按 `Option<TrackSeam>` 严格解码（类型错误如 `123` 拒绝），
  `unimplemented`/`generation_graph` 仍严格必需、未知字段仍 `finish` 拒绝，因此轨道 `extras` 与 `PutTrackExtras` 命令里的 `extras` 均适用此规则。
  顶层 `version != 6` 仍由 `decode_project` 拒绝，顶层未知字段仍由 `ProjectHistory` `deny_unknown_fields` 拒绝；pin 载荷与 `base_digest` 原样恢复、不迁移不重签，解码全程不调用 `PinHost`。
  **向量回放编解码（根 `tests/common` 与 `tests/`）保持严格不变**，NeumeCore 向量中的 `"seam"` 键仍必需。
- **编辑器图声明与 schema 解析**：`DagSpec.seam` 声明图的 `GraphBoundarySpec`（serde 镜像，`None` 时 JSON 不含该键，Chimera 默认 6 节点
  模板 `ChimeraAdapter::dag_spec()` 不声明 seam）；宿主经 `Edit::Seam` 或图模板 revision 持久化到 `GraphArchive`。`GraphBoundarySpec` 的 `delivery`/`sources` 只在宿主图 JSON 中持久化，`to_kernel()` 时忽略（内核 `SeamSchema` 不含这两项），从内核镜像重建时 `delivery: None`、`sources: []`。
  `SessionController::seam_schema_for_ref` 按快照 `generation_graph`（`None` 时同 `graph_for` 解析到轨道档案 revision 0）解析 schema。

#### 图槽位 `delivery` 与内置手调交付（宿主图扩展 + 端口干预 overlay）

干涉数据（pin）与执行图分离：pin 只存在内核历史里，`ChimeraAdapter::dag_spec()` 不含专用手调节点，手调经端口干预
（`PortIntervention`）叠加到目标**生产者输出端口**，下游节点沿普通 `DagEdge` 读到干预后的端口值且不感知 pin。`PortRef`/`Bindings`
直接复用 `crates/editing/src/editing/check_engine.rs` 的类型（Lean `CheckEngine` 已定义的端口干预绑定形状；`PortRef` 新增纯 `Ord/PartialOrd` 派生）。
交付只消费 `inspect_pins` 判定为 `Effective` 的 lowering 桶（部分存活、健康 pin 不连坐），不使用 `run_check_with` 的整批一票否决分支。

- **`delivery` JSON 形状与内核边界**：宿主镜像 `SeamInputSlotSpec` 增加可选字段
  `#[serde(default, skip_serializing_if = "Option::is_none")] delivery: Option<SeamDeliverySpec>`；`delivery` 是
  `{ "kind": "pitch_offsets" | "score_pitches" | "duration_overrides", "node": "<目标节点 id>", "port": "<目标输出端口名>" }`
  （`kind` 为 snake_case，`SeamDeliverySpec` `deny_unknown_fields`，不再接受 `"stage"` 字段），无 `delivery` 时 JSON 不含该键。它是编辑器图 revision 上的纯数据扩展，
  `to_kernel()` 忽略它（不进入内核 `SeamInputSlot`），`from_kernel()` 恒填 `delivery: None`（持久化真身是 `GraphBoundarySpec` serde 本身）。
- **`DagSpec` 校验规则**（`DagSpec::validate` / `topological_order` 执行，`validate`、`instantiate`、`compile`、`GraphInstance::commit`
  与 `edit_graph` 共用该路径）：在内核 `validate_schema` 之外逐槽检查 `slot.delivery`：
  1. `delivery.node` 必须存在于 `DagSpec.stages`，且 `delivery.port` 存在于该节点的 `outputs`，其 `port_type` 等于 `delivery.kind.expected_port_type()`；
     不限定目标节点的 `id` 或 `kind`（可以是任意节点上的兼容输出端口）；
  2. `slot.value_schema` 必须等于 `delivery.kind.expected_value_schema()`（由 `PinPayload` 空 Vec 构造后 `.schema()` 得出，非手抄字符串）。

  三种内置 `delivery.kind` 的固定对应关系：

  | `kind`（JSON） | `expected_channel()` | `expected_port_type()` | `expected_value_schema()` |
  | --- | --- | --- | --- |
  | `pitch_offsets` | `pitch_offset`（`pin_channel::PITCH_OFFSET`） | `PitchCurve` | `PinPayload::PitchOffsetV2(vec![]).schema()` |
  | `score_pitches` | `pitch`（`pin_channel::PITCH`） | `PitchCurve` | `PinPayload::ScorePitchV2(vec![]).schema()` |
  | `duration_overrides` | `duration`（`pin_channel::DURATION`） | `DurationPlan` | `PinPayload::PhonemeDurationV2(vec![]).schema()` |

- **交付投影 `Effective` ≠ 送入图**：`editor-core` 纯函数
  `project_seam_delivery(track_seam, seam_spec, check) -> SeamDeliveryProjection` 对 `track_seam.channels` 每个 channel 先用共享的
  `resolve_seam_channel_source(track_seam, &seam_spec.to_kernel(), channel)` 判路由兼容（不兼容或缺声明/缺接线 -> `Incompatible`），
  兼容则看目标槽 `delivery`：无 `delivery` 为 `NoDeliveryTarget`（pin 内核可能仍 `Effective`、lowering 桶非空，但不注入图）；
  有 `delivery` 且 `delivery.kind.expected_channel() == channel` 为 `Delivered` 并复制对应 `check.lowered_*` 桶；其余错配（如自定义 channel
  配内置 delivery）为 `Incompatible` 不注入。结果 `SeamDeliveryProjection` 含三个桶字段、`deliveries`（`Bindings`：`Vec<(PortRef, SeamDeliveryKind)>`，
  目标输出端口绑定）与逐渠道状态表 `channels: BTreeMap<String, SeamChannelDelivery>`。自定义曲线 `ValuePoints` 桶不由此投影消费。
- **执行 overlay（`RenderJob.port_deliveries` → `Plan`）**：`EditorApp::build_track_jobs` 在非 `base_only` 且 `tr.seam == Some(_)` 时用
  `project_seam_delivery` 的三桶与 `deliveries` 替换 `job` 的手调字段并设 `job.port_deliveries = Some(projection.deliveries)`；轨道绑了
  `TrackSeam` 但图无 `seam` 时置空桶且 `port_deliveries = Some(vec![])`（绝不 fallback 注入默认手调）；`tr.seam == None` 时保持 `job_for_track`
  原行为且 `port_deliveries = None`（由 `build_pin_port_interventions` 默认投递到 `(pitch_stage, base)` / `(duration_predict, raw)` 已存在端口）。
  `run_pipeline` 调 `DagSpec::compile_intervened` 把 `PortIntervention::Merge` 作用到目标输出端口：`Plan` 先按普通图计算/缓存原始
  `inner_outputs`，再叠加 `Override`（短路、不跑 inner）或 `Merge`（合并闭包把外部手调数据合并进 inner）得到生效 `outputs` 并供下游入边消费。
  `Cache::Entry` 同时保存 `inner_outputs`、`outputs` 与 `intervention_key`：同 key 全图命中缓存；merge key 变化只重跑 merge 和受影响的下游节点，
  不重跑内部基底预测器。Chimera 默认图为 6 节点（无 `pitch_pins`/`duration_pins` 节点），`duration_predict.raw` 直接输出 `DurationPlan`（恒等
  `Timing`），`Controls` 只剩 `Body`/`Engine` 默认上下文（不含手调桶）；`seam_dag_spec` 默认把 `pitch_offset_in`/`score_pitch_in` 的 `delivery`
  指向 `pitch_stage.base`（同端口多路 pitch 桶先合并为一个 `PitchIntervention` 一次应用）、`duration_in` 指向 `duration_predict.raw`，
  槽 `source` 均为 `None` 先用轨道默认 phonology。UI 探针与手调解耦：`Execution.port_outputs` 和 `PipelineOutput.port_outputs` 提供本次参与计算的
  端口生效产物表，或调用 `DagSpec::evaluate_port((node, port), ...)` 只编译求值目标端口子图取产物（均在 `editor-core` 纯数据层、零 egui、不进 History）。
- **投影缓存与打开工程顺序**：编辑器 `score_cache_key` 为 `(history_pin, track_id, (generation_graph, 当前解析的 Option<GraphBoundarySpec>))`，
  即使历史 pin 与图引用不变但宿主替换了图档案内容导致解析出的 `seam` 声明变化也会重算 `check_cache`；重算时同时清空
  `curve_cache_key` 与 `receipt_key` 使 `curves`/`token_dur_map` 与 `receipt_plan` 同步刷新。`preview_check` 的 key 也纳入预览快照中该轨的
  `(generation_graph, seam_spec)`，`view_check_report` 同样校验该 key。`load_project_now` 经 `install_project_with_graphs` 在
  `refresh_caches()` 之前装入 `loaded.graphs` 与 `loaded.generated`，避免先按空图档案算缓存后补图；不产生额外历史边。

#### 来源绑定表 `sources`、`mandarin_overlay` 词表参数与 `graph_ref` 解析

- **`SeamSourceSpec` 与 `GraphBoundarySpec.sources`**（宿主图声明扩展，不进内核）：
  `sources: Vec<SeamSourceSpec>` 条目为 `{ "name": "<逻辑来源名>", "node": "<stage id>", "port": "<输出端口>" }`
  （`#[serde(default, skip_serializing_if = "Vec::is_empty")]`，空列表时 JSON 不含 `"sources"` 键，`deny_unknown_fields`）。
  `to_kernel()` 忽略 `sources`（内核 `SeamSchema` 仍只看 `slot.source` 字符串）；`from_kernel()` 设 `sources: Vec::new()`。
  - **`DagSpec` 结构校验**（与 seam 其他校验同在 `topological_order` 路径，`validate`/`instantiate`/`commit`/`compile` 一致拒绝）：
    每条 `name` 非空且不重复；`node` 是图中存在的 stage id；`port` 是该节点 `outputs` 中存在的输出端口且
    `port_type == PortType::Phonemes`。不要求 `slot.source = Some(s)` 必须在 `sources` 中有条目（允许纯契约/探索 fixture）。
  - **来源解析优先级**（编辑器宿主 `controller::graphs` 纯函数 `resolve_seam_source_node_in` / `source_phonology_in` / `source_probe_in`，
    均接收 `graphs: &TrackGraphs` 与 `(track_id, reference, logical_source)`）：
    1. 按与 `resolve_seam_spec_in` 相同的规则解析 `GraphInstance`（按传入 `reference`，`None` 解析到轨道档案 revision 0），
       要求 `spec.seam` 为 `Some`；若 `seam_spec.sources` 有 `name == logical_source` 的条目，严格按该条目找 `entry.node` 并确认
       `outputs` 含 `entry.port`（`Phonemes` 类型）；`sources` 无该条目时，回退找 `node.id == logical_source` 且
       `kind == "chimera.phonemize"` 的节点及其 `"phones"` 输出端口。
    2. 最终节点必须 `kind == "chimera.phonemize"`，否则视为未支持来源返回 `None`（不回退其他节点类型）。
    3. 解析成功时 `source_phonology_in` 返回 `Some(Some(phonology_digest_for_node(node)?))`；解析失败/非 phonemize 节点返回外层
       `None`（内核检查报 `UnknownSeamSource`）。`source_probe_in` 对成功节点调 `probe_notes_for_phonemize_node`（输入全量 `notes`，
       保留健康音符部分成功结果），解析失败返回 `TrackPhonemeProbe::unsupported`（`model_errors` 非空、不调默认 `phonemes`）。
- **`mandarin_overlay` 节点参数与节点级词表**：
  - `chimera.phonemize` 的 `params` 白名单仅新增可选 `"mandarin_overlay"`，值必须是 `ExtraValue::Text`（允许空串），其余参数仍拒绝，
    `edit_graph` / `Edit::Parameter` 经 `validate_node_params` 同样放行 `Text`。
  - 有效词表（`mandarin_lexicon_for_node`）：有 `mandarin_overlay` 参数时 = `mandarin_full.tsv` + `mandarin_builtin.tsv` + 该参数 TSV
    （**不再叠环境 `CHIMERA_MANDARIN_DICT` 词典**），经 `mandarin_lexicon_for_overlay` 按 overlay 内容哈希
    `tagged_sha256("parhelion.mandarin-overlay.v1", ...)` 缓存在进程级容量上限 32 的 `BTreeMap` 中（同文本同 `Arc`）；无参数节点直接
    复用 `load_mandarin_lexicon()`（full + builtin + 环境 `dictionary()`，进程 `OnceLock` 零重建）。
  - **DAG G2P Stage 与来源 probe 共用词表**：`chimera_stages` 的 `Operator::run` `phonemize` 分支与 `probe_notes_for_phonemize_node`
    都通过 `g2p_track_with_lexicon(notes, &lexicon)` 解析音节（`g2p_track` 保留签名委托给它），probe 用共享
    `track_probe_from_g2p` 转换 `by_note`/`failed_notes`/`model_errors`（probe 不裁剪 `clipped` 且保留部分成功；Stage 遇 `model_errors`
    仍整步 `Err`）。`probe_notes_for_phonemize_node` 先核对 `node.dependency == expected_phonemize_identity(node)`（与下述 `verified_identity_for` 同源），不一致返回 `unsupported`。
  - **节点级执行身份 `verified_identity_for` 与 dependency 派生同步**：`Stage` trait 新增默认方法
    `verified_identity_for(&self, _node: &StageNodeSpec) -> Result<Identity, String>`（默认委托 `verified_identity()`，旧实现不变）；
    `DagSpec::compile` 与 `Plan` 执行前二次核验都调用它，再经 `Identity::verify(node)` 与 `node.dependency` 比对。
    `Operator` 对 `chimera.phonemize` 重写该方法返回 `expected_phonemize_identity(node)`：`installed("chimera.phonemize")` 的
    `resources["mandarin-overlay"]` 替换为 `mandarin_overlay_for_node(node)` 有效文本哈希（`tagged_sha256("parhelion.mandarin-overlay.v1", ...)`）——
    与 `phonology_digest_for_node` 使用同一个 overlay 文本源，与实际加载词表严格一致；无参默认节点结果与 `installed` 完全相等。
    `GraphInstance::commit` 在 `Edit::apply` 之后、`validate` 之前对声明了 `mandarin_overlay` 参数或被本次 `Edit::Parameter` 改词表的节点调
    `sync_node_resources` 同步 `node.dependency` 的 `mandarin-overlay` 字段（保留显式 dependency 版本与其它资源；`Edit::Parameter` 增删改参数均覆盖），
    `select_installed` 也调它；因此 `GraphArchive::append` 与 `ChangeSet::replay` 自动一致。无参节点上的显式 `dependency` 锁定不在 commit 中被自动改写，
    加载/实例化（`instantiate`/`SavedGraph::restore` 的 rev0 模板）不做自动修复，篡改依赖哈希仍会在 `compile` 被拒绝。
  - **窄化音系摘要 `phonology_digest_for_node`**：对 `chimera.phonemize` 节点按有效 overlay 文本算
    `mandarin_phonology_digest_for_overlay` = `phonology_digest_of(full_hash, builtin_hash, tagged_sha256("parhelion.mandarin-overlay.v1", overlay), CHIMERA_G2P_VERSION)`，
    由 `Result<String, String>` 显式报错（非 `chimera.phonemize` 或 `dictionary()` 读取失败/非法参数返回 `Err`）。不含
    `builtin-executable` 哈希、不含节点 id——同一份词表内容无论哪个节点跑都得到同一 digest；无参数默认节点的 digest 等于
    `dependencies::phonology_digest()`。
- **历史 `graph_ref` 传递链**：`PinHost` 的来源回调收到 `(track_id, graph_ref, source_slot[, notes])` 中的 `graph_ref` 来自被检查工作区
  的 `track.extras.generation_graph`（`SeamSourceEnv` 在 `inspect_seam_pins` / `upsert_pins` / `prepare_repatch_plan` 均填该值）。
  编辑器 `Editor::pin_host` 的 `SeamHostPorts` 只缓存最新 `track_graphs` 快照（每次 `pin_host()` 刷新），`source_ph` / `source_probe`
  闭包按**传入的 `graph_ref`** 在对应图 revision 中解析来源节点——因此同一逻辑来源在不同图 revision 映射不同节点或不同 `mandarin_overlay`
  词表时，当前快照 `inspect_pins` 与历史 `inspect_pins_at` 各自使用对应 revision 的来源节点词表 probe 和 digest，互不串源。

## 历史视图与游标语义

- `undo`/`redo` 复用内核 `History` 的 `cursor` 扫掠规则（数值 `cursor ± 1`），语义以
  NeumeCore `History` 向量为准。UI 的「撤销/重做」按钮直接调用这一对窄方法。
- `history_nodes` 返回节点 `pin`（`HistoryPin`）、`parent`、中文/原始标签映射用原始 `label`
  与 checkpoint 标记；`snapshot_at(pin)` 只读物化任意节点快照且不移动游标；`jump_to`
  把当前游标移动到指定节点（不新增历史边）。
- 只读预览用 `snapshot_at` 取得快照（demo UI 将所选预览节点保存在自身 `preview_node` 状态中，
  该字段不是 `SvsSession` 方法）；真正写入必须针对当前游标，不能在旧快照上直接写入。
- 宿主持久化使用 `archive() -> SessionArchive` 和 `SvsSession::from_archive`；档案包含
  保留窗口内的全部节点、父边、已解析命令、checkpoint、游标及窗口参数。恢复逐分支验证
  工作区和重放一致性，失败不发布会话；不需要 `PinHost`，不调用声库、不重签或丢弃手调。
  档案是面向宿主编解码器的纯数据端口，不用于 UI 构造编辑命令；继续编辑仍走窄用例。
  既有 History 压缩规则不变，已淘汰的窗口外节点不在档案中。

## 尚未在纯应用层提供的能力

- 工程文件格式读写与版本迁移属于宿主适配（demo 的 JSON v6 在
  `demos/editor/crates/editor-core/src/project/mod.rs`，完整历史编解码在
  `demos/editor/crates/editor-core/src/project/history.rs`，可选生成归档在同目录 `generated.rs`；
  v6 还锁定默认图及节点依赖，未发布旧格式不做迁移；`SvsExtras.seam` 宿主旧档缺键按 `None` 宽容读取，编码总是显式写出）；`parhelion-app` 不读写文件系统，也不依赖 JSON。
- 音频合成、声卡播放、Chimera 模型调用与 UI 均不属于 `parhelion-app`；demo 通过显式端口与
  独立宿主 crate 组合这些能力。
