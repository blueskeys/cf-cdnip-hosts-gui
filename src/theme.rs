//! 主题:语义色 token(深/浅双主题)→ egui visuals + CJK 字体装载

use eframe::egui::{self, Color32};

// ---------- 设计 token(Glassmorphism 深色科技风;双主题) ----------

/// 语义色板:全部颜色经此取用,禁止散落硬编码(pro-rules: token-driven theming)
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    /// 最深层(窗口底/控制台)
    pub(crate) deep: Color32,
    /// 面板层(顶部/导航)
    pub(crate) panel: Color32,
    /// 卡片层
    pub(crate) card: Color32,
    /// 卡片内斑马纹
    pub(crate) card_alt: Color32,
    /// 普通描边
    pub(crate) border: Color32,
    /// 强描边(按钮边)
    pub(crate) border_strong: Color32,
    /// 主文字
    pub(crate) fg: Color32,
    /// 弱文字
    pub(crate) muted_fg: Color32,
    /// 强调色(按钮填充/进度)
    pub(crate) accent: Color32,
    /// 强调色上的文字
    pub(crate) on_accent: Color32,
    /// 状态:成功(文字用,深色下用亮绿)
    pub(crate) ok: Color32,
    /// 状态:警告
    pub(crate) warn: Color32,
    /// 状态:错误
    pub(crate) err: Color32,
}

pub(crate) fn pal(ui: &egui::Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

pub(crate) fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            deep: Color32::from_rgb(0x0B, 0x12, 0x20),
            panel: Color32::from_rgb(0x0F, 0x17, 0x2A),
            card: Color32::from_rgb(0x1B, 0x23, 0x36),
            card_alt: Color32::from_rgb(0x18, 0x20, 0x33),
            border: Color32::from_rgb(0x2E, 0x3A, 0x52),
            border_strong: Color32::from_rgb(0x47, 0x55, 0x69),
            fg: Color32::from_rgb(0xF8, 0xFA, 0xFC),
            muted_fg: Color32::from_rgb(0x94, 0xA3, 0xB8),
            accent: Color32::from_rgb(0x22, 0xC5, 0x5E),
            on_accent: Color32::from_rgb(0x0F, 0x17, 0x2A),
            ok: Color32::from_rgb(0x4A, 0xDE, 0x80),
            warn: Color32::from_rgb(0xFB, 0xBF, 0x24),
            err: Color32::from_rgb(0xF8, 0x71, 0x71),
        }
    } else {
        Palette {
            deep: Color32::from_rgb(0xE2, 0xE8, 0xF0),
            panel: Color32::from_rgb(0xF8, 0xFA, 0xFC),
            card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            card_alt: Color32::from_rgb(0xF4, 0xF7, 0xFB),
            border: Color32::from_rgb(0xE2, 0xE8, 0xF0),
            border_strong: Color32::from_rgb(0xCB, 0xD5, 0xE1),
            fg: Color32::from_rgb(0x0F, 0x17, 0x2A),
            muted_fg: Color32::from_rgb(0x64, 0x74, 0x8B),
            accent: Color32::from_rgb(0x16, 0xA3, 0x4A),
            on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            ok: Color32::from_rgb(0x15, 0x80, 0x3D),
            warn: Color32::from_rgb(0xB4, 0x53, 0x09),
            err: Color32::from_rgb(0xDC, 0x26, 0x26),
        }
    }
}

/// 两色线性混合(用于选中态底色、胶囊底色)
pub(crate) fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| -> u8 { (x as f32 * (1.0 - t) + y as f32 * t).round() as u8 };
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

// ---------- CJK 字体基线补偿(写入 setup_fonts 的 FontTweak) ----------

/// CJK 字体基线补偿(字号比例,写入 setup_fonts 的 FontTweak)。
/// egui 排版关键行为:同一 galley row 内所有字形共用「行基线」,行基线取行内
/// size 最大字形的 ascent —— 各字体行高在此同为 ~1.15em,并列时 max_by 取
/// **最后一个**字形。后果:以拉丁字符结尾的中文串(如「连接状态:」「更新 DNS」)
/// 行基线落在拉丁 ascent(实测 0.895em)上,比纯中文串的 CJK ascent(1.112em)
/// 浅 0.217em(15px ≈ 3.3px),整串中文被抬高 ~3.3px,与相邻纯中文文字/按钮错位。
/// 把 CJK ascent 补偿到与拉丁一致后,行基线与文字组合无关,错位根源消除。
const CJK_BASELINE_COMP: f32 = -0.217;
/// CJK 墨迹回位:基线补偿把 CJK 基线上移 0.217em,墨迹随之整体上移;
/// 正值表示字形微下移,把墨迹中心精确放回 galley 盒中心(逐像素实测标定)。
const CJK_INK_RECENTER: f32 = 0.047;

// ---------- 主题(设计 token → egui visuals) ----------

pub(crate) fn apply_visuals(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    ctx.set_visuals(if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    ctx.style_mut(|s| {
        // 分层背景:窗口底 → 面板 → 卡片(glassmorphism 的层深,无模糊用色阶表达)
        s.visuals.dark_mode = dark;
        s.visuals.panel_fill = p.panel;
        s.visuals.window_fill = p.panel;
        s.visuals.extreme_bg_color = p.deep;
        s.visuals.faint_bg_color = p.card_alt;

        let r8 = egui::Rounding::same(8.0);
        s.visuals.widgets.inactive.rounding = r8;
        s.visuals.widgets.hovered.rounding = r8;
        s.visuals.widgets.active.rounding = r8;
        s.visuals.widgets.open.rounding = r8;
        s.visuals.window_rounding = egui::Rounding::same(10.0);
        s.visuals.menu_rounding = r8;

        // 次级按钮:卡片色底 + 细边;悬停提亮
        s.visuals.widgets.inactive.bg_fill = mix(p.card, p.fg, if dark { 0.06 } else { 0.03 });
        s.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, p.border_strong);
        s.visuals.widgets.hovered.bg_fill = mix(p.card, p.fg, if dark { 0.12 } else { 0.06 });
        s.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, p.border_strong);
        s.visuals.widgets.active.bg_fill = mix(p.card, p.fg, if dark { 0.16 } else { 0.10 });
        // 输入框/下拉底色
        s.visuals.widgets.inactive.weak_bg_fill = mix(p.deep, p.card, 0.7);

        // 选中态(导航项/下拉/文本选区):accent 实底 + on_accent 前景。
        // (此前 ok 绿字配暗绿底,同色系难辨,选中的字看不清)
        s.visuals.selection.bg_fill = p.accent;
        s.visuals.selection.stroke = egui::Stroke::new(1.0_f32, p.on_accent);
        s.visuals.hyperlink_color = p.ok;

        // 字号阶梯(13 / 14 / 15 / 20;整数避免半像素模糊,小字上调提升可读性)
        use egui::{FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Body, FontId::proportional(15.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
            (TextStyle::Button, FontId::proportional(15.0)),
            (TextStyle::Small, FontId::proportional(13.0)),
        ]
        .into();

        // 8px 间距节奏
        s.spacing.item_spacing = egui::vec2(10.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        // 细滚动条
        s.spacing.scroll.bar_width = 10.0;
        s.spacing.scroll.bar_inner_margin = 2.0;
        s.spacing.scroll.bar_outer_margin = 0.0;
    });
}

// ---------- CJK 字体(egui 默认字体无中文;优先用体积小的黑体省内存) ----------

pub(crate) fn setup_fonts(ctx: &egui::Context) {
    // Windows:内嵌子集字体(按 src/ 源码全部字符生成;新增 UI 文案后重跑
    // tools/make_font_subset.py 再编译,否则新字符会显示为方框)
    #[cfg(windows)]
    let font_bytes: Option<Vec<u8>> = Some(include_bytes!("../assets/cjk-subset.ttf").to_vec());
    // 其他平台:探测系统字体
    #[cfg(not(windows))]
    let font_bytes: Option<Vec<u8>> = {
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &[
                "/System/Library/Fonts/PingFang.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
            ]
        } else {
            &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
            ]
        };
        candidates.iter().find_map(|p| std::fs::read(p).ok())
    };

    if let Some(bytes) = font_bytes {
        let mut fonts = egui::FontDefinitions::default();
        let mut cjk = egui::FontData::from_owned(bytes);
        // 基线补偿:CJK ascent(1.112em)比拉丁(0.895em)深,egui 混排行共用
        // 「最后一个最大字形」的 ascent 作行基线,尾随拉丁字符的中文串会整体
        // 抬高 ~3.3px(见 CJK_BASELINE_COMP 文档)。补偿后行基线与文字组合无关。
        cjk.tweak.baseline_offset_factor = CJK_BASELINE_COMP;
        // 墨迹回位:基线上移后把 CJK 墨迹中心精确放回 galley 盒中心(纯视觉,
        // 不影响度量)。egui 对 emoji 字体也用同一手法(epaint fonts.rs:
        // y_offset_factor: 0.11)。矢量图标绘制中心见 ICON_OPTICAL_UP。
        cjk.tweak.y_offset_factor = CJK_INK_RECENTER;
        fonts.font_data.insert("cjk".into(), cjk);
        // 回退字体:雅黑无 ✓✗⚠⚡ 等符号(会渲染成方框),用 Segoe UI Symbol 子集补
        #[cfg(windows)]
        {
            fonts.font_data.insert(
                "syms".into(),
                egui::FontData::from_owned(include_bytes!("../assets/symbols-subset.ttf").to_vec()),
            );
        }
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push("cjk".into());
                // families 内按序回退:cjk 缺字时落到 syms
                #[cfg(windows)]
                list.push("syms".into());
            }
        }
        ctx.set_fonts(fonts);
        return;
    }
    eprintln!("警告:未找到中文字体,界面中文可能显示为方块");
}
