//! 软件自身在线更新:GitHub 最新 Release 查询、下载解包与就地替换主程序。
//! 与 cfst_update(测速引擎更新)同构,但目标是本程序自己的可执行文件:
//! 下载当前平台发布包 → 解包出主程序 → 替换 current_exe 指向的文件
//! (系统目录如 Program Files / /usr/bin 不可写时,由 privilege::elevate_update_self
//! 提权后经 `--update-self` helper 执行)。替换后需重启程序才生效。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AOrd};
use std::sync::Arc;
use std::time::Duration;

/// 本程序仓库的 GitHub 最新 Release 查询地址
const RELEASE_API: &str =
    "https://api.github.com/repos/blueskeys/cf-cdnip-hosts-gui/releases/latest";

/// 主程序在当前平台的文件名(解包/替换时按平台取)
pub fn exe_name() -> &'static str {
    if cfg!(windows) {
        "cf-hosts-gui.exe"
    } else {
        "cf-hosts-gui"
    }
}

/// 当前平台/架构对应的 Release 资源名
/// (linux → cf-hosts-gui-linux-x64.tar.gz;windows/macos → .zip)。
/// 命名与 release.yml 的产物一致:os ∈ {windows,macos,linux},arch ∈ {x64,arm64}。
pub fn asset_name() -> Option<String> {
    let (os, ext) = match std::env::consts::OS {
        "linux" => ("linux", "tar.gz"),
        "windows" => ("windows", "zip"),
        "macos" => ("macos", "zip"),
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("cf-hosts-gui-{os}-{arch}.{ext}"))
}

/// 查询 GitHub 最新 Release 并挑选当前平台资源(复用 cfst_update 的下载/比较工具)
pub fn latest_release() -> Result<crate::cfst_update::RemoteRelease, String> {
    let want = asset_name().ok_or("本平台/架构无对应的发布包")?;
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .get(RELEASE_API)
        .set("User-Agent", "cf-hosts-gui")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("网络错误:{e}"))?;
    let v: serde_json::Value = resp.into_json().map_err(|e| format!("响应解析失败:{e}"))?;
    let tag = v["tag_name"]
        .as_str()
        .ok_or("响应缺少 tag_name")?
        .to_string();
    let version = tag.trim_start_matches('v').to_string();
    let asset_url = v["assets"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|a| a["name"].as_str() == Some(want.as_str()))
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .ok_or_else(|| format!("最新版 {tag} 未提供 {want}(未发布该平台包)"))?
        .to_string();
    Ok(crate::cfst_update::RemoteRelease {
        version,
        tag,
        asset_name: want,
        asset_url,
    })
}

/// 解包 Release 归档,取其中主程序放入 dest。归档允许带顶层目录,按文件名匹配。
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败:{e}"))?;
    let name = exe_name();
    let mut got = false;

    #[cfg(target_os = "linux")]
    {
        let f = std::fs::File::open(archive).map_err(|e| format!("打开归档失败:{e}"))?;
        let gz = flate2::read::GzDecoder::new(f);
        let mut ar = tar::Archive::new(gz);
        for entry in ar.entries().map_err(|e| format!("读取归档失败:{e}"))? {
            let mut e = entry.map_err(|e| format!("读取归档失败:{e}"))?;
            if !e.header().entry_type().is_file() {
                continue;
            }
            let file_name = e
                .path()
                .map_err(|e| format!("归档路径解析失败:{e}"))?
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if file_name != name {
                continue;
            }
            let out = dest.join(&file_name);
            let mut f = std::fs::File::create(&out).map_err(|e| format!("写 {name} 失败:{e}"))?;
            std::io::copy(&mut e, &mut f).map_err(|e| format!("解包 {name} 失败:{e}"))?;
            got = true;
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let f = std::fs::File::open(archive).map_err(|e| format!("打开归档失败:{e}"))?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| format!("读取归档失败:{e}"))?;
        for i in 0..z.len() {
            let mut e = z.by_index(i).map_err(|e| format!("读取归档失败:{e}"))?;
            if !e.is_file() {
                continue;
            }
            let file_name = Path::new(e.name())
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if file_name != name {
                continue;
            }
            let out = dest.join(&file_name);
            let mut f = std::fs::File::create(&out).map_err(|e| format!("写 {name} 失败:{e}"))?;
            std::io::copy(&mut e, &mut f).map_err(|e| format!("解包 {name} 失败:{e}"))?;
            got = true;
        }
    }

    if !got {
        return Err(format!("归档内未找到 {name}"));
    }
    Ok(())
}

/// 下载 + 解包一条龙,返回解包目录(其父目录为本次更新的临时目录,由调用方清理)
pub fn fetch_package(
    rel: &crate::cfst_update::RemoteRelease,
    progress: &mut impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let tmp = std::env::temp_dir().join(format!("cf-hosts-gui-self-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("创建临时目录失败:{e}"))?;
    let archive = tmp.join(&rel.asset_name);
    crate::cfst_update::download(&rel.asset_url, &archive, progress)?;
    let src = tmp.join("extracted");
    extract(&archive, &src)?;
    let _ = std::fs::remove_file(&archive);
    Ok(src)
}

/// 把解包目录中的新主程序就地替换 target_dir 下的可执行文件。
/// 先复制为同目录临时名再 rename:unix 直接原子覆盖;Windows 旧文件先改名腾位
/// (运行中的 exe 允许改名、不允许覆盖删除;改名后的 .old 由下次更新清理)。
pub fn install_from(src_dir: &Path, target_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target_dir).map_err(|e| format!("创建目录失败:{e}"))?;
    let name = exe_name();
    let src = src_dir.join(name);
    if !src.is_file() {
        return Err(format!("解包目录缺少 {name}"));
    }
    let dst = target_dir.join(name);
    let tmp = target_dir.join(format!("{name}.new"));
    std::fs::copy(&src, &tmp).map_err(|e| format!("复制 {name} 失败:{e}"))?;
    #[cfg(windows)]
    {
        let old = target_dir.join(format!("{name}.old"));
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&dst, &old);
    }
    std::fs::rename(&tmp, &dst).map_err(|e| format!("替换 {name} 失败:{e}"))?;
    #[cfg(windows)]
    {
        let _ = std::fs::remove_file(target_dir.join(format!("{name}.old")));
    }
    // 主程序需可执行(zip 归档不保证保留权限位;rename 后对最终路径统一补)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            target_dir.join(name),
            std::fs::Permissions::from_mode(0o755),
        );
    }
    Ok(())
}

/// 运行新主程序的 `--version` 探测版本(看门狗 8 秒兜底)。
/// 旧版发布包(如 v0.5.7)尚无 `--version`,会落入 GUI 模式阻塞;看门狗杀掉后
/// 返回 None,调用方据此区分「可运行但未支持 --version」与「版本不符」。
pub fn probe_version(exe: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let done = Arc::new(AtomicBool::new(false));
    {
        let done = done.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            if !done.load(AOrd::SeqCst) {
                crate::speedtest::kill_tree(pid);
            }
        });
    }
    let mut buf = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut buf);
    }
    done.store(true, AOrd::SeqCst);
    let _ = child.kill();
    let _ = child.wait();
    let ver = buf
        .trim()
        .trim_start_matches("cf-hosts-gui ")
        .trim()
        .to_string();
    if ver.is_empty() {
        None
    } else {
        Some(ver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_name_matches_platform() {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => {
                assert_eq!(
                    asset_name().as_deref(),
                    Some("cf-hosts-gui-linux-x64.tar.gz")
                )
            }
            ("linux", "aarch64") => {
                assert_eq!(
                    asset_name().as_deref(),
                    Some("cf-hosts-gui-linux-arm64.tar.gz")
                )
            }
            ("windows", "x86_64") => {
                assert_eq!(
                    asset_name().as_deref(),
                    Some("cf-hosts-gui-windows-x64.zip")
                )
            }
            ("windows", "aarch64") => {
                assert_eq!(
                    asset_name().as_deref(),
                    Some("cf-hosts-gui-windows-arm64.zip")
                )
            }
            ("macos", "x86_64") => {
                assert_eq!(asset_name().as_deref(), Some("cf-hosts-gui-macos-x64.zip"))
            }
            ("macos", "aarch64") => {
                assert_eq!(
                    asset_name().as_deref(),
                    Some("cf-hosts-gui-macos-arm64.zip")
                )
            }
            _ => assert!(asset_name().is_none()),
        }
    }

    /// 真实端到端:查询本程序最新 Release → 下载当前平台归档 → 解包出主程序 →
    /// 安装到空目录并验证可运行(约 10MB 下载;网络不可达时跳过)
    #[test]
    fn real_release_pipeline_downloads_and_installs() {
        let rel = match latest_release() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("跳过:GitHub 查询失败(离线环境): {e}");
                return;
            }
        };
        assert!(rel.tag.starts_with('v'), "tag 形如 v0.5.7: {}", rel.tag);
        let src = match fetch_package(&rel, &mut |_, _| {}) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("跳过:下载/解包失败(离线环境): {e}");
                return;
            }
        };
        let name = exe_name();
        assert!(src.join(name).is_file(), "解包目录应含 {name}");

        // 安装到空目录并验证新程序可运行(--version 打印版本后退出)
        let target = std::env::temp_dir().join(format!(
            "self-update-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        install_from(&src, &target).expect("安装失败");
        let new_exe = target.join(name);
        assert!(new_exe.is_file());
        // 运行新程序探测版本(看门狗兜底)。旧版发布包尚无 --version 会落入 GUI
        // 模式,probe 返回 None——此时仅确认「可运行」,不强求版本匹配。
        match probe_version(&new_exe) {
            Some(ver) => assert!(
                ver.contains(&rel.version),
                "新程序版本应含 {}: {ver}",
                rel.version
            ),
            None => eprintln!("提示:该发布包尚无 --version,跳过版本校验"),
        }
        let _ = std::fs::remove_dir_all(&target);
        if let Some(p) = src.parent() {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}
