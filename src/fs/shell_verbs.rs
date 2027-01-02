use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded, unbounded};
use parking_lot::RwLock;
use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{
    ECS_DISABLED, ECS_HIDDEN, ExtractIconExW, IExplorerCommand, IShellItem, IShellItemArray,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromShellItem, SHDefExtractIconW,
    SHLoadIndirectString, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON, SW_SHOWNORMAL};
use windows::core::{GUID, PCWSTR, PWSTR, w};

use crate::platform::{post_wake, to_wide_null};

pub const VERB_DIR: u8 = 1 << 0;
pub const VERB_BG: u8 = 1 << 1;
pub const VERB_DRIVE: u8 = 1 << 2;
pub const VERB_FILE: u8 = 1 << 3;

#[derive(Clone, Debug)]
pub enum ShellVerbTarget {
    Directory(PathBuf),
    Background(PathBuf),
    Drive(PathBuf),
    File(PathBuf),
}

impl ShellVerbTarget {
    pub fn path(&self) -> &PathBuf {
        match self {
            Self::Directory(p) | Self::Background(p) | Self::Drive(p) | Self::File(p) => p,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ShellVerbHandler {
    ExplorerCommand { clsid: GUID, fallback_exe: Option<PathBuf> },
    RegistryCommand { template: String },
}

#[derive(Clone, Debug)]
pub struct ShellVerb {
    pub id: String,
    pub label: String,
    pub icon_key: String,
    pub icon_spec: Option<String>,
    pub target_mask: u8,
    pub extensions: Vec<String>,
    pub handler: ShellVerbHandler,
}

const COM_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1000);
const COM_INVOKE_TIMEOUT: Duration = Duration::from_millis(2500);

fn guid_to_u128(g: &GUID) -> u128 {
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&g.data1.to_be_bytes());
    bytes[4..6].copy_from_slice(&g.data2.to_be_bytes());
    bytes[6..8].copy_from_slice(&g.data3.to_be_bytes());
    bytes[8..16].copy_from_slice(&g.data4);
    u128::from_be_bytes(bytes)
}

struct BrokenClsidRegistry {
    broken_clsids: RwLock<HashSet<u128>>,
}

impl BrokenClsidRegistry {
    fn new() -> Self {
        Self {
            broken_clsids: RwLock::new(HashSet::new()),
        }
    }

    fn is_broken(&self, clsid: &GUID) -> bool {
        self.broken_clsids.read().contains(&guid_to_u128(clsid))
    }

    fn mark_broken(&self, clsid: &GUID) {
        self.broken_clsids.write().insert(guid_to_u128(clsid));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.broken_clsids.read().len()
    }
}

fn broken_clsid_registry() -> &'static BrokenClsidRegistry {
    static BROKEN_CLSIDS: OnceLock<BrokenClsidRegistry> = OnceLock::new();
    BROKEN_CLSIDS.get_or_init(BrokenClsidRegistry::new)
}

enum ComExecResult<T> {
    Ok(T),
    TimedOut,
    Panicked,
}

fn run_bounded_sta<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> ComExecResult<T> {
    let (tx, rx) = bounded(1);
    std::thread::spawn(move || {
        let _com = super::init_sta();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let _ = tx.send(res);
    });
    match rx.recv_timeout(timeout) {
        Ok(Ok(val)) => ComExecResult::Ok(val),
        Ok(Err(_)) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
            ComExecResult::Panicked
        }
        Err(crossbeam_channel::RecvTimeoutError::Timeout) => ComExecResult::TimedOut,
    }
}

enum WorkerCmd {
    Invoke {
        handler: ShellVerbHandler,
        path: PathBuf,
    },
}

pub struct ShellVerbEngine {
    pub catalog: Arc<RwLock<Vec<ShellVerb>>>,
    tx: Sender<WorkerCmd>,
}

const SHELL_VERBS_CACHE_MAGIC: &[u8; 8] = b"VLMVRB1\0";
const SHELL_VERBS_CACHE_VERSION: u32 = 1;
const SHELL_VERBS_MAX_ENTRIES: usize = 512;

fn shell_verbs_cache_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Velum")
        .join("shell_verbs_v1.bin")
}

fn write_cache_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u32::MAX as usize) as u32;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&bytes[..len as usize]);
}

fn write_cache_opt_str(buf: &mut Vec<u8>, opt: Option<&str>) {
    match opt {
        Some(s) => {
            buf.push(1);
            write_cache_str(buf, s);
        }
        None => buf.push(0),
    }
}

fn read_cache_u8(data: &[u8], pos: &mut usize) -> Option<u8> {
    let b = *data.get(*pos)?;
    *pos += 1;
    Some(b)
}

fn read_cache_u16(data: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = data.get(*pos..*pos + 2)?;
    *pos += 2;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_cache_u32(data: &[u8], pos: &mut usize) -> Option<u32> {
    let slice = data.get(*pos..*pos + 4)?;
    *pos += 4;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_cache_str(data: &[u8], pos: &mut usize) -> Option<String> {
    let len = read_cache_u32(data, pos)? as usize;
    if len > 65_536 {
        return None;
    }
    let slice = data.get(*pos..pos.checked_add(len)?)?;
    *pos += len;
    std::str::from_utf8(slice).ok().map(|s| s.to_string())
}

fn read_cache_opt_str(data: &[u8], pos: &mut usize) -> Option<Option<String>> {
    let tag = read_cache_u8(data, pos)?;
    match tag {
        0 => Some(None),
        1 => read_cache_str(data, pos).map(Some),
        _ => None,
    }
}

pub(crate) fn load_shell_verbs_cache_from(path: &Path) -> Vec<ShellVerb> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() < 16 || meta.len() > 4 * 1024 * 1024 {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    if bytes.len() < 16 || &bytes[0..8] != SHELL_VERBS_CACHE_MAGIC {
        return Vec::new();
    }
    let mut pos = 8usize;
    let Some(version) = read_cache_u32(&bytes, &mut pos) else {
        return Vec::new();
    };
    if version != SHELL_VERBS_CACHE_VERSION {
        return Vec::new();
    }
    let Some(count) = read_cache_u32(&bytes, &mut pos) else {
        return Vec::new();
    };
    let count = count as usize;
    if count > SHELL_VERBS_MAX_ENTRIES {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(id) = read_cache_str(&bytes, &mut pos) else {
            return Vec::new();
        };
        let Some(label) = read_cache_str(&bytes, &mut pos) else {
            return Vec::new();
        };
        let Some(icon_key) = read_cache_str(&bytes, &mut pos) else {
            return Vec::new();
        };
        let Some(icon_spec) = read_cache_opt_str(&bytes, &mut pos) else {
            return Vec::new();
        };
        let Some(target_mask) = read_cache_u8(&bytes, &mut pos) else {
            return Vec::new();
        };
        let Some(ext_count) = read_cache_u16(&bytes, &mut pos) else {
            return Vec::new();
        };
        let ext_count = ext_count as usize;
        if ext_count > 256 {
            return Vec::new();
        }
        let mut extensions = Vec::with_capacity(ext_count);
        for _ in 0..ext_count {
            let Some(ext) = read_cache_str(&bytes, &mut pos) else {
                return Vec::new();
            };
            extensions.push(ext);
        }
        let Some(kind) = read_cache_u8(&bytes, &mut pos) else {
            return Vec::new();
        };
        let handler = match kind {
            0 => {
                let Some(d1) = read_cache_u32(&bytes, &mut pos) else {
                    return Vec::new();
                };
                let Some(d2) = read_cache_u16(&bytes, &mut pos) else {
                    return Vec::new();
                };
                let Some(d3) = read_cache_u16(&bytes, &mut pos) else {
                    return Vec::new();
                };
                let Some(d4_slice) = bytes.get(pos..pos + 8) else {
                    return Vec::new();
                };
                pos += 8;
                let mut d4 = [0u8; 8];
                d4.copy_from_slice(d4_slice);
                let Some(fallback_str) = read_cache_opt_str(&bytes, &mut pos) else {
                    return Vec::new();
                };
                ShellVerbHandler::ExplorerCommand {
                    clsid: GUID::from_values(d1, d2, d3, d4),
                    fallback_exe: fallback_str.map(PathBuf::from),
                }
            }
            1 => {
                let Some(template) = read_cache_str(&bytes, &mut pos) else {
                    return Vec::new();
                };
                ShellVerbHandler::RegistryCommand { template }
            }
            _ => return Vec::new(),
        };
        out.push(ShellVerb {
            id,
            label,
            icon_key,
            icon_spec,
            target_mask,
            extensions,
            handler,
        });
    }
    out
}

pub(crate) fn save_shell_verbs_cache_to(path: &Path, verbs: &[ShellVerb]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let capped = &verbs[..verbs.len().min(SHELL_VERBS_MAX_ENTRIES)];
    let mut buf = Vec::with_capacity(16 + capped.len() * 128);
    buf.extend_from_slice(SHELL_VERBS_CACHE_MAGIC);
    buf.extend_from_slice(&SHELL_VERBS_CACHE_VERSION.to_le_bytes());
    buf.extend_from_slice(&(capped.len() as u32).to_le_bytes());
    for v in capped {
        write_cache_str(&mut buf, &v.id);
        write_cache_str(&mut buf, &v.label);
        write_cache_str(&mut buf, &v.icon_key);
        write_cache_opt_str(&mut buf, v.icon_spec.as_deref());
        buf.push(v.target_mask);
        let ext_len = v.extensions.len().min(256) as u16;
        buf.extend_from_slice(&ext_len.to_le_bytes());
        for ext in &v.extensions[..ext_len as usize] {
            write_cache_str(&mut buf, ext);
        }
        match &v.handler {
            ShellVerbHandler::ExplorerCommand { clsid, fallback_exe } => {
                buf.push(0);
                buf.extend_from_slice(&clsid.data1.to_le_bytes());
                buf.extend_from_slice(&clsid.data2.to_le_bytes());
                buf.extend_from_slice(&clsid.data3.to_le_bytes());
                buf.extend_from_slice(&clsid.data4);
                let fb = fallback_exe.as_ref().map(|p| p.to_string_lossy().into_owned());
                write_cache_opt_str(&mut buf, fb.as_deref());
            }
            ShellVerbHandler::RegistryCommand { template } => {
                buf.push(1);
                write_cache_str(&mut buf, template);
            }
        }
    }
    let tmp = path.with_extension("bin.tmp");
    if std::fs::write(&tmp, &buf).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

impl ShellVerbEngine {
    pub fn new() -> Self {
        let catalog = Arc::new(RwLock::new(Vec::new()));
        let (tx, rx) = unbounded::<WorkerCmd>();
        let cat_bg = Arc::clone(&catalog);

        std::thread::spawn(move || {
            let _com = super::init_sta();
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    WorkerCmd::Invoke { handler, path } => {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            invoke_verb_sta(&handler, &path);
                        }));
                    }
                }
            }
        });

        std::thread::spawn(move || {
            let cached = load_shell_verbs_cache_from(&shell_verbs_cache_path());
            let has_cached = !cached.is_empty();
            if has_cached {
                *cat_bg.write() = cached;
                post_wake();
                std::thread::sleep(std::time::Duration::from_millis(180));
            }
            let discovered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                discover_all_shell_verbs()
            }))
            .unwrap_or_default();
            save_shell_verbs_cache_to(&shell_verbs_cache_path(), &discovered);
            *cat_bg.write() = discovered;
            post_wake();
        });

        Self { catalog, tx }
    }

    pub fn invoke(&self, verb: &ShellVerb, path: PathBuf) {
        let _ = self.tx.send(WorkerCmd::Invoke {
            handler: verb.handler.clone(),
            path,
        });
    }

    pub fn verbs_for_target(&self, target: &ShellVerbTarget) -> Vec<ShellVerb> {
        let guard = self.catalog.read();
        let (need_mask, ext_lower) = match target {
            ShellVerbTarget::Directory(_) => (VERB_DIR, None),
            ShellVerbTarget::Background(_) => (VERB_BG, None),
            ShellVerbTarget::Drive(_) => (VERB_DRIVE, None),
            ShellVerbTarget::File(p) => (
                VERB_FILE,
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{}", e.to_ascii_lowercase())),
            ),
        };
        let registry = broken_clsid_registry();

        let mut out: Vec<ShellVerb> = guard
            .iter()
            .filter(|v| {
                if let ShellVerbHandler::ExplorerCommand {
                    clsid,
                    fallback_exe: None,
                } = &v.handler
                {
                    if registry.is_broken(clsid) {
                        return false;
                    }
                }
                if (v.target_mask & need_mask) == 0 {
                    return false;
                }
                if need_mask == VERB_FILE && !v.extensions.is_empty() {
                    return ext_lower
                        .as_ref()
                        .map(|ext| v.extensions.iter().any(|allowed| allowed == ext || allowed == "*"))
                        .unwrap_or(false);
                }
                true
            })
            .cloned()
            .collect();

        out.sort_by(|a, b| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()));
        out.truncate(8);
        out
    }
}

fn discover_all_shell_verbs() -> Vec<ShellVerb> {
    let (packaged, registry) = std::thread::scope(|s| {
        let reg_handle = s.spawn(discover_registry_verbs);
        let packaged = discover_packaged_explorer_verbs();
        let registry = reg_handle.join().unwrap_or_default();
        (packaged, registry)
    });

    let mut map: HashMap<String, ShellVerb> = HashMap::new();

    for verb in packaged {
        merge_verb(&mut map, verb);
    }

    for verb in registry {
        merge_verb(&mut map, verb);
    }

    let mut list: Vec<ShellVerb> = map.into_values().collect();
    list.sort_by(|a, b| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()));
    list
}

fn merge_verb(map: &mut HashMap<String, ShellVerb>, v: ShellVerb) {
    let key = v.label.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    if let Some(existing) = map.get_mut(&key) {
        existing.target_mask |= v.target_mask;
        for ext in v.extensions {
            if !existing.extensions.contains(&ext) {
                existing.extensions.push(ext);
            }
        }
        if existing.icon_spec.is_none() && v.icon_spec.is_some() {
            existing.icon_spec = v.icon_spec;
        }
    } else {
        map.insert(key, v);
    }
}

struct PackagedDecl {
    clsid: GUID,
    clsid_str: String,
    target_mask: u8,
    extensions: Vec<String>,
    fallback_logo: Option<PathBuf>,
    fallback_exe: Option<PathBuf>,
}

struct ProbeRequest {
    decl_idx: usize,
    clsid: GUID,
    target_mask: u8,
    extensions: Vec<String>,
}

struct ProbeResponse {
    slot_id: usize,
    decl_idx: usize,
    active_mask: u8,
    title: Option<String>,
    icon_spec: Option<String>,
    clsid_failed: bool,
}

fn spawn_sta_probe_slot(
    slot_id: usize,
    sample_dir: PathBuf,
    sample_drive: PathBuf,
    sample_file: PathBuf,
    done_tx: Sender<ProbeResponse>,
) -> Sender<ProbeRequest> {
    let (req_tx, req_rx) = bounded::<ProbeRequest>(1);
    std::thread::spawn(move || {
        let _com = super::init_sta();
        let arr_dir = shell_item_array_for_path(&sample_dir);
        let arr_drive = shell_item_array_for_path(&sample_drive);
        let arr_file = shell_item_array_for_path(&sample_file);

        while let Ok(req) = req_rx.recv() {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let Ok(cmd): Result<IExplorerCommand, _> =
                    (unsafe { CoCreateInstance(&req.clsid, None, CLSCTX_ALL) })
                else {
                    return ProbeResponse {
                        slot_id,
                        decl_idx: req.decl_idx,
                        active_mask: 0,
                        title: None,
                        icon_spec: None,
                        clsid_failed: true,
                    };
                };

                let mut active_mask = 0u8;
                let mut best_arr: Option<&IShellItemArray> = None;

                if (req.target_mask & VERB_DIR) != 0 {
                    if let Some(ref arr) = arr_dir {
                        if is_cmd_visible(&cmd, arr) {
                            active_mask |= VERB_DIR;
                            best_arr.get_or_insert(arr);
                        }
                    }
                }
                if (req.target_mask & VERB_BG) != 0 {
                    if let Some(ref arr) = arr_dir {
                        if is_cmd_visible(&cmd, arr) {
                            active_mask |= VERB_BG;
                            best_arr.get_or_insert(arr);
                        }
                    }
                }
                if (req.target_mask & VERB_DRIVE) != 0 {
                    if let Some(ref arr) = arr_drive {
                        if is_cmd_visible(&cmd, arr) {
                            active_mask |= VERB_DRIVE;
                            best_arr.get_or_insert(arr);
                        }
                    }
                }
                if (req.target_mask & VERB_FILE) != 0 {
                    if !req.extensions.is_empty() && !req.extensions.iter().any(|e| e == "*") {
                        active_mask |= VERB_FILE;
                        if best_arr.is_none() {
                            best_arr = arr_file.as_ref().or(arr_dir.as_ref());
                        }
                    } else if let Some(ref arr) = arr_file {
                        if is_cmd_visible(&cmd, arr) {
                            active_mask |= VERB_FILE;
                            best_arr.get_or_insert(arr);
                        }
                    }
                }

                if active_mask == 0 {
                    return ProbeResponse {
                        slot_id,
                        decl_idx: req.decl_idx,
                        active_mask: 0,
                        title: None,
                        icon_spec: None,
                        clsid_failed: false,
                    };
                }

                let probe_arr = best_arr.or(arr_dir.as_ref()).or(arr_file.as_ref());
                let title = get_cmd_title(&cmd, probe_arr);
                let icon_spec = if title.is_some() {
                    get_cmd_icon(&cmd, probe_arr)
                } else {
                    None
                };

                ProbeResponse {
                    slot_id,
                    decl_idx: req.decl_idx,
                    active_mask,
                    title,
                    icon_spec,
                    clsid_failed: false,
                }
            }));

            let resp = outcome.unwrap_or(ProbeResponse {
                slot_id,
                decl_idx: req.decl_idx,
                active_mask: 0,
                title: None,
                icon_spec: None,
                clsid_failed: true,
            });
            if done_tx.send(resp).is_err() {
                break;
            }
        }
    });
    req_tx
}

fn discover_packaged_explorer_verbs() -> Vec<ShellVerb> {
    discover_packaged_explorer_verbs_with(broken_clsid_registry())
}

fn discover_packaged_explorer_verbs_with(registry: &BrokenClsidRegistry) -> Vec<ShellVerb> {
    let mut decls_by_clsid: HashMap<String, PackagedDecl> = HashMap::new();

    unsafe {
        let mut h_pkgs = HKEY::default();
        let sub = w!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages");
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub, Some(0), KEY_READ, &mut h_pkgs).is_ok() {
            let mut idx = 0u32;
            loop {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                if RegEnumKeyExW(
                    h_pkgs,
                    idx,
                    Some(PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    None,
                    None,
                    None,
                )
                .is_err()
                {
                    break;
                }
                idx += 1;
                let pkg_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                if let Some(root_str) = read_reg_string(
                    HKEY_CURRENT_USER,
                    &format!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages\\{pkg_name}"),
                    "PackageRootFolder",
                ) {
                    let root = PathBuf::from(root_str);
                    let pf = std::env::var_os("ProgramFiles")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
                    let manifest_path = {
                        let p1 = root.join("AppxManifest.xml");
                        if p1.is_file() {
                            p1
                        } else {
                            pf.join("WindowsApps")
                                .join(&pkg_name)
                                .join("AppxManifest.xml")
                        }
                    };
                    if let Ok(xml) = std::fs::read_to_string(&manifest_path) {
                        if xml.contains("FileExplorerContextMenus") || xml.contains("fileExplorerContextMenus") {
                            parse_appx_context_menus(&xml, &root, &mut decls_by_clsid);
                        }
                    }
                }
            }
            let _ = RegCloseKey(h_pkgs);
        }
    }

    if decls_by_clsid.is_empty() {
        return Vec::new();
    }

    let win_root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let sys_drive = std::env::var_os("SystemDrive")
        .map(|d| format!("{}\\", d.to_string_lossy().trim_end_matches(['\\', '/'])))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    let sample_dir = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| win_root.join("System32"));
    let sample_drive = sys_drive;
    let sample_file = win_root.join(r"System32\notepad.exe");

    let decls: Vec<PackagedDecl> = decls_by_clsid
        .into_values()
        .filter(|d| !registry.is_broken(&d.clsid))
        .collect();
    if decls.is_empty() {
        return Vec::new();
    }

    let worker_count = decls.len().min(6);
    let (done_tx, done_rx) = unbounded::<ProbeResponse>();
    let mut slot_txs: Vec<Sender<ProbeRequest>> = (0..worker_count)
        .map(|slot_id| {
            spawn_sta_probe_slot(
                slot_id,
                sample_dir.clone(),
                sample_drive.clone(),
                sample_file.clone(),
                done_tx.clone(),
            )
        })
        .collect();
    let mut in_flight: Vec<Option<(usize, Instant)>> = vec![None; worker_count];
    let mut next_decl = 0usize;
    let mut active_count = 0usize;

    let dispatch_slot = |slot_id: usize,
                         next_decl: &mut usize,
                         slot_txs: &mut Vec<Sender<ProbeRequest>>,
                         in_flight: &mut Vec<Option<(usize, Instant)>>,
                         active_count: &mut usize| {
        while *next_decl < decls.len() {
            let idx = *next_decl;
            *next_decl += 1;
            let decl = &decls[idx];
            if registry.is_broken(&decl.clsid) {
                continue;
            }
            let req = ProbeRequest {
                decl_idx: idx,
                clsid: decl.clsid,
                target_mask: decl.target_mask,
                extensions: decl.extensions.clone(),
            };
            if slot_txs[slot_id].send(req).is_ok() {
                in_flight[slot_id] = Some((idx, Instant::now()));
                *active_count += 1;
                return;
            }
            slot_txs[slot_id] = spawn_sta_probe_slot(
                slot_id,
                sample_dir.clone(),
                sample_drive.clone(),
                sample_file.clone(),
                done_tx.clone(),
            );
            registry.mark_broken(&decl.clsid);
        }
    };

    for slot_id in 0..worker_count {
        dispatch_slot(
            slot_id,
            &mut next_decl,
            &mut slot_txs,
            &mut in_flight,
            &mut active_count,
        );
    }

    let mut out = Vec::new();
    while active_count > 0 {
        let now = Instant::now();
        let wait_dur = in_flight
            .iter()
            .flatten()
            .map(|&(_, started)| COM_DISCOVERY_TIMEOUT.saturating_sub(now.saturating_duration_since(started)))
            .min()
            .unwrap_or(COM_DISCOVERY_TIMEOUT);

        match done_rx.recv_timeout(wait_dur) {
            Ok(resp) => {
                let slot_id = resp.slot_id;
                let expected = in_flight
                    .get(slot_id)
                    .and_then(|s| *s)
                    .map(|(d, _)| d == resp.decl_idx)
                    .unwrap_or(false);
                if !expected {
                    continue;
                }
                in_flight[slot_id] = None;
                active_count -= 1;

                let decl = &decls[resp.decl_idx];
                if resp.clsid_failed {
                    registry.mark_broken(&decl.clsid);
                } else if resp.active_mask != 0 {
                    if let Some(title) = resp.title {
                        let label = strip_mnemonic(&title);
                        if !label.is_empty() && !is_ignored_verb_label(&label) {
                            let icon_spec = resp.icon_spec.or_else(|| {
                                decl.fallback_logo
                                    .as_ref()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .or_else(|| {
                                        decl.fallback_exe
                                            .as_ref()
                                            .map(|p| p.to_string_lossy().into_owned())
                                    })
                            });
                            let id = format!("pkg:{}", decl.clsid_str);
                            let icon_key = format!("verb:{id}");
                            out.push(ShellVerb {
                                id,
                                label,
                                icon_key,
                                icon_spec,
                                target_mask: resp.active_mask,
                                extensions: decl.extensions.clone(),
                                handler: ShellVerbHandler::ExplorerCommand {
                                    clsid: decl.clsid,
                                    fallback_exe: decl.fallback_exe.clone(),
                                },
                            });
                        }
                    }
                }

                dispatch_slot(
                    slot_id,
                    &mut next_decl,
                    &mut slot_txs,
                    &mut in_flight,
                    &mut active_count,
                );
            }
            Err(_) => {
                let check_now = Instant::now();
                for slot_id in 0..worker_count {
                    if let Some((decl_idx, started)) = in_flight[slot_id] {
                        if check_now.saturating_duration_since(started) >= COM_DISCOVERY_TIMEOUT {
                            registry.mark_broken(&decls[decl_idx].clsid);
                            in_flight[slot_id] = None;
                            active_count -= 1;
                            slot_txs[slot_id] = spawn_sta_probe_slot(
                                slot_id,
                                sample_dir.clone(),
                                sample_drive.clone(),
                                sample_file.clone(),
                                done_tx.clone(),
                            );
                            dispatch_slot(
                                slot_id,
                                &mut next_decl,
                                &mut slot_txs,
                                &mut in_flight,
                                &mut active_count,
                            );
                        }
                    }
                }
            }
        }
    }

    out
}

fn parse_appx_context_menus(
    xml: &str,
    root: &Path,
    decls: &mut HashMap<String, PackagedDecl>,
) {
    let fallback_logo = extract_xml_tag_text(xml, "Logo")
        .map(|rel| root.join(rel.replace('/', "\\")))
        .filter(|p| p.is_file());
    let fallback_exe = extract_xml_attr(xml, "<Application", "Executable")
        .map(|rel| root.join(rel.replace('/', "\\")))
        .filter(|p| p.is_file());

    let mut rest = xml;
    while let Some(it_pos) = find_tag_start(rest, "ItemType") {
        let after_start = &rest[it_pos..];
        let Some(tag_end) = after_start.find('>') else {
            break;
        };
        let open_tag = &after_start[..tag_end];
        let item_type = extract_attr(open_tag, "Type").unwrap_or_default();

        let block = if open_tag.ends_with('/') {
            rest = &after_start[tag_end + 1..];
            continue;
        } else if let Some(close_pos) = find_closing_tag(&after_start[tag_end + 1..], "ItemType") {
            let inner = &after_start[tag_end + 1..tag_end + 1 + close_pos];
            rest = &after_start[tag_end + 1 + close_pos..];
            inner
        } else {
            rest = &after_start[tag_end + 1..];
            continue;
        };

        let (mask, ext_opt) = match item_type.to_ascii_lowercase().as_str() {
            "directory" | "folder" => (VERB_DIR, None),
            "directory\\background" => (VERB_BG, None),
            "drive" => (VERB_DRIVE, None),
            "*" => (VERB_FILE, Some("*".to_string())),
            other if other.starts_with('.') => (VERB_FILE, Some(other.to_string())),
            _ => continue,
        };

        let mut v_rest = block;
        while let Some(vp) = find_tag_start(v_rest, "Verb") {
            let v_after = &v_rest[vp..];
            let Some(v_end) = v_after.find('>') else {
                break;
            };
            let v_tag = &v_after[..v_end];
            if let Some(clsid_str) = extract_attr(v_tag, "Clsid") {
                if let Some(guid) = parse_guid(&clsid_str) {
                    let norm = clsid_str.trim().trim_matches(|c| c == '{' || c == '}').to_ascii_lowercase();
                    let entry = decls.entry(norm.clone()).or_insert_with(|| PackagedDecl {
                        clsid: guid,
                        clsid_str: norm,
                        target_mask: 0,
                        extensions: Vec::new(),
                        fallback_logo: fallback_logo.clone(),
                        fallback_exe: fallback_exe.clone(),
                    });
                    entry.target_mask |= mask;
                    if let Some(ref ext) = ext_opt {
                        if !entry.extensions.contains(ext) {
                            entry.extensions.push(ext.clone());
                        }
                    }
                }
            }
            v_rest = &v_after[v_end + 1..];
        }
    }
}

fn find_tag_start(xml: &str, local_name: &str) -> Option<usize> {
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find('<') {
        let abs = pos + rel;
        let after = &xml[abs + 1..];
        if after.starts_with('/') || after.starts_with('!') || after.starts_with('?') {
            pos = abs + 1;
            continue;
        }
        let name_end = after
            .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .unwrap_or(after.len());
        let tag_name = &after[..name_end];
        let local = tag_name.rsplit(':').next().unwrap_or(tag_name);
        if local.eq_ignore_ascii_case(local_name) {
            return Some(abs);
        }
        pos = abs + 1;
    }
    None
}

fn find_closing_tag(xml: &str, local_name: &str) -> Option<usize> {
    let mut pos = 0usize;
    while let Some(rel) = xml[pos..].find("</") {
        let abs = pos + rel;
        let after = &xml[abs + 2..];
        let name_end = after
            .find(|c: char| c.is_ascii_whitespace() || c == '>')
            .unwrap_or(after.len());
        let tag_name = &after[..name_end];
        let local = tag_name.rsplit(':').next().unwrap_or(tag_name);
        if local.eq_ignore_ascii_case(local_name) {
            return Some(abs);
        }
        pos = abs + 2;
    }
    None
}

fn extract_attr(tag: &str, attr_name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let before = rest[..eq].trim_end();
        let name_start = before
            .rfind(|c: char| c.is_ascii_whitespace() || c == '<')
            .map(|i| i + 1)
            .unwrap_or(0);
        let name = &before[name_start..];
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote == '"' || quote == '\'' {
            let val_rest = &after[1..];
            let end = val_rest.find(quote)?;
            if name.eq_ignore_ascii_case(attr_name) {
                return Some(val_rest[..end].to_string());
            }
            rest = &val_rest[end + 1..];
        } else {
            rest = after;
        }
    }
    None
}

fn extract_xml_tag_text(xml: &str, local_name: &str) -> Option<String> {
    let start = find_tag_start(xml, local_name)?;
    let after = &xml[start..];
    let gt = after.find('>')?;
    let close = find_closing_tag(&after[gt + 1..], local_name)?;
    Some(after[gt + 1..gt + 1 + close].trim().to_string())
}

fn extract_xml_attr(xml: &str, prefix: &str, attr_name: &str) -> Option<String> {
    let pos = xml.find(prefix)?;
    let end = xml[pos..].find('>')?;
    extract_attr(&xml[pos..pos + end], attr_name)
}

fn discover_registry_verbs() -> Vec<ShellVerb> {
    let sources: &[(&str, u8)] = &[
        ("Directory\\shell", VERB_DIR),
        ("Folder\\shell", VERB_DIR),
        ("Directory\\Background\\shell", VERB_BG),
        ("Drive\\shell", VERB_DRIVE),
        ("*\\shell", VERB_FILE),
    ];

    let roots = [
        (HKEY_CURRENT_USER, "Software\\Classes"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Classes"),
    ];

    let mut out = Vec::new();
    let mut seen_keys = HashSet::new();

    for &(root_key, base_prefix) in &roots {
        for &(sub_path, mask) in sources {
            let full_shell = format!("{base_prefix}\\{sub_path}");
            let full_w = to_wide_null(&full_shell);
            unsafe {
                let mut h_shell = HKEY::default();
                if RegOpenKeyExW(root_key, PCWSTR(full_w.as_ptr()), Some(0), KEY_READ, &mut h_shell).is_err() {
                    continue;
                }
                let mut idx = 0u32;
                loop {
                    let mut vbuf = [0u16; 256];
                    let mut vlen = vbuf.len() as u32;
                    if RegEnumKeyExW(
                        h_shell,
                        idx,
                        Some(PWSTR(vbuf.as_mut_ptr())),
                        &mut vlen,
                        None,
                        None,
                        None,
                        None,
                    )
                    .is_err()
                    {
                        break;
                    }
                    idx += 1;
                    let verb_key = String::from_utf16_lossy(&vbuf[..vlen as usize]);
                    if is_ignored_reg_key(&verb_key) {
                        continue;
                    }
                    let verb_path = format!("{full_shell}\\{verb_key}");
                    if has_reg_value(root_key, &verb_path, "Extended")
                        || has_reg_value(root_key, &verb_path, "ProgrammaticAccessOnly")
                        || has_reg_value(root_key, &verb_path, "LegacyDisable")
                    {
                        continue;
                    }

                    let Some(cmd_tpl) = read_reg_string(root_key, &format!("{verb_path}\\command"), "") else {
                        continue;
                    };
                    if cmd_tpl.trim().is_empty() {
                        continue;
                    }

                    let raw_lbl = read_reg_string(root_key, &verb_path, "MUIVerb")
                        .or_else(|| read_reg_string(root_key, &verb_path, ""))
                        .unwrap_or_else(|| verb_key.clone());
                    let resolved = resolve_indirect_string(&raw_lbl);
                    let label = strip_mnemonic(&resolved);
                    if label.is_empty() || is_ignored_verb_label(&label) {
                        continue;
                    }

                    let dedup_id = format!("reg:{}:{}", sub_path.to_ascii_lowercase(), label.to_ascii_lowercase());
                    if !seen_keys.insert(dedup_id) {
                        continue;
                    }

                    let icon_spec = read_reg_string(root_key, &verb_path, "Icon")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or_else(|| first_exe_from_cmd(&cmd_tpl));

                    let id = format!("reg:{sub_path}:{verb_key}");
                    let icon_key = format!("verb:{id}");
                    out.push(ShellVerb {
                        id,
                        label,
                        icon_key,
                        icon_spec,
                        target_mask: mask,
                        extensions: Vec::new(),
                        handler: ShellVerbHandler::RegistryCommand { template: cmd_tpl },
                    });
                }
                let _ = RegCloseKey(h_shell);
            }
        }
    }

    out
}

fn is_ignored_reg_key(k: &str) -> bool {
    let l = k.to_ascii_lowercase();
    matches!(
        l.as_str(),
        "open"
            | "explore"
            | "opennewprocess"
            | "opennewtab"
            | "opennewwindow"
            | "find"
            | "pintohome"
            | "updateencryptionsettings"
            | "cmd"
            | "powershell"
            | "shell"
            | "opennew"
            | "print"
            | "printto"
            | "runas"
            | "runasuser"
            | "properties"
    ) || l.contains("bde")
        || l.starts_with("change-")
        || l.starts_with("resume-")
        || l.starts_with("unlock-")
}

fn is_ignored_verb_label(lbl: &str) -> bool {
    let l = lbl.trim().to_ascii_lowercase();
    l.is_empty()
        || l == "open"
        || l == "shell"
        || l == "play"
        || l == "find"
        || l == "pin to quick access"
        || l == "open new tab"
        || l == "open in new tab"
        || l == "open in new window"
        || l.starts_with("ms-resource:")
}

fn shell_item_array_for_path(path: &Path) -> Option<IShellItemArray> {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        SHCreateShellItemArrayFromShellItem(&item).ok()
    }
}

fn is_cmd_visible(cmd: &IExplorerCommand, arr: &IShellItemArray) -> bool {
    unsafe {
        let Ok(state) = cmd.GetState(arr, true) else {
            return false;
        };
        (state & ECS_HIDDEN.0 as u32) == 0 && (state & ECS_DISABLED.0 as u32) == 0
    }
}

fn get_cmd_title(cmd: &IExplorerCommand, arr: Option<&IShellItemArray>) -> Option<String> {
    unsafe {
        let pw: PWSTR = match arr {
            Some(a) => cmd.GetTitle(a).ok()?,
            None => cmd.GetTitle(None).ok()?,
        };
        if pw.is_null() {
            return None;
        }
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const _));
        s
    }
}

fn get_cmd_icon(cmd: &IExplorerCommand, arr: Option<&IShellItemArray>) -> Option<String> {
    unsafe {
        let pw: PWSTR = match arr {
            Some(a) => cmd.GetIcon(a).ok()?,
            None => cmd.GetIcon(None).ok()?,
        };
        if pw.is_null() {
            return None;
        }
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const _));
        s.filter(|x| !x.trim().is_empty())
    }
}

enum ComInvokeOutcome {
    Invoked,
    MissingPath,
    ComFailed,
}

fn invoke_verb_sta(handler: &ShellVerbHandler, path: &Path) {
    invoke_verb_sta_with(handler, path, broken_clsid_registry());
}

fn invoke_verb_sta_with(
    handler: &ShellVerbHandler,
    path: &Path,
    registry: &BrokenClsidRegistry,
) {
    match handler {
        ShellVerbHandler::ExplorerCommand { clsid, fallback_exe } => {
            if !path.exists() {
                return;
            }
            if !registry.is_broken(clsid) {
                let clsid_copy = *clsid;
                let path_buf = path.to_path_buf();
                match run_bounded_sta(COM_INVOKE_TIMEOUT, move || {
                    let Some(arr) = shell_item_array_for_path(&path_buf) else {
                        return ComInvokeOutcome::MissingPath;
                    };
                    unsafe {
                        match CoCreateInstance::<_, IExplorerCommand>(&clsid_copy, None, CLSCTX_ALL) {
                            Ok(cmd) => {
                                if cmd.Invoke(&arr, None).is_ok() {
                                    ComInvokeOutcome::Invoked
                                } else {
                                    ComInvokeOutcome::ComFailed
                                }
                            }
                            Err(_) => ComInvokeOutcome::ComFailed,
                        }
                    }
                }) {
                    ComExecResult::Ok(ComInvokeOutcome::Invoked)
                    | ComExecResult::Ok(ComInvokeOutcome::MissingPath) => return,
                    ComExecResult::Ok(ComInvokeOutcome::ComFailed)
                    | ComExecResult::TimedOut
                    | ComExecResult::Panicked => {
                        registry.mark_broken(clsid);
                    }
                }
            }
            if let Some(exe) = fallback_exe {
                if exe.is_file() {
                    launch_exe_with_path(exe, path);
                }
            }
        }
        ShellVerbHandler::RegistryCommand { template } => {
            if template.trim().is_empty() || !path.exists() {
                return;
            }
            launch_registry_command(template, path);
        }
    }
}

fn launch_exe_with_path(exe: &Path, target: &Path) {
    let exe_w = to_wide_null(&exe.to_string_lossy());
    let arg_str = format!("\"{}\"", target.to_string_lossy());
    let arg_w = to_wide_null(&arg_str);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(arg_w.as_ptr()),
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn expand_cmd_placeholders(template: &str, target_quoted: &str) -> String {
    let mut out = String::with_capacity(template.len() + target_quoted.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' && i + 3 < bytes.len() && bytes[i + 1] == b'%' && bytes[i + 3] == b'"' {
            let c = bytes[i + 2];
            if matches!(c, b'1' | b'V' | b'v' | b'L' | b'l') {
                out.push_str(target_quoted);
                i += 4;
                continue;
            }
        }
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            let c = bytes[i + 1];
            if matches!(c, b'1' | b'V' | b'v' | b'L' | b'l') {
                out.push_str(target_quoted);
                i += 2;
                continue;
            }
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn launch_registry_command(template: &str, target: &Path) {
    let target_quoted = format!("\"{}\"", target.to_string_lossy());
    let expanded = expand_cmd_placeholders(template, &target_quoted);

    let (exe, args) = split_exe_and_args(&expanded);
    if exe.is_empty() {
        return;
    }
    let exe_w = to_wide_null(&exe);
    let args_w = to_wide_null(&args);
    let dir_str = if target.is_dir() {
        target.to_string_lossy().into_owned()
    } else {
        target
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let dir_w = to_wide_null(&dir_str);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(exe_w.as_ptr()),
            if args.is_empty() { PCWSTR::null() } else { PCWSTR(args_w.as_ptr()) },
            if dir_str.is_empty() { PCWSTR::null() } else { PCWSTR(dir_w.as_ptr()) },
            SW_SHOWNORMAL,
        );
    }
}

fn split_exe_and_args(cmd: &str) -> (String, String) {
    let s = cmd.trim();
    if let Some(after_q) = s.strip_prefix('"') {
        if let Some(end_q) = after_q.find('"') {
            return (after_q[..end_q].to_string(), after_q[end_q + 1..].trim().to_string());
        }
    }
    for (idx, ch) in s.char_indices() {
        if ch == ' ' {
            let cand = s[..idx].trim();
            if Path::new(cand).is_file() {
                return (cand.to_string(), s[idx + 1..].trim().to_string());
            }
        }
    }
    if Path::new(s).is_file() {
        return (s.to_string(), String::new());
    }
    if let Some(sp) = s.find(' ') {
        (s[..sp].to_string(), s[sp + 1..].trim().to_string())
    } else {
        (s.to_string(), String::new())
    }
}

fn first_exe_from_cmd(cmd: &str) -> Option<String> {
    let (exe, _) = split_exe_and_args(cmd);
    let cleaned = exe.trim().trim_matches('"');
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn parse_icon_spec(spec: &str) -> Option<(String, i32)> {
    let trimmed = spec.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let (raw_path, idx) = if let Some((p, idx_str)) = trimmed.rsplit_once(',') {
        if let Ok(n) = idx_str.trim().parse::<i32>() {
            (p.trim().trim_matches('"'), n)
        } else {
            (trimmed, 0)
        }
    } else {
        (trimmed, 0)
    };
    let norm_path = super::expand_env_vars(raw_path).replace('/', "\\");
    if norm_path.is_empty() {
        return None;
    }
    Some((norm_path, idx))
}

fn icon_spec_cache() -> &'static RwLock<HashMap<(String, u32), (u32, u32, Arc<[u8]>)>> {
    static CACHE: OnceLock<RwLock<HashMap<(String, u32), (u32, u32, Arc<[u8]>)>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn extract_icon_spec_bgra(spec: &str, size_px: u32) -> Option<(u32, u32, Arc<[u8]>)> {
    let (norm_path, idx) = parse_icon_spec(spec)?;
    let req_sz = size_px.clamp(16, 256);
    let cache_key = (format!("{}|{idx}", norm_path.to_ascii_lowercase()), req_sz);
    if let Some(hit) = icon_spec_cache().read().get(&cache_key) {
        return Some(hit.clone());
    }

    let decoded = if idx == 0 {
        let p = Path::new(&norm_path);
        let is_raster = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp"))
            .unwrap_or(false);
        if is_raster && p.is_file() {
            crate::gfx::decode_file_to_bgra(p, req_sz).map(|(w, h, px)| (w, h, Arc::from(px)))
        } else {
            extract_icon_spec_hicon(spec, req_sz).and_then(|hicon| {
                let d = crate::gfx::decode_hicon_to_bgra(hicon);
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
                d.map(|(w, h, px)| (w, h, Arc::from(px)))
            })
        }
    } else {
        extract_icon_spec_hicon(spec, req_sz).and_then(|hicon| {
            let d = crate::gfx::decode_hicon_to_bgra(hicon);
            unsafe {
                let _ = DestroyIcon(hicon);
            }
            d.map(|(w, h, px)| (w, h, Arc::from(px)))
        })
    }?;

    let mut guard = icon_spec_cache().write();
    if let Some(hit) = guard.get(&cache_key) {
        return Some(hit.clone());
    }
    if guard.len() < 512 {
        guard.insert(cache_key, decoded.clone());
    }
    Some(decoded)
}

pub fn extract_icon_spec_hicon(spec: &str, size_px: u32) -> Option<HICON> {
    let (norm_path, idx) = parse_icon_spec(spec)?;
    let wide = to_wide_null(&norm_path);
    let req_sz = size_px.clamp(16, 256);
    unsafe {
        let mut h_large = HICON::default();
        let mut h_small = HICON::default();
        if SHDefExtractIconW(
            PCWSTR(wide.as_ptr()),
            idx,
            0,
            Some(&mut h_large),
            Some(&mut h_small),
            req_sz,
        )
        .is_ok()
        {
            if !h_large.is_invalid() {
                if !h_small.is_invalid() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(h_small);
                }
                return Some(h_large);
            }
            if !h_small.is_invalid() {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(h_small);
            }
        }

        let count = ExtractIconExW(PCWSTR(wide.as_ptr()), idx, Some(&mut h_large), Some(&mut h_small), 1);
        if count > 0 {
            if !h_small.is_invalid() {
                if !h_large.is_invalid() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(h_small);
                    return Some(h_large);
                }
                return Some(h_small);
            }
            if !h_large.is_invalid() {
                return Some(h_large);
            }
        }
    }
    None
}

pub(crate) fn resolve_indirect_string(raw: &str) -> String {
    if !raw.trim_start().starts_with('@') {
        return raw.to_string();
    }
    let w_in = to_wide_null(raw.trim());
    let mut out_buf = [0u16; MAX_PATH as usize];
    unsafe {
        if SHLoadIndirectString(PCWSTR(w_in.as_ptr()), &mut out_buf, None).is_ok() {
            let len = out_buf.iter().position(|&c| c == 0).unwrap_or(out_buf.len());
            let decoded = String::from_utf16_lossy(&out_buf[..len]);
            if !decoded.trim().is_empty() {
                return decoded;
            }
        }
    }
    raw.to_string()
}

fn strip_mnemonic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s
        .trim()
        .trim_matches(|c| c == '{' || c == '}')
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
    if hex.len() != 32 {
        return None;
    }
    let data1 = u32::from_str_radix(&hex[0..8], 16).ok()?;
    let data2 = u16::from_str_radix(&hex[8..12], 16).ok()?;
    let data3 = u16::from_str_radix(&hex[12..16], 16).ok()?;
    let mut data4 = [0u8; 8];
    for i in 0..8 {
        data4[i] = u8::from_str_radix(&hex[16 + i * 2..18 + i * 2], 16).ok()?;
    }
    Some(GUID::from_values(data1, data2, data3, data4))
}

fn read_reg_string(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let sub_w = to_wide_null(subkey);
    let val_w = to_wide_null(value_name);
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    unsafe {
        if RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            if value_name.is_empty() { PCWSTR::null() } else { PCWSTR(val_w.as_ptr()) },
            RRF_RT_REG_SZ | windows::Win32::System::Registry::RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
        .is_ok()
        {
            let u16_len = ((bytes as usize) / 2).min(buf.len());
            let end = buf[..u16_len].iter().position(|&c| c == 0).unwrap_or(u16_len);
            let s = String::from_utf16_lossy(&buf[..end]);
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn has_reg_value(root: HKEY, subkey: &str, value_name: &str) -> bool {
    let sub_w = to_wide_null(subkey);
    let val_w = to_wide_null(value_name);
    unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            windows::Win32::System::Registry::RRF_RT_ANY,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_appx_context_menus_and_strips_mnemonics() {
        let xml = r#"
<Package>
  <Properties><Logo>resources\logo.png</Logo></Properties>
  <Extensions>
    <desktop4:FileExplorerContextMenus>
      <desktop4:ItemType Type="Directory">
        <desktop4:Verb Id="OpenWithZed" Clsid="6a1f6b13-3b82-48a1-9e06-7bb0a6d0bffd" />
      </desktop4:ItemType>
      <desktop4:ItemType Type="*">
        <desktop4:Verb Id="OpenWithZed" Clsid="6a1f6b13-3b82-48a1-9e06-7bb0a6d0bffd" />
      </desktop4:ItemType>
    </desktop4:FileExplorerContextMenus>
  </Extensions>
</Package>"#;
        let mut map = HashMap::new();
        parse_appx_context_menus(xml, Path::new("C:\\Fake"), &mut map);
        let entry = map.get("6a1f6b13-3b82-48a1-9e06-7bb0a6d0bffd").expect("Zed CLSID parsed");
        assert_eq!(entry.target_mask, VERB_DIR | VERB_FILE);
        assert_eq!(entry.extensions, vec!["*"]);
        assert_eq!(strip_mnemonic("Open w&ith Z&ed"), "Open with Zed");
        assert_eq!(strip_mnemonic("Foo && Bar"), "Foo & Bar");

        let (exe, args) = split_exe_and_args(r#""C:\Program Files\Git\git-bash.exe" --cd="C:\Repo""#);
        assert_eq!(exe, r"C:\Program Files\Git\git-bash.exe");
        assert_eq!(args, r#"--cd="C:\Repo""#);

        let expanded = expand_cmd_placeholders(r#"app.exe "%V" %1"#, r#""C:\100%Visual\a%1.txt""#);
        assert_eq!(expanded, r#"app.exe "C:\100%Visual\a%1.txt" "C:\100%Visual\a%1.txt""#);
    }

    #[test]
    fn broken_clsid_tracking_and_nonexistent_path_handler_safety() {
        let registry = BrokenClsidRegistry::new();
        let bogus_clsid = parse_guid("11111111-2222-3333-4444-555555555555").unwrap();
        assert!(!registry.is_broken(&bogus_clsid));

        let missing_path = std::env::temp_dir().join(format!(
            "velum_missing_verb_target_{}_nonexistent.txt",
            std::process::id()
        ));
        let handler_no_fallback = ShellVerbHandler::ExplorerCommand {
            clsid: bogus_clsid,
            fallback_exe: Some(PathBuf::from(r"C:\__velum_nonexistent__\missing_app.exe")),
        };
        invoke_verb_sta_with(&handler_no_fallback, &missing_path, &registry);
        assert!(!registry.is_broken(&bogus_clsid));
        assert_eq!(registry.len(), 0);

        let dir = std::env::temp_dir().join(format!("velum_verb_safety_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real_file = dir.join("probe.txt");
        std::fs::write(&real_file, b"ok").unwrap();

        invoke_verb_sta_with(&handler_no_fallback, &real_file, &registry);
        assert!(registry.is_broken(&bogus_clsid));
        assert_eq!(registry.len(), 1);

        invoke_verb_sta_with(&handler_no_fallback, &real_file, &registry);
        assert_eq!(registry.len(), 1);

        invoke_verb_sta_with(
            &ShellVerbHandler::RegistryCommand {
                template: String::new(),
            },
            &real_file,
            &registry,
        );
        invoke_verb_sta_with(
            &ShellVerbHandler::RegistryCommand {
                template: r#""C:\__velum_nonexistent__\missing.exe" "%1""#.to_string(),
            },
            &missing_path,
            &registry,
        );

        let panicked = run_bounded_sta(Duration::from_millis(500), || -> () {
            panic!("simulated shell extension panic");
        });
        assert!(matches!(panicked, ComExecResult::Panicked));

        let timed_out = run_bounded_sta(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_millis(120));
        });
        assert!(matches!(timed_out, ComExecResult::TimedOut));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_verbs_cache_roundtrip_and_icon_spec_cache() {
        let dir = std::env::temp_dir().join(format!("velum_verb_cache_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache_file = dir.join("shell_verbs_v1.bin");

        assert!(load_shell_verbs_cache_from(&cache_file).is_empty());

        let clsid = parse_guid("6a1f6b13-3b82-48a1-9e06-7bb0a6d0bffd").unwrap();
        let sample = vec![
            ShellVerb {
                id: "pkg:zed".to_string(),
                label: "Open with Zed".to_string(),
                icon_key: "verb:pkg:zed".to_string(),
                icon_spec: Some(r"C:\Tools\zed.exe,0".to_string()),
                target_mask: VERB_DIR | VERB_FILE,
                extensions: vec!["*".to_string(), ".rs".to_string()],
                handler: ShellVerbHandler::ExplorerCommand {
                    clsid,
                    fallback_exe: Some(PathBuf::from(r"C:\Tools\zed.exe")),
                },
            },
            ShellVerb {
                id: "reg:dir:term".to_string(),
                label: "Open Terminal".to_string(),
                icon_key: "verb:reg:dir:term".to_string(),
                icon_spec: None,
                target_mask: VERB_BG,
                extensions: Vec::new(),
                handler: ShellVerbHandler::RegistryCommand {
                    template: r#"wt.exe -d "%V""#.to_string(),
                },
            },
        ];
        save_shell_verbs_cache_to(&cache_file, &sample);
        let loaded = load_shell_verbs_cache_from(&cache_file);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "pkg:zed");
        assert_eq!(loaded[0].extensions, vec!["*", ".rs"]);
        assert_eq!(loaded[1].label, "Open Terminal");

        std::fs::write(&cache_file, b"BADMAGIC12345678").unwrap();
        assert!(load_shell_verbs_cache_from(&cache_file).is_empty());

        let spec = r"%SystemRoot%\System32\imageres.dll,-25";
        let _com = crate::fs::init_sta();
        let a = extract_icon_spec_bgra(spec, 64);
        let b = extract_icon_spec_bgra(r"  %SystemRoot%/System32/IMAGERES.DLL , -25 ", 64);
        if let (Some((wa, ha, pa)), Some((wb, hb, pb))) = (a, b) {
            assert_eq!((wa, ha), (wb, hb));
            assert!(Arc::ptr_eq(&pa, &pb));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
