use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, IShellItem, IShellLinkW, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHChangeNotify, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
    ShellLink,
};
use windows::core::{Interface, PCWSTR, w};

use crate::platform::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const OVERLAY_MAGIC: &[u8; 8] = b"VLMPACK1";
const OVERLAY_TRAILER_LEN: u64 = 20;
const MAX_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;
const WIN_E_CLSID_SUBKEY: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";
const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Velum";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Clone, Debug)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub create_desktop_shortcut: bool,
    pub create_start_menu_shortcut: bool,
    pub replace_win_e: bool,
    pub enable_spotlight_autostart: bool,
    pub launch_after: bool,
    pub payload_override: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct InstallProgress {
    pub fraction: f32,
    pub stage: String,
}

#[derive(Clone, Debug)]
pub struct UninstallOptions {
    pub install_dir: PathBuf,
    pub remove_user_data: bool,
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn init_sta() -> ComGuard {
    unsafe { ComGuard(CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok()) }
}

const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = build_crc32_table();

fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = CRC32_TABLE[((crc ^ (b as u32)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn normalize_path_cmp(p: &Path) -> String {
    let raw = p.to_string_lossy().replace('/', "\\");
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.trim_end_matches('\\').to_ascii_lowercase()
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    normalize_path_cmp(a) == normalize_path_cmp(b)
}

fn strip_verbatim_prefix(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn unique_temp_path(prefix: &str, ext: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    if ext.is_empty() {
        std::env::temp_dir().join(format!("{prefix}_{pid}_{nanos}"))
    } else {
        std::env::temp_dir().join(format!("{prefix}_{pid}_{nanos}.{ext}"))
    }
}

pub fn default_install_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        return PathBuf::from(local).join("Programs").join("Velum");
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()) {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("Velum");
    }
    PathBuf::from(r"C:\Program Files\Velum")
}

fn read_overlay_info(file: &mut File) -> Option<(u64, u64, u32)> {
    let len = file.metadata().ok()?.len();
    if len < OVERLAY_TRAILER_LEN {
        return None;
    }
    file.seek(SeekFrom::End(-(OVERLAY_TRAILER_LEN as i64))).ok()?;
    let mut trailer = [0u8; 20];
    file.read_exact(&mut trailer).ok()?;
    if &trailer[12..20] != OVERLAY_MAGIC {
        return None;
    }
    let zip_len = u64::from_le_bytes(trailer[0..8].try_into().ok()?);
    let crc32 = u32::from_le_bytes(trailer[8..12].try_into().ok()?);
    if zip_len == 0 || zip_len > len - OVERLAY_TRAILER_LEN {
        return None;
    }
    let payload_offset = len - OVERLAY_TRAILER_LEN - zip_len;
    Some((payload_offset, zip_len, crc32))
}

pub fn has_embedded_payload(exe: &Path) -> bool {
    let Ok(mut file) = File::open(exe) else {
        return false;
    };
    read_overlay_info(&mut file).is_some()
}

pub fn strip_overlay_copy(src_exe: &Path, dst_exe: &Path) -> Result<u64, String> {
    if paths_equal(src_exe, dst_exe) {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(src_exe)
            .map_err(|e| format!("Failed to open {}: {e}", src_exe.display()))?;
        let base_len = if let Some((offset, _, _)) = read_overlay_info(&mut file) {
            file.set_len(offset)
                .map_err(|e| format!("Failed to truncate {}: {e}", dst_exe.display()))?;
            offset
        } else {
            file.metadata()
                .map_err(|e| format!("Failed to stat {}: {e}", src_exe.display()))?
                .len()
        };
        return Ok(base_len);
    }

    let mut src = File::open(src_exe)
        .map_err(|e| format!("Failed to open {}: {e}", src_exe.display()))?;
    let base_len = if let Some((offset, _, _)) = read_overlay_info(&mut src) {
        offset
    } else {
        src.metadata()
            .map_err(|e| format!("Failed to stat {}: {e}", src_exe.display()))?
            .len()
    };
    src.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Failed to seek {}: {e}", src_exe.display()))?;

    if let Some(parent) = dst_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let dst = File::create(dst_exe)
        .map_err(|e| format!("Failed to create {}: {e}", dst_exe.display()))?;
    let mut writer = BufWriter::with_capacity(256 * 1024, dst);
    let mut limited = src.take(base_len);
    let copied = std::io::copy(&mut limited, &mut writer)
        .map_err(|e| format!("Failed to copy binary: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush {}: {e}", dst_exe.display()))?;
    Ok(copied)
}

fn build_stored_zip(entry_name: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
    let name_bytes = entry_name.as_bytes();
    let name_len = u16::try_from(name_bytes.len())
        .map_err(|_| "ZIP entry name too long".to_string())?;
    let size = u32::try_from(payload.len())
        .map_err(|_| "Payload exceeds 4 GiB ZIP limit".to_string())?;
    let crc = crc32_bytes(payload);
    let dos_time: u16 = 0;
    let dos_date: u16 = 0x5421;

    let total_cap = 30 + name_bytes.len() + payload.len() + 46 + name_bytes.len() + 22;
    let mut zip = Vec::with_capacity(total_cap);

    zip.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
    zip.extend_from_slice(&20u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&dos_time.to_le_bytes());
    zip.extend_from_slice(&dos_date.to_le_bytes());
    zip.extend_from_slice(&crc.to_le_bytes());
    zip.extend_from_slice(&size.to_le_bytes());
    zip.extend_from_slice(&size.to_le_bytes());
    zip.extend_from_slice(&name_len.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(name_bytes);
    zip.extend_from_slice(payload);

    let cd_offset = u32::try_from(zip.len())
        .map_err(|_| "Central directory offset exceeds 4 GiB".to_string())?;

    zip.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
    zip.extend_from_slice(&20u16.to_le_bytes());
    zip.extend_from_slice(&20u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&dos_time.to_le_bytes());
    zip.extend_from_slice(&dos_date.to_le_bytes());
    zip.extend_from_slice(&crc.to_le_bytes());
    zip.extend_from_slice(&size.to_le_bytes());
    zip.extend_from_slice(&size.to_le_bytes());
    zip.extend_from_slice(&name_len.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u32.to_le_bytes());
    zip.extend_from_slice(&0u32.to_le_bytes());
    zip.extend_from_slice(name_bytes);

    let cd_size = (zip.len() as u32) - cd_offset;

    zip.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&1u16.to_le_bytes());
    zip.extend_from_slice(&1u16.to_le_bytes());
    zip.extend_from_slice(&cd_size.to_le_bytes());
    zip.extend_from_slice(&cd_offset.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());

    Ok(zip)
}

fn create_payload_zip_bytes(velum_exe: &Path) -> Result<Vec<u8>, String> {
    let tmp_dir = unique_temp_path("velum_pack", "");
    let tmp_zip = tmp_dir.with_extension("zip");

    let tar_result = (|| -> Option<Vec<u8>> {
        let is_velum_name = velum_exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("velum.exe"));

        let (parent_dir, file_name) = if is_velum_name {
            let parent = velum_exe.parent()?;
            (parent.to_path_buf(), "velum.exe".to_string())
        } else {
            std::fs::create_dir_all(&tmp_dir).ok()?;
            let staged = tmp_dir.join("velum.exe");
            std::fs::copy(velum_exe, &staged).ok()?;
            (tmp_dir.clone(), "velum.exe".to_string())
        };

        let mut cmd = Command::new("tar.exe");
        cmd.arg("-a")
            .arg("-c")
            .arg("-f")
            .arg(&tmp_zip)
            .arg("-C")
            .arg(&parent_dir)
            .arg(&file_name)
            .creation_flags(CREATE_NO_WINDOW);
        let status = cmd.status().ok()?;
        if !status.success() {
            return None;
        }
        let bytes = std::fs::read(&tmp_zip).ok()?;
        if bytes.len() >= 22 && bytes[0..2] == [0x50, 0x4B] {
            Some(bytes)
        } else {
            None
        }
    })();

    let _ = std::fs::remove_file(&tmp_zip);
    let _ = std::fs::remove_dir_all(&tmp_dir);

    if let Some(zip_bytes) = tar_result {
        return Ok(zip_bytes);
    }

    let raw = std::fs::read(velum_exe)
        .map_err(|e| format!("Failed to read {}: {e}", velum_exe.display()))?;
    build_stored_zip("velum.exe", &raw)
}

pub fn pack_installer_overlay(
    setup_exe: &Path,
    velum_exe: &Path,
    out_exe: &Path,
) -> Result<u64, String> {
    if !setup_exe.is_file() {
        return Err(format!("Setup executable not found: {}", setup_exe.display()));
    }
    if !velum_exe.is_file() {
        return Err(format!("Velum executable not found: {}", velum_exe.display()));
    }

    let zip_bytes = create_payload_zip_bytes(velum_exe)?;
    let zip_len = zip_bytes.len() as u64;
    let zip_crc = crc32_bytes(&zip_bytes);

    let same_target = paths_equal(setup_exe, out_exe);
    let write_target = if same_target {
        unique_temp_path("velum_out", "exe")
    } else {
        out_exe.to_path_buf()
    };

    let base_len = strip_overlay_copy(setup_exe, &write_target)?;
    let mut file = OpenOptions::new()
        .append(true)
        .open(&write_target)
        .map_err(|e| format!("Failed to open {}: {e}", write_target.display()))?;
    file.write_all(&zip_bytes)
        .map_err(|e| format!("Failed to write overlay zip: {e}"))?;
    file.write_all(&zip_len.to_le_bytes())
        .map_err(|e| format!("Failed to write overlay length: {e}"))?;
    file.write_all(&zip_crc.to_le_bytes())
        .map_err(|e| format!("Failed to write overlay crc32: {e}"))?;
    file.write_all(OVERLAY_MAGIC)
        .map_err(|e| format!("Failed to write overlay magic: {e}"))?;
    file.flush()
        .map_err(|e| format!("Failed to flush {}: {e}", write_target.display()))?;
    drop(file);

    if same_target {
        std::fs::rename(&write_target, out_exe).map_err(|e| {
            let _ = std::fs::remove_file(&write_target);
            format!("Failed to finalize {}: {e}", out_exe.display())
        })?;
    }

    Ok(base_len + zip_len + OVERLAY_TRAILER_LEN)
}

fn extract_payload_from_exe(exe: &Path, dest_velum_exe: &Path) -> Result<(), String> {
    let mut file = File::open(exe)
        .map_err(|e| format!("Failed to open {}: {e}", exe.display()))?;
    let (offset, zip_len, expected_crc) = read_overlay_info(&mut file)
        .ok_or_else(|| "No embedded VLMPACK1 payload found".to_string())?;
    if zip_len > MAX_PAYLOAD_BYTES as u64 {
        return Err("Embedded payload exceeds maximum supported size".to_string());
    }

    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Failed to seek embedded payload: {e}"))?;
    let mut zip_bytes = vec![0u8; zip_len as usize];
    file.read_exact(&mut zip_bytes)
        .map_err(|e| format!("Failed to read embedded payload: {e}"))?;

    let actual_crc = crc32_bytes(&zip_bytes);
    if actual_crc != expected_crc {
        return Err(format!(
            "Embedded payload CRC-32 mismatch (expected {expected_crc:#010x}, got {actual_crc:#010x})"
        ));
    }

    let tmp_zip = unique_temp_path("velum_extract", "zip");
    std::fs::write(&tmp_zip, &zip_bytes)
        .map_err(|e| format!("Failed to stage temporary archive: {e}"))?;

    let extracted = crate::fs::inflate::read_zip_entry_bytes(&tmp_zip, "velum.exe", MAX_PAYLOAD_BYTES)
        .or_else(|| {
            crate::fs::inflate::read_zip_entry_bytes(&tmp_zip, "./velum.exe", MAX_PAYLOAD_BYTES)
        });
    let _ = std::fs::remove_file(&tmp_zip);

    let data = extracted
        .ok_or_else(|| "Failed to extract velum.exe from embedded payload archive".to_string())?;

    if let Some(parent) = dest_velum_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    std::fs::write(dest_velum_exe, &data)
        .map_err(|e| format!("Failed to write {}: {e}", dest_velum_exe.display()))?;
    Ok(())
}

fn stop_running_velum() {
    let mut cmd = Command::new("taskkill.exe");
    cmd.args(["/F", "/IM", "velum.exe"]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(output) = cmd.output() {
        if output.status.success() {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
    }
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|s| !s.is_empty())
        .map(|appdata| {
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Velum.lnk")
        })
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|s| !s.is_empty())
        .map(|profile| PathBuf::from(profile).join("Desktop").join("Velum.lnk"))
}

fn known_desktop_shortcut_path() -> Option<PathBuf> {
    let _com = init_sta();
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.as_ptr() as *const _));
        s.map(|p| PathBuf::from(p).join("Velum.lnk"))
    }
}

fn create_shortcut_at(lnk_path: &Path, target_exe: &Path) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create shortcut directory: {e}"))?;
    }
    let _com = init_sta();
    let target_w = to_wide_null(&target_exe.to_string_lossy());
    let work_dir_w = target_exe
        .parent()
        .map(|p| to_wide_null(&p.to_string_lossy()))
        .unwrap_or_else(|| vec![0]);
    let desc_w = to_wide_null("Velum - Native Windows File Manager");
    let lnk_w = to_wide_null(&lnk_path.to_string_lossy());

    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)
            .map_err(|e| format!("Failed to create shell link: {}", e.message()))?;
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| format!("Failed to set shortcut path: {}", e.message()))?;
        if work_dir_w.len() > 1 {
            let _ = link.SetWorkingDirectory(PCWSTR(work_dir_w.as_ptr()));
        }
        let _ = link.SetDescription(PCWSTR(desc_w.as_ptr()));
        let _ = link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0);
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| format!("Failed to query IPersistFile: {}", e.message()))?;
        persist
            .Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| format!("Failed to save shortcut {}: {}", lnk_path.display(), e.message()))?;
    }
    Ok(())
}

unsafe fn set_reg_sz(hkey: HKEY, name: PCWSTR, value: &str) -> Result<(), String> {
    let wide = to_wide_null(value);
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    let res = unsafe { RegSetValueExW(hkey, name, None, REG_SZ, Some(bytes)) };
    if res == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Registry string write failed ({})", res.0))
    }
}

unsafe fn set_reg_dword(hkey: HKEY, name: PCWSTR, value: u32) -> Result<(), String> {
    let bytes = value.to_le_bytes();
    let res = unsafe { RegSetValueExW(hkey, name, None, REG_DWORD, Some(&bytes)) };
    if res == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Registry dword write failed ({})", res.0))
    }
}

fn create_hkcu_key(subkey: &str) -> Result<HKEY, String> {
    let subkey_w = to_wide_null(subkey);
    let mut hkey = HKEY::default();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if res == ERROR_SUCCESS {
        Ok(hkey)
    } else {
        Err(format!("Registry open failed for {subkey} ({})", res.0))
    }
}

fn register_uninstall_entry(
    install_dir: &Path,
    velum_exe: &Path,
    uninstall_exe: &Path,
) -> Result<(), String> {
    let hkey = create_hkcu_key(UNINSTALL_SUBKEY)?;
    let velum_s = strip_verbatim_prefix(velum_exe);
    let uninstall_s = strip_verbatim_prefix(uninstall_exe);
    let install_s = strip_verbatim_prefix(install_dir);

    let velum_bytes = std::fs::metadata(velum_exe).map(|m| m.len()).unwrap_or(0);
    let uninst_bytes = std::fs::metadata(uninstall_exe).map(|m| m.len()).unwrap_or(0);
    let total_kb = (velum_bytes.saturating_add(uninst_bytes)).div_ceil(1024).max(1);
    let est_size = u32::try_from(total_kb).unwrap_or(u32::MAX);

    let write_res = unsafe {
        let r1 = set_reg_sz(hkey, w!("DisplayName"), "Velum");
        let r2 = set_reg_sz(hkey, w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
        let r3 = set_reg_sz(hkey, w!("Publisher"), "Velum");
        let r4 = set_reg_sz(hkey, w!("InstallLocation"), &install_s);
        let r5 = set_reg_sz(hkey, w!("DisplayIcon"), &format!("{velum_s},0"));
        let r6 = set_reg_sz(
            hkey,
            w!("UninstallString"),
            &format!("\"{uninstall_s}\" --uninstall"),
        );
        let r7 = set_reg_sz(
            hkey,
            w!("QuietUninstallString"),
            &format!("\"{uninstall_s}\" --uninstall --silent"),
        );
        let r8 = set_reg_dword(hkey, w!("NoModify"), 1);
        let r9 = set_reg_dword(hkey, w!("NoRepair"), 1);
        let r10 = set_reg_dword(hkey, w!("EstimatedSize"), est_size);
        let _ = RegCloseKey(hkey);
        r1.and(r2)
            .and(r3)
            .and(r4)
            .and(r5)
            .and(r6)
            .and(r7)
            .and(r8)
            .and(r9)
            .and(r10)
    };
    write_res
}

fn register_win_e_integration(velum_exe: &Path) -> Result<(), String> {
    let velum_s = strip_verbatim_prefix(velum_exe);
    let cmd = format!("\"{velum_s}\"");
    for verb in ["opennewwindow", "open"] {
        let subkey = format!(r"{WIN_E_CLSID_SUBKEY}\shell\{verb}\command");
        let hkey = create_hkcu_key(&subkey)?;
        let res = unsafe {
            let r1 = set_reg_sz(hkey, PCWSTR::null(), &cmd);
            let r2 = set_reg_sz(hkey, w!("DelegateExecute"), "");
            let _ = RegCloseKey(hkey);
            r1.and(r2)
        };
        res?;
    }
    Ok(())
}

fn register_spotlight_autostart(velum_exe: &Path) -> Result<(), String> {
    let hkey = create_hkcu_key(RUN_SUBKEY)?;
    let velum_s = strip_verbatim_prefix(velum_exe);
    let val = format!("\"{velum_s}\" --spotlight --hidden");
    let res = unsafe {
        let r = set_reg_sz(hkey, w!("VelumSpotlight"), &val);
        let _ = RegCloseKey(hkey);
        r
    };
    res
}

fn delete_hkcu_tree(subkey: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(subkey);
    let res = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(subkey_w.as_ptr())) };
    if res == ERROR_SUCCESS || res == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Failed to delete registry key {subkey} ({})", res.0))
    }
}

fn delete_hkcu_run_value(name: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let name_w = to_wide_null(name);
    let mut hkey = HKEY::default();
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_WRITE,
            &mut hkey,
        )
    };
    if open_res == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if open_res != ERROR_SUCCESS {
        return Err(format!("Failed to open Run registry key ({})", open_res.0));
    }
    let del_res = unsafe {
        let r = RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr()));
        let _ = RegCloseKey(hkey);
        r
    };
    if del_res == ERROR_SUCCESS || del_res == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Failed to remove Run value {name} ({})", del_res.0))
    }
}

pub fn install_files_step(
    install_dir: &Path,
    payload_override: Option<&Path>,
    on_progress: &mut dyn FnMut(InstallProgress),
) -> Result<(PathBuf, PathBuf), String> {
    on_progress(InstallProgress {
        fraction: 0.15,
        stage: "Stopping running Velum instances...".to_string(),
    });
    stop_running_velum();

    on_progress(InstallProgress {
        fraction: 0.35,
        stage: "Preparing installation folder...".to_string(),
    });
    if install_dir.as_os_str().is_empty() {
        return Err("Installation folder cannot be empty".to_string());
    }
    std::fs::create_dir_all(install_dir)
        .map_err(|e| format!("Failed to create installation folder: {e}"))?;

    on_progress(InstallProgress {
        fraction: 0.65,
        stage: "Installing Velum files...".to_string(),
    });
    let installed_velum_exe = install_dir.join("velum.exe");
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate current executable: {e}"))?;

    if let Some(override_path) = payload_override {
        if !override_path.is_file() {
            return Err(format!(
                "Payload override not found: {}",
                override_path.display()
            ));
        }
        if !paths_equal(override_path, &installed_velum_exe) {
            std::fs::copy(override_path, &installed_velum_exe)
                .map_err(|e| format!("Failed to copy Velum payload: {e}"))?;
        }
    } else if has_embedded_payload(&current_exe) {
        extract_payload_from_exe(&current_exe, &installed_velum_exe)?;
    } else {
        let sibling = current_exe.with_file_name("velum.exe");
        if !sibling.is_file() {
            return Err(format!(
                "No embedded payload found and sibling velum.exe missing at {}",
                sibling.display()
            ));
        }
        if !paths_equal(&sibling, &installed_velum_exe) {
            std::fs::copy(&sibling, &installed_velum_exe)
                .map_err(|e| format!("Failed to copy velum.exe: {e}"))?;
        }
    }

    let uninstall_exe = install_dir.join("uninstall.exe");
    if !paths_equal(&current_exe, &uninstall_exe) {
        strip_overlay_copy(&current_exe, &uninstall_exe)?;
    }

    on_progress(InstallProgress {
        fraction: 0.85,
        stage: "Files installed".to_string(),
    });
    Ok((installed_velum_exe, uninstall_exe))
}

pub fn apply_install_integrations(
    opts: &InstallOptions,
    installed_velum_exe: &Path,
    uninstall_exe: &Path,
    on_progress: &mut dyn FnMut(InstallProgress),
) -> Result<(), String> {
    on_progress(InstallProgress {
        fraction: 0.90,
        stage: "Creating shortcuts & Windows integrations...".to_string(),
    });
    if opts.create_start_menu_shortcut {
        if let Some(lnk) = start_menu_shortcut_path() {
            create_shortcut_at(&lnk, installed_velum_exe)?;
        }
    }
    if opts.create_desktop_shortcut {
        if let Some(lnk) = desktop_shortcut_path() {
            create_shortcut_at(&lnk, installed_velum_exe)?;
        }
    }

    register_uninstall_entry(&opts.install_dir, installed_velum_exe, uninstall_exe)?;
    if opts.replace_win_e {
        register_win_e_integration(installed_velum_exe)?;
    }
    if opts.enable_spotlight_autostart {
        register_spotlight_autostart(installed_velum_exe)?;
    } else {
        let _ = delete_hkcu_run_value("VelumSpotlight");
    }

    let mut settings = crate::theme::AppSettings::load();
    settings.spotlight_enabled = opts.enable_spotlight_autostart;
    settings.spotlight_autostart = opts.enable_spotlight_autostart;
    settings.replace_win_e = opts.replace_win_e;
    let _ = settings.save();

    if opts.enable_spotlight_autostart && !cfg!(test) {
        let _ = Command::new(installed_velum_exe)
            .args(["--spotlight", "--hidden"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }

    on_progress(InstallProgress {
        fraction: 1.00,
        stage: "Successfully installed".to_string(),
    });
    Ok(())
}

pub fn run_install(
    opts: &InstallOptions,
    on_progress: &mut dyn FnMut(InstallProgress),
) -> Result<PathBuf, String> {
    let (installed_velum_exe, uninstall_exe) = install_files_step(
        &opts.install_dir,
        opts.payload_override.as_deref(),
        on_progress,
    )?;
    apply_install_integrations(opts, &installed_velum_exe, &uninstall_exe, on_progress)?;
    Ok(installed_velum_exe)
}

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to remove {}: {e}", path.display())),
    }
}

fn user_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(|local| PathBuf::from(local).join("Velum"))
}

fn spawn_self_delete(uninstall_exe: &Path, install_dir: &Path) -> Result<(), String> {
    let uninst_s = strip_verbatim_prefix(uninstall_exe);
    let dir_s = strip_verbatim_prefix(install_dir);
    let raw_cmd = format!(
        "/C ping -n 2 127.0.0.1 >nul & del /f /q \"{uninst_s}\" & rmdir \"{dir_s}\""
    );
    let mut cmd = Command::new("cmd.exe");
    cmd.raw_arg(raw_cmd).creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to schedule uninstaller cleanup: {e}"))
}

pub fn run_uninstall(
    opts: &UninstallOptions,
    on_progress: &mut dyn FnMut(InstallProgress),
) -> Result<(), String> {
    on_progress(InstallProgress {
        fraction: 0.15,
        stage: "Stopping running Velum instances...".to_string(),
    });
    stop_running_velum();

    on_progress(InstallProgress {
        fraction: 0.35,
        stage: "Removing Windows integrations...".to_string(),
    });
    delete_hkcu_tree(WIN_E_CLSID_SUBKEY)?;
    delete_hkcu_run_value("VelumSpotlight")?;
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }

    on_progress(InstallProgress {
        fraction: 0.55,
        stage: "Removing shortcuts...".to_string(),
    });
    if let Some(lnk) = start_menu_shortcut_path() {
        let _ = remove_file_if_exists(&lnk);
    }
    if let Some(lnk) = desktop_shortcut_path() {
        let _ = remove_file_if_exists(&lnk);
    }
    if let Some(lnk) = known_desktop_shortcut_path() {
        let _ = remove_file_if_exists(&lnk);
    }

    on_progress(InstallProgress {
        fraction: 0.75,
        stage: "Removing installation files...".to_string(),
    });
    delete_hkcu_tree(UNINSTALL_SUBKEY)?;
    let velum_exe = opts.install_dir.join("velum.exe");
    remove_file_if_exists(&velum_exe)?;

    if opts.remove_user_data {
        if let Some(data_dir) = user_data_dir() {
            if !paths_equal(&data_dir, &opts.install_dir) && data_dir.exists() {
                std::fs::remove_dir_all(&data_dir)
                    .map_err(|e| format!("Failed to remove user data {}: {e}", data_dir.display()))?;
            }
        }
    }

    on_progress(InstallProgress {
        fraction: 0.90,
        stage: "Scheduling uninstaller cleanup...".to_string(),
    });
    let uninstall_exe = opts.install_dir.join("uninstall.exe");
    if uninstall_exe.exists() {
        let is_self = std::env::current_exe()
            .map(|cur| paths_equal(&cur, &uninstall_exe))
            .unwrap_or(false);
        if is_self {
            spawn_self_delete(&uninstall_exe, &opts.install_dir)?;
        } else {
            let _ = remove_file_if_exists(&uninstall_exe);
            let _ = std::fs::remove_dir(&opts.install_dir);
        }
    } else if opts.install_dir.exists() {
        let _ = std::fs::remove_dir(&opts.install_dir);
    }

    on_progress(InstallProgress {
        fraction: 1.00,
        stage: "Uninstall complete".to_string(),
    });
    Ok(())
}

pub fn pick_install_folder(hwnd: HWND, initial: &Path) -> Option<PathBuf> {
    let _com = init_sta();
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let opts = dialog.GetOptions().ok()?;
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR);
        let title_w = to_wide_null("Select Velum Installation Folder");
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        let probe = if initial.is_dir() {
            Some(initial.to_path_buf())
        } else {
            initial.parent().filter(|p| p.is_dir()).map(Path::to_path_buf)
        };
        if let Some(dir) = probe {
            let dir_w = to_wide_null(&dir.to_string_lossy());
            if let Ok(folder_item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&folder_item);
            }
        }
        let owner = if hwnd.is_invalid() { None } else { Some(hwnd) };
        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.as_ptr() as *const _));
        s.map(PathBuf::from)
    }
}

pub fn launch_installed_velum(velum_exe: &Path) -> Result<(), String> {
    if !velum_exe.is_file() {
        return Err(format!("Velum executable not found: {}", velum_exe.display()));
    }
    let mut cmd = Command::new(velum_exe);
    if let Some(parent) = velum_exe.parent().filter(|p| p.is_dir()) {
        cmd.current_dir(parent);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch Velum: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("velum_inst_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn overlay_pack_strip_extract_roundtrip() {
        let dir = test_dir("roundtrip");
        let setup_exe = dir.join("setup.exe");
        let velum_exe = dir.join("velum.exe");
        let packed_exe = dir.join("velum-setup.exe");
        let stripped_exe = dir.join("uninstall.exe");
        let extracted_exe = dir.join("extracted_velum.exe");

        let setup_bytes: Vec<u8> = (0..4097).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
        let velum_bytes: Vec<u8> = (0..32773).map(|i| ((i * 17 + 13) & 0xFF) as u8).collect();
        std::fs::write(&setup_exe, &setup_bytes).unwrap();
        std::fs::write(&velum_exe, &velum_bytes).unwrap();

        assert!(!has_embedded_payload(&setup_exe));

        let total_len = pack_installer_overlay(&setup_exe, &velum_exe, &packed_exe).unwrap();
        assert_eq!(total_len, std::fs::metadata(&packed_exe).unwrap().len());
        assert!(has_embedded_payload(&packed_exe));

        let repacked_exe = dir.join("repacked.exe");
        let repacked_len = pack_installer_overlay(&packed_exe, &velum_exe, &repacked_exe).unwrap();
        assert_eq!(repacked_len, total_len);
        assert!(has_embedded_payload(&repacked_exe));

        let stripped_len = strip_overlay_copy(&packed_exe, &stripped_exe).unwrap();
        assert_eq!(stripped_len, setup_bytes.len() as u64);
        assert!(!has_embedded_payload(&stripped_exe));
        assert_eq!(std::fs::read(&stripped_exe).unwrap(), setup_bytes);

        extract_payload_from_exe(&packed_exe, &extracted_exe).unwrap();
        assert_eq!(std::fs::read(&extracted_exe).unwrap(), velum_bytes);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlay_extract_detects_crc_mismatch() {
        let dir = test_dir("crc_mismatch");
        let setup_exe = dir.join("setup.exe");
        let velum_exe = dir.join("velum.exe");
        let packed_exe = dir.join("velum-setup.exe");
        let extracted_exe = dir.join("extracted.exe");

        std::fs::write(&setup_exe, b"MZ_SETUP_STUB").unwrap();
        std::fs::write(&velum_exe, b"MZ_VELUM_PAYLOAD_CONTENT_1234567890").unwrap();
        pack_installer_overlay(&setup_exe, &velum_exe, &packed_exe).unwrap();

        let mut corrupted = std::fs::read(&packed_exe).unwrap();
        let corrupt_idx = corrupted.len() - (OVERLAY_TRAILER_LEN as usize) - 5;
        corrupted[corrupt_idx] ^= 0xFF;
        std::fs::write(&packed_exe, &corrupted).unwrap();

        assert!(has_embedded_payload(&packed_exe));
        let err = extract_payload_from_exe(&packed_exe, &extracted_exe).unwrap_err();
        assert!(err.contains("CRC-32 mismatch"), "unexpected error: {err}");
        assert!(!extracted_exe.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_zip_fallback_extracts_cleanly() {
        let dir = test_dir("stored_zip");
        let zip_path = dir.join("fallback.zip");
        let payload: Vec<u8> = (0..10000).map(|i| ((i * 7 + 3) & 0xFF) as u8).collect();
        let zip_bytes = build_stored_zip("velum.exe", &payload).unwrap();
        std::fs::write(&zip_path, &zip_bytes).unwrap();

        let out = crate::fs::inflate::read_zip_entry_bytes(&zip_path, "velum.exe", MAX_PAYLOAD_BYTES)
            .unwrap();
        assert_eq!(out, payload);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
