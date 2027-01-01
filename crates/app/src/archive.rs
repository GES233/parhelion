//! Pure persistence boundary. The host owns encoding and storage; restoration
//! consumes resolved records and never invokes phonology, digest or minting.
use crate::{AppError, SvsSession, execute_replay_default, map_history_error, map_workspace_error};
use parhelion::{
    history::HistorySnapshot,
    pin_lifecycle::{SvsCommand, SvsCurveSpec, SvsWorkspace},
};

pub type SessionArchive = HistorySnapshot<SvsWorkspace, SvsCommand>;

impl SvsSession {
    /// Export all retained branches, checkpoints, resolved records and cursor.
    /// History's existing retention window still applies.
    pub fn archive(&self) -> SessionArchive {
        self.history.to_snapshot()
    }

    /// Restore through the kernel's History contract, validating every branch
    /// and checking stored checkpoints against replay before publishing state.
    pub fn from_archive(archive: SessionArchive) -> Result<Self, AppError> {
        if archive
            .seq
            .checked_sub(archive.root_seq)
            .and_then(|n| n.checked_add(1))
            != Some(archive.nodes.len() as u64)
        {
            return Err(AppError::Rejected("invalid history window size".into()));
        }
        for (_, node) in &archive.nodes {
            if let Some(state) = &node.checkpoint {
                state.validate().map_err(map_workspace_error)?;
            }
        }
        let history = archive
            .restore(execute_replay_default)
            .map_err(map_history_error)?;
        for (id, node) in &history.nodes {
            let state = if let Some(parent) = node.parent {
                let before = history
                    .state_at(parent, execute_replay_default)
                    .map_err(map_history_error)?;
                let record = node
                    .record
                    .as_ref()
                    .ok_or_else(|| AppError::Rejected("missing history record".into()))?;
                let (state, resolved) =
                    execute_replay_default(&before, record).map_err(map_workspace_error)?;
                if &resolved != record
                    || node
                        .checkpoint
                        .as_ref()
                        .is_some_and(|saved| saved != &state)
                {
                    return Err(AppError::Rejected(format!(
                        "history record/checkpoint mismatch at {id}"
                    )));
                }
                state
            } else {
                node.checkpoint
                    .clone()
                    .ok_or_else(|| AppError::Rejected("missing root checkpoint".into()))?
            };
            state.validate().map_err(map_workspace_error)?;
        }
        let curve_channels = parhelion::pin_lifecycle::default_curve_channels();
        let channel_spec_signatures = crate::channel_spec_signatures_of(&curve_channels);
        Ok(Self {
            history,
            curve_channels,
            channel_spec_signatures,
        })
    }

    /// 以指定曲线通道注册表恢复存档（先按默认注册表校验历史，再安装自定义通道）。
    pub fn from_archive_with_channels(
        archive: SessionArchive,
        channels: Vec<SvsCurveSpec>,
    ) -> Result<Self, AppError> {
        let mut session = Self::from_archive(archive)?;
        session.set_curve_channels(channels)?;
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HistoryPin, NewNote, NoteContent};

    fn branched() -> SvsSession {
        let mut archive = SvsSession::new("archive", "lead", 480).unwrap().archive();
        archive.checkpoint_interval = 2;
        let mut session = SvsSession::from_archive(archive).unwrap();
        session
            .insert_note(session.history_pin(), "lead", NewNote::new("n", 0, 480, 60))
            .unwrap();
        let branch = session.history_pin();
        session
            .update_note(branch, "lead", "n", NoteContent::new(62))
            .unwrap();
        session.jump_to(session.history_pin(), branch).unwrap();
        session
            .update_note(branch, "lead", "n", NoteContent::new(65))
            .unwrap();
        session
            .jump_to(session.history_pin(), HistoryPin::new(0))
            .unwrap();
        session
    }

    #[test]
    fn archive_restores_branches_checkpoints_and_numeric_cursor_sweep() {
        let original = branched();
        let mut restored = SvsSession::from_archive(original.archive()).unwrap();
        assert_eq!(restored, original);
        let mut expected = original;
        for _ in 0..3 {
            expected.redo(expected.history_pin()).unwrap();
            restored.redo(restored.history_pin()).unwrap();
            assert_eq!(restored, expected);
        }
        restored
            .update_note(restored.history_pin(), "lead", "n", NoteContent::new(67))
            .unwrap();
        expected
            .update_note(expected.history_pin(), "lead", "n", NoteContent::new(67))
            .unwrap();
        assert_eq!(restored, expected);
    }

    #[test]
    fn archive_rejects_corrupt_noncurrent_branch_and_checkpoint() {
        let original = branched();
        let mut archive = original.archive();
        archive.nodes[3].1.record = Some(SvsCommand::RemoveTrack {
            track_id: "missing".into(),
            label: "bad".into(),
        });
        assert!(SvsSession::from_archive(archive).is_err());
        let mut archive = original.archive();
        archive.nodes[2]
            .1
            .checkpoint
            .as_mut()
            .unwrap()
            .next_patch_seq += 1;
        assert!(SvsSession::from_archive(archive).is_err());
        let mut archive = original.archive();
        archive.nodes[1].1.parent = Some(1);
        assert!(SvsSession::from_archive(archive).is_err());
        let mut archive = original.archive();
        archive.seq = u64::MAX;
        assert!(SvsSession::from_archive(archive).is_err());
    }

    #[test]
    fn archive_preserves_existing_retention_window() {
        let mut archive = SvsSession::new("archive", "lead", 480).unwrap().archive();
        archive.max_edges = 2;
        let mut session = SvsSession::from_archive(archive).unwrap();
        for tempo in [100_000, 110_000, 120_000, 130_000, 140_000] {
            session
                .set_tempo_milli_bpm(session.history_pin(), tempo)
                .unwrap();
        }
        assert!(session.root_pin().value() > 0);
        assert_eq!(
            SvsSession::from_archive(session.archive()).unwrap(),
            session
        );
    }
}
