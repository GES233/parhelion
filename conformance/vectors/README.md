# 行为向量

`neumecore.json` 是 Lean NeumeCore 参考实现导出的语言无关黄金向量，
用于验证 Parhelion 的编辑语义，而不是兼容 Equinox 工程文件格式。
NeumeCore 是唯一语义真值源；Equinox 不参与向量生成或行为裁决。

当前基线：

- NeumeCore 源提交：`809a3e7`；工具链：Lean 4.36.0；
- 格式：`neumecore-conformance/1`；
- 总计 721 条：`op` 276、`trace` 445、`assert` 0（22 个 suite）；
- Parhelion 当前通过：**721/721**，含 `Pitch` 14 条 op、`GenerationGraph` 6 条 trace 与 `CurveChannel` 26 条 op。

在 NeumeCore checkout 中重新生成（输出路径按本机调整）：

```powershell
lake build
lake exe neume_core --emit-vectors D:/CodeRepo/Qy/parhelion/conformance/vectors/neumecore.json
```

只有参考侧全部检查通过后导出才会写文件。常规 `cargo test` 通过 `include_str!`
只读取本仓库内的快照，不调用 Lean、Python、Elixir，也不依赖相邻 checkout。
向量中的宿主回调 fixture 按各 NeumeCore `*Checks.lean` 的同名定义实现；
未支持的操作必须显式失败，不得跳过或复述录制结果。
