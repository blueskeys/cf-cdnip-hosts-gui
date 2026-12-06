//! 测速引擎 (cfst) 在线更新:本地版本探测、GitHub 最新 Release 查询、
//! 下载解包与就地替换。cfst 是外部 GPL 程序,更新即整体替换官方归档内的
//! cfst 与 ip.txt 两个文件;目标是系统目录(如 Linux /usr/share)时,
//! 由 privilege::elevate_update_cfst 提权后经 `--update-cfst` helper 执行。

use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AOrd};
use std::sync::Arc;
use std::time::Duration;

/// GitHub 最新 Release 查询地址
const RELEASE_API: &str = "https://api.github.com/repos/XIU2/CloudflareSpeedTest/releases/latest";

/// cfst 在当前平台的文件名(解包/替换时按平台取)
pub fn cfst_file_name() -> &'static str {
    if cfg!(windows) {
        "cfst.exe"
    } else {
        "cfst"
    }
}

/// 当前平台/架构对应的官方 Release 资源名
/// (linux → cfst_linux_amd64.tar.gz;windows/macos → .zip)。
/// 注意排除 `_old` 变体;386/armv5/mips 等罕见架构不在本程序支持范围。
pub fn asset_name() -> Option<String> {
    let (goos, ext) = match std::env::consts::OS {
        "linux" => ("linux", "tar.gz"),
        "windows" => ("windows", "zip"),
        "macos" => ("darwin", "zip"),
        _ => return None,
    };
    let goarch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("cfst_{goos}_{goarch}.{ext}"))
}

/// GitHub 最新 Release 中与当前平台匹配的下载信息
#[derive(Clone, Debug)]
pub struct RemoteRelease {
    /// 归一化版本号(无 v 前缀,如 "2.3.6"),比较用
    pub version: String,
    /// 原始 tag(如 "v2.3.6"),展示用
    pub tag: String,
    pub asset_name: String,
    pub asset_url: String,
}

/// 查询 GitHub 最新 Release 并挑选当前平台资源
pub fn latest_release() -> Result<RemoteRelease, String> {
    let want = asset_name().ok_or("本平台/架构无对应的官方 cfst 包")?;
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
        .ok_or_else(|| format!("最新版 {tag} 未提供 {want}(官方未发布该平台包)"))?
        .to_string();
    Ok(RemoteRelease {
        version,
        tag,
        asset_name: want,
        asset_url,
    })
}

/// 版本号比较:逐段取数值(非数字后缀截断),段数不齐按 0 补齐(2.3 == 2.3.0)
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let segs = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                let d: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
                d.parse().unwrap_or(0)
            })
            .collect()
    };
    let (a, b) = (segs(a), segs(b));
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// 从一行文本里解析版本词(如 "v2.3.5" → "2.3.5";cfst -v 首行即版本)
pub fn parse_version_line(line: &str) -> Option<String> {
    for tok in line.split_whitespace() {
        // 剥掉两端标点(如 "[v2.3.5]!" → "v2.3.5"),再要求形如 v<数字>.<数字…>
        let core = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let t = core.trim_start_matches('v');
        let dotted = t.matches('.').count() >= 1;
        if dotted && !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            let t = t.trim_matches('.');
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// 逐行匹配本地版本行。必须跳过 cfst 自身版本检查的输出:
/// "当前为最新版本 [vX.Y.Z]!" 里的版本是远端最新版而非本地版本,
/// 旧引擎 + 官方已发新版时会误报成新版本。
fn parse_local_version<I: Iterator<Item = String>>(lines: I) -> Option<String> {
    lines
        .filter_map(|line| {
            let self_check = line.contains("检查版本更新")
                || line.contains("最新版本")
                || line.contains("新版本");
            if self_check {
                None
            } else {
                parse_version_line(&line)
            }
        })
        .next()
}

/// 运行 `cfst -v` 探测本地版本。看门狗 8 秒兜底,防止异常版本卡死调用线程。
/// 两路输出都要读(实测 v2.3.x 间行为不一致):裸版本行 v2.3.4 走 stdout、
/// v2.3.5 走 stderr;stdout 上还有自检文案(远端最新版,须跳过)。
pub fn query_version(cfst: &Path) -> Option<String> {
    let mut cmd = Command::new(cfst);
    cmd.arg("-v")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // cfst 是控制台程序:GUI(窗口子系统)进程拉起时必须 CREATE_NO_WINDOW,
    // 否则 Windows 会给子进程新建可见控制台窗口(启动时的版本探测必现,
    // 与 speedtest::run_once 同一处理)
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
    // 双流各起一个读线程灌完整个输出;任一路被看门狗杀进程后即 EOF 收尾
    let (tx_err, rx_err) = std::sync::mpsc::channel::<String>();
    let (tx_out, rx_out) = std::sync::mpsc::channel::<String>();
    if let Some(s) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = std::io::BufReader::new(s).read_to_string(&mut buf);
            let _ = tx_err.send(buf);
        });
    } else {
        drop(tx_err);
    }
    if let Some(s) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = std::io::BufReader::new(s).read_to_string(&mut buf);
            let _ = tx_out.send(buf);
        });
    } else {
        drop(tx_out);
    }
    let errtxt = rx_err.recv().unwrap_or_default();
    let outtxt = rx_out.recv().unwrap_or_default();
    done.store(true, AOrd::SeqCst);
    let _ = child.kill();
    let _ = child.wait();
    // stderr 的裸版本行优先(stdout 只有自检文案;skip 规则兜底)
    parse_local_version(errtxt.lines().chain(outtxt.lines()).map(String::from))
}

/// 下载 Release 资源到 dest,progress(got, total) 汇报进度(total 可能未知 = 0)
pub fn download(url: &str, dest: &Path, progress: &mut impl FnMut(u64, u64)) -> Result<(), String> {
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        // 读超时按单次 read 计:整包下载时长不受 30s 整体超时限制
        .timeout_read(Duration::from_secs(60))
        .build()
        .get(url)
        .set("User-Agent", "cf-hosts-gui")
        .call()
        .map_err(|e| format!("下载失败:{e}"))?;
    let total: u64 = resp
        .header("Content-Length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut file = std::fs::File::create(dest).map_err(|e| format!("创建临时文件失败:{e}"))?;
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut got = 0u64;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                file.write_all(&buf[..n])
                    .map_err(|e| format!("写入临时文件失败:{e}"))?;
                got += n as u64;
                progress(got, total);
            }
            Err(e) => return Err(format!("下载中断:{e}")),
        }
    }
    if total > 0 && got < total {
        return Err(format!("下载不完整({got}/{total} 字节)"));
    }
    Ok(())
}

/// 解包 Release 归档,取其中 cfst(+.exe)与 ip.txt 放入 dest。
/// 归档允许带顶层目录(cfst_<os>_<arch>/…),按文件名匹配。
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败:{e}"))?;
    let exe_name = cfst_file_name();
    let mut got_exe = false;
    let mut got_ip = false;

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
            let name = e
                .path()
                .map_err(|e| format!("归档路径解析失败:{e}"))?
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (is_exe, is_ip) = (name == exe_name, name == "ip.txt");
            if !(is_exe || is_ip) {
                continue;
            }
            let out = dest.join(&name);
            let mut f = std::fs::File::create(&out).map_err(|e| format!("写 {name} 失败:{e}"))?;
            std::io::copy(&mut e, &mut f).map_err(|e| format!("解包 {name} 失败:{e}"))?;
            got_exe |= is_exe;
            got_ip |= is_ip;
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
            let name = Path::new(e.name())
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (is_exe, is_ip) = (name == exe_name, name == "ip.txt");
            if !(is_exe || is_ip) {
                continue;
            }
            let out = dest.join(&name);
            let mut f = std::fs::File::create(&out).map_err(|e| format!("写 {name} 失败:{e}"))?;
            std::io::copy(&mut e, &mut f).map_err(|e| format!("解包 {name} 失败:{e}"))?;
            got_exe |= is_exe;
            got_ip |= is_ip;
        }
    }

    // cfst 需可执行(zip 归档不保证保留权限位)
    #[cfg(unix)]
    if got_exe {
        use std::os::unix::fs::PermissionsExt;
        let p = dest.join(exe_name);
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755));
    }

    if !got_exe {
        return Err(format!("归档内未找到 {exe_name}"));
    }
    if !got_ip {
        return Err("归档内未找到 ip.txt".to_string());
    }
    Ok(())
}

/// 下载 + 解包一条龙,返回解包目录(其父目录为本次更新的临时目录,由调用方清理)
pub fn fetch_package(
    rel: &RemoteRelease,
    progress: &mut impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let tmp = std::env::temp_dir().join(format!("cf-hosts-gui-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("创建临时目录失败:{e}"))?;
    let archive = tmp.join(&rel.asset_name);
    download(&rel.asset_url, &archive, progress)?;
    let src = tmp.join("extracted");
    extract(&archive, &src)?;
    let _ = std::fs::remove_file(&archive);
    Ok(src)
}

/// 目标目录是否可直接写入(决定是否需要提权 helper)
pub fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(".cfst-writable-probe");
    match std::fs::File::create(&probe) {
        Ok(_) => std::fs::remove_file(&probe).is_ok(),
        Err(_) => false,
    }
}

/// 把解包目录中的新引擎就地替换 target_dir 下的 cfst 与 ip.txt。
/// 先复制为同目录临时名再 rename:unix 直接原子覆盖;Windows 旧文件先改名腾位
/// (运行中的 exe 允许改名、不允许覆盖删除)。
pub fn install_from(src_dir: &Path, target_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target_dir).map_err(|e| format!("创建目录失败:{e}"))?;
    let exe_name = cfst_file_name();
    for name in [exe_name, "ip.txt"] {
        let src = src_dir.join(name);
        if !src.is_file() {
            return Err(format!("解包目录缺少 {name}"));
        }
        let dst = target_dir.join(name);
        let tmp = target_dir.join(format!("{name}.cfst-new"));
        std::fs::copy(&src, &tmp).map_err(|e| format!("复制 {name} 失败:{e}"))?;
        #[cfg(windows)]
        {
            let old = target_dir.join(format!("{name}.cfst-old"));
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&dst, &old);
        }
        std::fs::rename(&tmp, &dst).map_err(|e| format!("替换 {name} 失败:{e}"))?;
        #[cfg(windows)]
        {
            let _ = std::fs::remove_file(target_dir.join(format!("{name}.cfst-old")));
        }
    }
    // cfst 需可执行(zip 归档不保证保留权限位;rename 后对最终路径统一补)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            target_dir.join(exe_name),
            std::fs::Permissions::from_mode(0o755),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_cmp_orders_numerically() {
        assert_eq!(version_cmp("2.3.5", "2.3.10"), Ordering::Less);
        assert_eq!(version_cmp("2.4.0", "2.3.9"), Ordering::Greater);
        assert_eq!(version_cmp("2.3.5", "2.3.5"), Ordering::Equal);
        assert_eq!(version_cmp("2.3", "2.3.0"), Ordering::Equal);
        assert_eq!(version_cmp("3.0", "2.99.99"), Ordering::Greater);
        // 非数字后缀截断,不 panic
        assert_eq!(version_cmp("2.3.5-beta", "2.3.5"), Ordering::Equal);
    }

    #[test]
    fn parse_version_line_variants() {
        assert_eq!(parse_version_line("v2.3.5"), Some("2.3.5".into()));
        assert_eq!(
            parse_version_line("cfst version v2.4.0"),
            Some("2.4.0".into())
        );
        assert_eq!(parse_version_line("2.3.5"), Some("2.3.5".into()));
        // cfst -v 首行之后的内容(自检版本联网提示)不应误判出错误版本
        assert_eq!(parse_version_line("检查版本更新中..."), None);
        assert_eq!(
            parse_version_line("当前为最新版本 [v2.3.5]!"),
            Some("2.3.5".into())
        );
    }

    #[test]
    fn parse_local_version_skips_self_check_lines() {
        // v2.3.4 引擎 + 官方已发 v2.3.5:自检行里的 [v2.3.5] 是远端版本,不得误报
        let only_self_check = [
            "检查版本更新中...".to_string(),
            "当前为最新版本 [v2.3.5]!".to_string(),
        ];
        assert_eq!(parse_local_version(only_self_check.into_iter()), None);
        // 版本行与自检行交错(实际竞态输出)
        let mixed = [
            "检查版本更新中...".to_string(),
            "v2.3.4".to_string(),
            "当前为最新版本 [v2.3.5]!".to_string(),
        ];
        assert_eq!(parse_local_version(mixed.into_iter()), Some("2.3.4".into()));
        // 正常:版本行在前
        let normal = ["v2.3.5".to_string(), "检查版本更新中...".to_string()];
        assert_eq!(
            parse_local_version(normal.into_iter()),
            Some("2.3.5".into())
        );
    }

    #[test]
    fn asset_name_matches_platform() {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_linux_amd64.tar.gz"))
            }
            ("linux", "aarch64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_linux_arm64.tar.gz"))
            }
            ("windows", "x86_64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_windows_amd64.zip"))
            }
            ("windows", "aarch64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_windows_arm64.zip"))
            }
            ("macos", "x86_64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_darwin_amd64.zip"))
            }
            ("macos", "aarch64") => {
                assert_eq!(asset_name().as_deref(), Some("cfst_darwin_arm64.zip"))
            }
            _ => assert!(asset_name().is_none()),
        }
    }

    /// 真实端到端:查询官方 Release → 下载当前平台归档 → 解包 → 就地安装 →
    /// 新 cfst 可运行且版本与 tag 一致(约 10MB 下载;网络不可达时跳过)
    #[test]
    fn real_release_pipeline_downloads_and_installs() {
        let rel = match latest_release() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("跳过:GitHub 查询失败(离线环境): {e}");
                return;
            }
        };
        assert!(rel.tag.starts_with('v'), "tag 形如 v2.3.5: {}", rel.tag);
        let src = match fetch_package(&rel, &mut |_, _| {}) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("跳过:下载/解包失败(离线环境): {e}");
                return;
            }
        };
        assert!(src.join(cfst_file_name()).is_file());
        assert!(src.join("ip.txt").is_file());

        // 安装到空目录并验证新引擎可运行
        let target = std::env::temp_dir().join(format!(
            "cfst-update-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        install_from(&src, &target).expect("安装失败");
        let new_cfst = target.join(cfst_file_name());
        assert!(new_cfst.is_file());
        let ver = query_version(&new_cfst).expect("新 cfst -v 无版本输出");
        assert_eq!(ver, rel.version, "新引擎版本应与 Release tag 一致");
        let _ = std::fs::remove_dir_all(&target);
        if let Some(p) = src.parent() {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}
