use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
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
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_1_0,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_MAP_OPTIONS_READ, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1LinearGradientBrush, ID2D1PathGeometry,
    ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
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
    DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
    IDWriteTextLayout,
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
    GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder, IWICBitmapSource,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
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

pub struct FontNames {
    pub ui: Vec<u16>,
    pub mono: Vec<u16>,
    pub icon: Vec<u16>,
    pub emoji: Vec<u16>,
    pub has_fluent_icons: bool,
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
        if self.active.len() >= 512 {
            self.prev = std::mem::take(&mut self.active);
        }
        self.active.insert(text.to_string(), width);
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

struct GfxPrewarm {
    d3d: Option<SendableD3DDevice>,
    dwrite: Option<SendableDWrite>,
}

struct GfxPrewarmHandles {
    d3d: std::thread::JoinHandle<Option<SendableD3DDevice>>,
    dwrite: std::thread::JoinHandle<Option<SendableDWrite>>,
}

static GFX_PREWARM: OnceLock<Mutex<Option<GfxPrewarmHandles>>> = OnceLock::new();

pub fn prewarm_gfx() {
    let slot = GFX_PREWARM.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock();
    if guard.is_none() {
        let d3d = std::thread::spawn(|| {
            create_d3d_device_for_driver(
                D3D_DRIVER_TYPE_WARP,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            )
            .ok()
            .map(|(d, c)| SendableD3DDevice(d, c))
        });
        let dwrite = std::thread::spawn(|| unsafe {
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                .ok()
                .map(|dw| {
                    let font_names = detect_fonts(&dw);
                    SendableDWrite { dwrite: dw, font_names }
                })
        });
        *guard = Some(GfxPrewarmHandles { d3d, dwrite });
    }
}

fn take_prewarm_gfx() -> Option<GfxPrewarm> {
    GFX_PREWARM.get().and_then(|slot| slot.lock().take()).map(|h| GfxPrewarm {
        d3d: h.d3d.join().ok().flatten(),
        dwrite: h.dwrite.join().ok().flatten(),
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

    fn init_with_mode(
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: f32,
        prefer_warp: bool,
    ) -> Result<Self, windows::core::Error> {
        unsafe {
            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let prewarm = if prefer_warp { take_prewarm_gfx() } else { None };
            let (d3d_pre, dw_pre) = match prewarm {
                Some(p) => (p.d3d, p.dwrite),
                None => (None, None),
            };
            let (dwrite, font_names) = match dw_pre {
                Some(dw) => (dw.dwrite, dw.font_names),
                None => {
                    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                    let fnm = detect_fonts(&dw);
                    (dw, fnm)
                }
            };
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

            let dcomp_pair = create_persistent_dcomp(hwnd);
            let has_dcomp = dcomp_pair.is_some();

            let res = if let Some(SendableD3DDevice(d3d_dev, d3d_ctx)) = d3d_pre {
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
            let (dcomp_device, dcomp_target, dcomp_visual) = if is_composition {
                match dcomp_pair {
                    Some((dev, tgt, vis)) => (Some(dev), Some(tgt), Some(vis)),
                    None => (None, None, None),
                }
            } else {
                (None, None, None)
            };

            let rt: ID2D1RenderTarget = d2d_ctx.cast()?;
            let brush = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let stroke_round: ID2D1StrokeStyle = d2d_factory.CreateStrokeStyle(&stroke_props, None)?.into();
            let corner_spandrel = build_unit_corner_spandrel(&d2d_factory)?;
            let velum_logo_body = build_velum_logo_body(&d2d_factory)?;
            let github_mark = build_github_mark(&d2d_factory)?;
            let youtube_play = build_unit_youtube_play(&d2d_factory)?;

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
        self.fade_brushes.borrow_mut().clear();
        self.transform_stack.borrow_mut().clear();
        self.device_generation = self.device_generation.wrapping_add(1);
        true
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
                let _ = self.d3d_device.GetDeviceRemovedReason();
                self.recreate();
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                return;
            }
            let hr_pres = self.swapchain.Present(0, DXGI_PRESENT(0));
            if hr_pres == DXGI_ERROR_DEVICE_REMOVED || hr_pres == DXGI_ERROR_DEVICE_RESET {
                let _ = self.d3d_device.GetDeviceRemovedReason();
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
                    scaler
                        .Initialize(
                            &frame,
                            dst_w,
                            dst_h,
                            windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant,
                        )
                        .ok()?;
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

    pub fn create_bitmap_from_hbitmap(&self, hbmp: HBITMAP) -> Option<ID2D1Bitmap1> {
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
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return None;
            }
            let res = GetDIBits(
                hdc,
                hbmp,
                0,
                h as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(hdc);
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
                        width: w as u32,
                        height: h as u32,
                    },
                    Some(pixels.as_ptr() as *const _),
                    (w as u32) * 4,
                    &props,
                )
                .ok()
        }
    }

    pub fn create_bitmap_from_hicon(&self, hicon: HICON) -> Option<ID2D1Bitmap1> {
        unsafe {
            let wic_bmp = self.wic.CreateBitmapFromHICON(hicon).ok()?;
            let converter = self.wic.CreateFormatConverter().ok()?;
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

            if w >= 128 && h >= 128 {
                let stride = w * 4;
                let mut pixels = vec![0u8; (stride * h) as usize];
                if converter.CopyPixels(std::ptr::null(), stride, &mut pixels).is_ok() {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    if let Some((cropped, side)) = crop_jumbo_corner_icon(&pixels, w, h) {
                        return self
                            .d2d_ctx
                            .CreateBitmap(
                                D2D_SIZE_U { width: side, height: side },
                                Some(cropped.as_ptr() as *const _),
                                side * 4,
                                &props,
                            )
                            .ok();
                    }
                    return self
                        .d2d_ctx
                        .CreateBitmap(
                            D2D_SIZE_U { width: w, height: h },
                            Some(pixels.as_ptr() as *const _),
                            stride,
                            &props,
                        )
                        .ok();
                }
            }

            self.d2d_ctx.CreateBitmapFromWicBitmap(&converter, None).ok()
        }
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

pub(crate) fn crop_jumbo_corner_icon(pixels: &[u8], w: u32, h: u32) -> Option<(Vec<u8>, u32)> {
    let stride = (w as usize) * 4;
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
                found = true;
                if x < min_x { min_x = x; }
                if y < min_y { min_y = y; }
                if x > max_x { max_x = x; }
                if y > max_y { max_y = y; }
            }
        }
    }

    if !found || min_x >= w / 6 || min_y >= h / 6 || max_x >= w / 2 || max_y >= h / 2 {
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

fn create_persistent_dcomp(
    hwnd: HWND,
) -> Option<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> {
    unsafe {
        let dcomp_device: IDCompositionDevice =
            DCompositionCreateDevice(None::<&IDXGIDevice>).ok()?;
        let dcomp_target = dcomp_device.CreateTargetForHwnd(hwnd, true).ok()?;
        let dcomp_visual = dcomp_device.CreateVisual().ok()?;
        dcomp_target.SetRoot(&dcomp_visual).ok()?;
        Some((dcomp_device, dcomp_target, dcomp_visual))
    }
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
}
