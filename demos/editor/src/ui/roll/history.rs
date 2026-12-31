use super::*;
use crate::note_strip::{NoteStrip, StripBar, StripNote, TickSpan};
use graph_canvas_core::ForestLayout;
use parhelion_app::{HistoryNodeView, HistoryPin, SvsSession};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct HistoryTree {
    nodes: Vec<HistoryNodeView>,
    layout: Option<ForestLayout>,
    thumbnails: HashMap<HistoryPin, Vec<StripBar>>,
    offset: Vec2,
    focused: Option<HistoryPin>,
}

impl HistoryTree {
    pub(crate) fn sync(&mut self, session: &SvsSession) {
        if self.nodes.first().map(|node| node.pin) == Some(session.root_pin())
            && self.nodes.last().map(|node| node.pin) == Some(session.tip_pin())
        {
            return;
        }
        self.nodes = session.history_nodes();
        self.nodes.sort_unstable_by_key(|node| node.pin);
        self.layout = None;
        self.focus_current();
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn node(&self, pin: u64) -> Option<&HistoryNodeView> {
        self.index(HistoryPin::new(pin))
            .map(|index| &self.nodes[index])
    }

    fn index(&self, pin: HistoryPin) -> Option<usize> {
        self.nodes.binary_search_by_key(&pin, |node| node.pin).ok()
    }

    pub(crate) fn focus_current(&mut self) {
        self.focused = None;
    }

    fn ensure_layout(&mut self) -> Result<(), HistoryPin> {
        if self.layout.is_none() {
            let parents = self
                .nodes
                .iter()
                .map(|node| {
                    node.parent
                        .map(|pin| self.index(pin).ok_or(pin))
                        .transpose()
                })
                .collect::<Result<Vec<_>, _>>()?;
            self.layout =
                Some(ForestLayout::build(&parents).map_err(|index| self.nodes[index].pin)?);
        }
        Ok(())
    }
}

fn thumbnail(snap: &SessionSnapshot, size: Vec2) -> Vec<StripBar> {
    let mut notes = Vec::new();
    for (index, track) in snap.tracks.iter().enumerate() {
        for note in &track.notes {
            let color = if track.id != "lead" {
                crate::track_accent(index).gamma_multiply(0.55)
            } else if note.content.melisma_flag {
                Color32::from_rgb(122, 198, 212)
            } else {
                NOTE_BORDER
            };
            notes.push(StripNote::new(
                note.start_tick,
                note.end_tick,
                crate::pitch_support::midi_key(&note.content.pitch),
                color,
            ));
        }
    }
    TickSpan::covering(&notes)
        .map_or_else(Vec::new, |span| NoteStrip::new(&notes, span).layout(size))
}

impl Editor {
    pub(super) fn draw_history_tree(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        _ctx: &egui::Context,
    ) {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, cr(6.0), Color32::from_rgb(24, 30, 43));
        painter.rect_stroke(
            rect,
            cr(6.0),
            Stroke::new(1.2, ELEVATED_BORDER),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right(), (rect.top() + 28.0).min(rect.bottom())),
        );
        painter.rect_filled(header, 0.0, Color32::from_rgb(32, 39, 56));
        painter.line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let tree = &mut self.cache.history;
        let session = &self.controller.session;
        tree.sync(session);
        painter.text(
            Pos2::new(header.left() + 12.0, header.center().y),
            Align2::LEFT_CENTER,
            format!("历史分支 · {} 个版本", tree.len()),
            semi_font(11.5),
            TEXT_PRIMARY,
        );
        painter.text(
            Pos2::new(header.right() - 92.0, header.center().y),
            Align2::RIGHT_CENTER,
            "拖动画布 · 点击预览 · Esc 返回",
            sans_font(10.5),
            TEXT_MUTED,
        );

        let viewport = Rect::from_min_max(header.left_bottom(), rect.right_bottom());
        if viewport.height() < 40.0 {
            return;
        }
        let focus = Rect::from_center_size(
            Pos2::new(header.right() - 45.0, header.center().y),
            Vec2::new(74.0, 22.0),
        );
        let locate = ui.interact(focus, ui.id().with("locate_history"), Sense::click());
        painter.rect_filled(
            focus,
            cr(4.0),
            if locate.hovered() {
                ELEVATED_BORDER
            } else {
                PANEL_BG
            },
        );
        text_center(&painter, focus, "定位当前", sans_font(11.0), HUMAN_GOLD);
        if locate.clicked() {
            tree.focus_current();
        }
        if let Err(pin) = tree.ensure_layout() {
            text_center(
                &painter,
                viewport,
                &format!("历史关系无效：#{pin}"),
                sans_font(12.0),
                CORAL,
            );
            return;
        }
        let cursor_pin = session.history_pin();
        let Some(cursor) = tree.index(cursor_pin) else {
            return;
        };
        let layout = tree.layout.as_ref().unwrap();
        let (width, height) = layout.size();
        let step = Vec2::new(126.0, 82.0);
        let size = Vec2::new(width as f32 * step.x, height as f32 * step.y);
        let limit = (size - viewport.size()).max(Vec2::ZERO);
        let pan = ui.interact(viewport, ui.id().with("history_pan"), Sense::drag());
        if tree.focused != Some(cursor_pin) {
            let cell = layout.cell(cursor);
            tree.offset = Vec2::new(
                (cell.column as f32 + 0.5) * step.x,
                (cell.row as f32 + 0.5) * step.y,
            ) - viewport.size() * 0.5;
            tree.focused = Some(cursor_pin);
        } else if pan.dragged() {
            tree.offset -= pan.drag_delta();
        } else if pan.contains_pointer() {
            let delta = ui.input(|input| input.smooth_scroll_delta);
            tree.offset -= if limit.y == 0.0 {
                Vec2::new(delta.x + delta.y, 0.0)
            } else {
                delta
            };
        }
        tree.offset = tree.offset.clamp(Vec2::ZERO, limit);
        let origin = viewport.min - tree.offset
            + Vec2::new(0.0, (viewport.height() - size.y).max(0.0) * 0.5);
        let columns = (tree.offset.x / step.x) as usize
            ..(((tree.offset.x + viewport.width()) / step.x).ceil() as usize).min(width);
        let rows = (tree.offset.y / step.y) as usize
            ..(((tree.offset.y + viewport.height()) / step.y).ceil() as usize).min(height);
        let painter = painter.with_clip_rect(viewport);
        let wire = Stroke::new(1.5, SKY.gamma_multiply(0.75));
        let center_y = |row: usize| origin.y + (row as f32 + 0.5) * step.y;
        for column in columns.clone() {
            let fork_x = origin.x + (column + 1) as f32 * step.x;
            for &(top, bottom) in layout.forks(column, rows.clone()) {
                painter.line_segment(
                    [
                        Pos2::new(fork_x, center_y(top)),
                        Pos2::new(fork_x, center_y(bottom)),
                    ],
                    wire,
                );
                painter.circle_filled(Pos2::new(fork_x, center_y(top)), 2.7, SKY);
            }
        }
        let mut requested = None;
        tree.thumbnails.retain(|pin, _| {
            tree.nodes
                .binary_search_by_key(pin, |node| node.pin)
                .is_ok_and(|index| {
                    let cell = layout.cell(index);
                    columns.contains(&cell.column) && rows.contains(&cell.row)
                })
        });
        for index in layout.visible(columns, rows) {
            let node = &tree.nodes[index];
            let cell = layout.cell(index);
            let center = Pos2::new(
                origin.x + (cell.column as f32 + 0.5) * step.x,
                center_y(cell.row),
            );
            let card = Rect::from_center_size(center, Vec2::new(102.0, 72.0));
            if let Some(parent) = node.parent.and_then(|pin| tree.index(pin)) {
                let reach = if layout.cell(parent).row == cell.row {
                    24.0
                } else {
                    12.0
                };
                painter.line_segment(
                    [
                        card.left_center() - Vec2::new(reach, 0.0),
                        card.left_center(),
                    ],
                    wire,
                );
            }
            if !viewport.intersects(card) {
                continue;
            }
            let is_cursor = node.pin == cursor_pin;
            let is_preview = self
                .preview_node
                .as_ref()
                .is_some_and(|(p, _)| *p == node.pin);
            let border = if is_preview {
                Stroke::new(1.8, SELECTION)
            } else if is_cursor {
                Stroke::new(1.5, HUMAN_GOLD)
            } else {
                Stroke::new(1.0, BORDER_SUBTLE)
            };
            painter.rect_filled(card, cr(5.0), ELEVATED_BG);
            painter.rect_stroke(card, cr(5.0), border, StrokeKind::Inside);

            // 顶部编号与状态角标
            painter.text(
                Pos2::new(card.left() + 6.0, card.top() + 9.0),
                Align2::LEFT_CENTER,
                format!("#{}", node.pin),
                mono_font(9.5),
                TEXT_MUTED,
            );
            if is_preview || is_cursor {
                let tag = if is_preview { "预览" } else { "当前" };
                let col = if is_preview { SELECTION } else { HUMAN_GOLD };
                let tr = Rect::from_min_size(
                    Pos2::new(card.right() - 31.0, card.top() + 3.5),
                    Vec2::new(26.0, 13.0),
                );
                painter.rect_filled(tr, cr(3.0), col.gamma_multiply(0.18));
                text_center(&painter, tr, tag, sans_font(9.0), col);
            }

            // 迷你卷帘缩略图：用该版本快照的真实音符走与侧栏相同的条带预览。
            let thumb = Rect::from_min_max(
                Pos2::new(card.left() + 6.0, card.top() + 18.0),
                Pos2::new(card.right() - 6.0, card.bottom() - 24.0),
            );
            painter.rect_filled(thumb, cr(3.0), WELL_BG);
            let inner = thumb.shrink(2.0);
            if let std::collections::hash_map::Entry::Vacant(entry) =
                tree.thumbnails.entry(node.pin)
                && let Ok(snap) = session.snapshot_at(node.pin)
            {
                entry.insert(thumbnail(&snap, inner.size()));
            }
            if let Some(bars) = tree.thumbnails.get(&node.pin) {
                NoteStrip::paint_bars(&painter, inner, bars);
            } else {
                text_center(&painter, inner, "快照不可用", sans_font(10.0), CORAL);
            }

            // 操作名（裁剪在卡片内，绝不溢出压邻卡）；单一时间轴事件显示新旧值摘要。
            let lbl = history_label_zh(node.label.as_deref());
            let tl_changes = session.timeline_changes_at(node.pin).unwrap_or_default();
            let caption = timeline_change_caption_zh(&tl_changes).unwrap_or_else(|| lbl.to_owned());
            let label_rect = Rect::from_min_max(
                Pos2::new(card.left() + 5.0, card.bottom() - 22.0),
                Pos2::new(card.right() - 5.0, card.bottom() - 5.0),
            );
            painter.with_clip_rect(label_rect).text(
                label_rect.center(),
                Align2::CENTER_CENTER,
                &caption,
                sans_font(10.0),
                if is_cursor { HUMAN_GOLD } else { TEXT_PRIMARY },
            );

            let visible_card = card.intersect(viewport);
            self.ui_hit_rects
                .insert(format!("hist_card_{}", node.pin.value()), visible_card);
            let hit = ui.interact(
                visible_card,
                ui.id().with(("history_node", node.pin.value())),
                Sense::click(),
            );
            let tl_detail = format_timeline_changes_zh(&tl_changes);
            let change_block = if tl_detail.is_empty() {
                String::new()
            } else {
                format!("\n时间轴变更：\n{tl_detail}")
            };
            let tip = format!(
                "版本 #{}\n操作：{}\n状态：{}{change_block}\n点击只读预览此版本，不改工程",
                node.pin,
                lbl,
                if node.has_checkpoint {
                    "含检查点"
                } else {
                    "普通历史版本"
                },
            );
            let hit = hit.on_hover_text(tip);
            if hit.clicked() {
                requested = Some((node.pin, lbl));
            }
        }
        if let Some((pin, lbl)) = requested {
            match self.controller.session.snapshot_at(pin) {
                Ok(snap) => {
                    self.preview_node = Some((pin, snap));
                    self.set_status(
                        format!("只读预览「{lbl}」 · 工程未改动，可随时退出预览回到现在"),
                        StatusKind::Info,
                    );
                }
                Err(e) => self.flash(app_error_zh(&e), StatusKind::Error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_cards_preview_without_moving_the_cursor() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let mut editor = Editor::with_audio_mode(true);
        let session = &mut editor.controller.session;
        let base = session.history_pin();
        let first = session
            .set_tempo_milli_bpm(base, 130_000)
            .unwrap()
            .history_pin;
        session.jump_to(first, base).unwrap();
        let second = session
            .set_tempo_milli_bpm(base, 140_000)
            .unwrap()
            .history_pin;
        let frame = |editor: &mut Editor, events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    editor.ui_hit_rects.clear();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        editor.draw_history_tree(
                            ui,
                            Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(550.0, 200.0)),
                            ctx,
                        );
                    });
                },
            );
        };
        frame(&mut editor, vec![]);
        let pos = editor.ui_hit_rects[&format!("hist_card_{first}")].center();
        let sibling = editor.ui_hit_rects[&format!("hist_card_{second}")].center();
        assert_eq!(pos.x, sibling.x);
        assert!(pos.y < sibling.y);
        for pressed in [true, false] {
            frame(
                &mut editor,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(editor.preview_node.as_ref().unwrap().0, first);
        assert_eq!(editor.controller.session.history_pin(), second);
        editor.load_scene(crate::DemoScene::Studio);
        assert!(editor.cache.history.thumbnails.is_empty());
    }
}
