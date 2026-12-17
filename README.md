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
（25 条 trace）、`GridAnchor` **24/24**（24 条 trace），另有 122 项 Rust
单元测试。NeumeCore 675 条向量已全部通过；
首个跨层产品验收场景是：

```text
插入音符 → 修改 → 拆分 → undo/redo
→ 挂载 pin → 编辑造成冲突 → repatch
```

该场景排在基础 conformance suite 之后，不替代逐层验收。

## Rust 环境

crate 的最低版本为 Rust 1.85（edition 2024）；开发工具链通过
`rust-toolchain.toml` 固定为 1.91.0，并声明 rustfmt 与 Clippy 组件。

## 本地验证

```powershell
rustup run 1.91.0 cargo fmt --check
rustup run 1.91.0 cargo test --offline
rustup run 1.91.0 cargo clippy --offline --all-targets --all-features -- -D warnings
```

若 `cargo` 本身是 rustup proxy，可省略 `rustup run 1.91.0`；显式写法也兼容
本机不使用 rustup proxy 的 Scoop cargo shim。`--offline` 只要求依赖已获取，
首次构建仍需正常访问所选 crates.io registry。

完整 675 条向量已签入 `conformance/vectors/`。常规测试只读取本仓库快照，
不依赖相邻的 NeumeCore、Equinox checkout，也不要求 Lean、Python 或 Elixir。
