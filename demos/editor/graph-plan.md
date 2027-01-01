# Studio 双 DAG 计划

状态：G1–G5.7 已完成无头验收（接入 Chimera 六节点图）；G6 部分进行中，G7 未开始。GUI 与声卡人工验证仍待做。生成图内容归编辑器，轨道引用的历史语义由 NeumeCore 定义。接缝宿主机制已部分落地：图槽位 `delivery`（`{ kind, node, port }`）驱动内置手调经输出端口干预 overlay 合并进任意目标生产者输出端口（不占专用手调节点），`mandarin_overlay` 节点词表参数与 `sources` 来源端口映射支持按图 revision 隔离的来源 probe/digest（详见 `docs/application.md` 接缝小节）。

目标：选声库即用默认图；创作者能在工程里改图、重访修改前后的版本，并知道哪些手调需要复核。DiffSinger 是第二个使用者，不是图协议本身。

## 责任划分

| 对象 | 必须保留 | 可以重建 |
| --- | --- | --- |
| 用户操作图 | 用户输入、编辑事件、分支和来源引用，包括生成图的修改 | 某历史节点上的工程视图 |
| 生成图 | 声库模板的确切版本、工程实例的节点身份、参数、接线、资源引用 | 目标子图、拓扑序和执行计划 |
| 运行时 | 重现所必需但无法推导的输入，以及用户明确冻结的产物 | 能由确定输入重算的中间结果、缓存和服务实例 |

图修改属于用户操作；求值、缓存命中和重新推理不落历史边。轨道图引用修改与工程编辑共用同一会话历史游标（G5.1–G5.4 已落地）；生成图的依赖边不等于历史父边。重访不等于逐样本复现：模型不可用或结果不确定时明确报告，不偷偷换模型。

Lean NeumeCore 仍是编辑语义真值源。Orchid 系列只提供宿主架构参考；不移植 Zongzi 的固定邻域规则。若工程图事件超出现有历史契约，先提出语义缺口和验收案例，不在 Studio 仿造内核历史。

## G1–G5.7 已完成摘要

各阶段实现入口与已验证结论（不再重复施工清单）：

| 阶段 | 入口 | 已落地行为 |
| --- | --- | --- |
| G1 可编辑图 | `crates/editor-core/src/adapter/graph.rs` | 模板实例化为独立 `GraphInstance`，增删/替换/重接线经批量 `commit` 在私有副本校验后原子发布 `ChangeSet`，支持 `replay`；草稿不校验，提交校验端口、必填输入、环路等。 |
| G2 目标执行 | `crates/editor-core/src/adapter/execution.rs` | `DagSpec::compile` 校验整图并按目标反向裁剪；`Plan::execute` 解析注册表实现执行，共享上游单次计算，失败/取消不发布半成品。 |
| G3 缓存与两阶段检查 | `crates/editor-core/src/adapter/execution/runtime.rs` | 依赖传播待查状态，`preview` 允许覆盖短路但不裁决；`render_raw`/`check` 绕过覆盖用 `pin_binding::inspect_aligned` 比对原底料；节点缓存键含声明、实现、资源与实际输入。 |
| G3.5 / G4 Chimera 走图 | `crates/editor-core/src/pipeline/graph.rs`、`crates/editor-core/src/pipeline/phrase.rs` | 试听、WAV 导出与录制统一经 `run_pipeline` 编译轨道图（六节点：音素化、原始时长/手势预测、发声时间轴、手势投影、基底音高与物理合成；手调经 `PortIntervention` 端口 overlay 作用于输出端口，时长/音高合并复用缓存的原始规划产物）；时长改动复用原始规划。 |
| G5.1–G5.3 图引用与历史 | `crates/editor-core/src/adapter/`、`src/app/controller/graphs.rs` | 每声乐轨绑定可选 `(graph_id, revision)`，修改与撤销/分支重访走普通历史边；顶部基底唱法只改当前轨预测节点。 |
| G5.4 JSON v6 全历史 | `crates/editor-core/src/project/mod.rs`、`crates/editor-core/src/project/history.rs`、`parhelion-app` `archive`/`from_archive` | 保存保留窗口内全部分支、checkpoint、游标、原签名手调及所有历史分支引用的图；无原声库可恢复编辑，不重签手调；只读 v6，未发布旧格式不迁移。 |
| G5.5 依赖核验与隔离 | `crates/editor-core/src/adapter/dependencies.rs` | 节点 `dependency` 锁定实现与资源摘要，只核验目标依赖且热缓存不能绕过；外部词典按实际文本锁定；「执行依赖」显式换依赖落历史边；上下文变化取消并隔离迟到的渲染结果。 |
| G5.6 选择性生成归档 | `crates/editor-core/src/project/generated.rs` | 顶部「生成归档」逐项保留音素序列、基底曲线、时间表与单轨 PCM（内容寻址、独立于缓存），支持离线查看/播放；不充当 pin 证据、不自动重签或自动归档手调底料；f32 位模式内嵌 JSON。 |
| G5.7 组合验收 | `src/app/g5_7_tests.rs` | 无头覆盖改词→换预测器→手调→分支重访→移走声库重开→迟到结果隔离，不依赖声卡或线程时序。 |

用户操作说明（生成归档、执行依赖等）统一见 [README.md](README.md)。

**仍待决定**：用户手调所依据的原始生成结果是否自动归档长期保留（当前只支持显式手动归档）。归档不承诺逐样本重新合成，也尚无外置 blob 包。

## G6 · UI 重构与 UX 打磨（进行中）

产品方向：Parhelion／幻日只作为项目代号，不把幻日意象扩展成 UX 概念体系。界面用语围绕音乐编辑任务及实际状态，避免要求用户先理解品牌隐喻或内部 DAG／历史协议。G6 与整体 UI 重构一起推进，不是接入 DiffSinger 的硬前置。

历史抽屉已作为首个画布用例接入：`crates/graph-canvas-core` 计算森林行列布局与可见范围（不依赖 egui），`src/ui/roll/history.rs` 用历史父边投影分支、缓存卡片音符条带并支持点击只读预览。生成图的节点/端口/连线编辑与缩放仍待实现。

- [ ] 梳理创作流程、信息层级和一致用语：编辑音符与歌词、选择声库、调整演唱、试听、处理不适用手调、重访历史与保存工程。
- [ ] 明确区分当前编辑对象、当前查看版本和当前试听来源；用户能区分自己的输入、生成结果和待处理问题。
- [ ] 默认展示声库和常用参数，按需展开节点、端口、诊断、受影响范围与执行记录；节点视图服务于具体任务，不作默认入口。
- [ ] 统一选择、预览、应用、撤销、进度与失败反馈；先用关键任务原型验证，再落实视觉样式及代码重构。
  （前置已落地：DAG 节点算子改由各 `AcousticAdapter` 注册与校验 `StageNodeSpec.params`，图参数修改统一走
  G1 `Edit::Parameter` → `edit_graph` 一次提交并预检参数 schema；顶栏声道体格与基底唱法都走图历史。G2P 作为
  `chimera.phonemize` 独立 Step，词表/上下文消歧与 pin probe 由同一 Chimera 实现提供，见 `docs/g2p-dag-step-plan.md`。）
- [ ] 所有图写入走 G1，不另写连线规则；UI 与无头 API 完成相同替换得到相同图和检查结论，拖动布局不触发推理，无效连线不破坏可用版本。
  （接缝子集现状记录：Inspector「声库」页签默认展示当前轨道声库与手调交付，正式「为当前轨道启用手调接口」通过 `SessionController::bind_track_seam_template` 在候选图归档上预检，把模板替换与推荐接缝绑定合成 1 条历史边，不新增轨道/音符，旧 revision 保留且一次 undo 恢复；高级接线的草稿绑定走 `SessionController::bind_track_seam`、保留 routes 换图走 `set_generation_graph`。无头指针测试覆盖正式操作不新增 Demo 内容、旧分支/手调签名保留及 UI/API 检查结论一致，但通用节点/端口连线画布 UI 仍未完成，故本项复选框保持未勾选。原「装载接缝演示」已退出日常 UI，`src/app/seam_demo.rs` 的新轨、5 条历史边与 4 个兄弟 revision 仅作为 `demo-harness` 活跃时高级接线中的自动化验收夹具及 Rust 测试 fixture，`tools/seam_play_accept.py` 先断言普通视图无 Demo 再进入夹具。同时已完成五项语义收口：节点级 `verified_identity_for` 与 `commit` 词表依赖同步、宿主类型改名 `GraphBoundarySpec` 与唯一纯校验 `check_track_boundary_binding`、自定义曲线 `ChannelSpecSignature` 防同 id 偷换、宿主 v6 缺 `seam` 键宽容读（向量编解码不变）、演示非破坏可撤销。）
- [ ] UX 验收覆盖首次选声库并试听、修改后比较、手调冲突处理、历史重访和缺依赖恢复。

### G6 注意事项：pin 挂点、`pin → target` 因果与 UI 探针边界（已确认方向）

后续 pin / probe 落地按这个方向推进；交互示意存档见 [`docs/pin-probe-dag.html`](../docs/pin-probe-dag.html)（纯 HTML + SVG，无外部依赖，可切换两种挂点与失配状态）。

**线型与职责约定**：

- **实线 = 数据流**：即 DAG 端口之间的数据边（`DagEdge`）及外部乐谱输入（`Score` / 速度映射等喂给 `from_request` 口的数据）。执行图内只有纯计算节点与静态参数，不为 pin 摆 `*_pins` 专用算子节点。
- **`pin → target` 虚线 = 因果**：不是数据输入线、不传数据、不对应任何 DAG 节点或边。它表达「这颗钉在某个宿主上的 pin，因果地作用在 target（图上的**生产者输出端口**，并对该端口的全部扇出下游一致生效）上」。**挂点（pin 依附、用来定底料的对象）与 target（虚线指向的作用输出端口）是两个不同的概念，不要混为一个字段。**
- **UI 观测探针（tap / observer）= 只读观测**：从输出端口 `(node, port)` 取干预前/后双切面产物（全图渲染后读 `PipelineOutput.inner_port_outputs` / `port_outputs`，或局部调 `evaluate_port` 取 `PortEvaluation { inner, effective, .. }` 只跑到目标子图），交给**用户/扩展自己写的 UI 组件**（代码级按类型注册绘制回调，不绑死 egui）展示，如原始/生效曲线对比、波形、Mel 频谱。探针不改端口值、不进历史、不做 pin 有效性判定，也不需要往图契约或 Lean 里预声明一张 `probes` 表。注意区分 **内核语义 probe**（G2P 音素可表达性探测与模型错误归因）与给用户看的 **UI 观测探针**，二者不是一回事。

**pin 的两种挂点（底料归属）**：

1. **挂在乐谱语义源上（`Score` / `tempo_map`）**：须区分两种形态——① **挂在 `Score` 音符上、渲染时经 `tempo_map` 投影到物理时间**（对应现有 `PinBase::ScoreRegionV1`，修改速度段只重投影时间而不使底料失配）；② **直接以 `tempo_map` 或拍位区间为底料/锚点**（需要时在乐谱语义体系内扩展脱离单 `note_id` 的区间/时间轴锚点表达，不新建平行 pin 体系）。
2. **挂在上游生成的原始数据通道下**：底料是上游算子产出的 **干预前原始产物（`inner`）**（不局限于 G2P 音素，可以是上游曲线、特征或其他原始输出通道）；上游 `inner` 产出变化即底料失配。其内核真值原型是已落地的 **`PinPayload::ModelOutputV1` / `OutputPin` / `OutputBase`**（`crates/svs/src/output.rs`，配合 `pin_binding`）而非 `PinBase::PhonemeCorrespondenceV1`（后者只含音节结构与 `phonology_digest`，不含物化上游产物值）；后续直接泛化并接入 `OutputPin` 体系，不在宿主侧另造语义。

**核对默认、容差与级联/组合边界**：

- **精确 `base_digest` 比对只是当前工程默认，不是 pitch 本体的专属铁律**。哈希摘要不可逆，天然只能精确相等（省事、无 epsilon 选择、无容差传递性问题）；不要为了「pitch 本体零容忍」在 Lean 或内核里写特殊分支。
- 若未来需要容差，直接复用内核**底料值比较层**（`OutputPin.feature: Some((reference, tolerance))` + `OutputStageSpec.feature_accept` / `PinBinding.Adapter.accepts(expected, observed)`），绝不对哈希字符串加容差，也不把原始浮点误差写入身份（神经上游须在提取底料前做固定精度规范化量化 + RNG seed 锁定，或保存按音符/区间切片的局部参考值与精确 `Coord` 容差）。`Intervention.realize` 的「非 `matched` 不落地」原则不变。
- **同层不连坐、跨阶段按因果传播**：同层各 pin 独立检查、独立失配，健康 pin 继续生效（沿用 `Effective` 非致命部分存活）；但若上游端口被健康 pin 改动导致下游节点的 `inner` 原始产出变化，挂在下游原始通道下的 pin 必须按新 `inner` 重新核对并在底料变化时失配（对齐内核 `OutputStageSpec.upstream_blockers` 级联语义）。
- **未物化/缺模型显式态**：历史预览（`inspect_pins_at`）或缺模型打开工程时，若上游原始通道尚未物化或执行依赖不可用，上游通道 pin 必须显式报告未核验/上游不可用（对齐 `OutputPacket.available == false`），既不静默生效、也不伪装为 `BaseChanged` 误导 repatch。
- **单端口多干预有序叠加**：当多条因果干预作用于同一生产者输出端口时，执行层按确定顺序串联 `Merge` 链（复用缓存的 `inner_outputs`），`Override` 仅允许作为链首短路上游后接 `Merge`；若同一端口出现非首位 `Override` 冲突，编译期显式拒绝，不静默覆盖。

**与当前实现（`358ebfa` 端口干预 overlay）的关系与 G7 施工检查点**：

- 当前 `delivery`（`{ kind, node, port }`）+ `Plan::compile_intervened` 已经把「外部手调作用于哪个端口、节点本身不感知 pin」解耦落地，执行层已补齐 **`inner` / `effective` 双输出切面**（`Execution.inner_port_outputs` / `port_outputs`、`PortEvaluation`、`PipelineOutput.inner_port_outputs`）与**单端口有序多干预栈**（`PortInterventions::push`）。但宿主 `GraphBoundarySpec` 尚未把 **挂点（底料来源/乐谱锚点）** 与 **target（因果作用输出端口）** 显式分开建模，仍把 `delivery` 绑定到内置三枚举；后续深化时先补这层区分（尤其「挂在 Score、作用在下游端口」时挂点 ≠ target），不要默认挂点即合并点。
- G7 接入 DiffSinger / 其他声库服务时：① 将 `GraphBoundarySpec` 的 `delivery` 与 `sources` 从 Chimera 内置三通道特化泛化为按 `value_schema` + `PortType` 注册的端口合并器（merger）与底料提取器（extractor），同步承接 P3 自定义标量曲线并支撑「A 声库 foo 接 B 声库 bar」的跨引擎逻辑槽路由；② 若允许 pin 挂在上游生成通道下作底料，宿主按指定历史 `graph_ref` 复现/切片目标端口的 `inner` 原始产物并经规范化后交给内核 `OutputPin` / `pin_binding` 裁决（复用目标子图编译与缓存，不可用显式报告，不用缓存外旧结果冒充）；③ DiffSinger 的典型观测产物（如 Mel spectrum）如需给用户看，走 UI 观测探针「端口双切面 + 用户注册的频谱查看组件」即可，不侵入图拓扑与 pin 生命周期。

每批改动在 `demos/editor` 跑 `cargo fmt --all --check`、`cargo test --offline` 与 `cargo check --no-default-features --offline`。

### G6 特性 · 工程时间轴：变速、变拍与历史（无头验收已完成，GUI/声卡人工验证待做）

`SvsSession` 已开放 `set_tempo_at_milli_bpm` / `remove_tempo_at`（`set_tempo_milli_bpm` 委托 tick 0）与 `set_time_sig_at_bar` / `remove_time_sig_at_bar` / `set_time_sigs`，全部经 `SvsCommand` 落 `History` 边并沿用内核校验；`TimelineSnapshot.time_sigs` 投影拍号事件，`TempoMap` / `MeterMap` 提供精确 tick↔秒与小节↔tick 映射，`timeline_changes_at` 供历史卡片读取位置与新旧值。编辑器顶栏 BPM 拖动仍写 tick 0（松手一次提交），拍号按钮（显示当前位置拍号）打开时间轴窗口编辑分段速度与小节拍号；标尺/画布网格/小节编号/播放时间码按当前 `MeterMap` 计算；试听、显示曲线与 WAV 导出经 `RenderTempoMap` 使用同一份分段速度映射（试听倍率缩放有效速度，不写工程历史），音符 tick 不随变速/变拍重写。JSON v6 已验证非零 tick 速度、`SetTimeSigs` 与多分支往返一致。

- [x] 提供工程级速度与拍号事件的查询、增删改（速度按 tick、拍号按从 1 开始的小节号定位），沿用内核校验，明确拒绝非法修改。
- [x] 标尺显示变化点，网格、小节编号与播放位置按当前版本时间轴计算；试听和 WAV 导出使用同一份分段速度映射，变拍不直接改写音符 tick。
- [x] 历史卡片显示事件位置和变更前后的值；撤销、重做、分支预览及 JSON 重开后事件、标尺与实际发声时序一致。

验收场景：第 1 小节 4/4、120 BPM，第 5 小节改 3/4，第 6 小节起改 90 BPM。TPQN 480 下第 6 小节起点为 tick 9120；跨变速点前后各 480 tick 的音符持续 `1/2 + 2/3 = 7/6` 秒（试听倍率 100%）。从改速前另开分支，重开后两支互不串用速度。

## G7 · DiffSinger 声库与服务

- [ ] 先用模拟服务验证资源绑定、按需启动、取消、故障恢复与不同工程间的状态隔离，再选一个授权声库验证真实推理。
- [ ] 预制图可独立请求分析和合成；逻辑阶段允许在服务内合并执行，不要求中间张量逐个跨进程传输。
- [ ] 验收：加载默认图、独立分析、手调后合成、换节点、重开工程；缺模型时仍能打开和检查工程，不能静默回退到 Chimera。
