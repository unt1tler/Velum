#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod app;
mod fs;
mod ftp;
mod gfx;
mod git;
mod layout;
mod platform;
mod theme;

use crate::app::VelumApp;

fn main() {
    platform::run_app("Velum", 1220, 760, VelumApp::new);
}
