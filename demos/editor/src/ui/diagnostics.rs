//! 供后台交互回放 ack 使用的只读 UI 几何与状态投影。

use crate::*;

fn pin_status_str(status: parhelion_app::PinStatus) -> &'static str {
    match status {
        parhelion_app::PinStatus::Effective => "Effective",
        parhelion_app::PinStatus::NeedsReview => "NeedsReview",
        parhelion_app::PinStatus::Inapplicable => "Inapplicable",
        parhelion_app::PinStatus::Paused => "Paused",
    }
}

fn pin_model_json(pin: &parhelion_app::PinView) -> Option<serde_json::Value> {
    let (kind, duration) = match pin.kind {
        parhelion_app::PinKind::PitchOffset
            if pin.channel == parhelion::pin_lifecycle::pin_channel::PITCH_OFFSET =>
        {
            ("pitch_offset", serde_json::Value::Null)
        }
        parhelion_app::PinKind::ScorePitch => ("score_pitch", serde_json::Value::Null),
        parhelion_app::PinKind::Duration => {
            let seg = pin.durations.first()?;
            (
                "duration",
                serde_json::json!([seg.index, seg.duration_tick]),
            )
        }
        _ => return None,
    };
    Some(serde_json::json!({
        "note_id": pin.note_id,
        "kind": kind,
        "channel": pin.channel,
        "status": pin_status_str(pin.status),
        "points": pin
            .points
            .iter()
            .map(|p| serde_json::json!([p.offset_tick, crate::pitch_support::local_milli(p)]))
            .collect::<Vec<_>>(),
        "duration": duration,
        "segment_unit": pin.durations.first().map(|s| s.unit.clone()),
        "segment_member": pin.durations.first().map(|s| s.member),
        "base_digest": pin.base_digest,
    }))
}

fn session_model_json(
    session: &parhelion_app::SvsSession,
    host: &parhelion_app::PinHost<'_>,
) -> serde_json::Value {
    let snapshot = session.snapshot();
    let tracks: Vec<serde_json::Value> = snapshot
        .tracks
        .iter()
        .map(|track| {
            let notes: Vec<serde_json::Value> = track
                .notes
                .iter()
                .map(|n| {
                    serde_json::json!({
                        "id": n.id,
                        "start_tick": n.start_tick,
                        "end_tick": n.end_tick,
                        "pitch": crate::pitch_support::midi_key(&n.content.pitch),
                        "lyric": n.content.lyric,
                        "explicit_phonemes": n.content.explicit_phonemes,
                        "melisma_flag": n.content.melisma_flag,
                    })
                })
                .collect();
            let pins: Vec<serde_json::Value> = session
                .inspect_pins(&track.id, host)
                .map(|report| report.pins.iter().filter_map(pin_model_json).collect())
                .unwrap_or_default();
            serde_json::json!({
                "id": track.id,
                "name": track.name,
                "generation_graph": track.generation_graph.map(|r| (r.graph_id, r.revision)),
                "seam": track.seam.is_some(),
                "notes": notes,
                "pins": pins,
            })
        })
        .collect();
    serde_json::json!({ "tracks": tracks })
}

impl Editor {
    /// 供后台交互回放 ack 使用的只读 UI 几何与状态投影（不进入生产语义路径）。
    pub fn debug_ui_state(&self, ctx: &egui::Context) -> serde_json::Value {
        let screen = ctx.screen_rect();
        let is_seq = self.is_sequence_capture();
        let area = crate::ui::chrome::compute_chrome_layout(screen, is_seq).center;
        let layout = crate::roll::compute_workspace_layout(
            area,
            self.panels.show_bottom(),
            self.view.lane_height,
        );
        let top = layout.roll_rect.top();
        let roll_bottom = layout.roll_rect.bottom();
        let row_h = layout.row_h;
        let geom_left = layout.roll_rect.left() + KEY_GUTTER;
        let geom_right = layout.roll_rect.right();
        let geom = TimelineGeom::new(
            geom_left,
            geom_right,
            self.view.view_start_tick,
            self.view.px_per_beat,
        );

        let snap = self.display_snapshot();
        let notes: Vec<serde_json::Value> = snap
            .track(&self.editing.track)
            .map(|t| {
                t.notes
                    .iter()
                    .map(|n| {
                        let r = crate::roll::note_rect(n, &geom, top, self.top_pitch_f(), row_h);
                        serde_json::json!({
                            "id": n.id,
                            "rect": [r.min.x, r.min.y, r.max.x, r.max.y],
                            "start_tick": n.start_tick,
                            "end_tick": n.end_tick,
                            "pitch": crate::pitch_support::midi_key(&n.content.pitch),
                            "lyric": n.content.lyric,
                            "melisma": n.content.melisma_flag,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let check = self.view_check_report();
        let host = self.pin_host();
        // JSON v6 存完整历史图而非平铺 tracks；测试桥用生产 load_project 从磁盘文件
        // 解码后投影成模型视图，供交互回放断言已落盘内容而非内存快照。
        let (saved_model, saved_model_error) = match crate::project::load_project(
            std::path::Path::new(&self.files.project_path),
            &host,
        ) {
            Ok(loaded) => (Some(session_model_json(&loaded.session, &host)), None),
            Err(error) => (None, Some(error)),
        };
        let seam_track = snap.track(&self.editing.track);
        let committed_ts = seam_track.and_then(|t| t.seam.as_ref());
        let seam_spec = seam_track.and_then(|track| {
            crate::app::controller::graphs::resolve_seam_spec_in(
                &self.controller.track_graphs,
                &track.id,
                track.generation_graph,
            )
            .cloned()
        });
        let graph_seam_json = seam_spec
            .as_ref()
            .map(|spec| serde_json::json!({ "id": &spec.id, "version": spec.version }));
        let (compatibility_count, delivery) = match (committed_ts, &seam_spec) {
            (Some(ts), Some(spec)) => {
                let issues = parhelion::seam::check_compatibility(ts, &spec.to_kernel());
                let projection = crate::adapter::project_seam_delivery(ts, spec, &check);
                let mut map = std::collections::BTreeMap::new();
                for (channel, status) in &projection.channels {
                    let label = match status {
                        crate::adapter::SeamChannelDelivery::Delivered => "Delivered",
                        crate::adapter::SeamChannelDelivery::NoDeliveryTarget => "NoDeliveryTarget",
                        crate::adapter::SeamChannelDelivery::Incompatible => "Incompatible",
                    };
                    map.insert(channel.clone(), label);
                }
                (issues.len(), map)
            }
            _ => (0, std::collections::BTreeMap::new()),
        };
        let committed_json = committed_ts.map(|s| {
            serde_json::json!({
                "schema_id": &s.schema_id,
                "schema_version": s.schema_version,
                "channels": s.channels.iter().map(|c| serde_json::json!({
                    "id": &c.id,
                    "value_schema": &c.value_schema,
                })).collect::<Vec<_>>(),
                "routes": &s.routes,
            })
        });
        let draft = &self.panels.seam;
        let draft_stale =
            draft.user_edited && draft.opened_pin != self.controller.session.history_pin();
        let draft_json = serde_json::json!({
            "initialized": draft.initialized,
            "opened_pin": draft.opened_pin.value(),
            "user_edited": draft.user_edited,
            "stale": draft_stale,
            "target_graph": draft.target_graph.map(|r| (r.graph_id, r.revision)),
            "schema_id": &draft.seam.schema_id,
            "schema_version": draft.seam.schema_version,
            "routes": &draft.seam.routes,
        });
        let seam_json = serde_json::json!({
            "track_id": &self.editing.track,
            "committed": committed_json,
            "target_graph_ref": draft.target_graph.map(|r| (r.graph_id, r.revision)),
            "graph_seam": graph_seam_json,
            "compatibility_issue_count": compatibility_count,
            "delivery": delivery,
            "draft": draft_json,
            "form_buttons_visible": self.ui_hit_rects.contains_key("seam_apply_bind"),
        });

        let mut out = serde_json::json!({
            "project_path": self.files.project_path,
            "model": session_model_json(&self.controller.session, &host),
            "saved_model": saved_model,
            "saved_model_error": saved_model_error,
            "pointer_pos": ctx.input(|i| i.pointer.interact_pos().or_else(|| i.pointer.hover_pos())).map(|p| [p.x, p.y]),
            "pointer_down": ctx.input(|i| i.pointer.primary_down()),
            "logical_w": screen.width(),
            "logical_h": screen.height(),
            "geom_left": geom_left,
            "geom_right": geom_right,
            "roll_top": top,
            "roll_bottom": roll_bottom,
            "roll_rect": [layout.roll_rect.min.x, layout.roll_rect.min.y, layout.roll_rect.max.x, layout.roll_rect.max.y],
            "row_h": row_h,
            "view_start_tick": geom.view_start_tick,
            "px_per_tick": geom.px_per_tick,
            "top_pitch_f": self.top_pitch_f(),
            "token_timings": self.cache.token_timing_map,
            "bottom_lane": match &self.panels.bottom_lane {
                BottomLane::PitchOffset => "PitchOffset".to_owned(),
                BottomLane::Duration => "Duration".to_owned(),
                BottomLane::Hidden => "Hidden".to_owned(),
                BottomLane::Custom(channel) => format!("custom:{channel}"),
            },
            "phoneme_ipa_mode": self.panels.phoneme_ipa_mode,
            "ui_rects": self.ui_hit_rects.iter().map(|(k, r)| (k.clone(), [r.min.x, r.min.y, r.max.x, r.max.y])).collect::<std::collections::BTreeMap<_, _>>(),
            "notes": notes,
            "selected": self.editing.selected,
            "tool": format!("{:?}", self.panels.tool),
            "inspector_tab": format!("{:?}", self.panels.inspector_tab),
            "history_open": self.panels.history_open,
            "displayed_pin": self.displayed_pin.value(),
            "preview_active": self.preview_node.is_some(),
            "pending_gesture": self.editing.pending_gesture.is_some(),
            "inline_open": self.editing.inline_lyric.is_some(),
            "ime_composing": self.editing.ime_composing,
            "modal_open": self.files.file_modal.is_some(),
            "track_passed": check.track_passed,
            "pins_effective": check.effective_count(),
            "pins_total": check.pins.len(),
            "kernel_probe_issues": check.kernel_probe_issues,
            "status": self.feedback.status,
            "can_undo": self.controller.session.snapshot().can_undo,
            "can_redo": self.controller.session.snapshot().can_redo,
            "player_state": format!("{:?}", self.playback.player.state()),
            "has_rendered_audio": self.playback.player.has_rendered_audio(),
        });
        if let Some(obj) = out.as_object_mut() {
            obj.insert("seam".to_owned(), seam_json);
            obj.insert("bpm_milli".to_owned(), self.project_bpm_milli().into());
            obj.insert(
                "solo_tracks".to_owned(),
                self.playback
                    .solo_tracks
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .into(),
            );
        }
        out
    }
}
