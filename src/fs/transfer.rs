use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use windows::Win32::Foundation::{
    BOOL, CloseHandle, FILETIME, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, MAX_PATH,
};
use windows::Win32::Storage::FileSystem::{
    COPYFILE_FLAGS, CREATE_ALWAYS, CopyFileExW, CreateDirectoryW,
    CreateFileW, DeleteFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_ENCRYPTED,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SPARSE_FILE, FILE_END_OF_FILE_INFO, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_OVERLAPPED, FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_NONE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, FileEndOfFileInfo, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDiskFreeSpaceExW,
    GetDiskFreeSpaceW, GetDriveTypeW, GetFileAttributesW, GetVolumeInformationW,
    GetVolumePathNameW, INVALID_FILE_ATTRIBUTES, MOVEFILE_COPY_ALLOWED, MOVE_FILE_FLAGS,
    MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_EXISTING, ReadFile, RemoveDirectoryW,
    SetFileAttributesW, SetFileInformationByHandle, SetFileTime, WIN32_FIND_DATAW, WriteFile,
};
use windows::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, DeviceIoControl, GetQueuedCompletionStatus, OVERLAPPED,
};
use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
    Duplicate,
    DeletePermanent,
    DeleteRecycle,
    Compress,
    Extract,
}

impl TransferKind {
    pub fn verb_ing(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Duplicate => "Duplicating",
            Self::DeletePermanent => "Deleting",
            Self::DeleteRecycle => "Moving to Recycle Bin",
            Self::Compress => "Compressing",
            Self::Extract => "Extracting",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Duplicate => "Duplicate",
            Self::DeletePermanent => "Delete",
            Self::DeleteRecycle => "Move to Recycle Bin",
            Self::Compress => "Compress",
            Self::Extract => "Extract",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Clone, Copy, Debug)]
pub struct ConflictDecision {
    pub choice: ConflictChoice,
    pub apply_to_all: bool,
}

#[derive(Clone, Debug)]
pub struct TransferConflict {
    pub job_id: u64,
    pub kind: TransferKind,
    pub src_path: PathBuf,
    pub dst_path: PathBuf,
    pub is_dir: bool,
    pub src_size: u64,
    pub src_modified_unix: u64,
    pub dst_size: u64,
    pub dst_modified_unix: u64,
    pub suggested_name: String,
    pub remaining_conflicts_hint: usize,
}

#[derive(Clone, Debug)]
pub struct TransferProgressSnapshot {
    pub job_id: u64,
    pub kind: TransferKind,
    pub label: String,
    pub source_label: String,
    pub dest_label: String,
    pub current_item: String,
    pub completed_items: u64,
    pub total_items: u64,
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: f64,
    pub eta_secs: Option<u64>,
    pub paused: bool,
}

#[derive(Clone, Debug)]
pub struct TransferResult {
    pub job_id: u64,
    pub kind: TransferKind,
    pub succeeded: u64,
    pub skipped: u64,
    pub errors: Vec<String>,
    pub cancelled: bool,
    pub elapsed_ms: u64,
    pub moved_pairs: Vec<(PathBuf, PathBuf)>,
    pub created_paths: Vec<PathBuf>,
    pub affected_dirs: Vec<PathBuf>,
    pub primary_select: Option<PathBuf>,
    pub trashed_any: bool,
    pub is_undo: bool,
}

#[derive(Clone)]
pub struct TransferControl {
    pub job_id: u64,
    pub kind: TransferKind,
    pub paused: Arc<AtomicBool>,
    pub cancelled: Arc<AtomicBool>,
    pause_signal: Arc<(Mutex<bool>, Condvar)>,
    conflict_tx: Sender<Option<ConflictDecision>>,
}

impl TransferControl {
    pub fn toggle_pause(&self) -> bool {
        let next = !self.paused.load(Ordering::Relaxed);
        self.paused.store(next, Ordering::Relaxed);
        if !next {
            if let Ok(mut g) = self.pause_signal.0.lock() {
                *g = false;
                self.pause_signal.1.notify_all();
            }
        }
        next
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        if let Ok(mut g) = self.pause_signal.0.lock() {
            *g = false;
            self.pause_signal.1.notify_all();
        }
        let _ = self.conflict_tx.try_send(None);
    }

    pub fn resolve_conflict(&self, decision: Option<ConflictDecision>) {
        if decision.is_none() {
            self.cancelled.store(true, Ordering::Relaxed);
        }
        if let Ok(mut g) = self.pause_signal.0.lock() {
            *g = false;
            self.pause_signal.1.notify_all();
        }
        let _ = self.conflict_tx.try_send(decision);
    }
}

pub enum TransferRequest {
    Start {
        job_id: u64,
        kind: TransferKind,
        sources: Vec<PathBuf>,
        dest_dir: Option<PathBuf>,
        is_undo: bool,
        control: TransferControl,
        conflict_rx: Receiver<Option<ConflictDecision>>,
    },
    MovePairsUndo {
        job_id: u64,
        pairs: Vec<(PathBuf, PathBuf)>,
        control: TransferControl,
        conflict_rx: Receiver<Option<ConflictDecision>>,
    },
}

pub fn create_control(job_id: u64, kind: TransferKind) -> (TransferControl, Receiver<Option<ConflictDecision>>) {
    let (conflict_tx, conflict_rx) = bounded(1);
    (
        TransferControl {
            job_id,
            kind,
            paused: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
            pause_signal: Arc::new((Mutex::new(false), Condvar::new())),
            conflict_tx,
        },
        conflict_rx,
    )
}

thread_local! {
    static WIDE_A: RefCell<Vec<u16>> = RefCell::new(Vec::with_capacity(512));
    static WIDE_B: RefCell<Vec<u16>> = RefCell::new(Vec::with_capacity(512));
    static COPY_BUF_SMALL: RefCell<Vec<u8>> = RefCell::new(vec![0u8; 2 * 1024 * 1024]);
}

#[inline]
fn fill_wide_null(buf: &mut Vec<u16>, path: &Path) {
    buf.clear();
    buf.extend(path.as_os_str().encode_wide());
    buf.push(0);
}

#[inline]
fn with_wide<R>(path: &Path, f: impl FnOnce(PCWSTR) -> R) -> R {
    WIDE_A.with(|cell| {
        let mut buf = cell.borrow_mut();
        fill_wide_null(&mut buf, path);
        f(PCWSTR(buf.as_ptr()))
    })
}

#[inline]
fn with_two_wide<R>(a: &Path, b: &Path, f: impl FnOnce(PCWSTR, PCWSTR) -> R) -> R {
    WIDE_A.with(|ca| {
        WIDE_B.with(|cb| {
            let mut ba = ca.borrow_mut();
            let mut bb = cb.borrow_mut();
            fill_wide_null(&mut ba, a);
            fill_wide_null(&mut bb, b);
            f(PCWSTR(ba.as_ptr()), PCWSTR(bb.as_ptr()))
        })
    })
}

pub fn volume_root_for(path: &Path) -> Option<String> {
    let probe = if path_attrs(path).is_some() {
        path
    } else {
        path.ancestors().find(|a| path_attrs(a).is_some())?
    };
    with_wide(probe, |wp| {
        let mut w_out = [0u16; MAX_PATH as usize * 2];
        unsafe {
            if GetVolumePathNameW(wp, &mut w_out).is_ok() {
                let len = w_out.iter().position(|&c| c == 0).unwrap_or(w_out.len());
                if len > 0 {
                    return Some(
                        OsString::from_wide(&w_out[..len])
                            .to_string_lossy()
                            .to_ascii_lowercase(),
                    );
                }
            }
        }
        None
    })
}

pub fn same_volume(a: &Path, b: &Path) -> bool {
    match (volume_root_for(a), volume_root_for(b)) {
        (Some(va), Some(vb)) => va == vb,
        _ => {
            let ca = a.components().next().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase());
            let cb = b.components().next().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase());
            ca.is_some() && ca == cb
        }
    }
}

pub fn is_subpath_ci(candidate_child: &Path, candidate_parent: &Path) -> bool {
    let p_str = candidate_parent
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    let c_str = candidate_child
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if p_str.is_empty() || c_str.is_empty() {
        return false;
    }
    if c_str == p_str {
        return true;
    }
    let prefix = format!("{p_str}\\");
    c_str.starts_with(&prefix)
}

#[inline]
fn path_attrs(path: &Path) -> Option<u32> {
    let attrs = with_wide(path, |wp| unsafe { GetFileAttributesW(wp) });
    if attrs == INVALID_FILE_ATTRIBUTES {
        None
    } else {
        Some(attrs)
    }
}

fn filetime_to_unix(ft: FILETIME) -> u64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    const EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    if ticks > EPOCH_DIFF {
        (ticks - EPOCH_DIFF) / 10_000_000
    } else {
        0
    }
}

fn stat_for_conflict(path: &Path) -> (bool, u64, u64) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        return (is_dir, size, mtime);
    }
    (false, 0, 0)
}

fn split_stem_ext(name: &str, is_dir: bool) -> (&str, Option<&str>) {
    if !is_dir {
        match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (name, None),
        }
    } else {
        (name, None)
    }
}

pub fn unique_copy_path(dest_dir: &Path, src: &Path) -> PathBuf {
    let is_dir = path_attrs(src).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0);
    let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("Item");
    let (stem, ext) = split_stem_ext(name, is_dir);
    let first = match ext {
        Some(e) => dest_dir.join(format!("{stem} - Copy.{e}")),
        None => dest_dir.join(format!("{stem} - Copy")),
    };
    if path_attrs(&first).is_none() {
        return first;
    }
    for idx in 2..100_000u32 {
        let candidate = match ext {
            Some(e) => dest_dir.join(format!("{stem} - Copy ({idx}).{e}")),
            None => dest_dir.join(format!("{stem} - Copy ({idx})")),
        };
        if path_attrs(&candidate).is_none() {
            return candidate;
        }
    }
    dest_dir.join(format!("{stem} - Copy ({})", std::process::id()))
}

pub fn unique_keep_both_path(dest_dir: &Path, src_name: &str, is_dir: bool) -> PathBuf {
    let (stem, ext) = split_stem_ext(src_name, is_dir);
    for idx in 2..100_000u32 {
        let candidate = match ext {
            Some(e) => dest_dir.join(format!("{stem} ({idx}).{e}")),
            None => dest_dir.join(format!("{stem} ({idx})")),
        };
        if path_attrs(&candidate).is_none() {
            return candidate;
        }
    }
    dest_dir.join(format!("{stem} ({})", std::process::id()))
}

fn unique_copy_name_in_set(
    existing_lower: &mut HashSet<String>,
    src_name: &str,
    is_dir: bool,
) -> String {
    let (stem, ext) = split_stem_ext(src_name, is_dir);
    let first = match ext {
        Some(e) => format!("{stem} - Copy.{e}"),
        None => format!("{stem} - Copy"),
    };
    if existing_lower.insert(first.to_ascii_lowercase()) {
        return first;
    }
    for idx in 2..200_000u32 {
        let candidate = match ext {
            Some(e) => format!("{stem} - Copy ({idx}).{e}"),
            None => format!("{stem} - Copy ({idx})"),
        };
        if existing_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    format!("{stem} - Copy ({})", std::process::id())
}

fn unique_keep_both_name_in_set(
    existing_lower: &mut HashSet<String>,
    src_name: &str,
    is_dir: bool,
) -> String {
    let (stem, ext) = split_stem_ext(src_name, is_dir);
    for idx in 2..200_000u32 {
        let candidate = match ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        if existing_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    format!("{stem} ({})", std::process::id())
}

#[derive(Clone, Debug)]
struct VolumeCaps {
    root_lower: String,
    is_refs: bool,
    is_fat32: bool,
    is_read_only: bool,
    is_remote: bool,
    is_hdd: bool,
    is_nvme: bool,
    is_usb_sd: bool,
    disk_number: Option<u32>,
    sector_align: u64,
    cluster_size: u64,
    free_bytes: Option<u64>,
}

impl Default for VolumeCaps {
    fn default() -> Self {
        Self {
            root_lower: String::new(),
            is_refs: false,
            is_fat32: false,
            is_read_only: false,
            is_remote: false,
            is_hdd: false,
            is_nvme: false,
            is_usb_sd: false,
            disk_number: None,
            sector_align: 4096,
            cluster_size: 4096,
            free_bytes: None,
        }
    }
}

fn probe_volume_caps(path: &Path) -> VolumeCaps {
    let mut caps = VolumeCaps::default();
    let Some(root_str) = volume_root_for(path) else {
        caps.is_remote = path.to_string_lossy().starts_with("\\\\");
        return caps;
    };
    caps.root_lower = root_str.clone();
    let mut root_w: Vec<u16> = OsString::from(&root_str).encode_wide().collect();
    if !root_w.ends_with(&[b'\\' as u16]) {
        root_w.push(b'\\' as u16);
    }
    root_w.push(0);

    unsafe {
        let dtype = GetDriveTypeW(PCWSTR(root_w.as_ptr()));
        caps.is_remote = dtype == 4 || path.to_string_lossy().starts_with("\\\\");

        let mut free_avail = 0u64;
        if GetDiskFreeSpaceExW(PCWSTR(root_w.as_ptr()), Some(&mut free_avail), None, None).is_ok() {
            caps.free_bytes = Some(free_avail);
        }

        let mut fs_flags = 0u32;
        let mut fs_name = [0u16; 64];
        if GetVolumeInformationW(
            PCWSTR(root_w.as_ptr()),
            None,
            None,
            None,
            Some(&mut fs_flags),
            Some(&mut fs_name),
        )
        .is_ok()
        {
            let flen = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
            let fs_str = OsString::from_wide(&fs_name[..flen]).to_string_lossy().to_ascii_uppercase();
            caps.is_refs = fs_str == "REFS";
            caps.is_fat32 = fs_str == "FAT32";
            caps.is_read_only = (fs_flags & 0x0008_0000) != 0;
        }

        let mut spc = 0u32;
        let mut bps = 0u32;
        if GetDiskFreeSpaceW(PCWSTR(root_w.as_ptr()), Some(&mut spc), Some(&mut bps), None, None).is_ok() {
            let cs = (spc as u64).saturating_mul(bps as u64);
            if cs >= 512 && cs <= 64 * 1024 * 1024 {
                caps.cluster_size = cs;
            }
            if bps >= 512 && bps <= 65536 {
                caps.sector_align = (bps as u64).max(4096);
            }
        }
    }

    if !caps.is_remote {
        let trimmed = root_str.trim_end_matches(['\\', '/']);
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            let dev = format!("\\\\.\\{trimmed}");
            let wide: Vec<u16> = OsString::from(dev).encode_wide().chain(std::iter::once(0)).collect();
            unsafe {
                if let Ok(h) = CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    Default::default(),
                    None,
                ) {
                    if !h.is_invalid() {
                        #[repr(C)]
                        struct StoragePropertyQuery {
                            property_id: u32,
                            query_type: u32,
                            additional: [u8; 1],
                        }
                        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
                        const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

                        let mut out = [0u8; 256];
                        let mut bytes_ret = 0u32;

                        let q_dev = StoragePropertyQuery {
                            property_id: 0,
                            query_type: 0,
                            additional: [0],
                        };
                        if DeviceIoControl(
                            h,
                            IOCTL_STORAGE_QUERY_PROPERTY,
                            Some(&q_dev as *const _ as *const _),
                            std::mem::size_of::<StoragePropertyQuery>() as u32,
                            Some(out.as_mut_ptr() as *mut _),
                            out.len() as u32,
                            Some(&mut bytes_ret),
                            None,
                        )
                        .is_ok()
                            && bytes_ret >= 32
                        {
                            let bus_type = u32::from_le_bytes([out[28], out[29], out[30], out[31]]);
                            let removable = out[10] != 0;
                            caps.is_nvme = bus_type == 17;
                            caps.is_usb_sd = removable || matches!(bus_type, 7 | 12 | 13);
                        }

                        let q_seek = StoragePropertyQuery {
                            property_id: 7,
                            query_type: 0,
                            additional: [0],
                        };
                        bytes_ret = 0;
                        if DeviceIoControl(
                            h,
                            IOCTL_STORAGE_QUERY_PROPERTY,
                            Some(&q_seek as *const _ as *const _),
                            std::mem::size_of::<StoragePropertyQuery>() as u32,
                            Some(out.as_mut_ptr() as *mut _),
                            out.len() as u32,
                            Some(&mut bytes_ret),
                            None,
                        )
                        .is_ok()
                            && bytes_ret >= 12
                        {
                            caps.is_hdd = out[8] != 0;
                        }

                        let q_align = StoragePropertyQuery {
                            property_id: 6,
                            query_type: 0,
                            additional: [0],
                        };
                        bytes_ret = 0;
                        if DeviceIoControl(
                            h,
                            IOCTL_STORAGE_QUERY_PROPERTY,
                            Some(&q_align as *const _ as *const _),
                            std::mem::size_of::<StoragePropertyQuery>() as u32,
                            Some(out.as_mut_ptr() as *mut _),
                            out.len() as u32,
                            Some(&mut bytes_ret),
                            None,
                        )
                        .is_ok()
                            && bytes_ret >= 24
                        {
                            let logical = u32::from_le_bytes([out[16], out[17], out[18], out[19]]) as u64;
                            let physical = u32::from_le_bytes([out[20], out[21], out[22], out[23]]) as u64;
                            let s = logical.max(physical);
                            if s.is_power_of_two() && (512..=65536).contains(&s) {
                                caps.sector_align = s.max(4096);
                            }
                        }

                        bytes_ret = 0;
                        if DeviceIoControl(
                            h,
                            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
                            None,
                            0,
                            Some(out.as_mut_ptr() as *mut _),
                            out.len() as u32,
                            Some(&mut bytes_ret),
                            None,
                        )
                        .is_ok()
                            && bytes_ret >= 16
                        {
                            let n_ext = u32::from_le_bytes([out[0], out[1], out[2], out[3]]);
                            if n_ext >= 1 {
                                caps.disk_number = Some(u32::from_le_bytes([out[8], out[9], out[10], out[11]]));
                            }
                        }

                        let _ = CloseHandle(h);
                    }
                }
            }
        }
    }

    caps
}

pub(crate) fn folder_scan_workers_for(path: &Path) -> usize {
    use std::sync::OnceLock;
    static CACHE: OnceLock<parking_lot::Mutex<HashMap<String, usize>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| parking_lot::Mutex::new(HashMap::new()));
    let key = volume_root_for(path).unwrap_or_else(|| {
        if path.to_string_lossy().starts_with("\\\\") {
            "__remote__".to_string()
        } else {
            "__local__".to_string()
        }
    });
    if let Some(&n) = cache.lock().get(&key) {
        return n;
    }
    let caps = probe_volume_caps(path);
    let workers = if caps.is_remote || caps.is_hdd || caps.is_usb_sd {
        1
    } else {
        thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4)
    };
    cache.lock().insert(key, workers);
    workers
}

#[derive(Clone, Debug)]
struct CopyPolicy {
    src_same_vol_refs: bool,
    same_physical_disk: bool,
    src_remote: bool,
    dst_caps: VolumeCaps,
    worker_count: usize,
    large_threshold: u64,
    large_chunk_bytes: usize,
    large_qd: usize,
}

impl CopyPolicy {
    fn determine(src_example: Option<&Path>, dst_dir: &Path) -> Self {
        let dst_caps = probe_volume_caps(dst_dir);
        let src_caps = src_example.map(probe_volume_caps).unwrap_or_default();
        let same_vol = !dst_caps.root_lower.is_empty() && src_caps.root_lower == dst_caps.root_lower;
        let same_disk = same_vol
            || (src_caps.disk_number.is_some() && src_caps.disk_number == dst_caps.disk_number);
        let any_hdd = src_caps.is_hdd || dst_caps.is_hdd;
        let any_usb = src_caps.is_usb_sd || dst_caps.is_usb_sd;
        let any_remote = src_caps.is_remote || dst_caps.is_remote;
        let hw_threads = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

        let worker_count = if any_hdd || any_usb {
            if same_disk { 1 } else { 2 }
        } else if same_disk {
            hw_threads.clamp(2, 4)
        } else if any_remote {
            hw_threads.clamp(2, 4)
        } else {
            hw_threads.clamp(4, 10)
        };

        let (large_chunk_bytes, large_qd) = if any_hdd || any_usb {
            (8 * 1024 * 1024, 2)
        } else if dst_caps.is_nvme || src_caps.is_nvme {
            (8 * 1024 * 1024, 6)
        } else {
            (4 * 1024 * 1024, 4)
        };

        Self {
            src_same_vol_refs: same_vol && dst_caps.is_refs && !dst_caps.is_remote,
            same_physical_disk: same_disk,
            src_remote: src_caps.is_remote,
            dst_caps,
            worker_count,
            large_threshold: 16 * 1024 * 1024,
            large_chunk_bytes,
            large_qd,
        }
    }
}

#[derive(Clone)]
struct DirPair {
    src_dir: PathBuf,
    dst_dir: PathBuf,
}

struct CompactFileWork {
    dir: Arc<DirPair>,
    name: OsString,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    dst_override: Option<OsString>,
    replace_existing: bool,
    top_idx: Option<usize>,
}

struct DeleteDirNode {
    path: PathBuf,
    depth: u32,
}

struct CompactDeleteFile {
    dir: Arc<PathBuf>,
    name: OsString,
    attrs: u32,
    size: u64,
}

struct JobShared {
    started_at: Instant,
    completed_items: AtomicU64,
    total_items: AtomicU64,
    completed_bytes: AtomicU64,
    total_bytes: AtomicU64,
    succeeded: AtomicU64,
    skipped: AtomicU64,
    last_item_ms: AtomicU64,
    current_item: Mutex<String>,
    errors: Mutex<Vec<String>>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    pause_signal: Arc<(Mutex<bool>, Condvar)>,
    large_gate: (Mutex<usize>, Condvar),
}

struct LargeStreamGuard<'a>(&'a JobShared);
impl<'a> Drop for LargeStreamGuard<'a> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.large_gate.0.lock() {
            *active = active.saturating_sub(1);
            self.0.large_gate.1.notify_all();
        }
    }
}

impl JobShared {
    fn new(control: &TransferControl) -> Arc<Self> {
        Arc::new(Self {
            started_at: Instant::now(),
            completed_items: AtomicU64::new(0),
            total_items: AtomicU64::new(0),
            completed_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            succeeded: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            last_item_ms: AtomicU64::new(0),
            current_item: Mutex::new(String::new()),
            errors: Mutex::new(Vec::new()),
            paused: Arc::clone(&control.paused),
            cancelled: Arc::clone(&control.cancelled),
            pause_signal: Arc::clone(&control.pause_signal),
            large_gate: (Mutex::new(0), Condvar::new()),
        })
    }

    fn acquire_large_stream(&self, max_concurrent: usize) -> Option<LargeStreamGuard<'_>> {
        let cap = max_concurrent.max(1);
        let mut guard = self.large_gate.0.lock().ok()?;
        while *guard >= cap {
            if self.cancelled.load(Ordering::Relaxed) {
                return None;
            }
            let (next_g, _) = self
                .large_gate
                .1
                .wait_timeout(guard, Duration::from_millis(80))
                .unwrap_or_else(|e| e.into_inner());
            guard = next_g;
        }
        *guard += 1;
        Some(LargeStreamGuard(self))
    }

    #[inline]
    fn set_current_throttled(&self, name: &str) {
        let now_ms = self.started_at.elapsed().as_millis() as u64;
        let prev = self.last_item_ms.load(Ordering::Relaxed);
        if now_ms >= prev.saturating_add(60)
            && self
                .last_item_ms
                .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            if let Ok(mut g) = self.current_item.try_lock() {
                g.clear();
                g.push_str(name);
            }
        }
    }

    fn set_current_now(&self, name: &str) {
        if let Ok(mut g) = self.current_item.try_lock() {
            g.clear();
            g.push_str(name);
        }
    }

    fn push_error(&self, err: String) {
        if let Ok(mut g) = self.errors.lock() {
            if g.len() < 32 {
                g.push(err);
            }
        }
    }

    #[inline]
    fn wait_if_paused(&self) -> bool {
        if !self.paused.load(Ordering::Relaxed) {
            return !self.cancelled.load(Ordering::Relaxed);
        }
        while self.paused.load(Ordering::Relaxed) {
            if self.cancelled.load(Ordering::Relaxed) {
                return false;
            }
            if let Ok(g) = self.pause_signal.0.lock() {
                if !self.paused.load(Ordering::Relaxed) || self.cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let _ = self.pause_signal.1.wait_timeout(g, Duration::from_millis(80));
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        }
        !self.cancelled.load(Ordering::Relaxed)
    }
}

pub fn run_coordinator(
    rx: Receiver<TransferRequest>,
    evt_tx: Sender<super::FsEvent>,
    post_wake: fn(),
) {
    while let Ok(req) = rx.recv() {
        match req {
            TransferRequest::Start {
                job_id,
                kind,
                sources,
                dest_dir,
                is_undo,
                control,
                conflict_rx,
            } => {
                let res = execute_transfer_job(
                    job_id,
                    kind,
                    sources,
                    dest_dir,
                    is_undo,
                    control,
                    conflict_rx,
                    &evt_tx,
                    post_wake,
                );
                let _ = evt_tx.send(super::FsEvent::TransferFinished { result: res });
                post_wake();
            }
            TransferRequest::MovePairsUndo {
                job_id,
                pairs,
                control,
                conflict_rx,
            } => {
                let res = execute_move_pairs_undo(
                    job_id,
                    pairs,
                    control,
                    conflict_rx,
                    &evt_tx,
                    post_wake,
                );
                let _ = evt_tx.send(super::FsEvent::TransferFinished { result: res });
                post_wake();
            }
        }
    }
}

fn spawn_progress_ticker(
    job_id: u64,
    kind: TransferKind,
    label: String,
    source_label: String,
    dest_label: String,
    shared: Arc<JobShared>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    evt_tx: Sender<super::FsEvent>,
    post_wake: fn(),
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut prev_bytes = 0u64;
        let mut prev_t = Instant::now();
        let mut smooth_bps = 0.0f64;
        loop {
            let mut guard = match stop_signal.0.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            while !*guard {
                let (next_g, wait_res) = stop_signal
                    .1
                    .wait_timeout(guard, Duration::from_millis(75))
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_g;
                if *guard || wait_res.timed_out() {
                    break;
                }
            }
            if *guard {
                break;
            }
            drop(guard);

            let now = Instant::now();
            let cur_bytes = shared.completed_bytes.load(Ordering::Relaxed);
            let total_bytes = shared.total_bytes.load(Ordering::Relaxed);
            let is_paused = shared.paused.load(Ordering::Relaxed);
            if is_paused {
                prev_bytes = cur_bytes;
                prev_t = now;
            } else {
                let dt = (now - prev_t).as_secs_f64().max(0.01);
                let inst_bps = cur_bytes.saturating_sub(prev_bytes) as f64 / dt;
                smooth_bps = if smooth_bps <= 0.1 {
                    inst_bps
                } else {
                    smooth_bps * 0.65 + inst_bps * 0.35
                };
                prev_bytes = cur_bytes;
                prev_t = now;
            }

            let eta_secs = if !is_paused && smooth_bps >= 1024.0 && total_bytes > cur_bytes {
                Some(((total_bytes - cur_bytes) as f64 / smooth_bps).ceil() as u64)
            } else {
                None
            };

            let cur_item = shared
                .current_item
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            let snap = TransferProgressSnapshot {
                job_id,
                kind,
                label: label.clone(),
                source_label: source_label.clone(),
                dest_label: dest_label.clone(),
                current_item: cur_item,
                completed_items: shared.completed_items.load(Ordering::Relaxed),
                total_items: shared.total_items.load(Ordering::Relaxed),
                completed_bytes: cur_bytes,
                total_bytes,
                bytes_per_sec: smooth_bps,
                eta_secs,
                paused: is_paused,
            };
            let _ = evt_tx.send(super::FsEvent::TransferProgress { snapshot: snap });
            post_wake();
        }
    })
}

fn prompt_conflict(
    job_id: u64,
    kind: TransferKind,
    src_path: &Path,
    dst_path: &Path,
    remaining_hint: usize,
    shared: &JobShared,
    cached_decision: &mut Option<ConflictDecision>,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
    conflict_rx: &Receiver<Option<ConflictDecision>>,
) -> Option<ConflictChoice> {
    if let Some(dec) = *cached_decision {
        return Some(dec.choice);
    }
    if shared.cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let (is_dir, src_size, src_modified_unix) = stat_for_conflict(src_path);
    let (_, dst_size, dst_modified_unix) = stat_for_conflict(dst_path);
    let parent = dst_path.parent().unwrap_or_else(|| Path::new(""));
    let src_name = src_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Item");
    let suggested = unique_keep_both_path(parent, src_name, is_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Copy")
        .to_string();

    shared.paused.store(true, Ordering::Relaxed);
    let _ = evt_tx.send(super::FsEvent::TransferConflict {
        conflict: TransferConflict {
            job_id,
            kind,
            src_path: src_path.to_path_buf(),
            dst_path: dst_path.to_path_buf(),
            is_dir,
            src_size,
            src_modified_unix,
            dst_size,
            dst_modified_unix,
            suggested_name: suggested,
            remaining_conflicts_hint: remaining_hint,
        },
    });
    post_wake();

    let res = match conflict_rx.recv() {
        Ok(Some(dec)) => {
            if dec.apply_to_all {
                *cached_decision = Some(dec);
            }
            Some(dec.choice)
        }
        _ => {
            shared.cancelled.store(true, Ordering::Relaxed);
            None
        }
    };
    shared.paused.store(false, Ordering::Relaxed);
    res
}

fn ensure_dir_win32(path: &Path) -> Result<(), String> {
    if path_attrs(path).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
        return Ok(());
    }
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn fast_create_dir_direct(dir: &Path, is_brand_new_tree: bool) -> Result<(), String> {
    let created = with_wide(dir, |w| unsafe { CreateDirectoryW(w, None).is_ok() });
    if created {
        return Ok(());
    }
    if !is_brand_new_tree && path_attrs(dir).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn enumerate_dir_entries_win32<F>(dir: &Path, mut cb: F)
where
    F: FnMut(OsString, u32, u64, FILETIME),
{
    let handle = WIDE_A.with(|cell| {
        let mut pat = cell.borrow_mut();
        pat.clear();
        pat.extend(dir.as_os_str().encode_wide());
        if !pat.ends_with(&[b'\\' as u16]) {
            pat.push(b'\\' as u16);
        }
        pat.push(b'*' as u16);
        pat.push(0);

        let mut fd = WIN32_FIND_DATAW::default();
        let res = unsafe {
            FindFirstFileExW(
                PCWSTR(pat.as_ptr()),
                FindExInfoBasic,
                &mut fd as *mut _ as *mut _,
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        res.ok().map(|h| (h, fd))
    });

    let Some((h, mut fd)) = handle else {
        return;
    };
    if h == INVALID_HANDLE_VALUE {
        return;
    }

    loop {
        let name_len = fd
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(fd.cFileName.len());
        let name_slice = &fd.cFileName[..name_len];
        let is_dots = name_slice == [b'.' as u16] || name_slice == [b'.' as u16, b'.' as u16];
        if !is_dots && !name_slice.is_empty() {
            let size = ((fd.nFileSizeHigh as u64) << 32) | (fd.nFileSizeLow as u64);
            cb(
                OsString::from_wide(name_slice),
                fd.dwFileAttributes,
                size,
                fd.ftLastWriteTime,
            );
        }
        if unsafe { FindNextFileW(h, &mut fd) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = FindClose(h);
    }
}

const TRANSIENT_LOCK_BACKOFF_MS: [u64; 5] = [2, 6, 15, 30, 60];

#[inline]
pub(crate) fn is_transient_lock_err(code: u32) -> bool {
    matches!(code, 32 | 33)
}

fn retry_transient_lock_with_backoff<T>(
    cancel: Option<&AtomicBool>,
    backoff_ms: &[u64],
    mut op: impl FnMut() -> Result<T, u32>,
) -> Result<T, u32> {
    for &delay_ms in backoff_ms {
        match op() {
            Ok(v) => return Ok(v),
            Err(code) if is_transient_lock_err(code) => {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err(code);
                }
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
            }
            Err(code) => return Err(code),
        }
    }
    op()
}

fn retry_transient_lock<T>(
    cancel: Option<&AtomicBool>,
    op: impl FnMut() -> Result<T, u32>,
) -> Result<T, u32> {
    retry_transient_lock_with_backoff(cancel, &TRANSIENT_LOCK_BACKOFF_MS, op)
}

fn fast_move_same_vol_win32(src: &Path, dst: &Path, cancel: Option<&AtomicBool>) -> Result<(), u32> {
    retry_transient_lock(cancel, || {
        let ok = with_two_wide(src, dst, |ws, wd| unsafe {
            MoveFileExW(ws, wd, MOVE_FILE_FLAGS(0))
        });
        if ok.is_ok() {
            Ok(())
        } else {
            Err(unsafe { GetLastError().0 })
        }
    })
}

fn fast_move_win32(
    src: &Path,
    dst: &Path,
    replace: bool,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED
    } else {
        MOVEFILE_COPY_ALLOWED
    };
    retry_transient_lock(cancel, || {
        if replace {
            if let Some(a) = path_attrs(dst) {
                if (a & FILE_ATTRIBUTE_READONLY.0) != 0 {
                    with_wide(dst, |wd| unsafe {
                        let _ = SetFileAttributesW(wd, FILE_ATTRIBUTE_NORMAL);
                    });
                }
            }
        }
        let res = with_two_wide(src, dst, |ws, wd| unsafe { MoveFileExW(ws, wd, flags) });
        if res.is_ok() {
            Ok(())
        } else {
            Err(unsafe { GetLastError().0 })
        }
    })
    .map_err(|code| format!("Move failed (Win32 {code}): {}", src.display()))
}

#[inline]
fn fast_delete_file_win32(
    path: &Path,
    attrs: u32,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let deleted = retry_transient_lock(cancel, || {
        with_wide(path, |wp| unsafe {
            if (attrs & FILE_ATTRIBUTE_READONLY.0) != 0 {
                let _ = SetFileAttributesW(wp, FILE_ATTRIBUTE_NORMAL);
            }
            if DeleteFileW(wp).is_ok() {
                return Ok(());
            }
            let code = GetLastError().0;
            if code == 5 {
                let _ = SetFileAttributesW(wp, FILE_ATTRIBUTE_NORMAL);
                if DeleteFileW(wp).is_ok() {
                    return Ok(());
                }
                return Err(GetLastError().0);
            }
            Err(code)
        })
    });
    deleted.map_err(|code| format!("Delete failed (Win32 {code}): {}", path.display()))
}

#[inline]
fn fast_remove_empty_dir_win32(path: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let removed = retry_transient_lock(cancel, || {
        with_wide(path, |wp| unsafe {
            if RemoveDirectoryW(wp).is_ok() {
                return Ok(());
            }
            let code = GetLastError().0;
            if code == 5 {
                let _ = SetFileAttributesW(wp, FILE_ATTRIBUTE_DIRECTORY);
                if RemoveDirectoryW(wp).is_ok() {
                    return Ok(());
                }
                return Err(GetLastError().0);
            }
            Err(code)
        })
    });
    removed.map_err(|code| format!("Remove folder failed (Win32 {code}): {}", path.display()))
}

fn open_src_file_flags(
    src: &Path,
    flags: windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
    cancel: Option<&AtomicBool>,
) -> Result<HANDLE, u32> {
    retry_transient_lock(cancel, || {
        let res = with_wide(src, |ws| unsafe {
            CreateFileW(
                ws,
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        });
        match res {
            Ok(h) if h != INVALID_HANDLE_VALUE => Ok(h),
            _ => Err(unsafe { GetLastError().0 }),
        }
    })
}

fn create_dst_file_flags(
    dst: &Path,
    replace_existing: bool,
    flags: u32,
    cancel: Option<&AtomicBool>,
) -> Result<HANDLE, u32> {
    let open_once = || {
        with_wide(dst, |wd| unsafe {
            CreateFileW(
                wd,
                GENERIC_WRITE.0 | GENERIC_READ.0,
                FILE_SHARE_NONE,
                None,
                CREATE_ALWAYS,
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(flags),
                None,
            )
        })
    };
    retry_transient_lock(cancel, || {
        if let Ok(dh) = open_once() {
            if dh != INVALID_HANDLE_VALUE {
                return Ok(dh);
            }
        }
        let code = unsafe { GetLastError().0 };
        if code == 5
            && (replace_existing
                || path_attrs(dst).is_some_and(|a| (a & FILE_ATTRIBUTE_READONLY.0) != 0))
        {
            with_wide(dst, |wd| unsafe {
                let _ = SetFileAttributesW(wd, FILE_ATTRIBUTE_NORMAL);
            });
            if let Ok(dh) = open_once() {
                if dh != INVALID_HANDLE_VALUE {
                    return Ok(dh);
                }
            }
            return Err(unsafe { GetLastError().0 });
        }
        Err(code)
    })
}

#[inline]
fn round_up_align(val: u64, align: u64) -> u64 {
    let mask = align.saturating_sub(1);
    (val + mask) & !mask
}

#[inline]
fn round_down_align(val: u64, align: u64) -> u64 {
    val & !align.saturating_sub(1)
}

fn temp_stage_path(dst: &Path, job_id: u64) -> PathBuf {
    let file_name = dst.file_name().and_then(|s| s.to_str()).unwrap_or("item");
    let pid = std::process::id();
    let tid = format!("{:?}", thread::current().id());
    let tid_num: String = tid.chars().filter(|c| c.is_ascii_digit()).collect();
    let parent = dst.parent().unwrap_or_else(|| Path::new(""));
    parent.join(format!(".{file_name}.velum_tmp_{job_id}_{pid}_{tid_num}"))
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct VirtualBufGuard(*mut u8);
impl Drop for VirtualBufGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE);
            }
        }
    }
}

fn query_sparse_allocated_ranges(sh: HANDLE, file_size: u64, sector_align: u64) -> Option<Vec<(u64, u64)>> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileAllocatedRangeBuffer {
        file_offset: i64,
        length: i64,
    }
    const FSCTL_QUERY_ALLOCATED_RANGES: u32 = 0x0009_40CF;

    let mut raw_ranges: Vec<(u64, u64)> = Vec::new();
    let mut cursor = 0i64;
    let total_i64 = i64::try_from(file_size).ok()?;
    let mut out_buf = vec![FileAllocatedRangeBuffer::default(); 256];

    while cursor < total_i64 {
        let query = FileAllocatedRangeBuffer {
            file_offset: cursor,
            length: total_i64 - cursor,
        };
        let mut bytes_ret = 0u32;
        let res = unsafe {
            DeviceIoControl(
                sh,
                FSCTL_QUERY_ALLOCATED_RANGES,
                Some(&query as *const _ as *const _),
                std::mem::size_of::<FileAllocatedRangeBuffer>() as u32,
                Some(out_buf.as_mut_ptr() as *mut _),
                (out_buf.len() * std::mem::size_of::<FileAllocatedRangeBuffer>()) as u32,
                Some(&mut bytes_ret),
                None,
            )
        };
        let count = bytes_ret as usize / std::mem::size_of::<FileAllocatedRangeBuffer>();
        let more = if res.is_err() {
            unsafe { GetLastError().0 == 234 }
        } else {
            false
        };
        if res.is_err() && !more {
            return None;
        }
        if count == 0 {
            break;
        }
        for r in &out_buf[..count] {
            let s = (r.file_offset.max(0)) as u64;
            let len = (r.length.max(0)) as u64;
            if len > 0 && s < file_size {
                let end = (s + len).min(file_size);
                raw_ranges.push((s, end));
            }
        }
        let last = &out_buf[count - 1];
        let next_cursor = last.file_offset.saturating_add(last.length);
        if next_cursor <= cursor {
            break;
        }
        cursor = next_cursor;
        if !more {
            break;
        }
    }

    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(raw_ranges.len());
    for (s, e) in raw_ranges {
        let as_ = round_down_align(s, sector_align);
        let ae = round_up_align(e, sector_align).min(file_size);
        if let Some(last) = merged.last_mut() {
            if as_ <= last.1 {
                if ae > last.1 {
                    last.1 = ae;
                }
                continue;
            }
        }
        merged.push((as_, ae));
    }
    Some(merged)
}

fn try_refs_block_clone(
    src: &Path,
    dst: &Path,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    cluster_size: u64,
    shared: &JobShared,
) -> Option<Result<(), String>> {
    let sh = open_src_file_flags(src, Default::default(), Some(&shared.cancelled)).ok()?;
    let _sg = HandleGuard(sh);

    let dh = create_dst_file_flags(dst, true, FILE_ATTRIBUTE_NORMAL.0, Some(&shared.cancelled)).ok()?;
    let _dg = HandleGuard(dh);

    if (attrs & FILE_ATTRIBUTE_SPARSE_FILE.0) != 0 {
        #[repr(C)]
        struct SetSparseBuf {
            set_sparse: u8,
        }
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        let ss = SetSparseBuf { set_sparse: 1 };
        let mut br = 0u32;
        unsafe {
            let _ = DeviceIoControl(
                dh,
                FSCTL_SET_SPARSE,
                Some(&ss as *const _ as *const _),
                std::mem::size_of::<SetSparseBuf>() as u32,
                None,
                0,
                Some(&mut br),
                None,
            );
        }
    }

    let eof = FILE_END_OF_FILE_INFO {
        EndOfFile: size as i64,
    };
    if unsafe {
        SetFileInformationByHandle(
            dh,
            FileEndOfFileInfo,
            &eof as *const _ as *const _,
            std::mem::size_of::<FILE_END_OF_FILE_INFO>() as u32,
        )
    }
    .is_err()
    {
        drop(_dg);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
        return None;
    }

    #[repr(C)]
    struct DuplicateExtentsData {
        file_handle: HANDLE,
        source_file_offset: i64,
        target_file_offset: i64,
        byte_count: i64,
    }
    const FSCTL_DUPLICATE_EXTENTS_TO_FILE: u32 = 0x0009_8344;
    let csize = cluster_size.max(4096);
    let max_chunk = round_down_align(1024 * 1024 * 1024, csize).max(csize);
    let mut off = 0u64;
    while off < size {
        if !shared.wait_if_paused() {
            drop(_dg);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            return Some(Err("Cancelled".to_string()));
        }
        let rem = size - off;
        let step_raw = rem.min(max_chunk);
        let byte_count = round_up_align(step_raw, csize);
        let ded = DuplicateExtentsData {
            file_handle: sh,
            source_file_offset: off as i64,
            target_file_offset: off as i64,
            byte_count: byte_count as i64,
        };
        let mut br = 0u32;
        if unsafe {
            DeviceIoControl(
                dh,
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                Some(&ded as *const _ as *const _),
                std::mem::size_of::<DuplicateExtentsData>() as u32,
                None,
                0,
                Some(&mut br),
                None,
            )
        }
        .is_err()
        {
            drop(_dg);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            return None;
        }
        off += step_raw;
        shared.completed_bytes.fetch_add(step_raw, Ordering::Relaxed);
    }

    if mtime.dwHighDateTime != 0 || mtime.dwLowDateTime != 0 {
        unsafe {
            let _ = SetFileTime(dh, None, None, Some(&mtime));
        }
    }
    Some(Ok(()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotPhase {
    Free,
    Reading,
    Writing,
}

#[repr(C)]
struct IoSlot {
    ov: OVERLAPPED,
    idx: usize,
    buf_ptr: *mut u8,
    buf_cap: usize,
    offset: u64,
    valid_bytes: usize,
    padded_bytes: usize,
    phase: SlotPhase,
}

struct SpanCursor {
    spans: Vec<(u64, u64)>,
    span_idx: usize,
    offset_in_span: u64,
}

impl SpanCursor {
    fn new(spans: Vec<(u64, u64)>) -> Self {
        Self {
            spans,
            span_idx: 0,
            offset_in_span: 0,
        }
    }

    fn next_chunk(&mut self, max_bytes: usize) -> Option<(u64, usize)> {
        while self.span_idx < self.spans.len() {
            let (s, e) = self.spans[self.span_idx];
            let cur = s + self.offset_in_span;
            if cur < e {
                let take = (e - cur).min(max_bytes as u64) as usize;
                self.offset_in_span += take as u64;
                if s + self.offset_in_span >= e {
                    self.span_idx += 1;
                    self.offset_in_span = 0;
                }
                return Some((cur, take));
            }
            self.span_idx += 1;
            self.offset_in_span = 0;
        }
        None
    }
}

fn set_overlapped_offset(ov: &mut OVERLAPPED, offset: u64) {
    *ov = OVERLAPPED::default();
    ov.Anonymous.Anonymous.Offset = (offset & 0xFFFF_FFFF) as u32;
    ov.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
}

fn copy_file_overlapped_nobuf(
    src: &Path,
    dst: &Path,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    sector_align: u64,
    chunk_bytes: usize,
    qd: usize,
    shared: &JobShared,
) -> Result<(), String> {
    if !shared.wait_if_paused() {
        return Err("Cancelled".to_string());
    }

    let sh = match open_src_file_flags(
        src,
        FILE_FLAG_OVERLAPPED | FILE_FLAG_NO_BUFFERING,
        Some(&shared.cancelled),
    ) {
        Ok(h) => h,
        _ => return copy_file_ex_with_progress(src, dst, size, shared),
    };
    let _sg = HandleGuard(sh);

    let dh = match create_dst_file_flags(
        dst,
        true,
        FILE_ATTRIBUTE_NORMAL.0 | FILE_FLAG_OVERLAPPED.0 | FILE_FLAG_NO_BUFFERING.0,
        Some(&shared.cancelled),
    ) {
        Ok(h) => h,
        Err(_) => {
            drop(_sg);
            return copy_file_ex_with_progress(src, dst, size, shared);
        }
    };
    let _dg = HandleGuard(dh);

    let is_sparse = (attrs & FILE_ATTRIBUTE_SPARSE_FILE.0) != 0;
    if is_sparse {
        #[repr(C)]
        struct SetSparseBuf {
            set_sparse: u8,
        }
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        let ss = SetSparseBuf { set_sparse: 1 };
        let mut br = 0u32;
        unsafe {
            let _ = DeviceIoControl(
                dh,
                FSCTL_SET_SPARSE,
                Some(&ss as *const _ as *const _),
                std::mem::size_of::<SetSparseBuf>() as u32,
                None,
                0,
                Some(&mut br),
                None,
            );
        }
    }

    let eof = FILE_END_OF_FILE_INFO {
        EndOfFile: size as i64,
    };
    if unsafe {
        SetFileInformationByHandle(
            dh,
            FileEndOfFileInfo,
            &eof as *const _ as *const _,
            std::mem::size_of::<FILE_END_OF_FILE_INFO>() as u32,
        )
    }
    .is_err()
    {
        let code = unsafe { GetLastError().0 };
        drop(_dg);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
        return Err(format!("Preallocation failed (Win32 {code}): {}", dst.display()));
    }

    let spans = if is_sparse {
        match query_sparse_allocated_ranges(sh, size, sector_align) {
            Some(ranges) => {
                let data_bytes: u64 = ranges.iter().map(|(s, e)| e - s).sum();
                let skipped_hole = size.saturating_sub(data_bytes);
                if skipped_hole > 0 {
                    shared.completed_bytes.fetch_add(skipped_hole, Ordering::Relaxed);
                }
                ranges
            }
            None => vec![(0, size)],
        }
    } else {
        vec![(0, size)]
    };

    if spans.is_empty() {
        if mtime.dwHighDateTime != 0 || mtime.dwLowDateTime != 0 {
            unsafe {
                let _ = SetFileTime(dh, None, None, Some(&mtime));
            }
        }
        return Ok(());
    }

    let iocp = match unsafe { CreateIoCompletionPort(sh, None, 0, 1) } {
        Ok(p) if !p.is_invalid() => p,
        _ => {
            drop(_dg);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            return copy_file_ex_with_progress(src, dst, size, shared);
        }
    };
    let _ig = HandleGuard(iocp);
    if unsafe { CreateIoCompletionPort(dh, Some(iocp), 1, 1) }.is_err() {
        drop(_ig);
        drop(_dg);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
        return copy_file_ex_with_progress(src, dst, size, shared);
    }

    let align = sector_align.max(4096);
    let slot_cap = round_up_align(chunk_bytes as u64, align) as usize;
    let ring_count = qd.clamp(2, 8);
    let total_alloc = slot_cap * ring_count;
    let raw_ptr = unsafe { VirtualAlloc(None, total_alloc, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as *mut u8;
    if raw_ptr.is_null() {
        drop(_ig);
        drop(_dg);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
        return copy_file_ex_with_progress(src, dst, size, shared);
    }
    let _vbuf = VirtualBufGuard(raw_ptr);

    let mut slots: Vec<Box<IoSlot>> = (0..ring_count)
        .map(|idx| {
            Box::new(IoSlot {
                ov: OVERLAPPED::default(),
                idx,
                buf_ptr: unsafe { raw_ptr.add(idx * slot_cap) },
                buf_cap: slot_cap,
                offset: 0,
                valid_bytes: 0,
                padded_bytes: 0,
                phase: SlotPhase::Free,
            })
        })
        .collect();

    let mut free_slots: Vec<usize> = (0..ring_count).rev().collect();
    let mut read_cursor = SpanCursor::new(spans.clone());
    let mut write_cursor = SpanCursor::new(spans);
    let mut next_write_expected = write_cursor.next_chunk(slot_cap);
    let mut ready_by_offset: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
    let mut reads_in_flight = 0usize;
    let mut write_in_flight = false;
    let mut unaligned_eof = false;
    let mut io_err: Option<String> = None;

    let mut submit_reads = |slots: &mut [Box<IoSlot>],
                            free_slots: &mut Vec<usize>,
                            reads_in_flight: &mut usize,
                            write_in_flight: bool|
     -> Result<(), String> {
        while *reads_in_flight + usize::from(write_in_flight) < ring_count {
            let Some(idx) = free_slots.last().copied() else {
                break;
            };
            let Some((off, raw_len)) = read_cursor.next_chunk(slot_cap) else {
                break;
            };
            free_slots.pop();
            let padded = round_up_align(raw_len as u64, align) as usize;
            let slot = &mut slots[idx];
            slot.offset = off;
            slot.valid_bytes = raw_len;
            slot.padded_bytes = padded;
            slot.phase = SlotPhase::Reading;
            set_overlapped_offset(&mut slot.ov, off);
            let slice = unsafe { std::slice::from_raw_parts_mut(slot.buf_ptr, padded) };
            let ov_ptr: *mut OVERLAPPED = &mut slot.ov;
            let res = unsafe { ReadFile(sh, Some(slice), None, Some(ov_ptr)) };
            if let Err(e) = res {
                let code = e.code().0 as u32 & 0xFFFF;
                if code != 997 {
                    slot.phase = SlotPhase::Free;
                    free_slots.push(idx);
                    return Err(format!("Async read error (Win32 {code}): {}", src.display()));
                }
            }
            *reads_in_flight += 1;
        }
        Ok(())
    };

    let try_start_write = |slots: &mut [Box<IoSlot>],
                           ready_by_offset: &mut BTreeMap<u64, (usize, usize)>,
                           write_in_flight: &mut bool,
                           unaligned_eof: &mut bool,
                           next_write_expected: Option<(u64, usize)>|
     -> Result<(), String> {
        if *write_in_flight {
            return Ok(());
        }
        let Some((expected_off, expected_len)) = next_write_expected else {
            return Ok(());
        };
        let Some((slot_idx, actual_read)) = ready_by_offset.remove(&expected_off) else {
            return Ok(());
        };
        let valid = actual_read.min(expected_len);
        let padded = round_up_align(valid as u64, align) as usize;
        if padded > valid {
            *unaligned_eof = true;
            unsafe {
                std::ptr::write_bytes(slots[slot_idx].buf_ptr.add(valid), 0, padded - valid);
            }
        }
        let slot = &mut slots[slot_idx];
        slot.valid_bytes = valid;
        slot.padded_bytes = padded;
        slot.phase = SlotPhase::Writing;
        set_overlapped_offset(&mut slot.ov, expected_off);
        let slice = unsafe { std::slice::from_raw_parts(slot.buf_ptr, padded) };
        let ov_ptr: *mut OVERLAPPED = &mut slot.ov;
        let res = unsafe { WriteFile(dh, Some(slice), None, Some(ov_ptr)) };
        if let Err(e) = res {
            let code = e.code().0 as u32 & 0xFFFF;
            if code != 997 {
                slot.phase = SlotPhase::Free;
                return Err(format!("Async write error (Win32 {code}): {}", dst.display()));
            }
        }
        *write_in_flight = true;
        Ok(())
    };

    if let Err(e) = submit_reads(&mut slots, &mut free_slots, &mut reads_in_flight, write_in_flight) {
        io_err = Some(e);
    }

    while io_err.is_none() && (reads_in_flight > 0 || write_in_flight) {
        if !shared.wait_if_paused() {
            io_err = Some("Cancelled".to_string());
            break;
        }
        let mut transferred = 0u32;
        let mut key = 0usize;
        let mut ov_ptr: *mut OVERLAPPED = std::ptr::null_mut();
        let gq = unsafe { GetQueuedCompletionStatus(iocp, &mut transferred, &mut key, &mut ov_ptr, 250) };
        if ov_ptr.is_null() {
            continue;
        }
        let slot = unsafe { &mut *(ov_ptr as *mut IoSlot) };
        let slot_idx = slot.idx;
        let phase = slot.phase;
        let slot_off = slot.offset;
        let valid_bytes = slot.valid_bytes;
        slot.phase = SlotPhase::Free;

        match phase {
            SlotPhase::Reading => reads_in_flight = reads_in_flight.saturating_sub(1),
            SlotPhase::Writing => write_in_flight = false,
            SlotPhase::Free => {}
        }

        if let Err(e) = gq {
            let code = e.code().0 as u32 & 0xFFFF;
            free_slots.push(slot_idx);
            io_err = Some(format!("Async I/O completion failed (Win32 {code}): {}", dst.display()));
            break;
        }

        match phase {
            SlotPhase::Reading => {
                let got = (transferred as usize).min(valid_bytes);
                ready_by_offset.insert(slot_off, (slot_idx, got));
            }
            SlotPhase::Writing => {
                shared.completed_bytes.fetch_add(valid_bytes as u64, Ordering::Relaxed);
                next_write_expected = write_cursor.next_chunk(slot_cap);
                free_slots.push(slot_idx);
            }
            SlotPhase::Free => {
                free_slots.push(slot_idx);
            }
        }

        if let Err(e) = try_start_write(
            &mut slots,
            &mut ready_by_offset,
            &mut write_in_flight,
            &mut unaligned_eof,
            next_write_expected,
        ) {
            io_err = Some(e);
            break;
        }
        if let Err(e) = submit_reads(&mut slots, &mut free_slots, &mut reads_in_flight, write_in_flight) {
            io_err = Some(e);
            break;
        }
    }

    if reads_in_flight > 0 || write_in_flight {
        unsafe {
            let _ = CancelIoEx(sh, None);
            let _ = CancelIoEx(dh, None);
        }
        while reads_in_flight > 0 || write_in_flight {
            let mut transferred = 0u32;
            let mut key = 0usize;
            let mut ov_ptr: *mut OVERLAPPED = std::ptr::null_mut();
            let _ = unsafe { GetQueuedCompletionStatus(iocp, &mut transferred, &mut key, &mut ov_ptr, 1000) };
            if ov_ptr.is_null() {
                break;
            }
            let slot = unsafe { &mut *(ov_ptr as *mut IoSlot) };
            match slot.phase {
                SlotPhase::Reading => reads_in_flight = reads_in_flight.saturating_sub(1),
                SlotPhase::Writing => write_in_flight = false,
                SlotPhase::Free => {}
            }
            slot.phase = SlotPhase::Free;
        }
    }

    if let Some(e) = io_err {
        drop(_ig);
        drop(_dg);
        drop(_vbuf);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
        return Err(e);
    }

    if unaligned_eof {
        let exact_eof = FILE_END_OF_FILE_INFO {
            EndOfFile: size as i64,
        };
        if unsafe {
            SetFileInformationByHandle(
                dh,
                FileEndOfFileInfo,
                &exact_eof as *const _ as *const _,
                std::mem::size_of::<FILE_END_OF_FILE_INFO>() as u32,
            )
        }
        .is_err()
        {
            let code = unsafe { GetLastError().0 };
            drop(_ig);
            drop(_dg);
            drop(_vbuf);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            return Err(format!("EOF truncate failed (Win32 {code}): {}", dst.display()));
        }
    }

    if mtime.dwHighDateTime != 0 || mtime.dwLowDateTime != 0 {
        unsafe {
            let _ = SetFileTime(dh, None, None, Some(&mtime));
        }
    }
    Ok(())
}

struct CopyExCtx<'a> {
    shared: &'a JobShared,
    prev_reported: AtomicU64,
}

unsafe extern "system" fn copy_ex_progress_cb(
    _total_size: i64,
    total_transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream_number: u32,
    _reason: windows::Win32::Storage::FileSystem::LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _h_src: HANDLE,
    _h_dst: HANDLE,
    lp_data: *const c_void,
) -> windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS {
    if lp_data.is_null() {
        return windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS(0);
    }
    let ctx = unsafe { &*(lp_data as *const CopyExCtx<'_>) };
    let cur = total_transferred.max(0) as u64;
    let prev = ctx.prev_reported.fetch_max(cur, Ordering::Relaxed);
    if cur > prev {
        ctx.shared.completed_bytes.fetch_add(cur - prev, Ordering::Relaxed);
    }
    if !ctx.shared.wait_if_paused() {
        return windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS(1);
    }
    windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS(0)
}

fn copy_file_ex_with_progress(
    src: &Path,
    dst: &Path,
    size: u64,
    shared: &JobShared,
) -> Result<(), String> {
    if !shared.wait_if_paused() {
        return Err("Cancelled".to_string());
    }
    let ctx = CopyExCtx {
        shared,
        prev_reported: AtomicU64::new(0),
    };
    let res = retry_transient_lock(Some(&shared.cancelled), || {
        let mut cancel = BOOL(0);
        let ok = with_two_wide(src, dst, |ws, wd| unsafe {
            CopyFileExW(
                ws,
                wd,
                Some(Some(copy_ex_progress_cb)),
                Some(&ctx as *const _ as *const c_void),
                Some(&mut cancel),
                COPYFILE_FLAGS(0),
            )
            .is_ok()
        });
        if ok {
            Ok(())
        } else if shared.cancelled.load(Ordering::Relaxed) {
            Err(1223)
        } else {
            Err(unsafe { GetLastError().0 })
        }
    });
    match res {
        Ok(()) => {
            let reported = ctx.prev_reported.load(Ordering::Relaxed);
            if size > reported {
                shared.completed_bytes.fetch_add(size - reported, Ordering::Relaxed);
            }
            Ok(())
        }
        Err(_) if shared.cancelled.load(Ordering::Relaxed) => {
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            Err("Cancelled".to_string())
        }
        Err(code) => Err(format!("Copy failed (Win32 {code}): {}", src.display())),
    }
}

fn copy_file_small_cached(
    src: &Path,
    dst: &Path,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    replace_existing: bool,
    shared: &JobShared,
) -> Result<(), String> {
    if !shared.wait_if_paused() {
        return Err("Cancelled".to_string());
    }
    const CLOUD_OR_SPECIAL_ATTRS: u32 = 0x0044_1000;
    let special = (attrs
        & (FILE_ATTRIBUTE_ENCRYPTED.0
            | FILE_ATTRIBUTE_SPARSE_FILE.0
            | FILE_ATTRIBUTE_REPARSE_POINT.0
            | CLOUD_OR_SPECIAL_ATTRS))
        != 0;
    if special {
        return copy_file_ex_with_progress(src, dst, size, shared);
    }

    let sh = match open_src_file_flags(src, FILE_FLAG_SEQUENTIAL_SCAN, Some(&shared.cancelled)) {
        Ok(h) => h,
        _ => return copy_file_ex_with_progress(src, dst, size, shared),
    };
    let _sg = HandleGuard(sh);

    let dh = match create_dst_file_flags(
        dst,
        replace_existing,
        FILE_ATTRIBUTE_NORMAL.0 | FILE_FLAG_SEQUENTIAL_SCAN.0,
        Some(&shared.cancelled),
    ) {
        Ok(h) => h,
        Err(_) => {
            drop(_sg);
            return copy_file_ex_with_progress(src, dst, size, shared);
        }
    };
    let _dg = HandleGuard(dh);

    let mut copied_this_file = 0u64;
    if size > 0 {
        if size >= 131_072 {
            let eof = FILE_END_OF_FILE_INFO {
                EndOfFile: size as i64,
            };
            if unsafe {
                SetFileInformationByHandle(
                    dh,
                    FileEndOfFileInfo,
                    &eof as *const _ as *const _,
                    std::mem::size_of::<FILE_END_OF_FILE_INFO>() as u32,
                )
            }
            .is_err()
            {
                let code = unsafe { GetLastError().0 };
                drop(_dg);
                let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
                return Err(format!("Preallocation failed (Win32 {code}): {}", dst.display()));
            }
        }

        let stream_res = COPY_BUF_SMALL.with(|cell| {
            let mut buf = cell.borrow_mut();
            let cap = buf.len().min(u32::MAX as usize);
            let mut local_bytes = 0u64;
            loop {
                if !shared.wait_if_paused() {
                    return Err("Cancelled".to_string());
                }
                let mut read_n = 0u32;
                let r_ok = unsafe { ReadFile(sh, Some(&mut buf[..cap]), Some(&mut read_n), None) };
                if r_ok.is_err() {
                    let code = unsafe { GetLastError().0 };
                    return Err(format!("Read error ({code}): {}", src.display()));
                }
                if read_n == 0 {
                    break;
                }
                let mut written_total = 0usize;
                while written_total < read_n as usize {
                    let mut wrote = 0u32;
                    let w_ok = unsafe {
                        WriteFile(
                            dh,
                            Some(&buf[written_total..read_n as usize]),
                            Some(&mut wrote),
                            None,
                        )
                    };
                    if w_ok.is_err() || wrote == 0 {
                        let code = unsafe { GetLastError().0 };
                        return Err(format!("Write error ({code}): {}", dst.display()));
                    }
                    written_total += wrote as usize;
                    copied_this_file += wrote as u64;
                    local_bytes += wrote as u64;
                }
                if local_bytes >= 512 * 1024 {
                    shared.completed_bytes.fetch_add(local_bytes, Ordering::Relaxed);
                    local_bytes = 0;
                }
            }
            if local_bytes > 0 {
                shared.completed_bytes.fetch_add(local_bytes, Ordering::Relaxed);
            }
            Ok(())
        });

        if let Err(e) = stream_res {
            drop(_dg);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, None);
            return Err(e);
        }
    }

    if copied_this_file < size {
        shared
            .completed_bytes
            .fetch_add(size - copied_this_file, Ordering::Relaxed);
    }
    if mtime.dwHighDateTime != 0 || mtime.dwLowDateTime != 0 {
        unsafe {
            let _ = SetFileTime(dh, None, None, Some(&mtime));
        }
    }
    Ok(())
}

fn copy_one_item_smart(
    job_id: u64,
    src: &Path,
    dst: &Path,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    replace_existing: bool,
    policy: &CopyPolicy,
    shared: &JobShared,
) -> Result<(), String> {
    if policy.dst_caps.is_fat32 && size > 0xFFFF_FFFF {
        return Err(format!(
            "FAT32 destination cannot store files >= 4 GB ({})",
            src.file_name().and_then(|s| s.to_str()).unwrap_or("file")
        ));
    }

    if size < policy.large_threshold {
        return copy_file_small_cached(src, dst, size, mtime, attrs, replace_existing, shared);
    }

    const CLOUD_ATTRS: u32 = 0x0044_1000;
    let safe_replace_tmp = replace_existing
        && size >= policy.large_threshold
        && policy.dst_caps.free_bytes.is_none_or(|f| f >= size);
    let write_target = if safe_replace_tmp {
        temp_stage_path(dst, job_id)
    } else {
        dst.to_path_buf()
    };

    let special_or_cloud = (attrs
        & (FILE_ATTRIBUTE_ENCRYPTED.0 | FILE_ATTRIBUTE_REPARSE_POINT.0 | CLOUD_ATTRS))
        != 0;

    let copy_res = if policy.src_same_vol_refs && !special_or_cloud {
        match try_refs_block_clone(
            src,
            &write_target,
            size,
            mtime,
            attrs,
            policy.dst_caps.cluster_size,
            shared,
        ) {
            Some(r) => r,
            None => {
                let _lg = shared.acquire_large_stream(2);
                copy_file_overlapped_nobuf(
                    src,
                    &write_target,
                    size,
                    mtime,
                    attrs,
                    policy.dst_caps.sector_align,
                    policy.large_chunk_bytes,
                    policy.large_qd,
                    shared,
                )
            }
        }
    } else if policy.src_remote || policy.dst_caps.is_remote || special_or_cloud {
        copy_file_ex_with_progress(src, &write_target, size, shared)
    } else {
        let _lg = shared.acquire_large_stream(2);
        copy_file_overlapped_nobuf(
            src,
            &write_target,
            size,
            mtime,
            attrs,
            policy.dst_caps.sector_align,
            policy.large_chunk_bytes,
            policy.large_qd,
            shared,
        )
    };

    match copy_res {
        Ok(()) => {
            if safe_replace_tmp {
                fast_move_win32(&write_target, dst, true, Some(&shared.cancelled))?;
            }
            Ok(())
        }
        Err(e) => {
            if safe_replace_tmp {
                let _ = fast_delete_file_win32(&write_target, FILE_ATTRIBUTE_NORMAL.0, None);
            }
            Err(e)
        }
    }
}

fn stat_size_and_filetime(path: &Path) -> (u64, FILETIME) {
    let found = with_wide(path, |w| {
        let mut fd = WIN32_FIND_DATAW::default();
        let h = unsafe {
            FindFirstFileExW(
                w,
                FindExInfoBasic,
                &mut fd as *mut _ as *mut _,
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if let Ok(handle) = h {
            if handle != INVALID_HANDLE_VALUE {
                let sz = ((fd.nFileSizeHigh as u64) << 32) | (fd.nFileSizeLow as u64);
                let ft = fd.ftLastWriteTime;
                unsafe {
                    let _ = FindClose(handle);
                }
                return Some((sz, ft));
            }
        }
        None
    });
    if let Some(res) = found {
        return res;
    }
    let sz = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    (sz, FILETIME::default())
}

fn collect_parent_stats(sources: &[PathBuf]) -> HashMap<PathBuf, HashMap<String, (u32, u64, FILETIME)>> {
    let mut counts: HashMap<PathBuf, usize> = HashMap::new();
    for s in sources {
        if let Some(p) = s.parent() {
            *counts.entry(p.to_path_buf()).or_insert(0) += 1;
        }
    }
    let mut cache = HashMap::new();
    for (dir, cnt) in counts {
        if cnt >= 6 {
            let mut map = HashMap::with_capacity(cnt);
            enumerate_dir_entries_win32(&dir, |name, attrs, size, mtime| {
                map.insert(name.to_string_lossy().to_ascii_lowercase(), (attrs, size, mtime));
            });
            cache.insert(dir, map);
        }
    }
    cache
}

fn enumerate_lower_names(dir: &Path) -> HashSet<String> {
    let mut set = HashSet::new();
    enumerate_dir_entries_win32(dir, |name, _, _, _| {
        set.insert(name.to_string_lossy().to_ascii_lowercase());
    });
    set
}

fn execute_streaming_copy(
    kind: TransferKind,
    job_id: u64,
    sources: &[PathBuf],
    dest_dir: &Path,
    policy: &CopyPolicy,
    shared: Arc<JobShared>,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
    conflict_rx: &Receiver<Option<ConflictDecision>>,
    top_created: &mut Vec<PathBuf>,
    top_results: &mut Vec<Option<(PathBuf, PathBuf)>>,
    cached_decision: &mut Option<ConflictDecision>,
) {
    if policy.dst_caps.is_read_only {
        shared.push_error("Destination volume is write-protected".to_string());
        return;
    }
    if let Err(e) = ensure_dir_win32(dest_dir) {
        shared.push_error(e);
        return;
    }

    if sources.len() == 1 {
        let src = &sources[0];
        if let Some(src_attrs) = path_attrs(src) {
            if (src_attrs & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
                let (sz, ft) = stat_size_and_filetime(src);
                if sz >= policy.large_threshold {
                    let src_name_os = src.file_name().map(|s| s.to_os_string()).unwrap_or_else(|| OsString::from("Item"));
                    let src_name_str = src_name_os.to_string_lossy().into_owned();
                    let needs_unique = kind == TransferKind::Duplicate || src.parent().is_some_and(|p| p == dest_dir);
                    let target = if needs_unique {
                        unique_copy_path(dest_dir, src)
                    } else {
                        dest_dir.join(&src_name_os)
                    };
                    let mut replace = false;
                    let final_dst = if !needs_unique && path_attrs(&target).is_some() {
                        match prompt_conflict(
                            job_id,
                            kind,
                            src,
                            &target,
                            0,
                            &shared,
                            cached_decision,
                            evt_tx,
                            post_wake,
                            conflict_rx,
                        ) {
                            Some(ConflictChoice::Replace) => {
                                replace = true;
                                target
                            }
                            Some(ConflictChoice::Skip) => {
                                shared.skipped.fetch_add(1, Ordering::Relaxed);
                                return;
                            }
                            Some(ConflictChoice::KeepBoth) => unique_keep_both_path(dest_dir, &src_name_str, false),
                            None => return,
                        }
                    } else {
                        target
                    };

                    if !policy.src_same_vol_refs {
                        if let Some(free) = policy.dst_caps.free_bytes {
                            let existing_sz = if replace { stat_size_and_filetime(&final_dst).0 } else { 0 };
                            let net_need = sz.saturating_sub(existing_sz);
                            if free < net_need {
                                shared.push_error(format!(
                                    "Not enough free space on destination (need {}, free {})",
                                    super::format_size(net_need),
                                    super::format_size(free)
                                ));
                                return;
                            }
                        }
                    }

                    shared.set_current_now(&src_name_str);
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                    shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
                    match copy_one_item_smart(job_id, src, &final_dst, sz, ft, src_attrs, replace, policy, &shared) {
                        Ok(()) => {
                            shared.succeeded.fetch_add(1, Ordering::Relaxed);
                            top_created.push(final_dst.clone());
                            *top_results = vec![Some((src.clone(), final_dst))];
                        }
                        Err(e) if e == "Cancelled" => {}
                        Err(e) => shared.push_error(e),
                    }
                    shared.completed_items.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
        }
    }

    let top_failed: Arc<Vec<AtomicBool>> = Arc::new((0..sources.len()).map(|_| AtomicBool::new(false)).collect());
    let mut planned_top: Vec<Option<(PathBuf, PathBuf)>> = vec![None; sources.len()];
    let mut created_dirs_rollback: Vec<PathBuf> = Vec::new();

    let policy_arc = Arc::new(policy.clone());
    let mut small_tx: Option<Sender<Vec<CompactFileWork>>> = None;
    let mut small_handles: Vec<thread::JoinHandle<()>> = Vec::new();
    let mut large_tx: Option<Sender<CompactFileWork>> = None;
    let mut large_handles: Vec<thread::JoinHandle<()>> = Vec::new();

    let spawn_small_lane = |small_tx: &mut Option<Sender<Vec<CompactFileWork>>>,
                            small_handles: &mut Vec<thread::JoinHandle<()>>| {
        if small_tx.is_some() {
            return;
        }
        let (tx, rx) = bounded::<Vec<CompactFileWork>>(256);
        *small_tx = Some(tx);
        for _ in 0..policy.worker_count {
            let rx_c = rx.clone();
            let sh = Arc::clone(&shared);
            let pol = Arc::clone(&policy_arc);
            let tf = Arc::clone(&top_failed);
            small_handles.push(thread::spawn(move || {
                while let Ok(batch) = rx_c.recv() {
                    for item in batch {
                        if !sh.wait_if_paused() {
                            return;
                        }
                        let src = item.dir.src_dir.join(&item.name);
                        let dst = match item.dst_override {
                            Some(ref over) => item.dir.dst_dir.join(over),
                            None => item.dir.dst_dir.join(&item.name),
                        };
                        if let Some(s_name) = src.file_name().and_then(|s| s.to_str()) {
                            sh.set_current_throttled(s_name);
                        }
                        match copy_one_item_smart(
                            job_id,
                            &src,
                            &dst,
                            item.size,
                            item.mtime,
                            item.attrs,
                            item.replace_existing,
                            &pol,
                            &sh,
                        ) {
                            Ok(()) => {
                                sh.succeeded.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(e) => {
                                if let Some(ti) = item.top_idx {
                                    tf[ti].store(true, Ordering::Relaxed);
                                }
                                if e == "Cancelled" {
                                    return;
                                }
                                sh.push_error(e);
                            }
                        }
                        sh.completed_items.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }));
        }
    };

    let large_workers = if policy.dst_caps.is_hdd || policy.dst_caps.is_usb_sd || policy.same_physical_disk {
        1
    } else {
        2
    };
    let spawn_large_lane = |large_tx: &mut Option<Sender<CompactFileWork>>,
                            large_handles: &mut Vec<thread::JoinHandle<()>>| {
        if large_tx.is_some() {
            return;
        }
        let (tx, rx) = bounded::<CompactFileWork>(64);
        *large_tx = Some(tx);
        for _ in 0..large_workers {
            let rx_c = rx.clone();
            let sh = Arc::clone(&shared);
            let pol = Arc::clone(&policy_arc);
            let tf = Arc::clone(&top_failed);
            large_handles.push(thread::spawn(move || {
                while let Ok(item) = rx_c.recv() {
                    if !sh.wait_if_paused() {
                        return;
                    }
                    let src = item.dir.src_dir.join(&item.name);
                    let dst = match item.dst_override {
                        Some(ref over) => item.dir.dst_dir.join(over),
                        None => item.dir.dst_dir.join(&item.name),
                    };
                    if let Some(s_name) = src.file_name().and_then(|s| s.to_str()) {
                        sh.set_current_throttled(s_name);
                    }
                    match copy_one_item_smart(
                        job_id,
                        &src,
                        &dst,
                        item.size,
                        item.mtime,
                        item.attrs,
                        item.replace_existing,
                        &pol,
                        &sh,
                    ) {
                        Ok(()) => {
                            sh.succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => {
                            if let Some(ti) = item.top_idx {
                                tf[ti].store(true, Ordering::Relaxed);
                            }
                            if e == "Cancelled" {
                                return;
                            }
                            sh.push_error(e);
                        }
                    }
                    sh.completed_items.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }
    };

    let mut cur_batch: Vec<CompactFileWork> = Vec::with_capacity(64);
    let flush_batch = |batch: &mut Vec<CompactFileWork>,
                       stx: &mut Option<Sender<Vec<CompactFileWork>>>,
                       shs: &mut Vec<thread::JoinHandle<()>>|
     -> bool {
        if batch.is_empty() {
            return true;
        }
        spawn_small_lane(stx, shs);
        let send_vec = std::mem::replace(batch, Vec::with_capacity(64));
        stx.as_ref().is_some_and(|tx| tx.send(send_vec).is_ok())
    };
    let enqueue_work = |item: CompactFileWork,
                        batch: &mut Vec<CompactFileWork>,
                        stx: &mut Option<Sender<Vec<CompactFileWork>>>,
                        shs: &mut Vec<thread::JoinHandle<()>>,
                        ltx: &mut Option<Sender<CompactFileWork>>,
                        lhs: &mut Vec<thread::JoinHandle<()>>|
     -> bool {
        if item.size >= policy_arc.large_threshold {
            spawn_large_lane(ltx, lhs);
            ltx.as_ref().is_some_and(|tx| tx.send(item).is_ok())
        } else {
            batch.push(item);
            if batch.len() >= 64 {
                flush_batch(batch, stx, shs)
            } else {
                true
            }
        }
    };

    let use_dst_set = kind == TransferKind::Duplicate || sources.len() >= 4;
    let mut dst_lower = if use_dst_set {
        Some(enumerate_lower_names(dest_dir))
    } else {
        None
    };
    let parent_cache = if sources.len() >= 6 {
        collect_parent_stats(sources)
    } else {
        HashMap::new()
    };
    let mut top_dir_pairs: HashMap<PathBuf, Arc<DirPair>> = HashMap::new();
    let mut known_sum_bytes = 0u64;
    let mut disk_space_failed = false;

    let total_top = sources.len();
    for (top_idx, src) in sources.iter().enumerate() {
        if shared.cancelled.load(Ordering::Relaxed) || disk_space_failed {
            break;
        }
        let src_name_os = src
            .file_name()
            .map(|s| s.to_os_string())
            .unwrap_or_else(|| OsString::from("Item"));
        let src_name_str = src_name_os.to_string_lossy().into_owned();
        let src_name_lower = src_name_str.to_ascii_lowercase();
        let src_parent = src.parent().unwrap_or(dest_dir);

        let cached_entry = parent_cache
            .get(src_parent)
            .and_then(|m| m.get(&src_name_lower))
            .copied();

        let (src_attrs, known_sz, known_ft) = match cached_entry {
            Some((a, sz, ft)) => (a, Some(sz), Some(ft)),
            None => match path_attrs(src) {
                Some(a) => (a, None, None),
                None => {
                    top_failed[top_idx].store(true, Ordering::Relaxed);
                    shared.push_error(format!("Missing source: {}", src.display()));
                    continue;
                }
            },
        };
        let is_dir = (src_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;

        if is_dir && is_subpath_ci(dest_dir, src) && kind != TransferKind::Duplicate {
            top_failed[top_idx].store(true, Ordering::Relaxed);
            shared.push_error(format!("Cannot copy/move '{}' into itself", src_name_str));
            continue;
        }

        let needs_unique_name = kind == TransferKind::Duplicate
            || src.parent().is_some_and(|p| p == dest_dir);

        let target_top = if needs_unique_name {
            if let Some(ref mut set) = dst_lower {
                let uname = unique_copy_name_in_set(set, &src_name_str, is_dir);
                dest_dir.join(uname)
            } else {
                unique_copy_path(dest_dir, src)
            }
        } else {
            dest_dir.join(&src_name_os)
        };

        if !is_dir {
            let mut replace = false;
            let dst_exists = if !needs_unique_name {
                if let Some(ref set) = dst_lower {
                    set.contains(&src_name_lower)
                } else {
                    path_attrs(&target_top).is_some()
                }
            } else {
                false
            };

            let final_top_dst = if dst_exists {
                let remaining = total_top.saturating_sub(top_idx + 1);
                match prompt_conflict(
                    job_id,
                    kind,
                    src,
                    &target_top,
                    remaining,
                    &shared,
                    cached_decision,
                    evt_tx,
                    post_wake,
                    conflict_rx,
                ) {
                    Some(ConflictChoice::Replace) => {
                        replace = true;
                        target_top
                    }
                    Some(ConflictChoice::Skip) => {
                        shared.skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    Some(ConflictChoice::KeepBoth) => {
                        if let Some(ref mut set) = dst_lower {
                            let kn = unique_keep_both_name_in_set(set, &src_name_str, false);
                            dest_dir.join(kn)
                        } else {
                            unique_keep_both_path(dest_dir, &src_name_str, false)
                        }
                    }
                    None => break,
                }
            } else {
                if let Some(ref mut set) = dst_lower {
                    if !needs_unique_name {
                        set.insert(src_name_lower);
                    }
                }
                target_top
            };

            let (sz, ft) = match (known_sz, known_ft) {
                (Some(s), Some(t)) => (s, t),
                _ => stat_size_and_filetime(src),
            };
            if !policy.src_same_vol_refs {
                if let Some(free) = policy.dst_caps.free_bytes {
                    let existing_sz = if replace { stat_size_and_filetime(&final_top_dst).0 } else { 0 };
                    known_sum_bytes = known_sum_bytes.saturating_add(sz.saturating_sub(existing_sz));
                    if known_sum_bytes > free {
                        shared.push_error(format!(
                            "Not enough free space on destination (free {})",
                            super::format_size(free)
                        ));
                        top_failed[top_idx].store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }

            let pair = top_dir_pairs
                .entry(src_parent.to_path_buf())
                .or_insert_with(|| {
                    Arc::new(DirPair {
                        src_dir: src_parent.to_path_buf(),
                        dst_dir: dest_dir.to_path_buf(),
                    })
                })
                .clone();
            let dst_override = (final_top_dst.file_name() != Some(src_name_os.as_os_str()))
                .then(|| final_top_dst.file_name().map(|s| s.to_os_string()))
                .flatten();
            planned_top[top_idx] = Some((src.clone(), final_top_dst));
            shared.total_items.fetch_add(1, Ordering::Relaxed);
            shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
            let ok_send = enqueue_work(
                CompactFileWork {
                    dir: pair,
                    name: src_name_os,
                    size: sz,
                    mtime: ft,
                    attrs: src_attrs,
                    dst_override,
                    replace_existing: replace,
                    top_idx: Some(top_idx),
                },
                &mut cur_batch,
                &mut small_tx,
                &mut small_handles,
                &mut large_tx,
                &mut large_handles,
            );
            if !ok_send {
                break;
            }
            continue;
        }

        let top_dst_attrs = if needs_unique_name {
            None
        } else {
            path_attrs(&target_top)
        };
        let (top_dst, top_is_brand_new) = if let Some(da) = top_dst_attrs {
            if (da & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
                match prompt_conflict(
                    job_id,
                    kind,
                    src,
                    &target_top,
                    total_top.saturating_sub(top_idx + 1),
                    &shared,
                    cached_decision,
                    evt_tx,
                    post_wake,
                    conflict_rx,
                ) {
                    Some(ConflictChoice::KeepBoth) => {
                        let keep = if let Some(ref mut set) = dst_lower {
                            let kn = unique_keep_both_name_in_set(set, &src_name_str, true);
                            dest_dir.join(kn)
                        } else {
                            unique_keep_both_path(dest_dir, &src_name_str, true)
                        };
                        (keep, true)
                    }
                    Some(ConflictChoice::Skip) => {
                        shared.skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    Some(ConflictChoice::Replace) => {
                        let _ = fast_delete_file_win32(&target_top, FILE_ATTRIBUTE_NORMAL.0, Some(&shared.cancelled));
                        (target_top, true)
                    }
                    None => break,
                }
            } else {
                (target_top, false)
            }
        } else {
            if let Some(ref mut set) = dst_lower {
                if !needs_unique_name {
                    set.insert(src_name_lower);
                }
            }
            (target_top, true)
        };

        planned_top[top_idx] = Some((src.clone(), top_dst.clone()));
        let mut skipped_any_in_tree = false;

        let mut stack: Vec<(PathBuf, PathBuf, bool)> = vec![(src.clone(), top_dst, top_is_brand_new)];
        while let Some((cur_src_dir, cur_dst_dir, brand_new)) = stack.pop() {
            if shared.cancelled.load(Ordering::Relaxed) || disk_space_failed {
                break;
            }
            let dir_already_existed = if brand_new {
                if let Err(e) = fast_create_dir_direct(&cur_dst_dir, true) {
                    top_failed[top_idx].store(true, Ordering::Relaxed);
                    shared.push_error(e);
                    continue;
                }
                created_dirs_rollback.push(cur_dst_dir.clone());
                false
            } else {
                let existed = path_attrs(&cur_dst_dir)
                    .is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0);
                if !existed {
                    if let Err(e) = fast_create_dir_direct(&cur_dst_dir, false) {
                        top_failed[top_idx].store(true, Ordering::Relaxed);
                        shared.push_error(e);
                        continue;
                    }
                    created_dirs_rollback.push(cur_dst_dir.clone());
                }
                existed
            };

            let pair = Arc::new(DirPair {
                src_dir: cur_src_dir.clone(),
                dst_dir: cur_dst_dir.clone(),
            });

            let mut cur_dst_names = if dir_already_existed {
                Some(enumerate_lower_names(&cur_dst_dir))
            } else {
                None
            };

            let mut subdir_batch: Vec<(OsString, bool)> = Vec::new();
            enumerate_dir_entries_win32(&cur_src_dir, |name, attrs, size, mtime| {
                if shared.cancelled.load(Ordering::Relaxed) || disk_space_failed {
                    return;
                }
                if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    let sub_brand_new = match cur_dst_names {
                        Some(ref set) => !set.contains(&name.to_string_lossy().to_ascii_lowercase()),
                        None => true,
                    };
                    subdir_batch.push((name, sub_brand_new));
                    return;
                }

                if !policy.src_same_vol_refs {
                    if let Some(free) = policy.dst_caps.free_bytes {
                        known_sum_bytes = known_sum_bytes.saturating_add(size);
                        if known_sum_bytes > free {
                            shared.push_error(format!(
                                "Not enough free space on destination (free {})",
                                super::format_size(free)
                            ));
                            disk_space_failed = true;
                            top_failed[top_idx].store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }

                let mut replace = false;
                let mut dst_override = None;
                let has_conflict = cur_dst_names
                    .as_ref()
                    .is_some_and(|set| set.contains(&name.to_string_lossy().to_ascii_lowercase()));

                if has_conflict {
                    let f_src = cur_src_dir.join(&name);
                    let f_dst = cur_dst_dir.join(&name);
                    match prompt_conflict(
                        job_id,
                        kind,
                        &f_src,
                        &f_dst,
                        0,
                        &shared,
                        cached_decision,
                        evt_tx,
                        post_wake,
                        conflict_rx,
                    ) {
                        Some(ConflictChoice::Replace) => replace = true,
                        Some(ConflictChoice::Skip) => {
                            shared.skipped.fetch_add(1, Ordering::Relaxed);
                            skipped_any_in_tree = true;
                            return;
                        }
                        Some(ConflictChoice::KeepBoth) => {
                            let fname_s = name.to_string_lossy().into_owned();
                            let keep = if let Some(ref mut set) = cur_dst_names {
                                let kn = unique_keep_both_name_in_set(set, &fname_s, false);
                                cur_dst_dir.join(kn)
                            } else {
                                unique_keep_both_path(&cur_dst_dir, &fname_s, false)
                            };
                            dst_override = keep.file_name().map(|s| s.to_os_string());
                        }
                        None => {
                            shared.cancelled.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }

                shared.total_items.fetch_add(1, Ordering::Relaxed);
                shared.total_bytes.fetch_add(size, Ordering::Relaxed);
                let _ = enqueue_work(
                    CompactFileWork {
                        dir: Arc::clone(&pair),
                        name,
                        size,
                        mtime,
                        attrs,
                        dst_override,
                        replace_existing: replace,
                        top_idx: Some(top_idx),
                    },
                    &mut cur_batch,
                    &mut small_tx,
                    &mut small_handles,
                    &mut large_tx,
                    &mut large_handles,
                );
            });

            for (sub_name, sub_bn) in subdir_batch.into_iter().rev() {
                stack.push((cur_src_dir.join(&sub_name), cur_dst_dir.join(&sub_name), sub_bn));
            }
            if disk_space_failed {
                break;
            }
        }

        if skipped_any_in_tree {
            top_failed[top_idx].store(true, Ordering::Relaxed);
        }
    }

    let _ = flush_batch(&mut cur_batch, &mut small_tx, &mut small_handles);
    drop(small_tx);
    drop(large_tx);
    for h in small_handles {
        let _ = h.join();
    }
    for h in large_handles {
        let _ = h.join();
    }

    let cancelled = shared.cancelled.load(Ordering::Relaxed);
    if cancelled {
        for d in created_dirs_rollback.into_iter().rev() {
            let _ = fast_remove_empty_dir_win32(&d, None);
        }
    }

    top_results.clear();
    for (ti, opt) in planned_top.into_iter().enumerate() {
        let failed = cancelled || top_failed[ti].load(Ordering::Relaxed);
        if let Some((s, d)) = opt {
            if !failed && path_attrs(&d).is_some() {
                if top_created.len() < 4096 {
                    top_created.push(d.clone());
                }
                top_results.push(Some((s, d)));
            } else {
                top_results.push(None);
            }
        } else {
            top_results.push(None);
        }
    }
}

fn execute_same_volume_move_recursive(
    job_id: u64,
    src: &Path,
    dst: &Path,
    shared: &JobShared,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
    conflict_rx: &Receiver<Option<ConflictDecision>>,
    cached_decision: &mut Option<ConflictDecision>,
    moved_pairs: &mut Vec<(PathBuf, PathBuf)>,
    top_level: bool,
    primary_select: &mut Option<PathBuf>,
) -> bool {
    if !shared.wait_if_paused() {
        return false;
    }
    if src == dst {
        return true;
    }
    let Some(src_attrs) = path_attrs(src) else {
        shared.push_error(format!("Missing source: {}", src.display()));
        return true;
    };
    let src_is_dir = (src_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    let dst_attrs = path_attrs(dst);

    if dst_attrs.is_none() {
        if let Some(s_name) = src.file_name().and_then(|s| s.to_str()) {
            shared.set_current_throttled(s_name);
        }
        match fast_move_win32(src, dst, false, Some(&shared.cancelled)) {
            Ok(()) => {
                shared.succeeded.fetch_add(1, Ordering::Relaxed);
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
                if moved_pairs.len() < 50_000 {
                    moved_pairs.push((src.to_path_buf(), dst.to_path_buf()));
                }
                if top_level && primary_select.is_none() {
                    *primary_select = Some(dst.to_path_buf());
                }
            }
            Err(e) => shared.push_error(e),
        }
        return true;
    }

    let dst_is_dir = dst_attrs.is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0);
    if src_is_dir && dst_is_dir {
        let mut children = Vec::new();
        enumerate_dir_entries_win32(src, |name, _, _, _| {
            children.push(name);
        });
        if children.len() > 1 {
            shared.total_items.fetch_add((children.len() - 1) as u64, Ordering::Relaxed);
        }
        let had_children = !children.is_empty();
        for name in children {
            let c_src = src.join(&name);
            let c_dst = dst.join(&name);
            if !execute_same_volume_move_recursive(
                job_id,
                &c_src,
                &c_dst,
                shared,
                evt_tx,
                post_wake,
                conflict_rx,
                cached_decision,
                moved_pairs,
                false,
                primary_select,
            ) {
                return false;
            }
        }
        let mut any_left = false;
        enumerate_dir_entries_win32(src, |_, _, _, _| {
            any_left = true;
        });
        if !any_left {
            if fast_remove_empty_dir_win32(src, Some(&shared.cancelled)).is_ok() && !had_children {
                shared.succeeded.fetch_add(1, Ordering::Relaxed);
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
            }
        }
        if top_level && primary_select.is_none() {
            *primary_select = Some(dst.to_path_buf());
        }
        return true;
    }

    match prompt_conflict(
        job_id,
        TransferKind::Move,
        src,
        dst,
        0,
        shared,
        cached_decision,
        evt_tx,
        post_wake,
        conflict_rx,
    ) {
        Some(ConflictChoice::Replace) => {
            if dst_is_dir && !src_is_dir {
                let _ = remove_tree_fast_sync(dst, Some(&shared.cancelled));
            } else if !dst_is_dir && src_is_dir {
                let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0, Some(&shared.cancelled));
            }
            match fast_move_win32(src, dst, true, Some(&shared.cancelled)) {
                Ok(()) => {
                    shared.succeeded.fetch_add(1, Ordering::Relaxed);
                    shared.completed_items.fetch_add(1, Ordering::Relaxed);
                    if moved_pairs.len() < 50_000 {
                        moved_pairs.push((src.to_path_buf(), dst.to_path_buf()));
                    }
                    if top_level && primary_select.is_none() {
                        *primary_select = Some(dst.to_path_buf());
                    }
                }
                Err(e) => shared.push_error(e),
            }
            true
        }
        Some(ConflictChoice::Skip) => {
            shared.skipped.fetch_add(1, Ordering::Relaxed);
            true
        }
        Some(ConflictChoice::KeepBoth) => {
            let parent = dst.parent().unwrap_or_else(|| Path::new(""));
            let sname = src.file_name().and_then(|s| s.to_str()).unwrap_or("Item");
            let keep = unique_keep_both_path(parent, sname, src_is_dir);
            match fast_move_win32(src, &keep, false, Some(&shared.cancelled)) {
                Ok(()) => {
                    shared.succeeded.fetch_add(1, Ordering::Relaxed);
                    shared.completed_items.fetch_add(1, Ordering::Relaxed);
                    if moved_pairs.len() < 50_000 {
                        moved_pairs.push((src.to_path_buf(), keep.clone()));
                    }
                    if top_level && primary_select.is_none() {
                        *primary_select = Some(keep);
                    }
                }
                Err(e) => shared.push_error(e),
            }
            true
        }
        None => false,
    }
}

fn execute_same_volume_moves_fast(
    fast_moves: Vec<(PathBuf, PathBuf)>,
    shared: &Arc<JobShared>,
    moved_pairs: &mut Vec<(PathBuf, PathBuf)>,
    primary_select: &mut Option<PathBuf>,
) -> Vec<(PathBuf, PathBuf)> {
    if fast_moves.is_empty() {
        return Vec::new();
    }
    if primary_select.is_none() {
        *primary_select = Some(fast_moves[0].1.clone());
    }
    let mut fallback_conflicts = Vec::new();
    for (src, dst) in fast_moves {
        if !shared.wait_if_paused() {
            break;
        }
        if src == dst {
            continue;
        }
        if let Some(s_name) = src.file_name().and_then(|s| s.to_str()) {
            shared.set_current_throttled(s_name);
        }
        match fast_move_same_vol_win32(&src, &dst, Some(&shared.cancelled)) {
            Ok(()) => {
                shared.succeeded.fetch_add(1, Ordering::Relaxed);
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
                if moved_pairs.len() < 50_000 {
                    moved_pairs.push((src, dst));
                }
            }
            Err(183 | 80) => {
                fallback_conflicts.push((src, dst));
            }
            Err(code) => {
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
                shared.push_error(format!("Move failed (Win32 {code}): {}", src.display()));
            }
        }
    }
    fallback_conflicts
}

fn remove_tree_fast_sync(root: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let Some(root_attrs) = path_attrs(root) else {
        return Ok(());
    };
    if (root_attrs & FILE_ATTRIBUTE_DIRECTORY.0) == 0 || (root_attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        if (root_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
            return fast_remove_empty_dir_win32(root, cancel);
        }
        return fast_delete_file_win32(root, root_attrs, cancel);
    }

    let mut dirs = Vec::new();
    let mut stack = vec![DeleteDirNode {
        path: root.to_path_buf(),
        depth: 0,
    }];
    while let Some(node) = stack.pop() {
        let cur_path = node.path.clone();
        let cur_depth = node.depth;
        dirs.push(node);
        let mut subdirs = Vec::new();
        enumerate_dir_entries_win32(&cur_path, |name, attrs, _, _| {
            if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                subdirs.push(name);
            } else {
                let fp = cur_path.join(name);
                let _ = fast_delete_file_win32(&fp, attrs, cancel);
            }
        });
        for sub in subdirs {
            stack.push(DeleteDirNode {
                path: cur_path.join(sub),
                depth: cur_depth + 1,
            });
        }
    }

    dirs.sort_by(|a, b| b.depth.cmp(&a.depth));
    for d in dirs {
        fast_remove_empty_dir_win32(&d.path, cancel)?;
    }
    Ok(())
}

fn execute_parallel_permanent_delete(
    sources: &[PathBuf],
    shared: Arc<JobShared>,
    track_bytes: bool,
) {
    let n_workers = if sources.len() == 1 && path_attrs(&sources[0]).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) == 0) {
        let s = &sources[0];
        if let Some(a) = path_attrs(s) {
            if let Some(name) = s.file_name().and_then(|x| x.to_str()) {
                shared.set_current_now(name);
            }
            if track_bytes {
                let sz = stat_size_and_filetime(s).0;
                shared.total_items.store(1, Ordering::Relaxed);
                shared.total_bytes.store(sz, Ordering::Relaxed);
                match fast_delete_file_win32(s, a, Some(&shared.cancelled)) {
                    Ok(()) => {
                        shared.succeeded.fetch_add(1, Ordering::Relaxed);
                        shared.completed_bytes.fetch_add(sz, Ordering::Relaxed);
                    }
                    Err(e) => shared.push_error(e),
                }
            } else {
                match fast_delete_file_win32(s, a, Some(&shared.cancelled)) {
                    Ok(()) => {}
                    Err(e) => shared.push_error(e),
                }
            }
            if track_bytes {
                shared.completed_items.store(1, Ordering::Relaxed);
            }
        }
        return;
    } else {
        thread::available_parallelism()
            .map(|n| n.get().clamp(4, 12))
            .unwrap_or(6)
    };

    let (batch_tx, batch_rx) = bounded::<Vec<CompactDeleteFile>>(256);
    let mut handles = Vec::with_capacity(n_workers);
    for _ in 0..n_workers {
        let rx = batch_rx.clone();
        let sh = Arc::clone(&shared);
        handles.push(thread::spawn(move || {
            while let Ok(batch) = rx.recv() {
                for item in batch {
                    if !sh.wait_if_paused() {
                        return;
                    }
                    let fp = item.dir.join(&item.name);
                    if let Some(s) = fp.file_name().and_then(|x| x.to_str()) {
                        sh.set_current_throttled(s);
                    }
                    match fast_delete_file_win32(&fp, item.attrs, Some(&sh.cancelled)) {
                        Ok(()) => {
                            if track_bytes {
                                sh.succeeded.fetch_add(1, Ordering::Relaxed);
                                sh.completed_bytes.fetch_add(item.size, Ordering::Relaxed);
                            }
                        }
                        Err(e) => sh.push_error(e),
                    }
                    if track_bytes {
                        sh.completed_items.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }));
    }
    drop(batch_rx);

    let mut cur_batch: Vec<CompactDeleteFile> = Vec::with_capacity(64);
    let flush_batch = |batch: &mut Vec<CompactDeleteFile>, tx: &Sender<Vec<CompactDeleteFile>>| -> bool {
        if batch.is_empty() {
            return true;
        }
        let send_vec = std::mem::replace(batch, Vec::with_capacity(64));
        tx.send(send_vec).is_ok()
    };

    let parent_cache = if sources.len() >= 12 {
        collect_parent_stats(sources)
    } else {
        HashMap::new()
    };
    let mut flat_parent_arcs: HashMap<PathBuf, Arc<PathBuf>> = HashMap::new();
    let mut dirs_by_depth: Vec<Vec<PathBuf>> = Vec::new();
    let record_dir = |dirs_by_depth: &mut Vec<Vec<PathBuf>>, depth: usize, path: PathBuf| {
        if depth >= dirs_by_depth.len() {
            dirs_by_depth.resize_with(depth + 1, Vec::new);
        }
        dirs_by_depth[depth].push(path);
    };

    for src in sources {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let src_parent = src.parent().unwrap_or_else(|| Path::new(""));
        let src_name_os = src
            .file_name()
            .map(|s| s.to_os_string())
            .unwrap_or_default();
        let src_name_lower = src_name_os.to_string_lossy().to_ascii_lowercase();

        let cached_entry = parent_cache
            .get(src_parent)
            .and_then(|m| m.get(&src_name_lower))
            .copied();

        let (attrs, size_hint) = match cached_entry {
            Some((a, sz, _)) => (a, Some(sz)),
            None => match path_attrs(src) {
                Some(a) => (a, None),
                None => continue,
            },
        };

        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
        if !is_dir || is_reparse {
            if is_dir {
                record_dir(&mut dirs_by_depth, 0, src.clone());
                if track_bytes {
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                }
            } else if !src_name_os.is_empty() {
                let sz = if track_bytes {
                    size_hint.unwrap_or_else(|| {
                        if sources.len() > 16 {
                            0
                        } else {
                            stat_size_and_filetime(src).0
                        }
                    })
                } else {
                    0
                };
                let dir_arc = flat_parent_arcs
                    .entry(src_parent.to_path_buf())
                    .or_insert_with(|| Arc::new(src_parent.to_path_buf()))
                    .clone();
                if track_bytes {
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                    shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
                }
                cur_batch.push(CompactDeleteFile {
                    dir: dir_arc,
                    name: src_name_os,
                    attrs,
                    size: sz,
                });
                if cur_batch.len() >= 64 && !flush_batch(&mut cur_batch, &batch_tx) {
                    break;
                }
            }
            continue;
        }

        let mut stack = vec![DeleteDirNode {
            path: src.clone(),
            depth: 0,
        }];
        while let Some(node) = stack.pop() {
            if shared.cancelled.load(Ordering::Relaxed) {
                break;
            }
            let dir_arc = Arc::new(node.path.clone());
            let cur_depth = node.depth as usize;
            record_dir(&mut dirs_by_depth, cur_depth, node.path);
            if track_bytes {
                shared.total_items.fetch_add(1, Ordering::Relaxed);
            }

            let mut subdirs = Vec::new();
            enumerate_dir_entries_win32(&dir_arc, |name, cattrs, size, _| {
                if (cattrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    subdirs.push(name);
                } else {
                    if track_bytes {
                        shared.total_items.fetch_add(1, Ordering::Relaxed);
                        shared.total_bytes.fetch_add(size, Ordering::Relaxed);
                    }
                    cur_batch.push(CompactDeleteFile {
                        dir: Arc::clone(&dir_arc),
                        name,
                        attrs: cattrs,
                        size,
                    });
                    if cur_batch.len() >= 64 {
                        let _ = flush_batch(&mut cur_batch, &batch_tx);
                    }
                }
            });
            for sub in subdirs {
                stack.push(DeleteDirNode {
                    path: dir_arc.join(sub),
                    depth: (cur_depth + 1) as u32,
                });
            }
        }
    }

    let _ = flush_batch(&mut cur_batch, &batch_tx);
    drop(batch_tx);
    for h in handles {
        let _ = h.join();
    }

    for level in dirs_by_depth.into_iter().rev() {
        if level.is_empty() || shared.cancelled.load(Ordering::Relaxed) {
            continue;
        }
        if level.len() < 16 {
            for d in level {
                if !shared.wait_if_paused() {
                    break;
                }
                if let Err(e) = fast_remove_empty_dir_win32(&d, Some(&shared.cancelled)) {
                    shared.push_error(e);
                } else if track_bytes {
                    shared.succeeded.fetch_add(1, Ordering::Relaxed);
                }
                if track_bytes {
                    shared.completed_items.fetch_add(1, Ordering::Relaxed);
                }
            }
        } else {
            let level_arc = Arc::new(level);
            let next = Arc::new(AtomicUsize::new(0));
            let total = level_arc.len();
            let dw = n_workers.min(total);
            let mut dhandles = Vec::with_capacity(dw);
            for _ in 0..dw {
                let lv = Arc::clone(&level_arc);
                let nx = Arc::clone(&next);
                let sh = Arc::clone(&shared);
                dhandles.push(thread::spawn(move || loop {
                    if !sh.wait_if_paused() {
                        break;
                    }
                    let start = nx.fetch_add(8, Ordering::Relaxed);
                    if start >= total {
                        break;
                    }
                    let end = (start + 8).min(total);
                    for d in &lv[start..end] {
                        if let Err(e) = fast_remove_empty_dir_win32(d, Some(&sh.cancelled)) {
                            sh.push_error(e);
                        } else if track_bytes {
                            sh.succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        if track_bytes {
                            sh.completed_items.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }));
            }
            for dh in dhandles {
                let _ = dh.join();
            }
        }
    }
}

fn execute_recycle_bin_delete(sources: &[PathBuf], shared: Arc<JobShared>) {
    shared.total_items.store(sources.len() as u64, Ordering::Relaxed);
    for chunk in sources.chunks(128) {
        if !shared.wait_if_paused() {
            break;
        }
        if let Some(first_name) = chunk.first().and_then(|p| p.file_name()).and_then(|s| s.to_str()) {
            shared.set_current_now(first_name);
        }
        match super::ops::delete_items(chunk, false) {
            Ok(()) => {
                let n = chunk.len() as u64;
                shared.succeeded.fetch_add(n, Ordering::Relaxed);
                shared.completed_items.fetch_add(n, Ordering::Relaxed);
            }
            Err(e) => {
                shared.push_error(e);
                shared.completed_items.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            }
        }
    }
}

fn execute_transfer_job(
    job_id: u64,
    kind: TransferKind,
    sources: Vec<PathBuf>,
    dest_dir: Option<PathBuf>,
    is_undo: bool,
    control: TransferControl,
    conflict_rx: Receiver<Option<ConflictDecision>>,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
) -> TransferResult {
    let start = Instant::now();
    let shared = JobShared::new(&control);
    let mut affected_set: HashSet<PathBuf> = HashSet::new();
    for s in &sources {
        if let Some(p) = s.parent() {
            affected_set.insert(p.to_path_buf());
        }
    }
    if let Some(ref d) = dest_dir {
        affected_set.insert(d.clone());
    }

    let label = if let Some(ref d) = dest_dir {
        let dn = d.file_name().and_then(|s| s.to_str()).unwrap_or("Folder");
        format!("{} {} item(s) to {}", kind.verb_ing(), sources.len(), dn)
    } else {
        format!("{} {} item(s)", kind.verb_ing(), sources.len())
    };
    let source_label = sources
        .first()
        .and_then(|s| s.parent())
        .map(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let dest_label = dest_dir
        .as_ref()
        .map(|d| {
            d.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| d.to_string_lossy().into_owned())
        })
        .unwrap_or_default();

    let _ = evt_tx.send(super::FsEvent::TransferProgress {
        snapshot: TransferProgressSnapshot {
            job_id,
            kind,
            label: label.clone(),
            source_label: source_label.clone(),
            dest_label: dest_label.clone(),
            current_item: String::new(),
            completed_items: 0,
            total_items: sources.len() as u64,
            completed_bytes: 0,
            total_bytes: 0,
            bytes_per_sec: 0.0,
            eta_secs: None,
            paused: false,
        },
    });
    post_wake();

    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let ticker = spawn_progress_ticker(
        job_id,
        kind,
        label,
        source_label,
        dest_label,
        Arc::clone(&shared),
        Arc::clone(&stop_signal),
        evt_tx.clone(),
        post_wake,
    );

    let mut moved_pairs = Vec::new();
    let mut created_paths = Vec::new();
    let mut primary_select = None;
    let mut cached_decision: Option<ConflictDecision> = None;

    match kind {
        TransferKind::DeletePermanent => {
            execute_parallel_permanent_delete(&sources, Arc::clone(&shared), true);
        }
        TransferKind::DeleteRecycle => {
            execute_recycle_bin_delete(&sources, Arc::clone(&shared));
        }
        TransferKind::Compress | TransferKind::Extract => {}
        TransferKind::Copy | TransferKind::Duplicate => {
            if let Some(ref dst) = dest_dir {
                let policy = CopyPolicy::determine(sources.first().map(|p| p.as_path()), dst);
                let mut top_res = Vec::new();
                execute_streaming_copy(
                    kind,
                    job_id,
                    &sources,
                    dst,
                    &policy,
                    Arc::clone(&shared),
                    evt_tx,
                    post_wake,
                    &conflict_rx,
                    &mut created_paths,
                    &mut top_res,
                    &mut cached_decision,
                );
                primary_select = created_paths.first().cloned();
            }
        }
        TransferKind::Move => {
            if let Some(ref dst) = dest_dir {
                if let Err(e) = ensure_dir_win32(dst) {
                    shared.push_error(e);
                } else {
                    let dst_vol = volume_root_for(dst);
                    let mut parent_vol_same: HashMap<PathBuf, bool> = HashMap::new();
                    let mut same_vol_sources = Vec::new();
                    let mut cross_vol_sources = Vec::new();

                    for s in &sources {
                        if is_subpath_ci(dst, s) {
                            let nm = s.file_name().and_then(|x| x.to_str()).unwrap_or("folder");
                            shared.push_error(format!("Cannot move '{nm}' into itself"));
                            continue;
                        }
                        let is_same = if let Some(ref dv) = dst_vol {
                            if let Some(parent) = s.parent() {
                                if let Some(&cached) = parent_vol_same.get(parent) {
                                    cached
                                } else {
                                    let res = volume_root_for(parent)
                                        .map(|pv| pv == *dv)
                                        .unwrap_or_else(|| same_volume(s, dst));
                                    parent_vol_same.insert(parent.to_path_buf(), res);
                                    res
                                }
                            } else {
                                volume_root_for(s)
                                    .map(|sv| sv == *dv)
                                    .unwrap_or_else(|| same_volume(s, dst))
                            }
                        } else {
                            same_volume(s, dst)
                        };
                        if is_same {
                            same_vol_sources.push(s.clone());
                        } else {
                            cross_vol_sources.push(s.clone());
                        }
                    }

                    shared.total_items.store(same_vol_sources.len() as u64, Ordering::Relaxed);
                    if same_vol_sources.len() == 1 {
                        let s = &same_vol_sources[0];
                        let nm = s.file_name().unwrap_or_default();
                        let target = dst.join(nm);
                        let _ = execute_same_volume_move_recursive(
                            job_id,
                            s,
                            &target,
                            &shared,
                            evt_tx,
                            post_wake,
                            &conflict_rx,
                            &mut cached_decision,
                            &mut moved_pairs,
                            true,
                            &mut primary_select,
                        );
                    } else if !same_vol_sources.is_empty() {
                        let dst_lower = enumerate_lower_names(dst);
                        let mut fast_moves = Vec::with_capacity(same_vol_sources.len());
                        let mut conflict_moves = Vec::new();
                        for s in same_vol_sources {
                            let nm = s.file_name().unwrap_or_default();
                            let lower = nm.to_string_lossy().to_ascii_lowercase();
                            let target = dst.join(nm);
                            if dst_lower.contains(&lower) {
                                conflict_moves.push((s, target));
                            } else {
                                fast_moves.push((s, target));
                            }
                        }
                        let extra_conflicts = execute_same_volume_moves_fast(
                            fast_moves,
                            &shared,
                            &mut moved_pairs,
                            &mut primary_select,
                        );
                        for (s, target) in conflict_moves.into_iter().chain(extra_conflicts) {
                            if shared.cancelled.load(Ordering::Relaxed) {
                                break;
                            }
                            if !execute_same_volume_move_recursive(
                                job_id,
                                &s,
                                &target,
                                &shared,
                                evt_tx,
                                post_wake,
                                &conflict_rx,
                                &mut cached_decision,
                                &mut moved_pairs,
                                true,
                                &mut primary_select,
                            ) {
                                break;
                            }
                        }
                    }

                    if !cross_vol_sources.is_empty() && !shared.cancelled.load(Ordering::Relaxed) {
                        let policy = CopyPolicy::determine(cross_vol_sources.first().map(|p| p.as_path()), dst);
                        let mut cross_created = Vec::new();
                        let mut cross_top_results = Vec::new();
                        execute_streaming_copy(
                            TransferKind::Move,
                            job_id,
                            &cross_vol_sources,
                            dst,
                            &policy,
                            Arc::clone(&shared),
                            evt_tx,
                            post_wake,
                            &conflict_rx,
                            &mut cross_created,
                            &mut cross_top_results,
                            &mut cached_decision,
                        );
                        if primary_select.is_none() {
                            primary_select = cross_created.first().cloned();
                        }
                        if !shared.cancelled.load(Ordering::Relaxed) {
                            let mut to_delete = Vec::new();
                            let mut candidate_pairs = Vec::new();
                            for (src_p, dst_p) in cross_top_results.into_iter().flatten() {
                                to_delete.push(src_p.clone());
                                candidate_pairs.push((src_p, dst_p));
                            }
                            if !to_delete.is_empty() {
                                execute_parallel_permanent_delete(&to_delete, Arc::clone(&shared), false);
                                for (src_p, dst_p) in candidate_pairs {
                                    if path_attrs(&src_p).is_none() && moved_pairs.len() < 50_000 {
                                        moved_pairs.push((src_p, dst_p));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut g) = stop_signal.0.lock() {
        *g = true;
        stop_signal.1.notify_all();
    }
    let _ = ticker.join();

    let errors = shared.errors.lock().map(|g| g.clone()).unwrap_or_default();
    TransferResult {
        job_id,
        kind,
        succeeded: shared.succeeded.load(Ordering::Relaxed),
        skipped: shared.skipped.load(Ordering::Relaxed),
        errors,
        cancelled: shared.cancelled.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
        moved_pairs,
        created_paths,
        affected_dirs: affected_set.into_iter().collect(),
        primary_select,
        trashed_any: kind == TransferKind::DeleteRecycle && shared.succeeded.load(Ordering::Relaxed) > 0,
        is_undo,
    }
}

fn execute_move_pairs_undo(
    job_id: u64,
    pairs: Vec<(PathBuf, PathBuf)>,
    control: TransferControl,
    conflict_rx: Receiver<Option<ConflictDecision>>,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
) -> TransferResult {
    let start = Instant::now();
    let shared = JobShared::new(&control);
    shared.total_items.store(pairs.len() as u64, Ordering::Relaxed);

    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let ticker = spawn_progress_ticker(
        job_id,
        TransferKind::Move,
        format!("Undoing move of {} item(s)", pairs.len()),
        String::new(),
        String::new(),
        Arc::clone(&shared),
        Arc::clone(&stop_signal),
        evt_tx.clone(),
        post_wake,
    );

    let mut affected_set = HashSet::new();
    let mut cached_decision: Option<ConflictDecision> = None;
    let mut dummy_pairs = Vec::new();
    let mut primary_select = None;

    for (orig_src, moved_dst) in pairs {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        if let Some(p) = orig_src.parent() {
            affected_set.insert(p.to_path_buf());
        }
        if let Some(p) = moved_dst.parent() {
            affected_set.insert(p.to_path_buf());
        }
        if path_attrs(&moved_dst).is_none() {
            continue;
        }
        if let Some(orig_parent) = orig_src.parent() {
            let _ = ensure_dir_win32(orig_parent);
        }
        if same_volume(&moved_dst, &orig_src) {
            let _ = execute_same_volume_move_recursive(
                job_id,
                &moved_dst,
                &orig_src,
                &shared,
                evt_tx,
                post_wake,
                &conflict_rx,
                &mut cached_decision,
                &mut dummy_pairs,
                true,
                &mut primary_select,
            );
        } else {
            let dest_parent = orig_src.parent().unwrap_or_else(|| Path::new(""));
            let policy = CopyPolicy::determine(Some(&moved_dst), dest_parent);
            let mut cross_created = Vec::new();
            let mut cross_res = Vec::new();
            execute_streaming_copy(
                TransferKind::Move,
                job_id,
                std::slice::from_ref(&moved_dst),
                dest_parent,
                &policy,
                Arc::clone(&shared),
                evt_tx,
                post_wake,
                &conflict_rx,
                &mut cross_created,
                &mut cross_res,
                &mut cached_decision,
            );
            if !shared.cancelled.load(Ordering::Relaxed)
                && cross_res.first().is_some_and(|o| o.is_some())
                && path_attrs(&orig_src).is_some()
            {
                let _ = remove_tree_fast_sync(&moved_dst, Some(&shared.cancelled));
            }
        }
    }

    if let Ok(mut g) = stop_signal.0.lock() {
        *g = true;
        stop_signal.1.notify_all();
    }
    let _ = ticker.join();

    let errors = shared.errors.lock().map(|g| g.clone()).unwrap_or_default();
    TransferResult {
        job_id,
        kind: TransferKind::Move,
        succeeded: shared.succeeded.load(Ordering::Relaxed),
        skipped: shared.skipped.load(Ordering::Relaxed),
        errors,
        cancelled: shared.cancelled.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
        moved_pairs: dummy_pairs,
        created_paths: Vec::new(),
        affected_dirs: affected_set.into_iter().collect(),
        primary_select,
        trashed_any: false,
        is_undo: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;

    #[test]
    fn parallel_copy_move_conflict_cancel_and_delete_benchmark_clean() {
        let base = std::env::temp_dir().join(format!("velum_xfer_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        let move_dir = base.join("moved");
        std::fs::create_dir_all(src_dir.join("nested/deep")).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();
        std::fs::create_dir_all(&move_dir).unwrap();

        let total_files = 400usize;
        for i in 0..total_files {
            let sub = if i % 2 == 0 {
                src_dir.join("nested")
            } else {
                src_dir.join("nested/deep")
            };
            std::fs::write(sub.join(format!("f_{i:04}.txt")), format!("payload-{i}")).unwrap();
        }
        let top_file = src_dir.join("solo.txt");
        std::fs::write(&top_file, "solo-content").unwrap();

        let (tx, _rx) = unbounded::<super::super::FsEvent>();
        fn noop_wake() {}

        let (ctrl, c_rx) = create_control(1, TransferKind::Copy);
        let res_copy = execute_transfer_job(
            1,
            TransferKind::Copy,
            vec![src_dir.join("nested"), top_file.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl,
            c_rx,
            &tx,
            noop_wake,
        );
        assert!(!res_copy.cancelled);
        assert!(res_copy.errors.is_empty(), "{:?}", res_copy.errors);
        assert_eq!(res_copy.succeeded as usize, total_files + 1);
        assert_eq!(std::fs::read_to_string(dst_dir.join("solo.txt")).unwrap(), "solo-content");
        assert_eq!(
            std::fs::read_to_string(dst_dir.join("nested/deep/f_0399.txt")).unwrap(),
            "payload-399"
        );

        std::fs::write(&top_file, "solo-newer").unwrap();
        let (ctrl2, c_rx2) = create_control(2, TransferKind::Copy);
        ctrl2.resolve_conflict(Some(ConflictDecision {
            choice: ConflictChoice::KeepBoth,
            apply_to_all: false,
        }));
        let res_keep = execute_transfer_job(
            2,
            TransferKind::Copy,
            vec![top_file.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl2,
            c_rx2,
            &tx,
            noop_wake,
        );
        assert!(res_keep.errors.is_empty());
        assert!(dst_dir.join("solo (2).txt").exists());
        assert_eq!(std::fs::read_to_string(dst_dir.join("solo.txt")).unwrap(), "solo-content");
        assert_eq!(std::fs::read_to_string(dst_dir.join("solo (2).txt")).unwrap(), "solo-newer");

        let (ctrl_mv, c_rx_mv) = create_control(3, TransferKind::Move);
        let res_mv = execute_transfer_job(
            3,
            TransferKind::Move,
            vec![dst_dir.join("nested"), dst_dir.join("solo.txt")],
            Some(move_dir.clone()),
            false,
            ctrl_mv,
            c_rx_mv,
            &tx,
            noop_wake,
        );
        assert!(res_mv.errors.is_empty(), "{:?}", res_mv.errors);
        assert!(!dst_dir.join("nested").exists());
        assert!(move_dir.join("nested/deep/f_0399.txt").exists());
        assert_eq!(res_mv.moved_pairs.len(), 2);

        let (ctrl_del, c_rx_del) = create_control(4, TransferKind::DeletePermanent);
        let res_del = execute_transfer_job(
            4,
            TransferKind::DeletePermanent,
            vec![move_dir.clone(), src_dir.clone(), dst_dir.clone()],
            None,
            false,
            ctrl_del,
            c_rx_del,
            &tx,
            noop_wake,
        );
        assert!(res_del.errors.is_empty(), "{:?}", res_del.errors);
        assert!(!move_dir.exists());
        assert!(!src_dir.exists());
        assert!(!dst_dir.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn duplicate_and_same_dir_copy_generate_unique_names() {
        let base = std::env::temp_dir().join(format!("velum_dup_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("notes.txt");
        std::fs::write(&src, "hello").unwrap();

        let (tx, _rx) = unbounded::<super::super::FsEvent>();
        fn noop_wake() {}
        let (ctrl, c_rx) = create_control(10, TransferKind::Duplicate);
        let res = execute_transfer_job(
            10,
            TransferKind::Duplicate,
            vec![src.clone()],
            Some(base.clone()),
            false,
            ctrl,
            c_rx,
            &tx,
            noop_wake,
        );
        assert!(res.errors.is_empty());
        assert!(base.join("notes - Copy.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn large_overlapped_unaligned_and_sparse_copy_work_cleanly() {
        let base = std::env::temp_dir().join(format!("velum_large_xfer_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("large_unaligned.bin");
        let dst_dir = base.join("dst");
        std::fs::create_dir_all(&dst_dir).unwrap();

        let sz = 18 * 1024 * 1024 + 137;
        let mut data = Vec::with_capacity(sz);
        for i in 0..sz {
            data.push(((i * 31 + 7) & 0xFF) as u8);
        }
        std::fs::write(&src, &data).unwrap();

        let (tx, _rx) = unbounded::<super::super::FsEvent>();
        fn noop_wake() {}
        let (ctrl, c_rx) = create_control(20, TransferKind::Copy);
        let res = execute_transfer_job(
            20,
            TransferKind::Copy,
            vec![src.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl,
            c_rx,
            &tx,
            noop_wake,
        );
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        let dst_file = dst_dir.join("large_unaligned.bin");
        assert_eq!(std::fs::metadata(&dst_file).unwrap().len(), sz as u64);
        assert_eq!(std::fs::read(&dst_file).unwrap(), data);

        let mut data2 = vec![0x77u8; sz];
        data2[0] = 0x11;
        data2[sz - 1] = 0x99;
        std::fs::write(&src, &data2).unwrap();
        let (ctrl2, c_rx2) = create_control(21, TransferKind::Copy);
        ctrl2.resolve_conflict(Some(ConflictDecision {
            choice: ConflictChoice::Replace,
            apply_to_all: false,
        }));
        let res2 = execute_transfer_job(
            21,
            TransferKind::Copy,
            vec![src.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl2,
            c_rx2,
            &tx,
            noop_wake,
        );
        assert!(res2.errors.is_empty(), "{:?}", res2.errors);
        assert_eq!(std::fs::read(&dst_file).unwrap(), data2);
        let leftovers: Vec<_> = std::fs::read_dir(&dst_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".velum_tmp_"))
            .collect();
        assert!(leftovers.is_empty(), "stale temp files found: {:?}", leftovers);

        std::fs::write(&src, b"newer-should-not-overwrite-on-skip").unwrap();
        let (ctrl3, c_rx3) = create_control(22, TransferKind::Copy);
        ctrl3.resolve_conflict(Some(ConflictDecision {
            choice: ConflictChoice::Skip,
            apply_to_all: false,
        }));
        let res3 = execute_transfer_job(
            22,
            TransferKind::Copy,
            vec![src.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl3,
            c_rx3,
            &tx,
            noop_wake,
        );
        assert!(res3.errors.is_empty());
        assert_eq!(res3.skipped, 1);
        assert_eq!(std::fs::read(&dst_file).unwrap(), data2);
        assert!(src.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mixed_folder_with_small_and_large_files_transfers_cleanly() {
        let base = std::env::temp_dir().join(format!("velum_mixed_xfer_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src_dir = base.join("mixed_src");
        let dst_dir = base.join("mixed_dst");
        std::fs::create_dir_all(src_dir.join("sub")).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let big_sz = 17 * 1024 * 1024 + 513;
        let big_data = vec![0x42u8; big_sz];
        std::fs::write(src_dir.join("big_0.bin"), &big_data).unwrap();
        std::fs::write(src_dir.join("sub/big_1.bin"), &big_data).unwrap();
        for i in 0..150 {
            let p = if i % 2 == 0 {
                src_dir.join(format!("small_{i:03}.txt"))
            } else {
                src_dir.join(format!("sub/small_{i:03}.txt"))
            };
            std::fs::write(p, format!("tiny-{i}")).unwrap();
        }

        let (tx, _rx) = unbounded::<super::super::FsEvent>();
        fn noop_wake() {}
        let (ctrl, c_rx) = create_control(30, TransferKind::Copy);
        let res = execute_transfer_job(
            30,
            TransferKind::Copy,
            vec![src_dir.clone()],
            Some(dst_dir.clone()),
            false,
            ctrl,
            c_rx,
            &tx,
            noop_wake,
        );
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.succeeded, 152);
        assert_eq!(std::fs::metadata(dst_dir.join("mixed_src/big_0.bin")).unwrap().len(), big_sz as u64);
        assert_eq!(std::fs::metadata(dst_dir.join("mixed_src/sub/big_1.bin")).unwrap().len(), big_sz as u64);
        assert_eq!(std::fs::read_to_string(dst_dir.join("mixed_src/sub/small_149.txt")).unwrap(), "tiny-149");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn move_merging_folder_emits_consistent_progress_counts() {
        let base = std::env::temp_dir().join(format!("velum_move_merge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src_parent = base.join("src");
        let dst_parent = base.join("dst");
        let src_folder = src_parent.join("pack");
        let dst_folder = dst_parent.join("pack");
        std::fs::create_dir_all(&src_folder).unwrap();
        std::fs::create_dir_all(&dst_folder).unwrap();
        std::fs::write(src_folder.join("a.txt"), b"alpha").unwrap();
        std::fs::write(src_folder.join("b.txt"), b"beta").unwrap();
        std::fs::write(dst_folder.join("existing.txt"), b"keep").unwrap();

        let (tx, rx) = unbounded::<super::super::FsEvent>();
        fn noop_wake() {}
        let (ctrl, c_rx) = create_control(31, TransferKind::Move);
        let res = execute_transfer_job(
            31,
            TransferKind::Move,
            vec![src_folder.clone()],
            Some(dst_parent.clone()),
            false,
            ctrl,
            c_rx,
            &tx,
            noop_wake,
        );
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.succeeded, 2);
        assert!(!src_folder.exists());
        assert!(dst_folder.join("a.txt").exists());
        assert!(dst_folder.join("b.txt").exists());
        assert!(dst_folder.join("existing.txt").exists());

        while let Ok(evt) = rx.try_recv() {
            if let super::super::FsEvent::TransferProgress { snapshot } = evt {
                assert!(
                    snapshot.completed_items <= snapshot.total_items,
                    "completed {} > total {}",
                    snapshot.completed_items,
                    snapshot.total_items
                );
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn transient_lock_err_and_retry_behavior() {
        assert!(is_transient_lock_err(32));
        assert!(is_transient_lock_err(33));
        assert!(!is_transient_lock_err(5));
        assert!(!is_transient_lock_err(2));
        assert!(!is_transient_lock_err(183));
        assert_eq!(TRANSIENT_LOCK_BACKOFF_MS, [2, 6, 15, 30, 60]);

        let cancel = AtomicBool::new(false);
        let mut attempts = 0usize;
        let res = retry_transient_lock(Some(&cancel), || {
            attempts += 1;
            if attempts < 3 {
                Err(if attempts == 1 { 32 } else { 33 })
            } else {
                Ok("acquired")
            }
        });
        assert_eq!(res, Ok("acquired"));
        assert_eq!(attempts, 3);

        let mut non_transient_attempts = 0usize;
        let err_perm = retry_transient_lock::<()>(Some(&cancel), || {
            non_transient_attempts += 1;
            Err(5)
        });
        assert_eq!(err_perm, Err(5));
        assert_eq!(non_transient_attempts, 1);

        let cancel_mid = AtomicBool::new(false);
        let mut cancel_attempts = 0usize;
        let err_cancel = retry_transient_lock::<()>(Some(&cancel_mid), || {
            cancel_attempts += 1;
            if cancel_attempts == 2 {
                cancel_mid.store(true, Ordering::Relaxed);
            }
            Err(32)
        });
        assert_eq!(err_cancel, Err(32));
        assert_eq!(cancel_attempts, 2);

        let mut exhausted_attempts = 0usize;
        let err_exhausted = retry_transient_lock_with_backoff::<()>(
            Some(&cancel),
            &[1, 1, 1, 1, 1],
            || {
                exhausted_attempts += 1;
                Err(33)
            },
        );
        assert_eq!(err_exhausted, Err(33));
        assert_eq!(exhausted_attempts, 6);
    }
}
