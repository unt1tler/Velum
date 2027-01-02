pub mod apps;
pub mod emoji;
pub mod eval;
pub mod timers;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{Receiver, Sender, unbounded};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use parking_lot::{Condvar, Mutex, RwLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    IDWriteTextLayout,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::Shell::{
    SHFILEINFOW, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHGetImageList,
    SHIL_EXTRALARGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetForegroundWindow, IsWindow, SetForegroundWindow,
};
use windows::core::w;

use crate::app::text_input::TextInput;
use crate::fs::search::{
    PcSearchIndex, matches_filters, matches_name_tokens, now_unix_secs, parse_query,
    recv_debounced, tokenize_text,
};
use crate::fs::{FileEntry, IconPayload, enumerate_drives, format_size};
use crate::gfx::{FontKey, Rect, Renderer, SendableD3DDevice, TextAlign, spawn_hardware_device_warmup};
use crate::platform::{
    self, CursorKind, Modifiers, MouseButton, PlatformEvent, Window, WindowHandler,
    foreground_hwnd, paste_to_hwnd, post_wake, run_as_admin,
};
use crate::theme::{self, AppSettings, Color, IconStyle, Palette};

use apps::{
    InstalledApp, ShellRunOutput, discover_installed_apps_streaming, execute_system_command,
    extract_app_icon_payload, launch_in_windows_terminal, launch_installed_app,
    launch_velum_at, load_apps_cache, normalize_icon_payload_to_bgra, open_url_in_browser,
    run_shell_command_captured, save_apps_cache, stable_icon_key,
};
use emoji::search_emojis;
use eval::{
    ColorSwatch, FxRates, SYSTEM_COMMANDS, ShellCommandSpec, SystemCmdKind,
    detect_shell_command, evaluate_instant_with_fx, looks_like_url, url_encode,
};
use timers::{
    CreateTimedSpec, EntryState, SpotlightTimerStore, TimedEntry, TimedKind, format_chip_text,
    format_entry_display, is_timer_related_query, now_epoch_ms, parse_timed_query,
};

const BASE_W: f32 = 600.0;
const PREVIEW_PANEL_W: f32 = 280.0;
const PREVIEW_W: f32 = BASE_W + PREVIEW_PANEL_W;
const SHELL_PAD: f32 = 0.0;
const SHELL_RADIUS: f32 = 16.0;
const PANEL_RADIUS: f32 = 12.0;
const HEADER_H: f32 = 52.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 2.0;
const GROUP_HDR_H: f32 = 24.0;
const GROUP_DIV_H: f32 = 11.0;
const EMOJI_GRID_COLS: usize = 8;
const EMOJI_TILE_H: f32 = 56.0;
const EMOJI_GRID_GAP: f32 = 6.0;
const CARD_PAD_X: f32 = 6.0;
const CARD_INNER_PAD_Y: f32 = 6.0;
const MAX_BODY_H: f32 = 380.0;
const FOOTER_H: f32 = 38.0;
const CANVAS_W: f32 = PREVIEW_W;
const CANVAS_H: f32 = HEADER_H + MAX_BODY_H + FOOTER_H;

fn result_group_name(category: &'static str) -> &'static str {
    match category {
        "Application" => "Applications",
        "Command" => "Commands",
        "File" | "Folder" => "Files",
        "Emoji" => "Emojis",
        "Timer" | "Alarm" | "Reminder" | "Stopwatch" => "Timers & Reminders",
        _ => category,
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

fn windows_root_lower() -> &'static str {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .map(|s| {
                let mut st = s.to_string_lossy().to_ascii_lowercase();
                while st.ends_with('\\') || st.ends_with('/') {
                    st.pop();
                }
                st.push('\\');
                st
            })
            .unwrap_or_else(|| "c:\\windows\\".to_string())
    })
}

const MAX_CLIP_HISTORY: usize = 40;
const INDEX_REFRESH_INTERVAL: Duration = Duration::from_secs(600);

fn velum_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Velum")
}

fn escape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipHistoryKind {
    Text(String),
    Files(Vec<PathBuf>),
    Image { path: PathBuf, w: u32, h: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ClipHistoryItem {
    id: u64,
    kind: ClipHistoryKind,
    title: String,
    preview: String,
    search_low: String,
    pinned: bool,
    ts_unix: u64,
}

fn clip_history_tsv_path() -> PathBuf {
    velum_data_dir().join("spotlight_clipboard.tsv")
}

fn clip_images_dir() -> PathBuf {
    velum_data_dir().join("clip_imgs")
}

fn fnv1a_64(bytes: &[u8], w: u32, h: u32) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in w.to_le_bytes().into_iter().chain(h.to_le_bytes()) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn write_bgra_bmp(path: &Path, w: u32, h: u32, bgra: &[u8]) -> std::io::Result<()> {
    let row_bytes = (w as usize) * 4;
    let img_bytes = row_bytes * (h as usize);
    if w == 0 || h == 0 || bgra.len() < img_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid bitmap",
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_size = (54 + img_bytes) as u32;
    let mut hdr = [0u8; 54];
    hdr[0] = b'B';
    hdr[1] = b'M';
    hdr[2..6].copy_from_slice(&file_size.to_le_bytes());
    hdr[10..14].copy_from_slice(&54u32.to_le_bytes());
    hdr[14..18].copy_from_slice(&40u32.to_le_bytes());
    hdr[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    hdr[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    hdr[26..28].copy_from_slice(&1u16.to_le_bytes());
    hdr[28..30].copy_from_slice(&32u16.to_le_bytes());
    hdr[34..38].copy_from_slice(&(img_bytes as u32).to_le_bytes());
    let mut f = std::fs::File::create(path)?;
    use std::io::Write as _;
    f.write_all(&hdr)?;
    for y in (0..h as usize).rev() {
        let start = y * row_bytes;
        f.write_all(&bgra[start..start + row_bytes])?;
    }
    Ok(())
}

fn bmp_fnv1a_hash(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 54 {
        return None;
    }
    let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?).abs();
    if w <= 0 || h <= 0 {
        return None;
    }
    let row_bytes = (w as usize).checked_mul(4)?;
    let img_bytes = row_bytes.checked_mul(h as usize)?;
    if bytes.len() != 54 + img_bytes {
        return None;
    }
    let pixels = &bytes[54..];
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in (w as u32).to_le_bytes().into_iter().chain((h as u32).to_le_bytes()) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    for y in (0..h as usize).rev() {
        let off = y * row_bytes;
        for &b in &pixels[off..off + row_bytes] {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    Some(hash)
}

fn serialize_clipboard_tsv(items: &VecDeque<ClipHistoryItem>) -> String {
    let mut out = String::new();
    for item in items {
        let (kind_tag, payload) = match &item.kind {
            ClipHistoryKind::Text(t) => ("text", t.clone()),
            ClipHistoryKind::Files(paths) => {
                let joined = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("\n");
                ("files", joined)
            }
            ClipHistoryKind::Image { path, w, h } => {
                ("image", format!("{w}x{h}\t{}", path.to_string_lossy()))
            }
        };
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            item.id,
            kind_tag,
            if item.pinned { "1" } else { "0" },
            item.ts_unix,
            escape_tsv(&item.title),
            escape_tsv(&item.preview),
            escape_tsv(&payload)
        ));
    }
    out
}

fn parse_clipboard_tsv(raw: &str, verify_image_files: bool) -> (VecDeque<ClipHistoryItem>, u64) {
    let mut out = VecDeque::new();
    let mut max_id = 0u64;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 {
            continue;
        }
        let Ok(id) = parts[0].parse::<u64>() else {
            continue;
        };
        let pinned = parts[2] == "1";
        let Ok(ts_unix) = parts[3].parse::<u64>() else {
            continue;
        };
        let title = unescape_tsv(parts[4]);
        let preview = unescape_tsv(parts[5]);
        let payload = unescape_tsv(parts[6]);
        let (kind, search_low) = match parts[1] {
            "text" => {
                if payload.is_empty() {
                    continue;
                }
                let low = payload.to_ascii_lowercase();
                (ClipHistoryKind::Text(payload), low)
            }
            "files" => {
                let paths: Vec<PathBuf> = payload
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect();
                if paths.is_empty() {
                    continue;
                }
                let low = format!("files {}", preview.to_ascii_lowercase());
                (ClipHistoryKind::Files(paths), low)
            }
            "image" => {
                let Some((dims, path_str)) = payload.split_once('\t') else {
                    continue;
                };
                let Some((w_s, h_s)) = dims.split_once('x') else {
                    continue;
                };
                let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) else {
                    continue;
                };
                let path = PathBuf::from(path_str);
                if verify_image_files && !path.is_file() {
                    continue;
                }
                let low = format!("image screenshot {w}x{h}");
                (ClipHistoryKind::Image { path, w, h }, low)
            }
            _ => continue,
        };
        max_id = max_id.max(id);
        out.push_back(ClipHistoryItem {
            id,
            kind,
            title,
            preview,
            search_low,
            pinned,
            ts_unix,
        });
    }
    let _ = enforce_clipboard_order_and_cap(&mut out, MAX_CLIP_HISTORY);
    (out, max_id.saturating_add(1))
}

fn enforce_clipboard_order_and_cap(
    items: &mut VecDeque<ClipHistoryItem>,
    max_items: usize,
) -> Vec<PathBuf> {
    let mut pinned = Vec::with_capacity(items.len());
    let mut unpinned = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        if item.pinned {
            pinned.push(item);
        } else {
            unpinned.push(item);
        }
    }
    items.extend(pinned);
    items.extend(unpinned);

    let mut evicted_imgs = Vec::new();
    while items.len() > max_items {
        let drop_idx = items
            .iter()
            .rposition(|item| !item.pinned)
            .unwrap_or(items.len() - 1);
        if let Some(removed) = items.remove(drop_idx) {
            if let ClipHistoryKind::Image { path, .. } = removed.kind {
                evicted_imgs.push(path);
            }
        }
    }
    evicted_imgs
}

fn load_clipboard_history(path: &Path) -> (VecDeque<ClipHistoryItem>, u64) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return (VecDeque::new(), 1);
    };
    let (items, next_id) = parse_clipboard_tsv(&raw, true);
    cleanup_orphan_clip_images(&clip_images_dir(), &items);
    (items, next_id)
}

fn save_clipboard_history(path: &Path, items: &VecDeque<ClipHistoryItem>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serialize_clipboard_tsv(items);
    let _ = std::fs::write(path, body);
}

fn cleanup_orphan_clip_images(dir: &Path, items: &VecDeque<ClipHistoryItem>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let keep: HashSet<String> = items
        .iter()
        .filter_map(|it| match &it.kind {
            ClipHistoryKind::Image { path, .. } => {
                Some(path.to_string_lossy().to_ascii_lowercase())
            }
            _ => None,
        })
        .collect();
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_file() {
            let low = p.to_string_lossy().to_ascii_lowercase();
            if !keep.contains(&low) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn send_ctrl_v_to_hwnd(prev: Option<HWND>) {
    let Some(target) = prev else {
        return;
    };
    let raw = target.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        unsafe {
            let h = HWND(raw as *mut std::ffi::c_void);
            if !IsWindow(Some(h)).as_bool() {
                return;
            }
            if !SetForegroundWindow(h).as_bool() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
            if GetForegroundWindow() != h {
                return;
            }
            let mk = |vk: VIRTUAL_KEY, up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: if up {
                            KEYEVENTF_KEYUP
                        } else {
                            KEYBD_EVENT_FLAGS(0)
                        },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let inputs = [
                mk(VK_CONTROL, false),
                mk(VK_V, false),
                mk(VK_V, true),
                mk(VK_CONTROL, true),
            ];
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FrecencyEntry {
    count: u32,
    last_unix: u64,
}

struct FrecencyStore {
    path: Option<PathBuf>,
    entries: HashMap<String, FrecencyEntry>,
}

fn frecency_tsv_path() -> PathBuf {
    velum_data_dir().join("spotlight_frecency.tsv")
}

fn frecency_weight(age_secs: u64) -> f64 {
    if age_secs < 3600 {
        4.0
    } else if age_secs < 86_400 {
        2.5
    } else if age_secs < 7 * 86_400 {
        1.5
    } else {
        1.0
    }
}

fn frecency_boost_value(count: u32, last_unix: u64, now_unix: u64) -> u32 {
    if count == 0 {
        return 0;
    }
    let age = now_unix.saturating_sub(last_unix);
    ((count as f64) * frecency_weight(age)).round() as u32
}

impl FrecencyStore {
    fn in_memory() -> Self {
        Self {
            path: None,
            entries: HashMap::new(),
        }
    }

    fn load_default() -> Self {
        Self::load_from(frecency_tsv_path())
    }

    fn load_from(path: PathBuf) -> Self {
        let mut store = Self {
            path: Some(path),
            entries: HashMap::new(),
        };
        if let Some(ref p) = store.path {
            if let Ok(raw) = std::fs::read_to_string(p) {
                store.parse_body(&raw);
            }
        }
        store
    }

    fn parse_body(&mut self, raw: &str) {
        self.entries.clear();
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let (Some(k), Some(c), Some(ts), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let key = unescape_tsv(k);
            let (Ok(count), Ok(last_unix)) = (c.parse::<u32>(), ts.parse::<u64>()) else {
                continue;
            };
            if !key.is_empty() && count > 0 {
                self.entries.insert(key, FrecencyEntry { count, last_unix });
            }
        }
    }

    fn serialize_body(&self) -> String {
        let mut rows: Vec<(&String, &FrecencyEntry)> = self.entries.iter().collect();
        rows.sort_by(|a, b| b.1.last_unix.cmp(&a.1.last_unix).then_with(|| a.0.cmp(b.0)));
        let mut out = String::new();
        for (k, e) in rows {
            out.push_str(&format!("{}\t{}\t{}\n", escape_tsv(k), e.count, e.last_unix));
        }
        out
    }

    fn save(&self) {
        let Some(ref path) = self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.serialize_body());
    }

    fn bump(&mut self, key: &str, now_unix: u64) {
        if key.is_empty() {
            return;
        }
        let ent = self.entries.entry(key.to_string()).or_insert(FrecencyEntry {
            count: 0,
            last_unix: now_unix,
        });
        ent.count = ent.count.saturating_add(1);
        ent.last_unix = now_unix;
        if self.entries.len() > 2000 {
            let mut scored: Vec<(String, u32, u64)> = self
                .entries
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        frecency_boost_value(e.count, e.last_unix, now_unix),
                        e.last_unix,
                    )
                })
                .collect();
            scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            scored.truncate(1500);
            let keep: HashSet<String> = scored.into_iter().map(|(k, _, _)| k).collect();
            self.entries.retain(|k, _| keep.contains(k));
        }
        self.save();
    }

    fn boost(&self, key: &str, now_unix: u64) -> u32 {
        self.entries
            .get(key)
            .map(|e| frecency_boost_value(e.count, e.last_unix, now_unix))
            .unwrap_or(0)
    }

    fn app_key(name: &str) -> String {
        format!("app:{}", name.to_ascii_lowercase())
    }

    fn cmd_key(kind: SystemCmdKind) -> String {
        format!("cmd:{kind:?}")
    }

    fn path_key(path: &Path) -> String {
        format!("path:{}", path.to_string_lossy().to_ascii_lowercase())
    }
}

fn substitute_bang_template(url_template: &str, query: &str) -> String {
    let encoded = url_encode(query.trim());
    if url_template.contains("{query}") {
        url_template.replace("{query}", &encoded)
    } else {
        format!("{url_template}{encoded}")
    }
}

fn match_custom_bang<'a>(
    raw: &'a str,
    bangs: &'a [theme::CustomBang],
) -> Option<(&'a theme::CustomBang, String, &'a str)> {
    let trimmed = raw.trim();
    for bang in bangs {
        let trig = bang.trigger.trim();
        if trig.is_empty() || bang.url_template.trim().is_empty() {
            continue;
        }
        if trimmed.len() > trig.len() {
            if let Some(prefix) = trimmed.get(..trig.len()) {
                if prefix.eq_ignore_ascii_case(trig) {
                    let rest = &trimmed[trig.len()..];
                    if rest.starts_with(char::is_whitespace) {
                        let q = rest.trim();
                        if !q.is_empty() {
                            return Some((bang, substitute_bang_template(&bang.url_template, q), q));
                        }
                    }
                }
            }
        }
    }
    None
}

fn url_host_label(url: &str) -> String {
    let after_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(url)
        .to_string()
}

fn is_valid_spotlight_filename(name: &str) -> bool {
    let t = name.trim();
    if t.is_empty() || t == "." || t == ".." || t.ends_with(' ') || t.ends_with('.') {
        return false;
    }
    !t.chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
}

fn filter_and_rank_file_hits(
    mut hits: Vec<FileEntry>,
    raw_query: &str,
    frecency: Option<(&FrecencyStore, u64)>,
) -> Vec<FileEntry> {
    let q_low = raw_query.trim().to_ascii_lowercase();
    let allow_mui = q_low.contains("mui");
    let allow_winsxs = q_low.contains("winsxs");
    let win_root = windows_root_lower();
    let winsxs = format!("{win_root}winsxs\\");
    let sys32 = format!("{win_root}system32\\");
    let syswow64 = format!("{win_root}syswow64\\");

    hits.retain(|e| {
        let p_low = e.path.to_string_lossy().to_ascii_lowercase();
        if !allow_mui && p_low.ends_with(".mui") {
            return false;
        }
        if !allow_winsxs && p_low.contains(&winsxs) {
            return false;
        }
        true
    });

    let sys32_names: HashSet<String> = hits
        .iter()
        .filter_map(|e| {
            let p_low = e.path.to_string_lossy().to_ascii_lowercase();
            if p_low.starts_with(&sys32) {
                Some(e.name.to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect();

    hits.retain(|e| {
        let p_low = e.path.to_string_lossy().to_ascii_lowercase();
        if p_low.starts_with(&syswow64) {
            return !sys32_names.contains(&e.name.to_ascii_lowercase());
        }
        true
    });

    let q_stem = q_low.strip_suffix(".exe").unwrap_or(&q_low);
    hits.sort_by_cached_key(|e| {
        let n_low = e.name.to_ascii_lowercase();
        let n_stem = n_low.strip_suffix(".exe").unwrap_or(&n_low);
        let p_low = e.path.to_string_lossy().to_ascii_lowercase();
        let in_win = p_low.starts_with(&win_root);
        let tier = if n_low == q_low || n_stem == q_stem {
            if in_win { 1 } else { 0 }
        } else if n_low.starts_with(q_stem) {
            if in_win { 3 } else { 2 }
        } else if !in_win {
            4
        } else {
            5
        };
        let boost = frecency
            .map(|(fs, now)| fs.boost(&FrecencyStore::path_key(&e.path), now))
            .unwrap_or(0);
        (tier, std::cmp::Reverse(boost), p_low.len(), n_low)
    });
    hits.truncate(8);
    hits
}

enum LayoutSlot {
    Divider { y: f32 },
    Header { y: f32, label: &'static str },
    Item { y: f32, idx: usize },
    EmojiGrid { y: f32, start_idx: usize, count: usize },
}

struct SpotlightLayout {
    slots: Vec<LayoutSlot>,
    item_bounds: Vec<(f32, f32)>,
    emoji_range: Option<(usize, usize)>,
    total_h: f32,
}

fn build_spotlight_layout(results: &[SpotlightResult]) -> SpotlightLayout {
    let mut slots = Vec::with_capacity(results.len() + 8);
    let mut item_bounds = Vec::with_capacity(results.len());
    if results.is_empty() {
        return SpotlightLayout {
            slots,
            item_bounds,
            emoji_range: None,
            total_h: 0.0,
        };
    }

    let mut y = CARD_INNER_PAD_Y;
    let mut prev_group: Option<&'static str> = None;
    let mut emoji_range: Option<(usize, usize)> = None;
    let mut idx = 0usize;
    while idx < results.len() {
        let grp = result_group_name(results[idx].category);
        let top_bound;
        if prev_group != Some(grp) {
            if prev_group.is_some() {
                slots.push(LayoutSlot::Divider { y });
                y += GROUP_DIV_H;
            }
            top_bound = y;
            slots.push(LayoutSlot::Header { y, label: grp });
            y += GROUP_HDR_H;
            prev_group = Some(grp);
        } else {
            top_bound = y;
        }
        if grp == "Emojis" {
            let mut end = idx;
            while end < results.len()
                && end - idx < EMOJI_GRID_COLS
                && result_group_name(results[end].category) == "Emojis"
            {
                end += 1;
            }
            let count = end - idx;
            emoji_range = Some(match emoji_range {
                Some((s, n)) => (s, n + count),
                None => (idx, count),
            });
            slots.push(LayoutSlot::EmojiGrid {
                y,
                start_idx: idx,
                count,
            });
            y += EMOJI_TILE_H;
            for _ in 0..count {
                item_bounds.push((top_bound, y));
            }
            if end < results.len() && result_group_name(results[end].category) == "Emojis" {
                y += EMOJI_GRID_GAP;
            }
            idx = end;
        } else {
            slots.push(LayoutSlot::Item { y, idx });
            y += ROW_H;
            item_bounds.push((top_bound, y));
            if idx + 1 < results.len() && result_group_name(results[idx + 1].category) == grp {
                y += ROW_GAP;
            }
            idx += 1;
        }
    }
    let total_h = y + CARD_INNER_PAD_Y;
    SpotlightLayout {
        slots,
        item_bounds,
        emoji_range,
        total_h,
    }
}

#[derive(Clone)]
enum ResultAction {
    CopyText(String),
    LaunchApp(InstalledApp),
    OpenFile(PathBuf),
    OpenFolderInVelum(PathBuf),
    OpenUrl(String),
    RunCommand(SystemCmdKind),
    RunShellInline(ShellCommandSpec),
    OpenShellTerminal {
        spec: ShellCommandSpec,
        cwd: Option<PathBuf>,
        as_admin: bool,
    },
    RevealInVelum(PathBuf),
    RunAsAdmin(PathBuf),
    OpenWith(PathBuf),
    CopyPath(PathBuf),
    PasteText(String),
    CopyLastShellOutput,
    CreateTimed(CreateTimedSpec),
    ToggleTimerPause(u64),
    RestartTimer(u64),
    SnoozeOrAddSeconds { id: u64, secs: u64 },
    DismissTimer(u64),
    ClipCopy(u64),
    ClipPaste(u64),
    ClipTogglePin(u64),
    ClipDelete(u64),
    ClipClearUnpinned,
    CopyFile(PathBuf),
    CompressToZip(PathBuf),
    MoveToTrash(PathBuf),
    BeginRename(PathBuf),
    CommitRename,
    ShowProperties(PathBuf),
}

fn primary_action_label(res: &SpotlightResult) -> &'static str {
    match &res.action {
        ResultAction::CopyText(_) => match res.category {
            "Color" => "Copy color",
            "Time" => "Copy time",
            "Password" => "Copy password",
            "Emoji" => "Copy emoji",
            _ => "Copy result",
        },
        ResultAction::LaunchApp(_) => "Open app",
        ResultAction::OpenFile(_) => "Open file",
        ResultAction::OpenFolderInVelum(_) => "Open folder",
        ResultAction::OpenUrl(_) => "Open page",
        ResultAction::RunCommand(_) => "Run command",
        ResultAction::RunShellInline(_) => "Run command",
        ResultAction::OpenShellTerminal { as_admin: true, .. } => "Run as admin",
        ResultAction::OpenShellTerminal { .. } => "Open terminal",
        ResultAction::RevealInVelum(_) => "Reveal in Velum",
        ResultAction::RunAsAdmin(_) => "Run as admin",
        ResultAction::OpenWith(_) => "Open with",
        ResultAction::CopyPath(_) => "Copy path",
        ResultAction::PasteText(_) => "Paste",
        ResultAction::CopyLastShellOutput => "Copy output",
        ResultAction::CreateTimed(spec) => match spec {
            CreateTimedSpec::Timer { .. } => "Start timer",
            CreateTimedSpec::Alarm { .. } => "Set alarm",
            CreateTimedSpec::Reminder { .. } => "Save reminder",
            CreateTimedSpec::Stopwatch { .. } => "Start stopwatch",
        },
        ResultAction::ToggleTimerPause(_) => {
            if res.title.contains("(Paused)") {
                "Resume"
            } else {
                "Pause"
            }
        }
        ResultAction::RestartTimer(_) => "Restart",
        ResultAction::SnoozeOrAddSeconds { .. } => "Add time",
        ResultAction::DismissTimer(_) => "Dismiss",
        ResultAction::ClipCopy(_) => "Copy",
        ResultAction::ClipPaste(_) => "Paste",
        ResultAction::ClipTogglePin(_) => {
            if res.title.starts_with("Unpin") {
                "Unpin"
            } else {
                "Pin"
            }
        }
        ResultAction::ClipDelete(_) => "Delete",
        ResultAction::ClipClearUnpinned => "Clear history",
        ResultAction::CopyFile(_) => "Copy file",
        ResultAction::CompressToZip(_) => "Compress ZIP",
        ResultAction::MoveToTrash(_) => "Move to Trash",
        ResultAction::BeginRename(_) | ResultAction::CommitRename => "Rename",
        ResultAction::ShowProperties(_) => "Properties",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultVectorIcon {
    None,
    CurrencyExchange,
    GitHub,
    YouTube,
    Emoji,
}

#[derive(Clone)]
struct SpotlightResult {
    title: String,
    subtitle: String,
    category: &'static str,
    icon_glyph: &'static str,
    vector_icon: ResultVectorIcon,
    icon_key: Option<String>,
    color: Option<ColorSwatch>,
    action: ResultAction,
    preview_path: Option<PathBuf>,
    preview_is_dir: bool,
    preview_size: u64,
    preview_text: Option<String>,
}

#[derive(Clone)]
struct PreviewData {
    path: PathBuf,
    snippet: Option<String>,
    image: Option<ID2D1Bitmap1>,
    image_attempted: bool,
}

#[derive(Clone, Copy)]
enum HitKind {
    ClearQuery,
    LiveTimerChip,
    Row(usize),
    TogglePreview,
    ToggleActions,
    ActivatePrimary,
}

struct HitBox {
    rect: Rect,
    kind: HitKind,
    cursor: CursorKind,
}

#[derive(Clone)]
struct ShellOutputState {
    command: String,
    shell_label: &'static str,
    running: bool,
    output: String,
    exit_code: Option<i32>,
    elapsed_ms: u64,
    scroll_y: f32,
    max_scroll: f32,
    cached_layout: Option<(usize, u32, windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, f32)>,
}

struct ActionMenuState {
    target_title: String,
    saved_results: Vec<SpotlightResult>,
    saved_selected: usize,
    saved_scroll: f32,
}

struct RenameState {
    path: PathBuf,
    is_dir: bool,
    saved_query: String,
    error: Option<String>,
}

const MAX_SPOTLIGHT_ICONS: usize = 1024;
const ICON_CACHE_PERSIST_LIMIT: usize = 128;
const ICONS_CACHE_MAGIC: &[u8; 8] = b"VICO0001";
const SPOTLIGHT_CORE_EXTS: &[&str] = &["", "txt", "png", "jpg", "pdf", "zip", "exe", "lnk", "mp4"];

fn apps_cache_path() -> PathBuf {
    velum_data_dir().join("spotlight_apps_v1.bin")
}

fn icons_cache_path() -> PathBuf {
    velum_data_dir().join("spotlight_icons_v1.bin")
}

#[derive(Clone)]
struct CpuIcon {
    width: u32,
    height: u32,
    pixels: Arc<[u8]>,
}

fn load_icons_cache(path: &Path) -> Vec<(String, CpuIcon)> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    if bytes.len() < 12 || &bytes[0..8] != ICONS_CACHE_MAGIC {
        return Vec::new();
    }
    let mut off = 8usize;
    let read_u32 = |buf: &[u8], pos: &mut usize| -> Option<u32> {
        let end = pos.checked_add(4)?;
        let slice = buf.get(*pos..end)?;
        *pos = end;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    };
    let Some(raw_count) = read_u32(&bytes, &mut off) else {
        return Vec::new();
    };
    let count = (raw_count as usize).min(MAX_SPOTLIGHT_ICONS);
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(klen) = read_u32(&bytes, &mut off) else {
            break;
        };
        let Some(kend) = off.checked_add(klen as usize) else {
            break;
        };
        let Some(kslice) = bytes.get(off..kend) else {
            break;
        };
        let Ok(key) = std::str::from_utf8(kslice) else {
            break;
        };
        off = kend;
        let (Some(width), Some(height), Some(plen)) = (
            read_u32(&bytes, &mut off),
            read_u32(&bytes, &mut off),
            read_u32(&bytes, &mut off),
        ) else {
            break;
        };
        if width == 0 || height == 0 || width > 256 || height > 256 {
            break;
        }
        let Some(expected) = width.checked_mul(height).and_then(|v| v.checked_mul(4)) else {
            break;
        };
        if plen != expected {
            break;
        }
        let Some(pend) = off.checked_add(plen as usize) else {
            break;
        };
        let Some(pslice) = bytes.get(off..pend) else {
            break;
        };
        off = pend;
        out.push((
            key.to_string(),
            CpuIcon {
                width,
                height,
                pixels: Arc::from(pslice),
            },
        ));
    }
    out
}

fn save_icons_cache(path: &Path, items: &[(String, CpuIcon)]) {
    if items.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = Vec::with_capacity(items.len() * 10_000 + 16);
    buf.extend_from_slice(ICONS_CACHE_MAGIC);
    let count = items.len().min(MAX_SPOTLIGHT_ICONS);
    buf.extend_from_slice(&(count as u32).to_le_bytes());
    for (key, icon) in items.iter().take(count) {
        let kb = key.as_bytes();
        buf.extend_from_slice(&(kb.len() as u32).to_le_bytes());
        buf.extend_from_slice(kb);
        buf.extend_from_slice(&icon.width.to_le_bytes());
        buf.extend_from_slice(&icon.height.to_le_bytes());
        buf.extend_from_slice(&(icon.pixels.len() as u32).to_le_bytes());
        buf.extend_from_slice(&icon.pixels);
    }
    let tmp = path.with_extension("bin.tmp");
    if let Ok(mut f) = std::fs::File::create(&tmp) {
        if f.write_all(&buf).is_ok() {
            let _ = f.flush();
            drop(f);
            if std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::write(path, &buf);
                let _ = std::fs::remove_file(&tmp);
            }
            return;
        }
    }
    let _ = std::fs::write(path, &buf);
}

fn extract_spotlight_folder_icon_bgra() -> Option<IconPayload> {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            w!("folder"),
            FILE_ATTRIBUTE_DIRECTORY,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        );
        if res != 0 {
            if let Ok(xl) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
                if let Ok(hicon) = xl.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) {
                    if !hicon.is_invalid() {
                        let dec = crate::gfx::decode_hicon_to_bgra(hicon);
                        let _ = DestroyIcon(hicon);
                        if let Some((width, height, pixels)) = dec {
                            return Some(IconPayload::Bgra {
                                width,
                                height,
                                pixels: Arc::from(pixels),
                            });
                        }
                    }
                }
            }
        }
    }
    crate::fs::extract_path_icon_payload(&std::env::temp_dir(), 48, true)
        .and_then(|p| normalize_icon_payload_to_bgra(p, 48))
}

fn seed_spotlight_core_icons(emit: &mut impl FnMut(String, IconPayload)) {
    if let Some(payload) = extract_spotlight_folder_icon_bgra() {
        emit("__folder_sm__".to_string(), payload);
    }
    for &ext in SPOTLIGHT_CORE_EXTS {
        if let Some(raw) = crate::fs::extract_ext_icon_payload(ext, 48) {
            if let Some(payload) = normalize_icon_payload_to_bgra(raw, 48) {
                emit(format!("ext_sm:{ext}"), payload);
            }
        }
    }
}

struct IconLruCache<V> {
    map: HashMap<String, (V, u64)>,
    order: VecDeque<(String, u64)>,
    tick: u64,
    non_core_count: usize,
    cap: usize,
}

impl<V> IconLruCache<V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::with_capacity(cap.min(1024)),
            order: VecDeque::with_capacity(cap.min(1024)),
            tick: 1,
            non_core_count: 0,
            cap,
        }
    }

    fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn get_touch(&mut self, key: &str) -> Option<&V> {
        let stamp = self.tick;
        self.tick = self.tick.saturating_add(1);
        let entry = self.map.get_mut(key)?;
        entry.1 = stamp;
        if !key.starts_with("__") {
            self.order.push_back((key.to_string(), stamp));
            if self.order.len() > self.cap.saturating_mul(4) {
                self.compact_order();
            }
        }
        self.map.get(key).map(|e| &e.0)
    }

    fn insert(&mut self, key: String, val: V) -> Vec<String> {
        let is_core = key.starts_with("__");
        let stamp = self.tick;
        self.tick = self.tick.saturating_add(1);
        if self.map.insert(key.clone(), (val, stamp)).is_none() && !is_core {
            self.non_core_count += 1;
        }
        if !is_core {
            self.order.push_back((key, stamp));
            if self.order.len() > self.cap.saturating_mul(4) {
                self.compact_order();
            }
        }
        let mut evicted = Vec::new();
        while self.non_core_count > self.cap {
            let Some((old_key, old_stamp)) = self.order.pop_front() else {
                break;
            };
            if old_key.starts_with("__") {
                continue;
            }
            if self.map.get(&old_key).is_some_and(|e| e.1 == old_stamp) {
                self.map.remove(&old_key);
                self.non_core_count = self.non_core_count.saturating_sub(1);
                evicted.push(old_key);
            }
        }
        evicted
    }

    fn remove(&mut self, key: &str) -> Option<V> {
        let removed = self.map.remove(key).map(|e| e.0);
        if removed.is_some() && !key.starts_with("__") {
            self.non_core_count = self.non_core_count.saturating_sub(1);
        }
        removed
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.non_core_count = 0;
    }

    fn compact_order(&mut self) {
        let mut active: Vec<(String, u64)> = self
            .map
            .iter()
            .filter(|(k, _)| !k.starts_with("__"))
            .map(|(k, (_, s))| (k.clone(), *s))
            .collect();
        active.sort_unstable_by_key(|(_, s)| *s);
        self.order = active.into();
    }
}

impl<V: Clone> IconLruCache<V> {
    fn snapshot_for_persist(&self, max_items: usize) -> Vec<(String, V)> {
        let mut out = Vec::with_capacity(max_items.min(self.map.len()));
        for (k, (v, _)) in &self.map {
            if k.starts_with("__") || k.starts_with("ext_sm:") {
                out.push((k.clone(), v.clone()));
            }
        }
        let mut rest: Vec<(&String, &V, u64)> = self
            .map
            .iter()
            .filter(|(k, _)| !k.starts_with("__") && !k.starts_with("ext_sm:"))
            .map(|(k, (v, s))| (k, v, *s))
            .collect();
        rest.sort_unstable_by(|a, b| b.2.cmp(&a.2));
        for (k, v, _) in rest {
            if out.len() >= max_items {
                break;
            }
            out.push((k.clone(), v.clone()));
        }
        out
    }
}

enum BgEvent {
    CachedAppsReady(Vec<InstalledApp>),
    CachedIconsReady(Vec<(String, CpuIcon)>),
    AppsReady { apps: Vec<InstalledApp>, is_final: bool },
    IndexReady { complete: bool },
    FxReady(FxRates),
    FileResults {
        gen_id: u64,
        query: String,
        ranked_hits: Vec<FileEntry>,
        raw_hits: Vec<FileEntry>,
    },
    IconReady { key: String, payload: IconPayload, is_prewarm: bool },
    IconFailed { key: String, is_prewarm: bool },
    IconDropped { key: String, gen_id: u64 },
    PreviewReady {
        gen_id: u64,
        path: PathBuf,
        snippet: Option<String>,
        bgra: Option<(u32, u32, Vec<u8>)>,
    },
    ClipHashesReady(Vec<(PathBuf, u64)>),
    ShellOutputReady { gen_id: u64, result: ShellRunOutput },
    ZipFinished { dest: PathBuf, ok: bool, err: Option<String> },
    HwDeviceReady(SendableD3DDevice),
}

enum IconJob {
    SeedCore,
    PrewarmApp { key: String, app: InstalledApp },
    App { key: String, app: InstalledApp, gen_id: u64 },
    Path { key: String, path: PathBuf, is_dir: bool, ext: String, gen_id: u64 },
}

impl IconJob {
    fn key(&self) -> Option<&str> {
        match self {
            Self::SeedCore => None,
            Self::PrewarmApp { key, .. }
            | Self::App { key, .. }
            | Self::Path { key, .. } => Some(key.as_str()),
        }
    }
}

struct IconQueueState {
    urgent: Vec<IconJob>,
    background: VecDeque<IconJob>,
    closed: bool,
}

struct IconPool {
    state: Arc<(Mutex<IconQueueState>, Condvar)>,
}

impl IconPool {
    fn new(search_gen: Arc<AtomicU64>, tx: Sender<BgEvent>) -> Self {
        let state = Arc::new((
            Mutex::new(IconQueueState {
                urgent: Vec::with_capacity(32),
                background: VecDeque::with_capacity(64),
                closed: false,
            }),
            Condvar::new(),
        ));
        for _ in 0..4 {
            let st = state.clone();
            let sgen = search_gen.clone();
            let btx = tx.clone();
            thread::spawn(move || {
                let _com = crate::fs::init_sta();
                loop {
                    let job = {
                        let (lock, cv) = &*st;
                        let mut g = lock.lock();
                        loop {
                            if let Some(j) = g.urgent.pop() {
                                break j;
                            }
                            if let Some(j) = g.background.pop_front() {
                                break j;
                            }
                            if g.closed {
                                return;
                            }
                            cv.wait(&mut g);
                        }
                    };
                    match job {
                        IconJob::SeedCore => {
                            seed_spotlight_core_icons(&mut |key, payload| {
                                let _ = btx.send(BgEvent::IconReady {
                                    key,
                                    payload,
                                    is_prewarm: false,
                                });
                                post_wake();
                            });
                        }
                        IconJob::PrewarmApp { key, app } => {
                            if let Some(payload) = extract_app_icon_payload(&app, 48) {
                                let _ = btx.send(BgEvent::IconReady {
                                    key,
                                    payload,
                                    is_prewarm: true,
                                });
                            } else {
                                let _ = btx.send(BgEvent::IconFailed {
                                    key,
                                    is_prewarm: true,
                                });
                            }
                            post_wake();
                        }
                        IconJob::App { key, app, gen_id } => {
                            if sgen.load(Ordering::Relaxed) != gen_id {
                                let _ = btx.send(BgEvent::IconDropped { key, gen_id });
                                post_wake();
                                continue;
                            }
                            if let Some(payload) = extract_app_icon_payload(&app, 48) {
                                let _ = btx.send(BgEvent::IconReady {
                                    key,
                                    payload,
                                    is_prewarm: false,
                                });
                            } else {
                                let _ = btx.send(BgEvent::IconFailed {
                                    key,
                                    is_prewarm: false,
                                });
                            }
                            post_wake();
                        }
                        IconJob::Path { key, path, is_dir, ext, gen_id } => {
                            if sgen.load(Ordering::Relaxed) != gen_id {
                                let _ = btx.send(BgEvent::IconDropped { key, gen_id });
                                post_wake();
                                continue;
                            }
                            let raw = if matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url") {
                                crate::fs::extract_path_icon_payload(&path, 48, is_dir)
                                    .or_else(|| crate::fs::extract_ext_icon_payload(&ext, 48))
                            } else {
                                crate::fs::extract_ext_icon_payload(&ext, 48)
                            };
                            let bgra = raw.and_then(|p| normalize_icon_payload_to_bgra(p, 48));
                            if let Some(payload) = bgra {
                                let _ = btx.send(BgEvent::IconReady {
                                    key,
                                    payload,
                                    is_prewarm: false,
                                });
                            } else {
                                let _ = btx.send(BgEvent::IconFailed {
                                    key,
                                    is_prewarm: false,
                                });
                            }
                            post_wake();
                        }
                    }
                }
            });
        }
        Self { state }
    }

    fn push_urgent(&self, job: IconJob) {
        let (lock, cv) = &*self.state;
        let mut g = lock.lock();
        if let Some(k) = job.key() {
            g.urgent.retain(|existing| existing.key() != Some(k));
        }
        g.urgent.push(job);
        cv.notify_one();
    }

    fn push_background(&self, job: IconJob) {
        let (lock, cv) = &*self.state;
        let mut g = lock.lock();
        g.background.push_back(job);
        cv.notify_one();
    }
}

impl Drop for IconPool {
    fn drop(&mut self) {
        let (lock, cv) = &*self.state;
        let mut g = lock.lock();
        g.closed = true;
        cv.notify_all();
    }
}

fn draw_cached_single_line(
    cache: &mut HashMap<(String, u8, u32, u32), IDWriteTextLayout>,
    gfx: &Renderer,
    text: &str,
    rect: Rect,
    font: FontKey,
    align: TextAlign,
    color: Color,
) {
    if text.is_empty() || rect.w <= 1.0 || rect.h <= 1.0 || color.a <= 0.0 {
        return;
    }
    let style_tag = ((font as u8) << 2)
        | match align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
    let w_clamped = rect.w.max(1.0);
    let h_clamped = rect.h.max(1.0);
    let w_bits = w_clamped.to_bits();
    let h_bits = h_clamped.to_bits();
    if let Some(layout) = cache.get(&(text.to_string(), style_tag, w_bits, h_bits)) {
        gfx.draw_text_layout(layout, rect.x, rect.y, color);
        return;
    }
    let Some(layout) = gfx.create_single_line_layout(text, font) else {
        gfx.draw_text(text, rect, font, color, align);
        return;
    };
    unsafe {
        let _ = layout.SetMaxWidth(w_clamped);
        let _ = layout.SetMaxHeight(h_clamped);
        let d_align = match align {
            TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        let _ = layout.SetTextAlignment(d_align);
    }
    gfx.draw_text_layout(&layout, rect.x, rect.y, color);
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert((text.to_string(), style_tag, w_bits, h_bits), layout);
}

pub fn run_spotlight_app(start_hidden: bool) {
    platform::run_spotlight(
        start_hidden,
        (BASE_W + SHELL_PAD * 2.0) as i32,
        (HEADER_H + SHELL_PAD * 2.0) as i32,
        move |win| SpotlightApp::new(win, start_hidden),
    );
}

pub struct SpotlightApp {
    hwnd: HWND,
    gfx: Option<Renderer>,
    settings: AppSettings,
    palette: Palette,
    input: TextInput,
    results: Vec<SpotlightResult>,
    cached_layout: SpotlightLayout,
    selected_idx: usize,
    emoji_grid_focused: bool,
    scroll_y: f32,
    target_scroll_y: f32,
    shell_h_anim: f32,
    sel_anim_rect: Option<Rect>,
    sel_target_rect: Option<Rect>,
    last_anim_at: Instant,
    show_preview: bool,
    visible_size: (f32, f32),
    hovered_row: Option<usize>,
    hovered_clear: bool,
    hovered_timer_chip: bool,
    hovered_preview_toggle: bool,
    hovered_actions_toggle: bool,
    hovered_primary_action: bool,
    hits: Vec<HitBox>,

    apps: Vec<InstalledApp>,
    pc_index: Arc<RwLock<Option<PcSearchIndex>>>,
    index_complete: bool,
    last_index_at: Instant,
    index_rebuilding: Arc<AtomicBool>,
    search_gen: Arc<AtomicU64>,
    last_query_for_gen: String,
    file_search_tx: Sender<(u64, String)>,
    cached_file_query: String,
    cached_file_hits: Vec<FileEntry>,
    cached_raw_file_hits: Vec<FileEntry>,
    dispatched_file_query: String,
    pending_rebuild_on_menu_close: bool,
    clipboard_history: VecDeque<ClipHistoryItem>,
    clipboard_path: PathBuf,
    next_clip_id: u64,
    last_clip_seq: u32,
    last_clip_img_hash: Option<u64>,
    clip_img_hashes: HashMap<PathBuf, u64>,
    frecency: Arc<RwLock<FrecencyStore>>,

    icon_cache: IconLruCache<ID2D1Bitmap1>,
    cpu_icon_cache: IconLruCache<CpuIcon>,
    text_layouts: HashMap<(String, u8, u32, u32), IDWriteTextLayout>,
    cat_widths: HashMap<&'static str, f32>,
    requested_icons: HashMap<String, u64>,
    prewarm_pending: usize,
    prewarm_started: bool,
    icons_cache_dirty: bool,
    home_dir: PathBuf,
    icon_pool: IconPool,
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    preview_gen: Arc<AtomicU64>,
    preview_tx: Sender<(u64, PathBuf, bool, u64)>,
    preview_cache: Option<PreviewData>,
    preview_anim: f32,
    preview_target: f32,
    shell_gen: Arc<AtomicU64>,
    shell_output: Option<ShellOutputState>,
    actions_menu: Option<ActionMenuState>,
    rename_target: Option<RenameState>,
    prev_foreground_hwnd: Option<HWND>,
    matcher: Matcher,
    utf_buf: Vec<char>,
    last_device_gen: u64,
    pending_hw_device: Option<SendableD3DDevice>,
    scroll_active_at: Option<Instant>,
    mouse_x: f32,
    mouse_y: f32,
    last_blink_on: bool,
    fx_rates: FxRates,
    timer_store: SpotlightTimerStore,
    is_visible: bool,
    last_timer_tick_decisec: u64,
    bg_services_started: bool,
    hw_warmup_started: bool,
    last_theme_dark: bool,
    last_win_light: bool,
    last_settings_mtime: Option<SystemTime>,
}

impl SpotlightApp {
    fn new(win: &Window, start_hidden: bool) -> Self {
        if start_hidden {
            crate::gfx::prewarm_gfx();
        }
        let settings_mtime = std::fs::metadata(AppSettings::file_path())
            .ok()
            .and_then(|m| m.modified().ok());
        let mut settings = AppSettings::load();
        let win_light = platform::is_windows_light_theme();
        let is_dark = settings.theme_mode.resolve_is_dark(win_light);
        let palette = if is_dark {
            Palette::dark_mica()
        } else {
            Palette::light_mica()
        }
        .with_selection_accent(settings.selection_accent);
        win.set_spotlight_theme_mode(palette.is_dark);

        let gfx = if start_hidden {
            None
        } else {
            let (cw, ch) = win.client_size_px();
            Renderer::new_fast(win.hwnd, cw, ch, win.dpi).ok()
        };

        let (bg_tx, bg_rx) = unbounded::<BgEvent>();
        let (file_search_tx, file_search_rx) = unbounded::<(u64, String)>();
        let (preview_tx, preview_rx) = unbounded::<(u64, PathBuf, bool, u64)>();
        let pc_index: Arc<RwLock<Option<PcSearchIndex>>> = Arc::new(RwLock::new(None));
        let search_gen = Arc::new(AtomicU64::new(0));
        let preview_gen = Arc::new(AtomicU64::new(0));
        let frecency = Arc::new(RwLock::new(FrecencyStore::load_default()));
        let icon_pool = IconPool::new(search_gen.clone(), bg_tx.clone());

        {
            let idx_lock = pc_index.clone();
            let frec_lock = frecency.clone();
            let tx = bg_tx.clone();
            let sgen = search_gen.clone();
            thread::spawn(move || {
                while let Some((gen_id, raw_query)) =
                    recv_debounced(&file_search_rx, Duration::from_millis(12))
                {
                    if sgen.load(Ordering::Relaxed) != gen_id {
                        continue;
                    }
                    let raw_hits = {
                        let guard = idx_lock.read();
                        let Some(ref idx) = *guard else {
                            continue;
                        };
                        let parsed = parse_query(raw_query.trim());
                        idx.query(&[], true, &parsed, 96, gen_id, &sgen)
                    };
                    if sgen.load(Ordering::Relaxed) != gen_id {
                        continue;
                    }
                    let ranked_hits = {
                        let frec = frec_lock.read();
                        filter_and_rank_file_hits(
                            raw_hits.clone(),
                            &raw_query,
                            Some((&*frec, now_unix_secs())),
                        )
                    };
                    if sgen.load(Ordering::Relaxed) == gen_id {
                        let _ = tx.send(BgEvent::FileResults {
                            gen_id,
                            query: raw_query,
                            ranked_hits,
                            raw_hits,
                        });
                        post_wake();
                    }
                }
            });
        }

        {
            let pgen = preview_gen.clone();
            let tx = bg_tx.clone();
            thread::spawn(move || {
                let _com = crate::fs::init_sta();
                while let Some((gen_id, path, is_dir, size)) =
                    recv_debounced(&preview_rx, Duration::from_millis(8))
                {
                    if pgen.load(Ordering::Relaxed) != gen_id {
                        continue;
                    }
                    let mut snippet = None;
                    let mut bgra = None;
                    if !is_dir && path.is_file() {
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif") {
                            bgra = crate::gfx::decode_file_to_bgra(&path, 240);
                        } else if size <= 256 * 1024 {
                            use std::io::Read;
                            if let Ok(f) = std::fs::File::open(&path) {
                                let mut buf = [0u8; 2048];
                                if let Ok(n) = f.take(2048).read(&mut buf) {
                                    let slice = &buf[..n];
                                    if !slice.contains(&0) {
                                        if let Ok(text) = std::str::from_utf8(slice) {
                                            let lines: Vec<&str> = text.lines().take(12).collect();
                                            if !lines.is_empty() {
                                                snippet = Some(lines.join("\n"));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if pgen.load(Ordering::Relaxed) == gen_id {
                        let _ = tx.send(BgEvent::PreviewReady {
                            gen_id,
                            path,
                            snippet,
                            bgra,
                        });
                        post_wake();
                    }
                }
            });
        }

        let fx_rates = FxRates::load_cached_only().unwrap_or_else(FxRates::baseline);

        let mut input = TextInput::new("Search apps, files, math, units, or commands...");
        input.focus(false);

        let clipboard_path = clip_history_tsv_path();
        let (clipboard_history, next_clip_id) = load_clipboard_history(&clipboard_path);

        let mut app = Self {
            hwnd: win.hwnd,
            gfx,
            settings: std::mem::take(&mut settings),
            palette,
            input,
            results: Vec::new(),
            cached_layout: SpotlightLayout {
                slots: Vec::new(),
                item_bounds: Vec::new(),
                emoji_range: None,
                total_h: 0.0,
            },
            selected_idx: 0,
            emoji_grid_focused: false,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            shell_h_anim: HEADER_H,
            sel_anim_rect: None,
            sel_target_rect: None,
            last_anim_at: Instant::now(),
            show_preview: false,
            visible_size: (BASE_W + SHELL_PAD * 2.0, HEADER_H + SHELL_PAD * 2.0),
            hovered_row: None,
            hovered_clear: false,
            hovered_timer_chip: false,
            hovered_preview_toggle: false,
            hovered_actions_toggle: false,
            hovered_primary_action: false,
            hits: Vec::with_capacity(16),
            apps: Vec::new(),
            pc_index,
            index_complete: false,
            last_index_at: Instant::now(),
            index_rebuilding: Arc::new(AtomicBool::new(false)),
            search_gen,
            last_query_for_gen: String::new(),
            file_search_tx,
            cached_file_query: String::new(),
            cached_file_hits: Vec::new(),
            cached_raw_file_hits: Vec::new(),
            dispatched_file_query: String::new(),
            pending_rebuild_on_menu_close: false,
            clipboard_history,
            clipboard_path,
            next_clip_id,
            last_clip_seq: u32::MAX,
            last_clip_img_hash: None,
            clip_img_hashes: HashMap::new(),
            frecency,
            icon_cache: IconLruCache::new(MAX_SPOTLIGHT_ICONS),
            cpu_icon_cache: IconLruCache::new(MAX_SPOTLIGHT_ICONS),
            text_layouts: HashMap::with_capacity(128),
            cat_widths: HashMap::new(),
            requested_icons: HashMap::new(),
            prewarm_pending: 0,
            prewarm_started: false,
            icons_cache_dirty: false,
            home_dir: std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| crate::fs::discover_places().home),
            icon_pool,
            bg_tx,
            bg_rx,
            preview_gen,
            preview_tx,
            preview_cache: None,
            preview_anim: 0.0,
            preview_target: 0.0,
            shell_gen: Arc::new(AtomicU64::new(0)),
            shell_output: None,
            actions_menu: None,
            rename_target: None,
            prev_foreground_hwnd: None,
            matcher: Matcher::new(Config::DEFAULT),
            utf_buf: Vec::with_capacity(64),
            last_device_gen: 0,
            pending_hw_device: None,
            scroll_active_at: None,
            mouse_x: -1.0,
            mouse_y: -1.0,
            last_blink_on: true,
            fx_rates,
            timer_store: SpotlightTimerStore::load_default(),
            is_visible: win.is_visible(),
            last_timer_tick_decisec: 0,
            bg_services_started: false,
            hw_warmup_started: false,
            last_theme_dark: is_dark,
            last_win_light: win_light,
            last_settings_mtime: settings_mtime,
        };
        app.start_background_services();
        if !start_hidden {
            app.ensure_runtime_started(win);
            app.capture_clipboard();
        }
        app.input.steady_caret = !app.animations_enabled();
        app.process_timers(win);
        app
    }

    fn start_background_services(&mut self) {
        if self.bg_services_started {
            return;
        }
        self.bg_services_started = true;

        {
            let tx = self.bg_tx.clone();
            thread::spawn(move || {
                if let Some(cached_apps) = load_apps_cache(&apps_cache_path()) {
                    if !cached_apps.is_empty() {
                        let _ = tx.send(BgEvent::CachedAppsReady(cached_apps));
                        post_wake();
                    }
                }
                let cached_icons = load_icons_cache(&icons_cache_path());
                if !cached_icons.is_empty() {
                    let _ = tx.send(BgEvent::CachedIconsReady(cached_icons));
                    post_wake();
                }
            });
        }

        self.seed_core_icons();

        {
            let tx = self.bg_tx.clone();
            thread::spawn(move || {
                let final_apps = discover_installed_apps_streaming(|early| {
                    let _ = tx.send(BgEvent::AppsReady {
                        apps: early,
                        is_final: false,
                    });
                    post_wake();
                });
                let _ = tx.send(BgEvent::AppsReady {
                    apps: final_apps,
                    is_final: true,
                });
                post_wake();
            });
        }

        self.spawn_index_rebuild();

        if !FxRates::cache_is_fresh() {
            let tx = self.bg_tx.clone();
            thread::spawn(move || {
                if let Some(fresh) = FxRates::fetch_live_or_cached() {
                    let _ = tx.send(BgEvent::FxReady(fresh));
                    post_wake();
                }
            });
        }

        let img_paths: Vec<PathBuf> = self
            .clipboard_history
            .iter()
            .filter_map(|it| match &it.kind {
                ClipHistoryKind::Image { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        if !img_paths.is_empty() {
            let tx = self.bg_tx.clone();
            thread::spawn(move || {
                let mut hashes = Vec::with_capacity(img_paths.len());
                for p in img_paths {
                    if let Some(h) = bmp_fnv1a_hash(&p) {
                        hashes.push((p, h));
                    }
                }
                if !hashes.is_empty() {
                    let _ = tx.send(BgEvent::ClipHashesReady(hashes));
                    post_wake();
                }
            });
        }
    }

    fn spawn_index_rebuild(&mut self) {
        if self.index_rebuilding.swap(true, Ordering::AcqRel) {
            return;
        }
        self.last_index_at = Instant::now();
        let idx_lock = self.pc_index.clone();
        let tx = self.bg_tx.clone();
        let rebuilding = self.index_rebuilding.clone();
        let do_shallow_first = !self.index_complete && idx_lock.read().is_none();
        thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let roots: Vec<PathBuf> = enumerate_drives()
                .into_iter()
                .filter(|d| matches!(d.kind, crate::fs::DriveKind::Fixed | crate::fs::DriveKind::RamDisk))
                .map(|d| d.path)
                .collect();
            if do_shallow_first {
                if let Some(shallow) = PcSearchIndex::build(&roots, false, &cancel) {
                    *idx_lock.write() = Some(shallow);
                    let _ = tx.send(BgEvent::IndexReady { complete: false });
                    post_wake();
                }
            }
            let built = PcSearchIndex::build(&roots, true, &cancel);
            if let Some(full) = built {
                *idx_lock.write() = Some(full);
                rebuilding.store(false, Ordering::Release);
                let _ = tx.send(BgEvent::IndexReady { complete: true });
                post_wake();
            } else {
                rebuilding.store(false, Ordering::Release);
            }
        });
    }

    fn ensure_runtime_started(&mut self, win: &Window) {
        self.start_background_services();
        if self.gfx.is_none() {
            let (cw, ch) = win.client_size_px();
            self.gfx = Renderer::new_fast(win.hwnd, cw.max(1), ch.max(1), win.dpi).ok();
        }
        if self.gfx.is_some() && !self.hw_warmup_started {
            self.hw_warmup_started = true;
            let tx = self.bg_tx.clone();
            spawn_hardware_device_warmup(move |dev| {
                let _ = tx.send(BgEvent::HwDeviceReady(dev));
                post_wake();
            });
        }
    }

    fn seed_core_icons(&mut self) {
        self.icon_pool.push_background(IconJob::SeedCore);
    }

    fn prewarm_top_app_icons(&mut self) {
        if self.prewarm_started || self.apps.is_empty() {
            return;
        }
        self.prewarm_started = true;
        let now_unix = now_unix_secs();
        let mut ranked: Vec<(u32, usize)> = {
            let frec = self.frecency.read();
            self.apps
                .iter()
                .enumerate()
                .map(|(i, a)| (frec.boost(&FrecencyStore::app_key(&a.name), now_unix), i))
                .collect()
        };
        ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut queued = 0usize;
        for (_, idx) in ranked.into_iter().take(40) {
            let app = &self.apps[idx];
            let key = stable_icon_key(app);
            if self.cpu_icon_cache.contains(&key) || self.requested_icons.contains_key(&key) {
                continue;
            }
            self.requested_icons.insert(key.clone(), 0);
            self.icon_pool.push_background(IconJob::PrewarmApp {
                key,
                app: app.clone(),
            });
            queued += 1;
        }
        self.prewarm_pending = queued;
        if queued == 0 && !icons_cache_path().is_file() {
            self.persist_icons_cache_async();
        }
    }

    fn persist_icons_cache_async(&mut self) {
        let snapshot = self.cpu_icon_cache.snapshot_for_persist(ICON_CACHE_PERSIST_LIMIT);
        if snapshot.is_empty() {
            return;
        }
        self.icons_cache_dirty = false;
        thread::spawn(move || {
            save_icons_cache(&icons_cache_path(), &snapshot);
        });
    }

    fn upload_icon(&mut self, key: String, payload: IconPayload) {
        let Some(IconPayload::Bgra { width, height, pixels }) =
            normalize_icon_payload_to_bgra(payload, 48)
        else {
            self.requested_icons.remove(&key);
            return;
        };

        let cpu_evicted = self.cpu_icon_cache.insert(
            key.clone(),
            CpuIcon {
                width,
                height,
                pixels: pixels.clone(),
            },
        );
        for old in cpu_evicted {
            self.icon_cache.remove(&old);
            self.requested_icons.remove(&old);
        }
        self.icons_cache_dirty = true;

        if let Some(ref gfx) = self.gfx {
            let inserted = if let Some(bmp) = gfx.create_bitmap_from_bgra(width, height, &pixels) {
                let evicted = self.icon_cache.insert(key.clone(), bmp);
                for old in evicted {
                    self.requested_icons.remove(&old);
                }
                true
            } else {
                false
            };
            if !inserted {
                self.cpu_icon_cache.remove(&key);
                self.requested_icons.remove(&key);
            }
        }
    }

    fn push_clip_item(
        &mut self,
        kind: ClipHistoryKind,
        title: String,
        preview: String,
        search_low: String,
    ) {
        let now_s = now_unix_secs();
        let existing_pos = self.clipboard_history.iter().position(|it| it.kind == kind);
        let pinned = existing_pos
            .and_then(|i| self.clipboard_history.get(i))
            .is_some_and(|it| it.pinned);
        let id = existing_pos
            .and_then(|i| self.clipboard_history.remove(i))
            .map(|it| it.id)
            .unwrap_or_else(|| {
                let next = self.next_clip_id;
                self.next_clip_id = self.next_clip_id.saturating_add(1);
                next
            });
        self.clipboard_history.push_front(ClipHistoryItem {
            id,
            kind,
            title,
            preview,
            search_low,
            pinned,
            ts_unix: now_s,
        });
        let evicted = enforce_clipboard_order_and_cap(&mut self.clipboard_history, MAX_CLIP_HISTORY);
        for p in evicted {
            self.clip_img_hashes.remove(&p);
            let _ = std::fs::remove_file(p);
        }
        save_clipboard_history(&self.clipboard_path, &self.clipboard_history);
    }

    fn capture_clipboard(&mut self) {
        let seq = platform::clipboard_sequence_number();
        if seq == self.last_clip_seq {
            return;
        }
        self.last_clip_seq = seq;

        if platform::has_clipboard_files() {
            if let Some((paths, _is_cut)) = platform::get_clipboard_files() {
                if !paths.is_empty() {
                    let first_name = paths[0]
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| paths[0].to_string_lossy().into_owned());
                    let title = if paths.len() == 1 {
                        first_name
                    } else {
                        format!("{} files ({}, ...)", paths.len(), first_name)
                    };
                    let preview = paths
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let search_low = format!("files {}", preview.to_ascii_lowercase());
                    self.push_clip_item(ClipHistoryKind::Files(paths), title, preview, search_low);
                    return;
                }
            }
        }

        if let Some(txt) = platform::get_clipboard_text_capped(16_384) {
            let trimmed = txt.trim().to_string();
            if !trimmed.is_empty() && trimmed.len() <= 8192 {
                let title: String = trimmed
                    .lines()
                    .next()
                    .unwrap_or(&trimmed)
                    .chars()
                    .take(80)
                    .collect();
                let search_low = trimmed.to_ascii_lowercase();
                self.push_clip_item(ClipHistoryKind::Text(trimmed.clone()), title, trimmed, search_low);
                return;
            }
        }

        if let Some((bgra, w, h)) = platform::get_clipboard_image_rgba(256) {
            let hash = fnv1a_64(&bgra, w, h);
            if self.last_clip_img_hash == Some(hash) {
                return;
            }
            if let Some(existing_idx) = self.clipboard_history.iter().position(|it| {
                matches!(
                    &it.kind,
                    ClipHistoryKind::Image { path, w: ew, h: eh }
                        if *ew == w && *eh == h && self.clip_img_hashes.get(path) == Some(&hash)
                )
            }) {
                self.last_clip_img_hash = Some(hash);
                if let Some(mut item) = self.clipboard_history.remove(existing_idx) {
                    item.ts_unix = now_unix_secs();
                    self.clipboard_history.push_front(item);
                    let evicted = enforce_clipboard_order_and_cap(&mut self.clipboard_history, MAX_CLIP_HISTORY);
                    for p in evicted {
                        self.clip_img_hashes.remove(&p);
                        let _ = std::fs::remove_file(p);
                    }
                    save_clipboard_history(&self.clipboard_path, &self.clipboard_history);
                }
                return;
            }
            let id = self.next_clip_id;
            let file_name = format!("clip_{id}_{}.bmp", now_unix_secs());
            let img_path = clip_images_dir().join(file_name);
            if write_bgra_bmp(&img_path, w, h, &bgra).is_ok() {
                self.last_clip_img_hash = Some(hash);
                self.clip_img_hashes.insert(img_path.clone(), hash);
                let title = format!("Clipboard Image ({w}×{h})");
                let preview = img_path.to_string_lossy().into_owned();
                let search_low = format!("image screenshot {w}x{h}");
                self.push_clip_item(
                    ClipHistoryKind::Image { path: img_path, w, h },
                    title,
                    preview,
                    search_low,
                );
            }
        }
    }

    fn animations_enabled(&self) -> bool {
        self.settings.spotlight_animations_enabled && platform::animations_enabled()
    }

    fn snap_all_animations(&mut self) {
        self.scroll_y = self.target_scroll_y;
        self.preview_anim = self.preview_target;
        self.shell_h_anim = self.body_raw_height();
        self.sel_anim_rect = self.sel_target_rect;
    }

    fn refresh_theme(&mut self, win: &Window, force: bool) {
        let settings_mtime = std::fs::metadata(AppSettings::file_path())
            .ok()
            .and_then(|m| m.modified().ok());
        let win_light = platform::is_windows_light_theme();
        if !force && settings_mtime == self.last_settings_mtime && win_light == self.last_win_light {
            return;
        }
        self.last_settings_mtime = settings_mtime;
        self.last_win_light = win_light;
        self.settings = AppSettings::load();
        let anims_on = self.animations_enabled();
        self.input.steady_caret = !anims_on;
        if !anims_on {
            self.snap_all_animations();
        }
        let is_dark = self.settings.theme_mode.resolve_is_dark(win_light);
        self.palette = if is_dark {
            Palette::dark_mica()
        } else {
            Palette::light_mica()
        }
        .with_selection_accent(self.settings.selection_accent);
        if self.palette.is_dark != self.last_theme_dark {
            self.last_theme_dark = self.palette.is_dark;
            win.set_spotlight_theme_mode(self.palette.is_dark);
        }
        win.request_paint();
    }

    fn is_preview_layout_open(&self) -> bool {
        self.show_preview || self.preview_anim > 0.005
    }

    fn body_raw_height(&self) -> f32 {
        if self.results.is_empty() {
            if self.input.text.trim().is_empty() {
                HEADER_H
            } else {
                HEADER_H + 64.0 + FOOTER_H
            }
        } else {
            let body_h = (self.cached_layout.total_h + 8.0).min(MAX_BODY_H);
            HEADER_H + body_h + FOOTER_H
        }
    }

    fn sync_layout(&mut self) {
        self.cached_layout = build_spotlight_layout(&self.results);
    }

    fn is_in_emoji_grid(&self, idx: usize) -> bool {
        self.cached_layout
            .emoji_range
            .is_some_and(|(s, n)| idx >= s && idx < s + n)
    }

    fn step_selection_vertical(&mut self, down: bool) {
        let len = self.results.len();
        if len == 0 {
            return;
        }
        let next = if let Some((e_start, e_len)) = self.cached_layout.emoji_range {
            if self.selected_idx >= e_start && self.selected_idx < e_start + e_len {
                let rel = self.selected_idx - e_start;
                let row = rel / EMOJI_GRID_COLS;
                let last_row = (e_len - 1) / EMOJI_GRID_COLS;
                if down {
                    if row < last_row {
                        e_start + (rel + EMOJI_GRID_COLS).min(e_len - 1)
                    } else if e_start + e_len < len {
                        e_start + e_len
                    } else {
                        self.selected_idx
                    }
                } else if row > 0 {
                    e_start + rel - EMOJI_GRID_COLS
                } else if e_start > 0 {
                    e_start - 1
                } else {
                    0
                }
            } else if !down && self.selected_idx == e_start + e_len && e_len > 0 {
                let last_row = (e_len - 1) / EMOJI_GRID_COLS;
                e_start + last_row * EMOJI_GRID_COLS
            } else if down {
                (self.selected_idx + 1).min(len - 1)
            } else {
                self.selected_idx.saturating_sub(1)
            }
        } else if down {
            (self.selected_idx + 1).min(len - 1)
        } else {
            self.selected_idx.saturating_sub(1)
        };
        self.selected_idx = next;
        self.emoji_grid_focused = self.is_in_emoji_grid(next);
        self.ensure_selected_visible();
        self.refresh_preview_cache();
    }

    fn step_selection_horizontal(&mut self, right: bool) -> bool {
        let Some((e_start, e_len)) = self.cached_layout.emoji_range else {
            return false;
        };
        if e_len == 0 || self.selected_idx < e_start || self.selected_idx >= e_start + e_len {
            return false;
        }
        let at_input_end =
            self.input.cursor >= self.input.text.len() && self.input.selection_range().is_none();
        if !self.emoji_grid_focused && !(right && at_input_end) {
            return false;
        }
        let rel = self.selected_idx - e_start;
        if !right && self.emoji_grid_focused && rel == 0 && self.input.focused {
            self.emoji_grid_focused = false;
            return false;
        }
        let next_rel = if right {
            if !self.emoji_grid_focused {
                rel
            } else {
                (rel + 1) % e_len
            }
        } else {
            (rel + e_len - 1) % e_len
        };
        self.selected_idx = e_start + next_rel;
        self.emoji_grid_focused = true;
        self.ensure_selected_visible();
        self.refresh_preview_cache();
        true
    }

    fn current_shell_rect(&self, cw: f32, ch: f32) -> Rect {
        let has_rows = !self.results.is_empty();
        let t = if has_rows { ease_out_cubic(self.preview_anim) } else { 0.0 };
        let base_h = if self.animations_enabled() {
            self.shell_h_anim.max(HEADER_H)
        } else {
            self.body_raw_height()
        };
        let card_w = (BASE_W + PREVIEW_PANEL_W * t).min((cw - SHELL_PAD * 2.0).max(80.0));
        let open_h = if has_rows { base_h.max(356.0) } else { base_h };
        let card_h = (base_h + (open_h - base_h) * t).min((ch - SHELL_PAD * 2.0).max(HEADER_H));
        let ox = ((cw - card_w) * 0.5).max(SHELL_PAD);
        Rect::new(ox, SHELL_PAD, card_w, card_h)
    }

    fn target_window_size(&self) -> (f32, f32) {
        (CANVAS_W + SHELL_PAD * 2.0, CANVAS_H + SHELL_PAD * 2.0)
    }

    fn set_preview_open(&mut self, win: &Window, open: bool) {
        self.show_preview = open;
        self.preview_target = if open { 1.0 } else { 0.0 };
        if !self.animations_enabled() {
            self.preview_anim = self.preview_target;
        } else if (self.preview_anim - self.preview_target).abs() > 0.002 {
            self.last_anim_at = Instant::now();
        }
        self.refresh_preview_cache();
        win.request_paint();
    }

    fn body_view_height(&self) -> f32 {
        let shell_h = self.current_shell_rect(self.visible_size.0, self.visible_size.1).h;
        (shell_h - HEADER_H - FOOTER_H - 8.0).max(24.0)
    }

    fn ensure_selected_visible(&mut self) {
        let layout = &self.cached_layout;
        let view_h = self.body_view_height().min(MAX_BODY_H - 8.0);
        let max_scroll = (layout.total_h - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_scroll);
        if let Some(&(top_y, bot_y)) = layout.item_bounds.get(self.selected_idx) {
            if top_y - CARD_INNER_PAD_Y < self.target_scroll_y {
                self.target_scroll_y = (top_y - CARD_INNER_PAD_Y).clamp(0.0, max_scroll);
                self.scroll_y = self.target_scroll_y;
            } else if bot_y + CARD_INNER_PAD_Y > self.target_scroll_y + view_h {
                self.target_scroll_y = (bot_y + CARD_INNER_PAD_Y - view_h).clamp(0.0, max_scroll);
                self.scroll_y = self.target_scroll_y;
            }
        }
    }

    fn process_timers(&mut self, win: &Window) {
        let now_ms = now_epoch_ms();
        let fired = self.timer_store.tick_at(now_ms);
        let any_new_fired = !fired.is_empty();
        if fired.len() == 1 {
            let (_, title, body) = &fired[0];
            platform::show_spotlight_notification(self.hwnd, title, body);
        } else if fired.len() > 1 {
            let summary_title = format!("{} timers finished", fired.len());
            let summary_body = fired
                .iter()
                .map(|(_, title, _)| title.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            platform::show_spotlight_notification(self.hwnd, &summary_title, &summary_body);
        }
        if !self.is_visible {
            return;
        }
        let decisec = now_ms / 100;
        let sec = now_ms / 1000;
        let has_running_sw = self
            .timer_store
            .entries()
            .iter()
            .any(|e| matches!(e.kind, TimedKind::Stopwatch { running: true, .. }));
        let should_tick = if has_running_sw {
            decisec != self.last_timer_tick_decisec
        } else {
            (decisec / 10) != (self.last_timer_tick_decisec / 10)
        };
        if any_new_fired {
            self.last_timer_tick_decisec = decisec;
            if self.actions_menu.is_none() {
                self.rebuild_results_inner(win, true);
            }
            win.request_paint();
        } else if should_tick && self.timer_store.has_any() {
            let _ = sec;
            self.last_timer_tick_decisec = decisec;
            self.refresh_live_timer_rows(now_ms);
            win.request_paint();
        }
    }

    fn timed_entry_to_result(entry: &TimedEntry, now_ms: u64) -> SpotlightResult {
        let (title, subtitle, category, fired) = format_entry_display(entry, now_ms);
        let icon_glyph = match &entry.kind {
            TimedKind::Timer { .. } => theme::icons::CLOCK,
            TimedKind::Alarm { .. } => theme::icons::CLOCK,
            TimedKind::Reminder { .. } => theme::icons::PIN,
            TimedKind::Stopwatch { .. } => theme::icons::CLOCK,
        };
        let action = if fired {
            ResultAction::DismissTimer(entry.id)
        } else {
            match &entry.kind {
                TimedKind::Timer { .. } | TimedKind::Stopwatch { .. } => {
                    ResultAction::ToggleTimerPause(entry.id)
                }
                TimedKind::Alarm { .. } | TimedKind::Reminder { .. } => {
                    ResultAction::DismissTimer(entry.id)
                }
            }
        };
        SpotlightResult {
            title,
            subtitle,
            category,
            icon_glyph,
            vector_icon: ResultVectorIcon::None,
            icon_key: None,
            color: None,
            action,
            preview_path: None,
            preview_is_dir: false,
            preview_size: 0,
            preview_text: None,
        }
    }

    fn create_spec_to_result(spec: CreateTimedSpec, now_ms: u64) -> SpotlightResult {
        let now_secs = now_ms / 1000;
        match &spec {
            CreateTimedSpec::Timer { duration_secs, label } => SpotlightResult {
                title: format!("Start {} Timer · {label}", timers::format_hms(*duration_secs)),
                subtitle: "Persistent countdown on top of search · Survives restart".to_string(),
                category: "Timer",
                icon_glyph: theme::icons::CLOCK,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::CreateTimed(spec),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            },
            CreateTimedSpec::Alarm {
                target_epoch_secs,
                hour,
                minute,
                label,
            } => {
                let (t12, _) = eval::format_clock_12_and_24((*hour * 60 + *minute) as i32);
                let when = timers::format_local_datetime(*target_epoch_secs, now_secs);
                let rem = timers::format_relative_short(target_epoch_secs.saturating_sub(now_secs));
                SpotlightResult {
                    title: format!("Set Alarm · {t12} ({label})"),
                    subtitle: format!("Rings {when} (in {rem}) · Persists across restart"),
                    category: "Alarm",
                    icon_glyph: theme::icons::CLOCK,
                    vector_icon: ResultVectorIcon::None,
                    icon_key: None,
                    color: None,
                    action: ResultAction::CreateTimed(spec),
                    preview_path: None,
                    preview_is_dir: false,
                    preview_size: 0,
                    preview_text: None,
                }
            }
            CreateTimedSpec::Reminder { due_epoch_secs, label } => {
                let when = timers::format_local_datetime(*due_epoch_secs, now_secs);
                let rem = timers::format_relative_short(due_epoch_secs.saturating_sub(now_secs));
                SpotlightResult {
                    title: format!("Remind · {label}"),
                    subtitle: format!("{when} (in {rem}) · Persists across restart"),
                    category: "Reminder",
                    icon_glyph: theme::icons::PIN,
                    vector_icon: ResultVectorIcon::None,
                    icon_key: None,
                    color: None,
                    action: ResultAction::CreateTimed(spec),
                    preview_path: None,
                    preview_is_dir: false,
                    preview_size: 0,
                    preview_text: None,
                }
            }
            CreateTimedSpec::Stopwatch { label } => SpotlightResult {
                title: format!("Start {label}"),
                subtitle: "Persistent elapsed timer · Counts even across restarts".to_string(),
                category: "Stopwatch",
                icon_glyph: theme::icons::CLOCK,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::CreateTimed(spec),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            },
        }
    }

    fn append_timer_entries(&self, out: &mut Vec<SpotlightResult>, now_ms: u64) {
        let mut entries: Vec<&TimedEntry> = self.timer_store.entries().iter().collect();
        entries.sort_by_key(|e| {
            let state_rank = match e.state {
                EntryState::Fired => 0u8,
                EntryState::Active => 1u8,
                EntryState::Paused => 2u8,
            };
            let kind_rank = match &e.kind {
                TimedKind::Timer { .. } => 0u8,
                TimedKind::Stopwatch { .. } => 1u8,
                TimedKind::Alarm { .. } => 2u8,
                TimedKind::Reminder { .. } => 3u8,
            };
            (state_rank, kind_rank, std::cmp::Reverse(e.id))
        });
        for e in entries {
            out.push(Self::timed_entry_to_result(e, now_ms));
        }
    }

    fn refresh_live_timer_rows(&mut self, now_ms: u64) {
        for r in &mut self.results {
            let tid = match r.action {
                ResultAction::ToggleTimerPause(id) | ResultAction::DismissTimer(id) => Some(id),
                _ => None,
            };
            if let Some(id) = tid {
                if let Some(entry) = self.timer_store.entries().iter().find(|e| e.id == id) {
                    let (title, subtitle, _, _) = format_entry_display(entry, now_ms);
                    r.title = title;
                    r.subtitle = subtitle;
                }
            }
        }
    }

    fn active_header_timer(&self) -> Option<&TimedEntry> {
        let entries = self.timer_store.entries();
        entries
            .iter()
            .find(|e| e.state == EntryState::Fired)
            .or_else(|| {
                entries.iter().find(|e| {
                    e.state == EntryState::Active && matches!(e.kind, TimedKind::Timer { .. })
                })
            })
            .or_else(|| {
                entries.iter().find(|e| {
                    e.state == EntryState::Active && matches!(e.kind, TimedKind::Stopwatch { running: true, .. })
                })
            })
            .or_else(|| entries.iter().find(|e| e.state == EntryState::Active))
    }

    fn header_geometry(
        &self,
        gfx: Option<&Renderer>,
        shell_r: Rect,
    ) -> (Rect, Option<(Rect, String, bool)>, Rect) {
        let ox = shell_r.x;
        let oy = shell_r.y;
        let w = shell_r.w;
        let clear_r = Rect::new(ox + w - 34.0, oy + (HEADER_H - 20.0) * 0.5, 20.0, 20.0);
        let right_edge = if self.input.text.is_empty() {
            ox + w - 14.0
        } else {
            clear_r.x - 6.0
        };

        let chip = if !self.input.text.is_empty() {
            self.active_header_timer().map(|entry| {
                let text = format_chip_text(entry, now_epoch_ms());
                let urgent = entry.state == EntryState::Fired;
                let text_w = gfx
                    .map(|g| g.measure_text(&text, FontKey::Ui11))
                    .unwrap_or_else(|| (text.len() as f32) * 6.5);
                let chip_w = (24.0 + text_w + 10.0).clamp(64.0, 172.0);
                let chip_h = 24.0;
                let chip_r = Rect::new(
                    (right_edge - chip_w).max(ox + 150.0),
                    oy + (HEADER_H - chip_h) * 0.5,
                    chip_w,
                    chip_h,
                );
                (chip_r, text, urgent)
            })
        } else {
            None
        };

        let inp_end = chip
            .as_ref()
            .map(|(cr, _, _)| cr.x - 8.0)
            .unwrap_or(right_edge);
        let inp_r = Rect::new(ox + 44.0, oy, (inp_end - (ox + 44.0)).max(80.0), HEADER_H);
        (inp_r, chip, clear_r)
    }

    fn clear_hover_state(&mut self) {
        self.hovered_row = None;
        self.hovered_clear = false;
        self.hovered_timer_chip = false;
        self.hovered_preview_toggle = false;
        self.hovered_actions_toggle = false;
        self.hovered_primary_action = false;
    }

    fn show_bar(&mut self, win: &Window) {
        let fg = foreground_hwnd();
        if fg != Some(self.hwnd) {
            self.prev_foreground_hwnd = fg;
        }
        self.is_visible = true;
        self.refresh_theme(win, false);
        let was_started = self.bg_services_started;
        self.ensure_runtime_started(win);
        if was_started
            && self.last_index_at.elapsed() >= INDEX_REFRESH_INTERVAL
            && !self.index_rebuilding.load(Ordering::Acquire)
        {
            self.spawn_index_rebuild();
        }
        self.capture_clipboard();
        self.process_timers(win);
        self.search_gen.fetch_add(1, Ordering::Relaxed);
        self.preview_gen.fetch_add(1, Ordering::Relaxed);
        self.last_query_for_gen.clear();
        self.shell_gen.fetch_add(1, Ordering::Relaxed);
        self.dispatched_file_query.clear();
        self.cached_file_query.clear();
        self.cached_file_hits.clear();
        self.cached_raw_file_hits.clear();
        self.pending_rebuild_on_menu_close = false;
        self.rename_target = None;
        self.clear_hover_state();
        self.input.blur();
        self.input.set_text("", false);
        self.input.focus(false);
        self.results.clear();
        self.rebuild_results(win);
        let (w, h) = self.target_window_size();
        self.visible_size = (w, h);
        win.position_spotlight_hidden(w, h);
        let win_dpi = Window {
            hwnd: win.hwnd,
            dpi: win.current_dpi(),
        };
        let win = &win_dpi;
        self.selected_idx = 0;
        self.shell_h_anim = self.body_raw_height();
        self.sel_anim_rect = None;
        self.sel_target_rect = None;
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        self.last_anim_at = Instant::now();
        self.scroll_active_at = None;
        self.show_preview = false;
        self.preview_anim = 0.0;
        self.preview_target = 0.0;
        self.preview_cache = None;
        self.shell_output = None;
        self.actions_menu = None;
        self.render(win);
        win.reveal_spotlight();
    }

    fn hide_bar(&mut self, win: &Window) {
        self.is_visible = false;
        self.search_gen.fetch_add(1, Ordering::Relaxed);
        self.preview_gen.fetch_add(1, Ordering::Relaxed);
        self.last_query_for_gen.clear();
        self.shell_gen.fetch_add(1, Ordering::Relaxed);
        self.dispatched_file_query.clear();
        self.cached_file_query.clear();
        self.cached_file_hits.clear();
        self.cached_raw_file_hits.clear();
        self.pending_rebuild_on_menu_close = false;
        self.rename_target = None;
        self.clear_hover_state();
        self.input.blur();
        self.input.set_text("", false);
        self.results.clear();
        self.text_layouts.clear();
        self.sync_layout();
        self.selected_idx = 0;
        self.shell_h_anim = self.body_raw_height();
        self.sel_anim_rect = None;
        self.sel_target_rect = None;
        self.emoji_grid_focused = false;
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        self.scroll_active_at = None;
        self.show_preview = false;
        self.preview_anim = 0.0;
        self.preview_target = 0.0;
        self.preview_cache = None;
        self.shell_output = None;
        self.actions_menu = None;
        if self.icons_cache_dirty {
            self.persist_icons_cache_async();
        }
        win.hide_window();
    }

    fn rebuild_results(&mut self, win: &Window) {
        self.rebuild_results_inner(win, false);
    }

    fn rebuild_results_inner(&mut self, win: &Window, preserve_selection: bool) {
        let prev_selected_key = if preserve_selection {
            self.results
                .get(self.selected_idx)
                .map(|r| (r.category, r.title.clone()))
        } else {
            None
        };
        let prev_moved = preserve_selection
            && (self.selected_idx > 0 || self.scroll_y > 0.5 || self.emoji_grid_focused);
        let prev_scroll = self.scroll_y;

        self.actions_menu = None;
        self.hovered_row = None;
        let raw = self.input.text.trim();
        let current_gen = if raw != self.last_query_for_gen {
            self.last_query_for_gen = raw.to_string();
            self.search_gen.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            self.search_gen.load(Ordering::Relaxed)
        };
        let now_ms = now_epoch_ms();
        let mut out = Vec::with_capacity(24);
        if raw.is_empty() {
            self.dispatched_file_query.clear();
            self.cached_file_query.clear();
            self.cached_file_hits.clear();
            self.cached_raw_file_hits.clear();
            self.append_timer_entries(&mut out, now_ms);
            self.results = out;
            self.sync_layout();
            self.selected_idx = 0;
            self.emoji_grid_focused = false;
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.show_preview = false;
            self.preview_anim = 0.0;
            self.preview_target = 0.0;
            self.preview_cache = None;
            win.request_paint();
            return;
        }

        let timed_spec = parse_timed_query(raw, now_ms);
        let timed_related = is_timer_related_query(raw);
        if let Some(spec) = timed_spec.clone() {
            out.push(Self::create_spec_to_result(spec, now_ms));
        }
        if (timed_spec.is_some() || timed_related) && self.timer_store.has_any() {
            self.append_timer_entries(&mut out, now_ms);
        }

        if let Some(shell_spec) = detect_shell_command(raw) {
            out.push(SpotlightResult {
                title: format!("Run \"{}\"", shell_spec.display),
                subtitle: format!("Execute via {} & view live output", shell_spec.shell_label),
                category: "Terminal",
                icon_glyph: theme::icons::TERMINAL,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::RunShellInline(shell_spec.clone()),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
            out.push(SpotlightResult {
                title: format!("Open \"{}\" in Terminal", shell_spec.display),
                subtitle: "Launch interactive Windows Terminal window".into(),
                category: "Terminal",
                icon_glyph: theme::icons::TERMINAL,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::OpenShellTerminal {
                    spec: shell_spec,
                    cwd: None,
                    as_admin: false,
                },
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
        }

        if let Some(ev) = evaluate_instant_with_fx(raw, &self.fx_rates) {
            let (icon_glyph, vector_icon) = match ev.kind {
                eval::EvalKind::Currency => (theme::icons::SWITCH, ResultVectorIcon::CurrencyExchange),
                eval::EvalKind::Conversion => (theme::icons::SWITCH, ResultVectorIcon::None),
                eval::EvalKind::Calculation => (theme::icons::CALCULATOR, ResultVectorIcon::None),
                eval::EvalKind::Color => (theme::icons::TAG, ResultVectorIcon::None),
                eval::EvalKind::DateTime => (theme::icons::CLOCK, ResultVectorIcon::None),
                eval::EvalKind::Utility => (theme::icons::CODE, ResultVectorIcon::None),
                eval::EvalKind::Password => (theme::icons::KEY, ResultVectorIcon::None),
                eval::EvalKind::ShellCommand => (theme::icons::TERMINAL, ResultVectorIcon::None),
            };
            out.push(SpotlightResult {
                title: ev.title,
                subtitle: ev.subtitle,
                category: ev.category,
                icon_glyph,
                vector_icon,
                icon_key: None,
                color: ev.color,
                action: ResultAction::CopyText(ev.copy_value),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
        }

        if let Some(url) = looks_like_url(raw) {
            out.push(SpotlightResult {
                title: format!("Open {url}"),
                subtitle: "Open URL in default browser".into(),
                category: "Link",
                icon_glyph: theme::icons::GLOBE,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::OpenUrl(url),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
        }

        let pat = Pattern::parse(raw, CaseMatching::Ignore, Normalization::Smart);
        self.utf_buf.clear();

        let now_unix = now_unix_secs();
        let mut app_scored: Vec<(u32, usize)> = Vec::new();
        {
            let frec = self.frecency.read();
            for (idx, app_item) in self.apps.iter().enumerate() {
                self.utf_buf.clear();
                let hay = Utf32Str::new(&app_item.name, &mut self.utf_buf);
                if let Some(score) = pat.score(hay, &mut self.matcher) {
                    let boost = frec.boost(&FrecencyStore::app_key(&app_item.name), now_unix);
                    let total = score.saturating_add(boost.min(75).saturating_mul(8));
                    app_scored.push((total, idx));
                }
            }
        }
        app_scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, idx) in app_scored.into_iter().take(5) {
            let app_item = &self.apps[idx];
            let icon_key = stable_icon_key(app_item);
            if !self.icon_cache.contains(&icon_key) && !self.cpu_icon_cache.contains(&icon_key) {
                let prev_gen = self.requested_icons.get(&icon_key).copied();
                if prev_gen.is_none() || prev_gen.is_some_and(|g| g != 0 && g != current_gen) {
                    self.requested_icons.insert(icon_key.clone(), current_gen);
                    self.icon_pool.push_urgent(IconJob::App {
                        key: icon_key.clone(),
                        app: app_item.clone(),
                        gen_id: current_gen,
                    });
                }
            }
            out.push(SpotlightResult {
                title: app_item.name.clone(),
                subtitle: app_item.subtitle.clone(),
                category: "Application",
                icon_glyph: theme::icons::COMMAND,
                vector_icon: ResultVectorIcon::None,
                icon_key: Some(icon_key),
                color: None,
                action: ResultAction::LaunchApp(app_item.clone()),
                preview_path: app_item.path.clone(),
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
        }

        let low = raw.to_ascii_lowercase();
        let cb_trigger = low == "cb" || low.starts_with("clip");
        let cb_query = low
            .strip_prefix("clipboard")
            .or_else(|| low.strip_prefix("clip"))
            .or_else(|| low.strip_prefix("cb"))
            .unwrap_or("")
            .trim();
        let max_cb = if cb_trigger { 8 } else { 4 };
        let mut cb_added = 0usize;
        for clip in &self.clipboard_history {
            if cb_added >= max_cb {
                break;
            }
            let matches = if cb_trigger {
                cb_query.is_empty() || clip.search_low.contains(cb_query)
            } else {
                raw.len() >= 2 && clip.search_low.contains(&low)
            };
            if matches {
                cb_added += 1;
                let pin_prefix = if clip.pinned { "Pinned · " } else { "" };
                let (subtitle, glyph, preview_path, preview_text) = match &clip.kind {
                    ClipHistoryKind::Text(txt) => (
                        format!("{pin_prefix}Clipboard · {} chars", txt.chars().count()),
                        if clip.pinned { theme::icons::PIN } else { theme::icons::PASTE },
                        None,
                        Some(txt.clone()),
                    ),
                    ClipHistoryKind::Files(paths) => (
                        format!(
                            "{pin_prefix}Clipboard · {} {}",
                            paths.len(),
                            if paths.len() == 1 { "file" } else { "files" }
                        ),
                        if clip.pinned { theme::icons::PIN } else { theme::icons::FOLDER },
                        paths.first().cloned(),
                        Some(clip.preview.clone()),
                    ),
                    ClipHistoryKind::Image { path, w, h } => (
                        format!("{pin_prefix}Clipboard Image · {w}×{h}"),
                        if clip.pinned { theme::icons::PIN } else { theme::icons::IMAGE },
                        Some(path.clone()),
                        None,
                    ),
                };
                out.push(SpotlightResult {
                    title: clip.title.clone(),
                    subtitle,
                    category: "Clipboard",
                    icon_glyph: glyph,
                    vector_icon: ResultVectorIcon::None,
                    icon_key: None,
                    color: None,
                    action: ResultAction::ClipCopy(clip.id),
                    preview_path,
                    preview_is_dir: false,
                    preview_size: 0,
                    preview_text,
                });
            }
        }

        let mut cmd_scored: Vec<(u32, usize)> = Vec::new();
        for (i, cmd) in SYSTEM_COMMANDS.iter().enumerate() {
            let mut best = 0u32;
            self.utf_buf.clear();
            if let Some(s) = pat.score(Utf32Str::new(cmd.name, &mut self.utf_buf), &mut self.matcher) {
                best = best.max(s + 20);
            }
            self.utf_buf.clear();
            if let Some(s) = pat.score(Utf32Str::new(cmd.keywords, &mut self.utf_buf), &mut self.matcher) {
                best = best.max(s);
            }
            if best > 0 {
                let boost = self.frecency.read().boost(&FrecencyStore::cmd_key(cmd.kind), now_unix);
                cmd_scored.push((best.saturating_add(boost.min(75).saturating_mul(8)), i));
            }
        }
        cmd_scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, idx) in cmd_scored.into_iter().take(4) {
            let c = &SYSTEM_COMMANDS[idx];
            out.push(SpotlightResult {
                title: c.name.into(),
                subtitle: c.subtitle.into(),
                category: "Command",
                icon_glyph: theme::icons::TERMINAL,
                vector_icon: ResultVectorIcon::None,
                icon_key: None,
                color: None,
                action: ResultAction::RunCommand(c.kind),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            });
        }

        let want_files = raw.len() >= 2
            && out.iter().all(|r| {
                !matches!(
                    r.category,
                    "Conversion"
                        | "Speed & Pace"
                        | "Throughput"
                        | "Currency"
                        | "Calculator"
                        | "Time"
                        | "Date & Time"
                        | "Timer"
                        | "Alarm"
                        | "Reminder"
                        | "Stopwatch"
                )
            });
        if want_files {
            if self.cached_file_query != raw && self.dispatched_file_query != raw {
                self.dispatched_file_query = raw.to_string();
                let _ = self.file_search_tx.send((current_gen, raw.to_string()));
            }
            let file_hits: Vec<FileEntry> = if self.cached_file_query == raw {
                self.cached_file_hits.clone()
            } else if !self.cached_raw_file_hits.is_empty() {
                let parsed = parse_query(raw);
                let tokens = tokenize_text(&parsed.text);
                let now_s = now_unix_secs();
                let mut narrowed = Vec::new();
                for entry in &self.cached_raw_file_hits {
                    let name_low = entry.name.to_ascii_lowercase();
                    if matches_name_tokens(&name_low, &tokens)
                        && matches_filters(
                            &entry.name,
                            &entry.ext,
                            entry.is_dir,
                            entry.size,
                            entry.modified_unix,
                            entry.tag,
                            &parsed,
                            now_s,
                        )
                    {
                        narrowed.push(entry.clone());
                    }
                }
                if !narrowed.is_empty() {
                    let frec = self.frecency.read();
                    filter_and_rank_file_hits(narrowed, raw, Some((&*frec, now_unix)))
                } else {
                    let cq_low = self.cached_file_query.to_ascii_lowercase();
                    if !self.cached_file_hits.is_empty()
                        && cq_low.len() >= 2
                        && (low.starts_with(&cq_low) || cq_low.starts_with(&low))
                    {
                        self.cached_file_hits.clone()
                    } else {
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            for entry in &file_hits {
                let icon_key = if entry.is_dir {
                    Some("__folder_sm__".to_string())
                } else {
                    let ext_low = entry.ext.to_ascii_lowercase();
                    let k = if matches!(ext_low.as_str(), "exe" | "lnk" | "ico" | "url") {
                        format!("path:{}", entry.path.to_string_lossy().to_ascii_lowercase())
                    } else {
                        format!("ext_sm:{}", entry.ext)
                    };
                    if !self.icon_cache.contains(&k) && !self.cpu_icon_cache.contains(&k) {
                        let prev_gen = self.requested_icons.get(&k).copied();
                        if prev_gen.is_none() || prev_gen.is_some_and(|g| g != 0 && g != current_gen) {
                            self.requested_icons.insert(k.clone(), current_gen);
                            self.icon_pool.push_urgent(IconJob::Path {
                                key: k.clone(),
                                path: entry.path.clone(),
                                is_dir: false,
                                ext: ext_low,
                                gen_id: current_gen,
                            });
                        }
                    }
                    Some(k)
                };
                let parent_str = entry
                    .path
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| entry.path.to_string_lossy().to_string());
                let p = entry.path.clone();
                out.push(SpotlightResult {
                    title: entry.name.clone(),
                    subtitle: parent_str,
                    category: if entry.is_dir { "Folder" } else { "File" },
                    icon_glyph: if entry.is_dir {
                        theme::icons::FOLDER
                    } else {
                        theme::icons::FILE
                    },
                    vector_icon: ResultVectorIcon::None,
                    icon_key,
                    color: None,
                    action: if entry.is_dir {
                        ResultAction::OpenFolderInVelum(p.clone())
                    } else {
                        ResultAction::OpenFile(p.clone())
                    },
                    preview_path: Some(p),
                    preview_is_dir: entry.is_dir,
                    preview_size: entry.size,
                    preview_text: None,
                });
            }
        } else if !self.dispatched_file_query.is_empty() || !self.cached_file_query.is_empty() {
            self.dispatched_file_query.clear();
            self.cached_file_query.clear();
            self.cached_file_hits.clear();
            self.cached_raw_file_hits.clear();
        }

        let custom_bang_hit = match_custom_bang(raw, &self.settings.custom_bangs)
            .map(|(b, url, q)| (b.name.clone(), b.trigger.clone(), url, q.to_string()));

        let (web_q, force_yt, force_gh) = if custom_bang_hit.is_some() {
            (String::new(), false, false)
        } else if let Some(rest) = low.strip_prefix("yt ").or_else(|| low.strip_prefix("youtube ")) {
            (url_encode(rest.trim()), true, false)
        } else if let Some(rest) = low.strip_prefix("gh ").or_else(|| low.strip_prefix("github ")) {
            (url_encode(rest.trim()), false, true)
        } else if let Some(rest) = low.strip_prefix("g ").or_else(|| low.strip_prefix("google ")) {
            (url_encode(rest.trim()), false, false)
        } else {
            (url_encode(raw), false, false)
        };

        let non_emoji_count = out.len();
        let explicit_emoji = low == "emoji"
            || low == "emojis"
            || low.starts_with("emoji ")
            || low.starts_with("emojis ")
            || low.starts_with(':');
        let skip_emoji = !explicit_emoji
            && (custom_bang_hit.is_some()
                || force_yt
                || force_gh
                || out.iter().any(|r| {
                    matches!(
                        r.category,
                        "Terminal"
                            | "Conversion"
                            | "Speed & Pace"
                            | "Throughput"
                            | "Currency"
                            | "Calculator"
                            | "Color"
                            | "Time"
                            | "Date & Time"
                            | "Link"
                            | "Timer"
                            | "Alarm"
                            | "Reminder"
                            | "Stopwatch"
                    )
                }));
        if !skip_emoji {
            let max_emojis = if explicit_emoji { 24 } else { 12 };
            for hit in search_emojis(raw, max_emojis) {
                let kws: Vec<&str> = hit.entry.keywords.iter().copied().take(5).collect();
                out.push(SpotlightResult {
                    title: hit.entry.name.to_string(),
                    subtitle: kws.join(" · "),
                    category: "Emoji",
                    icon_glyph: hit.entry.glyph,
                    vector_icon: ResultVectorIcon::Emoji,
                    icon_key: None,
                    color: None,
                    action: ResultAction::CopyText(hit.entry.glyph.to_string()),
                    preview_path: None,
                    preview_is_dir: false,
                    preview_size: 0,
                    preview_text: None,
                });
            }
        }

        let make_web = |title: String, subtitle: String, icon_glyph: &'static str, vector_icon: ResultVectorIcon, url: String| {
            SpotlightResult {
                title,
                subtitle,
                category: "Web",
                icon_glyph,
                vector_icon,
                icon_key: None,
                color: None,
                action: ResultAction::OpenUrl(url),
                preview_path: None,
                preview_is_dir: false,
                preview_size: 0,
                preview_text: None,
            }
        };

        if let Some((b_name, b_trig, b_url, b_q)) = custom_bang_hit {
            let label = if b_name.trim().is_empty() { b_trig } else { b_name };
            let host = url_host_label(&b_url);
            out.insert(0, make_web(
                format!("Search {label} for \"{b_q}\""),
                host,
                theme::icons::GLOBE,
                ResultVectorIcon::None,
                b_url,
            ));
        } else if force_yt {
            out.insert(0, make_web(
                format!("Search YouTube for \"{raw}\""),
                "youtube.com".into(),
                theme::icons::VIDEO,
                ResultVectorIcon::YouTube,
                format!("https://www.youtube.com/results?search_query={web_q}"),
            ));
        } else if force_gh {
            out.insert(0, make_web(
                format!("Search GitHub for \"{raw}\""),
                "github.com".into(),
                theme::icons::CODE,
                ResultVectorIcon::GitHub,
                format!("https://github.com/search?q={web_q}"),
            ));
        } else {
            out.push(make_web(
                format!("Search Google for \"{raw}\""),
                "google.com".into(),
                theme::icons::GLOBE,
                ResultVectorIcon::None,
                format!("https://www.google.com/search?q={web_q}"),
            ));
            out.push(make_web(
                format!("Search YouTube for \"{raw}\""),
                "youtube.com".into(),
                theme::icons::VIDEO,
                ResultVectorIcon::YouTube,
                format!("https://www.youtube.com/results?search_query={web_q}"),
            ));
            if non_emoji_count <= 5 {
                out.push(make_web(
                    format!("Search GitHub for \"{raw}\""),
                    "github.com".into(),
                    theme::icons::CODE,
                    ResultVectorIcon::GitHub,
                    format!("https://github.com/search?q={web_q}"),
                ));
            }
        }

        self.results = out;
        self.sync_layout();
        if prev_moved {
            let restored = prev_selected_key.as_ref().and_then(|(cat, title)| {
                self.results
                    .iter()
                    .position(|r| r.category == *cat && r.title == *title)
            });
            if let Some(idx) = restored {
                self.selected_idx = idx;
                self.emoji_grid_focused = self.is_in_emoji_grid(idx);
            } else {
                self.selected_idx = self.selected_idx.min(self.results.len().saturating_sub(1));
                self.emoji_grid_focused = self.is_in_emoji_grid(self.selected_idx);
            }
            let view_h = self.body_view_height().min(MAX_BODY_H - 8.0);
            let max_scroll = (self.cached_layout.total_h - view_h).max(0.0);
            self.scroll_y = prev_scroll.clamp(0.0, max_scroll);
            self.target_scroll_y = self.scroll_y;
            self.ensure_selected_visible();
        } else {
            self.selected_idx = 0;
            self.emoji_grid_focused = false;
            self.sel_anim_rect = None;
            self.sel_target_rect = None;
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
        }
        if !self.animations_enabled() {
            self.shell_h_anim = self.body_raw_height();
        }
        self.refresh_preview_cache();
        win.request_paint();
    }

    fn refresh_preview_cache(&mut self) {
        if !self.show_preview {
            self.preview_gen.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(res) = self.results.get(self.selected_idx) else {
            self.preview_gen.fetch_add(1, Ordering::Relaxed);
            self.preview_cache = None;
            return;
        };
        let Some(ref p) = res.preview_path else {
            self.preview_gen.fetch_add(1, Ordering::Relaxed);
            self.preview_cache = None;
            return;
        };
        if self.preview_cache.as_ref().is_some_and(|c| &c.path == p) {
            return;
        }
        let pgen = self.preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.preview_cache = Some(PreviewData {
            path: p.clone(),
            snippet: None,
            image: None,
            image_attempted: true,
        });
        let _ = self
            .preview_tx
            .send((pgen, p.clone(), res.preview_is_dir, res.preview_size));
    }

    fn copy_clip_item_to_clipboard(&self, id: u64) {
        let Some(item) = self.clipboard_history.iter().find(|c| c.id == id) else {
            return;
        };
        match &item.kind {
            ClipHistoryKind::Text(t) => platform::set_clipboard_text(t),
            ClipHistoryKind::Files(paths) => platform::set_clipboard_files(paths, false),
            ClipHistoryKind::Image { path, .. } => {
                platform::set_clipboard_files(std::slice::from_ref(path), false);
            }
        }
    }

    fn paste_clip_item(&self, id: u64, prev: Option<HWND>) {
        let Some(item) = self.clipboard_history.iter().find(|c| c.id == id) else {
            return;
        };
        match &item.kind {
            ClipHistoryKind::Text(t) => paste_to_hwnd(prev, t),
            ClipHistoryKind::Files(paths) => {
                platform::set_clipboard_files(paths, false);
                send_ctrl_v_to_hwnd(prev);
            }
            ClipHistoryKind::Image { path, .. } => {
                platform::set_clipboard_files(std::slice::from_ref(path), false);
                send_ctrl_v_to_hwnd(prev);
            }
        }
    }

    fn toggle_clip_pin(&mut self, id: u64) {
        if let Some(pos) = self.clipboard_history.iter().position(|c| c.id == id) {
            if let Some(mut item) = self.clipboard_history.remove(pos) {
                item.pinned = !item.pinned;
                self.clipboard_history.push_front(item);
                let evicted = enforce_clipboard_order_and_cap(&mut self.clipboard_history, MAX_CLIP_HISTORY);
                for p in evicted {
                    let _ = std::fs::remove_file(p);
                }
                save_clipboard_history(&self.clipboard_path, &self.clipboard_history);
            }
        }
    }

    fn delete_clip_item(&mut self, id: u64) {
        if let Some(pos) = self.clipboard_history.iter().position(|c| c.id == id) {
            if let Some(removed) = self.clipboard_history.remove(pos) {
                if let ClipHistoryKind::Image { path, .. } = removed.kind {
                    let _ = std::fs::remove_file(path);
                }
                save_clipboard_history(&self.clipboard_path, &self.clipboard_history);
            }
        }
    }

    fn clear_unpinned_clips(&mut self) {
        let mut kept = VecDeque::with_capacity(self.clipboard_history.len());
        for item in self.clipboard_history.drain(..) {
            if item.pinned {
                kept.push_back(item);
            } else if let ClipHistoryKind::Image { path, .. } = item.kind {
                let _ = std::fs::remove_file(path);
            }
        }
        self.clipboard_history = kept;
        save_clipboard_history(&self.clipboard_path, &self.clipboard_history);
    }

    fn invalidate_file_cache_for_path(&mut self, old_path: &Path) {
        self.cached_file_hits.retain(|e| e.path != old_path);
        self.cached_raw_file_hits.retain(|e| e.path != old_path);
        self.cached_file_query.clear();
        self.dispatched_file_query.clear();
        if self.preview_cache.as_ref().is_some_and(|c| c.path == old_path) {
            self.preview_cache = None;
        }
    }

    fn begin_rename(&mut self, win: &Window, path: PathBuf) {
        let is_dir = path.is_dir();
        let saved_query = self.input.text.clone();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.actions_menu = None;
        self.rename_target = Some(RenameState {
            path,
            is_dir,
            saved_query,
            error: None,
        });
        self.input.set_text(&name, false);
        self.input.focus(false);
        if !is_dir {
            if let Some(dot) = name.rfind('.') {
                if dot > 0 {
                    self.input.anchor = Some(0);
                    self.input.cursor = dot;
                } else {
                    self.input.focus(true);
                }
            } else {
                self.input.focus(true);
            }
        } else {
            self.input.focus(true);
        }
        self.refresh_rename_result(win);
    }

    fn cancel_rename(&mut self, win: &Window) {
        let Some(st) = self.rename_target.take() else {
            return;
        };
        self.input.set_text(&st.saved_query, false);
        self.input.focus(false);
        self.rebuild_results(win);
        win.request_paint();
    }

    fn refresh_rename_result(&mut self, win: &Window) {
        let Some(ref st) = self.rename_target else {
            return;
        };
        let parent_str = st
            .path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let trimmed = self.input.text.trim();
        let subtitle = if let Some(ref err) = st.error {
            err.clone()
        } else {
            format!("Press Enter to rename · Esc to cancel · {parent_str}")
        };
        self.results = vec![SpotlightResult {
            title: format!("Rename to \"{}\"", trimmed),
            subtitle,
            category: "Rename",
            icon_glyph: theme::icons::RENAME,
            vector_icon: ResultVectorIcon::None,
            icon_key: None,
            color: None,
            action: ResultAction::CommitRename,
            preview_path: Some(st.path.clone()),
            preview_is_dir: st.is_dir,
            preview_size: 0,
            preview_text: None,
        }];
        self.sync_layout();
        self.selected_idx = 0;
        self.emoji_grid_focused = false;
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        if !self.animations_enabled() {
            self.shell_h_anim = self.body_raw_height();
        }
        win.request_paint();
    }

    fn commit_rename(&mut self, win: &Window) {
        let Some(mut st) = self.rename_target.take() else {
            return;
        };
        let new_name = self.input.text.trim().to_string();
        if !is_valid_spotlight_filename(&new_name) {
            st.error = Some("Invalid filename".into());
            self.rename_target = Some(st);
            self.refresh_rename_result(win);
            return;
        }
        let Some(parent) = st.path.parent() else {
            st.error = Some("Cannot rename root path".into());
            self.rename_target = Some(st);
            self.refresh_rename_result(win);
            return;
        };
        let new_path = parent.join(&new_name);
        if new_path == st.path {
            self.input.set_text(&st.saved_query, false);
            self.input.focus(false);
            self.rebuild_results(win);
            return;
        }
        let case_only = st
            .path
            .to_string_lossy()
            .eq_ignore_ascii_case(&new_path.to_string_lossy());
        if !case_only && new_path.exists() {
            st.error = Some("A file or folder with that name already exists".into());
            self.rename_target = Some(st);
            self.refresh_rename_result(win);
            return;
        }
        match std::fs::rename(&st.path, &new_path) {
            Ok(()) => {
                if let Some(ref mut idx) = *self.pc_index.write() {
                    idx.remove_paths(std::slice::from_ref(&st.path));
                    if let Ok(meta) = std::fs::symlink_metadata(&new_path) {
                        let is_dir = meta.is_dir();
                        let size = if is_dir { 0 } else { meta.len() };
                        let mtime = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        idx.upsert_path(&new_path, is_dir, size, mtime);
                    }
                }
                self.invalidate_file_cache_for_path(&st.path);
                self.input.set_text(&new_name, false);
                self.input.focus(false);
                self.rebuild_results(win);
                win.request_paint();
            }
            Err(e) => {
                st.error = Some(format!("Rename failed: {e}"));
                self.rename_target = Some(st);
                self.refresh_rename_result(win);
            }
        }
    }

    fn activate_selected(&mut self, win: &Window, mods: Modifiers) {
        if self.rename_target.is_some() {
            self.commit_rename(win);
            return;
        }
        let Some(item) = self.results.get(self.selected_idx).cloned() else {
            return;
        };
        let now_unix = now_unix_secs();
        if mods.ctrl {
            if let Some(ref p) = item.preview_path {
                self.frecency.write().bump(&FrecencyStore::path_key(p), now_unix);
                let target = if item.preview_is_dir {
                    p.as_path()
                } else {
                    p.parent().unwrap_or(p.as_path())
                };
                launch_velum_at(Some(target));
                self.hide_bar(win);
                return;
            }
        }
        match item.action {
            ResultAction::CopyText(txt) => {
                platform::set_clipboard_text(&txt);
                self.hide_bar(win);
            }
            ResultAction::LaunchApp(app_item) => {
                self.frecency.write().bump(&FrecencyStore::app_key(&app_item.name), now_unix);
                launch_installed_app(&app_item);
                self.hide_bar(win);
            }
            ResultAction::OpenFolderInVelum(dir) => {
                self.frecency.write().bump(&FrecencyStore::path_key(&dir), now_unix);
                launch_velum_at(Some(&dir));
                self.hide_bar(win);
            }
            ResultAction::OpenFile(path) => {
                self.frecency.write().bump(&FrecencyStore::path_key(&path), now_unix);
                let _ = crate::fs::ops::open_item(&path);
                self.hide_bar(win);
            }
            ResultAction::OpenUrl(url) => {
                open_url_in_browser(&url);
                self.hide_bar(win);
            }
            ResultAction::RunCommand(cmd) => {
                self.frecency.write().bump(&FrecencyStore::cmd_key(cmd), now_unix);
                let prev = self.prev_foreground_hwnd;
                self.hide_bar(win);
                let _ = execute_system_command(cmd, self.hwnd, prev);
            }
            ResultAction::RunShellInline(spec) => {
                let cwd = self.home_dir.clone();
                self.run_shell_inline(win, spec, cwd);
            }
            ResultAction::OpenShellTerminal { spec, cwd, as_admin } => {
                let dir = cwd.unwrap_or_else(|| self.home_dir.clone());
                self.hide_bar(win);
                launch_in_windows_terminal(&spec, &dir, as_admin);
            }
            ResultAction::RevealInVelum(p) => {
                self.frecency.write().bump(&FrecencyStore::path_key(&p), now_unix);
                let target = if p.is_dir() {
                    p.clone()
                } else {
                    p.parent().map(|pp| pp.to_path_buf()).unwrap_or(p)
                };
                launch_velum_at(Some(&target));
                self.hide_bar(win);
            }
            ResultAction::RunAsAdmin(p) => {
                self.frecency.write().bump(&FrecencyStore::path_key(&p), now_unix);
                self.hide_bar(win);
                let _ = run_as_admin(&p, None);
            }
            ResultAction::OpenWith(p) => {
                self.frecency.write().bump(&FrecencyStore::path_key(&p), now_unix);
                self.hide_bar(win);
                crate::fs::ops::open_with_dialog(&p);
            }
            ResultAction::CopyPath(p) => {
                platform::set_clipboard_text(&p.to_string_lossy());
                self.hide_bar(win);
            }
            ResultAction::PasteText(txt) => {
                let prev = self.prev_foreground_hwnd;
                self.hide_bar(win);
                paste_to_hwnd(prev, &txt);
            }
            ResultAction::CopyLastShellOutput => {
                if let Some(ref st) = self.shell_output {
                    platform::set_clipboard_text(&st.output);
                }
                self.hide_bar(win);
            }
            ResultAction::CreateTimed(spec) => {
                self.timer_store.create(spec, now_epoch_ms());
                self.actions_menu = None;
                self.input.set_text("", false);
                self.input.focus(false);
                self.rebuild_results(win);
                win.request_paint();
            }
            ResultAction::ToggleTimerPause(id) => {
                self.timer_store.toggle_pause_at(id, now_epoch_ms());
                if self.actions_menu.is_some() {
                    self.actions_menu = None;
                }
                self.rebuild_results(win);
                win.request_paint();
            }
            ResultAction::RestartTimer(id) => {
                self.timer_store.restart_at(id, now_epoch_ms());
                self.actions_menu = None;
                self.rebuild_results(win);
                win.request_paint();
            }
            ResultAction::SnoozeOrAddSeconds { id, secs } => {
                self.timer_store.add_seconds_at(id, secs, now_epoch_ms());
                self.actions_menu = None;
                self.rebuild_results(win);
                win.request_paint();
            }
            ResultAction::DismissTimer(id) => {
                self.timer_store.remove(id);
                self.actions_menu = None;
                self.rebuild_results(win);
                win.request_paint();
            }
            ResultAction::ClipCopy(id) => {
                self.copy_clip_item_to_clipboard(id);
                self.hide_bar(win);
            }
            ResultAction::ClipPaste(id) => {
                let prev = self.prev_foreground_hwnd;
                self.hide_bar(win);
                self.paste_clip_item(id, prev);
            }
            ResultAction::ClipTogglePin(id) => {
                self.toggle_clip_pin(id);
                self.actions_menu = None;
                self.rebuild_results_inner(win, true);
                win.request_paint();
            }
            ResultAction::ClipDelete(id) => {
                self.delete_clip_item(id);
                self.actions_menu = None;
                self.rebuild_results_inner(win, true);
                win.request_paint();
            }
            ResultAction::ClipClearUnpinned => {
                self.clear_unpinned_clips();
                self.actions_menu = None;
                self.rebuild_results_inner(win, true);
                win.request_paint();
            }
            ResultAction::CopyFile(p) => {
                platform::set_clipboard_files(&[p], false);
                self.hide_bar(win);
            }
            ResultAction::CompressToZip(p) => {
                let parent = p.parent().map(Path::to_path_buf).unwrap_or_else(|| self.home_dir.clone());
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("archive");
                let dest = crate::fs::ops::unique_path_in_dir(&parent, stem, Some("zip"));
                let tx = self.bg_tx.clone();
                self.hide_bar(win);
                thread::spawn(move || {
                    let res = crate::fs::ops::compress_to_zip(&[p], &dest);
                    let _ = tx.send(BgEvent::ZipFinished {
                        dest,
                        ok: res.is_ok(),
                        err: res.err(),
                    });
                    post_wake();
                });
            }
            ResultAction::MoveToTrash(p) => {
                if crate::fs::ops::delete_items(std::slice::from_ref(&p), false).is_ok() {
                    if let Some(ref mut idx) = *self.pc_index.write() {
                        idx.remove_paths(std::slice::from_ref(&p));
                    }
                    self.invalidate_file_cache_for_path(&p);
                    self.actions_menu = None;
                    self.rebuild_results_inner(win, true);
                    win.request_paint();
                } else {
                    self.close_actions_menu(win);
                }
            }
            ResultAction::BeginRename(p) => {
                self.begin_rename(win, p);
            }
            ResultAction::CommitRename => {
                self.commit_rename(win);
            }
            ResultAction::ShowProperties(p) => {
                self.hide_bar(win);
                crate::fs::ops::open_properties(&p);
            }
        }
    }

    fn run_shell_inline(&mut self, win: &Window, spec: ShellCommandSpec, cwd: PathBuf) {
        let gen_id = self.shell_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.shell_output = Some(ShellOutputState {
            command: spec.command.clone(),
            shell_label: spec.shell_label,
            running: true,
            output: "Running command...".into(),
            exit_code: None,
            elapsed_ms: 0,
            scroll_y: 0.0,
            max_scroll: 0.0,
            cached_layout: None,
        });
        if self.actions_menu.is_some() {
            self.close_actions_menu(win);
        }
        self.set_preview_open(win, true);
        win.request_paint();

        let tx = self.bg_tx.clone();
        let sgen = self.shell_gen.clone();
        thread::spawn(move || {
            let result = run_shell_command_captured(&spec, &cwd);
            if sgen.load(Ordering::Relaxed) == gen_id {
                let _ = tx.send(BgEvent::ShellOutputReady { gen_id, result });
                post_wake();
            }
        });
    }

    fn open_actions_menu(&mut self, win: &Window, idx: usize) {
        if self.actions_menu.is_some() {
            return;
        }
        let Some(target) = self.results.get(idx).cloned() else {
            return;
        };
        let mut actions: Vec<SpotlightResult> = Vec::with_capacity(8);
        let mk = |title: String,
                  subtitle: String,
                  glyph: &'static str,
                  action: ResultAction| SpotlightResult {
            title,
            subtitle,
            category: "Actions",
            icon_glyph: glyph,
            vector_icon: ResultVectorIcon::None,
            icon_key: None,
            color: target.color.clone(),
            action,
            preview_path: target.preview_path.clone(),
            preview_is_dir: target.preview_is_dir,
            preview_size: target.preview_size,
            preview_text: target.preview_text.clone(),
        };

        match &target.action {
            ResultAction::RunShellInline(spec) | ResultAction::OpenShellTerminal { spec, .. } => {
                actions.push(mk(
                    format!("Run \"{}\" & View Output", spec.display),
                    format!("Execute via {} inside Spotlight", spec.shell_label),
                    theme::icons::TERMINAL,
                    ResultAction::RunShellInline(spec.clone()),
                ));
                actions.push(mk(
                    format!("Open \"{}\" in Windows Terminal", spec.display),
                    "Keep terminal open after command finishes".into(),
                    theme::icons::TERMINAL,
                    ResultAction::OpenShellTerminal {
                        spec: spec.clone(),
                        cwd: None,
                        as_admin: false,
                    },
                ));
                actions.push(mk(
                    format!("Run \"{}\" as Administrator", spec.display),
                    "Launch elevated Windows Terminal prompt".into(),
                    theme::icons::TERMINAL,
                    ResultAction::OpenShellTerminal {
                        spec: spec.clone(),
                        cwd: None,
                        as_admin: true,
                    },
                ));
                if let Some(ref st) = self.shell_output {
                    if st.command == spec.command && !st.running {
                        actions.push(mk(
                            "Copy Command Output".into(),
                            format!("{} chars captured", st.output.len()),
                            theme::icons::COPY,
                            ResultAction::CopyLastShellOutput,
                        ));
                    }
                }
                actions.push(mk(
                    "Copy Command".into(),
                    spec.command.clone(),
                    theme::icons::COPY,
                    ResultAction::CopyText(spec.command.clone()),
                ));
            }
            ResultAction::CopyText(txt) => {
                if target.category == "Emoji" {
                    actions.push(mk(
                        format!("Copy {} ({})", txt, target.title),
                        "Copy emoji to clipboard".into(),
                        theme::icons::COPY,
                        ResultAction::CopyText(txt.clone()),
                    ));
                    actions.push(mk(
                        format!("Paste {} into Active App", txt),
                        "Insert directly into previous window".into(),
                        theme::icons::PASTE,
                        ResultAction::PasteText(txt.clone()),
                    ));
                    actions.push(mk(
                        format!("Copy Name \"{}\"", target.title),
                        target.title.clone(),
                        theme::icons::TAG,
                        ResultAction::CopyText(target.title.clone()),
                    ));
                    let codepoints: Vec<String> = txt
                        .chars()
                        .map(|ch| format!("U+{:04X}", ch as u32))
                        .collect();
                    let cp_str = codepoints.join(" ");
                    actions.push(mk(
                        format!("Copy Unicode ({cp_str})"),
                        cp_str.clone(),
                        theme::icons::CODE,
                        ResultAction::CopyText(cp_str),
                    ));
                } else {
                    actions.push(mk(
                        "Copy to Clipboard".into(),
                        txt.clone(),
                        theme::icons::COPY,
                        ResultAction::CopyText(txt.clone()),
                    ));
                    actions.push(mk(
                        "Paste into Active App".into(),
                        "Send directly to previous window".into(),
                        theme::icons::PASTE,
                        ResultAction::PasteText(txt.clone()),
                    ));
                    if let Some(ref c) = target.color {
                        actions.push(mk(
                            format!("Copy RGB ({})", c.rgb_str),
                            c.rgb_str.clone(),
                            theme::icons::TAG,
                            ResultAction::CopyText(c.rgb_str.clone()),
                        ));
                        actions.push(mk(
                            format!("Copy HSL ({})", c.hsl_str),
                            c.hsl_str.clone(),
                            theme::icons::TAG,
                            ResultAction::CopyText(c.hsl_str.clone()),
                        ));
                    }
                }
            }
            ResultAction::LaunchApp(app_item) => {
                actions.push(mk(
                    format!("Open {}", target.title),
                    "Launch application".into(),
                    theme::icons::CHEVRON_RIGHT,
                    ResultAction::LaunchApp(app_item.clone()),
                ));
                if let Some(p) = app_item.path.clone() {
                    actions.push(mk(
                        "Run as Administrator".into(),
                        p.to_string_lossy().into(),
                        theme::icons::KEY,
                        ResultAction::RunAsAdmin(p.clone()),
                    ));
                    actions.push(mk(
                        "Reveal in Velum".into(),
                        p.to_string_lossy().into(),
                        theme::icons::FOLDER,
                        ResultAction::RevealInVelum(p.clone()),
                    ));
                    actions.push(mk(
                        "Copy App Path".into(),
                        p.to_string_lossy().into(),
                        theme::icons::COPY,
                        ResultAction::CopyPath(p),
                    ));
                }
            }
            ResultAction::ClipCopy(clip_id) => {
                let id = *clip_id;
                if let Some(clip) = self.clipboard_history.iter().find(|c| c.id == id).cloned() {
                    match &clip.kind {
                        ClipHistoryKind::Text(txt) => {
                            actions.push(mk(
                                "Copy to Clipboard".into(),
                                clip.title.clone(),
                                theme::icons::COPY,
                                ResultAction::ClipCopy(id),
                            ));
                            actions.push(mk(
                                "Paste into Active App".into(),
                                format!("Send {} chars to previous window", txt.chars().count()),
                                theme::icons::PASTE,
                                ResultAction::ClipPaste(id),
                            ));
                        }
                        ClipHistoryKind::Files(paths) => {
                            actions.push(mk(
                                "Copy Files to Clipboard".into(),
                                clip.title.clone(),
                                theme::icons::COPY,
                                ResultAction::ClipCopy(id),
                            ));
                            actions.push(mk(
                                "Paste Files into Active App".into(),
                                "Send file drop to previous window".into(),
                                theme::icons::PASTE,
                                ResultAction::ClipPaste(id),
                            ));
                            if let Some(first) = paths.first() {
                                actions.push(mk(
                                    "Reveal in Velum".into(),
                                    first.to_string_lossy().into_owned(),
                                    theme::icons::FOLDER,
                                    ResultAction::RevealInVelum(first.clone()),
                                ));
                            }
                            actions.push(mk(
                                "Copy Path(s) as Text".into(),
                                clip.preview.clone(),
                                theme::icons::COPY,
                                ResultAction::CopyText(clip.preview.clone()),
                            ));
                        }
                        ClipHistoryKind::Image { path, w, h } => {
                            actions.push(mk(
                                "Copy Image File to Clipboard".into(),
                                format!("{w}×{h} image"),
                                theme::icons::COPY,
                                ResultAction::ClipCopy(id),
                            ));
                            actions.push(mk(
                                "Paste Image into Active App".into(),
                                "Send image file to previous window".into(),
                                theme::icons::PASTE,
                                ResultAction::ClipPaste(id),
                            ));
                            actions.push(mk(
                                "Open / View Image".into(),
                                path.to_string_lossy().into_owned(),
                                theme::icons::IMAGE,
                                ResultAction::OpenFile(path.clone()),
                            ));
                            actions.push(mk(
                                "Reveal Image in Velum".into(),
                                path.to_string_lossy().into_owned(),
                                theme::icons::FOLDER,
                                ResultAction::RevealInVelum(path.clone()),
                            ));
                        }
                    }
                    actions.push(mk(
                        if clip.pinned { "Unpin Entry".into() } else { "Pin Entry".into() },
                        if clip.pinned { "Allow normal eviction".into() } else { "Keep at top of clipboard history".into() },
                        if clip.pinned { theme::icons::UNPIN } else { theme::icons::PIN },
                        ResultAction::ClipTogglePin(id),
                    ));
                    actions.push(mk(
                        "Delete Clipboard Entry".into(),
                        "Remove this item from history".into(),
                        theme::icons::TRASH,
                        ResultAction::ClipDelete(id),
                    ));
                    if self.clipboard_history.iter().any(|c| !c.pinned) {
                        actions.push(mk(
                            "Clear Unpinned History".into(),
                            "Keep pinned items and remove the rest".into(),
                            theme::icons::TRASH,
                            ResultAction::ClipClearUnpinned,
                        ));
                    }
                }
            }
            ResultAction::OpenFile(p) | ResultAction::OpenFolderInVelum(p) => {
                let p_str = p.to_string_lossy().into_owned();
                actions.push(mk(
                    if target.preview_is_dir {
                        "Open Folder in Velum".into()
                    } else {
                        "Open File".into()
                    },
                    p_str.clone(),
                    theme::icons::CHEVRON_RIGHT,
                    target.action.clone(),
                ));
                actions.push(mk(
                    "Reveal in Velum".into(),
                    "Open parent folder in Velum".into(),
                    theme::icons::FOLDER,
                    ResultAction::RevealInVelum(p.clone()),
                ));
                actions.push(mk(
                    "Copy File".into(),
                    "Copy item to file clipboard".into(),
                    theme::icons::COPY,
                    ResultAction::CopyFile(p.clone()),
                ));
                actions.push(mk(
                    "Compress to ZIP".into(),
                    "Create .zip archive alongside item".into(),
                    theme::icons::ARCHIVE,
                    ResultAction::CompressToZip(p.clone()),
                ));
                actions.push(mk(
                    "Rename".into(),
                    "Rename this item inline".into(),
                    theme::icons::RENAME,
                    ResultAction::BeginRename(p.clone()),
                ));
                actions.push(mk(
                    "Move to Trash".into(),
                    "Send item to Recycle Bin".into(),
                    theme::icons::TRASH,
                    ResultAction::MoveToTrash(p.clone()),
                ));
                actions.push(mk(
                    "Properties".into(),
                    "Open Windows Properties dialog".into(),
                    theme::icons::INFO,
                    ResultAction::ShowProperties(p.clone()),
                ));
                let dir = if target.preview_is_dir {
                    p.clone()
                } else {
                    p.parent().map(|pp| pp.to_path_buf()).unwrap_or_else(|| p.clone())
                };
                actions.push(mk(
                    "Open Folder in Terminal".into(),
                    dir.to_string_lossy().into_owned(),
                    theme::icons::TERMINAL,
                    ResultAction::OpenShellTerminal {
                        spec: ShellCommandSpec {
                            shell: eval::ShellKind::PowerShell,
                            command: String::new(),
                            display: dir.to_string_lossy().into_owned(),
                            shell_label: "PowerShell",
                        },
                        cwd: Some(dir),
                        as_admin: false,
                    },
                ));
                let ext_low = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_default();
                if matches!(ext_low.as_str(), "exe" | "bat" | "cmd" | "ps1" | "msi" | "lnk") {
                    actions.push(mk(
                        "Run as Administrator".into(),
                        "Launch with UAC elevation".into(),
                        theme::icons::KEY,
                        ResultAction::RunAsAdmin(p.clone()),
                    ));
                }
                if !target.preview_is_dir {
                    actions.push(mk(
                        "Open With...".into(),
                        "Choose an application".into(),
                        theme::icons::MORE,
                        ResultAction::OpenWith(p.clone()),
                    ));
                }
                actions.push(mk(
                    "Copy Full Path".into(),
                    p_str.clone(),
                    theme::icons::COPY,
                    ResultAction::CopyPath(p.clone()),
                ));
                actions.push(mk(
                    "Paste Path into Active App".into(),
                    "Insert path at cursor in previous window".into(),
                    theme::icons::PASTE,
                    ResultAction::PasteText(p_str),
                ));
            }
            ResultAction::OpenUrl(url) => {
                actions.push(mk(
                    "Open in Browser".into(),
                    url.clone(),
                    theme::icons::GLOBE,
                    ResultAction::OpenUrl(url.clone()),
                ));
                actions.push(mk(
                    "Copy URL".into(),
                    url.clone(),
                    theme::icons::COPY,
                    ResultAction::CopyText(url.clone()),
                ));
                actions.push(mk(
                    "Paste URL into Active App".into(),
                    "Send directly to previous window".into(),
                    theme::icons::PASTE,
                    ResultAction::PasteText(url.clone()),
                ));
            }
            ResultAction::RunCommand(cmd) => {
                actions.push(mk(
                    target.title.clone(),
                    target.subtitle.clone(),
                    theme::icons::TERMINAL,
                    ResultAction::RunCommand(*cmd),
                ));
            }
            ResultAction::ToggleTimerPause(id) | ResultAction::DismissTimer(id) => {
                let id = *id;
                let entry_kind = self
                    .timer_store
                    .entries()
                    .iter()
                    .find(|e| e.id == id)
                    .map(|e| (e.kind.clone(), e.state));
                if let Some((kind, st)) = entry_kind {
                    if matches!(kind, TimedKind::Timer { .. } | TimedKind::Stopwatch { .. })
                        && st != EntryState::Fired
                    {
                        actions.push(mk(
                            if st == EntryState::Paused {
                                "Resume".into()
                            } else {
                                "Pause".into()
                            },
                            target.title.clone(),
                            theme::icons::CLOCK,
                            ResultAction::ToggleTimerPause(id),
                        ));
                    }
                    if matches!(kind, TimedKind::Timer { .. } | TimedKind::Stopwatch { .. }) {
                        actions.push(mk(
                            if matches!(kind, TimedKind::Stopwatch { .. }) {
                                "Reset Stopwatch".into()
                            } else {
                                "Restart Timer".into()
                            },
                            "Reset back to initial value".into(),
                            theme::icons::CLOCK,
                            ResultAction::RestartTimer(id),
                        ));
                    }
                    if !matches!(kind, TimedKind::Stopwatch { .. }) {
                        let add_lbl = if st == EntryState::Fired {
                            "Snooze 5 min"
                        } else {
                            "Add 5 min"
                        };
                        actions.push(mk(
                            add_lbl.into(),
                            "Extend deadline by 5 minutes".into(),
                            theme::icons::CLOCK,
                            ResultAction::SnoozeOrAddSeconds { id, secs: 300 },
                        ));
                        actions.push(mk(
                            if st == EntryState::Fired { "Snooze 1 min" } else { "Add 1 min" }.into(),
                            "Extend deadline by 1 minute".into(),
                            theme::icons::CLOCK,
                            ResultAction::SnoozeOrAddSeconds { id, secs: 60 },
                        ));
                    }
                }
                actions.push(mk(
                    "Delete / Dismiss".into(),
                    "Remove this entry".into(),
                    theme::icons::TRASH,
                    ResultAction::DismissTimer(id),
                ));
            }
            _ => {}
        }

        if actions.is_empty() {
            return;
        }
        let saved_results = std::mem::replace(&mut self.results, actions);
        self.sync_layout();
        self.actions_menu = Some(ActionMenuState {
            target_title: target.title,
            saved_results,
            saved_selected: idx,
            saved_scroll: self.scroll_y,
        });
        self.selected_idx = 0;
        self.sel_anim_rect = None;
        self.sel_target_rect = None;
        self.scroll_y = 0.0;
        self.target_scroll_y = 0.0;
        self.hovered_row = None;
        if !self.animations_enabled() {
            self.shell_h_anim = self.body_raw_height();
        }
        win.request_paint();
    }

    fn close_actions_menu(&mut self, win: &Window) {
        if let Some(menu) = self.actions_menu.take() {
            self.results = menu.saved_results;
            self.sync_layout();
            self.selected_idx = menu.saved_selected.min(self.results.len().saturating_sub(1));
            self.emoji_grid_focused = self.is_in_emoji_grid(self.selected_idx);
            self.sel_anim_rect = None;
            self.sel_target_rect = None;
            self.scroll_y = menu.saved_scroll;
            self.target_scroll_y = menu.saved_scroll;
            self.hovered_row = None;
            if !self.animations_enabled() {
                self.shell_h_anim = self.body_raw_height();
            }
            if self.pending_rebuild_on_menu_close {
                self.pending_rebuild_on_menu_close = false;
                self.rebuild_results_inner(win, true);
                return;
            }
            self.ensure_selected_visible();
            self.refresh_preview_cache();
            win.request_paint();
        }
    }

    fn copy_selected_quick(&mut self) {
        let Some(item) = self.results.get(self.selected_idx) else {
            return;
        };
        match &item.action {
            ResultAction::CopyText(t) => platform::set_clipboard_text(t),
            ResultAction::OpenUrl(u) => platform::set_clipboard_text(u),
            ResultAction::OpenFile(p) | ResultAction::OpenFolderInVelum(p) => {
                platform::set_clipboard_text(&p.to_string_lossy());
            }
            ResultAction::LaunchApp(app_item) => {
                if let Some(ref p) = app_item.path {
                    platform::set_clipboard_text(&p.to_string_lossy());
                } else {
                    platform::set_clipboard_text(&app_item.name);
                }
            }
            ResultAction::RunCommand(_)
            | ResultAction::RevealInVelum(_)
            | ResultAction::RunAsAdmin(_)
            | ResultAction::OpenWith(_) => {}
            ResultAction::RunShellInline(spec) | ResultAction::OpenShellTerminal { spec, .. } => {
                platform::set_clipboard_text(&spec.command);
            }
            ResultAction::CopyPath(p) => platform::set_clipboard_text(&p.to_string_lossy()),
            ResultAction::PasteText(t) => platform::set_clipboard_text(t),
            ResultAction::CopyLastShellOutput => {
                if let Some(ref st) = self.shell_output {
                    platform::set_clipboard_text(&st.output);
                }
            }
            ResultAction::CreateTimed(_)
            | ResultAction::ToggleTimerPause(_)
            | ResultAction::RestartTimer(_)
            | ResultAction::SnoozeOrAddSeconds { .. }
            | ResultAction::DismissTimer(_)
            | ResultAction::ClipTogglePin(_)
            | ResultAction::ClipDelete(_)
            | ResultAction::ClipClearUnpinned
            | ResultAction::BeginRename(_)
            | ResultAction::CommitRename => {
                platform::set_clipboard_text(&item.title);
            }
            ResultAction::ClipCopy(id) | ResultAction::ClipPaste(id) => {
                self.copy_clip_item_to_clipboard(*id);
            }
            ResultAction::CopyFile(p)
            | ResultAction::CompressToZip(p)
            | ResultAction::MoveToTrash(p)
            | ResultAction::ShowProperties(p) => {
                platform::set_clipboard_files(std::slice::from_ref(p), false);
            }
        }
    }

    fn drain_bg(&mut self, win: &Window) {
        let mut need_rebuild = false;
        let mut need_paint = false;
        let mut requeue_icons: Vec<String> = Vec::new();
        while let Ok(evt) = self.bg_rx.try_recv() {
            match evt {
                BgEvent::CachedAppsReady(cached_apps) => {
                    if self.apps.is_empty() {
                        self.apps = cached_apps;
                        if !self.input.text.trim().is_empty() && self.rename_target.is_none() {
                            need_rebuild = true;
                        }
                    }
                }
                BgEvent::CachedIconsReady(cached_icons) => {
                    for (key, cpu) in cached_icons {
                        if !self.cpu_icon_cache.contains(&key) {
                            let evicted = self.cpu_icon_cache.insert(key, cpu);
                            for old in evicted {
                                self.icon_cache.remove(&old);
                                self.requested_icons.remove(&old);
                            }
                        }
                    }
                    if win.is_visible() {
                        need_paint = true;
                    }
                }
                BgEvent::AppsReady { apps, is_final } => {
                    if !is_final {
                        if self.apps.is_empty() {
                            self.apps = apps;
                            if !self.input.text.trim().is_empty() && self.rename_target.is_none() {
                                need_rebuild = true;
                            }
                        }
                    } else {
                        let changed = self.apps != apps;
                        if changed {
                            self.apps = apps.clone();
                            thread::spawn(move || {
                                save_apps_cache(&apps_cache_path(), &apps);
                            });
                            if !self.input.text.trim().is_empty() && self.rename_target.is_none() {
                                need_rebuild = true;
                            }
                        }
                        self.prewarm_top_app_icons();
                    }
                }
                BgEvent::IndexReady { complete } => {
                    self.index_complete = complete;
                    self.last_index_at = Instant::now();
                    let q = self.input.text.trim();
                    if q.len() >= 2 && self.rename_target.is_none() {
                        let gen_id = self.search_gen.load(Ordering::Relaxed);
                        self.dispatched_file_query = q.to_string();
                        let _ = self.file_search_tx.send((gen_id, q.to_string()));
                    } else if win.is_visible() {
                        need_paint = true;
                    }
                }
                BgEvent::FxReady(fresh) => {
                    self.fx_rates = fresh;
                    if !self.input.text.trim().is_empty()
                        && self.rename_target.is_none()
                        && self.results.iter().any(|r| r.category == "Currency")
                    {
                        need_rebuild = true;
                    }
                }
                BgEvent::FileResults { gen_id, query, ranked_hits, raw_hits } => {
                    if self.search_gen.load(Ordering::Relaxed) == gen_id
                        && self.input.text.trim() == query.as_str()
                        && self.rename_target.is_none()
                    {
                        self.cached_file_hits = ranked_hits;
                        self.cached_raw_file_hits = raw_hits;
                        self.cached_file_query = query;
                        need_rebuild = true;
                    }
                }
                BgEvent::IconReady { key, payload, is_prewarm } => {
                    self.upload_icon(key, payload);
                    if is_prewarm && self.prewarm_pending > 0 {
                        self.prewarm_pending -= 1;
                        if self.prewarm_pending == 0 {
                            self.persist_icons_cache_async();
                        }
                    }
                    need_paint = true;
                }
                BgEvent::IconFailed { key, is_prewarm } => {
                    self.requested_icons.remove(&key);
                    if is_prewarm && self.prewarm_pending > 0 {
                        self.prewarm_pending -= 1;
                        if self.prewarm_pending == 0 && self.icons_cache_dirty {
                            self.persist_icons_cache_async();
                        }
                    }
                }
                BgEvent::IconDropped { key, gen_id } => {
                    if self.requested_icons.get(&key) == Some(&gen_id) {
                        self.requested_icons.remove(&key);
                        if !self.cpu_icon_cache.contains(&key) {
                            requeue_icons.push(key);
                        }
                    }
                }
                BgEvent::PreviewReady { gen_id, path, snippet, bgra } => {
                    if self.preview_gen.load(Ordering::Relaxed) == gen_id
                        && self.show_preview
                        && self
                            .results
                            .get(self.selected_idx)
                            .and_then(|r| r.preview_path.as_ref())
                            == Some(&path)
                    {
                        let image = bgra.and_then(|(w, h, pixels)| {
                            self.gfx.as_ref().and_then(|g| g.create_bitmap_from_bgra(w, h, &pixels))
                        });
                        self.preview_cache = Some(PreviewData {
                            path,
                            snippet,
                            image,
                            image_attempted: true,
                        });
                        need_paint = true;
                    }
                }
                BgEvent::ClipHashesReady(hashes) => {
                    for (p, h) in hashes {
                        self.clip_img_hashes.insert(p, h);
                    }
                }
                BgEvent::ShellOutputReady { gen_id, result } => {
                    if self.shell_gen.load(Ordering::Relaxed) == gen_id {
                        self.shell_output = Some(ShellOutputState {
                            command: result.command,
                            shell_label: result.shell_label,
                            running: false,
                            output: result.stdout_stderr,
                            exit_code: Some(result.exit_code),
                            elapsed_ms: result.elapsed_ms,
                            scroll_y: 0.0,
                            max_scroll: 0.0,
                            cached_layout: None,
                        });
                        need_paint = true;
                    }
                }
                BgEvent::ZipFinished { dest, ok, err } => {
                    if ok {
                        if let Some(ref mut idx) = *self.pc_index.write() {
                            if let Ok(meta) = std::fs::symlink_metadata(&dest) {
                                let mtime = meta
                                    .modified()
                                    .ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs())
                                    .unwrap_or(0);
                                idx.upsert_path(&dest, false, meta.len(), mtime);
                            }
                        }
                        let name = dest
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "Archive".into());
                        platform::show_spotlight_notification(
                            self.hwnd,
                            "Compressed to ZIP",
                            &format!("Created {name}"),
                        );
                    } else if let Some(msg) = err {
                        platform::show_spotlight_notification(
                            self.hwnd,
                            "Compression failed",
                            &msg,
                        );
                    }
                }
                BgEvent::HwDeviceReady(hw) => {
                    self.pending_hw_device = Some(hw);
                    need_paint = true;
                }
            }
        }
        if !requeue_icons.is_empty() && !need_rebuild {
            let current_gen = self.search_gen.load(Ordering::Relaxed);
            for key in requeue_icons {
                if self.cpu_icon_cache.contains(&key) || self.requested_icons.contains_key(&key) {
                    continue;
                }
                if let Some(res) = self
                    .results
                    .iter()
                    .find(|r| r.icon_key.as_deref() == Some(key.as_str()))
                {
                    match &res.action {
                        ResultAction::LaunchApp(app_item) => {
                            self.requested_icons.insert(key.clone(), current_gen);
                            self.icon_pool.push_urgent(IconJob::App {
                                key,
                                app: app_item.clone(),
                                gen_id: current_gen,
                            });
                        }
                        ResultAction::OpenFile(path) | ResultAction::OpenFolderInVelum(path) => {
                            let ext = path
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_lowercase())
                                .unwrap_or_default();
                            self.requested_icons.insert(key.clone(), current_gen);
                            self.icon_pool.push_urgent(IconJob::Path {
                                key,
                                path: path.clone(),
                                is_dir: res.preview_is_dir,
                                ext,
                                gen_id: current_gen,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        if need_rebuild {
            if self.actions_menu.is_none() && self.rename_target.is_none() {
                self.rebuild_results_inner(win, true);
                need_paint = true;
            } else {
                self.pending_rebuild_on_menu_close = true;
            }
        }
        if need_paint && win.is_visible() {
            win.request_paint();
        }
    }

    fn render(&mut self, win: &Window) {
        let Some(mut gfx) = self.gfx.take() else {
            return;
        };
        if let Some(hw) = self.pending_hw_device.take() {
            if gfx.install_hardware_device(hw) {
                self.last_device_gen = gfx.device_generation;
                self.icon_cache.clear();
                self.text_layouts.clear();
                self.preview_cache = None;
                self.gfx = Some(gfx);
                if self.show_preview {
                    self.refresh_preview_cache();
                }
                if !self.cpu_icon_cache.contains("__folder_sm__")
                    && !self.requested_icons.contains_key("__folder_sm__")
                {
                    self.seed_core_icons();
                }
                let Some(taken) = self.gfx.take() else { return; };
                gfx = taken;
            }
        }
        if gfx.device_generation != self.last_device_gen {
            self.last_device_gen = gfx.device_generation;
            self.icon_cache.clear();
            self.text_layouts.clear();
            self.preview_cache = None;
            self.gfx = Some(gfx);
            if self.show_preview {
                self.refresh_preview_cache();
            }
            if !self.cpu_icon_cache.contains("__folder_sm__")
                && !self.requested_icons.contains_key("__folder_sm__")
            {
                self.seed_core_icons();
            }
            let Some(taken) = self.gfx.take() else { return; };
            gfx = taken;
        }

        let (cw, ch) = win.client_size_dip();
        self.hits.clear();
        let pal = self.palette;
        let card_bg = if pal.is_dark { pal.bg_main } else { pal.bg_status_bar };
        let panel_bg = if pal.is_dark { pal.bg_status_bar } else { pal.bg_main };
        let border_col = pal.border_menu;

        gfx.begin_draw(theme::TRANSPARENT);
        let shell_r = self.current_shell_rect(cw, ch);
        gfx.fill_rounded_rect(shell_r, SHELL_RADIUS, card_bg);
        gfx.stroke_rounded_rect(shell_r, SHELL_RADIUS, border_col, 1.0);

        let ox = shell_r.x;
        let oy = shell_r.y;
        let w = shell_r.w;
        let h = shell_r.h;

        let (inp_r, timer_chip, clear_r) = self.header_geometry(Some(&gfx), shell_r);
        gfx.draw_text(
            if self.rename_target.is_some() {
                theme::icons::RENAME
            } else {
                theme::icons::SEARCH
            },
            Rect::new(ox + 16.0, oy, 22.0, HEADER_H),
            FontKey::Icon14,
            pal.text_secondary,
            TextAlign::Center,
        );
        self.input.draw(&gfx, inp_r, FontKey::Ui14Semi, &pal);
        if let Some((chip_r, chip_text, urgent)) = timer_chip {
            let chip_bg = if urgent {
                pal.border_focus.with_alpha(if self.hovered_timer_chip { 0.30 } else { 0.18 })
            } else if self.hovered_timer_chip {
                pal.bg_hover
            } else {
                pal.bg_input
            };
            let chip_border = if urgent { pal.border_focus } else { pal.border_subtle };
            gfx.fill_rounded_rect(chip_r, 6.0, chip_bg);
            gfx.stroke_rounded_rect(chip_r, 6.0, chip_border, 1.0);
            gfx.draw_text(
                theme::icons::CLOCK,
                Rect::new(chip_r.x + 6.0, chip_r.y, 14.0, chip_r.h),
                FontKey::Icon10,
                if urgent { pal.border_focus } else { pal.text_secondary },
                TextAlign::Center,
            );
            gfx.draw_text(
                &chip_text,
                Rect::new(chip_r.x + 22.0, chip_r.y, (chip_r.w - 28.0).max(20.0), chip_r.h),
                FontKey::Ui11,
                if urgent { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            self.hits.push(HitBox {
                rect: chip_r,
                kind: HitKind::LiveTimerChip,
                cursor: CursorKind::Pointer,
            });
        }
        if !self.input.text.is_empty() {
            let cx = clear_r.x + clear_r.w * 0.5;
            let cy = clear_r.y + clear_r.h * 0.5;
            let r = 3.8_f32;
            let col = if self.hovered_clear { pal.text_primary } else { pal.text_muted };
            gfx.draw_round_line(cx - r, cy - r, cx + r, cy + r, col, 1.35);
            gfx.draw_round_line(cx + r, cy - r, cx - r, cy + r, col, 1.35);
            self.hits.push(HitBox {
                rect: clear_r,
                kind: HitKind::ClearQuery,
                cursor: CursorKind::Pointer,
            });
        }

        let has_rows = !self.results.is_empty();
        let show_body = has_rows || !self.input.text.trim().is_empty();
        if !show_body {
            gfx.end_draw();
            self.gfx = Some(gfx);
            return;
        }

        let panel_r = Rect::new(
            ox + CARD_PAD_X,
            oy + HEADER_H,
            (w - CARD_PAD_X * 2.0).max(80.0),
            (h - HEADER_H - FOOTER_H).max(32.0),
        );
        gfx.fill_rounded_rect(panel_r, PANEL_RADIUS, panel_bg);
        gfx.stroke_rounded_rect(panel_r, PANEL_RADIUS, pal.border_subtle, 1.0);

        let preview_t = ease_out_cubic(self.preview_anim);
        let list_x = panel_r.x;
        let list_w = (BASE_W - CARD_PAD_X * 2.0).min(panel_r.w).max(240.0);
        let list_top = panel_r.y + 4.0;
        let list_bottom = (panel_r.y + panel_r.h - 4.0).max(list_top);
        let view_h = (list_bottom - list_top).max(1.0);

        if !has_rows {
            gfx.draw_text(
                "No results found",
                panel_r,
                FontKey::Ui125,
                pal.text_dim,
                TextAlign::Center,
            );
        } else {
            let max_scroll = (self.cached_layout.total_h - view_h).max(0.0);
            let row_right_pad = if max_scroll > 0.5 { 13.0 } else { 6.0 };
            self.target_scroll_y = self.target_scroll_y.clamp(0.0, max_scroll);
            let scroll_y = self.scroll_y.clamp(0.0, max_scroll);
            self.scroll_y = scroll_y;

            let emoji_grid_geom = (
                list_x + 8.0,
                (((list_w - 8.0 - row_right_pad - 2.0).max(200.0)
                    - EMOJI_GRID_GAP * (EMOJI_GRID_COLS as f32 - 1.0))
                    / (EMOJI_GRID_COLS as f32))
                    .floor(),
            );
            let mut sel_target: Option<(Rect, f32)> = None;
            for slot in &self.cached_layout.slots {
                match *slot {
                    LayoutSlot::EmojiGrid { y, start_idx, count } => {
                        if self.selected_idx >= start_idx && self.selected_idx < start_idx + count {
                            let col = self.selected_idx - start_idx;
                            let sy = list_top + y;
                            let tx = emoji_grid_geom.0 + (col as f32) * (emoji_grid_geom.1 + EMOJI_GRID_GAP);
                            sel_target = Some((Rect::new(tx, sy, emoji_grid_geom.1, EMOJI_TILE_H), 10.0));
                            break;
                        }
                    }
                    LayoutSlot::Item { y, idx } => {
                        if idx == self.selected_idx {
                            let sy = list_top + y;
                            sel_target = Some((
                                Rect::new(list_x + 6.0, sy, (list_w - 6.0 - row_right_pad).max(120.0), ROW_H),
                                8.0,
                            ));
                            break;
                        }
                    }
                    _ => {}
                }
            }

            gfx.push_clip(Rect::new(list_x + 1.0, list_top, list_w - 2.0, view_h));
            if let Some((tgt_r, radius)) = sel_target {
                let anims_on = self.animations_enabled();
                let raw_r = if !anims_on {
                    self.sel_anim_rect = Some(tgt_r);
                    self.sel_target_rect = Some(tgt_r);
                    tgt_r
                } else {
                    let cur_r = match self.sel_anim_rect {
                        Some(cur)
                            if (cur.y - tgt_r.y).abs() <= 160.0
                                && (cur.x - tgt_r.x).abs() <= 160.0 =>
                        {
                            cur
                        }
                        _ => tgt_r,
                    };
                    self.sel_anim_rect = Some(cur_r);
                    self.sel_target_rect = Some(tgt_r);
                    cur_r
                };
                let draw_r = Rect::new(raw_r.x, raw_r.y - scroll_y, raw_r.w, raw_r.h);
                if draw_r.y + draw_r.h >= list_top && draw_r.y <= list_bottom {
                    gfx.fill_rounded_rect(draw_r, radius, pal.bg_selected);
                    gfx.stroke_rounded_rect(draw_r, radius, pal.border_selected, 0.7);
                }
            } else {
                self.sel_anim_rect = None;
                self.sel_target_rect = None;
            }
            for slot in &self.cached_layout.slots {
                match *slot {
                    LayoutSlot::Divider { y } => {
                        let sy = list_top + y - scroll_y;
                        if sy + GROUP_DIV_H < list_top || sy > list_bottom {
                            continue;
                        }
                        let ly = sy + GROUP_DIV_H * 0.5;
                        gfx.draw_line(list_x + 10.0, ly, list_x + list_w - row_right_pad - 4.0, ly, pal.border_subtle, 1.0);
                    }
                    LayoutSlot::Header { y, label } => {
                        let sy = list_top + y - scroll_y;
                        if sy + GROUP_HDR_H < list_top || sy > list_bottom {
                            continue;
                        }
                        draw_cached_single_line(
                            &mut self.text_layouts,
                            &gfx,
                            label,
                            Rect::new(list_x + 16.0, sy + 2.0, list_w - 22.0 - row_right_pad, GROUP_HDR_H - 2.0),
                            FontKey::Ui115,
                            TextAlign::Left,
                            pal.text_dim,
                        );
                        if label == "Emojis" {
                            let hint = "Click to copy";
                            let hint_w = (gfx.measure_text(hint, FontKey::Ui11) + 2.0).ceil();
                            let right_x = list_x + list_w - row_right_pad - 10.0;
                            let hint_x = (right_x - hint_w).max(list_x + 80.0);
                            draw_cached_single_line(
                                &mut self.text_layouts,
                                &gfx,
                                hint,
                                Rect::new(hint_x, sy + 2.0, right_x - hint_x, GROUP_HDR_H - 2.0),
                                FontKey::Ui11,
                                TextAlign::Right,
                                pal.text_dim,
                            );
                            let active_emoji = self
                                .hovered_row
                                .filter(|&idx| self.results.get(idx).is_some_and(|r| r.category == "Emoji"))
                                .or_else(|| {
                                    self.results
                                        .get(self.selected_idx)
                                        .filter(|r| r.category == "Emoji")
                                        .map(|_| self.selected_idx)
                                });
                            if let Some(e_idx) = active_emoji {
                                if let Some(item) = self.results.get(e_idx) {
                                    let hdr_w = gfx.measure_text(label, FontKey::Ui115).ceil();
                                    let name_x = list_x + 16.0 + hdr_w + 8.0;
                                    let max_name_w = (hint_x - 8.0 - name_x).max(0.0);
                                    if max_name_w > 24.0 {
                                        draw_cached_single_line(
                                            &mut self.text_layouts,
                                            &gfx,
                                            &item.title,
                                            Rect::new(name_x, sy + 2.0, max_name_w, GROUP_HDR_H - 2.0),
                                            FontKey::Ui11,
                                            TextAlign::Left,
                                            pal.text_muted,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    LayoutSlot::EmojiGrid { y, start_idx, count } => {
                        let sy = list_top + y - scroll_y;
                        if sy + EMOJI_TILE_H < list_top || sy > list_bottom {
                            continue;
                        }
                        let grid_x = list_x + 8.0;
                        let grid_w = (list_w - 8.0 - row_right_pad - 2.0).max(200.0);
                        let tile_w = ((grid_w - EMOJI_GRID_GAP * (EMOJI_GRID_COLS as f32 - 1.0))
                            / (EMOJI_GRID_COLS as f32))
                            .floor();
                        let hit_y0 = sy.max(list_top);
                        let hit_y1 = (sy + EMOJI_TILE_H).min(list_bottom);
                        for col in 0..count {
                            let idx = start_idx + col;
                            let Some(item) = self.results.get(idx) else {
                                continue;
                            };
                            let tx = grid_x + (col as f32) * (tile_w + EMOJI_GRID_GAP);
                            let tile_r = Rect::new(tx, sy, tile_w, EMOJI_TILE_H);
                            let selected = idx == self.selected_idx;
                            let hovered = self.hovered_row == Some(idx);
                            if !selected && hovered {
                                gfx.fill_rounded_rect(tile_r, 10.0, pal.bg_hover);
                            }
                            draw_cached_single_line(
                                &mut self.text_layouts,
                                &gfx,
                                item.icon_glyph,
                                tile_r,
                                FontKey::Emoji36,
                                TextAlign::Center,
                                pal.text_primary,
                            );
                            if hit_y1 > hit_y0 + 2.0 {
                                self.hits.push(HitBox {
                                    rect: Rect::new(tx, hit_y0, tile_w, hit_y1 - hit_y0),
                                    kind: HitKind::Row(idx),
                                    cursor: CursorKind::Pointer,
                                });
                            }
                        }
                    }
                    LayoutSlot::Item { y, idx } => {
                        let sy = list_top + y - scroll_y;
                        if sy + ROW_H < list_top || sy > list_bottom {
                            continue;
                        }
                        let Some(item) = self.results.get(idx) else {
                            continue;
                        };
                        let rr = Rect::new(list_x + 6.0, sy, (list_w - 6.0 - row_right_pad).max(120.0), ROW_H);
                        let selected = idx == self.selected_idx;
                        let hovered = self.hovered_row == Some(idx);
                        if !selected && hovered {
                            gfx.fill_rounded_rect(rr, 8.0, pal.bg_hover);
                        }

                        let icon_box = Rect::new(rr.x + 10.0, rr.y + 10.0, 24.0, 24.0);
                        let is_urgent_timer = matches!(item.action, ResultAction::DismissTimer(_))
                            && matches!(item.category, "Timer" | "Alarm" | "Reminder")
                            && (item.title.starts_with("Done")
                                || item.title.starts_with("Alarm ·")
                                || item.title.starts_with("Due ·"));
                        let icon_col = if is_urgent_timer {
                            pal.border_focus
                        } else if selected {
                            pal.text_primary
                        } else {
                            pal.text_secondary
                        };
                        if let Some(ref c) = item.color {
                            let sw = Color::rgb(c.r, c.g, c.b);
                            gfx.fill_rounded_rect(Rect::new(icon_box.x + 2.0, icon_box.y + 2.0, 20.0, 20.0), 5.0, sw);
                            gfx.stroke_rounded_rect(Rect::new(icon_box.x + 2.0, icon_box.y + 2.0, 20.0, 20.0), 5.0, pal.border_subtle, 1.0);
                        } else if item.vector_icon != ResultVectorIcon::None {
                            match item.vector_icon {
                                ResultVectorIcon::CurrencyExchange => gfx.draw_currency_exchange_icon(icon_box, icon_col),
                                ResultVectorIcon::GitHub => gfx.draw_github_icon(icon_box, icon_col),
                                ResultVectorIcon::YouTube => gfx.draw_youtube_icon(icon_box, icon_col),
                                ResultVectorIcon::Emoji => {
                                    gfx.draw_text(
                                        item.icon_glyph,
                                        icon_box,
                                        FontKey::Emoji16,
                                        icon_col,
                                        TextAlign::Center,
                                    );
                                }
                                ResultVectorIcon::None => {}
                            }
                        } else if self.settings.icon_style == IconStyle::Windows {
                            let mut drawn = false;
                            if let Some(ref k) = item.icon_key {
                                if let Some(b) = self.icon_cache.get_touch(k) {
                                    let (bw, bh) = Renderer::bitmap_size(b);
                                    let sc = (20.0 / bw.max(1.0)).min(20.0 / bh.max(1.0));
                                    let dw = bw * sc;
                                    let dh = bh * sc;
                                    gfx.draw_bitmap(
                                        b,
                                        Rect::new(icon_box.x + (24.0 - dw) * 0.5, icon_box.y + (24.0 - dh) * 0.5, dw, dh),
                                        1.0,
                                    );
                                    drawn = true;
                                } else if let Some(cpu) = self.cpu_icon_cache.get_touch(k).cloned() {
                                    if let Some(b) = gfx.create_bitmap_from_bgra(cpu.width, cpu.height, &cpu.pixels) {
                                        let (bw, bh) = Renderer::bitmap_size(&b);
                                        let sc = (20.0 / bw.max(1.0)).min(20.0 / bh.max(1.0));
                                        let dw = bw * sc;
                                        let dh = bh * sc;
                                        gfx.draw_bitmap(
                                            &b,
                                            Rect::new(icon_box.x + (24.0 - dw) * 0.5, icon_box.y + (24.0 - dh) * 0.5, dw, dh),
                                            1.0,
                                        );
                                        let evicted = self.icon_cache.insert(k.clone(), b);
                                        for old in evicted {
                                            self.requested_icons.remove(&old);
                                        }
                                        drawn = true;
                                    } else {
                                        self.cpu_icon_cache.remove(k);
                                        self.requested_icons.remove(k);
                                    }
                                }
                            }
                            if !drawn {
                                gfx.draw_text(
                                    item.icon_glyph,
                                    icon_box,
                                    FontKey::Icon14,
                                    icon_col,
                                    TextAlign::Center,
                                );
                            }
                        } else {
                            gfx.draw_text(
                                item.icon_glyph,
                                icon_box,
                                FontKey::Icon14,
                                icon_col,
                                TextAlign::Center,
                            );
                        }

                        let cat_w = *self.cat_widths.entry(item.category).or_insert_with(|| {
                            (gfx.measure_text(item.category, FontKey::Ui11) + 16.0).clamp(48.0, 96.0)
                        });
                        let text_x = rr.x + 44.0;
                        let text_w = (rr.w - 44.0 - cat_w - 8.0).max(80.0);
                        draw_cached_single_line(
                            &mut self.text_layouts,
                            &gfx,
                            &item.title,
                            Rect::new(text_x, rr.y + 5.0, text_w, 18.0),
                            FontKey::Ui125Semi,
                            TextAlign::Left,
                            if selected { pal.text_primary } else { pal.text_body },
                        );
                        draw_cached_single_line(
                            &mut self.text_layouts,
                            &gfx,
                            &item.subtitle,
                            Rect::new(text_x, rr.y + 23.0, text_w, 15.0),
                            FontKey::Ui11,
                            TextAlign::Left,
                            pal.text_muted,
                        );
                        draw_cached_single_line(
                            &mut self.text_layouts,
                            &gfx,
                            item.category,
                            Rect::new(rr.x + rr.w - cat_w - 10.0, rr.y, cat_w, rr.h),
                            FontKey::Ui11,
                            TextAlign::Right,
                            pal.text_dim,
                        );

                        let hit_y0 = sy.max(list_top);
                        let hit_y1 = (sy + ROW_H).min(list_bottom);
                        if hit_y1 > hit_y0 + 2.0 {
                            self.hits.push(HitBox {
                                rect: Rect::new(rr.x, hit_y0, rr.w, hit_y1 - hit_y0),
                                kind: HitKind::Row(idx),
                                cursor: CursorKind::Pointer,
                            });
                        }
                    }
                }
            }

            let fade_size = 48.0_f32.min(view_h * 0.45);
            if scroll_y > 0.5 {
                let top_alpha = (scroll_y / 24.0).clamp(0.0, 1.0);
                gfx.fill_vertical_fade(
                    Rect::new(list_x + 1.0, list_top, list_w - 2.0, fade_size),
                    panel_bg.with_alpha(panel_bg.a * top_alpha),
                    true,
                );
            }

            if scroll_y + view_h < self.cached_layout.total_h - 0.5 {
                let rem = (self.cached_layout.total_h - (scroll_y + view_h)).max(0.0);
                let bot_alpha = (rem / 24.0).clamp(0.0, 1.0);
                gfx.fill_vertical_fade(
                    Rect::new(list_x + 1.0, list_bottom - fade_size, list_w - 2.0, fade_size),
                    panel_bg.with_alpha(panel_bg.a * bot_alpha),
                    false,
                );
            }
            gfx.pop_clip();

            if max_scroll > 0.5 {
                let sb_right = list_x + list_w;
                let near_sb = self.mouse_x >= sb_right - 16.0
                    && self.mouse_x <= sb_right
                    && self.mouse_y >= list_top
                    && self.mouse_y <= list_bottom;
                let anims_on = self.animations_enabled();
                let sb_alpha = if near_sb {
                    1.0
                } else if let Some(ts) = self.scroll_active_at {
                    let el = ts.elapsed().as_secs_f32();
                    if !anims_on {
                        if el < 0.85 { 1.0 } else { 0.0 }
                    } else if el < 0.85 {
                        1.0
                    } else if el < 1.25 {
                        (1.0 - (el - 0.85) / 0.40).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                if sb_alpha > 0.01 {
                    let track_h = (view_h - 12.0).max(20.0);
                    let ratio = (view_h / self.cached_layout.total_h).clamp(0.08, 1.0);
                    let thumb_h = (track_h * ratio).max(22.0);
                    let prog = (scroll_y / max_scroll).clamp(0.0, 1.0);
                    let ty = list_top + 6.0 + prog * (track_h - thumb_h);
                    gfx.fill_rounded_rect(
                        Rect::new(sb_right - 7.0, ty, 3.0, thumb_h),
                        1.5,
                        pal.scrollbar_thumb.with_alpha(pal.scrollbar_thumb.a * sb_alpha),
                    );
                }
            }

            if preview_t > 0.02 && (panel_r.x + panel_r.w) > (list_x + list_w + 4.0) {
                let px = list_x + list_w;
                let pw = ((panel_r.x + panel_r.w) - px).max(1.0);
                let pr = Rect::new(px + 1.0, panel_r.y + 4.0, (pw - 2.0).max(1.0), (panel_r.h - 8.0).max(20.0));
                gfx.draw_line(
                    px,
                    panel_r.y + 8.0,
                    px,
                    panel_r.y + panel_r.h - 8.0,
                    pal.border_subtle.with_alpha(pal.border_subtle.a * preview_t),
                    1.0,
                );
                gfx.push_clip(pr);
                let slide_dx = if self.animations_enabled() {
                    (1.0 - preview_t) * 6.0
                } else {
                    0.0
                };
                let inner = Rect::new(
                    pr.x + 16.0 + slide_dx,
                    pr.y + 14.0,
                    (pr.w - 32.0).max(40.0),
                    (pr.h - 28.0).max(40.0),
                );
                let fade = |c: Color| c.with_alpha(c.a * preview_t);
                let matching_shell = if let Some(ref st) = self.shell_output {
                    let sel_cmd = self.results.get(self.selected_idx).and_then(|r| match &r.action {
                        ResultAction::RunShellInline(s) | ResultAction::OpenShellTerminal { spec: s, .. } => {
                            Some(s.command.as_str())
                        }
                        _ => None,
                    });
                    sel_cmd.is_some_and(|c| c == st.command)
                } else {
                    false
                };

                if matching_shell {
                    if let Some(ref mut st) = self.shell_output {
                        let cmd_hdr = format!("$ {}", st.command);
                        gfx.draw_text(
                            &cmd_hdr,
                            Rect::new(inner.x, inner.y, inner.w, 18.0),
                            FontKey::Mono115,
                            fade(pal.text_primary),
                            TextAlign::Left,
                        );
                        let (status_lbl, status_col, badge_bg) = if st.running {
                            (
                                format!("{} · Running...", st.shell_label),
                                fade(theme::ACCENT_AMBER),
                                fade(theme::ACCENT_AMBER_BG),
                            )
                        } else if st.exit_code == Some(0) {
                            (
                                format!("{} · Exit 0 · {} ms", st.shell_label, st.elapsed_ms),
                                fade(theme::ACCENT_GREEN),
                                fade(theme::ACCENT_GREEN_BG),
                            )
                        } else {
                            (
                                format!(
                                    "{} · Exit {} · {} ms",
                                    st.shell_label,
                                    st.exit_code.unwrap_or(-1),
                                    st.elapsed_ms
                                ),
                                fade(theme::ACCENT_RED),
                                fade(theme::ACCENT_RED_BG),
                            )
                        };
                        let badge_r = Rect::new(inner.x, inner.y + 22.0, inner.w.min(200.0), 20.0);
                        gfx.fill_rounded_rect(badge_r, 5.0, badge_bg);
                        gfx.draw_text(
                            &status_lbl,
                            badge_r.inset(7.0, 0.0),
                            FontKey::Ui105Semi,
                            status_col,
                            TextAlign::Left,
                        );
                        let out_box = Rect::new(inner.x, inner.y + 50.0, inner.w, (inner.h - 54.0).max(40.0));
                        gfx.fill_rounded_rect(out_box, 6.0, fade(pal.bg_input));
                        gfx.stroke_rounded_rect(out_box, 6.0, fade(pal.border_subtle), 0.8);
                        let out_clip = out_box.inset(8.0, 6.0);
                        let clip_w_bits = out_clip.w.to_bits();
                        let out_len = st.output.len();
                        let need_rebuild = st
                            .cached_layout
                            .as_ref()
                            .is_none_or(|(l, wb, _, _)| *l != out_len || *wb != clip_w_bits);
                        if need_rebuild {
                            if let Some(lay) = gfx.create_wrapped_layout(&st.output, FontKey::Mono11, out_clip.w, 8192.0) {
                                let (_, ch) = Renderer::layout_size(&lay);
                                st.cached_layout = Some((out_len, clip_w_bits, lay, (ch - out_clip.h).max(0.0)));
                            } else {
                                st.cached_layout = None;
                            }
                        }
                        let max_scroll = st.cached_layout.as_ref().map(|c| c.3).unwrap_or(0.0);
                        st.max_scroll = max_scroll;
                        st.scroll_y = st.scroll_y.clamp(0.0, max_scroll);
                        gfx.push_clip(out_clip);
                        if let Some((_, _, ref lay, _)) = st.cached_layout {
                            gfx.draw_text_layout(lay, out_clip.x, out_clip.y - st.scroll_y, fade(pal.text_body));
                        }
                        gfx.pop_clip();
                    }
                } else if let Some(sel) = self.results.get(self.selected_idx) {
                    if let Some(ref c) = sel.color {
                        let sw_r = Rect::new(inner.x, inner.y, inner.w, 84.0);
                        gfx.fill_rounded_rect(sw_r, 8.0, fade(Color::rgb(c.r, c.g, c.b)));
                        gfx.stroke_rounded_rect(sw_r, 8.0, fade(pal.border_subtle), 1.0);
                        gfx.draw_text(&c.hex, Rect::new(inner.x, inner.y + 96.0, inner.w, 20.0), FontKey::Ui14Semi, fade(pal.text_primary), TextAlign::Left);
                        gfx.draw_text(&c.rgb_str, Rect::new(inner.x, inner.y + 120.0, inner.w, 18.0), FontKey::Mono115, fade(pal.text_secondary), TextAlign::Left);
                        gfx.draw_text(&c.hsl_str, Rect::new(inner.x, inner.y + 140.0, inner.w, 18.0), FontKey::Mono115, fade(pal.text_secondary), TextAlign::Left);
                    } else if let Some(ref clip_txt) = sel.preview_text {
                        gfx.draw_text("Clipboard Text", Rect::new(inner.x, inner.y, inner.w, 18.0), FontKey::Ui125Semi, fade(pal.text_primary), TextAlign::Left);
                        gfx.draw_text_wrapped(clip_txt, Rect::new(inner.x, inner.y + 26.0, inner.w, (inner.h - 32.0).max(40.0)), FontKey::Mono11, fade(pal.text_body));
                    } else if let Some(ref p) = sel.preview_path {
                        let mut y_cur = inner.y;
                        let media_max_h = (inner.h - 86.0).clamp(64.0, 136.0);
                        if let Some(ref cache) = self.preview_cache {
                            if cache.path == *p {
                                if let Some(ref img) = cache.image {
                                    let (bw, bh) = Renderer::bitmap_size(img);
                                    let max_w = inner.w;
                                    let sc = (max_w / bw.max(1.0)).min(media_max_h / bh.max(1.0));
                                    let dw = bw * sc;
                                    let dh = bh * sc;
                                    let dst = Rect::new(inner.x + (inner.w - dw) * 0.5, y_cur, dw, dh);
                                    gfx.draw_bitmap(img, dst, preview_t);
                                    y_cur += dh + 12.0;
                                } else if let Some(ref snip) = cache.snippet {
                                    let snip_h = (inner.h - 86.0).clamp(64.0, 132.0);
                                    let box_r = Rect::new(inner.x, y_cur, inner.w, snip_h);
                                    gfx.fill_rounded_rect(box_r, 6.0, fade(pal.bg_input));
                                    gfx.stroke_rounded_rect(box_r, 6.0, fade(pal.border_subtle), 0.8);
                                    gfx.draw_text_wrapped(snip, box_r.inset(8.0, 6.0), FontKey::Mono11, fade(pal.text_body));
                                    y_cur += snip_h + 10.0;
                                }
                            }
                        }
                        let _ = self.preview_cache.as_ref().map(|c| c.image_attempted);
                        gfx.draw_text(&sel.title, Rect::new(inner.x, y_cur, inner.w, 20.0), FontKey::Ui13, fade(pal.text_primary), TextAlign::Left);
                        y_cur += 24.0;
                        let meta_lbl = if sel.preview_is_dir {
                            "Folder".to_string()
                        } else if sel.preview_size > 0 {
                            format!("{} · {}", sel.category, format_size(sel.preview_size))
                        } else {
                            sel.category.to_string()
                        };
                        gfx.draw_text(&meta_lbl, Rect::new(inner.x, y_cur, inner.w, 16.0), FontKey::Ui115, fade(pal.text_secondary), TextAlign::Left);
                        y_cur += 20.0;
                        let rem_h = (inner.y + inner.h - y_cur).max(16.0);
                        gfx.draw_text_wrapped(&p.to_string_lossy(), Rect::new(inner.x, y_cur, inner.w, rem_h), FontKey::Mono11, fade(pal.text_dim));
                    } else if let ResultAction::RunShellInline(ref spec) | ResultAction::OpenShellTerminal { ref spec, .. } = sel.action {
                        gfx.draw_text(
                            &format!("$ {}", spec.command),
                            Rect::new(inner.x, inner.y, inner.w, 20.0),
                            FontKey::Mono115,
                            fade(pal.text_primary),
                            TextAlign::Left,
                        );
                        gfx.draw_text_wrapped(
                            "Press Enter to run inline and capture stdout/stderr, or choose Open in Terminal to run interactively.\n\nTip: Press Ctrl+K for Actions.",
                            Rect::new(inner.x, inner.y + 30.0, inner.w, 120.0),
                            FontKey::Ui12,
                            fade(pal.text_secondary),
                        );
                    } else if sel.category == "Emoji" {
                        let tile_r = Rect::new(inner.x + (inner.w - 72.0) * 0.5, inner.y + 8.0, 72.0, 72.0);
                        gfx.fill_rounded_rect(tile_r, 12.0, fade(pal.bg_input));
                        gfx.stroke_rounded_rect(tile_r, 12.0, fade(pal.border_subtle), 1.0);
                        gfx.draw_text(sel.icon_glyph, tile_r, FontKey::Emoji36, fade(pal.text_primary), TextAlign::Center);
                        gfx.draw_text(&sel.title, Rect::new(inner.x, inner.y + 92.0, inner.w, 22.0), FontKey::Ui14Semi, fade(pal.text_primary), TextAlign::Center);
                        gfx.draw_text_wrapped(&sel.subtitle, Rect::new(inner.x, inner.y + 118.0, inner.w, 48.0), FontKey::Ui115, fade(pal.text_secondary));
                        let codepoints: String = sel
                            .icon_glyph
                            .chars()
                            .map(|c| format!("U+{:04X}", c as u32))
                            .collect::<Vec<_>>()
                            .join(" ");
                        gfx.draw_text(&codepoints, Rect::new(inner.x, inner.y + 172.0, inner.w, 18.0), FontKey::Mono11, fade(pal.text_dim), TextAlign::Center);
                    } else {
                        gfx.draw_text(&sel.title, Rect::new(inner.x, inner.y + 8.0, inner.w, 26.0), FontKey::Ui14Semi, fade(pal.text_primary), TextAlign::Left);
                        gfx.draw_text_wrapped(&sel.subtitle, Rect::new(inner.x, inner.y + 40.0, inner.w, 48.0), FontKey::Ui12, fade(pal.text_secondary));
                        gfx.draw_text(sel.category, Rect::new(inner.x, inner.y + 92.0, inner.w, 18.0), FontKey::Ui11, fade(pal.text_dim), TextAlign::Left);
                    }
                }
                gfx.pop_clip();
            }
        }

        gfx.mask_rounded_corners(panel_r, PANEL_RADIUS, card_bg);
        gfx.stroke_rounded_rect(panel_r, PANEL_RADIUS, pal.border_subtle, 1.0);

        let fy = oy + h - FOOTER_H;
        if let Some(ref menu) = self.actions_menu {
            let back_r = Rect::new(ox + 10.0, fy + (FOOTER_H - 26.0) * 0.5, 190.0, 26.0);
            if self.hovered_actions_toggle {
                gfx.fill_rounded_rect(back_r, 6.0, pal.bg_hover);
            }
            let back_txt = format!("← Actions · {}", menu.target_title);
            gfx.draw_text(
                &back_txt,
                back_r.inset(6.0, 0.0),
                FontKey::Ui115,
                if self.hovered_actions_toggle { pal.text_primary } else { pal.text_secondary },
                TextAlign::Left,
            );
            self.hits.push(HitBox {
                rect: back_r,
                kind: HitKind::ToggleActions,
                cursor: CursorKind::Pointer,
            });
        } else if has_rows {
            let act_btn_lbl = if !self.index_complete { "Indexing… · Actions" } else { "Actions" };
            let btn_lbl_w = (gfx.measure_text(act_btn_lbl, FontKey::Ui115) + 2.0).ceil();
            let k_w = 40.0_f32;
            let k_h = 20.0_f32;
            let btn_w = 8.0 + btn_lbl_w + 6.0 + k_w + 4.0;
            let acts_r = Rect::new(ox + 10.0, fy + (FOOTER_H - 26.0) * 0.5, btn_w, 26.0);
            if self.hovered_actions_toggle {
                gfx.fill_rounded_rect(acts_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(
                act_btn_lbl,
                Rect::new(acts_r.x + 8.0, acts_r.y, btn_lbl_w, acts_r.h),
                FontKey::Ui115,
                if self.hovered_actions_toggle { pal.text_primary } else { pal.text_muted },
                TextAlign::Left,
            );
            let ctrl_cap = Rect::new(acts_r.x + 8.0 + btn_lbl_w + 6.0, acts_r.y + (acts_r.h - k_h) * 0.5, k_w, k_h);
            gfx.fill_rounded_rect(ctrl_cap, 5.0, pal.bg_input);
            gfx.stroke_rounded_rect(ctrl_cap, 5.0, pal.border_subtle, 1.0);
            gfx.draw_text("Ctrl+K", ctrl_cap, FontKey::Ui105Semi, pal.text_dim, TextAlign::Center);
            self.hits.push(HitBox {
                rect: acts_r,
                kind: HitKind::ToggleActions,
                cursor: CursorKind::Pointer,
            });
        }

        if let Some(sel) = self.results.get(self.selected_idx) {
            let act_lbl = primary_action_label(sel);
            let act_lbl_w = (gfx.measure_text(act_lbl, FontKey::Ui12Medium) + 2.0).ceil();
            let key_w = 22.0_f32;
            let key_h = 20.0_f32;
            let act_pad_l = 8.0_f32;
            let act_total_w = act_pad_l + act_lbl_w + 7.0 + key_w + 4.0;
            let act_r = Rect::new(ox + w - 14.0 - act_total_w, fy + (FOOTER_H - 26.0) * 0.5, act_total_w, 26.0);
            if self.hovered_primary_action {
                gfx.fill_rounded_rect(act_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(
                act_lbl,
                Rect::new(act_r.x + act_pad_l, act_r.y, act_lbl_w, act_r.h),
                FontKey::Ui12Medium,
                if self.hovered_primary_action { pal.text_primary } else { pal.text_body },
                TextAlign::Left,
            );
            let enter_cap = Rect::new(act_r.x + act_pad_l + act_lbl_w + 7.0, act_r.y + (act_r.h - key_h) * 0.5, key_w, key_h);
            gfx.fill_rounded_rect(enter_cap, 5.0, pal.bg_input);
            gfx.stroke_rounded_rect(enter_cap, 5.0, pal.border_subtle, 1.0);
            let ecx = enter_cap.x + enter_cap.w * 0.5;
            let ecy = enter_cap.y + enter_cap.h * 0.5;
            let ecol = pal.text_secondary;
            gfx.draw_round_line(ecx + 4.2, ecy - 3.2, ecx + 4.2, ecy + 1.4, ecol, 1.35);
            gfx.draw_round_line(ecx + 4.2, ecy + 1.4, ecx - 4.0, ecy + 1.4, ecol, 1.35);
            gfx.draw_round_line(ecx - 4.0, ecy + 1.4, ecx - 1.5, ecy - 1.1, ecol, 1.35);
            gfx.draw_round_line(ecx - 4.0, ecy + 1.4, ecx - 1.5, ecy + 3.9, ecol, 1.35);
            self.hits.push(HitBox {
                rect: act_r,
                kind: HitKind::ActivatePrimary,
                cursor: CursorKind::Pointer,
            });

            let tab_lbl = if self.show_preview { "Hide" } else { "Preview" };
            let tab_lbl_w = (gfx.measure_text(tab_lbl, FontKey::Ui115) + 2.0).ceil();
            let tab_key_w = 28.0_f32;
            let tab_total_w = 8.0 + tab_lbl_w + 6.0 + tab_key_w + 4.0;
            let tab_r = Rect::new(act_r.x - 10.0 - tab_total_w, act_r.y, tab_total_w, 26.0);
            if self.hovered_preview_toggle {
                gfx.fill_rounded_rect(tab_r, 6.0, pal.bg_hover);
            }
            gfx.draw_text(
                tab_lbl,
                Rect::new(tab_r.x + 8.0, tab_r.y, tab_lbl_w, tab_r.h),
                FontKey::Ui115,
                if self.hovered_preview_toggle { pal.text_primary } else { pal.text_muted },
                TextAlign::Left,
            );
            let tab_cap = Rect::new(tab_r.x + 8.0 + tab_lbl_w + 6.0, tab_r.y + (tab_r.h - key_h) * 0.5, tab_key_w, key_h);
            gfx.fill_rounded_rect(tab_cap, 5.0, pal.bg_input);
            gfx.stroke_rounded_rect(tab_cap, 5.0, pal.border_subtle, 1.0);
            gfx.draw_text("Tab", tab_cap, FontKey::Ui105Semi, pal.text_dim, TextAlign::Center);
            self.hits.push(HitBox {
                rect: tab_r,
                kind: HitKind::TogglePreview,
                cursor: CursorKind::Pointer,
            });
        }

        gfx.end_draw();
        self.gfx = Some(gfx);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<HitKind> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.kind)
    }
}

impl WindowHandler for SpotlightApp {
    fn on_event(&mut self, win: &Window, event: PlatformEvent) {
        const VK_BACK: u16 = 0x08;
        const VK_TAB: u16 = 0x09;
        const VK_RETURN: u16 = 0x0D;
        const VK_ESCAPE: u16 = 0x1B;
        const VK_LEFT: u16 = 0x25;
        const VK_UP: u16 = 0x26;
        const VK_RIGHT: u16 = 0x27;
        const VK_DOWN: u16 = 0x28;
        const VK_PRIOR: u16 = 0x21;
        const VK_NEXT: u16 = 0x22;
        const VK_C: u16 = 0x43;
        const VK_K: u16 = 0x4B;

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
            PlatformEvent::SystemThemeChanged { .. } => {
                self.refresh_theme(win, true);
                win.request_paint();
            }
            PlatformEvent::SpotlightToggle => {
                if win.is_visible() {
                    self.hide_bar(win);
                } else {
                    self.show_bar(win);
                }
            }
            PlatformEvent::SpotlightShow => {
                self.show_bar(win);
            }
            PlatformEvent::WindowDeactivated => {
                self.hide_bar(win);
            }
            PlatformEvent::ClipboardChanged => {
                self.capture_clipboard();
            }
            PlatformEvent::Wake => {
                self.drain_bg(win);
            }
            PlatformEvent::Paint => {
                self.drain_bg(win);
                self.render(win);
            }
            PlatformEvent::AnimTick => {
                let now = Instant::now();
                let raw_dt = now.duration_since(self.last_anim_at).as_secs_f32();
                let dt = if raw_dt > 0.08 { 1.0 / 120.0 } else { raw_dt.clamp(0.001, 0.035) };
                self.last_anim_at = now;
                let anims_on = self.animations_enabled();
                if !anims_on {
                    self.snap_all_animations();
                    if let Some(ts) = self.scroll_active_at {
                        if now.saturating_duration_since(ts).as_secs_f32() >= 0.85 {
                            self.scroll_active_at = None;
                        }
                    }
                } else {
                    let k_scroll = 1.0 - (-34.0 * dt).exp();
                    if (self.target_scroll_y - self.scroll_y).abs() > 0.25 {
                        self.scroll_y += (self.target_scroll_y - self.scroll_y) * k_scroll;
                    } else {
                        self.scroll_y = self.target_scroll_y;
                    }
                    let target_h = self.body_raw_height();
                    let k_h = 1.0 - (-38.0 * dt).exp();
                    if (target_h - self.shell_h_anim).abs() > 0.25 {
                        self.shell_h_anim += (target_h - self.shell_h_anim) * k_h;
                    } else {
                        self.shell_h_anim = target_h;
                    }
                    if let (Some(cur), Some(tgt)) = (self.sel_anim_rect, self.sel_target_rect) {
                        let k_sel = 1.0 - (-40.0 * dt).exp();
                        if (cur.x - tgt.x).abs() > 0.25
                            || (cur.y - tgt.y).abs() > 0.25
                            || (cur.w - tgt.w).abs() > 0.25
                            || (cur.h - tgt.h).abs() > 0.25
                        {
                            self.sel_anim_rect = Some(Rect::new(
                                cur.x + (tgt.x - cur.x) * k_sel,
                                cur.y + (tgt.y - cur.y) * k_sel,
                                cur.w + (tgt.w - cur.w) * k_sel,
                                cur.h + (tgt.h - cur.h) * k_sel,
                            ));
                        } else {
                            self.sel_anim_rect = Some(tgt);
                        }
                    }
                    let pdiff = self.preview_target - self.preview_anim;
                    if pdiff.abs() > 0.002 {
                        let rate = if self.preview_target > self.preview_anim { 30.0 } else { 34.0 };
                        let k = 1.0 - (-rate * dt).exp();
                        self.preview_anim += pdiff * k;
                        if (self.preview_target - self.preview_anim).abs() <= 0.002 {
                            self.preview_anim = self.preview_target;
                        }
                    } else if (self.preview_anim - self.preview_target).abs() > 0.0001 {
                        self.preview_anim = self.preview_target;
                    }
                    if let Some(ts) = self.scroll_active_at {
                        let el = now.duration_since(ts).as_secs_f32();
                        if el >= 1.25 {
                            self.scroll_active_at = None;
                        }
                    }
                    if self.input.focused && win.is_visible() {
                        let blink_on = (self.input.last_blink.elapsed().as_millis() / 530) % 2 == 0;
                        if blink_on != self.last_blink_on {
                            self.last_blink_on = blink_on;
                        }
                    }
                }
                self.process_timers(win);
            }
            PlatformEvent::MouseMove { x, y, .. } => {
                let sr = self.current_shell_rect(self.visible_size.0, self.visible_size.1);
                let mut input_drag_changed = false;
                if self.input.is_dragging() {
                    let (inp_r, _, _) = self.header_geometry(self.gfx.as_ref(), sr);
                    if let Some(ref gfx) = self.gfx {
                        let old_cur = self.input.cursor;
                        self.input.on_mouse_move(gfx, FontKey::Ui14Semi, inp_r, x);
                        input_drag_changed = self.input.cursor != old_cur;
                    }
                }
                let panel_w = (sr.w - CARD_PAD_X * 2.0).max(80.0);
                let list_w = (BASE_W - CARD_PAD_X * 2.0).min(panel_w);
                let sb_right = sr.x + CARD_PAD_X + list_w;
                let list_top = sr.y + HEADER_H + 4.0;
                let list_bottom = (sr.y + sr.h - FOOTER_H - 4.0).max(list_top);
                let near_sb = |mx: f32, my: f32| {
                    mx >= sb_right - 16.0 && mx <= sb_right && my >= list_top && my <= list_bottom
                };
                let can_scroll = self.cached_layout.total_h > (list_bottom - list_top) + 0.5;
                let prev_near = near_sb(self.mouse_x, self.mouse_y);
                let now_near = near_sb(x, y);
                let sb_changed = can_scroll && (prev_near != now_near);
                self.mouse_x = x;
                self.mouse_y = y;
                if prev_near && !now_near && can_scroll {
                    self.scroll_active_at = Some(Instant::now());
                }
                let mut next_row = None;
                let mut next_clr = false;
                let mut next_chip = false;
                let mut next_tab = false;
                let mut next_acts = false;
                let mut next_act = false;
                if let Some(kind) = self.hit_at(x, y) {
                    match kind {
                        HitKind::Row(idx) => next_row = Some(idx),
                        HitKind::ClearQuery => next_clr = true,
                        HitKind::LiveTimerChip => next_chip = true,
                        HitKind::TogglePreview => next_tab = true,
                        HitKind::ToggleActions => next_acts = true,
                        HitKind::ActivatePrimary => next_act = true,
                    }
                }
                if next_row != self.hovered_row
                    || next_clr != self.hovered_clear
                    || next_chip != self.hovered_timer_chip
                    || next_tab != self.hovered_preview_toggle
                    || next_acts != self.hovered_actions_toggle
                    || next_act != self.hovered_primary_action
                    || sb_changed
                    || input_drag_changed
                {
                    self.hovered_row = next_row;
                    self.hovered_clear = next_clr;
                    self.hovered_timer_chip = next_chip;
                    self.hovered_preview_toggle = next_tab;
                    self.hovered_actions_toggle = next_acts;
                    self.hovered_primary_action = next_act;
                    win.request_paint();
                }
            }
            PlatformEvent::MouseUp { button: MouseButton::Left, .. } => {
                if self.input.is_dragging() {
                    self.input.on_mouse_up();
                    win.release_capture();
                    win.request_paint();
                }
            }
            PlatformEvent::CaptureLost => {
                if self.input.is_dragging() {
                    self.input.on_mouse_up();
                    win.request_paint();
                }
            }
            PlatformEvent::MouseLeave => {
                self.mouse_x = -1.0;
                self.mouse_y = -1.0;
                self.hovered_row = None;
                self.hovered_clear = false;
                self.hovered_timer_chip = false;
                self.hovered_preview_toggle = false;
                self.hovered_actions_toggle = false;
                self.hovered_primary_action = false;
                win.request_paint();
            }
            PlatformEvent::MouseDown { x, y, button: MouseButton::Right, .. } => {
                if let Some(HitKind::Row(idx)) = self.hit_at(x, y) {
                    if self.actions_menu.is_none() {
                        self.open_actions_menu(win, idx);
                    } else {
                        self.close_actions_menu(win);
                    }
                }
            }
            PlatformEvent::MouseDown { x, y, button: MouseButton::Left, mods } => {
                match self.hit_at(x, y) {
                    Some(HitKind::ClearQuery) | Some(HitKind::LiveTimerChip) => {
                        self.actions_menu = None;
                        self.input.set_text("", false);
                        self.input.focus(false);
                        if self.rename_target.is_some() {
                            self.refresh_rename_result(win);
                        } else {
                            self.rebuild_results(win);
                        }
                        win.request_paint();
                    }
                    Some(HitKind::Row(idx)) => {
                        self.selected_idx = idx;
                        self.activate_selected(win, mods);
                    }
                    Some(HitKind::ActivatePrimary) => {
                        self.activate_selected(win, mods);
                    }
                    Some(HitKind::TogglePreview) => {
                        self.set_preview_open(win, !self.show_preview);
                        win.request_paint();
                    }
                    Some(HitKind::ToggleActions) => {
                        if self.actions_menu.is_some() {
                            self.close_actions_menu(win);
                        } else {
                            self.open_actions_menu(win, self.selected_idx);
                        }
                    }
                    None => {
                        let shell_r = self.current_shell_rect(self.visible_size.0, self.visible_size.1);
                        if !shell_r.contains(x, y) {
                            self.hide_bar(win);
                        } else if y <= shell_r.y + HEADER_H {
                            self.emoji_grid_focused = false;
                            let (inp_r, _, _) = self.header_geometry(self.gfx.as_ref(), shell_r);
                            if let Some(ref gfx) = self.gfx {
                                self.input.on_mouse_down(gfx, FontKey::Ui14Semi, inp_r, x, mods);
                                win.set_capture();
                                win.request_paint();
                            }
                        }
                    }
                }
            }
            PlatformEvent::MouseWheel { x, y, delta_y, .. } => {
                let sr = self.current_shell_rect(self.visible_size.0, self.visible_size.1);
                let panel_w = (sr.w - CARD_PAD_X * 2.0).max(80.0);
                let list_w = (BASE_W - CARD_PAD_X * 2.0).min(panel_w);
                let prev_split = sr.x + CARD_PAD_X + list_w;
                if self.is_preview_layout_open() && x >= prev_split && y > sr.y + HEADER_H {
                    if let Some(ref mut st) = self.shell_output {
                        let wheel_mul = (platform::wheel_scroll_lines() / 3.0).clamp(0.5, 4.0);
                        st.scroll_y = (st.scroll_y - delta_y * 56.0 * wheel_mul).clamp(0.0, st.max_scroll);
                        win.request_paint();
                        return;
                    }
                }
                if !self.results.is_empty() && delta_y.abs() > 0.001 {
                    let view_h = self.cached_layout.total_h.min(MAX_BODY_H - 8.0).max(self.body_view_height());
                    let max_scroll = (self.cached_layout.total_h - view_h).max(0.0);
                    if max_scroll > 0.5 {
                        let wheel_mul = (platform::wheel_scroll_lines() / 3.0).clamp(0.5, 4.0);
                        self.target_scroll_y = (self.target_scroll_y - delta_y * 88.0 * wheel_mul)
                            .clamp(0.0, max_scroll);
                        if !self.animations_enabled() {
                            self.scroll_y = self.target_scroll_y;
                        } else {
                            self.last_anim_at = Instant::now();
                        }
                        self.hovered_row = None;
                        self.scroll_active_at = Some(Instant::now());
                        win.request_paint();
                    }
                }
            }
            PlatformEvent::KeyDown { vk, mods } => {
                if vk == VK_ESCAPE {
                    if self.rename_target.is_some() {
                        self.cancel_rename(win);
                    } else if self.actions_menu.is_some() {
                        self.close_actions_menu(win);
                    } else if !self.input.text.is_empty() {
                        self.input.set_text("", false);
                        self.input.focus(false);
                        self.rebuild_results(win);
                        win.request_paint();
                    } else {
                        self.hide_bar(win);
                    }
                    return;
                }
                if mods.ctrl && vk == VK_K && self.rename_target.is_none() {
                    if self.actions_menu.is_some() {
                        self.close_actions_menu(win);
                    } else if !self.results.is_empty() {
                        self.open_actions_menu(win, self.selected_idx);
                    }
                    return;
                }
                if vk == VK_TAB && !mods.ctrl && !mods.alt {
                    if !self.results.is_empty() {
                        self.set_preview_open(win, !self.show_preview);
                        win.request_paint();
                    }
                    return;
                }
                if vk == VK_UP {
                    self.step_selection_vertical(false);
                    win.request_paint();
                    return;
                }
                if vk == VK_DOWN {
                    self.step_selection_vertical(true);
                    win.request_paint();
                    return;
                }
                if !mods.ctrl
                    && !mods.shift
                    && !mods.alt
                    && vk == VK_LEFT
                    && self.step_selection_horizontal(false)
                {
                    win.request_paint();
                    return;
                }
                if !mods.ctrl
                    && !mods.shift
                    && !mods.alt
                    && vk == VK_RIGHT
                    && self.step_selection_horizontal(true)
                {
                    win.request_paint();
                    return;
                }
                if vk == VK_PRIOR {
                    if !self.results.is_empty() {
                        self.selected_idx = self.selected_idx.saturating_sub(6);
                        self.emoji_grid_focused = self.is_in_emoji_grid(self.selected_idx);
                        self.ensure_selected_visible();
                        self.refresh_preview_cache();
                        win.request_paint();
                    }
                    return;
                }
                if vk == VK_NEXT && !self.results.is_empty() {
                    self.selected_idx = (self.selected_idx + 6).min(self.results.len() - 1);
                    self.emoji_grid_focused = self.is_in_emoji_grid(self.selected_idx);
                    self.ensure_selected_visible();
                    self.refresh_preview_cache();
                    win.request_paint();
                    return;
                }
                if vk == VK_RETURN {
                    self.activate_selected(win, mods);
                    return;
                }
                if mods.ctrl && vk == VK_C && self.input.selection_range().is_none() {
                    self.copy_selected_quick();
                    return;
                }
                if vk == VK_BACK && self.input.text.is_empty() {
                    return;
                }
                self.emoji_grid_focused = false;
                let (handled, changed) = self.input.on_key_down(vk, mods);
                if changed {
                    self.actions_menu = None;
                    if self.rename_target.is_some() {
                        if let Some(ref mut st) = self.rename_target {
                            st.error = None;
                        }
                        self.refresh_rename_result(win);
                    } else {
                        self.rebuild_results(win);
                    }
                    win.request_paint();
                } else if handled {
                    win.request_paint();
                }
            }
            PlatformEvent::Char { ch, mods } => {
                self.emoji_grid_focused = false;
                if self.input.on_char(ch, mods) {
                    self.actions_menu = None;
                    if self.rename_target.is_some() {
                        if let Some(ref mut st) = self.rename_target {
                            st.error = None;
                        }
                        self.refresh_rename_result(win);
                    } else {
                        self.rebuild_results(win);
                    }
                    win.request_paint();
                }
            }
            _ => {}
        }
    }

    fn is_caption_area(&self, _x: f32, _y: f32) -> bool {
        false
    }

    fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        if let Some(h) = self.hits.iter().rev().find(|h| h.rect.contains(x, y)) {
            return h.cursor;
        }
        let sr = self.current_shell_rect(self.visible_size.0, self.visible_size.1);
        if sr.contains(x, y) && y <= sr.y + HEADER_H {
            CursorKind::Text
        } else {
            CursorKind::Arrow
        }
    }

    fn next_wakeup_ms(&self) -> Option<u32> {
        let anims_on = self.animations_enabled();
        if anims_on {
            let h_moving = (self.body_raw_height() - self.shell_h_anim).abs() > 0.25;
            let sel_moving = self
                .sel_anim_rect
                .zip(self.sel_target_rect)
                .is_some_and(|(cur, tgt)| {
                    (cur.x - tgt.x).abs() > 0.25
                        || (cur.y - tgt.y).abs() > 0.25
                        || (cur.w - tgt.w).abs() > 0.25
                        || (cur.h - tgt.h).abs() > 0.25
                });
            if (self.target_scroll_y - self.scroll_y).abs() > 0.25
                || (self.preview_target - self.preview_anim).abs() > 0.002
                || h_moving
                || sel_moving
            {
                return Some(16);
            }
        }
        let mut best: Option<u32> = None;
        let mut consider = |ms: u32| {
            best = Some(match best {
                Some(b) => b.min(ms),
                None => ms,
            });
        };
        if let Some(ts) = self.scroll_active_at {
            let el = ts.elapsed().as_secs_f32();
            if el < 0.85 {
                consider(((0.85 - el) * 1000.0).ceil().max(16.0) as u32);
            } else if anims_on && el < 1.25 {
                consider(16);
            } else if !anims_on && el < 1.0 {
                consider(20);
            }
        }
        if anims_on && self.input.focused && self.is_visible {
            let el_ms = self.input.last_blink.elapsed().as_millis() as u32;
            let rem_ms = 530 - (el_ms % 530);
            consider(rem_ms.max(16));
        }
        if let Some(ms) = self.timer_store.next_event_wakeup_ms(now_epoch_ms(), self.is_visible) {
            consider(ms);
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_tsv_escape_and_roundtrip() {
        let raw = "hello\tworld\nline2\r\nback\\slash";
        let esc = escape_tsv(raw);
        assert!(!esc.contains('\t'));
        assert!(!esc.contains('\n'));
        assert!(!esc.contains('\r'));
        assert_eq!(unescape_tsv(&esc), raw);

        let mut items = VecDeque::new();
        items.push_back(ClipHistoryItem {
            id: 1,
            kind: ClipHistoryKind::Text("line1\nline2\tcol\\end".into()),
            title: "line1".into(),
            preview: "line1\nline2\tcol\\end".into(),
            search_low: "line1\nline2\tcol\\end".into(),
            pinned: true,
            ts_unix: 1000,
        });
        items.push_back(ClipHistoryItem {
            id: 2,
            kind: ClipHistoryKind::Files(vec![
                PathBuf::from(r"C:\Temp\a.txt"),
                PathBuf::from(r"C:\Temp\b folder\c.png"),
            ]),
            title: "2 files (a.txt, ...)".into(),
            preview: "C:\\Temp\\a.txt\nC:\\Temp\\b folder\\c.png".into(),
            search_low: "files c:\\temp\\a.txt\nc:\\temp\\b folder\\c.png".into(),
            pinned: false,
            ts_unix: 1001,
        });
        items.push_back(ClipHistoryItem {
            id: 3,
            kind: ClipHistoryKind::Image {
                path: PathBuf::from(r"C:\Temp\clip_3.bmp"),
                w: 120,
                h: 80,
            },
            title: "Clipboard Image (120×80)".into(),
            preview: r"C:\Temp\clip_3.bmp".into(),
            search_low: "image screenshot 120x80".into(),
            pinned: false,
            ts_unix: 1002,
        });

        let tsv = serialize_clipboard_tsv(&items);
        let (parsed, next_id) = parse_clipboard_tsv(&tsv, false);
        assert_eq!(next_id, 4);
        assert_eq!(parsed, items);
    }

    #[test]
    fn clipboard_pinning_and_eviction() {
        let mut items = VecDeque::new();
        for i in 1..=45u64 {
            let pinned = i <= 5;
            items.push_front(ClipHistoryItem {
                id: i,
                kind: if i == 6 {
                    ClipHistoryKind::Image {
                        path: PathBuf::from(format!(r"C:\Temp\img_{i}.bmp")),
                        w: 64,
                        h: 64,
                    }
                } else {
                    ClipHistoryKind::Text(format!("item {i}"))
                },
                title: format!("item {i}"),
                preview: format!("item {i}"),
                search_low: format!("item {i}"),
                pinned,
                ts_unix: 1000 + i,
            });
        }
        let evicted = enforce_clipboard_order_and_cap(&mut items, MAX_CLIP_HISTORY);
        assert_eq!(items.len(), MAX_CLIP_HISTORY);
        assert_eq!(evicted, vec![PathBuf::from(r"C:\Temp\img_6.bmp")]);
        for i in 0..5 {
            assert!(items[i].pinned);
        }
        for i in 5..items.len() {
            assert!(!items[i].pinned);
        }
        let ids: HashSet<u64> = items.iter().map(|x| x.id).collect();
        for pinned_id in 1..=5 {
            assert!(ids.contains(&pinned_id));
        }
        for oldest_unpinned in 6..=10 {
            assert!(!ids.contains(&oldest_unpinned));
        }
    }

    #[test]
    fn frecency_boost_calculation() {
        let now = 1_750_000_000u64;
        assert_eq!(frecency_boost_value(0, now, now), 0);
        assert_eq!(frecency_boost_value(3, now - 600, now), 12);
        assert_eq!(frecency_boost_value(4, now - 7200, now), 10);
        assert_eq!(frecency_boost_value(4, now - 3 * 86_400, now), 6);
        assert_eq!(frecency_boost_value(4, now - 14 * 86_400, now), 4);

        let mut store = FrecencyStore::in_memory();
        let key = FrecencyStore::app_key("Visual Studio Code");
        assert_eq!(store.boost(&key, now), 0);
        store.bump(&key, now - 100);
        store.bump(&key, now - 10);
        assert_eq!(store.boost(&key, now), 8);

        let serialized = store.serialize_body();
        let mut reloaded = FrecencyStore::in_memory();
        reloaded.parse_body(&serialized);
        assert_eq!(reloaded.boost(&key, now), 8);
    }

    #[test]
    fn custom_bang_matching_and_template_substitution() {
        assert_eq!(
            substitute_bang_template("https://doc.rust-lang.org/std/?search={query}", "HashMap & Vec"),
            "https://doc.rust-lang.org/std/?search=HashMap+%26+Vec"
        );
        assert_eq!(
            substitute_bang_template("https://crates.io/search?q=", "tokio"),
            "https://crates.io/search?q=tokio"
        );

        let bangs = vec![
            theme::CustomBang {
                trigger: "rs".into(),
                name: "Rust Docs".into(),
                url_template: "https://doc.rust-lang.org/std/?search={query}".into(),
            },
            theme::CustomBang {
                trigger: "!so".into(),
                name: "Stack Overflow".into(),
                url_template: "https://stackoverflow.com/search?q={query}".into(),
            },
        ];

        assert!(match_custom_bang("rs", &bangs).is_none());
        assert!(match_custom_bang("rs   ", &bangs).is_none());
        assert!(match_custom_bang("rsync foo", &bangs).is_none());

        let (bang, url, q) = match_custom_bang("RS BTreeMap<K, V>", &bangs).expect("rs bang");
        assert_eq!(bang.name, "Rust Docs");
        assert_eq!(q, "BTreeMap<K, V>");
        assert_eq!(
            url,
            "https://doc.rust-lang.org/std/?search=BTreeMap%3CK%2C+V%3E"
        );

        let (_, so_url, _) = match_custom_bang("!so async trait", &bangs).expect("!so bang");
        assert_eq!(so_url, "https://stackoverflow.com/search?q=async+trait");
    }

    #[test]
    fn apps_and_icons_binary_cache_roundtrip() {
        let dir = std::env::temp_dir().join(format!("velum_spot_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let apps_path = dir.join("spotlight_apps_v1.bin");
        let icons_path = dir.join("spotlight_icons_v1.bin");

        let apps = vec![
            InstalledApp {
                name: "Visual Studio Code".into(),
                subtitle: r"C:\Apps\Code.exe".into(),
                aumid: None,
                path: Some(PathBuf::from(r"C:\Apps\Code.exe")),
            },
            InstalledApp {
                name: "Terminal".into(),
                subtitle: "Windows Application".into(),
                aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
                path: None,
            },
        ];
        assert_eq!(stable_icon_key(&apps[0]), r"app:c:\apps\code.exe");
        assert_eq!(
            stable_icon_key(&apps[1]),
            "app:microsoft.windowsterminal_8wekyb3d8bbwe!app"
        );

        save_apps_cache(&apps_path, &apps);
        let loaded_apps = load_apps_cache(&apps_path).expect("apps cache");
        assert_eq!(loaded_apps, apps);

        let pixels: Arc<[u8]> = Arc::from(vec![0xAAu8; 4 * 4 * 4]);
        let icons = vec![
            (
                "__folder_sm__".to_string(),
                CpuIcon {
                    width: 4,
                    height: 4,
                    pixels: pixels.clone(),
                },
            ),
            (
                stable_icon_key(&apps[0]),
                CpuIcon {
                    width: 4,
                    height: 4,
                    pixels: pixels.clone(),
                },
            ),
        ];
        save_icons_cache(&icons_path, &icons);
        let loaded_icons = load_icons_cache(&icons_path);
        assert_eq!(loaded_icons.len(), 2);
        assert_eq!(loaded_icons[0].0, "__folder_sm__");
        assert_eq!(loaded_icons[0].1.width, 4);
        assert_eq!(loaded_icons[0].1.pixels.as_ref(), pixels.as_ref());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icon_lru_cache_evicts_least_recently_used_and_keeps_core() {
        let mut lru = IconLruCache::new(2);
        lru.insert("__folder_sm__".into(), 99);
        lru.insert("a".into(), 1);
        lru.insert("b".into(), 2);
        assert_eq!(lru.get_touch("a"), Some(&1));
        let evicted = lru.insert("c".into(), 3);
        assert_eq!(evicted, vec!["b".to_string()]);
        assert!(lru.contains("__folder_sm__"));
        assert!(lru.contains("a"));
        assert!(!lru.contains("b"));
        assert!(lru.contains("c"));
    }
}
