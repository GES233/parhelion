# Parhelion 编辑语义基线

本文只固定首版不可丢失的领域规则；具体命令、错误和 pin schema 的支持矩阵
随首个行为里程碑补齐。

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
4. 冲突必须显式呈现；不得静默丢弃、静默重签或把失败降级为成功。
5. repatch 必须区分保留重签、机械重定向与降级结果。
6. preflight 令牌绑定编辑地址和 `history_pin`；提交前必须拒绝 stale write。

## 纯度与数值

1. 核心 API 只消费和返回纯数据，不暴露进程、worker 或执行图句柄。
2. 引擎 probe 是显式输入；产生 probe 的适配器不属于核心。
3. 身份底料与摘要输入使用规范化的精确值，不把原始浮点误差写入身份。
4. 音频、合成、缓存调度与 UI 不得反向复制编辑或 pin 语义。

## 首个纵向验收场景

```text
insert → edit → split → undo → redo
→ mount pin → 引发身份冲突 → repatch
```

该场景保留为基础 conformance suite 之后的产品级纵向验收。实现顺序先按
NeumeCore 分层跑绿对应 suite，不用一个纵向场景倒逼临时数据模型。
