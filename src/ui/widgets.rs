//! 通用控件:卡片/表单行/表格/控制台/页签/自绘按钮

use crate::icons::{draw_nav_icon, NavIcon};
use crate::theme::{mix, pal};
use eframe::egui;
use egui_extras::{Column, TableBuilder};

/// 矢量图标相对盒子几何中心的上移量(逻辑 px):与文字墨迹中心(按钮内经
/// 墨迹居中后恰在几何中心)取折中以对齐文字。
pub(crate) const ICON_OPTICAL_UP: f32 = 1.5;

/// 提权说明片段(按平台):tooltip 与设置页说明共用,避免 Linux 上出现 UAC 字样。
pub(crate) fn elev_note() -> &'static str {
    if cfg!(target_os = "windows") {
        "(弹一次 UAC 授权窗口)"
    } else if cfg!(target_os = "macos") {
        "(弹一次管理员授权窗口)"
    } else {
        "(弹一次 pkexec 授权窗口)"
    }
}

// ---------- 组件小工具 ----------

/// 分组卡片:card 色底 + 1px 边 + 10px 圆角 + 14px 内距
pub(crate) fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = pal(ui);
    egui::Frame::default()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0_f32, p.border))
        .rounding(egui::Rounding::same(10.0))
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui);
        });
}

/// 表单行:固定行高 + 整行内容垂直居中,标签列定宽左对齐。
///
/// 为什么不用 `ui.horizontal`:它的子 UI 初始高度只有 interact_size.y(≈18px),
/// 先放的矮元素(一行文字)顶对齐,后放的高元素(按钮)向下扩展,文本与按钮
/// 中心会错位 5~6px;先按行高撑出整行再统一居中,所有元素共享同一中心线。
/// 标签列定宽保证各行内容起始 x 对齐(替代 egui::Grid 的列对齐)。
pub(crate) fn form_row<R>(
    ui: &mut egui::Ui,
    label: &str,
    label_w: f32,
    row_h: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), row_h),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(label_w, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.label(label);
                },
            );
            add_contents(ui)
        },
    )
    .inner
}

/// 定高居中行(无标签列):标题 + 按钮等同排场景用
pub(crate) fn centered_row<R>(
    ui: &mut egui::Ui,
    row_h: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), row_h),
        egui::Layout::left_to_right(egui::Align::Center),
        add_contents,
    )
    .inner
}

/// 状态胶囊:token 色 12% 底 + token 色文字
pub(crate) fn page_header(ui: &mut egui::Ui, title: &str, tag: &str, sub: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(18.0).strong());
        ui.label(
            egui::RichText::new(tag)
                .small()
                .color(p.muted_fg)
                .monospace(),
        );
        if !sub.is_empty() {
            ui.label(
                egui::RichText::new(format!("· {sub}"))
                    .small()
                    .color(p.muted_fg),
            );
        }
    });
    ui.add_space(6.0);
}

/// 表格构建器:第一列 remainder,其余固定宽;调用方继续链 .header().body()
pub(crate) fn table<'a>(ui: &'a mut egui::Ui, widths: &[f32]) -> TableBuilder<'a> {
    let mut tb = TableBuilder::new(ui)
        .striped(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::remainder());
    for w in widths {
        tb = tb.column(Column::initial(*w));
    }
    tb
}

pub(crate) fn table_head(ui: &mut egui::Ui, p: crate::theme::Palette, text: &str) {
    ui.label(egui::RichText::new(text).small().strong().color(p.muted_fg));
}

/// 控制台卡片:卡片内再叠一层 deep 色"终端"底
pub(crate) fn console_card(ui: &mut egui::Ui, title: &str, lines: &[String], fill: bool) {
    let p = pal(ui);
    let max_h = if fill {
        (ui.available_height() - 60.0).max(100.0)
    } else {
        170.0
    };
    card(ui, |ui| {
        centered_row(ui, 24.0, |ui| {
            ui.label(egui::RichText::new(title).strong());
            if styled_button(
                ui,
                "复制",
                None,
                BtnStyle::Ghost,
                BtnSize::Small,
                true,
                "复制全部输出到剪贴板",
            )
            .clicked()
            {
                ui.ctx().output_mut(|o| o.copied_text = lines.join("\n"));
            }
        });
        ui.add_space(2.0);
        egui::Frame::default()
            .fill(p.deep)
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::same(10.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .max_height(max_h)
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(egui::RichText::new("(暂无输出)").weak().monospace().small());
                        }
                        for l in lines {
                            ui.label(egui::RichText::new(l).monospace().small());
                        }
                    });
            });
    });
}

// ---------- 内嵌页签(下划线样式:无框无底,与按钮明确区分) ----------

/// 下划线页签:active = 加粗文字 + 底部 accent 短下划线(压在页签条基线上)
pub(crate) fn seg_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let p = pal(ui);
    let font = egui::FontId::proportional(if active { 15.0 } else { 14.0 });
    // 两遍排版:先量宽,再烘焙最终颜色(galley 颜色在 layout 时固定)
    let text_w = ui
        .painter()
        .layout(
            label.to_owned(),
            font.clone(),
            egui::Color32::WHITE,
            f32::INFINITY,
        )
        .size()
        .x;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(text_w + 20.0, 30.0), egui::Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::PointingHand);
    }
    let color = if active || hovered { p.fg } else { p.muted_fg };
    let galley = ui
        .painter()
        .layout(label.to_owned(), font, color, f32::INFINITY);
    let pos = egui::pos2(rect.center().x - galley.size().x * 0.5, rect.top() + 5.0);
    ui.painter().galley(pos, galley, color);
    if active {
        // 底部 accent 下划线,略窄于页签,压在下方基线上
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 3.0, rect.bottom() - 3.0),
            egui::pos2(rect.right() - 3.0, rect.bottom() - 0.5),
        );
        ui.painter()
            .rect_filled(bar, egui::Rounding::same(2.0), p.accent);
    }
    resp.clicked()
}

// ---------- 自绘按钮(全软件统一:Primary/Ghost/Danger/OkSoft × Normal/Small) ----------

pub(crate) enum BtnStyle {
    /// 主操作:accent 实底 + on_accent 深字
    Primary,
    /// 次操作:透明底 + 细描边,悬停轻提亮
    Ghost,
    /// 破坏性:平时同幽灵,悬停转警示红
    Danger,
    /// 已激活状态(如"取消选定"):ok 色浅底
    OkSoft,
}

pub(crate) enum BtnSize {
    /// 动作条/设置页:32px 高,14.5 字号
    Normal,
    /// 表格行内/卡片头部:24px 高,12.5 字号
    Small,
}

pub(crate) fn styled_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<NavIcon>,
    style: BtnStyle,
    size: BtnSize,
    enabled: bool,
    tip: &str,
) -> egui::Response {
    let p = pal(ui);
    let (font_size, height, pad_x, icon_w, rounding) = match size {
        BtnSize::Normal => (15.0, 32.0, 14.0, 22.0, 8.0),
        BtnSize::Small => (13.0, 24.0, 10.0, 18.0, 6.0),
    };
    let font = egui::FontId::proportional(font_size);
    // 第一遍排版仅测宽(悬停态决定颜色,颜色又需在排版时烘焙,故两遍)
    let text_w = ui
        .painter()
        .layout(
            label.to_owned(),
            font.clone(),
            egui::Color32::WHITE,
            f32::INFINITY,
        )
        .size()
        .x;
    let has_icon = icon.is_some();
    let btn_size = egui::vec2(
        pad_x + if has_icon { icon_w } else { 0.0 } + text_w + pad_x,
        height,
    );
    let (rect, resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::PointingHand);
    }

    let (fill, stroke, text_color, icon_color) = match style {
        BtnStyle::Primary => {
            if enabled {
                let fill = if hovered {
                    mix(p.accent, p.fg, 0.12)
                } else {
                    p.accent
                };
                (fill, egui::Stroke::NONE, p.on_accent, p.on_accent)
            } else {
                (
                    mix(p.accent, p.panel, 0.55),
                    egui::Stroke::NONE,
                    p.muted_fg,
                    p.muted_fg,
                )
            }
        }
        BtnStyle::Ghost => {
            if enabled {
                let fill = if hovered {
                    mix(p.card, p.fg, 0.08)
                } else {
                    egui::Color32::TRANSPARENT
                };
                (
                    fill,
                    egui::Stroke::new(1.0_f32, p.border_strong),
                    p.fg,
                    p.muted_fg,
                )
            } else {
                (
                    egui::Color32::TRANSPARENT,
                    egui::Stroke::new(1.0_f32, p.border),
                    p.muted_fg,
                    p.muted_fg,
                )
            }
        }
        BtnStyle::Danger => {
            if enabled {
                if hovered {
                    (
                        mix(p.card, p.err, 0.16),
                        egui::Stroke::new(1.0_f32, mix(p.border_strong, p.err, 0.6)),
                        p.err,
                        p.err,
                    )
                } else {
                    (
                        egui::Color32::TRANSPARENT,
                        egui::Stroke::new(1.0_f32, p.border_strong),
                        p.muted_fg,
                        p.muted_fg,
                    )
                }
            } else {
                (
                    egui::Color32::TRANSPARENT,
                    egui::Stroke::new(1.0_f32, p.border),
                    p.muted_fg,
                    p.muted_fg,
                )
            }
        }
        BtnStyle::OkSoft => {
            if hovered {
                (
                    mix(p.card, p.ok, 0.24),
                    egui::Stroke::new(1.0_f32, p.ok),
                    p.ok,
                    p.ok,
                )
            } else {
                (
                    mix(p.card, p.ok, 0.16),
                    egui::Stroke::new(1.0_f32, mix(p.border, p.ok, 0.5)),
                    p.ok,
                    p.ok,
                )
            }
        }
    };

    ui.painter()
        .rect(rect, egui::Rounding::same(rounding), fill, stroke);
    if let Some(kind) = icon {
        draw_nav_icon(
            ui,
            kind,
            rect.left_center() + egui::vec2(pad_x * 0.8, -ICON_OPTICAL_UP),
            icon_color,
        );
    }
    // 第二遍:把最终文字颜色烘焙进 galley(galley() 的兜底色参数不会覆盖已烘焙色)
    let galley = ui
        .painter()
        .layout(label.to_owned(), font, text_color, f32::INFINITY);
    let text_x = rect.left() + pad_x + if has_icon { icon_w } else { 0.0 };
    // 按实际墨迹包围盒(mesh_bounds)垂直居中,而非 galley 盒:egui 混排行里
    // 每个字形用各自字体的 ascent 定基线、行高取最大字形行高,galley 盒高随
    // 字体组合变化,按盒居中会让混排文字与纯中文差 2~3px。对齐墨迹中心则对
    // 任意文字组合(纯中文/中英混排/纯拉丁)恒定成立。
    let ink = galley.mesh_bounds;
    let ink_cy = if ink.is_finite() && ink.height() > 0.0 {
        (ink.min.y + ink.max.y) * 0.5
    } else {
        galley.size().y * 0.5
    };
    let text_pos = egui::pos2(text_x, rect.center().y - ink_cy);
    ui.painter().galley(text_pos, galley, text_color);

    if !tip.is_empty() {
        if enabled {
            return resp.on_hover_text(tip);
        }
        return resp.on_disabled_hover_text(tip);
    }
    resp
}
