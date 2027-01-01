# Parhelion

Parhelion 是一个以原子 History、patch 干预载体和 pin 身份语义为核心的编辑范式（Neume）的 Rust 实现。

名字中的三个层次保持独立：

- **Neume**：编辑范式；
- **Parhelion**：该范式的 Rust 内核；
- **Equinox**：2026 年下半年开发的 PoC 编辑器及其实现/宿主。

## 范围

内核覆盖音符与轨道编辑、tempo、原子 History 与 undo/redo、patch 挂载与 repatch、pin 身份裁决、冲突/降级和 preflight 的 `history_pin` 校验。

明确不包含 Oi/Orchid 图与渲染执行器、渲染调度、音频 PCM、Python/ONNX、具体合成运行时、插件或 UI（桌面原型的宿主实验在独立 workspace `demos/editor`）。不读取 Equinox 工程文件或旧档格式，不承诺与 Elixir digest 逐字节一致（digest 只需在 Parhelion 自身规范版本内稳定可复现）。

Lean NeumeCore 是唯一语义真值源；Equinox 仅作为产品背景，不参与行为裁决或向量生成。领域规则见 [编辑语义基线](docs/semantics.md)，分层移植口径见 [移植路线](docs/porting.md)。

## 当前状态

已实现精确 Coord/Warp/Space/Anchor/Transport、History、Editing、SVS（Pin、PinBinding、PinLifecycle、PinTransfer、Output、Windowing、RuntimeSpec、Gestures、Pitch、Seam 等）、Generic 协议（含 Curve、CurveChannel 注册表与 CascadeChain）、GridAnchor、GenerationGraph 与 JSON 回放器。NeumeCore 向量当前通过 **737/737**（23 个 suite；来源为 NeumeCore 提交 `f3a6aa44b1c803cc11147d16d69669be70792119`），另有 Rust 单元测试、应用层集成测试及 `tests/vertical_slice.rs` 的 2 条跨层场景（checkpoint 重放、pin 保留重签/机械重定向、全降级零历史边与 stale 写入失败隔离）通过。逐层向量与测试基线见 [conformance/vectors/README.md](conformance/vectors/README.md)。

`parhelion-app` 提供工程级 `SvsSession`，对 UI 暴露窄用例（轨道与音符编辑、手调与重适配、显式宿主端口、历史快照与持久化档案），不暴露底层命令或 History 重放；详细契约见 [应用层契约](docs/application.md)。

## Crate 布局

根 crate `parhelion` 只作门面重导出，调用方使用 `parhelion::editing`、`parhelion::temporal` 等路径。

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `parhelion-temporal` | Coord、Warp、Space、Anchor、Transport | 无 |
| `parhelion-history` | 泛型分支 History、checkpoint 与重放 | 无 |
| `parhelion-generic` | Generic 协议与 Generic pin binding | 无 |
| `parhelion-editing` | WarpProvider、Track、Workspace、Command、Resolve | Temporal、History |
| `parhelion-svs` | Pin、Output、Gestures、Windowing、RuntimeSpec、Instances | Temporal、History、Generic、Editing |
| `parhelion-app` | 应用层：工程级 SvsSession 窄用例、历史投影与 archive | `parhelion` 门面 |
| `parhelion-host` | 纯参考宿主适配：SHA-256 digest（HC-03）与 workspace patch ID 铸造（HC-02） | `parhelion` 门面 |

`parhelion-host` 只依赖内核；`parhelion-app` 不反向依赖具体模型、音频或 UI。

## 本地验证

桌面原型见 [Parhelion Studio](demos/editor/README.md)。workspace 使用 edition 2024（最低 Rust 1.85），`rust-toolchain.toml` 固定 1.91.0 及 rustfmt、Clippy。

```powershell
rustup run 1.91.0 cargo fmt --all --check
rustup run 1.91.0 cargo test --workspace --offline
rustup run 1.91.0 cargo clippy --workspace --all-targets --all-features --offline -- -D warnings
```

若 `cargo` 本身是 rustup proxy，可省略 `rustup run 1.91.0`。`--offline` 只要求依赖已获取，首次构建仍需访问 crates.io registry。

完整向量已签入 `conformance/vectors/`。常规测试只读取本仓库快照，不依赖相邻的 NeumeCore、Equinox checkout，也不要求其他语言运行时。
