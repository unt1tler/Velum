use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::app::state::{GroupBy, SortBy, ViewMode};

#[derive(Clone, Copy, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a.clamp(0.0, 1.0),
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 1.0)
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }
}

pub const TRANSPARENT: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub is_dark: bool,
    pub bg_sidebar: Color,
    pub bg_tab_bar: Color,
    pub bg_main: Color,
    pub bg_toolbar: Color,
    pub bg_subtoolbar: Color,
    pub bg_tab_active: Color,
    pub bg_status_bar: Color,
    pub bg_menu: Color,
    pub bg_input: Color,
    pub bg_input_focus: Color,
    pub bg_hover: Color,
    pub bg_pressed: Color,
    pub bg_nav_active: Color,
    pub bg_selected: Color,
    pub bg_grid_card: Color,
    pub bg_grid_selected: Color,
    pub bg_toast: Color,
    pub bg_modal_backdrop: Color,
    pub border_subtle: Color,
    pub border_row: Color,
    pub border_menu: Color,
    pub border_selected: Color,
    pub border_focus: Color,
    pub border_window: Color,
    pub text_primary: Color,
    pub text_body: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub text_dim: Color,
    pub scrollbar_thumb: Color,
    pub selection_fill: Color,
    pub shadow: Color,
}

impl Palette {
    pub const fn light_mica() -> Self {
        Self {
            is_dark: false,
            bg_sidebar: Color::rgba(244, 245, 247, 0.78),
            bg_tab_bar: Color::rgba(238, 240, 243, 0.76),
            bg_main: Color::rgb(0xff, 0xff, 0xff),
            bg_toolbar: Color::rgb(0xff, 0xff, 0xff),
            bg_subtoolbar: Color::rgb(0xff, 0xff, 0xff),
            bg_tab_active: Color::rgb(0xff, 0xff, 0xff),
            bg_status_bar: Color::rgb(0xf9, 0xf9, 0xfb),
            bg_menu: Color::rgb(0xff, 0xff, 0xff),
            bg_input: Color::rgba(0, 0, 0, 0.045),
            bg_input_focus: Color::rgb(0xff, 0xff, 0xff),
            bg_hover: Color::rgba(0, 0, 0, 0.042),
            bg_pressed: Color::rgba(0, 0, 0, 0.095),
            bg_nav_active: Color::rgba(0, 0, 0, 0.095),
            bg_selected: Color::rgba(0, 0, 0, 0.12),
            bg_grid_card: Color::rgba(0, 0, 0, 0.025),
            bg_grid_selected: Color::rgba(0, 0, 0, 0.12),
            bg_toast: Color::rgb(0xff, 0xff, 0xff),
            bg_modal_backdrop: Color::rgba(0, 0, 0, 0.28),
            border_subtle: Color::rgba(0, 0, 0, 0.085),
            border_row: Color::rgba(0, 0, 0, 0.032),
            border_menu: Color::rgba(0, 0, 0, 0.12),
            border_selected: Color::rgba(0, 0, 0, 0.28),
            border_focus: Color::rgba(0, 0, 0, 0.36),
            border_window: Color::rgba(0, 0, 0, 0.12),
            text_primary: Color::rgb(0x18, 0x18, 0x1b),
            text_body: Color::rgb(0x27, 0x27, 0x2a),
            text_secondary: Color::rgb(0x52, 0x52, 0x5b),
            text_muted: Color::rgb(0x71, 0x71, 0x7a),
            text_dim: Color::rgb(0x6e, 0x6e, 0x77),
            scrollbar_thumb: Color::rgba(0, 0, 0, 0.18),
            selection_fill: Color::rgba(0, 0, 0, 0.14),
            shadow: Color::rgba(0, 0, 0, 0.14),
        }
    }

    pub const fn dark_mica() -> Self {
        Self {
            is_dark: true,
            bg_sidebar: Color::rgba(30, 30, 34, 0.72),
            bg_tab_bar: Color::rgba(24, 24, 28, 0.70),
            bg_main: Color::rgb(0x20, 0x20, 0x24),
            bg_toolbar: Color::rgb(0x20, 0x20, 0x24),
            bg_subtoolbar: Color::rgb(0x20, 0x20, 0x24),
            bg_tab_active: Color::rgb(0x20, 0x20, 0x24),
            bg_status_bar: Color::rgb(0x1b, 0x1b, 0x1f),
            bg_menu: Color::rgb(0x28, 0x28, 0x2d),
            bg_input: Color::rgba(255, 255, 255, 0.065),
            bg_input_focus: Color::rgba(255, 255, 255, 0.10),
            bg_hover: Color::rgba(255, 255, 255, 0.055),
            bg_pressed: Color::rgba(255, 255, 255, 0.115),
            bg_nav_active: Color::rgba(255, 255, 255, 0.095),
            bg_selected: Color::rgba(255, 255, 255, 0.12),
            bg_grid_card: Color::rgba(255, 255, 255, 0.035),
            bg_grid_selected: Color::rgba(255, 255, 255, 0.12),
            bg_toast: Color::rgb(0x28, 0x28, 0x2e),
            bg_modal_backdrop: Color::rgba(0, 0, 0, 0.45),
            border_subtle: Color::rgba(255, 255, 255, 0.075),
            border_row: Color::rgba(255, 255, 255, 0.032),
            border_menu: Color::rgba(255, 255, 255, 0.12),
            border_selected: Color::rgba(255, 255, 255, 0.24),
            border_focus: Color::rgba(255, 255, 255, 0.42),
            border_window: Color::rgba(255, 255, 255, 0.10),
            text_primary: Color::rgb(0xf4, 0xf4, 0xf5),
            text_body: Color::rgb(0xe4, 0xe4, 0xe7),
            text_secondary: Color::rgb(0xa1, 0xa1, 0xaa),
            text_muted: Color::rgb(0x71, 0x71, 0x7a),
            text_dim: Color::rgb(0x8e, 0x8e, 0x98),
            scrollbar_thumb: Color::rgba(255, 255, 255, 0.18),
            selection_fill: Color::rgba(255, 255, 255, 0.20),
            shadow: Color::rgba(0, 0, 0, 0.45),
        }
    }

    pub fn with_selection_accent(mut self, accent: SelectionAccent) -> Self {
        let (r, g, b) = accent.rgb();
        let is_near_white = r >= 235 && g >= 235 && b >= 235;
        let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
        if matches!(accent, SelectionAccent::White) || is_near_white || (!self.is_dark && luma >= 215.0) {
            if self.is_dark {
                self.bg_selected = Color::rgba(255, 255, 255, 0.12);
                self.bg_grid_selected = Color::rgba(255, 255, 255, 0.12);
                self.border_selected = Color::rgba(255, 255, 255, 0.24);
                self.border_focus = Color::rgba(255, 255, 255, 0.42);
                self.selection_fill = Color::rgba(255, 255, 255, 0.20);
            } else {
                self.bg_selected = Color::rgba(0, 0, 0, 0.12);
                self.bg_grid_selected = Color::rgba(0, 0, 0, 0.12);
                self.border_selected = Color::rgba(0, 0, 0, 0.28);
                self.border_focus = Color::rgba(0, 0, 0, 0.42);
                self.selection_fill = Color::rgba(0, 0, 0, 0.16);
            }
        } else if self.is_dark {
            self.bg_selected = Color::rgba(r, g, b, 0.22);
            self.bg_grid_selected = Color::rgba(r, g, b, 0.20);
            self.border_selected = Color::rgba(r, g, b, 0.46);
            self.border_focus = Color::rgba(r, g, b, 0.72);
            self.selection_fill = Color::rgba(r, g, b, 0.28);
        } else {
            self.bg_selected = Color::rgba(r, g, b, 0.22);
            self.bg_grid_selected = Color::rgba(r, g, b, 0.20);
            self.border_selected = Color::rgba(r, g, b, 0.48);
            self.border_focus = Color::rgba(r, g, b, 0.72);
            self.selection_fill = Color::rgba(r, g, b, 0.26);
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionAccent {
    White,
    Silver,
    Blue,
    Cyan,
    Purple,
    Green,
    Amber,
    Custom(u8, u8, u8),
}

impl SelectionAccent {
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::White => (255, 255, 255),
            Self::Silver => (161, 161, 170),
            Self::Blue => (10, 132, 255),
            Self::Cyan => (6, 182, 212),
            Self::Purple => (168, 85, 247),
            Self::Green => (34, 197, 94),
            Self::Amber => (245, 158, 11),
            Self::Custom(r, g, b) => (r, g, b),
        }
    }

    pub fn swatch_color(self, is_dark: bool) -> Color {
        let (r, g, b) = self.rgb();
        if !is_dark && (matches!(self, Self::White) || (r >= 235 && g >= 235 && b >= 235)) {
            Color::rgb(0x3f, 0x3f, 0x46)
        } else {
            Color::rgb(r, g, b)
        }
    }

    pub fn to_hex(self) -> String {
        let (r, g, b) = self.rgb();
        format!("#{r:02X}{g:02X}{b:02X}")
    }

    pub fn serialize(self) -> String {
        match self {
            Self::White => "white".into(),
            Self::Silver => "silver".into(),
            Self::Blue => "blue".into(),
            Self::Cyan => "cyan".into(),
            Self::Purple => "purple".into(),
            Self::Green => "green".into(),
            Self::Amber => "amber".into(),
            Self::Custom(r, g, b) => format!("#{r:02X}{g:02X}{b:02X}"),
        }
    }

    pub fn parse(s: &str) -> Self {
        let t = s.trim();
        match t.to_ascii_lowercase().as_str() {
            "white" | "" => Self::White,
            "silver" => Self::Silver,
            "blue" => Self::Blue,
            "cyan" => Self::Cyan,
            "purple" => Self::Purple,
            "green" => Self::Green,
            "amber" => Self::Amber,
            _ => Self::parse_hex(t).unwrap_or(Self::White),
        }
    }

    pub fn parse_hex(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self::Custom(r, g, b))
    }
}

pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if (max - rf).abs() <= 1e-6 {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if (max - gf).abs() <= 1e-6 {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    (h.clamp(0.0, 360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (rf, gf, bf) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((rf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((gf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((bf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconStyle {
    Windows,
    Minimal,
}

impl IconStyle {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Minimal => "minimal",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "minimal" | "monochrome" | "vector" => Self::Minimal,
            _ => Self::Windows,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconSizePreset {
    Compact,
    Default,
    Large,
}

impl IconSizePreset {
    pub fn scale(self) -> f32 {
        match self {
            Self::Compact => 0.84,
            Self::Default => 1.0,
            Self::Large => 1.22,
        }
    }

    pub fn serialize(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Default => "default",
            Self::Large => "large",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" | "small" => Self::Compact,
            "large" | "big" => Self::Large,
            _ => Self::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowDensity {
    Compact,
    Default,
    Relaxed,
}

impl RowDensity {
    pub fn list_row_height(self) -> f32 {
        match self {
            Self::Compact => 28.0,
            Self::Default => LIST_ROW_HEIGHT,
            Self::Relaxed => 40.0,
        }
    }

    pub fn serialize(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Default => "default",
            Self::Relaxed => "relaxed",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" => Self::Compact,
            "relaxed" | "spacious" => Self::Relaxed,
            _ => Self::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupPage {
    LastLocation,
    Home,
    Downloads,
    Desktop,
    Documents,
}

impl StartupPage {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::LastLocation => "last",
            Self::Home => "home",
            Self::Downloads => "downloads",
            Self::Desktop => "desktop",
            Self::Documents => "documents",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastLocation => "Last visited folder",
            Self::Home => "Home",
            Self::Downloads => "Downloads",
            Self::Desktop => "Desktop",
            Self::Documents => "Documents",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::LastLocation => Self::Home,
            Self::Home => Self::Downloads,
            Self::Downloads => Self::Desktop,
            Self::Desktop => Self::Documents,
            Self::Documents => Self::LastLocation,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "home" => Self::Home,
            "downloads" => Self::Downloads,
            "desktop" => Self::Desktop,
            "documents" => Self::Documents,
            _ => Self::LastLocation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultViewPreset {
    List,
    Details,
    MediumIcons,
    LargeIcons,
    Tiles,
    Columns,
}

impl DefaultViewPreset {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Details => "details",
            Self::MediumIcons => "medium",
            Self::LargeIcons => "large",
            Self::Tiles => "tiles",
            Self::Columns => "columns",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Details => "Details",
            Self::MediumIcons => "Medium icons",
            Self::LargeIcons => "Large icons",
            Self::Tiles => "Tiles",
            Self::Columns => "Miller Columns",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::List => Self::Details,
            Self::Details => Self::MediumIcons,
            Self::MediumIcons => Self::LargeIcons,
            Self::LargeIcons => Self::Tiles,
            Self::Tiles => Self::Columns,
            Self::Columns => Self::List,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "list" => Self::List,
            "details" => Self::Details,
            "medium" => Self::MediumIcons,
            "large" => Self::LargeIcons,
            "tiles" => Self::Tiles,
            "columns" => Self::Columns,
            _ => Self::Details,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn resolve_is_dark(self, windows_is_light: bool) -> bool {
        match self {
            Self::System => !windows_is_light,
            Self::Dark => true,
            Self::Light => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateFormat {
    Relative,
    Exact24,
    Exact12,
}

impl DateFormat {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::Relative => "relative",
            Self::Exact24 => "exact24",
            Self::Exact12 => "exact12",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "exact24" | "24h" => Self::Exact24,
            "exact12" | "12h" => Self::Exact12,
            _ => Self::Relative,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultSortField {
    Name,
    Modified,
    Size,
    Type,
}

impl DefaultSortField {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Size => "size",
            Self::Type => "type",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Modified => "Date modified",
            Self::Size => "Size",
            Self::Type => "Type",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Name => Self::Modified,
            Self::Modified => Self::Size,
            Self::Size => Self::Type,
            Self::Type => Self::Name,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "modified" | "date" => Self::Modified,
            "size" => Self::Size,
            "type" | "kind" => Self::Type,
            _ => Self::Name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalApp {
    Auto,
    WindowsTerminal,
    PowerShell,
    Cmd,
}

impl TerminalApp {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::WindowsTerminal => "wt",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (WT / PowerShell)",
            Self::WindowsTerminal => "Windows Terminal",
            Self::PowerShell => "PowerShell",
            Self::Cmd => "Command Prompt",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::WindowsTerminal,
            Self::WindowsTerminal => Self::PowerShell,
            Self::PowerShell => Self::Cmd,
            Self::Cmd => Self::Auto,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "wt" | "windowsterminal" => Self::WindowsTerminal,
            "powershell" | "ps" | "pwsh" => Self::PowerShell,
            "cmd" => Self::Cmd,
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEditorApp {
    SystemDefault,
    VsCode,
    NotepadPlusPlus,
    Notepad,
}

impl TextEditorApp {
    pub fn serialize(self) -> &'static str {
        match self {
            Self::SystemDefault => "system",
            Self::VsCode => "vscode",
            Self::NotepadPlusPlus => "notepadpp",
            Self::Notepad => "notepad",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SystemDefault => "System default",
            Self::VsCode => "VS Code",
            Self::NotepadPlusPlus => "Notepad++",
            Self::Notepad => "Notepad",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::SystemDefault => Self::VsCode,
            Self::VsCode => Self::NotepadPlusPlus,
            Self::NotepadPlusPlus => Self::Notepad,
            Self::Notepad => Self::SystemDefault,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "vscode" | "code" => Self::VsCode,
            "notepadpp" | "npp" => Self::NotepadPlusPlus,
            "notepad" => Self::Notepad,
            _ => Self::SystemDefault,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderViewPref {
    pub view_mode: ViewMode,
    pub sort_by: SortBy,
    pub sort_asc: bool,
    pub group_by: GroupBy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
    pub regex_mode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomBang {
    pub trigger: String,
    pub name: String,
    pub url_template: String,
}

#[derive(Clone, Debug)]
pub struct AppSettings {
    pub theme_mode: ThemeMode,
    pub selection_accent: SelectionAccent,
    pub icon_style: IconStyle,
    pub icon_size: IconSizePreset,
    pub row_density: RowDensity,
    pub show_thumbnails: bool,
    pub show_hidden: bool,
    pub show_system_files: bool,
    pub show_extensions: bool,
    pub date_format: DateFormat,
    pub show_file_sizes: bool,
    pub show_folder_sizes: bool,
    pub show_tags: bool,
    pub default_sort_by: DefaultSortField,
    pub default_sort_asc: bool,
    pub folders_first: bool,
    pub natural_sort: bool,
    pub show_status_bar: bool,
    pub show_sidebar_drive_storage: bool,
    pub open_tabs_in_dual_pane: bool,
    pub ctx_open_in_new_pane: bool,
    pub replace_win_e: bool,
    pub spotlight_enabled: bool,
    pub spotlight_autostart: bool,
    pub spotlight_hotkey: String,
    pub animations_enabled: bool,
    pub spotlight_animations_enabled: bool,
    pub setup_prompted: bool,
    pub startup_page: StartupPage,
    pub restore_tabs_on_startup: bool,
    pub remember_window_bounds: bool,
    pub confirm_close_multiple_tabs: bool,
    pub config_version: u32,
    pub default_view_mode: DefaultViewPreset,
    pub single_click_open: bool,
    pub double_click_up: bool,
    pub confirm_trash: bool,
    pub confirm_permanent_delete: bool,
    pub confirm_extension_change: bool,
    pub terminal_app: TerminalApp,
    pub text_editor: TextEditorApp,
    pub saved_tabs: Vec<String>,
    pub win_x: Option<i32>,
    pub win_y: Option<i32>,
    pub win_w: i32,
    pub win_h: i32,
    pub win_maximized: bool,
    pub hidden_qa_paths: Vec<std::path::PathBuf>,
    pub pinned_qa_paths: Vec<std::path::PathBuf>,
    pub hidden_recent_paths: Vec<std::path::PathBuf>,
    pub hidden_sidebar_ids: Vec<String>,
    pub pinned_sidebar_paths: Vec<std::path::PathBuf>,
    pub saved_network_locations: Vec<String>,
    pub last_location: String,
    pub folder_views: HashMap<String, FolderViewPref>,
    pub list_col_widths: [f32; 4],
    pub list_show_modified: bool,
    pub list_show_type: bool,
    pub list_show_size: bool,
    pub saved_searches: Vec<SavedSearch>,
    pub custom_shortcuts: HashMap<String, String>,
    pub custom_bangs: Vec<CustomBang>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::System,
            selection_accent: SelectionAccent::White,
            icon_style: IconStyle::Windows,
            icon_size: IconSizePreset::Default,
            row_density: RowDensity::Default,
            show_thumbnails: true,
            show_hidden: false,
            show_system_files: false,
            show_extensions: true,
            date_format: DateFormat::Relative,
            show_file_sizes: true,
            show_folder_sizes: true,
            show_tags: false,
            default_sort_by: DefaultSortField::Name,
            default_sort_asc: true,
            folders_first: true,
            natural_sort: true,
            show_status_bar: true,
            show_sidebar_drive_storage: false,
            open_tabs_in_dual_pane: false,
            ctx_open_in_new_pane: true,
            replace_win_e: false,
            spotlight_enabled: false,
            spotlight_autostart: false,
            spotlight_hotkey: "Alt+Space".into(),
            animations_enabled: true,
            spotlight_animations_enabled: true,
            setup_prompted: false,
            startup_page: StartupPage::LastLocation,
            restore_tabs_on_startup: false,
            remember_window_bounds: true,
            confirm_close_multiple_tabs: false,
            config_version: 2,
            default_view_mode: DefaultViewPreset::Details,
            single_click_open: false,
            double_click_up: true,
            confirm_trash: false,
            confirm_permanent_delete: true,
            confirm_extension_change: true,
            terminal_app: TerminalApp::Auto,
            text_editor: TextEditorApp::SystemDefault,
            saved_tabs: Vec::new(),
            win_x: None,
            win_y: None,
            win_w: 1220,
            win_h: 760,
            win_maximized: false,
            hidden_qa_paths: Vec::new(),
            pinned_qa_paths: Vec::new(),
            hidden_recent_paths: Vec::new(),
            hidden_sidebar_ids: Vec::new(),
            pinned_sidebar_paths: Vec::new(),
            saved_network_locations: Vec::new(),
            last_location: "home".into(),
            folder_views: HashMap::new(),
            list_col_widths: [0.0, 0.0, 0.0, 0.0],
            list_show_modified: true,
            list_show_type: true,
            list_show_size: true,
            saved_searches: Vec::new(),
            custom_shortcuts: HashMap::new(),
            custom_bangs: Vec::new(),
        }
    }
}

fn parse_ini_bool(val: &str, default: bool) -> bool {
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

fn escape_ini_field(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '|' => out.push_str("%7C"),
            '\r' => out.push_str("%0D"),
            '\n' => out.push_str("%0A"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_ini_field(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    let bytes = val.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let code = [
                bytes[i + 1].to_ascii_uppercase(),
                bytes[i + 2].to_ascii_uppercase(),
            ];
            let decoded = match &code {
                b"25" => Some('%'),
                b"7C" => Some('|'),
                b"0D" => Some('\r'),
                b"0A" => Some('\n'),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += 3;
                continue;
            }
        }
        let ch = val[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn serialize_view_mode(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::ExtraLargeIcons => "extra_large_icons",
        ViewMode::LargeIcons => "large_icons",
        ViewMode::MediumIcons => "medium_icons",
        ViewMode::SmallIcons => "small_icons",
        ViewMode::List => "list",
        ViewMode::Details => "details",
        ViewMode::Tiles => "tiles",
        ViewMode::Content => "content",
        ViewMode::Columns => "columns",
    }
}

fn parse_view_mode(s: &str) -> ViewMode {
    match s.trim().to_ascii_lowercase().as_str() {
        "extra_large_icons" | "extralargeicons" | "xlarge" => ViewMode::ExtraLargeIcons,
        "large_icons" | "largeicons" | "large" => ViewMode::LargeIcons,
        "medium_icons" | "mediumicons" | "medium" => ViewMode::MediumIcons,
        "small_icons" | "smallicons" | "small" => ViewMode::SmallIcons,
        "details" => ViewMode::Details,
        "tiles" => ViewMode::Tiles,
        "content" => ViewMode::Content,
        "columns" => ViewMode::Columns,
        _ => ViewMode::List,
    }
}

fn serialize_sort_by(sort_by: SortBy) -> &'static str {
    match sort_by {
        SortBy::Name => "name",
        SortBy::Modified => "modified",
        SortBy::Type => "type",
        SortBy::Size => "size",
    }
}

fn parse_sort_by(s: &str) -> SortBy {
    match s.trim().to_ascii_lowercase().as_str() {
        "modified" | "date" => SortBy::Modified,
        "type" | "kind" => SortBy::Type,
        "size" => SortBy::Size,
        _ => SortBy::Name,
    }
}

fn serialize_group_by(group_by: GroupBy) -> &'static str {
    match group_by {
        GroupBy::None => "none",
        GroupBy::Date => "date",
    }
}

fn parse_group_by(s: &str) -> GroupBy {
    match s.trim().to_ascii_lowercase().as_str() {
        "date" => GroupBy::Date,
        _ => GroupBy::None,
    }
}

impl AppSettings {
    pub const MAX_FOLDER_VIEWS: usize = 400;

    pub fn normalize_folder_key(path: &Path) -> String {
        let raw = path.to_string_lossy();
        let trimmed = raw.trim().replace('/', "\\");
        let stripped = trimmed.trim_end_matches('\\');
        if stripped.is_ascii() && stripped.len() == 2 && stripped.as_bytes()[1] == b':' {
            format!("{}\\", stripped.to_ascii_lowercase())
        } else if stripped.is_empty() && !trimmed.is_empty() {
            "\\".to_string()
        } else {
            stripped.to_ascii_lowercase()
        }
    }

    pub fn set_folder_view(&mut self, path: &Path, pref: FolderViewPref) {
        let key = Self::normalize_folder_key(path);
        if key.is_empty() {
            return;
        }
        if !self.folder_views.contains_key(&key) {
            while self.folder_views.len() >= Self::MAX_FOLDER_VIEWS {
                if let Some(evict) = self.folder_views.keys().min().cloned() {
                    self.folder_views.remove(&evict);
                } else {
                    break;
                }
            }
        }
        self.folder_views.insert(key, pref);
    }

    pub fn get_folder_view(&self, path: &Path) -> Option<&FolderViewPref> {
        let key = Self::normalize_folder_key(path);
        if key.is_empty() {
            return None;
        }
        self.folder_views
            .get(&key)
            .or_else(|| self.folder_views.get(path.to_string_lossy().as_ref()))
    }
    pub fn file_path() -> std::path::PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("USERPROFILE").map(|p| {
                let mut pb = std::path::PathBuf::from(p);
                pb.push("AppData");
                pb.push("Local");
                pb.into_os_string()
            }))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Velum")
            .join("settings.ini")
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::file_path())
    }

    pub fn prewarm_settings() {
        let slot = SETTINGS_PREWARM.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = slot.lock() {
            if guard.is_none() {
                *guard = Some(std::thread::spawn(Self::load));
            }
        }
    }

    pub fn load_cached() -> Self {
        if let Ok(guard) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
            if let Some(ref s) = *guard {
                return s.clone();
            }
        }
        let loaded = if let Some(slot) = SETTINGS_PREWARM.get() {
            if let Ok(mut guard) = slot.lock() {
                if let Some(handle) = guard.take() {
                    handle.join().unwrap_or_else(|_| Self::load())
                } else {
                    Self::load()
                }
            } else {
                Self::load()
            }
        } else {
            Self::load()
        };
        if let Ok(mut guard) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(loaded.clone());
        }
        loaded
    }

    pub fn cached_window_bounds() -> Option<(Option<i32>, Option<i32>, i32, i32)> {
        if let Ok(guard) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
            if let Some(ref s) = *guard {
                if s.remember_window_bounds && s.win_x.is_some() {
                    return Some((s.win_x, s.win_y, s.win_w, s.win_h));
                }
                return None;
            }
        }
        if let Some(slot) = SETTINGS_PREWARM.get() {
            if let Ok(mut guard) = slot.lock() {
                if let Some(handle) = guard.take() {
                    if let Ok(loaded) = handle.join() {
                        let out = if loaded.remember_window_bounds && loaded.win_x.is_some() {
                            Some((loaded.win_x, loaded.win_y, loaded.win_w, loaded.win_h))
                        } else {
                            None
                        };
                        if let Ok(mut cg) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
                            *cg = Some(loaded);
                        }
                        return out;
                    }
                }
            }
        }
        None
    }

    pub fn load_from_path(path: &std::path::Path) -> Self {
        let Ok(content) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::load_from_str(&content)
    }

    pub fn load_from_str(content: &str) -> Self {
        let mut s = Self::default();
        let mut loaded_version = 1u32;
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let push_unique_path = |list: &mut Vec<std::path::PathBuf>, raw: &str| {
            let trimmed_cr = raw.trim_end_matches('\r');
            if trimmed_cr.is_empty() {
                return;
            }
            let pb = std::path::PathBuf::from(trimmed_cr);
            if !list.contains(&pb) {
                list.push(pb);
            }
        };
        let push_unique_str = |list: &mut Vec<String>, raw: &str| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !list.iter().any(|x| x == trimmed) {
                list.push(trimmed.to_string());
            }
        };
        for line in content.lines() {
            let trimmed_line = line.trim_start();
            if trimmed_line.is_empty() || trimmed_line.starts_with('#') || trimmed_line.starts_with(';') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let raw_val = v.trim_end_matches('\r');
                let val = raw_val.trim();
                match k.trim() {
                    "theme_mode" => s.theme_mode = ThemeMode::parse(val),
                    "selection_accent" => s.selection_accent = SelectionAccent::parse(val),
                    "icon_style" => s.icon_style = IconStyle::parse(val),
                    "icon_size" => s.icon_size = IconSizePreset::parse(val),
                    "row_density" => s.row_density = RowDensity::parse(val),
                    "show_thumbnails" => s.show_thumbnails = parse_ini_bool(val, s.show_thumbnails),
                    "show_hidden" => s.show_hidden = parse_ini_bool(val, s.show_hidden),
                    "show_system_files" => s.show_system_files = parse_ini_bool(val, s.show_system_files),
                    "show_extensions" => s.show_extensions = parse_ini_bool(val, s.show_extensions),
                    "date_format" => s.date_format = DateFormat::parse(val),
                    "show_file_sizes" => s.show_file_sizes = parse_ini_bool(val, s.show_file_sizes),
                    "show_folder_sizes" => s.show_folder_sizes = parse_ini_bool(val, s.show_folder_sizes),
                    "show_tags" => s.show_tags = parse_ini_bool(val, s.show_tags),
                    "default_sort_by" => s.default_sort_by = DefaultSortField::parse(val),
                    "default_sort_asc" => s.default_sort_asc = parse_ini_bool(val, s.default_sort_asc),
                    "folders_first" => s.folders_first = parse_ini_bool(val, s.folders_first),
                    "natural_sort" => s.natural_sort = parse_ini_bool(val, s.natural_sort),
                    "show_status_bar" => s.show_status_bar = parse_ini_bool(val, s.show_status_bar),
                    "show_sidebar_drive_storage" => s.show_sidebar_drive_storage = parse_ini_bool(val, s.show_sidebar_drive_storage),
                    "open_tabs_in_dual_pane" => s.open_tabs_in_dual_pane = parse_ini_bool(val, s.open_tabs_in_dual_pane),
                    "ctx_open_in_new_pane" => s.ctx_open_in_new_pane = parse_ini_bool(val, s.ctx_open_in_new_pane),
                    "replace_win_e" => s.replace_win_e = parse_ini_bool(val, s.replace_win_e),
                    "spotlight_enabled" => s.spotlight_enabled = parse_ini_bool(val, s.spotlight_enabled),
                    "spotlight_autostart" => s.spotlight_autostart = parse_ini_bool(val, s.spotlight_autostart),
                    "spotlight_hotkey" => {
                        if let Some((_, _, canonical)) = parse_spotlight_hotkey(val) {
                            s.spotlight_hotkey = canonical;
                        }
                    }
                    "animations_enabled" => s.animations_enabled = parse_ini_bool(val, s.animations_enabled),
                    "spotlight_animations_enabled" => s.spotlight_animations_enabled = parse_ini_bool(val, s.spotlight_animations_enabled),
                    "setup_prompted" => s.setup_prompted = parse_ini_bool(val, s.setup_prompted),
                    "startup_page" => s.startup_page = StartupPage::parse(val),
                    "restore_tabs_on_startup" => s.restore_tabs_on_startup = parse_ini_bool(val, s.restore_tabs_on_startup),
                    "remember_window_bounds" => s.remember_window_bounds = parse_ini_bool(val, s.remember_window_bounds),
                    "confirm_close_multiple_tabs" => s.confirm_close_multiple_tabs = parse_ini_bool(val, s.confirm_close_multiple_tabs),
                    "config_version" => {
                        if let Ok(v) = val.parse::<u32>() {
                            loaded_version = v;
                        }
                    }
                    "default_view_mode" => s.default_view_mode = DefaultViewPreset::parse(val),
                    "single_click_open" => s.single_click_open = parse_ini_bool(val, s.single_click_open),
                    "double_click_up" => s.double_click_up = parse_ini_bool(val, s.double_click_up),
                    "confirm_trash" => s.confirm_trash = parse_ini_bool(val, s.confirm_trash),
                    "confirm_permanent_delete" => s.confirm_permanent_delete = parse_ini_bool(val, s.confirm_permanent_delete),
                    "confirm_extension_change" => s.confirm_extension_change = parse_ini_bool(val, s.confirm_extension_change),
                    "terminal_app" => s.terminal_app = TerminalApp::parse(val),
                    "text_editor" => s.text_editor = TextEditorApp::parse(val),
                    "saved_tab" => push_unique_str(&mut s.saved_tabs, val),
                    "win_x" => {
                        if let Ok(x) = val.parse::<i32>() {
                            s.win_x = Some(x);
                        }
                    }
                    "win_y" => {
                        if let Ok(y) = val.parse::<i32>() {
                            s.win_y = Some(y);
                        }
                    }
                    "win_w" => {
                        if let Ok(w) = val.parse::<i32>() {
                            s.win_w = w.clamp(480, 7680);
                        }
                    }
                    "win_h" => {
                        if let Ok(h) = val.parse::<i32>() {
                            s.win_h = h.clamp(360, 4320);
                        }
                    }
                    "win_maximized" => s.win_maximized = parse_ini_bool(val, s.win_maximized),
                    "hidden_qa_path" => push_unique_path(&mut s.hidden_qa_paths, raw_val),
                    "pinned_qa_path" => push_unique_path(&mut s.pinned_qa_paths, raw_val),
                    "hidden_recent_path" => push_unique_path(&mut s.hidden_recent_paths, raw_val),
                    "hidden_sidebar_id" => push_unique_str(&mut s.hidden_sidebar_ids, val),
                    "pinned_sidebar_path" => push_unique_path(&mut s.pinned_sidebar_paths, raw_val),
                    "saved_network" => push_unique_str(&mut s.saved_network_locations, val),
                    "last_location" if !val.is_empty() => s.last_location = val.to_string(),
                    "list_col_widths" => {
                        let mut parts = val.split(',');
                        if let (Some(a), Some(b), Some(c), Some(d), None) = (
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                        ) {
                            if let (Ok(w0), Ok(w1), Ok(w2), Ok(w3)) = (
                                a.trim().parse::<f32>(),
                                b.trim().parse::<f32>(),
                                c.trim().parse::<f32>(),
                                d.trim().parse::<f32>(),
                            ) {
                                let clean = |w: f32| if w.is_finite() && w >= 0.0 { w } else { 0.0 };
                                s.list_col_widths = [clean(w0), clean(w1), clean(w2), clean(w3)];
                            }
                        }
                    }
                    "list_show_modified" => s.list_show_modified = parse_ini_bool(val, s.list_show_modified),
                    "list_show_type" => s.list_show_type = parse_ini_bool(val, s.list_show_type),
                    "list_show_size" => s.list_show_size = parse_ini_bool(val, s.list_show_size),
                    "folder_view" => {
                        let mut parts = raw_val.split('|');
                        if let (Some(k_raw), Some(vm), Some(sb), Some(asc), Some(gb), None) = (
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                        ) {
                            let unescaped = unescape_ini_field(k_raw);
                            let folder_key = Self::normalize_folder_key(Path::new(&unescaped));
                            if !folder_key.is_empty()
                                && (s.folder_views.len() < Self::MAX_FOLDER_VIEWS
                                    || s.folder_views.contains_key(&folder_key))
                            {
                                s.folder_views.insert(
                                    folder_key,
                                    FolderViewPref {
                                        view_mode: parse_view_mode(vm),
                                        sort_by: parse_sort_by(sb),
                                        sort_asc: parse_ini_bool(asc, true),
                                        group_by: parse_group_by(gb),
                                    },
                                );
                            }
                        }
                    }
                    "saved_search" => {
                        let mut parts = raw_val.split('|');
                        if let (Some(n), Some(q), Some(r), None) = (
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                        ) {
                            let item = SavedSearch {
                                name: unescape_ini_field(n),
                                query: unescape_ini_field(q),
                                regex_mode: parse_ini_bool(r, false),
                            };
                            if !(item.name.is_empty() && item.query.is_empty())
                                && !s.saved_searches.contains(&item)
                            {
                                s.saved_searches.push(item);
                            }
                        }
                    }
                    "custom_shortcut" => {
                        let mut parts = raw_val.split('|');
                        if let (Some(cmd), Some(binding), None) = (
                            parts.next(),
                            parts.next(),
                            parts.next(),
                        ) {
                            let cmd_name = unescape_ini_field(cmd);
                            let shortcut = unescape_ini_field(binding);
                            if !cmd_name.is_empty() {
                                s.custom_shortcuts.insert(cmd_name, shortcut);
                            }
                        }
                    }
                    "custom_bang" => {
                        let mut parts = raw_val.split('|');
                        if let (Some(t), Some(n), Some(u), None) = (
                            parts.next(),
                            parts.next(),
                            parts.next(),
                            parts.next(),
                        ) {
                            let bang = CustomBang {
                                trigger: unescape_ini_field(t),
                                name: unescape_ini_field(n),
                                url_template: unescape_ini_field(u),
                            };
                            if !bang.trigger.is_empty()
                                && !bang.url_template.is_empty()
                                && !s.custom_bangs.contains(&bang)
                            {
                                s.custom_bangs.push(bang);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if loaded_version < 2 {
            if s.default_view_mode == DefaultViewPreset::List {
                s.default_view_mode = DefaultViewPreset::Details;
            }
            for pref in s.folder_views.values_mut() {
                if pref.view_mode == ViewMode::List {
                    pref.view_mode = ViewMode::Details;
                }
            }
        }
        s.config_version = 2;
        s
    }

    pub fn save(&self) {
        if let Ok(mut guard) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(self.clone());
        }
        let _ = self.save_to_path(&Self::file_path());
    }

    pub fn save_checked(&self) -> Result<(), String> {
        if let Ok(mut guard) = CACHED_SETTINGS.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(self.clone());
        }
        self.save_to_path(&Self::file_path())
    }

    pub fn save_to_path(&self, path: &std::path::Path) -> Result<(), String> {
        use std::fmt::Write as _;
        use std::io::Write as _;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Settings dir failed: {e}"))?;
        }
        let mut body = String::with_capacity(1536);
        let write_sanitized = |out: &mut String, key: &str, val: &str| {
            let _ = write!(out, "{key}=");
            for ch in val.chars() {
                if ch != '\r' && ch != '\n' {
                    out.push(ch);
                }
            }
            out.push('\n');
        };

        let _ = writeln!(body, "theme_mode={}", self.theme_mode.serialize());
        let _ = writeln!(body, "selection_accent={}", self.selection_accent.serialize());
        let _ = writeln!(body, "icon_style={}", self.icon_style.serialize());
        let _ = writeln!(body, "icon_size={}", self.icon_size.serialize());
        let _ = writeln!(body, "row_density={}", self.row_density.serialize());
        let _ = writeln!(body, "show_thumbnails={}", u8::from(self.show_thumbnails));
        let _ = writeln!(body, "show_hidden={}", u8::from(self.show_hidden));
        let _ = writeln!(body, "show_system_files={}", u8::from(self.show_system_files));
        let _ = writeln!(body, "show_extensions={}", u8::from(self.show_extensions));
        let _ = writeln!(body, "date_format={}", self.date_format.serialize());
        let _ = writeln!(body, "show_file_sizes={}", u8::from(self.show_file_sizes));
        let _ = writeln!(body, "show_folder_sizes={}", u8::from(self.show_folder_sizes));
        let _ = writeln!(body, "show_tags={}", u8::from(self.show_tags));
        let _ = writeln!(body, "default_sort_by={}", self.default_sort_by.serialize());
        let _ = writeln!(body, "default_sort_asc={}", u8::from(self.default_sort_asc));
        let _ = writeln!(body, "folders_first={}", u8::from(self.folders_first));
        let _ = writeln!(body, "natural_sort={}", u8::from(self.natural_sort));
        let _ = writeln!(body, "show_status_bar={}", u8::from(self.show_status_bar));
        let _ = writeln!(body, "show_sidebar_drive_storage={}", u8::from(self.show_sidebar_drive_storage));
        let _ = writeln!(body, "open_tabs_in_dual_pane={}", u8::from(self.open_tabs_in_dual_pane));
        let _ = writeln!(body, "ctx_open_in_new_pane={}", u8::from(self.ctx_open_in_new_pane));
        let _ = writeln!(body, "replace_win_e={}", u8::from(self.replace_win_e));
        let _ = writeln!(body, "spotlight_enabled={}", u8::from(self.spotlight_enabled));
        let _ = writeln!(body, "spotlight_autostart={}", u8::from(self.spotlight_autostart));
        write_sanitized(&mut body, "spotlight_hotkey", &self.spotlight_hotkey);
        let _ = writeln!(body, "animations_enabled={}", u8::from(self.animations_enabled));
        let _ = writeln!(body, "spotlight_animations_enabled={}", u8::from(self.spotlight_animations_enabled));
        let _ = writeln!(body, "setup_prompted={}", u8::from(self.setup_prompted));
        let _ = writeln!(body, "startup_page={}", self.startup_page.serialize());
        let _ = writeln!(body, "restore_tabs_on_startup={}", u8::from(self.restore_tabs_on_startup));
        let _ = writeln!(body, "remember_window_bounds={}", u8::from(self.remember_window_bounds));
        let _ = writeln!(body, "confirm_close_multiple_tabs={}", u8::from(self.confirm_close_multiple_tabs));
        let _ = writeln!(body, "config_version={}", self.config_version.max(2));
        let _ = writeln!(body, "default_view_mode={}", self.default_view_mode.serialize());
        let _ = writeln!(body, "single_click_open={}", u8::from(self.single_click_open));
        let _ = writeln!(body, "double_click_up={}", u8::from(self.double_click_up));
        let _ = writeln!(body, "confirm_trash={}", u8::from(self.confirm_trash));
        let _ = writeln!(body, "confirm_permanent_delete={}", u8::from(self.confirm_permanent_delete));
        let _ = writeln!(body, "confirm_extension_change={}", u8::from(self.confirm_extension_change));
        let _ = writeln!(body, "terminal_app={}", self.terminal_app.serialize());
        let _ = writeln!(body, "text_editor={}", self.text_editor.serialize());
        if let (Some(wx), Some(wy)) = (self.win_x, self.win_y) {
            let _ = writeln!(body, "win_x={wx}");
            let _ = writeln!(body, "win_y={wy}");
        }
        let _ = writeln!(body, "win_w={}", self.win_w.clamp(480, 7680));
        let _ = writeln!(body, "win_h={}", self.win_h.clamp(360, 4320));
        let _ = writeln!(body, "win_maximized={}", u8::from(self.win_maximized));
        for tab in &self.saved_tabs {
            write_sanitized(&mut body, "saved_tab", tab);
        }
        for item in &self.hidden_qa_paths {
            write_sanitized(&mut body, "hidden_qa_path", &item.to_string_lossy());
        }
        for item in &self.pinned_qa_paths {
            write_sanitized(&mut body, "pinned_qa_path", &item.to_string_lossy());
        }
        for item in &self.hidden_recent_paths {
            write_sanitized(&mut body, "hidden_recent_path", &item.to_string_lossy());
        }
        for id in &self.hidden_sidebar_ids {
            write_sanitized(&mut body, "hidden_sidebar_id", id);
        }
        for item in &self.pinned_sidebar_paths {
            write_sanitized(&mut body, "pinned_sidebar_path", &item.to_string_lossy());
        }
        for net in &self.saved_network_locations {
            write_sanitized(&mut body, "saved_network", net);
        }
        if !self.last_location.is_empty() {
            write_sanitized(&mut body, "last_location", &self.last_location);
        }
        let col_widths = self.list_col_widths.map(|w| if w.is_finite() && w >= 0.0 { w } else { 0.0 });
        let _ = writeln!(
            body,
            "list_col_widths={},{},{},{}",
            col_widths[0], col_widths[1], col_widths[2], col_widths[3]
        );
        let _ = writeln!(body, "list_show_modified={}", u8::from(self.list_show_modified));
        let _ = writeln!(body, "list_show_type={}", u8::from(self.list_show_type));
        let _ = writeln!(body, "list_show_size={}", u8::from(self.list_show_size));
        let mut folder_keys: Vec<&String> = self.folder_views.keys().collect();
        folder_keys.sort();
        for key in folder_keys {
            if let Some(pref) = self.folder_views.get(key) {
                let line = format!(
                    "{}|{}|{}|{}|{}",
                    escape_ini_field(key),
                    serialize_view_mode(pref.view_mode),
                    serialize_sort_by(pref.sort_by),
                    u8::from(pref.sort_asc),
                    serialize_group_by(pref.group_by),
                );
                write_sanitized(&mut body, "folder_view", &line);
            }
        }
        for search in &self.saved_searches {
            let line = format!(
                "{}|{}|{}",
                escape_ini_field(&search.name),
                escape_ini_field(&search.query),
                u8::from(search.regex_mode),
            );
            write_sanitized(&mut body, "saved_search", &line);
        }
        let mut shortcut_keys: Vec<&String> = self.custom_shortcuts.keys().collect();
        shortcut_keys.sort();
        for cmd in shortcut_keys {
            if let Some(binding) = self.custom_shortcuts.get(cmd) {
                let line = format!(
                    "{}|{}",
                    escape_ini_field(cmd),
                    escape_ini_field(binding),
                );
                write_sanitized(&mut body, "custom_shortcut", &line);
            }
        }
        for bang in &self.custom_bangs {
            let line = format!(
                "{}|{}|{}",
                escape_ini_field(&bang.trigger),
                escape_ini_field(&bang.name),
                escape_ini_field(&bang.url_template),
            );
            write_sanitized(&mut body, "custom_bang", &line);
        }

        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_name = format!("settings.{pid}.{seq}.tmp");
        let tmp = path.with_file_name(tmp_name);
        let write_res = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Failed to save settings: {e}"));
        }
        Ok(())
    }
}

static CACHED_SETTINGS: OnceLock<Mutex<Option<AppSettings>>> = OnceLock::new();
static SETTINGS_PREWARM: OnceLock<Mutex<Option<std::thread::JoinHandle<AppSettings>>>> =
    OnceLock::new();

pub const ACCENT_RED: Color = Color::rgb(0xef, 0x44, 0x44);
pub const ACCENT_RED_BG: Color = Color::rgba(239, 68, 68, 0.15);
pub const ACCENT_RED_PRESSED: Color = Color::rgba(239, 68, 68, 0.28);
pub const ACCENT_AMBER: Color = Color::rgb(0xd9, 0x77, 0x06);
pub const ACCENT_AMBER_BG: Color = Color::rgba(217, 119, 6, 0.16);
pub const ACCENT_GREEN: Color = Color::rgb(0x16, 0xa3, 0x4a);
pub const ACCENT_GREEN_BG: Color = Color::rgba(22, 163, 74, 0.16);
pub const ACCENT_CYAN: Color = Color::rgb(0x02, 0x84, 0xc7);
pub const ACCENT_PURPLE: Color = Color::rgb(0x93, 0x33, 0xea);

pub const SIDEBAR_WIDTH_OPEN: f32 = 220.0;
pub const SIDEBAR_WIDTH_COLLAPSED: f32 = 56.0;
pub const TAB_BAR_HEIGHT: f32 = 38.0;
pub const TOOLBAR_HEIGHT: f32 = 44.0;
pub const SUBTOOLBAR_HEIGHT: f32 = 36.0;
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
pub const PREVIEW_PANE_WIDTH: f32 = 288.0;
pub const LIST_HEADER_HEIGHT: f32 = 30.0;
pub const LIST_ROW_HEIGHT: f32 = 34.0;
pub const MILLER_COL_WIDTH: f32 = 240.0;
pub const MILLER_ROW_HEIGHT: f32 = 28.0;

pub mod icons {
    pub const HOME: &str = "\u{E80F}";
    pub const MONITOR: &str = "\u{E7F4}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const DOCUMENT: &str = "\u{E8A5}";
    pub const IMAGE: &str = "\u{EB9F}";
    pub const TRASH: &str = "\u{E74D}";
    pub const DRIVE: &str = "\u{EDA2}";
    pub const MAP_DRIVE: &str = "\u{E8CE}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const FOLDER_OPEN: &str = "\u{E838}";
    pub const CLOUD: &str = "\u{E753}";
    pub const GLOBE: &str = "\u{E774}";
    pub const TAG: &str = "\u{E8EC}";
    pub const PANEL_LEFT_CLOSE: &str = "\u{EA5C}";
    pub const PANEL_LEFT_OPEN: &str = "\u{EA5B}";
    pub const PLUS: &str = "\u{E710}";
    pub const MINUS: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const CHEVRON_LEFT: &str = "\u{E76B}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const CHEVRON_UP: &str = "\u{E70E}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const COPY: &str = "\u{E8C8}";
    pub const CUT: &str = "\u{E8C6}";
    pub const PASTE: &str = "\u{E77F}";
    pub const RENAME: &str = "\u{E8AC}";
    pub const SHARE: &str = "\u{E72D}";
    pub const ARCHIVE: &str = "\u{F012}";
    pub const SEARCH: &str = "\u{E721}";
    pub const SORT: &str = "\u{E8CB}";
    pub const LIST: &str = "\u{EA37}";
    pub const GRID: &str = "\u{F0E2}";
    pub const COLUMNS: &str = "\u{E737}";
    pub const MORE: &str = "\u{E712}";
    pub const PREVIEW: &str = "\u{E8A0}";
    pub const SPLIT: &str = "\u{E89F}";
    pub const SWITCH: &str = "\u{E8AB}";
    pub const CALCULATOR: &str = "\u{E8EF}";
    pub const CLOCK: &str = "\u{E823}";
    pub const KEY: &str = "\u{E8D7}";
    pub const CODE: &str = "\u{E943}";
    pub const VIDEO: &str = "\u{E714}";
    pub const AUDIO: &str = "\u{E8D6}";
    pub const FILE: &str = "\u{E7C3}";
    pub const GIT_BRANCH: &str = "\u{E8AD}";
    pub const SYNC: &str = "\u{E895}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const UPLOAD: &str = "\u{E898}";
    pub const TERMINAL: &str = "\u{E756}";
    pub const CHECK: &str = "\u{E73E}";
    pub const COMMAND: &str = "\u{E756}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const OPEN_WITH: &str = "\u{E7AC}";
    pub const OPEN_NEW_WINDOW: &str = "\u{E8A7}";
    pub const SELECT_ALL: &str = "\u{E8B3}";
    pub const CLEAR_SELECTION: &str = "\u{E8E6}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const LINK: &str = "\u{E71B}";
    pub const INFO: &str = "\u{E946}";
    pub const GEAR: &str = "\u{E713}";
    pub const SUN: &str = "\u{E706}";
    pub const MOON: &str = "\u{E708}";
    pub const ARROW_UP: &str = "\u{E74A}";
    pub const VOLUME: &str = "\u{E767}";
    pub const FONT: &str = "\u{E8D2}";
    pub const FILTER: &str = "\u{E71C}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FILL: &str = "\u{E735}";
    pub const LOCK: &str = "\u{E72E}";
    pub const EYE: &str = "\u{E890}";
    pub const HISTORY: &str = "\u{E81C}";
}

pub fn parse_spotlight_hotkey(spec: &str) -> Option<(u32, u32, String)> {
    let mut mods: u32 = 0;
    let mut key_vk: Option<(u32, String)> = None;

    for raw_tok in spec.split('+') {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        let low = tok.to_ascii_lowercase();
        match low.as_str() {
            "ctrl" | "control" => mods |= 0x0002,
            "alt" | "menu" => mods |= 0x0001,
            "shift" => mods |= 0x0004,
            "win" | "super" | "meta" => mods |= 0x0008,
            _ => {
                key_vk = parse_key_token(&low);
            }
        }
    }

    let (vk, key_lbl) = key_vk?;
    let is_fn = (0x70..=0x7B).contains(&vk);
    if mods == 0 && !is_fn {
        return None;
    }

    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if (mods & 0x0002) != 0 {
        parts.push("Ctrl");
    }
    if (mods & 0x0001) != 0 {
        parts.push("Alt");
    }
    if (mods & 0x0004) != 0 {
        parts.push("Shift");
    }
    if (mods & 0x0008) != 0 {
        parts.push("Win");
    }
    let mut canonical = parts.join("+");
    if !canonical.is_empty() {
        canonical.push('+');
    }
    canonical.push_str(&key_lbl);
    Some((mods, vk, canonical))
}

fn parse_key_token(low: &str) -> Option<(u32, String)> {
    if low.len() == 1 {
        let b = low.as_bytes()[0];
        if b.is_ascii_lowercase() {
            let up = (b as char).to_ascii_uppercase();
            return Some((up as u32, up.to_string()));
        }
        if b.is_ascii_digit() {
            return Some((b as u32, (b as char).to_string()));
        }
    }
    if let Some(rest) = low.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some((0x6F + n, format!("F{n}")));
            }
        }
    }
    match low {
        "space" | "spacebar" => Some((0x20, "Space".into())),
        "tab" => Some((0x09, "Tab".into())),
        "enter" | "return" => Some((0x0D, "Enter".into())),
        "backspace" | "back" => Some((0x08, "Backspace".into())),
        "ins" | "insert" => Some((0x2D, "Insert".into())),
        "del" | "delete" => Some((0x2E, "Delete".into())),
        "home" => Some((0x24, "Home".into())),
        "end" => Some((0x23, "End".into())),
        "pgup" | "pageup" => Some((0x21, "PageUp".into())),
        "pgdn" | "pagedown" => Some((0x22, "PageDown".into())),
        "`" | "grave" | "tilde" | "oem3" => Some((0xC0, "`".into())),
        "-" | "minus" => Some((0xBD, "-".into())),
        "=" | "equal" | "plus" => Some((0xBB, "=".into())),
        "[" | "lbracket" => Some((0xDB, "[".into())),
        "]" | "rbracket" => Some((0xDD, "]".into())),
        "\\" | "backslash" => Some((0xDC, "\\".into())),
        ";" | "semicolon" => Some((0xBA, ";".into())),
        "'" | "quote" => Some((0xDE, "'".into())),
        "," | "comma" => Some((0xBC, ",".into())),
        "." | "period" => Some((0xBE, ".".into())),
        "/" | "slash" => Some((0xBF, "/".into())),
        "up" => Some((0x26, "Up".into())),
        "down" => Some((0x28, "Down".into())),
        "left" => Some((0x25, "Left".into())),
        "right" => Some((0x27, "Right".into())),
        _ => None,
    }
}

pub fn vk_to_key_label(vk: u16) -> Option<String> {
    match vk {
        0x10 | 0xA0 | 0xA1 | 0x11 | 0xA2 | 0xA3 | 0x12 | 0xA4 | 0xA5 | 0x5B | 0x5C | 0x1B => None,
        0x20 => Some("Space".into()),
        0x09 => Some("Tab".into()),
        0x0D => Some("Enter".into()),
        0x08 => Some("Backspace".into()),
        0x2D => Some("Insert".into()),
        0x2E => Some("Delete".into()),
        0x24 => Some("Home".into()),
        0x23 => Some("End".into()),
        0x21 => Some("PageUp".into()),
        0x22 => Some("PageDown".into()),
        0x25 => Some("Left".into()),
        0x26 => Some("Up".into()),
        0x27 => Some("Right".into()),
        0x28 => Some("Down".into()),
        0x70..=0x7B => Some(format!("F{}", vk - 0x6F)),
        0x30..=0x39 | 0x41..=0x5A => Some(((vk as u8) as char).to_string()),
        0xC0 => Some("`".into()),
        0xBD => Some("-".into()),
        0xBB => Some("=".into()),
        0xDB => Some("[".into()),
        0xDD => Some("]".into()),
        0xDC => Some("\\".into()),
        0xBA => Some(";".into()),
        0xDE => Some("'".into()),
        0xBC => Some(",".into()),
        0xBE => Some(".".into()),
        0xBF => Some("/".into()),
        _ => None,
    }
}

pub fn record_key_event_as_hotkey(vk: u16, ctrl: bool, alt: bool, shift: bool, win_key: bool) -> Option<String> {
    let key_lbl = vk_to_key_label(vk)?;
    let is_fn = (0x70..=0x7B).contains(&vk);
    if !ctrl && !alt && !shift && !win_key && !is_fn {
        return None;
    }
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win_key {
        parts.push("Win");
    }
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&key_lbl);
    parse_spotlight_hotkey(&out).map(|(_, _, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_accent_roundtrip_and_palette() {
        assert_eq!(SelectionAccent::parse_hex("#E5E7EB"), Some(SelectionAccent::Custom(0xE5, 0xE7, 0xEB)));
        assert_eq!(SelectionAccent::parse_hex("06b6d4"), Some(SelectionAccent::Custom(0x06, 0xB6, 0xD4)));
        assert_eq!(SelectionAccent::parse_hex("#FFF"), None);
        assert_eq!(SelectionAccent::parse_hex("ééé"), None);
        assert_eq!(SelectionAccent::parse(&SelectionAccent::Cyan.serialize()), SelectionAccent::Cyan);
        assert_eq!(
            SelectionAccent::parse(&SelectionAccent::Custom(18, 52, 86).serialize()),
            SelectionAccent::Custom(18, 52, 86)
        );
        let dark = Palette::dark_mica();
        let custom = dark.with_selection_accent(SelectionAccent::Custom(255, 255, 255));
        assert!(custom.bg_selected.r > 0.9 && custom.bg_selected.a > 0.05);

        for sample in [(10, 132, 255), (168, 85, 247), (34, 197, 94), (245, 158, 11), (0, 0, 0), (255, 255, 255)] {
            let (h, s, v) = rgb_to_hsv(sample.0, sample.1, sample.2);
            let out = hsv_to_rgb(h, s, v);
            assert!((out.0 as i16 - sample.0 as i16).abs() <= 1);
            assert!((out.1 as i16 - sample.1 as i16).abs() <= 1);
            assert!((out.2 as i16 - sample.2 as i16).abs() <= 1);
        }
    }

    #[test]
    fn parses_and_records_spotlight_hotkeys() {
        assert_eq!(
            parse_spotlight_hotkey("ctrl + alt + space"),
            Some((0x0003, 0x20, "Ctrl+Alt+Space".into()))
        );
        assert_eq!(
            parse_spotlight_hotkey("Alt+Space"),
            Some((0x0001, 0x20, "Alt+Space".into()))
        );
        assert_eq!(parse_spotlight_hotkey("space"), None);
        assert_eq!(
            record_key_event_as_hotkey(0x4B, true, false, true, false),
            Some("Ctrl+Shift+K".into())
        );
        assert_eq!(record_key_event_as_hotkey(0x11, true, false, false, false), None);
    }

    #[test]
    fn settings_parses_bom_comments_bools_and_atomic_roundtrip() {
        let raw = "\u{FEFF}# Velum settings\r\n; comment\r\ntheme_mode=dark\r\nshow_hidden=true\r\nshow_system_files=on\r\nfolders_first=false\r\nnatural_sort=no\r\nshow_status_bar=0\r\ndate_format=exact24\r\ndefault_sort_by=size\r\ndefault_sort_asc=false\r\nterminal_app=wt\r\ntext_editor=vscode\r\nconfirm_trash=yes\r\nconfirm_extension_change=off\r\nrestore_tabs_on_startup=1\r\nsaved_tab=C:\\Users\\Test\\Downloads\r\nsaved_tab=C:\\Users\\Test\\Desktop\r\nwin_x=100\r\nwin_y=120\r\nwin_w=1400\r\nwin_h=900\r\nwin_maximized=true\r\n";
        let parsed = AppSettings::load_from_str(raw);
        assert_eq!(parsed.theme_mode, ThemeMode::Dark);
        assert!(parsed.show_hidden);
        assert!(parsed.show_system_files);
        assert!(!parsed.folders_first);
        assert!(!parsed.natural_sort);
        assert!(!parsed.show_status_bar);
        assert_eq!(parsed.date_format, DateFormat::Exact24);
        assert_eq!(parsed.default_sort_by, DefaultSortField::Size);
        assert!(!parsed.default_sort_asc);
        assert_eq!(parsed.terminal_app, TerminalApp::WindowsTerminal);
        assert_eq!(parsed.text_editor, TextEditorApp::VsCode);
        assert!(parsed.confirm_trash);
        assert!(!parsed.confirm_extension_change);
        assert!(parsed.restore_tabs_on_startup);
        assert_eq!(parsed.saved_tabs.len(), 2);
        assert_eq!(parsed.win_x, Some(100));
        assert_eq!(parsed.win_y, Some(120));
        assert_eq!(parsed.win_w, 1400);
        assert_eq!(parsed.win_h, 900);
        assert!(parsed.win_maximized);

        let dir = std::env::temp_dir().join(format!("velum_cfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg_path = dir.join("settings.ini");
        parsed.save_to_path(&cfg_path).expect("atomic save");
        let reloaded = AppSettings::load_from_path(&cfg_path);
        assert_eq!(reloaded.theme_mode, parsed.theme_mode);
        assert_eq!(reloaded.date_format, parsed.date_format);
        assert_eq!(reloaded.terminal_app, parsed.terminal_app);
        assert_eq!(reloaded.text_editor, parsed.text_editor);
        assert_eq!(reloaded.saved_tabs, parsed.saved_tabs);
        assert_eq!(reloaded.win_w, 1400);
        assert!(reloaded.win_maximized);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_roundtrips_new_views_columns_searches_shortcuts_bangs_and_caps_folder_views() {
        let mut settings = AppSettings::default();
        assert_eq!(settings.list_col_widths, [0.0, 0.0, 0.0, 0.0]);
        assert!(settings.list_show_modified);
        assert!(settings.list_show_type);
        assert!(settings.list_show_size);
        assert!(settings.folder_views.is_empty());
        assert!(settings.saved_searches.is_empty());
        assert!(settings.custom_shortcuts.is_empty());
        assert!(settings.custom_bangs.is_empty());

        settings.list_col_widths = [320.5, 160.0, 120.25, 96.0];
        settings.list_show_modified = false;
        settings.list_show_type = true;
        settings.list_show_size = false;

        settings.set_folder_view(
            Path::new(r"C:\Users\Alice\Projects\"),
            FolderViewPref {
                view_mode: ViewMode::Details,
                sort_by: SortBy::Modified,
                sort_asc: false,
                group_by: GroupBy::Date,
            },
        );
        settings.set_folder_view(
            Path::new(r"D:\"),
            FolderViewPref {
                view_mode: ViewMode::LargeIcons,
                sort_by: SortBy::Size,
                sort_asc: true,
                group_by: GroupBy::None,
            },
        );

        settings.saved_searches.push(SavedSearch {
            name: "Rust | TOML % files".into(),
            query: r"\.(rs|toml)$%".into(),
            regex_mode: true,
        });
        settings.saved_searches.push(SavedSearch {
            name: "Invoices\n2026".into(),
            query: "invoice|receipt".into(),
            regex_mode: false,
        });

        settings
            .custom_shortcuts
            .insert("view.toggle_hidden".into(), "Ctrl+Shift+H".into());
        settings
            .custom_shortcuts
            .insert("file.new|folder".into(), "Ctrl+Shift+N".into());

        settings.custom_bangs.push(CustomBang {
            trigger: "!gh".into(),
            name: "GitHub | Code".into(),
            url_template: "https://github.com/search?q={query}&type=code&p=%25".into(),
        });

        let dir = std::env::temp_dir().join(format!("velum_new_cfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg_path = dir.join("settings.ini");
        settings.save_to_path(&cfg_path).expect("save settings");

        let raw = std::fs::read_to_string(&cfg_path).expect("read saved settings");
        let reloaded = AppSettings::load_from_str(&raw);

        assert_eq!(reloaded.list_col_widths, [320.5, 160.0, 120.25, 96.0]);
        assert!(!reloaded.list_show_modified);
        assert!(reloaded.list_show_type);
        assert!(!reloaded.list_show_size);

        assert_eq!(
            reloaded.get_folder_view(Path::new("c:/users/alice/projects")),
            Some(&FolderViewPref {
                view_mode: ViewMode::Details,
                sort_by: SortBy::Modified,
                sort_asc: false,
                group_by: GroupBy::Date,
            })
        );
        assert_eq!(
            reloaded.get_folder_view(Path::new("D:")),
            Some(&FolderViewPref {
                view_mode: ViewMode::LargeIcons,
                sort_by: SortBy::Size,
                sort_asc: true,
                group_by: GroupBy::None,
            })
        );

        assert_eq!(reloaded.saved_searches, settings.saved_searches);
        assert_eq!(reloaded.custom_shortcuts, settings.custom_shortcuts);
        assert_eq!(reloaded.custom_bangs, settings.custom_bangs);

        let legacy_v1 = AppSettings::load_from_str("default_view_mode=list\n");
        assert_eq!(legacy_v1.default_view_mode, DefaultViewPreset::Details);
        let explicit_v2 = AppSettings::load_from_str("config_version=2\ndefault_view_mode=list\n");
        assert_eq!(explicit_v2.default_view_mode, DefaultViewPreset::List);

        let mut capped = AppSettings::default();
        for idx in 0..450 {
            let p = format!(r"C:\Folder_{idx:03}");
            capped.set_folder_view(
                Path::new(&p),
                FolderViewPref {
                    view_mode: ViewMode::List,
                    sort_by: SortBy::Name,
                    sort_asc: true,
                    group_by: GroupBy::None,
                },
            );
        }
        assert_eq!(capped.folder_views.len(), AppSettings::MAX_FOLDER_VIEWS);
        assert!(capped.get_folder_view(Path::new(r"C:\Folder_449")).is_some());

        capped.set_folder_view(
            Path::new(r"C:\Folder_449"),
            FolderViewPref {
                view_mode: ViewMode::Columns,
                sort_by: SortBy::Type,
                sort_asc: false,
                group_by: GroupBy::None,
            },
        );
        assert_eq!(capped.folder_views.len(), AppSettings::MAX_FOLDER_VIEWS);
        assert_eq!(
            capped.get_folder_view(Path::new(r"C:\Folder_449")).map(|p| p.view_mode),
            Some(ViewMode::Columns)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
