#![forbid(unsafe_code)]

//! Parhelion 的门面：按原有模块路径重导出分层内核 crate。
//!
//! 精确值与 Transport 在 `parhelion-temporal`，泛型 History 在
//! `parhelion-history`，Generic 协议在 `parhelion-generic`，编辑层在
//! `parhelion-editing`，SVS 领域层在 `parhelion-svs`。

pub use parhelion_editing::editing;
pub use parhelion_generic::{generic, pin_binding};
pub use parhelion_history as history;
pub use parhelion_svs::{
    edit, generation_graph, gestures, instances, intervention, output, phonology, pin,
    pin_lifecycle, pin_transfer, pitch, runtime_spec, score, seam, windowing,
};
pub use parhelion_temporal::temporal;
