# 行为向量

`neumecore.json` 是 Lean [NeumeCore](https://github.com/Harmonic-Loom/NeumeCore) 参考实现导出的语言无关黄金向量，
用于验证 Parhelion 的编辑语义，NeumeCore 是唯一语义真值源。

当前基线：

- NeumeCore 来源：提交 `f3a6aa44b1c803cc11147d16d69669be70792119`（分支 `feat/seam-schema`）；工具链：Lean 4.36.0；
- 格式：`neumecore-conformance/1`；
- 总计 737 条：`op` 286、`trace` 451、`assert` 0（23 个 suite）；
- Parhelion 当前通过：**737/737**，含 `Seam` 16 条（10 条 op、6 条 trace）、`GenerationGraph` 6 条 trace
  与 `CurveChannel` 26 条 op。

在 NeumeCore checkout 中重新生成（输出路径按本机调整）：

```powershell
lake build
lake exe neume_core --emit-vectors D:/CodeRepo/Qy/parhelion/conformance/vectors/neumecore.json
```

只有参考侧全部检查通过后导出才会写文件。常规 `cargo test` 通过 `include_str!`
只读取本仓库内的快照，不调用 Lean 也不依赖相邻 checkout。
向量中的宿主回调 fixture 按各 NeumeCore `*Checks.lean` 的同名定义实现；
未支持的操作必须显式失败，不得跳过或复述录制结果。
