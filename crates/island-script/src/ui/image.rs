mod effects;
#[cfg(test)]
mod tests;

use self::effects::Effects;
use super::{
    options::{Finite, Options},
    tree::leaf,
};
use crate::native::handle_value;
use island_core::{
    layout::Slot,
    view::{Color, DecodedImage, Image, ImageFit, Key, Size, View, ViewKind},
};
use mlua::{
    AnyUserData, Error, ExternalResult, FromLua, Lua, LuaString, Result, Table, UserData,
    UserDataMethods, Value,
};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::Path,
    ptr,
    rc::Rc,
    sync::{Arc, Weak},
};
use windows::Win32::{Graphics::Imaging::*, System::Com::*, UI::WindowsAndMessaging::HICON};

type Pixels = (u32, u32);
type Target = (Option<Size>, ImageFit);

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
// 同一插件的 View 原图与派生纹理共用预算，包含 Lua 和宿主快照仍在使用的像素。
const MAX_LIVE_PIXELS: u64 = 2 * MAX_PIXELS;
const MAX_IMAGES: usize = 256;

fn read_image(path: &Path, limit: usize) -> Result<Vec<u8>> {
    // 文件可在读取中增长，限制实际读取量，不能只信 metadata。
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    if limit > MAX_BYTES {
        // 大纹理先排除 WIC 长度字段放不下的文件，按实际大小尝试预留，避免逐次扩容。
        let len = file.metadata()?.len();
        if len > limit as u64 {
            return Err(Error::runtime("主题纹理超出 WIC 内存流长度范围"));
        }
        bytes.try_reserve_exact(len as usize).into_lua_err()?;
    }
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl crate::PluginSpec {
    /// 仅在后台线程调用。离线插件的 Header 图标复用 ui.image 解码，不创建 VM。
    pub fn decode_icon(
        &self,
        size_dip: f32,
    ) -> std::result::Result<Option<Arc<DecodedImage>>, String> {
        let Some(island_core::prefs::PluginIcon::Asset(path)) = &self.icon else {
            return Ok(None);
        };
        if !size_dip.is_finite() || size_dip <= 0. {
            return Err("expected a positive icon size".into());
        }
        let path = self.source.with_file_name(path.as_ref());
        let bytes = read_image(&path, MAX_BYTES).map_err(|e| e.to_string())?;
        decode_image(&bytes, Some(Size::new(size_dip, size_dip))).map(Some)
    }
}

/// 宿主更新提示和离线 Header 在后台复用 ui.image 的 WIC 路径。
pub fn decode_image(
    bytes: &[u8],
    size: Option<Size>,
) -> std::result::Result<Arc<DecodedImage>, String> {
    decode_fitted(bytes, (size, ImageFit::Stretch))
}

pub(crate) fn decode_fitted(
    bytes: &[u8],
    target: Target,
) -> std::result::Result<Arc<DecodedImage>, String> {
    let _com = match crate::pump::Apartment::new() {
        Ok(apartment) => Some(apartment),
        // 文件选择等后台服务可能已初始化 STA；复用其 COM，不配对释放调用者的引用。
        Err(e) if e.code() == windows::Win32::Foundation::RPC_E_CHANGED_MODE => None,
        Err(e) => return Err(e.to_string()),
    };
    Decoder::new(None)
        .and_then(|mut decoder| decoder.encoded(bytes, target))
        .map_err(|e| e.to_string())
}

fn image_size(opts: &Options) -> Result<Option<Size>> {
    let size = match opts.get::<Value>("size")? {
        None => return Ok(None),
        Some(Value::Table(t)) => Size::new(t.get::<Finite>("w")?.0, t.get::<Finite>("h")?.0),
        Some(value) => {
            let side = Finite::parse(value)?.0;
            Size::new(side, side)
        }
    };
    if size.width <= 0. || size.height <= 0. {
        return Err(Error::runtime("image size must be positive"));
    }
    Ok(Some(size))
}

pub(crate) fn pixel_size((size, fit): Target, natural: Pixels) -> Pixels {
    let Some(size) = size else { return natural };
    // 覆盖最高 250% DPI，不放大原图。只有旧的拉伸模式允许两轴独立预缩放。
    let w = (size.width * 2.5).ceil();
    let h = (size.height * 2.5).ceil();
    let (x, y) = (natural.0 as f32, natural.1 as f32);
    let k = match fit {
        ImageFit::Stretch => return ((w as u32).min(natural.0), (h as u32).min(natural.1)),
        ImageFit::Contain => (w / x).min(h / y),
        ImageFit::Cover | ImageFit::Avatar => (w / x).max(h / y),
    }
    .min(1.);
    (
        (x * k).round().max(1.) as u32,
        (y * k).round().max(1.) as u32,
    )
}

struct ImageSource {
    pixels: Arc<DecodedImage>,
    dominant: OnceCell<Option<Color>>,
}

pub(crate) fn theme_textures(dir: &Path, rows: Table) -> Result<Vec<Arc<DecodedImage>>> {
    // ps_5_0 的 t0..t3 已留给正文、上一 Pass、历史帧和桌面。先检查数量，避免无用的文件读取。
    if rows.raw_len() > 124 {
        return Err(Error::runtime("textures 超出 D3D11 纹理槽容量"));
    }
    // 每次 apply 只在本次快照内去重，不能把直接加载的纹理放进 View 的弱缓存和预算。
    let mut decoder = None;
    super::read_array(rows, |src| match src {
        Source::Resource(image) => Ok(image),
        Source::Icon(_) => Err(Error::runtime(
            "主题纹理的 HICON 需先用 ui.image_source 拷贝",
        )),
        _ => {
            let decoder = match decoder.as_mut() {
                Some(d) => d,
                None => decoder.insert(Decoder::for_theme()?),
            };
            decoder.load(dir, src, (None, ImageFit::Stretch))
        }
    })
}

impl UserData for ImageSource {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("accent", |_, this, opts: Options| {
            // 取色发生在插件线程，没有可用于解析引用的主题或底面。
            let background = opts.raw_color("background")?.unwrap_or(Color::ISLAND_BG);
            let contrast = opts
                .get("contrast")?
                .map(super::options::number)
                .transpose()?
                .unwrap_or(4.5);
            if !(1. ..=21.).contains(&contrast) {
                return Err(Error::runtime("accent contrast must be from 1 to 21"));
            }
            let fallback = opts.get::<String>("fallback")?;
            if let Some(s) = &fallback {
                super::options::color(s)?;
            }
            let sampled = this.dominant.get_or_init(|| dominant(&this.pixels));
            let picked = sampled.and_then(|c| contrasting(c, background, contrast as f32));
            // 只调整取样结果，作者明确给出的回退色（包括透明度）原样返回。
            if picked.is_none()
                && let Some(s) = fallback
            {
                return Ok(s);
            }
            let Color { r, g, b, .. } = picked.unwrap_or(Color::ACCENT_DEFAULT);
            Ok(format!("#{r:02X}{g:02X}{b:02X}"))
        });
    }
}

fn dominant(image: &DecodedImage) -> Option<Color> {
    // 至多 64×64 个网格中心。按直通 RGB 分桶，按覆盖度累加预乘分量，透明边缘不会染黑主色。
    let mut bins = [[0u32; 4]; 512];
    let samples = |n: u32| {
        let count = n.min(64);
        (0..count).map(move |i| (2 * i + 1) * n / (2 * count))
    };
    let pixels = image.bgra.as_chunks::<4>().0;
    for y in samples(image.height) {
        for x in samples(image.width) {
            let [b, g, r, a] = pixels[(y * image.width + x) as usize].map(u32::from);
            if a < 16 {
                continue;
            }
            let [r, g, b] = [r, g, b].map(|v| v.min(a));
            let bucket = |v| ((v * 255 / a) >> 5) as usize;
            let bin = &mut bins[bucket(r) << 6 | bucket(g) << 3 | bucket(b)];
            for (sum, v) in bin.iter_mut().zip([r, g, b, a]) {
                *sum += v;
            }
        }
    }
    bins.into_iter()
        .filter(|b| b[3] > 0)
        .filter_map(|[r, g, b, a]| {
            let [r, g, b] = [r, g, b].map(|v| ((v * 255 + a / 2) / a) as u8);
            // 灰阶图没有可靠色相；兼顾颜色覆盖面积和鲜艳度，避免一粒噪点主导色板。
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            (chroma >= 16).then_some((
                a * u32::from(chroma),
                Color::rgba(u32::from_be_bytes([r, g, b, 255])),
            ))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, c)| c)
}

fn contrasting(c: Color, background: Color, contrast: f32) -> Option<Color> {
    // 黑底对比度的比值正好是两色间的 WCAG 对比度；半透明背景先叠在岛的黑底上。
    let bg = background.contrast_on_black();
    let meets = |candidate: Color| {
        let fg = candidate.contrast_on_black();
        // f32 计算纯白与纯黑会得到 20.999998，允许最后一位舍入误差以保留 21:1 边界。
        (fg.max(bg) / fg.min(bg)).next_up() >= contrast
    };
    if meets(c) {
        return Some(c);
    }
    // 二分找刚好达标的混白或混黑量；中灰背景上的极高要求可能两边都达不到。
    let edge = if meets(Color::TEXT_PRIMARY) {
        255
    } else if meets(Color::ISLAND_BG) {
        0
    } else {
        return None;
    };
    let mix = |t: u32| {
        let [r, g, b] =
            [c.r, c.g, c.b].map(|v| ((u32::from(v) * (255 - t) + edge * t + 127) / 255) as u8);
        Color { r, g, b, ..c }
    };
    let (mut lo, mut hi) = (0, 255);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if meets(mix(mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(mix(hi))
}

enum Source {
    Path(String),
    Bytes(LuaString),
    Icon(HICON),
    Resource(Arc<DecodedImage>),
}

impl FromLua for Source {
    fn from_lua(value: Value, lua: &Lua) -> Result<Self> {
        // 参数类型错误不是图像加载失败，不能被占位或回退吞掉。
        match value {
            Value::String(path) => Ok(Self::Path(path.to_str()?.to_owned())),
            Value::UserData(data) => {
                Ok(Self::Resource(data.borrow::<ImageSource>()?.pixels.clone()))
            }
            Value::Table(t) => match (t.get("bytes")?, t.get("hicon")?) {
                (Value::String(bytes), Value::Nil) => Ok(Self::Bytes(bytes)),
                (Value::Nil, h) if !h.is_nil() => {
                    Ok(Self::Icon(HICON(handle_value(lua, h)? as *mut _)))
                }
                _ => Err(Error::runtime("expected image bytes or an HICON")),
            },
            _ => Err(Error::runtime(
                "expected an image source, path, bytes or an HICON",
            )),
        }
    }
}

pub(super) fn install(lua: &Lua, ui: &Table, source_dir: &Path) -> Result<()> {
    let dir = source_dir.to_owned();
    let mut decoder = None;
    // 资源、图片与头像组共用插件线程上的 WIC 工厂与像素预算。
    let build = lua.create_function_mut(
        move |lua, (name, source, opts): (LuaString, Value, Options)| {
            let shared = match decoder.as_ref() {
                Some(d) => d,
                None => decoder.insert(Rc::new(RefCell::new(Decoder::new(Some(lua))?))),
            };
            let mut decoder = shared.try_borrow_mut().into_lua_err()?;
            if name == "image_source" {
                let src = Source::from_lua(source, lua)?;
                return lua.create_userdata(ImageSource {
                    pixels: decoder.load(&dir, src, (None, ImageFit::Stretch))?,
                    dominant: OnceCell::new(),
                });
            }
            if name == "avatar_group" {
                let kind = decoder.avatar_group(&dir, Table::from_lua(source, lua)?, &opts)?;
                return leaf(lua, &opts, kind);
            }
            let fit = match opts.get::<String>("fit")?.as_deref() {
                None | Some("stretch") => ImageFit::Stretch,
                Some("cover") => ImageFit::Cover,
                Some("contain") => ImageFit::Contain,
                _ => return Err(Error::runtime("unknown image fit")),
            };
            let effects = Effects::parse(&opts)?;
            let target = (image_size(&opts)?, fit);
            let src = Option::from_lua(source, lua)?;
            let image = decoder.image(&dir, src, &opts, target)?;
            let element = leaf(lua, &opts, ViewKind::Image(image))?;
            if let Some(effects) = effects {
                // 同一 View 可同时用于正文与背景。只延后依赖目标尺寸的处理，不延后读取或句柄拷贝。
                element.set_user_value(lua.create_any_userdata((effects, shared.clone()))?)?;
            }
            Ok(element)
        },
    )?;
    for name in ["image_source", "image", "avatar_group"] {
        ui.set(name, build.bind(name)?)?;
    }
    Ok(())
}

pub(super) fn layer(
    element: &AnyUserData,
    image: &Image,
    slot: Slot,
    design_size: Size,
) -> Result<ViewKind> {
    let mut image = image.clone();
    let size = if slot.is_background() {
        image.fit = ImageFit::Cover;
        design_size
    } else {
        image.size.unwrap_or(design_size)
    };
    if let Some(data) = element.user_value::<Option<AnyUserData>>()? {
        let settings = data.borrow::<(Effects, Rc<RefCell<Decoder>>)>()?;
        let (effects, decoder) = &*settings;
        image.source = decoder
            .try_borrow_mut()
            .into_lua_err()?
            .process(&image, size, *effects)?;
    }
    Ok(ViewKind::Image(image))
}

fn placeholder(color: Color) -> Arc<DecodedImage> {
    // shortcut: 原图和头像的占位只保留种子像素，若需随主题重绘，须给 Image 增加占位画刷。
    let premultiply = |v: u8| ((u16::from(v) * u16::from(color.a) + 127) / 255) as u8;
    let bgra = [
        premultiply(color.b),
        premultiply(color.g),
        premultiply(color.r),
        color.a,
    ];
    Arc::new(DecodedImage {
        natural: (1, 1),
        width: 1,
        height: 1,
        source_hash: source_hash(("placeholder", bgra)),
        opaque: color.a == 255,
        bgra: Box::new(bgra),
    })
}

struct Variants {
    natural: Pixels,
    decoded: HashMap<Pixels, Weak<DecodedImage>>,
}

struct Decoder {
    cache: HashMap<u64, Variants>,
    factory: IWICImagingFactory,
    lua: Option<mlua::WeakLua>,
    theme_textures: bool,
}

impl Decoder {
    fn for_theme() -> Result<Self> {
        Ok(Self {
            theme_textures: true,
            ..Self::new(None)?
        })
    }

    fn new(lua: Option<&Lua>) -> Result<Self> {
        // SAFETY: The plugin message pump owns an MTA reference until after the VM is dropped.
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .into_lua_err()?;
        Ok(Self {
            cache: HashMap::new(),
            factory,
            lua: lua.map(Lua::weak),
            theme_textures: false,
        })
    }

    fn avatar_group(&mut self, dir: &Path, items: Table, opts: &Options) -> Result<ViewKind> {
        let limit = opts.number("limit")?.unwrap_or(4.);
        if limit.fract() != 0. || !(1. ..=8.).contains(&limit) {
            return Err(Error::runtime(
                "avatar limit must be an integer from 1 to 8",
            ));
        }
        let side = opts.number("size")?.unwrap_or(22.);
        if !(1. ..=64.).contains(&side) {
            return Err(Error::runtime("avatar size must be from 1 to 64"));
        }
        let target = (Some(Size::new(side, side)), ImageFit::Avatar);
        // 先截断再访问成员，未显示的项不触发 I/O、句柄拷贝或解码。
        let count = items.raw_len().min(limit as usize);
        let mut avatars = Vec::with_capacity(count);
        for i in 1..=count {
            let item = Options(Some(items.raw_get(i)?));
            let image = self.image(dir, item.get("src")?, &item, target)?;
            let mut avatar = View::new(ViewKind::Image(image));
            avatar.common.key = item.get::<String>("key")?.map(|k| Key(k.into()));
            avatars.push(avatar);
        }
        Ok(ViewKind::AvatarGroup(avatars.into()))
    }

    fn image(
        &mut self,
        dir: &Path,
        src: Option<Source>,
        opts: &Options,
        (size, mut fit): Target,
    ) -> Result<Image> {
        let avatar = fit == ImageFit::Avatar;
        let color = opts
            .color("placeholder")?
            .or(avatar.then_some(Color::SURFACE_SUBTLE));
        let fallback = opts.get("fallback")?;
        let corner = if avatar {
            size.map(|s| s.width * 0.5)
        } else {
            opts.number("corner")?
        };
        let mut load = |src| self.load(dir, src, (size, fit));
        // nil 表示尚未就绪；只有实际加载失败才尝试一次备用源。
        let mut result = src.map(&mut load);
        if let (Some(Err(_)), Some(fallback)) = (&result, fallback) {
            result = Some(load(fallback));
        }
        let source = match (result, color) {
            (Some(Ok(source)), _) => source,
            (_, Some(color)) => {
                // 占位应填满整个内容框，不能把单像素按 contain 收成正方形。
                if !avatar {
                    fit = ImageFit::Stretch;
                }
                placeholder(color)
            }
            (Some(Err(e)), None) => return Err(e),
            (None, None) => {
                return Err(Error::runtime(
                    "an image without a source needs a placeholder",
                ));
            }
        };
        Ok(Image {
            source,
            size,
            corner,
            fit,
        })
    }

    fn load(&mut self, dir: &Path, src: Source, target: Target) -> Result<Arc<DecodedImage>> {
        match src {
            Source::Path(path) => {
                self.encoded(&read_image(&dir.join(path), self.byte_limit())?, target)
            }
            Source::Bytes(bytes) => self.encoded(&bytes.as_bytes(), target),
            Source::Icon(icon) => self.icon(icon, target),
            Source::Resource(src) => self.resize(&src, target),
        }
    }

    fn resize(&mut self, src: &DecodedImage, target: Target) -> Result<Arc<DecodedImage>> {
        if let Some(hit) = self.lookup(src.source_hash, target) {
            return Ok(hit);
        }
        // SAFETY: 资源只保存 WIC 已校验的完整预乘像素。同步缩放期间 src 始终存活，
        // 不重读文件、借用 Lua 字节或再次访问已归还给插件的 HICON。
        let bitmap = unsafe {
            self.factory.CreateBitmapFromMemory(
                src.width,
                src.height,
                &GUID_WICPixelFormat32bppPBGRA,
                4 * src.width,
                &src.bgra,
            )
        }
        .into_lua_err()?;
        self.decode(&bitmap, src.source_hash, src.natural, target)
    }

    fn process(
        &mut self,
        image: &Image,
        size: Size,
        effects: Effects,
    ) -> Result<Arc<DecodedImage>> {
        let src = &image.source;
        let target = (Some(size), image.fit);
        // 显式 size 已在构造时预缩放；无 size 直到成为背景或正文才知道目标。
        let original = (src.width, src.height);
        let pixels = if original == src.natural {
            pixel_size(target, src.natural)
        } else {
            original
        };
        let radii = effects.radii(pixels, src.natural, size, image.fit);
        let hash = effects.hash(src.source_hash, radii);
        if let Some(hit) = self
            .cache
            .get(&hash)
            .and_then(|v| v.decoded.get(&pixels))
            .and_then(Weak::upgrade)
        {
            return Ok(hit);
        }
        let input = if pixels == original {
            src.clone()
        } else {
            self.resize(src, target)?
        };
        let mut bgra = match Arc::try_unwrap(input) {
            // 新缩放出的临时纹理没有别的读者，直接原地处理，不重复占用一份像素预算。
            Ok(temporary) => temporary.bgra,
            Err(shared) => {
                self.check_budget(pixels)?;
                let mut copy = Vec::new();
                copy.try_reserve_exact(shared.bgra.len()).into_lua_err()?;
                copy.extend_from_slice(&shared.bgra);
                copy.into_boxed_slice()
            }
        };
        effects.apply(&mut bgra, pixels, radii);
        Ok(self.cache_image(src.natural, pixels, hash, bgra))
    }

    fn lookup(&self, hash: u64, target: Target) -> Option<Arc<DecodedImage>> {
        let variants = self.cache.get(&hash)?;
        variants
            .decoded
            .get(&pixel_size(target, variants.natural))?
            .upgrade()
    }

    fn byte_limit(&self) -> usize {
        // IWICStream::InitializeFromMemory 的长度为 DWORD，必须在 windows 绑定转换前校验。
        if self.theme_textures {
            u32::MAX as usize
        } else {
            MAX_BYTES
        }
    }

    fn encoded(&mut self, bytes: &[u8], target: Target) -> Result<Arc<DecodedImage>> {
        if bytes.is_empty() || bytes.len() > self.byte_limit() {
            return Err(Error::runtime(if self.theme_textures {
                "主题纹理数据为空或超出 WIC 内存流长度范围"
            } else {
                "invalid WIC stream length (maximum 32 MiB)"
            }));
        }
        let hash = source_hash(bytes);
        if let Some(image) = self.lookup(hash, target) {
            return Ok(image);
        }
        // WIC 可能把截断的 PNG 补黑并报成功。沿块边界找完整 IEND，不误认负载中的同名字节。
        if let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
            let truncated = || Error::runtime("truncated PNG");
            while !chunks.starts_with(b"\0\0\0\0IEND\xae\x42\x60\x82") {
                let (len, chunk) = chunks.split_first_chunk::<4>().ok_or_else(truncated)?;
                // 块长度仅计数据，另跳过类型和 CRC 各 4 字节。
                chunks = chunk
                    .get(u32::from_be_bytes(*len) as usize + 8..)
                    .ok_or_else(truncated)?;
            }
        }
        // SAFETY: The WIC decoder only reads the buffer. The slice outlives the stream and
        // its dependent frame, scaler and converter; no COM interface is retained in the result.
        let frame = unsafe {
            let stream = self.factory.CreateStream().into_lua_err()?;
            stream.InitializeFromMemory(bytes).into_lua_err()?;
            let decoder = self
                .factory
                .CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
                .into_lua_err()?;
            decoder.GetFrame(0).into_lua_err()?
        };
        self.decode(&frame, hash, self.dimensions(&frame)?, target)
    }

    fn dimensions(&self, bitmap: &IWICBitmapSource) -> Result<Pixels> {
        let (mut w, mut h) = (0, 0);
        // SAFETY: 输出槽在同步调用期间有效，先扩到 u64 再计算像素数。
        unsafe { bitmap.GetSize(&mut w, &mut h) }.into_lua_err()?;
        if w == 0 || h == 0 || !self.theme_textures && u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(Error::runtime("图像像素数超出限制"));
        }
        Ok((w, h))
    }

    fn icon(&mut self, hicon: HICON, target: Target) -> Result<Arc<DecodedImage>> {
        if hicon.is_invalid() {
            return Err(Error::runtime("expected a live HICON"));
        }
        // SAFETY: The plugin lends the HICON for this call. Its WIC bitmap owns a copy of
        // the icon's pixels. The handle is never retained as either a cache key or a resource.
        let bitmap = unsafe { self.factory.CreateBitmapFromHICON(hicon) }.into_lua_err()?;
        let natural = self.dimensions(&bitmap)?;
        let hash = source_hash((natural, copy_pixels(&bitmap, natural)?));
        if let Some(image) = self.lookup(hash, target) {
            return Ok(image);
        }
        self.decode(&bitmap, hash, natural, target)
    }

    fn decode(
        &mut self,
        bitmap: &IWICBitmapSource,
        hash: u64,
        natural: Pixels,
        request: Target,
    ) -> Result<Arc<DecodedImage>> {
        let target @ (width, height) = pixel_size(request, natural);
        // 超宽长图按短边铺满时，长边可能超过宿主 D3D11 纹理上限；在插件线程走失败回退。
        if width.max(height) > 16_384 {
            return Err(Error::runtime("image exceeds the D3D11 texture limit"));
        }
        self.check_budget(target)?;
        // SAFETY: All input interfaces are local to the plugin thread and remain live through
        // conversion. Interpolating premultiplied colors avoids fringes at transparent edges.
        let source = unsafe {
            let source =
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, bitmap).into_lua_err()?;
            if target == natural {
                source
            } else {
                let scaler = self.factory.CreateBitmapScaler().into_lua_err()?;
                scaler
                    .Initialize(
                        &source,
                        width,
                        height,
                        WICBitmapInterpolationModeHighQualityCubic,
                    )
                    .into_lua_err()?;
                scaler.into()
            }
        };
        let mut bgra = copy_pixels(&source, target)?;
        if target != natural {
            // Cubic interpolation can overshoot at an alpha edge (e.g. R=134, A=122).
            // Keep the texture in the valid range for premultiplied composition.
            for pixel in bgra.as_chunks_mut::<4>().0 {
                let alpha = pixel[3];
                for channel in &mut pixel[..3] {
                    *channel = (*channel).min(alpha);
                }
            }
        }
        Ok(self.cache_image(natural, target, hash, bgra))
    }

    fn check_budget(&mut self, size: Pixels) -> Result<()> {
        if self.theme_textures || self.fits(size) {
            return Ok(());
        }
        // LuaJIT 不统计 userdata 外的像素。到达上限时先释放已失去引用的旧 View，再决定是否拒绝。
        if let Some(lua) = self.lua.as_ref().and_then(mlua::WeakLua::try_upgrade) {
            lua.gc_collect()?;
            if self.fits(size) {
                return Ok(());
            }
        }
        Err(Error::runtime("plugin image budget exceeded"))
    }

    fn fits(&mut self, (width, height): Pixels) -> bool {
        // 弱缓存不延长像素寿命；只在未命中时回收失效记录并核对仍被引用的纹理。
        let mut pixels = u64::from(width) * u64::from(height);
        let mut count = 1;
        self.cache.retain(|_, variants| {
            variants.decoded.retain(|&(w, h), old| {
                if old.strong_count() == 0 {
                    return false;
                }
                pixels += u64::from(w) * u64::from(h);
                count += 1;
                true
            });
            !variants.decoded.is_empty()
        });
        count <= MAX_IMAGES && pixels <= MAX_LIVE_PIXELS
    }

    fn cache_image(
        &mut self,
        natural: Pixels,
        (width, height): Pixels,
        source_hash: u64,
        bgra: Box<[u8]>,
    ) -> Arc<DecodedImage> {
        let image = Arc::new(DecodedImage {
            natural,
            width,
            height,
            source_hash,
            opaque: bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
            bgra,
        });
        let variants = self.cache.entry(source_hash).or_insert_with(|| Variants {
            natural,
            decoded: HashMap::new(),
        });
        variants
            .decoded
            .insert((width, height), Arc::downgrade(&image));
        image
    }
}

fn source_hash(data: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

fn copy_pixels(bitmap: &IWICBitmapSource, (width, height): Pixels) -> Result<Box<[u8]>> {
    let invalid = || Error::runtime("image dimensions exceed WIC's pixel buffer range");
    let stride = width.checked_mul(4).ok_or_else(invalid)?;
    let len = stride
        .checked_mul(height)
        .filter(|n| *n != 0)
        .ok_or_else(invalid)? as usize;
    let mut data = Vec::new();
    data.try_reserve_exact(len).into_lua_err()?;
    data.resize(len, 0);
    // SAFETY: Copy the whole 32bpp bitmap into its checked, tightly packed buffer.
    unsafe { bitmap.CopyPixels(ptr::null(), stride, &mut data) }.into_lua_err()?;
    Ok(data.into_boxed_slice())
}
