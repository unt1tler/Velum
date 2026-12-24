use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::fs::ops::CommandNoWindow;
use crate::platform::post_wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitFileState {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

impl GitFileState {
    pub fn short_badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Conflict => "!",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GitCommitMeta {
    pub sha: String,
    pub author: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBranchInfo {
    pub name: String,
    pub is_head: bool,
    pub is_remote: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GitRepoSummary {
    pub root: PathBuf,
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub modified_count: usize,
    pub untracked_count: usize,
    pub staged_count: usize,
    pub busy: bool,
    pub statuses: HashMap<PathBuf, GitFileState>,
    pub folder_dirty: HashMap<PathBuf, GitFileState>,
    pub commits: HashMap<PathBuf, GitCommitMeta>,
    pub branches: Vec<GitBranchInfo>,
}

pub enum GitCommand {
    InspectDir {
        pane_id: usize,
        gen_id: u64,
        dir: PathBuf,
        visible_files: Vec<PathBuf>,
    },
    LoadBranches {
        repo_root: PathBuf,
    },
    Checkout {
        repo_root: PathBuf,
        branch: String,
        create: bool,
    },
    DeleteBranch {
        repo_root: PathBuf,
        branch: String,
    },
    Fetch {
        repo_root: PathBuf,
    },
    Pull {
        repo_root: PathBuf,
    },
    Push {
        repo_root: PathBuf,
    },
    Stage {
        repo_root: PathBuf,
        paths: Vec<PathBuf>,
    },
    Commit {
        repo_root: PathBuf,
        message: String,
    },
    Clone {
        url: String,
        dest_dir: PathBuf,
    },
}

pub enum GitEvent {
    SummaryReady {
        pane_id: usize,
        gen_id: u64,
        summary: Option<GitRepoSummary>,
    },
    CommitsReady {
        pane_id: usize,
        gen_id: u64,
        repo_root: PathBuf,
        commits: HashMap<PathBuf, GitCommitMeta>,
    },
    BranchesReady {
        repo_root: PathBuf,
        branches: Vec<GitBranchInfo>,
    },
    ActionFinished {
        repo_root: PathBuf,
        ok: bool,
        message: String,
        cloned_dir: Option<PathBuf>,
    },
}

pub struct GitEngine {
    pub tx: Sender<GitCommand>,
    pub rx: Receiver<GitEvent>,
    pub generation: Arc<[AtomicU64; 2]>,
}

impl GitEngine {
    pub fn start() -> Self {
        let (tx, cmd_rx) = unbounded::<GitCommand>();
        let (evt_tx, rx) = unbounded::<GitEvent>();
        let generation = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let worker_gen = generation.clone();

        thread::spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    GitCommand::InspectDir {
                        pane_id,
                        gen_id,
                        dir,
                        visible_files,
                    } => {
                        let slot = pane_id.min(1);
                        if worker_gen[slot].load(Ordering::Relaxed) != gen_id {
                            continue;
                        }
                        let Some(root) = find_repo_root(&dir) else {
                            let _ = evt_tx.send(GitEvent::SummaryReady {
                                pane_id,
                                gen_id,
                                summary: None,
                            });
                            post_wake();
                            continue;
                        };
                        let summary = read_repo_status(&root);
                        let _ = evt_tx.send(GitEvent::SummaryReady {
                            pane_id,
                            gen_id,
                            summary: Some(summary),
                        });
                        post_wake();

                        if worker_gen[slot].load(Ordering::Relaxed) == gen_id && !visible_files.is_empty() {
                            let commits = read_commits_for_dir(&root, &dir, &visible_files);
                            if worker_gen[slot].load(Ordering::Relaxed) == gen_id && !commits.is_empty() {
                                let _ = evt_tx.send(GitEvent::CommitsReady {
                                    pane_id,
                                    gen_id,
                                    repo_root: root,
                                    commits,
                                });
                                post_wake();
                            }
                        }
                    }
                    GitCommand::LoadBranches { repo_root } => {
                        let branches = list_branches(&repo_root);
                        let _ = evt_tx.send(GitEvent::BranchesReady {
                            repo_root,
                            branches,
                        });
                        post_wake();
                    }
                    GitCommand::Checkout {
                        repo_root,
                        branch,
                        create,
                    } => {
                        let args: Vec<&str> = if create {
                            vec!["checkout", "-b", &branch]
                        } else {
                            vec!["checkout", &branch]
                        };
                        let (ok, msg) = run_git_action(&repo_root, &args, &format!("Switched to {branch}"));
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::DeleteBranch { repo_root, branch } => {
                        let (ok, msg) = run_git_action(&repo_root, &["branch", "-d", &branch], &format!("Deleted branch {branch}"));
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Fetch { repo_root } => {
                        let (ok, msg) = run_git_action(&repo_root, &["fetch", "--prune"], "Fetched remote");
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Pull { repo_root } => {
                        let (ok, msg) = run_git_action(&repo_root, &["pull"], "Pulled latest changes");
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Push { repo_root } => {
                        let (ok, msg) = run_git_action(&repo_root, &["push"], "Pushed commits");
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Stage { repo_root, paths } => {
                        let mut cmd = git_cmd();
                        cmd.arg("-C").arg(&repo_root).arg("add").arg("--");
                        for p in &paths {
                            cmd.arg(p);
                        }
                        let out = cmd.creation_flags_no_window().output();
                        let (ok, msg) = match out {
                            Ok(o) if o.status.success() => (true, "Staged changes".to_string()),
                            Ok(o) => (false, first_err_line(&o.stderr)),
                            Err(e) => (false, e.to_string()),
                        };
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Commit { repo_root, message } => {
                        let (ok, msg) = run_git_action(
                            &repo_root,
                            &["commit", "-m", &message],
                            "Committed staged changes",
                        );
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Clone { url, dest_dir } => {
                        let repo_name = extract_repo_name(&url);
                        let target = dest_dir.join(repo_name);
                        let out = git_cmd()
                            .arg("clone")
                            .arg(&url)
                            .arg(&target)
                            .creation_flags_no_window()
                            .output();
                        let (ok, msg, cloned_dir) = match out {
                            Ok(o) if o.status.success() => {
                                (true, format!("Cloned {repo_name}"), Some(target))
                            }
                            Ok(o) => (false, first_err_line(&o.stderr), None),
                            Err(e) => (false, e.to_string(), None),
                        };
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root: dest_dir,
                            ok,
                            message: msg,
                            cloned_dir,
                        });
                        post_wake();
                    }
                }
            }
        });

        Self { tx, rx, generation }
    }

    pub fn inspect_dir(&self, pane_id: usize, dir: PathBuf, visible_files: Vec<PathBuf>) -> u64 {
        let slot = pane_id.min(1);
        let gen_id = self.generation[slot].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(GitCommand::InspectDir {
            pane_id,
            gen_id,
            dir,
            visible_files,
        });
        gen_id
    }
}

pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

fn extract_repo_name(url: &str) -> &str {
    let trimmed = url.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', ':', '\\']).next().unwrap_or("repo");
    let stripped = last.strip_suffix(".git").unwrap_or(last);
    if stripped.is_empty() || stripped == "." || stripped == ".." {
        "repo"
    } else {
        stripped
    }
}

fn state_priority(s: GitFileState) -> u8 {
    match s {
        GitFileState::Conflict => 6,
        GitFileState::Modified => 5,
        GitFileState::Deleted => 4,
        GitFileState::Renamed => 3,
        GitFileState::Added => 2,
        GitFileState::Untracked => 1,
    }
}

fn read_head_branch_fast(root: &Path) -> String {
    let head_path = root.join(".git").join("HEAD");
    if let Ok(content) = std::fs::read_to_string(head_path) {
        let trimmed = content.trim();
        if let Some(ref_name) = trimmed.strip_prefix("ref: refs/heads/") {
            return ref_name.to_string();
        }
        if let Some(ref_name) = trimmed.strip_prefix("ref: ") {
            return ref_name.to_string();
        }
        if trimmed.len() >= 7 && trimmed.is_ascii() {
            return format!("HEAD@{}", &trimmed[..7]);
        }
    }
    "HEAD".to_string()
}

fn read_repo_status(root: &Path) -> GitRepoSummary {
    let mut summary = GitRepoSummary {
        root: root.to_path_buf(),
        branch: read_head_branch_fast(root),
        ..Default::default()
    };

    let out = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v2", "--branch", "-z"])
        .creation_flags_no_window()
        .output();

    let Ok(out) = out else {
        return summary;
    };
    if !out.status.success() {
        return summary;
    }

    let records = out.stdout.split(|&b| b == 0);
    let mut skip_next = false;
    for rec in records {
        if rec.is_empty() {
            continue;
        }
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = String::from_utf8_lossy(rec);
        if let Some(rest) = s.strip_prefix("# branch.head ") {
            summary.branch = rest.to_string();
        } else if let Some(rest) = s.strip_prefix("# branch.upstream ") {
            summary.upstream = Some(rest.to_string());
        } else if let Some(rest) = s.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(a) = part.strip_prefix('+') {
                    summary.ahead = a.parse().unwrap_or(0);
                } else if let Some(b) = part.strip_prefix('-') {
                    summary.behind = b.parse().unwrap_or(0);
                }
            }
        } else if let Some(path_str) = s.strip_prefix("? ") {
            summary.untracked_count += 1;
            insert_status(&mut summary, root, path_str, GitFileState::Untracked);
        } else if s.starts_with("1 ") || s.starts_with("2 ") || s.starts_with("u ") {
            let is_rename = s.starts_with("2 ");
            let parts: Vec<&str> = s.splitn(if is_rename { 10 } else { 9 }, ' ').collect();
            let xy = parts.get(1).copied().unwrap_or("..");
            let path_part = if is_rename {
                skip_next = true;
                parts.get(9).copied().unwrap_or("")
            } else if s.starts_with("u ") {
                parts.last().copied().unwrap_or("")
            } else {
                parts.get(8).copied().unwrap_or("")
            };

            let x = xy.as_bytes().first().copied().unwrap_or(b'.');
            let y = xy.as_bytes().get(1).copied().unwrap_or(b'.');
            if x != b'.' {
                summary.staged_count += 1;
            }
            if y != b'.' {
                summary.modified_count += 1;
            }

            let state = if s.starts_with("u ") {
                GitFileState::Conflict
            } else if x == b'A' || y == b'A' {
                GitFileState::Added
            } else if x == b'D' || y == b'D' {
                GitFileState::Deleted
            } else if is_rename {
                GitFileState::Renamed
            } else {
                GitFileState::Modified
            };
            insert_status(&mut summary, root, path_part, state);
        }
    }

    summary
}

fn insert_status(summary: &mut GitRepoSummary, root: &Path, rel_posix: &str, state: GitFileState) {
    let rel = rel_posix.replace('/', "\\");
    let full = root.join(&rel);
    summary.statuses.insert(full.clone(), state);

    let mut parent = full.parent();
    while let Some(dir) = parent {
        summary
            .folder_dirty
            .entry(dir.to_path_buf())
            .and_modify(|cur| {
                if state_priority(state) > state_priority(*cur) {
                    *cur = state;
                }
            })
            .or_insert(state);
        if dir == root {
            break;
        }
        parent = dir.parent();
    }
}

fn read_commits_for_dir(
    root: &Path,
    dir: &Path,
    targets: &[PathBuf],
) -> HashMap<PathBuf, GitCommitMeta> {
    let mut map = HashMap::new();
    let rel_dir = dir.strip_prefix(root).unwrap_or(Path::new(""));
    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).args([
        "-c",
        "core.quotepath=false",
        "log",
        "--name-only",
        "-n",
        "250",
        "--format=__VELUM__%h%x00%an%x00%s",
    ]);
    if !rel_dir.as_os_str().is_empty() {
        cmd.arg("--").arg(rel_dir);
    }

    let Ok(out) = cmd.creation_flags_no_window().output() else {
        return map;
    };
    if !out.status.success() {
        return map;
    }

    let target_set: HashMap<String, PathBuf> = targets
        .iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(root).ok()?;
            Some((rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase(), p.clone()))
        })
        .collect();
    let target_keys: HashSet<&str> = target_set.keys().map(|s| s.as_str()).collect();

    let text = String::from_utf8_lossy(&out.stdout);
    let mut current: Option<GitCommitMeta> = None;

    for line in text.lines() {
        if let Some(payload) = line.strip_prefix("__VELUM__") {
            let mut parts = payload.splitn(3, '\0');
            let sha = parts.next().unwrap_or("").to_string();
            let author = parts.next().unwrap_or("").to_string();
            let message = parts.next().unwrap_or("").to_string();
            current = Some(GitCommitMeta {
                sha,
                author,
                message,
            });
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(ref meta) = current {
            let lower = trimmed.to_ascii_lowercase();
            let mut probe = lower.as_str();
            loop {
                if target_keys.contains(probe) {
                    if let Some(full) = target_set.get(probe) {
                        map.entry(full.clone()).or_insert_with(|| meta.clone());
                    }
                }
                match probe.rsplit_once('/') {
                    Some((parent, _)) => probe = parent,
                    None => break,
                }
            }
            if map.len() >= target_set.len() {
                break;
            }
        }
    }

    map
}

fn list_branches(root: &Path) -> Vec<GitBranchInfo> {
    let Ok(out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["branch", "-a", "--format=%(refname:short)\t%(HEAD)\t%(refname)"])
        .creation_flags_no_window()
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let name = parts.next()?.trim().to_string();
            let head = parts.next()?.trim() == "*";
            let full_ref = parts.next().unwrap_or("").trim();
            if name.is_empty() || name.ends_with("/HEAD") || full_ref.ends_with("/HEAD") {
                return None;
            }
            let is_remote = full_ref.starts_with("refs/remotes/");
            Some(GitBranchInfo {
                name,
                is_head: head,
                is_remote,
            })
        })
        .collect()
}

fn run_git_action(root: &Path, args: &[&str], ok_msg: &str) -> (bool, String) {
    let out = git_cmd()
        .arg("-C")
        .arg(root)
        .args(args)
        .creation_flags_no_window()
        .output();
    match out {
        Ok(o) if o.status.success() => (true, ok_msg.to_string()),
        Ok(o) => (false, first_err_line(&o.stderr)),
        Err(e) => (false, e.to_string()),
    }
}

fn first_err_line(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Git command failed")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_engine_inspects_repo() {
        let test_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        if !test_dir.join(".git").exists() {
            return;
        }
        let eng = GitEngine::start();
        let vis = vec![test_dir.join("Cargo.toml"), test_dir.join("build.rs")];
        let g = eng.inspect_dir(0, test_dir.clone(), vis);
        let mut got_summary = false;
        let mut got_commits = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline && (!got_summary || !got_commits) {
            if let Ok(evt) = eng.rx.recv_timeout(std::time::Duration::from_millis(200)) {
                match evt {
                    GitEvent::SummaryReady { pane_id, gen_id, summary } => {
                        assert_eq!(pane_id, 0);
                        assert_eq!(gen_id, g);
                        let s = summary.expect("expected summary");
                        assert!(!s.branch.is_empty());
                        got_summary = true;
                    }
                    GitEvent::CommitsReady { pane_id, gen_id, commits, .. } => {
                        assert_eq!(pane_id, 0);
                        assert_eq!(gen_id, g);
                        assert!(!commits.is_empty());
                        got_commits = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(got_summary, "SummaryReady not received");
        assert!(got_commits, "CommitsReady not received");

        let branches = list_branches(&test_dir);
        assert!(branches.iter().any(|b| b.is_head));
        assert!(branches.iter().any(|b| !b.is_remote));
    }

    #[test]
    fn extract_repo_name_handles_urls() {
        assert_eq!(extract_repo_name("https://github.com/user/Velum.git"), "Velum");
        assert_eq!(extract_repo_name("git@github.com:user/Velum.git"), "Velum");
        assert_eq!(extract_repo_name("git@github.com:Velum"), "Velum");
    }
}
