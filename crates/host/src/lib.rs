#![forbid(unsafe_code)]

//! 生产宿主的纯参考适配。
//!
//! 宿主 crate 依赖内核，反向不成立。这里先提供不涉及 IO、时钟或运行时的
//! 契约实现：稳定摘要（HC-03）与带 workspace 身份的 patch ID 铸造（HC-02）。

pub mod digest;
pub mod ids;

pub use digest::{output_base_digest, pin_base_digest, tagged_sha256};
pub use ids::{MinterError, WorkspaceScopedMinter};
