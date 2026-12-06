//! 测速结果页(结果列表 / 运行输出双页签)

use crate::app::{Act, CfApp, ResultsTab};
use crate::icons::maybe_dim;
use crate::theme::pal;
use crate::ui::widgets::{
    card, centered_row, console_card, page_header, seg_tab, styled_button, table, table_head,
    BtnSize, BtnStyle,
};
use eframe::egui;
use eframe::egui::{Align, Layout, RichText};

impl CfApp {
    pub(crate) fn ui_results(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        page_header(
            ui,
            "测速",
            "RESULTS",
            "cfst 按下载速度降序输出;灰色的行未通过下载测速(速度 0)",
        );

        // 内嵌双页签:结果列表 / 运行输出,各自独占整页高度
        ui.horizontal(|ui| {
            if seg_tab(ui, "结果列表", self.results_tab == ResultsTab::List) {
                self.results_tab = ResultsTab::List;
            }
            ui.add_space(4.0);
            let n = self.output_lines.len();
            let out_label = if n > 0 {
                format!("运行输出 ({n})")
            } else {
                "运行输出".to_string()
            };
            if seg_tab(ui, &out_label, self.results_tab == ResultsTab::Output) {
                self.results_tab = ResultsTab::Output;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("测速时自动切到运行输出,完成后切回")
                        .small()
                        .color(p.muted_fg),
                );
            });
        });
        // 页签条基线:整宽细线,激活页签的下划线压在其上 → 经典 tab 观感
        let (line_rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(line_rect, egui::Rounding::same(0.0), p.border);
        ui.add_space(8.0);

        // ---- 运行输出页签:整页控制台 ----
        if self.results_tab == ResultsTab::Output {
            console_card(ui, "运行输出", &self.output_lines, true);
            return;
        }

        // ---- 结果列表页签 ----
        if self.results.is_empty() {
            card(ui, |ui| {
                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    if self.busy_blocked() {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("测速进行中").size(15.0).strong());
                        ui.label(
                            RichText::new("切到「运行输出」页签看实时日志")
                                .small()
                                .color(p.muted_fg),
                        );
                    } else {
                        ui.label(RichText::new("暂无结果").size(15.0).strong());
                        ui.label(
                            RichText::new("点上方「⚡ 一键测速并更新」或「仅测速」开始")
                                .small()
                                .color(p.muted_fg),
                        );
                    }
                });
                ui.add_space(8.0);
            });
            return;
        }

        // 绑定目标选择(与说明放在一起;定高居中,ComboBox 与文字共享中心线)
        card(ui, |ui| {
            centered_row(ui, 26.0, |ui| {
                ui.label("「写入Hosts」绑定:");
                let names: Vec<String> = self.cfg.domains.iter().map(|d| d.name.clone()).collect();
                if names.is_empty() {
                    ui.label(RichText::new("(请先在「域名」页添加域名)").weak());
                } else {
                    let mut idx = self.bind_target.min(names.len() - 1);
                    egui::ComboBox::from_id_source("bind_target")
                        .selected_text(names[idx].clone())
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            for (i, n) in names.iter().enumerate() {
                                ui.selectable_value(&mut idx, i, n);
                            }
                        });
                    self.bind_target = idx;
                }
                ui.separator();
                let vip = self.cfg.cf_dns.domain.trim();
                if vip.is_empty() {
                    ui.label(
                        RichText::new("「更新DNS」发布:(未配置,见设置)")
                            .small()
                            .weak(),
                    );
                } else if let crate::app::CfRecordView::Live(r) = &self.cf_record {
                    ui.label(
                        RichText::new(format!("「更新DNS」发布:{vip} → {}", r.ip))
                            .small()
                            .color(p.ok),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("「更新DNS」发布:{vip}"))
                            .small()
                            .color(p.ok),
                    );
                }
            });
        });
        ui.add_space(8.0);

        // 结果表(克隆数据避免借用冲突)
        let results = self.results.clone();
        let pinned: Vec<Option<String>> =
            self.cfg.domains.iter().map(|d| d.pin_ip.clone()).collect();
        let target = self.bind_target;
        let dim_zero_speed = !self.cfg.speedtest.disable_download;

        card(ui, |ui| {
            table(ui, &[76.0, 64.0, 92.0, 56.0, 224.0])
            .header(28.0, |mut header| {
                header.col(|ui| table_head(ui, p, "IP"));
                header.col(|ui| table_head(ui, p, "延迟 ms"));
                header.col(|ui| table_head(ui, p, "丢包 %"));
                header.col(|ui| table_head(ui, p, "速度 MB/s"));
                header.col(|ui| table_head(ui, p, "地区"));
                header.col(|ui| table_head(ui, p, "操作"));
            })
            .body(|mut body| {
                for r in &results {
                    let is_pinned = pinned
                        .get(target)
                        .map(|pp| pp.as_deref() == Some(r.ip.as_str()))
                        .unwrap_or(false);
                    let dim = dim_zero_speed && r.speed_mb <= 0.0;
                    body.row(28.0, |mut row| {
                        row.col(|ui| {
                            if is_pinned {
                                ui.label(
                                    RichText::new(format!("★ {}", r.ip))
                                        .monospace()
                                        .strong()
                                        .color(p.ok),
                                );
                            } else if dim {
                                ui.label(RichText::new(&r.ip).monospace().weak());
                            } else {
                                ui.label(RichText::new(&r.ip).monospace());
                            }
                        });
                        row.col(|ui| {
                            let t = format!("{:.1}", r.avg_latency_ms);
                            ui.label(maybe_dim(&t, dim));
                        });
                        row.col(|ui| {
                            let t = format!("{:.2}", r.loss_rate);
                            ui.label(maybe_dim(&t, dim));
                        });
                        row.col(|ui| {
                            let t = format!("{:.2}", r.speed_mb);
                            if r.speed_mb > 0.0 {
                                ui.label(RichText::new(t).strong().color(p.ok));
                            } else {
                                ui.label(maybe_dim(&t, true));
                            }
                        });
                        row.col(|ui| {
                            let t = if r.region.is_empty() {
                                "—".to_string()
                            } else {
                                r.region.clone()
                            };
                            ui.label(maybe_dim(&t, dim));
                        });
                        row.col(|ui| {
                            if is_pinned {
                                if styled_button(
                                    ui,
                                    "取消选定",
                                    None,
                                    BtnStyle::OkSoft,
                                    BtnSize::Small,
                                    true,
                                    "取消选定,恢复自动跟随第一名并立即写入 hosts",
                                )
                                .clicked()
                                {
                                    acts.push(Act::ClearPin(target));
                                }
                            } else {
                                if styled_button(
                                    ui,
                                    "写入Hosts",
                                    None,
                                    BtnStyle::Ghost,
                                    BtnSize::Small,
                                    true,
                                    "把该 IP 绑定到上方选中的域名并立即写入 hosts",
                                )
                                .clicked()
                                {
                                    acts.push(Act::PinIp(target, r.ip.clone()));
                                }
                                ui.add_space(4.0);
                                if styled_button(
                                    ui,
                                    "更新DNS",
                                    None,
                                    BtnStyle::Ghost,
                                    BtnSize::Small,
                                    true,
                                    "绑定该 IP + 写入 hosts + 立即发布到 Cloudflare DNS(灰云 A 记录)",
                                )
                                .clicked()
                                {
                                    acts.push(Act::PinIpDns(target, r.ip.clone()));
                                }
                            }
                        });
                    });
                }
            });
        });
    }
}
