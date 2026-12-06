//! 概览(两行分组)/ 动作条(按钮与进度同排)/ 导航(矢量图标 + 胶囊选中态)

use crate::app::{Act, CfApp, Tab};
use crate::icons::{draw_cloud, draw_nav_icon, fmt_elapsed, NavIcon};
use crate::privilege;
use crate::theme::{mix, pal};
use crate::ui::widgets::{elev_note, styled_button, BtnSize, BtnStyle, ICON_OPTICAL_UP};
use eframe::egui;
use eframe::egui::{Align, Layout, RichText};

impl CfApp {
    // ---------- UI:概览(两行分组) ----------

    pub(crate) fn ui_overview(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        ui.add_space(8.0);
        // 第一行:当前最优(等宽大字)+ 指标 + 右侧上次更新
        ui.horizontal(|ui| {
            let lr = &self.cfg.last_run;
            if let (Some(ip), Some(ms), Some(mb), Some(rg)) = (
                &lr.best_ip,
                &lr.best_latency_ms,
                &lr.best_speed_mb,
                &lr.best_region,
            ) {
                // 「当前最优」小号 CJK 与 20px 等宽 IP 同排:横向布局把各元素在
                // 行内居中,galley 盒高不同(23px vs 15px)导致墨迹底边错开数 px。
                // 先占小字位、再放 IP label 拿到实际落位,按两者墨迹包围盒
                // (mesh_bounds)底边差精确下移小字,使墨迹底边与 IP 数字齐平。
                let small_font = egui::TextStyle::Small.resolve(ui.style());
                let s_galley =
                    ui.painter()
                        .layout_no_wrap("当前最优".to_owned(), small_font, p.muted_fg);
                let i_galley =
                    ui.painter()
                        .layout_no_wrap(ip.clone(), egui::FontId::monospace(20.0), p.ok);
                let (rect, _) = ui.allocate_exact_size(s_galley.size(), egui::Sense::hover());
                let ip_resp = ui.label(
                    RichText::new(ip.as_str())
                        .monospace()
                        .size(20.0)
                        .strong()
                        .color(p.ok),
                );
                let ink_bottom = |g: &egui::Galley, fallback: f32| {
                    if g.mesh_bounds.is_finite() && g.mesh_bounds.height() > 0.0 {
                        g.mesh_bounds.max.y
                    } else {
                        fallback
                    }
                };
                let shift = (ip_resp.rect.top() + ink_bottom(&i_galley, i_galley.size().y))
                    - (rect.top() + ink_bottom(&s_galley, s_galley.size().y));
                ui.painter().galley(
                    rect.left_top() + egui::vec2(0.0, shift),
                    s_galley,
                    p.muted_fg,
                );
                ui.label(
                    RichText::new(format!("{ms:.0}ms · {mb:.1}MB/s · {rg}"))
                        .small()
                        .color(p.muted_fg),
                );
            } else {
                ui.label(RichText::new("当前最优").small().color(p.muted_fg));
                ui.label(RichText::new("尚未测速").weak());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(at) = &lr.at {
                    ui.label(
                        RichText::new(format!("上次更新 {at}"))
                            .small()
                            .color(p.muted_fg),
                    );
                }
            });
        });
        ui.add_space(4.0);
    }

    // ---------- UI:动作条(按钮与进度同排) ----------

    pub(crate) fn ui_actions(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let idle = self.busy.is_none();

            // 主操作:accent 实底 + 矢量闪电
            let b1 = styled_button(
                ui,
                "一键测速并更新",
                Some(NavIcon::Gauge),
                BtnStyle::Primary,
                BtnSize::Normal,
                idle,
                if idle { "" } else { "测速进行中…" },
            );
            if b1.clicked() {
                acts.push(Act::StartTest { auto_apply: true });
            }
            ui.add_space(6.0);

            // 次操作:幽灵样式(描边透明底)
            let b2 = styled_button(
                ui,
                "仅测速",
                None,
                BtnStyle::Ghost,
                BtnSize::Normal,
                idle,
                "",
            );
            if b2.clicked() {
                acts.push(Act::StartTest { auto_apply: false });
            }
            ui.add_space(6.0);
            let elev = elev_note();
            let b3 = styled_button(
                ui,
                "写入 hosts",
                None,
                BtnStyle::Ghost,
                BtnSize::Normal,
                idle,
                &format!("用当前测速结果更新 hosts 管理区块{elev}"),
            );
            if b3.clicked() {
                acts.push(Act::ApplyNow);
            }
            ui.add_space(6.0);
            // 破坏性操作:平时低调,悬停警示红
            let b4 = styled_button(
                ui,
                "还原全部",
                None,
                BtnStyle::Danger,
                BtnSize::Normal,
                idle,
                &format!("移除 cf-hosts-gui 的管理区块,不动 hosts 其他内容{elev}"),
            );
            if b4.clicked() {
                acts.push(Act::RestoreAll);
            }

            // 右侧:进行中显示进度(触发与反馈相邻),空闲显示最近状态
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(b) = &self.busy {
                    ui.add(egui::Spinner::new());
                    let el = self
                        .test_start
                        .map(|t| format!(" · {}", fmt_elapsed(t.elapsed())))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!("{b} · {}{el}", self.stage))
                            .small()
                            .strong(),
                    );
                } else if !self.status_msg.is_empty() {
                    let color = if self.status_msg.starts_with('✗') {
                        p.err
                    } else {
                        p.muted_fg
                    };
                    // 状态栏空间有限:超长截断(完整内容悬停可见/查日志)
                    let shown: String = if self.status_msg.chars().count() > 48 {
                        let s: String = self.status_msg.chars().take(48).collect();
                        format!("{s}…")
                    } else {
                        self.status_msg.clone()
                    };
                    let resp = ui.add(
                        egui::Label::new(RichText::new(shown).small().color(color))
                            .sense(egui::Sense::hover()),
                    );
                    resp.on_hover_text(self.status_msg.clone());
                }
            });
        });
        // 进行中:醒目进度条。有解析进度 → 当前阶段真实百分比 + 计数文字;
        // 无进度数据(如写入 hosts)→ 活跃动画 + 阶段文字
        if self.busy_blocked() {
            let (frac, text) = match &self.prog {
                Some(pr) if pr.total > 0 => {
                    let pct = (pr.done as f32 / pr.total as f32).clamp(0.0, 1.0);
                    let name = if pr.phase == 0 {
                        "延迟测速"
                    } else {
                        "下载测速"
                    };
                    let note = if pr.note.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", pr.note)
                    };
                    (
                        pct.max(0.01),
                        format!(
                            "{name} {:.0}% · {}/{}{}",
                            pct * 100.0,
                            pr.done,
                            pr.total,
                            note
                        ),
                    )
                }
                _ => {
                    let t = ui.input(|i| i.time) as f32;
                    let frac =
                        (0.5 + 0.5 * (t * 2.0 * std::f32::consts::PI).sin()).clamp(0.02, 0.98);
                    (frac, self.stage.clone())
                }
            };
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_height(16.0)
                    .text(text)
                    .fill(p.accent),
            );
        }
        ui.add_space(4.0);
    }

    // ---------- UI:导航(矢量图标 + 胶囊选中态) ----------

    pub(crate) fn ui_nav(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        ui.add_space(10.0);
        // 品牌区:闪电 + 名称
        ui.horizontal(|ui| {
            draw_cloud(ui, p.accent, 22.0);
            ui.label(RichText::new("CF Hosts").size(16.0).strong());
        });
        ui.add_space(10.0);

        let items = [
            (Tab::Domains, NavIcon::Link, "域名"),
            (Tab::Results, NavIcon::Bolt, "测速"),
            (Tab::Settings, NavIcon::Gear, "设置"),
            (Tab::Logs, NavIcon::Lines, "日志"),
        ];
        for (t, icon, label) in items {
            let sel = self.tab == t;
            let (rect, resp) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::click());
            let hovered = resp.hovered();
            if resp.clicked() {
                self.tab = t;
            }
            let bg = if sel {
                mix(p.panel, p.accent, 0.18)
            } else if hovered {
                mix(p.panel, p.card, 0.9)
            } else {
                egui::Color32::TRANSPARENT
            };
            if bg != egui::Color32::TRANSPARENT {
                ui.painter()
                    .rect(rect, egui::Rounding::same(8.0), bg, egui::Stroke::NONE);
            }
            if sel {
                // 左侧 2px 强调条
                let bar = egui::Rect::from_min_max(
                    egui::pos2(rect.left(), rect.top() + 8.0),
                    egui::pos2(rect.left() + 2.5, rect.bottom() - 8.0),
                );
                ui.painter()
                    .rect_filled(bar, egui::Rounding::same(2.0), p.accent);
            }
            let icon_color = if sel { p.accent } else { p.muted_fg };
            draw_nav_icon(
                ui,
                icon,
                rect.left_center() + egui::vec2(16.0, -ICON_OPTICAL_UP),
                icon_color,
            );
            ui.painter().text(
                rect.left_center() + egui::vec2(36.0, 0.0),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(15.0),
                if sel { p.fg } else { p.muted_fg },
            );
            ui.add_space(2.0);
        }

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            let el = if privilege::is_elevated() {
                "管理员权限"
            } else {
                "普通权限"
            };
            ui.label(RichText::new(el).small().color(p.muted_fg));
            ui.label(
                RichText::new(concat!("cf-hosts-gui v", env!("CARGO_PKG_VERSION")))
                    .small()
                    .color(p.muted_fg),
            );
            ui.add_space(2.0);
            let btn_label = if self.cfg.dark_mode {
                "切换浅色"
            } else {
                "切换深色"
            };
            if styled_button(
                ui,
                btn_label,
                None,
                BtnStyle::Ghost,
                BtnSize::Small,
                true,
                "",
            )
            .clicked()
            {
                acts.push(Act::ToggleTheme);
            }
            ui.separator();
        });
    }
}
