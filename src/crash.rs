use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{BOOL, FreeLibrary, HANDLE, HMODULE};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpNormal,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::SystemInformation::{GetLocalTime, OSVERSIONINFOW};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::core::{s, w};

const DEFAULT_MAX_CRASH_PAIRS: usize = 16;
const MAX_DIAGNOSTICS_LOG_BYTES: u64 = 512 * 1024;
const MAX_BUNDLE_CRASH_LOGS: usize = 5;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static ROLE: OnceLock<&'static str> = OnceLock::new();
static HOOKS_INSTALLED: OnceLock<()> = OnceLock::new();
static IN_CRASH_HANDLER: AtomicBool = AtomicBool::new(false);
static DIAGNOSTICS_LOG_LOCK: Mutex<()> = Mutex::new(());

type MiniDumpWriteDumpFn = unsafe extern "system" fn(
    HANDLE,
    u32,
    HANDLE,
    u32,
    *const MINIDUMP_EXCEPTION_INFORMATION,
    *const c_void,
    *const c_void,
) -> BOOL;

type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;

struct ReentrancyGuard;

impl Drop for ReentrancyGuard {
    fn drop(&mut self) {
        IN_CRASH_HANDLER.store(false, Ordering::SeqCst);
    }
}

pub fn crash_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("TEMP").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("Velum").join("crashes");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn diagnostics_out_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("TEMP").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("Velum").join("diagnostics");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn current_role() -> &'static str {
    ROLE.get().copied().unwrap_or("unknown")
}

fn local_timestamp_parts() -> (u16, u16, u16, u16, u16, u16, u16) {
    let st = unsafe { GetLocalTime() };
    (
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        st.wMilliseconds,
    )
}

fn format_timestamp_compact() -> String {
    let (y, m, d, hh, mm, ss, ms) = local_timestamp_parts();
    format!("{y:04}{m:02}{d:02}_{hh:02}{mm:02}{ss:02}_{ms:03}")
}

fn format_timestamp_human() -> String {
    let (y, m, d, hh, mm, ss, ms) = local_timestamp_parts();
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}.{ms:03}")
}

fn windows_os_version() -> String {
    unsafe {
        let hmod: HMODULE = match GetModuleHandleW(w!("ntdll.dll")) {
            Ok(h) => h,
            Err(_) => match LoadLibraryW(w!("ntdll.dll")) {
                Ok(h) => h,
                Err(_) => return std::env::consts::OS.to_string(),
            },
        };
        if let Some(proc_addr) = GetProcAddress(hmod, s!("RtlGetVersion")) {
            let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc_addr);
            let mut info = OSVERSIONINFOW {
                dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
                ..Default::default()
            };
            if rtl_get_version(&mut info) == 0 {
                return format!(
                    "Windows {}.{}.{}",
                    info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
                );
            }
        }
    }
    std::env::consts::OS.to_string()
}

fn panic_payload_message(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

fn write_minidump(dmp_path: &Path, exception_info: Option<*mut EXCEPTION_POINTERS>) -> Result<(), String> {
    let lib = unsafe { LoadLibraryW(w!("dbghelp.dll")) }
        .map_err(|e| format!("LoadLibraryW(dbghelp.dll) failed: {e}"))?;
    let result = (|| -> Result<(), String> {
        let proc_addr = unsafe { GetProcAddress(lib, s!("MiniDumpWriteDump")) }
            .ok_or_else(|| "MiniDumpWriteDump symbol not found in dbghelp.dll".to_string())?;
        let mini_dump_write_dump: MiniDumpWriteDumpFn = unsafe { std::mem::transmute(proc_addr) };

        let file = File::create(dmp_path)
            .map_err(|e| format!("failed to create minidump {}: {e}", dmp_path.display()))?;
        let file_handle = HANDLE(file.as_raw_handle() as *mut c_void);
        let process_handle = unsafe { GetCurrentProcess() };
        let pid = unsafe { GetCurrentProcessId() };
        let tid = unsafe { GetCurrentThreadId() };

        let exc_info = exception_info.map(|ptr| MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: tid,
            ExceptionPointers: ptr,
            ClientPointers: BOOL(0),
        });
        let exc_ptr = exc_info
            .as_ref()
            .map(|info| info as *const MINIDUMP_EXCEPTION_INFORMATION)
            .unwrap_or(std::ptr::null());

        let ok = unsafe {
            mini_dump_write_dump(
                process_handle,
                pid,
                file_handle,
                MiniDumpNormal.0 as u32,
                exc_ptr,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        drop(file);
        if !ok.as_bool() {
            let _ = fs::remove_file(dmp_path);
            return Err("MiniDumpWriteDump returned FALSE".to_string());
        }
        Ok(())
    })();
    unsafe {
        let _ = FreeLibrary(lib);
    }
    result
}

fn write_crash_artifacts(
    kind: &str,
    details: &str,
    exception_info: Option<*mut EXCEPTION_POINTERS>,
) {
    let dir = crash_dir();
    let pid = unsafe { GetCurrentProcessId() };
    let tid = unsafe { GetCurrentThreadId() };
    let stamp = format_timestamp_compact();
    let stem = format!("crash_{stamp}_{pid}_{tid}");
    let log_path = dir.join(format!("{stem}.log"));
    let dmp_path = dir.join(format!("{stem}.dmp"));

    let backtrace = std::backtrace::Backtrace::force_capture();
    let os_ver = windows_os_version();
    let arch = std::env::consts::ARCH;
    let role = current_role();
    let version = env!("CARGO_PKG_VERSION");
    let ts_human = format_timestamp_human();

    let mut report = String::with_capacity(2048);
    report.push_str("Velum Crash Report\n");
    report.push_str(&format!("Kind: {kind}\n"));
    report.push_str(&format!("Timestamp: {ts_human}\n"));
    report.push_str(&format!("Role: {role}\n"));
    report.push_str(&format!("Version: {version}\n"));
    report.push_str(&format!("OS: {os_ver}\n"));
    report.push_str(&format!("Arch: {arch}\n"));
    report.push_str(&format!("ProcessId: {pid}\n"));
    report.push_str(&format!("ThreadId: {tid}\n"));
    report.push_str(details);
    if !details.ends_with('\n') {
        report.push('\n');
    }
    report.push_str("Backtrace:\n");
    report.push_str(&format!("{backtrace}\n"));

    if let Ok(mut file) = File::create(&log_path) {
        let _ = file.write_all(report.as_bytes());
        let _ = file.flush();
        let _ = file.sync_all();
    }

    if let Err(err) = write_minidump(&dmp_path, exception_info) {
        if let Ok(mut file) = OpenOptions::new().append(true).open(&log_path) {
            let _ = writeln!(file, "MinidumpError: {err}");
            let _ = file.flush();
        }
    }

    prune_old_crashes(&dir, DEFAULT_MAX_CRASH_PAIRS);
}

unsafe extern "system" fn unhandled_exception_filter(
    exception_info: *const EXCEPTION_POINTERS,
) -> i32 {
    if IN_CRASH_HANDLER.swap(true, Ordering::SeqCst) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let _guard = ReentrancyGuard;

    let (code, addr, flags) = if !exception_info.is_null() {
        let rec = unsafe { (*exception_info).ExceptionRecord };
        if !rec.is_null() {
            unsafe {
                (
                    (*rec).ExceptionCode.0 as u32,
                    (*rec).ExceptionAddress as usize,
                    (*rec).ExceptionFlags,
                )
            }
        } else {
            (0, 0, 0)
        }
    } else {
        (0, 0, 0)
    };

    let details = format!(
        "ExceptionCode: 0x{code:08X}\nFaultAddress: 0x{addr:016X}\nExceptionFlags: 0x{flags:08X}\n"
    );
    let exc_ptr = if exception_info.is_null() {
        None
    } else {
        Some(exception_info as *mut EXCEPTION_POINTERS)
    };
    write_crash_artifacts("seh_exception", &details, exc_ptr);

    EXCEPTION_CONTINUE_SEARCH
}

pub fn init_crash_reporting(role: &'static str) {
    let _ = ROLE.set(role);
    HOOKS_INSTALLED.get_or_init(|| {
        std::panic::set_hook(Box::new(|info| {
            if IN_CRASH_HANDLER.swap(true, Ordering::SeqCst) {
                return;
            }
            let _guard = ReentrancyGuard;
            let msg = panic_payload_message(info);
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let details = format!("PanicMessage: {msg}\nPanicLocation: {loc}\n");
            write_crash_artifacts("panic", &details, None);
        }));

        unsafe {
            SetUnhandledExceptionFilter(Some(Some(unhandled_exception_filter)));
        }
    });
}

fn is_diagnostics_log_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low == "diagnostics.log" || low.starts_with("diagnostics.log.")
}

fn is_crash_artifact_path(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_diagnostics_log_name(name) {
        return false;
    }
    let low = name.to_ascii_lowercase();
    low.ends_with(".dmp") || low.ends_with(".log") || low.ends_with(".txt")
}

fn is_crash_log_path(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_diagnostics_log_name(name) {
        return false;
    }
    let low = name.to_ascii_lowercase();
    low.ends_with(".log") || low.ends_with(".txt")
}

fn modified_time_or_epoch(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(UNIX_EPOCH)
}

pub fn prune_old_crashes(dir: &Path, max_pairs: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut groups: BTreeMap<String, (SystemTime, Vec<PathBuf>)> = BTreeMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_crash_artifact_path(&path) {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if stem.is_empty() {
            continue;
        }
        let mtime = modified_time_or_epoch(&path);
        let group = groups.entry(stem).or_insert_with(|| (mtime, Vec::new()));
        if mtime > group.0 {
            group.0 = mtime;
        }
        group.1.push(path);
    }

    if groups.len() <= max_pairs {
        return;
    }

    let mut ordered: Vec<(SystemTime, String, Vec<PathBuf>)> = groups
        .into_iter()
        .map(|(stem, (mtime, files))| (mtime, stem, files))
        .collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let remove_count = ordered.len() - max_pairs;
    for (_, _, files) in ordered.into_iter().take(remove_count) {
        for file in files {
            let _ = fs::remove_file(file);
        }
    }
}

fn log_runtime_fault_in(dir: &Path, category: &str, detail: &str, max_bytes: u64) {
    let _guard = DIAGNOSTICS_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::create_dir_all(dir);
    let log_path = dir.join("diagnostics.log");
    let rotated_path = dir.join("diagnostics.log.1");

    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() > max_bytes {
            let _ = fs::remove_file(&rotated_path);
            let _ = fs::rename(&log_path, &rotated_path);
        }
    }

    let clean_cat: String = category
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    let clean_detail: String = detail
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    let ts = format_timestamp_human();

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(file, "[{ts}] [{clean_cat}] {clean_detail}");
        let _ = file.flush();
    }
}

pub fn log_runtime_fault(category: &str, detail: &str) {
    let dir = crash_dir();
    log_runtime_fault_in(&dir, category, detail, MAX_DIAGNOSTICS_LOG_BYTES);
}

fn is_sensitive_key(key: &str) -> bool {
    let low = key.trim().to_ascii_lowercase();
    low.starts_with("ftp_")
        || low.contains("ftp_")
        || low.contains("password")
        || low.contains("passwd")
        || low.contains("token")
        || low.contains("secret")
        || low.contains("api_key")
        || low.contains("apikey")
        || low.contains("credential")
}

fn redact_url_credentials(input: &str) -> String {
    let marker = concat!(":", "/", "/");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(marker) {
        let after_marker = pos + marker.len();
        out.push_str(&rest[..after_marker]);
        let tail = &rest[after_marker..];
        let auth_end = tail
            .find(|c: char| {
                c == '/' || c == '?' || c == '#' || c.is_whitespace() || c == ',' || c == '|' || c == ';'
            })
            .unwrap_or(tail.len());
        let authority = &tail[..auth_end];
        if let Some(at_idx) = authority.rfind('@') {
            out.push_str("[REDACTED]");
            out.push_str(&authority[at_idx..]);
        } else {
            out.push_str(authority);
        }
        rest = &tail[auth_end..];
    }
    out.push_str(rest);
    out
}

fn replace_case_insensitive_prefix(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_string();
    }
    let input_low = input.to_ascii_lowercase();
    let needle_low = needle.to_ascii_lowercase();
    if input_low.len() != input.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input_low[i..].starts_with(&needle_low) {
            out.push_str(replacement);
            i += needle_low.len();
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn anonymize_generic_windows_users(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let rem = &input[i..];
        let matched = if rem.len() >= 9 && bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' {
            let sep = bytes[i + 2];
            if (sep == b'\\' || sep == b'/') && rem[3..].to_ascii_lowercase().starts_with("users") {
                let after_users_idx = 3 + 5;
                if rem.len() > after_users_idx && (rem.as_bytes()[after_users_idx] == b'\\' || rem.as_bytes()[after_users_idx] == b'/') {
                    let user_start = i + after_users_idx + 1;
                    let tail = &input[user_start..];
                    let user_len = tail
                        .find(|c: char| c == '\\' || c == '/' || c.is_whitespace() || c == '|' || c == ',' || c == ';')
                        .unwrap_or(tail.len());
                    if user_len > 0 {
                        let uname = &tail[..user_len];
                        let ulow = uname.to_ascii_lowercase();
                        if ulow != "public" && ulow != "default" && ulow != "default user" && ulow != "all users" {
                            out.push_str("%USERPROFILE%");
                            i = user_start + user_len;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if !matched {
            let ch = rem.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn anonymize_home_prefixes(input: &str) -> String {
    let mut s = input.to_string();
    for env_key in ["USERPROFILE", "HOME"] {
        if let Some(val) = std::env::var_os(env_key) {
            let home = val.to_string_lossy();
            let trimmed = home.trim_end_matches(['\\', '/']);
            if !trimmed.is_empty() {
                s = replace_case_insensitive_prefix(&s, trimmed, "%USERPROFILE%");
                let fwd = trimmed.replace('\\', "/");
                if fwd != trimmed {
                    s = replace_case_insensitive_prefix(&s, &fwd, "%USERPROFILE%");
                }
                let escaped = trimmed.replace('\\', concat!("\\", "\\"));
                if escaped != trimmed {
                    s = replace_case_insensitive_prefix(&s, &escaped, "%USERPROFILE%");
                }
            }
        }
    }
    anonymize_generic_windows_users(&s)
}

pub fn sanitize_settings_for_export(raw_ini: &str) -> String {
    let content = raw_ini.strip_prefix('\u{FEFF}').unwrap_or(raw_ini);
    let mut out = String::with_capacity(content.len());
    let lines: Vec<&str> = content.split('\n').collect();
    let total = lines.len();

    for (idx, raw_line) in lines.into_iter().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        let is_trailing_empty = idx + 1 == total && raw_line.is_empty();
        if is_trailing_empty {
            break;
        }

        if trimmed.is_empty() || trimmed.starts_with('[') || trimmed.starts_with('#') || trimmed.starts_with(';') {
            let cleaned = anonymize_home_prefixes(&redact_url_credentials(line));
            out.push_str(&cleaned);
            out.push('\n');
            continue;
        }

        if let Some((key, val)) = line.split_once('=') {
            if is_sensitive_key(key) {
                out.push_str(key.trim_end());
                out.push_str("=[REDACTED]\n");
            } else {
                let cleaned_val = anonymize_home_prefixes(&redact_url_credentials(val));
                out.push_str(key);
                out.push('=');
                out.push_str(&cleaned_val);
                out.push('\n');
            }
        } else {
            let cleaned = anonymize_home_prefixes(&redact_url_credentials(line));
            out.push_str(&cleaned);
            out.push('\n');
        }
    }

    out
}

fn count_crash_reports_in(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut stems = std::collections::HashSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_crash_artifact_path(&path) {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            stems.insert(stem.to_string());
        }
    }
    stems.len()
}

pub fn crash_report_count() -> usize {
    count_crash_reports_in(&crash_dir())
}

fn clear_crash_reports_in(dir: &Path) -> Result<usize, String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("failed to read crash directory {}: {e}", dir.display()))?;
    let mut stems = std::collections::HashSet::new();
    let mut targets = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_crash_artifact_path(&path) {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            stems.insert(stem.to_string());
        }
        targets.push(path);
    }

    for path in targets {
        fs::remove_file(&path)
            .map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
    }
    Ok(stems.len())
}

pub fn clear_crash_reports() -> Result<usize, String> {
    clear_crash_reports_in(&crash_dir())
}

fn default_settings_ini_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .map(|p| p.join("Velum").join("settings.ini"))
        .filter(|p| p.is_file())
}

fn export_diagnostics_bundle_in(
    crashes_dir: &Path,
    out_base_dir: &Path,
    settings_ini_path: Option<&Path>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(out_base_dir)
        .map_err(|e| format!("failed to create diagnostics dir {}: {e}", out_base_dir.display()))?;

    let stamp = format_timestamp_compact();
    let pid = unsafe { GetCurrentProcessId() };
    let bundle_name = format!("velum-diagnostics-{stamp}-{pid}");
    let bundle_dir = out_base_dir.join(&bundle_name);
    fs::create_dir_all(&bundle_dir)
        .map_err(|e| format!("failed to create bundle dir {}: {e}", bundle_dir.display()))?;

    let cpu_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let sys_info = format!(
        "Velum Diagnostics Bundle\nAppVersion: {}\nRole: {}\nOS: {}\nArch: {}\nCPUCount: {}\nTimestamp: {}\nCrashReportCount: {}\n",
        env!("CARGO_PKG_VERSION"),
        current_role(),
        windows_os_version(),
        std::env::consts::ARCH,
        cpu_count,
        format_timestamp_human(),
        count_crash_reports_in(crashes_dir),
    );
    fs::write(bundle_dir.join("system_info.txt"), sys_info)
        .map_err(|e| format!("failed to write system_info.txt: {e}"))?;

    let resolved_settings = settings_ini_path
        .map(PathBuf::from)
        .or_else(default_settings_ini_path);
    if let Some(ref ini_path) = resolved_settings {
        if let Ok(raw_ini) = fs::read_to_string(ini_path) {
            let sanitized = sanitize_settings_for_export(&raw_ini);
            fs::write(bundle_dir.join("settings.ini"), sanitized)
                .map_err(|e| format!("failed to write sanitized settings.ini: {e}"))?;
        }
    }

    let diag_log = crashes_dir.join("diagnostics.log");
    if diag_log.is_file() {
        let raw_diag = fs::read_to_string(&diag_log).unwrap_or_default();
        let cleaned_diag = anonymize_home_prefixes(&redact_url_credentials(&raw_diag));
        fs::write(bundle_dir.join("diagnostics.log"), cleaned_diag)
            .map_err(|e| format!("failed to copy diagnostics.log: {e}"))?;
    }

    if let Ok(entries) = fs::read_dir(crashes_dir) {
        let mut crash_logs: Vec<(SystemTime, String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !is_crash_log_path(&p) {
                    return None;
                }
                let mtime = modified_time_or_epoch(&p);
                let name = p.file_name()?.to_string_lossy().to_string();
                Some((mtime, name, p))
            })
            .collect();
        crash_logs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        for (_, name, src_path) in crash_logs.into_iter().take(MAX_BUNDLE_CRASH_LOGS) {
            if let Ok(raw_log) = fs::read_to_string(&src_path) {
                let cleaned_log = anonymize_home_prefixes(&redact_url_credentials(&raw_log));
                let _ = fs::write(bundle_dir.join(name), cleaned_log);
            }
        }
    }

    let zip_path = out_base_dir.join(format!("{bundle_name}.zip"));
    let tar_ok = Command::new("tar.exe")
        .args(["-a", "-c", "-f"])
        .arg(&zip_path)
        .arg("-C")
        .arg(out_base_dir)
        .arg(&bundle_name)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success() && zip_path.is_file())
        .unwrap_or(false);

    if tar_ok {
        let _ = fs::remove_dir_all(&bundle_dir);
        Ok(zip_path)
    } else {
        let _ = fs::remove_file(&zip_path);
        Ok(bundle_dir)
    }
}

pub fn export_diagnostics_bundle(settings_ini_path: Option<&Path>) -> Result<PathBuf, String> {
    let crashes_dir = crash_dir();
    let out_dir = diagnostics_out_dir();
    export_diagnostics_bundle_in(&crashes_dir, &out_dir, settings_ini_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("velum_crash_test_{label}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn sanitizes_sensitive_keys_url_credentials_and_home_paths() {
        let ftp_url = format!("ftp{}alice:s3cr3tPass@files.example.com:21/uploads", concat!(":", "/", "/"));
        let sftp_url = format!("sftp{}deploy:tok_999@10.0.0.5/srv/app", concat!(":", "/", "/"));
        let raw = format!(
            "\u{FEFF}[general]\n\
            theme=dark\n\
            font_size=14\n\
            ftp_host=example.com\n\
            ftp_password=hunter2\n\
            api_token=tok_live_12345\n\
            client_secret=supersecret\n\
            my_password=abc\n\
            last_dir=C:\\Users\\alice\\Documents\\Velum\n\
            alt_dir=D:/Users/bob/Projects/demo\n\
            public_dir=C:\\Users\\Public\\Documents\n\
            recent={ftp_url},{sftp_url}\n"
        );

        let sanitized = sanitize_settings_for_export(&raw);
        assert!(sanitized.contains("theme=dark\n"));
        assert!(sanitized.contains("font_size=14\n"));
        assert!(sanitized.contains("ftp_host=[REDACTED]\n"));
        assert!(sanitized.contains("ftp_password=[REDACTED]\n"));
        assert!(sanitized.contains("api_token=[REDACTED]\n"));
        assert!(sanitized.contains("client_secret=[REDACTED]\n"));
        assert!(sanitized.contains("my_password=[REDACTED]\n"));
        assert!(!sanitized.contains("hunter2"));
        assert!(!sanitized.contains("tok_live_12345"));
        assert!(!sanitized.contains("supersecret"));
        assert!(!sanitized.contains("s3cr3tPass"));
        assert!(!sanitized.contains("tok_999"));
        assert!(!sanitized.contains("C:\\Users\\alice"));
        assert!(!sanitized.contains("D:/Users/bob"));
        assert!(sanitized.contains("last_dir=%USERPROFILE%\\Documents\\Velum\n"));
        assert!(sanitized.contains("alt_dir=%USERPROFILE%/Projects/demo\n"));
        assert!(sanitized.contains("public_dir=C:\\Users\\Public\\Documents\n"));
        assert!(sanitized.contains(&format!("ftp{}[REDACTED]@files.example.com:21/uploads", concat!(":", "/", "/"))));
        assert!(sanitized.contains(&format!("sftp{}[REDACTED]@10.0.0.5/srv/app", concat!(":", "/", "/"))));
    }

    #[test]
    fn prunes_oldest_crash_pairs_and_keeps_diagnostics_log() {
        let tmp = TempDirGuard::new("prune");
        fs::write(tmp.path.join("diagnostics.log"), "keep me\n").unwrap();

        for i in 1..=20 {
            let stem = format!("crash_20270101_0000{i:02}_000_1");
            fs::write(tmp.path.join(format!("{stem}.log")), format!("log {i}\n")).unwrap();
            fs::write(tmp.path.join(format!("{stem}.dmp")), format!("dmp {i}\n")).unwrap();
        }

        assert_eq!(count_crash_reports_in(&tmp.path), 20);
        prune_old_crashes(&tmp.path, 16);
        assert_eq!(count_crash_reports_in(&tmp.path), 16);
        assert!(tmp.path.join("diagnostics.log").is_file());

        for i in 1..=4 {
            let stem = format!("crash_20270101_0000{i:02}_000_1");
            assert!(!tmp.path.join(format!("{stem}.log")).exists());
            assert!(!tmp.path.join(format!("{stem}.dmp")).exists());
        }
        for i in 5..=20 {
            let stem = format!("crash_20270101_0000{i:02}_000_1");
            assert!(tmp.path.join(format!("{stem}.log")).is_file());
            assert!(tmp.path.join(format!("{stem}.dmp")).is_file());
        }

        let cleared = clear_crash_reports_in(&tmp.path).unwrap();
        assert_eq!(cleared, 16);
        assert_eq!(count_crash_reports_in(&tmp.path), 0);
        assert!(tmp.path.join("diagnostics.log").is_file());
    }

    #[test]
    fn logs_runtime_faults_and_rotates_over_limit() {
        let tmp = TempDirGuard::new("diag_rotate");
        let log_path = tmp.path.join("diagnostics.log");
        let rotated_path = tmp.path.join("diagnostics.log.1");

        log_runtime_fault_in(&tmp.path, "gfx", "first fault", 128);
        assert!(log_path.is_file());
        let first_content = fs::read_to_string(&log_path).unwrap();
        assert!(first_content.contains("[gfx] first fault"));

        let big_detail = "X".repeat(200);
        log_runtime_fault_in(&tmp.path, "fs", &big_detail, 128);
        assert!(!rotated_path.exists());

        log_runtime_fault_in(&tmp.path, "ipc", "after rotation", 128);
        assert!(rotated_path.is_file());
        let active = fs::read_to_string(&log_path).unwrap();
        let rotated = fs::read_to_string(&rotated_path).unwrap();
        assert!(active.contains("[ipc] after rotation"));
        assert!(!active.contains(&big_detail));
        assert!(rotated.contains(&big_detail));
        assert_eq!(MAX_DIAGNOSTICS_LOG_BYTES, 512 * 1024);
    }

    #[test]
    fn exports_diagnostics_bundle_to_temp_dir() {
        let tmp_crashes = TempDirGuard::new("export_crashes");
        let tmp_out = TempDirGuard::new("export_out");
        let tmp_cfg = TempDirGuard::new("export_cfg");

        let ini_path = tmp_cfg.path.join("settings.ini");
        fs::write(
            &ini_path,
            "theme=ocean\nftp_password=secret_pw\nlast_dir=C:\\Users\\alice\\Desktop\n",
        )
        .unwrap();

        log_runtime_fault_in(&tmp_crashes.path, "watcher", "queue overflow", 512 * 1024);

        for i in 1..=7 {
            let stem = format!("crash_20270101_0000{i:02}_000_1");
            fs::write(
                tmp_crashes.path.join(format!("{stem}.log")),
                format!("Crash #{i}\n"),
            )
            .unwrap();
        }

        let bundle = export_diagnostics_bundle_in(&tmp_crashes.path, &tmp_out.path, Some(&ini_path))
            .expect("export should succeed");
        assert!(bundle.exists());

        let extract_dir = TempDirGuard::new("export_verify");
        let inspect_dir = if bundle.extension().and_then(|e| e.to_str()) == Some("zip") {
            let status = Command::new("tar.exe")
                .args(["-x", "-f"])
                .arg(&bundle)
                .arg("-C")
                .arg(&extract_dir.path)
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .unwrap();
            assert!(status.success());
            let inner_name = bundle.file_stem().unwrap();
            extract_dir.path.join(inner_name)
        } else {
            bundle.clone()
        };

        let sys_info = fs::read_to_string(inspect_dir.join("system_info.txt")).unwrap();
        assert!(sys_info.contains(&format!("AppVersion: {}", env!("CARGO_PKG_VERSION"))));
        assert!(sys_info.contains(&format!("Arch: {}", std::env::consts::ARCH)));
        assert!(sys_info.contains("CPUCount:"));
        assert!(sys_info.contains("OS:"));

        let exported_ini = fs::read_to_string(inspect_dir.join("settings.ini")).unwrap();
        assert!(exported_ini.contains("theme=ocean"));
        assert!(exported_ini.contains("ftp_password=[REDACTED]"));
        assert!(!exported_ini.contains("secret_pw"));
        assert!(exported_ini.contains("%USERPROFILE%\\Desktop"));

        let exported_diag = fs::read_to_string(inspect_dir.join("diagnostics.log")).unwrap();
        assert!(exported_diag.contains("[watcher] queue overflow"));

        let exported_crashes: Vec<String> = fs::read_dir(&inspect_dir)
            .unwrap()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with("crash_") && n.ends_with(".log") {
                    Some(n)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(exported_crashes.len(), 5);
        for i in 3..=7 {
            let expected = format!("crash_20270101_0000{i:02}_000_1.log");
            assert!(exported_crashes.contains(&expected));
        }
    }

    #[test]
    fn writes_valid_minidump_via_dbghelp() {
        let tmp = TempDirGuard::new("minidump");
        let dmp_path = tmp.path.join("test_dump.dmp");
        write_minidump(&dmp_path, None).expect("MiniDumpWriteDump should succeed");
        let bytes = fs::read(&dmp_path).unwrap();
        assert!(bytes.len() > 64);
        assert_eq!(&bytes[0..4], b"MDMP");
    }
}
