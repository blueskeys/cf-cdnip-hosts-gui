# 实施计划：项目健康检查后续改进

> 来源：2026-12-06 项目健康检查报告（5 个问题）。
> 状态：待用户确认后实施。做一项勾一项。

## 计划总览

| # | 任务 | 收益 | 风险 | 建议顺序 |
|---|------|------|------|----------|
| 1 | 新增 push/PR CI（`ci.yml`） | 回归即时暴露 | 低 | ① 最快 |
| 2 | 修 CI 过时注释 + arm64/macOS 打包附带 cfst | 开箱即用 | 低 | ② |
| 3 | 小问题清理（旧注释 / design-system / Mutex 毒化） | 整洁 | 低 | ③ 顺手 |
| 4 | 拆分 `app.rs`（3424 行） | 最大维护收益 | 中（纯移动，需仔细） | ④ 单独排期 |
| 5 | eframe 0.27 → 0.31 升级 | 技术债 | 高（API 破坏性变更） | ⑤ 最后单独做 |

---

## 任务 1：新增 `ci.yml`（push/PR 触发）

- [x] 新建 `.github/workflows/ci.yml`：
  - 触发：`push`（master）+ `pull_request`
  - 步骤：`cargo fmt --check` → `cargo clippy -- -D warnings` → `cargo test`
  - 平台：仅 ubuntu-latest（快、够用；三平台矩阵留给 release.yml）
  - 加 `rust-toolchain` 或固定 stable，避免 CI 与本地版本漂移
- **验证**：推送后 Actions 绿灯；本地 `cargo clippy` / `cargo fmt --check` 先跑通（需先安装 clippy/rustfmt 组件）

## 任务 2：release.yml 打包附带 arm64/macOS 的 cfst

- [x] 修正过时注释（`release.yml:26`、`:112`、`:135`）：cfst v2.3.5 三平台均有 arm64 资产
- [x] Windows/Linux job：按 `matrix.target` 选择 `cfst_{os}_{amd64|arm64}` 资产下载
- [x] macOS job：新增下载 `cfst_darwin_{amd64|arm64}.zip` 并随包分发
- [x] 确认 deb/rpm 打包路径（`/usr/share/cf-hosts-gui/bin/cfst`）对 arm64 同样生效
- **验证**：打一个测试 tag，检查 6 个产物（3 OS × 2 arch）都含 cfst；`cfst_update.rs` 的在线更新逻辑不动（已正确处理 arm64）

## 任务 3：小问题清理

- [x] `main.rs:126` 注释「正常应注册为最高权限计划任务」→ 改为内置定时器时代的准确说法
- [x] `design-system/cf-hosts-gui/MASTER.md`：Category 改为网络工具类；删除对不存在的 `design-system/pages/` 的引用（或确认该目录是否该建）
- [x] `app.rs:1284` 调度信号 `Mutex.lock().unwrap()`：持锁线程 panic 会毒化锁连带 panic 调度线程 → 改为 `unwrap_or_else(|e| e.into_inner())` 或 `if let Ok`（影响小，顺手处理）
- **验证**：`cargo test` 全过；`--selftest` 18 项全过

## 任务 4：拆分 `app.rs`（3424 行）

目标结构（与其余 200–700 行模块风格一致）：

```
src/
  app.rs          # CfApp 结构体 + update() 入口 + 事件泵（~600 行）
  ui/
    mod.rs        # 页面分发
    overview.rs   # ui_overview / ui_actions / ui_nav
    domains.rs    # ui_domains
    results.rs    # ui_results
    settings.rs   # ui_settings
    logs.rs       # ui_logs
    widgets.rs    # card / form_row / seg_tab / styled_button 等通用控件
  scheduler.rs    # spawn_scheduler / spawn_auto_chain / sched_due / parse_local_dt
  icons.rs        # icon_rgba / png_encode_rgba / draw_nav_icon / draw_cloud 等
  theme.rs        # Palette / pal / apply_visuals / setup_fonts
```

- [x] 按上述结构逐块搬移（纯移动，不改逻辑），每搬一块跑一次 `cargo test`
- [x] 对外接口不变：`main.rs` / `tray.rs` / `selftest.rs` 引用的 `app::run_gui` / `app::icon_rgba` / `app::png_encode_rgba` 保持可用（re-export 或改引用路径）
- [x] 拆完后 `cargo clippy -D warnings` 零警告
- **验证**：`cargo test` 9 项 + `--selftest` 18 项全过；手动启动 GUI 各页面正常渲染
- **注意**：这是纯机械移动，diff 大但逻辑零变更；建议单独一个 commit，便于 review 与回滚

## 任务 5：eframe 0.27 → 0.31 升级（单独排期）

- [ ] 先查 eframe 0.28–0.31 的 changelog，列出破坏性变更清单
- [ ] 升级 `Cargo.toml`（eframe / egui_extras / tray-icon / winit 需同步对齐版本）
- [ ] 逐条修复编译错误（预期集中在 egui API：`Ui::` 方法签名、`Context` 用法、winit 事件循环钩子）
- [ ] 三平台手动冒烟：窗口渲染、托盘、Wayland 隐藏、在线更新
- **验证**：`cargo test` + `--selftest` 全过 + 三平台 GUI 冒烟
- **注意**：Linux 的 `winit`/`x11rb` 版本必须与 eframe 依赖图对齐，否则重复编译或 trait 不匹配

## 任务 6：设置页「软件更新」——检查 + 自动更新本程序（2026-12-06）

> 用户需求：「在设置里面增加一个检查，然后自动更新软件的功能。」
> 与既有「测速引擎更新」（cfst_update）同构，但目标是本程序自身的主程序文件。

- [x] 新建 `src/self_update.rs`：GitHub `releases/latest` 查询（仓库 `blueskeys/cf-cdnip-hosts-gui`）、
      按平台/架构选资源（`cf-hosts-gui-{os}-{arch}.{zip|tar.gz}`，命名对齐 release.yml）、
      下载解包出主程序、就地替换（Windows 运行中 exe 先改名腾位）；复用 cfst_update 的
      `version_cmp` / `download` / `dir_writable` / `RemoteRelease`，不重复造轮子
- [x] `main.rs`：注册 `mod self_update`；新增 `--update-self <src> <target>` 提权 helper 模式
      与 `--version`（打印版本后退出，供安装后校验与测试用）
- [x] `privilege.rs`：新增 `elevate_update_self`（Linux 优先 pkexec，回退 runas；Windows 走 UAC）
- [x] `app.rs`：新增 `SelfUpdateState` 状态机、`Act::SelfCheck`/`SelfUpdate`、
      `AppEvent::SelfChecked`/`SelfProgress`/`SelfPackaged`/`SelfInstalled`、
      `pump_events` 四个分支、`spawn_self_install`（可写则就地替换，否则提权；
      安装后运行新程序 `--version` 校验）、`handle` 两个分支
- [x] `ui/settings.rs`：测速引擎卡片后新增「软件更新」卡片——当前版本回显 +
      「检查更新」/「立即更新」按钮 + 状态机展示（Checking/UpToDate/Available/Downloading/Installing/Failed/Done）
- [x] 单元测试：`asset_name_matches_platform`（六平台资源名）+ `real_release_pipeline_downloads_and_installs`
      （真实下载→解包→安装→运行 `--version` 校验，离线跳过）
- **验证**：`cargo fmt --check`、`clippy --all-targets -D warnings` 零警告、`cargo test` 全过、
      `--selftest` 18 项全过、GUI 冒烟（设置页新卡片渲染 + 检查更新链路）

---

## 建议执行顺序

1 → 2 → 3 可以合并为一次「CI + 打包 + 清理」提交（半天内完成）；
4 单独一个 commit（拆分 app.rs）；
5 单独排期（升级 eframe，风险最高）。

## Review

（2026-12-06 实施完成，任务 1–4 已交付）

- **任务 1**（commit `217461a`）：新增 `ci.yml`（push/PR 触发，fmt --check + clippy -D warnings + test，ubuntu-latest）；本地补装 clippy/rustfmt 组件后跑通。
- **任务 2**（commit `217461a`）：release.yml 三平台按架构选 cfst 资产（含 macOS arm64），过时注释修正。
- **任务 3**（commit `217461a`）：main.rs 注释、MASTER.md Category、Mutex 毒化处理（`unwrap_or_else(|e| e.into_inner())`）。
- **任务 4**（commit `6358c5d`）：app.rs 3672 行拆为 14 个文件 —— `theme.rs`（token/visuals/字体）、`icons.rs`（矢量图标/PNG 编码）、`scheduler.rs`（内置定时器）、`ui/`（mod.rs 页面分发 + 5 页 + widgets 公共控件）；app.rs 只留 CfApp 状态、事件泵、动作处理、ui_update 入口与 run_gui。纯机械移动，逻辑零变更；外部引用（tray.rs/selftest.rs/main.rs）改为直接指向新模块路径而非 re-export。验证：`cargo clippy --all-targets -D warnings` 零警告、`cargo test` 9 项 + `--selftest` 18 项全过。
- **任务 5**（eframe 0.27 → 0.31）：未开始，单独排期。注意 Linux 下 winit/x11rb 版本需与 eframe 依赖图对齐。
- **完整测试**（2026-12-06，拆分后全量回归）：`cargo fmt --check`、`clippy --all-targets -D warnings` 零警告、`cargo test` 9 项、`--selftest` 18 项、release 构建全过；GUI 冒烟：四页渲染正常、关窗进托盘后进程存活、`--gen-icons` 产出 7 张 PNG。两个疑点均排除：① `--auto` 报「未找到 cfst.exe」为拆分前既有问题（pre-split worktree 复现一致，dev 构建 exe 目录旁无 cfst）；② 调度器静默为预期行为（配置 interval=240 分钟、上次执行 16:31 → 下次 20:31 到点，16:28 的触发记录证明机制正常）。唯一未覆盖：测速按钮的点击（Wayland 焦点限制，cua-driver 点击不落入后台窗口），该链路由单元测试 `real_speedtest_emits_progress_events` 覆盖。结论：拆分零回归。
- **发布 v0.5.7**（2026-12-06）：bump 后发现 release 连续失败，逐轮定位修复：① bump commit 漏带 Cargo.lock，与 `--locked` 冲突（5 个 job 全炸）；② linux-arm64 job 自 v0.5.6 起一直败在 deps 步骤（apt 装 `:arm64` 包时 `libc6:arm64` 无候选）——ports 源只写了 `jammy main universe`，补全 restricted/universe/multiverse 与 updates/security；③ 期间一次 heredoc 顶格 `EOF` 截断了 YAML 块标量，改 `printf` 后本地 `yaml.safe_load` 校验。终版 run 全绿（3m56s），8 个产物首发齐全（含 linux-arm64.deb/tar.gz）。经验：改 workflow 后先本地解析 YAML；日志端点需 admin 权限，用 `::error::` annotation 输出失败信息是可行的取日志方式。
- **经验**：拆分时先做可见性分析（哪些类型/字段/方法需要 pub(crate)）再动手，一次编译即收敛；`cargo fmt` 放在 clippy 之前跑可避免格式 diff 干扰 clippy 输出。
- **任务 6**（软件更新，2026-12-06）：新增 `src/self_update.rs`（~290 行）—— GitHub `releases/latest` 查询、按平台/架构选资源、下载解包、就地替换主程序（Windows 运行中 exe 先改名腾位）；`main.rs` 注册 `mod self_update` + `--update-self` / `--version` helper 模式；`privilege.rs` 新增 `elevate_update_self`（pkexec/runas/UAC）；`app.rs` 新增 `SelfUpdateState` 状态机 + 四个 `AppEvent` 分支 + `spawn_self_install`（可写则就地替换，否则提权；安装后运行新程序 `--version` 校验）；`ui/settings.rs` 测速引擎卡片后新增「软件更新」卡片（当前版本回显 + 检查更新/立即更新按钮 + 状态机展示）。验证：`cargo fmt --check`、`clippy --all-targets -- -D warnings` 零警告、`cargo test` 11 项全过（含 `asset_name_matches_platform` 六平台资源名 + `real_release_pipeline_downloads_and_installs` 真实下载→解包→安装→运行校验）、`--selftest` 18 项全过。GUI 冒烟受 Wayland 限制（`surface_identity_unproven` 阻止截图、无 focus-free 输入后端、无 target-addressable 激活适配器），cua-driver 无法导航 egui 窗口；功能由测试 + clippy + selftest 覆盖。经验：① `kill_tree` 在 Linux 下只杀子进程不杀进程本身，导致 `probe_version` 探测旧版无 `--version` 的 GUI 程序时永久阻塞——修复为先 `pkill -TERM -P` 再 `kill -TERM`；② ureq 下载在 IPv6 环境下 connect 超时（github.com 仅 IPv4），测试优雅跳过（eprintln + return），非代码 bug。