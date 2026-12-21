# Parhelion 编辑交互原型

独立的 egui 桌面程序，直接调用 `parhelion-app`。GUI 依赖和构建产物不进入
内核 workspace；此目录是用户授权的 UI 实验，不改变纯内核的依赖边界。

```powershell
# 首次运行需要下载 GUI 依赖；覆盖本机可能设置的离线环境变量。
rustup run 1.91.0 cargo run --manifest-path demos/editor/Cargo.toml --config net.offline=false
# 已缓存依赖后
rustup run 1.91.0 cargo run --manifest-path demos/editor/Cargo.toml --offline
```

启动时载入“风吹过窗边的云”示例。点击音符，在右侧修改歌词和音高并点击
“应用修改”；上下拖动音符可直接改变音高，松手才提交，一次拖动对应一次撤销。
双击空白添加音符，使用顶部吸附和缩放调整工作区。可添加声乐轨并切换，所有
轨道共享撤销/重做。文本框外可用 Ctrl+Z / Ctrl+Y 操作工程历史。

本轮验证编辑手感和布局。尚不支持横向移动、时值拉伸、曲线、音素编辑、工程
存盘。关闭窗口会丢失此次编辑，重启重新载入示例。
工程速度尚未设置，标尺显示四分音符拍位置；顶部“试听 BPM”仅用于 Chimera
物理建模引擎的即时试听，不写入内核工程速度轨。点击“▶ 试听”或按空格键可渲染
并播放当前声乐轨，支持男声/女声/童声切换。默认内置示例乐句及常用汉字词典，
也可通过 `CHIMERA_MANDARIN_DICT` 指定完整普通话词典文件。

中文字体优先读取 `PARHELION_FONT` 指定路径，否则尝试 Windows 微软雅黑、
Linux Noto Sans CJK、macOS PingFang。字体在宿主读取，不随仓库分发。未找到
字体时显示英文提示；必要时指定支持中文的 TTF/TTC 文件。

请重点试：中文输入法候选态、选中与滚动、125%/150% DPI、拖动是否跟手、
一次拖动一次撤销是否符合预期，以及右侧属性是否挤占卷帘。未应用的属性输入
在切换音符/轨道或撤销时放弃，界面对此有提示。

验证命令：

```powershell
rustup run 1.91.0 cargo fmt --manifest-path demos/editor/Cargo.toml --check
rustup run 1.91.0 cargo clippy --manifest-path demos/editor/Cargo.toml --offline -- -D warnings
```
