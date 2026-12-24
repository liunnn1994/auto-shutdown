//! # auto-shutdown —— 自动关机守护（心跳失联自动关机）
//!
//! 工作方式概览：
//!
//! 1. 插在市电上的 ESP8266 持续广播，PC 默认通过无线扫描随机挑战认证其在线状态；
//! 2. 本软件在 PC 上运行：主界面负责配置与状态展示，托盘常驻，
//!    广播监控每轮结束等待 15 秒；
//! 3. 默认连续 60 秒心跳无响应 → 按失联策略弹出置顶的 60 秒
//!    关机倒计时，倒计时结束无人干预则自动关机。
//!
//! 模块划分：
//! - [`protocol`] 通信协议常量与报文定义
//! - [`monitor`]  心跳 / 扫描 / 测试（后台线程）
//! - [`tray`]     系统托盘
//! - [`autostart`] 开机启动开关（任务计划程序，无需管理员权限）
//! - [`win32`]    原生窗口辅助（隐藏 / 恢复 / 拦截最小化）
//! - [`countdown`] 关机倒计时弹窗
//! - [`app`]      主界面与事件主控
//! - [`logger`]   文件日志（~/.auto-shutdown/logs，按天分割，保留 30 天）
//!
//! release 构建下标记为纯 GUI 程序，启动时不再弹出控制台黑框；
//! debug 构建保留控制台以便查看日志输出。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod autostart;
mod config;
mod countdown;
mod events;
mod logger;
mod monitor;
mod protocol;
mod radio;
mod radio_protocol;
mod tray;
mod ui;
mod win32;

use app::{AppModel, MAIN_WINDOW_TITLE};
use events::{AppEvent, MonitorCommand};

fn main() {
    // 仅执行无线诊断，不启动界面、自启动注册、失联监控或关机。
    if std::env::args().any(|arg| arg == "--radio-check") {
        logger::init();
        match radio::discover() {
            Ok(devices) => {
                crate::log_info!("无线扫描诊断完成，认证设备数={}", devices.len());
                for device in devices {
                    crate::log_info!("认证广播设备 {}", device.addr);
                }
            }
            Err(error) => {
                crate::log_error!("无线扫描诊断失败: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    // 文件日志：~/.auto-shutdown/logs/，按天分割，自动清理 30 天前的日志
    logger::init();
    crate::log_info!("程序启动 v{}", env!("CARGO_PKG_VERSION"));
    // panic 也留痕（release 下 panic = abort，hook 仍会先执行再退出）
    std::panic::set_hook(Box::new(|info| {
        crate::log_error!("panic: {info}");
    }));

    // 开机启动任务路径同步：无论哪个副本（debug / release / 移动后的
    // exe）最后启动，都把计划任务的执行路径替换为当前程序。必须在单
    // 实例检查之前同步执行——即使本次启动因已有实例而退出，路径接管
    // 也要完成，“最后一次启动的 exe 接管开机启动”。
    match autostart::sync_registration() {
        Ok(true) => crate::log_info!("已将开机启动任务指向当前程序"),
        Ok(false) => {}
        Err(e) => crate::log_warn!("开机启动任务同步失败: {e}"),
    }

    // 单实例保护：已有实例运行时，把它的主窗口恢复置前，然后直接退出
    if !win32::ensure_single_instance(MAIN_WINDOW_TITLE) {
        return;
    }

    // 静默启动：本次进程是开机自启动的计划任务拉起的（带
    // `--from-autostart` 参数），主窗口创建后直接隐藏到托盘，不打扰用户。
    // 手动双击启动时该值为 false，界面照常显示。
    let silent_start = autostart::launched_by_task();
    if silent_start {
        crate::log_info!("检测到开机自启动启动参数，主窗口将静默进入托盘");
    }

    // 事件通道：所有后台来源（托盘 / 心跳线程 / 倒计时弹窗）统一发到这里，
    // 由 UI 主循环串行处理，避免多线程同时操作 UI 状态。
    let (event_tx, event_rx) = futures::channel::mpsc::unbounded::<AppEvent>();
    // 命令通道：UI -> 心跳监控线程
    let (cmd_tx, cmd_rx) = futures::channel::mpsc::unbounded::<MonitorCommand>();

    let settings = config::Settings::load();
    crate::log_info!(
        "关机策略：失联 {} 秒，倒计时 {} 秒",
        settings.heartbeat_timeout_seconds,
        settings.countdown_seconds
    );
    // NSH rendering lives on engine threads; all native windows and tray work share this thread.
    let result = std::thread::Builder::new()
        .name("windows-ui".into())
        .stack_size(8 << 20)
        .spawn(move || run_ui(event_tx, event_rx, cmd_tx, cmd_rx, settings, silent_start))
        .expect("无法启动界面线程")
        .join();
    if !matches!(result, Ok(Ok(()))) {
        crate::log_error!("界面退出失败: {result:?}");
        std::process::exit(1);
    }
}

// TIMERPROC is dispatched by Windows' move/size and menu loops as well as our
// outer loop. Keep the pump on the UI thread, without borrowing it across
// DispatchMessageW (which can enter one of those nested loops).
thread_local! {
    static UI_PUMP: std::cell::RefCell<Option<UiPump>> = const { std::cell::RefCell::new(None) };
}

struct UiPump {
    model: AppModel,
    events: futures::channel::mpsc::UnboundedReceiver<AppEvent>,
    previous: ui::Snapshot,
    updates: [futures::channel::mpsc::UnboundedSender<ui::Snapshot>; 2],
    countdown: windows::Win32::Foundation::HWND,
    countdown_pinned: bool,
    finished: Option<windows::core::Result<()>>,
}

impl UiPump {
    fn advance(&mut self) -> windows::core::Result<bool> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        // Recovery and cancellation take precedence over an expired deadline.
        while let Ok(event) = self.events.try_recv() {
            if matches!(event, AppEvent::Quit) {
                return Ok(false);
            }
            self.model.handle_event(event);
        }
        self.model.tick(std::time::Instant::now());
        let next = self.model.snapshot();
        #[cfg(test)]
        {
            if self.previous.remaining.is_some() && next.remaining.is_none() {
                native_tests::record_close(self.countdown);
            }
            *native_tests::SNAPSHOT.lock().unwrap() = Some(next.clone());
        }
        if next != self.previous {
            for tx in &self.updates {
                let _ = tx.unbounded_send(next.clone());
            }
            if self.previous.remaining.is_none() && next.remaining.is_some() {
                unsafe {
                    SetWindowPos(
                        self.countdown,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    )?;
                    // 跨桌面警告需要置顶，但不应抢走当前窗口或菜单的输入焦点。
                    let _ = ShowWindow(self.countdown, SW_SHOWNOACTIVATE);
                }
            } else if self.previous.remaining.is_some() && next.remaining.is_none() {
                win32::hide_window(countdown::COUNTDOWN_TITLE);
                self.countdown_pinned = false;
            }
            // Explorer 可能在窗口首次显示后才注册视图，失败时随倒计时刷新重试。
            if next.remaining.is_some()
                && !self.countdown_pinned
                && next.remaining != self.previous.remaining
            {
                match win32::desktops::pin(self.countdown) {
                    Ok(()) => self.countdown_pinned = true,
                    Err(error) if self.previous.remaining.is_none() => {
                        crate::log_warn!("暂未能将倒计时固定到所有虚拟桌面，将重试：{error}");
                    }
                    Err(_) => {}
                }
            }
            self.previous = next;
        }
        Ok(true)
    }
}

fn advance_ui() {
    use windows::Win32::UI::WindowsAndMessaging::{EndMenu, PostQuitMessage};
    UI_PUMP.with(|slot| {
        // Native calls made while advancing can reenter Windows dispatch. Skip
        // that tick instead of aliasing mutable state or panicking on a borrow.
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return;
        };
        let Some(pump) = slot.as_mut() else { return };
        if pump.finished.is_some() {
            return;
        }
        pump.finished = match pump.advance() {
            Ok(true) => None,
            Ok(false) => Some(Ok(())),
            Err(error) => Some(Err(error)),
        };
        if pump.finished.is_some() {
            unsafe {
                // Let the outer loop unwind even when Quit arrives in a menu.
                let _ = EndMenu();
                PostQuitMessage(0);
            }
        }
    });
}

unsafe extern "system" fn ui_timer_proc(
    _: windows::Win32::Foundation::HWND,
    _: u32,
    _: usize,
    _: u32,
) {
    advance_ui();
}

fn run_ui(
    event_tx: events::EventTx,
    event_rx: futures::channel::mpsc::UnboundedReceiver<AppEvent>,
    cmd_tx: futures::channel::mpsc::UnboundedSender<MonitorCommand>,
    cmd_rx: futures::channel::mpsc::UnboundedReceiver<MonitorCommand>,
    settings: config::Settings,
    silent_start: bool,
) -> windows::core::Result<()> {
    use nsh_platform_windows::{App, AppOptions, AppView, Root};
    use windows::Win32::{
        System::Ole::{OleInitialize, OleUninitialize},
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::*,
        },
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    win32::set_event_tx(event_tx.clone());
    let model = AppModel::new(cmd_tx, settings);
    let previous = model.snapshot();
    let updates = ui::initialize(previous.clone(), event_tx.clone());
    let main = AppView::new(
        None,
        AppOptions {
            title: MAIN_WINDOW_TITLE.into(),
            app_id: "auto-shutdown".into(),
            size: (560, 430),
            ..Default::default()
        },
    )?;
    let countdown = AppView::new(
        None,
        AppOptions {
            title: countdown::COUNTDOWN_TITLE.into(),
            app_id: "auto-shutdown".into(),
            size: (520, 360),
            ..Default::default()
        },
    )?;
    if !win32::hook_minimize_to_tray(MAIN_WINDOW_TITLE) || !win32::hook_countdown(countdown.hwnd())
    {
        return Err(windows::core::Error::from_thread());
    }
    win32::prepare_window(main.hwnd(), false)?;
    win32::prepare_window(countdown.hwnd(), true)?;
    for window in [&main, &countdown] {
        window
            .set_theme_overrides(Some(ui::THEME))
            .expect("valid embedded NSH theme");
    }
    main.load(App::Rust(Root::of::<ui::MainView>()));
    countdown.load(App::Rust(Root::of::<ui::CountdownView>()));
    tray::create_tray(event_tx.clone());
    if !cfg!(test) {
        monitor::spawn(cmd_rx, event_tx, settings);
    }
    if !silent_start {
        main.show();
    }
    UI_PUMP.with(|slot| {
        *slot.borrow_mut() = Some(UiPump {
            model,
            events: event_rx,
            previous,
            updates,
            countdown: countdown.hwnd(),
            countdown_pinned: false,
            finished: None,
        });
    });
    // Unlike a bare thread WM_TIMER, TIMERPROC also advances state while a
    // native modal loop owns dispatch, including when both windows are hidden.
    let timer = unsafe { SetTimer(None, 0, 100, Some(ui_timer_proc)) };
    let loop_result = if timer == 0 {
        Err(windows::core::Error::from_thread())
    } else {
        let mut msg = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
            if result == -1 {
                break Err(windows::core::Error::from_thread());
            }
            if result == 0 {
                break Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            advance_ui();
        }
    };
    unsafe {
        if timer != 0 {
            let _ = KillTimer(None, timer);
        }
    }
    // Remove the callback state before destroying windows: teardown can dispatch
    // messages too, and queued timer callbacks must not touch dead HWNDs.
    let pump_result = UI_PUMP.with(|slot| slot.borrow_mut().take().unwrap().finished);
    countdown.stop();
    main.stop();
    unsafe {
        let _ = DestroyWindow(countdown.hwnd());
        let _ = DestroyWindow(main.hwnd());
    }
    drop(countdown);
    drop(main);
    unsafe {
        OleUninitialize();
    }
    loop_result.and(pump_result.unwrap_or(Ok(())))
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use std::time::{Duration, Instant};

    pub(super) static SNAPSHOT: std::sync::Mutex<Option<ui::Snapshot>> =
        std::sync::Mutex::new(None);
    static FLAGS_AT_CLOSE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    // 隐藏已固定的窗口可能结束原生菜单循环，须在隐藏前采样。
    pub(super) fn record_close(hwnd: HWND) {
        FLAGS_AT_CLOSE.store(ModalLoop::flags(hwnd).0, std::sync::atomic::Ordering::SeqCst);
    }
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, WPARAM},
            UI::WindowsAndMessaging::*,
        },
        core::HSTRING,
    };

    fn window(title: &str) -> HWND {
        unsafe { FindWindowW(None, &HSTRING::from(title)) }.expect("native window exists")
    }
    fn wait_for(title: &str, visible: bool) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(hwnd) = unsafe { FindWindowW(None, &HSTRING::from(title)) }
                && unsafe { IsWindowVisible(hwnd) }.as_bool() == visible
            {
                return;
            }
            assert!(
                Instant::now() < until,
                "window visibility: {title}, expected {visible}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn wait_until(description: &str, mut ready: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(Instant::now() < until, "timed out: {description}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn snapshot() -> ui::Snapshot {
        SNAPSHOT.lock().unwrap().clone().expect("UI pump has run")
    }

    struct ModalLoop {
        hwnd: HWND,
        flag: GUITHREADINFO_FLAGS,
    }
    impl ModalLoop {
        fn flags(hwnd: HWND) -> GUITHREADINFO_FLAGS {
            let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            unsafe { GetGUIThreadInfo(thread, &mut info) }.unwrap();
            info.flags
        }
        fn active(&self) -> bool {
            Self::flags(self.hwnd).contains(self.flag)
        }
        fn active_at_close(&self) -> bool {
            GUITHREADINFO_FLAGS(FLAGS_AT_CLOSE.load(std::sync::atomic::Ordering::SeqCst))
                .contains(self.flag)
        }
        fn move_or_size(size: bool) -> Self {
            let modal = Self {
                hwnd: window(MAIN_WINDOW_TITLE),
                flag: GUI_INMOVESIZE,
            };
            unsafe {
                // Keyboard move / bottom-right size enter the same native modal
                // loops as dragging, without depending on physical pointer motion.
                PostMessageW(
                    Some(modal.hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(if size { 0xF008 } else { 0xF010 }),
                    LPARAM(0),
                )
                .unwrap();
            }
            wait_until("native move/size loop entered", || modal.active());
            modal
        }
        fn tray_menu() -> Self {
            // Target tray-icon's real hidden owner, on this app's UI thread.
            let class = HSTRING::from("tray_icon_app");
            let mut after = None;
            let hwnd = loop {
                let hwnd = unsafe { FindWindowExW(None, after, &class, None) }
                    .expect("tray-icon owner exists");
                let mut process = 0;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
                if process == std::process::id() {
                    break hwnd;
                }
                after = Some(hwnd);
            };
            let modal = Self {
                hwnd,
                flag: GUI_INMENUMODE,
            };
            unsafe {
                // tray-icon 0.25.1's shell notification message, not a synthetic
                // test menu: this invokes the application's actual TrackPopupMenu.
                PostMessageW(Some(hwnd), 6002, WPARAM(0), LPARAM(WM_RBUTTONUP as isize)).unwrap();
            }
            wait_until("real tray menu loop entered", || modal.active());
            modal
        }
    }
    impl Drop for ModalLoop {
        fn drop(&mut self) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(Some(self.hwnd), WM_KEYDOWN, WPARAM(0x1B), LPARAM(0));
            }
            // Also unwind modal interaction if an assertion in the worker fails.
            let until = Instant::now() + Duration::from_secs(3);
            while self.active() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[test]
    #[ignore = "opens real Windows UI; run alone on an interactive desktop"]
    fn native_windows_smoke() {
        assert!(
            unsafe { FindWindowW(None, &HSTRING::from(MAIN_WINDOW_TITLE)) }.is_err(),
            "exit the running app first"
        );
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let (cmd_tx, cmd_rx) = futures::channel::mpsc::unbounded();
        let actions = tx.clone();
        let worker = std::thread::spawn(move || {
            use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
            unsafe { OleInitialize(None).unwrap() };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let send = |e| actions.unbounded_send(e).unwrap();
                let lost = || {
                    send(AppEvent::HeartbeatLost {
                        detail: "native UI regression: simulated loss".into(),
                    })
                };
                let warning = countdown::COUNTDOWN_TITLE;
                let wait_for_pin = || {
                    wait_until("warning pinned on all desktops", || {
                        win32::desktops::is_pinned(window(warning)).unwrap_or(false)
                    });
                };
                let wait_for_progress = || {
                    wait_for_pin();
                    let initial = snapshot().remaining.unwrap();
                    wait_until("first tick after pinning", || {
                        snapshot().remaining.is_some_and(|seconds| seconds < initial)
                    });
                };
                wait_for(MAIN_WINDOW_TITLE, false);
                send(AppEvent::TrayShow);
                wait_for(MAIN_WINDOW_TITLE, true);
                // Leave time for the real native renderer and accessibility tree to mount.
                std::thread::sleep(Duration::from_secs(3));
                std::fs::create_dir_all("target").unwrap();
                let check_ui = |mode| {
                    let check = std::process::Command::new("pwsh")
                        .args(["-NoProfile", "-File", "scripts/check-ui.ps1", "-Mode", mode])
                        .status()
                        .unwrap();
                    assert!(check.success(), "native UI control checks failed: {mode}");
                };
                check_ui("Main");
                // The UI test selects a target without starting the radio worker.
                send(AppEvent::TargetApplied);
                send(AppEvent::TestFinished(Err(
                    "hidden-window regression".into()
                )));
                wait_until("test result published", || {
                    snapshot()
                        .test_result
                        .is_some_and(|r| r == Err("hidden-window regression".into()))
                });
                check_ui("Minimize");
                wait_for(MAIN_WINDOW_TITLE, false);
                wait_until("WindowHidden clears test result", || {
                    snapshot().test_result.is_none()
                });
                send(AppEvent::TrayShow);
                wait_for(MAIN_WINDOW_TITLE, true);
                assert!(
                    !unsafe { IsIconic(window(MAIN_WINDOW_TITLE)) }.as_bool(),
                    "restoring from tray must undo the direct SW_MINIMIZE state"
                );
                unsafe {
                    PostMessageW(
                        Some(window(MAIN_WINDOW_TITLE)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .unwrap();
                }
                wait_for(MAIN_WINDOW_TITLE, false);
                send(AppEvent::TrayShow);
                wait_for(MAIN_WINDOW_TITLE, true);
                unsafe {
                    PostMessageW(
                        Some(window(MAIN_WINDOW_TITLE)),
                        WM_SYSCOMMAND,
                        WPARAM(0xF020),
                        LPARAM(0),
                    )
                    .unwrap();
                }
                wait_for(MAIN_WINDOW_TITLE, false);
                send(AppEvent::TrayShow);
                wait_for(MAIN_WINDOW_TITLE, true);
                for mode in 0..3 {
                    let open_modal = || match mode {
                        0 => ModalLoop::move_or_size(false),
                        1 => ModalLoop::move_or_size(true),
                        _ => ModalLoop::tray_menu(),
                    };
                    // Loss must be handled before native dispatch returns.
                    let modal = open_modal();
                    lost();
                    wait_for(warning, true);
                    wait_for_pin();
                    assert!(!win32::desktops::is_pinned(window(MAIN_WINDOW_TITLE)).unwrap());
                    drop(modal);
                    send(AppEvent::HeartbeatOk);
                    wait_for(warning, false);

                    // Keep a native loop open across several ticks, and verify
                    // the rendered progress, recovery and cancellation there.
                    lost();
                    wait_for(warning, true);
                    wait_for_progress();
                    let modal = open_modal();
                    check_ui("Progress");
                    assert!(
                        modal.active(),
                        "native loop ended before progress assertion"
                    );
                    if mode == 0 {
                        send(AppEvent::CountdownAction(events::CountdownChoice::Cancel));
                    } else {
                        send(AppEvent::HeartbeatOk);
                    }
                    wait_for(warning, false);
                    assert!(modal.active_at_close(), "native loop ended before event handling");
                    drop(modal);
                    send(AppEvent::HeartbeatOk);
                }
                lost();
                wait_for(warning, true);
                assert_ne!(
                    unsafe { GetWindowLongPtrW(window(warning), GWL_EXSTYLE) }
                        & WS_EX_TOPMOST.0 as isize,
                    0
                );
                std::thread::sleep(Duration::from_secs(1));
                unsafe {
                    PostMessageW(Some(window(warning)), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                }
                wait_for(warning, false);
                send(AppEvent::HeartbeatOk);
                lost();
                wait_for(warning, true);
                send(AppEvent::HeartbeatOk);
                wait_for(warning, false);
                lost();
                wait_for(warning, true);
                check_ui("Later");
                wait_for(warning, false);
                std::thread::sleep(Duration::from_secs(30));
                wait_for(warning, true);
                wait_for_pin();
                check_ui("Shutdown");
                wait_for(warning, false);
                send(AppEvent::HeartbeatOk);
                lost();
                wait_for(warning, true);
                check_ui("Cancel");
                wait_for(warning, false);
                send(AppEvent::HeartbeatOk);
                lost();
                wait_for(warning, true);
                // Test builds replace only the OS shutdown boundary. The real
                // deadline must expire even while the real tray menu stays open.
                wait_for_pin();
                wait_until("countdown near expiry", || {
                    snapshot().remaining == Some(2)
                });
                let modal = ModalLoop::tray_menu();
                wait_for(warning, false);
                assert!(modal.active_at_close(), "tray menu closed before deadline");
                wait_until("shutdown boundary reached during tray menu", || {
                    snapshot().hint == Some(("正在执行关机…".into(), false))
                });
                drop(modal);
            }));
            let _ = actions.unbounded_send(AppEvent::Quit);
            unsafe { OleUninitialize() };
            result
        });
        run_ui(
            tx,
            rx,
            cmd_tx,
            cmd_rx,
            config::Settings {
                heartbeat_timeout_seconds: 1,
                countdown_seconds: 15,
            },
            true,
        )
        .unwrap();
        if let Err(error) = worker.join().unwrap() {
            std::panic::resume_unwind(error);
        }
    }
}
