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
            bg_pressed: Color::rgba(0, 0, 0, 0.088),
            bg_nav_active: Color::rgba(0, 0, 0, 0.072),
            bg_selected: Color::rgba(0, 0, 0, 0.085),
            bg_grid_card: Color::rgba(0, 0, 0, 0.025),
            bg_grid_selected: Color::rgba(0, 0, 0, 0.085),
            bg_toast: Color::rgb(0xff, 0xff, 0xff),
            bg_modal_backdrop: Color::rgba(0, 0, 0, 0.22),
            border_subtle: Color::rgba(0, 0, 0, 0.068),
            border_row: Color::rgba(0, 0, 0, 0.032),
            border_menu: Color::rgba(0, 0, 0, 0.10),
            border_selected: Color::rgba(0, 0, 0, 0.20),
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
        if matches!(accent, SelectionAccent::White) || is_near_white {
            if self.is_dark {
                self.bg_selected = Color::rgba(255, 255, 255, 0.12);
                self.bg_grid_selected = Color::rgba(255, 255, 255, 0.12);
                self.border_selected = Color::rgba(255, 255, 255, 0.24);
                self.border_focus = Color::rgba(255, 255, 255, 0.42);
                self.selection_fill = Color::rgba(255, 255, 255, 0.20);
            } else {
                self.bg_selected = Color::rgba(0, 0, 0, 0.085);
                self.bg_grid_selected = Color::rgba(0, 0, 0, 0.085);
                self.border_selected = Color::rgba(0, 0, 0, 0.20);
                self.border_focus = Color::rgba(0, 0, 0, 0.36);
                self.selection_fill = Color::rgba(0, 0, 0, 0.14);
            }
        } else if self.is_dark {
            self.bg_selected = Color::rgba(r, g, b, 0.22);
            self.bg_grid_selected = Color::rgba(r, g, b, 0.20);
            self.border_selected = Color::rgba(r, g, b, 0.46);
            self.border_focus = Color::rgba(r, g, b, 0.72);
            self.selection_fill = Color::rgba(r, g, b, 0.28);
        } else {
            self.bg_selected = Color::rgba(r, g, b, 0.14);
            self.bg_grid_selected = Color::rgba(r, g, b, 0.13);
            self.border_selected = Color::rgba(r, g, b, 0.38);
            self.border_focus = Color::rgba(r, g, b, 0.65);
            self.selection_fill = Color::rgba(r, g, b, 0.22);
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
    pub const PRESETS: [(&'static str, SelectionAccent); 7] = [
        ("White", SelectionAccent::White),
        ("Silver", SelectionAccent::Silver),
        ("Blue", SelectionAccent::Blue),
        ("Cyan", SelectionAccent::Cyan),
        ("Purple", SelectionAccent::Purple),
        ("Green", SelectionAccent::Green),
        ("Amber", SelectionAccent::Amber),
    ];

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
            "details" => Self::Details,
            "medium" => Self::MediumIcons,
            "large" => Self::LargeIcons,
            "tiles" => Self::Tiles,
            "columns" => Self::Columns,
            _ => Self::List,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppSettings {
    pub selection_accent: SelectionAccent,
    pub icon_style: IconStyle,
    pub icon_size: IconSizePreset,
    pub row_density: RowDensity,
    pub show_thumbnails: bool,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub show_file_sizes: bool,
    pub show_folder_sizes: bool,
    pub show_tags: bool,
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
    pub default_view_mode: DefaultViewPreset,
    pub single_click_open: bool,
    pub confirm_permanent_delete: bool,
    pub hidden_qa_paths: Vec<std::path::PathBuf>,
    pub pinned_qa_paths: Vec<std::path::PathBuf>,
    pub hidden_recent_paths: Vec<std::path::PathBuf>,
    pub hidden_sidebar_ids: Vec<String>,
    pub pinned_sidebar_paths: Vec<std::path::PathBuf>,
    pub saved_network_locations: Vec<String>,
    pub last_location: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            selection_accent: SelectionAccent::White,
            icon_style: IconStyle::Windows,
            icon_size: IconSizePreset::Default,
            row_density: RowDensity::Default,
            show_thumbnails: true,
            show_hidden: false,
            show_extensions: true,
            show_file_sizes: true,
            show_folder_sizes: true,
            show_tags: false,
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
            default_view_mode: DefaultViewPreset::List,
            single_click_open: false,
            confirm_permanent_delete: true,
            hidden_qa_paths: Vec::new(),
            pinned_qa_paths: Vec::new(),
            hidden_recent_paths: Vec::new(),
            hidden_sidebar_ids: Vec::new(),
            pinned_sidebar_paths: Vec::new(),
            saved_network_locations: Vec::new(),
            last_location: "home".into(),
        }
    }
}

impl AppSettings {
    fn path() -> std::path::PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Velum")
            .join("settings.ini")
    }

    pub fn load() -> Self {
        let mut s = Self::default();
        let Ok(content) = std::fs::read_to_string(Self::path()) else {
            return s;
        };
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
            if let Some((k, v)) = line.split_once('=') {
                let raw_val = v.trim_end_matches('\r');
                let val = raw_val.trim();
                match k.trim() {
                    "selection_accent" => s.selection_accent = SelectionAccent::parse(val),
                    "icon_style" => s.icon_style = IconStyle::parse(val),
                    "icon_size" => s.icon_size = IconSizePreset::parse(val),
                    "row_density" => s.row_density = RowDensity::parse(val),
                    "show_thumbnails" => s.show_thumbnails = val != "0",
                    "show_hidden" => s.show_hidden = val == "1",
                    "show_extensions" => s.show_extensions = val != "0",
                    "show_file_sizes" => s.show_file_sizes = val != "0",
                    "show_folder_sizes" => s.show_folder_sizes = val != "0",
                    "show_tags" => s.show_tags = val == "1",
                    "show_sidebar_drive_storage" => s.show_sidebar_drive_storage = val == "1",
                    "open_tabs_in_dual_pane" => s.open_tabs_in_dual_pane = val == "1",
                    "ctx_open_in_new_pane" => s.ctx_open_in_new_pane = val != "0",
                    "replace_win_e" => s.replace_win_e = val == "1",
                    "spotlight_enabled" => s.spotlight_enabled = val != "0",
                    "spotlight_autostart" => s.spotlight_autostart = val == "1",
                    "spotlight_hotkey" => {
                        if let Some((_, _, canonical)) = parse_spotlight_hotkey(val) {
                            s.spotlight_hotkey = canonical;
                        }
                    }
                    "animations_enabled" => s.animations_enabled = val != "0",
                    "spotlight_animations_enabled" => s.spotlight_animations_enabled = val != "0",
                    "setup_prompted" => s.setup_prompted = val == "1",
                    "startup_page" => s.startup_page = StartupPage::parse(val),
                    "default_view_mode" => s.default_view_mode = DefaultViewPreset::parse(val),
                    "single_click_open" => s.single_click_open = val == "1",
                    "confirm_permanent_delete" => s.confirm_permanent_delete = val != "0",
                    "hidden_qa_path" => push_unique_path(&mut s.hidden_qa_paths, raw_val),
                    "pinned_qa_path" => push_unique_path(&mut s.pinned_qa_paths, raw_val),
                    "hidden_recent_path" => push_unique_path(&mut s.hidden_recent_paths, raw_val),
                    "hidden_sidebar_id" => push_unique_str(&mut s.hidden_sidebar_ids, val),
                    "pinned_sidebar_path" => push_unique_path(&mut s.pinned_sidebar_paths, raw_val),
                    "saved_network" => push_unique_str(&mut s.saved_network_locations, val),
                    "last_location" if !raw_val.is_empty() => s.last_location = raw_val.to_string(),
                    _ => {}
                }
            }
        }
        s
    }

    pub fn save(&self) {
        use std::fmt::Write;
        let p = Self::path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut body = String::with_capacity(1024);
        let _ = writeln!(body, "selection_accent={}", self.selection_accent.serialize());
        let _ = writeln!(body, "icon_style={}", self.icon_style.serialize());
        let _ = writeln!(body, "icon_size={}", self.icon_size.serialize());
        let _ = writeln!(body, "row_density={}", self.row_density.serialize());
        let _ = writeln!(body, "show_thumbnails={}", u8::from(self.show_thumbnails));
        let _ = writeln!(body, "show_hidden={}", u8::from(self.show_hidden));
        let _ = writeln!(body, "show_extensions={}", u8::from(self.show_extensions));
        let _ = writeln!(body, "show_file_sizes={}", u8::from(self.show_file_sizes));
        let _ = writeln!(body, "show_folder_sizes={}", u8::from(self.show_folder_sizes));
        let _ = writeln!(body, "show_tags={}", u8::from(self.show_tags));
        let _ = writeln!(body, "show_sidebar_drive_storage={}", u8::from(self.show_sidebar_drive_storage));
        let _ = writeln!(body, "open_tabs_in_dual_pane={}", u8::from(self.open_tabs_in_dual_pane));
        let _ = writeln!(body, "ctx_open_in_new_pane={}", u8::from(self.ctx_open_in_new_pane));
        let _ = writeln!(body, "replace_win_e={}", u8::from(self.replace_win_e));
        let _ = writeln!(body, "spotlight_enabled={}", u8::from(self.spotlight_enabled));
        let _ = writeln!(body, "spotlight_autostart={}", u8::from(self.spotlight_autostart));
        let _ = writeln!(body, "spotlight_hotkey={}", self.spotlight_hotkey);
        let _ = writeln!(body, "animations_enabled={}", u8::from(self.animations_enabled));
        let _ = writeln!(body, "spotlight_animations_enabled={}", u8::from(self.spotlight_animations_enabled));
        let _ = writeln!(body, "setup_prompted={}", u8::from(self.setup_prompted));
        let _ = writeln!(body, "startup_page={}", self.startup_page.serialize());
        let _ = writeln!(body, "default_view_mode={}", self.default_view_mode.serialize());
        let _ = writeln!(body, "single_click_open={}", u8::from(self.single_click_open));
        let _ = writeln!(body, "confirm_permanent_delete={}", u8::from(self.confirm_permanent_delete));
        let write_sanitized = |out: &mut String, key: &str, val: &str| {
            let _ = write!(out, "{key}=");
            for ch in val.chars() {
                if ch != '\r' && ch != '\n' {
                    out.push(ch);
                }
            }
            out.push('\n');
        };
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
        let tmp = p.with_extension("ini.tmp");
        if std::fs::write(&tmp, &body).is_ok() {
            if std::fs::rename(&tmp, &p).is_err() {
                let _ = std::fs::write(&p, &body);
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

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
}
