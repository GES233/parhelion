# Parhelion 编辑语义基线

本文固定内核不可丢失的领域规则；行为细节以 Lean NeumeCore 定义与 `*Checks.lean` 为准（定理 > 检查 > 文档 > 直觉）。

## History

1. 所有可撤销编辑都通过原子 command 进入同一 History。
2. 一个跨轨手势只落一条 History 边，undo 一次恢复整个手势。
3. 无变化编辑不落边；失败编辑不改变工程或 History。
4. 查询只读；undo/redo 以权威 cursor 和分支规则工作。
5. History cursor 一律称 `history_pin`，不得与干预身份的 pin 混称。

## 干预载体与身份

1. 干预是领域意图，patch 是其持久载体，pin 是其身份与裁决语义。
2. patch 保存内容、锚点、channel 与底料摘要；pin 不另存第二份内容。
3. 挂载、卸载、替换和 repatch 都是可撤销编辑。
4. 冲突必须显式呈现；不得静默丢弃、静默重签或把降级伪装成成功。
5. repatch 必须区分保留重签、机械重定向与降级结果。
6. preflight 令牌绑定编辑地址和 `history_pin`；提交前必须拒绝 stale write。
7. 轨道绑定接缝（`SvsExtras.seam`）时，pin 所属 channel 经接缝路由与输入槽 `source` 决定其 `phonology_digest` 与 probe
   命名空间；`source` 显式指向的来源不可用时必须显式呈现或拒绝，不得回退轨道默认音系摘要或 probe。pin 身份底料使用解析后的
   `phonology_digest`，不含物化 probe 结果，probe 只用于可表达性检查与模型错误归因。单独换图允许在不兼容时保留存量接缝意图与
   pin 并落历史边（只读检查按 channel 报告失配、不连坐兼容路由），显式原子绑定表单与新 pin 挂载则积极拒绝不兼容输入。

## 纯度与数值

1. 核心 API 只消费和返回纯数据，不暴露进程、worker 或执行图句柄；Coord/Warp 层禁止浮点，坐标规范化为正分母最简分数。
2. 引擎 probe 是显式输入；产生 probe 的适配器、渲染调度和缓存不属于内核。
3. 身份底料与摘要输入使用规范化的精确值，不把原始浮点误差写入身份；digest 在自身规范版本内稳定可复现，不要求与 Elixir 逐字节一致。
4. 音频、合成、缓存调度与 UI 不得反向复制编辑或 pin 语义；不兼容 Equinox 工程文件与旧档格式。

## 跨层纵向验收

`tests/vertical_slice.rs` 已落地 2 条产品级场景，覆盖：

```text
insert → edit → split → undo → redo
→ mount pin → 引发身份冲突 → repatch
```

并验证 checkpoint 后的命令重放、pin 保留重签与机械重定向、全降级零历史边，以及 stale `history_pin`、死亡 patch ID 和提交期 ID 冲突失败不改状态。该场景补充而不替代逐层 conformance 向量。
