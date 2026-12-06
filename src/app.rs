//! egui 界面(v4 设计系统版,依据 design-system/cf-hosts-gui/MASTER.md):
//!   - 语义色 token(深/浅双主题):深海军蓝分层(bg/panel/card)+ 状态绿 accent
//!   - 矢量单线图标(16px/1.6px 描边,同族),替代 emoji 图标
//!   - 卡片化布局 + 8px 间距节奏 + 统一字号阶梯(13/14/15/18/20,YaHei UI 子集)
//!   - 概览(两行)→ 动作条(按钮+动画进度)→ 胶囊导航 → 页面卡片
//!
//! 测速与 hosts 写入都在后台线程执行,经 mpsc 事件驱动 UI 重绘,不阻塞界面。
//!
//! 模块划分:CfApp 状态与事件泵/动作处理在本文件;页面渲染在 `ui/`;
//! 主题 token 在 `theme`;矢量图标在 `icons`;后台调度在 `scheduler`。

use crate::config::{Config, DomainEntry};
use crate::hosts::{WriteJob, WriteMode, WriteOutcome};
use crate::icons::window_icon;
use crate::logger::Logger;
use crate::privilege;
use crate::scheduler::{
    parse_local_dt, spawn_scheduler, SchedSig, JOB_BUSY, LAST_AUTO_SECS, SCHED_SIG,
};
use crate::speedtest::{self, SpeedtestEvent, SpeedtestResult};
use crate::theme::apply_visuals;
use crate::{bindings, meta_line};
use eframe::egui;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::Instant;

/// 后台线程 → UI 的事件
pub(crate) enum AppEvent {
    Speedtest(SpeedtestEvent),
    WriteDone(WriteOutcome),
    /// Cloudflare DNS 发布/验证完成;附带解析出的 zone_id(用于缓存)与发布的 IP(验证时为 None)
    CfDnsDone(WriteOutcome, Option<String>, Option<String>),
    /// 当前 A 记录查询完成(Ok(None) = 记录不存在)
    CfRecordFetched(Result<Option<crate::cfapi::CfRecord>, String>),
    /// 本地 cfst 版本探测完成(启动后台线程;None = 探测失败)
    EngineLocalVer(Option<String>),
    /// GitHub 最新版本查询完成
    EngineChecked(Result<crate::cfst_update::RemoteRelease, String>),
    /// 引擎包下载进度(got, total;total 未知 = 0)
    EngineProgress(u64, u64),
    /// 引擎包下载解包完成(Ok = 解包目录)
    EnginePackaged(Result<std::path::PathBuf, String>),
    /// 引擎安装(含按需提权)完成;Ok = 新版本号
    EngineInstalled(Result<String, String>),
    /// GitHub 上本程序最新版本查询完成
    SelfChecked(Result<crate::cfst_update::RemoteRelease, String>),
    /// 软件更新包下载进度(got, total;total 未知 = 0)
    SelfProgress(u64, u64),
    /// 软件更新包下载解包完成(Ok = (解包目录, 期望版本号))
    SelfPackaged(Result<(std::path::PathBuf, String), String>),
    /// 软件自身安装(含按需提权)完成;Ok = 新版本号
    SelfInstalled(Result<String, String>),
    /// 定时自动链路完成(测速/写 hosts/发布 DNS 可能部分缺席):
    /// 链路线程已写日志并持久化 cfg,UI 在下一帧同步结果与状态
    /// (窗口隐藏期间 egui 停帧,同步顺延到窗口恢复后的第一帧)
    AutoDone {
        results: Option<Vec<SpeedtestResult>>,
        write: Option<WriteOutcome>,
        dns: Option<WriteOutcome>,
        /// DNS 发布中新解析并缓存的 zone_id
        zone_cached: Option<String>,
        /// 发布成功的 IP(None = 未发布/失败)
        dns_ip: Option<String>,
        /// 写 hosts 成功后落盘的 last_run(供 UI 内存镜像同步)
        last_run: Option<crate::config::LastRun>,
    },
}

/// 设置页「测速引擎更新」的状态机
#[derive(Clone)]
pub(crate) enum EngineState {
    /// 初始(尚未检查)
    Idle,
    Checking,
    /// 已是最新(附 tag)
    UpToDate(String),
    /// 有新版本可更新
    Available(crate::cfst_update::RemoteRelease),
    /// 下载中(已收到字节 / 总字节,未知 = 0)
    Downloading {
        got: u64,
        total: u64,
    },
    /// 安装中(可能等待用户在授权框输入密码)
    Installing,
    /// 检查/更新失败信息
    Failed(String),
    /// 更新成功信息
    Done(String),
}

/// 设置页「软件更新」的状态机(与 EngineState 同构,目标是本程序自身)
#[derive(Clone)]
pub(crate) enum SelfUpdateState {
    /// 初始(尚未检查)
    Idle,
    Checking,
    /// 已是最新(附 tag)
    UpToDate(String),
    /// 有新版本可更新
    Available(crate::cfst_update::RemoteRelease),
    /// 下载中(已收到字节 / 总字节,未知 = 0)
    Downloading {
        got: u64,
        total: u64,
    },
    /// 安装中(可能等待用户在授权框输入密码)
    Installing,
    /// 检查/更新失败信息
    Failed(String),
    /// 更新成功信息(附提示文案)
    Done(String),
}

/// 设置页「当前记录」行的展示状态
pub(crate) enum CfRecordView {
    /// 未查询过(启动初始态)
    Unknown,
    /// 查询成功但记录不存在
    Missing,
    /// 查询成功:Cloudflare 侧现值
    Live(crate::cfapi::CfRecord),
    /// 查询失败(Token 过期/网络等)
    Failed(String),
}

/// UI 收集的待执行动作(点击后在面板闭包外统一处理,避开借用冲突)
pub(crate) enum Act {
    StartTest {
        auto_apply: bool,
    },
    ApplyNow,
    RestoreAll,
    AddDomain,
    RemoveDomain(usize),
    PinIp(usize, String),
    /// 选定并写入 hosts,同时强制更新 Cloudflare DNS(不受 enabled 开关限制)
    PinIpDns(usize, String),
    ClearPin(usize),
    SaveConfig,
    VerifyCfDns,
    UpdateCfDns,
    /// 查询发布域名当前 A 记录(设置页「查看记录」)
    FetchCfRecord,
    /// 设置页「测速引擎」:查询 GitHub 最新版本
    EngineCheck,
    /// 设置页「测速引擎」:下载并安装最新版
    EngineUpdate,
    /// 设置页「软件更新」:查询 GitHub 上本程序最新版本
    SelfCheck,
    /// 设置页「软件更新」:下载并安装最新版(替换运行中的主程序)
    SelfUpdate,
    ToggleTheme,
}

/// dispatch_write 的 DNS 发布模式
enum DnsMode {
    /// 不发布(还原操作)
    Off,
    /// 启用动态发布时才发布(常规绑定写入)
    Auto,
    /// 强制发布(行内「更新DNS」按钮,只需 Token/域名已配置)
    Force,
}

#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Tab {
    Domains,
    Results,
    Settings,
    Logs,
}

/// 测速结果页内嵌页签:结果列表 / 运行输出(各占整页高度)
#[derive(PartialEq, Clone, Copy)]
pub(crate) enum ResultsTab {
    List,
    Output,
}

/// 设置页内嵌页签:更新 / 测速 / 系统
#[derive(PartialEq, Clone, Copy)]
pub(crate) enum SettingsTab {
    Update,
    Speedtest,
    System,
}

/// cfst 阶段进度(phase 0=延迟 1=下载;note 如 "可用: 55")
pub(crate) struct ProgInfo {
    pub(crate) phase: u8,
    pub(crate) done: u32,
    pub(crate) total: u32,
    pub(crate) note: String,
}

pub struct CfApp {
    pub(crate) cfg: Config,
    pub(crate) log: Logger,
    pub(crate) tab: Tab,
    pub(crate) busy: Option<String>,
    pub(crate) stage: String,
    pub(crate) output_lines: Vec<String>,
    pub(crate) results: Vec<SpeedtestResult>,
    auto_apply: bool,
    pub(crate) test_start: Option<Instant>,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
    /// (域名, hosts 中当前生效 IP)
    pub(crate) hosts_effective: Vec<(String, Option<String>)>,
    pub(crate) new_domain: String,
    pub(crate) bind_target: usize,
    pub(crate) status_msg: String,
    pub(crate) cfst_found: Option<String>,
    pub(crate) ip_found: Option<String>,
    /// 内置定时器:上次自动执行时刻(chrono 本地时间,跨重启从 last_run.at 恢复)
    pub(crate) last_auto_at: Option<chrono::DateTime<chrono::Local>>,
    /// 设置页的 cfst 路径编辑镜像(空 = 自动探测)
    pub(crate) ui_cfst_path: String,
    /// 设置页的 Cloudflare API Token 编辑镜像(密码框;空 = 未配置)
    pub(crate) ui_cf_token: String,
    /// 设置页「当前记录」行:Cloudflare 侧 A 记录现值回显
    pub(crate) cf_record: CfRecordView,
    /// 测速结果页内嵌页签
    pub(crate) results_tab: ResultsTab,
    /// 设置页内嵌页签
    pub(crate) settings_tab: SettingsTab,
    /// 空闲计时起点与工作集修剪标记(空闲内存优化)
    idle_since: Instant,
    /// 测速阶段进度(来自 cfst 进度条解析);None = 无进度数据(显示活跃动画)
    pub(crate) prog: Option<ProgInfo>,
    ws_trimmed: bool,
    /// 本地 cfst 版本号(无 v 前缀;None = 探测失败/未找到)
    pub(crate) engine_ver: Option<String>,
    /// 「测速引擎更新」状态机
    pub(crate) engine_state: EngineState,
    /// 「软件更新」状态机
    pub(crate) self_state: SelfUpdateState,
}

impl CfApp {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let mut cfg = Config::load();
        let cfst_found = speedtest::resolve_cfst(&cfg).map(|p| p.display().to_string());
        let ip_found = speedtest::resolve_ip_file(&cfg).map(|p| p.display().to_string());
        let ui_cfst_path = cfg.speedtest.cfst_path.clone().unwrap_or_default();
        let ui_cf_token = cfg.cf_dns.api_token.clone();

        // 启动时从磁盘恢复上次测速结果(重启 GUI 不丢失,可直接「写入 hosts」)
        let mut restored = 0usize;
        let mut results: Vec<SpeedtestResult> = Vec::new();
        let csv = speedtest::result_csv_path();
        if let Ok(mut v) = speedtest::parse_csv(&csv) {
            if !v.is_empty() {
                v.truncate(cfg.speedtest.result_count.max(1) as usize);
                restored = v.len();
                let at = std::fs::metadata(&csv)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(|t| {
                        let dt: chrono::DateTime<chrono::Local> = t.into();
                        dt.format("%Y-%m-%d %H:%M").to_string()
                    });
                let best = v[0].clone();
                cfg.last_run = crate::config::LastRun {
                    best_ip: Some(best.ip.clone()),
                    best_latency_ms: Some(best.avg_latency_ms),
                    best_speed_mb: Some(best.speed_mb),
                    best_region: Some(best.region.clone()),
                    result_count: restored,
                    at,
                };
                let _ = cfg.save();
                results = v;
            }
        }

        // 内置定时器:以上次成功运行时间为基准恢复周期(重启不重置)
        let last_auto_at = cfg.last_run.at.as_deref().and_then(parse_local_dt);
        // 「当前记录」优先用本地保存的上次发布 IP,无需启动就查 API
        let cf_record = cfg
            .cf_dns
            .last_ip
            .clone()
            .map_or(CfRecordView::Unknown, |ip| {
                CfRecordView::Live(crate::cfapi::CfRecord {
                    ip,
                    proxied: false,
                    updated: cfg.cf_dns.last_at.clone().unwrap_or_default(),
                })
            });
        let mut app = Self {
            cfg,
            log: Logger::new(),
            tab: Tab::Domains,
            busy: None,
            stage: String::new(),
            output_lines: Vec::new(),
            results,
            auto_apply: false,
            test_start: None,
            tx,
            rx,
            hosts_effective: Vec::new(),
            new_domain: String::new(),
            bind_target: 0,
            status_msg: String::new(),
            cfst_found,
            ip_found,
            last_auto_at,
            ui_cfst_path,
            ui_cf_token,
            cf_record,
            results_tab: ResultsTab::List,
            settings_tab: SettingsTab::Update,
            idle_since: Instant::now(),
            ws_trimmed: false,
            prog: None,
            engine_ver: None,
            engine_state: EngineState::Idle,
            self_state: SelfUpdateState::Idle,
        };
        app.refresh_hosts_status();
        app.log.info("CF Hosts GUI 启动");
        if app.cfg.schedule.enabled && app.cfg.domains.is_empty() {
            app.log
                .warn("定时更新已启用,但域名列表为空,自动任务不会执行;请先在「域名」页添加域名");
        }
        if restored > 0 {
            app.log.info(format!(
                "已恢复上次测速结果 {restored} 条(最优 {},可直接「写入 hosts」)",
                app.results[0].ip
            ));
        }
        // 本地 cfst 版本探测放后台(cfst -v 首行即版本;避免极端情况阻塞启动)
        if let Some(p) = speedtest::resolve_cfst(&app.cfg) {
            let tx = app.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(AppEvent::EngineLocalVer(crate::cfst_update::query_version(
                    &p,
                )));
            });
        }
        // 定时器基准:以上次成功运行时间恢复(重启不重置);启动后台调度线程
        // (调度与 UI 帧解耦:Wayland 最小化停帧时定时任务照常触发)
        LAST_AUTO_SECS.store(
            app.last_auto_at.map(|t| t.timestamp()).unwrap_or(0),
            Ordering::SeqCst,
        );
        spawn_scheduler(app.log.clone(), app.tx.clone());
        app
    }

    fn refresh_hosts_status(&mut self) {
        let content = std::fs::read_to_string(crate::hosts::hosts_path()).unwrap_or_default();
        self.hosts_effective = self
            .cfg
            .domains
            .iter()
            .map(|d| {
                (
                    d.name.clone(),
                    crate::hosts::effective_ip(&content, &d.name),
                )
            })
            .collect();
    }

    // ---------- 事件泵 ----------

    fn pump_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                AppEvent::Speedtest(SpeedtestEvent::Stage(s)) => {
                    self.stage.clone_from(&s);
                    self.log.info(format!("[cfst] {s}"));
                }
                AppEvent::Speedtest(SpeedtestEvent::Progress {
                    phase,
                    done,
                    total,
                    note,
                }) => {
                    if let Some(pr) = self.prog.as_mut() {
                        pr.phase = phase;
                        pr.done = done;
                        pr.total = total;
                        pr.note = note;
                    } else {
                        self.prog = Some(ProgInfo {
                            phase,
                            done,
                            total,
                            note,
                        });
                    }
                }
                AppEvent::Speedtest(SpeedtestEvent::Line(l)) => {
                    self.output_lines.push(l);
                    if self.output_lines.len() > 400 {
                        let d = self.output_lines.len() - 400;
                        self.output_lines.drain(0..d);
                    }
                }
                AppEvent::Speedtest(SpeedtestEvent::Done(v)) => {
                    self.busy_end();
                    self.test_start = None;
                    self.prog = None;
                    // 测完自动切回「结果列表」
                    self.results_tab = ResultsTab::List;
                    let best = v[0].clone();
                    self.results = v;
                    self.cfg.last_run = crate::config::LastRun {
                        best_ip: Some(best.ip.clone()),
                        best_latency_ms: Some(best.avg_latency_ms),
                        best_speed_mb: Some(best.speed_mb),
                        best_region: Some(best.region.clone()),
                        result_count: self.results.len(),
                        at: Some(chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()),
                    };
                    let _ = self.cfg.save();
                    self.log.info(format!(
                        "测速完成:最优 {} ({:.1}ms / {:.2}MB/s {})",
                        best.ip, best.avg_latency_ms, best.speed_mb, best.region
                    ));
                    self.status_msg = format!(
                        "测速完成:最优 {}({:.0}ms / {:.1}MB/s {})",
                        best.ip, best.avg_latency_ms, best.speed_mb, best.region
                    );
                    if self.auto_apply {
                        self.apply_now(ctx);
                    }
                }
                AppEvent::Speedtest(SpeedtestEvent::Failed(e)) => {
                    self.busy_end();
                    self.test_start = None;
                    self.prog = None;
                    self.log.error(format!("测速失败: {e}"));
                    self.status_msg = format!("测速失败:{e}");
                }
                AppEvent::WriteDone(o) => {
                    self.busy_end();
                    self.refresh_hosts_status();
                    if o.ok {
                        self.log.info(&o.message);
                    } else {
                        self.log.error(&o.message);
                    }
                    self.status_msg = if o.ok {
                        format!("✓ {}", o.message)
                    } else {
                        format!("✗ {}", o.message)
                    };
                }
                AppEvent::CfDnsDone(o, zone, ip) => {
                    self.busy_end();
                    // 缓存 zone_id,后续发布少 1-2 次 API 查询
                    if let Some(z) = zone {
                        if self.cfg.cf_dns.zone_id.as_deref() != Some(z.as_str()) {
                            self.cfg.cf_dns.zone_id = Some(z);
                            let _ = self.cfg.save();
                        }
                    }
                    if o.ok {
                        self.log.info(&o.message);
                        match ip {
                            // 发布成功:IP 直接本地持久化并回显,不额外查 API
                            Some(ip) => {
                                let at = chrono::Local::now().format("%m-%d %H:%M").to_string();
                                self.cfg.cf_dns.last_ip = Some(ip.clone());
                                self.cfg.cf_dns.last_at = Some(at.clone());
                                let _ = self.cfg.save();
                                self.cf_record = CfRecordView::Live(crate::cfapi::CfRecord {
                                    ip,
                                    proxied: false,
                                    updated: at,
                                });
                            }
                            // 验证连接:回查一次 Cloudflare 侧真实值
                            None => self.fetch_cf_record_async(ctx),
                        }
                    } else {
                        self.log.error(&o.message);
                    }
                    self.status_msg = if o.ok {
                        format!("✓ {}", o.message)
                    } else {
                        format!("✗ {}", o.message)
                    };
                }
                AppEvent::CfRecordFetched(r) => match r {
                    Ok(rec) => {
                        self.cf_record = if let Some(rec) = rec {
                            CfRecordView::Live(rec)
                        } else {
                            CfRecordView::Missing
                        };
                    }
                    Err(e) => {
                        self.cf_record = CfRecordView::Failed(e.clone());
                        self.status_msg = format!("✗ 查询记录失败:{e}");
                    }
                },
                AppEvent::EngineLocalVer(v) => self.engine_ver = v,
                AppEvent::EngineChecked(r) => match r {
                    Ok(rel) => {
                        let local = self.engine_ver.as_deref().unwrap_or("0");
                        if crate::cfst_update::version_cmp(local, &rel.version)
                            == std::cmp::Ordering::Less
                        {
                            self.log.info(format!(
                                "测速引擎有新版本:{} → {}({})",
                                self.engine_ver.as_deref().unwrap_or("未知"),
                                rel.tag,
                                rel.asset_name
                            ));
                            self.engine_state = EngineState::Available(rel);
                        } else {
                            self.log.info(format!("测速引擎已是最新({})", rel.tag));
                            self.engine_state = EngineState::UpToDate(rel.tag);
                        }
                    }
                    Err(e) => {
                        self.log.error(format!("检查测速引擎更新失败: {e}"));
                        self.engine_state = EngineState::Failed(e);
                    }
                },
                AppEvent::EngineProgress(got, total) => {
                    if let EngineState::Downloading { got: g, total: t } = &mut self.engine_state {
                        *g = got;
                        *t = total;
                    }
                }
                AppEvent::EnginePackaged(r) => match r {
                    Ok(src) => {
                        self.engine_state = EngineState::Installing;
                        self.spawn_engine_install(src, ctx);
                    }
                    Err(e) => {
                        self.busy_end();
                        self.log.error(format!("下载测速引擎失败: {e}"));
                        self.engine_state = EngineState::Failed(e);
                    }
                },
                AppEvent::EngineInstalled(r) => {
                    self.busy_end();
                    match r {
                        Ok(ver) => {
                            self.engine_ver = Some(ver.clone());
                            let msg = format!("✓ 测速引擎已更新到 v{ver}");
                            self.log.info(&msg);
                            self.engine_state = EngineState::Done(msg);
                            self.status_msg = format!("测速引擎已更新到 v{ver},下次测速生效");
                        }
                        Err(e) => {
                            self.log.error(format!("测速引擎更新失败: {e}"));
                            self.engine_state = EngineState::Failed(e);
                        }
                    }
                }
                AppEvent::SelfChecked(r) => match r {
                    Ok(rel) => {
                        let local = env!("CARGO_PKG_VERSION");
                        if crate::cfst_update::version_cmp(local, &rel.version)
                            == std::cmp::Ordering::Less
                        {
                            self.log.info(format!(
                                "软件有新版本:v{local} → {}({})",
                                rel.tag, rel.asset_name
                            ));
                            self.self_state = SelfUpdateState::Available(rel);
                        } else {
                            self.log.info(format!("软件已是最新({})", rel.tag));
                            self.self_state = SelfUpdateState::UpToDate(rel.tag);
                        }
                    }
                    Err(e) => {
                        self.log.error(format!("检查软件更新失败: {e}"));
                        self.self_state = SelfUpdateState::Failed(e);
                    }
                },
                AppEvent::SelfProgress(got, total) => {
                    if let SelfUpdateState::Downloading { got: g, total: t } = &mut self.self_state
                    {
                        *g = got;
                        *t = total;
                    }
                }
                AppEvent::SelfPackaged(r) => match r {
                    Ok((src, ver)) => {
                        self.self_state = SelfUpdateState::Installing;
                        self.spawn_self_install(src, ver, ctx);
                    }
                    Err(e) => {
                        self.busy_end();
                        self.log.error(format!("下载软件更新失败: {e}"));
                        self.self_state = SelfUpdateState::Failed(e);
                    }
                },
                AppEvent::SelfInstalled(r) => {
                    self.busy_end();
                    match r {
                        Ok(ver) => {
                            let msg = format!("✓ 软件已更新到 v{ver},重启后生效");
                            self.log.info(&msg);
                            self.self_state = SelfUpdateState::Done(msg);
                            self.status_msg = format!("软件已更新到 v{ver},重启程序后生效");
                        }
                        Err(e) => {
                            self.log.error(format!("软件更新失败: {e}"));
                            self.self_state = SelfUpdateState::Failed(e);
                        }
                    }
                }
                AppEvent::AutoDone {
                    results,
                    write,
                    dns,
                    zone_cached,
                    dns_ip,
                    last_run,
                } => {
                    // 定时链路结果同步(链路线程已写日志并持久化 cfg,这里补 UI 状态;
                    // 全部置位字段都是「链路实际发生过的动作」,缺席则不动对应状态)
                    let mut dirty = false;
                    let had_results = results.is_some();
                    if let Some(v) = results {
                        self.results = v;
                        self.results_tab = ResultsTab::List;
                    }
                    if let Some(lr) = last_run {
                        self.cfg.last_run = lr;
                        dirty = true;
                    }
                    if let Some(z) = zone_cached {
                        if self.cfg.cf_dns.zone_id.as_deref() != Some(z.as_str()) {
                            self.cfg.cf_dns.zone_id = Some(z);
                            dirty = true;
                        }
                    }
                    if let Some(o) = &write {
                        self.refresh_hosts_status();
                        self.status_msg = if o.ok {
                            format!("✓ {}", o.message)
                        } else {
                            format!("✗ {}", o.message)
                        };
                    }
                    if let (Some(o), Some(ip)) = (&dns, &dns_ip) {
                        if o.ok {
                            // 发布成功:IP 本地持久化并回显(与手动链路 CfDnsDone 一致)
                            let at = chrono::Local::now().format("%m-%d %H:%M").to_string();
                            self.cfg.cf_dns.last_ip = Some(ip.clone());
                            self.cfg.cf_dns.last_at = Some(at.clone());
                            self.cf_record = CfRecordView::Live(crate::cfapi::CfRecord {
                                ip: ip.clone(),
                                proxied: false,
                                updated: at,
                            });
                            dirty = true;
                        }
                    }
                    if write.is_none() && !had_results {
                        self.status_msg = "定时自动更新失败(测速未出结果),详见日志页".into();
                    }
                    if dirty {
                        let _ = self.cfg.save();
                    }
                }
            }
        }
    }

    /// 安装刚下载解包好的新引擎(后台线程):目标目录可直接写时就地替换,
    /// 否则提权 helper(pkexec/UAC);完成后回读版本做安装校验。
    fn spawn_engine_install(&mut self, src: std::path::PathBuf, ctx: &egui::Context) {
        let Some(cfst) = self.cfst_found.clone() else {
            self.busy_end();
            self.engine_state = EngineState::Failed("未找到 cfst,无法确定安装位置".into());
            return;
        };
        let Some(target_dir) = std::path::Path::new(&cfst)
            .parent()
            .map(|d| d.to_path_buf())
        else {
            self.busy_end();
            self.engine_state = EngineState::Failed("cfst 路径异常,无法确定安装目录".into());
            return;
        };
        let tx = self.tx.clone();
        let ectx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<String, String> {
                // 安装前记录解包内新引擎的版本,安装后回读校验
                let ver_expected = crate::cfst_update::query_version(
                    &src.join(crate::cfst_update::cfst_file_name()),
                )
                .ok_or("解包目录中的 cfst 无法运行")?;
                if crate::cfst_update::dir_writable(&target_dir) {
                    crate::cfst_update::install_from(&src, &target_dir)?;
                } else {
                    crate::privilege::elevate_update_cfst(&src, &target_dir)?;
                }
                let ver_now = crate::cfst_update::query_version(
                    &target_dir.join(crate::cfst_update::cfst_file_name()),
                )
                .ok_or("安装后无法探测 cfst 版本")?;
                if ver_now != ver_expected {
                    return Err(format!(
                        "安装校验失败(期望 v{ver_expected},实际 v{ver_now})"
                    ));
                }
                Ok(ver_now)
            };
            let result = run();
            if let Some(tmp) = src.parent() {
                let _ = std::fs::remove_dir_all(tmp);
            }
            let _ = tx.send(AppEvent::EngineInstalled(result));
            ectx.request_repaint();
        });
    }

    /// 安装刚下载解包好的新主程序(后台线程):目标目录可直接写时就地替换,
    /// 否则提权 helper(pkexec/UAC);完成后运行新程序的 `--version` 做安装校验
    /// (旧版发布包尚无 --version 时 probe 返回 None,回退用期望版本号)。
    fn spawn_self_install(
        &mut self,
        src: std::path::PathBuf,
        expect_ver: String,
        ctx: &egui::Context,
    ) {
        let Some(exe) = std::env::current_exe().ok() else {
            self.busy_end();
            self.self_state = SelfUpdateState::Failed("无法定位主程序路径".into());
            return;
        };
        let Some(target_dir) = exe.parent().map(|d| d.to_path_buf()) else {
            self.busy_end();
            self.self_state = SelfUpdateState::Failed("主程序路径异常,无法确定安装目录".into());
            return;
        };
        let tx = self.tx.clone();
        let ectx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<String, String> {
                if crate::cfst_update::dir_writable(&target_dir) {
                    crate::self_update::install_from(&src, &target_dir)?;
                } else {
                    crate::privilege::elevate_update_self(&src, &target_dir)?;
                }
                // 安装后运行新程序探测版本校验(看门狗兜底,不会阻塞)
                let new_exe = target_dir.join(crate::self_update::exe_name());
                match crate::self_update::probe_version(&new_exe) {
                    Some(ver) => Ok(ver),
                    None => Ok(expect_ver),
                }
            };
            let result = run();
            if let Some(tmp) = src.parent() {
                let _ = std::fs::remove_dir_all(tmp);
            }
            let _ = tx.send(AppEvent::SelfInstalled(result));
            ectx.request_repaint();
        });
    }

    /// busy 置位:同步镜像到 JOB_BUSY(调度线程可见,防定时与手动任务撞车)
    fn busy_start(&mut self, label: impl Into<String>) {
        self.busy = Some(label.into());
        JOB_BUSY.store(true, Ordering::SeqCst);
    }
    /// busy 清零:同步镜像到 JOB_BUSY
    fn busy_end(&mut self) {
        self.busy = None;
        JOB_BUSY.store(false, Ordering::SeqCst);
    }
    /// UI 统一忙判定:手动任务进行中,或后台定时链路在跑
    /// (定时链路在独立线程,self.busy 看不到它,必须查 JOB_BUSY)
    pub(crate) fn busy_blocked(&self) -> bool {
        self.busy.is_some() || JOB_BUSY.load(Ordering::SeqCst)
    }

    // ---------- 动作处理 ----------

    fn handle(&mut self, ctx: &egui::Context, act: Act) {
        match act {
            Act::StartTest { auto_apply } => self.start_speedtest(ctx, auto_apply),
            Act::ApplyNow => self.apply_now(ctx),
            Act::RestoreAll => {
                if self.busy_blocked() {
                    return;
                }
                let job = WriteJob {
                    mode: WriteMode::RemoveAll,
                    entries: vec![],
                    meta: String::new(),
                };
                self.log.info("请求还原:移除管理区块");
                self.dispatch_write(ctx, job, "还原 hosts", DnsMode::Off);
            }
            Act::FetchCfRecord => {
                self.sync_cf_token();
                if self.cfg.cf_dns.zone_id.is_none() {
                    self.status_msg = "请先「验证连接」定位 Zone".into();
                    return;
                }
                self.fetch_cf_record_async(ctx);
            }
            Act::ToggleTheme => {
                self.cfg.dark_mode = !self.cfg.dark_mode;
                let _ = self.cfg.save();
                apply_visuals(ctx, self.cfg.dark_mode);
                self.log.info(format!(
                    "主题切换为{}",
                    if self.cfg.dark_mode {
                        "深色"
                    } else {
                        "浅色"
                    }
                ));
            }
            Act::AddDomain => {
                let name = self.new_domain.trim().to_string();
                if name.is_empty() || name.contains(char::is_whitespace) || !name.contains('.') {
                    self.status_msg = "域名格式不正确(应如 cc.example.com)".into();
                    return;
                }
                if self
                    .cfg
                    .domains
                    .iter()
                    .any(|d| d.name.eq_ignore_ascii_case(&name))
                {
                    self.status_msg = format!("域名已存在:{name}");
                    return;
                }
                self.cfg.domains.push(DomainEntry { name, pin_ip: None });
                self.new_domain.clear();
                let _ = self.cfg.save();
                self.refresh_hosts_status();
                self.status_msg = "域名已添加;测速并写入后生效".into();
                self.log.info(&self.status_msg);
            }
            Act::RemoveDomain(i) => {
                if let Some(d) = self.cfg.domains.get(i).cloned() {
                    self.cfg.domains.remove(i);
                    let _ = self.cfg.save();
                    self.refresh_hosts_status();
                    if self.bind_target >= self.cfg.domains.len() {
                        self.bind_target = self.cfg.domains.len().saturating_sub(1);
                    }
                    self.status_msg = format!("已移除 {};重新写入 hosts 可清掉它的记录", d.name);
                    self.log.info(&self.status_msg);
                }
            }
            Act::PinIp(i, ip) => {
                if let Some(d) = self.cfg.domains.get_mut(i) {
                    d.pin_ip = Some(ip);
                }
                let _ = self.cfg.save();
                let job = WriteJob {
                    mode: WriteMode::Replace,
                    entries: bindings(&self.cfg, &self.results),
                    meta: meta_line(&self.results[0]),
                };
                self.dispatch_write(ctx, job, "写入Hosts", DnsMode::Auto);
                self.status_msg = "已选定 IP,正在写入 hosts…".into();
                self.log.info(&self.status_msg);
            }
            Act::PinIpDns(i, ip) => {
                let token = self.cfg.cf_dns.api_token.trim().to_string();
                let domain = self
                    .cfg
                    .cf_dns
                    .domain
                    .trim()
                    .trim_end_matches('.')
                    .to_string();
                if token.is_empty() || domain.is_empty() {
                    self.status_msg =
                        "「更新DNS」需先在设置中配置 Cloudflare Token 与发布域名".into();
                    self.log.error(&self.status_msg);
                    return;
                }
                if let Some(d) = self.cfg.domains.get_mut(i) {
                    d.pin_ip = Some(ip);
                }
                let _ = self.cfg.save();
                let job = WriteJob {
                    mode: WriteMode::Replace,
                    entries: bindings(&self.cfg, &self.results),
                    meta: meta_line(&self.results[0]),
                };
                self.dispatch_write(ctx, job, "更新DNS", DnsMode::Force);
                self.status_msg = "已选定 IP,写入 hosts 并更新 Cloudflare DNS…".into();
                self.log.info(&self.status_msg);
            }
            Act::ClearPin(i) => {
                if let Some(d) = self.cfg.domains.get_mut(i) {
                    d.pin_ip = None;
                }
                let _ = self.cfg.save();
                if self.results.is_empty() {
                    self.status_msg = "已恢复自动跟随第一名;写入后生效".into();
                    self.log.info(&self.status_msg);
                } else {
                    let job = WriteJob {
                        mode: WriteMode::Replace,
                        entries: bindings(&self.cfg, &self.results),
                        meta: meta_line(&self.results[0]),
                    };
                    self.dispatch_write(ctx, job, "清除选定", DnsMode::Auto);
                    self.status_msg = "已恢复自动跟随第一名,正在写入 hosts…".into();
                    self.log.info(&self.status_msg);
                }
            }
            Act::SaveConfig => {
                let p = self.ui_cfst_path.trim().to_string();
                self.cfg.speedtest.cfst_path = if p.is_empty() { None } else { Some(p) };
                let t = self.ui_cf_token.trim().to_string();
                if self.cfg.cf_dns.api_token != t {
                    self.cfg.cf_dns.api_token = t;
                    // Token 变更后 zone 缓存可能失效,清空待重新验证
                    self.cfg.cf_dns.zone_id = None;
                }
                let _ = self.cfg.save();
                self.cfst_found =
                    speedtest::resolve_cfst(&self.cfg).map(|p| p.display().to_string());
                self.ip_found =
                    speedtest::resolve_ip_file(&self.cfg).map(|p| p.display().to_string());
                self.status_msg = "设置已保存".into();
                self.log.info("设置已保存");
            }
            Act::VerifyCfDns => {
                if self.busy_blocked() {
                    return;
                }
                // 点「验证连接」即同步保存 Token,避免填了没保存、重启后丢失
                self.sync_cf_token();
                let token = self.ui_cf_token.trim().to_string();
                let domain = self
                    .cfg
                    .cf_dns
                    .domain
                    .trim()
                    .trim_end_matches('.')
                    .to_string();
                if token.is_empty() || domain.is_empty() {
                    self.status_msg = "请先填写 Cloudflare API Token 与发布域名".into();
                    return;
                }
                self.busy_start("验证 Cloudflare 连接");
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let (zone, outcome) = match crate::cfapi::verify(&token)
                        .and_then(|_| crate::cfapi::resolve_zone(&token, &domain))
                    {
                        Ok(z) => (
                            Some(z),
                            WriteOutcome {
                                ok: true,
                                message: "Cloudflare 连接正常:Token 有效,已定位发布域名所在 Zone"
                                    .into(),
                                diff: vec![],
                            },
                        ),
                        Err(e) => (None, WriteOutcome::fail(e)),
                    };
                    // 验证连接:ip = None(不更新本地记录,改为自动查询真实值)
                    let _ = tx.send(AppEvent::CfDnsDone(outcome, zone, None));
                    ectx.request_repaint();
                });
            }
            Act::UpdateCfDns => {
                if self.busy_blocked() {
                    return;
                }
                self.sync_cf_token();
                let token = self.ui_cf_token.trim().to_string();
                let domain = self
                    .cfg
                    .cf_dns
                    .domain
                    .trim()
                    .trim_end_matches('.')
                    .to_string();
                if token.is_empty() || domain.is_empty() {
                    self.status_msg = "请先填写 Cloudflare API Token 与发布域名".into();
                    return;
                }
                let Some(best) = self.results.first().map(|r| r.ip.clone()) else {
                    self.status_msg = "没有测速结果,请先测速".into();
                    return;
                };
                self.busy_start("更新 Cloudflare DNS");
                let zone_cached = self.cfg.cf_dns.zone_id.clone();
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let (zone, outcome) = match zone_cached {
                        Some(z) => {
                            let d = crate::cfapi::upsert_record(&token, &z, &domain, &best);
                            (Some(z), d)
                        }
                        None => match crate::cfapi::resolve_zone(&token, &domain) {
                            Ok(z) => {
                                let d = crate::cfapi::upsert_record(&token, &z, &domain, &best);
                                (Some(z), d)
                            }
                            Err(e) => (
                                None,
                                WriteOutcome::fail(format!(
                                    "Cloudflare DNS 更新失败:定位 Zone 失败:{e}"
                                )),
                            ),
                        },
                    };
                    let _ = tx.send(AppEvent::CfDnsDone(outcome, zone, Some(best)));
                    ectx.request_repaint();
                });
            }
            Act::EngineCheck => {
                if self.busy_blocked() {
                    return;
                }
                self.engine_state = EngineState::Checking;
                self.log.info("检查测速引擎更新…");
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let r = crate::cfst_update::latest_release();
                    let _ = tx.send(AppEvent::EngineChecked(r));
                    ectx.request_repaint();
                });
            }
            Act::EngineUpdate => {
                if self.busy_blocked() {
                    return;
                }
                let EngineState::Available(rel) = self.engine_state.clone() else {
                    return;
                };
                if self.cfst_found.is_none() {
                    self.engine_state =
                        EngineState::Failed("未找到 cfst,请先在上方指定路径".into());
                    return;
                }
                self.busy_start("更新测速引擎");
                self.engine_state = EngineState::Downloading { got: 0, total: 0 };
                self.log
                    .info(format!("下载测速引擎 {}({})…", rel.tag, rel.asset_name));
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let mut prog = |got: u64, total: u64| {
                        let _ = tx.send(AppEvent::EngineProgress(got, total));
                        ectx.request_repaint();
                    };
                    let r = crate::cfst_update::fetch_package(&rel, &mut prog);
                    let _ = tx.send(AppEvent::EnginePackaged(r));
                    ectx.request_repaint();
                });
            }
            Act::SelfCheck => {
                if self.busy_blocked() {
                    return;
                }
                self.self_state = SelfUpdateState::Checking;
                self.log.info("检查软件更新…");
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let r = crate::self_update::latest_release();
                    let _ = tx.send(AppEvent::SelfChecked(r));
                    ectx.request_repaint();
                });
            }
            Act::SelfUpdate => {
                if self.busy_blocked() {
                    return;
                }
                let SelfUpdateState::Available(rel) = self.self_state.clone() else {
                    return;
                };
                self.busy_start("更新软件");
                self.self_state = SelfUpdateState::Downloading { got: 0, total: 0 };
                self.log
                    .info(format!("下载软件更新 {}({})…", rel.tag, rel.asset_name));
                let tx = self.tx.clone();
                let ectx = ctx.clone();
                std::thread::spawn(move || {
                    let mut prog = |got: u64, total: u64| {
                        let _ = tx.send(AppEvent::SelfProgress(got, total));
                        ectx.request_repaint();
                    };
                    let r = crate::self_update::fetch_package(&rel, &mut prog)
                        .map(|src| (src, rel.version.clone()));
                    let _ = tx.send(AppEvent::SelfPackaged(r));
                    ectx.request_repaint();
                });
            }
        }
    }

    /// 把设置页 Token 输入框的值同步回配置并落盘(值有变时清空 zone 缓存)
    fn sync_cf_token(&mut self) {
        let t = self.ui_cf_token.trim().to_string();
        if self.cfg.cf_dns.api_token != t {
            self.cfg.cf_dns.api_token = t;
            self.cfg.cf_dns.zone_id = None;
        }
        let _ = self.cfg.save();
    }

    /// 后台只读查询发布域名当前 A 记录(不占 busy 闸门,结果经 CfRecordFetched 回流)
    fn fetch_cf_record_async(&self, ctx: &egui::Context) {
        let token = self.cfg.cf_dns.api_token.trim().to_string();
        let domain = self
            .cfg
            .cf_dns
            .domain
            .trim()
            .trim_end_matches('.')
            .to_string();
        let Some(zone) = self.cfg.cf_dns.zone_id.clone() else {
            return;
        };
        if token.is_empty() || domain.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let ectx = ctx.clone();
        std::thread::spawn(move || {
            let r = crate::cfapi::fetch_record(&token, &zone, &domain);
            let _ = tx.send(AppEvent::CfRecordFetched(r));
            ectx.request_repaint();
        });
    }

    fn start_speedtest(&mut self, ctx: &egui::Context, auto_apply: bool) {
        if self.busy_blocked() {
            return;
        }
        self.auto_apply = auto_apply;
        self.busy_start("测速中");
        self.test_start = Some(Instant::now());
        self.prog = None;
        self.stage = "准备启动 cfst…".into();
        self.output_lines.clear();
        // 开始测速自动切到「运行输出」看实时日志
        self.results_tab = ResultsTab::Output;
        let _ = self.cfg.save();
        let cfg = self.cfg.clone();
        let tx = self.tx.clone();
        let ectx = ctx.clone();
        self.log.info("开始测速");
        speedtest::spawn_speedtest(&cfg, move |ev| {
            let _ = tx.send(AppEvent::Speedtest(ev));
            ectx.request_repaint();
        });
    }

    fn apply_now(&mut self, ctx: &egui::Context) {
        if self.busy_blocked() {
            return;
        }
        if self.results.is_empty() {
            self.status_msg = "没有可用的测速结果,请先测速".into();
            return;
        }
        if self.cfg.domains.is_empty() {
            self.status_msg = "域名列表为空".into();
            return;
        }
        let job = WriteJob {
            mode: WriteMode::Replace,
            entries: bindings(&self.cfg, &self.results),
            meta: meta_line(&self.results[0]),
        };
        self.dispatch_write(ctx, job, "写入 hosts", DnsMode::Auto);
    }

    /// `dns_mode`:hosts 写入成功后是否顺带把最优 IP 发布到 Cloudflare DNS
    /// (还原传 Off;常规绑定写入传 Auto,受「启用动态发布」开关控制;
    ///  行内「更新DNS」传 Force,只要 Token/域名已配置就发布)
    fn dispatch_write(
        &mut self,
        ctx: &egui::Context,
        job: WriteJob,
        label: &str,
        dns_mode: DnsMode,
    ) {
        self.busy_start(label);
        let want_dns = match dns_mode {
            DnsMode::Off => false,
            DnsMode::Auto => self.cfg.cf_dns.enabled,
            DnsMode::Force => true,
        };
        // DNS 发布任务快照(跨线程只读;未启用或未配置则为 None)
        let cf_job: Option<(String, String, Option<String>, String)> = if want_dns {
            let c = &self.cfg.cf_dns;
            let token = c.api_token.trim().to_string();
            let domain = c.domain.trim().trim_end_matches('.').to_string();
            if token.is_empty() || domain.is_empty() {
                None
            } else {
                self.results
                    .first()
                    .map(|r| (token, domain, c.zone_id.clone(), r.ip.clone()))
            }
        } else {
            None
        };
        let tx = self.tx.clone();
        let ectx = ctx.clone();
        let log = self.log.clone();
        std::thread::spawn(move || {
            let outcome = if privilege::is_elevated() {
                crate::hosts::apply_job(&job)
            } else {
                privilege::elevate_write_hosts(&job).unwrap_or_else(WriteOutcome::fail)
            };
            if outcome.ok {
                for d in &outcome.diff {
                    log.info(d);
                }
                log.info(&outcome.message);
            } else {
                log.error(format!("hosts 写入失败: {}", outcome.message));
            }
            let _ = tx.send(AppEvent::WriteDone(outcome.clone()));
            ectx.request_repaint();

            // hosts 成功后,把当前最优 IP 发布为灰云 A 记录(供外部 dig 查询)
            if outcome.ok {
                if let Some((token, domain, zone_id, ip)) = cf_job {
                    let (zone, dns) = match zone_id {
                        Some(z) => {
                            let d = crate::cfapi::upsert_record(&token, &z, &domain, &ip);
                            (Some(z), d)
                        }
                        None => match crate::cfapi::resolve_zone(&token, &domain) {
                            Ok(z) => {
                                let d = crate::cfapi::upsert_record(&token, &z, &domain, &ip);
                                (Some(z), d)
                            }
                            Err(e) => (
                                None,
                                WriteOutcome::fail(format!(
                                    "Cloudflare DNS 发布失败:定位 Zone 失败:{e}"
                                )),
                            ),
                        },
                    };
                    if dns.ok {
                        for d in &dns.diff {
                            log.info(d);
                        }
                    } else {
                        log.error(&dns.message);
                    }
                    let _ = tx.send(AppEvent::CfDnsDone(dns, zone, Some(ip)));
                    ectx.request_repaint();
                }
            }
        });
    }

    // ---------- UI:整体布局 ----------

    pub fn ui_update(&mut self, ctx: &egui::Context) {
        self.pump_events(ctx);
        // 调度线程协作:递交配置快照 + 读回「上次自动执行」。
        // (定时调度本身在独立线程跑,窗口隐藏/Wayland 停帧时照常触发)
        *SCHED_SIG
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(SchedSig {
            enabled: self.cfg.schedule.enabled,
            interval_min: self.cfg.schedule.interval_minutes,
            cfg: self.cfg.clone(),
        });
        self.last_auto_at = match LAST_AUTO_SECS.load(Ordering::SeqCst) {
            0 => None,
            s => {
                chrono::DateTime::from_timestamp(s, 0).map(|utc| utc.with_timezone(&chrono::Local))
            }
        };
        let mut acts: Vec<Act> = Vec::new();

        // 隐藏到托盘期间:不构建 UI(窗口隐藏时无 vsync,Spinner/进度条等动画
        // 控件会请求无限帧率重绘,把 CPU 打满);后台逻辑(事件泵/定时器)照常跑。
        let tray_hidden = {
            // 仍收到输入事件说明窗口实际可见:兜底清标志,防状态失步后界面空白
            let got_input = ctx.input(|i| !i.events.is_empty());
            if got_input {
                crate::tray::HIDDEN.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            crate::tray::HIDDEN.load(std::sync::atomic::Ordering::SeqCst) && !got_input
        };

        if !tray_hidden {
            crate::ui::layout(self, ctx, &mut acts);
        }
        // 隐藏期间按固定节奏醒着即可(线程事件会另行唤醒)
        else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        for a in acts {
            self.handle(ctx, a);
        }

        // 关窗进托盘:Windows 由 tray 子类化 WndProc 拦截;其他平台在此处理
        // close_requested(eframe 官方路径:CancelClose 后隐藏/最小化窗口)。
        // FORCE_EXIT 置位时(托盘菜单「退出」)不拦截,走默认退出。
        #[cfg(not(windows))]
        {
            let close_requested = ctx.input(|i| i.viewport().close_requested());
            if close_requested {
                eprintln!(
                    "close_requested:close_to_tray={} tray_ok={} FORCE_EXIT={}",
                    self.cfg.close_to_tray,
                    crate::tray::available(),
                    crate::tray::FORCE_EXIT.load(std::sync::atomic::Ordering::SeqCst)
                );
            }
            if close_requested
                && crate::tray::should_hide_on_close(
                    self.cfg.close_to_tray,
                    crate::tray::available(),
                    crate::tray::FORCE_EXIT.load(std::sync::atomic::Ordering::SeqCst),
                )
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                crate::tray::hide_window(ctx);
                crate::tray::HIDDEN.store(true, std::sync::atomic::Ordering::SeqCst);
                crate::tray::HIDDEN_ONCE.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }

        // Linux 强制 X11 后端:启动后自动置前(带服务器时间戳的激活请求),治愈
        // 「出生即被最小化」(映射时若焦点在 Wayland 应用上,mutter 会把新 X11
        // 窗口直接最小化)。窗口刚创建时可能还没进根窗口的 _NET_CLIENT_LIST,
        // 找不到目标就按帧间隔重试;成功或尝试约 5 秒后停止。关窗进托盘后不再
        // 自动弹起(只治启动,不干扰后台运行)。
        #[cfg(target_os = "linux")]
        {
            use std::sync::atomic::{AtomicBool, AtomicU32};
            static STARTUP_ACTIVATED: AtomicBool = AtomicBool::new(false);
            static STARTUP_FRAME: AtomicU32 = AtomicU32::new(0);
            static STARTUP_ATTEMPTS: AtomicU32 = AtomicU32::new(0);
            if crate::tray::X11_FORCED.load(std::sync::atomic::Ordering::SeqCst)
                && !crate::tray::HIDDEN.load(std::sync::atomic::Ordering::SeqCst)
                && !STARTUP_ACTIVATED.load(std::sync::atomic::Ordering::SeqCst)
            {
                let frame = STARTUP_FRAME.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if frame.is_multiple_of(15)
                    && STARTUP_ATTEMPTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 20
                {
                    let sent = crate::tray::x11_activate_window();
                    STARTUP_ACTIVATED.store(sent, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }

        // 关窗被拦截并隐藏到托盘后,记录一次日志
        if crate::tray::HIDDEN_ONCE.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.log.info(format!(
                "已最小化到托盘,后台继续定时更新;托盘左键/菜单可打开,右键菜单可退出{}",
                crate::tray::hidden_note(),
            ));
        }

        if self.busy_blocked() {
            self.idle_since = Instant::now();
            self.ws_trimmed = false;
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else if !self.ws_trimmed {
            if self.idle_since.elapsed().as_secs() >= 10 {
                // 空闲 10 秒:修剪工作集,把内存页面还给系统(交互时自动换回)
                trim_working_set();
                self.ws_trimmed = true;
                #[cfg(windows)]
                self.log
                    .info("已进入空闲:修剪工作集,降低任务管理器内存占用");
                #[cfg(not(windows))]
                self.log.info("已进入空闲");
            } else {
                // egui 空闲时不再重绘,update 不会被调;预约一帧在修剪时刻醒来
                let left = 10 - self.idle_since.elapsed().as_secs();
                ctx.request_repaint_after(std::time::Duration::from_secs(left + 1));
            }
        }

        // 内置定时器启用时:预约一帧在到点时刻醒来(空闲下 update 不会被调)
        if self.cfg.schedule.enabled && self.busy.is_none() {
            let interval_secs = 60u64 * self.cfg.schedule.interval_minutes.max(1) as u64;
            let elapsed = self
                .last_auto_at
                .map(|t| (chrono::Local::now() - t).num_seconds().max(0) as u64)
                .unwrap_or(0);
            let remaining = interval_secs.saturating_sub(elapsed);
            ctx.request_repaint_after(std::time::Duration::from_secs(remaining + 1));
        }
    }
}

impl eframe::App for CfApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui_update(ctx);
    }
}

// ---------- 空闲内存优化:修剪工作集(Windows) ----------

#[cfg(windows)]
fn trim_working_set() {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::Win32::System::Threading::SetProcessWorkingSetSize;
    // (SIZE_MAX, SIZE_MAX) = 把当前工作集页面换出,交互时按需换回
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
#[cfg(not(windows))]
fn trim_working_set() {}

/// 预检 X11 服务是否真的可用(DISPLAY 指向的 XWayland/Xvfb socket 能否连通),
/// 避免强制 X11 后端后在无 XWayland 的机器上事件循环构建失败直接退出。
/// TCP 形态的远程 DISPLAY 少见,按不可用处理(退回原生 Wayland)。
#[cfg(target_os = "linux")]
fn x11_socket_alive() -> bool {
    use std::os::unix::net::UnixStream;
    let disp = std::env::var("DISPLAY").unwrap_or_default();
    // DISPLAY 形如 ":0"、":0.0"、"localhost:10.0":取最后一个 ':' 之后、
    // '.' 之前的部分作为显示编号,socket 路径 /tmp/.X11-unix/X<n>
    let num = disp.rsplit(':').next().unwrap_or("");
    let num = num.split('.').next().unwrap_or("");
    !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
        && UnixStream::connect(format!("/tmp/.X11-unix/X{num}")).is_ok()
}

/// GNOME 桌面会话检测(ubuntu:GNOME / GNOME 等)。mutter 对 XWayland 窗口的
/// 客户端激活请求一概拒绝(焦点抢占防护),强制 X11 的「完全隐藏」模式在其上
/// 会让主窗口无法唤回,默认改走原生 Wayland。
#[cfg(target_os = "linux")]
fn gnome_wayland_session() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|d| d.to_uppercase().contains("GNOME"))
        .unwrap_or(false)
}

pub fn run_gui() {
    let cfg = Config::load();
    let dark = cfg.dark_mode;
    // Wayland 协议不允许客户端隐藏自己的窗口(winit 的 set_visible 是 no-op),
    // 「关窗进托盘」在原生 Wayland 下只能最小化,由用户从任务栏/程序坞点击恢复
    // (客户端无法编程唤回)。曾默认改走 X11 后端(XWayland)实现关窗完全隐藏,
    // 但 GNOME(mutter)的焦点抢占防护对 XWayland 窗口的客户端激活一概拒绝:
    // 托盘真实点击发出的带服务器时间戳 _NET_ACTIVE_WINDOW 不还原窗口,连新启动
    // 的窗口都会被自动最小化 —— 主窗口从此打不开。故 GNOME Wayland 会话默认
    // 保持原生后端(窗口必开、dock 恢复可靠);KDE 等尊重客户端激活的合成器
    // 维持默认 X11。winit 0.29 已移除 WINIT_UNIX_BACKEND,须用 event_loop_builder
    // 钩子强制。CF_HOSTS_GUI_NATIVE_WAYLAND=1 强制原生(关窗 = 最小化);
    // CF_HOSTS_GUI_FORCE_X11=1 强制 X11(mutter 下窗口可能无法唤回,自担风险);
    // 无 XWayland 时自动退回原生。
    #[cfg(target_os = "linux")]
    let force_x11 = cfg.close_to_tray
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("CF_HOSTS_GUI_NATIVE_WAYLAND").is_none()
        && x11_socket_alive()
        && (std::env::var_os("CF_HOSTS_GUI_FORCE_X11").is_some() || !gnome_wayland_session());
    #[cfg(target_os = "linux")]
    if force_x11 {
        crate::tray::X11_FORCED.store(true, std::sync::atomic::Ordering::SeqCst);
        eprintln!("cf-hosts-gui: 强制 X11 后端(XWayland)以支持关窗完全隐藏");
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        eprintln!("cf-hosts-gui: 原生 Wayland 后端(关窗进托盘 = 最小化,请从任务栏/程序坞点击恢复)");
    }
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([930.0, 700.0])
            .with_title("CF Hosts GUI")
            // app_id:Wayland 下写入应用标识,GNOME/KDE 任务栏据此关联 .desktop
            // 文件(图标与分组);X11 下 eframe 会映射为 WM_CLASS(见打包的
            // StartupWMClass=cf-hosts-gui)
            .with_app_id("cf-hosts-gui")
            .with_icon(window_icon().unwrap()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if force_x11 {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }));
    }
    let result = eframe::run_native(
        "cf-hosts-gui",
        options,
        Box::new(move |cc| {
            crate::theme::setup_fonts(&cc.egui_ctx);
            crate::theme::apply_visuals(&cc.egui_ctx, dark);
            if let Err(e) = crate::tray::init(&cc.egui_ctx) {
                eprintln!("托盘初始化失败:{e}");
            }
            Box::new(CfApp::new())
        }),
    );
    // 退出溯源:区分托盘退出 / WM 发来的关闭请求 / 异常返回
    crate::tray::shutdown(); // 注销托盘图标(避免退出后面板图标残留)
    eprintln!(
        "cf-hosts-gui 退出:run_native 返回 {:?},FORCE_EXIT={}",
        result.as_ref().map(|_| ()).map_err(|e| e.to_string()),
        crate::tray::FORCE_EXIT.load(std::sync::atomic::Ordering::SeqCst)
    );
    result.expect("egui 运行失败");
}
