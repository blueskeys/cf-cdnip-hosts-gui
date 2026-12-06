# CF Hosts GUI

Cloudflare 优选 IP 管理工具(Rust + egui):调用 [XIU2/CloudflareSpeedTest](https://github.com/XIU2/CloudflareSpeedTest) 测速,把最优 IP 以**区块化**方式写入 hosts,支持一键更新与定时无人值守更新。三平台(Windows / Linux / macOS)× 双架构(x64 / arm64)。

## 功能

- **域名管理**:添加/移除要优选的 CF 域名,支持为单个域名手动固定 IP(否则自动跟第一名)
- **一键测速并更新**:cfst 测速 → 解析结果 → 提权写入 hosts → 刷新 DNS,一个按钮完成(Windows 弹 UAC,Linux 需 sudo)
- **测速引擎在线更新**:设置页手动「检查更新 / 立即更新」,自动匹配当前平台/架构的官方
  Release 包(linux tar.gz / windows·macos zip),下载解包后整体替换 cfst 与 ip.txt;
  目标是系统目录时弹授权窗口(Linux pkexec、Windows UAC、macOS 管理员授权)
- **安全写入**:
  - 只动 `# --- cf-hosts-gui BEGIN/END ---` 标记内的自有区块,绝不碰用户其他内容
  - 区块外的同域名旧记录(如手工加的)自动注释接管,diff 全程记录
  - 写入前双备份(etc 目录 + 数据目录 `backups/`)、写入后读回校验、失败自动回滚
  - 「还原全部」一键移除管理区块
- **定时更新**:内置定时器(跨平台,无需注册系统计划任务),到点自动跑完整链路;
  独立后台线程调度,与窗口可见性解耦 —— 关窗最小化、甚至 Wayland 下 UI 停帧都照常触发
- **系统托盘后台运行**:关闭窗口最小化到托盘继续定时更新,托盘左键/菜单恢复,「退出」才真正结束
- **Cloudflare DNS 动态发布**:写入 hosts 成功后把最优 IP 更新为发布域名的灰云 A 记录
- **0 条结果保护**:cfst 测速失败/空结果时保留现有 hosts 不动

## 运行模式

| 命令 | 说明 |
|------|------|
| `cf-hosts-gui` | GUI 模式(普通权限,写 hosts 时提权) |
| `cf-hosts-gui --auto` | 无头模式:测速 → 更新 hosts → 写日志 → 退出 |
| `cf-hosts-gui --write-hosts <job.json>` | 提权 helper(GUI 内部调用,勿手动执行) |
| `cf-hosts-gui --update-cfst <解包目录> <目标目录>` | 引擎更新提权 helper(勿手动执行) |
| `cf-hosts-gui --selftest` | 核心逻辑自检,不触碰系统文件 |
| `cf-hosts-gui --gen-icons <dir>` | 生成 hicolor PNG 图标(开发/打包用) |

## Linux 安装

### 方式一:.deb(推荐,系统集成)

```bash
sudo apt install ./cf-hosts-gui-linux-x64.deb    # 或 arm64
```

自动安装:二进制 `/usr/bin/cf-hosts-gui`、cfst 引擎 `/usr/share/cf-hosts-gui/bin/`(x64/arm64 包均附带)、
桌面入口与多尺寸图标(`.desktop` + hicolor,任务栏/程序坞显示应用图标必需,`StartupWMClass=cf-hosts-gui`)。

### 方式二:tar.gz + install.sh(用户级,免 sudo)

```bash
tar -xzf cf-hosts-gui-linux-x64.tar.gz
./install.sh          # 装到 ~/.local/bin 与 ~/.local/share
```

### 托盘说明(Linux)

- 托盘走 [StatusNotifierItem](https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/)(纯 D-Bus,无 GTK/libappindicator 依赖):**KDE / XFCE / Unity 原生支持**;
  **GNOME 需安装 AppIndicator 扩展**(Ubuntu 桌面版默认已装,极简安装或 vanilla GNOME 需手动:
  `sudo apt install gnome-shell-extension-appindicator` 后重新登录)
- 未检测到托盘宿主时,关闭窗口 = 直接退出(不会把程序收进"看不见的托盘")
- **Wayland 说明**:Wayland 协议不允许客户端隐藏或重新显示自己的窗口。
  **GNOME(mutter)会话默认原生 Wayland 运行**:窗口启动必开,关窗 = 最小化,
  从任务栏/程序坞点击恢复(客户端无法编程唤回,托盘菜单处有置灰提示);
  **KDE 等其他合成器**在 XWayland 可用时自动改用 X11 后端,关窗完全隐藏
  (与 Windows 一致),托盘左键/菜单可编程还原。环境变量可覆盖:
  `CF_HOSTS_GUI_NATIVE_WAYLAND=1` 强制原生(关窗 = 最小化);
  `CF_HOSTS_GUI_FORCE_X11=1` 强制 X11(mutter 的焦点抢占防护可能让窗口无法唤回,自担风险)
- **关窗后任务栏/托盘还有图标?** 这表示程序仍在后台运行(关窗进托盘,
  定时任务照常执行);要彻底退出请用托盘菜单「退出」,退出时会向面板
  注销托盘图标。若不想要后台运行,在设置页关掉「关闭窗口时最小化到托盘」
- 写 hosts 需要权限:GUI 内触发写入时按系统配置弹 sudo 密码框,或用 `sudo cf-hosts-gui` 启动一次

### 图标不显示?

任务栏图标依赖 `.desktop` 文件与窗口标识(`WM_CLASS`/`app_id`)匹配 —— 用 .deb 或 `install.sh`
安装即可;直接运行裸二进制时桌面环境无从得知应用身份,属预期现象。

## 构建

```bash
cargo build --release        # 需 rustc 1.90+(stable 即可)
cargo test && ./target/release/cf-hosts-gui --selftest
```

- Linux 需 `libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev`(发行版常规开发包)
- Windows:rustup(GNU 工具链,`D:\rustup` / `D:\cargo`)+ WinLibs MinGW(`dlltool`,windows-sys 编译需要)。
  正式发布用 GitHub Actions 的 `windows-latest`(预装 VS 2022)云端出 msvc 版
- 修改程序内图标绘制(`src/app.rs` 的 `icon_rgba`)后,重新生成静态图标:
  `./target/release/cf-hosts-gui --gen-icons assets/icons`(产物提交入库,打包脚本直接引用)

## 分发打包

目录结构(exe 同级):

```
cf-hosts-gui/
├── cf-hosts-gui(.exe)
└── bin/
    ├── cfst(.exe)      # 测速引擎(GPL-3.0,须随包附带其 LICENSE,见 bin/cfst-LICENSE)
    └── ip.txt          # Cloudflare 官方 IP 段
```

cfst 依次探测:`bin/cfst` → 可执行文件同目录 → `../share/cf-hosts-gui/bin/cfst`(安装布局)→
开发目录布局(`../cfst_windows_amd64/`),也可在设置页指定绝对路径。

### 测速引擎更新

设置页「测速引擎」卡片支持手动检查并更新 cfst(不自动联网):

- 「检查更新」查询 [XIU2/CloudflareSpeedTest](https://github.com/XIU2/CloudflareSpeedTest) 最新 Release,
  按当前平台/架构挑包(x64 → amd64,arm64 → arm64;不支持的平台提示手动下载)
- 「立即更新」下载官方归档 → 校验大小 → 解包 → 就地替换**当前测速所用路径**的 cfst 与 ip.txt
  (替换前记录新引擎版本,替换后回读校验);目标目录不可写(如 deb 的 `/usr/share`)时
  自动弹授权窗口:`--update-cfst` helper 以 root/管理员执行原子替换
- 版本探测兼容 cfst v2.3.x 的输出差异(裸版本行可能在 stdout 或 stderr,且其自带的
  「检查版本更新」输出会被跳过,避免把远端最新版误当本地版本)

## 许可

- 本项目代码:另行声明(未指定前按版权所有处理)
- `bin/cfst`:GPL-3.0,独立进程调用不传染本项目代码;随包分发须附其 LICENSE 与来源说明
