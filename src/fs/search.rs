use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::{FileKind, FileTag, classify_extension, scan_directory_raw};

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
    name: &str,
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
            classify_extension(name)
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

pub fn recursive_search(
    root: &Path,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
) -> Vec<super::FileEntry> {
    let mut results = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root.to_path_buf());

    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = if q.text.trim().is_empty() {
        None
    } else {
        Some(Pattern::parse(
            q.text.trim(),
            CaseMatching::Ignore,
            Normalization::Smart,
        ))
    };
    let mut buf = Vec::new();
    let now = now_unix_secs();
    let needle_lower = q.contains.as_ref().map(|s| s.to_ascii_lowercase().into_bytes());
    let mut visited_dirs = 0usize;

    while let Some(dir) = queue.pop_front() {
        if current_gen.load(Ordering::Relaxed) != gen_id || results.len() >= max_results {
            break;
        }
        visited_dirs += 1;
        if visited_dirs > 18_000 {
            break;
        }

        let entries = scan_directory_raw(&dir, false);
        for mut e in entries {
            if current_gen.load(Ordering::Relaxed) != gen_id {
                return results;
            }
            if e.is_dir {
                let lower = e.name.to_ascii_lowercase();
                if lower != ".git" && lower != "node_modules" && lower != "target" && !e.is_reparse {
                    queue.push_back(e.path.clone());
                }
            }
            if !matches_filters(&e.name, &e.ext, e.is_dir, e.size, e.modified_unix, e.tag, q, now) {
                continue;
            }
            if let Some(ref pat) = pattern {
                let hay = Utf32Str::new(&e.name, &mut buf);
                if pat.score(hay, &mut matcher).is_none() {
                    continue;
                }
            }
            if let Some(ref needle) = needle_lower {
                if e.is_dir
                    || e.cloud_state == super::CloudSyncState::OnlineOnly
                    || !contains_text_in_file(&e.path, e.size, needle)
                {
                    continue;
                }
            }
            e.display_rel = e
                .path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| e.path.to_string_lossy().to_string());
            results.push(e);
            if results.len() >= max_results {
                break;
            }
        }
    }

    results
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
}
