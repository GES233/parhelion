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

生成图已支持无界面编辑、变更重放、按目标执行、端口覆盖、缓存与两阶段检查。顶部基底唱法只改当前轨，支持撤销、重做和历史试听；未绑定的轨道沿用工程默认唱法。Chimera 试听、导出与录制共用八节点图。工程 JSON v6 保存完整历史窗口与图版本分支，重开恢复保留窗口内的撤销/分支历史与图绑定。后续验收见[双 DAG 施工计划](graph-plan.md)。

- `src/main.rs` 负责启动与帧编排。`src/app/` 放编辑器状态、会话控制和操作：`state.rs` 组织选区、拖拽、视口、播放、缓存等状态；`controller.rs` 的 `SessionController` 持有会话和适配器注册表，桌面端与无头端共用这一实现；`actions/` 下的 `note_actions.rs`、`pin_actions.rs`、`history_actions.rs` 和 `generated_actions.rs` 负责写入与反馈。
- `src/app/files.rs` 的 `install_project` 统一处理打开 JSON 和确认导入 MIDI 后的状态切换。仅预览时不切换会话。
- `src/ui/` 放界面层：`theme.rs`、`icons.rs` 提供视觉 token 与图标，`chrome.rs`、`sidebar.rs` 是顶栏与侧栏，`roll/` 是钢琴卷帘（`roll/canvas.rs` 组织图层，`canvas/layers.rs` 只读绘制，`canvas/pointer.rs` 处理输入），`inspector/` 分开属性、对账列表、单项和页脚，`note_strip.rs` 是历史卡片与音轨概览共用的音符条带预览组件。
- `src/audio/` 放声乐与音频：`mix.rs` 离线混音，`synth.rs` 合成与播放，`curve.rs` 音高曲线求值，`phonetics.rs` 歌词与音素桥接。
- `src/media/` 包含试听与导出共享的 `pipeline`，以及仅随 `demo-harness` 编译的 `Recorder`。录制器内部的 `automation` 管理截图和事件回放，`hero` 编排导览分镜。
- `src/project/` 放工程与 MIDI：`mod.rs` 保存 JSON v6，`midi.rs` 负责 SMF 导入导出，`generated.rs` 与 `history.rs` 负责生成产物归档和历史载荷编码。
- `src/adapter/` 放生成图适配、依赖核验与执行；`src/app/diagnostics.rs` 向交互回放提供只读 UI 状态投影。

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
  显式音素可手动应用；音素时长用可点选的音素标签直接切换目标段，以毫秒拖动、松手生效（旁显对应拍数），
  按对应拍数换算毫秒；头部不展示内部音符 ID；
- 历史分支：点「历史」查看版本派生关系，拖动画布浏览，点「定位当前」回到编辑位置。
  同一父版本派生的分支分行展示，历史窗口压缩后允许多个起点。点击卡片只读预览快照（左栏同步快照音符数与手调
  统计、右栏显示版本差异与 A/B 试听），`Esc` 或顶部主按钮优先退出预览；`Ctrl+Z` /
  `Ctrl+Shift+Z` 遵循 NeumeCore `History` 数值游标扫掠定律，应用层不另造历史语义；
- 工程存取与速度：写入 demo 私有 JSON v6，保存保留窗口内全部历史分支、游标、已解析命令、
  checkpoint、身份墓碑及原签名手调；收集所有历史分支引用的图，当前已撤销绑定或轨道也不遗漏。
  无需声库即可打开并继续编辑，不调用推理、音素、摘要或 ID 分配端口；手调有效性留待显式检查。
  默认图与各节点的版本、内容摘要也一并保存；未发布旧格式明确拒绝，不做迁移。沿用内核历史窗口，不恢复此前已被压缩淘汰的历史；
  顶栏 `BPM` 拖动时只预览数值，松手（或输入回车/失焦）一次写入内核全局速度轨（1 次拖动 = 1 步可撤销 History）；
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
  默认内置示例词典，可用环境变量 `CHIMERA_MANDARIN_DICT` 指定完整普通话词典；无音频输出
  设备时仍完成 PCM 渲染并提示，可正常导出 WAV。

字体：内嵌 Inter、JetBrains Mono、Noto Sans SC 的 OFL 子集（`assets/fonts/` 附许可），
额外汉字与 IPA 扩展字符回退到宿主系统字体。`PARHELION_FONT` 可指定额外 CJK 字体路径；
`python tools/build_fonts.py --src-dir <源 TTF 目录>` 可重新生成子集（纯开发工具）。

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
