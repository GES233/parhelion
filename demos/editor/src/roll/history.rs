use super::*;

impl Editor {
    pub(super) fn draw_history_strip(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        ctx: &egui::Context,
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
        let nodes = self.controller.session.history_nodes();
        painter.text(
            Pos2::new(header.left() + 12.0, header.center().y),
            Align2::LEFT_CENTER,
            format!("时光机 · 历史版本（共 {} 个版本）", nodes.len()),
            semi_font(11.5),
            TEXT_PRIMARY,
        );
        painter.text(
            Pos2::new(header.right() - 12.0, header.center().y),
            Align2::RIGHT_CENTER,
            "点击卡片只读预览 · Esc 或上方按钮回到现在",
            sans_font(10.5),
            TEXT_MUTED,
        );

        let cursor_pin = self.controller.session.history_pin();
        let avail_w = (rect.width() - 24.0).max(120.0);
        let max_cards = ((avail_w + 10.0) / 86.0).floor().max(1.0) as usize;
        let shown_count = nodes.len().min(max_cards);
        let start_idx = if nodes.len() > shown_count {
            let cursor_idx = nodes
                .iter()
                .position(|n| n.pin == cursor_pin)
                .unwrap_or(nodes.len() - 1);
            cursor_idx
                .saturating_sub(shown_count / 2)
                .min(nodes.len() - shown_count)
        } else {
            0
        };
        let shown: Vec<_> = nodes.iter().skip(start_idx).take(shown_count).collect();
        let gap = 8.0f32;
        let card_w = if shown.is_empty() {
            80.0
        } else {
            ((avail_w - gap * shown.len().saturating_sub(1) as f32) / shown.len() as f32)
                .clamp(64.0, 108.0)
        };
        let cards_h = (rect.bottom() - header.bottom() - 12.0).max(40.0);
        let top = header.bottom() + 6.0;

        for (i, node) in shown.iter().enumerate() {
            let x0 = rect.left() + 12.0 + i as f32 * (card_w + gap);
            let card =
                Rect::from_min_max(Pos2::new(x0, top), Pos2::new(x0 + card_w, top + cards_h));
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
                format!("#{}", start_idx + i),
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

            // 迷你卷帘缩略图：用该版本快照的真实音符画小色条（拆开/合回一眼可辨）。
            if cards_h >= 64.0 {
                let thumb = Rect::from_min_max(
                    Pos2::new(card.left() + 6.0, card.top() + 17.0),
                    Pos2::new(
                        card.right() - 6.0,
                        card.top() + (cards_h * 0.52).min(cards_h - 28.0),
                    ),
                );
                painter.rect_filled(thumb, cr(3.0), WELL_BG);
                if let Ok(snap) = self.controller.session.snapshot_at(node.pin) {
                    let all_notes: Vec<&NoteView> =
                        snap.tracks.iter().flat_map(|t| t.notes.iter()).collect();
                    if !all_notes.is_empty() {
                        let min_t =
                            all_notes.iter().map(|n| n.start_tick).min().unwrap_or(0) as f64;
                        let max_t = all_notes
                            .iter()
                            .map(|n| n.end_tick)
                            .max()
                            .unwrap_or(1)
                            .max(1) as f64;
                        let min_p = all_notes
                            .iter()
                            .map(|n| n.content.pitch)
                            .min()
                            .unwrap_or(55)
                            - 1;
                        let max_p = all_notes
                            .iter()
                            .map(|n| n.content.pitch)
                            .max()
                            .unwrap_or(72)
                            + 1;
                        let lead_count = snap.track("lead").map_or(0, |t| t.notes.len());
                        let tp = painter.with_clip_rect(thumb.shrink(2.0));
                        for n in &all_notes {
                            let fx0 = (n.start_tick as f64 - min_t) / (max_t - min_t).max(1.0);
                            let fx1 = (n.end_tick as f64 - min_t) / (max_t - min_t).max(1.0);
                            let py = if max_p > min_p {
                                (max_p - n.content.pitch) as f32 / (max_p - min_p) as f32
                            } else {
                                0.5
                            };
                            let bx0 = thumb.left() + 2.0 + fx0 as f32 * (thumb.width() - 4.0);
                            let bx1 = thumb.left() + 2.0 + fx1 as f32 * (thumb.width() - 4.0);
                            let by = thumb.top() + 2.0 + py * (thumb.height() - 6.0);
                            let is_lead =
                                snap.track("lead").is_some_and(|t| t.note(&n.id).is_some());
                            let col = if !is_lead {
                                SKY.gamma_multiply(0.4)
                            } else if n.content.melisma_flag {
                                Color32::from_rgb(122, 198, 212)
                            } else {
                                NOTE_BORDER
                            };
                            let bx1_gap = (bx1 - 1.2).max(bx0 + 1.6);
                            tp.rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(bx0, by - 2.3),
                                    Pos2::new(bx1_gap.min(bx1.max(bx0 + 1.6)), by + 2.3),
                                ),
                                cr(1.0),
                                col,
                            );
                        }
                        let cnt_txt = format!("{lead_count}音");
                        let cf = sans_font(9.0);
                        let cw = painter
                            .layout_no_wrap(cnt_txt.clone(), cf.clone(), TEXT_SECONDARY)
                            .size()
                            .x
                            + 6.0;
                        let pr = Rect::from_min_max(
                            Pos2::new(thumb.right() - cw - 1.5, thumb.bottom() - 12.5),
                            Pos2::new(thumb.right() - 1.5, thumb.bottom() - 1.5),
                        );
                        painter.rect_filled(
                            pr,
                            cr(2.5),
                            Color32::from_rgba_unmultiplied(14, 20, 30, 228),
                        );
                        text_center(&painter, pr, &cnt_txt, cf, TEXT_SECONDARY);
                    }
                }
            }

            // 操作名（裁剪在卡片内，绝不溢出压邻卡）
            let lbl = history_label_zh(node.label.as_deref());
            let label_rect = Rect::from_min_max(
                Pos2::new(card.left() + 5.0, card.bottom() - 22.0),
                Pos2::new(card.right() - 5.0, card.bottom() - 5.0),
            );
            painter.with_clip_rect(label_rect).text(
                label_rect.center(),
                Align2::CENTER_CENTER,
                lbl,
                sans_font(10.0),
                if is_cursor { HUMAN_GOLD } else { TEXT_PRIMARY },
            );

            self.ui_hit_rects
                .insert(format!("hist_card_{}", node.pin.value()), card);
            let hit = ui.interact(
                card,
                ui.id().with(("history_node", node.pin.value())),
                Sense::click(),
            );
            let tip = format!(
                "版本 #{}
操作：{}
状态：{}
点击只读预览此版本，不改工程",
                start_idx + i,
                lbl,
                if node.has_checkpoint {
                    "含检查点"
                } else {
                    "普通历史版本"
                }
            );
            let hit = hit.on_hover_text(tip);
            if hit.clicked() {
                match self.controller.session.snapshot_at(node.pin) {
                    Ok(snap) => {
                        self.preview_node = Some((node.pin, snap));
                        self.set_status(
                            format!("只读预览「{lbl}」 · 工程未改动，可随时退出预览回到现在"),
                            StatusKind::Info,
                        );
                    }
                    Err(e) => self.flash(app_error_zh(&e), StatusKind::Error, ctx),
                }
            }
        }
    }
}
