use super::{BlobId, Color, HWND, Paint, Renderer, Result, Stage, TextMeasurer, device_loss};
use crate::native::editor_colors;
use island_core::{DrawCommand, geometry::bucket_pixels};
use std::ffi::c_void;
use windows::{
    Win32::{
        Foundation::{E_FAIL, LPARAM, RECT, WPARAM},
        Graphics::{
            Direct2D::{Common::*, *},
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        UI::WindowsAndMessaging::{
            GWLP_USERDATA, GetClientRect, GetParent, PRF_CLIENT, PRF_ERASEBKGND, SendMessageW,
            SetWindowLongPtrW, WM_PRINTCLIENT,
        },
    },
    core::Owned,
};
use windows_numerics::Matrix3x2;

impl Renderer {
    pub(crate) fn has_editor_pixels(&self) -> bool {
        self.pipeline.painter.editor.is_some()
    }

    pub(super) fn sync_editor(
        &mut self,
        stage: &Stage<impl TextMeasurer>,
        source: Option<(HWND, bool)>,
    ) -> Result<()> {
        let source = source.filter(|_| {
            self.has_theme_shader() && stage.theme().is_some_and(|t| t.editor_composite)
        });
        let painter = &mut self.pipeline.painter;
        if matches!(source, Some((_, false))) && painter.editor.is_some()
            || source.is_none() && painter.editor.is_none()
        {
            return Ok(());
        }
        let old = painter.editor.as_ref().map(|e| e.blob);
        if let Some((hwnd, _)) = source
            && let Some((cmd, _)) = stage.editor_view()
            && let Paint::ScrollText(run) = cmd.paint
            && let Some((_, options)) = &run.editor
        {
            let translucent = stage
                .theme()
                .and_then(|t| t.controls.editor.background)
                .filter(|bg| bg.a != 255)
                .map(|bg| (bg, options.color));
            if let Err(error) = EditorPixels::capture(
                &mut painter.editor,
                &painter.dc,
                hwnd,
                *cmd.blob,
                translucent,
            ) {
                if device_loss(&error) {
                    return Err(error);
                }
                // 原生层在成功提交前始终可用；读取或上传失败时不能继续展示上一版草稿。
                painter.editor = None;
            }
        } else {
            painter.editor = None;
        }
        // 编辑不会修改插件快照的 content_revision，仅使新旧正文所在的簇失效。
        let new = painter.editor.as_ref().map(|e| e.blob);
        for surface in &mut self.pool {
            if surface
                .members
                .iter()
                .any(|&id| old == Some(id) || new == Some(id))
            {
                surface.last = None;
            }
        }
        Ok(())
    }
}

pub(super) struct EditorPixels {
    pub(super) blob: BlobId,
    dc: HDC,
    dib: Owned<HBITMAP>,
    bits: *mut c_void,
    bitmap: ID2D1Bitmap1,
    capacity: D2D_SIZE_U,
    size: D2D_RECT_U,
    translucent: bool,
}

impl Drop for EditorPixels {
    fn drop(&mut self) {
        // SAFETY: 先销毁独占的内存 DC，解除对 DIB 的选择，再由 Owned 释放位图。
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}

impl EditorPixels {
    fn new(
        dc: &ID2D1DeviceContext,
        blob: BlobId,
        capacity: D2D_SIZE_U,
        translucent: bool,
    ) -> Result<Self> {
        // 仅透明底色需要第二份客户区作对照，两份共用一个 DIB，设备位图仍只上传一份。
        let rows = capacity
            .height
            .checked_mul(if translucent { 2 } else { 1 })
            .ok_or(E_FAIL)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: capacity.width as i32,
                biHeight: -i32::try_from(rows).map_err(|_| E_FAIL)?,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // 实色底沿用直接上传，忽略 GDI 未定义的高字节。
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: if translucent {
                    D2D1_ALPHA_MODE_PREMULTIPLIED
                } else {
                    D2D1_ALPHA_MODE_IGNORE
                },
            },
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        // SAFETY: 自顶向下 DIB 与设备位图均由 UI 线程独占，bits 仅在 DIB 存活时访问。
        unsafe {
            let bitmap = dc.CreateBitmap(capacity, None, 0, &props)?;
            let mut bits = std::ptr::null_mut();
            let dib = Owned::new(CreateDIBSection(
                None,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )?);
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(E_FAIL.into());
            }
            let result = Self {
                blob,
                dc,
                dib,
                bits,
                bitmap,
                capacity,
                size: D2D_RECT_U::default(),
                translucent,
            };
            if bits.is_null() || SelectObject(dc, (*result.dib).into()).is_invalid() {
                return Err(E_FAIL.into());
            }
            Ok(result)
        }
    }

    fn capture(
        cached: &mut Option<Self>,
        dc: &ID2D1DeviceContext,
        hwnd: HWND,
        blob: BlobId,
        translucent: Option<(Color, Color)>,
    ) -> Result<()> {
        let mut r = RECT::default();
        // SAFETY: 只读本线程 EDIT 的实际客户区。先完成待绘区域，避免单批输入后读到旧选区。
        unsafe {
            UpdateWindow(hwnd).ok()?;
            GetClientRect(hwnd, &mut r)?;
        }
        if r.right <= 0 || r.bottom <= 0 {
            return Err(E_FAIL.into());
        }
        let (w, h) = (r.right as u32, r.bottom as u32);
        // 和交换链一样按桶扩容，字号、选区、闪烁和桶内缩放都复用两张位图。
        let capacity = cached.as_ref().map_or_default(|s| s.capacity);
        if capacity.width < w
            || capacity.height < h
            || cached
                .as_ref()
                .is_some_and(|s| s.translucent != translucent.is_some())
        {
            *cached = Some(Self::new(
                dc,
                blob,
                D2D_SIZE_U {
                    width: capacity.width.max(bucket_pixels(w as f32, 1.)),
                    height: capacity.height.max(bucket_pixels(h as f32, 1.)),
                },
                translucent.is_some(),
            )?);
        }
        let cache = cached.as_mut().expect("已分配编辑框位图");
        cache.blob = blob;
        cache.size = D2D_RECT_U {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // WM_PRINTCLIENT 不含系统光标。分层 EDIT 的重定向表面保留实际闪烁相位、选区和组词。
        // SAFETY: 仅复制该控件的客户区，归还窗口 DC 后刷新 GDI 批次，再按 DIB 行距同步上传。
        unsafe {
            let src = GetDC(Some(hwnd));
            if src.is_invalid() {
                return Err(E_FAIL.into());
            }
            let y = if cache.translucent { r.bottom } else { 0 };
            let copy = BitBlt(cache.dc, 0, y, r.right, r.bottom, Some(src), 0, 0, SRCCOPY);
            ReleaseDC(Some(hwnd), src);
            copy?;
            if let Some((mut bg, text)) = translucent {
                // 只改蓝通道的最高位，底色相差 128。同步离屏绘制后立即还原父窗颜色，
                // 既不修改可见子窗，也不依赖正文、选区与底色的 RGB 互不相同。
                let parent = GetParent(hwnd)?;
                bg.b ^= 128;
                let original = SetWindowLongPtrW(parent, GWLP_USERDATA, editor_colors(text, bg));
                let printed = SendMessageW(
                    hwnd,
                    WM_PRINTCLIENT,
                    Some(WPARAM(cache.dc.0 as usize)),
                    Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
                );
                SetWindowLongPtrW(parent, GWLP_USERDATA, original);
                if printed.0 == 0 {
                    return Err(E_FAIL.into());
                }
            }
            GdiFlush().ok()?;
            if let Some((bg, text)) = translucent {
                // 上下两份客户区各 h 行，跳过桶内行尾留白。GDI 已完成写入，两段不重叠。
                let stride = cache.capacity.width as usize;
                let bits = cache.bits.cast::<[u8; 4]>();
                for row in 0..h as usize {
                    let top = bits.add(row * stride);
                    let bottom = top.add(h as usize * stride);
                    restore_background(
                        std::slice::from_raw_parts_mut(top, w as usize),
                        std::slice::from_raw_parts(bottom, w as usize),
                        bg,
                        text,
                    );
                }
            }
            cache
                .bitmap
                .CopyFromMemory(Some(&cache.size), cache.bits, cache.capacity.width * 4)
        }
    }

    pub(super) fn draw(&self, dc: &ID2D1DeviceContext, cmd: DrawCommand<'_>, origin: (f32, f32)) {
        // 子窗与 DComp 视觉对象都落在物理像素上；对齐两端后原尺寸复制，保留单像素光标。
        // SAFETY: 缓存位图和当前正文目标来自同一设备，只采样本次上传的客户区。
        unsafe {
            let (mut dpi, mut y) = (0., 0.);
            dc.GetDpi(&mut dpi, &mut y);
            let scale = dpi / 96.;
            let x = (cmd.rect.x * scale).round() - (origin.0 * scale).round();
            let y = (cmd.rect.y * scale).round() - (origin.1 * scale).round();
            let src = D2D_RECT_F {
                left: 0.,
                top: 0.,
                right: self.size.right as f32,
                bottom: self.size.bottom as f32,
            };
            let dest = D2D_RECT_F {
                left: x / scale,
                top: y / scale,
                right: (x + src.right) / scale,
                bottom: (y + src.bottom) / scale,
            };
            dc.SetTransform(&Matrix3x2::identity());
            dc.DrawBitmap(
                &self.bitmap,
                Some(&dest),
                cmd.opacity,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&src),
                None,
            );
        }
    }
}

fn restore_background(probe: &mut [[u8; 4]], native: &[[u8; 4]], bg: Color, text: Color) {
    let premul = |v: u8, a: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
    let paper = [
        premul(bg.b, bg.a),
        premul(bg.g, bg.a),
        premul(bg.r, bg.a),
        bg.a,
    ];
    for (dst, &[b, g, r, _]) in probe.iter_mut().zip(native) {
        // 大片空白直接复用预乘底色。必须同时匹配两份底色，避免抹掉同色的字或选区。
        if dst[..3] == [bg.b ^ 128, bg.g, bg.r] {
            if [b, g, r] == [bg.b, bg.g, bg.r] {
                *dst = paper;
                continue;
            }
            // 完全透明的底色没有可供反色的像素。仅把空白处的原生反色光标改成前景色。
            if bg.a == 0 && [b, g, r] == [!bg.b, !bg.g, !bg.r] {
                *dst = [text.b, text.g, text.r, 255];
                continue;
            }
        }
        // 实心字和选区没有色差；红绿通道也变化的是离屏图缺失的反色光标等原生像素。
        if dst[0] == b || dst[1] != g || dst[2] != r {
            *dst = [b, g, r, 255];
            continue;
        }
        // 半透明文字和抗锯齿边缘用蓝色差值 / 128 估计底色的可见份额。
        let delta = b.abs_diff(dst[0]).min(128);
        let removed = ((u16::from(delta) * u16::from(255 - bg.a) + 64) / 128) as u8;
        let a = 255 - removed;
        // 原图已经混入实色底，只扣除透出的那部分底色，限幅消除 GDI 舍入误差。
        let channel = |v: u8, paper| v.saturating_sub(premul(paper, removed)).min(a);
        *dst = [channel(b, bg.b), channel(g, bg.g), channel(r, bg.r), a];
    }
}

#[test]
fn only_the_exposed_paper_loses_alpha() {
    // 依次为底面、同色实心文字、半覆盖黑字、系统选区和反色光标；GDI 高字节不可信。
    let native = [
        [50, 100, 200, 99],
        [50, 100, 200, 0],
        [25, 50, 100, 255],
        [215, 120, 0, 0],
        [205, 155, 55, 0],
    ];
    let mut probe = native;
    probe[0][0] += 128;
    probe[2][0] += 64;
    probe[4] = probe[0];
    let mut clear = probe;
    let text = Color::rgb(0xAABBCC);
    restore_background(&mut probe, &native, Color::rgba(0xC8643280), text);
    assert_eq!(probe[0], [25, 50, 100, 128]);
    assert_eq!(probe[2], [12, 25, 50, 191]);
    restore_background(&mut clear, &native, Color::rgba(0xC8643200), text);
    assert_eq!(clear[0], [0; 4]);
    assert_eq!(clear[2], [0, 0, 0, 127]);
    assert_eq!(probe[4], [205, 155, 55, 255]);
    assert_eq!(clear[4], [204, 187, 170, 255]);
    for row in [probe, clear] {
        assert_eq!(row[1], [50, 100, 200, 255]);
        assert_eq!(row[3], [215, 120, 0, 255]);
    }
}
