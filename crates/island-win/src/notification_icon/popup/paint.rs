use super::*;

fn rgb(hex: u32) -> COLORREF {
    COLORREF(hex.swap_bytes() >> 8)
}

struct Palette {
    bg: u32,
    header: u32,
    text: u32,
    secondary: u32,
    line: u32,
    border: u32,
    accent: u32,
    hover: u32,
    pressed: u32,
    ok: u32,
    warn: u32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: 0x202328,
            header: 0x272c34,
            text: 0xf3f5f8,
            secondary: 0x9ba4af,
            line: 0x343a42,
            border: 0x3a414a,
            accent: 0x60cdff,
            hover: 0x313b48,
            pressed: 0x3c4857,
            ok: 0x4cd995,
            warn: 0xffc257,
        }
    } else {
        Palette {
            bg: 0xfbfcfd,
            header: 0xeef4fb,
            text: 0x1b1f24,
            secondary: 0x5e6672,
            line: 0xe4e8ee,
            border: 0xd9dee6,
            accent: 0x0067c0,
            hover: 0xe1ecfa,
            pressed: 0xd2e2f6,
            ok: 0x1f9d63,
            warn: 0xb7791f,
        }
    }
}

struct Canvas<'a> {
    state: &'a State,
    dc: HDC,
}

impl Canvas<'_> {
    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        text: &mut [u16],
        bounds: [i32; 4],
        size: i32,
        bold: bool,
        color: u32,
        icon: bool,
        center: bool,
    ) {
        let [left, top, right, bottom] = bounds.map(|n| self.state.px(n));
        let mut rect = RECT {
            left,
            top,
            right,
            bottom,
        };
        let flags = DT_SINGLELINE
            | DT_VCENTER
            | DT_NOPREFIX
            | DT_END_ELLIPSIS
            | if center { DT_CENTER } else { DT_LEFT };
        // SAFETY: 只在本次绘制期间选入字体，删除前恢复 DC 原字体。文本切片有明确长度。
        unsafe {
            let font = CreateFontW(
                -self.state.px(size),
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                if icon {
                    w!("Segoe MDL2 Assets")
                } else {
                    w!("Microsoft YaHei UI")
                },
            );
            let old = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, rgb(color));
            DrawTextW(self.dc, text, &mut rect, flags);
            SelectObject(self.dc, old);
            let _ = DeleteObject(font.into());
        }
    }

    fn line(&self, pal: &Palette, y: i32) {
        let s = self.state;
        let top = s.px(y);
        let rect = RECT {
            left: s.px(PAD + 6),
            right: s.px(WIDTH - PAD - 6),
            top,
            bottom: top + s.px(1).max(1),
        };
        // SAFETY: 画刷为当前 DC 的 DC_BRUSH，颜色已由调用方设置。
        unsafe {
            SetDCBrushColor(self.dc, rgb(pal.line));
            FillRect(self.dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }

    fn header(&self, pal: &Palette, title: &mut [u16]) {
        let s = self.state;
        let dc = self.dc;
        let px = |n| s.px(n);
        // SAFETY: 画笔、画刷均为系统对象，图标由弹窗持有且在窗口销毁前有效。
        unsafe {
            let _ = DrawIconEx(
                dc,
                px(12),
                px(10),
                *s.icon,
                px(24),
                px(24),
                0,
                None,
                DI_NORMAL,
            );
        }
        self.text(
            title,
            [42, 6, WIDTH - 12, 24],
            14,
            true,
            pal.text,
            false,
            false,
        );
        let (status, label) = if s.paused {
            (pal.warn, "已暂停")
        } else {
            (pal.ok, "运行中")
        };
        // SAFETY: 画刷和画笔为当前 DC 的 DC_BRUSH/DC_PEN。
        unsafe {
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(DC_PEN));
            SetDCPenColor(dc, rgb(status));
            SetDCBrushColor(dc, rgb(status));
            let _ = Ellipse(dc, px(43), px(28), px(49), px(34));
        }
        let mut text = [0; 16];
        let mut len = 0;
        for unit in label.encode_utf16() {
            text[len] = unit;
            len += 1;
        }
        self.text(
            &mut text[..len],
            [54, 22, WIDTH - 12, 38],
            11,
            false,
            pal.secondary,
            false,
            false,
        );
    }

    fn frame(&self, pal: &Palette, rect: &RECT) {
        let s = self.state;
        // SAFETY: 空画刷只描边；DC_PEN 颜色为边框色。
        unsafe {
            SetDCBrushColor(self.dc, rgb(pal.bg));
            FillRect(self.dc, rect, HBRUSH(GetStockObject(DC_BRUSH).0));
            SelectObject(self.dc, GetStockObject(NULL_BRUSH));
            SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCPenColor(self.dc, rgb(pal.border));
            let d = s.px(RADIUS * 2);
            let _ = RoundRect(self.dc, 0, 0, rect.right, rect.bottom, d, d);
        }
    }
}

pub(super) fn draw(s: &State, hwnd: HWND, index: usize, dc: HDC) {
    let canvas = Canvas { state: s, dc };
    let pal = palette(s.dark);
    // SAFETY: 使用当前窗口的绘制 DC；所有 GDI 状态在本次绘制末尾恢复。
    unsafe {
        let saved = SaveDC(dc);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        let mut text = [0u16; 128];
        let len = GetWindowTextW(hwnd, &mut text) as usize;
        SetBkMode(dc, TRANSPARENT);
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SelectObject(dc, GetStockObject(DC_PEN));
        if index == 0 {
            canvas.frame(&pal, &rect);
            let band = RECT {
                right: rect.right,
                bottom: s.px(HEADER),
                ..rect
            };
            SetDCBrushColor(dc, rgb(pal.header));
            FillRect(dc, &band, HBRUSH(GetStockObject(DC_BRUSH).0));
            canvas.header(&pal, &mut text[..len]);
            let quick_bottom = HEADER + ROW + GAP + QUICK;
            canvas.line(&pal, quick_bottom + SEP / 2);
            if s.count > 4 {
                let last = layout(s.count - 2);
                canvas.line(&pal, last[1] + ROW + LAST_GAP / 2);
            }
        } else {
            SetDCBrushColor(dc, rgb(pal.bg));
            FillRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
            let i = index - 1;
            let [_, _, width, height] = layout(i);
            let quick = i == 1 || i == 2;
            let hover = s.hover.get() == hwnd;
            let pressed = s.pressed.get() == hwnd;
            let focus = s.keyboard.get() && GetFocus() == hwnd;
            if hover || pressed || focus {
                let fill = if pressed { pal.pressed } else { pal.hover };
                SetDCBrushColor(dc, rgb(fill));
                SetDCPenColor(dc, rgb(if focus { pal.accent } else { fill }));
                let d = s.px(if quick { 16 } else { 14 });
                let _ = RoundRect(
                    dc,
                    s.px(1),
                    s.px(1),
                    rect.right - s.px(1),
                    rect.bottom - s.px(1),
                    d,
                    d,
                );
            }
            let glyph = match index {
                1 => 0xe713,
                2 if s.paused => 0xe768,
                2 => 0xe769,
                3 => 0xe72c,
                4 if index != s.count => 0xe8a5,
                _ => 0xe7e8,
            };
            if quick {
                canvas.text(
                    &mut [glyph],
                    [0, 6, width, 28],
                    16,
                    false,
                    pal.accent,
                    true,
                    true,
                );
                canvas.text(
                    &mut text[..len],
                    [4, 27, width - 4, 45],
                    13,
                    false,
                    pal.text,
                    false,
                    true,
                );
            } else {
                canvas.text(
                    &mut [glyph],
                    [8, 0, 32, height],
                    15,
                    false,
                    if i == 0 { pal.accent } else { pal.secondary },
                    true,
                    true,
                );
                canvas.text(
                    &mut text[..len],
                    [36, 0, width - if i == 0 { 28 } else { 12 }, height],
                    13,
                    i == 0,
                    pal.text,
                    false,
                    false,
                );
                if i == 0 {
                    canvas.text(
                        &mut [0xe76c],
                        [width - 26, 0, width - 8, height],
                        11,
                        false,
                        pal.secondary,
                        true,
                        true,
                    );
                }
            }
        }
        let _ = RestoreDC(dc, saved);
    }
}
