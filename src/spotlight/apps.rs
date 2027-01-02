use std::collections::HashMap;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItemImageFactory, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEFORADDRESSBAR, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, HICON, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW,
    WM_SETTINGCHANGE,
};
use windows::core::{GUID, Interface, PCWSTR, w};

use super::eval::{ShellCommandSpec, ShellKind, SystemCmdKind};
use crate::fs::IconPayload;
use crate::platform::{
    WindowSnap, send_media_vk, set_clipboard_text, snap_foreground_window, to_wide_null,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const APPS_CACHE_MAGIC: &[u8; 8] = b"VAPP0001";

#[derive(Clone, Debug)]
pub struct ShellRunOutput {
    pub command: String,
    pub shell_label: &'static str,
    pub stdout_stderr: String,
    pub exit_code: i32,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    pub subtitle: String,
    pub aumid: Option<String>,
    pub path: Option<PathBuf>,
}

pub fn stable_icon_key(app: &InstalledApp) -> String {
    if let Some(ref p) = app.path {
        format!("app:{}", p.to_string_lossy().to_ascii_lowercase())
    } else if let Some(ref aumid) = app.aumid {
        format!("app:{}", aumid.trim().to_ascii_lowercase())
    } else {
        format!("app:{}", app.name.to_ascii_lowercase())
    }
}

pub fn load_apps_cache(path: &Path) -> Option<Vec<InstalledApp>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 12 || &bytes[0..8] != APPS_CACHE_MAGIC {
        return None;
    }
    let mut off = 8usize;
    let read_u32 = |buf: &[u8], pos: &mut usize| -> Option<u32> {
        let end = pos.checked_add(4)?;
        let slice = buf.get(*pos..end)?;
        *pos = end;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let read_str = |buf: &[u8], pos: &mut usize| -> Option<String> {
        let len = read_u32(buf, pos)? as usize;
        let end = pos.checked_add(len)?;
        let slice = buf.get(*pos..end)?;
        *pos = end;
        std::str::from_utf8(slice).ok().map(|s| s.to_string())
    };
    let count = (read_u32(&bytes, &mut off)? as usize).min(16_384);
    let mut apps = Vec::with_capacity(count);
    for _ in 0..count {
        let name = read_str(&bytes, &mut off)?;
        let subtitle = read_str(&bytes, &mut off)?;
        let has_aumid = *bytes.get(off)?;
        off += 1;
        let aumid = if has_aumid != 0 {
            Some(read_str(&bytes, &mut off)?)
        } else {
            None
        };
        let has_path = *bytes.get(off)?;
        off += 1;
        let app_path = if has_path != 0 {
            Some(PathBuf::from(read_str(&bytes, &mut off)?))
        } else {
            None
        };
        apps.push(InstalledApp {
            name,
            subtitle,
            aumid,
            path: app_path,
        });
    }
    Some(apps)
}

pub fn save_apps_cache(path: &Path, apps: &[InstalledApp]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = Vec::with_capacity(apps.len() * 96 + 16);
    buf.extend_from_slice(APPS_CACHE_MAGIC);
    let count = apps.len().min(16_384);
    buf.extend_from_slice(&(count as u32).to_le_bytes());
    let write_str = |out: &mut Vec<u8>, s: &str| {
        let b = s.as_bytes();
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    };
    for app in apps.iter().take(count) {
        write_str(&mut buf, &app.name);
        write_str(&mut buf, &app.subtitle);
        if let Some(ref aumid) = app.aumid {
            buf.push(1);
            write_str(&mut buf, aumid);
        } else {
            buf.push(0);
        }
        if let Some(ref p) = app.path {
            buf.push(1);
            write_str(&mut buf, &p.to_string_lossy());
        } else {
            buf.push(0);
        }
    }
    let tmp = path.with_extension("bin.tmp");
    if let Ok(mut f) = std::fs::File::create(&tmp) {
        if f.write_all(&buf).is_ok() {
            let _ = f.flush();
            drop(f);
            if std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::write(path, &buf);
                let _ = std::fs::remove_file(&tmp);
            }
            return;
        }
    }
    let _ = std::fs::write(path, &buf);
}

const FOLDERID_APPS: GUID = GUID::from_u128(0x1e87508d_89c2_42f0_8a7e_645a0f50ca58);

pub fn discover_installed_apps() -> Vec<InstalledApp> {
    discover_installed_apps_streaming(|_| {})
}

pub fn discover_installed_apps_streaming(
    mut on_partial: impl FnMut(Vec<InstalledApp>),
) -> Vec<InstalledApp> {
    let mut apps = Vec::with_capacity(192);
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(192);

    let mut start_dirs: Vec<PathBuf> = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        start_dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        start_dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    for root in start_dirs {
        collect_start_menu_links(&root, 0, &mut seen, &mut apps);
    }

    if !apps.is_empty() {
        let mut early = apps.clone();
        early.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        on_partial(early);
    }

    let _com = crate::fs::init_sta();
    unsafe {
        if let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_APPS, KF_FLAG_DEFAULT, None) {
            if let Ok(enum_items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                let mut batch: [Option<IShellItem>; 32] = std::array::from_fn(|_| None);
                loop {
                    let mut fetched = 0u32;
                    if enum_items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                        break;
                    }
                    for slot in &mut batch[..fetched as usize] {
                        let Some(item) = slot.take() else {
                            continue;
                        };
                        let name = item
                            .GetDisplayName(SIGDN_NORMALDISPLAY)
                            .ok()
                            .and_then(|pw| {
                                let s = pw.to_string().ok();
                                windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const _));
                                s
                            })
                            .unwrap_or_default();
                        let trimmed = name.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let key = trimmed.to_ascii_lowercase();
                        if key.contains("uninstall") || key.starts_with("help ") {
                            continue;
                        }
                        let fs_path = item
                            .GetDisplayName(SIGDN_FILESYSPATH)
                            .ok()
                            .and_then(|pw| {
                                let s = pw.to_string().ok();
                                windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const _));
                                s
                            })
                            .map(PathBuf::from)
                            .filter(|p| p.exists());
                        let aumid = item
                            .GetDisplayName(SIGDN_PARENTRELATIVEFORADDRESSBAR)
                            .ok()
                            .and_then(|pw| {
                                let s = pw.to_string().ok();
                                windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const _));
                                s
                            });
                        if let Some(&existing_idx) = seen.get(&key) {
                            if apps[existing_idx].aumid.is_none() && aumid.is_some() {
                                apps[existing_idx].aumid = aumid;
                            }
                            continue;
                        }
                        if fs_path.is_some() || aumid.is_some() {
                            let subtitle = fs_path
                                .as_ref()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_else(|| "Windows Application".to_string());
                            let idx = apps.len();
                            seen.insert(key, idx);
                            apps.push(InstalledApp {
                                name: trimmed.to_string(),
                                subtitle,
                                aumid,
                                path: fs_path,
                            });
                        }
                    }
                    if (fetched as usize) < batch.len() {
                        break;
                    }
                }
            }
        }
    }

    apps.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    apps
}

fn collect_start_menu_links(
    dir: &Path,
    depth: usize,
    seen: &mut HashMap<String, usize>,
    out: &mut Vec<InstalledApp>,
) {
    if depth > 4 || !dir.is_dir() {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            collect_start_menu_links(&p, depth + 1, seen, out);
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "lnk" | "appref-ms" | "url") {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let key = stem.trim().to_ascii_lowercase();
        if key.is_empty() || key.contains("uninstall") || key.contains("readme") {
            continue;
        }
        if !seen.contains_key(&key) {
            let idx = out.len();
            seen.insert(key, idx);
            out.push(InstalledApp {
                name: stem.trim().to_string(),
                subtitle: p.to_string_lossy().to_string(),
                aumid: None,
                path: Some(p),
            });
        }
    }
}

pub fn normalize_icon_payload_to_bgra(payload: IconPayload, max_dim: u32) -> Option<IconPayload> {
    match payload {
        IconPayload::Bgra { .. } => Some(payload),
        IconPayload::Bitmap(raw) => {
            let h = HBITMAP(raw as *mut _);
            let dec = crate::gfx::decode_hbitmap_to_bgra(h);
            unsafe {
                let _ = DeleteObject(h.into());
            }
            dec.map(|(width, height, pixels)| IconPayload::Bgra {
                width,
                height,
                pixels: Arc::from(pixels),
            })
        }
        IconPayload::Icon(raw) => {
            let h = HICON(raw as *mut _);
            let dec = crate::gfx::decode_hicon_to_bgra(h);
            unsafe {
                let _ = DestroyIcon(h);
            }
            dec.map(|(width, height, pixels)| IconPayload::Bgra {
                width,
                height,
                pixels: Arc::from(pixels),
            })
        }
        IconPayload::File(path) => {
            crate::gfx::decode_file_to_bgra(&path, max_dim).map(|(width, height, pixels)| {
                IconPayload::Bgra {
                    width,
                    height,
                    pixels: Arc::from(pixels),
                }
            })
        }
    }
}

pub fn extract_app_icon_payload(app: &InstalledApp, size_px: i32) -> Option<IconPayload> {
    let sz = size_px.clamp(32, 96);
    if let Some(ref p) = app.path {
        if let Some(payload) = crate::fs::extract_path_icon_payload(p, sz, false) {
            if let Some(bgra) = normalize_icon_payload_to_bgra(payload, sz as u32) {
                return Some(bgra);
            }
        }
    }

    let target_str = if let Some(ref p) = app.path {
        p.to_string_lossy().to_string()
    } else if let Some(ref aumid) = app.aumid {
        format!("shell:AppsFolder\\{aumid}")
    } else {
        return None;
    };
    let wide = to_wide_null(&target_str);
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let factory: IShellItemImageFactory = Interface::cast(&item).ok()?;
        let flags = if app.path.is_some() {
            SIIGBF_ICONONLY
        } else {
            SIIGBF_RESIZETOFIT | SIIGBF_ICONONLY
        };
        let hbmp: HBITMAP = factory
            .GetImage(
                windows::Win32::Foundation::SIZE { cx: sz, cy: sz },
                flags,
            )
            .ok()?;
        let dec = crate::gfx::decode_hbitmap_to_bgra(hbmp);
        let _ = DeleteObject(hbmp.into());
        dec.map(|(width, height, pixels)| IconPayload::Bgra {
            width,
            height,
            pixels: Arc::from(pixels),
        })
    }
}

pub fn launch_installed_app(app: &InstalledApp) {
    if let Some(ref p) = app.path {
        let _ = crate::fs::ops::open_item(p);
    } else if let Some(ref aumid) = app.aumid {
        let arg = to_wide_null(&format!("shell:AppsFolder\\{aumid}"));
        unsafe {
            let _ = ShellExecuteW(
                None,
                w!("open"),
                w!("explorer.exe"),
                PCWSTR(arg.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
        }
    }
}

pub fn open_url_in_browser(url: &str) {
    let w_url = to_wide_null(url);
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), PCWSTR(w_url.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

pub fn launch_velum_at(path: Option<&Path>) {
    if let Some(p) = path {
        if crate::platform::send_path_to_existing_velum(p) {
            return;
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    if let Some(p) = path {
        cmd.arg(p);
    }
    let _ = cmd.spawn();
}

pub fn primary_local_ipv4() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    Some(ip.to_string())
}

pub fn execute_system_command(kind: SystemCmdKind, hwnd: HWND, prev_hwnd: Option<HWND>) -> Option<String> {
    let shell_open = |target: &str| {
        let wt = to_wide_null(target);
        unsafe {
            let _ = ShellExecuteW(None, w!("open"), PCWSTR(wt.as_ptr()), None, None, SW_SHOWNORMAL);
        }
    };
    match kind {
        SystemCmdKind::OpenVelum => {
            launch_velum_at(None);
            None
        }
        SystemCmdKind::OpenTerminal => {
            let places = crate::fs::discover_places();
            crate::fs::ops::open_terminal_at(&places.home);
            None
        }
        SystemCmdKind::Screenshot => {
            shell_open("ms-screenclip:");
            None
        }
        SystemCmdKind::LockScreen => {
            let _ = Command::new("rundll32.exe")
                .arg("user32.dll,LockWorkStation")
                .spawn();
            None
        }
        SystemCmdKind::SleepPc => {
            std::thread::spawn(|| unsafe {
                if let Ok(lib) = windows::Win32::System::LibraryLoader::LoadLibraryW(w!("powrprof.dll")) {
                    if let Some(pfn) = windows::Win32::System::LibraryLoader::GetProcAddress(
                        lib,
                        windows::core::s!("SetSuspendState"),
                    ) {
                        let func: extern "system" fn(u8, u8, u8) -> u8 = std::mem::transmute(pfn);
                        func(0, 1, 0);
                    }
                    let _ = windows::Win32::Foundation::FreeLibrary(lib);
                }
            });
            None
        }
        SystemCmdKind::EmptyRecycleBin => {
            let _ = crate::fs::ops::empty_recycle_bin(hwnd);
            Some("Recycle Bin emptied".into())
        }
        SystemCmdKind::OpenRecycleBin => {
            shell_open("shell:RecycleBinFolder");
            None
        }
        SystemCmdKind::OpenDownloads => {
            let places = crate::fs::discover_places();
            launch_velum_at(Some(&places.downloads));
            None
        }
        SystemCmdKind::OpenDesktop => {
            let places = crate::fs::discover_places();
            launch_velum_at(Some(&places.desktop));
            None
        }
        SystemCmdKind::OpenDocuments => {
            let places = crate::fs::discover_places();
            launch_velum_at(Some(&places.documents));
            None
        }
        SystemCmdKind::Settings => {
            shell_open("ms-settings:");
            None
        }
        SystemCmdKind::DisplaySettings => {
            shell_open("ms-settings:display");
            None
        }
        SystemCmdKind::SoundSettings => {
            shell_open("ms-settings:sound");
            None
        }
        SystemCmdKind::NetworkSettings => {
            shell_open("ms-settings:network");
            None
        }
        SystemCmdKind::BluetoothSettings => {
            shell_open("ms-settings:bluetooth");
            None
        }
        SystemCmdKind::TaskManager => {
            shell_open("taskmgr.exe");
            None
        }
        SystemCmdKind::DeviceManager => {
            shell_open("devmgmt.msc");
            None
        }
        SystemCmdKind::ControlPanel => {
            shell_open("control.exe");
            None
        }
        SystemCmdKind::ToggleWindowsTheme => {
            toggle_windows_personalize_theme();
            None
        }
        SystemCmdKind::ClearClipboard => {
            set_clipboard_text("");
            Some("Clipboard cleared".into())
        }
        SystemCmdKind::CopyLocalIp => {
            if let Some(ip) = primary_local_ipv4() {
                set_clipboard_text(&ip);
                Some(format!("Copied {ip}"))
            } else {
                Some("No network address found".into())
            }
        }
        SystemCmdKind::NewGuid => {
            let g = super::eval::new_uuid_v4();
            set_clipboard_text(&g);
            Some(format!("Copied {g}"))
        }
        SystemCmdKind::OpenPowerShell => {
            let places = crate::fs::discover_places();
            let _ = Command::new("wt.exe")
                .args(["-d", &places.home.to_string_lossy(), "powershell.exe", "-NoExit"])
                .spawn()
                .or_else(|_| {
                    Command::new("powershell.exe")
                        .arg("-NoExit")
                        .current_dir(&places.home)
                        .spawn()
                });
            None
        }
        SystemCmdKind::FlushDns => {
            std::thread::spawn(|| {
                let _ = Command::new("ipconfig.exe")
                    .arg("/flushdns")
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            });
            Some("Flushing DNS cache...".into())
        }
        SystemCmdKind::PublicIp => {
            std::thread::spawn(|| {
                if let Ok(o) = Command::new("curl.exe")
                    .args(["-fsS", "--max-time", "3", "https://api.ipify.org"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                {
                    if o.status.success() {
                        let ip = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if !ip.is_empty() && ip.len() <= 48 {
                            set_clipboard_text(&ip);
                        }
                    }
                }
            });
            None
        }
        SystemCmdKind::EnvVars => {
            let _ = Command::new("rundll32.exe")
                .arg("sysdm.cpl,EditEnvironmentVariables")
                .spawn();
            None
        }
        SystemCmdKind::HostsFile => {
            let hosts = windows_root_dir().join(r"System32\drivers\etc\hosts");
            if hosts.exists() {
                let _ = crate::fs::ops::open_item(&hosts);
            }
            None
        }
        SystemCmdKind::SnapLeft => {
            if let Some(target) = prev_hwnd {
                snap_foreground_window(target, WindowSnap::LeftHalf);
            }
            None
        }
        SystemCmdKind::SnapRight => {
            if let Some(target) = prev_hwnd {
                snap_foreground_window(target, WindowSnap::RightHalf);
            }
            None
        }
        SystemCmdKind::SnapMaximize => {
            if let Some(target) = prev_hwnd {
                snap_foreground_window(target, WindowSnap::Maximize);
            }
            None
        }
        SystemCmdKind::SnapCenter => {
            if let Some(target) = prev_hwnd {
                snap_foreground_window(target, WindowSnap::Center);
            }
            None
        }
        SystemCmdKind::SnapMinimize => {
            if let Some(target) = prev_hwnd {
                snap_foreground_window(target, WindowSnap::Minimize);
            }
            None
        }
        SystemCmdKind::VolumeMute => {
            send_media_vk(0xAD);
            Some("Toggled audio mute".into())
        }
        SystemCmdKind::MediaPlayPause => {
            send_media_vk(0xB3);
            None
        }
        SystemCmdKind::MediaNext => {
            send_media_vk(0xB0);
            None
        }
        SystemCmdKind::RestartExplorer => {
            let _ = Command::new("cmd.exe")
                .args(["/C", "taskkill /f /im explorer.exe & start explorer.exe"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Some("Restarting Windows Explorer...".into())
        }
        SystemCmdKind::QuitSpotlight => {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(hwnd),
                    windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            None
        }
    }
}

fn windows_root_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn decode_console_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    unsafe {
        use windows::Win32::Globalization::{CP_OEMCP, MB_PRECOMPOSED, MultiByteToWideChar};
        let len = MultiByteToWideChar(CP_OEMCP, MB_PRECOMPOSED, bytes, None);
        if len > 0 {
            let mut wide = vec![0u16; len as usize];
            let written = MultiByteToWideChar(CP_OEMCP, MB_PRECOMPOSED, bytes, Some(&mut wide));
            if written > 0 {
                return String::from_utf16_lossy(&wide[..written as usize]);
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn run_shell_command_captured(spec: &ShellCommandSpec, cwd: &Path) -> ShellRunOutput {
    let start = Instant::now();
    let use_ps = matches!(spec.shell, ShellKind::PowerShell);
    let mut cmd = if use_ps {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", &spec.command]);
        c
    } else {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", &spec.command]);
        c
    };
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    cmd.creation_flags(CREATE_NO_WINDOW);

    let (stdout_stderr, exit_code) = match cmd.output() {
        Ok(out) => {
            let mut combined = String::new();
            let s_out = decode_console_bytes(&out.stdout);
            let s_err = decode_console_bytes(&out.stderr);
            combined.push_str(&s_out);
            if !s_err.trim().is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&s_err);
            }
            let normalized = combined.replace("\r\n", "\n");
            let truncated = if normalized.len() > 65_536 {
                let mut end = 65_536;
                while !normalized.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}\n\n[Output truncated at 64 KB]", &normalized[..end])
            } else if normalized.trim().is_empty() {
                "(Command produced no output)".to_string()
            } else {
                normalized
            };
            (truncated, out.status.code().unwrap_or(0))
        }
        Err(e) => (format!("Failed to execute command: {e}"), -1),
    };

    ShellRunOutput {
        command: spec.command.clone(),
        shell_label: if use_ps { "PowerShell" } else { "CMD" },
        stdout_stderr,
        exit_code,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

pub fn launch_in_windows_terminal(spec: &ShellCommandSpec, cwd: &Path, as_admin: bool) {
    let dir = if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        crate::fs::discover_places().home
    };
    let dir_str = dir.to_string_lossy().into_owned();
    let use_ps = matches!(spec.shell, ShellKind::PowerShell);
    if as_admin {
        let exe = if use_ps {
            Path::new("powershell.exe")
        } else {
            Path::new("cmd.exe")
        };
        let args = if use_ps {
            let escaped = spec.command.replace('"', "\\\"");
            format!("-NoExit -Command \"Set-Location '{}'; {}\"", dir_str.replace('\'', "''"), escaped)
        } else {
            format!("/k pushd \"{}\" && {}", dir_str, spec.command)
        };
        let _ = crate::platform::run_as_admin(exe, Some(&args));
        return;
    }

    let launched = if use_ps {
        Command::new("wt.exe")
            .args(["-d", &dir_str, "powershell.exe", "-NoExit", "-Command", &spec.command])
            .spawn()
    } else {
        Command::new("wt.exe")
            .args(["-d", &dir_str, "cmd.exe", "/k", &spec.command])
            .spawn()
    };

    if launched.is_err() {
        if use_ps {
            let _ = Command::new("powershell.exe")
                .args(["-NoExit", "-Command", &spec.command])
                .current_dir(&dir)
                .spawn();
        } else {
            let _ = Command::new("cmd.exe")
                .args(["/k", &spec.command])
                .current_dir(&dir)
                .spawn();
        }
    }
}

fn toggle_windows_personalize_theme() {
    unsafe {
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let mut cur_val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut cur_val as *mut u32 as *mut _),
            Some(&mut size),
        );
        let next_val: u32 = if cur_val == 0 { 1 } else { 0 };
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ | KEY_WRITE, &mut hkey).is_ok() {
            let bytes = next_val.to_le_bytes();
            let _ = RegSetValueExW(hkey, w!("AppsUseLightTheme"), Some(0), REG_DWORD, Some(&bytes));
            let _ = RegSetValueExW(hkey, w!("SystemUsesLightTheme"), Some(0), REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(hkey);
        }
        let param = to_wide_null("ImmersiveColorSet");
        let mut res = 0usize;
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            250,
            Some(&mut res),
        );
    }
    let _ = HANDLE::default();
}
