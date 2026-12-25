use super::*;

#[test]
fn accent_skips_transparent_and_neutral_pixels_and_adjusts_only_the_sample() -> Result<()> {
    let lua = Lua::new();
    let accent = lua
        .load("local img, opts = ...; return img:accent(opts)")
        .into_function()?;
    let source = |pixel: [u8; 4]| {
        lua.create_userdata(ImageSource {
            pixels: Arc::new(DecodedImage {
                natural: (3, 1),
                width: 3,
                height: 1,
                source_hash: 0,
                opaque: false,
                bgra: [[0; 4], [240, 240, 240, 255], pixel].concat().into(),
            }),
            dominant: OnceCell::new(),
        })
    };
    let neutral = source([0; 4])?;
    let options = lua.create_table()?;
    assert_eq!(accent.call::<String>(&neutral)?, "#0A84FF");
    options.set("fallback", "#FFAD89")?;
    assert_eq!(accent.call::<String>((&neutral, &options))?, "#FFAD89");
    let blue = source([128, 0, 0, 128])?;
    options.set("background", "#141416")?;
    let picked = accent.call::<String>((&blue, &options))?;
    let c = crate::ui::color(&picked)?;
    assert!(c.b == 255 && c.r == c.g && c.r < 255);
    assert!(c.contrast_on_black() / Color::rgb(0x141416).contrast_on_black() >= 4.5);
    options.set("background", "#FFFFFF")?;
    let yellow = source([0, 255, 255, 255])?;
    let picked = accent.call::<String>((&yellow, &options))?;
    let c = crate::ui::color(&picked)?;
    assert!(c.b == 0 && c.r == c.g && c.r > 0);
    assert!(Color::TEXT_PRIMARY.contrast_on_black() / c.contrast_on_black() >= 4.5);
    options.set("contrast", 21)?;
    assert_eq!(accent.call::<String>((&blue, &options))?, "#000000");
    options.set("background", "#FFFFFF00")?;
    assert_eq!(accent.call::<String>((&blue, &options))?, "#FFFFFF");
    options.set("contrast", 1)?;
    assert_eq!(accent.call::<String>((&blue, &options))?, "#0000FF");
    Ok(())
}

#[test]
fn decoder_limits_live_variants_but_does_not_pin_pixels() -> Result<()> {
    let _com = crate::pump::Apartment::new().into_lua_err()?;
    let lua = Lua::new();
    let mut decoder = Decoder::new(Some(&lua))?;
    let target = (None, ImageFit::Stretch);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut png = png.into_inner();
    let mut retained = Vec::new();
    // 在完整 IEND 后附加不同的源字节，以真实的小纹理验证去重、上限和释放。
    for _ in 0..MAX_IMAGES {
        png.push(0);
        retained.push(decoder.encoded(&png, target)?);
    }
    assert!(Arc::ptr_eq(
        retained.last().unwrap(),
        &decoder.encoded(&png, target)?
    ));
    png.push(0);
    assert!(decoder.encoded(&png, target).is_err());
    retained.truncate(1);
    assert!(decoder.check_budget((8192, 4096)).is_err());
    // 像素只剩不可达的 Lua userdata 持有；再次触及预算时应能自行回收。
    lua.gc_stop();
    drop(lua.create_any_userdata(retained)?);
    decoder.check_budget((8192, 4096))?;
    decoder.encoded(&png, target)?;
    assert_eq!(decoder.cache.len(), 1);
    Ok(())
}

#[test]
fn theme_textures_skip_view_budgets_but_keep_wic_and_d3d_limits() -> Result<()> {
    let _com = crate::pump::Apartment::new().into_lua_err()?;
    let mut view = Decoder::new(None)?;
    let mut theme = Decoder::for_theme()?;
    assert_eq!(theme.byte_limit(), u32::MAX as usize);
    let target = (None, ImageFit::Stretch);
    let png = |width| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(width, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    // 完整 IEND 后补足编码长度，只需解码一个像素。
    let mut bytes = png(1);
    bytes.resize(MAX_BYTES + 1, 0);
    assert!(view.encoded(&bytes, target).is_err());
    assert_eq!(theme.encoded(&bytes, target)?.natural, (1, 1));
    assert!(theme.encoded(&png(16_385), target).is_err());
    assert!(theme.encoded(b"\x89PNG\r\n\x1a\n", target).is_err());

    // SAFETY: 使用 1 位黑白图检查超过两项像素预算的尺寸，无需分配完整 BGRA 输出。
    let bitmap = unsafe {
        theme.factory.CreateBitmap(
            8192,
            4097,
            &GUID_WICPixelFormatBlackWhite,
            WICBitmapCacheOnLoad,
        )
    }
    .into_lua_err()?;
    assert!(view.dimensions(&bitmap).is_err());
    let size = theme.dimensions(&bitmap)?;
    assert_eq!(size, (8192, 4097));
    assert!(view.check_budget(size).is_err());
    theme.check_budget(size)
}

#[test]
fn extreme_blur_is_bounded_and_respects_alpha_on_a_single_column() -> Result<()> {
    let lua = Lua::new();
    let opts = lua.load("{blur=3e38, brightness=2, saturation=3}").eval()?;
    let effects = Effects::parse(&opts)?.unwrap();
    let size = (1, 5);
    let radii = effects.radii(size, size, Size::new(1., 1.), ImageFit::Stretch);
    assert_eq!(radii, (0, 4));
    let mut data = [[0; 4]; 5];
    data[2] = [0, 0, 128, 128];
    effects.apply(data.as_flattened_mut(), size, radii);
    assert_eq!(data[0], data[4]);
    for [b, g, r, a] in data {
        assert!(a > 0 && a < 128);
        assert_eq!([b, g, r], [0, 0, a]);
    }
    Ok(())
}
