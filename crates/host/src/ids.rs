//! HC-02：确定性的 patch ID 铸造。

use std::fmt;

/// 带 workspace 身份的 patch ID 铸造器。
///
/// 同一 `(workspace_id, seq, idx)` 永远得到同一 ID；长度前缀让 workspace ID
/// 内含分隔符时也不会与别的 workspace 混淆。`seq`/`idx` 必须来自内核的
/// `next_patch_seq` 与批内下标，已用或已删除 ID 的冲突仍由 `Track` 墓碑检查。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceScopedMinter {
    workspace_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MinterError {
    EmptyWorkspaceId,
}

impl fmt::Display for MinterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyWorkspaceId => formatter.write_str("workspace ID must not be empty"),
        }
    }
}

impl std::error::Error for MinterError {}

impl WorkspaceScopedMinter {
    pub fn new(workspace_id: impl Into<String>) -> Result<Self, MinterError> {
        let workspace_id = workspace_id.into();
        if workspace_id.is_empty() {
            Err(MinterError::EmptyWorkspaceId)
        } else {
            Ok(Self { workspace_id })
        }
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    /// 纯函数；`seq` 与 `idx` 的十进制文本不会与 workspace ID 的边界混淆。
    pub fn mint(&self, seq: u64, idx: u64) -> String {
        format!(
            "parhelion.patch.v1:{}:{}:{seq}:{idx}",
            self.workspace_id.len(),
            self.workspace_id,
        )
    }

    /// 产出可交给 `execute_replay` 的 `'static` 闭包；重放时不会重新抽取 ID。
    pub fn into_minter(self) -> impl Fn(u64, u64) -> String + Clone + 'static {
        move |seq, idx| self.mint(seq, idx)
    }

    /// 借用版本，便于直接传给 `Command::execute` 或 `Workspace::attach_patches`。
    pub fn minter(&self) -> impl Fn(u64, u64) -> String + Clone + '_ {
        let this = self.clone();
        move |seq, idx| this.mint(seq, idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_is_deterministic_and_scoped_by_all_inputs() {
        let left = WorkspaceScopedMinter::new("workspace-a").unwrap();
        let right = WorkspaceScopedMinter::new("workspace-b").unwrap();
        assert_eq!(left.mint(0, 0), left.mint(0, 0));
        assert_eq!(left.mint(0, 0), "parhelion.patch.v1:11:workspace-a:0:0");
        assert_ne!(left.mint(0, 0), left.mint(1, 0));
        assert_ne!(left.mint(0, 0), left.mint(0, 1));
        assert_ne!(left.mint(0, 0), right.mint(0, 0));
        assert_ne!(left.mint(1, 2), right.mint(1, 2));
    }

    #[test]
    fn workspace_boundary_cannot_be_forged_by_a_delimiter_in_the_id() {
        let tricky = WorkspaceScopedMinter::new("a:1").unwrap();
        let plain = WorkspaceScopedMinter::new("a").unwrap();
        assert_ne!(tricky.mint(1, 2), plain.mint(1, 2));
        assert_ne!(tricky.mint(2, 3), plain.mint(1, 2));
        assert_ne!(
            WorkspaceScopedMinter::new("ab").unwrap().mint(0, 0),
            WorkspaceScopedMinter::new("a").unwrap().mint(0, 0)
        );
        assert_ne!(tricky.mint(u64::MAX, 0), tricky.mint(u64::MAX - 1, 0));
    }

    #[test]
    fn utf8_lengths_are_bytes_and_empty_workspace_is_rejected() {
        let unicode = WorkspaceScopedMinter::new("声").unwrap();
        assert_eq!(unicode.mint(2, 7), "parhelion.patch.v1:3:声:2:7");
        assert_eq!(unicode.clone().minter()(2, 7), unicode.mint(2, 7));
        let observer = unicode.clone().into_minter();
        assert_eq!(observer(2, 7), unicode.mint(2, 7));
        assert_eq!(observer.clone()(2, 7), unicode.mint(2, 7));
        assert_eq!(
            WorkspaceScopedMinter::new(String::new()),
            Err(MinterError::EmptyWorkspaceId)
        );
    }
}
