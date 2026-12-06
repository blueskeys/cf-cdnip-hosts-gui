//! 内置定时器:后台调度线程(不依赖窗口重绘)
//!
//! 曾在 UI 帧内检查到点(maybe_auto_run),依赖「有帧才执行」;原生 Wayland
//! 下窗口最小化(关窗进托盘 = 最小化)后合成器不再回调 frame,winit 的
//! request_redraw 也唤不醒,egui 完全停帧 —— 定时器随之僵死,直到用户点击
//! 窗口才恢复,表现为「点击才触发」。现改为独立 std::thread 轮询,与窗口
//! 可见性彻底解耦:进程活着,定时任务就照常跑。UI 每帧向 SCHED_SIG 递交
//! 配置快照,并从 LAST_AUTO_SECS 读回「上次自动执行」用于界面显示。

use crate::app::AppEvent;
use crate::config::Config;
use crate::logger::Logger;
use crate::speedtest::{self, SpeedtestResult};
use crate::{bindings, meta_line};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// UI → 调度线程的配置快照(每帧覆盖递交;窗口隐藏期间保持隐藏前的值,
/// 此时界面不可交互,快照本就不需要刷新)
#[derive(Clone)]
pub(crate) struct SchedSig {
    pub(crate) enabled: bool,
    pub(crate) interval_min: u32,
    pub(crate) cfg: Config,
}

pub(crate) static SCHED_SIG: OnceLock<Mutex<Option<SchedSig>>> = OnceLock::new();
/// 调度线程 → UI:上次自动执行时刻(unix 秒;0 = 从未)。触发时由调度线程写入。
pub(crate) static LAST_AUTO_SECS: AtomicI64 = AtomicI64::new(0);
/// 全局「有任务在跑」镜像:self.busy 只有 UI 线程能看到,调度线程不可见;
/// busy_start/busy_end 同步维护,避免定时任务与手动任务并发撞车
pub(crate) static JOB_BUSY: AtomicBool = AtomicBool::new(false);

/// 定时判定:last == 0 表示从未执行过(启用后第一次必触发);
/// 未到间隔则顺延,由下一轮 tick 再判(与原 maybe_auto_run 语义一致)
pub(crate) fn sched_due(last_auto: i64, now: i64, interval_min: u32) -> bool {
    let interval_secs = (interval_min.max(1) as i64) * 60;
    last_auto == 0 || now - last_auto >= interval_secs
}

/// 调度线程:每 15s 检查一次到点;到点后在本线程跑完整链路
/// (测速 → 写 hosts → 发布 DNS),不占用、也不等待任何 UI 帧
pub(crate) fn spawn_scheduler(log: Logger, tx: Sender<AppEvent>) {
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
        let mut write: Option<crate::hosts::WriteOutcome> = None;
        let mut dns: Option<crate::hosts::WriteOutcome> = None;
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
                let job = crate::hosts::WriteJob {
                    mode: crate::hosts::WriteMode::Replace,
                    entries,
                    meta: meta_line(&best),
                };
                let outcome = if crate::privilege::is_elevated() {
                    crate::hosts::apply_job(&job)
                } else {
                    crate::privilege::elevate_write_hosts(&job)
                        .unwrap_or_else(crate::hosts::WriteOutcome::fail)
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
                            None => crate::hosts::WriteOutcome::fail(
                                "Cloudflare DNS 发布失败:定位 Zone 失败",
                            ),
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

/// "%Y-%m-%d %H:%M" → 本地时区 DateTime(用于从 last_run.at 恢复定时器基准)
pub(crate) fn parse_local_dt(s: &str) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
        .ok()
        .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
}
