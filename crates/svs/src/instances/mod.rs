//! NeumeCore 的纯示例实例；可以依赖公共 Generic，不反向被 Generic 依赖。

pub mod body_model;
pub mod computation_examples;
pub mod duration_curve;
pub mod grid_anchor;
pub mod pitch_curve;
pub mod scalar_curve;
pub mod score_adapter;

pub use crate::pin_lifecycle::default_curve_channels;
