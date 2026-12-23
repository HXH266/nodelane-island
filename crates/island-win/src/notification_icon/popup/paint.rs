use super::*;

fn rgb(hex: u32) -> COLORREF {
    COLORREF(hex.swap_bytes() >> 8)
}

struct Canvas<'a> {
    state: &'a State,
    dc: HDC,
}
impl Canvas<'_> {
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

    fn banner(&self) {
        let s = self.state;
        let dc = self.dc;
        let px = |n| s.px(n);
        let corners = [
            TRIVERTEX {
                Red: 0x0870,
                Green: 0x8780,
                Blue: 0x8800,
                ..Default::default()
            },
            TRIVERTEX {
                x: px(WIDTH),
                y: px(HEADER),
                Red: 0x0600,
                Green: 0x2600,
                Blue: 0x4600,
                ..Default::default()
            },
        ];
        let mesh = GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        };
        // SAFETY: 一个矩形只引用两个顶点；画笔、画刷均为系统对象，图标由弹窗持有。
        unsafe {
            let _ = GdiGradientFill(
                dc,
                &corners,
                (&raw const mesh).cast(),
                1,
                GRADIENT_FILL_RECT_H,
            );
            SetDCPenColor(dc, rgb(0x25758a));
            for ring in 0..7 {
                let points: [POINT; 65] = std::array::from_fn(|i| {
                    let t = i as f32 * std::f32::consts::TAU / 64.;
                    let radius = (10. + 3.8 * ring as f32)
                        * (1. + 0.14 * (3. * t).cos() + 0.08 * (5. * t).sin());
                    let x = 262. + radius * (t.cos() + 0.36 * t.sin());
                    let y = 40. + radius * (0.70 * t.sin() - 0.38 * t.cos());
                    POINT {
                        x: (x * s.scale).round() as _,
                        y: (y * s.scale).round() as _,
                    }
                });
                let _ = Polyline(dc, &points);
            }
            let _ = DrawIconEx(
                dc,
                px(16),
                px(20),
                *s.icon,
                px(38),
                px(38),
                0,
                None,
                DI_NORMAL,
            );
            let status = rgb(if s.paused { 0xffc257 } else { 0x47edac });
            SetDCPenColor(dc, status);
            SetDCBrushColor(dc, status);
            let _ = Ellipse(dc, px(67), px(48), px(76), px(57));
        }
        self.text(
            &mut "NodeLane Island".encode_utf16().collect::<Vec<_>>(),
            [66, 13, 238, 41],
            18,
            true,
            0xffffff,
            false,
            false,
        );
        self.text(
            &mut if s.paused { "已暂停" } else { "运行中" }
                .encode_utf16()
                .collect::<Vec<_>>(),
            [82, 40, 220, 64],
            13,
            false,
            0xffffff,
            false,
            false,
        );
    }
}

pub(super) fn draw(s: &State, hwnd: HWND, index: usize, dc: HDC) {
    let canvas = Canvas { state: s, dc };
    let (bg, fg, accent, tile, line, hot) = if s.dark {
        (0x24272c, 0xf6f7f8, 0x5edfd2, 0x30343a, 0x464b53, 0x38454c)
    } else {
        (0xfcfcfd, 0x191d23, 0x007879, 0xf3f6f8, 0xdce1e6, 0xe1f2f1)
    };
    // SAFETY: 使用当前窗口的绘制 DC；所有 GDI 状态在本次绘制末尾恢复。
    unsafe {
        let saved = SaveDC(dc);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        SetBkMode(dc, TRANSPARENT);
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SelectObject(dc, GetStockObject(DC_PEN));
        SetDCBrushColor(dc, rgb(bg));
        FillRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
        if index == 0 {
            canvas.banner();
            let y = rect.bottom - s.px(PAD + ROW);
            SetDCPenColor(dc, rgb(line));
            let _ = Polyline(
                dc,
                &[
                    POINT { x: s.px(16), y },
                    POINT {
                        x: rect.right - s.px(16),
                        y,
                    },
                ],
            );
        } else {
            let mut text = [0u16; 128];
            let len = GetWindowTextW(hwnd, &mut text) as usize;
            let [_, _, width, height] = layout(index - 1);
            let quick = index == 2 || index == 3;
            let hover = s.hover.get() == hwnd;
            let focus = GetFocus() == hwnd;
            if quick || hover || focus {
                let fill = if hover {
                    hot
                } else if quick {
                    tile
                } else {
                    bg
                };
                SetDCBrushColor(dc, rgb(fill));
                SetDCPenColor(
                    dc,
                    rgb(if focus {
                        accent
                    } else if quick {
                        line
                    } else {
                        fill
                    }),
                );
                let r = s.px(14);
                let _ = RoundRect(dc, 0, s.px(2), rect.right, rect.bottom - s.px(2), r, r);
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
                    [0, 7, width, 39],
                    21,
                    false,
                    accent,
                    true,
                    true,
                );
                canvas.text(
                    &mut text[..len],
                    [4, 37, width - 4, 62],
                    13,
                    true,
                    fg,
                    false,
                    true,
                );
            } else {
                canvas.text(
                    &mut [glyph],
                    [4, 0, 38, height],
                    18,
                    false,
                    if index == 1 { accent } else { fg },
                    true,
                    true,
                );
                canvas.text(
                    &mut text[..len],
                    [43, 0, width - 24, height],
                    if index == 1 { 16 } else { 14 },
                    index == 1,
                    fg,
                    false,
                    false,
                );
                if index == 1 {
                    canvas.text(
                        &mut [0xe76c],
                        [width - 32, 0, width, height],
                        13,
                        false,
                        fg,
                        true,
                        true,
                    );
                }
            }
        }
        let _ = RestoreDC(dc, saved);
    }
}
