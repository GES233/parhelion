# 工程级应用边界

`parhelion-app` 持有编辑状态。Demo 可以只显示一条声乐轨，但轨道选择属于 UI，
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

`update_notes` 是具体的内容修改用例，不是任意命令执行器。它把同轨修改归并，
跨轨只提交一次；任一地址无效或重复都会拒绝整批。空输入和全部无变化不落边。
所有写入，包括新增轨道、undo/redo，都检查调用方提供的 `HistoryPin`。
UI 应传入其所显示快照的游标，不应在提交前重新读取游标掩盖陈旧输入。

## 时间轴与变速边界

- 音符 `start_tick` / `end_tick` 是乐谱位置，`timeline.tpqn` 必须大于零。
- `timeline.tempo_events` 投影内核全局 tempo 轨，事件包含 tick 和整数
  milli-BPM；120 BPM 表示为 120000。全局 tempo 轨不作为声乐轨暴露。
- 初始列表为空，表示未设置速度。当前应用层尚无速度写入和播放时间换算接口。
- 后续速度用例应通过同一 History 修改内核全局 tempo 轨，复用已有版本快照
  与精确 tick/frame 映射。不得在应用层另存一份独立速度状态。
- 后续映射必须明确目标时间单位与所需 frame rate，不能把毫秒、音频采样和
  模型帧当作同一种坐标。现有内核速度检查要求首事件在 tick 0、速度为正、
  事件位置严格递增；应用层接入时复用该检查。
- 宿主试听倍率、播放游标和音频调度不属于工程编辑状态。速度改变后的 pin
  裁决继续遵循 NeumeCore 的底料与 transport 语义。

## Demo 后续切片

先通过应用 API 接通 split/merge、pin 挂载、检查和显式 repatch 的纵向场景，
再接单轨界面。多轨界面沿用现有工程快照和地址；速度编辑与播放映射作为独立
用例接入。当前未提供轨道删除、跨轨移动音符、播放或工程存盘接口。
