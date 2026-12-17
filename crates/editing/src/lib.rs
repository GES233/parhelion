#![forbid(unsafe_code)]

//! 基于 Temporal 的编辑层宿主能力、Workspace 与操作归档。

pub mod editing;

pub use parhelion_history as history;
pub use parhelion_temporal::temporal;
