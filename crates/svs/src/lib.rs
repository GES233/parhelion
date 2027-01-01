#![forbid(unsafe_code)]

//! Parhelion 的 SVS 领域层：Pin、Output、Gestures、Windowing 与 Instances。

pub mod edit;
pub mod generation_graph;
pub mod gestures;
pub mod instances;
pub mod intervention;
pub mod output;
pub mod phonology;
pub mod pin;
pub mod pin_lifecycle;
pub mod pin_transfer;
pub mod pitch;
pub mod runtime_spec;
pub mod score;
pub mod seam;
pub mod windowing;

pub use parhelion_editing::editing;
pub use parhelion_generic::{generic, pin_binding};
pub use parhelion_history as history;
pub use parhelion_temporal::temporal;
