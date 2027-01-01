#![windows_subsystem = "windows"]

use std::path::{Path, PathBuf};
use std::time::Instant;

use crossbeam_channel::{Receiver, unbounded};

use velum::crash;
use velum::gfx::{FontKey, Rect, Renderer, TextAlign};
use velum::installer::{
    InstallOptions, InstallProgress, UninstallOptions, default_install_dir,
    launch_installed_velum, pack_installer_overlay, pick_install_folder, run_install,
    run_uninstall,
};
use velum::platform::{
    self, CursorKind, MouseButton, PlatformEvent, Window, WindowHandler, post_wake,
};
use velum::theme::{self, Color, Palette};

const TITLEBAR_H: f32 = 40.0;
const FOOTER_H: f32 = 60.0;
const WIN_CTRL_W: f32 = 46.0;
const PAD_X: f32 = 24.0;

#[derive(Clone)]
struct CliMode {
    uninstall: bool,
    silent: bool,
    remove_user_data: bool,
    install_dir: Option<PathBuf>,
    payload_override: Option<PathBuf>,
}

enum Screen {
    ConfigureInstall,
    ConfigureUninstall,
    Working,
    Done,
    Error(String),
}

enum WorkerMsg {
    Progress(InstallProgress),
    InstallDone(Result<PathBuf, String>),
    UninstallDone(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitAction {
    CaptionDrag,
    WinMinimize,
    WinClose,
    BrowseDir,
    ToggleShortcuts,
    ToggleWinE,
    ToggleSpotlight,
    ToggleLaunchAfter,
    ToggleRemoveUserData,
    Cancel,
    StartInstall,
    StartUninstall,
    LaunchNow,
    CloseDone,
    ErrorBack,
}

#[derive(Clone)]
struct HitRegion {
    rect: Rect,
    action: HitAction,
    cursor: CursorKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

struct SetupApp {
    gfx: Option<Renderer>,
    pal: Palette,
    is_uninstall: bool,
    screen: Screen,
    install_opts: InstallOptions,
    uninstall_opts: UninstallOptions,
    installed_exe: Option<PathBuf>,
    display_progress: f32,
    target_progress: f32,
    stage: String,
    last_anim_at: Instant,
    worker_rx: Option<Receiver<WorkerMsg>>,
    hits: Vec<HitRegion>,
    hovered_action: Option<HitAction>,
    pressed_action: Option<HitAction>,
    visible_size: (f32, f32),
}

impl SetupApp {
    fn new(win: &Window, cli: CliMode) -> Self {
        let actual_dpi = win.current_dpi();
        let (w_px, h_px) = win.client_size_px();
        let visible_size = win.client_size_dip();
        let gfx = Renderer::new(win.hwnd, w_px, h_px, actual_dpi).ok();
        let base_dir = cli.install_dir.unwrap_or_else(default_install_dir);
        let install_opts = InstallOptions {
            install_dir: base_dir.clone(),
            create_desktop_shortcut: true,
            create_start_menu_shortcut: true,
            replace_win_e: false,
            enable_spotlight_autostart: true,
            launch_after: true,
            payload_override: cli.payload_override,
        };
        let uninstall_opts = UninstallOptions {
            install_dir: base_dir,
            remove_user_data: cli.remove_user_data,
        };
        let screen = if cli.uninstall {
            Screen::ConfigureUninstall
        } else {
            Screen::ConfigureInstall
        };
        Self {
            gfx,
            pal: Palette::dark_mica(),
            is_uninstall: cli.uninstall,
            screen,
            install_opts,
            uninstall_opts,
            installed_exe: None,
            display_progress: 0.0,
            target_progress: 0.0,
            stage: String::new(),
            last_anim_at: Instant::now(),
            worker_rx: None,
            hits: Vec::with_capacity(24),
            hovered_action: None,
            pressed_action: None,
            visible_size,
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<HitAction> {
        self.hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(x, y))
            .map(|h| h.action)
    }

    fn start_install(&mut self, win: &Window) {
        self.is_uninstall = false;
        self.screen = Screen::Working;
        self.display_progress = 0.0;
        self.target_progress = 0.03;
        self.stage = "Preparing installation...".to_string();
        self.last_anim_at = Instant::now();
        self.hovered_action = None;
        self.pressed_action = None;

        let opts = self.install_opts.clone();
        let (tx, rx) = unbounded();
        self.worker_rx = Some(rx);
        std::thread::spawn(move || {
            let mut on_progress = |p: InstallProgress| {
                let _ = tx.send(WorkerMsg::Progress(p));
                post_wake();
            };
            let res = run_install(&opts, &mut on_progress);
            let _ = tx.send(WorkerMsg::InstallDone(res));
            post_wake();
        });
        win.request_paint();
    }

    fn start_uninstall(&mut self, win: &Window) {
        self.is_uninstall = true;
        self.screen = Screen::Working;
        self.display_progress = 0.0;
        self.target_progress = 0.03;
        self.stage = "Preparing uninstall...".to_string();
        self.last_anim_at = Instant::now();
        self.hovered_action = None;
        self.pressed_action = None;

        let opts = self.uninstall_opts.clone();
        let (tx, rx) = unbounded();
        self.worker_rx = Some(rx);
        std::thread::spawn(move || {
            let mut on_progress = |p: InstallProgress| {
                let _ = tx.send(WorkerMsg::Progress(p));
                post_wake();
            };
            let res = run_uninstall(&opts, &mut on_progress);
            let _ = tx.send(WorkerMsg::UninstallDone(res));
            post_wake();
        });
        win.request_paint();
    }

    fn drain_worker(&mut self, win: &Window) {
        let Some(ref rx) = self.worker_rx else {
            return;
        };
        let mut changed = false;
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            changed = true;
            match msg {
                WorkerMsg::Progress(p) => {
                    self.target_progress = p.fraction.clamp(0.0, 1.0);
                    if !p.stage.is_empty() {
                        self.stage = p.stage;
                    }
                }
                WorkerMsg::InstallDone(Ok(exe_path)) => {
                    self.target_progress = 1.0;
                    self.display_progress = 1.0;
                    self.installed_exe = Some(exe_path.clone());
                    if self.install_opts.launch_after {
                        let _ = launch_installed_velum(&exe_path);
                    }
                    self.screen = Screen::Done;
                    finished = true;
                }
                WorkerMsg::InstallDone(Err(err)) => {
                    self.screen = Screen::Error(err);
                    finished = true;
                }
                WorkerMsg::UninstallDone(Ok(())) => {
                    self.target_progress = 1.0;
                    self.display_progress = 1.0;
                    self.screen = Screen::Done;
                    finished = true;
                }
                WorkerMsg::UninstallDone(Err(err)) => {
                    self.screen = Screen::Error(err);
                    finished = true;
                }
            }
        }
        if finished {
            self.worker_rx = None;
            self.hovered_action = None;
            self.pressed_action = None;
        }
        if changed {
            win.request_paint();
        }
    }

    fn execute_action(&mut self, win: &Window, action: HitAction) {
        match action {
            HitAction::CaptionDrag => {}
            HitAction::WinMinimize => win.minimize(),
            HitAction::WinClose => {
                if !matches!(self.screen, Screen::Working) {
                    win.close();
                }
            }
            HitAction::BrowseDir => {
                if let Some(picked) = pick_install_folder(win.hwnd, &self.install_opts.install_dir) {
                    self.install_opts.install_dir = picked;
                    win.request_paint();
                }
            }
            HitAction::ToggleShortcuts => {
                let next = !(self.install_opts.create_desktop_shortcut
                    && self.install_opts.create_start_menu_shortcut);
                self.install_opts.create_desktop_shortcut = next;
                self.install_opts.create_start_menu_shortcut = next;
                win.request_paint();
            }
            HitAction::ToggleWinE => {
                self.install_opts.replace_win_e = !self.install_opts.replace_win_e;
                win.request_paint();
            }
            HitAction::ToggleSpotlight => {
                self.install_opts.enable_spotlight_autostart =
                    !self.install_opts.enable_spotlight_autostart;
                win.request_paint();
            }
            HitAction::ToggleLaunchAfter => {
                self.install_opts.launch_after = !self.install_opts.launch_after;
                win.request_paint();
            }
            HitAction::ToggleRemoveUserData => {
                self.uninstall_opts.remove_user_data = !self.uninstall_opts.remove_user_data;
                win.request_paint();
            }
            HitAction::Cancel | HitAction::CloseDone => {
                if !matches!(self.screen, Screen::Working) {
                    win.close();
                }
            }
            HitAction::StartInstall => {
                if matches!(self.screen, Screen::ConfigureInstall) {
                    self.start_install(win);
                }
            }
            HitAction::StartUninstall => {
                if matches!(self.screen, Screen::ConfigureUninstall) {
                    self.start_uninstall(win);
                }
            }
            HitAction::LaunchNow => {
                if let Some(ref exe) = self.installed_exe {
                    let _ = launch_installed_velum(exe);
                }
                win.close();
            }
            HitAction::ErrorBack => {
                self.screen = if self.is_uninstall {
                    Screen::ConfigureUninstall
                } else {
                    Screen::ConfigureInstall
                };
                self.hovered_action = None;
                self.pressed_action = None;
                win.request_paint();
            }
        }
    }

    fn render(&mut self, win: &Window) {
        self.visible_size = win.client_size_dip();
        let (w, h) = self.visible_size;
        if w <= 1.0 || h <= 1.0 {
            return;
        }

        let pal = self.pal;
        let is_uninstall = self.is_uninstall;
        let is_working = matches!(self.screen, Screen::Working);
        let shortcuts_on = self.install_opts.create_desktop_shortcut
            && self.install_opts.create_start_menu_shortcut;
        let win_e_on = self.install_opts.replace_win_e;
        let spotlight_on = self.install_opts.enable_spotlight_autostart;
        let launch_after_on = self.install_opts.launch_after;
        let remove_user_data = self.uninstall_opts.remove_user_data;
        let install_dir_str = self.install_opts.install_dir.to_string_lossy().into_owned();
        let uninstall_dir_str = self.uninstall_opts.install_dir.to_string_lossy().into_owned();
        let installed_dir_str = self
            .installed_exe
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| install_dir_str.clone());
        let display_progress = self.display_progress.clamp(0.0, 1.0);
        let stage_str = self.stage.clone();
        let hovered_action = self.hovered_action;
        let pressed_action = self.pressed_action;

        let mut next_hits: Vec<HitRegion> = Vec::with_capacity(24);
        let is_hov = |act: HitAction| hovered_action == Some(act);
        let is_press = |act: HitAction| pressed_action == Some(act) && hovered_action == Some(act);

        let Some(ref mut gfx) = self.gfx else {
            return;
        };

        gfx.begin_draw(pal.bg_main);

        let title_text = if is_uninstall {
            "Velum Uninstall"
        } else {
            "Velum Setup"
        };
        let drag_w = (w - WIN_CTRL_W * 2.0).max(0.0);
        next_hits.push(HitRegion {
            rect: Rect::new(0.0, 0.0, drag_w, TITLEBAR_H),
            action: HitAction::CaptionDrag,
            cursor: CursorKind::Arrow,
        });
        gfx.draw_velum_logo(
            Rect::new(16.0, 11.0, 18.0, 18.0),
            Color::rgb(0xF4, 0xF4, 0xF5),
        );
        let title_w = gfx.measure_text(title_text, FontKey::Ui125Semi);
        gfx.draw_text(
            title_text,
            Rect::new(42.0, 0.0, title_w + 4.0, TITLEBAR_H),
            FontKey::Ui125Semi,
            pal.text_primary,
            TextAlign::Left,
        );

        let ver_text = concat!("v", env!("CARGO_PKG_VERSION"));
        let ver_w = gfx.measure_text(ver_text, FontKey::Mono11) + 12.0;
        let ver_r = Rect::new(42.0 + title_w + 10.0, 11.0, ver_w, 18.0);
        gfx.fill_rounded_rect(ver_r, 4.0, theme::ACCENT_CYAN.with_alpha(0.14));
        gfx.stroke_rounded_rect(ver_r, 4.0, theme::ACCENT_CYAN.with_alpha(0.32), 1.0);
        gfx.draw_text(
            ver_text,
            ver_r,
            FontKey::Mono11,
            Color::rgb(0x38, 0xBD, 0xF8),
            TextAlign::Center,
        );

        let min_r = Rect::new(w - WIN_CTRL_W * 2.0, 0.0, WIN_CTRL_W, TITLEBAR_H);
        let min_hov = is_hov(HitAction::WinMinimize);
        let min_press = is_press(HitAction::WinMinimize);
        if min_press {
            gfx.fill_rect(min_r, pal.bg_pressed);
        } else if min_hov {
            gfx.fill_rect(min_r, pal.bg_hover);
        }
        gfx.draw_text(
            theme::icons::MINUS,
            min_r,
            FontKey::Icon10,
            if min_hov || min_press {
                pal.text_primary
            } else {
                pal.text_muted
            },
            TextAlign::Center,
        );
        next_hits.push(HitRegion {
            rect: min_r,
            action: HitAction::WinMinimize,
            cursor: CursorKind::Pointer,
        });

        let close_r = Rect::new(w - WIN_CTRL_W, 0.0, WIN_CTRL_W, TITLEBAR_H);
        let close_enabled = !is_working;
        let close_hov = close_enabled && is_hov(HitAction::WinClose);
        let close_press = close_enabled && is_press(HitAction::WinClose);
        if close_press {
            gfx.fill_rect(close_r, Color::rgba(196, 15, 29, 0.96));
        } else if close_hov {
            gfx.fill_rect(close_r, Color::rgba(232, 17, 35, 0.90));
        }
        gfx.draw_text(
            theme::icons::CLOSE,
            close_r,
            FontKey::Icon10,
            if !close_enabled {
                pal.text_dim.with_alpha(0.45)
            } else if close_hov || close_press {
                Color::rgb(255, 255, 255)
            } else {
                pal.text_muted
            },
            TextAlign::Center,
        );
        if close_enabled {
            next_hits.push(HitRegion {
                rect: close_r,
                action: HitAction::WinClose,
                cursor: CursorKind::Pointer,
            });
        }

        gfx.draw_line(0.0, TITLEBAR_H - 0.5, w, TITLEBAR_H - 0.5, pal.border_subtle, 1.0);

        let content_w = (w - PAD_X * 2.0).max(200.0);
        let content_top = TITLEBAR_H;
        let content_bottom = (h - FOOTER_H).max(content_top + 100.0);

        match &self.screen {
            Screen::ConfigureInstall => {
                gfx.draw_text(
                    "Install Velum",
                    Rect::new(PAD_X, content_top + 18.0, content_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    "Fast native Windows file manager, Git workspace, and Spotlight launcher",
                    Rect::new(PAD_X, content_top + 44.0, content_w, 18.0),
                    FontKey::Ui12,
                    pal.text_secondary,
                    TextAlign::Left,
                );

                let loc_r = Rect::new(PAD_X, content_top + 76.0, content_w, 56.0);
                gfx.fill_rounded_rect(loc_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(loc_r, 8.0, pal.border_subtle, 1.0);

                let browse_w = 84.0;
                let browse_r = Rect::new(
                    loc_r.x + loc_r.w - 14.0 - browse_w,
                    loc_r.y + (loc_r.h - 28.0) * 0.5,
                    browse_w,
                    28.0,
                );
                let path_w = (browse_r.x - (loc_r.x + 14.0) - 12.0).max(60.0);
                gfx.draw_text(
                    "Install location",
                    Rect::new(loc_r.x + 14.0, loc_r.y + 9.0, path_w, 16.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &install_dir_str,
                    Rect::new(loc_r.x + 14.0, loc_r.y + 27.0, path_w, 18.0),
                    FontKey::Mono115,
                    pal.text_primary,
                    TextAlign::Left,
                );
                draw_button(
                    gfx,
                    browse_r,
                    "Browse...",
                    BtnVariant::Secondary,
                    true,
                    is_hov(HitAction::BrowseDir),
                    is_press(HitAction::BrowseDir),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: browse_r,
                    action: HitAction::BrowseDir,
                    cursor: CursorKind::Pointer,
                });

                let rows = [
                    (
                        "Create Start Menu & Desktop shortcuts",
                        shortcuts_on,
                        HitAction::ToggleShortcuts,
                    ),
                    (
                        "Open Velum on Win + E (Replace Explorer)",
                        win_e_on,
                        HitAction::ToggleWinE,
                    ),
                    (
                        "Enable Global Spotlight on Windows login",
                        spotlight_on,
                        HitAction::ToggleSpotlight,
                    ),
                    (
                        "Launch Velum when setup finishes",
                        launch_after_on,
                        HitAction::ToggleLaunchAfter,
                    ),
                ];
                let row_h = 46.0;
                let opts_y = content_top + 146.0;
                let opts_r = Rect::new(PAD_X, opts_y, content_w, row_h * rows.len() as f32);
                gfx.fill_rounded_rect(opts_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(opts_r, 8.0, pal.border_subtle, 1.0);

                for (i, (label, checked, act)) in rows.into_iter().enumerate() {
                    let ry = opts_y + i as f32 * row_h;
                    let rr = Rect::new(PAD_X, ry, content_w, row_h);
                    if i > 0 {
                        gfx.draw_line(PAD_X + 1.0, ry, PAD_X + content_w - 1.0, ry, pal.border_subtle, 1.0);
                    }
                    let hov = is_hov(act);
                    let press = is_press(act);
                    if press {
                        gfx.fill_rounded_rect(rr.inset(2.0, 2.0), 6.0, pal.bg_pressed);
                    } else if hov {
                        gfx.fill_rounded_rect(rr.inset(2.0, 2.0), 6.0, pal.bg_hover);
                    }
                    let cb_r = Rect::new(PAD_X + 14.0, ry + (row_h - 16.0) * 0.5, 16.0, 16.0);
                    draw_checkbox(gfx, cb_r, checked, hov || press, &pal);
                    gfx.draw_text(
                        label,
                        Rect::new(PAD_X + 40.0, ry, content_w - 54.0, row_h),
                        FontKey::Ui125,
                        pal.text_primary,
                        TextAlign::Left,
                    );
                    next_hits.push(HitRegion {
                        rect: rr,
                        action: act,
                        cursor: CursorKind::Pointer,
                    });
                }
            }
            Screen::ConfigureUninstall => {
                gfx.draw_text(
                    "Uninstall Velum",
                    Rect::new(PAD_X, content_top + 22.0, content_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &format!("Installed at {}", uninstall_dir_str),
                    Rect::new(PAD_X, content_top + 48.0, content_w, 18.0),
                    FontKey::Ui12,
                    pal.text_secondary,
                    TextAlign::Left,
                );

                let loc_r = Rect::new(PAD_X, content_top + 84.0, content_w, 56.0);
                gfx.fill_rounded_rect(loc_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(loc_r, 8.0, pal.border_subtle, 1.0);
                gfx.draw_text(
                    "Target folder",
                    Rect::new(loc_r.x + 14.0, loc_r.y + 9.0, loc_r.w - 28.0, 16.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &uninstall_dir_str,
                    Rect::new(loc_r.x + 14.0, loc_r.y + 27.0, loc_r.w - 28.0, 18.0),
                    FontKey::Mono115,
                    pal.text_primary,
                    TextAlign::Left,
                );

                let opt_r = Rect::new(PAD_X, content_top + 154.0, content_w, 54.0);
                gfx.fill_rounded_rect(opt_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(opt_r, 8.0, pal.border_subtle, 1.0);
                let hov = is_hov(HitAction::ToggleRemoveUserData);
                let press = is_press(HitAction::ToggleRemoveUserData);
                if press {
                    gfx.fill_rounded_rect(opt_r.inset(2.0, 2.0), 6.0, pal.bg_pressed);
                } else if hov {
                    gfx.fill_rounded_rect(opt_r.inset(2.0, 2.0), 6.0, pal.bg_hover);
                }
                let cb_r = Rect::new(opt_r.x + 14.0, opt_r.y + (opt_r.h - 16.0) * 0.5, 16.0, 16.0);
                draw_checkbox(gfx, cb_r, remove_user_data, hov || press, &pal);
                gfx.draw_text(
                    "Also delete user settings, pins, and crash logs",
                    Rect::new(opt_r.x + 40.0, opt_r.y, opt_r.w - 54.0, opt_r.h),
                    FontKey::Ui125,
                    pal.text_primary,
                    TextAlign::Left,
                );
                next_hits.push(HitRegion {
                    rect: opt_r,
                    action: HitAction::ToggleRemoveUserData,
                    cursor: CursorKind::Pointer,
                });

                gfx.draw_text(
                    "Shortcuts, Win+E Explorer integration, and Spotlight autostart will be cleaned up.",
                    Rect::new(PAD_X, content_top + 224.0, content_w, 18.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );
            }
            Screen::Working => {
                let mid_y = (content_top + content_bottom) * 0.5;
                let badge_cx = w * 0.5;
                let badge_cy = mid_y - 68.0;
                gfx.fill_ellipse(badge_cx, badge_cy, 26.0, 26.0, theme::ACCENT_CYAN.with_alpha(0.14));
                gfx.stroke_ellipse(badge_cx, badge_cy, 26.0, 26.0, theme::ACCENT_CYAN.with_alpha(0.38), 1.25);
                gfx.draw_velum_logo(
                    Rect::new(badge_cx - 11.0, badge_cy - 11.0, 22.0, 22.0),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                );

                let heading = if is_uninstall {
                    "Uninstalling Velum..."
                } else {
                    "Installing Velum..."
                };
                gfx.draw_text(
                    heading,
                    Rect::new(PAD_X, mid_y - 24.0, content_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );

                let bar_w = (content_w - 40.0).max(220.0);
                let bar_x = (w - bar_w) * 0.5;
                let pct_text = format!("{:.0}%", (display_progress * 100.0).clamp(0.0, 100.0));
                let pct_w = 48.0;
                let stage = if stage_str.is_empty() {
                    if is_uninstall { "Removing files..." } else { "Installing..." }
                } else {
                    stage_str.as_str()
                };
                gfx.draw_text(
                    stage,
                    Rect::new(bar_x, mid_y + 20.0, bar_w - pct_w - 8.0, 18.0),
                    FontKey::Ui12,
                    pal.text_secondary,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    &pct_text,
                    Rect::new(bar_x + bar_w - pct_w, mid_y + 20.0, pct_w, 18.0),
                    FontKey::Mono11,
                    pal.text_primary,
                    TextAlign::Right,
                );

                let track_r = Rect::new(bar_x, mid_y + 46.0, bar_w, 6.0);
                gfx.fill_rounded_rect(track_r, 3.0, Color::rgba(255, 255, 255, 0.08));
                let fill_w = (track_r.w * display_progress).clamp(0.0, track_r.w);
                if fill_w > 0.5 {
                    let fill_r = Rect::new(track_r.x, track_r.y, fill_w.max(6.0).min(track_r.w), track_r.h);
                    gfx.fill_rounded_rect(fill_r, 3.0, theme::ACCENT_CYAN);
                }
            }
            Screen::Done => {
                let badge_cx = w * 0.5;
                let badge_cy = content_top + 66.0;
                gfx.fill_ellipse(badge_cx, badge_cy, 25.0, 25.0, theme::ACCENT_CYAN.with_alpha(0.16));
                gfx.stroke_ellipse(badge_cx, badge_cy, 25.0, 25.0, theme::ACCENT_CYAN.with_alpha(0.45), 1.5);
                draw_checkmark(
                    gfx,
                    Rect::new(badge_cx - 11.0, badge_cy - 11.0, 22.0, 22.0),
                    Color::rgb(0x38, 0xBD, 0xF8),
                    2.2,
                );

                let headline = if is_uninstall {
                    "Velum uninstalled"
                } else {
                    "Velum is installed"
                };
                let sub = if is_uninstall {
                    "Velum and its Windows integrations have been removed."
                } else if launch_after_on {
                    "Installation finished and Velum has been launched."
                } else {
                    "Installation finished. You can launch Velum now."
                };
                gfx.draw_text(
                    headline,
                    Rect::new(PAD_X, content_top + 106.0, content_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );
                gfx.draw_text(
                    sub,
                    Rect::new(PAD_X, content_top + 132.0, content_w, 18.0),
                    FontKey::Ui12,
                    pal.text_secondary,
                    TextAlign::Center,
                );

                let summary_r = Rect::new(PAD_X, content_top + 170.0, content_w, 92.0);
                gfx.fill_rounded_rect(summary_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(summary_r, 8.0, pal.border_subtle, 1.0);
                gfx.draw_line(
                    summary_r.x + 1.0,
                    summary_r.y + 46.0,
                    summary_r.x + summary_r.w - 1.0,
                    summary_r.y + 46.0,
                    pal.border_subtle,
                    1.0,
                );

                let row1_y = summary_r.y;
                let row2_y = summary_r.y + 46.0;
                let lbl_w = 104.0;
                let val_x = summary_r.x + 14.0 + lbl_w;
                let val_w = summary_r.w - 28.0 - lbl_w;

                gfx.draw_text(
                    "Location",
                    Rect::new(summary_r.x + 14.0, row1_y, lbl_w, 46.0),
                    FontKey::Ui12,
                    pal.text_muted,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    if is_uninstall { &uninstall_dir_str } else { &installed_dir_str },
                    Rect::new(val_x, row1_y, val_w, 46.0),
                    FontKey::Mono115,
                    pal.text_primary,
                    TextAlign::Right,
                );

                if is_uninstall {
                    gfx.draw_text(
                        "User data",
                        Rect::new(summary_r.x + 14.0, row2_y, lbl_w, 46.0),
                        FontKey::Ui12,
                        pal.text_muted,
                        TextAlign::Left,
                    );
                    gfx.draw_text(
                        if remove_user_data { "Deleted" } else { "Preserved" },
                        Rect::new(val_x, row2_y, val_w, 46.0),
                        FontKey::Ui12,
                        pal.text_primary,
                        TextAlign::Right,
                    );
                } else {
                    let mut features = Vec::new();
                    if shortcuts_on {
                        features.push("Start Menu & Desktop");
                    }
                    if win_e_on {
                        features.push("Win+E");
                    }
                    if spotlight_on {
                        features.push("Spotlight");
                    }
                    let summary_val = if features.is_empty() {
                        "No extra shortcuts".to_string()
                    } else {
                        features.join(" • ")
                    };
                    gfx.draw_text(
                        "Shortcuts",
                        Rect::new(summary_r.x + 14.0, row2_y, lbl_w, 46.0),
                        FontKey::Ui12,
                        pal.text_muted,
                        TextAlign::Left,
                    );
                    gfx.draw_text(
                        &summary_val,
                        Rect::new(val_x, row2_y, val_w, 46.0),
                        FontKey::Ui12,
                        pal.text_primary,
                        TextAlign::Right,
                    );
                }
            }
            Screen::Error(err_msg) => {
                let badge_cx = w * 0.5;
                let badge_cy = content_top + 62.0;
                gfx.fill_ellipse(badge_cx, badge_cy, 24.0, 24.0, theme::ACCENT_RED_BG);
                gfx.stroke_ellipse(
                    badge_cx,
                    badge_cy,
                    24.0,
                    24.0,
                    theme::ACCENT_RED.with_alpha(0.55),
                    1.5,
                );
                gfx.draw_text(
                    "!",
                    Rect::new(badge_cx - 12.0, badge_cy - 12.0, 24.0, 24.0),
                    FontKey::Ui14Semi,
                    theme::ACCENT_RED,
                    TextAlign::Center,
                );

                let headline = if is_uninstall {
                    "Uninstall failed"
                } else {
                    "Installation failed"
                };
                gfx.draw_text(
                    headline,
                    Rect::new(PAD_X, content_top + 98.0, content_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );

                let err_box = Rect::new(PAD_X, content_top + 136.0, content_w, 176.0);
                gfx.fill_rounded_rect(err_box, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(err_box, 8.0, theme::ACCENT_RED.with_alpha(0.35), 1.0);
                gfx.draw_text_wrapped(
                    err_msg,
                    err_box.inset(14.0, 12.0),
                    FontKey::Ui12,
                    pal.text_body,
                );
            }
        }

        let footer_r = Rect::new(0.0, h - FOOTER_H, w, FOOTER_H);
        gfx.fill_rect(footer_r, pal.bg_status_bar);
        gfx.draw_line(0.0, footer_r.y + 0.5, w, footer_r.y + 0.5, pal.border_subtle, 1.0);

        let btn_h = 32.0;
        let btn_y = footer_r.y + (FOOTER_H - btn_h) * 0.5;
        let right_x = w - PAD_X;

        match &self.screen {
            Screen::ConfigureInstall => {
                let primary_w = 118.0;
                let cancel_w = 82.0;
                let primary_r = Rect::new(right_x - primary_w, btn_y, primary_w, btn_h);
                let cancel_r = Rect::new(primary_r.x - 10.0 - cancel_w, btn_y, cancel_w, btn_h);
                draw_button(
                    gfx,
                    cancel_r,
                    "Cancel",
                    BtnVariant::Ghost,
                    true,
                    is_hov(HitAction::Cancel),
                    is_press(HitAction::Cancel),
                    &pal,
                );
                draw_button(
                    gfx,
                    primary_r,
                    "Install Velum",
                    BtnVariant::Primary,
                    true,
                    is_hov(HitAction::StartInstall),
                    is_press(HitAction::StartInstall),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: cancel_r,
                    action: HitAction::Cancel,
                    cursor: CursorKind::Pointer,
                });
                next_hits.push(HitRegion {
                    rect: primary_r,
                    action: HitAction::StartInstall,
                    cursor: CursorKind::Pointer,
                });
            }
            Screen::ConfigureUninstall => {
                let danger_w = 130.0;
                let cancel_w = 82.0;
                let danger_r = Rect::new(right_x - danger_w, btn_y, danger_w, btn_h);
                let cancel_r = Rect::new(danger_r.x - 10.0 - cancel_w, btn_y, cancel_w, btn_h);
                draw_button(
                    gfx,
                    cancel_r,
                    "Cancel",
                    BtnVariant::Ghost,
                    true,
                    is_hov(HitAction::Cancel),
                    is_press(HitAction::Cancel),
                    &pal,
                );
                draw_button(
                    gfx,
                    danger_r,
                    "Uninstall Velum",
                    BtnVariant::Danger,
                    true,
                    is_hov(HitAction::StartUninstall),
                    is_press(HitAction::StartUninstall),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: cancel_r,
                    action: HitAction::Cancel,
                    cursor: CursorKind::Pointer,
                });
                next_hits.push(HitRegion {
                    rect: danger_r,
                    action: HitAction::StartUninstall,
                    cursor: CursorKind::Pointer,
                });
            }
            Screen::Working => {
                gfx.draw_text(
                    "Do not close this window while setup is in progress",
                    Rect::new(PAD_X, btn_y, 320.0, btn_h),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );
                let busy_r = Rect::new(right_x - 108.0, btn_y, 108.0, btn_h);
                draw_button(
                    gfx,
                    busy_r,
                    if is_uninstall { "Removing..." } else { "Installing..." },
                    BtnVariant::Secondary,
                    false,
                    false,
                    false,
                    &pal,
                );
            }
            Screen::Done => {
                if !is_uninstall && self.installed_exe.is_some() {
                    let launch_w = 124.0;
                    let close_w = 82.0;
                    let launch_r = Rect::new(right_x - launch_w, btn_y, launch_w, btn_h);
                    let close_r = Rect::new(launch_r.x - 10.0 - close_w, btn_y, close_w, btn_h);
                    draw_button(
                        gfx,
                        close_r,
                        "Close",
                        BtnVariant::Secondary,
                        true,
                        is_hov(HitAction::CloseDone),
                        is_press(HitAction::CloseDone),
                        &pal,
                    );
                    draw_button(
                        gfx,
                        launch_r,
                        "Launch Velum",
                        BtnVariant::Primary,
                        true,
                        is_hov(HitAction::LaunchNow),
                        is_press(HitAction::LaunchNow),
                        &pal,
                    );
                    next_hits.push(HitRegion {
                        rect: close_r,
                        action: HitAction::CloseDone,
                        cursor: CursorKind::Pointer,
                    });
                    next_hits.push(HitRegion {
                        rect: launch_r,
                        action: HitAction::LaunchNow,
                        cursor: CursorKind::Pointer,
                    });
                } else {
                    let close_w = 96.0;
                    let close_r = Rect::new(right_x - close_w, btn_y, close_w, btn_h);
                    draw_button(
                        gfx,
                        close_r,
                        "Close",
                        BtnVariant::Primary,
                        true,
                        is_hov(HitAction::CloseDone),
                        is_press(HitAction::CloseDone),
                        &pal,
                    );
                    next_hits.push(HitRegion {
                        rect: close_r,
                        action: HitAction::CloseDone,
                        cursor: CursorKind::Pointer,
                    });
                }
            }
            Screen::Error(_) => {
                let close_w = 86.0;
                let back_w = 82.0;
                let close_r = Rect::new(right_x - close_w, btn_y, close_w, btn_h);
                let back_r = Rect::new(close_r.x - 10.0 - back_w, btn_y, back_w, btn_h);
                draw_button(
                    gfx,
                    back_r,
                    "Back",
                    BtnVariant::Secondary,
                    true,
                    is_hov(HitAction::ErrorBack),
                    is_press(HitAction::ErrorBack),
                    &pal,
                );
                draw_button(
                    gfx,
                    close_r,
                    "Close",
                    BtnVariant::Ghost,
                    true,
                    is_hov(HitAction::CloseDone),
                    is_press(HitAction::CloseDone),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: back_r,
                    action: HitAction::ErrorBack,
                    cursor: CursorKind::Pointer,
                });
                next_hits.push(HitRegion {
                    rect: close_r,
                    action: HitAction::CloseDone,
                    cursor: CursorKind::Pointer,
                });
            }
        }

        gfx.stroke_rect(Rect::new(0.0, 0.0, w, h), pal.border_window, 1.0);
        gfx.end_draw();

        self.hits = next_hits;
    }
}

impl WindowHandler for SetupApp {
    fn on_event(&mut self, win: &Window, event: PlatformEvent) {
        const VK_RETURN: u16 = 0x0D;
        const VK_ESCAPE: u16 = 0x1B;

        match event {
            PlatformEvent::Resize { width, height, dpi } => {
                self.visible_size = win.client_size_dip();
                if let Some(ref mut gfx) = self.gfx {
                    gfx.resize(width, height, dpi);
                }
                if width > 0 && height > 0 {
                    self.render(win);
                }
            }
            PlatformEvent::DpiChanged { dpi } => {
                self.visible_size = win.client_size_dip();
                if let Some(ref mut gfx) = self.gfx {
                    let (cw, ch) = win.client_size_px();
                    gfx.resize(cw, ch, dpi);
                }
                let (cw, ch) = win.client_size_px();
                if cw > 0 && ch > 0 {
                    self.render(win);
                }
            }
            PlatformEvent::Wake => {
                self.drain_worker(win);
            }
            PlatformEvent::Paint => {
                self.drain_worker(win);
                self.render(win);
            }
            PlatformEvent::AnimTick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_anim_at).as_secs_f32().clamp(0.001, 0.05);
                self.last_anim_at = now;
                if matches!(self.screen, Screen::Working) {
                    let diff = self.target_progress - self.display_progress;
                    if diff.abs() > 0.001 {
                        let k = 1.0 - (-12.0 * dt).exp();
                        self.display_progress = (self.display_progress + diff * k).clamp(0.0, 1.0);
                    } else {
                        self.display_progress = self.target_progress;
                    }
                }
            }
            PlatformEvent::MouseMove { x, y, .. } => {
                let next = self.hit_at(x, y).filter(|a| *a != HitAction::CaptionDrag);
                if next != self.hovered_action {
                    self.hovered_action = next;
                    win.request_paint();
                }
            }
            PlatformEvent::MouseLeave => {
                if self.hovered_action.is_some() || self.pressed_action.is_some() {
                    self.hovered_action = None;
                    self.pressed_action = None;
                    win.request_paint();
                }
            }
            PlatformEvent::CaptureLost | PlatformEvent::NonClientClick => {
                if self.pressed_action.is_some() {
                    self.pressed_action = None;
                    win.request_paint();
                }
            }
            PlatformEvent::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            } => {
                self.hovered_action = self.hit_at(x, y).filter(|a| *a != HitAction::CaptionDrag);
                self.pressed_action = self.hovered_action;
                if self.pressed_action.is_some() {
                    win.set_capture();
                    win.request_paint();
                }
            }
            PlatformEvent::MouseUp {
                x,
                y,
                button: MouseButton::Left,
                ..
            } => {
                let prev_press = self.pressed_action.take();
                win.release_capture();
                let target = self.hit_at(x, y).filter(|a| *a != HitAction::CaptionDrag);
                self.hovered_action = target;
                if let (Some(p), Some(t)) = (prev_press, target) {
                    if p == t {
                        self.execute_action(win, t);
                        return;
                    }
                }
                if prev_press.is_some() {
                    win.request_paint();
                }
            }
            PlatformEvent::KeyDown { vk, .. } => {
                if vk == VK_ESCAPE {
                    if !matches!(self.screen, Screen::Working) {
                        win.close();
                    }
                } else if vk == VK_RETURN {
                    match self.screen {
                        Screen::ConfigureInstall => self.start_install(win),
                        Screen::ConfigureUninstall => self.start_uninstall(win),
                        Screen::Done => {
                            if !self.is_uninstall && self.installed_exe.is_some() {
                                self.execute_action(win, HitAction::LaunchNow);
                            } else {
                                win.close();
                            }
                        }
                        Screen::Error(_) => win.close(),
                        Screen::Working => {}
                    }
                }
            }
            PlatformEvent::CloseRequested => {
                if !matches!(self.screen, Screen::Working) {
                    win.destroy();
                }
            }
            _ => {}
        }
    }

    fn is_caption_area(&self, x: f32, y: f32) -> bool {
        self.hit_at(x, y) == Some(HitAction::CaptionDrag)
    }

    fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        self.hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(x, y))
            .map(|h| h.cursor)
            .unwrap_or(CursorKind::Arrow)
    }

    fn next_wakeup_ms(&self) -> Option<u32> {
        if matches!(self.screen, Screen::Working) {
            Some(16)
        } else {
            None
        }
    }

    fn before_vsync_frame(&self) {
        if let Some(ref gfx) = self.gfx {
            gfx.wait_frame_ready();
        }
    }

    fn has_waitable_frame(&self) -> bool {
        self.gfx.as_ref().is_some_and(|g| g.has_waitable_frame())
    }
}

fn draw_checkmark(gfx: &Renderer, rect: Rect, color: Color, stroke_w: f32) {
    let s = rect.w.min(rect.h);
    let x0 = rect.x + (rect.w - s) * 0.5;
    let y0 = rect.y + (rect.h - s) * 0.5;
    let ax = x0 + s * (2.5 / 12.0);
    let ay = y0 + s * (6.2 / 12.0);
    let bx = x0 + s * (4.8 / 12.0);
    let by = y0 + s * (8.5 / 12.0);
    let cx = x0 + s * (9.5 / 12.0);
    let cy = y0 + s * (3.5 / 12.0);
    gfx.draw_round_line(ax, ay, bx, by, color, stroke_w);
    gfx.draw_round_line(bx, by, cx, cy, color, stroke_w);
}

fn draw_checkbox(gfx: &Renderer, box_rect: Rect, checked: bool, hovered: bool, pal: &Palette) {
    if checked {
        gfx.fill_rounded_rect(box_rect, 4.0, Color::rgb(0xF4, 0xF4, 0xF5));
        draw_checkmark(
            gfx,
            box_rect.inset(2.0, 2.0),
            Color::rgb(0x18, 0x18, 0x1B),
            1.7,
        );
    } else {
        let stroke = if hovered {
            pal.border_focus
        } else {
            Color::rgba(255, 255, 255, 0.30)
        };
        gfx.stroke_rounded_rect(box_rect, 4.0, stroke, 1.0);
    }
}

fn draw_button(
    gfx: &Renderer,
    rect: Rect,
    label: &str,
    variant: BtnVariant,
    enabled: bool,
    hov: bool,
    pressed: bool,
    pal: &Palette,
) {
    if !enabled {
        gfx.fill_rounded_rect(rect, 6.0, Color::rgba(255, 255, 255, 0.05));
        gfx.stroke_rounded_rect(rect, 6.0, pal.border_subtle.with_alpha(0.6), 1.0);
        gfx.draw_text(
            label,
            rect,
            FontKey::Ui12,
            pal.text_dim.with_alpha(0.75),
            TextAlign::Center,
        );
        return;
    }

    match variant {
        BtnVariant::Primary => {
            let bg = if pressed {
                Color::rgb(0xD2, 0xD5, 0xDB)
            } else if hov {
                Color::rgb(0xE4, 0xE4, 0xE7)
            } else {
                Color::rgb(0xF4, 0xF4, 0xF5)
            };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(
                label,
                rect,
                FontKey::Ui12Medium,
                Color::rgb(0x18, 0x18, 0x1B),
                TextAlign::Center,
            );
        }
        BtnVariant::Secondary => {
            let bg = if pressed {
                Color::rgba(0x48, 0x4C, 0x54, 0.95)
            } else if hov {
                Color::rgba(0x3D, 0x40, 0x47, 0.85)
            } else {
                Color::rgba(0x32, 0x34, 0x3A, 0.58)
            };
            let fg = if hov || pressed {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.stroke_rounded_rect(rect, 6.0, pal.border_subtle, 1.0);
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        BtnVariant::Ghost => {
            if pressed {
                gfx.fill_rounded_rect(rect, 6.0, pal.bg_pressed);
            } else if hov {
                gfx.fill_rounded_rect(rect, 6.0, pal.bg_hover);
            }
            let fg = if hov || pressed {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        BtnVariant::Danger => {
            let bg = if pressed {
                Color::rgb(0xB9, 0x1C, 0x1C)
            } else if hov {
                theme::ACCENT_RED
            } else {
                Color::rgb(0xDC, 0x26, 0x26)
            };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(
                label,
                rect,
                FontKey::Ui12Medium,
                Color::rgb(0xFF, 0xFF, 0xFF),
                TextAlign::Center,
            );
        }
    }
}

fn parse_cli() -> (Option<(PathBuf, PathBuf)>, CliMode) {
    let mut args = std::env::args_os().skip(1);
    let mut pack_args: Option<(PathBuf, PathBuf)> = None;
    let mut mode = CliMode {
        uninstall: false,
        silent: false,
        remove_user_data: false,
        install_dir: None,
        payload_override: None,
    };

    while let Some(arg) = args.next() {
        let s = arg.to_string_lossy();
        match s.as_ref() {
            "--pack" => {
                let velum_exe = args.next().map(PathBuf::from);
                let out_exe = args.next().map(PathBuf::from);
                if let (Some(v), Some(o)) = (velum_exe, out_exe) {
                    pack_args = Some((v, o));
                } else {
                    eprintln!("Usage: --pack <velum_exe> <out_setup_exe>");
                    std::process::exit(1);
                }
            }
            "--uninstall" => mode.uninstall = true,
            "--silent" => mode.silent = true,
            "--remove-user-data" => mode.remove_user_data = true,
            "--install-dir" => {
                if let Some(p) = args.next() {
                    mode.install_dir = Some(PathBuf::from(p));
                }
            }
            "--payload" => {
                if let Some(p) = args.next() {
                    mode.payload_override = Some(PathBuf::from(p));
                }
            }
            other => {
                if let Some(v) = other.strip_prefix("--install-dir=") {
                    mode.install_dir = Some(PathBuf::from(v));
                } else if let Some(v) = other.strip_prefix("--payload=") {
                    mode.payload_override = Some(PathBuf::from(v));
                }
            }
        }
    }
    (pack_args, mode)
}

fn main() {
    let (pack_args, mode) = parse_cli();

    if let Some((velum_exe, out_exe)) = pack_args {
        let self_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed to resolve current executable: {e}");
                std::process::exit(1);
            }
        };
        match pack_installer_overlay(&self_exe, Path::new(&velum_exe), Path::new(&out_exe)) {
            Ok(bytes) => {
                println!("OK ({bytes} bytes): {}", out_exe.display());
                std::process::exit(0);
            }
            Err(err) => {
                eprintln!("Pack error: {err}");
                std::process::exit(1);
            }
        }
    }

    crash::init_crash_reporting("installer");

    if mode.silent {
        if mode.uninstall {
            let opts = UninstallOptions {
                install_dir: mode.install_dir.unwrap_or_else(default_install_dir),
                remove_user_data: mode.remove_user_data,
            };
            match run_uninstall(&opts, &mut |_| {}) {
                Ok(()) => {
                    println!("OK");
                    std::process::exit(0);
                }
                Err(err) => {
                    eprintln!("Uninstall error: {err}");
                    std::process::exit(1);
                }
            }
        } else {
            let opts = InstallOptions {
                install_dir: mode.install_dir.unwrap_or_else(default_install_dir),
                create_desktop_shortcut: true,
                create_start_menu_shortcut: true,
                replace_win_e: false,
                enable_spotlight_autostart: true,
                launch_after: false,
                payload_override: mode.payload_override,
            };
            match run_install(&opts, &mut |_| {}) {
                Ok(exe) => {
                    println!("OK: {}", exe.display());
                    std::process::exit(0);
                }
                Err(err) => {
                    eprintln!("Install error: {err}");
                    std::process::exit(1);
                }
            }
        }
    }

    let title = if mode.uninstall {
        "Velum Uninstall"
    } else {
        "Velum Setup"
    };
    platform::run_installer(title, 540, 456, move |win| SetupApp::new(win, mode));
}
