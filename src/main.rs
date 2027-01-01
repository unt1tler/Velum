#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod app;
mod fs;
mod ftp;
mod gfx;
mod git;
mod layout;
mod platform;
mod spotlight;
mod theme;

use std::io::Write;
use std::path::PathBuf;

use crate::app::VelumApp;

fn main() {
    let mut is_spotlight = false;
    let mut start_hidden = false;
    let mut new_window = false;
    let mut git_askpass = false;
    let mut git_seq_editor = false;
    let mut launch_path: Option<PathBuf> = None;

    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--spotlight") => is_spotlight = true,
            Some("--hidden") => start_hidden = true,
            Some("--new-window") => new_window = true,
            Some("--velum-git-askpass") => git_askpass = true,
            Some("--velum-git-seq-editor") => git_seq_editor = true,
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

    if is_spotlight {
        spotlight::run_spotlight_app(start_hidden);
    } else {
        if !new_window {
            if let Some(ref path) = launch_path {
                let s = path.to_string_lossy();
                if !s.starts_with("velum://") && platform::send_path_to_existing_velum(path) {
                    return;
                }
            }
        }
        platform::set_pending_launch_path(launch_path);
        app::prewarm_startup();
        gfx::prewarm_gfx();
        platform::run_app("Velum", 1220, 760, VelumApp::new);
    }
}
