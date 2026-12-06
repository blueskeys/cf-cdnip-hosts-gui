//! 域名管理页

use crate::app::{Act, CfApp};
use crate::theme::pal;
use crate::ui::widgets::{
    card, centered_row, page_header, styled_button, table, table_head, BtnSize, BtnStyle,
};
use eframe::egui;
use eframe::egui::{Color32, RichText};

impl CfApp {
    pub(crate) fn ui_domains(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        page_header(
            ui,
            "域名",
            "DOMAINS",
            "程序只维护 hosts 中自己的区块,其他内容不动",
        );

        card(ui, |ui| {
            // 添加行(定高居中:TextEdit / 按钮 / 标签共享中心线)
            centered_row(ui, 28.0, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(76.0, 28.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.label("添加域名");
                    },
                );
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.new_domain)
                        .desired_width(280.0)
                        .hint_text("cc.example.com,回车添加"),
                );
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    acts.push(Act::AddDomain);
                }
                ui.add_space(6.0);
                if styled_button(
                    ui,
                    "添加",
                    None,
                    BtnStyle::Primary,
                    BtnSize::Small,
                    true,
                    "",
                )
                .clicked()
                {
                    acts.push(Act::AddDomain);
                }
            });
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(2.0);

            // 克隆渲染所需数据,避免闭包借用冲突
            let rows: Vec<(String, Option<String>, Option<String>)> = self
                .cfg
                .domains
                .iter()
                .map(|d| {
                    let eff = self
                        .hosts_effective
                        .iter()
                        .find(|(n, _)| n == &d.name)
                        .and_then(|(_, e)| e.clone());
                    (d.name.clone(), d.pin_ip.clone(), eff)
                })
                .collect();
            let best_ip = self.cfg.last_run.best_ip.clone();

            if rows.is_empty() {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("暂无域名").size(15.0).strong());
                    ui.label(
                        RichText::new("在上方输入框添加(如 example.com)")
                            .small()
                            .color(p.muted_fg),
                    );
                });
                ui.add_space(10.0);
                return;
            }

            table(ui, &[130.0, 130.0, 100.0, 160.0])
                .header(28.0, |mut header| {
                    header.col(|ui| table_head(ui, p, "域名"));
                    header.col(|ui| table_head(ui, p, "选定 IP"));
                    header.col(|ui| table_head(ui, p, "当前生效"));
                    header.col(|ui| table_head(ui, p, "状态"));
                    header.col(|ui| table_head(ui, p, "操作"));
                })
                .body(|mut body| {
                    for (i, (name, pin, eff)) in rows.iter().enumerate() {
                        body.row(30.0, |mut row| {
                            row.col(|ui| {
                                ui.label(name);
                            });
                            row.col(|ui| {
                                match pin {
                                    Some(ip) => {
                                        ui.label(RichText::new(ip).monospace());
                                    }
                                    None => {
                                        ui.label(RichText::new("自动(第一名)").weak());
                                    }
                                };
                            });
                            row.col(|ui| {
                                match eff {
                                    Some(e) => {
                                        ui.label(RichText::new(e).monospace());
                                    }
                                    None => {
                                        ui.label(RichText::new("—").weak());
                                    }
                                };
                            });
                            row.col(|ui| {
                                let expected = pin.clone().or_else(|| best_ip.clone());
                                let (txt, color, tip): (&str, Color32, String) =
                                    match (eff, expected) {
                                        (Some(e), Some(x)) if e == &x => {
                                            ("✓ 生效", p.ok, "hosts 已指向期望 IP".into())
                                        }
                                        (Some(e), _) => (
                                            "⚠ 不一致",
                                            p.warn,
                                            format!("hosts 当前指向 {e};点上方「写入 hosts」更新"),
                                        ),
                                        _ => ("未写入", p.muted_fg, "尚未写入 hosts".into()),
                                    };
                                ui.label(RichText::new(txt).color(color)).on_hover_text(tip);
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    if pin.is_some()
                                        && styled_button(
                                            ui,
                                            "清除选定",
                                            None,
                                            BtnStyle::Ghost,
                                            BtnSize::Small,
                                            true,
                                            "",
                                        )
                                        .clicked()
                                    {
                                        acts.push(Act::ClearPin(i));
                                    }
                                    if styled_button(
                                        ui,
                                        "移除",
                                        None,
                                        BtnStyle::Danger,
                                        BtnSize::Small,
                                        true,
                                        "",
                                    )
                                    .clicked()
                                    {
                                        acts.push(Act::RemoveDomain(i));
                                    }
                                });
                            });
                        });
                    }
                });
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "提示:添加/移除域名后,点上方「把结果写入 hosts」生效;「清除选定」会立即写入。",
            )
            .small()
            .color(p.muted_fg),
        );
    }
}
