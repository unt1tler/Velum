#![windows_subsystem = "windows"]
#![allow(dead_code)]

use std::io::Write;
use std::path::PathBuf;

use velum::app::VelumApp;
use velum::{app, crash, fs, gfx, git, platform, spotlight, theme};

fn main() {
    let mut is_spotlight = false;
    let mut start_hidden = false;
    let mut new_window = false;
    let mut git_askpass = false;
    let mut git_seq_editor = false;
    let mut restore_explorer = false;
    let mut repair_integration = false;
    let mut force_onboarding = false;
    let mut launch_path: Option<PathBuf> = None;

    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--spotlight") => is_spotlight = true,
            Some("--hidden") => start_hidden = true,
            Some("--new-window") => new_window = true,
            Some("--velum-git-askpass") => git_askpass = true,
            Some("--velum-git-seq-editor") => git_seq_editor = true,
            Some("--restore-explorer") => restore_explorer = true,
            Some("--repair-integration") => repair_integration = true,
            Some("--onboarding") => force_onboarding = true,
            Some(s) if s.starts_with("--") => {}
            _ => {
                if !arg.is_empty() && launch_path.is_none() {
                    launch_path = Some(PathBuf::from(arg));
                }
            }
        }
    }

    if git_askpass {
        std::process::exit(git::run_askpass_cli());
    }
    if git_seq_editor {
        std::process::exit(git::run_seq_editor_cli());
    }
    if let Ok(secret) = std::env::var("VELUM_ASKPASS_SECRET") {
        println!("{secret}");
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    }
    if restore_explorer {
        let r1 = fs::ops::set_win_e_explorer_replaced(false);
        let r2 = platform::set_spotlight_autostart(false);
        if r1.is_ok() && r2.is_ok() {
            std::process::exit(0);
        }
        std::process::exit(1);
    }
    if repair_integration {
        let _ = fs::ops::repair_win_e_if_stale();
        std::process::exit(0);
    }

    if !is_spotlight {
        if new_window {
            if platform::send_new_window_to_existing_velum(launch_path.as_deref()) {
                return;
            }
        } else if let Some(ref path) = launch_path {
            let s = path.to_string_lossy();
            if !s.starts_with("velum://") && platform::send_path_to_existing_velum(path) {
                return;
            }
        } else if platform::send_new_window_to_existing_velum(None) {
            return;
        }
    }

    crash::init_crash_reporting(if is_spotlight { "spotlight" } else { "main" });

    if is_spotlight {
        spotlight::run_spotlight_app(start_hidden);
    } else {
        theme::AppSettings::prewarm_settings();
        gfx::prewarm_gfx();
        app::prewarm_startup();
        app::prewarm_icons();
        platform::set_force_onboarding(force_onboarding);
        platform::set_new_window_mode(new_window);
        platform::set_pending_launch_path(launch_path);
        app::prewarm_icons();
        platform::run_app("Velum", 1220, 760, VelumApp::new);
    }
}
