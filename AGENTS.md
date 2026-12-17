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
rustup run 1.91.0 cargo fmt --check
rustup run 1.91.0 cargo test --offline
rustup run 1.91.0 cargo clippy --offline --all-targets --all-features -- -D warnings
```

若 `cargo` 是 rustup proxy，可省略 `rustup run 1.91.0`。本机 Scoop cargo shim 不是
rustup proxy，因此显式写法最稳妥。`--offline` 用于依赖已获取后的常规验证；首次
构建仍需要可用的 crates.io registry。

当前基线：**675/675**，即 `CoordWarp` **46/46**（43 op + 3 trace）、`Temporal`
**95/95**（83 op + 12 trace）、`WarpProvider` **48/48**（14 op + 34 trace）、
`History` **47/47**（14 op + 33 trace）、`Workspace` **52/52**（18 op + 34 trace）、
`Resolve` **22/22**（6 op + 16 trace）、`Syllable` **10/10**（10 op）、
`PhonologyRef` **13/13**（9 op + 4 trace）、`Windowing` **20/20**
（14 op + 6 trace）、`Pin` **18/18**（8 op + 10 trace）、`PinBinding` **17/17**
（17 trace）、`PinLifecycle` **33/33**（2 op + 31 trace）、`PinTransfer` **71/71**
（71 trace）、`Output` **36/36**（36 trace）、`RuntimeSpec` **22/22**
（15 op + 7 trace）、`Gestures` **15/15**（15 trace）、`Generic` **61/61**
（61 trace）、`Anchor` **25/25**（25 trace）与 `GridAnchor` **24/24**
（24 trace），另有 122 项 Rust 单元测试。NeumeCore 675 条向量已全部通过；
`tests/vertical_slice.rs` 的 2 条跨层产品场景也已通过（保留重签、机械重定向、
全降级零边、checkpoint 重放与失败隔离）。这些场景不能替代逐层向量。

## 2. 目录与依赖边界

```text
src/temporal/       精确 Coord、Warp、Op、Space、Anchor 与 Transport
src/editing/        WarpProvider、OperationArchive、Track、Workspace、Command、Resolve 与 Annotation
src/generic/        不依赖 SVS 的公共协议：Anchor、Artifact、Cascade、
                    CheckPipeline、ComputationView、ContentCache、DependencyGraph、
                    Intervention、Protocol、Repatch 与 StageGraph
src/instances/      公共实例：BodyModel、ComputationExamples、GridAnchor 与 ScoreAdapter
src/score.rs        乐谱与轨道的未来边界，不拥有精确坐标
src/history.rs      泛型分支历史、checkpoint、squash、undo/redo 与恢复
src/edit.rs         编辑手势到原子历史提交的未来边界
src/intervention.rs patch 持久载体的未来边界
src/pin.rs          pin 身份底料、payload 分派、替换隔离与 probe 规约
src/pin_binding.rs  Generic pin 对齐、证据、缓存审查与联合裁决
src/pin_lifecycle.rs pin 可表达性、身份裁决、repatch 与投影
src/pin_transfer.rs 标签、移植、来源、标注与 Generation 查询
src/output.rs       输出投影、合并、管线、输出锚与编辑器
src/runtime_spec.rs 渲染任务、混音路由、globals 门禁与轨道 extras 同步
src/gestures.rs     拆分、合并、跨轨拖动与单历史边提交
src/phonology/     melisma 派生、stable segment ref 与显式 probe 输入
src/windowing.rs    RestSplit3Beats 分窗与显式 render/cache 回调

tests/common/         纯 JSON 解码/编码与通用回放器
tests/coord_warp.rs   CoordWarp dispatcher 与套件验收
tests/temporal.rs     Temporal dispatcher、fixture 与套件验收
tests/warp_provider.rs WarpProvider dispatcher、fixture 与套件验收
tests/history.rs      History dispatcher、fixture 与套件验收
tests/workspace.rs    Workspace dispatcher、fixture 与套件验收
tests/resolve.rs      Resolve dispatcher、fixture 与套件验收
tests/syllable.rs     Syllable dispatcher 与套件验收
tests/phonology_ref.rs PhonologyRef dispatcher、fixture 与套件验收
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
tests/vertical_slice.rs 跨层产品场景：编辑、手势、undo/redo、pin 冲突与 repatch

conformance/vectors/neumecore.json  签入的完整 675 条参考向量
```

依赖方向保持 Temporal → Editing → SVS；Generic 不反向依赖 SVS/Instances。
核心代码不依赖 Tokio、文件系统、网络、UI 或异步运行时。`serde_json` 只属于测试；
生产内核不需要 JSON 也能使用。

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

向量快照来自 NeumeCore 提交 `161e3ba`（Lean 4.36.0）。只有有意升级语义基线时，
才在 NeumeCore checkout 重新生成，并同步更新来源提交与全部受影响实现：

```powershell
lake build
lake exe neume_core --emit-vectors D:/CodeRepo/Qy/parhelion/conformance/vectors/neumecore.json
```

导出前参考侧必须 675/675 通过。不要为了让当前套件变绿而局部重导或裁剪文件。

## 5. 当前下一步

M7 已完整通过：`Generic` 61 条、`Anchor` 25 条与 `GridAnchor` 24 条，当前为
675/675；首个跨层纵向验收也已由 `tests/vertical_slice.rs` 2/2 通过。下一步为应用层
实现满足 `docs/HOST_CONTRACTS.md` 的生产宿主适配。

保持 M1 至 M7 全绿。内核范围外不包含 UI、远程渲染或插件。

## 6. 提交前自检

- [ ] 上述 fmt、test、Clippy 三条命令全部通过。
- [ ] 新增 suite 的实际消费条数与文档一致。
- [ ] 没有浮点进入精确时间层，没有新增 `unsafe`。
- [ ] 没有新增绕过内核的运行时依赖或全局可变状态。
- [ ] 没有修改向量来掩盖失败，没有读取 Equinox 作为行为 oracle。
- [ ] 新注释和文档描述的是当前行为，而非计划中的旧状态。
