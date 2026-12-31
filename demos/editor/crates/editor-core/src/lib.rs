#![forbid(unsafe_code)]

//! Parhelion Studio 核心管线、声学引擎适配、音频合成与工程持久化（零 GUI 依赖）。

pub mod adapter;
pub mod audio;
pub mod pipeline;
pub mod pitch_support;
pub mod project;
pub mod tempo;

pub use audio::{curve, phonetics, synth};
pub use project::midi;
pub use tempo::RenderTempoMap;
