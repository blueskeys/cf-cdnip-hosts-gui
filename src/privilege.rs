//! 权限模型(D2):GUI 普通权限运行;写 hosts 时以 runas(UAC)重启自身进入
//! `--write-hosts <job.json>` helper 模式,helper 完成后把结果写到 `<job>.result.json` 并退出。

use crate::hosts::{WriteJob, WriteOutcome};
use std::path::{Path, PathBuf};

/// 当前进程是否有管理员权限
#[cfg(windows)]
pub fn is_elevated() -> bool {
    // 管理员组成员执行 `net session` 返回 0
    crate::hosts::run_hidden("net", &["session"])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn jobs_dir() -> PathBuf {
    let d = crate::config::app_dir().join("jobs");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn job_path(tag: &str) -> PathBuf {
    jobs_dir().join(format!(
        "{tag}-{}.json",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%3f")
    ))
}

fn outcome_path(job: &Path) -> PathBuf {
    job.with_extension("result.json")
}

/// 提权执行 helper(阻塞直至 helper 进程退出),返回其执行结果
fn elevate(flag: &str, payload_json: String) -> Result<WriteOutcome, String> {
    let job = job_path(flag.trim_start_matches('-'));
    std::fs::write(&job, payload_json).map_err(|e| format!("写入任务文件失败: {e}"))?;

    let exe = std::env::current_exe().map_err(|e| format!("获取自身路径失败: {e}"))?;
    let status = runas::Command::new(&exe)
        .arg(flag)
        .arg(&job)
        .status()
        .map_err(|e| {
            if e.raw_os_error() == Some(1223) {
                "已取消 UAC 授权".to_string()
            } else {
                format!("提权启动失败: {e}")
            }
        })?;

    let outcome = read_outcome(&outcome_path(&job));
    if !status.success() && outcome.is_err() {
        // helper 非零退出且没留结果文件:至少把退出码报出来
        return Ok(WriteOutcome::fail(format!(
            "helper 异常退出(exit={})",
            status.code().unwrap_or(-1)
        )));
    }
    outcome
}

fn read_outcome(p: &Path) -> Result<WriteOutcome, String> {
    let s = std::fs::read_to_string(p).map_err(|_| "未读到 helper 结果文件".to_string())?;
    serde_json::from_str(&s).map_err(|e| format!("解析 helper 结果失败: {e}"))
}

/// 提权写 hosts(弹一次 UAC)
pub fn elevate_write_hosts(job: &WriteJob) -> Result<WriteOutcome, String> {
    let json = serde_json::to_string(job).map_err(|e| e.to_string())?;
    elevate("--write-hosts", json)
}

/// 提权安装新测速引擎(阻塞直至 helper 退出):
/// Linux 优先 pkexec(桌面弹出图形授权框;runas 在此只是裸 sudo,GUI 下无 tty
/// 输不了密码),无 pkexec 再回退 runas;Windows 走 runas(UAC 弹窗)。
/// helper 实际动作见 main::update_cfst_helper(`--update-cfst <解包目录> <目标目录>`)。
pub fn elevate_update_cfst(src_dir: &Path, target_dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取自身路径失败: {e}"))?;
    #[cfg(not(windows))]
    if has_prog("pkexec") {
        let status = std::process::Command::new("pkexec")
            .arg(&exe)
            .arg("--update-cfst")
            .arg(src_dir)
            .arg(target_dir)
            .status()
            .map_err(|e| format!("pkexec 启动失败: {e}"))?;
        return finish_status(status);
    }
    let status = runas::Command::new(&exe)
        .arg("--update-cfst")
        .arg(src_dir)
        .arg(target_dir)
        .status()
        .map_err(|e| {
            if e.raw_os_error() == Some(1223) {
                "已取消授权".to_string()
            } else {
                format!("提权启动失败: {e}(GUI 下 sudo 无终端输密码,需 pkexec 或已缓存凭据)")
            }
        })?;
    finish_status(status)
}

fn finish_status(status: std::process::ExitStatus) -> Result<(), String> {
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "提权 helper 异常退出(exit={})",
            status.code().unwrap_or(-1)
        ))
    }
}

/// 提权安装新主程序(阻塞直至 helper 退出):Linux 优先 pkexec,无 pkexec 回退 runas;
/// Windows 走 runas(UAC 弹窗)。helper 实际动作见 main::update_self_helper
/// (`--update-self <解包目录> <目标目录>`)。
pub fn elevate_update_self(src_dir: &Path, target_dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取自身路径失败: {e}"))?;
    #[cfg(not(windows))]
    if has_prog("pkexec") {
        let status = std::process::Command::new("pkexec")
            .arg(&exe)
            .arg("--update-self")
            .arg(src_dir)
            .arg(target_dir)
            .status()
            .map_err(|e| format!("pkexec 启动失败: {e}"))?;
        return finish_status(status);
    }
    let status = runas::Command::new(&exe)
        .arg("--update-self")
        .arg(src_dir)
        .arg(target_dir)
        .status()
        .map_err(|e| {
            if e.raw_os_error() == Some(1223) {
                "已取消授权".to_string()
            } else {
                format!("提权启动失败: {e}(GUI 下 sudo 无终端输密码,需 pkexec 或已缓存凭据)")
            }
        })?;
    finish_status(status)
}

/// PATH 中是否存在可执行文件(避免为此引入 which 依赖)
#[cfg(not(windows))]
fn has_prog(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}
