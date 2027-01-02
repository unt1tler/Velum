use std::ffi::OsStr;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

mod ole_dnd;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, FreeLibrary, GetLastError, GlobalFree, HANDLE, HGLOBAL,
    HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_NCRENDERING_POLICY,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DwmExtendFrameIntoClientArea, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFOHEADER, GetDC, GetDeviceCaps, GetMonitorInfoW, LOGPIXELSX,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
    ReleaseDC, ScreenToClient, ValidateRect,
};
use windows::Win32::Media::Multimedia::mciSendStringW;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, COPYDATASTRUCT, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW,
    RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, MOD_NOREPEAT, RegisterHotKey, ReleaseCapture, SendInput, SetCapture, SetFocus,
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL,
    VK_MENU, VK_SHIFT, VK_V,
};
use windows::Win32::UI::Shell::{
    DragFinish, DragQueryFileW, HDROP, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, SHELLEXECUTEINFOW, ShellExecuteExW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, CS_DBLCLKS,
    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, HCURSOR, HICON, IMAGE_ICON,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, LR_SHARED, LoadCursorW, LoadImageW,
    MF_SEPARATOR, MF_STRING, NCCALCSIZE_PARAMS, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXICON, SM_CXSMICON, SM_CYICON,
    SM_CYSMICON, SPI_GETCLIENTAREAANIMATION, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow, SetTimer, KillTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SW_SHOWMAXIMIZED, SWP_NOACTIVATE,
    SWP_NOZORDER, SystemParametersInfoW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    TranslateMessage, WINDOWPLACEMENT, WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CHAR,
    WM_CLIPBOARDUPDATE, WM_CLOSE, WM_COPYDATA, WM_CREATE, WM_DESTROY, WM_DPICHANGED,
    WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
    WM_NCLBUTTONDOWN, WM_NCPAINT, WM_NCRBUTTONDOWN, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER,
    WM_XBUTTONDOWN, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, IDC_ARROW, IDC_HAND,
    IDC_IBEAM, IDC_NO, IDC_SIZEWE, IDC_SIZENS, HWND_NOTOPMOST, HWND_TOPMOST, MINMAXINFO, MSG,
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT,
};
use windows::core::{PCWSTR, w};

pub const WM_VELUM_WAKE: u32 = WM_APP + 1;
const WM_VELUM_OLE_DRAG: u32 = WM_APP + 2;
const WM_VELUM_SPOTLIGHT_SHOW: u32 = WM_APP + 3;
const WM_VELUM_TRAY_ICON: u32 = WM_APP + 4;
const WM_VELUM_SPOTLIGHT_RELOAD_HOTKEY: u32 = WM_APP + 5;
const WM_VELUM_DESTROY: u32 = WM_APP + 6;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM_ID: usize = 1;
const HOTKEY_SPOTLIGHT_ID: i32 = 1;
const CF_DIB_U32: u32 = 8;
const CF_UNICODETEXT_U32: u32 = 13;
const CF_HDROP_U32: u32 = 15;
const COPYDATA_VELUM_OPEN_PATH: usize = 0x5645_4C4D;
const COPYDATA_VELUM_NEW_WINDOW: usize = 0x5645_4C4E;

static LIVE_WINDOWS: Mutex<Vec<(isize, std::sync::Arc<AtomicBool>)>> = Mutex::new(Vec::new());
static CHILD_WINDOW_THREADS: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());
static SPOTLIGHT_TRAY_HICON: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static PENDING_LAUNCH_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static FORCE_ONBOARDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static NEW_WINDOW_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static DPI_AWARE_DONE: OnceLock<()> = OnceLock::new();

unsafe fn enable_dpi_awareness() {
    DPI_AWARE_DONE.get_or_init(|| unsafe {
        if let Ok(u32_mod) = GetModuleHandleW(w!("user32.dll")).or_else(|_| LoadLibraryW(w!("user32.dll"))) {
            if let Some(pfn) = GetProcAddress(u32_mod, windows::core::s!("SetProcessDpiAwarenessContext")) {
                let func: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(pfn);
                if func(-4) != 0 {
                    return;
                }
            }
            if let Ok(sh_mod) = LoadLibraryW(w!("shcore.dll")) {
                let mut ok = false;
                if let Some(pfn) = GetProcAddress(sh_mod, windows::core::s!("SetProcessDpiAwareness")) {
                    let func: unsafe extern "system" fn(u32) -> i32 = std::mem::transmute(pfn);
                    ok = func(2) == 0;
                }
                let _ = FreeLibrary(sh_mod);
                if ok {
                    return;
                }
            }
            if let Some(pfn) = GetProcAddress(u32_mod, windows::core::s!("SetProcessDPIAware")) {
                let func: unsafe extern "system" fn() -> i32 = std::mem::transmute(pfn);
                let _ = func();
            }
        }
    });
}

unsafe fn window_dpi_safe(hwnd: HWND) -> f32 {
    static GET_DPI_FOR_WINDOW: OnceLock<Option<unsafe extern "system" fn(HWND) -> u32>> =
        OnceLock::new();
    let func_opt = *GET_DPI_FOR_WINDOW.get_or_init(|| unsafe {
        GetModuleHandleW(w!("user32.dll"))
            .ok()
            .and_then(|u32_mod| GetProcAddress(u32_mod, windows::core::s!("GetDpiForWindow")))
            .map(|pfn| std::mem::transmute(pfn))
    });
    unsafe {
        if let Some(func) = func_opt {
            let d = func(hwnd);
            if d >= 96 {
                return d as f32;
            }
        }
        let hdc = GetDC(Some(hwnd));
        let dpi = if !hdc.is_invalid() {
            let d = GetDeviceCaps(Some(hdc), LOGPIXELSX);
            let _ = ReleaseDC(Some(hwnd), hdc);
            d.max(96) as f32
        } else {
            96.0
        };
        dpi
    }
}

pub fn post_wake() {
    let windows = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    for (raw, flag) in windows.iter() {
        if *raw != 0 && flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            unsafe {
                if PostMessageW(Some(HWND(*raw as *mut _)), WM_VELUM_WAKE, WPARAM(0), LPARAM(0)).is_err() {
                    flag.store(false, Ordering::Release);
                }
            }
        }
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl Modifiers {
    pub fn current() -> Self {
        unsafe {
            Self {
                ctrl: (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0,
                shift: (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0,
                alt: (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0,
                win: (GetKeyState(0x5B) as u16 & 0x8000) != 0
                    || (GetKeyState(0x5C) as u16 & 0x8000) != 0,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    Pointer,
    Text,
    ResizeEW,
    ResizeNS,
    No,
}

#[derive(Clone, Debug)]
pub enum PlatformEvent {
    Resize { width: u32, height: u32, dpi: f32 },
    DpiChanged { dpi: f32 },
    Paint,
    Wake,
    AnimTick,
    MouseMove { x: f32, y: f32, mods: Modifiers },
    MouseLeave,
    NonClientClick,
    CaptureLost,
    MouseDown { x: f32, y: f32, button: MouseButton, mods: Modifiers },
    MouseDoubleClick { x: f32, y: f32, button: MouseButton, mods: Modifiers },
    MouseUp { x: f32, y: f32, button: MouseButton, mods: Modifiers },
    MouseWheel { x: f32, y: f32, delta_y: f32, delta_x: f32, mods: Modifiers },
    KeyDown { vk: u16, mods: Modifiers },
    KeyUp { vk: u16, mods: Modifiers },
    Char { ch: char, mods: Modifiers },
    DropFiles { x: f32, y: f32, paths: Vec<PathBuf> },
    OleDragFinished { moved: bool },
    SystemThemeChanged { is_light: bool },
    DeviceChange,
    SpotlightToggle,
    SpotlightShow,
    WindowDeactivated,
    WindowClickActivated,
    CloseRequested,
    ClipboardChanged,
    OpenPathInNewTab(PathBuf),
    SpawnNewWindow(Option<PathBuf>),
}

pub trait WindowHandler {
    fn on_event(&mut self, window: &Window, event: PlatformEvent);
    fn is_caption_area(&self, x: f32, y: f32) -> bool;
    fn cursor_at(&self, x: f32, y: f32) -> CursorKind;
    fn next_wakeup_ms(&self) -> Option<u32>;
    fn initial_show_maximized(&self) -> bool {
        false
    }
    fn before_vsync_frame(&self) {}
    fn has_waitable_frame(&self) -> bool {
        false
    }
    fn ole_drag_hover(&mut self, _win: &Window, _x: f32, _y: f32, _paths: &[PathBuf], _mods: Modifiers, _allowed: u32) -> u32 {
        0
    }
    fn ole_drag_leave(&mut self, _win: &Window) {}
    fn ole_drag_drop(&mut self, _win: &Window, _x: f32, _y: f32, _paths: &[PathBuf], _mods: Modifiers, _allowed: u32) -> u32 {
        0
    }
}

pub struct Window {
    pub hwnd: HWND,
    pub dpi: f32,
}

impl Window {
    pub fn client_size_px(&self) -> (u32, u32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32)
    }

    pub fn client_size_dip(&self) -> (f32, f32) {
        let (w, h) = self.client_size_px();
        let scale = unsafe { window_dpi_safe(self.hwnd) } / 96.0;
        (w as f32 / scale, h as f32 / scale)
    }

    pub fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    pub fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    pub fn minimize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }

    pub fn toggle_maximize(&self) {
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
            }
        }
    }

    pub fn restore_show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn destroy(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if PostMessageW(Some(self.hwnd), WM_VELUM_DESTROY, WPARAM(0), LPARAM(0)).is_err() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    pub fn save_window_placement(&self) -> Option<(i32, i32, i32, i32, bool)> {
        unsafe {
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(self.hwnd, &mut wp).is_err() {
                return None;
            }
            let rc = wp.rcNormalPosition;
            let w = (rc.right - rc.left).clamp(480, 7680);
            let h = (rc.bottom - rc.top).clamp(360, 4320);
            let maximized = IsZoomed(self.hwnd).as_bool() || wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;
            Some((rc.left, rc.top, w, h, maximized))
        }
    }

    fn clamp_bounds(x: Option<i32>, y: Option<i32>, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let mut bw = w.clamp(480, 7680);
        let mut bh = h.clamp(360, 4320);
        let mut bx = x.unwrap_or(120);
        let mut by = y.unwrap_or(80);
        unsafe {
            let probe = RECT {
                left: bx,
                top: by,
                right: bx + bw,
                bottom: by + bh,
            };
            let mon = MonitorFromRect(&probe, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let work = mi.rcWork;
                let max_w = (work.right - work.left).max(480);
                let max_h = (work.bottom - work.top).max(360);
                bw = bw.min(max_w);
                bh = bh.min(max_h);
                bx = bx.clamp(work.left, (work.right - bw).max(work.left));
                by = by.clamp(work.top, (work.bottom - bh).max(work.top));
            }
        }
        (bx, by, bw, bh)
    }

    pub fn restore_window_bounds(&mut self, x: Option<i32>, y: Option<i32>, w: i32, h: i32) {
        let (bx, by, bw, bh) = Self::clamp_bounds(x, y, w, h);
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(self.hwnd, &mut rc).is_ok()
                && rc.left == bx
                && rc.top == by
                && (rc.right - rc.left) == bw
                && (rc.bottom - rc.top) == bh
            {
                return;
            }
            let _ = SetWindowPos(
                self.hwnd,
                None,
                bx,
                by,
                bw,
                bh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            self.dpi = window_dpi_safe(self.hwnd);
        }
    }

    pub fn set_capture(&self) {
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    pub fn release_capture(&self) {
        unsafe {
            let _ = ReleaseCapture();
        }
    }

    pub fn begin_ole_drag(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let raw = Box::into_raw(Box::new(paths));
        unsafe {
            if PostMessageW(Some(self.hwnd), WM_VELUM_OLE_DRAG, WPARAM(0), LPARAM(raw as isize)).is_err() {
                drop(Box::from_raw(raw));
            }
        }
    }

    pub fn request_paint(&self) {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn set_mica_dark_mode(&self, dark: bool) {
        unsafe {
            let val: i32 = if dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &val as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let backdrop = DWMSBT_TABBEDWINDOW;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const _,
                std::mem::size_of_val(&backdrop) as u32,
            );
        }
    }

    pub fn set_spotlight_theme_mode(&self, dark: bool) {
        unsafe {
            let val: i32 = if dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &val as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let ncrp = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_NCRENDERING_POLICY,
                &ncrp as *const _ as *const _,
                std::mem::size_of_val(&ncrp) as u32,
            );
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                std::mem::size_of_val(&corner) as u32,
            );
            let backdrop = DWMSBT_NONE;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const _,
                std::mem::size_of_val(&backdrop) as u32,
            );
            let no_border: u32 = 0xFFFF_FFFE;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                &no_border as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    pub fn window_rect_px(&self) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
        }
        rc
    }

    pub fn set_bounds_px(&self, rc: RECT, topmost: Option<bool>) {
        let insert_after = match topmost {
            Some(true) => Some(HWND_TOPMOST),
            Some(false) => Some(HWND_NOTOPMOST),
            None => None,
        };
        let mut flags = SWP_NOACTIVATE;
        if insert_after.is_none() {
            flags |= SWP_NOZORDER;
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                insert_after,
                rc.left,
                rc.top,
                (rc.right - rc.left).max(320),
                (rc.bottom - rc.top).max(240),
                flags,
            );
        }
    }

    pub fn hide_window(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn position_spotlight_hidden(&self, dip_w: f32, dip_h: f32) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = if GetMonitorInfoW(mon, &mut mi).as_bool() {
                mi.rcWork
            } else {
                RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
            };
            let mut mx = 0u32;
            let mut my = 0u32;
            let target_dpi = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut mx, &mut my).is_ok() && mx >= 96 {
                mx as f32
            } else {
                window_dpi_safe(self.hwnd)
            };
            let scale = target_dpi / 96.0;
            let work_w = (work.right - work.left).max(320);
            let work_h = (work.bottom - work.top).max(240);
            let px_w = ((dip_w * scale).round() as i32).min(work_w - 16);
            let px_h = ((dip_h * scale).round() as i32).min(work_h - 16);
            let x = work.left + ((work_w - px_w) / 2).max(8);
            let y = work.top + (((work_h as f32) * 0.21).round() as i32).clamp(24, (work_h - px_h - 8).max(24));
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                px_w,
                px_h,
                SWP_NOACTIVATE,
            );
            let ptr = GetWindowLongPtrW(self.hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowStateHeader;
            if !ptr.is_null() {
                (*ptr).dpi = target_dpi;
            }
        }
    }

    pub fn current_dpi(&self) -> f32 {
        unsafe { window_dpi_safe(self.hwnd) }
    }

    pub fn reveal_spotlight(&self) {
        unsafe {
            let cloak: i32 = 1;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_CLOAK,
                &cloak as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(self.hwnd), None);
            let _ = DwmFlush();
            let uncloak: i32 = 0;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_CLOAK,
                &uncloak as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    pub fn monitor_rect_px(&self) -> RECT {
        unsafe {
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                return mi.rcMonitor;
            }
        }
        self.window_rect_px()
    }

    pub fn monitor_work_rect_px(&self) -> RECT {
        unsafe {
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                return mi.rcWork;
            }
        }
        self.window_rect_px()
    }
}

pub fn is_windows_light_theme() -> bool {
    unsafe {
        let mut val: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let res = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        );
        res.is_ok() && val != 0
    }
}

static WHEEL_LINES_DIRTY: AtomicBool = AtomicBool::new(true);
static ANIM_ENABLED_DIRTY: AtomicBool = AtomicBool::new(true);

pub fn animations_enabled() -> bool {
    static CACHED: OnceLock<AtomicBool> = OnceLock::new();
    let cell = CACHED.get_or_init(|| AtomicBool::new(true));
    if ANIM_ENABLED_DIRTY.swap(false, Ordering::Relaxed) {
        let mut val: u32 = 1;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(&mut val as *mut u32 as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        cell.store(val != 0, Ordering::Relaxed);
    }
    cell.load(Ordering::Relaxed)
}

pub fn wheel_scroll_lines() -> f32 {
    static CACHED: OnceLock<std::sync::atomic::AtomicU32> = OnceLock::new();
    let cell = CACHED.get_or_init(|| std::sync::atomic::AtomicU32::new(3));
    if WHEEL_LINES_DIRTY.swap(false, Ordering::Relaxed) {
        let mut val: u32 = 3;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some(&mut val as *mut u32 as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        cell.store(val.clamp(1, 20), Ordering::Relaxed);
    }
    cell.load(Ordering::Relaxed) as f32
}

pub fn clipboard_sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

#[repr(C)]
struct WindowStateHeader {
    dpi: f32,
}

#[repr(C)]
struct WindowState<H: WindowHandler> {
    dpi: f32,
    handler: H,
    wake_queued: std::sync::Arc<AtomicBool>,
    timer_ms: Option<u32>,
    current_cursor: CursorKind,
    tracking_leave: bool,
    is_spotlight: bool,
    pending_high_surrogate: Option<u16>,
    last_frame_at: std::time::Instant,
    cursors: [HCURSOR; 6],
}

fn apply_cursor<H: WindowHandler>(state: &mut WindowState<H>, x: f32, y: f32) {
    let kind = state.handler.cursor_at(x, y);
    state.current_cursor = kind;
    let idx = match kind {
        CursorKind::Arrow => 0,
        CursorKind::Pointer => 1,
        CursorKind::Text => 2,
        CursorKind::ResizeEW => 3,
        CursorKind::ResizeNS => 4,
        CursorKind::No => 5,
    };
    let h = state.cursors[idx];
    if !h.is_invalid() {
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(h));
        }
    }
}

fn preferred_drop_effect_fmt() -> u32 {
    static FMT: OnceLock<u32> = OnceLock::new();
    *FMT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) })
}

#[derive(Clone, Copy)]
enum WindowMode {
    Normal,
    Installer,
    Spotlight { start_hidden: bool },
}

pub fn run_app<H: WindowHandler + 'static>(
    title: &str,
    width: i32,
    height: i32,
    init_handler: impl FnOnce(&Window) -> H,
) {
    run_window(title, width, height, WindowMode::Normal, init_handler);
    join_child_windows();
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}

pub fn spawn_in_process_app_window<H: WindowHandler + 'static>(
    title: &'static str,
    width: i32,
    height: i32,
    init_handler: impl FnOnce(&Window) -> H + Send + 'static,
) {
    let handle = std::thread::spawn(move || {
        run_window(title, width, height, WindowMode::Normal, init_handler);
    });
    let mut threads = CHILD_WINDOW_THREADS.lock().unwrap_or_else(|e| e.into_inner());
    threads.retain(|h| !h.is_finished());
    threads.push(handle);
}

fn join_child_windows() {
    loop {
        let batch = {
            let mut threads = CHILD_WINDOW_THREADS.lock().unwrap_or_else(|e| e.into_inner());
            if threads.is_empty() {
                break;
            }
            std::mem::take(&mut *threads)
        };
        for h in batch {
            let _ = h.join();
        }
    }
}

pub fn run_installer<H: WindowHandler + 'static>(
    title: &str,
    width: i32,
    height: i32,
    init_handler: impl FnOnce(&Window) -> H,
) {
    run_window(title, width, height, WindowMode::Installer, init_handler);
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}

pub fn run_spotlight<H: WindowHandler + 'static>(
    start_hidden: bool,
    width: i32,
    height: i32,
    init_handler: impl FnOnce(&Window) -> H,
) {
    run_window(
        "Velum Spotlight",
        width,
        height,
        WindowMode::Spotlight { start_hidden },
        init_handler,
    );
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}

fn run_window<H: WindowHandler + 'static>(
    title: &str,
    width: i32,
    height: i32,
    mode: WindowMode,
    init_handler: impl FnOnce(&Window) -> H,
) {
    let is_spotlight = matches!(mode, WindowMode::Spotlight { .. });
    unsafe {
        enable_dpi_awareness();
        let co_init_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();

        let _spotlight_mutex = if let WindowMode::Spotlight { start_hidden } = mode {
            let m = CreateMutexW(None, false, w!("Local\\VelumSpotlightSingleton")).ok();
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if !start_hidden {
                    if let Ok(existing) = FindWindowW(w!("VelumSpotlightWindowClass"), None) {
                        if !existing.is_invalid() {
                            let _ = PostMessageW(Some(existing), WM_VELUM_SPOTLIGHT_SHOW, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                if let Some(h) = m {
                    let _ = CloseHandle(h);
                }
                if co_init_ok {
                    CoUninitialize();
                }
                return;
            }
            m
        } else {
            None
        };

        let Ok(hinstance) = GetModuleHandleW(None) else {
            if let Some(h) = _spotlight_mutex {
                let _ = CloseHandle(h);
            }
            if co_init_ok {
                CoUninitialize();
            }
            return;
        };
        let is_installer = matches!(mode, WindowMode::Installer);
        let class_name = if is_spotlight {
            w!("VelumSpotlightWindowClass")
        } else if is_installer {
            w!("VelumSetupWindowClass")
        } else {
            w!("VelumMainWindowClass")
        };

        static CACHED_ICONS: OnceLock<(isize, isize)> = OnceLock::new();
        static CACHED_CURSORS: OnceLock<[isize; 6]> = OnceLock::new();
        static REGISTERED_CLASSES: Mutex<[bool; 3]> = Mutex::new([false; 3]);

        let (icon_big_raw, icon_sm_raw) = *CACHED_ICONS.get_or_init(|| {
            let big = LoadImageW(
                Some(hinstance.into()),
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                LR_SHARED,
            )
            .map(|h| h.0 as isize)
            .unwrap_or(0);
            let sm = LoadImageW(
                Some(hinstance.into()),
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_SHARED,
            )
            .map(|h| h.0 as isize)
            .unwrap_or(0);
            (big, sm)
        });
        let icon_big = HICON(icon_big_raw as *mut _);
        let icon_sm = HICON(icon_sm_raw as *mut _);

        let cursor_raw = *CACHED_CURSORS.get_or_init(|| {
            [
                LoadCursorW(None, IDC_ARROW).map(|c| c.0 as isize).unwrap_or(0),
                LoadCursorW(None, IDC_HAND).map(|c| c.0 as isize).unwrap_or(0),
                LoadCursorW(None, IDC_IBEAM).map(|c| c.0 as isize).unwrap_or(0),
                LoadCursorW(None, IDC_SIZEWE).map(|c| c.0 as isize).unwrap_or(0),
                LoadCursorW(None, IDC_SIZENS).map(|c| c.0 as isize).unwrap_or(0),
                LoadCursorW(None, IDC_NO).map(|c| c.0 as isize).unwrap_or(0),
            ]
        });
        let cursors = [
            HCURSOR(cursor_raw[0] as *mut _),
            HCURSOR(cursor_raw[1] as *mut _),
            HCURSOR(cursor_raw[2] as *mut _),
            HCURSOR(cursor_raw[3] as *mut _),
            HCURSOR(cursor_raw[4] as *mut _),
            HCURSOR(cursor_raw[5] as *mut _),
        ];

        let class_slot = if is_spotlight { 2 } else if is_installer { 1 } else { 0 };
        {
            let mut reg = REGISTERED_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
            if !reg[class_slot] {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(wnd_proc::<H>),
                    hInstance: hinstance.into(),
                    hIcon: icon_big,
                    hIconSm: icon_sm,
                    hCursor: cursors[0],
                    lpszClassName: class_name,
                    ..Default::default()
                };
                RegisterClassExW(&wc);
                reg[class_slot] = true;
            }
        }

        let title_w = to_wide_null(title);
        let (ex_style, win_style, init_x, init_y, init_w, init_h) = if is_spotlight {
            (
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                WS_POPUP,
                120,
                80,
                width,
                height,
            )
        } else if is_installer {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let wa = mi.rcWork;
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let mdpi = (dpi_x.max(96)) as f32;
            let scaled_w = ((width as f32) * (mdpi / 96.0)).round() as i32;
            let scaled_h = ((height as f32) * (mdpi / 96.0)).round() as i32;
            let cx = wa.left + ((wa.right - wa.left - scaled_w) / 2).max(0);
            let cy = wa.top + ((wa.bottom - wa.top - scaled_h) / 2).max(0);
            (
                WS_EX_NOREDIRECTIONBITMAP,
                WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
                cx,
                cy,
                scaled_w,
                scaled_h,
            )
        } else {
            let (bx, by, bw, bh) = if let Some((sx, sy, sw, sh)) =
                crate::theme::AppSettings::cached_window_bounds()
            {
                Window::clamp_bounds(sx, sy, sw, sh)
            } else {
                (120, 80, width, height)
            };
            (
                WS_EX_NOREDIRECTIONBITMAP,
                WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
                bx,
                by,
                bw,
                bh,
            )
        };
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            PCWSTR(title_w.as_ptr()),
            win_style,
            init_x,
            init_y,
            init_w,
            init_h,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) else {
            if let Some(h) = _spotlight_mutex {
                let _ = CloseHandle(h);
            }
            if co_init_ok {
                CoUninitialize();
            }
            return;
        };

        let wake_queued = std::sync::Arc::new(AtomicBool::new(false));
        {
            let mut wins = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
            wins.push((hwnd.0 as isize, wake_queued.clone()));
        }
        if !is_spotlight {
            let cloak: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                &cloak as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
        }

        let dark: i32 = if is_installer || !is_windows_light_theme() { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let corner = if is_spotlight { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let backdrop = if is_spotlight { DWMSBT_NONE } else { DWMSBT_TABBEDWINDOW };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        );
        if is_spotlight {
            let ncrp = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &ncrp as *const _ as *const _,
                std::mem::size_of_val(&ncrp) as u32,
            );
            let no_border: u32 = 0xFFFF_FFFE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &no_border as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        }

        let mut startup_hotkey_err: Option<String> = None;
        if is_spotlight {
            let (lbl, ok) = register_configured_spotlight_hotkey(hwnd);
            if !ok {
                startup_hotkey_err = Some(lbl);
            }
            SPOTLIGHT_TRAY_HICON.store(icon_sm.0 as isize, Ordering::Relaxed);
            TASKBAR_CREATED_MSG.store(
                windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            add_tray_icon(hwnd, icon_sm);
            if let Some(lbl) = startup_hotkey_err {
                show_spotlight_notification(
                    hwnd,
                    "Velum Spotlight",
                    &format!("Shortcut {lbl} is in use by another app"),
                );
            }
        }

        let init_dpi = window_dpi_safe(hwnd);
        let win = Window { hwnd, dpi: init_dpi };
        let handler = init_handler(&win);
        let actual_dpi = window_dpi_safe(hwnd);

        let mut state = Box::new(WindowState {
            dpi: actual_dpi,
            handler,
            wake_queued,
            timer_ms: None,
            current_cursor: CursorKind::Arrow,
            tracking_leave: false,
            is_spotlight,
            pending_high_surrogate: None,
            last_frame_at: std::time::Instant::now(),
            cursors,
        });
        state.dpi = actual_dpi;
        SetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, Box::into_raw(state) as isize);

        match mode {
            WindowMode::Normal | WindowMode::Installer => {
                let mut start_max = false;
                if matches!(mode, WindowMode::Normal) {
                    let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr.is_null() {
                        start_max = (*ptr).handler.initial_show_maximized();
                    }
                }
                let _ = ShowWindow(hwnd, if start_max { SW_SHOWMAXIMIZED } else { SW_SHOW });
                let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                    as *mut WindowState<H>;
                if !ptr.is_null() {
                    let post_show_dpi = window_dpi_safe(hwnd);
                    if (post_show_dpi - (*ptr).dpi).abs() > 0.5 {
                        (*ptr).dpi = post_show_dpi;
                        let dpi_win = Window { hwnd, dpi: post_show_dpi };
                        (*ptr).handler.on_event(&dpi_win, PlatformEvent::DpiChanged { dpi: post_show_dpi });
                    }
                    let ptr_paint = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr_paint.is_null() {
                        let pw = Window { hwnd, dpi: (*ptr_paint).dpi };
                        (*ptr_paint).handler.on_event(&pw, PlatformEvent::Paint);
                    }
                    let ptr_now = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr_now.is_null() {
                        sync_anim_timer_state(hwnd, &mut *ptr_now);
                    }
                    let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
                }
                let uncloak: i32 = 0;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAK,
                    &uncloak as *const i32 as *const _,
                    std::mem::size_of::<i32>() as u32,
                );
            }
            WindowMode::Spotlight { start_hidden } => {
                if !start_hidden {
                    let _ = PostMessageW(Some(hwnd), WM_VELUM_SPOTLIGHT_SHOW, WPARAM(0), LPARAM(0));
                }
            }
        }

        let ole_init_ok = if matches!(mode, WindowMode::Normal) {
            OleInitialize(None).is_ok()
        } else {
            false
        };
        let _ = AddClipboardFormatListener(hwnd);
        let _drop_target: Option<windows::Win32::System::Ole::IDropTarget> =
            if matches!(mode, WindowMode::Normal) && ole_init_ok {
                let dt: windows::Win32::System::Ole::IDropTarget =
                    ole_dnd::VelumDropTarget::new(WindowDropCallback::<H>::new(hwnd)).into();
                let _ = RegisterDragDrop(hwnd, &dt);
                Some(dt)
            } else {
                None
            };

        let mut msg = MSG::default();
        'msg_loop: loop {
            let mut painted_in_loop = false;
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'msg_loop;
                }
                if msg.message == WM_MOUSEMOVE && msg.hwnd == hwnd {
                    let mut peek = MSG::default();
                    if PeekMessageW(&mut peek, Some(hwnd), 0, 0, PM_NOREMOVE).as_bool()
                        && peek.message == WM_MOUSEMOVE
                    {
                        continue;
                    }
                }
                if msg.hwnd == hwnd
                    && (msg.message == WM_PAINT
                        || (msg.message == WM_TIMER && msg.wParam.0 == TIMER_ANIM_ID))
                {
                    painted_in_loop = true;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            let anim_active = if !ptr.is_null() && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                (*ptr).handler.next_wakeup_ms().is_some_and(|ms| ms <= 16)
            } else {
                false
            };
            if painted_in_loop && anim_active {
                continue;
            }
            let want_vsync = !painted_in_loop && anim_active;

            if want_vsync {
                (*ptr).handler.before_vsync_frame();
                let ptr_now = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                    as *mut WindowState<H>;
                if !ptr_now.is_null() {
                    let t_frame = std::time::Instant::now();
                    (*ptr_now).last_frame_at = t_frame;
                    let win = Window { hwnd, dpi: (*ptr_now).dpi };
                    (*ptr_now).handler.on_event(&win, PlatformEvent::AnimTick);
                    let ptr_p = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr_p.is_null() {
                        let win_p = Window { hwnd, dpi: (*ptr_p).dpi };
                        (*ptr_p).handler.on_event(&win_p, PlatformEvent::Paint);
                        let _ = ValidateRect(Some(hwnd), None);
                    }
                    let ptr_after = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr_after.is_null() {
                        sync_anim_timer_state(hwnd, &mut *ptr_after);
                        let still_fast = (*ptr_after).handler.next_wakeup_ms().is_some_and(|ms| ms <= 16);
                        if still_fast && !(*ptr_after).handler.has_waitable_frame() && t_frame.elapsed().as_millis() < 12 {
                            let t_dwm = std::time::Instant::now();
                            let _ = DwmFlush();
                            if t_dwm.elapsed().as_micros() < 1000 && t_frame.elapsed().as_millis() < 2 {
                                std::thread::sleep(std::time::Duration::from_millis(8));
                            }
                        }
                    }
                }
                continue;
            }

            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        drop(_drop_target);
        if let Some(h) = _spotlight_mutex {
            let _ = CloseHandle(h);
        }
        if ole_init_ok {
            OleUninitialize();
        }
        if co_init_ok {
            CoUninitialize();
        }
    }
}

struct WindowDropCallback<H> {
    hwnd_raw: isize,
    _marker: PhantomData<fn() -> H>,
}

unsafe impl<H> Send for WindowDropCallback<H> {}
unsafe impl<H> Sync for WindowDropCallback<H> {}

impl<H> WindowDropCallback<H> {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd_raw: hwnd.0 as isize,
            _marker: PhantomData,
        }
    }

    fn client_pos(&self, sx: i32, sy: i32, scale: f32) -> (f32, f32) {
        let mut pt = POINT { x: sx, y: sy };
        unsafe {
            let _ = ScreenToClient(HWND(self.hwnd_raw as *mut _), &mut pt);
        }
        (pt.x as f32 / scale, pt.y as f32 / scale)
    }

    fn mods_from_flags(flags: u32) -> Modifiers {
        Modifiers {
            ctrl: (flags & 8) != 0,
            shift: (flags & 4) != 0,
            alt: (flags & 32) != 0,
            win: false,
        }
    }
}

impl<H: WindowHandler + 'static> ole_dnd::OleDropCallback for WindowDropCallback<H> {
    fn on_drag_hover(&self, x: i32, y: i32, paths: &[PathBuf], key_flags: u32, allowed: u32) -> u32 {
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut _);
            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if ptr.is_null() {
                return 0;
            }
            let dpi = (*ptr).dpi;
            let scale = dpi / 96.0;
            let (dx, dy) = self.client_pos(x, y, scale);
            let win = Window { hwnd, dpi };
            let eff = (*ptr).handler.ole_drag_hover(&win, dx, dy, paths, Self::mods_from_flags(key_flags), allowed);
            let ptr2 = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !ptr2.is_null() {
                sync_anim_timer_state(hwnd, &mut *ptr2);
            }
            eff
        }
    }

    fn on_drag_leave(&self) {
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut _);
            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if ptr.is_null() {
                return;
            }
            let win = Window { hwnd, dpi: (*ptr).dpi };
            (*ptr).handler.ole_drag_leave(&win);
            let ptr2 = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !ptr2.is_null() {
                sync_anim_timer_state(hwnd, &mut *ptr2);
            }
        }
    }

    fn on_drop(&self, x: i32, y: i32, paths: &[PathBuf], key_flags: u32, allowed: u32) -> u32 {
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut _);
            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if ptr.is_null() {
                return 0;
            }
            let dpi = (*ptr).dpi;
            let scale = dpi / 96.0;
            let (dx, dy) = self.client_pos(x, y, scale);
            let win = Window { hwnd, dpi };
            let eff = (*ptr).handler.ole_drag_drop(&win, dx, dy, paths, Self::mods_from_flags(key_flags), allowed);
            let ptr2 = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !ptr2.is_null() {
                sync_anim_timer_state(hwnd, &mut *ptr2);
            }
            eff
        }
    }
}

fn sync_anim_timer_state<H: WindowHandler>(hwnd: HWND, state: &mut WindowState<H>) {
    let want = unsafe {
        let vis = IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool();
        state
            .handler
            .next_wakeup_ms()
            .filter(|&ms| vis || (state.is_spotlight && ms > 50))
            .map(|ms| ms.max(8))
    };
    unsafe {
        match (want, state.timer_ms) {
            (Some(ms), Some(cur)) if ms == cur => {}
            (Some(ms), _) => {
                SetTimer(Some(hwnd), TIMER_ANIM_ID, ms, None);
                state.timer_ms = Some(ms);
            }
            (None, Some(_)) => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                state.timer_ms = None;
            }
            (None, None) => {}
        }
    }
}

unsafe extern "system" fn wnd_proc<H: WindowHandler>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_CREATE {
            return LRESULT(0);
        }

        if msg == WM_NCCALCSIZE {
            if wparam.0 != 0 {
                let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                if IsZoomed(hwnd).as_bool() {
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                        params.rgrc[0] = mi.rcWork;
                    }
                }
            }
            return LRESULT(0);
        }

        let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
        if tb_msg != 0 && msg == tb_msg {
            let raw_icon = SPOTLIGHT_TRAY_HICON.load(Ordering::Relaxed);
            if raw_icon != 0 {
                add_tray_icon(hwnd, HICON(raw_icon as *mut _));
            }
            return LRESULT(0);
        }

        if msg == WM_GETMINMAXINFO {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            let dpi_scale = window_dpi_safe(hwnd) / 96.0;
            mmi.ptMinTrackSize.x = (400.0 * dpi_scale).round() as i32;
            mmi.ptMinTrackSize.y = (340.0 * dpi_scale).round() as i32;
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                mmi.ptMaxPosition.x = mi.rcWork.left - mi.rcMonitor.left;
                mmi.ptMaxPosition.y = mi.rcWork.top - mi.rcMonitor.top;
                mmi.ptMaxSize.x = mi.rcWork.right - mi.rcWork.left;
                mmi.ptMaxSize.y = mi.rcWork.bottom - mi.rcWork.top;
            }
            return LRESULT(0);
        }

        if msg == WM_ERASEBKGND {
            return LRESULT(1);
        }

        if msg == WM_NCPAINT {
            return LRESULT(0);
        }

        if msg == WM_NCACTIVATE {
            return LRESULT(1);
        }

        if msg == WM_NCDESTROY {
            let mut drop_msg = MSG::default();
            while PeekMessageW(&mut drop_msg, Some(hwnd), WM_VELUM_OLE_DRAG, WM_VELUM_OLE_DRAG, PM_REMOVE).as_bool() {
                drop(Box::from_raw(drop_msg.lParam.0 as *mut Vec<PathBuf>));
            }
            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            return LRESULT(0);
        }

        if msg == WM_VELUM_OLE_DRAG {
            let paths = *Box::from_raw(lparam.0 as *mut Vec<PathBuf>);
            let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !ptr.is_null() {
                let moved = ole_dnd::start_ole_file_drag(hwnd, &paths);
                let ptr2 = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                    as *mut WindowState<H>;
                if !ptr2.is_null() {
                    let win = Window { hwnd, dpi: (*ptr2).dpi };
                    (*ptr2).handler.on_event(&win, PlatformEvent::OleDragFinished { moved });
                    let ptr3 = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                        as *mut WindowState<H>;
                    if !ptr3.is_null() {
                        sync_anim_timer_state(hwnd, &mut *ptr3);
                    }
                }
            }
            return LRESULT(0);
        }

        let ptr = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
            as *mut WindowState<H>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let dispatch = |evt: PlatformEvent| {
            let p = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !p.is_null() {
                let w = Window { hwnd, dpi: (*p).dpi };
                (*p).handler.on_event(&w, evt);
            }
        };
        let resync_timer = || {
            let p = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !p.is_null() {
                sync_anim_timer_state(hwnd, &mut *p);
            }
        };
        let re_cursor = |sx: f32, sy: f32| {
            let p = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
                as *mut WindowState<H>;
            if !p.is_null() {
                apply_cursor(&mut *p, sx, sy);
            }
        };

        if msg == WM_DPICHANGED {
            let new_dpi = ((wparam.0 & 0xFFFF) as f32).max(96.0);
            let rect = *(lparam.0 as *const RECT);
            let hidden_spotlight = (*ptr).is_spotlight && !IsWindowVisible(hwnd).as_bool();
            (*ptr).dpi = new_dpi;
            if !hidden_spotlight {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            dispatch(PlatformEvent::DpiChanged { dpi: new_dpi });
            return LRESULT(0);
        }

        if msg == WM_NCLBUTTONDBLCLK {
            if wparam.0 as u32 == HTCAPTION {
                let win = Window { hwnd, dpi: (*ptr).dpi };
                win.toggle_maximize();
                return LRESULT(0);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        if msg == WM_CAPTURECHANGED || msg == WM_KILLFOCUS {
            (*ptr).pending_high_surrogate = None;
            dispatch(PlatformEvent::CaptureLost);
            resync_timer();
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let cur_dpi = (*ptr).dpi;
        let is_spotlight_win = (*ptr).is_spotlight;
        let scale = cur_dpi / 96.0;

        match msg {
            WM_NCHITTEST => {
                let sx = (lparam.0 & 0xFFFF) as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);

                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let border = (6.0 * scale).round() as i32;

                if !is_spotlight_win && !IsZoomed(hwnd).as_bool() {
                    let left = pt.x < border;
                    let right = pt.x >= rc.right - border;
                    let top = pt.y < border;
                    let bottom = pt.y >= rc.bottom - border;
                    if top && left {
                        return LRESULT(HTTOPLEFT as isize);
                    }
                    if top && right {
                        return LRESULT(HTTOPRIGHT as isize);
                    }
                    if bottom && left {
                        return LRESULT(HTBOTTOMLEFT as isize);
                    }
                    if bottom && right {
                        return LRESULT(HTBOTTOMRIGHT as isize);
                    }
                    if left {
                        return LRESULT(HTLEFT as isize);
                    }
                    if right {
                        return LRESULT(HTRIGHT as isize);
                    }
                    if top {
                        return LRESULT(HTTOP as isize);
                    }
                    if bottom {
                        return LRESULT(HTBOTTOM as isize);
                    }
                }

                let dx = pt.x as f32 / scale;
                let dy = pt.y as f32 / scale;
                if (*ptr).handler.is_caption_area(dx, dy) {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN => {
                dispatch(PlatformEvent::NonClientClick);
                resync_timer();
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let _ = ScreenToClient(hwnd, &mut pt);
                        re_cursor(pt.x as f32 / scale, pt.y as f32 / scale);
                        return LRESULT(1);
                    }
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_SETTINGCHANGE => {
                WHEEL_LINES_DIRTY.store(true, Ordering::Relaxed);
                ANIM_ENABLED_DIRTY.store(true, Ordering::Relaxed);
                let is_light = is_windows_light_theme();
                dispatch(PlatformEvent::SystemThemeChanged { is_light });
                return LRESULT(0);
            }
            WM_SIZE => {
                if wparam.0 == 1 {
                    return LRESULT(0);
                }
                let win = Window { hwnd, dpi: cur_dpi };
                let (w, h) = win.client_size_px();
                dispatch(PlatformEvent::Resize { width: w, height: h, dpi: cur_dpi });
                resync_timer();
                return LRESULT(0);
            }
            WM_PAINT => {
                let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
                let _ = windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
                if !((*ptr).is_spotlight && !IsWindowVisible(hwnd).as_bool()) {
                    dispatch(PlatformEvent::Paint);
                }
                let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
                resync_timer();
                return LRESULT(0);
            }
            WM_COPYDATA => {
                if is_spotlight_win || lparam.0 == 0 {
                    return LRESULT(0);
                }
                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                if cds.dwData == COPYDATA_VELUM_OPEN_PATH
                    && cds.cbData > 0
                    && cds.cbData <= 65536
                    && !cds.lpData.is_null()
                {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Some(path) = decode_open_path_copydata(cds.dwData, bytes) {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        } else if !IsWindowVisible(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_SHOW);
                        }
                        let _ = SetForegroundWindow(hwnd);
                        dispatch(PlatformEvent::OpenPathInNewTab(path));
                        resync_timer();
                        return LRESULT(1);
                    }
                } else if cds.dwData == COPYDATA_VELUM_NEW_WINDOW && cds.cbData <= 65536 {
                    let target = if cds.cbData > 0 && !cds.lpData.is_null() {
                        let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                        let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                        std::str::from_utf8(trimmed)
                            .ok()
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                    } else {
                        None
                    };
                    dispatch(PlatformEvent::SpawnNewWindow(target));
                    resync_timer();
                    return LRESULT(1);
                }
                return LRESULT(0);
            }
            WM_TIMER => {
                if wparam.0 == TIMER_ANIM_ID {
                    if (*ptr).last_frame_at.elapsed().as_millis() >= 4 {
                        (*ptr).last_frame_at = std::time::Instant::now();
                        dispatch(PlatformEvent::AnimTick);
                        if IsWindowVisible(hwnd).as_bool() {
                            dispatch(PlatformEvent::Paint);
                            let _ = ValidateRect(Some(hwnd), None);
                        }
                        resync_timer();
                    }
                }
                return LRESULT(0);
            }
            WM_VELUM_WAKE => {
                (*ptr).wake_queued.store(false, Ordering::SeqCst);
                dispatch(PlatformEvent::Wake);
                resync_timer();
                return LRESULT(0);
            }
            WM_VELUM_SPOTLIGHT_SHOW => {
                dispatch(PlatformEvent::SpotlightShow);
                resync_timer();
                return LRESULT(0);
            }
            WM_VELUM_SPOTLIGHT_RELOAD_HOTKEY => {
                if is_spotlight_win {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT_ID);
                    let (lbl, ok) = register_configured_spotlight_hotkey(hwnd);
                    update_tray_tooltip(hwnd, &lbl);
                    if !ok {
                        show_spotlight_notification(
                            hwnd,
                            "Velum Spotlight",
                            &format!("Shortcut {lbl} is in use by another app"),
                        );
                    }
                }
                return LRESULT(0);
            }
            WM_HOTKEY => {
                if wparam.0 as i32 == HOTKEY_SPOTLIGHT_ID {
                    dispatch(PlatformEvent::SpotlightToggle);
                    resync_timer();
                }
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                let active_kind = wparam.0 & 0xFFFF;
                if is_spotlight_win && active_kind == 0 {
                    dispatch(PlatformEvent::WindowDeactivated);
                    resync_timer();
                } else if !is_spotlight_win && active_kind == 2 {
                    dispatch(PlatformEvent::WindowClickActivated);
                }
                return LRESULT(0);
            }
            WM_CLIPBOARDUPDATE => {
                dispatch(PlatformEvent::ClipboardChanged);
                resync_timer();
                return LRESULT(0);
            }
            WM_VELUM_TRAY_ICON => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                if mouse_msg == WM_LBUTTONUP {
                    dispatch(PlatformEvent::SpotlightToggle);
                    resync_timer();
                } else if mouse_msg == WM_RBUTTONUP {
                    if let Ok(menu) = CreatePopupMenu() {
                        let hk = crate::theme::AppSettings::load().spotlight_hotkey;
                        let open_lbl = to_wide_null(&format!("Open Spotlight ({hk})"));
                        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(open_lbl.as_ptr()));
                        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Open Velum Explorer"));
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Quit Spotlight"));
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None);
                        let _ = DestroyMenu(menu);
                        match cmd.0 {
                            1 => {
                                dispatch(PlatformEvent::SpotlightShow);
                                resync_timer();
                            }
                            2 => {
                                if let Ok(exe) = std::env::current_exe() {
                                    let _ = std::process::Command::new(exe).spawn();
                                }
                            }
                            3 => {
                                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                            _ => {}
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if !(*ptr).tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        (*ptr).tracking_leave = true;
                    }
                }
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseMove { x, y, mods: Modifiers::current() });
                re_cursor(x, y);
                resync_timer();
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                (*ptr).tracking_leave = false;
                dispatch(PlatformEvent::MouseLeave);
                resync_timer();
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseDown { x, y, button: MouseButton::Left, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseDoubleClick { x, y, button: MouseButton::Left, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseUp { x, y, button: MouseButton::Left, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_RBUTTONDOWN => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseDown { x, y, button: MouseButton::Right, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseUp { x, y, button: MouseButton::Right, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_MBUTTONDOWN => {
                let (x, y) = unpack_pos(lparam, scale);
                dispatch(PlatformEvent::MouseDown { x, y, button: MouseButton::Middle, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(0);
            }
            WM_XBUTTONDOWN => {
                let (x, y) = unpack_pos(lparam, scale);
                let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
                let button = if xbtn == 1 { MouseButton::X1 } else { MouseButton::X2 };
                dispatch(PlatformEvent::MouseDown { x, y, button, mods: Modifiers::current() });
                resync_timer();
                return LRESULT(1);
            }
            WM_MOUSEWHEEL => {
                let sx = (lparam.0 & 0xFFFF) as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let raw_delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let mods = Modifiers::current();
                let (dx, dy) = if mods.shift {
                    (-(raw_delta / 120.0), 0.0)
                } else {
                    (0.0, raw_delta / 120.0)
                };
                dispatch(PlatformEvent::MouseWheel {
                    x: pt.x as f32 / scale,
                    y: pt.y as f32 / scale,
                    delta_y: dy,
                    delta_x: dx,
                    mods,
                });
                resync_timer();
                return LRESULT(0);
            }
            WM_MOUSEHWHEEL => {
                let sx = (lparam.0 & 0xFFFF) as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let raw_delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                dispatch(PlatformEvent::MouseWheel {
                    x: pt.x as f32 / scale,
                    y: pt.y as f32 / scale,
                    delta_y: 0.0,
                    delta_x: raw_delta / 120.0,
                    mods: Modifiers::current(),
                });
                resync_timer();
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = (wparam.0 & 0xFFFF) as u16;
                let mods = Modifiers::current();
                if msg == WM_SYSKEYDOWN && mods.alt && !mods.ctrl && !mods.shift && vk == 0x73 {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                dispatch(PlatformEvent::KeyDown { vk, mods });
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let _ = ScreenToClient(hwnd, &mut pt);
                    re_cursor(pt.x as f32 / scale, pt.y as f32 / scale);
                }
                resync_timer();
                return LRESULT(0);
            }
            WM_KEYUP => {
                let vk = (wparam.0 & 0xFFFF) as u16;
                let mods = Modifiers::current();
                dispatch(PlatformEvent::KeyUp { vk, mods });
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let _ = ScreenToClient(hwnd, &mut pt);
                    re_cursor(pt.x as f32 / scale, pt.y as f32 / scale);
                }
                resync_timer();
                return LRESULT(0);
            }
            WM_CHAR => {
                let code = (wparam.0 & 0xFFFF) as u16;
                if (0xD800..=0xDBFF).contains(&code) {
                    (*ptr).pending_high_surrogate = Some(code);
                    return LRESULT(0);
                }
                let resolved = if (0xDC00..=0xDFFF).contains(&code) {
                    if let Some(hi) = (*ptr).pending_high_surrogate.take() {
                        let cp = 0x10000 + (((hi as u32 - 0xD800) << 10) | (code as u32 - 0xDC00));
                        char::from_u32(cp)
                    } else {
                        None
                    }
                } else {
                    (*ptr).pending_high_surrogate = None;
                    char::from_u32(code as u32)
                };
                if let Some(ch) = resolved {
                    dispatch(PlatformEvent::Char { ch, mods: Modifiers::current() });
                    resync_timer();
                }
                return LRESULT(0);
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut _);
                let mut pt = POINT::default();
                let _ = windows::Win32::UI::Shell::DragQueryPoint(hdrop, &mut pt);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::with_capacity(count as usize);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len > 0 {
                        let mut buf = vec![0u16; len.saturating_add(1) as usize];
                        DragQueryFileW(hdrop, i, Some(&mut buf));
                        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                        paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
                    }
                }
                DragFinish(hdrop);
                dispatch(PlatformEvent::DropFiles {
                    x: pt.x as f32 / scale,
                    y: pt.y as f32 / scale,
                    paths,
                });
                resync_timer();
                return LRESULT(0);
            }
            0x0219 => {
                if matches!(wparam.0, 0x8000 | 0x8004 | 0x0007) {
                    dispatch(PlatformEvent::DeviceChange);
                    resync_timer();
                }
                return LRESULT(1);
            }
            WM_CLOSE => {
                if is_spotlight_win {
                    windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd).ok();
                } else {
                    dispatch(PlatformEvent::CloseRequested);
                    resync_timer();
                }
                return LRESULT(0);
            }
            WM_VELUM_DESTROY => {
                let _ = RevokeDragDrop(hwnd);
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_DESTROY => {
                let _ = RemoveClipboardFormatListener(hwnd);
                if is_spotlight_win {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT_ID);
                    remove_tray_icon(hwnd);
                } else {
                    let _ = RevokeDragDrop(hwnd);
                }
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                {
                    let mut wins = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
                    wins.retain(|(raw, _)| *raw != hwnd.0 as isize);
                }
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn unpack_pos(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

fn clipboard_owner() -> Option<HWND> {
    let active = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() };
    if !active.is_invalid() {
        return Some(active);
    }
    let wins = LIVE_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    wins.first()
        .map(|(raw, _)| *raw)
        .filter(|&r| r != 0)
        .map(|r| HWND(r as *mut _))
}

pub fn set_clipboard_text(text: &str) {
    unsafe {
        if OpenClipboard(clipboard_owner()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let wide = to_wide_null(text);
        let bytes = wide.len() * 2;
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT_U32, Some(HANDLE(hmem.0))).is_err() {
                    let _ = GlobalFree(Some(hmem));
                }
            } else {
                let _ = GlobalFree(Some(hmem));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn get_clipboard_text_capped(max_bytes: usize) -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT_U32).is_err() {
            let _ = CloseClipboard();
            return None;
        }
        let mut out = None;
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_U32) {
            let hmem = HGLOBAL(handle.0);
            let byte_sz = GlobalSize(hmem);
            if byte_sz <= max_bytes {
                let max_u16 = byte_sz / 2;
                let ptr = GlobalLock(hmem) as *const u16;
                if !ptr.is_null() && max_u16 > 0 {
                    let mut len = 0usize;
                    while len < max_u16 && *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    out = Some(String::from_utf16_lossy(slice));
                    let _ = GlobalUnlock(hmem);
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hmem);
                }
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn get_clipboard_text() -> Option<String> {
    get_clipboard_text_capped(usize::MAX)
}

pub fn get_clipboard_text_or_single_path(max_bytes: usize) -> Option<String> {
    if let Some(txt) = get_clipboard_text_capped(max_bytes) {
        if !txt.is_empty() {
            return Some(txt);
        }
    }
    get_clipboard_files().and_then(|(paths, _)| {
        paths
            .into_iter()
            .next()
            .map(|p| p.to_string_lossy().into_owned())
    })
}

pub fn set_clipboard_files(paths: &[PathBuf], is_cut: bool) {
    if paths.is_empty() {
        return;
    }
    unsafe {
        if OpenClipboard(clipboard_owner()).is_err() {
            return;
        }
        let _ = EmptyClipboard();

        if let Some(hmem) = ole_dnd::build_hdrop_hglobal(paths) {
            if SetClipboardData(CF_HDROP_U32, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
            }
        }

        let fmt = preferred_drop_effect_fmt();
        if fmt != 0 {
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) {
                let ptr = GlobalLock(hmem) as *mut u32;
                if !ptr.is_null() {
                    *ptr = if is_cut { 2 } else { 1 };
                    let _ = GlobalUnlock(hmem);
                    if SetClipboardData(fmt, Some(HANDLE(hmem.0))).is_err() {
                        let _ = GlobalFree(Some(hmem));
                    }
                } else {
                    let _ = GlobalFree(Some(hmem));
                }
            }
        }

        let _ = CloseClipboard();
    }
}

pub fn has_clipboard_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP_U32).is_ok() }
}

pub fn clear_clipboard_if_seq(expected_seq: u32) -> bool {
    unsafe {
        if GetClipboardSequenceNumber() != expected_seq {
            return false;
        }
        if OpenClipboard(clipboard_owner()).is_err() {
            return false;
        }
        let ok = if GetClipboardSequenceNumber() == expected_seq {
            EmptyClipboard().is_ok()
        } else {
            false
        };
        let _ = CloseClipboard();
        ok
    }
}

pub fn get_clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        if IsClipboardFormatAvailable(CF_HDROP_U32).is_err() {
            let _ = CloseClipboard();
            return None;
        }

        let mut is_cut = false;
        let fmt = preferred_drop_effect_fmt();
        if fmt != 0 && IsClipboardFormatAvailable(fmt).is_ok() {
            if let Ok(handle) = GetClipboardData(fmt) {
                let hmem = HGLOBAL(handle.0);
                if GlobalSize(hmem) >= 4 {
                    let ptr = GlobalLock(hmem) as *const u32;
                    if !ptr.is_null() {
                        is_cut = (*ptr & 2) != 0;
                        let _ = GlobalUnlock(hmem);
                    }
                }
            }
        }

        let mut paths = Vec::new();
        if let Ok(handle) = GetClipboardData(CF_HDROP_U32) {
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len.saturating_add(1) as usize];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
                }
            }
        }

        let _ = CloseClipboard();
        if paths.is_empty() {
            None
        } else {
            Some((paths, is_cut))
        }
    }
}

fn tray_icon_tip_data(hwnd: HWND, hicon: Option<HICON>, hotkey: &str) -> NOTIFYICONDATAW {
    let mut u_flags = NIF_MESSAGE | NIF_TIP;
    if hicon.is_some() {
        u_flags |= NIF_ICON;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: u_flags,
        uCallbackMessage: WM_VELUM_TRAY_ICON,
        hIcon: hicon.unwrap_or_default(),
        ..Default::default()
    };
    let tip = to_wide_null(&format!("Velum Spotlight ({hotkey})"));
    let len = tip.len().min(nid.szTip.len());
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    nid
}

unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) {
    let hk = crate::theme::AppSettings::load().spotlight_hotkey;
    let nid = tray_icon_tip_data(hwnd, Some(hicon), &hk);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

unsafe fn update_tray_tooltip(hwnd: HWND, hotkey: &str) {
    let nid = tray_icon_tip_data(hwnd, None, hotkey);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn show_spotlight_notification(hwnd: HWND, title: &str, body: &str) {
    if hwnd.is_invalid() {
        return;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    let t = to_wide_null(title);
    let tlen = t.len().min(nid.szInfoTitle.len());
    nid.szInfoTitle[..tlen].copy_from_slice(&t[..tlen]);
    let b = to_wide_null(body);
    let blen = b.len().min(nid.szInfo.len());
    nid.szInfo[..blen].copy_from_slice(&b[..blen]);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn register_configured_spotlight_hotkey(hwnd: HWND) -> (String, bool) {
    let settings = crate::theme::AppSettings::load();
    let (mods_bits, vk, label) = crate::theme::parse_spotlight_hotkey(&settings.spotlight_hotkey)
        .unwrap_or((0x0001, 0x20, "Alt+Space".into()));
    let ok = unsafe {
        RegisterHotKey(
            Some(hwnd),
            HOTKEY_SPOTLIGHT_ID,
            HOT_KEY_MODIFIERS(mods_bits) | MOD_NOREPEAT,
            vk,
        )
        .is_ok()
    };
    (label, ok)
}

pub fn reload_spotlight_hotkey() {
    unsafe {
        if let Ok(existing) = FindWindowW(w!("VelumSpotlightWindowClass"), None) {
            if !existing.is_invalid() {
                let _ = PostMessageW(
                    Some(existing),
                    WM_VELUM_SPOTLIGHT_RELOAD_HOTKEY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn spawn_spotlight_daemon(show_immediately: bool) {
    unsafe {
        if let Ok(existing) = FindWindowW(w!("VelumSpotlightWindowClass"), None) {
            if !existing.is_invalid() {
                if show_immediately {
                    let _ = PostMessageW(Some(existing), WM_VELUM_SPOTLIGHT_SHOW, WPARAM(0), LPARAM(0));
                }
                return;
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--spotlight");
        if !show_immediately {
            cmd.arg("--hidden");
        }
        let _ = cmd.spawn();
    }
}

pub fn stop_spotlight_daemon() {
    unsafe {
        if let Ok(existing) = FindWindowW(w!("VelumSpotlightWindowClass"), None) {
            if !existing.is_invalid() {
                let _ = PostMessageW(Some(existing), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn is_spotlight_autostart_enabled() -> bool {
    let mut buf = [0u16; 512];
    let mut cb = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("VelumSpotlight"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut cb),
        )
    };
    if err.is_err() {
        return false;
    }
    let len = (cb as usize / 2).min(buf.len());
    let val = String::from_utf16_lossy(&buf[..len]);
    let trimmed = val.trim_end_matches('\0').trim();
    if let Some(exe_path) = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()
    } else {
        trimmed.split_whitespace().next()
    } {
        exe_path.to_ascii_lowercase().contains("velum") && std::path::Path::new(exe_path).is_file()
    } else {
        false
    }
}

pub fn set_spotlight_autostart(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut key = HKEY::default();
        let open_res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_READ,
            None,
            &mut key,
            None,
        );
        if open_res.is_err() {
            return Err(format!("Registry access denied ({})", open_res.0));
        }
        let result = if enabled {
            match std::env::current_exe() {
                Ok(exe) => {
                    let val = format!("\"{}\" --spotlight --hidden", exe.to_string_lossy());
                    let wide = to_wide_null(&val);
                    let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                    let res = RegSetValueExW(key, w!("VelumSpotlight"), Some(0), REG_SZ, Some(bytes));
                    if res.is_ok() {
                        Ok(())
                    } else {
                        Err(format!("Failed to enable startup ({})", res.0))
                    }
                }
                Err(e) => Err(format!("Could not locate Velum executable: {e}")),
            }
        } else {
            let res = RegDeleteValueW(key, w!("VelumSpotlight"));
            if res.is_ok() || res.0 == 2 {
                Ok(())
            } else {
                Err(format!("Failed to remove startup entry ({})", res.0))
            }
        };
        let _ = RegCloseKey(key);
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSnap {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Maximize,
    Center,
    Minimize,
}

pub fn foreground_hwnd() -> Option<HWND> {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() { None } else { Some(h) }
    }
}

pub fn snap_foreground_window(hwnd: HWND, snap: WindowSnap) -> bool {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        match snap {
            WindowSnap::Minimize => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                return true;
            }
            WindowSnap::Maximize => {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = SetForegroundWindow(hwnd);
                return true;
            }
            _ => {}
        }
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let rc = mi.rcWork;
        let x0 = rc.left;
        let y0 = rc.top;
        let w = (rc.right - rc.left).max(320);
        let h = (rc.bottom - rc.top).max(240);
        let (tx, ty, tw, th) = match snap {
            WindowSnap::LeftHalf => (x0, y0, w / 2, h),
            WindowSnap::RightHalf => (x0 + w / 2, y0, w - w / 2, h),
            WindowSnap::TopHalf => (x0, y0, w, h / 2),
            WindowSnap::BottomHalf => (x0, y0 + h / 2, w, h - h / 2),
            WindowSnap::Center => {
                let cw = (w * 72 / 100).clamp(640, w);
                let ch = (h * 78 / 100).clamp(480, h);
                (x0 + (w - cw) / 2, y0 + (h - ch) / 2, cw, ch)
            }
            WindowSnap::Maximize | WindowSnap::Minimize => unreachable!(),
        };
        let _ = SetWindowPos(hwnd, None, tx, ty, tw, th, SWP_NOZORDER);
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn send_media_vk(vk: u16) {
    unsafe {
        let k = VIRTUAL_KEY(vk);
        let inputs = [make_key_input(k, false), make_key_input(k, true)];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn paste_to_hwnd(hwnd: Option<HWND>, text: &str) {
    set_clipboard_text(text);
    let Some(target) = hwnd else {
        return;
    };
    let raw = target.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        unsafe {
            let h = HWND(raw as *mut std::ffi::c_void);
            if !IsWindow(Some(h)).as_bool() {
                return;
            }
            if !SetForegroundWindow(h).as_bool() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            if GetForegroundWindow() != h {
                return;
            }
            let inputs = [
                make_key_input(VK_CONTROL, false),
                make_key_input(VK_V, false),
                make_key_input(VK_V, true),
                make_key_input(VK_CONTROL, true),
            ];
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

pub fn run_as_admin(path: &std::path::Path, args: Option<&str>) -> bool {
    let verb = to_wide_null("runas");
    let file = to_wide_null(&path.to_string_lossy());
    let params = args.map(to_wide_null);
    let dir = path
        .parent()
        .filter(|p| p.is_dir())
        .map(|p| to_wide_null(&p.to_string_lossy()));
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpVerb: windows::core::PCWSTR(verb.as_ptr()),
            lpFile: windows::core::PCWSTR(file.as_ptr()),
            lpParameters: params
                .as_ref()
                .map_or(windows::core::PCWSTR::null(), |w| {
                    windows::core::PCWSTR(w.as_ptr())
                }),
            lpDirectory: dir
                .as_ref()
                .map_or(windows::core::PCWSTR::null(), |w| {
                    windows::core::PCWSTR(w.as_ptr())
                }),
            nShow: SW_SHOW.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).is_ok()
    }
}

pub fn set_pending_launch_path(path: Option<PathBuf>) {
    *PENDING_LAUNCH_PATH.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

pub fn take_pending_launch_path() -> Option<PathBuf> {
    PENDING_LAUNCH_PATH.lock().unwrap_or_else(|e| e.into_inner()).take()
}

pub fn set_force_onboarding(flag: bool) {
    FORCE_ONBOARDING.store(flag, std::sync::atomic::Ordering::Relaxed);
}

pub fn take_force_onboarding() -> bool {
    FORCE_ONBOARDING.swap(false, std::sync::atomic::Ordering::Relaxed)
}

pub fn set_new_window_mode(flag: bool) {
    NEW_WINDOW_MODE.store(flag, std::sync::atomic::Ordering::Relaxed);
}

pub fn take_new_window_mode() -> bool {
    NEW_WINDOW_MODE.swap(false, std::sync::atomic::Ordering::Relaxed)
}

fn encode_open_path_copydata(path: &Path) -> Option<Vec<u8>> {
    let s = path.to_str()?;
    if s.is_empty() {
        return None;
    }
    Some(s.as_bytes().to_vec())
}

fn decode_open_path_copydata(dw_data: usize, bytes: &[u8]) -> Option<PathBuf> {
    if dw_data != COPYDATA_VELUM_OPEN_PATH || bytes.is_empty() {
        return None;
    }
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let s = std::str::from_utf8(trimmed).ok()?;
    if s.is_empty() {
        return None;
    }
    Some(PathBuf::from(s))
}

pub fn send_path_to_existing_velum(path: &Path) -> bool {
    let Some(mut payload) = encode_open_path_copydata(path) else {
        return false;
    };
    let Ok(cb_data) = u32::try_from(payload.len()) else {
        return false;
    };
    unsafe {
        let Ok(existing) = FindWindowW(w!("VelumMainWindowClass"), None) else {
            return false;
        };
        if existing.is_invalid() || !IsWindow(Some(existing)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(existing, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_VELUM_OPEN_PATH,
            cbData: cb_data,
            lpData: payload.as_mut_ptr() as *mut std::ffi::c_void,
        };
        let res = SendMessageW(
            existing,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM(&cds as *const COPYDATASTRUCT as isize)),
        );
        res.0 != 0
    }
}

pub fn spawn_new_velum_window(path: Option<&Path>) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--new-window");
    if let Some(p) = path {
        cmd.arg(p);
    }
    cmd.spawn().is_ok()
}

pub fn send_new_window_to_existing_velum(path: Option<&Path>) -> bool {
    let mut payload = path
        .and_then(|p| encode_open_path_copydata(p))
        .unwrap_or_default();
    let Ok(cb_data) = u32::try_from(payload.len()) else {
        return false;
    };
    unsafe {
        let Ok(existing) = FindWindowW(w!("VelumMainWindowClass"), None) else {
            return false;
        };
        if existing.is_invalid() || !IsWindow(Some(existing)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(existing, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let lp = if cb_data > 0 {
            payload.as_mut_ptr() as *mut std::ffi::c_void
        } else {
            std::ptr::null_mut()
        };
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_VELUM_NEW_WINDOW,
            cbData: cb_data,
            lpData: lp,
        };
        let res = SendMessageW(
            existing,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM(&cds as *const COPYDATASTRUCT as isize)),
        );
        res.0 != 0
    }
}

fn format_mci_open_command(path: &Path) -> Result<String, String> {
    let s = path.to_str().ok_or_else(|| "Invalid audio path".to_string())?;
    if s.is_empty() || s.contains('"') || s.chars().any(|c| c.is_control()) {
        return Err("Unsupported characters in audio path".to_string());
    }
    Ok(format!("open \"{s}\" alias velum_prev"))
}

fn mci_exec(cmd: &str) -> Result<(), u32> {
    let wide = to_wide_null(cmd);
    let err = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), None, None) };
    if err == 0 { Ok(()) } else { Err(err) }
}

fn mci_query(cmd: &str) -> Result<String, u32> {
    let wide = to_wide_null(cmd);
    let mut buf = [0u16; 256];
    let err = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), Some(&mut buf), None) };
    if err == 0 {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(String::from_utf16_lossy(&buf[..len]))
    } else {
        Err(err)
    }
}

pub fn audio_preview_play(path: &Path) -> Result<(), String> {
    let open_cmd = format_mci_open_command(path)?;
    audio_preview_stop();
    if let Err(err) = mci_exec(&open_cmd) {
        return Err(format!("Failed to open audio preview ({err})"));
    }
    let _ = mci_exec("set velum_prev time format milliseconds");
    if let Err(err) = mci_exec("play velum_prev") {
        let _ = mci_exec("close velum_prev");
        return Err(format!("Failed to play audio preview ({err})"));
    }
    Ok(())
}

pub fn audio_preview_pause() {
    let _ = mci_exec("pause velum_prev");
}

pub fn audio_preview_resume() {
    let _ = mci_exec("resume velum_prev");
}

pub fn audio_preview_stop() {
    let _ = mci_exec("stop velum_prev");
    let _ = mci_exec("close velum_prev");
}

pub fn audio_preview_status() -> Option<(u64, u64, bool)> {
    let mode = mci_query("status velum_prev mode").ok()?;
    let pos_ms = mci_query("status velum_prev position")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let total_ms = mci_query("status velum_prev length")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let is_playing = mode.trim().eq_ignore_ascii_case("playing");
    Some((pos_ms, total_ms, is_playing))
}

fn decode_dib_bgra(dib_bytes: &[u8], max_dim: u32) -> Option<(Vec<u8>, u32, u32)> {
    let hdr_min = std::mem::size_of::<BITMAPINFOHEADER>();
    if dib_bytes.len() < hdr_min {
        return None;
    }
    let hdr = unsafe { std::ptr::read_unaligned(dib_bytes.as_ptr() as *const BITMAPINFOHEADER) };
    let hdr_size = hdr.biSize as usize;
    if hdr_size < hdr_min || hdr_size > dib_bytes.len() {
        return None;
    }
    if hdr.biPlanes != 1 || hdr.biCompression != BI_RGB.0 {
        return None;
    }
    if hdr.biBitCount != 24 && hdr.biBitCount != 32 {
        return None;
    }
    if hdr.biWidth <= 0 || hdr.biWidth > 16384 {
        return None;
    }
    let src_w = hdr.biWidth as u32;
    let src_h = hdr.biHeight.unsigned_abs();
    if src_h == 0 || src_h > 16384 {
        return None;
    }
    let top_down = hdr.biHeight < 0;
    let palette_entries = if hdr.biClrUsed > 0 && hdr.biClrUsed <= 256 {
        hdr.biClrUsed as usize
    } else {
        0
    };
    let pixel_offset = hdr_size.checked_add(palette_entries.checked_mul(4)?)?;
    let row_bits = (src_w as usize).checked_mul(hdr.biBitCount as usize)?;
    let row_bytes = row_bits.checked_add(31)? / 32 * 4;
    let need_bytes = pixel_offset.checked_add(row_bytes.checked_mul(src_h as usize)?)?;
    if dib_bytes.len() < need_bytes {
        return None;
    }

    let max_dim = max_dim.max(1);
    let (dst_w, dst_h) = if src_w <= max_dim && src_h <= max_dim {
        (src_w, src_h)
    } else {
        let scale = (max_dim as f64 / src_w as f64).min(max_dim as f64 / src_h as f64);
        (
            ((src_w as f64 * scale).round() as u32).clamp(1, max_dim),
            ((src_h as f64 * scale).round() as u32).clamp(1, max_dim),
        )
    };

    let out_len = (dst_w as usize).checked_mul(dst_h as usize)?.checked_mul(4)?;
    let mut out = vec![0u8; out_len];
    let pixels = &dib_bytes[pixel_offset..];
    let is_32 = hdr.biBitCount == 32;
    let mut any_nonzero_alpha = false;

    for dy in 0..dst_h {
        let sy = if dst_h == src_h {
            dy
        } else {
            ((dy as u64 * src_h as u64) / dst_h as u64).min(src_h as u64 - 1) as u32
        };
        let dib_row = if top_down { sy } else { src_h - 1 - sy };
        let row = &pixels[dib_row as usize * row_bytes..];
        let dst_row = &mut out[dy as usize * dst_w as usize * 4..];

        for dx in 0..dst_w {
            let sx = if dst_w == src_w {
                dx
            } else {
                ((dx as u64 * src_w as u64) / dst_w as u64).min(src_w as u64 - 1) as u32
            };
            let d_off = dx as usize * 4;
            if is_32 {
                let s_off = sx as usize * 4;
                let a = row[s_off + 3];
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                dst_row[d_off] = row[s_off];
                dst_row[d_off + 1] = row[s_off + 1];
                dst_row[d_off + 2] = row[s_off + 2];
                dst_row[d_off + 3] = a;
            } else {
                let s_off = sx as usize * 3;
                dst_row[d_off] = row[s_off];
                dst_row[d_off + 1] = row[s_off + 1];
                dst_row[d_off + 2] = row[s_off + 2];
                dst_row[d_off + 3] = 255;
            }
        }
    }

    if is_32 {
        if !any_nonzero_alpha {
            for px in out.chunks_exact_mut(4) {
                px[3] = 255;
            }
        } else {
            for px in out.chunks_exact_mut(4) {
                let a = px[3] as u16;
                if a < 255 {
                    px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
                }
            }
        }
    }

    Some((out, dst_w, dst_h))
}

pub fn get_clipboard_image_rgba(max_dim: u32) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        if OpenClipboard(clipboard_owner()).is_err() {
            return None;
        }
        if IsClipboardFormatAvailable(CF_DIB_U32).is_err() {
            let _ = CloseClipboard();
            return None;
        }
        let mut out = None;
        if let Ok(handle) = GetClipboardData(CF_DIB_U32) {
            let hmem = HGLOBAL(handle.0);
            let byte_sz = GlobalSize(hmem);
            if byte_sz >= std::mem::size_of::<BITMAPINFOHEADER>() && byte_sz <= 128 * 1024 * 1024 {
                let ptr = GlobalLock(hmem) as *const u8;
                if !ptr.is_null() {
                    let slice = std::slice::from_raw_parts(ptr, byte_sz);
                    out = decode_dib_bgra(slice, max_dim);
                    let _ = GlobalUnlock(hmem);
                }
            }
        }
        let _ = CloseClipboard();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copydata_open_path_roundtrip() {
        let p = Path::new(r"C:\Users\velum\Documents\Projects");
        let bytes = encode_open_path_copydata(p).expect("encode path");
        assert_eq!(
            decode_open_path_copydata(COPYDATA_VELUM_OPEN_PATH, &bytes),
            Some(p.to_path_buf())
        );

        let mut nul_terminated = bytes.clone();
        nul_terminated.push(0);
        assert_eq!(
            decode_open_path_copydata(COPYDATA_VELUM_OPEN_PATH, &nul_terminated),
            Some(p.to_path_buf())
        );

        assert_eq!(decode_open_path_copydata(0x1234_5678, &bytes), None);
        assert_eq!(decode_open_path_copydata(COPYDATA_VELUM_OPEN_PATH, &[]), None);
        assert_eq!(decode_open_path_copydata(COPYDATA_VELUM_OPEN_PATH, &[0]), None);
        assert_eq!(decode_open_path_copydata(COPYDATA_VELUM_OPEN_PATH, &[0xFF, 0xFE]), None);
    }

    #[test]
    fn mci_open_command_rejects_quotes_and_control_chars() {
        let ok_cmd = format_mci_open_command(Path::new(r"C:\Music\track 01.mp3"));
        assert_eq!(
            ok_cmd,
            Ok("open \"C:\\Music\\track 01.mp3\" alias velum_prev".to_string())
        );
        assert!(format_mci_open_command(Path::new("bad\"quote.mp3")).is_err());
        assert!(format_mci_open_command(Path::new("bad\nctrl.mp3")).is_err());
        assert!(format_mci_open_command(Path::new("")).is_err());
    }

    #[test]
    fn decode_dib_bgra_24_and_32_bit() {
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let mut dib24 = vec![0u8; hdr_size + 8];
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: 1,
            biHeight: 2,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        unsafe {
            std::ptr::write_unaligned(dib24.as_mut_ptr() as *mut BITMAPINFOHEADER, hdr);
        }
        dib24[hdr_size] = 10;
        dib24[hdr_size + 1] = 20;
        dib24[hdr_size + 2] = 30;
        dib24[hdr_size + 4] = 40;
        dib24[hdr_size + 5] = 50;
        dib24[hdr_size + 6] = 60;

        let (px24, w24, h24) = decode_dib_bgra(&dib24, 64).expect("24-bit dib");
        assert_eq!((w24, h24), (1, 2));
        assert_eq!(px24, vec![40, 50, 60, 255, 10, 20, 30, 255]);

        let mut dib32 = vec![0u8; hdr_size + 8];
        let hdr32 = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: 2,
            biHeight: -1,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        unsafe {
            std::ptr::write_unaligned(dib32.as_mut_ptr() as *mut BITMAPINFOHEADER, hdr32);
        }
        dib32[hdr_size..hdr_size + 8].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        let (px32, w32, h32) = decode_dib_bgra(&dib32, 64).expect("32-bit zero-alpha dib");
        assert_eq!((w32, h32), (2, 1));
        assert_eq!(px32, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }
}
