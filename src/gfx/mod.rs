use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;

use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_ALTERNATE, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_GAMMA_1_0,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_MAP_OPTIONS_READ, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
    D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX, D2D1_SVG_LENGTH, D2D1_SVG_LENGTH_UNITS_NUMBER,
    D2D1_SVG_LENGTH_UNITS_PERCENTAGE, D2D1_SVG_VIEWBOX, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device,
    ID2D1DeviceContext, ID2D1DeviceContext5, ID2D1Factory1, ID2D1Image, ID2D1LinearGradientBrush,
    ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_SINGLETHREADED,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_HIT_TEST_METRICS, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
    IDWriteFontCollection1, IDWriteFontSetBuilder1, IDWriteInMemoryFontFileLoader,
    IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice1, IDXGIFactory2, IDXGISurface,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    GetDIBits, GetObjectW, HBITMAP, HDC,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder, IWICBitmapSource,
    IWICImagingFactory, IWICMetadataQueryReader, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapInterpolationModeLinear, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream};
use windows::core::{Interface, PCWSTR, w};

use crate::platform::to_wide_null;
use crate::theme::Color;

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - dx * 2.0).max(0.0),
            h: (self.h - dy * 2.0).max(0.0),
        }
    }

    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontKey {
    Ui105Semi,
    Ui11,
    Ui115,
    Ui12,
    Ui12Medium,
    Ui125,
    Ui125Semi,
    Ui13,
    Ui14Semi,
    Mono11,
    Mono115,
    Mono12,
    Mono13,
    Icon10,
    Icon12,
    Icon14,
    Icon16,
    Icon22,
    Icon32,
    Icon44,
    Emoji16,
    Emoji36,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone)]
pub struct FontNames {
    pub ui: Vec<u16>,
    pub mono: Vec<u16>,
    pub icon: Vec<u16>,
    pub emoji: Vec<u16>,
    pub has_fluent_icons: bool,
}

const MEASURE_CACHE_LIMIT: usize = 128;

#[derive(Clone, Debug)]
pub struct DecodedGifFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub delay_ms: u32,
}

pub fn clamp_gif_delay_ms(delay_ms: u32) -> u32 {
    if delay_ms == 0 {
        100
    } else {
        delay_ms.max(20)
    }
}

pub fn estimate_svg_dimensions(svg_bytes: &[u8]) -> Option<(f32, f32)> {
    let raw = svg_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(svg_bytes);
    let max_scan = raw.len().min(8192);
    let mut end = max_scan;
    while end > 0 && std::str::from_utf8(&raw[..end]).is_err() {
        end -= 1;
    }
    let header = std::str::from_utf8(&raw[..end]).ok()?;
    let lower = header.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut svg_start = None;
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if &bytes[i..i + 4] == b"<svg" {
            let next = bytes.get(i + 4).copied();
            if matches!(next, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
                svg_start = Some(i + 4);
                break;
            }
        }
        i += 1;
    }
    let tag_start = svg_start?;
    let rest = &header[tag_start..];
    let mut in_quote: Option<u8> = None;
    let mut tag_end = None;
    for (idx, &b) in rest.as_bytes().iter().enumerate() {
        match in_quote {
            Some(q) if b == q => in_quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => in_quote = Some(b),
            None if b == b'>' => {
                tag_end = Some(idx);
                break;
            }
            None => {}
        }
    }
    let attrs = &rest[..tag_end?];
    let attrs_lower = &lower[tag_start..tag_start + tag_end?];

    let width = extract_svg_attr(attrs, attrs_lower, "width").and_then(parse_svg_length_px);
    let height = extract_svg_attr(attrs, attrs_lower, "height").and_then(parse_svg_length_px);
    let viewbox = extract_svg_attr(attrs, attrs_lower, "viewbox").and_then(parse_svg_viewbox);

    match (width, height) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => viewbox,
    }
}

pub fn fit_svg_dimensions(svg_bytes: &[u8], max_w: u32, max_h: u32) -> (u32, u32) {
    if max_w == 0 || max_h == 0 {
        return (0, 0);
    }
    match estimate_svg_dimensions(svg_bytes) {
        Some((sw, sh)) if sw > 0.0 && sh > 0.0 => {
            let scale = (max_w as f32 / sw).min(max_h as f32 / sh);
            let out_w = ((sw * scale).round() as u32).clamp(1, max_w);
            let out_h = ((sh * scale).round() as u32).clamp(1, max_h);
            (out_w, out_h)
        }
        _ => (max_w, max_h),
    }
}

fn extract_svg_attr<'a>(attrs: &'a str, attrs_lower: &str, name: &str) -> Option<&'a str> {
    let bytes = attrs_lower.as_bytes();
    let nbytes = name.as_bytes();
    let mut pos = 0;
    while pos + nbytes.len() < bytes.len() {
        let rel = attrs_lower[pos..].find(name)?;
        let idx = pos + rel;
        let prev_ok = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        let mut cursor = idx + nbytes.len();
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if prev_ok && bytes.get(cursor) == Some(&b'=') {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if let Some(&q @ (b'"' | b'\'')) = bytes.get(cursor) {
                let val_start = cursor + 1;
                if let Some(val_rel_end) = attrs[val_start..].find(q as char) {
                    return Some(&attrs[val_start..val_start + val_rel_end]);
                }
                return None;
            }
        }
        pos = idx + nbytes.len();
    }
    None
}

fn parse_svg_length_px(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let split_idx = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-'))
        .unwrap_or(s.len());
    let num: f32 = s[..split_idx].parse().ok()?;
    if !num.is_finite() || num <= 0.0 {
        return None;
    }
    let unit = s[split_idx..].trim().to_ascii_lowercase();
    let factor = match unit.as_str() {
        "" | "px" => 1.0,
        "in" => 96.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "em" | "rem" => 16.0,
        _ => return None,
    };
    Some(num * factor)
}

fn parse_svg_viewbox(raw: &str) -> Option<(f32, f32)> {
    let mut parts = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty());
    let _x: f32 = parts.next()?.parse().ok()?;
    let _y: f32 = parts.next()?.parse().ok()?;
    let w: f32 = parts.next()?.parse().ok()?;
    let h: f32 = parts.next()?.parse().ok()?;
    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        Some((w, h))
    } else {
        None
    }
}

struct MeasureCacheBucket {
    active: HashMap<String, f32>,
    prev: HashMap<String, f32>,
}

impl MeasureCacheBucket {
    fn new() -> Self {
        Self {
            active: HashMap::new(),
            prev: HashMap::new(),
        }
    }

    fn get(&self, text: &str) -> Option<f32> {
        self.active.get(text).copied().or_else(|| self.prev.get(text).copied())
    }

    fn insert(&mut self, text: &str, width: f32) {
        if self.active.len() >= MEASURE_CACHE_LIMIT {
            self.prev = std::mem::take(&mut self.active);
        }
        self.active.insert(text.to_string(), width);
    }

    fn clear(&mut self) {
        self.active.clear();
        self.prev.clear();
        self.active.shrink_to_fit();
        self.prev.shrink_to_fit();
    }
}

pub struct Renderer {
    hwnd: HWND,
    d3d_device: ID3D11Device,
    _d3d_ctx: ID3D11DeviceContext,
    swapchain: IDXGISwapChain1,
    frame_waitable: Option<HANDLE>,
    waitable_enabled: bool,
    dcomp_device: Option<IDCompositionDevice>,
    _dcomp_target: Option<IDCompositionTarget>,
    dcomp_visual: Option<IDCompositionVisual>,
    dcomp_needs_commit: bool,
    stale_swapchain: Option<IDXGISwapChain1>,
    d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_ctx: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
    brush: ID2D1SolidColorBrush,
    _stroke_round: ID2D1StrokeStyle,
    corner_spandrel: ID2D1PathGeometry,
    velum_logo_body: ID2D1PathGeometry,
    github_mark: ID2D1PathGeometry,
    youtube_play: ID2D1PathGeometry,
    fonts: RefCell<[Option<IDWriteTextFormat>; 22]>,
    font_states: RefCell<[(i32, i32, i32); 22]>,
    wide_buf: RefCell<Vec<u16>>,
    measure_buckets: RefCell<[MeasureCacheBucket; 22]>,
    fade_brushes: RefCell<HashMap<(u32, u32, u32, bool), ID2D1LinearGradientBrush>>,
    transform_stack: RefCell<Vec<windows::Foundation::Numerics::Matrix3x2>>,
    pub font_names: FontNames,
    pub device_generation: u64,
    is_hardware: bool,
    width_px: u32,
    height_px: u32,
    dpi: f32,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.d2d_ctx.SetTarget(None);
        }
        self.stale_swapchain = None;
        if let Some(h) = self.frame_waitable.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

#[inline]
fn mul_matrix3x2(
    a: windows::Foundation::Numerics::Matrix3x2,
    b: windows::Foundation::Numerics::Matrix3x2,
) -> windows::Foundation::Numerics::Matrix3x2 {
    windows::Foundation::Numerics::Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

pub struct SendableD3DDevice(pub ID3D11Device, pub ID3D11DeviceContext);

unsafe impl Send for SendableD3DDevice {}

struct SendableDWrite {
    dwrite: IDWriteFactory,
    font_names: FontNames,
}

unsafe impl Send for SendableDWrite {}
unsafe impl Sync for SendableDWrite {}

static CACHED_DWRITE: OnceLock<SendableDWrite> = OnceLock::new();

fn cached_dwrite() -> Option<(IDWriteFactory, FontNames)> {
    if let Some(cached) = CACHED_DWRITE.get() {
        return Some((cached.dwrite.clone(), cached.font_names.clone()));
    }
    let built = unsafe {
        DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
            .ok()
            .map(|dw| {
                let font_names = detect_fonts(&dw);
                SendableDWrite { dwrite: dw, font_names }
            })?
    };
    let _ = CACHED_DWRITE.set(built);
    CACHED_DWRITE
        .get()
        .map(|c| (c.dwrite.clone(), c.font_names.clone()))
}

struct SendableD2DStatics {
    d2d_factory: ID2D1Factory1,
    stroke_round: ID2D1StrokeStyle,
    corner_spandrel: ID2D1PathGeometry,
    velum_logo_body: ID2D1PathGeometry,
    github_mark: ID2D1PathGeometry,
    youtube_play: ID2D1PathGeometry,
}

unsafe impl Send for SendableD2DStatics {}
unsafe impl Sync for SendableD2DStatics {}

static CACHED_D2D_STATICS: OnceLock<SendableD2DStatics> = OnceLock::new();
static PREWARM_TARGET_SIZE: AtomicU64 = AtomicU64::new((1220u64 << 32) | 760u64);

fn set_prewarm_target_size(w_px: u32, h_px: u32) {
    let packed = ((w_px.max(1) as u64) << 32) | (h_px.max(1) as u64);
    PREWARM_TARGET_SIZE.store(packed, Ordering::Relaxed);
}

fn prewarm_target_size() -> (u32, u32) {
    let packed = PREWARM_TARGET_SIZE.load(Ordering::Relaxed);
    let w = ((packed >> 32) as u32).max(1);
    let h = ((packed & 0xFFFF_FFFF) as u32).max(1);
    (w, h)
}

fn cached_d2d_statics() -> Option<&'static SendableD2DStatics> {
    if let Some(s) = CACHED_D2D_STATICS.get() {
        return Some(s);
    }
    let built = unsafe {
        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None).ok()?;
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            ..Default::default()
        };
        let stroke_round: ID2D1StrokeStyle = d2d_factory.CreateStrokeStyle(&stroke_props, None).ok()?.into();
        let corner_spandrel = build_unit_corner_spandrel(&d2d_factory).ok()?;
        let velum_logo_body = build_velum_logo_body(&d2d_factory).ok()?;
        let github_mark = build_github_mark(&d2d_factory).ok()?;
        let youtube_play = build_unit_youtube_play(&d2d_factory).ok()?;
        SendableD2DStatics {
            d2d_factory,
            stroke_round,
            corner_spandrel,
            velum_logo_body,
            github_mark,
            youtube_play,
        }
    };
    let _ = CACHED_D2D_STATICS.set(built);
    CACHED_D2D_STATICS.get()
}

struct SendableD2DResources {
    d2d_factory: ID2D1Factory1,
    stroke_round: ID2D1StrokeStyle,
    corner_spandrel: ID2D1PathGeometry,
    velum_logo_body: ID2D1PathGeometry,
    github_mark: ID2D1PathGeometry,
    youtube_play: ID2D1PathGeometry,
    dcomp_device: Option<IDCompositionDevice>,
    bundle: Option<DeviceResourceBundle>,
    bundle_w: u32,
    bundle_h: u32,
    brush: Option<ID2D1SolidColorBrush>,
    is_hardware: bool,
}

unsafe impl Send for SendableD2DResources {}

struct GfxPrewarm {
    d3d: Option<SendableD3DDevice>,
    dwrite: Option<SendableDWrite>,
    d2d: Option<SendableD2DResources>,
}

struct GfxPrewarmHandles {
    dwrite: std::thread::JoinHandle<Option<SendableDWrite>>,
    d2d: std::thread::JoinHandle<Option<SendableD2DResources>>,
}

static GFX_PREWARM: OnceLock<Mutex<Option<GfxPrewarmHandles>>> = OnceLock::new();

pub fn prewarm_gfx() {
    prewarm_gfx_with_driver(false);
}

pub fn prewarm_next_window_gfx(prefer_hardware: bool) {
    prewarm_gfx_with_driver(prefer_hardware);
}

fn prewarm_gfx_with_driver(prefer_hardware: bool) {
    let slot = GFX_PREWARM.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock();
    if guard.is_none() {
        let (target_w, target_h) = prewarm_target_size();
        let dwrite = std::thread::spawn(|| {
            cached_dwrite().map(|(dwrite, font_names)| SendableDWrite { dwrite, font_names })
        });
        let d3d = std::thread::spawn(move || {
            if prefer_hardware {
                match create_d3d_device_for_driver(
                    D3D_DRIVER_TYPE_HARDWARE,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                ) {
                    Ok((d, c)) => Some((SendableD3DDevice(d, c), true)),
                    Err(_) => create_d3d_device_for_driver(
                        D3D_DRIVER_TYPE_WARP,
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    )
                    .ok()
                    .map(|(d, c)| (SendableD3DDevice(d, c), false)),
                }
            } else {
                create_d3d_device_for_driver(
                    D3D_DRIVER_TYPE_WARP,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                )
                .ok()
                .map(|(d, c)| (SendableD3DDevice(d, c), false))
            }
        });
        let d2d = std::thread::spawn(move || unsafe {
            let statics = cached_d2d_statics()?;
            let dcomp_device = DCompositionCreateDevice(None::<&IDXGIDevice>).ok();
            let allow_comp = dcomp_device.is_some();
            let (bundle, brush, is_hardware) = if let Some((SendableD3DDevice(dev, ctx), is_hw)) =
                d3d.join().ok().flatten()
            {
                if let Ok(b) = create_device_resources_from_d3d(
                    HWND::default(),
                    &statics.d2d_factory,
                    dev,
                    ctx,
                    target_w,
                    target_h,
                    96.0,
                    allow_comp,
                ) {
                    let br = b.7.cast::<ID2D1RenderTarget>().ok().and_then(|rt| {
                        rt.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 1.0,
                            },
                            None,
                        )
                        .ok()
                    });
                    (Some(b), br, is_hw)
                } else {
                    (None, None, false)
                }
            } else {
                (None, None, false)
            };
            Some(SendableD2DResources {
                d2d_factory: statics.d2d_factory.clone(),
                stroke_round: statics.stroke_round.clone(),
                corner_spandrel: statics.corner_spandrel.clone(),
                velum_logo_body: statics.velum_logo_body.clone(),
                github_mark: statics.github_mark.clone(),
                youtube_play: statics.youtube_play.clone(),
                dcomp_device,
                bundle,
                bundle_w: target_w,
                bundle_h: target_h,
                brush,
                is_hardware,
            })
        });
        *guard = Some(GfxPrewarmHandles { dwrite, d2d });
    }
}

fn take_prewarm_gfx() -> Option<GfxPrewarm> {
    GFX_PREWARM.get().and_then(|slot| slot.lock().take()).map(|h| {
        let d2d = h.d2d.join().ok().flatten();
        let dwrite = h.dwrite.join().ok().flatten();
        GfxPrewarm { d3d: None, dwrite, d2d }
    })
}

pub fn spawn_hardware_device_warmup(on_ready: impl FnOnce(SendableD3DDevice) + Send + 'static) {
    std::thread::spawn(move || {
        if let Ok((d, c)) = create_d3d_device_for_driver(
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        ) {
            on_ready(SendableD3DDevice(d, c));
        }
    });
}

impl Renderer {
    pub fn new(hwnd: HWND, width_px: u32, height_px: u32, dpi: f32) -> Result<Self, windows::core::Error> {
        Self::init_with_mode(hwnd, width_px, height_px, dpi, false)
    }

    pub fn new_fast(hwnd: HWND, width_px: u32, height_px: u32, dpi: f32) -> Result<Self, windows::core::Error> {
        Self::init_with_mode(hwnd, width_px, height_px, dpi, true)
    }

    pub fn is_hardware(&self) -> bool {
        self.is_hardware
    }

    fn init_with_mode(
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: f32,
        prefer_warp: bool,
    ) -> Result<Self, windows::core::Error> {
        set_prewarm_target_size(width_px, height_px);
        unsafe {
            let prewarm = if prefer_warp { take_prewarm_gfx() } else { None };
            let (d3d_pre, dw_pre, d2d_pre) = match prewarm {
                Some(p) => (p.d3d, p.dwrite, p.d2d),
                None => (None, None, None),
            };
            let (
                d2d_factory,
                pre_stroke,
                pre_spandrel,
                pre_logo,
                pre_gh,
                pre_yt,
                pre_dcomp,
                pre_bundle,
                pre_bw,
                pre_bh,
                pre_brush,
                pre_is_hw,
            ) = match d2d_pre {
                Some(p) => (
                    p.d2d_factory,
                    Some(p.stroke_round),
                    Some(p.corner_spandrel),
                    Some(p.velum_logo_body),
                    Some(p.github_mark),
                    Some(p.youtube_play),
                    p.dcomp_device,
                    p.bundle,
                    p.bundle_w,
                    p.bundle_h,
                    p.brush,
                    p.is_hardware,
                ),
                None => {
                    if let Some(statics) = cached_d2d_statics() {
                        (
                            statics.d2d_factory.clone(),
                            Some(statics.stroke_round.clone()),
                            Some(statics.corner_spandrel.clone()),
                            Some(statics.velum_logo_body.clone()),
                            Some(statics.github_mark.clone()),
                            Some(statics.youtube_play.clone()),
                            None,
                            None,
                            width_px.max(1),
                            height_px.max(1),
                            None,
                            false,
                        )
                    } else {
                        (
                            D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            width_px.max(1),
                            height_px.max(1),
                            None,
                            false,
                        )
                    }
                }
            };
            let (dwrite, font_names) = match dw_pre {
                Some(dw) => (dw.dwrite, dw.font_names),
                None => match cached_dwrite() {
                    Some(pair) => pair,
                    None => {
                        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                        let fnm = detect_fonts(&dw);
                        (dw, fnm)
                    }
                },
            };
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

            let dcomp_pair = bind_dcomp_hwnd(hwnd, pre_dcomp);
            let has_dcomp = dcomp_pair.is_some();

            let used_pre_bundle = pre_bundle.is_some();
            let mut resized_needed = false;
            let res = if let Some(bundle) = pre_bundle {
                if bundle.5 && !has_dcomp {
                    create_device_resources_from_d3d(
                        hwnd,
                        &d2d_factory,
                        bundle.0,
                        bundle.1,
                        width_px.max(1),
                        height_px.max(1),
                        dpi,
                        false,
                    )?
                } else {
                    resized_needed = pre_bw != width_px.max(1) || pre_bh != height_px.max(1);
                    bundle
                }
            } else if let Some(SendableD3DDevice(d3d_dev, d3d_ctx)) = d3d_pre {
                create_device_resources_from_d3d(
                    hwnd,
                    &d2d_factory,
                    d3d_dev,
                    d3d_ctx,
                    width_px.max(1),
                    height_px.max(1),
                    dpi,
                    has_dcomp,
                )?
            } else {
                create_device_resources(
                    hwnd,
                    &d2d_factory,
                    width_px.max(1),
                    height_px.max(1),
                    dpi,
                    prefer_warp,
                    has_dcomp,
                )?
            };
            let (
                d3d_device,
                d3d_ctx,
                swapchain,
                frame_waitable,
                waitable_enabled,
                is_composition,
                d2d_device,
                d2d_ctx,
            ) = res;
            if resized_needed {
                d2d_ctx.SetTarget(None);
                let flags = if waitable_enabled {
                    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
                } else {
                    0
                };
                if swapchain
                    .ResizeBuffers(
                        2,
                        width_px.max(1),
                        height_px.max(1),
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(flags as i32),
                    )
                    .is_ok()
                {
                    bind_swapchain_target(&swapchain, &d2d_ctx, dpi)?;
                }
            } else if (dpi - 96.0).abs() > 0.1 {
                d2d_ctx.SetDpi(dpi, dpi);
            }
            let (dcomp_device, dcomp_target, dcomp_visual) = if is_composition {
                match dcomp_pair {
                    Some((dev, tgt, vis)) => (Some(dev), Some(tgt), Some(vis)),
                    None => (None, None, None),
                }
            } else {
                (None, None, None)
            };

            let brush = match pre_brush {
                Some(b) => b,
                None => {
                    let rt: ID2D1RenderTarget = d2d_ctx.cast()?;
                    rt.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        },
                        None,
                    )?
                }
            };

            let stroke_round: ID2D1StrokeStyle = match pre_stroke {
                Some(s) => s,
                None => {
                    let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        ..Default::default()
                    };
                    d2d_factory.CreateStrokeStyle(&stroke_props, None)?.into()
                }
            };
            let corner_spandrel = match pre_spandrel {
                Some(g) => g,
                None => build_unit_corner_spandrel(&d2d_factory)?,
            };
            let velum_logo_body = match pre_logo {
                Some(g) => g,
                None => build_velum_logo_body(&d2d_factory)?,
            };
            let github_mark = match pre_gh {
                Some(g) => g,
                None => build_github_mark(&d2d_factory)?,
            };
            let youtube_play = match pre_yt {
                Some(g) => g,
                None => build_unit_youtube_play(&d2d_factory)?,
            };

            let dcomp_needs_commit = dcomp_device.is_some();
            let renderer = Self {
                hwnd,
                d3d_device,
                _d3d_ctx: d3d_ctx,
                swapchain,
                frame_waitable,
                waitable_enabled,
                dcomp_device,
                _dcomp_target: dcomp_target,
                dcomp_visual,
                dcomp_needs_commit,
                stale_swapchain: None,
                d2d_factory,
                _d2d_device: d2d_device,
                d2d_ctx,
                dwrite,
                wic,
                brush,
                _stroke_round: stroke_round,
                corner_spandrel,
                velum_logo_body,
                github_mark,
                youtube_play,
                fonts: RefCell::new(std::array::from_fn(|_| None)),
                font_states: RefCell::new([(i32::MIN, i32::MIN, i32::MIN); 22]),
                wide_buf: RefCell::new(Vec::with_capacity(128)),
                measure_buckets: RefCell::new(std::array::from_fn(|_| MeasureCacheBucket::new())),
                fade_brushes: RefCell::new(HashMap::new()),
                transform_stack: RefCell::new(Vec::with_capacity(4)),
                font_names,
                device_generation: 0,
                is_hardware: (used_pre_bundle && pre_is_hw) || (!prefer_warp && !used_pre_bundle),
                width_px: width_px.max(1),
                height_px: height_px.max(1),
                dpi,
            };
            Ok(renderer)
        }
    }

    fn get_font(&self, key: FontKey) -> Option<IDWriteTextFormat> {
        let idx = key as usize;
        if let Some(ref fmt) = self.fonts.borrow()[idx] {
            return Some(fmt.clone());
        }
        let fmt = self.create_font(key)?;
        self.fonts.borrow_mut()[idx] = Some(fmt.clone());
        Some(fmt)
    }

    fn create_font(&self, key: FontKey) -> Option<IDWriteTextFormat> {
        use FontKey::*;
        #[derive(Clone, Copy)]
        enum FamilyKind {
            Ui,
            Mono,
            Icon,
            Emoji,
        }
        let (fam, size, weight) = match key {
            Ui105Semi => (FamilyKind::Ui, 10.5, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Ui11 => (FamilyKind::Ui, 11.0, DWRITE_FONT_WEIGHT_NORMAL),
            Ui115 => (FamilyKind::Ui, 11.5, DWRITE_FONT_WEIGHT_NORMAL),
            Ui12 => (FamilyKind::Ui, 12.0, DWRITE_FONT_WEIGHT_NORMAL),
            Ui12Medium => (FamilyKind::Ui, 12.0, DWRITE_FONT_WEIGHT_MEDIUM),
            Ui125 => (FamilyKind::Ui, 12.5, DWRITE_FONT_WEIGHT_NORMAL),
            Ui125Semi => (FamilyKind::Ui, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Ui13 => (FamilyKind::Ui, 13.0, DWRITE_FONT_WEIGHT_NORMAL),
            Ui14Semi => (FamilyKind::Ui, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
            Mono11 => (FamilyKind::Mono, 11.0, DWRITE_FONT_WEIGHT_NORMAL),
            Mono115 => (FamilyKind::Mono, 11.5, DWRITE_FONT_WEIGHT_NORMAL),
            Mono12 => (FamilyKind::Mono, 12.0, DWRITE_FONT_WEIGHT_NORMAL),
            Mono13 => (FamilyKind::Mono, 13.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon10 => (FamilyKind::Icon, 10.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon12 => (FamilyKind::Icon, 12.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon14 => (FamilyKind::Icon, 14.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon16 => (FamilyKind::Icon, 16.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon22 => (FamilyKind::Icon, 22.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon32 => (FamilyKind::Icon, 32.0, DWRITE_FONT_WEIGHT_NORMAL),
            Icon44 => (FamilyKind::Icon, 44.0, DWRITE_FONT_WEIGHT_NORMAL),
            Emoji16 => (FamilyKind::Emoji, 16.0, DWRITE_FONT_WEIGHT_NORMAL),
            Emoji36 => (FamilyKind::Emoji, 36.0, DWRITE_FONT_WEIGHT_NORMAL),
        };
        unsafe {
            let family = match fam {
                FamilyKind::Ui => self.font_names.ui.as_ptr(),
                FamilyKind::Mono => self.font_names.mono.as_ptr(),
                FamilyKind::Icon => self.font_names.icon.as_ptr(),
                FamilyKind::Emoji => self.font_names.emoji.as_ptr(),
            };
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(family),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )
                .ok()?;
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if !matches!(fam, FamilyKind::Icon | FamilyKind::Emoji) {
                if let Ok(ellipsis) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = fmt.SetTrimming(&trimming, Some(&ellipsis));
                }
            }
            Some(fmt)
        }
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32, dpi: f32) {
        let w = width_px.max(1);
        let h = height_px.max(1);
        set_prewarm_target_size(w, h);
        self.dpi = dpi;
        if w == self.width_px && h == self.height_px {
            unsafe {
                self.d2d_ctx.SetDpi(dpi, dpi);
            }
            return;
        }
        self.width_px = w;
        self.height_px = h;
        unsafe {
            self.d2d_ctx.SetTarget(None);
            let flags = if self.waitable_enabled {
                DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
            } else {
                0
            };
            if self
                .swapchain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(flags as i32))
                .is_ok()
            {
                if bind_swapchain_target(&self.swapchain, &self.d2d_ctx, dpi).is_err() {
                    self.recreate();
                }
            } else {
                self.recreate();
            }
        }
    }

    pub fn wait_frame_ready(&self) {
        if let Some(h) = self.frame_waitable {
            unsafe {
                let _ = WaitForSingleObjectEx(h, 50, false);
            }
        }
    }

    pub fn has_waitable_frame(&self) -> bool {
        self.frame_waitable.is_some()
    }

    pub fn recreate(&mut self) {
        if let Ok(res) = create_device_resources(
            self.hwnd,
            &self.d2d_factory,
            self.width_px,
            self.height_px,
            self.dpi,
            false,
            self.dcomp_device.is_some(),
        ) {
            if self.apply_device_resources(res) {
                if self.dcomp_device.is_some() {
                    if let Some((dev, tgt, vis)) = create_persistent_dcomp(self.hwnd) {
                        self.dcomp_device = Some(dev);
                        self._dcomp_target = Some(tgt);
                        self.dcomp_visual = Some(vis);
                        self.dcomp_needs_commit = true;
                    }
                }
            } else {
                let _ = bind_swapchain_target(&self.swapchain, &self.d2d_ctx, self.dpi);
            }
        }
    }

    pub fn install_hardware_device(&mut self, hw: SendableD3DDevice) -> bool {
        if let Ok(res) = create_device_resources_from_d3d(
            self.hwnd,
            &self.d2d_factory,
            hw.0,
            hw.1,
            self.width_px,
            self.height_px,
            self.dpi,
            self.dcomp_device.is_some(),
        ) {
            if self.apply_device_resources(res) {
                self.is_hardware = true;
                return true;
            }
        }
        let _ = bind_swapchain_target(&self.swapchain, &self.d2d_ctx, self.dpi);
        false
    }

    fn apply_device_resources(&mut self, res: DeviceResourceBundle) -> bool {
        let (
            d3d_device,
            d3d_ctx,
            swapchain,
            frame_waitable,
            waitable_enabled,
            is_composition,
            d2d_device,
            d2d_ctx,
        ) = res;
        unsafe {
            let Ok(rt) = d2d_ctx.cast::<ID2D1RenderTarget>() else {
                if let Some(h) = frame_waitable {
                    let _ = CloseHandle(h);
                }
                return false;
            };
            let Ok(b) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            ) else {
                if let Some(h) = frame_waitable {
                    let _ = CloseHandle(h);
                }
                return false;
            };
            self.brush = b;
        }
        unsafe {
            self.d2d_ctx.SetTarget(None);
        }
        if let Some(old) = self.frame_waitable.take() {
            unsafe {
                let _ = CloseHandle(old);
            }
        }
        if !is_composition {
            self._dcomp_target = None;
            self.dcomp_visual = None;
            self.dcomp_device = None;
            self.dcomp_needs_commit = false;
            self.stale_swapchain = None;
        } else {
            self.dcomp_needs_commit = self.dcomp_device.is_some();
        }
        let prev_sc = std::mem::replace(&mut self.swapchain, swapchain);
        if is_composition && self.dcomp_device.is_some() {
            self.stale_swapchain = Some(prev_sc);
        }
        self.d3d_device = d3d_device;
        self._d3d_ctx = d3d_ctx;
        self.frame_waitable = frame_waitable;
        self.waitable_enabled = waitable_enabled;
        self._d2d_device = d2d_device;
        self.d2d_ctx = d2d_ctx;
        self.clear_text_caches();
        self.transform_stack.borrow_mut().clear();
        self.device_generation = self.device_generation.wrapping_add(1);
        true
    }

    pub fn clear_text_caches(&self) {
        for bucket in self.measure_buckets.borrow_mut().iter_mut() {
            bucket.clear();
        }
        let mut fades = self.fade_brushes.borrow_mut();
        fades.clear();
        fades.shrink_to_fit();
        let mut wide = self.wide_buf.borrow_mut();
        wide.clear();
        wide.shrink_to(128);
    }

    pub fn begin_draw(&self, clear: Color) {
        unsafe {
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.d2d_ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.d2d_ctx.Clear(Some(&to_d2d_color(clear)));
        }
    }

    pub fn set_cleartype(&self, enabled: bool) {
        unsafe {
            self.d2d_ctx.SetTextAntialiasMode(if enabled {
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            });
        }
    }

    pub fn end_draw(&mut self) {
        unsafe {
            let hr_end = self.d2d_ctx.EndDraw(None, None);
            if hr_end.is_err() {
                let reason = self.d3d_device.GetDeviceRemovedReason().err().map(|e| e.code().0).unwrap_or(0);
                crate::crash::log_runtime_fault("gfx", &format!("EndDraw failed (hr=0x{:08X}, removed=0x{:08X}); recreating device", hr_end.unwrap_err().code().0 as u32, reason as u32));
                self.recreate();
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                return;
            }
            let hr_pres = self.swapchain.Present(0, DXGI_PRESENT(0));
            if hr_pres == DXGI_ERROR_DEVICE_REMOVED || hr_pres == DXGI_ERROR_DEVICE_RESET {
                let reason = self.d3d_device.GetDeviceRemovedReason().err().map(|e| e.code().0).unwrap_or(0);
                crate::crash::log_runtime_fault("gfx", &format!("SwapChain Present device reset/removed (hr=0x{:08X}, reason=0x{:08X}); recreating device", hr_pres.0 as u32, reason as u32));
                self.recreate();
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                return;
            }
            if self.dcomp_needs_commit {
                self.dcomp_needs_commit = false;
                if let (Some(dc), Some(vis)) = (&self.dcomp_device, &self.dcomp_visual) {
                    let _ = vis.SetContent(&self.swapchain);
                    let _ = dc.Commit();
                }
                self.stale_swapchain = None;
            }
        }
    }

    #[inline]
    fn set_color(&self, color: Color) {
        unsafe {
            self.brush.SetColor(&to_d2d_color(color));
        }
    }

    pub fn fill_rect(&self, rect: Rect, color: Color) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            self.d2d_ctx.FillRectangle(&rect.to_d2d(), &self.brush);
        }
    }

    pub fn stroke_rect(&self, rect: Rect, color: Color, width: f32) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            let half = width * 0.5;
            let r = D2D_RECT_F {
                left: rect.x + half,
                top: rect.y + half,
                right: rect.x + rect.w - half,
                bottom: rect.y + rect.h - half,
            };
            self.d2d_ctx.DrawRectangle(&r, &self.brush, width, None);
        }
    }

    pub fn fill_rounded_rect(&self, rect: Rect, radius: f32, color: Color) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            let rr = D2D1_ROUNDED_RECT {
                rect: rect.to_d2d(),
                radiusX: radius,
                radiusY: radius,
            };
            self.d2d_ctx.FillRoundedRectangle(&rr, &self.brush);
        }
    }

    pub fn stroke_rounded_rect(&self, rect: Rect, radius: f32, color: Color, width: f32) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            let half = width * 0.5;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.x + half,
                    top: rect.y + half,
                    right: rect.x + rect.w - half,
                    bottom: rect.y + rect.h - half,
                },
                radiusX: radius,
                radiusY: radius,
            };
            self.d2d_ctx.DrawRoundedRectangle(&rr, &self.brush, width, None);
        }
    }

    pub fn fill_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, color: Color) {
        if rx <= 0.0 || ry <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            let el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: rx,
                radiusY: ry,
            };
            self.d2d_ctx.FillEllipse(&el, &self.brush);
        }
    }

    pub fn stroke_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, color: Color, width: f32) {
        if rx <= 0.0 || ry <= 0.0 || color.a <= 0.0 || width <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            let el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: rx,
                radiusY: ry,
            };
            self.d2d_ctx.DrawEllipse(&el, &self.brush, width, None);
        }
    }

    pub fn fill_polygon(&self, pts: &[(f32, f32)], color: Color) {
        if pts.len() < 3 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            sink.BeginFigure(D2D_POINT_2F { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
            for &(px, py) in &pts[1..] {
                sink.AddLine(D2D_POINT_2F { x: px, y: py });
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.d2d_ctx.FillGeometry(&geom, &self.brush, None);
            }
        }
    }

    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: Color, width: f32) {
        if color.a <= 0.0 || width <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            self.d2d_ctx.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &self.brush,
                width,
                None,
            );
        }
    }

    pub fn draw_round_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: Color, width: f32) {
        if color.a <= 0.0 || width <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            self.d2d_ctx.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &self.brush,
                width,
                &self._stroke_round,
            );
        }
    }

    pub fn fill_vertical_fade(&self, rect: Rect, color: Color, opaque_at_top: bool) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a <= 0.0 {
            return;
        }
        let key = (
            color.r.to_bits(),
            color.g.to_bits(),
            color.b.to_bits(),
            opaque_at_top,
        );
        let base_col = color.with_alpha(1.0);
        unsafe {
            let mut cache = self.fade_brushes.borrow_mut();
            let brush = if let Some(b) = cache.get(&key) {
                b.SetStartPoint(D2D_POINT_2F { x: rect.x, y: rect.y });
                b.SetEndPoint(D2D_POINT_2F { x: rect.x, y: rect.y + rect.h });
                b.SetOpacity(color.a.clamp(0.0, 1.0));
                b.clone()
            } else {
                let stops = if opaque_at_top {
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: to_d2d_color(base_col) },
                        D2D1_GRADIENT_STOP { position: 1.0, color: to_d2d_color(color.with_alpha(0.0)) },
                    ]
                } else {
                    [
                        D2D1_GRADIENT_STOP { position: 0.0, color: to_d2d_color(color.with_alpha(0.0)) },
                        D2D1_GRADIENT_STOP { position: 1.0, color: to_d2d_color(base_col) },
                    ]
                };
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { x: rect.x, y: rect.y },
                    endPoint: D2D_POINT_2F { x: rect.x, y: rect.y + rect.h },
                };
                let Ok(coll) = ID2D1RenderTarget::CreateGradientStopCollection(
                    &self.d2d_ctx,
                    &stops,
                    D2D1_GAMMA_1_0,
                    D2D1_EXTEND_MODE_CLAMP,
                ) else {
                    return;
                };
                let Ok(b) = self.d2d_ctx.CreateLinearGradientBrush(&props, None, &coll) else {
                    return;
                };
                b.SetOpacity(color.a.clamp(0.0, 1.0));
                if cache.len() >= 64 {
                    cache.clear();
                }
                cache.insert(key, b.clone());
                b
            };
            drop(cache);
            self.d2d_ctx.FillRectangle(&rect.to_d2d(), &brush);
        }
    }

    pub fn stroke_polyline(&self, pts: &[(f32, f32)], color: Color, width: f32) {
        if pts.len() < 2 || color.a <= 0.0 || width <= 0.0 {
            return;
        }
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };
            sink.BeginFigure(D2D_POINT_2F { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_HOLLOW);
            for &(px, py) in &pts[1..] {
                sink.AddLine(D2D_POINT_2F { x: px, y: py });
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.d2d_ctx.DrawGeometry(&geom, &self.brush, width, &self._stroke_round);
            }
        }
    }

    pub fn draw_active_tab_shape(&self, rect: Rect, radius: f32, is_first: bool, color: Color) {
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                self.fill_rounded_rect(rect, radius, color);
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };

            let x0 = rect.x;
            let y0 = rect.y;
            let x1 = rect.x + rect.w;
            let y1 = rect.y + rect.h;
            let r = radius.min(rect.w * 0.35).min(rect.h * 0.45);
            let k = r * 0.55228;

            if is_first {
                sink.BeginFigure(D2D_POINT_2F { x: x0, y: y1 }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(D2D_POINT_2F { x: x0, y: y0 });
                sink.AddLine(D2D_POINT_2F { x: x1 - r, y: y0 });
            } else {
                sink.BeginFigure(D2D_POINT_2F { x: x0 - r, y: y1 }, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: D2D_POINT_2F { x: x0 - r + k, y: y1 },
                    point2: D2D_POINT_2F { x: x0, y: y1 - r + k },
                    point3: D2D_POINT_2F { x: x0, y: y1 - r },
                });
                sink.AddLine(D2D_POINT_2F { x: x0, y: y0 + r });
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: D2D_POINT_2F { x: x0, y: y0 + r - k },
                    point2: D2D_POINT_2F { x: x0 + r - k, y: y0 },
                    point3: D2D_POINT_2F { x: x0 + r, y: y0 },
                });
                sink.AddLine(D2D_POINT_2F { x: x1 - r, y: y0 });
            }

            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F { x: x1 - r + k, y: y0 },
                point2: D2D_POINT_2F { x: x1, y: y0 + r - k },
                point3: D2D_POINT_2F { x: x1, y: y0 + r },
            });
            sink.AddLine(D2D_POINT_2F { x: x1, y: y1 - r });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F { x: x1, y: y1 - r + k },
                point2: D2D_POINT_2F { x: x1 + r - k, y: y1 },
                point3: D2D_POINT_2F { x: x1 + r, y: y1 },
            });

            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.d2d_ctx.FillGeometry(&geom, &self.brush, None);
            }
        }
    }

    pub fn draw_active_tab_border(
        &self,
        bar: Rect,
        rect: Rect,
        radius: f32,
        is_first: bool,
        color: Color,
        width: f32,
    ) {
        if color.a <= 0.0 || width <= 0.0 {
            return;
        }
        unsafe {
            let Ok(geom) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geom.Open() else {
                return;
            };

            let by = bar.y + bar.h - 0.5;
            let ty = rect.y + 0.5;
            let lx = rect.x + 0.5;
            let rx = rect.x + rect.w - 0.5;
            let r = radius.min(rect.w * 0.35).min((by - ty) * 0.45);
            let k = r * 0.55228;
            let bar_r = bar.x + bar.w;

            if is_first {
                sink.BeginFigure(D2D_POINT_2F { x: bar.x, y: ty }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddLine(D2D_POINT_2F { x: rx - r, y: ty });
            } else {
                sink.BeginFigure(D2D_POINT_2F { x: bar.x, y: by }, D2D1_FIGURE_BEGIN_HOLLOW);
                if lx - r > bar.x {
                    sink.AddLine(D2D_POINT_2F { x: lx - r, y: by });
                }
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: D2D_POINT_2F { x: lx - r + k, y: by },
                    point2: D2D_POINT_2F { x: lx, y: by - r + k },
                    point3: D2D_POINT_2F { x: lx, y: by - r },
                });
                sink.AddLine(D2D_POINT_2F { x: lx, y: ty + r });
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: D2D_POINT_2F { x: lx, y: ty + r - k },
                    point2: D2D_POINT_2F { x: lx + r - k, y: ty },
                    point3: D2D_POINT_2F { x: lx + r, y: ty },
                });
                sink.AddLine(D2D_POINT_2F { x: rx - r, y: ty });
            }

            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F { x: rx - r + k, y: ty },
                point2: D2D_POINT_2F { x: rx, y: ty + r - k },
                point3: D2D_POINT_2F { x: rx, y: ty + r },
            });
            sink.AddLine(D2D_POINT_2F { x: rx, y: by - r });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F { x: rx, y: by - r + k },
                point2: D2D_POINT_2F { x: rx + r - k, y: by },
                point3: D2D_POINT_2F { x: rx + r, y: by },
            });
            if bar_r > rx + r {
                sink.AddLine(D2D_POINT_2F { x: bar_r, y: by });
            }

            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(color);
                self.d2d_ctx.DrawGeometry(&geom, &self.brush, width, None);
            }
        }
    }

    pub fn draw_velum_logo(&self, rect: Rect, color: Color) {
        let s = (rect.w.min(rect.h)) / 24.0;
        let ox = rect.x + (rect.w - 24.0 * s) * 0.5;
        let oy = rect.y + (rect.h - 24.0 * s) * 0.5;
        let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);

        self.fill_rounded_rect(r(6.0, 3.0, 12.0, 3.0), 1.5 * s, color.with_alpha(color.a * 0.28));
        self.fill_rounded_rect(r(4.0, 7.0, 16.0, 3.0), 1.5 * s, color.with_alpha(color.a * 0.58));

        unsafe {
            let mut prev = Default::default();
            self.d2d_ctx.GetTransform(&mut prev);
            let local = windows::Foundation::Numerics::Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: ox,
                M32: oy,
            };
            self.d2d_ctx.SetTransform(&mul_matrix3x2(local, prev));
            self.set_color(color);
            self.d2d_ctx.FillGeometry(&self.velum_logo_body, &self.brush, None);
            self.d2d_ctx.SetTransform(&prev);
        }
    }

    pub fn draw_github_icon(&self, rect: Rect, color: Color) {
        if color.a <= 0.0 || rect.w <= 1.0 || rect.h <= 1.0 {
            return;
        }
        let side = rect.w.min(rect.h) * 0.68;
        let s = side / 24.0;
        let ox = rect.x + (rect.w - 24.0 * s) * 0.5;
        let oy = rect.y + (rect.h - 24.0 * s) * 0.5;
        unsafe {
            let mut prev = Default::default();
            self.d2d_ctx.GetTransform(&mut prev);
            let local = windows::Foundation::Numerics::Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: ox,
                M32: oy,
            };
            self.d2d_ctx.SetTransform(&mul_matrix3x2(local, prev));
            self.set_color(color);
            self.d2d_ctx.FillGeometry(&self.github_mark, &self.brush, None);
            self.d2d_ctx.SetTransform(&prev);
        }
    }

    pub fn draw_youtube_icon(&self, rect: Rect, color: Color) {
        if color.a <= 0.0 || rect.w <= 1.0 || rect.h <= 1.0 {
            return;
        }
        let w = (rect.w * 0.72).max(12.0);
        let h = w * 0.72;
        let x = rect.x + (rect.w - w) * 0.5;
        let y = rect.y + (rect.h - h) * 0.5;
        self.stroke_rounded_rect(Rect::new(x, y, w, h), 3.4, color, 1.35);
        let cx = x + w * 0.52;
        let cy = y + h * 0.5;
        let ps = h * 0.24;
        unsafe {
            let mut prev = windows::Foundation::Numerics::Matrix3x2::default();
            self.d2d_ctx.GetTransform(&mut prev);
            let m = windows::Foundation::Numerics::Matrix3x2 {
                M11: ps,
                M12: 0.0,
                M21: 0.0,
                M22: ps,
                M31: cx,
                M32: cy,
            };
            self.d2d_ctx.SetTransform(&mul_matrix3x2(m, prev));
            self.set_color(color);
            self.d2d_ctx.FillGeometry(&self.youtube_play, &self.brush, None);
            self.d2d_ctx.SetTransform(&prev);
        }
    }

    pub fn draw_currency_exchange_icon(&self, rect: Rect, color: Color) {
        if color.a <= 0.0 || rect.w <= 1.0 || rect.h <= 1.0 {
            return;
        }
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let hw = (rect.w.min(rect.h) * 0.30).max(5.5);
        let dy = 6.8_f32;
        let st = 1.35;
        self.draw_line(cx - hw, cy - dy, cx + hw, cy - dy, color, st);
        self.draw_line(cx + hw - 2.6, cy - dy - 2.2, cx + hw, cy - dy, color, st);
        self.draw_line(cx + hw - 2.6, cy - dy + 2.2, cx + hw, cy - dy, color, st);
        self.draw_line(cx - hw, cy + dy, cx + hw, cy + dy, color, st);
        self.draw_line(cx - hw + 2.6, cy + dy - 2.2, cx - hw, cy + dy, color, st);
        self.draw_line(cx - hw + 2.6, cy + dy + 2.2, cx - hw, cy + dy, color, st);
        self.draw_text("$", Rect::new(rect.x, cy - 6.0, rect.w, 12.0), FontKey::Ui105Semi, color, TextAlign::Center);
    }

    pub fn push_clip(&self, rect: Rect) {
        unsafe {
            self.d2d_ctx
                .PushAxisAlignedClip(&rect.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.d2d_ctx.PopAxisAlignedClip();
        }
    }

    pub fn push_opacity_scale(&self, cx: f32, cy: f32, scale: f32, opacity: f32) -> (bool, bool) {
        let has_scale = (scale - 1.0).abs() > 0.0001;
        let has_layer = opacity < 0.9999;
        if !has_scale && !has_layer {
            return (false, false);
        }
        unsafe {
            if has_scale {
                let mut prev = Default::default();
                self.d2d_ctx.GetTransform(&mut prev);
                self.transform_stack.borrow_mut().push(prev);
                let mut mat = windows::Foundation::Numerics::Matrix3x2::identity();
                mat.M11 = scale;
                mat.M22 = scale;
                mat.M31 = cx * (1.0 - scale);
                mat.M32 = cy * (1.0 - scale);
                self.d2d_ctx.SetTransform(&mul_matrix3x2(mat, prev));
            }
            if has_layer {
                let scale_factor = (self.dpi / 96.0).max(1.0);
                let vw = (self.width_px as f32 / scale_factor).max(1.0);
                let vh = (self.height_px as f32 / scale_factor).max(1.0);
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: vw,
                        bottom: vh,
                    },
                    geometricMask: std::mem::ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: windows::Foundation::Numerics::Matrix3x2::identity(),
                    opacity: opacity.clamp(0.0, 1.0),
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                self.d2d_ctx.PushLayer(&params, None);
            }
        }
        (has_scale, has_layer)
    }

    pub fn pop_opacity_scale(&self, state: (bool, bool)) {
        let (has_scale, has_layer) = state;
        unsafe {
            if has_layer {
                self.d2d_ctx.PopLayer();
            }
            if has_scale {
                let prev = self
                    .transform_stack
                    .borrow_mut()
                    .pop()
                    .unwrap_or_else(windows::Foundation::Numerics::Matrix3x2::identity);
                self.d2d_ctx.SetTransform(&prev);
            }
        }
    }

    pub fn fill_corner_spandrel(&self, corner_x: f32, corner_y: f32, sx: f32, sy: f32, color: Color) {
        if sx.abs() <= 0.1 || sy.abs() <= 0.1 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let mut prev = Default::default();
            self.d2d_ctx.GetTransform(&mut prev);
            let mat = windows::Foundation::Numerics::Matrix3x2 {
                M11: sx,
                M12: 0.0,
                M21: 0.0,
                M22: sy,
                M31: corner_x,
                M32: corner_y,
            };
            self.set_color(color);
            self.d2d_ctx.SetTransform(&mul_matrix3x2(mat, prev));
            self.d2d_ctx.FillGeometry(&self.corner_spandrel, &self.brush, None);
            self.d2d_ctx.SetTransform(&prev);
        }
    }

    pub fn mask_rounded_corners(&self, rect: Rect, radius: f32, color: Color) {
        self.mask_split_rounded_corners(rect, radius, color, color);
    }

    pub fn mask_split_rounded_corners(&self, rect: Rect, radius: f32, top_color: Color, bottom_color: Color) {
        let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
        if r <= 0.25 {
            return;
        }
        let x0 = rect.x;
        let x1 = rect.x + rect.w;
        let y0 = rect.y;
        let y1 = rect.y + rect.h;
        self.fill_corner_spandrel(x0, y0, r, r, top_color);
        self.fill_corner_spandrel(x1, y0, -r, r, top_color);
        self.fill_corner_spandrel(x0, y1, r, -r, bottom_color);
        self.fill_corner_spandrel(x1, y1, -r, -r, bottom_color);
    }

    fn draw_text_impl(
        &self,
        text: &str,
        rect: Rect,
        font: FontKey,
        color: Color,
        align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
        para: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
        wrap: windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING,
        opts: windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS,
    ) {
        if text.is_empty() || rect.w <= 1.0 || rect.h <= 1.0 || color.a <= 0.0 {
            return;
        }
        let Some(fmt) = self.get_font(font) else {
            return;
        };
        unsafe {
            let draw_str = if !self.font_names.has_fluent_icons
                && matches!(
                    font,
                    FontKey::Icon10
                        | FontKey::Icon12
                        | FontKey::Icon14
                        | FontKey::Icon16
                        | FontKey::Icon22
                        | FontKey::Icon32
                        | FontKey::Icon44
                ) {
                match text {
                    "\u{F0E2}" => "\u{E80A}",
                    "\u{F012}" => "\u{E7B8}",
                    "\u{EA5B}" => "\u{E89F}",
                    "\u{EA5C}" => "\u{E8A0}",
                    "\u{EDA2}" => "\u{E7F4}",
                    "\u{EB9F}" => "\u{E8B9}",
                    "\u{EA37}" => "\u{E8FD}",
                    _ => text,
                }
            } else {
                text
            };
            self.apply_font_state(font, &fmt, align, para, wrap);
            let mut wide = self.wide_buf.borrow_mut();
            wide.clear();
            wide.extend(draw_str.encode_utf16());
            self.set_color(color);
            self.d2d_ctx.DrawText(
                &wide,
                &fmt,
                &rect.to_d2d(),
                &self.brush,
                opts,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn draw_text_layout(&self, layout: &IDWriteTextLayout, x: f32, y: f32, color: Color) {
        if color.a <= 0.0 {
            return;
        }
        unsafe {
            self.set_color(color);
            self.d2d_ctx.DrawTextLayout(
                D2D_POINT_2F { x, y },
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    pub fn draw_text(&self, text: &str, rect: Rect, font: FontKey, color: Color, align: TextAlign) {
        let d_align = match align {
            TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        self.draw_text_impl(
            text,
            rect,
            font,
            color,
            d_align,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_WORD_WRAPPING_NO_WRAP,
            D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );
    }

    pub fn draw_text_wrapped(&self, text: &str, rect: Rect, font: FontKey, color: Color) {
        self.draw_text_impl(
            text,
            rect,
            font,
            color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            DWRITE_WORD_WRAPPING_WRAP,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }

    unsafe fn apply_font_state(
        &self,
        font: FontKey,
        fmt: &IDWriteTextFormat,
        align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
        para: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
        wrap: windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING,
    ) {
        let mut states = self.font_states.borrow_mut();
        let idx = font as usize;
        let entry = &mut states[idx];
        unsafe {
            if entry.0 != align.0 {
                let _ = fmt.SetTextAlignment(align);
                entry.0 = align.0;
            }
            if entry.1 != para.0 {
                let _ = fmt.SetParagraphAlignment(para);
                entry.1 = para.0;
            }
            if entry.2 != wrap.0 {
                let _ = fmt.SetWordWrapping(wrap);
                entry.2 = wrap.0;
            }
        }
    }

    pub fn measure_text(&self, text: &str, font: FontKey) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let bucket_idx = font as usize;
        let cacheable = text.len() <= 160 && bucket_idx < 22;
        if cacheable {
            let buckets = self.measure_buckets.borrow();
            if let Some(w) = buckets[bucket_idx].get(text) {
                return w;
            }
        }
        let Some(fmt) = self.get_font(font) else {
            return 0.0;
        };
        let mut result = text.len() as f32 * 7.0;
        unsafe {
            self.apply_font_state(
                font,
                &fmt,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );
            let mut wide = self.wide_buf.borrow_mut();
            wide.clear();
            wide.extend(text.encode_utf16());
            if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &fmt, 4096.0, 64.0) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    result = metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        if cacheable {
            let mut buckets = self.measure_buckets.borrow_mut();
            buckets[bucket_idx].insert(text, result);
        }
        result
    }

    pub fn create_single_line_layout(&self, text: &str, font: FontKey) -> Option<IDWriteTextLayout> {
        let fmt = self.get_font(font)?;
        unsafe {
            self.apply_font_state(
                font,
                &fmt,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );
            let mut wide = self.wide_buf.borrow_mut();
            wide.clear();
            wide.extend(text.encode_utf16());
            self.dwrite.CreateTextLayout(&wide, &fmt, 8192.0, 64.0).ok()
        }
    }

    pub fn layout_size(layout: &IDWriteTextLayout) -> (f32, f32) {
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                return (m.widthIncludingTrailingWhitespace, m.height);
            }
        }
        (0.0, 0.0)
    }

    pub fn caret_x_in_layout(layout: &IDWriteTextLayout, utf16_pos: u32) -> f32 {
        unsafe {
            let mut x = 0.0;
            let mut y = 0.0;
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            if layout
                .HitTestTextPosition(utf16_pos, false, &mut x, &mut y, &mut m)
                .is_ok()
            {
                return x;
            }
        }
        0.0
    }

    pub fn hit_test_layout_x(layout: &IDWriteTextLayout, x: f32) -> u32 {
        unsafe {
            let mut trailing = false.into();
            let mut inside = false.into();
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            if layout
                .HitTestPoint(x.max(0.0), 8.0, &mut trailing, &mut inside, &mut m)
                .is_ok()
            {
                return if trailing.as_bool() {
                    m.textPosition + m.length
                } else {
                    m.textPosition
                };
            }
        }
        0
    }

    pub fn create_wrapped_layout(&self, text: &str, font: FontKey, max_w: f32, max_h: f32) -> Option<IDWriteTextLayout> {
        let fmt = self.get_font(font)?;
        unsafe {
            self.apply_font_state(
                font,
                &fmt,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                DWRITE_WORD_WRAPPING_WRAP,
            );
            let mut wide = self.wide_buf.borrow_mut();
            wide.clear();
            wide.extend(text.encode_utf16());
            self.dwrite
                .CreateTextLayout(&wide, &fmt, max_w.max(20.0), max_h.max(20.0))
                .ok()
        }
    }

    pub fn caret_pos_in_layout(layout: &IDWriteTextLayout, utf16_pos: u32) -> (f32, f32, f32) {
        unsafe {
            let mut x = 0.0;
            let mut y = 0.0;
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            if layout
                .HitTestTextPosition(utf16_pos, false, &mut x, &mut y, &mut m)
                .is_ok()
            {
                return (x, m.top, m.height.max(14.0));
            }
        }
        (0.0, 0.0, 14.0)
    }

    pub fn hit_test_layout_pt(layout: &IDWriteTextLayout, x: f32, y: f32) -> u32 {
        unsafe {
            let mut trailing = false.into();
            let mut inside = false.into();
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            if layout
                .HitTestPoint(x.max(0.0), y.max(0.0), &mut trailing, &mut inside, &mut m)
                .is_ok()
            {
                return if trailing.as_bool() {
                    m.textPosition + m.length
                } else {
                    m.textPosition
                };
            }
        }
        0
    }

    pub fn draw_bitmap(&self, bmp: &ID2D1Bitmap1, dst: Rect, opacity: f32) {
        let draw_dst = if dst.w <= 256.0 && dst.h <= 256.0 {
            let scale = (self.dpi / 96.0).max(1.0);
            let x0 = (dst.x * scale).round() / scale;
            let y0 = (dst.y * scale).round() / scale;
            let x1 = ((dst.x + dst.w) * scale).round() / scale;
            let y1 = ((dst.y + dst.h) * scale).round() / scale;
            Rect::new(x0, y0, (x1 - x0).max(1.0 / scale), (y1 - y0).max(1.0 / scale))
        } else {
            dst
        };
        unsafe {
            let mode = if draw_dst.w <= 96.0 && draw_dst.h <= 96.0 {
                windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR
            } else {
                windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR
            };
            self.d2d_ctx.DrawBitmap(
                bmp,
                Some(&draw_dst.to_d2d()),
                opacity,
                mode,
                None,
                None,
            );
        }
    }

    pub fn load_bitmap_from_path(&self, path: &Path, max_dim: u32) -> Option<ID2D1Bitmap1> {
        unsafe {
            let wide = to_wide_null(&path.to_string_lossy());
            let decoder = self
                .wic
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .ok()?;
            self.decode_wic_to_d2d(&decoder, max_dim)
        }
    }

    pub fn load_bitmap_from_bytes(&self, bytes: &[u8], max_dim: u32) -> Option<ID2D1Bitmap1> {
        if bytes.is_empty() {
            return None;
        }
        unsafe {
            let wic_stream = self.wic.CreateStream().ok()?;
            wic_stream.InitializeFromMemory(bytes).ok()?;
            let istream: IStream = wic_stream.cast().ok()?;
            let decoder = self
                .wic
                .CreateDecoderFromStream(&istream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .ok()?;
            self.decode_wic_to_d2d(&decoder, max_dim)
        }
    }

    pub fn load_circle_bitmap_from_bytes(&self, bytes: &[u8], size_px: u32) -> Option<ID2D1Bitmap1> {
        if bytes.is_empty() || size_px == 0 {
            return None;
        }
        unsafe {
            let wic_stream = self.wic.CreateStream().ok()?;
            wic_stream.InitializeFromMemory(bytes).ok()?;
            let istream: IStream = wic_stream.cast().ok()?;
            let decoder = self
                .wic
                .CreateDecoderFromStream(&istream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let scaler = self.wic.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(
                    &frame,
                    size_px,
                    size_px,
                    windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant,
                )
                .ok()?;
            let converter = self.wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &scaler,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            let stride = size_px * 4;
            let mut pixels = vec![0u8; (stride * size_px) as usize];
            converter.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;

            let center = (size_px as f32 - 1.0) * 0.5;
            let radius = size_px as f32 * 0.5 - 0.5;
            let r_inner = (radius - 0.5).max(0.0);
            let r_outer = radius + 0.5;
            let r_inner_sq = r_inner * r_inner;
            let r_outer_sq = r_outer * r_outer;
            for py in 0..size_px {
                let dy = py as f32 - center;
                let dy_sq = dy * dy;
                for px in 0..size_px {
                    let dx = px as f32 - center;
                    let dist_sq = dx * dx + dy_sq;
                    if dist_sq <= r_inner_sq {
                        continue;
                    }
                    let off = ((py * size_px + px) * 4) as usize;
                    if dist_sq >= r_outer_sq {
                        pixels[off] = 0;
                        pixels[off + 1] = 0;
                        pixels[off + 2] = 0;
                        pixels[off + 3] = 0;
                    } else {
                        let cov = (r_outer - dist_sq.sqrt()).clamp(0.0, 1.0);
                        pixels[off] = ((pixels[off] as f32) * cov).round() as u8;
                        pixels[off + 1] = ((pixels[off + 1] as f32) * cov).round() as u8;
                        pixels[off + 2] = ((pixels[off + 2] as f32) * cov).round() as u8;
                        pixels[off + 3] = ((pixels[off + 3] as f32) * cov).round() as u8;
                    }
                }
            }

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            self.d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: size_px,
                        height: size_px,
                    },
                    Some(pixels.as_ptr() as *const _),
                    stride,
                    &props,
                )
                .ok()
        }
    }

    pub fn create_bitmap_from_bgra(&self, width: u32, height: u32, bgra: &[u8]) -> Option<ID2D1Bitmap1> {
        let need = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || bgra.len() < need {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe {
            self.d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(bgra.as_ptr() as *const _),
                    width * 4,
                    &props,
                )
                .ok()
        }
    }

    unsafe fn decode_wic_to_d2d(&self, decoder: &IWICBitmapDecoder, max_dim: u32) -> Option<ID2D1Bitmap1> {
        unsafe {
            let frame = decoder.GetFrame(0).ok()?;
            let mut src_w = 0u32;
            let mut src_h = 0u32;
            frame.GetSize(&mut src_w, &mut src_h).ok()?;
            if src_w == 0 || src_h == 0 {
                return None;
            }

            let source: IWICBitmapSource = if src_w > max_dim || src_h > max_dim {
                let scale = (max_dim as f32 / src_w as f32).min(max_dim as f32 / src_h as f32);
                let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
                let dst_h = ((src_h as f32 * scale).round() as u32).max(1);
                let scaler = self.wic.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(
                        &frame,
                        dst_w,
                        dst_h,
                        windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant,
                    )
                    .ok()?;
                scaler.cast().ok()?
            } else {
                frame.cast().ok()?
            };

            let converter = self.wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;

            self.d2d_ctx.CreateBitmapFromWicBitmap(&converter, None).ok()
        }
    }

    pub fn decode_image_bgra_from_path(path: &Path, max_dim: u32) -> Option<(u32, u32, Vec<u8>)> {
        with_thread_wic(|wic| unsafe {
            let wide = to_wide_null(&path.to_string_lossy());
            let decoder = wic
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .ok()?;
            decode_wic_decoder_to_bgra(wic, &decoder, max_dim)
        })
    }

    pub fn decode_bytes_to_bgra(bytes: &[u8], max_dim: u32) -> Option<(u32, u32, Vec<u8>)> {
        if bytes.is_empty() {
            return None;
        }
        with_thread_wic(|wic| unsafe {
            let stream: IStream = SHCreateMemStream(Some(bytes))?;
            let decoder = wic
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
                .ok()?;
            decode_wic_decoder_to_bgra(wic, &decoder, max_dim)
        })
    }

    pub fn decode_animated_gif_from_path(
        path: &Path,
        max_dim: u32,
        max_frames: usize,
    ) -> Option<(Vec<DecodedGifFrame>, u32, u32)> {
        decode_animated_gif_from_path(path, max_dim, max_frames)
    }

    pub fn render_svg_to_bitmap(
        &self,
        svg_bytes: &[u8],
        target_w: u32,
        target_h: u32,
    ) -> Option<ID2D1Bitmap1> {
        if svg_bytes.is_empty() || target_w == 0 || target_h == 0 {
            return None;
        }
        if svg_bytes.len() > u32::MAX as usize {
            return None;
        }
        unsafe {
            let ctx5: ID2D1DeviceContext5 = self.d2d_ctx.cast().ok()?;
            let stream = SHCreateMemStream(Some(svg_bytes))?;
            let viewport = D2D_SIZE_F {
                width: target_w as f32,
                height: target_h as f32,
            };
            let svg_doc = ctx5.CreateSvgDocument(&stream, viewport).ok()?;
            if let Ok(root) = svg_doc.GetRoot() {
                let mut has_vb = root.IsAttributeSpecified(w!("viewBox"), None).as_bool();
                if has_vb {
                    let mut vb = D2D1_SVG_VIEWBOX::default();
                    if root
                        .GetAttributeValue2(
                            w!("viewBox"),
                            D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX,
                            &mut vb as *mut _ as *mut _,
                            std::mem::size_of::<D2D1_SVG_VIEWBOX>() as u32,
                        )
                        .is_err()
                        || vb.width <= 0.0
                        || vb.height <= 0.0
                    {
                        has_vb = false;
                    }
                }
                if !has_vb {
                    let mut w_len = D2D1_SVG_LENGTH::default();
                    let mut h_len = D2D1_SVG_LENGTH::default();
                    let got_w = root.IsAttributeSpecified(w!("width"), None).as_bool()
                        && root
                            .GetAttributeValue2(
                                w!("width"),
                                D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                                &mut w_len as *mut _ as *mut _,
                                std::mem::size_of::<D2D1_SVG_LENGTH>() as u32,
                            )
                            .is_ok()
                        && w_len.units == D2D1_SVG_LENGTH_UNITS_NUMBER
                        && w_len.value > 0.0;
                    let got_h = root.IsAttributeSpecified(w!("height"), None).as_bool()
                        && root
                            .GetAttributeValue2(
                                w!("height"),
                                D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                                &mut h_len as *mut _ as *mut _,
                                std::mem::size_of::<D2D1_SVG_LENGTH>() as u32,
                            )
                            .is_ok()
                        && h_len.units == D2D1_SVG_LENGTH_UNITS_NUMBER
                        && h_len.value > 0.0;
                    let fallback = if got_w && got_h {
                        Some((w_len.value, h_len.value))
                    } else {
                        estimate_svg_dimensions(svg_bytes)
                    };
                    if let Some((vw, vh)) = fallback {
                        let vb = D2D1_SVG_VIEWBOX {
                            x: 0.0,
                            y: 0.0,
                            width: vw,
                            height: vh,
                        };
                        let _ = root.SetAttributeValue2(
                            w!("viewBox"),
                            D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX,
                            &vb as *const _ as *const _,
                            std::mem::size_of::<D2D1_SVG_VIEWBOX>() as u32,
                        );
                    }
                }
                let full_pct = D2D1_SVG_LENGTH {
                    value: 100.0,
                    units: D2D1_SVG_LENGTH_UNITS_PERCENTAGE,
                };
                let _ = root.SetAttributeValue2(
                    w!("width"),
                    D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                    &full_pct as *const _ as *const _,
                    std::mem::size_of::<D2D1_SVG_LENGTH>() as u32,
                );
                let _ = root.SetAttributeValue2(
                    w!("height"),
                    D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                    &full_pct as *const _ as *const _,
                    std::mem::size_of::<D2D1_SVG_LENGTH>() as u32,
                );
            }

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target_bmp = self
                .d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: target_w,
                        height: target_h,
                    },
                    None,
                    0,
                    &props,
                )
                .ok()?;

            let prev_target: Option<ID2D1Image> = self.d2d_ctx.GetTarget().ok();
            let mut prev_dpi_x = self.dpi;
            let mut prev_dpi_y = self.dpi;
            self.d2d_ctx.GetDpi(&mut prev_dpi_x, &mut prev_dpi_y);
            let mut prev_transform = windows::Foundation::Numerics::Matrix3x2::default();
            self.d2d_ctx.GetTransform(&mut prev_transform);

            self.d2d_ctx.SetTarget(&target_bmp);
            self.d2d_ctx.SetDpi(96.0, 96.0);
            self.d2d_ctx
                .SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx
                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            ctx5.DrawSvgDocument(&svg_doc);
            let end_res = self.d2d_ctx.EndDraw(None, None);

            self.d2d_ctx.SetTransform(&prev_transform);
            self.d2d_ctx.SetDpi(prev_dpi_x, prev_dpi_y);
            match prev_target {
                Some(ref img) => self.d2d_ctx.SetTarget(img),
                None => self.d2d_ctx.SetTarget(None),
            }
            end_res.ok()?;
            Some(target_bmp)
        }
    }

    pub fn render_font_specimen_bitmap(
        &self,
        font_bytes: &[u8],
        font_label: &str,
        width: u32,
        height: u32,
        is_dark: bool,
    ) -> Option<ID2D1Bitmap1> {
        if font_bytes.is_empty() || width == 0 || height == 0 {
            return None;
        }
        if font_bytes.len() > u32::MAX as usize {
            return None;
        }
        unsafe {
            let factory5: IDWriteFactory5 = self.dwrite.cast().ok()?;
            let loader: IDWriteInMemoryFontFileLoader = factory5.CreateInMemoryFontFileLoader().ok()?;
            self.dwrite.RegisterFontFileLoader(&loader).ok()?;
            let _loader_guard = FontLoaderGuard {
                dwrite: &self.dwrite,
                loader: loader.clone(),
            };

            let font_file = loader
                .CreateInMemoryFontFileReference(
                    &self.dwrite,
                    font_bytes.as_ptr() as *const _,
                    font_bytes.len() as u32,
                    None::<&windows::core::IUnknown>,
                )
                .ok()?;
            let builder: IDWriteFontSetBuilder1 = factory5.CreateFontSetBuilder().ok()?;
            builder.AddFontFile(&font_file).ok()?;
            let font_set = builder.CreateFontSet().ok()?;
            let collection: IDWriteFontCollection1 =
                factory5.CreateFontCollectionFromFontSet(&font_set).ok()?;
            if collection.GetFontFamilyCount() == 0 {
                return None;
            }
            let family = collection.GetFontFamily(0).ok()?;
            let names = family.GetFamilyNames().ok()?;
            if names.GetCount() == 0 {
                return None;
            }
            let mut idx = 0u32;
            let mut exists = false.into();
            if names.FindLocaleName(w!("en-us"), &mut idx, &mut exists).is_err() || !exists.as_bool() {
                idx = 0;
            }
            let name_len = names.GetStringLength(idx).ok()?;
            let mut family_wide = vec![0u16; name_len as usize + 1];
            names.GetString(idx, &mut family_wide).ok()?;
            let coll_base: IDWriteFontCollection = collection.cast().ok()?;

            let make_fmt = |size: f32, wrap| -> Option<IDWriteTextFormat> {
                let fmt = self
                    .dwrite
                    .CreateTextFormat(
                        PCWSTR(family_wide.as_ptr()),
                        &coll_base,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!(""),
                    )
                    .ok()?;
                let _ = fmt.SetWordWrapping(wrap);
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                Some(fmt)
            };

            let fmt_28 = make_fmt(28.0, DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if let Ok(ellipsis) = self.dwrite.CreateEllipsisTrimmingSign(&fmt_28) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = fmt_28.SetTrimming(&trimming, Some(&ellipsis));
            }
            let fmt_16 = make_fmt(16.0, DWRITE_WORD_WRAPPING_WRAP)?;
            let fmt_13 = make_fmt(13.0, DWRITE_WORD_WRAPPING_WRAP)?;

            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target_bmp = self
                .d2d_ctx
                .CreateBitmap(
                    D2D_SIZE_U { width, height },
                    None,
                    0,
                    &props,
                )
                .ok()?;

            let prev_target: Option<ID2D1Image> = self.d2d_ctx.GetTarget().ok();
            let mut prev_dpi_x = self.dpi;
            let mut prev_dpi_y = self.dpi;
            self.d2d_ctx.GetDpi(&mut prev_dpi_x, &mut prev_dpi_y);
            let mut prev_transform = windows::Foundation::Numerics::Matrix3x2::default();
            self.d2d_ctx.GetTransform(&mut prev_transform);

            let (primary, secondary, muted, divider) = if is_dark {
                (
                    D2D1_COLOR_F { r: 0.95, g: 0.96, b: 0.97, a: 1.0 },
                    D2D1_COLOR_F { r: 0.72, g: 0.75, b: 0.80, a: 1.0 },
                    D2D1_COLOR_F { r: 0.49, g: 0.52, b: 0.58, a: 1.0 },
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.10 },
                )
            } else {
                (
                    D2D1_COLOR_F { r: 0.08, g: 0.09, b: 0.12, a: 1.0 },
                    D2D1_COLOR_F { r: 0.25, g: 0.27, b: 0.33, a: 1.0 },
                    D2D1_COLOR_F { r: 0.41, g: 0.44, b: 0.50, a: 1.0 },
                    D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.10 },
                )
            };

            let w = width as f32;
            let h = height as f32;
            let pad = 16.0_f32.min(w * 0.1);
            let right = (w - pad).max(pad + 1.0);

            self.d2d_ctx.SetTarget(&target_bmp);
            self.d2d_ctx.SetDpi(96.0, 96.0);
            self.d2d_ctx
                .SetTransform(&windows::Foundation::Numerics::Matrix3x2::identity());
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx
                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.d2d_ctx
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let y0 = if h >= 96.0 {
                if let Some(lbl_fmt) = self.get_font(FontKey::Ui12) {
                    self.apply_font_state(
                        FontKey::Ui12,
                        &lbl_fmt,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        DWRITE_WORD_WRAPPING_NO_WRAP,
                    );
                    let label_wide: Vec<u16> = if font_label.is_empty() {
                        let trim_len = family_wide.iter().position(|&c| c == 0).unwrap_or(family_wide.len());
                        family_wide[..trim_len].to_vec()
                    } else {
                        font_label.encode_utf16().collect()
                    };
                    if !label_wide.is_empty() {
                        self.brush.SetColor(&muted);
                        self.d2d_ctx.DrawText(
                            &label_wide,
                            &lbl_fmt,
                            &D2D_RECT_F {
                                left: pad,
                                top: 10.0,
                                right,
                                bottom: 28.0,
                            },
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                self.brush.SetColor(&divider);
                self.d2d_ctx.DrawLine(
                    D2D_POINT_2F { x: pad, y: 34.0 },
                    D2D_POINT_2F { x: right, y: 34.0 },
                    &self.brush,
                    1.0,
                    None,
                );
                44.0
            } else {
                8.0
            };

            let line1: Vec<u16> = "AaBbCc 0123456789".encode_utf16().collect();
            let line2: Vec<u16> = "The quick brown fox jumps over the lazy dog".encode_utf16().collect();
            let line3: Vec<u16> = "!@#$%^&*()_+-=[]{}|;:',.<>/? ".encode_utf16().collect();

            if y0 < h {
                self.brush.SetColor(&primary);
                self.d2d_ctx.DrawText(
                    &line1,
                    &fmt_28,
                    &D2D_RECT_F {
                        left: pad,
                        top: y0,
                        right,
                        bottom: (y0 + 38.0).min(h),
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let y1 = y0 + 44.0;
            if y1 < h {
                self.brush.SetColor(&primary);
                self.d2d_ctx.DrawText(
                    &line2,
                    &fmt_16,
                    &D2D_RECT_F {
                        left: pad,
                        top: y1,
                        right,
                        bottom: (y1 + 52.0).min(h),
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let y2 = y1 + 58.0;
            if y2 < h {
                self.brush.SetColor(&secondary);
                self.d2d_ctx.DrawText(
                    &line3,
                    &fmt_13,
                    &D2D_RECT_F {
                        left: pad,
                        top: y2,
                        right,
                        bottom: (h - 8.0).max(y2 + 1.0),
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            let end_res = self.d2d_ctx.EndDraw(None, None);
            self.d2d_ctx.SetTransform(&prev_transform);
            self.d2d_ctx.SetDpi(prev_dpi_x, prev_dpi_y);
            match prev_target {
                Some(ref img) => self.d2d_ctx.SetTarget(img),
                None => self.d2d_ctx.SetTarget(None),
            }
            end_res.ok()?;
            Some(target_bmp)
        }
    }

    pub fn create_bitmap_from_hbitmap(&self, hbmp: HBITMAP) -> Option<ID2D1Bitmap1> {
        let (w, h, pixels) = decode_hbitmap_to_bgra(hbmp)?;
        self.create_bitmap_from_bgra(w, h, &pixels)
    }

    pub fn create_bitmap_from_hicon(&self, hicon: HICON) -> Option<ID2D1Bitmap1> {
        let (w, h, pixels) = decode_hicon_to_bgra_with_wic(&self.wic, hicon)?;
        self.create_bitmap_from_bgra(w, h, &pixels)
    }

    pub fn bitmap_size(bmp: &ID2D1Bitmap1) -> (f32, f32) {
        unsafe {
            let sz: D2D_SIZE_F = bmp.GetSize();
            (sz.width, sz.height)
        }
    }

    pub fn read_bitmap_bgra(&self, bmp: &ID2D1Bitmap1) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let px_sz = bmp.GetPixelSize();
            if px_sz.width == 0 || px_sz.height == 0 {
                return None;
            }
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let staging = self
                .d2d_ctx
                .CreateBitmap(px_sz, None, 0, &props)
                .ok()?;
            staging.CopyFromBitmap(None, bmp, None).ok()?;
            let mapped = staging.Map(D2D1_MAP_OPTIONS_READ).ok()?;
            let row_bytes = (px_sz.width as usize) * 4;
            let pitch = mapped.pitch as usize;
            if mapped.bits.is_null() || pitch < row_bytes {
                let _ = staging.Unmap();
                return None;
            }
            let mut out = vec![0u8; row_bytes * (px_sz.height as usize)];
            for y in 0..(px_sz.height as usize) {
                let src_row = std::slice::from_raw_parts(mapped.bits.add(y * pitch), row_bytes);
                let d_off = y * row_bytes;
                out[d_off..d_off + row_bytes].copy_from_slice(src_row);
            }
            let _ = staging.Unmap();
            Some((px_sz.width, px_sz.height, out))
        }
    }
}

struct ThreadMemDc(Cell<isize>);

impl Drop for ThreadMemDc {
    fn drop(&mut self) {
        let raw = self.0.get();
        if raw != 0 {
            unsafe {
                let _ = DeleteDC(HDC(raw as *mut _));
            }
            self.0.set(0);
        }
    }
}

thread_local! {
    static TL_WIC: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) };
    static TL_MEM_DC: ThreadMemDc = const { ThreadMemDc(Cell::new(0)) };
}

fn with_thread_wic<R>(f: impl FnOnce(&IWICImagingFactory) -> Option<R>) -> Option<R> {
    TL_WIC.with(|cell| {
        if cell.borrow().is_none() {
            let wic: IWICImagingFactory = unsafe {
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?
            };
            *cell.borrow_mut() = Some(wic);
        }
        let borrow = cell.borrow();
        let wic = borrow.as_ref()?;
        f(wic)
    })
}

fn with_thread_mem_dc<R>(f: impl FnOnce(HDC) -> Option<R>) -> Option<R> {
    TL_MEM_DC.with(|slot| {
        let mut raw = slot.0.get();
        if raw == 0 {
            let hdc = unsafe { CreateCompatibleDC(None) };
            if hdc.is_invalid() {
                return None;
            }
            raw = hdc.0 as isize;
            slot.0.set(raw);
        }
        f(HDC(raw as *mut _))
    })
}

unsafe fn decode_wic_decoder_to_bgra(
    wic: &IWICImagingFactory,
    decoder: &IWICBitmapDecoder,
    max_dim: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let frame = decoder.GetFrame(0).ok()?;
        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }
        let (out_w, out_h, source): (u32, u32, IWICBitmapSource) =
            if src_w > max_dim || src_h > max_dim {
                let scale = (max_dim as f32 / src_w as f32).min(max_dim as f32 / src_h as f32);
                let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
                let dst_h = ((src_h as f32 * scale).round() as u32).max(1);
                let scaler = wic.CreateBitmapScaler().ok()?;
                let mode = if max_dim <= 96 {
                    WICBitmapInterpolationModeLinear
                } else {
                    WICBitmapInterpolationModeFant
                };
                scaler.Initialize(&frame, dst_w, dst_h, mode).ok()?;
                (dst_w, dst_h, scaler.cast().ok()?)
            } else {
                (src_w, src_h, frame.cast().ok()?)
            };
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let stride = out_w.checked_mul(4)?;
        let total = (stride as usize).checked_mul(out_h as usize)?;
        let mut pixels = vec![0u8; total];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;
        Some((out_w, out_h, pixels))
    }
}

pub fn decode_hbitmap_to_bgra(hbmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(hbmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
            return None;
        }
        let w = bm.bmWidth;
        let h = bm.bmHeight.abs();
        if w <= 0 || h <= 0 {
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        let res = with_thread_mem_dc(|hdc| {
            let r = GetDIBits(
                hdc,
                hbmp,
                0,
                h as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            Some(r)
        })?;
        if res == 0 {
            return None;
        }

        let any_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
        if !any_alpha {
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
        } else {
            for px in pixels.chunks_exact_mut(4) {
                let a = px[3];
                if a == 0 {
                    px[0] = 0;
                    px[1] = 0;
                    px[2] = 0;
                } else if a < 255 {
                    let a16 = a as u32;
                    px[0] = (((px[0] as u32 * a16 + 128) * 257) >> 16) as u8;
                    px[1] = (((px[1] as u32 * a16 + 128) * 257) >> 16) as u8;
                    px[2] = (((px[2] as u32 * a16 + 128) * 257) >> 16) as u8;
                }
            }
        }

        Some((w as u32, h as u32, pixels))
    }
}

pub fn decode_hicon_to_bgra_with_wic(wic: &IWICImagingFactory, hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let wic_bmp = wic.CreateBitmapFromHICON(hicon).ok()?;
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &wic_bmp,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let mut w = 0u32;
        let mut h = 0u32;
        if converter.GetSize(&mut w, &mut h).is_err() || w == 0 || h == 0 {
            return None;
        }

        let stride = w * 4;
        let mut pixels = vec![0u8; (stride * h) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;

        if w >= 128 && h >= 128 {
            if let Some((cropped, side)) = crop_jumbo_corner_icon(&pixels, w, h) {
                return Some((side, side, cropped));
            }
        }
        Some((w, h, pixels))
    }
}

pub fn decode_hicon_to_bgra(hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    with_thread_wic(|wic| decode_hicon_to_bgra_with_wic(wic, hicon))
}

pub fn decode_file_to_bgra(path: &Path, max_dim: u32) -> Option<(u32, u32, Vec<u8>)> {
    Renderer::decode_image_bgra_from_path(path, max_dim)
}

pub fn decode_bytes_to_bgra(bytes: &[u8], max_dim: u32) -> Option<(u32, u32, Vec<u8>)> {
    Renderer::decode_bytes_to_bgra(bytes, max_dim)
}

pub(crate) fn crop_jumbo_corner_icon(pixels: &[u8], w: u32, h: u32) -> Option<(Vec<u8>, u32)> {
    let stride = (w as usize) * 4;
    let half_w = w / 2;
    let half_h = h / 2;
    let probes = [
        (half_w, half_h),
        (half_w, half_h / 2),
        (half_w / 2, half_h),
        (half_w + half_w / 2, half_h + half_h / 2),
        (half_w.saturating_add(16).min(w - 1), half_h.saturating_add(16).min(h - 1)),
    ];
    for (px, py) in probes {
        if pixels[(py as usize) * stride + (px as usize) * 4 + 3] > 4 {
            return None;
        }
    }

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for y in 0..h {
        let row_off = (y as usize) * stride;
        for x in 0..w {
            let a = pixels[row_off + (x as usize) * 4 + 3];
            if a > 4 {
                if x >= half_w || y >= half_h {
                    return None;
                }
                found = true;
                if x < min_x { min_x = x; }
                if y < min_y { min_y = y; }
                if x > max_x { max_x = x; }
                if y > max_y { max_y = y; }
            }
        }
    }

    if !found || min_x >= w / 6 || min_y >= h / 6 {
        return None;
    }

    let cw = max_x - min_x + 1;
    let ch = max_y - min_y + 1;
    let side = cw.max(ch);
    let dst_x0 = (side - cw) / 2;
    let dst_y0 = (side - ch) / 2;
    let dst_stride = (side as usize) * 4;
    let mut out = vec![0u8; dst_stride * (side as usize)];

    for row in 0..ch {
        let sy = (min_y + row) as usize;
        let dy = (dst_y0 + row) as usize;
        let s_off = sy * stride + (min_x as usize) * 4;
        let d_off = dy * dst_stride + (dst_x0 as usize) * 4;
        let bytes = (cw as usize) * 4;
        out[d_off..d_off + bytes].copy_from_slice(&pixels[s_off..s_off + bytes]);
    }
    Some((out, side))
}

fn to_d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn detect_fonts(dwrite: &IDWriteFactory) -> FontNames {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        let _ = dwrite.GetSystemFontCollection(&mut coll, false);
        let pick = |candidates: &[&str], fallback: &str| -> Vec<u16> {
            if let Some(ref c) = coll {
                for name in candidates {
                    let wide = to_wide_null(name);
                    let mut idx = 0u32;
                    let mut exists = false.into();
                    if c.FindFamilyName(PCWSTR(wide.as_ptr()), &mut idx, &mut exists).is_ok()
                        && exists.as_bool()
                    {
                        return wide;
                    }
                }
            }
            to_wide_null(fallback)
        };
        let fluent_wide = to_wide_null("Segoe Fluent Icons");
        let icon = pick(&["Segoe Fluent Icons", "Segoe MDL2 Assets"], "Segoe MDL2 Assets");
        let has_fluent_icons = icon == fluent_wide;
        FontNames {
            ui: pick(
                &["Segoe UI Variable Text", "Inter", "Segoe UI"],
                "Segoe UI",
            ),
            mono: pick(
                &["Geist Mono", "JetBrains Mono", "Cascadia Mono", "Consolas"],
                "Consolas",
            ),
            icon,
            emoji: pick(&["Segoe UI Emoji", "Segoe UI"], "Segoe UI"),
            has_fluent_icons,
        }
    }
}

fn build_velum_logo_body(
    d2d_factory: &ID2D1Factory1,
) -> Result<ID2D1PathGeometry, windows::core::Error> {
    unsafe {
        let geom = d2d_factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);

        let bx = 2.0_f32;
        let by = 11.0_f32;
        let bw = 20.0_f32;
        let bh = 10.0_f32;
        let tr = 2.0_f32;
        let br = 4.0_f32;
        let kt = tr * 0.55228;
        let kb = br * 0.55228;

        sink.BeginFigure(D2D_POINT_2F { x: bx, y: by + tr }, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: bx, y: by + tr - kt },
            point2: D2D_POINT_2F { x: bx + tr - kt, y: by },
            point3: D2D_POINT_2F { x: bx + tr, y: by },
        });
        sink.AddLine(D2D_POINT_2F { x: bx + bw - tr, y: by });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: bx + bw - tr + kt, y: by },
            point2: D2D_POINT_2F { x: bx + bw, y: by + tr - kt },
            point3: D2D_POINT_2F { x: bx + bw, y: by + tr },
        });
        sink.AddLine(D2D_POINT_2F { x: bx + bw, y: by + bh - br });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: bx + bw, y: by + bh - br + kb },
            point2: D2D_POINT_2F { x: bx + bw - br + kb, y: by + bh },
            point3: D2D_POINT_2F { x: bx + bw - br, y: by + bh },
        });
        sink.AddLine(D2D_POINT_2F { x: bx + br, y: by + bh });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: bx + br - kb, y: by + bh },
            point2: D2D_POINT_2F { x: bx, y: by + bh - br + kb },
            point3: D2D_POINT_2F { x: bx, y: by + bh - br },
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        let px = 8.0_f32;
        let py = 15.25_f32;
        let pw = 8.0_f32;
        let ph = 1.5_f32;
        let pr = 0.75_f32;
        let kp = pr * 0.55228;
        sink.BeginFigure(D2D_POINT_2F { x: px, y: py + pr }, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: px, y: py + pr - kp },
            point2: D2D_POINT_2F { x: px + pr - kp, y: py },
            point3: D2D_POINT_2F { x: px + pr, y: py },
        });
        sink.AddLine(D2D_POINT_2F { x: px + pw - pr, y: py });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: px + pw - pr + kp, y: py },
            point2: D2D_POINT_2F { x: px + pw, y: py + pr - kp },
            point3: D2D_POINT_2F { x: px + pw, y: py + pr },
        });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: px + pw, y: py + ph - pr + kp },
            point2: D2D_POINT_2F { x: px + pw - pr + kp, y: py + ph },
            point3: D2D_POINT_2F { x: px + pw - pr, y: py + ph },
        });
        sink.AddLine(D2D_POINT_2F { x: px + pr, y: py + ph });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: px + pr - kp, y: py + ph },
            point2: D2D_POINT_2F { x: px, y: py + ph - pr + kp },
            point3: D2D_POINT_2F { x: px, y: py + pr },
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);

        sink.Close()?;
        Ok(geom.into())
    }
}

fn build_unit_corner_spandrel(
    d2d_factory: &ID2D1Factory1,
) -> Result<ID2D1PathGeometry, windows::core::Error> {
    unsafe {
        let geom = d2d_factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        let kp = 0.552_284_8_f32;
        sink.BeginFigure(D2D_POINT_2F { x: 0.0, y: 0.0 }, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(D2D_POINT_2F { x: 1.0, y: 0.0 });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F { x: 1.0 - kp, y: 0.0 },
            point2: D2D_POINT_2F { x: 0.0, y: 1.0 - kp },
            point3: D2D_POINT_2F { x: 0.0, y: 1.0 },
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geom.into())
    }
}

fn build_github_mark(
    d2d_factory: &ID2D1Factory1,
) -> Result<ID2D1PathGeometry, windows::core::Error> {
    unsafe {
        let geom = d2d_factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        let pt = |x: f32, y: f32| D2D_POINT_2F { x, y };
        let bez = |x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32| D2D1_BEZIER_SEGMENT {
            point1: pt(x1, y1),
            point2: pt(x2, y2),
            point3: pt(x, y),
        };
        sink.BeginFigure(pt(12.0, 0.3), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&bez(5.37, 0.3, 0.0, 5.67, 0.0, 12.3));
        sink.AddBezier(&bez(0.0, 17.6, 3.44, 22.1, 8.21, 23.69));
        sink.AddBezier(&bez(8.81, 23.8, 9.03, 23.43, 9.03, 23.11));
        sink.AddBezier(&bez(9.03, 22.82, 9.02, 22.07, 9.01, 21.07));
        sink.AddBezier(&bez(5.67, 21.79, 4.97, 19.46, 4.97, 19.46));
        sink.AddBezier(&bez(4.42, 18.07, 3.63, 17.7, 3.63, 17.7));
        sink.AddBezier(&bez(2.55, 16.96, 3.72, 16.98, 3.72, 16.98));
        sink.AddBezier(&bez(4.92, 17.06, 5.56, 18.21, 5.56, 18.21));
        sink.AddBezier(&bez(6.63, 20.04, 8.36, 19.51, 9.05, 19.21));
        sink.AddBezier(&bez(9.16, 18.43, 9.47, 17.9, 9.81, 17.6));
        sink.AddBezier(&bez(7.15, 17.3, 4.35, 16.27, 4.35, 11.67));
        sink.AddBezier(&bez(4.35, 10.36, 4.82, 9.29, 5.58, 8.45));
        sink.AddBezier(&bez(5.46, 8.15, 5.05, 6.93, 5.7, 5.28));
        sink.AddBezier(&bez(5.7, 5.28, 6.7, 4.96, 8.99, 6.51));
        sink.AddBezier(&bez(9.95, 6.24, 10.97, 6.11, 12.0, 6.1));
        sink.AddBezier(&bez(13.02, 6.11, 14.05, 6.24, 15.0, 6.51));
        sink.AddBezier(&bez(17.29, 4.96, 18.29, 5.28, 18.29, 5.28));
        sink.AddBezier(&bez(18.94, 6.93, 18.53, 8.15, 18.41, 8.45));
        sink.AddBezier(&bez(19.18, 9.29, 19.64, 10.36, 19.64, 11.67));
        sink.AddBezier(&bez(19.64, 16.28, 16.84, 17.29, 14.17, 17.59));
        sink.AddBezier(&bez(14.6, 17.96, 14.98, 18.69, 14.98, 19.8));
        sink.AddBezier(&bez(14.98, 21.41, 14.97, 22.7, 14.97, 23.11));
        sink.AddBezier(&bez(14.97, 23.43, 15.19, 23.81, 15.8, 23.69));
        sink.AddBezier(&bez(20.57, 22.1, 24.0, 17.6, 24.0, 12.3));
        sink.AddBezier(&bez(24.0, 5.67, 18.63, 0.3, 12.0, 0.3));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geom.into())
    }
}

fn build_unit_youtube_play(factory: &ID2D1Factory1) -> Result<ID2D1PathGeometry, windows::core::Error> {
    unsafe {
        let geom = factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        sink.BeginFigure(D2D_POINT_2F { x: -0.7, y: -1.0 }, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[
            D2D_POINT_2F { x: 1.15, y: 0.0 },
            D2D_POINT_2F { x: -0.7, y: 1.0 },
        ]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geom.into())
    }
}

type DeviceResourceBundle = (
    ID3D11Device,
    ID3D11DeviceContext,
    IDXGISwapChain1,
    Option<HANDLE>,
    bool,
    bool,
    ID2D1Device,
    ID2D1DeviceContext,
);

fn bind_dcomp_hwnd(
    hwnd: HWND,
    existing: Option<IDCompositionDevice>,
) -> Option<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> {
    unsafe {
        let dcomp_device: IDCompositionDevice = match existing {
            Some(d) => d,
            None => DCompositionCreateDevice(None::<&IDXGIDevice>).ok()?,
        };
        let dcomp_target = dcomp_device.CreateTargetForHwnd(hwnd, true).ok()?;
        let dcomp_visual = dcomp_device.CreateVisual().ok()?;
        dcomp_target.SetRoot(&dcomp_visual).ok()?;
        Some((dcomp_device, dcomp_target, dcomp_visual))
    }
}

fn create_persistent_dcomp(
    hwnd: HWND,
) -> Option<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> {
    bind_dcomp_hwnd(hwnd, None)
}

fn create_d3d_device_for_driver(
    driver: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext), windows::core::Error> {
    unsafe {
        let mut d3d_device: Option<ID3D11Device> = None;
        let mut d3d_ctx: Option<ID3D11DeviceContext> = None;
        let feature_levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            Some(&mut d3d_ctx),
        )?;
        let d3d_device = d3d_device.ok_or_else(windows::core::Error::from_win32)?;
        let d3d_ctx = d3d_ctx.ok_or_else(windows::core::Error::from_win32)?;
        Ok((d3d_device, d3d_ctx))
    }
}

fn create_d3d_device(
    prefer_warp: bool,
) -> Result<(ID3D11Device, ID3D11DeviceContext), windows::core::Error> {
    let (first_drv, first_flags, second_drv, second_flags) = if prefer_warp {
        (
            D3D_DRIVER_TYPE_WARP,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        )
    } else {
        (
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D_DRIVER_TYPE_WARP,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        )
    };
    create_d3d_device_for_driver(first_drv, first_flags)
        .or_else(|_| create_d3d_device_for_driver(second_drv, second_flags))
}

fn create_device_resources(
    hwnd: HWND,
    d2d_factory: &ID2D1Factory1,
    width_px: u32,
    height_px: u32,
    dpi: f32,
    prefer_warp: bool,
    allow_composition: bool,
) -> Result<DeviceResourceBundle, windows::core::Error> {
    let (d3d_device, d3d_ctx) = create_d3d_device(prefer_warp)?;
    create_device_resources_from_d3d(
        hwnd,
        d2d_factory,
        d3d_device,
        d3d_ctx,
        width_px,
        height_px,
        dpi,
        allow_composition,
    )
}

fn create_device_resources_from_d3d(
    hwnd: HWND,
    d2d_factory: &ID2D1Factory1,
    d3d_device: ID3D11Device,
    d3d_ctx: ID3D11DeviceContext,
    width_px: u32,
    height_px: u32,
    dpi: f32,
    allow_composition: bool,
) -> Result<DeviceResourceBundle, windows::core::Error> {
    unsafe {

        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        if let Ok(dxgi1) = dxgi_device.cast::<IDXGIDevice1>() {
            let _ = dxgi1.SetMaximumFrameLatency(1);
        }
        let adapter = dxgi_device.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;

        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width_px,
            Height: height_px,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };

        let mut waitable_enabled = true;
        let comp_sc = if allow_composition {
            factory
                .CreateSwapChainForComposition(&d3d_device, &desc, None)
                .or_else(|_| {
                    waitable_enabled = false;
                    desc.Flags = 0;
                    factory.CreateSwapChainForComposition(&d3d_device, &desc, None)
                })
                .ok()
        } else {
            None
        };

        let (swapchain, is_composition) = if let Some(sc) = comp_sc {
            (sc, true)
        } else {
            desc.AlphaMode = DXGI_ALPHA_MODE_IGNORE;
            desc.Flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
            waitable_enabled = true;
            let sc = match factory.CreateSwapChainForHwnd(&d3d_device, hwnd, &desc, None, None) {
                Ok(s) => s,
                Err(_) => {
                    waitable_enabled = false;
                    desc.Flags = 0;
                    factory.CreateSwapChainForHwnd(&d3d_device, hwnd, &desc, None, None)?
                }
            };
            (sc, false)
        };

        let frame_waitable = if waitable_enabled {
            swapchain
                .cast::<IDXGISwapChain2>()
                .ok()
                .and_then(|sc2| {
                    let _ = sc2.SetMaximumFrameLatency(1);
                    let h = sc2.GetFrameLatencyWaitableObject();
                    if h.is_invalid() { None } else { Some(h) }
                })
        } else {
            None
        };

        let d2d_device = match d2d_factory.CreateDevice(&dxgi_device) {
            Ok(d) => d,
            Err(e) => {
                if let Some(h) = frame_waitable {
                    let _ = CloseHandle(h);
                }
                return Err(e);
            }
        };
        let d2d_ctx = match d2d_device.CreateDeviceContext(
            windows::Win32::Graphics::Direct2D::D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        ) {
            Ok(c) => c,
            Err(e) => {
                if let Some(h) = frame_waitable {
                    let _ = CloseHandle(h);
                }
                return Err(e);
            }
        };
        if let Err(e) = bind_swapchain_target(&swapchain, &d2d_ctx, dpi) {
            if let Some(h) = frame_waitable {
                let _ = CloseHandle(h);
            }
            return Err(e);
        }

        Ok((
            d3d_device,
            d3d_ctx,
            swapchain,
            frame_waitable,
            waitable_enabled,
            is_composition,
            d2d_device,
            d2d_ctx,
        ))
    }
}

fn bind_swapchain_target(
    swapchain: &IDXGISwapChain1,
    d2d_ctx: &ID2D1DeviceContext,
    dpi: f32,
) -> Result<(), windows::core::Error> {
    unsafe {
        let surface: IDXGISurface = swapchain.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target: ID2D1Bitmap1 = d2d_ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        d2d_ctx.SetTarget(&target);
        d2d_ctx.SetDpi(dpi, dpi);
        Ok(())
    }
}

struct FontLoaderGuard<'a> {
    dwrite: &'a IDWriteFactory,
    loader: IDWriteInMemoryFontFileLoader,
}

impl Drop for FontLoaderGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.dwrite.UnregisterFontFileLoader(&self.loader);
        }
    }
}

#[repr(C)]
struct RawPropVariant {
    vt: u16,
    reserved1: u16,
    reserved2: u16,
    reserved3: u16,
    data: [u64; 2],
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn PropVariantClear(pvar: *mut RawPropVariant) -> windows::core::HRESULT;
}

unsafe fn wic_meta_u32(reader: &IWICMetadataQueryReader, query: PCWSTR) -> Option<u32> {
    unsafe {
        let mut prop = RawPropVariant {
            vt: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            data: [0; 2],
        };
        let raw = reader.as_raw();
        let vtbl = *(raw as *const *const usize);
        let get_metadata: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            PCWSTR,
            *mut RawPropVariant,
        ) -> windows::core::HRESULT = std::mem::transmute(*vtbl.add(5));
        let hr = get_metadata(raw, query, &mut prop);
        if hr.is_err() {
            let _ = PropVariantClear(&mut prop);
            return None;
        }
        let val = match prop.vt {
            16 => Some((prop.data[0] as u8 as i8).max(0) as u32),
            17 => Some(prop.data[0] as u8 as u32),
            2 => Some((prop.data[0] as u16 as i16).max(0) as u32),
            18 => Some(prop.data[0] as u16 as u32),
            3 | 22 => Some((prop.data[0] as i32).max(0) as u32),
            19 | 23 => Some(prop.data[0] as u32),
            _ => None,
        };
        let _ = PropVariantClear(&mut prop);
        val
    }
}

pub fn decode_animated_gif_from_path(
    path: &Path,
    max_dim: u32,
    max_frames: usize,
) -> Option<(Vec<DecodedGifFrame>, u32, u32)> {
    if max_frames == 0 {
        return None;
    }
    let max_dim = max_dim.max(1);
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide = to_wide_null(&path.to_string_lossy());
        let decoder = wic
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame_count = decoder.GetFrameCount().ok()?;
        if frame_count <= 1 {
            return None;
        }

        let mut screen_w = 0u32;
        let mut screen_h = 0u32;
        if let Ok(global_reader) = decoder.GetMetadataQueryReader() {
            screen_w = wic_meta_u32(&global_reader, w!("/logscrdesc/Width")).unwrap_or(0);
            screen_h = wic_meta_u32(&global_reader, w!("/logscrdesc/Height")).unwrap_or(0);
        }
        if screen_w == 0 || screen_h == 0 {
            let f0 = decoder.GetFrame(0).ok()?;
            f0.GetSize(&mut screen_w, &mut screen_h).ok()?;
        }
        if screen_w == 0 || screen_h == 0 {
            return None;
        }

        let (out_w, out_h) = if screen_w > max_dim || screen_h > max_dim {
            let scale = (max_dim as f32 / screen_w as f32).min(max_dim as f32 / screen_h as f32);
            (
                ((screen_w as f32 * scale).round() as u32).max(1),
                ((screen_h as f32 * scale).round() as u32).max(1),
            )
        } else {
            (screen_w, screen_h)
        };

        let canvas_px = (screen_w as usize).checked_mul(screen_h as usize)?;
        let use_full_canvas = canvas_px <= 4096 * 4096;
        let (comp_w, comp_h) = if use_full_canvas {
            (screen_w, screen_h)
        } else {
            (out_w, out_h)
        };
        let comp_stride = comp_w.checked_mul(4)?;
        let comp_len = (comp_stride as usize).checked_mul(comp_h as usize)?;
        let mut canvas = vec![0u8; comp_len];
        let mut prev_canvas: Option<Vec<u8>> = None;

        let count = (frame_count as usize).min(max_frames);
        let mut frames = Vec::with_capacity(count);

        for i in 0..count {
            let frame = decoder.GetFrame(i as u32).ok()?;
            let mut fw = 0u32;
            let mut fh = 0u32;
            frame.GetSize(&mut fw, &mut fh).ok()?;
            if fw == 0 || fh == 0 {
                continue;
            }

            let mut left = 0u32;
            let mut top = 0u32;
            let mut meta_w = fw;
            let mut meta_h = fh;
            let mut delay_ms = 100u32;
            let mut disposal = 0u32;
            if let Ok(reader) = frame.GetMetadataQueryReader() {
                left = wic_meta_u32(&reader, w!("/imgdesc/Left")).unwrap_or(0);
                top = wic_meta_u32(&reader, w!("/imgdesc/Top")).unwrap_or(0);
                meta_w = wic_meta_u32(&reader, w!("/imgdesc/Width")).unwrap_or(fw).max(1);
                meta_h = wic_meta_u32(&reader, w!("/imgdesc/Height")).unwrap_or(fh).max(1);
                delay_ms = wic_meta_u32(&reader, w!("/grctlext/Delay"))
                    .map(|cs| clamp_gif_delay_ms(cs.saturating_mul(10)))
                    .unwrap_or(100);
                disposal = wic_meta_u32(&reader, w!("/grctlext/Disposal")).unwrap_or(0);
            }

            let (dst_left, dst_top, dst_fw, dst_fh, source): (u32, u32, u32, u32, IWICBitmapSource) =
                if use_full_canvas {
                    (left, top, fw.min(meta_w), fh.min(meta_h), frame.cast().ok()?)
                } else {
                    let sx = comp_w as f32 / screen_w as f32;
                    let sy = comp_h as f32 / screen_h as f32;
                    let dl = ((left as f32 * sx).round() as u32).min(comp_w);
                    let dt = ((top as f32 * sy).round() as u32).min(comp_h);
                    let dw = ((fw.min(meta_w) as f32 * sx).round() as u32).max(1);
                    let dh = ((fh.min(meta_h) as f32 * sy).round() as u32).max(1);
                    let scaler = wic.CreateBitmapScaler().ok()?;
                    scaler
                        .Initialize(&frame, dw, dh, WICBitmapInterpolationModeFant)
                        .ok()?;
                    (dl, dt, dw, dh, scaler.cast().ok()?)
                };

            let mut src_w = 0u32;
            let mut src_h = 0u32;
            source.GetSize(&mut src_w, &mut src_h).ok()?;
            let copy_w = src_w.min(dst_fw);
            let copy_h = src_h.min(dst_fh);

            let converter = wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            let sub_stride = src_w.checked_mul(4)?;
            let mut sub_buf = vec![0u8; (sub_stride as usize).checked_mul(src_h as usize)?];
            converter.CopyPixels(std::ptr::null(), sub_stride, &mut sub_buf).ok()?;

            if disposal == 3 {
                prev_canvas = Some(canvas.clone());
            }

            let draw_w = copy_w.min(comp_w.saturating_sub(dst_left));
            let draw_h = copy_h.min(comp_h.saturating_sub(dst_top));
            for sy in 0..draw_h {
                let s_row = (sy as usize) * (sub_stride as usize);
                let d_row = ((dst_top + sy) as usize) * (comp_stride as usize)
                    + (dst_left as usize) * 4;
                for sx in 0..draw_w {
                    let s_off = s_row + (sx as usize) * 4;
                    let d_off = d_row + (sx as usize) * 4;
                    let sa = sub_buf[s_off + 3];
                    if sa == 255 {
                        canvas[d_off..d_off + 4].copy_from_slice(&sub_buf[s_off..s_off + 4]);
                    } else if sa > 0 {
                        let inv_a = 255 - sa as u32;
                        for c in 0..4 {
                            let bg = ((canvas[d_off + c] as u32 * inv_a + 127) / 255) as u8;
                            canvas[d_off + c] = sub_buf[s_off + c].saturating_add(bg);
                        }
                    }
                }
            }

            let frame_bgra = if out_w == comp_w && out_h == comp_h {
                canvas.clone()
            } else {
                let wic_bmp = wic
                    .CreateBitmapFromMemory(
                        comp_w,
                        comp_h,
                        &GUID_WICPixelFormat32bppPBGRA,
                        comp_stride,
                        &canvas,
                    )
                    .ok()?;
                let scaler = wic.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&wic_bmp, out_w, out_h, WICBitmapInterpolationModeFant)
                    .ok()?;
                let out_stride = out_w.checked_mul(4)?;
                let mut scaled = vec![0u8; (out_stride as usize).checked_mul(out_h as usize)?];
                scaler.CopyPixels(std::ptr::null(), out_stride, &mut scaled).ok()?;
                scaled
            };

            frames.push(DecodedGifFrame {
                bgra: frame_bgra,
                width: out_w,
                height: out_h,
                delay_ms,
            });

            if disposal == 2 {
                for sy in 0..draw_h {
                    let d_row = ((dst_top + sy) as usize) * (comp_stride as usize)
                        + (dst_left as usize) * 4;
                    let end = d_row + (draw_w as usize) * 4;
                    canvas[d_row..end].fill(0);
                }
            } else if disposal == 3 {
                if let Some(prev) = prev_canvas.take() {
                    canvas = prev;
                }
            } else {
                prev_canvas = None;
            }
        }

        if frames.is_empty() {
            None
        } else {
            Some((frames, out_w, out_h))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rgba(w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<u8> {
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in y0..=y1 {
            for x in x0..=x1 {
                let off = ((y as usize) * (w as usize) + (x as usize)) * 4;
                buf[off] = 10;
                buf[off + 1] = 20;
                buf[off + 2] = 30;
                buf[off + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn crop_jumbo_corner_icon_preserves_full_dpi_scaled_legacy_icons() {
        let px125 = make_rgba(256, 256, 0, 0, 59, 59);
        let (c125, s125) = crop_jumbo_corner_icon(&px125, 256, 256).expect("should crop 60x60");
        assert_eq!(s125, 60);
        assert_eq!(c125[((59 * 60 + 59) * 4) + 3], 255);

        let px150 = make_rgba(256, 256, 0, 0, 71, 71);
        let (_, s150) = crop_jumbo_corner_icon(&px150, 256, 256).expect("should crop 72x72");
        assert_eq!(s150, 72);

        let full = make_rgba(256, 256, 24, 16, 231, 239);
        assert!(crop_jumbo_corner_icon(&full, 256, 256).is_none());

        let centered_small = make_rgba(256, 256, 98, 98, 157, 157);
        assert!(crop_jumbo_corner_icon(&centered_small, 256, 256).is_none());
    }

    #[test]
    fn clamp_gif_delay_ms_enforces_default_and_minimum() {
        assert_eq!(clamp_gif_delay_ms(0), 100);
        assert_eq!(clamp_gif_delay_ms(1), 20);
        assert_eq!(clamp_gif_delay_ms(10), 20);
        assert_eq!(clamp_gif_delay_ms(19), 20);
        assert_eq!(clamp_gif_delay_ms(20), 20);
        assert_eq!(clamp_gif_delay_ms(50), 50);
        assert_eq!(clamp_gif_delay_ms(250), 250);
    }

    #[test]
    fn svg_dimension_estimation_handles_attrs_and_viewbox() {
        let with_px = br#"<svg width="240" height="120" viewBox="0 0 24 12"></svg>"#;
        assert_eq!(estimate_svg_dimensions(with_px), Some((240.0, 120.0)));
        assert_eq!(fit_svg_dimensions(with_px, 512, 512), (512, 256));

        let pct_with_vb = br#"<svg width="100%" height="100%" viewBox="0 0 80 40"></svg>"#;
        assert_eq!(estimate_svg_dimensions(pct_with_vb), Some((80.0, 40.0)));
        assert_eq!(fit_svg_dimensions(pct_with_vb, 200, 200), (200, 100));

        let inches = br#"<svg width="2in" height="1in"></svg>"#;
        assert_eq!(estimate_svg_dimensions(inches), Some((192.0, 96.0)));

        let invalid = br#"<not-svg width="10" height="10"/>"#;
        assert_eq!(estimate_svg_dimensions(invalid), None);
        assert_eq!(fit_svg_dimensions(invalid, 320, 240), (320, 240));
    }

    #[test]
    fn measure_cache_bucket_caps_at_limit_and_clears() {
        let mut bucket = MeasureCacheBucket::new();
        for i in 0..MEASURE_CACHE_LIMIT {
            bucket.insert(&format!("item-{i}"), i as f32);
        }
        assert_eq!(bucket.active.len(), MEASURE_CACHE_LIMIT);
        assert_eq!(bucket.prev.len(), 0);
        assert_eq!(bucket.get("item-0"), Some(0.0));

        bucket.insert("overflow-1", 999.0);
        assert_eq!(bucket.active.len(), 1);
        assert_eq!(bucket.prev.len(), MEASURE_CACHE_LIMIT);
        assert_eq!(bucket.get("item-0"), Some(0.0));
        assert_eq!(bucket.get("overflow-1"), Some(999.0));

        for i in 0..MEASURE_CACHE_LIMIT {
            bucket.insert(&format!("next-{i}"), i as f32);
        }
        assert_eq!(bucket.get("item-0"), None);
        assert!(bucket.active.len() <= MEASURE_CACHE_LIMIT);
        assert!(bucket.prev.len() <= MEASURE_CACHE_LIMIT);

        bucket.clear();
        assert!(bucket.active.is_empty());
        assert!(bucket.prev.is_empty());
        assert_eq!(bucket.get("overflow-1"), None);
    }
}
