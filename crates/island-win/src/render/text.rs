mod scroll;

use crate::native::FONTS;
use island_core::{
    TextMeasurer,
    layout::{ScrollRun, SpanRun},
    theme::palette::Usage,
    view::{Color, NEWLINES, ScrollStyle, Size, Text, TextMetrics, TextSpan, TextStyle, Truncate},
};
use std::{
    cell::{Cell, RefCell, RefMut},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;
use windows::{
    Win32::{Foundation::ERROR_INSUFFICIENT_BUFFER, Graphics::DirectWrite::*},
    core::{HSTRING, Interface, PCWSTR, Result, w},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Face {
    // 只有交接帧指定冻结的实际字号；普通测量和绘制共用角色的目标排版。
    Text(TextStyle, Option<f32>),
    Icon(f32),
}

impl Face {
    pub(super) fn text(style: TextStyle) -> Self {
        Self::Text(style, None)
    }
}

// 格式按实际字体和度量共享。滚动正文可能来自旧主题，不能在补排时再读当前主题。
#[derive(Clone, PartialEq)]
struct Font {
    family: Option<Arc<str>>,
    metrics: TextMetrics,
    icon: bool,
}

const WIDTH_TOLERANCE: f32 = 1e-3;

fn grapheme_ends(text: &str) -> impl Iterator<Item = u32> {
    text.graphemes(true).scan(0, |end, g| {
        *end += g.encode_utf16().count() as u32;
        Some(*end)
    })
}

// DirectWrite 可能拆开旗帜和带肤色的组合 emoji，也可能把多个字素连成一个字形。
// 只在两者共同的边界截断，记录 UTF-16 位置和到前一边界的实际字宽。
fn cuts(layout: &IDWriteTextLayout1, text: &str, length: u32) -> Result<Vec<(u32, f32)>> {
    let mut clusters = vec![DWRITE_CLUSTER_METRICS::default(); length as usize];
    let mut count = 0;
    // SAFETY: 每个字形簇至少占一个 UTF-16 单元，缓冲覆盖整段。
    unsafe { layout.GetClusterMetrics(Some(&mut clusters), &mut count)? };
    let mut cuts = Vec::with_capacity(count as usize + 1);
    cuts.push((0, 0.));
    let mut ends = grapheme_ends(text);
    let (mut end, mut offset, mut advance) = (0, 0, 0.);
    for c in &clusters[..count as usize] {
        offset += u32::from(c.length);
        advance += c.width;
        while end < offset {
            end = ends.next().expect("字形簇和字素来自同一段原文");
        }
        if end == offset {
            cuts.push((offset, advance));
            advance = 0.;
        }
    }
    Ok(cuts)
}

// 用同一字体的原生省略号替换原文区间，不拼接字符串，片段仍可按原始位置命中。
fn elide(
    layout: &IDWriteTextLayout1,
    text: &str,
    length: u32,
    width: f32,
    mode: Truncate,
) -> Result<()> {
    let limit = width + WIDTH_TOLERANCE;
    // SAFETY: 排版尚未进入缓存，省略号来自自身格式，替换区间仅在原文字形边界间移动。
    unsafe {
        // 原生尾省略可能强留首字母，ASCII 也必须检查省略号右边界。
        if mode == Truncate::Tail {
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            layout.HitTestTextPosition(length - 1, false, &mut 0., &mut 0., &mut hit)?;
            if !hit.isTrimmed.as_bool()
                || (hit.left + hit.width <= limit
                    && (text.is_ascii()
                        || hit.textPosition == 0
                        || grapheme_ends(text).any(|p| p == hit.textPosition)))
            {
                return Ok(());
            }
        }
        let mut sign = None;
        layout.GetTrimming(&mut DWRITE_TRIMMING::default(), &mut sign)?;
        let sign = sign.expect("文字格式已配置省略号");
        layout.SetTrimming(&DWRITE_TRIMMING::default(), None)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        if metrics.widthIncludingTrailingWhitespace <= limit {
            return Ok(());
        }
        let room = limit - sign.GetMetrics()?.width;
        if room < 0. {
            // 连省略号都容不下，不能只露出半个字形。
            return layout.SetMaxWidth(0.);
        }
        let cuts = cuts(layout, text, length)?;
        let (mut start, mut end) = (0, cuts.len() - 1);
        let (mut left, mut right) = (0., 0.);
        // 按实际字宽平衡两端；同宽时先保留后缀，空间不足时仍可辨认文件扩展名。
        while start + 1 < end {
            let free = room - left - right;
            let (first, last) = (cuts[start + 1].1, cuts[end].1);
            if first <= free
                && (mode == Truncate::Tail
                    || mode == Truncate::Middle && (left < right || last > free))
            {
                start += 1;
                left += first;
            } else if mode != Truncate::Tail && last <= free {
                end -= 1;
                right += last;
            } else {
                break;
            }
        }
        // 断开连写或移动制表符会改变字宽；若重排仍超宽，从较长一侧再收一个完整字形。
        loop {
            layout.SetInlineObject(
                &sign,
                DWRITE_TEXT_RANGE {
                    startPosition: cuts[start].0,
                    length: cuts[end].0 - cuts[start].0,
                },
            )?;
            layout.GetMetrics(&mut metrics)?;
            if metrics.width <= limit {
                return Ok(());
            }
            if start == 0 && end + 1 == cuts.len() {
                // 正字距也会加在内联省略号上，临界宽度下仍可能放不下。
                return layout.SetMaxWidth(0.);
            }
            if start > 0 && (left >= right || end + 1 == cuts.len()) {
                left -= cuts[start].1;
                start -= 1;
            } else {
                end += 1;
                right -= cuts[end].1;
            }
        }
    }
}

#[derive(Default)]
pub(super) struct SpanStyle<'a> {
    pub spans: &'a [TextSpan],
    // 测量时还没有强调色；绘制时才需要区分画刷的两种颜色。
    pub colors: Option<[Color; 2]>,
}

// 只缓存影响画刷绑定的样式；进度值和时钟锚点从当前快照采样，拖动进度无需重排。
type SpanKey = (Range<u32>, Option<Color>, bool, bool);

fn span_key(s: &TextSpan) -> SpanKey {
    (s.range.clone(), s.color, s.highlight, s.progress.is_some())
}

// 调度和画刷必须看到相同的字形簇。省略号、换行和被行框完全裁掉的部分都不计入。
pub(super) fn span_hits<'a>(
    layout: &IDWriteTextLayout1,
    size: Size,
    span: &TextSpan,
    hits: &'a mut Vec<DWRITE_HIT_TEST_METRICS>,
) -> Result<&'a mut [DWRITE_HIT_TEST_METRICS]> {
    // SAFETY: 区间来自排版原文的 UTF-16 位置，缓冲不足时按系统回传的数量扩容。
    unsafe {
        // 若片段分界落在组合字形内部，整个字形簇沿用首字符的样式。
        let boundary = |offset: u32| -> Result<u32> {
            if offset == 0 {
                return Ok(0);
            }
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            layout.HitTestTextPosition(offset - 1, false, &mut 0., &mut 0., &mut hit)?;
            Ok(hit.textPosition + hit.length)
        };
        let start = boundary(span.range.start)?;
        let end = boundary(span.range.end)?;
        if end <= start {
            return Ok(&mut []);
        }
        let mut count = 0;
        let test = |hits: &mut [_], count: &mut u32| {
            layout.HitTestTextRange(start, end - start, 0., 0., Some(hits), count)
        };
        if let Err(e) = test(hits, &mut count) {
            if e.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() {
                return Err(e);
            }
            hits.resize(count as usize, DWRITE_HIT_TEST_METRICS::default());
            test(hits, &mut count)?;
        }
        let hits = &mut hits[..count as usize];
        if span.progress.is_some() {
            // 跨行和双向文字按原文顺序累计宽度，各区间再按自己的方向扫过。
            hits.sort_unstable_by_key(|h| h.textPosition);
        }
        for h in &mut *hits {
            let x = h.left.max(0.);
            let y = h.top.max(0.);
            h.width = (h.left + h.width).min(size.width) - x;
            h.height = (h.top + h.height).min(size.height) - y;
            h.left = x;
            h.top = y;
        }
        Ok(hits)
    }
}

pub(super) fn visible_hit(hit: &DWRITE_HIT_TEST_METRICS) -> bool {
    hit.isText.as_bool() && !hit.isTrimmed.as_bool() && hit.width > 0. && hit.height > 0.
}

pub(super) struct Entry {
    text: Rc<str>,
    face: Face,
    width: f32,
    lines: u8,
    truncate: Truncate,
    spans: Box<[SpanKey]>,
    bounds: Option<Arc<[SpanRun]>>,
    pub(super) layout: IDWriteTextLayout1,
    pub(super) size: Size,
    pub(super) ink: Option<Box<super::content::TextInk>>,
    used: u64,
}

const LAYOUT_LIMIT: usize = 512;
const KEEP_FRAMES: u64 = 256;

#[derive(Default)]
struct Runs {
    // 同文不同宽度、样式各占一个位置。索引保留匹配顺序，正文只复制一次。
    index: HashMap<Rc<str>, Vec<usize>>,
    entries: Vec<Entry>,
    // 停帧时仍有测量，用访问顺序选最冷项。仅满载未命中时扫描紧凑的序号表。
    access: Vec<u64>,
    sequence: u64,
}

impl Runs {
    fn touch(&mut self, i: usize, frame: u64) -> &mut Entry {
        self.sequence += 1;
        self.access[i] = self.sequence;
        self.entries[i].used = frame;
        &mut self.entries[i]
    }

    fn insert(&mut self, entry: Entry) -> &mut Entry {
        if self.entries.len() == LAYOUT_LIMIT {
            let (cold, _) = self
                .access
                .iter()
                .enumerate()
                .min_by_key(|&(_, t)| t)
                .unwrap();
            self.remove(cold);
        }
        let i = self.entries.len();
        let frame = entry.used;
        self.index.entry(entry.text.clone()).or_default().push(i);
        self.entries.push(entry);
        self.access.push(0);
        self.touch(i, frame)
    }

    fn remove(&mut self, i: usize) {
        self.access.swap_remove(i);
        let removed = self.entries.swap_remove(i);
        let indices = self.index.get_mut(&removed.text).unwrap();
        indices.retain(|&n| n != i);
        if indices.is_empty() {
            self.index.remove(&removed.text);
        }
        // 尾项补到空位，只有它的索引需要改写，含与被删项同文的情况。
        let last = self.entries.len();
        if i != last {
            let indices = self.index.get_mut(&self.entries[i].text).unwrap();
            *indices.iter_mut().find(|n| **n == last).unwrap() = i;
        }
    }

    fn expire(&mut self, frame: u64) {
        // 每帧倒序检查两个位置，256 帧走完一轮；尾项若被搬到已检查的位置，下一轮再查。
        let batch = LAYOUT_LIMIT / KEEP_FRAMES as usize;
        let end = LAYOUT_LIMIT - ((frame - 1) % KEEP_FRAMES) as usize * batch;
        for i in (end - batch..end).rev() {
            if i < self.entries.len() && frame - self.entries[i].used > KEEP_FRAMES {
                self.remove(i);
            }
        }
    }
}

struct Format {
    font: Font,
    wrap: bool,
    format: IDWriteTextFormat3,
    used: u64,
}

struct Cache {
    factory: IDWriteFactory6,
    ui: HSTRING,
    theme: RefCell<Option<Arc<island_core::theme::Theme>>>,
    symbol: HSTRING,
    fallback: IDWriteFontFallback,
    tabular: IDWriteTypography,
    formats: RefCell<Vec<Format>>,
    runs: RefCell<Runs>,
    scroll: RefCell<Vec<scroll::Document>>,
    generation: Cell<u64>,
    error: RefCell<Option<windows::core::Error>>,
}

#[derive(Clone)]
pub(crate) struct TextLayouts(Rc<Cache>);

impl TextLayouts {
    pub fn new() -> Result<Self> {
        // SAFETY: The UI apartment owns the factory. All mappings and family names
        // remain live until DirectWrite has copied them into the fallback builder.
        unsafe {
            let factory: IDWriteFactory6 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let ui = HSTRING::from(FONTS.ui);
            let builder = factory.CreateFontFallbackBuilder()?;
            let ranges = [
                (0x2e80, 0x9fff),
                (0xf900, 0xfaff),
                (0xff00, 0xffef),
                (0x20000, 0x323af),
            ]
            .map(|(first, last)| DWRITE_UNICODE_RANGE { first, last });
            builder.AddMapping(
                &ranges,
                &[w!("Microsoft YaHei UI").0],
                None,
                PCWSTR::null(),
                // 任意字族缺少中文字形时，先查找同字重的微软雅黑，再走系统回退。
                PCWSTR::null(),
                1.,
            )?;
            builder.AddMappings(&factory.GetSystemFontFallback()?)?;
            let tabular = factory.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            Ok(Self(Rc::new(Cache {
                factory,
                ui,
                theme: RefCell::default(),
                symbol: HSTRING::from(FONTS.symbol),
                fallback: builder.CreateFontFallback()?,
                tabular,
                formats: RefCell::default(),
                runs: RefCell::default(),
                scroll: RefCell::default(),
                generation: Cell::default(),
                error: RefCell::default(),
            })))
        }
    }

    pub fn check(&self) -> Result<()> {
        self.0.error.take().map_or(Ok(()), Err)
    }

    pub(super) fn tint(&self, color: Color, usage: Usage) -> Color {
        color.resolve(self.0.theme.borrow().as_deref(), usage)
    }

    pub(super) fn control(&self, color: Color) -> Color {
        // 新主题的控件纯色已是最终色；旧主题仍按原始 RGBA 查表一次。
        color.themed(
            self.0
                .theme
                .borrow()
                .as_deref()
                .filter(|t| t.palette.is_none()),
        )
    }

    pub(super) fn discard_inks(&self) {
        // SetDrawingEffect 让排版持有设备画刷，重建设备时连同绑定中途失败的排版一并丢弃。
        let mut runs = self.0.runs.borrow_mut();
        for i in (0..runs.entries.len()).rev() {
            if !runs.entries[i].spans.is_empty() {
                runs.remove(i);
            }
        }
    }

    // Retain layouts used by active animations. A clock tick alone never wakes the UI.
    pub fn next_frame(&self) -> bool {
        self.0.scroll.borrow_mut().retain(scroll::Document::active);
        let frame = self.0.generation.get() + 1;
        self.0.generation.set(frame);
        self.0.runs.borrow_mut().expire(frame);
        if frame.is_multiple_of(KEEP_FRAMES) {
            self.0
                .formats
                .borrow_mut()
                .retain(|e| frame - e.used <= KEEP_FRAMES);
            true
        } else {
            false
        }
    }

    fn installed(&self, family: &str) -> bool {
        // SAFETY: 只查本机字族，名称与两个输出槽均在同步查询期间有效。
        unsafe {
            let mut exists = Default::default();
            self.0
                .factory
                .GetSystemFontCollection(false, DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE)
                .and_then(|fonts| fonts.FindFamilyName(&HSTRING::from(family), &mut 0, &mut exists))
                .is_ok()
                && exists.as_bool()
        }
    }

    fn font(&self, face: Face) -> Font {
        match face {
            Face::Text(role, size) => {
                let theme = self.0.theme.borrow();
                let mut metrics = role.themed(theme.as_deref());
                if let Some(size) = size {
                    metrics.line_height *= size / metrics.size;
                    metrics.size = size;
                }
                Font {
                    family: theme.as_ref().and_then(|t| role.font(t)).cloned(),
                    metrics,
                    icon: false,
                }
            }
            Face::Icon(size) => Font {
                family: None,
                metrics: TextMetrics {
                    size,
                    optical_size: size,
                    weight: 400,
                    line_height: size,
                    tracking: 0.,
                    tabular: false,
                },
                icon: true,
            },
        }
    }

    fn format(&self, font: &Font, wrap: bool) -> Result<IDWriteTextFormat3> {
        let mut formats = self.0.formats.borrow_mut();
        let used = self.0.generation.get();
        if let Some(hit) = formats
            .iter_mut()
            .find(|e| e.font == *font && e.wrap == wrap)
        {
            hit.used = used;
            return Ok(hit.format.clone());
        }
        let custom = font.family.as_deref().map(HSTRING::from);
        let (family, baseline_glyph) = if font.icon {
            (&self.0.symbol, 0xe768)
        } else {
            (custom.as_ref().unwrap_or(&self.0.ui), 0x48)
        };
        let m = font.metrics;
        // SAFETY: 字族和轴值在同步调用期间有效；基线样本与省略号均使用同一工厂的格式。
        unsafe {
            let factory = &self.0.factory;
            // 只传 wght 轴时 GetFontWeight 仍报告 400；只传传统字重时，
            // 可变字体的 550 可能被映射为 600。两处都使用角色解析后的字重。
            let base = IDWriteFactory::CreateTextFormat(
                factory,
                family,
                None,
                DWRITE_FONT_WEIGHT(i32::from(m.weight)),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                m.size,
                w!("en-US"),
            )?;
            let format: IDWriteTextFormat3 = base.cast()?;
            format.SetFontAxisValues(&[
                DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE,
                    value: m.optical_size,
                },
                DWRITE_FONT_AXIS_VALUE {
                    axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                    value: f32::from(m.weight),
                },
            ])?;
            format.SetFontFallback(&self.0.fallback)?;
            format.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            // 在指定行高内居中实际字族的自然行框，文字与符号都按自身基线对齐。
            let sample =
                factory.CreateTextLayout(&[baseline_glyph], &base, m.size * 4., m.size * 4.)?;
            let mut natural = [DWRITE_LINE_METRICS::default()];
            let mut count = 0;
            sample.GetLineMetrics(Some(&mut natural), &mut count)?;
            base.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                m.line_height,
                natural[0].baseline + (m.line_height - natural[0].height) * 0.5,
            )?;
            format.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &factory.CreateEllipsisTrimmingSign(&format)?,
            )?;
            formats.push(Format {
                font: font.clone(),
                wrap,
                format: format.clone(),
                used,
            });
            Ok(format)
        }
    }

    pub(super) fn layout(
        &self,
        text: &str,
        face: Face,
        width: f32,
        lines: u8,
    ) -> Result<(IDWriteTextLayout1, Size)> {
        let entry = self.cached(
            text,
            face,
            width,
            lines,
            Truncate::Tail,
            SpanStyle::default(),
        )?;
        Ok((entry.layout.clone(), entry.size))
    }

    pub(super) fn cached(
        &self,
        text: &str,
        face: Face,
        width: f32,
        lines: u8,
        truncate: Truncate,
        SpanStyle { spans, colors }: SpanStyle<'_>,
    ) -> Result<RefMut<'_, Entry>> {
        let width = width.max(0.);
        let lines = lines.max(1);
        let used = self.0.generation.get();
        // 命中时只散列一次，只有新内容才复制缓存键。
        let runs = self.0.runs.borrow_mut();
        let group = runs.index.get_key_value(text);
        if let Some((_, indices)) = group
            && let Some(&i) = indices.iter().find(|&&i| {
                let e = &runs.entries[i];
                e.face == face
                    && e.lines == lines
                    && e.truncate == truncate
                    && (e.width == width
                        || (e.width >= width && e.size.width <= width + WIDTH_TOLERANCE))
                    && e.spans.iter().cloned().eq(spans.iter().map(span_key))
                    && e.ink.as_ref().is_none_or(|ink| ink.matches(colors))
            })
        {
            return Ok(RefMut::map(runs, |r| r.touch(i, used)));
        }
        // 主题变化清空普通排版。命中时无需再次解析角色、转换字族或计算缩放。
        let font = self.font(face);
        let m = font.metrics;
        // DirectWrite 的自然宽度查询也要传有限值，并为正字距留足空间。
        let extent = (text.len().max(1) as f32 + 1.) * m.size * (4. + m.tracking.max(0.));
        let layout = self.shape(
            text,
            &font,
            width.min(extent),
            usize::from(lines),
            Some(truncate),
        )?;
        // SAFETY: 在排版进入缓存前读取尺寸。
        unsafe {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let measured = Size::new(
                metrics
                    .widthIncludingTrailingWhitespace
                    .min(width)
                    .min(metrics.layoutWidth),
                metrics.height.min(metrics.layoutHeight),
            );
            let text = group.map_or_else(|| Rc::from(text), |(key, _)| key.clone());
            let entry = Entry {
                text,
                face,
                width,
                lines,
                truncate,
                spans: spans.iter().map(span_key).collect(),
                bounds: None,
                layout,
                size: measured,
                ink: None,
                used,
            };
            Ok(RefMut::map(runs, |r| r.insert(entry)))
        }
    }

    fn shape(
        &self,
        text: &str,
        font: &Font,
        width: f32,
        lines: usize,
        truncate: Option<Truncate>,
    ) -> Result<IDWriteTextLayout1> {
        let utf16: Vec<_> = text.encode_utf16().collect();
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: utf16.len() as u32,
        };
        let m = font.metrics;
        let format = self.format(font, lines > 1)?;
        // SAFETY: The layout copies the UTF-16 slice and uses this factory's format.
        unsafe {
            let factory = &self.0.factory;
            let layout: IDWriteTextLayout1 = factory
                .CreateTextLayout(
                    &utf16,
                    &format,
                    width + WIDTH_TOLERANCE,
                    m.line_height * lines as f32,
                )?
                .cast()?;
            if !utf16.is_empty() {
                if m.tabular {
                    layout.SetTypography(&self.0.tabular, range)?;
                }
                let spacing = m.size * m.tracking * 0.5;
                layout.SetCharacterSpacing(spacing, spacing, 0., range)?;
            }
            // 普通多行文字沿用系统省略，滚动正文按实际行首分段，不省略。
            if let Some(truncate) = truncate {
                if !text.is_empty() && lines == 1 && !font.icon && !text.contains(NEWLINES) {
                    elide(&layout, text, range.length, width, truncate)?;
                }
            } else {
                layout.SetTrimming(&DWRITE_TRIMMING::default(), None)?;
            }
            Ok(layout)
        }
    }

    fn cells(&self, text: &str, style: TextStyle, width: f32) -> Result<Option<Vec<(f32, f32)>>> {
        if text.contains(['\r', '\n']) {
            return Ok(None);
        }
        let (layout, _) = self.layout(text, Face::text(style), width, 1)?;
        let mut result = Vec::with_capacity(text.chars().count());
        let mut pos = 0;
        for ch in text.chars() {
            let (mut x, mut y, mut hit) = Default::default();
            // SAFETY: pos is the leading UTF-16 offset of a scalar in this layout.
            unsafe {
                layout.HitTestTextPosition(pos, false, &mut x, &mut y, &mut hit)?;
            }
            // Complex clusters must be painted as a shaped run, never split a ligature.
            if !hit.isText.as_bool()
                || hit.isTrimmed.as_bool()
                || hit.length != ch.len_utf16() as u32
                || hit.bidiLevel != 0
                || x + hit.width > width + WIDTH_TOLERANCE
            {
                return Ok(None);
            }
            result.push((x, hit.width));
            pos += hit.length;
        }
        Ok(Some(result))
    }
}

impl TextMeasurer for TextLayouts {
    fn set_theme(&self, theme: Option<&Arc<island_core::theme::Theme>>) {
        // DirectWrite 会静默替换未安装的字族。只在主题切换时筛掉缺失项，
        // 让普通文字、正文与原生 EDIT 都能继续继承全局字族或原有默认值。
        let mut resolved = theme.cloned();
        if let (Some(source), Some(target)) = (theme, &mut resolved) {
            if source.font.as_ref().is_some_and(|f| !self.installed(f)) {
                Arc::make_mut(target).font = None;
            }
            for (role, style) in source.typography.iter() {
                if style.font.as_ref().is_some_and(|f| !self.installed(f)) {
                    Arc::make_mut(&mut Arc::make_mut(target).typography)
                        .get_mut(role)
                        .expect("主题副本保留所有字号角色")
                        .font = None;
                }
            }
        }
        self.0.theme.replace(resolved);
        self.0.formats.borrow_mut().clear();
        self.0.runs.replace(Runs::default());
        // 旧正文可能还在退场。Document 以实际字族和度量区分，随行索引释放。
        self.0.scroll.borrow_mut().retain(scroll::Document::active);
    }

    fn theme(&self) -> Option<Arc<island_core::theme::Theme>> {
        self.0.theme.borrow().clone()
    }

    fn span_bounds(&self, text: &Text, width: f32) -> Option<Arc<[SpanRun]>> {
        self.cached(
            &text.content,
            Face::text(text.style),
            width,
            text.lines,
            text.truncate,
            SpanStyle {
                spans: &text.spans,
                colors: None,
            },
        )
        .and_then(|mut entry| {
            if entry.bounds.is_none() {
                let mut hits = vec![DWRITE_HIT_TEST_METRICS::default(); 4];
                let mut bounds = Vec::with_capacity(text.spans.len());
                for (index, span) in text.spans.iter().enumerate() {
                    if span.progress.is_none() {
                        continue;
                    }
                    for h in span_hits(&entry.layout, entry.size, span, &mut hits)? {
                        if visible_hit(h) {
                            bounds.push(SpanRun {
                                span: index,
                                left: h.left,
                                width: h.width,
                                rtl: h.bidiLevel % 2 != 0,
                            });
                        }
                    }
                }
                entry.bounds = Some(bounds.into());
            }
            Ok(entry.bounds.clone())
        })
        .unwrap_or_else(|e| {
            self.0.error.replace(Some(e));
            None
        })
    }

    fn scroll_lines(&self, content: &Arc<str>, style: &ScrollStyle, width: f32) -> Arc<[usize]> {
        self.index_scroll(content, style, width)
    }

    fn refine_scroll(&self, run: &ScrollRun, range: Range<usize>) -> (Option<Arc<[usize]>>, bool) {
        self.wrap_scroll(run, range).unwrap_or_else(|e| {
            self.0.error.replace(Some(e));
            (None, false)
        })
    }

    fn prepare_scroll(&self, run: &ScrollRun, range: Range<usize>) {
        if let Err(e) = self.cache_scroll(run, range) {
            self.0.error.replace(Some(e));
        }
    }

    fn measure_text(&self, text: &Text, max_width: f32, lines: u8) -> Size {
        self.cached(
            &text.content,
            Face::text(text.style),
            max_width,
            lines,
            text.truncate,
            SpanStyle {
                spans: &text.spans,
                colors: None,
            },
        )
        .map(|e| e.size)
        .unwrap_or_else(|e| {
            self.0.error.replace(Some(e));
            Size::default()
        })
    }

    fn measure(&self, text: &str, style: TextStyle, max_width: f32, lines: u8) -> Size {
        self.layout(text, Face::text(style), max_width, lines)
            .map(|(_, s)| s)
            .unwrap_or_else(|e| {
                self.0.error.replace(Some(e));
                Size::default()
            })
    }
    fn measure_cells(
        &self,
        text: &str,
        style: TextStyle,
        max_width: f32,
    ) -> Option<Vec<(f32, f32)>> {
        self.cells(text, style, max_width).unwrap_or_else(|e| {
            self.0.error.replace(Some(e));
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::Apartment;

    #[test]
    fn layout_limit_counts_variants_and_keeps_hot_runs_without_frames() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        let face = Face::text(TextStyle::Label);
        let hot = layouts.layout("同文", face, 80., 1)?.0;
        for i in 1..LAYOUT_LIMIT {
            layouts.layout("同文", face, 80. + i as f32, 1)?;
        }
        assert_eq!(layouts.0.runs.borrow().index["同文"].len(), LAYOUT_LIMIT);
        for i in 0..2 * LAYOUT_LIMIT {
            assert_eq!(layouts.layout("同文", face, 80., 1)?.0, hot);
            layouts.layout(&i.to_string(), face, 80., 1)?;
            let runs = layouts.0.runs.borrow();
            assert_eq!(runs.entries.len(), LAYOUT_LIMIT);
            assert_eq!(
                runs.index["同文"].len(),
                (LAYOUT_LIMIT - 1).saturating_sub(i).max(1)
            );
        }
        let runs = layouts.0.runs.borrow();
        assert_eq!(runs.index.len(), LAYOUT_LIMIT);
        assert!(!runs.index.contains_key("0"));
        drop(runs);
        layouts.set_theme(None);
        assert!(layouts.0.runs.borrow().entries.is_empty());
        assert_ne!(layouts.layout("同文", face, 80., 1)?.0, hot);
        Ok(())
    }

    #[test]
    fn expired_layouts_leave_in_small_batches_and_hits_refresh_their_age() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        let face = Face::text(TextStyle::Label);
        for i in 0..LAYOUT_LIMIT {
            layouts.layout(&i.to_string(), face, 80., 1)?;
        }
        let mut count = LAYOUT_LIMIT;
        for frame in 1..=3 * KEEP_FRAMES {
            assert_eq!(layouts.next_frame(), frame.is_multiple_of(KEEP_FRAMES));
            let left = layouts.0.runs.borrow().entries.len();
            assert!(count - left <= 2);
            count = left;
            if frame == KEEP_FRAMES {
                assert_eq!(left, LAYOUT_LIMIT);
                layouts.layout("0", face, 80., 1)?;
            } else if frame == 2 * KEEP_FRAMES {
                assert_eq!(left, 1);
                assert!(layouts.0.runs.borrow().index.contains_key("0"));
            }
        }
        assert_eq!(count, 0);
        assert!(layouts.0.runs.borrow().index.is_empty());
        Ok(())
    }

    #[test]
    fn text_progress_reuses_layout_across_clock_and_value_changes() -> Result<()> {
        use island_core::clock::{Clock, ProgressBinding};
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        let layout = |progress| -> Result<_> {
            let style = SpanStyle {
                spans: &[TextSpan {
                    range: 0..2,
                    color: Some(Color::TEXT_PRIMARY),
                    highlight: true,
                    progress,
                }],
                colors: Some([Color::TEXT_PRIMARY, Color::ACCENT_DEFAULT]),
            };
            let face = Face::text(TextStyle::Title);
            let entry = layouts.cached("文字", face, 80., 1, Truncate::Tail, style)?;
            Ok(entry.layout.clone())
        };
        let clock = Clock::new(std::time::Duration::ZERO, 0., 1.).unwrap();
        let first = layout(clock.progress(0., 2000.))?;
        assert_eq!(first, layout(clock.progress(500., 1500.))?);
        assert_eq!(first, layout(Some(ProgressBinding::fixed(0.5)))?);
        assert_ne!(first, layout(None)?);
        let plain = layouts
            .layout("文字", Face::text(TextStyle::Title), 80., 1)?
            .0;
        layouts.discard_inks();
        assert_eq!(layouts.0.runs.borrow().entries.len(), 1);
        assert_eq!(
            layouts
                .layout("文字", Face::text(TextStyle::Title), 80., 1)?
                .0,
            plain
        );
        assert_ne!(first, layout(clock.progress(0., 2000.))?);
        Ok(())
    }

    #[test]
    fn single_line_elision_keeps_whole_clusters_and_the_original_utf16_positions() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        let face = Face::text(TextStyle::Label);
        let sample = "甲👩‍💻e\u{301}🇨🇳🫱🏽‍🫲🏿文件文件文件文件文件文件文件文件🫱🏽‍🫲🏿🇨🇳e\u{301}🧑‍💻乙";
        let len = sample.encode_utf16().count() as u32;
        for mode in [Truncate::Head, Truncate::Middle, Truncate::Tail] {
            for width in (18..130).step_by(3) {
                let entry =
                    layouts.cached(sample, face, width as f32, 1, mode, Default::default())?;
                let mut hit = DWRITE_HIT_TEST_METRICS::default();
                let mut metrics = DWRITE_TEXT_METRICS::default();
                // SAFETY: 中央汉字始终位于省略区间，读取同一排版的原文位置与实际占宽。
                unsafe {
                    entry
                        .layout
                        .HitTestTextPosition(len / 2, false, &mut 0., &mut 0., &mut hit)?;
                    entry.layout.GetMetrics(&mut metrics)?;
                }
                assert!(
                    hit.isTrimmed.as_bool() || !hit.isText.as_bool(),
                    "{mode:?} {width}: {hit:?}"
                );
                assert!(
                    metrics.width <= width as f32 + WIDTH_TOLERANCE,
                    "{mode:?} {width}: {metrics:?}"
                );
                let left = hit.textPosition;
                let right = len - left - hit.length;
                for kept in [left, right] {
                    assert!(
                        matches!(kept, 0 | 1 | 6 | 8 | 12 | 21..),
                        "{mode:?} {width}: {left}/{right}"
                    );
                }
                if width >= 52 {
                    assert_eq!(right > 0, mode != Truncate::Tail);
                    assert_eq!(left > 0, mode != Truncate::Head);
                }
            }
            let narrow = layouts.cached(sample, face, 1., 1, mode, Default::default())?;
            assert_eq!(narrow.size.width, 0.);
        }
        let plain = layouts.layout(sample, face, 84., 1)?.0;
        let middle = layouts
            .cached(sample, face, 84., 1, Truncate::Middle, Default::default())?
            .layout
            .clone();
        assert_ne!(plain, middle);
        assert_eq!(
            layouts
                .cached(sample, face, 84., 1, Truncate::Middle, Default::default())?
                .layout,
            middle
        );
        for (s, lines) in [(sample, 2), ("一\n二", 1)] {
            let entry = layouts.cached(s, face, 72., lines, Truncate::Head, Default::default())?;
            let mut sign = None;
            // SAFETY: 两个样本都包含首字符。
            unsafe { entry.layout.GetInlineObject(0, &mut sign, None)? };
            assert!(sign.is_none());
        }
        Ok(())
    }

    #[test]
    fn narrow_ascii_tail_reserves_the_whole_ellipsis() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        for width in [12.5, 15.] {
            let (layout, size) = layouts.layout(
                "WiiiiiWWWWWWWWxxxxx",
                Face::text(TextStyle::Label),
                width,
                1,
            )?;
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: 首个 W 与省略号不能同时放下，首字符应被完整的省略号替换。
            unsafe { layout.HitTestTextPosition(0, false, &mut 0., &mut 0., &mut hit)? };
            assert!(
                hit.isTrimmed.as_bool() || !hit.isText.as_bool(),
                "{width}: {hit:?}"
            );
            assert!(hit.width > 0. && hit.left + hit.width <= size.width + WIDTH_TOLERANCE);
        }
        Ok(())
    }

    #[test]
    fn elision_rechecks_advances_after_reshaping() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        for text in [
            "TiAVffiFontDisplay.doc",
            "تجربة لقياس الخط 2025",
            "中文\t文件目录覆盖\t扩展名",
        ] {
            for mode in [Truncate::Head, Truncate::Middle] {
                for w in (24..144).step_by(3) {
                    let entry = layouts.cached(
                        text,
                        Face::text(TextStyle::Title),
                        w as f32,
                        1,
                        mode,
                        Default::default(),
                    )?;
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    // SAFETY: 直接复核排版宽度，不用宿主已钳制的测量值。
                    unsafe { entry.layout.GetMetrics(&mut metrics)? };
                    assert!(
                        metrics.width <= w as f32 + WIDTH_TOLERANCE,
                        "{text}: {mode:?}, {w}: {metrics:?}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn formats_are_shared_across_content_and_width_but_preserve_wrapping() -> Result<()> {
        let _apartment = Apartment::init()?;
        let layouts = TextLayouts::new()?;
        let face = Face::text(TextStyle::Title);
        for i in 0..32 {
            layouts.layout(&format!("标题 {i}"), face, 48. + i as f32, 1)?;
        }
        let first = layouts.format(&layouts.font(face), false)?;
        assert_eq!(layouts.0.formats.borrow().len(), 1);
        layouts.layout("换行换行换行", face, 42., 3)?;
        let wrapped = layouts.format(&layouts.font(face), true)?;
        assert_ne!(first, wrapped);
        assert_eq!(layouts.0.formats.borrow().len(), 2);
        // SAFETY: Both cached formats belong to this apartment's DirectWrite factory.
        unsafe {
            assert_eq!(first.GetWordWrapping(), DWRITE_WORD_WRAPPING_NO_WRAP);
            assert_eq!(wrapped.GetWordWrapping(), DWRITE_WORD_WRAPPING_WRAP);
        }
        Ok(())
    }
}
