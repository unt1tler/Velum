use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
        if let Some(rest) = token.strip_prefix("ext:") {
            for ext in rest.split(',').filter(|s| !s.is_empty()) {
                q.exts.push(ext.trim_start_matches('.').to_ascii_lowercase());
            }
        } else if let Some(rest) = token.strip_prefix("kind:") {
            for k in rest.split(',').filter(|s| !s.is_empty()) {
                if let Some(kind) = FileKind::from_query_token(k) {
                    q.kinds.push(kind);
                }
            }
        } else if let Some(rest) = token.strip_prefix("size:") {
            if let Some(parsed) = parse_size_expr(rest) {
                q.size_filter = Some(parsed);
            }
        } else if let Some(rest) = token.strip_prefix("modified:") {
            if let Some(secs) = parse_duration_secs(rest) {
                q.modified_within_secs = Some(secs);
            }
        } else if let Some(rest) = token.strip_prefix("in:") {
            let trimmed = rest.trim_matches('"');
            if !trimmed.is_empty() {
                let expanded = if let Some(sub) = trimmed.strip_prefix("~/") {
                    dirs_home().join(sub)
                } else if trimmed == "~" {
                    dirs_home()
                } else {
                    PathBuf::from(trimmed)
                };
                q.scope_dir = Some(expanded);
            }
        } else if let Some(rest) = token.strip_prefix("tag:") {
            if let Some(t) = FileTag::from_name(rest) {
                q.tag_filter = Some(t);
            }
        } else if let Some(rest) = token.strip_prefix("contains:") {
            let needle = rest.trim_matches('"').to_string();
            if !needle.is_empty() {
                q.contains = Some(needle);
            }
        } else {
            text_parts.push(token);
        }
    }

    q.text = text_parts.join(" ");
    q
}

fn dirs_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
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
            let mut combined = Vec::with_capacity(carry.len() + chunk.len());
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
        || name.eq_ignore_ascii_case("target")
    {
        return true;
    }
    if multi_root {
        return name.eq_ignore_ascii_case("$recycle.bin")
            || name.eq_ignore_ascii_case("system volume information")
            || name.eq_ignore_ascii_case("winsxs")
            || name.eq_ignore_ascii_case("$windows.~bt")
            || name.eq_ignore_ascii_case("recovery")
            || name.eq_ignore_ascii_case("installer");
    }
    false
}

fn contains_u16_ascii_ci(hay: &[u16], needle_lower_ascii: &[u8]) -> bool {
    let nlen = needle_lower_ascii.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    let first = needle_lower_ascii[0];
    let limit = hay.len() - nlen;
    let mut i = 0usize;
    while i <= limit {
        let c = hay[i];
        if c < 128 && (c as u8).to_ascii_lowercase() == first {
            let mut ok = true;
            for j in 1..nlen {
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

fn matches_all_tokens_ci(name_lower: &str, tokens: &[String]) -> bool {
    tokens.iter().all(|t| name_lower.contains(t.as_str()))
}

fn search_single_root(
    root: PathBuf,
    multi_root: bool,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    max_dirs: usize,
    now: u64,
    now_day: i64,
    mut emit: impl FnMut(super::FileEntry) -> bool,
) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
        FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    if !root.is_dir() {
        return;
    }

    let mut queue = std::collections::VecDeque::new();
    let mut deferred = Vec::new();
    if multi_root {
        queue.push_back((root.clone(), false));
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            if profile.starts_with(&root) && profile.is_dir() {
                queue.push_back((profile, true));
            }
        }
        if let Ok(rd) = std::fs::read_dir(&root) {
            for entry in rd.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if should_skip_search_dir(&name, true) {
                    continue;
                }
                if name.eq_ignore_ascii_case("Windows")
                    || name.eq_ignore_ascii_case("Program Files")
                    || name.eq_ignore_ascii_case("Program Files (x86)")
                    || name.eq_ignore_ascii_case("ProgramData")
                {
                    deferred.push((p, true));
                } else if name.eq_ignore_ascii_case("Users") {
                    continue;
                } else {
                    queue.push_back((p, true));
                }
            }
        }
        for item in deferred {
            queue.push_back(item);
        }
    } else {
        queue.push_back((root.clone(), true));
    }

    let text_trim = q.text.trim();
    let text_tokens: Vec<String> = text_trim
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let fast_needle: Option<Vec<u8>> = if text_tokens.len() == 1 && text_tokens[0].is_ascii() {
        Some(text_tokens[0].as_bytes().to_vec())
    } else {
        None
    };
    let needle_lower = q.contains.as_ref().map(|s| s.to_ascii_lowercase().into_bytes());
    let mut visited_dirs = 0usize;
    let mut emitted = 0usize;
    let mut pat_buf = String::with_capacity(260);
    let mut wide_buf = Vec::<u16>::with_capacity(260);

    while let Some((dir, recurse)) = queue.pop_front() {
        if current_gen.load(Ordering::Relaxed) != gen_id || emitted >= max_results {
            break;
        }
        visited_dirs += 1;
        if visited_dirs > max_dirs {
            break;
        }

        pat_buf.clear();
        pat_buf.push_str(&dir.to_string_lossy());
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
                if current_gen.load(Ordering::Relaxed) != gen_id {
                    let _ = FindClose(handle);
                    return;
                }
                let end = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
                let name_u16 = &data.cFileName[..end];
                let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                    || (name_u16.len() == 2 && name_u16[0] == b'.' as u16 && name_u16[1] == b'.' as u16);
                if !is_dot {
                    let attrs = data.dwFileAttributes;
                    let is_hidden = (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0;
                    if !is_hidden {
                        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                        let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                        if is_dir {
                            let name = String::from_utf16_lossy(name_u16);
                            if recurse && !is_reparse && !should_skip_search_dir(&name, multi_root) {
                                queue.push_back((dir.join(&name), true));
                            }
                            if let Some(ref fn_bytes) = fast_needle {
                                if !contains_u16_ascii_ci(name_u16, fn_bytes) {
                                    if FindNextFileW(handle, &mut data).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                            }
                            let modified_unix = super::filetime_to_unix(data.ftLastWriteTime);
                            if matches_filters(&name, "", true, 0, modified_unix, None, q, now) {
                                let pat_ok = if fast_needle.is_some() || text_tokens.is_empty() {
                                    true
                                } else {
                                    matches_all_tokens_ci(&name.to_ascii_lowercase(), &text_tokens)
                                };
                                if pat_ok && needle_lower.is_none() {
                                    let full_path = dir.join(&name);
                                    let display_rel = if multi_root {
                                        full_path.to_string_lossy().to_string()
                                    } else {
                                        full_path
                                            .strip_prefix(&root)
                                            .map(|p| p.to_string_lossy().to_string())
                                            .unwrap_or_else(|_| full_path.to_string_lossy().to_string())
                                    };
                                    let cloud_state = super::CloudSyncState::from_attrs(attrs);
                                    emitted += 1;
                                    if !emit(super::FileEntry {
                                        name,
                                        path: full_path,
                                        display_rel,
                                        is_dir: true,
                                        is_hidden: false,
                                        is_reparse,
                                        size: 0,
                                        modified_unix,
                                        modified_label: format_relative_time_with_day(modified_unix, now, now_day),
                                        size_label: String::new(),
                                        kind: FileKind::Folder,
                                        ext: String::new(),
                                        tag: None,
                                        cloud_state,
                                    }) || emitted >= max_results
                                    {
                                        let _ = FindClose(handle);
                                        return;
                                    }
                                }
                            }
                        } else {
                            if let Some(ref fn_bytes) = fast_needle {
                                if !contains_u16_ascii_ci(name_u16, fn_bytes) {
                                    if FindNextFileW(handle, &mut data).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                            }
                            let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                            let modified_unix = super::filetime_to_unix(data.ftLastWriteTime);
                            let name = String::from_utf16_lossy(name_u16);
                            let ext = Path::new(&name)
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_lowercase())
                                .unwrap_or_default();

                            if matches_filters(&name, &ext, false, size, modified_unix, None, q, now) {
                                let pat_ok = if fast_needle.is_some() || text_tokens.is_empty() {
                                    true
                                } else {
                                    matches_all_tokens_ci(&name.to_ascii_lowercase(), &text_tokens)
                                };
                                if pat_ok {
                                    let cloud_state = super::CloudSyncState::from_attrs(attrs);
                                    let full_path = dir.join(&name);
                                    let content_ok = match needle_lower {
                                        Some(ref needle) => {
                                            cloud_state != super::CloudSyncState::OnlineOnly
                                                && contains_text_in_file(&full_path, size, needle)
                                        }
                                        None => true,
                                    };
                                    if content_ok {
                                        let display_rel = if multi_root {
                                            full_path.to_string_lossy().to_string()
                                        } else {
                                            full_path
                                                .strip_prefix(&root)
                                                .map(|p| p.to_string_lossy().to_string())
                                                .unwrap_or_else(|_| full_path.to_string_lossy().to_string())
                                        };
                                        let kind = classify_ext_lower(&ext);
                                        emitted += 1;
                                        if !emit(super::FileEntry {
                                            name,
                                            path: full_path,
                                            display_rel,
                                            is_dir: false,
                                            is_hidden: false,
                                            is_reparse,
                                            size,
                                            modified_unix,
                                            modified_label: format_relative_time_with_day(modified_unix, now, now_day),
                                            size_label: format_size(size),
                                            kind,
                                            ext,
                                            tag: None,
                                            cloud_state,
                                        }) || emitted >= max_results
                                        {
                                            let _ = FindClose(handle);
                                            return;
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
    }
}

pub fn recursive_search_roots(
    roots: &[PathBuf],
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    mut on_batch: impl FnMut(&[super::FileEntry]),
) -> Vec<super::FileEntry> {
    use std::time::{Duration, Instant};

    let multi_root = roots.len() > 1;
    let valid_roots: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
    if valid_roots.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let now = now_unix_secs();
    let (ny, nm, nd, _, _, _) = super::format_local_date_parts(now);
    let now_day = super::civil_days(ny as i32, nm as u32, nd as u32);
    let max_dirs = if multi_root { 250_000usize } else { 60_000usize };

    let mut results = Vec::new();
    let mut last_emit = Instant::now();
    let mut last_emit_len = 0usize;

    if valid_roots.len() == 1 {
        let root = valid_roots[0].clone();
        search_single_root(
            root,
            false,
            q,
            gen_id,
            current_gen,
            max_results,
            max_dirs,
            now,
            now_day,
            |entry| {
                results.push(entry);
                let new_count = results.len() - last_emit_len;
                if new_count >= 25 || last_emit.elapsed() >= Duration::from_millis(120) {
                    on_batch(&results);
                    last_emit = Instant::now();
                    last_emit_len = results.len();
                }
                results.len() < max_results && current_gen.load(Ordering::Relaxed) == gen_id
            },
        );
        return results;
    }

    let (tx, rx) = crossbeam_channel::bounded::<super::FileEntry>(512);
    let per_root_dirs = (max_dirs / valid_roots.len()).max(40_000);
    std::thread::scope(|scope| {
        for root in &valid_roots {
            let tx = tx.clone();
            let root = root.clone();
            scope.spawn(move || {
                search_single_root(
                    root,
                    true,
                    q,
                    gen_id,
                    current_gen,
                    max_results,
                    per_root_dirs,
                    now,
                    now_day,
                    |entry| tx.send(entry).is_ok(),
                );
            });
        }
        drop(tx);

        while let Ok(entry) = rx.recv() {
            if current_gen.load(Ordering::Relaxed) != gen_id {
                break;
            }
            results.push(entry);
            let new_count = results.len() - last_emit_len;
            if new_count >= 25 || last_emit.elapsed() >= Duration::from_millis(120) {
                on_batch(&results);
                last_emit = Instant::now();
                last_emit_len = results.len();
            }
            if results.len() >= max_results {
                break;
            }
        }
    });

    results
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
    }
}
