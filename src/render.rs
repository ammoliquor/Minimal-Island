//! Direct2D drawing into a composition swap chain, shown through DirectComposition.
//! The window has no redirection bitmap, so transparent pixels cost nothing and the GPU does the compositing.
//! Nothing is drawn while the island is idle.

use std::cell::Cell;

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

pub type Color = [f32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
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
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

pub struct Fonts {
    pub body: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_right: IDWriteTextFormat,
    pub compact: IDWriteTextFormat,
    pub wrap: IDWriteTextFormat,
    pub mono_wrap: IDWriteTextFormat,
    /// Tiny bold digits inside the usage ring.
    pub ring: IDWriteTextFormat,
    /// Bold display type for titles and names.
    pub heading: IDWriteTextFormat,
    pub heading_right: IDWriteTextFormat,
    /// Semi-bold labels ("Claude usage", button text).
    pub label: IDWriteTextFormat,
    pub label_center: IDWriteTextFormat,
    /// Bold, centered: keep-awake chips.
    pub chip: IDWriteTextFormat,
    /// Shortcut tile captions.
    pub tile: IDWriteTextFormat,
    /// Large centered symbol (the ∞ chip).
    pub symbol: IDWriteTextFormat,
}

pub struct Image {
    brush: ID2D1BitmapBrush,
    w: f32,
    h: f32,
    /// The picture's most vivid colour (straight RGB), used to tint the glass.
    pub accent: Color,
}

/// A gradient stop: position (0..1) and colour.
pub type Stop = (f32, Color);

pub struct Renderer {
    _d3d: ID3D11Device,
    factory: ID2D1Factory1,
    dc: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    wic: IWICImagingFactory,
    pub fonts: Fonts,
    alpha: Cell<f32>,
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        unsafe {
            let d3d = create_d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create_d3d(D3D_DRIVER_TYPE_WARP))?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            dxgi.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;

            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&D2D1_FACTORY_OPTIONS::default()))?;
            let dc = factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = dxgi_factory.CreateSwapChainForComposition(&d3d, &desc, None)?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;

            let surface: IDXGISurface = swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            dc.SetTarget(&bmp);
            dc.SetDpi(dpi, dpi);

            let brush = dc.CreateSolidColorBrush(&color([1.0, 1.0, 1.0, 1.0]), None)?;
            let round = ID2D1Factory::CreateStrokeStyle(&factory,
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let fonts = create_fonts()?;
            Ok(Renderer { _d3d: d3d, factory, dc, swap, dcomp, _target: target, visual, brush, round, wic, fonts, alpha: Cell::new(1.0) })
        }
    }

    pub fn begin(&self) {
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&color([0.0, 0.0, 0.0, 0.0])));
        }
    }

    /// Ends the frame and presents it. An error means the device was lost: build a new Renderer.
    pub fn end(&self) -> Result<()> {
        unsafe {
            self.dc.EndDraw(None, None)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Moves the drawn picture inside the window (the window only covers the island itself).
    pub fn set_offset(&self, x: f32, y: f32) -> Result<()> {
        unsafe {
            self.visual.SetOffsetX2(x)?;
            self.visual.SetOffsetY2(y)?;
            self.dcomp.Commit()
        }
    }

    /// Opacity applied to everything drawn after this call.
    pub fn set_alpha(&self, a: f32) {
        self.alpha.set(a.clamp(0.0, 1.0));
    }

    fn with_color(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color([c[0], c[1], c[2], c[3] * self.alpha.get()])) };
        &self.brush
    }

    pub fn push_clip(&self, r: Rect) {
        unsafe { self.dc.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }

    pub fn pop_clip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() }
    }

    pub fn fill_rrect(&self, r: Rect, radius: f32, c: Color) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.dc.FillRoundedRectangle(&rr, self.with_color(c)) }
    }

    pub fn stroke_rrect(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.dc.DrawRoundedRectangle(&rr, self.with_color(c), width, None) }
    }

    pub fn circle(&self, cx: f32, cy: f32, r: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r };
        unsafe { self.dc.FillEllipse(&e, self.with_color(c)) }
    }

    /// Ring outline.
    pub fn ring(&self, cx: f32, cy: f32, r: f32, width: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r };
        unsafe { self.dc.DrawEllipse(&e, self.with_color(c), width, None) }
    }

    /// Arc from 12 o'clock, clockwise, covering `frac` (0..1) of the circle, with round ends.
    pub fn arc(&self, cx: f32, cy: f32, r: f32, frac: f32, width: f32, c: Color) {
        let frac = frac.clamp(0.0, 1.0);
        if frac <= 0.002 {
            return;
        }
        if frac >= 0.998 {
            self.ring(cx, cy, r, width, c);
            return;
        }
        self.arc_deg(cx, cy, r, 0.0, frac * 360.0, width, c);
    }

    /// Arc starting `start` degrees clockwise from 12 o'clock and sweeping `sweep` degrees clockwise.
    pub fn arc_deg(&self, cx: f32, cy: f32, r: f32, start: f32, sweep: f32, width: f32, c: Color) {
        let at = |deg: f32| {
            let a = deg.to_radians();
            pt(cx + r * a.sin(), cy - r * a.cos())
        };
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(at(start), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: at(start + sweep),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if sweep > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.dc.DrawGeometry(&geo, self.with_color(c), width, &self.round);
            }
        }
    }

    /// Connected line segments with round caps and joins (icons).
    pub fn polyline(&self, pts: &[(f32, f32)], width: f32, c: Color) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            for p in &pts[1..] {
                sink.AddLine(pt(p.0, p.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.dc.DrawGeometry(&geo, self.with_color(c), width, &self.round);
            }
        }
    }

    fn stops(&self, stops: &[Stop]) -> Option<ID2D1GradientStopCollection> {
        let a = self.alpha.get();
        let v: Vec<D2D1_GRADIENT_STOP> =
            stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: color([c[0], c[1], c[2], c[3] * a]) }).collect();
        unsafe { ID2D1RenderTarget::CreateGradientStopCollection(&self.dc, &v, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok() }
    }

    fn linear(&self, p0: (f32, f32), p1: (f32, f32), stops: &[Stop]) -> Option<ID2D1LinearGradientBrush> {
        let coll = self.stops(stops)?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(p0.0, p0.1), endPoint: pt(p1.0, p1.1) };
        unsafe { self.dc.CreateLinearGradientBrush(&props, None, &coll).ok() }
    }

    fn radial(&self, cx: f32, cy: f32, rx: f32, ry: f32, stops: &[Stop]) -> Option<ID2D1RadialGradientBrush> {
        let coll = self.stops(stops)?;
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: pt(cx, cy),
            gradientOriginOffset: pt(0.0, 0.0),
            radiusX: rx.max(0.01),
            radiusY: ry.max(0.01),
        };
        unsafe { self.dc.CreateRadialGradientBrush(&props, None, &coll).ok() }
    }

    /// Rounded rectangle filled with a linear gradient running from `p0` to `p1`.
    pub fn fill_rrect_linear(&self, r: Rect, radius: f32, p0: (f32, f32), p1: (f32, f32), stops: &[Stop]) {
        let Some(b) = self.linear(p0, p1, stops) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.dc.FillRoundedRectangle(&rr, &b) }
    }

    /// Rounded rectangle outline drawn with a linear gradient.
    pub fn stroke_rrect_linear(&self, r: Rect, radius: f32, width: f32, p0: (f32, f32), p1: (f32, f32), stops: &[Stop]) {
        let Some(b) = self.linear(p0, p1, stops) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.dc.DrawRoundedRectangle(&rr, &b, width, None) }
    }

    /// Rounded rectangle filled with an elliptical radial gradient (soft glows, ripples), clipped to its shape.
    pub fn fill_rrect_radial(&self, r: Rect, radius: f32, center: (f32, f32), rx: f32, ry: f32, stops: &[Stop]) {
        let Some(b) = self.radial(center.0, center.1, rx, ry, stops) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.dc.FillRoundedRectangle(&rr, &b) }
    }

    /// Circle filled with a linear gradient from `p0` to `p1`.
    pub fn circle_linear(&self, cx: f32, cy: f32, r: f32, p0: (f32, f32), p1: (f32, f32), stops: &[Stop]) {
        let Some(b) = self.linear(p0, p1, stops) else { return };
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: r, radiusY: r };
        unsafe { self.dc.FillEllipse(&e, &b) }
    }

    /// Soft glow or shadow around a rounded rectangle: `c` fading out over `spread` DIPs.
    pub fn glow(&self, r: Rect, radius: f32, spread: f32, c: Color) {
        const STEPS: usize = 6;
        for i in (1..=STEPS).rev() {
            let k = i as f32 / STEPS as f32;
            let e = spread * k;
            let a = c[3] * (1.0 - k).powf(1.6) * 0.55 + c[3] * 0.06;
            self.fill_rrect(Rect::new(r.x - e, r.y - e, r.w + 2.0 * e, r.h + 2.0 * e), radius + e, [c[0], c[1], c[2], a / 1.4]);
        }
    }

    pub fn polygon(&self, pts: &[(f32, f32)], c: Color) {
        if pts.len() < 3 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for p in &pts[1..] {
                sink.AddLine(pt(p.0, p.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.dc.FillGeometry(&geo, self.with_color(c), None);
            }
        }
    }

    pub fn text(&self, s: &str, r: Rect, f: &IDWriteTextFormat, c: Color) {
        if s.is_empty() {
            return;
        }
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.dc.DrawText(
                &w,
                f,
                &r.d2d(),
                self.with_color(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        }
    }

    /// Decodes an image (album art) for drawing.
    pub fn decode(&self, bytes: &[u8]) -> Result<Image> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let decoder = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
            let frame = decoder.GetFrame(0)?;
            let conv = self.wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
            let bmp = self.dc.CreateBitmapFromWicBitmap(&conv, None)?;
            let size = bmp.GetSize();
            let brush = self.dc.CreateBitmapBrush(&bmp, None, None)?;
            brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
            let accent = self.accent_of(&conv).unwrap_or([0.55, 0.36, 0.85, 1.0]);
            Ok(Image { brush: brush.into(), w: size.width.max(1.0), h: size.height.max(1.0), accent })
        }
    }

    /// The most vivid colour of a picture: shrink it to 16×16 and average the pixels weighted by how colourful
    /// and bright they are.
    fn accent_of(&self, src: &IWICFormatConverter) -> Result<Color> {
        const N: u32 = 16;
        let mut px = vec![0u8; (N * N * 4) as usize];
        unsafe {
            let scaler = self.wic.CreateBitmapScaler()?;
            scaler.Initialize(src, N, N, WICBitmapInterpolationModeFant)?;
            scaler.CopyPixels(std::ptr::null(), N * 4, &mut px)?;
        }
        let (mut sr, mut sg, mut sb, mut sw) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for p in px.chunks_exact(4) {
            let (b, g, r, a) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0);
            if a < 0.5 {
                continue;
            }
            let (r, g, b) = (r / a, g / a, b / a);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
            let w = sat * sat * max * if max > 0.12 { 1.0 } else { 0.1 } + 0.004;
            sr += r * w;
            sg += g * w;
            sb += b * w;
            sw += w;
        }
        if sw <= 0.0 {
            return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
        }
        Ok([sr / sw, sg / sw, sb / sw, 1.0])
    }

    /// Draws an image filling `r` (cropped to cover), with rounded corners.
    pub fn image(&self, img: &Image, r: Rect, radius: f32) {
        let s = (r.w / img.w).max(r.h / img.h);
        let ox = r.x + (r.w - img.w * s) / 2.0;
        let oy = r.y + (r.h - img.h * s) / 2.0;
        unsafe {
            img.brush.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: ox, M32: oy });
            img.brush.SetOpacity(self.alpha.get());
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            self.dc.FillRoundedRectangle(&rr, &img.brush);
        }
    }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }
}

fn create_d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))
}

fn create_fonts() -> Result<Fonts> {
    unsafe {
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let ui = w!("Segoe UI Variable Text");
        let mono = w!("Cascadia Mono");
        let display = w!("Segoe UI Variable Display");
        let bold = DWRITE_FONT_WEIGHT_BOLD;
        let semi = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        let right = DWRITE_TEXT_ALIGNMENT_TRAILING;
        let mid = DWRITE_TEXT_ALIGNMENT_CENTER;
        Ok(Fonts {
            body: format(&dw, ui, 13.0, normal, left, false)?,
            small: format(&dw, ui, 11.5, normal, left, false)?,
            small_right: format(&dw, ui, 11.5, normal, right, false)?,
            compact: format(&dw, ui, 12.5, semi, left, false)?,
            wrap: format(&dw, ui, 12.0, normal, left, true)?,
            mono_wrap: format(&dw, mono, 11.5, normal, left, true)?,
            ring: format(&dw, ui, 10.5, DWRITE_FONT_WEIGHT_BOLD, mid, false)?,
            heading: format(&dw, display, 15.5, bold, left, false)?,
            heading_right: format(&dw, display, 15.5, bold, right, false)?,
            label: format(&dw, display, 14.0, semi, left, false)?,
            label_center: format(&dw, display, 13.5, semi, mid, false)?,
            chip: format(&dw, display, 13.5, bold, mid, false)?,
            tile: format(&dw, ui, 12.0, normal, mid, false)?,
            symbol: format(&dw, display, 20.0, bold, mid, false)?,
        })
    }
}

unsafe fn format(
    dw: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
    wrap: bool,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
        f.SetTextAlignment(align)?;
        if wrap {
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
        } else {
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        f.SetTrimming(&trim, &sign)?;
        Ok(f)
    }
}
