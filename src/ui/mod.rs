//! 页面分发:概览 / 动作条 / 导航 / 中央页面

pub(crate) mod domains;
pub(crate) mod logs;
pub(crate) mod overview;
pub(crate) mod results;
pub(crate) mod settings;
pub(crate) mod widgets;

use crate::app::{Act, CfApp, Tab};
use eframe::egui;

/// 整体布局:顶部概览 + 动作条,左侧胶囊导航,中央按当前页签分发
pub(crate) fn layout(app: &mut CfApp, ctx: &egui::Context, acts: &mut Vec<Act>) {
    egui::TopBottomPanel::top("overview").show(ctx, |ui| app.ui_overview(ui));
    egui::TopBottomPanel::top("actions").show(ctx, |ui| app.ui_actions(ui, acts));
    egui::SidePanel::left("nav")
        .resizable(false)
        .default_width(148.0)
        .show(ctx, |ui| app.ui_nav(ui, acts));
    egui::CentralPanel::default().show(ctx, |ui| match app.tab {
        Tab::Domains => app.ui_domains(ui, acts),
        Tab::Results => app.ui_results(ui, acts),
        Tab::Settings => app.ui_settings(ui, acts),
        Tab::Logs => app.ui_logs(ui),
    });
}
