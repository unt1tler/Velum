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

use crate::app::VelumApp;

fn main() {
    let mut is_spotlight = false;
    let mut start_hidden = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--spotlight" => is_spotlight = true,
            "--hidden" => start_hidden = true,
            _ => {}
        }
    }
    if is_spotlight {
        spotlight::run_spotlight_app(start_hidden);
    } else {
        app::prewarm_startup();
        gfx::prewarm_gfx();
        platform::run_app("Velum", 1220, 760, VelumApp::new);
    }
}
