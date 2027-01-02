#![windows_subsystem = "windows"]

use std::path::{Path, PathBuf};
use std::time::Instant;

use crossbeam_channel::{Receiver, unbounded};

use velum::crash;
use velum::gfx::{FontKey, Rect, Renderer, TextAlign};
use velum::installer::{
    InstallOptions, InstallProgress, UninstallOptions, apply_install_integrations,
    default_install_dir, install_files_step, launch_installed_velum, pack_installer_overlay,
    pick_install_folder, run_install, run_uninstall,
};
use velum::platform::{
    self, CursorKind, MouseButton, PlatformEvent, Window, WindowHandler, post_wake,
};
use velum::theme::{self, Color, Palette};

const TITLEBAR_H: f32 = 36.0;
const WIN_CTRL_W: f32 = 42.0;
const PAD_X: f32 = 36.0;

#[derive(Clone)]
struct CliMode {
    uninstall: bool,
    silent: bool,
    remove_user_data: bool,
    install_dir: Option<PathBuf>,
    payload_override: Option<PathBuf>,
}

enum Screen {
    Step1Location,
    Step2Toggles,
    Step3Done,
    UninstallConfirm,
    Uninstalling,
    UninstallDone,
    Error(String),
}

enum WorkerMsg {
    Progress(InstallProgress),
    FilesDone(Result<(PathBuf, PathBuf), String>),
    UninstallDone(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitAction {
    CaptionDrag,
    WinMinimize,
    WinClose,
    BrowseDir,
    BeginInstall,
    FinishOptions,
    ToggleSpotlight,
    ToggleWinE,
    ToggleShortcuts,
    ToggleLaunchAfter,
    LaunchNow,
    CloseDone,
    ToggleRemoveUserData,
    StartUninstall,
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
    files_ready: Option<(PathBuf, PathBuf)>,
    pending_finish: bool,
    files_in_flight: bool,
    display_progress: f32,
    target_progress: f32,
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
            Screen::UninstallConfirm
        } else {
            Screen::Step1Location
        };
        Self {
            gfx,
            pal: Palette::dark_mica(),
            is_uninstall: cli.uninstall,
            screen,
            install_opts,
            uninstall_opts,
            files_ready: None,
            pending_finish: false,
            files_in_flight: false,
            display_progress: 0.0,
            target_progress: 0.0,
            last_anim_at: Instant::now(),
            worker_rx: None,
            hits: Vec::with_capacity(16),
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

    fn begin_file_install(&mut self, win: &Window) {
        self.screen = Screen::Step2Toggles;
        self.files_ready = None;
        self.pending_finish = false;
        self.files_in_flight = true;
        self.display_progress = 0.05;
        self.target_progress = 0.08;
        self.last_anim_at = Instant::now();
        self.hovered_action = None;
        self.pressed_action = None;

        let dir = self.install_opts.install_dir.clone();
        let payload = self.install_opts.payload_override.clone();
        let (tx, rx) = unbounded();
        self.worker_rx = Some(rx);
        std::thread::spawn(move || {
            let mut on_progress = |p: InstallProgress| {
                let _ = tx.send(WorkerMsg::Progress(p));
                post_wake();
            };
            let res = install_files_step(&dir, payload.as_deref(), &mut on_progress);
            let _ = tx.send(WorkerMsg::FilesDone(res));
            post_wake();
        });
        win.request_paint();
    }

    fn finalize_install(&mut self, win: &Window) {
        let Some((ref velum_exe, ref uninst_exe)) = self.files_ready else {
            self.pending_finish = true;
            win.request_paint();
            return;
        };
        let mut noop = |_: InstallProgress| {};
        match apply_install_integrations(&self.install_opts, velum_exe, uninst_exe, &mut noop) {
            Ok(()) => {
                self.pending_finish = false;
                if self.install_opts.launch_after {
                    let _ = launch_installed_velum(velum_exe);
                }
                self.screen = Screen::Step3Done;
            }
            Err(err) => {
                self.pending_finish = false;
                self.screen = Screen::Error(err);
            }
        }
        self.hovered_action = None;
        self.pressed_action = None;
        win.request_paint();
    }

    fn start_uninstall(&mut self, win: &Window) {
        self.screen = Screen::Uninstalling;
        self.files_in_flight = true;
        self.display_progress = 0.05;
        self.target_progress = 0.08;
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
        let mut clear_rx = false;
        let mut try_finalize = false;

        while let Ok(msg) = rx.try_recv() {
            changed = true;
            match msg {
                WorkerMsg::Progress(p) => {
                    self.target_progress = p.fraction.clamp(0.0, 1.0);
                }
                WorkerMsg::FilesDone(Ok(paths)) => {
                    self.target_progress = 1.0;
                    self.display_progress = 1.0;
                    self.files_in_flight = false;
                    self.files_ready = Some(paths);
                    clear_rx = true;
                    if self.pending_finish {
                        try_finalize = true;
                    }
                }
                WorkerMsg::FilesDone(Err(err)) => {
                    self.files_in_flight = false;
                    self.pending_finish = false;
                    self.screen = Screen::Error(err);
                    clear_rx = true;
                }
                WorkerMsg::UninstallDone(Ok(())) => {
                    self.target_progress = 1.0;
                    self.display_progress = 1.0;
                    self.files_in_flight = false;
                    self.screen = Screen::UninstallDone;
                    clear_rx = true;
                }
                WorkerMsg::UninstallDone(Err(err)) => {
                    self.files_in_flight = false;
                    self.screen = Screen::Error(err);
                    clear_rx = true;
                }
            }
        }
        if clear_rx {
            self.worker_rx = None;
        }
        if try_finalize {
            self.finalize_install(win);
            return;
        }
        if changed {
            win.request_paint();
        }
    }

    fn execute_action(&mut self, win: &Window, action: HitAction) {
        match action {
            HitAction::CaptionDrag => {}
            HitAction::WinMinimize => win.minimize(),
            HitAction::WinClose | HitAction::CloseDone => {
                if !matches!(self.screen, Screen::Uninstalling) {
                    win.close();
                }
            }
            HitAction::BrowseDir => {
                if let Some(picked) = pick_install_folder(win.hwnd, &self.install_opts.install_dir) {
                    self.install_opts.install_dir = picked;
                    win.request_paint();
                }
            }
            HitAction::BeginInstall => {
                if matches!(self.screen, Screen::Step1Location) {
                    self.begin_file_install(win);
                }
            }
            HitAction::FinishOptions => {
                if matches!(self.screen, Screen::Step2Toggles) {
                    self.finalize_install(win);
                }
            }
            HitAction::ToggleSpotlight => {
                self.install_opts.enable_spotlight_autostart =
                    !self.install_opts.enable_spotlight_autostart;
                win.request_paint();
            }
            HitAction::ToggleWinE => {
                self.install_opts.replace_win_e = !self.install_opts.replace_win_e;
                win.request_paint();
            }
            HitAction::ToggleShortcuts => {
                let next = !(self.install_opts.create_desktop_shortcut
                    && self.install_opts.create_start_menu_shortcut);
                self.install_opts.create_desktop_shortcut = next;
                self.install_opts.create_start_menu_shortcut = next;
                win.request_paint();
            }
            HitAction::ToggleLaunchAfter => {
                self.install_opts.launch_after = !self.install_opts.launch_after;
                win.request_paint();
            }
            HitAction::LaunchNow => {
                let exe = self
                    .files_ready
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .unwrap_or_else(|| self.install_opts.install_dir.join("velum.exe"));
                let _ = launch_installed_velum(&exe);
                win.close();
            }
            HitAction::ToggleRemoveUserData => {
                self.uninstall_opts.remove_user_data = !self.uninstall_opts.remove_user_data;
                win.request_paint();
            }
            HitAction::StartUninstall => {
                if matches!(self.screen, Screen::UninstallConfirm) {
                    self.start_uninstall(win);
                }
            }
            HitAction::ErrorBack => {
                self.screen = if self.is_uninstall {
                    Screen::UninstallConfirm
                } else {
                    Screen::Step1Location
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
        let busy = matches!(self.screen, Screen::Uninstalling)
            || (matches!(self.screen, Screen::Step2Toggles) && self.pending_finish);
        let shortcuts_on = self.install_opts.create_desktop_shortcut
            && self.install_opts.create_start_menu_shortcut;
        let win_e_on = self.install_opts.replace_win_e;
        let spotlight_on = self.install_opts.enable_spotlight_autostart;
        let launch_after_on = self.install_opts.launch_after;
        let remove_user_data = self.uninstall_opts.remove_user_data;
        let install_dir_str = self.install_opts.install_dir.to_string_lossy().into_owned();
        let uninstall_dir_str = self.uninstall_opts.install_dir.to_string_lossy().into_owned();
        let display_progress = self.display_progress.clamp(0.0, 1.0);
        let files_in_flight = self.files_in_flight;
        let hovered_action = self.hovered_action;
        let pressed_action = self.pressed_action;

        let mut next_hits: Vec<HitRegion> = Vec::with_capacity(16);
        let is_hov = |act: HitAction| hovered_action == Some(act);
        let is_press = |act: HitAction| pressed_action == Some(act) && hovered_action == Some(act);

        let Some(ref mut gfx) = self.gfx else {
            return;
        };

        gfx.begin_draw(pal.bg_main);

        let drag_w = (w - WIN_CTRL_W * 2.0).max(0.0);
        next_hits.push(HitRegion {
            rect: Rect::new(0.0, 0.0, drag_w, TITLEBAR_H),
            action: HitAction::CaptionDrag,
            cursor: CursorKind::Arrow,
        });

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
            if min_hov || min_press { pal.text_primary } else { pal.text_muted },
            TextAlign::Center,
        );
        next_hits.push(HitRegion {
            rect: min_r,
            action: HitAction::WinMinimize,
            cursor: CursorKind::Pointer,
        });

        let close_r = Rect::new(w - WIN_CTRL_W, 0.0, WIN_CTRL_W, TITLEBAR_H);
        let close_enabled = !matches!(self.screen, Screen::Uninstalling);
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

        let inner_w = (w - PAD_X * 2.0).max(200.0);

        match &self.screen {
            Screen::Step1Location => {
                let logo_sz = 46.0;
                gfx.draw_velum_logo(
                    Rect::new((w - logo_sz) * 0.5, 58.0, logo_sz, logo_sz),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                );
                gfx.draw_text(
                    "Velum",
                    Rect::new(PAD_X, 114.0, inner_w, 28.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );

                gfx.draw_text(
                    "Install location",
                    Rect::new(PAD_X, 174.0, inner_w, 16.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );

                let box_r = Rect::new(PAD_X, 194.0, inner_w, 31.0);
                gfx.fill_rounded_rect(box_r, 6.0, pal.bg_input);
                gfx.stroke_rounded_rect(box_r, 6.0, pal.border_subtle, 1.0);

                let browse_w = 56.0;
                let browse_r = Rect::new(
                    box_r.x + box_r.w - browse_w - 4.0,
                    box_r.y + 4.0,
                    browse_w,
                    23.0,
                );
                let path_w = (browse_r.x - (box_r.x + 10.0) - 8.0).max(40.0);
                gfx.draw_text(
                    &install_dir_str,
                    Rect::new(box_r.x + 10.0, box_r.y, path_w, box_r.h),
                    FontKey::Mono115,
                    pal.text_primary,
                    TextAlign::Left,
                );
                draw_button(
                    gfx,
                    browse_r,
                    "Browse",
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

                let btn_r = Rect::new(PAD_X, 240.0, inner_w, 30.0);
                draw_button(
                    gfx,
                    btn_r,
                    "Install",
                    BtnVariant::Primary,
                    true,
                    is_hov(HitAction::BeginInstall),
                    is_press(HitAction::BeginInstall),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: btn_r,
                    action: HitAction::BeginInstall,
                    cursor: CursorKind::Pointer,
                });
            }
            Screen::Step2Toggles => {
                gfx.draw_text(
                    "Preferences",
                    Rect::new(PAD_X, 46.0, inner_w, 22.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Left,
                );
                gfx.draw_text(
                    "Choose optional Windows integrations",
                    Rect::new(PAD_X, 70.0, inner_w, 16.0),
                    FontKey::Ui115,
                    pal.text_muted,
                    TextAlign::Left,
                );

                let rows = [
                    ("Enable Global Spotlight", spotlight_on, HitAction::ToggleSpotlight),
                    ("Replace File Explorer (Win + E)", win_e_on, HitAction::ToggleWinE),
                    ("Create Start Menu & Desktop shortcuts", shortcuts_on, HitAction::ToggleShortcuts),
                    ("Launch Velum when finished", launch_after_on, HitAction::ToggleLaunchAfter),
                ];
                let row_h = 42.0;
                let list_y = 100.0;
                let list_r = Rect::new(PAD_X, list_y, inner_w, row_h * rows.len() as f32);
                gfx.fill_rounded_rect(list_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(list_r, 8.0, pal.border_subtle, 1.0);

                for (i, (label, checked, act)) in rows.into_iter().enumerate() {
                    let ry = list_y + i as f32 * row_h;
                    let rr = Rect::new(PAD_X, ry, inner_w, row_h);
                    if i > 0 {
                        gfx.draw_line(
                            PAD_X + 1.0,
                            ry,
                            PAD_X + inner_w - 1.0,
                            ry,
                            pal.border_subtle,
                            1.0,
                        );
                    }
                    let hov = is_hov(act);
                    let press = is_press(act);
                    if press {
                        gfx.fill_rounded_rect(rr.inset(2.0, 2.0), 6.0, pal.bg_pressed);
                    } else if hov {
                        gfx.fill_rounded_rect(rr.inset(2.0, 2.0), 6.0, pal.bg_hover);
                    }
                    let cb_r = Rect::new(PAD_X + 14.0, ry + (row_h - 15.0) * 0.5, 15.0, 15.0);
                    draw_checkbox(gfx, cb_r, checked, hov || press, &pal);
                    gfx.draw_text(
                        label,
                        Rect::new(PAD_X + 39.0, ry, inner_w - 52.0, row_h),
                        FontKey::Ui12,
                        pal.text_primary,
                        TextAlign::Left,
                    );
                    next_hits.push(HitRegion {
                        rect: rr,
                        action: act,
                        cursor: CursorKind::Pointer,
                    });
                }

                let btn_r = Rect::new(PAD_X, 294.0, inner_w, 30.0);
                let btn_lbl = if busy { "Installing..." } else { "Continue" };
                draw_button(
                    gfx,
                    btn_r,
                    btn_lbl,
                    BtnVariant::Primary,
                    !busy,
                    !busy && is_hov(HitAction::FinishOptions),
                    !busy && is_press(HitAction::FinishOptions),
                    &pal,
                );
                if !busy {
                    next_hits.push(HitRegion {
                        rect: btn_r,
                        action: HitAction::FinishOptions,
                        cursor: CursorKind::Pointer,
                    });
                }

                if files_in_flight {
                    let bar_w = (w * display_progress).clamp(12.0, w);
                    gfx.fill_rect(Rect::new(0.0, h - 2.5, w, 2.5), Color::rgba(255, 255, 255, 0.06));
                    gfx.fill_rect(Rect::new(0.0, h - 2.5, bar_w, 2.5), Color::rgb(0xF4, 0xF4, 0xF5));
                }
            }
            Screen::Step3Done => {
                let cx = w * 0.5;
                let cy = 96.0;
                gfx.fill_ellipse(cx, cy, 24.0, 24.0, Color::rgba(255, 255, 255, 0.08));
                gfx.stroke_ellipse(cx, cy, 24.0, 24.0, Color::rgba(255, 255, 255, 0.20), 1.2);
                draw_checkmark(
                    gfx,
                    Rect::new(cx - 10.0, cy - 10.0, 20.0, 20.0),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                    2.0,
                );

                gfx.draw_text(
                    "Successfully installed",
                    Rect::new(PAD_X, 136.0, inner_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );
                gfx.draw_text(
                    &install_dir_str,
                    Rect::new(PAD_X, 164.0, inner_w, 18.0),
                    FontKey::Mono11,
                    pal.text_muted,
                    TextAlign::Center,
                );

                let launch_r = Rect::new(PAD_X, 226.0, inner_w, 30.0);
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
                    rect: launch_r,
                    action: HitAction::LaunchNow,
                    cursor: CursorKind::Pointer,
                });

                let close_r = Rect::new(PAD_X, 264.0, inner_w, 28.0);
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
                    rect: close_r,
                    action: HitAction::CloseDone,
                    cursor: CursorKind::Pointer,
                });
            }
            Screen::UninstallConfirm => {
                gfx.draw_velum_logo(
                    Rect::new((w - 38.0) * 0.5, 52.0, 38.0, 38.0),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                );
                gfx.draw_text(
                    "Uninstall Velum",
                    Rect::new(PAD_X, 102.0, inner_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );
                gfx.draw_text(
                    &uninstall_dir_str,
                    Rect::new(PAD_X, 128.0, inner_w, 18.0),
                    FontKey::Mono11,
                    pal.text_muted,
                    TextAlign::Center,
                );

                let opt_r = Rect::new(PAD_X, 168.0, inner_w, 46.0);
                gfx.fill_rounded_rect(opt_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(opt_r, 8.0, pal.border_subtle, 1.0);
                let hov = is_hov(HitAction::ToggleRemoveUserData);
                let press = is_press(HitAction::ToggleRemoveUserData);
                if press {
                    gfx.fill_rounded_rect(opt_r.inset(2.0, 2.0), 6.0, pal.bg_pressed);
                } else if hov {
                    gfx.fill_rounded_rect(opt_r.inset(2.0, 2.0), 6.0, pal.bg_hover);
                }
                let cb_r = Rect::new(opt_r.x + 14.0, opt_r.y + (opt_r.h - 15.0) * 0.5, 15.0, 15.0);
                draw_checkbox(gfx, cb_r, remove_user_data, hov || press, &pal);
                gfx.draw_text(
                    "Also delete settings and crash logs",
                    Rect::new(opt_r.x + 39.0, opt_r.y, opt_r.w - 52.0, opt_r.h),
                    FontKey::Ui12,
                    pal.text_primary,
                    TextAlign::Left,
                );
                next_hits.push(HitRegion {
                    rect: opt_r,
                    action: HitAction::ToggleRemoveUserData,
                    cursor: CursorKind::Pointer,
                });

                let uninst_r = Rect::new(PAD_X, 240.0, inner_w, 30.0);
                draw_button(
                    gfx,
                    uninst_r,
                    "Uninstall",
                    BtnVariant::Danger,
                    true,
                    is_hov(HitAction::StartUninstall),
                    is_press(HitAction::StartUninstall),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: uninst_r,
                    action: HitAction::StartUninstall,
                    cursor: CursorKind::Pointer,
                });

                let cancel_r = Rect::new(PAD_X, 278.0, inner_w, 28.0);
                draw_button(
                    gfx,
                    cancel_r,
                    "Cancel",
                    BtnVariant::Ghost,
                    true,
                    is_hov(HitAction::CloseDone),
                    is_press(HitAction::CloseDone),
                    &pal,
                );
                next_hits.push(HitRegion {
                    rect: cancel_r,
                    action: HitAction::CloseDone,
                    cursor: CursorKind::Pointer,
                });
            }
            Screen::Uninstalling => {
                gfx.draw_velum_logo(
                    Rect::new((w - 40.0) * 0.5, 112.0, 40.0, 40.0),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                );
                gfx.draw_text(
                    "Removing Velum...",
                    Rect::new(PAD_X, 166.0, inner_w, 22.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );
                let track_r = Rect::new(PAD_X + 32.0, 206.0, inner_w - 64.0, 4.0);
                gfx.fill_rounded_rect(track_r, 2.0, Color::rgba(255, 255, 255, 0.08));
                let fill_w = (track_r.w * display_progress).clamp(8.0, track_r.w);
                gfx.fill_rounded_rect(Rect::new(track_r.x, track_r.y, fill_w, track_r.h), 2.0, Color::rgb(0xF4, 0xF4, 0xF5));
            }
            Screen::UninstallDone => {
                let cx = w * 0.5;
                let cy = 114.0;
                gfx.fill_ellipse(cx, cy, 24.0, 24.0, Color::rgba(255, 255, 255, 0.08));
                gfx.stroke_ellipse(cx, cy, 24.0, 24.0, Color::rgba(255, 255, 255, 0.20), 1.2);
                draw_checkmark(
                    gfx,
                    Rect::new(cx - 10.0, cy - 10.0, 20.0, 20.0),
                    Color::rgb(0xF4, 0xF4, 0xF5),
                    2.0,
                );
                gfx.draw_text(
                    "Successfully uninstalled",
                    Rect::new(PAD_X, 154.0, inner_w, 24.0),
                    FontKey::Ui14Semi,
                    pal.text_primary,
                    TextAlign::Center,
                );
                let close_r = Rect::new(PAD_X, 238.0, inner_w, 30.0);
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
            Screen::Error(err_msg) => {
                gfx.draw_text(
                    if is_uninstall { "Uninstall failed" } else { "Installation failed" },
                    Rect::new(PAD_X, 62.0, inner_w, 24.0),
                    FontKey::Ui14Semi,
                    theme::ACCENT_RED,
                    TextAlign::Center,
                );
                let err_r = Rect::new(PAD_X, 102.0, inner_w, 134.0);
                gfx.fill_rounded_rect(err_r, 8.0, pal.bg_grid_card);
                gfx.stroke_rounded_rect(err_r, 8.0, theme::ACCENT_RED.with_alpha(0.35), 1.0);
                gfx.draw_text_wrapped(err_msg, err_r.inset(12.0, 10.0), FontKey::Ui12, pal.text_body);

                let back_r = Rect::new(PAD_X, 256.0, inner_w, 30.0);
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
                next_hits.push(HitRegion {
                    rect: back_r,
                    action: HitAction::ErrorBack,
                    cursor: CursorKind::Pointer,
                });

                let close_r = Rect::new(PAD_X, 298.0, inner_w, 30.0);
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
                if self.files_in_flight {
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
                    if !matches!(self.screen, Screen::Uninstalling) {
                        win.close();
                    }
                } else if vk == VK_RETURN {
                    match self.screen {
                        Screen::Step1Location => self.begin_file_install(win),
                        Screen::Step2Toggles => self.finalize_install(win),
                        Screen::Step3Done => self.execute_action(win, HitAction::LaunchNow),
                        Screen::UninstallConfirm => self.start_uninstall(win),
                        Screen::UninstallDone | Screen::Error(_) => win.close(),
                        Screen::Uninstalling => {}
                    }
                }
            }
            PlatformEvent::CloseRequested => {
                if !matches!(self.screen, Screen::Uninstalling) {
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
        if self.files_in_flight {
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
            1.6,
        );
    } else {
        let stroke = if hovered {
            pal.border_focus
        } else {
            Color::rgba(255, 255, 255, 0.28)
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
    hovered: bool,
    pressed: bool,
    pal: &Palette,
) {
    if !enabled {
        gfx.fill_rounded_rect(rect, 6.0, Color::rgba(255, 255, 255, 0.05));
        gfx.stroke_rounded_rect(rect, 6.0, pal.border_subtle, 1.0);
        gfx.draw_text(
            label,
            rect,
            FontKey::Ui12,
            pal.text_dim.with_alpha(0.70),
            TextAlign::Center,
        );
        return;
    }

    match variant {
        BtnVariant::Primary => {
            let bg = if pressed {
                Color::rgb(0xD4, 0xD4, 0xD8)
            } else if hovered {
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
                Color::rgba(0x48, 0x4C, 0x54, 0.92)
            } else if hovered {
                Color::rgba(0x3D, 0x40, 0x47, 0.85)
            } else {
                Color::rgba(255, 255, 255, 0.06)
            };
            let fg = if hovered || pressed {
                pal.text_primary
            } else {
                pal.text_body
            };
            gfx.fill_rounded_rect(rect, 6.0, bg);
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        BtnVariant::Ghost => {
            if pressed {
                gfx.fill_rounded_rect(rect, 6.0, pal.bg_pressed);
            } else if hovered {
                gfx.fill_rounded_rect(rect, 6.0, pal.bg_hover);
            }
            let fg = if hovered || pressed {
                pal.text_primary
            } else {
                pal.text_muted
            };
            gfx.draw_text(label, rect, FontKey::Ui12, fg, TextAlign::Center);
        }
        BtnVariant::Danger => {
            let bg = if pressed {
                Color::rgb(0xB9, 0x1C, 0x1C)
            } else if hovered {
                Color::rgb(0xEF, 0x44, 0x44)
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

fn parse_cli() -> (Option<(String, String)>, CliMode) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pack_args = None;
    let mut mode = CliMode {
        uninstall: false,
        silent: false,
        remove_user_data: false,
        install_dir: None,
        payload_override: None,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pack" => {
                if i + 2 < args.len() {
                    pack_args = Some((args[i + 1].clone(), args[i + 2].clone()));
                    i += 2;
                }
            }
            "--uninstall" => mode.uninstall = true,
            "--silent" => mode.silent = true,
            "--remove-user-data" => mode.remove_user_data = true,
            "--install-dir" => {
                if let Some(p) = args.get(i + 1) {
                    i += 1;
                    mode.install_dir = Some(PathBuf::from(p));
                }
            }
            "--payload" => {
                if let Some(p) = args.get(i + 1) {
                    i += 1;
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
        i += 1;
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
                println!("OK ({bytes} bytes): {out_exe}");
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
    platform::run_installer(title, 420, 360, move |win| SetupApp::new(win, mode));
}
