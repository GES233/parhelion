//! 编辑器状态、会话控制与操作编排。
//!
//! 界面层通过 `impl Editor` 使用这里的状态与操作结果；绘制细节留在 `ui`。

pub(crate) mod actions;
pub(crate) mod command;
pub(crate) mod controller;
pub(crate) mod curve_channels;
pub(crate) mod files;
pub(crate) mod playback;
pub(crate) mod projections;
pub(crate) mod scenes;
#[cfg(any(test, feature = "demo-harness"))]
pub(crate) mod seam_demo;
pub(crate) mod seam_form;
pub(crate) mod selection;
pub(crate) mod state;

#[cfg(test)]
mod g5_7_tests;
#[cfg(test)]
mod project_switch_tests;
#[cfg(test)]
mod seam_binding_tests;
#[cfg(test)]
mod seam_delivery_tests;
#[cfg(test)]
mod seam_form_tests;
#[cfg(test)]
mod seam_source_tests;
