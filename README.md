# Parhelion

Parhelion 是 **Neume 编辑范式的 Rust 实现**：一个以原子 History、
patch 干预载体和 pin 身份语义为核心的纯编辑内核。

名字中的三个层次保持独立：

- **Neume**：编辑范式；
- **Parhelion**：该范式的 Rust 内核；
- **Equinox**：现有编辑器及其实现/宿主。

## 范围

内核计划覆盖音符与轨道编辑、History、undo/redo、patch、pin、
check/repatch、melisma 和预检的乐观并发纪律。

明确不包含渲染节点图、通用执行器、具体合成运行时、音频处理或 UI。
不要求读取 Equinox 的工程文件。Lean NeumeCore 是唯一语义真值源；
Equinox 仅作为产品背景，不参与行为裁决或向量生成。

详见 [范围决定](docs/scope.md)、[编辑语义基线](docs/semantics.md) 和
[移植路线](docs/porting.md)。

## 当前状态

已实现精确 Coord、Warp、Space、Anchor、Transport、WarpProvider、泛型 History、
OperationArchive、Track、Workspace、Command、CheckEngine、Resolve、Annotation、
DependencyGraph、Syllable、PhonologyRef、Windowing、Pitch、Pin、PinBinding、PinLifecycle、
PinTransfer、Output、RuntimeSpec、Gestures、Generic（Anchor、Artifact、Cascade、
CheckPipeline、ComputationView、ContentCache、Curve、CurveChannel、CascadeChain、
DependencyGraph、Intervention、Protocol、Repatch、StageGraph）、曲线通道实例
（pitch / pitch_offset / duration / scalar_curve）、BodyModel、ScoreAdapter、GridAnchor 和 JSON
回放器，当前通过 **721/721**：
`CoordWarp` **46/46**
（43 条 op、3 条 trace）、`Temporal` **95/95**（83 条 op、12 条 trace）、
`WarpProvider` **48/48**（14 条 op、34 条 trace）、`History` **47/47**
（14 条 op、33 条 trace）、`Workspace` **52/52**（18 条 op、34 条 trace）、
`Resolve` **22/22**（6 条 op、16 条 trace）、`Syllable` **10/10**（10 条 op）、
`PhonologyRef` **13/13**（9 条 op、4 条 trace）、`Pitch` **14/14**（14 条 op）、
`Windowing` **20/20**
（14 条 op、6 条 trace）、`Pin` **18/18**（8 条 op、10 条 trace）、
`PinBinding` **17/17**（17 条 trace）、`PinLifecycle` **33/33**（2 条 op、31 条 trace）、
`PinTransfer` **71/71**（71 条 trace）、`Output` **36/36**（36 条 trace）、
`RuntimeSpec` **22/22**（15 条 op、7 条 trace）、`Gestures` **15/15**
（15 条 trace）、`Generic` **61/61**（61 条 trace）、`Anchor` **25/25**
（25 条 trace）、`GridAnchor` **24/24**（24 条 trace）、`GenerationGraph` **6/6**（6 条 trace）、
`CurveChannel` **26/26**（26 条 op），另有 178 项 Rust
单元测试（内核 157、宿主 8、应用 13）。NeumeCore 721 条向量已全部通过；首个跨层产品
验收场景也已通过：

```text
插入 → 编辑 → split → undo/redo
→ 挂载 pin → merge 引发身份冲突 → repatch
```

`tests/vertical_slice.rs` 实际穿过 `SvsHistory`、`Gestures` 与 `PinLifecycle`：
验证 checkpoint 后的命令重放、score pin 的保留重签、duration pin 的机械重定向、
全降级 repatch 的零历史边，以及 stale `history_pin`、死亡 patch ID 和提交期
ID 冲突均不改状态。该场景不替代逐层 conformance 验收。

`parhelion-app` 提供工程级 `SvsSession`：添加、重命名和删除声乐轨、显式轨道地址的音符编辑、
横移/时值/删除原子批量、拆合与跨轨拖动预检、全局速度写入、手调挂载/卸载/检查
（`PinHost` 显式端口）、重适配预演与提交、越界手调显式比例重排（含多笔单条历史边批次）
和历史时光机只读投影；UI 不接触底层命令、版本旁表或 History 重放入口。音符与绝对音高手调
保留精确 `Pitch`（`Midi` 或 `Ratio`），偏移手调保留精确 `Coord`，点视图用 `PitchValue` 区分域。应用层另有
16 项公开 API 集成验收，覆盖上述用例、轨道隔离、跨轨整体撤销、pin 冲突/降级/恢复、精确 ratio 音高往返与失败原子性。
`SvsSession::set_generation_graph` 按当前游标更新单条人声轨的版本引用；`TrackView::generation_graph` 随历史快照重访。图内容和资源由宿主管理。

时间轴快照投影内核的全局速度事件（整数 milli-BPM）和 TPQN，音符保留乐谱 tick。
初始速度事件为空表示未设置速度，不隐式补默认 BPM；`set_tempo_milli_bpm` 可经同一
History 写入速度轨。音频合成与引擎适配留在宿主侧，不进入纯应用层。
应用边界与 Demo 后续步骤见 [应用层契约](docs/application.md)。

## Crate 布局

根 crate `parhelion` 只作门面，按原有模块路径重导出分层内核；调用方仍使用
`parhelion::editing`、`parhelion::temporal` 等路径。

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `parhelion-temporal` | Coord、Warp、Space、Anchor、Transport | 无 |
| `parhelion-history` | 泛型分支 History、checkpoint 与重放 | 无 |
| `parhelion-generic` | Generic 协议与 Generic pin binding | 无 |
| `parhelion-editing` | WarpProvider、Track、Workspace、Command、Resolve | Temporal、History |
| `parhelion-svs` | Pin、Output、Gestures、Windowing、RuntimeSpec、Instances | Temporal、History、Generic、Editing |
| `parhelion-app` | 应用层：工程级 SvsSession、音符/时值/拆并用例、手调与重适配、undo/redo 与快照 | `parhelion` 门面 |
| `parhelion-host` | 生产宿主的纯参考适配 | `parhelion` 门面 |

`parhelion-host` 只依赖内核，反向没有依赖。当前提供 HC-03 的稳定 SHA-256
摘要（`PinBase` 与 `OutputBase`）和 HC-02 的 workspace 作用域 patch ID
铸造；运行期 probe、渲染与缓存适配仍留给后续宿主层。`parhelion-app` 目前只
依赖领域门面，后续通过显式端口接收宿主能力，不反向依赖具体模型或 UI。

## Rust 环境

workspace 的最低 Rust 版本为 1.85（edition 2024）；开发工具链通过
`rust-toolchain.toml` 固定为 1.91.0，并声明 rustfmt 与 Clippy 组件。

## 本地验证

桌面原型见 [Parhelion Studio 独立 Demo](demos/editor/README.md)。它直接调用应用层窄用例
与显式宿主端口，使用独立 workspace，不参与下面的内核常规构建。当前已支持横向移动、
时值拉伸、手绘音高、音素/时长泳道、拆分合并与显式重适配、时光机、Chimera 物理建模试听、
WAV 导出与工程 JSON 存取。JSON v6 保存会话保留窗口内的完整历史和所有分支图引用，
并支持显式选择生成事实归档，离线查看曲线和播放原音频。无需原声库即可恢复游标、音符、
歌词和原签名手调。执行前按目标核验节点依赖，旧分支或旧输入的迟到结果不能覆盖当前试听；
依赖更换可撤销。未发布旧 JSON 格式不做迁移。这些宿主与 UI 能力不进入纯内核依赖链。

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

若 `cargo` 本身是 rustup proxy，可省略 `rustup run 1.91.0`；显式写法也兼容
本机不使用 rustup proxy 的 Scoop cargo shim。`--offline` 只要求依赖已获取，
首次构建仍需正常访问所选 crates.io registry。

完整 721 条向量已签入 `conformance/vectors/`。常规测试只读取本仓库快照，
不依赖相邻的 NeumeCore、Equinox checkout，也不要求 Lean、Python 或 Elixir。
