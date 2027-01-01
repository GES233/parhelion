# Parhelion Studio · 幻日调声台（独立 UI / 宿主原型）

独立的 egui 桌面程序，直接调用 `parhelion-app` 的窄用例 API，并显式传入 `PinHost`
宿主端口（稳定 digest 来自 `parhelion-host`，mint ID 使用 workspace 作用域铸造器）。
GUI、音频、TTS 与工程文件依赖都在独立 workspace / 工具脚本中，不进入内核 workspace，
也不改变纯内核的依赖边界。

打开 `.mid` / `.midi` 会先显示可选音轨。各轨共用时间轴，音符块宽度表示时长，
高度位置表示轨内相对音高。点击复选框或预览图选轨；首条选中轨作为主旋律。
预览显示单音化后的结果及截短、跳过数量；多个速度事件仍只采用最后读取的速度。
确认导入会替换当前工程，取消或 Esc 不会。首次保存默认另存为同名 JSON；
另存为 MIDI 只导出音符等信息，不会更改工程保存路径。

```powershell
# 首次运行需要下载 GUI 依赖；依赖已缓存时可加 --offline
rustup run 1.91.0 cargo run --manifest-path demos/editor/Cargo.toml --release --offline
```

## 编辑器代码导航

生成图已支持无界面编辑、变更重放、按目标执行、端口干预 overlay、缓存与两阶段检查。顶部基底唱法只改当前轨，支持撤销、重做和历史试听；未绑定的轨道沿用工程默认唱法。Chimera 试听、导出与录制共用六节点图（手调经目标输出端口干预注入，不占专用 `*_pins` 节点）。工程 JSON v6 保存完整历史窗口与图版本分支，重开恢复保留窗口内的撤销/分支历史与图绑定。后续验收见[双 DAG 施工计划](graph-plan.md)。

- `src/main.rs` 负责启动与帧编排。`src/app/` 放编辑器状态、会话控制和操作：`state.rs` 组织选区、拖拽、视口、播放、缓存等状态；`controller.rs` 与 `controller/graphs.rs` 的 `SessionController` 持有会话、轨道生成图档案与 `AdapterRegistry`，桌面端与无头端共用这一实现；`actions/` 下的 `note_actions.rs`、`pin_actions.rs` 和 `history_actions.rs` 负责写入与反馈；`curve_channels.rs` 是自定义标量曲线的元数据与 spec 工厂；`command.rs` 是 `EditorCommand` 分发。
- `src/app/files.rs` 的 `install_project` 统一处理打开 JSON 和确认导入 MIDI 后的状态切换。仅预览时不切换会话。
- `src/ui/` 放界面层：`theme.rs`、`icons.rs` 提供视觉 token 与图标，`chrome.rs`、`sidebar.rs` 是顶栏与侧栏，`roll/` 是钢琴卷帘（`roll/canvas.rs` 组织图层，`canvas/layers.rs` 只读绘制，`canvas/pointer.rs` 处理输入），`inspector/` 分开属性、对账列表、单项和页脚，`note_strip.rs` 是历史卡片与音轨概览共用的音符条带预览组件，`curve_channels.rs` 绘制自定义标量曲线泳道，`diagnostics.rs` 向交互回放提供只读 UI 状态投影。
- 无 GUI 的宿主核心位于子 crate `crates/editor-core/`：`src/pipeline.rs` 与 `src/pipeline/` 是试听与导出共享的 DAG 管线，`src/audio/` 放声乐与音频（`mix.rs` 离线混音、`synth.rs` 合成与播放、`curve.rs` 音高曲线求值、`phonetics.rs` 歌词与音素桥接）。
- `src/media/` 只放仅随 `demo-harness` 编译的 `Recorder`；录制器内部的 `automation` 管理截图和事件回放，`hero` 编排导览分镜。
- `crates/editor-core/src/project/` 放工程与 MIDI：`mod.rs` 保存 JSON v6，`midi.rs` 负责 SMF 导入导出，`generated.rs` 与 `history.rs` 负责生成产物归档和历史载荷编码。
- `crates/editor-core/src/adapter/` 放生成图适配、接缝声明镜像（`seam.rs`）、依赖核验与执行。

## 当前可用能力

默认启动为空工程：只有一条空的 `lead` 声乐轨，`TPQN_DEFAULT`（480）分辨率，不预置音符、速度事件或初始手调（未写速度时顶栏 BPM 显示回退值 112.0）。示例乐句「风吹过窗边的云」（主旋律 + 和声伴唱两条声乐轨）可通过顶栏「示例」菜单显式载入，或用 `--scene studio` 等场景参数启动时显式注入；自动化回放、画廊与导览均通过 `load_scene` 显式加载场景。
示范切片侧栏和分步演示只在自动化回放或录制模式中提供，不占用日常编辑侧栏。

- 声乐轨：点 `+` 添加；轨道行右侧的 `S` 小方块是独奏按钮（只影响试听轨道过滤，属于会话状态、
  不写 History；支持多轨独奏、再点取消，播放中切换立即按当前位置重播）；点 `···`、右键或双击轨道行
  编辑名称。删除需再次确认，至少保留一条声乐轨。改名和删除均可撤销、重做，历史预览只读；
- 音符编辑：点选 / Shift 或 Ctrl 加选、空白处左键拖动框选、`Ctrl+A` 全选本轨、中键或 `Alt`+左键
  拖动平移画布；拖动音符改音高或横移时实时限制在相邻音符边界内（
  多选一起拖动时整组共享同一位移、画全组 ghost，且一次拖动只落一条历史边），拖动左右边缘改时值
  同样钳制边界；双击音符歌词原位改词（中文输入法 Preedit/Commit 序列守卫、显式音素 IPA/拼音查看）、
  双击空白插入音符、Delete 删除、`M` 合并相邻音符、`S` 切换点选切点的拆分工具（「对半拆」按钮在音符中点直接拆）；
- 音画同源的音高手调：按 `B` 在音符或下方偏移轨手绘，松手一次原子提交 `PitchOffset`；
  尾音上挑等手调曲线经同一条 `PitchIntervention` 直接作为 F0 送进 Chimera 声道（不是只画屏），
  末点后保持末点偏移并在末尾 60ms 平滑收回基线（边界无跳变咔哒）；下方参数轨支持拖动点、双击加点、右键删点；
- 前发声（preutterance）与音素时长：声母在字首拍点前唱、从上一音符尾部借时。卷帘用低半高
  半透明影条显示声母真实区间；「音素时长」泳道按真实声学时间分三行展示（歌词 / 前发声横条 /
  韵母韵尾块，韵母左端浅青色标出拍前过渡），前发声拖**左缘**改提前量（声母右缘与主韵起点不动），其余段拖右缘；
  支持 IPA / 拼音两态标签（默认拼音）；所有时长改动按不动拍点的分段线性时间扭曲真实改变
  `plan.gestures` 与发声 PCM；
- 手调对账（仅风险预检 + 右栏对账单 + 一次撤销）：拆分/合并只在会让手调暂停发声时弹预检横幅，
  其余情况直接执行并落 1 步可撤销历史；产生手调冲突后不再自动抢占右栏「音符属性」页签，
  由左栏「查看手调对账单」、状态胶囊与 Tab 角标提示后手动打开。`Keep`（保留局部参数）/ `Redirect`
  （重新挂到目标位置，含槽位与卷帘移动解释动画）/ `Degrade`（暂不生效，原数据保留）卡片把方案与当前状态
  分离；**跨音素角色的机械改挂（如韵母 index 0 落到声母 index 0）默认不勾选**，必须用户
  显式勾选后点主按钮才应用，未勾选不动；超范围卡画出当前绑定段与延续段空间关系，主按钮
  「按比例收进音符时长」多笔也只落一条历史边，验证按钮只读不改数据（对账验证/收进会先刷新缓存）；
  痊愈后有真 A/B 对比；
- 右侧属性面板：音高数值、`-1/+1` 与连音延续即时生效（数值拖动松手一次写入），歌词在回车或失焦时提交，
  显式音素可填 IPA（如 `tʂʰ uɑ ŋ`）或单个带调拼音（如 `yue4`、`yuè`）手动应用；多音字给出通用候选
  拼音按钮（默认音 + 词组表出现过的读音），点击只写入显式音素覆盖，**不改写歌词字**，清空即恢复词表发音；
  音素时长用可点选的音素标签直接切换目标段，以毫秒拖动、松手生效（旁显对应拍数），
  按对应拍数换算毫秒；头部不展示内部音符 ID；
- 历史分支：点「历史」查看版本派生关系，拖动画布浏览，点「定位当前」回到编辑位置。
  同一父版本派生的分支分行展示，历史窗口压缩后允许多个起点。点击卡片只读预览快照（左栏同步快照音符数与手调
  统计、右栏显示版本差异与 A/B 试听），`Esc` 或顶部主按钮优先退出预览；`Ctrl+Z` /
  `Ctrl+Shift+Z` 遵循 NeumeCore `History` 数值游标扫掠定律，应用层不另造历史语义；
- 工程存取与速度：写入 demo 私有 JSON v6，保存保留窗口内全部历史分支、游标、已解析命令、
  checkpoint、身份墓碑及原签名手调；收集所有历史分支引用的图，当前已撤销绑定或轨道也不遗漏。
  无需声库即可打开并继续编辑，不调用推理、音素、摘要或 ID 分配端口；手调有效性留待显式检查。
  默认图与各节点的版本、内容摘要也一并保存；未发布旧格式明确拒绝，不做迁移。解码严格度：`version` 只接受 6、未知字段仍拒绝、
  pin 载荷与签名不迁移不重签、解码不调用 `PinHost`；唯一宽容点是宿主 `SvsExtras` 的 `"seam"` 元数据键在旧 v6 文件中缺失时按 `None`
  （未绑定接缝）读取（轨道 extras 与 `PutTrackExtras` 命令 extras 同样规则），编码端总是显式写出 `"seam"`；向量测试回放编解码不受此放宽影响。沿用内核历史窗口，不恢复此前已被压缩淘汰的历史；
  图节点参数统一走 `StageNodeSpec.params` 与 G1 `Edit::Parameter`：算子声明并校验参数 schema（未知参数或非法值
  在提交前拒绝、不落历史边），顶栏「声道体格」与「基底唱法」两个下拉都修改当前轨图并各落一条可撤销历史边；
  顶栏 `BPM` 修改 tick 0 初始速度，拖动时只预览数值，松手（或输入回车/失焦）一次写入内核全局速度轨（1 次拖动 = 1 步可撤销 History）；
  顶栏拍号按钮（显示当前位置拍号，如 `4/4`）打开「速度与拍号 · 工程时间轴」窗口，按 tick 增删改分段速度、按小节号增删改拍号；
  标尺按当前拍号绘制小节线/小节号/拍刻度并标出拍号与速度变化点；试听与 WAV 导出共用分段速度映射，音符 tick 不因变速/变拍重写；
- 执行依赖：顶部「执行依赖」显示当前轨节点要求与已安装身份，可显式切换单节点依赖或替换为
  已安装 Chimera 默认图，修改落普通历史边，可撤销且保留旧分支与原手调签名。只核验目标所需节点；
  缺失或不匹配时阻止该目标执行，不阻止打开工程。内置实现按可执行文件内容寻址，重新构建后可能需要
  显式接受新依赖；外部普通话词典按首次加载的实际文本寻址，在本进程中固定，修改后需重启。
  没有自动下载、并行安装版本管理或旧环境复现。切换分支、图、音符或试听参数会取消旧任务并清理
  过期试听/导出结果，已经归档的音频仍可独立播放；
- 选择性生成归档：渲染后打开顶部「生成归档」，逐项保留音素序列、基底音高、音素时间表或
  单轨音频，然后保存工程。归档携带提交时的输入、历史来源、图快照/版本和输出端口；重开后
  可离线查看曲线/时间表和播放原音频，不调用声库、不据此重新裁决手调。缓存清空不删除归档，
  相同产物去重，显式移除会标记工程待保存。音频以原始 f32 位模式内嵌 JSON，大量归档会增大工程文件；
- 歌声试听与混音：点击「试听」或 `Space` 用 Chimera 物理建模声道在后台分轨合成所有声乐轨
  并做立体声混音（主唱居中，和声偏左 + Haas 拉宽与房间混响），支持女声/男声/童声、基底
  唱法与试听倍率切换、随时取消；「导出 WAV」写出最近一次渲染的 **48kHz 立体声 PCM16 WAV**。

- **G2P Step 与普通话词表**：歌词 → 音素是默认 DAG 的独立节点 `chimera.phonemize`（`Score → Phonemes`），
  算子由 `ChimeraAdapter::register_stages` 提供（各引擎节点算子注册到 `AdapterRegistry`，不再由中央
  `match` 写死）。Chimera G2P 内嵌 mozillazg `pinyin-data` / `phrase-pinyin-data` 全量词表（26,712 个单字 +
  8,941 个多音词组，MIT 许可，见 `crates/editor-core/src/audio/MANDARIN-PINYIN-LICENSE.txt`），后叠加
  `mandarin_builtin.tsv`（保留示例曲默认音），再叠加 `CHIMERA_MANDARIN_DICT` 外部词典（进程内固定，
  修改后需重启）。图节点 `chimera.phonemize` 也可在 `params` 携带纯数据 `"mandarin_overlay"`（`ExtraValue::Text` TSV）参数：
  有参数时词表 = full + builtin + 本参数 TSV（**不叠环境词典**，允许空串只留底表），随图 revision 进工程 JSON 持久化、
  跨机器复现，不同节点可挂不同覆盖词表；该节点的 DAG G2P 算子与来源 probe 共用同一词表（probe 对全量音符保留部分成功结果）。
  接缝逻辑来源槽可经 `DagSpec.seam.sources`（`{ name, node, port }`，宿主图扩展不进内核 `SeamSchema`）映射到具体
  `chimera.phonemize` 节点的 `Phonemes` 输出端口（`sources` 优先，未列出时回退同名 `chimera.phonemize` 节点 id 的 `"phones"`，
  都没有则报未知来源不 fallback）。来源 `phonology_digest` 由 full/builtin/有效 overlay 内容哈希与 G2P 版本戳窄化组成
  （不含 exe 哈希或节点 id）；来源回调携带轨道 `generation_graph`（`graph_ref`），历史 `inspect_pins_at` 按当时 revision 的词表与 digest 裁决。
  连续汉字按词组最长匹配做跨音符多音字消歧，严格 1 音符 1 音节，显式音素优先级最高；
  上下文取自未按播放起点裁剪的完整轨音符，从句中点试听与从头播同一字读音一致。时长 pin 的音素 probe
  与 G2P Step 共用同一实现并跟随当前轨图实例。**词典未收录的汉字显式报错**（pin 检查出 `ModelProbe`
  且不生效，试听 G2P 阶段报错不产 PCM），不再静默唱 `a`；多音字仅改变读音不改 pin 底料 schema，
  词典或 G2P 版本戳变化经窄化的 `phonology_digest` 显式触发复核/repatch（无关代码重编译不再改变
  `phonology_digest` / `voicebank_digest`，旧依赖锁定的图节点仍需在「执行依赖」显式确认）。

字体：内嵌 Inter、JetBrains Mono、Noto Sans SC 的 OFL 子集（`assets/fonts/` 附许可），
额外汉字与 IPA 扩展字符回退到宿主系统字体。`PARHELION_FONT` 可指定额外 CJK 字体路径；
`python tools/build_fonts.py --src-dir <源 TTF 目录>` 可重新生成子集（纯开发工具）。

## 自定义曲线通道

宿主（引擎插件或演示代码）可通过 `Editor::register_custom_curve_channel(spec, meta)` 注册自定义标量曲线通道，
无需改动内置 `pitch` / `pitch_offset` / `duration` 三个通道的绘制与交互路径。

- **元数据与注册**：`ScalarCurveMeta`（`src/app/curve_channels.rs`）字段为 `channel`（精确通道 id，须与 `spec.id` 一致）、
  `label`（底部 tab 与 Inspector 卡片标题）、`unit_label`（左 gutter 单位）、`min_value` / `max_value`（泳道显示量程与鼠标值域）、
  `zero_value`（参考虚线位置与量化锚点）、`value_step`（鼠标输入量化步长）。`register_custom_curve_channel` 拒绝空白 id、
  内置三通道名、`meta.channel != spec.id`、非有限或 `min >= max` 的量程及重复注册；成功后把
  `SvsSession::with_custom_curve_channels(custom_specs)` 传给会话 `set_curve_channels` 并刷新检查缓存。
- **宿主持久与自动重装**：编辑器把自定义 `custom_curve_specs` 与 `panels.scalar_curve_metas` 保存在 `Editor` 上，
  `install_project` / `load_scene` 替换 `SvsSession` 后自动调用 `restore_custom_curve_channels` 把同一组 specs 装回新会话。
  自定义 spec 含闭包不进工程 JSON v6；自定义 pin 的 `(channel, PitchOffsetV2)` 随历史与 JSON v6 存档往返，
  重开后 `lowered_curve` 和 Inspector/对账仍能解析。默认启动不预置演示自定义通道（`scalar_curve_metas` 为空、
  `bottom_lane` 仍为 `BottomLane::PitchOffset`）；`scalar_curve_spec(channel)` 提供 `SCORE_REGION_V1` 底料 +
  `PitchOffsetV2` 载体 + `lower_pitch_v2` lowering 的标准 spec 工厂（`matches` 与 `pitch_offset` 重叠但应用层按 channel 解析，安全）。
- **底部 tab 与泳道交互**：自定义 tab 排在「音素时长」之后、「收起/展开」之前，hit rect 为 `lane_curve:<channel>`
  （`lane_pitch` / `lane_duration` 不变）。在 `draw_scalar_curve_lane` 中：
  - 生效曲线读 `check.lowered_curve(channel)`（乐谱**绝对 tick** 精确 `Coord` 点列，不重复加 `note.start_tick`）；
    未生效/冲突 pin 画幽灵虚线与圆点，坐标用 `pin.scalar_points`（**字内偏移**）加 `note.start_tick`；
    当前生效 pin 的控制点可拖拽；
  - 左键拖动圆点只改 y 值（`lane_y_to_value` → 按 `value_step` 量化夹量程 → `value_to_coord` 固定分母 1000 的精确 `Coord`），
    拖动中只画本地 `scalar_curve_drag` 工作副本，松手才一次提交（一次拖动至多一条历史边，无变化不落边）；
  - 双击音符内空白处在该字内偏移插入一个点（同偏移去重）；右键点圆点删点，删最后一点时卸载该 channel 整笔 pin；
  - 历史只读预览态（`preview_node` 非空）下拖点、加点、删点均拒绝；某通道已注册 session 但没有 `meta` 时不生成底部 tab，
    数据仍在 Inspector 与对账单保留。`value_to_lane_y` / `lane_y_to_value` 是互逆线性映射（`max_value` 在顶部），
    浮点只出现在 UI 像素与鼠标边界。
- **Inspector 与对账隔离**：自定义 pin 的 `kind` 虽为 `PinKind::PitchOffset`，全 UI 按 `pin.channel` 判断通道——
  不进入钢琴卷帘的音高/偏移叠加（`is_roll_overlay_ghost_pin` 只收 `pitch_offset`），也不进内置 `points` 音高迷你曲线分支。
  Inspector 卡片标题优先取 `meta.label`（无 meta 回退 `kind.label()`），显示状态徽章、精确通道名、`scalar_points.len()` 点数、
  自定义 `PitchOutOfRange` 文案（「字内偏移超出音符范围」）与「清除该手调」（`discard_pins` 只删该 channel，一次撤销恢复，
  不影响同音符内置 `pitch_offset`），并提供「打开泳道」按钮。对账卡复用 `Keep`/`Redirect`/`Degrade` 框架与
  `preview_repatch`/`apply_repatch`（底层 `*_by_channel` 不触发 `DuplicateChannel`），不伪造 `Redirect`；
  「按比例收进音符时长」只收集 `channel == pitch_offset` 的越界项，纯自定义越界时不显示重排主按钮，改为提示
  「不可按比例收进，可移除该手调」及卡片内「移除该手调」按钮；预览态下所有清除/对账/重排按钮只读禁用。
- **栅格化与引擎消费声明**：`crates/editor-core/src/audio/curve.rs` 提供纯函数
  `sample_scalar_curve_frames(points: &[(i64, Coord)], tick_to_sec: &dyn Fn(i64) -> f64, frame_times_sec: &[f64]) -> Vec<Option<f32>>`
  ——`points` 传 `lowered_curve` 的 `(乐谱绝对 tick, 精确值)`，`tick_to_sec` 由调用方传入与试听管线一致的 tick→秒映射；
  空点返回全 `None`，单点保持常量，多点转秒排序去重后用 PCHIP（`pchip_eval`）插值并夹紧首尾端点值，返回有限无 NaN 的逐帧 `Option<f32>`。
  引擎适配器通过 `AcousticAdapter::supported_curve_channels(&self) -> Vec<String>` 声明消费的自定义通道名（默认空列表；
  不放进 `StageNodeSpec`、不改 serde 与 `GeneratedArchive` 摘要）。未来接入时引擎 override 该列表，把采样结果接入现有 DAG 端口或
  `RenderRequest.extra_inputs`（参考 `ChimeraAdapter` 消费 `EXTRA_VOICE_BODY` 的方式）。当前激活的 Chimera 默认不消费任何自定义
  标量通道，因此自定义泳道右上角与 Inspector 自定义卡会显示中性提示「当前引擎不消费 · 手调保留」，而 `PinStatus` 与
  `lowered_curve` 照常工作（`Effective` 只代表内核 lowering 准入，不代表模型已消费），不为演示伪造影响 PCM 的假控制。
- **图接缝槽位 `delivery` 与内置手调交付（端口干预 overlay）**：`DagSpec.seam` 的槽位可额外声明宿主扩展
  `"delivery": { "kind": "pitch_offsets" | "score_pitches" | "duration_overrides", "node": "<节点 id>", "port": "<输出端口名>" }`（不进内核 `SeamInputSlot`）。
  校验要求目标输出端口 `node.port` 存在且端口类型匹配（`pitch_offsets`/`score_pitches` → `PitchCurve`，`duration_overrides` → `DurationPlan`，
  不限定节点 id/kind），且槽 `value_schema` 与 kind 规范 schema 一致。默认 Chimera 模板 `ChimeraAdapter::dag_spec()` 仍未声明 seam（`seam: None`，6 个节点）；
  需显式启用时用 `ChimeraAdapter::seam_dag_spec()`（默认指向 `pitch_stage.base` 与 `duration_predict.raw`）或经 `Edit::Seam` / `SessionController::edit_graph`
  给图 revision 加 `seam`。接缝轨道的试听 `build_track_jobs` 把 `project_seam_delivery` 判为 `Delivered` 的内置桶与 `deliveries`（`check_engine` 的 `PortRef` 绑定列表）
  送进 `RenderJob`；`run_pipeline` 经 `DagSpec::compile_intervened` 把合并闭包应用到目标输出端口上（`Merge` 复用缓存的 inner 产物，下游沿普通边收到合并值，
  内部预测节点不重跑）。槽位无 `delivery`（`NoDeliveryTarget`）时即使 pin `Effective` 也不注入图。普通 `seam=None` 轨道仍按 `job_for_track` 交付全部
  `lowered_*`（`port_deliveries: None` 走默认端口）。端口产物表通过 `PipelineOutput.port_outputs` / `DagSpec::evaluate_port` 暴露（纯 `editor-core`、零 egui），
  供探针 UI 直接按 `(node, port)` 读取。自定义曲线 `ValuePoints` 本轮仍只画线，除非未来接入真实消费节点。

### 接缝与图接口（Inspector 第三个页签）

- 右侧 Inspector 第三个页签「接缝」（`InspectorTab::Seam`，hit key `inspector_tab_seam`；前两个键 `inspector_tab_props`、
  `inspector_tab_receipt` 不变，三个页签等宽且 Receipt 角标按 `r.right()` 定位）展示已提交 `TrackSeam` 的 `schema_id@version`、
  当前图引用、图声明的 `DagSpec.seam`、`check_compatibility` 问题数与前 5 条中文原因，以及各渠道图交付状态
  （`Delivered` 已送入图端口 / `NoDeliveryTarget` 图槽未配置交付 · 手调保留 / `Incompatible` 接缝失配 · 未送入）。
- 草稿预检预览：表单内「草稿原子绑定预检」直接调用与提交同一个 `check_track_boundary_binding(draft.seam, target_boundary)` 纯函数展示通过/问题数与明细；
  正式提交（`SessionController::bind_track_seam`）也只调这一个预检函数（分层：`SvsSession::bind_track_seam` 是内核纯数据写入，宿主完整图边界校验只在宿主纯函数）。
- 表单按钮 hit key 一览（所有按钮 `ui_hit_rects` 均登记）：
  - `seam_apply_bind`「原子绑定」：走 `SessionController::bind_track_seam` 严格预检（目标图须声明 seam、`check_compatibility` 为空、
    delivery 槽 channel 匹配）；成功落 1 条边（或无变化不落边）并同步草稿；失败返回 Err、0 边，**保留草稿里选错的 routes 与 `user_edited`**，可继续改路由再点。
  - `seam_switch_graph`「仅换图」：走 `SvsSession::set_generation_graph` 只改图引用，落 1 条边，保留已提交 `TrackSeam`/`routes` 与 pin，
    不带入草稿未提交的 route 修改。典型两步流：先改目标图「仅换图」探索 → 在仍兼容当前游标的草稿里修 routes → 再点「原子绑定」落第二条边。
  - `seam_unbind`「解绑接缝」：走 `SvsSession::set_track_seam(..., None)` 清空已提交接缝（图引用不动，可撤销；仅当前已绑定接缝时可用）。
  - `seam_target_graph_cycle`：在 `None`（未绑定默认，解析到档案 revision 0）与当前轨图档案 `revision_refs()`（按 revision 升序）之间循环目标图引用；
    `seam_form_from_target`「按目标图生成接线草稿」：按目标图 `seam_spec` 重建本地 `schema_id`/`channels`/`routes`（目标图无 seam 时不动草稿并提示）。
  - `seam_route_cycle:<channel>`：把该 channel 在「未接线 + 目标图全部输入槽」之间循环（只改本地草稿 routes，不改已声明 `ChannelDecl.value_schema`）。
  - `seam_form_reset`「从当前重载草稿」：仅在草稿陈旧横幅出现，按当前游标与已提交状态强制重建草稿。
- **本地草稿纪律**：改下拉/按钮只改 `PanelState.seam`（`SeamPanelDraft`），不立即写 History。`user_edited == false` 时外部游标移动会自动同步草稿；
  一旦用户手改（`user_edited == true`）后游标被外部 undo/编辑改变，显示「历史已变化 · 表单草稿已保留」横幅，不偷换 `opened_pin`，
  此时点提交传 `draft.opened_pin` 被 `StaleHistory` 拒绝（0 边），须点「从当前重载草稿」显式重载。
  `preview_node` 非空时接缝页签仍可查看状态，但顶部显示「历史预览中 · 只读」，表单与提交按钮全部禁用且不执行写入。
- **自动化回读**：`debug_ui_state` 顶层新增 `"seam"`（`committed`、`graph_seam`、`target_graph_ref`、`compatibility_issue_count`、
  `delivery` 状态名映射、`draft` 含 `opened_pin`/`user_edited`/`stale`/`routes`、`form_buttons_visible`）；`model.tracks[*]` 补
  `generation_graph` 与 `seam` 布尔，`model.tracks[*].pins[*]` 补 `channel` 与 `status`（`Effective`/`NeedsReview`/`Inapplicable`/`Paused`）。

#### 临时接缝演示入口（后续并入正式入口后移除）

「接缝」页签顶部有临时按钮 **「装载接缝演示」**（hit key `seam_load_demo`），旁标「临时演示入口 · 后续并入图模板/声库正式入口」。
它**不替换会话、不调用 `load_scene`、不清空已有轨道、图档案或生成归档**，而是在**当前工程同一棵可撤销 History** 上用生产用例新建一条独立演示轨
（`seam_demo`，重名时递增 `seam_demo_2`…）：插入两个音符 `d_xing`（歌词「行」）与 `d_feng`（歌词「风」），新建独立 `GraphArchive`
（`graph_id` 取现有最大 +1，不覆盖任何其他轨的档案），走生产 `bind_track_seam` 严格绑定到 rev0，再用 `upsert_pins` 批量挂一笔 `duration`
（`d_xing` 音素 0 时长 108 tick）和一笔 `pitch_offset`（`d_feng` 偏移点）pin。净增 **5 条可撤销历史边**（加轨 1 + 插音符 2 + 绑定 1 + 批量挂手调 1）；
连续按 5 次 `Ctrl+Z`（或 `undo`）可完整退回演示前的 `history_pin` 与工程状态。没有任何演示专用模式标记，装载后全部走上方正式表单方法。同一 `GraphArchive` 含 4 个兄弟 revision（均从 parent 0 追加）：

- **rev0**：`chimera.main.seam` 三交付槽（宿主类型为 `GraphBoundarySpec`），`duration_in` 的 `source = "src_a"`，`sources` 把 `src_a` 绑定到 `phonemize` 节点的
  `phones` 端口（`phonemize` 无 `mandarin_overlay` 参数，窄化来源 digest 等于默认词表 digest，故两笔新挂 pin 均 `Effective` 且 `Delivered`）。
- **rev1**：`phonemize` 参数 `mandarin_overlay = "行\thang2\n"`（seam 声明不变）——来源词表 digest 与真实 probe 音素序列（「行」从 `xing2` 变为 `hang2`）都改变，
  切到 rev1 后 `duration` pin `NeedsReview(BaseChanged)` 不重签，`pitch_offset` pin 仍 `Effective`。
- **rev2**：槽 `duration_in` 改名为 `duration_fix_in`（`source`/`delivery` 不变）——已提交路由 `duration_in` 局部失配
  `UnknownTargetSlot`，`delivery.duration` 为 `Incompatible`；点「按目标图生成接线草稿」再「原子绑定」修到 `duration_fix_in` 后，
  因来源未变，原 `base_digest` 不变、原签名直接恢复 `Effective`。
- **rev3**：`duration_in` 槽 `delivery = None`，并附带一个同 `source`、同样 `delivery = None` 的 `duration_fix_in` 槽
  （使从 rev0 原路由或 rev2 修线后路由切到 rev3 都保持兼容）——duration pin **仍 `Effective`** 且 `track_passed = true`，
  但 `delivery.duration` 为 `NoDeliveryTarget`，演示轨 `RenderJob.duration_overrides` 为空（内核有效 ≠ 送入图端口）。

**6 步人工验收路线**（1440×960 窗口，右栏宽度内首屏可见；装载后自动切到新演示轨 `seam_demo`）：
1. 切到「接缝」页签点「装载接缝演示」→ 左栏看到新增 `seam_demo` 轨（原轨道仍在）并自动选中，右栏确认兼容、两渠道「已送入图端口」、2 笔手调生效；
2. 循环「目标图」到 `#gid rev1` → 点「仅换图」→ 时长手调进入待确认（`BaseChanged`），音高偏移仍生效；此时按 `Space` 试听听感变化；
3. 循环 `duration` 槽位错接到 `pitch_offset_in` → 点「原子绑定」→ 被拒（预检提示值契约不符、历史不变）且草稿保留错路由（表单内实时草稿预检提示同步变红）；
4. 循环目标图到 rev2 → 点「按目标图生成接线草稿」→ 点「仅换图」→ 出现 `duration_in` 目标槽缺失失配 → 再点「按目标图生成接线草稿」
   → 点「原子绑定」→ 路由改为 `duration_fix_in` 并恢复全部生效（原签名未重签）；
5. 循环目标图到 rev3 → 点「仅换图」→ 时长手调仍生效但状态卡显示「图槽未配置交付 · 手调保留」；按 `Space` 试听对比时长手调未送入时的效果；
6. 改任意本地路由后按 `Ctrl+Z` → 出现「历史已变化 · 表单草稿已保留」横幅，点「原子绑定」被 `StaleHistory` 拒绝，点「从当前重载草稿」恢复；
   也可再连续撤销把整条演示轨从工程中干净撤掉。

**一键真窗自动验收脚本**（纯标准库，无需 numpy/PIL）：先构建 release exe，再执行：

```bash
rustup run 1.91.0 cargo build --release --offline --bin parhelion-studio   # cwd: demos/editor
python -B -X utf8 demos/editor/tools/seam_play_accept.py                  # cwd: 仓库根（在 demos/editor 下用 tools/seam_play_accept.py）
```

脚本启动 `<exe> --play-ctl <ctl_dir>`（cwd 设为 `demos/editor`），从 `ui["seam"]["track_id"]` 动态读取演示轨 id、按 channel 与记录的 `note_id` 精确匹配 pin（不硬编码音符 id），
先验证原 `lead` 轨 notes/pins 未被改动，再用真实鼠标 move/down/up 点击完成上述断言与失配拒绝、rev1/rev2/rev3 切换、
陈旧保护，共保存 `00_initial.png` 至 `07_stale_draft.png` 八张截图与 `summary.json`，结束时用 `close` 正常关闭窗口并校验退出码 0。
默认 `--out-dir` 为 `demos/editor/target/seam-play-accept`（gitignored，自动建 `run_YYYYmmdd_HHMMSS` 时间戳子目录，路径可经 `--out-dir`/`--exe` 覆盖；
不要用 `target/tmp` 或系统临时目录，子进程写 ack JSON 可能被安全软件拒绝）。脚本只验证模型/状态与截图，**不自动播放声音到音箱**；听感验证请人工按 `Space`。

## 快捷键

`V` 选择、`B` 手绘音高、`S` 拆分工具（点选切点，不与轨道独奏冲突）、`M` 合并相邻音符、
`Delete`/`Backspace` 删除、`Ctrl+A` 全选本轨、方向键按吸附微调、`Space` 试听/暂停、
`Esc` 取消预检/退出预览/切回选择、`Ctrl+Z` 撤销、`Ctrl+Y` 或 `Ctrl+Shift+Z` 重做、`Ctrl+S` 保存、
`Ctrl+滚轮` 缩放；鼠标支持左键框选、`Ctrl`/`Shift` 点选加选、中键或 `Alt`+左键拖动平移；
文本框与 IME 候选态下快捷键自动隔离（内联改词框内 `Ctrl+A` 仍为全选文字）。轨道独奏只走轨道行的
`S` 图形按钮。
## 离线与确定性检查模式（仅命令行显式启用）

请先预建输出目录（本机仓库 `target/` 继承 `DENY (DC)` ACL，子进程不便新建子目录）：

```powershell
# 16 张 1920x1080 画廊截图 + manifest（每张带内核状态不变量断言，失败非零退出）
./target/release/parhelion-studio.exe --gallery <已预建目录>

# 序列全逻辑机检（不开像素回读，秒级验证全部分镜里程碑、字幕-模型逐帧机检与卷帘几何恒定）
./target/release/parhelion-studio.exe --sequence hero --sim-check --fps 30 `
  --hero-timeline <hero_timeline.json> --out-dir <已预建目录>
# 加 --sim-audio 可额外把整片立体声底轨 soundtrack.wav 与 manifest.json 写出

# 原生后台交互事件注入（不移动系统鼠标，且隔离真实 OS 指针/键盘事件），由 tools/interactive_play_test.py 驱动
./target/release/parhelion-studio.exe --play-ctl <已预建控制目录>
```

## 导览视频与混音工具链（`tools/`）

| 脚本 | 作用 |
| --- | --- |
| `narration_tts.py` | 调 edge-tts 合成神经旁白并取 WordBoundary 词边界、真实语音跨度；相邻语音重叠则非零退出 |
| `build_hero_timeline.py` | 两遍构建 `hero_timeline.json` 与 `narration_manifest.json`：所有动作 `marks`、字幕（每条 <=20 字、>=1.8s、带模型机检标签）、静止视口平台期与词对齐旁白同源生成 |
| `render_sequence.py` | 驱动 GUI `--stdout-frames` 原始帧编码 H.264 MP4，核对帧序号与 1920x1080 尺寸；传 `--narration` 时调混音并 mux AAC 立体声 |
| `mix_narration.py` | 底轨按语音区间 duck + 叠加旁白 + 软膝限幅 + 两遍 EBU R128 loudnorm（优先纯线性 `linear`，记录 `_loudness.json` 并断言 I/TP） |
| `qa_inspect_video.py` | 对成片做 ffprobe 帧数/声道核对、AAC 后响度/真峰值/静音检测、弯音 A/B 与云尾 F0 实测、卷帘纵向位移亚像素跟踪、章节切场景连续帧不闪机检与精确关键帧/2x2 拼图抽取 |
| `check_flicker.py` | 逐帧扫描成片 A-B-A 闪回、顶部区域突变尖峰与播放头移动时卷帘冻结区间 |
| `build_intro.py` | 生成约 37s 的作品介绍片头（4 段：是什么/三个不同/对账与超范围/底座指标与正片导览，同源字体配色与 TTS 音色、线性响度母带），并以 `xfade` + 无损母带 `acrossfade` 与主体 MP4 拼接成自带介绍的完整视频 |
| `interactive_play_test.py` | 通过 `--play-ctl` 原生事件驱动的交互回归（覆盖拖移/IME 改词/手绘/拆合对账默认不勾与勾选/前发声左缘拖拽/时光机/泳道开关/立体声导出/最小窗口） |

TTS 依赖隔离虚拟环境（`demos/editor/target/venv-tts` 内安装 `edge-tts`，需一次性联网合成）：

```powershell
# 1) 生成时间线与旁白 WAV/manifest（不带 --skip-tts 时全量重录；--skip-tts 复用已有 pass1 WAV 离线重算）
demos/editor/target/venv-tts/Scripts/python.exe tools/build_hero_timeline.py --out-dir <构建目录>

# 2) 渲染 MP4（含旁白混音与线性响度归一）
python -X utf8 tools/render_sequence.py --exe target/release/parhelion-studio.exe --cut hero `
  --fps 30 --crf 16 --preset slow `
  --hero-timeline <构建目录>/hero_timeline.json `
  --narration <构建目录>/narration_manifest.json `
  --narration-gain 0.78 --duck 0.62 `
  --work-dir <已预建工作目录> --out <输出.mp4>

# 3) 成片 QA（用系统 python，需 numpy 与 Pillow）
python -X utf8 tools/qa_inspect_video.py --mp4 <输出.mp4> --work-dir <工作目录> `
  --timeline <构建目录>/hero_timeline.json --narration <构建目录>/narration_manifest.json `
  --out-dir <QA 输出目录> --fps 30

# 4) 连续帧闪烁/冻结复查（A-B-A 闪回、顶部尖峰、播放头移动时卷帘冻结）
python -X utf8 tools/check_flicker.py --mp4 <输出.mp4> --work-dir <工作目录> `
  --timeline <构建目录>/hero_timeline.json --out-json <QA 输出目录>/flicker.json
```

## 常规验证命令

```powershell
cd demos/editor
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --release --offline
rustup run 1.91.0 cargo clippy --offline --all-targets -- -D warnings
python -X utf8 tools/interactive_play_test.py   # 需先 release build；后台事件注入约 1 分钟，磁盘模型断言走 v6 生产解码
```
