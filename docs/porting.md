# Parhelion 移植路线

本文把 NeumeCore 的定义转换为逐层可验收的 Rust 工作。真值源、定理与检查均在
NeumeCore；Equinox 不参与行为裁决。移植定义，不翻译 `*Laws.lean` 的证明。

## 通过口径

- 完整向量快照签入 `conformance/vectors/neumecore.json`，常规测试不访问相邻仓库。
- 每个 suite 由 Rust integration test 实际调用对应实现，并逐条比较 `op` 结果或
  `trace` 每一步结果；未知操作、未知 fixture 和参数形状错误必须失败，不能跳过。
- 通过数只计算实际消费的向量。未完整达到 721/721 前，不宣称完整 NeumeCore 等价。
- 向量覆盖采样场景，目标语言仍需为定理表达的一般性质补充自己的测试。

## Crate 布局

workspace 含五个纯内核 crate、独立的宿主 crate 与产品应用层 crate：

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `parhelion-temporal` | Coord、Warp、Space、Anchor、Transport | 无 |
| `parhelion-history` | 泛型分支 History、checkpoint 与重放 | 无 |
| `parhelion-generic` | Generic 协议（含 Curve、CurveChannel、CascadeChain）与 Generic pin binding | 无 |
| `parhelion-editing` | WarpProvider、Track、Workspace、Command、Resolve | Temporal、History |
| `parhelion-svs` | Pin、Output、Gestures、Windowing、RuntimeSpec、Instances | Temporal、History、Generic、Editing |
| `parhelion-app` | 应用层：工程级 SvsSession、音符/时值/拆并用例、手调与重适配、undo/redo 与快照 | `parhelion` 门面 |
| `parhelion-host` | 生产宿主的纯参考适配 | `parhelion` 门面 |

根 `parhelion` crate 只作门面，按原有模块路径重导出以上分层，integration tests
和调用方无需切换 import。`parhelion-host` 只依赖内核，反向不进入内核依赖链；
`parhelion-app` 只依赖领域门面，不反向依赖具体引擎或 UI。后续运行期适配也不得
把 IO、运行时或模型依赖塞回纯内核 crate。

## 分层关卡

| 阶段 | 验收范围 | 累计目标 | 状态 |
| --- | --- | ---: | --- |
| M1 | CoordWarp | 46 | **46/46 通过** |
| M2 | Temporal、WarpProvider | 189 | **189/189 通过** |
| M3 | History、Workspace、Resolve | 310 | **310/310 通过**（History 47/47、Workspace 52/52、Resolve 22/22） |
| M4 | Syllable、PhonologyRef、Windowing | 353 | **353/353 通过**（Syllable 10/10、PhonologyRef 13/13、Windowing 20/20） |
| M5 | Pin、PinBinding、PinLifecycle、PinTransfer、Output | 528 | **528/528 通过**（Pin 18/18、PinBinding 17/17、PinLifecycle 33/33、PinTransfer 71/71、Output 36/36） |
| M6 | RuntimeSpec、Gestures | 565 | **565/565 通过**（RuntimeSpec 22/22、Gestures 15/15） |
| M7 | Generic、Anchor、GridAnchor | 675 | **675/675 通过**（Generic 61/61、Anchor 25/25、GridAnchor 24/24） |
| G5.1 | GenerationGraph | 681 | **681/681 通过**（新增 6 条 trace） |
| G5.2 | Pitch | 695 | **695/695 通过**（新增 14 条 op；精确抽象音高） |
| 曲线注册表基线 | CurveChannel | 721 | **721/721 通过**（新增 26 条 op；来源提交 `809a3e7`，通道与阶段标签改为字符串注册表） |

每层先扩展 conformance dispatcher 和 JSON 形状支持，再实现定义文件要求的纯数据
与纯函数。依赖方向由 workspace 的 crate 依赖固定为 Temporal → Editing → SVS；
公共 Generic 不依赖其它内核 crate。

## 宿主回调与 fixture

向量中的 digest、provider、minter、probe、renderer、cache 等名字是测试夹具，
不是生产实现。回放时按 NeumeCore 对应 `*Checks.lean` 的同名定义注入等价行为；
生产实现可以更换算法，但必须另行满足 NeumeCore `docs/HOST_CONTRACTS.md`。
`CoordWarp` 不需要宿主 fixture。

`parhelion-host` 当前落地两项纯适配：

- HC-03：`pin_base_digest`、`output_base_digest` 使用带版本信封、schema 域隔离、
  字段长度前缀的 SHA-256 规范编码；golden 测试固定中英文与精确有理数/整数的
  编码结果，Unicode 不做隐式规范化。`tagged_sha256` 供宿主自定义底料按同一
  规则扩展。
- HC-02：`WorkspaceScopedMinter` 由 workspace ID、`seq`、`idx` 确定性铸造
  `parhelion.patch.v1:...`，不依赖进程内随机数；已用/已删除 ID 的冲突仍由
  内核墓碑检查拒绝，宿主必须持久保存 workspace 身份与单调序号。

## 应用层当前切片

`parhelion-app` 提供工程级声乐编辑入口，所有轨道共享同一份 History：

- `rename_vocal_track` 只更新显示名称，轨道 ID 不变；`remove_vocal_track` 可随历史撤销和重做。
- `add_vocal_track`、`insert_note`、`update_notes` 显式指定轨道；跨轨内容修改只落一条
  历史边，重复地址或无效目标使整批失败；
- `retime_notes`（横移/时值/音高原子批量）、`delete_notes`、`split_note`、`merge_notes`、
  `drag_note_across` 与 `preview_gesture` 支持操作前预演与预检；
- `set_tempo_milli_bpm` 通过同一 History 修改内核全局 tempo 轨，不另存速度状态；快照投影
  速度事件（整数 milli-BPM）与 TPQN；未设置速度时列表为空，不隐式补默认速度；
- `PinHost` 以显式参数传入底料摘要、声库/音系摘要、音素闭包与 patch ID 铸造端口；支持
  `upsert_pin(s)`、`discard_pins`、`inspect_pins(_at)`、`preview_repatch`、`apply_repatch`
  （全降级零历史边）与 `rescale_pitch_pin_into_note` / `rescale_pitch_pins_into_notes`
  （多笔比例重排一次原子提交）；
- `undo`/`redo` 复用内核 `History` 的数值游标扫掠规则；历史视图提供 `history_nodes`、
  `snapshot_at` 只读物化与 `jump_to` 游标移动，不把 History 重放暴露给 UI；
- 宿主持久化端口 `archive` / `from_archive` 导出保留窗口内全部分支与游标，恢复时检查
  各分支已解析命令、checkpoint 一致性及工作区有效性；不调用声库、摘要或 ID 分配端口。
  编解码和工程格式留在宿主，既有 History 窗口压缩规则不变；
- 每次写入检查 `HistoryPin`；失败不改状态，无变化不新增历史边；
- 11 项应用单元测试和 16 项公开 API 集成测试覆盖上述用例、原子性、pin 冲突/降级/恢复、
  批量重排、速度投影与历史纪律。工程 JSON 读写、音频合成与 UI 属于 `demos/editor`
  宿主侧实验，不进入纯应用层。

具体调用契约见 [application.md](application.md)。

## 纵向验收

基础 suite 之后的首个跨层产品场景由 `tests/vertical_slice.rs` 验收，当前 2/2
通过：

```text
insert → edit → split → undo → redo
→ mount pin → 身份冲突 → repatch
```

主路径把每次写入都交给同一个 `SvsHistory`，并故意把 checkpoint 间隔设为 4，
使 undo/redo 和最终 redo 必须从 checkpoint 重放命令。场景同时挂载
`scorePitchV2` 与 `phonemeDurationV2` 两个 pin，随后 merge 吸收带 pin 的右子：

- score pin 保留 payload，重签后状态为 `Repatched(false)`；
- duration pin 先把 `member` 机械重定向到合并后的 member，再重签，状态为
  `Repatched(true)`；
- 两条 pin 在显式 repatch 前都保留旧底料摘要并报告 `BaseChanged`；lowering
  失败也独立保留，不被身份冲突覆盖；
- 一次 undo 同时恢复两条旧 pin 与冲突，redo 重放 repatch 命令并恢复通过状态；
- stale `history_pin`、已死亡 patch ID 与提交期 patch ID 冲突都显式失败，
  不改当前历史。

另有一条全降级用例：缩短音符后，越界的 score offset 使 repatch 返回
`Degraded(PitchOffsetOutOfRange)`，原 patch 不变且不新建历史边。

该场景用于检查跨层产品行为，不替代逐层向量，也不用来倒逼临时数据模型。
UI、远程渲染、插件和具体工程文件格式不属于当前移植关卡。宿主 crate 已落地
HC-02 与 HC-03；形式化契约不再自动扩成产品路线图。当前先扩展
`parhelion-app` 的窄用例，再通过显式宿主端口接入真实 probe 与引擎。

## 常规验证

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

单独检查当前套件：

```powershell
rustup run 1.91.0 cargo test --offline --test coord_warp -- --nocapture
rustup run 1.91.0 cargo test --offline --test temporal -- --nocapture
rustup run 1.91.0 cargo test --offline --test warp_provider -- --nocapture
rustup run 1.91.0 cargo test --offline --test history -- --nocapture
rustup run 1.91.0 cargo test --offline --test workspace -- --nocapture
rustup run 1.91.0 cargo test --offline --test resolve -- --nocapture
rustup run 1.91.0 cargo test --offline --test syllable -- --nocapture
rustup run 1.91.0 cargo test --offline --test phonology_ref -- --nocapture
rustup run 1.91.0 cargo test --offline --test pitch -- --nocapture
rustup run 1.91.0 cargo test --offline --test windowing -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_binding -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_lifecycle -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_transfer -- --nocapture
rustup run 1.91.0 cargo test --offline --test output -- --nocapture
rustup run 1.91.0 cargo test --offline --test runtime_spec -- --nocapture
rustup run 1.91.0 cargo test --offline --test gestures -- --nocapture
rustup run 1.91.0 cargo test --offline --test generic -- --nocapture
rustup run 1.91.0 cargo test --offline --test anchor -- --nocapture
rustup run 1.91.0 cargo test --offline --test grid_anchor -- --nocapture
rustup run 1.91.0 cargo test --offline --test vertical_slice -- --nocapture
```

`cargo` 为 rustup proxy 时可省略 `rustup run 1.91.0`。离线参数只用于依赖已
获取后的常规验证，不表示首次构建不需要 registry。
