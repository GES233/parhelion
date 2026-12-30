# P3 施工文档：曲线通道与手调 UI 泛化

> 面向在新会话中接手施工的 agent。本文自包含，不依赖写文档时的会话记忆。
> 行号基于 Parhelion 提交 `1b8b8dc`（分支 `refactor/curve-channel-registry`）快照；编辑代码后以符号名为准，若行号漂移用 Grep 定位。

## 0. 一句话任务

把 Parhelion 的手调（pin）应用层视图与桌面编辑器 UI 从写死的 `pitch` / `pitch_offset` / `duration` 泛化为**按通道注册表驱动的通用曲线系统**：引擎声明自己消费哪些曲线通道与元数据，UI 按注册表生成泳道和编辑交互，未接入当前引擎的通道仍可正常编辑、检查、冲突对账、撤销与存档，不静默丢弃、不伪造试听效果。

### 已拍板的设计原则（不要再推翻）

1. **内核不认识具体曲线语义**：内核只负责底料 schema、点载荷、检查、lowering、冲突重适配。`energy`、`breath`、情绪类参数不在内核预置。
2. **引擎决定是否需要某条曲线**：引擎适配器声明消费哪些通道、栅格化后落到哪里（现有 DAG 端口，或 `RenderRequest.extra_inputs` 这类控制输入口，参考 `adapter/chimera.rs:36` 对 `EXTRA_VOICE_BODY` 的消费方式）。以后出现情绪/张力类参数时按同一模具再加，不提前造抽象框架。
3. **通道命名带作用域**：内置通用通道沿用 `"pitch"`、`"pitch_offset"`、`"duration"`；引擎专属或宿主自定义通道采用 `"<来源>/<名称>"`（如 `"chimera/..."`、`"demo/detune"`），避免不同引擎各自定义 `"emotion"` 但底料/量纲不同而撞名。通道 id 精确字符串匹配，不做大小写折叠。
4. **曲线不直接改合成器 DSP，栅格化后介入原有管线**：`LoweredPayload::ValuePoints` 已经是 `(tick, Coord)` 点列；栅格化只是「tick → 秒/帧坐标 + 插值（PCHIP/线性）→ 逐帧 `f32`」。demo 的 `audio/curve.rs:155` `pchip_eval` 可直接复用。
5. **未接入模型输入口的通道如实展示**：内核 `PinStatus::Effective` 只表示进入内核 lowering 生效投影，**不等于已被模型消费**。UI 对当前引擎未声明消费的自定义通道额外标注「当前引擎不消费（手调保留）」，不改 `PinStatus` 枚举本身。

### 非目标

- 不修改 NeumeCore（Lean）仓库，不修改 `conformance/vectors/neumecore.json` 的期望或条数。
- 不改 Chimera 物理建模声码器内部参数或重写 928 行 `ui/roll/duration.rs` 的音素时长泳道。
- 不改 `PinKind` 枚举变体，不改 `StageNodeSpec.supported_pins` 的 serde 表示，不改工程 JSON `version = 6` 的版本号。
- 不为「演示效果」在 UI 里伪造一个不影响 PCM 的能量滑块并声称改变了声音。

---

## 1. 当前基线与验收命令

### 起点

- 上游 NeumeCore：`809a3e7`（已推送到 `origin/main`），721 条向量（含 `CurveChannel` 26 条 op）。
- Parhelion：分支 `refactor/curve-channel-registry`（无 git 远端，只本地提交落盘），已包含：
  - `5e80b61`：P0（内核曲线通道注册表、`OutputStageSpec`/`ModelStage`、buckets、`String` 通道）与 P1（`parhelion-app` 内部适配 buckets，`PinCheckReport` 对 UI 保持旧 API，721 向量已全过）。
  - `1b8b8dc`：`demos/editor/src/project/history.rs` 去掉 `OutputChannel` 枚举宏，复用 `String` 的 `Json` 实现（`channel` 编码为 `"pitch"` 等字符串），编辑器已能编译、72 项测试全过。

### 环境注意（Windows 本机实测）

- `cargo` 是 Scoop shim 非 rustup proxy，所有命令写 `rustup run 1.91.0 cargo ...`。
- 常规测试加 `--offline`；`demos/editor` 是独立 Cargo workspace，命令必须加 `--locked`（防止改动 `demos/editor/Cargo.lock`）。
- `AGENTS.md` 部分是混合换行（CRLF/LF），编辑时用精确字符串匹配，不要全文件改写换行。
- **沙箱写权限**：刚编译的 `parhelion-studio.exe` 写工作区外的 `%TEMP%` 会被系统拒绝（os error 5），但工作区内正常。所有 `--gallery` / `--out-dir` 目录必须**先在 bash 里 `mkdir -p` 预建在 `demos/editor/target/captures/...` 下**。
- 分镜自检必须用最新时间轴 `target/captures/hero_build_v5/hero_timeline.json`（旧 `hero_build/` 缺 `marks` 键会在 `hero.rs:543` panic）。

### 基线验收口径（施工前后都必须全绿）

根 workspace（cwd = `D:/CodeRepo/Qy/parhelion`）：

```bash
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

基线数字：**721/721** 向量；**178** 项 Rust 单元测试（内核 157、宿主 8、应用 13）；**16** 项应用集成测试；`vertical_slice` 2/2。

编辑器 workspace（cwd = `D:/CodeRepo/Qy/parhelion/demos/editor`）：

```bash
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --locked --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --locked --offline -- -D warnings
rustup run 1.91.0 cargo check --workspace --no-default-features --locked --offline
```

基线数字：编辑器 `parhelion-studio` **72** 项测试、`graph_canvas_core` **2** 项布局测试。`cargo test --workspace` 单命令跑完即可（debug 下单测里 Chimera 合成较慢，约 70 秒属正常）。

---

## 2. 施工前必读的内核事实与陷阱（已逐行核实）

### 2.1 `PinPayload` 仍是封闭枚举，载荷载体用 `PitchOffsetV2`

`crates/svs/src/pin_lifecycle.rs:130`：

```rust
pub enum PinPayload {
    ScorePitchV2(Vec<(BigInt, Pitch)>),
    PitchOffsetV2(Vec<(BigInt, Coord)>),
    PitchCurveV2(Vec<CurvePointV2>),
    PhonemeDurationV2(Vec<SegmentDuration>),
    ModelOutputV1 { channel: OutputChannel, payload: OutputPayload, feature: Option<Box<(OutputBase, Coord)>> },
}
```

`SvsCurveSpec`（`pin_lifecycle.rs:387`）的 `matches`、`describe`、`expressible`、`lower` 等回调都直接吃 `PinPayload`，并没有 `TaggedCurve` 变体（`TaggedCurve` 只在 `Generic/Curve.lean` 与 Parhelion 的 Generic `instances/scalar_curve.rs` 层使用，不在 SVS `PinPayload` 里）。

**P3 规定**：SVS 自定义标量曲线通道统一用 `PinPayload::PitchOffsetV2(Vec<(BigInt, Coord)>)` 作为 `(字内偏移 tick, 精确 Coord 值)` 载荷载体，`pin.channel` 写自定义通道名，`spec.lower` 返回 `LoweredPayload::ValuePoints(channel_id, values)`。同一 `PitchOffsetV2` 载荷放在不同 `channel` 上就是不同手调（`EditPatch.channel` 是独立字段，`upsert_pins` 槽位去重键也是 `(track_id, note_id, channel)`，`pins.rs:1023`）。

### 2.2 大坑：`find_for_payload` 按载荷猜 spec 会撞车，必须按 channel 解析

`SvsCurveSpec` 查找有两条路：

| 路径 | 函数 | 查找方式 | 对自定义通道的影响 |
| --- | --- | --- | --- |
| 按 `channel` 字符串 `resolve_spec` | `describe_payload_with_channels`（`:512`）、`lower_one_with_channels`（`:1069`）、`resolve_pins_with_channels`、`lower_with_channels`（`:1118`） | 精确匹配 `spec.id == channel` | **安全**。两个自定义通道可共用 `PitchOffsetV2` 载体 |
| 按 `payload` 谓词 `find_for_payload`（`:473`） | `expressible_with_channels`（`:775`）、`redirect_payload_with_channels`（`:797`）、`expressible_or_redirect_with_channels`（`:829`）、`project_intent_with_channels`（`:910`）、`lower_intent_with_channels`（`:1057`），以及内部调用它们的 `project_patch_with_channels` 和 `plan_repatch_one_with_channels`（`:1704`） | 遍历所有 `spec.matches(payload)`，**匹配到 2 个即报 `DuplicateChannel`** | **会炸**。默认 `pitch_offset_spec` 已匹配 `PitchOffsetV2(_)`，自定义 spec 若也写 `matches!(p, PitchOffsetV2(_))`，调用上述函数必报 `DuplicateChannel` |

现有测试 `custom_channel_lowers_into_sorted_value_points_bucket`（`:2570`）里的 `detune_spec`（`:2165`）就是这么写的，它只测了 `lower_with_channels`（按 channel 查）所以没炸。

**另注意**：`checked_probe_with_channels`（`:1410`）内部顺序是 `resolve_pins_with_channels` → `adjudicate_with_channels`（只查底料 `inspect_support`，不调 `expressible`）→ `lower_with_channels`，**不经过 `find_for_payload`**，可安全传自定义注册表。逐 pin 的 `expressible` 检查是在 `crates/app` 层单独调用的。

**P3 施工决策（在 Parhelion 内闭环，不动 Lean）**：

1. `crates/app` 中所有 `expressible(...)` 调用改为：先 `resolve_spec(channels, channel)`，再直接调用 `(spec.expressible)(&ctx, note_id, payload)`。在 `pins.rs` 写一个私有辅助函数封装 `CurveChannelContext` 构造（`notes`、`phoneme_length` 闭包构造方式照抄 `pin_lifecycle.rs:767-773` 的 `expressible_with_channels`），按 `channel` 找 spec，绝不走 `find_for_payload`。
2. repatch 路径：`crates/app/src/pins.rs:1155` 调 `prepare_repatch`、`:1198` 调 `run_repatch`，换成 `*_with_channels` 还不够，因为它们内部 `plan_repatch_one_with_channels` 仍调 `expressible_or_redirect_with_channels`（`find_for_payload`）。在 `crates/svs/src/pin_lifecycle.rs` 中：
   - 先精读 `:1679-1760`（`plan_repatch_one_with_channels` 与 `plan_repatch_with_channels`）确认 `channel` 在作用域内如何取得。
   - 新增 `expressible_or_redirect_on_channel`（按 `resolve_spec(channels, channel)` 找 spec 后调 `expressible` 与 `spec.redirect` 回调，顺序与语义严格对齐 `expressible_or_redirect_with_channels` `:829` 附近的原实现），并提供 `plan_repatch_one_by_channel` / `plan_repatch_by_channel` / `prepare_repatch_by_channel` / `run_repatch_by_channel`（**新增并行函数，不改原函数行为**，避免任何向量回放漂移风险）。应用层 `pins.rs` 改调这组 `*_by_channel` 入口。
   - 若读代码后发现改原 `*_with_channels` 内部为按 channel 解析对默认三通道完全等价（默认映射：`ScorePitchV2`/`PitchCurveV2` → `pitch`（`:2244` 佐证），`PitchOffsetV2` → `pitch_offset`，`PhonemeDurationV2` → `duration`），也不允许顺手改旧公开函数语义，统一走新增 `*_by_channel` 函数最稳。
   - 加回归单测证明：默认三通道下 `*_by_channel` 与旧函数结果完全一致；两个复用 `PitchOffsetV2` 的不同自定义通道挂载/重适配均不报 `DuplicateChannel`。

> 路径 B（未来若要更彻底）是在 NeumeCore 的 SVS `PinPayload` 引入带通道标签的 `TaggedCurve` 载荷并统一按 channel 解析，需改 Lean、跑 `lake build` 与 721 向量并重导 JSON。**本次 P3 不做路径 B。**

### 2.3 自定义通道底料 schema 不能发明新的

`inspect_support_with_channels`（`:1170-1212`）：
- `:1186` 用固定表 `base_support_keys()` 查 `descriptor.base_schema`，查不到报 `UnknownBaseSchema`。
- `:1194` 直接调默认自由函数 `derive_base(...)`（内部用 `default_base_providers()`），**不会调 `spec.derive_base` 字段**。

因此自定义曲线的 `describe` 返回的 `base_schema` 必须二选一：
- `base_schema::SCORE_REGION_V1`（只钉轨道+音符身份，适合标量曲线/音高偏移类，参考 `detune_spec` `:2173`）；
- `base_schema::PHONEME_CORRESPONDENCE_V1`（钉音素分组与词典，仅引擎明确要求音素对应关系时使用）。

`carrier` 用 `crate::pin::carrier::SCORE.to_owned()`（照抄 `detune_spec`），`support_anchor_key` 用 `SCORE_REGION_ANCHOR_KEY`（若底料为 `PhonemeCorrespondenceV1` 则查默认 `ph` 通道的 `support_anchor_key` 保持一致）。自定义 spec 的 `derive_base` 字段填 `derive_base_with(&default_base_providers(), ctx, note_id, desc)` 即可。

### 2.4 `expressible` 值域约束与 `LifecycleError` 映射

现有 `check_pitch_offsets`（`:678`）检查 `0 <= offset_tick < span`（**音符内相对 tick 不越界**），失败返回 `PitchOffsetOutOfRange`，在 `pins.rs:434` 映射为 `PinIssueReason::PitchOutOfRange` → `is_out_of_range()` 为 true → `PinStatus::Inapplicable`。

P3 规定：
- 自定义标量曲线的 `expressible` 用 `check_pitch_offsets` 检查字内 tick 越界（`Inapplicable` 状态与对账列表沿用现有框架，但**重排比例缩放必须按 channel 隔离**，见阶段 2/4）。
- **不要在 P3 给自定义曲线强加新的值域 `LifecycleError` 变体**（如把能量越界塞进 `InvalidDurationValue` 会严重误导）。UI 量程 `min_value..=max_value` 作为泳道显示范围与鼠标输入约束；若未来引擎要求内核硬值域校验，再显式新增错误变体并同步 NeumeCore。
- `PinIssueReason` 枚举不新增变体，避免打断 UI 既有匹配（`demos/editor/src/ui/inspector.rs` 等有 `PinIssueReason::` 匹配）；但 Inspector 展示 `PitchOutOfRange` 文案时，若 `channel != pin_channel::PITCH_OFFSET`，写成「点位置越出音符范围」之类的通用表述，不要写「音高越界」。

### 2.5 `PinView` 的 `points` 与精确值

`LocalPoint`（`pins.rs:65`）的 `value: PitchValue` 对 `PitchOffsetV2` 载荷由 `points_view` 填为 `PitchValue::Offset(Coord)`。虽然可以直接复用，但 `PitchValue` 名字容易让 UI 误走半音格式化分支。P3 在 `PinView` 上额外提供精确标量点视图 `pub scalar_points: Vec<(i64, Coord)>`（自定义曲线填充，内置 `PitchOffset`/`ScorePitch` 可保持空或填充均可，**UI 自定义泳道只读 `scalar_points`**），避免从 `PitchValue` 反解。所有写入 pin 的值始终是精确 `Coord`，`f64` 只允许出现在 UI 鼠标像素换算和音频采样边界，浮点转 `Coord` 用 `Coord::new(BigInt::from(scaled_milli), BigInt::from(1000))` 之类固定分母，禁止直接拿浮点当精确 tick。

### 2.6 归档摘要与 `supported_pins` 红线

- `PinView` / `PinIssueView` / `PinCheckReport` / `PinDraft` **没有派生 serde**，只被内存代码使用，加字段不影响工程 JSON。
- 工程 JSON v6 的 pin 持久化走 `demos/editor/src/project/history.rs` 的本地 `Json` codec，编码的是 `SessionArchive`（即 `HistorySnapshot<SvsWorkspace, SvsCommand>`）里的 `SvsCommand`/`SvsPatch`：`record!(EditPatch<PinPayload>; ... channel ...)` 已经按 `String` 编码 `channel`，`PinPayload::PitchOffsetV2` 已有现成 `Json` 实现。**自定义曲线 pin 天然随历史存档往返，不需要改 `history.rs`**。
- `demos/editor/src/project/generated.rs:219-247` 对 `record`（含 `record.source.graph`）整体算 `digest("studio.generated.record.v1", record)` 并与记录 id 比对。`StageNodeSpec` 里含 `supported_pins: Vec<PinKind>`（`adapter/mod.rs:132`），属于被哈希结构。
  - **禁止**改 `PinKind` 或 `supported_pins` 的 serde 表示。
  - 若给 `StageNodeSpec` 加 `supported_curve_channels` 字段，必须同时加 `#[serde(default, skip_serializing_if = "Vec::is_empty")]`，使空列表时序列化 JSON 与旧版逐字节一致（不扰动已有记录摘要），或者干脆不放进 `StageNodeSpec`，而在引擎适配器 trait 或宿主侧映射里单独声明（更省事、零风险，**推荐独立映射/方法**）。
  - `GeneratedArchive` 的摘要哈希逻辑一行都不用改。

---

## 3. 分阶段施工任务

每个阶段做完都要保证对应 workspace 编译与测试全绿，再进下一阶段。建议分支：继续在 `refactor/curve-channel-registry` 上施工（或从它切子分支，合并由用户决定）。

### 阶段 1：`crates/svs` 支持按 channel 解析的 expressible 与 repatch

文件：`crates/svs/src/pin_lifecycle.rs`

1. 新增公开函数（命名可按文件既有风格微调，保持清晰）：

```rust
pub fn expressible_on_channel<Ph>(
    notes: &[PinNote],
    note_phonemes: &NotePhonemes<'_, Ph>,
    channel: &str,
    note_id: &str,
    payload: &PinPayload,
    channels: &[SvsCurveSpec],
) -> Result<(), LifecycleError>
```

内部用 `resolve_spec(channels, channel)?` 找 spec，`phoneme_length` 闭包与 `CurveChannelContext` 构造对齐 `expressible_with_channels`（`:762-778`），调用 `(spec.expressible)(&ctx, note_id, payload)`。

2. 新增 `expressible_or_redirect_on_channel` 与 `plan_repatch_one_by_channel` / `plan_repatch_by_channel` / `prepare_repatch_by_channel` / `run_repatch_by_channel`（参数列表与对应 `*_with_channels` 一致，只在内部 spec 解析改走 channel）。先精读 `:787-840`（`redirect_payload_with_channels` / `expressible_or_redirect_with_channels` 对 `ModelOutputV1`、probe 错误的特殊处理）和 `:1679-1910`（repatch 全链路），**逐行对齐原有分支语义**，不能只写一个简化版导致模型输出或 probe 分支漂移。
3. 单测（加在 `pin_lifecycle.rs` 底部测试模块）：
   - 定义两个不同的自定义 spec（如 `"demo/detune"`、`"demo/vibrato"`），`matches` 都匹配 `PitchOffsetV2(_)`，`lower` 返回各自 channel 的 `ValuePoints`。
   - 验证 `resolve_spec` 合并 `custom + default_curve_channels()` 下：`expressible_on_channel` 对两者都成功；`plan_repatch_by_channel` / `prepare_repatch_by_channel` 对两者都成功且不报 `DuplicateChannel`；而旧 `expressible_with_channels` 在该组合下确实报 `DuplicateChannel`（把这个事实固化成测试注释与断言，防止后人误用）。
   - 验证默认三通道 `prepare_repatch_by_channel` 与原 `prepare_repatch` 输出一致。

验收：根 workspace `fmt`、`test --workspace --offline`（721 向量、178+新增单测、16 集成全绿）、`clippy ... -D warnings`。

### 阶段 2：`crates/app` 视图、草稿、会话注册表与 lowered 桶泛化

文件：`crates/app/src/lib.rs`、`crates/app/src/pins.rs`、`crates/app/src/archive.rs`（仅 `Self { history }` 构造处补字段）。

1. **会话持有曲线注册表**（放在 `SvsSession` 而非 `PinHost`，避免改动全仓约 19 处 `PinHost { ... }` 字面量）：
   - `SvsSession`（`lib.rs:255`）增加字段 `curve_channels: Vec<SvsCurveSpec>`（`SvsCurveSpec` 已实现 `Clone` 和自定义 `Debug`，检查 `SvsSession` 是否有 `Clone`/`Debug` derive，按需同步）。
   - `SvsSession::new` 与 `from_archive`（`archive.rs:66`）默认填 `default_curve_channels()`。注意 `from_archive` 构造在 `archive.rs:66`，自定义注册表会话恢复存档时，提供 `from_archive_with_channels(archive, channels)` 或让调用方在 `from_archive` 后调 `session.set_curve_channels(...)`（`demos/editor` 工程重开路径在 `project/mod.rs` 与 `app/files.rs` 的 `install_project`，若编辑器注册了自定义通道，重开时必须把同一组通道装回新 session 再检查 pin！把这条写进测试）。
   - 提供 `curve_channels(&self) -> &[SvsCurveSpec]` 与 `set_curve_channels(&mut self, channels: Vec<SvsCurveSpec>) -> Result<(), AppError>`（校验 `id` 非空且不重复，且内置三通道若被替换必须语义明确；最简做法是要求传入完整列表 = 自定义 spec + `default_curve_channels()`，或 helper `with_custom_curve_channels(custom: Vec<SvsCurveSpec>) -> Vec<SvsCurveSpec>` 自动拼上默认三通道）。**注意同名冲突**：`resolve_spec` 对重复 id 报 `DuplicateChannel`，所以自定义 id 不许等于 `"pitch"`/`"pitch_offset"`/`"duration"`。

2. **类型扩展（全部保持旧字段与行为）**：
   - `ScalarPoint` 或直接 `PinDraft::Curve { channel: String, points: Vec<(i64, Coord)> }`：
     - `draft_payload`（`pins.rs:493`）新增分支：校验 `!channel.trim().is_empty()`，points 非空、严格递增、`offset_tick >= 0`（复用/泛化 `validate_draft_points`），映射为 `(channel.clone(), PinPayload::PitchOffsetV2(values))`。
     - `PinDraft::kind()` 对 `Curve` 可返回 `PinKind::PitchOffset`（兼容旧 UI 字段），但**所有 UI 展示与过滤必须用 `channel`，不能看这个 kind**。
   - `PinView` 增加 `pub channel: String` 与 `pub scalar_points: Vec<(i64, Coord)>`（自定义曲线由 `PitchOffsetV2` 填出，内置曲线可保持 `Vec::new()` 或同步填，测试写清楚）。
   - `PinIssueView` 增加 `pub channel: String`（patch 的 channel 直接填入；`inspect_workspace_pins` 构造处 `:788` 同步填）。
   - `PinCheckReport` 增加 `pub lowered_value_points: Vec<(String, Vec<(String, Vec<(i64, Coord)>)>)>`（三元组依次为 `channel`、`note_id`、精确 `(tick, value)` 点列）与方法 `pub lowered_curve(&self, channel: &str) -> Vec<(String, Vec<(i64, Coord)>)>`。填充位置在 `pins.rs:819` 的 `if let Some(lowered) = admitted_lowered` 块内：遍历 `lowered.buckets` 中所有 `(channel, entries)` 的 `LoweredPayload::ValuePoints(_, values)` 收集进来。原有 `lowered_pitch_offsets` / `lowered_score_pitch` / `lowered_durations` 填充逻辑（`:820-856`）**一字不改**。
   - `pin_kind_and_payload`（`pins.rs:404`）可返回 `channel` 或在外层 `inspect_workspace_pins` 直接从 `patch.channel` 取，不需要改它的返回结构太多；`staged` 元组已很长，建议顺手改成一个小 struct 减少元组索引错误（内部私有改动安全）。

3. **替换 `pins.rs` 所有默认注册表包装调用**（全部改为 `*_with_channels` 或阶段 1 的按 channel 入口，末尾传 `&self.curve_channels` / `channels`）：
   - `build_initial_patches`（`:588`）加 `channels: &[SvsCurveSpec]` 参数（调用方在 `pins.rs` 内，编译器会指出）。
   - 已知调用行（`:617` `describe_payload`、`:626` `expressible`、`:627` `derive_base` 保留默认 provider 即可、`:689` `checked_probe_track`、`:714` `adjudicate_one`、`:724` `expressible`、`:753` `checked_probe`、`:1029` `expressible`、`:1030` `describe_payload`、`:1031` `derive_base` 保留、`:1047` `adjudicate_one`、`:1155` `prepare_repatch`、`:1198` `run_repatch`）。
   - `checked_probe_track` → `checked_probe_track_with_channels`（`:1508`），`adjudicate_one` → `adjudicate_one_with_channels`（`:1235`），`checked_probe` → `checked_probe_with_channels`（`:1410`，签名参数顺序见 `:1410-1421`），`prepare_repatch`/`run_repatch` → 阶段 1 的 `*_by_channel`（内部同样走按 channel 的 `plan_repatch`）。
   - `reason_from_lifecycle`（`:432`）补映射 `LifecycleError::ChannelPayloadMismatch(..)` → `PinIssueReason::Unsupported`（默认落到 `_ => Unsupported` 也行，保持显式即可）。

4. **重排接口加硬守卫**：
   - `rescale_pitch_pins_into_notes` / `rescaled_pitch_upsert`（`pins.rs:1237-1310`）：在 `rescaled_pitch_upsert` 找到 `old` patch 后检查 `old.channel == pin_channel::PITCH_OFFSET`，否则返回 `Err(AppError::Rejected("只有音高偏移通道支持按比例收进音符时长".into()))`。检查 `rescaled_pitch_upsert` 原有 match 对 `ScorePitchV2` 的分支（`:1306`）是谁在用——如果现有测试覆盖 `ScorePitchV2` 重排，守卫条件改为允许 `PITCH_OFFSET` 和原代码已支持的那部分音高通道，但**绝不允许非音高 channel**。

5. **`crates/app` 单测**（加在 `pins.rs` 测试模块）：
   - 自定义通道 `"demo/detune"` + 内置 `"pitch_offset"` 挂同一音符 → 一次 `upsert_pins` 落 1 条历史边 → `inspect_workspace_pins` 返回两笔 pin 且 `channel` 正确、`lowered_curve("demo/detune")` 有值且 `lowered_pitch_offsets` 不被混入 → 两步 `undo` 还原 → `archive`/`from_archive` 恢复后 patch 原样保留 → `rescale_pitch_pins_into_notes` 对自定义 pin id 显式报错 → 自定义曲线超音符 tick 点得到 `PinStatus::Inapplicable` 且不影响内置 `pitch_offset` 的 `Effective`。

验收：根 workspace 三条验收命令全过；`README.md`、`AGENTS.md`（§1 的 178 及分项计数）、`docs/porting.md` 中对应计数更新（先 grep `178`、`157` 找齐位置）。

### 阶段 3：UI 元数据注册表与底部自定义曲线泳道（`demos/editor`）

设计原则：**内置 `BottomLane::PitchOffset` 和 `BottomLane::Duration` 的既有绘制/交互代码路径尽量原样保留**，只为新增自定义通道开 `BottomLane::Custom(String)` 分支。这样原 72 项测试、音高泳道像素位置、Gallery 16 张截图与自动化脚本 hit rect 零风险。

1. **元数据注册表**：新建 `demos/editor/src/ui/curve_channels.rs`（在 `ui/mod.rs` 声明 `pub mod curve_channels;`）。

```rust
pub struct ScalarCurveMeta {
    pub channel: String,        // 如 "demo/detune"
    pub label: String,          // tab 显示名，如 "自定义音高微调"
    pub unit_label: String,     // 左下角 gutter 单位，如 "半音" 或 "dB"
    pub min_value: f64,         // 泳道显示下限
    pub max_value: f64,         // 泳道显示上限
    pub zero_value: f64,        // 参考虚线位置（0 或 1）
    pub value_step: f64,        // 鼠标拖动换算步长（每像素或量化步）
}
```

- 提供 `scalar_curve_metas_from_channels(channels: &[SvsCurveSpec], known: &[ScalarCurveMeta]) -> Vec<ScalarCurveMeta>` 或更简单：编辑器状态持有一份 `Vec<ScalarCurveMeta>`，初始化时与 session 的 `curve_channels` 对齐；规则是「有 meta 的已注册自定义通道才生成底部 tab」，没有 meta 的通道 pin 仍可在 Inspector/对账里看到但不出独立泳道 tab（显式、可预期）。
- `Editor` 状态（`app/state.rs`）增加 `pub scalar_curve_metas: Vec<ScalarCurveMeta>`，默认放一个演示通道还是默认空？**默认空**最干净（日常启动界面与旧版逐像素一致），在自动化测试里通过显式注册 `"demo/detune"` 来验证。若用户希望启动就能看到效果，可在「示范切片/开发者诊断」入口显式挂载演示，不污染默认启动截图。

2. **`BottomLane` 与状态**：
   - `main.rs:66` 改为 `#[derive(Clone, Debug, Eq, PartialEq)] pub enum BottomLane { PitchOffset, Duration, Custom(String), Hidden }`（`Custom` 存通道 id）。**失去 `Copy`**，全仓 grep `bottom_lane` 修复移动语义（赋值处 `.clone()`、比较处 `self.panels.bottom_lane == ...` 借用比较不变）。已知位置：`app/state.rs:256,262`、`ui/roll/parameters.rs`（30, 50, 54, 59, 64, 68, 73, 79, 80, 87, 156, 215）、`app/diagnostics.rs`、`ui/roll/toolbar.rs` 等，以编译器报错为准全部修完。
   - 默认仍为 `BottomLane::PitchOffset`，`Panels::shows_bottom`（`state.rs:256` `bottom_lane != BottomLane::Hidden`）语义不变。

3. **泳道 tab 栏与分发（`ui/roll/parameters.rs`）**：
   - `draw_bottom_lane`（`:5`）保留原 gutter/tab 绘制与 `lane_pitch` / `lane_duration` 两个 `ui_hit_rects` 键；在「音素时长」tab 之后、`「展开/收起」`按钮之前，遍历 `self.scalar_curve_metas` 渲染自定义 tab（`lane_tab(&mut row, &meta.label, matches!(&self.panels.bottom_lane, BottomLane::Custom(ch) if ch == &meta.channel))`），hit rect key 用 `format!("lane_curve:{}", meta.channel)`。
   - 分发逻辑：原 `PitchOffset` 分支（`:156` 起）和 `Duration` 分支（`:87` 起）完全不动；新增 `BottomLane::Custom(channel)` 分支调用新函数 `draw_scalar_curve_lane(ui, header, body, geom, check, meta)`。

4. **通用标量曲线泳道 `draw_scalar_curve_lane`**：
   - 左侧 gutter 画 `meta.unit_label`；y 轴网格线按 `min_value..=max_value` 均分 4–5 格标数值，`zero_value` 画虚线（参考现有 `parameters.rs` 的网格画法）。
   - 数据源：
     - 生效曲线：`check.lowered_curve(&meta.channel)`，每个 `(note_id, points)` 将 `(offset_tick, value)` 映射为 `(note.start_tick + offset_tick, coord_to_f64(value))` 画折线；
     - 未生效/冲突 pin 幽灵线：`check.pins` 中 `pin.channel == meta.channel && pin.status != PinStatus::Effective` 的项，画 `pin.scalar_points`（画前先按 `note_id` 找到 `NoteView` 拿 `start_tick`），颜色用淡灰/虚线区分；
     - 当前选中音符的生效曲线控制点：画圆点供拖拽。
   - 坐标换算：严格分数只在 UI 绘制处转 `f64`（`coord_to_f64` 小工具：`value.to_f64()` 可用 `num_traits::ToPrimitive` 在浮点边界调用，禁止进入 pin 数据）。
   - **像素映射与值换算函数独立成纯函数**（如 `lane_y_to_value(y, body_top, body_bottom, meta)` 与 `value_to_lane_y(value, ...)` 互逆），写纯 Rust 单测验证往返精度，别再犯 `*1000.0/50.0` 这种与具体量程耦合的写法（那是内置 `PitchOffset` 分支的历史写法，内置分支保持原样别动，自定义分支用元数据线性映射）。

5. **自定义泳道交互（拖动改点、双击加点、右键删点）**：
   - 复用现有交互语义：左键拖动圆点改值（y 方向），双击泳道内空白处在该 tick 位置插入一个值点（值取该 x 对应 y 值），右键点圆点删点（剩最后 1 点时允许删除整笔 pin 或不删——与内置音高泳道行为对齐即可，内置行为在 `parameters.rs:534` 附近可查）。
   - 拖拽中间态在 `app/state.rs` 新增独立字段，如 `pub scalar_curve_drag: Option<ScalarCurveDrag>`（记录 `channel`、`note_id`、工作副本 `Vec<(i64, Coord)>`、起始 `origin_tick` 等），**不要塞进内置音高拖拽的枚举字段里**，避免污染内置 `B` 手绘/音高拖动路径。
   - 提交：松手时按 `offset_tick` 排序、相邻重复 tick 去重后构造 `PinDraft::Curve { channel: channel.clone(), points }`，调 `session.upsert_pins(...)`（一次松手 = 一次 `upsert_pins` = 至多一条历史边，`pins.rs:1082-1095` 已保证无变化不落边）。失败写进 `Editor` 现有反馈/状态栏消息字段，不 panic。
   - 注意拖拽期间只读缓存或本地 draft 点列绘图，不要每帧调 `upsert_pins` 刷历史。

验收（阶段 3 后）：
- 编辑器 `fmt`、`test --workspace --locked --offline`（原 72 + 2 全过，加上你新增的 meta/坐标映射单测与 UI 状态测试）、`clippy --all-targets -- -D warnings`、`--no-default-features` check 全绿。
- 写一条编辑器侧集成/单元测试模拟：注册 `"demo/detune"` meta → 加入 `scalar_curve_metas` → 对该音符调用 draft 提交辅助函数 → `PinCheckReport.lowered_curve` 非空 → undo 清空 → redo 恢复 → 保存工程再打开（走 `encode_project`/`decode_project`）后 `inspect_workspace_pins` 仍返回该 channel 的 pin（验证 `history.rs` codec 与 `set_curve_channels` 在 `install_project` 后的接线！如果 `install_project` 新建了 `SvsSession` 并丢了自定义 `curve_channels`，这里会暴露——确保编辑器加载存档后保留/重装注册表）。

### 阶段 4：对账、Inspector、卷帘叠加与重排隔离

1. **消除「用 `PinKind::PitchOffset` 判定音高偏移通道」的隐患**（自定义曲线复用 `PitchOffsetV2` 载荷时 `kind` 也是 `PitchOffset`）：
   - 全仓 grep `PinKind::PitchOffset`（编辑器内 `PinKind::` 与 `BottomLane::` 共 85 处分布在 14 个文件，重点看 `ui/roll/parameters.rs:321,327,358,534`、`ui/roll/canvas/layers.rs`、`ui/inspector/*.rs`、`app/controller.rs`、`app/diagnostics.rs`）。
   - 判断「是不是内置音高偏移通道」一律改为 `pin.channel == pin_channel::PITCH_OFFSET`（`pin_lifecycle::pin_channel` 常量模块）。`PinView` 已有 `channel` 字段可直接用。
   - `PitchCurveV2`（`PinKind::PitchCurve`）与 `ScorePitchV2`（`PinKind::ScorePitch`）在 `pitch` 通道上，不受影响。
2. **钢琴卷帘叠加隔离**（`ui/roll/canvas/layers.rs:180-260` 及后续幽灵线段）：
   - 生效音高曲线叠加（`:189-192` 读 `lowered_pitch_offsets`/`lowered_score_pitch`）天然只含内置通道，不动。
   - 未生效手调幽灵虚线段从 `for pin in &check.pins` 遍历且判断 `pin.points.is_empty()`——**自定义曲线也有 `scalar_points`（若你也填了 `points` 就会误画到琴键高度）**。在此处显式加 `pin.channel == pin_channel::PITCH_OFFSET`（或原有的精确音高通道判断）过滤，保证自定义曲线绝不按 MIDI 半高画进钢琴卷帘。阶段 2 已让自定义曲线只填 `scalar_points` 而 `points` 保持空的话这里是双保险。
3. **Inspector（`ui/inspector.rs`、`item.rs`、`properties.rs`、`footer.rs`、`receipt.rs`）**：
   - 手调卡片标题：优先查 `self.scalar_curve_metas` 中 `channel` 匹配的 `meta.label`，查不到再回退 `pin.kind.label()`；副标题可带小字通道 id（如 `demo/detune`）。
   - 自定义曲线 pin 在 Inspector 显示：状态徽章（沿用现有 `PinStatus`）、点数、精确通道名、以及「清除该手调」按钮；点级数值编辑本期放在底部自定义泳道做，不在 `properties.rs` 801 行音高编辑器里强行塞标量输入框（保持改动收敛）。`properties.rs` 用 `!points.is_empty()` / `durations` 做二分时，确保自定义曲线落入自定义分支而非音高分支。
   - `PinIssueReason::PitchOutOfRange` 显示处（`ui/inspector.rs` 等）：若 `channel` 不是内置 `pitch_offset`，文案用「字内偏移超出音符范围」。
4. **对账单与重适配**：
   - `preview_repatch` / `apply_repatch`（`pins.rs` 内）在阶段 2 已改走 `*_by_channel` 与自定义 `channels`，自定义曲线的 `redirect` 若为 `None`，`plan_repatch` 自然给出不可机械改挂的结果（`Keep`/`Degrade` 等由现有 `RepatchPlan` 状态驱动），UI 复用现有 receipt 卡片即可，不要自行给自定义曲线伪造 `Redirect` 目标。
   - **重排按钮与筛选**：`app/actions/pin_actions.rs:209` 调 `rescale_pitch_pins_into_notes` 前收集 `patch_ids` 的逻辑（沿调用链往上找收集处），只收集 `channel == pin_channel::PITCH_OFFSET`（及原逻辑本就支持的音高 pin）的 id；自定义曲线即使处于 `Inapplicable` 也不进入「按比例收进音符时长」批次（应用层阶段 2 已加显式报错守卫，UI 过滤负责不把它混进批量列表导致整批失败）。
   - 若对账页需要给自定义曲线越界 pin 提供恢复手段，提供「删除越界点/移除该手调」这类不做数值缩放的操作即可。

5. **回放/诊断兼容**：
   - `app/diagnostics.rs`、`app/shortcuts.rs`、`app/selection.rs`、`media/recorder/automation.rs`、`media/recorder/hero.rs` 中所有因 `BottomLane` 非 `Copy` 或新字段触发的编译错误逐一修复；**不修改现有场景预期断言和 16 张 gallery 的清单顺序**。

验收（阶段 4 后）：编辑器 workspace 四条命令全绿；真实构建并跑 gallery 核对像素：

```bash
cd /d/CodeRepo/Qy/parhelion/demos/editor
rustup run 1.91.0 cargo build --locked --offline
G="D:/CodeRepo/Qy/parhelion/demos/editor/target/captures/gallery_p3"
mkdir -p "$G"
./target/debug/parhelion-studio.exe --gallery "$G"
# 期望退出码 0，输出 "Parhelion gallery complete: 16 PNGs ..."
```

用 `ReadMediaFile` 抽查 `01_studio_main_pitch.png`、`02_studio_phoneme_duration_lane.png`、`07_merged_conflict_receipt_hero.png` 确认默认界面与之前完全一致（干净基线截图已在 `1b8b8dc` 验证过是正常的）。

### 阶段 5：栅格化透传工具与引擎消费声明（轻量落地设计原则）

1. **通用栅格化采样纯函数**（放 `demos/editor/src/audio/curve.rs` 或 `crates/app` 的纯投影模块；若放 `audio/curve.rs` 只涉及 demo 侧）：

```rust
pub fn sample_scalar_curve_frames(
    points: &[(i64, Coord)],   // lowered_curve 给出的乐谱绝对 tick + 精确值
    tick_to_sec: &dyn Fn(i64) -> f64, // 复用现有时间映射（如经 warp 的 frame/sec 换算），不手搓浮动 bpm 常数
    frame_times_sec: &[f64],
) -> Vec<Option<f32>>
```

内部把 `(i64, Coord)` 点列在采样边界转成 `(f64 秒, f32 值)` 后调现有 `pchip_eval`（或线性插值，二选一并写明，推荐 `pchip_eval` 与音高一致），返回与 `frame_times_sec` 对齐的逐帧 `f32`。写单测覆盖：空点、单点保持、两端边界夹紧、与内置 offset track 的平滑性一致的有限性（无 NaN）。
   - 如果当前已有精确 `Warp`（`track` 的 `WarpProvider`）可用，优先通过现有时间规划/warp 函数把 tick 映射到秒，不要引入新的浮点 bpm 近似；`audio/curve.rs:33` 的 `point_sec(tick, tpqn, bpm, start_tick)` 是 demo 现有的简单换算，若用它需注明适用范围（与现有试听管线一致）。

2. **引擎消费声明**（不进 `StageNodeSpec` 序列化）：
   - 在 `demos/editor/src/adapter/mod.rs` 的适配器 trait（或宿主侧 `CurveConsumerRegistry` 映射）加默认方法 `fn supported_curve_channels(&self) -> Vec<String> { Vec::new() }`，由具体引擎适配器（如 Chimera）返回它真正消费的自定义通道名。
   - UI 在自定义泳道或 Inspector 中读取当前激活适配器的这个列表：若通道不在其中，显示中性标签「当前引擎不消费 · 手调保留」，且 `PinStatus` 与 `lowered_curve` 照常工作。P3 **不要求**给 Chimera 接假的能量控制，也不改 `EXTRA_VOICE_BODY` 等现有控制项。
   - 文档（`docs/application.md` 或 `demos/editor/README.md` 加一小节「自定义曲线通道」）记录：引擎如何声明通道 spec（底料用 `score_region_v1`/`phoneme_correspondence_v1`、按 channel 注册进 `SvsSession`、UI `ScalarCurveMeta` 配量程、栅格化采样结果经 `extra_inputs` 或端口进入现有管线），以及通道命名空间约定（`"<引擎>/<名称>"`）。

---

## 4. 完成定义（Definition of Done）与文档同步

全部满足才算 P3 完成：

- [ ] 根 workspace `fmt --check`、`test --workspace --offline`、`clippy --all-targets --all-features --offline -- -D warnings` 全绿；721 向量未改且全过；`vertical_slice` 2/2。
- [ ] 编辑器 workspace `fmt --check`、`test --workspace --locked --offline`（原 72 + 画布 2 全保留，含新增测试全绿）、`clippy --workspace --all-targets --all-features --locked --offline -- -D warnings`、`check --workspace --no-default-features --locked --offline` 全绿。
- [ ] 自定义双通道共用 `PitchOffsetV2` 载体端到端验证：挂载/替换/删除互不串扰、`DuplicateChannel` 不触发、`lowered_curve` 桶正确、对账预览/应用可用、超范围状态与音高重排隔离、撤销/重做与工程 JSON v6 存取往返通过。
- [ ] `--gallery` 实际运行退出码 0，16 张图齐全且抽查像素与默认基线一致。
- [ ] `demos/editor/Cargo.lock` 未被改动，`conformance/vectors/neumecore.json` 未被改动，`git status` 无临时截图/日志目录（验证输出目录在 `target/captures/` 下属 gitignore，跑完清理或留着均可，不要 `git add`）。
- [ ] 计数文档同步（先 grep 旧数字找全所有位置）：
  - 根 `AGENTS.md`：§1「178 项 Rust 单元测试（内核 157、宿主 8、应用 13）」按新增后的实际测试数更新（`cargo test --workspace --offline` 输出里各 crate `test result: ok. N passed` 相加核对）；§5 若提及下一步计划，更新为 P3 已完成状态并删掉指向本文的「待施工」描述（或标注已完成）。
  - 根 `README.md`、`docs/porting.md`：grep `178` / `157` / `695` / `721` 核对，只改本次确实变化的计数（721 向量数不变）。
  - 根 `AGENTS.md` §5（约第 153 行）：「当前编辑器 72 项及独立画布布局 2 项测试」按 `cargo test -p parhelion-editor-demo --locked --offline` 的实际通过数更新。
  - `demos/editor/README.md`：如提及 72 项测试计数，同步更新；新增「自定义曲线通道」小节说明泳道注册与引擎消费关系。

## 5. 建议提交切分（本地 commit，用户未要求 push 前不要 push）

Parhelion 当前无 git 远端，提交到本地分支即可。建议分 3 个 commit，每个 commit 前都跑过对应测试：

1. `feat(svs): resolve custom curve specs by channel for expressible and repatch`（阶段 1）
2. `feat(app): support custom scalar curve drafts channels and lowering views`（阶段 2 + 根文档计数更新）
3. `feat(editor): generalize curve lanes inspector and reconciliation by channel`（阶段 3、4、5 + `AGENTS.md` §5 与编辑器文档更新）

提交前检查 `git diff --stat` 只含预期源码与文档文件。遵循仓库规则：不 `git push`（除非用户明确要求），不改向量期望，不引入 `unsafe`。
