use super::support::*;
use island_core::{
    activity::{ActivityId, ActivityViews, HostCommand},
    arbiter::Owner,
    layout::{self, CompactKind, Identity, Monospace, NodeId},
    stage::StageEvent,
    theme::palette::Role,
    view::{Color, Image, ImageFit, Size, View, ViewKind},
};
use island_script::{PluginEvent, PluginHost};
use std::{fs, sync::Arc};

// An 8 x 4 straight RGBA PNG: the left half is half-transparent red, the right opaque blue.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 4, 8, 6, 0,
    0, 0, 179, 205, 126, 240, 0, 0, 0, 23, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 208, 128,
    140, 25, 24, 254, 255, 71, 193, 180, 87, 0, 0, 17, 126, 55, 209, 246, 83, 0, 86, 0, 0, 0, 0,
    73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn offline_header_icon_uses_the_source_directory_and_never_starts_lua() {
    let f = Fixture::new();
    f.plugin("offline", "error('unexpected VM')");
    let mut spec = island_script::discover(&f.dir).unwrap().plugins.remove(0);
    assert!(spec.decode_icon(16.).unwrap().is_none());
    spec.icon = island_core::prefs::PluginIcon::parse("assets/封面.png");
    assert!(spec.decode_icon(16.).is_err());
    fs::create_dir(f.dir.join("plugins/assets")).unwrap();
    fs::write(f.dir.join("plugins/assets/封面.png"), PNG).unwrap();
    let icon = spec.decode_icon(16.).unwrap().unwrap();
    assert_eq!((icon.width, icon.height), (8, 4));
    assert_eq!(&icon.bgra[..4], &[0, 0, 128, 128]);
}

fn published(host: &PluginHost) -> ActivityViews {
    match next(host) {
        HostCommand::Upsert(snapshot) => snapshot.views,
        other => panic!("expected an image Activity, received {other:?}"),
    }
}

fn image(slot: &Option<View>) -> &Image {
    match &slot.as_ref().expect("image Slot").kind {
        ViewKind::Image(i) => i,
        other => panic!("expected an Image, received {other:?}"),
    }
}

#[test]
fn activity_carries_the_decoded_header_icon_without_a_minimal_view() {
    let f = Fixture::new();
    let source = super::discovery::entry("old", "", "island.activity { id = 'a' }")
        .replace("@name Test", "@name Test\n@icon cover.png");
    fs::write(f.dir.join("plugins/old.lua"), source).unwrap();
    fs::write(f.dir.join("plugins/cover.png"), PNG).unwrap();
    let host = f.start();
    let views = published(&host);
    assert!(views.minimal.is_none() && views.compact_vertical.is_none());
    let icon = image(&views.plugin_icon);
    assert_eq!(icon.size, Some(Size::new(22., 22.)));
    assert_eq!(&icon.source.bgra[..4], &[0, 0, 128, 128]);
}

#[test]
fn wic_file_and_bytes_share_pixels_and_hash_the_encoded_source_before_scaling() {
    let f = Fixture::new();
    f.plugin(
        "covers",
        r#"
        local ui = island.ui
        island.on("read", function(bytes)
            island.activity { id = "after", view = function()
                return {
                    compact = {leading = ui.image({bytes=bytes}, {size={w=32,h=16}})},
                    minimal = ui.image({bytes=bytes}, {size={w=1.15,h=1.19}}),
                    expanded = {center = ui.image("封面.png")},
                }
            end }
        end)
        island.on("collect", function()
            collectgarbage()
            island.activity {id="collected"}
        end)
        island.activity { id = "before", view = function()
            return {
                compact = {leading = ui.image("封面.png")},
                minimal = ui.image("封面.png", {size=1.1,corner=1.5}),
            }
        end }
    "#,
    );
    let plugins = f.dir.join("plugins");
    let source_dir = plugins.join("covers");
    fs::create_dir(&source_dir).unwrap();
    fs::rename(plugins.join("covers.lua"), source_dir.join("init.lua")).unwrap();
    let path = source_dir.join("封面.png");
    fs::write(&path, PNG).unwrap();
    let host = f.start();
    let before = published(&host);
    let natural = image(&before.compact_leading);
    assert!(!natural.source.opaque);
    let small = image(&before.minimal);
    assert_eq!(natural.size, None);
    assert_eq!((natural.source.width, natural.source.height), (8, 4));
    let expected_row = [[0, 0, 128, 128].repeat(4), [255, 0, 0, 255].repeat(4)].concat();
    assert_eq!(*natural.source.bgra, expected_row.repeat(4));
    assert_eq!(small.size, Some(Size::new(1.1, 1.1)));
    assert_eq!(small.corner, Some(1.5));
    assert_eq!((small.source.width, small.source.height), (3, 3));
    assert_eq!(small.source.bgra.len(), 3 * 3 * 4);
    assert_eq!(natural.source.source_hash, small.source.source_hash);
    assert!(
        small
            .source
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] <= p[3] && p[2] <= p[3]),
        "{:?}",
        small.source.bgra
    );

    // Replace the file with an equally valid PNG differing only by a tEXt chunk before IEND.
    let (body, iend) = PNG.split_at(PNG.len() - 12);
    let comment = b"\x00\x00\x00\x0etEXtComment\x00Island\x96\xab\x47\x10";
    fs::write(path, [body, comment.as_slice(), iend].concat()).unwrap();
    assert!(host.send(
        "covers",
        PluginEvent::Custom {
            name: "read".into(),
            payload: Some(PNG.to_vec()),
        }
    ));
    let after = published(&host);
    assert!(Arc::ptr_eq(
        &natural.source,
        &image(&after.compact_leading).source
    ));
    assert!(Arc::ptr_eq(&small.source, &image(&after.minimal).source));
    let replacement = image(&after.expanded.center);
    assert_ne!(replacement.source.source_hash, natural.source.source_hash);
    assert_eq!(replacement.source.bgra, natural.source.bgra);
    let weak = Arc::downgrade(&natural.source);
    drop(before);
    drop(after);
    send_event(&host, "covers", "collect");
    assert_eq!(published(&host), ActivityViews::default());
    assert!(
        weak.upgrade().is_none(),
        "the live VM cache retained the pixels"
    );
}

#[test]
fn image_fit_scales_uniformly_and_load_failure_is_opt_in() {
    let f = Fixture::new();
    fs::write(f.dir.join("plugins/good.png"), PNG).unwrap();
    image::RgbaImage::new(16_385, 1)
        .save(f.dir.join("plugins/wide.png"))
        .unwrap();
    f.plugin("fit", r##"
        local image = island.ui.image
        assert(not pcall(image, "good.png", {fit="bad"}))
        assert(not pcall(image, {bytes=123}, {placeholder="#FFFFFF"}))
        assert(not pcall(image, "good.png", {fallback={bytes=false}}))
        assert(not pcall(image, "missing", {fallback={bytes=""}}))
        assert(not pcall(image, nil))
        island.activity {view=function()
            return {
                compact={
                    leading=image("good.png", {fit="cover", size=1.1}),
                    trailing=image("missing", {fit="contain", size=1.6, fallback="good.png"}),
                },
                minimal=image(nil, {size={w=22,h=14}, corner=4, placeholder="#FF800080", fallback="good.png"}),
                expanded={
                    leading=image({bytes="bad"}, {fit="cover", size=1.1, fallback="good.png"}),
                    center=image("missing", {fallback="also-missing", placeholder=island.ui.color.fixed("#FF800080")}),
                    trailing=image("wide.png", {fit="cover", size=1.1, fallback="good.png"}),
                },
            }
        end}
    "##);
    let host = f.start();
    let v = published(&host);
    let cover = image(&v.compact_leading);
    let contain = image(&v.compact_trailing);
    assert_eq!(
        (cover.fit, cover.source.width, cover.source.height),
        (ImageFit::Cover, 6, 3)
    );
    assert_eq!(
        (contain.fit, contain.source.width, contain.source.height),
        (ImageFit::Contain, 4, 2)
    );
    assert!(Arc::ptr_eq(
        &cover.source,
        &image(&v.expanded.leading).source
    ));
    assert!(Arc::ptr_eq(
        &cover.source,
        &image(&v.expanded.trailing).source
    ));
    let pending = image(&v.minimal);
    assert_eq!(
        (pending.size, pending.corner),
        (Some(Size::new(22., 14.)), Some(4.))
    );
    assert_eq!(&*pending.source.bgra, &[0, 64, 128, 128]);
    assert_eq!(pending.source, image(&v.expanded.center).source);
}

#[test]
fn wic_preserves_original_dimensions_and_rejects_truncated_png_before_caching() {
    let f = Fixture::new();
    let dir = f.dir.join("plugins");
    image::RgbaImage::from_pixel(512, 384, image::Rgba([255, 0, 0, 255]))
        .save(dir.join("full.png"))
        .unwrap();
    let png = fs::read(dir.join("full.png")).unwrap();
    let half = &png[..png.len() / 2];
    fs::write(dir.join("half.png"), half).unwrap();
    fs::write(dir.join("unfinished.png"), &png[..png.len() - 12]).unwrap();
    // 在截断的 IDAT 内补上原来的结束字节，不能被当成完整的 IEND 块。
    fs::write(
        dir.join("fake.png"),
        [half, &png[png.len() - 12..]].concat(),
    )
    .unwrap();
    f.plugin(
        "scaled",
        r##"
        local image = island.ui.image
        assert(not pcall(image, "fake.png"))
        island.activity {view=function()
            return {
                compact={
                    leading=image("full.png", {size=1, fit="contain", frame={w=80,h=24}}),
                    trailing=image("full.png", {size=0.8, fit="cover"}),
                },
                minimal=image("full.png", {size=0.4, fit="contain"}),
                expanded={
                    leading=image("half.png", {size=1, fit="contain", fallback="full.png"}),
                    center=image("unfinished.png", {placeholder="#123456"}),
                },
            }
        end}
    "##,
    );
    let host = f.start();
    let v = published(&host);
    let full = &image(&v.compact_leading).source;
    assert_eq!((full.width, full.height, full.natural), (3, 2, (512, 384)));
    assert!(Arc::ptr_eq(full, &image(&v.compact_trailing).source));
    let tiny = &image(&v.minimal).source;
    assert_eq!((tiny.width, tiny.height, tiny.natural), (1, 1, (512, 384)));
    assert!(Arc::ptr_eq(full, &image(&v.expanded.leading).source));
    assert_eq!(
        &*image(&v.expanded.center).source.bgra,
        &[0x56, 0x34, 0x12, 255]
    );
}

#[test]
fn avatar_group_caps_work_before_loading_and_keeps_member_keys_and_round_bounds() {
    let f = Fixture::new();
    fs::write(f.dir.join("plugins/good.png"), PNG).unwrap();
    f.plugin("avatars", r##"
        local ui = island.ui
        for _, n in ipairs({0, -1, 1.5, 9, 0/0}) do
            assert(not pcall(ui.avatar_group, {}, {limit=n}))
        end
        assert(not pcall(ui.avatar_group, {}, {size=65}))
        assert(not pcall(ui.avatar_group, {}, {rendering="template"}))
        assert(not pcall(island.alert, {view={
            compact={leading=ui.avatar_group({})}, expanded={center=ui.text("empty")}
        }}))
        local people = {
            {key="lin", src="good.png"}, {key="wei", src="missing", fallback="good.png"},
            {placeholder=ui.color.fixed("#123456")}, {src={bytes="bad"}}, {src=false},
        }
        assert(not pcall(ui.avatar_group, people, {limit=5}))
        local group = ui.avatar_group(people, {key="team"})
        local action = ui.button(ui.text("ok"), function() island.activity {id="clicked"} end, {key="lin"})
        island.activity {view=function()
            return {compact={leading=group}, minimal=group, expanded={
                leading=ui.image("good.png"), center=ui.avatar_group(people, {key="team", limit=2}),
                trailing=action,
            }}
        end}
    "##);
    let host = f.start();
    let v = published(&host);
    let ViewKind::AvatarGroup(members) = &v.compact_leading.as_ref().unwrap().kind else {
        panic!()
    };
    assert_eq!(members.len(), 4);
    assert!(
        matches!(&members[2].kind, ViewKind::Image(i) if *i.source.bgra == [0x56, 0x34, 0x12, 255])
    );
    for member in &members[..2] {
        let ViewKind::Image(i) = &member.kind else {
            panic!()
        };
        assert_eq!(i.fit, ImageFit::Avatar);
        assert!(Arc::ptr_eq(&i.source, &image(&v.expanded.leading).source));
    }
    let group = layout::compact(&v, 320., CompactKind::Single, None, &Monospace);
    let p = &group.primitives;
    assert_eq!(p[0].id, NodeId::Stable(Identity::Key("lin".into())));
    assert_eq!(
        p[2].id,
        NodeId::Stable(Identity::Child("team".into(), [2].into()))
    );
    assert_eq!((p[0].rect.x, p[1].rect.x, p[0].radius), (6., 22., 11.));
    let small = layout::minimal(&v, None, &Monospace);
    assert_eq!(small.primitives.len(), 4);
    for p in small.primitives {
        assert_eq!(p.rect.width, p.rect.height);
        assert_eq!(p.radius, p.rect.width * 0.5);
        assert!(p.rect.x >= 1.999 && p.rect.right() <= 24.001);
    }
    let expanded = layout::expanded(&v, v.expanded.size, 1280., &Monospace);
    assert!(
        !layout::compact(&v, 320., CompactKind::Single, Some(&expanded), &Monospace).has_elements()
    );
    // 成员先占用 lin，后面的同名按钮仍能通过原始路径接收点击。
    let b = expanded.buttons().next().unwrap();
    assert!(matches!(b.id, NodeId::Path(_)));
    assert!(host.route(StageEvent::Click {
        serial: 1,
        owner: Owner::Activity(ActivityId::new("avatars", "main")),
        node: b.id.clone(),
        path: b.path.clone(),
        toggle: None,
    }));
    assert!(
        matches!(next(&host), HostCommand::Upsert(a) if a.id == ActivityId::new("avatars", "clicked"))
    );
}

#[test]
fn wic_copies_borrowed_hicons_before_return_and_caches_by_original_pixels() {
    let f = Fixture::new();
    f.plugin(
        "icons",
        r#"
        local ffi = require "ffi"
        ffi.cdef[[
            typedef struct {
                int fIcon;
                uint32_t xHotspot, yHotspot;
                void *hbmMask, *hbmColor;
            } ICONINFO;
            void *CreateBitmap(int, int, unsigned int, unsigned int, const void *);
            int DeleteObject(void *);
            void *CreateIconIndirect(ICONINFO *);
            int DestroyIcon(void *);
        ]]
        local gdi, user = ffi.load("gdi32"), ffi.load("user32")
        local function copy(alpha, size, numeric, mask_bits, resource)
            local pixels = ffi.new("uint32_t[2]", {alpha * 2^24 + 0xff0000, 0xff0000ff})
            local mask = ffi.gc(gdi.CreateBitmap(2,1,1,1,ffi.new("uint16_t[1]", mask_bits or 0)), gdi.DeleteObject)
            local color = ffi.gc(gdi.CreateBitmap(2,1,1,32,pixels), gdi.DeleteObject)
            assert(mask ~= nil and color ~= nil)
            local info = ffi.new("ICONINFO", {1,0,0,mask,color})
            local h = ffi.gc(user.CreateIconIndirect(info), user.DestroyIcon)
            assert(h ~= nil)
            assert(gdi.DeleteObject(ffi.gc(mask,nil)) ~= 0)
            assert(gdi.DeleteObject(ffi.gc(color,nil)) ~= 0)
            local handle = numeric and tonumber(ffi.cast("uintptr_t", h)) or h
            local make = resource and island.ui.image_source or island.ui.image
            local ok, view = pcall(make, {hicon=handle}, {size=size})
            assert(user.DestroyIcon(ffi.gc(h,nil)) ~= 0)
            assert(ok, view)
            if resource then
                assert(view:accent{contrast=1} == '#0000FF')
                return island.ui.image(view, {size=size})
            end
            return view
        end
        local a = copy(128, nil, false, nil, true)
        local b = copy(128, {w=2,h=1}, true, 0xffff)
        local c = copy(128, {w=0.4,h=1}, false, nil, true)
        local d = copy(255, nil)
        collectgarbage()
        island.activity {view=function()
            return {compact={leading=a,trailing=b},minimal=c,expanded={center=d}}
        end}
    "#,
    );
    let host = f.start();
    let views = published(&host);
    let original = &image(&views.compact_leading).source;
    let repeated = &image(&views.compact_trailing).source;
    let scaled = &image(&views.minimal).source;
    let opaque = &image(&views.expanded.center).source;
    assert_eq!((original.width, original.height), (2, 1));
    assert_eq!(&*original.bgra, &[0, 0, 128, 128, 255, 0, 0, 255]);
    assert!(Arc::ptr_eq(original, repeated));
    assert_eq!((scaled.width, scaled.height, scaled.bgra.len()), (1, 1, 4));
    assert_eq!(original.source_hash, scaled.source_hash);
    assert_ne!(original.source_hash, opaque.source_hash);
    assert_eq!(&*opaque.bgra, &[0, 0, 255, 255, 255, 0, 0, 255]);
}

#[test]
fn image_source_survives_file_removal_and_shares_pixels_with_bytes_and_avatars() {
    let f = Fixture::new();
    let path = f.dir.join("plugins/asset.png");
    fs::write(&path, PNG).unwrap();
    f.plugin(
        "resource",
        r##"
        local ui = island.ui
        local asset = ui.image_source("asset.png")
        assert(not pcall(function() asset.accent = nil end))
        assert(not pcall(ui.image_source, ui.image(asset)))
        assert(not pcall(ui.image, ui.text("bad"), {placeholder="#123456"}))
        assert(asset:accent{contrast=1} == "#0000FF")
        assert(asset:accent{background="#777777", contrast=21, fallback="#AbCdEf80"} == "#AbCdEf80")
        for _, opts in ipairs{{background=ui.color.icon}, {fallback=ui.color.fixed("#123456")},
                {contrast=0.99}, {contrast=22}, {contrast=0/0},
                {contrast="4"}, {background="red"}, {fallback="bad"}} do
            assert(not pcall(asset.accent, asset, opts))
        end
        for _, opts in ipairs{{rendering="other"}, {rendering="template", color=asset},
                {color=ui.color.icon}, {rendering="original", color="#FFFFFF"}} do
            assert(not pcall(ui.image, asset, opts))
        end
        island.on("reuse", function(bytes)
            local copy = ui.image_source{bytes=bytes}
            island.activity {id="second", view=function()
                return {
                    compact={leading=ui.image(asset, {rendering="original"}),
                             trailing=ui.image(copy, {rendering="template", color=ui.color.positive})},
                    minimal=ui.image("asset.png", {fallback=asset, size=1.1, rendering="template"}),
                    expanded={center=ui.avatar_group{{src=asset},{src="gone",fallback=copy}},
                              leading=ui.image(copy, {size=1.1})}
                }
            end}
        end)
        island.activity {id="first", view=function() return {minimal=ui.image(asset)} end}
        "##,
    );
    let host = f.start();
    let first = published(&host);
    fs::remove_file(path).unwrap();
    assert!(host.send(
        "resource",
        PluginEvent::Custom {
            name: "reuse".into(),
            payload: Some(PNG.to_vec()),
        }
    ));
    let second = published(&host);
    let raw = &image(&first.minimal).source;
    assert_eq!(first.minimal.as_ref().unwrap().common.template, None);
    assert_eq!(
        second.compact_leading.as_ref().unwrap().common.template,
        None
    );
    assert_eq!(
        second.compact_trailing.as_ref().unwrap().common.template,
        Some(Color::semantic(Role::Positive))
    );
    assert_eq!(
        second.minimal.as_ref().unwrap().common.template,
        Some(Color::semantic(Role::Accent))
    );
    assert!(Arc::ptr_eq(raw, &image(&second.compact_leading).source));
    assert!(Arc::ptr_eq(raw, &image(&second.compact_trailing).source));
    let row = layout::compact(&second, 500., CompactKind::Single, None, &Monospace);
    assert!(matches!(row.primitives[0].paint, layout::Paint::Image(..)));
    assert!(
        matches!(&row.primitives[1].paint, layout::Paint::Template(source, ImageFit::Stretch, tint)
        if Arc::ptr_eq(raw, source) && *tint == Color::semantic(Role::Positive))
    );
    let small = &image(&second.minimal).source;
    assert_eq!((small.width, small.height), (3, 3));
    assert!(Arc::ptr_eq(small, &image(&second.expanded.leading).source));
    let ViewKind::AvatarGroup(group) = &second.expanded.center.unwrap().kind else {
        panic!()
    };
    assert_eq!(group.len(), 2);
    for item in group.iter() {
        assert!(matches!(&item.kind, ViewKind::Image(i) if Arc::ptr_eq(&i.source, raw)));
    }
}

#[test]
fn image_filters_cache_by_pixels_parameters_and_dip_target_without_recoloring_source() {
    let f = Fixture::new();
    fs::write(f.dir.join("plugins/asset.png"), PNG).unwrap();
    f.plugin(
        "effects",
        r##"
        local ui = island.ui
        local src = ui.image_source("asset.png")
        for _, key in ipairs{"blur","brightness","saturation"} do
            for _, n in ipairs{-1, -1e-80, 1/0, 0/0, "1", true} do
                assert(not pcall(ui.image, src, {[key]=n, placeholder="#FF0000"}))
            end
        end
        local opts = {size={w=8,h=4}, blur=1}
        local a = ui.image(src, opts)
        opts.blur = 0
        island.activity {accent="#010203", view=function()
            return {
                compact={leading=a, trailing=ui.image("asset.png", {size={w=8,h=4}, blur=1})},
                minimal=ui.image(src, {size={w=4,h=2}, blur=1}),
                expanded={
                    leading=ui.image(src, {brightness=0.5, saturation=0}),
                    center=ui.image(src, {blur=0, brightness=1, saturation=1}),
                    trailing=ui.image(src, {brightness=0.5}),
                    bottom=ui.image(src, {brightness=0, saturation=2}),
                },
            }
        end}
        "##,
    );
    let host = f.start();
    let HostCommand::Upsert(snapshot) = next(&host) else {
        panic!()
    };
    assert_eq!(
        snapshot.accent,
        Some(island_core::view::Color::rgb(0x010203))
    );
    let v = &snapshot.views;
    let blurred = &image(&v.compact_leading).source;
    assert!(Arc::ptr_eq(blurred, &image(&v.compact_trailing).source));
    let more = &image(&v.minimal).source;
    let original = &image(&v.expanded.center).source;
    assert_eq!((blurred.width, blurred.height), (8, 4));
    assert_eq!((more.width, more.height), (8, 4));
    assert_ne!(blurred.source_hash, original.source_hash);
    assert_ne!(blurred.source_hash, more.source_hash);
    // 原图左右两半分别是半透明红和不透明蓝，蓝色应向左扩散，半径越大扩散越远。
    assert_eq!(&original.bgra[..4], &[0, 0, 128, 128]);
    assert!(blurred.bgra[8] > 0 && more.bgra[8] > blurred.bgra[8]);
    for p in more.bgra.as_chunks::<4>().0 {
        assert!(p[0] <= p[3] && p[2] <= p[3] && p[1] == 0);
    }
    let gray = &image(&v.expanded.leading).source;
    let dim = &image(&v.expanded.trailing).source;
    assert_ne!(gray.source_hash, dim.source_hash);
    assert_eq!(&gray.bgra[..4], &[14, 14, 14, 128]);
    assert_eq!(&dim.bgra[..4], &[0, 0, 64, 128]);
    assert_eq!(&image(&v.expanded.bottom).source.bgra[..4], &[0, 0, 0, 128]);
}

#[test]
fn image_background_is_a_separate_cover_target_and_never_takes_input() {
    use island_core::{
        activity::Presentation, layout::Slot, prefs::PreviewResponse, stage::preview,
    };

    let f = Fixture::new();
    image::RgbaImage::from_fn(192, 96, |x, _| {
        if x < 96 {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([0, 0, 255, 255])
        }
    })
    .save(f.dir.join("plugins/scene.png"))
    .unwrap();
    f.plugin(
        "scene",
        r##"
        local ui = island.ui
        local src = ui.image_source("scene.png")
        local art = ui.image(src, {key="shared", blur=8, fit="contain", corner=17})
        local shade = ui.canvas(1, 1, function(g) g:rect(0,0,1,1,{color="#00000080"}) end)
        for _, bg in ipairs{
            ui.image(src, {padding=1}), ui.image(src, {frame={w=40}}),
            ui.zstack{art,ui.zstack{shade}}, ui.zstack{art,ui.text("bad")},
            ui.zstack{art,ui.button(shade,function() end)}, ui.avatar_group{{src=src}}
        } do
            assert(not pcall(island.alert, {view={compact={leading=art},
                expanded={background=bg,center=art}}}))
        end
        assert(not pcall(island.alert, {view={compact={leading=art}, expanded={background=art}}}))
        island.activity {view=function() return {compact={leading=art}, expanded={
            size={tier="xl", w=1100, h=560}, background=ui.zstack{art, shade, opacity=.75}, center=art
        }} end}
        "##,
    );
    let host = f.start();
    let views = published(&host);
    let compact = image(&views.compact_leading);
    assert_eq!((compact.source.width, compact.source.height), (50, 25));
    let center = image(&views.expanded.center);
    assert_eq!((center.source.width, center.source.height), (160, 80));
    assert_eq!(center.fit, ImageFit::Contain);
    let stage = preview::settled(
        &PreviewResponse {
            views,
            accent: None,
        },
        Presentation::Expanded,
        None,
        Monospace,
    )
    .unwrap();
    let mut layers = 0;
    stage.draw_commands(|c| {
        if c.path.slot == Slot::Background {
            assert!(!c.blocks_input && !c.interactive && !c.migrating);
            assert_eq!((c.rect.width, c.rect.height, c.radius), (1100., 560., 0.));
            assert_eq!(c.opacity, 0.75);
            match (layers, c.paint) {
                (0, layout::Paint::Image(pixels, ImageFit::Cover)) => {
                    assert_eq!((pixels.width, pixels.height), (192, 96));
                    assert!(pixels.opaque);
                    assert!(pixels.bgra[4 * 95] > 0);
                    // 按首选尺寸换算后半径为 1 像素，蓝色不会像默认 XL 那样扩散至第 92 列。
                    assert_eq!(pixels.bgra[4 * 92], 0);
                }
                (1, layout::Paint::Canvas(_)) => {}
                _ => panic!("unexpected background layer"),
            }
            layers += 1;
        }
    });
    assert_eq!(layers, 2);
    assert!(stage.is_settled());
}

#[test]
fn invalid_image_inputs_raise_lua_errors_and_leave_the_decoder_usable() {
    let f = Fixture::new();
    fs::write(f.dir.join("plugins/good.png"), PNG).unwrap();
    f.plugin(
        "bad-images",
        r#"
        local image = island.ui.image
        for _, source in ipairs({"missing.png", {}, {bytes=""}, {bytes="\0bad"}, {hicon=0}}) do
            assert(not pcall(image, source))
        end
        for _, size in ipairs({{}, 0, -1, {w=2}, 0/0, 1/0, {w=1,h=-1}}) do
            assert(not pcall(image, "good.png", {size=size}))
        end
        island.activity {view=function() return {minimal=image("good.png")} end}
    "#,
    );
    let host = f.start();
    assert_eq!(
        &image(&published(&host).minimal).source.bgra[..4],
        &[0, 0, 128, 128]
    );
}
