use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;

use crate::fs::archive::{ArchiveEntry, ArchiveLocation};
use crate::fs::{DriveInfo, FileEntry, FileTag, KnownPlaces, QuickPreviewData};
use crate::ftp::FtpLocation;
use crate::gfx::Rect;
use crate::git::{DiffLine, GitCommitDetail, GitHistoryEntry, GitRefBadge, GitRepoSummary, GitWorkingFileDiff};

use super::text_input::TextInput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    ExtraLargeIcons,
    LargeIcons,
    MediumIcons,
    SmallIcons,
    List,
    Details,
    Tiles,
    Content,
    Columns,
}

impl ViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::ExtraLargeIcons => "Extra large icons",
            Self::LargeIcons => "Large icons",
            Self::MediumIcons => "Medium icons",
            Self::SmallIcons => "Small icons",
            Self::List => "List",
            Self::Details => "Details",
            Self::Tiles => "Tiles",
            Self::Content => "Content",
            Self::Columns => "Miller Columns",
        }
    }

    pub fn is_grid_like(self) -> bool {
        matches!(
            self,
            Self::ExtraLargeIcons | Self::LargeIcons | Self::MediumIcons | Self::SmallIcons | Self::Tiles
        )
    }

    pub fn icon_px(self) -> i32 {
        match self {
            Self::ExtraLargeIcons => 256,
            Self::LargeIcons => 128,
            Self::MediumIcons | Self::Tiles => 64,
            _ => 48,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBy {
    None,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DateGroup {
    Today,
    Yesterday,
    EarlierThisWeek,
    LastWeek,
    EarlierThisMonth,
    LastMonth,
    EarlierThisYear,
    LongTimeAgo,
}

impl DateGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::EarlierThisWeek => "Earlier this week",
            Self::LastWeek => "Last week",
            Self::EarlierThisMonth => "Earlier this month",
            Self::LastMonth => "Last month",
            Self::EarlierThisYear => "Earlier this year",
            Self::LongTimeAgo => "A long time ago",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusField {
    Pane(usize),
    PathInput,
    SearchInput,
    InlineRename,
    BatchRename,
    Modal,
}

#[derive(Clone, Debug)]
pub struct TabState {
    pub id: u64,
    pub title: String,
    pub dir: PathBuf,
    pub active_tag_view: Option<FileTag>,
    pub is_home_view: bool,
    pub is_recycle_view: bool,
    pub is_network_view: bool,
    pub is_cloud_view: bool,
    pub network_container: Option<String>,
    pub ftp: Option<FtpLocation>,
    pub archive: Option<ArchiveLocation>,
    pub view_mode: ViewMode,
    pub sort_by: SortBy,
    pub sort_asc: bool,
    pub group_by: GroupBy,
    pub git_mode: bool,
    pub scroll_y: f32,
    pub search_query: String,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
}

impl TabState {
    pub fn clear_view_flags(&mut self) {
        self.active_tag_view = None;
        self.is_home_view = false;
        self.is_recycle_view = false;
        self.is_network_view = false;
        self.is_cloud_view = false;
        self.network_container = None;
        self.ftp = None;
        self.archive = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollTarget {
    PaneVertical(usize),
    MillerCol(usize, usize),
    MillerHoriz(usize),
    Sidebar,
    PreviewDiff,
    PreviewPdf,
    GitGraph(usize),
    GitCommitDiff(usize),
    GitWorkingDiff(usize),
    SettingsModal,
    ExtractModal,
    GitConflictModal,
    CommandPalette,
    PermissionsModal,
    GitBlameModal,
    GitRebaseModal,
    SubmodulesModal,
}

#[derive(Clone, Copy, Debug)]
pub struct ScrollbarDragState {
    pub target: ScrollTarget,
    pub track_rect: Rect,
    pub thumb_span: f32,
    pub grab_offset: f32,
    pub content_h: f32,
    pub view_h: f32,
}

#[derive(Clone, Debug)]
pub struct MillerColumn {
    pub dir: PathBuf,
    pub entries: Vec<FileEntry>,
    pub selected: Option<usize>,
    pub scroll_y: f32,
    pub target_scroll_y: f32,
    pub max_scroll: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitTreeResizeKind {
    GraphSplit,
    ColRefs,
    ColGraph,
    ColDate,
    ColAuthor,
    ColCommit,
}

#[derive(Clone, Copy, Debug)]
pub struct DiffCollapseAnim {
    pub started_at: Instant,
    pub duration_s: f32,
    pub from: f32,
    pub to: f32,
    pub value: f32,
}

impl DiffCollapseAnim {
    pub fn start(now: Instant, from: f32, to: f32) -> Self {
        let dist = (to - from).abs().clamp(0.15, 1.0);
        Self {
            started_at: now,
            duration_s: 0.145 * dist.sqrt(),
            from,
            to,
            value: from,
        }
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        let t = (now.saturating_duration_since(self.started_at).as_secs_f32() / self.duration_s.max(0.01)).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        self.value = self.from + (self.to - self.from) * ease;
        t >= 1.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareMark {
    Unique,
    Newer,
    Older,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListColResizeKind {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug)]
pub struct ListColDragState {
    pub kind: ListColResizeKind,
    pub start_x: f32,
    pub start_w: f32,
}

#[derive(Clone, Debug)]
pub struct DiffSearchState {
    pub open: bool,
    pub input: TextInput,
    pub matches: Vec<usize>,
    pub active_match: usize,
}

impl Default for DiffSearchState {
    fn default() -> Self {
        Self {
            open: false,
            input: TextInput::new("Find in diff..."),
            matches: Vec::new(),
            active_match: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreviewHashAlgo {
    #[default]
    Sha256,
    Sha512,
    Sha1,
    Md5,
    Crc32,
}

impl PreviewHashAlgo {
    pub fn next(self) -> Self {
        match self {
            Self::Sha256 => Self::Sha512,
            Self::Sha512 => Self::Sha1,
            Self::Sha1 => Self::Md5,
            Self::Md5 => Self::Crc32,
            Self::Crc32 => Self::Sha256,
        }
    }
}

pub struct GitTreeState {
    pub loading_history: bool,
    pub history_gen: u64,
    pub repo_root: Option<PathBuf>,
    pub entries: Vec<GitHistoryEntry>,
    pub max_lanes: usize,
    pub selected_sha: Option<String>,
    pub detail_gen: u64,
    pub loading_detail: bool,
    pub details_cache: HashMap<String, Arc<GitCommitDetail>>,
    pub collapsed_files: HashSet<String>,
    pub graph_split_w: f32,
    pub col_refs_w: f32,
    pub col_graph_w: f32,
    pub col_date_w: f32,
    pub col_author_w: f32,
    pub col_commit_w: f32,
    pub drag_resize: Option<(GitTreeResizeKind, f32, f32)>,
    pub graph_scroll_y: f32,
    pub graph_target_scroll_y: f32,
    pub graph_max_scroll: f32,
    pub graph_rect: Rect,
    pub diff_scroll_y: f32,
    pub diff_target_scroll_y: f32,
    pub diff_max_scroll: f32,
    pub diff_rect: Rect,
    pub diff_split: bool,
    pub diff_search: DiffSearchState,
    pub working_diffs_gen: u64,
    pub working_diffs_loading: bool,
    pub working_diffs_repo: Option<PathBuf>,
    pub working_diffs: Arc<Vec<GitWorkingFileDiff>>,
    pub working_collapsed: HashSet<PathBuf>,
    pub working_scroll_y: f32,
    pub working_target_scroll_y: f32,
    pub working_max_scroll: f32,
    pub collapse_anim: HashMap<String, DiffCollapseAnim>,
    pub submodules: Vec<crate::git::GitSubmoduleInfo>,
    pub submodules_loading: bool,
}

impl Default for GitTreeState {
    fn default() -> Self {
        Self {
            loading_history: false,
            history_gen: 0,
            repo_root: None,
            entries: Vec::new(),
            max_lanes: 1,
            selected_sha: None,
            detail_gen: 0,
            loading_detail: false,
            details_cache: HashMap::new(),
            collapsed_files: HashSet::new(),
            graph_split_w: 0.0,
            col_refs_w: 142.0,
            col_graph_w: 72.0,
            col_date_w: 120.0,
            col_author_w: 98.0,
            col_commit_w: 68.0,
            drag_resize: None,
            graph_scroll_y: 0.0,
            graph_target_scroll_y: 0.0,
            graph_max_scroll: 0.0,
            graph_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            diff_scroll_y: 0.0,
            diff_target_scroll_y: 0.0,
            diff_max_scroll: 0.0,
            diff_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            diff_split: false,
            diff_search: DiffSearchState::default(),
            working_diffs_gen: 0,
            working_diffs_loading: false,
            working_diffs_repo: None,
            working_diffs: Arc::new(Vec::new()),
            working_collapsed: HashSet::new(),
            working_scroll_y: 0.0,
            working_target_scroll_y: 0.0,
            working_max_scroll: 0.0,
            collapse_anim: HashMap::new(),
            submodules: Vec::new(),
            submodules_loading: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiffSelectionSide {
    Unified,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffSelPos {
    pub card_key: String,
    pub row_idx: usize,
    pub side: DiffSelectionSide,
    pub char_idx: usize,
}

#[derive(Clone, Debug)]
pub struct DiffLineHit {
    pub card_key: String,
    pub row_idx: usize,
    pub side: DiffSelectionSide,
    pub hit_rect: Rect,
    pub text_x: f32,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct DiffSelectionState {
    pub anchor: Option<DiffSelPos>,
    pub focus: Option<DiffSelPos>,
    pub dragging: bool,
}

pub struct PaneState {
    pub id: usize,
    pub dir: PathBuf,
    pub active_tag_view: Option<FileTag>,
    pub is_home_view: bool,
    pub home_drives: Vec<DriveInfo>,
    pub home_selected: Option<PathBuf>,
    pub home_qa_collapsed: bool,
    pub home_drives_collapsed: bool,
    pub home_recent_collapsed: bool,
    pub is_recycle_view: bool,
    pub is_network_view: bool,
    pub is_cloud_view: bool,
    pub network_container: Option<String>,
    pub ftp: Option<FtpLocation>,
    pub ftp_gen: u64,
    pub archive: Option<ArchiveLocation>,
    pub archive_tree: Option<(PathBuf, Arc<Vec<ArchiveEntry>>)>,
    pub archive_gen: u64,
    pub raw_entries: Vec<FileEntry>,
    pub visible_entries: Vec<FileEntry>,
    pub has_any_tags: bool,
    pub has_any_cloud_state: bool,
    pub selected: HashSet<PathBuf>,
    pub selected_bytes: u64,
    pub primary_selected: Option<PathBuf>,
    pub anchor_idx: Option<usize>,
    pub scroll_y: f32,
    pub target_scroll_y: f32,
    pub max_scroll: f32,
    pub view_mode: ViewMode,
    pub sort_by: SortBy,
    pub sort_asc: bool,
    pub group_by: GroupBy,
    pub collapsed_groups: HashSet<DateGroup>,
    pub date_groups: Vec<(DateGroup, usize, usize)>,
    pub loading: bool,
    pub scan_gen: u64,
    pub is_search_mode: bool,
    pub search_gen: u64,
    pub search_query: String,
    pub search_regex_mode: bool,
    pub compare_status: HashMap<PathBuf, CompareMark>,
    pub compare_active: bool,
    pub miller_cols: Vec<MillerColumn>,
    pub miller_scroll_x: f32,
    pub miller_target_scroll_x: f32,
    pub miller_active_col: usize,
    pub git: Option<GitRepoSummary>,
    pub git_gen: u64,
    pub git_mode: bool,
    pub git_changes_only: bool,
    pub git_tree_open: bool,
    pub git_tree: GitTreeState,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
}

impl PaneState {
    pub fn new(id: usize, dir: PathBuf) -> Self {
        Self {
            id,
            dir,
            active_tag_view: None,
            is_home_view: false,
            home_drives: Vec::new(),
            home_selected: None,
            home_qa_collapsed: false,
            home_drives_collapsed: false,
            home_recent_collapsed: false,
            is_recycle_view: false,
            is_network_view: false,
            is_cloud_view: false,
            network_container: None,
            ftp: None,
            ftp_gen: 0,
            archive: None,
            archive_tree: None,
            archive_gen: 0,
            raw_entries: Vec::new(),
            visible_entries: Vec::new(),
            has_any_tags: false,
            has_any_cloud_state: false,
            selected: HashSet::new(),
            selected_bytes: 0,
            primary_selected: None,
            anchor_idx: None,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll: 0.0,
            view_mode: ViewMode::List,
            sort_by: SortBy::Name,
            sort_asc: true,
            group_by: GroupBy::None,
            collapsed_groups: HashSet::new(),
            date_groups: Vec::new(),
            loading: true,
            scan_gen: 0,
            is_search_mode: false,
            search_gen: 0,
            search_query: String::new(),
            search_regex_mode: false,
            compare_status: HashMap::new(),
            compare_active: false,
            miller_cols: Vec::new(),
            miller_scroll_x: 0.0,
            miller_target_scroll_x: 0.0,
            miller_active_col: 0,
            git: None,
            git_gen: 0,
            git_mode: false,
            git_changes_only: false,
            git_tree_open: false,
            git_tree: GitTreeState::default(),
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    pub fn refresh_entry_flags(&mut self) {
        self.has_any_tags = self.visible_entries.iter().any(|e| e.tag.is_some());
        self.has_any_cloud_state = self
            .visible_entries
            .iter()
            .any(|e| e.cloud_state != crate::fs::CloudSyncState::None);
    }

    pub fn refresh_selected_bytes(&mut self, folder_sizes: &HashMap<PathBuf, (u64, bool)>) {
        if self.selected.is_empty() {
            self.selected_bytes = 0;
            return;
        }
        let mut total = 0u64;
        for e in &self.visible_entries {
            if self.selected.contains(&e.path) {
                let sz = if e.is_dir {
                    folder_sizes.get(&e.path).map(|&(b, _)| b).unwrap_or(0)
                } else {
                    e.size
                };
                total = total.saturating_add(sz);
            }
        }
        self.selected_bytes = total;
    }

    pub fn clear_view_flags(&mut self) {
        self.active_tag_view = None;
        self.is_home_view = false;
        self.home_selected = None;
        self.is_recycle_view = false;
        self.is_network_view = false;
        self.network_container = None;
        self.is_cloud_view = false;
        self.ftp = None;
        self.archive = None;
        self.archive_tree = None;
        self.is_search_mode = false;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarTarget {
    Home,
    Path(PathBuf),
    Tag(FileTag),
    RecycleBin,
    CloudRoot,
    LaunchCloud { name: String, provider: crate::fs::CloudProvider, exe: PathBuf },
    Network,
}

#[derive(Clone, Debug)]
pub struct SidebarItem {
    pub id: String,
    pub label: String,
    pub icon: &'static str,
    pub indent: bool,
    pub dot_color: Option<crate::theme::Color>,
    pub target: SidebarTarget,
}

#[derive(Clone, Debug)]
pub enum ActiveMenu {
    New { anchor: Rect },
    Extract { anchor: Rect, target: PathBuf },
    Sort { anchor: Rect },
    View { anchor: Rect },
    SplitPane { anchor: Rect },
    More { anchor: Rect },
    GitBranch { anchor: Rect },
    GitRefsPopup { anchor: Rect, refs: Vec<GitRefBadge> },
    Context { x: f32, y: f32, pane_id: usize, show_more: bool, show_new_sub: bool, show_extract_sub: bool },
    HomeContext { x: f32, y: f32, pane_id: usize, path: Option<PathBuf>, is_drive: bool, is_recent: bool, show_more: bool },
    SidebarContext { x: f32, y: f32, item_id: Option<String>, show_more: bool },
    TabContext { x: f32, y: f32, tab_id: u64 },
    ToolbarContext { x: f32, y: f32 },
    BreadcrumbSiblings { x: f32, y: f32, parent_dir: PathBuf, siblings: Vec<(String, PathBuf)>, scroll: usize },
    HistoryDropdown { x: f32, y: f32, pane_id: usize, forward: bool, entries: Vec<(String, usize)> },
    AddressAutocomplete { x: f32, y: f32, w: f32, suggestions: Vec<(String, PathBuf)>, selected: usize },
    ListColumnMenu { x: f32, y: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchCaseMode {
    AsIs,
    Lower,
    Upper,
    Title,
}

impl BatchCaseMode {
    pub fn next(self) -> Self {
        match self {
            Self::AsIs => Self::Lower,
            Self::Lower => Self::Upper,
            Self::Upper => Self::Title,
            Self::Title => Self::AsIs,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AsIs => "Case: Original",
            Self::Lower => "Case: lowercase",
            Self::Upper => "Case: UPPERCASE",
            Self::Title => "Case: Title Case",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BatchTarget {
    pub path: PathBuf,
    pub orig_name: String,
    pub is_dir: bool,
    pub modified_unix: u64,
    pub unique_id: String,
}

#[derive(Clone, Debug)]
pub struct BatchRenameState {
    pub pane_id: usize,
    pub targets: Vec<BatchTarget>,
    pub pattern_mode: bool,
    pub pattern_input: TextInput,
    pub find_input: TextInput,
    pub replace_input: TextInput,
    pub active_field: usize,
    pub sequential: bool,
    pub preserve_ext: bool,
    pub ignore_case: bool,
    pub use_regex: bool,
    pub start_num: usize,
    pub step_num: usize,
    pub pad_width: usize,
    pub case_mode: BatchCaseMode,
    pub id_seed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    Appearance,
    FilesBrowsing,
    LayoutNavigation,
    SpotlightSystem,
    ShortcutsAbout,
}

impl SettingsCategory {
    pub const ALL: &'static [Self] = &[
        Self::Appearance,
        Self::FilesBrowsing,
        Self::LayoutNavigation,
        Self::SpotlightSystem,
        Self::ShortcutsAbout,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::FilesBrowsing => "Files & Browsing",
            Self::LayoutNavigation => "Tabs & Layout",
            Self::SpotlightSystem => "Spotlight & System",
            Self::ShortcutsAbout => "Shortcuts & About",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, selection highlight, icons, density, and motion",
            Self::FilesBrowsing => "Visibility, date format, sorting, click behavior, and confirmations",
            Self::LayoutNavigation => "Startup, tabs, window bounds, dual pane, and interface bars",
            Self::SpotlightSystem => "Global Spotlight, preferred apps, Windows integration, and data",
            Self::ShortcutsAbout => "Keyboard shortcuts reference and Velum configuration",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SettingsKbdTarget {
    pub action: HitAction,
    pub left_action: Option<HitAction>,
    pub right_action: Option<HitAction>,
    pub scroll_range: Option<(f32, f32)>,
    pub is_text_input: bool,
}

#[derive(Clone, Debug)]
pub enum ActiveModal {
    CommandPalette {
        input: TextInput,
        selected_idx: usize,
        scroll_offset: usize,
    },
    GitCommit {
        repo_root: PathBuf,
        input: TextInput,
        desc_input: TextInput,
        active_field: usize,
        stage_all: bool,
        amend: bool,
        staged_count: usize,
        unstaged_count: usize,
    },
    GitClone {
        url_input: TextInput,
        dest_dir: PathBuf,
    },
    NetworkConnect {
        unc_input: TextInput,
        drive_letters: Vec<String>,
        drive_idx: usize,
    },
    FtpConnect {
        url_input: TextInput,
    },
    FtpAuth {
        pane_id: usize,
        loc: FtpLocation,
        user_input: TextInput,
        pass_input: TextInput,
        active_field: usize,
        error: Option<String>,
    },
    GitCreateBranch {
        repo_root: PathBuf,
        input: TextInput,
    },
    ExtractTo {
        archive: PathBuf,
        archive_sub: String,
        browse_dir: PathBuf,
        entries: Vec<FileEntry>,
        selected_idx: Option<usize>,
        back_stack: Vec<PathBuf>,
        dest_input: TextInput,
        new_folder_input: Option<TextInput>,
        scroll_y: f32,
        target_scroll_y: f32,
        max_scroll: f32,
        load_gen: u64,
        loading: bool,
        open_after: bool,
        overwrite: bool,
    },
    Settings {
        category: SettingsCategory,
        search_input: TextInput,
        custom_hex_input: TextInput,
        focus_search: bool,
        hex_error: Option<String>,
        kbd_focus: Option<usize>,
        scroll_y: f32,
        target_scroll_y: f32,
        max_scroll: f32,
        recording_hotkey: bool,
        recording_shortcut: Option<String>,
        bang_trigger_input: TextInput,
        bang_name_input: TextInput,
        bang_url_input: TextInput,
        bang_focus: usize,
        open_progress: f32,
        closing: bool,
        seg_anim_x: [Option<f32>; 8],
        seg_target_x: [f32; 8],
        body_view_h: f32,
        color_picker_open: bool,
        picker_hsv: (f32, f32, f32),
        picker_drag: u8,
        picker_sv_rect: Rect,
        picker_hue_rect: Rect,
    },
    SmbAuth {
        unc: String,
        drive_letter: Option<String>,
        user_input: TextInput,
        pass_input: TextInput,
        focus_field: usize,
        error: Option<String>,
    },
    CompressArchive {
        sources: Vec<PathBuf>,
        name_input: TextInput,
        dest_dir: PathBuf,
        format: crate::fs::archive::ArchiveFormat,
        store_only: bool,
        password_input: TextInput,
        focus_field: usize,
    },
    SelectPattern {
        pane_id: usize,
        input: TextInput,
        use_regex: bool,
    },
    Permissions {
        path: PathBuf,
        info: Result<crate::fs::ops::NtfsPermissionsInfo, String>,
        scroll_y: f32,
        target_scroll_y: f32,
        max_scroll: f32,
    },
    RecycleProperties {
        stats: crate::fs::ops::RecycleBinStats,
    },
    GitInteractiveRebase {
        repo_root: PathBuf,
        onto_sha: String,
        entries: Vec<crate::git::GitRebaseTodoEntry>,
        selected: usize,
        scroll_y: f32,
    },
    GitAskpass {
        req_id: u64,
        prompt: String,
        input: TextInput,
    },
    GitBlame {
        path: PathBuf,
        lines: Result<Vec<crate::git::GitBlameLine>, String>,
        scroll_y: f32,
        target_scroll_y: f32,
        max_scroll: f32,
    },
    Submodules {
        repo_root: PathBuf,
        items: Vec<crate::git::GitSubmoduleInfo>,
        scroll_y: f32,
    },
    Confirm {
        title: String,
        message: String,
        confirm_label: &'static str,
        danger: bool,
        action: ConfirmAction,
    },
    TransferConflict {
        conflict: crate::fs::transfer::TransferConflict,
        apply_to_all: bool,
    },
    GitConflict {
        repo_root: PathBuf,
        conflict_paths: Vec<PathBuf>,
        active_file: PathBuf,
        data: Option<crate::git::GitConflictFile>,
        loading: bool,
        scroll_y: f32,
        target_scroll_y: f32,
        max_scroll: f32,
        scroll_track: Rect,
    },
    InitialSetup {
        step: u8,
        win_e: bool,
        spotlight: bool,
        spotlight_autostart: bool,
        spotlight_hotkey: String,
        recording_hotkey: bool,
    },
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    PermanentDelete(Vec<PathBuf>),
    RecycleTrash(Vec<PathBuf>),
    FtpDelete {
        pane_id: usize,
        loc: FtpLocation,
        items: Vec<(String, bool)>,
    },
    RenameExtChange {
        pane_id: usize,
        path: PathBuf,
        new_name: String,
    },
    CloseMultipleTabs,
    CancelTransfersAndClose,
    PermanentDeleteRecycle(Vec<PathBuf>),
    EmptyRecycleBin,
    RestoreAllRecycle,
    GitReset {
        repo_root: PathBuf,
        sha: String,
        mode: crate::git::GitResetMode,
    },
}

#[derive(Clone, Debug)]
pub struct InlineRenameState {
    pub pane_id: usize,
    pub path: PathBuf,
    pub input: TextInput,
}

#[derive(Clone, Debug)]
pub enum HitAction {
    CaptionDrag,
    SidebarToggle,
    SidebarSelect(String),
    TabActivate(u64),
    TabClose(u64),
    TabNew,
    WinMinimize,
    WinMaximize,
    WinClose,
    NavBack,
    NavForward,
    NavRefresh,
    BreadcrumbSegment(usize),
    AddressBarEdit,
    CopyCurrentPath,
    SearchBoxClick,
    ToolbarNewMenu,
    ToolbarCut,
    ToolbarCopy,
    ToolbarPaste,
    ToolbarRename,
    ToolbarShare,
    ToolbarDelete,
    ToolbarExtract,
    ToolbarSortMenu,
    ToolbarViewMenu,
    ToolbarSplitMenu,
    ToolbarDualPane,
    ToolbarTerminal,
    ToolbarMoreMenu,
    ToolbarPreviewToggle,
    ToolbarThemeToggle,
    ToolbarRestoreRecycle,
    ToolbarEmptyRecycle,
    SortColumnHeader(SortBy),
    PaneBackground(usize),
    SplitDividerDrag,
    SplitPaneActivate(usize),
    SplitPaneClose(usize),
    HomeToggleSection(u8),
    ToggleDateGroup { pane_id: usize, group: DateGroup },
    HomeItem { pane_id: usize, path: PathBuf },
    FileRow { pane_id: usize, idx: usize },
    MillerColBg { pane_id: usize, col_idx: usize },
    MillerRow { pane_id: usize, col_idx: usize, row_idx: usize },
    ScrollbarDrag {
        target: ScrollTarget,
        track_rect: Rect,
        thumb_span: f32,
        content_h: f32,
        view_h: f32,
    },
    PreviewComputeHash(PathBuf),
    PreviewCopyHash(String),
    PreviewSetTag(PathBuf, Option<FileTag>),
    ToastDismiss(u64),
    ToastCopyError(u64),
    ConfirmSubmit,
    StatusGitToggleMode,
    StatusGitToggleTree,
    StatusGitBranchMenu,
    StatusGitFetch,
    StatusGitPull,
    StatusGitPush,
    StatusGitStageAll,
    StatusGitCommitModal,
    StatusGitChangesFilter(bool),
    GitToggleStagePath(PathBuf),
    GitStagePaths(Vec<PathBuf>),
    GitUnstagePaths(Vec<PathBuf>),
    GitDiscardPaths(Vec<PathBuf>),
    GitStashPush,
    GitStashPop,
    GitOpenRemote,
    GitCopySha(String),
    GitTreeSelectCommit(String),
    GitTreeToggleFile(String),
    GitTreeOpenCommitRemote(String),
    GitTreeResize(GitTreeResizeKind),
    GitTreeShowRefs { anchor: Rect, refs: Vec<GitRefBadge> },
    GitDiffToggleSplit(bool),
    GitDiffCollapseToggleAll,
    GitWorkingToggleFile(PathBuf),
    DiffTextRegion,
    PreviewToggleDiff(bool),
    MenuNewFolder,
    MenuNewText,
    MenuNewPs1,
    MenuNewMd,
    MenuShellNew(usize),
    CtxToggleNewSubmenu,
    CtxToggleExtractSubmenu,
    MenuExtractSmart(PathBuf),
    MenuExtractHere(PathBuf),
    MenuExtractSubfolder(PathBuf),
    MenuExtractChooseFolder(PathBuf),
    MenuSortField(SortBy),
    MenuSortOrder(bool),
    MenuGroupByDate,
    MenuViewMode(ViewMode),
    MenuToggleHidden,
    MenuToggleExtensions,
    MenuToggleFileSizes,
    MenuToggleFolderSizes,
    MenuToggleTags,
    MenuToggleDualPane,
    MenuSplitVertical,
    MenuSplitHorizontal,
    MenuSwapPanes,
    MenuClosePane(usize),
    MenuTogglePreview,
    MenuToggleTheme,
    MenuGitCloneModal,
    MenuOpenTerminal,
    MenuBatchRename,
    MenuSelectAll,
    MenuClearSelection,
    MenuInvertSelection,
    MenuGitTab(bool),
    MenuDeleteBranch(String),
    MenuSwitchBranch(String, bool),
    MenuCreateBranch,
    OpenSettingsModal,
    SettingsSelectCategory(SettingsCategory),
    SettingsFocusSearch,
    SettingsClearSearch,
    SettingsFocusHex,
    SettingsCycleStartupPage,
    SettingsCycleDefaultView,
    SettingsToggleSingleClickOpen,
    SettingsToggleConfirmPermDelete,
    SettingsOpenIni,
    SettingsOpenCrashFolder,
    SettingsExportDiagnostics,
    SettingsClearCrashLogs,
    SettingsResetPins,
    SettingsResetDefaults,
    SettingsSetIconStyle(crate::theme::IconStyle),
    SettingsSetIconSize(crate::theme::IconSizePreset),
    SettingsSetRowDensity(crate::theme::RowDensity),
    SettingsToggleThumbnails,
    SettingsToggleTheme,
    SettingsSetThemeMode(crate::theme::ThemeMode),
    SettingsSetDateFormat(crate::theme::DateFormat),
    SettingsToggleHidden,
    SettingsToggleSystemFiles,
    SettingsToggleFileSizes,
    SettingsToggleFolderSizes,
    SettingsToggleTags,
    SettingsCycleDefaultSortBy,
    SettingsSetDefaultSortAsc(bool),
    SettingsToggleFoldersFirst,
    SettingsToggleNaturalSort,
    SettingsToggleDoubleClickUp,
    SettingsToggleConfirmTrash,
    SettingsToggleConfirmExtChange,
    SettingsToggleRestoreTabs,
    SettingsToggleRememberBounds,
    SettingsToggleConfirmCloseTabs,
    SettingsToggleStatusBar,
    SettingsCycleTerminalApp,
    SettingsCycleTextEditor,
    SettingsToggleSidebarDriveStorage,
    SettingsToggleOpenTabsDualPane,
    SettingsToggleCtxOpenInNewPane,
    SettingsToggleReplaceWinE,
    SettingsToggleSpotlight,
    SettingsToggleSpotlightAutostart,
    SettingsToggleAnimations,
    SettingsToggleSpotlightAnimations,
    ToggleSpotlightHotkeyRecord,
    SettingsApplyCustomHex,
    SettingsToggleColorPicker,
    SettingsColorPickerSvStart,
    SettingsColorPickerHueStart,
    OpenOnboarding,
    InitialSetupStep(u8),
    InitialSetupSetDefaultView(crate::theme::DefaultViewPreset),
    InitialSetupToggleWinE,
    InitialSetupToggleSpotlight,
    InitialSetupToggleSpotlightAutostart,
    InitialSetupDecision(bool),
    CtxOpen,
    CtxOpenInEditor,
    CtxOpenInNewPane(PathBuf),
    CtxOpenWith,
    CtxCut,
    CtxCopy,
    CtxPaste,
    CtxRename,
    CtxExtract,
    CtxCopyPath,
    CtxOpenTerminal,
    CtxProperties,
    CtxRevealExplorer,
    CtxDelete(bool),
    CtxRestoreRecycle,
    CtxSetTag(Option<FileTag>),
    CtxNativeShellMenu,
    CtxToggleMoreMenu,
    CtxPinQuickAccess(PathBuf),
    CtxUnpinQuickAccess(PathBuf),
    CtxRemoveRecent(PathBuf),
    CtxPinSidebar(PathBuf),
    CtxRemoveSidebar { id: String, path: Option<PathBuf> },
    CtxRestoreDefaultSidebar,
    CtxCopyQuotedPath(PathBuf),
    CtxOpenPowerShell(PathBuf),
    CtxOpenInNewTab(PathBuf),
    CtxCompressZip(Vec<PathBuf>),
    CtxCloudPin { paths: Vec<PathBuf>, pin: bool },
    CtxCloudHydrate(PathBuf),
    CtxShellVerb { verb_id: String, target: PathBuf },
    CtxHomeOpen(PathBuf),
    CtxHomeCopy(PathBuf),
    CtxHomeCopyPath(PathBuf),
    CtxHomeProperties(PathBuf),
    CtxHomeNativeMenu(PathBuf),
    CtxTabDuplicate(u64),
    CtxTabCloseOthers(u64),
    CtxTabCloseRight(u64),
    SidebarBackground,
    ToolbarBackground,
    PaletteItem(usize),
    ModalClose,
    BatchRenameField(usize),
    BatchRenameMode(bool),
    BatchRenameInsertToken(&'static str),
    BatchRenameToggleSeq,
    BatchRenameToggleExt,
    BatchRenameToggleCase,
    BatchRenameCycleCase,
    BatchRenameRegenIds,
    BatchRenameApply,
    BatchRenameCancel,
    GitCommitField(usize),
    GitCommitSubmit,
    GitCommitToggleStageAll,
    GitCommitToggleAmend,
    GitCloneSubmit,
    GitCreateBranchSubmit,
    TransferTogglePause,
    TransferCancel,
    TransferToggleExpand,
    TransferConflictToggleApplyAll,
    TransferConflictDecision(crate::fs::transfer::ConflictChoice),
    TransferConflictCancel,
    ModalInputClick(usize),
    OpenNetworkConnectModal,
    NetworkConnectDriveCycle,
    NetworkConnectSubmit,
    NetworkOpenSaved(String),
    NetworkRemoveSaved(String),
    NetworkDisconnect(String),
    OpenFtpConnectModal,
    FtpConnectSubmit,
    FtpAuthField(usize),
    FtpAuthSubmit,
    ExtractModalBack,
    ExtractModalUp,
    ExtractModalNavigate(PathBuf),
    ExtractModalSelectEntry(usize),
    ExtractModalNewFolderStart,
    ExtractModalNewFolderCancel,
    ExtractModalNewFolderCreate,
    ExtractModalFocusDest,
    ExtractModalToggleOpenAfter,
    ExtractModalToggleOverwrite,
    ExtractModalSubmit,
    CloudOpenDownload(usize),
    LaunchCloud { name: String, provider: crate::fs::CloudProvider, exe: PathBuf },
    CtxEjectDrive(PathBuf),
    CtxFormatDrive(PathBuf),
    CtxDiskCleanup(PathBuf),
    CtxMountImage(PathBuf),
    CtxRunAsAdmin(PathBuf),
    CtxSetWallpaper(PathBuf),
    CtxCreateShortcut(PathBuf),
    CtxPasteShortcut,
    CtxOpenFileLocation(PathBuf),
    CtxDuplicate,
    CtxTransferOtherPane(bool),
    GitMergeBranch(String),
    GitRebaseBranch(String),
    GitOperationContinue(PathBuf),
    GitOperationAbort(PathBuf),
    GitOperationSkip(PathBuf),
    GitOpenConflictModal {
        repo_root: PathBuf,
        path: Option<PathBuf>,
    },
    GitConflictSelectFile(PathBuf),
    GitConflictChunkChoice(usize, crate::git::ConflictChoice),
    GitConflictApplyAll(crate::git::ConflictChoice),
    GitConflictSaveFile,
    GitResolveFileChoice {
        repo_root: PathBuf,
        path: PathBuf,
        choice: crate::git::ConflictChoice,
    },
    GitApplyDiffPatch {
        repo_root: PathBuf,
        path: PathBuf,
        action: crate::git::DiffPatchAction,
    },
    GitApplySelectedDiffLines {
        card_key: String,
        op: crate::git::DiffPatchOp,
    },
    NewWindow,
    TearOffTab(u64),
    NavUp,
    NavHistoryMenu {
        forward: bool,
    },
    HistoryJump {
        pane_id: usize,
        forward: bool,
        steps: usize,
    },
    BreadcrumbChev(usize),
    AddressSuggestionClick(usize),
    ToggleSearchChip(&'static str),
    ToggleSearchRegex,
    SaveCurrentSearch,
    ApplySavedSearch(usize),
    DeleteSavedSearch(usize),
    ToolbarRestoreAllRecycle,
    ToolbarRecycleProperties,
    CtxPermissions(PathBuf),
    CompressOpenModal(Vec<PathBuf>),
    CompressSetFormat(crate::fs::archive::ArchiveFormat),
    CompressToggleStore,
    CompressField(usize),
    CompressSubmit,
    SelectPatternOpen,
    SelectPatternToggle,
    SelectPatternSubmit,
    ComparePanesToggle,
    ToggleListCol(ListColResizeKind),
    ColHeaderResizeStart(ListColResizeKind),
    ColHeaderResetWidths,
    UndoAction,
    RedoAction,
    PreviewToggleMarkdownRaw,
    PreviewToggleHex,
    PreviewCycleHashAlgo,
    PreviewToggleBlame,
    AudioTogglePlayPause,
    SmbAuthField(usize),
    SmbAuthSubmit,
    GitCherryPick(String),
    GitResetPrompt {
        repo_root: PathBuf,
        sha: String,
        mode: crate::git::GitResetMode,
    },
    GitSubmodulesOpen,
    GitSubmoduleUpdate(String),
    GitBlameOpen(PathBuf),
    GitInteractiveRebaseOpen {
        repo_root: PathBuf,
        onto_sha: String,
    },
    GitRebaseSelect(usize),
    GitRebaseMoveUp(usize),
    GitRebaseMoveDown(usize),
    GitRebaseCycleAction(usize),
    GitRebaseSubmit,
    GitAskpassSubmit,
    GitAskpassCancel,
    DiffSearchOpen,
    DiffSearchClose,
    DiffSearchNext,
    DiffSearchPrev,
    StartShortcutRecord(String),
    ClearShortcut(String),
    SettingsBangField(usize),
    AddCustomBang,
    RemoveCustomBang(usize),
    MenuDismiss,
    Noop,
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub rect: Rect,
    pub action: HitAction,
    pub cursor: crate::platform::CursorKind,
    pub tooltip: Option<&'static str>,
}

pub struct PaletteEntry {
    pub label: &'static str,
    pub shortcut: &'static str,
    pub icon: &'static str,
    pub action: PaletteCmd,
}

#[derive(Clone, Copy, Debug)]
pub enum PaletteCmd {
    NewFolder,
    NewTextFile,
    NewMarkdownFile,
    NewPowerShellFile,
    ToggleViewList,
    ToggleViewDetails,
    ToggleViewExtraLarge,
    ToggleViewLarge,
    ToggleViewMedium,
    ToggleViewSmall,
    ToggleViewTiles,
    ToggleViewContent,
    ToggleViewColumns,
    ToggleDualPane,
    SplitVertically,
    SplitHorizontally,
    SwapPanes,
    CloseActivePane,
    TogglePreview,
    ToggleTheme,
    ToggleSidebar,
    ToggleFullScreen,
    ToggleCompactOverlay,
    EnterCompactOverlay,
    ExitCompactOverlay,
    ToggleHiddenFiles,
    ToggleExtensions,
    ToggleFileSizes,
    ToggleFolderSizes,
    ToggleTags,
    ToggleThumbnails,
    ToggleIconStyle,
    OpenSettings,
    OpenSpotlight,
    OpenSettingsFile,
    OpenHelpDocs,
    NewTab,
    CloseTab,
    RefreshDir,
    GoParentFolder,
    GoBack,
    GoForward,
    EditPath,
    SearchFolder,
    ConnectNetwork,
    ConnectFtp,
    OpenTerminal,
    OpenSelected,
    OpenSelectedWith,
    OpenInNewPane,
    CutSelected,
    CopySelected,
    DuplicateSelected,
    PasteItems,
    CopyToOtherPane,
    MoveToOtherPane,
    RenameSelected,
    BatchRename,
    DeleteSelected,
    PermanentDeleteSelected,
    EmptyRecycleBin,
    UndoAction,
    SelectAll,
    InvertSelection,
    ClearSelection,
    CopyPath,
    CopyPathQuoted,
    CopyCurrentDirPath,
    SmartExtract,
    CompressToZip,
    RevealInExplorer,
    OpenProperties,
    ComputeSha256,
    GitToggleMode,
    GitBranchesMenu,
    GitPull,
    GitPush,
    GitFetch,
    GitStageAll,
    GitCommit,
    GitClone,
    GitResolveConflicts,
    GitOperationContinue,
    GitOperationAbort,
    GitOperationSkip,
    GoHome,
    GoDesktop,
    GoDownloads,
    GoDocuments,
    GoPictures,
    GoRecycleBin,
    GoCloudDrives,
    GoNetwork,
    NewWindow,
    RedoAction,
    ToggleSearchRegex,
    SaveCurrentSearch,
    RestoreAllRecycle,
    RecycleProperties,
    OpenPermissions,
    CompressArchive,
    SelectByPattern,
    ComparePanesToggle,
    ResetColumnWidths,
    PreviewToggleMarkdownRaw,
    PreviewToggleHex,
    PreviewCycleHashAlgo,
    GitSubmodules,
    GitBlame,
    GitInteractiveRebase,
    DiffSearch,
    OpenOnboarding,
}

pub const PALETTE_COMMANDS: &[PaletteEntry] = &[
    PaletteEntry { label: "Toggle full screen mode", shortcut: "F11", icon: crate::theme::icons::MAXIMIZE, action: PaletteCmd::ToggleFullScreen },
    PaletteEntry { label: "Toggle compact overlay mode", shortcut: "F12", icon: crate::theme::icons::SPLIT, action: PaletteCmd::ToggleCompactOverlay },
    PaletteEntry { label: "Enter compact overlay mode", shortcut: "Ctrl+Alt+Up", icon: crate::theme::icons::CHEVRON_UP, action: PaletteCmd::EnterCompactOverlay },
    PaletteEntry { label: "Exit compact overlay mode", shortcut: "Ctrl+Alt+Down", icon: crate::theme::icons::CHEVRON_DOWN, action: PaletteCmd::ExitCompactOverlay },
    PaletteEntry { label: "Start search in OmniBar", shortcut: "Ctrl+F, F3", icon: crate::theme::icons::SEARCH, action: PaletteCmd::SearchFolder },
    PaletteEntry { label: "Edit path (Omnibar)", shortcut: "Ctrl+L, Alt+D", icon: crate::theme::icons::RENAME, action: PaletteCmd::EditPath },
    PaletteEntry { label: "Undo last file operation", shortcut: "Ctrl+Z", icon: crate::theme::icons::SYNC, action: PaletteCmd::UndoAction },
    PaletteEntry { label: "Refresh items", shortcut: "Ctrl+R, F5", icon: crate::theme::icons::REFRESH, action: PaletteCmd::RefreshDir },
    PaletteEntry { label: "Go up to parent folder", shortcut: "Alt+Up", icon: crate::theme::icons::CHEVRON_UP, action: PaletteCmd::GoParentFolder },
    PaletteEntry { label: "Go back", shortcut: "Alt+Left", icon: crate::theme::icons::CHEVRON_LEFT, action: PaletteCmd::GoBack },
    PaletteEntry { label: "Go forward", shortcut: "Alt+Right", icon: crate::theme::icons::CHEVRON_RIGHT, action: PaletteCmd::GoForward },
    PaletteEntry { label: "Toggle visibility of hidden items", shortcut: "Ctrl+H", icon: crate::theme::icons::MORE, action: PaletteCmd::ToggleHiddenFiles },
    PaletteEntry { label: "Toggle file name extensions", shortcut: "", icon: crate::theme::icons::RENAME, action: PaletteCmd::ToggleExtensions },
    PaletteEntry { label: "Toggle file sizes", shortcut: "", icon: crate::theme::icons::DOCUMENT, action: PaletteCmd::ToggleFileSizes },
    PaletteEntry { label: "Toggle folder sizes", shortcut: "", icon: crate::theme::icons::FOLDER, action: PaletteCmd::ToggleFolderSizes },
    PaletteEntry { label: "Toggle Color Tags", shortcut: "", icon: crate::theme::icons::TAG, action: PaletteCmd::ToggleTags },
    PaletteEntry { label: "Toggle image & video thumbnails", shortcut: "", icon: crate::theme::icons::IMAGE, action: PaletteCmd::ToggleThumbnails },
    PaletteEntry { label: "Switch icon style (Windows 11 / Minimal)", shortcut: "", icon: crate::theme::icons::GRID, action: PaletteCmd::ToggleIconStyle },
    PaletteEntry { label: "Toggle Preview pane", shortcut: "Space", icon: crate::theme::icons::PREVIEW, action: PaletteCmd::TogglePreview },
    PaletteEntry { label: "Toggle Sidebar", shortcut: "Ctrl+B", icon: crate::theme::icons::PANEL_LEFT_CLOSE, action: PaletteCmd::ToggleSidebar },
    PaletteEntry { label: "Toggle Light / Dark Mica", shortcut: "Ctrl+Shift+M", icon: crate::theme::icons::SUN, action: PaletteCmd::ToggleTheme },
    PaletteEntry { label: "View: Extra large icons", shortcut: "", icon: crate::theme::icons::GRID, action: PaletteCmd::ToggleViewExtraLarge },
    PaletteEntry { label: "View: Large icons", shortcut: "", icon: crate::theme::icons::GRID, action: PaletteCmd::ToggleViewLarge },
    PaletteEntry { label: "View: Medium icons", shortcut: "Ctrl+3", icon: crate::theme::icons::GRID, action: PaletteCmd::ToggleViewMedium },
    PaletteEntry { label: "View: Small icons", shortcut: "", icon: crate::theme::icons::LIST, action: PaletteCmd::ToggleViewSmall },
    PaletteEntry { label: "View: List", shortcut: "Ctrl+1", icon: crate::theme::icons::LIST, action: PaletteCmd::ToggleViewList },
    PaletteEntry { label: "View: Details (with Git info)", shortcut: "Ctrl+2", icon: crate::theme::icons::LIST, action: PaletteCmd::ToggleViewDetails },
    PaletteEntry { label: "View: Tiles", shortcut: "", icon: crate::theme::icons::GRID, action: PaletteCmd::ToggleViewTiles },
    PaletteEntry { label: "View: Content", shortcut: "", icon: crate::theme::icons::LIST, action: PaletteCmd::ToggleViewContent },
    PaletteEntry { label: "View: Miller Columns", shortcut: "Ctrl+4", icon: crate::theme::icons::COLUMNS, action: PaletteCmd::ToggleViewColumns },
    PaletteEntry { label: "Toggle Dual Pane", shortcut: "Ctrl+\\", icon: crate::theme::icons::SPLIT, action: PaletteCmd::ToggleDualPane },
    PaletteEntry { label: "Split pane vertically", shortcut: "Alt+Shift+V", icon: crate::theme::icons::SPLIT, action: PaletteCmd::SplitVertically },
    PaletteEntry { label: "Split pane horizontally", shortcut: "Alt+Shift+H", icon: crate::theme::icons::COLUMNS, action: PaletteCmd::SplitHorizontally },
    PaletteEntry { label: "Swap split panes", shortcut: "", icon: crate::theme::icons::SYNC, action: PaletteCmd::SwapPanes },
    PaletteEntry { label: "Close active split pane", shortcut: "Ctrl+Shift+W", icon: crate::theme::icons::CLOSE, action: PaletteCmd::CloseActivePane },
    PaletteEntry { label: "New tab", shortcut: "Ctrl+T", icon: crate::theme::icons::PLUS, action: PaletteCmd::NewTab },
    PaletteEntry { label: "Close current tab", shortcut: "Ctrl+W", icon: crate::theme::icons::CLOSE, action: PaletteCmd::CloseTab },
    PaletteEntry { label: "Create folder", shortcut: "Ctrl+Shift+N", icon: crate::theme::icons::FOLDER, action: PaletteCmd::NewFolder },
    PaletteEntry { label: "Create text document", shortcut: "", icon: crate::theme::icons::DOCUMENT, action: PaletteCmd::NewTextFile },
    PaletteEntry { label: "Create Markdown note", shortcut: "", icon: crate::theme::icons::DOCUMENT, action: PaletteCmd::NewMarkdownFile },
    PaletteEntry { label: "Create PowerShell script", shortcut: "", icon: crate::theme::icons::CODE, action: PaletteCmd::NewPowerShellFile },
    PaletteEntry { label: "Open selected item", shortcut: "Enter", icon: crate::theme::icons::FOLDER_OPEN, action: PaletteCmd::OpenSelected },
    PaletteEntry { label: "Open item with application picker", shortcut: "", icon: crate::theme::icons::COMMAND, action: PaletteCmd::OpenSelectedWith },
    PaletteEntry { label: "Open selected folder in new pane", shortcut: "", icon: crate::theme::icons::SPLIT, action: PaletteCmd::OpenInNewPane },
    PaletteEntry { label: "Cut selected items", shortcut: "Ctrl+X", icon: crate::theme::icons::CUT, action: PaletteCmd::CutSelected },
    PaletteEntry { label: "Copy selected items", shortcut: "Ctrl+C", icon: crate::theme::icons::COPY, action: PaletteCmd::CopySelected },
    PaletteEntry { label: "Duplicate selected items", shortcut: "Ctrl+D", icon: crate::theme::icons::COPY, action: PaletteCmd::DuplicateSelected },
    PaletteEntry { label: "Paste items from clipboard", shortcut: "Ctrl+V", icon: crate::theme::icons::PASTE, action: PaletteCmd::PasteItems },
    PaletteEntry { label: "Copy selected items to other pane", shortcut: "", icon: crate::theme::icons::COPY, action: PaletteCmd::CopyToOtherPane },
    PaletteEntry { label: "Move selected items to other pane", shortcut: "", icon: crate::theme::icons::SPLIT, action: PaletteCmd::MoveToOtherPane },
    PaletteEntry { label: "Copy selected item path", shortcut: "Ctrl+Shift+C", icon: crate::theme::icons::LINK, action: PaletteCmd::CopyPath },
    PaletteEntry { label: "Copy selected item path with quotes", shortcut: "Ctrl+Alt+C", icon: crate::theme::icons::LINK, action: PaletteCmd::CopyPathQuoted },
    PaletteEntry { label: "Copy current directory path", shortcut: "", icon: crate::theme::icons::COPY, action: PaletteCmd::CopyCurrentDirPath },
    PaletteEntry { label: "Rename selected item", shortcut: "F2", icon: crate::theme::icons::RENAME, action: PaletteCmd::RenameSelected },
    PaletteEntry { label: "Batch rename selected items", shortcut: "", icon: crate::theme::icons::RENAME, action: PaletteCmd::BatchRename },
    PaletteEntry { label: "Select all items", shortcut: "Ctrl+A", icon: crate::theme::icons::CHECK, action: PaletteCmd::SelectAll },
    PaletteEntry { label: "Invert selection", shortcut: "", icon: crate::theme::icons::CHECK, action: PaletteCmd::InvertSelection },
    PaletteEntry { label: "Clear selection", shortcut: "Esc", icon: crate::theme::icons::CLOSE, action: PaletteCmd::ClearSelection },
    PaletteEntry { label: "Delete selected items", shortcut: "Del", icon: crate::theme::icons::TRASH, action: PaletteCmd::DeleteSelected },
    PaletteEntry { label: "Permanently delete selected items", shortcut: "Shift+Del", icon: crate::theme::icons::TRASH, action: PaletteCmd::PermanentDeleteSelected },
    PaletteEntry { label: "Empty Recycle Bin", shortcut: "", icon: crate::theme::icons::TRASH, action: PaletteCmd::EmptyRecycleBin },
    PaletteEntry { label: "Compress selected items to ZIP", shortcut: "", icon: crate::theme::icons::ARCHIVE, action: PaletteCmd::CompressToZip },
    PaletteEntry { label: "Extract archive", shortcut: "Ctrl+Shift+E", icon: crate::theme::icons::ARCHIVE, action: PaletteCmd::SmartExtract },
    PaletteEntry { label: "Compute SHA-256 hash", shortcut: "", icon: crate::theme::icons::SHIELD, action: PaletteCmd::ComputeSha256 },
    PaletteEntry { label: "Reveal in File Explorer", shortcut: "", icon: crate::theme::icons::FOLDER, action: PaletteCmd::RevealInExplorer },
    PaletteEntry { label: "Open properties", shortcut: "Alt+Enter", icon: crate::theme::icons::INFO, action: PaletteCmd::OpenProperties },
    PaletteEntry { label: "Open Terminal here", shortcut: "Ctrl+`", icon: crate::theme::icons::TERMINAL, action: PaletteCmd::OpenTerminal },
    PaletteEntry { label: "Connect FTP / FTPS server...", shortcut: "", icon: crate::theme::icons::GLOBE, action: PaletteCmd::ConnectFtp },
    PaletteEntry { label: "Connect network share (UNC)...", shortcut: "", icon: crate::theme::icons::GLOBE, action: PaletteCmd::ConnectNetwork },
    PaletteEntry { label: "Git: Toggle Details Mode", shortcut: "", icon: crate::theme::icons::GIT_BRANCH, action: PaletteCmd::GitToggleMode },
    PaletteEntry { label: "Git: Branches & Sync menu", shortcut: "", icon: crate::theme::icons::GIT_BRANCH, action: PaletteCmd::GitBranchesMenu },
    PaletteEntry { label: "Git: Pull", shortcut: "", icon: crate::theme::icons::DOWNLOAD, action: PaletteCmd::GitPull },
    PaletteEntry { label: "Git: Push", shortcut: "", icon: crate::theme::icons::UPLOAD, action: PaletteCmd::GitPush },
    PaletteEntry { label: "Git: Fetch", shortcut: "", icon: crate::theme::icons::SYNC, action: PaletteCmd::GitFetch },
    PaletteEntry { label: "Git: Stage all changes", shortcut: "", icon: crate::theme::icons::PLUS, action: PaletteCmd::GitStageAll },
    PaletteEntry { label: "Git: Commit staged", shortcut: "", icon: crate::theme::icons::CHECK, action: PaletteCmd::GitCommit },
    PaletteEntry { label: "Git: Clone repository URL", shortcut: "", icon: crate::theme::icons::GIT_BRANCH, action: PaletteCmd::GitClone },
    PaletteEntry { label: "Git: Resolve conflicts...", shortcut: "", icon: crate::theme::icons::SHIELD, action: PaletteCmd::GitResolveConflicts },
    PaletteEntry { label: "Git: Continue merge / rebase", shortcut: "", icon: crate::theme::icons::CHECK, action: PaletteCmd::GitOperationContinue },
    PaletteEntry { label: "Git: Skip current rebase commit", shortcut: "", icon: crate::theme::icons::CHEVRON_RIGHT, action: PaletteCmd::GitOperationSkip },
    PaletteEntry { label: "Git: Abort merge / rebase", shortcut: "", icon: crate::theme::icons::CLOSE, action: PaletteCmd::GitOperationAbort },
    PaletteEntry { label: "Go to Home", shortcut: "", icon: crate::theme::icons::HOME, action: PaletteCmd::GoHome },
    PaletteEntry { label: "Go to Desktop", shortcut: "", icon: crate::theme::icons::MONITOR, action: PaletteCmd::GoDesktop },
    PaletteEntry { label: "Go to Downloads", shortcut: "", icon: crate::theme::icons::DOWNLOAD, action: PaletteCmd::GoDownloads },
    PaletteEntry { label: "Go to Documents", shortcut: "", icon: crate::theme::icons::DOCUMENT, action: PaletteCmd::GoDocuments },
    PaletteEntry { label: "Go to Pictures", shortcut: "", icon: crate::theme::icons::IMAGE, action: PaletteCmd::GoPictures },
    PaletteEntry { label: "Go to Recycle Bin", shortcut: "", icon: crate::theme::icons::TRASH, action: PaletteCmd::GoRecycleBin },
    PaletteEntry { label: "Go to Cloud Drives", shortcut: "", icon: crate::theme::icons::CLOUD, action: PaletteCmd::GoCloudDrives },
    PaletteEntry { label: "Go to Network", shortcut: "", icon: crate::theme::icons::GLOBE, action: PaletteCmd::GoNetwork },
    PaletteEntry { label: "Open Global Spotlight (Alt+Space)", shortcut: "Alt+Space", icon: crate::theme::icons::SEARCH, action: PaletteCmd::OpenSpotlight },
    PaletteEntry { label: "Open Settings", shortcut: "Ctrl+,", icon: crate::theme::icons::GEAR, action: PaletteCmd::OpenSettings },
    PaletteEntry { label: "Open settings file (settings.ini)", shortcut: "Ctrl+Shift+,", icon: crate::theme::icons::CODE, action: PaletteCmd::OpenSettingsFile },
    PaletteEntry { label: "Open online documentation", shortcut: "F1", icon: crate::theme::icons::INFO, action: PaletteCmd::OpenHelpDocs },
    PaletteEntry { label: "New window", shortcut: "", icon: crate::theme::icons::OPEN_NEW_WINDOW, action: PaletteCmd::NewWindow },
    PaletteEntry { label: "Redo last file operation", shortcut: "Ctrl+Y", icon: crate::theme::icons::SYNC, action: PaletteCmd::RedoAction },
    PaletteEntry { label: "Toggle regex search mode", shortcut: "", icon: crate::theme::icons::FILTER, action: PaletteCmd::ToggleSearchRegex },
    PaletteEntry { label: "Save current search", shortcut: "", icon: crate::theme::icons::STAR, action: PaletteCmd::SaveCurrentSearch },
    PaletteEntry { label: "Restore all items from Recycle Bin", shortcut: "", icon: crate::theme::icons::TRASH, action: PaletteCmd::RestoreAllRecycle },
    PaletteEntry { label: "Recycle Bin properties", shortcut: "", icon: crate::theme::icons::INFO, action: PaletteCmd::RecycleProperties },
    PaletteEntry { label: "View NTFS permissions", shortcut: "", icon: crate::theme::icons::LOCK, action: PaletteCmd::OpenPermissions },
    PaletteEntry { label: "Compress to archive...", shortcut: "", icon: crate::theme::icons::ARCHIVE, action: PaletteCmd::CompressArchive },
    PaletteEntry { label: "Select items by pattern...", shortcut: "", icon: crate::theme::icons::FILTER, action: PaletteCmd::SelectByPattern },
    PaletteEntry { label: "Compare panes", shortcut: "", icon: crate::theme::icons::SPLIT, action: PaletteCmd::ComparePanesToggle },
    PaletteEntry { label: "Reset Details column widths", shortcut: "", icon: crate::theme::icons::COLUMNS, action: PaletteCmd::ResetColumnWidths },
    PaletteEntry { label: "Preview: Toggle raw Markdown", shortcut: "", icon: crate::theme::icons::CODE, action: PaletteCmd::PreviewToggleMarkdownRaw },
    PaletteEntry { label: "Preview: Toggle Hex view", shortcut: "", icon: crate::theme::icons::CODE, action: PaletteCmd::PreviewToggleHex },
    PaletteEntry { label: "Preview: Cycle hash algorithm", shortcut: "", icon: crate::theme::icons::SHIELD, action: PaletteCmd::PreviewCycleHashAlgo },
    PaletteEntry { label: "Git: Submodules...", shortcut: "", icon: crate::theme::icons::GIT_BRANCH, action: PaletteCmd::GitSubmodules },
    PaletteEntry { label: "Git: Blame file", shortcut: "", icon: crate::theme::icons::EYE, action: PaletteCmd::GitBlame },
    PaletteEntry { label: "Git: Interactive rebase...", shortcut: "", icon: crate::theme::icons::HISTORY, action: PaletteCmd::GitInteractiveRebase },
    PaletteEntry { label: "Diff: Search in diff", shortcut: "", icon: crate::theme::icons::SEARCH, action: PaletteCmd::DiffSearch },
    PaletteEntry { label: "Open welcome onboarding guide", shortcut: "", icon: crate::theme::icons::INFO, action: PaletteCmd::OpenOnboarding },
];

pub struct PreviewCache {
    pub gen_id: u64,
    pub path: Option<PathBuf>,
    pub data: Option<QuickPreviewData>,
    pub git_diff: Option<(PathBuf, bool, Vec<DiffLine>)>,
    pub show_git_diff: bool,
    pub diff_scroll_y: f32,
    pub diff_target_scroll_y: f32,
    pub diff_max_scroll: f32,
    pub image_bmp: Option<(PathBuf, ID2D1Bitmap1)>,
    pub pdf_pages: HashMap<u32, ID2D1Bitmap1>,
    pub pdf_requested: HashSet<u32>,
    pub pdf_scroll_y: f32,
    pub pdf_target_scroll_y: f32,
    pub pdf_max_scroll: f32,
    pub sha256: HashMap<PathBuf, String>,
    pub markdown_raw: bool,
    pub hex_mode: bool,
    pub hash_algo: PreviewHashAlgo,
    pub multi_hashes: HashMap<PathBuf, crate::fs::hash::MultiHashDigest>,
    pub svg_bitmap: Option<ID2D1Bitmap1>,
    pub gif_frames: Vec<(ID2D1Bitmap1, u32)>,
    pub gif_frame_idx: usize,
    pub gif_last_tick: Instant,
    pub font_bitmap: Option<ID2D1Bitmap1>,
    pub audio_playing: bool,
    pub audio_pos_ms: u64,
    pub audio_total_ms: u64,
    pub diff_search: DiffSearchState,
    pub blame_lines: Vec<crate::git::GitBlameLine>,
    pub blame_loading: bool,
    pub show_blame: bool,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self {
            gen_id: 0,
            path: None,
            data: None,
            git_diff: None,
            show_git_diff: true,
            diff_scroll_y: 0.0,
            diff_target_scroll_y: 0.0,
            diff_max_scroll: 0.0,
            image_bmp: None,
            pdf_pages: HashMap::new(),
            pdf_requested: HashSet::new(),
            pdf_scroll_y: 0.0,
            pdf_target_scroll_y: 0.0,
            pdf_max_scroll: 0.0,
            sha256: HashMap::new(),
            markdown_raw: false,
            hex_mode: false,
            hash_algo: PreviewHashAlgo::Sha256,
            multi_hashes: HashMap::new(),
            svg_bitmap: None,
            gif_frames: Vec::new(),
            gif_frame_idx: 0,
            gif_last_tick: Instant::now(),
            font_bitmap: None,
            audio_playing: false,
            audio_pos_ms: 0,
            audio_total_ms: 0,
            diff_search: DiffSearchState::default(),
            blame_lines: Vec::new(),
            blame_loading: false,
            show_blame: false,
        }
    }
}

pub struct MarqueeState {
    pub pane_id: usize,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Dir {
        pane_id: Option<usize>,
        dir: PathBuf,
        label: String,
        is_copy: bool,
    },
    OpenWith {
        app_path: PathBuf,
        label: String,
    },
    RecycleBin,
    FtpUpload {
        pane_id: usize,
        loc: FtpLocation,
    },
    FtpDownload {
        pane_id: usize,
        src_loc: FtpLocation,
        dest_dir: PathBuf,
    },
}

#[derive(Clone, Debug)]
pub struct ExternalDragState {
    pub paths: Vec<PathBuf>,
    pub x: f32,
    pub y: f32,
    pub ctrl_held: bool,
    pub shift_held: bool,
}

#[derive(Clone, Debug)]
pub struct FileDragState {
    pub src_pane: usize,
    pub paths: Vec<PathBuf>,
    pub items: Vec<FileEntry>,
    pub archive_source: Option<(PathBuf, Vec<String>)>,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub ctrl_held: bool,
    pub shift_held: bool,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct TabDragState {
    pub tab_id: u64,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub active: bool,
    pub insert_idx: Option<usize>,
    pub tearoff: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropSplitSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Warning,
    Error,
    Info,
    Loading,
}

impl ToastKind {
    pub fn classify(msg: &str) -> Self {
        let m = msg.to_ascii_lowercase();
        if m.contains("failed")
            || m.contains("error")
            || m.contains("fatal:")
            || m.contains("cannot ")
            || m.contains("could not")
            || m.contains("unable to")
            || m.contains("denied")
            || m.contains("rejected")
            || m.contains("conflict")
            || m.contains("timed out")
            || m.contains("not found")
            || m.contains("not allowed")
            || m.contains("does not exist")
            || m.contains("invalid")
            || m.contains("unsupported")
            || m.contains("blocked")
            || m.starts_with("fail ")
        {
            Self::Error
        } else if m.contains("nothing to undo")
            || m.contains("no local changes")
            || m.contains("no file names")
            || m.contains("select an item")
            || m.contains("select item")
            || m.contains("select a folder")
            || m.contains("select an archive")
            || m.contains("enter a ")
            || m.contains("clipboard has no")
            || m.contains("not inside a git")
            || m.contains("skipped")
            || m.contains("not supported")
            || m.contains("duplicate ")
        {
            Self::Warning
        } else if m.contains("copied")
            || m.contains("moved")
            || m.contains("pasted")
            || m.contains("duplicated")
            || m.contains("created")
            || m.contains("restored")
            || m.contains("emptied")
            || m.contains("pinned")
            || m.contains("unpinned")
            || m.contains("removed")
            || m.contains("renamed")
            || m.contains("compressed")
            || m.contains("extracted")
            || m.contains("undid")
            || m.contains("deleted")
            || m.contains("connected")
            || m.contains("disconnected")
            || m.contains("mounted")
            || m.contains("highlight color set")
            || m.contains("added")
            || m.contains("updated")
            || m.contains("ejected")
            || m.contains("committed")
            || m.contains("staged")
            || m.contains("unstaged")
            || m.contains("switched")
            || m.contains("cloned")
            || m.contains("pulled")
            || m.contains("pushed")
            || m.contains("fetched")
            || m.contains("stashed")
            || m.contains("applied")
        {
            Self::Success
        } else {
            Self::Info
        }
    }
}

pub struct ToastState {
    pub id: u64,
    pub key: Option<String>,
    pub message: String,
    pub compact_msg: String,
    pub kind: ToastKind,
    pub created_at: Instant,
    pub expires_at: Instant,
    pub rect: Rect,
    pub hovered: bool,
    pub anim_y: f32,
    pub target_y: f32,
    pub layout_cache_w: f32,
    pub cached_text_w: f32,
    pub cached_longest_w: f32,
    pub cached_lines: Vec<String>,
    pub cached_long_err: bool,
}

fn norm_path_key(path: &std::path::Path) -> String {
    path.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

pub fn default_sidebar_id_for_path(places: &KnownPlaces, path: &std::path::Path) -> Option<&'static str> {
    let target = norm_path_key(path);
    if target.is_empty() {
        return None;
    }
    if target == norm_path_key(&places.desktop) {
        Some("desktop")
    } else if target == norm_path_key(&places.downloads) {
        Some("downloads")
    } else if target == norm_path_key(&places.documents) {
        Some("documents")
    } else if target == norm_path_key(&places.pictures) {
        Some("pictures")
    } else {
        None
    }
}

pub fn is_default_qa_path(places: &KnownPlaces, path: &std::path::Path) -> bool {
    let target = norm_path_key(path);
    if target.is_empty() {
        return false;
    }
    [
        &places.desktop,
        &places.downloads,
        &places.documents,
        &places.pictures,
        &places.music,
        &places.videos,
    ]
    .iter()
    .any(|p| target == norm_path_key(p))
        || places.repos.as_ref().is_some_and(|r| target == norm_path_key(r))
}

pub fn is_pinned_in_quick_access(places: &KnownPlaces, settings: &crate::theme::AppSettings, path: &std::path::Path) -> bool {
    let target = norm_path_key(path);
    if target.is_empty() {
        return false;
    }
    if settings.hidden_qa_paths.iter().any(|p| norm_path_key(p) == target) {
        return false;
    }
    is_default_qa_path(places, path)
        || settings.pinned_qa_paths.iter().any(|p| norm_path_key(p) == target)
}

pub fn is_pinned_in_sidebar(places: &KnownPlaces, settings: &crate::theme::AppSettings, path: &std::path::Path) -> bool {
    let target = norm_path_key(path);
    if target.is_empty() {
        return false;
    }
    if let Some(def_id) = default_sidebar_id_for_path(places, path) {
        !settings.hidden_sidebar_ids.iter().any(|id| id == def_id)
            || settings.pinned_sidebar_paths.iter().any(|p| norm_path_key(p) == target)
    } else {
        settings.pinned_sidebar_paths.iter().any(|p| norm_path_key(p) == target)
    }
}

pub fn pin_to_quick_access(places: &KnownPlaces, settings: &mut crate::theme::AppSettings, path: PathBuf) {
    let target = norm_path_key(&path);
    settings.hidden_qa_paths.retain(|p| norm_path_key(p) != target);
    if is_default_qa_path(places, &path) {
        settings.pinned_qa_paths.retain(|p| norm_path_key(p) != target);
    } else if !settings.pinned_qa_paths.iter().any(|p| norm_path_key(p) == target) {
        settings.pinned_qa_paths.push(path);
    }
}

pub fn unpin_from_quick_access(places: &KnownPlaces, settings: &mut crate::theme::AppSettings, path: PathBuf) {
    let target = norm_path_key(&path);
    settings.pinned_qa_paths.retain(|p| norm_path_key(p) != target);
    if is_default_qa_path(places, &path)
        && !settings.hidden_qa_paths.iter().any(|p| norm_path_key(p) == target)
    {
        settings.hidden_qa_paths.push(path);
    }
}

pub fn pin_to_sidebar(places: &KnownPlaces, settings: &mut crate::theme::AppSettings, path: PathBuf) {
    let target = norm_path_key(&path);
    if let Some(def_id) = default_sidebar_id_for_path(places, &path) {
        settings.hidden_sidebar_ids.retain(|id| id != def_id);
        settings.pinned_sidebar_paths.retain(|p| norm_path_key(p) != target);
    } else if !settings.pinned_sidebar_paths.iter().any(|p| norm_path_key(p) == target) {
        settings.pinned_sidebar_paths.push(path);
    }
}

pub fn remove_from_sidebar(settings: &mut crate::theme::AppSettings, id: String, path: Option<PathBuf>) {
    if let Some(p) = path {
        let target = norm_path_key(&p);
        settings.pinned_sidebar_paths.retain(|x| norm_path_key(x) != target);
    }
    if !id.starts_with("pin-sb-") && id != "home" && !settings.hidden_sidebar_ids.contains(&id) {
        settings.hidden_sidebar_ids.push(id);
    }
}

pub fn build_sidebar_groups(places: &KnownPlaces, settings: &crate::theme::AppSettings) -> Vec<(&'static str, Vec<SidebarItem>)> {
    use crate::theme::icons;
    let repinned_defaults: std::collections::HashSet<&'static str> = settings
        .pinned_sidebar_paths
        .iter()
        .filter_map(|p| default_sidebar_id_for_path(places, p))
        .collect();
    let is_hidden = |id: &str| {
        !repinned_defaults.contains(id) && settings.hidden_sidebar_ids.iter().any(|h| h == id)
    };

    let mut pinned = Vec::new();
    for item in [
        SidebarItem {
            id: "home".into(),
            label: "Home".into(),
            icon: icons::HOME,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Home,
        },
        SidebarItem {
            id: "desktop".into(),
            label: "Desktop".into(),
            icon: icons::MONITOR,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Path(places.desktop.clone()),
        },
        SidebarItem {
            id: "downloads".into(),
            label: "Downloads".into(),
            icon: icons::DOWNLOAD,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Path(places.downloads.clone()),
        },
        SidebarItem {
            id: "documents".into(),
            label: "Documents".into(),
            icon: icons::DOCUMENT,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Path(places.documents.clone()),
        },
        SidebarItem {
            id: "pictures".into(),
            label: "Pictures".into(),
            icon: icons::IMAGE,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Path(places.pictures.clone()),
        },
        SidebarItem {
            id: "trash".into(),
            label: "Recycle Bin".into(),
            icon: icons::TRASH,
            indent: false,
            dot_color: None,
            target: SidebarTarget::RecycleBin,
        },
    ] {
        if item.id == "home" || !is_hidden(&item.id) {
            pinned.push(item);
        }
    }
    for (idx, p) in settings.pinned_sidebar_paths.iter().enumerate() {
        if default_sidebar_id_for_path(places, p).is_some() {
            continue;
        }
        if p.is_dir() {
            let label = p
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string());
            pinned.push(SidebarItem {
                id: format!("pin-sb-{idx}"),
                label,
                icon: icons::FOLDER,
                indent: false,
                dot_color: None,
                target: SidebarTarget::Path(p.clone()),
            });
        }
    }

    let cloud_paths: std::collections::HashSet<String> = places
        .cloud_drives
        .iter()
        .filter(|c| !c.path.as_os_str().is_empty())
        .map(|c| c.path.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase())
        .collect();

    let mut drives: Vec<SidebarItem> = places
        .drives
        .iter()
        .filter(|d| {
            let norm = d.path.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
            let is_cloud_mount = cloud_paths.contains(&norm)
                || d.label.to_ascii_lowercase().starts_with("google drive");
            !is_cloud_mount && !is_hidden(&d.id)
        })
        .map(|d| SidebarItem {
            id: d.id.clone(),
            label: d.label.clone(),
            icon: icons::DRIVE,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Path(d.path.clone()),
        })
        .collect();

    for (idx, info) in places.cloud_drives.iter().enumerate() {
        let id = format!("cloud-{idx}");
        if !is_hidden(&id) {
            let clean_label = info
                .name
                .split(" (")
                .next()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(&info.name)
                .to_string();
            let target = if let Some(ref exe) = info.launch_exe {
                if !info.path.is_dir() {
                    SidebarTarget::LaunchCloud {
                        name: clean_label.clone(),
                        provider: info.provider,
                        exe: exe.clone(),
                    }
                } else {
                    SidebarTarget::Path(info.path.clone())
                }
            } else {
                SidebarTarget::Path(info.path.clone())
            };
            drives.push(SidebarItem {
                id,
                label: clean_label,
                icon: icons::CLOUD,
                indent: false,
                dot_color: None,
                target,
            });
        }
    }
    if !is_hidden("cloud") {
        drives.push(SidebarItem {
            id: "cloud".into(),
            label: "Cloud Drives".into(),
            icon: icons::CLOUD,
            indent: false,
            dot_color: None,
            target: SidebarTarget::CloudRoot,
        });
    }
    if !is_hidden("network") {
        drives.push(SidebarItem {
            id: "network".into(),
            label: "Network".into(),
            icon: icons::GLOBE,
            indent: false,
            dot_color: None,
            target: SidebarTarget::Network,
        });
    }

    let tags = FileTag::ALL
        .iter()
        .map(|&t| SidebarItem {
            id: format!("tag-{}", t.name().to_ascii_lowercase()),
            label: t.name().into(),
            icon: icons::TAG,
            indent: false,
            dot_color: Some(t.color()),
            target: SidebarTarget::Tag(t),
        })
        .collect();

    vec![
        ("", pinned),
        ("DRIVES", drives),
        ("TAGS", tags),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::filter_palette;

    #[test]
    fn palette_commands_integrity_and_filtering() {
        assert!(!PALETTE_COMMANDS.is_empty());
        let mut seen = HashSet::new();
        for entry in PALETTE_COMMANDS {
            assert!(!entry.label.trim().is_empty(), "empty palette label");
            assert!(
                !entry.label.chars().any(|c| c.is_control()),
                "control char in palette label: {:?}",
                entry.label
            );
            assert!(
                !entry.shortcut.chars().any(|c| c.is_control()),
                "control char in shortcut: {:?}",
                entry.shortcut
            );
            assert!(seen.insert(entry.label), "duplicate palette label: {}", entry.label);
        }

        let all = filter_palette("");
        assert_eq!(all.len(), PALETTE_COMMANDS.len());

        let lower = filter_palette("split pane");
        let upper = filter_palette("SPLIT PANE");
        let mixed = filter_palette("SpLiT pAnE");
        assert!(!lower.is_empty());
        assert_eq!(lower, upper);
        assert_eq!(lower, mixed);

        for query in [
            "مرحبا بالعالم",
            "שלום עולם",
            "日本語テスト",
            "🦀🔥📁",
            "\u{200F}\u{202B}settings\u{202C}",
            "   ",
            "zzzz_nonexistent_command_xyz",
        ] {
            let res = filter_palette(query);
            for idx in res {
                assert!(idx < PALETTE_COMMANDS.len());
            }
        }
    }

    #[test]
    fn settings_categories_and_state_defaults() {
        assert_eq!(SettingsCategory::ALL.len(), 5);
        assert_eq!(SettingsCategory::ALL[0], SettingsCategory::Appearance);
        assert_eq!(SettingsCategory::ALL[1], SettingsCategory::FilesBrowsing);
        assert_eq!(SettingsCategory::ALL[2], SettingsCategory::LayoutNavigation);
        assert_eq!(SettingsCategory::ALL[3], SettingsCategory::SpotlightSystem);
        assert_eq!(SettingsCategory::ALL[4], SettingsCategory::ShortcutsAbout);

        let mut labels = HashSet::new();
        for &cat in SettingsCategory::ALL {
            assert!(!cat.label().trim().is_empty());
            assert!(!cat.subtitle().trim().is_empty());
            assert!(labels.insert(cat.label()));
        }

        let git_tree = GitTreeState::default();
        assert!(!git_tree.loading_history);
        assert!(git_tree.entries.is_empty());
        assert_eq!(git_tree.max_lanes, 1);
        assert_eq!(git_tree.graph_scroll_y, 0.0);
        assert_eq!(git_tree.diff_scroll_y, 0.0);
        assert_eq!(git_tree.working_scroll_y, 0.0);

        let pane = PaneState::new(0, PathBuf::from("C:\\"));
        assert_eq!(pane.id, 0);
        assert!(pane.selected.is_empty());
        assert_eq!(pane.selected_bytes, 0);
        assert!(pane.loading);
        assert_eq!(pane.scroll_y, 0.0);
        assert_eq!(pane.view_mode, ViewMode::List);
        assert_eq!(pane.sort_by, SortBy::Name);
        assert!(pane.sort_asc);

        let modal = ActiveModal::CommandPalette {
            input: TextInput::new("Type a command..."),
            selected_idx: 0,
            scroll_offset: 0,
        };
        if let ActiveModal::CommandPalette { input, selected_idx, scroll_offset } = modal {
            assert_eq!(selected_idx, 0);
            assert_eq!(scroll_offset, 0);
            assert!(input.text.is_empty());
            assert_eq!(input.cursor, 0);
        } else {
            panic!("unexpected modal variant");
        }

        let targets = [
            SettingsKbdTarget {
                action: HitAction::SettingsToggleTheme,
                left_action: None,
                right_action: None,
                scroll_range: None,
                is_text_input: false,
            },
            SettingsKbdTarget {
                action: HitAction::SettingsFocusSearch,
                left_action: None,
                right_action: None,
                scroll_range: Some((0.0, 400.0)),
                is_text_input: true,
            },
        ];
        let mut focus_idx: usize = 0;
        focus_idx = (focus_idx + 1).min(targets.len().saturating_sub(1));
        assert_eq!(focus_idx, 1);
        focus_idx = focus_idx.saturating_sub(1);
        assert_eq!(focus_idx, 0);
    }
}
