use crate::ui::image::{decode_fitted, pixel_size};
use island_core::{
    prefs::PrefsImage,
    view::{DecodedImage, ImageFit, Size},
};
use mlua::{Error, LuaString, Result, Table, Value};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use std::{
    collections::{HashMap, hash_map::Entry},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Cache {
    images: HashMap<LuaString, Variants>,
    codes: HashMap<LuaString, Arc<DecodedImage>>,
}

#[derive(Default)]
struct Variants {
    full: Option<Arc<DecodedImage>>,
    thumb: Option<Arc<DecodedImage>>,
}

// Lua 的字符串转换也接受数字，不能把数字误当成图像字节或扫码内容。
fn field(t: &Table, key: &str) -> Result<LuaString> {
    match t.raw_get::<Value>(key)? {
        Value::String(s) if !s.as_bytes().is_empty() => Ok(s),
        _ => Err(Error::runtime(format!("{key} must be a nonempty string"))),
    }
}

fn alt(t: &Table, fallback: &str) -> Result<String> {
    // 缺省时用媒体类型作读屏名称，不能把二维码载荷当作替代文本。
    match t.raw_get("alt")? {
        Value::Nil => Ok(fallback.into()),
        Value::String(s) => {
            let text = s.to_str()?;
            Ok(if text.trim().is_empty() {
                fallback
            } else {
                &text
            }
            .into())
        }
        _ => Err(Error::runtime("alt must be a string")),
    }
}

impl Cache {
    pub(super) fn image(&mut self, t: &Table, avatar: bool) -> Result<PrefsImage> {
        let alt = alt(t, if avatar { "头像" } else { "图片" })?;
        let input = field(t, "bytes")?;
        let Variants { full, thumb } = self.images.entry(input.clone()).or_default();
        // 与偏好窗口的 48 DIP 头像、240 DIP 图片限高对齐；WIC 留出 250% DPI，
        // 宽度按 D3D11 纹理边长兜底。保留原始尺寸供窗口排版，不跨进程传整幅大图。
        let (slot, other, target) = if avatar {
            (thumb, full, (Some(Size::new(48., 48.)), ImageFit::Cover))
        } else {
            (
                full,
                thumb,
                (Some(Size::new(16_384. / 2.5, 240.)), ImageFit::Contain),
            )
        };
        let source = match slot {
            Some(image) => image,
            // 小图在两种布局下可能使用相同的像素，复用同一份解码和管道引用。
            None => slot.insert(match other.as_ref() {
                Some(image) if pixel_size(target, image.natural) == (image.width, image.height) => {
                    image.clone()
                }
                _ => decode_fitted(&input.as_bytes(), target)
                    .map_err(|_| Error::runtime("invalid or oversized image bytes"))?,
            }),
        };
        Ok(PrefsImage {
            source: source.clone(),
            alt,
        })
    }

    pub(super) fn qrcode(&mut self, t: &Table) -> Result<PrefsImage> {
        let alt = alt(t, "二维码")?;
        let source = match self.codes.entry(field(t, "value")?) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(entry) => {
                let source = qrcode(entry.key())?;
                entry.insert(source).clone()
            }
        };
        Ok(PrefsImage { source, alt })
    }
}

fn qrcode(input: &LuaString) -> Result<Arc<DecodedImage>> {
    let value = input.to_str()?;
    // 非 ASCII 内容显式声明 UTF-8，避免扫码器按本地编码解释；保留原文两端的空格。
    let mut segments = QrSegment::make_segments(&value);
    if !value.is_ascii() {
        segments.insert(0, QrSegment::make_eci(26));
    }
    let code = QrCode::encode_segments(&segments, QrCodeEcc::Medium)
        .map_err(|_| Error::runtime("cannot encode qrcode value"))?;

    // 四边各留四个白色模块；将模块整倍铺成不透明像素，避免窗口缩放时黑白相邻点混色。
    const BORDER: i32 = 4;
    const SCALE: usize = 8;
    let side = (code.size() + 2 * BORDER) as usize * SCALE;
    let mut pixels = vec![[255; 4]; side * side];
    for (y, row) in pixels.chunks_exact_mut(side).enumerate() {
        for (x, module) in row.as_chunks_mut::<SCALE>().0.iter_mut().enumerate() {
            if code.get_module(x as i32 - BORDER, (y / SCALE) as i32 - BORDER) {
                module.fill([0, 0, 0, 255]);
            }
        }
    }
    let mut hash = DefaultHasher::new();
    ("p.qrcode", value).hash(&mut hash);
    let side = side as u32;
    let source = DecodedImage {
        natural: (side, side),
        width: side,
        height: side,
        source_hash: hash.finish(),
        opaque: pixels.iter().all(|p| p[3] == 255),
        bgra: pixels.into_flattened().into_boxed_slice(),
    };
    Ok(source.into())
}

#[cfg(test)]
mod tests {
    use crate::prefs::page::{constructors, snapshot};
    use island_core::prefs::PrefsNode as Node;
    use mlua::{Lua, Result, Table};
    use qrcodegen::{QrCode, QrCodeEcc};
    use std::{io::Cursor, sync::Arc};

    fn png(lua: &Lua, name: &str, image: impl Into<image::DynamicImage>) -> Result<()> {
        let mut out = Cursor::new(Vec::new());
        image
            .into()
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        lua.globals()
            .set(name, lua.create_string(out.into_inner())?)
    }

    fn nodes(lua: &Lua, children: &str) -> Result<Vec<Node>> {
        let p = constructors(lua)?;
        let items: Table = lua
            .load(format!("local p = ...; return {{{children}}}"))
            .call(&p)?;
        let root = lua
            .load("local p, items = ...; return p.page{tabs={{id='a',title='A',children=items}}}")
            .call((p, items))?;
        Ok(snapshot(root, None, &Default::default())?
            .0
            .tabs
            .remove(0)
            .children)
    }

    #[test]
    fn binary_images_keep_color_aspect_and_accessible_names() -> Result<()> {
        let lua = Lua::new();
        png(
            &lua,
            "png",
            image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 128])),
        )?;
        let items = nodes(
            &lua,
            "p.image{id='cover',bytes=png,alt='封面'}, p.avatar{bytes=png,alt='头像'}, \
             p.image{visible=false,bytes='bad'}",
        )?;
        let [cover, Node::Avatar(avatar)] = items.as_slice() else {
            panic!("expected image and avatar");
        };
        assert_eq!(cover.id(), Some("cover"));
        let Node::Image(image) = cover.content() else {
            panic!("expected image");
        };
        assert_eq!(image.alt, "封面");
        assert_eq!(avatar.alt, "头像");
        assert_eq!(image.source.natural, (2, 1));
        assert_eq!(&image.source.bgra[..4], &[0, 0, 128, 128]);
        assert!(Arc::ptr_eq(&avatar.source, &image.source));
        let unnamed = nodes(&lua, "p.image{bytes=png},p.avatar{bytes=png,alt=' '}")?;
        assert!(matches!(&unnamed[..], [Node::Image(i), Node::Avatar(a)]
            if i.alt == "图片" && a.alt == "头像"));
        Ok(())
    }

    #[test]
    fn avatars_share_a_thumbnail_without_charging_other_tabs_for_source_pixels() -> Result<()> {
        let lua = Lua::new();
        png(&lua, "large", image::GrayImage::new(4096, 4096))?;
        png(&lua, "small", image::GrayImage::new(1, 1))?;
        let items = nodes(&lua, &"p.avatar{bytes=large,alt='头像'},".repeat(16))?;
        let Node::Avatar(first) = &items[0] else {
            panic!("expected an avatar");
        };
        assert_eq!(first.source.natural, (4096, 4096));
        assert_eq!((first.source.width, first.source.height), (120, 120));
        assert_eq!(first.source.bgra.len(), 120 * 120 * 4);
        assert_eq!(items.len(), 16);
        for node in &items {
            assert!(matches!(node, Node::Avatar(a) if Arc::ptr_eq(&a.source, &first.source)));
        }
        let weak = Arc::downgrade(&first.source);
        drop(items);
        assert!(weak.upgrade().is_none());

        // 单个头像的原图已经占满旧的整页额度，其他子页仍可显示图片和二维码。
        let root = lua
            .load(
                r#"
                local p = ...
                return p.page{tabs={
                    {id='a',title='A',children={p.image{bytes=small},p.qrcode{value='a'},p.image{bytes=large}}},
                    {id='b',title='B',children={p.avatar{bytes=large}}}
                }}
                "#,
            )
            .call(constructors(&lua)?)?;
        let page = snapshot(root, None, &Default::default())?.0;
        assert_eq!(page.tabs.len(), 2);
        assert!(matches!(&page.tabs[0].children[1], Node::QrCode(qr) if qr.alt == "二维码"));
        assert!(matches!(&page.tabs[0].children[2], Node::Image(image)
            if image.source.natural == (4096, 4096) && (image.source.width, image.source.height) == (600, 600)));
        Ok(())
    }

    #[test]
    fn avatar_preserves_cover_crop_and_distinguishes_texture_sizes() -> Result<()> {
        let lua = Lua::new();
        let stripes = image::RgbImage::from_fn(480, 240, |x, _| {
            if (120..360).contains(&x) {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        png(&lua, "png", stripes)?;
        let items = nodes(
            &lua,
            "p.avatar{bytes=png,alt='本人'}, p.image{bytes=png,alt='合影'}, \
             p.avatar{bytes=png,alt='好友'}, p.image{bytes=png,alt='全图'}",
        )?;
        let [
            Node::Avatar(a),
            Node::Image(i),
            Node::Avatar(b),
            Node::Image(j),
        ] = items.as_slice()
        else {
            panic!("expected two variants");
        };
        assert_eq!((a.alt.as_str(), b.alt.as_str()), ("本人", "好友"));
        assert!(Arc::ptr_eq(&a.source, &b.source));
        assert!(Arc::ptr_eq(&i.source, &j.source));
        assert_eq!(a.source.source_hash, i.source.source_hash);
        assert_eq!(a.source.natural, (480, 240));
        assert_eq!((i.source.width, i.source.height), (480, 240));
        assert_eq!((a.source.width, a.source.height), (240, 120));
        // 缩略图保留两侧蓝色，窗口按短边居中圆裁后只显示中间红色区域。
        let row = &a.source.bgra[..240 * 4];
        for x in [0, 45, 65, 120, 175, 195, 239] {
            let color = if (60..180).contains(&x) {
                [0, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert_eq!(&row[x * 4..x * 4 + 4], &color);
        }
        Ok(())
    }

    #[test]
    fn qr_raster_matches_the_payload_and_has_a_white_quiet_zone() -> Result<()> {
        let lua = Lua::new();
        let value = " https://example.org/login?ticket=private ";
        lua.globals().set("value", value)?;
        let items = nodes(
            &lua,
            "p.qrcode{value=value,alt='扫码登录'}, p.qrcode{value='中文',alt='扫码登录'}, \
             p.qrcode{value=value,alt='同一码'}",
        )?;
        let [Node::QrCode(qr), Node::QrCode(other), Node::QrCode(copy)] = items.as_slice() else {
            panic!("expected three QR codes");
        };
        assert_eq!(qr.alt, "扫码登录");
        assert_eq!(copy.alt, "同一码");
        assert!(Arc::ptr_eq(&qr.source, &copy.source));
        assert!(!format!("{qr:?}").contains("bgra"));
        assert_ne!(qr.source.source_hash, other.source.source_hash);
        let expected = QrCode::encode_text(value, QrCodeEcc::Medium).unwrap();
        let side = qr.source.width as i32;
        let scale = side / (expected.size() + 8);
        assert_eq!(qr.source.width, qr.source.height);
        assert_eq!(side, scale * (expected.size() + 8));
        // 按扫码器采样方向逐格核对，包括四边静区，能检出镜像、转置或错误裁切。
        for y in -4..expected.size() + 4 {
            for x in -4..expected.size() + 4 {
                let center = |i| (i + 4) * scale + scale / 2;
                let at = ((center(y) * side + center(x)) * 4) as usize;
                let v = if expected.get_module(x, y) { 0 } else { 255 };
                assert_eq!(&qr.source.bgra[at..at + 4], &[v, v, v, 255]);
            }
        }
        Ok(())
    }

    #[test]
    fn qr_payload_and_description_are_not_truncated() -> Result<()> {
        let lua = Lua::new();
        let items = nodes(
            &lua,
            "p.qrcode{value=string.rep('中',200),alt=string.rep('用途\\n',200)}",
        )?;
        assert!(matches!(&items[0], Node::QrCode(qr) if qr.alt == "用途\n".repeat(200)));
        Ok(())
    }

    #[test]
    fn malformed_or_oversized_media_never_echo_inputs() {
        let lua = Lua::new();
        for spec in [
            "p.image{bytes='private',alt='图'}",
            "p.avatar{bytes=123,alt='private'}",
            "p.qrcode{value='private',alt=1}",
            "p.qrcode{value=123,alt='private'}",
            "p.qrcode{value='',alt='private'}",
            "p.qrcode{value='private\\255',alt='码'}",
            "p.qrcode{value=string.rep('中',1000),alt='private'}",
        ] {
            let err = nodes(&lua, spec).unwrap_err();
            assert!(!err.to_string().contains("private"));
        }
    }
}
