mod automation;
mod hero;

use crate::{DemoScene, Editor};
use automation::{CaptureRunner, PlayDriver};
use eframe::egui;

#[derive(Default)]
pub(crate) struct Recorder {
    capture: Option<CaptureRunner>,
    play: Option<PlayDriver>,
}

impl Recorder {
    pub(crate) fn from_args(args: &[String]) -> (Option<DemoScene>, Self) {
        let mut scene = automation::initial_scene_from_args(args);
        let capture = CaptureRunner::from_args(args);
        let play = PlayDriver::from_args(args);
        if scene.is_none() && play.is_some() {
            scene = Some(DemoScene::Studio);
        }
        let recorder = Self { capture, play };
        (scene, recorder)
    }

    pub(crate) fn is_capturing(&self) -> bool {
        self.capture.is_some()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.is_capturing() || self.play.is_some()
    }

    pub(crate) fn is_sequence(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(CaptureRunner::is_sequence)
    }

    pub(crate) fn drives_simulation(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(CaptureRunner::drives_simulation)
    }

    pub(crate) fn before_ui(editor: &mut Editor, ctx: &egui::Context) {
        if let Some(mut capture) = editor.recorder.capture.take() {
            capture.process_before_ui(ctx, editor);
            editor.recorder.capture = Some(capture);
        }
    }

    pub(crate) fn after_ui(editor: &mut Editor, ctx: &egui::Context) {
        if let Some(mut play) = editor.recorder.play.take() {
            play.process_update(ctx, editor);
            editor.recorder.play = Some(play);
        }
        if let Some(capture) = &mut editor.recorder.capture {
            capture.after_ui_rendered(ctx);
        }
    }

    pub(crate) fn raw_input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(play) = &mut self.play {
            play.raw_input_hook(ctx, input);
        } else if let Some(capture) = &mut self.capture {
            capture.inject_hero_input(ctx, input);
        }
    }
}
