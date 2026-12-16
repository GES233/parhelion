# Parhelion 范围决定

状态：脚手架基线

日期：2026-12-02

## 目标

保留 Neume 的纯编辑范式，以 Rust 建立独立内核。迁移对象是行为语义，
不是 Equinox 当前的 app 划分、OTP 进程模型或渲染执行框架。

## 范围内

- 音符、轨道、tempo 与 time signature 编辑；
- 单一 History、跨轨原子命令、undo/redo 分支和 History cursor；
- split、trim、merge、跨轨拖动与 melisma 派生；
- patch 的挂载、卸载、替换与重挂；
- pin 的底料签名、身份裁决、冲突、降级和 redirected repatch；
- preflight 的 History cursor 与 stale-write 校验；
- 无变化不落 History 边、失败不改状态、查询保持只读；
- 后续采用新 schema 的显式版本化持久化。

## 范围外

- Oi/Orchid 图、节点、step、cluster、fan-out/fan-in 与执行器；
- 渲染调度、任务队列、音频 PCM、Python、ONNX 与具体声库；
- Phoenix、Livebook、OTP 进程结构和具体 UI；
- Equinox 工程文件、Pickle codec、legacy envelope 与旧档迁移；
- 与 Elixir 实现逐字节相同的 digest。digest 只需遵守 Parhelion
  自己的稳定规范，并在同一规范版本内可重复。

## 兼容策略

不承诺文件兼容，但仍以行为向量验证编辑语义。Lean NeumeCore 是唯一语义
真值源；向量由其参考实现导出并签入本仓库。常规 Rust 构建与测试不读取
NeumeCore、Equinox 或其他相邻仓库，也不要求安装 Lean、Python 或 Elixir。
Equinox 只作为产品背景，不参与行为裁决。

需要引擎物化结果的可表达性判定通过显式 probe 数据输入完成。核心不启动
worker，不拥有执行图，也不把异步运行时引入领域 API。
