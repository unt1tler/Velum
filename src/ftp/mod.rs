use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::fs::ops::{self, CommandNoWindow};
use crate::fs::{FileEntry, FileKind, classify_extension, format_size};
use crate::platform::post_wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FtpScheme {
    Ftp,
    Ftps,
}

impl FtpScheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Ftp => 21,
            Self::Ftps => 990,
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

    pub fn entry_remote_path(&self, name: &str) -> String {
        let dir = self.normalized_dir();
        let clean = name.trim_start_matches('/');
        if dir == "/" {
            format!("/{clean}")
        } else {
            format!("{dir}/{clean}")
        }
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
        let mut out = vec![(format!("{}://{}", self.scheme.as_str(), self.authority()), "/".to_string())];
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

pub fn parse_ftp_url(raw: &str) -> Option<FtpLocation> {
    let trimmed = raw.trim();
    if trimmed.contains(['\r', '\n', '\0']) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("ftps://") {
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
    Upload {
        pane_id: usize,
        loc: FtpLocation,
        local_files: Vec<PathBuf>,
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
                        match list_ftp_dir(&loc) {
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
                        if !is_safe_remote_name(&remote_name) || !is_safe_windows_filename(&remote_name) {
                            let _ = evt_tx.send(FtpEvent::ActionFinished {
                                pane_id,
                                loc,
                                ok: false,
                                message: "Invalid remote file name".to_string(),
                                refresh: false,
                            });
                            post_wake();
                            continue;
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
                            continue;
                        }
                        let local_target = if open_after {
                            dest_dir.join(&remote_name)
                        } else {
                            let p = Path::new(&remote_name);
                            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(&remote_name);
                            let ext = p.extension().and_then(|s| s.to_str());
                            ops::unique_path_in_dir(&dest_dir, stem, ext)
                        };
                        let args = vec![
                            "-o".to_string(),
                            local_target.to_string_lossy().into_owned(),
                            loc.entry_url(&remote_name),
                        ];
                        match run_curl(&loc, &args) {
                            Ok(o) if o.status.success() => {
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
                            Ok(o) => {
                                let _ = std::fs::remove_file(&local_target);
                                let _ = evt_tx.send(FtpEvent::ActionFinished {
                                    pane_id,
                                    loc,
                                    ok: false,
                                    message: first_err(&o.stderr),
                                    refresh: false,
                                });
                            }
                            Err(e) => {
                                let _ = std::fs::remove_file(&local_target);
                                let _ = evt_tx.send(FtpEvent::ActionFinished {
                                    pane_id,
                                    loc,
                                    ok: false,
                                    message: e.to_string(),
                                    refresh: false,
                                });
                            }
                        }
                        post_wake();
                    }
                    FtpCommand::Upload { pane_id, loc, local_files } => {
                        let mut count = 0usize;
                        let mut skipped_dirs = 0usize;
                        let mut last_err = None;
                        for f in &local_files {
                            if f.is_dir() {
                                skipped_dirs += 1;
                                continue;
                            }
                            let Some(name) = f.file_name().and_then(|s| s.to_str()) else {
                                continue;
                            };
                            if !is_safe_remote_name(name) {
                                last_err = Some(format!("Invalid file name: {name}"));
                                continue;
                            }
                            let args = vec![
                                "-T".to_string(),
                                f.to_string_lossy().into_owned(),
                                loc.entry_url(name),
                            ];
                            match run_curl(&loc, &args) {
                                Ok(o) if o.status.success() => count += 1,
                                Ok(o) => last_err = Some(first_err(&o.stderr)),
                                Err(e) => last_err = Some(e.to_string()),
                            }
                        }
                        let (ok, msg) = if let Some(err) = last_err {
                            if count > 0 {
                                (true, format!("Uploaded {count} file(s); error: {err}"))
                            } else {
                                (false, err)
                            }
                        } else if count == 0 && skipped_dirs > 0 {
                            (false, "Folder upload is not supported over FTP".to_string())
                        } else if skipped_dirs > 0 {
                            (true, format!("Uploaded {count} file(s); skipped {skipped_dirs} folder(s)"))
                        } else {
                            (true, format!("Uploaded {count} file(s)"))
                        };
                        let _ = evt_tx.send(FtpEvent::ActionFinished {
                            pane_id,
                            loc,
                            ok,
                            message: msg,
                            refresh: count > 0,
                        });
                        post_wake();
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
                        let (ok, msg) = run_quote(&loc, &[format!("MKD {remote_target}")], &format!("Created folder {name}"));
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
                        let (ok, msg) = run_quote(
                            &loc,
                            &[format!("RNFR {old_p}"), format!("RNTO {new_p}")],
                            &format!("Renamed to {new_name}"),
                        );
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
                        let verb = if is_dir { "RMD" } else { "DELE" };
                        let (ok, msg) = run_quote(&loc, &[format!("{verb} {target}")], &format!("Deleted {name}"));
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

fn run_curl(loc: &FtpLocation, args: &[String]) -> std::io::Result<std::process::Output> {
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags_no_window();
    let mut child = cmd.spawn()?;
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
    child.wait_with_output()
}

enum FtpErr {
    Auth(String),
    Msg(String),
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
        if let Some(entry) = parse_unix_ftp_line(line, remote_dir).or_else(|| parse_dos_ftp_line(line, remote_dir)) {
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
    if rest.is_empty() {
        return None;
    }
    let (name_raw, link_target_dir) = if first == b'l' {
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
    let is_dir = first == b'd' || (first == b'l' && link_target_dir);
    let size: u64 = if is_dir { 0 } else { parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0) };
    let modified_label = format!("{} {} {}", parts.get(5).copied().unwrap_or(""), parts.get(6).copied().unwrap_or(""), parts.get(7).copied().unwrap_or("")).trim().to_string();
    Some(build_ftp_entry(name_raw, remote_dir, is_dir, size, modified_label))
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
    Some(build_ftp_entry(name, remote_dir, is_dir, size, format!("{date_tok} {time_tok}")))
}

fn build_ftp_entry(name: &str, remote_dir: &str, is_dir: bool, size: u64, modified_label: String) -> FileEntry {
    let ext = if is_dir {
        String::new()
    } else {
        Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let kind = if is_dir { FileKind::Folder } else { classify_extension(name) };
    let rel_path = if remote_dir == "/" {
        format!("/{name}")
    } else {
        format!("{remote_dir}/{name}")
    };
    FileEntry {
        name: name.to_string(),
        path: PathBuf::from(&rel_path),
        display_rel: rel_path,
        is_dir,
        is_hidden: name.starts_with('.'),
        is_reparse: false,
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
    fn parses_ftp_and_ftps_urls() {
        let a = parse_ftp_url("ftp://ftp.example.com").unwrap();
        assert_eq!(a.scheme, FtpScheme::Ftp);
        assert_eq!(a.host, "ftp.example.com");
        assert_eq!(a.port, 21);
        assert_eq!(a.remote_path, "/");

        let b = parse_ftp_url("ftps://alice:secret@files.example.org:2121/pub/releases/").unwrap();
        assert_eq!(b.scheme, FtpScheme::Ftps);
        assert_eq!(b.username, "alice");
        assert_eq!(b.password, "secret");
        assert_eq!(b.host, "files.example.org");
        assert_eq!(b.port, 2121);
        assert_eq!(b.remote_path, "/pub/releases");

        let c = parse_ftp_url("ftps://secure.host.com").unwrap();
        assert_eq!(c.port, 990);
        assert!(parse_ftp_url("https://example.com").is_none());
    }

    #[test]
    fn parses_unix_and_dos_ftp_listings() {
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
    }

    #[test]
    fn rejects_unsafe_remote_names() {
        assert!(is_safe_remote_name("report.pdf"));
        assert!(!is_safe_remote_name(".."));
        assert!(!is_safe_remote_name("a/b"));
        assert!(!is_safe_remote_name("a\nb"));
        assert!(!is_safe_remote_name(""));
    }
}
