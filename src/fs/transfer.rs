use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use windows::Win32::Foundation::{
    BOOL, CloseHandle, FILETIME, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, MAX_PATH,
};
use windows::Win32::Storage::FileSystem::{
    COPYFILE_FLAGS, CREATE_ALWAYS, CopyFileExW, CreateDirectoryW, CreateFileW, DeleteFileW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
    FILE_END_OF_FILE_INFO, FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, FileEndOfFileInfo, FindClose, FindExInfoBasic,
    FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetFileAttributesW,
    GetVolumePathNameW, INVALID_FILE_ATTRIBUTES, MOVEFILE_COPY_ALLOWED,
    MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_EXISTING, ReadFile, RemoveDirectoryW,
    SetFileAttributesW, SetFileInformationByHandle, SetFileTime, WIN32_FIND_DATAW, WriteFile,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
    Duplicate,
    DeletePermanent,
    DeleteRecycle,
}

impl TransferKind {
    pub fn verb_ing(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Duplicate => "Duplicating",
            Self::DeletePermanent => "Deleting",
            Self::DeleteRecycle => "Moving to Recycle Bin",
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
    pub current_item: String,
    pub completed_items: u64,
    pub total_items: u64,
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: f64,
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
    conflict_tx: Sender<Option<ConflictDecision>>,
}

impl TransferControl {
    pub fn toggle_pause(&self) -> bool {
        let next = !self.paused.load(Ordering::Relaxed);
        self.paused.store(next, Ordering::Relaxed);
        next
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        let _ = self.conflict_tx.try_send(None);
    }

    pub fn resolve_conflict(&self, decision: Option<ConflictDecision>) {
        if decision.is_none() {
            self.cancelled.store(true, Ordering::Relaxed);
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
            conflict_tx,
        },
        conflict_rx,
    )
}

fn to_wide_null(path: &Path) -> Vec<u16> {
    let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
    w.push(0);
    w
}

pub fn volume_root_for(path: &Path) -> Option<String> {
    let probe = if path.exists() {
        path.to_path_buf()
    } else {
        path.ancestors().find(|a| a.exists())?.to_path_buf()
    };
    let w_in = to_wide_null(&probe);
    let mut w_out = vec![0u16; MAX_PATH as usize * 2];
    unsafe {
        if GetVolumePathNameW(PCWSTR(w_in.as_ptr()), &mut w_out).is_ok() {
            let len = w_out.iter().position(|&c| c == 0).unwrap_or(w_out.len());
            if len > 0 {
                return Some(OsString::from_wide(&w_out[..len]).to_string_lossy().to_ascii_lowercase());
            }
        }
    }
    None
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

fn path_attrs(path: &Path) -> Option<u32> {
    let w = to_wide_null(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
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

pub fn unique_copy_path(dest_dir: &Path, src: &Path) -> PathBuf {
    let is_dir = src.is_dir();
    let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("Item");
    let (stem, ext) = if !is_dir {
        match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (name, None),
        }
    } else {
        (name, None)
    };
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
    let (stem, ext) = if !is_dir {
        match src_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (src_name, None),
        }
    } else {
        (src_name, None)
    };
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

struct DirPair {
    src_dir: PathBuf,
    dst_dir: PathBuf,
}

struct CompactFileWork {
    dir_idx: u32,
    name: OsString,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    dst_override: Option<OsString>,
    replace_existing: bool,
}

struct DeleteDirNode {
    path: PathBuf,
    depth: u32,
}

struct CompactDeleteFile {
    dir_idx: u32,
    name: OsString,
    attrs: u32,
    size: u64,
}

struct JobShared {
    completed_items: AtomicU64,
    total_items: AtomicU64,
    completed_bytes: AtomicU64,
    total_bytes: AtomicU64,
    succeeded: AtomicU64,
    skipped: AtomicU64,
    current_item: Mutex<String>,
    errors: Mutex<Vec<String>>,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl JobShared {
    fn new(control: &TransferControl) -> Arc<Self> {
        Arc::new(Self {
            completed_items: AtomicU64::new(0),
            total_items: AtomicU64::new(0),
            completed_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            succeeded: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            current_item: Mutex::new(String::new()),
            errors: Mutex::new(Vec::new()),
            paused: Arc::clone(&control.paused),
            cancelled: Arc::clone(&control.cancelled),
        })
    }

    fn set_current(&self, name: &str) {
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

    fn wait_if_paused(&self) -> bool {
        while self.paused.load(Ordering::Relaxed) {
            if self.cancelled.load(Ordering::Relaxed) {
                return false;
            }
            thread::sleep(Duration::from_millis(30));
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
    shared: Arc<JobShared>,
    stop: Arc<AtomicBool>,
    evt_tx: Sender<super::FsEvent>,
    post_wake: fn(),
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut prev_bytes = 0u64;
        let mut prev_t = Instant::now();
        let mut smooth_bps = 0.0f64;
        while !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(75));
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let now = Instant::now();
            let cur_bytes = shared.completed_bytes.load(Ordering::Relaxed);
            let dt = (now - prev_t).as_secs_f64().max(0.01);
            let inst_bps = cur_bytes.saturating_sub(prev_bytes) as f64 / dt;
            smooth_bps = if smooth_bps <= 0.1 {
                inst_bps
            } else {
                smooth_bps * 0.65 + inst_bps * 0.35
            };
            prev_bytes = cur_bytes;
            prev_t = now;
            let cur_item = shared
                .current_item
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            let snap = TransferProgressSnapshot {
                job_id,
                kind,
                label: label.clone(),
                current_item: cur_item,
                completed_items: shared.completed_items.load(Ordering::Relaxed),
                total_items: shared.total_items.load(Ordering::Relaxed),
                completed_bytes: cur_bytes,
                total_bytes: shared.total_bytes.load(Ordering::Relaxed),
                bytes_per_sec: smooth_bps,
                paused: shared.paused.load(Ordering::Relaxed),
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

fn ensure_dir_win32(path: &Path) -> bool {
    if path_attrs(path).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
        return true;
    }
    let mut missing = Vec::new();
    let mut cur = Some(path);
    while let Some(p) = cur {
        if path_attrs(p).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
            break;
        }
        missing.push(p.to_path_buf());
        cur = p.parent();
    }
    for dir in missing.into_iter().rev() {
        let w = to_wide_null(&dir);
        unsafe {
            let _ = CreateDirectoryW(PCWSTR(w.as_ptr()), None);
        }
    }
    path_attrs(path).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0)
}

fn fast_create_dir_exact(dir: &Path) -> Result<(), String> {
    if path_attrs(dir).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
        return Ok(());
    }
    let w = to_wide_null(dir);
    let ok = unsafe { CreateDirectoryW(PCWSTR(w.as_ptr()), None).is_ok() };
    if ok || path_attrs(dir).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0) {
        Ok(())
    } else {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
    }
}

fn enumerate_dir_entries_win32<F>(dir: &Path, mut cb: F)
where
    F: FnMut(OsString, u32, u64, FILETIME),
{
    let mut pat: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if !pat.ends_with(&[b'\\' as u16]) {
        pat.push(b'\\' as u16);
    }
    pat.push(b'*' as u16);
    pat.push(0);

    let mut fd = WIN32_FIND_DATAW::default();
    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(pat.as_ptr()),
            FindExInfoBasic,
            &mut fd as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let Ok(h) = handle else {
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

fn fast_move_win32(src: &Path, dst: &Path, replace: bool) -> Result<(), String> {
    if replace {
        if let Some(a) = path_attrs(dst) {
            if (a & FILE_ATTRIBUTE_READONLY.0) != 0 {
                let wd = to_wide_null(dst);
                unsafe {
                    let _ = SetFileAttributesW(PCWSTR(wd.as_ptr()), FILE_ATTRIBUTE_NORMAL);
                }
            }
        }
    }
    let ws = to_wide_null(src);
    let wd = to_wide_null(dst);
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED
    } else {
        MOVEFILE_COPY_ALLOWED
    };
    let res = unsafe { MoveFileExW(PCWSTR(ws.as_ptr()), PCWSTR(wd.as_ptr()), flags) };
    if res.is_ok() {
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Move failed (Win32 {code}): {}", src.display()))
    }
}

fn fast_delete_file_win32(path: &Path, attrs: u32) -> Result<(), String> {
    let wp = to_wide_null(path);
    if (attrs & FILE_ATTRIBUTE_READONLY.0) != 0 {
        unsafe {
            let _ = SetFileAttributesW(PCWSTR(wp.as_ptr()), FILE_ATTRIBUTE_NORMAL);
        }
    }
    let ok = unsafe { DeleteFileW(PCWSTR(wp.as_ptr())).is_ok() };
    if ok {
        return Ok(());
    }
    unsafe {
        let _ = SetFileAttributesW(PCWSTR(wp.as_ptr()), FILE_ATTRIBUTE_NORMAL);
    }
    if unsafe { DeleteFileW(PCWSTR(wp.as_ptr())).is_ok() } {
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Delete failed (Win32 {code}): {}", path.display()))
    }
}

fn fast_remove_empty_dir_win32(path: &Path) -> Result<(), String> {
    let wp = to_wide_null(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wp.as_ptr())) };
    if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_READONLY.0) != 0 {
        unsafe {
            let _ = SetFileAttributesW(PCWSTR(wp.as_ptr()), FILE_ATTRIBUTE_DIRECTORY);
        }
    }
    if unsafe { RemoveDirectoryW(PCWSTR(wp.as_ptr())).is_ok() } {
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Remove folder failed (Win32 {code}): {}", path.display()))
    }
}

thread_local! {
    static COPY_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; 1024 * 1024]);
}

fn copy_file_fast(
    src: &Path,
    dst: &Path,
    size: u64,
    mtime: FILETIME,
    attrs: u32,
    shared: &JobShared,
) -> Result<(), String> {
    if !shared.wait_if_paused() {
        return Err("Cancelled".to_string());
    }
    let special = (attrs
        & (FILE_ATTRIBUTE_ENCRYPTED.0
            | FILE_ATTRIBUTE_SPARSE_FILE.0
            | FILE_ATTRIBUTE_REPARSE_POINT.0))
        != 0;
    if special {
        return copy_file_ex_fallback(src, dst, size, shared);
    }

    if let Some(d_attrs) = path_attrs(dst) {
        if (d_attrs & FILE_ATTRIBUTE_READONLY.0) != 0 {
            let wd = to_wide_null(dst);
            unsafe {
                let _ = SetFileAttributesW(PCWSTR(wd.as_ptr()), FILE_ATTRIBUTE_NORMAL);
            }
        }
    }

    let ws = to_wide_null(src);
    let wd = to_wide_null(dst);
    let src_h = unsafe {
        CreateFileW(
            PCWSTR(ws.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_SEQUENTIAL_SCAN,
            None,
        )
    };
    let Ok(sh) = src_h else {
        return copy_file_ex_fallback(src, dst, size, shared);
    };
    if sh == INVALID_HANDLE_VALUE {
        return copy_file_ex_fallback(src, dst, size, shared);
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let _sg = HandleGuard(sh);

    let dst_h = unsafe {
        CreateFileW(
            PCWSTR(wd.as_ptr()),
            GENERIC_WRITE.0,
            windows::Win32::Storage::FileSystem::FILE_SHARE_NONE,
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let Ok(dh) = dst_h else {
        return copy_file_ex_fallback(src, dst, size, shared);
    };
    if dh == INVALID_HANDLE_VALUE {
        return copy_file_ex_fallback(src, dst, size, shared);
    }
    let _dg = HandleGuard(dh);

    if size > 0 {
        let eof = FILE_END_OF_FILE_INFO {
            EndOfFile: size as i64,
        };
        unsafe {
            let _ = SetFileInformationByHandle(
                dh,
                FileEndOfFileInfo,
                &eof as *const _ as *const _,
                std::mem::size_of::<FILE_END_OF_FILE_INFO>() as u32,
            );
        }
    }

    let mut copied_this_file = 0u64;
    let stream_res: Result<(), String> = COPY_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        let cap = buf.len().min(u32::MAX as usize) as u32;
        loop {
            if !shared.wait_if_paused() {
                return Err("Cancelled".to_string());
            }
            let mut read_n = 0u32;
            let r_ok = unsafe { ReadFile(sh, Some(&mut buf[..cap as usize]), Some(&mut read_n), None) };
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
                shared
                    .completed_bytes
                    .fetch_add(wrote as u64, Ordering::Relaxed);
            }
        }
        Ok(())
    });

    if let Err(e) = stream_res {
        drop(_dg);
        let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0);
        return Err(e);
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

fn copy_file_ex_fallback(
    src: &Path,
    dst: &Path,
    size: u64,
    shared: &JobShared,
) -> Result<(), String> {
    let ws = to_wide_null(src);
    let wd = to_wide_null(dst);
    let mut cancel = BOOL(0);
    let ok = unsafe {
        CopyFileExW(
            PCWSTR(ws.as_ptr()),
            PCWSTR(wd.as_ptr()),
            None,
            None,
            Some(&mut cancel),
            COPYFILE_FLAGS(0),
        )
        .is_ok()
    };
    if ok {
        shared.completed_bytes.fetch_add(size, Ordering::Relaxed);
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Copy failed (Win32 {code}): {}", src.display()))
    }
}

fn collect_copy_work(
    kind: TransferKind,
    job_id: u64,
    sources: &[PathBuf],
    dest_dir: &Path,
    shared: &JobShared,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
    conflict_rx: &Receiver<Option<ConflictDecision>>,
    dirs: &mut Vec<DirPair>,
    files: &mut Vec<CompactFileWork>,
    empty_dirs_to_create: &mut Vec<PathBuf>,
    top_created: &mut Vec<PathBuf>,
    cached_decision: &mut Option<ConflictDecision>,
) {
    let total_top = sources.len();
    for (top_idx, src) in sources.iter().enumerate() {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Some(src_attrs) = path_attrs(src) else {
            shared.push_error(format!("Missing source: {}", src.display()));
            continue;
        };
        let is_dir = (src_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let src_name_os = src
            .file_name()
            .map(|s| s.to_os_string())
            .unwrap_or_else(|| OsString::from("Item"));
        let src_name_str = src_name_os.to_string_lossy();

        if is_dir && is_subpath_ci(dest_dir, src) && kind != TransferKind::Duplicate {
            shared.push_error(format!("Cannot copy/move '{}' into itself", src_name_str));
            continue;
        }

        let target_top = if kind == TransferKind::Duplicate {
            unique_copy_path(dest_dir, src)
        } else {
            let candidate = dest_dir.join(&src_name_os);
            if src == &candidate {
                unique_copy_path(dest_dir, src)
            } else {
                candidate
            }
        };

        if !is_dir {
            let mut replace = false;
            if kind != TransferKind::Duplicate && path_attrs(&target_top).is_some() {
                let remaining = total_top.saturating_sub(top_idx + 1);
                match prompt_conflict(
                    job_id,
                    kind,
                    src,
                    &target_top,
                    remaining,
                    shared,
                    cached_decision,
                    evt_tx,
                    post_wake,
                    conflict_rx,
                ) {
                    Some(ConflictChoice::Replace) => replace = true,
                    Some(ConflictChoice::Skip) => {
                        shared.skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    Some(ConflictChoice::KeepBoth) => {
                        let keep = unique_keep_both_path(dest_dir, &src_name_str, false);
                        let dir_idx = dirs.len() as u32;
                        let src_parent = src.parent().unwrap_or(dest_dir).to_path_buf();
                        dirs.push(DirPair {
                            src_dir: src_parent,
                            dst_dir: dest_dir.to_path_buf(),
                        });
                        let (sz, ft) = stat_size_and_filetime(src);
                        let dst_name = keep.file_name().map(|s| s.to_os_string());
                        if top_created.len() < 4096 {
                            top_created.push(keep);
                        }
                        files.push(CompactFileWork {
                            dir_idx,
                            name: src_name_os,
                            size: sz,
                            mtime: ft,
                            attrs: src_attrs,
                            dst_override: dst_name,
                            replace_existing: false,
                        });
                        shared.total_items.fetch_add(1, Ordering::Relaxed);
                        shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
                        continue;
                    }
                    None => break,
                }
            }

            let dir_idx = dirs.len() as u32;
            let src_parent = src.parent().unwrap_or(dest_dir).to_path_buf();
            dirs.push(DirPair {
                src_dir: src_parent,
                dst_dir: dest_dir.to_path_buf(),
            });
            let (sz, ft) = stat_size_and_filetime(src);
            let dst_override = (target_top.file_name() != Some(src_name_os.as_os_str()))
                .then(|| target_top.file_name().map(|s| s.to_os_string()))
                .flatten();
            if top_created.len() < 4096 {
                top_created.push(target_top);
            }
            files.push(CompactFileWork {
                dir_idx,
                name: src_name_os,
                size: sz,
                mtime: ft,
                attrs: src_attrs,
                dst_override,
                replace_existing: replace,
            });
            shared.total_items.fetch_add(1, Ordering::Relaxed);
            shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
            continue;
        }

        let top_dst = if kind != TransferKind::Duplicate && path_attrs(&target_top).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) == 0) {
            match prompt_conflict(
                job_id,
                kind,
                src,
                &target_top,
                total_top.saturating_sub(top_idx + 1),
                shared,
                cached_decision,
                evt_tx,
                post_wake,
                conflict_rx,
            ) {
                Some(ConflictChoice::KeepBoth) => unique_keep_both_path(dest_dir, &src_name_str, true),
                Some(ConflictChoice::Skip) => {
                    shared.skipped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Some(ConflictChoice::Replace) => {
                    let _ = fast_delete_file_win32(&target_top, FILE_ATTRIBUTE_NORMAL.0);
                    target_top
                }
                None => break,
            }
        } else {
            target_top
        };

        if top_created.len() < 4096 {
            top_created.push(top_dst.clone());
        }

        let mut stack = vec![(src.clone(), top_dst)];
        while let Some((cur_src_dir, cur_dst_dir)) = stack.pop() {
            if shared.cancelled.load(Ordering::Relaxed) {
                break;
            }
            empty_dirs_to_create.push(cur_dst_dir.clone());
            let dir_idx = dirs.len() as u32;
            dirs.push(DirPair {
                src_dir: cur_src_dir.clone(),
                dst_dir: cur_dst_dir.clone(),
            });

            let mut subdir_batch = Vec::new();
            let mut file_batch: Vec<(OsString, u32, u64, FILETIME)> = Vec::new();
            enumerate_dir_entries_win32(&cur_src_dir, |name, attrs, size, mtime| {
                if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    subdir_batch.push(name);
                } else {
                    file_batch.push((name, attrs, size, mtime));
                }
            });

            for sub_name in subdir_batch.into_iter().rev() {
                stack.push((cur_src_dir.join(&sub_name), cur_dst_dir.join(&sub_name)));
            }

            let existing_dst_dir = path_attrs(&cur_dst_dir).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0);
            for (fname, fattrs, fsize, fmtime) in file_batch {
                if shared.cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let f_dst = cur_dst_dir.join(&fname);
                let mut replace = false;
                let mut dst_override = None;
                if existing_dst_dir && path_attrs(&f_dst).is_some() {
                    let f_src = cur_src_dir.join(&fname);
                    match prompt_conflict(
                        job_id,
                        kind,
                        &f_src,
                        &f_dst,
                        0,
                        shared,
                        cached_decision,
                        evt_tx,
                        post_wake,
                        conflict_rx,
                    ) {
                        Some(ConflictChoice::Replace) => replace = true,
                        Some(ConflictChoice::Skip) => {
                            shared.skipped.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        Some(ConflictChoice::KeepBoth) => {
                            let fname_s = fname.to_string_lossy();
                            let keep = unique_keep_both_path(&cur_dst_dir, &fname_s, false);
                            dst_override = keep.file_name().map(|s| s.to_os_string());
                        }
                        None => break,
                    }
                }
                files.push(CompactFileWork {
                    dir_idx,
                    name: fname,
                    size: fsize,
                    mtime: fmtime,
                    attrs: fattrs,
                    dst_override,
                    replace_existing: replace,
                });
                shared.total_items.fetch_add(1, Ordering::Relaxed);
                shared.total_bytes.fetch_add(fsize, Ordering::Relaxed);
            }
        }
    }
}

fn stat_size_and_filetime(path: &Path) -> (u64, FILETIME) {
    let w = to_wide_null(path);
    let mut fd = WIN32_FIND_DATAW::default();
    let h = unsafe {
        FindFirstFileExW(
            PCWSTR(w.as_ptr()),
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
            return (sz, ft);
        }
    }
    let sz = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    (sz, FILETIME::default())
}

fn run_parallel_copy_workers(
    dirs: Arc<Vec<DirPair>>,
    files: Vec<CompactFileWork>,
    empty_dirs: Vec<PathBuf>,
    shared: Arc<JobShared>,
) {
    for d in &empty_dirs {
        if shared.cancelled.load(Ordering::Relaxed) {
            return;
        }
        if let Err(e) = fast_create_dir_exact(d) {
            shared.push_error(e);
        }
    }
    if files.is_empty() {
        return;
    }

    let n_workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4)
        .min(files.len().max(1));

    let (work_tx, work_rx) = unbounded::<CompactFileWork>();
    for f in files {
        let _ = work_tx.send(f);
    }
    drop(work_tx);

    let mut handles = Vec::with_capacity(n_workers);
    for _ in 0..n_workers {
        let rx = work_rx.clone();
        let dirs = Arc::clone(&dirs);
        let shared = Arc::clone(&shared);
        handles.push(thread::spawn(move || {
            while let Ok(item) = rx.recv() {
                if !shared.wait_if_paused() {
                    break;
                }
                let dp = &dirs[item.dir_idx as usize];
                let src = dp.src_dir.join(&item.name);
                let dst = match item.dst_override {
                    Some(ref over) => dp.dst_dir.join(over),
                    None => dp.dst_dir.join(&item.name),
                };
                if let Some(s_name) = src.file_name().and_then(|s| s.to_str()) {
                    shared.set_current(s_name);
                }
                let _ = item.replace_existing;
                match copy_file_fast(&src, &dst, item.size, item.mtime, item.attrs, &shared) {
                    Ok(()) => {
                        shared.succeeded.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) if e == "Cancelled" => break,
                    Err(e) => shared.push_error(e),
                }
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    for h in handles {
        let _ = h.join();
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
            shared.set_current(s_name);
        }
        match fast_move_win32(src, dst, false) {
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
            let _ = fast_remove_empty_dir_win32(src);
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
                let _ = remove_tree_fast_sync(dst);
            } else if !dst_is_dir && src_is_dir {
                let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0);
            }
            match fast_move_win32(src, dst, true) {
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
            match fast_move_win32(src, &keep, false) {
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

fn remove_tree_fast_sync(root: &Path) -> Result<(), String> {
    let Some(root_attrs) = path_attrs(root) else {
        return Ok(());
    };
    if (root_attrs & FILE_ATTRIBUTE_DIRECTORY.0) == 0 || (root_attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        if (root_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
            return fast_remove_empty_dir_win32(root);
        }
        return fast_delete_file_win32(root, root_attrs);
    }

    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut stack = vec![DeleteDirNode {
        path: root.to_path_buf(),
        depth: 0,
    }];
    while let Some(node) = stack.pop() {
        let dir_idx = dirs.len() as u32;
        dirs.push(node);
        let cur_path = dirs[dir_idx as usize].path.clone();
        let cur_depth = dirs[dir_idx as usize].depth;
        let mut subdirs = Vec::new();
        enumerate_dir_entries_win32(&cur_path, |name, attrs, size, _| {
            if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
                subdirs.push(name);
            } else if (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                subdirs.push(name);
            } else {
                files.push(CompactDeleteFile {
                    dir_idx,
                    name,
                    attrs,
                    size,
                });
            }
        });
        for sub in subdirs {
            stack.push(DeleteDirNode {
                path: cur_path.join(sub),
                depth: cur_depth + 1,
            });
        }
    }

    for f in files {
        let _ = f.size;
        let fp = dirs[f.dir_idx as usize].path.join(f.name);
        fast_delete_file_win32(&fp, f.attrs)?;
    }
    dirs.sort_by(|a, b| b.depth.cmp(&a.depth));
    for d in dirs {
        fast_remove_empty_dir_win32(&d.path)?;
    }
    Ok(())
}

fn execute_parallel_permanent_delete(sources: &[PathBuf], shared: Arc<JobShared>) {
    let mut dirs: Vec<DeleteDirNode> = Vec::new();
    let mut files: Vec<CompactDeleteFile> = Vec::new();

    for src in sources {
        if shared.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Some(attrs) = path_attrs(src) else {
            continue;
        };
        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
        if !is_dir || is_reparse {
            if is_dir {
                dirs.push(DeleteDirNode {
                    path: src.clone(),
                    depth: 0,
                });
                shared.total_items.fetch_add(1, Ordering::Relaxed);
            } else {
                let sz = stat_size_and_filetime(src).0;
                let dir_idx = dirs.len() as u32;
                let parent = src.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                dirs.push(DeleteDirNode {
                    path: parent,
                    depth: u32::MAX,
                });
                if let Some(name) = src.file_name() {
                    files.push(CompactDeleteFile {
                        dir_idx,
                        name: name.to_os_string(),
                        attrs,
                        size: sz,
                    });
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                    shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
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
            let dir_idx = dirs.len() as u32;
            dirs.push(node);
            shared.total_items.fetch_add(1, Ordering::Relaxed);
            let cur_path = dirs[dir_idx as usize].path.clone();
            let cur_depth = dirs[dir_idx as usize].depth;
            let mut subdirs = Vec::new();
            enumerate_dir_entries_win32(&cur_path, |name, cattrs, size, _| {
                if (cattrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 && (cattrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
                    subdirs.push(name);
                } else if (cattrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    subdirs.push(name);
                } else {
                    files.push(CompactDeleteFile {
                        dir_idx,
                        name,
                        attrs: cattrs,
                        size,
                    });
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                    shared.total_bytes.fetch_add(size, Ordering::Relaxed);
                }
            });
            for sub in subdirs {
                stack.push(DeleteDirNode {
                    path: cur_path.join(sub),
                    depth: cur_depth + 1,
                });
            }
        }
    }

    if !files.is_empty() && !shared.cancelled.load(Ordering::Relaxed) {
        let n_workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4)
            .min(files.len().max(1));
        let (tx, rx) = unbounded::<CompactDeleteFile>();
        for f in files {
            let _ = tx.send(f);
        }
        drop(tx);
        let dir_paths: Arc<Vec<PathBuf>> = Arc::new(dirs.iter().map(|d| d.path.clone()).collect());
        let mut handles = Vec::with_capacity(n_workers);
        for _ in 0..n_workers {
            let rx = rx.clone();
            let dir_paths = Arc::clone(&dir_paths);
            let shared = Arc::clone(&shared);
            handles.push(thread::spawn(move || {
                while let Ok(item) = rx.recv() {
                    if !shared.wait_if_paused() {
                        break;
                    }
                    let fp = dir_paths[item.dir_idx as usize].join(&item.name);
                    if let Some(s) = fp.file_name().and_then(|x| x.to_str()) {
                        shared.set_current(s);
                    }
                    match fast_delete_file_win32(&fp, item.attrs) {
                        Ok(()) => {
                            shared.succeeded.fetch_add(1, Ordering::Relaxed);
                            shared.completed_bytes.fetch_add(item.size, Ordering::Relaxed);
                        }
                        Err(e) => shared.push_error(e),
                    }
                    shared.completed_items.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
    }

    let mut real_dirs: Vec<DeleteDirNode> = dirs
        .into_iter()
        .filter(|d| d.depth != u32::MAX)
        .collect();
    real_dirs.sort_by(|a, b| b.depth.cmp(&a.depth));
    for d in real_dirs {
        if !shared.wait_if_paused() {
            break;
        }
        if let Err(e) = fast_remove_empty_dir_win32(&d.path) {
            shared.push_error(e);
        } else {
            shared.succeeded.fetch_add(1, Ordering::Relaxed);
        }
        shared.completed_items.fetch_add(1, Ordering::Relaxed);
    }
}

fn execute_recycle_bin_delete(sources: &[PathBuf], shared: Arc<JobShared>) {
    shared.total_items.store(sources.len() as u64, Ordering::Relaxed);
    for chunk in sources.chunks(128) {
        if !shared.wait_if_paused() {
            break;
        }
        if let Some(first_name) = chunk.first().and_then(|p| p.file_name()).and_then(|s| s.to_str()) {
            shared.set_current(first_name);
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

    let _ = evt_tx.send(super::FsEvent::TransferProgress {
        snapshot: TransferProgressSnapshot {
            job_id,
            kind,
            label: label.clone(),
            current_item: String::new(),
            completed_items: 0,
            total_items: sources.len() as u64,
            completed_bytes: 0,
            total_bytes: 0,
            bytes_per_sec: 0.0,
            paused: false,
        },
    });
    post_wake();

    let stop_ticker = Arc::new(AtomicBool::new(false));
    let ticker = spawn_progress_ticker(
        job_id,
        kind,
        label,
        Arc::clone(&shared),
        Arc::clone(&stop_ticker),
        evt_tx.clone(),
        post_wake,
    );

    let mut moved_pairs = Vec::new();
    let mut created_paths = Vec::new();
    let mut primary_select = None;
    let mut cached_decision: Option<ConflictDecision> = None;

    match kind {
        TransferKind::DeletePermanent => {
            execute_parallel_permanent_delete(&sources, Arc::clone(&shared));
        }
        TransferKind::DeleteRecycle => {
            execute_recycle_bin_delete(&sources, Arc::clone(&shared));
        }
        TransferKind::Copy | TransferKind::Duplicate => {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            let mut empty_dirs = Vec::new();
            if let Some(ref dst) = dest_dir {
                let _ = ensure_dir_win32(dst);
                collect_copy_work(
                    kind,
                    job_id,
                    &sources,
                    dst,
                    &shared,
                    evt_tx,
                    post_wake,
                    &conflict_rx,
                    &mut dirs,
                    &mut files,
                    &mut empty_dirs,
                    &mut created_paths,
                    &mut cached_decision,
                );
                primary_select = created_paths.first().cloned();
                if !shared.cancelled.load(Ordering::Relaxed) {
                    run_parallel_copy_workers(Arc::new(dirs), files, empty_dirs, Arc::clone(&shared));
                }
            }
        }
        TransferKind::Move => {
            if let Some(ref dst) = dest_dir {
                let _ = ensure_dir_win32(dst);
                let mut same_vol_sources = Vec::new();
                let mut cross_vol_sources = Vec::new();
                for s in &sources {
                    if is_subpath_ci(dst, s) {
                        let nm = s.file_name().and_then(|x| x.to_str()).unwrap_or("folder");
                        shared.push_error(format!("Cannot move '{nm}' into itself"));
                        continue;
                    }
                    if same_volume(s, dst) {
                        same_vol_sources.push(s.clone());
                    } else {
                        cross_vol_sources.push(s.clone());
                    }
                }

                shared.total_items.store(same_vol_sources.len() as u64, Ordering::Relaxed);
                for s in same_vol_sources {
                    if shared.cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    let nm = s.file_name().unwrap_or_default();
                    let target = dst.join(nm);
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

                if !cross_vol_sources.is_empty() && !shared.cancelled.load(Ordering::Relaxed) {
                    let mut dirs = Vec::new();
                    let mut files = Vec::new();
                    let mut empty_dirs = Vec::new();
                    let mut cross_created = Vec::new();
                    collect_copy_work(
                        TransferKind::Move,
                        job_id,
                        &cross_vol_sources,
                        dst,
                        &shared,
                        evt_tx,
                        post_wake,
                        &conflict_rx,
                        &mut dirs,
                        &mut files,
                        &mut empty_dirs,
                        &mut cross_created,
                        &mut cached_decision,
                    );
                    if primary_select.is_none() {
                        primary_select = cross_created.first().cloned();
                    }
                    if !shared.cancelled.load(Ordering::Relaxed) {
                        let errs_before = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                        run_parallel_copy_workers(Arc::new(dirs), files, empty_dirs, Arc::clone(&shared));
                        let errs_after = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                        if !shared.cancelled.load(Ordering::Relaxed) && errs_after == errs_before {
                            for s in cross_vol_sources {
                                let nm = s.file_name().unwrap_or_default();
                                let candidate = dst.join(nm);
                                let dest_written = cross_created.iter().find(|p| p.parent() == Some(dst.as_path())).cloned().unwrap_or(candidate);
                                if dest_written.exists() {
                                    if let Err(e) = remove_tree_fast_sync(&s) {
                                        shared.push_error(e);
                                    } else if moved_pairs.len() < 50_000 {
                                        moved_pairs.push((s, dest_written));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    stop_ticker.store(true, Ordering::Relaxed);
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
        if !moved_dst.exists() {
            continue;
        }
        let Some(orig_parent) = orig_src.parent() else {
            continue;
        };
        if same_volume(&moved_dst, orig_parent) {
            if !execute_same_volume_move_recursive(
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
            ) {
                break;
            }
        } else {
            let mut dirs = Vec::new();
            let mut files = Vec::new();
            let mut empty_dirs = Vec::new();
            let mut created = Vec::new();
            let _ = ensure_dir_win32(orig_parent);
            collect_copy_work(
                TransferKind::Move,
                job_id,
                &[moved_dst.clone()],
                orig_parent,
                &shared,
                evt_tx,
                post_wake,
                &conflict_rx,
                &mut dirs,
                &mut files,
                &mut empty_dirs,
                &mut created,
                &mut cached_decision,
            );
            if !shared.cancelled.load(Ordering::Relaxed) {
                let errs_before = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                run_parallel_copy_workers(Arc::new(dirs), files, empty_dirs, Arc::clone(&shared));
                let errs_after = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                if !shared.cancelled.load(Ordering::Relaxed) && errs_after == errs_before {
                    let _ = remove_tree_fast_sync(&moved_dst);
                }
            }
        }
    }

    let errors = shared.errors.lock().map(|g| g.clone()).unwrap_or_default();
    TransferResult {
        job_id,
        kind: TransferKind::Move,
        succeeded: shared.succeeded.load(Ordering::Relaxed),
        skipped: shared.skipped.load(Ordering::Relaxed),
        errors,
        cancelled: shared.cancelled.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
        moved_pairs: Vec::new(),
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
}
