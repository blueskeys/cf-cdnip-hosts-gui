//! egui 界面(v4 设计系统版,依据 design-system/cf-hosts-gui/MASTER.md):
//!   - 语义色 token(深/浅双主题):深海军蓝分层(bg/panel/card)+ 状态绿 accent
//!   - 矢量单线图标(16px/1.6px 描边,同族),替代 emoji 图标
//!   - 卡片化布局 + 8px 间距节奏 + 统一字号阶梯(13/14/15/18/20,YaHei UI 子集)
//!   - 概览(两行)→ 动作条(按钮+动画进度)→ 胶囊导航 → 页面卡片
//!
//! 测速与 hosts 写入都在后台线程执行,经 mpsc 事件驱动 UI 重绘,不阻塞界面。

use crate::config::{Config, DomainEntry};
use crate::hosts::{WriteJob, WriteMode, WriteOutcome};
use crate::logger::Logger;
use crate::privilege;
use crate::speedtest::{self, SpeedtestEvent, SpeedtestResult};
use crate::{bindings, meta_line};
use eframe::egui;
use eframe::egui::{Align, Color32, Layout, RichText};
use egui_extras::{Column, TableBuilder};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------- 设计 token(Glassmorphism 深色科技风;双主题) ----------

/// 语义色板:全部颜色经此取用,禁止散落硬编码(pro-rules: token-driven theming)
#[derive(Clone, Copy)]
struct Palette {
    /// 最深层(窗口底/控制台)
    deep: Color32,
    /// 面板层(顶部/导航)
    panel: Color32,
    /// 卡片层
    card: Color32,
    /// 卡片内斑马纹
    card_alt: Color32,
    /// 普通描边
    border: Color32,
    /// 强描边(按钮边)
    border_strong: Color32,
    /// 主文字
    fg: Color32,
    /// 弱文字
    muted_fg: Color32,
    /// 强调色(按钮填充/进度)
    accent: Color32,
    /// 强调色上的文字
    on_accent: Color32,
    /// 状态:成功(文字用,深色下用亮绿)
    ok: Color32,
    /// 状态:警告
    warn: Color32,
    /// 状态:错误
    err: Color32,
}

fn pal(ui: &egui::Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}

fn palette(dark: bool) -> Palette {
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
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| -> u8 { (x as f32 * (1.0 - t) + y as f32 * t).round() as u8 };
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// 后台线程 → UI 的事件
enum AppEvent {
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

// ---------- 内置定时器:后台调度(不依赖窗口重绘) ----------
//
// 曾在 UI 帧内检查到点(maybe_auto_run),依赖「有帧才执行」;原生 Wayland
// 下窗口最小化(关窗进托盘 = 最小化)后合成器不再回调 frame,winit 的
// request_redraw 也唤不醒,egui 完全停帧 —— 定时器随之僵死,直到用户点击
// 窗口才恢复,表现为「点击才触发」。现改为独立 std::thread 轮询,与窗口
// 可见性彻底解耦:进程活着,定时任务就照常跑。UI 每帧向 SCHED_SIG 递交
// 配置快照,并从 LAST_AUTO_SECS 读回「上次自动执行」用于界面显示。

/// UI → 调度线程的配置快照(每帧覆盖递交;窗口隐藏期间保持隐藏前的值,
/// 此时界面不可交互,快照本就不需要刷新)
#[derive(Clone)]
struct SchedSig {
    enabled: bool,
    interval_min: u32,
    cfg: Config,
}

static SCHED_SIG: OnceLock<Mutex<Option<SchedSig>>> = OnceLock::new();
/// 调度线程 → UI:上次自动执行时刻(unix 秒;0 = 从未)。触发时由调度线程写入。
static LAST_AUTO_SECS: AtomicI64 = AtomicI64::new(0);
/// 全局「有任务在跑」镜像:self.busy 只有 UI 线程能看到,调度线程不可见;
/// busy_start/busy_end 同步维护,避免定时任务与手动任务并发撞车
static JOB_BUSY: AtomicBool = AtomicBool::new(false);

/// 定时判定:last == 0 表示从未执行过(启用后第一次必触发);
/// 未到间隔则顺延,由下一轮 tick 再判(与原 maybe_auto_run 语义一致)
pub(crate) fn sched_due(last_auto: i64, now: i64, interval_min: u32) -> bool {
    let interval_secs = (interval_min.max(1) as i64) * 60;
    last_auto == 0 || now - last_auto >= interval_secs
}

/// 调度线程:每 15s 检查一次到点;到点后在本线程跑完整链路
/// (测速 → 写 hosts → 发布 DNS),不占用、也不等待任何 UI 帧
fn spawn_scheduler(log: Logger, tx: Sender<AppEvent>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        let sig = SCHED_SIG
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(sig) = sig else { continue };
        if !sig.enabled || sig.cfg.domains.is_empty() {
            continue;
        }
        if JOB_BUSY.load(Ordering::SeqCst) {
            continue;
        }
        let now = chrono::Utc::now().timestamp();
        if !sched_due(LAST_AUTO_SECS.load(Ordering::SeqCst), now, sig.interval_min) {
            continue;
        }
        // 原子占位:抢到才算触发,避免与手动任务竞态双跑
        if JOB_BUSY.swap(true, Ordering::SeqCst) {
            continue;
        }
        LAST_AUTO_SECS.store(now, Ordering::SeqCst);
        log.info(format!(
            "内置定时器触发:自动测速并更新(每 {} 分钟)",
            sig.interval_min
        ));
        spawn_auto_chain(sig.cfg, log.clone(), tx.clone());
    });
}

/// 无人值守完整链路(后台线程;与 `--auto` 同一套动作,但不退出进程):
/// 测速(run_blocking)→ 写 hosts(按需提权)→ 发布 Cloudflare DNS →
/// 持久化 last_run。完成后发 AutoDone 让 UI 同步状态。
fn spawn_auto_chain(cfg: Config, log: Logger, tx: Sender<AppEvent>) {
    std::thread::spawn(move || {
        let mut cfg = cfg;
        let mut results: Option<Vec<SpeedtestResult>> = None;
        let mut write: Option<WriteOutcome> = None;
        let mut dns: Option<WriteOutcome> = None;
        let mut zone_cached: Option<String> = None;
        let mut dns_ip: Option<String> = None;
        let mut last_run: Option<crate::config::LastRun> = None;
        match speedtest::run_blocking(&cfg) {
            Ok(v) if !v.is_empty() => {
                let best = v[0].clone();
                log.info(format!(
                    "测速完成: {} 条结果,最优 {} ({:.1}ms / {:.2}MB/s {})",
                    v.len(),
                    best.ip,
                    best.avg_latency_ms,
                    best.speed_mb,
                    best.region
                ));
                results = Some(v);
            }
            // 0 条结果保护:保留现有 hosts 不动(与手动链路一致)
            Ok(_) => log.error("cfst 返回 0 条结果(网络波动?),已保留现有 hosts"),
            Err(e) => log.error(format!("测速失败: {e}")),
        }
        if let Some(v) = &results {
            let best = v[0].clone();
            // 与手动链路一致:测速成功即更新「上次更新」(后续写入失败不影响它)
            let lr = crate::config::LastRun {
                best_ip: Some(best.ip.clone()),
                best_latency_ms: Some(best.avg_latency_ms),
                best_speed_mb: Some(best.speed_mb),
                best_region: Some(best.region.clone()),
                result_count: v.len(),
                at: Some(chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()),
            };
            cfg.last_run = lr.clone();
            last_run = Some(lr);
            let _ = cfg.save();
            let entries = bindings(&cfg, v);
            if entries.is_empty() {
                log.warn("域名列表为空,跳过 hosts 写入");
            } else {
                let job = WriteJob {
                    mode: WriteMode::Replace,
                    entries,
                    meta: meta_line(&best),
                };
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
                let write_ok = outcome.ok;
                write = Some(outcome);
                // hosts 写入成功后,把最优 IP 发布为灰云 A 记录(与手动链路一致;
                // 纯 HTTPS 调用,失败只记日志,不影响 hosts 结果)
                if write_ok && cfg.cf_dns.enabled {
                    let token = cfg.cf_dns.api_token.trim().to_string();
                    let domain = cfg.cf_dns.domain.trim().trim_end_matches('.').to_string();
                    if !token.is_empty() && !domain.is_empty() {
                        let zone = match &cfg.cf_dns.zone_id {
                            Some(z) => Some(z.clone()),
                            None => crate::cfapi::resolve_zone(&token, &domain).ok(),
                        };
                        let o = match zone {
                            Some(z) => {
                                if cfg.cf_dns.zone_id.as_deref() != Some(z.as_str()) {
                                    cfg.cf_dns.zone_id = Some(z.clone());
                                    zone_cached = Some(z.clone());
                                }
                                crate::cfapi::upsert_record(&token, &z, &domain, &best.ip)
                            }
                            None => WriteOutcome::fail("Cloudflare DNS 发布失败:定位 Zone 失败"),
                        };
                        if o.ok {
                            for d in &o.diff {
                                log.info(d);
                            }
                            log.info(&o.message);
                            dns_ip = Some(best.ip.clone());
                            cfg.cf_dns.last_ip = Some(best.ip.clone());
                            cfg.cf_dns.last_at =
                                Some(chrono::Local::now().format("%m-%d %H:%M").to_string());
                        } else {
                            log.error(&o.message);
                        }
                        dns = Some(o);
                    }
                }
                if write_ok {
                    log.info("定时自动更新完成");
                }
            }
        }
        JOB_BUSY.store(false, Ordering::SeqCst);
        let _ = tx.send(AppEvent::AutoDone {
            results,
            write,
            dns,
            zone_cached,
            dns_ip,
            last_run,
        });
        // 唤醒 UI 同步状态(X11/Windows 有效;原生 Wayland 最小化时无害,
        // 状态同步顺延到窗口恢复后的第一帧)
        if let Some(c) = crate::tray::ctx_opt() {
            c.request_repaint();
        }
    });
}

/// 设置页「测速引擎更新」的状态机
#[derive(Clone)]
enum EngineState {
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

/// 设置页「当前记录」行的展示状态
enum CfRecordView {
    /// 未查询过(启动初始态)
    Unknown,
    /// 查询成功但记录不存在
    Missing,
    /// 查询成功:Cloudflare 侧现值
    Live(crate::cfapi::CfRecord),
    /// 查询失败(Token 过期/网络等)
    Failed(String),
}

/// "%Y-%m-%d %H:%M" → 本地时区 DateTime(用于从 last_run.at 恢复定时器基准)
fn parse_local_dt(s: &str) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
        .ok()
        .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
}

/// UI 收集的待执行动作(点击后在面板闭包外统一处理,避开借用冲突)
enum Act {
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
enum Tab {
    Domains,
    Results,
    Settings,
    Logs,
}

/// 测速结果页内嵌页签:结果列表 / 运行输出(各占整页高度)
#[derive(PartialEq, Clone, Copy)]
enum ResultsTab {
    List,
    Output,
}

/// cfst 阶段进度(phase 0=延迟 1=下载;note 如 "可用: 55")
struct ProgInfo {
    phase: u8,
    done: u32,
    total: u32,
    note: String,
}

pub struct CfApp {
    cfg: Config,
    log: Logger,
    tab: Tab,
    busy: Option<String>,
    stage: String,
    output_lines: Vec<String>,
    results: Vec<SpeedtestResult>,
    auto_apply: bool,
    test_start: Option<Instant>,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
    /// (域名, hosts 中当前生效 IP)
    hosts_effective: Vec<(String, Option<String>)>,
    new_domain: String,
    bind_target: usize,
    status_msg: String,
    cfst_found: Option<String>,
    ip_found: Option<String>,
    /// 内置定时器:上次自动执行时刻(chrono 本地时间,跨重启从 last_run.at 恢复)
    last_auto_at: Option<chrono::DateTime<chrono::Local>>,
    /// 设置页的 cfst 路径编辑镜像(空 = 自动探测)
    ui_cfst_path: String,
    /// 设置页的 Cloudflare API Token 编辑镜像(密码框;空 = 未配置)
    ui_cf_token: String,
    /// 设置页「当前记录」行:Cloudflare 侧 A 记录现值回显
    cf_record: CfRecordView,
    /// 测速结果页内嵌页签
    results_tab: ResultsTab,
    /// 空闲计时起点与工作集修剪标记(空闲内存优化)
    idle_since: Instant,
    /// 测速阶段进度(来自 cfst 进度条解析);None = 无进度数据(显示活跃动画)
    prog: Option<ProgInfo>,
    ws_trimmed: bool,
    /// 本地 cfst 版本号(无 v 前缀;None = 探测失败/未找到)
    engine_ver: Option<String>,
    /// 「测速引擎更新」状态机
    engine_state: EngineState,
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
            idle_since: Instant::now(),
            ws_trimmed: false,
            prog: None,
            engine_ver: None,
            engine_state: EngineState::Idle,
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
    fn busy_blocked(&self) -> bool {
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
            egui::TopBottomPanel::top("overview").show(ctx, |ui| self.ui_overview(ui));
            egui::TopBottomPanel::top("actions").show(ctx, |ui| self.ui_actions(ui, &mut acts));
            egui::SidePanel::left("nav")
                .resizable(false)
                .default_width(148.0)
                .show(ctx, |ui| self.ui_nav(ui, &mut acts));
            egui::CentralPanel::default().show(ctx, |ui| match self.tab {
                Tab::Domains => self.ui_domains(ui, &mut acts),
                Tab::Results => self.ui_results(ui, &mut acts),
                Tab::Settings => self.ui_settings(ui, &mut acts),
                Tab::Logs => self.ui_logs(ui),
            });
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

    // ---------- UI:概览(两行分组) ----------

    fn ui_overview(&mut self, ui: &mut egui::Ui) {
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

    fn ui_actions(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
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

    fn ui_nav(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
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
                Color32::TRANSPARENT
            };
            if bg != Color32::TRANSPARENT {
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

    // ---------- UI:域名管理 ----------

    fn ui_domains(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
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

    // ---------- UI:测速结果 ----------

    fn ui_results(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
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
                } else if let CfRecordView::Live(r) = &self.cf_record {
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

    // ---------- UI:设置 ----------

    fn ui_settings(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let p = pal(ui);
        page_header(ui, "设置", "SETTINGS", "");

        // 设置项较多:卡片整体放进垂直滚动区,「保存设置」固定在底部
        egui::ScrollArea::vertical()
            .id_source("settings_scroll")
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
            // 标签列定宽(以最宽的「启用动态发布:」为准),各行内容起始 x 对齐;
            // 行高取行内最高控件(按钮 32 / TextEdit ~24),整行垂直居中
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
                        // 橙云意味着 A 值不对外生效,提醒回灰云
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
        ui.add_space(8.0);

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
                        // 当天只显时刻,跨天补日期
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
                    // 域名为空时 maybe_auto_run 直接跳过:如实显示,避免"看起来要跑"
                    ui.label(RichText::new("不会执行(域名列表为空)").color(p.warn));
                } else {
                    match self.last_auto_at {
                        Some(t) => {
                            let next = t
                                + chrono::Duration::minutes(
                                    self.cfg.schedule.interval_minutes.max(1) as i64,
                                );
                            // 间隔可设到 7 天:跨天时只显 HH:MM 会误导读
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

    // ---------- UI:日志 ----------

    fn ui_logs(&mut self, ui: &mut egui::Ui) {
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

impl eframe::App for CfApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui_update(ctx);
    }
}

// ---------- 主题(设计 token → egui visuals) ----------

fn apply_visuals(ctx: &egui::Context, dark: bool) {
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

// ---------- 组件小工具 ----------

/// 分组卡片:card 色底 + 1px 边 + 10px 圆角 + 14px 内距
fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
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
fn form_row<R>(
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
fn centered_row<R>(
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
fn page_header(ui: &mut egui::Ui, title: &str, tag: &str, sub: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(18.0).strong());
        ui.label(RichText::new(tag).small().color(p.muted_fg).monospace());
        if !sub.is_empty() {
            ui.label(RichText::new(format!("· {sub}")).small().color(p.muted_fg));
        }
    });
    ui.add_space(6.0);
}

/// 表格构建器:第一列 remainder,其余固定宽;调用方继续链 .header().body()
fn table<'a>(ui: &'a mut egui::Ui, widths: &[f32]) -> TableBuilder<'a> {
    let mut tb = TableBuilder::new(ui)
        .striped(true)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::remainder());
    for w in widths {
        tb = tb.column(Column::initial(*w));
    }
    tb
}

fn table_head(ui: &mut egui::Ui, p: Palette, text: &str) {
    ui.label(RichText::new(text).small().strong().color(p.muted_fg));
}

/// 控制台卡片:卡片内再叠一层 deep 色"终端"底
fn console_card(ui: &mut egui::Ui, title: &str, lines: &[String], fill: bool) {
    let p = pal(ui);
    let max_h = if fill {
        (ui.available_height() - 60.0).max(100.0)
    } else {
        170.0
    };
    card(ui, |ui| {
        centered_row(ui, 24.0, |ui| {
            ui.label(RichText::new(title).strong());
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
                            ui.label(RichText::new("(暂无输出)").weak().monospace().small());
                        }
                        for l in lines {
                            ui.label(RichText::new(l).monospace().small());
                        }
                    });
            });
    });
}

// ---------- 内嵌页签(下划线样式:无框无底,与按钮明确区分) ----------

/// 下划线页签:active = 加粗文字 + 底部 accent 短下划线(压在页签条基线上)
fn seg_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let p = pal(ui);
    let font = egui::FontId::proportional(if active { 15.0 } else { 14.0 });
    // 两遍排版:先量宽,再烘焙最终颜色(galley 颜色在 layout 时固定)
    let text_w = ui
        .painter()
        .layout(
            label.to_owned(),
            font.clone(),
            Color32::WHITE,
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

enum BtnStyle {
    /// 主操作:accent 实底 + on_accent 深字
    Primary,
    /// 次操作:透明底 + 细描边,悬停轻提亮
    Ghost,
    /// 破坏性:平时同幽灵,悬停转警示红
    Danger,
    /// 已激活状态(如"取消选定"):ok 色浅底
    OkSoft,
}

enum BtnSize {
    /// 动作条/设置页:32px 高,14.5 字号
    Normal,
    /// 表格行内/卡片头部:24px 高,12.5 字号
    Small,
}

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
/// 矢量图标相对盒子几何中心的上移量(逻辑 px):与文字墨迹中心(按钮内经
/// 墨迹居中后恰在几何中心)取折中以对齐文字。
const ICON_OPTICAL_UP: f32 = 1.5;

/// 提权说明片段(按平台):tooltip 与设置页说明共用,避免 Linux 上出现 UAC 字样。
fn elev_note() -> &'static str {
    if cfg!(target_os = "windows") {
        "(弹一次 UAC 授权窗口)"
    } else if cfg!(target_os = "macos") {
        "(弹一次管理员授权窗口)"
    } else {
        "(弹一次 pkexec 授权窗口)"
    }
}

fn styled_button(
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
            Color32::WHITE,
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
                    Color32::TRANSPARENT
                };
                (
                    fill,
                    egui::Stroke::new(1.0_f32, p.border_strong),
                    p.fg,
                    p.muted_fg,
                )
            } else {
                (
                    Color32::TRANSPARENT,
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
                        Color32::TRANSPARENT,
                        egui::Stroke::new(1.0_f32, p.border_strong),
                        p.muted_fg,
                        p.muted_fg,
                    )
                }
            } else {
                (
                    Color32::TRANSPARENT,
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

// ---------- 矢量图标(单线同族:16px 画布 / 1.6px 描边) ----------

enum NavIcon {
    Link,
    Bolt,
    Gear,
    Lines,
    Gauge,
}

/// 参数化胶囊(链条一节):给定方向/半长/半径的圆角长条轮廓点集
fn capsule_outline(center: egui::Pos2, dir: egui::Vec2, half: f32, r: f32) -> Vec<egui::Pos2> {
    let mut pts = Vec::new();
    let a = center - dir * half;
    let b = center + dir * half;
    let perp = egui::vec2(-dir.y, dir.x);
    let steps = 8;
    for i in 0..=steps {
        let t = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        pts.push(b + dir * (r * t.cos()) + perp * (r * t.sin()));
    }
    for i in 0..=steps {
        let t = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        pts.push(a + dir * (r * t.cos()) + perp * (r * t.sin()));
    }
    pts
}

fn draw_nav_icon(ui: &egui::Ui, kind: NavIcon, center: egui::Pos2, color: Color32) {
    let s = egui::Stroke::new(1.6_f32, color);
    let pt = ui.painter();
    match kind {
        NavIcon::Link => {
            let d = egui::vec2(
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            ); // 45°
            for c in [center - d * 3.2, center + d * 3.2] {
                let points = capsule_outline(c, d, 2.8, 2.0);
                pt.add(egui::Shape::Path(egui::epaint::PathShape {
                    points,
                    closed: true,
                    fill: egui::Color32::TRANSPARENT,
                    stroke: s,
                }));
            }
        }
        NavIcon::Bolt => draw_bolt_at(pt, center, 7.0, s),
        NavIcon::Gauge => {
            // 仪表盘:上半圆表盘(开口向下)+ 右上指针 + 中心点
            let r = 7.0;
            let mut pts: Vec<egui::Pos2> = Vec::new();
            for i in 0..=12 {
                let t = std::f32::consts::PI * i as f32 / 12.0; // 0..π,左→右
                pts.push(center + egui::vec2(-r * t.cos(), -r * t.sin()));
            }
            pt.add(egui::Shape::Path(egui::epaint::PathShape {
                points: pts,
                closed: false,
                fill: egui::Color32::TRANSPARENT,
                stroke: s,
            }));
            let ang: f32 = 0.82; // 指针角(数学角,右上方向)
            let tip = center + egui::vec2(5.0 * ang.cos(), -5.0 * ang.sin());
            pt.line_segment([center, tip], s);
            pt.circle_filled(center, 1.4, color);
        }
        NavIcon::Gear => {
            pt.circle_stroke(center, 3.5, s);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let dir = egui::vec2(a.cos(), a.sin());
                pt.line_segment([center + dir * 5.5, center + dir * 7.5], s);
            }
        }
        NavIcon::Lines => {
            for dy in [-5.0, 0.0, 5.0] {
                pt.line_segment(
                    [center + egui::vec2(-6.0, dy), center + egui::vec2(6.0, dy)],
                    s,
                );
            }
        }
    }
}

/// 云朵(品牌图形,Cloudflare 隐喻):三段圆弧 + 底弦,单线描边
fn draw_cloud(ui: &mut egui::Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let c = rect.center();
    let s = size / 20.0; // 设计基准 20px 画布
                         // (中心偏移, 半径, 起角, 终角) — 数学角,绘制时 y 取负(屏幕 y 向下)
    let arcs: [((f32, f32), f32, f32, f32); 3] = [
        ((-4.6, 0.6), 2.8, -90.0, -270.0), // 左鼓包:底→左→顶
        ((0.2, -0.8), 4.2, 160.0, 20.0),   // 中大鼓包:左下→顶→右下
        ((4.6, 0.6), 2.9, 90.0, -60.0),    // 右鼓包:顶→右→底
    ];
    let mut pts: Vec<egui::Pos2> = Vec::new();
    for ((cx, cy), r, a0, a1) in arcs {
        let n = 10;
        for i in 0..=n {
            let t = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
            pts.push(c + egui::vec2(cx * s + r * s * t.cos(), cy * s - r * s * t.sin()));
        }
    }
    // closepath 底弦连接右下→左下,即云的平底
    ui.painter().add(egui::Shape::Path(egui::epaint::PathShape {
        points: pts,
        closed: true,
        fill: egui::Color32::TRANSPARENT,
        stroke: egui::Stroke::new(1.8_f32, color),
    }));
}

fn draw_bolt_at(pt: &egui::Painter, center: egui::Pos2, r: f32, stroke: egui::Stroke) {
    let pts_rel: [egui::Vec2; 7] = [
        egui::vec2(0.62 * r, -r),
        egui::vec2(-0.55 * r, 0.18 * r),
        egui::vec2(0.02 * r, 0.18 * r),
        egui::vec2(-0.62 * r, r),
        egui::vec2(0.55 * r, -0.18 * r),
        egui::vec2(-0.02 * r, -0.18 * r),
        egui::vec2(0.25 * r, -r),
    ];
    let points: Vec<egui::Pos2> = pts_rel.iter().map(|v| center + *v).collect();
    let shape = egui::epaint::PathShape {
        points,
        closed: true,
        fill: egui::Color32::TRANSPARENT,
        stroke,
    };
    pt.add(egui::Shape::Path(shape));
}

fn maybe_dim(t: &str, dim: bool) -> RichText {
    if dim {
        RichText::new(t).weak()
    } else {
        RichText::new(t)
    }
}

fn fmt_elapsed(d: std::time::Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------- 窗口图标(绿色圆角方块 + 白色闪电,与品牌图形一致) ----------

fn window_icon() -> Option<egui::IconData> {
    let rgba = icon_rgba_64();
    Some(egui::IconData {
        rgba,
        width: 64,
        height: 64,
    })
}

/// 64x64 程序图标 RGBA(窗口图标与托盘图标共用同一绘制)
pub fn icon_rgba_64() -> Vec<u8> {
    icon_rgba(64)
}

/// 任意尺寸程序图标 RGBA:几何按 64px 基准等比缩放,各尺寸原生绘制
/// (hicolor 图标用,避免缩放模糊;64 时与窗口/托盘图标完全一致)
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as i32;
    let k = size as f32 / 64.0;
    let mut rgba = vec![0u8; (s * s * 4) as usize];
    let in_round_rect = |x: f32, y: f32| -> bool {
        let (r, m) = (14.0 * k, 3.0 * k);
        let max = s as f32 - m;
        if x < m || x > max || y < m || y > max {
            return false;
        }
        let (cx, cy) = ((x - m).min(max - x), (y - m).min(max - y));
        if cx > r || cy > r {
            return true;
        }
        (cx - r).hypot(cy - r) <= r
    };
    let bolt: [(f32, f32); 7] = [
        (41.0, 6.0),
        (20.0, 37.0),
        (30.0, 37.0),
        (23.0, 58.0),
        (46.0, 25.0),
        (34.0, 25.0),
        (44.0, 6.0),
    ];
    let bolt: [(f32, f32); 7] = bolt.map(|(x, y)| (x * k, y * k));
    let in_poly = |px: f32, py: f32| -> bool {
        let mut inside = false;
        let mut j = bolt.len() - 1;
        for i in 0..bolt.len() {
            let (xi, yi) = bolt[i];
            let (xj, yj) = bolt[j];
            if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                inside = !inside;
            }
            j = i;
        }
        inside
    };
    for y in 0..s {
        for x in 0..s {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (r, g, b, a) = if in_round_rect(fx, fy) {
                if in_poly(fx, fy) {
                    (255, 255, 255, 255)
                } else {
                    (0x22, 0xC5, 0x5E, 255)
                }
            } else {
                (0, 0, 0, 0)
            };
            let i = ((y * s + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = a;
        }
    }
    rgba
}

/// 极简 PNG 编码(RGBA8,零依赖):deflate 用 stored(无压缩)块,
/// 图标体积可接受,换来不引 PNG 库。chunk 需要 CRC32,zlib 尾需要 Adler32。
pub fn png_encode_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        // IEEE 802.3 多项式(逐位计算,图标量级足够快)
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let mut out = Vec::with_capacity(rgba.len() + rgba.len() / 16 + 128);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    // IHDR:宽、高、位深 8、颜色类型 6(RGBA)、压缩 0、滤波 0、隔行 0
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);

    // 行数据:每行前置滤波字节 0
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for row in 0..h as usize {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }

    // zlib 流:头 0x78 0x01 + stored 块(每块 ≤ 65535 字节)+ Adler32
    let mut z = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
    z.extend_from_slice(&[0x78, 0x01]);
    let mut off = 0usize;
    while off < raw.len() {
        let n = (raw.len() - off).min(65535);
        let last = off + n == raw.len();
        // stored 块头:BFINAL(1bit)+ BTYPE=00,字节对齐后即 0x00/0x01
        z.push(if last { 1 } else { 0 });
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&raw[off..off + n]);
        off += n;
    }
    if raw.is_empty() {
        // 空数据兜底:单个空 stored 块
        z.push(1);
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&(!0u16).to_le_bytes());
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    chunk(&mut out, b"IDAT", &z);

    chunk(&mut out, b"IEND", &[]);
    out
}

// ---------- CJK 字体(egui 默认字体无中文;优先用体积小的黑体省内存) ----------

fn setup_fonts(ctx: &egui::Context) {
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
            setup_fonts(&cc.egui_ctx);
            apply_visuals(&cc.egui_ctx, dark);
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
