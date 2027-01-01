# Parhelion 移植路线

NeumeCore 是定义、定理与检查的唯一真值源；移植定义，不翻译 `*Laws.lean` 的证明，Equinox 不参与行为裁决。Crate 职责与依赖方向见根 [README.md](../README.md)。

## 通过口径

- 完整向量快照签入 `conformance/vectors/neumecore.json`，常规测试只通过 `include_str!` 读取本仓库快照，不访问相邻仓库、Lean 或网络。
- 每个 suite 由 `tests/<suite>.rs` 实际调用内核实现并逐条比较 `op` 结果或 `trace` 每一步；未知 op、未知 fixture 和参数形状错误必须显式失败，不能跳过或复述录制值。
- 回放测试断言实际消费的向量条数；向量未覆盖的定理性质补充 Rust 单元测试。
- 向量中的 digest、provider、minter、probe、renderer、cache 等名字是测试夹具，回放时按 NeumeCore 对应 `*Checks.lean` 的同名定义注入；生产实现另须满足 NeumeCore `docs/HOST_CONTRACTS.md`。

## 分层关卡（全部通过）

| 阶段 | 验收范围 | 累计通过 |
| --- | --- | ---: |
| M1 | CoordWarp | 46 |
| M2 | Temporal、WarpProvider | 189 |
| M3 | History、Workspace、Resolve | 310 |
| M4 | Syllable、PhonologyRef、Windowing | 353 |
| M5 | Pin、PinBinding、PinLifecycle、PinTransfer、Output | 528 |
| M6 | RuntimeSpec、Gestures | 565 |
| M7 | Generic、Anchor、GridAnchor | 675 |
| G5.1 | GenerationGraph | 681 |
| G5.2 | Pitch（精确抽象音高） | 695 |
| 曲线注册表基线 | CurveChannel（通道与阶段标签改为字符串注册表，来源提交 `809a3e7`） | 721 |
| 接缝基线 | Seam（来源提交 `f3a6aa44b1c803cc11147d16d69669be70792119`） | 737 |

当前总计 **737/737**（23 个 suite），各 suite 条数由对应测试断言与 `conformance/vectors/neumecore.json` 给出。宿主适配已落地 HC-03（带版本信封与长度前缀的 SHA-256 规范 digest）与 HC-02（由 workspace ID、`seq`、`idx` 确定性铸造的 `WorkspaceScopedMinter`）。跨层纵向验收 `tests/vertical_slice.rs` 2/2 通过（场景说明见 [semantics.md](semantics.md)）。

## 后续工作与验证

移植关卡已闭合；后续应用层契约见 [application.md](application.md)，桌面宿主与生成图计划见 `demos/editor/README.md` 与 `demos/editor/graph-plan.md`，当前 P3 曲线通道施工方案见 [p3-curve-channel-ui.md](p3-curve-channel-ui.md)。

常规验证命令见根 [README.md](../README.md#本地验证)；单独跑某个套件用 `cargo test --offline --test <suite>`（如 `--test curve_channel`）。
