use super::{Color, Pair, Usage};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub opaque: bool,
    pub min_contrast: Option<f32>,
    pub saturation: f32,
    pub brightness: f32,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            opaque: false,
            min_contrast: None,
            saturation: 1.,
            brightness: 1.,
        }
    }
}

impl Color {
    // D2D 在 sRGB 字节上做预乘合成；先合成再测量对比度。
    fn mix(self, other: Self, weight: u32) -> Self {
        let channel =
            |a, b| ((u32::from(a) * (255 - weight) + u32::from(b) * weight + 127) / 255) as u8;
        Self {
            r: channel(self.r, other.r),
            g: channel(self.g, other.g),
            b: channel(self.b, other.b),
            ..self
        }
    }

    pub(super) fn over(self, base: Self) -> Self {
        if self.a == 255 {
            self
        } else {
            base.mix(self, self.a.into())
        }
    }

    fn luminance(self) -> f32 {
        // 只对 256 个 sRGB 输入做一次幂运算。加上 WCAG 偏置后即可直接相除。
        static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
            std::array::from_fn(|i| {
                let s = i as f32 / 255.;
                if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            })
        });
        let table = &*LINEAR;
        0.05 + 0.2126 * table[self.r as usize]
            + 0.7152 * table[self.g as usize]
            + 0.0722 * table[self.b as usize]
    }
}

fn edges(bg: f32) -> [Color; 2] {
    let (black, white) = (Color::ISLAND_BG, Color::TEXT_PRIMARY);
    if bg / 0.05 >= 1.05 / bg {
        [black, white]
    } else {
        [white, black]
    }
}

pub(super) fn contrasting_ink(fill: Color) -> Color {
    edges(fill.luminance())[0]
}

impl Rule {
    pub(super) fn apply(
        self,
        mut color: Color,
        pair: Pair,
        usage: Usage,
        high_contrast: bool,
    ) -> Color {
        // 显式隐藏的内容不能被 opaque 或高对比度设置重新显示。
        if color.a == 0 {
            return color;
        }
        let mut minimum = self.min_contrast.unwrap_or(match usage {
            Usage::Text => 4.5,
            Usage::Icon | Usage::Series | Usage::Stroke => 3.,
            _ => 1.,
        });
        let high = high_contrast && !matches!(usage, Usage::Fill | Usage::Decoration);
        if high {
            minimum = minimum.max(if usage == Usage::Text { 7. } else { 4.5 });
        }
        if self.opaque || high {
            color.a = 255;
        }
        if self.saturation != 1. || self.brightness != 1. {
            // 与图像滤镜相同，先调饱和度再调亮度。用 f64 容纳两个有限 f32 倍率的乘积。
            let [r, g, b] = [color.r, color.g, color.b].map(f64::from);
            let gray = g + 0.0722 * (b - g) + 0.2126 * (r - g);
            [color.r, color.g, color.b] = [r, g, b].map(|v| {
                let c = gray + (v - gray) * f64::from(self.saturation);
                (c * f64::from(self.brightness)).round() as u8
            });
        }
        if minimum <= 1. {
            return color;
        }
        let bg = pair.fill.luminance();
        let meets = |candidate: Color| {
            let fg = candidate.over(pair.fill).luminance();
            (fg.max(bg) / fg.min(bg)).next_up() >= minimum
        };
        if meets(color) {
            return color;
        }
        // 向黑或白混合以保留色相。透明度可能让两端都达不到目标，此时沿用配套前景。
        let edges = edges(bg);
        for edge in edges {
            if meets(Color { a: color.a, ..edge }) {
                return search(color, edge, meets);
            }
        }
        if high {
            edges[0]
        } else if self.opaque {
            pair.on_fill.with_alpha(1.)
        } else {
            pair.on_fill
        }
    }
}

// sRGB 通道只有 256 档，最多二分八次。对最终的量化值判定，避免舍入后跌破目标。
fn search(color: Color, edge: Color, meets: impl Fn(Color) -> bool) -> Color {
    let (mut lo, mut hi) = (0, 255);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if meets(color.mix(edge, mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    color.mix(edge, hi)
}
