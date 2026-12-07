//! display-core: Windows 显示控制核心库。
//! - CCD 枚举与拓扑（topology.rs）
//! - 屏幕模型与稳定身份（screen.rs）
//! - 主快照与逐屏开关（control.rs）
//! - 布局快照/恢复（layout.rs）

use anyhow::Result;

#[cfg(windows)]
mod topology;
#[cfg(windows)]
pub use topology::*;

mod screen;
pub use screen::*;

mod layout;
pub use layout::*;

mod control;
pub use control::*;

/// 一条显示路径的可读信息（M0-1 枚举产物）。
#[derive(Debug, Clone)]
pub struct DisplayInfo {
    pub adapter_low: u32,
    pub adapter_high: i32,
    pub source_id: u32,
    pub target_id: u32,
    pub active: bool,
    pub target_available: bool,
    pub output_technology: i32,
    pub refresh_num: u32,
    pub refresh_den: u32,
    pub connector_instance: u32,
    pub friendly_name: String,
    pub device_path: String,
    pub source_res: Option<(u32, u32)>,
    pub target_res: Option<(u32, u32)>,
}

#[cfg(windows)]
pub(crate) fn utf16z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// 枚举所有显示路径（含未激活），只读、安全，不改变任何屏幕状态。
#[cfg(windows)]
pub fn enumerate() -> Result<Vec<DisplayInfo>> {
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Foundation::*;

    unsafe {
        let mut np: u32 = 0;
        let mut nm: u32 = 0;
        GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &mut np, &mut nm).ok()?;

        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); nm as usize];

        QueryDisplayConfig(
            QDC_ALL_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
        .ok()?;
        paths.truncate(np as usize);
        modes.truncate(nm as usize);

        let mut out = Vec::new();
        for p in &paths {
            // 目标设备友好名 + 设备路径（身份映射的基础，不用会变的 GDI 名）
            let mut name: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            name.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            name.header.adapterId = p.targetInfo.adapterId;
            name.header.id = p.targetInfo.id;
            // 未激活路径可能取不到名字，忽略错误，保留已填字段
            let _ = DisplayConfigGetDeviceInfo(&mut name.header);
            let friendly = utf16z(&name.monitorFriendlyDeviceName);
            let devpath = utf16z(&name.monitorDevicePath);

            let same_adapter = |a: LUID, b: LUID| a.LowPart == b.LowPart && a.HighPart == b.HighPart;

            let source_res = modes
                .iter()
                .find(|m| {
                    m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                        && m.id == p.sourceInfo.id
                        && same_adapter(m.adapterId, p.sourceInfo.adapterId)
                })
                .map(|m| {
                    let s = m.Anonymous.sourceMode;
                    (s.width, s.height)
                });

            let target_res = modes
                .iter()
                .find(|m| {
                    m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
                        && m.id == p.targetInfo.id
                        && same_adapter(m.adapterId, p.targetInfo.adapterId)
                })
                .map(|m| {
                    let a = m.Anonymous.targetMode.targetVideoSignalInfo.activeSize;
                    (a.cx, a.cy)
                });

            out.push(DisplayInfo {
                adapter_low: p.sourceInfo.adapterId.LowPart,
                adapter_high: p.sourceInfo.adapterId.HighPart,
                source_id: p.sourceInfo.id,
                target_id: p.targetInfo.id,
                active: (p.flags & 1) != 0, // DISPLAYCONFIG_PATH_ACTIVE = 0x1
                target_available: p.targetInfo.targetAvailable.as_bool(),
                output_technology: p.targetInfo.outputTechnology.0,
                refresh_num: p.targetInfo.refreshRate.Numerator,
                refresh_den: p.targetInfo.refreshRate.Denominator,
                connector_instance: name.connectorInstance,
                friendly_name: friendly,
                device_path: devpath,
                source_res,
                target_res,
            });
        }
        Ok(out)
    }
}

/// DPMS 电源层：on=true 点亮，false 熄屏。只停/恢复视频信号，不切接口供电。
/// 用 SendMessageTimeoutW + SMTO_ABORTIFHUNG 广播，避免被挂起窗口阻塞。
#[cfg(windows)]
pub fn dpms_set(on: bool) -> Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SYSCOMMAND,
    };
    const SC_MONITORPOWER: usize = 0xF170;
    let state: isize = if on { -1 } else { 2 }; // 2=off, -1=on
    unsafe {
        let res = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER),
            LPARAM(state),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
        if res.0 == 0 {
            anyhow::bail!("SC_MONITORPOWER 广播失败或超时");
        }
    }
    Ok(())
}

/// 系统保活：awake=true 设 ES_CONTINUOUS|ES_SYSTEM_REQUIRED（主机不睡，但允许显示器空闲息屏）。
/// 不设 ES_DISPLAY_REQUIRED，剩余屏仍遵循系统屏保/自动息屏。
#[cfg(windows)]
pub fn set_system_awake(awake: bool) -> Result<()> {
    use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    let flags = if awake { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    let prev = unsafe { SetThreadExecutionState(flags) };
    if prev.0 == 0 {
        anyhow::bail!("SetThreadExecutionState 失败");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn dpms_set(_on: bool) -> Result<()> {
    anyhow::bail!("M0: dpms 目前仅实现 Windows")
}

#[cfg(not(windows))]
pub fn set_system_awake(_awake: bool) -> Result<()> {
    anyhow::bail!("M0: 保活目前仅实现 Windows")
}

pub fn dpms_off() -> Result<()> {
    dpms_set(false)
}

pub fn dpms_on() -> Result<()> {
    dpms_set(true)
}

/// 诊断：返回当前进程的窗口站/桌面名（判断是否在交互式 WinSta0\Default）。
#[cfg(windows)]
pub fn context_info() -> Result<String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    unsafe {
        let ws = GetProcessWindowStation()?;
        let dt = GetThreadDesktop(GetCurrentThreadId())?;
        let read_name = |h: HANDLE| -> String {
            let mut buf = [0u16; 256];
            let mut needed: u32 = 0;
            let r = GetUserObjectInformationW(
                h,
                UOI_NAME,
                Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                (buf.len() * 2) as u32,
                Some(&mut needed),
            );
            match r {
                Ok(()) => {
                    let n = (needed as usize / 2).min(buf.len());
                    String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string()
                }
                Err(_) => "<err>".to_string(),
            }
        };
        Ok(format!(
            "WindowStation={} Desktop={}",
            read_name(HANDLE(ws.0)),
            read_name(HANDLE(dt.0))
        ))
    }
}

#[cfg(not(windows))]
pub fn context_info() -> Result<String> {
    anyhow::bail!("M0: context_info 仅 Windows")
}

/// 系统 DPI 缩放（主屏），用于物理像素→逻辑点换算。
#[cfg(windows)]
pub fn dpi_scale() -> f32 {
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

/// 主显示器实际有效 DPI 缩放（不依赖窗口状态，定位更可靠）。
#[cfg(windows)]
pub fn primary_monitor_scale() -> f32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut dx = 0u32;
        let mut dy = 0u32;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        if dx == 0 { 1.0 } else { dx as f32 / 96.0 }
    }
}

/// 当前前台窗口 HWND（用于失焦隐藏判定）。
#[cfg(windows)]
pub fn foreground_window() -> isize {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe { GetForegroundWindow().0 as isize }
}

/// 单实例互斥：首次返回 true，已有实例返回 false。
#[cfg(windows)]
pub fn acquire_single_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let _ = CreateMutexW(None, false, w!("ScreenControlNativeSingleInstance"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}
#[cfg(not(windows))]
pub fn acquire_single_instance() -> bool { true }

/// 直接 Win32 隐藏窗口。
#[cfg(windows)]
pub fn win_hide(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    unsafe { let _ = ShowWindow(HWND(hwnd as *mut _), SW_HIDE); }
}

/// 移动窗口（保持大小，置顶）。物理像素坐标。
#[cfg(windows)]
pub fn win_move(hwnd: isize, x: i32, y: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
    };
    unsafe { let _ = SetWindowPos(HWND(hwnd as *mut _), HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE); }
}

/// 把窗口从任务栏与 Alt-Tab 中移除（WS_EX_TOOLWINDOW）。
#[cfg(windows)]
pub fn win_make_toolwindow(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };
    unsafe {
        let h = HWND(hwnd as *mut _);
        let cur = GetWindowLongW(h, GWL_EXSTYLE);
        let _ = SetWindowLongW(h, GWL_EXSTYLE, cur | WS_EX_TOOLWINDOW.0 as i32);
    }
}

/// 直接 Win32 显示窗口并定位（物理像素）+ 置前。
#[cfg(windows)]
pub fn win_show_at(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SW_SHOW,
    };
    unsafe {
        let hnd = HWND(hwnd as *mut _);
        let _ = SetWindowPos(hnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        let _ = ShowWindow(hnd, SW_SHOW);
        let _ = SetForegroundWindow(hnd);
    }
}
#[cfg(not(windows))]
pub fn win_hide(_hwnd: isize) {}
#[cfg(not(windows))]
pub fn win_show_at(_hwnd: isize, _x: i32, _y: i32, _w: i32, _h: i32) {}

#[cfg(not(windows))]
pub fn primary_monitor_scale() -> f32 { 1.0 }
#[cfg(not(windows))]
pub fn foreground_window() -> isize { 0 }

#[cfg(not(windows))]
pub fn dpi_scale() -> f32 {
    1.0
}

/// 任务栏位置信息（边 + 矩形，物理像素屏幕坐标）。edge: 0左 1上 2右 3下。
#[cfg(windows)]
pub struct TaskbarInfo {
    pub edge: u32,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg(windows)]
pub fn taskbar_info() -> TaskbarInfo {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::Shell::{ABM_GETTASKBARPOS, APPBARDATA, SHAppBarMessage};
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: HWND::default(),
            uCallbackMessage: 0,
            uEdge: 0,
            rc: RECT::default(),
            lParam: LPARAM(0),
        };
        SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd);
        TaskbarInfo {
            edge: abd.uEdge,
            left: abd.rc.left,
            top: abd.rc.top,
            right: abd.rc.right,
            bottom: abd.rc.bottom,
        }
    }
}

/// 替代 API 测试：ChangeDisplaySettingsEx CDS_RESET（重新应用当前注册表配置，安全 no-op）。
/// 返回 DISP_CHANGE 码（0=成功）。用于判断非提权下另一条显示 API 是否可用。
#[cfg(windows)]
pub fn cds_reset() -> Result<i32> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{ChangeDisplaySettingsExW, CDS_RESET};
    unsafe {
        let r = ChangeDisplaySettingsExW(PCWSTR::null(), None, HWND::default(), CDS_RESET, None);
        Ok(r.0)
    }
}

#[cfg(not(windows))]
pub fn cds_reset() -> Result<i32> {
    anyhow::bail!("M0: cds_reset 仅 Windows")
}

/// M0-4 全局热键验证：Ctrl+Alt+M 切换 DPMS 熄屏/点亮，Ctrl+Alt+Q 退出。
/// 验证熄屏状态下热键仍能触发点亮。DPMS 普通权限即可。
#[cfg(windows)]
pub fn hotkey_dpms_test() -> Result<()> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    // 依次尝试候选热键，注册成功第一个未被占用的，返回其可读名。
    fn register_free(id: i32, cands: &[(HOT_KEY_MODIFIERS, u32, &str)]) -> Result<String> {
        for (m, vk, name) in cands {
            if unsafe { RegisterHotKey(HWND::default(), id, *m, *vk) }.is_ok() {
                return Ok((*name).to_string());
            }
        }
        anyhow::bail!("id={id} 所有候选热键均被占用")
    }

    unsafe {
        let toggle = register_free(1, &[
            (MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x4D, "Ctrl+Alt+Shift+M"),
            (MOD_CONTROL | MOD_SHIFT, 0x4D, "Ctrl+Shift+M"),
            (MOD_CONTROL | MOD_ALT, 0x7B, "Ctrl+Alt+F12"),
        ])?;
        let quit = register_free(2, &[
            (MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x51, "Ctrl+Alt+Shift+Q"),
            (MOD_CONTROL | MOD_ALT, 0x7A, "Ctrl+Alt+F11"),
        ])?;
        set_system_awake(true)?;
        println!("热键已注册: [{toggle}] = 全关/点亮切换; [{quit}] = 退出。");
        println!("验证: 按 [{toggle}] 熄屏后，再按 [{toggle}] 应能点亮（熄屏时热键仍触发）。");
        let mut off = false;
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            if msg.message == WM_HOTKEY {
                match msg.wParam.0 {
                    1 => {
                        off = !off;
                        dpms_set(!off)?;
                        println!("DPMS -> {}", if off { "off(熄屏)" } else { "on(点亮)" });
                    }
                    2 => {
                        println!("收到退出热键。");
                        break;
                    }
                    _ => {}
                }
            }
        }
        let _ = UnregisterHotKey(HWND::default(), 1);
        let _ = UnregisterHotKey(HWND::default(), 2);
        dpms_set(true)?;
        set_system_awake(false)?;
        println!("已退出，屏幕保持点亮。");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn hotkey_dpms_test() -> Result<()> {
    anyhow::bail!("M0: hotkey 仅 Windows")
}

#[cfg(not(windows))]
pub fn enumerate() -> Result<Vec<DisplayInfo>> {
    anyhow::bail!("M0: enumerate 目前仅实现 Windows")
}

#[cfg(all(test, windows))]
mod tests {
    use super::utf16z;

    #[test]
    fn utf16z_stops_at_nul() {
        let buf = [b'h' as u16, b'i' as u16, 0, b'x' as u16];
        assert_eq!(utf16z(&buf), "hi");
    }

    #[test]
    fn utf16z_without_nul_uses_whole() {
        let buf = [b'a' as u16, b'b' as u16];
        assert_eq!(utf16z(&buf), "ab");
    }

    #[test]
    fn utf16z_empty() {
        let buf = [0u16, 0u16];
        assert_eq!(utf16z(&buf), "");
    }
}
