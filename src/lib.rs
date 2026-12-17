#![forbid(unsafe_code)]

//! Parhelion 是 Neume 编辑范式的 Rust 实现。
//!
//! 当前 crate 只固定纯编辑内核的模块边界；不包含渲染节点图、
//! 具体合成运行时、音频处理或 UI。

pub mod edit;
pub mod editing;
pub mod generic;
pub mod gestures;
pub mod history;
pub mod instances;
pub mod intervention;
pub mod output;
pub mod phonology;
pub mod pin;
pub mod pin_binding;
pub mod pin_lifecycle;
pub mod pin_transfer;
pub mod runtime_spec;
pub mod score;
pub mod temporal;
pub mod windowing;
