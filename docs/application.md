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
- `set_generation_graph(expected, track_id, target)` 设置或清除指定人声轨绑定的 `(graph_id, revision)`，走普通历史边；图内容与资源由宿主管理；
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
  - `source_phonology: Option<&dyn Fn(&str) -> Option<Option<String>>>`：参数为逻辑来源槽名 `s`，模拟关联表
    `lookup`：外层 `None` 表示来源表无 `s` 键（对应内核 `SeamError::UnknownSource`）；`Some(inner)` 表示键存在，
    `inner` 是该来源的 `Option<String>` digest（`Some(None)` 表示显式无 digest，**不**触发默认 digest）。
  - `source_phonemes: Option<&dyn Fn(&str, &str, &[NoteView]) -> TrackPhonemeProbe>`：参数为
    `(track_id, source_slot, notes)` 的来源专属音素 probe。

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

当轨道 `extras.seam` 为 `Some(track_seam)` 时，pin 的 `phonology_digest` 与 probe 由该接缝的路由决定，而不是轨道默认端口：

- **schema 解析**：宿主 `seam_schema_for(track_id, track.extras.generation_graph)` 给出候选 `SeamSchema`，必须满足
  内核 `resolve_routes(track_seam, &schema)`（含 `check_compatibility`）。缺 `seam_schema_for`、返回 `None` 或兼容性
  校验失败时绝不回退轨道默认 `phonology_digest`/`phonemes`：`upsert_pins` / `preview_repatch` / `apply_repatch`
  返回 `Err(AppError::Rejected(_))` 且不落历史边；只读 `inspect_pins` 返回 `Ok(report)`，把 pin 标为非生效
  （`NeedsReview`，原因 `PinIssueReason::SeamSchemaUnavailable(msg)`），`track_passed == false`。
- **逐 channel 来源**：`seam::resolve_probe_source` 给出通道解析后的 `Option<String>`（`None` 为槽位 `source` 为 `None`
  的默认来源命名空间）。`source = None` 组用 `host.phonology_digest` 与原 `host.phonemes` probe；`source = Some(s)`
  组的有效 digest 由内核 `resolve_phonology_digest` 结合 `source_phonology` 表求得——缺键、缺回调或显式键值为
  `Some(None)` 时严格区分：前两者报未知来源、绝不 fallback 到默认 digest（`None` digest 在声库摘要非空时会按内核规则触发
  `MissingPhonologyDigest`）。显式来源 probe 调 `source_phonemes`；缺回调或 probe 内部不支持时得到 `TrackPhonemeProbe::unsupported`，
  不调用默认 `host.phonemes`。probe 只用于可表达性检查与模型错误归因，**pin 底料只含解析后的 `phonology_digest`，不含物化 probe 结果**。
- **来源隔离**：`inspect_pins` 把存活 pin 按来源命名空间 `Option<String>` 分组（`channel -> source` 是确定映射），每个来源
  只跑一次该来源 probe，并分别按本组 digest 调 `adjudicate_one_with_channels` / `expressible_on_channel` 与组内准入子集的
  `checked_probe_with_channels` lowering。因此来源 A 的坏音符或 `model_errors` 不会把来源 B 健康 pin 打成非生效（来源 B pin 仍
  `Effective` 且有 lowering），但 `track_passed` 如实为 `false`，`issues` 汇总各组模型错误。最终 `pins` 保持轨道 patch 顺序，
  lowering 桶合并（同一 channel 只属于一个来源组，`lowered_curve` 等访问器照常工作）。
- **未声明/未接线通道与未知来源**：pin 的 channel 不在 `track_seam.channels` 或未在 `routes` 中接线时，不悄悄按默认来源生效：
  `inspect_pins` 标为非生效并给 `PinIssueReason::SeamChannelUnrouted(channel)`；`upsert_pins`/`repatch` 返回 `AppError::Rejected`。
  `source = Some(s)` 来源键未知或 `source_phonology` 回调缺失时，`inspect_pins` 给 `PinIssueReason::UnknownSeamSource(s)`，
  写入入口一律 `AppError::Rejected` 且在 `submit` 前失败（保证挂载签名与随后 `inspect_pins` 观察到的 digest 一致）。
- **历史快照**：`inspect_pins_at(pin, track_id, host)` 用 `pin` 对应历史 `workspace` 中该轨当时的 `track.extras.seam` 与
  `track.extras.generation_graph` 调用 `seam_schema_for`，因此切到新图后检查旧节点仍按旧图 revision 的 `SeamSchema` 裁决。
- **重适配**：`preview_repatch` / `apply_repatch` 支持多来源轨道——按各 pin 解析出的来源分组（probe 在单次调用内按来源复用），
  用 `plan_repatch_one_by_channel` 以本来源 `phonology_digest` 规划，再把各组 `RepatchPlan` 合并成一次原子 `RepatchPatches` 提交
  （label `"repatch"`，全降级仍零边、一次 `undo` 整体回退）。任何目标 pin 的来源无法解析或来源未知时在提交前返回 `Err`，绝不拿默认 digest 错签。
- **持久恢复**：`TrackSeam` 存于 `SvsExtras.seam`，随 `archive()` / `SessionArchive`（以及宿主工程 JSON 的 `SvsExtras` 编解码）持久化；
  `SvsSession::from_archive` 不需要 `PinHost`，不重签、不调用声库或 probe，恢复后传入含接缝端口的 `PinHost` 即得到一致检查。
- **编辑器宿主**：`DagSpec.seam` 声明图的 `SeamSchemaSpec`（serde 镜像，`None` 时 JSON 不含该键，Chimera 默认 8 节点模板不声明 seam）；
  宿主经 `Edit::Seam` 或图模板 revision 持久化到 `GraphArchive`。`SessionController::seam_schema_for_ref` 按快照 `generation_graph`
  （`None` 时同 `graph_for` 解析到轨道档案 revision 0）解析 schema；`SessionController::bind_track_seam` 在目标图声明了 `DagSpec.seam`
  时先用 `check_compatibility` 预检（失败 `AppError::Rejected` 不落边，图档案 revision 只追加不篡改），再调 `session.bind_track_seam`。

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
  v6 还锁定默认图及节点依赖，未发布旧格式不做迁移）；`parhelion-app` 不读写文件系统，也不依赖 JSON。
- 音频合成、声卡播放、Chimera 模型调用与 UI 均不属于 `parhelion-app`；demo 通过显式端口与
  独立宿主 crate 组合这些能力。
