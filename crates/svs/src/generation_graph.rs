use crate::{
    editing::{command::execute_replay_default, track::TrackKind, workspace::WorkspaceError},
    history::{HistoryError, NodeId},
    pin_lifecycle::{GenerationGraphRef, SvsCommand, SvsExtras, SvsHistory, SvsWorkspace},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    History(HistoryError<WorkspaceError>),
    NotVocal(String),
}

pub fn read<'a>(workspace: &'a SvsWorkspace, track_id: &str) -> Result<&'a SvsExtras, Error> {
    let track = workspace
        .fetch_track(track_id)
        .map_err(|error| Error::History(HistoryError::ExecFailed(error)))?;
    if track.kind != TrackKind::Vocal {
        return Err(Error::NotVocal(track_id.to_owned()));
    }
    Ok(&track.extras)
}

pub fn set(
    history: &SvsHistory,
    expected: NodeId,
    track_id: &str,
    target: Option<GenerationGraphRef>,
) -> Result<SvsHistory, Error> {
    history.check_pin(Some(expected)).map_err(Error::History)?;
    let extras = read(&history.present, track_id)?;
    if extras.generation_graph == target {
        return Ok(history.clone());
    }
    let label = "SetGenerationGraph".to_owned();
    let command = SvsCommand::PutTrackExtras {
        track_id: track_id.to_owned(),
        extras: SvsExtras {
            generation_graph: target,
            ..extras.clone()
        },
        label: label.clone(),
    };
    history
        .run(
            execute_replay_default,
            &command,
            Some(expected),
            Some(label),
        )
        .map_err(Error::History)
}
