# 工程级应用边界

`parhelion-app` 持有编辑状态。UI 可以选择显示哪一条声乐轨，但轨道选择属于 UI，
不能成为 Session 的隐式写入目标。所有轨道共用一份 History。

## 当前调用契约

```rust
use parhelion_app::{NewNote, NoteContent, NoteEdit, SvsSession};

fn demo() -> Result<(), parhelion_app::AppError> {
    let mut session = SvsSession::new("demo", "lead", 480)?;
    session.add_vocal_track(session.history_pin(), "harmony")?;
    for track in ["lead", "harmony"] {
        session.insert_note(session.history_pin(), track, NewNote::new("n1", 0, 480, 60))?;
    }
    let snapshot = session.snapshot();
    session.update_notes(snapshot.history_pin, vec![
        NoteEdit { track_id: "lead".into(), note_id: "n1".into(), content: NoteContent::new(62) },
        NoteEdit { track_id: "harmony".into(), note_id: "n1".into(), content: NoteContent::new(67) },
    ])?;
    session.undo(session.history_pin())?; // 两轨一起恢复
    Ok(())
}
```

音符地址是 `(track_id, note_id)`；`after_id` 只定位目标轨中的音符。
`SessionSnapshot.tracks` 按工程轨道顺序返回，轨内音符保持身份空间顺序，
不能假设按起始时间排序。`snapshot.note(track_id, note_id)` 用于定位音符。

所有写入与 `undo`/`redo` 都检查调用方提供的 `HistoryPin`（`ensure_current`），
失败抛 `AppError::StaleHistory` 且不改工程或游标。UI 应传入它所显示快照的游标，
不应在提交前重新读取游标掩盖陈旧输入；宿主内部脚本若已明确同步过状态，也应保证
传入的 `expected` 就是当前游标。空输入和全部无变化返回 `changed: false`，不落历史边。

## 乐谱手势、时值与速度

- `add_vocal_track` / `rename_vocal_track` / `remove_vocal_track` 管理声乐轨（改名只改显示名，删除可撤销重做；demo UI 另行限制至少保留一条轨）；
- `set_generation_graph(expected, track_id, target)` 设置或清除指定人声轨绑定的 `(graph_id, revision)`，走普通历史边；图内容与资源由宿主管理；
- `insert_note` / `update_note` / `update_notes` 编辑音符内容；`retime_notes` 一次原子
  调整横移、时值或音高，跨轨合并成一批提交；`delete_notes` 批量删除音符。
- `split_note`、`merge_notes`、`drag_note_across` 执行结构手势；`preview_gesture`
  用同一组 `PinHost` 端口只读预演手势（运输了多少手调、执行后非生效手调数、预检是否
  通过），供 UI 在落历史边前显示预检横幅。已提交的旧 `HistoryPin` 在预检后保持不变。
- `set_tempo_milli_bpm` 通过同一 History 修改内核全局 tempo 轨（整数 milli-BPM），
  不在应用层另存速度状态。初始 `timeline.tempo_events` 为空表示未设置速度，不隐式补默认
  BPM；`from_score` 可显式给定初始速度。
- `timeline.tpqn` 必须大于零；宿主试听倍率、播放游标和音频调度不属于工程编辑状态。
  内核速度检查（首事件 tick 0、速度为正、位置严格递增）由底层复用。

## 手调、检查与重适配（显式宿主端口）

手调与底料计算需要宿主能力，全部通过 `PinHost` 显式参数进入，应用层自身不读全局状态、
不依赖 `parhelion-host`（测试开发依赖除外）或具体模型：

- `PinHost.digest`：稳定底料摘要函数；
- `PinHost.voicebank_digest` / `phonology_digest`：可选声库/音系摘要；
- `PinHost.phonemes`：由 `NoteContent` 映射到内核音素字符串序列的纯闭包；
- `PinHost.mint_id`：workspace 作用域 patch ID 铸造函数（如 host 的 `WorkspaceScopedMinter`）。

窄用例覆盖：

- `inspect_pins` / `inspect_pins_at`：逐笔状态（`Effective`、`NeedsReview`、`Inapplicable`、
  `Paused`）、原因标签、整轨 `track_passed` 和通过准入的 lowering 曲线/时长投影。
- `upsert_pin` / `upsert_pins`：按 `(track, note, channel)` 原子替换或挂载一笔/多笔手调，
  同一批同音符同通道重复会被拒绝；运行时入口不接受自带 `base_digest`（持久恢复走
  `from_score` / `PinDraft::DurationRef` 等显式持久入口，绝不静默重签旧冲突）。
- `note_member_index(notes, note_id)`：只读计算音符在当前轨音符序列中的成员下标
  （与内核 `memberships_of` 一致），宿主可在结构手势前记录成员归属与音素角色，供对账
  界面展示合并前引用去向；纯函数，不读全局状态。`PinKind::Duration` 的展示标签为
  `音素时长`；`PinDraft::Duration { index, duration_tick }` 的 `index` 对应
  `PinHost.phonemes` 序列下标，界面必须在宿主音素映射与内核查验之间保持一致。
- `discard_pins`：显式卸载；`preview_repatch` / `apply_repatch`：只读预演与显式重适配。
  全降级方案返回 `changed: false` 且游标、节点数、工程均不变；勾选部分时只提交所选可落项，
  整组一次 `undo` 退回。
- 越界音高曲线由用户显式确认后调用 `rescale_pitch_pin_into_note` 或
  `rescale_pitch_pins_into_notes`：多笔先算完全部草稿再一次 `upsert_pins` 提交，只落一条
  历史边；任一笔非法整批不改。内核从不自动截断或压缩越界点。

## 历史视图与游标语义

- `undo`/`redo` 复用内核 `History` 的 `cursor` 扫掠规则（数值 `cursor ± 1`），语义以
  NeumeCore `History` 向量为准。UI 的「撤销/重做」按钮直接调用这一对窄方法。
- `history_nodes` 返回节点 `pin`（`HistoryPin`）、`parent`、中文/原始标签映射用原始 `label`
  与 checkpoint 标记；`snapshot_at(pin)` 只读物化任意节点快照且不移动游标；`jump_to`
  把当前游标移动到指定节点（不新增历史边）。
- 只读预览用 `snapshot_at` 取得快照（demo UI 将所选预览节点保存在自身 `preview_node` 状态中，
  该字段不是 `SvsSession` 方法）；真正写入必须针对当前游标，不能在旧快照上直接写入。
- 宿主持久化使用 `archive() -> SessionArchive` 和 `SvsSession::from_archive`；档案包含
  保留窗口内的全部节点、父边、已解析命令、checkpoint、游标及窗口参数。恢复逐分支验证
  工作区和重放一致性，失败不发布会话；不需要 `PinHost`，不调用声库、不重签或丢弃手调。
  档案是面向宿主编解码器的纯数据端口，不用于 UI 构造编辑命令；继续编辑仍走窄用例。
  既有 History 压缩规则不变，已淘汰的窗口外节点不在档案中。

## 尚未在纯应用层提供的能力

- 工程文件格式读写与版本迁移属于宿主适配（demo 的 JSON v6 在 `demos/editor/src/project/mod.rs`，
  完整历史编解码在 `src/project/history.rs`，可选生成归档在 `src/project/generated.rs`；
  v6 还锁定默认图及节点依赖，未发布旧格式不做迁移）；`parhelion-app` 不读写文件系统，也不依赖 JSON。
- 音频合成、声卡播放、Chimera 模型调用与 UI 均不属于 `parhelion-app`；demo 通过显式端口与
  独立宿主 crate 组合这些能力。
