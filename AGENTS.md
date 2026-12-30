# AGENTS.md — Parhelion 冷启动协议

> 面向后续 coding agent。产品背景见 `README.md`，分层关卡见
> `docs/porting.md`，不可丢失的领域规则见 `docs/semantics.md`。

## 0. 一句话定位

Parhelion 是 Neume 编辑范式的 Rust 纯内核。**Lean NeumeCore 是唯一语义真值源**；
Equinox 只用于了解产品背景，不参与行为裁决、向量生成或常规构建。

本仓库不包含 UI、渲染执行器、音频、Python/ONNX、插件运行时或具体工程文件格式。
不要为了让程序“跑起来”把这些职责塞进内核。

## 1. 30 秒验收

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

若 `cargo` 是 rustup proxy，可省略 `rustup run 1.91.0`。本机 Scoop cargo shim 不是
rustup proxy，因此显式写法最稳妥。`--offline` 用于依赖已获取后的常规验证；首次
构建仍需要可用的 crates.io registry。

当前基线：**721/721**，即 `CoordWarp` **46/46**（43 op + 3 trace）、`Temporal`
**95/95**（83 op + 12 trace）、`WarpProvider` **48/48**（14 op + 34 trace）、
`History` **47/47**（14 op + 33 trace）、`Workspace` **52/52**（18 op + 34 trace）、
`Resolve` **22/22**（6 op + 16 trace）、`Syllable` **10/10**（10 op）、
`PhonologyRef` **13/13**（9 op + 4 trace）、`Pitch` **14/14**（14 op）、`Windowing` **20/20**
（14 op + 6 trace）、`Pin` **18/18**（8 op + 10 trace）、`PinBinding` **17/17**
（17 trace）、`PinLifecycle` **33/33**（2 op + 31 trace）、`PinTransfer` **71/71**
（71 trace）、`Output` **36/36**（36 trace）、`RuntimeSpec` **22/22**
（15 op + 7 trace）、`Gestures` **15/15**（15 trace）、`Generic` **61/61**
（61 trace）、`Anchor` **25/25**（25 trace）与 `GridAnchor` **24/24**
（24 trace）、`GenerationGraph` **6/6**（6 trace）与 `CurveChannel` **26/26**（26 op），另有 178 项 Rust 单元测试（内核 157、宿主 8、应用 13）与 16 项应用层集成测试。NeumeCore 721 条向量已全部通过；
`tests/vertical_slice.rs` 的 2 条跨层产品场景也已通过（保留重签、机械重定向、
全降级零边、checkpoint 重放与失败隔离）。这些场景不能替代逐层向量。

## 2. 目录与依赖边界

```text
crates/temporal/      parhelion-temporal：精确 Coord、Warp、Op、Space、Anchor 与 Transport
crates/history/       parhelion-history：泛型分支历史、checkpoint、squash、undo/redo 与恢复
crates/generic/       parhelion-generic：Generic 协议（Anchor、Artifact、Cascade、CascadeChain、Curve、CurveChannel、
                      CheckPipeline、ComputationView、ContentCache、DependencyGraph、
                      Intervention、Protocol、Repatch、StageGraph）与 pin_binding
crates/editing/       parhelion-editing：WarpProvider、OperationArchive、Track、Workspace、
                      Command、Resolve 与 Annotation；依赖 temporal、history
crates/svs/           parhelion-svs：pitch、pin、pin_lifecycle、pin_transfer、output、runtime_spec、
                      gestures、windowing、phonology、instances，以及 edit、intervention、score 边界
crates/app/           parhelion-app：面向编辑器的工程级 SvsSession、音符/时值/拆并用例、手调与重适配、历史投影
crates/host/          parhelion-host：生产宿主的纯参考适配（当前为稳定 digest 与 scope minter）
src/lib.rs            parhelion 门面：按原有模块路径重导出上述 crate

tests/common/         纯 JSON 解码/编码与通用回放器
tests/coord_warp.rs   CoordWarp dispatcher 与套件验收
tests/temporal.rs     Temporal dispatcher、fixture 与套件验收
tests/warp_provider.rs WarpProvider dispatcher、fixture 与套件验收
tests/history.rs      History dispatcher、fixture 与套件验收
tests/workspace.rs    Workspace dispatcher、fixture 与套件验收
tests/resolve.rs      Resolve dispatcher、fixture 与套件验收
tests/syllable.rs     Syllable dispatcher 与套件验收
tests/phonology_ref.rs PhonologyRef dispatcher、fixture 与套件验收
tests/pitch.rs        Pitch dispatcher 与套件验收
tests/windowing.rs    Windowing dispatcher、fixture 与套件验收
tests/pin.rs          Pin dispatcher、fixture 与套件验收
tests/pin_binding.rs  PinBinding dispatcher、fixture 与套件验收
tests/pin_lifecycle.rs PinLifecycle dispatcher、fixture 与套件验收
tests/pin_transfer.rs PinTransfer dispatcher、fixture 与最终断言验收
tests/output.rs       Output dispatcher、fixture 与最终断言验收
tests/runtime_spec.rs RuntimeSpec dispatcher 与套件验收
tests/gestures.rs     Gestures dispatcher 与套件验收
tests/generic.rs      Generic dispatcher、fixture 与套件验收
tests/anchor.rs       Anchor dispatcher 与套件验收
tests/grid_anchor.rs  GridAnchor dispatcher、fixture 历史与套件验收
tests/generation_graph.rs  GenerationGraph 历史引用与分支恢复验收
tests/curve_channel.rs CurveChannel dispatcher 与套件验收（通用曲线、注册表桶与多级链）
tests/vertical_slice.rs 跨层产品场景：编辑、手势、undo/redo、pin 冲突与 repatch

conformance/vectors/neumecore.json  签入的完整 721 条参考向量
```

依赖方向由 workspace 强制：temporal、history、generic 无内核依赖；editing 依赖
temporal + history；svs 依赖前四者；根 parhelion 只做门面重导出；host 只依赖
内核且不反向进入依赖链。核心代码不依赖 Tokio、文件系统、网络、UI 或异步运行时。
`sha2` 只属于 host crate；`serde_json` 只属于测试；生产内核不需要 JSON 也能使用。

## 3. 硬规则

1. **精确值**：Coord/Warp 层禁止浮点。坐标必须规范化为最简分数、正分母；
   零分母在公开边界返回标签错误。
2. **纯度**：编辑语义只消费和返回纯数据。probe、digest、provider、minter 等外部
   能力通过显式参数进入，不得偷读当前进程或全局状态。
3. **原子历史**：一个跨轨手势只落一条 History 边；失败不改状态，无变化不落边，
   查询只读。
4. **失败要显式**：不得静默纠错、丢弃冲突、重签或把 repatch 降级伪装成成功。
5. **不发明语义**：定义与检查冲突时先回到 NeumeCore；定理 > 检查 > 文档 > 直觉。
   `*Laws.lean` 用来理解规则为什么存在，不翻译证明。
6. **不做旧档兼容**：不读取 Equinox 工程文件，不要求 Elixir 环境，不承诺与旧
   Elixir digest 逐字节一致。

## 4. Conformance 工作流

每个 suite 按以下顺序推进：

1. 阅读 NeumeCore 对应定义和 `*Checks.lean`，列出新增 op、JSON 形状及 fixture。
2. 先扩展回放 dispatcher；未知 op、未知 fixture、错误参数形状必须明确失败。
3. 实现 Rust 纯数据与纯函数，再逐条回放 `op` 和 `trace` 的每一步。
4. 断言实际消费的 suite 条数，防止只实现一部分却误报通过。
5. 为定理表达但向量未覆盖的一般性质补 Rust 单元测试。
6. 更新 `README.md`、`docs/porting.md` 和必要的向量说明中的实际通过数。

禁止：

- 修改向量期望值来迁就 Rust 实现；
- 跳过不支持的场景或把 unsupported 当成功；
- 返回录制的 `expect` / `result` 代替真实内核调用；
- 让常规测试读取相邻 checkout、调用 Lean/Python/Elixir 或访问网络。

向量快照来自 NeumeCore 提交 `809a3e7`（Lean 4.36.0）。只有有意升级语义基线时，
才在 NeumeCore checkout 重新生成，并同步更新来源提交与全部受影响实现：

```powershell
lake build
lake exe neume_core --emit-vectors D:/CodeRepo/Qy/parhelion/conformance/vectors/neumecore.json
```

导出前参考侧必须 721/721 通过。不要为了让当前套件变绿而局部重导或裁剪文件。

## 5. 当前下一步

M7 已完整通过：`Generic` 61 条、`Anchor` 25 条与 `GridAnchor` 24 条；精确音高
基线已升级到 `Pitch` 14 条；随后曲线通道与模型输出阶段泛化基线（NeumeCore `809a3e7`）已接入，当前为 721/721（`CurveChannel` 26 条 op；`NoteContent.pitch`、
`PinNote.pitch` 与绝对音高曲线保存精确 `Pitch`，偏移通道保存精确 `Coord`，
应用层点视图携带 `PitchValue` 并由宿主在显示/音频/MIDI 边界显式投影）；
首个跨层纵向验收也已由
`tests/vertical_slice.rs` 2/2 通过。宿主 crate
已落地 HC-02（workspace scoped patch ID minter）与 HC-03（稳定 digest）。

当前产品应用层 crate `parhelion-app` 已暴露工程级 `SvsSession`：多轨与显式轨道地址
音符编辑、`retime_notes`/`delete_notes`/`split_note`/`merge_notes`/`drag_note_across`
与 `preview_gesture` 预检、全局速度写入（`set_tempo_milli_bpm`）、手调挂载/卸载/检查
（`PinHost` 显式端口）、`preview_repatch`/`apply_repatch`、越界音高手调显式比例重排
（单笔与多笔原子批次），以及历史投影（`history_nodes`/`snapshot_at`/`jump_to`），
不把底层命令、泛型或 History 重放暴露给 UI。内核 `History` 的 `undo`/`redo` 保持
NeumeCore 的数值游标扫掠定律，应用层不另造历史语义。

G5.4 已完成：应用层 `archive` / `from_archive` 提供纯宿主持久化边界，校验全部保留分支
及 checkpoint。编辑器 JSON v6 保存完整历史窗口与所有分支图引用，无原声库也能恢复
编辑状态和原签名手调；既有窗口压缩规则不变。G5.6 已支持显式选择生成事实归档与离线
查看/播放，归档独立于缓存，尚不自动归档手调底料。G5.5 已接入目标局部依赖核验、过期结果隔离与显式依赖/模板更换。
G5.7 已通过改词/换预测器/手调/分支/缺依赖重开/迟到结果的组合验收；当前编辑器 72 项及独立画布布局 2 项
测试全部通过，`clippy --all-targets -- -D warnings` 与 `--no-default-features` 检查通过。
下一步见 `demos/editor/graph-plan.md` 的 G6 / G7；GUI 与声卡人工验证仍待做。未发布的旧 JSON 格式不做迁移。
曲线通道与手调 UI 泛化（P3）的施工方案已落盘在 `docs/p3-curve-channel-ui.md`（在 `refactor/curve-channel-registry` 分支上继续施工，含命名空间约定、`find_for_payload` 冲突规避、各阶段任务与验收口径），新会话可直接按该文档接手。

桌面交互原型在独立 workspace `demos/editor`（直接调用 `parhelion-app` 与显式宿主端口，
用 Chimera 物理建模做主唱+和声多轨立体声即时试听与 48kHz 双声道 WAV 导出，支持工程 JSON
存取、IME 内联改词和确定性画廊/序列/交互事件回读）；它是宿主/UI 实验，不把 IO、音频、UI
或模型依赖塞回纯内核 crate。手调音高与音素时长（含拍点前的声母前发声 preutterance）通过
同一条时间规划/扭曲与曲线管线进入 Chimera 声道；对账单把方案与当前状态分离，跨音素角色的
机械改挂默认不勾选、须用户显式勾选确认。导览序列工具链位于 `demos/editor/tools/`
（神经 TTS 词边界时间表、母带切片紧挨 A/B、线性 EBU R128 混音与像素/音频 QA 脚本），
详见 `demos/editor/README.md`。保持 M1 至 M7 全绿；内核范围外不包含 UI、远程渲染或插件。

## 6. 提交前自检

- [ ] 上述 fmt、test、Clippy 三条命令全部通过。
- [ ] 新增 suite 的实际消费条数与文档一致。
- [ ] 没有浮点进入精确时间层，没有新增 `unsafe`。
- [ ] 没有新增绕过内核的运行时依赖或全局可变状态。
- [ ] 没有修改向量来掩盖失败，没有读取 Equinox 作为行为 oracle。
- [ ] 新注释和文档描述的是当前行为，而非计划中的旧状态。
