//! Windows single-instance and tray window behavior.

pub mod desktops;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, FindWindowW, GWLP_WNDPROC, HWND_TOP, IsIconic, IsWindowVisible,
    SIZE_MINIMIZED, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE, WM_SIZE,
    WM_SYSCOMMAND,
};
use windows::core::PCWSTR;

use crate::events::{AppEvent, EventTx};

/// 在主窗口标题栏上拦截到的最小化命令（低 16 位是系统命令码）
const SC_MINIMIZE: usize = 0xF020;

/// 事件发送端（main.rs 启动时注册），用于把“窗口已隐藏”通知给 UI 主循环。
/// 窗口子类化过程是静态函数，拿不到任何 NSH 上下文，只能走全局通道。
static EVENT_TX: OnceLock<EventTx> = OnceLock::new();

/// 注册事件发送端（在创建窗口之前调用一次）
pub fn set_event_tx(tx: EventTx) {
    let _ = EVENT_TX.set(tx);
}

/// 通知 UI：窗口已被隐藏到托盘（最小化 / 关闭按钮都会走到这里）
pub fn notify_hidden() {
    if let Some(tx) = EVENT_TX.get() {
        let _ = tx.unbounded_send(AppEvent::WindowHidden);
    }
}

/// 通过窗口标题查找顶层窗口的 HWND
fn find_window(title: &str) -> Option<HWND> {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) }.ok()?;
    if hwnd.is_invalid() { None } else { Some(hwnd) }
}

/// 单实例互斥体名（会话级命名，本程序专用即可）
const SINGLE_INSTANCE_MUTEX: &str = "auto-shutdown-single-instance";

/// 单实例保护：在程序入口处最先调用一次。
///
/// 返回 true 表示这是第一个实例，可以继续启动；返回 false 表示已有实例
/// 在运行——已将其主窗口恢复并置前，调用方应立即退出。
pub fn ensure_single_instance(title: &str) -> bool {
    let name: Vec<u16> = SINGLE_INSTANCE_MUTEX
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        // 返回的句柄故意不关闭：第一个实例需在进程存活期间持有互斥体，
        // 进程退出时操作系统会自动回收
        let _ = CreateMutexW(None, false, PCWSTR(name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            activate_existing_window(title);
            return false;
        }
    }
    true
}

/// 把已运行实例的主窗口恢复并置前。
/// 对方可能刚启动、窗口尚未创建完成，短暂重试一会再放弃。
fn activate_existing_window(title: &str) {
    for _ in 0..20 {
        if find_window(title).is_some() {
            show_window(title);
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 隐藏窗口（最小化到托盘）
pub fn hide_window(title: &str) {
    if let Some(hwnd) = find_window(title) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        };
    }
}

/// 显示并激活窗口（从托盘恢复）
pub fn show_window(title: &str) {
    let Some(hwnd) = find_window(title) else {
        return;
    };
    unsafe {
        // A direct ShowWindow(SW_MINIMIZE) leaves a hidden window iconic too.
        // Restore that state before showing it, regardless of WS_VISIBLE.
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        // 提到最前并抢焦点（托盘点击来自用户输入，SetForegroundWindow 可用）
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 被替换前的原始窗口过程（子类化时保存，其余消息都转发给它）
static ORIGINAL_WNDPROC: AtomicIsize = AtomicIsize::new(0);

/// 子类化后的窗口过程：把最小化改成隐藏，其余消息原样转发
unsafe extern "system" fn tray_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_GETMINMAXINFO {
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as i32;
            let bounds =
                &mut *(lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::MINMAXINFO);
            bounds.ptMinTrackSize.x = 520 * dpi / 96;
            bounds.ptMinTrackSize.y = 390 * dpi / 96;
            return LRESULT(0);
        }
        // WM_SYSCOMMAND 的 wparam 低 4 位是系统内部使用位，需屏蔽后再比较
        // NSH's custom caption button calls ShowWindow(SW_MINIMIZE) directly,
        // bypassing WM_SYSCOMMAND. Catch the resulting state change as well.
        if msg == WM_CLOSE
            || (msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_MINIMIZE)
            || (msg == WM_SIZE && wparam.0 == SIZE_MINIMIZED as usize)
        {
            let _ = ShowWindow(hwnd, SW_HIDE);
            notify_hidden();
            return LRESULT(0);
        }
        let original = ORIGINAL_WNDPROC.load(Ordering::Relaxed);
        CallWindowProcW(
            Some(std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(original)),
            hwnd,
            msg,
            wparam,
            lparam,
        )
    }
}

/// 把标题为 `title` 的窗口的“最小化”行为改为“隐藏到托盘”。
///
/// 必须在窗口创建后、且在主线程上调用一次。
/// 实现方式是经典的“窗口子类化”：替换 GWLP_WNDPROC 并保存旧过程，
/// 我们处理完关心的消息后，把剩余消息转发回旧过程，NSH 感知不到差别。
pub fn hook_minimize_to_tray(title: &str) -> bool {
    let Some(hwnd) = find_window(title) else {
        eprintln!("[win32] 未找到窗口，无法拦截最小化: {title}");
        return false;
    };
    let prev =
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, tray_subclass_proc as *const () as isize) };
    if prev == 0 {
        eprintln!("[win32] SetWindowLongPtrW 失败，最小化将只缩到任务栏");
        return false;
    }
    ORIGINAL_WNDPROC.store(prev, Ordering::Relaxed);
    true
}

static COUNTDOWN_WNDPROC: AtomicIsize = AtomicIsize::new(0);
unsafe extern "system" fn countdown_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CLOSE {
        if let Some(tx) = EVENT_TX.get() {
            let _ = tx.unbounded_send(AppEvent::CountdownAction(
                crate::events::CountdownChoice::Cancel,
            ));
        }
        return LRESULT(0);
    }
    // The warning must remain visible until the user chooses an action.
    if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_MINIMIZE {
        return LRESULT(0);
    }
    unsafe {
        CallWindowProcW(
            Some(std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(COUNTDOWN_WNDPROC.load(Ordering::Relaxed))),
            hwnd,
            msg,
            wparam,
            lparam,
        )
    }
}
pub fn hook_countdown(hwnd: HWND) -> bool {
    let old =
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, countdown_proc as *const () as isize) };
    COUNTDOWN_WNDPROC.store(old, Ordering::Relaxed);
    old != 0
}

/// Apply the application icon and center the native window before its first show.
pub fn prepare_window(hwnd: HWND, warning: bool) -> windows::core::Result<()> {
    use windows::Win32::{
        Foundation::RECT, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
    };
    unsafe {
        let module = GetModuleHandleW(None)?;
        let icon = LoadIconW(Some(module.into()), PCWSTR(std::ptr::without_provenance(1)))?;
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(1)),
            Some(LPARAM(icon.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(0)),
            Some(LPARAM(icon.0 as isize)),
        );
        if warning {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & !WS_CAPTION.0;
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (style & !(WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX).0) as isize,
            );
        }
        let mut work = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
        let mut bounds = RECT::default();
        GetWindowRect(hwnd, &mut bounds)?;
        SetWindowPos(
            hwnd,
            None,
            work.left + (work.right - work.left - bounds.right + bounds.left) / 2,
            work.top + (work.bottom - work.top - bounds.bottom + bounds.top) / 2,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )?;
    }
    Ok(())
}
