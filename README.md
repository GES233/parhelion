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
DependencyGraph、Syllable、PhonologyRef、Windowing、Pin、PinBinding、PinLifecycle、
PinTransfer、Output、RuntimeSpec、Gestures、Generic（Anchor、Artifact、Cascade、
CheckPipeline、ComputationView、ContentCache、DependencyGraph、Intervention、
Protocol、Repatch、StageGraph）、BodyModel、ScoreAdapter、GridAnchor 和 JSON
回放器，当前通过 **675/675**：
`CoordWarp` **46/46**
（43 条 op、3 条 trace）、`Temporal` **95/95**（83 条 op、12 条 trace）、
`WarpProvider` **48/48**（14 条 op、34 条 trace）、`History` **47/47**
（14 条 op、33 条 trace）、`Workspace` **52/52**（18 条 op、34 条 trace）、
`Resolve` **22/22**（6 条 op、16 条 trace）、`Syllable` **10/10**（10 条 op）、
`PhonologyRef` **13/13**（9 条 op、4 条 trace）、`Windowing` **20/20**
（14 条 op、6 条 trace）、`Pin` **18/18**（8 条 op、10 条 trace）、
`PinBinding` **17/17**（17 条 trace）、`PinLifecycle` **33/33**（2 条 op、31 条 trace）、
`PinTransfer` **71/71**（71 条 trace）、`Output` **36/36**（36 条 trace）、
`RuntimeSpec` **22/22**（15 条 op、7 条 trace）、`Gestures` **15/15**
（15 条 trace）、`Generic` **61/61**（61 条 trace）、`Anchor` **25/25**
（25 条 trace）、`GridAnchor` **24/24**（24 条 trace），另有 130 项 Rust
单元测试（内核 122、宿主 8）。NeumeCore 675 条向量已全部通过；首个跨层产品
验收场景也已通过：

```text
插入 → 编辑 → split → undo/redo
→ 挂载 pin → merge 引发身份冲突 → repatch
```

`tests/vertical_slice.rs` 实际穿过 `SvsHistory`、`Gestures` 与 `PinLifecycle`：
验证 checkpoint 后的命令重放、score pin 的保留重签、duration pin 的机械重定向、
全降级 repatch 的零历史边，以及 stale `history_pin`、死亡 patch ID 和提交期
ID 冲突均不改状态。该场景不替代逐层 conformance 验收。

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
| `parhelion-host` | 生产宿主的纯参考适配 | `parhelion` 门面 |

`parhelion-host` 只依赖内核，反向没有依赖。当前提供 HC-03 的稳定 SHA-256
摘要（`PinBase` 与 `OutputBase`）和 HC-02 的 workspace 作用域 patch ID
铸造；运行期 probe、渲染与缓存适配仍留给后续宿主层。

## Rust 环境

workspace 的最低 Rust 版本为 1.85（edition 2024）；开发工具链通过
`rust-toolchain.toml` 固定为 1.91.0，并声明 rustfmt 与 Clippy 组件。

## 本地验证

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

若 `cargo` 本身是 rustup proxy，可省略 `rustup run 1.91.0`；显式写法也兼容
本机不使用 rustup proxy 的 Scoop cargo shim。`--offline` 只要求依赖已获取，
首次构建仍需正常访问所选 crates.io registry。

完整 675 条向量已签入 `conformance/vectors/`。常规测试只读取本仓库快照，
不依赖相邻的 NeumeCore、Equinox checkout，也不要求 Lean、Python 或 Elixir。
