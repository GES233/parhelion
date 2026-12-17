# Parhelion 移植路线

本文把 NeumeCore 的定义转换为逐层可验收的 Rust 工作。真值源、定理与检查均在
NeumeCore；Equinox 不参与行为裁决。移植定义，不翻译 `*Laws.lean` 的证明。

## 通过口径

- 完整向量快照签入 `conformance/vectors/neumecore.json`，常规测试不访问相邻仓库。
- 每个 suite 由 Rust integration test 实际调用对应实现，并逐条比较 `op` 结果或
  `trace` 每一步结果；未知操作、未知 fixture 和参数形状错误必须失败，不能跳过。
- 通过数只计算实际消费的向量。未完整达到 675/675 前，不宣称完整 NeumeCore 等价。
- 向量覆盖采样场景，目标语言仍需为定理表达的一般性质补充自己的测试。

## 分层关卡

| 阶段 | 验收范围 | 累计目标 | 状态 |
| --- | --- | ---: | --- |
| M1 | CoordWarp | 46 | **46/46 通过** |
| M2 | Temporal、WarpProvider | 189 | **189/189 通过** |
| M3 | History、Workspace、Resolve | 310 | **310/310 通过**（History 47/47、Workspace 52/52、Resolve 22/22） |
| M4 | Syllable、PhonologyRef、Windowing | 353 | **353/353 通过**（Syllable 10/10、PhonologyRef 13/13、Windowing 20/20） |
| M5 | Pin、PinBinding、PinLifecycle、PinTransfer、Output | 528 | **528/528 通过**（Pin 18/18、PinBinding 17/17、PinLifecycle 33/33、PinTransfer 71/71、Output 36/36） |
| M6 | RuntimeSpec、Gestures | 565 | **565/565 通过**（RuntimeSpec 22/22、Gestures 15/15） |
| M7 | Generic、Anchor、GridAnchor | 675 | **675/675 通过**（Generic 61/61、Anchor 25/25、GridAnchor 24/24） |

每层先扩展 conformance dispatcher 和 JSON 形状支持，再实现定义文件要求的纯数据
与纯函数。模块可以按 Rust 习惯组织，但依赖方向保持 Temporal → Editing → SVS；
公共 Generic 不反向依赖 SVS 或 Instances。

## 宿主回调与 fixture

向量中的 digest、provider、minter、probe、renderer、cache 等名字是测试夹具，
不是生产实现。回放时按 NeumeCore 对应 `*Checks.lean` 的同名定义注入等价行为；
生产实现可以更换算法，但必须另行满足 NeumeCore `docs/HOST_CONTRACTS.md`。
`CoordWarp` 不需要宿主 fixture。

## 纵向验收

基础 suite 之后，再实现并验收：

```text
insert → edit → split → undo → redo
→ mount pin → 身份冲突 → repatch
```

该场景用于检查跨层产品行为，不替代逐层向量，也不用来倒逼临时数据模型。
UI、远程渲染、插件和具体工程文件格式不属于当前移植关卡。

## 常规验证

```powershell
rustup run 1.91.0 cargo fmt --check
rustup run 1.91.0 cargo test --offline
rustup run 1.91.0 cargo clippy --offline --all-targets --all-features -- -D warnings
```

单独检查当前套件：

```powershell
rustup run 1.91.0 cargo test --offline --test coord_warp -- --nocapture
rustup run 1.91.0 cargo test --offline --test temporal -- --nocapture
rustup run 1.91.0 cargo test --offline --test warp_provider -- --nocapture
rustup run 1.91.0 cargo test --offline --test history -- --nocapture
rustup run 1.91.0 cargo test --offline --test workspace -- --nocapture
rustup run 1.91.0 cargo test --offline --test resolve -- --nocapture
rustup run 1.91.0 cargo test --offline --test syllable -- --nocapture
rustup run 1.91.0 cargo test --offline --test phonology_ref -- --nocapture
rustup run 1.91.0 cargo test --offline --test windowing -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_binding -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_lifecycle -- --nocapture
rustup run 1.91.0 cargo test --offline --test pin_transfer -- --nocapture
rustup run 1.91.0 cargo test --offline --test output -- --nocapture
rustup run 1.91.0 cargo test --offline --test runtime_spec -- --nocapture
rustup run 1.91.0 cargo test --offline --test gestures -- --nocapture
rustup run 1.91.0 cargo test --offline --test generic -- --nocapture
rustup run 1.91.0 cargo test --offline --test anchor -- --nocapture
rustup run 1.91.0 cargo test --offline --test grid_anchor -- --nocapture
```

`cargo` 为 rustup proxy 时可省略 `rustup run 1.91.0`。离线参数只用于依赖已
获取后的常规验证，不表示首次构建不需要 registry。
