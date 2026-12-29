//! 声乐合成、播放、混音以及曲线与音素桥接。

pub(crate) mod curve;
pub(crate) mod mix;
pub(crate) mod phonetics;
pub(crate) mod synth;

// 混音模块沿用 `crate::audio::*` 的入口，调用方无需关心文件改名。
pub(crate) use mix::*;
