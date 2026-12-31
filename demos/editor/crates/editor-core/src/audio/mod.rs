//! 声乐合成、播放、混音以及曲线与音素桥接。

pub mod curve;
pub mod mix;
pub mod phonetics;
pub mod synth;

// 混音模块沿用 `crate::audio::*` 的入口，调用方无需关心文件改名。
pub use mix::*;
