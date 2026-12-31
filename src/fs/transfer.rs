use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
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
    COPYFILE_FLAGS, CREATE_ALWAYS, CopyFileExW, CreateDirectoryW, CreateFileW, DeleteFileW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
    FILE_END_OF_FILE_INFO, FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_NONE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, FileEndOfFileInfo, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetFileAttributesW,
    GetVolumePathNameW, INVALID_FILE_ATTRIBUTES, MOVEFILE_COPY_ALLOWED, MOVE_FILE_FLAGS,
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
    static COPY_BUF_LARGE: RefCell<Vec<u8>> = RefCell::new(vec![0u8; 4 * 1024 * 1024]);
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
        })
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
        with_wide(&dir, |w| unsafe {
            let _ = CreateDirectoryW(w, None);
        });
    }
    path_attrs(path).is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0)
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

fn fast_move_same_vol_win32(src: &Path, dst: &Path) -> Result<(), u32> {
    let ok = with_two_wide(src, dst, |ws, wd| unsafe {
        MoveFileExW(ws, wd, MOVE_FILE_FLAGS(0))
    });
    if ok.is_ok() {
        Ok(())
    } else {
        Err(unsafe { GetLastError().0 })
    }
}

fn fast_move_win32(src: &Path, dst: &Path, replace: bool) -> Result<(), String> {
    if replace {
        if let Some(a) = path_attrs(dst) {
            if (a & FILE_ATTRIBUTE_READONLY.0) != 0 {
                with_wide(dst, |wd| unsafe {
                    let _ = SetFileAttributesW(wd, FILE_ATTRIBUTE_NORMAL);
                });
            }
        }
    }
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED
    } else {
        MOVEFILE_COPY_ALLOWED
    };
    let res = with_two_wide(src, dst, |ws, wd| unsafe { MoveFileExW(ws, wd, flags) });
    if res.is_ok() {
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Move failed (Win32 {code}): {}", src.display()))
    }
}

#[inline]
fn fast_delete_file_win32(path: &Path, attrs: u32) -> Result<(), String> {
    let deleted = with_wide(path, |wp| unsafe {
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
    });
    deleted.map_err(|code| format!("Delete failed (Win32 {code}): {}", path.display()))
}

#[inline]
fn fast_remove_empty_dir_win32(path: &Path) -> Result<(), String> {
    let removed = with_wide(path, |wp| unsafe {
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
    });
    removed.map_err(|code| format!("Remove folder failed (Win32 {code}): {}", path.display()))
}

fn create_dst_file_fast(dst: &Path, replace_existing: bool) -> Result<HANDLE, u32> {
    let open_once = || {
        with_wide(dst, |wd| unsafe {
            CreateFileW(
                wd,
                GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN,
                None,
            )
        })
    };
    if let Ok(dh) = open_once() {
        if dh != INVALID_HANDLE_VALUE {
            return Ok(dh);
        }
    }
    let code = unsafe { GetLastError().0 };
    if code == 5 && (replace_existing || path_attrs(dst).is_some_and(|a| (a & FILE_ATTRIBUTE_READONLY.0) != 0)) {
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
}

fn copy_file_fast(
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
    let special = (attrs
        & (FILE_ATTRIBUTE_ENCRYPTED.0
            | FILE_ATTRIBUTE_SPARSE_FILE.0
            | FILE_ATTRIBUTE_REPARSE_POINT.0))
        != 0;
    if special {
        return copy_file_ex_fallback(src, dst, size, shared);
    }

    let sh = match with_wide(src, |ws| unsafe {
        CreateFileW(
            ws,
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_SEQUENTIAL_SCAN,
            None,
        )
    }) {
        Ok(h) if h != INVALID_HANDLE_VALUE => h,
        _ => return copy_file_ex_fallback(src, dst, size, shared),
    };

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let _sg = HandleGuard(sh);

    let dh = match create_dst_file_fast(dst, replace_existing) {
        Ok(h) => h,
        Err(_) => {
            drop(_sg);
            return copy_file_ex_fallback(src, dst, size, shared);
        }
    };
    let _dg = HandleGuard(dh);

    let mut copied_this_file = 0u64;
    if size > 0 {
        if size >= 131_072 {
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

        let mut stream_fn = |buf: &mut Vec<u8>| -> Result<(), String> {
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
        };

        let stream_res = if size >= 32 * 1024 * 1024 {
            COPY_BUF_LARGE.with(|cell| {
                let mut buf = cell.borrow_mut();
                stream_fn(&mut buf)
            })
        } else {
            COPY_BUF_SMALL.with(|cell| {
                let mut buf = cell.borrow_mut();
                stream_fn(&mut buf)
            })
        };

        if let Err(e) = stream_res {
            drop(_dg);
            let _ = fast_delete_file_win32(dst, FILE_ATTRIBUTE_NORMAL.0);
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

fn copy_file_ex_fallback(
    src: &Path,
    dst: &Path,
    size: u64,
    shared: &JobShared,
) -> Result<(), String> {
    let mut cancel = BOOL(0);
    let ok = with_two_wide(src, dst, |ws, wd| unsafe {
        CopyFileExW(ws, wd, None, None, Some(&mut cancel), COPYFILE_FLAGS(0)).is_ok()
    });
    if ok {
        shared.completed_bytes.fetch_add(size, Ordering::Relaxed);
        Ok(())
    } else {
        let code = unsafe { GetLastError().0 };
        Err(format!("Copy failed (Win32 {code}): {}", src.display()))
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
    shared: Arc<JobShared>,
    evt_tx: &Sender<super::FsEvent>,
    post_wake: fn(),
    conflict_rx: &Receiver<Option<ConflictDecision>>,
    top_created: &mut Vec<PathBuf>,
    cached_decision: &mut Option<ConflictDecision>,
) {
    let _ = ensure_dir_win32(dest_dir);

    let worker_threads = thread::available_parallelism()
        .map(|n| n.get().clamp(4, 10))
        .unwrap_or(4);
    let (batch_tx, batch_rx) = bounded::<Vec<CompactFileWork>>(256);
    let mut handles = Vec::with_capacity(worker_threads);
    for _ in 0..worker_threads {
        let rx = batch_rx.clone();
        let sh = Arc::clone(&shared);
        handles.push(thread::spawn(move || {
            while let Ok(batch) = rx.recv() {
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
                    match copy_file_fast(
                        &src,
                        &dst,
                        item.size,
                        item.mtime,
                        item.attrs,
                        item.replace_existing,
                        &sh,
                    ) {
                        Ok(()) => {
                            sh.succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) if e == "Cancelled" => return,
                        Err(e) => sh.push_error(e),
                    }
                    sh.completed_items.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }
    drop(batch_rx);

    let mut cur_batch: Vec<CompactFileWork> = Vec::with_capacity(64);
    let flush_batch = |batch: &mut Vec<CompactFileWork>, tx: &Sender<Vec<CompactFileWork>>| -> bool {
        if batch.is_empty() {
            return true;
        }
        let send_vec = std::mem::replace(batch, Vec::with_capacity(64));
        tx.send(send_vec).is_ok()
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

    let total_top = sources.len();
    for (top_idx, src) in sources.iter().enumerate() {
        if shared.cancelled.load(Ordering::Relaxed) {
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
                    shared.push_error(format!("Missing source: {}", src.display()));
                    continue;
                }
            },
        };
        let is_dir = (src_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;

        if is_dir && is_subpath_ci(dest_dir, src) && kind != TransferKind::Duplicate {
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

            if dst_exists {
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
                    Some(ConflictChoice::Replace) => replace = true,
                    Some(ConflictChoice::Skip) => {
                        shared.skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    Some(ConflictChoice::KeepBoth) => {
                        let keep = if let Some(ref mut set) = dst_lower {
                            let kn = unique_keep_both_name_in_set(set, &src_name_str, false);
                            dest_dir.join(kn)
                        } else {
                            unique_keep_both_path(dest_dir, &src_name_str, false)
                        };
                        let pair = top_dir_pairs
                            .entry(src_parent.to_path_buf())
                            .or_insert_with(|| {
                                Arc::new(DirPair {
                                    src_dir: src_parent.to_path_buf(),
                                    dst_dir: dest_dir.to_path_buf(),
                                })
                            })
                            .clone();
                        let (sz, ft) = match (known_sz, known_ft) {
                            (Some(s), Some(t)) => (s, t),
                            _ => stat_size_and_filetime(src),
                        };
                        let dst_name = keep.file_name().map(|s| s.to_os_string());
                        if top_created.len() < 4096 {
                            top_created.push(keep);
                        }
                        shared.total_items.fetch_add(1, Ordering::Relaxed);
                        shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
                        cur_batch.push(CompactFileWork {
                            dir: pair,
                            name: src_name_os,
                            size: sz,
                            mtime: ft,
                            attrs: src_attrs,
                            dst_override: dst_name,
                            replace_existing: false,
                        });
                        if cur_batch.len() >= 64 && !flush_batch(&mut cur_batch, &batch_tx) {
                            break;
                        }
                        continue;
                    }
                    None => break,
                }
            } else if let Some(ref mut set) = dst_lower {
                if !needs_unique_name {
                    set.insert(src_name_lower);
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
            let (sz, ft) = match (known_sz, known_ft) {
                (Some(s), Some(t)) => (s, t),
                _ => stat_size_and_filetime(src),
            };
            let dst_override = (target_top.file_name() != Some(src_name_os.as_os_str()))
                .then(|| target_top.file_name().map(|s| s.to_os_string()))
                .flatten();
            if top_created.len() < 4096 {
                top_created.push(target_top);
            }
            shared.total_items.fetch_add(1, Ordering::Relaxed);
            shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
            cur_batch.push(CompactFileWork {
                dir: pair,
                name: src_name_os,
                size: sz,
                mtime: ft,
                attrs: src_attrs,
                dst_override,
                replace_existing: replace,
            });
            if cur_batch.len() >= 64 && !flush_batch(&mut cur_batch, &batch_tx) {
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
                        let _ = fast_delete_file_win32(&target_top, FILE_ATTRIBUTE_NORMAL.0);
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

        if top_created.len() < 4096 {
            top_created.push(top_dst.clone());
        }

        let mut stack: Vec<(PathBuf, PathBuf, bool)> = vec![(src.clone(), top_dst, top_is_brand_new)];
        while let Some((cur_src_dir, cur_dst_dir, brand_new)) = stack.pop() {
            if shared.cancelled.load(Ordering::Relaxed) {
                break;
            }
            let dir_already_existed = if brand_new {
                if let Err(e) = fast_create_dir_direct(&cur_dst_dir, true) {
                    shared.push_error(e);
                    continue;
                }
                false
            } else {
                let existed = path_attrs(&cur_dst_dir)
                    .is_some_and(|a| (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0);
                if !existed {
                    if let Err(e) = fast_create_dir_direct(&cur_dst_dir, false) {
                        shared.push_error(e);
                        continue;
                    }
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
                if shared.cancelled.load(Ordering::Relaxed) {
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
                cur_batch.push(CompactFileWork {
                    dir: Arc::clone(&pair),
                    name,
                    size,
                    mtime,
                    attrs,
                    dst_override,
                    replace_existing: replace,
                });
                if cur_batch.len() >= 64 {
                    let _ = flush_batch(&mut cur_batch, &batch_tx);
                }
            });

            for (sub_name, sub_bn) in subdir_batch.into_iter().rev() {
                stack.push((cur_src_dir.join(&sub_name), cur_dst_dir.join(&sub_name), sub_bn));
            }
        }
    }

    let _ = flush_batch(&mut cur_batch, &batch_tx);
    drop(batch_tx);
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
            shared.set_current_throttled(s_name);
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
        match fast_move_same_vol_win32(&src, &dst) {
            Ok(()) => {
                shared.succeeded.fetch_add(1, Ordering::Relaxed);
                if moved_pairs.len() < 50_000 {
                    moved_pairs.push((src, dst));
                }
            }
            Err(183 | 80) => {
                fallback_conflicts.push((src, dst));
            }
            Err(code) => {
                shared.push_error(format!("Move failed (Win32 {code}): {}", src.display()));
            }
        }
        shared.completed_items.fetch_add(1, Ordering::Relaxed);
    }
    fallback_conflicts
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
                let _ = fast_delete_file_win32(&fp, attrs);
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
        fast_remove_empty_dir_win32(&d.path)?;
    }
    Ok(())
}

fn execute_parallel_permanent_delete(sources: &[PathBuf], shared: Arc<JobShared>) {
    let n_workers = thread::available_parallelism()
        .map(|n| n.get().clamp(4, 12))
        .unwrap_or(6);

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
                    match fast_delete_file_win32(&fp, item.attrs) {
                        Ok(()) => {
                            sh.succeeded.fetch_add(1, Ordering::Relaxed);
                            sh.completed_bytes.fetch_add(item.size, Ordering::Relaxed);
                        }
                        Err(e) => sh.push_error(e),
                    }
                    sh.completed_items.fetch_add(1, Ordering::Relaxed);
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
                shared.total_items.fetch_add(1, Ordering::Relaxed);
            } else if !src_name_os.is_empty() {
                let sz = size_hint.unwrap_or_else(|| {
                    if sources.len() > 16 {
                        0
                    } else {
                        stat_size_and_filetime(src).0
                    }
                });
                let dir_arc = flat_parent_arcs
                    .entry(src_parent.to_path_buf())
                    .or_insert_with(|| Arc::new(src_parent.to_path_buf()))
                    .clone();
                shared.total_items.fetch_add(1, Ordering::Relaxed);
                shared.total_bytes.fetch_add(sz, Ordering::Relaxed);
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
            shared.total_items.fetch_add(1, Ordering::Relaxed);

            let mut subdirs = Vec::new();
            enumerate_dir_entries_win32(&dir_arc, |name, cattrs, size, _| {
                if (cattrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                    subdirs.push(name);
                } else {
                    shared.total_items.fetch_add(1, Ordering::Relaxed);
                    shared.total_bytes.fetch_add(size, Ordering::Relaxed);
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
                if let Err(e) = fast_remove_empty_dir_win32(&d) {
                    shared.push_error(e);
                } else {
                    shared.succeeded.fetch_add(1, Ordering::Relaxed);
                }
                shared.completed_items.fetch_add(1, Ordering::Relaxed);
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
                        if let Err(e) = fast_remove_empty_dir_win32(d) {
                            sh.push_error(e);
                        } else {
                            sh.succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        sh.completed_items.fetch_add(1, Ordering::Relaxed);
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

    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let ticker = spawn_progress_ticker(
        job_id,
        kind,
        label,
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
            execute_parallel_permanent_delete(&sources, Arc::clone(&shared));
        }
        TransferKind::DeleteRecycle => {
            execute_recycle_bin_delete(&sources, Arc::clone(&shared));
        }
        TransferKind::Copy | TransferKind::Duplicate => {
            if let Some(ref dst) = dest_dir {
                execute_streaming_copy(
                    kind,
                    job_id,
                    &sources,
                    dst,
                    Arc::clone(&shared),
                    evt_tx,
                    post_wake,
                    &conflict_rx,
                    &mut created_paths,
                    &mut cached_decision,
                );
                primary_select = created_paths.first().cloned();
            }
        }
        TransferKind::Move => {
            if let Some(ref dst) = dest_dir {
                let _ = ensure_dir_win32(dst);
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
                    let mut cross_created = Vec::new();
                    let errs_before = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                    execute_streaming_copy(
                        TransferKind::Move,
                        job_id,
                        &cross_vol_sources,
                        dst,
                        Arc::clone(&shared),
                        evt_tx,
                        post_wake,
                        &conflict_rx,
                        &mut cross_created,
                        &mut cached_decision,
                    );
                    if primary_select.is_none() {
                        primary_select = cross_created.first().cloned();
                    }
                    let errs_after = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
                    if !shared.cancelled.load(Ordering::Relaxed) && errs_after == errs_before {
                        let to_delete: Vec<PathBuf> = cross_vol_sources
                            .into_iter()
                            .filter(|s| {
                                let nm = s.file_name().unwrap_or_default();
                                let candidate = dst.join(nm);
                                let dest_written = cross_created
                                    .iter()
                                    .find(|p| p.parent() == Some(dst.as_path()))
                                    .cloned()
                                    .unwrap_or(candidate);
                                if dest_written.exists() {
                                    if moved_pairs.len() < 50_000 {
                                        moved_pairs.push((s.clone(), dest_written));
                                    }
                                    true
                                } else {
                                    false
                                }
                            })
                            .collect();
                        if !to_delete.is_empty() {
                            execute_parallel_permanent_delete(&to_delete, Arc::clone(&shared));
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
            let mut cross_created = Vec::new();
            let errs_before = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
            execute_streaming_copy(
                TransferKind::Move,
                job_id,
                std::slice::from_ref(&moved_dst),
                dest_parent,
                Arc::clone(&shared),
                evt_tx,
                post_wake,
                &conflict_rx,
                &mut cross_created,
                &mut cached_decision,
            );
            let errs_after = shared.errors.lock().map(|g| g.len()).unwrap_or(0);
            if !shared.cancelled.load(Ordering::Relaxed) && errs_after == errs_before && orig_src.exists() {
                let _ = remove_tree_fast_sync(&moved_dst);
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
}
