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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitRefKind {
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRefBadge {
    pub name: String,
    pub kind: GitRefKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitGraphEdge {
    pub from_lane: usize,
    pub to_lane: usize,
    pub color_idx: usize,
}

#[derive(Clone, Debug, Default)]
pub struct GitHistoryEntry {
    pub full_sha: String,
    pub short_sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub date_fmt: String,
    pub rel_time: String,
    pub subject: String,
    pub refs: Vec<GitRefBadge>,
    pub lane: usize,
    pub color_idx: usize,
    pub pass_lanes: Vec<(usize, usize)>,
    pub in_edges: Vec<GitGraphEdge>,
    pub out_edges: Vec<GitGraphEdge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Hunk,
    Add,
    Del,
    Context,
    Meta,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct GitCommitFileDiff {
    pub path: String,
    pub badge: GitFileState,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    pub lines: Vec<DiffLine>,
    pub split_rows: Vec<SplitDiffRow>,
}

#[derive(Clone, Debug)]
pub struct GitWorkingFileDiff {
    pub path: PathBuf,
    pub rel_path: String,
    pub badge: GitFileState,
    pub is_staged: bool,
    pub is_unstaged: bool,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    pub lines: Vec<DiffLine>,
    pub split_rows: Vec<SplitDiffRow>,
}

#[derive(Clone, Debug)]
pub enum SplitDiffRow {
    Hunk(String),
    Meta(String),
    Pair {
        left: Option<DiffLine>,
        right: Option<DiffLine>,
    },
}

pub fn build_split_diff_rows(lines: &[DiffLine]) -> Vec<SplitDiffRow> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    while i < lines.len() {
        let l = &lines[i];
        match l.kind {
            DiffLineKind::Hunk => {
                out.push(SplitDiffRow::Hunk(l.text.clone()));
                i += 1;
            }
            DiffLineKind::Meta => {
                out.push(SplitDiffRow::Meta(l.text.clone()));
                i += 1;
            }
            DiffLineKind::Context => {
                out.push(SplitDiffRow::Pair {
                    left: Some(l.clone()),
                    right: Some(l.clone()),
                });
                i += 1;
            }
            DiffLineKind::Del | DiffLineKind::Add => {
                let mut dels = Vec::new();
                while i < lines.len() && lines[i].kind == DiffLineKind::Del {
                    dels.push(lines[i].clone());
                    i += 1;
                }
                let mut adds = Vec::new();
                while i < lines.len() && lines[i].kind == DiffLineKind::Add {
                    adds.push(lines[i].clone());
                    i += 1;
                }
                let n = dels.len().max(adds.len());
                for k in 0..n {
                    out.push(SplitDiffRow::Pair {
                        left: dels.get(k).cloned(),
                        right: adds.get(k).cloned(),
                    });
                }
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct GitCommitDetail {
    pub full_sha: String,
    pub short_sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub date_fmt: String,
    pub rel_time: String,
    pub refs: Vec<GitRefBadge>,
    pub subject: String,
    pub body: String,
    pub additions: usize,
    pub deletions: usize,
    pub files: Vec<GitCommitFileDiff>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedTreeRow {
    pub depth: usize,
    pub is_dir: bool,
    pub name: String,
    pub path: String,
    pub badge: Option<GitFileState>,
}

pub fn build_changed_files_tree(files: &[GitCommitFileDiff]) -> Vec<ChangedTreeRow> {
    let mut sorted: Vec<&GitCommitFileDiff> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out = Vec::new();
    let mut emitted_dirs: Vec<String> = Vec::new();

    for f in sorted {
        let parts: Vec<&str> = f.path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let dir_parts = &parts[..parts.len().saturating_sub(1)];
        let mut common = 0usize;
        while common < emitted_dirs.len()
            && common < dir_parts.len()
            && emitted_dirs[common] == dir_parts[common]
        {
            common += 1;
        }
        emitted_dirs.truncate(common);
        for d_idx in common..dir_parts.len() {
            let dir_name = dir_parts[d_idx];
            emitted_dirs.push(dir_name.to_string());
            out.push(ChangedTreeRow {
                depth: d_idx,
                is_dir: true,
                name: dir_name.to_string(),
                path: emitted_dirs.join("/"),
                badge: None,
            });
        }
        let file_name = parts.last().copied().unwrap_or(&f.path);
        out.push(ChangedTreeRow {
            depth: dir_parts.len(),
            is_dir: false,
            name: file_name.to_string(),
            path: f.path.clone(),
            badge: Some(f.badge),
        });
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct GitCommitMeta {
    pub sha: String,
    pub author: String,
    pub rel_time: String,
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
    pub remote_web_url: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub modified_count: usize,
    pub untracked_count: usize,
    pub staged_count: usize,
    pub stash_count: usize,
    pub busy: bool,
    pub statuses: HashMap<PathBuf, GitFileState>,
    pub staged_paths: HashSet<PathBuf>,
    pub unstaged_paths: HashSet<PathBuf>,
    pub folder_dirty: HashMap<PathBuf, GitFileState>,
    pub folder_staged: HashMap<PathBuf, bool>,
    pub changed_entries: Vec<(PathBuf, GitFileState, bool, bool)>,
    pub commits: HashMap<PathBuf, GitCommitMeta>,
    pub branches: Vec<GitBranchInfo>,
    pub operation: Option<GitInProgressOp>,
    pub conflict_paths: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitInProgressOp {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl GitInProgressOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Merging",
            Self::Rebase => "Rebasing",
            Self::CherryPick => "Cherry-picking",
            Self::Revert => "Reverting",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Ours,
    Theirs,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitConflictChunk {
    pub index: usize,
    pub start_line: usize,
    pub ours_label: String,
    pub theirs_label: String,
    pub ours_lines: Vec<String>,
    pub base_lines: Option<Vec<String>>,
    pub theirs_lines: Vec<String>,
    pub choice: Option<ConflictChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictPart {
    Context(Vec<String>),
    Chunk(usize),
}

#[derive(Clone, Debug, Default)]
pub struct GitConflictFile {
    pub repo_root: PathBuf,
    pub path: PathBuf,
    pub rel_path: String,
    pub is_rebase: bool,
    pub is_binary: bool,
    pub crlf: bool,
    pub trailing_newline: bool,
    pub parts: Vec<ConflictPart>,
    pub chunks: Vec<GitConflictChunk>,
    pub raw_error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffPatchOp {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffPatchTarget {
    Hunk {
        hunk_ordinal: usize,
    },
    Lines {
        lines: Vec<(usize, usize)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffPatchAction {
    pub op: DiffPatchOp,
    pub from_staged_section: bool,
    pub target: DiffPatchTarget,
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
        is_remote: bool,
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
    Unstage {
        repo_root: PathBuf,
        paths: Vec<PathBuf>,
    },
    Discard {
        repo_root: PathBuf,
        paths: Vec<PathBuf>,
    },
    StashPush {
        repo_root: PathBuf,
    },
    StashPop {
        repo_root: PathBuf,
    },
    LoadDiff {
        gen_id: u64,
        repo_root: PathBuf,
        path: PathBuf,
        staged: bool,
    },
    LoadHistory {
        gen_id: u64,
        repo_root: PathBuf,
        limit: usize,
    },
    LoadCommitDetail {
        gen_id: u64,
        repo_root: PathBuf,
        sha: String,
    },
    LoadAvatars {
        remote_web_url: Option<String>,
        authors: Vec<(String, String)>,
    },
    LoadWorkingTreeDiff {
        gen_id: u64,
        repo_root: PathBuf,
        entries: Vec<(PathBuf, GitFileState, bool, bool)>,
    },
    Commit {
        repo_root: PathBuf,
        message: String,
        stage_all: bool,
        amend: bool,
    },
    Clone {
        url: String,
        dest_dir: PathBuf,
    },
    Merge {
        repo_root: PathBuf,
        branch: String,
    },
    Rebase {
        repo_root: PathBuf,
        branch: String,
    },
    OperationContinue {
        repo_root: PathBuf,
    },
    OperationAbort {
        repo_root: PathBuf,
    },
    OperationSkip {
        repo_root: PathBuf,
    },
    LoadConflict {
        gen_id: u64,
        repo_root: PathBuf,
        path: PathBuf,
    },
    ResolveConflictFile {
        repo_root: PathBuf,
        path: PathBuf,
        choice: ConflictChoice,
    },
    WriteConflictContent {
        repo_root: PathBuf,
        path: PathBuf,
        bytes: Vec<u8>,
    },
    ApplyDiffPatch {
        repo_root: PathBuf,
        path: PathBuf,
        action: DiffPatchAction,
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
    DiffReady {
        gen_id: u64,
        path: PathBuf,
        staged: bool,
        lines: Vec<DiffLine>,
    },
    HistoryReady {
        gen_id: u64,
        repo_root: PathBuf,
        entries: Vec<GitHistoryEntry>,
        max_lanes: usize,
    },
    CommitDetailReady {
        gen_id: u64,
        repo_root: PathBuf,
        detail: GitCommitDetail,
    },
    AvatarReady {
        key: String,
        bytes: Vec<u8>,
    },
    WorkingTreeDiffReady {
        gen_id: u64,
        repo_root: PathBuf,
        files: Vec<GitWorkingFileDiff>,
    },
    ActionFinished {
        repo_root: PathBuf,
        ok: bool,
        message: String,
        cloned_dir: Option<PathBuf>,
    },
    ConflictReady {
        gen_id: u64,
        conflict: GitConflictFile,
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
        let (avatar_tx, avatar_rx) = unbounded::<(Option<String>, Vec<(String, String)>)>();
        let (net_tx, net_rx) = unbounded::<GitCommand>();
        let generation = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let worker_gen = generation.clone();

        let av_evt_tx = evt_tx.clone();
        thread::spawn(move || {
            const MAX_AVATAR_MEM: usize = 512;
            const MAX_FETCHED_REPOS: usize = 32;
            let mut sent_keys: HashSet<String> = HashSet::new();
            let mut repo_author_urls: HashMap<String, String> = HashMap::new();
            let mut fetched_repos: HashSet<String> = HashSet::new();
            let cache_dir = avatar_cache_dir();

            while let Ok((remote_url, authors)) = avatar_rx.recv() {
                if sent_keys.len() > MAX_AVATAR_MEM {
                    sent_keys.clear();
                }
                if repo_author_urls.len() > MAX_AVATAR_MEM {
                    repo_author_urls.clear();
                }
                if fetched_repos.len() > MAX_FETCHED_REPOS {
                    fetched_repos.clear();
                }
                let mut missing = Vec::new();
                for (name, email) in authors {
                    let key = author_avatar_key(&email, &name);
                    if key.is_empty() || sent_keys.contains(&key) {
                        continue;
                    }
                    if let Some(ref dir) = cache_dir {
                        let path = dir.join(format!("{}.img", sanitize_avatar_filename(&key)));
                        if let Ok(bytes) = std::fs::read(&path) {
                            if is_valid_image_bytes(&bytes) {
                                sent_keys.insert(key.clone());
                                let _ = av_evt_tx.send(GitEvent::AvatarReady { key, bytes });
                                post_wake();
                                continue;
                            }
                        }
                    }
                    missing.push((name, email, key));
                }

                if missing.is_empty() {
                    continue;
                }

                if let Some(ref url) = remote_url {
                    if let Some((owner, repo)) = extract_github_owner_repo(url) {
                        let slug = format!("{owner}/{repo}");
                        if fetched_repos.insert(slug.clone()) {
                            let api_url = format!("https://api.github.com/repos/{slug}/commits?per_page=60");
                            if let Some(json_bytes) = http_get_bytes(&api_url, true) {
                                let json = String::from_utf8_lossy(&json_bytes);
                                for (em, nm, av) in extract_github_commit_avatars(&json) {
                                    if !em.is_empty() {
                                        repo_author_urls.entry(em.to_ascii_lowercase()).or_insert_with(|| av.clone());
                                    }
                                    if !nm.is_empty() {
                                        repo_author_urls.entry(nm.to_ascii_lowercase()).or_insert(av);
                                    }
                                }
                            }
                        }
                    }
                }

                for (name, email, key) in missing {
                    if !sent_keys.insert(key.clone()) {
                        continue;
                    }
                    let url_opt = repo_author_urls
                        .get(&email.trim().to_ascii_lowercase())
                        .or_else(|| repo_author_urls.get(&name.trim().to_ascii_lowercase()))
                        .cloned()
                        .or_else(|| infer_github_avatar_url(&email, &name));
                    let Some(mut av_url) = url_opt else {
                        continue;
                    };
                    if av_url.contains("avatars.githubusercontent.com") && !av_url.contains("s=") && !av_url.contains("size=") {
                        if av_url.contains('?') {
                            av_url.push_str("&s=64");
                        } else {
                            av_url.push_str("?s=64");
                        }
                    }
                    if let Some(bytes) = http_get_bytes(&av_url, false) {
                        if is_valid_image_bytes(&bytes) {
                            if let Some(ref dir) = cache_dir {
                                let _ = std::fs::create_dir_all(dir);
                                let path = dir.join(format!("{}.img", sanitize_avatar_filename(&key)));
                                let _ = std::fs::write(path, &bytes);
                            }
                            let _ = av_evt_tx.send(GitEvent::AvatarReady { key, bytes });
                            post_wake();
                        }
                    }
                }
            }
        });

        {
            let net_evt_tx = evt_tx.clone();
            thread::spawn(move || {
                while let Ok(cmd) = net_rx.recv() {
                    match cmd {
                        GitCommand::Fetch { repo_root } => {
                            let (ok, msg) = run_git_action(&repo_root, &["fetch", "--prune"], "Fetched remote");
                            let _ = net_evt_tx.send(GitEvent::ActionFinished {
                                repo_root,
                                ok,
                                message: msg,
                                cloned_dir: None,
                            });
                            post_wake();
                        }
                        GitCommand::Pull { repo_root } => {
                            let (ok, msg) = run_git_action(&repo_root, &["pull"], "Pulled latest changes");
                            let _ = net_evt_tx.send(GitEvent::ActionFinished {
                                repo_root,
                                ok,
                                message: msg,
                                cloned_dir: None,
                            });
                            post_wake();
                        }
                        GitCommand::Push { repo_root } => {
                            let (ok, msg) = run_git_push(&repo_root);
                            let _ = net_evt_tx.send(GitEvent::ActionFinished {
                                repo_root,
                                ok,
                                message: msg,
                                cloned_dir: None,
                            });
                            post_wake();
                        }
                        GitCommand::Clone { url, dest_dir } => {
                            let trimmed_url = url.trim();
                            let repo_name = extract_repo_name(trimmed_url);
                            let (ok, msg, cloned_dir) = if trimmed_url.is_empty()
                                || trimmed_url.starts_with('-')
                                || repo_name.is_empty()
                            {
                                (false, "Invalid repository URL".to_string(), None)
                            } else if !dest_dir.is_dir() {
                                (false, "Destination folder does not exist".to_string(), None)
                            } else {
                                let target = dest_dir.join(&repo_name);
                                if target.exists() {
                                    (false, format!("Folder '{repo_name}' already exists here"), None)
                                } else {
                                    let out = git_cmd()
                                        .args(["clone", "--"])
                                        .arg(trimmed_url)
                                        .arg(&target)
                                        .creation_flags_no_window()
                                        .output();
                                    match out {
                                        Ok(o) if o.status.success() => {
                                            (true, format!("Cloned {repo_name}"), Some(target))
                                        }
                                        Ok(o) => (false, first_err_line(&o.stderr), None),
                                        Err(e) => (false, e.to_string(), None),
                                    }
                                }
                            };
                            let _ = net_evt_tx.send(GitEvent::ActionFinished {
                                repo_root: dest_dir,
                                ok,
                                message: msg,
                                cloned_dir,
                            });
                            post_wake();
                        }
                        _ => {}
                    }
                }
            });
        }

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
                        is_remote,
                    } => {
                        let (ok, msg) = run_git_checkout(&repo_root, &branch, create, is_remote);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::DeleteBranch { repo_root, branch } => {
                        let b = branch.trim();
                        let (ok, msg) = if b.is_empty() || b.starts_with('-') || b.contains('\0') {
                            (false, "Invalid branch name".to_string())
                        } else {
                            run_git_action(&repo_root, &["branch", "-d", "--", b], &format!("Deleted branch {b}"))
                        };
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    other @ (GitCommand::Fetch { .. }
                    | GitCommand::Pull { .. }
                    | GitCommand::Push { .. }
                    | GitCommand::Clone { .. }) => {
                        let _ = net_tx.send(other);
                    }
                    GitCommand::Stage { repo_root, paths } => {
                        let (ok, msg) = run_git_paths(&repo_root, &["add", "-A", "--"], &paths, "Staged changes");
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Unstage { repo_root, paths } => {
                        let (mut ok, mut msg) =
                            run_git_paths(&repo_root, &["restore", "--staged", "--"], &paths, "Unstaged changes");
                        if !ok {
                            let reset_try = run_git_paths(
                                &repo_root,
                                &["reset", "-q", "HEAD", "--"],
                                &paths,
                                "Unstaged changes",
                            );
                            if reset_try.0 {
                                ok = true;
                                msg = reset_try.1;
                            } else {
                                let fallback = run_git_paths(
                                    &repo_root,
                                    &["rm", "--cached", "-r", "-f", "--"],
                                    &paths,
                                    "Unstaged changes",
                                );
                                if fallback.0 {
                                    ok = true;
                                    msg = fallback.1;
                                } else {
                                    msg = fallback.1;
                                }
                            }
                        }
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Discard { repo_root, paths } => {
                        let (ok, msg) = discard_git_paths(&repo_root, &paths);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::StashPush { repo_root } => {
                        let (ok, msg) = if has_working_changes(&repo_root) {
                            run_git_action(
                                &repo_root,
                                &["stash", "push", "-u", "-m", "Velum stash"],
                                "Stashed working changes",
                            )
                        } else {
                            (false, "No local changes to stash".to_string())
                        };
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::StashPop { repo_root } => {
                        let (ok, msg) =
                            run_git_action(&repo_root, &["stash", "pop"], "Applied and dropped stash");
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::LoadDiff {
                        gen_id,
                        repo_root,
                        path,
                        staged,
                    } => {
                        let (actual_staged, lines) = load_diff(&repo_root, &path, staged);
                        let _ = evt_tx.send(GitEvent::DiffReady {
                            gen_id,
                            path,
                            staged: actual_staged,
                            lines,
                        });
                        post_wake();
                    }
                    GitCommand::LoadHistory {
                        gen_id,
                        repo_root,
                        limit,
                    } => {
                        let (entries, max_lanes) = read_commit_history(&repo_root, limit);
                        let _ = evt_tx.send(GitEvent::HistoryReady {
                            gen_id,
                            repo_root,
                            entries,
                            max_lanes,
                        });
                        post_wake();
                    }
                    GitCommand::LoadCommitDetail {
                        gen_id,
                        repo_root,
                        sha,
                    } => {
                        if let Some(detail) = read_commit_detail(&repo_root, &sha) {
                            let _ = evt_tx.send(GitEvent::CommitDetailReady {
                                gen_id,
                                repo_root,
                                detail,
                            });
                            post_wake();
                        }
                    }
                    GitCommand::LoadAvatars {
                        remote_web_url,
                        authors,
                    } => {
                        let _ = avatar_tx.send((remote_web_url, authors));
                    }
                    GitCommand::LoadWorkingTreeDiff {
                        gen_id,
                        repo_root,
                        entries,
                    } => {
                        let files = load_working_tree_diffs(&repo_root, &entries);
                        let _ = evt_tx.send(GitEvent::WorkingTreeDiffReady {
                            gen_id,
                            repo_root,
                            files,
                        });
                        post_wake();
                    }
                    GitCommand::Commit {
                        repo_root,
                        message,
                        stage_all,
                        amend,
                    } => {
                        let (ok, msg) = run_git_commit(&repo_root, &message, stage_all, amend);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Merge { repo_root, branch } => {
                        let (ok, msg) = run_git_merge_or_rebase(&repo_root, &branch, false);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::Rebase { repo_root, branch } => {
                        let (ok, msg) = run_git_merge_or_rebase(&repo_root, &branch, true);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::OperationContinue { repo_root } => {
                        let (ok, msg) = run_git_op_continue(&repo_root);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::OperationAbort { repo_root } => {
                        let (ok, msg) = run_git_op_abort(&repo_root);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::OperationSkip { repo_root } => {
                        let (ok, msg) = run_git_op_skip(&repo_root);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::LoadConflict {
                        gen_id,
                        repo_root,
                        path,
                    } => {
                        let conflict = load_conflict_file(&repo_root, &path);
                        let _ = evt_tx.send(GitEvent::ConflictReady { gen_id, conflict });
                        post_wake();
                    }
                    GitCommand::ResolveConflictFile {
                        repo_root,
                        path,
                        choice,
                    } => {
                        let (ok, msg) = resolve_conflict_file(&repo_root, &path, choice);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::WriteConflictContent {
                        repo_root,
                        path,
                        bytes,
                    } => {
                        let (ok, msg) = write_conflict_and_stage(&repo_root, &path, &bytes);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
                        });
                        post_wake();
                    }
                    GitCommand::ApplyDiffPatch {
                        repo_root,
                        path,
                        action,
                    } => {
                        let (ok, msg) = apply_diff_patch(&repo_root, &path, &action);
                        let _ = evt_tx.send(GitEvent::ActionFinished {
                            repo_root,
                            ok,
                            message: msg,
                            cloned_dir: None,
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

fn git_cli_available() -> bool {
    static GIT_OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GIT_OK.get_or_init(|| {
        git_cmd()
            .arg("--version")
            .creation_flags_no_window()
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    if !git_cli_available() {
        return None;
    }
    let mut cur = if start.is_file() { start.parent() } else { Some(start) };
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

fn resolve_git_dir(root: &Path) -> PathBuf {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return dot_git;
    }
    if dot_git.is_file() {
        if let Ok(content) = std::fs::read_to_string(&dot_git) {
            for line in content.lines() {
                if let Some(raw) = line.trim().strip_prefix("gitdir:") {
                    let p = PathBuf::from(raw.trim());
                    return if p.is_absolute() { p } else { root.join(p) };
                }
            }
        }
    }
    dot_git
}

fn detect_in_progress_op(root: &Path) -> Option<GitInProgressOp> {
    let git_dir = resolve_git_dir(root);
    if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        Some(GitInProgressOp::Rebase)
    } else if git_dir.join("MERGE_HEAD").exists() {
        Some(GitInProgressOp::Merge)
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some(GitInProgressOp::CherryPick)
    } else if git_dir.join("REVERT_HEAD").exists() {
        Some(GitInProgressOp::Revert)
    } else {
        None
    }
}

fn read_head_branch_fast(root: &Path) -> String {
    let head_path = resolve_git_dir(root).join("HEAD");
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
        remote_web_url: read_remote_web_url(root),
        stash_count: read_stash_count(root),
        operation: detect_in_progress_op(root),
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
            insert_status(&mut summary, root, path_str, GitFileState::Untracked, false, true);
        } else if s.starts_with("1 ") || s.starts_with("2 ") || s.starts_with("u ") {
            let is_rename = s.starts_with("2 ");
            let is_unmerged = s.starts_with("u ");
            let n = if is_unmerged {
                11
            } else if is_rename {
                10
            } else {
                9
            };
            let parts: Vec<&str> = s.splitn(n, ' ').collect();
            let xy = parts.get(1).copied().unwrap_or("..");
            let path_part = if is_rename {
                skip_next = true;
                parts.get(9).copied().unwrap_or("")
            } else if is_unmerged {
                parts.get(10).copied().unwrap_or("")
            } else {
                parts.get(8).copied().unwrap_or("")
            };

            let x = xy.as_bytes().first().copied().unwrap_or(b'.');
            let y = xy.as_bytes().get(1).copied().unwrap_or(b'.');
            let (is_staged, is_unstaged) = if is_unmerged {
                let rel = path_part.replace('/', "\\");
                summary.conflict_paths.push(root.join(&rel));
                summary.modified_count += 1;
                (false, true)
            } else {
                let st = x != b'.';
                let un = y != b'.';
                if st {
                    summary.staged_count += 1;
                }
                if un {
                    summary.modified_count += 1;
                }
                (st, un)
            };

            let state = if is_unmerged {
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
            insert_status(&mut summary, root, path_part, state, is_staged, is_unstaged);
        }
    }

    summary
}

fn insert_status(
    summary: &mut GitRepoSummary,
    root: &Path,
    rel_posix: &str,
    state: GitFileState,
    is_staged: bool,
    is_unstaged: bool,
) {
    let rel = rel_posix.replace('/', "\\");
    let full = root.join(&rel);
    summary.statuses.insert(full.clone(), state);
    if is_staged {
        summary.staged_paths.insert(full.clone());
    }
    if is_unstaged {
        summary.unstaged_paths.insert(full.clone());
    }
    summary.changed_entries.push((full.clone(), state, is_staged, is_unstaged));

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
        if is_staged {
            summary.folder_staged.insert(dir.to_path_buf(), true);
        }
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
    let rel_dir = strip_prefix_ci(dir, root).unwrap_or(Path::new(""));
    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).args([
        "-c",
        "core.quotepath=false",
        "log",
        "--name-only",
        "-n",
        "250",
        "--format=__VELUM__%h%x00%an%x00%cr%x00%s",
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
            let rel = strip_prefix_ci(p, root)?;
            Some((rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase(), p.clone()))
        })
        .collect();
    let target_keys: HashSet<&str> = target_set.keys().map(|s| s.as_str()).collect();

    let text = String::from_utf8_lossy(&out.stdout);
    let mut current: Option<GitCommitMeta> = None;

    for line in text.lines() {
        if let Some(payload) = line.strip_prefix("__VELUM__") {
            let mut parts = payload.splitn(4, '\0');
            let sha = parts.next().unwrap_or("").to_string();
            let author = parts.next().unwrap_or("").to_string();
            let rel_time = parts.next().unwrap_or("").to_string();
            let message = parts.next().unwrap_or("").to_string();
            current = Some(GitCommitMeta {
                sha,
                author,
                rel_time,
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

fn strip_prefix_ci<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    if let Ok(rel) = path.strip_prefix(root) {
        return Some(rel);
    }
    let root_comps: Vec<_> = root.components().collect();
    let path_comps: Vec<_> = path.components().collect();
    if path_comps.len() < root_comps.len() {
        return None;
    }
    for (rc, pc) in root_comps.iter().zip(path_comps.iter()) {
        if !rc.as_os_str().to_string_lossy().eq_ignore_ascii_case(&pc.as_os_str().to_string_lossy()) {
            return None;
        }
    }
    let mut it = path.components();
    for _ in 0..root_comps.len() {
        let _ = it.next();
    }
    Some(it.as_path())
}

fn run_git_paths(root: &Path, prefix: &[&str], paths: &[PathBuf], ok_msg: &str) -> (bool, String) {
    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).args(prefix);
    for p in paths {
        let rel = strip_prefix_ci(p, root).unwrap_or(p);
        if rel.as_os_str().is_empty() {
            cmd.arg(".");
        } else {
            cmd.arg(rel);
        }
    }
    let out = cmd.creation_flags_no_window().output();
    match out {
        Ok(o) if o.status.success() => (true, ok_msg.to_string()),
        Ok(o) => (false, first_err_line(&o.stderr)),
        Err(e) => (false, e.to_string()),
    }
}

fn has_working_changes(root: &Path) -> bool {
    let Ok(out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
        .creation_flags_no_window()
        .output()
    else {
        return false;
    };
    out.status.success() && out.stdout.iter().any(|b| !b.is_ascii_whitespace())
}

fn discard_git_paths(root: &Path, paths: &[PathBuf]) -> (bool, String) {
    if paths.is_empty() {
        return (false, "No paths to discard".to_string());
    }
    for p in paths {
        let rel = strip_prefix_ci(p, root).unwrap_or(p);
        let rel_arg = if rel.as_os_str().is_empty() { Path::new(".") } else { rel };
        let status_out = git_cmd()
            .arg("-C")
            .arg(root)
            .args(["-c", "core.quotepath=false", "status", "--porcelain=v1", "-z", "--"])
            .arg(rel_arg)
            .creation_flags_no_window()
            .output();
        let status_bytes = status_out
            .as_ref()
            .ok()
            .map(|o| o.stdout.as_slice())
            .unwrap_or(&[]);

        let mut is_untracked = false;
        let mut is_added = false;
        let mut has_tracked_lines = false;
        for rec in status_bytes.split(|&b| b == 0) {
            if rec.len() < 2 {
                continue;
            }
            if rec.starts_with(b"??") {
                is_untracked = true;
            } else if rec.starts_with(b"A") {
                is_added = true;
            } else {
                has_tracked_lines = true;
            }
        }

        if is_untracked && !has_tracked_lines && !is_added {
            let clean = run_git_paths(root, &["clean", "-fd", "--"], &[rel_arg.to_path_buf()], "Discarded untracked file");
            if !clean.0 {
                let abs = if p.is_absolute() { p.clone() } else { root.join(rel_arg) };
                if abs.is_file() {
                    if let Err(e) = std::fs::remove_file(&abs) {
                        return (false, e.to_string());
                    }
                } else {
                    return clean;
                }
            }
            continue;
        }

        if is_added && !has_tracked_lines {
            let rm_res = run_git_paths(root, &["rm", "-f", "-r", "--"], &[rel_arg.to_path_buf()], "Discarded added file");
            if !rm_res.0 {
                let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[rel_arg.to_path_buf()], "Discarded");
                let abs = if p.is_absolute() { p.clone() } else { root.join(rel_arg) };
                if abs.is_file() {
                    let _ = std::fs::remove_file(&abs);
                }
            }
            continue;
        }

        let res = run_git_paths(root, &["restore", "--staged", "--worktree", "--"], &[rel_arg.to_path_buf()], "Discarded changes");
        if !res.0 {
            let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[rel_arg.to_path_buf()], "Reset");
            let co = run_git_paths(root, &["checkout", "--"], &[rel_arg.to_path_buf()], "Discarded changes");
            if !co.0 {
                return co;
            }
        }
        if is_untracked {
            let _ = run_git_paths(root, &["clean", "-fd", "--"], &[rel_arg.to_path_buf()], "Discarded untracked changes");
        }
    }
    (true, "Discarded changes".to_string())
}

fn first_remote_name(root: &Path) -> Option<String> {
    let out = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["remote"])
        .creation_flags_no_window()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut first: Option<String> = None;
    for line in text.lines() {
        let name = line.trim();
        if name.is_empty() {
            continue;
        }
        if name == "origin" {
            return Some("origin".to_string());
        }
        if first.is_none() {
            first = Some(name.to_string());
        }
    }
    first
}

fn read_remote_web_url(root: &Path) -> Option<String> {
    let remote = first_remote_name(root)?;
    let out = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["remote", "get-url", &remote])
        .creation_flags_no_window()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    remote_to_web_url(raw.trim())
}

pub fn remote_to_web_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let https = if let Some(rest) = trimmed
        .strip_prefix("git+ssh://")
        .or_else(|| trimmed.strip_prefix("ssh://"))
    {
        let without_user = rest.rsplit_once('@').map(|(_, rhs)| rhs).unwrap_or(rest);
        let (host_port, path) = without_user.split_once('/')?;
        let host = host_port.split(':').next().unwrap_or(host_port);
        if host.is_empty() || path.is_empty() {
            return None;
        }
        format!("https://{host}/{path}")
    } else if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{path}")
    } else if let Some(rest) = trimmed.strip_prefix("https://").or_else(|| trimmed.strip_prefix("http://")) {
        let (scheme, after_scheme) = if trimmed.starts_with("https://") {
            ("https://", rest)
        } else {
            ("http://", rest)
        };
        let (authority, path_opt) = match after_scheme.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (after_scheme, None),
        };
        let clean_auth = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        match path_opt {
            Some(p) if !p.is_empty() => format!("{scheme}{clean_auth}/{p}"),
            _ => format!("{scheme}{clean_auth}"),
        }
    } else {
        return None;
    };
    Some(https.strip_suffix(".git").unwrap_or(&https).to_string())
}

fn read_stash_count(root: &Path) -> usize {
    let stash_log = root.join(".git").join("logs").join("refs").join("stash");
    if let Ok(content) = std::fs::read_to_string(&stash_log) {
        return content.lines().filter(|l| !l.trim().is_empty()).count();
    }
    if root.join(".git").is_file() {
        if let Ok(out) = git_cmd()
            .arg("-C")
            .arg(root)
            .args(["stash", "list"])
            .creation_flags_no_window()
            .output()
        {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count();
            }
        }
    }
    0
}

fn run_git_diff_capped(root: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = git_cmd()
        .arg("-C")
        .arg(root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags_no_window()
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    const MAX_DIFF_BYTES: u64 = 2 * 1024 * 1024;
    let mut buf = Vec::new();
    let _ = (&mut stdout).take(MAX_DIFF_BYTES).read_to_end(&mut buf);
    drop(stdout);
    let _ = child.kill();
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    if !ok && buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn load_working_tree_diffs(
    root: &Path,
    entries: &[(PathBuf, GitFileState, bool, bool)],
) -> Vec<GitWorkingFileDiff> {
    let mut unstaged_map: HashMap<String, GitCommitFileDiff> = HashMap::new();
    let mut staged_map: HashMap<String, GitCommitFileDiff> = HashMap::new();

    if entries.iter().any(|(_, st, _, is_un)| *is_un && *st != GitFileState::Untracked) {
        if let Some(text) = run_git_diff_capped(
            root,
            &["-c", "core.quotepath=false", "diff", "--no-color", "-U3"],
        ) {
            let (files, _, _) = parse_commit_patch_files(&text);
            for f in files {
                unstaged_map.insert(f.path.replace('\\', "/"), f);
            }
        }
    }

    if entries.iter().any(|(_, _, is_st, _)| *is_st) {
        if let Some(text) = run_git_diff_capped(
            root,
            &["-c", "core.quotepath=false", "diff", "--staged", "--no-color", "-U3"],
        ) {
            let (files, _, _) = parse_commit_patch_files(&text);
            for f in files {
                staged_map.insert(f.path.replace('\\', "/"), f);
            }
        }
    }

    let mut out = Vec::with_capacity(entries.len());
    for (full_path, state, is_staged, is_unstaged) in entries {
        let rel_path = strip_prefix_ci(full_path, root)
            .unwrap_or(full_path)
            .to_string_lossy()
            .replace('\\', "/");

        let (lines, split_rows, additions, deletions, is_binary) = if *state == GitFileState::Untracked {
            let ls = read_untracked_diff_lines(full_path);
            let sr = build_split_diff_rows(&ls);
            let adds = ls.iter().filter(|l| l.kind == DiffLineKind::Add).count();
            let bin = ls.iter().any(|l| l.text.contains("Binary"));
            (ls, sr, adds, 0, bin)
        } else if *state == GitFileState::Conflict {
            let ls = read_conflict_preview_lines(root, full_path);
            let sr = build_split_diff_rows(&ls);
            let adds = ls.iter().filter(|l| l.kind == DiffLineKind::Add).count();
            let dels = ls.iter().filter(|l| l.kind == DiffLineKind::Del).count();
            (ls, sr, adds, dels, false)
        } else {
            match (unstaged_map.get(&rel_path), staged_map.get(&rel_path)) {
                (Some(u), Some(s)) => {
                    let mut combined = Vec::with_capacity(s.lines.len() + u.lines.len() + 2);
                    combined.push(DiffLine {
                        kind: DiffLineKind::Meta,
                        old_line: None,
                        new_line: None,
                        text: "Staged changes".to_string(),
                    });
                    combined.extend(s.lines.iter().cloned());
                    combined.push(DiffLine {
                        kind: DiffLineKind::Meta,
                        old_line: None,
                        new_line: None,
                        text: "Unstaged changes".to_string(),
                    });
                    combined.extend(u.lines.iter().cloned());
                    let sr = build_split_diff_rows(&combined);
                    (
                        combined,
                        sr,
                        s.additions + u.additions,
                        s.deletions + u.deletions,
                        s.is_binary || u.is_binary,
                    )
                }
                (Some(u), None) => (u.lines.clone(), u.split_rows.clone(), u.additions, u.deletions, u.is_binary),
                (None, Some(s)) => (s.lines.clone(), s.split_rows.clone(), s.additions, s.deletions, s.is_binary),
                (None, None) => (Vec::new(), Vec::new(), 0, 0, false),
            }
        };

        out.push(GitWorkingFileDiff {
            path: full_path.clone(),
            rel_path,
            badge: *state,
            is_staged: *is_staged,
            is_unstaged: *is_unstaged,
            additions,
            deletions,
            is_binary,
            lines,
            split_rows,
        });
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

fn load_diff(root: &Path, path: &Path, staged: bool) -> (bool, Vec<DiffLine>) {
    let rel = strip_prefix_ci(path, root).unwrap_or(path);
    if !staged {
        if let Ok(st_out) = git_cmd()
            .arg("-C")
            .arg(root)
            .args(["status", "--porcelain", "--"])
            .arg(rel)
            .creation_flags_no_window()
            .output()
        {
            let st_str = String::from_utf8_lossy(&st_out.stdout);
            if st_str.lines().any(|l| l.starts_with("?? ")) {
                return (false, read_untracked_diff_lines(path));
            }
            if st_str.lines().any(|l| {
                matches!(
                    l.get(0..2),
                    Some("UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD")
                )
            }) {
                return (false, read_conflict_preview_lines(root, path));
            }
        }
    }

    let lines = run_git_diff_lines(root, rel, staged);
    if !lines.is_empty() {
        return (staged, lines);
    }
    let alt = !staged;
    let alt_lines = run_git_diff_lines(root, rel, alt);
    if !alt_lines.is_empty() {
        return (alt, alt_lines);
    }
    (staged, Vec::new())
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32)> {
    let rest = line.strip_prefix("@@")?.trim_start();
    let minus_part = rest.strip_prefix('-')?;
    let old_digits = minus_part.split([',', ' ']).next()?;
    let old_start = old_digits.parse::<u32>().ok()?;
    let plus_pos = minus_part.find('+')?;
    let plus_part = &minus_part[plus_pos + 1..];
    let new_digits = plus_part.split([',', ' ']).next()?;
    let new_start = new_digits.parse::<u32>().ok()?;
    Some((old_start, new_start))
}

fn parse_patch_lines<'a, I>(lines: I, cap: usize) -> (Vec<DiffLine>, usize, usize, bool)
where
    I: Iterator<Item = &'a str>,
{
    let mut out = Vec::new();
    let mut in_hunk = false;
    let mut old_ln: u32 = 0;
    let mut new_ln: u32 = 0;
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut is_binary = false;

    for line in lines {
        if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            is_binary = true;
            out.push(DiffLine {
                kind: DiffLineKind::Meta,
                old_line: None,
                new_line: None,
                text: line.to_string(),
            });
            break;
        }
        if line.starts_with("@@") {
            in_hunk = true;
            if let Some((o, n)) = parse_hunk_header(line) {
                old_ln = o;
                new_ln = n;
            }
            if out.len() < cap {
                out.push(DiffLine {
                    kind: DiffLineKind::Hunk,
                    old_line: None,
                    new_line: None,
                    text: line.to_string(),
                });
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(body) = line.strip_prefix('+') {
            additions += 1;
            if out.len() < cap {
                out.push(DiffLine {
                    kind: DiffLineKind::Add,
                    old_line: None,
                    new_line: Some(new_ln),
                    text: body.to_string(),
                });
            }
            new_ln = new_ln.saturating_add(1);
        } else if let Some(body) = line.strip_prefix('-') {
            deletions += 1;
            if out.len() < cap {
                out.push(DiffLine {
                    kind: DiffLineKind::Del,
                    old_line: Some(old_ln),
                    new_line: None,
                    text: body.to_string(),
                });
            }
            old_ln = old_ln.saturating_add(1);
        } else if line.starts_with('\\') {
            if out.len() < cap {
                out.push(DiffLine {
                    kind: DiffLineKind::Meta,
                    old_line: None,
                    new_line: None,
                    text: line.to_string(),
                });
            }
        } else {
            let body = line.strip_prefix(' ').unwrap_or(line);
            if out.len() < cap {
                out.push(DiffLine {
                    kind: DiffLineKind::Context,
                    old_line: Some(old_ln),
                    new_line: Some(new_ln),
                    text: body.to_string(),
                });
            }
            old_ln = old_ln.saturating_add(1);
            new_ln = new_ln.saturating_add(1);
        }
    }
    if out.len() >= cap {
        out.push(DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: format!("… diff truncated ({cap} lines shown)"),
        });
    }
    (out, additions, deletions, is_binary)
}

fn run_git_diff_lines(root: &Path, rel: &Path, staged: bool) -> Vec<DiffLine> {
    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).args(["diff", "--no-color", "-U3"]);
    if staged {
        cmd.arg("--staged");
    }
    cmd.arg("--").arg(rel);
    let Ok(out) = cmd.creation_flags_no_window().output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (lines, _, _, _) = parse_patch_lines(text.lines(), 180);
    lines
}

fn read_untracked_diff_lines(path: &Path) -> Vec<DiffLine> {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len == 0 {
        return vec![DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: "Empty untracked file".to_string(),
        }];
    }
    const CAP: u64 = 65536;
    let mut bytes = Vec::with_capacity((file_len.min(CAP)) as usize);
    if file.take(CAP).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let check_len = bytes.len().min(4096);
    if bytes[..check_len].contains(&0) {
        return vec![DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: "Binary file (untracked)".to_string(),
        }];
    }
    let text = String::from_utf8_lossy(&bytes);
    let raw_lines: Vec<&str> = text.lines().take(160).collect();
    let mut out = Vec::with_capacity(raw_lines.len() + 2);
    out.push(DiffLine {
        kind: DiffLineKind::Hunk,
        old_line: None,
        new_line: None,
        text: format!("@@ -0,0 +1,{} @@ untracked", raw_lines.len()),
    });
    for (i, l) in raw_lines.iter().enumerate() {
        out.push(DiffLine {
            kind: DiffLineKind::Add,
            old_line: None,
            new_line: Some((i + 1) as u32),
            text: (*l).to_string(),
        });
    }
    if file_len > CAP || text.lines().count() > 160 {
        out.push(DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: "… preview truncated".to_string(),
        });
    }
    out
}

fn parse_ref_decorations(raw: &str) -> Vec<GitRefBadge> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(target) = p.strip_prefix("HEAD -> ") {
            out.push(GitRefBadge {
                name: target.trim().to_string(),
                kind: GitRefKind::Head,
            });
        } else if p == "HEAD" {
            out.push(GitRefBadge {
                name: "HEAD".to_string(),
                kind: GitRefKind::Head,
            });
        } else if let Some(tag_name) = p.strip_prefix("tag: ") {
            out.push(GitRefBadge {
                name: tag_name.trim().to_string(),
                kind: GitRefKind::Tag,
            });
        } else if p.contains('/') {
            if !p.ends_with("/HEAD") {
                out.push(GitRefBadge {
                    name: p.to_string(),
                    kind: GitRefKind::Remote,
                });
            }
        } else {
            out.push(GitRefBadge {
                name: p.to_string(),
                kind: GitRefKind::Branch,
            });
        }
    }
    out
}

pub fn assign_graph_lanes(commits: &mut [GitHistoryEntry]) -> usize {
    let mut lanes: Vec<Option<(String, usize)>> = Vec::new();
    let mut next_color: usize = 0;
    let mut max_lanes: usize = 1;

    for c in commits.iter_mut() {
        let matched: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| match slot {
                Some((sha, _)) if sha == &c.full_sha => Some(i),
                _ => None,
            })
            .collect();

        let mut pass_lanes = Vec::new();
        let mut in_edges = Vec::new();

        let (node_lane, node_color) = if let Some(&first) = matched.first() {
            let col = lanes[first].as_ref().map(|x| x.1).unwrap_or(0);
            for (idx, slot) in lanes.iter().enumerate() {
                if let Some((sha, scol)) = slot {
                    if sha == &c.full_sha {
                        in_edges.push(GitGraphEdge {
                            from_lane: idx,
                            to_lane: first,
                            color_idx: *scol,
                        });
                    } else {
                        pass_lanes.push((idx, *scol));
                    }
                }
            }
            for idx in matched {
                lanes[idx] = None;
            }
            lanes[first] = None;
            (first, col)
        } else {
            for (idx, slot) in lanes.iter().enumerate() {
                if let Some((_, scol)) = slot {
                    pass_lanes.push((idx, *scol));
                }
            }
            let col = next_color;
            next_color = next_color.wrapping_add(1);
            let idx = if let Some(free) = lanes.iter().position(|s| s.is_none()) {
                free
            } else {
                lanes.push(None);
                lanes.len() - 1
            };
            (idx, col)
        };

        let mut out_edges = Vec::new();
        if let Some(first_parent) = c.parents.first() {
            if let Some(existing) = lanes
                .iter()
                .position(|s| s.as_ref().is_some_and(|(sha, _)| sha == first_parent))
            {
                let target_col = lanes[existing].as_ref().map(|x| x.1).unwrap_or(node_color);
                out_edges.push(GitGraphEdge {
                    from_lane: node_lane,
                    to_lane: existing,
                    color_idx: target_col,
                });
            } else {
                lanes[node_lane] = Some((first_parent.clone(), node_color));
                out_edges.push(GitGraphEdge {
                    from_lane: node_lane,
                    to_lane: node_lane,
                    color_idx: node_color,
                });
            }

            for p in c.parents.iter().skip(1) {
                if let Some(existing) = lanes
                    .iter()
                    .position(|s| s.as_ref().is_some_and(|(sha, _)| sha == p))
                {
                    let target_col = lanes[existing].as_ref().map(|x| x.1).unwrap_or(node_color);
                    out_edges.push(GitGraphEdge {
                        from_lane: node_lane,
                        to_lane: existing,
                        color_idx: target_col,
                    });
                } else {
                    let b_col = next_color;
                    next_color = next_color.wrapping_add(1);
                    let target_lane = if let Some(free) = lanes.iter().position(|s| s.is_none()) {
                        lanes[free] = Some((p.clone(), b_col));
                        free
                    } else {
                        lanes.push(Some((p.clone(), b_col)));
                        lanes.len() - 1
                    };
                    out_edges.push(GitGraphEdge {
                        from_lane: node_lane,
                        to_lane: target_lane,
                        color_idx: b_col,
                    });
                }
            }
        }

        while lanes.last().is_some_and(|s| s.is_none()) {
            lanes.pop();
        }
        max_lanes = max_lanes.max(lanes.len()).max(node_lane + 1);

        c.lane = node_lane;
        c.color_idx = node_color;
        c.pass_lanes = pass_lanes;
        c.in_edges = in_edges;
        c.out_edges = out_edges;
    }

    max_lanes
}

fn read_commit_history(root: &Path, limit: usize) -> (Vec<GitHistoryEntry>, usize) {
    let lim_str = limit.clamp(20, 2000).to_string();
    let Ok(out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=false",
            "log",
            "--all",
            "--topo-order",
            "--decorate=short",
            "--date=format:%d %b %Y %H:%M",
            "-n",
            &lim_str,
            "--format=__VELUM_HIST__%H%x00%h%x00%P%x00%an%x00%ae%x00%cd%x00%cr%x00%D%x00%s",
        ])
        .creation_flags_no_window()
        .output()
    else {
        return (Vec::new(), 1);
    };
    if !out.status.success() {
        return (Vec::new(), 1);
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in text.lines() {
        let Some(payload) = line.strip_prefix("__VELUM_HIST__") else {
            continue;
        };
        let mut parts = payload.splitn(9, '\0');
        let full_sha = parts.next().unwrap_or("").trim().to_string();
        if full_sha.is_empty() {
            continue;
        }
        let short_sha = parts.next().unwrap_or("").trim().to_string();
        let parents_raw = parts.next().unwrap_or("");
        let parents: Vec<String> = parents_raw
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        let author = parts.next().unwrap_or("").trim().to_string();
        let email = parts.next().unwrap_or("").trim().to_string();
        let date_fmt = parts.next().unwrap_or("").trim().to_string();
        let rel_time = parts.next().unwrap_or("").trim().to_string();
        let refs_raw = parts.next().unwrap_or("");
        let subject = parts.next().unwrap_or("").trim().to_string();
        let refs = parse_ref_decorations(refs_raw);
        entries.push(GitHistoryEntry {
            full_sha,
            short_sha,
            parents,
            author,
            email,
            date_fmt,
            rel_time,
            subject,
            refs,
            ..Default::default()
        });
    }

    let max_lanes = assign_graph_lanes(&mut entries);
    (entries, max_lanes)
}

fn read_commit_detail(root: &Path, sha: &str) -> Option<GitCommitDetail> {
    use std::io::Read;
    use std::process::Stdio;
    let sha_trimmed = sha.trim();
    if sha_trimmed.is_empty() || sha_trimmed.starts_with('-') {
        return None;
    }
    let mut cmd = git_cmd();
    cmd.arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=false",
            "show",
            "-m",
            "--first-parent",
            "--no-color",
            "-U3",
            "--decorate=short",
            "--date=format:%d %b %Y %H:%M",
            "--format=__VELUM_DET__%H%x00%h%x00%P%x00%an%x00%ae%x00%cd%x00%cr%x00%D%x00%s%x00%b%x00",
            sha_trimmed,
            "--",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.creation_flags_no_window().spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    const MAX_BYTES: u64 = 2 * 1024 * 1024;
    let mut buf = Vec::new();
    let _ = (&mut stdout).take(MAX_BYTES).read_to_end(&mut buf);
    drop(stdout);
    let _ = child.kill();
    let _ = child.wait();
    if buf.is_empty() {
        return None;
    }

    let raw = String::from_utf8_lossy(&buf);
    let hdr_payload = raw
        .trim_start()
        .strip_prefix("__VELUM_DET__")
        .unwrap_or(raw.as_ref());
    let mut parts = hdr_payload.splitn(11, '\0');
    let full_sha = parts.next().unwrap_or(sha_trimmed).trim().to_string();
    let short_sha = parts.next().unwrap_or("").trim().to_string();
    let parents: Vec<String> = parts
        .next()
        .unwrap_or("")
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let author = parts.next().unwrap_or("").trim().to_string();
    let email = parts.next().unwrap_or("").trim().to_string();
    let date_fmt = parts.next().unwrap_or("").trim().to_string();
    let rel_time = parts.next().unwrap_or("").trim().to_string();
    let refs = parse_ref_decorations(parts.next().unwrap_or(""));
    let subject = parts.next().unwrap_or("").trim().to_string();
    let body = parts.next().unwrap_or("").trim().to_string();
    let patch_block = parts.next().unwrap_or("");

    let (files, additions, deletions) = parse_commit_patch_files(patch_block);
    Some(GitCommitDetail {
        full_sha,
        short_sha,
        parents,
        author,
        email,
        date_fmt,
        rel_time,
        refs,
        subject,
        body,
        additions,
        deletions,
        files,
    })
}

fn parse_commit_patch_files(patch: &str) -> (Vec<GitCommitFileDiff>, usize, usize) {
    let mut files = Vec::new();
    let mut total_add = 0usize;
    let mut total_del = 0usize;
    let mut total_lines = 0usize;
    const MAX_TOTAL_LINES: usize = 650;
    const MAX_FILES: usize = 80;

    let mut cur_header: Vec<&str> = Vec::new();
    let mut cur_path: Option<String> = None;

    let flush_file = |files: &mut Vec<GitCommitFileDiff>,
                      total_add: &mut usize,
                      total_del: &mut usize,
                      total_lines: &mut usize,
                      path: Option<String>,
                      block: &mut Vec<&str>| {
        let Some(path) = path else {
            block.clear();
            return;
        };
        if files.len() >= MAX_FILES {
            block.clear();
            return;
        }
        let mut badge = GitFileState::Modified;
        for &l in block.iter() {
            if l.starts_with("new file mode ") {
                badge = GitFileState::Added;
                break;
            } else if l.starts_with("deleted file mode ") {
                badge = GitFileState::Deleted;
                break;
            } else if l.starts_with("rename from ") || l.starts_with("similarity index ") {
                badge = GitFileState::Renamed;
            }
        }
        let rem_cap = MAX_TOTAL_LINES.saturating_sub(*total_lines).clamp(8, 220);
        let (lines, adds, dels, is_binary) = parse_patch_lines(block.iter().copied(), rem_cap);
        let split_rows = build_split_diff_rows(&lines);
        *total_add += adds;
        *total_del += dels;
        *total_lines += lines.len();
        files.push(GitCommitFileDiff {
            path,
            badge,
            additions: adds,
            deletions: dels,
            is_binary,
            lines,
            split_rows,
        });
        block.clear();
    };

    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush_file(
                &mut files,
                &mut total_add,
                &mut total_del,
                &mut total_lines,
                cur_path.take(),
                &mut cur_header,
            );
            cur_path = Some(extract_diff_git_path(rest));
            cur_header.push(line);
        } else if cur_path.is_some() {
            cur_header.push(line);
        }
    }
    flush_file(
        &mut files,
        &mut total_add,
        &mut total_del,
        &mut total_lines,
        cur_path.take(),
        &mut cur_header,
    );

    (files, total_add, total_del)
}

fn extract_diff_git_path(rest: &str) -> String {
    if let Some(idx) = rest.rfind(" b/") {
        return rest[idx + 3..].trim_matches('"').to_string();
    }
    rest.split_whitespace()
        .last()
        .map(|s| s.trim_start_matches("b/").trim_matches('"').to_string())
        .unwrap_or_else(|| rest.to_string())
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

fn run_git_commit(root: &Path, message: &str, stage_all: bool, amend: bool) -> (bool, String) {
    use std::io::Write;
    use std::process::Stdio;

    let trimmed = message.trim();
    if trimmed.is_empty() {
        return (false, "Enter a commit message".to_string());
    }
    if stage_all {
        let st = run_git_action(root, &["add", "-A"], "Staged all changes");
        if !st.0 {
            return st;
        }
    }
    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).arg("commit");
    if amend {
        cmd.arg("--amend");
    }
    cmd.args(["-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags_no_window();
    let Ok(mut child) = cmd.spawn() else {
        return (false, "Failed to launch git commit".to_string());
    };
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(trimmed.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return (false, format!("Failed to write commit message: {e}"));
        }
    }
    match child.wait_with_output() {
        Ok(o) if o.status.success() => (
            true,
            if amend {
                "Amended commit".to_string()
            } else {
                "Committed changes".to_string()
            },
        ),
        Ok(o) => {
            let err = first_err_line(&o.stderr);
            if err == "Git command failed" {
                (false, first_err_line(&o.stdout))
            } else {
                (false, err)
            }
        }
        Err(e) => (false, e.to_string()),
    }
}

fn run_git_push(root: &Path) -> (bool, String) {
    let has_upstream = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
        .creation_flags_no_window()
        .output()
        .is_ok_and(|o| o.status.success());
    if has_upstream {
        return run_git_action(root, &["push"], "Pushed commits");
    }
    let Some(remote) = first_remote_name(root) else {
        return (false, "No remote configured for this repository".to_string());
    };
    let branch_out = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["symbolic-ref", "--short", "HEAD"])
        .creation_flags_no_window()
        .output();
    let Ok(bo) = branch_out else {
        return (false, "Could not inspect HEAD branch".to_string());
    };
    let branch = String::from_utf8_lossy(&bo.stdout).trim().to_string();
    if !bo.status.success() || branch.is_empty() || branch.starts_with('-') {
        return (false, "Cannot push from detached HEAD without upstream".to_string());
    }
    run_git_action(
        root,
        &["push", "-u", &remote, "--", &branch],
        &format!("Pushed {branch} -> {remote}"),
    )
}

fn run_git_checkout(root: &Path, branch: &str, create: bool, is_remote: bool) -> (bool, String) {
    let b = branch.trim();
    if b.is_empty() || b.starts_with('-') || b.contains('\0') {
        return (false, "Invalid branch name".to_string());
    }
    if create {
        return run_git_action(root, &["checkout", "-b", b], &format!("Created branch {b}"));
    }
    if is_remote {
        if let Some((_, local_name)) = b.split_once('/') {
            let local_ref = format!("refs/heads/{local_name}");
            let local_exists = git_cmd()
                .arg("-C")
                .arg(root)
                .args(["rev-parse", "--verify", "--quiet", &local_ref])
                .creation_flags_no_window()
                .output()
                .is_ok_and(|o| o.status.success());
            if local_exists {
                return run_git_action(
                    root,
                    &["checkout", local_name],
                    &format!("Switched to {local_name}"),
                );
            }
            return run_git_action(
                root,
                &["checkout", "--track", b],
                &format!("Tracking {local_name} from {b}"),
            );
        }
    }
    run_git_action(root, &["checkout", b], &format!("Switched to {b}"))
}

fn first_err_line(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Git command failed")
        .to_string()
}

pub fn author_avatar_key(email: &str, name: &str) -> String {
    let em = email.trim().to_ascii_lowercase();
    if !em.is_empty() {
        em
    } else {
        name.trim().to_ascii_lowercase()
    }
}

fn avatar_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Velum").join("avatars"))
}

fn sanitize_avatar_filename(key: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut prefix = String::with_capacity(28);
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        if prefix.len() < 24 {
            let ch = b as char;
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                prefix.push(ch);
            } else {
                prefix.push('_');
            }
        }
    }
    format!("{prefix}_{h:016x}")
}

fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || bytes.len() > 2 * 1024 * 1024 {
        return false;
    }
    let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let is_jpg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    let is_webp = bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    is_png || is_jpg || is_webp
}

fn extract_github_owner_repo(remote_web_url: &str) -> Option<(&str, &str)> {
    let rest = remote_web_url
        .trim()
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .or_else(|| remote_web_url.trim().trim_end_matches('/').strip_prefix("http://github.com/"))?;
    let mut parts = rest.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some((owner, repo))
}

fn infer_github_avatar_url(email: &str, name: &str) -> Option<String> {
    let em = email.trim();
    if let Some(local) = em.strip_suffix("@users.noreply.github.com") {
        if let Some((id_str, _login)) = local.split_once('+') {
            if !id_str.is_empty() && id_str.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("https://avatars.githubusercontent.com/u/{id_str}?s=64&v=4"));
            }
        }
        if !local.is_empty() {
            return Some(format!("https://github.com/{local}.png?size=64"));
        }
    }
    let nm = name.trim();
    if !nm.is_empty()
        && nm.len() <= 39
        && nm.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Some(format!("https://github.com/{nm}.png?size=64"));
    }
    None
}

fn http_get_bytes(url: &str, is_api_json: bool) -> Option<Vec<u8>> {
    if !url.starts_with("https://") {
        return None;
    }
    let mut cmd = Command::new("curl.exe");
    cmd.args(["-fsSL", "--max-time", "5", "-A", "Velum"]);
    if is_api_json {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    cmd.arg("--").arg(url);
    let out = cmd.creation_flags_no_window().output().ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn extract_json_field_backward(window: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let idx = window.rfind(&pat)?;
    let after_key = window[idx + pat.len()..].trim_start();
    let after_colon = after_key.strip_prefix(':')?.trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

pub fn extract_github_commit_avatars(json: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let needle = "\"avatar_url\"";
    let mut pos = 0usize;
    while let Some(rel) = json[pos..].find(needle) {
        let after_key = pos + rel + needle.len();
        let trimmed = json[after_key..].trim_start();
        let Some(after_colon) = trimmed.strip_prefix(':') else {
            pos = after_key;
            continue;
        };
        let after_ws = after_colon.trim_start();
        let Some(after_quote) = after_ws.strip_prefix('"') else {
            pos = after_key;
            continue;
        };
        let val_start = json.len() - after_quote.len();
        let Some(rel_end) = json[val_start..].find('"') else {
            break;
        };
        let avatar_url = &json[val_start..val_start + rel_end];
        if avatar_url.starts_with("https://") {
            let mut lookback_start = pos.saturating_add(rel).saturating_sub(1400);
            while lookback_start < pos + rel && !json.is_char_boundary(lookback_start) {
                lookback_start += 1;
            }
            let win = &json[lookback_start..pos + rel];
            let author_key = win.rfind("\"author\":");
            let committer_key = win.rfind("\"committer\":");
            let is_committer_avatar = match (author_key, committer_key) {
                (Some(a), Some(c)) => c > a,
                (None, Some(_)) => true,
                _ => false,
            };
            if !is_committer_avatar {
                let email = extract_json_field_backward(win, "email").unwrap_or_default();
                let name = extract_json_field_backward(win, "name").unwrap_or_default();
                if !email.is_empty() || !name.is_empty() {
                    out.push((email, name, avatar_url.to_string()));
                }
            }
        }
        pos = val_start + rel_end + 1;
    }
    out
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

    #[test]
    fn remote_to_web_url_normalizes_ssh_and_https() {
        assert_eq!(
            remote_to_web_url("git@github.com:unt1tle/Velum.git").as_deref(),
            Some("https://github.com/unt1tle/Velum")
        );
        assert_eq!(
            remote_to_web_url("https://github.com/unt1tle/Velum.git/").as_deref(),
            Some("https://github.com/unt1tle/Velum")
        );
        assert_eq!(
            remote_to_web_url("ssh://git@gitlab.com/team/app.git").as_deref(),
            Some("https://gitlab.com/team/app")
        );
        assert_eq!(remote_to_web_url("   "), None);
    }

    #[test]
    fn graph_lanes_handle_branch_and_merge() {
        let mut entries = vec![
            GitHistoryEntry {
                full_sha: "c4".into(),
                parents: vec!["c3".into(), "c2".into()],
                ..Default::default()
            },
            GitHistoryEntry {
                full_sha: "c3".into(),
                parents: vec!["c1".into()],
                ..Default::default()
            },
            GitHistoryEntry {
                full_sha: "c2".into(),
                parents: vec!["c1".into()],
                ..Default::default()
            },
            GitHistoryEntry {
                full_sha: "c1".into(),
                parents: vec![],
                ..Default::default()
            },
        ];
        let max_lanes = assign_graph_lanes(&mut entries);
        assert!(max_lanes >= 2);
        assert!(entries[0].in_edges.is_empty());
        assert_eq!(entries[0].lane, 0);
        assert_eq!(entries[0].out_edges.len(), 2);
        assert_eq!(entries[2].lane, 1);
        assert_eq!(entries[2].out_edges.len(), 1);
        assert_eq!(entries[2].out_edges[0].from_lane, 1);
        assert_eq!(entries[2].out_edges[0].to_lane, 0);
        assert_eq!(entries[3].lane, 0);
    }

    #[test]
    fn parse_patch_tracks_line_numbers() {
        let patch = "diff --git a/src/main.rs b/src/main.rs\nindex 111..222 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -10,3 +10,3 @@ fn main()\n let a = 1;\n-let b = 2;\n+let b = 3;\n let c = 4;\n";
        let (files, add, del) = parse_commit_patch_files(patch);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src/main.rs");
        assert_eq!(add, 1);
        assert_eq!(del, 1);
        assert_eq!(files[0].lines[1].old_line, Some(10));
        assert_eq!(files[0].lines[1].new_line, Some(10));
        assert_eq!(files[0].lines[2].kind, DiffLineKind::Del);
        assert_eq!(files[0].lines[2].old_line, Some(11));
        assert_eq!(files[0].lines[2].new_line, None);
        assert_eq!(files[0].lines[3].kind, DiffLineKind::Add);
        assert_eq!(files[0].lines[3].old_line, None);
        assert_eq!(files[0].lines[3].new_line, Some(11));
    }

    #[test]
    fn changed_files_tree_nests_folders() {
        let files = vec![
            GitCommitFileDiff {
                path: "src/hooks/useGame.js".into(),
                badge: GitFileState::Modified,
                additions: 1,
                deletions: 0,
                is_binary: false,
                lines: vec![],
                split_rows: vec![],
            },
            GitCommitFileDiff {
                path: "src/lib/direct.js".into(),
                badge: GitFileState::Added,
                additions: 5,
                deletions: 0,
                is_binary: false,
                lines: vec![],
                split_rows: vec![],
            },
        ];
        let rows = build_changed_files_tree(&files);
        assert_eq!(rows.len(), 5);
        assert!(rows[0].is_dir && rows[0].depth == 0 && rows[0].name == "src");
        assert!(rows[1].is_dir && rows[1].depth == 1 && rows[1].name == "hooks");
        assert!(!rows[2].is_dir && rows[2].depth == 2 && rows[2].name == "useGame.js");
        assert!(rows[3].is_dir && rows[3].depth == 1 && rows[3].name == "lib");
        assert!(!rows[4].is_dir && rows[4].depth == 2 && rows[4].name == "direct.js");
    }

    #[test]
    fn extract_github_commit_avatars_parses_email_and_avatar() {
        let sample = r#"[{"sha":"abc","commit":{"author":{"name":"unt1tle","email":"u@example.com"}},"author":{"login":"unt1tle","avatar_url":"https://avatars.githubusercontent.com/u/42?v=4"}}]"#;
        let res = extract_github_commit_avatars(sample);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].0, "u@example.com");
        assert_eq!(res[0].1, "unt1tle");
        assert_eq!(res[0].2, "https://avatars.githubusercontent.com/u/42?v=4");
    }

    #[test]
    fn split_diff_pairs_deletions_and_additions() {
        let lines = vec![
            DiffLine { kind: DiffLineKind::Hunk, old_line: None, new_line: None, text: "@@ -1,3 +1,4 @@".into() },
            DiffLine { kind: DiffLineKind::Context, old_line: Some(1), new_line: Some(1), text: "a".into() },
            DiffLine { kind: DiffLineKind::Del, old_line: Some(2), new_line: None, text: "old".into() },
            DiffLine { kind: DiffLineKind::Add, old_line: None, new_line: Some(2), text: "new1".into() },
            DiffLine { kind: DiffLineKind::Add, old_line: None, new_line: Some(3), text: "new2".into() },
        ];
        let rows = build_split_diff_rows(&lines);
        assert_eq!(rows.len(), 4);
        assert!(matches!(rows[0], SplitDiffRow::Hunk(_)));
        assert!(matches!(rows[1], SplitDiffRow::Pair { left: Some(_), right: Some(_) }));
        assert!(matches!(rows[2], SplitDiffRow::Pair { left: Some(_), right: Some(_) }));
        assert!(matches!(rows[3], SplitDiffRow::Pair { left: None, right: Some(_) }));
    }

    #[test]
    fn stage_unstage_stash_and_discard_work_cleanly() {
        let dir = std::env::temp_dir().join(format!("velum_git_ops_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _ = run_git_action(&dir, &["init"], "init");
        let _ = run_git_action(&dir, &["config", "user.email", "t@example.com"], "email");
        let _ = run_git_action(&dir, &["config", "user.name", "Tester"], "name");
        let tracked = dir.join("tracked.txt");
        std::fs::write(&tracked, "v1\n").unwrap();
        assert!(run_git_paths(&dir, &["add", "-A", "--"], &[tracked.clone()], "add").0);
        assert!(run_git_action(&dir, &["commit", "-m", "init"], "commit").0);

        std::fs::write(&tracked, "v2\n").unwrap();
        let untracked = dir.join("untracked.txt");
        std::fs::write(&untracked, "new\n").unwrap();

        assert!(run_git_paths(&dir, &["add", "-A", "--"], &[dir.clone()], "stage all").0);
        assert!(has_working_changes(&dir));
        assert!(run_git_paths(&dir, &["restore", "--staged", "--"], &[dir.clone()], "unstage all").0);

        assert!(run_git_action(&dir, &["stash", "push", "-u", "-m", "Velum stash"], "stash").0);
        assert!(!has_working_changes(&dir));
        assert!(!untracked.exists());
        assert!(run_git_action(&dir, &["stash", "pop"], "pop").0);
        assert!(has_working_changes(&dir));
        assert!(untracked.exists());

        assert!(discard_git_paths(&dir, &[untracked.clone(), tracked.clone()]).0);
        assert!(!untracked.exists());
        assert_eq!(std::fs::read_to_string(&tracked).unwrap().trim(), "v1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_web_url_strips_credentials_and_ssh_ports() {
        assert_eq!(
            remote_to_web_url("https://x-access-token:ghp_secret@github.com/user/repo.git").as_deref(),
            Some("https://github.com/user/repo")
        );
        assert_eq!(
            remote_to_web_url("ssh://git@github.com:22/user/repo.git").as_deref(),
            Some("https://github.com/user/repo")
        );
        assert_eq!(
            remote_to_web_url("git@github.com:user/repo.git").as_deref(),
            Some("https://github.com/user/repo")
        );
    }

    #[test]
    fn commit_amend_push_upstream_and_remote_checkout_work() {
        let base = std::env::temp_dir().join(format!("velum_git_flow_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bare = base.join("remote.git");
        let work = base.join("work");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();

        assert!(run_git_action(&bare, &["init", "--bare"], "init bare").0);
        assert!(run_git_action(&work, &["init"], "init work").0);
        let _ = run_git_action(&work, &["config", "user.email", "t@example.com"], "email");
        let _ = run_git_action(&work, &["config", "user.name", "Tester"], "name");
        let bare_str = bare.to_string_lossy().to_string();
        assert!(run_git_action(&work, &["remote", "add", "origin", &bare_str], "add origin").0);

        let f = work.join("README.md");
        std::fs::write(&f, "hello\n").unwrap();
        assert!(run_git_commit(&work, "feat: initial\n\nBody line", true, false).0);
        assert!(run_git_push(&work).0);

        std::fs::write(&f, "hello2\n").unwrap();
        assert!(run_git_commit(&work, "-flag-prefixed amend", true, true).0);

        assert!(run_git_checkout(&work, "feature-x", true, false).0);
        assert!(run_git_push(&work).0);
        let branches = list_branches(&work);
        assert!(branches.iter().any(|b| b.name == "origin/feature-x" && b.is_remote));
        assert!(run_git_checkout(&work, "main", false, false).0 || run_git_checkout(&work, "master", false, false).0);
        let _ = run_git_action(&work, &["branch", "-D", "feature-x"], "drop local feature-x");
        assert!(run_git_checkout(&work, "origin/feature-x", false, true).0);
        assert_eq!(read_head_branch_fast(&work), "feature-x");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn merge_conflict_resolve_continue_and_abort_work() {
        let base = std::env::temp_dir().join(format!("velum_git_merge_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        assert!(run_git_action(&base, &["init"], "init").0);
        let _ = run_git_action(&base, &["config", "user.email", "t@example.com"], "email");
        let _ = run_git_action(&base, &["config", "user.name", "Tester"], "name");
        let f = base.join("notes.txt");
        std::fs::write(&f, "header\r\nshared\r\nfooter\r\n").unwrap();
        assert!(run_git_commit(&base, "base", true, false).0);

        let default_branch = read_head_branch_fast(&base);
        assert!(run_git_checkout(&base, "feature", true, false).0);
        std::fs::write(&f, "header\r\nfrom-feature\r\nfooter\r\n").unwrap();
        assert!(run_git_commit(&base, "feature edit", true, false).0);

        assert!(run_git_checkout(&base, &default_branch, false, false).0);
        std::fs::write(&f, "header\r\nfrom-main\r\nfooter\r\n").unwrap();
        assert!(run_git_commit(&base, "main edit", true, false).0);

        let (ok, _msg) = run_git_merge_or_rebase(&base, "feature", false);
        assert!(!ok);
        let summary = read_repo_status(&base);
        assert_eq!(summary.operation, Some(GitInProgressOp::Merge));
        assert_eq!(summary.conflict_paths.len(), 1);

        let (cont_blocked, _) = run_git_op_continue(&base);
        assert!(!cont_blocked);

        let mut conflict = load_conflict_file(&base, &f);
        assert_eq!(conflict.chunks.len(), 1);
        assert!(conflict.crlf);
        conflict.chunks[0].choice = Some(ConflictChoice::Both);
        let resolved_bytes = build_resolved_conflict_bytes(&conflict).unwrap();
        let (wok, _) = write_conflict_and_stage(&base, &f, &resolved_bytes);
        assert!(wok);
        assert_eq!(
            std::fs::read(&f).unwrap(),
            b"header\r\nfrom-main\r\nfrom-feature\r\nfooter\r\n"
        );

        let (cok, _) = run_git_op_continue(&base);
        assert!(cok);
        let after = read_repo_status(&base);
        assert_eq!(after.operation, None);
        assert!(after.conflict_paths.is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rebase_conflict_abort_and_skip_work() {
        let base = std::env::temp_dir().join(format!("velum_git_rebase_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        assert!(run_git_action(&base, &["init"], "init").0);
        let _ = run_git_action(&base, &["config", "user.email", "t@example.com"], "email");
        let _ = run_git_action(&base, &["config", "user.name", "Tester"], "name");
        let f = base.join("app.txt");
        std::fs::write(&f, "v0\n").unwrap();
        assert!(run_git_commit(&base, "base", true, false).0);
        let default_branch = read_head_branch_fast(&base);

        assert!(run_git_checkout(&base, "topic", true, false).0);
        std::fs::write(&f, "topic\n").unwrap();
        assert!(run_git_commit(&base, "topic", true, false).0);

        assert!(run_git_checkout(&base, &default_branch, false, false).0);
        std::fs::write(&f, "main\n").unwrap();
        assert!(run_git_commit(&base, "main", true, false).0);

        assert!(run_git_checkout(&base, "topic", false, false).0);
        let (ok, _) = run_git_merge_or_rebase(&base, &default_branch, true);
        assert!(!ok);
        let summary = read_repo_status(&base);
        assert_eq!(summary.operation, Some(GitInProgressOp::Rebase));
        assert_eq!(summary.conflict_paths.len(), 1);

        let (aok, _) = run_git_op_abort(&base);
        assert!(aok);
        assert_eq!(read_repo_status(&base).operation, None);
        assert_eq!(std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n"), "topic\n");

        let (ok2, _) = run_git_merge_or_rebase(&base, &default_branch, true);
        assert!(!ok2);
        let (sok, _) = run_git_op_skip(&base);
        assert!(sok);
        assert_eq!(read_repo_status(&base).operation, None);
        assert_eq!(std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n"), "main\n");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn hunk_and_line_level_stage_unstage_discard_work() {
        let base = std::env::temp_dir().join(format!("velum_git_hunk_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        assert!(run_git_action(&base, &["init"], "init").0);
        let _ = run_git_action(&base, &["config", "user.email", "t@example.com"], "email");
        let _ = run_git_action(&base, &["config", "user.name", "Tester"], "name");
        let f = base.join("code.rs");
        let orig = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\n";
        std::fs::write(&f, orig).unwrap();
        assert!(run_git_commit(&base, "init", true, false).0);

        let edited = "l1_a\nl2_b\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14_end\nl15\n";
        std::fs::write(&f, edited).unwrap();

        let (st_line, msg_line) = apply_diff_patch(
            &base,
            &f,
            &DiffPatchAction {
                op: DiffPatchOp::Stage,
                from_staged_section: false,
                target: DiffPatchTarget::Lines { lines: vec![(0, 0), (0, 2)] },
            },
        );
        assert!(st_line, "{msg_line}");

        let staged_text = run_git_diff_capped(&base, &["diff", "--staged", "--no-color", "-U3"]).unwrap();
        assert!(staged_text.contains("-l1\n"));
        assert!(staged_text.contains("+l1_a\n"));
        assert!(!staged_text.contains("+l2_b\n"));
        assert!(!staged_text.contains("+l14_end\n"));

        let (un_line, msg_un) = apply_diff_patch(
            &base,
            &f,
            &DiffPatchAction {
                op: DiffPatchOp::Unstage,
                from_staged_section: true,
                target: DiffPatchTarget::Lines { lines: vec![(0, 0), (0, 2)] },
            },
        );
        assert!(un_line, "{msg_un}");
        assert_eq!(
            run_git_diff_capped(&base, &["diff", "--staged", "--no-color", "-U3"]).unwrap_or_default(),
            ""
        );

        let (st_hunk, msg_hunk) = apply_diff_patch(
            &base,
            &f,
            &DiffPatchAction {
                op: DiffPatchOp::Stage,
                from_staged_section: false,
                target: DiffPatchTarget::Hunk { hunk_ordinal: 1 },
            },
        );
        assert!(st_hunk, "{msg_hunk}");
        let staged_after_hunk = run_git_diff_capped(&base, &["diff", "--staged", "--no-color", "-U3"]).unwrap();
        assert!(staged_after_hunk.contains("+l14_end\n"));
        assert!(!staged_after_hunk.contains("+l1_a\n"));

        let (disc_hunk, msg_disc) = apply_diff_patch(
            &base,
            &f,
            &DiffPatchAction {
                op: DiffPatchOp::Discard,
                from_staged_section: false,
                target: DiffPatchTarget::Hunk { hunk_ordinal: 0 },
            },
        );
        assert!(disc_hunk, "{msg_disc}");
        assert_eq!(
            std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n"),
            "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14_end\nl15\n"
        );

        let uf = base.join("brand_new.txt");
        std::fs::write(&uf, "a\nb\nc\n").unwrap();
        let (st_new, msg_new) = apply_diff_patch(
            &base,
            &uf,
            &DiffPatchAction {
                op: DiffPatchOp::Stage,
                from_staged_section: false,
                target: DiffPatchTarget::Lines { lines: vec![(0, 0), (0, 2)] },
            },
        );
        assert!(st_new, "{msg_new}");
        let (un_new, msg_un_new) = apply_diff_patch(
            &base,
            &uf,
            &DiffPatchAction {
                op: DiffPatchOp::Unstage,
                from_staged_section: true,
                target: DiffPatchTarget::Lines { lines: vec![(0, 1)] },
            },
        );
        assert!(un_new, "{msg_un_new}");

        let _ = std::fs::remove_dir_all(&base);
    }
}

fn is_valid_branch_arg(branch: &str) -> bool {
    let b = branch.trim();
    !b.is_empty() && !b.starts_with('-') && !b.contains('\0')
}

fn count_unresolved_conflicts(root: &Path) -> usize {
    let Ok(out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["diff", "--name-only", "--diff-filter=U"])
        .creation_flags_no_window()
        .output()
    else {
        return 0;
    };
    if !out.status.success() {
        return 0;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

fn run_git_noninteractive(root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    git_cmd()
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .creation_flags_no_window()
        .output()
        .map_err(|e| e.to_string())
}

fn run_git_merge_or_rebase(root: &Path, branch: &str, rebase: bool) -> (bool, String) {
    let b = branch.trim();
    if !is_valid_branch_arg(b) {
        return (false, "Invalid branch name".to_string());
    }
    if rebase && detect_in_progress_op(root).is_some() {
        return (false, "Finish or abort the active operation first".to_string());
    }
    let verb = if rebase { "rebase" } else { "merge" };
    match run_git_noninteractive(root, &[verb, "--", b]) {
        Ok(o) if o.status.success() => (
            true,
            if rebase {
                format!("Rebased onto {b}")
            } else {
                format!("Merged {b}")
            },
        ),
        Ok(o) => {
            let conflicts = count_unresolved_conflicts(root);
            if conflicts > 0 || detect_in_progress_op(root).is_some() {
                (
                    false,
                    if rebase {
                        format!("Rebase stopped on {conflicts} conflict(s) — resolve to continue")
                    } else {
                        format!("Merge paused on {conflicts} conflict(s) — resolve to continue")
                    },
                )
            } else {
                let err = first_err_line(&o.stderr);
                if err == "Git command failed" {
                    (false, first_err_line(&o.stdout))
                } else {
                    (false, err)
                }
            }
        }
        Err(e) => (false, e),
    }
}

fn run_git_op_continue(root: &Path) -> (bool, String) {
    let Some(op) = detect_in_progress_op(root) else {
        return (false, "No merge or rebase in progress".to_string());
    };
    let conflicts = count_unresolved_conflicts(root);
    if conflicts > 0 {
        return (
            false,
            format!("Resolve {conflicts} conflicted file(s) before continuing"),
        );
    }
    match run_git_noninteractive(root, &[op.noun(), "--continue"]) {
        Ok(o) if o.status.success() => (true, format!("Completed {}", op.noun())),
        Ok(o) => {
            let next_conflicts = count_unresolved_conflicts(root);
            if next_conflicts > 0 {
                (
                    false,
                    format!("Stopped on {next_conflicts} new conflict(s)"),
                )
            } else {
                (false, first_err_line(&o.stderr))
            }
        }
        Err(e) => (false, e),
    }
}

fn run_git_op_abort(root: &Path) -> (bool, String) {
    let Some(op) = detect_in_progress_op(root) else {
        return (false, "No merge or rebase in progress".to_string());
    };
    match run_git_noninteractive(root, &[op.noun(), "--abort"]) {
        Ok(o) if o.status.success() => (true, format!("Aborted {}", op.noun())),
        Ok(o) => (false, first_err_line(&o.stderr)),
        Err(e) => (false, e),
    }
}

fn run_git_op_skip(root: &Path) -> (bool, String) {
    let Some(op) = detect_in_progress_op(root) else {
        return (false, "No operation in progress".to_string());
    };
    if op == GitInProgressOp::Merge {
        return (false, "Merge cannot be skipped — resolve or abort".to_string());
    }
    match run_git_noninteractive(root, &[op.noun(), "--skip"]) {
        Ok(o) if o.status.success() => (true, format!("Skipped commit in {}", op.noun())),
        Ok(o) => {
            let next_conflicts = count_unresolved_conflicts(root);
            if next_conflicts > 0 {
                (false, format!("Next commit has {next_conflicts} conflict(s)"))
            } else {
                (false, first_err_line(&o.stderr))
            }
        }
        Err(e) => (false, e),
    }
}

fn load_conflict_file(root: &Path, path: &Path) -> GitConflictFile {
    let rel_path = strip_prefix_ci(path, root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let is_rebase = matches!(detect_in_progress_op(root), Some(GitInProgressOp::Rebase));
    match std::fs::read(path) {
        Ok(bytes) => parse_conflict_bytes(root, path, &rel_path, &bytes, is_rebase),
        Err(e) => GitConflictFile {
            repo_root: root.to_path_buf(),
            path: path.to_path_buf(),
            rel_path,
            is_rebase,
            raw_error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

fn parse_conflict_bytes(
    root: &Path,
    path: &Path,
    rel_path: &str,
    bytes: &[u8],
    is_rebase: bool,
) -> GitConflictFile {
    let check_len = bytes.len().min(4096);
    if bytes[..check_len].contains(&0) {
        return GitConflictFile {
            repo_root: root.to_path_buf(),
            path: path.to_path_buf(),
            rel_path: rel_path.to_string(),
            is_rebase,
            is_binary: true,
            ..Default::default()
        };
    }

    let crlf = bytes.windows(2).any(|w| w == b"\r\n");
    let trailing_newline = bytes.ends_with(b"\n");
    let text = String::from_utf8_lossy(bytes);

    enum ParseState {
        Normal,
        Ours,
        Base,
        Theirs,
    }

    let mut state = ParseState::Normal;
    let mut parts: Vec<ConflictPart> = Vec::new();
    let mut chunks: Vec<GitConflictChunk> = Vec::new();
    let mut ctx_buf: Vec<String> = Vec::new();

    let mut start_line = 1usize;
    let mut ours_label = String::new();
    let mut theirs_label = String::new();
    let mut ours_buf: Vec<String> = Vec::new();
    let mut base_buf: Option<Vec<String>> = None;
    let mut theirs_buf: Vec<String> = Vec::new();

    let mut raw_markers_for_fallback: Vec<String> = Vec::new();

    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        let stripped = raw_line
            .strip_suffix('\n')
            .unwrap_or(raw_line)
            .strip_suffix('\r')
            .unwrap_or_else(|| raw_line.strip_suffix('\n').unwrap_or(raw_line));
        let line_no = idx + 1;

        match state {
            ParseState::Normal => {
                if let Some(rest) = stripped.strip_prefix("<<<<<<<") {
                    if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                        if !ctx_buf.is_empty() {
                            parts.push(ConflictPart::Context(std::mem::take(&mut ctx_buf)));
                        }
                        state = ParseState::Ours;
                        start_line = line_no;
                        ours_label = rest.trim().to_string();
                        theirs_label.clear();
                        ours_buf.clear();
                        base_buf = None;
                        theirs_buf.clear();
                        raw_markers_for_fallback.clear();
                        raw_markers_for_fallback.push(stripped.to_string());
                        continue;
                    }
                }
                ctx_buf.push(stripped.to_string());
            }
            ParseState::Ours => {
                raw_markers_for_fallback.push(stripped.to_string());
                if let Some(rest) = stripped.strip_prefix("|||||||") {
                    if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                        state = ParseState::Base;
                        base_buf = Some(Vec::new());
                        continue;
                    }
                }
                if stripped.starts_with("=======") && stripped.trim_end() == "=======" {
                    state = ParseState::Theirs;
                    continue;
                }
                ours_buf.push(stripped.to_string());
            }
            ParseState::Base => {
                raw_markers_for_fallback.push(stripped.to_string());
                if stripped.starts_with("=======") && stripped.trim_end() == "=======" {
                    state = ParseState::Theirs;
                    continue;
                }
                if let Some(ref mut b) = base_buf {
                    b.push(stripped.to_string());
                }
            }
            ParseState::Theirs => {
                raw_markers_for_fallback.push(stripped.to_string());
                if let Some(rest) = stripped.strip_prefix(">>>>>>>") {
                    if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                        theirs_label = rest.trim().to_string();
                        let ch_idx = chunks.len();
                        chunks.push(GitConflictChunk {
                            index: ch_idx,
                            start_line,
                            ours_label: std::mem::take(&mut ours_label),
                            theirs_label: std::mem::take(&mut theirs_label),
                            ours_lines: std::mem::take(&mut ours_buf),
                            base_lines: base_buf.take(),
                            theirs_lines: std::mem::take(&mut theirs_buf),
                            choice: None,
                        });
                        parts.push(ConflictPart::Chunk(ch_idx));
                        raw_markers_for_fallback.clear();
                        state = ParseState::Normal;
                        continue;
                    }
                }
                theirs_buf.push(stripped.to_string());
            }
        }
    }

    if !matches!(state, ParseState::Normal) {
        ctx_buf.extend(raw_markers_for_fallback);
    }
    if !ctx_buf.is_empty() {
        parts.push(ConflictPart::Context(ctx_buf));
    }

    GitConflictFile {
        repo_root: root.to_path_buf(),
        path: path.to_path_buf(),
        rel_path: rel_path.to_string(),
        is_rebase,
        is_binary: false,
        crlf,
        trailing_newline,
        parts,
        chunks,
        raw_error: None,
    }
}

pub fn build_resolved_conflict_bytes(file: &GitConflictFile) -> Result<Vec<u8>, &'static str> {
    if file.chunks.iter().any(|c| c.choice.is_none()) {
        return Err("Choose Ours, Theirs, or Both for every conflict");
    }
    let sep = if file.crlf { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = Vec::new();
    for part in &file.parts {
        match part {
            ConflictPart::Context(ctx) => {
                for l in ctx {
                    lines.push(l.as_str());
                }
            }
            ConflictPart::Chunk(idx) => {
                let Some(ch) = file.chunks.get(*idx) else {
                    continue;
                };
                match ch.choice {
                    Some(ConflictChoice::Ours) => {
                        for l in &ch.ours_lines {
                            lines.push(l.as_str());
                        }
                    }
                    Some(ConflictChoice::Theirs) => {
                        for l in &ch.theirs_lines {
                            lines.push(l.as_str());
                        }
                    }
                    Some(ConflictChoice::Both) => {
                        for l in &ch.ours_lines {
                            lines.push(l.as_str());
                        }
                        for l in &ch.theirs_lines {
                            lines.push(l.as_str());
                        }
                    }
                    None => {}
                }
            }
        }
    }
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = lines.join(sep);
    if file.trailing_newline {
        out.push_str(sep);
    }
    Ok(out.into_bytes())
}

fn read_conflict_preview_lines(root: &Path, path: &Path) -> Vec<DiffLine> {
    let c = load_conflict_file(root, path);
    if let Some(err) = c.raw_error {
        return vec![DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: format!("Conflict file unreadable ({err}) — use Ours or Theirs"),
        }];
    }
    if c.is_binary {
        return vec![DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: "Binary conflict — choose Accept Ours or Accept Theirs".to_string(),
        }];
    }
    if c.chunks.is_empty() {
        return vec![DiffLine {
            kind: DiffLineKind::Meta,
            old_line: None,
            new_line: None,
            text: "Tree/delete conflict — choose Accept Ours or Accept Theirs".to_string(),
        }];
    }
    let n = c.chunks.len();
    let mut out = Vec::new();
    out.push(DiffLine {
        kind: DiffLineKind::Meta,
        old_line: None,
        new_line: None,
        text: format!(
            "{n} conflict{} — click Resolve to choose Ours / Theirs / Both",
            if n == 1 { "" } else { "s" }
        ),
    });
    const MAX_PREVIEW_LINES: usize = 120;
    for ch in &c.chunks {
        if out.len() >= MAX_PREVIEW_LINES {
            break;
        }
        out.push(DiffLine {
            kind: DiffLineKind::Hunk,
            old_line: None,
            new_line: None,
            text: format!("@@ Conflict #{} at line {} @@", ch.index + 1, ch.start_line),
        });
        for (i, l) in ch.ours_lines.iter().enumerate() {
            if out.len() >= MAX_PREVIEW_LINES {
                break;
            }
            out.push(DiffLine {
                kind: DiffLineKind::Del,
                old_line: Some((ch.start_line + 1 + i) as u32),
                new_line: None,
                text: l.clone(),
            });
        }
        for (i, l) in ch.theirs_lines.iter().enumerate() {
            if out.len() >= MAX_PREVIEW_LINES {
                break;
            }
            out.push(DiffLine {
                kind: DiffLineKind::Add,
                old_line: None,
                new_line: Some((ch.start_line + 1 + i) as u32),
                text: l.clone(),
            });
        }
    }
    out
}

fn write_conflict_and_stage(root: &Path, path: &Path, bytes: &[u8]) -> (bool, String) {
    if let Err(e) = std::fs::write(path, bytes) {
        return (false, format!("Failed to write resolved file: {e}"));
    }
    let rel = strip_prefix_ci(path, root).unwrap_or(path);
    run_git_paths(root, &["add", "--"], &[root.join(rel)], "Marked conflict resolved")
}

fn stage_exists_in_unmerged(root: &Path, rel: &Path, stage_num: u8) -> bool {
    let Ok(out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-u", "--"])
        .arg(rel)
        .creation_flags_no_window()
        .output()
    else {
        return false;
    };
    let needle = format!(" {stage_num}\t");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.contains(&needle))
}

fn resolve_conflict_file(root: &Path, path: &Path, choice: ConflictChoice) -> (bool, String) {
    let rel = strip_prefix_ci(path, root).unwrap_or(path);
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    match choice {
        ConflictChoice::Ours | ConflictChoice::Theirs => {
            let (flag, stage_num, label) = if choice == ConflictChoice::Ours {
                ("--ours", 2u8, "Ours")
            } else {
                ("--theirs", 3u8, "Theirs")
            };
            if stage_exists_in_unmerged(root, rel, stage_num) {
                let Ok(out) = git_cmd()
                    .arg("-C")
                    .arg(root)
                    .args(["checkout", flag, "--"])
                    .arg(rel)
                    .creation_flags_no_window()
                    .output()
                else {
                    return (false, format!("Failed to checkout {label}"));
                };
                if !out.status.success() {
                    return (false, first_err_line(&out.stderr));
                }
                run_git_paths(
                    root,
                    &["add", "--"],
                    &[root.join(rel)],
                    &format!("Resolved {rel_str} using {label}"),
                )
            } else {
                run_git_paths(
                    root,
                    &["rm", "-f", "--"],
                    &[root.join(rel)],
                    &format!("Resolved {rel_str} ({label} deleted file)"),
                )
            }
        }
        ConflictChoice::Both => {
            let mut file = load_conflict_file(root, path);
            if file.is_binary || file.raw_error.is_some() || file.chunks.is_empty() {
                return (false, "Cannot combine both sides for this file".to_string());
            }
            for ch in &mut file.chunks {
                ch.choice = Some(ConflictChoice::Both);
            }
            match build_resolved_conflict_bytes(&file) {
                Ok(bytes) => write_conflict_and_stage(root, path, &bytes),
                Err(e) => (false, e.to_string()),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RawLineKind {
    Context,
    Add,
    Del,
}

struct RawHunkLine {
    kind: RawLineKind,
    text: String,
    crlf: bool,
    has_lf: bool,
    no_newline: Option<(String, bool, bool)>,
}

struct RawHunk {
    old_start: u32,
    new_start: u32,
    suffix: String,
    raw_header: String,
    lines: Vec<RawHunkLine>,
}

struct RawPatchFile {
    header_lines: Vec<(String, bool, bool)>,
    hunks: Vec<RawHunk>,
    is_new_file: bool,
}

fn split_line_ending(raw: &str) -> (&str, bool, bool) {
    let has_lf = raw.ends_with('\n');
    let no_lf = raw.strip_suffix('\n').unwrap_or(raw);
    let has_cr = no_lf.ends_with('\r');
    let core = no_lf.strip_suffix('\r').unwrap_or(no_lf);
    (core, has_cr, has_lf)
}

fn parse_raw_patch(text: &str) -> Option<RawPatchFile> {
    let mut header_lines = Vec::new();
    let mut hunks: Vec<RawHunk> = Vec::new();
    let mut in_hunk = false;
    let mut is_new_file = false;

    for raw in text.split_inclusive('\n') {
        let (core, has_cr, has_lf) = split_line_ending(raw);
        if core.starts_with("Binary files ") || core.starts_with("GIT binary patch") {
            return None;
        }
        if !in_hunk {
            if core.starts_with("@@") {
                in_hunk = true;
            } else {
                if core.starts_with("new file mode ") {
                    is_new_file = true;
                }
                header_lines.push((core.to_string(), has_cr, has_lf));
                continue;
            }
        }
        if core.starts_with("@@") {
            let (old_start, new_start) = parse_hunk_header(core)?;
            let suffix = core
                .strip_prefix("@@")
                .and_then(|s| s.find("@@").map(|p| &s[p + 2..]))
                .unwrap_or("")
                .to_string();
            hunks.push(RawHunk {
                old_start,
                new_start,
                suffix,
                raw_header: raw.to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(cur_hunk) = hunks.last_mut() else {
            continue;
        };
        if core.starts_with('\\') {
            if let Some(last) = cur_hunk.lines.last_mut() {
                last.no_newline = Some((core.to_string(), has_cr, has_lf));
            }
        } else if let Some(body) = core.strip_prefix('+') {
            cur_hunk.lines.push(RawHunkLine {
                kind: RawLineKind::Add,
                text: body.to_string(),
                crlf: has_cr,
                has_lf,
                no_newline: None,
            });
        } else if let Some(body) = core.strip_prefix('-') {
            cur_hunk.lines.push(RawHunkLine {
                kind: RawLineKind::Del,
                text: body.to_string(),
                crlf: has_cr,
                has_lf,
                no_newline: None,
            });
        } else {
            let body = core.strip_prefix(' ').unwrap_or(core);
            cur_hunk.lines.push(RawHunkLine {
                kind: RawLineKind::Context,
                text: body.to_string(),
                crlf: has_cr,
                has_lf,
                no_newline: None,
            });
        }
    }

    if hunks.is_empty() {
        return None;
    }
    Some(RawPatchFile {
        header_lines,
        hunks,
        is_new_file,
    })
}

fn push_raw_formatted_line(out: &mut String, prefix: char, body: &str, crlf: bool, has_lf: bool) {
    out.push(prefix);
    out.push_str(body);
    if crlf {
        out.push('\r');
    }
    if has_lf {
        out.push('\n');
    }
}

fn build_filtered_patch(
    raw: &RawPatchFile,
    rel_posix: &str,
    forward_stage: bool,
    target: &DiffPatchTarget,
) -> Option<Vec<u8>> {
    let mut selected_set: HashSet<(usize, usize)> = HashSet::new();
    match target {
        DiffPatchTarget::Hunk { hunk_ordinal } => {
            let hunk = raw.hunks.get(*hunk_ordinal)?;
            for (li, hl) in hunk.lines.iter().enumerate() {
                if hl.kind != RawLineKind::Context {
                    selected_set.insert((*hunk_ordinal, li));
                }
            }
        }
        DiffPatchTarget::Lines { lines } => {
            for &(ho, lo) in lines {
                if let Some(hl) = raw.hunks.get(ho).and_then(|h| h.lines.get(lo)) {
                    if hl.kind != RawLineKind::Context {
                        selected_set.insert((ho, lo));
                    }
                }
            }
        }
    }

    if selected_set.is_empty() {
        return None;
    }

    struct EmittedLine<'a> {
        prefix: char,
        text: &'a str,
        crlf: bool,
        has_lf: bool,
        no_newline: Option<&'a (String, bool, bool)>,
    }

    let mut hunk_blocks: Vec<String> = Vec::new();
    let mut delta: i64 = 0;
    let mut partial_new_unstage_needs_mod_header = false;

    for (ho, hunk) in raw.hunks.iter().enumerate() {
        let hunk_has_selected = hunk
            .lines
            .iter()
            .enumerate()
            .any(|(li, _)| selected_set.contains(&(ho, li)));
        if !hunk_has_selected {
            continue;
        }

        let all_selected = hunk
            .lines
            .iter()
            .enumerate()
            .all(|(li, hl)| hl.kind == RawLineKind::Context || selected_set.contains(&(ho, li)));

        if all_selected && matches!(target, DiffPatchTarget::Hunk { .. }) {
            let mut block = String::new();
            block.push_str(&hunk.raw_header);
            for hl in &hunk.lines {
                let pfx = match hl.kind {
                    RawLineKind::Context => ' ',
                    RawLineKind::Add => '+',
                    RawLineKind::Del => '-',
                };
                push_raw_formatted_line(&mut block, pfx, &hl.text, hl.crlf, hl.has_lf);
                if let Some((ref nn, cr, lf)) = hl.no_newline {
                    block.push_str(nn);
                    if cr {
                        block.push('\r');
                    }
                    if lf {
                        block.push('\n');
                    }
                }
            }
            hunk_blocks.push(block);
            continue;
        }

        let mut emitted: Vec<EmittedLine<'_>> = Vec::with_capacity(hunk.lines.len());
        let mut old_count: u32 = 0;
        let mut new_count: u32 = 0;

        for (li, hl) in hunk.lines.iter().enumerate() {
            let sel = selected_set.contains(&(ho, li));
            match (forward_stage, hl.kind, sel) {
                (_, RawLineKind::Context, _) => {
                    old_count += 1;
                    new_count += 1;
                    emitted.push(EmittedLine {
                        prefix: ' ',
                        text: &hl.text,
                        crlf: hl.crlf,
                        has_lf: hl.has_lf,
                        no_newline: hl.no_newline.as_ref(),
                    });
                }
                (true, RawLineKind::Del, true) | (false, RawLineKind::Del, true) => {
                    old_count += 1;
                    emitted.push(EmittedLine {
                        prefix: '-',
                        text: &hl.text,
                        crlf: hl.crlf,
                        has_lf: hl.has_lf,
                        no_newline: hl.no_newline.as_ref(),
                    });
                }
                (true, RawLineKind::Del, false) => {
                    old_count += 1;
                    new_count += 1;
                    emitted.push(EmittedLine {
                        prefix: ' ',
                        text: &hl.text,
                        crlf: hl.crlf,
                        has_lf: hl.has_lf,
                        no_newline: hl.no_newline.as_ref(),
                    });
                }
                (false, RawLineKind::Del, false) => {}
                (true, RawLineKind::Add, true) | (false, RawLineKind::Add, true) => {
                    new_count += 1;
                    emitted.push(EmittedLine {
                        prefix: '+',
                        text: &hl.text,
                        crlf: hl.crlf,
                        has_lf: hl.has_lf,
                        no_newline: hl.no_newline.as_ref(),
                    });
                }
                (true, RawLineKind::Add, false) => {}
                (false, RawLineKind::Add, false) => {
                    old_count += 1;
                    new_count += 1;
                    emitted.push(EmittedLine {
                        prefix: ' ',
                        text: &hl.text,
                        crlf: hl.crlf,
                        has_lf: hl.has_lf,
                        no_newline: hl.no_newline.as_ref(),
                    });
                }
            }
        }

        if emitted.is_empty() {
            continue;
        }
        if !forward_stage && raw.is_new_file && old_count > 0 {
            partial_new_unstage_needs_mod_header = true;
        }

        let (hdr_old_start, hdr_new_start) = if forward_stage {
            let ns = if new_count == 0 {
                0
            } else if hunk.old_start == 0 {
                1
            } else {
                (hunk.old_start as i64 + delta).max(1) as u32
            };
            delta += new_count as i64 - old_count as i64;
            (hunk.old_start, ns)
        } else {
            let os = if old_count == 0 {
                0
            } else if hunk.new_start == 0 {
                1
            } else {
                (hunk.new_start as i64 - delta).max(1) as u32
            };
            delta += old_count as i64 - new_count as i64;
            (os, hunk.new_start)
        };

        let mut block = format!(
            "@@ -{hdr_old_start},{old_count} +{hdr_new_start},{new_count} @@{}\n",
            hunk.suffix
        );
        for el in emitted {
            push_raw_formatted_line(&mut block, el.prefix, el.text, el.crlf, el.has_lf);
            if let Some((nn, cr, lf)) = el.no_newline {
                block.push_str(nn);
                if *cr {
                    block.push('\r');
                }
                if *lf {
                    block.push('\n');
                }
            }
        }
        hunk_blocks.push(block);
    }

    if hunk_blocks.is_empty() {
        return None;
    }

    let mut patch = String::new();
    for (hl, cr, lf) in &raw.header_lines {
        if partial_new_unstage_needs_mod_header {
            if hl.starts_with("new file mode ") {
                continue;
            }
            if hl == "--- /dev/null" {
                patch.push_str("--- a/");
                patch.push_str(rel_posix);
                if *cr {
                    patch.push('\r');
                }
                if *lf {
                    patch.push('\n');
                }
                continue;
            }
        }
        patch.push_str(hl);
        if *cr {
            patch.push('\r');
        }
        if *lf {
            patch.push('\n');
        }
    }
    for block in hunk_blocks {
        patch.push_str(&block);
    }
    Some(patch.into_bytes())
}

fn apply_patch_bytes(root: &Path, cached: bool, reverse: bool, patch: &[u8]) -> (bool, String) {
    use std::io::Write;
    use std::process::Stdio;

    let mut cmd = git_cmd();
    cmd.arg("-C").arg(root).args(["apply", "--whitespace=nowarn"]);
    if cached {
        cmd.arg("--cached");
    }
    if reverse {
        cmd.arg("-R");
    }
    cmd.arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags_no_window();
    let Ok(mut child) = cmd.spawn() else {
        return (false, "Failed to launch git apply".to_string());
    };
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(patch) {
            let _ = child.kill();
            let _ = child.wait();
            return (false, format!("Failed to write patch: {e}"));
        }
    }
    match child.wait_with_output() {
        Ok(o) if o.status.success() => (true, "Applied patch".to_string()),
        Ok(o) => (false, first_err_line(&o.stderr)),
        Err(e) => (false, e.to_string()),
    }
}

fn apply_diff_patch(root: &Path, path: &Path, action: &DiffPatchAction) -> (bool, String) {
    let rel = strip_prefix_ci(path, root).unwrap_or(path);
    let rel_posix = rel.to_string_lossy().replace('\\', "/");

    let mut added_intent = false;
    if let Ok(st_out) = git_cmd()
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain", "--"])
        .arg(rel)
        .creation_flags_no_window()
        .output()
    {
        let st_str = String::from_utf8_lossy(&st_out.stdout);
        if st_str.lines().any(|l| {
            matches!(
                l.get(0..2),
                Some("UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD")
            )
        }) {
            return (false, "Resolve file conflicts first".to_string());
        }
        let is_untracked = st_str.lines().any(|l| l.starts_with("?? "));
        if is_untracked {
            match action.op {
                DiffPatchOp::Stage => {
                    let ok = git_cmd()
                        .arg("-C")
                        .arg(root)
                        .args(["add", "-N", "--"])
                        .arg(rel)
                        .creation_flags_no_window()
                        .output()
                        .is_ok_and(|o| o.status.success());
                    if !ok {
                        return (false, "Failed to track new file for partial staging".to_string());
                    }
                    added_intent = true;
                }
                DiffPatchOp::Discard => {
                    return discard_git_paths(root, &[root.join(rel)]);
                }
                DiffPatchOp::Unstage => {
                    return (false, "File is not staged".to_string());
                }
            }
        }
    }

    let read_staged = matches!(action.op, DiffPatchOp::Unstage) || action.from_staged_section;
    let mut cmd = git_cmd();
    cmd.arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "diff", "--no-color", "-U3"]);
    if read_staged {
        cmd.arg("--staged");
    }
    cmd.arg("--").arg(rel);

    let diff_out = match cmd.creation_flags_no_window().output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(o) => {
            if added_intent {
                let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[root.join(rel)], "");
            }
            return (false, first_err_line(&o.stderr));
        }
        Err(e) => {
            if added_intent {
                let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[root.join(rel)], "");
            }
            return (false, e.to_string());
        }
    };

    let Some(raw_patch) = parse_raw_patch(&diff_out) else {
        if added_intent {
            let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[root.join(rel)], "");
        }
        return (false, "No patchable text hunks found".to_string());
    };

    let forward_stage = action.op == DiffPatchOp::Stage;
    let Some(patch_bytes) = build_filtered_patch(&raw_patch, &rel_posix, forward_stage, &action.target) else {
        if added_intent {
            let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[root.join(rel)], "");
        }
        return (false, "Select added or removed lines to apply".to_string());
    };

    let (cached, reverse) = match action.op {
        DiffPatchOp::Stage => (true, false),
        DiffPatchOp::Unstage => (true, true),
        DiffPatchOp::Discard => (false, true),
    };
    let (ok, msg) = apply_patch_bytes(root, cached, reverse, &patch_bytes);
    if !ok && added_intent {
        let _ = run_git_paths(root, &["reset", "-q", "HEAD", "--"], &[root.join(rel)], "");
    }
    if ok {
        let done_msg = match action.op {
            DiffPatchOp::Stage => match action.target {
                DiffPatchTarget::Hunk { .. } => "Staged hunk",
                DiffPatchTarget::Lines { .. } => "Staged selected lines",
            },
            DiffPatchOp::Unstage => match action.target {
                DiffPatchTarget::Hunk { .. } => "Unstaged hunk",
                DiffPatchTarget::Lines { .. } => "Unstaged selected lines",
            },
            DiffPatchOp::Discard => match action.target {
                DiffPatchTarget::Hunk { .. } => "Discarded hunk",
                DiffPatchTarget::Lines { .. } => "Discarded selected lines",
            },
        };
        (true, done_msg.to_string())
    } else {
        (false, msg)
    }
}
