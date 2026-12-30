//! 音符条带预览：历史卡片与音轨概览共用的只读迷你卷帘。
//!
//! 调用方只决定“画哪些音符（含颜色）、看哪段时间窗口、画到多大的矩形”；
//! 时间到横轴、音高到纵轴、窗口裁切与最小可读条宽/条高都在这里统一处理。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Vec2};

/// 预览里的一根音符条。颜色由调用方按语义决定，几何由 [`NoteStrip`] 决定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripNote {
    pub start_tick: u64,
    pub end_tick: u64,
    pub pitch: i64,
    pub color: Color32,
}

impl StripNote {
    pub fn new(start_tick: u64, end_tick: u64, pitch: i64, color: Color32) -> Self {
        Self {
            start_tick,
            end_tick,
            pitch,
            color,
        }
    }
}

/// 预览横向使用的工程 tick 窗口 `[start_tick, end_tick)`；至少 1 tick，避免除零。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickSpan {
    start_tick: u64,
    end_tick: u64,
}

impl TickSpan {
    pub fn new(start_tick: u64, end_tick: u64) -> Self {
        Self {
            start_tick,
            end_tick: end_tick.max(start_tick.saturating_add(1)),
        }
    }

    /// 覆盖一组音符的完整范围：最早起点到最晚终点。空序列返回 `None`。
    pub fn covering(notes: &[StripNote]) -> Option<Self> {
        let start_tick = notes.iter().map(|n| n.start_tick).min()?;
        let end_tick = notes.iter().map(|n| n.end_tick).max()?;
        Some(Self::new(start_tick, end_tick))
    }
}

/// 一根音符条在目标矩形内的布局结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripBar {
    pub rect: Rect,
    pub color: Color32,
}

const MIN_BAR_W: f32 = 2.0;
const MIN_BAR_H: f32 = 2.0;
const MAX_BAR_H: f32 = 4.2;

/// 音符条带预览组件。
///
/// 横向严格按 [`TickSpan`] 映射并裁切，只画与窗口相交的部分；纵向对本窗口内
/// 实际出现的音符音高自适应（上下各留一个半音），使同一套逻辑同时适用于
/// 整轨概览和历史版本片段。音符太少或尺寸过小时由最小条宽/条高兜底。
pub struct NoteStrip<'a> {
    notes: &'a [StripNote],
    span: TickSpan,
}

impl<'a> NoteStrip<'a> {
    pub fn new(notes: &'a [StripNote], span: TickSpan) -> Self {
        Self { notes, span }
    }

    /// 计算每根音符条在 `size` 内的局部矩形（原点为左上角）。
    pub fn layout(&self, size: Vec2) -> Vec<StripBar> {
        if size.x <= 0.0 || size.y <= 0.0 {
            return Vec::new();
        }
        let span_ticks = self.span.end_tick - self.span.start_tick;
        let span_f = span_ticks.max(1) as f64;
        let mut clipped = Vec::new();
        let mut min_pitch = i64::MAX;
        let mut max_pitch = i64::MIN;
        for note in self.notes {
            let start = note.start_tick.max(self.span.start_tick);
            let end = note.end_tick.min(self.span.end_tick);
            if end <= start {
                continue;
            }
            min_pitch = min_pitch.min(note.pitch);
            max_pitch = max_pitch.max(note.pitch);
            let fx0 = (start - self.span.start_tick) as f64 / span_f;
            let fx1 = (end - self.span.start_tick) as f64 / span_f;
            clipped.push((
                fx0 as f32 * size.x,
                fx1 as f32 * size.x,
                note.pitch,
                note.color,
            ));
        }
        if clipped.is_empty() {
            return Vec::new();
        }

        // 上下各留一个半音，避免最高/最低音贴边被裁掉半个条高。
        let low = min_pitch - 1;
        let high = max_pitch + 1;
        let pitch_span = (high - low).max(1) as f32;
        let bar_h = (size.y / pitch_span)
            .clamp(MIN_BAR_H, MAX_BAR_H)
            .min(size.y);
        let usable_h = (size.y - bar_h).max(0.0);

        clipped
            .into_iter()
            .map(|(x0, x1, pitch, color)| {
                let width = (x1 - x0).max(MIN_BAR_W).min(size.x);
                let left = x0.clamp(0.0, size.x - width);
                let fy = ((high - pitch) as f32 / pitch_span).clamp(0.0, 1.0);
                let center_y = bar_h * 0.5 + fy * usable_h;
                StripBar {
                    rect: Rect::from_min_size(
                        Pos2::new(left, center_y - bar_h * 0.5),
                        Vec2::new(width, bar_h),
                    ),
                    color,
                }
            })
            .collect()
    }

    /// 在 `rect` 内裁剪并绘制音符条。
    pub fn paint(&self, painter: &egui::Painter, rect: Rect) {
        Self::paint_bars(painter, rect, &self.layout(rect.size()));
    }

    pub fn paint_bars(painter: &egui::Painter, rect: Rect, bars: &[StripBar]) {
        let tp = painter.with_clip_rect(rect);
        for bar in bars {
            tp.rect_filled(
                bar.rect.translate(rect.min.to_vec2()),
                CornerRadius::same(1),
                bar.color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(start_tick: u64, end_tick: u64, pitch: i64) -> StripNote {
        StripNote::new(start_tick, end_tick, pitch, Color32::WHITE)
    }

    #[test]
    fn bars_map_proportionally_within_the_requested_span() {
        let notes = [note(0, 480, 60), note(480, 960, 62)];
        let bars = NoteStrip::new(&notes, TickSpan::new(0, 1920)).layout(Vec2::new(192.0, 40.0));
        assert_eq!(bars.len(), 2);
        assert!((bars[0].rect.left() - 0.0).abs() < 0.01);
        assert!((bars[0].rect.width() - 48.0).abs() < 0.01);
        assert!((bars[1].rect.left() - 48.0).abs() < 0.01);
        assert!((bars[1].rect.width() - 48.0).abs() < 0.01);
        // 同为 4 个半音的窗口：音高越高越靠上。
        assert!(bars[1].rect.center().y < bars[0].rect.center().y);
    }

    #[test]
    fn notes_outside_the_span_are_skipped_and_partial_notes_are_trimmed() {
        let notes = [note(0, 1000, 60), note(2000, 2100, 60)];
        let bars = NoteStrip::new(&notes, TickSpan::new(500, 1000)).layout(Vec2::new(50.0, 20.0));
        assert_eq!(bars.len(), 1, "窗口后的音符不应出现");
        assert!((bars[0].rect.left() - 0.0).abs() < 0.01);
        assert!((bars[0].rect.width() - 50.0).abs() < 0.01);

        let far = [note(0, 100, 60)];
        let empty = NoteStrip::new(&far, TickSpan::new(500, 1000)).layout(Vec2::new(50.0, 20.0));
        assert!(empty.is_empty());
    }

    #[test]
    fn tiny_notes_stay_visible_and_inside_the_rect() {
        let notes = [note(0, 1, 60), note(480, 481, 67)];
        let size = Vec2::new(54.0, 14.0);
        let bars = NoteStrip::new(&notes, TickSpan::new(0, 960)).layout(size);
        assert_eq!(bars.len(), 2);
        for bar in &bars {
            assert!(bar.rect.width() >= MIN_BAR_W - 0.01);
            assert!(bar.rect.left() >= -0.01);
            assert!(bar.rect.right() <= size.x + 0.01);
            assert!(bar.rect.top() >= -0.01);
            assert!(bar.rect.bottom() <= size.y + 0.01);
        }
        assert!(bars[1].rect.center().y < bars[0].rect.center().y);
    }

    #[test]
    fn zero_size_or_degenerate_span_is_safe() {
        let notes = [];
        let span = TickSpan::new(100, 100);
        assert_eq!(span.end_tick, 101);
        assert!(
            NoteStrip::new(&notes, span)
                .layout(Vec2::new(54.0, 14.0))
                .is_empty()
        );
        let notes = [note(100, 200, 60)];
        assert!(
            NoteStrip::new(&notes, span)
                .layout(Vec2::new(0.0, 14.0))
                .is_empty()
        );
        assert!(
            NoteStrip::new(&notes, span)
                .layout(Vec2::new(54.0, 0.0))
                .is_empty()
        );
    }

    #[test]
    fn covering_spans_all_notes_independent_of_order() {
        let notes = [note(480, 960, 62), note(0, 240, 60), note(1000, 1200, 64)];
        let span = TickSpan::covering(&notes).unwrap();
        assert_eq!(span.start_tick, 0);
        assert_eq!(span.end_tick, 1200);
        assert!(TickSpan::covering(&[]).is_none());
    }
}
