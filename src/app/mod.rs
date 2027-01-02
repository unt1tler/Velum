pub mod render;
pub mod state;
pub mod text_input;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use parking_lot::Mutex;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Gdi::{ClientToScreen, DeleteObject, HBITMAP};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

use crate::fs::ops::{self, UndoAction};
use crate::fs::search::{
    matches_filters, matches_name_tokens, now_unix_secs, parse_query, parse_query_with_opts,
    tokenize_text, SimpleRegex,
};
use crate::fs::shell_verbs::{ShellVerb, ShellVerbEngine};
use crate::fs::{
    FileEntry, FileKind, FileTag, FsEngine, FsEvent, IconPayload, IconRequest, KnownPlaces,
    StockKind, discover_places_fast, scan_directory_with_tags,
};
use crate::ftp::{FtpCommand, FtpEngine, FtpEvent, FtpLocation, parse_ftp_url};
use crate::gfx::{FontKey, Renderer, SendableD3DDevice, spawn_hardware_device_warmup};

struct StartupPrewarm {
    places: KnownPlaces,
    actual_win_e: bool,
}

static STARTUP_PREWARM: OnceLock<Mutex<Option<std::thread::JoinHandle<StartupPrewarm>>>> =
    OnceLock::new();
static CACHED_FAST_PLACES: OnceLock<KnownPlaces> = OnceLock::new();
static CACHED_DISK_ICONS: OnceLock<Vec<(String, u32, u32, Arc<[u8]>)>> = OnceLock::new();

pub fn prewarm_startup() {
    let slot = STARTUP_PREWARM.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock();
    if guard.is_none() {
        *guard = Some(std::thread::spawn(|| {
            let places = CACHED_FAST_PLACES
                .get_or_init(discover_places_fast)
                .clone();
            StartupPrewarm {
                places,
                actual_win_e: ops::is_win_e_explorer_replaced(),
            }
        }));
    }
}

fn take_prewarm_startup() -> StartupPrewarm {
    if let Some(slot) = STARTUP_PREWARM.get() {
        if let Some(handle) = slot.lock().take() {
            if let Ok(res) = handle.join() {
                return res;
            }
        }
    }
    let places = CACHED_FAST_PLACES
        .get_or_init(discover_places_fast)
        .clone();
    StartupPrewarm {
        places,
        actual_win_e: ops::is_win_e_explorer_replaced(),
    }
}

struct IconPrewarm {
    disk_icons: Vec<(String, u32, u32, Arc<[u8]>)>,
    core_icons: Vec<(String, IconPayload)>,
}

static ICON_PREWARM: OnceLock<Mutex<Option<std::thread::JoinHandle<IconPrewarm>>>> =
    OnceLock::new();

pub fn prewarm_icons() {
    let slot = ICON_PREWARM.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock();
    if guard.is_none() {
        *guard = Some(std::thread::spawn(|| {
            let disk_icons = CACHED_DISK_ICONS
                .get_or_init(crate::fs::load_disk_icon_cache)
                .clone();
            IconPrewarm {
                disk_icons,
                core_icons: Vec::new(),
            }
        }));
    }
}

fn take_prewarm_icons() -> IconPrewarm {
    if let Some(slot) = ICON_PREWARM.get() {
        if let Some(handle) = slot.lock().take() {
            if let Ok(res) = handle.join() {
                return res;
            }
        }
    }
    let disk_icons = CACHED_DISK_ICONS
        .get_or_init(crate::fs::load_disk_icon_cache)
        .clone();
    IconPrewarm {
        disk_icons,
        core_icons: Vec::new(),
    }
}

fn is_frame1_essential_icon_key(k: &str) -> bool {
    k.starts_with("__")
        || k.starts_with("nav:")
        || k.starts_with("qa:")
        || k.starts_with("drive:")
        || k.starts_with("stock:")
        || k.starts_with("cloud_logo:")
}

pub(crate) fn is_permanent_icon_key(k: &str) -> bool {
    k.starts_with("__")
        || k.starts_with("nav:")
        || k.starts_with("qa:")
        || k.starts_with("drive:")
        || k.starts_with("stock:")
        || k.starts_with("app:")
        || k.starts_with("shellnew:")
        || k.starts_with("cloud_logo:")
        || matches!(
            k,
            "ext_lg:txt"
                | "ext_lg:ps1"
                | "ext_lg:md"
                | "ext_lg:zip"
                | "ext_lg:lnk"
                | "ext_sm:"
                | "ext_sm:txt"
                | "ext_sm:png"
                | "ext_sm:jpg"
                | "ext_sm:pdf"
                | "ext_sm:zip"
                | "ext_sm:exe"
                | "ext_sm:lnk"
                | "ext_sm:mp4"
        )
}

fn is_permanent_disk_cache_key(k: &str) -> bool {
    k.starts_with("__")
        || k.starts_with("stock:")
        || k.starts_with("nav:")
        || k.starts_with("qa:")
        || k.starts_with("drive:")
        || k.starts_with("ext_sm:")
        || k.starts_with("ext_lg:")
        || k.starts_with("app:")
        || k.starts_with("shellnew:")
}

#[derive(Clone, Debug)]
pub(crate) enum SpecialFolderHint {
    Qa {
        qa_key: &'static str,
        nav_key: &'static str,
    },
    Cloud {
        nav_key: String,
        logo_light: Option<&'static str>,
        logo_dark: Option<&'static str>,
        is_onedrive: bool,
    },
    Drive {
        drv_key: String,
        nav_key: String,
    },
}
use crate::git::{GitCommand, GitEngine, GitEvent};
use crate::layout::{ShellLayout, ShellLayoutEngine};
use crate::platform::{self, CursorKind, Modifiers, MouseButton, PlatformEvent, Window, WindowHandler};
use crate::theme;

use self::state::*;
use self::text_input::TextInput;

pub struct VelumApp {
    pub hwnd: HWND,
    pub gfx: Option<Renderer>,
    pub layout_engine: ShellLayoutEngine,
    pub layout: ShellLayout,
    pub fs: FsEngine,
    pub shell_verbs: ShellVerbEngine,
    pub shell_new_items: Vec<crate::fs::shell_new::ShellNewItem>,
    pub pending_spotlight_spawn: bool,
    pub git: GitEngine,
    pub ftp: FtpEngine,
    pub places: KnownPlaces,
    pub cloud_key_cache: Vec<(String, String)>,
    pub drive_key_cache: Vec<(String, String, String)>,
    pub(crate) special_folder_map: HashMap<String, SpecialFolderHint>,
    pub(crate) special_probe_buf: std::cell::RefCell<String>,
    pub sidebar_groups: Vec<(&'static str, Vec<SidebarItem>)>,
    pub active_nav: String,
    pub sidebar_collapsed: bool,
    pub sidebar_w: f32,
    pub sidebar_target_w: f32,
    pub sidebar_scroll_y: f32,
    pub sidebar_target_scroll_y: f32,
    pub sidebar_max_scroll: f32,
    pub tabs: Vec<TabState>,
    pub active_tab_id: u64,
    next_tab_id: u64,
    pub panes: Vec<PaneState>,
    pub active_pane_idx: usize,
    pub dual_pane: bool,
    pub split_vertical: bool,
    pub split_ratio: f32,
    pub resizing_split: bool,
    pub preview_open: bool,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub show_file_sizes: bool,
    pub show_folder_sizes: bool,
    pub show_tags: bool,
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub is_compact_overlay: bool,
    pub saved_win_rect: Option<RECT>,
    pub saved_was_maximized: bool,
    pub settings: theme::AppSettings,
    pub git_branch_tab_remotes: bool,
    pub git_branch_scroll: usize,
    pending_commit_draft: Option<(PathBuf, String, String, bool)>,
    pub palette: theme::Palette,
    pub focus: FocusField,
    pub path_input: TextInput,
    pub search_input: TextInput,
    pub inline_rename: Option<InlineRenameState>,
    pub batch_rename: Option<BatchRenameState>,
    pub active_menu: Option<ActiveMenu>,
    pub active_modal: Option<ActiveModal>,
    pub preview: PreviewCache,
    pub icon_cache: HashMap<String, ID2D1Bitmap1>,
    pub cpu_icon_cache: HashMap<String, (u32, u32, Arc<[u8]>)>,
    icon_aliases: HashMap<String, Vec<String>>,
    pub color_picker_sv: Option<(u16, ID2D1Bitmap1)>,
    pub color_picker_hue: Option<ID2D1Bitmap1>,
    pub git_avatars: HashMap<String, ID2D1Bitmap1>,
    pub(crate) requested_icons: HashSet<String>,
    pub(crate) icon_probe_buf: std::cell::RefCell<String>,
    pending_icon_uploads: VecDeque<(String, IconPayload)>,
    thumb_order: VecDeque<(String, u64)>,
    non_thumb_icon_order: VecDeque<(String, u64)>,
    lru_tick: std::cell::Cell<u64>,
    icon_lru_gen: std::cell::RefCell<HashMap<String, u64>>,
    disk_cache_dirty: bool,
    disk_cache_save_at: Option<Instant>,
    pub(crate) menu_verb_cache_bg: Option<(PathBuf, usize, Vec<(String, String, String)>, Option<String>)>,
    pub(crate) menu_verb_cache_target: Option<(u8, PathBuf, usize, Vec<(String, String, String)>)>,
    last_verb_catalog_len: usize,
    last_device_gen: u64,
    hw_device_rx: Option<Receiver<SendableD3DDevice>>,
    hw_device_tx: Option<Sender<SendableD3DDevice>>,
    deferred_disk_icons: Vec<(String, u32, u32, Arc<[u8]>)>,
    pending_post_first_frame: bool,
    needs_post_show_init: bool,
    last_clip_seq: u32,
    last_has_clip_files: bool,
    cut_paths: HashSet<String>,
    cut_probe_buf: std::cell::RefCell<String>,
    cut_paste_seq: Option<u32>,
    pub batch_previews: HashMap<PathBuf, render::BatchPreview>,
    pub batch_rename_dirty: bool,
    pub dir_non_empty: HashMap<PathBuf, bool>,
    pub(crate) dir_exists_cache: std::cell::RefCell<HashMap<PathBuf, bool>>,
    pub(crate) probed_dirs: HashSet<PathBuf>,
    pub(crate) pending_dir_probes: std::cell::RefCell<Vec<PathBuf>>,
    pub folder_sizes: HashMap<PathBuf, (u64, bool)>,
    pub(crate) requested_fsizes: HashSet<PathBuf>,
    pub(crate) pending_fsize_req: std::cell::RefCell<Vec<PathBuf>>,
    last_fsize_sort_at: Instant,
    pub undo_stack: Vec<UndoAction>,
    pub redo_stack: Vec<UndoAction>,
    pending_recycle_undo: HashMap<u64, Vec<PathBuf>>,
    pub list_col_drag: Option<ListColDragState>,
    ftp_cancel_flags: HashMap<u64, Arc<std::sync::atomic::AtomicBool>>,
    ftp_job_gen: u64,
    pending_smb_drive_letter: Option<String>,
    mtp_tx: Sender<(bool, String, Option<PathBuf>, bool)>,
    mtp_rx: Receiver<(bool, String, Option<PathBuf>, bool)>,
    pub marquee: Option<MarqueeState>,
    pub file_drag: Option<FileDragState>,
    pub external_drag: Option<ExternalDragState>,
    pub lnk_target_cache: Mutex<HashMap<PathBuf, Option<PathBuf>>>,
    pub pending_reselect: Option<(usize, usize)>,
    pub pending_miller_open: Option<(usize, usize, usize)>,
    pub pending_select_paths: [Option<PathBuf>; 2],
    pub transfer_active: Option<crate::fs::transfer::TransferProgressSnapshot>,
    pub transfer_controls: HashMap<u64, crate::fs::transfer::TransferControl>,
    pub transfer_queued: usize,
    pub transfer_hud_expanded: bool,
    pub transfer_hud_expand_t: f32,
    pub transfer_hud_rect: crate::gfx::Rect,
    pub transfer_speed_history: VecDeque<f64>,
    pub transfer_peak_bps: f64,
    transfer_history_job_id: u64,
    last_transfer_refresh_at: Instant,
    closing_after_transfer: Option<Instant>,
    pub conflict_load_gen: u64,
    pub pending_conflict_modal_repo: Option<PathBuf>,
    pub pending_cloud_open: Option<(crate::fs::CloudProvider, Instant, Instant)>,
    pub tab_drag: Option<TabDragState>,
    pub scrollbar_drag: Option<ScrollbarDragState>,
    pub toasts: Vec<ToastState>,
    pub next_toast_id: u64,
    pub hits: Vec<HitRegion>,
    pub settings_kbd_hits: Vec<SettingsKbdTarget>,
    pub diff_line_hits: Vec<DiffLineHit>,
    pub diff_sel: DiffSelectionState,
    pub palette_cache: (String, Vec<usize>),
    pub ctx_menu_parent_rect: crate::gfx::Rect,
    pub ctx_menu_sub_rect: crate::gfx::Rect,
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub mouse_down: bool,
    pub mouse_down_pos: Option<(f32, f32)>,
    marquee_was_active: bool,
    last_hover_sig: u64,
    pub anchor_new: crate::gfx::Rect,
    pub anchor_extract: crate::gfx::Rect,
    pub anchor_sort: crate::gfx::Rect,
    pub anchor_view: crate::gfx::Rect,
    pub anchor_split: crate::gfx::Rect,
    pub anchor_more: crate::gfx::Rect,
    pub anchor_git_branch: crate::gfx::Rect,
    pub scroll_active_at: Option<Instant>,
    pub menu_opened_at: Instant,
    last_menu_disc: Option<std::mem::Discriminant<ActiveMenu>>,
    pub modal_opened_at: Instant,
    last_modal_disc: Option<std::mem::Discriminant<ActiveModal>>,
    pub sidebar_pill: Option<(f32, f32)>,
    pub sidebar_pill_target: Option<(f32, f32)>,
    pub git_mode_pill: Option<(usize, f32, f32)>,
    pub git_mode_target: Option<(usize, f32, f32)>,
    pub hover_fade_sig: u64,
    pub hover_fade_t: f32,
    suppress_next_single_click: bool,
    typeahead_buf: String,
    typeahead_at: Instant,
    last_anim: Instant,
}

impl PaletteCmd {
    pub fn label(self) -> &'static str {
        let d = std::mem::discriminant(&self);
        PALETTE_COMMANDS
            .iter()
            .find(|e| std::mem::discriminant(&e.action) == d)
            .map(|e| e.label)
            .unwrap_or("")
    }
}

impl VelumApp {
    pub fn new(win: &Window) -> Self {
        let is_new_window = platform::take_new_window_mode();
        let launch_path = platform::take_pending_launch_path().or_else(|| {
            std::env::args_os()
                .skip(1)
                .find(|s| !s.to_string_lossy().starts_with("--"))
                .map(PathBuf::from)
        });
        Self::new_with_opts(win, launch_path, is_new_window)
    }

    pub fn new_with_opts(win: &Window, launch_path: Option<PathBuf>, is_new_window: bool) -> Self {
        prewarm_startup();
        prewarm_icons();
        let mut settings = theme::AppSettings::load_cached();
        if settings.spotlight_autostart && !platform::is_spotlight_autostart_enabled() {
            settings.spotlight_autostart = false;
        }
        if settings.remember_window_bounds && settings.win_x.is_some() {
            let mut win_mut = Window { hwnd: win.hwnd, dpi: win.dpi };
            win_mut.restore_window_bounds(settings.win_x, settings.win_y, settings.win_w, settings.win_h);
        }
        let actual_dpi = win.current_dpi();
        let (w_px, h_px) = win.client_size_px();
        let (w_dip, h_dip) = win.client_size_dip();
        let gfx = Renderer::new_fast(win.hwnd, w_px, h_px, actual_dpi).expect("Direct2D initialization failed");
        let fs = FsEngine::start();
        let shell_verbs = ShellVerbEngine::new();
        let shell_new_items = Vec::new();
        let git = GitEngine::start();
        let ftp = FtpEngine::start();
        let prewarm = take_prewarm_startup();
        let places = prewarm.places;
        let actual_win_e = prewarm.actual_win_e;
        settings.replace_win_e = actual_win_e;
        let (hw_tx_opt, hw_rx_opt) = if gfx.is_hardware() {
            (None, None)
        } else {
            let (tx, rx) = unbounded::<SendableD3DDevice>();
            (Some(tx), Some(rx))
        };
        let (mtp_tx, mtp_rx) = unbounded::<(bool, String, Option<PathBuf>, bool)>();
        let show_initial_setup = (!settings.setup_prompted && !actual_win_e) || platform::take_force_onboarding();
        let (cli_virtual, cli_dir, cli_select) = match launch_path {
            Some(ref p) => match p.to_string_lossy().as_ref() {
                "velum://home" | "velum://recycle" | "velum://cloud" | "velum://network" => {
                    (Some(p.to_string_lossy().into_owned()), None, None)
                }
                _ => match std::fs::metadata(p) {
                    Ok(meta) if meta.is_dir() => (None, Some(p.clone()), None),
                    Ok(_) => (None, p.parent().map(|d| d.to_path_buf()), Some(p.clone())),
                    Err(_) => (None, None, None),
                },
            },
            None => (None, None, None),
        };
        let saved_loc = settings.last_location.trim().to_string();
        let start_dir = cli_dir.clone().unwrap_or_else(|| {
            if !saved_loc.is_empty()
                && !matches!(saved_loc.as_str(), "home" | "recycle" | "cloud" | "network")
            {
                let p = PathBuf::from(&saved_loc);
                if p.is_dir() {
                    return p;
                }
            }
            places.home.clone()
        });

        let sidebar_groups = build_sidebar_groups(&places, &settings);

        let mut layout_engine = ShellLayoutEngine::new();
        let layout = layout_engine.compute(
            w_dip,
            h_dip,
            theme::SIDEBAR_WIDTH_OPEN,
            false,
            true,
            0.5,
            false,
            settings.show_status_bar,
        );

        let default_sort_by = preset_to_sort_by(settings.default_sort_by);
        let default_sort_asc = settings.default_sort_asc;
        let tabs = vec![TabState {
            id: 1,
            title: dir_title(&start_dir),
            dir: start_dir.clone(),
            active_tag_view: None,
            is_home_view: false,
            is_recycle_view: false,
            is_network_view: false,
            is_cloud_view: false,
            network_container: None,
            ftp: None,
            archive: None,
            view_mode: preset_to_view_mode(settings.default_view_mode),
            sort_by: default_sort_by,
            sort_asc: default_sort_asc,
            group_by: GroupBy::None,
            git_mode: false,
            scroll_y: 0.0,
            search_query: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
        }];

        let panes = vec![
            PaneState::new(0, start_dir.clone()),
            PaneState::new(1, start_dir),
        ];

        let win_light = platform::is_windows_light_theme();
        let is_dark = settings.theme_mode.resolve_is_dark(win_light);
        if is_dark == win_light {
            win.set_mica_dark_mode(is_dark);
        }
        let base_palette = if is_dark {
            theme::Palette::dark_mica()
        } else {
            theme::Palette::light_mica()
        };

        let cloud_key_cache = Self::build_cloud_key_cache(&places);
        let drive_key_cache = Self::build_drive_key_cache(&places);
        let special_folder_map = Self::build_special_folder_map(&places);

        let mut app = Self {
            hwnd: win.hwnd,
            gfx: Some(gfx),
            layout_engine,
            layout,
            fs,
            shell_verbs,
            shell_new_items,
            pending_spotlight_spawn: false,
            git,
            ftp,
            places,
            cloud_key_cache,
            drive_key_cache,
            special_folder_map,
            special_probe_buf: std::cell::RefCell::new(String::with_capacity(128)),
            sidebar_groups,
            active_nav: "downloads".into(),
            sidebar_collapsed: false,
            sidebar_w: theme::SIDEBAR_WIDTH_OPEN,
            sidebar_target_w: theme::SIDEBAR_WIDTH_OPEN,
            sidebar_scroll_y: 0.0,
            sidebar_target_scroll_y: 0.0,
            sidebar_max_scroll: 0.0,
            tabs,
            active_tab_id: 1,
            next_tab_id: 2,
            panes,
            active_pane_idx: 0,
            dual_pane: false,
            split_vertical: true,
            split_ratio: 0.5,
            resizing_split: false,
            preview_open: false,
            show_hidden: settings.show_hidden,
            show_extensions: settings.show_extensions,
            show_file_sizes: settings.show_file_sizes,
            show_folder_sizes: settings.show_folder_sizes,
            show_tags: settings.show_tags,
            is_maximized: win.is_maximized(),
            is_fullscreen: false,
            is_compact_overlay: false,
            saved_win_rect: None,
            saved_was_maximized: false,
            palette: base_palette.with_selection_accent(settings.selection_accent),
            settings,
            git_branch_tab_remotes: false,
            git_branch_scroll: 0,
            pending_commit_draft: None,
            focus: FocusField::Pane(0),
            path_input: TextInput::new("Enter path..."),
            search_input: TextInput::new("Search files"),
            inline_rename: None,
            batch_rename: None,
            active_menu: None,
            active_modal: None,
            preview: PreviewCache::default(),
            icon_cache: HashMap::new(),
            cpu_icon_cache: HashMap::new(),
            icon_aliases: HashMap::new(),
            color_picker_sv: None,
            color_picker_hue: None,
            git_avatars: HashMap::new(),
            requested_icons: HashSet::new(),
            icon_probe_buf: std::cell::RefCell::new(String::with_capacity(128)),
            pending_icon_uploads: VecDeque::new(),
            thumb_order: VecDeque::with_capacity(1024),
            non_thumb_icon_order: VecDeque::with_capacity(512),
            lru_tick: std::cell::Cell::new(0),
            icon_lru_gen: std::cell::RefCell::new(HashMap::with_capacity(512)),
            disk_cache_dirty: false,
            disk_cache_save_at: None,
            menu_verb_cache_bg: None,
            menu_verb_cache_target: None,
            last_verb_catalog_len: 0,
            last_device_gen: 0,
            hw_device_rx: hw_rx_opt,
            hw_device_tx: hw_tx_opt,
            deferred_disk_icons: Vec::new(),
            pending_post_first_frame: true,
            needs_post_show_init: false,
            last_clip_seq: u32::MAX,
            last_has_clip_files: false,
            cut_paths: HashSet::new(),
            cut_probe_buf: std::cell::RefCell::new(String::with_capacity(128)),
            cut_paste_seq: None,
            batch_previews: HashMap::new(),
            batch_rename_dirty: false,
            dir_non_empty: HashMap::new(),
            dir_exists_cache: std::cell::RefCell::new(HashMap::with_capacity(32)),
            probed_dirs: HashSet::new(),
            pending_dir_probes: std::cell::RefCell::new(Vec::with_capacity(64)),
            folder_sizes: HashMap::new(),
            requested_fsizes: HashSet::new(),
            pending_fsize_req: std::cell::RefCell::new(Vec::with_capacity(32)),
            last_fsize_sort_at: Instant::now(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_recycle_undo: HashMap::new(),
            list_col_drag: None,
            ftp_cancel_flags: HashMap::new(),
            ftp_job_gen: 1,
            pending_smb_drive_letter: None,
            mtp_tx,
            mtp_rx,
            marquee: None,
            file_drag: None,
            external_drag: None,
            lnk_target_cache: Mutex::new(HashMap::new()),
            pending_reselect: None,
            pending_miller_open: None,
            pending_select_paths: [None, None],
            conflict_load_gen: 0,
            pending_conflict_modal_repo: None,
            pending_cloud_open: None,
            tab_drag: None,
            scrollbar_drag: None,
            toasts: Vec::new(),
            next_toast_id: 1,
            hits: Vec::with_capacity(256),
            settings_kbd_hits: Vec::with_capacity(32),
            diff_line_hits: Vec::with_capacity(128),
            diff_sel: DiffSelectionState::default(),
            palette_cache: (String::new(), (0..PALETTE_COMMANDS.len()).collect()),
            ctx_menu_parent_rect: Default::default(),
            ctx_menu_sub_rect: Default::default(),
            mouse_x: -1.0,
            mouse_y: -1.0,
            mouse_down: false,
            mouse_down_pos: None,
            marquee_was_active: false,
            last_hover_sig: 0,
            anchor_new: Default::default(),
            anchor_extract: Default::default(),
            anchor_sort: Default::default(),
            anchor_view: Default::default(),
            anchor_split: Default::default(),
            anchor_more: Default::default(),
            anchor_git_branch: Default::default(),
            scroll_active_at: None,
            menu_opened_at: Instant::now(),
            last_menu_disc: None,
            modal_opened_at: Instant::now(),
            last_modal_disc: None,
            sidebar_pill: None,
            sidebar_pill_target: None,
            git_mode_pill: None,
            git_mode_target: None,
            hover_fade_sig: 0,
            hover_fade_t: 1.0,
            suppress_next_single_click: false,
            typeahead_buf: String::new(),
            typeahead_at: Instant::now(),
            last_anim: Instant::now(),
            transfer_active: None,
            transfer_controls: HashMap::new(),
            transfer_queued: 0,
            transfer_hud_expanded: false,
            transfer_hud_expand_t: 0.0,
            transfer_hud_rect: crate::gfx::Rect::default(),
            transfer_speed_history: VecDeque::with_capacity(64),
            transfer_peak_bps: 0.0,
            transfer_history_job_id: 0,
            last_transfer_refresh_at: Instant::now(),
            closing_after_transfer: None,
        };

        let default_vm = preset_to_view_mode(app.settings.default_view_mode);
        app.panes[0].view_mode = default_vm;
        app.panes[1].view_mode = default_vm;
        let icon_prewarm = take_prewarm_icons();
        let mut deferred_icons = Vec::with_capacity(icon_prewarm.disk_icons.len());
        if !icon_prewarm.disk_icons.is_empty() {
            if let Some(ref gfx_ref) = app.gfx {
                for (key, w, h, pixels) in icon_prewarm.disk_icons {
                    if is_frame1_essential_icon_key(&key) {
                        if let Some(bmp) = gfx_ref.create_bitmap_from_bgra(w, h, &pixels) {
                            app.icon_cache.insert(key.clone(), bmp);
                            app.cpu_icon_cache.insert(key.clone(), (w, h, pixels));
                        }
                    } else {
                        deferred_icons.push((key, w, h, pixels));
                    }
                }
            }
        }
        app.deferred_disk_icons = deferred_icons;
        for (key, payload) in icon_prewarm.core_icons {
            app.upload_icon_payload(key, payload);
        }
        let restored_tabs = should_restore_tabs(
            is_new_window,
            app.settings.restore_tabs_on_startup,
            !app.settings.saved_tabs.is_empty(),
        );
        if restored_tabs {
            let saved = app.settings.saved_tabs.clone();
            let mut built_tabs = Vec::new();
            let mut restored_active_idx: Option<usize> = None;
            let mut restored_pane2: Option<String> = None;
            let mut restored_split_v = true;
            for tok in saved.into_iter() {
                if let Some(idx_s) = tok.strip_prefix("velum://active/") {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        restored_active_idx = Some(idx);
                    }
                    continue;
                }
                if let Some(p2) = tok.strip_prefix("velum://pane2/") {
                    restored_pane2 = Some(p2.to_string());
                    continue;
                }
                if tok == "velum://split/h" {
                    restored_split_v = false;
                    continue;
                }
                if tok == "velum://split/v" {
                    restored_split_v = true;
                    continue;
                }
                if built_tabs.len() >= 12 {
                    continue;
                }
                let tid = (built_tabs.len() + 1) as u64;
                let (mut t_dir, title, is_home, is_rec, is_cld, is_net) = match tok.as_str() {
                    "velum://home" | "home" => (app.places.home.clone(), "Home".into(), true, false, false, false),
                    "velum://recycle" | "recycle" => (app.places.home.clone(), "Recycle Bin".into(), false, true, false, false),
                    "velum://cloud" | "cloud" => (app.places.home.clone(), "Cloud Drives".into(), false, false, true, false),
                    "velum://network" | "network" => (app.places.home.clone(), "Network".into(), false, false, false, true),
                    other => {
                        let pb = PathBuf::from(other);
                        if pb.is_dir() {
                            (pb.clone(), dir_title(&pb), false, false, false, false)
                        } else {
                            (app.places.home.clone(), "Home".into(), true, false, false, false)
                        }
                    }
                };
                if is_home || is_rec || is_cld || is_net {
                    t_dir = app.places.home.clone();
                }
                let fv = if !is_home && !is_rec && !is_cld && !is_net {
                    app.settings.get_folder_view(&t_dir).cloned()
                } else {
                    None
                };
                built_tabs.push(TabState {
                    id: tid,
                    title,
                    dir: t_dir,
                    active_tag_view: None,
                    is_home_view: is_home,
                    is_recycle_view: is_rec,
                    is_network_view: is_net,
                    is_cloud_view: is_cld,
                    network_container: None,
                    ftp: None,
                    archive: None,
                    view_mode: fv.as_ref().map(|p| p.view_mode).unwrap_or(default_vm),
                    sort_by: fv.as_ref().map(|p| p.sort_by).unwrap_or_else(|| preset_to_sort_by(app.settings.default_sort_by)),
                    sort_asc: fv.as_ref().map(|p| p.sort_asc).unwrap_or(app.settings.default_sort_asc),
                    group_by: fv.as_ref().map(|p| p.group_by).unwrap_or(GroupBy::None),
                    git_mode: false,
                    scroll_y: 0.0,
                    search_query: String::new(),
                    back: Vec::new(),
                    forward: Vec::new(),
                });
            }
            if let Some(dir) = cli_dir {
                let tid = (built_tabs.len() + 1) as u64;
                let fv = app.settings.get_folder_view(&dir).cloned();
                built_tabs.push(TabState {
                    id: tid,
                    title: dir_title(&dir),
                    dir,
                    active_tag_view: None,
                    is_home_view: false,
                    is_recycle_view: false,
                    is_network_view: false,
                    is_cloud_view: false,
                    network_container: None,
                    ftp: None,
                    archive: None,
                    view_mode: fv.as_ref().map(|p| p.view_mode).unwrap_or(default_vm),
                    sort_by: fv.as_ref().map(|p| p.sort_by).unwrap_or_else(|| preset_to_sort_by(app.settings.default_sort_by)),
                    sort_asc: fv.as_ref().map(|p| p.sort_asc).unwrap_or(app.settings.default_sort_asc),
                    group_by: fv.as_ref().map(|p| p.group_by).unwrap_or(GroupBy::None),
                    git_mode: false,
                    scroll_y: 0.0,
                    search_query: String::new(),
                    back: Vec::new(),
                    forward: Vec::new(),
                });
                restored_active_idx = Some(built_tabs.len() - 1);
                if cli_select.is_some() {
                    app.pending_select_paths[0] = cli_select;
                }
            } else if let Some(ref virt) = cli_virtual {
                let tid = (built_tabs.len() + 1) as u64;
                let (title, is_home, is_rec, is_cld, is_net) = match virt.as_str() {
                    "velum://recycle" => ("Recycle Bin", false, true, false, false),
                    "velum://cloud" => ("Cloud Drives", false, false, true, false),
                    "velum://network" => ("Network", false, false, false, true),
                    _ => ("Home", true, false, false, false),
                };
                built_tabs.push(TabState {
                    id: tid,
                    title: title.into(),
                    dir: app.places.home.clone(),
                    active_tag_view: None,
                    is_home_view: is_home,
                    is_recycle_view: is_rec,
                    is_network_view: is_net,
                    is_cloud_view: is_cld,
                    network_container: None,
                    ftp: None,
                    archive: None,
                    view_mode: default_vm,
                    sort_by: preset_to_sort_by(app.settings.default_sort_by),
                    sort_asc: app.settings.default_sort_asc,
                    group_by: GroupBy::None,
                    git_mode: false,
                    scroll_y: 0.0,
                    search_query: String::new(),
                    back: Vec::new(),
                    forward: Vec::new(),
                });
                restored_active_idx = Some(built_tabs.len() - 1);
            }
            if !built_tabs.is_empty() {
                app.next_tab_id = built_tabs.len() as u64 + 1;
                let pick_idx = restored_active_idx.unwrap_or(0).min(built_tabs.len() - 1);
                let active_tab = built_tabs[pick_idx].clone();
                app.active_tab_id = active_tab.id;
                app.tabs = built_tabs;
                app.restore_tab_to_pane(active_tab, 0);
            }
            if let Some(p2_tok) = restored_pane2 {
                app.dual_pane = true;
                app.split_vertical = restored_split_v;
                match p2_tok.as_str() {
                    "velum://home" | "home" => app.load_home_view(1, false),
                    "velum://recycle" | "recycle" => app.load_recycle_bin_view(1, false),
                    "velum://cloud" | "cloud" => app.load_cloud_view(1, false),
                    "velum://network" | "network" => app.load_network_view(1, None),
                    other => {
                        let pb = PathBuf::from(other);
                        if pb.is_dir() {
                            app.navigate_to(1, pb, false);
                        } else {
                            app.load_home_view(1, false);
                        }
                    }
                }
                app.relayout(win);
            } else if app.settings.open_tabs_in_dual_pane {
                app.dual_pane = true;
                app.load_home_view(1, false);
                app.relayout(win);
            }
        } else if let Some(virt) = cli_virtual {
            match virt.as_str() {
                "velum://recycle" => app.load_recycle_bin_view(0, false),
                "velum://cloud" => app.load_cloud_view(0, false),
                "velum://network" => app.load_network_view(0, None),
                _ => app.load_home_view(0, false),
            }
        } else if let Some(dir) = cli_dir {
            if cli_select.is_some() {
                app.pending_select_paths[0] = cli_select;
            }
            app.sync_sidebar_highlight(&dir);
            app.apply_dir_sort_defaults(0, &dir, true);
            app.load_pane_dir(0, dir, false);
        } else {
            let startup_dir = match app.settings.startup_page {
                theme::StartupPage::Home => None,
                theme::StartupPage::Downloads => Some(app.places.downloads.clone()),
                theme::StartupPage::Desktop => Some(app.places.desktop.clone()),
                theme::StartupPage::Documents => Some(app.places.documents.clone()),
                theme::StartupPage::LastLocation => match saved_loc.as_str() {
                    "recycle" => {
                        app.load_recycle_bin_view(0, false);
                        Some(PathBuf::new())
                    }
                    "cloud" => {
                        app.load_cloud_view(0, false);
                        Some(PathBuf::new())
                    }
                    "network" => {
                        app.load_network_view(0, None);
                        Some(PathBuf::new())
                    }
                    "" | "home" => None,
                    other => Some(PathBuf::from(other)),
                },
            };
            match startup_dir {
                None => app.load_home_view(0, false),
                Some(p) if p.as_os_str().is_empty() => {}
                Some(p) if p.is_dir() => {
                    app.sync_sidebar_highlight(&p);
                    app.apply_dir_sort_defaults(0, &p, true);
                    app.load_pane_dir(0, p, false);
                }
                Some(_) => app.load_home_view(0, false),
            }
        }
        if !restored_tabs && app.settings.open_tabs_in_dual_pane {
            app.dual_pane = true;
            app.load_home_view(1, false);
            app.relayout(win);
        }
        let active_tid = app.active_tab_id;
        if let Some(tab0) = app.tabs.iter_mut().find(|t| t.id == active_tid) {
            let p0 = &app.panes[0];
            tab0.dir = p0.dir.clone();
            tab0.view_mode = p0.view_mode;
            tab0.sort_by = p0.sort_by;
            tab0.sort_asc = p0.sort_asc;
            tab0.group_by = p0.group_by;
            tab0.is_home_view = p0.is_home_view;
            tab0.is_recycle_view = p0.is_recycle_view;
            tab0.is_cloud_view = p0.is_cloud_view;
            tab0.is_network_view = p0.is_network_view;
            tab0.title = if p0.is_home_view {
                "Home".into()
            } else if p0.is_recycle_view {
                "Recycle Bin".into()
            } else if p0.is_cloud_view {
                "Cloud Drives".into()
            } else if p0.is_network_view {
                "Network".into()
            } else {
                dir_title(&p0.dir)
            };
        }
        if show_initial_setup {
            app.open_onboarding_modal();
        }
        if !show_initial_setup && app.settings.spotlight_enabled {
            app.pending_spotlight_spawn = true;
        }
        for p_idx in 0..app.panes.len() {
            if p_idx == 1 && !app.dual_pane {
                continue;
            }
            let can_seed = {
                let p = &app.panes[p_idx];
                !p.is_home_view
                    && !p.is_recycle_view
                    && !p.is_cloud_view
                    && !p.is_network_view
                    && !p.is_search_mode
                    && p.ftp.is_none()
                    && p.archive.is_none()
                    && p.active_tag_view.is_none()
                    && p.raw_entries.is_empty()
                    && p.dir.is_dir()
                    && {
                        let s = p.dir.to_string_lossy();
                        !s.starts_with("\\\\") && !s.contains("::")
                    }
            };
            if can_seed {
                let d = app.panes[p_idx].dir.clone();
                app.seed_pane_dir_sync(p_idx, &d);
            }
        }
        app.flush_pending_viewport_requests();
        let _ = app.drain_async_events();
        app
    }

    const CLOUD_LOGOS: &'static [(&'static str, &'static [u8])] = &[
        ("cloud_logo:onedrive", include_bytes!("../../assets/cloud/onedrive.png")),
        ("cloud_logo:gdrive", include_bytes!("../../assets/cloud/gdrive.png")),
        ("cloud_logo:icloud", include_bytes!("../../assets/cloud/icloud.png")),
        ("cloud_logo:dropbox", include_bytes!("../../assets/cloud/dropbox.png")),
        ("cloud_logo:proton", include_bytes!("../../assets/cloud/proton.png")),
        ("cloud_logo:box", include_bytes!("../../assets/cloud/box.png")),
        ("cloud_logo:mega", include_bytes!("../../assets/cloud/mega.png")),
        ("cloud_logo:nextcloud", include_bytes!("../../assets/cloud/nextcloud.png")),
        ("cloud_logo:pcloud", include_bytes!("../../assets/cloud/pcloud.png")),
        ("cloud_logo:owncloud_light", include_bytes!("../../assets/cloud/owncloud_light.png")),
        ("cloud_logo:owncloud_dark", include_bytes!("../../assets/cloud/owncloud_dark.png")),
        ("cloud_logo:synology", include_bytes!("../../assets/cloud/synology.png")),
        ("cloud_logo:kdrive", include_bytes!("../../assets/cloud/kdrive.png")),
        ("cloud_logo:lucidlink", include_bytes!("../../assets/cloud/lucidlink.png")),
        ("cloud_logo:jottacloud", include_bytes!("../../assets/cloud/jottacloud.png")),
        ("cloud_logo:sync", include_bytes!("../../assets/cloud/sync.png")),
        ("cloud_logo:magentacloud", include_bytes!("../../assets/cloud/magentacloud.png")),
        ("cloud_logo:yandex", include_bytes!("../../assets/cloud/yandex.png")),
        ("cloud_logo:seadrive", include_bytes!("../../assets/cloud/seadrive.png")),
        ("cloud_logo:nutstore", include_bytes!("../../assets/cloud/nutstore.png")),
        ("cloud_logo:oxdrive", include_bytes!("../../assets/cloud/oxdrive.png")),
    ];

    fn ensure_cloud_logo_key(&mut self, key: &str) {
        if self.icon_cache.contains_key(key) {
            return;
        }
        let Some(ref gfx) = self.gfx else {
            return;
        };
        if let Some((w, h, pixels)) = self.cpu_icon_cache.get(key) {
            if let Some(bmp) = gfx.create_bitmap_from_bgra(*w, *h, pixels) {
                self.icon_cache.insert(key.into(), bmp);
            }
            return;
        }
        if let Some(&(_, bytes)) = Self::CLOUD_LOGOS.iter().find(|&&(k, _)| k == key) {
            if let Some((w, h, bgra)) = Renderer::decode_bytes_to_bgra(bytes, 96) {
                let pixels: Arc<[u8]> = Arc::from(bgra);
                if let Some(bmp) = gfx.create_bitmap_from_bgra(w, h, &pixels) {
                    self.icon_cache.insert(key.into(), bmp);
                }
                self.cpu_icon_cache.insert(key.into(), (w, h, pixels));
            }
        }
    }

    fn ensure_installed_cloud_logos_loaded(&mut self) {
        let mut keys: Vec<&'static str> = Vec::new();
        let mut push_key = |k: &'static str| {
            if !keys.contains(&k) {
                keys.push(k);
            }
            if k == "cloud_logo:owncloud_light" && !keys.contains(&"cloud_logo:owncloud_dark") {
                keys.push("cloud_logo:owncloud_dark");
            } else if k == "cloud_logo:owncloud_dark" && !keys.contains(&"cloud_logo:owncloud_light") {
                keys.push("cloud_logo:owncloud_light");
            }
        };
        for c in &self.places.cloud_drives {
            let k = match c.provider {
                crate::fs::CloudProvider::OneDrive => Some("cloud_logo:onedrive"),
                crate::fs::CloudProvider::GoogleDrive => Some("cloud_logo:gdrive"),
                crate::fs::CloudProvider::ICloud => Some("cloud_logo:icloud"),
                crate::fs::CloudProvider::Dropbox => Some("cloud_logo:dropbox"),
                crate::fs::CloudProvider::ProtonDrive => Some("cloud_logo:proton"),
                crate::fs::CloudProvider::Box => Some("cloud_logo:box"),
                crate::fs::CloudProvider::Mega => Some("cloud_logo:mega"),
                crate::fs::CloudProvider::Nextcloud => Some("cloud_logo:nextcloud"),
                crate::fs::CloudProvider::PCloud => Some("cloud_logo:pcloud"),
                crate::fs::CloudProvider::OwnCloud => Some("cloud_logo:owncloud_light"),
                crate::fs::CloudProvider::SynologyDrive => Some("cloud_logo:synology"),
                crate::fs::CloudProvider::Other => {
                    render::cloud_logo_key(&c.name, self.palette.is_dark)
                }
            };
            if let Some(key) = k {
                push_key(key);
            }
        }
        for d in &self.places.drives {
            if let Some(key) = render::cloud_logo_key(&d.label, self.palette.is_dark) {
                push_key(key);
            }
        }
        for key in keys {
            self.ensure_cloud_logo_key(key);
        }
    }

    fn ensure_cloud_logos_loaded(&mut self) {
        if self.icon_cache.contains_key("cloud_logo:oxdrive") {
            return;
        }
        for &(key, _) in Self::CLOUD_LOGOS {
            self.ensure_cloud_logo_key(key);
        }
    }

    fn request_path_icon_dedup(&mut self, key: String, path: PathBuf, path_keys: &mut HashMap<String, String>) {
        let norm = path.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
        if let Some(primary) = path_keys.get(&norm) {
            if let Some(bmp) = self.icon_cache.get(primary).cloned() {
                self.icon_cache.insert(key, bmp);
            } else {
                self.requested_icons.insert(key.clone());
                self.icon_aliases.entry(primary.clone()).or_default().push(key);
            }
            return;
        }
        path_keys.insert(norm, key.clone());
        self.request_icon_key(&key, IconRequest::PathIconOnly { key: key.clone(), path, size_px: 48, is_dir: true });
    }

    fn preload_shell_icons(&mut self) {
        self.ensure_installed_cloud_logos_loaded();
        let mut path_keys: HashMap<String, String> = HashMap::new();
        for key in [
            "__folder_sm__",
            "__folder_jumbo__",
            "__folder_full_sm__",
            "__folder_full_jumbo__",
            "stock:network",
            "stock:onedrive",
            "stock:drive",
        ] {
            self.requested_icons.insert(key.into());
        }
        for ext in ["", "txt", "png", "jpg", "pdf", "zip", "exe", "lnk", "mp4"] {
            self.requested_icons.insert(format!("ext_sm:{ext}"));
        }
        self.fs.request_icon_req_prioritized(IconRequest::PreloadCore, true);

        let gdrive_covered = self.icon_cache.contains_key("cloud_logo:gdrive");
        let items: Vec<(String, String, SidebarTarget)> = self
            .sidebar_groups
            .iter()
            .flat_map(|(_, grp)| grp.iter().map(|i| (i.id.clone(), i.nav_key.clone(), i.target.clone())))
            .collect();
        for (id, key, target) in items {
            if id == "home" {
                self.request_icon_key(
                    &key,
                    IconRequest::ShellUri {
                        key: key.clone(),
                        uri: "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}".into(),
                        size_px: 48,
                    },
                );
                continue;
            }
            if matches!(target, SidebarTarget::CloudRoot) {
                continue;
            }
            match target {
                SidebarTarget::Path(p) => {
                    if let Some(cloud_info) = id.starts_with("cloud-").then(|| {
                        id.strip_prefix("cloud-")
                            .and_then(|s| s.parse::<usize>().ok())
                            .and_then(|i| self.places.cloud_drives.get(i))
                    }).flatten() {
                        if cloud_info.provider == crate::fs::CloudProvider::GoogleDrive && gdrive_covered {
                            continue;
                        }
                        if let Some(spec) = cloud_info.icon_spec.clone() {
                            self.request_icon_key(&key, IconRequest::IconResource { key: key.clone(), spec });
                            continue;
                        }
                    }
                    self.request_path_icon_dedup(key, p, &mut path_keys);
                }
                SidebarTarget::RecycleBin => {
                    self.request_icon_key(&key, IconRequest::RecycleBin { key: key.clone() });
                }
                SidebarTarget::Network => {
                    self.request_icon_key(&key, IconRequest::Stock { key: key.clone(), kind: StockKind::Network });
                }
                SidebarTarget::Home | SidebarTarget::CloudRoot | SidebarTarget::LaunchCloud { .. } | SidebarTarget::Tag(_) => {}
            }
        }

        let qa_dirs = [
            ("qa:desktop", self.places.desktop.clone()),
            ("qa:downloads", self.places.downloads.clone()),
            ("qa:documents", self.places.documents.clone()),
            ("qa:pictures", self.places.pictures.clone()),
            ("qa:music", self.places.music.clone()),
            ("qa:videos", self.places.videos.clone()),
        ];
        for (key, path) in qa_dirs {
            if self.cached_is_dir(&path) {
                self.request_path_icon_dedup(key.into(), path, &mut path_keys);
            }
        }
        if let Some(ref repos) = self.places.repos.clone() {
            if self.cached_is_dir(repos) {
                self.request_path_icon_dedup("qa:repos".into(), repos.clone(), &mut path_keys);
            }
        }
        let drive_paths: Vec<(String, PathBuf, bool)> = self
            .places
            .drives
            .iter()
            .map(|d| {
                let is_gd = gdrive_covered
                    && (d.label.to_ascii_lowercase().starts_with("google drive")
                        || self
                            .cloud_drive_for_path(&d.path)
                            .is_some_and(|(_, c)| c.provider == crate::fs::CloudProvider::GoogleDrive));
                (format!("drive:{}", d.id), d.path.clone(), is_gd)
            })
            .collect();
        for (key, path, is_gd) in drive_paths {
            if is_gd {
                continue;
            }
            self.request_path_icon_dedup(key, path, &mut path_keys);
        }

        for ext in ["txt", "ps1", "md", "zip"] {
            let key = format!("ext_lg:{ext}");
            self.request_icon_key(&key, IconRequest::Ext { key: key.clone(), ext: ext.into(), size_px: 256 });
        }
        let win_root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let lnk_spec = format!(r"{}\System32\shell32.dll,-16769", win_root.to_string_lossy());
        self.request_icon_key(
            "ext_lg:lnk",
            IconRequest::IconResource {
                key: "ext_lg:lnk".into(),
                spec: lnk_spec,
            },
        );
        let explorer_exe = win_root.join("explorer.exe");
        if explorer_exe.is_file() {
            self.request_icon_key("app:explorer", IconRequest::PathIconOnly { key: "app:explorer".into(), path: explorer_exe, size_px: 48, is_dir: false });
        }
        let ps_exe = win_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if ps_exe.is_file() {
            self.request_icon_key("app:powershell", IconRequest::PathIconOnly { key: "app:powershell".into(), path: ps_exe, size_px: 48, is_dir: false });
        }
    }

    pub(crate) fn refresh_clipboard_cache(&mut self) {
        let seq = platform::clipboard_sequence_number();
        if seq != self.last_clip_seq {
            self.last_clip_seq = seq;
            self.last_has_clip_files = platform::has_clipboard_files();
            self.cut_paths.clear();
            if self.last_has_clip_files {
                if let Some((paths, is_cut)) = platform::get_clipboard_files() {
                    if is_cut {
                        for p in &paths {
                            let mut key = String::with_capacity(p.as_os_str().len());
                            normalize_cut_key_into(p, &mut key);
                            if !key.is_empty() {
                                self.cut_paths.insert(key);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn cached_has_clipboard_files(&mut self) -> bool {
        self.refresh_clipboard_cache();
        self.last_has_clip_files
    }

    pub(crate) fn is_path_cut(&self, path: &Path) -> bool {
        if self.cut_paths.is_empty() {
            return false;
        }
        let mut buf = self.cut_probe_buf.borrow_mut();
        normalize_cut_key_into(path, &mut buf);
        self.cut_paths.contains(buf.as_str())
    }

    pub(crate) fn palette_filtered(&mut self, query: &str) -> Vec<usize> {
        if self.palette_cache.0 != query {
            let res = filter_palette(query);
            self.palette_cache = (query.to_string(), res);
        }
        self.palette_cache.1.clone()
    }

    pub(crate) fn invalidate_folder_size_tree(&mut self, dir: &Path) {
        self.folder_sizes.remove(dir);
        self.requested_fsizes.remove(dir);
        for anc in dir.ancestors().skip(1) {
            self.folder_sizes.remove(anc);
            self.requested_fsizes.remove(anc);
        }
        self.folder_sizes.retain(|p, _| p.parent() != Some(dir));
        self.requested_fsizes.retain(|p| p.parent() != Some(dir));
    }

    pub(crate) fn queue_missing_folder_size(&self, entry: &FileEntry) {
        if !entry.is_dir
            || !self.show_file_sizes
            || !self.show_folder_sizes
            || entry.is_reparse
            || entry.cloud_state == crate::fs::CloudSyncState::OnlineOnly
        {
            return;
        }
        if !self.folder_sizes.contains_key(&entry.path) && !self.requested_fsizes.contains(&entry.path) {
            let mut pend = self.pending_fsize_req.borrow_mut();
            if pend.len() < 64 && !pend.contains(&entry.path) {
                pend.push(entry.path.clone());
            }
        }
    }

    pub(crate) fn flush_pending_viewport_requests(&mut self) {
        self.flush_pending_viewport_requests_prioritized(false);
    }

    pub(crate) fn flush_pending_viewport_requests_prioritized(&mut self, front: bool) {
        let probes = {
            let mut p = self.pending_dir_probes.borrow_mut();
            if p.is_empty() {
                Vec::new()
            } else {
                std::mem::take(&mut *p)
            }
        };
        if !probes.is_empty() {
            self.fs
                .request_icon_req_prioritized(IconRequest::DirProbeBatch { paths: probes }, front);
        }

        let fsizes = {
            let mut f = self.pending_fsize_req.borrow_mut();
            if f.is_empty() {
                Vec::new()
            } else {
                std::mem::take(&mut *f)
            }
        };
        if !fsizes.is_empty() {
            let mut unique = Vec::with_capacity(fsizes.len());
            for d in fsizes {
                if !self.folder_sizes.contains_key(&d) && self.requested_fsizes.insert(d.clone()) {
                    unique.push(d);
                }
            }
            if !unique.is_empty() {
                self.fs.request_folder_sizes_append(unique);
            }
        }
    }

    pub(crate) fn touch_icon_lru(&self, key: &str) {
        let mut gens = self.icon_lru_gen.borrow_mut();
        if let Some(slot) = gens.get_mut(key) {
            let t = self.lru_tick.get().wrapping_add(1);
            self.lru_tick.set(t);
            *slot = t;
        }
    }

    pub(crate) fn queue_entry_icon(&mut self, entry: &FileEntry, size_px: i32) {
        self.queue_entry_icon_prioritized(entry, size_px, false);
    }

    pub(crate) fn queue_entry_icon_prioritized(&mut self, entry: &FileEntry, size_px: i32, front: bool) {
        if self.settings.icon_style == theme::IconStyle::Minimal {
            return;
        }
        use std::fmt::Write;
        if entry.is_dir {
            let (fkey, full_key, req_px) = if size_px >= 64 {
                ("__folder_jumbo__", "__folder_full_jumbo__", 256)
            } else {
                ("__folder_sm__", "__folder_full_sm__", 48)
            };
            self.request_icon_key_prioritized(fkey, IconRequest::Folder { key: fkey.into(), size_px: req_px, stuffed: false }, front);
            self.request_icon_key_prioritized(full_key, IconRequest::Folder { key: full_key.into(), size_px: req_px, stuffed: true }, front);

            let is_archive_item = self
                .panes
                .iter()
                .any(|p| p.archive.as_ref().is_some_and(|a| entry.path.starts_with(&a.archive_path)));
            if !is_archive_item && self.probed_dirs.insert(entry.path.clone()) {
                self.pending_dir_probes.borrow_mut().push(entry.path.clone());
            }

            let is_known_special = entry.path == self.places.desktop
                || entry.path == self.places.downloads
                || entry.path == self.places.documents
                || entry.path == self.places.pictures
                || entry.path == self.places.music
                || entry.path == self.places.videos;
            if is_known_special {
                let path_str = entry.path.to_string_lossy();
                let already_probed = {
                    let mut buf = self.icon_probe_buf.borrow_mut();
                    buf.clear();
                    let _ = write!(&mut buf, "thumb:256:{path_str}");
                    self.requested_icons.contains(buf.as_str())
                };
                if !already_probed {
                    let tkey = self.icon_probe_buf.borrow().clone();
                    self.request_icon_key_prioritized(
                        &tkey,
                        IconRequest::Path {
                            key: tkey.clone(),
                            path: entry.path.clone(),
                            size_px: 256,
                            is_dir: true,
                        },
                        front,
                    );
                }
            }
        } else {
            let sm_cached = {
                let mut buf = self.icon_probe_buf.borrow_mut();
                buf.clear();
                let _ = write!(&mut buf, "ext_sm:{}", entry.ext);
                self.requested_icons.contains(buf.as_str())
            };
            if !sm_cached {
                let sm_key = self.icon_probe_buf.borrow().clone();
                self.request_icon_key_prioritized(
                    &sm_key,
                    IconRequest::Ext {
                        key: sm_key.clone(),
                        ext: entry.ext.clone(),
                        size_px: 48,
                    },
                    front,
                );
            }
            if size_px >= 64 {
                let lg_cached = {
                    let mut buf = self.icon_probe_buf.borrow_mut();
                    buf.clear();
                    let _ = write!(&mut buf, "ext_lg:{}", entry.ext);
                    self.requested_icons.contains(buf.as_str())
                };
                if !lg_cached {
                    let lg_key = self.icon_probe_buf.borrow().clone();
                    self.request_icon_key_prioritized(
                        &lg_key,
                        IconRequest::Ext {
                            key: lg_key.clone(),
                            ext: entry.ext.clone(),
                            size_px: 256,
                        },
                        front,
                    );
                }
            }

            let ext_low = entry.ext.as_str();
            let is_app_icon = matches!(entry.kind, FileKind::App)
                || matches!(ext_low, "exe" | "lnk" | "url" | "ico" | "cur" | "msi" | "appx" | "msix");
            let is_media_thumb = self.settings.show_thumbnails
                && (matches!(entry.kind, FileKind::Image | FileKind::Video | FileKind::Pdf)
                    || matches!(ext_low, "svg" | "webp" | "avif" | "heic" | "psd"));
            let is_online_only = entry.cloud_state == crate::fs::CloudSyncState::OnlineOnly;
            if !is_online_only {
                if size_px < 64 && is_app_icon {
                    let thumb_cached = {
                        let mut buf = self.icon_probe_buf.borrow_mut();
                        buf.clear();
                        let _ = write!(&mut buf, "thumb:48:{}", entry.path.to_string_lossy());
                        self.requested_icons.contains(buf.as_str())
                    };
                    if !thumb_cached {
                        let tkey = self.icon_probe_buf.borrow().clone();
                        self.request_icon_key_prioritized(
                            &tkey,
                            IconRequest::PathIconOnly {
                                key: tkey.clone(),
                                path: entry.path.clone(),
                                size_px: 48,
                                is_dir: false,
                            },
                            front,
                        );
                    }
                } else if size_px >= 64 && (is_app_icon || is_media_thumb) {
                    let thumb_cached = {
                        let mut buf = self.icon_probe_buf.borrow_mut();
                        buf.clear();
                        let _ = write!(&mut buf, "thumb:256:{}", entry.path.to_string_lossy());
                        self.requested_icons.contains(buf.as_str())
                    };
                    if !thumb_cached {
                        let tkey = self.icon_probe_buf.borrow().clone();
                        self.request_icon_key_prioritized(
                            &tkey,
                            IconRequest::Path {
                                key: tkey.clone(),
                                path: entry.path.clone(),
                                size_px: 256,
                                is_dir: false,
                            },
                            front,
                        );
                    }
                }
            }
        }
    }

    fn ensure_shell_new_icons(&mut self) {
        let items: Vec<(String, String)> = self
            .shell_new_items
            .iter()
            .map(|i| (i.ext.clone(), i.icon_key.clone()))
            .collect();
        for (ext, key) in items {
            if ext == "lnk" {
                let win_root = std::env::var_os("SystemRoot")
                    .or_else(|| std::env::var_os("WINDIR"))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
                let lnk_spec = format!(r"{}\System32\shell32.dll,-16769", win_root.to_string_lossy());
                self.request_icon_key(&key, IconRequest::IconResource { key: key.clone(), spec: lnk_spec });
            } else {
                self.request_icon_key(&key, IconRequest::Ext { key: key.clone(), ext, size_px: 256 });
            }
        }
    }

    pub(crate) fn request_icon_key(&mut self, key: &str, req: IconRequest) {
        self.request_icon_key_prioritized(key, req, false);
    }

    pub(crate) fn request_icon_key_prioritized(&mut self, key: &str, req: IconRequest, front: bool) {
        if !self.requested_icons.contains(key) {
            if self.requested_icons.len() >= 4096 {
                self.requested_icons.retain(|k| {
                    is_permanent_icon_key(k) || self.icon_cache.contains_key(k)
                });
            }
            self.requested_icons.insert(key.to_string());
            self.fs.request_icon_req_prioritized(req, front);
        }
    }

    fn pane_viewport_window(&self, pane_idx: usize) -> (usize, usize, i32) {
        let pane = &self.panes[pane_idx];
        let len = pane.visible_entries.len();
        if len == 0 {
            return (0, 0, pane.view_mode.icon_px());
        }
        if pane.is_home_view {
            let row_h = self.settings.row_density.list_row_height().max(24.0);
            let rect_h = self.layout.pane_primary.h.max(400.0);
            let vis = (rect_h / row_h).ceil() as usize + 4;
            return (0, vis.min(len), 48);
        }
        let rect = if pane_idx == 0 {
            self.layout.pane_primary
        } else {
            self.layout.pane_secondary.unwrap_or(self.layout.pane_primary)
        };
        let rw = if rect.w > 40.0 { rect.w } else { 860.0 };
        let rh = if rect.h > 40.0 { rect.h } else { 620.0 };
        let scroll_y = pane.scroll_y.max(0.0);
        let icon_px = pane.view_mode.icon_px();
        match pane.view_mode {
            ViewMode::ExtraLargeIcons
            | ViewMode::LargeIcons
            | ViewMode::MediumIcons
            | ViewMode::SmallIcons
            | ViewMode::Tiles => {
                let sc = self.settings.icon_size.scale();
                let (min_w, cell_h, gap) = match pane.view_mode {
                    ViewMode::ExtraLargeIcons => (168.0 * sc.max(0.95), 118.0 + 42.0 * sc, 14.0),
                    ViewMode::LargeIcons => (142.0 * sc.max(0.94), 94.0 + 36.0 * sc, 12.0),
                    ViewMode::SmallIcons => (190.0, (34.0 * sc.max(0.92)).max(30.0), 6.0),
                    ViewMode::Tiles => (240.0 * sc.max(0.95), (62.0 + 8.0 * (sc - 1.0)).max(56.0), 10.0),
                    _ => (126.0 * sc.max(0.94), 78.0 + 32.0 * sc, 12.0),
                };
                let pad = 18.0;
                let usable_w = (rw - pad * 2.0 - 8.0).max(min_w);
                let cols = ((usable_w + gap) / (min_w + gap)).floor().max(1.0) as usize;
                let stride_y = (cell_h + gap).max(16.0);
                let first_row = (((scroll_y - pad).max(0.0)) / stride_y).floor() as usize;
                let last_row = ((scroll_y + rh) / stride_y).ceil() as usize + 1;
                let first_vis = (first_row * cols).min(len);
                let last_vis = (last_row * cols).min(len);
                (first_vis, last_vis.max(first_vis), icon_px)
            }
            ViewMode::List => {
                let row_h = (self.settings.row_density.list_row_height() - 5.0).clamp(24.0, 32.0);
                let avail_h = (rh - 24.0).max(row_h);
                let rows_per_col = ((avail_h / row_h).floor() as usize).max(1);
                let col_w = 232.0_f32.min((rw - 20.0).max(160.0));
                let first_col = ((scroll_y - 10.0).max(0.0) / col_w).floor() as usize;
                let vis_cols = ((rw / col_w).ceil() as usize) + 2;
                let first_vis = (first_col * rows_per_col).min(len);
                let last_vis = ((first_col + vis_cols) * rows_per_col).min(len);
                (first_vis, last_vis.max(first_vis), icon_px)
            }
            ViewMode::Content => {
                let row_h = 54.0;
                let first_vis = ((scroll_y / row_h).floor() as usize).min(len);
                let last_vis = (first_vis + (rh / row_h).ceil() as usize + 2).min(len);
                (first_vis, last_vis.max(first_vis), icon_px)
            }
            ViewMode::Details | ViewMode::Columns => {
                let row_h = self.settings.row_density.list_row_height().max(20.0);
                let body_h = (rh - theme::LIST_HEADER_HEIGHT).max(row_h);
                let first_vis = ((scroll_y / row_h).floor() as usize).min(len);
                let last_vis = (first_vis + (body_h / row_h).ceil() as usize + 2).min(len);
                (first_vis, last_vis.max(first_vis), icon_px)
            }
        }
    }

    pub(crate) fn prequeue_pane_viewport_icons(&mut self, pane_idx: usize) {
        let len = self.panes[pane_idx].visible_entries.len();
        if len == 0 {
            return;
        }
        let (first_vis, last_vis, icon_px) = self.pane_viewport_window(pane_idx);
        let after_end = (last_vis + 80).min(len);
        let before_start = first_vis.saturating_sub(24);
        let entries = std::mem::take(&mut self.panes[pane_idx].visible_entries);
        for i in (first_vis..last_vis).rev() {
            self.queue_entry_icon_prioritized(&entries[i], icon_px, true);
        }
        self.flush_pending_dir_probes_prioritized(true);
        for i in last_vis..after_end {
            self.queue_entry_icon_prioritized(&entries[i], icon_px, false);
        }
        for i in (before_start..first_vis).rev() {
            self.queue_entry_icon_prioritized(&entries[i], icon_px, false);
        }
        self.panes[pane_idx].visible_entries = entries;
        self.flush_pending_dir_probes_prioritized(false);
    }

    fn flush_pending_dir_probes_prioritized(&mut self, front: bool) {
        let probes = {
            let mut p = self.pending_dir_probes.borrow_mut();
            if p.is_empty() {
                Vec::new()
            } else {
                std::mem::take(&mut *p)
            }
        };
        if !probes.is_empty() {
            self.fs
                .request_icon_req_prioritized(IconRequest::DirProbeBatch { paths: probes }, front);
        }
    }

    fn toggle_sidebar(&mut self, win: &Window) {
        self.active_menu = None;
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.sidebar_target_w = if self.sidebar_collapsed {
            theme::SIDEBAR_WIDTH_COLLAPSED
        } else {
            theme::SIDEBAR_WIDTH_OPEN
        };
        if !self.animations_enabled() {
            self.sidebar_w = self.sidebar_target_w;
            self.relayout(win);
        }
    }

    fn open_nav_history_menu(&mut self, forward: bool) {
        let pane_id = self.active_pane_idx;
        let items: Vec<(String, usize)> = {
            let stack = if pane_id == 0 {
                self.active_tab().map(|t| if forward { &t.forward } else { &t.back })
            } else {
                self.panes.get(pane_id).map(|p| if forward { &p.forward } else { &p.back })
            };
            stack
                .map(|s| {
                    s.iter()
                        .rev()
                        .take(14)
                        .enumerate()
                        .map(|(idx, p)| (dir_title(p), idx + 1))
                        .collect()
                })
                .unwrap_or_default()
        };
        if !items.is_empty() {
            let x = if forward {
                self.layout.toolbar.x + 48.0
            } else {
                self.layout.toolbar.x + 14.0
            };
            self.active_menu = Some(ActiveMenu::HistoryDropdown {
                x,
                y: self.layout.toolbar.y + self.layout.toolbar.h + 2.0,
                pane_id,
                forward,
                entries: items,
            });
            self.menu_opened_at = Instant::now();
        }
    }

    fn enqueue_transfer(
        &mut self,
        kind: crate::fs::transfer::TransferKind,
        sources: Vec<PathBuf>,
        dest_dir: Option<PathBuf>,
        is_undo: bool,
    ) {
        if sources.is_empty() {
            return;
        }
        if matches!(
            kind,
            crate::fs::transfer::TransferKind::Copy
                | crate::fs::transfer::TransferKind::Move
                | crate::fs::transfer::TransferKind::Duplicate
        ) {
            if let Some(ref d) = dest_dir {
                if !d.is_dir() {
                    self.show_toast_kind(ToastKind::Error, "Destination folder does not exist");
                    return;
                }
            }
        }
        let n = sources.len();
        let tracked_recycle = if !is_undo
            && matches!(kind, crate::fs::transfer::TransferKind::DeleteRecycle)
        {
            Some(sources.clone())
        } else {
            None
        };
        let source_label = sources
            .first()
            .and_then(|s| s.parent())
            .map(dir_title)
            .unwrap_or_default();
        let dest_label = dest_dir.as_ref().map(|d| dir_title(d)).unwrap_or_default();
        let (job_id, ctrl) = self.fs.start_transfer(kind, sources, dest_dir.clone(), is_undo);
        if let Some(orig) = tracked_recycle {
            self.pending_recycle_undo.insert(job_id, orig);
        }
        self.transfer_controls.insert(job_id, ctrl);
        if self.transfer_active.is_none() {
            let label = if let Some(ref d) = dest_dir {
                format!("{} {n} item(s) to {}", kind.verb_ing(), dir_title(d))
            } else {
                format!("{} {n} item(s)", kind.verb_ing())
            };
            self.transfer_history_job_id = job_id;
            self.transfer_speed_history.clear();
            self.transfer_peak_bps = 0.0;
            self.transfer_hud_expand_t = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
            self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
                job_id,
                kind,
                label,
                source_label,
                dest_label,
                current_item: String::new(),
                completed_items: 0,
                total_items: n as u64,
                completed_bytes: 0,
                total_bytes: 0,
                bytes_per_sec: 0.0,
                eta_secs: None,
                paused: false,
            });
            self.last_transfer_refresh_at = Instant::now();
        } else {
            self.transfer_queued += 1;
        }
    }

    fn enqueue_move_undo(&mut self, pairs: Vec<(PathBuf, PathBuf)>) {
        if pairs.is_empty() {
            return;
        }
        let n = pairs.len();
        let (job_id, ctrl) = self.fs.undo_move_transfer(pairs);
        self.transfer_controls.insert(job_id, ctrl);
        if self.transfer_active.is_none() {
            self.transfer_history_job_id = job_id;
            self.transfer_speed_history.clear();
            self.transfer_peak_bps = 0.0;
            self.transfer_hud_expand_t = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
            self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
                job_id,
                kind: crate::fs::transfer::TransferKind::Move,
                label: format!("Restoring {n} moved item(s)"),
                source_label: String::new(),
                dest_label: String::new(),
                current_item: String::new(),
                completed_items: 0,
                total_items: n as u64,
                completed_bytes: 0,
                total_bytes: 0,
                bytes_per_sec: 0.0,
                eta_secs: None,
                paused: false,
            });
            self.last_transfer_refresh_at = Instant::now();
        } else {
            self.transfer_queued += 1;
        }
    }

    fn push_undo(&mut self, action: UndoAction) {
        const MAX_UNDO: usize = 100;
        if self.undo_stack.len() >= MAX_UNDO {
            let excess = self.undo_stack.len() + 1 - MAX_UNDO;
            self.undo_stack.drain(0..excess);
        }
        self.redo_stack.clear();
        self.undo_stack.push(action);
    }

    pub(crate) fn resolved_shortcut_label(&self, cmd: PaletteCmd) -> String {
        let key = cmd.label();
        if !key.is_empty() {
            if let Some(custom) = self.settings.custom_shortcuts.get(key) {
                if !custom.trim().is_empty() {
                    return custom.clone();
                }
            }
        }
        let d = std::mem::discriminant(&cmd);
        PALETTE_COMMANDS
            .iter()
            .find(|e| std::mem::discriminant(&e.action) == d)
            .map(|e| e.shortcut.to_string())
            .unwrap_or_default()
    }

    pub(crate) fn list_effective_col_widths(&self, avail_w: f32) -> (f32, f32, f32, f32) {
        let show_mod = self.settings.list_show_modified;
        let show_type = self.settings.list_show_type;
        let show_size = self.settings.list_show_size;
        let cw = self.settings.list_col_widths;
        let mut w_mod = if show_mod {
            if cw[1] > 20.0 { cw[1].clamp(72.0, 260.0) } else { (avail_w * 0.22).clamp(96.0, 180.0) }
        } else {
            0.0
        };
        let mut w_type = if show_type {
            if cw[2] > 20.0 { cw[2].clamp(64.0, 240.0) } else { (avail_w * 0.16).clamp(80.0, 150.0) }
        } else {
            0.0
        };
        let mut w_size = if show_size {
            if cw[3] > 20.0 { cw[3].clamp(60.0, 200.0) } else { (avail_w * 0.14).clamp(72.0, 130.0) }
        } else {
            0.0
        };
        let min_name = 140.0_f32.min((avail_w * 0.45).max(80.0));
        let fixed = w_mod + w_type + w_size;
        if fixed > avail_w - min_name && fixed > 0.0 {
            let scale = ((avail_w - min_name).max(0.0)) / fixed;
            w_mod *= scale;
            w_type *= scale;
            w_size *= scale;
        }
        let w_name = if cw[0] > 40.0 {
            cw[0].clamp(min_name, (avail_w - w_mod - w_type - w_size).max(min_name))
        } else {
            (avail_w - w_mod - w_type - w_size).max(min_name)
        };
        (w_name, w_mod, w_type, w_size)
    }

    pub(crate) fn persist_pane_folder_view(&mut self, pane_idx: usize) {
        let Some(p) = self.panes.get(pane_idx) else {
            return;
        };
        if p.is_home_view
            || p.is_recycle_view
            || p.is_network_view
            || p.is_cloud_view
            || p.is_search_mode
            || p.ftp.is_some()
            || p.archive.is_some()
            || p.active_tag_view.is_some()
            || p.dir.as_os_str().is_empty()
            || p.dir.to_string_lossy().starts_with("::")
        {
            return;
        }
        let pref = theme::FolderViewPref {
            view_mode: p.view_mode,
            sort_by: p.sort_by,
            sort_asc: p.sort_asc,
            group_by: p.group_by,
        };
        self.settings.set_folder_view(&p.dir, pref);
        self.settings.save();
    }

    pub(crate) fn recompute_pane_comparison(&mut self) {
        if !self.dual_pane || self.panes.len() < 2 {
            for p in &mut self.panes {
                p.compare_active = false;
                p.compare_status.clear();
            }
            return;
        }
        let map0: HashMap<String, (u64, u64, bool)> = self.panes[0]
            .visible_entries
            .iter()
            .map(|e| (e.name.to_ascii_lowercase(), (e.size, e.modified_unix, e.is_dir)))
            .collect();
        let map1: HashMap<String, (u64, u64, bool)> = self.panes[1]
            .visible_entries
            .iter()
            .map(|e| (e.name.to_ascii_lowercase(), (e.size, e.modified_unix, e.is_dir)))
            .collect();
        let mut st0 = HashMap::new();
        for e in &self.panes[0].visible_entries {
            let k = e.name.to_ascii_lowercase();
            match map1.get(&k) {
                None => {
                    st0.insert(e.path.clone(), CompareMark::Unique);
                }
                Some(&(s1, m1, d1)) => {
                    if e.is_dir || d1 {
                        if e.is_dir != d1 {
                            st0.insert(e.path.clone(), CompareMark::Unique);
                        }
                    } else if e.modified_unix > m1 {
                        st0.insert(e.path.clone(), CompareMark::Newer);
                    } else if e.modified_unix < m1 {
                        st0.insert(e.path.clone(), CompareMark::Older);
                    } else if e.size != s1 {
                        st0.insert(e.path.clone(), CompareMark::Newer);
                    }
                }
            }
        }
        let mut st1 = HashMap::new();
        for e in &self.panes[1].visible_entries {
            let k = e.name.to_ascii_lowercase();
            match map0.get(&k) {
                None => {
                    st1.insert(e.path.clone(), CompareMark::Unique);
                }
                Some(&(s0, m0, d0)) => {
                    if e.is_dir || d0 {
                        if e.is_dir != d0 {
                            st1.insert(e.path.clone(), CompareMark::Unique);
                        }
                    } else if e.modified_unix > m0 {
                        st1.insert(e.path.clone(), CompareMark::Newer);
                    } else if e.modified_unix < m0 {
                        st1.insert(e.path.clone(), CompareMark::Older);
                    } else if e.size != s0 {
                        st1.insert(e.path.clone(), CompareMark::Newer);
                    }
                }
            }
        }
        self.panes[0].compare_status = st0;
        self.panes[1].compare_status = st1;
    }

    pub(crate) fn update_address_autocomplete(&mut self) {
        if self.focus != FocusField::PathInput {
            return;
        }
        let raw = self.path_input.text.trim().to_string();
        if raw.is_empty() || raw.starts_with('>') || raw.starts_with("ftp://") || raw.starts_with("ftps://") || raw.starts_with("sftp://") {
            if matches!(self.active_menu, Some(ActiveMenu::AddressAutocomplete { .. })) {
                self.active_menu = None;
            }
            return;
        }
        let mut suggestions: Vec<(String, PathBuf)> = Vec::new();
        let (parent_opt, prefix_low) = if raw.ends_with('\\') || raw.ends_with('/') {
            (Some(PathBuf::from(&raw)), String::new())
        } else {
            let pb = PathBuf::from(&raw);
            let par = pb.parent().map(|p| p.to_path_buf());
            let pref = pb
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            (par, pref)
        };
        if let Some(par) = parent_opt {
            if par.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&par) {
                    for ent in rd.filter_map(|e| e.ok()).take(240) {
                        let ft = match ent.file_type() {
                            Ok(t) => t,
                            Err(_) => continue,
                        };
                        if !ft.is_dir() {
                            continue;
                        }
                        let name = ent.file_name().to_string_lossy().into_owned();
                        if prefix_low.is_empty() || name.to_ascii_lowercase().starts_with(&prefix_low) {
                            suggestions.push((name, ent.path()));
                            if suggestions.len() >= 10 {
                                break;
                            }
                        }
                    }
                }
            }
        }
        if suggestions.len() < 10 {
            let raw_low = raw.to_ascii_lowercase();
            for p in [
                &self.places.home,
                &self.places.desktop,
                &self.places.downloads,
                &self.places.documents,
                &self.places.pictures,
                &self.places.music,
                &self.places.videos,
            ] {
                let s = p.to_string_lossy();
                if s.to_ascii_lowercase().contains(&raw_low) && !suggestions.iter().any(|(_, sp)| sp == p) {
                    suggestions.push((dir_title(p), p.clone()));
                    if suggestions.len() >= 10 {
                        break;
                    }
                }
            }
        }
        suggestions.sort_by(|a, b| cmp_ascii_ci(&a.0, &b.0));
        if suggestions.is_empty() {
            if matches!(self.active_menu, Some(ActiveMenu::AddressAutocomplete { .. })) {
                self.active_menu = None;
            }
        } else {
            let ar = self.layout.address_bar;
            self.active_menu = Some(ActiveMenu::AddressAutocomplete {
                x: ar.x,
                y: ar.y + ar.h + 4.0,
                w: ar.w.max(260.0),
                suggestions,
                selected: 0,
            });
        }
    }

    pub(crate) fn toggle_search_chip_token(&mut self, chip_tok: &str) {
        let cur = self.search_input.text.trim().to_string();
        let tokens: Vec<&str> = cur.split_whitespace().collect();
        let next = if tokens.iter().any(|t| t.eq_ignore_ascii_case(chip_tok)) {
            tokens
                .into_iter()
                .filter(|t| !t.eq_ignore_ascii_case(chip_tok))
                .collect::<Vec<_>>()
                .join(" ")
        } else if cur.is_empty() {
            chip_tok.to_string()
        } else {
            format!("{cur} {chip_tok}")
        };
        self.search_input.set_text(next, false);
        self.apply_filter_and_sort(self.active_pane_idx);
    }

    pub(crate) fn prepare_preview_gpu_resources(&mut self, gfx: &Renderer) {
        let Some(ref data) = self.preview.data else {
            return;
        };
        match data {
            crate::fs::QuickPreviewData::Svg { path, svg_bytes, .. } => {
                if self.preview.svg_bitmap.is_none() && self.preview.path.as_ref() == Some(path) {
                    let (w, h) = crate::gfx::fit_svg_dimensions(svg_bytes, 420, 320);
                    self.preview.svg_bitmap = gfx.render_svg_to_bitmap(svg_bytes, w, h);
                }
            }
            crate::fs::QuickPreviewData::AnimatedGif { path, frames, .. } => {
                if self.preview.gif_frames.is_empty() && self.preview.path.as_ref() == Some(path) {
                    let mut uploaded = Vec::with_capacity(frames.len());
                    for f in frames {
                        if let Some(bmp) = gfx.create_bitmap_from_bgra(f.width, f.height, &f.bgra) {
                            uploaded.push((bmp, f.delay_ms));
                        }
                    }
                    self.preview.gif_frames = uploaded;
                    self.preview.gif_frame_idx = 0;
                    self.preview.gif_last_tick = Instant::now();
                }
            }
            crate::fs::QuickPreviewData::Font { path, font_bytes, font_label, .. } => {
                if self.preview.font_bitmap.is_none() && self.preview.path.as_ref() == Some(path) {
                    let w = self.layout.preview_pane.map(|r| (r.w - 32.0).max(200.0) as u32).unwrap_or(260);
                    self.preview.font_bitmap = gfx.render_font_specimen_bitmap(
                        font_bytes,
                        font_label,
                        w,
                        210,
                        self.palette.is_dark,
                    );
                }
            }
            _ => {}
        }
    }

    pub(crate) fn toggle_file_sizes(&mut self) {
        self.show_file_sizes = !self.show_file_sizes;
        self.settings.show_file_sizes = self.show_file_sizes;
        self.settings.save();
        if self.show_file_sizes && self.show_folder_sizes {
            self.apply_filter_and_sort(self.active_pane_idx);
        }
    }

    pub(crate) fn apply_theme_mode(&mut self, mode: theme::ThemeMode, win: &Window) {
        self.settings.theme_mode = mode;
        self.settings.save();
        let is_dark = mode.resolve_is_dark(platform::is_windows_light_theme());
        let base = if is_dark {
            theme::Palette::dark_mica()
        } else {
            theme::Palette::light_mica()
        };
        self.palette = base.with_selection_accent(self.settings.selection_accent);
        self.preview.font_bitmap = None;
        self.ensure_installed_cloud_logos_loaded();
        if self.panes.iter().any(|p| p.is_cloud_view) {
            self.ensure_cloud_logos_loaded();
        }
        win.set_mica_dark_mode(self.palette.is_dark);
    }

    pub(crate) fn toggle_mica_theme(&mut self, win: &Window) {
        let next_mode = if self.palette.is_dark {
            theme::ThemeMode::Light
        } else {
            theme::ThemeMode::Dark
        };
        self.apply_theme_mode(next_mode, win);
        self.show_toast(if self.palette.is_dark {
            "Dark Mica"
        } else {
            "Light Mica"
        });
    }

    pub(crate) fn open_terminal_in(&mut self, dir: &Path) {
        let target = if self.active_pane().is_home_view
            || self.active_pane().is_recycle_view
            || self.active_pane().is_cloud_view
            || self.active_pane().is_network_view
        {
            self.places.home.as_path()
        } else {
            dir
        };
        if let Err(e) = ops::open_terminal_at_with(target, self.settings.terminal_app) {
            self.show_toast_kind(ToastKind::Error, e);
        }
    }

    fn collect_disk_cache_entries(&self) -> Vec<(String, u32, u32, Arc<[u8]>)> {
        self.cpu_icon_cache
            .iter()
            .filter(|(k, _)| is_permanent_disk_cache_key(k))
            .map(|(k, (w, h, px))| (k.clone(), *w, *h, Arc::clone(px)))
            .collect()
    }

    fn spawn_save_disk_icon_cache(&mut self) {
        if !self.disk_cache_dirty {
            return;
        }
        self.disk_cache_dirty = false;
        self.disk_cache_save_at = None;
        let entries = self.collect_disk_cache_entries();
        if !entries.is_empty() {
            std::thread::spawn(move || {
                crate::fs::save_disk_icon_cache(entries);
            });
        }
    }

    fn persist_window_session(&mut self, win: &Window) {
        if self.disk_cache_dirty {
            self.disk_cache_dirty = false;
            self.disk_cache_save_at = None;
            let entries = self.collect_disk_cache_entries();
            if !entries.is_empty() {
                crate::fs::save_disk_icon_cache(entries);
            }
        }
        if self.settings.remember_window_bounds {
            if let Some((x, y, w, h, max)) = win.save_window_placement() {
                self.settings.win_x = Some(x);
                self.settings.win_y = Some(y);
                self.settings.win_w = w;
                self.settings.win_h = h;
                self.settings.win_maximized = max;
            }
        }
        if self.settings.restore_tabs_on_startup {
            self.save_active_pane_to_tab();
            let mut list = Vec::with_capacity(self.tabs.len() + 3);
            let mut active_slot = 0usize;
            for t in &self.tabs {
                let tok = if t.is_home_view {
                    "velum://home".to_string()
                } else if t.is_recycle_view {
                    "velum://recycle".to_string()
                } else if t.is_cloud_view {
                    "velum://cloud".to_string()
                } else if t.is_network_view {
                    "velum://network".to_string()
                } else if t.dir.is_dir() {
                    t.dir.to_string_lossy().into_owned()
                } else {
                    continue;
                };
                if t.id == self.active_tab_id {
                    active_slot = list.len();
                }
                list.push(tok);
            }
            if !list.is_empty() {
                list.push(format!("velum://active/{active_slot}"));
                if self.dual_pane && self.panes.len() > 1 {
                    let p1 = &self.panes[1];
                    let p2_tok = if p1.is_home_view {
                        Some("velum://home".to_string())
                    } else if p1.is_recycle_view {
                        Some("velum://recycle".to_string())
                    } else if p1.is_cloud_view {
                        Some("velum://cloud".to_string())
                    } else if p1.is_network_view {
                        Some("velum://network".to_string())
                    } else if p1.dir.is_dir() {
                        Some(p1.dir.to_string_lossy().into_owned())
                    } else {
                        None
                    };
                    if let Some(p2) = p2_tok {
                        list.push(format!("velum://pane2/{p2}"));
                        list.push(if self.split_vertical { "velum://split/v" } else { "velum://split/h" }.into());
                    }
                }
            }
            self.settings.saved_tabs = list;
        }
        if let Err(e) = self.settings.save_checked() {
            self.show_toast_kind(ToastKind::Error, e);
        }
    }

    pub(crate) fn apply_selection_accent_mode(
        &mut self,
        accent: theme::SelectionAccent,
        persist: bool,
    ) {
        self.settings.selection_accent = accent;
        if persist {
            self.settings.save();
        }
        let base = if self.palette.is_dark {
            theme::Palette::dark_mica()
        } else {
            theme::Palette::light_mica()
        };
        self.palette = base.with_selection_accent(accent);
    }

    pub(crate) fn apply_selection_accent(&mut self, accent: theme::SelectionAccent) {
        self.apply_selection_accent_mode(accent, true);
    }

    pub(crate) fn open_settings_modal(&mut self) {
        self.active_menu = None;
        if let Some(ActiveModal::Settings {
            ref mut closing,
            ref mut focus_search,
            ref mut search_input,
            ref mut custom_hex_input,
            ref mut hex_error,
            ref mut kbd_focus,
            ref mut recording_hotkey,
            ..
        }) = self.active_modal
        {
            *closing = false;
            *focus_search = true;
            *hex_error = None;
            *kbd_focus = Some(0);
            *recording_hotkey = false;
            custom_hex_input.blur();
            search_input.focus(false);
            self.focus = FocusField::Modal;
            self.last_anim = Instant::now();
            return;
        }
        let (ar, ag, ab) = self.settings.selection_accent.rgb();
        let hsv = theme::rgb_to_hsv(ar, ag, ab);
        let hex = self.settings.selection_accent.to_hex();
        let mut search_input = TextInput::new("Search Settings");
        search_input.focus(false);
        let mut custom_hex_input = TextInput::new("#FFFFFF");
        custom_hex_input.set_text(hex, false);
        self.settings_kbd_hits.clear();
        let open_progress = if self.animations_enabled() { 0.0 } else { 1.0 };
        self.active_modal = Some(ActiveModal::Settings {
            category: SettingsCategory::Appearance,
            search_input,
            custom_hex_input,
            focus_search: true,
            hex_error: None,
            kbd_focus: Some(0),
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll: 0.0,
            recording_hotkey: false,
            recording_shortcut: None,
            bang_trigger_input: TextInput::new("Trigger (e.g. ddg)"),
            bang_name_input: TextInput::new("Name (e.g. DuckDuckGo)"),
            bang_url_input: TextInput::new("URL with {query}"),
            bang_focus: 0,
            open_progress,
            closing: false,
            seg_anim_x: [None; 8],
            seg_target_x: [0.0; 8],
            body_view_h: 520.0,
            color_picker_open: false,
            picker_hsv: hsv,
            picker_drag: 0,
            picker_sv_rect: Default::default(),
            picker_hue_rect: Default::default(),
        });
        self.focus = FocusField::Modal;
        self.last_anim = Instant::now();
    }

    fn update_color_picker_from_point(&mut self, x: f32, y: f32, mode: u8) {
        let next_rgb = if let Some(ActiveModal::Settings {
            ref mut picker_hsv,
            picker_sv_rect,
            picker_hue_rect,
            ref mut custom_hex_input,
            ref mut hex_error,
            ..
        }) = self.active_modal
        {
            if mode == 1 && picker_sv_rect.w > 1.0 && picker_sv_rect.h > 1.0 {
                picker_hsv.1 = ((x - picker_sv_rect.x) / picker_sv_rect.w).clamp(0.0, 1.0);
                picker_hsv.2 = (1.0 - (y - picker_sv_rect.y) / picker_sv_rect.h).clamp(0.0, 1.0);
            } else if mode == 2 && picker_hue_rect.w > 1.0 {
                picker_hsv.0 = (((x - picker_hue_rect.x) / picker_hue_rect.w).clamp(0.0, 1.0)) * 359.5;
            }
            let (r, g, b) = theme::hsv_to_rgb(picker_hsv.0, picker_hsv.1, picker_hsv.2);
            custom_hex_input.set_text(format!("#{r:02X}{g:02X}{b:02X}"), false);
            *hex_error = None;
            Some(theme::SelectionAccent::Custom(r, g, b))
        } else {
            None
        };
        if let Some(accent) = next_rgb {
            self.apply_selection_accent_mode(accent, false);
        }
    }

    fn close_active_modal(&mut self, win: &Window) {
        if matches!(self.active_modal, Some(ActiveModal::InitialSetup { .. })) {
            self.settings.setup_prompted = true;
            self.settings.save();
        }
        let anims_on = self.animations_enabled();
        if let Some(ActiveModal::Settings {
            ref mut closing,
            ref mut recording_hotkey,
            ref mut kbd_focus,
            ref mut search_input,
            ref mut custom_hex_input,
            ref mut focus_search,
            ..
        }) = self.active_modal
        {
            *recording_hotkey = false;
            *kbd_focus = None;
            *focus_search = false;
            search_input.blur();
            custom_hex_input.blur();
            if !*closing {
                if !anims_on {
                    self.active_modal = None;
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    win.request_paint();
                    return;
                }
                *closing = true;
                self.focus = FocusField::Pane(self.active_pane_idx);
                self.last_anim = Instant::now();
                win.request_paint();
            }
            return;
        }
        if let Some(ActiveModal::TransferConflict { ref conflict, .. }) = self.active_modal {
            if let Some(ctrl) = self.transfer_controls.get(&conflict.job_id) {
                ctrl.resolve_conflict(None);
            }
        }
        if let Some(ActiveModal::GitAskpass { req_id, .. }) = self.active_modal {
            let _ = self.git.tx.send(GitCommand::RespondAskpass { id: req_id, response: None });
        }
        self.active_modal = None;
        self.focus = FocusField::Pane(self.active_pane_idx);
    }

    pub(crate) fn open_git_conflict_modal(&mut self, repo_root: PathBuf, path: Option<PathBuf>) {
        let conflicts = self
            .active_pane()
            .git
            .as_ref()
            .filter(|g| g.root == repo_root)
            .map(|g| g.conflict_paths.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| {
                self.panes
                    .iter()
                    .find_map(|p| p.git.as_ref().filter(|g| g.root == repo_root && !g.conflict_paths.is_empty()).map(|g| g.conflict_paths.clone()))
            })
            .unwrap_or_default();
        let active_file = path
            .or_else(|| conflicts.first().cloned())
            .unwrap_or_else(|| repo_root.clone());
        if active_file == repo_root && conflicts.is_empty() {
            self.show_toast("No conflicted files found");
            return;
        }
        let conflict_paths = if conflicts.is_empty() {
            vec![active_file.clone()]
        } else {
            conflicts
        };
        self.conflict_load_gen = self.conflict_load_gen.wrapping_add(1);
        let gen_id = self.conflict_load_gen;
        let _ = self.git.tx.send(GitCommand::LoadConflict {
            gen_id,
            repo_root: repo_root.clone(),
            path: active_file.clone(),
        });
        self.active_modal = Some(ActiveModal::GitConflict {
            repo_root,
            conflict_paths,
            active_file,
            data: None,
            loading: true,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll: 0.0,
            scroll_track: Default::default(),
        });
        self.focus = FocusField::Modal;
    }

    pub(crate) fn diff_selection_patch_info(
        &self,
        card_key: &str,
    ) -> Option<(PathBuf, PathBuf, bool, usize, Vec<(usize, usize)>)> {
        let (sel_key, side, (r0, _), (r1, _)) = self.diff_ordered_bounds()?;
        if sel_key != card_key {
            return None;
        }

        let (repo_root, file_path, badge, default_staged, lines): (PathBuf, PathBuf, crate::git::GitFileState, bool, Vec<crate::git::DiffLine>) =
            if let Some(rel) = card_key.strip_prefix("work:") {
                let g = self.active_pane().git.as_ref()?;
                let f = self
                    .active_pane()
                    .git_tree
                    .working_diffs
                    .iter()
                    .find(|d| d.rel_path == rel)?;
                (
                    g.root.clone(),
                    f.path.clone(),
                    f.badge,
                    f.is_staged && !f.is_unstaged,
                    f.lines.clone(),
                )
            } else if let Some(p_str) = card_key.strip_prefix("preview:") {
                let g = self.active_pane().git.as_ref()?;
                let (dp, staged, ls) = self.preview.git_diff.as_ref()?;
                if dp.to_string_lossy() != p_str {
                    return None;
                }
                let badge = g
                    .statuses
                    .get(dp)
                    .copied()
                    .unwrap_or(crate::git::GitFileState::Modified);
                (g.root.clone(), dp.clone(), badge, *staged, ls.clone())
            } else {
                return None;
            };

        if badge == crate::git::GitFileState::Conflict || lines.is_empty() {
            return None;
        }

        let mut picked_by_section: [Vec<(usize, usize)>; 2] = [Vec::new(), Vec::new()];
        let mut cur_staged = default_staged;
        let mut hunk_ord_per_sec = [0usize; 2];
        let mut active_hunk: Option<usize> = None;
        let mut in_hunk_idx = 0usize;

        if side == DiffSelectionSide::Unified {
            for (idx, line) in lines.iter().enumerate() {
                match line.kind {
                    crate::git::DiffLineKind::Meta => {
                        if line.text == "Staged changes" {
                            cur_staged = true;
                            active_hunk = None;
                        } else if line.text == "Unstaged changes" {
                            cur_staged = false;
                            active_hunk = None;
                        }
                    }
                    crate::git::DiffLineKind::Hunk => {
                        let s = if cur_staged { 1 } else { 0 };
                        active_hunk = Some(hunk_ord_per_sec[s]);
                        hunk_ord_per_sec[s] += 1;
                        in_hunk_idx = 0;
                    }
                    crate::git::DiffLineKind::Context => {
                        in_hunk_idx += 1;
                    }
                    crate::git::DiffLineKind::Add | crate::git::DiffLineKind::Del => {
                        if idx >= r0 && idx <= r1 {
                            if let Some(ho) = active_hunk {
                                let s = if cur_staged { 1 } else { 0 };
                                picked_by_section[s].push((ho, in_hunk_idx));
                            }
                        }
                        in_hunk_idx += 1;
                    }
                }
            }
        } else {
            let mut split_idx = 0usize;
            let mut i = 0usize;
            while i < lines.len() {
                let l = &lines[i];
                match l.kind {
                    crate::git::DiffLineKind::Meta => {
                        if l.text == "Staged changes" {
                            cur_staged = true;
                            active_hunk = None;
                        } else if l.text == "Unstaged changes" {
                            cur_staged = false;
                            active_hunk = None;
                        }
                        split_idx += 1;
                        i += 1;
                    }
                    crate::git::DiffLineKind::Hunk => {
                        let s = if cur_staged { 1 } else { 0 };
                        active_hunk = Some(hunk_ord_per_sec[s]);
                        hunk_ord_per_sec[s] += 1;
                        in_hunk_idx = 0;
                        split_idx += 1;
                        i += 1;
                    }
                    crate::git::DiffLineKind::Context => {
                        in_hunk_idx += 1;
                        split_idx += 1;
                        i += 1;
                    }
                    crate::git::DiffLineKind::Del | crate::git::DiffLineKind::Add => {
                        let s = if cur_staged { 1 } else { 0 };
                        let ho = active_hunk;
                        let mut dels = Vec::new();
                        while i < lines.len() && lines[i].kind == crate::git::DiffLineKind::Del {
                            dels.push(in_hunk_idx);
                            in_hunk_idx += 1;
                            i += 1;
                        }
                        let mut adds = Vec::new();
                        while i < lines.len() && lines[i].kind == crate::git::DiffLineKind::Add {
                            adds.push(in_hunk_idx);
                            in_hunk_idx += 1;
                            i += 1;
                        }
                        let n = dels.len().max(adds.len());
                        for k in 0..n {
                            let sr = split_idx + k;
                            if sr >= r0 && sr <= r1 {
                                if let Some(hord) = ho {
                                    if side == DiffSelectionSide::Left {
                                        if let Some(&ih) = dels.get(k) {
                                            picked_by_section[s].push((hord, ih));
                                        }
                                    } else if let Some(&ih) = adds.get(k) {
                                        picked_by_section[s].push((hord, ih));
                                    }
                                }
                            }
                        }
                        split_idx += n;
                    }
                }
            }
        }

        let (chosen_staged, picked) = if !picked_by_section[0].is_empty() && picked_by_section[1].is_empty() {
            (false, std::mem::take(&mut picked_by_section[0]))
        } else if !picked_by_section[1].is_empty() && picked_by_section[0].is_empty() {
            (true, std::mem::take(&mut picked_by_section[1]))
        } else if !picked_by_section[0].is_empty() {
            (false, std::mem::take(&mut picked_by_section[0]))
        } else {
            return None;
        };

        if picked.is_empty() {
            None
        } else {
            let count = picked.len();
            Some((repo_root, file_path, chosen_staged, count, picked))
        }
    }

    pub(crate) fn toggle_dual_pane(&mut self, win: &Window) {
        if self.dual_pane {
            self.close_split_pane(self.active_pane_idx, win);
        } else {
            self.open_split_pane(win, self.split_vertical);
        }
    }

    fn set_active_pane(&mut self, idx: usize) {
        let idx = idx.min(self.panes.len().saturating_sub(1));
        if self.active_pane_idx != idx {
            self.panes[self.active_pane_idx].search_query = self.search_input.text.clone();
            self.active_pane_idx = idx;
            let sq = self.panes[idx].search_query.clone();
            self.search_input.set_text(sq, false);
        }
    }

    pub(crate) fn open_split_pane(&mut self, win: &Window, vertical: bool) {
        self.split_vertical = vertical;
        if !self.dual_pane {
            self.dual_pane = true;
            if self.panes[1].raw_entries.is_empty()
                && !self.panes[1].is_home_view
                && !self.panes[1].is_recycle_view
                && !self.panes[1].is_network_view
            {
                self.load_home_view(1, false);
            }
            self.set_active_pane(1);
            self.focus = FocusField::Pane(1);
        }
        self.relayout(win);
    }

    pub(crate) fn close_split_pane(&mut self, pid: usize, win: &Window) {
        if !self.dual_pane {
            return;
        }
        self.panes[self.active_pane_idx].search_query = self.search_input.text.clone();
        if pid == 0 {
            let p1_home = self.panes[1].is_home_view;
            let p1_recycle = self.panes[1].is_recycle_view;
            let p1_cloud = self.panes[1].is_cloud_view;
            let p1_network = self.panes[1].is_network_view;
            let p1_net_cont = self.panes[1].network_container.clone();
            let p1_ftp = self.panes[1].ftp.clone();
            let p1_arc = self.panes[1].archive.clone();
            let p1_tag = self.panes[1].active_tag_view;
            let p1_dir = self.panes[1].dir.clone();
            let p1_sq = self.panes[1].search_query.clone();
            self.panes[0].view_mode = self.panes[1].view_mode;
            self.panes[0].sort_by = self.panes[1].sort_by;
            self.panes[0].sort_asc = self.panes[1].sort_asc;
            self.panes[0].group_by = self.panes[1].group_by;
            self.panes[0].git_mode = self.panes[1].git_mode;
            self.panes[0].git_changes_only = self.panes[1].git_changes_only;
            self.panes[0].git_tree_open = self.panes[1].git_tree_open;
            self.panes[0].search_query = p1_sq;
            self.search_input.set_text("", false);
            if p1_home {
                self.load_home_view(0, false);
            } else if p1_recycle {
                self.load_recycle_bin_view(0, false);
            } else if p1_cloud {
                self.load_cloud_view(0, false);
            } else if let Some(loc) = p1_ftp {
                self.navigate_ftp(0, loc, false);
            } else if let Some(loc) = p1_arc {
                self.navigate_archive(0, loc, false);
            } else if p1_network {
                self.load_network_view(0, p1_net_cont);
            } else if let Some(tag) = p1_tag {
                self.active_pane_idx = 0;
                self.load_tag_view(tag);
            } else {
                self.navigate_to(0, p1_dir, false);
            }
        }
        self.dual_pane = false;
        self.active_pane_idx = 0;
        let sq0 = self.panes[0].search_query.clone();
        self.search_input.set_text(sq0, false);
        self.focus = FocusField::Pane(0);
        self.relayout(win);
    }

    pub(crate) fn swap_split_panes(&mut self) {
        if !self.dual_pane {
            return;
        }
        self.panes[self.active_pane_idx].search_query = self.search_input.text.clone();
        self.panes.swap(0, 1);
        self.panes[0].id = 0;
        self.panes[1].id = 1;
        self.active_pane_idx = 1 - self.active_pane_idx;
        let sq_active = self.panes[self.active_pane_idx].search_query.clone();
        self.search_input.set_text(sq_active, false);
        self.focus = FocusField::Pane(self.active_pane_idx);
        let p0_dir = self.panes[0].dir.clone();
        let p0_home = self.panes[0].is_home_view;
        let p0_recycle = self.panes[0].is_recycle_view;
        let p0_cloud = self.panes[0].is_cloud_view;
        let p0_network = self.panes[0].is_network_view;
        let p0_ftp = self.panes[0].ftp.clone();
        let p0_arc = self.panes[0].archive.clone();
        let p0_tag = self.panes[0].active_tag_view;
        let p0_sq = self.panes[0].search_query.clone();
        let mut p1_back = std::mem::take(&mut self.panes[1].back);
        let mut p1_fwd = std::mem::take(&mut self.panes[1].forward);
        if let Some(tab) = self.active_tab_mut() {
            std::mem::swap(&mut tab.back, &mut p1_back);
            std::mem::swap(&mut tab.forward, &mut p1_fwd);
            tab.dir = p0_dir.clone();
            tab.is_home_view = p0_home;
            tab.is_recycle_view = p0_recycle;
            tab.is_cloud_view = p0_cloud;
            tab.is_network_view = p0_network;
            tab.ftp = p0_ftp.clone();
            tab.archive = p0_arc.clone();
            tab.active_tag_view = p0_tag;
            tab.search_query = p0_sq;
            tab.title = if p0_home {
                "Home".into()
            } else if p0_recycle {
                "Recycle Bin".into()
            } else if p0_cloud {
                "Cloud Drives".into()
            } else if p0_network {
                "Network".into()
            } else if let Some(ref f) = p0_ftp {
                f.authority()
            } else if let Some(ref arc) = p0_arc {
                arc.title()
            } else {
                dir_title(&p0_dir)
            };
        }
        self.panes[1].back = p1_back;
        self.panes[1].forward = p1_fwd;
        self.sync_sidebar_highlight(&p0_dir);
    }

    pub(crate) fn open_folder_in_new_pane(&mut self, dir: PathBuf, win: &Window) {
        let target_pane = if self.dual_pane { 1 - self.active_pane_idx } else { 1 };
        self.dual_pane = true;
        self.set_active_pane(target_pane);
        self.focus = FocusField::Pane(target_pane);
        self.relayout(win);
        self.navigate_to(target_pane, dir, true);
    }

    pub(crate) fn open_path_in_new_tab(&mut self, dir: PathBuf) {
        self.save_active_pane_to_tab();
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(TabState {
            id,
            title: dir_title(&dir),
            dir: dir.clone(),
            active_tag_view: None,
            is_home_view: false,
            is_recycle_view: false,
            is_network_view: false,
            is_cloud_view: false,
            network_container: None,
            ftp: None,
            archive: None,
            view_mode: preset_to_view_mode(self.settings.default_view_mode),
            sort_by: SortBy::Name,
            sort_asc: true,
            group_by: GroupBy::None,
            git_mode: false,
            scroll_y: 0.0,
            search_query: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
        });
        self.active_tab_id = id;
        self.active_pane_idx = 0;
        self.navigate_to(0, dir, false);
    }

    fn save_active_pane_to_tab(&mut self) {
        let idx = self.active_tab_id;
        let p = &self.panes[0];
        let vm = p.view_mode;
        let sb = p.sort_by;
        let sa = p.sort_asc;
        let gb = p.group_by;
        let gm = p.git_mode;
        let sy = p.scroll_y;
        let nc = p.network_container.clone();
        let arc = p.archive.clone();
        let sq = if self.active_pane_idx == 0 {
            self.search_input.text.clone()
        } else {
            p.search_query.clone()
        };
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == idx) {
            tab.view_mode = vm;
            tab.sort_by = sb;
            tab.sort_asc = sa;
            tab.group_by = gb;
            tab.git_mode = gm;
            tab.scroll_y = sy;
            tab.network_container = nc;
            tab.archive = arc;
            tab.search_query = sq;
        }
    }

    fn close_batch_rename(&mut self) {
        if self.batch_rename.take().is_some() {
            self.batch_rename_dirty = false;
            self.batch_previews.clear();
            if self.focus == FocusField::BatchRename {
                self.focus = FocusField::Pane(self.active_pane_idx);
            }
        }
    }

    fn restore_tab_to_pane(&mut self, tab: TabState, dest_pane: usize) {
        self.fs.bump_thumb_generation();
        let vm = tab.view_mode;
        let sb = tab.sort_by;
        let sa = tab.sort_asc;
        let gb = tab.group_by;
        let gm = tab.git_mode;
        let sy = tab.scroll_y;
        let sq = tab.search_query.clone();

        if tab.is_home_view {
            self.load_home_view(dest_pane, false);
        } else if tab.is_recycle_view {
            self.load_recycle_bin_view(dest_pane, false);
        } else if tab.is_cloud_view {
            self.load_cloud_view(dest_pane, false);
        } else if let Some(ftp) = tab.ftp {
            self.navigate_ftp(dest_pane, ftp, false);
        } else if let Some(arc) = tab.archive {
            self.navigate_archive(dest_pane, arc, false);
        } else if tab.is_network_view {
            self.load_network_view(dest_pane, tab.network_container);
        } else if let Some(tag) = tab.active_tag_view {
            self.active_pane_idx = dest_pane;
            self.load_tag_view(tag);
        } else {
            self.navigate_to(dest_pane, tab.dir, false);
        }

        let pane = &mut self.panes[dest_pane];
        pane.view_mode = vm;
        pane.sort_by = sb;
        pane.sort_asc = sa;
        pane.group_by = gb;
        pane.git_mode = gm;
        pane.scroll_y = sy;
        pane.target_scroll_y = sy;
        pane.search_query = sq.clone();
        if dest_pane == self.active_pane_idx {
            self.search_input.set_text(sq, false);
        }
        self.apply_filter_and_sort_with_scroll(dest_pane, true);
    }

    pub(crate) fn cached_bg_verbs(&mut self, dir: &Path) -> (Vec<(String, String, String)>, Option<String>) {
        let cat_len = self.last_verb_catalog_len;
        if let Some((ref cdir, clen, ref rows, ref term_k)) = self.menu_verb_cache_bg {
            if cdir == dir && clen == cat_len {
                return (rows.clone(), term_k.clone());
            }
        }
        let verbs = self
            .shell_verbs
            .verbs_for_target(&crate::fs::shell_verbs::ShellVerbTarget::Background(dir.to_path_buf()));
        self.ensure_verb_icons(&verbs);
        let term_k = verbs
            .iter()
            .find(|v| v.label.to_ascii_lowercase().contains("terminal"))
            .map(|v| v.icon_key.clone());
        let rows: Vec<(String, String, String)> = verbs
            .into_iter()
            .map(|v| (v.id, v.label, v.icon_key))
            .collect();
        self.menu_verb_cache_bg = Some((dir.to_path_buf(), cat_len, rows.clone(), term_k.clone()));
        (rows, term_k)
    }

    pub(crate) fn cached_target_verbs(
        &mut self,
        target: crate::fs::shell_verbs::ShellVerbTarget,
    ) -> Vec<(String, String, String)> {
        let kind_tag: u8 = match target {
            crate::fs::shell_verbs::ShellVerbTarget::Directory(_) => 0,
            crate::fs::shell_verbs::ShellVerbTarget::Drive(_) => 1,
            crate::fs::shell_verbs::ShellVerbTarget::File(_) => 2,
            crate::fs::shell_verbs::ShellVerbTarget::Background(ref p) => {
                return self.cached_bg_verbs(p).0;
            }
        };
        let cat_len = self.last_verb_catalog_len;
        let path = target.path();
        if let Some((ckind, ref cpath, clen, ref rows)) = self.menu_verb_cache_target {
            if ckind == kind_tag && cpath == path && clen == cat_len {
                return rows.clone();
            }
        }
        let verbs = self.shell_verbs.verbs_for_target(&target);
        self.ensure_verb_icons(&verbs);
        let rows: Vec<(String, String, String)> = verbs
            .into_iter()
            .map(|v| (v.id, v.label, v.icon_key))
            .collect();
        self.menu_verb_cache_target = Some((kind_tag, path.clone(), cat_len, rows.clone()));
        rows
    }

    pub(crate) fn ensure_verb_icons(&mut self, verbs: &[ShellVerb]) {
        for v in verbs {
            if let Some(ref spec) = v.icon_spec {
                self.request_icon_key(
                    &v.icon_key,
                    IconRequest::IconResource {
                        key: v.icon_key.clone(),
                        spec: spec.clone(),
                    },
                );
            }
        }
    }

    pub(crate) fn tab_drop_zone(&self, x: f32, y: f32) -> Option<DropSplitSide> {
        let ws = self.layout.workspace;
        if !ws.contains(x, y) || ws.w < 100.0 || ws.h < 100.0 {
            return None;
        }
        let nx = (x - ws.x) / ws.w;
        let ny = (y - ws.y) / ws.h;
        if ny < 0.25 {
            Some(DropSplitSide::Top)
        } else if ny > 0.75 {
            Some(DropSplitSide::Bottom)
        } else if nx < 0.5 {
            Some(DropSplitSide::Left)
        } else {
            Some(DropSplitSide::Right)
        }
    }

    pub(crate) fn cached_is_dir(&self, path: &Path) -> bool {
        if let Some(&v) = self.dir_exists_cache.borrow().get(path) {
            return v;
        }
        let v = path.is_dir();
        let mut guard = self.dir_exists_cache.borrow_mut();
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(path.to_path_buf(), v);
        v
    }

    pub(crate) fn cached_lnk_target(&self, lnk_path: &Path) -> Option<PathBuf> {
        {
            let guard = self.lnk_target_cache.lock();
            if let Some(cached) = guard.get(lnk_path) {
                return cached.clone();
            }
        }
        let resolved = ops::resolve_shortcut_target(lnk_path);
        let mut guard = self.lnk_target_cache.lock();
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(lnk_path.to_path_buf(), resolved.clone());
        resolved
    }

    pub(crate) fn open_with_app_for_entry(&self, path: &Path, is_dir: bool) -> Option<(PathBuf, String)> {
        if is_dir {
            return None;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let label_of = |p: &Path| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("App")
                .to_string()
        };
        if matches!(ext.as_str(), "exe" | "bat" | "cmd" | "com") {
            return Some((path.to_path_buf(), label_of(path)));
        }
        if ext == "lnk" {
            if let Some(target) = self.cached_lnk_target(path) {
                if !target.is_dir() {
                    let t_ext = target
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(t_ext.as_str(), "exe" | "bat" | "cmd" | "com") {
                        return Some((path.to_path_buf(), label_of(path)));
                    }
                }
            }
        }
        None
    }

    pub(crate) fn resolve_drop_target(&self, x: f32, y: f32, copy_mod: bool) -> Option<DropTarget> {
        let drag = self.file_drag.as_ref().filter(|d| d.active)?;
        self.resolve_drop_target_for_paths_with(
            &drag.paths,
            Some(drag.src_pane),
            x,
            y,
            copy_mod,
            drag.shift_held,
            drag.archive_source.is_some(),
        )
    }

    pub(crate) fn resolve_drop_target_for_paths(
        &self,
        paths: &[PathBuf],
        src_pane: Option<usize>,
        x: f32,
        y: f32,
        copy_mod: bool,
    ) -> Option<DropTarget> {
        self.resolve_drop_target_for_paths_with(paths, src_pane, x, y, copy_mod, false, false)
    }

    pub(crate) fn resolve_drop_target_for_paths_with(
        &self,
        paths: &[PathBuf],
        src_pane: Option<usize>,
        x: f32,
        y: f32,
        copy_mod: bool,
        shift_mod: bool,
        from_archive: bool,
    ) -> Option<DropTarget> {
        if paths.is_empty() {
            return None;
        }
        let eq_path = |a: &Path, b: &Path| {
            a.to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
        };
        let is_forbidden_dir = |dir: &Path| is_drag_target_forbidden(paths, dir);
        let make_dir = |pane_id: Option<usize>, dir: PathBuf, label: String| {
            let same_vol = paths.iter().all(|s| crate::fs::transfer::same_volume(s, &dir));
            DropTarget::Dir {
                pane_id,
                dir,
                label,
                is_copy: copy_mod || from_archive || (!shift_mod && !same_vol),
            }
        };
        let hit = self.hit_test(x, y)?;
        match &hit.action {
            HitAction::FileRow { pane_id, idx } => {
                let pane = &self.panes[*pane_id];
                let entry = pane.visible_entries.get(*idx)?;
                if let Some(mut loc) = pane.ftp.clone() {
                    if entry.is_dir {
                        loc.remote_path = loc.entry_remote_path(&entry.name);
                    }
                    if src_pane != Some(*pane_id) {
                        return Some(DropTarget::FtpUpload {
                            pane_id: *pane_id,
                            loc,
                        });
                    }
                    return None;
                }
                if entry.is_dir && pane.archive.is_none() && self.cached_is_dir(&entry.path) {
                    if !is_forbidden_dir(&entry.path) {
                        return Some(make_dir(Some(*pane_id), entry.path.clone(), entry.name.clone()));
                    }
                    return None;
                }
                if entry.ext.eq_ignore_ascii_case("lnk") {
                    if let Some(target_dir) = self.cached_lnk_target(&entry.path).filter(|t| self.cached_is_dir(t)) {
                        if !is_forbidden_dir(&target_dir) {
                            return Some(make_dir(Some(*pane_id), target_dir, dir_title(&entry.path)));
                        }
                        return None;
                    }
                }
                if !paths.iter().any(|s| eq_path(s, &entry.path)) {
                    if let Some((app_path, label)) = self.open_with_app_for_entry(&entry.path, entry.is_dir) {
                        return Some(DropTarget::OpenWith { app_path, label });
                    }
                }
                if src_pane != Some(*pane_id)
                    && !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_network_view
                    && !pane.is_cloud_view
                    && !pane.is_search_mode
                    && pane.ftp.is_none()
                    && pane.archive.is_none()
                    && pane.active_tag_view.is_none()
                    && !paths.iter().any(|s| eq_path(s, &entry.path))
                    && !is_forbidden_dir(&pane.dir)
                {
                    return Some(make_dir(Some(*pane_id), pane.dir.clone(), dir_title(&pane.dir)));
                }
                None
            }
            HitAction::MillerRow { pane_id, col_idx, row_idx } => {
                let pane = &self.panes[*pane_id];
                let col = pane.miller_cols.get(*col_idx)?;
                let entry = col.entries.get(*row_idx)?;
                if entry.is_dir && pane.archive.is_none() && self.cached_is_dir(&entry.path) {
                    if !is_forbidden_dir(&entry.path) {
                        return Some(make_dir(Some(*pane_id), entry.path.clone(), entry.name.clone()));
                    }
                    return None;
                }
                if entry.ext.eq_ignore_ascii_case("lnk") {
                    if let Some(target_dir) = self.cached_lnk_target(&entry.path).filter(|t| self.cached_is_dir(t)) {
                        if !is_forbidden_dir(&target_dir) {
                            return Some(make_dir(Some(*pane_id), target_dir, dir_title(&entry.path)));
                        }
                        return None;
                    }
                }
                if !paths.iter().any(|s| eq_path(s, &entry.path)) {
                    if let Some((app_path, label)) = self.open_with_app_for_entry(&entry.path, entry.is_dir) {
                        return Some(DropTarget::OpenWith { app_path, label });
                    }
                }
                if !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_network_view
                    && !pane.is_cloud_view
                    && !pane.is_search_mode
                    && pane.ftp.is_none()
                    && pane.archive.is_none()
                    && pane.active_tag_view.is_none()
                    && self.cached_is_dir(&col.dir)
                    && !paths.iter().any(|s| eq_path(s, &entry.path))
                    && !is_forbidden_dir(&col.dir)
                {
                    return Some(make_dir(Some(*pane_id), col.dir.clone(), dir_title(&col.dir)));
                }
                None
            }
            HitAction::MillerColBg { pane_id, col_idx } => {
                let pane = &self.panes[*pane_id];
                let col = pane.miller_cols.get(*col_idx)?;
                if !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_network_view
                    && !pane.is_cloud_view
                    && !pane.is_search_mode
                    && pane.ftp.is_none()
                    && pane.archive.is_none()
                    && pane.active_tag_view.is_none()
                    && self.cached_is_dir(&col.dir)
                    && !is_forbidden_dir(&col.dir)
                {
                    return Some(make_dir(Some(*pane_id), col.dir.clone(), dir_title(&col.dir)));
                }
                None
            }
            HitAction::PaneBackground(pane_id) | HitAction::SplitPaneActivate(pane_id) => {
                let pane = &self.panes[*pane_id];
                if src_pane != Some(*pane_id) {
                    if let Some(loc) = pane.ftp.clone() {
                        return Some(DropTarget::FtpUpload {
                            pane_id: *pane_id,
                            loc,
                        });
                    }
                }
                if src_pane != Some(*pane_id)
                    && !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_network_view
                    && !pane.is_cloud_view
                    && !pane.is_search_mode
                    && pane.ftp.is_none()
                    && pane.archive.is_none()
                    && pane.active_tag_view.is_none()
                    && !is_forbidden_dir(&pane.dir)
                {
                    return Some(make_dir(Some(*pane_id), pane.dir.clone(), dir_title(&pane.dir)));
                }
                None
            }
            HitAction::HomeItem { pane_id, path } => {
                if self.cached_is_dir(path) && !is_forbidden_dir(path) {
                    return Some(make_dir(Some(*pane_id), path.clone(), dir_title(path)));
                }
                if !paths.iter().any(|s| eq_path(s, path)) {
                    if let Some((app_path, label)) = self.open_with_app_for_entry(path, false) {
                        return Some(DropTarget::OpenWith { app_path, label });
                    }
                }
                None
            }
            HitAction::SidebarSelect(id) => {
                let item = self
                    .sidebar_groups
                    .iter()
                    .flat_map(|(_, items)| items.iter())
                    .find(|i| i.id == *id)?;
                match &item.target {
                    SidebarTarget::Path(p) if self.cached_is_dir(p) && !is_forbidden_dir(p) => {
                        Some(make_dir(None, p.clone(), item.label.clone()))
                    }
                    SidebarTarget::RecycleBin if !from_archive => Some(DropTarget::RecycleBin),
                    _ => None,
                }
            }
            HitAction::BreadcrumbSegment(seg_idx) => {
                let pane = self.active_pane();
                if pane.is_home_view
                    || pane.is_recycle_view
                    || pane.is_cloud_view
                    || pane.is_network_view
                    || pane.is_search_mode
                    || pane.ftp.is_some()
                    || pane.active_tag_view.is_some()
                {
                    return None;
                }
                let segs = self.active_breadcrumb_segments();
                let (_, p) = segs.get(*seg_idx)?;
                if crate::fs::archive::ArchiveLocation::parse_history(p).is_none()
                    && self.cached_is_dir(p)
                    && !is_forbidden_dir(p)
                {
                    Some(make_dir(None, p.clone(), dir_title(p)))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub(crate) fn execute_drop_target(&mut self, resolved: DropTarget, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        match resolved {
            DropTarget::OpenWith { app_path, label } => {
                match ops::open_files_with_app(&app_path, paths) {
                    Ok(()) => self.show_toast(format!("Opening {} item(s) with {label}", paths.len())),
                    Err(e) => self.show_toast(e),
                }
            }
            DropTarget::RecycleBin => {
                self.enqueue_transfer(
                    crate::fs::transfer::TransferKind::DeleteRecycle,
                    paths.to_vec(),
                    None,
                    false,
                );
            }
            DropTarget::Dir { dir: dest_dir, is_copy, .. } => {
                if dest_dir.is_dir() {
                    if paths.first().is_some_and(|p| p.to_string_lossy().starts_with("::")) {
                        for p in paths {
                            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("device_item");
                            let target = ops::unique_path_in_dir(&dest_dir, name, None);
                            let cancel = std::sync::atomic::AtomicBool::new(false);
                            match crate::fs::copy_mtp_item_to_path(p, &target, &cancel) {
                                Ok(_) => self.show_toast(format!("Copied {name} from device")),
                                Err(e) => self.show_toast_kind(ToastKind::Error, e),
                            }
                        }
                        self.refresh_active_pane();
                        return;
                    }
                    let kind = if is_copy {
                        crate::fs::transfer::TransferKind::Copy
                    } else {
                        crate::fs::transfer::TransferKind::Move
                    };
                    self.enqueue_transfer(kind, paths.to_vec(), Some(dest_dir), false);
                }
            }
            DropTarget::FtpUpload { pane_id, loc } => {
                self.start_ftp_upload(pane_id, loc, paths.to_vec());
            }
            DropTarget::FtpDownload { pane_id, src_loc, dest_dir } => {
                let items: Vec<(String, bool)> = self
                    .panes
                    .get(pane_id)
                    .map(|p| {
                        p.visible_entries
                            .iter()
                            .filter(|e| paths.contains(&e.path))
                            .map(|e| (e.name.clone(), e.is_dir))
                            .collect()
                    })
                    .unwrap_or_default();
                if !items.is_empty() {
                    self.start_ftp_download(pane_id, src_loc, items, dest_dir, false);
                }
            }
        }
    }

    pub fn active_tab(&self) -> Option<&TabState> {
        self.tabs.iter().find(|t| t.id == self.active_tab_id)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TabState> {
        let id = self.active_tab_id;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn active_pane(&self) -> &PaneState {
        &self.panes[self.active_pane_idx]
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        &mut self.panes[self.active_pane_idx]
    }

    fn disk_breadcrumb_segments(&self, dir: &Path) -> Vec<(String, PathBuf)> {
        let mut segs = Vec::new();
        let mut accum = PathBuf::new();
        for comp in dir.components() {
            use std::path::Component;
            match comp {
                Component::Prefix(p) => {
                    let s = p.as_os_str().to_string_lossy().to_string();
                    accum.push(comp);
                    let label = self
                        .places
                        .drives
                        .iter()
                        .find(|d| d.path.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(&s))
                        .map(|d| d.label.clone())
                        .unwrap_or(s);
                    segs.push((label, accum.clone()));
                }
                Component::RootDir => {
                    accum.push(comp);
                    if let Some(last) = segs.last_mut() {
                        last.1 = accum.clone();
                    }
                }
                Component::Normal(n) => {
                    accum.push(n);
                    segs.push((n.to_string_lossy().to_string(), accum.clone()));
                }
                _ => {}
            }
        }
        if segs.is_empty() {
            segs.push((dir.to_string_lossy().to_string(), dir.to_path_buf()));
        }
        segs
    }

    pub fn active_breadcrumb_segments(&self) -> Vec<(String, PathBuf)> {
        let pane = self.active_pane();
        let dir = &pane.dir;
        if pane.is_home_view {
            return vec![("Home".into(), self.places.home.clone())];
        }
        if pane.is_recycle_view {
            return vec![("Recycle Bin".into(), self.places.home.clone())];
        }
        if pane.is_cloud_view {
            return vec![("Cloud Drives".into(), self.places.home.clone())];
        }
        if let Some(ref ftp) = pane.ftp {
            return ftp
                .breadcrumb_segments()
                .into_iter()
                .map(|(lbl, rem)| (lbl, PathBuf::from(rem)))
                .collect();
        }
        if let Some(ref arc) = pane.archive {
            let mut segs = self.disk_breadcrumb_segments(&arc.archive_path);
            if let Some(last) = segs.last_mut() {
                last.1 = crate::fs::archive::ArchiveLocation::root(arc.archive_path.clone()).encode_history();
            }
            if !arc.inner_path.is_empty() {
                let mut cur = String::new();
                for part in arc.inner_path.split('/') {
                    if part.is_empty() {
                        continue;
                    }
                    if !cur.is_empty() {
                        cur.push('/');
                    }
                    cur.push_str(part);
                    let hist = crate::fs::archive::ArchiveLocation::from_inner(arc.archive_path.clone(), &cur)
                        .encode_history();
                    segs.push((part.to_string(), hist));
                }
            }
            return segs;
        }
        if pane.is_network_view {
            let mut segs = vec![("Network".into(), dir.clone())];
            if let Some(ref c) = pane.network_container {
                segs.push((c.trim_start_matches('\\').to_string(), PathBuf::from(c)));
            }
            return segs;
        }
        if let Some(tag) = pane.active_tag_view {
            return vec![("Tags".into(), dir.clone()), (tag.name().into(), dir.clone())];
        }
        self.disk_breadcrumb_segments(dir)
    }

    pub(crate) fn toggle_fullscreen(&mut self, win: &Window) {
        if self.is_compact_overlay {
            self.set_compact_overlay(win, false);
        }
        self.is_fullscreen = !self.is_fullscreen;
        if self.is_fullscreen {
            self.saved_win_rect = Some(win.window_rect_px());
            win.set_bounds_px(win.monitor_rect_px(), Some(true));
        } else {
            let restore = self.saved_win_rect.take().unwrap_or(RECT {
                left: 120,
                top: 80,
                right: 1340,
                bottom: 840,
            });
            win.set_bounds_px(restore, Some(false));
        }
    }

    pub(crate) fn set_compact_overlay(&mut self, win: &Window, enable: bool) {
        if self.is_fullscreen && enable {
            self.toggle_fullscreen(win);
        }
        if self.is_compact_overlay == enable {
            return;
        }
        self.is_compact_overlay = enable;
        if enable {
            self.saved_was_maximized = win.is_maximized();
            if self.saved_was_maximized {
                win.restore_show();
            }
            self.saved_win_rect = Some(win.window_rect_px());
            let work = win.monitor_work_rect_px();
            let scale = (win.current_dpi() / 96.0).max(1.0);
            let pad_x = (18.0 * scale).round() as i32;
            let pad_y = (18.0 * scale).round() as i32;
            let cw = ((540.0 * scale) as i32).min((work.right - work.left - pad_x * 2).max(280));
            let ch = ((420.0 * scale) as i32).min((work.bottom - work.top - pad_y * 2).max(220));
            let rc = RECT {
                left: (work.right - cw - pad_x).max(work.left),
                top: (work.bottom - ch - pad_y).max(work.top),
                right: (work.right - pad_x).min(work.right),
                bottom: (work.bottom - pad_y).min(work.bottom),
            };
            win.set_bounds_px(rc, Some(true));
            self.show_toast("Compact overlay on");
        } else {
            let restore = self.saved_win_rect.take().unwrap_or(RECT {
                left: 120,
                top: 80,
                right: 1340,
                bottom: 840,
            });
            let was_max = self.saved_was_maximized;
            self.saved_was_maximized = false;
            win.set_bounds_px(restore, Some(false));
            if was_max && !win.is_maximized() {
                win.toggle_maximize();
            }
            self.show_toast("Compact overlay off");
        }
    }

    fn build_cloud_key_cache(places: &KnownPlaces) -> Vec<(String, String)> {
        places
            .cloud_drives
            .iter()
            .enumerate()
            .map(|(idx, info)| {
                let s = info
                    .path
                    .to_string_lossy()
                    .replace('/', "\\")
                    .to_ascii_lowercase();
                (s.trim_end_matches('\\').to_string(), format!("nav:cloud-{idx}"))
            })
            .collect()
    }

    fn build_drive_key_cache(places: &KnownPlaces) -> Vec<(String, String, String)> {
        places
            .drives
            .iter()
            .map(|d| {
                let s = d.path.to_string_lossy().to_ascii_lowercase();
                (
                    s.trim_end_matches(['\\', '/']).to_string(),
                    format!("drive:{}", d.id),
                    format!("nav:drv-{}", d.id),
                )
            })
            .collect()
    }

    fn build_special_folder_map(places: &KnownPlaces) -> HashMap<String, SpecialFolderHint> {
        let mut map = HashMap::with_capacity(24);
        let mut key_buf = String::with_capacity(128);
        for d in &places.drives {
            normalize_cut_key_into(&d.path, &mut key_buf);
            if !key_buf.is_empty() {
                map.insert(
                    key_buf.clone(),
                    SpecialFolderHint::Drive {
                        drv_key: format!("drive:{}", d.id),
                        nav_key: format!("nav:drv-{}", d.id),
                    },
                );
            }
        }
        for (idx, info) in places.cloud_drives.iter().enumerate() {
            let norm = info
                .path
                .to_string_lossy()
                .replace('/', "\\")
                .to_ascii_lowercase();
            let k = norm.trim_end_matches('\\').to_string();
            if !k.is_empty() {
                map.insert(
                    k,
                    SpecialFolderHint::Cloud {
                        nav_key: format!("nav:cloud-{idx}"),
                        logo_light: render::cloud_logo_key(&info.name, true),
                        logo_dark: render::cloud_logo_key(&info.name, false),
                        is_onedrive: info.provider == crate::fs::CloudProvider::OneDrive,
                    },
                );
            }
        }
        for (path, qa_key, nav_key) in [
            (&places.desktop, "qa:desktop", "nav:desktop"),
            (&places.downloads, "qa:downloads", "nav:downloads"),
            (&places.documents, "qa:documents", "nav:documents"),
            (&places.pictures, "qa:pictures", "nav:pictures"),
            (&places.music, "qa:music", "nav:music"),
            (&places.videos, "qa:videos", "nav:videos"),
        ] {
            normalize_cut_key_into(path, &mut key_buf);
            if !key_buf.is_empty() {
                map.insert(key_buf.clone(), SpecialFolderHint::Qa { qa_key, nav_key });
            }
        }
        if let Some(ref r) = places.repos {
            normalize_cut_key_into(r, &mut key_buf);
            if !key_buf.is_empty() {
                map.insert(
                    key_buf.clone(),
                    SpecialFolderHint::Qa {
                        qa_key: "qa:repos",
                        nav_key: "nav:repos",
                    },
                );
            }
        }
        map
    }

    pub(crate) fn cloud_drive_for_path(&self, path: &Path) -> Option<(usize, &crate::fs::CloudDriveInfo)> {
        let p_str = path.to_string_lossy();
        let p_trim = p_str.trim_end_matches(['\\', '/']);
        for (idx, (root_low, _)) in self.cloud_key_cache.iter().enumerate() {
            if root_low.is_empty() {
                continue;
            }
            if p_trim.len() == root_low.len() && p_trim.eq_ignore_ascii_case(root_low) {
                return self.places.cloud_drives.get(idx).map(|info| (idx, info));
            }
            if p_trim.len() > root_low.len() {
                let bytes = p_trim.as_bytes();
                let sep = bytes[root_low.len()];
                if (sep == b'\\' || sep == b'/') && p_trim[..root_low.len()].eq_ignore_ascii_case(root_low) {
                    return self.places.cloud_drives.get(idx).map(|info| (idx, info));
                }
            }
        }
        None
    }

    pub(crate) fn refresh_cloud_drives(&mut self) {
        self.places.drives = crate::fs::enumerate_drives();
        self.places.cloud_drives = crate::fs::discover_cloud_drives(&self.places.home, &self.places.drives);
        self.cloud_key_cache = Self::build_cloud_key_cache(&self.places);
        self.drive_key_cache = Self::build_drive_key_cache(&self.places);
        self.special_folder_map = Self::build_special_folder_map(&self.places);
        self.ensure_installed_cloud_logos_loaded();
        self.sidebar_groups = build_sidebar_groups(&self.places, &self.settings);
        for pane in &mut self.panes {
            if pane.is_home_view {
                pane.home_drives = self.places.drives.clone();
            }
        }
        let gdrive_covered = self.icon_cache.contains_key("cloud_logo:gdrive");
        let cloud_items: Vec<(usize, crate::fs::CloudDriveInfo)> = self
            .places
            .cloud_drives
            .iter()
            .cloned()
            .enumerate()
            .collect();
        for (idx, info) in cloud_items {
            if info.path.as_os_str().is_empty() {
                continue;
            }
            if info.provider == crate::fs::CloudProvider::GoogleDrive && gdrive_covered {
                continue;
            }
            let key = format!("nav:cloud-{idx}");
            self.requested_icons.remove(&key);
            if let Some(spec) = info.icon_spec {
                self.request_icon_key(&key, IconRequest::IconResource { key: key.clone(), spec });
            } else {
                self.request_icon_key(&key, IconRequest::PathIconOnly { key: key.clone(), path: info.path, size_px: 48, is_dir: true });
            }
        }
        self.request_cloud_usage(false);
    }

    pub(crate) fn request_cloud_usage(&mut self, force: bool) {
        let mut pending = Vec::new();
        for info in &self.places.cloud_drives {
            if !info.is_virtual_drive || !info.path.is_dir() {
                continue;
            }
            let my_drive = info.path.join("My Drive");
            let scan_root = if my_drive.is_dir() { my_drive } else { info.path.clone() };
            if force {
                self.folder_sizes.remove(&scan_root);
            }
            if !self.folder_sizes.contains_key(&scan_root) {
                pending.push(scan_root);
            }
        }
        if !pending.is_empty() {
            self.fs.request_cloud_folder_sizes(pending);
        }
    }

    pub(crate) fn redirect_panes_under(&mut self, root: &Path) {
        let root_low = root.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
        let prefix = format!("{root_low}\\");
        let under = |p: &Path| {
            let s = p.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
            s == root_low || s.starts_with(&prefix)
        };
        for i in 0..self.panes.len() {
            let is_fs = !self.panes[i].is_home_view
                && !self.panes[i].is_recycle_view
                && !self.panes[i].is_cloud_view
                && !self.panes[i].is_network_view
                && self.panes[i].ftp.is_none()
                && self.panes[i].active_tag_view.is_none();
            if is_fs && under(&self.panes[i].dir) {
                self.load_home_view(i, false);
            }
        }
        if let Some(ref prev_p) = self.preview.path {
            if under(prev_p) {
                self.preview.path = None;
                self.preview.data = None;
                self.preview.image_bmp = None;
                self.preview.pdf_pages.clear();
            }
        }
        self.fs.release_watch(self.places.home.clone());
        self.folder_sizes.retain(|p, _| !under(p));
        self.dir_non_empty.retain(|p, _| !under(p));
        self.probed_dirs.retain(|p| !under(p));
        self.preview.sha256.retain(|p, _| !under(p));
        self.fs.invalidate_search_index();
    }

    fn launch_cloud_client(&mut self, name: String, provider: crate::fs::CloudProvider, exe: PathBuf) {
        let mut cmd = std::process::Command::new(&exe);
        match provider {
            crate::fs::CloudProvider::GoogleDrive => {
                cmd.arg("--startup_mode");
            }
            crate::fs::CloudProvider::OneDrive => {
                cmd.arg("/background");
            }
            _ => {}
        }
        match cmd.spawn() {
            Ok(_) => {
                let now = Instant::now();
                self.pending_cloud_open = Some((provider, now + std::time::Duration::from_secs(25), now));
                self.show_toast(format!("Starting {name}..."));
            }
            Err(e) => {
                self.show_toast_kind(ToastKind::Error, format!("Could not start {name}: {e}"));
            }
        }
    }

    fn check_pending_cloud_open(&mut self) {
        let Some((provider, expires, _)) = self.pending_cloud_open else {
            return;
        };
        if let Some(mounted_path) = self
            .places
            .cloud_drives
            .iter()
            .find(|c| c.provider == provider && c.path.is_dir())
            .map(|c| c.path.clone())
        {
            self.pending_cloud_open = None;
            let idx = self.active_pane_idx;
            self.navigate_to(idx, mounted_path, true);
        } else if Instant::now() >= expires {
            self.pending_cloud_open = None;
        }
    }

    pub(crate) fn load_cloud_view(&mut self, pane_idx: usize, push_history: bool) {
        self.fs.bump_thumb_generation();
        self.ensure_cloud_logos_loaded();
        let was_cloud = self.panes[pane_idx].is_cloud_view;
        let old_dir = self.pane_history_token(pane_idx);
        if push_history && !was_cloud {
            self.push_pane_history(pane_idx, old_dir);
        }
        self.refresh_cloud_drives();
        let pane = &mut self.panes[pane_idx];
        pane.clear_view_flags();
        pane.is_cloud_view = true;
        pane.scan_gen = pane.scan_gen.wrapping_add(1);
        pane.search_query.clear();
        pane.loading = false;
        pane.scroll_y = 0.0;
        pane.target_scroll_y = 0.0;
        pane.raw_entries.clear();
        pane.visible_entries.clear();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.git = None;
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        self.active_nav = "cloud".into();
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.clear_view_flags();
                tab.is_cloud_view = true;
                tab.title = "Cloud Drives".into();
            }
            self.remember_last_location("cloud");
        }
    }

    pub(crate) fn navigate_ftp(&mut self, pane_idx: usize, loc: FtpLocation, push_history: bool) {
        self.fs.bump_thumb_generation();
        self.record_saved_network(&loc.display_url());
        let old_dir = self.pane_history_token(pane_idx);
        if push_history && self.panes[pane_idx].ftp.as_ref() != Some(&loc) {
            self.push_pane_history(pane_idx, old_dir);
        }
        let gen_id = self.ftp.request_dir(pane_idx, loc.clone());
        let pane = &mut self.panes[pane_idx];
        pane.ftp = Some(loc.clone());
        pane.archive = None;
        pane.archive_tree = None;
        pane.ftp_gen = gen_id;
        pane.scan_gen = pane.scan_gen.wrapping_add(1);
        pane.is_home_view = false;
        pane.is_recycle_view = false;
        pane.is_network_view = false;
        pane.is_cloud_view = false;
        pane.active_tag_view = None;
        pane.is_search_mode = false;
        pane.search_query.clear();
        pane.loading = true;
        pane.raw_entries.clear();
        pane.visible_entries.clear();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.git = None;
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.ftp = Some(loc.clone());
                tab.archive = None;
                tab.title = loc.authority();
                tab.is_home_view = false;
                tab.is_recycle_view = false;
                tab.is_network_view = false;
                tab.is_cloud_view = false;
                tab.active_tag_view = None;
            }
        }
        self.active_nav.clear();
    }

    pub(crate) fn open_ftp_connect_modal(&mut self) {
        let mut url_input = TextInput::new("ftp://server:21 or ftps://server:990");
        url_input.focus(false);
        self.active_menu = None;
        self.active_modal = Some(ActiveModal::FtpConnect { url_input });
        self.focus = FocusField::Modal;
    }

    fn filtered_palette_indices(&self) -> Vec<usize> {
        let query = match self.active_modal {
            Some(ActiveModal::CommandPalette { ref input, .. }) => input.text.trim(),
            _ => "",
        };
        filter_palette(query)
    }

    fn sync_search_placeholder(&mut self) {
        let pane = self.active_pane();
        let desired: std::borrow::Cow<'static, str> = if pane.is_home_view {
            "Search files in This PC".into()
        } else if pane.is_recycle_view {
            "Search files in Recycle Bin".into()
        } else if pane.is_cloud_view {
            "Search Cloud Drives".into()
        } else if pane.is_network_view {
            "Search Network".into()
        } else if let Some(ref loc) = pane.ftp {
            format!("Search {}", loc.host).into()
        } else if let Some(ref arc) = pane.archive {
            format!("Search inside {}", arc.title()).into()
        } else if let Some(tag) = pane.active_tag_view {
            format!("Search {} files", tag.name()).into()
        } else {
            let folder_name = self
                .places
                .drives
                .iter()
                .find(|d| d.path == pane.dir)
                .map(|d| d.label.clone())
                .unwrap_or_else(|| dir_title(&pane.dir));
            format!("Search files in {folder_name}").into()
        };
        if self.search_input.placeholder != desired.as_ref() {
            self.search_input.placeholder = desired.into_owned();
        }
    }

    pub fn animations_enabled(&self) -> bool {
        self.settings.animations_enabled && platform::animations_enabled()
    }

    fn snap_all_animations(&mut self) {
        self.sidebar_w = self.sidebar_target_w;
        self.sidebar_scroll_y = self.sidebar_target_scroll_y;
        self.preview.diff_scroll_y = self.preview.diff_target_scroll_y;
        self.preview.pdf_scroll_y = self.preview.pdf_target_scroll_y;
        self.sidebar_pill = self.sidebar_pill_target;
        self.git_mode_pill = self.git_mode_target;
        self.hover_fade_t = 1.0;
        self.transfer_hud_expand_t = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
        let mut close_settings = false;
        match self.active_modal {
            Some(ActiveModal::Settings {
                ref mut scroll_y,
                target_scroll_y,
                ref mut open_progress,
                closing,
                ref mut seg_anim_x,
                seg_target_x,
                ..
            }) => {
                *scroll_y = target_scroll_y;
                if closing {
                    close_settings = true;
                } else {
                    *open_progress = 1.0;
                }
                for slot in 0..8 {
                    if seg_anim_x[slot].is_some() {
                        seg_anim_x[slot] = Some(seg_target_x[slot]);
                    }
                }
            }
            Some(ActiveModal::ExtractTo {
                ref mut scroll_y,
                target_scroll_y,
                ..
            }) => {
                *scroll_y = target_scroll_y;
            }
            Some(ActiveModal::GitConflict {
                ref mut scroll_y,
                target_scroll_y,
                ..
            })
            | Some(ActiveModal::Permissions {
                ref mut scroll_y,
                target_scroll_y,
                ..
            })
            | Some(ActiveModal::GitBlame {
                ref mut scroll_y,
                target_scroll_y,
                ..
            }) => {
                *scroll_y = target_scroll_y;
            }
            _ => {}
        }
        if close_settings {
            self.active_modal = None;
        }
        for p in &mut self.panes {
            p.scroll_y = p.target_scroll_y;
            p.miller_scroll_x = p.miller_target_scroll_x;
            for col in &mut p.miller_cols {
                col.scroll_y = col.target_scroll_y;
            }
            p.git_tree.working_scroll_y = p.git_tree.working_target_scroll_y;
            p.git_tree.diff_scroll_y = p.git_tree.diff_target_scroll_y;
            p.git_tree.graph_scroll_y = p.git_tree.graph_target_scroll_y;
            p.git_tree.collapse_anim.clear();
        }
        for t in &mut self.toasts {
            if t.target_y >= 0.0 {
                t.anim_y = t.target_y;
            }
        }
    }

    fn render_frame(&mut self) {
        self.sync_search_placeholder();
        let cur_menu_disc = self.active_menu.as_ref().map(std::mem::discriminant);
        if cur_menu_disc.is_none() {
            self.menu_verb_cache_bg = None;
            self.menu_verb_cache_target = None;
        } else if cur_menu_disc != self.last_menu_disc {
            self.menu_opened_at = Instant::now();
        }
        self.last_menu_disc = cur_menu_disc;
        let cur_modal_disc = self.active_modal.as_ref().map(std::mem::discriminant);
        if cur_modal_disc.is_some() && cur_modal_disc != self.last_modal_disc {
            self.modal_opened_at = Instant::now();
        }
        self.last_modal_disc = cur_modal_disc;
        let steady = !self.animations_enabled();
        self.path_input.steady_caret = steady;
        self.search_input.steady_caret = steady;
        if let Some(ref mut ir) = self.inline_rename {
            ir.input.steady_caret = steady;
        }
        match self.active_modal {
            Some(ActiveModal::CommandPalette { ref mut input, .. })
            | Some(ActiveModal::GitCreateBranch { ref mut input, .. }) => {
                input.steady_caret = steady;
            }
            Some(ActiveModal::Settings {
                ref mut search_input,
                ref mut custom_hex_input,
                ..
            }) => {
                search_input.steady_caret = steady;
                custom_hex_input.steady_caret = steady;
            }
            _ => {}
        }
        if let Some(mut gfx) = self.gfx.take() {
            if let Some(rx) = self.hw_device_rx.take() {
                match rx.try_recv() {
                    Ok(hw) => {
                        let mut failed_keys: Vec<String> = Vec::new();
                        let mut preserved: Vec<(String, u32, u32, Arc<[u8]>)> = Vec::with_capacity(self.icon_cache.len());
                        for (k, bmp) in &self.icon_cache {
                            if let Some((w, h, pixels)) = self.cpu_icon_cache.get(k) {
                                preserved.push((k.clone(), *w, *h, Arc::clone(pixels)));
                            } else if let Some((w, h, bgra)) = gfx.read_bitmap_bgra(bmp) {
                                let arc: Arc<[u8]> = Arc::from(bgra);
                                self.cpu_icon_cache.insert(k.clone(), (w, h, Arc::clone(&arc)));
                                preserved.push((k.clone(), w, h, arc));
                            } else {
                                failed_keys.push(k.clone());
                            }
                        }
                        if gfx.install_hardware_device(hw) {
                            self.last_device_gen = gfx.device_generation;
                            self.icon_cache.clear();
                            self.git_avatars.clear();
                            self.color_picker_sv = None;
                            self.color_picker_hue = None;
                            self.preview.image_bmp = None;
                            self.preview.svg_bitmap = None;
                            self.preview.font_bitmap = None;
                            self.preview.gif_frames.clear();
                            self.preview.pdf_pages.clear();
                            self.preview.pdf_requested.clear();
                            for k in failed_keys {
                                self.requested_icons.remove(&k);
                                self.cpu_icon_cache.remove(&k);
                                self.icon_lru_gen.borrow_mut().remove(&k);
                            }
                            for (k, w, h, bgra) in preserved {
                                if let Some(bmp) = gfx.create_bitmap_from_bgra(w, h, &bgra) {
                                    self.icon_cache.insert(k, bmp);
                                } else {
                                    self.requested_icons.remove(&k);
                                    self.cpu_icon_cache.remove(&k);
                                    self.icon_lru_gen.borrow_mut().remove(&k);
                                }
                            }
                            self.requested_icons.retain(|k| {
                                is_permanent_icon_key(k) || self.icon_cache.contains_key(k)
                            });
                            self.thumb_order.retain(|(k, _)| self.icon_cache.contains_key(k));
                            self.non_thumb_icon_order.retain(|(k, _)| self.icon_cache.contains_key(k));
                            self.icon_lru_gen.borrow_mut().retain(|k, _| self.icon_cache.contains_key(k));
                            self.cpu_icon_cache.retain(|k, _| self.icon_cache.contains_key(k) || k.starts_with("cloud_logo:"));
                            self.gfx = Some(gfx);
                            self.ensure_installed_cloud_logos_loaded();
                            if self.panes.iter().any(|p| p.is_cloud_view) {
                                self.ensure_cloud_logos_loaded();
                            }
                            while let Some((key, payload)) = self.pending_icon_uploads.pop_front() {
                                self.upload_icon_payload(key, payload);
                            }
                            if !self.icon_cache.contains_key("__folder_sm__")
                                && !self.requested_icons.contains("__folder_sm__")
                            {
                                self.preload_shell_icons();
                            }
                            let Some(taken) = self.gfx.take() else { return; };
                            gfx = taken;
                        }
                    }
                    Err(crossbeam_channel::TryRecvError::Empty) => {
                        self.hw_device_rx = Some(rx);
                    }
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {}
                }
            }
            if gfx.device_generation != self.last_device_gen {
                self.last_device_gen = gfx.device_generation;
                self.icon_cache.clear();
                self.cpu_icon_cache.clear();
                self.git_avatars.clear();
                self.color_picker_sv = None;
                self.color_picker_hue = None;
                self.requested_icons.clear();
                self.thumb_order.clear();
                self.non_thumb_icon_order.clear();
                self.icon_lru_gen.borrow_mut().clear();
                while let Some((_, payload)) = self.pending_icon_uploads.pop_front() {
                    match payload {
                        IconPayload::Bitmap(raw) => unsafe {
                            let _ = DeleteObject(HBITMAP(raw as *mut _).into());
                        },
                        IconPayload::Icon(raw) => unsafe {
                            let _ = DestroyIcon(HICON(raw as *mut _));
                        },
                        IconPayload::File(_) | IconPayload::Bgra { .. } => {}
                    }
                }
                self.preview.image_bmp = None;
                self.preview.svg_bitmap = None;
                self.preview.font_bitmap = None;
                self.preview.gif_frames.clear();
                self.preview.pdf_pages.clear();
                self.preview.pdf_requested.clear();
                self.gfx = Some(gfx);
                self.preload_shell_icons();
                if self.panes.iter().any(|p| p.is_cloud_view) {
                    self.ensure_cloud_logos_loaded();
                }
                let Some(taken) = self.gfx.take() else { return; };
                gfx = taken;
            }
            self.prepare_preview_gpu_resources(&gfx);
            let layout = self.layout;
            render::render_app(self, &mut gfx, &layout);
            self.gfx = Some(gfx);
            if self.pending_post_first_frame {
                self.pending_post_first_frame = false;
                self.needs_post_show_init = true;
                platform::post_wake();
            }
            if self.pending_spotlight_spawn {
                self.pending_spotlight_spawn = false;
                platform::spawn_spotlight_daemon(false);
            }
        }
    }

    fn finish_post_show_init(&mut self) {
        self.needs_post_show_init = false;
        let deferred = std::mem::take(&mut self.deferred_disk_icons);
        if !deferred.is_empty() {
            if let Some(ref gfx_ref) = self.gfx {
                for (key, w, h, pixels) in deferred {
                    if !self.icon_cache.contains_key(&key) {
                        if let Some(bmp) = gfx_ref.create_bitmap_from_bgra(w, h, &pixels) {
                            self.icon_cache.insert(key.clone(), bmp);
                            self.cpu_icon_cache.insert(key.clone(), (w, h, pixels));
                            if key.starts_with("ext_sm:") || key.starts_with("ext_lg:") {
                                self.requested_icons.insert(key);
                            }
                        }
                    }
                }
            }
        }
        self.preload_shell_icons();
        if let Some(tx) = self.hw_device_tx.take() {
            spawn_hardware_device_warmup(move |dev| {
                let _ = tx.send(dev);
                crate::gfx::prewarm_next_window_gfx(true);
                platform::post_wake();
            });
        } else if self.gfx.as_ref().is_some_and(|g| g.is_hardware()) {
            crate::gfx::prewarm_next_window_gfx(true);
        }
        static REPAIRED_WIN_E: std::sync::Once = std::sync::Once::new();
        REPAIRED_WIN_E.call_once(|| {
            std::thread::spawn(|| {
                let _ = ops::repair_win_e_if_stale();
            });
        });
        self.fs.request_places_refresh(self.places.home.clone(), self.places.drives.clone());
        self.request_cloud_usage(false);
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        let message = msg.into();
        let kind = ToastKind::classify(&message);
        self.show_toast_kind(kind, message);
    }

    fn show_toast_kind(&mut self, kind: ToastKind, msg: impl Into<String>) {
        self.show_toast_inner(None, kind, msg.into());
    }

    fn show_toast_keyed(&mut self, key: impl Into<String>, kind: ToastKind, msg: impl Into<String>) {
        self.show_toast_inner(Some(key.into()), kind, msg.into());
    }

    fn show_toast_inner(&mut self, key: Option<String>, kind: ToastKind, message: String) {
        let is_long_err = kind == ToastKind::Error && (message.len() > 54 || message.contains('\n'));
        let dur_ms = match kind {
            ToastKind::Loading => 60_000,
            ToastKind::Error if is_long_err => 8500,
            ToastKind::Error => 5200,
            ToastKind::Warning => 3400,
            ToastKind::Success | ToastKind::Info => 2700,
        };
        let now = Instant::now();
        let compact_msg = message.replace(['\r', '\n'], " ");
        if let Some(ref k) = key {
            if let Some(existing) = self.toasts.iter_mut().rev().find(|t| t.key.as_deref() == Some(k.as_str())) {
                existing.kind = kind;
                existing.message = message;
                existing.compact_msg = compact_msg;
                existing.expires_at = now + Duration::from_millis(dur_ms);
                existing.layout_cache_w = 0.0;
                return;
            }
        }
        if key.is_none() {
            if let Some(last) = self.toasts.last_mut() {
                if last.key.is_none() && last.kind == kind && last.message == message {
                    last.expires_at = now + Duration::from_millis(dur_ms);
                    return;
                }
            }
        }
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(ToastState {
            id,
            key,
            message,
            compact_msg,
            kind,
            created_at: now,
            expires_at: now + Duration::from_millis(dur_ms),
            rect: Default::default(),
            hovered: false,
            anim_y: -1.0,
            target_y: -1.0,
            layout_cache_w: 0.0,
            cached_text_w: 0.0,
            cached_longest_w: 0.0,
            cached_lines: Vec::new(),
            cached_long_err: false,
        });
        if self.toasts.len() > 4 {
            let overflow = self.toasts.len() - 4;
            self.toasts.drain(..overflow);
        }
    }

    fn relayout(&mut self, win: &Window) {
        let (w_dip, h_dip) = win.client_size_dip();
        self.layout = self.layout_engine.compute(
            w_dip,
            h_dip,
            self.sidebar_w,
            self.dual_pane,
            self.split_vertical,
            self.split_ratio,
            self.preview_open,
            self.settings.show_status_bar,
        );
    }

    fn remember_last_location(&mut self, loc: &str) {
        if self.settings.last_location != loc {
            self.settings.last_location = loc.to_string();
            self.settings.save();
        }
    }

    fn pane_history_token(&self, pane_idx: usize) -> PathBuf {
        let pane = &self.panes[pane_idx];
        if pane.is_home_view {
            PathBuf::from("velum://home")
        } else if pane.is_recycle_view {
            PathBuf::from("velum://recycle")
        } else if pane.is_cloud_view {
            PathBuf::from("velum://cloud")
        } else if pane.is_network_view {
            PathBuf::from("velum://network")
        } else if let Some(ref loc) = pane.ftp {
            PathBuf::from(loc.display_url())
        } else if let Some(ref arc) = pane.archive {
            arc.encode_history()
        } else {
            pane.dir.clone()
        }
    }

    fn push_pane_history(&mut self, pane_idx: usize, old_token: PathBuf) {
        const MAX_HISTORY: usize = 64;
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                if tab.back.len() >= MAX_HISTORY {
                    let excess = tab.back.len() + 1 - MAX_HISTORY;
                    tab.back.drain(0..excess);
                }
                tab.back.push(old_token);
                tab.forward.clear();
            }
        } else {
            let back = &mut self.panes[pane_idx].back;
            if back.len() >= MAX_HISTORY {
                let excess = back.len() + 1 - MAX_HISTORY;
                back.drain(0..excess);
            }
            back.push(old_token);
            self.panes[pane_idx].forward.clear();
        }
    }

    fn navigate_to_history_token(&mut self, pane_idx: usize, token: PathBuf) {
        if token == std::path::Path::new("velum://home") {
            self.load_home_view(pane_idx, false);
        } else if token == std::path::Path::new("velum://recycle") {
            self.load_recycle_bin_view(pane_idx, false);
        } else if token == std::path::Path::new("velum://cloud") {
            self.load_cloud_view(pane_idx, false);
        } else if token == std::path::Path::new("velum://network") {
            self.load_network_view(pane_idx, None);
        } else if let Some(loc) = parse_ftp_url(&token.to_string_lossy()) {
            self.navigate_ftp(pane_idx, loc, false);
        } else if let Some(arc) = crate::fs::archive::ArchiveLocation::parse_history(&token) {
            self.navigate_archive(pane_idx, arc, false);
        } else {
            self.navigate_to(pane_idx, token, false);
        }
    }

    pub(crate) fn navigate_archive(
        &mut self,
        pane_idx: usize,
        loc: crate::fs::archive::ArchiveLocation,
        push_history: bool,
    ) {
        self.fs.bump_thumb_generation();
        self.close_batch_rename();
        if !loc.archive_path.is_file() {
            self.show_toast_kind(ToastKind::Error, "Archive file not found");
            return;
        }
        let was_same = self.panes[pane_idx].archive.as_ref() == Some(&loc);
        let old_tok = self.pane_history_token(pane_idx);
        if push_history && !was_same {
            self.push_pane_history(pane_idx, old_tok);
        }
        self.panes[pane_idx].search_query.clear();
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.dir = loc.archive_path.clone();
                tab.title = loc.title();
                tab.archive = Some(loc.clone());
                tab.ftp = None;
                tab.active_tag_view = None;
                tab.is_home_view = false;
                tab.is_recycle_view = false;
                tab.is_network_view = false;
                tab.is_cloud_view = false;
            }
        }
        let cached_tree = self.panes[pane_idx]
            .archive_tree
            .as_ref()
            .filter(|(p, _)| *p == loc.archive_path)
            .map(|(_, t)| t.clone());
        {
            let pane = &mut self.panes[pane_idx];
            pane.dir = loc.archive_path.clone();
            pane.archive = Some(loc.clone());
            pane.ftp = None;
            pane.active_tag_view = None;
            pane.is_home_view = false;
            pane.is_recycle_view = false;
            pane.home_selected = None;
            pane.is_network_view = false;
            pane.is_cloud_view = false;
            pane.network_container = None;
            pane.is_search_mode = false;
            pane.git = None;
            pane.git_mode = false;
            pane.git_changes_only = false;
            pane.git_tree_open = false;
            pane.scroll_y = 0.0;
            pane.target_scroll_y = 0.0;
            pane.selected.clear();
            pane.primary_selected = None;
            pane.anchor_idx = None;
        }
        if let Some(tree) = cached_tree {
            let entries = crate::fs::archive::entries_in_dir(&tree, &loc.archive_path, &loc.inner_path);
            let pane = &mut self.panes[pane_idx];
            pane.raw_entries = entries;
            pane.loading = false;
            self.apply_filter_and_sort(pane_idx);
        } else {
            let gen_id = self.fs.request_archive(pane_idx, loc.archive_path.clone());
            let pane = &mut self.panes[pane_idx];
            pane.archive_gen = gen_id;
            pane.scan_gen = gen_id;
            pane.archive_tree = None;
            pane.raw_entries.clear();
            pane.visible_entries.clear();
            pane.loading = true;
        }
        self.active_nav.clear();
    }

    pub(crate) fn start_ftp_upload(&mut self, pane_id: usize, loc: FtpLocation, local_files: Vec<PathBuf>) {
        if local_files.is_empty() {
            return;
        }
        let job_id = 0x8000_0000_u64 + self.ftp_job_gen;
        self.ftp_job_gen += 1;
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ftp_cancel_flags.insert(job_id, Arc::clone(&cancel));
        let n = local_files.len();
        self.transfer_history_job_id = job_id;
        self.transfer_speed_history.clear();
        self.transfer_peak_bps = 0.0;
        self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
            job_id,
            kind: crate::fs::transfer::TransferKind::Copy,
            label: format!("Uploading {n} item(s) to {}", loc.host),
            source_label: local_files.first().and_then(|p| p.parent()).map(dir_title).unwrap_or_default(),
            dest_label: loc.host.clone(),
            current_item: String::new(),
            completed_items: 0,
            total_items: n as u64,
            completed_bytes: 0,
            total_bytes: 0,
            bytes_per_sec: 0.0,
            eta_secs: None,
            paused: false,
        });
        let _ = self.ftp.tx.send(FtpCommand::Upload {
            job_id,
            pane_id,
            loc,
            local_files,
            cancel,
        });
    }

    pub(crate) fn start_ftp_download(
        &mut self,
        pane_id: usize,
        loc: FtpLocation,
        remote_items: Vec<(String, bool)>,
        dest_dir: PathBuf,
        open_first: bool,
    ) {
        if remote_items.is_empty() {
            return;
        }
        let job_id = 0x8000_0000_u64 + self.ftp_job_gen;
        self.ftp_job_gen += 1;
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ftp_cancel_flags.insert(job_id, Arc::clone(&cancel));
        let n = remote_items.len();
        self.transfer_history_job_id = job_id;
        self.transfer_speed_history.clear();
        self.transfer_peak_bps = 0.0;
        self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
            job_id,
            kind: crate::fs::transfer::TransferKind::Copy,
            label: format!("Downloading {n} item(s) from {}", loc.host),
            source_label: loc.host.clone(),
            dest_label: dir_title(&dest_dir),
            current_item: String::new(),
            completed_items: 0,
            total_items: n as u64,
            completed_bytes: 0,
            total_bytes: 0,
            bytes_per_sec: 0.0,
            eta_secs: None,
            paused: false,
        });
        let _ = self.ftp.tx.send(FtpCommand::DownloadItems {
            job_id,
            pane_id,
            loc,
            remote_items,
            dest_dir,
            open_first,
            cancel,
        });
    }

    fn navigate_to(&mut self, pane_idx: usize, dir: PathBuf, push_history: bool) {
        self.close_batch_rename();
        self.dir_exists_cache.borrow_mut().clear();
        let is_mtp = dir.to_string_lossy().starts_with("::");
        if !is_mtp && !dir.is_dir() {
            self.show_toast("Directory does not exist");
            return;
        }
        let was_home = self.panes[pane_idx].is_home_view;
        let was_recycle = self.panes[pane_idx].is_recycle_view;
        let was_cloud = self.panes[pane_idx].is_cloud_view;
        let was_network = self.panes[pane_idx].is_network_view;
        let was_virtual = was_home
            || was_recycle
            || was_network
            || was_cloud
            || self.panes[pane_idx].ftp.is_some()
            || self.panes[pane_idx].archive.is_some()
            || self.panes[pane_idx].active_tag_view.is_some();
        let old_dir = self.pane_history_token(pane_idx);
        if push_history && (was_virtual || old_dir != dir) {
            self.push_pane_history(pane_idx, old_dir);
        }
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.dir = dir.clone();
                tab.title = dir_title(&dir);
                tab.active_tag_view = None;
                tab.is_home_view = false;
                tab.is_recycle_view = false;
                tab.is_network_view = false;
                tab.is_cloud_view = false;
                tab.ftp = None;
                tab.archive = None;
            }
        }
        self.sync_sidebar_highlight(&dir);
        self.search_input.set_text("", false);
        self.panes[pane_idx].is_search_mode = false;
        self.panes[pane_idx].active_tag_view = None;
        self.panes[pane_idx].is_home_view = false;
        self.panes[pane_idx].is_recycle_view = false;
        self.panes[pane_idx].home_selected = None;
        self.panes[pane_idx].is_network_view = false;
        self.panes[pane_idx].is_cloud_view = false;
        self.panes[pane_idx].ftp = None;
        self.panes[pane_idx].archive = None;
        self.panes[pane_idx].archive_tree = None;
        self.panes[pane_idx].network_container = None;
        if self.panes[pane_idx].git_changes_only || self.panes[pane_idx].git_tree_open {
            let still_in_repo = self.panes[pane_idx]
                .git
                .as_ref()
                .is_some_and(|g| dir.starts_with(&g.root));
            if !still_in_repo {
                self.panes[pane_idx].git_changes_only = false;
                self.panes[pane_idx].git_tree_open = false;
            }
        }
        if was_virtual {
            self.apply_dir_sort_defaults(pane_idx, &dir, true);
        }
        if pane_idx == 0 {
            let s = dir.to_string_lossy().to_string();
            self.remember_last_location(&s);
        }
        self.load_pane_dir(pane_idx, dir, true);
    }

    fn load_home_view(&mut self, pane_idx: usize, push_history: bool) {
        self.fs.bump_thumb_generation();
        let was_home = self.panes[pane_idx].is_home_view;
        let old_dir = self.pane_history_token(pane_idx);
        if push_history && !was_home {
            self.push_pane_history(pane_idx, old_dir);
        }
        let gen_id = self.fs.request_home(pane_idx, self.places.clone());
        let drives_snapshot = self.places.drives.clone();
        let home_dir = self.places.home.clone();
        let pane = &mut self.panes[pane_idx];
        pane.clear_view_flags();
        pane.dir = home_dir.clone();
        pane.is_home_view = true;
        pane.home_drives = drives_snapshot;
        pane.group_by = GroupBy::None;
        pane.collapsed_groups.clear();
        pane.date_groups.clear();
        pane.scan_gen = gen_id;
        pane.search_query.clear();
        pane.loading = true;
        pane.scroll_y = 0.0;
        pane.target_scroll_y = 0.0;
        pane.raw_entries.clear();
        pane.visible_entries.clear();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.git = None;
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        self.active_nav = "home".into();
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.clear_view_flags();
                tab.dir = home_dir;
                tab.is_home_view = true;
                tab.title = "Home".into();
            }
            self.remember_last_location("home");
        }
    }

    fn load_recycle_bin_view(&mut self, pane_idx: usize, push_history: bool) {
        self.fs.bump_thumb_generation();
        let was_recycle = self.panes[pane_idx].is_recycle_view;
        let old_dir = self.pane_history_token(pane_idx);
        if push_history && !was_recycle {
            self.push_pane_history(pane_idx, old_dir);
        }
        let gen_id = self.fs.request_recycle_bin(pane_idx);
        let pane = &mut self.panes[pane_idx];
        pane.clear_view_flags();
        pane.is_recycle_view = true;
        pane.group_by = GroupBy::None;
        pane.collapsed_groups.clear();
        pane.date_groups.clear();
        pane.scan_gen = gen_id;
        pane.search_query.clear();
        pane.loading = true;
        pane.scroll_y = 0.0;
        pane.target_scroll_y = 0.0;
        pane.raw_entries.clear();
        pane.visible_entries.clear();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.git = None;
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        self.active_nav = "trash".into();
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.clear_view_flags();
                tab.is_recycle_view = true;
                tab.title = "Recycle Bin".into();
            }
            self.remember_last_location("recycle");
        }
    }

    fn load_network_view(&mut self, pane_idx: usize, container: Option<String>) {
        self.fs.bump_thumb_generation();
        let gen_id = self.fs.request_network(pane_idx, container.clone());
        let pane = &mut self.panes[pane_idx];
        pane.clear_view_flags();
        pane.is_network_view = true;
        pane.network_container = container.clone();
        pane.group_by = GroupBy::None;
        pane.collapsed_groups.clear();
        pane.date_groups.clear();
        pane.scan_gen = gen_id;
        pane.search_query.clear();
        pane.loading = true;
        pane.scroll_y = 0.0;
        pane.target_scroll_y = 0.0;
        pane.raw_entries.clear();
        pane.visible_entries.clear();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.git = None;
        if pane_idx == self.active_pane_idx {
            self.search_input.set_text("", false);
        }
        self.active_nav = "network".into();
        if pane_idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.clear_view_flags();
                tab.is_network_view = true;
                tab.network_container = container.clone();
                tab.title = container
                    .as_deref()
                    .map(|c| c.trim_start_matches('\\').to_string())
                    .unwrap_or_else(|| "Network".into());
            }
            if container.is_none() {
                self.remember_last_location("network");
            }
        }
    }

    fn is_downloads_dir(&self, dir: &Path) -> bool {
        dir.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(
                self.places
                    .downloads
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/']),
            )
    }

    fn apply_dir_sort_defaults(&mut self, pane_idx: usize, dir: &Path, force: bool) {
        let now_dl = self.is_downloads_dir(dir);
        let same_dir = self.panes[pane_idx]
            .dir
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(dir.to_string_lossy().trim_end_matches(['\\', '/']));
        if !force && same_dir {
            return;
        }
        let saved_pref = self.settings.get_folder_view(dir).cloned();
        let default_view = preset_to_view_mode(self.settings.default_view_mode);
        let default_sort_by = preset_to_sort_by(self.settings.default_sort_by);
        let default_sort_asc = self.settings.default_sort_asc;
        let pane = &mut self.panes[pane_idx];
        if let Some(pref) = saved_pref {
            pane.view_mode = pref.view_mode;
            pane.sort_by = pref.sort_by;
            pane.sort_asc = pref.sort_asc;
            pane.group_by = pref.group_by;
            pane.collapsed_groups.clear();
            if pref.group_by != GroupBy::Date {
                pane.date_groups.clear();
            }
        } else if now_dl {
            pane.view_mode = default_view;
            pane.sort_by = SortBy::Modified;
            pane.sort_asc = false;
            pane.group_by = GroupBy::Date;
            pane.collapsed_groups.clear();
        } else {
            pane.view_mode = default_view;
            pane.sort_by = default_sort_by;
            pane.sort_asc = default_sort_asc;
            pane.group_by = GroupBy::None;
            pane.collapsed_groups.clear();
            pane.date_groups.clear();
        }
    }

    fn seed_pane_dir_sync(&mut self, pane_idx: usize, dir: &Path) {
        self.apply_dir_sort_defaults(pane_idx, dir, false);
        let entries = crate::fs::scan_directory_with_tags(
            dir,
            self.show_hidden,
            self.settings.show_system_files,
            &self.fs.tags,
        );
        self.panes[pane_idx].dir = dir.to_path_buf();
        self.panes[pane_idx].raw_entries = entries;
        self.panes[pane_idx].loading = false;
        let select_target = self.pending_select_paths[pane_idx.min(1)].clone();
        self.apply_filter_and_sort(pane_idx);
        if let Some(target) = select_target {
            let target_s = target.to_string_lossy().to_ascii_lowercase();
            if let Some(idx) = self.panes[pane_idx]
                .visible_entries
                .iter()
                .position(|e| e.path.to_string_lossy().to_ascii_lowercase() == target_s)
            {
                self.select_index(pane_idx, idx, Modifiers::default());
            }
        }
        if self.panes[pane_idx].view_mode == ViewMode::Columns {
            self.rebuild_miller_columns(pane_idx);
        }
    }

    fn load_pane_dir(&mut self, pane_idx: usize, dir: PathBuf, reset_scroll: bool) {
        self.fs.bump_thumb_generation();
        self.apply_dir_sort_defaults(pane_idx, &dir, false);
        let gen_id = self.fs.request_dir(
            pane_idx,
            dir.clone(),
            self.show_hidden,
            self.settings.show_system_files,
        );
        let pane = &mut self.panes[pane_idx];
        pane.dir = dir.clone();
        pane.scan_gen = gen_id;
        pane.loading = reset_scroll || pane.raw_entries.is_empty();
        if reset_scroll {
            pane.scroll_y = 0.0;
            pane.target_scroll_y = 0.0;
            pane.raw_entries.clear();
            pane.visible_entries.clear();
            pane.selected.clear();
            pane.selected_bytes = 0;
            pane.has_any_tags = false;
            pane.has_any_cloud_state = false;
            pane.primary_selected = None;
            pane.anchor_idx = None;
        }
        if pane.view_mode == ViewMode::Columns {
            self.rebuild_miller_columns(pane_idx);
        }
    }

    fn rebuild_miller_columns(&mut self, pane_idx: usize) {
        let dir = self.panes[pane_idx].dir.clone();
        let show_hidden = self.show_hidden;
        let show_sys = self.settings.show_system_files;
        let folders_first = self.settings.folders_first;
        let natural_sort = self.settings.natural_sort;
        let tags = &self.fs.tags;
        let mut chain: Vec<PathBuf> = Vec::new();
        let mut cur = Some(dir.as_path());
        while let Some(d) = cur {
            chain.push(d.to_path_buf());
            if chain.len() >= 5 {
                break;
            }
            cur = d.parent();
        }
        chain.reverse();

        let mut cols = Vec::new();
        let prev_scrolls: HashMap<PathBuf, (f32, f32)> = self.panes[pane_idx]
            .miller_cols
            .iter()
            .map(|c| (c.dir.clone(), (c.scroll_y, c.target_scroll_y)))
            .collect();
        let pane_sort_by = self.panes[pane_idx].sort_by;
        let pane_sort_asc = self.panes[pane_idx].sort_asc;
        let pane_group_by = self.panes[pane_idx].group_by;
        for (i, cdir) in chain.iter().enumerate() {
            let mut entries = scan_directory_with_tags(cdir, show_hidden, show_sys, tags);
            if i + 1 == chain.len() {
                sort_entries_configured(
                    &mut entries,
                    pane_sort_by,
                    pane_sort_asc,
                    pane_group_by,
                    folders_first,
                    natural_sort,
                    &self.folder_sizes,
                );
            } else {
                sort_entries_configured(
                    &mut entries,
                    SortBy::Name,
                    true,
                    GroupBy::None,
                    folders_first,
                    natural_sort,
                    &self.folder_sizes,
                );
            }
            let next_target = chain.get(i + 1);
            let selected = next_target.and_then(|nt| entries.iter().position(|e| &e.path == nt));
            let (sy, tsy) = prev_scrolls.get(cdir).copied().unwrap_or((0.0, 0.0));
            cols.push(MillerColumn {
                dir: cdir.clone(),
                entries,
                selected,
                scroll_y: sy,
                target_scroll_y: tsy,
                max_scroll: 0.0,
            });
        }
        let col_count = cols.len();
        let pane = &mut self.panes[pane_idx];
        pane.miller_cols = cols;
        pane.miller_active_col = col_count.saturating_sub(1);
        let pane_w = if pane_idx == 0 {
            self.layout.pane_primary.w
        } else {
            self.layout.pane_secondary.map(|r| r.w).unwrap_or(self.layout.pane_primary.w)
        };
        let total_w = col_count as f32 * theme::MILLER_COL_WIDTH;
        pane.miller_target_scroll_x = (total_w - pane_w).max(0.0);
    }

    fn sync_sidebar_highlight(&mut self, dir: &Path) {
        for (_, items) in &self.sidebar_groups {
            for item in items {
                if let SidebarTarget::Path(ref p) = item.target {
                    if p == dir {
                        self.active_nav = item.id.clone();
                        return;
                    }
                }
            }
        }
        self.active_nav.clear();
    }

    fn apply_filter_and_sort(&mut self, pane_idx: usize) {
        self.apply_filter_and_sort_with_scroll(pane_idx, false);
    }

    fn apply_filter_and_sort_with_scroll(&mut self, pane_idx: usize, preserve_scroll: bool) {
        let query_str = if pane_idx == self.active_pane_idx {
            self.panes[pane_idx].search_query = self.search_input.text.clone();
            self.search_input.text.trim().to_string()
        } else {
            self.panes[pane_idx].search_query.trim().to_string()
        };
        let folders_first = self.settings.folders_first;
        let natural_sort = self.settings.natural_sort;
        let fsizes_snap = if self.panes[pane_idx].sort_by == SortBy::Size {
            self.folder_sizes.clone()
        } else {
            HashMap::new()
        };
        let pane = &mut self.panes[pane_idx];
        if !preserve_scroll {
            pane.scroll_y = 0.0;
            pane.target_scroll_y = 0.0;
        }
        pane.anchor_idx = None;
        if query_str.is_empty() {
            pane.is_search_mode = false;
            pane.loading = false;
            pane.search_gen = pane.search_gen.wrapping_add(1);
            self.fs.cancel_search();
            if pane.git_mode && pane.git_changes_only {
                if let Some(ref g) = pane.git {
                    let now = now_unix_secs();
                    pane.visible_entries = g
                        .changed_entries
                        .iter()
                        .map(|(full_path, state, _, _)| build_changed_git_entry(&g.root, full_path, *state, now))
                        .collect();
                } else {
                    pane.visible_entries = pane.raw_entries.clone();
                }
            } else {
                pane.visible_entries = pane.raw_entries.clone();
            }
            sort_entries_configured(
                &mut pane.visible_entries,
                pane.sort_by,
                pane.sort_asc,
                pane.group_by,
                folders_first,
                natural_sort,
                &fsizes_snap,
            );
            pane.date_groups = if pane.group_by == GroupBy::Date {
                compute_date_groups(&pane.visible_entries)
            } else {
                Vec::new()
            };
            if pane.view_mode == ViewMode::Columns {
                if let Some(last_col) = pane.miller_cols.last_mut() {
                    if last_col.dir == pane.dir {
                        sort_entries_configured(
                            &mut last_col.entries,
                            pane.sort_by,
                            pane.sort_asc,
                            pane.group_by,
                            folders_first,
                            natural_sort,
                            &fsizes_snap,
                        );
                    }
                }
            }
        } else {
            pane.date_groups.clear();
            let parsed = parse_query_with_opts(&query_str, pane.search_regex_mode);
            let now = now_unix_secs();
            let text_tokens = tokenize_text(&parsed.text);
            let mut filtered: Vec<FileEntry> = pane
                .raw_entries
                .iter()
                .filter(|e| {
                    if !matches_filters(&e.name, &e.ext, e.is_dir, e.size, e.modified_unix, e.tag, &parsed, now) {
                        return false;
                    }
                    if let Some(ref re) = parsed.regex_pat {
                        return re.is_match(&e.name);
                    }
                    if !text_tokens.is_empty() && !matches_name_tokens(&e.name.to_ascii_lowercase(), &text_tokens) {
                        return false;
                    }
                    true
                })
                .cloned()
                .collect();
            sort_entries_configured(
                &mut filtered,
                pane.sort_by,
                pane.sort_asc,
                GroupBy::None,
                folders_first,
                natural_sort,
                &fsizes_snap,
            );
            pane.visible_entries = filtered;

            let is_archive_view = pane.archive.is_some();
            if is_archive_view {
                if let (Some(arc), Some((_, tree))) = (&pane.archive, &pane.archive_tree) {
                    let hits = crate::fs::archive::search_entries_in_tree(
                        tree,
                        &arc.archive_path,
                        &arc.inner_path,
                        &query_str,
                    );
                    pane.visible_entries = hits;
                }
                pane.is_search_mode = false;
                pane.loading = false;
            } else {
                let can_recurse = !pane.is_recycle_view
                    && !pane.is_cloud_view
                    && !pane.is_network_view
                    && pane.ftp.is_none()
                    && pane.active_tag_view.is_none()
                    && !pane.dir.to_string_lossy().starts_with("::");
                if can_recurse && (parsed.has_filters() || query_str.len() >= 2 || pane.search_regex_mode) {
                    pane.is_search_mode = true;
                    let rx_mode = pane.search_regex_mode;
                    let sg = if pane.is_home_view {
                        pane.visible_entries.clear();
                        pane.loading = true;
                        let roots: Vec<PathBuf> = self.places.drives.iter().map(|d| d.path.clone()).collect();
                        self.fs.request_search_roots(pane_idx, roots, query_str, rx_mode)
                    } else {
                        pane.loading = true;
                        self.fs.request_search(pane_idx, pane.dir.clone(), query_str, rx_mode)
                    };
                    self.panes[pane_idx].search_gen = sg;
                } else {
                    pane.is_search_mode = false;
                    pane.loading = false;
                    pane.search_gen = pane.search_gen.wrapping_add(1);
                    self.fs.cancel_search();
                }
            }
        }

        if self.dual_pane && self.panes.iter().any(|p| p.compare_active) {
            self.recompute_pane_comparison();
        }
        let (is_archive_pane, skip_bg_probes): (bool, bool) = {
            self.panes[pane_idx].refresh_entry_flags();
            self.panes[pane_idx].refresh_selected_bytes(&self.folder_sizes);
            let pane = &self.panes[pane_idx];
            (
                pane.archive.is_some(),
                pane.is_search_mode && pane.loading,
            )
        };
        if !skip_bg_probes {
            self.prequeue_pane_viewport_icons(pane_idx);

            if !is_archive_pane && self.show_file_sizes && self.show_folder_sizes {
                let (first_vis, _, _) = self.pane_viewport_window(pane_idx);
                let entries = &self.panes[pane_idx].visible_entries;
                let mut pending: Vec<PathBuf> = entries
                    .iter()
                    .skip(first_vis)
                    .chain(entries.iter().take(first_vis))
                    .filter(|e| {
                        e.is_dir
                            && !e.is_reparse
                            && e.cloud_state != crate::fs::CloudSyncState::OnlineOnly
                            && !self.folder_sizes.contains_key(&e.path)
                    })
                    .take(80)
                    .map(|e| e.path.clone())
                    .collect();
                for p in &pending {
                    self.requested_fsizes.insert(p.clone());
                }
                if !pending.is_empty() {
                    self.fs.request_folder_sizes(std::mem::take(&mut pending));
                }
            }
        }
    }

    fn refresh_active_pane(&mut self) {
        let idx = self.active_pane_idx;
        if let Some(loc) = self.panes[idx].ftp.clone() {
            self.navigate_ftp(idx, loc, false);
        } else if let Some(loc) = self.panes[idx].archive.clone() {
            self.panes[idx].archive_tree = None;
            self.navigate_archive(idx, loc, false);
        } else if self.panes[idx].is_home_view {
            self.load_home_view(idx, false);
        } else if self.panes[idx].is_recycle_view {
            self.load_recycle_bin_view(idx, false);
        } else if self.panes[idx].is_cloud_view {
            self.load_cloud_view(idx, false);
        } else if self.panes[idx].is_network_view {
            let cont = self.panes[idx].network_container.clone();
            self.load_network_view(idx, cont);
        } else if let Some(tag) = self.panes[idx].active_tag_view {
            self.load_tag_view(tag);
        } else {
            let dir = self.panes[idx].dir.clone();
            self.dir_non_empty.retain(|p, _| p.parent() != Some(dir.as_path()));
            self.probed_dirs.retain(|p| p.parent() != Some(dir.as_path()));
            self.invalidate_folder_size_tree(&dir);
            self.load_pane_dir(idx, dir, false);
        }
    }

    fn load_tag_view(&mut self, tag: FileTag) {
        self.fs.bump_thumb_generation();
        let paths = self.fs.tags.tagged_paths(tag);
        let mut entries = Vec::new();
        let now = now_unix_secs();
        for p in paths {
            if let Ok(meta) = std::fs::metadata(&p) {
                let is_dir = meta.is_dir();
                let size = if is_dir { 0 } else { meta.len() };
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                let ext = p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                let kind = if is_dir { crate::fs::FileKind::Folder } else { crate::fs::classify_extension(&name) };
                let cloud_state = crate::fs::file_cloud_state(&p);
                entries.push(FileEntry {
                    display_rel: p.to_string_lossy().to_string(),
                    name,
                    path: p,
                    is_dir,
                    is_hidden: false,
                    is_reparse: false,
                    size,
                    modified_unix: now,
                    modified_label: "Tagged".into(),
                    size_label: if is_dir { String::new() } else { crate::fs::format_size(size) },
                    kind,
                    ext,
                    tag: Some(tag),
                    cloud_state,
                });
            }
        }
        let idx = self.active_pane_idx;
        let pane = &mut self.panes[idx];
        pane.clear_view_flags();
        pane.active_tag_view = Some(tag);
        pane.scan_gen = pane.scan_gen.wrapping_add(1);
        pane.search_query.clear();
        pane.raw_entries = entries;
        pane.loading = false;
        pane.selected.clear();
        pane.primary_selected = None;
        self.search_input.set_text("", false);
        self.apply_filter_and_sort(idx);
        if idx == 0 {
            if let Some(tab) = self.active_tab_mut() {
                tab.clear_view_flags();
                tab.title = format!("Tag: {}", tag.name());
                tab.active_tag_view = Some(tag);
            }
        }
    }

    fn trigger_preview_for_selection(&mut self) {
        if !self.preview_open {
            return;
        }
        let Some(sel) = self.active_pane().primary_selected.clone() else {
            self.preview.gen_id = self.preview.gen_id.wrapping_add(1);
            self.preview.path = None;
            self.preview.data = None;
            self.preview.git_diff = None;
            return;
        };
        if self.preview.path.as_ref() == Some(&sel) && self.preview.data.is_some() {
            if self.preview.git_diff.as_ref().map(|(p, _, _)| p) != Some(&sel) {
                self.request_diff_for_preview(&sel);
            }
            return;
        }
        let entry = self
            .active_pane()
            .visible_entries
            .iter()
            .find(|e| e.path == sel)
            .cloned();
        if let Some(e) = entry {
            if self.preview.path.as_ref() != Some(&e.path) {
                platform::audio_preview_stop();
                self.preview.audio_playing = false;
                self.preview.audio_pos_ms = 0;
                self.preview.audio_total_ms = 0;
                self.preview.svg_bitmap = None;
                self.preview.gif_frames.clear();
                self.preview.gif_frame_idx = 0;
                self.preview.font_bitmap = None;
                self.preview.hex_mode = false;
                self.preview.show_blame = false;
                self.preview.blame_lines.clear();
                self.preview.pdf_pages.clear();
                self.preview.pdf_requested.clear();
                self.preview.pdf_scroll_y = 0.0;
                self.preview.pdf_target_scroll_y = 0.0;
                self.preview.pdf_max_scroll = 0.0;
                self.preview.diff_scroll_y = 0.0;
                self.preview.diff_target_scroll_y = 0.0;
                self.preview.diff_max_scroll = 0.0;
                self.preview.git_diff = None;
                self.preview.diff_search = DiffSearchState::default();
            }
            self.preview.path = Some(e.path.clone());
            self.preview.data = None;
            if let Some(loc) = self.active_pane().archive.clone() {
                if e.is_dir {
                    let sub_items = self
                        .active_pane()
                        .archive_tree
                        .as_ref()
                        .map(|(_, tree)| {
                            crate::fs::archive::entries_in_dir(tree, &loc.archive_path, &e.display_rel)
                        })
                        .unwrap_or_default();
                    let folder_count = sub_items.iter().filter(|x| x.is_dir).count();
                    let file_count = sub_items.len() - folder_count;
                    let direct_bytes: u64 = sub_items.iter().filter(|x| !x.is_dir).map(|x| x.size).sum();
                    self.preview.gen_id = self.preview.gen_id.wrapping_add(1);
                    self.preview.data = Some(crate::fs::QuickPreviewData::Folder {
                        path: e.path,
                        item_count: sub_items.len(),
                        folder_count,
                        file_count,
                        direct_bytes,
                    });
                } else {
                    let dest = crate::fs::archive::archive_temp_dir(&loc.archive_path).join("preview");
                    let gen_id = self.fs.request_archive_preview(
                        loc.archive_path,
                        e.display_rel,
                        dest,
                        e.path,
                        e.kind,
                    );
                    self.preview.gen_id = gen_id;
                }
                return;
            }
            if e.cloud_state == crate::fs::CloudSyncState::OnlineOnly {
                self.preview.gen_id = self.preview.gen_id.wrapping_add(1);
                self.preview.data = Some(crate::fs::QuickPreviewData::CloudOnlineOnly {
                    path: e.path.clone(),
                    size_bytes: e.size,
                    kind: e.kind,
                });
                return;
            }
            let gen_id = self.fs.request_preview(e.path.clone(), e.is_dir, e.kind);
            self.preview.gen_id = gen_id;
            self.request_diff_for_preview(&e.path);
            if e.is_dir
                && !e.is_reparse
                && e.cloud_state != crate::fs::CloudSyncState::OnlineOnly
                && self.show_file_sizes
                && self.show_folder_sizes
                && !self.folder_sizes.contains_key(&e.path)
                && self.requested_fsizes.insert(e.path.clone())
            {
                self.fs.request_folder_sizes_append(vec![e.path]);
            }
        }
    }

    fn request_diff_for_preview(&self, path: &Path) {
        if let Some(ref g) = self.active_pane().git {
            if g.statuses.contains_key(path) {
                let staged = g.staged_paths.contains(path) && !g.unstaged_paths.contains(path);
                let _ = self.git.tx.send(GitCommand::LoadDiff {
                    gen_id: self.preview.gen_id,
                    repo_root: g.root.clone(),
                    path: path.to_path_buf(),
                    staged,
                });
            }
        }
    }

    fn request_git_history(&mut self, pane_idx: usize) {
        let Some(root) = self.panes[pane_idx].git.as_ref().map(|g| g.root.clone()) else {
            return;
        };
        let pane = &mut self.panes[pane_idx];
        if pane.git_tree.repo_root.as_ref() != Some(&root) {
            let keep_split = pane.git_tree.diff_split;
            let same_working = pane.git_tree.working_diffs_repo.as_ref() == Some(&root);
            let keep_wd = if same_working {
                Some((
                    pane.git_tree.working_diffs_gen,
                    pane.git_tree.working_diffs_loading,
                    pane.git_tree.working_diffs_repo.clone(),
                    std::mem::take(&mut pane.git_tree.working_diffs),
                    std::mem::take(&mut pane.git_tree.working_collapsed),
                    pane.git_tree.working_scroll_y,
                    pane.git_tree.working_target_scroll_y,
                    pane.git_tree.working_max_scroll,
                ))
            } else {
                None
            };
            pane.git_tree = crate::app::state::GitTreeState::default();
            pane.git_tree.repo_root = Some(root.clone());
            pane.git_tree.diff_split = keep_split;
            if let Some((wd_gen, loading, repo, diffs, col, sy, tsy, msy)) = keep_wd {
                pane.git_tree.working_diffs_gen = wd_gen;
                pane.git_tree.working_diffs_loading = loading;
                pane.git_tree.working_diffs_repo = repo;
                pane.git_tree.working_diffs = diffs;
                pane.git_tree.working_collapsed = col;
                pane.git_tree.working_scroll_y = sy;
                pane.git_tree.working_target_scroll_y = tsy;
                pane.git_tree.working_max_scroll = msy;
            }
        }
        pane.git_tree.history_gen = pane.git_tree.history_gen.wrapping_add(1);
        pane.git_tree.loading_history = true;
        let gen_id = pane.git_tree.history_gen;
        let _ = self.git.tx.send(GitCommand::LoadHistory {
            gen_id,
            repo_root: root,
            limit: 1000,
        });
    }

    fn request_commit_detail(&mut self, pane_idx: usize, sha: String) {
        let Some(root) = self.panes[pane_idx].git.as_ref().map(|g| g.root.clone()) else {
            return;
        };
        let pane = &mut self.panes[pane_idx];
        pane.git_tree.selected_sha = Some(sha.clone());
        pane.git_tree.diff_scroll_y = 0.0;
        pane.git_tree.diff_target_scroll_y = 0.0;
        pane.git_tree.diff_max_scroll = 0.0;
        pane.git_tree.collapsed_files.clear();
        if pane.git_tree.details_cache.contains_key(&sha) {
            pane.git_tree.loading_detail = false;
            return;
        }
        pane.git_tree.detail_gen = pane.git_tree.detail_gen.wrapping_add(1);
        pane.git_tree.loading_detail = true;
        let gen_id = pane.git_tree.detail_gen;
        let _ = self.git.tx.send(GitCommand::LoadCommitDetail {
            gen_id,
            repo_root: root,
            sha,
        });
    }

    fn request_working_diffs(&mut self, pane_idx: usize) {
        let Some((root, entries)) = self.panes[pane_idx]
            .git
            .as_ref()
            .map(|g| (g.root.clone(), g.changed_entries.clone()))
        else {
            return;
        };
        let pane = &mut self.panes[pane_idx];
        pane.git_tree.working_diffs_gen = pane.git_tree.working_diffs_gen.wrapping_add(1);
        pane.git_tree.working_diffs_loading = true;
        if pane.git_tree.working_diffs_repo.as_ref() != Some(&root) {
            pane.git_tree.working_diffs = Arc::new(Vec::new());
            pane.git_tree.working_collapsed.clear();
            pane.git_tree.working_scroll_y = 0.0;
            pane.git_tree.working_target_scroll_y = 0.0;
            pane.git_tree.working_diffs_repo = Some(root.clone());
        }
        let gen_id = pane.git_tree.working_diffs_gen;
        let _ = self.git.tx.send(GitCommand::LoadWorkingTreeDiff {
            gen_id,
            repo_root: root,
            entries,
        });
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        let pane = self.active_pane();
        let mut out: Vec<PathBuf> = pane
            .visible_entries
            .iter()
            .filter(|e| pane.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();
        if out.is_empty() {
            if let Some(ref p) = pane.primary_selected {
                out.push(p.clone());
            }
        }
        out
    }

    fn select_index(&mut self, pane_idx: usize, idx: usize, mods: Modifiers) {
        let len = self.panes[pane_idx].visible_entries.len();
        if idx >= len {
            return;
        }
        let path = self.panes[pane_idx].visible_entries[idx].path.clone();
        let pane = &mut self.panes[pane_idx];
        if mods.shift {
            let anchor = pane.anchor_idx.filter(|&a| a < len).unwrap_or(idx);
            let (lo, hi) = if anchor <= idx { (anchor, idx) } else { (idx, anchor) };
            if !mods.ctrl {
                pane.selected.clear();
            }
            for i in lo..=hi {
                pane.selected.insert(pane.visible_entries[i].path.clone());
            }
            pane.primary_selected = Some(path);
        } else if mods.ctrl {
            if pane.selected.contains(&path) {
                pane.selected.remove(&path);
            } else {
                pane.selected.insert(path.clone());
            }
            pane.primary_selected = Some(path);
            pane.anchor_idx = Some(idx);
        } else {
            pane.selected.clear();
            pane.selected.insert(path.clone());
            pane.primary_selected = Some(path);
            pane.anchor_idx = Some(idx);
        }
        let fsizes_ref = &self.folder_sizes;
        self.panes[pane_idx].refresh_selected_bytes(fsizes_ref);
        self.ensure_index_visible(pane_idx, idx);
        self.trigger_preview_for_selection();
    }

    fn grid_col_count_for(&self, pane_idx: usize) -> usize {
        let rect = if pane_idx == 0 {
            self.layout.pane_primary
        } else {
            self.layout.pane_secondary.unwrap_or(self.layout.pane_primary)
        };
        let sc = self.settings.icon_size.scale();
        let (min_w, gap) = match self.panes[pane_idx].view_mode {
            ViewMode::ExtraLargeIcons => (168.0 * sc.max(0.95), 14.0),
            ViewMode::LargeIcons => (142.0 * sc.max(0.94), 12.0),
            ViewMode::SmallIcons => (190.0, 6.0),
            ViewMode::Tiles => (240.0 * sc.max(0.95), 10.0),
            _ => (126.0 * sc.max(0.94), 12.0),
        };
        let pad = 18.0;
        let usable_w = (rect.w - pad * 2.0 - 8.0).max(min_w);
        ((usable_w + gap) / (min_w + gap)).floor().max(1.0) as usize
    }

    fn ensure_index_visible(&mut self, pane_idx: usize, idx: usize) {
        let rect = if pane_idx == 0 {
            self.layout.pane_primary
        } else {
            self.layout.pane_secondary.unwrap_or(self.layout.pane_primary)
        };
        let sc = self.settings.icon_size.scale();
        let list_row_h = self.settings.row_density.list_row_height();
        let cols = self.grid_col_count_for(pane_idx);
        let pane = &mut self.panes[pane_idx];
        if pane.is_home_view
            || pane.is_cloud_view
            || (pane.is_network_view && pane.network_container.is_none())
        {
            return;
        }
        if pane.view_mode == ViewMode::Columns {
            if let Some(col) = pane.miller_cols.last_mut() {
                let row_h = theme::MILLER_ROW_HEIGHT;
                let top = 4.0 + idx as f32 * row_h;
                let bot = top + row_h;
                if top < col.target_scroll_y {
                    col.target_scroll_y = top;
                } else if bot > col.target_scroll_y + rect.h - 14.0 {
                    col.target_scroll_y = (bot - rect.h + 14.0).max(0.0);
                }
            }
            return;
        }
        if matches!(pane.view_mode, ViewMode::List | ViewMode::Details | ViewMode::Content) {
            let is_content = pane.view_mode == ViewMode::Content;
            let row_h = if is_content { 54.0 } else { list_row_h };
            let header_h = if is_content { 0.0 } else { theme::LIST_HEADER_HEIGHT };
            let body_h = (rect.h - header_h).max(row_h);
            let (row_top, row_bot) = if pane.group_by == GroupBy::Date && !pane.is_search_mode {
                let mut y = 6.0f32;
                let mut found = None;
                for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
                    if gi > 0 {
                        y += 6.0;
                    }
                    y += 28.0;
                    let collapsed = pane.collapsed_groups.contains(&g);
                    if idx >= start && idx < end {
                        if !collapsed {
                            let off = (idx - start) as f32 * row_h;
                            found = Some((y + off, y + off + row_h));
                        }
                        break;
                    }
                    if !collapsed {
                        y += (end - start) as f32 * row_h;
                    }
                }
                match found {
                    Some(bounds) => bounds,
                    None => return,
                }
            } else {
                let base = if is_content { 6.0 } else { 0.0 };
                let top = base + idx as f32 * row_h;
                (top, top + row_h)
            };
            if row_top < pane.target_scroll_y {
                pane.target_scroll_y = row_top;
            } else if row_bot > pane.target_scroll_y + body_h {
                pane.target_scroll_y = (row_bot - body_h).max(0.0);
            }
            return;
        }

        let (cell_h, gap) = match pane.view_mode {
            ViewMode::ExtraLargeIcons => (118.0 + 42.0 * sc, 14.0),
            ViewMode::LargeIcons => (94.0 + 36.0 * sc, 12.0),
            ViewMode::SmallIcons => ((34.0 * sc.max(0.92)).max(30.0), 6.0),
            ViewMode::Tiles => ((62.0 + 8.0 * (sc - 1.0)).max(56.0), 10.0),
            _ => (78.0 + 32.0 * sc, 12.0),
        };
        let pad = 18.0_f32;
        let stride_y = cell_h + gap;
        let (row_top, row_bot) = if pane.group_by == GroupBy::Date && !pane.is_search_mode {
            let mut y = 6.0_f32;
            let mut found = None;
            for (gi, &(g, start, end)) in pane.date_groups.iter().enumerate() {
                if gi > 0 {
                    y += 8.0;
                }
                y += 32.0;
                let collapsed = pane.collapsed_groups.contains(&g);
                if idx >= start && idx < end {
                    if !collapsed {
                        let r = (idx - start) / cols;
                        let top = y + r as f32 * stride_y;
                        found = Some((top, top + cell_h));
                    }
                    break;
                }
                if !collapsed {
                    let count = end - start;
                    if count > 0 {
                        let rows = (count + cols - 1) / cols;
                        y += rows as f32 * cell_h + (rows.saturating_sub(1)) as f32 * gap;
                    }
                }
            }
            match found {
                Some(b) => b,
                None => return,
            }
        } else {
            let r = idx / cols;
            let top = pad + r as f32 * stride_y;
            (top, top + cell_h)
        };
        if row_top < pane.target_scroll_y {
            pane.target_scroll_y = (row_top - pad * 0.5).max(0.0);
        } else if row_bot > pane.target_scroll_y + rect.h {
            pane.target_scroll_y = (row_bot - rect.h + pad * 0.5).max(0.0);
        }
    }

    fn open_selected(&mut self) {
        let pane_idx = self.active_pane_idx;
        if self.panes[pane_idx].is_home_view {
            if let Some(p) = self.panes[pane_idx].home_selected.clone() {
                self.navigate_to(pane_idx, p, true);
                return;
            }
        }
        if self.panes[pane_idx].is_recycle_view {
            self.show_toast("Right-click or click Restore to recover item");
            return;
        }
        if let Some(mut loc) = self.panes[pane_idx].ftp.clone() {
            let Some(sel_path) = self.panes[pane_idx].primary_selected.clone() else {
                return;
            };
            let Some(entry) = self.panes[pane_idx]
                .visible_entries
                .iter()
                .find(|e| e.path == sel_path)
                .cloned()
            else {
                return;
            };
            if entry.is_dir {
                loc.remote_path = loc.entry_remote_path(&entry.name);
                self.navigate_ftp(pane_idx, loc, true);
            } else {
                let dest_dir = std::env::temp_dir().join("Velum").join("ftp").join(&loc.host);
                let _ = self.ftp.tx.send(FtpCommand::Download {
                    pane_id: pane_idx,
                    loc,
                    remote_name: entry.name.clone(),
                    dest_dir,
                    open_after: true,
                });
                self.show_toast(format!("Opening {}...", entry.name));
            }
            return;
        }
        if let Some(loc) = self.panes[pane_idx].archive.clone() {
            let Some(sel_path) = self.panes[pane_idx].primary_selected.clone() else {
                return;
            };
            let Some(entry) = self.panes[pane_idx]
                .visible_entries
                .iter()
                .find(|e| e.path == sel_path)
                .cloned()
            else {
                return;
            };
            if entry.is_dir {
                let next_loc = crate::fs::archive::ArchiveLocation::from_inner(
                    loc.archive_path,
                    &entry.display_rel,
                );
                self.navigate_archive(pane_idx, next_loc, true);
            } else {
                let dest = crate::fs::archive::archive_temp_dir(&loc.archive_path).join("open");
                self.fs.request_archive_open(loc.archive_path, entry.display_rel, dest);
                self.show_toast(format!("Opening {}...", entry.name));
            }
            return;
        }
        let is_net = self.panes[pane_idx].is_network_view;
        let Some(path) = self.panes[pane_idx].primary_selected.clone() else {
            return;
        };
        if is_net {
            let s = path.to_string_lossy().to_string();
            let trimmed = s.trim_start_matches('\\');
            if !trimmed.contains('\\') && s.starts_with("\\\\") {
                self.load_network_view(pane_idx, Some(s));
            } else if path.is_dir() {
                self.navigate_to(pane_idx, path, true);
            } else {
                if let Err(e) = crate::fs::connect_network_share(&s, None) {
                    if path.is_dir() {
                        self.navigate_to(pane_idx, path, true);
                    } else {
                        self.show_toast_kind(ToastKind::Error, format!("Cannot reach network share: {e}"));
                    }
                } else if path.is_dir() {
                    self.navigate_to(pane_idx, path, true);
                } else {
                    self.show_toast_kind(ToastKind::Error, "Cannot reach network share");
                }
            }
            return;
        }
        if path.is_dir() {
            self.navigate_to(pane_idx, path, true);
        } else if crate::fs::archive::is_browsable_archive(&path) {
            self.navigate_archive(
                pane_idx,
                crate::fs::archive::ArchiveLocation::root(path),
                true,
            );
        } else if let Err(e) = ops::open_item(&path) {
            self.show_toast(format!("Failed to open: {e}"));
        }
    }

    fn navigate_back(&mut self) {
        let cur_pane = self.active_pane_idx;
        let cur_token = self.pane_history_token(cur_pane);
        let popped = if cur_pane == 0 {
            self.active_tab_mut().and_then(|tab| {
                let prev = tab.back.pop()?;
                tab.forward.push(cur_token.clone());
                Some(prev)
            })
        } else {
            let pane = &mut self.panes[cur_pane];
            pane.back.pop().map(|prev| {
                pane.forward.push(cur_token.clone());
                prev
            })
        };
        if let Some(prev) = popped {
            self.navigate_to_history_token(cur_pane, prev);
            return;
        }
        if self.active_pane().is_home_view || self.active_pane().is_recycle_view || self.active_pane().is_network_view || self.active_pane().is_cloud_view {
            return;
        }
        if let Some(loc) = self.panes[cur_pane].archive.clone() {
            if let Some(parent_in) = loc.parent_inner() {
                self.navigate_archive(
                    cur_pane,
                    crate::fs::archive::ArchiveLocation::from_inner(loc.archive_path, &parent_in),
                    true,
                );
            } else if let Some(parent_dir) = loc.archive_path.parent().map(|p| p.to_path_buf()) {
                self.navigate_to(cur_pane, parent_dir, true);
            }
            return;
        }
        if let Some(parent) = self.active_pane().dir.parent().map(|p| p.to_path_buf()) {
            self.navigate_to(cur_pane, parent, true);
        }
    }

    fn navigate_forward(&mut self) {
        let cur_pane = self.active_pane_idx;
        let cur_token = self.pane_history_token(cur_pane);
        let popped = if cur_pane == 0 {
            self.active_tab_mut().and_then(|tab| {
                let next = tab.forward.pop()?;
                tab.back.push(cur_token.clone());
                Some(next)
            })
        } else {
            let pane = &mut self.panes[cur_pane];
            pane.forward.pop().map(|next| {
                pane.back.push(cur_token.clone());
                next
            })
        };
        if let Some(next) = popped {
            self.navigate_to_history_token(cur_pane, next);
        }
    }

    fn copy_selected_to_clipboard(&mut self, is_cut: bool) {
        if let Some(loc) = self.active_pane().archive.clone() {
            if is_cut {
                self.show_toast_kind(ToastKind::Warning, "Cannot cut items inside an archive");
                return;
            }
            let pane = self.active_pane();
            let mut rels: Vec<String> = pane
                .visible_entries
                .iter()
                .filter(|e| pane.selected.contains(&e.path))
                .map(|e| e.display_rel.clone())
                .collect();
            if rels.is_empty() {
                if let Some(ref ps) = pane.primary_selected {
                    if let Some(e) = pane.visible_entries.iter().find(|e| &e.path == ps) {
                        rels.push(e.display_rel.clone());
                    }
                }
            }
            if rels.is_empty() {
                self.show_toast("Select an item first");
                return;
            }
            let dest = crate::fs::archive::archive_temp_dir(&loc.archive_path).join("clip");
            let tkey = crate::fs::archive_clip_toast_key(&loc.archive_path);
            self.show_toast_keyed(tkey, ToastKind::Loading, format!("Preparing {} item(s)...", rels.len()));
            self.fs.request_archive_copy(loc.archive_path, rels, dest);
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.show_toast("Select an item first");
            return;
        }
        platform::set_clipboard_files(&paths, is_cut);
        self.refresh_clipboard_cache();
        let verb = if is_cut { "Cut" } else { "Copied" };
        self.show_toast(format!("{verb} {} item(s)", paths.len()));
    }

    fn paste_from_clipboard(&mut self) {
        let Some((sources, is_cut)) = platform::get_clipboard_files() else {
            self.show_toast("Clipboard has no files");
            return;
        };
        let idx = self.active_pane_idx;
        if self.panes[idx].archive.is_some() {
            self.show_toast_kind(ToastKind::Warning, "Cannot paste inside a read-only archive");
            return;
        }
        if self.panes[idx].is_home_view
            || self.panes[idx].is_recycle_view
            || self.panes[idx].is_cloud_view
            || self.panes[idx].is_network_view
            || self.panes[idx].active_tag_view.is_some()
        {
            self.show_toast_kind(ToastKind::Warning, "Navigate to a folder before pasting");
            return;
        }
        if let Some(loc) = self.panes[idx].ftp.clone() {
            self.start_ftp_upload(idx, loc, sources);
            return;
        }
        let dest = self.active_pane().dir.clone();
        if !dest.is_dir() {
            self.show_toast_kind(ToastKind::Error, "Destination folder does not exist");
            return;
        }
        let kind = if is_cut {
            self.cut_paste_seq = Some(platform::clipboard_sequence_number());
            crate::fs::transfer::TransferKind::Move
        } else {
            self.cut_paste_seq = None;
            crate::fs::transfer::TransferKind::Copy
        };
        self.enqueue_transfer(kind, sources, Some(dest), false);
    }

    fn duplicate_selected(&mut self) {
        let pane = self.active_pane();
        if pane.is_home_view || pane.is_recycle_view || pane.is_network_view || pane.is_cloud_view || pane.ftp.is_some() || pane.archive.is_some() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.show_toast_kind(ToastKind::Warning, "Select an item first");
            return;
        }
        let Some(dest) = paths[0].parent().map(|p| p.to_path_buf()) else {
            return;
        };
        self.enqueue_transfer(
            crate::fs::transfer::TransferKind::Duplicate,
            paths,
            Some(dest),
            false,
        );
    }

    fn transfer_to_other_pane(&mut self, move_items_flag: bool) {
        if !self.dual_pane {
            self.show_toast_kind(ToastKind::Warning, "Open dual pane first (Ctrl+\\)");
            return;
        }
        let src_idx = self.active_pane_idx;
        let dst_idx = 1 - src_idx.min(1);
        let sources = self.selected_paths();
        if sources.is_empty() {
            self.show_toast_kind(ToastKind::Warning, "Select an item first");
            return;
        }
        if let Some(loc) = self.panes[dst_idx].ftp.clone() {
            self.start_ftp_upload(dst_idx, loc, sources);
            return;
        }
        let dst_pane = &self.panes[dst_idx];
        if dst_pane.is_home_view || dst_pane.is_recycle_view || dst_pane.is_network_view || dst_pane.is_cloud_view || dst_pane.ftp.is_some() {
            self.show_toast_kind(ToastKind::Warning, "Other pane must be a writable folder");
            return;
        }
        let dest = dst_pane.dir.clone();
        if let Some(src_loc) = self.panes[src_idx].ftp.clone() {
            let items: Vec<(String, bool)> = self.panes[src_idx]
                .visible_entries
                .iter()
                .filter(|e| self.panes[src_idx].selected.contains(&e.path))
                .map(|e| (e.name.clone(), e.is_dir))
                .collect();
            self.start_ftp_download(src_idx, src_loc, items, dest, false);
            return;
        }
        let kind = if move_items_flag {
            crate::fs::transfer::TransferKind::Move
        } else {
            crate::fs::transfer::TransferKind::Copy
        };
        self.enqueue_transfer(kind, sources, Some(dest), false);
    }

    fn delete_selected(&mut self, permanent: bool) {
        let idx = self.active_pane_idx;
        if self.panes[idx].archive.is_some() {
            self.show_toast_kind(ToastKind::Warning, "Cannot delete items inside a read-only archive");
            return;
        }
        if let Some(loc) = self.panes[idx].ftp.clone() {
            let sel: Vec<(String, bool)> = self.panes[idx]
                .visible_entries
                .iter()
                .filter(|e| self.panes[idx].selected.contains(&e.path))
                .map(|e| (e.name.clone(), e.is_dir))
                .collect();
            if sel.is_empty() {
                return;
            }
            if self.settings.confirm_permanent_delete {
                let n = sel.len();
                self.active_modal = Some(ActiveModal::Confirm {
                    title: "Delete from FTP server?".into(),
                    message: format!("Permanently delete {n} item(s) from {}?", loc.host),
                    confirm_label: "Delete",
                    danger: true,
                    action: ConfirmAction::FtpDelete {
                        pane_id: idx,
                        loc,
                        items: sel,
                    },
                });
                self.focus = FocusField::Modal;
                return;
            }
            for (name, is_dir) in sel {
                let _ = self.ftp.tx.send(FtpCommand::Delete {
                    pane_id: idx,
                    loc: loc.clone(),
                    name,
                    is_dir,
                });
            }
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if self.active_pane().is_recycle_view {
            let n = paths.len();
            self.active_modal = Some(ActiveModal::Confirm {
                title: "Delete permanently?".into(),
                message: format!("Permanently delete {n} item(s) from the Recycle Bin? This cannot be undone."),
                confirm_label: "Delete permanently",
                danger: true,
                action: ConfirmAction::PermanentDeleteRecycle(paths),
            });
            self.focus = FocusField::Modal;
            return;
        }
        if permanent {
            if !self.settings.confirm_permanent_delete {
                self.enqueue_transfer(
                    crate::fs::transfer::TransferKind::DeletePermanent,
                    paths,
                    None,
                    false,
                );
                return;
            }
            let n = paths.len();
            self.active_modal = Some(ActiveModal::Confirm {
                title: "Delete permanently?".into(),
                message: format!("Permanently delete {n} selected item(s) without Recycle Bin? This cannot be undone."),
                confirm_label: "Delete permanently",
                danger: true,
                action: ConfirmAction::PermanentDelete(paths),
            });
            self.focus = FocusField::Modal;
            return;
        }
        if self.settings.confirm_trash {
            let n = paths.len();
            self.active_modal = Some(ActiveModal::Confirm {
                title: "Move to Recycle Bin?".into(),
                message: format!("Move {n} selected item(s) to the Recycle Bin?"),
                confirm_label: "Move to Recycle Bin",
                danger: false,
                action: ConfirmAction::RecycleTrash(paths),
            });
            self.focus = FocusField::Modal;
            return;
        }
        self.enqueue_transfer(
            crate::fs::transfer::TransferKind::DeleteRecycle,
            paths,
            None,
            false,
        );
    }

    fn request_empty_recycle_bin(&mut self) {
        self.active_modal = Some(ActiveModal::Confirm {
            title: "Empty Recycle Bin?".into(),
            message: "Permanently delete all items in the Recycle Bin? This cannot be undone.".into(),
            confirm_label: "Empty Recycle Bin",
            danger: true,
            action: ConfirmAction::EmptyRecycleBin,
        });
        self.focus = FocusField::Modal;
    }

    fn execute_confirm_action(&mut self, action: ConfirmAction, win: &Window) {
        match action {
            ConfirmAction::PermanentDelete(paths) => {
                self.enqueue_transfer(
                    crate::fs::transfer::TransferKind::DeletePermanent,
                    paths,
                    None,
                    false,
                );
            }
            ConfirmAction::RecycleTrash(paths) => {
                self.enqueue_transfer(
                    crate::fs::transfer::TransferKind::DeleteRecycle,
                    paths,
                    None,
                    false,
                );
            }
            ConfirmAction::FtpDelete { pane_id, loc, items } => {
                for (name, is_dir) in items {
                    let _ = self.ftp.tx.send(FtpCommand::Delete {
                        pane_id,
                        loc: loc.clone(),
                        name,
                        is_dir,
                    });
                }
            }
            ConfirmAction::RenameExtChange { pane_id, path, new_name } => {
                self.finish_inline_rename(pane_id, path, new_name);
            }
            ConfirmAction::CloseMultipleTabs => {
                self.persist_window_session(win);
                win.destroy();
            }
            ConfirmAction::CancelTransfersAndClose => {
                if self.transfer_controls.is_empty() {
                    self.persist_window_session(win);
                    win.destroy();
                } else {
                    for ctrl in self.transfer_controls.values() {
                        ctrl.cancel();
                    }
                    self.transfer_queued = 0;
                    self.closing_after_transfer = Some(Instant::now() + std::time::Duration::from_millis(2500));
                    self.show_toast("Cancelling active transfer before closing…");
                }
            }
            ConfirmAction::PermanentDeleteRecycle(paths) => {
                match ops::delete_recycle_items(self.hwnd, &paths) {
                    Ok(n) => {
                        self.show_toast_kind(ToastKind::Success, format!("Permanently deleted {n} item(s)"));
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast_kind(ToastKind::Error, format!("Delete failed: {e}")),
                }
            }
            ConfirmAction::EmptyRecycleBin => {
                match ops::empty_recycle_bin(self.hwnd) {
                    Ok(()) => {
                        self.show_toast_kind(ToastKind::Success, "Recycle Bin emptied");
                        self.fs.request_icon_req(IconRequest::RecycleBin { key: "nav:trash".into() });
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast_kind(ToastKind::Error, format!("Empty Recycle Bin failed: {e}")),
                }
            }
            ConfirmAction::RestoreAllRecycle => {
                self.show_toast("Restoring all Recycle Bin items...");
                self.fs.request_restore_recycle(None);
            }
            ConfirmAction::GitReset { repo_root, sha, mode } => {
                let tkey = Self::git_toast_key(&repo_root);
                let _ = self.git.tx.send(GitCommand::Reset { repo_root, sha, mode });
                self.show_toast_keyed(tkey, ToastKind::Loading, "Resetting branch...");
            }
        }
    }

    fn finish_inline_rename(&mut self, pane_id: usize, path: PathBuf, new_name: String) {
        match ops::rename_item(&path, &new_name) {
            Ok(new_path) => {
                self.push_undo(UndoAction::Rename {
                    from: path,
                    to: new_path.clone(),
                });
                if let Some(pane) = self.panes.get_mut(pane_id) {
                    pane.selected.clear();
                    pane.selected.insert(new_path.clone());
                    pane.primary_selected = Some(new_path);
                }
                self.refresh_active_pane();
            }
            Err(e) => self.show_toast(format!("Rename failed: {e}")),
        }
    }

    fn begin_rename(&mut self) {
        let pane = self.active_pane();
        if pane.is_home_view || pane.is_recycle_view || pane.is_network_view || pane.is_cloud_view || pane.archive.is_some() {
            return;
        }
        let paths = self.selected_paths();
        if paths.len() > 1 {
            self.open_batch_rename(paths);
            return;
        }
        let Some(target) = paths.into_iter().next() else {
            return;
        };
        let name = target.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let mut inp = TextInput::new("");
        let stem_end = if !target.is_dir() {
            name.rfind('.').filter(|&i| i > 0).unwrap_or(name.len())
        } else {
            name.len()
        };
        inp.set_text(name, false);
        inp.focused = true;
        inp.anchor = Some(0);
        inp.cursor = stem_end;
        self.inline_rename = Some(InlineRenameState {
            pane_id: self.active_pane_idx,
            path: target,
            input: inp,
        });
        self.focus = FocusField::InlineRename;
    }

    fn commit_inline_rename(&mut self) {
        let Some(ir) = self.inline_rename.take() else {
            return;
        };
        self.focus = FocusField::Pane(self.active_pane_idx);
        let new_name = ir.input.text.trim().to_string();
        let orig_name = ir.path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if new_name.is_empty() || new_name == orig_name {
            return;
        }
        if let Some(loc) = self.panes[ir.pane_id].ftp.clone() {
            let _ = self.ftp.tx.send(FtpCommand::Rename {
                pane_id: ir.pane_id,
                loc,
                old_name: orig_name.to_string(),
                new_name,
            });
            return;
        }
        if self.settings.confirm_extension_change && !ir.path.is_dir() {
            let old_ext = Path::new(orig_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let new_ext = Path::new(&new_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !old_ext.is_empty() && !old_ext.eq_ignore_ascii_case(new_ext) {
                self.active_modal = Some(ActiveModal::Confirm {
                    title: "Change file extension?".into(),
                    message: format!("Renaming '{orig_name}' to '{new_name}' changes the file extension and may make it unusable."),
                    confirm_label: "Rename anyway",
                    danger: false,
                    action: ConfirmAction::RenameExtChange {
                        pane_id: ir.pane_id,
                        path: ir.path,
                        new_name,
                    },
                });
                self.focus = FocusField::Modal;
                return;
            }
        }
        self.finish_inline_rename(ir.pane_id, ir.path, new_name);
    }

    fn create_new_item(&mut self, is_dir: bool, base: &str, ext: &str, initial: &str) {
        let idx = self.active_pane_idx;
        if self.panes[idx].archive.is_some() {
            self.show_toast_kind(ToastKind::Warning, "Cannot create items inside a read-only archive");
            return;
        }
        if let Some(loc) = self.panes[idx].ftp.clone() {
            if is_dir {
                let _ = self.ftp.tx.send(FtpCommand::CreateDir {
                    pane_id: idx,
                    loc,
                    name: base.to_string(),
                });
            } else {
                self.show_toast("Paste local files to upload to FTP");
            }
            return;
        }
        let dir = self.active_pane().dir.clone();
        let res = if is_dir {
            ops::create_folder(&dir, base)
        } else {
            ops::create_empty_file(&dir, base, ext, initial)
        };
        match res {
            Ok(created) => {
                self.push_undo(UndoAction::Create {
                    path: created.clone(),
                });
                let idx = self.active_pane_idx;
                let entries = scan_directory_with_tags(
                    &dir,
                    self.show_hidden,
                    self.settings.show_system_files,
                    &self.fs.tags,
                );
                self.panes[idx].raw_entries = entries;
                self.panes[idx].selected.clear();
                self.panes[idx].selected.insert(created.clone());
                self.panes[idx].primary_selected = Some(created);
                self.apply_filter_and_sort(idx);
                self.begin_rename();
            }
            Err(e) => self.show_toast(format!("Create failed: {e}")),
        }
    }

    fn undo_last(&mut self) {
        let Some(act) = self.undo_stack.pop() else {
            self.show_toast("Nothing to undo");
            return;
        };
        match act {
            UndoAction::Rename { from, to } => {
                if let Some(orig_name) = from.file_name().and_then(|s| s.to_str()) {
                    match ops::rename_item(&to, orig_name) {
                        Ok(_) => {
                            self.redo_stack.push(UndoAction::Rename { from: to, to: from });
                            self.show_toast("Undid rename");
                            self.refresh_active_pane();
                        }
                        Err(e) => self.show_toast(format!("Undo failed: {e}")),
                    }
                }
            }
            UndoAction::BatchRename { pairs } => {
                let rev: Vec<(PathBuf, String)> = pairs
                    .iter()
                    .filter_map(|(orig, renamed)| {
                        orig.file_name()
                            .and_then(|s| s.to_str())
                            .map(|name| (renamed.clone(), name.to_string()))
                    })
                    .collect();
                match ops::rename_batch(&rev) {
                    Ok(done) => {
                        let redo_pairs: Vec<(PathBuf, PathBuf)> = done.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
                        self.redo_stack.push(UndoAction::BatchRename { pairs: redo_pairs });
                        self.show_toast(format!("Undid batch rename ({} item(s))", done.len()));
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast(format!("Undo failed: {e}")),
                }
            }
            UndoAction::Create { path } => {
                self.redo_stack.push(UndoAction::Recycle { original_paths: vec![path.clone()] });
                self.enqueue_transfer(
                    crate::fs::transfer::TransferKind::DeleteRecycle,
                    vec![path],
                    None,
                    true,
                );
            }
            UndoAction::Move { items } => {
                let redo_pairs: Vec<(PathBuf, PathBuf)> = items.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
                self.redo_stack.push(UndoAction::Move { items: redo_pairs });
                self.enqueue_move_undo(items);
            }
            UndoAction::CopyCreated { paths } => {
                let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                if existing.is_empty() {
                    self.show_toast_kind(ToastKind::Warning, "Copied items no longer exist");
                } else {
                    self.redo_stack.push(UndoAction::Recycle { original_paths: existing.clone() });
                    self.enqueue_transfer(
                        crate::fs::transfer::TransferKind::DeleteRecycle,
                        existing,
                        None,
                        true,
                    );
                }
            }
            UndoAction::Recycle { original_paths } => {
                self.redo_stack.push(UndoAction::CopyCreated { paths: original_paths.clone() });
                self.show_toast("Restoring from Recycle Bin...");
                self.fs.request_restore_recycle(Some(original_paths));
            }
        }
    }

    fn redo_last(&mut self) {
        let Some(act) = self.redo_stack.pop() else {
            self.show_toast("Nothing to redo");
            return;
        };
        match act {
            UndoAction::Rename { from, to } => {
                if let Some(target_name) = from.file_name().and_then(|s| s.to_str()) {
                    match ops::rename_item(&to, target_name) {
                        Ok(_) => {
                            self.undo_stack.push(UndoAction::Rename { from: to, to: from });
                            self.show_toast("Redid rename");
                            self.refresh_active_pane();
                        }
                        Err(e) => self.show_toast(format!("Redo failed: {e}")),
                    }
                }
            }
            UndoAction::BatchRename { pairs } => {
                let fwd: Vec<(PathBuf, String)> = pairs
                    .iter()
                    .filter_map(|(renamed, orig)| {
                        renamed
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(|name| (orig.clone(), name.to_string()))
                    })
                    .collect();
                match ops::rename_batch(&fwd) {
                    Ok(done) => {
                        self.undo_stack.push(UndoAction::BatchRename { pairs: done });
                        self.show_toast("Redid batch rename");
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast(format!("Redo failed: {e}")),
                }
            }
            UndoAction::Recycle { original_paths } => {
                self.undo_stack.push(UndoAction::CopyCreated { paths: original_paths.clone() });
                self.show_toast("Restoring from Recycle Bin...");
                self.fs.request_restore_recycle(Some(original_paths));
            }
            UndoAction::CopyCreated { paths } => {
                let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                if !existing.is_empty() {
                    self.undo_stack.push(UndoAction::Recycle { original_paths: existing.clone() });
                    self.enqueue_transfer(
                        crate::fs::transfer::TransferKind::DeleteRecycle,
                        existing,
                        None,
                        true,
                    );
                }
            }
            UndoAction::Move { items } => {
                let rev: Vec<(PathBuf, PathBuf)> = items.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
                self.undo_stack.push(UndoAction::Move { items: rev });
                self.enqueue_move_undo(items);
            }
            UndoAction::Create { path } => {
                if let Ok(created) = ops::create_folder(path.parent().unwrap_or_else(|| Path::new(".")), &dir_title(&path)) {
                    self.undo_stack.push(UndoAction::Create { path: created });
                    self.refresh_active_pane();
                }
            }
        }
    }

    fn navigate_extract_modal_dir(&mut self, next_dir: PathBuf, push_history: bool, sync_dest: bool) {
        let show_hidden = self.show_hidden;
        let gen_id = self.fs.request_extract_dir(next_dir.clone(), show_hidden);
        if let Some(ActiveModal::ExtractTo {
            ref mut browse_dir,
            ref mut entries,
            ref mut selected_idx,
            ref mut back_stack,
            ref mut dest_input,
            ref mut new_folder_input,
            ref mut scroll_y,
            ref mut target_scroll_y,
            ref mut max_scroll,
            ref mut load_gen,
            ref mut loading,
            ..
        }) = self.active_modal
        {
            if push_history && *browse_dir != next_dir {
                back_stack.push(browse_dir.clone());
                if back_stack.len() > 32 {
                    back_stack.remove(0);
                }
            }
            *browse_dir = next_dir.clone();
            entries.clear();
            *selected_idx = None;
            *new_folder_input = None;
            *scroll_y = 0.0;
            *target_scroll_y = 0.0;
            *max_scroll = 0.0;
            *load_gen = gen_id;
            *loading = true;
            if sync_dest {
                dest_input.set_text(next_dir.to_string_lossy().as_ref(), false);
            }
            dest_input.blur();
        }
    }

    fn start_extract(&mut self, target: PathBuf, mode: crate::fs::archive::ExtractMode, custom_dest: Option<PathBuf>, open_after: bool, overwrite: bool) {
        if matches!(mode, crate::fs::archive::ExtractMode::Here | crate::fs::archive::ExtractMode::Subfolder) && !open_after && overwrite {
            let dest_dir = match (&custom_dest, mode) {
                (Some(d), _) => d.clone(),
                (None, crate::fs::archive::ExtractMode::Subfolder) => {
                    target
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(crate::fs::archive::archive_stem(&target))
                }
                _ => target.parent().unwrap_or_else(|| Path::new(".")).to_path_buf(),
            };
            let (job_id, ctrl) = self.fs.start_extract_archive(target.clone(), None, dest_dir.clone());
            self.transfer_controls.insert(job_id, ctrl);
            if self.transfer_active.is_none() {
                self.transfer_history_job_id = job_id;
                self.transfer_speed_history.clear();
                self.transfer_peak_bps = 0.0;
                self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
                    job_id,
                    kind: crate::fs::transfer::TransferKind::Extract,
                    label: format!("Extracting {}", dir_title(&target)),
                    source_label: dir_title(&target),
                    dest_label: dir_title(&dest_dir),
                    current_item: String::new(),
                    completed_items: 0,
                    total_items: 1,
                    completed_bytes: 0,
                    total_bytes: 0,
                    bytes_per_sec: 0.0,
                    eta_secs: None,
                    paused: false,
                });
            } else {
                self.transfer_queued += 1;
            }
            return;
        }
        let name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("archive");
        let msg = match (&custom_dest, mode) {
            (Some(d), _) => format!("Extracting {name} to {}...", dir_title(d)),
            (None, crate::fs::archive::ExtractMode::Here) => format!("Extracting {name} here..."),
            (None, crate::fs::archive::ExtractMode::Subfolder) => format!("Extracting {name} to subfolder..."),
            (None, crate::fs::archive::ExtractMode::Smart) => format!("Extracting {name}..."),
        };
        let tkey = crate::fs::archive_extract_toast_key(&target);
        self.show_toast_keyed(tkey, ToastKind::Loading, msg);
        self.fs.request_extract(target, mode, custom_dest, open_after, overwrite);
    }

    fn smart_extract_selected(&mut self) {
        let target = if let Some(ref arc) = self.active_pane().archive {
            arc.archive_path.clone()
        } else if let Some(p) = self.active_pane().primary_selected.clone() {
            p
        } else {
            self.show_toast("Select an archive first");
            return;
        };
        self.start_extract(target, crate::fs::archive::ExtractMode::Smart, None, false, true);
    }

    fn open_command_palette(&mut self) {
        self.open_command_palette_with("");
    }

    fn open_command_palette_with(&mut self, initial: &str) {
        let mut input = TextInput::new("Find features and commands...");
        if !initial.is_empty() {
            input.set_text(initial, false);
        }
        input.focus(false);
        self.active_menu = None;
        self.active_modal = Some(ActiveModal::CommandPalette {
            input,
            selected_idx: 0,
            scroll_offset: 0,
        });
        self.focus = FocusField::Modal;
    }

    fn rebuild_sidebar(&mut self) {
        self.drive_key_cache = Self::build_drive_key_cache(&self.places);
        self.special_folder_map = Self::build_special_folder_map(&self.places);
        self.sidebar_groups = build_sidebar_groups(&self.places, &self.settings);
        self.preload_shell_icons();
    }

    fn record_saved_network(&mut self, entry: &str) {
        let trimmed = entry.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.settings.saved_network_locations.retain(|s| !s.eq_ignore_ascii_case(&trimmed));
        self.settings.saved_network_locations.insert(0, trimmed);
        self.settings.saved_network_locations.truncate(12);
        self.settings.save();
    }

    pub(crate) fn open_network_connect_modal(&mut self) {
        let mut unc_input = TextInput::new(r"\\server\share");
        unc_input.focus(false);
        let drive_letters = crate::fs::available_drive_letters();
        self.active_menu = None;
        self.active_modal = Some(ActiveModal::NetworkConnect {
            unc_input,
            drive_letters,
            drive_idx: 0,
        });
        self.focus = FocusField::Modal;
    }

    fn connect_and_navigate_unc(&mut self, raw: &str, drive_letter: Option<&str>) {
        let clean = raw.trim();
        let p = PathBuf::from(clean);
        if p.is_dir() && drive_letter.is_none() {
            self.record_saved_network(clean);
            let idx = self.active_pane_idx;
            self.navigate_to(idx, p, true);
            return;
        }
        let trimmed = clean.trim_start_matches('\\');
        if !trimmed.contains('\\') && drive_letter.is_none() {
            self.load_network_view(self.active_pane_idx, Some(clean.to_string()));
            return;
        }
        self.pending_smb_drive_letter = drive_letter.map(|s| s.to_string());
        self.fs.request_connect_network(
            clean.to_string(),
            drive_letter.map(|s| s.to_string()),
            None,
            None,
        );
        self.show_toast(format!("Connecting to {clean}..."));
    }

    fn open_batch_rename(&mut self, targets: Vec<PathBuf>) {
        if targets.is_empty() {
            return;
        }
        let pane_idx = self.active_pane_idx;
        let pane = &self.panes[pane_idx];
        if pane.is_home_view || pane.is_recycle_view || pane.is_network_view || pane.is_cloud_view || pane.archive.is_some() || pane.ftp.is_some() {
            self.show_toast_kind(ToastKind::Warning, "Batch rename only supports local items");
            return;
        }
        let visible = &pane.visible_entries;
        let mut ordered: Vec<(usize, BatchTarget)> = Vec::with_capacity(targets.len());
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);

        let vis_map: HashMap<&Path, (usize, &FileEntry)> = visible
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.as_path(), (i, e)))
            .collect();

        for (fallback_idx, p) in targets.into_iter().enumerate() {
            if let Some(&(vis_idx, entry)) = vis_map.get(p.as_path()) {
                ordered.push((
                    vis_idx,
                    BatchTarget {
                        path: p,
                        orig_name: entry.name.clone(),
                        is_dir: entry.is_dir,
                        modified_unix: entry.modified_unix,
                        unique_id: String::new(),
                    },
                ));
            } else {
                let orig_name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                let is_dir = p.is_dir();
                ordered.push((
                    visible.len() + fallback_idx,
                    BatchTarget {
                        path: p,
                        orig_name,
                        is_dir,
                        modified_unix: 0,
                        unique_id: String::new(),
                    },
                ));
            }
        }
        ordered.sort_by_key(|(vis_idx, _)| *vis_idx);
        let mut batch_targets: Vec<BatchTarget> = ordered.into_iter().map(|(_, t)| t).collect();
        assign_batch_unique_ids(&mut batch_targets, seed);

        let mut pattern_input = TextInput::new("Pattern: e.g. {n} - Wallpaper, {date}, {id}");
        pattern_input.set_text("{name}", true);
        pattern_input.focus(true);

        self.active_menu = None;
        self.active_modal = None;
        self.inline_rename = None;
        self.batch_rename = Some(BatchRenameState {
            pane_id: pane_idx,
            targets: batch_targets,
            pattern_mode: true,
            pattern_input,
            find_input: TextInput::new("Find..."),
            replace_input: TextInput::new("Replace with..."),
            active_field: 0,
            sequential: false,
            preserve_ext: true,
            ignore_case: true,
            use_regex: false,
            start_num: 1,
            step_num: 1,
            pad_width: 1,
            case_mode: BatchCaseMode::AsIs,
            id_seed: seed,
        });
        self.batch_rename_dirty = true;
        self.focus = FocusField::BatchRename;
    }

    fn execute_palette_cmd(&mut self, cmd: PaletteCmd, win: &Window) {
        self.active_modal = None;
        self.focus = FocusField::Pane(self.active_pane_idx);
        match cmd {
            PaletteCmd::NewFolder => self.create_new_item(true, "New folder", "", ""),
            PaletteCmd::NewTextFile => self.create_new_item(false, "New Text Document", "txt", ""),
            PaletteCmd::NewMarkdownFile => self.create_new_item(false, "README", "md", "# Title\n"),
            PaletteCmd::NewPowerShellFile => self.create_new_item(false, "script", "ps1", "# PowerShell Script\n"),
            PaletteCmd::ToggleViewList => self.set_view_mode(ViewMode::List),
            PaletteCmd::ToggleViewDetails => self.set_view_mode(ViewMode::Details),
            PaletteCmd::ToggleViewExtraLarge => self.set_view_mode(ViewMode::ExtraLargeIcons),
            PaletteCmd::ToggleViewLarge => self.set_view_mode(ViewMode::LargeIcons),
            PaletteCmd::ToggleViewMedium => self.set_view_mode(ViewMode::MediumIcons),
            PaletteCmd::ToggleViewSmall => self.set_view_mode(ViewMode::SmallIcons),
            PaletteCmd::ToggleViewTiles => self.set_view_mode(ViewMode::Tiles),
            PaletteCmd::ToggleViewContent => self.set_view_mode(ViewMode::Content),
            PaletteCmd::ToggleViewColumns => self.set_view_mode(ViewMode::Columns),
            PaletteCmd::ToggleDualPane => self.toggle_dual_pane(win),
            PaletteCmd::SplitVertically => self.open_split_pane(win, true),
            PaletteCmd::SplitHorizontally => self.open_split_pane(win, false),
            PaletteCmd::SwapPanes => self.swap_split_panes(),
            PaletteCmd::CloseActivePane => self.close_split_pane(self.active_pane_idx, win),
            PaletteCmd::TogglePreview => {
                self.preview_open = !self.preview_open;
                self.relayout(win);
                self.trigger_preview_for_selection();
            }
            PaletteCmd::ToggleTheme => self.toggle_mica_theme(win),
            PaletteCmd::ToggleSidebar => self.toggle_sidebar(win),
            PaletteCmd::ToggleFullScreen => self.toggle_fullscreen(win),
            PaletteCmd::ToggleCompactOverlay => self.set_compact_overlay(win, !self.is_compact_overlay),
            PaletteCmd::EnterCompactOverlay => self.set_compact_overlay(win, true),
            PaletteCmd::ExitCompactOverlay => self.set_compact_overlay(win, false),
            PaletteCmd::ToggleHiddenFiles => {
                self.show_hidden = !self.show_hidden;
                self.settings.show_hidden = self.show_hidden;
                self.settings.save();
                self.refresh_active_pane();
            }
            PaletteCmd::ToggleExtensions => {
                self.show_extensions = !self.show_extensions;
                self.settings.show_extensions = self.show_extensions;
                self.settings.save();
            }
            PaletteCmd::ToggleFileSizes => {
                self.toggle_file_sizes();
            }
            PaletteCmd::ToggleFolderSizes => {
                self.show_folder_sizes = !self.show_folder_sizes;
                self.settings.show_folder_sizes = self.show_folder_sizes;
                self.settings.save();
                if self.show_file_sizes && self.show_folder_sizes {
                    self.apply_filter_and_sort(self.active_pane_idx);
                }
            }
            PaletteCmd::ToggleTags => {
                self.show_tags = !self.show_tags;
                self.settings.show_tags = self.show_tags;
                self.settings.save();
            }
            PaletteCmd::ToggleThumbnails => {
                self.settings.show_thumbnails = !self.settings.show_thumbnails;
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            PaletteCmd::ToggleIconStyle => {
                self.settings.icon_style = match self.settings.icon_style {
                    theme::IconStyle::Windows => theme::IconStyle::Minimal,
                    theme::IconStyle::Minimal => theme::IconStyle::Windows,
                };
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            PaletteCmd::OpenSpotlight => platform::spawn_spotlight_daemon(true),
            PaletteCmd::OpenSettings => self.open_settings_modal(),
            PaletteCmd::OpenSettingsFile => {
                let p = theme::AppSettings::file_path();
                if !p.exists() {
                    self.settings.save();
                }
                if let Err(e) = ops::open_in_editor(&p, self.settings.text_editor) {
                    self.show_toast_kind(ToastKind::Error, format!("Failed to open settings: {e}"));
                }
            }
            PaletteCmd::OpenHelpDocs => ops::open_url("https://github.com/unt1tler/Velum"),
            PaletteCmd::NewTab => self.handle_hit_action(HitAction::TabNew, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::CloseTab => {
                let id = self.active_tab_id;
                self.handle_hit_action(HitAction::TabClose(id), win, Modifiers::default(), MouseButton::Left);
            }
            PaletteCmd::RefreshDir => self.refresh_active_pane(),
            PaletteCmd::GoParentFolder => {
                let idx = self.active_pane_idx;
                if let Some(mut loc) = self.panes[idx].ftp.clone() {
                    if let Some(parent) = loc.parent_remote() {
                        loc.remote_path = parent;
                        self.navigate_ftp(idx, loc, true);
                    }
                } else if let Some(loc) = self.panes[idx].archive.clone() {
                    if let Some(parent_in) = loc.parent_inner() {
                        self.navigate_archive(
                            idx,
                            crate::fs::archive::ArchiveLocation::from_inner(loc.archive_path, &parent_in),
                            true,
                        );
                    } else if let Some(parent) = loc.archive_path.parent().map(|p| p.to_path_buf()) {
                        self.navigate_to(idx, parent, true);
                    }
                } else if let Some(parent) = self.panes[idx].dir.parent().map(|p| p.to_path_buf()) {
                    self.navigate_to(idx, parent, true);
                }
            }
            PaletteCmd::GoBack => self.navigate_back(),
            PaletteCmd::GoForward => self.navigate_forward(),
            PaletteCmd::EditPath => {
                let s = self
                    .active_pane()
                    .ftp
                    .as_ref()
                    .map(|f| f.display_url())
                    .or_else(|| self.active_pane().archive.as_ref().map(|a| a.display_url()))
                    .unwrap_or_else(|| self.active_pane().dir.to_string_lossy().to_string());
                self.path_input.set_text(s, true);
                self.path_input.focus(true);
                self.focus = FocusField::PathInput;
            }
            PaletteCmd::SearchFolder => {
                self.focus = FocusField::SearchInput;
                self.search_input.focus(true);
            }
            PaletteCmd::ConnectNetwork => self.open_network_connect_modal(),
            PaletteCmd::ConnectFtp => self.open_ftp_connect_modal(),
            PaletteCmd::OpenTerminal => {
                let d = self.active_pane().dir.clone();
                self.open_terminal_in(&d);
            }
            PaletteCmd::OpenSelected => self.open_selected(),
            PaletteCmd::OpenSelectedWith => {
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    ops::open_with_dialog(&p);
                }
            }
            PaletteCmd::OpenInNewPane => {
                if let Some(dir) = self.active_pane().primary_selected.as_ref().filter(|p| p.is_dir()).cloned() {
                    self.open_folder_in_new_pane(dir, win);
                } else {
                    self.show_toast("Select a folder first");
                }
            }
            PaletteCmd::CutSelected => self.copy_selected_to_clipboard(true),
            PaletteCmd::CopySelected => self.copy_selected_to_clipboard(false),
            PaletteCmd::DuplicateSelected => self.duplicate_selected(),
            PaletteCmd::PasteItems => self.paste_from_clipboard(),
            PaletteCmd::CopyToOtherPane => self.transfer_to_other_pane(false),
            PaletteCmd::MoveToOtherPane => self.transfer_to_other_pane(true),
            PaletteCmd::RenameSelected => self.begin_rename(),
            PaletteCmd::BatchRename => {
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    self.open_batch_rename(paths);
                }
            }
            PaletteCmd::DeleteSelected => self.delete_selected(false),
            PaletteCmd::PermanentDeleteSelected => self.delete_selected(true),
            PaletteCmd::EmptyRecycleBin => self.request_empty_recycle_bin(),
            PaletteCmd::UndoAction => self.undo_last(),
            PaletteCmd::SelectAll => {
                let idx = self.active_pane_idx;
                let fsizes = &self.folder_sizes;
                let pane = &mut self.panes[idx];
                pane.selected = pane.visible_entries.iter().map(|e| e.path.clone()).collect();
                pane.primary_selected = pane.visible_entries.first().map(|e| e.path.clone());
                pane.refresh_selected_bytes(fsizes);
            }
            PaletteCmd::InvertSelection => {
                let idx = self.active_pane_idx;
                let fsizes = &self.folder_sizes;
                let pane = &mut self.panes[idx];
                let old = std::mem::take(&mut pane.selected);
                for e in &pane.visible_entries {
                    if !old.contains(&e.path) {
                        pane.selected.insert(e.path.clone());
                    }
                }
                pane.primary_selected = pane.selected.iter().next().cloned();
                pane.refresh_selected_bytes(fsizes);
            }
            PaletteCmd::ClearSelection => {
                let pane = self.active_pane_mut();
                pane.selected.clear();
                pane.selected_bytes = 0;
                pane.primary_selected = None;
            }
            PaletteCmd::CopyPath | PaletteCmd::CopyPathQuoted => {
                let quoted = matches!(cmd, PaletteCmd::CopyPathQuoted);
                let paths = self.selected_paths();
                let s = if paths.is_empty() {
                    let raw = self.active_pane().dir.to_string_lossy().to_string();
                    if quoted { format!("\"{raw}\"") } else { raw }
                } else {
                    paths
                        .iter()
                        .map(|p| {
                            let r = p.to_string_lossy();
                            if quoted { format!("\"{r}\"") } else { r.to_string() }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                platform::set_clipboard_text(&s);
                self.show_toast("Path copied to clipboard");
            }
            PaletteCmd::CopyCurrentDirPath => {
                let s = self
                    .active_pane()
                    .ftp
                    .as_ref()
                    .map(|f| f.display_url())
                    .or_else(|| self.active_pane().archive.as_ref().map(|a| a.display_url()))
                    .unwrap_or_else(|| self.active_pane().dir.to_string_lossy().to_string());
                platform::set_clipboard_text(&s);
                self.show_toast("Directory path copied");
            }
            PaletteCmd::SmartExtract => self.smart_extract_selected(),
            PaletteCmd::CompressToZip => {
                let paths = self.selected_paths();
                if paths.is_empty() {
                    self.show_toast("Select item(s) to compress");
                } else if self.active_pane().archive.is_some() {
                    self.show_toast_kind(ToastKind::Warning, "Extract items before re-compressing");
                } else {
                    let stem = paths[0]
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("archive");
                    let zip_path = ops::unique_path_in_dir(&self.active_pane().dir, stem, Some("zip"));
                    let tkey = crate::fs::zip_toast_key(&zip_path);
                    self.show_toast_keyed(tkey, ToastKind::Loading, format!("Compressing to {}...", dir_title(&zip_path)));
                    self.fs.request_compress_zip(paths, zip_path);
                }
            }
            PaletteCmd::RevealInExplorer => {
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    ops::reveal_in_explorer(&p);
                }
            }
            PaletteCmd::OpenProperties => {
                let paths = self.selected_paths();
                if paths.len() > 1 {
                    let _ = ops::open_multi_properties(self.hwnd, &paths);
                } else if let Some(p) = paths.into_iter().next() {
                    ops::open_properties(&p);
                }
            }
            PaletteCmd::ComputeSha256 => {
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    self.preview_open = true;
                    self.relayout(win);
                    self.fs.request_multi_hash(p);
                }
            }
            PaletteCmd::NewWindow => {
                let target = self.pane_launch_target(self.active_pane_idx);
                platform::spawn_in_process_app_window("Velum", 1220, 760, move |w| {
                    VelumApp::new_with_opts(w, target, true)
                });
            }
            PaletteCmd::RedoAction => self.redo_last(),
            PaletteCmd::ToggleSearchRegex => self.handle_hit_action(HitAction::ToggleSearchRegex, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::SaveCurrentSearch => self.handle_hit_action(HitAction::SaveCurrentSearch, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::RestoreAllRecycle => self.handle_hit_action(HitAction::ToolbarRestoreAllRecycle, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::RecycleProperties => self.handle_hit_action(HitAction::ToolbarRecycleProperties, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::OpenPermissions => {
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    self.handle_hit_action(HitAction::CtxPermissions(p), win, Modifiers::default(), MouseButton::Left);
                } else {
                    let d = self.active_pane().dir.clone();
                    self.handle_hit_action(HitAction::CtxPermissions(d), win, Modifiers::default(), MouseButton::Left);
                }
            }
            PaletteCmd::CompressArchive => {
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    self.handle_hit_action(HitAction::CompressOpenModal(paths), win, Modifiers::default(), MouseButton::Left);
                }
            }
            PaletteCmd::SelectByPattern => self.handle_hit_action(HitAction::SelectPatternOpen, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::ComparePanesToggle => self.handle_hit_action(HitAction::ComparePanesToggle, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::ResetColumnWidths => self.handle_hit_action(HitAction::ColHeaderResetWidths, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::PreviewToggleMarkdownRaw => self.handle_hit_action(HitAction::PreviewToggleMarkdownRaw, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::PreviewToggleHex => self.handle_hit_action(HitAction::PreviewToggleHex, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::PreviewCycleHashAlgo => self.handle_hit_action(HitAction::PreviewCycleHashAlgo, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::GitSubmodules => self.handle_hit_action(HitAction::GitSubmodulesOpen, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::GitBlame => {
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    self.handle_hit_action(HitAction::GitBlameOpen(p), win, Modifiers::default(), MouseButton::Left);
                }
            }
            PaletteCmd::GitInteractiveRebase => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let onto = self.active_pane().git_tree.selected_sha.clone().unwrap_or_else(|| "HEAD~5".into());
                    self.handle_hit_action(HitAction::GitInteractiveRebaseOpen { repo_root: root, onto_sha: onto }, win, Modifiers::default(), MouseButton::Left);
                }
            }
            PaletteCmd::DiffSearch => self.handle_hit_action(HitAction::DiffSearchOpen, win, Modifiers::default(), MouseButton::Left),
            PaletteCmd::GitToggleMode => {
                self.handle_hit_action(HitAction::StatusGitToggleMode, win, Modifiers::default(), MouseButton::Left);
            }
            PaletteCmd::GitBranchesMenu => {
                self.handle_hit_action(HitAction::StatusGitBranchMenu, win, Modifiers::default(), MouseButton::Right);
            }
            PaletteCmd::GitPull => self.run_git_on_active(|root| GitCommand::Pull { repo_root: root }, "Pulling..."),
            PaletteCmd::GitPush => self.run_git_on_active(|root| GitCommand::Push { repo_root: root }, "Pushing..."),
            PaletteCmd::GitFetch => self.run_git_on_active(|root| GitCommand::Fetch { repo_root: root }, "Fetching..."),
            PaletteCmd::GitStageAll => {
                self.run_git_on_active(|root| GitCommand::Stage { repo_root: root, paths: vec![PathBuf::from(".")] }, "Staging changes...");
            }
            PaletteCmd::GitCommit => self.open_git_commit_modal(),
            PaletteCmd::GitResolveConflicts => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    self.open_git_conflict_modal(root, None);
                } else {
                    self.show_toast("Open a Git repository first");
                }
            }
            PaletteCmd::GitOperationContinue => {
                self.run_git_on_active(|root| GitCommand::OperationContinue { repo_root: root }, "Continuing...");
            }
            PaletteCmd::GitOperationAbort => {
                self.run_git_on_active(|root| GitCommand::OperationAbort { repo_root: root }, "Aborting...");
            }
            PaletteCmd::GitOperationSkip => {
                self.run_git_on_active(|root| GitCommand::OperationSkip { repo_root: root }, "Skipping commit...");
            }
            PaletteCmd::GitClone => {
                let mut url_input = TextInput::new("https://github.com/user/repo.git");
                url_input.focus(false);
                self.active_modal = Some(ActiveModal::GitClone {
                    url_input,
                    dest_dir: self.active_pane().dir.clone(),
                });
                self.focus = FocusField::Modal;
            }
            PaletteCmd::GoHome => self.load_home_view(self.active_pane_idx, true),
            PaletteCmd::GoDesktop => self.navigate_to(self.active_pane_idx, self.places.desktop.clone(), true),
            PaletteCmd::GoDownloads => self.navigate_to(self.active_pane_idx, self.places.downloads.clone(), true),
            PaletteCmd::GoDocuments => self.navigate_to(self.active_pane_idx, self.places.documents.clone(), true),
            PaletteCmd::GoPictures => self.navigate_to(self.active_pane_idx, self.places.pictures.clone(), true),
            PaletteCmd::GoRecycleBin => self.load_recycle_bin_view(self.active_pane_idx, true),
            PaletteCmd::GoCloudDrives => self.load_cloud_view(self.active_pane_idx, true),
            PaletteCmd::GoNetwork => self.load_network_view(self.active_pane_idx, None),
            PaletteCmd::OpenOnboarding => self.open_onboarding_modal(),
        }
    }

    pub(crate) fn open_onboarding_modal(&mut self) {
        self.active_menu = None;
        self.blur_text_inputs();
        let win_e_replaced = if self.settings.setup_prompted {
            ops::is_win_e_explorer_replaced()
        } else {
            false
        };
        self.active_modal = Some(build_initial_setup_modal(&self.settings, win_e_replaced));
        self.focus = FocusField::Modal;
    }

    fn git_toast_key(root: &Path) -> String {
        format!("git:{}", root.to_string_lossy().to_ascii_lowercase())
    }

    fn open_git_commit_modal(&mut self) {
        self.active_menu = None;
        let Some(g) = self.active_pane().git.clone() else {
            self.show_toast("Not inside a Git repository");
            return;
        };
        let mut input = TextInput::new("Summary (required)");
        input.focus(false);
        let mut desc_input = TextInput::new("Description (optional)");
        desc_input.multiline = true;
        let mut amend = false;
        if let Some((ref d_root, ref d_sum, ref d_desc, d_amend)) = self.pending_commit_draft {
            if *d_root == g.root {
                input.set_text(d_sum, false);
                desc_input.set_text(d_desc, false);
                amend = d_amend;
            }
        }
        let unstaged_count = g.modified_count + g.untracked_count;
        let stage_all = g.staged_count == 0 && unstaged_count > 0;
        self.active_modal = Some(ActiveModal::GitCommit {
            repo_root: g.root,
            input,
            desc_input,
            active_field: 0,
            stage_all,
            amend,
            staged_count: g.staged_count,
            unstaged_count,
        });
        self.focus = FocusField::Modal;
    }

    fn run_git_on_active(&mut self, build: impl FnOnce(PathBuf) -> GitCommand, toast_msg: &str) {
        let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) else {
            self.show_toast("Not inside a Git repository");
            return;
        };
        let tkey = Self::git_toast_key(&root);
        let _ = self.git.tx.send(build(root));
        self.show_toast_keyed(tkey, ToastKind::Loading, toast_msg);
    }

    fn set_view_mode(&mut self, mode: ViewMode) {
        let idx = self.active_pane_idx;
        self.panes[idx].view_mode = mode;
        if mode == ViewMode::Columns {
            self.rebuild_miller_columns(idx);
        }
        self.persist_pane_folder_view(idx);
        self.apply_filter_and_sort(idx);
    }

    fn handle_hit_action(&mut self, action: HitAction, win: &Window, mods: Modifiers, button: MouseButton) {
        match action {
            HitAction::Noop => {}
            HitAction::CaptionDrag | HitAction::ToolbarBackground => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::ToolbarContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                    });
                }
            }
            HitAction::SidebarBackground => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::SidebarContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        item_id: None,
                        show_more: false,
                    });
                } else if !mods.ctrl && !mods.shift {
                    self.clear_active_selection();
                    self.close_batch_rename();
                    self.focus = FocusField::Pane(self.active_pane_idx);
                }
            }
            HitAction::SidebarToggle => self.toggle_sidebar(win),
            HitAction::SidebarSelect(id) => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::SidebarContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        item_id: Some(id),
                        show_more: false,
                    });
                    return;
                }
                let target = self
                    .sidebar_groups
                    .iter()
                    .flat_map(|(_, items)| items.iter())
                    .find(|i| i.id == id)
                    .map(|i| i.target.clone());
                self.active_menu = None;
                if let Some(t) = target {
                    match t {
                        SidebarTarget::Path(p) if button == MouseButton::Middle => {
                            self.open_path_in_new_tab(p);
                            return;
                        }
                        SidebarTarget::Home => {
                            self.active_nav = id;
                            self.load_home_view(self.active_pane_idx, true);
                        }
                        SidebarTarget::Path(p) => {
                            self.active_nav = id;
                            self.navigate_to(self.active_pane_idx, p, true);
                        }
                        SidebarTarget::Tag(tag) => {
                            self.active_nav = id;
                            self.load_tag_view(tag);
                        }
                        SidebarTarget::RecycleBin => {
                            self.active_nav = id;
                            self.load_recycle_bin_view(self.active_pane_idx, true);
                        }
                        SidebarTarget::CloudRoot => {
                            self.active_nav = id;
                            self.load_cloud_view(self.active_pane_idx, true);
                        }
                        SidebarTarget::LaunchCloud { name, provider, exe } => {
                            self.active_nav = id;
                            self.launch_cloud_client(name, provider, exe);
                        }
                        SidebarTarget::Network => {
                            self.active_nav = id;
                            self.load_network_view(self.active_pane_idx, None);
                        }
                    }
                }
            }
            HitAction::TabActivate(id) => {
                if button == MouseButton::Middle {
                    self.handle_hit_action(HitAction::TabClose(id), win, mods, MouseButton::Left);
                    return;
                }
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::TabContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        tab_id: id,
                    });
                    return;
                }
                if button == MouseButton::Left {
                    self.tab_drag = Some(TabDragState {
                        tab_id: id,
                        start_x: self.mouse_x,
                        start_y: self.mouse_y,
                        cur_x: self.mouse_x,
                        cur_y: self.mouse_y,
                        active: false,
                        insert_idx: None,
                        tearoff: false,
                    });
                }
                if self.active_tab_id != id {
                    self.save_active_pane_to_tab();
                    self.active_tab_id = id;
                    if let Some(tab) = self.active_tab().cloned() {
                        self.restore_tab_to_pane(tab, 0);
                    }
                }
            }
            HitAction::TabClose(id) => {
                self.active_menu = None;
                if self.tabs.len() <= 1 {
                    return;
                }
                if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
                    let was_active = self.tabs[pos].id == self.active_tab_id;
                    self.tabs.remove(pos);
                    if was_active {
                        let next = self.tabs[pos.min(self.tabs.len() - 1)].clone();
                        self.active_tab_id = next.id;
                        self.restore_tab_to_pane(next, 0);
                    }
                }
            }
            HitAction::TabNew => {
                self.active_menu = None;
                self.save_active_pane_to_tab();
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let dir = self.places.home.clone();
                self.tabs.push(TabState {
                    id,
                    title: "Home".into(),
                    dir,
                    active_tag_view: None,
                    is_home_view: true,
                    is_recycle_view: false,
                    is_network_view: false,
                    is_cloud_view: false,
                    network_container: None,
                    ftp: None,
                    archive: None,
                    view_mode: preset_to_view_mode(self.settings.default_view_mode),
                    sort_by: SortBy::Name,
                    sort_asc: true,
                    group_by: GroupBy::None,
                    git_mode: false,
                    scroll_y: 0.0,
                    search_query: String::new(),
                    back: Vec::new(),
                    forward: Vec::new(),
                });
                self.active_tab_id = id;
                self.load_home_view(0, false);
                if self.settings.open_tabs_in_dual_pane {
                    self.dual_pane = true;
                    self.load_home_view(1, false);
                    self.relayout(win);
                }
            }
            HitAction::WinMinimize => win.minimize(),
            HitAction::WinMaximize => {
                win.toggle_maximize();
                self.is_maximized = win.is_maximized();
            }
            HitAction::WinClose => win.close(),
            HitAction::NavBack => {
                if button == MouseButton::Right {
                    self.open_nav_history_menu(false);
                } else {
                    self.navigate_back();
                }
            }
            HitAction::NavForward => {
                if button == MouseButton::Right {
                    self.open_nav_history_menu(true);
                } else {
                    self.navigate_forward();
                }
            }
            HitAction::NavUp => self.execute_palette_cmd(PaletteCmd::GoParentFolder, win),
            HitAction::NavHistoryMenu { forward } => self.open_nav_history_menu(forward),
            HitAction::HistoryJump { pane_id, forward, steps } => {
                self.active_menu = None;
                for _ in 0..steps {
                    self.active_pane_idx = pane_id;
                    if forward {
                        self.navigate_forward();
                    } else {
                        self.navigate_back();
                    }
                }
            }
            HitAction::BreadcrumbChev(seg_idx) => {
                let segs = self.active_breadcrumb_segments();
                if let Some((_, parent_dir)) = segs.get(seg_idx) {
                    if parent_dir.is_dir() {
                        let mut siblings = Vec::new();
                        if let Ok(rd) = std::fs::read_dir(parent_dir) {
                            for ent in rd.filter_map(|e| e.ok()).take(200) {
                                if ent.file_type().is_ok_and(|t| t.is_dir()) {
                                    siblings.push((ent.file_name().to_string_lossy().into_owned(), ent.path()));
                                }
                            }
                        }
                        siblings.sort_by(|a, b| cmp_ascii_ci(&a.0, &b.0));
                        siblings.truncate(40);
                        if !siblings.is_empty() {
                            self.active_menu = Some(ActiveMenu::BreadcrumbSiblings {
                                x: self.mouse_x.max(self.layout.address_bar.x),
                                y: self.layout.address_bar.y + self.layout.address_bar.h + 4.0,
                                parent_dir: parent_dir.clone(),
                                siblings,
                                scroll: 0,
                            });
                        }
                    }
                }
            }
            HitAction::AddressSuggestionClick(idx) => {
                let picked = if let Some(ActiveMenu::AddressAutocomplete { ref suggestions, .. }) = self.active_menu {
                    suggestions.get(idx).map(|(_, p)| p.clone())
                } else {
                    None
                };
                self.active_menu = None;
                self.path_input.blur();
                self.focus = FocusField::Pane(self.active_pane_idx);
                if let Some(p) = picked {
                    let pane_idx = self.active_pane_idx;
                    self.navigate_to(pane_idx, p, true);
                }
            }
            HitAction::NewWindow => {
                let target = self.pane_launch_target(self.active_pane_idx);
                platform::spawn_in_process_app_window("Velum", 1220, 760, move |w| {
                    VelumApp::new_with_opts(w, target, true)
                });
            }
            HitAction::TearOffTab(tab_id) => {
                if self.tabs.iter().any(|t| t.id == tab_id) {
                    let target = self.tab_launch_target_by_id(tab_id);
                    platform::spawn_in_process_app_window("Velum", 1220, 760, move |w| {
                        VelumApp::new_with_opts(w, target, true)
                    });
                    if self.tabs.len() > 1 {
                        self.handle_hit_action(HitAction::TabClose(tab_id), win, mods, MouseButton::Left);
                    }
                }
            }
            HitAction::NavRefresh => {
                self.active_menu = None;
                self.refresh_cloud_drives();
                self.request_cloud_usage(true);
                self.refresh_active_pane();
            }
            HitAction::LaunchCloud { name, provider, exe } => {
                self.active_menu = None;
                self.launch_cloud_client(name, provider, exe);
            }
            HitAction::BreadcrumbSegment(seg_idx) => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::AddressContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        editing: false,
                    });
                    return;
                }
                if self.active_pane().is_home_view {
                    self.load_home_view(self.active_pane_idx, false);
                } else if self.active_pane().is_recycle_view {
                    self.load_recycle_bin_view(self.active_pane_idx, false);
                } else if self.active_pane().is_cloud_view {
                    self.load_cloud_view(self.active_pane_idx, false);
                } else if let Some(mut loc) = self.active_pane().ftp.clone() {
                    let segs = loc.breadcrumb_segments();
                    if let Some((_, rem)) = segs.get(seg_idx) {
                        loc.remote_path = rem.clone();
                        let idx = self.active_pane_idx;
                        self.navigate_ftp(idx, loc, true);
                    }
                } else if self.active_pane().is_network_view {
                    if seg_idx == 0 {
                        self.load_network_view(self.active_pane_idx, None);
                    }
                } else {
                    let segs = self.active_breadcrumb_segments();
                    if let Some((_, p)) = segs.get(seg_idx) {
                        if let Some(arc) = crate::fs::archive::ArchiveLocation::parse_history(p) {
                            let idx = self.active_pane_idx;
                            self.navigate_archive(idx, arc, true);
                        } else if button == MouseButton::Middle {
                            self.open_path_in_new_tab(p.clone());
                        } else {
                            let idx = self.active_pane_idx;
                            self.navigate_to(idx, p.clone(), true);
                        }
                    }
                }
            }
            HitAction::AddressBarEdit => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::AddressContext {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        editing: self.focus == FocusField::PathInput,
                    });
                    return;
                }
                self.active_menu = None;
                if self.focus == FocusField::PathInput {
                    if let Some(ref gfx) = self.gfx {
                        let ar = crate::gfx::Rect::new(
                            self.layout.address_bar.x + 8.0,
                            self.layout.address_bar.y,
                            (self.layout.address_bar.w - 16.0).max(20.0),
                            self.layout.address_bar.h,
                        );
                        self.path_input.on_mouse_down(gfx, FontKey::Ui12, ar, self.mouse_x, mods);
                    }
                } else {
                    let text = self
                        .active_pane()
                        .ftp
                        .as_ref()
                        .map(|f| f.display_url())
                        .or_else(|| self.active_pane().archive.as_ref().map(|a| a.display_url()))
                        .unwrap_or_else(|| self.active_pane().dir.to_string_lossy().to_string());
                    self.path_input.set_text(text, true);
                    self.path_input.focus(true);
                    self.focus = FocusField::PathInput;
                }
            }
            HitAction::CopyCurrentPath => {
                self.active_menu = None;
                let s = self
                    .active_pane()
                    .ftp
                    .as_ref()
                    .map(|f| f.display_url())
                    .or_else(|| self.active_pane().archive.as_ref().map(|a| a.display_url()))
                    .unwrap_or_else(|| self.active_pane().dir.to_string_lossy().to_string());
                platform::set_clipboard_text(&s);
                self.show_toast("Path copied to clipboard");
            }
            HitAction::AddressCutText => {
                self.active_menu = None;
                if let Some((s, e)) = self.path_input.selection_range() {
                    let slice = self.path_input.text[s..e].to_string();
                    platform::set_clipboard_text(&slice);
                    self.path_input.insert_str("");
                    self.update_address_autocomplete();
                }
            }
            HitAction::AddressCopyText => {
                self.active_menu = None;
                if let Some((s, e)) = self.path_input.selection_range() {
                    let slice = self.path_input.text[s..e].to_string();
                    platform::set_clipboard_text(&slice);
                }
            }
            HitAction::AddressSelectAll => {
                self.active_menu = None;
                self.focus = FocusField::PathInput;
                self.path_input.focus(true);
            }
            HitAction::AddressPasteText => {
                self.active_menu = None;
                if let Some(clip) = platform::get_clipboard_text_or_single_path(1_048_576) {
                    let clean: String = clip.chars().filter(|c| *c != '\r' && *c != '\n').collect();
                    if !clean.is_empty() {
                        if self.focus != FocusField::PathInput {
                            self.path_input.set_text("", false);
                            self.focus = FocusField::PathInput;
                        }
                        self.path_input.insert_str(&clean);
                        self.update_address_autocomplete();
                    }
                }
            }
            HitAction::AddressPasteAndGo => {
                self.active_menu = None;
                if let Some(clip) = platform::get_clipboard_text_or_single_path(1_048_576) {
                    let raw = clip
                        .chars()
                        .collect::<String>();
                    self.path_input.blur();
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    self.navigate_address_string(raw);
                }
            }
            HitAction::SearchBoxClick => {
                if button != MouseButton::Left {
                    return;
                }
                self.focus = FocusField::SearchInput;
                if let Some(ref gfx) = self.gfx {
                    self.search_input.on_mouse_down(
                        gfx,
                        FontKey::Ui115,
                        crate::gfx::Rect::new(self.layout.search_box.x + 25.0, self.layout.search_box.y, self.layout.search_box.w - 32.0, self.layout.search_box.h),
                        self.mouse_x,
                        mods,
                    );
                }
            }
            HitAction::ToolbarNewMenu => {
                self.ensure_shell_new_icons();
                let anchor = if self.anchor_new.w > 1.0 { self.anchor_new } else { self.anchor_more };
                self.active_menu = match self.active_menu {
                    Some(ActiveMenu::New { .. }) => None,
                    _ => Some(ActiveMenu::New { anchor }),
                };
            }
            HitAction::ToolbarSortMenu => {
                let anchor = if self.anchor_sort.w > 1.0 { self.anchor_sort } else { self.anchor_more };
                self.active_menu = match self.active_menu {
                    Some(ActiveMenu::Sort { .. }) => None,
                    _ => Some(ActiveMenu::Sort { anchor }),
                };
            }
            HitAction::ToolbarViewMenu => {
                let anchor = if self.anchor_view.w > 1.0 { self.anchor_view } else { self.anchor_more };
                self.active_menu = match self.active_menu {
                    Some(ActiveMenu::View { .. }) => None,
                    _ => Some(ActiveMenu::View { anchor }),
                };
            }
            HitAction::ToolbarMoreMenu => {
                self.active_menu = match self.active_menu {
                    Some(ActiveMenu::More { .. }) => None,
                    _ => Some(ActiveMenu::More { anchor: self.anchor_more }),
                };
            }
            HitAction::ToolbarCut => self.copy_selected_to_clipboard(true),
            HitAction::ToolbarCopy => self.copy_selected_to_clipboard(false),
            HitAction::ToolbarPaste => self.paste_from_clipboard(),
            HitAction::ToolbarRename => self.begin_rename(),
            HitAction::ToolbarShare => {
                let paths = self.selected_paths();
                if let Some(p) = paths.first() {
                    platform::set_clipboard_text(&p.to_string_lossy());
                    self.show_toast("Path copied to clipboard");
                }
            }
            HitAction::ToolbarDelete => self.delete_selected(mods.shift),
            HitAction::ToolbarExtract => {
                let target = if let Some(ref arc) = self.active_pane().archive {
                    Some(arc.archive_path.clone())
                } else {
                    self.active_pane()
                        .primary_selected
                        .as_ref()
                        .filter(|p| crate::fs::archive::is_extractable_archive(p))
                        .cloned()
                };
                if let Some(target) = target {
                    let anchor = if self.anchor_extract.w > 1.0 {
                        self.anchor_extract
                    } else {
                        self.anchor_more
                    };
                    self.active_menu = match self.active_menu {
                        Some(ActiveMenu::Extract { .. }) => None,
                        _ => Some(ActiveMenu::Extract { anchor, target }),
                    };
                } else {
                    self.show_toast("Select an archive first");
                }
            }
            HitAction::ToolbarSplitMenu => {
                let anchor = if self.anchor_split.w > 1.0 { self.anchor_split } else { self.anchor_more };
                self.active_menu = match self.active_menu {
                    Some(ActiveMenu::SplitPane { .. }) => None,
                    _ => Some(ActiveMenu::SplitPane { anchor }),
                };
            }
            HitAction::ToolbarDualPane => self.toggle_dual_pane(win),
            HitAction::ToolbarTerminal => {
                let d = self.active_pane().dir.clone();
                self.open_terminal_in(&d);
            }
            HitAction::ToolbarPreviewToggle => {
                self.preview_open = !self.preview_open;
                self.relayout(win);
                self.trigger_preview_for_selection();
            }
            HitAction::ToolbarThemeToggle => self.toggle_mica_theme(win),
            HitAction::ToolbarRestoreRecycle | HitAction::CtxRestoreRecycle => {
                self.active_menu = None;
                let paths = self.selected_paths();
                if paths.is_empty() {
                    self.show_toast("Select item(s) to restore");
                } else {
                    self.show_toast(format!("Restoring {} item(s)...", paths.len()));
                    self.fs.request_restore_recycle(Some(paths));
                }
            }
            HitAction::ToolbarRestoreAllRecycle => {
                self.active_menu = None;
                self.active_modal = Some(ActiveModal::Confirm {
                    title: "Restore all items?".into(),
                    message: "Restore every item in the Recycle Bin back to its original location?".into(),
                    confirm_label: "Restore all",
                    danger: false,
                    action: ConfirmAction::RestoreAllRecycle,
                });
                self.focus = FocusField::Modal;
            }
            HitAction::ToolbarRecycleProperties => {
                self.active_menu = None;
                let stats = ops::query_recycle_bin_stats();
                self.active_modal = Some(ActiveModal::RecycleProperties { stats });
                self.focus = FocusField::Modal;
            }
            HitAction::ToolbarEmptyRecycle => {
                self.active_menu = None;
                self.request_empty_recycle_bin();
            }
            HitAction::SplitDividerDrag => {
                if button == MouseButton::Left {
                    self.resizing_split = true;
                }
            }
            HitAction::SplitPaneActivate(pid) => {
                if self.active_pane_idx != pid {
                    let prev_q = self.search_input.text.clone();
                    self.panes[self.active_pane_idx].search_query = prev_q;
                    self.active_pane_idx = pid;
                    let next_q = self.panes[pid].search_query.clone();
                    self.search_input.set_text(next_q, false);
                }
                self.focus = FocusField::Pane(pid);
            }
            HitAction::ScrollbarDrag {
                target,
                track_rect,
                thumb_span,
                content_h,
                view_h,
            } => {
                if button != MouseButton::Left {
                    return;
                }
                let max_scroll = (content_h - view_h).max(0.0);
                if max_scroll <= 0.0 {
                    return;
                }
                let is_horiz = matches!(target, ScrollTarget::MillerHoriz(_));
                let cur_scroll = match target {
                    ScrollTarget::PaneVertical(pid) => self.panes.get(pid).map(|p| p.scroll_y).unwrap_or(0.0),
                    ScrollTarget::MillerCol(pid, cid) => self.panes.get(pid).and_then(|p| p.miller_cols.get(cid)).map(|c| c.scroll_y).unwrap_or(0.0),
                    ScrollTarget::MillerHoriz(pid) => self.panes.get(pid).map(|p| p.miller_scroll_x).unwrap_or(0.0),
                    ScrollTarget::Sidebar => self.sidebar_scroll_y,
                    ScrollTarget::PreviewDiff => self.preview.diff_scroll_y,
                    ScrollTarget::PreviewPdf => self.preview.pdf_scroll_y,
                    ScrollTarget::GitGraph(pid) => self.panes.get(pid).map(|p| p.git_tree.graph_scroll_y).unwrap_or(0.0),
                    ScrollTarget::GitCommitDiff(pid) => self.panes.get(pid).map(|p| p.git_tree.diff_scroll_y).unwrap_or(0.0),
                    ScrollTarget::GitWorkingDiff(pid) => self.panes.get(pid).map(|p| p.git_tree.working_scroll_y).unwrap_or(0.0),
                    ScrollTarget::SettingsModal => match self.active_modal {
                        Some(ActiveModal::Settings { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::ExtractModal => match self.active_modal {
                        Some(ActiveModal::ExtractTo { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::GitConflictModal => match self.active_modal {
                        Some(ActiveModal::GitConflict { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::PermissionsModal => match self.active_modal {
                        Some(ActiveModal::Permissions { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::GitBlameModal => match self.active_modal {
                        Some(ActiveModal::GitBlame { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::GitRebaseModal => match self.active_modal {
                        Some(ActiveModal::GitInteractiveRebase { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::SubmodulesModal => match self.active_modal {
                        Some(ActiveModal::Submodules { scroll_y, .. }) => scroll_y,
                        _ => 0.0,
                    },
                    ScrollTarget::CommandPalette => match self.active_modal {
                        Some(ActiveModal::CommandPalette { scroll_offset, .. }) => scroll_offset as f32 * 36.0,
                        _ => 0.0,
                    },
                };
                let track_span = if is_horiz { track_rect.w } else { track_rect.h };
                let track_start = if is_horiz { track_rect.x } else { track_rect.y };
                let ptr = if is_horiz { self.mouse_x } else { self.mouse_y };
                let cur_prog = (cur_scroll / max_scroll).clamp(0.0, 1.0);
                let thumb_start = track_start + cur_prog * (track_span - thumb_span).max(0.0);
                let grab_offset = if ptr >= thumb_start && ptr <= thumb_start + thumb_span {
                    ptr - thumb_start
                } else {
                    thumb_span * 0.5
                };
                let drag = ScrollbarDragState {
                    target,
                    track_rect,
                    thumb_span,
                    grab_offset,
                    content_h,
                    view_h,
                };
                self.scrollbar_drag = Some(drag);
                self.scroll_active_at = Some(Instant::now());
                self.apply_scrollbar_drag(drag, self.mouse_x, self.mouse_y);
                win.set_capture();
            }
            HitAction::SplitPaneClose(pid) => {
                self.close_split_pane(pid, win);
            }
            HitAction::HomeToggleSection(sec) => {
                if button == MouseButton::Left {
                    let pane = self.active_pane_mut();
                    match sec {
                        0 => pane.home_qa_collapsed = !pane.home_qa_collapsed,
                        1 => pane.home_drives_collapsed = !pane.home_drives_collapsed,
                        _ => pane.home_recent_collapsed = !pane.home_recent_collapsed,
                    }
                }
            }
            HitAction::ToggleDateGroup { pane_id, group } => {
                if button == MouseButton::Left {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if !pane.collapsed_groups.remove(&group) {
                            pane.collapsed_groups.insert(group);
                        }
                    }
                }
            }
            HitAction::SortColumnHeader(field) => {
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::ListColumnMenu {
                        x: self.mouse_x,
                        y: self.mouse_y,
                    });
                    return;
                }
                let idx = self.active_pane_idx;
                if self.panes[idx].sort_by == field {
                    self.panes[idx].sort_asc = !self.panes[idx].sort_asc;
                } else {
                    self.panes[idx].sort_by = field;
                    self.panes[idx].sort_asc = field != SortBy::Modified;
                }
                self.persist_pane_folder_view(idx);
                if self.panes[idx].is_search_mode {
                    let sb = self.panes[idx].sort_by;
                    let asc = self.panes[idx].sort_asc;
                    let folders_first = self.settings.folders_first;
                    let natural_sort = self.settings.natural_sort;
                    sort_entries_configured(
                        &mut self.panes[idx].visible_entries,
                        sb,
                        asc,
                        GroupBy::None,
                        folders_first,
                        natural_sort,
                        &self.folder_sizes,
                    );
                } else {
                    self.apply_filter_and_sort(idx);
                }
            }
            HitAction::PaneBackground(pane_id) => {
                self.set_active_pane(pane_id);
                self.focus = FocusField::Pane(pane_id);
                self.panes[pane_id].home_selected = None;
                if button == MouseButton::Right {
                    self.panes[pane_id].selected.clear();
                    self.panes[pane_id].primary_selected = None;
                    if self.panes[pane_id].is_home_view {
                        self.active_menu = Some(ActiveMenu::HomeContext {
                            x: self.mouse_x,
                            y: self.mouse_y,
                            pane_id,
                            path: None,
                            is_drive: false,
                            is_recent: false,
                            show_more: false,
                        });
                    } else {
                        self.active_menu = Some(ActiveMenu::Context {
                            x: self.mouse_x,
                            y: self.mouse_y,
                            pane_id,
                            show_more: false,
                            show_new_sub: false,
                            show_extract_sub: false,
                        });
                    }
                } else if !mods.ctrl && !mods.shift {
                    self.panes[pane_id].selected.clear();
                    self.panes[pane_id].primary_selected = None;
                    self.close_batch_rename();
                    self.marquee = Some(MarqueeState {
                        pane_id,
                        start_x: self.mouse_x,
                        start_y: self.mouse_y,
                        cur_x: self.mouse_x,
                        cur_y: self.mouse_y,
                        active: false,
                    });
                }
            }
            HitAction::HomeItem { pane_id, path } => {
                if button == MouseButton::Middle && path.is_dir() {
                    self.open_path_in_new_tab(path);
                    return;
                }
                self.set_active_pane(pane_id);
                self.focus = FocusField::Pane(pane_id);
                self.panes[pane_id].selected.clear();
                self.panes[pane_id].primary_selected = None;
                self.panes[pane_id].home_selected = Some(path.clone());
                if button == MouseButton::Right {
                    let is_drive = self.panes[pane_id]
                        .home_drives
                        .iter()
                        .any(|d| d.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
                    if mods.shift {
                        let pt = client_to_screen(self.hwnd, self.mouse_x * win.scale(), self.mouse_y * win.scale());
                        ops::show_native_context_menu(self.hwnd, &path, pt);
                    } else {
                        self.active_menu = Some(ActiveMenu::HomeContext {
                            x: self.mouse_x,
                            y: self.mouse_y,
                            pane_id,
                            path: Some(path),
                            is_drive,
                            is_recent: false,
                            show_more: false,
                        });
                    }
                }
            }
            HitAction::FileRow { pane_id, idx } => {
                if button == MouseButton::Middle {
                    if let Some(p) = self.panes[pane_id]
                        .visible_entries
                        .get(idx)
                        .filter(|e| e.is_dir)
                        .map(|e| e.path.clone())
                    {
                        self.open_path_in_new_tab(p);
                    }
                    return;
                }
                self.panes[pane_id].home_selected = None;
                self.set_active_pane(pane_id);
                self.focus = FocusField::Pane(pane_id);
                if button == MouseButton::Right {
                    let path = self.panes[pane_id].visible_entries.get(idx).map(|e| e.path.clone());
                    if let Some(p) = path {
                        if !self.panes[pane_id].selected.contains(&p) {
                            self.select_index(pane_id, idx, Modifiers::default());
                        }
                    }
                    if mods.shift {
                        if let Some(p) = self.panes[pane_id].primary_selected.clone() {
                            let pt = client_to_screen(self.hwnd, self.mouse_x * win.scale(), self.mouse_y * win.scale());
                            ops::show_native_context_menu(self.hwnd, &p, pt);
                        }
                    } else if self.panes[pane_id].is_home_view {
                        let p = self.panes[pane_id].primary_selected.clone();
                        self.active_menu = Some(ActiveMenu::HomeContext {
                            x: self.mouse_x,
                            y: self.mouse_y,
                            pane_id,
                            path: p,
                            is_drive: false,
                            is_recent: true,
                            show_more: false,
                        });
                    } else {
                        self.active_menu = Some(ActiveMenu::Context {
                            x: self.mouse_x,
                            y: self.mouse_y,
                            pane_id,
                            show_more: false,
                            show_new_sub: false,
                            show_extract_sub: false,
                        });
                    }
                } else {
                    let clicked_selected = self.panes[pane_id]
                        .visible_entries
                        .get(idx)
                        .map(|e| self.panes[pane_id].selected.contains(&e.path))
                        .unwrap_or(false);
                    if !clicked_selected || mods.ctrl || mods.shift {
                        self.select_index(pane_id, idx, mods);
                        self.pending_reselect = None;
                    } else {
                        self.pending_reselect = Some((pane_id, idx));
                    }
                    if (!self.panes[pane_id].is_home_view || self.panes[pane_id].is_search_mode)
                        && !self.panes[pane_id].is_cloud_view
                        && !self.panes[pane_id].is_recycle_view
                        && !self.panes[pane_id].is_network_view
                        && self.panes[pane_id].ftp.is_none()
                    {
                        let paths = self.selected_paths();
                        if !paths.is_empty() {
                            let sel_set = &self.panes[pane_id].selected;
                            let archive_source = self.panes[pane_id].archive.as_ref().and_then(|loc| {
                                let rels: Vec<String> = self.panes[pane_id]
                                    .visible_entries
                                    .iter()
                                    .filter(|e| sel_set.contains(&e.path))
                                    .map(|e| e.display_rel.clone())
                                    .collect();
                                if rels.is_empty() {
                                    None
                                } else {
                                    Some((loc.archive_path.clone(), rels))
                                }
                            });
                            let primary_p = self.panes[pane_id].visible_entries.get(idx).map(|e| &e.path);
                            let mut items = Vec::with_capacity(3);
                            if let Some(pe) = self.panes[pane_id].visible_entries.get(idx) {
                                items.push(pe.clone());
                            }
                            for e in &self.panes[pane_id].visible_entries {
                                if items.len() >= 3 {
                                    break;
                                }
                                if self.panes[pane_id].selected.contains(&e.path) && Some(&e.path) != primary_p {
                                    items.push(e.clone());
                                }
                            }
                            self.file_drag = Some(FileDragState {
                                src_pane: pane_id,
                                paths,
                                items,
                                archive_source,
                                start_x: self.mouse_x,
                                start_y: self.mouse_y,
                                cur_x: self.mouse_x,
                                cur_y: self.mouse_y,
                                ctrl_held: mods.ctrl,
                                shift_held: mods.shift,
                                active: false,
                            });
                        }
                    }
                }
            }
            HitAction::MillerColBg { pane_id, col_idx } => {
                self.set_active_pane(pane_id);
                self.focus = FocusField::Pane(pane_id);
                self.panes[pane_id].miller_active_col = col_idx;
                if button == MouseButton::Right {
                    self.active_menu = Some(ActiveMenu::Context {
                        x: self.mouse_x,
                        y: self.mouse_y,
                        pane_id,
                        show_more: false,
                        show_new_sub: false,
                        show_extract_sub: false,
                    });
                } else if button == MouseButton::Left {
                    if !mods.ctrl && !mods.shift {
                        self.panes[pane_id].selected.clear();
                        self.panes[pane_id].primary_selected = None;
                        if let Some(col) = self.panes[pane_id].miller_cols.get_mut(col_idx) {
                            col.selected = None;
                        }
                    }
                    self.marquee = Some(MarqueeState {
                        pane_id,
                        start_x: self.mouse_x,
                        start_y: self.mouse_y,
                        cur_x: self.mouse_x,
                        cur_y: self.mouse_y,
                        active: false,
                    });
                }
            }
            HitAction::MillerRow { pane_id, col_idx, row_idx } => {
                if button == MouseButton::Middle {
                    if let Some(p) = self.panes[pane_id]
                        .miller_cols
                        .get(col_idx)
                        .and_then(|c| c.entries.get(row_idx))
                        .filter(|e| e.is_dir)
                        .map(|e| e.path.clone())
                    {
                        self.open_path_in_new_tab(p);
                    }
                    return;
                }
                self.set_active_pane(pane_id);
                self.focus = FocusField::Pane(pane_id);
                if let Some(entry) = self.panes[pane_id]
                    .miller_cols
                    .get(col_idx)
                    .and_then(|c| c.entries.get(row_idx))
                    .cloned()
                {
                    if button == MouseButton::Right {
                        self.panes[pane_id].miller_cols[col_idx].selected = Some(row_idx);
                        self.panes[pane_id].miller_active_col = col_idx;
                        if !self.panes[pane_id].selected.contains(&entry.path) {
                            self.panes[pane_id].selected.clear();
                            self.panes[pane_id].selected.insert(entry.path.clone());
                            self.panes[pane_id].primary_selected = Some(entry.path.clone());
                        }
                        if mods.shift {
                            if let Some(p) = self.panes[pane_id].primary_selected.clone() {
                                let pt = client_to_screen(self.hwnd, self.mouse_x * win.scale(), self.mouse_y * win.scale());
                                ops::show_native_context_menu(self.hwnd, &p, pt);
                            }
                        } else {
                            self.active_menu = Some(ActiveMenu::Context {
                                x: self.mouse_x,
                                y: self.mouse_y,
                                pane_id,
                                show_more: false,
                                show_new_sub: false,
                                show_extract_sub: false,
                            });
                        }
                        return;
                    }
                    self.panes[pane_id].miller_cols[col_idx].selected = Some(row_idx);
                    self.panes[pane_id].miller_active_col = col_idx;
                    let clicked_selected = self.panes[pane_id].selected.contains(&entry.path);
                    if mods.ctrl {
                        if !self.panes[pane_id].selected.remove(&entry.path) {
                            self.panes[pane_id].selected.insert(entry.path.clone());
                        }
                        self.panes[pane_id].primary_selected = Some(entry.path.clone());
                        self.pending_miller_open = None;
                    } else if !clicked_selected || mods.shift {
                        self.panes[pane_id].selected.clear();
                        self.panes[pane_id].selected.insert(entry.path.clone());
                        self.panes[pane_id].primary_selected = Some(entry.path.clone());
                        self.pending_miller_open = if !mods.shift { Some((pane_id, col_idx, row_idx)) } else { None };
                    } else {
                        self.pending_miller_open = Some((pane_id, col_idx, row_idx));
                    }
                    if (!self.panes[pane_id].is_home_view || self.panes[pane_id].is_search_mode)
                        && !self.panes[pane_id].is_cloud_view
                        && !self.panes[pane_id].is_recycle_view
                        && !self.panes[pane_id].is_network_view
                        && self.panes[pane_id].ftp.is_none()
                    {
                        let paths = self.selected_paths();
                        if !paths.is_empty() {
                            let mut items = Vec::with_capacity(3);
                            items.push(entry.clone());
                            if let Some(col) = self.panes[pane_id].miller_cols.get(col_idx) {
                                for e in &col.entries {
                                    if items.len() >= 3 {
                                        break;
                                    }
                                    if self.panes[pane_id].selected.contains(&e.path) && e.path != entry.path {
                                        items.push(e.clone());
                                    }
                                }
                            }
                            self.file_drag = Some(FileDragState {
                                src_pane: pane_id,
                                paths,
                                items,
                                archive_source: None,
                                start_x: self.mouse_x,
                                start_y: self.mouse_y,
                                cur_x: self.mouse_x,
                                cur_y: self.mouse_y,
                                ctrl_held: mods.ctrl,
                                shift_held: mods.shift,
                                active: false,
                            });
                        }
                    }
                }
            }
            HitAction::PreviewComputeHash(path) => {
                self.fs.request_multi_hash(path);
            }
            HitAction::PreviewCopyHash(hash) => {
                platform::set_clipboard_text(&hash);
                self.show_toast("Digest copied to clipboard");
            }
            HitAction::PreviewToggleMarkdownRaw => {
                self.preview.markdown_raw = !self.preview.markdown_raw;
            }
            HitAction::PreviewToggleHex => {
                if self.preview.hex_mode {
                    self.preview.hex_mode = false;
                    self.trigger_preview_for_selection();
                } else if let Some(p) = self.preview.path.clone() {
                    self.preview.hex_mode = true;
                    self.fs.request_hex_preview(p);
                }
            }
            HitAction::PreviewCycleHashAlgo => {
                self.preview.hash_algo = self.preview.hash_algo.next();
            }
            HitAction::PreviewToggleBlame => {
                if self.preview.show_blame {
                    self.preview.show_blame = false;
                } else if let Some(p) = self.preview.path.clone() {
                    self.preview.show_blame = true;
                    self.preview.show_git_diff = false;
                    if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                        self.preview.blame_loading = true;
                        let gid = self.preview.gen_id;
                        let _ = self.git.tx.send(GitCommand::LoadBlame {
                            gen_id: gid,
                            repo_root: root,
                            path: p,
                        });
                    } else {
                        self.preview.blame_loading = false;
                    }
                }
            }
            HitAction::AudioTogglePlayPause => {
                if let Some(p) = self.preview.path.clone() {
                    if let Some((pos, len, playing)) = platform::audio_preview_status() {
                        self.preview.audio_pos_ms = pos;
                        self.preview.audio_total_ms = len;
                        if playing {
                            platform::audio_preview_pause();
                            self.preview.audio_playing = false;
                        } else {
                            platform::audio_preview_resume();
                            self.preview.audio_playing = true;
                        }
                    } else {
                        match platform::audio_preview_play(&p) {
                            Ok(()) => {
                                self.preview.audio_playing = true;
                                if let Some((pos, len, _)) = platform::audio_preview_status() {
                                    self.preview.audio_pos_ms = pos;
                                    self.preview.audio_total_ms = len;
                                }
                            }
                            Err(e) => self.show_toast_kind(ToastKind::Error, e),
                        }
                    }
                }
            }
            HitAction::PreviewSetTag(path, tag) => {
                self.fs.tags.set(&path, tag);
                if tag.is_some() {
                    self.show_tags = true;
                }
                self.refresh_active_pane();
            }
            HitAction::ToastDismiss(id) => {
                self.toasts.retain(|t| t.id != id);
            }
            HitAction::ToastCopyError(id) => {
                if let Some(msg) = self.toasts.iter().find(|t| t.id == id).map(|t| t.message.clone()) {
                    platform::set_clipboard_text(&msg);
                    self.show_toast_kind(ToastKind::Success, "Error copied to clipboard");
                }
            }
            HitAction::ConfirmSubmit => {
                if let Some(ActiveModal::Confirm { action, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    self.execute_confirm_action(action, win);
                }
            }
            HitAction::StatusGitToggleMode => {
                if button == MouseButton::Right {
                    if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                        self.git_branch_scroll = 0;
                        let _ = self.git.tx.send(GitCommand::LoadBranches { repo_root: root });
                        self.active_menu = Some(ActiveMenu::GitBranch { anchor: self.anchor_git_branch });
                    }
                } else {
                    self.active_menu = None;
                    let idx = self.active_pane_idx;
                    self.panes[idx].git_mode = !self.panes[idx].git_mode;
                    if self.panes[idx].git_mode {
                        if self.panes[idx].view_mode.is_grid_like() || self.panes[idx].view_mode == ViewMode::Columns {
                            self.panes[idx].view_mode = ViewMode::Details;
                        }
                        if self.panes[idx]
                            .git
                            .as_ref()
                            .map(|g| g.commits.is_empty())
                            .unwrap_or(false)
                        {
                            let dir = self.panes[idx].dir.clone();
                            let visible_paths: Vec<PathBuf> = self.panes[idx]
                                .raw_entries
                                .iter()
                                .take(120)
                                .map(|e| e.path.clone())
                                .collect();
                            let g_gen = self.git.inspect_dir(idx, dir, visible_paths);
                            self.panes[idx].git_gen = g_gen;
                        }
                    } else {
                        self.panes[idx].git_tree_open = false;
                        if self.panes[idx].git_changes_only {
                            self.panes[idx].git_changes_only = false;
                            self.apply_filter_and_sort(idx);
                        }
                    }
                }
            }
            HitAction::StatusGitToggleTree => {
                self.active_menu = None;
                self.diff_sel = DiffSelectionState::default();
                let idx = self.active_pane_idx;
                if self.panes[idx].git.is_some() {
                    self.panes[idx].git_mode = true;
                    let next = !self.panes[idx].git_tree_open;
                    self.panes[idx].git_tree_open = next;
                    if next {
                        if self.panes[idx].git_changes_only {
                            self.panes[idx].git_changes_only = false;
                            self.apply_filter_and_sort(idx);
                        }
                        self.request_git_history(idx);
                    }
                }
            }
            HitAction::StatusGitBranchMenu => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    self.git_branch_scroll = 0;
                    let _ = self.git.tx.send(GitCommand::LoadBranches { repo_root: root });
                    self.active_menu = Some(ActiveMenu::GitBranch { anchor: self.anchor_git_branch });
                }
            }
            HitAction::StatusGitFetch => self.run_git_on_active(|r| GitCommand::Fetch { repo_root: r }, "Fetching..."),
            HitAction::StatusGitPull => self.run_git_on_active(|r| GitCommand::Pull { repo_root: r }, "Pulling..."),
            HitAction::StatusGitPush => self.run_git_on_active(|r| GitCommand::Push { repo_root: r }, "Pushing..."),
            HitAction::StatusGitStageAll => {
                self.run_git_on_active(|r| GitCommand::Stage { repo_root: r, paths: vec![PathBuf::from(".")] }, "Staging changes...");
            }
            HitAction::StatusGitCommitModal => self.open_git_commit_modal(),
            HitAction::StatusGitChangesFilter(only) => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                let was_tree = self.panes[idx].git_tree_open;
                self.panes[idx].git_tree_open = false;
                if self.panes[idx].git_changes_only != only || was_tree {
                    self.panes[idx].git_changes_only = only;
                    if only {
                        self.panes[idx].git_tree.working_scroll_y = 0.0;
                        self.panes[idx].git_tree.working_target_scroll_y = 0.0;
                        self.request_working_diffs(idx);
                    }
                    self.panes[idx].scroll_y = 0.0;
                    self.panes[idx].target_scroll_y = 0.0;
                    self.apply_filter_and_sort(idx);
                }
            }
            HitAction::GitToggleStagePath(path) => {
                self.active_menu = None;
                let is_staged_only = self
                    .active_pane()
                    .git
                    .as_ref()
                    .is_some_and(|g| g.staged_paths.contains(&path) && !g.unstaged_paths.contains(&path));
                if is_staged_only {
                    let p = vec![path];
                    self.run_git_on_active(|r| GitCommand::Unstage { repo_root: r, paths: p.clone() }, "Unstaging...");
                } else {
                    let p = vec![path];
                    self.run_git_on_active(|r| GitCommand::Stage { repo_root: r, paths: p.clone() }, "Staging...");
                }
            }
            HitAction::GitStagePaths(paths) => {
                self.active_menu = None;
                if !paths.is_empty() {
                    self.run_git_on_active(|r| GitCommand::Stage { repo_root: r, paths: paths.clone() }, "Staging changes...");
                }
            }
            HitAction::GitUnstagePaths(paths) => {
                self.active_menu = None;
                if !paths.is_empty() {
                    self.run_git_on_active(|r| GitCommand::Unstage { repo_root: r, paths: paths.clone() }, "Unstaging changes...");
                }
            }
            HitAction::GitDiscardPaths(paths) => {
                self.active_menu = None;
                if !paths.is_empty() {
                    self.run_git_on_active(|r| GitCommand::Discard { repo_root: r, paths: paths.clone() }, "Discarding changes...");
                }
            }
            HitAction::GitStashPush => {
                self.active_menu = None;
                self.run_git_on_active(|r| GitCommand::StashPush { repo_root: r }, "Stashing changes...");
            }
            HitAction::GitStashPop => {
                self.active_menu = None;
                self.run_git_on_active(|r| GitCommand::StashPop { repo_root: r }, "Popping stash...");
            }
            HitAction::GitMergeBranch(branch) => {
                self.active_menu = None;
                let b = branch.clone();
                self.run_git_on_active(|r| GitCommand::Merge { repo_root: r, branch: b.clone() }, "Merging...");
            }
            HitAction::GitRebaseBranch(branch) => {
                self.active_menu = None;
                let b = branch.clone();
                self.run_git_on_active(|r| GitCommand::Rebase { repo_root: r, branch: b.clone() }, "Rebasing...");
            }
            HitAction::GitOperationContinue(root) => {
                self.active_menu = None;
                let _ = self.git.tx.send(GitCommand::OperationContinue { repo_root: root.clone() });
                self.show_toast_keyed(Self::git_toast_key(&root), ToastKind::Info, "Continuing...");
            }
            HitAction::GitOperationAbort(root) => {
                self.active_menu = None;
                let _ = self.git.tx.send(GitCommand::OperationAbort { repo_root: root.clone() });
                self.show_toast_keyed(Self::git_toast_key(&root), ToastKind::Info, "Aborting...");
            }
            HitAction::GitOperationSkip(root) => {
                self.active_menu = None;
                let _ = self.git.tx.send(GitCommand::OperationSkip { repo_root: root.clone() });
                self.show_toast_keyed(Self::git_toast_key(&root), ToastKind::Info, "Skipping commit...");
            }
            HitAction::GitOpenConflictModal { repo_root, path } => {
                self.active_menu = None;
                self.open_git_conflict_modal(repo_root, path);
            }
            HitAction::GitConflictSelectFile(path) => {
                if let Some(ActiveModal::GitConflict {
                    ref repo_root,
                    ref mut active_file,
                    ref mut data,
                    ref mut loading,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    *active_file = path.clone();
                    *data = None;
                    *loading = true;
                    *scroll_y = 0.0;
                    *target_scroll_y = 0.0;
                    self.conflict_load_gen = self.conflict_load_gen.wrapping_add(1);
                    let _ = self.git.tx.send(GitCommand::LoadConflict {
                        gen_id: self.conflict_load_gen,
                        repo_root: repo_root.clone(),
                        path,
                    });
                }
            }
            HitAction::GitConflictChunkChoice(idx, choice) => {
                if let Some(ActiveModal::GitConflict { data: Some(ref mut file), .. }) = self.active_modal {
                    if let Some(ch) = file.chunks.get_mut(idx) {
                        ch.choice = Some(choice);
                    }
                }
            }
            HitAction::GitConflictApplyAll(choice) => {
                if let Some(ActiveModal::GitConflict { data: Some(ref mut file), .. }) = self.active_modal {
                    for ch in &mut file.chunks {
                        ch.choice = Some(choice);
                    }
                }
            }
            HitAction::GitConflictSaveFile => {
                let payload = if let Some(ActiveModal::GitConflict { ref repo_root, ref active_file, data: Some(ref file), .. }) = self.active_modal {
                    if file.chunks.is_empty() || file.is_binary {
                        None
                    } else {
                        Some((repo_root.clone(), active_file.clone(), crate::git::build_resolved_conflict_bytes(file)))
                    }
                } else {
                    None
                };
                if let Some((repo_root, path, res)) = payload {
                    match res {
                        Ok(bytes) => {
                            let _ = self.git.tx.send(GitCommand::WriteConflictContent {
                                repo_root: repo_root.clone(),
                                path,
                                bytes,
                            });
                            self.show_toast_keyed(Self::git_toast_key(&repo_root), ToastKind::Info, "Saving conflict resolution...");
                        }
                        Err(e) => {
                            self.show_toast_kind(ToastKind::Error, e);
                        }
                    }
                }
            }
            HitAction::GitResolveFileChoice { repo_root, path, choice } => {
                self.active_menu = None;
                let _ = self.git.tx.send(GitCommand::ResolveConflictFile {
                    repo_root: repo_root.clone(),
                    path,
                    choice,
                });
                self.show_toast_keyed(Self::git_toast_key(&repo_root), ToastKind::Info, "Resolving conflict...");
            }
            HitAction::GitApplyDiffPatch { repo_root, path, action } => {
                self.active_menu = None;
                let _ = self.git.tx.send(GitCommand::ApplyDiffPatch {
                    repo_root: repo_root.clone(),
                    path,
                    action,
                });
            }
            HitAction::GitApplySelectedDiffLines { card_key, op } => {
                self.active_menu = None;
                if let Some((repo_root, path, from_staged_section, _, lines)) = self.diff_selection_patch_info(&card_key) {
                    self.diff_sel = DiffSelectionState::default();
                    let _ = self.git.tx.send(GitCommand::ApplyDiffPatch {
                        repo_root,
                        path,
                        action: crate::git::DiffPatchAction {
                            op,
                            from_staged_section,
                            target: crate::git::DiffPatchTarget::Lines { lines },
                        },
                    });
                }
            }
            HitAction::GitOpenRemote => {
                self.active_menu = None;
                if let Some(ref g) = self.active_pane().git {
                    if let Some(ref base) = g.remote_web_url {
                        let url = if g.branch.is_empty() || g.branch == "HEAD" || g.branch.starts_with("HEAD@") {
                            base.clone()
                        } else {
                            let enc_branch = g
                                .branch
                                .replace('%', "%25")
                                .replace(' ', "%20")
                                .replace('#', "%23")
                                .replace('?', "%3F");
                            if base.contains("gitlab.") {
                                format!("{base}/-/tree/{enc_branch}")
                            } else {
                                format!("{base}/tree/{enc_branch}")
                            }
                        };
                        ops::open_url(&url);
                    }
                }
            }
            HitAction::GitCopySha(sha) => {
                self.active_menu = None;
                platform::set_clipboard_text(&sha);
                self.show_toast(format!("Copied SHA {sha}"));
            }
            HitAction::GitTreeSelectCommit(sha) => {
                self.active_menu = None;
                self.diff_sel = DiffSelectionState::default();
                self.request_commit_detail(self.active_pane_idx, sha);
            }
            HitAction::GitTreeToggleFile(path) => {
                let now = Instant::now();
                let tree = &mut self.active_pane_mut().git_tree;
                let was_col = tree.collapsed_files.contains(&path);
                let now_col = if was_col {
                    tree.collapsed_files.remove(&path);
                    false
                } else {
                    tree.collapsed_files.insert(path.clone());
                    true
                };
                let anims_on = self.animations_enabled();
                if anims_on {
                    if let Some(sha) = self.active_pane().git_tree.selected_sha.as_ref() {
                        let key = format!("commit:{sha}\0{path}");
                        let tree = &mut self.active_pane_mut().git_tree;
                        let cur = tree
                            .collapse_anim
                            .get(&key)
                            .map(|a| a.value)
                            .unwrap_or(if was_col { 0.0 } else { 1.0 });
                        let target = if now_col { 0.0 } else { 1.0 };
                        tree.collapse_anim.insert(key, DiffCollapseAnim::start(now, cur, target));
                    }
                }
            }
            HitAction::GitTreeOpenCommitRemote(sha) => {
                self.active_menu = None;
                if let Some(ref g) = self.active_pane().git {
                    if let Some(ref base) = g.remote_web_url {
                        let url = if base.contains("gitlab.") {
                            format!("{base}/-/commit/{sha}")
                        } else if base.contains("bitbucket.") {
                            format!("{base}/commits/{sha}")
                        } else {
                            format!("{base}/commit/{sha}")
                        };
                        ops::open_url(&url);
                    }
                }
            }
            HitAction::GitTreeResize(kind) => {
                let mouse_x = self.mouse_x;
                let tree = &mut self.active_pane_mut().git_tree;
                let start_w = match kind {
                    crate::app::state::GitTreeResizeKind::GraphSplit => {
                        if tree.graph_split_w > 1.0 {
                            tree.graph_split_w
                        } else {
                            tree.graph_rect.w.max(120.0)
                        }
                    }
                    crate::app::state::GitTreeResizeKind::ColRefs => tree.col_refs_w,
                    crate::app::state::GitTreeResizeKind::ColGraph => tree.col_graph_w,
                    crate::app::state::GitTreeResizeKind::ColDate => tree.col_date_w,
                    crate::app::state::GitTreeResizeKind::ColAuthor => tree.col_author_w,
                    crate::app::state::GitTreeResizeKind::ColCommit => tree.col_commit_w,
                };
                tree.drag_resize = Some((kind, mouse_x, start_w));
                win.set_capture();
            }
            HitAction::GitTreeShowRefs { anchor, refs } => {
                self.active_menu = Some(ActiveMenu::GitRefsPopup { anchor, refs });
            }
            HitAction::GitDiffToggleSplit(split) => {
                self.active_menu = None;
                self.diff_sel = DiffSelectionState::default();
                self.active_pane_mut().git_tree.diff_split = split;
            }
            HitAction::GitDiffCollapseToggleAll => {
                self.active_menu = None;
                let now = Instant::now();
                let anims_on = self.animations_enabled();
                let pane = self.active_pane_mut();
                if pane.git_tree_open {
                    if let Some(sha) = pane.git_tree.selected_sha.clone() {
                        if let Some(detail) = pane.git_tree.details_cache.get(&sha).cloned() {
                            let all_col = !detail.files.is_empty()
                                && detail.files.iter().all(|f| pane.git_tree.collapsed_files.contains(&f.path));
                            let target = if all_col { 1.0 } else { 0.0 };
                            if anims_on {
                                for f in &detail.files {
                                    let was_col = pane.git_tree.collapsed_files.contains(&f.path);
                                    let key = format!("commit:{sha}\0{}", f.path);
                                    let cur = pane
                                        .git_tree
                                        .collapse_anim
                                        .get(&key)
                                        .map(|a| a.value)
                                        .unwrap_or(if was_col { 0.0 } else { 1.0 });
                                    pane.git_tree.collapse_anim.insert(key, DiffCollapseAnim::start(now, cur, target));
                                }
                            }
                            if all_col {
                                pane.git_tree.collapsed_files.clear();
                            } else {
                                for f in &detail.files {
                                    pane.git_tree.collapsed_files.insert(f.path.clone());
                                }
                            }
                        }
                    }
                } else if pane.git_changes_only {
                    let diffs = Arc::clone(&pane.git_tree.working_diffs);
                    let all_col = !diffs.is_empty()
                        && diffs
                            .iter()
                            .all(|f| pane.git_tree.working_collapsed.contains(&f.path));
                    let target = if all_col { 1.0 } else { 0.0 };
                    if anims_on {
                        for f in diffs.iter() {
                            let was_col = pane.git_tree.working_collapsed.contains(&f.path);
                            let key = format!("work:{}", f.rel_path);
                            let cur = pane
                                .git_tree
                                .collapse_anim
                                .get(&key)
                                .map(|a| a.value)
                                .unwrap_or(if was_col { 0.0 } else { 1.0 });
                            pane.git_tree.collapse_anim.insert(key, DiffCollapseAnim::start(now, cur, target));
                        }
                    }
                    if all_col {
                        pane.git_tree.working_collapsed.clear();
                    } else {
                        for f in diffs.iter() {
                            pane.git_tree.working_collapsed.insert(f.path.clone());
                        }
                    }
                }
            }
            HitAction::GitWorkingToggleFile(path) => {
                self.diff_sel = DiffSelectionState::default();
                let now = Instant::now();
                let anims_on = self.animations_enabled();
                let tree = &mut self.active_pane_mut().git_tree;
                let was_col = tree.working_collapsed.contains(&path);
                let now_col = if was_col {
                    tree.working_collapsed.remove(&path);
                    false
                } else {
                    tree.working_collapsed.insert(path.clone());
                    true
                };
                if anims_on {
                    if let Some(rel) = tree.working_diffs.iter().find(|f| f.path == path).map(|f| f.rel_path.clone()) {
                        let key = format!("work:{rel}");
                        let cur = tree
                            .collapse_anim
                            .get(&key)
                            .map(|a| a.value)
                            .unwrap_or(if was_col { 0.0 } else { 1.0 });
                        let target = if now_col { 0.0 } else { 1.0 };
                        tree.collapse_anim.insert(key, DiffCollapseAnim::start(now, cur, target));
                    }
                }
            }
            HitAction::DiffTextRegion => {
                if button == MouseButton::Left {
                    if let Some(hit) = self.diff_hit_at(self.mouse_x, self.mouse_y, None) {
                        let ch = self.diff_char_idx_at(&hit, self.mouse_x);
                        let pos = DiffSelPos {
                            card_key: hit.card_key.clone(),
                            row_idx: hit.row_idx,
                            side: hit.side,
                            char_idx: ch,
                        };
                        let extend = mods.shift
                            && self
                                .diff_sel
                                .anchor
                                .as_ref()
                                .is_some_and(|a| a.card_key == pos.card_key && a.side == pos.side);
                        if !extend {
                            self.diff_sel.anchor = Some(pos.clone());
                        }
                        self.diff_sel.focus = Some(pos);
                        self.diff_sel.dragging = true;
                        win.set_capture();
                    } else if !mods.shift {
                        self.diff_sel = DiffSelectionState::default();
                    }
                }
            }
            HitAction::PreviewToggleDiff(show) => {
                self.preview.show_git_diff = show;
                self.preview.diff_scroll_y = 0.0;
                if show {
                    if let Some(p) = self.preview.path.clone() {
                        if self.preview.git_diff.as_ref().map(|(dp, _, _)| dp) != Some(&p) {
                            self.request_diff_for_preview(&p);
                        }
                    }
                }
            }
            HitAction::MenuNewFolder => {
                self.active_menu = None;
                self.create_new_item(true, "New folder", "", "");
            }
            HitAction::MenuNewText => {
                self.active_menu = None;
                self.create_new_item(false, "New Text Document", "txt", "");
            }
            HitAction::MenuNewPs1 => {
                self.active_menu = None;
                self.create_new_item(false, "script", "ps1", "# PowerShell Script\n");
            }
            HitAction::MenuNewMd => {
                self.active_menu = None;
                self.create_new_item(false, "README", "md", "# Title\n");
            }
            HitAction::MenuShellNew(idx) => {
                self.active_menu = None;
                if let Some(item) = self.shell_new_items.get(idx).cloned() {
                    let pane_idx = self.active_pane_idx;
                    if self.panes[pane_idx].ftp.is_some() {
                        self.show_toast("Paste local files to upload to FTP");
                    } else {
                        let dir = self.panes[pane_idx].dir.clone();
                        match crate::fs::shell_new::create_shell_new_item(&dir, &item) {
                            Ok(Some(created)) => {
                                self.push_undo(UndoAction::Create { path: created.clone() });
                                let entries = scan_directory_with_tags(
                                    &dir,
                                    self.show_hidden,
                                    self.settings.show_system_files,
                                    &self.fs.tags,
                                );
                                self.panes[pane_idx].raw_entries = entries;
                                self.panes[pane_idx].selected.clear();
                                self.panes[pane_idx].selected.insert(created.clone());
                                self.panes[pane_idx].primary_selected = Some(created);
                                self.apply_filter_and_sort(pane_idx);
                                self.begin_rename();
                            }
                            Ok(None) => {
                            }
                            Err(e) => self.show_toast(format!("Create failed: {e}")),
                        }
                    }
                }
            }
            HitAction::CtxToggleNewSubmenu => {
                self.ensure_shell_new_icons();
                if let Some(ActiveMenu::Context { show_new_sub, show_extract_sub, show_more, .. }) = &mut self.active_menu {
                    *show_new_sub = !*show_new_sub;
                    if *show_new_sub {
                        *show_extract_sub = false;
                        *show_more = false;
                    }
                }
            }
            HitAction::CtxToggleExtractSubmenu => {
                if let Some(ActiveMenu::Context { show_extract_sub, show_new_sub, show_more, .. }) = &mut self.active_menu {
                    *show_extract_sub = !*show_extract_sub;
                    if *show_extract_sub {
                        *show_new_sub = false;
                        *show_more = false;
                    }
                }
            }
            HitAction::MenuExtractSmart(target) => {
                self.active_menu = None;
                self.start_extract(target, crate::fs::archive::ExtractMode::Smart, None, false, true);
            }
            HitAction::MenuExtractHere(target) => {
                self.active_menu = None;
                self.start_extract(target, crate::fs::archive::ExtractMode::Here, None, false, true);
            }
            HitAction::MenuExtractSubfolder(target) => {
                self.active_menu = None;
                self.start_extract(target, crate::fs::archive::ExtractMode::Subfolder, None, false, true);
            }
            HitAction::MenuExtractChooseFolder(target) => {
                self.active_menu = None;
                let init_dir = target
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| self.active_pane().dir.clone());
                let name = target
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Archive");
                let archive_sub = match std::fs::metadata(&target) {
                    Ok(m) if m.len() > 0 => format!("{name} · {}", crate::fs::format_size(m.len())),
                    _ => name.to_string(),
                };
                let stem = crate::fs::archive::archive_stem(&target);
                let default_dest = init_dir.join(stem);
                let mut dest_input = TextInput::new("Destination folder path");
                dest_input.set_text(default_dest.to_string_lossy().as_ref(), false);
                dest_input.blur();
                let load_gen = self.fs.request_extract_dir(init_dir.clone(), self.show_hidden);
                self.active_modal = Some(ActiveModal::ExtractTo {
                    archive: target,
                    archive_sub,
                    browse_dir: init_dir,
                    entries: Vec::new(),
                    selected_idx: None,
                    back_stack: Vec::new(),
                    dest_input,
                    new_folder_input: None,
                    scroll_y: 0.0,
                    target_scroll_y: 0.0,
                    max_scroll: 0.0,
                    load_gen,
                    loading: true,
                    open_after: true,
                    overwrite: false,
                });
                self.focus = FocusField::Modal;
            }
            HitAction::MenuSortField(f) => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                self.panes[idx].sort_by = f;
                self.persist_pane_folder_view(idx);
                self.apply_filter_and_sort(idx);
            }
            HitAction::MenuSortOrder(asc) => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                self.panes[idx].sort_asc = asc;
                self.persist_pane_folder_view(idx);
                self.apply_filter_and_sort(idx);
            }
            HitAction::MenuGroupByDate => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                let pane = &mut self.panes[idx];
                pane.group_by = if pane.group_by == GroupBy::Date {
                    GroupBy::None
                } else {
                    pane.sort_by = SortBy::Modified;
                    pane.sort_asc = false;
                    pane.collapsed_groups.clear();
                    GroupBy::Date
                };
                self.persist_pane_folder_view(idx);
                self.apply_filter_and_sort(idx);
            }
            HitAction::MenuViewMode(m) => {
                self.active_menu = None;
                self.set_view_mode(m);
            }
            HitAction::MenuToggleHidden => {
                self.active_menu = None;
                self.show_hidden = !self.show_hidden;
                self.settings.show_hidden = self.show_hidden;
                self.settings.save();
                self.refresh_active_pane();
            }
            HitAction::MenuToggleExtensions => {
                self.active_menu = None;
                self.show_extensions = !self.show_extensions;
                self.settings.show_extensions = self.show_extensions;
                self.settings.save();
            }
            HitAction::MenuToggleFileSizes => {
                self.active_menu = None;
                self.toggle_file_sizes();
            }
            HitAction::MenuToggleFolderSizes => {
                self.active_menu = None;
                self.show_folder_sizes = !self.show_folder_sizes;
                self.settings.show_folder_sizes = self.show_folder_sizes;
                self.settings.save();
                if self.show_file_sizes && self.show_folder_sizes {
                    self.apply_filter_and_sort(self.active_pane_idx);
                }
            }
            HitAction::MenuToggleTags => {
                self.active_menu = None;
                self.show_tags = !self.show_tags;
                self.settings.show_tags = self.show_tags;
                self.settings.save();
            }
            HitAction::MenuToggleDualPane => {
                self.active_menu = None;
                self.toggle_dual_pane(win);
            }
            HitAction::MenuSplitVertical => {
                self.active_menu = None;
                self.open_split_pane(win, true);
            }
            HitAction::MenuSplitHorizontal => {
                self.active_menu = None;
                self.open_split_pane(win, false);
            }
            HitAction::MenuSwapPanes => {
                self.active_menu = None;
                self.swap_split_panes();
            }
            HitAction::MenuClosePane(pid) => {
                self.active_menu = None;
                self.close_split_pane(pid, win);
            }
            HitAction::MenuTogglePreview => {
                self.active_menu = None;
                self.preview_open = !self.preview_open;
                self.relayout(win);
                self.trigger_preview_for_selection();
            }
            HitAction::MenuToggleTheme => {
                self.active_menu = None;
                self.toggle_mica_theme(win);
            }
            HitAction::MenuGitCloneModal => {
                self.active_menu = None;
                let mut url_input = TextInput::new("https://github.com/user/repo.git");
                url_input.focus(false);
                self.active_modal = Some(ActiveModal::GitClone {
                    url_input,
                    dest_dir: self.active_pane().dir.clone(),
                });
                self.focus = FocusField::Modal;
            }
            HitAction::MenuOpenTerminal => {
                self.active_menu = None;
                let d = self.active_pane().dir.clone();
                self.open_terminal_in(&d);
            }
            HitAction::MenuBatchRename => {
                self.active_menu = None;
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    self.open_batch_rename(paths);
                } else {
                    self.show_toast("Select items to batch rename");
                }
            }
            HitAction::MenuSelectAll => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                let fsizes = &self.folder_sizes;
                let pane = &mut self.panes[idx];
                pane.selected = pane.visible_entries.iter().map(|e| e.path.clone()).collect();
                pane.primary_selected = pane.visible_entries.first().map(|e| e.path.clone());
                pane.refresh_selected_bytes(fsizes);
            }
            HitAction::MenuClearSelection => {
                self.active_menu = None;
                let pane = self.active_pane_mut();
                pane.selected.clear();
                pane.selected_bytes = 0;
                pane.primary_selected = None;
            }
            HitAction::MenuInvertSelection => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                let fsizes = &self.folder_sizes;
                let pane = &mut self.panes[idx];
                let old = std::mem::take(&mut pane.selected);
                for e in &pane.visible_entries {
                    if !old.contains(&e.path) {
                        pane.selected.insert(e.path.clone());
                    }
                }
                pane.primary_selected = pane.selected.iter().next().cloned();
                pane.refresh_selected_bytes(fsizes);
            }
            HitAction::MenuSwitchBranch(branch, is_remote) => {
                self.active_menu = None;
                self.run_git_on_active(
                    move |r| GitCommand::Checkout {
                        repo_root: r,
                        branch,
                        create: false,
                        is_remote,
                    },
                    "Switching branch...",
                );
            }
            HitAction::MenuGitTab(is_remote) => {
                self.git_branch_tab_remotes = is_remote;
                self.git_branch_scroll = 0;
            }
            HitAction::MenuDeleteBranch(branch) => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let tkey = Self::git_toast_key(&root);
                    let _ = self.git.tx.send(GitCommand::DeleteBranch {
                        repo_root: root.clone(),
                        branch,
                    });
                    let _ = self.git.tx.send(GitCommand::LoadBranches { repo_root: root });
                    self.show_toast_keyed(tkey, ToastKind::Loading, "Deleting branch...");
                }
            }
            HitAction::MenuCreateBranch => {
                self.active_menu = None;
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let mut input = TextInput::new("New branch name...");
                    input.focus(false);
                    self.active_modal = Some(ActiveModal::GitCreateBranch { repo_root: root, input });
                    self.focus = FocusField::Modal;
                }
            }
            HitAction::OpenSettingsModal => {
                self.open_settings_modal();
            }
            HitAction::SettingsSelectCategory(cat) => {
                if let Some(ActiveModal::Settings {
                    ref mut category,
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut focus_search,
                    ref mut hex_error,
                    ref mut kbd_focus,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ref mut recording_hotkey,
                    ref mut seg_anim_x,
                    ref mut color_picker_open,
                    ref mut picker_drag,
                    ..
                }) = self.active_modal
                {
                    *category = cat;
                    search_input.set_text("", false);
                    *focus_search = false;
                    *kbd_focus = None;
                    *hex_error = None;
                    *seg_anim_x = [None; 8];
                    *color_picker_open = false;
                    *picker_drag = 0;
                    search_input.blur();
                    custom_hex_input.blur();
                    *scroll_y = 0.0;
                    *target_scroll_y = 0.0;
                    *recording_hotkey = false;
                }
            }
            HitAction::SettingsFocusSearch => {
                if let Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut focus_search,
                    ref mut kbd_focus,
                    ref mut recording_hotkey,
                    ..
                }) = self.active_modal
                {
                    *focus_search = true;
                    *kbd_focus = Some(0);
                    *recording_hotkey = false;
                    custom_hex_input.blur();
                    search_input.focus(false);
                }
            }
            HitAction::SettingsClearSearch => {
                if let Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut focus_search,
                    ref mut kbd_focus,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    search_input.set_text("", true);
                    *focus_search = true;
                    *kbd_focus = Some(0);
                    custom_hex_input.blur();
                    *scroll_y = 0.0;
                    *target_scroll_y = 0.0;
                }
            }
            HitAction::SettingsFocusHex => {
                if let Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut focus_search,
                    ref mut recording_hotkey,
                    ..
                }) = self.active_modal
                {
                    *focus_search = false;
                    *recording_hotkey = false;
                    search_input.blur();
                    custom_hex_input.focus(true);
                }
            }
            HitAction::SettingsCycleStartupPage => {
                self.settings.startup_page = self.settings.startup_page.next();
                self.settings.save();
            }
            HitAction::SettingsCycleDefaultView => {
                self.settings.default_view_mode = self.settings.default_view_mode.next();
                self.settings.save();
                let vm = preset_to_view_mode(self.settings.default_view_mode);
                self.set_view_mode(vm);
            }
            HitAction::SettingsToggleSingleClickOpen => {
                self.settings.single_click_open = !self.settings.single_click_open;
                self.settings.save();
            }
            HitAction::SettingsToggleConfirmPermDelete => {
                self.settings.confirm_permanent_delete = !self.settings.confirm_permanent_delete;
                self.settings.save();
            }
            HitAction::SettingsOpenIni => {
                self.execute_palette_cmd(PaletteCmd::OpenSettingsFile, win);
            }
            HitAction::SettingsOpenCrashFolder => {
                let dir = crate::crash::crash_dir();
                let _ = std::fs::create_dir_all(&dir);
                self.navigate_to(self.active_pane_idx, dir, true);
                self.active_modal = None;
                self.focus = FocusField::Pane(self.active_pane_idx);
            }
            HitAction::SettingsExportDiagnostics => {
                let ini = theme::AppSettings::file_path();
                match crate::crash::export_diagnostics_bundle(Some(&ini)) {
                    Ok(out) => {
                        let parent = out.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| out.clone());
                        if parent.is_dir() {
                            let _ = ops::open_item(&parent);
                        }
                        self.show_toast_kind(ToastKind::Success, format!("Diagnostics saved to {}", out.display()));
                    }
                    Err(e) => self.show_toast_kind(ToastKind::Error, format!("Export failed: {e}")),
                }
            }
            HitAction::SettingsClearCrashLogs => {
                match crate::crash::clear_crash_reports() {
                    Ok(n) => self.show_toast_kind(ToastKind::Success, format!("Cleared {n} crash file(s)")),
                    Err(e) => self.show_toast_kind(ToastKind::Error, format!("Clear failed: {e}")),
                }
            }
            HitAction::SettingsResetPins => {
                self.settings.hidden_qa_paths.clear();
                self.settings.pinned_qa_paths.clear();
                self.settings.hidden_sidebar_ids.clear();
                self.settings.pinned_sidebar_paths.clear();
                self.settings.save();
                self.sidebar_groups = build_sidebar_groups(&self.places, &self.settings);
                self.show_toast("Quick Access and Sidebar pins reset");
            }
            HitAction::SettingsResetDefaults => {
                let mut next = theme::AppSettings::default();
                next.setup_prompted = true;
                next.replace_win_e = self.settings.replace_win_e;
                next.spotlight_enabled = self.settings.spotlight_enabled;
                next.spotlight_autostart = self.settings.spotlight_autostart;
                next.spotlight_hotkey = self.settings.spotlight_hotkey.clone();
                self.settings = next;
                self.show_hidden = self.settings.show_hidden;
                self.show_extensions = self.settings.show_extensions;
                self.show_file_sizes = self.settings.show_file_sizes;
                self.show_folder_sizes = self.settings.show_folder_sizes;
                self.show_tags = self.settings.show_tags;
                self.apply_selection_accent(self.settings.selection_accent);
                self.sidebar_groups = build_sidebar_groups(&self.places, &self.settings);
                self.settings.save();
                if let Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut hex_error,
                    ref mut kbd_focus,
                    ref mut recording_hotkey,
                    ref mut seg_anim_x,
                    ref mut picker_hsv,
                    ref mut color_picker_open,
                    ref mut picker_drag,
                    ..
                }) = self.active_modal
                {
                    let (ar, ag, ab) = self.settings.selection_accent.rgb();
                    *picker_hsv = theme::rgb_to_hsv(ar, ag, ab);
                    *color_picker_open = false;
                    *picker_drag = 0;
                    search_input.set_text("", false);
                    custom_hex_input.set_text(self.settings.selection_accent.to_hex(), false);
                    *hex_error = None;
                    *kbd_focus = None;
                    *recording_hotkey = false;
                    *seg_anim_x = [None; 8];
                }
                self.apply_theme_mode(self.settings.theme_mode, win);
                self.relayout(win);
                self.refresh_active_pane();
                self.show_toast("Settings reset to defaults");
            }
            HitAction::SettingsToggleColorPicker => {
                if let Some(ActiveModal::Settings {
                    ref mut color_picker_open,
                    ref mut picker_hsv,
                    ref mut picker_drag,
                    ref mut custom_hex_input,
                    ref mut hex_error,
                    ..
                }) = self.active_modal
                {
                    *color_picker_open = !*color_picker_open;
                    *picker_drag = 0;
                    *hex_error = None;
                    if *color_picker_open {
                        let (r, g, b) = self.settings.selection_accent.rgb();
                        *picker_hsv = theme::rgb_to_hsv(r, g, b);
                    } else {
                        custom_hex_input.blur();
                    }
                }
            }
            HitAction::SettingsColorPickerSvStart => {
                if let Some(ActiveModal::Settings { ref mut picker_drag, .. }) = self.active_modal {
                    *picker_drag = 1;
                }
                win.set_capture();
                self.update_color_picker_from_point(self.mouse_x, self.mouse_y, 1);
            }
            HitAction::SettingsColorPickerHueStart => {
                if let Some(ActiveModal::Settings { ref mut picker_drag, .. }) = self.active_modal {
                    *picker_drag = 2;
                }
                win.set_capture();
                self.update_color_picker_from_point(self.mouse_x, self.mouse_y, 2);
            }
            HitAction::SettingsSetIconStyle(style) => {
                self.settings.icon_style = style;
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            HitAction::SettingsSetIconSize(sz) => {
                self.settings.icon_size = sz;
                self.settings.save();
            }
            HitAction::SettingsSetRowDensity(density) => {
                self.settings.row_density = density;
                self.settings.save();
            }
            HitAction::SettingsToggleThumbnails => {
                self.settings.show_thumbnails = !self.settings.show_thumbnails;
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            HitAction::SettingsToggleTheme => {
                if let Some(ActiveModal::Settings {
                    ref mut seg_anim_x,
                    ..
                }) = self.active_modal
                {
                    *seg_anim_x = [None; 8];
                }
                self.toggle_mica_theme(win);
            }
            HitAction::SettingsSetThemeMode(mode) => {
                self.apply_theme_mode(mode, win);
            }
            HitAction::SettingsSetDateFormat(fmt) => {
                self.settings.date_format = fmt;
                self.settings.save();
            }
            HitAction::SettingsToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.settings.show_hidden = self.show_hidden;
                self.settings.save();
                self.refresh_active_pane();
            }
            HitAction::SettingsToggleSystemFiles => {
                self.settings.show_system_files = !self.settings.show_system_files;
                self.settings.save();
                self.refresh_active_pane();
            }
            HitAction::SettingsToggleFileSizes => {
                self.toggle_file_sizes();
            }
            HitAction::SettingsToggleFolderSizes => {
                self.show_folder_sizes = !self.show_folder_sizes;
                self.settings.show_folder_sizes = self.show_folder_sizes;
                self.settings.save();
                if self.show_file_sizes && self.show_folder_sizes {
                    self.apply_filter_and_sort(self.active_pane_idx);
                }
            }
            HitAction::SettingsToggleTags => {
                self.show_tags = !self.show_tags;
                self.settings.show_tags = self.show_tags;
                self.settings.save();
            }
            HitAction::SettingsCycleDefaultSortBy => {
                self.settings.default_sort_by = self.settings.default_sort_by.next();
                self.settings.save();
                let sb = preset_to_sort_by(self.settings.default_sort_by);
                let asc = self.settings.default_sort_asc;
                let idx = self.active_pane_idx;
                self.panes[idx].sort_by = sb;
                self.panes[idx].sort_asc = asc;
                self.apply_filter_and_sort(idx);
            }
            HitAction::SettingsSetDefaultSortAsc(asc) => {
                self.settings.default_sort_asc = asc;
                self.settings.save();
                let idx = self.active_pane_idx;
                self.panes[idx].sort_asc = asc;
                self.apply_filter_and_sort(idx);
            }
            HitAction::SettingsToggleFoldersFirst => {
                self.settings.folders_first = !self.settings.folders_first;
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            HitAction::SettingsToggleNaturalSort => {
                self.settings.natural_sort = !self.settings.natural_sort;
                self.settings.save();
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            HitAction::SettingsToggleDoubleClickUp => {
                self.settings.double_click_up = !self.settings.double_click_up;
                self.settings.save();
            }
            HitAction::SettingsToggleConfirmTrash => {
                self.settings.confirm_trash = !self.settings.confirm_trash;
                self.settings.save();
            }
            HitAction::SettingsToggleConfirmExtChange => {
                self.settings.confirm_extension_change = !self.settings.confirm_extension_change;
                self.settings.save();
            }
            HitAction::SettingsToggleRestoreTabs => {
                self.settings.restore_tabs_on_startup = !self.settings.restore_tabs_on_startup;
                self.settings.save();
            }
            HitAction::SettingsToggleRememberBounds => {
                self.settings.remember_window_bounds = !self.settings.remember_window_bounds;
                self.settings.save();
            }
            HitAction::SettingsToggleConfirmCloseTabs => {
                self.settings.confirm_close_multiple_tabs = !self.settings.confirm_close_multiple_tabs;
                self.settings.save();
            }
            HitAction::SettingsToggleStatusBar => {
                self.settings.show_status_bar = !self.settings.show_status_bar;
                self.settings.save();
                self.relayout(win);
            }
            HitAction::SettingsCycleTerminalApp => {
                self.settings.terminal_app = self.settings.terminal_app.next();
                self.settings.save();
            }
            HitAction::SettingsCycleTextEditor => {
                self.settings.text_editor = self.settings.text_editor.next();
                self.settings.save();
            }
            HitAction::SettingsToggleSidebarDriveStorage => {
                self.settings.show_sidebar_drive_storage = !self.settings.show_sidebar_drive_storage;
                self.settings.save();
            }
            HitAction::SettingsToggleOpenTabsDualPane => {
                self.settings.open_tabs_in_dual_pane = !self.settings.open_tabs_in_dual_pane;
                self.settings.save();
            }
            HitAction::SettingsToggleCtxOpenInNewPane => {
                self.settings.ctx_open_in_new_pane = !self.settings.ctx_open_in_new_pane;
                self.settings.save();
            }
            HitAction::SettingsToggleReplaceWinE => {
                let next = !self.settings.replace_win_e;
                match ops::set_win_e_explorer_replaced(next) {
                    Ok(()) => {
                        self.settings.replace_win_e = next;
                        self.settings.setup_prompted = true;
                        self.settings.save();
                        self.show_toast(if next {
                            "Win+E shortcut now opens Velum"
                        } else {
                            "Restored default Windows Explorer Win+E shortcut"
                        });
                    }
                    Err(e) => self.show_toast(e),
                }
            }
            HitAction::SettingsToggleSpotlight => {
                self.settings.spotlight_enabled = !self.settings.spotlight_enabled;
                self.settings.save();
                let hk = self.settings.spotlight_hotkey.clone();
                if self.settings.spotlight_enabled {
                    platform::spawn_spotlight_daemon(false);
                    platform::reload_spotlight_hotkey();
                    self.show_toast(format!("Global Spotlight enabled ({hk})"));
                } else {
                    platform::stop_spotlight_daemon();
                    self.show_toast("Global Spotlight stopped");
                }
            }
            HitAction::SettingsToggleAnimations => {
                self.settings.animations_enabled = !self.settings.animations_enabled;
                self.settings.save();
                if !self.animations_enabled() {
                    self.snap_all_animations();
                    self.relayout(win);
                }
            }
            HitAction::SettingsToggleSpotlightAnimations => {
                self.settings.spotlight_animations_enabled = !self.settings.spotlight_animations_enabled;
                self.settings.save();
            }
            HitAction::SettingsToggleSpotlightAutostart => {
                let next = !self.settings.spotlight_autostart;
                match platform::set_spotlight_autostart(next) {
                    Ok(()) => {
                        self.settings.spotlight_autostart = next;
                        if next && !self.settings.spotlight_enabled {
                            self.settings.spotlight_enabled = true;
                            platform::spawn_spotlight_daemon(false);
                        }
                        self.settings.save();
                        self.show_toast(if next {
                            "Spotlight will start on Windows login"
                        } else {
                            "Removed Spotlight from Windows login"
                        });
                    }
                    Err(e) => self.show_toast_kind(ToastKind::Error, e),
                }
            }
            HitAction::ToggleSpotlightHotkeyRecord => {
                match self.active_modal {
                    Some(ActiveModal::Settings { ref mut recording_hotkey, .. }) => {
                        *recording_hotkey = !*recording_hotkey;
                    }
                    Some(ActiveModal::InitialSetup {
                        ref mut recording_hotkey,
                        ref mut spotlight,
                        ..
                    }) => {
                        *recording_hotkey = !*recording_hotkey;
                        if *recording_hotkey {
                            *spotlight = true;
                        }
                    }
                    _ => {}
                }
            }
            HitAction::OpenOnboarding => {
                self.open_onboarding_modal();
            }
            HitAction::InitialSetupStep(next_step) => {
                apply_initial_setup_step(&mut self.active_modal, next_step);
            }
            HitAction::InitialSetupSetDefaultView(dv) => {
                let active_idx = self.active_pane_idx;
                let active_tid = self.active_tab_id;
                let active_tab = self.tabs.iter_mut().find(|t| t.id == active_tid);
                apply_default_view_preset_to_state(
                    &mut self.settings,
                    &mut self.panes,
                    active_idx,
                    active_tab,
                    dv,
                );
                self.settings.save();
            }
            HitAction::InitialSetupToggleWinE => {
                apply_initial_setup_toggle_win_e(&mut self.active_modal);
            }
            HitAction::InitialSetupToggleSpotlight => {
                apply_initial_setup_toggle_spotlight(&mut self.active_modal);
            }
            HitAction::InitialSetupToggleSpotlightAutostart => {
                apply_initial_setup_toggle_spotlight_autostart(&mut self.active_modal);
            }
            HitAction::InitialSetupDecision(accept) => {
                let was_prompted = self.settings.setup_prompted;
                let choices = match self.active_modal.take() {
                    Some(ActiveModal::InitialSetup {
                        win_e,
                        spotlight,
                        spotlight_autostart,
                        spotlight_hotkey,
                        ..
                    }) => (win_e, spotlight, spotlight_autostart, spotlight_hotkey),
                    _ => (true, true, false, self.settings.spotlight_hotkey.clone()),
                };
                self.focus = FocusField::Pane(self.active_pane_idx);
                self.settings.setup_prompted = true;
                if accept {
                    let (want_win_e, want_spotlight, want_autostart, hotkey) = choices;
                    if want_win_e {
                        match ops::set_win_e_explorer_replaced(true) {
                            Ok(()) => self.settings.replace_win_e = true,
                            Err(e) => self.show_toast(e),
                        }
                    } else if was_prompted && self.settings.replace_win_e {
                        let _ = ops::set_win_e_explorer_replaced(false);
                        self.settings.replace_win_e = false;
                    } else {
                        self.settings.replace_win_e = false;
                    }
                    self.settings.spotlight_hotkey = hotkey.clone();
                    self.settings.spotlight_enabled = want_spotlight;
                    if want_spotlight && want_autostart {
                        match platform::set_spotlight_autostart(true) {
                            Ok(()) => self.settings.spotlight_autostart = true,
                            Err(e) => {
                                self.settings.spotlight_autostart = false;
                                self.show_toast_kind(ToastKind::Error, e);
                            }
                        }
                    } else {
                        self.settings.spotlight_autostart = false;
                        let _ = platform::set_spotlight_autostart(false);
                    }
                    if want_spotlight {
                        platform::spawn_spotlight_daemon(false);
                        platform::reload_spotlight_hotkey();
                    } else {
                        platform::stop_spotlight_daemon();
                    }
                    self.settings.save();
                    let msg = match (self.settings.replace_win_e, self.settings.spotlight_enabled) {
                        (true, true) => format!("Velum ready · Win+E and Spotlight ({hotkey}) active"),
                        (true, false) => "Velum ready · Win+E opens Velum".into(),
                        (false, true) => format!("Velum ready · Spotlight ({hotkey}) active"),
                        (false, false) => "Velum preferences saved".into(),
                    };
                    self.show_toast_kind(ToastKind::Success, msg);
                } else {
                    if !was_prompted {
                        self.settings.spotlight_enabled = false;
                        self.settings.spotlight_autostart = false;
                        let _ = platform::set_spotlight_autostart(false);
                        platform::stop_spotlight_daemon();
                    }
                    self.settings.save();
                }
            }
            HitAction::SettingsApplyCustomHex => {
                let raw = match self.active_modal {
                    Some(ActiveModal::Settings { ref custom_hex_input, .. }) => custom_hex_input.text.clone(),
                    _ => String::new(),
                };
                if let Some(accent) = theme::SelectionAccent::parse_hex(&raw) {
                    self.apply_selection_accent(accent);
                    if let Some(ActiveModal::Settings {
                        ref mut custom_hex_input,
                        ref mut hex_error,
                        ref mut picker_hsv,
                        ..
                    }) = self.active_modal
                    {
                        let (r, g, b) = accent.rgb();
                        *picker_hsv = theme::rgb_to_hsv(r, g, b);
                        custom_hex_input.set_text(accent.to_hex(), false);
                        *hex_error = None;
                    }
                    self.show_toast(format!("Highlight color set to {}", accent.to_hex()));
                } else {
                    if let Some(ActiveModal::Settings {
                        ref mut custom_hex_input,
                        ref mut search_input,
                        ref mut focus_search,
                        ref mut hex_error,
                        ..
                    }) = self.active_modal
                    {
                        *focus_search = false;
                        search_input.blur();
                        custom_hex_input.focus(true);
                        *hex_error = Some("Use #RRGGBB".into());
                    }
                    self.show_toast("Enter a 6-digit hex color (e.g. #E5E7EB)");
                }
            }
            HitAction::CtxOpen => {
                self.active_menu = None;
                self.open_selected();
            }
            HitAction::CtxOpenInEditor => {
                self.active_menu = None;
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    if let Err(e) = ops::open_in_editor(&p, self.settings.text_editor) {
                        self.show_toast_kind(ToastKind::Error, e);
                    }
                }
            }
            HitAction::CtxOpenInNewPane(dir) => {
                self.active_menu = None;
                self.open_folder_in_new_pane(dir, win);
            }
            HitAction::CtxOpenWith => {
                self.active_menu = None;
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    ops::open_with_dialog(&p);
                }
            }
            HitAction::CtxCut => {
                self.active_menu = None;
                self.copy_selected_to_clipboard(true);
            }
            HitAction::CtxCopy => {
                self.active_menu = None;
                self.copy_selected_to_clipboard(false);
            }
            HitAction::CtxPaste => {
                self.active_menu = None;
                self.paste_from_clipboard();
            }
            HitAction::CtxRename => {
                self.active_menu = None;
                self.begin_rename();
            }
            HitAction::CtxExtract => {
                self.active_menu = None;
                self.smart_extract_selected();
            }
            HitAction::CtxCopyPath => {
                self.active_menu = None;
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    platform::set_clipboard_text(&p.to_string_lossy());
                    self.show_toast("Path copied");
                }
            }
            HitAction::CtxOpenTerminal => {
                self.active_menu = None;
                let dir = self
                    .active_pane()
                    .primary_selected
                    .as_ref()
                    .filter(|p| p.is_dir())
                    .cloned()
                    .unwrap_or_else(|| self.active_pane().dir.clone());
                self.open_terminal_in(&dir);
            }
            HitAction::CtxProperties => {
                self.active_menu = None;
                let paths = self.selected_paths();
                if paths.len() > 1 {
                    let _ = ops::open_multi_properties(self.hwnd, &paths);
                } else if let Some(p) = paths.into_iter().next() {
                    ops::open_properties(&p);
                }
            }
            HitAction::CtxRevealExplorer => {
                self.active_menu = None;
                if let Some(p) = self.active_pane().primary_selected.clone() {
                    ops::reveal_in_explorer(&p);
                }
            }
            HitAction::CtxDelete(perm) => {
                self.active_menu = None;
                self.delete_selected(perm || mods.shift);
            }
            HitAction::CtxSetTag(tag) => {
                self.active_menu = None;
                if tag.is_some() {
                    self.show_tags = true;
                }
                for p in self.selected_paths() {
                    self.fs.tags.set(&p, tag);
                }
                self.refresh_active_pane();
            }
            HitAction::CtxNativeShellMenu | HitAction::CtxToggleMoreMenu => {
                match &mut self.active_menu {
                    Some(ActiveMenu::Context { show_more, .. })
                    | Some(ActiveMenu::HomeContext { show_more, .. })
                    | Some(ActiveMenu::SidebarContext { show_more, .. }) => {
                        *show_more = !*show_more;
                    }
                    _ => self.active_menu = None,
                }
            }
            HitAction::CtxPinQuickAccess(path) => {
                self.active_menu = None;
                pin_to_quick_access(&self.places, &mut self.settings, path);
                self.settings.save();
                self.show_toast("Pinned to Quick access");
            }
            HitAction::CtxUnpinQuickAccess(path) => {
                self.active_menu = None;
                unpin_from_quick_access(&self.places, &mut self.settings, path);
                self.settings.save();
                self.show_toast("Removed from Quick access");
            }
            HitAction::CtxRemoveRecent(path) => {
                self.active_menu = None;
                if !self.settings.hidden_recent_paths.iter().any(|p| p.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy())) {
                    if self.settings.hidden_recent_paths.len() >= 256 {
                        let excess = self.settings.hidden_recent_paths.len() + 1 - 256;
                        self.settings.hidden_recent_paths.drain(0..excess);
                    }
                    self.settings.hidden_recent_paths.push(path.clone());
                }
                self.settings.save();
                for pane in &mut self.panes {
                    if pane.is_home_view {
                        pane.raw_entries.retain(|e| !e.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
                        pane.visible_entries.retain(|e| !e.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
                    }
                }
                self.show_toast("Removed from Recent");
            }
            HitAction::CtxEjectDrive(path) => {
                self.active_menu = None;
                let letter = path.to_string_lossy().trim_end_matches('\\').to_string();
                let tkey = format!("eject:{}", letter.to_ascii_lowercase());
                self.redirect_panes_under(&path);
                self.show_toast_keyed(tkey, ToastKind::Loading, format!("Ejecting {letter}..."));
                self.fs.request_eject_drive(path);
            }
            HitAction::CtxFormatDrive(path) => {
                self.active_menu = None;
                if let Err(e) = ops::open_drive_format_dialog(win.hwnd, &path) {
                    self.show_toast(e);
                } else {
                    self.refresh_cloud_drives();
                }
            }
            HitAction::CtxDiskCleanup(path) => {
                self.active_menu = None;
                ops::open_disk_cleanup(&path);
            }
            HitAction::CtxMountImage(path) => {
                self.active_menu = None;
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("image").to_string();
                let tkey = format!("mount:{name}");
                self.show_toast_keyed(tkey, ToastKind::Loading, format!("Mounting {name}..."));
                self.fs.request_mount_image(self.active_pane_idx, path);
            }
            HitAction::CtxRunAsAdmin(path) => {
                self.active_menu = None;
                if let Err(e) = ops::run_as_admin(&path) {
                    self.show_toast(e);
                }
            }
            HitAction::CtxSetWallpaper(path) => {
                self.active_menu = None;
                match ops::set_as_wallpaper(&path) {
                    Ok(()) => self.show_toast("Desktop background updated"),
                    Err(e) => self.show_toast(e),
                }
            }
            HitAction::CtxCreateShortcut(path) => {
                self.active_menu = None;
                let dest = path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.active_pane().dir.clone());
                match ops::create_shortcut(&path, &dest) {
                    Ok(lnk) => {
                        self.show_toast("Shortcut created");
                        let slot = self.active_pane_idx.min(1);
                        self.pending_select_paths[slot] = Some(lnk);
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast(e),
                }
            }
            HitAction::CtxPasteShortcut => {
                self.active_menu = None;
                if let Some((sources, _)) = platform::get_clipboard_files() {
                    let dest = self.active_pane().dir.clone();
                    let mut created = 0usize;
                    let mut last_lnk = None;
                    for src in &sources {
                        if let Ok(lnk) = ops::create_shortcut(src, &dest) {
                            created += 1;
                            last_lnk = Some(lnk);
                        }
                    }
                    if created > 0 {
                        self.show_toast(format!("Created {created} shortcut(s)"));
                        if let Some(lnk) = last_lnk {
                            self.pending_select_paths[self.active_pane_idx.min(1)] = Some(lnk);
                        }
                        self.refresh_active_pane();
                    } else {
                        self.show_toast("Could not create shortcut");
                    }
                }
            }
            HitAction::CtxOpenFileLocation(path) => {
                self.active_menu = None;
                let target = if path
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lnk"))
                    .unwrap_or(false)
                {
                    ops::resolve_shortcut_target(&path).unwrap_or(path)
                } else {
                    path
                };
                if let Some(parent) = target.parent().map(|p| p.to_path_buf()) {
                    let p_active = self.active_pane();
                    let already_in_dir = !p_active.is_search_mode
                        && !p_active.is_home_view
                        && !p_active.is_recycle_view
                        && !p_active.is_cloud_view
                        && !p_active.is_network_view
                        && p_active.ftp.is_none()
                        && p_active.active_tag_view.is_none()
                        && p_active.dir.to_string_lossy().eq_ignore_ascii_case(&parent.to_string_lossy());
                    if already_in_dir {
                        let t_s = target.to_string_lossy().to_ascii_lowercase();
                        if let Some(idx) = self.panes[self.active_pane_idx]
                            .visible_entries
                            .iter()
                            .position(|e| e.path.to_string_lossy().to_ascii_lowercase() == t_s)
                        {
                            self.select_index(self.active_pane_idx, idx, Modifiers::default());
                        }
                    } else {
                        self.pending_select_paths[self.active_pane_idx.min(1)] = Some(target);
                        self.navigate_to(self.active_pane_idx, parent, true);
                    }
                }
            }
            HitAction::CtxPinSidebar(path) => {
                self.active_menu = None;
                pin_to_sidebar(&self.places, &mut self.settings, path);
                self.settings.save();
                self.rebuild_sidebar();
                self.show_toast("Pinned to sidebar");
            }
            HitAction::CtxRemoveSidebar { id, path } => {
                self.active_menu = None;
                let is_custom = id.starts_with("pin-sb-");
                remove_from_sidebar(&mut self.settings, id, path);
                self.settings.save();
                self.rebuild_sidebar();
                self.show_toast(if is_custom { "Unpinned from sidebar" } else { "Removed from sidebar" });
            }
            HitAction::CtxRestoreDefaultSidebar => {
                self.active_menu = None;
                self.settings.hidden_sidebar_ids.clear();
                self.settings.hidden_qa_paths.clear();
                self.settings.hidden_recent_paths.clear();
                self.settings.save();
                self.rebuild_sidebar();
                self.show_toast("Restored default sidebar & Quick access");
            }
            HitAction::CtxCopyQuotedPath(path) => {
                self.active_menu = None;
                platform::set_clipboard_text(&format!("\"{}\"", path.to_string_lossy()));
                self.show_toast("Quoted path copied");
            }
            HitAction::CtxOpenPowerShell(dir) => {
                self.active_menu = None;
                let dir_target = if dir.is_dir() {
                    dir
                } else {
                    dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.active_pane().dir.clone())
                };
                let _ = std::process::Command::new("powershell.exe")
                    .args(["-NoExit", "-Command", &format!("Set-Location -LiteralPath '{}'", dir_target.to_string_lossy().replace('\'', "''"))])
                    .spawn();
            }
            HitAction::CtxOpenInNewTab(path) => {
                self.active_menu = None;
                self.open_path_in_new_tab(path);
            }
            HitAction::CtxDuplicate => {
                self.active_menu = None;
                self.duplicate_selected();
            }
            HitAction::CtxTransferOtherPane(move_flag) => {
                self.active_menu = None;
                self.transfer_to_other_pane(move_flag);
            }
            HitAction::CtxCompressZip(paths) => {
                self.active_menu = None;
                if !paths.is_empty() {
                    let parent = paths[0].parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.active_pane().dir.clone());
                    let stem = paths[0].file_stem().and_then(|s| s.to_str()).unwrap_or("Archive");
                    let dest = ops::unique_path_in_dir(&parent, stem, Some("zip"));
                    let tkey = crate::fs::zip_toast_key(&dest);
                    self.show_toast_keyed(tkey, ToastKind::Loading, format!("Compressing to {}...", dir_title(&dest)));
                    self.fs.request_compress_zip(paths, dest);
                }
            }
            HitAction::CtxCloudPin { paths, pin } => {
                self.active_menu = None;
                match ops::set_cloud_pin_state(&paths, pin) {
                    Ok(()) => {
                        self.show_toast(if pin {
                            "Always kept on this device"
                        } else {
                            "Freed up space on this device"
                        });
                        self.refresh_active_pane();
                    }
                    Err(e) => self.show_toast(e),
                }
            }
            HitAction::CtxCloudHydrate(path) => {
                self.active_menu = None;
                self.show_toast("Downloading from cloud...");
                self.fs.request_hydrate_cloud(path);
            }
            HitAction::CtxShellVerb { verb_id, target } => {
                self.active_menu = None;
                let verb = self
                    .shell_verbs
                    .catalog
                    .read()
                    .iter()
                    .find(|v| v.id == verb_id)
                    .cloned();
                if let Some(v) = verb {
                    self.shell_verbs.invoke(&v, target);
                }
            }
            HitAction::CtxHomeOpen(path) => {
                self.active_menu = None;
                let idx = self.active_pane_idx;
                if path.is_dir() {
                    self.navigate_to(idx, path, true);
                } else if let Err(e) = ops::open_item(&path) {
                    self.show_toast_kind(ToastKind::Error, format!("Failed to open: {e}"));
                }
            }
            HitAction::CtxHomeCopy(path) => {
                self.active_menu = None;
                platform::set_clipboard_files(&[path], false);
                self.show_toast("Copied to clipboard");
            }
            HitAction::CtxHomeCopyPath(path) => {
                self.active_menu = None;
                platform::set_clipboard_text(&path.to_string_lossy());
                self.show_toast("Path copied");
            }
            HitAction::CtxHomeProperties(path) => {
                self.active_menu = None;
                ops::open_properties(&path);
            }
            HitAction::CtxHomeNativeMenu(path) => {
                self.active_menu = None;
                let pt = client_to_screen(self.hwnd, self.mouse_x * win.scale(), self.mouse_y * win.scale());
                ops::show_native_context_menu(self.hwnd, &path, pt);
            }
            HitAction::CtxTabDuplicate(tab_id) => {
                self.active_menu = None;
                if let Some(src) = self.tabs.iter().find(|t| t.id == tab_id).cloned() {
                    self.save_active_pane_to_tab();
                    let id = self.next_tab_id;
                    self.next_tab_id += 1;
                    self.tabs.push(TabState {
                        id,
                        title: src.title.clone(),
                        dir: src.dir.clone(),
                        active_tag_view: src.active_tag_view,
                        is_home_view: src.is_home_view,
                        is_recycle_view: src.is_recycle_view,
                        is_network_view: src.is_network_view,
                        is_cloud_view: src.is_cloud_view,
                        network_container: src.network_container.clone(),
                        ftp: src.ftp.clone(),
                        archive: src.archive.clone(),
                        view_mode: src.view_mode,
                        sort_by: src.sort_by,
                        sort_asc: src.sort_asc,
                        group_by: src.group_by,
                        git_mode: src.git_mode,
                        scroll_y: src.scroll_y,
                        search_query: src.search_query.clone(),
                        back: Vec::new(),
                        forward: Vec::new(),
                    });
                    self.handle_hit_action(HitAction::TabActivate(id), win, Modifiers::default(), MouseButton::Left);
                }
            }
            HitAction::CtxTabCloseOthers(tab_id) => {
                self.active_menu = None;
                if let Some(keep) = self.tabs.iter().find(|t| t.id == tab_id).cloned() {
                    self.tabs = vec![keep];
                    if self.active_tab_id != tab_id {
                        self.handle_hit_action(HitAction::TabActivate(tab_id), win, Modifiers::default(), MouseButton::Left);
                    }
                }
            }
            HitAction::CtxTabCloseRight(tab_id) => {
                self.active_menu = None;
                if let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) {
                    self.tabs.truncate(pos + 1);
                    if !self.tabs.iter().any(|t| t.id == self.active_tab_id) {
                        self.handle_hit_action(HitAction::TabActivate(tab_id), win, Modifiers::default(), MouseButton::Left);
                    }
                }
            }
            HitAction::PaletteItem(cmd_idx) => {
                if let Some(entry) = PALETTE_COMMANDS.get(cmd_idx) {
                    self.execute_palette_cmd(entry.action, win);
                }
            }
            HitAction::ModalClose => {
                self.close_active_modal(win);
            }
            HitAction::MenuDismiss => {
                self.active_menu = None;
            }
            HitAction::BatchRenameField(field) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::BatchRenameField(f) if f == field))
                    .map(|h| h.rect);
                if let Some(ref mut br) = self.batch_rename {
                    self.focus = FocusField::BatchRename;
                    if br.pattern_mode {
                        br.pattern_input.focused = true;
                        br.find_input.focused = false;
                        br.replace_input.focused = false;
                        if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                            br.pattern_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(8.0, 0.0), mouse_x, mods);
                        }
                    } else {
                        br.active_field = field.min(1);
                        br.pattern_input.focused = false;
                        br.find_input.focused = br.active_field == 0;
                        br.replace_input.focused = br.active_field == 1;
                        if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                            let inp = if br.active_field == 0 {
                                &mut br.find_input
                            } else {
                                &mut br.replace_input
                            };
                            inp.on_mouse_down(gfx, FontKey::Mono12, r.inset(8.0, 0.0), mouse_x, mods);
                        }
                    }
                }
            }
            HitAction::BatchRenameMode(pattern_mode) => {
                if let Some(ref mut br) = self.batch_rename {
                    br.pattern_mode = pattern_mode;
                    self.batch_rename_dirty = true;
                    self.focus = FocusField::BatchRename;
                    if pattern_mode {
                        br.pattern_input.focused = true;
                        br.find_input.focused = false;
                        br.replace_input.focused = false;
                    } else {
                        br.pattern_input.focused = false;
                        br.find_input.focused = br.active_field == 0;
                        br.replace_input.focused = br.active_field == 1;
                    }
                }
            }
            HitAction::BatchRenameInsertToken(tok) => {
                if let Some(ref mut br) = self.batch_rename {
                    self.focus = FocusField::BatchRename;
                    br.pattern_mode = true;
                    br.find_input.focused = false;
                    br.replace_input.focused = false;
                    br.pattern_input.insert_str(tok);
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameToggleSeq => {
                if let Some(ref mut br) = self.batch_rename {
                    br.sequential = !br.sequential;
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameToggleExt => {
                if let Some(ref mut br) = self.batch_rename {
                    br.preserve_ext = !br.preserve_ext;
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameToggleCase => {
                if let Some(ref mut br) = self.batch_rename {
                    br.ignore_case = !br.ignore_case;
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameCycleCase => {
                if let Some(ref mut br) = self.batch_rename {
                    br.case_mode = br.case_mode.next();
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameRegenIds => {
                if let Some(ref mut br) = self.batch_rename {
                    br.id_seed = br.id_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    assign_batch_unique_ids(&mut br.targets, br.id_seed);
                    self.batch_rename_dirty = true;
                }
            }
            HitAction::BatchRenameCancel => {
                self.close_batch_rename();
            }
            HitAction::BatchRenameApply => {
                if let Some(ref br) = self.batch_rename {
                    let pairs: Vec<(PathBuf, String)> = br
                        .targets
                        .iter()
                        .enumerate()
                        .map(|(i, t)| {
                            let prev = render::compute_batch_preview(t, i, br);
                            (t.path.clone(), prev.full_name)
                        })
                        .collect();
                    let pane_id = br.pane_id;
                    match ops::rename_batch(&pairs) {
                        Ok(done) => {
                            let count = done.len();
                            self.close_batch_rename();
                            if count == 0 {
                                self.show_toast("No file names changed");
                            } else {
                                if pane_id < self.panes.len() {
                                    let pane = &mut self.panes[pane_id];
                                    pane.selected = done.iter().map(|(_, dst)| dst.clone()).collect();
                                    pane.primary_selected = done.first().map(|(_, dst)| dst.clone());
                                }
                                self.push_undo(UndoAction::BatchRename { pairs: done });
                                self.show_toast(format!("Renamed {count} item(s)"));
                                self.refresh_active_pane();
                            }
                        }
                        Err(e) => {
                            self.show_toast(format!("Rename failed: {e}"));
                        }
                    }
                }
            }
            HitAction::GitCommitField(field) => {
                let mouse_x = self.mouse_x;
                let mouse_y = self.mouse_y;
                if let Some(ActiveModal::GitCommit { ref mut input, ref mut desc_input, ref mut active_field, .. }) = self.active_modal {
                    *active_field = field;
                    input.focused = field == 0;
                    desc_input.focused = field == 1;
                    if let Some(ref gfx) = self.gfx {
                        if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::GitCommitField(f) if f == field)) {
                            let text_r = hit.rect.inset(12.0, 8.0);
                            if field == 0 {
                                input.on_mouse_down(gfx, FontKey::Ui125, hit.rect.inset(12.0, 0.0), mouse_x, Modifiers::default());
                            } else {
                                desc_input.on_mouse_down_wrapped(gfx, FontKey::Ui12, text_r, mouse_x, mouse_y, Modifiers::default());
                            }
                        }
                    }
                }
            }
            HitAction::GitCommitToggleStageAll => {
                if let Some(ActiveModal::GitCommit { ref mut stage_all, .. }) = self.active_modal {
                    *stage_all = !*stage_all;
                }
            }
            HitAction::GitCommitToggleAmend => {
                if let Some(ActiveModal::GitCommit { ref mut amend, .. }) = self.active_modal {
                    *amend = !*amend;
                }
            }
            HitAction::GitCommitSubmit => {
                if let Some(ActiveModal::GitCommit { repo_root, mut input, mut desc_input, mut active_field, stage_all, amend, staged_count, unstaged_count }) = self.active_modal.take() {
                    let summary = input.text.trim().to_string();
                    let desc = desc_input.text.trim().to_string();
                    let has_commit_work = amend || staged_count > 0 || (stage_all && unstaged_count > 0);
                    if summary.is_empty() || !has_commit_work {
                        if summary.is_empty() {
                            active_field = 0;
                            input.focused = true;
                            desc_input.focused = false;
                            self.show_toast_kind(ToastKind::Warning, "Enter a commit summary");
                        } else {
                            self.show_toast_kind(ToastKind::Warning, "Stage changes or enable 'Stage all' first");
                        }
                        self.active_modal = Some(ActiveModal::GitCommit {
                            repo_root,
                            input,
                            desc_input,
                            active_field,
                            stage_all,
                            amend,
                            staged_count,
                            unstaged_count,
                        });
                        self.focus = FocusField::Modal;
                    } else {
                        self.focus = FocusField::Pane(self.active_pane_idx);
                        let msg = if desc.is_empty() {
                            summary.clone()
                        } else {
                            format!("{summary}\n\n{desc}")
                        };
                        let do_stage = stage_all && unstaged_count > 0;
                        self.pending_commit_draft = Some((repo_root.clone(), summary, desc, amend));
                        let tkey = Self::git_toast_key(&repo_root);
                        let _ = self.git.tx.send(GitCommand::Commit {
                            repo_root,
                            message: msg,
                            stage_all: do_stage,
                            amend,
                        });
                        self.show_toast_keyed(
                            tkey,
                            ToastKind::Loading,
                            if amend { "Amending commit..." } else { "Committing..." },
                        );
                    }
                }
            }
            HitAction::GitCloneSubmit => {
                if let Some(ActiveModal::GitClone { mut url_input, dest_dir }) = self.active_modal.take() {
                    let url = url_input.text.trim().to_string();
                    if url.is_empty() {
                        url_input.focused = true;
                        self.active_modal = Some(ActiveModal::GitClone { url_input, dest_dir });
                        self.focus = FocusField::Modal;
                        self.show_toast_kind(ToastKind::Warning, "Enter a repository URL");
                    } else {
                        self.focus = FocusField::Pane(self.active_pane_idx);
                        let _ = self.git.tx.send(GitCommand::Clone { url, dest_dir });
                        self.show_toast_keyed("git:clone", ToastKind::Loading, "Cloning repository...");
                    }
                }
            }
            HitAction::ModalInputClick(_) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::ModalInputClick(_)))
                    .map(|h| h.rect);
                if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                    match self.active_modal {
                        Some(ActiveModal::GitClone { ref mut url_input, .. }) => {
                            url_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(12.0, 0.0), mouse_x, mods);
                        }
                        Some(ActiveModal::NetworkConnect { ref mut unc_input, .. }) => {
                            unc_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(12.0, 0.0), mouse_x, mods);
                        }
                        Some(ActiveModal::FtpConnect { ref mut url_input }) => {
                            url_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(12.0, 0.0), mouse_x, mods);
                        }
                        Some(ActiveModal::GitCreateBranch { ref mut input, .. }) => {
                            input.on_mouse_down(gfx, FontKey::Mono12, r.inset(12.0, 0.0), mouse_x, mods);
                        }
                        _ => {}
                    }
                }
            }
            HitAction::GitCreateBranchSubmit => {
                if let Some(ActiveModal::GitCreateBranch { repo_root, mut input }) = self.active_modal.take() {
                    let name = input.text.trim().to_string();
                    if name.is_empty() {
                        input.focused = true;
                        self.active_modal = Some(ActiveModal::GitCreateBranch { repo_root, input });
                        self.focus = FocusField::Modal;
                        self.show_toast_kind(ToastKind::Warning, "Enter a branch name");
                    } else {
                        self.focus = FocusField::Pane(self.active_pane_idx);
                        let tkey = Self::git_toast_key(&repo_root);
                        let _ = self.git.tx.send(GitCommand::Checkout {
                            repo_root,
                            branch: name,
                            create: true,
                            is_remote: false,
                        });
                        self.show_toast_keyed(tkey, ToastKind::Loading, "Creating branch...");
                    }
                }
            }
            HitAction::TransferTogglePause => {
                if let Some(ref mut snap) = self.transfer_active {
                    if let Some(ctrl) = self.transfer_controls.get(&snap.job_id) {
                        snap.paused = ctrl.toggle_pause();
                    }
                }
            }
            HitAction::TransferCancel => {
                if let Some(ref snap) = self.transfer_active {
                    if let Some(flag) = self.ftp_cancel_flags.get(&snap.job_id) {
                        flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    } else if let Some(ctrl) = self.transfer_controls.get(&snap.job_id) {
                        ctrl.cancel();
                    }
                }
            }
            HitAction::TransferToggleExpand => {
                if button == MouseButton::Left && self.transfer_active.is_some() {
                    self.transfer_hud_expanded = !self.transfer_hud_expanded;
                    if !self.animations_enabled() {
                        self.transfer_hud_expand_t = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
                    }
                }
            }
            HitAction::TransferConflictToggleApplyAll => {
                if let Some(ActiveModal::TransferConflict { ref mut apply_to_all, .. }) = self.active_modal {
                    *apply_to_all = !*apply_to_all;
                }
            }
            HitAction::TransferConflictDecision(choice) => {
                if let Some(ActiveModal::TransferConflict { conflict, apply_to_all }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    if let Some(ctrl) = self.transfer_controls.get(&conflict.job_id) {
                        ctrl.resolve_conflict(Some(crate::fs::transfer::ConflictDecision {
                            choice,
                            apply_to_all,
                        }));
                    }
                }
            }
            HitAction::TransferConflictCancel => {
                if let Some(ActiveModal::TransferConflict { conflict, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    if let Some(ctrl) = self.transfer_controls.get(&conflict.job_id) {
                        ctrl.resolve_conflict(None);
                    }
                }
            }
            HitAction::OpenNetworkConnectModal => {
                self.open_network_connect_modal();
            }
            HitAction::NetworkConnectDriveCycle => {
                if let Some(ActiveModal::NetworkConnect { ref drive_letters, ref mut drive_idx, .. }) = self.active_modal {
                    if !drive_letters.is_empty() {
                        *drive_idx = (*drive_idx + 1) % drive_letters.len();
                    }
                }
            }
            HitAction::NetworkConnectSubmit => {
                if let Some(ActiveModal::NetworkConnect { unc_input, drive_letters, drive_idx }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let raw = unc_input.text.trim().to_string();
                    let drive_opt = if drive_idx > 0 {
                        drive_letters.get(drive_idx).map(|s| s.as_str())
                    } else {
                        None
                    };
                    if !raw.is_empty() {
                        self.connect_and_navigate_unc(&raw, drive_opt);
                    }
                }
            }
            HitAction::NetworkOpenSaved(target) => {
                if let Some(loc) = parse_ftp_url(&target) {
                    self.navigate_ftp(self.active_pane_idx, loc, true);
                } else {
                    self.connect_and_navigate_unc(&target, None);
                }
            }
            HitAction::NetworkRemoveSaved(target) => {
                self.settings.saved_network_locations.retain(|s| !s.eq_ignore_ascii_case(&target));
                self.settings.save();
                self.show_toast("Removed saved connection");
            }
            HitAction::NetworkDisconnect(target) => {
                self.active_menu = None;
                match crate::fs::disconnect_network_drive(&target) {
                    Ok(()) => {
                        self.show_toast(format!("Disconnected {target}"));
                        self.redirect_panes_under(&PathBuf::from(format!("{target}\\")));
                        self.refresh_cloud_drives();
                        if self.active_pane().is_network_view {
                            self.load_network_view(self.active_pane_idx, None);
                        }
                    }
                    Err(e) => {
                        self.show_toast(format!("Disconnect failed: {e}"));
                    }
                }
            }
            HitAction::OpenFtpConnectModal => {
                self.open_ftp_connect_modal();
            }
            HitAction::FtpConnectSubmit => {
                if let Some(ActiveModal::FtpConnect { url_input }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let raw = url_input.text.trim().to_string();
                    if let Some(loc) = parse_ftp_url(&raw) {
                        self.navigate_ftp(self.active_pane_idx, loc, true);
                    } else if !raw.is_empty() {
                        let guessed = format!("ftp://{raw}");
                        if let Some(loc) = parse_ftp_url(&guessed) {
                            self.navigate_ftp(self.active_pane_idx, loc, true);
                        } else {
                            self.show_toast("Enter a valid ftp:// or ftps:// address");
                        }
                    }
                }
            }
            HitAction::FtpAuthField(field) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::FtpAuthField(f) if f == field))
                    .map(|h| h.rect);
                if let Some(ActiveModal::FtpAuth { ref mut user_input, ref mut pass_input, ref mut active_field, .. }) = self.active_modal {
                    *active_field = field;
                    user_input.focused = field == 0;
                    pass_input.focused = field == 1;
                    if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                        if field == 0 {
                            user_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(10.0, 0.0), mouse_x, mods);
                        } else {
                            pass_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(10.0, 0.0), mouse_x, mods);
                        }
                    }
                }
            }
            HitAction::FtpAuthSubmit => {
                if let Some(ActiveModal::FtpAuth { pane_id, mut loc, user_input, pass_input, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(pane_id);
                    loc.username = user_input.text.trim().to_string();
                    loc.password = pass_input.text;
                    self.navigate_ftp(pane_id, loc, false);
                }
            }
            HitAction::ExtractModalBack => {
                let prev = if let Some(ActiveModal::ExtractTo { ref mut back_stack, .. }) = self.active_modal {
                    back_stack.pop()
                } else {
                    None
                };
                if let Some(dir) = prev {
                    self.navigate_extract_modal_dir(dir, false, true);
                }
            }
            HitAction::ExtractModalUp => {
                let parent = if let Some(ActiveModal::ExtractTo { ref browse_dir, .. }) = self.active_modal {
                    browse_dir.parent().map(|p| p.to_path_buf())
                } else {
                    None
                };
                if let Some(dir) = parent {
                    self.navigate_extract_modal_dir(dir, true, true);
                }
            }
            HitAction::ExtractModalNavigate(path) => {
                self.navigate_extract_modal_dir(path, true, true);
            }
            HitAction::ExtractModalSelectEntry(idx) => {
                if let Some(ActiveModal::ExtractTo {
                    ref entries,
                    ref mut selected_idx,
                    ref mut dest_input,
                    ref mut new_folder_input,
                    ..
                }) = self.active_modal
                {
                    if let Some(entry) = entries.get(idx) {
                        *selected_idx = Some(idx);
                        *new_folder_input = None;
                        if entry.is_dir {
                            dest_input.set_text(entry.path.to_string_lossy().as_ref(), false);
                        }
                        dest_input.blur();
                    }
                }
            }
            HitAction::ExtractModalNewFolderStart => {
                if let Some(ActiveModal::ExtractTo {
                    ref mut new_folder_input,
                    ref mut dest_input,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    dest_input.blur();
                    let mut inp = TextInput::new("New folder name");
                    inp.set_text("New folder", true);
                    inp.focus(true);
                    *new_folder_input = Some(inp);
                    *scroll_y = 0.0;
                    *target_scroll_y = 0.0;
                }
            }
            HitAction::ExtractModalNewFolderCancel => {
                if let Some(ActiveModal::ExtractTo { ref mut new_folder_input, ref mut dest_input, .. }) = self.active_modal {
                    *new_folder_input = None;
                    dest_input.blur();
                }
            }
            HitAction::ExtractModalNewFolderCreate => {
                let creation = if let Some(ActiveModal::ExtractTo {
                    ref browse_dir,
                    ref mut new_folder_input,
                    ref mut dest_input,
                    ..
                }) = self.active_modal
                {
                    let name = new_folder_input
                        .as_ref()
                        .map(|i| i.text.trim().to_string())
                        .unwrap_or_default();
                    if name.is_empty() {
                        *new_folder_input = None;
                        dest_input.blur();
                        None
                    } else {
                        let target = browse_dir.join(&name);
                        Some((browse_dir.clone(), target))
                    }
                } else {
                    None
                };
                if let Some((parent, target)) = creation {
                    match std::fs::create_dir_all(&target) {
                        Ok(()) => {
                            if let Some(ActiveModal::ExtractTo { ref mut dest_input, ref mut new_folder_input, .. }) = self.active_modal {
                                *new_folder_input = None;
                                dest_input.set_text(target.to_string_lossy().as_ref(), false);
                                dest_input.blur();
                            }
                            self.navigate_extract_modal_dir(parent, false, false);
                        }
                        Err(e) => {
                            self.show_toast_kind(ToastKind::Error, format!("Cannot create folder: {e}"));
                        }
                    }
                }
            }
            HitAction::ExtractModalFocusDest => {
                let mouse_x = self.mouse_x;
                let dest_hit = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::ExtractModalFocusDest))
                    .map(|h| h.rect);
                if let Some(ActiveModal::ExtractTo {
                    ref mut dest_input,
                    ref mut new_folder_input,
                    ..
                }) = self.active_modal
                {
                    *new_folder_input = None;
                    dest_input.focused = true;
                    if let (Some(gfx), Some(r)) = (&self.gfx, dest_hit) {
                        dest_input.on_mouse_down(gfx, FontKey::Ui12, r.inset(7.0, 0.0), mouse_x, Modifiers::default());
                    }
                }
            }
            HitAction::ExtractModalToggleOpenAfter => {
                if let Some(ActiveModal::ExtractTo { ref mut open_after, .. }) = self.active_modal {
                    *open_after = !*open_after;
                }
            }
            HitAction::ExtractModalToggleOverwrite => {
                if let Some(ActiveModal::ExtractTo { ref mut overwrite, .. }) = self.active_modal {
                    *overwrite = !*overwrite;
                }
            }
            HitAction::ExtractModalSubmit => {
                let mut err_toast = false;
                let mut submitted = None;
                if let Some(ActiveModal::ExtractTo { ref archive, ref mut dest_input, open_after, overwrite, .. }) = self.active_modal {
                    let trimmed = dest_input.text.trim().to_string();
                    if trimmed.is_empty() {
                        dest_input.focus(false);
                        err_toast = true;
                    } else {
                        submitted = Some((archive.clone(), PathBuf::from(trimmed), open_after, overwrite));
                    }
                }
                if err_toast {
                    self.focus = FocusField::Modal;
                    self.show_toast_kind(ToastKind::Error, "Enter a destination folder");
                } else if let Some((archive, dest, open_after, overwrite)) = submitted {
                    self.active_modal = None;
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    self.start_extract(archive, crate::fs::archive::ExtractMode::Here, Some(dest), open_after, overwrite);
                }
            }
            HitAction::CloudOpenDownload(idx) => {
                if let Some(spec) = crate::fs::SUPPORTED_CLOUD_PROVIDERS.get(idx) {
                    let spec_provider = crate::fs::CloudProvider::from_name(spec.name);
                    if let Some(info) = self
                        .places
                        .cloud_drives
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(spec.name) || (spec_provider != crate::fs::CloudProvider::Other && c.provider == spec_provider))
                        .cloned()
                    {
                        self.navigate_to(self.active_pane_idx, info.path, true);
                    } else {
                        ops::open_url(spec.info_url);
                    }
                }
            }
            HitAction::ToggleSearchChip(tok) => {
                self.toggle_search_chip_token(tok);
            }
            HitAction::ToggleSearchRegex => {
                let idx = self.active_pane_idx;
                self.panes[idx].search_regex_mode = !self.panes[idx].search_regex_mode;
                self.apply_filter_and_sort(idx);
            }
            HitAction::SaveCurrentSearch => {
                let q = self.search_input.text.trim().to_string();
                if q.is_empty() {
                    self.show_toast("Type a search query first");
                } else {
                    let regex_mode = self.active_pane().search_regex_mode;
                    let name = q.chars().take(24).collect::<String>();
                    self.settings.saved_searches.retain(|s| !s.query.eq_ignore_ascii_case(&q));
                    self.settings.saved_searches.push(theme::SavedSearch {
                        name,
                        query: q,
                        regex_mode,
                    });
                    if self.settings.saved_searches.len() > 16 {
                        self.settings.saved_searches.remove(0);
                    }
                    self.settings.save();
                    self.show_toast("Saved search filter");
                }
            }
            HitAction::ApplySavedSearch(idx) => {
                if let Some(ss) = self.settings.saved_searches.get(idx).cloned() {
                    let pane_idx = self.active_pane_idx;
                    self.panes[pane_idx].search_regex_mode = ss.regex_mode;
                    self.search_input.set_text(ss.query, false);
                    self.apply_filter_and_sort(pane_idx);
                }
            }
            HitAction::DeleteSavedSearch(idx) => {
                if idx < self.settings.saved_searches.len() {
                    self.settings.saved_searches.remove(idx);
                    self.settings.save();
                }
            }
            HitAction::CtxPermissions(path) => {
                self.active_menu = None;
                let info = ops::read_ntfs_permissions(&path);
                self.active_modal = Some(ActiveModal::Permissions {
                    path,
                    info,
                    scroll_y: 0.0,
                    target_scroll_y: 0.0,
                    max_scroll: 0.0,
                });
                self.focus = FocusField::Modal;
            }
            HitAction::CompressOpenModal(sources) => {
                self.active_menu = None;
                if sources.is_empty() {
                    self.show_toast("Select item(s) to compress");
                } else if self.active_pane().archive.is_some() {
                    self.show_toast_kind(ToastKind::Warning, "Extract items before re-compressing");
                } else {
                    let dest_dir = self.active_pane().dir.clone();
                    let stem = sources[0]
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("archive")
                        .to_string();
                    let mut name_input = TextInput::new("Archive filename");
                    name_input.set_text(stem, true);
                    name_input.focus(true);
                    let password_input = TextInput::new("Optional password (7z only)");
                    self.active_modal = Some(ActiveModal::CompressArchive {
                        sources,
                        name_input,
                        dest_dir,
                        format: crate::fs::archive::ArchiveFormat::Zip,
                        store_only: false,
                        password_input,
                        focus_field: 0,
                    });
                    self.focus = FocusField::Modal;
                }
            }
            HitAction::CompressSetFormat(fmt) => {
                if let Some(ActiveModal::CompressArchive { ref mut format, .. }) = self.active_modal {
                    *format = fmt;
                }
            }
            HitAction::CompressToggleStore => {
                if let Some(ActiveModal::CompressArchive { ref mut store_only, .. }) = self.active_modal {
                    *store_only = !*store_only;
                }
            }
            HitAction::CompressField(field) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::CompressField(f) if f == field))
                    .map(|h| h.rect);
                if let Some(ActiveModal::CompressArchive { ref mut name_input, ref mut password_input, ref mut focus_field, .. }) = self.active_modal {
                    *focus_field = field;
                    name_input.focused = field == 0;
                    password_input.focused = field == 1;
                    if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                        if field == 0 {
                            name_input.on_mouse_down(gfx, FontKey::Ui12, r.inset(10.0, 0.0), mouse_x, mods);
                        } else {
                            password_input.on_mouse_down(gfx, FontKey::Ui12, r.inset(10.0, 0.0), mouse_x, mods);
                        }
                    }
                }
            }
            HitAction::CompressSubmit => {
                if let Some(ActiveModal::CompressArchive { sources, name_input, dest_dir, format, store_only, password_input, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let raw_stem = name_input.text.trim();
                    let stem = if raw_stem.is_empty() { "archive" } else { raw_stem };
                    let ext = format.extension();
                    let clean_stem = stem.strip_suffix(&format!(".{ext}")).unwrap_or(stem);
                    let dest = ops::unique_path_in_dir(&dest_dir, clean_stem, Some(ext));
                    let pass = if password_input.text.is_empty() { None } else { Some(password_input.text) };
                    let opts = crate::fs::archive::ArchiveCompressOpts {
                        format,
                        store_only,
                        password: pass,
                    };
                    let (job_id, ctrl) = self.fs.start_compress_archive(sources, dest.clone(), opts);
                    self.transfer_controls.insert(job_id, ctrl);
                    if self.transfer_active.is_none() {
                        self.transfer_history_job_id = job_id;
                        self.transfer_speed_history.clear();
                        self.transfer_peak_bps = 0.0;
                        self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
                            job_id,
                            kind: crate::fs::transfer::TransferKind::Compress,
                            label: format!("Compressing to {}", dir_title(&dest)),
                            source_label: dir_title(&dest_dir),
                            dest_label: dir_title(&dest),
                            current_item: String::new(),
                            completed_items: 0,
                            total_items: 1,
                            completed_bytes: 0,
                            total_bytes: 0,
                            bytes_per_sec: 0.0,
                            eta_secs: None,
                            paused: false,
                        });
                    } else {
                        self.transfer_queued += 1;
                    }
                }
            }
            HitAction::SelectPatternOpen => {
                self.active_menu = None;
                let mut input = TextInput::new("e.g. *.png or ^img_\\d+");
                input.set_text("*", true);
                input.focus(true);
                self.active_modal = Some(ActiveModal::SelectPattern {
                    pane_id: self.active_pane_idx,
                    input,
                    use_regex: false,
                });
                self.focus = FocusField::Modal;
            }
            HitAction::SelectPatternToggle => {
                if let Some(ActiveModal::SelectPattern { ref mut use_regex, .. }) = self.active_modal {
                    *use_regex = !*use_regex;
                }
            }
            HitAction::SelectPatternSubmit => {
                if let Some(ActiveModal::SelectPattern { pane_id, input, use_regex }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(pane_id);
                    let pat = input.text.trim().to_string();
                    if !pat.is_empty() && pane_id < self.panes.len() {
                        let fsizes = &self.folder_sizes;
                        let pane = &mut self.panes[pane_id];
                        let rx = if use_regex { SimpleRegex::compile(&pat).ok() } else { None };
                        let parsed = parse_query(&pat);
                        let tok = tokenize_text(&parsed.text);
                        pane.selected.clear();
                        pane.primary_selected = None;
                        let mut first = None;
                        for e in &pane.visible_entries {
                            let matched = if let Some(ref re) = rx {
                                re.is_match(&e.name)
                            } else if !use_regex {
                                matches_filters(&e.name, &e.ext, e.is_dir, e.size, e.modified_unix, e.tag, &parsed, now_unix_secs())
                                    && (tok.is_empty() || matches_name_tokens(&e.name.to_ascii_lowercase(), &tok))
                            } else {
                                false
                            };
                            if matched {
                                if first.is_none() {
                                    first = Some(e.path.clone());
                                }
                                pane.selected.insert(e.path.clone());
                            }
                        }
                        pane.primary_selected = first;
                        pane.refresh_selected_bytes(fsizes);
                        let sel_cnt = pane.selected.len();
                        self.show_toast(format!("Selected {sel_cnt} item(s)"));
                    }
                }
            }
            HitAction::ComparePanesToggle => {
                if !self.dual_pane {
                    self.show_toast_kind(ToastKind::Warning, "Open dual pane first (Ctrl+\\)");
                } else {
                    let next = !self.panes.iter().any(|p| p.compare_active);
                    for p in &mut self.panes {
                        p.compare_active = next;
                        if !next {
                            p.compare_status.clear();
                        }
                    }
                    if next {
                        self.recompute_pane_comparison();
                        self.show_toast("Comparing folders across both panes");
                    } else {
                        self.show_toast("Folder comparison hidden");
                    }
                }
            }
            HitAction::ToggleListCol(kind) => {
                match kind {
                    ListColResizeKind::Modified => self.settings.list_show_modified = !self.settings.list_show_modified,
                    ListColResizeKind::Type => self.settings.list_show_type = !self.settings.list_show_type,
                    ListColResizeKind::Size => self.settings.list_show_size = !self.settings.list_show_size,
                    ListColResizeKind::Name => {}
                }
                self.settings.save();
            }
            HitAction::ColHeaderResizeStart(kind) => {
                if button == MouseButton::Left {
                    let eff = self.list_effective_col_widths((self.layout.pane_primary.w - 32.0).max(200.0));
                    let cur_w = match kind {
                        ListColResizeKind::Name => if self.settings.list_col_widths[0] > 1.0 { self.settings.list_col_widths[0] } else { eff.0 },
                        ListColResizeKind::Modified => if self.settings.list_col_widths[1] > 1.0 { self.settings.list_col_widths[1] } else { eff.1 },
                        ListColResizeKind::Type => if self.settings.list_col_widths[2] > 1.0 { self.settings.list_col_widths[2] } else { eff.2 },
                        ListColResizeKind::Size => if self.settings.list_col_widths[3] > 1.0 { self.settings.list_col_widths[3] } else { eff.3 },
                    };
                    self.list_col_drag = Some(ListColDragState {
                        kind,
                        start_x: self.mouse_x,
                        start_w: cur_w,
                    });
                    win.set_capture();
                }
            }
            HitAction::ColHeaderResetWidths => {
                self.active_menu = None;
                self.settings.list_col_widths = [0.0; 4];
                self.settings.list_show_modified = true;
                self.settings.list_show_type = true;
                self.settings.list_show_size = true;
                self.settings.save();
            }
            HitAction::UndoAction => self.undo_last(),
            HitAction::RedoAction => self.redo_last(),
            HitAction::SmbAuthField(field) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::SmbAuthField(f) if f == field))
                    .map(|h| h.rect);
                if let Some(ActiveModal::SmbAuth { ref mut user_input, ref mut pass_input, ref mut focus_field, .. }) = self.active_modal {
                    *focus_field = field;
                    user_input.focused = field == 0;
                    pass_input.focused = field == 1;
                    if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                        if field == 0 {
                            user_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(10.0, 0.0), mouse_x, mods);
                        } else {
                            pass_input.on_mouse_down(gfx, FontKey::Mono12, r.inset(10.0, 0.0), mouse_x, mods);
                        }
                    }
                }
            }
            HitAction::SmbAuthSubmit => {
                if let Some(ActiveModal::SmbAuth { unc, drive_letter, user_input, pass_input, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    self.pending_smb_drive_letter = drive_letter.clone();
                    self.fs.request_connect_network(
                        unc.clone(),
                        drive_letter,
                        Some(user_input.text.trim().to_string()),
                        Some(pass_input.text),
                    );
                    self.show_toast(format!("Authenticating to {unc}..."));
                }
            }
            HitAction::GitCherryPick(sha) => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let tkey = Self::git_toast_key(&root);
                    let _ = self.git.tx.send(GitCommand::CherryPick { repo_root: root, sha });
                    self.show_toast_keyed(tkey, ToastKind::Loading, "Cherry-picking commit...");
                }
            }
            HitAction::GitResetPrompt { repo_root, sha, mode } => {
                let mode_str = mode.as_flag();
                let short: String = sha.chars().take(7).collect();
                let danger = matches!(mode, crate::git::GitResetMode::Hard);
                self.active_modal = Some(ActiveModal::Confirm {
                    title: format!("Reset branch ({mode_str})?"),
                    message: format!("Reset current branch to {short} using {mode_str}?"),
                    confirm_label: "Reset",
                    danger,
                    action: ConfirmAction::GitReset { repo_root, sha, mode },
                });
                self.focus = FocusField::Modal;
            }
            HitAction::GitSubmodulesOpen => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let gid = self.active_pane().git_gen;
                    let _ = self.git.tx.send(GitCommand::LoadSubmodules { gen_id: gid, repo_root: root.clone() });
                    let cached = self.active_pane().git_tree.submodules.clone();
                    self.active_modal = Some(ActiveModal::Submodules {
                        repo_root: root,
                        items: cached,
                        scroll_y: 0.0,
                    });
                    self.focus = FocusField::Modal;
                }
            }
            HitAction::GitSubmoduleUpdate(path) => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let tkey = Self::git_toast_key(&root);
                    let p_opt = if path.is_empty() { None } else { Some(path) };
                    let _ = self.git.tx.send(GitCommand::SubmoduleUpdate {
                        repo_root: root,
                        init: true,
                        recursive: true,
                        path: p_opt,
                    });
                    self.show_toast_keyed(tkey, ToastKind::Loading, "Updating submodule(s)...");
                }
            }
            HitAction::GitBlameOpen(path) => {
                if let Some(root) = self.active_pane().git.as_ref().map(|g| g.root.clone()) {
                    let gid = self.preview.gen_id;
                    let _ = self.git.tx.send(GitCommand::LoadBlame {
                        gen_id: gid,
                        repo_root: root,
                        path: path.clone(),
                    });
                    self.active_modal = Some(ActiveModal::GitBlame {
                        path,
                        lines: Ok(Vec::new()),
                        scroll_y: 0.0,
                        target_scroll_y: 0.0,
                        max_scroll: 0.0,
                    });
                    self.focus = FocusField::Modal;
                }
            }
            HitAction::GitInteractiveRebaseOpen { repo_root, onto_sha } => {
                let gid = self.active_pane().git_tree.history_gen;
                let _ = self.git.tx.send(GitCommand::LoadInteractiveRebase {
                    gen_id: gid,
                    repo_root,
                    onto_sha,
                });
                self.show_toast("Loading commits for interactive rebase...");
            }
            HitAction::GitRebaseSelect(idx) => {
                if let Some(ActiveModal::GitInteractiveRebase { ref mut selected, ref entries, .. }) = self.active_modal {
                    if idx < entries.len() {
                        *selected = idx;
                    }
                }
            }
            HitAction::GitRebaseMoveUp(idx) => {
                if let Some(ActiveModal::GitInteractiveRebase { ref mut entries, ref mut selected, .. }) = self.active_modal {
                    if idx > 0 && idx < entries.len() {
                        entries.swap(idx, idx - 1);
                        *selected = idx - 1;
                    }
                }
            }
            HitAction::GitRebaseMoveDown(idx) => {
                if let Some(ActiveModal::GitInteractiveRebase { ref mut entries, ref mut selected, .. }) = self.active_modal {
                    if idx + 1 < entries.len() {
                        entries.swap(idx, idx + 1);
                        *selected = idx + 1;
                    }
                }
            }
            HitAction::GitRebaseCycleAction(idx) => {
                if let Some(ActiveModal::GitInteractiveRebase { ref mut entries, .. }) = self.active_modal {
                    if let Some(e) = entries.get_mut(idx) {
                        use crate::git::GitRebaseTodoAction as A;
                        e.action = match e.action {
                            A::Pick => A::Reword,
                            A::Reword => A::Edit,
                            A::Edit => A::Squash,
                            A::Squash => A::Fixup,
                            A::Fixup => A::Drop,
                            A::Drop => A::Pick,
                        };
                    }
                }
            }
            HitAction::GitRebaseSubmit => {
                if let Some(ActiveModal::GitInteractiveRebase { repo_root, onto_sha, entries, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let tkey = Self::git_toast_key(&repo_root);
                    let _ = self.git.tx.send(GitCommand::RunInteractiveRebase {
                        repo_root,
                        onto_sha,
                        entries,
                    });
                    self.show_toast_keyed(tkey, ToastKind::Loading, "Running interactive rebase...");
                }
            }
            HitAction::GitAskpassSubmit => {
                if let Some(ActiveModal::GitAskpass { req_id, input, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let _ = self.git.tx.send(GitCommand::RespondAskpass {
                        id: req_id,
                        response: Some(input.text),
                    });
                }
            }
            HitAction::GitAskpassCancel => {
                if let Some(ActiveModal::GitAskpass { req_id, .. }) = self.active_modal.take() {
                    self.focus = FocusField::Pane(self.active_pane_idx);
                    let _ = self.git.tx.send(GitCommand::RespondAskpass {
                        id: req_id,
                        response: None,
                    });
                }
            }
            HitAction::DiffSearchOpen => {
                let pane_idx = self.active_pane_idx;
                if self.panes[pane_idx].git_mode && (self.panes[pane_idx].git_tree_open || self.panes[pane_idx].git_changes_only) {
                    self.panes[pane_idx].git_tree.diff_search.open = true;
                    self.panes[pane_idx].git_tree.diff_search.input.focus(true);
                } else if self.preview_open {
                    self.preview.diff_search.open = true;
                    self.preview.diff_search.input.focus(true);
                }
            }
            HitAction::DiffSearchClose => {
                let pane_idx = self.active_pane_idx;
                self.panes[pane_idx].git_tree.diff_search.open = false;
                self.panes[pane_idx].git_tree.diff_search.input.blur();
                self.preview.diff_search.open = false;
                self.preview.diff_search.input.blur();
            }
            HitAction::DiffSearchNext => {
                let ds = if self.active_pane().git_mode && (self.active_pane().git_tree_open || self.active_pane().git_changes_only) {
                    &mut self.panes[self.active_pane_idx].git_tree.diff_search
                } else {
                    &mut self.preview.diff_search
                };
                if !ds.matches.is_empty() {
                    ds.active_match = (ds.active_match + 1) % ds.matches.len();
                }
            }
            HitAction::DiffSearchPrev => {
                let ds = if self.active_pane().git_mode && (self.active_pane().git_tree_open || self.active_pane().git_changes_only) {
                    &mut self.panes[self.active_pane_idx].git_tree.diff_search
                } else {
                    &mut self.preview.diff_search
                };
                if !ds.matches.is_empty() {
                    ds.active_match = (ds.active_match + ds.matches.len() - 1) % ds.matches.len();
                }
            }
            HitAction::StartShortcutRecord(id) => {
                if let Some(ActiveModal::Settings { ref mut recording_shortcut, .. }) = self.active_modal {
                    *recording_shortcut = Some(id);
                }
            }
            HitAction::ClearShortcut(id) => {
                self.settings.custom_shortcuts.remove(&id);
                self.settings.save();
                self.show_toast("Shortcut reset to default");
            }
            HitAction::SettingsBangField(field) => {
                let mouse_x = self.mouse_x;
                let hit_rect = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| matches!(h.action, HitAction::SettingsBangField(f) if f == field))
                    .map(|h| h.rect);
                if let Some(ActiveModal::Settings {
                    ref mut bang_trigger_input,
                    ref mut bang_name_input,
                    ref mut bang_url_input,
                    ref mut bang_focus,
                    ref mut focus_search,
                    ref mut custom_hex_input,
                    ref mut search_input,
                    ..
                }) = self.active_modal
                {
                    *focus_search = false;
                    search_input.blur();
                    custom_hex_input.blur();
                    *bang_focus = field;
                    bang_trigger_input.focused = field == 0;
                    bang_name_input.focused = field == 1;
                    bang_url_input.focused = field == 2;
                    if let (Some(gfx), Some(r)) = (&self.gfx, hit_rect) {
                        let inp = match field {
                            0 => bang_trigger_input,
                            1 => bang_name_input,
                            _ => bang_url_input,
                        };
                        inp.on_mouse_down(gfx, FontKey::Ui12, r.inset(8.0, 0.0), mouse_x, mods);
                    }
                }
            }
            HitAction::AddCustomBang => {
                if let Some(ActiveModal::Settings {
                    ref mut bang_trigger_input,
                    ref mut bang_name_input,
                    ref mut bang_url_input,
                    ..
                }) = self.active_modal
                {
                    let trig = bang_trigger_input.text.trim().trim_start_matches('!').to_ascii_lowercase();
                    let name = bang_name_input.text.trim().to_string();
                    let url = bang_url_input.text.trim().to_string();
                    if trig.is_empty() || url.is_empty() {
                        self.show_toast_kind(ToastKind::Warning, "Enter bang trigger and URL template");
                    } else {
                        self.settings.custom_bangs.retain(|b| !b.trigger.eq_ignore_ascii_case(&trig));
                        self.settings.custom_bangs.push(theme::CustomBang {
                            trigger: trig,
                            name: if name.is_empty() { "Custom Search".into() } else { name },
                            url_template: url,
                        });
                        bang_trigger_input.set_text("", false);
                        bang_name_input.set_text("", false);
                        bang_url_input.set_text("", false);
                        self.settings.save();
                        self.show_toast("Custom web bang added");
                    }
                }
            }
            HitAction::RemoveCustomBang(idx) => {
                if idx < self.settings.custom_bangs.len() {
                    self.settings.custom_bangs.remove(idx);
                    self.settings.save();
                }
            }
        }
    }

    fn drain_async_events(&mut self) -> bool {
        let mut dirty = false;
        if self.needs_post_show_init {
            self.finish_post_show_init();
            dirty = true;
        }
        let catalog_len = self.shell_verbs.catalog.read().len();
        if catalog_len != self.last_verb_catalog_len {
            self.last_verb_catalog_len = catalog_len;
            let catalog_snapshot = self.shell_verbs.catalog.read().clone();
            if !catalog_snapshot.is_empty() {
                self.ensure_verb_icons(&catalog_snapshot);
                dirty = true;
            }
        }
        while let Ok(evt) = self.fs.rx.try_recv() {
            dirty = true;
            match evt {
                FsEvent::ExtractDirLoaded { gen_id, dir, entries } => {
                    let preload_list: Vec<FileEntry> = entries.iter().take(48).cloned().collect();
                    if let Some(ActiveModal::ExtractTo {
                        browse_dir: ref mut bdir,
                        entries: ref mut modal_entries,
                        load_gen,
                        loading: ref mut modal_loading,
                        selected_idx: ref mut sel_idx,
                        ..
                    }) = self.active_modal
                    {
                        if load_gen == gen_id {
                            *bdir = dir;
                            *modal_entries = entries;
                            *modal_loading = false;
                            *sel_idx = None;
                        }
                    }
                    let mut to_probe = Vec::new();
                    for entry in &preload_list {
                        if entry.is_dir && self.probed_dirs.insert(entry.path.clone()) {
                            to_probe.push(entry.path.clone());
                        }
                        self.queue_entry_icon(entry, 48);
                    }
                    if !to_probe.is_empty() {
                        self.fs.request_icon_req(IconRequest::DirProbeBatch { paths: to_probe });
                    }
                }
                FsEvent::DirLoaded { pane_id, gen_id, dir, entries } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.scan_gen == gen_id {
                            pane.dir = dir.clone();
                            pane.raw_entries = entries;
                            if pane.is_search_mode {
                                pane.loading = false;
                            } else {
                                pane.loading = false;
                                let visible_paths: Vec<PathBuf> = pane.raw_entries.iter().take(120).map(|e| e.path.clone()).collect();
                                let select_target = self.pending_select_paths[pane_id.min(1)].take();
                                self.apply_filter_and_sort_with_scroll(pane_id, true);
                                if let Some(target) = select_target {
                                    let target_s = target.to_string_lossy().to_ascii_lowercase();
                                    if let Some(idx) = self.panes[pane_id]
                                        .visible_entries
                                        .iter()
                                        .position(|e| e.path.to_string_lossy().to_ascii_lowercase() == target_s)
                                    {
                                        self.select_index(pane_id, idx, Modifiers::default());
                                    }
                                }
                                let g_gen = self.git.inspect_dir(pane_id, dir, visible_paths);
                                self.panes[pane_id].git_gen = g_gen;
                            }
                        }
                    }
                }
                FsEvent::SearchResults { pane_id, gen_id, query, mut entries, done } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.search_gen == gen_id && pane.is_search_mode {
                            if done || pane.sort_by != SortBy::Name || !pane.sort_asc {
                                if pane.sort_by == SortBy::Name && pane.sort_asc {
                                    let q_low = parse_query(&query).text.trim().to_ascii_lowercase();
                                    let rank = |e: &FileEntry| -> u8 {
                                        if q_low.is_empty() {
                                            return 2;
                                        }
                                        let n = e.name.to_ascii_lowercase();
                                        if n == q_low {
                                            0
                                        } else if n.starts_with(&q_low) {
                                            1
                                        } else {
                                            2
                                        }
                                    };
                                    entries.sort_by(|a, b| {
                                        rank(a)
                                            .cmp(&rank(b))
                                            .then_with(|| b.is_dir.cmp(&a.is_dir))
                                            .then_with(|| cmp_ascii_ci(&a.name, &b.name))
                                    });
                                } else {
                                    sort_entries_with_group(&mut entries, pane.sort_by, pane.sort_asc, GroupBy::None);
                                }
                            }
                            pane.visible_entries = entries;
                            pane.anchor_idx = None;
                            pane.loading = !done;
                            pane.refresh_entry_flags();
                            pane.refresh_selected_bytes(&self.folder_sizes);
                        }
                    }
                    self.prequeue_pane_viewport_icons(pane_id);
                }
                FsEvent::DirChanged { dir } => {
                    let throttle_xfer = self.transfer_active.is_some()
                        && self.last_transfer_refresh_at.elapsed().as_millis() < 1200;
                    if !throttle_xfer {
                        if self.transfer_active.is_some() {
                            self.last_transfer_refresh_at = Instant::now();
                        }
                        self.dir_exists_cache.borrow_mut().clear();
                        self.invalidate_folder_size_tree(&dir);
                        self.dir_non_empty.remove(&dir);
                        self.dir_non_empty.retain(|p, _| p.parent() != Some(dir.as_path()));
                        self.probed_dirs.remove(&dir);
                        self.probed_dirs.retain(|p| p.parent() != Some(dir.as_path()));
                        for idx in 0..self.panes.len() {
                            let p = &self.panes[idx];
                            if p.dir == dir
                                && !p.is_search_mode
                                && !p.is_home_view
                                && !p.is_recycle_view
                                && !p.is_cloud_view
                                && !p.is_network_view
                                && p.ftp.is_none()
                                && p.active_tag_view.is_none()
                            {
                                self.load_pane_dir(idx, dir.clone(), false);
                            }
                        }
                    }
                }
                FsEvent::DirOccupancy { states } => {
                    if self.dir_non_empty.len() > 4096 {
                        prune_half_map(&mut self.dir_non_empty);
                    }
                    if self.probed_dirs.len() > 4096 {
                        let mut drop_n = self.probed_dirs.len() / 2;
                        self.probed_dirs.retain(|_| {
                            if drop_n > 0 {
                                drop_n -= 1;
                                false
                            } else {
                                true
                            }
                        });
                    }
                    for (p, non_empty) in states {
                        self.dir_non_empty.insert(p, non_empty);
                    }
                }
                FsEvent::FolderDirtyHint { children } => {
                    for child in children {
                        self.folder_sizes.remove(&child);
                        self.requested_fsizes.remove(&child);
                        self.dir_non_empty.remove(&child);
                        self.probed_dirs.remove(&child);
                        for anc in child.ancestors().skip(1) {
                            self.folder_sizes.remove(anc);
                            self.requested_fsizes.remove(anc);
                        }
                    }
                }
                FsEvent::FolderSizeBatchReady { updates } => {
                    if self.folder_sizes.len() > 8192 {
                        prune_half_map(&mut self.folder_sizes);
                        self.requested_fsizes.retain(|p| self.folder_sizes.contains_key(p));
                    }
                    let mut any_final = false;
                    for (path, bytes, approx, is_final) in updates {
                        self.requested_fsizes.remove(&path);
                        if !is_final && self.folder_sizes.contains_key(&path) {
                            continue;
                        }
                        if is_final {
                            any_final = true;
                        }
                        self.folder_sizes.insert(path, (bytes, approx));
                    }
                    let folders_first = self.settings.folders_first;
                    let natural_sort = self.settings.natural_sort;
                    let do_resort = any_final && self.last_fsize_sort_at.elapsed().as_millis() >= 250;
                    if do_resort {
                        self.last_fsize_sort_at = Instant::now();
                    }
                    for pane in &mut self.panes {
                        pane.refresh_selected_bytes(&self.folder_sizes);
                        if do_resort && pane.sort_by == SortBy::Size && !pane.is_search_mode && pane.group_by == GroupBy::None {
                            sort_entries_configured(
                                &mut pane.visible_entries,
                                pane.sort_by,
                                pane.sort_asc,
                                GroupBy::None,
                                folders_first,
                                natural_sort,
                                &self.folder_sizes,
                            );
                        }
                    }
                }
                FsEvent::NetworkLoaded { pane_id, gen_id, container, entries } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.scan_gen == gen_id && pane.is_network_view {
                            pane.network_container = container;
                            pane.raw_entries = entries;
                            pane.loading = false;
                            pane.visible_entries = pane.raw_entries.clone();
                            pane.refresh_entry_flags();
                            pane.refresh_selected_bytes(&self.folder_sizes);
                        }
                    }
                    self.prequeue_pane_viewport_icons(pane_id);
                }
                FsEvent::HomeLoaded { pane_id, gen_id, drives, recent } => {
                    let filtered_recent: Vec<FileEntry> = recent
                        .into_iter()
                        .filter(|e| {
                            !self
                                .settings
                                .hidden_recent_paths
                                .iter()
                                .any(|h| h.to_string_lossy().eq_ignore_ascii_case(&e.path.to_string_lossy()))
                        })
                        .collect();
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.scan_gen == gen_id && pane.is_home_view {
                            pane.home_drives = drives;
                            pane.raw_entries = filtered_recent.clone();
                            pane.visible_entries = filtered_recent;
                            pane.loading = false;
                            pane.refresh_entry_flags();
                            pane.refresh_selected_bytes(&self.folder_sizes);
                        }
                    }
                    self.prequeue_pane_viewport_icons(pane_id);
                    self.request_cloud_usage(false);
                }
                FsEvent::RecycleBinLoaded { pane_id, gen_id, entries } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.scan_gen == gen_id && pane.is_recycle_view {
                            pane.raw_entries = entries.clone();
                            pane.visible_entries = entries;
                            pane.loading = false;
                            pane.refresh_entry_flags();
                            pane.refresh_selected_bytes(&self.folder_sizes);
                        }
                    }
                    self.prequeue_pane_viewport_icons(pane_id);
                }
                FsEvent::PreviewLoaded { gen_id, data } => {
                    if self.preview.gen_id == gen_id {
                        if let crate::fs::QuickPreviewData::Image {
                            ref path,
                            decoded: Some(ref dec),
                            ..
                        } = data
                        {
                            if self.preview.image_bmp.as_ref().map(|(p, _)| p) != Some(path) {
                                if let Some(bmp) = self
                                    .gfx
                                    .as_ref()
                                    .and_then(|g| g.create_bitmap_from_bgra(dec.0, dec.1, &dec.2))
                                {
                                    self.preview.image_bmp = Some((path.clone(), bmp));
                                }
                            }
                        }
                        self.preview.data = Some(data);
                    }
                }
                FsEvent::PdfPageLoaded {
                    gen_id,
                    path: _,
                    page_idx,
                    png_bytes,
                } => {
                    if self.preview.gen_id == gen_id {
                        if let Some(bmp) = self.gfx.as_ref().and_then(|g| g.load_bitmap_from_bytes(&png_bytes, 1024)) {
                            if self.preview.pdf_pages.len() >= 24 {
                                let drop_key = self
                                    .preview
                                    .pdf_pages
                                    .keys()
                                    .copied()
                                    .max_by_key(|k| k.abs_diff(page_idx));
                                if let Some(dk) = drop_key {
                                    self.preview.pdf_pages.remove(&dk);
                                    self.preview.pdf_requested.remove(&dk);
                                }
                            }
                            self.preview.pdf_pages.insert(page_idx, bmp);
                        }
                    }
                }
                FsEvent::HashComputed { path, sha256 } => {
                    if self.preview.sha256.len() >= 256 {
                        prune_half_map(&mut self.preview.sha256);
                    }
                    self.preview.sha256.insert(path, sha256);
                }
                FsEvent::MultiHashComputed { gen_id: _, path, digest } => {
                    if self.preview.sha256.len() >= 256 {
                        prune_half_map(&mut self.preview.sha256);
                    }
                    if self.preview.multi_hashes.len() >= 128 {
                        prune_half_map(&mut self.preview.multi_hashes);
                    }
                    self.preview.sha256.insert(path.clone(), digest.sha256.clone());
                    self.preview.multi_hashes.insert(path, digest);
                }
                FsEvent::NetworkConnectResult { req_id: _, unc, result, auth_required } => {
                    let drive_letter = self.pending_smb_drive_letter.take();
                    match result {
                        Ok(mapped_root) => {
                            self.record_saved_network(&unc);
                            if mapped_root.is_some() {
                                self.places.drives = crate::fs::enumerate_drives();
                                self.rebuild_sidebar();
                            }
                            let dest = mapped_root.unwrap_or_else(|| PathBuf::from(&unc));
                            let idx = self.active_pane_idx;
                            self.navigate_to(idx, dest, true);
                        }
                        Err(e) if auth_required => {
                            let mut user_input = TextInput::new("DOMAIN\\username or user");
                            user_input.focus(false);
                            let mut pass_input = TextInput::new("Password");
                            pass_input.masked = true;
                            self.active_modal = Some(ActiveModal::SmbAuth {
                                unc,
                                drive_letter,
                                user_input,
                                pass_input,
                                focus_field: 0,
                                error: Some(e),
                            });
                            self.focus = FocusField::Modal;
                        }
                        Err(e) => {
                            self.show_toast_kind(ToastKind::Error, format!("Network error: {e}"));
                        }
                    }
                }
                FsEvent::IconReady { key, payload } => {
                    self.pending_icon_uploads.push_back((key, payload));
                }
                FsEvent::ShellNewReady { items } => {
                    self.shell_new_items = items;
                    self.ensure_shell_new_icons();
                }
                FsEvent::PlacesReady { cloud_drives, mtp_drives } => {
                    self.places.cloud_drives = cloud_drives;
                    self.places.drives.retain(|d| !d.id.starts_with("mtp-"));
                    self.places.drives.extend(mtp_drives);
                    self.cloud_key_cache = Self::build_cloud_key_cache(&self.places);
                    self.drive_key_cache = Self::build_drive_key_cache(&self.places);
                    self.special_folder_map = Self::build_special_folder_map(&self.places);
                    self.rebuild_sidebar();
                    self.ensure_installed_cloud_logos_loaded();
                    self.ensure_cloud_logo_key("cloud_logo:gdrive");
                    let gdrive_covered = self.icon_cache.contains_key("cloud_logo:gdrive");
                    let cloud_items: Vec<(usize, crate::fs::CloudDriveInfo)> =
                        self.places.cloud_drives.iter().cloned().enumerate().collect();
                    for (idx, c) in cloud_items {
                        if c.path.as_os_str().is_empty()
                            || (c.provider == crate::fs::CloudProvider::GoogleDrive && gdrive_covered)
                        {
                            continue;
                        }
                        let key = format!("nav:cloud-{idx}");
                        if !self.icon_cache.contains_key(&key) {
                            if let Some(spec) = c.icon_spec {
                                self.request_icon_key(
                                    &key,
                                    IconRequest::IconResource {
                                        key: key.clone(),
                                        spec,
                                    },
                                );
                            } else if c.path.is_dir() {
                                self.request_icon_key(
                                    &key,
                                    IconRequest::PathIconOnly {
                                        key: key.clone(),
                                        path: c.path,
                                        size_px: 48,
                                        is_dir: true,
                                    },
                                );
                            }
                        }
                    }
                    let mtp_list: Vec<(String, PathBuf)> = self
                        .places
                        .drives
                        .iter()
                        .filter(|d| d.id.starts_with("mtp-"))
                        .map(|d| (format!("drive:{}", d.id), d.path.clone()))
                        .collect();
                    for (key, path) in mtp_list {
                        if !self.icon_cache.contains_key(&key) {
                            self.request_icon_key(
                                &key,
                                IconRequest::PathIconOnly {
                                    key: key.clone(),
                                    path,
                                    size_px: 48,
                                    is_dir: true,
                                },
                            );
                        }
                    }
                }
                FsEvent::OpToast { message, toast_key, ok, refresh_dir, select_path, open_dir } => {
                    let nav_dir = if ok == Some(true) { open_dir } else { None };
                    if toast_key.as_deref() == Some("recycle:restore") && ok == Some(true) {
                        self.fs.request_icon_req(IconRequest::RecycleBin { key: "nav:trash".into() });
                        for i in 0..self.panes.len() {
                            if self.panes[i].is_recycle_view {
                                self.load_recycle_bin_view(i, false);
                            } else if self.panes[i].archive.is_none()
                                && self.panes[i].ftp.is_none()
                                && !self.panes[i].is_home_view
                                && !self.panes[i].is_network_view
                                && !self.panes[i].is_cloud_view
                                && self.panes[i].dir.is_dir()
                            {
                                let d = self.panes[i].dir.clone();
                                self.load_pane_dir(i, d, false);
                            }
                        }
                    }
                    if let Some(rdir) = refresh_dir {
                        if let Some(sel) = select_path {
                            let is_active_dir = self.active_pane().archive.is_none()
                                && self.active_pane().ftp.is_none()
                                && self.active_pane().dir == rdir;
                            if is_active_dir {
                                self.pending_select_paths[self.active_pane_idx.min(1)] = Some(sel);
                            }
                        }
                        for i in 0..self.panes.len() {
                            if self.panes[i].archive.is_none()
                                && self.panes[i].ftp.is_none()
                                && !self.panes[i].is_home_view
                                && !self.panes[i].is_recycle_view
                                && !self.panes[i].is_network_view
                                && !self.panes[i].is_cloud_view
                                && self.panes[i].dir == rdir
                            {
                                self.load_pane_dir(i, rdir.clone(), false);
                            }
                        }
                    }
                    if let Some(dir) = nav_dir {
                        self.navigate_to(self.active_pane_idx, dir, true);
                    }
                    let kind = ok
                        .map(|b| if b { ToastKind::Success } else { ToastKind::Error })
                        .unwrap_or_else(|| ToastKind::classify(&message));
                    if let Some(k) = toast_key {
                        self.show_toast_keyed(k, kind, message);
                    } else {
                        self.show_toast_kind(kind, message);
                    }
                }
                FsEvent::TransferProgress { snapshot } => {
                    if self.transfer_history_job_id != snapshot.job_id {
                        self.transfer_history_job_id = snapshot.job_id;
                        self.transfer_speed_history.clear();
                        self.transfer_peak_bps = 0.0;
                    }
                    if !snapshot.paused {
                        if self.transfer_speed_history.len() >= 60 {
                            self.transfer_speed_history.pop_front();
                        }
                        self.transfer_speed_history.push_back(snapshot.bytes_per_sec);
                        if snapshot.bytes_per_sec > self.transfer_peak_bps {
                            self.transfer_peak_bps = snapshot.bytes_per_sec;
                        }
                    }
                    self.transfer_active = Some(snapshot);
                }
                FsEvent::TransferConflict { conflict } => {
                    if let Some(ref mut snap) = self.transfer_active {
                        snap.paused = true;
                    }
                    self.active_modal = Some(ActiveModal::TransferConflict {
                        conflict,
                        apply_to_all: false,
                    });
                    self.focus = FocusField::Modal;
                }
                FsEvent::TransferFinished { result } => {
                    self.transfer_controls.remove(&result.job_id);
                    let recycled_orig = self.pending_recycle_undo.remove(&result.job_id);
                    if self.transfer_active.as_ref().is_some_and(|s| s.job_id == result.job_id) {
                        self.transfer_active = None;
                        self.transfer_hud_rect = crate::gfx::Rect::default();
                        self.transfer_speed_history.clear();
                        self.transfer_peak_bps = 0.0;
                        self.transfer_history_job_id = 0;
                    }
                    if matches!(result.kind, crate::fs::transfer::TransferKind::Move)
                        && !result.is_undo
                        && !result.cancelled
                        && !result.moved_pairs.is_empty()
                    {
                        if let Some(seq) = self.cut_paste_seq.take() {
                            platform::clear_clipboard_if_seq(seq);
                        }
                        self.refresh_clipboard_cache();
                    }
                    self.transfer_queued = self.transfer_queued.saturating_sub(1);
                    if let Some(ActiveModal::TransferConflict { ref conflict, .. }) = self.active_modal {
                        if conflict.job_id == result.job_id {
                            self.active_modal = None;
                            self.focus = FocusField::Pane(self.active_pane_idx);
                        }
                    }
                    self.fs.invalidate_search_index();
                    self.dir_exists_cache.borrow_mut().clear();
                    for d in &result.affected_dirs {
                        self.dir_non_empty.remove(d);
                        self.probed_dirs.remove(d);
                        self.invalidate_folder_size_tree(d);
                    }
                    if result.trashed_any {
                        self.fs.request_icon_req(IconRequest::RecycleBin { key: "nav:trash".into() });
                    }
                    if !result.is_undo && !result.cancelled {
                        if !result.moved_pairs.is_empty() {
                            self.push_undo(UndoAction::Move { items: result.moved_pairs.clone() });
                        } else if matches!(
                            result.kind,
                            crate::fs::transfer::TransferKind::Copy | crate::fs::transfer::TransferKind::Duplicate
                        ) && !result.created_paths.is_empty()
                        {
                            self.push_undo(UndoAction::CopyCreated {
                                paths: result.created_paths.clone(),
                            });
                        } else if matches!(result.kind, crate::fs::transfer::TransferKind::DeleteRecycle) {
                            if let Some(orig) = recycled_orig {
                                if !orig.is_empty() && result.succeeded > 0 {
                                    self.push_undo(UndoAction::Recycle { original_paths: orig });
                                }
                            }
                        }
                    }
                    if let Some(sel) = result.primary_select.clone() {
                        self.pending_select_paths[self.active_pane_idx.min(1)] = Some(sel);
                    }
                    for i in 0..self.panes.len() {
                        let p = &self.panes[i];
                        let matches_dir = result.affected_dirs.iter().any(|d| *d == p.dir);
                        if !p.is_home_view
                            && !p.is_network_view
                            && !p.is_cloud_view
                            && p.ftp.is_none()
                            && p.archive.is_none()
                            && p.active_tag_view.is_none()
                            && (matches_dir || (result.trashed_any && p.is_recycle_view))
                        {
                            let d = p.dir.clone();
                            self.load_pane_dir(i, d, false);
                        }
                    }
                    if result.cancelled {
                        self.show_toast_kind(ToastKind::Warning, "Transfer cancelled");
                    } else if let Some(first_err) = result.errors.first() {
                        self.show_toast_kind(ToastKind::Error, format!("{} error(s): {first_err}", result.errors.len()));
                    } else {
                        let verb = if result.is_undo {
                            "Undid".to_string()
                        } else {
                            match result.kind {
                                crate::fs::transfer::TransferKind::Copy => "Copied".into(),
                                crate::fs::transfer::TransferKind::Move => "Moved".into(),
                                crate::fs::transfer::TransferKind::Duplicate => "Duplicated".into(),
                                crate::fs::transfer::TransferKind::DeletePermanent => "Deleted".into(),
                                crate::fs::transfer::TransferKind::DeleteRecycle => "Moved to Recycle Bin".into(),
                                crate::fs::transfer::TransferKind::Compress => "Compressed".into(),
                                crate::fs::transfer::TransferKind::Extract => "Extracted".into(),
                            }
                        };
                        let ms = result.elapsed_ms;
                        let skip_note = if result.skipped > 0 {
                            format!(" · {} skipped", result.skipped)
                        } else {
                            String::new()
                        };
                        let time_note = if ms >= 60_000 {
                            format!(" ({})", crate::fs::format_eta_secs(ms / 1000))
                        } else if ms >= 1000 {
                            format!(" ({:.1}s)", ms as f32 / 1000.0)
                        } else {
                            String::new()
                        };
                        self.show_toast_kind(
                            ToastKind::Success,
                            format!("{verb} {} item(s){skip_note}{time_note}", result.succeeded),
                        );
                    }
                }
                FsEvent::ArchiveLoaded { pane_id, gen_id, archive_path, result } => {
                    let mut load_err: Option<String> = None;
                    let mut should_pop_back = false;
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.archive_gen == gen_id && pane.archive.as_ref().map(|a| &a.archive_path) == Some(&archive_path) {
                            match result {
                                Ok(entries) => {
                                    let tree = Arc::new(entries);
                                    let inner = pane.archive.as_ref().map(|a| a.inner_path.as_str()).unwrap_or("");
                                    let view_entries = crate::fs::archive::entries_in_dir(&tree, &archive_path, inner);
                                    pane.archive_tree = Some((archive_path.clone(), tree));
                                    pane.raw_entries = view_entries;
                                    pane.loading = false;
                                }
                                Err(e) => {
                                    pane.loading = false;
                                    load_err = Some(e);
                                    should_pop_back = true;
                                }
                            }
                        }
                    }
                    if let Some(err) = load_err {
                        self.show_toast_kind(ToastKind::Error, err);
                        if should_pop_back {
                            if let Some(parent_dir) = archive_path.parent().map(|p| p.to_path_buf()) {
                                self.navigate_to(pane_id, parent_dir, false);
                            }
                        }
                    } else if self.panes.get(pane_id).is_some_and(|p| p.archive_gen == gen_id) {
                        self.apply_filter_and_sort_with_scroll(pane_id, true);
                    }
                }
                FsEvent::ArchiveOpenExtracted { result } => match result {
                    Ok(extracted_path) => {
                        if let Err(e) = ops::open_item(&extracted_path) {
                            self.show_toast_kind(ToastKind::Error, format!("Failed to open: {e}"));
                        }
                    }
                    Err(e) => self.show_toast_kind(ToastKind::Error, format!("Open failed: {e}")),
                },
                FsEvent::ArchiveClipExtracted { archive_path, result } => {
                    let tkey = crate::fs::archive_clip_toast_key(&archive_path);
                    match result {
                        Ok(paths) => {
                            let n = paths.len();
                            platform::set_clipboard_files(&paths, false);
                            self.show_toast_keyed(tkey, ToastKind::Success, format!("Copied {n} item(s) from archive"));
                        }
                        Err(e) => self.show_toast_keyed(tkey, ToastKind::Error, format!("Copy failed: {e}")),
                    }
                }
                FsEvent::ArchivePreviewReady {
                    gen_id,
                    virtual_path: _,
                    extracted_path,
                    kind,
                } => {
                    if self.preview.gen_id == gen_id && kind == crate::fs::FileKind::Image {
                        if let Some(bmp) = self.gfx.as_ref().and_then(|g| g.load_bitmap_from_path(&extracted_path, 512)) {
                            self.preview.image_bmp = Some((extracted_path, bmp));
                        }
                    }
                }
                FsEvent::DriveEjected { path, ok, message } => {
                    if ok {
                        self.redirect_panes_under(&path);
                        self.refresh_cloud_drives();
                        self.fs.invalidate_search_index();
                    }
                    let tkey = format!(
                        "eject:{}",
                        path.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase()
                    );
                    self.show_toast_keyed(
                        tkey,
                        if ok { ToastKind::Success } else { ToastKind::Error },
                        message,
                    );
                }
                FsEvent::ImageMounted { pane_id, iso_name, result } => {
                    let tkey = format!("mount:{iso_name}");
                    match result {
                        Ok(Some(drive_root)) => {
                            self.refresh_cloud_drives();
                            self.fs.invalidate_search_index();
                            let letter = drive_root.to_string_lossy().trim_end_matches('\\').to_string();
                            self.show_toast_keyed(tkey, ToastKind::Success, format!("Mounted {iso_name} ({letter})"));
                            let target_pane = pane_id.min(self.panes.len().saturating_sub(1));
                            self.navigate_to(target_pane, drive_root, true);
                        }
                        Ok(None) => {
                            self.refresh_cloud_drives();
                            self.fs.invalidate_search_index();
                            self.show_toast_keyed(tkey, ToastKind::Success, format!("Mounted {iso_name}"));
                        }
                        Err(e) => {
                            self.show_toast_keyed(tkey, ToastKind::Error, format!("Mount failed: {e}"));
                        }
                    }
                }
            }
        }

        while let Ok(ge) = self.git.rx.try_recv() {
            match ge {
                GitEvent::SummaryReady { pane_id, gen_id, summary } => {
                    let mut refresh_changes = false;
                    let mut has_preview_path = None;
                    let mut auto_open_conflict: Option<(PathBuf, Option<PathBuf>)> = None;
                    if let Some(p) = self.panes.get_mut(pane_id) {
                        let matches_cur_repo = summary
                            .as_ref()
                            .map(|s| !p.is_home_view && !p.is_recycle_view && !p.is_network_view && p.dir.starts_with(&s.root))
                            .unwrap_or(false);
                        if p.git_gen == gen_id || (p.git.is_none() && matches_cur_repo) {
                            if let Some(ref s) = summary {
                                if self.pending_conflict_modal_repo.as_ref() == Some(&s.root) && !s.conflict_paths.is_empty() {
                                    auto_open_conflict = Some((s.root.clone(), s.conflict_paths.first().cloned()));
                                }
                            }
                            p.git = summary;
                            refresh_changes = p.git_mode && p.git_changes_only;
                            if pane_id == self.active_pane_idx && self.preview_open {
                                has_preview_path = self.preview.path.clone();
                            }
                        }
                    }
                    if let Some((c_root, c_path)) = auto_open_conflict {
                        self.pending_conflict_modal_repo = None;
                        if self.active_modal.is_none() {
                            self.open_git_conflict_modal(c_root, c_path);
                        }
                    } else if let Some(ref p_repo) = self.pending_conflict_modal_repo {
                        let has_conflicts = self
                            .panes
                            .iter()
                            .any(|p| p.git.as_ref().is_some_and(|g| &g.root == p_repo && !g.conflict_paths.is_empty()));
                        if !has_conflicts {
                            self.pending_conflict_modal_repo = None;
                        }
                    }
                    if let Some(ActiveModal::GitConflict {
                        ref repo_root,
                        ref mut conflict_paths,
                        ref mut active_file,
                        ref mut data,
                        ref mut loading,
                        ref mut scroll_y,
                        ref mut target_scroll_y,
                        ..
                    }) = self.active_modal
                    {
                        if let Some(latest_conflicts) = self
                            .panes
                            .iter()
                            .find_map(|p| p.git.as_ref().filter(|g| &g.root == repo_root).map(|g| g.conflict_paths.clone()))
                        {
                            *conflict_paths = latest_conflicts.clone();
                            if latest_conflicts.is_empty() {
                                *data = None;
                                *loading = false;
                            } else if !latest_conflicts.contains(active_file) {
                                *active_file = latest_conflicts[0].clone();
                                *data = None;
                                *loading = true;
                                *scroll_y = 0.0;
                                *target_scroll_y = 0.0;
                                self.conflict_load_gen = self.conflict_load_gen.wrapping_add(1);
                                let _ = self.git.tx.send(GitCommand::LoadConflict {
                                    gen_id: self.conflict_load_gen,
                                    repo_root: repo_root.clone(),
                                    path: active_file.clone(),
                                });
                            }
                        }
                    }
                    if refresh_changes {
                        self.apply_filter_and_sort(pane_id);
                        self.request_working_diffs(pane_id);
                    }
                    if let Some(sel) = has_preview_path {
                        let in_statuses = self
                            .active_pane()
                            .git
                            .as_ref()
                            .is_some_and(|g| g.statuses.contains_key(&sel));
                        if in_statuses {
                            self.request_diff_for_preview(&sel);
                        } else {
                            self.preview.git_diff = None;
                        }
                    }
                }
                GitEvent::CommitsReady { pane_id, gen_id, repo_root, commits } => {
                    if let Some(p) = self.panes.get_mut(pane_id) {
                        if p.git_gen == gen_id {
                            if let Some(ref mut g) = p.git {
                                if g.root == repo_root {
                                    g.commits.extend(commits);
                                }
                            }
                        }
                    }
                }
                GitEvent::BranchesReady { repo_root, branches } => {
                    for p in &mut self.panes {
                        if let Some(ref mut g) = p.git {
                            if g.root == repo_root {
                                g.branches = branches.clone();
                            }
                        }
                    }
                }
                GitEvent::DiffReady { gen_id, path, staged, lines } => {
                    if self.preview.gen_id == gen_id && self.preview.path.as_ref() == Some(&path) {
                        self.preview.git_diff = Some((path, staged, lines));
                        self.preview.diff_scroll_y = 0.0;
                    }
                }
                GitEvent::HistoryReady {
                    gen_id,
                    repo_root,
                    entries,
                    max_lanes,
                } => {
                    let mut load_first: Option<(usize, String)> = None;
                    let mut remote_for_avatars: Option<String> = None;
                    for (idx, p) in self.panes.iter_mut().enumerate() {
                        if p.git_tree.history_gen == gen_id
                            && p.git_tree.repo_root.as_ref() == Some(&repo_root)
                        {
                            if remote_for_avatars.is_none() {
                                remote_for_avatars = p.git.as_ref().and_then(|g| g.remote_web_url.clone());
                            }
                            p.git_tree.loading_history = false;
                            p.git_tree.max_lanes = max_lanes;
                            p.git_tree.entries = entries.clone();
                            let keep_sel = p
                                .git_tree
                                .selected_sha
                                .as_ref()
                                .is_some_and(|s| p.git_tree.entries.iter().any(|e| &e.full_sha == s));
                            if !keep_sel {
                                if let Some(first_sha) = p.git_tree.entries.first().map(|e| e.full_sha.clone()) {
                                    load_first = Some((idx, first_sha));
                                } else {
                                    p.git_tree.selected_sha = None;
                                }
                            }
                        }
                    }
                    if !entries.is_empty() {
                        let mut seen_keys = HashSet::new();
                        let mut req_authors = Vec::new();
                        for e in &entries {
                            let k = crate::git::author_avatar_key(&e.email, &e.author);
                            if !k.is_empty() && seen_keys.insert(k.clone()) && !self.git_avatars.contains_key(&k) {
                                req_authors.push((e.author.clone(), e.email.clone()));
                            }
                        }
                        if !req_authors.is_empty() {
                            let _ = self.git.tx.send(GitCommand::LoadAvatars {
                                remote_web_url: remote_for_avatars,
                                authors: req_authors,
                            });
                        }
                    }
                    if let Some((idx, sha)) = load_first {
                        self.request_commit_detail(idx, sha);
                    }
                }
                GitEvent::AvatarReady { key, bytes } => {
                    if let Some(bmp) = self.gfx.as_ref().and_then(|g| g.load_circle_bitmap_from_bytes(&bytes, 64)) {
                        if self.git_avatars.len() >= 128 {
                            prune_half_map(&mut self.git_avatars);
                        }
                        self.git_avatars.insert(key, bmp);
                    }
                }
                GitEvent::CommitDetailReady {
                    gen_id,
                    repo_root,
                    detail,
                } => {
                    let detail_arc = Arc::new(detail);
                    for p in &mut self.panes {
                        if p.git_tree.repo_root.as_ref() == Some(&repo_root)
                            && (p.git_tree.detail_gen == gen_id
                                || p.git_tree.selected_sha.as_ref() == Some(&detail_arc.full_sha))
                        {
                            p.git_tree.loading_detail = false;
                            if p.git_tree.details_cache.len() >= 24 {
                                let keep_sha = p.git_tree.selected_sha.clone();
                                let mut drop_n = p.git_tree.details_cache.len() / 2;
                                p.git_tree.details_cache.retain(|k, _| {
                                    if keep_sha.as_ref() == Some(k) {
                                        return true;
                                    }
                                    if drop_n > 0 {
                                        drop_n -= 1;
                                        false
                                    } else {
                                        true
                                    }
                                });
                            }
                            p.git_tree.details_cache.insert(detail_arc.full_sha.clone(), Arc::clone(&detail_arc));
                        }
                    }
                }
                GitEvent::WorkingTreeDiffReady {
                    gen_id,
                    repo_root,
                    files,
                } => {
                    let files_arc = Arc::new(files);
                    for p in &mut self.panes {
                        if p.git_tree.working_diffs_repo.as_ref() == Some(&repo_root)
                            && p.git_tree.working_diffs_gen == gen_id
                        {
                            p.git_tree.working_diffs_loading = false;
                            p.git_tree.working_diffs = Arc::clone(&files_arc);
                        }
                    }
                }
                GitEvent::ActionFinished { repo_root, ok, message, cloned_dir } => {
                    let hit_conflict = !ok && message.contains("conflict");
                    let tkey = if cloned_dir.is_some() || message.starts_with("Cloned ") || !repo_root.join(".git").exists() {
                        if let Some(pos) = self.toasts.iter().position(|t| t.key.as_deref() == Some("git:clone")) {
                            let _ = pos;
                            "git:clone".to_string()
                        } else {
                            Self::git_toast_key(&repo_root)
                        }
                    } else {
                        Self::git_toast_key(&repo_root)
                    };
                    self.show_toast_keyed(
                        tkey,
                        if ok { ToastKind::Success } else { ToastKind::Error },
                        message,
                    );
                    if ok && self.pending_commit_draft.as_ref().is_some_and(|(r, _, _, _)| r == &repo_root) {
                        self.pending_commit_draft = None;
                    }
                    if hit_conflict {
                        self.pending_conflict_modal_repo = Some(repo_root.clone());
                    }
                    self.diff_sel = DiffSelectionState::default();
                    if let Some(cd) = cloned_dir {
                        self.navigate_to(self.active_pane_idx, cd, true);
                    } else if ok || hit_conflict || self.panes.iter().any(|p| p.git.as_ref().is_some_and(|g| g.root == repo_root)) {
                        let mut refresh_hist = Vec::new();
                        let mut reload_branches = matches!(self.active_menu, Some(ActiveMenu::GitBranch { .. }));
                        for idx in 0..self.panes.len() {
                            if self.panes[idx].git.as_ref().map(|g| &g.root) == Some(&repo_root) {
                                self.panes[idx].git_tree.details_cache.clear();
                                let d = self.panes[idx].dir.clone();
                                self.load_pane_dir(idx, d, false);
                                if self.panes[idx].git_tree_open {
                                    refresh_hist.push(idx);
                                    reload_branches = true;
                                }
                            }
                        }
                        if reload_branches {
                            let _ = self.git.tx.send(GitCommand::LoadBranches { repo_root });
                        }
                        for idx in refresh_hist {
                            self.request_git_history(idx);
                        }
                    }
                }
                GitEvent::ConflictReady { gen_id, conflict } => {
                    if self.conflict_load_gen == gen_id {
                        if let Some(ActiveModal::GitConflict {
                            ref repo_root,
                            ref active_file,
                            ref mut data,
                            ref mut loading,
                            ..
                        }) = self.active_modal
                        {
                            if repo_root == &conflict.repo_root && active_file == &conflict.path {
                                *data = Some(conflict);
                                *loading = false;
                            }
                        }
                    }
                }
                GitEvent::SubmodulesReady { gen_id: _, repo_root, submodules } => {
                    for p in &mut self.panes {
                        if p.git.as_ref().is_some_and(|g| g.root == repo_root) {
                            p.git_tree.submodules = submodules.clone();
                            p.git_tree.submodules_loading = false;
                        }
                    }
                    if let Some(ActiveModal::Submodules { repo_root: ref r, ref mut items, .. }) = self.active_modal {
                        if r == &repo_root {
                            *items = submodules;
                        }
                    }
                }
                GitEvent::BlameReady { gen_id, path, lines } => {
                    if self.preview.gen_id == gen_id && self.preview.path.as_ref() == Some(&path) {
                        self.preview.blame_loading = false;
                        if let Ok(ref v) = lines {
                            self.preview.blame_lines = v.clone();
                        }
                    }
                    if let Some(ActiveModal::GitBlame { path: ref bp, lines: ref mut bl, .. }) = self.active_modal {
                        if bp == &path {
                            *bl = lines;
                        }
                    }
                }
                GitEvent::InteractiveRebaseLoaded { gen_id: _, repo_root, onto_sha, entries } => {
                    match entries {
                        Ok(list) if !list.is_empty() => {
                            self.active_modal = Some(ActiveModal::GitInteractiveRebase {
                                repo_root,
                                onto_sha,
                                entries: list,
                                selected: 0,
                                scroll_y: 0.0,
                            });
                            self.focus = FocusField::Modal;
                        }
                        Ok(_) => self.show_toast("No commits in selected rebase range"),
                        Err(e) => self.show_toast_kind(ToastKind::Error, e),
                    }
                }
                GitEvent::AskpassRequested { id, prompt } => {
                    let mut input = TextInput::new("Enter password / passphrase");
                    input.masked = true;
                    input.focus(false);
                    self.active_modal = Some(ActiveModal::GitAskpass {
                        req_id: id,
                        prompt,
                        input,
                    });
                    self.focus = FocusField::Modal;
                }
            }
        }

        while let Ok(fe) = self.ftp.rx.try_recv() {
            match fe {
                FtpEvent::DirLoaded { pane_id, gen_id, loc, entries } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.ftp_gen == gen_id && pane.ftp.is_some() {
                            pane.ftp = Some(loc);
                            pane.raw_entries = entries;
                            pane.loading = false;
                            self.apply_filter_and_sort_with_scroll(pane_id, true);
                        }
                    }
                }
                FtpEvent::AuthRequired { pane_id, gen_id, loc, message } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.ftp_gen == gen_id {
                            pane.loading = false;
                            let mut user_input = TextInput::new("Username");
                            user_input.set_text(&loc.username, false);
                            user_input.focus(false);
                            let mut pass_input = TextInput::new("Password");
                            pass_input.masked = true;
                            pass_input.set_text(&loc.password, false);
                            self.active_modal = Some(ActiveModal::FtpAuth {
                                pane_id,
                                loc,
                                user_input,
                                pass_input,
                                active_field: 0,
                                error: Some(message),
                            });
                            self.focus = FocusField::Modal;
                        }
                    }
                }
                FtpEvent::Error { pane_id, gen_id, message } => {
                    if let Some(pane) = self.panes.get_mut(pane_id) {
                        if pane.ftp_gen == gen_id {
                            pane.loading = false;
                        }
                    }
                    self.show_toast_kind(ToastKind::Error, format!("FTP error: {message}"));
                }
                FtpEvent::ActionFinished { pane_id, loc, ok, message, refresh } => {
                    self.show_toast_kind(
                        if ok { ToastKind::Success } else { ToastKind::Error },
                        message,
                    );
                    if refresh {
                        self.navigate_ftp(pane_id, loc, false);
                    }
                }
                FtpEvent::TransferProgress {
                    job_id,
                    is_upload,
                    label,
                    current_item,
                    completed_items,
                    total_items,
                    completed_bytes,
                    total_bytes,
                    bytes_per_sec,
                } => {
                    if self.transfer_active.as_ref().is_none_or(|s| s.job_id == job_id) {
                        if self.transfer_history_job_id != job_id {
                            self.transfer_history_job_id = job_id;
                            self.transfer_speed_history.clear();
                            self.transfer_peak_bps = 0.0;
                        }
                        if self.transfer_speed_history.len() >= 60 {
                            self.transfer_speed_history.pop_front();
                        }
                        self.transfer_speed_history.push_back(bytes_per_sec);
                        if bytes_per_sec > self.transfer_peak_bps {
                            self.transfer_peak_bps = bytes_per_sec;
                        }
                        self.transfer_active = Some(crate::fs::transfer::TransferProgressSnapshot {
                            job_id,
                            kind: crate::fs::transfer::TransferKind::Copy,
                            label,
                            source_label: if is_upload { "Local".into() } else { "Remote".into() },
                            dest_label: if is_upload { "Remote".into() } else { "Local".into() },
                            current_item,
                            completed_items,
                            total_items,
                            completed_bytes,
                            total_bytes,
                            bytes_per_sec,
                            eta_secs: if bytes_per_sec >= 1024.0 && total_bytes > completed_bytes {
                                Some(((total_bytes - completed_bytes) as f64 / bytes_per_sec).ceil() as u64)
                            } else {
                                None
                            },
                            paused: false,
                        });
                    }
                }
                FtpEvent::TransferFinished {
                    job_id,
                    pane_id,
                    is_upload,
                    succeeded,
                    errors,
                    cancelled,
                    open_after,
                } => {
                    self.ftp_cancel_flags.remove(&job_id);
                    if self.transfer_active.as_ref().is_some_and(|s| s.job_id == job_id) {
                        self.transfer_active = None;
                        self.transfer_hud_rect = crate::gfx::Rect::default();
                        self.transfer_speed_history.clear();
                        self.transfer_peak_bps = 0.0;
                        self.transfer_history_job_id = 0;
                    }
                    if cancelled {
                        self.show_toast_kind(ToastKind::Warning, "Remote transfer cancelled");
                    } else if let Some(first_err) = errors.first() {
                        self.show_toast_kind(ToastKind::Error, format!("{} error(s): {first_err}", errors.len()));
                    } else {
                        let verb = if is_upload { "Uploaded" } else { "Downloaded" };
                        self.show_toast_kind(ToastKind::Success, format!("{verb} {succeeded} item(s)"));
                    }
                    if let Some(p) = open_after {
                        let _ = ops::open_item(&p);
                    }
                    if is_upload {
                        if let Some(loc) = self.panes.get(pane_id).and_then(|p| p.ftp.clone()) {
                            self.navigate_ftp(pane_id, loc, false);
                        }
                    } else {
                        self.refresh_active_pane();
                    }
                }
            }
        }
        let mut budget_used = 0usize;
        while budget_used < 512 {
            let Some((key, payload)) = self.pending_icon_uploads.pop_front() else {
                break;
            };
            budget_used += match payload {
                IconPayload::Bgra { .. } => 1,
                _ => 4,
            };
            dirty = true;
            self.upload_icon_payload(key, payload);
        }
        dirty
    }

    fn evict_lru_cache_entries(
        order: &mut VecDeque<(String, u64)>,
        cap: usize,
        lru_gen: &mut HashMap<String, u64>,
        icon_cache: &mut HashMap<String, ID2D1Bitmap1>,
        cpu_icon_cache: &mut HashMap<String, (u32, u32, Arc<[u8]>)>,
        requested_icons: &mut HashSet<String>,
    ) {
        let mut guard = order.len() * 2 + 8;
        while order.len() > cap && guard > 0 {
            guard -= 1;
            let Some((old, pushed_gen)) = order.pop_front() else {
                break;
            };
            if is_permanent_icon_key(&old) {
                lru_gen.remove(&old);
                continue;
            }
            if let Some(&cur_gen) = lru_gen.get(&old) {
                if cur_gen != pushed_gen {
                    order.push_back((old, cur_gen));
                    continue;
                }
            }
            lru_gen.remove(&old);
            icon_cache.remove(&old);
            cpu_icon_cache.remove(&old);
            requested_icons.remove(&old);
        }
    }

    fn upload_icon_payload(&mut self, key: String, payload: IconPayload) {
        const MAX_THUMBS: usize = 1024;
        const MAX_NON_THUMB: usize = 512;
        let is_thumb = key.starts_with("thumb:");
        let mut bgra_cpu: Option<(u32, u32, Arc<[u8]>)> = None;
        let bmp = match payload {
            IconPayload::Bgra { width, height, pixels } => {
                let out = self
                    .gfx
                    .as_ref()
                    .and_then(|g| g.create_bitmap_from_bgra(width, height, &pixels));
                if out.is_some() {
                    bgra_cpu = Some((width, height, pixels));
                }
                out
            }
            IconPayload::Bitmap(raw) => {
                let h = HBITMAP(raw as *mut _);
                let out = self.gfx.as_ref().and_then(|g| g.create_bitmap_from_hbitmap(h));
                unsafe {
                    let _ = DeleteObject(h.into());
                }
                out
            }
            IconPayload::Icon(raw) => {
                let h = HICON(raw as *mut _);
                let out = self.gfx.as_ref().and_then(|g| g.create_bitmap_from_hicon(h));
                unsafe {
                    let _ = DestroyIcon(h);
                }
                out
            }
            IconPayload::File(path) => self.gfx.as_ref().and_then(|g| g.load_bitmap_from_path(&path, 32)),
        };
        if let Some(bmp) = bmp {
            let mut permanent_changed = false;
            if let Some((w, h, pixels)) = bgra_cpu {
                if let Some(aliases) = self.icon_aliases.remove(&key) {
                    for alias in aliases {
                        self.icon_cache.insert(alias.clone(), bmp.clone());
                        if is_permanent_disk_cache_key(&alias)
                            && self
                                .cpu_icon_cache
                                .get(&alias)
                                .is_none_or(|(ew, eh, ep)| *ew != w || *eh != h || ep.as_ref() != pixels.as_ref())
                        {
                            permanent_changed = true;
                        }
                        self.cpu_icon_cache.insert(alias, (w, h, Arc::clone(&pixels)));
                    }
                } else {
                    let _ = self.icon_aliases.remove(&key);
                }
                if is_permanent_disk_cache_key(&key)
                    && self
                        .cpu_icon_cache
                        .get(&key)
                        .is_none_or(|(ew, eh, ep)| *ew != w || *eh != h || ep.as_ref() != pixels.as_ref())
                {
                    permanent_changed = true;
                }
                self.cpu_icon_cache.insert(key.clone(), (w, h, pixels));
            } else if let Some(aliases) = self.icon_aliases.remove(&key) {
                for alias in aliases {
                    self.icon_cache.insert(alias, bmp.clone());
                }
            }
            if permanent_changed {
                self.disk_cache_dirty = true;
                if self.disk_cache_save_at.is_none() {
                    self.disk_cache_save_at = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            self.icon_cache.insert(key.clone(), bmp);
            if is_thumb {
                let t = self.lru_tick.get().wrapping_add(1);
                self.lru_tick.set(t);
                let mut gens = self.icon_lru_gen.borrow_mut();
                let is_new = gens.insert(key.clone(), t).is_none();
                if is_new {
                    self.thumb_order.push_back((key, t));
                }
                if self.thumb_order.len() > MAX_THUMBS {
                    Self::evict_lru_cache_entries(
                        &mut self.thumb_order,
                        MAX_THUMBS,
                        &mut gens,
                        &mut self.icon_cache,
                        &mut self.cpu_icon_cache,
                        &mut self.requested_icons,
                    );
                }
            } else if !is_permanent_icon_key(&key) {
                let t = self.lru_tick.get().wrapping_add(1);
                self.lru_tick.set(t);
                let mut gens = self.icon_lru_gen.borrow_mut();
                let is_new = gens.insert(key.clone(), t).is_none();
                if is_new {
                    self.non_thumb_icon_order.push_back((key, t));
                }
                if self.non_thumb_icon_order.len() > MAX_NON_THUMB {
                    Self::evict_lru_cache_entries(
                        &mut self.non_thumb_icon_order,
                        MAX_NON_THUMB,
                        &mut gens,
                        &mut self.icon_cache,
                        &mut self.cpu_icon_cache,
                        &mut self.requested_icons,
                    );
                }
            }
        }
    }

    fn step_animations(&mut self, win: &Window) {
        let now = Instant::now();
        let raw_dt = (now - self.last_anim).as_secs_f32();
        let dt = if raw_dt > 0.08 { 1.0 / 120.0 } else { raw_dt.clamp(0.001, 0.035) };
        self.last_anim = now;
        let anims_on = self.animations_enabled();

        let prev_sb = self.sidebar_w;
        if !anims_on {
            self.snap_all_animations();
            if let Some(ts) = self.scroll_active_at {
                if now.saturating_duration_since(ts).as_secs_f32() >= 0.90 {
                    self.scroll_active_at = None;
                }
            }
            self.toasts.retain(|t| t.hovered || now < t.expires_at);
            if (self.sidebar_w - prev_sb).abs() > 0.0 {
                self.relayout(win);
            }
            return;
        }

        let k = 1.0 - (-22.0 * dt).exp();
        let k_scroll = 1.0 - (-34.0 * dt).exp();
        let k_hover = 1.0 - (-36.0 * dt).exp();

        let mut layout_dirty = false;
        if (self.sidebar_w - self.sidebar_target_w).abs() > 0.25 {
            self.sidebar_w += (self.sidebar_target_w - self.sidebar_w) * k;
            layout_dirty = true;
        } else if (self.sidebar_w - self.sidebar_target_w).abs() > 0.0 {
            self.sidebar_w = self.sidebar_target_w;
            layout_dirty = true;
        }

        if (self.sidebar_scroll_y - self.sidebar_target_scroll_y).abs() > 0.25 {
            self.sidebar_scroll_y += (self.sidebar_target_scroll_y - self.sidebar_scroll_y) * k_scroll;
            self.scroll_active_at = Some(now);
        } else {
            self.sidebar_scroll_y = self.sidebar_target_scroll_y;
        }

        if (self.preview.diff_scroll_y - self.preview.diff_target_scroll_y).abs() > 0.25 {
            self.preview.diff_scroll_y += (self.preview.diff_target_scroll_y - self.preview.diff_scroll_y) * k_scroll;
            self.scroll_active_at = Some(now);
        } else {
            self.preview.diff_scroll_y = self.preview.diff_target_scroll_y;
        }
        if (self.preview.pdf_scroll_y - self.preview.pdf_target_scroll_y).abs() > 0.25 {
            self.preview.pdf_scroll_y += (self.preview.pdf_target_scroll_y - self.preview.pdf_scroll_y) * k_scroll;
            self.scroll_active_at = Some(now);
        } else {
            self.preview.pdf_scroll_y = self.preview.pdf_target_scroll_y;
        }

        let mut close_settings_done = false;
        let k_indicator = 1.0 - (-38.0 * dt).exp();
        if let (Some((sy, sh)), Some((ty, th))) = (self.sidebar_pill, self.sidebar_pill_target) {
            if (sy - ty).abs() > 0.25 || (sh - th).abs() > 0.25 {
                self.sidebar_pill = Some((sy + (ty - sy) * k_indicator, sh + (th - sh) * k_indicator));
            } else {
                self.sidebar_pill = Some((ty, th));
            }
        }
        if let (Some((pi, gx, gw)), Some((ti, tx, tw))) = (self.git_mode_pill, self.git_mode_target) {
            if pi != ti || ((gx - tx).abs() <= 0.25 && (gw - tw).abs() <= 0.25) {
                self.git_mode_pill = Some((ti, tx, tw));
            } else {
                self.git_mode_pill = Some((ti, gx + (tx - gx) * k_indicator, gw + (tw - gw) * k_indicator));
            }
        }
        if self.hover_fade_t < 0.995 {
            self.hover_fade_t += (1.0 - self.hover_fade_t) * k_hover;
            if self.hover_fade_t >= 0.995 {
                self.hover_fade_t = 1.0;
            }
        }
        let mut media_tick_dirty = false;
        if self.preview_open && self.preview.gif_frames.len() > 1 {
            let delay = self
                .preview
                .gif_frames
                .get(self.preview.gif_frame_idx)
                .map(|f| f.1.max(20))
                .unwrap_or(100);
            if now.duration_since(self.preview.gif_last_tick).as_millis() as u32 >= delay {
                self.preview.gif_frame_idx = (self.preview.gif_frame_idx + 1) % self.preview.gif_frames.len();
                self.preview.gif_last_tick = now;
                media_tick_dirty = true;
            }
        }
        if self.preview_open && self.preview.audio_playing {
            if let Some((pos_ms, total_ms, playing)) = platform::audio_preview_status() {
                if self.preview.audio_playing != playing || self.preview.audio_pos_ms != pos_ms || self.preview.audio_total_ms != total_ms {
                    self.preview.audio_playing = playing;
                    self.preview.audio_pos_ms = pos_ms;
                    self.preview.audio_total_ms = total_ms;
                    media_tick_dirty = true;
                }
            } else {
                self.preview.audio_playing = false;
                media_tick_dirty = true;
            }
        }

        match self.active_modal {
            Some(ActiveModal::Settings {
                ref mut scroll_y,
                target_scroll_y,
                ref mut open_progress,
                closing,
                ref mut seg_anim_x,
                seg_target_x,
                ..
            }) => {
                if (*scroll_y - target_scroll_y).abs() > 0.25 {
                    *scroll_y += (target_scroll_y - *scroll_y) * k_scroll;
                    self.scroll_active_at = Some(now);
                } else {
                    *scroll_y = target_scroll_y;
                }
                if closing {
                    *open_progress = (*open_progress - dt / 0.14).max(0.0);
                    if *open_progress <= 0.001 {
                        close_settings_done = true;
                    }
                } else if *open_progress < 1.0 {
                    *open_progress = (*open_progress + dt / 0.18).min(1.0);
                }
                for slot in 0..8 {
                    if let Some(sx) = seg_anim_x[slot] {
                        let tx = seg_target_x[slot];
                        if (sx - tx).abs() <= 0.25 {
                            seg_anim_x[slot] = Some(tx);
                        } else {
                            seg_anim_x[slot] = Some(sx + (tx - sx) * k_indicator);
                        }
                    }
                }
            }
            Some(ActiveModal::ExtractTo { ref mut scroll_y, target_scroll_y, .. }) => {
                if (*scroll_y - target_scroll_y).abs() > 0.25 {
                    *scroll_y += (target_scroll_y - *scroll_y) * k_scroll;
                    self.scroll_active_at = Some(now);
                } else {
                    *scroll_y = target_scroll_y;
                }
            }
            Some(ActiveModal::GitConflict { ref mut scroll_y, target_scroll_y, .. })
            | Some(ActiveModal::Permissions { ref mut scroll_y, target_scroll_y, .. })
            | Some(ActiveModal::GitBlame { ref mut scroll_y, target_scroll_y, .. }) => {
                if (*scroll_y - target_scroll_y).abs() > 0.25 {
                    *scroll_y += (target_scroll_y - *scroll_y) * k_scroll;
                    self.scroll_active_at = Some(now);
                } else {
                    *scroll_y = target_scroll_y;
                }
            }
            _ => {}
        }
        if close_settings_done {
            self.active_modal = None;
        }

        for p in &mut self.panes {
            if (p.scroll_y - p.target_scroll_y).abs() > 0.25 {
                p.scroll_y += (p.target_scroll_y - p.scroll_y) * k_scroll;
                self.scroll_active_at = Some(now);
            } else {
                p.scroll_y = p.target_scroll_y;
            }
            if (p.miller_scroll_x - p.miller_target_scroll_x).abs() > 0.25 {
                p.miller_scroll_x += (p.miller_target_scroll_x - p.miller_scroll_x) * k_scroll;
                self.scroll_active_at = Some(now);
            } else {
                p.miller_scroll_x = p.miller_target_scroll_x;
            }
            for col in &mut p.miller_cols {
                if (col.scroll_y - col.target_scroll_y).abs() > 0.25 {
                    col.scroll_y += (col.target_scroll_y - col.scroll_y) * k_scroll;
                    self.scroll_active_at = Some(now);
                } else {
                    col.scroll_y = col.target_scroll_y;
                }
            }
            if (p.git_tree.working_scroll_y - p.git_tree.working_target_scroll_y).abs() > 0.25 {
                p.git_tree.working_scroll_y += (p.git_tree.working_target_scroll_y - p.git_tree.working_scroll_y) * k_scroll;
                self.scroll_active_at = Some(now);
            } else {
                p.git_tree.working_scroll_y = p.git_tree.working_target_scroll_y;
            }
            if (p.git_tree.diff_scroll_y - p.git_tree.diff_target_scroll_y).abs() > 0.25 {
                p.git_tree.diff_scroll_y += (p.git_tree.diff_target_scroll_y - p.git_tree.diff_scroll_y) * k_scroll;
                self.scroll_active_at = Some(now);
            } else {
                p.git_tree.diff_scroll_y = p.git_tree.diff_target_scroll_y;
            }
            if (p.git_tree.graph_scroll_y - p.git_tree.graph_target_scroll_y).abs() > 0.25 {
                p.git_tree.graph_scroll_y += (p.git_tree.graph_target_scroll_y - p.git_tree.graph_scroll_y) * k_scroll;
                self.scroll_active_at = Some(now);
            } else {
                p.git_tree.graph_scroll_y = p.git_tree.graph_target_scroll_y;
            }
            p.git_tree.collapse_anim.retain(|_, anim| !anim.advance(now));
        }

        if let Some(ts) = self.scroll_active_at {
            if now.saturating_duration_since(ts).as_secs_f32() >= 1.35 {
                self.scroll_active_at = None;
            }
        }

        let k_toast = 1.0 - (-26.0 * dt).exp();
        for t in &mut self.toasts {
            t.hovered = t.rect.contains(self.mouse_x, self.mouse_y);
            if t.hovered {
                let min_exp = now + Duration::from_millis(1400);
                if t.expires_at < min_exp {
                    t.expires_at = min_exp;
                }
            }
            if t.target_y >= 0.0 {
                if t.anim_y < 0.0 {
                    t.anim_y = t.target_y + 10.0;
                } else if (t.anim_y - t.target_y).abs() > 0.25 {
                    t.anim_y += (t.target_y - t.anim_y) * k_toast;
                } else {
                    t.anim_y = t.target_y;
                }
            }
        }
        self.toasts.retain(|t| t.hovered || now < t.expires_at);

        if self.transfer_active.is_some() {
            let hud_target = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
            if (self.transfer_hud_expand_t - hud_target).abs() > 0.004 {
                let k_hud = 1.0 - (-24.0 * dt).exp();
                self.transfer_hud_expand_t += (hud_target - self.transfer_hud_expand_t) * k_hud;
            } else {
                self.transfer_hud_expand_t = hud_target;
            }
        } else {
            self.transfer_hud_expand_t = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
        }

        if layout_dirty {
            self.relayout(win);
        }
        if media_tick_dirty {
            win.request_paint();
        }
    }

    fn apply_scrollbar_drag(&mut self, drag: ScrollbarDragState, x: f32, y: f32) {
        let max_scroll = (drag.content_h - drag.view_h).max(0.0);
        if max_scroll <= 0.0 {
            return;
        }
        let is_horiz = matches!(drag.target, ScrollTarget::MillerHoriz(_));
        let track_span = if is_horiz { drag.track_rect.w } else { drag.track_rect.h };
        let track_start = if is_horiz { drag.track_rect.x } else { drag.track_rect.y };
        let ptr = if is_horiz { x } else { y };
        let denom = (track_span - drag.thumb_span).max(1.0);
        let prog = ((ptr - track_start - drag.grab_offset) / denom).clamp(0.0, 1.0);
        let next = prog * max_scroll;
        match drag.target {
            ScrollTarget::PaneVertical(pid) => {
                if let Some(p) = self.panes.get_mut(pid) {
                    p.scroll_y = next;
                    p.target_scroll_y = next;
                }
            }
            ScrollTarget::MillerCol(pid, cid) => {
                if let Some(col) = self.panes.get_mut(pid).and_then(|p| p.miller_cols.get_mut(cid)) {
                    col.scroll_y = next;
                    col.target_scroll_y = next;
                }
            }
            ScrollTarget::MillerHoriz(pid) => {
                if let Some(p) = self.panes.get_mut(pid) {
                    p.miller_scroll_x = next;
                    p.miller_target_scroll_x = next;
                }
            }
            ScrollTarget::Sidebar => {
                self.sidebar_scroll_y = next;
                self.sidebar_target_scroll_y = next;
            }
            ScrollTarget::PreviewDiff => {
                self.preview.diff_scroll_y = next;
                self.preview.diff_target_scroll_y = next;
            }
            ScrollTarget::PreviewPdf => {
                self.preview.pdf_scroll_y = next;
                self.preview.pdf_target_scroll_y = next;
            }
            ScrollTarget::GitGraph(pid) => {
                if let Some(p) = self.panes.get_mut(pid) {
                    p.git_tree.graph_scroll_y = next;
                    p.git_tree.graph_target_scroll_y = next;
                }
            }
            ScrollTarget::GitCommitDiff(pid) => {
                if let Some(p) = self.panes.get_mut(pid) {
                    p.git_tree.diff_scroll_y = next;
                    p.git_tree.diff_target_scroll_y = next;
                }
            }
            ScrollTarget::GitWorkingDiff(pid) => {
                if let Some(p) = self.panes.get_mut(pid) {
                    p.git_tree.working_scroll_y = next;
                    p.git_tree.working_target_scroll_y = next;
                }
            }
            ScrollTarget::SettingsModal => {
                if let Some(ActiveModal::Settings {
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ref mut color_picker_open,
                    ..
                }) = self.active_modal
                {
                    *scroll_y = next;
                    *target_scroll_y = next;
                    *color_picker_open = false;
                }
            }
            ScrollTarget::ExtractModal => {
                if let Some(ActiveModal::ExtractTo {
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    *scroll_y = next;
                    *target_scroll_y = next;
                }
            }
            ScrollTarget::GitConflictModal => {
                if let Some(ActiveModal::GitConflict {
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    *scroll_y = next;
                    *target_scroll_y = next;
                }
            }
            ScrollTarget::PermissionsModal => {
                if let Some(ActiveModal::Permissions {
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    *scroll_y = next;
                    *target_scroll_y = next;
                }
            }
            ScrollTarget::GitBlameModal => {
                if let Some(ActiveModal::GitBlame {
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ..
                }) = self.active_modal
                {
                    *scroll_y = next;
                    *target_scroll_y = next;
                }
            }
            ScrollTarget::GitRebaseModal => {
                if let Some(ActiveModal::GitInteractiveRebase { ref mut scroll_y, .. }) = self.active_modal {
                    *scroll_y = next;
                }
            }
            ScrollTarget::SubmodulesModal => {
                if let Some(ActiveModal::Submodules { ref mut scroll_y, .. }) = self.active_modal {
                    *scroll_y = next;
                }
            }
            ScrollTarget::CommandPalette => {
                if let Some(ActiveModal::CommandPalette {
                    ref mut scroll_offset,
                    ..
                }) = self.active_modal
                {
                    *scroll_offset = (next / 36.0).round().max(0.0) as usize;
                }
            }
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<&HitRegion> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y))
    }

    fn hover_signature(&self, x: f32, y: f32) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(hit) = self.hit_test(x, y) {
            hit.rect.x.to_bits().hash(&mut h);
            hit.rect.y.to_bits().hash(&mut h);
            hit.rect.w.to_bits().hash(&mut h);
            hit.rect.h.to_bits().hash(&mut h);
            std::mem::discriminant(&hit.action).hash(&mut h);
        }
        self.mouse_down.hash(&mut h);
        h.finish()
    }

    fn diff_char_idx_at(&self, line: &DiffLineHit, x: f32) -> usize {
        let Some(ref gfx) = self.gfx else {
            return 0;
        };
        let Some(layout) = gfx.create_single_line_layout(&line.text, FontKey::Mono11) else {
            return 0;
        };
        Renderer::hit_test_layout_x(&layout, x - line.text_x) as usize
    }

    fn diff_hit_at(
        &self,
        x: f32,
        y: f32,
        lock: Option<(&str, DiffSelectionSide)>,
    ) -> Option<DiffLineHit> {
        if let Some((key, side)) = lock {
            let matching: Vec<&DiffLineHit> = self
                .diff_line_hits
                .iter()
                .filter(|h| h.card_key == key && h.side == side)
                .collect();
            if matching.is_empty() {
                return None;
            }
            if let Some(exact) = matching.iter().find(|h| y >= h.hit_rect.y && y < h.hit_rect.y + h.hit_rect.h) {
                return Some((*exact).clone());
            }
            let first = matching.iter().min_by(|a, b| a.hit_rect.y.total_cmp(&b.hit_rect.y)).copied();
            let last = matching.iter().max_by(|a, b| a.hit_rect.y.total_cmp(&b.hit_rect.y)).copied();
            if let (Some(f), Some(l)) = (first, last) {
                if y < f.hit_rect.y {
                    return Some(f.clone());
                }
                if y >= l.hit_rect.y + l.hit_rect.h {
                    return Some(l.clone());
                }
            }
            return matching
                .into_iter()
                .min_by(|a, b| {
                    let da = (y - (a.hit_rect.y + a.hit_rect.h * 0.5)).abs();
                    let db = (y - (b.hit_rect.y + b.hit_rect.h * 0.5)).abs();
                    da.total_cmp(&db)
                })
                .cloned();
        }
        if let Some(exact) = self.diff_line_hits.iter().rev().find(|h| h.hit_rect.contains(x, y)) {
            return Some(exact.clone());
        }
        self.diff_line_hits
            .iter()
            .filter(|h| x >= h.hit_rect.x && x < h.hit_rect.x + h.hit_rect.w)
            .min_by(|a, b| {
                let da = (y - (a.hit_rect.y + a.hit_rect.h * 0.5)).abs();
                let db = (y - (b.hit_rect.y + b.hit_rect.h * 0.5)).abs();
                da.total_cmp(&db)
            })
            .cloned()
    }

    fn diff_word_bounds_utf16(text: &str, pos: usize) -> (usize, usize) {
        let units: Vec<(usize, char)> = {
            let mut v = Vec::new();
            let mut u = 0usize;
            for ch in text.chars() {
                let len = ch.len_utf16();
                for _ in 0..len {
                    v.push((u, ch));
                }
                u += len;
            }
            v
        };
        if units.is_empty() {
            return (0, 0);
        }
        let idx = pos.min(units.len().saturating_sub(1));
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let target_word = is_word(units[idx].1);
        let mut s = idx;
        while s > 0 && is_word(units[s - 1].1) == target_word {
            if !target_word && units[s - 1].1.is_whitespace() != units[idx].1.is_whitespace() {
                break;
            }
            s -= 1;
        }
        let mut e = idx + 1;
        while e < units.len() && is_word(units[e].1) == target_word {
            if !target_word && units[e].1.is_whitespace() != units[idx].1.is_whitespace() {
                break;
            }
            e += 1;
        }
        (s, e)
    }

    fn slice_utf16_sub(s: &str, start_u16: usize, end_u16: usize) -> String {
        let mut out = String::new();
        let mut u = 0usize;
        for ch in s.chars() {
            let len = ch.len_utf16();
            if u + len > start_u16 && u < end_u16 {
                out.push(ch);
            }
            u += len;
        }
        out
    }

    fn diff_card_lines(&self, card_key: &str, side: DiffSelectionSide) -> Option<Vec<Option<String>>> {
        let map_lines = |lines: &[crate::git::DiffLine]| -> Vec<Option<String>> {
            if side == DiffSelectionSide::Unified {
                lines.iter().map(|l| Some(l.text.clone())).collect()
            } else {
                crate::git::build_split_diff_rows(lines)
                    .into_iter()
                    .map(|row| match row {
                        crate::git::SplitDiffRow::Hunk(t) | crate::git::SplitDiffRow::Meta(t) => Some(t),
                        crate::git::SplitDiffRow::Pair { left, right } => match side {
                            DiffSelectionSide::Left => left.map(|c| c.text),
                            DiffSelectionSide::Right => right.map(|c| c.text),
                            DiffSelectionSide::Unified => None,
                        },
                    })
                    .collect()
            }
        };

        if let Some(rel) = card_key.strip_prefix("work:") {
            let f = self
                .active_pane()
                .git_tree
                .working_diffs
                .iter()
                .find(|d| d.rel_path == rel)?;
            return Some(map_lines(&f.lines));
        }
        if let Some(rest) = card_key.strip_prefix("commit:") {
            let (sha, path) = rest.split_once('\0')?;
            let detail = self.active_pane().git_tree.details_cache.get(sha)?;
            let f = detail.files.iter().find(|d| d.path == path)?;
            return Some(map_lines(&f.lines));
        }
        if let Some(p_str) = card_key.strip_prefix("preview:") {
            let (dp, _, lines) = self.preview.git_diff.as_ref()?;
            if dp.to_string_lossy() == p_str {
                return Some(map_lines(lines));
            }
        }
        None
    }

    fn diff_ordered_bounds(&self) -> Option<(&str, DiffSelectionSide, (usize, usize), (usize, usize))> {
        let a = self.diff_sel.anchor.as_ref()?;
        let f = self.diff_sel.focus.as_ref()?;
        if a.card_key != f.card_key || a.side != f.side {
            return None;
        }
        let p0 = (a.row_idx, a.char_idx);
        let p1 = (f.row_idx, f.char_idx);
        if p0 == p1 {
            return None;
        }
        if p0 <= p1 {
            Some((&a.card_key, a.side, p0, p1))
        } else {
            Some((&a.card_key, a.side, p1, p0))
        }
    }

    fn extract_selected_diff_text(&self) -> Option<String> {
        let (key, side, (r0, c0), (r1, c1)) = self.diff_ordered_bounds()?;
        let rows = self.diff_card_lines(key, side)?;
        if r0 >= rows.len() {
            return None;
        }
        let end_r = r1.min(rows.len().saturating_sub(1));
        let mut parts: Vec<String> = Vec::new();
        for ri in r0..=end_r {
            let Some(ref text) = rows[ri] else {
                continue;
            };
            let len_u16: usize = text.chars().map(|c| c.len_utf16()).sum();
            let s = if ri == r0 { c0.min(len_u16) } else { 0 };
            let e = if ri == end_r { c1.min(len_u16) } else { len_u16 };
            parts.push(Self::slice_utf16_sub(text, s, e));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\r\n"))
        }
    }

    fn select_all_active_diff(&mut self) -> bool {
        let Some(ref anchor) = self.diff_sel.anchor else {
            return false;
        };
        let key = anchor.card_key.clone();
        let side = anchor.side;
        let Some(rows) = self.diff_card_lines(&key, side) else {
            return false;
        };
        let Some((first_i, _)) = rows.iter().enumerate().find(|(_, r)| r.is_some()) else {
            return false;
        };
        let Some((last_i, Some(last_txt))) = rows.iter().enumerate().rev().find(|(_, r)| r.is_some()) else {
            return false;
        };
        let last_u16: usize = last_txt.chars().map(|c| c.len_utf16()).sum();
        self.diff_sel.anchor = Some(DiffSelPos {
            card_key: key.clone(),
            row_idx: first_i,
            side,
            char_idx: 0,
        });
        self.diff_sel.focus = Some(DiffSelPos {
            card_key: key,
            row_idx: last_i,
            side,
            char_idx: last_u16,
        });
        self.diff_sel.dragging = false;
        true
    }

    fn clear_active_selection(&mut self) {
        let pane = self.active_pane_mut();
        pane.selected.clear();
        pane.primary_selected = None;
        pane.home_selected = None;
    }

    fn blur_text_inputs(&mut self) {
        if self.focus == FocusField::PathInput {
            self.path_input.blur();
            self.focus = FocusField::Pane(self.active_pane_idx);
        }
        if self.focus == FocusField::SearchInput {
            self.search_input.blur();
            self.focus = FocusField::Pane(self.active_pane_idx);
        }
    }
}

impl WindowHandler for VelumApp {
    fn initial_show_maximized(&self) -> bool {
        self.settings.remember_window_bounds && self.settings.win_maximized
    }

    fn is_caption_area(&self, x: f32, y: f32) -> bool {
        if self.active_menu.is_some() || self.active_modal.is_some() {
            return false;
        }
        if !self.layout.tab_strip.contains(x, y) {
            return false;
        }
        matches!(
            self.hit_test(x, y).map(|h| &h.action),
            Some(HitAction::CaptionDrag)
        )
    }

    fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        if self.active_pane().git_tree.drag_resize.is_some() {
            return CursorKind::ResizeEW;
        }
        if let Some(ref drag) = self.file_drag {
            if drag.active {
                return if self.resolve_drop_target(x, y, drag.ctrl_held).is_some() {
                    CursorKind::Arrow
                } else {
                    CursorKind::No
                };
            }
        }
        self.hit_test(x, y)
            .map(|h| h.cursor)
            .unwrap_or(CursorKind::Arrow)
    }

    fn ole_drag_hover(&mut self, _win: &Window, x: f32, y: f32, paths: &[PathBuf], mods: Modifiers, allowed: u32) -> u32 {
        self.mouse_x = x;
        self.mouse_y = y;
        let resolved = self.resolve_ole_drop_target(x, y, paths, mods, allowed);
        self.external_drag = Some(ExternalDragState {
            paths: paths.to_vec(),
            x,
            y,
            ctrl_held: mods.ctrl,
            shift_held: mods.shift,
        });
        self.render_frame();
        match resolved {
            Some(DropTarget::Dir { is_copy: false, .. }) | Some(DropTarget::RecycleBin) => 2 | 1,
            Some(DropTarget::Dir { is_copy: true, .. })
            | Some(DropTarget::OpenWith { .. })
            | Some(DropTarget::FtpUpload { .. })
            | Some(DropTarget::FtpDownload { .. }) => 1,
            None => 0,
        }
    }

    fn ole_drag_leave(&mut self, win: &Window) {
        self.external_drag = None;
        self.mouse_x = -1.0;
        self.mouse_y = -1.0;
        win.request_paint();
    }

    fn ole_drag_drop(&mut self, win: &Window, x: f32, y: f32, paths: &[PathBuf], mods: Modifiers, allowed: u32) -> u32 {
        self.external_drag = None;
        self.mouse_x = x;
        self.mouse_y = y;
        let resolved = self.resolve_ole_drop_target(x, y, paths, mods, allowed);
        let eff = match &resolved {
            Some(DropTarget::Dir { is_copy: false, .. }) | Some(DropTarget::RecycleBin) => 2,
            Some(DropTarget::Dir { is_copy: true, .. })
            | Some(DropTarget::OpenWith { .. })
            | Some(DropTarget::FtpUpload { .. })
            | Some(DropTarget::FtpDownload { .. }) => 1,
            None => 0,
        };
        if let Some(target) = resolved {
            self.execute_drop_target(target, paths);
        }
        win.request_paint();
        eff
    }

    fn before_vsync_frame(&self) {
        if let Some(ref gfx) = self.gfx {
            gfx.wait_frame_ready();
        }
    }

    fn has_waitable_frame(&self) -> bool {
        self.gfx.as_ref().is_some_and(|g| g.has_waitable_frame())
    }

    fn next_wakeup_ms(&self) -> Option<u32> {
        let anims_on = self.animations_enabled();
        let pending_icons = !self.pending_icon_uploads.is_empty();
        if pending_icons {
            return Some(16);
        }
        if anims_on {
            let sb = (self.sidebar_w - self.sidebar_target_w).abs() > 0.25
                || (self.sidebar_scroll_y - self.sidebar_target_scroll_y).abs() > 0.25;
            let pv = (self.preview.diff_scroll_y - self.preview.diff_target_scroll_y).abs() > 0.25
                || (self.preview.pdf_scroll_y - self.preview.pdf_target_scroll_y).abs() > 0.25;
            let st = match self.active_modal {
                Some(ActiveModal::Settings {
                    scroll_y,
                    target_scroll_y,
                    open_progress,
                    closing,
                    seg_anim_x,
                    seg_target_x,
                    ..
                }) => {
                    (scroll_y - target_scroll_y).abs() > 0.25
                        || closing
                        || open_progress < 0.999
                        || (0..8).any(|i| seg_anim_x[i].is_some_and(|sx| (sx - seg_target_x[i]).abs() > 0.25))
                }
                Some(ActiveModal::ExtractTo { scroll_y, target_scroll_y, .. })
                | Some(ActiveModal::GitConflict { scroll_y, target_scroll_y, .. })
                | Some(ActiveModal::Permissions { scroll_y, target_scroll_y, .. })
                | Some(ActiveModal::GitBlame { scroll_y, target_scroll_y, .. }) => {
                    (scroll_y - target_scroll_y).abs() > 0.25
                }
                Some(_) => self.modal_opened_at.elapsed().as_secs_f32() < 0.125,
                None => false,
            };
            let sc = self.panes.iter().any(|p| {
                (p.scroll_y - p.target_scroll_y).abs() > 0.25
                    || (p.miller_scroll_x - p.miller_target_scroll_x).abs() > 0.25
                    || (p.git_tree.working_scroll_y - p.git_tree.working_target_scroll_y).abs() > 0.25
                    || (p.git_tree.diff_scroll_y - p.git_tree.diff_target_scroll_y).abs() > 0.25
                    || (p.git_tree.graph_scroll_y - p.git_tree.graph_target_scroll_y).abs() > 0.25
                    || p.miller_cols.iter().any(|c| (c.scroll_y - c.target_scroll_y).abs() > 0.25)
            });
            let diff_anim = self.panes.iter().any(|p| !p.git_tree.collapse_anim.is_empty());
            let menu_anim = self.active_menu.is_some() && self.menu_opened_at.elapsed().as_secs_f32() < 0.10;
            let pill_anim = self
                .sidebar_pill
                .zip(self.sidebar_pill_target)
                .is_some_and(|((sy, sh), (ty, th))| (sy - ty).abs() > 0.25 || (sh - th).abs() > 0.25)
                || self
                    .git_mode_pill
                    .zip(self.git_mode_target)
                    .is_some_and(|((pi, gx, gw), (ti, tx, tw))| pi == ti && ((gx - tx).abs() > 0.25 || (gw - tw).abs() > 0.25));
            let hover_anim = self.hover_fade_t < 0.995;
            let hud_target = if self.transfer_hud_expanded { 1.0 } else { 0.0 };
            let hud_anim = self.transfer_active.is_some() && (self.transfer_hud_expand_t - hud_target).abs() > 0.004;
            if sb || pv || st || sc || diff_anim || menu_anim || pill_anim || hover_anim || hud_anim {
                return Some(16);
            }
        }

        let mut best: Option<u32> = None;
        let mut consider = |ms: u32| {
            best = Some(best.map_or(ms, |cur| cur.min(ms)));
        };

        if anims_on && self.panes.iter().any(|p| p.is_search_mode && p.loading) {
            consider(33);
        }
        if self.preview_open && self.preview.gif_frames.len() > 1 {
            let delay = self
                .preview
                .gif_frames
                .get(self.preview.gif_frame_idx)
                .map(|f| f.1.clamp(20, 500))
                .unwrap_or(100);
            consider(delay);
        }
        if self.preview_open && self.preview.audio_playing {
            consider(120);
        }
        if self.transfer_active.is_some() {
            consider(if anims_on { 50 } else { 100 });
        }

        let now = Instant::now();
        for t in &self.toasts {
            let elapsed = (now - t.created_at).as_secs_f32();
            let moving = anims_on && t.target_y >= 0.0 && (t.anim_y < 0.0 || (t.anim_y - t.target_y).abs() > 0.25);
            if anims_on && (t.kind == ToastKind::Loading || elapsed < 0.20 || moving) {
                consider(16);
            } else if !t.hovered {
                if now >= t.expires_at {
                    consider(16);
                } else {
                    let rem = (t.expires_at - now).as_secs_f32();
                    if anims_on {
                        if rem < 0.24 {
                            consider(16);
                        } else {
                            let until_fade = ((rem - 0.22) * 1000.0).max(16.0) as u32;
                            consider(until_fade);
                        }
                    } else {
                        let until_exp = (rem * 1000.0).ceil().max(16.0) as u32;
                        consider(until_exp);
                    }
                }
            }
        }

        if let Some(at) = self.disk_cache_save_at {
            let ms = at.saturating_duration_since(now).as_millis() as u32;
            consider(ms.max(16));
        }

        if let Some((_, expires, last_poll)) = self.pending_cloud_open {
            if now >= expires {
                consider(16);
            } else {
                let elapsed_ms = now.duration_since(last_poll).as_millis() as u32;
                consider(2500u32.saturating_sub(elapsed_ms).max(16));
            }
        }

        if let Some(ts) = self.scroll_active_at {
            let el = now.saturating_duration_since(ts).as_secs_f32();
            if el < 0.90 {
                let until_fade = ((0.90 - el) * 1000.0).ceil().max(16.0) as u32;
                consider(until_fade);
            } else if anims_on && el < 1.35 {
                consider(16);
            } else if !anims_on && el < 1.05 {
                consider(20);
            }
        }

        if anims_on {
            let caret = match self.focus {
                FocusField::PathInput
                | FocusField::SearchInput
                | FocusField::InlineRename
                | FocusField::BatchRename => true,
                FocusField::Modal => match self.active_modal {
                    Some(ActiveModal::Confirm { .. })
                    | Some(ActiveModal::InitialSetup { .. })
                    | Some(ActiveModal::Permissions { .. })
                    | Some(ActiveModal::RecycleProperties { .. })
                    | Some(ActiveModal::GitBlame { .. })
                    | Some(ActiveModal::GitInteractiveRebase { .. })
                    | Some(ActiveModal::Submodules { .. })
                    | Some(ActiveModal::GitConflict { .. })
                    | Some(ActiveModal::TransferConflict { .. })
                    | None => false,
                    Some(ActiveModal::Settings { focus_search, ref custom_hex_input, ref bang_trigger_input, ref bang_name_input, ref bang_url_input, .. }) => {
                        focus_search || custom_hex_input.focused || bang_trigger_input.focused || bang_name_input.focused || bang_url_input.focused
                    }
                    Some(ActiveModal::ExtractTo { ref dest_input, ref new_folder_input, .. }) => {
                        dest_input.focused || new_folder_input.as_ref().is_some_and(|i| i.focused)
                    }
                    _ => true,
                },
                FocusField::Pane(_) => {
                    self.active_pane().git_tree.diff_search.open || (self.preview_open && self.preview.diff_search.open)
                }
            };
            if caret {
                consider(530);
            }
        }

        best
    }

    fn on_event(&mut self, win: &Window, event: PlatformEvent) {
        match event {
            PlatformEvent::Resize { width, height, dpi } => {
                self.is_maximized = win.is_maximized();
                self.active_menu = None;
                if let Some(ref mut gfx) = self.gfx {
                    gfx.resize(width, height, dpi);
                }
                self.relayout(win);
                self.render_frame();
            }
            PlatformEvent::DpiChanged { dpi } => {
                let (w, h) = win.client_size_px();
                if let Some(ref mut gfx) = self.gfx {
                    gfx.resize(w, h, dpi);
                }
                self.relayout(win);
                self.render_frame();
            }
            PlatformEvent::Paint => {
                self.drain_async_events();
                if let Some(deadline) = self.closing_after_transfer {
                    if self.transfer_controls.is_empty() || Instant::now() >= deadline {
                        self.closing_after_transfer = None;
                        self.persist_window_session(win);
                        win.destroy();
                        return;
                    }
                }
                self.render_frame();
            }
            PlatformEvent::Wake => {
                let dirty = self.drain_async_events();
                if let Some(deadline) = self.closing_after_transfer {
                    if self.transfer_controls.is_empty() || Instant::now() >= deadline {
                        self.closing_after_transfer = None;
                        self.persist_window_session(win);
                        win.destroy();
                        return;
                    }
                }
                if dirty {
                    win.request_paint();
                }
            }
            PlatformEvent::AnimTick => {
                self.drain_async_events();
                if let Some(at) = self.disk_cache_save_at {
                    if Instant::now() >= at {
                        self.spawn_save_disk_icon_cache();
                    }
                }
                if let Some(deadline) = self.closing_after_transfer {
                    if self.transfer_controls.is_empty() || Instant::now() >= deadline {
                        self.closing_after_transfer = None;
                        self.persist_window_session(win);
                        win.destroy();
                        return;
                    }
                }
                self.step_animations(win);
                if let Some((provider, expires, last_poll)) = self.pending_cloud_open {
                    let now = Instant::now();
                    if now >= expires {
                        self.pending_cloud_open = None;
                    } else if now.duration_since(last_poll) >= std::time::Duration::from_millis(2500) {
                        self.pending_cloud_open = Some((provider, expires, now));
                        self.refresh_cloud_drives();
                        self.check_pending_cloud_open();
                    }
                }
            }
            PlatformEvent::MouseMove { x, y, mods } => {
                self.mouse_x = x;
                self.mouse_y = y;
                if let Some(drag) = self.scrollbar_drag {
                    self.scroll_active_at = Some(Instant::now());
                    self.apply_scrollbar_drag(drag, x, y);
                    win.request_paint();
                    return;
                }
                if let Some(drag) = self.list_col_drag {
                    let dx = x - drag.start_x;
                    match drag.kind {
                        ListColResizeKind::Name => {
                            self.settings.list_col_widths[0] = (drag.start_w + dx).clamp(140.0, 620.0);
                        }
                        ListColResizeKind::Modified => {
                            self.settings.list_col_widths[1] = (drag.start_w - dx).clamp(72.0, 260.0);
                        }
                        ListColResizeKind::Type => {
                            self.settings.list_col_widths[2] = (drag.start_w - dx).clamp(64.0, 240.0);
                        }
                        ListColResizeKind::Size => {
                            self.settings.list_col_widths[3] = (drag.start_w - dx).clamp(60.0, 200.0);
                        }
                    }
                    win.request_paint();
                    return;
                }
                if let Some(ActiveModal::Settings { picker_drag, .. }) = self.active_modal {
                    if picker_drag != 0 {
                        self.update_color_picker_from_point(x, y, picker_drag);
                        win.request_paint();
                        return;
                    }
                }
                if self.focus == FocusField::SearchInput {
                    let sr = crate::gfx::Rect::new(self.layout.search_box.x + 25.0, self.layout.search_box.y, self.layout.search_box.w - 32.0, self.layout.search_box.h);
                    if let Some(ref gfx) = self.gfx {
                        self.search_input.on_mouse_move(gfx, FontKey::Ui115, sr, x);
                    }
                } else if self.focus == FocusField::PathInput {
                    let ar = crate::gfx::Rect::new(self.layout.address_bar.x + 8.0, self.layout.address_bar.y, self.layout.address_bar.w - 16.0, self.layout.address_bar.h);
                    if let Some(ref gfx) = self.gfx {
                        self.path_input.on_mouse_move(gfx, FontKey::Ui12, ar, x);
                    }
                } else if self.focus == FocusField::BatchRename {
                    if let Some(ref gfx) = self.gfx {
                        if let Some(ref mut br) = self.batch_rename {
                            let target_field = if br.pattern_mode { 0 } else { br.active_field.min(1) };
                            if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::BatchRenameField(f) if f == target_field)) {
                                let inp = if br.pattern_mode {
                                    &mut br.pattern_input
                                } else if br.active_field == 0 {
                                    &mut br.find_input
                                } else {
                                    &mut br.replace_input
                                };
                                inp.on_mouse_move(gfx, if br.pattern_mode { FontKey::Mono12 } else { FontKey::Ui12 }, hit.rect.inset(8.0, 0.0), x);
                            }
                        }
                    }
                } else if self.focus == FocusField::Modal {
                    if let Some(ref gfx) = self.gfx {
                        match self.active_modal {
                            Some(ActiveModal::GitCommit { ref mut input, ref mut desc_input, active_field, .. }) => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::GitCommitField(f) if f == active_field)) {
                                    if active_field == 0 {
                                        input.on_mouse_move(gfx, FontKey::Ui125, hit.rect.inset(12.0, 0.0), x);
                                    } else {
                                        desc_input.on_mouse_move_wrapped(gfx, FontKey::Ui12, hit.rect.inset(12.0, 8.0), x, y);
                                    }
                                }
                            }
                            Some(ActiveModal::FtpAuth { ref mut user_input, ref mut pass_input, active_field, .. }) => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::FtpAuthField(f) if f == active_field)) {
                                    if active_field == 0 {
                                        user_input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(10.0, 0.0), x);
                                    } else {
                                        pass_input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(10.0, 0.0), x);
                                    }
                                }
                            }
                            Some(ActiveModal::ExtractTo { ref mut dest_input, .. }) if dest_input.is_dragging() => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::ExtractModalFocusDest)) {
                                    dest_input.on_mouse_move(gfx, FontKey::Ui12, hit.rect.inset(7.0, 0.0), x);
                                }
                            }
                            Some(ActiveModal::GitClone { ref mut url_input, .. }) if url_input.is_dragging() => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::ModalInputClick(_))) {
                                    url_input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(12.0, 0.0), x);
                                }
                            }
                            Some(ActiveModal::NetworkConnect { ref mut unc_input, .. }) if unc_input.is_dragging() => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::ModalInputClick(_))) {
                                    unc_input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(12.0, 0.0), x);
                                }
                            }
                            Some(ActiveModal::FtpConnect { ref mut url_input }) if url_input.is_dragging() => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::ModalInputClick(_))) {
                                    url_input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(12.0, 0.0), x);
                                }
                            }
                            Some(ActiveModal::GitCreateBranch { ref mut input, .. }) if input.is_dragging() => {
                                if let Some(hit) = self.hits.iter().rev().find(|h| matches!(h.action, HitAction::ModalInputClick(_))) {
                                    input.on_mouse_move(gfx, FontKey::Mono12, hit.rect.inset(12.0, 0.0), x);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let mut menu_sub_changed = false;
                if matches!(
                    self.active_menu,
                    Some(ActiveMenu::Context { .. })
                        | Some(ActiveMenu::HomeContext { .. })
                        | Some(ActiveMenu::SidebarContext { .. })
                ) {
                    let prev_flags = match self.active_menu {
                        Some(ActiveMenu::Context { show_more, show_new_sub, show_extract_sub, .. }) => {
                            (show_more, show_new_sub, show_extract_sub)
                        }
                        Some(ActiveMenu::HomeContext { show_more, .. })
                        | Some(ActiveMenu::SidebarContext { show_more, .. }) => (show_more, false, false),
                        _ => (false, false, false),
                    };
                    let in_sub = self.ctx_menu_sub_rect.w > 0.0 && self.ctx_menu_sub_rect.contains(x, y);
                    let in_parent = self.ctx_menu_parent_rect.contains(x, y);
                    let hovered = self.hit_test(x, y).map(|h| h.action.clone());
                    match &mut self.active_menu {
                        Some(ActiveMenu::Context { show_more, show_new_sub, show_extract_sub, .. }) => {
                            if !in_sub && in_parent {
                                match hovered {
                                    Some(HitAction::CtxToggleNewSubmenu) => {
                                        *show_new_sub = true;
                                        *show_extract_sub = false;
                                        *show_more = false;
                                    }
                                    Some(HitAction::CtxToggleExtractSubmenu) => {
                                        *show_extract_sub = true;
                                        *show_new_sub = false;
                                        *show_more = false;
                                    }
                                    Some(HitAction::CtxToggleMoreMenu) => {
                                        *show_more = true;
                                        *show_new_sub = false;
                                        *show_extract_sub = false;
                                    }
                                    Some(HitAction::Noop) | None => {}
                                    _ => {
                                        *show_new_sub = false;
                                        *show_extract_sub = false;
                                        *show_more = false;
                                    }
                                }
                            }
                        }
                        Some(ActiveMenu::HomeContext { show_more, .. })
                        | Some(ActiveMenu::SidebarContext { show_more, .. }) => {
                            if !in_sub && in_parent {
                                match hovered {
                                    Some(HitAction::CtxToggleMoreMenu) => {
                                        *show_more = true;
                                    }
                                    Some(HitAction::Noop) | None => {}
                                    _ => {
                                        *show_more = false;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    let next_flags = match self.active_menu {
                        Some(ActiveMenu::Context { show_more, show_new_sub, show_extract_sub, .. }) => {
                            (show_more, show_new_sub, show_extract_sub)
                        }
                        Some(ActiveMenu::HomeContext { show_more, .. })
                        | Some(ActiveMenu::SidebarContext { show_more, .. }) => (show_more, false, false),
                        _ => (false, false, false),
                    };
                    menu_sub_changed = next_flags != prev_flags;
                }
                if let Some((kind, sx, sw)) = self.active_pane().git_tree.drag_resize {
                    let dx = x - sx;
                    let tree = &mut self.active_pane_mut().git_tree;
                    match kind {
                        crate::app::state::GitTreeResizeKind::GraphSplit => {
                            let total_w = (tree.graph_rect.w + tree.diff_rect.w).max(360.0);
                            tree.graph_split_w = (sw + dx).clamp(72.0, (total_w - 200.0).max(72.0));
                        }
                        crate::app::state::GitTreeResizeKind::ColRefs => {
                            tree.col_refs_w = (sw + dx).clamp(64.0, 260.0);
                        }
                        crate::app::state::GitTreeResizeKind::ColGraph => {
                            tree.col_graph_w = (sw + dx).clamp(44.0, 180.0);
                        }
                        crate::app::state::GitTreeResizeKind::ColDate => {
                            tree.col_date_w = (sw - dx).clamp(76.0, 190.0);
                        }
                        crate::app::state::GitTreeResizeKind::ColAuthor => {
                            tree.col_author_w = (sw - dx).clamp(64.0, 180.0);
                        }
                        crate::app::state::GitTreeResizeKind::ColCommit => {
                            tree.col_commit_w = (sw - dx).clamp(52.0, 120.0);
                        }
                    }
                }
                let prev_scroll_active = self.scroll_active_at.is_some();
                {
                    let ap = self.active_pane();
                    let near_sb = (ap.max_scroll > 0.5
                        && self.layout.pane_primary.contains(x, y)
                        && x >= self.layout.pane_primary.x + self.layout.pane_primary.w - 20.0)
                        || self.layout.pane_secondary.is_some_and(|r| {
                            self.panes.get(1).is_some_and(|p| p.max_scroll > 0.5)
                                && r.contains(x, y)
                                && x >= r.x + r.w - 20.0
                        })
                        || ((self.preview.diff_max_scroll > 0.5 || self.preview.pdf_max_scroll > 0.5)
                            && self.layout.preview_pane.is_some_and(|r| r.contains(x, y) && x >= r.x + r.w - 20.0))
                        || (ap.git_tree_open && {
                            let t = &ap.git_tree;
                            (t.graph_max_scroll > 0.5
                                && t.graph_rect.contains(x, y)
                                && x >= t.graph_rect.x + t.graph_rect.w - 20.0)
                                || (t.diff_max_scroll > 0.5
                                    && t.diff_rect.contains(x, y)
                                    && x >= t.diff_rect.x + t.diff_rect.w - 20.0)
                        });
                    if near_sb {
                        self.scroll_active_at = Some(Instant::now());
                    }
                }
                let scroll_just_activated = !prev_scroll_active && self.scroll_active_at.is_some();
                if self.diff_sel.dragging {
                    if let Some((key, side)) = self
                        .diff_sel
                        .anchor
                        .as_ref()
                        .map(|a| (a.card_key.clone(), a.side))
                    {
                        if let Some(hit) = self.diff_hit_at(x, y, Some((&key, side))) {
                            let ch = if y < hit.hit_rect.y {
                                0
                            } else if y >= hit.hit_rect.y + hit.hit_rect.h {
                                hit.text.chars().map(|c| c.len_utf16()).sum()
                            } else {
                                self.diff_char_idx_at(&hit, x)
                            };
                            self.diff_sel.focus = Some(DiffSelPos {
                                card_key: key,
                                row_idx: hit.row_idx,
                                side,
                                char_idx: ch,
                            });
                        }
                    }
                }
                if self.resizing_split && self.dual_pane {
                    let ws = self.layout.workspace;
                    let preview_w = self.layout.preview_pane.map(|r| r.w).unwrap_or(0.0);
                    let ratio = if self.split_vertical {
                        let avail_w = (ws.w - preview_w).max(200.0);
                        (x - ws.x) / avail_w
                    } else {
                        (y - ws.y) / ws.h.max(160.0)
                    };
                    self.split_ratio = ratio.clamp(0.2, 0.8);
                    self.relayout(win);
                }
                let mut should_capture = false;
                let mut ole_handoff: Option<(Vec<PathBuf>, Option<(PathBuf, Vec<String>)>)> = None;
                if let Some(ref mut fd) = self.file_drag {
                    fd.cur_x = x;
                    fd.cur_y = y;
                    fd.ctrl_held = mods.ctrl;
                    fd.shift_held = mods.shift;
                    if (fd.cur_x - fd.start_x).hypot(fd.cur_y - fd.start_y) > 7.0 {
                        if !fd.active {
                            fd.active = true;
                            should_capture = true;
                        }
                    }
                    if fd.active
                        && (x < 0.0 || y < 0.0 || x >= self.layout.window.w || y >= self.layout.window.h)
                    {
                        ole_handoff = Some((fd.paths.clone(), fd.archive_source.clone()));
                    }
                }
                if let Some((paths, archive_src)) = ole_handoff {
                    self.file_drag = None;
                    self.marquee = None;
                    self.pending_reselect = None;
                    self.pending_miller_open = None;
                    win.release_capture();
                    self.render_frame();
                    if let Some((arc_path, rels)) = archive_src {
                        let ole_dir = crate::fs::archive::archive_temp_dir(&arc_path).join("ole_drag");
                        match crate::fs::archive::extract_items_flat_to_dir(&arc_path, &rels, &ole_dir) {
                            Ok(real_paths) if !real_paths.is_empty() => {
                                win.begin_ole_drag(real_paths);
                            }
                            Ok(_) => {
                                self.show_toast_kind(ToastKind::Error, "Could not prepare archive items for drag");
                            }
                            Err(e) => {
                                self.show_toast_kind(ToastKind::Error, format!("Extract failed: {e}"));
                            }
                        }
                    } else {
                        win.begin_ole_drag(paths);
                    }
                    win.request_paint();
                    return;
                }
                if should_capture {
                    self.marquee = None;
                    win.set_capture();
                }
                if let Some(ref mut td) = self.tab_drag {
                    td.cur_x = x;
                    td.cur_y = y;
                    let out_win = x < -12.0
                        || y < -12.0
                        || x > self.layout.window.w + 12.0
                        || y > self.layout.window.h + 12.0;
                    if out_win && (td.cur_x - td.start_x).hypot(td.cur_y - td.start_y) > 12.0 {
                        td.tearoff = true;
                        td.active = true;
                        td.insert_idx = None;
                    } else if (td.cur_x - td.start_x).hypot(td.cur_y - td.start_y) > 10.0
                        && y > self.layout.tab_bar.y + self.layout.tab_bar.h + 6.0
                    {
                        td.tearoff = false;
                        td.active = true;
                        td.insert_idx = None;
                    } else if (td.cur_x - td.start_x).abs() > 8.0
                        && y >= self.layout.tab_bar.y - 6.0
                        && y <= self.layout.tab_bar.y + self.layout.tab_bar.h + 6.0
                    {
                        td.tearoff = false;
                        td.active = false;
                        let mut tab_rects: Vec<(usize, f32, f32)> = Vec::new();
                        for (ti, tab) in self.tabs.iter().enumerate() {
                            if let Some(hr) = self.hits.iter().find(|h| matches!(h.action, HitAction::TabActivate(id) if id == tab.id)) {
                                tab_rects.push((ti, hr.rect.x, hr.rect.w));
                            }
                        }
                        if !tab_rects.is_empty() {
                            let mut ins = tab_rects.len();
                            for (ti, rx, rw) in &tab_rects {
                                if x < *rx + *rw * 0.5 {
                                    ins = *ti;
                                    break;
                                }
                            }
                            td.insert_idx = Some(ins);
                        }
                    } else {
                        td.tearoff = false;
                    }
                }
                if let Some(ref mut mq) = self.marquee {
                    mq.cur_x = x;
                    mq.cur_y = y;
                    if (mq.cur_x - mq.start_x).hypot(mq.cur_y - mq.start_y) > 5.0 {
                        mq.active = true;
                        let pane_idx = mq.pane_id;
                        let x0 = mq.start_x.min(mq.cur_x);
                        let y0 = mq.start_y.min(mq.cur_y);
                        let x1 = mq.start_x.max(mq.cur_x);
                        let y1 = mq.start_y.max(mq.cur_y);
                        let mut sel_indices = Vec::new();
                        let mut sel_miller: Vec<(usize, usize)> = Vec::new();
                        for h in &self.hits {
                            if !(h.rect.x + h.rect.w >= x0
                                && h.rect.x <= x1
                                && h.rect.y + h.rect.h >= y0
                                && h.rect.y <= y1)
                            {
                                continue;
                            }
                            match h.action {
                                HitAction::FileRow { pane_id, idx } if pane_id == pane_idx => {
                                    sel_indices.push(idx);
                                }
                                HitAction::MillerRow { pane_id, col_idx, row_idx } if pane_id == pane_idx => {
                                    sel_miller.push((col_idx, row_idx));
                                }
                                _ => {}
                            }
                        }
                        let fsizes = &self.folder_sizes;
                        let pane = &mut self.panes[pane_idx];
                        pane.selected.clear();
                        for idx in sel_indices {
                            if let Some(e) = pane.visible_entries.get(idx) {
                                pane.selected.insert(e.path.clone());
                                pane.primary_selected = Some(e.path.clone());
                            }
                        }
                        for (c_idx, r_idx) in sel_miller {
                            if let Some(e) = pane.miller_cols.get(c_idx).and_then(|c| c.entries.get(r_idx)) {
                                pane.selected.insert(e.path.clone());
                                pane.primary_selected = Some(e.path.clone());
                            }
                        }
                        pane.refresh_selected_bytes(fsizes);
                    }
                }
                let mut toast_hov_changed = false;
                for t in &mut self.toasts {
                    let h = t.rect.contains(x, y);
                    if h != t.hovered {
                        t.hovered = h;
                        toast_hov_changed = true;
                    }
                }
                let hover_sig = self.hover_signature(x, y);
                let drag_dirty = self.scrollbar_drag.is_some()
                    || self.list_col_drag.is_some()
                    || self.resizing_split
                    || self.marquee.as_ref().is_some_and(|m| m.active)
                    || self.tab_drag.as_ref().is_some_and(|t| t.active || t.insert_idx.is_some())
                    || self.file_drag.as_ref().is_some_and(|f| f.active)
                    || self.diff_sel.dragging
                    || self.active_pane().git_tree.drag_resize.is_some()
                    || menu_sub_changed
                    || scroll_just_activated
                    || toast_hov_changed
                    || (self.mouse_down && matches!(self.focus, FocusField::PathInput | FocusField::SearchInput | FocusField::InlineRename | FocusField::BatchRename | FocusField::Modal))
                    || hover_sig != self.last_hover_sig;
                if hover_sig != self.last_hover_sig {
                    self.hover_fade_sig = hover_sig;
                    self.hover_fade_t = if hover_sig != 0 && self.animations_enabled() {
                        0.40
                    } else {
                        1.0
                    };
                }
                self.last_hover_sig = hover_sig;
                if drag_dirty {
                    win.request_paint();
                }
            }
            PlatformEvent::MouseLeave => {
                self.mouse_x = -1.0;
                self.mouse_y = -1.0;
                self.mouse_down = false;
                self.mouse_down_pos = None;
                self.last_hover_sig = 0;
                for t in &mut self.toasts {
                    t.hovered = false;
                }
                win.request_paint();
            }
            PlatformEvent::CaptureLost => {
                self.mouse_down = false;
                self.mouse_down_pos = None;
                self.scrollbar_drag = None;
                self.list_col_drag = None;
                self.file_drag = None;
                self.tab_drag = None;
                self.marquee = None;
                self.pending_miller_open = None;
                self.diff_sel.dragging = false;
                self.resizing_split = false;
                let mut picker_was_dragging = false;
                if let Some(ActiveModal::Settings { ref mut picker_drag, .. }) = self.active_modal {
                    if *picker_drag != 0 {
                        picker_was_dragging = true;
                        *picker_drag = 0;
                    }
                }
                if picker_was_dragging {
                    self.settings.save();
                }
                for p in &mut self.panes {
                    p.git_tree.drag_resize = None;
                }
                self.search_input.on_mouse_up();
                self.path_input.on_mouse_up();
                win.request_paint();
            }
            PlatformEvent::NonClientClick => {
                if self.focus == FocusField::InlineRename {
                    self.commit_inline_rename();
                }
                self.mouse_down = false;
                self.mouse_down_pos = None;
                self.scrollbar_drag = None;
                self.list_col_drag = None;
                self.file_drag = None;
                self.tab_drag = None;
                self.marquee = None;
                self.pending_miller_open = None;
                self.diff_sel.dragging = false;
                self.resizing_split = false;
                let mut picker_was_dragging = false;
                if let Some(ActiveModal::Settings { ref mut picker_drag, .. }) = self.active_modal {
                    if *picker_drag != 0 {
                        picker_was_dragging = true;
                        *picker_drag = 0;
                    }
                }
                if picker_was_dragging {
                    self.settings.save();
                }
                for p in &mut self.panes {
                    p.git_tree.drag_resize = None;
                }
                win.release_capture();
                self.active_menu = None;
                self.blur_text_inputs();
                win.request_paint();
            }
            PlatformEvent::MouseDown { x, y, button, mods } => {
                self.mouse_x = x;
                self.mouse_y = y;
                if let Some(ActiveModal::Settings { ref mut kbd_focus, .. }) = self.active_modal {
                    *kbd_focus = None;
                }
                if button == MouseButton::Left {
                    self.mouse_down = true;
                    self.mouse_down_pos = Some((x, y));
                    self.marquee_was_active = false;
                }
                self.pending_reselect = None;

                if button == MouseButton::Right && self.file_drag.as_ref().is_some_and(|d| d.active) {
                    self.file_drag = None;
                    self.marquee = None;
                    win.release_capture();
                    win.request_paint();
                    return;
                }

                if button == MouseButton::X1 {
                    self.navigate_back();
                    win.request_paint();
                    return;
                }
                if button == MouseButton::X2 {
                    self.navigate_forward();
                    win.request_paint();
                    return;
                }

                if self.focus == FocusField::InlineRename {
                    self.commit_inline_rename();
                }

                if let Some(hit) = self.hit_test(x, y).cloned() {
                    if !matches!(hit.action, HitAction::ToggleSpotlightHotkeyRecord) {
                        match self.active_modal {
                            Some(ActiveModal::Settings { ref mut recording_hotkey, .. })
                            | Some(ActiveModal::InitialSetup { ref mut recording_hotkey, .. }) => {
                                *recording_hotkey = false;
                            }
                            _ => {}
                        }
                    }
                    if !matches!(hit.action, HitAction::ExtractModalFocusDest) {
                        if let Some(ActiveModal::ExtractTo { ref mut dest_input, .. }) = self.active_modal {
                            dest_input.blur();
                        }
                    }
                    let is_menu_hit = matches!(
                        hit.action,
                        HitAction::MenuNewFolder
                            | HitAction::MenuNewText
                            | HitAction::MenuNewPs1
                            | HitAction::MenuNewMd
                            | HitAction::MenuShellNew(_)
                            | HitAction::ToolbarExtract
                            | HitAction::CtxToggleNewSubmenu
                            | HitAction::CtxToggleExtractSubmenu
                            | HitAction::MenuExtractSmart(_)
                            | HitAction::MenuExtractHere(_)
                            | HitAction::MenuExtractSubfolder(_)
                            | HitAction::MenuExtractChooseFolder(_)
                            | HitAction::MenuSortField(_)
                            | HitAction::MenuSortOrder(_)
                            | HitAction::MenuGroupByDate
                            | HitAction::MenuViewMode(_)
                            | HitAction::MenuToggleHidden
                            | HitAction::MenuToggleExtensions
                            | HitAction::MenuToggleFileSizes
                            | HitAction::MenuToggleFolderSizes
                            | HitAction::MenuToggleTags
                            | HitAction::MenuToggleDualPane
                            | HitAction::MenuSplitVertical
                            | HitAction::MenuSplitHorizontal
                            | HitAction::MenuSwapPanes
                            | HitAction::MenuClosePane(_)
                            | HitAction::MenuTogglePreview
                            | HitAction::MenuToggleTheme
                            | HitAction::MenuGitCloneModal
                            | HitAction::MenuOpenTerminal
                            | HitAction::MenuBatchRename
                            | HitAction::MenuGitTab(_)
                            | HitAction::MenuDeleteBranch(_)
                            | HitAction::MenuSwitchBranch(_, _)
                            | HitAction::MenuCreateBranch
                            | HitAction::CtxOpen
                            | HitAction::CtxOpenInNewPane(_)
                            | HitAction::CtxOpenWith
                            | HitAction::CtxCut
                            | HitAction::CtxCopy
                            | HitAction::CtxPaste
                            | HitAction::CtxRename
                            | HitAction::CtxExtract
                            | HitAction::CtxCopyPath
                            | HitAction::CtxOpenTerminal
                            | HitAction::CtxProperties
                            | HitAction::CtxRevealExplorer
                            | HitAction::CtxDelete(_)
                            | HitAction::CtxSetTag(_)
                            | HitAction::CtxNativeShellMenu
                            | HitAction::CtxToggleMoreMenu
                            | HitAction::CtxPinQuickAccess(_)
                            | HitAction::CtxUnpinQuickAccess(_)
                            | HitAction::CtxRemoveRecent(_)
                            | HitAction::CtxPinSidebar(_)
                            | HitAction::CtxRemoveSidebar { .. }
                            | HitAction::CtxRestoreDefaultSidebar
                            | HitAction::CtxCopyQuotedPath(_)
                            | HitAction::CtxOpenPowerShell(_)
                            | HitAction::CtxOpenInNewTab(_)
                            | HitAction::CtxCompressZip(_)
                            | HitAction::CtxCloudPin { .. }
                            | HitAction::CtxCloudHydrate(_)
                            | HitAction::CtxShellVerb { .. }
                            | HitAction::CtxHomeOpen(_)
                            | HitAction::CtxHomeCopy(_)
                            | HitAction::CtxHomeCopyPath(_)
                            | HitAction::CtxHomeProperties(_)
                            | HitAction::CtxHomeNativeMenu(_)
                            | HitAction::CtxTabDuplicate(_)
                            | HitAction::CtxTabCloseOthers(_)
                            | HitAction::CtxTabCloseRight(_)
                            | HitAction::CopyCurrentPath
                            | HitAction::NavRefresh
                            | HitAction::LaunchCloud { .. }
                            | HitAction::SidebarToggle
                            | HitAction::SidebarSelect(_)
                            | HitAction::TabNew
                            | HitAction::TabClose(_)
                            | HitAction::OpenSettingsModal
                            | HitAction::OpenNetworkConnectModal
                            | HitAction::OpenFtpConnectModal
                            | HitAction::ToolbarEmptyRecycle
                            | HitAction::ToolbarNewMenu
                            | HitAction::ToolbarSortMenu
                            | HitAction::ToolbarViewMenu
                            | HitAction::ToolbarSplitMenu
                            | HitAction::ToolbarMoreMenu
                            | HitAction::StatusGitToggleMode
                            | HitAction::StatusGitBranchMenu
                            | HitAction::GitStagePaths(_)
                            | HitAction::GitUnstagePaths(_)
                            | HitAction::GitDiscardPaths(_)
                            | HitAction::GitApplyDiffPatch { .. }
                            | HitAction::GitApplySelectedDiffLines { .. }
                            | HitAction::GitStashPush
                            | HitAction::GitStashPop
                            | HitAction::GitOpenRemote
                            | HitAction::GitCopySha(_)
                            | HitAction::GitTreeShowRefs { .. }
                            | HitAction::ToastDismiss(_)
                            | HitAction::ToastCopyError(_)
                            | HitAction::CtxDuplicate
                            | HitAction::CtxTransferOtherPane(_)
                            | HitAction::BreadcrumbChev(_)
                            | HitAction::AddressSuggestionClick(_)
                            | HitAction::NavHistoryMenu { .. }
                            | HitAction::HistoryJump { .. }
                            | HitAction::ToggleListCol(_)
                            | HitAction::ColHeaderResetWidths
                            | HitAction::CtxPermissions(_)
                            | HitAction::CompressOpenModal(_)
                            | HitAction::Noop
                    );
                    if !is_menu_hit {
                        self.active_menu = None;
                    }
                    if !matches!(
                        hit.action,
                        HitAction::AddressBarEdit
                            | HitAction::AddressPasteText
                            | HitAction::AddressPasteAndGo
                            | HitAction::AddressCutText
                            | HitAction::AddressCopyText
                            | HitAction::AddressSelectAll
                    ) && self.focus == FocusField::PathInput
                    {
                        self.path_input.blur();
                        self.focus = FocusField::Pane(self.active_pane_idx);
                    }
                    if !matches!(hit.action, HitAction::SearchBoxClick) && self.focus == FocusField::SearchInput {
                        self.search_input.blur();
                        self.focus = FocusField::Pane(self.active_pane_idx);
                    }
                    if !matches!(hit.action, HitAction::DiffTextRegion | HitAction::GitApplySelectedDiffLines { .. }) && button == MouseButton::Left {
                        self.diff_sel = DiffSelectionState::default();
                    }
                    self.handle_hit_action(hit.action, win, mods, button);
                } else {
                    self.active_menu = None;
                    self.blur_text_inputs();
                    self.diff_sel = DiffSelectionState::default();
                    if button == MouseButton::Left && !mods.ctrl && !mods.shift {
                        self.clear_active_selection();
                        self.close_batch_rename();
                    }
                }
                win.request_paint();
            }
            PlatformEvent::MouseDoubleClick { x, y, button, mods } => {
                self.pending_reselect = None;
                self.suppress_next_single_click = false;
                if button == MouseButton::Left {
                    if let Some(hit) = self.hit_test(x, y).cloned() {
                        match hit.action {
                            HitAction::DiffTextRegion => {
                                if let Some(line) = self.diff_hit_at(x, y, None) {
                                    let pos = self.diff_char_idx_at(&line, x);
                                    let (ws, we) = Self::diff_word_bounds_utf16(&line.text, pos);
                                    self.diff_sel.anchor = Some(DiffSelPos {
                                        card_key: line.card_key.clone(),
                                        row_idx: line.row_idx,
                                        side: line.side,
                                        char_idx: ws,
                                    });
                                    self.diff_sel.focus = Some(DiffSelPos {
                                        card_key: line.card_key,
                                        row_idx: line.row_idx,
                                        side: line.side,
                                        char_idx: we,
                                    });
                                    self.diff_sel.dragging = false;
                                }
                            }
                            HitAction::PaneBackground(pane_id) => {
                                if self.settings.double_click_up {
                                    self.active_pane_idx = pane_id;
                                    self.focus = FocusField::Pane(pane_id);
                                    let p = &self.panes[pane_id];
                                    if !p.is_home_view && !p.is_recycle_view && !p.is_cloud_view && !p.is_network_view && !p.is_search_mode {
                                        if let Some(loc) = p.ftp.clone() {
                                            let mut next_loc = loc;
                                            if let Some(parent) = next_loc.parent_remote() {
                                                next_loc.remote_path = parent;
                                                self.navigate_ftp(pane_id, next_loc, true);
                                            }
                                        } else if let Some(arc) = p.archive.clone() {
                                            if let Some(parent_in) = arc.parent_inner() {
                                                self.navigate_archive(
                                                    pane_id,
                                                    crate::fs::archive::ArchiveLocation::from_inner(arc.archive_path, &parent_in),
                                                    true,
                                                );
                                            } else if let Some(parent_dir) = arc.archive_path.parent().map(|d| d.to_path_buf()) {
                                                self.navigate_to(pane_id, parent_dir, true);
                                            }
                                        } else if let Some(parent) = p.dir.parent().map(|d| d.to_path_buf()) {
                                            self.navigate_to(pane_id, parent, true);
                                        }
                                    }
                                }
                            }
                            HitAction::FileRow { pane_id, idx } => {
                                if !self.settings.single_click_open {
                                    self.active_pane_idx = pane_id;
                                    self.select_index(pane_id, idx, Modifiers::default());
                                    self.open_selected();
                                }
                            }
                            HitAction::HomeItem { pane_id, path } => {
                                if !self.settings.single_click_open {
                                    self.active_pane_idx = pane_id;
                                    self.navigate_to(pane_id, path, true);
                                }
                            }
                            HitAction::ExtractModalSelectEntry(idx) => {
                                let open_dir = if let Some(ActiveModal::ExtractTo { ref entries, .. }) = self.active_modal {
                                    entries.get(idx).filter(|e| e.is_dir).map(|e| e.path.clone())
                                } else {
                                    None
                                };
                                if let Some(dir) = open_dir {
                                    self.navigate_extract_modal_dir(dir, true, true);
                                }
                            }
                            HitAction::ToggleDateGroup { .. }
                            | HitAction::HomeToggleSection(_)
                            | HitAction::SidebarToggle
                            | HitAction::ToolbarPreviewToggle
                            | HitAction::ToolbarThemeToggle
                            | HitAction::StatusGitToggleMode
                            | HitAction::StatusGitToggleTree
                            | HitAction::StatusGitChangesFilter(_)
                            | HitAction::GitDiffCollapseToggleAll
                            | HitAction::GitDiffToggleSplit(_)
                            | HitAction::GitWorkingToggleFile(_)
                            | HitAction::GitTreeToggleFile(_)
                            | HitAction::GitStagePaths(_)
                            | HitAction::GitUnstagePaths(_)
                            | HitAction::GitCommitToggleStageAll
                            | HitAction::GitCommitToggleAmend
                            | HitAction::ExtractModalToggleOpenAfter
                            | HitAction::ExtractModalToggleOverwrite
                            | HitAction::PreviewToggleDiff(_)
                            | HitAction::SettingsSelectCategory(_)
                            | HitAction::SettingsFocusSearch
                            | HitAction::SettingsClearSearch
                            | HitAction::SettingsFocusHex
                            | HitAction::SettingsCycleStartupPage
                            | HitAction::SettingsCycleDefaultView
                            | HitAction::SettingsToggleSingleClickOpen
                            | HitAction::SettingsToggleDoubleClickUp
                            | HitAction::SettingsToggleConfirmTrash
                            | HitAction::SettingsToggleConfirmPermDelete
                            | HitAction::SettingsToggleConfirmExtChange
                            | HitAction::SettingsToggleRestoreTabs
                            | HitAction::SettingsToggleRememberBounds
                            | HitAction::SettingsToggleConfirmCloseTabs
                            | HitAction::SettingsToggleStatusBar
                            | HitAction::SettingsCycleTerminalApp
                            | HitAction::SettingsCycleTextEditor
                            | HitAction::SettingsCycleDefaultSortBy
                            | HitAction::SettingsSetDefaultSortAsc(_)
                            | HitAction::SettingsToggleFoldersFirst
                            | HitAction::SettingsToggleNaturalSort
                            | HitAction::SettingsOpenIni
                            | HitAction::SettingsOpenCrashFolder
                            | HitAction::SettingsExportDiagnostics
                            | HitAction::SettingsClearCrashLogs
                            | HitAction::SettingsResetPins
                            | HitAction::SettingsResetDefaults
                            | HitAction::SettingsToggleColorPicker
                            | HitAction::SettingsColorPickerSvStart
                            | HitAction::SettingsColorPickerHueStart
                            | HitAction::SettingsSetIconStyle(_)
                            | HitAction::SettingsSetIconSize(_)
                            | HitAction::SettingsSetRowDensity(_)
                            | HitAction::SettingsToggleThumbnails
                            | HitAction::SettingsToggleTheme
                            | HitAction::SettingsSetThemeMode(_)
                            | HitAction::SettingsSetDateFormat(_)
                            | HitAction::SettingsToggleHidden
                            | HitAction::SettingsToggleSystemFiles
                            | HitAction::SettingsToggleFileSizes
                            | HitAction::SettingsToggleFolderSizes
                            | HitAction::SettingsToggleTags
                            | HitAction::SettingsToggleSidebarDriveStorage
                            | HitAction::SettingsToggleOpenTabsDualPane
                            | HitAction::SettingsToggleCtxOpenInNewPane
                            | HitAction::SettingsToggleReplaceWinE
                            | HitAction::SettingsToggleSpotlight
                            | HitAction::SettingsToggleSpotlightAutostart
                            | HitAction::SettingsToggleAnimations
                            | HitAction::SettingsToggleSpotlightAnimations
                            | HitAction::InitialSetupStep(_)
                            | HitAction::InitialSetupSetDefaultView(_)
                            | HitAction::InitialSetupToggleWinE
                            | HitAction::InitialSetupToggleSpotlight
                            | HitAction::InitialSetupToggleSpotlightAutostart
                            | HitAction::OpenOnboarding
                            | HitAction::MenuToggleHidden
                            | HitAction::MenuToggleExtensions
                            | HitAction::MenuToggleFileSizes
                            | HitAction::MenuToggleFolderSizes
                            | HitAction::MenuToggleTags
                            | HitAction::BatchRenameMode(_)
                            | HitAction::BatchRenameToggleSeq
                            | HitAction::BatchRenameToggleExt
                            | HitAction::BatchRenameToggleCase
                            | HitAction::BatchRenameCycleCase
                            | HitAction::SortColumnHeader(_)
                            | HitAction::NavBack
                            | HitAction::NavForward
                            | HitAction::NavRefresh
                            | HitAction::LaunchCloud { .. } => {
                                self.handle_hit_action(hit.action, win, mods, MouseButton::Left);
                            }
                            _ => {}
                        }
                    }
                }
                win.request_paint();
            }
            PlatformEvent::MouseUp { x, y, button, mods } => {
                self.search_input.on_mouse_up();
                self.path_input.on_mouse_up();
                if let Some(ref mut ir) = self.inline_rename {
                    ir.input.on_mouse_up();
                }
                if let Some(ref mut br) = self.batch_rename {
                    br.pattern_input.on_mouse_up();
                    br.find_input.on_mouse_up();
                    br.replace_input.on_mouse_up();
                }
                match self.active_modal {
                    Some(ActiveModal::CommandPalette { ref mut input, .. }) => input.on_mouse_up(),
                    Some(ActiveModal::GitCommit { ref mut input, ref mut desc_input, .. }) => {
                        input.on_mouse_up();
                        desc_input.on_mouse_up();
                    }
                    Some(ActiveModal::GitClone { ref mut url_input, .. }) => url_input.on_mouse_up(),
                    Some(ActiveModal::NetworkConnect { ref mut unc_input, .. }) => unc_input.on_mouse_up(),
                    Some(ActiveModal::FtpConnect { ref mut url_input }) => url_input.on_mouse_up(),
                    Some(ActiveModal::FtpAuth { ref mut user_input, ref mut pass_input, .. }) => {
                        user_input.on_mouse_up();
                        pass_input.on_mouse_up();
                    }
                    Some(ActiveModal::GitCreateBranch { ref mut input, .. }) => input.on_mouse_up(),
                    Some(ActiveModal::ExtractTo { ref mut dest_input, ref mut new_folder_input, .. }) => {
                        dest_input.on_mouse_up();
                        if let Some(ref mut nf) = *new_folder_input {
                            nf.on_mouse_up();
                        }
                    }
                    Some(ActiveModal::Settings { ref mut search_input, ref mut custom_hex_input, .. }) => {
                        search_input.on_mouse_up();
                        custom_hex_input.on_mouse_up();
                    }
                    _ => {}
                }
                if button == MouseButton::Left {
                    self.mouse_down = false;
                    self.mouse_down_pos = None;
                }
                self.scrollbar_drag = None;
                if self.list_col_drag.take().is_some() {
                    self.settings.save();
                }
                let marquee_was_active = self.marquee.take().is_some_and(|m| m.active);
                self.diff_sel.dragging = false;
                self.resizing_split = false;
                let mut picker_was_dragging = false;
                if let Some(ActiveModal::Settings { ref mut picker_drag, .. }) = self.active_modal {
                    if *picker_drag != 0 {
                        picker_was_dragging = true;
                        *picker_drag = 0;
                    }
                }
                if picker_was_dragging {
                    self.settings.save();
                }
                for p in &mut self.panes {
                    p.git_tree.drag_resize = None;
                }
                let finished_file_drag = self.file_drag.take();
                let finished_tab_drag = self.tab_drag.take();
                let pending_reselect = self.pending_reselect.take();
                let pending_miller_open = self.pending_miller_open.take();
                win.release_capture();

                let mut drag_was_active = false;
                if let Some(drag) = finished_file_drag {
                    drag_was_active = drag.active;
                    if drag.active {
                        let from_archive = drag.archive_source.is_some();
                        if let Some(resolved) = self.resolve_drop_target_for_paths_with(
                            &drag.paths,
                            Some(drag.src_pane),
                            x,
                            y,
                            mods.ctrl,
                            mods.shift,
                            from_archive,
                        ) {
                            if let Some((arc_path, rels)) = drag.archive_source {
                                let tkey = crate::fs::archive_drop_toast_key(&arc_path);
                                match resolved {
                                    DropTarget::Dir { dir, label, .. } => {
                                        self.show_toast_keyed(
                                            tkey,
                                            ToastKind::Loading,
                                            format!("Extracting {} item(s) to {label}...", rels.len()),
                                        );
                                        self.fs.request_archive_drop(arc_path, rels, dir);
                                    }
                                    DropTarget::OpenWith { app_path, label } => {
                                        self.show_toast_keyed(
                                            tkey,
                                            ToastKind::Loading,
                                            format!("Preparing {} item(s) for {label}...", rels.len()),
                                        );
                                        self.fs.request_archive_drop_open_with(arc_path, rels, app_path, label);
                                    }
                                    DropTarget::RecycleBin
                                    | DropTarget::FtpUpload { .. }
                                    | DropTarget::FtpDownload { .. } => {}
                                }
                            } else {
                                self.execute_drop_target(resolved, &drag.paths);
                            }
                        }
                    }
                }

                if let Some((pane_id, idx)) = pending_reselect {
                    if !drag_was_active && !mods.ctrl && !mods.shift {
                        self.select_index(pane_id, idx, Modifiers::default());
                    }
                }
                if let Some((pane_id, col_idx, row_idx)) = pending_miller_open {
                    if !drag_was_active && !marquee_was_active && button == MouseButton::Left && !mods.ctrl && !mods.shift {
                        if let Some(entry) = self.panes.get(pane_id)
                            .and_then(|p| p.miller_cols.get(col_idx))
                            .and_then(|c| c.entries.get(row_idx))
                            .cloned()
                        {
                            self.panes[pane_id].miller_cols[col_idx].selected = Some(row_idx);
                            self.panes[pane_id].miller_active_col = col_idx;
                            self.panes[pane_id].selected.clear();
                            self.panes[pane_id].selected.insert(entry.path.clone());
                            self.panes[pane_id].primary_selected = Some(entry.path.clone());
                            if entry.is_dir {
                                self.navigate_to(pane_id, entry.path, true);
                            } else {
                                self.panes[pane_id].miller_cols.truncate(col_idx + 1);
                                self.trigger_preview_for_selection();
                            }
                        }
                    }
                }
                let suppress_single = self.suppress_next_single_click;
                self.suppress_next_single_click = false;
                if self.settings.single_click_open
                    && !suppress_single
                    && button == MouseButton::Left
                    && !drag_was_active
                    && !marquee_was_active
                    && !mods.ctrl
                    && !mods.shift
                    && self.active_modal.is_none()
                    && self.active_menu.is_none()
                {
                    match self.hit_test(x, y).map(|h| h.action.clone()) {
                        Some(HitAction::FileRow { .. }) => self.open_selected(),
                        Some(HitAction::HomeItem { pane_id, path }) => {
                            self.active_pane_idx = pane_id;
                            self.navigate_to(pane_id, path, true);
                        }
                        _ => {}
                    }
                }

                if let Some(td) = finished_tab_drag {
                    if td.tearoff {
                        if self.tabs.iter().any(|t| t.id == td.tab_id) {
                            let target = self.tab_launch_target_by_id(td.tab_id);
                            platform::spawn_in_process_app_window("Velum", 1220, 760, move |w| {
                                VelumApp::new_with_opts(w, target, true)
                            });
                            if self.tabs.len() > 1 {
                                self.handle_hit_action(HitAction::TabClose(td.tab_id), win, mods, MouseButton::Left);
                            }
                        }
                    } else if td.active {
                        if let Some(side) = self.tab_drop_zone(x, y) {
                            if let Some(dragged_tab) = self.tabs.iter().find(|t| t.id == td.tab_id).cloned() {
                                self.save_active_pane_to_tab();
                                let vertical = matches!(side, DropSplitSide::Left | DropSplitSide::Right);
                                let target_is_first = matches!(side, DropSplitSide::Left | DropSplitSide::Top);
                                self.split_vertical = vertical;
                                self.dual_pane = true;
                                if self.tabs.len() > 1 {
                                    let was_active = td.tab_id == self.active_tab_id;
                                    self.tabs.retain(|t| t.id != td.tab_id);
                                    if was_active {
                                        if let Some(first_tab) = self.tabs.first().cloned() {
                                            self.active_tab_id = first_tab.id;
                                            if !target_is_first {
                                                self.restore_tab_to_pane(first_tab, 0);
                                            }
                                        }
                                    }
                                }
                                let dest_pane = if target_is_first { 0 } else { 1 };
                                if target_is_first {
                                    if let Some(tab0) = self.tabs.iter().find(|t| t.id == self.active_tab_id).cloned() {
                                        self.restore_tab_to_pane(tab0, 1);
                                    } else {
                                        let cur0 = self.panes[0].dir.clone();
                                        self.navigate_to(1, cur0, false);
                                    }
                                }
                                self.restore_tab_to_pane(dragged_tab, dest_pane);
                                self.active_pane_idx = dest_pane;
                                self.focus = FocusField::Pane(dest_pane);
                                self.relayout(win);
                            }
                        }
                    } else if let Some(ins) = td.insert_idx {
                        if let Some(from) = self.tabs.iter().position(|t| t.id == td.tab_id) {
                            let to = if ins > from { ins - 1 } else { ins };
                            if from != to && to < self.tabs.len() {
                                let tab = self.tabs.remove(from);
                                self.tabs.insert(to, tab);
                            }
                        }
                    }
                }

                win.request_paint();
            }
            PlatformEvent::MouseWheel { x, y, delta_y, delta_x, mods } => {
                let wheel_mul = (platform::wheel_scroll_lines() / 3.0).clamp(0.5, 4.0);
                if let Some(ref mut modal) = self.active_modal {
                    match modal {
                        ActiveModal::Settings {
                            target_scroll_y,
                            max_scroll,
                            color_picker_open,
                            ..
                        } => {
                            *target_scroll_y = (*target_scroll_y - delta_y * 92.0 * wheel_mul)
                                .clamp(0.0, (*max_scroll).max(0.0));
                            *color_picker_open = false;
                            self.scroll_active_at = Some(Instant::now());
                            win.request_paint();
                        }
                        ActiveModal::ExtractTo {
                            target_scroll_y,
                            max_scroll,
                            ..
                        } => {
                            *target_scroll_y = (*target_scroll_y - delta_y * 92.0 * wheel_mul)
                                .clamp(0.0, (*max_scroll).max(0.0));
                            self.scroll_active_at = Some(Instant::now());
                            win.request_paint();
                        }
                        ActiveModal::GitConflict {
                            target_scroll_y,
                            max_scroll,
                            ..
                        }
                        | ActiveModal::Permissions {
                            target_scroll_y,
                            max_scroll,
                            ..
                        }
                        | ActiveModal::GitBlame {
                            target_scroll_y,
                            max_scroll,
                            ..
                        } => {
                            *target_scroll_y = (*target_scroll_y - delta_y * 92.0 * wheel_mul)
                                .clamp(0.0, (*max_scroll).max(0.0));
                            self.scroll_active_at = Some(Instant::now());
                            win.request_paint();
                        }
                        ActiveModal::GitInteractiveRebase { scroll_y, entries, .. } => {
                            let max_s = (entries.len() as f32 * 36.0 - 280.0).max(0.0);
                            *scroll_y = (*scroll_y - delta_y * 72.0 * wheel_mul).clamp(0.0, max_s);
                            self.scroll_active_at = Some(Instant::now());
                            win.request_paint();
                        }
                        ActiveModal::Submodules { scroll_y, items, .. } => {
                            let max_s = (items.len() as f32 * 44.0 - 280.0).max(0.0);
                            *scroll_y = (*scroll_y - delta_y * 72.0 * wheel_mul).clamp(0.0, max_s);
                            self.scroll_active_at = Some(Instant::now());
                            win.request_paint();
                        }
                        ActiveModal::CommandPalette {
                            input,
                            selected_idx: _,
                            scroll_offset,
                        } => {
                            let total = filter_palette(input.text.trim()).len();
                            let step = if delta_y > 0.0 { -1isize } else if delta_y < 0.0 { 1isize } else { 0 };
                            if total > 9 && step != 0 {
                                let max_off = total.saturating_sub(9);
                                *scroll_offset = ((*scroll_offset as isize) + step * 2).clamp(0, max_off as isize) as usize;
                                self.scroll_active_at = Some(Instant::now());
                            }
                            win.request_paint();
                        }
                        ActiveModal::GitCommit { desc_input, .. } => {
                            desc_input.scroll_wrapped(-delta_y * 36.0 * wheel_mul);
                            win.request_paint();
                        }
                        _ => {}
                    }
                    return;
                }
                if matches!(self.active_menu, Some(ActiveMenu::GitBranch { .. })) {
                    let total_branches = self
                        .active_pane()
                        .git
                        .as_ref()
                        .map(|g| {
                            g.branches
                                .iter()
                                .filter(|b| b.is_remote == self.git_branch_tab_remotes)
                                .count()
                        })
                        .unwrap_or(0);
                    let max_scroll = total_branches.saturating_sub(9);
                    let step = if delta_y > 0.0 { -1isize } else if delta_y < 0.0 { 1isize } else { 0 };
                    if max_scroll > 0 && step != 0 {
                        self.git_branch_scroll = ((self.git_branch_scroll as isize) + step * 2)
                            .clamp(0, max_scroll as isize) as usize;
                        win.request_paint();
                    }
                    return;
                }
                if self.active_menu.is_some() {
                    return;
                }
                if self.transfer_active.is_some() && self.transfer_hud_rect.contains(x, y) {
                    return;
                }
                self.scroll_active_at = Some(Instant::now());
                if self.layout.sidebar.contains(x, y) && self.layout.sidebar.w > 1.0 {
                    self.sidebar_target_scroll_y = (self.sidebar_target_scroll_y - delta_y * 84.0 * wheel_mul)
                        .clamp(0.0, self.sidebar_max_scroll.max(0.0));
                    if self.next_wakeup_ms().is_none_or(|ms| ms > 16) {
                        win.request_paint();
                    }
                    return;
                }
                if let Some(prev_r) = self.layout.preview_pane {
                    if prev_r.contains(x, y) {
                        let is_text_or_diff = (self.preview.show_git_diff && self.preview.git_diff.is_some())
                            || matches!(
                                self.preview.data.as_ref(),
                                Some(crate::fs::QuickPreviewData::Text { .. } | crate::fs::QuickPreviewData::Archive { .. })
                            );
                        if is_text_or_diff {
                            self.preview.diff_target_scroll_y = (self.preview.diff_target_scroll_y - delta_y * 84.0 * wheel_mul)
                                .clamp(0.0, self.preview.diff_max_scroll.max(0.0));
                        } else {
                            self.preview.pdf_target_scroll_y = (self.preview.pdf_target_scroll_y - delta_y * 100.0 * wheel_mul)
                                .clamp(0.0, self.preview.pdf_max_scroll.max(0.0));
                        }
                        if self.next_wakeup_ms().is_none_or(|ms| ms > 16) {
                            win.request_paint();
                        }
                        return;
                    }
                }
                let pane_idx = if let Some(sec) = self.layout.pane_secondary {
                    if sec.contains(x, y) { 1 } else { 0 }
                } else {
                    0
                };
                let pane_rect = if pane_idx == 0 {
                    self.layout.pane_primary
                } else {
                    self.layout.pane_secondary.unwrap_or(self.layout.pane_primary)
                };
                let pane = &mut self.panes[pane_idx];
                if pane.git_mode
                    && pane.git_tree_open
                    && pane.git.is_some()
                    && !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_search_mode
                {
                    if pane.git_tree.diff_rect.contains(x, y) {
                        pane.git_tree.diff_target_scroll_y = (pane.git_tree.diff_target_scroll_y - delta_y * 116.0 * wheel_mul)
                            .clamp(0.0, pane.git_tree.diff_max_scroll.max(0.0));
                    } else {
                        pane.git_tree.graph_target_scroll_y = (pane.git_tree.graph_target_scroll_y - delta_y * 116.0 * wheel_mul)
                            .clamp(0.0, pane.git_tree.graph_max_scroll.max(0.0));
                    }
                } else if pane.git_mode
                    && !pane.git_tree_open
                    && pane.git_changes_only
                    && pane.git.is_some()
                    && !pane.is_home_view
                    && !pane.is_recycle_view
                    && !pane.is_search_mode
                {
                    pane.git_tree.working_target_scroll_y = (pane.git_tree.working_target_scroll_y - delta_y * 116.0 * wheel_mul)
                        .clamp(0.0, pane.git_tree.working_max_scroll.max(0.0));
                } else if pane.view_mode == ViewMode::Columns {
                    let total_w = pane.miller_cols.len() as f32 * theme::MILLER_COL_WIDTH;
                    let max_sx = (total_w - pane_rect.w).max(0.0);
                    let h_delta = if delta_x.abs() > 0.001 {
                        delta_x
                    } else if mods.shift {
                        -delta_y
                    } else {
                        0.0
                    };
                    if h_delta.abs() > 0.001 {
                        pane.miller_target_scroll_x = (pane.miller_target_scroll_x + h_delta * 104.0 * wheel_mul).clamp(0.0, max_sx);
                    }
                    if delta_y.abs() > 0.001 && !mods.shift {
                        let rel_x = (x - pane_rect.x + pane.miller_scroll_x).max(0.0);
                        let col_i = (rel_x / theme::MILLER_COL_WIDTH).floor() as usize;
                        if let Some(col) = pane.miller_cols.get_mut(col_i) {
                            let max_sy = col.max_scroll.max(
                                (col.entries.len() as f32 * theme::MILLER_ROW_HEIGHT - pane_rect.h + 18.0).max(0.0),
                            );
                            col.target_scroll_y = (col.target_scroll_y - delta_y * 84.0 * wheel_mul).clamp(0.0, max_sy);
                        }
                    }
                } else {
                    let max_s = pane.max_scroll.max(0.0);
                    pane.target_scroll_y = (pane.target_scroll_y - delta_y * 96.0 * wheel_mul).clamp(0.0, max_s);
                }
                if self.next_wakeup_ms().is_none_or(|ms| ms > 16) {
                    win.request_paint();
                }
            }
            PlatformEvent::KeyDown { vk, mods } => {
                if let Some(ref mut fd) = self.file_drag {
                    fd.ctrl_held = mods.ctrl;
                    fd.shift_held = mods.shift;
                }
                self.on_key_down(vk, mods, win);
                win.request_paint();
            }
            PlatformEvent::KeyUp { mods, .. } => {
                if let Some(ref mut fd) = self.file_drag {
                    fd.ctrl_held = mods.ctrl;
                    fd.shift_held = mods.shift;
                    win.request_paint();
                }
            }
            PlatformEvent::Char { ch, mods } => {
                self.on_char(ch, mods, win);
                win.request_paint();
            }
            PlatformEvent::DropFiles { x, y, paths } => {
                if !paths.is_empty() {
                    if let Some(resolved) = self.resolve_drop_target_for_paths(&paths, None, x, y, true) {
                        self.execute_drop_target(resolved, &paths);
                    } else {
                        let p = self.active_pane();
                        if let Some(loc) = p.ftp.clone() {
                            let idx = self.active_pane_idx;
                            self.start_ftp_upload(idx, loc, paths);
                        } else {
                            let allow_fallback = !p.is_home_view
                                && !p.is_recycle_view
                                && !p.is_network_view
                                && !p.is_cloud_view
                                && !p.is_search_mode
                                && p.active_tag_view.is_none()
                                && p.archive.is_none();
                            let dest = p.dir.clone();
                            if allow_fallback && dest.is_dir() {
                                self.enqueue_transfer(
                                    crate::fs::transfer::TransferKind::Copy,
                                    paths,
                                    Some(dest),
                                    false,
                                );
                            }
                        }
                    }
                    win.request_paint();
                }
            }
            PlatformEvent::OleDragFinished { moved } => {
                if moved {
                    self.refresh_active_pane();
                    if self.dual_pane {
                        let other = 1 - self.active_pane_idx;
                        let od = self.panes[other].dir.clone();
                        let op = &self.panes[other];
                        if !op.is_home_view
                            && !op.is_recycle_view
                            && !op.is_network_view
                            && !op.is_cloud_view
                            && op.ftp.is_none()
                            && op.archive.is_none()
                            && op.active_tag_view.is_none()
                        {
                            self.load_pane_dir(other, od, false);
                        }
                    }
                }
                win.request_paint();
            }
            PlatformEvent::SystemThemeChanged { is_light } => {
                if self.settings.theme_mode == theme::ThemeMode::System {
                    let base = if is_light {
                        theme::Palette::light_mica()
                    } else {
                        theme::Palette::dark_mica()
                    };
                    self.palette = base.with_selection_accent(self.settings.selection_accent);
                    self.ensure_installed_cloud_logos_loaded();
                    if self.panes.iter().any(|p| p.is_cloud_view) {
                        self.ensure_cloud_logos_loaded();
                    }
                    win.set_mica_dark_mode(!is_light);
                    win.request_paint();
                }
            }
            PlatformEvent::WindowClickActivated => {
                self.suppress_next_single_click = true;
            }
            PlatformEvent::CloseRequested => {
                if !self.transfer_controls.is_empty() || self.transfer_active.is_some() {
                    self.active_modal = Some(ActiveModal::Confirm {
                        title: "Transfer in progress".into(),
                        message: "A file transfer is still running. Stop it and exit Velum?".into(),
                        confirm_label: "Stop & Exit",
                        danger: true,
                        action: ConfirmAction::CancelTransfersAndClose,
                    });
                    self.focus = FocusField::Modal;
                    win.request_paint();
                } else if self.settings.confirm_close_multiple_tabs && self.tabs.len() > 1 {
                    let n = self.tabs.len();
                    self.active_modal = Some(ActiveModal::Confirm {
                        title: "Close Velum?".into(),
                        message: format!("Close all {n} open tabs and exit Velum?"),
                        confirm_label: "Close all",
                        danger: false,
                        action: ConfirmAction::CloseMultipleTabs,
                    });
                    self.focus = FocusField::Modal;
                    win.request_paint();
                } else {
                    self.persist_window_session(win);
                    win.destroy();
                }
            }
            PlatformEvent::DeviceChange => {
                self.refresh_cloud_drives();
                self.check_pending_cloud_open();
                self.fs.invalidate_search_index();
                for i in 0..self.panes.len() {
                    let p = &self.panes[i];
                    let stale = !p.is_home_view
                        && !p.is_recycle_view
                        && !p.is_cloud_view
                        && !p.is_network_view
                        && !p.is_search_mode
                        && p.ftp.is_none()
                        && p.active_tag_view.is_none()
                        && !p.dir.exists();
                    if stale {
                        self.fs.release_watch(self.places.home.clone());
                        self.load_home_view(i, false);
                        self.show_toast("Drive disconnected");
                    }
                }
                win.request_paint();
            }
            PlatformEvent::OpenPathInNewTab(path) => {
                let target_dir = if path.is_dir() {
                    path.clone()
                } else if let Some(parent) = path.parent() {
                    self.pending_select_paths[self.active_pane_idx.min(1)] = Some(path.clone());
                    parent.to_path_buf()
                } else {
                    path.clone()
                };
                self.open_path_in_new_tab(target_dir);
                win.request_paint();
            }
            PlatformEvent::SpawnNewWindow(target) => {
                platform::spawn_in_process_app_window("Velum", 1220, 760, move |w| {
                    VelumApp::new_with_opts(w, target, true)
                });
            }
            PlatformEvent::SpotlightToggle
            | PlatformEvent::SpotlightShow
            | PlatformEvent::WindowDeactivated => {}
            PlatformEvent::ClipboardChanged => {
                self.refresh_clipboard_cache();
                win.request_paint();
            }
        }
    }
}

fn normalize_address_input(raw: &str) -> String {
    raw.chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect::<String>()
        .trim()
        .trim_matches('"')
        .trim()
        .to_string()
}

impl VelumApp {
    fn navigate_address_string(&mut self, raw: String) {
        let raw = normalize_address_input(&raw);
        if let Some(cmd_query) = raw.strip_prefix('>') {
            self.open_command_palette_with(cmd_query.trim());
        } else if let Some(loc) = parse_ftp_url(&raw) {
            let idx = self.active_pane_idx;
            self.navigate_ftp(idx, loc, true);
        } else if raw.starts_with("\\\\") {
            self.connect_and_navigate_unc(&raw, None);
        } else if let Some(arc) = crate::fs::archive::resolve_archive_address(&raw) {
            let idx = self.active_pane_idx;
            self.navigate_archive(idx, arc, true);
        } else if !raw.is_empty() {
            let idx = self.active_pane_idx;
            self.navigate_to(idx, PathBuf::from(raw), true);
        }
    }

    fn pane_launch_target(&self, pane_idx: usize) -> Option<PathBuf> {
        let p = self.panes.get(pane_idx)?;
        launch_target_for_flags(
            p.is_home_view,
            p.is_recycle_view,
            p.is_cloud_view,
            p.is_network_view,
            &p.dir,
        )
    }

    fn tab_launch_target_by_id(&self, tab_id: u64) -> Option<PathBuf> {
        if tab_id == self.active_tab_id {
            return self.pane_launch_target(0);
        }
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        launch_target_for_flags(
            tab.is_home_view,
            tab.is_recycle_view,
            tab.is_cloud_view,
            tab.is_network_view,
            &tab.dir,
        )
    }

    pub(crate) fn ole_fallback_pane_idx(&self, x: f32, y: f32) -> Option<usize> {
        if let Some(sec) = self.layout.pane_secondary {
            if sec.contains(x, y) {
                return Some(1);
            }
        }
        if self.layout.pane_primary.contains(x, y) {
            return Some(0);
        }
        None
    }

    pub(crate) fn clamp_drop_target_to_allowed(target: Option<DropTarget>, allowed: u32) -> Option<DropTarget> {
        match target? {
            DropTarget::Dir { pane_id, dir, label, is_copy } => {
                let can_move = (allowed & 2) != 0;
                let can_copy = (allowed & 1) != 0;
                if is_copy {
                    if can_copy {
                        Some(DropTarget::Dir { pane_id, dir, label, is_copy: true })
                    } else if can_move {
                        Some(DropTarget::Dir { pane_id, dir, label, is_copy: false })
                    } else {
                        None
                    }
                } else if can_move {
                    Some(DropTarget::Dir { pane_id, dir, label, is_copy: false })
                } else if can_copy {
                    Some(DropTarget::Dir { pane_id, dir, label, is_copy: true })
                } else {
                    None
                }
            }
            DropTarget::RecycleBin => {
                if (allowed & 2) != 0 {
                    Some(DropTarget::RecycleBin)
                } else {
                    None
                }
            }
            DropTarget::OpenWith { app_path, label } => {
                if (allowed & (1 | 2)) != 0 {
                    Some(DropTarget::OpenWith { app_path, label })
                } else {
                    None
                }
            }
            DropTarget::FtpUpload { pane_id, loc } => {
                if (allowed & (1 | 2)) != 0 {
                    Some(DropTarget::FtpUpload { pane_id, loc })
                } else {
                    None
                }
            }
            DropTarget::FtpDownload { pane_id, src_loc, dest_dir } => {
                if (allowed & (1 | 2)) != 0 {
                    Some(DropTarget::FtpDownload { pane_id, src_loc, dest_dir })
                } else {
                    None
                }
            }
        }
    }

    pub(crate) fn resolve_ole_drop_target(&self, x: f32, y: f32, paths: &[PathBuf], mods: Modifiers, allowed: u32) -> Option<DropTarget> {
        let raw = self
            .resolve_drop_target_for_paths_with(paths, None, x, y, mods.ctrl, mods.shift, false)
            .or_else(|| {
                let pane_idx = self.ole_fallback_pane_idx(x, y)?;
                let p = self.panes.get(pane_idx)?;
                if !p.is_home_view
                    && !p.is_recycle_view
                    && !p.is_network_view
                    && !p.is_cloud_view
                    && !p.is_search_mode
                    && p.ftp.is_none()
                    && p.archive.is_none()
                    && p.active_tag_view.is_none()
                    && p.dir.is_dir()
                    && !is_drag_target_forbidden(paths, &p.dir)
                {
                    let same_vol = paths.iter().all(|s| crate::fs::transfer::same_volume(s, &p.dir));
                    Some(DropTarget::Dir {
                        pane_id: Some(pane_idx),
                        dir: p.dir.clone(),
                        label: dir_title(&p.dir),
                        is_copy: mods.ctrl || (!mods.shift && !same_vol),
                    })
                } else {
                    None
                }
            });
        Self::clamp_drop_target_to_allowed(raw, allowed)
    }
}

impl VelumApp {
    fn on_key_down(&mut self, vk: u16, mods: Modifiers, win: &Window) {
        const VK_BACK: u16 = 0x08;
        const VK_TAB: u16 = 0x09;
        const VK_RETURN: u16 = 0x0D;
        const VK_ESCAPE: u16 = 0x1B;
        const VK_SPACE: u16 = 0x20;
        const VK_PRIOR: u16 = 0x21;
        const VK_NEXT: u16 = 0x22;
        const VK_END: u16 = 0x23;
        const VK_HOME: u16 = 0x24;
        const VK_LEFT: u16 = 0x25;
        const VK_UP: u16 = 0x26;
        const VK_RIGHT: u16 = 0x27;
        const VK_DOWN: u16 = 0x28;
        const VK_DELETE: u16 = 0x2E;
        const VK_F1: u16 = 0x70;
        const VK_F2: u16 = 0x71;
        const VK_F3: u16 = 0x72;
        const VK_F5: u16 = 0x74;
        const VK_F11: u16 = 0x7A;
        const VK_F12: u16 = 0x7B;
        const VK_OEM_3: u16 = 0xC0;
        const VK_OEM_5: u16 = 0xDC;

        if self.file_drag.as_ref().is_some_and(|d| d.active) && vk == VK_ESCAPE {
            self.file_drag = None;
            self.pending_reselect = None;
            win.release_capture();
            return;
        }
        if self.batch_rename.is_some() && vk == VK_ESCAPE && self.focus != FocusField::Modal {
            self.close_batch_rename();
            return;
        }

        if self.focus == FocusField::Modal {
            if vk == VK_ESCAPE {
                match self.active_modal {
                    Some(ActiveModal::Settings { ref mut recording_hotkey, .. })
                    | Some(ActiveModal::InitialSetup { ref mut recording_hotkey, .. })
                        if *recording_hotkey =>
                    {
                        *recording_hotkey = false;
                        return;
                    }
                    Some(ActiveModal::Settings { ref mut recording_shortcut, .. })
                        if recording_shortcut.is_some() =>
                    {
                        *recording_shortcut = None;
                        return;
                    }
                    Some(ActiveModal::Settings {
                        ref mut color_picker_open,
                        ref mut picker_drag,
                        ref mut custom_hex_input,
                        ..
                    }) if *color_picker_open => {
                        *color_picker_open = false;
                        *picker_drag = 0;
                        custom_hex_input.blur();
                        return;
                    }
                    _ => {}
                }
                if let Some(ActiveModal::ExtractTo { ref mut new_folder_input, ref mut dest_input, .. }) = self.active_modal {
                    if new_folder_input.is_some() {
                        *new_folder_input = None;
                        dest_input.blur();
                        return;
                    }
                }
                self.close_active_modal(win);
                return;
            }
            match self.active_modal {
                Some(ActiveModal::CommandPalette { ref mut input, ref mut selected_idx, ref mut scroll_offset }) => {
                    let total = filter_palette(input.text.trim()).len();
                    if vk == VK_UP {
                        *selected_idx = selected_idx.saturating_sub(1);
                        if *selected_idx < *scroll_offset {
                            *scroll_offset = *selected_idx;
                        }
                        return;
                    }
                    if vk == VK_DOWN {
                        if total > 0 {
                            *selected_idx = (*selected_idx + 1).min(total - 1);
                            if *selected_idx >= *scroll_offset + 9 {
                                *scroll_offset = *selected_idx + 1 - 9;
                            }
                        }
                        return;
                    }
                    if vk == VK_PRIOR {
                        *selected_idx = selected_idx.saturating_sub(9);
                        if *selected_idx < *scroll_offset {
                            *scroll_offset = *selected_idx;
                        }
                        return;
                    }
                    if vk == VK_NEXT {
                        if total > 0 {
                            *selected_idx = (*selected_idx + 9).min(total - 1);
                            if *selected_idx >= *scroll_offset + 9 {
                                *scroll_offset = *selected_idx + 1 - 9;
                            }
                        }
                        return;
                    }
                    if vk == VK_HOME && mods.ctrl {
                        *selected_idx = 0;
                        *scroll_offset = 0;
                        return;
                    }
                    if vk == VK_END && mods.ctrl && total > 0 {
                        *selected_idx = total - 1;
                        *scroll_offset = total.saturating_sub(9);
                        return;
                    }
                    if vk == VK_RETURN {
                        let filtered = filter_palette(input.text.trim());
                        if let Some(&cmd_idx) = filtered.get(*selected_idx).or_else(|| filtered.first()) {
                            let cmd = PALETTE_COMMANDS[cmd_idx].action;
                            self.execute_palette_cmd(cmd, win);
                        }
                        return;
                    }
                    let (_, changed) = input.on_key_down(vk, mods);
                    if changed {
                        *selected_idx = 0;
                        *scroll_offset = 0;
                    }
                    return;
                }
                Some(ActiveModal::GitCommit { ref mut input, ref mut desc_input, ref mut active_field, .. }) => {
                    if vk == VK_TAB {
                        *active_field = (*active_field + 1) % 2;
                        input.focused = *active_field == 0;
                        desc_input.focused = *active_field == 1;
                        return;
                    }
                    if vk == VK_RETURN && (*active_field == 0 || mods.ctrl) {
                        self.handle_hit_action(HitAction::GitCommitSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    if vk == VK_RETURN && *active_field == 1 {
                        desc_input.insert_str("\n");
                        return;
                    }
                    if *active_field == 0 {
                        input.on_key_down(vk, mods);
                    } else {
                        desc_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::GitClone { ref mut url_input, .. }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::GitCloneSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    url_input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::NetworkConnect { ref mut unc_input, .. }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::NetworkConnectSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    unc_input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::FtpConnect { ref mut url_input }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::FtpConnectSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    url_input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::FtpAuth { ref mut user_input, ref mut pass_input, ref mut active_field, .. }) => {
                    if vk == VK_TAB {
                        *active_field = (*active_field + 1) % 2;
                        user_input.focused = *active_field == 0;
                        pass_input.focused = *active_field == 1;
                        return;
                    }
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::FtpAuthSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    if *active_field == 0 {
                        user_input.on_key_down(vk, mods);
                    } else {
                        pass_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::SmbAuth { ref mut user_input, ref mut pass_input, ref mut focus_field, .. }) => {
                    if vk == VK_TAB {
                        *focus_field = (*focus_field + 1) % 2;
                        user_input.focused = *focus_field == 0;
                        pass_input.focused = *focus_field == 1;
                        return;
                    }
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::SmbAuthSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    if *focus_field == 0 {
                        user_input.on_key_down(vk, mods);
                    } else {
                        pass_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::CompressArchive { ref mut name_input, ref mut password_input, ref mut focus_field, .. }) => {
                    if vk == VK_TAB {
                        *focus_field = (*focus_field + 1) % 2;
                        name_input.focused = *focus_field == 0;
                        password_input.focused = *focus_field == 1;
                        return;
                    }
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::CompressSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    if *focus_field == 0 {
                        name_input.on_key_down(vk, mods);
                    } else {
                        password_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::SelectPattern { ref mut input, ref mut use_regex, .. }) => {
                    if vk == VK_TAB {
                        *use_regex = !*use_regex;
                        return;
                    }
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::SelectPatternSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::GitAskpass { ref mut input, .. }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::GitAskpassSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::Permissions { ref mut target_scroll_y, max_scroll, .. })
                | Some(ActiveModal::GitBlame { ref mut target_scroll_y, max_scroll, .. }) => {
                    let step = match vk {
                        VK_UP => -48.0,
                        VK_DOWN => 48.0,
                        VK_PRIOR => -260.0,
                        VK_NEXT => 260.0,
                        _ => 0.0,
                    };
                    if step != 0.0 {
                        *target_scroll_y = (*target_scroll_y + step).clamp(0.0, max_scroll);
                        self.scroll_active_at = Some(Instant::now());
                    }
                    return;
                }
                Some(ActiveModal::GitInteractiveRebase { ref mut selected, ref entries, .. }) => {
                    if vk == VK_UP {
                        *selected = selected.saturating_sub(1);
                    } else if vk == VK_DOWN && !entries.is_empty() {
                        *selected = (*selected + 1).min(entries.len() - 1);
                    } else if vk == VK_SPACE {
                        let s = *selected;
                        self.handle_hit_action(HitAction::GitRebaseCycleAction(s), win, mods, MouseButton::Left);
                    } else if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::GitRebaseSubmit, win, mods, MouseButton::Left);
                    }
                    return;
                }
                Some(ActiveModal::Submodules { ref mut scroll_y, ref items, .. }) => {
                    let max_s = (items.len() as f32 * 44.0 - 280.0).max(0.0);
                    match vk {
                        VK_UP => *scroll_y = (*scroll_y - 44.0).clamp(0.0, max_s),
                        VK_DOWN => *scroll_y = (*scroll_y + 44.0).clamp(0.0, max_s),
                        _ => {}
                    }
                    return;
                }
                Some(ActiveModal::RecycleProperties { .. }) => {
                    if vk == VK_RETURN {
                        self.close_active_modal(win);
                    }
                    return;
                }
                Some(ActiveModal::GitCreateBranch { ref mut input, .. }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::GitCreateBranchSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    input.on_key_down(vk, mods);
                    return;
                }
                Some(ActiveModal::ExtractTo { ref mut dest_input, ref mut new_folder_input, .. }) => {
                    if let Some(ref mut nf) = *new_folder_input {
                        if vk == VK_RETURN {
                            self.handle_hit_action(HitAction::ExtractModalNewFolderCreate, win, mods, MouseButton::Left);
                            return;
                        }
                        nf.on_key_down(vk, mods);
                        return;
                    }
                    if mods.alt && vk == VK_LEFT {
                        self.handle_hit_action(HitAction::ExtractModalBack, win, mods, MouseButton::Left);
                        return;
                    }
                    if mods.alt && vk == VK_UP {
                        self.handle_hit_action(HitAction::ExtractModalUp, win, mods, MouseButton::Left);
                        return;
                    }
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::ExtractModalSubmit, win, mods, MouseButton::Left);
                        return;
                    }
                    if dest_input.focused {
                        dest_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut bang_trigger_input,
                    ref mut bang_name_input,
                    ref mut bang_url_input,
                    ref mut bang_focus,
                    ref mut focus_search,
                    ref mut kbd_focus,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ref mut max_scroll,
                    ref mut recording_hotkey,
                    ref mut recording_shortcut,
                    ref mut seg_anim_x,
                    body_view_h,
                    ..
                }) => {
                    if let Some(sc_id) = recording_shortcut.clone() {
                        if let Some(hk) = theme::record_key_event_as_hotkey(
                            vk,
                            mods.ctrl,
                            mods.alt,
                            mods.shift,
                            false,
                        ) {
                            *recording_shortcut = None;
                            self.settings.custom_shortcuts.insert(sc_id, hk.clone());
                            self.settings.save();
                            self.show_toast(format!("Shortcut updated to {hk}"));
                        }
                        return;
                    }
                    if *recording_hotkey {
                        if let Some(hk) = theme::record_key_event_as_hotkey(
                            vk,
                            mods.ctrl,
                            mods.alt,
                            mods.shift,
                            mods.win,
                        ) {
                            *recording_hotkey = false;
                            self.settings.spotlight_hotkey = hk.clone();
                            self.settings.save();
                            platform::reload_spotlight_hotkey();
                            self.show_toast(format!("Spotlight shortcut set to {hk}"));
                        }
                        return;
                    }
                    if bang_trigger_input.focused || bang_name_input.focused || bang_url_input.focused {
                        if vk == VK_TAB {
                            *bang_focus = (*bang_focus + 1) % 3;
                            bang_trigger_input.focused = *bang_focus == 0;
                            bang_name_input.focused = *bang_focus == 1;
                            bang_url_input.focused = *bang_focus == 2;
                            return;
                        }
                        if vk == VK_RETURN {
                            self.handle_hit_action(HitAction::AddCustomBang, win, mods, MouseButton::Left);
                            return;
                        }
                        if *bang_focus == 0 {
                            bang_trigger_input.on_key_down(vk, mods);
                        } else if *bang_focus == 1 {
                            bang_name_input.on_key_down(vk, mods);
                        } else {
                            bang_url_input.on_key_down(vk, mods);
                        }
                        return;
                    }
                    const VK_F: u16 = b'F' as u16;
                    if mods.ctrl && vk == VK_F {
                        *focus_search = true;
                        *kbd_focus = Some(0);
                        custom_hex_input.blur();
                        search_input.focus(true);
                        return;
                    }
                    let view_h = body_view_h.max(120.0);
                    if vk == VK_PRIOR {
                        *target_scroll_y = (*target_scroll_y - (view_h * 0.85).max(160.0)).clamp(0.0, *max_scroll);
                        return;
                    }
                    if vk == VK_NEXT {
                        *target_scroll_y = (*target_scroll_y + (view_h * 0.85).max(160.0)).clamp(0.0, *max_scroll);
                        return;
                    }
                    let n_targets = self.settings_kbd_hits.len();
                    if vk == VK_TAB && n_targets > 0 {
                        let cur = kbd_focus.unwrap_or(if *focus_search { 0 } else { n_targets - 1 });
                        let next = if mods.shift {
                            (cur + n_targets - 1) % n_targets
                        } else {
                            (cur + 1) % n_targets
                        };
                        *kbd_focus = Some(next);
                        let target = self.settings_kbd_hits.get(next).cloned();
                        if let Some(t) = target {
                            match t.action {
                                HitAction::SettingsFocusSearch => {
                                    *focus_search = true;
                                    custom_hex_input.blur();
                                    search_input.focus(false);
                                }
                                HitAction::SettingsFocusHex => {
                                    *focus_search = false;
                                    search_input.blur();
                                    custom_hex_input.focus(false);
                                }
                                _ => {
                                    *focus_search = false;
                                    search_input.blur();
                                    custom_hex_input.blur();
                                }
                            }
                            if let Some((y0, y1)) = t.scroll_range {
                                let cur_top = *target_scroll_y;
                                if y0 < cur_top {
                                    *target_scroll_y = (y0 - 12.0).max(0.0).min(*max_scroll);
                                } else if y1 > cur_top + view_h - 12.0 {
                                    *target_scroll_y = (y1 - view_h + 16.0).clamp(0.0, *max_scroll);
                                }
                            }
                        }
                        return;
                    }
                    if *focus_search && vk == VK_RETURN {
                        if let Some((first_body_idx, target)) = self
                            .settings_kbd_hits
                            .iter()
                            .enumerate()
                            .find(|(_, t)| t.scroll_range.is_some())
                            .map(|(i, t)| (i, t.clone()))
                        {
                            *kbd_focus = Some(first_body_idx);
                            *focus_search = false;
                            search_input.blur();
                            custom_hex_input.blur();
                            if let Some((y0, y1)) = target.scroll_range {
                                let cur_top = *target_scroll_y;
                                if y0 < cur_top {
                                    *target_scroll_y = (y0 - 12.0).max(0.0).min(*max_scroll);
                                } else if y1 > cur_top + view_h - 12.0 {
                                    *target_scroll_y = (y1 - view_h + 16.0).clamp(0.0, *max_scroll);
                                }
                            }
                        }
                        return;
                    }
                    if (vk == VK_UP || vk == VK_DOWN) && n_targets > 0 && !custom_hex_input.focused {
                        if *focus_search && vk == VK_UP {
                            return;
                        }
                        let cur = kbd_focus.unwrap_or(0);
                        let next = if *focus_search && vk == VK_DOWN {
                            self.settings_kbd_hits
                                .iter()
                                .position(|t| t.scroll_range.is_some())
                                .unwrap_or((cur + 1) % n_targets)
                        } else if vk == VK_UP {
                            (cur + n_targets - 1) % n_targets
                        } else {
                            (cur + 1) % n_targets
                        };
                        *kbd_focus = Some(next);
                        let target = self.settings_kbd_hits.get(next).cloned();
                        if let Some(t) = target {
                            match t.action {
                                HitAction::SettingsFocusSearch => {
                                    *focus_search = true;
                                    custom_hex_input.blur();
                                    search_input.focus(false);
                                }
                                HitAction::SettingsFocusHex => {
                                    *focus_search = false;
                                    search_input.blur();
                                    custom_hex_input.focus(false);
                                }
                                _ => {
                                    *focus_search = false;
                                    search_input.blur();
                                    custom_hex_input.blur();
                                }
                            }
                            if let Some((y0, y1)) = t.scroll_range {
                                let cur_top = *target_scroll_y;
                                if y0 < cur_top {
                                    *target_scroll_y = (y0 - 12.0).max(0.0).min(*max_scroll);
                                } else if y1 > cur_top + view_h - 12.0 {
                                    *target_scroll_y = (y1 - view_h + 16.0).clamp(0.0, *max_scroll);
                                }
                            }
                        }
                        return;
                    }
                    if (vk == VK_LEFT || vk == VK_RIGHT) && !*focus_search && !custom_hex_input.focused {
                        if let Some(idx) = *kbd_focus {
                            if let Some(t) = self.settings_kbd_hits.get(idx).cloned() {
                                let act = if vk == VK_LEFT { t.left_action } else { t.right_action };
                                if let Some(a) = act {
                                    self.handle_hit_action(a, win, mods, MouseButton::Left);
                                    return;
                                }
                            }
                        }
                    }
                    if (vk == VK_RETURN || (vk == VK_SPACE && !*focus_search && !custom_hex_input.focused))
                        && kbd_focus.is_some()
                    {
                        if let Some(idx) = *kbd_focus {
                            if let Some(t) = self.settings_kbd_hits.get(idx).cloned() {
                                if !t.is_text_input {
                                    self.handle_hit_action(t.action, win, mods, MouseButton::Left);
                                    return;
                                }
                            }
                        }
                    }
                    if *focus_search {
                        let prev = search_input.text.clone();
                        search_input.on_key_down(vk, mods);
                        if search_input.text != prev {
                            *scroll_y = 0.0;
                            *target_scroll_y = 0.0;
                            *kbd_focus = Some(0);
                            *seg_anim_x = [None; 8];
                        }
                        return;
                    }
                    if vk == VK_RETURN && custom_hex_input.focused {
                        self.handle_hit_action(HitAction::SettingsApplyCustomHex, win, mods, MouseButton::Left);
                        return;
                    }
                    if custom_hex_input.focused {
                        custom_hex_input.on_key_down(vk, mods);
                    }
                    return;
                }
                Some(ActiveModal::Confirm { .. }) => {
                    if vk == VK_RETURN {
                        self.handle_hit_action(HitAction::ConfirmSubmit, win, mods, MouseButton::Left);
                    }
                    return;
                }
                Some(ActiveModal::TransferConflict { .. }) => {
                    match vk {
                        0x52 => self.handle_hit_action(HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::Replace), win, mods, MouseButton::Left),
                        0x53 => self.handle_hit_action(HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::Skip), win, mods, MouseButton::Left),
                        0x4B => self.handle_hit_action(HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::KeepBoth), win, mods, MouseButton::Left),
                        0x41 => self.handle_hit_action(HitAction::TransferConflictToggleApplyAll, win, mods, MouseButton::Left),
                        VK_RETURN => self.handle_hit_action(HitAction::TransferConflictDecision(crate::fs::transfer::ConflictChoice::KeepBoth), win, mods, MouseButton::Left),
                        _ => {}
                    }
                    return;
                }
                Some(ActiveModal::GitConflict {
                    ref mut target_scroll_y,
                    max_scroll,
                    ..
                }) => {
                    match vk {
                        VK_UP => {
                            *target_scroll_y = (*target_scroll_y - 48.0).clamp(0.0, max_scroll);
                            self.scroll_active_at = Some(Instant::now());
                        }
                        VK_DOWN => {
                            *target_scroll_y = (*target_scroll_y + 48.0).clamp(0.0, max_scroll);
                            self.scroll_active_at = Some(Instant::now());
                        }
                        VK_PRIOR => {
                            *target_scroll_y = (*target_scroll_y - 260.0).clamp(0.0, max_scroll);
                            self.scroll_active_at = Some(Instant::now());
                        }
                        VK_NEXT => {
                            *target_scroll_y = (*target_scroll_y + 260.0).clamp(0.0, max_scroll);
                            self.scroll_active_at = Some(Instant::now());
                        }
                        _ => {}
                    }
                    return;
                }
                Some(ActiveModal::InitialSetup {
                    ref mut step,
                    ref mut spotlight_hotkey,
                    ref mut recording_hotkey,
                    ..
                }) => {
                    if *recording_hotkey {
                        if let Some(hk) = theme::record_key_event_as_hotkey(
                            vk,
                            mods.ctrl,
                            mods.alt,
                            mods.shift,
                            mods.win,
                        ) {
                            *spotlight_hotkey = hk;
                            *recording_hotkey = false;
                        }
                        return;
                    }
                    if step_initial_setup_by_key(step, vk, VK_RETURN, VK_LEFT, VK_RIGHT) {
                        self.handle_hit_action(HitAction::InitialSetupDecision(true), win, mods, MouseButton::Left);
                    }
                    return;
                }
                None => {}
            }
        }

        if self.focus == FocusField::InlineRename {
            if vk == VK_RETURN {
                self.commit_inline_rename();
                return;
            }
            if vk == VK_ESCAPE {
                self.inline_rename = None;
                self.focus = FocusField::Pane(self.active_pane_idx);
                return;
            }
            if let Some(ref mut ir) = self.inline_rename {
                ir.input.on_key_down(vk, mods);
            }
            return;
        }

        if self.focus == FocusField::BatchRename {
            if vk == VK_RETURN {
                self.handle_hit_action(HitAction::BatchRenameApply, win, mods, MouseButton::Left);
                return;
            }
            if vk == VK_ESCAPE {
                self.handle_hit_action(HitAction::BatchRenameCancel, win, mods, MouseButton::Left);
                return;
            }
            if let Some(ref mut br) = self.batch_rename {
                if !br.pattern_mode && vk == VK_TAB {
                    br.active_field = 1 - br.active_field.min(1);
                    br.find_input.focused = br.active_field == 0;
                    br.replace_input.focused = br.active_field == 1;
                    return;
                }
                let inp = if br.pattern_mode {
                    &mut br.pattern_input
                } else if br.active_field == 0 {
                    &mut br.find_input
                } else {
                    &mut br.replace_input
                };
                if inp.on_key_down(vk, mods).1 {
                    self.batch_rename_dirty = true;
                }
            }
            return;
        }

        if self.focus == FocusField::PathInput {
            if vk == VK_ESCAPE {
                if matches!(self.active_menu, Some(ActiveMenu::AddressAutocomplete { .. })) {
                    self.active_menu = None;
                    return;
                }
                self.path_input.blur();
                self.focus = FocusField::Pane(self.active_pane_idx);
                return;
            }
            if vk == VK_UP || vk == VK_DOWN {
                if let Some(ActiveMenu::AddressAutocomplete { ref suggestions, ref mut selected, .. }) = self.active_menu {
                    if !suggestions.is_empty() {
                        if vk == VK_UP {
                            *selected = selected.saturating_sub(1);
                        } else {
                            *selected = (*selected + 1).min(suggestions.len() - 1);
                        }
                        let chosen = suggestions[*selected].1.to_string_lossy().into_owned();
                        self.path_input.set_text(&chosen, false);
                        return;
                    }
                }
            }
            if vk == VK_TAB {
                if let Some(ActiveMenu::AddressAutocomplete { ref suggestions, selected, .. }) = self.active_menu {
                    if let Some((_, p)) = suggestions.get(selected).or_else(|| suggestions.first()) {
                        let chosen = p.to_string_lossy().into_owned();
                        self.path_input.set_text(&chosen, false);
                        self.update_address_autocomplete();
                        return;
                    }
                }
            }
            if vk == VK_RETURN {
                self.active_menu = None;
                let raw = self.path_input.text.clone();
                self.path_input.blur();
                self.focus = FocusField::Pane(self.active_pane_idx);
                self.navigate_address_string(raw);
                return;
            }
            let (_, changed) = self.path_input.on_key_down(vk, mods);
            if changed {
                self.update_address_autocomplete();
            }
            return;
        }

        let active_diff_search_focused = self.panes[self.active_pane_idx].git_tree.diff_search.open
            && self.panes[self.active_pane_idx].git_tree.diff_search.input.focused
            || (self.preview_open && self.preview.diff_search.open && self.preview.diff_search.input.focused);
        if active_diff_search_focused {
            if vk == VK_ESCAPE {
                self.handle_hit_action(HitAction::DiffSearchClose, win, mods, MouseButton::Left);
                return;
            }
            if vk == VK_RETURN {
                let act = if mods.shift { HitAction::DiffSearchPrev } else { HitAction::DiffSearchNext };
                self.handle_hit_action(act, win, mods, MouseButton::Left);
                return;
            }
            let ds = if self.panes[self.active_pane_idx].git_tree.diff_search.open
                && self.panes[self.active_pane_idx].git_tree.diff_search.input.focused
            {
                &mut self.panes[self.active_pane_idx].git_tree.diff_search
            } else {
                &mut self.preview.diff_search
            };
            let (_, changed) = ds.input.on_key_down(vk, mods);
            if changed {
                ds.active_match = 0;
            }
            return;
        }

        if self.focus == FocusField::SearchInput {
            if vk == VK_ESCAPE {
                self.search_input.set_text("", false);
                self.search_input.blur();
                self.focus = FocusField::Pane(self.active_pane_idx);
                self.apply_filter_and_sort(self.active_pane_idx);
                return;
            }
            if vk == VK_RETURN {
                self.search_input.blur();
                self.focus = FocusField::Pane(self.active_pane_idx);
                if !self.panes[self.active_pane_idx].visible_entries.is_empty() {
                    self.select_index(self.active_pane_idx, 0, Modifiers::default());
                }
                return;
            }
            let (handled, changed) = self.search_input.on_key_down(vk, mods);
            if changed {
                self.apply_filter_and_sort(self.active_pane_idx);
            }
            if handled {
                return;
            }
        }

        if !self.settings.custom_shortcuts.is_empty() && (mods.ctrl || mods.alt || (vk >= 0x70 && vk <= 0x87)) {
            if let Some(recorded) = theme::record_key_event_as_hotkey(vk, mods.ctrl, mods.alt, mods.shift, false) {
                for entry in PALETTE_COMMANDS {
                    if let Some(custom) = self.settings.custom_shortcuts.get(entry.action.label()) {
                        if !custom.trim().is_empty() && custom.eq_ignore_ascii_case(&recorded) {
                            return self.execute_palette_cmd(entry.action, win);
                        }
                    }
                }
            }
        }

        if mods.ctrl {
            const VK_OEM_COMMA: u16 = 0xBC;
            const VK_K: u16 = b'K' as u16;
            const VK_P: u16 = b'P' as u16;
            const VK_R: u16 = b'R' as u16;
            const VK_E: u16 = b'E' as u16;
            const VK_F: u16 = b'F' as u16;
            const VK_L: u16 = b'L' as u16;
            const VK_N: u16 = b'N' as u16;
            const VK_S: u16 = b'S' as u16;
            const VK_T: u16 = b'T' as u16;
            const VK_W: u16 = b'W' as u16;
            const VK_B: u16 = b'B' as u16;
            const VK_H: u16 = b'H' as u16;
            const VK_M: u16 = b'M' as u16;
            const VK_Y: u16 = b'Y' as u16;
            const VK_1: u16 = b'1' as u16;
            const VK_2: u16 = b'2' as u16;
            const VK_3: u16 = b'3' as u16;
            const VK_4: u16 = b'4' as u16;
            const VK_A: u16 = b'A' as u16;
            const VK_C: u16 = b'C' as u16;
            const VK_X: u16 = b'X' as u16;
            const VK_V: u16 = b'V' as u16;
            const VK_Z: u16 = b'Z' as u16;
            const VK_D: u16 = b'D' as u16;
            match vk {
                VK_OEM_COMMA if mods.shift => return self.execute_palette_cmd(PaletteCmd::OpenSettingsFile, win),
                VK_OEM_COMMA => return self.open_settings_modal(),
                VK_UP if mods.alt => return self.set_compact_overlay(win, true),
                VK_DOWN if mods.alt => return self.set_compact_overlay(win, false),
                VK_C if mods.alt => return self.execute_palette_cmd(PaletteCmd::CopyPathQuoted, win),
                VK_E if mods.shift => return self.smart_extract_selected(),
                VK_R => return self.refresh_active_pane(),
                VK_K => return self.open_command_palette(),
                VK_P if mods.shift => return self.open_command_palette(),
                VK_F => {
                    let ap = self.active_pane();
                    if (ap.git_mode && (ap.git_tree_open || ap.git_changes_only))
                        || (self.preview_open && self.preview.show_git_diff && self.preview.git_diff.is_some())
                    {
                        return self.handle_hit_action(HitAction::DiffSearchOpen, win, mods, MouseButton::Left);
                    }
                    self.focus = FocusField::SearchInput;
                    self.search_input.focus(true);
                    return;
                }
                VK_L => return self.execute_palette_cmd(PaletteCmd::EditPath, win),
                VK_N if mods.shift => return self.create_new_item(true, "New folder", "", ""),
                VK_N => return self.handle_hit_action(HitAction::NewWindow, win, mods, MouseButton::Left),
                VK_S if mods.shift => return self.handle_hit_action(HitAction::SelectPatternOpen, win, mods, MouseButton::Left),
                VK_Y => return self.redo_last(),
                VK_Z if mods.shift => return self.redo_last(),
                VK_M if mods.shift => return self.toggle_mica_theme(win),
                VK_T => return self.handle_hit_action(HitAction::TabNew, win, mods, MouseButton::Left),
                VK_W if mods.shift && self.dual_pane => {
                    return self.close_split_pane(self.active_pane_idx, win);
                }
                VK_W => {
                    let id = self.active_tab_id;
                    return self.handle_hit_action(HitAction::TabClose(id), win, mods, MouseButton::Left);
                }
                VK_B => return self.handle_hit_action(HitAction::SidebarToggle, win, mods, MouseButton::Left),
                VK_OEM_5 => return self.handle_hit_action(HitAction::ToolbarDualPane, win, mods, MouseButton::Left),
                VK_OEM_3 => {
                    let d = self.active_pane().dir.clone();
                    self.open_terminal_in(&d);
                    return;
                }
                VK_H => {
                    self.show_hidden = !self.show_hidden;
                    self.settings.show_hidden = self.show_hidden;
                    self.settings.save();
                    self.refresh_active_pane();
                    return;
                }
                VK_1 => return self.set_view_mode(ViewMode::List),
                VK_2 => return self.set_view_mode(ViewMode::Details),
                VK_3 => return self.set_view_mode(ViewMode::MediumIcons),
                VK_4 => return self.set_view_mode(ViewMode::Columns),
                VK_A => {
                    if self.select_all_active_diff() {
                        return;
                    }
                    let idx = self.active_pane_idx;
                    let pane = &mut self.panes[idx];
                    pane.selected = pane.visible_entries.iter().map(|e| e.path.clone()).collect();
                    if let Some(first) = pane.visible_entries.first() {
                        pane.primary_selected = Some(first.path.clone());
                    }
                    return;
                }
                VK_C if mods.shift => {
                    return self.execute_palette_cmd(PaletteCmd::CopyPath, win);
                }
                VK_C => {
                    if let Some(text) = self.extract_selected_diff_text() {
                        platform::set_clipboard_text(&text);
                        self.show_toast("Copied to clipboard");
                        return;
                    }
                    return self.copy_selected_to_clipboard(false);
                }
                VK_X => return self.copy_selected_to_clipboard(true),
                VK_V => return self.paste_from_clipboard(),
                VK_D => return self.duplicate_selected(),
                VK_Z => return self.undo_last(),
                VK_TAB => {
                    if self.tabs.len() > 1 {
                        let cur = self.tabs.iter().position(|t| t.id == self.active_tab_id).unwrap_or(0);
                        let next = self.tabs[(cur + 1) % self.tabs.len()].id;
                        return self.handle_hit_action(HitAction::TabActivate(next), win, mods, MouseButton::Left);
                    }
                }
                _ => {}
            }
        }

        if mods.alt {
            const VK_D: u16 = b'D' as u16;
            const VK_V: u16 = b'V' as u16;
            const VK_H: u16 = b'H' as u16;
            match vk {
                VK_V if mods.shift => return self.open_split_pane(win, true),
                VK_H if mods.shift => return self.open_split_pane(win, false),
                VK_UP => return self.execute_palette_cmd(PaletteCmd::GoParentFolder, win),
                VK_LEFT => return self.navigate_back(),
                VK_RIGHT => return self.navigate_forward(),
                VK_RETURN => {
                    let paths = self.selected_paths();
                    if paths.len() > 1 {
                        let _ = ops::open_multi_properties(self.hwnd, &paths);
                    } else if let Some(p) = self.active_pane().primary_selected.clone() {
                        ops::open_properties(&p);
                    }
                    return;
                }
                VK_D => return self.execute_palette_cmd(PaletteCmd::EditPath, win),
                _ => {}
            }
        }

        match vk {
            VK_ESCAPE => {
                if self.active_menu.is_some() {
                    self.active_menu = None;
                } else if self.diff_sel.anchor.is_some() {
                    self.diff_sel = DiffSelectionState::default();
                } else if !self.active_pane().selected.is_empty() {
                    let pane = self.active_pane_mut();
                    pane.selected.clear();
                    pane.selected_bytes = 0;
                    pane.primary_selected = None;
                } else {
                    self.toasts.pop();
                }
            }
            VK_SPACE => {
                self.preview_open = !self.preview_open;
                self.relayout(win);
                self.trigger_preview_for_selection();
            }
            VK_F1 => ops::open_url("https://github.com/unt1tler/Velum"),
            VK_F2 => self.begin_rename(),
            VK_F3 => {
                self.focus = FocusField::SearchInput;
                self.search_input.focus(true);
            }
            VK_F5 => self.refresh_active_pane(),
            VK_F11 => self.toggle_fullscreen(win),
            VK_F12 => self.set_compact_overlay(win, !self.is_compact_overlay),
            VK_DELETE => self.delete_selected(mods.shift),
            VK_RETURN => self.open_selected(),
            VK_BACK => self.navigate_back(),
            VK_TAB => {
                if self.dual_pane {
                    let next = 1 - self.active_pane_idx;
                    self.set_active_pane(next);
                    self.focus = FocusField::Pane(next);
                }
            }
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                self.navigate_selection(vk, mods);
            }
            _ => {}
        }
    }

    fn navigate_selection(&mut self, vk: u16, mods: Modifiers) {
        const VK_PRIOR: u16 = 0x21;
        const VK_NEXT: u16 = 0x22;
        const VK_END: u16 = 0x23;
        const VK_HOME: u16 = 0x24;
        const VK_LEFT: u16 = 0x25;
        const VK_UP: u16 = 0x26;
        const VK_RIGHT: u16 = 0x27;
        const VK_DOWN: u16 = 0x28;

        let idx = self.active_pane_idx;
        let len = self.panes[idx].visible_entries.len();
        if len == 0 {
            return;
        }
        let vm = self.panes[idx].view_mode;
        let is_grid = matches!(
            vm,
            ViewMode::ExtraLargeIcons
                | ViewMode::LargeIcons
                | ViewMode::MediumIcons
                | ViewMode::SmallIcons
                | ViewMode::Tiles
        );
        let cols = if is_grid { self.grid_col_count_for(idx) } else { 1 };
        let pane_h = if idx == 0 {
            self.layout.pane_primary.h
        } else {
            self.layout.pane_secondary.map(|r| r.h).unwrap_or(self.layout.pane_primary.h)
        };
        let row_h = match vm {
            ViewMode::Content => 54.0,
            ViewMode::Columns => theme::MILLER_ROW_HEIGHT,
            ViewMode::List | ViewMode::Details => self.settings.row_density.list_row_height(),
            _ => 96.0,
        };
        let page_step = ((pane_h / row_h).floor().max(1.0) as usize * cols).max(cols);
        let cur = self.panes[idx]
            .primary_selected
            .as_ref()
            .and_then(|p| self.panes[idx].visible_entries.iter().position(|e| &e.path == p));

        let vis_indices: Vec<usize> = if self.panes[idx].group_by == GroupBy::Date
            && !self.panes[idx].is_search_mode
            && !self.panes[idx].collapsed_groups.is_empty()
        {
            let mut v = Vec::with_capacity(len);
            for &(g, start, end) in &self.panes[idx].date_groups {
                if !self.panes[idx].collapsed_groups.contains(&g) {
                    v.extend(start..end.min(len));
                }
            }
            v
        } else {
            (0..len).collect()
        };
        if vis_indices.is_empty() {
            return;
        }
        let vlen = vis_indices.len();
        let vcur = cur.and_then(|c| vis_indices.iter().position(|&i| i == c));

        let next_pos = match vk {
            VK_UP => vcur.map(|i| i.saturating_sub(cols)).unwrap_or(0),
            VK_DOWN => vcur.map(|i| (i + cols).min(vlen - 1)).unwrap_or(0),
            VK_HOME => 0,
            VK_END => vlen - 1,
            VK_PRIOR => vcur.map(|i| i.saturating_sub(page_step)).unwrap_or(0),
            VK_NEXT => vcur.map(|i| (i + page_step).min(vlen - 1)).unwrap_or(0),
            VK_LEFT => {
                if vm == ViewMode::Columns {
                    if let Some(parent) = self.panes[idx].dir.parent().map(|p| p.to_path_buf()) {
                        self.navigate_to(idx, parent, true);
                    }
                    return;
                }
                vcur.map(|i| i.saturating_sub(1)).unwrap_or(0)
            }
            VK_RIGHT => {
                if vm == ViewMode::Columns {
                    if let Some(p) = self.panes[idx].primary_selected.clone() {
                        if p.is_dir() {
                            self.navigate_to(idx, p, true);
                        }
                    }
                    return;
                }
                vcur.map(|i| (i + 1).min(vlen - 1)).unwrap_or(0)
            }
            _ => return,
        };
        let next = vis_indices[next_pos];
        self.select_index(idx, next, mods);
    }

    fn on_char(&mut self, ch: char, mods: Modifiers, _win: &Window) {
        if mods.ctrl || mods.alt || ch.is_control() {
            return;
        }
        match self.focus {
            FocusField::Modal => match self.active_modal {
                Some(ActiveModal::CommandPalette { ref mut input, ref mut selected_idx, ref mut scroll_offset }) => {
                    if input.on_char(ch, mods) {
                        *selected_idx = 0;
                        *scroll_offset = 0;
                    }
                }
                Some(ActiveModal::GitCommit { ref mut input, ref mut desc_input, active_field, .. }) => {
                    if active_field == 0 {
                        input.on_char(ch, mods);
                    } else {
                        desc_input.on_char(ch, mods);
                    }
                }
                Some(ActiveModal::GitClone { ref mut url_input, .. }) => {
                    url_input.on_char(ch, mods);
                }
                Some(ActiveModal::NetworkConnect { ref mut unc_input, .. }) => {
                    unc_input.on_char(ch, mods);
                }
                Some(ActiveModal::FtpConnect { ref mut url_input }) => {
                    url_input.on_char(ch, mods);
                }
                Some(ActiveModal::FtpAuth { ref mut user_input, ref mut pass_input, active_field, .. }) => {
                    if active_field == 0 {
                        user_input.on_char(ch, mods);
                    } else {
                        pass_input.on_char(ch, mods);
                    }
                }
                Some(ActiveModal::SmbAuth { ref mut user_input, ref mut pass_input, focus_field, .. }) => {
                    if focus_field == 0 {
                        user_input.on_char(ch, mods);
                    } else {
                        pass_input.on_char(ch, mods);
                    }
                }
                Some(ActiveModal::CompressArchive { ref mut name_input, ref mut password_input, focus_field, .. }) => {
                    if focus_field == 0 {
                        name_input.on_char(ch, mods);
                    } else {
                        password_input.on_char(ch, mods);
                    }
                }
                Some(ActiveModal::SelectPattern { ref mut input, .. })
                | Some(ActiveModal::GitAskpass { ref mut input, .. }) => {
                    input.on_char(ch, mods);
                }
                Some(ActiveModal::GitCreateBranch { ref mut input, .. }) => {
                    input.on_char(ch, mods);
                }
                Some(ActiveModal::ExtractTo { ref mut dest_input, ref mut new_folder_input, .. }) => {
                    if let Some(ref mut nf) = *new_folder_input {
                        nf.on_char(ch, mods);
                    } else if dest_input.focused {
                        dest_input.on_char(ch, mods);
                    }
                }
                Some(ActiveModal::Settings {
                    ref mut search_input,
                    ref mut custom_hex_input,
                    ref mut bang_trigger_input,
                    ref mut bang_name_input,
                    ref mut bang_url_input,
                    bang_focus,
                    focus_search,
                    ref mut hex_error,
                    ref mut kbd_focus,
                    ref mut scroll_y,
                    ref mut target_scroll_y,
                    ref mut seg_anim_x,
                    recording_hotkey,
                    ref recording_shortcut,
                    ..
                }) => {
                    if !recording_hotkey && recording_shortcut.is_none() {
                        if bang_trigger_input.focused || bang_name_input.focused || bang_url_input.focused {
                            match bang_focus {
                                0 => { bang_trigger_input.on_char(ch, mods); }
                                1 => { bang_name_input.on_char(ch, mods); }
                                _ => { bang_url_input.on_char(ch, mods); }
                            }
                        } else if focus_search {
                            let prev = search_input.text.clone();
                            search_input.on_char(ch, mods);
                            if search_input.text != prev {
                                *scroll_y = 0.0;
                                *target_scroll_y = 0.0;
                                *kbd_focus = Some(0);
                                *seg_anim_x = [None; 8];
                            }
                        } else if custom_hex_input.focused {
                            let prev = custom_hex_input.text.clone();
                            custom_hex_input.on_char(ch, mods);
                            if custom_hex_input.text != prev {
                                *hex_error = None;
                            }
                        }
                    }
                }
                Some(ActiveModal::Confirm { .. })
                | Some(ActiveModal::TransferConflict { .. })
                | Some(ActiveModal::GitConflict { .. })
                | Some(ActiveModal::InitialSetup { .. })
                | Some(ActiveModal::Permissions { .. })
                | Some(ActiveModal::RecycleProperties { .. })
                | Some(ActiveModal::GitInteractiveRebase { .. })
                | Some(ActiveModal::GitBlame { .. })
                | Some(ActiveModal::Submodules { .. })
                | None => {}
            },
            FocusField::InlineRename => {
                if let Some(ref mut ir) = self.inline_rename {
                    ir.input.on_char(ch, mods);
                }
            }
            FocusField::BatchRename => {
                if let Some(ref mut br) = self.batch_rename {
                    let inp = if br.pattern_mode {
                        &mut br.pattern_input
                    } else if br.active_field == 0 {
                        &mut br.find_input
                    } else {
                        &mut br.replace_input
                    };
                    if inp.on_char(ch, mods) {
                        self.batch_rename_dirty = true;
                    }
                }
            }
            FocusField::PathInput => {
                if self.path_input.text.is_empty() && ch == '>' {
                    self.active_menu = None;
                    self.path_input.blur();
                    self.open_command_palette_with("");
                    return;
                }
                if self.path_input.on_char(ch, mods) {
                    self.update_address_autocomplete();
                }
            }
            FocusField::SearchInput => {
                if self.search_input.on_char(ch, mods) {
                    self.apply_filter_and_sort(self.active_pane_idx);
                }
            }
            FocusField::Pane(pane_idx) => {
                if self.panes[pane_idx].git_tree.diff_search.open
                    && self.panes[pane_idx].git_tree.diff_search.input.focused
                {
                    if self.panes[pane_idx].git_tree.diff_search.input.on_char(ch, mods) {
                        self.panes[pane_idx].git_tree.diff_search.active_match = 0;
                    }
                    return;
                }
                if self.preview_open && self.preview.diff_search.open && self.preview.diff_search.input.focused {
                    if self.preview.diff_search.input.on_char(ch, mods) {
                        self.preview.diff_search.active_match = 0;
                    }
                    return;
                }
                if ch == '/' {
                    self.focus = FocusField::SearchInput;
                    self.search_input.focus(true);
                    return;
                }
                if ch == ' ' && self.typeahead_at.elapsed() > Duration::from_millis(750) {
                    return;
                }
                if self.typeahead_at.elapsed() > Duration::from_millis(750) {
                    self.typeahead_buf.clear();
                }
                self.typeahead_at = Instant::now();
                self.typeahead_buf.push(ch.to_ascii_lowercase());
                let needle = self.typeahead_buf.clone();
                if self.panes[pane_idx].view_mode == ViewMode::Columns && !self.panes[pane_idx].miller_cols.is_empty() {
                    let col_idx = self.panes[pane_idx]
                        .miller_active_col
                        .min(self.panes[pane_idx].miller_cols.len() - 1);
                    let entries = &self.panes[pane_idx].miller_cols[col_idx].entries;
                    if !entries.is_empty() {
                        let start = if needle.chars().count() == 1 {
                            self.panes[pane_idx].miller_cols[col_idx]
                                .selected
                                .map(|i| (i + 1) % entries.len())
                                .unwrap_or(0)
                        } else {
                            self.panes[pane_idx].miller_cols[col_idx].selected.unwrap_or(0)
                        };
                        if let Some(off) = (0..entries.len()).find(|&o| {
                            entries[(start + o) % entries.len()]
                                .name
                                .to_ascii_lowercase()
                                .starts_with(&needle)
                        }) {
                            let hit_row = (start + off) % entries.len();
                            let entry = entries[hit_row].clone();
                            self.panes[pane_idx].miller_cols[col_idx].selected = Some(hit_row);
                            self.panes[pane_idx].selected.clear();
                            self.panes[pane_idx].selected.insert(entry.path.clone());
                            self.panes[pane_idx].primary_selected = Some(entry.path);
                        }
                    }
                    return;
                }
                let entries = &self.panes[pane_idx].visible_entries;
                if !entries.is_empty() {
                    let cur_idx = self.panes[pane_idx]
                        .primary_selected
                        .as_ref()
                        .and_then(|p| entries.iter().position(|e| &e.path == p));
                    let start = if needle.chars().count() == 1 {
                        cur_idx.map(|i| (i + 1) % entries.len()).unwrap_or(0)
                    } else {
                        cur_idx.unwrap_or(0)
                    };
                    if let Some(off) = (0..entries.len()).find(|&o| {
                        entries[(start + o) % entries.len()]
                            .name
                            .to_ascii_lowercase()
                            .starts_with(&needle)
                    }) {
                        self.select_index(pane_idx, (start + off) % entries.len(), Modifiers::default());
                    }
                }
            }
        }
    }
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn weekday_sun0(epoch_days: i64) -> i64 {
    (epoch_days + 4).rem_euclid(7)
}

pub fn current_local_ymd() -> (i32, u32, u32) {
    let (y, m, d, _, _, _) = crate::fs::format_local_date_parts(0);
    (y as i32, m as u32, d as u32)
}

pub fn date_group_from_ymd(item_ymd: (i32, u32, u32), now_ymd: (i32, u32, u32)) -> DateGroup {
    let item_days = days_from_civil(item_ymd.0, item_ymd.1, item_ymd.2);
    let now_days = days_from_civil(now_ymd.0, now_ymd.1, now_ymd.2);
    let diff = now_days - item_days;
    if diff <= 0 {
        return DateGroup::Today;
    }
    if diff == 1 {
        return DateGroup::Yesterday;
    }
    let days_into_week = weekday_sun0(now_days);
    if diff <= days_into_week {
        return DateGroup::EarlierThisWeek;
    }
    if diff <= days_into_week + 7 {
        return DateGroup::LastWeek;
    }
    if item_ymd.0 == now_ymd.0 && item_ymd.1 == now_ymd.1 {
        return DateGroup::EarlierThisMonth;
    }
    let (prev_y, prev_m) = if now_ymd.1 == 1 {
        (now_ymd.0 - 1, 12)
    } else {
        (now_ymd.0, now_ymd.1 - 1)
    };
    if item_ymd.0 == prev_y && item_ymd.1 == prev_m {
        return DateGroup::LastMonth;
    }
    if item_ymd.0 == now_ymd.0 {
        return DateGroup::EarlierThisYear;
    }
    DateGroup::LongTimeAgo
}

pub fn entry_date_group(unix_secs: u64, now_ymd: (i32, u32, u32)) -> DateGroup {
    if unix_secs == 0 {
        return DateGroup::LongTimeAgo;
    }
    let (y, m, d, _, _, _) = crate::fs::format_local_date_parts(unix_secs);
    date_group_from_ymd((y as i32, m as u32, d as u32), now_ymd)
}

pub fn compute_date_groups(entries: &[FileEntry]) -> Vec<(DateGroup, usize, usize)> {
    let mut out = Vec::with_capacity(8);
    if entries.is_empty() {
        return out;
    }
    let now_ymd = current_local_ymd();
    let mut start = 0usize;
    let mut cur = entry_date_group(entries[0].modified_unix, now_ymd);
    for (i, e) in entries.iter().enumerate().skip(1) {
        let g = entry_date_group(e.modified_unix, now_ymd);
        if g != cur {
            out.push((cur, start, i));
            cur = g;
            start = i;
        }
    }
    out.push((cur, start, entries.len()));
    out
}

pub fn sort_entries(entries: &mut [FileEntry], sort_by: SortBy, asc: bool) {
    sort_entries_with_group(entries, sort_by, asc, GroupBy::None);
}

fn cmp_ascii_ci(a: &str, b: &str) -> std::cmp::Ordering {
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_natural_ci(a: &str, b: &str) -> std::cmp::Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut i = 0usize;
    let mut j = 0usize;
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let mut ni = i;
            while ni < ab.len() && ab[ni] == b'0' {
                ni += 1;
            }
            let mut nj = j;
            while nj < bb.len() && bb[nj] == b'0' {
                nj += 1;
            }
            let mut ei = ni;
            while ei < ab.len() && ab[ei].is_ascii_digit() {
                ei += 1;
            }
            let mut ej = nj;
            while ej < bb.len() && bb[ej].is_ascii_digit() {
                ej += 1;
            }
            let len_cmp = (ei - ni).cmp(&(ej - nj));
            if len_cmp != std::cmp::Ordering::Equal {
                return len_cmp;
            }
            for k in 0..(ei - ni) {
                let d_cmp = ab[ni + k].cmp(&bb[nj + k]);
                if d_cmp != std::cmp::Ordering::Equal {
                    return d_cmp;
                }
            }
            let zero_cmp = (ni - i).cmp(&(nj - j));
            if zero_cmp != std::cmp::Ordering::Equal {
                return zero_cmp;
            }
            i = ei;
            j = ej;
        } else {
            let c_cmp = ab[i].to_ascii_lowercase().cmp(&bb[j].to_ascii_lowercase());
            if c_cmp != std::cmp::Ordering::Equal {
                return c_cmp;
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len())
}

pub fn sort_entries_with_group(
    entries: &mut [FileEntry],
    sort_by: SortBy,
    asc: bool,
    group_by: GroupBy,
) {
    let empty_sizes = HashMap::new();
    sort_entries_configured(entries, sort_by, asc, group_by, true, false, &empty_sizes);
}

pub fn sort_entries_configured(
    entries: &mut [FileEntry],
    sort_by: SortBy,
    asc: bool,
    group_by: GroupBy,
    folders_first: bool,
    natural_sort: bool,
    folder_sizes: &HashMap<PathBuf, (u64, bool)>,
) {
    let cmp_name = |a: &str, b: &str| {
        if natural_sort {
            cmp_natural_ci(a, b)
        } else {
            cmp_ascii_ci(a, b)
        }
    };
    let effective_size = |e: &FileEntry| -> u64 {
        if e.is_dir {
            folder_sizes.get(&e.path).map(|&(b, _)| b).unwrap_or(0)
        } else {
            e.size
        }
    };

    if group_by == GroupBy::Date {
        let now_ymd = current_local_ymd();
        let mut keyed: Vec<(DateGroup, usize)> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (entry_date_group(e.modified_unix, now_ymd), i))
            .collect();
        keyed.sort_by(|&(ga, ia), &(gb, ib)| {
            let g_ord = if asc { gb.cmp(&ga) } else { ga.cmp(&gb) };
            if g_ord != std::cmp::Ordering::Equal {
                return g_ord;
            }
            let a = &entries[ia];
            let b = &entries[ib];
            if folders_first && a.is_dir != b.is_dir {
                return if a.is_dir {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            let ord = match sort_by {
                SortBy::Name => cmp_name(&a.name, &b.name),
                SortBy::Modified => a.modified_unix.cmp(&b.modified_unix),
                SortBy::Type => cmp_ascii_ci(&a.ext, &b.ext).then_with(|| cmp_name(&a.name, &b.name)),
                SortBy::Size => effective_size(a).cmp(&effective_size(b)).then_with(|| cmp_name(&a.name, &b.name)),
            };
            if asc { ord } else { ord.reverse() }
        });
        let mut target = vec![0usize; keyed.len()];
        for (new_idx, &(_, old_idx)) in keyed.iter().enumerate() {
            target[old_idx] = new_idx;
        }
        for i in 0..target.len() {
            while target[i] != i {
                let dst = target[i];
                entries.swap(i, dst);
                target.swap(i, dst);
            }
        }
        return;
    }
    entries.sort_by(|a, b| {
        if folders_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        let ord = match sort_by {
            SortBy::Name => cmp_name(&a.name, &b.name),
            SortBy::Modified => a.modified_unix.cmp(&b.modified_unix),
            SortBy::Type => cmp_ascii_ci(&a.ext, &b.ext).then_with(|| cmp_name(&a.name, &b.name)),
            SortBy::Size => effective_size(a).cmp(&effective_size(b)).then_with(|| cmp_name(&a.name, &b.name)),
        };
        if asc { ord } else { ord.reverse() }
    });
}

fn build_changed_git_entry(
    root: &Path,
    full_path: &Path,
    state: crate::git::GitFileState,
    now: u64,
) -> FileEntry {
    let rel_disp = full_path
        .strip_prefix(root)
        .unwrap_or(full_path)
        .to_string_lossy()
        .replace('\\', "/");
    let name = full_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| rel_disp.clone());
    let (is_dir, size, modified_unix) = match std::fs::symlink_metadata(full_path) {
        Ok(meta) => {
            let is_dir = meta.is_dir();
            let sz = if is_dir { 0 } else { meta.len() };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (is_dir, sz, mtime)
        }
        Err(_) => (false, 0, 0),
    };
    let ext = if is_dir {
        String::new()
    } else {
        full_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let kind = if is_dir {
        crate::fs::FileKind::Folder
    } else {
        crate::fs::classify_ext_lower(&ext)
    };
    let size_label = if is_dir {
        String::new()
    } else if state == crate::git::GitFileState::Deleted {
        "Deleted".to_string()
    } else {
        crate::fs::format_size(size)
    };
    let modified_label = if modified_unix > 0 {
        crate::fs::format_relative_time(modified_unix, now)
    } else {
        String::new()
    };
    FileEntry {
        name,
        path: full_path.to_path_buf(),
        display_rel: rel_disp,
        is_dir,
        is_hidden: false,
        is_reparse: false,
        size,
        modified_unix,
        modified_label,
        size_label,
        kind,
        ext,
        tag: None,
        cloud_state: crate::fs::CloudSyncState::None,
    }
}

fn preset_to_sort_by(preset: theme::DefaultSortField) -> SortBy {
    match preset {
        theme::DefaultSortField::Name => SortBy::Name,
        theme::DefaultSortField::Modified => SortBy::Modified,
        theme::DefaultSortField::Size => SortBy::Size,
        theme::DefaultSortField::Type => SortBy::Type,
    }
}

fn preset_to_view_mode(preset: theme::DefaultViewPreset) -> ViewMode {
    match preset {
        theme::DefaultViewPreset::List => ViewMode::List,
        theme::DefaultViewPreset::Details => ViewMode::Details,
        theme::DefaultViewPreset::MediumIcons => ViewMode::MediumIcons,
        theme::DefaultViewPreset::LargeIcons => ViewMode::LargeIcons,
        theme::DefaultViewPreset::Tiles => ViewMode::Tiles,
        theme::DefaultViewPreset::Columns => ViewMode::Columns,
    }
}

fn build_initial_setup_modal(settings: &theme::AppSettings, win_e_replaced: bool) -> ActiveModal {
    let first_run = !settings.setup_prompted;
    ActiveModal::InitialSetup {
        step: 0,
        win_e: if first_run { true } else { settings.replace_win_e || win_e_replaced },
        spotlight: if first_run { true } else { settings.spotlight_enabled },
        spotlight_autostart: settings.spotlight_autostart,
        spotlight_hotkey: settings.spotlight_hotkey.clone(),
        recording_hotkey: false,
    }
}

fn apply_initial_setup_step(modal: &mut Option<ActiveModal>, next_step: u8) -> bool {
    if let Some(ActiveModal::InitialSetup {
        ref mut step,
        ref mut recording_hotkey,
        ..
    }) = *modal
    {
        *step = next_step.min(2);
        *recording_hotkey = false;
        true
    } else {
        false
    }
}

fn apply_initial_setup_toggle_win_e(modal: &mut Option<ActiveModal>) {
    if let Some(ActiveModal::InitialSetup {
        ref mut win_e,
        ref mut recording_hotkey,
        ..
    }) = *modal
    {
        *win_e = !*win_e;
        *recording_hotkey = false;
    }
}

fn apply_initial_setup_toggle_spotlight(modal: &mut Option<ActiveModal>) {
    if let Some(ActiveModal::InitialSetup {
        ref mut spotlight,
        ref mut spotlight_autostart,
        ref mut recording_hotkey,
        ..
    }) = *modal
    {
        *spotlight = !*spotlight;
        *recording_hotkey = false;
        if !*spotlight {
            *spotlight_autostart = false;
        }
    }
}

fn apply_initial_setup_toggle_spotlight_autostart(modal: &mut Option<ActiveModal>) {
    if let Some(ActiveModal::InitialSetup {
        ref mut spotlight,
        ref mut spotlight_autostart,
        ref mut recording_hotkey,
        ..
    }) = *modal
    {
        *spotlight_autostart = !*spotlight_autostart;
        *recording_hotkey = false;
        if *spotlight_autostart {
            *spotlight = true;
        }
    }
}

fn apply_default_view_preset_to_state(
    settings: &mut theme::AppSettings,
    panes: &mut [PaneState],
    active_pane_idx: usize,
    active_tab: Option<&mut TabState>,
    dv: theme::DefaultViewPreset,
) {
    settings.default_view_mode = dv;
    let mode = preset_to_view_mode(dv);
    if let Some(pane) = panes.get_mut(active_pane_idx) {
        pane.view_mode = mode;
    }
    if active_pane_idx == 0 {
        if let Some(tab) = active_tab {
            tab.view_mode = mode;
        }
    }
}

fn step_initial_setup_by_key(
    step: &mut u8,
    vk: u16,
    vk_return: u16,
    vk_left: u16,
    vk_right: u16,
) -> bool {
    if vk == vk_return {
        if *step < 2 {
            *step += 1;
        } else {
            return true;
        }
    } else if vk == vk_right && *step < 2 {
        *step += 1;
    } else if vk == vk_left && *step > 0 {
        *step -= 1;
    }
    false
}

fn launch_target_for_flags(
    is_home: bool,
    is_recycle: bool,
    is_cloud: bool,
    is_network: bool,
    dir: &Path,
) -> Option<PathBuf> {
    if is_home {
        Some(PathBuf::from("velum://home"))
    } else if is_recycle {
        Some(PathBuf::from("velum://recycle"))
    } else if is_cloud {
        Some(PathBuf::from("velum://cloud"))
    } else if is_network {
        Some(PathBuf::from("velum://network"))
    } else if dir.is_dir() {
        Some(dir.to_path_buf())
    } else {
        None
    }
}

fn should_restore_tabs(
    is_new_window: bool,
    restore_tabs_on_startup: bool,
    has_saved_tabs: bool,
) -> bool {
    !is_new_window && restore_tabs_on_startup && has_saved_tabs
}

fn dir_title(dir: &Path) -> String {
    dir.file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| dir.to_string_lossy().to_string())
}

fn assign_batch_unique_ids(targets: &mut [BatchTarget], seed: u64) {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for (i, t) in targets.iter_mut().enumerate() {
        let mut z = seed ^ ((i as u64).wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let mut out = String::with_capacity(6);
        for _ in 0..6 {
            out.push(ALPHABET[(z % 36) as usize] as char);
            z /= 36;
            if z == 0 {
                z = seed.wrapping_add(0x517C_C1B7_2722_0A95);
            }
        }
        t.unique_id = out;
    }
}

fn client_to_screen(hwnd: HWND, px_x: f32, px_y: f32) -> POINT {
    let mut pt = POINT {
        x: px_x.round() as i32,
        y: px_y.round() as i32,
    };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    pt
}

pub fn filter_palette(query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..PALETTE_COMMANDS.len()).collect();
    }
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pat = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize)> = PALETTE_COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(i, cmd)| {
            let hay = Utf32Str::new(cmd.label, &mut buf);
            pat.score(hay, &mut matcher).map(|s| (s, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, i)| i).collect()
}

fn prune_half_map<K, V>(map: &mut HashMap<K, V>) {
    let mut drop_n = map.len() / 2;
    map.retain(|_, _| {
        if drop_n > 0 {
            drop_n -= 1;
            false
        } else {
            true
        }
    });
}

#[inline]
fn path_trim_slash(s: &str) -> &str {
    s.trim_end_matches(['\\', '/'])
}

#[inline]
fn path_starts_with_dir_ci(child: &str, parent: &str) -> bool {
    let cb = path_trim_slash(child).as_bytes();
    let pb = path_trim_slash(parent).as_bytes();
    cb.len() > pb.len()
        && cb.get(pb.len()) == Some(&b'\\')
        && cb[..pb.len()].eq_ignore_ascii_case(pb)
}

pub(crate) fn normalize_cut_key_into(path: &Path, out: &mut String) {
    out.clear();
    let cow = path.to_string_lossy();
    let trimmed = path_trim_slash(cow.as_ref());
    out.push_str(trimmed);
    out.make_ascii_lowercase();
}

pub(crate) fn is_drag_target_forbidden(drag_paths: &[PathBuf], dest_dir: &Path) -> bool {
    let dest_cow = dest_dir.to_string_lossy();
    let dest_t = path_trim_slash(dest_cow.as_ref());
    let hits_self_or_child = drag_paths.iter().any(|s| {
        let s_cow = s.to_string_lossy();
        let st = path_trim_slash(s_cow.as_ref());
        st.eq_ignore_ascii_case(dest_t) || path_starts_with_dir_ci(dest_t, st)
    });
    let already_here = !drag_paths.is_empty()
        && drag_paths.iter().all(|s| {
            s.parent().is_some_and(|p| {
                let p_cow = p.to_string_lossy();
                path_trim_slash(p_cow.as_ref()).eq_ignore_ascii_case(dest_t)
            })
        });
    hits_self_or_child || already_here
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_group_matches_windows_downloads_buckets() {
        let now = (2026, 12, 23);
        assert_eq!(date_group_from_ymd((2026, 12, 23), now), DateGroup::Today);
        assert_eq!(date_group_from_ymd((2026, 12, 22), now), DateGroup::Yesterday);
        assert_eq!(date_group_from_ymd((2026, 12, 21), now), DateGroup::EarlierThisWeek);
        assert_eq!(date_group_from_ymd((2026, 12, 20), now), DateGroup::EarlierThisWeek);
        assert_eq!(date_group_from_ymd((2026, 12, 19), now), DateGroup::LastWeek);
        assert_eq!(date_group_from_ymd((2026, 12, 17), now), DateGroup::LastWeek);
        assert_eq!(date_group_from_ymd((2026, 12, 5), now), DateGroup::EarlierThisMonth);
        assert_eq!(date_group_from_ymd((2026, 11, 20), now), DateGroup::LastMonth);
        assert_eq!(date_group_from_ymd((2026, 3, 1), now), DateGroup::EarlierThisYear);
        assert_eq!(date_group_from_ymd((2025, 12, 31), now), DateGroup::LongTimeAgo);
    }

    #[test]
    fn quick_access_and_sidebar_pins_are_independent() {
        let places = KnownPlaces {
            home: PathBuf::from("C:\\Users\\test"),
            desktop: PathBuf::from("C:\\Users\\test\\Desktop"),
            downloads: PathBuf::from("C:\\Users\\test\\Downloads"),
            documents: PathBuf::from("C:\\Users\\test\\Documents"),
            pictures: PathBuf::from("C:\\Users\\test\\Pictures"),
            music: PathBuf::from("C:\\Users\\test\\Music"),
            videos: PathBuf::from("C:\\Users\\test\\Videos"),
            repos: None,
            cloud_drives: Vec::new(),
            drives: Vec::new(),
        };
        let mut s = theme::AppSettings::default();
        let custom = PathBuf::from("C:\\Projects\\alpha");

        pin_to_quick_access(&places, &mut s, custom.clone());
        assert!(is_pinned_in_quick_access(&places, &s, &custom));
        assert!(!is_pinned_in_sidebar(&places, &s, &custom));
        assert!(s.pinned_sidebar_paths.is_empty());

        unpin_from_quick_access(&places, &mut s, custom.clone());
        assert!(!is_pinned_in_quick_access(&places, &s, &custom));
        assert!(s.hidden_qa_paths.is_empty());
        pin_to_sidebar(&places, &mut s, custom.clone());
        assert!(is_pinned_in_sidebar(&places, &s, &custom));
        assert!(!is_pinned_in_quick_access(&places, &s, &custom));
        assert!(s.pinned_qa_paths.is_empty());

        pin_to_quick_access(&places, &mut s, custom.clone());
        remove_from_sidebar(&mut s, "pin-sb-0".into(), Some(custom.clone()));
        assert!(!is_pinned_in_sidebar(&places, &s, &custom));
        assert!(is_pinned_in_quick_access(&places, &s, &custom));

        assert!(is_pinned_in_quick_access(&places, &s, &places.downloads));
        assert!(is_pinned_in_sidebar(&places, &s, &places.downloads));
        unpin_from_quick_access(&places, &mut s, places.downloads.clone());
        assert!(!is_pinned_in_quick_access(&places, &s, &places.downloads));
        assert!(is_pinned_in_sidebar(&places, &s, &places.downloads));
        assert!(s.hidden_sidebar_ids.is_empty());

        pin_to_quick_access(&places, &mut s, places.downloads.clone());
        assert!(is_pinned_in_quick_access(&places, &s, &places.downloads));
        assert!(s.pinned_qa_paths.iter().all(|p| p != &places.downloads));
        remove_from_sidebar(&mut s, "downloads".into(), Some(places.downloads.clone()));
        assert!(!is_pinned_in_sidebar(&places, &s, &places.downloads));
        assert!(is_pinned_in_quick_access(&places, &s, &places.downloads));

        pin_to_sidebar(&places, &mut s, places.downloads.clone());
        assert!(is_pinned_in_sidebar(&places, &s, &places.downloads));
        assert!(s.hidden_sidebar_ids.is_empty());
        assert!(s.pinned_sidebar_paths.is_empty());
    }

    #[test]
    fn sort_entries_date_group_orders_accurately() {
        let now = crate::fs::search::now_unix_secs();
        let mk = |name: &str, mtime: u64| FileEntry {
            name: name.into(),
            path: PathBuf::from(name),
            display_rel: name.into(),
            is_dir: false,
            is_hidden: false,
            is_reparse: false,
            size: 10,
            modified_unix: mtime,
            modified_label: String::new(),
            size_label: String::new(),
            kind: FileKind::File,
            ext: String::new(),
            tag: None,
            cloud_state: crate::fs::CloudSyncState::None,
        };
        let mut items = vec![
            mk("old.txt", 1_600_000_000),
            mk("beta.txt", now),
            mk("alpha.txt", now),
            mk("yest.txt", now.saturating_sub(86_400)),
        ];
        sort_entries_with_group(&mut items, SortBy::Name, false, GroupBy::Date);
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["beta.txt", "alpha.txt", "yest.txt", "old.txt"]);
    }

    #[test]
    fn drag_drop_forbids_self_child_and_same_parent() {
        let dragged = vec![PathBuf::from("C:\\Work\\Docs"), PathBuf::from("C:\\Work\\note.txt")];
        assert!(is_drag_target_forbidden(&dragged, Path::new("C:\\Work\\Docs")));
        assert!(is_drag_target_forbidden(&dragged, Path::new("c:\\work\\docs\\sub")));
        assert!(is_drag_target_forbidden(&dragged, Path::new("C:\\Work")));
        assert!(!is_drag_target_forbidden(&dragged, Path::new("C:\\Work\\Archive")));
        assert!(!is_drag_target_forbidden(&dragged, Path::new("D:\\Backup")));
    }

    #[test]
    fn toast_kind_classifies_errors_warnings_and_success() {
        assert_eq!(ToastKind::classify("fatal: remote rejected"), ToastKind::Error);
        assert_eq!(ToastKind::classify("Access denied (os error 5)"), ToastKind::Error);
        assert_eq!(ToastKind::classify("Nothing to undo"), ToastKind::Warning);
        assert_eq!(ToastKind::classify("Select an item first"), ToastKind::Warning);
        assert_eq!(ToastKind::classify("Duplicated 2 item(s)"), ToastKind::Success);
        assert_eq!(ToastKind::classify("Error copied to clipboard"), ToastKind::Error);
    }

    #[test]
    fn natural_sort_and_folders_first_work() {
        let mk = |name: &str, is_dir: bool| FileEntry {
            name: name.into(),
            path: PathBuf::from(name),
            display_rel: name.into(),
            is_dir,
            is_hidden: false,
            is_reparse: false,
            size: 10,
            modified_unix: 100,
            modified_label: String::new(),
            size_label: String::new(),
            kind: if is_dir { FileKind::Folder } else { FileKind::File },
            ext: String::new(),
            tag: None,
            cloud_state: crate::fs::CloudSyncState::None,
        };
        let mut items = vec![
            mk("file10.txt", false),
            mk("z_folder", true),
            mk("file2.txt", false),
            mk("a_folder", true),
        ];
        let empty = HashMap::new();
        sort_entries_configured(&mut items, SortBy::Name, true, GroupBy::None, true, true, &empty);
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["a_folder", "z_folder", "file2.txt", "file10.txt"]);

        sort_entries_configured(&mut items, SortBy::Name, true, GroupBy::None, false, true, &empty);
        let mixed: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(mixed, vec!["a_folder", "file2.txt", "file10.txt", "z_folder"]);
    }

    #[test]
    fn cut_key_normalization_is_case_and_slash_insensitive() {
        let mut a = String::new();
        let mut b = String::new();
        normalize_cut_key_into(Path::new("C:\\Users\\Alice\\Docs\\"), &mut a);
        normalize_cut_key_into(Path::new("c:\\users\\alice\\docs"), &mut b);
        assert_eq!(a, b);
        assert_eq!(a, "c:\\users\\alice\\docs");
    }

    #[test]
    fn ole_drop_effect_respects_source_allowed_mask() {
        let move_tgt = Some(DropTarget::Dir {
            pane_id: Some(0),
            dir: PathBuf::from("C:\\Target"),
            label: "Target".into(),
            is_copy: false,
        });
        assert!(matches!(
            VelumApp::clamp_drop_target_to_allowed(move_tgt.clone(), 1),
            Some(DropTarget::Dir { is_copy: true, .. })
        ));
        assert!(matches!(
            VelumApp::clamp_drop_target_to_allowed(move_tgt.clone(), 2 | 1),
            Some(DropTarget::Dir { is_copy: false, .. })
        ));
        assert!(VelumApp::clamp_drop_target_to_allowed(move_tgt, 4).is_none());
        assert!(VelumApp::clamp_drop_target_to_allowed(Some(DropTarget::RecycleBin), 1).is_none());
        assert!(matches!(
            VelumApp::clamp_drop_target_to_allowed(Some(DropTarget::RecycleBin), 2 | 1),
            Some(DropTarget::RecycleBin)
        ));
        let ftp_up = Some(DropTarget::FtpUpload {
            pane_id: 1,
            loc: crate::ftp::FtpLocation {
                scheme: crate::ftp::FtpScheme::Ftp,
                host: "example.com".into(),
                port: 21,
                username: "anon".into(),
                password: String::new(),
                remote_path: "/pub".into(),
            },
        });
        assert!(VelumApp::clamp_drop_target_to_allowed(ftp_up.clone(), 1).is_some());
        assert!(VelumApp::clamp_drop_target_to_allowed(ftp_up, 4).is_none());
    }

    #[test]
    fn list_col_widths_clamp_when_panel_narrows() {
        let mut s = theme::AppSettings::default();
        s.list_col_widths = [0.0, 200.0, 180.0, 140.0];
        let avail_w = 320.0_f32;
        let min_name = 140.0_f32.min((avail_w * 0.45).max(80.0));
        let fixed = s.list_col_widths[1] + s.list_col_widths[2] + s.list_col_widths[3];
        let scale = ((avail_w - min_name).max(0.0)) / fixed;
        let w_mod = s.list_col_widths[1] * scale;
        let w_type = s.list_col_widths[2] * scale;
        let w_size = s.list_col_widths[3] * scale;
        let w_name = (avail_w - w_mod - w_type - w_size).max(80.0);
        let (wn, wm, wt, ws) = (w_name, w_mod, w_type, w_size);
        assert!((wn + wm + wt + ws - avail_w).abs() < 1.0);
        assert!(wn >= min_name - 0.5);
    }

    #[test]
    fn search_regex_query_matches_filenames() {
        let parsed = crate::fs::search::parse_query_with_opts(r"^report_\d+\.pdf$ ext:pdf", true);
        assert!(parsed.regex_pat.is_some());
        let re = parsed.regex_pat.as_ref().unwrap();
        assert!(re.is_match("report_2027.pdf"));
        assert!(!re.is_match("report_abc.pdf"));
    }

    #[test]
    fn new_window_launch_target_preserves_virtual_views_and_folders() {
        let home = PathBuf::from(r"C:\Users\Alice");
        assert_eq!(
            launch_target_for_flags(true, false, false, false, &home),
            Some(PathBuf::from("velum://home"))
        );
        assert_eq!(
            launch_target_for_flags(false, true, false, false, &home),
            Some(PathBuf::from("velum://recycle"))
        );
        assert_eq!(
            launch_target_for_flags(false, false, true, false, &home),
            Some(PathBuf::from("velum://cloud"))
        );
        assert_eq!(
            launch_target_for_flags(false, false, false, true, &home),
            Some(PathBuf::from("velum://network"))
        );
        let cwd = std::env::temp_dir();
        assert_eq!(
            launch_target_for_flags(false, false, false, false, &cwd),
            Some(cwd)
        );
    }

    #[test]
    fn initial_setup_state_transitions_and_default_view_preset() {
        let mut settings = theme::AppSettings::default();
        assert!(!settings.setup_prompted);

        let mut modal = Some(build_initial_setup_modal(&settings, false));
        match modal {
            Some(ActiveModal::InitialSetup {
                step,
                win_e,
                spotlight,
                spotlight_autostart,
                recording_hotkey,
                ..
            }) => {
                assert_eq!(step, 0);
                assert!(win_e);
                assert!(spotlight);
                assert!(!spotlight_autostart);
                assert!(!recording_hotkey);
            }
            _ => panic!("expected InitialSetup modal"),
        }

        if let Some(ActiveModal::InitialSetup { ref mut recording_hotkey, .. }) = modal {
            *recording_hotkey = true;
        }
        assert!(apply_initial_setup_step(&mut modal, 1));
        assert!(matches!(
            modal,
            Some(ActiveModal::InitialSetup { step: 1, recording_hotkey: false, .. })
        ));
        assert!(apply_initial_setup_step(&mut modal, 99));
        assert!(matches!(
            modal,
            Some(ActiveModal::InitialSetup { step: 2, .. })
        ));

        if let Some(ActiveModal::InitialSetup { ref mut step, .. }) = modal {
            assert!(!step_initial_setup_by_key(step, 0x25, 0x0D, 0x25, 0x27));
            assert_eq!(*step, 1);
            assert!(!step_initial_setup_by_key(step, 0x27, 0x0D, 0x25, 0x27));
            assert_eq!(*step, 2);
            assert!(step_initial_setup_by_key(step, 0x0D, 0x0D, 0x25, 0x27));
        } else {
            panic!("expected InitialSetup modal");
        }

        apply_initial_setup_toggle_win_e(&mut modal);
        apply_initial_setup_toggle_spotlight_autostart(&mut modal);
        assert!(matches!(
            modal,
            Some(ActiveModal::InitialSetup {
                win_e: false,
                spotlight: true,
                spotlight_autostart: true,
                ..
            })
        ));
        apply_initial_setup_toggle_spotlight(&mut modal);
        assert!(matches!(
            modal,
            Some(ActiveModal::InitialSetup {
                spotlight: false,
                spotlight_autostart: false,
                ..
            })
        ));

        let mut panes = vec![PaneState::new(0, PathBuf::new()), PaneState::new(1, PathBuf::new())];
        let mut tab = TabState {
            id: 1,
            title: "Home".into(),
            dir: PathBuf::new(),
            active_tag_view: None,
            is_home_view: true,
            is_recycle_view: false,
            is_network_view: false,
            is_cloud_view: false,
            network_container: None,
            ftp: None,
            archive: None,
            view_mode: ViewMode::Details,
            sort_by: SortBy::Name,
            sort_asc: true,
            group_by: GroupBy::None,
            git_mode: false,
            scroll_y: 0.0,
            search_query: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
        };
        apply_default_view_preset_to_state(
            &mut settings,
            &mut panes,
            0,
            Some(&mut tab),
            theme::DefaultViewPreset::Columns,
        );
        assert_eq!(settings.default_view_mode, theme::DefaultViewPreset::Columns);
        assert_eq!(panes[0].view_mode, ViewMode::Columns);
        assert_eq!(tab.view_mode, ViewMode::Columns);

        settings.setup_prompted = true;
        settings.replace_win_e = false;
        settings.spotlight_enabled = false;
        settings.spotlight_autostart = false;
        let reopened = build_initial_setup_modal(&settings, true);
        assert!(matches!(
            reopened,
            ActiveModal::InitialSetup {
                step: 0,
                win_e: true,
                spotlight: false,
                spotlight_autostart: false,
                recording_hotkey: false,
                ..
            }
        ));
    }

    #[test]
    fn new_window_skips_saved_tab_restoration() {
        assert!(!should_restore_tabs(true, true, true));
        assert!(!should_restore_tabs(true, true, false));
        assert!(should_restore_tabs(false, true, true));
        assert!(!should_restore_tabs(false, false, true));
    }

    #[test]
    fn address_input_normalization_strips_quotes_and_newlines() {
        assert_eq!(
            normalize_address_input("  \"C:\\Users\\Alice\\Downloads\" \r\n"),
            "C:\\Users\\Alice\\Downloads"
        );
        assert_eq!(
            normalize_address_input("\\\\server\\share\\folder"),
            "\\\\server\\share\\folder"
        );
        assert_eq!(normalize_address_input("  \"\"  "), "");
    }
}
