//! 日志页(本次运行日志,终端风内衬)

use crate::app::CfApp;
use crate::theme::pal;
use crate::ui::widgets::{card, centered_row, page_header, styled_button, BtnSize, BtnStyle};
use eframe::egui;
use eframe::egui::RichText;

impl CfApp {
    pub(crate) fn ui_logs(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        page_header(
            ui,
            "日志",
            "LOGS",
            &format!(
                "仅显示本次运行;完整日志在 {}",
                crate::config::app_dir().join("logs").display()
            ),
        );
        let entries = self.log.snapshot();
        let lines: Vec<String> = entries
            .iter()
            .map(|e| format!("[{}] {} {}", e.time, e.level, e.msg))
            .collect();
        card(ui, |ui| {
            centered_row(ui, 24.0, |ui| {
                ui.label(RichText::new("运行日志(最新在上)").strong());
                if styled_button(
                    ui,
                    "复制",
                    None,
                    BtnStyle::Ghost,
                    BtnSize::Small,
                    true,
                    "复制全部日志到剪贴板",
                )
                .clicked()
                {
                    ui.ctx().output_mut(|o| o.copied_text = lines.join("\n"));
                }
            });
            ui.add_space(2.0);
            // 终端风内衬
            egui::Frame::default()
                .fill(p.deep)
                .rounding(egui::Rounding::same(6.0))
                .inner_margin(egui::Margin::same(10.0))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height((ui.available_height() - 16.0).max(80.0))
                        .show(ui, |ui| {
                            for e in entries.iter().rev() {
                                let color = match e.level {
                                    "ERROR" => p.err,
                                    "WARN" => p.warn,
                                    _ => p.muted_fg,
                                };
                                ui.label(
                                    RichText::new(format!("{} [{}] {}", e.time, e.level, e.msg))
                                        .color(color)
                                        .monospace()
                                        .small(),
                                );
                            }
                        });
                });
        });
    }
}
