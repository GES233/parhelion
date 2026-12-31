//! 桌面界面层：主题与图标、顶栏/侧栏、钢琴卷帘、检查器与预览组件。

pub(crate) mod chrome;
pub(crate) mod curve_channels;
#[cfg(feature = "demo-harness")]
mod demo_sidebar;
pub(crate) mod icons;
pub(crate) mod inspector;
pub(crate) mod midi_preview;
pub(crate) mod note_strip;
pub(crate) mod roll;
pub(crate) mod sidebar;
pub(crate) mod theme;
pub(crate) mod timeline_editor;
