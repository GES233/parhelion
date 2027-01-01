//! 「幻日折射」视觉 token、内嵌字体与基础绘制工具。
//!
//! 界面框架全部去饱和偏冷灰；暖金 `#FFD970` 只分配给人工手调与主确认动作。
//! 状态不只靠色相：原样保留用实心圆，改挂用空心菱形，未应用用空心三角加虚线。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, RichText, Stroke,
    Vec2,
};

pub(crate) fn pin_status_short_label(status: parhelion_app::PinStatus) -> &'static str {
    match status {
        parhelion_app::PinStatus::Effective => "生效中",
        parhelion_app::PinStatus::NeedsReview => "待确认",
        parhelion_app::PinStatus::Inapplicable => "放不下",
        parhelion_app::PinStatus::Paused => "暂停",
    }
}

pub(crate) fn pin_status_full_label(status: parhelion_app::PinStatus) -> &'static str {
    match status {
        parhelion_app::PinStatus::Effective => "生效中 · 参与试听",
        parhelion_app::PinStatus::NeedsReview => "待确认 · 暂停发声",
        parhelion_app::PinStatus::Inapplicable => "超范围 · 暂停发声",
        parhelion_app::PinStatus::Paused => "随整轨暂停",
    }
}

pub const CHROME_BG: Color32 = Color32::from_rgb(13, 16, 23);
pub const PANEL_BG: Color32 = Color32::from_rgb(18, 22, 32);
pub const WELL_BG: Color32 = Color32::from_rgb(10, 13, 19);
pub const ELEVATED_BG: Color32 = Color32::from_rgb(26, 32, 46);
/// 卷帘行底色只由琴键属性决定：所有白键行同色、所有黑键行同色，不随音高奇偶或调式变化。
pub const ROW_WHITE_KEY: Color32 = Color32::from_rgb(20, 25, 36);
pub const ROW_BLACK_KEY: Color32 = Color32::from_rgb(12, 16, 24);
pub const GRID_SUB: Color32 = Color32::from_rgb(28, 35, 50);
pub const GRID_BEAT: Color32 = Color32::from_rgb(42, 52, 74);
pub const GRID_BAR: Color32 = Color32::from_rgb(78, 94, 128);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(35, 43, 60);
pub const BORDER_CONTROL: Color32 = Color32::from_rgb(72, 86, 114);
pub const ELEVATED_BORDER: Color32 = Color32::from_rgb(50, 62, 86);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 245, 252);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(166, 178, 200);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(116, 129, 154);
pub const TEXT_ON_AMBER: Color32 = Color32::from_rgb(22, 16, 6);

pub const CURVE_BASE: Color32 = Color32::from_rgb(96, 188, 255);
pub const HUMAN_GOLD: Color32 = Color32::from_rgb(255, 214, 102);
pub const HUMAN_GOLD_DIM: Color32 = Color32::from_rgb(209, 168, 72);
pub const NOTE_FILL: Color32 = Color32::from_rgb(34, 68, 114);
pub const NOTE_BORDER: Color32 = Color32::from_rgb(104, 178, 242);
pub const NOTE_SELECTED_FILL: Color32 = Color32::from_rgb(48, 98, 158);
pub const SELECTION: Color32 = Color32::from_rgb(245, 248, 255);
pub const PLAYHEAD: Color32 = Color32::from_rgb(245, 248, 255);

pub const SKY: Color32 = Color32::from_rgb(94, 204, 255);
pub const HARMONY_ACCENT: Color32 = Color32::from_rgb(176, 132, 255);
pub const AMBER_ORANGE: Color32 = Color32::from_rgb(248, 152, 56);
pub const CORAL: Color32 = Color32::from_rgb(255, 122, 122);
pub const CORAL_BG: Color32 = Color32::from_rgb(44, 22, 28);
pub const SAND: Color32 = Color32::from_rgb(200, 194, 180);

pub fn mono_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("mono".into()))
}

/// 声乐轨强调色：侧栏轨道列表与卷帘内其他轨道参考音符共用同一组颜色。
pub const TRACK_ACCENTS: [Color32; 4] = [
    SKY,
    HARMONY_ACCENT,
    HUMAN_GOLD,
    Color32::from_rgb(116, 224, 198),
];

pub fn track_accent(index: usize) -> Color32 {
    TRACK_ACCENTS[index % TRACK_ACCENTS.len()]
}

pub fn semi_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}

pub fn lyric_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("lyric".into()))
}

pub fn sans_font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn configure(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut fonts = egui::FontDefinitions::default();

    fonts.font_data.insert(
        "inter".to_owned(),
        egui::FontData::from_static(include_bytes!(
            "../../assets/fonts/ParhelionSans-Regular.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "inter-sb".to_owned(),
        egui::FontData::from_static(include_bytes!(
            "../../assets/fonts/ParhelionSans-SemiBold.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "mono".to_owned(),
        egui::FontData::from_static(include_bytes!(
            "../../assets/fonts/ParhelionMono-Regular.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "cjk".to_owned(),
        egui::FontData::from_static(include_bytes!(
            "../../assets/fonts/ParhelionCJK-Regular.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "cjk-med".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/fonts/ParhelionCJK-Medium.ttf"))
            .into(),
    );

    // 子集之外的生僻输入汉字回退到宿主 CJK 字体；IPA 扩展字符回退到 Inter（覆盖完整 IPA）。
    let sys_font = std::env::var("PARHELION_FONT")
        .ok()
        .into_iter()
        .chain([
            "C:/Windows/Fonts/msyh.ttc".to_owned(),
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".to_owned(),
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc".to_owned(),
            "/System/Library/Fonts/PingFang.ttc".to_owned(),
        ])
        .find_map(|path| std::fs::read(path).ok());
    let has_sys_font = sys_font.is_some();
    if let Some(bytes) = sys_font {
        fonts.font_data.insert(
            "sys-cjk".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
    }
    let tail: Vec<String> = if has_sys_font {
        vec!["sys-cjk".to_owned()]
    } else {
        Vec::new()
    };
    let with_tail = |list: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = list.iter().map(|s| (*s).to_owned()).collect();
        out.extend(tail.iter().cloned());
        out
    };
    fonts
        .families
        .insert(FontFamily::Proportional, with_tail(&["inter", "cjk"]));
    fonts
        .families
        .insert(FontFamily::Monospace, with_tail(&["mono", "inter", "cjk"]));
    fonts.families.insert(
        FontFamily::Name("mono".into()),
        with_tail(&["mono", "inter", "cjk"]),
    );
    fonts.families.insert(
        FontFamily::Name("semi".into()),
        with_tail(&["inter-sb", "cjk-med"]),
    );
    fonts.families.insert(
        FontFamily::Name("lyric".into()),
        with_tail(&["cjk-med", "inter-sb"]),
    );
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL_BG;
    visuals.window_fill = ELEVATED_BG;
    visuals.extreme_bg_color = WELL_BG;
    visuals.faint_bg_color = WELL_BG;
    visuals.window_stroke = Stroke::new(1.0, ELEVATED_BORDER);
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.menu_corner_radius = CornerRadius::same(4);
    visuals.popup_shadow = egui::epaint::Shadow::NONE;

    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(6);
        w.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(24, 30, 44);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(24, 30, 44);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(34, 43, 62);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(34, 43, 62);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_CONTROL);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.active.bg_fill = Color32::from_rgb(42, 54, 78);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(42, 54, 78);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, HUMAN_GOLD_DIM);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.open.bg_fill = ELEVATED_BG;
    visuals.widgets.open.weak_bg_fill = ELEVATED_BG;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER_CONTROL);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 217, 112, 38);
    visuals.selection.stroke = Stroke::new(1.0, HUMAN_GOLD);

    ctx.set_visuals(visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.indent = 14.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(12.5));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(12.5));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(11.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, mono_font(11.5));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, semi_font(15.0));
    });
}

pub fn frame_fill(fill: Color32, margin_x: i8, margin_y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(margin_x, margin_y))
        .outer_margin(Margin::ZERO)
        .stroke(Stroke::NONE)
        .corner_radius(0)
}

pub fn well_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgb(13, 17, 25))
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(11, 9))
}

pub fn rich(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(sans_font(size))
        .color(color)
}

pub fn rich_mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(mono_font(size))
        .color(color)
}

pub fn rich_semi(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(semi_font(size))
        .color(color)
}

pub fn button_styled(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    active: bool,
    enabled: bool,
    accent: bool,
) -> egui::Response {
    let text = text.into();
    let (fill, stroke, color) = if accent {
        if enabled {
            (HUMAN_GOLD, Stroke::new(1.0, HUMAN_GOLD), TEXT_ON_AMBER)
        } else {
            (
                Color32::from_rgb(22, 27, 39),
                Stroke::new(1.0, BORDER_SUBTLE),
                TEXT_MUTED,
            )
        }
    } else if active {
        (
            Color32::from_rgb(36, 46, 68),
            Stroke::new(1.0, HUMAN_GOLD_DIM),
            TEXT_PRIMARY,
        )
    } else {
        (
            Color32::from_rgb(23, 29, 42),
            Stroke::new(1.0, BORDER_SUBTLE),
            TEXT_SECONDARY,
        )
    };
    let btn = egui::Button::new(rich_semi(text, 12.0, color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 26.0));
    if enabled {
        ui.add(btn)
    } else {
        // 不经 add_enabled 的二次透明度淡化，保持禁用态文字清晰可读且不响应点击。
        ui.add(btn.sense(egui::Sense::hover()))
    }
}

pub fn small_button(ui: &mut egui::Ui, text: impl Into<String>, enabled: bool) -> egui::Response {
    let text = text.into();
    let btn = egui::Button::new(rich(
        text,
        11.5,
        if enabled {
            TEXT_SECONDARY
        } else {
            Color32::from_rgb(130, 141, 163)
        },
    ))
    .fill(Color32::from_rgb(21, 26, 38))
    .stroke(Stroke::new(1.0, Color32::from_rgb(40, 49, 68)))
    .corner_radius(CornerRadius::same(5))
    .min_size(Vec2::new(0.0, 23.0));
    if enabled {
        ui.add(btn)
    } else {
        ui.add(btn.sense(egui::Sense::hover()))
    }
}

pub fn combo_box(
    ui: &mut egui::Ui,
    id: &str,
    selected: impl Into<String>,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(rich(selected.into(), 12.0, TEXT_PRIMARY))
        .width(width)
        .show_ui(ui, add);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Glyph {
    Keep,
    Redirect,
    Degrade,
    Pending,
    Paused,
}

pub fn draw_glyph(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    glyph: Glyph,
    color: Color32,
) {
    match glyph {
        Glyph::Keep => {
            // 实心圆 ●（与图例字形一致，不套外环）。
            painter.circle_filled(center, radius, color);
        }
        Glyph::Redirect => {
            // 空心菱形 ◇
            let r = radius + 1.2;
            let pts = vec![
                Pos2::new(center.x, center.y - r),
                Pos2::new(center.x + r, center.y),
                Pos2::new(center.x, center.y + r),
                Pos2::new(center.x - r, center.y),
            ];
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.7, color)));
        }
        Glyph::Degrade => {
            // 空心三角 △
            let r = radius + 1.8;
            let pts = vec![
                Pos2::new(center.x, center.y - r),
                Pos2::new(center.x + r * 0.94, center.y + r * 0.76),
                Pos2::new(center.x - r * 0.94, center.y + r * 0.76),
            ];
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.7, color)));
        }
        Glyph::Pending => {
            // 真半填圆 ◐：左半实心扇形 + 完整圆描边。
            let r = radius + 0.6;
            let mut fan = Vec::with_capacity(20);
            fan.push(center);
            for i in 0..=18 {
                let angle = std::f32::consts::FRAC_PI_2 + (i as f32 / 18.0) * std::f32::consts::PI;
                fan.push(Pos2::new(
                    center.x + r * angle.cos(),
                    center.y + r * angle.sin(),
                ));
            }
            painter.add(egui::Shape::convex_polygon(fan, color, Stroke::NONE));
            painter.circle_stroke(center, r, Stroke::new(1.3, color));
        }
        Glyph::Paused => {
            let r = radius + 0.8;
            painter.circle_stroke(center, r, Stroke::new(1.3, color));
            for dx in [-r * 0.32, r * 0.32] {
                painter.line_segment(
                    [
                        Pos2::new(center.x + dx, center.y - r * 0.45),
                        Pos2::new(center.x + dx, center.y + r * 0.45),
                    ],
                    Stroke::new(1.4, color),
                );
            }
        }
    }
}

pub fn dashed_polyline(
    painter: &egui::Painter,
    pts: &[Pos2],
    closed: bool,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    if pts.len() < 2 {
        return;
    }
    let period = (dash + gap).max(0.5);
    let count = if closed { pts.len() } else { pts.len() - 1 };
    // 跨线段累计虚线相位：短采样段组成的曲线也是连续均匀虚线，不会逐段画满成实线。
    let mut phase = 0.0f32;
    for i in 0..count {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let delta = b - a;
        let len = delta.length();
        if len < 1e-4 {
            continue;
        }
        let dir = delta / len;
        let mut s = 0.0f32;
        while s < len {
            let cyc = (phase + s) % period;
            if cyc < dash {
                let seg_end = (s + (dash - cyc)).min(len);
                painter.line_segment([a + dir * s, a + dir * seg_end], stroke);
                s = seg_end;
            } else {
                s += (period - cyc).min(len - s);
            }
        }
        phase = (phase + len) % period;
    }
}

pub fn dashed_line(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke, dash: f32, gap: f32) {
    let delta = b - a;
    let len = delta.length();
    if len < 0.01 {
        return;
    }
    let dir = delta / len;
    let step = (dash + gap).max(0.5);
    let mut d = 0.0;
    while d < len {
        let end = (d + dash).min(len);
        painter.line_segment([a + dir * d, a + dir * end], stroke);
        d += step;
    }
}

/// 渲染双层辉光折线（用于音高曲线与手调曲线，让声学曲线在暗色画布上通透发光）。
pub fn draw_glow_polyline(
    painter: &egui::Painter,
    pts: &[Pos2],
    core_color: Color32,
    core_width: f32,
    glow_alpha: u8,
) {
    if pts.len() < 2 {
        return;
    }
    let outer = Color32::from_rgba_unmultiplied(
        core_color.r(),
        core_color.g(),
        core_color.b(),
        glow_alpha / 3,
    );
    let mid =
        Color32::from_rgba_unmultiplied(core_color.r(), core_color.g(), core_color.b(), glow_alpha);
    painter.add(egui::Shape::line(
        pts.to_vec(),
        Stroke::new(core_width + 5.5, outer),
    ));
    painter.add(egui::Shape::line(
        pts.to_vec(),
        Stroke::new(core_width + 2.2, mid),
    ));
    painter.add(egui::Shape::line(
        pts.to_vec(),
        Stroke::new(core_width, core_color),
    ));
}

pub fn draw_logo(painter: &egui::Painter, rect: Rect) {
    let center = rect.center();
    let r = rect.width().min(rect.height()) * 0.31;
    // 幻日外晕（极淡冰蓝光环）
    painter.circle_stroke(
        center,
        r * 2.05,
        Stroke::new(1.1, Color32::from_rgba_unmultiplied(96, 188, 255, 110)),
    );
    // 中心太阳柔光
    painter.circle_filled(
        center,
        r * 1.35,
        Color32::from_rgba_unmultiplied(242, 246, 255, 36),
    );
    painter.circle_filled(center, r * 0.92, Color32::from_rgb(244, 247, 255));
    // 左右双幻日（Parhelia）暖金光点
    for dir in [-1.0_f32, 1.0_f32] {
        let dog = Pos2::new(center.x + dir * r * 2.05, center.y);
        painter.circle_filled(
            dog,
            r * 0.95,
            Color32::from_rgba_unmultiplied(255, 214, 102, 55),
        );
        painter.circle_filled(dog, r * 0.52, HUMAN_GOLD);
    }
}

pub fn note_name(pitch: i64) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let pc = pitch.rem_euclid(12) as usize;
    let octave = pitch.div_euclid(12) - 1;
    format!("{}{octave}", NAMES[pc])
}

pub fn history_label_zh(raw: Option<&str>) -> &'static str {
    match raw {
        None => "初始工程",
        Some("insert_note") | Some("insert_notes") => "插入音符",
        Some("split_note") => "拆分音符",
        Some("merge_notes") => "合并音符",
        Some("drag_across_tracks") => "跨轨拖动",
        Some("upsert_pins") | Some("mount_pins") => "修改手调",
        Some("discard_pin") => "移除手调",
        Some("retime_notes") => "移动 / 时值",
        Some("delete_notes") => "删除音符",
        Some("repatch") => "恢复手调",
        Some("replace_pin") => "替换手调",
        Some("set_tempo") => "工程速度",
        Some("set_time_sigs") => "拍号修改",
        Some("add_vocal_track") => "添加声乐轨",
        Some("rename_vocal_track") => "重命名声乐轨",
        Some("remove_vocal_track") => "删除声乐轨",
        Some("update_notes") => "编辑歌词 / 音高",
        Some("SetGenerationGraph") => "图绑定修改",
        Some("SetTrackSeam") => "接缝声明修改",
        Some("BindTrackSeam") => "接缝与图绑定",
        _ => "工程编辑",
    }
}

fn bpm_compact(milli: u64) -> String {
    if milli.is_multiple_of(1000) {
        (milli / 1000).to_string()
    } else {
        let mut s = format!("{:.3}", milli as f64 / 1000.0);
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }
}

fn sig_text(sig: Option<(u64, u64)>) -> String {
    sig.map(|(n, d)| format!("{n}/{d}"))
        .unwrap_or_else(|| "未设".to_owned())
}

/// 历史卡片底部短摘要（仅在单条时间轴变更时替代通用操作名，其余回退通用名）。
pub fn timeline_change_caption_zh(
    changes: &[parhelion_app::TimelineEventChange],
) -> Option<String> {
    use parhelion_app::TimelineEventChange as C;
    if changes.len() != 1 {
        return None;
    }
    match &changes[0] {
        C::Tempo {
            before_milli_bpm,
            after_milli_bpm: Some(a),
            ..
        } => Some(match before_milli_bpm {
            Some(b) => format!("速度 {}→{}", bpm_compact(*b), bpm_compact(*a)),
            None => format!("速度 →{}", bpm_compact(*a)),
        }),
        C::Tempo {
            before_milli_bpm: Some(b),
            after_milli_bpm: None,
            ..
        } => Some(format!("删速度 {}", bpm_compact(*b))),
        C::TimeSig { bar, after, .. } => Some(match after {
            Some((n, d)) => format!("{bar}节 {n}/{d}"),
            None => format!("{bar}节 默认"),
        }),
        C::Tempo {
            before_milli_bpm: None,
            after_milli_bpm: None,
            ..
        } => None,
    }
}

/// 历史卡片悬浮提示中的完整时间轴变更明细（位置与变更前后的值）。
pub fn format_timeline_changes_zh(changes: &[parhelion_app::TimelineEventChange]) -> String {
    use parhelion_app::TimelineEventChange as C;
    let mut lines = Vec::new();
    for change in changes {
        match change {
            C::Tempo {
                tick,
                before_milli_bpm: before,
                after_milli_bpm: after,
            } => match (before, after) {
                (Some(b), Some(a)) => lines.push(format!(
                    "速度 tick {tick}：{} → {} BPM",
                    bpm_compact(*b),
                    bpm_compact(*a)
                )),
                (None, Some(a)) => {
                    lines.push(format!("速度 tick {tick}：新增 {} BPM", bpm_compact(*a)))
                }
                (Some(b), None) => lines.push(format!(
                    "速度 tick {tick}：删除（原 {} BPM）",
                    bpm_compact(*b)
                )),
                (None, None) => {}
            },
            C::TimeSig { bar, before, after } => {
                lines.push(format!(
                    "拍号 第 {bar} 小节：{} → {}",
                    sig_text(*before),
                    sig_text(*after)
                ));
            }
        }
    }
    lines.join("\n")
}

pub fn text_center(painter: &egui::Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}
