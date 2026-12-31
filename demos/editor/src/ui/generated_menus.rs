use crate::*;
use project::generated::Fact;

impl Editor {
    pub(crate) fn execution_dependencies_menu(&mut self, ui: &mut egui::Ui) {
        use crate::adapter::{dependencies, graph::Edit};
        let snapshot = self.display_snapshot();
        let Some(track) = snapshot.track(&self.editing.track) else {
            return;
        };
        let graph = match self.controller.graph_for(track) {
            Ok(Some(graph)) => graph,
            Ok(None) => match self.controller.default_graph_for_track(&track.id) {
                Ok(graph) => graph,
                Err(error) => {
                    ui.label(error);
                    return;
                }
            },
            Err(error) => {
                ui.label(error);
                return;
            }
        };
        ui.label("当前轨道 · 依赖检查不运行合成");
        let mut replacement = None;
        for node in &graph.spec().stages {
            let installed = dependencies::select_installed(node);
            let matches = installed
                .as_ref()
                .is_ok_and(|next| next.dependency == node.dependency);
            ui.collapsing(
                format!(
                    "{} · {}",
                    node.label,
                    if matches { "匹配" } else { "不可执行" }
                ),
                |ui| {
                    ui.label(format!("实现：{}", node.kind));
                    ui.label(format!("工程要求：{:?}", node.dependency));
                    match &installed {
                        Ok(next) => {
                            ui.label(format!("已安装：{:?}", next.dependency));
                            if ui
                                .add_enabled(
                                    !matches && self.preview_node.is_none(),
                                    egui::Button::new("此节点改用已安装版本（可撤销）"),
                                )
                                .clicked()
                            {
                                replacement = Some(next.clone());
                            }
                        }
                        Err(error) => {
                            ui.label(error);
                        }
                    }
                },
            );
        }
        if let Some(node) = replacement {
            let result = self.controller.edit_graph(
                snapshot.history_pin,
                &track.id,
                vec![Edit::Replace(node)],
            );
            self.report_edit(result, "已记录依赖更换；原分支与手调签名保留");
        }
        ui.separator();
        if ui
            .add_enabled(
                self.preview_node.is_none(),
                egui::Button::new("当前轨道改用已安装 Chimera 默认图（可撤销）"),
            )
            .clicked()
        {
            match self.controller.adapter_for_track(&track.id) {
                Ok(adapter) => {
                    let template = adapter.dag_spec();
                    let result = self.controller.replace_template(
                        snapshot.history_pin,
                        &track.id,
                        &template,
                    );
                    self.report_edit(result, "已记录模板更换；原分支仍可重访");
                }
                Err(error) => self.flash(error, StatusKind::Error),
            }
        }
    }

    pub(crate) fn generated_archive_menu(&mut self, ui: &mut egui::Ui) {
        self.synchronize_render_context();
        ui.set_min_width(330.0);
        ui.label("选择保留最近一次成功渲染的产物，随工程保存。");
        let mut chosen = None;
        for (index, candidate) in self.playback.player.generated().iter().enumerate() {
            let pin = candidate
                .source
                .history_pin
                .map_or("独立输入".into(), |p| format!("历史 {p}"));
            if ui
                .button(format!(
                    "归档 · {} · {} · {pin}",
                    candidate.source.track_id,
                    candidate.fact.label()
                ))
                .clicked()
            {
                chosen = Some(index);
            }
        }
        if let Some(index) = chosen {
            let candidate = self.playback.player.generated()[index].clone();
            match self.files.generated.retain(&[candidate]) {
                Ok(changed) => {
                    self.files.generated_dirty |= changed;
                    self.flash(
                        if changed {
                            "生成产物已归档，保存工程后可离线重访"
                        } else {
                            "该产物及来源已归档"
                        },
                        StatusKind::Good,
                    );
                }
                Err(error) => self.flash(error, StatusKind::Error),
            }
        }
        if self.playback.player.generated().is_empty() {
            ui.label("暂无可归档的渲染结果");
        }
        ui.separator();
        ui.label("已归档 · 不随缓存清空");
        let mut play = None;
        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_height(420.0)
            .show(ui, |ui| {
                for (id, record, fact) in self.files.generated.entries() {
                    ui.push_id(id, |ui| {
                        let pin = record
                            .source
                            .history_pin
                            .map_or("独立输入".into(), |p| format!("历史 {p}"));
                        ui.collapsing(
                            format!("{} · {} · {pin}", record.source.track_id, fact.label()),
                            |ui| {
                                ui.label(format!(
                                    "{} / {} · {}",
                                    record.stage, record.port, record.implementation_version
                                ));
                                if let Some((graph, revision)) = record.source.graph_ref {
                                    ui.label(format!("图 {graph} · 版本 {revision}"));
                                }
                                match fact {
                                    Fact::Phones { note_ids, phrases } => {
                                        for (note, tokens) in
                                            note_ids.iter().zip(phrases.iter().flatten())
                                        {
                                            ui.label(format!("{note}：{}", tokens.join(" ")));
                                        }
                                    }
                                    Fact::BasePitch {
                                        segments: Some(segments),
                                        ..
                                    } => draw_archived_pitch(ui, segments),
                                    Fact::BasePitch { segments: None, .. } => {
                                        ui.label("此版本使用原生手势音高，未产生采样基底曲线。");
                                    }
                                    Fact::Timing { notes } => {
                                        for (note, timings) in notes {
                                            for timing in timings {
                                                ui.label(format!(
                                                    "{note} / {}：{:.2}–{:.2} tick",
                                                    timing.index, timing.t0_tick, timing.t1_tick
                                                ));
                                            }
                                        }
                                    }
                                    Fact::Audio {
                                        sample_rate,
                                        samples,
                                    } => {
                                        ui.label(format!(
                                            "{sample_rate} Hz · 单轨 · {:.2} 秒",
                                            samples.len() as f64 / *sample_rate as f64
                                        ));
                                        if ui.button("播放归档音频").clicked() {
                                            play = Some((
                                                id.to_owned(),
                                                record.source.input["start_tick"]
                                                    .as_u64()
                                                    .unwrap_or(0),
                                            ));
                                        }
                                    }
                                }
                                ui.collapsing("记录的输入", |ui| {
                                    ui.code(
                                        serde_json::to_string_pretty(&record.source.input)
                                            .unwrap_or_default(),
                                    );
                                });
                                if ui.button("从归档移除").clicked() {
                                    remove = Some(id.to_owned());
                                }
                            },
                        );
                    });
                }
            });
        if let Some((id, tick)) = play {
            let fact = self
                .files
                .generated
                .entries()
                .find(|(key, _, _)| *key == id)
                .map(|(_, _, fact)| fact.clone());
            if let Some(fact) = fact {
                match self.playback.player.play_archived(&fact, tick) {
                    Ok(()) => {
                        self.playback.was_playing = false;
                        self.flash("播放归档原音频 · 未重新合成", StatusKind::Good);
                    }
                    Err(error) => self.flash(error, StatusKind::Error),
                }
            }
        }
        if let Some(id) = remove {
            self.files.generated_dirty |= self.files.generated.remove(&id);
        }
    }
}

fn draw_archived_pitch(ui: &mut egui::Ui, segments: &[Vec<(f64, f64)>]) {
    let points = segments.iter().flatten().collect::<Vec<_>>();
    if points.is_empty() {
        ui.label("空音高曲线");
        return;
    }
    let t0 = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let t1 = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let low = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let high = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    ui.label(format!("{t0:.2}–{t1:.2} 秒 · {low:.1}–{high:.1} Hz"));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(310.0, 100.0), egui::Sense::hover());
    for segment in segments {
        let line = segment
            .iter()
            .map(|(t, hz)| {
                egui::pos2(
                    rect.left() + ((*t - t0) / (t1 - t0).max(0.001)) as f32 * rect.width(),
                    rect.bottom() - ((*hz - low) / (high - low).max(1.0)) as f32 * rect.height(),
                )
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(line, egui::Stroke::new(1.5, SKY)));
    }
}
