use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{FileKind, FileTag, classify_ext_lower, format_relative_time_with_day, format_size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeOp {
    Gt,
    Lt,
    Ge,
    Le,
}

#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    pub text: String,
    pub exts: Vec<String>,
    pub kinds: Vec<FileKind>,
    pub size_filter: Option<(SizeOp, u64)>,
    pub modified_within_secs: Option<u64>,
    pub scope_dir: Option<PathBuf>,
    pub tag_filter: Option<FileTag>,
    pub contains: Option<String>,
}

impl SearchQuery {
    pub fn has_filters(&self) -> bool {
        !self.exts.is_empty()
            || !self.kinds.is_empty()
            || self.size_filter.is_some()
            || self.modified_within_secs.is_some()
            || self.scope_dir.is_some()
            || self.tag_filter.is_some()
            || self.contains.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && !self.has_filters()
    }
}

pub fn parse_query(raw: &str) -> SearchQuery {
    let mut q = SearchQuery::default();
    let mut text_parts = Vec::new();

    for token in split_tokens(raw) {
        let low = token.to_ascii_lowercase();
        if let Some(rest) = low
            .strip_prefix("ext:")
            .map(|_| &token[4..])
            .or_else(|| low.strip_prefix("type:").map(|_| &token[5..]))
        {
            for item in rest.trim_matches('"').split(',').filter(|s| !s.is_empty()) {
                let clean = item.trim().trim_start_matches('.').to_ascii_lowercase();
                if matches!(clean.as_str(), "folder" | "folders" | "dir" | "directory") {
                    if !q.kinds.contains(&FileKind::Folder) {
                        q.kinds.push(FileKind::Folder);
                    }
                } else if low.starts_with("type:") {
                    if let Some(kind) = FileKind::from_query_token(&clean) {
                        if !q.kinds.contains(&kind) {
                            q.kinds.push(kind);
                        }
                    } else {
                        q.exts.push(clean);
                    }
                } else {
                    q.exts.push(clean);
                }
            }
        } else if low.starts_with("kind:") {
            let rest = &token[5..];
            for k in rest.trim_matches('"').split(',').filter(|s| !s.is_empty()) {
                if let Some(kind) = FileKind::from_query_token(k) {
                    if !q.kinds.contains(&kind) {
                        q.kinds.push(kind);
                    }
                }
            }
        } else if low.starts_with("size:") {
            if let Some(parsed) = parse_size_expr(token[5..].trim_matches('"')) {
                q.size_filter = Some(parsed);
            }
        } else if let Some(rest) = low
            .strip_prefix("modified:")
            .map(|_| &token[9..])
            .or_else(|| low.strip_prefix("datemodified:").map(|_| &token[13..]))
        {
            if let Some(secs) = parse_duration_secs(rest.trim_matches('"')) {
                q.modified_within_secs = Some(secs);
            }
        } else if low.starts_with("in:") {
            let trimmed = token[3..].trim_matches('"');
            if !trimmed.is_empty() {
                let expanded = if let Some(sub) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
                    dirs_home().join(sub)
                } else if trimmed == "~" {
                    dirs_home()
                } else {
                    PathBuf::from(trimmed)
                };
                q.scope_dir = Some(expanded);
            }
        } else if low.starts_with("tag:") {
            if let Some(t) = FileTag::from_name(token[4..].trim_matches('"')) {
                q.tag_filter = Some(t);
            }
        } else if low.starts_with("contains:") {
            let needle = token[9..].trim_matches('"').to_string();
            if !needle.is_empty() {
                q.contains = Some(needle);
            }
        } else if low.starts_with("filename:") {
            let cleaned = token[9..].trim_matches('"');
            if !cleaned.is_empty() {
                text_parts.push(cleaned.to_string());
            }
        } else {
            let cleaned = token.trim_matches('"');
            if !cleaned.is_empty() {
                text_parts.push(cleaned.to_string());
            }
        }
    }

    q.text = text_parts.join(" ");
    q
}

fn dirs_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("SystemDrive")
                .map(|d| PathBuf::from(format!("{}\\", d.to_string_lossy().trim_end_matches(['\\', '/']))))
        })
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn split_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_size_expr(expr: &str) -> Option<(SizeOp, u64)> {
    let (op, num_str) = if let Some(s) = expr.strip_prefix(">=") {
        (SizeOp::Ge, s)
    } else if let Some(s) = expr.strip_prefix("<=") {
        (SizeOp::Le, s)
    } else if let Some(s) = expr.strip_prefix('>') {
        (SizeOp::Gt, s)
    } else if let Some(s) = expr.strip_prefix('<') {
        (SizeOp::Lt, s)
    } else {
        (SizeOp::Ge, expr)
    };

    let lower = num_str.trim().to_ascii_lowercase();
    let (digits, mult) = if let Some(d) = lower.strip_suffix("gb") {
        (d, 1024 * 1024 * 1024u64)
    } else if let Some(d) = lower.strip_suffix("mb") {
        (d, 1024 * 1024u64)
    } else if let Some(d) = lower.strip_suffix("kb") {
        (d, 1024u64)
    } else if let Some(d) = lower.strip_suffix('b') {
        (d, 1u64)
    } else {
        (lower.as_str(), 1u64)
    };

    let val: f64 = digits.trim().parse().ok()?;
    Some((op, (val * mult as f64) as u64))
}

fn parse_duration_secs(expr: &str) -> Option<u64> {
    let lower = expr.trim().to_ascii_lowercase();
    match lower.as_str() {
        "today" => return Some(86_400),
        "yesterday" => return Some(2 * 86_400),
        "thisweek" | "week" | "lastweek" => return Some(7 * 86_400),
        "thismonth" | "month" | "lastmonth" => return Some(31 * 86_400),
        "thisyear" | "year" => return Some(365 * 86_400),
        _ => {}
    }
    let (digits, mult) = if let Some(d) = lower.strip_suffix('d') {
        (d, 86_400u64)
    } else if let Some(d) = lower.strip_suffix('h') {
        (d, 3_600u64)
    } else if let Some(d) = lower.strip_suffix('w') {
        (d, 7 * 86_400u64)
    } else if let Some(d) = lower.strip_suffix('m') {
        (d, 30 * 86_400u64)
    } else {
        (lower.as_str(), 86_400u64)
    };
    let n: u64 = digits.trim().parse().ok()?;
    Some(n.saturating_mul(mult))
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn matches_filters(
    _name: &str,
    ext: &str,
    is_dir: bool,
    size: u64,
    modified_unix: u64,
    tag: Option<FileTag>,
    q: &SearchQuery,
    now_secs: u64,
) -> bool {
    if !q.exts.is_empty() {
        if is_dir {
            return false;
        }
        if !q.exts.iter().any(|x| x == ext) {
            return false;
        }
    }

    if !q.kinds.is_empty() {
        let kind = if is_dir {
            FileKind::Folder
        } else {
            classify_ext_lower(ext)
        };
        if !q.kinds.contains(&kind) {
            return false;
        }
    }

    if let Some((op, target)) = q.size_filter {
        if is_dir {
            return false;
        }
        let ok = match op {
            SizeOp::Gt => size > target,
            SizeOp::Lt => size < target,
            SizeOp::Ge => size >= target,
            SizeOp::Le => size <= target,
        };
        if !ok {
            return false;
        }
    }

    if let Some(window) = q.modified_within_secs {
        if now_secs.saturating_sub(modified_unix) > window {
            return false;
        }
    }

    if let Some(req_tag) = q.tag_filter {
        if tag != Some(req_tag) {
            return false;
        }
    }

    true
}

fn find_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if hay.len() < needle_lower.len() {
        return false;
    }
    let first = needle_lower[0];
    let limit = hay.len() - needle_lower.len();
    let mut i = 0;
    while i <= limit {
        if hay[i].to_ascii_lowercase() == first {
            let mut matched = true;
            for j in 1..needle_lower.len() {
                if hay[i + j].to_ascii_lowercase() != needle_lower[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
        i += 1;
    }
    false
}

pub fn contains_text_in_file(path: &Path, file_size: u64, needle_lower: &[u8]) -> bool {
    use std::io::Read;
    if file_size > 4 * 1024 * 1024 || needle_lower.is_empty() {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64 * 1024];
    let overlap = needle_lower.len().saturating_sub(1).min(4096);
    let mut carry = Vec::with_capacity(overlap);
    let mut combined = Vec::with_capacity(overlap + buf.len());
    let mut first_chunk = true;
    loop {
        let Ok(n) = file.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        let chunk = &buf[..n];
        if first_chunk {
            first_chunk = false;
            if chunk.iter().take(512).any(|&b| b == 0) {
                return false;
            }
        }
        if carry.is_empty() {
            if find_ascii_ci(chunk, needle_lower) {
                return true;
            }
        } else {
            combined.clear();
            combined.extend_from_slice(&carry);
            combined.extend_from_slice(chunk);
            if find_ascii_ci(&combined, needle_lower) {
                return true;
            }
        }
        if overlap > 0 {
            carry.clear();
            let start = n.saturating_sub(overlap);
            carry.extend_from_slice(&chunk[start..]);
        }
    }
}

fn should_skip_search_dir(name: &str, multi_root: bool) -> bool {
    if name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case("node_modules")
    {
        return true;
    }
    if multi_root {
        return name.eq_ignore_ascii_case("$recycle.bin")
            || name.eq_ignore_ascii_case("system volume information")
            || name.eq_ignore_ascii_case("winsxs")
            || name.eq_ignore_ascii_case("$windows.~bt")
            || name.eq_ignore_ascii_case("$windows.~ws")
            || name.eq_ignore_ascii_case("recovery")
            || name.eq_ignore_ascii_case("installer")
            || name.eq_ignore_ascii_case("servicing")
            || name.eq_ignore_ascii_case("softwaredistribution")
            || name.eq_ignore_ascii_case("assembly")
            || name.eq_ignore_ascii_case("cache")
            || name.eq_ignore_ascii_case("cachestorage")
            || name.eq_ignore_ascii_case("code cache")
            || name.eq_ignore_ascii_case("gpucache")
            || name.eq_ignore_ascii_case("dawncache")
            || name.eq_ignore_ascii_case("grshadercache")
            || name.eq_ignore_ascii_case("crashdumps")
            || name.eq_ignore_ascii_case(".cargo")
            || name.eq_ignore_ascii_case(".rustup")
            || name.eq_ignore_ascii_case(".gradle")
            || name.eq_ignore_ascii_case(".m2")
            || name.eq_ignore_ascii_case(".nuget")
            || name.eq_ignore_ascii_case(".bun")
            || name.eq_ignore_ascii_case(".gemini")
            || name.eq_ignore_ascii_case(".codex")
            || name.eq_ignore_ascii_case(".duskbot")
            || name.eq_ignore_ascii_case(".eigent")
            || name.eq_ignore_ascii_case(".cache")
            || name.eq_ignore_ascii_case("npm-cache")
            || name.eq_ignore_ascii_case("pnpm-cache")
            || name.eq_ignore_ascii_case("mozilla-build");
    }
    false
}

fn should_skip_target_inner(parent_dir: &str, name: &str) -> bool {
    let is_skip = name.eq_ignore_ascii_case("deps")
        || name.eq_ignore_ascii_case("incremental")
        || name.eq_ignore_ascii_case(".fingerprint")
        || name.eq_ignore_ascii_case("build")
        || name.eq_ignore_ascii_case("examples")
        || name.eq_ignore_ascii_case("tmp");
    if !is_skip {
        return false;
    }
    parent_dir
        .split(['\\', '/'])
        .any(|seg| seg.eq_ignore_ascii_case("target"))
}

pub(crate) fn recv_debounced<T>(
    rx: &crossbeam_channel::Receiver<T>,
    delay: std::time::Duration,
) -> Option<T> {
    let mut latest = rx.recv().ok()?;
    let mut deadline = std::time::Instant::now() + delay;
    loop {
        while let Ok(newer) = rx.try_recv() {
            latest = newer;
            deadline = std::time::Instant::now() + delay;
        }
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        match rx.recv_timeout(rem) {
            Ok(newer) => {
                latest = newer;
                deadline = std::time::Instant::now() + delay;
            }
            Err(_) => break,
        }
    }
    while let Ok(newer) = rx.try_recv() {
        latest = newer;
    }
    Some(latest)
}

#[inline]
fn find_subslice_bytes(hay: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    if nlen == 1 {
        return hay.contains(&needle[0]);
    }
    let first = needle[0];
    let last_idx = nlen - 1;
    let last = needle[last_idx];
    let limit = hay.len() - nlen;
    let mut i = 0usize;
    while i <= limit {
        if hay[i] == first && hay[i + last_idx] == last {
            if nlen == 2 || hay[i + 1..i + last_idx] == needle[1..last_idx] {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn contains_u16_ascii_ci(hay: &[u16], needle_lower_ascii: &[u8]) -> bool {
    let nlen = needle_lower_ascii.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    let first = needle_lower_ascii[0];
    let last_idx = nlen - 1;
    let last = needle_lower_ascii[last_idx];
    let limit = hay.len() - nlen;
    let mut i = 0usize;
    while i <= limit {
        let c0 = hay[i];
        let cl = hay[i + last_idx];
        if c0 < 128
            && (c0 as u8).to_ascii_lowercase() == first
            && cl < 128
            && (cl as u8).to_ascii_lowercase() == last
        {
            let mut ok = true;
            for j in 1..last_idx {
                let cj = hay[i + j];
                if cj >= 128 || (cj as u8).to_ascii_lowercase() != needle_lower_ascii[j] {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn wildcard_match_bytes_ci(hay_lower: &[u8], pat_lower: &[u8]) -> bool {
    let (mut hi, mut pi) = (0usize, 0usize);
    let (mut star_p, mut match_h) = (None::<usize>, 0usize);
    while hi < hay_lower.len() {
        if pi < pat_lower.len() && (pat_lower[pi] == b'?' || pat_lower[pi] == hay_lower[hi]) {
            hi += 1;
            pi += 1;
        } else if pi < pat_lower.len() && pat_lower[pi] == b'*' {
            star_p = Some(pi);
            match_h = hi;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            match_h += 1;
            hi = match_h;
        } else {
            return false;
        }
    }
    while pi < pat_lower.len() && pat_lower[pi] == b'*' {
        pi += 1;
    }
    pi == pat_lower.len()
}

pub fn tokenize_text(text: &str) -> Vec<String> {
    text.trim()
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

pub fn matches_name_tokens(name_lower: &str, tokens: &[String]) -> bool {
    let bytes = name_lower.as_bytes();
    tokens.iter().all(|t| {
        if t.contains('*') || t.contains('?') {
            wildcard_match_bytes_ci(bytes, t.as_bytes())
        } else {
            name_lower.contains(t.as_str())
        }
    })
}

pub fn is_pc_search_roots(roots: &[PathBuf]) -> bool {
    roots.len() > 1 || (!roots.is_empty() && roots.iter().all(|r| r.parent().is_none()))
}

pub fn merge_search_results(
    seeded: &[super::FileEntry],
    walked: &[super::FileEntry],
    max_results: usize,
) -> Vec<super::FileEntry> {
    let mut out = Vec::with_capacity((seeded.len() + walked.len()).min(max_results));
    let mut seen = std::collections::HashSet::with_capacity(seeded.len() + walked.len());
    for e in seeded {
        if out.len() >= max_results {
            break;
        }
        let key = e.path.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            out.push(e.clone());
        }
    }
    for e in walked {
        if out.len() >= max_results {
            break;
        }
        let key = e.path.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            out.push(e.clone());
        }
    }
    out
}

struct WalkItem {
    dir: String,
    root_idx: usize,
    recurse: bool,
    max_depth: u16,
}

struct WalkQueue {
    tiers: [std::collections::VecDeque<WalkItem>; 3],
    active: usize,
    waiting: usize,
    visited_dirs: usize,
    stopped: bool,
}

struct SeedSpec {
    tiers: [Vec<WalkItem>; 3],
}

fn build_seed_spec(roots: &[PathBuf], multi_root: bool, include_system_deep: bool) -> SeedSpec {
    let mut t0 = Vec::new();
    let mut t1 = Vec::new();
    let mut t2 = Vec::new();

    if !multi_root {
        for (ri, r) in roots.iter().enumerate() {
            if r.is_dir() {
                t0.push(WalkItem {
                    dir: r.to_string_lossy().into_owned(),
                    root_idx: ri,
                    recurse: true,
                    max_depth: 128,
                });
            }
        }
        return SeedSpec { tiers: [t0, t1, t2] };
    }

    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    for (ri, r) in roots.iter().enumerate() {
        if !r.is_dir() {
            continue;
        }
        t0.push(WalkItem {
            dir: r.to_string_lossy().into_owned(),
            root_idx: ri,
            recurse: false,
            max_depth: 0,
        });

        let is_profile_drive = profile.as_ref().map(|p| p.starts_with(r)).unwrap_or(false);
        if is_profile_drive {
            if let Some(ref prof) = profile {
                if prof.is_dir() {
                    if let Ok(rd) = std::fs::read_dir(prof) {
                        for entry in rd.flatten() {
                            let Ok(ft) = entry.file_type() else {
                                continue;
                            };
                            if !ft.is_dir() || ft.is_symlink() {
                                continue;
                            }
                            let p = entry.path();
                            let name = entry.file_name().to_string_lossy().to_string();
                            if should_skip_search_dir(&name, true) {
                                continue;
                            }
                            let s = p.to_string_lossy().into_owned();
                            if name.eq_ignore_ascii_case("AppData") {
                                let local_progs = p.join("Local").join("Programs");
                                if local_progs.is_dir() {
                                    t1.push(WalkItem {
                                        dir: local_progs.to_string_lossy().into_owned(),
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 6,
                                    });
                                }
                                let roaming = p.join("Roaming");
                                if roaming.is_dir() && include_system_deep {
                                    t2.push(WalkItem {
                                        dir: roaming.to_string_lossy().into_owned(),
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 5,
                                    });
                                }
                            } else if name.starts_with('.') {
                                if include_system_deep {
                                    t2.push(WalkItem {
                                        dir: s,
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 6,
                                    });
                                }
                            } else {
                                t0.push(WalkItem {
                                    dir: s,
                                    root_idx: ri,
                                    recurse: true,
                                    max_depth: 48,
                                });
                            }
                        }
                    }
                }
            }
        }

        if let Ok(rd) = std::fs::read_dir(r) {
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if should_skip_search_dir(&name, true) {
                    continue;
                }
                let s = p.to_string_lossy().into_owned();
                if is_profile_drive && name.eq_ignore_ascii_case("Users") {
                    continue;
                }
                if name.eq_ignore_ascii_case("Program Files") || name.eq_ignore_ascii_case("Program Files (x86)") {
                    t1.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: if include_system_deep { 10 } else { 3 },
                    });
                } else if name.eq_ignore_ascii_case("Windows") {
                    if include_system_deep {
                        t2.push(WalkItem {
                            dir: s,
                            root_idx: ri,
                            recurse: true,
                            max_depth: 4,
                        });
                    }
                } else if name.eq_ignore_ascii_case("ProgramData") {
                    if include_system_deep {
                        t2.push(WalkItem {
                            dir: s,
                            root_idx: ri,
                            recurse: true,
                            max_depth: 5,
                        });
                    }
                } else if !is_profile_drive {
                    t0.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: 32,
                    });
                } else {
                    t1.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: 32,
                    });
                }
            }
        }
    }

    SeedSpec { tiers: [t0, t1, t2] }
}

fn pop_work_batch(
    lock: &parking_lot::Mutex<WalkQueue>,
    cv: &parking_lot::Condvar,
    out: &mut Vec<WalkItem>,
    max_dirs: usize,
) -> bool {
    let mut g = lock.lock();
    loop {
        if g.stopped || g.visited_dirs >= max_dirs {
            g.stopped = true;
            cv.notify_all();
            return false;
        }
        let mut popped = false;
        for tier in 0..3 {
            while out.len() < 4 {
                if let Some(item) = g.tiers[tier].pop_front() {
                    out.push(item);
                    popped = true;
                } else {
                    break;
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        if popped {
            g.active += 1;
            g.visited_dirs += out.len();
            return true;
        }
        if g.active == 0 {
            g.stopped = true;
            if g.waiting > 0 {
                cv.notify_all();
            }
            return false;
        }
        g.waiting += 1;
        cv.wait(&mut g);
        g.waiting = g.waiting.saturating_sub(1);
    }
}

fn finish_work_batch(
    lock: &parking_lot::Mutex<WalkQueue>,
    cv: &parking_lot::Condvar,
    new_dirs: &mut [Vec<WalkItem>; 3],
    stop_now: bool,
) {
    let mut g = lock.lock();
    g.active = g.active.saturating_sub(1);
    let mut added = 0usize;
    if stop_now {
        g.stopped = true;
    } else if !g.stopped {
        for tier in 0..3 {
            added += new_dirs[tier].len();
            for item in new_dirs[tier].drain(..) {
                g.tiers[tier].push_back(item);
            }
        }
    } else {
        for t in new_dirs.iter_mut() {
            t.clear();
        }
    }
    if g.stopped || g.active == 0 {
        if g.waiting > 0 {
            cv.notify_all();
        }
    } else if g.waiting > 0 && added > 0 {
        if added > 1 {
            cv.notify_all();
        } else {
            cv.notify_one();
        }
    }
}

#[derive(Clone, Copy)]
struct IndexEntry {
    dir_idx: u32,
    name_off: u32,
    name_len: u16,
    ext_len: u16,
    size: u64,
    modified_unix: u64,
    attrs: u32,
}

struct IndexShard {
    dirs: Vec<String>,
    names: Vec<u8>,
    lower_names: Vec<u8>,
    items: Vec<IndexEntry>,
}

impl IndexShard {
    fn new() -> Self {
        Self {
            dirs: Vec::with_capacity(512),
            names: Vec::with_capacity(64 * 1024),
            lower_names: Vec::with_capacity(64 * 1024),
            items: Vec::with_capacity(4096),
        }
    }
}

pub struct PcSearchIndex {
    dirs: Vec<String>,
    dirs_lower: Vec<String>,
    names: Vec<u8>,
    lower_names: Vec<u8>,
    items: Vec<IndexEntry>,
    pub complete: bool,
    pub built_at: std::time::Instant,
}

impl PcSearchIndex {
    pub fn build(roots: &[PathBuf], deep: bool, cancel: &std::sync::atomic::AtomicBool) -> Option<Self> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
            FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
        };
        use windows::core::PCWSTR;

        let seed = build_seed_spec(roots, true, deep);
        let [t0, t1, t2] = seed.tiers;
        let q = WalkQueue {
            tiers: [t0.into(), t1.into(), t2.into()],
            active: 0,
            waiting: 0,
            visited_dirs: 0,
            stopped: false,
        };
        if q.tiers.iter().all(|t| t.is_empty()) {
            return None;
        }

        let max_dirs = if deep { 140_000 } else { 40_000 };
        let lock = parking_lot::Mutex::new(q);
        let cv = parking_lot::Condvar::new();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 10);

        let mut shards = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                handles.push(scope.spawn(|| {
                    let mut shard = IndexShard::new();
                    let mut batch = Vec::with_capacity(4);
                    let mut new_dirs: [Vec<WalkItem>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                    let mut pat_buf = String::with_capacity(260);
                    let mut wide_buf = Vec::<u16>::with_capacity(260);
                    let mut name_buf = String::with_capacity(128);

                    while pop_work_batch(&lock, &cv, &mut batch, max_dirs) {
                        let mut cancelled = cancel.load(Ordering::Relaxed);
                        if !cancelled {
                            for item in batch.drain(..) {
                                let dir_idx = shard.dirs.len() as u32;
                                shard.dirs.push(item.dir.clone());

                                pat_buf.clear();
                                pat_buf.push_str(&item.dir);
                                if !pat_buf.ends_with('\\') && !pat_buf.ends_with('/') {
                                    pat_buf.push('\\');
                                }
                                pat_buf.push('*');
                                wide_buf.clear();
                                wide_buf.extend(OsStr::new(&pat_buf).encode_wide());
                                wide_buf.push(0);

                                unsafe {
                                    let mut data = WIN32_FIND_DATAW::default();
                                    let Ok(handle) = FindFirstFileExW(
                                        PCWSTR(wide_buf.as_ptr()),
                                        FindExInfoBasic,
                                        &mut data as *mut _ as *mut _,
                                        FindExSearchNameMatch,
                                        None,
                                        FIND_FIRST_EX_LARGE_FETCH,
                                    ) else {
                                        continue;
                                    };
                                    if handle == INVALID_HANDLE_VALUE {
                                        continue;
                                    }

                                    loop {
                                        if cancel.load(Ordering::Relaxed) {
                                            cancelled = true;
                                            break;
                                        }
                                        let end = data
                                            .cFileName
                                            .iter()
                                            .position(|&c| c == 0)
                                            .unwrap_or(data.cFileName.len());
                                        let name_u16 = &data.cFileName[..end];
                                        let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                                            || (name_u16.len() == 2
                                                && name_u16[0] == b'.' as u16
                                                && name_u16[1] == b'.' as u16);
                                        if !is_dot {
                                            let attrs = data.dwFileAttributes;
                                            let is_hidden = (attrs
                                                & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0))
                                                != 0;
                                            if !is_hidden {
                                                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                                                let is_reparse =
                                                    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                                                name_buf.clear();
                                                for ch in std::char::decode_utf16(name_u16.iter().copied()) {
                                                    name_buf.push(ch.unwrap_or('\u{FFFD}'));
                                                }
                                                let nb = name_buf.as_bytes();
                                                if nb.len() <= u16::MAX as usize
                                                    && shard.names.len() + nb.len() <= u32::MAX as usize
                                                {
                                                    let name_off = shard.names.len() as u32;
                                                    let name_len = nb.len() as u16;
                                                    shard.names.extend_from_slice(nb);
                                                    for &b in nb {
                                                        shard.lower_names.push(b.to_ascii_lowercase());
                                                    }
                                                    let ext_len = if is_dir {
                                                        0u16
                                                    } else if let Some(dot) = nb.iter().rposition(|&b| b == b'.') {
                                                        if dot > 0 && dot + 1 < nb.len() {
                                                            (nb.len() - dot - 1) as u16
                                                        } else {
                                                            0u16
                                                        }
                                                    } else {
                                                        0u16
                                                    };

                                                    let size = if is_dir {
                                                        0
                                                    } else {
                                                        ((data.nFileSizeHigh as u64) << 32)
                                                            | (data.nFileSizeLow as u64)
                                                    };
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);

                                                    shard.items.push(IndexEntry {
                                                        dir_idx,
                                                        name_off,
                                                        name_len,
                                                        ext_len,
                                                        size,
                                                        modified_unix,
                                                        attrs,
                                                    });

                                                    if is_dir
                                                        && item.recurse
                                                        && item.max_depth > 0
                                                        && !is_reparse
                                                        && !should_skip_search_dir(&name_buf, true)
                                                        && !should_skip_target_inner(&item.dir, &name_buf)
                                                    {
                                                        let mut next_dir = String::with_capacity(
                                                            item.dir.len() + 1 + name_buf.len(),
                                                        );
                                                        next_dir.push_str(&item.dir);
                                                        if !next_dir.ends_with('\\') && !next_dir.ends_with('/') {
                                                            next_dir.push('\\');
                                                        }
                                                        next_dir.push_str(&name_buf);
                                                        let tier = if item.root_idx == 0
                                                            && next_dir.len() > 260
                                                        {
                                                            2
                                                        } else {
                                                            1
                                                        };
                                                        new_dirs[tier].push(WalkItem {
                                                            dir: next_dir,
                                                            root_idx: item.root_idx,
                                                            recurse: true,
                                                            max_depth: item.max_depth - 1,
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                        if FindNextFileW(handle, &mut data).is_err() {
                                            break;
                                        }
                                    }
                                    let _ = FindClose(handle);
                                }
                                if cancelled {
                                    break;
                                }
                            }
                        } else {
                            batch.clear();
                        }
                        finish_work_batch(&lock, &cv, &mut new_dirs, cancelled);
                    }
                    shard
                }));
            }
            handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
        });

        if cancel.load(Ordering::Relaxed) {
            return None;
        }

        let total_dirs: usize = shards.iter().map(|s| s.dirs.len()).sum();
        let total_items: usize = shards.iter().map(|s| s.items.len()).sum();
        let total_bytes: usize = shards.iter().map(|s| s.names.len()).sum();

        let mut dirs = Vec::with_capacity(total_dirs);
        let mut dirs_lower = Vec::with_capacity(total_dirs);
        let mut names = Vec::with_capacity(total_bytes);
        let mut lower_names = Vec::with_capacity(total_bytes);
        let mut items = Vec::with_capacity(total_items);

        for mut s in shards.drain(..) {
            let Ok(dir_base) = u32::try_from(dirs.len()) else {
                return None;
            };
            let Ok(name_base) = u32::try_from(names.len()) else {
                return None;
            };
            for d in s.dirs.drain(..) {
                dirs_lower.push(d.to_ascii_lowercase());
                dirs.push(d);
            }
            names.extend_from_slice(&s.names);
            s.names = Vec::new();
            lower_names.extend_from_slice(&s.lower_names);
            s.lower_names = Vec::new();
            for mut it in s.items.drain(..) {
                it.dir_idx = it.dir_idx.checked_add(dir_base)?;
                it.name_off = it.name_off.checked_add(name_base)?;
                items.push(it);
            }
        }
        drop(shards);

        Some(Self {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items,
            complete: deep,
            built_at: std::time::Instant::now(),
        })
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let mem = self.dirs.capacity() * std::mem::size_of::<String>() * 2
            + self.dirs.iter().map(|s| s.capacity() * 2).sum::<usize>()
            + self.names.capacity()
            + self.lower_names.capacity()
            + self.items.capacity() * std::mem::size_of::<IndexEntry>();
        (self.dirs.len(), self.items.len(), mem)
    }

    pub fn query(
        &self,
        roots: &[PathBuf],
        multi_root: bool,
        q: &SearchQuery,
        max_results: usize,
        gen_id: u64,
        current_gen: &AtomicU64,
    ) -> Vec<super::FileEntry> {
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };

        if max_results == 0 || !q.contains.is_none() {
            return Vec::new();
        }

        let scope_mask: Option<Vec<bool>> = if !roots.is_empty() && !roots.iter().all(|r| r.parent().is_none()) {
            let scopes: Vec<(String, String)> = roots
                .iter()
                .map(|r| {
                    let s = r
                        .to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .to_ascii_lowercase();
                    let slash = format!("{s}\\");
                    (s, slash)
                })
                .collect();
            Some(
                self.dirs_lower
                    .iter()
                    .map(|d| scopes.iter().any(|(s, slash)| d == s || d.starts_with(slash)))
                    .collect(),
            )
        } else {
            None
        };

        let text_tokens = tokenize_text(&q.text);
        let single_has_wild =
            text_tokens.len() == 1 && (text_tokens[0].contains('*') || text_tokens[0].contains('?'));
        let single_needle: Option<&[u8]> =
            if text_tokens.len() == 1 && !single_has_wild && text_tokens[0].is_ascii() {
                Some(text_tokens[0].as_bytes())
            } else {
                None
            };
        let single_glob: Option<&[u8]> =
            if single_has_wild && text_tokens[0].is_ascii() {
                Some(text_tokens[0].as_bytes())
            } else {
                None
            };

        let now = now_unix_secs();
        let (ny, nm, nd, _, _, _) = super::format_local_date_parts(now);
        let now_day = super::civil_days(ny as i32, nm as u32, nd as u32);
        let single_root = if !multi_root && roots.len() == 1 {
            Some(roots[0].as_path())
        } else {
            None
        };

        let mut exact_hits: Vec<usize> = Vec::new();
        let mut prefix_hits: Vec<usize> = Vec::new();
        let mut sub_hits: Vec<usize> = Vec::new();

        for (idx, it) in self.items.iter().enumerate() {
            if (idx & 1023) == 0 && current_gen.load(Ordering::Relaxed) != gen_id {
                break;
            }
            if let Some(ref mask) = scope_mask {
                if !mask[it.dir_idx as usize] {
                    continue;
                }
            }
            let off = it.name_off as usize;
            let len = it.name_len as usize;
            let lower_slice = &self.lower_names[off..off + len];

            let name_ok = if let Some(needle) = single_needle {
                find_subslice_bytes(lower_slice, needle)
            } else if let Some(glob) = single_glob {
                wildcard_match_bytes_ci(lower_slice, glob)
            } else if text_tokens.is_empty() {
                true
            } else {
                let lower_str = std::str::from_utf8(lower_slice).unwrap_or("");
                matches_name_tokens(lower_str, &text_tokens)
            };
            if !name_ok {
                continue;
            }

            let is_dir = (it.attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let ext_str = if !is_dir && it.ext_len > 0 {
                let es = off + len - it.ext_len as usize;
                std::str::from_utf8(&self.lower_names[es..off + len]).unwrap_or("")
            } else {
                ""
            };
            if !matches_filters("", ext_str, is_dir, it.size, it.modified_unix, None, q, now) {
                continue;
            }

            let bucket_rank = if let Some(needle) = single_needle {
                if lower_slice == needle {
                    0
                } else if lower_slice.starts_with(needle) {
                    1
                } else {
                    2
                }
            } else {
                2
            };
            match bucket_rank {
                0 => {
                    exact_hits.push(idx);
                    if exact_hits.len() >= max_results {
                        break;
                    }
                }
                1 => {
                    if exact_hits.len() + prefix_hits.len() < max_results {
                        prefix_hits.push(idx);
                    }
                }
                _ => {
                    if exact_hits.len() + prefix_hits.len() + sub_hits.len() < max_results {
                        sub_hits.push(idx);
                    }
                }
            }
        }

        let mut picked: Vec<usize> = Vec::with_capacity(max_results.min(
            exact_hits.len() + prefix_hits.len() + sub_hits.len(),
        ));
        picked.extend(exact_hits);
        for idx in prefix_hits {
            if picked.len() >= max_results {
                break;
            }
            picked.push(idx);
        }
        for idx in sub_hits {
            if picked.len() >= max_results {
                break;
            }
            picked.push(idx);
        }

        let mut results = Vec::with_capacity(picked.len());
        for idx in picked {
            let it = &self.items[idx];
            let off = it.name_off as usize;
            let len = it.name_len as usize;
            let is_dir = (it.attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let ext_str = if !is_dir && it.ext_len > 0 {
                let es = off + len - it.ext_len as usize;
                std::str::from_utf8(&self.lower_names[es..off + len]).unwrap_or("")
            } else {
                ""
            };
            let name = String::from_utf8_lossy(&self.names[off..off + len]).into_owned();
            let dir_str = &self.dirs[it.dir_idx as usize];
            let mut full_str = String::with_capacity(dir_str.len() + 1 + name.len());
            full_str.push_str(dir_str);
            if !full_str.ends_with('\\') && !full_str.ends_with('/') {
                full_str.push('\\');
            }
            full_str.push_str(&name);
            let full_path = PathBuf::from(&full_str);
            let display_rel = if let Some(r) = single_root {
                full_path
                    .strip_prefix(r)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or(full_str)
            } else {
                full_str
            };
            let is_reparse = (it.attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
            let kind = if is_dir {
                FileKind::Folder
            } else {
                classify_ext_lower(ext_str)
            };
            results.push(super::FileEntry {
                name,
                path: full_path,
                display_rel,
                is_dir,
                is_hidden: false,
                is_reparse,
                size: it.size,
                modified_unix: it.modified_unix,
                modified_label: format_relative_time_with_day(it.modified_unix, now, now_day),
                size_label: if is_dir { String::new() } else { format_size(it.size) },
                kind,
                ext: ext_str.to_string(),
                tag: None,
                cloud_state: super::CloudSyncState::from_attrs(it.attrs),
            });
        }

        results
    }
}

pub fn recursive_search_roots_scoped(
    roots: &[PathBuf],
    pc_scope: bool,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    mut on_batch: impl FnMut(&[super::FileEntry]),
) -> Vec<super::FileEntry> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
        FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    let valid_roots: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
    if valid_roots.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let multi_root = valid_roots.len() > 1;
    let use_pc_tiering = pc_scope || multi_root;
    let max_dirs = if use_pc_tiering { 65_000usize } else { 60_000usize };
    let seed = build_seed_spec(&valid_roots, use_pc_tiering, true);

    let now = now_unix_secs();
    let (ny, nm, nd, _, _, _) = super::format_local_date_parts(now);
    let now_day = super::civil_days(ny as i32, nm as u32, nd as u32);

    let text_tokens = tokenize_text(&q.text);
    let fast_needle: Option<Vec<u8>> = if text_tokens.len() == 1
        && !text_tokens[0].contains('*')
        && !text_tokens[0].contains('?')
        && text_tokens[0].is_ascii()
    {
        Some(text_tokens[0].as_bytes().to_vec())
    } else {
        None
    };
    let needle_lower = q.contains.as_ref().map(|s| s.to_ascii_lowercase().into_bytes());

    let [t0, t1, t2] = seed.tiers;
    let lock = parking_lot::Mutex::new(WalkQueue {
        tiers: [t0.into(), t1.into(), t2.into()],
        active: 0,
        waiting: 0,
        visited_dirs: 0,
        stopped: false,
    });
    let cv = parking_lot::Condvar::new();
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 12);
    let sent_count = AtomicUsize::new(0);
    let stop_flag = AtomicBool::new(false);
    let (tx, rx) = crossbeam_channel::bounded::<super::FileEntry>(512);

    let mut results = Vec::new();
    let mut last_emit = Instant::now();
    let mut last_emit_len = 0usize;

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let lock = &lock;
            let cv = &cv;
            let valid_roots = &valid_roots;
            let text_tokens = &text_tokens;
            let fast_needle = &fast_needle;
            let needle_lower = &needle_lower;
            let sent_count = &sent_count;
            let stop_flag = &stop_flag;
            scope.spawn(move || {
                let mut batch = Vec::with_capacity(4);
                let mut new_dirs: [Vec<WalkItem>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                let mut pat_buf = String::with_capacity(260);
                let mut wide_buf = Vec::<u16>::with_capacity(260);

                while pop_work_batch(lock, cv, &mut batch, max_dirs) {
                    let mut stop_now = stop_flag.load(Ordering::Relaxed)
                        || current_gen.load(Ordering::Relaxed) != gen_id
                        || sent_count.load(Ordering::Relaxed) >= max_results;

                    if !stop_now {
                        for item in batch.drain(..) {
                            pat_buf.clear();
                            pat_buf.push_str(&item.dir);
                            if !pat_buf.ends_with('\\') && !pat_buf.ends_with('/') {
                                pat_buf.push('\\');
                            }
                            pat_buf.push('*');
                            wide_buf.clear();
                            wide_buf.extend(OsStr::new(&pat_buf).encode_wide());
                            wide_buf.push(0);

                            unsafe {
                                let mut data = WIN32_FIND_DATAW::default();
                                let Ok(handle) = FindFirstFileExW(
                                    PCWSTR(wide_buf.as_ptr()),
                                    FindExInfoBasic,
                                    &mut data as *mut _ as *mut _,
                                    FindExSearchNameMatch,
                                    None,
                                    FIND_FIRST_EX_LARGE_FETCH,
                                ) else {
                                    continue;
                                };
                                if handle == INVALID_HANDLE_VALUE {
                                    continue;
                                }

                                loop {
                                    if stop_flag.load(Ordering::Relaxed)
                                        || current_gen.load(Ordering::Relaxed) != gen_id
                                        || sent_count.load(Ordering::Relaxed) >= max_results
                                    {
                                        stop_now = true;
                                        break;
                                    }
                                    let end = data
                                        .cFileName
                                        .iter()
                                        .position(|&c| c == 0)
                                        .unwrap_or(data.cFileName.len());
                                    let name_u16 = &data.cFileName[..end];
                                    let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                                        || (name_u16.len() == 2
                                            && name_u16[0] == b'.' as u16
                                            && name_u16[1] == b'.' as u16);
                                    if !is_dot {
                                        let attrs = data.dwFileAttributes;
                                        let is_hidden =
                                            (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0;
                                        if !is_hidden {
                                            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                                            let is_reparse =
                                                (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                                            if is_dir {
                                                let name = String::from_utf16_lossy(name_u16);
                                                if item.recurse
                                                    && item.max_depth > 0
                                                    && !is_reparse
                                                    && !should_skip_search_dir(&name, use_pc_tiering)
                                                    && !should_skip_target_inner(&item.dir, &name)
                                                {
                                                    let mut next_dir = String::with_capacity(
                                                        item.dir.len() + 1 + name.len(),
                                                    );
                                                    next_dir.push_str(&item.dir);
                                                    if !next_dir.ends_with('\\') && !next_dir.ends_with('/') {
                                                        next_dir.push('\\');
                                                    }
                                                    next_dir.push_str(&name);
                                                    new_dirs[0].push(WalkItem {
                                                        dir: next_dir,
                                                        root_idx: item.root_idx,
                                                        recurse: true,
                                                        max_depth: item.max_depth - 1,
                                                    });
                                                }
                                                let fast_ok = match fast_needle {
                                                    Some(fn_bytes) => contains_u16_ascii_ci(name_u16, fn_bytes),
                                                    None => true,
                                                };
                                                if fast_ok {
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);
                                                    if matches_filters(
                                                        &name,
                                                        "",
                                                        true,
                                                        0,
                                                        modified_unix,
                                                        None,
                                                        q,
                                                        now,
                                                    ) {
                                                        let pat_ok = if fast_needle.is_some()
                                                            || text_tokens.is_empty()
                                                        {
                                                            true
                                                        } else {
                                                            matches_name_tokens(
                                                                &name.to_ascii_lowercase(),
                                                                text_tokens,
                                                            )
                                                        };
                                                        if pat_ok && needle_lower.is_none() {
                                                            let full_path =
                                                                PathBuf::from(&item.dir).join(&name);
                                                            let display_rel = if multi_root {
                                                                full_path.to_string_lossy().to_string()
                                                            } else {
                                                                full_path
                                                                    .strip_prefix(&valid_roots[item.root_idx])
                                                                    .map(|p| p.to_string_lossy().to_string())
                                                                    .unwrap_or_else(|_| {
                                                                        full_path.to_string_lossy().to_string()
                                                                    })
                                                            };
                                                            let cloud_state =
                                                                super::CloudSyncState::from_attrs(attrs);
                                                            if sent_count.fetch_add(1, Ordering::Relaxed)
                                                                < max_results
                                                            {
                                                                if tx
                                                                    .send(super::FileEntry {
                                                                        name,
                                                                        path: full_path,
                                                                        display_rel,
                                                                        is_dir: true,
                                                                        is_hidden: false,
                                                                        is_reparse,
                                                                        size: 0,
                                                                        modified_unix,
                                                                        modified_label:
                                                                            format_relative_time_with_day(
                                                                                modified_unix,
                                                                                now,
                                                                                now_day,
                                                                            ),
                                                                        size_label: String::new(),
                                                                        kind: FileKind::Folder,
                                                                        ext: String::new(),
                                                                        tag: None,
                                                                        cloud_state,
                                                                    })
                                                                    .is_err()
                                                                {
                                                                    stop_now = true;
                                                                    break;
                                                                }
                                                            } else {
                                                                stop_now = true;
                                                                break;
                                                            }
                                                        }
                                                    }
                                                }
                                            } else {
                                                let fast_ok = match fast_needle {
                                                    Some(fn_bytes) => contains_u16_ascii_ci(name_u16, fn_bytes),
                                                    None => true,
                                                };
                                                if fast_ok {
                                                    let size = ((data.nFileSizeHigh as u64) << 32)
                                                        | (data.nFileSizeLow as u64);
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);
                                                    let name = String::from_utf16_lossy(name_u16);
                                                    let ext = Path::new(&name)
                                                        .extension()
                                                        .and_then(|e| e.to_str())
                                                        .map(|s| s.to_ascii_lowercase())
                                                        .unwrap_or_default();

                                                    if matches_filters(
                                                        &name,
                                                        &ext,
                                                        false,
                                                        size,
                                                        modified_unix,
                                                        None,
                                                        q,
                                                        now,
                                                    ) {
                                                        let pat_ok = if fast_needle.is_some()
                                                            || text_tokens.is_empty()
                                                        {
                                                            true
                                                        } else {
                                                            matches_name_tokens(
                                                                &name.to_ascii_lowercase(),
                                                                text_tokens,
                                                            )
                                                        };
                                                        if pat_ok {
                                                            let cloud_state =
                                                                super::CloudSyncState::from_attrs(attrs);
                                                            let full_path =
                                                                PathBuf::from(&item.dir).join(&name);
                                                            let content_ok = match needle_lower {
                                                                Some(needle) => {
                                                                    cloud_state
                                                                        != super::CloudSyncState::OnlineOnly
                                                                        && contains_text_in_file(
                                                                            &full_path,
                                                                            size,
                                                                            needle,
                                                                        )
                                                                }
                                                                None => true,
                                                            };
                                                            if content_ok {
                                                                let display_rel = if multi_root {
                                                                    full_path.to_string_lossy().to_string()
                                                                } else {
                                                                    full_path
                                                                        .strip_prefix(
                                                                            &valid_roots[item.root_idx],
                                                                        )
                                                                        .map(|p| {
                                                                            p.to_string_lossy().to_string()
                                                                        })
                                                                        .unwrap_or_else(|_| {
                                                                            full_path
                                                                                .to_string_lossy()
                                                                                .to_string()
                                                                        })
                                                                };
                                                                let kind = classify_ext_lower(&ext);
                                                                if sent_count.fetch_add(1, Ordering::Relaxed)
                                                                    < max_results
                                                                {
                                                                    if tx
                                                                        .send(super::FileEntry {
                                                                            name,
                                                                            path: full_path,
                                                                            display_rel,
                                                                            is_dir: false,
                                                                            is_hidden: false,
                                                                            is_reparse,
                                                                            size,
                                                                            modified_unix,
                                                                            modified_label:
                                                                                format_relative_time_with_day(
                                                                                    modified_unix,
                                                                                    now,
                                                                                    now_day,
                                                                                ),
                                                                            size_label: format_size(size),
                                                                            kind,
                                                                            ext,
                                                                            tag: None,
                                                                            cloud_state,
                                                                        })
                                                                        .is_err()
                                                                    {
                                                                        stop_now = true;
                                                                        break;
                                                                    }
                                                                } else {
                                                                    stop_now = true;
                                                                    break;
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if FindNextFileW(handle, &mut data).is_err() {
                                        break;
                                    }
                                }
                                let _ = FindClose(handle);
                            }
                            if stop_now {
                                break;
                            }
                        }
                    } else {
                        batch.clear();
                    }
                    finish_work_batch(lock, cv, &mut new_dirs, stop_now);
                }
            });
        }
        drop(tx);

        while let Ok(entry) = rx.recv() {
            if current_gen.load(Ordering::Relaxed) != gen_id {
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }
            results.push(entry);
            let new_count = results.len() - last_emit_len;
            if new_count >= 25 || last_emit.elapsed() >= Duration::from_millis(120) {
                on_batch(&results[last_emit_len..]);
                last_emit = Instant::now();
                last_emit_len = results.len();
            }
            if results.len() >= max_results {
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }
        }
        drop(rx);
    });

    results
}

pub fn recursive_search_roots(
    roots: &[PathBuf],
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    on_batch: impl FnMut(&[super::FileEntry]),
) -> Vec<super::FileEntry> {
    recursive_search_roots_scoped(roots, roots.len() > 1, q, gen_id, current_gen, max_results, on_batch)
}

pub fn recursive_search(
    root: &Path,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
) -> Vec<super::FileEntry> {
    recursive_search_roots(&[root.to_path_buf()], q, gen_id, current_gen, max_results, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_monodrive_syntax() {
        let q = parse_query("ext:rs,toml size:>10mb modified:7d kind:code tag:work main");
        assert_eq!(q.exts, vec!["rs", "toml"]);
        assert_eq!(q.size_filter, Some((SizeOp::Gt, 10 * 1024 * 1024)));
        assert_eq!(q.modified_within_secs, Some(7 * 86_400));
        assert_eq!(q.kinds, vec![FileKind::Code]);
        assert_eq!(q.tag_filter, Some(FileTag::Work));
        assert_eq!(q.text, "main");
    }

    #[test]
    fn parses_contains_and_scope() {
        let q = parse_query(r#"in:"C:\Projects\Velum" contains:"hello world" foo"#);
        assert_eq!(q.scope_dir, Some(PathBuf::from(r"C:\Projects\Velum")));
        assert_eq!(q.contains.as_deref(), Some("hello world"));
        assert_eq!(q.text, "foo");
    }

    #[test]
    fn search_roots_respects_scope_and_skips_os_dirs() {
        assert!(should_skip_search_dir(".git", false));
        assert!(!should_skip_search_dir("WinSxS", false));
        assert!(should_skip_search_dir("WinSxS", true));
        assert!(should_skip_search_dir("$Recycle.Bin", true));

        let base = std::env::temp_dir().join("velum_multi_search_test");
        let a = base.join("drive_a");
        let b = base.join("drive_b");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("needle_one.txt"), b"x").unwrap();
        std::fs::write(b.join("needle_two.txt"), b"y").unwrap();

        let q = parse_query("needle");
        let gen_id = AtomicU64::new(1);
        let folder_only = recursive_search_roots(&[a.clone()], &q, 1, &gen_id, 50, |_| {});
        assert_eq!(folder_only.len(), 1);
        assert_eq!(folder_only[0].name, "needle_one.txt");
        assert_eq!(folder_only[0].display_rel, "needle_one.txt");

        let both = recursive_search_roots(&[a.clone(), b.clone()], &q, 1, &gen_id, 50, |_| {});
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(|e| e.display_rel.contains('\\')));

        let proj = std::env::temp_dir().join("velum_target_search_test");
        let rel = proj.join("target").join("release");
        let deps = rel.join("deps");
        let _ = std::fs::remove_dir_all(&proj);
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(rel.join("deadstream.exe"), b"bin").unwrap();
        std::fs::write(deps.join("deadstream.rlib"), b"lib").unwrap();
        let tq = parse_query("deadstream");
        let target_hits = recursive_search_roots(&[proj.clone()], &tq, 1, &gen_id, 50, |_| {});
        let _ = std::fs::remove_dir_all(&proj);
        assert_eq!(target_hits.len(), 1);
        assert_eq!(target_hits[0].name, "deadstream.exe");
    }

    #[test]
    fn pc_search_index_queries_and_filters_scopes() {
        let base = std::env::temp_dir().join("velum_pc_index_test");
        let a = base.join("alpha");
        let b = base.join("beta");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("Report_Final.pdf"), b"pdf").unwrap();
        std::fs::write(b.join("Report_Draft.txt"), b"txt").unwrap();

        let items = vec![
            (0u32, "Report_Final.pdf", 3u64),
            (1u32, "Report_Draft.txt", 3u64),
        ];
        let mut names = Vec::new();
        let mut lower_names = Vec::new();
        let mut idx_items = Vec::new();
        for (dir_idx, name, size) in items {
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx,
                name_off: off,
                name_len: len,
                ext_len,
                size,
                modified_unix: now_unix_secs(),
                attrs: 0x20,
            });
        }
        let dirs = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        let dirs_lower = dirs.iter().map(|s| s.to_ascii_lowercase()).collect();
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q = parse_query("report");
        let all_hits = idx.query(&[a.clone(), b.clone()], true, &q, 50, 1, &gen_id);
        assert_eq!(all_hits.len(), 2);

        let scoped_hits = idx.query(&[a.clone()], false, &q, 50, 1, &gen_id);
        assert_eq!(scoped_hits.len(), 1);
        assert_eq!(scoped_hits[0].name, "Report_Final.pdf");

        let q_pdf = parse_query("ext:pdf report final");
        let pdf_hits = idx.query(&[a, b], true, &q_pdf, 50, 1, &gen_id);
        assert_eq!(pdf_hits.len(), 1);
        assert_eq!(pdf_hits[0].ext, "pdf");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn explorer_wildcards_filters_and_exact_ranking_work() {
        let q = parse_query("type:folder datemodified:today filename:dead*");
        assert_eq!(q.kinds, vec![FileKind::Folder]);
        assert_eq!(q.modified_within_secs, Some(86_400));
        assert_eq!(q.text, "dead*");

        let mut names = Vec::new();
        let mut lower_names = Vec::new();
        let mut idx_items = Vec::new();
        let now = now_unix_secs();
        let mut push_item = |name: &str| {
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx: 0,
                name_off: off,
                name_len: len,
                ext_len,
                size: 1024,
                modified_unix: now,
                attrs: 0x20,
            });
        };

        for i in 0..120 {
            push_item(&format!("my_deadstream_{i}.log"));
        }
        push_item("deadstream.exe.bak");
        push_item("deadstream.exe");

        let dirs = vec!["C:\\Projects\\DeadStream\\target\\release".to_string()];
        let dirs_lower = vec!["c:\\projects\\deadstream\\target\\release".to_string()];
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q_exact = parse_query("deadstream.exe");
        let hits = idx.query(&[], true, &q_exact, 2, 1, &gen_id);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "deadstream.exe");
        assert_eq!(hits[1].name, "deadstream.exe.bak");

        let q_wild = parse_query("dead*.exe");
        let wild_hits = idx.query(&[], true, &q_wild, 10, 1, &gen_id);
        assert_eq!(wild_hits.len(), 1);
        assert_eq!(wild_hits[0].name, "deadstream.exe");
        assert!(is_pc_search_roots(&[PathBuf::from("C:\\")]));
        assert!(!is_pc_search_roots(&[PathBuf::from("C:\\Users")]));

        let seeded = vec![hits[0].clone()];
        let merged = merge_search_results(&seeded, &[], 50);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "deadstream.exe");
    }

    #[test]
    fn benchmark_pc_index_query_speed() {
        let mut names = Vec::with_capacity(200_000 * 18);
        let mut lower_names = Vec::with_capacity(200_000 * 18);
        let mut idx_items = Vec::with_capacity(200_000);
        let now = now_unix_secs();
        for i in 0..200_000usize {
            let name = if i == 199_500 {
                "deadstream.exe".to_string()
            } else {
                format!("project_asset_module_{i:06}.dat")
            };
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx: (i % 100) as u32,
                name_off: off,
                name_len: len,
                ext_len,
                size: 4096,
                modified_unix: now,
                attrs: 0x20,
            });
        }
        let dirs: Vec<String> = (0..100).map(|i| format!("C:\\Bench\\Dir_{i}")).collect();
        let dirs_lower = dirs.iter().map(|s| s.to_ascii_lowercase()).collect();
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q = parse_query("deadstream.exe");
        let t0 = std::time::Instant::now();
        let hits = idx.query(&[], true, &q, 400, 1, &gen_id);
        let elapsed_us = t0.elapsed().as_micros();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "deadstream.exe");
        eprintln!("BENCH_200K_INDEX_QUERY_US={elapsed_us}");
    }
}
