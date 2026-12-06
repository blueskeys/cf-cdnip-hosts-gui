//! 系统托盘 + 关窗后台运行(三平台)。
//!
//! 实现方式按平台分工:
//! - Windows:子类化主窗口 WndProc 拦截 WM_CLOSE —— winit 收不到关闭事件,
//!   也就不会触发 eframe「粘滞 close_requested → 每帧 CancelClose → 每帧强制重绘」
//!   的死循环(那种做法后台 CPU 会被打满)。托盘左键单击/菜单「显示主窗口」直接
//!   ShowWindow;菜单「退出」放行 WM_CLOSE 真正退出。
//! - Linux/macOS:WM_CLOSE 拦截不可行,走 eframe 官方路径 —— app.rs 在 update()
//!   里轮询 close_requested,发 CancelClose 后调用本模块 hide_window()。
//!   Linux 托盘用 tray-icon 的 ksni 后端(纯 Rust D-Bus StatusNotifierItem,
//!   无 GTK/libappindicator 系统依赖),自带工作线程,与 eframe 事件循环解耦。
//!
//! Linux 托盘宿主探测:GNOME 默认不带托盘(需 AppIndicator 扩展)、KDE/XFCE 原生支持。
//! 若无宿主仍允许「关窗隐藏」,应用会变成无窗口无托盘的僵尸进程,因此关窗前用
//! busctl 查询 org.kde.StatusNotifierWatcher 是否在位;查询失败(无 busctl/无会话
//! 总线)时保守假定为可用。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use eframe::egui;

/// 托盘「退出」置位后,放行关闭,程序真正退出
pub static FORCE_EXIT: AtomicBool = AtomicBool::new(false);
/// 窗口刚被隐藏到托盘(UI 线程轮询记录一次日志)
pub static HIDDEN_ONCE: AtomicBool = AtomicBool::new(false);
/// 当前处于隐藏状态(UI 线程据此跳过 UI 构建,避免隐藏窗口无限重绘)
pub static HIDDEN: AtomicBool = AtomicBool::new(false);
/// run_gui 在 Wayland 会话下为支持「关窗完全隐藏」切到 X11 后端
/// (KDE 等合成器默认开启;GNOME/mutter 因拒绝客户端激活默认关闭,
/// 可用 CF_HOSTS_GUI_FORCE_X11=1 强制;eframe event_loop_builder 钩子 +
/// winit with_x11)。窗口实际跑在 XWayland 上,Visible(false) 可用,
/// is_wayland() 据此排除 Wayland 判定。
#[cfg(target_os = "linux")]
pub static X11_FORCED: AtomicBool = AtomicBool::new(false);

static CTX: OnceLock<egui::Context> = OnceLock::new();
/// init() 成功创建托盘图标(决定关窗能否进托盘)
static TRAY_OK: AtomicBool = AtomicBool::new(false);

/// 关窗决策:满足「配置开启 + 托盘可用 + 非托盘退出」才拦截关窗隐藏,
/// 否则放行走默认退出。纯函数,selftest 覆盖全部组合。
pub fn should_hide_on_close(close_to_tray: bool, tray_available: bool, force_exit: bool) -> bool {
    close_to_tray && tray_available && !force_exit
}

/// 托盘功能当前是否可用(决定「关窗 = 进托盘」还是「关窗 = 退出」)。
/// Linux 每次实时查询:用户中途装上/卸掉 AppIndicator 扩展都能即时生效。
/// (Windows 关窗由 WndProc 直接拦截,不经过本函数)
#[cfg_attr(windows, allow(dead_code))]
pub fn available() -> bool {
    if !TRAY_OK.load(Ordering::SeqCst) {
        return false;
    }
    #[cfg(target_os = "linux")]
    return tray_host_present();
    #[cfg(not(target_os = "linux"))]
    true
}

/// 隐藏窗口到托盘(非 Windows 平台;Windows 由 WndProc 直接处理 WM_CLOSE)
#[cfg(not(windows))]
pub fn hide_window(ctx: &egui::Context) {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        // Wayland 协议不允许客户端隐藏(unmap)自己的窗口,winit 的 Visible(false)
        // 是 no-op;只能请求合成器最小化(xdg_toplevel.set_minimize)。
        // 最小化后客户端无法编程还原,需用户从任务栏/程序坞点击恢复。
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        return;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
}

/// 关窗进托盘后 UI 记日志用的补充说明(空 = 常规隐藏)
pub fn hidden_note() -> &'static str {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        return "(Wayland 下窗口为最小化而非隐藏,可从任务栏/程序坞恢复)";
    }
    ""
}

/// 窗口是否跑在原生 Wayland 后端。注意 winit 0.29 已移除 WINIT_UNIX_BACKEND
/// 环境变量,后端实际由 X11_FORCED 记录的 run_gui 决策决定(强制 X11 后即非 Wayland)。
#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() && !X11_FORCED.load(Ordering::SeqCst)
}

/// 查询会话总线上是否有 StatusNotifierWatcher(托盘宿主)。
/// busctl 不存在 / 无会话总线等任何失败 → 假定可用(宁可多试,不可误杀)。
#[cfg(target_os = "linux")]
fn tray_host_present() -> bool {
    let out = std::process::Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            "org.kde.StatusNotifierWatcher",
        ])
        .output();
    match out {
        // 成功输出形如 "b true" / "b false"
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().ends_with("true"),
        _ => true,
    }
}

// ---------- Linux:经 X 协议激活窗口(绕开 WM 焦点抢占防护) ----------

/// 用独立 X 连接激活窗口(解除最小化 + 置前 + 聚焦),返回是否发出请求。
///
/// 背景:mutter 的 focus-stealing-prevention 拒绝 timestamp=0 的
/// `_NET_ACTIVE_WINDOW` 请求(shell 日志:"Buggy client ... timestamp of 0"),
/// 而 winit 的 `set_minimized(false)` 与 xdotool 发的都是 0 —— 于是托盘
/// 「显示主窗口」唤不回被合成器最小化的窗口:egui 的 `Visible(true)` 对
/// 已映射但处于 Iconic 状态的窗口是空操作,窗口永远回不来。
/// 做法:临时建 InputOnly 窗口并以 PropModeAppend 改属性,从 PropertyNotify
/// 事件取得服务器当前时间戳,再向根窗口发 `_NET_ACTIVE_WINDOW`
/// (source=2,等价 dock 类请求 + 真实时间戳)。全程使用自有连接,
/// 不触碰 winit 的事件队列。
#[cfg(target_os = "linux")]
pub(crate) fn x11_activate_window() -> bool {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt as _, CreateWindowAux,
        EventMask, PropMode, WindowClass,
    };
    use x11rb::wrapper::ConnectionExt as _; // change_property32 便捷方法

    let Ok((conn, screen)) = x11rb::connect(None) else {
        eprintln!("托盘激活:x11 连接失败");
        return false;
    };
    let root = conn.setup().roots[screen].root;

    // 目标窗口:根窗口 _NET_CLIENT_LIST 里按标题找(单实例,取首个命中)
    let net_clients = match conn
        .intern_atom(false, b"_NET_CLIENT_LIST")
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(r) => r.atom,
        None => {
            eprintln!("托盘激活:intern _NET_CLIENT_LIST 失败");
            return false;
        }
    };
    let list = match conn
        .get_property(false, root, net_clients, AtomEnum::WINDOW, 0, 512)
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(p) => p,
        None => {
            eprintln!("托盘激活:读 _NET_CLIENT_LIST 失败");
            return false;
        }
    };
    let names: Vec<(u32, Vec<u8>)> = list
        .value
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .map(|w| {
            let name = conn
                .get_property(false, w, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|p| p.value)
                .unwrap_or_default();
            (w, name)
        })
        .collect();
    eprintln!(
        "托盘激活:候选窗口 {:?}",
        names
            .iter()
            .map(|(w, n)| (w, String::from_utf8_lossy(n)))
            .collect::<Vec<_>>()
    );
    let Some((win, _)) = names.into_iter().find(|(_, n)| n == b"CF Hosts GUI") else {
        eprintln!("托盘激活:未按标题命中目标窗口");
        return false;
    };

    // 取服务器时间戳:一次性 InputOnly 窗口上追加属性 → PropertyNotify.time
    let ts_win = match conn.generate_id() {
        Ok(w) => w,
        Err(_) => return false,
    };
    if conn
        .create_window(
            0, // depth:InputOnly 固定 0
            ts_win,
            root,
            -1,
            -1,
            1,
            1,
            0, // border
            WindowClass::INPUT_ONLY,
            0, // visual id 0 = CopyFromParent
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .is_err()
    {
        return false;
    }
    let ts_atom = match conn
        .intern_atom(false, b"CF_HOSTS_GUI_TS")
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(r) => r.atom,
        None => return false,
    };
    if conn
        .change_property32(
            PropMode::APPEND,
            ts_win,
            ts_atom,
            AtomEnum::CARDINAL,
            &[0u32],
        )
        .is_err()
    {
        return false;
    }
    if conn.flush().is_err() {
        return false;
    }
    let time = match conn.wait_for_event() {
        Ok(x11rb::protocol::Event::PropertyNotify(e)) => e.time,
        other => {
            eprintln!("托盘激活:等 PropertyNotify 失败({other:?})");
            let _ = conn.destroy_window(ts_win);
            let _ = conn.flush();
            return false;
        }
    };
    let _ = conn.destroy_window(ts_win);
    let _ = conn.flush();

    // _NET_ACTIVE_WINDOW:data.l = [source=2, timestamp, 0, 0, 0]
    let atom = match conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()
        .and_then(|c| c.reply().ok())
    {
        Some(r) => r.atom,
        None => return false,
    };
    let msg = ClientMessageEvent::new(
        32,
        win,
        atom,
        ClientMessageData::from([2u32, time, 0, 0, 0]),
    );
    let sent = conn
        .send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            msg,
        )
        .is_ok();
    let flushed = conn.flush().is_ok();
    eprintln!("托盘激活:window=0x{win:x} time={time} sent={sent} flushed={flushed}");
    sent && flushed
}

// ---------- 非 Windows:显示/退出(经由 eframe viewport 命令) ----------

#[cfg(not(windows))]
fn tray_show_window() {
    // 原生 Wayland:协议不允许客户端唤回最小化窗口(winit focus_window 为空实现),
    // 保持 HIDDEN 不变(若清掉会让最小化窗口全速重绘);恢复路径是任务栏/程序坞点击。
    // X11/XWayland(含强制 X11)后端:发带时间戳的激活消息还原窗口。
    #[cfg(target_os = "linux")]
    if is_wayland() {
        return;
    }
    HIDDEN.store(false, Ordering::SeqCst);
    // Linux 强制 X11 后端时:先发带真实时间戳的激活消息,把被 WM 最小化的窗口
    // 还原并置前(Visible(true) 对 Iconic 窗口无效、Focus 会被 mutter 拒绝);
    // 再补 winit 的 Visible,保证隐藏过(已 Unmap)时其内部状态一致。
    #[cfg(target_os = "linux")]
    if X11_FORCED.load(Ordering::SeqCst) {
        let _ = x11_activate_window();
    }
    if let Some(ctx) = CTX.get() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
}

#[cfg(not(windows))]
fn tray_quit() {
    FORCE_EXIT.store(true, Ordering::SeqCst);
    if let Some(ctx) = CTX.get() {
        // 触发一次 close_requested:app.rs 看到 FORCE_EXIT 不再 CancelClose,
        // eframe 走默认退出流程
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    } else {
        std::process::exit(0);
    }
}

// ---------- 托盘创建 + 事件(三平台共用) ----------

/// 创建托盘图标与菜单;失败仅影响「关窗后台运行」便利性,不阻塞 GUI
pub fn init(ctx: &egui::Context) -> Result<(), String> {
    let _ = CTX.set(ctx.clone());
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{TrayIconBuilder, TrayIconEvent};

    let menu = Menu::new();
    // 原生 Wayland 下客户端无法编程唤回最小化窗口,菜单项改为置灰提示
    // (恢复路径是任务栏/程序坞点击);X11/XWayland 后端保留可用的「显示主窗口」
    #[cfg(target_os = "linux")]
    let (show_label, show_enabled) = if is_wayland() {
        ("窗口已最小化,请点任务栏图标恢复", false)
    } else {
        ("显示主窗口", true)
    };
    #[cfg(not(target_os = "linux"))]
    let (show_label, show_enabled) = ("显示主窗口", true);
    let show = MenuItem::with_id("show", show_label, show_enabled, None);
    let quit = MenuItem::with_id("quit", "退出", true, None);
    menu.append(&show).map_err(|e| e.to_string())?;
    menu.append(&quit).map_err(|e| e.to_string())?;

    let icon = tray_icon::Icon::from_rgba(crate::icons::icon_rgba_64(), 64, 64)
        .map_err(|e| e.to_string())?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("cf-hosts-gui · 后台运行中")
        .with_icon(icon)
        .build()
        .map_err(|e| e.to_string())?;
    *KEEP_ALIVE.lock().unwrap() = Some(KeepAliveTray(tray));
    TRAY_OK.store(true, Ordering::SeqCst);

    // 事件走全局 handler(tray-icon 与 eframe 各自持有事件循环,不共享 winit 事件)
    MenuEvent::set_event_handler(Some(|e: MenuEvent| match e.id().as_ref() {
        "show" => tray_show_window(),
        "quit" => tray_quit(),
        _ => {}
    }));
    TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
        // 左键单击恢复窗口(双击会连发两次 Click,同样生效;右键留给菜单)
        if let tray_icon::TrayIconEvent::Click {
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
            ..
        } = e
        {
            tray_show_window();
        }
    }));

    #[cfg(windows)]
    subclass_main_window();

    #[cfg(target_os = "linux")]
    if !tray_host_present() {
        eprintln!("托盘:未检测到托盘宿主(GNOME 需 AppIndicator 扩展),关窗将直接退出");
    }

    // 30s 兜底唤醒:定时任务已由独立线程调度(不依赖重绘),此处只负责
    // 唤醒 UI 刷新状态显示(X11/Windows 有效;原生 Wayland 最小化时无害)
    let heartbeat = ctx.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        heartbeat.request_repaint();
    });
    Ok(())
}

/// TrayIcon 必须保活,否则托盘图标立即消失。
/// Windows 实现内部是 Rc,Linux/macOS 也仅在工作线程上活动(事件走全局 handler),
/// 我们构造后不再跨线程调用它,包一层 Send/Sync 仅用于塞进 static。
struct KeepAliveTray(#[allow(dead_code)] tray_icon::TrayIcon);
unsafe impl Send for KeepAliveTray {}
unsafe impl Sync for KeepAliveTray {}
static KEEP_ALIVE: std::sync::Mutex<Option<KeepAliveTray>> = std::sync::Mutex::new(None);

/// UI 上下文副本(后台定时链路完成后唤醒 UI;未初始化时为 None)
pub fn ctx_opt() -> Option<egui::Context> {
    CTX.get().cloned()
}

/// 退出前注销托盘图标:Drop 里会向 D-Bus 注销 StatusNotifierItem(并等宿主
/// 确认),避免「程序退出了、面板图标还残留到鼠标划过才消失」。必须在创建
/// 托盘的同一线程调用(内部含 Rc;run_native 返回后的主线程正合适)。
/// 看门狗兜底:会话总线异常时注销可能不返回,2s 后强制放行退出。
pub fn shutdown() {
    let Some(t) = KEEP_ALIVE.lock().unwrap().take() else {
        return;
    };
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        std::process::exit(0);
    });
    drop(t);
}

// =========================================================================
// Windows 专属:WndProc 子类化拦截 WM_CLOSE + 任务栏按钮控制
// =========================================================================

#[cfg(windows)]
mod win_impl {
    use super::*;

    use std::sync::atomic::AtomicIsize;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        self as wm, CallWindowProcW, EnumWindows, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, SendMessageW,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    };

    /// 隐藏(移屏外)前的窗口位置,恢复时用;初始 [100,100,0,0]
    static SAVED_POS: OnceLock<std::sync::Mutex<[i32; 2]>> = OnceLock::new();

    fn saved_pos() -> &'static std::sync::Mutex<[i32; 2]> {
        SAVED_POS.get_or_init(|| std::sync::Mutex::new([100, 100]))
    }

    pub(super) static HWND_CACHE: AtomicIsize = AtomicIsize::new(0);
    static OLD_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    // ---------- 主窗口子类化:拦截 WM_CLOSE ----------

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> LRESULT {
        if msg == wm::WM_CLOSE && !FORCE_EXIT.load(Ordering::SeqCst) {
            // 关窗 = 移到屏幕外 + 摘掉任务栏按钮。
            // 不能用 SW_HIDE:eframe 0.27/winit 0.29 在窗口隐藏时事件循环会自旋,打满一个核。
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetWindowRect(hwnd, &mut r);
            if r.left > -29000 {
                // 只记录屏幕内的位置(避免重复关窗把 -30000 存进去)
                *saved_pos().lock().unwrap() = [r.left, r.top];
            }
            let ex = GetWindowLongPtrW(hwnd, wm::GWL_EXSTYLE);
            // 先隐藏 → 改样式 → 移屏外 → 再显示:任务栏只在窗口重新显示时按样式
            // 决定建不建按钮,TOOLWINDOW 会让按钮消失。瞬时 SW_HIDE(毫秒级)
            // 不会触发 eframe 隐藏自旋问题
            ShowWindow(hwnd, wm::SW_HIDE);
            SetWindowLongPtrW(hwnd, wm::GWL_EXSTYLE, ex | wm::WS_EX_TOOLWINDOW as isize);
            SetWindowPos(
                hwnd,
                0,
                -30000,
                -30000,
                0,
                0,
                wm::SWP_NOSIZE | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE,
            );
            ShowWindow(hwnd, wm::SW_SHOW);
            // 双保险:直接让任务栏移除按钮(TOOLWINDOW 样式只影响之后新建的按钮)
            taskbar::delete_tab(hwnd);
            HIDDEN.store(true, Ordering::SeqCst);
            HIDDEN_ONCE.store(true, Ordering::SeqCst);
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint(); // 唤醒 UI 线程记日志
            }
            return 0; // 吞掉 WM_CLOSE,不传给 winit(否则 eframe 会退出)
        }
        let old: wm::WNDPROC = std::mem::transmute(OLD_WNDPROC.load(Ordering::SeqCst));
        CallWindowProcW(old, hwnd, msg, wp, lp)
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        let want_pid = lparam as u32;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != want_pid {
            return 1; // 别的进程,继续
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; len as usize + 1];
        GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let title = String::from_utf16_lossy(&buf);
        if title.contains("CF Hosts") {
            HWND_CACHE.store(hwnd as isize, Ordering::SeqCst);
            return 0; // 找到,停止枚举
        }
        1
    }

    /// 在本进程内定位主窗口(按进程 id + 标题前缀)
    fn find_main_window() -> Option<isize> {
        unsafe {
            EnumWindows(Some(enum_cb), std::process::id() as LPARAM);
            let h = HWND_CACHE.load(Ordering::SeqCst);
            (h != 0).then_some(h)
        }
    }

    /// 子类化主窗口;失败仅影响「关窗隐藏」便利性,不阻塞 GUI
    pub(super) fn subclass_main_window() {
        std::thread::spawn(|| {
            // 窗口可能尚未完成创建,重试最多 10 秒
            for _ in 0..100 {
                if let Some(h) = find_main_window() {
                    unsafe {
                        let old = SetWindowLongPtrW(
                            h as HWND,
                            wm::GWLP_WNDPROC,
                            subclass_proc as *const () as usize as isize,
                        );
                        if old != 0 {
                            OLD_WNDPROC.store(old, Ordering::SeqCst);
                            return;
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            eprintln!("托盘:未能定位主窗口句柄,关窗将直接退出");
        });
    }

    // ---------- 任务栏按钮控制(windows-sys 未暴露 vtable,手工声明 COM 接口) ----------

    mod taskbar {
        use windows_sys::core::GUID;
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
        };

        // CLSID_TaskbarList / IID_ITaskbarList,来自 Shell SDK 文档
        const CLSID_TASKBARLIST: GUID = GUID {
            data1: 0x56FDF344,
            data2: 0xFD6D,
            data3: 0x11D0,
            data4: [0x95, 0x8A, 0x00, 0x60, 0x97, 0xC9, 0xA0, 0x90],
        };
        const IID_ITASKBARLIST: GUID = GUID {
            data1: 0x56FDF342,
            data2: 0xFD6D,
            data3: 0x11D0,
            data4: [0x95, 0x8A, 0x00, 0x60, 0x97, 0xC9, 0xA0, 0x90],
        };

        /// ITaskbarList vtable:IUnknown(3) + HrInit + AddTab + DeleteTab + ActivateTab + SetActiveAlt
        #[repr(C)]
        struct Vtbl {
            _iunknown: [usize; 3],
            hr_init: usize,
            add_tab: usize,
            delete_tab: usize,
            _activate_tab: usize,
            _set_active_alt: usize,
        }
        #[repr(C)]
        struct Itf {
            vtbl: *const Vtbl,
        }

        unsafe fn call(hwnd: HWND, add: bool) {
            // 线程可能已初始化 COM(忽略返回值)
            CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED as u32);
            let mut itf: *mut Itf = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_TASKBARLIST,
                std::ptr::null_mut(),
                CLSCTX_ALL,
                &IID_ITASKBARLIST,
                &mut itf as *mut *mut Itf as *mut *mut core::ffi::c_void,
            );
            if hr != 0 || itf.is_null() {
                return;
            }
            let v = (*itf).vtbl;
            let hr_init: unsafe extern "system" fn(*mut Itf) -> i32 =
                std::mem::transmute((*v).hr_init);
            hr_init(itf);
            let method: unsafe extern "system" fn(*mut Itf, HWND) -> i32 =
                std::mem::transmute(if add { (*v).add_tab } else { (*v).delete_tab });
            method(itf, hwnd);
            let release: unsafe extern "system" fn(*mut Itf) -> usize =
                std::mem::transmute((*v)._iunknown[2]);
            release(itf);
        }

        /// 让任务栏移除该窗口的按钮(窗口保持可见)
        pub unsafe fn delete_tab(hwnd: HWND) {
            call(hwnd, false);
        }

        /// 恢复任务栏按钮
        pub unsafe fn add_tab(hwnd: HWND) {
            call(hwnd, true);
        }
    }

    // ---------- 托盘菜单回调(Windows 直连 Win32) ----------

    pub(super) fn tray_show_window() {
        let h = HWND_CACHE.load(Ordering::SeqCst);
        HIDDEN.store(false, Ordering::SeqCst);
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint(); // 立即恢复完整 UI 绘制
        }
        if h == 0 {
            return;
        }
        let [x, y] = *saved_pos().lock().unwrap();
        unsafe {
            // 清 TOOLWINDOW → 移回原位 → hide/show 切换让任务栏重建按钮
            let ex = GetWindowLongPtrW(h as HWND, wm::GWL_EXSTYLE);
            SetWindowLongPtrW(
                h as HWND,
                wm::GWL_EXSTYLE,
                ex & !(wm::WS_EX_TOOLWINDOW as isize),
            );
            SetWindowPos(
                h as HWND,
                0,
                x,
                y,
                0,
                0,
                wm::SWP_NOSIZE | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE,
            );
            ShowWindow(h as HWND, wm::SW_HIDE);
            ShowWindow(h as HWND, wm::SW_SHOW);
            taskbar::add_tab(h as HWND);
            SetForegroundWindow(h as HWND);
        }
    }

    pub(super) fn tray_quit() {
        FORCE_EXIT.store(true, Ordering::SeqCst);
        let h = HWND_CACHE.load(Ordering::SeqCst);
        if h != 0 {
            // 放行一帧 WM_CLOSE:winit → eframe 默认退出流程
            unsafe { SendMessageW(h as HWND, wm::WM_CLOSE, 0, 0) };
        } else {
            std::process::exit(0);
        }
    }
}

#[cfg(windows)]
use win_impl::{subclass_main_window, tray_quit, tray_show_window};
