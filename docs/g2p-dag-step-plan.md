# G2P 独立 DAG Step 与声库参数手势统一（chimera-refactor 前置）

> 状态：**已按本方案在独立分支 `refactor/g2p-dag-step` 落地**（方案文档 `3f4b6b7`、Commit A `981d8c2`、
> Commit B `606aad5`，及多音字 UI 与文档收尾提交），作为后续 `chimera-refactor` 的前置。
> §1 为施工前现状核对快照（用于理解动机），当前行为以代码、`demos/editor/README.md` 与
> `docs/application.md` 为准。
>
> 落地接口与下文设计的两处命名差异（以代码为准）：
> - `PinHost.phonemes` 字段类型为别名 `TrackPhonemeProbeFn<'a>`（内部为
>   `Arc<dyn Fn(&str, &[NoteView]) -> TrackPhonemeProbe + Send + Sync + 'a>`，入参音符用带 id 的 `NoteView`）；
> - `AcousticAdapter::probe_track_phonemes` 的 `notes` 参数同为 `&[parhelion_app::NoteView]`；
> - 轨道级 `TrackPhonemeProbe` 除 `model_errors` 外还带 `failed_notes` 表，供 app 层精确把失败音符的
>   可表达性 `UnknownNote` 标签改写为对应原因的 `ModelProbe`。
>
> 核心定位（所有者原话归纳）：**声库决定需要哪些数据、以及数据怎么变成音频的 DAG 声明**；G2P 就是
> 这份 DAG 里的一步（`Score → Phonemes`），不是编辑器层的全局预处理函数，也不另建通用 G2P provider
> 实体。runtime / adapter 提供各节点 `kind` 的算子与轻量 probe 实现。

## 0. 拍板结论与边界

1. **方案甲**：声库模板（现有 `Template` / `DagSpec`）声明图拓扑、节点 `kind`、端口输入输出、节点
   参数 `params` 与锁定资源 `dependency`；runtime（`AcousticAdapter`）提供按 `kind` 注册的算子
   实现（`Stage<Value>`）与对应 G2P 节点的 pin probe 能力。
2. **统一参数手势**：图节点的运行参数统一走 `StageNodeSpec.params`（`BTreeMap<String, ExtraValue>`），
   由各算子声明并校验参数 schema（拒绝未知键、错误类型、非法枚举值、非有限浮点）；修改参数统一走
   G1 已有的 `Edit::Parameter { stage, key, value }` → `SessionController::edit_graph` 一次提交落一条
   工程历史边（可撤销/重做、分支隔离、JSON v6 保存）。
   - **双源优先级**：图节点 `params` 里有该键 → 用图节点参数；未写该键 → 用宿主请求默认值
     （如 `RenderJob.body`），兼容 `params` 为空的已存图。不双写、不冲突。
   - **手调 pin 值不进 `params`**：`duration_overrides`、`pitch_offsets`、`score_pitches` 是手调 pin
     的 lowering 投影，继续走手调 pin 自身的挂载/修改/撤销用例（避免和 `Workspace` 上的 pin 双写身份）；
     在算子内部只作为本次渲染的输入上下文（`controls` / `context()`，进缓存键但不进图声明）。
   - **`ExtraControl` 占位输入端口**：为兼容已存图的 `node.inputs` 数组严格比对，现有 Chimera 图的
     `voice_body` / `pitch_engine` 等 `ExtraControl` 端口声明**保留不动**，但节点参数读取以 `params`
     为准（未设时回退请求默认），不再靠 `ExtraControl` 旁路覆盖参数。
   - **顶栏演唱参数手势统一**：现在「基底唱法」已经走 `edit_graph`（`Edit::Replace` 换 `kind`），而
     「音色体格 `voice_body`」直接改 `playback.voice_body` 不落历史——把 `voice_body` 改为通过
     `Edit::Parameter` 批量更新 `duration_predict` 与 `vocal_tract_render` 的 `params["voice_body"]`
     （同一批次一次 `edit_graph` 提交、一条历史边），显示也从当前轨图参数投影（fallback 到
     `playback.voice_body`）。预览历史版本时两个下拉都禁用编辑。
3. **保护已存工程兼容**：
   - 保留 `"chimera.phonemize"` 节点 `kind` 与 `score`（`from_request: true`）/ `phones` 端口名及
     `PortType::Score` / `PortType::Phonemes`；默认 8 节点拓扑与 JSON v6 格式不变。
   - G2P 节点的 `label` 可更新为「歌词 → 音素（G2P）」（算子 `validate` 不比对 label）。
4. **不碰内核 crate、不动 721 向量、不动 `Cargo.lock`、不加新依赖、禁 `unsafe`**：
   - `PinBase` 已是纯输入事实（`GroupFact` = lyric / explicit_phonemes）+ `phonology_digest`，不改。
   - 内核 `NotePhonemes` oracle（`Fn(&str) -> Option<Vec<Ph>>`）与 `ProbeInput.model_errors` 都是
     现成的内核契约，只改 `crates/app` 的 `PinHost` 端口和 `pins.rs` 适配。
5. **用户的测试歌不入代码/默认场景**：不自动注入示例、不动用户的歌词 JSON；测试里的字表覆盖断言
   直接用普通字符串字面量写在测试代码中，不读 `target/` 或 `target-port/` 文件。

## 1. 现状关键事实（改造前核对快照）

- `AcousticAdapter`（`demos/editor/src/adapter/mod.rs:363-380`）目前只有 `id` / `display_name` /
  `dag_spec` / `extra_inputs` / `voicebank_digest` / `phonology_digest` /
  `supported_curve_channels` / `render_waveform`，**没有提供算子或 probe 的方法**。
- `SessionController`（`demos/editor/src/app/controller.rs:16-19`）只有 `track_graphs` 与 `session`
  两个字段；`new` 里（`controller.rs:23-26`）临时建了 `AdapterRegistry` 注册 `ChimeraAdapter` 后
  直接丢弃。
- `run_pipeline`（`media/pipeline/graph.rs:149`）内部硬编码 `ChimeraAdapter::new().dag_spec()` 模板和
  `operators(job, &template)`（`graph.rs:219`）拼算子表；`Operator`（`graph.rs:214`）在 `run` 里对
  `schema.kind` 做中央 `match`，`validated` 强制 `params` 为空，`verified_identity` 写死调
  `dependencies::installed(self.schema.kind)`。
- `dependencies.rs` 的 `installed()` 硬编码只认 11 个 `chimera.*` kind；`phonology_digest()`（82-93）
  与 `voicebank_digest()`（71-80）混入了 `builtin-executable`（整个 `current_exe` 哈希），导致任何
  无关代码重编译都会改变 pin 底料摘要。G2P 节点资源里已有 `mandarin-overlay` 哈希。
- `PinHost.phonemes`（`crates/app/src/pins.rs:195`）是 `&dyn Fn(&NoteContent) -> Option<Vec<String>>`
  单音符无上下文回调；`pins.rs:529` 的 `phonemes_closure` 在 5 处（707、785、1168、1305、1349）使用；
  `pins.rs:793` 与 `870` 给内核传了硬编码 `&ProbeInput::default()`（丢弃了 `model_errors` 通道）。
  内核 `duration_curve.rs:54-55` 在音素长度为 `None` 时返回 `UnknownNote`（会误报音符不存在）。
- 词典现状：`mandarin_builtin.tsv` 仅 156 行；`default_syllable`（`audio/phonetics.rs:188`）逐字
  调 `lyrics_in` 取首音节、查不到兜底唱 `"a"`、且每音符重建一次词典 HashMap。Chimera 源码
  checkout 自带 `public/data/mandarin.txt.gz`（解压 478,593 字节，26,712 单字 + 8,941 词组，
  mozillazg MIT 数据，许可证 `MANDARIN-PINYIN-LICENSE.txt` 在同目录），目标测试歌词的 13 个
  汉字在现词表 0 命中、在全量词表 13/13 命中。

## 2. 接口设计（具体签名）

### 2.1 `AcousticAdapter`（`demos/editor/src/adapter/mod.rs`）

新增方法（给默认实现以免破坏测试里的 `DummyUtauAdapter`）：

```rust
/// 注册本引擎命名空间下的 DAG 节点算子到统一 Registry（kind 以引擎前缀区分）。
fn register_stages(&self, _job: &RenderJob, _registry: &mut Registry<Value>) {}

/// 查询本引擎节点 kind 当前已安装依赖 Identity；非本引擎 kind 返回 Ok(None)。
fn installed_dependency(&self, _kind: &str) -> Result<Option<Identity>, String> {
    Ok(None)
}

/// 校验图节点的端口/参数 schema（不校验 dependency 锁定，供改图提交前预检使用）。
/// 不认识的 kind 返回 Ok(false) 表示不归本引擎管。
fn validate_node_spec(&self, _node: &StageNodeSpec) -> Result<bool, String> {
    Ok(false)
}

/// 轻量 G2P probe：不跑模型、不消费手调 overrides，按该图实例的 G2P 节点产逐音符音素序列。
fn probe_track_phonemes(
    &self,
    track_id: &str,
    notes: &[parhelion_app::NoteContent],
    graph: &crate::adapter::graph::GraphInstance,
) -> parhelion_app::TrackPhonemeProbe {
    parhelion_app::TrackPhonemeProbe::unsupported(track_id, "该引擎未提供音素 probe")
}
```

- `AdapterRegistry` 增加方法：
  - `build_stage_registry(&self, job: &RenderJob) -> Registry<Value>`：遍历全部已注册 adapter 调
    `register_stages`（key 冲突直接报错或编译期已有 `insert` 覆盖风险——用收集 `Result` 或先校验
    无重复 `kind`：改成返回 `Result<Registry<Value>, String>`，重复 kind 显式报错）。
  - `installed_dependency(&self, kind: &str) -> Result<Option<Identity>, String>`：问各 adapter，
    多家同时认领同一 `kind` 视为冲突报错。
  - `validate_node_params(&self, spec: &DagSpec) -> Result<(), String>`：对每个节点调用各 adapter 的
    `validate_node_spec`；若节点 `kind` 没有任何 adapter 认领，保持 G1 自定义未安装节点图可声明的
    既有行为（放行声明，执行编译时由 `compile` 报缺实现）；若认领则要求校验通过。
- `GraphArchive` 加只读访问器 `pub fn provider(&self) -> &str`（读 `self.saved.template.provider`）。

### 2.2 `SessionController` 持有 `adapters` 与参数手势接口

- `SessionController` 增加 `pub(crate) adapters: AdapterRegistry`（注册 `ChimeraAdapter`），
  `edit_graph` 在 `archive.append` 之前先用 `AdapterRegistry::validate_node_params` 校验候选图
  （先把 `edits` 应用到 `current` 图草稿得到候选 `DagSpec` 校验，失败直接 `Err`，不落历史边、
  不改 `track_graphs`）。执行时的 `dependency` 核验仍由 `compile` / G5.5 负责，不在 `edit_graph` 里
  强制（保护离线改图与 G5.5「显式执行依赖」语义）。
- 新增参数手势方法：
  - `set_node_parameters(&mut self, expected: HistoryPin, track_id: &str, updates: Vec<(String, String, Option<ExtraValue>)>) -> Result<EditOutcome, AppError>`：转成 `Edit::Parameter` 列表调 `edit_graph`（空 updates 幂等 `changed: false`）。
  - `voice_body_for(&self, track: &TrackView, fallback: VoiceBody) -> VoiceBody`：读 `duration_predict`（优先）或 `vocal_tract_render` 的 `params["voice_body"]`，缺失用 fallback。
  - `set_track_voice_body(&mut self, expected: HistoryPin, track_id: &str, body: VoiceBody)`：一次 `set_node_parameters` 同时写 `duration_predict` 与 `vocal_tract_render` 的 `"voice_body"`（`ExtraValue::Enum`），无变化幂等不落边。

### 2.3 `run_pipeline` 算子表来源与 Chimera `Stage` 迁移

- 把 `media/pipeline/graph.rs` 的 `Operator`、`Controls`、`impl Stage<Value>` 迁到新文件
  `demos/editor/src/adapter/chimera_stages.rs`（`chimera.rs` 用 `#[path = "chimera_stages.rs"] mod stages;`）。
  - 结构体持有 `kind: String`、`schema: StageNodeSpec`、`controls: Option<Controls>`；`verified_identity`
    调 `dependencies::installed(&self.kind)`（Chimera 各 pitch 别名 identity 相同，行为不变）；
    `validate` 抽成纯函数 `validate_stage_spec(kind, schema, node)`，共用给 `Stage::validate` 与
    `AcousticAdapter::validate_node_spec`。
  - 参数校验：`voice_body`（可选 `ExtraValue::Enum("female"|"male"|"child")`）允许出现在
    `duration_predict`、`vocal_tract_render`；其余 Chimera 节点本期参数表为空（传未知键即报错）。
  - 节点 `run` 读取 `voice_body`：`node.params` 优先，否则 `Controls::Body(job.body)` 默认。
  - `ChimeraAdapter::register_stages` 注册默认 8 个 kind + `chimera.stepped/default/portamento`
    三个别名；`ChimeraAdapter::installed_dependency` 与 `validate_node_spec` 同步实现。
- `graph.rs` 的 `Data`、`Value` 改 `pub(crate)` 并从 `pipeline.rs` `pub(crate) use`；`graph.rs` 删除
  `Operator`/`operators()`，新增 `run_pipeline_with_adapters(job, adapters: &AdapterRegistry, cache, cancel)`
  用 `adapters.build_stage_registry(job)?`；保留旧签名 `run_pipeline(job, cache, cancel)` 作包装
  （内部用默认只含 Chimera 的 `AdapterRegistry`），供现有测试与直接调用方零改动使用。
- `Editor::build_track_jobs` 构造 `RenderJob` 时 `body` 取 `controller.voice_body_for(track, self.playback.voice_body)`，
  保证播放渲染与曲线/检查显示口径一致；顶栏 `chrome.rs` 的 `voice_body` 下拉改为读 `voice_body_for`
  并经 `set_track_voice_body` 落一次历史边（预览时禁用）。`files.rs` 保存前把顶层 `voice_body` 兼容
  字段同步为当前轨投影值（图参数为准，无双写冲突）。

## 3. Chimera G2P Step 词表与上下文读音（Commit B）

1. **词表内嵌与缓存**（`demos/editor/src/audio/`）：
   - 新增 `mandarin_full.tsv`（解压 `mandarin.txt.gz` 得到的原文）与 `MANDARIN-PINYIN-LICENSE.txt`。
   - `load_mandarin_lexicon() -> &'static MandarinLexicon` 改为 `OnceLock` 缓存，顺序加载
     `mandarin_full.tsv` → `mandarin_builtin.tsv`（保住示例默认音）→ `dependencies::dictionary()`
     外部覆盖文本。
2. **共享 G2P 纯函数**（`audio/phonetics.rs` / `pipeline/phrase.rs` 协同，保证 G2P Stage 与 probe 同码）：
   - 输入完整（未按 `start_tick` 裁剪的）音符切片与 `tpqn`/声学短语分组规则；按相邻汉字歌词构成
     run（遇非汉字歌词切开），调 `MandarinLexicon::read(&run)` 得逐字带调拼音，用
     `pinyin_syllable` 生成每音符 `Syllable`（不走儿化合并，严格 1 音符 1 音节；非汉字歌词沿用
     原 `lyrics_in` 前端；`explicit_phonemes` 最后覆盖；`melisma_flag` 照旧由 `tokens_for_syllable`
     处理）。
   - **未知汉字去 `a` 兜底**：词典查不到的汉字记入 `model_errors`（含汉字与 note_id），不生成 `"a"`；
     空歌词沿用现有默认行为；单音符多汉字本期仍取该音符首音节（不阻断先写词后拆的工作流）。
   - 对 DAG G2P Stage：按 `clipped` 筛选本次要唱的音符组装 `Data::Phones(Vec<Vec<Syllable>>)`，
     若 `model_errors` 非空则 `Stage::run` 返回 `Err`（G2 失败不发布 PCM）。**pin probe 与 G2P Stage
     共用同一个 `note_id → Syllable` 解析函数**，保证上下文结果一致；probe 覆盖全轨音符（用于
     全轨 pin 检查，不受试听 `start_tick` 影响），音素 code 序列取 `tokens_for_syllable` 的 `code`。
3. **图 G2P 节点 probe 规则**（`ChimeraAdapter::probe_track_phonemes`）：
   - 在传入 `graph` 中查找输出 `phones: Phonemes` 且 `kind` 为 `chimera.phonemize`（本引擎已注册的
     G2P 节点 kind）的节点；找不到、或该节点 `dependency` 与当前已安装 `Identity` 不一致时返回带
     `model_errors` 的结果（提示「G2P 节点依赖未确认，请先确认执行依赖」等），不偷换默认实现；
   - 一致时调用共享 G2P 纯函数填 `TrackPhonemeProbe`。
4. **`PinHost` 与 `pins.rs` 适配（`crates/app`）**：
   - 新增 `TrackPhonemeProbe { by_note: BTreeMap<String, Vec<String>>, failed_notes: BTreeMap<String, String>, model_errors: Vec<String> }`
     （`Clone, Debug, Default, Eq, PartialEq`），加构造函数 `unsupported(message)`。
   - `PinHost.phonemes` 改为 `TrackPhonemeProbeFn<'a>`（`Arc<dyn Fn(&str, &[NoteView]) -> TrackPhonemeProbe + Send + Sync + 'a>`），
     参数为 `track_id` + 全轨 `NoteView` 列表。
   - `pins.rs` 在原来 5 处构造 `ph` 的作用域入口预计算一次 `probe`（`run_track_probe`），`ph` 从
     `probe.by_note` 查表；整轨 `strict` 检查的 `ProbeInput` 带 `probe.model_errors`（使 `track_passed`
     如实为 false 并计入模型 issue），而 `admitted_patches` lowering 的 `checked_probe` 保持空
     `model_errors`（避免另一音符的歌词错误连坐健康手调）；对 `failed_notes` 中音符因 `phoneme_length == None` 产生的 `UnknownNote` 类检查项
     在映射为 `PinIssueView` 时改写为 `PinIssueReason::ModelProbe(failed_notes[note_id])`（同时不进入
     生效 lowering 集，`track_passed` 为 false）。内核 crate 文件不改。
   - `Editor` / 控制器构造 `PinHost` 时，`phonemes` 闭包捕获当前 `AdapterRegistry`（或各 adapter
     `Arc` 快照）与 `track_graphs` 的 `Arc`/克隆快照（`GraphArchive`/`GraphInstance` 均为 cheap
     `Arc` 克隆），按参数 `track_id` 解析该轨图与 adapter 后调用 `probe_track_phonemes`。
5. **`phonology_digest` / `voicebank_digest` 窄化（`dependencies.rs`）**：
   - `chimera.phonemize` 的执行 `Identity.resources` 增补 `"mandarin-lexicon-full"`、
     `"mandarin-builtin"`、`"g2p-algorithm"`（版本戳常量 `"chimera-g2p/2"`，代码注释注明改读音规则须
     递增版本戳）；保留 `"builtin-executable"` 供 DAG 节点缓存与 G5.5 依赖锁定。
   - `phonology_digest()` 只对 `{full, builtin, overlay 词典哈希, g2p_version}` 计算哈希（域分隔
     `"parhelion.phonology-resources.v2"`），不含 `builtin-executable`。
   - `voicebank_digest()` 改为固定 Chimera 声库资产版本标识哈希（`"chimera-voicebank/1"`），不再绑
     `current_exe`。
   - 预期内影响：旧工程既有 pin 底料摘要值变化，首次检查显示一次底料复核冲突，走既有对账 / repatch
     显式重签，不自动重签；此后无关代码重编译不再炸 pin。旧图 G2P 节点 `dependency` 因资源键变化
     触发既有 G5.5 依赖不匹配提示，用户走顶栏「执行依赖」显式确认（落历史边）后恢复试听。

## 4. 多音字 UI 通用化（Commit C，独立审查）

- `properties.rs` 去掉只对「长」显示的写死按钮：当前歌词为单个汉字且候选读音 > 1 时显示拼音候选
  小按钮，点击调现有 `apply_pronunciation(pinyin)`。候选从词表默认音 + 词组表该字出现过的拼音收集
  （在词表加载时顺带建一个 `OnceLock` 只读候选表，或在 `MandarinLexicon` 外部由编辑器读 TSV 文本
  构建只读 map；不修改 Chimera 外部 crate）。
- 「显式音素」输入：除现有 IPA 外支持空格分隔的带调拼音（如 `yue4 le4`）经
  `explicit_codes_for_pinyin` 转换；保留原 IPA 路径。UI 文案提示同步更新。

## 5. 测试与验收矩阵

- **Commit A（纯重构 + 参数手势）**：
  - 非 Chimera `kind` 的模拟 adapter 算子经 `AdapterRegistry` 注册后可在同一 `DagSpec` 中执行，
    不需要改 `graph.rs`；未注册 `kind` 明确报缺实现。
  - `set_node_parameters` 非法 `params`（未知键、`voice_body` 非法枚举值）被拒绝且 `history_pin`
    不变、无历史边；合法修改一次落 1 条边、撤销恢复、JSON v6 往返保留 `params`。
  - 顶栏 `voice_body` 手势落历史可撤销，与基底唱法同属图编辑历史；`params` 为空时回退 `job.body`
    默认不变（既有测试不变通过）。
- **Commit B（词表 + probe + digest）**：
  - 测试歌词用到的 13 个汉字（直接以字符串字面量写进测试，13/13 命中，不生成 `"a"`）；
  - 多音词组：`银`+`行` → `hang2`（独立「行」→ `xing2`）、`音`+`乐` → `yue4`、`调`+`节` → `tiao2`；
    显式音素覆盖优先；melisma 只唱韵母；
  - `start_tick` 从中间截断不改变截断点后多音字读音（G2P 用完整上下文）；
  - 未收录字路径用受控小词典注入测试：DAG Stage 返回 `Err` 不产 PCM，`inspect_pins` 出
    `ModelProbe` 且不含「音符不存在」误导、`track_passed == false`、该 pin 不进 `lowered_durations`；
  - 同一图实例下 probe 序列与 DAG G2P Stage 输出逐音符一致；`phonology_digest` 不含二进制哈希
    （模拟改变 `builtin-executable` 不影响结果，改词典或 `g2p_version` 改变结果）；
  - 旧 `dependency` 的 G2P 图 `compile` 报依赖不匹配，显式 `select_installed` / 执行依赖后恢复。
- **Commit C（UI）**：无头 UI 测试候选按钮与拼音输入写 `explicit_phonemes`、清空恢复词典。
- **全量命令**：根 workspace fmt/test/clippy（721 向量）；编辑器 fmt/clippy `--all-targets --all-features`
  `-- -D warnings`、`--no-default-features` check、`cargo test --workspace --locked --offline`；
  `--gallery` 出图目检（所有 `Cargo.lock` 保持不变）。`tools/interactive_play_test.py` 如运行，
  确认工作目录隔离（脚本自身 `WORK` 隔离已核实），需关闭占用 release exe 的窗口。
- **文档同步**：`docs/application.md`（`PinHost` probe 端口与 `TrackPhonemeProbe`）、
  `demos/editor/README.md`（G2P Step、词表与 loud error、`params` 参数手势）、
  `demos/editor/graph-plan.md`（G6 图参数/节点相关条目补注）、`AGENTS.md`（如有涉及其记录的接口
  行为变化则同步；测试只删临时产物不碰用户文件）。
