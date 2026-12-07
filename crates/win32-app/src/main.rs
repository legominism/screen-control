//! ScreenControl Win32 原生外壳（S2：完整界面与业务）
#![windows_subsystem = "windows"]

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}

#[cfg(windows)]
mod app {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, SetFocus, VK_ESCAPE, VK_RETURN, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_TRAY: u32 = 0x8000 + 1;
    const WM_RENAME_DONE: u32 = 0x8000 + 2;
    const ID_SHOW: usize = 1001;
    const ID_EXIT: usize = 1002;
    const TIMER_FOCUS: usize = 1;
    const TIMER_REFRESH: usize = 2;

    // 主题色（运行时按系统深浅色设置）
    static mut C_BG: u32 = 0x001F1F1F;
    static mut C_CARD: u32 = 0x002B2B2B;
    static mut C_CARD2: u32 = 0x00323232;
    static mut C_LINE: u32 = 0x003D3D3D;
    static mut C_INK: u32 = 0x00F5F5F5;
    static mut C_SUB: u32 = 0x00A0A0A0;
    static mut C_ACCENT: u32 = 0x00FFCD60;
    static mut C_ON: u32 = 0x005FCB6C;
    static mut C_OFF: u32 = 0x004A4A4A;
    static mut C_BTN_TEXT: u32 = 0x00202020;

    fn system_is_light() -> bool {
        if let Ok(v) = std::env::var("SC_THEME") {
            return v.eq_ignore_ascii_case("light");
        }
        use windows::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
        };
        let path: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16()
            .collect();
        let name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut val: u32 = 0;
        let mut size: u32 = 4;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(path.as_ptr()),
                windows::core::PCWSTR(name.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut val as *mut _ as *mut core::ffi::c_void),
                Some(&mut size),
            )
        };
        rc == ERROR_SUCCESS && val == 1
    }

    fn apply_theme(light: bool) {
        unsafe {
            if light {
                C_BG = 0x00F9F9F9;
                C_CARD = 0x00FFFFFF;
                C_CARD2 = 0x00F0F0F0;
                C_LINE = 0x00E5E5E5;
                C_INK = 0x001A1A1A;
                C_SUB = 0x00616161;
                C_ACCENT = 0x00C06700;
                C_ON = 0x000F7B0F;
                C_OFF = 0x008A8A8A;
                C_BTN_TEXT = 0x00FFFFFF;
            } else {
                C_BG = 0x002C2C2C;
                C_CARD = 0x00333333;
                C_CARD2 = 0x003A3A3A;
                C_LINE = 0x00454545;
                C_INK = 0x00FFFFFF;
                C_SUB = 0x00C5C5C5;
                C_ACCENT = 0x00FFCD60;
                C_ON = 0x005FCB6C;
                C_OFF = 0x004A4A4A;
                C_BTN_TEXT = 0x00202020;
            }
        }
    }

    // Win11 界面字体
    const FONT: windows::core::PCWSTR = w!("Microsoft YaHei UI");

    #[derive(Clone, PartialEq)]
    enum Action {
        Toggle(String),
        Rename(String),
        AllOff,
        AllOn,
        SaveLayout,
    }

    struct Hit {
        rect: RECT,
        action: Action,
    }

    struct AppState {
        visible: bool,
        suppress_until: Instant,
        menu_open: bool,
        gained_focus: bool,
        nid: NOTIFYICONDATAW,
        master: Option<display_core::RawTopology>,
        nicks: HashMap<String, String>,
        screens: Vec<display_core::Screen>,
        hits: Vec<Hit>,
        renaming: Option<(String, HWND)>,
        toast: Option<(String, Instant)>,
        scroll: i32,
        max_scroll: i32,
    }

    fn config_dir() -> std::path::PathBuf {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
        let dir = std::path::PathBuf::from(base).join("ScreenControl");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn log(msg: &str) {
        use std::io::Write;
        let path = match std::env::var("SC_LOG") {
            Ok(p) => std::path::PathBuf::from(p),
            Err(_) => config_dir().join("win32.log"),
        };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let _ = writeln!(f, "{ms} {msg}");
        }
    }

    fn load_master() -> Option<display_core::RawTopology> {
        display_core::load(config_dir().join("master.bin").to_str()?).ok()
    }
    fn save_master(m: &display_core::RawTopology) {
        if let Some(p) = config_dir().join("master.bin").to_str() {
            let _ = display_core::save(m, p);
        }
    }
    fn load_nicks() -> HashMap<String, String> {
        std::fs::read_to_string(config_dir().join("nicknames.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }
    fn save_nicks(n: &HashMap<String, String>) {
        let _ = std::fs::write(
            config_dir().join("nicknames.json"),
            serde_json::to_string_pretty(n).unwrap_or_default(),
        );
    }

    fn acquire_single_instance() -> bool {
        use windows::Win32::System::Threading::CreateMutexW;
        unsafe {
            let _ = CreateMutexW(None, false, w!("ScreenControlWin32SingleInstanceV1"));
            GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    static APP_ICO: &[u8] = include_bytes!("../assets/app.ico");
    static TRAY_ON_LIGHT: &[u8] = include_bytes!("../assets/tray_on_light_32.png");
    static TRAY_ON_DARK: &[u8] = include_bytes!("../assets/tray_on_dark_32.png");

    unsafe fn icon_from_ico(data: &[u8]) -> HICON {
        if data.len() < 6 {
            return HICON::default();
        }
        let count = u16::from_le_bytes([data[4], data[5]]) as usize;
        let mut best: Option<(i32, usize, usize)> = None;
        for i in 0..count {
            let o = 6 + i * 16;
            if o + 16 > data.len() {
                break;
            }
            let w = if data[o] == 0 { 256 } else { data[o] as i32 };
            let bytes = u32::from_le_bytes([data[o + 8], data[o + 9], data[o + 10], data[o + 11]]) as usize;
            let off = u32::from_le_bytes([data[o + 12], data[o + 13], data[o + 14], data[o + 15]]) as usize;
            if off + bytes <= data.len() && best.map(|b| w > b.0).unwrap_or(true) {
                best = Some((w, off, bytes));
            }
        }
        if let Some((_, off, bytes)) = best {
            if let Ok(h) = CreateIconFromResourceEx(&data[off..off + bytes], TRUE, 0x00030000, 0, 0, LR_DEFAULTCOLOR) {
                return h;
            }
        }
        HICON::default()
    }

    unsafe fn icon_from_png(data: &[u8]) -> HICON {
        CreateIconFromResourceEx(data, TRUE, 0x00030000, 0, 0, LR_DEFAULTCOLOR).unwrap_or_default()
    }

    #[allow(dead_code)]
    unsafe fn make_icon() -> HICON {
        let (w, h) = (32i32, 32i32);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let hdc = CreateCompatibleDC(None);
        let hbmp = match CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(_) => {
                let _ = DeleteDC(hdc);
                return HICON::default();
            }
        };
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let border = (5..=27).contains(&x)
                    && (7..=21).contains(&y)
                    && (x <= 6 || x >= 26 || y <= 8 || y >= 20);
                let stand = ((14..=17).contains(&x) && (22..=25).contains(&y))
                    || ((11..=20).contains(&x) && (26..=27).contains(&y));
                let (r, g, b, a) = if border || stand {
                    (34u8, 211u8, 238u8, 255u8)
                } else {
                    (15, 17, 21, 0)
                };
                px[i] = b;
                px[i + 1] = g;
                px[i + 2] = r;
                px[i + 3] = a;
            }
        }
        let mask = CreateBitmap(w, h, 1, 1, None);
        let ii = ICONINFO {
            fIcon: TRUE,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: hbmp,
        };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(hbmp);
        let _ = DeleteObject(mask);
        let _ = DeleteDC(hdc);
        icon
    }

    unsafe fn calc_rect(hwnd: HWND, count: usize) -> (i32, i32, i32, i32) {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mon_rc = mi.rcMonitor;
        let work = mi.rcWork;
        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        } as i32;
        let w = 380 * dpi / 96;
        let n = count as i32;
        // 顶部 94 + 每屏 48 + 间距 3 + 底部 42
        let content = 94 + n * 48 + (n - 1).max(0) * 3 + 42;
        let max_h = (work.bottom - work.top) - 16 * dpi / 96;
        let h = (content * dpi / 96).min(max_h.max(200 * dpi / 96));
        let m = 8 * dpi / 96;
        let edge = if work.top > mon_rc.top {
            1
        } else if work.bottom < mon_rc.bottom {
            3
        } else if work.left > mon_rc.left {
            0
        } else if work.right < mon_rc.right {
            2
        } else {
            1
        };
        let (x, y) = match edge {
            1 => (work.right - w - m, work.top + m),
            3 => (work.right - w - m, work.bottom - h - m),
            0 => (work.left + m, work.bottom - h - m),
            2 => (work.right - w - m, work.bottom - h - m),
            _ => (work.right - w - m, work.top + m),
        };
        (x, y, w, h)
    }

    unsafe fn force_foreground(hwnd: HWND) {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        // ALT 键技巧：临时满足前台锁，让提权窗口也能抢到前台
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            keybd_event, KEYEVENTF_KEYUP, VK_MENU,
        };
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }

    unsafe fn refresh_screens(st: &mut AppState) {
        if std::env::var("SC_MOCK").is_ok() {
            st.screens = mock_screens();
        } else {
            st.screens = display_core::enumerate_screens().unwrap_or_default();
        }
    }

    fn mock_screens() -> Vec<display_core::Screen> {
        let n: usize = std::env::var("SC_MOCK_COUNT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4);
        let names = ["BOE0C8E", "XiaoXin27q", "RTK FHD HDR", "No Monitor", "DELL U2720Q", "LG 27GP950", "Virtual Display", "Miracast"];
        let mut out = Vec::new();
        for i in 0..n {
            let tech = if i == 0 { -2147483648 } else if i == 2 { 10 } else { 5 };
            out.push(display_core::Screen {
                id: format!("mock-{i}"),
                monitor_id: format!("MOCK{i}"),
                friendly_name: names[i % names.len()].to_string(),
                device_path: String::new(),
                adapter_low: 0,
                adapter_high: 0,
                source_id: 0,
                target_id: 0,
                active: i % 4 != 3,
                available: true,
                tech,
                refresh: (60, 1),
                resolution: Some((1920 + (i as u32 % 3) * 640, 1080)),
                position: None,
                is_primary: i == 0,
            });
        }
        out
    }

    unsafe fn show_popup(hwnd: HWND, st: &mut AppState) {
        refresh_screens(st);
        let (x, y, w, h) = calc_rect(hwnd, st.screens.len());
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
        force_foreground(hwnd);
        st.visible = true;
        st.gained_focus = false;
        st.scroll = 0;
        st.suppress_until = Instant::now() + Duration::from_millis(300);
        SetTimer(hwnd, TIMER_FOCUS, 80, None);
        SetTimer(hwnd, TIMER_REFRESH, 2000, None);
        refresh_screens(st);
        let _ = InvalidateRect(hwnd, None, true);
        log("SHOW");
    }

    unsafe fn hide_popup(hwnd: HWND, st: &mut AppState) {
        if st.visible {
            cancel_rename(st);
            let _ = ShowWindow(hwnd, SW_HIDE);
            st.visible = false;
            let _ = KillTimer(hwnd, TIMER_FOCUS);
            let _ = KillTimer(hwnd, TIMER_REFRESH);
            log("HIDE");
        }
    }

    unsafe fn toggle_popup(hwnd: HWND, st: &mut AppState) {
        if st.visible {
            hide_popup(hwnd, st);
        } else {
            show_popup(hwnd, st);
        }
    }

    fn ensure_master(st: &mut AppState) {
        if st.master.is_none() {
            st.master = load_master().or_else(|| display_core::capture_master().ok());
        }
    }

    unsafe fn do_action(hwnd: HWND, st: &mut AppState, action: &Action) {
        match action {
            Action::Toggle(id) => {
                ensure_master(st);
                let want = !st.screens.iter().find(|s| &s.id == id).map(|s| s.active).unwrap_or(false);
                if let Some(m) = st.master.as_mut() {
                    match display_core::master_set_screen(m, id, want) {
                        Ok(()) => {
                            save_master(m);
                            st.toast = Some((if want { "\u{5DF2}\u{5F00}\u{542F}".into() } else { "\u{5DF2}\u{606F}\u{5C4F}".into() }, Instant::now()));
                        }
                        Err(e) => st.toast = Some((format!("\u{5931}\u{8D25}: {e}"), Instant::now())),
                    }
                }
                refresh_screens(st);
                let _ = InvalidateRect(hwnd, None, true);
            }
            Action::AllOff => {
                let _ = display_core::dpms_set(false);
            }
            Action::AllOn => {
                ensure_master(st);
                if let Some(m) = st.master.as_mut() {
                    let _ = display_core::master_enable_all(m);
                    save_master(m);
                }
                let _ = display_core::dpms_set(true);
                st.toast = Some(("\u{5DF2}\u{5168}\u{90E8}\u{5F00}\u{542F}".into(), Instant::now()));
                refresh_screens(st);
                let _ = InvalidateRect(hwnd, None, true);
            }
            Action::SaveLayout => {
                if let Ok(m) = display_core::capture_master() {
                    save_master(&m);
                    st.master = Some(m);
                    st.toast = Some(("\u{5DF2}\u{4FDD}\u{5B58}\u{5F53}\u{524D}\u{5E03}\u{5C40}".into(), Instant::now()));
                    let _ = InvalidateRect(hwnd, None, true);
                }
            }
            Action::Rename(id) => start_rename(hwnd, st, id),
        }
    }

    // ---------- rename ----------
    static mut EDIT_OLD_PROC: usize = 0;

    unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_KEYDOWN {
            if wp.0 == VK_RETURN.0 as usize {
                let main = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut core::ffi::c_void);
                let _ = PostMessageW(main, WM_RENAME_DONE, WPARAM(1), LPARAM(0));
                return LRESULT(0);
            }
            if wp.0 == VK_ESCAPE.0 as usize {
                let main = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut core::ffi::c_void);
                let _ = PostMessageW(main, WM_RENAME_DONE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
        }
        if EDIT_OLD_PROC != 0 {
            let f: WNDPROC = std::mem::transmute(EDIT_OLD_PROC);
            return CallWindowProcW(f, hwnd, msg, wp, lp);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    unsafe fn start_rename(hwnd: HWND, st: &mut AppState, id: &str) {
        cancel_rename(st);
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let x = (36.0 * s) as i32;
        let y = (176.0 * s) as i32;
        let w = rc.right - 2 * x;
        let h = (30.0 * s) as i32;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32),
            x, y, w, h,
            hwnd,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if edit == HWND::default() {
            return;
        }
        let cur = st.nicks.get(id).cloned().unwrap_or_default();
        let cur16: Vec<u16> = cur.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SetWindowTextW(edit, windows::core::PCWSTR(cur16.as_ptr()));
        let font = CreateFontW(-(13.0 * s) as i32, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, FONT);
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        let _ = SetWindowLongPtrW(edit, GWLP_USERDATA, hwnd.0 as isize);
        let fp: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = edit_proc;
        EDIT_OLD_PROC = SetWindowLongPtrW(edit, GWLP_WNDPROC, fp as usize as isize) as usize;
        let _ = SetFocus(edit);
        st.renaming = Some((id.to_string(), edit));
        let _ = InvalidateRect(hwnd, None, true);
    }

    unsafe fn cancel_rename(st: &mut AppState) {
        if let Some((_, edit)) = st.renaming.take() {
            let _ = DestroyWindow(edit);
        }
    }

    unsafe fn commit_rename(hwnd: HWND, st: &mut AppState) {
        if let Some((id, edit)) = st.renaming.take() {
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(edit, &mut buf);
            let name = String::from_utf16_lossy(&buf[..n as usize]).trim().to_string();
            if name.is_empty() {
                st.nicks.remove(&id);
            } else {
                st.nicks.insert(id, name);
            }
            save_nicks(&st.nicks);
            let _ = DestroyWindow(edit);
            let _ = InvalidateRect(hwnd, None, true);
        }
    }

    // ---------- menu ----------
    unsafe fn show_menu(hwnd: HWND, st: &mut AppState) {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, ID_SHOW, w!("\u{663E}\u{793A}\u{754C}\u{9762}"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, w!(""));
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, w!("\u{9000}\u{51FA}"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        st.menu_open = true;
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x, pt.y, 0, hwnd, None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        st.menu_open = false;
        st.suppress_until = Instant::now() + Duration::from_millis(300);
        let _ = DestroyMenu(menu);
        match cmd.0 as usize & 0xFFFF {
            ID_SHOW => show_popup(hwnd, st),
            ID_EXIT => {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            _ => {}
        }
    }

    // ---------- paint ----------
    unsafe fn draw_text(hdc: HDC, text: &str, rc: &mut RECT, size: i32, color: u32, flags: DRAW_TEXT_FORMAT) {
        draw_text_weight(hdc, text, rc, size, color, flags, 400);
    }

    unsafe fn draw_text_weight(hdc: HDC, text: &str, rc: &mut RECT, size: i32, color: u32, flags: DRAW_TEXT_FORMAT, weight: i32) {
        let font = CreateFontW(size, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, FONT);
        let old = SelectObject(hdc, font);
        let _ = SetTextColor(hdc, COLORREF(color));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(hdc, &mut buf, rc, flags);
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(font);
    }

    fn round_rect(hdc: HDC, rc: &RECT, radius: i32, color: u32) {
        unsafe {
            let brush = CreateSolidBrush(COLORREF(color));
            let pen = CreatePen(PS_NULL, 0, COLORREF(0));
            let ob = SelectObject(hdc, brush);
            let op = SelectObject(hdc, pen);
            let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
            let _ = SelectObject(hdc, ob);
            let _ = SelectObject(hdc, op);
            let _ = DeleteObject(brush);
            let _ = DeleteObject(pen);
        }
    }

    fn round_rect_border(hdc: HDC, rc: &RECT, radius: i32, fill: u32, border: u32) {
        unsafe {
            let brush = CreateSolidBrush(COLORREF(fill));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(border));
            let ob = SelectObject(hdc, brush);
            let op = SelectObject(hdc, pen);
            let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
            let _ = SelectObject(hdc, ob);
            let _ = SelectObject(hdc, op);
            let _ = DeleteObject(brush);
            let _ = DeleteObject(pen);
        }
    }

    fn fill_circle(hdc: HDC, cx: i32, cy: i32, r: i32, color: u32) {
        unsafe {
            let brush = CreateSolidBrush(COLORREF(color));
            let pen = CreatePen(PS_NULL, 0, COLORREF(0));
            let ob = SelectObject(hdc, brush);
            let op = SelectObject(hdc, pen);
            let _ = Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
            let _ = SelectObject(hdc, ob);
            let _ = SelectObject(hdc, op);
            let _ = DeleteObject(brush);
            let _ = DeleteObject(pen);
        }
    }

    unsafe fn paint(hwnd: HWND, st: &mut AppState) {
        let mut ps = PAINTSTRUCT::default();
        let hdc_screen = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        // 双缓冲：先画到内存 DC，最后一次性 BitBlt，消除闪烁
        let mem = CreateCompatibleDC(hdc_screen);
        let bmp = CreateCompatibleBitmap(hdc_screen, rc.right.max(1), rc.bottom.max(1));
        let oldbmp = SelectObject(mem, bmp);
        let hdc = mem;
        let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let px = |v: f32| (v * s) as i32;

        let bg = CreateSolidBrush(COLORREF(C_BG));
        FillRect(hdc, &rc, bg);
        let _ = DeleteObject(bg);

        st.hits.clear();

        let mut trc = RECT { left: px(14.0), top: px(10.0), right: rc.right - px(14.0), bottom: px(36.0) };
        draw_text_weight(hdc, "Screen Control", &mut trc, px(20.0), C_INK, DT_LEFT | DT_SINGLELINE | DT_VCENTER, 600);
        let mut src = RECT { left: px(14.0), top: px(34.0), right: rc.right - px(14.0), bottom: px(52.0) };
        draw_text(hdc, "\u{70B9}\u{540D}\u{5B57}\u{6539}\u{6635}\u{79F0} \u{00B7} \u{5185}\u{5C4F}\u{4E3A}\u{57FA}\u{51C6}\u{5E38}\u{4EAE}", &mut src, px(12.0), C_SUB, DT_LEFT | DT_SINGLELINE | DT_VCENTER);

        let by = px(58.0);
        let bh = px(28.0);
        let gap = px(6.0);
        let bw = (rc.right - px(14.0) * 2 - gap * 2) / 3;
        let buttons = [
            ("\u{5168}\u{7184}\u{5C4F}", Action::AllOff, false),
            ("\u{5168}\u{5F00}\u{542F}", Action::AllOn, true),
            ("\u{4FDD}\u{5B58}\u{5E03}\u{5C40}", Action::SaveLayout, false),
        ];
        for (i, (label, action, primary)) in buttons.iter().enumerate() {
            let bx = px(14.0) + (bw + gap) * i as i32;
            let brc = RECT { left: bx, top: by, right: bx + bw, bottom: by + bh };
            if *primary {
                round_rect(hdc, &brc, px(6.0), C_ACCENT);
            } else {
                round_rect(hdc, &brc, px(6.0), C_CARD2);
            }
            let mut lrc = brc;
            draw_text(hdc, label, &mut lrc, px(13.5), if *primary { C_BTN_TEXT } else { C_INK }, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            st.hits.push(Hit { rect: brc, action: action.clone() });
        }

        let y0 = px(94.0);
        let card_h = px(48.0);
        let card_gap = px(3.0);
        let screens = st.screens.clone();
        // 内容高度与滚动范围（支持任意数量显示器）
        let content_bottom = px(94.0) + (screens.len() as i32) * (card_h + card_gap) - card_gap;
        let view_bottom = rc.bottom - px(40.0);
        st.max_scroll = (content_bottom - view_bottom).max(0);
        if st.scroll > st.max_scroll {
            st.scroll = st.max_scroll;
        }
        if st.scroll < 0 {
            st.scroll = 0;
        }
        let mut y = y0 - st.scroll;
        for sc in &screens {
            let crc = RECT { left: px(14.0), top: y, right: rc.right - px(14.0), bottom: y + card_h };
            round_rect(hdc, &crc, px(8.0), C_CARD);

            let dot_r = px(4.0);
            let cx = crc.left + px(14.0) + dot_r;
            let cy = crc.top + card_h / 2;
            fill_circle(hdc, cx, cy, dot_r, if sc.active { C_ON } else { C_OFF });

            let name = st
                .nicks
                .get(&sc.id)
                .cloned()
                .unwrap_or_else(|| if sc.friendly_name.is_empty() { sc.monitor_id.clone() } else { sc.friendly_name.clone() });
            let name = if name.is_empty() { "\u{663E}\u{793A}\u{5668}".to_string() } else { name };
            let mut name_rc = RECT {
                left: crc.left + px(26.0),
                top: crc.top + px(8.0),
                right: crc.right - px(64.0),
                bottom: crc.top + px(30.0),
            };
            draw_text_weight(hdc, &name, &mut name_rc, px(16.0), C_INK, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS, 600);
            st.hits.push(Hit { rect: name_rc, action: Action::Rename(sc.id.clone()) });

            let tech = if sc.tech == -2147483648 {
                "\u{5185}\u{5C4F}"
            } else if sc.tech == 10 {
                "DP"
            } else if sc.tech == 5 {
                "HDMI/DVI"
            } else {
                "\u{5916}\u{63A5}"
            };
            let res = sc.resolution.map(|(w, h)| format!("{w}\u{00D7}{h}")).unwrap_or_else(|| "-".into());
            let info = format!("{tech} \u{00B7} {res} \u{00B7} {}", if sc.active { "\u{5DF2}\u{542F}\u{7528}" } else { "\u{5DF2}\u{606F}\u{5C4F}" });
            let mut info_rc = RECT {
                left: crc.left + px(26.0),
                top: crc.top + px(30.0),
                right: crc.right - px(64.0),
                bottom: crc.top + px(46.0),
            };
            draw_text(hdc, &info, &mut info_rc, px(12.0), C_SUB, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);

            let sw_w = px(36.0);
            let sw_h = px(20.0);
            let sw_rc = RECT {
                left: crc.right - px(12.0) - sw_w,
                top: crc.top + card_h / 2 - sw_h / 2,
                right: crc.right - px(12.0),
                bottom: crc.top + card_h / 2 + sw_h / 2,
            };
            let internal = sc.tech == -2147483648;
            let on = sc.active;
            if internal {
                round_rect_border(hdc, &sw_rc, sw_h / 2, C_CARD2, C_LINE);
                let mut b_rc = sw_rc;
                draw_text(hdc, "\u{57FA}\u{51C6}", &mut b_rc, px(11.5), C_ACCENT, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            } else {
                if on {
                    round_rect(hdc, &sw_rc, sw_h / 2, C_ON);
                } else {
                    round_rect_border(hdc, &sw_rc, sw_h / 2, C_CARD2, 0x005A5A5A);
                }
                let kr = sw_h / 2 - px(4.0);
                let kx = if on { sw_rc.right - px(4.0) - kr } else { sw_rc.left + px(4.0) + kr };
                let ky = sw_rc.top + sw_h / 2;
                fill_circle(hdc, kx, ky, kr, 0x00FFFFFF);
                st.hits.push(Hit { rect: sw_rc, action: Action::Toggle(sc.id.clone()) });
            }

            y += card_h + card_gap;
        }

        let mut frc = RECT { left: px(14.0), top: rc.bottom - px(30.0), right: rc.right - px(14.0), bottom: rc.bottom - px(8.0) };
        draw_text(hdc, "\u{70ED}\u{952E} Ctrl+Alt+Shift+M  \u{00B7}  \u{53F3}\u{952E}\u{6258}\u{76D8}\u{53EF}\u{9000}\u{51FA}", &mut frc, px(11.5), C_SUB, DT_LEFT | DT_SINGLELINE | DT_VCENTER);

        if st.renaming.is_some() {
            // 居中弹层
            let panel = RECT {
                left: px(22.0),
                top: px(150.0),
                right: rc.right - px(22.0),
                bottom: px(244.0),
            };
            round_rect(hdc, &panel, px(10.0), C_CARD2);
            let mut hrc = RECT { left: px(36.0), top: px(156.0), right: rc.right - px(36.0), bottom: px(176.0) };
            draw_text(hdc, "\u{4FEE}\u{6539}\u{6635}\u{79F0}", &mut hrc, px(13.0), C_INK, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
            let mut trc3 = RECT { left: px(36.0), top: px(214.0), right: rc.right - px(36.0), bottom: px(236.0) };
            draw_text(hdc, "\u{56DE}\u{8F66}\u{4FDD}\u{5B58} \u{00B7} Esc \u{53D6}\u{6D88}", &mut trc3, px(11.0), C_SUB, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        }

        if let Some((msg, t)) = &st.toast {
            if t.elapsed() < Duration::from_millis(2000) {
                let tw = px(130.0) + msg.chars().count() as i32 * px(11.0);
                let trc2 = RECT {
                    left: (rc.right - tw) / 2,
                    top: rc.bottom - px(62.0),
                    right: (rc.right + tw) / 2,
                    bottom: rc.bottom - px(32.0),
                };
                round_rect(hdc, &trc2, px(8.0), C_LINE);
                let mut t2 = trc2;
                draw_text(hdc, msg, &mut t2, px(13.0), C_INK, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
            } else {
                st.toast = None;
            }
        }

        let _ = BitBlt(hdc_screen, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        let _ = SelectObject(mem, oldbmp);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
        match msg {
            WM_TRAY => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    match lp.0 as u32 {
                        WM_LBUTTONUP => toggle_popup(hwnd, st),
                        WM_RBUTTONUP => show_menu(hwnd, st),
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let active = (wp.0 & 0xFFFF) as u32;
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if active != 0 {
                        st.gained_focus = true;
                    } else if st.visible && st.gained_focus && !st.menu_open && Instant::now() >= st.suppress_until {
                        hide_popup(hwnd, st);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_TIMER => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if wp.0 == TIMER_FOCUS {
                        if st.visible && !st.menu_open && Instant::now() >= st.suppress_until {
                            let fg = GetForegroundWindow();
                            if fg == hwnd {
                                st.gained_focus = true;
                            }
                            // 鼠标在窗口外按下 → 立即隐藏（不依赖焦点）
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let mut rc = RECT::default();
                            let _ = GetWindowRect(hwnd, &mut rc);
                            let inside = pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom;
                            let lbutton = windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(
                                windows::Win32::UI::Input::KeyboardAndMouse::VK_LBUTTON.0 as i32,
                            );
                            // 仅在"桌面工作区"内的外部点击才隐藏；任务栏区域留给托盘点击切换
                            let mon2 = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                            let mut mi2 = MONITORINFO {
                                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                                ..Default::default()
                            };
                            let _ = GetMonitorInfoW(mon2, &mut mi2);
                            let in_work = pt.x >= mi2.rcWork.left
                                && pt.x < mi2.rcWork.right
                                && pt.y >= mi2.rcWork.top
                                && pt.y < mi2.rcWork.bottom;
                            let outside_click = (lbutton as u16 & 0x8000) != 0 && !inside && in_work;
                            if outside_click || (st.gained_focus && fg != hwnd) {
                                hide_popup(hwnd, st);
                            }
                        }
                    } else if wp.0 == TIMER_REFRESH && st.visible {
                        let old = st.screens.len();
                        refresh_screens(st);
                        if st.screens.len() != old {
                            let (x, y, w, h) = calc_rect(hwnd, st.screens.len());
                            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if st.renaming.is_some() {
                        // 点弹层外：先保存
                        commit_rename(hwnd, st);
                    }
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let hit = st.hits.iter().find(|h| {
                        pt.x >= h.rect.left && pt.x < h.rect.right && pt.y >= h.rect.top && pt.y < h.rect.bottom
                    }).map(|h| h.action.clone());
                    if let Some(a) = hit {
                        do_action(hwnd, st, &a);
                    }
                }
                LRESULT(0)
            }
            WM_RENAME_DONE => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if wp.0 == 1 {
                        commit_rename(hwnd, st);
                    } else {
                        cancel_rename(st);
                        let _ = InvalidateRect(hwnd, None, true);
                    }
                }
                LRESULT(0)
            }
            WM_HOTKEY => {
                if wp.0 == 1 {
                    static OFF: AtomicBool = AtomicBool::new(false);
                    let prev = OFF.fetch_xor(true, Ordering::SeqCst);
                    let _ = display_core::dpms_set(prev);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if st.visible && st.max_scroll > 0 {
                        let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                        let step = (40.0 * GetDpiForWindow(hwnd) as f32 / 96.0) as i32;
                        st.scroll = (st.scroll - delta / 120 * step).clamp(0, st.max_scroll);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PRINTCLIENT => {
                if !ptr.is_null() {
                    paint(hwnd, &mut *ptr);
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                // 系统主题切换时自适应
                apply_theme(system_is_light());
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    let newicon = if system_is_light() { icon_from_png(TRAY_ON_LIGHT) } else { icon_from_png(TRAY_ON_DARK) };
                    if newicon != HICON::default() {
                        st.nid.hIcon = newicon;
                        let _ = Shell_NotifyIconW(NIM_MODIFY, &st.nid);
                    }
                }
                let _ = InvalidateRect(hwnd, None, true);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_PAINT => {
                if !ptr.is_null() {
                    paint(hwnd, &mut *ptr);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if !ptr.is_null() {
                    let st = &*ptr;
                    let _ = Shell_NotifyIconW(NIM_DELETE, &st.nid);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn run() {
        log("run enter");
        if !acquire_single_instance() {
            log("already running");
            return;
        }
        apply_theme(system_is_light());
        // 关键：Per-Monitor V2 DPI 感知，避免位图拉伸导致模糊
        {
            use windows::Win32::UI::HiDpi::{
                SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            };
            let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        }
        unsafe {
            let hinst = match GetModuleHandleW(None) {
                Ok(h) => h,
                Err(_) => return,
            };
            let class_name = w!("ScreenControlWin32");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: CreateSolidBrush(COLORREF(C_BG)),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let hwnd = match CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name,
                w!("Screen Control"),
                WS_POPUP | WS_CLIPCHILDREN,
                0, 0, 380, 340,
                HWND::default(),
                None,
                hinst,
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    log(&format!("CreateWindow failed: {e}"));
                    return;
                }
            };

            // Win11 圆角
            {
                use windows::Win32::Graphics::Dwm::{
                    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                };
                let pref = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &pref as *const _ as *const core::ffi::c_void,
                    std::mem::size_of_val(&pref) as u32,
                );
            }

            let icon = icon_from_ico(APP_ICO);
            let tray_icon = if system_is_light() {
                icon_from_png(TRAY_ON_LIGHT)
            } else {
                icon_from_png(TRAY_ON_DARK)
            };
            let tray_icon = if tray_icon == HICON::default() { icon } else { tray_icon };
            // 窗口图标
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(1), LPARAM(icon.0 as isize));
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(0), LPARAM(icon.0 as isize));
            {
                let d = GetDpiForWindow(hwnd);
                log(&format!("DPI for window = {d} (scale {:.2})", d as f32 / 96.0));
            }
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_TRAY,
                hIcon: tray_icon,
                ..Default::default()
            };
            let tip: Vec<u16> = "Screen Control\0".encode_utf16().collect();
            let n = tip.len().min(128);
            nid.szTip[..n].copy_from_slice(&tip[..n]);
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);

            let st = Box::new(AppState {
                visible: false,
                suppress_until: Instant::now(),
                menu_open: false,
                gained_focus: false,
                nid,
                master: load_master(),
                nicks: load_nicks(),
                screens: Vec::new(),
                hits: Vec::new(),
                renaming: None,
                toast: None,
                scroll: 0,
                max_scroll: 0,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);

            let _ = RegisterHotKey(hwnd, 1, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x4D);
            log("STARTED");

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(windows)]
fn main() {
    app::run();
}



