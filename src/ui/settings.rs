//! 设置页(三页签:更新 / 测速 / 系统)

use crate::app::{Act, CfApp, CfRecordView, EngineState, SelfUpdateState, SettingsTab};
use crate::scheduler::parse_local_dt;
use crate::theme::pal;
use crate::ui::widgets::{
    card, elev_note, form_row, page_header, seg_tab, styled_button, BtnSize, BtnStyle,
};
use eframe::egui;
use eframe::egui::RichText;

impl CfApp {
    pub(crate) fn ui_settings(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        page_header(ui, "设置", "SETTINGS", "");

        // 内嵌三页签:更新 / 测速 / 系统
        ui.horizontal(|ui| {
            if seg_tab(ui, "更新", self.settings_tab == SettingsTab::Update) {
                self.settings_tab = SettingsTab::Update;
            }
            ui.add_space(4.0);
            if seg_tab(ui, "测速", self.settings_tab == SettingsTab::Speedtest) {
                self.settings_tab = SettingsTab::Speedtest;
            }
            ui.add_space(4.0);
            if seg_tab(ui, "系统", self.settings_tab == SettingsTab::System) {
                self.settings_tab = SettingsTab::System;
            }
        });
        // 页签条基线
        let (line_rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(line_rect, egui::Rounding::same(0.0), p.border);
        ui.add_space(8.0);

        // 按当前页签渲染对应卡片
        match self.settings_tab {
            SettingsTab::Update => self.ui_settings_update(ui, acts),
            SettingsTab::Speedtest => self.ui_settings_speedtest(ui, acts),
            SettingsTab::System => self.ui_settings_system(ui, acts),
        }

        ui.add_space(10.0);
        if styled_button(
            ui,
            "保存设置",
            None,
            BtnStyle::Primary,
            BtnSize::Normal,
            true,
            "",
        )
        .clicked()
        {
            acts.push(Act::SaveConfig);
        }
    }

    /// 更新页签:测速引擎 + 软件更新
    fn ui_settings_update(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        egui::ScrollArea::vertical()
            .id_source("settings_update_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
        card(ui, |ui| {
            ui.label(RichText::new("测速引擎").strong());
            ui.add_space(4.0);
            egui::Grid::new("st_engine")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label(format!(
                        "{} 路径(空 = 自动探测):",
                        crate::cfst_update::cfst_file_name()
                    ));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui_cfst_path).desired_width(380.0),
                    );
                    ui.end_row();

                    ui.label("cfst 探测结果:");
                    match &self.cfst_found {
                        Some(path) => {
                            ui.label(RichText::new(path).color(p.ok));
                        }
                        None => {
                            ui.label(
                                RichText::new("未找到(无法测速,请指定完整路径)").color(p.err),
                            );
                        }
                    };
                    ui.end_row();

                    ui.label("IP 段文件名(相对路径):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cfg.speedtest.ip_file)
                            .desired_width(380.0),
                    );
                    ui.end_row();

                    ui.label("IP 段文件探测:");
                    match &self.ip_found {
                        Some(path) => {
                            ui.label(RichText::new(path).weak());
                        }
                        None => {
                            ui.label(RichText::new("未找到 ip.txt").color(p.err));
                        }
                    };
                    ui.end_row();

                    ui.label("引擎版本:");
                    ui.horizontal(|ui| {
                        match &self.engine_ver {
                            Some(v) => {
                                ui.label(RichText::new(format!("v{v}")).monospace().strong());
                            }
                            None => {
                                ui.label(RichText::new("未知").weak());
                            }
                        }
                        ui.add_space(10.0);
                        let can_check = self.busy.is_none()
                            && matches!(
                                self.engine_state,
                                EngineState::Idle
                                    | EngineState::UpToDate(_)
                                    | EngineState::Available(_)
                                    | EngineState::Failed(_)
                                    | EngineState::Done(_)
                            );
                        if styled_button(
                            ui,
                            "检查更新",
                            None,
                            BtnStyle::Ghost,
                            BtnSize::Normal,
                            can_check,
                            "查询 GitHub 上 cfst 的最新版本",
                        )
                        .clicked()
                        {
                            acts.push(Act::EngineCheck);
                        }
                    });
                    ui.end_row();

                    if !matches!(self.engine_state, EngineState::Idle) {
                        ui.label("更新状态:");
                        ui.horizontal(|ui| {
                            match self.engine_state.clone() {
                                EngineState::Idle => {}
                                EngineState::Checking => {
                                    ui.spinner();
                                    ui.label(RichText::new("查询 GitHub…").weak());
                                }
                                EngineState::UpToDate(tag) => {
                                    ui.label(RichText::new(format!("已是最新({tag})")).color(p.ok));
                                }
                                EngineState::Available(rel) => {
                                    ui.label(
                                        RichText::new(format!("可更新 → {}", rel.tag)).color(p.warn),
                                    );
                                    ui.add_space(6.0);
                                    if styled_button(
                                        ui,
                                        "立即更新",
                                        None,
                                        BtnStyle::Primary,
                                        BtnSize::Normal,
                                        self.busy.is_none(),
                                        "下载官方归档并替换本机 cfst 与 ip.txt(系统目录会弹授权框)",
                                    )
                                    .clicked()
                                    {
                                        acts.push(Act::EngineUpdate);
                                    }
                                }
                                EngineState::Downloading { got, total } => {
                                    let frac = if total > 0 {
                                        got as f32 / total as f32
                                    } else {
                                        0.0
                                    };
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .show_percentage()
                                            .text(format!("{:.1} MB", got as f64 / 1048576.0))
                                            .desired_width(300.0),
                                    );
                                }
                                EngineState::Installing => {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("安装中…(需要授权时会弹出系统密码框)").weak(),
                                    );
                                }
                                EngineState::Failed(e) => {
                                    let msg: String = e.chars().take(60).collect();
                                    ui.label(RichText::new(msg).color(p.err));
                                }
                                EngineState::Done(m) => {
                                    ui.label(RichText::new(m).color(p.ok));
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
            ui.add_space(4.0);
            let elev = elev_note()
                .trim_start_matches('(')
                .trim_end_matches(')');
            ui.label(
                RichText::new(format!(
                    "「检查更新」查询 cfst 官方 GitHub Release;「立即更新」下载官方归档并整体替换\
                     本机的 cfst 与 ip.txt(测速路径指向的文件)。安装到系统目录(如 deb 的 /usr/share)\
                     时{elev};更新期间不能测速。",
                ))
                .small()
                .color(p.muted_fg),
            );
        });
        ui.add_space(8.0);

        card(ui, |ui| {
            ui.label(RichText::new("软件更新").strong());
            ui.add_space(4.0);
            egui::Grid::new("st_self")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("当前版本:");
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .monospace()
                                .strong(),
                        );
                        ui.add_space(10.0);
                        let can_check = self.busy.is_none()
                            && matches!(
                                self.self_state,
                                SelfUpdateState::Idle
                                    | SelfUpdateState::UpToDate(_)
                                    | SelfUpdateState::Available(_)
                                    | SelfUpdateState::Failed(_)
                                    | SelfUpdateState::Done(_)
                            );
                        if styled_button(
                            ui,
                            "检查更新",
                            None,
                            BtnStyle::Ghost,
                            BtnSize::Normal,
                            can_check,
                            "查询 GitHub 上本程序的最新版本",
                        )
                        .clicked()
                        {
                            acts.push(Act::SelfCheck);
                        }
                    });
                    ui.end_row();

                    if !matches!(self.self_state, SelfUpdateState::Idle) {
                        ui.label("更新状态:");
                        ui.horizontal(|ui| {
                            match self.self_state.clone() {
                                SelfUpdateState::Idle => {}
                                SelfUpdateState::Checking => {
                                    ui.spinner();
                                    ui.label(RichText::new("查询 GitHub…").weak());
                                }
                                SelfUpdateState::UpToDate(tag) => {
                                    ui.label(RichText::new(format!("已是最新({tag})")).color(p.ok));
                                }
                                SelfUpdateState::Available(rel) => {
                                    ui.label(
                                        RichText::new(format!("可更新 → {}", rel.tag)).color(p.warn),
                                    );
                                    ui.add_space(6.0);
                                    if styled_button(
                                        ui,
                                        "立即更新",
                                        None,
                                        BtnStyle::Primary,
                                        BtnSize::Normal,
                                        self.busy.is_none(),
                                        "下载发布包并替换本程序(系统目录会弹授权框,重启后生效)",
                                    )
                                    .clicked()
                                    {
                                        acts.push(Act::SelfUpdate);
                                    }
                                }
                                SelfUpdateState::Downloading { got, total } => {
                                    let frac = if total > 0 {
                                        got as f32 / total as f32
                                    } else {
                                        0.0
                                    };
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .show_percentage()
                                            .text(format!("{:.1} MB", got as f64 / 1048576.0))
                                            .desired_width(300.0),
                                    );
                                }
                                SelfUpdateState::Installing => {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("安装中…(需要授权时会弹出系统密码框)").weak(),
                                    );
                                }
                                SelfUpdateState::Failed(e) => {
                                    let msg: String = e.chars().take(60).collect();
                                    ui.label(RichText::new(msg).color(p.err));
                                }
                                SelfUpdateState::Done(m) => {
                                    ui.label(RichText::new(m).color(p.ok));
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
            ui.add_space(4.0);
            let elev = elev_note()
                .trim_start_matches('(')
                .trim_end_matches(')');
            ui.label(
                RichText::new(format!(
                    "「检查更新」查询本程序 GitHub Release;「立即更新」下载发布包并替换本机主程序\
                     (重启后生效)。安装到系统目录(如 Program Files / /usr/bin)时{elev};\
                     更新期间不能测速。",
                ))
                .small()
                .color(p.muted_fg),
            );
        });
            });
    }

    /// 测速页签:测速参数 + Cloudflare DNS
    fn ui_settings_speedtest(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        egui::ScrollArea::vertical()
            .id_source("settings_speedtest_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
        card(ui, |ui| {
            ui.label(RichText::new("测速参数").strong());
            ui.add_space(4.0);
            egui::Grid::new("st_params")
                .num_columns(4)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("平均延迟上限 -tl(ms,0 不限):");
                    ui.add(
                        egui::DragValue::new(&mut self.cfg.speedtest.max_latency_ms)
                            .clamp_range(0..=9999)
                            .suffix(" ms"),
                    );
                    ui.label("下载速度下限 -sl(MB/s,0 不限):");
                    ui.add(
                        egui::DragValue::new(&mut self.cfg.speedtest.min_speed_mb)
                            .clamp_range(0.0..=100.0)
                            .speed(0.1)
                            .suffix(" MB/s"),
                    );
                    ui.end_row();

                    ui.label("结果数量 -p:");
                    ui.add(
                        egui::DragValue::new(&mut self.cfg.speedtest.result_count)
                            .clamp_range(1..=100),
                    );
                    ui.label("单 IP 下载时长 -dt(秒):");
                    ui.add(
                        egui::DragValue::new(&mut self.cfg.speedtest.download_seconds)
                            .clamp_range(1..=60)
                            .suffix(" s"),
                    );
                    ui.end_row();

                    ui.label("只测延迟 -dd(跳过下载测速):");
                    ui.checkbox(&mut self.cfg.speedtest.disable_download, "");
                    ui.label("整体超时(秒):");
                    ui.add(
                        egui::DragValue::new(&mut self.cfg.speedtest.timeout_secs)
                            .clamp_range(60..=3600)
                            .suffix(" s"),
                    );
                    ui.end_row();
                });
        });
        ui.add_space(8.0);

        card(ui, |ui| {
            ui.label(RichText::new("Cloudflare DNS 动态发布").strong());
            ui.add_space(4.0);
            const DNS_LABEL_W: f32 = 100.0;
            form_row(ui, "启用动态发布:", DNS_LABEL_W, 24.0, |ui| {
                ui.checkbox(&mut self.cfg.cf_dns.enabled, "");
            });
            ui.add_space(4.0);
            form_row(ui, "API Token:", DNS_LABEL_W, 28.0, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.ui_cf_token)
                        .password(true)
                        .desired_width(380.0)
                        .hint_text("Cloudflare API Token(建议仅授 Zone.DNS Edit 权限)"),
                );
            });
            ui.add_space(4.0);
            form_row(ui, "发布域名:", DNS_LABEL_W, 28.0, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.cfg.cf_dns.domain)
                        .desired_width(380.0)
                        .hint_text("如 vip.example.com"),
                );
            });
            ui.add_space(4.0);

            form_row(ui, "连接状态:", DNS_LABEL_W, 32.0, |ui| {
                if self.cfg.cf_dns.zone_id.is_some() {
                    ui.label(RichText::new("已验证(Zone 已缓存)").color(p.ok));
                } else {
                    ui.label(RichText::new("未验证").weak());
                }
                if styled_button(
                    ui,
                    "验证连接",
                    None,
                    BtnStyle::Ghost,
                    BtnSize::Normal,
                    true,
                    "校验 Token 有效性并定位发布域名所在 Zone",
                )
                .clicked()
                {
                    acts.push(Act::VerifyCfDns);
                }
                ui.add_space(6.0);
                if styled_button(
                    ui,
                    "更新 DNS",
                    None,
                    BtnStyle::Ghost,
                    BtnSize::Normal,
                    true,
                    "立即把当前最优 IP 发布为发布域名的灰云 A 记录",
                )
                .clicked()
                {
                    acts.push(Act::UpdateCfDns);
                }
            });
            ui.add_space(4.0);

            form_row(ui, "当前记录:", DNS_LABEL_W, 32.0, |ui| {
                let can_query =
                    self.cfg.cf_dns.zone_id.is_some() && !self.cfg.cf_dns.domain.trim().is_empty();
                match &self.cf_record {
                    CfRecordView::Unknown => {
                        ui.label(RichText::new("未查询").weak());
                    }
                    CfRecordView::Missing => {
                        ui.label(RichText::new("无 A 记录(尚未创建)").color(p.warn));
                    }
                    CfRecordView::Live(r) => {
                        let (cloud, color) =
                            if r.proxied { ("橙云", p.warn) } else { ("灰云", p.ok) };
                        ui.label(
                            RichText::new(r.ip.as_str()).monospace().strong().color(color),
                        );
                        ui.label(RichText::new(cloud).small().color(color));
                        if !r.updated.is_empty() {
                            ui.label(
                                RichText::new(format!("· {} 更新", r.updated))
                                    .small()
                                    .color(p.muted_fg),
                            );
                        }
                    }
                    CfRecordView::Failed(e) => {
                        let msg: String = e.chars().take(30).collect();
                        ui.label(RichText::new(format!("查询失败:{msg}")).color(p.err));
                    }
                }
                ui.add_space(6.0);
                if styled_button(
                    ui,
                    "查看记录",
                    None,
                    BtnStyle::Ghost,
                    BtnSize::Normal,
                    can_query,
                    "查询发布域名在 Cloudflare 上的当前 A 记录",
                )
                .clicked()
                {
                    acts.push(Act::FetchCfRecord);
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "写入 hosts 成功后,自动把当前最优 IP 更新为发布域名的灰云 A 记录\
                     (TTL 60,强制不开 Cloudflare 代理);外部工具 dig 该域名即可获得当前优选 IP。\
                     Token 明文保存于本机配置文件。",
                )
                .small()
                .color(p.muted_fg),
            );
        });
            });
    }

    /// 系统页签:自动更新 + 窗口与托盘
    fn ui_settings_system(&mut self, ui: &mut egui::Ui, _acts: &mut Vec<Act>) {
        let p = pal(ui);
        egui::ScrollArea::vertical()
            .id_source("settings_system_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
        card(ui, |ui| {
            ui.label(RichText::new("自动更新(内置定时器)").strong());
            ui.add_space(4.0);
            const SCHED_LABEL_W: f32 = 110.0;
            form_row(ui, "启用自动更新:", SCHED_LABEL_W, 24.0, |ui| {
                ui.checkbox(&mut self.cfg.schedule.enabled, "");
            });
            ui.add_space(4.0);
            form_row(ui, "间隔(分钟):", SCHED_LABEL_W, 26.0, |ui| {
                ui.add(
                    egui::DragValue::new(&mut self.cfg.schedule.interval_minutes)
                        .clamp_range(10..=10080)
                        .speed(5)
                        .suffix(" min"),
                );
            });
            ui.add_space(4.0);
            form_row(ui, "上次更新:", SCHED_LABEL_W, 22.0, |ui| {
                match self.cfg.last_run.at.as_deref().and_then(parse_local_dt) {
                    Some(t) => {
                        let f = if t.date_naive() == chrono::Local::now().date_naive() {
                            "%H:%M"
                        } else {
                            "%m-%d %H:%M"
                        };
                        ui.label(RichText::new(t.format(f).to_string()).color(p.muted_fg));
                    }
                    None => {
                        ui.label(RichText::new("—").weak());
                    }
                }
            });
            ui.add_space(4.0);
            form_row(ui, "下次自动更新:", SCHED_LABEL_W, 22.0, |ui| {
                if !self.cfg.schedule.enabled {
                    ui.label(RichText::new("未启用").weak());
                } else if self.cfg.domains.is_empty() {
                    ui.label(RichText::new("不会执行(域名列表为空)").color(p.warn));
                } else {
                    match self.last_auto_at {
                        Some(t) => {
                            let next = t
                                + chrono::Duration::minutes(
                                    self.cfg.schedule.interval_minutes.max(1) as i64,
                                );
                            let f = if next.date_naive() == chrono::Local::now().date_naive() {
                                "%H:%M"
                            } else {
                                "%m-%d %H:%M"
                            };
                            ui.label(RichText::new(next.format(f).to_string()).color(p.ok));
                        }
                        None => {
                            ui.label(RichText::new("即将执行").color(p.ok));
                        }
                    }
                }
            });
            ui.add_space(4.0);
            let elev_clause = if cfg!(target_os = "windows") {
                "未以管理员运行时会弹 UAC。"
            } else if cfg!(target_os = "macos") {
                "写入时会弹出管理员授权窗口。"
            } else {
                "写入时会弹出 pkexec 授权窗口。"
            };
            ui.label(
                RichText::new(format!(
                    "到点自动执行:测速 → 写入 hosts → 更新 Cloudflare DNS(与「一键测速并更新」\
                     相同链路)。定时器内置于程序,跨平台、无需注册系统计划任务,但需保持本程序运行;\
                     到点时若正忙则顺延至空闲。写入 hosts 需要权限,{elev_clause}"
                ))
                .small()
                .color(p.muted_fg),
            );
        });
        ui.add_space(8.0);

        card(ui, |ui| {
            ui.label(RichText::new("窗口与托盘").strong());
            ui.add_space(4.0);
            form_row(ui, "关闭窗口时最小化到托盘:", 190.0, 24.0, |ui| {
                ui.checkbox(&mut self.cfg.close_to_tray, "");
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "开启后点窗口关闭按钮不退出程序,收进系统托盘继续定时更新;\
                     「退出」才真正结束。\
                     Linux:GNOME 需 AppIndicator 扩展才有托盘(未检测到托盘时关窗仍会直接退出);\
                     GNOME Wayland 下关窗 = 最小化,从任务栏/程序坞点击恢复;\
                     KDE 等经 XWayland 运行,关窗完全隐藏且托盘可直接唤回。",
                )
                .small()
                .color(p.muted_fg),
            );
        });
            });
    }
}
