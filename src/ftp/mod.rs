use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::fs::ops::{self, CommandNoWindow};
use crate::fs::{FileEntry, FileKind, classify_extension, format_size};
use crate::platform::post_wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FtpScheme {
    Ftp,
    Ftps,
    Sftp,
}

impl FtpScheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Sftp => "sftp",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Ftp => 21,
            Self::Ftps => 990,
            Self::Sftp => 22,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FtpLocation {
    pub scheme: FtpScheme,
    pub host: String,
    pub port: u16,
    pub remote_path: String,
    pub username: String,
    pub password: String,
}

impl FtpLocation {
    pub fn normalized_dir(&self) -> String {
        let p = self.remote_path.trim();
        if p.is_empty() || p == "/" {
            "/".to_string()
        } else {
            let trimmed = p.trim_matches('/');
            format!("/{trimmed}")
        }
    }

    pub fn authority(&self) -> String {
        if self.port == self.scheme.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn base_url(&self) -> String {
        format!("{}://{}", self.scheme.as_str(), self.authority())
    }

    pub fn display_url(&self) -> String {
        let dir = self.normalized_dir();
        let suffix = if dir == "/" { "/" } else { &dir };
        format!("{}://{}:{}{}", self.scheme.as_str(), self.host, self.port, suffix)
    }

    pub fn dir_url(&self) -> String {
        let dir = self.normalized_dir();
        if dir == "/" {
            format!("{}://{}:{}/", self.scheme.as_str(), self.host, self.port)
        } else {
            format!("{}://{}:{}{}/", self.scheme.as_str(), self.host, self.port, dir)
        }
    }

    pub fn root_url(&self) -> String {
        format!("{}://{}:{}/", self.curl_scheme(), self.host, self.port)
    }

    fn curl_scheme(&self) -> &'static str {
        if self.scheme == FtpScheme::Ftps && self.port != 990 {
            "ftp"
        } else {
            self.scheme.as_str()
        }
    }

    pub fn with_remote_path(&self, remote_path: String) -> Self {
        let mut next = self.clone();
        next.remote_path = remote_path;
        next
    }

    pub fn entry_remote_path(&self, name: &str) -> String {
        join_remote_path(&self.normalized_dir(), name)
    }

    pub fn entry_url(&self, name: &str) -> String {
        format!(
            "{}://{}:{}{}",
            self.curl_scheme(),
            self.host,
            self.port,
            encode_url_path(&self.entry_remote_path(name))
        )
    }

    pub fn parent_remote(&self) -> Option<String> {
        let dir = self.normalized_dir();
        if dir == "/" {
            return None;
        }
        match dir.rsplit_once('/') {
            Some(("", _)) | None => Some("/".to_string()),
            Some((parent, _)) => Some(parent.to_string()),
        }
    }

    pub fn breadcrumb_segments(&self) -> Vec<(String, String)> {
        let mut out = vec![(self.base_url(), "/".to_string())];
        let dir = self.normalized_dir();
        if dir != "/" {
            let mut accum = String::new();
            for part in dir.trim_start_matches('/').split('/').filter(|s| !s.is_empty()) {
                accum.push('/');
                accum.push_str(part);
                out.push((part.to_string(), accum.clone()));
            }
        }
        out
    }
}

pub fn join_remote_path(base_dir: &str, name: &str) -> String {
    let clean = name.trim_matches('/');
    let trimmed_base = base_dir.trim();
    if trimmed_base.is_empty() || trimmed_base == "/" {
        if clean.is_empty() {
            "/".to_string()
        } else {
            format!("/{clean}")
        }
    } else {
        let norm_base = format!("/{}", trimmed_base.trim_matches('/'));
        if clean.is_empty() {
            norm_base
        } else {
            format!("{norm_base}/{clean}")
        }
    }
}

pub fn parse_ftp_url(raw: &str) -> Option<FtpLocation> {
    let trimmed = raw.trim();
    if trimmed.contains(['\r', '\n', '\0']) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("sftp://") {
        (FtpScheme::Sftp, &trimmed[7..])
    } else if lower.starts_with("ftps://") {
        (FtpScheme::Ftps, &trimmed[7..])
    } else if lower.starts_with("ftp://") {
        (FtpScheme::Ftp, &trimmed[6..])
    } else {
        return None;
    };

    let (auth_and_host, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    let (user_pass, host_port) = match auth_and_host.rsplit_once('@') {
        Some((up, hp)) => (Some(up), hp),
        None => (None, auth_and_host),
    };

    if host_port.is_empty() {
        return None;
    }

    let (host, port) = if host_port.starts_with('[') {
        if let Some(end_bracket) = host_port.find(']') {
            let h = &host_port[..=end_bracket];
            let suffix = &host_port[end_bracket + 1..];
            let p = if suffix.is_empty() {
                scheme.default_port()
            } else if let Some(p_str) = suffix.strip_prefix(':') {
                let p = p_str.parse::<u16>().ok()?;
                if p == 0 {
                    return None;
                }
                p
            } else {
                return None;
            };
            (h.to_string(), p)
        } else {
            return None;
        }
    } else if host_port.matches(':').count() > 1 {
        return None;
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        let p = p_str.parse::<u16>().ok()?;
        if p == 0 {
            return None;
        }
        (h.to_string(), p)
    } else {
        (host_port.to_string(), scheme.default_port())
    };

    let host_clean = host.trim().to_string();
    if host_clean.is_empty()
        || host_clean.starts_with('-')
        || host_clean.chars().any(char::is_whitespace)
        || host_clean.contains(['@', '/', '\\', '\r', '\n', '\0'])
    {
        return None;
    }
    let host = host_clean;

    let (username, password) = match user_pass {
        Some(up) => match up.split_once(':') {
            Some((u, p)) => (percent_decode_component(u), percent_decode_component(p)),
            None => (percent_decode_component(up), String::new()),
        },
        None => (String::new(), String::new()),
    };
    if username.contains([':', '\r', '\n', '\0']) || password.contains(['\r', '\n', '\0']) {
        return None;
    }

    let decoded_path = percent_decode_component(path_part);
    let remote_path = if decoded_path.is_empty() || decoded_path == "/" {
        "/".to_string()
    } else {
        format!("/{}", decoded_path.trim_matches('/'))
    };

    Some(FtpLocation {
        scheme,
        host,
        port,
        remote_path,
        username,
        password,
    })
}

pub enum FtpCommand {
    LoadDir {
        pane_id: usize,
        gen_id: u64,
        loc: FtpLocation,
    },
    Download {
        pane_id: usize,
        loc: FtpLocation,
        remote_name: String,
        dest_dir: PathBuf,
        open_after: bool,
    },
    DownloadItems {
        job_id: u64,
        pane_id: usize,
        loc: FtpLocation,
        remote_items: Vec<(String, bool)>,
        dest_dir: PathBuf,
        open_first: bool,
        cancel: Arc<AtomicBool>,
    },
    Upload {
        job_id: u64,
        pane_id: usize,
        loc: FtpLocation,
        local_files: Vec<PathBuf>,
        cancel: Arc<AtomicBool>,
    },
    CreateDir {
        pane_id: usize,
        loc: FtpLocation,
        name: String,
    },
    Rename {
        pane_id: usize,
        loc: FtpLocation,
        old_name: String,
        new_name: String,
    },
    Delete {
        pane_id: usize,
        loc: FtpLocation,
        name: String,
        is_dir: bool,
    },
}

pub enum FtpEvent {
    DirLoaded {
        pane_id: usize,
        gen_id: u64,
        loc: FtpLocation,
        entries: Vec<FileEntry>,
    },
    AuthRequired {
        pane_id: usize,
        gen_id: u64,
        loc: FtpLocation,
        message: String,
    },
    Error {
        pane_id: usize,
        gen_id: u64,
        message: String,
    },
    ActionFinished {
        pane_id: usize,
        loc: FtpLocation,
        ok: bool,
        message: String,
        refresh: bool,
    },
    TransferProgress {
        job_id: u64,
        is_upload: bool,
        label: String,
        current_item: String,
        completed_items: u64,
        total_items: u64,
        completed_bytes: u64,
        total_bytes: u64,
        bytes_per_sec: f64,
    },
    TransferFinished {
        job_id: u64,
        pane_id: usize,
        is_upload: bool,
        succeeded: u64,
        errors: Vec<String>,
        cancelled: bool,
        open_after: Option<PathBuf>,
    },
}

pub struct FtpEngine {
    pub tx: Sender<FtpCommand>,
    pub rx: Receiver<FtpEvent>,
    pub generation: Arc<[AtomicU64; 2]>,
}

impl FtpEngine {
    pub fn start() -> Self {
        let (tx, cmd_rx) = unbounded::<FtpCommand>();
        let (evt_tx, rx) = unbounded::<FtpEvent>();
        let generation = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let worker_gen = generation.clone();

        thread::spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    FtpCommand::LoadDir { pane_id, gen_id, loc } => {
                        let slot = pane_id.min(1);
                        if worker_gen[slot].load(Ordering::Relaxed) != gen_id {
                            continue;
                        }
                        match list_remote_dir(&loc) {
                            Ok(entries) => {
                                if worker_gen[slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FtpEvent::DirLoaded {
                                        pane_id,
                                        gen_id,
                                        loc,
                                        entries,
                                    });
                                    post_wake();
                                }
                            }
                            Err(FtpErr::Auth(msg)) => {
                                if worker_gen[slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FtpEvent::AuthRequired {
                                        pane_id,
                                        gen_id,
                                        loc,
                                        message: msg,
                                    });
                                    post_wake();
                                }
                            }
                            Err(FtpErr::Msg(msg)) => {
                                if worker_gen[slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FtpEvent::Error { pane_id, gen_id, message: msg });
                                    post_wake();
                                }
                            }
                        }
                    }
                    FtpCommand::Download { pane_id, loc, remote_name, dest_dir, open_after } => {
                        handle_single_download(&evt_tx, pane_id, loc, remote_name, dest_dir, open_after);
                    }
                    FtpCommand::DownloadItems {
                        job_id,
                        pane_id,
                        loc,
                        remote_items,
                        dest_dir,
                        open_first,
                        cancel,
                    } => {
                        let tx = evt_tx.clone();
                        thread::spawn(move || {
                            run_download_items_job(
                                &tx,
                                job_id,
                                pane_id,
                                loc,
                                remote_items,
                                dest_dir,
                                open_first,
                                cancel,
                            );
                        });
                    }
                    FtpCommand::Upload { job_id, pane_id, loc, local_files, cancel } => {
                        let tx = evt_tx.clone();
                        thread::spawn(move || {
                            run_upload_job(&tx, job_id, pane_id, loc, local_files, cancel);
                        });
                    }
                    FtpCommand::CreateDir { pane_id, loc, name } => {
                        if !is_safe_remote_name(&name) {
                            let _ = evt_tx.send(FtpEvent::ActionFinished {
                                pane_id,
                                loc,
                                ok: false,
                                message: "Invalid folder name".to_string(),
                                refresh: false,
                            });
                            post_wake();
                            continue;
                        }
                        let remote_target = loc.entry_remote_path(&name);
                        let (ok, msg) = create_remote_dir(&loc, &remote_target, &name);
                        let _ = evt_tx.send(FtpEvent::ActionFinished {
                            pane_id,
                            loc,
                            ok,
                            message: msg,
                            refresh: ok,
                        });
                        post_wake();
                    }
                    FtpCommand::Rename { pane_id, loc, old_name, new_name } => {
                        if !is_safe_remote_name(&old_name) || !is_safe_remote_name(&new_name) {
                            let _ = evt_tx.send(FtpEvent::ActionFinished {
                                pane_id,
                                loc,
                                ok: false,
                                message: "Invalid name".to_string(),
                                refresh: false,
                            });
                            post_wake();
                            continue;
                        }
                        let old_p = loc.entry_remote_path(&old_name);
                        let new_p = loc.entry_remote_path(&new_name);
                        let (ok, msg) = rename_remote_entry(&loc, &old_p, &new_p, &new_name);
                        let _ = evt_tx.send(FtpEvent::ActionFinished {
                            pane_id,
                            loc,
                            ok,
                            message: msg,
                            refresh: ok,
                        });
                        post_wake();
                    }
                    FtpCommand::Delete { pane_id, loc, name, is_dir } => {
                        if !is_safe_remote_name(&name) {
                            let _ = evt_tx.send(FtpEvent::ActionFinished {
                                pane_id,
                                loc,
                                ok: false,
                                message: "Invalid name".to_string(),
                                refresh: false,
                            });
                            post_wake();
                            continue;
                        }
                        let target = loc.entry_remote_path(&name);
                        let (ok, msg) = delete_remote_entry(&loc, &target, &name, is_dir);
                        let _ = evt_tx.send(FtpEvent::ActionFinished {
                            pane_id,
                            loc,
                            ok,
                            message: msg,
                            refresh: ok,
                        });
                        post_wake();
                    }
                }
            }
        });

        Self { tx, rx, generation }
    }

    pub fn request_dir(&self, pane_id: usize, loc: FtpLocation) -> u64 {
        let slot = pane_id.min(1);
        let gen_id = self.generation[slot].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FtpCommand::LoadDir { pane_id, gen_id, loc });
        gen_id
    }
}

fn handle_single_download(
    evt_tx: &Sender<FtpEvent>,
    pane_id: usize,
    loc: FtpLocation,
    remote_name: String,
    dest_dir: PathBuf,
    open_after: bool,
) {
    if !is_safe_remote_name(&remote_name) || !is_safe_windows_filename(&remote_name) {
        let _ = evt_tx.send(FtpEvent::ActionFinished {
            pane_id,
            loc,
            ok: false,
            message: "Invalid remote file name".to_string(),
            refresh: false,
        });
        post_wake();
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
        let _ = evt_tx.send(FtpEvent::ActionFinished {
            pane_id,
            loc,
            ok: false,
            message: format!("Download folder error: {e}"),
            refresh: false,
        });
        post_wake();
        return;
    }
    let local_target = if open_after {
        dest_dir.join(&remote_name)
    } else {
        let p = Path::new(&remote_name);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(&remote_name);
        let ext = p.extension().and_then(|s| s.to_str());
        ops::unique_path_in_dir(&dest_dir, stem, ext)
    };
    let remote_path = loc.entry_remote_path(&remote_name);
    let temp_path = make_temp_download_path(&local_target, 0, 0);
    let cancel = AtomicBool::new(false);
    match download_remote_file_to_path(&loc, &remote_path, &temp_path, &cancel, || {}) {
        Ok(false) => {
            if open_after && local_target.exists() {
                let _ = std::fs::remove_file(&local_target);
            }
            if let Err(e) = std::fs::rename(&temp_path, &local_target) {
                let _ = std::fs::remove_file(&temp_path);
                let _ = evt_tx.send(FtpEvent::ActionFinished {
                    pane_id,
                    loc,
                    ok: false,
                    message: format!("Failed to save downloaded file: {e}"),
                    refresh: false,
                });
            } else {
                if open_after {
                    let _ = ops::open_item(&local_target);
                }
                let _ = evt_tx.send(FtpEvent::ActionFinished {
                    pane_id,
                    loc,
                    ok: true,
                    message: if open_after {
                        format!("Opened {remote_name}")
                    } else {
                        format!("Downloaded {remote_name}")
                    },
                    refresh: false,
                });
            }
        }
        Ok(true) => {
            let _ = std::fs::remove_file(&temp_path);
            let _ = evt_tx.send(FtpEvent::ActionFinished {
                pane_id,
                loc,
                ok: false,
                message: "Download cancelled".to_string(),
                refresh: false,
            });
        }
        Err(msg) => {
            let _ = std::fs::remove_file(&temp_path);
            let _ = evt_tx.send(FtpEvent::ActionFinished {
                pane_id,
                loc,
                ok: false,
                message: msg,
                refresh: false,
            });
        }
    }
    post_wake();
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadFileItem {
    pub local_path: PathBuf,
    pub remote_path: String,
    pub display_name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UploadPlan {
    pub dirs_to_create: Vec<String>,
    pub files: Vec<UploadFileItem>,
    pub total_bytes: u64,
    pub errors: Vec<String>,
}

pub fn collect_local_upload_items(base_remote_dir: &str, local_files: &[PathBuf]) -> UploadPlan {
    let mut plan = UploadPlan::default();
    for path in local_files {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            plan.errors.push(format!("Invalid local path: {}", path.display()));
            continue;
        };
        if !is_safe_remote_name(name) {
            plan.errors.push(format!("Invalid file name: {name}"));
            continue;
        }
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) => {
                plan.errors.push(format!("{name}: {e}"));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            plan.errors.push(format!("Skipped symlink: {name}"));
            continue;
        }
        let remote_path = join_remote_path(base_remote_dir, name);
        if meta.is_dir() {
            plan.dirs_to_create.push(remote_path.clone());
            walk_local_upload_dir(path, &remote_path, name, 0, &mut plan);
        } else {
            plan.total_bytes = plan.total_bytes.saturating_add(meta.len());
            plan.files.push(UploadFileItem {
                local_path: path.clone(),
                remote_path,
                display_name: name.to_string(),
                size: meta.len(),
            });
        }
    }
    plan
}

fn walk_local_upload_dir(
    local_dir: &Path,
    remote_dir: &str,
    rel_prefix: &str,
    depth: usize,
    plan: &mut UploadPlan,
) {
    if depth >= 64 {
        plan.errors.push(format!("Max folder depth exceeded at {rel_prefix}"));
        return;
    }
    let read_dir = match std::fs::read_dir(local_dir) {
        Ok(rd) => rd,
        Err(e) => {
            plan.errors.push(format!("{rel_prefix}: {e}"));
            return;
        }
    };
    let mut children: Vec<(String, PathBuf)> = Vec::new();
    for entry_res in read_dir {
        match entry_res {
            Ok(entry) => {
                let p = entry.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    children.push((name.to_string(), p));
                }
            }
            Err(e) => {
                plan.errors.push(format!("{rel_prefix}: {e}"));
            }
        }
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, child_path) in children {
        if !is_safe_remote_name(&name) {
            plan.errors.push(format!("Invalid file name: {rel_prefix}/{name}"));
            continue;
        }
        let meta = match std::fs::symlink_metadata(&child_path) {
            Ok(m) => m,
            Err(e) => {
                plan.errors.push(format!("{rel_prefix}/{name}: {e}"));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let child_remote = join_remote_path(remote_dir, &name);
        let child_rel = format!("{rel_prefix}/{name}");
        if meta.is_dir() {
            plan.dirs_to_create.push(child_remote.clone());
            walk_local_upload_dir(&child_path, &child_remote, &child_rel, depth + 1, plan);
        } else {
            plan.total_bytes = plan.total_bytes.saturating_add(meta.len());
            plan.files.push(UploadFileItem {
                local_path: child_path,
                remote_path: child_remote,
                display_name: child_rel,
                size: meta.len(),
            });
        }
    }
}

fn run_upload_job(
    evt_tx: &Sender<FtpEvent>,
    job_id: u64,
    pane_id: usize,
    loc: FtpLocation,
    local_files: Vec<PathBuf>,
    cancel: Arc<AtomicBool>,
) {
    let label = format!("Uploading to {}", loc.host);
    let plan = collect_local_upload_items(&loc.normalized_dir(), &local_files);
    let mut errors = plan.errors;
    let total_items = if !plan.files.is_empty() {
        plan.files.len() as u64
    } else {
        plan.dirs_to_create.len() as u64
    };
    let total_bytes = plan.total_bytes;
    let start = Instant::now();
    let mut completed_items = 0u64;
    let mut completed_bytes = 0u64;
    let mut succeeded = 0u64;
    let mut cancelled = cancel.load(Ordering::Relaxed);

    let _ = evt_tx.send(FtpEvent::TransferProgress {
        job_id,
        is_upload: true,
        label: label.clone(),
        current_item: plan
            .files
            .first()
            .map(|f| f.display_name.clone())
            .or_else(|| plan.dirs_to_create.first().cloned())
            .unwrap_or_default(),
        completed_items: 0,
        total_items,
        completed_bytes: 0,
        total_bytes,
        bytes_per_sec: 0.0,
    });
    post_wake();

    if !cancelled && !plan.dirs_to_create.is_empty() {
        if loc.scheme == FtpScheme::Sftp {
            let strict_dirs = plan.files.is_empty();
            for chunk in plan.dirs_to_create.chunks(100) {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let mut script = String::new();
                for d in chunk {
                    if strict_dirs {
                        script.push_str(&format!("mkdir {}\n", quote_sftp_arg(d)));
                    } else {
                        script.push_str(&format!("-mkdir {}\n", quote_sftp_arg(d)));
                    }
                }
                match run_sftp_batch_cancellable(&loc, &script, &cancel, || {}) {
                    Ok((status, stderr, was_cancelled)) => {
                        if was_cancelled {
                            cancelled = true;
                            break;
                        }
                        if strict_dirs {
                            if status.success() {
                                let n = chunk.len() as u64;
                                succeeded += n;
                                completed_items += n;
                            } else {
                                errors.push(first_sftp_err(&stderr));
                            }
                        }
                    }
                    Err(e) => {
                        errors.push(e);
                        if strict_dirs {
                            break;
                        }
                    }
                }
            }
        } else {
            for d in &plan.dirs_to_create {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let res = run_quote_cancellable(&loc, &[format!("MKD {d}")], &cancel);
                match res {
                    Ok((true, _, was_cancelled)) => {
                        if was_cancelled {
                            cancelled = true;
                            break;
                        }
                        if plan.files.is_empty() {
                            succeeded += 1;
                            completed_items += 1;
                        }
                    }
                    Ok((false, err, was_cancelled)) => {
                        if was_cancelled {
                            cancelled = true;
                            break;
                        }
                        if plan.files.is_empty() {
                            let dir_loc = loc.with_remote_path(d.clone());
                            if list_ftp_dir(&dir_loc).is_ok() {
                                succeeded += 1;
                                completed_items += 1;
                            } else {
                                errors.push(format!("{d}: {err}"));
                            }
                        }
                    }
                    Err(e) => {
                        errors.push(format!("{d}: {e}"));
                    }
                }
            }
        }
    }

    if !cancelled {
        let mut last_tick_emit = Instant::now();
        for item in &plan.files {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let elapsed = start.elapsed().as_secs_f64().max(0.05);
            let _ = evt_tx.send(FtpEvent::TransferProgress {
                job_id,
                is_upload: true,
                label: label.clone(),
                current_item: item.display_name.clone(),
                completed_items,
                total_items,
                completed_bytes,
                total_bytes,
                bytes_per_sec: completed_bytes as f64 / elapsed,
            });
            post_wake();

            let res = upload_single_file(&loc, &item.local_path, &item.remote_path, &cancel, || {
                if last_tick_emit.elapsed() >= Duration::from_millis(150) {
                    last_tick_emit = Instant::now();
                    let elapsed_now = start.elapsed().as_secs_f64().max(0.05);
                    let _ = evt_tx.send(FtpEvent::TransferProgress {
                        job_id,
                        is_upload: true,
                        label: label.clone(),
                        current_item: item.display_name.clone(),
                        completed_items,
                        total_items,
                        completed_bytes,
                        total_bytes,
                        bytes_per_sec: completed_bytes as f64 / elapsed_now,
                    });
                    post_wake();
                }
            });

            match res {
                Ok(true) => {
                    cancelled = true;
                    break;
                }
                Ok(false) => {
                    succeeded += 1;
                    completed_items += 1;
                    completed_bytes = completed_bytes.saturating_add(item.size);
                }
                Err(e) => {
                    completed_items += 1;
                    errors.push(format!("{}: {e}", item.display_name));
                }
            }

            let elapsed = start.elapsed().as_secs_f64().max(0.05);
            let _ = evt_tx.send(FtpEvent::TransferProgress {
                job_id,
                is_upload: true,
                label: label.clone(),
                current_item: item.display_name.clone(),
                completed_items,
                total_items,
                completed_bytes,
                total_bytes,
                bytes_per_sec: completed_bytes as f64 / elapsed,
            });
            post_wake();
        }
    }

    let _ = evt_tx.send(FtpEvent::TransferFinished {
        job_id,
        pane_id,
        is_upload: true,
        succeeded,
        errors,
        cancelled,
        open_after: None,
    });
    post_wake();
}

struct DownloadFileItem {
    remote_path: String,
    local_path: PathBuf,
    display_name: String,
    size: u64,
}

struct DownloadPlan {
    dirs_to_create: Vec<PathBuf>,
    files: Vec<DownloadFileItem>,
    total_bytes: u64,
    errors: Vec<String>,
    cancelled: bool,
}

fn collect_remote_download_plan(
    loc: &FtpLocation,
    remote_items: &[(String, bool)],
    dest_dir: &Path,
    open_first: bool,
    cancel: &AtomicBool,
) -> DownloadPlan {
    let mut plan = DownloadPlan {
        dirs_to_create: Vec::new(),
        files: Vec::new(),
        total_bytes: 0,
        errors: Vec::new(),
        cancelled: false,
    };

    let has_top_file = remote_items.iter().any(|(_, is_dir)| !*is_dir);
    let top_entries = if has_top_file {
        list_remote_dir(loc).ok()
    } else {
        None
    };

    let mut visited = HashSet::new();
    for (name, is_dir) in remote_items {
        if cancel.load(Ordering::Relaxed) {
            plan.cancelled = true;
            return plan;
        }
        if !is_safe_remote_name(name) || !is_safe_windows_filename(name) {
            plan.errors.push(format!("Invalid remote name: {name}"));
            continue;
        }
        let remote_path = loc.entry_remote_path(name);
        if *is_dir {
            let local_dir = if open_first {
                dest_dir.join(name)
            } else {
                ops::unique_path_in_dir(dest_dir, name, None)
            };
            plan.dirs_to_create.push(local_dir.clone());
            walk_remote_download_dir(
                loc,
                &remote_path,
                &local_dir,
                name,
                0,
                &mut visited,
                cancel,
                &mut plan,
            );
            if plan.cancelled {
                return plan;
            }
        } else {
            let local_target = if open_first {
                dest_dir.join(name)
            } else {
                let p = Path::new(name);
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
                let ext = p.extension().and_then(|s| s.to_str());
                ops::unique_path_in_dir(dest_dir, stem, ext)
            };
            let known_size = top_entries
                .as_ref()
                .and_then(|list| list.iter().find(|e| e.name == *name && !e.is_dir))
                .map(|e| e.size)
                .unwrap_or(0);
            plan.total_bytes = plan.total_bytes.saturating_add(known_size);
            plan.files.push(DownloadFileItem {
                remote_path,
                local_path: local_target,
                display_name: name.clone(),
                size: known_size,
            });
        }
    }

    plan
}

fn walk_remote_download_dir(
    base_loc: &FtpLocation,
    remote_dir: &str,
    local_dir: &Path,
    rel_prefix: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    cancel: &AtomicBool,
    plan: &mut DownloadPlan,
) {
    if cancel.load(Ordering::Relaxed) {
        plan.cancelled = true;
        return;
    }
    if depth >= 64 {
        plan.errors.push(format!("Max folder depth exceeded at {rel_prefix}"));
        return;
    }
    if !visited.insert(remote_dir.to_string()) {
        return;
    }
    let dir_loc = base_loc.with_remote_path(remote_dir.to_string());
    let entries = match list_remote_dir(&dir_loc) {
        Ok(list) => list,
        Err(FtpErr::Auth(msg)) | Err(FtpErr::Msg(msg)) => {
            plan.errors.push(format!("{rel_prefix}: {msg}"));
            return;
        }
    };

    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            plan.cancelled = true;
            return;
        }
        if !is_safe_remote_name(&entry.name) || !is_safe_windows_filename(&entry.name) {
            plan.errors.push(format!("Invalid remote name: {rel_prefix}/{}", entry.name));
            continue;
        }
        if entry.is_dir && entry.is_reparse {
            continue;
        }
        let child_remote = join_remote_path(remote_dir, &entry.name);
        let child_local = local_dir.join(&entry.name);
        let child_rel = format!("{rel_prefix}/{}", entry.name);
        if entry.is_dir {
            plan.dirs_to_create.push(child_local.clone());
            walk_remote_download_dir(
                base_loc,
                &child_remote,
                &child_local,
                &child_rel,
                depth + 1,
                visited,
                cancel,
                plan,
            );
            if plan.cancelled {
                return;
            }
        } else {
            plan.total_bytes = plan.total_bytes.saturating_add(entry.size);
            plan.files.push(DownloadFileItem {
                remote_path: child_remote,
                local_path: child_local,
                display_name: child_rel,
                size: entry.size,
            });
        }
    }
}

fn run_download_items_job(
    evt_tx: &Sender<FtpEvent>,
    job_id: u64,
    pane_id: usize,
    loc: FtpLocation,
    remote_items: Vec<(String, bool)>,
    dest_dir: PathBuf,
    open_first: bool,
    cancel: Arc<AtomicBool>,
) {
    let label = format!("Downloading from {}", loc.host);
    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
        let _ = evt_tx.send(FtpEvent::TransferFinished {
            job_id,
            pane_id,
            is_upload: false,
            succeeded: 0,
            errors: vec![format!("Download folder error: {e}")],
            cancelled: false,
            open_after: None,
        });
        post_wake();
        return;
    }

    let plan = collect_remote_download_plan(&loc, &remote_items, &dest_dir, open_first, &cancel);
    let mut errors = plan.errors;
    if plan.cancelled {
        let _ = evt_tx.send(FtpEvent::TransferFinished {
            job_id,
            pane_id,
            is_upload: false,
            succeeded: 0,
            errors,
            cancelled: true,
            open_after: None,
        });
        post_wake();
        return;
    }

    let mut dir_ok = 0u64;
    for dir_path in &plan.dirs_to_create {
        if let Err(e) = std::fs::create_dir_all(dir_path) {
            errors.push(format!("{}: {e}", dir_path.display()));
        } else {
            dir_ok += 1;
        }
    }

    let total_items = if !plan.files.is_empty() {
        plan.files.len() as u64
    } else {
        plan.dirs_to_create.len() as u64
    };
    let mut total_bytes = plan.total_bytes;
    let mut completed_items = 0u64;
    let mut completed_bytes = 0u64;
    let mut succeeded = if plan.files.is_empty() { dir_ok } else { 0 };
    if plan.files.is_empty() {
        completed_items = dir_ok;
    }
    let mut cancelled = cancel.load(Ordering::Relaxed);
    let mut open_after_path: Option<PathBuf> = None;
    let start = Instant::now();

    let _ = evt_tx.send(FtpEvent::TransferProgress {
        job_id,
        is_upload: false,
        label: label.clone(),
        current_item: plan
            .files
            .first()
            .map(|f| f.display_name.clone())
            .unwrap_or_default(),
        completed_items,
        total_items,
        completed_bytes: 0,
        total_bytes,
        bytes_per_sec: 0.0,
    });
    post_wake();

    for (idx, item) in plan.files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if let Some(parent) = item.local_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                completed_items += 1;
                errors.push(format!("{}: {e}", item.display_name));
                continue;
            }
        }
        let temp_path = make_temp_download_path(&item.local_path, job_id, idx);
        let mut last_emit = Instant::now();

        let res = download_remote_file_to_path(&loc, &item.remote_path, &temp_path, &cancel, || {
            if last_emit.elapsed() >= Duration::from_millis(100) {
                last_emit = Instant::now();
                let in_flight = std::fs::metadata(&temp_path).map(|m| m.len()).unwrap_or(0);
                let live_completed = completed_bytes.saturating_add(in_flight);
                let live_total = total_bytes.max(live_completed);
                let elapsed = start.elapsed().as_secs_f64().max(0.05);
                let _ = evt_tx.send(FtpEvent::TransferProgress {
                    job_id,
                    is_upload: false,
                    label: label.clone(),
                    current_item: item.display_name.clone(),
                    completed_items,
                    total_items,
                    completed_bytes: live_completed,
                    total_bytes: live_total,
                    bytes_per_sec: live_completed as f64 / elapsed,
                });
                post_wake();
            }
        });

        match res {
            Ok(true) => {
                let _ = std::fs::remove_file(&temp_path);
                cancelled = true;
                break;
            }
            Ok(false) => {
                if open_first && item.local_path.exists() {
                    let _ = std::fs::remove_file(&item.local_path);
                }
                if let Err(e) = std::fs::rename(&temp_path, &item.local_path) {
                    let _ = std::fs::remove_file(&temp_path);
                    completed_items += 1;
                    errors.push(format!("{}: {e}", item.display_name));
                } else {
                    let actual_size = std::fs::metadata(&item.local_path)
                        .map(|m| m.len())
                        .unwrap_or(item.size);
                    if item.size == 0 {
                        total_bytes = total_bytes.saturating_add(actual_size);
                    }
                    completed_bytes = completed_bytes.saturating_add(actual_size);
                    total_bytes = total_bytes.max(completed_bytes);
                    completed_items += 1;
                    succeeded += 1;
                    if open_first && open_after_path.is_none() {
                        open_after_path = Some(item.local_path.clone());
                    }
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&temp_path);
                completed_items += 1;
                errors.push(format!("{}: {e}", item.display_name));
            }
        }

        let elapsed = start.elapsed().as_secs_f64().max(0.05);
        let _ = evt_tx.send(FtpEvent::TransferProgress {
            job_id,
            is_upload: false,
            label: label.clone(),
            current_item: item.display_name.clone(),
            completed_items,
            total_items,
            completed_bytes,
            total_bytes,
            bytes_per_sec: completed_bytes as f64 / elapsed,
        });
        post_wake();
    }

    let _ = evt_tx.send(FtpEvent::TransferFinished {
        job_id,
        pane_id,
        is_upload: false,
        succeeded,
        errors,
        cancelled,
        open_after: if cancelled { None } else { open_after_path },
    });
    post_wake();
}

fn make_temp_download_path(target: &Path, job_id: u64, idx: usize) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut candidate = parent.join(format!(".velum_part_{job_id}_{idx}.tmp"));
    if candidate.exists() {
        let mut n = 1usize;
        loop {
            let next = parent.join(format!(".velum_part_{job_id}_{idx}_{n}.tmp"));
            if !next.exists() {
                candidate = next;
                break;
            }
            n += 1;
        }
    }
    candidate
}

fn is_safe_remote_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\r', '\n', '\0'])
}

fn is_safe_windows_filename(name: &str) -> bool {
    if name.contains([':', '*', '?', '"', '<', '>', '|']) || name.ends_with([' ', '.']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn percent_decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let decoded = ((h << 4) | l) as u8;
                if !matches!(decoded, 0 | b'\r' | b'\n') {
                    out.push(decoded);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_url_path_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn encode_url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for seg in path.split('/') {
        if !seg.is_empty() {
            out.push('/');
            out.push_str(&encode_url_path_segment(seg));
        }
    }
    if out.is_empty() {
        "/".to_string()
    } else {
        out
    }
}

fn escape_curl_config_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn quote_sftp_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' | '\0' => {}
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn find_sftp_exe() -> PathBuf {
    for var in ["SystemRoot", "WINDIR"] {
        if let Some(root) = std::env::var_os(var) {
            let candidate = PathBuf::from(root)
                .join("System32")
                .join("OpenSSH")
                .join("sftp.exe");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let fallback = PathBuf::from(r"C:\Windows\System32\OpenSSH\sftp.exe");
    if fallback.is_file() {
        fallback
    } else {
        PathBuf::from("sftp.exe")
    }
}

fn sftp_target(loc: &FtpLocation) -> String {
    if loc.username.is_empty() {
        loc.host.clone()
    } else {
        format!("{}@{}", loc.username, loc.host)
    }
}

fn spawn_sftp_process(loc: &FtpLocation, capture_stdout: bool) -> Result<Child, String> {
    let mut cmd = Command::new(find_sftp_exe());
    cmd.arg("-b")
        .arg("-")
        .arg("-P")
        .arg(loc.port.to_string())
        .arg("-o")
        .arg("ConnectTimeout=15");
    if loc.password.is_empty() {
        cmd.arg("-o").arg("BatchMode=yes");
        cmd.env_remove("VELUM_ASKPASS_SECRET");
    } else {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate Velum executable for SSH_ASKPASS: {e}"))?;
        cmd.arg("-o")
            .arg("BatchMode=no")
            .arg("-o")
            .arg("NumberOfPasswordPrompts=1")
            .env("SSH_ASKPASS", exe)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "velum:0")
            .env("VELUM_ASKPASS_SECRET", &loc.password);
    }
    cmd.arg(sftp_target(loc))
        .stdin(Stdio::piped())
        .stdout(if capture_stdout { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped())
        .creation_flags_no_window();
    cmd.spawn().map_err(|e| format!("Failed to launch sftp.exe: {e}"))
}

fn run_sftp_batch(loc: &FtpLocation, batch_script: &str) -> Result<std::process::Output, String> {
    let mut child = spawn_sftp_process(loc, true)?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = batch_script.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        });
    }
    child
        .wait_with_output()
        .map_err(|e| format!("SFTP wait error: {e}"))
}

fn run_sftp_batch_cancellable(
    loc: &FtpLocation,
    batch_script: &str,
    cancel: &AtomicBool,
    on_tick: impl FnMut(),
) -> Result<(ExitStatus, Vec<u8>, bool), String> {
    let mut child = spawn_sftp_process(loc, false)?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = batch_script.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        });
    }
    wait_child_cancellable(child, cancel, on_tick).map_err(|e| format!("SFTP execution error: {e}"))
}

fn is_sftp_auth_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("no more authentication methods")
}

fn first_sftp_err(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("SFTP request failed")
        .to_string()
}

fn build_curl_command(loc: &FtpLocation, args: &[String], capture_stdout: bool) -> Command {
    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-sS",
        "--fail",
        "--connect-timeout",
        "15",
        "--speed-limit",
        "1",
        "--speed-time",
        "30",
        "--config",
        "-",
    ]);
    if loc.scheme == FtpScheme::Ftps {
        cmd.arg("--ssl-reqd");
    }
    for a in args {
        cmd.arg(a);
    }
    cmd.stdin(Stdio::piped())
        .stdout(if capture_stdout { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped())
        .creation_flags_no_window();
    cmd
}

fn write_curl_credentials(child: &mut Child, loc: &FtpLocation) -> std::io::Result<()> {
    if let Some(mut stdin) = child.stdin.take() {
        let user_line = if !loc.username.is_empty() {
            format!(
                "user = \"{}:{}\"\n",
                escape_curl_config_value(&loc.username),
                escape_curl_config_value(&loc.password)
            )
        } else {
            "user = \"anonymous:velum@local\"\n".to_string()
        };
        if stdin.write_all(user_line.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "Failed to write credentials to curl",
            ));
        }
    }
    Ok(())
}

fn run_curl(loc: &FtpLocation, args: &[String]) -> std::io::Result<std::process::Output> {
    let mut cmd = build_curl_command(loc, args, true);
    let mut child = cmd.spawn()?;
    write_curl_credentials(&mut child, loc)?;
    child.wait_with_output()
}

fn run_curl_cancellable(
    loc: &FtpLocation,
    args: &[String],
    cancel: &AtomicBool,
    on_tick: impl FnMut(),
) -> Result<(ExitStatus, Vec<u8>, bool), String> {
    let mut cmd = build_curl_command(loc, args, false);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    write_curl_credentials(&mut child, loc).map_err(|e| e.to_string())?;
    wait_child_cancellable(child, cancel, on_tick).map_err(|e| e.to_string())
}

fn wait_child_cancellable(
    mut child: Child,
    cancel: &AtomicBool,
    mut on_tick: impl FnMut(),
) -> std::io::Result<(ExitStatus, Vec<u8>, bool)> {
    let stderr_handle = child.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        })
    });

    let mut cancelled = false;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            cancelled = true;
            break child.wait()?;
        }
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                on_tick();
                thread::sleep(Duration::from_millis(40));
            }
        }
    };

    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status, stderr, cancelled))
}

fn download_remote_file_to_path(
    loc: &FtpLocation,
    remote_path: &str,
    local_target: &Path,
    cancel: &AtomicBool,
    on_tick: impl FnMut(),
) -> Result<bool, String> {
    match loc.scheme {
        FtpScheme::Sftp => {
            let script = format!(
                "get {} {}\n",
                quote_sftp_arg(remote_path),
                quote_sftp_arg(&local_target.to_string_lossy())
            );
            let (status, stderr, cancelled) =
                run_sftp_batch_cancellable(loc, &script, cancel, on_tick)?;
            if cancelled {
                return Ok(true);
            }
            if status.success() {
                Ok(false)
            } else {
                Err(first_sftp_err(&stderr))
            }
        }
        FtpScheme::Ftp | FtpScheme::Ftps => {
            let url = format!(
                "{}://{}:{}{}",
                loc.curl_scheme(),
                loc.host,
                loc.port,
                encode_url_path(remote_path)
            );
            let args = vec![
                "-o".to_string(),
                local_target.to_string_lossy().into_owned(),
                url,
            ];
            let (status, stderr, cancelled) = run_curl_cancellable(loc, &args, cancel, on_tick)?;
            if cancelled {
                return Ok(true);
            }
            if status.success() {
                Ok(false)
            } else {
                Err(first_err(&stderr))
            }
        }
    }
}

fn upload_single_file(
    loc: &FtpLocation,
    local_path: &Path,
    remote_path: &str,
    cancel: &AtomicBool,
    on_tick: impl FnMut(),
) -> Result<bool, String> {
    match loc.scheme {
        FtpScheme::Sftp => {
            let script = format!(
                "put {} {}\n",
                quote_sftp_arg(&local_path.to_string_lossy()),
                quote_sftp_arg(remote_path)
            );
            let (status, stderr, cancelled) =
                run_sftp_batch_cancellable(loc, &script, cancel, on_tick)?;
            if cancelled {
                return Ok(true);
            }
            if status.success() {
                Ok(false)
            } else {
                Err(first_sftp_err(&stderr))
            }
        }
        FtpScheme::Ftp | FtpScheme::Ftps => {
            let url = format!(
                "{}://{}:{}{}",
                loc.curl_scheme(),
                loc.host,
                loc.port,
                encode_url_path(remote_path)
            );
            let args = vec![
                "-T".to_string(),
                local_path.to_string_lossy().into_owned(),
                url,
            ];
            let (status, stderr, cancelled) = run_curl_cancellable(loc, &args, cancel, on_tick)?;
            if cancelled {
                return Ok(true);
            }
            if status.success() {
                Ok(false)
            } else {
                Err(first_err(&stderr))
            }
        }
    }
}

enum FtpErr {
    Auth(String),
    Msg(String),
}

fn list_remote_dir(loc: &FtpLocation) -> Result<Vec<FileEntry>, FtpErr> {
    match loc.scheme {
        FtpScheme::Sftp => list_sftp_dir(loc),
        FtpScheme::Ftp | FtpScheme::Ftps => list_ftp_dir(loc),
    }
}

fn list_sftp_dir(loc: &FtpLocation) -> Result<Vec<FileEntry>, FtpErr> {
    let remote_dir = loc.normalized_dir();
    let script = format!("ls -la {}\n", quote_sftp_arg(&remote_dir));
    let out = run_sftp_batch(loc, &script).map_err(FtpErr::Msg)?;
    if !out.status.success() {
        let stderr_text = String::from_utf8_lossy(&out.stderr);
        let msg = first_sftp_err(&out.stderr);
        if is_sftp_auth_error(&stderr_text) {
            return Err(FtpErr::Auth(msg));
        }
        return Err(FtpErr::Msg(msg));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(parse_ftp_list_output(&text, &remote_dir))
}

fn list_ftp_dir(loc: &FtpLocation) -> Result<Vec<FileEntry>, FtpErr> {
    let dir_url = format!(
        "{}://{}:{}{}",
        loc.curl_scheme(),
        loc.host,
        loc.port,
        {
            let enc = encode_url_path(&loc.normalized_dir());
            if enc.ends_with('/') { enc } else { format!("{enc}/") }
        }
    );
    let out = run_curl(loc, &[dir_url]).map_err(|e| FtpErr::Msg(e.to_string()))?;
    if !out.status.success() {
        if out.status.code() == Some(67) {
            return Err(FtpErr::Auth("Login required for FTP server".into()));
        }
        return Err(FtpErr::Msg(first_err(&out.stderr)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(parse_ftp_list_output(&text, &loc.normalized_dir()))
}

fn create_remote_dir(loc: &FtpLocation, remote_target: &str, name: &str) -> (bool, String) {
    match loc.scheme {
        FtpScheme::Sftp => {
            let script = format!("mkdir {}\n", quote_sftp_arg(remote_target));
            match run_sftp_batch(loc, &script) {
                Ok(o) if o.status.success() => (true, format!("Created folder {name}")),
                Ok(o) => (false, first_sftp_err(&o.stderr)),
                Err(e) => (false, e),
            }
        }
        FtpScheme::Ftp | FtpScheme::Ftps => run_quote(
            loc,
            &[format!("MKD {remote_target}")],
            &format!("Created folder {name}"),
        ),
    }
}

fn rename_remote_entry(
    loc: &FtpLocation,
    old_p: &str,
    new_p: &str,
    new_name: &str,
) -> (bool, String) {
    match loc.scheme {
        FtpScheme::Sftp => {
            let script = format!("rename {} {}\n", quote_sftp_arg(old_p), quote_sftp_arg(new_p));
            match run_sftp_batch(loc, &script) {
                Ok(o) if o.status.success() => (true, format!("Renamed to {new_name}")),
                Ok(o) => (false, first_sftp_err(&o.stderr)),
                Err(e) => (false, e),
            }
        }
        FtpScheme::Ftp | FtpScheme::Ftps => run_quote(
            loc,
            &[format!("RNFR {old_p}"), format!("RNTO {new_p}")],
            &format!("Renamed to {new_name}"),
        ),
    }
}

struct DeletePlan {
    files: Vec<String>,
    dirs: Vec<String>,
}

fn collect_remote_delete_plan(
    base_loc: &FtpLocation,
    remote_dir: &str,
    depth: usize,
    visited: &mut HashSet<String>,
    plan: &mut DeletePlan,
) -> Result<(), String> {
    if depth >= 64 {
        return Err("Max folder depth exceeded".to_string());
    }
    if !visited.insert(remote_dir.to_string()) {
        return Ok(());
    }
    let dir_loc = base_loc.with_remote_path(remote_dir.to_string());
    let entries = match list_remote_dir(&dir_loc) {
        Ok(list) => list,
        Err(FtpErr::Auth(msg)) | Err(FtpErr::Msg(msg)) => return Err(msg),
    };
    for entry in entries {
        if !is_safe_remote_name(&entry.name) {
            continue;
        }
        let child_path = join_remote_path(remote_dir, &entry.name);
        if entry.is_dir && !entry.is_reparse {
            collect_remote_delete_plan(base_loc, &child_path, depth + 1, visited, plan)?;
        } else {
            plan.files.push(child_path);
        }
    }
    plan.dirs.push(remote_dir.to_string());
    Ok(())
}

fn delete_remote_entry(
    loc: &FtpLocation,
    target: &str,
    name: &str,
    is_dir: bool,
) -> (bool, String) {
    if !is_dir {
        return match loc.scheme {
            FtpScheme::Sftp => {
                let script = format!("rm {}\n", quote_sftp_arg(target));
                match run_sftp_batch(loc, &script) {
                    Ok(o) if o.status.success() => (true, format!("Deleted {name}")),
                    Ok(o) => (false, first_sftp_err(&o.stderr)),
                    Err(e) => (false, e),
                }
            }
            FtpScheme::Ftp | FtpScheme::Ftps => {
                run_quote(loc, &[format!("DELE {target}")], &format!("Deleted {name}"))
            }
        };
    }

    let mut plan = DeletePlan {
        files: Vec::new(),
        dirs: Vec::new(),
    };
    let mut visited = HashSet::new();
    if collect_remote_delete_plan(loc, target, 0, &mut visited, &mut plan).is_err() {
        plan.files.clear();
        plan.dirs.clear();
        plan.dirs.push(target.to_string());
    }

    match loc.scheme {
        FtpScheme::Sftp => {
            let mut cmds = Vec::with_capacity(plan.files.len() + plan.dirs.len());
            for f in &plan.files {
                cmds.push(format!("rm {}\n", quote_sftp_arg(f)));
            }
            for d in &plan.dirs {
                cmds.push(format!("rmdir {}\n", quote_sftp_arg(d)));
            }
            for chunk in cmds.chunks(200) {
                let script: String = chunk.concat();
                match run_sftp_batch(loc, &script) {
                    Ok(o) if o.status.success() => {}
                    Ok(o) => return (false, first_sftp_err(&o.stderr)),
                    Err(e) => return (false, e),
                }
            }
            (true, format!("Deleted {name}"))
        }
        FtpScheme::Ftp | FtpScheme::Ftps => {
            let mut cmds = Vec::with_capacity(plan.files.len() + plan.dirs.len());
            for f in &plan.files {
                cmds.push(format!("DELE {f}"));
            }
            for d in &plan.dirs {
                cmds.push(format!("RMD {d}"));
            }
            for chunk in cmds.chunks(40) {
                let (ok, msg) = run_quote(loc, chunk, &format!("Deleted {name}"));
                if !ok {
                    return (false, msg);
                }
            }
            (true, format!("Deleted {name}"))
        }
    }
}

fn run_quote(loc: &FtpLocation, cmds: &[String], ok_msg: &str) -> (bool, String) {
    let mut args = Vec::with_capacity(cmds.len() * 2 + 2);
    for q in cmds {
        args.push("-Q".to_string());
        args.push(q.clone());
    }
    args.push("--nobody".to_string());
    args.push(loc.root_url());
    match run_curl(loc, &args) {
        Ok(o) if o.status.success() => (true, ok_msg.to_string()),
        Ok(o) => (false, first_err(&o.stderr)),
        Err(e) => (false, e.to_string()),
    }
}

fn run_quote_cancellable(
    loc: &FtpLocation,
    cmds: &[String],
    cancel: &AtomicBool,
) -> Result<(bool, String, bool), String> {
    let mut args = Vec::with_capacity(cmds.len() * 2 + 2);
    for q in cmds {
        args.push("-Q".to_string());
        args.push(q.clone());
    }
    args.push("--nobody".to_string());
    args.push(loc.root_url());
    let (status, stderr, cancelled) = run_curl_cancellable(loc, &args, cancel, || {})?;
    if cancelled {
        Ok((false, "Cancelled".to_string(), true))
    } else if status.success() {
        Ok((true, String::new(), false))
    } else {
        Ok((false, first_err(&stderr), false))
    }
}

fn first_err(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("FTP request failed")
        .to_string()
}

pub fn parse_ftp_list_output(output: &str, remote_dir: &str) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if let Some(entry) =
            parse_unix_ftp_line(line, remote_dir).or_else(|| parse_dos_ftp_line(line, remote_dir))
        {
            if !is_safe_remote_name(&entry.name) {
                continue;
            }
            entries.push(entry);
        }
    }
    entries
}

fn parse_unix_ftp_line(line: &str, remote_dir: &str) -> Option<FileEntry> {
    let first = line.as_bytes().first().copied()?;
    if !matches!(first, b'd' | b'-' | b'l') {
        return None;
    }
    let mut parts = Vec::with_capacity(9);
    let mut rest = line.trim_start();
    for _ in 0..8 {
        let ws = rest.find(char::is_whitespace)?;
        parts.push(&rest[..ws]);
        rest = rest[ws..].trim_start();
    }
    if rest.is_empty() || parts[0].len() < 10 {
        return None;
    }
    let is_symlink = first == b'l';
    let (name_raw, link_target_dir) = if is_symlink {
        let mut it = rest.splitn(2, " -> ");
        let n = it.next().unwrap_or(rest).trim();
        let t = it.next().unwrap_or("").trim();
        let t_dir = t.ends_with('/')
            || (!t.is_empty() && !t.rsplit(['/', '\\']).next().unwrap_or("").contains('.'));
        (n, t_dir)
    } else {
        (rest.trim(), false)
    };
    if name_raw.is_empty() {
        return None;
    }
    let is_dir = first == b'd' || (is_symlink && link_target_dir);
    let size: u64 = if is_dir {
        0
    } else {
        parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0)
    };
    let modified_label = format!(
        "{} {} {}",
        parts.get(5).copied().unwrap_or(""),
        parts.get(6).copied().unwrap_or(""),
        parts.get(7).copied().unwrap_or("")
    )
    .trim()
    .to_string();
    Some(build_ftp_entry(
        name_raw,
        remote_dir,
        is_dir,
        is_symlink,
        size,
        modified_label,
    ))
}

fn parse_dos_ftp_line(line: &str, remote_dir: &str) -> Option<FileEntry> {
    let trimmed = line.trim_start();
    let date_end = trimmed.find(char::is_whitespace)?;
    let date_tok = &trimmed[..date_end];
    if !date_tok.contains('-') && !date_tok.contains('/') {
        return None;
    }
    let after_date = trimmed[date_end..].trim_start();
    let time_end = after_date.find(char::is_whitespace)?;
    let time_tok = &after_date[..time_end];
    let after_time = after_date[time_end..].trim_start();
    let type_or_size_end = after_time.find(char::is_whitespace)?;
    let tos = &after_time[..type_or_size_end];
    let name = after_time[type_or_size_end..].trim();
    if name.is_empty() {
        return None;
    }
    let is_dir = tos.eq_ignore_ascii_case("<DIR>");
    let size: u64 = if is_dir { 0 } else { tos.parse().ok()? };
    Some(build_ftp_entry(
        name,
        remote_dir,
        is_dir,
        false,
        size,
        format!("{date_tok} {time_tok}"),
    ))
}

fn build_ftp_entry(
    name: &str,
    remote_dir: &str,
    is_dir: bool,
    is_reparse: bool,
    size: u64,
    modified_label: String,
) -> FileEntry {
    let ext = if is_dir {
        String::new()
    } else {
        Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let kind = if is_dir {
        FileKind::Folder
    } else {
        classify_extension(name)
    };
    let rel_path = join_remote_path(remote_dir, name);
    FileEntry {
        name: name.to_string(),
        path: PathBuf::from(&rel_path),
        display_rel: rel_path,
        is_dir,
        is_hidden: name.starts_with('.'),
        is_reparse,
        size,
        modified_unix: 0,
        modified_label,
        size_label: if is_dir { String::new() } else { format_size(size) },
        kind,
        ext,
        tag: None,
        cloud_state: crate::fs::CloudSyncState::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ftp_ftps_and_sftp_urls() {
        let a = parse_ftp_url("ftp://ftp.example.com").unwrap();
        assert_eq!(a.scheme, FtpScheme::Ftp);
        assert_eq!(a.host, "ftp.example.com");
        assert_eq!(a.port, 21);
        assert_eq!(a.remote_path, "/");
        assert_eq!(a.base_url(), "ftp://ftp.example.com");

        let b = parse_ftp_url("ftps://alice:secret@files.example.org:2121/pub/releases/").unwrap();
        assert_eq!(b.scheme, FtpScheme::Ftps);
        assert_eq!(b.username, "alice");
        assert_eq!(b.password, "secret");
        assert_eq!(b.host, "files.example.org");
        assert_eq!(b.port, 2121);
        assert_eq!(b.remote_path, "/pub/releases");
        assert_eq!(b.base_url(), "ftps://files.example.org:2121");

        let c = parse_ftp_url("ftps://secure.host.com").unwrap();
        assert_eq!(c.port, 990);

        let d = parse_ftp_url("sftp://deploy@prod.internal/srv/www/").unwrap();
        assert_eq!(d.scheme, FtpScheme::Sftp);
        assert_eq!(d.username, "deploy");
        assert_eq!(d.password, "");
        assert_eq!(d.host, "prod.internal");
        assert_eq!(d.port, 22);
        assert_eq!(d.remote_path, "/srv/www");
        assert_eq!(d.base_url(), "sftp://prod.internal");
        assert_eq!(d.display_url(), "sftp://prod.internal:22/srv/www");

        let e = parse_ftp_url("SFTP://user:p%40ss@[::1]:2222/var/log").unwrap();
        assert_eq!(e.scheme, FtpScheme::Sftp);
        assert_eq!(e.username, "user");
        assert_eq!(e.password, "p@ss");
        assert_eq!(e.host, "[::1]");
        assert_eq!(e.port, 2222);
        assert_eq!(e.remote_path, "/var/log");
        assert_eq!(e.base_url(), "sftp://[::1]:2222");

        assert!(parse_ftp_url("https://example.com").is_none());
        assert!(parse_ftp_url("sftp://example.com:0/").is_none());
        assert!(parse_ftp_url("sftp://-badhost/").is_none());
    }

    #[test]
    fn normalizes_remote_paths_and_joins() {
        let loc = parse_ftp_url("sftp://host/a/b/").unwrap();
        assert_eq!(loc.normalized_dir(), "/a/b");
        assert_eq!(loc.entry_remote_path("file.txt"), "/a/b/file.txt");
        assert_eq!(loc.parent_remote().as_deref(), Some("/a"));

        assert_eq!(join_remote_path("/", "docs"), "/docs");
        assert_eq!(join_remote_path("  /sub/ ", "/child/"), "/sub/child");
        assert_eq!(join_remote_path("", ""), "/");
    }

    #[test]
    fn parses_unix_dos_and_sftp_listings() {
        let unix = "drwxr-xr-x 2 ftp ftp 0 Dec 21 10:00 docs\n-rw-r--r-- 1 ftp ftp 2048 Dec 21 10:05 readme.txt\n";
        let res = parse_ftp_list_output(unix, "/");
        assert_eq!(res.len(), 2);
        assert!(res[0].is_dir);
        assert_eq!(res[0].name, "docs");
        assert!(!res[1].is_dir);
        assert_eq!(res[1].size, 2048);

        let dos = "12-21-26  05:00PM       <DIR>          Assets\r\n12-21-26  05:01PM                4096 app.zip\r\n";
        let res2 = parse_ftp_list_output(dos, "/sub");
        assert_eq!(res2.len(), 2);
        assert!(res2[0].is_dir);
        assert_eq!(res2[0].name, "Assets");
        assert_eq!(res2[1].size, 4096);
        assert_eq!(res2[1].kind, FileKind::Archive);

        let sftp_out = concat!(
            "sftp> ls -la \"/home/deploy\"\n",
            "drwxr-xr-x    4 deploy   staff        4096 Jan 15 09:30 .\n",
            "drwxr-xr-x    3 root     root         4096 Jan  1  2026 ..\n",
            "drwxr-x---    2 deploy   staff        4096 Feb  2 14:20 project builds\n",
            "-rw-r--r--    1 deploy   staff       65536 Feb  3 11:05 release notes.pdf\n",
            "lrwxrwxrwx    1 deploy   staff          12 Feb  4 08:00 current -> /srv/release\n"
        );
        let res3 = parse_ftp_list_output(sftp_out, "/home/deploy");
        assert_eq!(res3.len(), 3);
        assert_eq!(res3[0].name, "project builds");
        assert!(res3[0].is_dir);
        assert!(!res3[0].is_reparse);
        assert_eq!(res3[0].display_rel, "/home/deploy/project builds");

        assert_eq!(res3[1].name, "release notes.pdf");
        assert!(!res3[1].is_dir);
        assert_eq!(res3[1].size, 65536);

        assert_eq!(res3[2].name, "current");
        assert!(res3[2].is_dir);
        assert!(res3[2].is_reparse);
    }

    #[test]
    fn collects_local_upload_items_recursively() {
        let root = std::env::temp_dir().join(format!(
            "velum_ftp_walk_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("bundle");
        let sub = folder.join("nested");
        let empty = folder.join("empty_dir");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&empty).unwrap();

        let top_file = root.join("top.txt");
        let nested_file = sub.join("data.bin");
        std::fs::write(&top_file, b"hello").unwrap();
        std::fs::write(&nested_file, b"1234567890").unwrap();

        let plan = collect_local_upload_items("/uploads", &[top_file.clone(), folder.clone()]);
        assert!(plan.errors.is_empty());
        assert_eq!(
            plan.dirs_to_create,
            vec![
                "/uploads/bundle".to_string(),
                "/uploads/bundle/empty_dir".to_string(),
                "/uploads/bundle/nested".to_string(),
            ]
        );
        assert_eq!(plan.total_bytes, 15);
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.files[0].remote_path, "/uploads/top.txt");
        assert_eq!(plan.files[0].display_name, "top.txt");
        assert_eq!(plan.files[0].size, 5);
        assert_eq!(plan.files[1].remote_path, "/uploads/bundle/nested/data.bin");
        assert_eq!(plan.files[1].display_name, "bundle/nested/data.bin");
        assert_eq!(plan.files[1].size, 10);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_unsafe_remote_names_and_handles_sftp_helpers() {
        assert!(is_safe_remote_name("report.pdf"));
        assert!(!is_safe_remote_name(".."));
        assert!(!is_safe_remote_name("a/b"));
        assert!(!is_safe_remote_name("a\nb"));
        assert!(!is_safe_remote_name(""));

        assert_eq!(quote_sftp_arg(r#"C:\My Files\a"b"#), r#""C:\\My Files\\a\"b""#);
        assert!(is_sftp_auth_error("user@host: Permission denied (publickey,password)."));
        assert!(is_sftp_auth_error("Authentication failed."));
        assert!(!is_sftp_auth_error("Host key verification failed."));
    }
}
