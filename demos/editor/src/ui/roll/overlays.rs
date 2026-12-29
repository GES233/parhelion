use super::*;

impl Editor {
    /// 全屏顶层前景叠层：字幕专用底带、虚拟光标、键帽、A/B 胶囊、章节卡与品牌落版。
    pub fn draw_screen_overlays(&self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("screen_overlay_layer"),
        ));

        // 字幕专用底带：sequence 模式布局已全局预留底部 62px，底带常显保持边框稳定。
        let is_seq = self.is_sequence_capture();
        if is_seq || self.guide.capture_caption.is_some() {
            let band = Rect::from_min_max(
                Pos2::new(screen.left(), screen.bottom() - 62.0),
                screen.right_bottom(),
            );
            painter.rect_filled(band, 0.0, Color32::from_rgb(13, 17, 24));
            painter.line_segment(
                [band.left_top(), band.right_top()],
                Stroke::new(1.0, BORDER_SUBTLE),
            );
            if let Some(caption) = &self.guide.capture_caption
                && !caption.trim().is_empty()
            {
                let lines = wrap_caption_lines(caption, 21);
                if lines.len() == 1 {
                    painter.text(
                        Pos2::new(band.center().x, band.center().y + 1.0),
                        Align2::CENTER_CENTER,
                        &lines[0],
                        semi_font(21.0),
                        TEXT_PRIMARY,
                    );
                } else {
                    painter.text(
                        Pos2::new(band.center().x, band.top() + 18.0),
                        Align2::CENTER_CENTER,
                        &lines[0],
                        semi_font(20.0),
                        TEXT_PRIMARY,
                    );
                    painter.text(
                        Pos2::new(band.center().x, band.top() + 43.0),
                        Align2::CENTER_CENTER,
                        lines.get(1).cloned().unwrap_or_default(),
                        semi_font(20.0),
                        TEXT_PRIMARY,
                    );
                }
            }
        }

        // A/B 紧挨对比大胶囊（顶部居中，覆盖在标尺上方但不改变几何）。
        if let Some((text, is_b, _)) = &self.guide.hud.ab_pill {
            let accent = if *is_b { HUMAN_GOLD } else { SKY };
            let w = 250.0;
            let r = Rect::from_center_size(
                Pos2::new(screen.center().x, 56.0 + 28.0),
                Vec2::new(w, 38.0),
            );
            painter.rect_filled(
                r.translate(Vec2::new(0.0, 3.0)),
                cr(19.0),
                Color32::from_rgba_unmultiplied(0, 0, 0, 90),
            );
            painter.rect_filled(
                r,
                cr(19.0),
                Color32::from_rgba_unmultiplied(24, 30, 44, 246),
            );
            painter.rect_stroke(r, cr(19.0), Stroke::new(1.6, accent), StrokeKind::Inside);
            painter.circle_filled(Pos2::new(r.left() + 20.0, r.center().y), 5.0, accent);
            painter.text(
                r.center() + Vec2::new(8.0, 0.0),
                Align2::CENTER_CENTER,
                text,
                semi_font(14.0),
                TEXT_PRIMARY,
            );
        }

        // 键帽组件（Undo / Redo 等）：[Ctrl] + [Z] 下压反色动画。
        if let Some((combo, pressed_at)) = &self.guide.hud.keycaps {
            let now = self.now_seconds(ctx);
            let age = (now - *pressed_at).max(0.0);
            let alpha = if age < 0.85 {
                1.0
            } else {
                (1.0 - (age - 0.85) / 0.35).clamp(0.0, 1.0) as f32
            };
            if alpha > 0.01 {
                let parts: Vec<&str> = combo.split('+').collect();
                let gap = 20.0;
                let mut widths: Vec<f32> = Vec::new();
                for p in &parts {
                    let w = match *p {
                        "Ctrl" => 54.0,
                        "Shift" => 62.0,
                        _ => 38.0,
                    };
                    widths.push(w);
                }
                let total_w: f32 =
                    widths.iter().sum::<f32>() + gap * (parts.len().saturating_sub(1) as f32);
                // 固定在底部 62px 字幕底带右端垂直居中：不跨泳道/右栏边界，也不随字幕有无上下跳。
                let mut x = (screen.right() - 28.0 - total_w).max(screen.left() + 40.0);
                let y = screen.bottom() - 62.0 + (62.0 - 34.0) * 0.5;
                for (i, p) in parts.iter().enumerate() {
                    let down = age < 0.24;
                    let r = Rect::from_min_size(
                        Pos2::new(x, y + if down { 2.0 } else { 0.0 }),
                        Vec2::new(widths[i], 34.0),
                    );
                    let fill = if down {
                        HUMAN_GOLD.gamma_multiply(alpha)
                    } else {
                        Color32::from_rgba_unmultiplied(40, 48, 66, (240.0 * alpha) as u8)
                    };
                    let stroke_c = if down {
                        HUMAN_GOLD
                    } else {
                        BORDER_CONTROL.gamma_multiply(alpha)
                    };
                    painter.rect_filled(
                        r.translate(Vec2::new(0.0, if down { 1.0 } else { 3.0 })),
                        cr(6.0),
                        Color32::from_rgba_unmultiplied(0, 0, 0, (120.0 * alpha) as u8),
                    );
                    painter.rect_filled(r, cr(6.0), fill);
                    painter.rect_stroke(r, cr(6.0), Stroke::new(1.2, stroke_c), StrokeKind::Inside);
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        *p,
                        semi_font(14.0),
                        if down {
                            TEXT_ON_AMBER
                        } else {
                            TEXT_PRIMARY.gamma_multiply(alpha)
                        },
                    );
                    x += widths[i] + gap;
                    if i + 1 < parts.len() {
                        painter.text(
                            Pos2::new(x - gap * 0.5, y + 17.0),
                            Align2::CENTER_CENTER,
                            "+",
                            semi_font(13.0),
                            TEXT_SECONDARY.gamma_multiply(alpha),
                        );
                    }
                }
                // total_w 用于右对齐定位
            }
        }

        // 章节叠化与品牌落版画在字幕底带之上，覆盖完整全屏。
        if let Some((kicker, title, alpha)) = &self.guide.hud.chapter_card
            && *alpha > 0.005
        {
            let a = alpha.clamp(0.0, 1.0);
            painter.rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(10, 13, 20, (218.0 * a) as u8),
            );
            let cy = screen.center().y;
            painter.text(
                Pos2::new(screen.center().x, cy - 30.0),
                Align2::CENTER_CENTER,
                kicker,
                semi_font(15.0),
                HUMAN_GOLD.gamma_multiply(a),
            );
            painter.text(
                Pos2::new(screen.center().x, cy + 12.0),
                Align2::CENTER_CENTER,
                title,
                semi_font(36.0),
                TEXT_PRIMARY.gamma_multiply(a),
            );
            let line_w = 120.0 * a;
            painter.line_segment(
                [
                    Pos2::new(screen.center().x - line_w, cy + 54.0),
                    Pos2::new(screen.center().x + line_w, cy + 54.0),
                ],
                Stroke::new(1.5, HUMAN_GOLD.gamma_multiply(a)),
            );
        }

        if let Some(alpha) = self.guide.hud.end_card {
            let a = alpha.clamp(0.0, 1.0);
            if a > 0.005 {
                painter.rect_filled(
                    screen,
                    0.0,
                    Color32::from_rgba_unmultiplied(12, 16, 24, (255.0 * a) as u8),
                );
                let cx = screen.center().x;
                let cy = screen.center().y - 20.0;
                // 品牌小徽标：幻日光环圆环 + 金点
                painter.circle_stroke(
                    Pos2::new(cx, cy - 96.0),
                    18.0,
                    Stroke::new(2.0, HUMAN_GOLD.gamma_multiply(a)),
                );
                painter.circle_filled(
                    Pos2::new(cx + 5.0, cy - 101.0),
                    5.5,
                    Color32::from_rgba_unmultiplied(255, 236, 170, (255.0 * a) as u8),
                );
                painter.text(
                    Pos2::new(cx, cy - 40.0),
                    Align2::CENTER_CENTER,
                    "Parhelion Studio · 幻日调声台",
                    semi_font(32.0),
                    TEXT_PRIMARY.gamma_multiply(a),
                );
                painter.text(
                    Pos2::new(cx, cy + 8.0),
                    Align2::CENTER_CENTER,
                    "手调不丢，去向可查，随时可退",
                    semi_font(21.0),
                    HUMAN_GOLD.gamma_multiply(a),
                );
                let pills = [
                    ("手调跟着音符走", 0usize),
                    ("冲突先明牌，确认再生效", 1),
                    ("历史只读可回看", 2),
                ];
                for (text, idx) in pills {
                    let px = cx + (idx as f32 - 1.0) * 240.0;
                    let r =
                        Rect::from_center_size(Pos2::new(px, cy + 64.0), Vec2::new(224.0, 38.0));
                    painter.rect_filled(
                        r,
                        cr(19.0),
                        Color32::from_rgba_unmultiplied(38, 48, 70, (230.0 * a) as u8),
                    );
                    painter.rect_stroke(
                        r,
                        cr(19.0),
                        Stroke::new(1.0, HUMAN_GOLD.gamma_multiply(a * 0.6)),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        text,
                        semi_font(13.5),
                        TEXT_PRIMARY.gamma_multiply(a),
                    );
                }
                painter.text(
                    Pos2::new(cx, cy + 128.0),
                    Align2::CENTER_CENTER,
                    "基于 Lean NeumeCore 纯内核语义与 Chimera 物理建模声道",
                    sans_font(13.0),
                    TEXT_SECONDARY.gamma_multiply(a),
                );
            }
        }

        if self.guide.hud.end_card.is_none()
            && self
                .guide
                .hud
                .chapter_card
                .as_ref()
                .is_none_or(|c| c.2 < 0.55)
            && let Some((pos, pressed)) = self.guide.virtual_cursor
        {
            let ring_r = if pressed { 13.0 } else { 9.0 };
            painter.circle_filled(
                pos,
                ring_r,
                Color32::from_rgba_unmultiplied(255, 217, 112, if pressed { 64 } else { 36 }),
            );
            painter.circle_stroke(pos, ring_r, Stroke::new(1.6, HUMAN_GOLD));
            let pts = vec![
                pos,
                pos + Vec2::new(0.0, 17.0),
                pos + Vec2::new(4.5, 13.0),
                pos + Vec2::new(8.0, 19.0),
                pos + Vec2::new(10.5, 17.5),
                pos + Vec2::new(7.0, 11.5),
                pos + Vec2::new(12.5, 11.5),
            ];
            painter.add(Shape::convex_polygon(
                pts,
                Color32::WHITE,
                Stroke::new(1.2, WELL_BG),
            ));
        }
    }
}
