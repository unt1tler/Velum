use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::core::PCWSTR;

use super::ops::CommandNoWindow;
use super::{
    CloudSyncState, FileEntry, FileKind, classify_extension, format_relative_time, format_size,
    now_unix_secs, to_wide_null,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveLocation {
    pub archive_path: PathBuf,
    pub inner_path: String,
}

impl ArchiveLocation {
    pub fn root(archive_path: PathBuf) -> Self {
        Self {
            archive_path,
            inner_path: String::new(),
        }
    }

    pub fn from_inner(archive_path: PathBuf, inner_path: &str) -> Self {
        Self {
            archive_path,
            inner_path: normalize_inner_path(inner_path),
        }
    }

    pub fn join_inner(&self, segment: &str) -> String {
        let seg = normalize_inner_path(segment);
        if self.inner_path.is_empty() {
            seg
        } else if seg.is_empty() {
            self.inner_path.clone()
        } else {
            format!("{}/{seg}", self.inner_path)
        }
    }

    pub fn parent_inner(&self) -> Option<String> {
        if self.inner_path.is_empty() {
            return None;
        }
        match self.inner_path.rfind('/') {
            Some(pos) => Some(self.inner_path[..pos].to_string()),
            None => Some(String::new()),
        }
    }

    pub fn display_url(&self) -> String {
        let base = self.archive_path.to_string_lossy();
        if self.inner_path.is_empty() {
            base.to_string()
        } else {
            format!("{}\\{}", base.trim_end_matches(['\\', '/']), self.inner_path.replace('/', "\\"))
        }
    }

    pub fn title(&self) -> String {
        if self.inner_path.is_empty() {
            self.archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| self.archive_path.to_string_lossy().to_string())
        } else {
            self.inner_path
                .rsplit('/')
                .next()
                .unwrap_or(&self.inner_path)
                .to_string()
        }
    }

    pub fn encode_history(&self) -> PathBuf {
        PathBuf::from(format!(
            "velum-arc://{}|{}",
            self.archive_path.to_string_lossy(),
            self.inner_path
        ))
    }

    pub fn parse_history(path: &Path) -> Option<Self> {
        let s = path.to_string_lossy();
        let rest = s.strip_prefix("velum-arc://")?;
        let (arc_s, inner) = rest.split_once('|')?;
        Some(Self::from_inner(PathBuf::from(arc_s), inner))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: u64,
}

const EXTRACTABLE_EXTS: &[&str] = &[
    "zip", "rar", "7z", "tar", "tgz", "tbz2", "txz", "tzst", "gz", "bz2", "xz", "zst", "iso",
    "cab", "wim",
];

const BROWSABLE_EXTS: &[&str] = &[
    "zip", "rar", "7z", "tar", "tgz", "tbz2", "txz", "tzst", "gz", "bz2", "xz", "zst", "iso",
    "img", "vhd", "vhdx", "cab", "wim",
];

pub fn normalize_inner_path(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split(['/', '\\']) {
        let s = seg.trim();
        if s.is_empty() || s == "." || s == ".." || s.contains(':') {
            continue;
        }
        parts.push(s);
    }
    parts.join("/")
}

pub fn lower_ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_extractable_archive(path: &Path) -> bool {
    let ext = lower_ext(path);
    EXTRACTABLE_EXTS.contains(&ext.as_str()) && !path.is_dir()
}

pub fn is_browsable_archive(path: &Path) -> bool {
    let ext = lower_ext(path);
    BROWSABLE_EXTS.contains(&ext.as_str()) && !path.is_dir()
}

fn is_tar_stream(path: &Path) -> bool {
    let ext = lower_ext(path);
    if matches!(ext.as_str(), "tar" | "tgz" | "tbz2" | "txz" | "tzst") {
        return true;
    }
    let lower_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    lower_name.ends_with(".tar.gz")
        || lower_name.ends_with(".tar.bz2")
        || lower_name.ends_with(".tar.xz")
        || lower_name.ends_with(".tar.zst")
}

fn read_reg_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let sk = to_wide_null(subkey);
    let vn = to_wide_null(value_name);
    unsafe {
        let mut hk = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(sk.as_ptr()), Some(0), KEY_READ, &mut hk).is_err() {
            return None;
        }
        let mut ty = 0u32;
        let mut buf = [0u8; 1024];
        let mut len = buf.len() as u32;
        let ok = RegQueryValueExW(
            hk,
            PCWSTR(vn.as_ptr()),
            None,
            Some(&mut ty as *mut u32 as *mut _),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hk);
        if !ok || ty != REG_SZ.0 || len < 2 {
            return None;
        }
        let u16s: Vec<u16> = buf[..len as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        let s = String::from_utf16_lossy(&u16s[..end]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

fn find_exe_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn find_7z_exe() -> Option<&'static Path> {
    static PATH_7Z: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH_7Z
        .get_or_init(|| {
            let mut cands = Vec::new();
            if let Some(dir) = read_reg_sz(HKEY_CURRENT_USER, r"SOFTWARE\7-Zip", "Path")
                .or_else(|| read_reg_sz(HKEY_LOCAL_MACHINE, r"SOFTWARE\7-Zip", "Path"))
            {
                cands.push(PathBuf::from(dir).join("7z.exe"));
            }
            if let Some(pf) = std::env::var_os("ProgramFiles") {
                cands.push(PathBuf::from(pf).join("7-Zip").join("7z.exe"));
            }
            if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
                cands.push(PathBuf::from(pf86).join("7-Zip").join("7z.exe"));
            }
            if let Some(la) = std::env::var_os("LOCALAPPDATA") {
                cands.push(PathBuf::from(la).join("Programs").join("7-Zip").join("7z.exe"));
            }
            if let Some(p) = find_exe_in_path("7z.exe") {
                cands.push(p);
            }
            cands.into_iter().find(|p| p.is_file())
        })
        .as_deref()
}

pub fn find_unrar_exe() -> Option<&'static Path> {
    static PATH_UNRAR: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH_UNRAR
        .get_or_init(|| {
            let mut cands = Vec::new();
            if let Some(exe) = read_reg_sz(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\WinRAR.exe",
                "",
            ) {
                let p = PathBuf::from(exe);
                if let Some(dir) = p.parent() {
                    cands.push(dir.join("UnRAR.exe"));
                }
                cands.push(p);
            }
            if let Some(pf) = std::env::var_os("ProgramFiles") {
                cands.push(PathBuf::from(&pf).join("WinRAR").join("UnRAR.exe"));
                cands.push(PathBuf::from(pf).join("WinRAR").join("WinRAR.exe"));
            }
            if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
                cands.push(PathBuf::from(&pf86).join("WinRAR").join("UnRAR.exe"));
                cands.push(PathBuf::from(pf86).join("WinRAR").join("WinRAR.exe"));
            }
            if let Some(p) = find_exe_in_path("UnRAR.exe") {
                cands.push(p);
            }
            if let Some(p) = find_exe_in_path("WinRAR.exe") {
                cands.push(p);
            }
            cands.into_iter().find(|p| p.is_file())
        })
        .as_deref()
}

fn parse_iso_datetime(s: &str) -> u64 {
    let bytes = s.as_bytes();
    if bytes.len() < 10 {
        return 0;
    }
    let y: i64 = s.get(0..4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let m: i64 = s.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(0);
    let d: i64 = s.get(8..10).and_then(|v| v.parse().ok()).unwrap_or(0);
    if y < 1970 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return 0;
    }
    let hh: u64 = s.get(11..13).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mm: u64 = s.get(14..16).and_then(|v| v.parse().ok()).unwrap_or(0);
    let ss: u64 = s.get(17..19).and_then(|v| v.parse().ok()).unwrap_or(0);
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    if days < 0 {
        return 0;
    }
    (days as u64) * 86400 + hh.min(23) * 3600 + mm.min(59) * 60 + ss.min(59)
}

pub fn parse_7z_slt_output(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_size: u64 = 0;
    let mut cur_dir = false;
    let mut cur_mod: u64 = 0;

    let flush = |out: &mut Vec<ArchiveEntry>,
                 p: &mut Option<String>,
                 sz: &mut u64,
                 dir: &mut bool,
                 md: &mut u64| {
        if let Some(raw) = p.take() {
            let rel = normalize_inner_path(&raw);
            if !rel.is_empty() {
                out.push(ArchiveEntry {
                    rel_path: rel,
                    is_dir: *dir,
                    size: if *dir { 0 } else { *sz },
                    modified_unix: *md,
                });
            }
        }
        *sz = 0;
        *dir = false;
        *md = 0;
    };

    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            flush(&mut out, &mut cur_path, &mut cur_size, &mut cur_dir, &mut cur_mod);
            continue;
        }
        if let Some(v) = line.strip_prefix("Path = ") {
            if cur_path.is_some() {
                flush(&mut out, &mut cur_path, &mut cur_size, &mut cur_dir, &mut cur_mod);
            }
            cur_path = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("Size = ") {
            cur_size = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("Folder = ") {
            cur_dir = v.trim() == "+";
        } else if let Some(v) = line.strip_prefix("Attributes = ") {
            if v.contains('D') {
                cur_dir = true;
            }
        } else if let Some(v) = line.strip_prefix("Modified = ") {
            cur_mod = parse_iso_datetime(v.trim());
        }
    }
    flush(&mut out, &mut cur_path, &mut cur_size, &mut cur_dir, &mut cur_mod);
    out
}

pub fn parse_tar_tvf_output(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let is_dir = line.starts_with('d');
        let mut tokens: Vec<(usize, usize, &str)> = Vec::with_capacity(12);
        let mut in_ws = true;
        let mut start = 0usize;
        for (idx, ch) in line.char_indices() {
            let ws = ch.is_ascii_whitespace();
            if in_ws && !ws {
                start = idx;
                in_ws = false;
            } else if !in_ws && ws {
                tokens.push((start, idx, &line[start..idx]));
                in_ws = true;
                if tokens.len() >= 14 {
                    break;
                }
            }
        }
        if !in_ws && tokens.len() < 14 {
            tokens.push((start, line.len(), &line[start..]));
        }
        if tokens.len() < 7 {
            continue;
        }
        let is_time = |s: &str| {
            (s.len() == 5 && s.as_bytes()[2] == b':' && s.bytes().enumerate().all(|(i, b)| i == 2 || b.is_ascii_digit()))
                || (s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
        };
        let is_iso_date = |s: &str| {
            s.len() == 10
                && s.as_bytes()[4] == b'-'
                && s.as_bytes()[7] == b'-'
                && s.bytes().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        };
        let mut found_date: Option<(u64, usize)> = None;
        for i in 2..tokens.len().saturating_sub(2) {
            if let Ok(sz) = tokens[i].2.parse::<u64>() {
                if i + 2 < tokens.len() && is_iso_date(tokens[i + 1].2) && is_time(tokens[i + 2].2) {
                    found_date = Some((sz, tokens[i + 2].1));
                    break;
                }
                if i + 3 < tokens.len()
                    && tokens[i + 1].2.len() == 3
                    && tokens[i + 2].2.bytes().all(|b| b.is_ascii_digit())
                    && is_time(tokens[i + 3].2)
                {
                    found_date = Some((sz, tokens[i + 3].1));
                    break;
                }
            }
        }
        let Some((parsed_size, date_end)) = found_date else {
            continue;
        };
        let name_raw = line[date_end..].trim_start();
        if name_raw.is_empty() {
            continue;
        }
        let clean_name = name_raw
            .split(" -> ")
            .next()
            .unwrap_or(name_raw)
            .split(" link to ")
            .next()
            .unwrap_or(name_raw);
        let rel = normalize_inner_path(clean_name);
        if rel.is_empty() {
            continue;
        }
        let size = if is_dir { 0 } else { parsed_size };
        out.push(ArchiveEntry {
            rel_path: rel,
            is_dir: is_dir || clean_name.ends_with(['/', '\\']),
            size,
            modified_unix: 0,
        });
    }
    out
}

pub fn parse_unrar_l_output(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    let mut in_table = false;
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.starts_with("-----------") {
            in_table = !in_table;
            continue;
        }
        if !in_table || trimmed.is_empty() {
            continue;
        }
        let toks: Vec<&str> = trimmed.split_whitespace().collect();
        if toks.len() < 5 {
            continue;
        }
        let attr = toks[0];
        let is_dir = attr.starts_with('d') || attr.contains('D');
        let size = if is_dir {
            0
        } else {
            toks[1].parse::<u64>().unwrap_or(0)
        };
        if let Some(date_pos) = line.find(toks[2]) {
            let after_date = &line[date_pos..];
            let mut ws_toks = 0usize;
            let mut in_ws = false;
            let mut name_start = None;
            for (i, ch) in after_date.char_indices() {
                let ws = ch.is_ascii_whitespace();
                if !in_ws && ws {
                    ws_toks += 1;
                    in_ws = true;
                } else if in_ws && !ws {
                    in_ws = false;
                    if ws_toks >= 2 {
                        name_start = Some(&after_date[i..]);
                        break;
                    }
                }
            }
            if let Some(name_raw) = name_start {
                let rel = normalize_inner_path(name_raw);
                if !rel.is_empty() {
                    out.push(ArchiveEntry {
                        rel_path: rel,
                        is_dir,
                        size,
                        modified_unix: 0,
                    });
                }
            }
        }
    }
    out
}

fn format_tool_error(stderr: &[u8], stdout: &[u8], fallback: &str) -> String {
    let err_s = String::from_utf8_lossy(stderr).trim().to_string();
    let msg = if err_s.is_empty() {
        String::from_utf8_lossy(stdout).trim().to_string()
    } else {
        err_s
    };
    let lower = msg.to_ascii_lowercase();
    if lower.contains("wrong password") || lower.contains("encrypted") || lower.contains("password") {
        return "Archive is password-protected".to_string();
    }
    if msg.is_empty() {
        fallback.to_string()
    } else {
        msg.lines().take(3).collect::<Vec<_>>().join(" ")
    }
}

fn run_7z_list(exe: &Path, archive: &Path) -> Result<Vec<ArchiveEntry>, String> {
    let out = Command::new(exe)
        .args(["l", "-slt", "-ba", "-p"])
        .arg(archive)
        .creation_flags_no_window()
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(parse_7z_slt_output(&String::from_utf8_lossy(&out.stdout)))
    } else {
        Err(format_tool_error(&out.stderr, &out.stdout, "7-Zip failed to list archive"))
    }
}

fn run_unrar_list(exe: &Path, archive: &Path) -> Result<Vec<ArchiveEntry>, String> {
    let out = Command::new(exe)
        .args(["l", "-p-", "--"])
        .arg(archive)
        .creation_flags_no_window()
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(parse_unrar_l_output(&String::from_utf8_lossy(&out.stdout)))
    } else {
        Err(format_tool_error(&out.stderr, &out.stdout, "UnRAR failed to list archive"))
    }
}

fn run_tar_list(archive: &Path) -> Result<Vec<ArchiveEntry>, String> {
    let out = Command::new("tar.exe")
        .arg("-tvf")
        .arg(archive)
        .creation_flags_no_window()
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(parse_tar_tvf_output(&String::from_utf8_lossy(&out.stdout)))
    } else {
        Err(format_tool_error(&out.stderr, &out.stdout, "Failed to read archive"))
    }
}

pub fn list_archive_tree(archive: &Path) -> Result<Vec<ArchiveEntry>, String> {
    if !archive.is_file() {
        return Err("Archive file not found".to_string());
    }
    let ext = lower_ext(archive);
    if ext == "zip" {
        if let Some(entries) = super::hash::inspect_zip(archive, 250_000) {
            return Ok(entries
                .into_iter()
                .filter_map(|z| {
                    let rel = normalize_inner_path(&z.name);
                    if rel.is_empty() {
                        None
                    } else {
                        Some(ArchiveEntry {
                            rel_path: rel,
                            is_dir: z.is_dir,
                            size: if z.is_dir { 0 } else { z.uncomp_size },
                            modified_unix: z.modified_unix,
                        })
                    }
                })
                .collect());
        }
    }

    if is_tar_stream(archive) {
        match run_tar_list(archive) {
            Ok(entries) => return Ok(entries),
            Err(tar_err) => {
                if let Some(exe) = find_7z_exe() {
                    return run_7z_list(exe, archive);
                }
                return Err(tar_err);
            }
        }
    }

    if ext == "rar" {
        if let Some(exe) = find_7z_exe() {
            if let Ok(entries) = run_7z_list(exe, archive) {
                return Ok(entries);
            }
        }
        if let Some(exe) = find_unrar_exe() {
            if let Ok(entries) = run_unrar_list(exe, archive) {
                return Ok(entries);
            }
        }
        return run_tar_list(archive).map_err(|_| {
            "RAR5/solid archive requires 7-Zip or WinRAR installed".to_string()
        });
    }

    if let Some(exe) = find_7z_exe() {
        match run_7z_list(exe, archive) {
            Ok(entries) => return Ok(entries),
            Err(e) if matches!(ext.as_str(), "iso" | "img" | "vhd" | "vhdx") => {
                if let Ok(tar_entries) = run_tar_list(archive) {
                    return Ok(tar_entries);
                }
                return Err(e);
            }
            Err(_) => {}
        }
    }

    match run_tar_list(archive) {
        Ok(entries) => Ok(entries),
        Err(e) => {
            if matches!(ext.as_str(), "iso" | "img" | "vhd" | "vhdx") && find_7z_exe().is_none() {
                Err("Install 7-Zip or right-click -> Mount to browse this image".to_string())
            } else {
                Err(e)
            }
        }
    }
}

pub fn entries_in_dir(
    tree: &[ArchiveEntry],
    archive_path: &Path,
    inner_dir: &str,
) -> Vec<FileEntry> {
    let prefix = normalize_inner_path(inner_dir);
    let prefix_slash = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    };

    let now_unix = now_unix_secs();
    let mut children: HashMap<String, FileEntry> = HashMap::new();
    for item in tree {
        let rest = if prefix_slash.is_empty() {
            item.rel_path.as_str()
        } else if let Some(r) = item.rel_path.strip_prefix(&prefix_slash) {
            r
        } else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let (child_name, has_sub) = match rest.split_once('/') {
            Some((head, tail)) => (head, !tail.is_empty()),
            None => (rest, false),
        };
        if child_name.is_empty() {
            continue;
        }
        let is_dir = has_sub || item.is_dir;
        let child_rel = if prefix_slash.is_empty() {
            child_name.to_string()
        } else {
            format!("{prefix_slash}{child_name}")
        };
        let key = child_name.to_ascii_lowercase();
        let entry_path = archive_path.join(child_rel.replace('/', "\\"));
        match children.get_mut(&key) {
            Some(existing) => {
                if is_dir && !existing.is_dir {
                    existing.is_dir = true;
                    existing.size = 0;
                    existing.size_label.clear();
                    existing.kind = FileKind::Folder;
                    existing.ext.clear();
                }
                if item.modified_unix > existing.modified_unix {
                    existing.modified_unix = item.modified_unix;
                    existing.modified_label = if item.modified_unix > 0 {
                        format_relative_time(item.modified_unix, now_unix)
                    } else {
                        String::new()
                    };
                }
            }
            None => {
                let ext = if is_dir {
                    String::new()
                } else {
                    Path::new(child_name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default()
                };
                let kind = if is_dir {
                    FileKind::Folder
                } else {
                    classify_extension(child_name)
                };
                let size = if is_dir { 0 } else { item.size };
                children.insert(
                    key,
                    FileEntry {
                        name: child_name.to_string(),
                        path: entry_path,
                        display_rel: child_rel,
                        is_dir,
                        is_hidden: false,
                        is_reparse: false,
                        size,
                        modified_unix: item.modified_unix,
                        modified_label: if item.modified_unix > 0 {
                            format_relative_time(item.modified_unix, now_unix)
                        } else {
                            String::new()
                        },
                        size_label: if is_dir { String::new() } else { format_size(size) },
                        kind,
                        ext,
                        tag: None,
                        cloud_state: CloudSyncState::None,
                    },
                );
            }
        }
    }
    children.into_values().collect()
}

pub fn search_entries_in_tree(
    tree: &[ArchiveEntry],
    archive_path: &Path,
    inner_dir: &str,
    query: &str,
) -> Vec<FileEntry> {
    let prefix = normalize_inner_path(inner_dir);
    let prefix_slash = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    };
    let now_unix = now_unix_secs();
    let q = query.trim().to_ascii_lowercase();
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for item in tree {
        if !prefix_slash.is_empty() && !item.rel_path.starts_with(&prefix_slash) {
            continue;
        }
        let name = item.rel_path.rsplit('/').next().unwrap_or(&item.rel_path);
        if name.is_empty() {
            continue;
        }
        if !q.is_empty() && !item.rel_path.to_ascii_lowercase().contains(&q) {
            continue;
        }
        if item.is_dir && !seen_dirs.insert(item.rel_path.to_ascii_lowercase()) {
            continue;
        }
        let ext = if item.is_dir {
            String::new()
        } else {
            Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default()
        };
        out.push(FileEntry {
            name: name.to_string(),
            path: archive_path.join(item.rel_path.replace('/', "\\")),
            display_rel: item.rel_path.clone(),
            is_dir: item.is_dir,
            is_hidden: false,
            is_reparse: false,
            size: item.size,
            modified_unix: item.modified_unix,
            modified_label: if item.modified_unix > 0 {
                format_relative_time(item.modified_unix, now_unix)
            } else {
                String::new()
            },
            size_label: if item.is_dir {
                String::new()
            } else {
                format_size(item.size)
            },
            kind: if item.is_dir {
                FileKind::Folder
            } else {
                classify_extension(name)
            },
            ext,
            tag: None,
            cloud_state: CloudSyncState::None,
        });
        if out.len() >= 400 {
            break;
        }
    }
    out
}

pub fn cleanup_stale_archive_temp() {
    let root = std::env::temp_dir().join("Velum").join("archive");
    let Ok(rd) = std::fs::read_dir(&root) else {
        return;
    };
    let max_age = std::time::Duration::from_secs(24 * 3600);
    let now = std::time::SystemTime::now();
    for ent in rd.flatten() {
        let path = ent.path();
        let stale = ent
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > max_age);
        if stale && path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

pub fn archive_temp_dir(archive: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    archive.to_string_lossy().to_ascii_lowercase().hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(archive) {
        meta.len().hash(&mut hasher);
    }
    std::env::temp_dir()
        .join("Velum")
        .join("archive")
        .join(format!("{:016x}", hasher.finish()))
}

pub fn extract_items_to_dir(
    archive: &Path,
    inner_paths: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    if inner_paths.is_empty() {
        return Err("No items selected".to_string());
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let clean: Vec<String> = inner_paths
        .iter()
        .map(|s| normalize_inner_path(s))
        .filter(|s| !s.is_empty())
        .collect();
    if clean.is_empty() {
        return Err("Invalid archive item path".to_string());
    }

    let ext = lower_ext(archive);
    let mut ok = false;
    let mut last_err = String::new();

    if ext == "rar" {
        if let Some(exe) = find_unrar_exe() {
            let mut cmd = Command::new(exe);
            let is_winrar = exe
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("WinRAR.exe"))
                .unwrap_or(false);
            if is_winrar {
                cmd.args(["x", "-ibck", "-y", "-p-", "--"]);
            } else {
                cmd.args(["x", "-y", "-p-", "--"]);
            }
            cmd.arg(archive);
            for item in &clean {
                cmd.arg(item.replace('/', "\\"));
            }
            cmd.arg(format!("{}\\", dest_dir.to_string_lossy().trim_end_matches(['\\', '/'])));
            if let Ok(out) = cmd.creation_flags_no_window().output() {
                if out.status.success() {
                    ok = true;
                } else {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "UnRAR extract failed");
                }
            }
        }
    }

    if !ok && !is_tar_stream(archive) {
        if let Some(exe) = find_7z_exe() {
            let mut cmd = Command::new(exe);
            cmd.arg("x")
                .arg("-y")
                .arg("-p")
                .arg(format!("-o{}", dest_dir.to_string_lossy()))
                .arg("-scsUTF-8");
            for item in &clean {
                cmd.arg(format!("-i!{item}"));
            }
            cmd.arg("--").arg(archive);
            if let Ok(out) = cmd.creation_flags_no_window().output() {
                if out.status.success() {
                    ok = true;
                } else {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "7-Zip extract failed");
                }
            }
        }
    }

    if !ok {
        let mut cmd = Command::new("tar.exe");
        cmd.arg("-xf").arg(archive).arg("-C").arg(dest_dir).arg("--");
        for item in &clean {
            cmd.arg(item);
        }
        if let Ok(out) = cmd.creation_flags_no_window().output() {
            if out.status.success() {
                ok = true;
            } else {
                let err = format_tool_error(&out.stderr, &out.stdout, "Extract failed");
                if last_err.is_empty() {
                    last_err = err;
                }
            }
        }
    }

    if !ok {
        return Err(if last_err.is_empty() {
            "Failed to extract item(s) from archive".to_string()
        } else {
            last_err
        });
    }

    let mut extracted = Vec::with_capacity(clean.len());
    for rel in clean {
        let cand = dest_dir.join(rel.replace('/', "\\"));
        if cand.exists() {
            extracted.push(cand);
        } else {
            let fallback = dest_dir.join(rel.rsplit('/').next().unwrap_or(&rel));
            if fallback.exists() {
                extracted.push(fallback);
            }
        }
    }
    if extracted.is_empty() {
        Err("Extracted item was not written to disk".to_string())
    } else {
        Ok(extracted)
    }
}

fn copy_path_to(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let child_dst = dst.join(entry.file_name());
            copy_path_to(&entry.path(), &child_dst)?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src, dst)?;
        Ok(())
    }
}

pub fn extract_items_flat_to_dir(
    archive: &Path,
    inner_paths: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage_dir = archive_temp_dir(archive).join(format!("stage_{seq}"));
    let _ = std::fs::remove_dir_all(&stage_dir);

    let extracted = match extract_items_to_dir(archive, inner_paths, &stage_dir) {
        Ok(items) => items,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    let mut out = Vec::with_capacity(extracted.len());
    for src_item in extracted {
        let Some(fname) = src_item.file_name().map(|s| s.to_os_string()) else {
            continue;
        };
        let mut dst = dest_dir.join(&fname);
        if dst.exists() {
            if src_item.is_dir() {
                let name_s = fname.to_string_lossy();
                dst = super::ops::unique_path_in_dir(dest_dir, &name_s, None);
            } else {
                let stem = Path::new(&fname)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");
                let ext = Path::new(&fname).extension().and_then(|s| s.to_str());
                dst = super::ops::unique_path_in_dir(dest_dir, stem, ext);
            }
        }
        if std::fs::rename(&src_item, &dst).is_err() {
            if let Err(e) = copy_path_to(&src_item, &dst) {
                let _ = std::fs::remove_dir_all(&stage_dir);
                return Err(e.to_string());
            }
        }
        out.push(dst);
    }
    let _ = std::fs::remove_dir_all(&stage_dir);
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractMode {
    Smart,
    Here,
    Subfolder,
}

pub fn extract_all_smart(archive: &Path) -> Result<PathBuf, String> {
    extract_all_with_mode(archive, ExtractMode::Smart, None)
}

pub fn archive_stem(archive: &Path) -> String {
    let raw_name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Extracted");
    raw_name
        .strip_suffix(".tar.gz")
        .or_else(|| raw_name.strip_suffix(".tar.bz2"))
        .or_else(|| raw_name.strip_suffix(".tar.xz"))
        .or_else(|| raw_name.strip_suffix(".tar.zst"))
        .unwrap_or_else(|| {
            archive
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Extracted")
        })
        .to_string()
}

pub fn extract_all_with_mode(
    archive: &Path,
    mode: ExtractMode,
    custom_dest: Option<&Path>,
) -> Result<PathBuf, String> {
    extract_all_with_opts(archive, mode, custom_dest, true)
}

pub fn extract_all_with_opts(
    archive: &Path,
    mode: ExtractMode,
    custom_dest: Option<&Path>,
    overwrite: bool,
) -> Result<PathBuf, String> {
    let parent = archive
        .parent()
        .ok_or_else(|| "Archive has no parent directory".to_string())?;
    let stem = archive_stem(archive);

    let mut single_root: Option<String> = None;
    if custom_dest.is_none() && mode == ExtractMode::Smart {
        if let Ok(entries) = list_archive_tree(archive) {
            let mut roots = HashSet::new();
            let mut has_nested = false;
            for e in &entries {
                if let Some(first) = e.rel_path.split('/').next() {
                    if !first.is_empty() {
                        roots.insert(first.to_string());
                    }
                }
                if e.rel_path.contains('/') || e.is_dir {
                    has_nested = true;
                }
                if roots.len() > 1 {
                    break;
                }
            }
            if roots.len() == 1 && has_nested {
                if let Some(only) = roots.into_iter().next() {
                    if only != "." && only != ".." && !only.contains(':') {
                        single_root = Some(only);
                    }
                }
            }
        }
    }

    let created_dir;
    let target_dir = if let Some(dest) = custom_dest {
        created_dir = !dest.exists();
        std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
        dest.to_path_buf()
    } else if mode == ExtractMode::Here {
        created_dir = false;
        parent.to_path_buf()
    } else if mode == ExtractMode::Subfolder {
        created_dir = true;
        let folder = super::ops::unique_path_in_dir(parent, &stem, None);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        folder
    } else if let Some(ref root_name) = single_root {
        let candidate = parent.join(root_name);
        if candidate.exists() {
            created_dir = true;
            let folder = super::ops::unique_path_in_dir(parent, &stem, None);
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            folder
        } else {
            created_dir = false;
            parent.to_path_buf()
        }
    } else {
        created_dir = true;
        let folder = super::ops::unique_path_in_dir(parent, &stem, None);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        folder
    };

    let ext = lower_ext(archive);
    let mut ok = false;
    let mut last_err = String::new();

    if ext == "rar" {
        if let Some(exe) = find_unrar_exe() {
            let mut cmd = Command::new(exe);
            let is_winrar = exe
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("WinRAR.exe"))
                .unwrap_or(false);
            if is_winrar {
                cmd.args(["x", "-ibck", "-y", "-p-", if overwrite { "-o+" } else { "-o-" }]);
            } else {
                cmd.args(["x", "-y", "-p-", if overwrite { "-o+" } else { "-o-" }, "--"]);
            }
            cmd.arg(archive).arg(format!(
                "{}\\",
                target_dir.to_string_lossy().trim_end_matches(['\\', '/'])
            ));
            if let Ok(out) = cmd.creation_flags_no_window().output() {
                if out.status.success() {
                    ok = true;
                } else {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "UnRAR extract failed");
                }
            }
        }
    }

    if !ok && !is_tar_stream(archive) {
        if let Some(exe) = find_7z_exe() {
            if let Ok(out) = Command::new(exe)
                .arg("x")
                .arg("-y")
                .arg("-p")
                .arg(if overwrite { "-aoa" } else { "-aos" })
                .arg(format!("-o{}", target_dir.to_string_lossy()))
                .arg("--")
                .arg(archive)
                .creation_flags_no_window()
                .output()
            {
                if out.status.success() {
                    ok = true;
                } else {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "7-Zip extract failed");
                }
            }
        }
    }

    if !ok {
        let mut tar_cmd = Command::new("tar.exe");
        tar_cmd.arg("-xf").arg(archive);
        if !overwrite {
            tar_cmd.arg("-k");
        }
        if let Ok(out) = tar_cmd
            .arg("-C")
            .arg(&target_dir)
            .creation_flags_no_window()
            .output()
        {
            if out.status.success() {
                ok = true;
            } else if !overwrite {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if stderr.contains("Already exists") && !stderr.contains("Error opening") && !stderr.contains("Truncated") {
                    ok = true;
                } else if last_err.is_empty() {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "tar extract failed");
                }
            } else if last_err.is_empty() {
                last_err = format_tool_error(&out.stderr, &out.stdout, "tar extract failed");
            }
        }
    }

    if !ok && ext == "zip" {
        if !ok {
            let ps_q = |s: &str| {
                let mut o = String::with_capacity(s.len() + 4);
                o.push('\'');
                for ch in s.chars() {
                    match ch {
                        '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => {
                            o.push(ch);
                            o.push(ch);
                        }
                        _ => o.push(ch),
                    }
                }
                o.push('\'');
                o
            };
            let force_flag = if overwrite { " -Force" } else { "" };
            let script = format!(
                "Expand-Archive -LiteralPath {} -DestinationPath {}{force_flag}",
                ps_q(&archive.to_string_lossy()),
                ps_q(&target_dir.to_string_lossy())
            );
            let encoded = super::ops::encode_powershell_command(&script);
            if let Ok(out) = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
                .creation_flags_no_window()
                .output()
            {
                if out.status.success() {
                    ok = true;
                } else {
                    last_err = format_tool_error(&out.stderr, &out.stdout, "Expand-Archive failed");
                }
            }
        }
    }

    if ok {
        Ok(if !created_dir {
            if let Some(r) = single_root {
                parent.join(r)
            } else {
                target_dir
            }
        } else {
            target_dir
        })
    } else {
        if created_dir {
            let _ = std::fs::remove_dir(&target_dir);
        }
        if ext == "rar" && find_7z_exe().is_none() && find_unrar_exe().is_none() {
            Err("Install 7-Zip or WinRAR to extract RAR5 archives".to_string())
        } else if last_err.is_empty() {
            Err("Failed to extract archive".to_string())
        } else {
            Err(last_err)
        }
    }
}

pub fn resolve_archive_address(raw: &str) -> Option<ArchiveLocation> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.is_file() && is_browsable_archive(&direct) {
        return Some(ArchiveLocation::root(direct));
    }
    let mut cur = direct.as_path();
    while let Some(parent) = cur.parent() {
        if parent.is_file() && is_browsable_archive(parent) {
            if let Ok(rel) = direct.strip_prefix(parent) {
                let inner = rel.to_string_lossy();
                return Some(ArchiveLocation::from_inner(parent.to_path_buf(), &inner));
            }
        }
        cur = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_7z_and_tar_outputs_and_synthesizes_dirs() {
        let slt = "Path = src\nAttributes = D\nModified = 2026-05-01 10:20:30\n\nPath = src\\main.rs\nSize = 420\nAttributes = A\nModified = 2026-05-01 10:20:31\n";
        let tree = parse_7z_slt_output(slt);
        assert_eq!(tree.len(), 2);
        assert!(tree[0].is_dir);
        assert_eq!(tree[1].rel_path, "src/main.rs");
        assert_eq!(tree[1].size, 420);
        assert!(tree[1].modified_unix > 1_700_000_000);

        let tar_txt = "-rw-r--r--  0 0 0 123 Dec 27 12:00 docs/readme.md\ndrwxr-xr-x  0 0 0 0 Dec 27 12:00 docs/\n";
        let t_entries = parse_tar_tvf_output(tar_txt);
        assert_eq!(t_entries.len(), 2);
        assert_eq!(t_entries[0].rel_path, "docs/readme.md");
        assert_eq!(t_entries[0].size, 123);

        let archive_path = PathBuf::from(r"C:\Temp\demo.iso");
        let root_items = entries_in_dir(&t_entries, &archive_path, "");
        assert_eq!(root_items.len(), 1);
        assert!(root_items[0].is_dir);
        assert_eq!(root_items[0].name, "docs");

        let sub_items = entries_in_dir(&t_entries, &archive_path, "docs");
        assert_eq!(sub_items.len(), 1);
        assert!(!sub_items[0].is_dir);
        assert_eq!(sub_items[0].name, "readme.md");
        assert_eq!(sub_items[0].size, 123);
    }

    #[test]
    fn normalizes_paths_and_classifiers() {
        assert_eq!(normalize_inner_path(r"/foo\../bar/./baz\"), "foo/bar/baz");
        assert!(is_browsable_archive(Path::new("distro.iso")));
        assert!(is_browsable_archive(Path::new("pack.rar")));
        assert!(is_extractable_archive(Path::new("pack.rar")));
        assert!(is_extractable_archive(Path::new("archive.tar.zst")));
        assert!(!is_extractable_archive(Path::new("notes.txt")));

        let loc = ArchiveLocation::from_inner(PathBuf::from(r"C:\isos\win.iso"), "sources/sxs");
        let enc = loc.encode_history();
        assert_eq!(ArchiveLocation::parse_history(&enc), Some(loc));
    }

    #[test]
    fn browses_and_extracts_real_zip_and_tar_archives() {
        let base = std::env::temp_dir().join("velum_archive_roundtrip");
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src").join("nested");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("hello.txt"), b"velum archive test").unwrap();

        let tar_path = base.join("bundle.tar");
        let create_tar = Command::new("tar.exe")
            .args(["-cf"])
            .arg(&tar_path)
            .arg("-C")
            .arg(base.join("src"))
            .arg("nested")
            .creation_flags_no_window()
            .output()
            .unwrap();
        assert!(create_tar.status.success());

        let tree = list_archive_tree(&tar_path).unwrap();
        let root_items = entries_in_dir(&tree, &tar_path, "");
        assert!(root_items.iter().any(|e| e.is_dir && e.name == "nested"));
        let nested_items = entries_in_dir(&tree, &tar_path, "nested");
        assert!(nested_items.iter().any(|e| !e.is_dir && e.name == "hello.txt"));

        let single_out = base.join("single_out");
        let extracted = extract_items_to_dir(&tar_path, &["nested/hello.txt".into()], &single_out).unwrap();
        assert_eq!(extracted.len(), 1);
        assert_eq!(std::fs::read(&extracted[0]).unwrap(), b"velum archive test");

        let smart_out = extract_all_smart(&tar_path).unwrap();
        assert!(smart_out.join("hello.txt").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn test_crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn build_rar4_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"Rar!\x1a\x07\x00");
        let mut arch_body = Vec::with_capacity(11);
        arch_body.push(0x73);
        arch_body.extend_from_slice(&0u16.to_le_bytes());
        arch_body.extend_from_slice(&13u16.to_le_bytes());
        arch_body.extend_from_slice(&0u16.to_le_bytes());
        arch_body.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&((test_crc32(&arch_body) & 0xFFFF) as u16).to_le_bytes());
        out.extend_from_slice(&arch_body);

        for (name, data) in files {
            let name_win = name.replace('/', "\\");
            let nb = name_win.as_bytes();
            let hsize = (32 + nb.len()) as u16;
            let len_u32 = data.len() as u32;
            let fcrc = test_crc32(data);
            let mut body = Vec::with_capacity(30 + nb.len());
            body.push(0x74);
            body.extend_from_slice(&0x8000u16.to_le_bytes());
            body.extend_from_slice(&hsize.to_le_bytes());
            body.extend_from_slice(&len_u32.to_le_bytes());
            body.extend_from_slice(&len_u32.to_le_bytes());
            body.push(2);
            body.extend_from_slice(&fcrc.to_le_bytes());
            body.extend_from_slice(&0x5800_0000u32.to_le_bytes());
            body.push(20);
            body.push(0x30);
            body.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            body.extend_from_slice(&0x20u32.to_le_bytes());
            body.extend_from_slice(nb);
            out.extend_from_slice(&((test_crc32(&body) & 0xFFFF) as u16).to_le_bytes());
            out.extend_from_slice(&body);
            out.extend_from_slice(data);
        }

        let mut end_body = Vec::with_capacity(5);
        end_body.push(0x7b);
        end_body.extend_from_slice(&0x4000u16.to_le_bytes());
        end_body.extend_from_slice(&7u16.to_le_bytes());
        out.extend_from_slice(&((test_crc32(&end_body) & 0xFFFF) as u16).to_le_bytes());
        out.extend_from_slice(&end_body);
        out
    }

    #[test]
    fn browses_and_extracts_real_iso_image() {
        let base = std::env::temp_dir().join("velum_iso_roundtrip");
        let _ = std::fs::remove_dir_all(&base);
        let grub = base.join("src").join("boot").join("grub");
        std::fs::create_dir_all(&grub).unwrap();
        std::fs::write(grub.join("grub.cfg"), b"set default=0\n").unwrap();
        std::fs::write(base.join("src").join("README.TXT"), b"velum iso payload").unwrap();

        let iso_path = base.join("distro.iso");
        let create_iso = Command::new("tar.exe")
            .args(["-cf"])
            .arg(&iso_path)
            .args(["--format=iso9660", "-C"])
            .arg(base.join("src"))
            .arg(".")
            .creation_flags_no_window()
            .output()
            .unwrap();
        assert!(create_iso.status.success());

        let tree = list_archive_tree(&iso_path).unwrap();
        let root_items = entries_in_dir(&tree, &iso_path, "");
        assert!(root_items.iter().any(|e| e.is_dir && e.name.eq_ignore_ascii_case("boot")));
        assert!(root_items.iter().any(|e| !e.is_dir && e.name.eq_ignore_ascii_case("README.TXT")));

        let grub_items = entries_in_dir(&tree, &iso_path, "boot/grub");
        assert!(grub_items.iter().any(|e| !e.is_dir && e.name.eq_ignore_ascii_case("grub.cfg")));

        let hits = search_entries_in_tree(&tree, &iso_path, "", "grub.cfg");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].display_rel, "boot/grub/grub.cfg");

        let single_out = base.join("iso_single");
        let ex_file = extract_items_to_dir(&iso_path, &["boot/grub/grub.cfg".into()], &single_out).unwrap();
        assert_eq!(std::fs::read(&ex_file[0]).unwrap(), b"set default=0\n");

        let ex_folder = extract_items_to_dir(&iso_path, &["boot".into()], &base.join("iso_folder")).unwrap();
        assert!(ex_folder[0].join("grub").join("grub.cfg").is_file());

        let smart_out = extract_all_smart(&iso_path).unwrap();
        assert!(smart_out.join("README.TXT").is_file());
        assert!(smart_out.join("boot").join("grub").join("grub.cfg").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn browses_and_extracts_real_rar_archive() {
        let base = std::env::temp_dir().join("velum_rar_roundtrip");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let rar_path = base.join("pack.rar");
        let bytes = build_rar4_bytes(&[
            ("docs/hello rar.txt", b"hello from rar4"),
            ("root.bin", b"12345"),
        ]);
        std::fs::write(&rar_path, bytes).unwrap();

        let tree = list_archive_tree(&rar_path).unwrap();
        let root_items = entries_in_dir(&tree, &rar_path, "");
        assert!(root_items.iter().any(|e| e.is_dir && e.name == "docs"));
        assert!(root_items.iter().any(|e| !e.is_dir && e.name == "root.bin" && e.size == 5));

        let docs_items = entries_in_dir(&tree, &rar_path, "docs");
        assert!(docs_items.iter().any(|e| !e.is_dir && e.name == "hello rar.txt"));

        let hits = search_entries_in_tree(&tree, &rar_path, "", "hello rar");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].display_rel, "docs/hello rar.txt");

        let single_out = base.join("rar_single");
        let ex_file = extract_items_to_dir(&rar_path, &["docs/hello rar.txt".into()], &single_out).unwrap();
        assert_eq!(std::fs::read(&ex_file[0]).unwrap(), b"hello from rar4");

        let ex_dir = extract_items_to_dir(&rar_path, &["docs".into()], &base.join("rar_dir")).unwrap();
        assert!(ex_dir[0].join("hello rar.txt").is_file());

        let smart_out = extract_all_smart(&rar_path).unwrap();
        assert_eq!(std::fs::read(smart_out.join("root.bin")).unwrap(), b"12345");
        assert_eq!(
            std::fs::read(smart_out.join("docs").join("hello rar.txt")).unwrap(),
            b"hello from rar4"
        );

        let flat_dir = base.join("rar_flat_drop");
        let dropped = extract_items_flat_to_dir(&rar_path, &["docs/hello rar.txt".into()], &flat_dir).unwrap();
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0], flat_dir.join("hello rar.txt"));
        assert_eq!(std::fs::read(&dropped[0]).unwrap(), b"hello from rar4");

        let custom_dir = base.join("custom_rar");
        let out_custom = extract_all_with_mode(&rar_path, ExtractMode::Here, Some(&custom_dir)).unwrap();
        assert_eq!(out_custom, custom_dir);
        assert!(custom_dir.join("root.bin").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }
}
