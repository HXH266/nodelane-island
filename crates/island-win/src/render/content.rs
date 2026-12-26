mod ring;

mod canvas;
mod controls;
#[cfg(test)]
mod tests;

use super::{
    Stats, created,
    text::{Face, SpanStyle, TextLayouts, span_hits, visible_hit},
};
use island_core::{
    DrawCommand, TextMeasurer,
    activity::HOST_ALERT_CHANNEL,
    arbiter::Owner,
    geometry::Point,
    layout::{Paint, SCROLL_GUTTER, segmented_cell},
    scene::{MAX_CLUSTER_BLOBS, MenuSnapshot},
    theme::{
        Theme,
        controls::{Controls, Surface},
        palette::{Role, SurfaceId, Usage},
    },
    view::{
        Color, DecodedImage, ImageFit, Rect, Ring, ScrollMode, Series, SeriesKind, Size, Text,
        TextReveal, TextScroll, TextSpan, TextStyle,
    },
};
use std::{
    cell::OnceCell,
    collections::HashMap,
    f32::consts::TAU,
    io::{Cursor, Write},
    mem::ManuallyDrop,
    sync::{Arc, Weak},
};
use windows::{
    Win32::{
        Foundation::E_INVALIDARG,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D11::*,
            DirectWrite::{DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_RANGE, IDWriteTextLayout1},
            Dxgi::{Common::*, IDXGIResource1},
        },
    },
    core::{Interface, Result},
};
use windows_numerics::{Matrix3x2, Vector2};

fn color(c: Color, opacity: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(c.r) / 255.,
        g: f32::from(c.g) / 255.,
        b: f32::from(c.b) / 255.,
        a: f32::from(c.a) / 255. * opacity,
    }
}

fn blend(from: Color, to: Color, t: f32, opacity: f32) -> D2D1_COLOR_F {
    // 两个端点先各自解析，透明度在插值后只乘一次；中间色不再参与换色。
    let [a, b] = [from, to].map(|v| color(v, 1.));
    let mix = |x: f32, y: f32| x + (y - x) * t;
    D2D1_COLOR_F {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: mix(a.a, b.a) * opacity,
    }
}

fn wash(theme: Option<&Theme>, surface: SurfaceId, state: Color) -> Color {
    if surface == SurfaceId::Root && theme.is_none_or(|t| t.palette.is_none()) {
        return state.resolve(theme, Usage::Fill);
    }
    // 浅底上的轨道和反馈也要可见。沿用内置透明度，取所在底面的前景色。
    let ink = Color::on_surface(surface).resolve(theme, Usage::Text);
    ink.with_alpha(f32::from(ink.a) * f32::from(state.a) / (255. * 255.))
}

fn backdrop(theme: Option<&Theme>) -> Color {
    match theme {
        Some(t) if t.palette.is_some() => t.base(),
        _ => Color::ISLAND_BG.resolve(theme, Usage::Fill),
    }
}

fn button_tints(theme: Option<&Theme>, accent: Color, primary: bool) -> [Color; 3] {
    // 自适应先解析强调色再乘各态透明度；旧主题的键是已经衰减过的三种 RGBA。
    let adaptive = theme.is_some_and(|t| t.palette.is_some());
    let a = if adaptive {
        accent.resolve(theme, Usage::Fill)
    } else {
        accent
    };
    let (idle, hover, pressed) = if primary {
        let alpha = f32::from(a.a) / 255.;
        (a.with_alpha(0.92 * alpha), a, a.with_alpha(0.80 * alpha))
    } else {
        a.accent_button_tints()
    };
    [idle, hover, pressed].map(|v| {
        if adaptive {
            v
        } else {
            v.resolve(theme, Usage::Fill)
        }
    })
}

fn rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}
fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect(r),
        radiusX: radius,
        radiusY: radius,
    }
}

/// 菜单静止时，四边的单像素描边都对齐输入窗首末命中的像素。
fn snapped_menu_panel(menu: &MenuSnapshot<'_>, dpi: f32) -> Rect {
    let c = MenuSnapshot { scale: 1., ..*menu }.hit_contour();
    let bounds = c.rect();
    let mut left = (bounds.x * dpi).floor();
    let mut right = (bounds.right() * dpi).ceil();
    let mut top = (bounds.y * dpi).floor();
    let mut bottom = (bounds.bottom() * dpi).ceil();
    // 半像素临界处，反推端点再取整会与命中判定相差一列；两轴都采样像素中心的 SDF。
    let center = |pixel: f32| (pixel + 0.5) / dpi;
    if c.sdf(Point::new(center(left), c.center.y)) > 0. {
        left += 1.;
    }
    if c.sdf(Point::new(center(right - 1.), c.center.y)) > 0. {
        right -= 1.;
    }
    if c.sdf(Point::new(c.center.x, center(top))) > 0. {
        top += 1.;
    }
    if c.sdf(Point::new(c.center.x, center(bottom - 1.))) > 0. {
        bottom -= 1.;
    }
    Rect::new(
        (left - menu.bounds.x * dpi) / dpi,
        (top - menu.bounds.y * dpi) / dpi,
        (right - left).max(0.) / dpi,
        (bottom - top).max(0.) / dpi,
    )
}
fn props(scale: f32, options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: scale * 96.,
        dpiY: scale * 96.,
        bitmapOptions: options,
        ..Default::default()
    }
}

pub(super) struct Layers {
    views: [Option<ID3D11ShaderResourceView>; 2 * MAX_CLUSTER_BLOBS],
    pub count: u32,
    // 每个分量共用一张前景，每个 Blob 至多一张背景。换桶只重建 GPU 资源。
    pub(super) targets: [Option<ID2D1Bitmap1>; 2 * MAX_CLUSTER_BLOBS],
    pub(super) scratch: OnceCell<ID2D1Bitmap1>,
}

impl Layers {
    pub fn view(&self, count: u32) -> &ID3D11ShaderResourceView {
        self.views[count as usize - 1]
            .as_ref()
            .expect("本帧有效层数不超过已分配容量")
    }

    pub(super) fn scratch(&self, dc: &ID2D1DeviceContext) -> Result<&ID2D1Bitmap1> {
        // 普通文字与图形直接画到内容层。只有模糊过渡和离屏预览合成需要第二张整桶位图。
        if let Some(bitmap) = self.scratch.get() {
            return Ok(bitmap);
        }
        // SAFETY: 当前内容层与临时位图共用同一设备、像素尺寸和 DPI，均仅在绘制线程访问。
        let bitmap = unsafe {
            let target = self.target(0);
            let (mut x, mut y) = (0., 0.);
            target.GetDpi(&mut x, &mut y);
            dc.CreateBitmap(
                target.GetPixelSize(),
                None,
                0,
                &props(x / 96., D2D1_BITMAP_OPTIONS_TARGET),
            )?
        };
        Ok(self.scratch.get_or_init(|| bitmap))
    }

    pub fn target(&self, layer: usize) -> &ID2D1Bitmap1 {
        self.targets[layer]
            .as_ref()
            .expect("纹理数组已包含所需的前景和背景")
    }

    pub fn new(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        (width, height): (u32, u32),
        count: u32,
        scale: f32,
    ) -> Result<Self> {
        // SAFETY: Each array slice is a distinct target of the same DXGI device.
        // The D3D view is unbound while D2D writes, including when a pooled chain resizes.
        unsafe {
            let texture = created(|out| {
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: count,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(out),
                )
            })?;
            let resource: IDXGIResource1 = texture.cast()?;
            let mut views = [const { None }; 2 * MAX_CLUSTER_BLOBS];
            let mut targets = [const { None }; 2 * MAX_CLUSTER_BLOBS];
            for (i, target) in targets[..count as usize].iter_mut().enumerate() {
                // 表面可能从多层簇变成单层菜单。预建各有效层数的视图，复用时不暴露旧切片。
                let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    ViewDimension:
                        windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                            MipLevels: 1,
                            ArraySize: i as u32 + 1,
                            ..Default::default()
                        },
                    },
                };
                views[i] = Some(created(|out| {
                    device.CreateShaderResourceView(&texture, Some(&desc), Some(out))
                })?);
                *target = Some(dc.CreateBitmapFromDxgiSurface(
                    &resource.CreateSubresourceSurface(i as u32)?,
                    Some(&props(
                        scale,
                        D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    )),
                )?);
            }
            Ok(Self {
                views,
                count,
                targets,
                scratch: OnceCell::new(),
            })
        }
    }
}

struct CachedImage {
    source: Weak<DecodedImage>,
    bitmap: ID2D1Bitmap1,
}

#[derive(Clone, Copy)]
struct Region {
    rect: Rect,
    page: Option<Rect>,
    mask: Option<Rect>,
    blur: f32,
}

pub(super) struct TextInk {
    brushes: Vec<ID2D1SolidColorBrush>,
    highlights: Vec<(Rect, Option<Color>)>,
    colors: [Color; 2],
    sweeps: Vec<Sweep>,
}

struct Sweep {
    span: usize,
    width: f32,
    runs: Vec<SweepRun>,
}

struct SweepRun {
    brush: ID2D1LinearGradientBrush,
    start: f32,
    direction: f32,
    width: f32,
    height: f32,
}

impl TextInk {
    pub(super) fn matches(&self, colors: Option<[Color; 2]>) -> bool {
        self.sweeps.is_empty() || colors.is_none_or(|pair| pair == self.colors)
    }

    fn stops(
        dc: &ID2D1DeviceContext,
        fill: Color,
        base: Color,
    ) -> Result<ID2D1GradientStopCollection1> {
        // 两枚同位置色标形成硬边，整段只栅格化一次，半透明笔画不会叠色。
        // SAFETY: 创建时复制色标，画刷和色标集合使用同一设备。
        unsafe {
            dc.CreateGradientStopCollection(
                &[fill, base].map(|c| D2D1_GRADIENT_STOP {
                    position: 0.5,
                    color: color(c, 1.),
                }),
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )
        }
    }

    fn new(
        dc: &ID2D1DeviceContext,
        layout: &IDWriteTextLayout1,
        size: Size,
        spans: &[TextSpan],
        colors: [Color; 2],
        layouts: &TextLayouts,
    ) -> Result<Self> {
        let mut brushes = Vec::new();
        let mut highlights = Vec::new();
        let mut sweeps = Vec::new();
        let mut stops = None;
        let [foreground, fill] = colors;
        let mut hits = vec![DWRITE_HIT_TEST_METRICS::default(); 4];
        // SAFETY: 画刷和绘制上下文同属当前设备，只为此组片段的独占排版绑定一次。
        unsafe {
            for (index, span) in spans.iter().enumerate() {
                let tint = span.color.map(|c| layouts.tint(c, Usage::Text));
                let mut brush = None;
                let mut runs = Vec::new();
                let mut width = 0.;
                let hits = span_hits(layout, size, span, &mut hits)?;
                for h in hits {
                    if !visible_hit(h) {
                        continue;
                    }
                    let (x, y, w, height) = (h.left, h.top, h.width, h.height);
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: h.textPosition,
                        length: h.length,
                    };
                    if span.progress.is_some() {
                        let base = tint.unwrap_or(foreground);
                        let palette = match &stops {
                            Some((prev, palette)) if *prev == base => palette,
                            _ => &stops.insert((base, Self::stops(dc, fill, base)?)).1,
                        };
                        let (start, direction) = if h.bidiLevel % 2 != 0 {
                            (x + w, -1.)
                        } else {
                            (x, 1.)
                        };
                        let brush = dc.CreateLinearGradientBrush(
                            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                                startPoint: Vector2::new(-direction, 0.),
                                endPoint: Vector2::new(direction, 0.),
                            },
                            None,
                            palette,
                        )?;
                        layout.SetDrawingEffect(&brush, range)?;
                        width += w;
                        runs.push(SweepRun {
                            brush,
                            start,
                            direction,
                            width: w,
                            height,
                        });
                    } else if let Some(c) = tint {
                        let ink = match &brush {
                            Some(ink) => ink,
                            None => brush.insert(dc.CreateSolidColorBrush(&color(c, 1.), None)?),
                        };
                        layout.SetDrawingEffect(ink, range)?;
                    }
                    if span.highlight {
                        highlights.push((Rect::new(x, y, w, height), tint));
                    }
                }
                brushes.extend(brush);
                if !runs.is_empty() {
                    sweeps.push(Sweep {
                        span: index,
                        width,
                        runs,
                    });
                }
            }
        }
        Ok(Self {
            brushes,
            highlights,
            colors,
            sweeps,
        })
    }

    fn prepare(&self, text: &Text, c: &DrawCommand<'_>, origin: Vector2) {
        // SAFETY: 排版持有同设备的画刷；每次绘制（包括循环副本）都按本次原点更新。
        unsafe {
            for brush in &self.brushes {
                brush.SetOpacity(c.opacity);
            }
            for sweep in &self.sweeps {
                let progress = text.spans[sweep.span]
                    .progress
                    .expect("缓存键包含片段是否绑定进度")
                    .sample(c.now);
                let full = progress >= 1. || (text.reveal == TextReveal::Step && progress > 0.);
                let mut remaining = progress * sweep.width;
                for run in &sweep.runs {
                    // 两端把硬边移到字形外，连同越过字宽边界的笔画一起着色或还原。
                    let distance = if full || remaining >= run.width {
                        run.width + run.height
                    } else if remaining <= 0. {
                        -run.height
                    } else {
                        remaining
                    };
                    let x = origin.X + run.start + run.direction * distance;
                    run.brush.SetTransform(&Matrix3x2::translation(x, 0.));
                    run.brush.SetOpacity(c.opacity);
                    remaining -= run.width;
                }
            }
        }
    }
}

pub(super) struct Painter {
    pub dc: ID2D1DeviceContext,
    pub(super) editor: Option<super::editor::EditorPixels>,
    solid: ID2D1SolidColorBrush,
    image: ID2D1BitmapBrush1,
    images: HashMap<(u64, u32, u32), CachedImage>,
    canvas_cache: canvas::Cache,
    control_cache: controls::Cache,
    semicircle: ID2D1Geometry,
    mask_layers: [ID2D1Layer; 2],
    ring_paths: [[Option<ID2D1PathGeometry>; Ring::MAX_SEGMENTS as usize]; 2],
    blur: ID2D1Effect,
    fade: [ID2D1BitmapBrush1; 2],
    layouts: TextLayouts,
}

impl Painter {
    pub fn new(device: &ID2D1Device, layouts: TextLayouts, scale: f32) -> Result<Self> {
        layouts.discard_inks();
        // SAFETY: Resources share the UI thread's D2D device context.
        unsafe {
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetDpi(96. * scale, 96. * scale);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let solid = dc.CreateSolidColorBrush(&color(Color::TEXT_PRIMARY, 1.), None)?;
            let image = dc.CreateBitmapBrush(
                None,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    ..Default::default()
                }),
                None,
            )?;
            let semicircle = dc
                .GetFactory()?
                .CreateRectangleGeometry(&D2D_RECT_F {
                    left: -1.,
                    top: -1.,
                    right: 1.,
                    bottom: 0.,
                })?
                .cast()?;
            let mask_layers = [dc.CreateLayer(None)?, dc.CreateLayer(None)?];
            let blur = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            // 只需在透明和不透明之间线性插值。两端钳制，避免短渐变经二次过滤后压暗窗内笔画。
            let ramp = dc.CreateBitmap(
                D2D_SIZE_U {
                    width: 1,
                    height: 2,
                },
                Some([0u32, u32::MAX].as_ptr().cast()),
                4,
                &props(1., D2D1_BITMAP_OPTIONS_NONE),
            )?;
            let brush = || {
                dc.CreateBitmapBrush(
                    &ramp,
                    Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                        ..Default::default()
                    }),
                    None,
                )
            };
            Ok(Self {
                solid,
                editor: None,
                image,
                images: HashMap::new(),
                canvas_cache: canvas::Cache::default(),
                control_cache: controls::Cache::default(),
                semicircle,
                mask_layers,
                ring_paths: [const { [const { None }; Ring::MAX_SEGMENTS as usize] }; 2],
                blur,
                fade: [brush()?, brush()?],
                dc,
                layouts,
            })
        }
    }

    // 只接收已按用途解析的颜色；同一画刷可复用在多段文字或多根柱上。
    fn ink(&self, c: Color, alpha: f32) -> &ID2D1SolidColorBrush {
        self.brush(color(c, alpha))
    }

    fn brush(&self, tint: D2D1_COLOR_F) -> &ID2D1SolidColorBrush {
        // SAFETY: Draw calls snapshot the brush properties on this context.
        unsafe { self.solid.SetColor(&tint) }
        &self.solid
    }

    // 按钮底、开关和滑块背轨共用三态反馈，切换中途从当前采样续接。
    fn surface(&self, accent: Option<Color>, c: &DrawCommand<'_>) -> &ID2D1SolidColorBrush {
        let theme = self.layouts.theme();
        let [idle, hover, pressed] = match accent {
            Some(a) => {
                // 宿主 Alert 主操作用实色胶囊。
                let primary =
                    matches!(c.owner, Owner::Alert(id) if id.plugin.as_ref() == HOST_ALERT_CHANNEL);
                button_tints(theme.as_deref(), a, primary)
            }
            None => [
                Color::SURFACE_SUBTLE,
                Color::SURFACE_HOVER,
                Color::SURFACE_PRESSED,
            ]
            .map(|v| wash(theme.as_deref(), c.accent.surface, v)),
        };
        let t = c.button_feedback;
        let (from, to, f) = if t <= 1. {
            (idle, hover, t)
        } else {
            (hover, pressed, t - 1.)
        };
        let opacity = c.opacity * (1. + c.button_state.min(0.));
        self.brush(blend(from, to, f, opacity))
    }

    fn prepare_image(&mut self, src: &Arc<DecodedImage>) -> Result<()> {
        let key = (src.source_hash, src.width, src.height);
        if let Some(hit) = self.images.get_mut(&key) {
            if hit.source.strong_count() == 0 {
                hit.source = Arc::downgrade(src);
            }
        } else {
            let pitch = src.width.checked_mul(4).ok_or(E_INVALIDARG)?;
            if pitch == 0
                || src.height == 0
                || (pitch as usize).checked_mul(src.height as usize) != Some(src.bgra.len())
            {
                return Err(E_INVALIDARG.into());
            }
            // SAFETY: The validated premultiplied BGRA slice spans pitch × height bytes.
            let bitmap = unsafe {
                self.dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: src.width,
                        height: src.height,
                    },
                    Some(src.bgra.as_ptr().cast()),
                    pitch,
                    &props(1., D2D1_BITMAP_OPTIONS_NONE),
                )?
            };
            self.images.insert(
                key,
                CachedImage {
                    source: Arc::downgrade(src),
                    bitmap,
                },
            );
        }
        // SAFETY: The bitmap brush retains the cached bitmap for this draw.
        unsafe {
            self.image.SetBitmap(&self.images[&key].bitmap);
        }
        Ok(())
    }

    pub fn prune_caches(&mut self) {
        self.images.retain(|_, i| i.source.strong_count() > 0);
        self.canvas_cache.prune();
        self.control_cache.prune();
    }

    pub fn segment(&self, mut r: Rect, color: Color, alpha: f32, origin: (f32, f32)) {
        r.x -= origin.0;
        r.y -= origin.1;
        // SAFETY: 簇的内容层已绑定，当前位于 BeginDraw 和 EndDraw 之间。
        unsafe {
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.FillRoundedRectangle(
                &rounded(r, r.width.min(r.height) * 0.5),
                self.ink(self.layouts.tint(color, Usage::Decoration), alpha),
            );
        }
    }

    pub fn menu(&self, menu: &MenuSnapshot<'_>, origin: (f32, f32), dpi: f32) -> Result<()> {
        let theme = self.layouts.theme();
        let theme = theme.as_deref();
        let style = Controls::get(theme).menu;
        let control =
            |value: Option<Color>, default| value.map_or(default, |c| self.layouts.control(c));
        let (background, border) = match theme {
            Some(t) if t.palette.is_some() => (
                t.base(),
                Color::semantic(Role::Divider).resolve(theme, Usage::Stroke),
            ),
            _ => (
                Color::rgba(0x1414_16F2).themed(theme),
                Color::rgba(0xFFFF_FF1F).themed(theme),
            ),
        };
        let foreground = control(
            style.foreground,
            Color::semantic(Role::Primary).resolve(theme, Usage::Text),
        );
        let bounds = menu.bounds;
        let scale = menu.scale;
        let panel = snapped_menu_panel(menu, dpi);
        let x = bounds.x - origin.0 / dpi + (1. - scale) * bounds.width * 0.5;
        let y = bounds.y - origin.1 / dpi + (1. - scale) * bounds.height * 0.5;
        let transform = Matrix3x2::scale(scale, scale);
        // SAFETY: Geometry and text share one center-scaled DIP transform. The menu
        // target is transparent and uses the context's grayscale text antialiasing.
        unsafe {
            self.dc
                .SetTransform(&(transform * Matrix3x2::translation(x, y)));
            self.dc.FillRoundedRectangle(
                &rounded(panel, menu.radius),
                self.ink(control(style.background, background), 1.),
            );
            // 默认保持单像素；显式描边以 DIP 为单位随菜单一起缩放。
            let width = style
                .border_width
                .unwrap_or(1. / (dpi * scale))
                .min(panel.width)
                .min(panel.height);
            if width > 0. {
                let inset = width * 0.5;
                self.dc.DrawRoundedRectangle(
                    &rounded(panel.outset(-inset), (menu.radius - inset).max(0.)),
                    self.ink(control(style.border, border), 1.),
                    width,
                    None,
                );
            }
            // 将平移折回行原点，缩放时也让 DirectWrite 按物理像素对齐基线。
            self.dc.SetTransform(&transform);
            for (index, label) in menu.labels.iter().enumerate() {
                let mut row = menu.row_rect(index);
                row.x += x / scale - bounds.x;
                row.y += y / scale - bounds.y;
                let pressed = menu.pressed == Some(index);
                if pressed || menu.selected == Some(index) {
                    let (custom, default) = if pressed {
                        (style.pressed, Color::SURFACE_PRESSED)
                    } else {
                        (style.hover, Color::SURFACE_HOVER)
                    };
                    let fill = control(custom, wash(theme, SurfaceId::Root, default));
                    self.dc
                        .FillRoundedRectangle(&rounded(row, menu.row_radius()), self.ink(fill, 1.));
                }
                let (layout, size) = self.layouts.layout(
                    label,
                    Face::text(TextStyle::Subtitle),
                    (row.width - 2. * menu.padding).max(0.),
                    1,
                )?;
                self.dc.DrawTextLayout(
                    Vector2::new(row.x + menu.padding, row.center().1 - size.height * 0.5),
                    &layout,
                    self.ink(foreground, 1.),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
        Ok(())
    }

    fn primitive(&mut self, c: &DrawCommand<'_>, region: Region) -> Result<()> {
        let r = region.rect;
        // SAFETY: All geometry is local to the current cluster target; transforms are
        // reset on every primitive. The context retains resources until EndDraw.
        unsafe {
            let dc = self.dc.clone();
            dc.SetTransform(&Matrix3x2::identity());
            let theme = self.layouts.theme();
            let theme = theme.as_deref();
            let controls = Controls::get(theme);
            let foreground = || Color::on_surface(c.accent.surface).resolve(theme, Usage::Text);
            let track = || wash(theme, c.accent.surface, Color::SURFACE_SUBTLE);
            // 在当前变换下直接栅格化缓存的排版，全程由 DirectWrite 对齐基线并保留小数字距。
            // 始终直接传原点，避免 125% 下矩阵平移多出亚像素相位。
            let text_origin = |x: f32, y: f32, scale: f32| {
                // 字号弹簧过冲或选项被压至零时，避免反算原点除零。
                let scale = scale.max(f32::EPSILON);
                if scale != 1. {
                    dc.SetTransform(&Matrix3x2::scale(scale, scale));
                }
                Vector2::new(x / scale, y / scale)
            };
            match c.paint {
                Paint::Text(run) => {
                    let mut utf8 = [0; 4];
                    let (s, width) = match c.glyph {
                        Some(ch) => (&*ch.encode_utf8(&mut utf8), f32::MAX),
                        // 与自然宽度测量共用整行缓存，零偏移的起点停留也不省略。
                        None if c.text_offset.is_some() => (run.text.content.as_ref(), f32::MAX),
                        None => (run.text.content.as_ref(), c.layout_size.width),
                    };
                    let foreground = run
                        .text
                        .style
                        .color(run.text.color)
                        .resolve(theme, Usage::Text);
                    // 普通文字和逐字滚动没有扫色画刷，跳过强调色的对比度计算。
                    let fill = if run.text.spans.is_empty() {
                        foreground
                    } else {
                        run.text
                            .fill_color
                            .unwrap_or(c.accent)
                            .resolve(theme, Usage::Text)
                    };
                    let colors = [foreground, fill];
                    let mut entry = self.layouts.cached(
                        s,
                        Face::Text(run.text.style, c.font_size),
                        width,
                        run.text.lines,
                        run.text.truncate,
                        SpanStyle {
                            spans: &run.text.spans,
                            colors: Some(colors),
                        },
                    )?;
                    if entry.size.width <= 0. {
                        return Ok(());
                    }
                    let x = if c.glyph.is_some() || c.text_offset.is_some() {
                        r.x
                    } else {
                        r.center().0 - c.layout_size.width * c.scale * 0.5
                    };
                    let y = r.center().1 - c.scale * entry.size.height * 0.5;
                    if !run.text.spans.is_empty() && entry.ink.is_none() {
                        entry.ink = Some(Box::new(TextInk::new(
                            &dc,
                            &entry.layout,
                            entry.size,
                            &run.text.spans,
                            colors,
                            &self.layouts,
                        )?));
                    }
                    // 迁移时字号与 View 分别缩放；在字号变换前固定实时视口，连同高亮一起裁剪。
                    let clip = if c.text_offset.is_some() {
                        Some(r)
                    } else if c.glyph.is_none() && entry.size.height > c.layout_size.height {
                        Some(Rect::around(
                            r.midpoint(),
                            Size::new(
                                c.layout_size.width * c.scale,
                                c.layout_size.height * c.scale,
                            ),
                        ))
                    } else {
                        None
                    };
                    if let Some(bounds) = clip {
                        dc.PushAxisAlignedClip(&rect(bounds), D2D1_ANTIALIAS_MODE_ALIASED);
                    }
                    let origin = text_origin(x, y, c.scale);
                    let draw = |origin: Vector2| {
                        if let Some(ink) = &entry.ink {
                            for &(mut r, tint) in &ink.highlights {
                                r.x += origin.X;
                                r.y += origin.Y;
                                dc.FillRoundedRectangle(
                                    &rounded(r, 3.0f32.min(r.width.min(r.height) * 0.5)),
                                    self.ink(tint.unwrap_or(foreground), c.opacity * 0.2),
                                );
                            }
                            ink.prepare(&run.text, c, origin);
                        }
                        dc.DrawTextLayout(
                            origin,
                            &entry.layout,
                            self.ink(foreground, c.opacity),
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    };
                    if let Some(offset) = c.text_offset {
                        if offset < run.natural_width {
                            draw(Vector2::new(origin.X - offset, origin.Y));
                        }
                        // 第二份沿用同一排版和片段，仅在进入视口时绘制。
                        if let Some(TextScroll::Auto {
                            mode: ScrollMode::Loop,
                            gap,
                            ..
                        }) = run.text.scroll
                        {
                            let next = run.natural_width + gap - offset;
                            if next * c.scale < r.width {
                                draw(Vector2::new(origin.X + next, origin.Y));
                            }
                        }
                    } else {
                        draw(origin);
                    }
                    if clip.is_some() {
                        dc.PopAxisAlignedClip();
                    }
                }
                Paint::ScrollText(run) => {
                    if run.editor.is_some()
                        && let Some(background) = controls.editor.background
                    {
                        // 底色跳过全局换色，透明度只作用于底面，正文另画。
                        self.solid.SetColor(&color(background, c.opacity));
                        dc.FillRectangle(&rect(r), &self.solid);
                    }
                    let rows = self.layouts.scroll_rows(run)?;
                    let Size { width, height } = c.layout_size;
                    let line = run.style.line_height();
                    let overflow = run.max_scroll(height);
                    let origin = text_origin(
                        r.center().0 - (width + SCROLL_GUTTER) * c.scale * 0.5,
                        r.center().1 - height * c.scale * 0.5,
                        c.scale,
                    );
                    let bounds = Rect::new(origin.X, origin.Y, width, height);
                    dc.PushAxisAlignedClip(&rect(bounds), D2D1_ANTIALIAS_MODE_ALIASED);
                    let foreground = run.style.role.color(run.color).resolve(theme, Usage::Text);
                    let ink = self.ink(foreground, c.opacity);
                    for (i, layout) in rows.iter() {
                        let y = *i as f32 * line - c.scroll_y;
                        if y < height && y + line > 0. {
                            dc.DrawTextLayout(
                                Vector2::new(origin.X, origin.Y + y),
                                layout,
                                ink,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP
                                    | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    }
                    dc.PopAxisAlignedClip();
                    if overflow > 0. {
                        let h = (height * height / (height + overflow)).max(16.).min(height);
                        let t = (c.scroll_y / overflow).clamp(0., 1.);
                        let thumb = Rect::new(
                            bounds.right() + SCROLL_GUTTER - 3.,
                            bounds.y + t * (height - h),
                            3.,
                            h,
                        );
                        let tint = Color {
                            surface: c.accent.surface,
                            ..Color::semantic(Role::Tertiary)
                        };
                        dc.FillRoundedRectangle(
                            &rounded(thumb, 1.5),
                            self.ink(tint.resolve(theme, Usage::Icon), c.opacity),
                        );
                    }
                }
                Paint::Surface(fill) => {
                    dc.FillRoundedRectangle(
                        &rounded(r, c.radius),
                        self.ink(fill.resolve(theme, Usage::Fill), c.opacity),
                    );
                }
                Paint::Symbol(s) => {
                    let mut utf8 = [0; 4];
                    // 同一字形共用固定字号的排版；只缩放绘制，避免逐帧排版或除以极小目标字号。
                    const EM: f32 = 16.;
                    let (layout, size) = self.layouts.layout(
                        s.id.glyph().encode_utf8(&mut utf8),
                        Face::Icon(EM),
                        f32::MAX,
                        1,
                    )?;
                    if let Some(bg) = s.badge {
                        dc.FillRoundedRectangle(
                            &rounded(r, c.radius),
                            self.ink(bg.resolve(theme, Usage::Fill), c.opacity),
                        );
                    }
                    let glyph = c.font_size.expect("布局已确定字形尺寸") * c.scale;
                    let scale = glyph.min(r.width).min(r.height) / EM;
                    let origin = text_origin(
                        r.center().0 - size.width * scale * 0.5,
                        r.center().1 - size.height * scale * 0.5,
                        scale,
                    );
                    dc.DrawTextLayout(
                        origin,
                        &layout,
                        self.ink(
                            s.color
                                .unwrap_or(Color::semantic(Role::Icon))
                                .resolve(theme, Usage::Icon),
                            c.opacity,
                        ),
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                Paint::Image(source, fit) | Paint::Template(source, fit, _) => {
                    self.prepare_image(source)?;
                    let center = r.midpoint();
                    let centered = |w, h| Rect::around(center, Size::new(w, h));
                    let circle = |radius| D2D1_ELLIPSE {
                        point: Vector2::new(center.x, center.y),
                        radiusX: radius,
                        radiusY: radius,
                    };
                    let mut clip = r;
                    if *fit == ImageFit::Avatar {
                        // 形变中两轴缩放可能不同。按短边画正圆，底色隔开重叠处和透明像素。
                        let radius = r.width.min(r.height) * 0.5;
                        dc.FillEllipse(&circle(radius), self.ink(backdrop(theme), c.opacity));
                        let side = 2. * (radius - (1.5 * c.scale).min(radius * 0.2));
                        clip = centered(side, side);
                    }
                    // 按原图比例适配实时内容框，只有笔刷变换使用 WIC 取整后的纹理尺寸。
                    let (w, h) = (source.natural.0 as f32, source.natural.1 as f32);
                    let bitmap = match fit {
                        ImageFit::Stretch => clip,
                        ImageFit::Contain => {
                            let k = (clip.width / w).min(clip.height / h);
                            clip = centered(w * k, h * k);
                            clip
                        }
                        ImageFit::Cover | ImageFit::Avatar => {
                            let k = (clip.width / w).max(clip.height / h);
                            centered(w * k, h * k)
                        }
                    };
                    self.image.SetTransform(
                        &(Matrix3x2::scale(
                            bitmap.width / source.width as f32,
                            bitmap.height / source.height as f32,
                        ) * Matrix3x2::translation(bitmap.x, bitmap.y)),
                    );
                    let draw = |brush: &ID2D1Brush| {
                        if *fit == ImageFit::Avatar {
                            dc.FillEllipse(&circle(clip.width * 0.5), brush);
                        } else {
                            let radius = c.radius.min(clip.width.min(clip.height) * 0.5);
                            dc.FillRoundedRectangle(&rounded(clip, radius), brush);
                        }
                    };
                    if let Paint::Template(_, _, tint) = c.paint {
                        // 只取原图 alpha，原色图和各色模板共用纹理、裁剪与采样变换。
                        self.image.SetOpacity(1.);
                        let mut mask = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: rect(clip),
                            maskTransform: Matrix3x2::identity(),
                            opacity: 1.,
                            opacityBrush: ManuallyDrop::new(Some(self.image.clone().into())),
                            ..Default::default()
                        };
                        dc.PushLayer(&mask, &self.mask_layers[0]);
                        ManuallyDrop::drop(&mut mask.opacityBrush);
                        draw(self.ink(tint.resolve(theme, Usage::Icon), c.opacity));
                        dc.PopLayer();
                    } else {
                        self.image.SetOpacity(c.opacity);
                        draw(&self.image);
                    }
                    self.image.SetBitmap(None);
                }
                Paint::Button(button) => {
                    let style = controls.button.appearance(button.bounds);
                    if !button.plain {
                        self.base(c, r, c.radius, &style.states, button.accent)?;
                    }
                    for (surface, weight) in [
                        (&style.selected, c.button_state),
                        (&style.disabled, -c.button_state),
                        (&style.loading, f32::from(button.loading)),
                    ] {
                        if let Some(surface) = surface {
                            self.part(c, r, c.radius, Some(surface), Color::TEXT_PRIMARY, weight)?;
                        }
                    }
                    self.feedback(c, r, c.radius, &style.states, 1. + c.button_state.min(0.))?;
                    self.button_edge(c, region, button.bounds, style);
                }
                Paint::PageIndicator { index, count } => {
                    let last = f32::from(count - 1);
                    let natural = 12. + 9. * last;
                    let progress = c.progress.unwrap_or_default();
                    let tint = foreground();
                    // 自动页码缩至点径不足 2 DIP 时改用细轨。按目标高度判断，避免弹簧过冲时反复切换。
                    if index.is_none() && c.layout_size.height < natural * 0.5 {
                        let w = r.width * 0.5;
                        let h = (8. * c.scale).min(r.height * 0.5);
                        let x = r.center().0 - w * 0.5;
                        let y = r.y + (r.height - h) * progress;
                        for (bar, alpha) in [
                            (Rect::new(x, r.y, w, r.height), 0.25),
                            (Rect::new(x, y, w, h), 1.),
                        ] {
                            dc.FillRoundedRectangle(
                                &rounded(bar, w.min(bar.height) * 0.5),
                                self.ink(tint, c.opacity * alpha),
                            );
                        }
                        return Ok(());
                    }
                    // 伸长量在相邻两点间交接，整列始终居中，点间净距不跳动。
                    let position = progress * last;
                    let unit = (r.width / 4.).min(r.height / natural);
                    let mut y = r.center().1 - natural * unit * 0.5;
                    for i in 0..*count {
                        let weight = (1. - (position - f32::from(i)).abs()).max(0.);
                        let height = (4. + 8. * weight) * unit;
                        let dot = Rect::new(r.center().0 - 2. * unit, y, 4. * unit, height);
                        dc.FillRoundedRectangle(
                            &rounded(dot, 2. * unit),
                            self.ink(tint, c.opacity * (0.25 + 0.75 * weight)),
                        );
                        y += height + 5. * unit;
                    }
                }
                Paint::Toggle(toggle) => {
                    let style = &controls.toggle;
                    let t = c.progress.expect("开关已采样状态弹簧");
                    self.base(c, r, c.radius, &style.states, None)?;
                    let tint = if style.fill.is_some() {
                        t
                    } else {
                        t * (0.8 + 0.1 * c.button_feedback)
                    };
                    let ink = toggle.color.unwrap_or(c.accent).resolve(theme, Usage::Fill);
                    self.part(c, r, c.radius, style.fill.as_ref(), ink, tint)?;
                    self.feedback(c, r, c.radius, &style.states, 1.)?;
                    // 拨钮在两端与轨道同心，行程中段对称拉长，反向时不跳变。
                    let side = r.height.min(r.width);
                    let diameter = style
                        .thumb_size
                        .map_or(side * (20. / 26.), |s| (s * c.scale).min(side));
                    let travel = (r.width - r.height).max(0.);
                    let width = diameter + travel * (4. / 3.) * t * (1. - t);
                    let x = r.center().0 + travel * (t - 0.5);
                    let knob = Rect::new(
                        x - width * 0.5,
                        r.center().1 - diameter * 0.5,
                        width,
                        diameter,
                    );
                    let radius = style.thumb_radius.map_or(diameter * 0.5, |v| v * c.scale);
                    let thumb = style.thumb.as_ref();
                    self.part(c, knob, radius, thumb, foreground(), 1.)?;
                }
                Paint::Segmented(p, count) => {
                    let style = &controls.segmented;
                    let background = style.states.background.as_ref();
                    self.part(c, r, c.radius, background, track(), 1.)?;
                    let cell = segmented_cell(r, *count, c.progress.unwrap_or(p.value), c.scale);
                    let tint = button_tints(theme, p.color.unwrap_or(c.accent), false)[0];
                    self.part(c, cell, c.radius, style.fill.as_ref(), tint, 1.)?;
                }
                Paint::Choice(option) => {
                    let style = &controls.segmented;
                    // 强调底移到新选项的同时淡出悬停层，快照到达时不突变。
                    let selection = c.progress.unwrap_or(f32::from(option.selected));
                    if option.disabled {
                        if let Some(surface) = &style.disabled {
                            self.part(c, r, c.radius, Some(surface), Color::TEXT_DISABLED, 1.)?;
                        }
                    } else {
                        self.feedback(c, r, c.radius, &style.states, 1. - selection)?;
                    }
                    // 用终态列宽缓存单行省略排版，按压和重排只改变绘制变换。
                    let (layout, size) = self.layouts.layout(
                        &option.label,
                        Face::text(TextStyle::Label),
                        (c.layout_size.width - 2. * style.label_padding.unwrap_or(6.)).max(0.),
                        1,
                    )?;
                    let scale = c
                        .scale
                        .min(r.width / size.width.max(1.))
                        .min(r.height / size.height.max(1.));
                    let origin = text_origin(
                        r.center().0 - size.width * scale * 0.5,
                        r.center().1 - size.height * scale * 0.5,
                        scale,
                    );
                    let ink = if option.disabled {
                        let disabled = Color {
                            surface: c.accent.surface,
                            ..Color::semantic(Role::Disabled)
                        };
                        let tint = style.disabled_foreground.map_or_else(
                            || disabled.resolve(theme, Usage::Text),
                            |tint| self.layouts.control(tint),
                        );
                        self.ink(tint, c.opacity)
                    } else {
                        // 新旧选项分别按自己的弹簧插值；只有旧主题沿用未选中时的 72% 淡化。
                        let normal = style
                            .foreground
                            .map_or_else(foreground, |tint| self.layouts.control(tint));
                        if let Some(selected) = style.selected_foreground {
                            self.brush(blend(
                                normal,
                                self.layouts.control(selected),
                                selection,
                                c.opacity,
                            ))
                        } else {
                            let alpha = if theme.is_some_and(|t| t.palette.is_some()) {
                                1.
                            } else {
                                0.72 + 0.28 * selection
                            };
                            self.ink(normal, alpha * c.opacity)
                        }
                    };
                    dc.DrawTextLayout(origin, &layout, ink, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
                Paint::Progress(p) | Paint::Slider(p) => {
                    let slider = &controls.slider;
                    let progress = &controls.progress;
                    let interactive = matches!(c.paint, Paint::Slider(_));
                    let fill = if interactive {
                        self.base(c, r, c.radius, &slider.states, None)?;
                        slider.fill.as_ref()
                    } else {
                        let background = progress.background.as_ref();
                        self.part(c, r, c.radius, background, track(), 1.)?;
                        progress.fill.as_ref()
                    };
                    let width = r.width * c.progress.unwrap_or(p.value);
                    // 已完成部分和滑块表示读数，按数据系列适配；轨道仍是底色。
                    let ink = p.color.unwrap_or(c.accent).resolve(theme, Usage::Series);
                    self.part(c, Rect { width, ..r }, c.radius, fill, ink, 1.)?;
                    if interactive {
                        self.feedback(c, r, c.radius, &slider.states, 1.)?;
                    }
                    if c.thumb_radius > 0. {
                        // 保留宿主按压弹簧和降低动态效果下的比例，只改变终态直径。
                        let d = c.thumb_radius * (slider.thumb_size.unwrap_or(14.) / 7.);
                        let thumb =
                            Rect::around(Point::new(r.x + width, r.center().1), Size::new(d, d));
                        let corner = slider.thumb_radius.map_or(d * 0.5, |v| v * c.scale);
                        self.part(c, thumb, corner, slider.thumb.as_ref().or(fill), ink, 1.)?;
                    }
                }
                Paint::ProgressBar(bar) => {
                    let style = &controls.progress;
                    let value = c.progress.expect("进度条已有宿主采样");
                    let ink = bar
                        .progress
                        .color
                        .unwrap_or(c.accent)
                        .resolve(theme, Usage::Series);
                    let subtle = Color {
                        surface: c.accent.surface,
                        ..Color::SURFACE_SUBTLE
                    };
                    let track = if bar.track == subtle {
                        track()
                    } else {
                        bar.track.resolve(theme, Usage::Fill)
                    };
                    let (start, end) = if bar.indeterminate {
                        let start = value * 0.7;
                        (start, start + 0.3)
                    } else {
                        (0., value)
                    };
                    let segments = bar.segments.max(1);
                    let n = f32::from(segments);
                    // 间距不占读数；窄 Slot 内为每段保留至少一半可绘制宽度。
                    let gap = (style.gap.unwrap_or(2.) * c.scale).min(r.width / (2. * n));
                    let span = (r.width - (n - 1.) * gap) / n;
                    for i in 0..segments {
                        let i = f32::from(i);
                        let x = r.x + i * (span + gap);
                        let local = |v: f32| (v * n - i).clamp(0., 1.);
                        let piece = |a: f32, b: f32| Rect {
                            x: x + span * a,
                            width: span * (b - a),
                            ..r
                        };
                        let background = style.background.as_ref();
                        self.part(c, piece(0., 1.), c.radius, background, track, 1.)?;
                        // 缓冲整层垫在前景下，半透明前景跨越分段时不产生色阶。
                        if let Some(buffer) = c.buffer {
                            let alpha = if style.buffer.is_some() { 1. } else { 0.4 };
                            let buffer = piece(0., local(buffer));
                            let paint = style.buffer.as_ref().or(style.fill.as_ref());
                            self.part(c, buffer, c.radius, paint, ink, alpha)?;
                        }
                        let fill = piece(local(start), local(end));
                        self.part(c, fill, c.radius, style.fill.as_ref(), ink, 1.)?;
                    }
                }
                Paint::Ring(p) => self.ring(*p, c, r, controls.dial(p.gauge))?,
                Paint::Spinner(color) => {
                    // 弧心从正右方的 135° 匀速前进；进度环从正上方计角。
                    let value = 0.46 + 0.28 * (c.phase * TAU).cos();
                    let ring = Ring {
                        value,
                        binding: None,
                        color: *color,
                        width: controls.spinner.stroke_width,
                        start_angle: 225. + 360. * c.phase - 180. * value,
                        clockwise: true,
                        round: controls.spinner.round.unwrap_or(true),
                        segments: 1,
                        gauge: false,
                    };
                    self.ring(ring, c, r, &controls.spinner)?;
                }
                Paint::Series(s) => self.series(s, c, r),
                Paint::Canvas(canvas) => {
                    let Some((sx, sy)) = canvas.scale_to(r) else {
                        return Ok(());
                    };
                    let scale = Matrix3x2::scale(sx, sy);
                    let bounds = Rect::new(0., 0., canvas.width, canvas.height);
                    let mut tile = |x, y| {
                        dc.SetTransform(&(scale * Matrix3x2::translation(x, y)));
                        self.canvas(bounds, &canvas.ops, c)
                    };
                    let result = if let Some(scroll) = canvas.scroll
                        && c.phase > 0.
                    {
                        // 外层固定在 View，内层跟随每份图块，越界笔画不能串到另一份。
                        dc.PushAxisAlignedClip(&rect(r), D2D1_ANTIALIAS_MODE_ALIASED);
                        let (dx, dy) = if scroll.vertical {
                            (0., r.height)
                        } else {
                            (r.width, 0.)
                        };
                        let (x, y) = (r.x + dx * c.phase, r.y + dy * c.phase);
                        let result = tile(x, y).and_then(|_| tile(x - dx, y - dy));
                        dc.PopAxisAlignedClip();
                        result
                    } else {
                        tile(r.x, r.y)
                    };
                    dc.SetTransform(&Matrix3x2::identity());
                    result?;
                }
            }
            Ok(())
        }
    }

    fn series(&self, s: &Series, c: &DrawCommand<'_>, r: Rect) {
        let n = s.samples.len();
        let color = self
            .layouts
            .tint(s.color.unwrap_or(c.accent), Usage::Series);
        let sample = |i: usize| {
            c.samples
                .get(i)
                .map_or(s.samples[i], |p| p.value)
                .clamp(0., 1.)
        };
        let dc = &self.dc;
        // SAFETY: 复用当前绘制上下文和画刷，坐标在本次 DrawCommand 的局部矩形内。
        unsafe {
            if s.kind == SeriesKind::Sparkline {
                // 端点留出半径，短线和圆头直接拼接，避免每帧为整条折线新建路径。
                let pad = (2. * c.scale).min(r.width.min(r.height) * 0.5);
                let point = |i| {
                    Vector2::new(
                        r.x + pad + (r.width - 2. * pad) * i as f32 / (n - 1) as f32,
                        r.bottom() - pad - (r.height - 2. * pad) * sample(i),
                    )
                };
                let brush = self.ink(color, c.opacity);
                let mut from = point(0);
                for i in 0..n {
                    let to = point(i);
                    if i > 0 {
                        dc.DrawLine(from, to, brush, pad, None);
                    }
                    let radius = if i + 1 == n { pad } else { pad * 0.5 };
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: to,
                            radiusX: radius,
                            radiusY: radius,
                        },
                        brush,
                    );
                    from = to;
                }
                return;
            }
            let step = r.width / n as f32;
            let width = (step * 0.62).min(r.height).min(10. * c.scale);
            let played = c.progress.unwrap_or(1.) * n as f32;
            for i in 0..n {
                let height = (r.height * sample(i)).max(width.min(3. * c.scale));
                let x = r.x + (i as f32 + 0.5) * step - width * 0.5;
                // 波形围绕中线伸缩，播放位置在一根柱宽内平滑提亮；频谱始终贴底。
                let (y, opacity) = if s.kind == SeriesKind::Waveform {
                    (
                        r.center().1 - height * 0.5,
                        0.28 + 0.72 * (played - i as f32).clamp(0., 1.),
                    )
                } else {
                    (r.bottom() - height, 1.)
                };
                let bar = Rect::new(x, y, width, height);
                dc.FillRoundedRectangle(
                    &rounded(bar, width.min(height) * 0.5),
                    self.ink(color, opacity * c.opacity),
                );
            }
        }
    }

    pub(super) fn command(
        &mut self,
        c: DrawCommand<'_>,
        origin: (f32, f32),
        layers: &Layers,
        index: usize,
    ) -> Result<()> {
        let local = |r: Rect| Rect {
            x: r.x - origin.0,
            y: r.y - origin.1,
            ..r
        };
        let r = local(c.rect);
        let region = Region {
            rect: r,
            page: c.page_clip.map(local),
            mask: c.digit_window.map(local),
            blur: c.blur,
        };
        self.clipped(region, layers, index, |p| p.primitive(&c, region))
    }

    // 整框描边和按钮底共用页视口、边缘渐隐及退场模糊。
    fn clipped(
        &mut self,
        region: Region,
        layers: &Layers,
        index: usize,
        mut draw: impl FnMut(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let Region {
            rect: r,
            page,
            mask,
            blur,
        } = region;
        let pad = 3. * blur + 1.;
        if page.is_some_and(|v| r.bottom() + pad <= v.y || r.y - pad >= v.bottom()) {
            return Ok(());
        }
        let target = layers.target(index);
        // SAFETY: 切回内容层后才读取临时位图。数字直接在固定的渐隐窗内绘制。
        unsafe {
            let effect = if blur > 0. {
                let scratch = layers.scratch(&self.dc)?;
                self.dc.SetTarget(scratch);
                self.dc.Clear(None);
                let draw = draw(self);
                let flush = self.dc.Flush(None, None);
                self.dc.SetTarget(target);
                super::finish_draw(draw, flush)?;
                self.blur.SetValue(
                    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                    D2D1_PROPERTY_TYPE_FLOAT,
                    &blur.to_ne_bytes(),
                )?;
                Some((self.blur.GetOutput()?, scratch))
            } else {
                None
            };
            self.dc.SetTransform(&Matrix3x2::identity());
            if let Some(clip) = page {
                self.dc
                    .PushAxisAlignedClip(&rect(clip), D2D1_ANTIALIAS_MODE_ALIASED);
            }
            let mut pushed = 0;
            if let Some(w) = mask.or(page) {
                // 翻页只在墨迹碰到视口边缘时复用数字渐隐画刷，页内不增加合成层。
                let bounds = Rect::new(w.x - pad, w.y, w.width + 2. * pad, w.height);
                let top = page.map_or(w.y, |v| v.y.max(w.y));
                let bottom = page.map_or(w.bottom(), |v| v.bottom().min(w.bottom()));
                let fade = if mask.is_some() { 4. } else { 8. };
                for (brush, start, end, overlaps) in [
                    (&self.fade[0], top, top + fade, r.y - pad < top + fade),
                    (
                        &self.fade[1],
                        bottom,
                        bottom - fade,
                        r.bottom() + pad > bottom - fade,
                    ),
                ] {
                    if mask.is_none() && !overlaps {
                        continue;
                    }
                    // 将两个纹素中心 0.5、1.5 映到渐隐起止点，底边反向采样。
                    let span = end - start;
                    brush.SetTransform(
                        &(Matrix3x2::scale(1., span)
                            * Matrix3x2::translation(0., start - 0.5 * span)),
                    );
                    let mut parameters = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: rect(bounds),
                        maskTransform: Matrix3x2::identity(),
                        opacity: 1.,
                        opacityBrush: ManuallyDrop::new(Some(brush.clone().into())),
                        ..Default::default()
                    };
                    self.dc.PushLayer(&parameters, None);
                    ManuallyDrop::drop(&mut parameters.opacityBrush);
                    pushed += 1;
                }
            }
            let result = if let Some((output, scratch)) = &effect {
                self.blur.SetInput(0, *scratch, true);
                self.dc
                    .PushAxisAlignedClip(&rect(r.outset(pad)), D2D1_ANTIALIAS_MODE_ALIASED);
                self.dc.DrawImage(
                    output,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
                self.dc.PopAxisAlignedClip();
                Ok(())
            } else {
                draw(self)
            };
            for _ in 0..pushed {
                self.dc.PopLayer();
            }
            if page.is_some() {
                self.dc.PopAxisAlignedClip();
            }
            if effect.is_some() {
                // Submit the masked effect before another command reuses the scratch bitmap.
                let flush = self.dc.Flush(None, None);
                self.blur.SetInput(0, None, true);
                super::finish_draw(result, flush)
            } else {
                result
            }
        }
    }

    pub fn stats(&self, r: Rect, stats: &Stats) -> Result<()> {
        let mut buf = Cursor::new([0u8; 192]);
        write!(
            buf,
            "#{}  {:.1}ms  {:.0}fps  ",
            stats.frame, stats.interval_ms, stats.fps
        )
        .expect("bounded diagnostic caption");
        if let Some(c) = stats.displayed {
            write!(buf, "m≥{} s≥{}", c.misses, c.skipped)
        } else {
            write!(buf, "est. miss {}", stats.dropped)
        }
        .expect("bounded counters");
        let s = std::str::from_utf8(&buf.get_ref()[..buf.position() as usize])
            .expect("formatted UTF-8");
        let theme = self.layouts.theme();
        let theme = theme.as_deref();
        let height = TextStyle::Caption.themed(theme).line_height;
        let foreground = Color::semantic(Role::Secondary).resolve(theme, Usage::Text);
        // SAFETY: The caption is drawn into the same SDF-masked cluster target.
        unsafe {
            self.dc.SetTransform(&Matrix3x2::identity());
            let expanded = r.height >= 80.;
            let inset = if expanded { 24. } else { 12. };
            let y = r.bottom() - height - if expanded { 6. } else { 0. };
            if !expanded {
                self.dc.FillRectangle(
                    &rect(Rect::new(r.x, y, r.width, height)),
                    self.ink(backdrop(theme), 1.),
                );
            }
            let mut x = r.x + inset;
            for ch in s.chars() {
                let mut glyph = [0; 4];
                let (layout, Size { width, .. }) = self.layouts.layout(
                    ch.encode_utf8(&mut glyph),
                    Face::text(TextStyle::Caption),
                    f32::MAX,
                    1,
                )?;
                self.dc.DrawTextLayout(
                    Vector2::new(x, y),
                    &layout,
                    self.ink(foreground, 1.),
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                x += width;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl Painter {
    pub(super) fn cache_counts(&self) -> (usize, usize) {
        (self.images.len(), self.canvas_cache.len())
    }

    pub(super) fn has_image_binding(&self) -> bool {
        // SAFETY: The test inspects the bitmap brush on its owning D2D thread.
        unsafe { self.image.GetBitmap().is_ok() }
    }

    pub(super) fn has_blur_input(&self) -> bool {
        // SAFETY: The owning test reads the Gaussian Blur effect's sole input slot.
        unsafe { self.blur.GetInput(0).is_ok() }
    }
}
