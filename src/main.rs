//! cf-hosts-gui 入口:四种模式
//!   GUI(默认)/ `--auto` 无头定时模式 / `--write-hosts` 提权 helper / `--selftest` 自检
//! 另有 `--gen-icons <dir>` 生成 hicolor PNG 图标、`--update-cfst` 引擎更新提权 helper、
//! `--update-self` 软件自身更新提权 helper、`--version` 打印版本号(均不启动 GUI)。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cfapi;
mod cfst_update;
mod config;
mod hosts;
mod icons;
mod logger;
mod privilege;
mod scheduler;
mod self_update;
mod selftest;
mod speedtest;
mod theme;
mod tray;
mod ui;

use config::{Config, LastRun};
use hosts::{HostsEntry, WriteJob, WriteMode, WriteOutcome};
use logger::Logger;
use speedtest::SpeedtestResult;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str).unwrap_or("") {
        "--write-hosts" => helper_with_outcome(args.get(2), helper_write_hosts),
        "--update-cfst" => update_cfst_helper(args.get(2), args.get(3)),
        "--update-self" => update_self_helper(args.get(2), args.get(3)),
        "--auto" => run_auto(),
        "--selftest" => selftest::run(),
        "--gen-icons" => gen_icons(args.get(2)),
        "--version" => {
            println!("cf-hosts-gui {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        _ => app::run_gui(),
    }
}

// ---------- --gen-icons:生成 hicolor 多尺寸 PNG(由 icon_rgba 按尺寸原生绘制) ----------

/// 生成 16/22/32/48/64/128/256 七档 PNG,输出为 `<dir>/cf-hosts-gui-<size>.png`。
/// 打包脚本负责搬进 /usr/share/icons/hicolor/<size>/apps/cf-hosts-gui.png。
fn gen_icons(dir: Option<&String>) {
    let Some(dir) = dir else {
        eprintln!("用法: cf-hosts-gui --gen-icons <输出目录>");
        std::process::exit(2);
    };
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("创建目录失败 {dir}: {e}");
        std::process::exit(2);
    }
    for &size in &[16u32, 22, 32, 48, 64, 128, 256] {
        let png = icons::png_encode_rgba(size, size, &icons::icon_rgba(size));
        let path = Path::new(dir).join(format!("cf-hosts-gui-{size}.png"));
        if let Err(e) = std::fs::write(&path, &png) {
            eprintln!("写入 {} 失败: {e}", path.display());
            std::process::exit(2);
        }
        println!("已生成 {} ({} 字节)", path.display(), png.len());
    }
}

// ---------- 公共小工具(app.rs 也会用) ----------

/// 域名列表 + 测速结果 → hosts 条目(固定 IP 优先,否则跟第一名;D4 一次测速全局生效)
pub fn bindings(cfg: &Config, results: &[SpeedtestResult]) -> Vec<HostsEntry> {
    let best = &results[0].ip;
    let mut map: std::collections::BTreeMap<String, String> = Default::default();
    for d in &cfg.domains {
        let name = d.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let ip = d.pin_ip.clone().unwrap_or_else(|| best.clone());
        map.insert(name, ip);
    }
    map.into_iter()
        .map(|(domain, ip)| HostsEntry { ip, domain })
        .collect()
}

/// 区块注释行摘要
pub fn meta_line(best: &SpeedtestResult) -> String {
    format!(
        "{} (best: {} {:.0}ms {:.1}MB/s {})",
        chrono::Local::now().format("%Y-%m-%d %H:%M"),
        best.ip,
        best.avg_latency_ms,
        best.speed_mb,
        best.region
    )
}

// ---------- --auto 无头模式 ----------

fn run_auto() {
    let log = Logger::new();
    log.info("== --auto 定时任务启动 ==");
    let mut cfg = Config::load();

    let results = match speedtest::run_blocking(&cfg) {
        Ok(v) => v,
        Err(e) => {
            log.error(format!("测速失败: {e}"));
            std::process::exit(2);
        }
    };
    let best = results[0].clone();
    log.info(format!(
        "测速完成: {} 条结果,最优 {} ({:.1}ms / {:.2}MB/s {})",
        results.len(),
        best.ip,
        best.avg_latency_ms,
        best.speed_mb,
        best.region
    ));

    let entries = bindings(&cfg, &results);
    if entries.is_empty() {
        log.warn("域名列表为空,跳过 hosts 写入");
        std::process::exit(0);
    }
    let job = WriteJob {
        mode: WriteMode::Replace,
        entries,
        meta: meta_line(&best),
    };

    let outcome = if privilege::is_elevated() {
        hosts::apply_job(&job)
    } else {
        // 内置定时器无需提权运行;手动跑 --auto 且未提权时弹一次 UAC
        log.warn("未以管理员运行,尝试 UAC 提权写入…");
        privilege::elevate_write_hosts(&job).unwrap_or_else(WriteOutcome::fail)
    };

    if outcome.ok {
        for d in &outcome.diff {
            log.info(d);
        }
        log.info(&outcome.message);

        // Cloudflare DNS 动态发布(启用且已配置时):把最优 IP 更新为灰云 A 记录。
        // 纯 HTTPS 调用,失败不影响 hosts 结果,只记录日志。
        if cfg.cf_dns.enabled {
            let token = cfg.cf_dns.api_token.trim().to_string();
            let domain = cfg.cf_dns.domain.trim().trim_end_matches('.').to_string();
            if !token.is_empty() && !domain.is_empty() {
                let zone = match &cfg.cf_dns.zone_id {
                    Some(z) => Some(z.clone()),
                    None => cfapi::resolve_zone(&token, &domain).ok(),
                };
                let dns = match zone {
                    Some(z) => {
                        let o = cfapi::upsert_record(&token, &z, &domain, &best.ip);
                        // 缓存 zone_id 供下次使用
                        if cfg.cf_dns.zone_id.as_deref() != Some(z.as_str()) {
                            cfg.cf_dns.zone_id = Some(z);
                        }
                        o
                    }
                    None => WriteOutcome::fail("Cloudflare DNS 发布失败:定位 Zone 失败"),
                };
                if dns.ok {
                    for d in &dns.diff {
                        log.info(d);
                    }
                } else {
                    log.error(&dns.message);
                }
            }
        }

        cfg.last_run = LastRun {
            best_ip: Some(best.ip.clone()),
            best_latency_ms: Some(best.avg_latency_ms),
            best_speed_mb: Some(best.speed_mb),
            best_region: Some(best.region.clone()),
            result_count: results.len(),
            at: Some(chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()),
        };
        let _ = cfg.save();
        log.info("== --auto 完成 ==");
    } else {
        log.error(format!("hosts 写入失败: {}", outcome.message));
        std::process::exit(3);
    }
}

// ---------- 提权 helper 模式 ----------

type HelperFn = fn(Option<&String>) -> WriteOutcome;

fn helper_with_outcome(job_path: Option<&String>, f: HelperFn) {
    let outcome = f(job_path);
    if let Some(p) = job_path {
        let rp = Path::new(p).with_extension("result.json");
        if let Ok(json) = serde_json::to_string(&outcome) {
            let _ = std::fs::write(&rp, json);
        }
    }
    println!(
        "[helper] {} | {}",
        if outcome.ok { "OK" } else { "FAIL" },
        outcome.message
    );
    std::process::exit(if outcome.ok { 0 } else { 1 });
}

fn helper_write_hosts(job_path: Option<&String>) -> WriteOutcome {
    let Some(p) = job_path else {
        return WriteOutcome::fail("缺少 job 文件参数");
    };
    if !privilege::is_elevated() {
        return WriteOutcome::fail("helper 未以管理员运行");
    }
    let job: WriteJob = match std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
    {
        Some(j) => j,
        None => return WriteOutcome::fail("job 文件解析失败"),
    };
    hosts::apply_job(&job)
}

/// `--update-cfst <解包目录> <目标目录>`:把新引擎(cfst + ip.txt)安装到目标目录。
/// 由 privilege::elevate_update_cfst 提权拉起(pkexec/runas),仅打印结果并退出。
fn update_cfst_helper(src: Option<&String>, target: Option<&String>) {
    let (Some(src), Some(target)) = (src, target) else {
        eprintln!("用法: cf-hosts-gui --update-cfst <解包目录> <目标目录>");
        std::process::exit(2);
    };
    if !privilege::is_elevated() {
        eprintln!("[helper] 未以管理员/root 运行");
        std::process::exit(4);
    }
    match cfst_update::install_from(Path::new(src), Path::new(target)) {
        Ok(()) => {
            println!("[helper] OK 引擎已安装到 {target}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("[helper] FAIL {e}");
            std::process::exit(1);
        }
    }
}

/// `--update-self <解包目录> <目标目录>`:把新主程序安装到目标目录(替换运行中的 exe)。
/// 由 privilege::elevate_update_self 提权拉起(pkexec/runas),仅打印结果并退出。
fn update_self_helper(src: Option<&String>, target: Option<&String>) {
    let (Some(src), Some(target)) = (src, target) else {
        eprintln!("用法: cf-hosts-gui --update-self <解包目录> <目标目录>");
        std::process::exit(2);
    };
    if !privilege::is_elevated() {
        eprintln!("[helper] 未以管理员/root 运行");
        std::process::exit(4);
    }
    match self_update::install_from(Path::new(src), Path::new(target)) {
        Ok(()) => {
            println!("[helper] OK 软件已更新到 {target}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("[helper] FAIL {e}");
            std::process::exit(1);
        }
    }
}
