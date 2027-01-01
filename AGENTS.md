# AGENTS.md — Parhelion 冷启动协议

> 面向后续 coding agent。产品概览见 `README.md`，应用层调用契约见 `docs/application.md`，
> 不可丢失的领域规则见 `docs/semantics.md`。

## 0. 一句话定位

Parhelion 是 Neume 编辑范式的 Rust 纯内核。**Lean NeumeCore 是唯一语义真值源**；
Equinox 只用于了解产品背景，不参与行为裁决、向量生成或常规构建。

内核不包含 UI、渲染执行器、音频、Python/ONNX、插件运行时或具体工程文件格式。
不要为了让程序“跑起来”把这些职责塞进内核。桌面原型在独立 workspace `demos/editor`，
属于宿主/UI 实验，不改变内核依赖边界。

## 1. 验收命令与当前基线

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

若 `cargo` 是 rustup proxy，可省略 `rustup run 1.91.0`（本机 Scoop cargo shim 不是）。
`--offline` 要求依赖已获取，首次构建仍需可用的 crates.io registry。

当前 NeumeCore 向量基线 **737/737**（23 个 suite，含 `Seam` 16 条；来源提交
`f3a6aa44b1c803cc11147d16d69669be70792119`），另含 Rust 单元测试、应用层集成测试与
`tests/vertical_slice.rs` 的 2 条跨层场景。向量元数据见
`conformance/vectors/README.md`，分项条数以各回放测试断言为准（文档不重复抄录易漂移的计数）。

## 2. 目录与依赖边界

```text
crates/temporal/    parhelion-temporal：精确 Coord、Warp、Op、Space、Anchor、Transport
crates/history/     parhelion-history：泛型分支 History、checkpoint、squash、undo/redo
crates/generic/     parhelion-generic：Generic 协议（Anchor、Curve/CurveChannel、CheckPipeline、
                    DependencyGraph、Intervention、Repatch、StageGraph 等）与 pin_binding
crates/editing/     parhelion-editing：WarpProvider、OperationArchive、Track、Workspace、Command、Resolve
crates/svs/         parhelion-svs：pitch、pin、pin_lifecycle、pin_transfer、output、runtime_spec、
                    gestures、windowing、phonology、instances、seam 等
crates/app/         parhelion-app：工程级 SvsSession 窄用例、手调/重适配、历史投影与 archive
crates/host/        parhelion-host：纯参考适配（SHA-256 digest 与 workspace patch ID 铸造）
src/lib.rs          parhelion 门面：按模块路径重导出上述 crate

tests/common/       JSON 解码/编码与通用回放器
tests/<suite>.rs    各 NeumeCore suite 的回放 dispatcher 与验收（如 curve_channel.rs 对应 CurveChannel）
tests/vertical_slice.rs  跨层产品场景：编辑、手势、undo/redo、pin 冲突与 repatch
conformance/vectors/neumecore.json  签入的完整 737 条参考向量
```

依赖方向由 workspace 强制：temporal、history、generic 无内核依赖；editing 依赖
temporal + history；svs 依赖前四者；app、host 只依赖内核门面且不反向进入依赖链。
核心代码不依赖 Tokio、文件系统、网络、UI 或异步运行时。`sha2` 只属于 host crate；
`serde_json` 只属于测试；生产内核不需要 JSON 也能使用。

## 3. 硬规则

1. **精确值**：Coord/Warp 层禁止浮点。坐标必须规范化为最简分数、正分母；零分母在公开边界返回标签错误。
2. **纯度**：编辑语义只消费和返回纯数据。probe、digest、provider、minter 等外部能力通过显式参数进入，不读进程或全局状态。
3. **原子历史**：一个跨轨手势只落一条 History 边；失败不改状态，无变化不落边，查询只读。
4. **失败显式**：不得静默纠错、丢弃冲突、重签或把 repatch 降级伪装成成功。
5. **不发明语义**：定义与检查冲突时回到 NeumeCore（定理 > 检查 > 文档 > 直觉）；`*Laws.lean` 只用于理解，不翻译证明。
6. **不做旧档兼容**：不读取 Equinox 工程文件，不要求 Elixir 环境，不承诺与旧 Elixir digest 逐字节一致；编辑器未发布旧 JSON 格式也不迁移。

## 4. Conformance 工作流

新增或升级 suite 时按顺序推进：

1. 阅读 NeumeCore 定义和 `*Checks.lean`，列出新增 op、JSON 形状及 fixture。
2. 扩展回放 dispatcher；未知 op、未知 fixture、错误参数形状必须明确失败。
3. 实现 Rust 纯数据与纯函数，逐条回放 `op` 和 `trace` 的每一步，并断言实际消费的条数。
4. 为定理表达但向量未覆盖的一般性质补 Rust 单元测试。
5. 若向量基线变化，更新 `conformance/vectors/README.md` 与 `AGENTS.md` §1 的总基线。

禁止：

- 修改向量期望值来迁就 Rust 实现；跳过不支持的场景或把 unsupported 当成功；
- 返回录制的 `expect` / `result` 代替真实内核调用；
- 让常规测试读取相邻 checkout、调用 Lean/Python/Elixir 或访问网络。

向量快照来自 NeumeCore 提交 `f3a6aa44b1c803cc11147d16d69669be70792119`（分支 `feat/seam-schema`，
Lean 4.36.0）。只有有意升级语义基线时才在 NeumeCore checkout 重新导出（先保证参考侧 737/737 通过，不局部裁剪）：

```powershell
lake build
lake exe neume_core --emit-vectors D:/CodeRepo/Qy/parhelion/conformance/vectors/neumecore.json
```

## 5. 当前进展与下一步

内核与应用层基线已闭合：HC-02/HC-03 已落地，`parhelion-app` 暴露 `SvsSession` 窄用例
（多轨与音符/时值/拆合、手调与 repatch、显式比例重排、速度写入、历史投影与 `archive`
持久化），内核 `History` 的 undo/redo 保持数值游标扫掠定律。详细 API 契约以
`docs/application.md` 为准，不在此处重复维护方法清单。P3 曲线通道与手调 UI 泛化已完成：
`SvsSession` 支持自定义标量曲线注册表与按 channel 解析的检查/lowering/repatch（`PinDraft::Curve`、
`scalar_points`、`lowered_curve`，契约见 `docs/application.md` 自定义曲线小节）；编辑器提供
`ScalarCurveMeta` 驱动的底部自定义泳道、Inspector/对账/重排按 channel 隔离与栅格化采样
（`demos/editor/src/ui/curve_channels.rs`、`demos/editor/crates/editor-core/src/audio/curve.rs`），自定义 spec 由宿主在恢复存档后重装。
接缝绑定与来源槽 pin 底料已在应用层与编辑器宿主落地：`SvsSession` 提供 `set_track_seam` / `bind_track_seam` 原子历史窄用例，
`PinHost` 新增 `seam_schema_for` / `source_phonology` / `source_phonemes` 可选端口（显式来源不 fallback、按来源隔离 probe 与 digest、
`inspect_pins_at` 按历史 `generation_graph` 解析 schema、多来源 repatch 一次原子提交）；编辑器 `DagSpec` 可选声明 `seam`
（`editor-core/src/adapter/seam.rs` 可 serde 镜像），工程 JSON v6 的 `SvsExtras` 编解码含 `seam`。宿主区分表单严格绑定与探索换图：
`SessionController::bind_track_seam` 要求目标图声明 seam 且 `check_compatibility` 通过才落边；单独 `set_generation_graph`/`edit_graph`/
`replace_template` 允许在接缝不兼容时保留存量 `TrackSeam`/pin 落 1 条边，`inspect_pins`/`inspect_pins_at` 按单 channel 规则区分全局/局部失配
（`SeamIncompatible(Vec<SeamIssue>)`、`SeamSchemaUnavailable`、`SeamChannelUnrouted`）返回非致命报告，健康路由仍生效，`upsert_pins` 对失配目标渠道在提交前拒绝。
S1 已落地并升级为端口干预 overlay（不改 Lean，复用 `check_engine` 的 `PortRef`/`Bindings` 类型）：图槽位宿主扩展 `delivery`（不进内核）现为 `{ kind, node, port }`，指定目标**生产者输出端口**及期望 `port_type`（不限节点 id/kind，不再绑定 `*_pins` 消费节点）；`project_seam_delivery` 输出逐渠道状态与 `deliveries`（`PortRef` 绑定表），`RenderJob.port_deliveries` 与 `chimera_stages::build_pin_port_interventions` 将其转为 `execution::PortIntervention`（`Override` 短路 / `Merge` 合并闭包）经 `DagSpec::compile_intervened` 作用于输出端口，下游沿普通边读合并后值。`Plan`/`Execution` 分离缓存 `inner_outputs`（原始产物）与 `outputs`（生效产物）并暴露 `port_outputs` 端口产物表，`PipelineOutput.port_outputs` 与 `DagSpec::evaluate_port` 供纯 `editor-core` 探针按 `(node, port)` 取值（零 egui、不进 History）。Chimera 默认图为 6 节点（移除 `pitch_pins`/`duration_pins` 专用节点，`duration_predict.raw` 直接出 `DurationPlan`），`Controls` 不再携带手调桶；非致命 `Effective` 部分生效保留（不用 `run_check_with` 整批否决）。共享单渠道解析公开为 `parhelion_app::resolve_seam_channel_source`；投影缓存 key 纳入图引用与解析出的 seam schema 并在失效时联动 `curves`/`receipt`；打开工程改为在 `refresh_caches` 前先装好图档案。
S2 已落地：`chimera.phonemize` 节点支持自包含纯数据参数 `mandarin_overlay`（`ExtraValue::Text` TSV，full+builtin+该参数且不叠环境词典，节点 DAG G2P 与来源 probe 共用 `g2p_track_with_lexicon` 与内容哈希缓存词表），窄化 `phonology_digest_for_node` 只含词表内容哈希与 G2P 版本戳；宿主 `GraphBoundarySpec.sources`（`SeamSourceSpec { name, node, port }`）绑定逻辑来源到 `Phonemes` 端口；`PinHost.source_phonology`/`source_phonemes` 回调新增 `Option<GenerationGraphRef>` 参数，`Editor::pin_host` 按传入 `graph_ref` 解析对应图 revision 的来源节点词表与 probe（历史 `inspect_pins_at` 不串源）。
S3 已落地：Inspector 第三个「声库」页签（`InspectorTab::Seam`）默认展示当前轨道声库与手调交付，正式「为当前轨道启用手调接口」经 `SessionController::bind_track_seam_template` 在候选图归档预检后把模板替换与推荐接缝绑定合成 1 条历史边，不新增轨道/音符、保留旧 revision 且一次 undo 恢复；高级接线提供本地 `SeamPanelDraft` 表单（改 routes/目标图不落 History）、原子绑定（`bind_track_seam` 严格预检失败保留草稿）、仅换图探索（`set_generation_graph` 保留已提交 routes，支持先换图再修线两步）、解绑接缝、陈旧草稿保护（`user_edited` + `opened_pin` 防偷换游标，按钮点击走 `StaleHistory` 拒绝）与历史预览只读；`GraphArchive::revision_refs` 供目标图枚举；自动化 hit rect（`seam_*`）与 `debug_ui_state.seam` / `model` 扩展字段回读已由无头指针测试覆盖。
五项语义收口已落地（不改 Lean 与向量回放严格度）：1) `Stage::verified_identity_for(node)` + `GraphInstance::commit` 对含/改 `mandarin_overlay` 参数节点的 `dependency` 派生同步，使执行资源锁与实际词表哈希一致；2) 宿主 `GraphBoundarySpec`（替代 `SeamSchemaSpec`，JSON 键不变）+ 唯一纯校验 `check_track_boundary_binding`，`SessionController` 与 UI 草稿预检共用；3) `SvsSession` `ChannelSpecSignature`（纯字段 + `matches`/`describe`/`expressible`/`lower` 样本指纹）拒绝同 custom/builtin id 偷换闭包语义，换语义须换 channel id；4) 宿主工程 JSON v6 `SvsExtras.seam` 缺键按 `None` 解码（编码仍显式输出、`version`/未知字段/载荷签名严格且不调 `PinHost`），向量回放解码器保持严格；5) 原独立演示轨已退出日常 UI，仅在 `demo-harness` 活跃时作为高级接线中的自动化验收夹具保留（新轨落 5 条可撤销边，不替换 session、不清原轨道/图档案，连续 undo 回 `demo_before_pin`）；`--no-default-features` 构建不包含该模块，真窗脚本 `demos/editor/tools/seam_play_accept.py` 先验证普通页无 Demo 再进入夹具。

未完成工作：

- **Studio G6 / G7**：见 `demos/editor/graph-plan.md`（G1–G5.7 已完成无头验收，JSON v6 持久化、
  目标依赖核验、选择性生成归档已接入；G6 的历史画布与工程时间轴变速/变拍编辑已落地，DAG 算子注册、
  节点 `params`/`Edit::Parameter` 参数手势与 G2P 独立 Step（含 pin 轨道级 probe 归图）已落地
  （`chimera-refactor` 前置），节点/端口连线编辑 UI 与 G7 DiffSinger 待做；GUI 与声卡人工验证待做）。编辑器功能与工具链用法见
  `demos/editor/README.md`（独立 workspace，可用 Chimera 物理建模多轨试听与 48kHz WAV 导出，
  支持 IME 改词与 `--gallery` / `--play-ctl` 确定性回读）。

## 6. 提交前自检

- [ ] §1 的 fmt、test、Clippy 三条命令全部通过（改动涉及 `demos/editor` 时另跑该 workspace 的 fmt/test/clippy）。
- [ ] 文档只描述当前行为；向量基线若有变化已同步 `conformance/vectors/README.md` 与 §1。
- [ ] 没有浮点进入精确时间层，没有新增 `unsafe` 或绕过内核的运行时依赖/全局可变状态。
- [ ] 没有修改向量掩盖失败，没有读取 Equinox 作为行为 oracle。
