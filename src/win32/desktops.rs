//! Explorer 的非公开 COM 接口。只固定倒计时的视图，不固定整个应用。
use std::ffi::c_void;
use windows::Win32::{
    Foundation::{E_FAIL, E_POINTER, HWND},
    System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IServiceProvider},
};
use windows_core::{
    BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, Result, interface,
};

const SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const PINNED_APPS: GUID = GUID::from_u128(0xb5a399e7_1c87_46b8_88e9_fc5747b171bd);

// 保留前置方法以匹配 COM 虚表顺序。
#[interface("1841c6d7-4f9d-42c0-af41-8747538f10e5")]
unsafe trait IApplicationViewCollection: IUnknown {
    fn get_views(&self, views: *mut *mut c_void) -> HRESULT;
    fn get_views_by_z_order(&self, views: *mut *mut c_void) -> HRESULT;
    fn get_views_by_app_id(&self, id: PCWSTR, views: *mut *mut c_void) -> HRESULT;
    fn get_view_for_hwnd(&self, hwnd: HWND, view: *mut Option<IUnknown>) -> HRESULT;
}

#[interface("4ce81583-1e4c-4632-a621-07a53543148f")]
unsafe trait IVirtualDesktopPinnedApps: IUnknown {
    fn is_app_pinned(&self, id: PCWSTR, pinned: *mut BOOL) -> HRESULT;
    fn pin_app(&self, id: PCWSTR) -> HRESULT;
    fn unpin_app(&self, id: PCWSTR) -> HRESULT;
    fn is_view_pinned(&self, view: *mut c_void, pinned: *mut BOOL) -> HRESULT;
    fn pin_view(&self, view: *mut c_void) -> HRESULT;
}

fn shell_view(hwnd: HWND) -> Result<(IVirtualDesktopPinnedApps, IUnknown)> {
    unsafe {
        let shell: IServiceProvider = CoCreateInstance(&SHELL, None, CLSCTX_LOCAL_SERVER)?;
        let views: IApplicationViewCollection =
            shell.QueryService(&IApplicationViewCollection::IID)?;
        let mut view = None;
        views.get_view_for_hwnd(hwnd, &mut view).ok()?;
        Ok((shell.QueryService(&PINNED_APPS)?, view.ok_or(E_POINTER)?))
    }
}

fn pinned(service: &IVirtualDesktopPinnedApps, view: &IUnknown) -> Result<bool> {
    let mut pinned = BOOL::default();
    unsafe { service.is_view_pinned(view.as_raw(), &mut pinned).ok()? };
    Ok(pinned.as_bool())
}

#[cfg(test)]
pub fn is_pinned(hwnd: HWND) -> Result<bool> {
    let (service, view) = shell_view(hwnd)?;
    pinned(&service, &view)
}

pub fn pin(hwnd: HWND) -> Result<()> {
    let (service, view) = shell_view(hwnd)?;
    if pinned(&service, &view)? {
        return Ok(());
    }
    unsafe { service.pin_view(view.as_raw()).ok()? };
    if !pinned(&service, &view)? {
        return Err(E_FAIL.into());
    }
    Ok(())
}
