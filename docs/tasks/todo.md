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

- [ ] 新建 `.github/workflows/ci.yml`：
  - 触发：`push`（master）+ `pull_request`
  - 步骤：`cargo fmt --check` → `cargo clippy -- -D warnings` → `cargo test`
  - 平台：仅 ubuntu-latest（快、够用；三平台矩阵留给 release.yml）
  - 加 `rust-toolchain` 或固定 stable，避免 CI 与本地版本漂移
- **验证**：推送后 Actions 绿灯；本地 `cargo clippy` / `cargo fmt --check` 先跑通（需先安装 clippy/rustfmt 组件）

## 任务 2：release.yml 打包附带 arm64/macOS 的 cfst

- [ ] 修正过时注释（`release.yml:26`、`:112`、`:135`）：cfst v2.3.5 三平台均有 arm64 资产
- [ ] Windows/Linux job：按 `matrix.target` 选择 `cfst_{os}_{amd64|arm64}` 资产下载
- [ ] macOS job：新增下载 `cfst_darwin_{amd64|arm64}.zip` 并随包分发
- [ ] 确认 deb/rpm 打包路径（`/usr/share/cf-hosts-gui/bin/cfst`）对 arm64 同样生效
- **验证**：打一个测试 tag，检查 6 个产物（3 OS × 2 arch）都含 cfst；`cfst_update.rs` 的在线更新逻辑不动（已正确处理 arm64）

## 任务 3：小问题清理

- [ ] `main.rs:126` 注释「正常应注册为最高权限计划任务」→ 改为内置定时器时代的准确说法
- [ ] `design-system/cf-hosts-gui/MASTER.md`：Category 改为网络工具类；删除对不存在的 `design-system/pages/` 的引用（或确认该目录是否该建）
- [ ] `app.rs:1284` 调度信号 `Mutex.lock().unwrap()`：持锁线程 panic 会毒化锁连带 panic 调度线程 → 改为 `unwrap_or_else(|e| e.into_inner())` 或 `if let Ok`（影响小，顺手处理）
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

- [ ] 按上述结构逐块搬移（纯移动，不改逻辑），每搬一块跑一次 `cargo test`
- [ ] 对外接口不变：`main.rs` / `tray.rs` / `selftest.rs` 引用的 `app::run_gui` / `app::icon_rgba` / `app::png_encode_rgba` 保持可用（re-export 或改引用路径）
- [ ] 拆完后 `cargo clippy -D warnings` 零警告
- **验证**：`cargo test` 9 项 + `--selftest` 18 项全过；手动启动 GUI 各页面正常渲染
- **注意**：这是纯机械移动，diff 大但逻辑零变更；建议单独一个 commit，便于 review 与回滚

## 任务 5：eframe 0.27 → 0.31 升级（单独排期）

- [ ] 先查 eframe 0.28–0.31 的 changelog，列出破坏性变更清单
- [ ] 升级 `Cargo.toml`（eframe / egui_extras / tray-icon / winit 需同步对齐版本）
- [ ] 逐条修复编译错误（预期集中在 egui API：`Ui::` 方法签名、`Context` 用法、winit 事件循环钩子）
- [ ] 三平台手动冒烟：窗口渲染、托盘、Wayland 隐藏、在线更新
- **验证**：`cargo test` + `--selftest` 全过 + 三平台 GUI 冒烟
- **注意**：Linux 的 `winit`/`x11rb` 版本必须与 eframe 依赖图对齐，否则重复编译或 trait 不匹配

---

## 建议执行顺序

1 → 2 → 3 可以合并为一次「CI + 打包 + 清理」提交（半天内完成）；
4 单独一个 commit（拆分 app.rs）；
5 单独排期（升级 eframe，风险最高）。

## Review

（实施完成后填写）