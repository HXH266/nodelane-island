use super::*;
use island_core::{
    activity::Presentation,
    prefs::PreviewResponse,
    view::{Align, Canvas, CanvasScroll, ViewKind},
};

const CARD: BlobId = BlobId::Expanded(Anchor::Dock);
const BASE: Color = Color::rgb(0x134d71);
const LIGHT: Color = Color::rgb(0x58cef8);
const SHADE: Color = Color::rgba(0x00000080);

fn fill(rect: Rect, color: Color) -> CanvasOp {
    CanvasOp::Rect {
        rect,
        color: color.into(),
        corner: 0.,
    }
}

fn solid(side: f32) -> View {
    View::canvas(side, side, [fill(Rect::new(0., 0., side, side), BASE)])
}

fn animated() -> View {
    let light = View::new(ViewKind::Canvas(Canvas {
        width: 1.,
        height: 1.,
        ops: [fill(Rect::new(0.1, 0., 0.1, 1.), LIGHT)].into(),
        scroll: Some(CanvasScroll {
            vertical: false,
            period_ms: 2000_u16.try_into().unwrap(),
        }),
        instant: false,
        hover: false,
        generation: 0,
    }));
    let shade = View::canvas(1., 1., [fill(Rect::new(0., 0., 1., 0.5), SHADE)]);
    View::zstack(Align::Center, vec![solid(1.), light, shade])
}

fn views(background: Option<View>) -> ActivityViews {
    ActivityViews {
        compact_leading: Some(View::symbol("Music")),
        expanded: ExpandedViews {
            center: Some(View::text("深海漫游", TextStyle::Title)),
            background,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn layers(d: &Desktop) -> &Layers {
    d.gpu.pool[d.gpu.order[0]]
        .buffers
        .as_ref()
        .unwrap()
        .content_layers()
}

#[test]
fn background_readback() -> Result<()> {
    let scale = 1.25;
    let mut d = Desktop::new(scale, false)?;
    let work = Rect::new(336., 0., 280., 512.);
    d.input(Input::Viewport(Viewport {
        monitor: work,
        work,
    }));
    d.activity("music", 1, views(None));
    d.settle();
    d.open();
    d.settle();
    let before = d.capture(None)?;
    assert_eq!(layers(&d).count, 1);
    let replace = |d: &mut Desktop, background| {
        d.activity("music", 1, views(background));
        d.settle();
        d.capture(None)
    };
    let full = replace(&mut d, Some(solid(1.)))?;
    assert_eq!(layers(&d).count, 2);
    let r = d.blob(CARD).contour.rect();
    assert_eq!(r.width, work.width - 32.);
    let at = |x, y| Point::new(r.x + x * r.width, r.y + y * r.height);
    let x = (at(0.2, 0.).x * scale) as i32;
    let top = (r.y * scale).round() as i32;
    assert_eq!(pixel(&full, x, top), pixel(&before, x, top));
    near(pixel(&full, x, top + 1), bgra(BASE));
    near(d.pixel(&full, at(0.5, 0.94)), bgra(BASE));
    near(
        d.pixel(&full, Point::new(r.midpoint().x, r.y - 3.)),
        bgra(Color::ISLAND_BG),
    );
    let original = before.bgra.as_chunks::<4>().0;
    let white = bgra(Color::TEXT_PRIMARY);
    assert!(original.contains(&white));
    for (&a, &b) in original.iter().zip(full.bgra.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3]);
        if a == white {
            assert_eq!(a, b);
        }
    }
    assert_idle(&mut d)?;
    assert!(replace(&mut d, None)?.bgra == before.bgra);
    // 去掉背景后复用双层纹理，绑定给主题的 t0 只能看到当前正文层。
    assert_eq!(layers(&d).count, 2);
    assert_eq!(d.gpu.pool[d.gpu.order[0]].last.unwrap().layers, 1);
    d.input(Input::ReducedMotion(true));
    let reduced = replace(&mut d, Some(animated()))?;
    near(d.pixel(&reduced, at(0.15, 0.75)), bgra(LIGHT));
    near(
        d.pixel(&reduced, at(0.15, 0.25)),
        over(bgra(LIGHT), SHADE, 1.),
    );
    assert_idle(&mut d)?;

    d.input(Input::ReducedMotion(false));
    for _ in 0..25 {
        d.advance(Duration::from_millis(20));
    }
    let moving = d.capture(None)?;
    near(d.pixel(&moving, at(0.3, 0.75)), bgra(BASE));
    near(d.pixel(&moving, at(0.4, 0.75)), bgra(LIGHT));
    let (presents, commits) = (d.gpu.presents, d.gpu.draw_commits);
    let texture = layers(&d).view(2).clone();
    for _ in 0..8 {
        assert!(d.advance(Duration::from_millis(16)));
        d.gpu.draw(&d.stage, None)?;
    }
    assert_eq!(d.gpu.presents - presents, 8);
    assert_eq!(d.gpu.draw_commits, commits);
    assert_eq!(layers(&d).view(2), &texture);
    assert!(layers(&d).scratch.get().is_none());

    let stop = |d: &mut Desktop, input| {
        d.input(input);
        d.settle();
        d.gpu.draw(&d.stage, None)?;
        assert_idle(d)
    };
    stop(&mut d, Input::OutsideDown)?;
    d.open();
    for _ in 0..8 {
        d.advance(Duration::from_millis(16));
    }
    let opening = d.capture(None)?;
    let card = d.blob(CARD).contour;
    let dock = d.blob(BlobId::Anchor(Anchor::Dock)).contour;
    let mut colored = 0;
    for (i, &[b, g, r, a]) in opening.bgra.as_chunks::<4>().0.iter().enumerate() {
        assert!(r.max(g).max(b) <= a);
        if b > r.saturating_add(12) {
            let x = opening.left + i as i32 % opening.width as i32;
            let y = opening.top + i as i32 / opening.width as i32;
            let p = Point::new((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
            // 运动中交换链读回取整，实时轮廓仍用亚像素坐标。
            assert!(card.sdf(p) * scale < 1. && dock.sdf(p) * scale > -1.);
            colored += 1;
        }
    }
    assert!(colored > 100);
    stop(&mut d, Input::Hidden(true))
}

#[test]
fn image_background_covers_the_contour_below_canvas_and_foreground() -> Result<()> {
    use island_core::view::DecodedImage;

    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    // M 的 380×144 内容框应只看到方图中间的蓝色带；拉伸或 contain 会露出上下亮带。
    let image = View::image(
        std::sync::Arc::new(DecodedImage {
            natural: (64, 64),
            width: 64,
            height: 64,
            source_hash: 19,
            opaque: true,
            bgra: [
                bgra(LIGHT).repeat(64 * 16),
                bgra(BASE).repeat(64 * 32),
                bgra(LIGHT).repeat(64 * 16),
            ]
            .concat()
            .into(),
        }),
        None,
        Some(180.),
    );
    let shade = View::canvas(1., 1., [fill(Rect::new(0., 0., 1., 0.5), SHADE)]);
    for scale in [1., 1.25, 2.] {
        let mut render = |layer| {
            let preview = PreviewResponse {
                views: views(Some(layer)),
                accent: None,
            };
            renderer.pixels(&preview, Presentation::Expanded, None, scale, f32::MAX)
        };
        for mixed in [false, true] {
            let layers = |bottom| {
                if mixed {
                    View::zstack(Align::Center, vec![bottom, shade.clone()])
                } else {
                    bottom
                }
            };
            let expected = render(layers(solid(1.)))?;
            let actual = render(layers(image.clone()))?;
            assert_eq!(
                (actual.width, actual.height),
                (expected.width, expected.height)
            );
            assert!(actual.bgra.as_chunks::<4>().0.contains(&bgra(BASE)));
            // 比较全帧，覆盖裁剪、描边、液桥、文字和压暗层次序。
            for (&a, &b) in actual.bgra.iter().zip(expected.bgra.iter()) {
                assert!(a.abs_diff(b) <= 1, "{scale}× mixed={mixed}: {a} vs {b}");
            }
        }
    }
    Ok(())
}

#[test]
fn background_preview_skips_overflowing_transforms_and_freezes_scroll() -> Result<()> {
    let _apartment = Apartment::init()?;
    let mut renderer = PreviewRenderer::new()?;
    let mut render = |background| {
        let preview = PreviewResponse {
            views: views(background),
            accent: None,
        };
        renderer.pixels(&preview, Presentation::Expanded, None, 1.25, f32::MAX)
    };
    let empty = render(None)?;
    for side in [f32::MIN_POSITIVE, f32::MAX] {
        assert!(render(Some(solid(side)))?.bgra == empty.bgra);
    }
    let first = render(Some(animated()))?;
    assert!(first.bgra.as_chunks::<4>().0.contains(&bgra(LIGHT)));
    assert!(first.bgra == render(Some(animated()))?.bgra);
    Ok(())
}

#[test]
fn capsule_background_fills_the_collapsed_body_below_ink_and_scrolls() -> Result<()> {
    let scale = 1.25;
    let mut d = Desktop::new(scale, false)?;
    let work = Rect::new(336., 0., 280., 512.);
    d.input(Input::Viewport(Viewport {
        monitor: work,
        work,
    }));
    d.activity("music", 1, views(None));
    d.settle();
    let before = d.capture(None)?;

    // 先在降低动态效果下检查静态首帧，再恢复动效验证胶囊主体持续滚动。
    d.input(Input::ReducedMotion(true));
    let mut capsule = views(None);
    capsule.background = Some(animated());
    d.activity("music", 1, capsule);
    d.settle();
    let full = d.capture(None)?;
    assert_eq!(layers(&d).count, 2);
    let r = d.blob(BlobId::Anchor(Anchor::Dock)).contour.rect();
    assert_eq!(r.height, 34.);
    let at = |x, y| Point::new(r.x + x * r.width, r.y + y * r.height);
    let x = (at(0.15, 0.).x * scale) as i32;
    let top = (r.y * scale).round() as i32;
    assert_eq!(pixel(&full, x, top), pixel(&before, x, top));
    near(d.pixel(&full, at(0.3, 0.75)), bgra(BASE));
    near(d.pixel(&full, at(0.15, 0.75)), bgra(LIGHT));
    near(d.pixel(&full, at(0.15, 0.25)), over(bgra(LIGHT), SHADE, 1.));
    let original = before.bgra.as_chunks::<4>().0;
    let white = bgra(Color::TEXT_PRIMARY);
    assert!(original.contains(&white));
    for (&a, &b) in original.iter().zip(full.bgra.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3]);
        if a == white {
            assert_eq!(a, b);
        }
    }
    assert_idle(&mut d)?;

    d.input(Input::ReducedMotion(false));
    for _ in 0..25 {
        d.advance(Duration::from_millis(20));
    }
    let moving = d.capture(None)?;
    near(d.pixel(&moving, at(0.3, 0.75)), bgra(BASE));
    near(d.pixel(&moving, at(0.4, 0.75)), bgra(LIGHT));

    // 移除主体背景后恢复纯黑胶囊和零唤醒。
    let plain = views(None);
    d.activity("music", 1, plain);
    d.settle();
    let back = d.capture(None)?;
    assert!(!d.stage.has_background(&BlobId::Anchor(Anchor::Dock)));
    for (&a, &b) in before.bgra.iter().zip(back.bgra.iter()) {
        assert!(a.abs_diff(b) <= 1);
    }
    assert_idle(&mut d)?;
    Ok(())
}
