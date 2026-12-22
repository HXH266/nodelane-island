use super::*;
use island_core::{
    activity::{ChannelPolicy, ExpandedSize, ON_DEMAND_LEAVE_DELAY, Residency},
    arbiter::Owner,
    scene::SegmentKind,
};

const DOCK: BlobId = BlobId::Anchor(Anchor::Dock);
const FIRST: BlobId = BlobId::Anchor(Anchor::More(None, 0));

fn entry(d: &Desktop) -> Rect {
    let more = d.stage.segments(&DOCK).last().unwrap();
    assert_eq!(more.kind, SegmentKind::Selector);
    more.rect
}

fn click(d: &mut Desktop, point: Point) {
    d.input(Input::Down(point, Gesture::Left));
    d.input(Input::Up(point));
}

fn timer(name: &str) -> ActivityViews {
    ActivityViews {
        compact_leading: Some(View::text(name, TextStyle::Label).key("name")),
        compact_trailing: Some(View::text("25:00", TextStyle::Metric).key("remaining")),
        expanded: ExpandedViews {
            size: ExpandedSize::S,
            leading: Some(View::ring(0.75, Some(Color::SEMANTIC_WARNING))),
            center: Some(View::text(name, TextStyle::Title).key("name")),
            trailing: Some(View::text("25:00", TextStyle::Metric).key("remaining")),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn selector_readback() -> TestResult {
    for scale in SCALES {
        let mut d = Desktop::new(scale, false)?;
        let mut policy = PluginPolicy::default();
        policy.channels.insert(
            "default".into(),
            ChannelPolicy::Activity {
                resident: Residency::OnDemand,
            },
        );
        d.input(Input::Configure("test".into(), policy));
        let mut frames = vec![];
        let names = [
            "专注", "咖啡", "阅读", "写作", "午休", "听力", "跑步", "散步", "烘焙", "拉伸", "小憩",
            "背词", "泡茶", "通勤", "洗衣", "练琴", "冥想", "健身", "会议", "晚餐",
        ];
        for (i, name) in names.iter().enumerate() {
            d.activity(name, 100 - i as u8, timer(name));
            match i + 1 {
                1 => {
                    d.settle();
                    d.open();
                    d.settle();
                    frames.push(("single", d.capture(None)?));
                }
                count @ (2 | 3 | 5 | 7) => {
                    d.settle();
                    let p = entry(&d).midpoint();
                    click(&mut d, p);
                    d.settle();
                    assert_eq!(d.stage.frame().blobs.len(), count);
                    let last = d
                        .blob(BlobId::Anchor(Anchor::More(None, count as u8 - 2)))
                        .contour
                        .rect();
                    let image = d.capture(None)?;
                    let below = Point::new(last.midpoint().x, last.bottom() + 3.);
                    assert!(d.pixel(&image, below)[3] < 255);
                    frames.push((
                        match count {
                            2 => "two",
                            3 => "two-rows",
                            5 => "five",
                            _ => "six-rows",
                        },
                        image,
                    ));
                    if count == 5 {
                        for (j, (icon, label, value)) in [
                            (
                                View::symbol_with("Cloud", None, Some(Color::ACCENT_DEFAULT)),
                                "小雨",
                                "18°",
                            ),
                            (
                                View::ring(0.72, Some(Color::SEMANTIC_POSITIVE)),
                                "正在同步文档",
                                "72% · 8.4 MB/s",
                            ),
                            (
                                View::symbol_with(
                                    "Headphones",
                                    None,
                                    Some(Color::SEMANTIC_WARNING),
                                ),
                                "耳机",
                                "86%",
                            ),
                            (View::symbol("Calendar"), "下次会议", "14:30"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            d.activity(
                                names[j + 1],
                                99 - j as u8,
                                ActivityViews {
                                    compact_leading: Some(View::hstack(
                                        6.,
                                        vec![icon, View::text(label, TextStyle::Label)],
                                    )),
                                    compact_trailing: Some(View::text(value, TextStyle::Metric)),
                                    ..Default::default()
                                },
                            );
                        }
                        d.input(Input::Move(
                            d.blob(BlobId::Anchor(Anchor::More(None, 1))).contour.center,
                        ));
                        d.settle();
                        assert!(
                            d.blob(BlobId::Anchor(Anchor::More(None, 1)))
                                .contour
                                .rect()
                                .width
                                > d.blob(FIRST).contour.rect().width
                        );
                        frames.push(("mixed", d.capture(None)?));
                        for (j, name) in names[1..5].iter().enumerate() {
                            d.activity(name, 99 - j as u8, timer(name));
                        }
                        d.input(Input::Move(p));
                        d.settle();
                        let dock = d.blob(DOCK).contour.center;
                        let target = d.blob(BlobId::Anchor(Anchor::More(None, 1))).contour.center;
                        click(&mut d, target);
                        d.settle();
                        assert_eq!(
                            d.blob(BlobId::Expanded(Anchor::Dock)).owner,
                            Some(Owner::Activity(ActivityId::new("test", names[2])))
                        );
                        frames.push(("selected", d.capture(None)?));
                        d.input(Input::OutsideDown);
                        d.input(Input::Move(dock));
                        d.settle();
                        for _ in 0..2 {
                            d.input(Input::Wheel {
                                point: dock,
                                delta: -120,
                            });
                            d.settle();
                        }
                    }
                    d.input(Input::Key(NavigationKey::Escape));
                    d.settle();
                }
                _ => {}
            }
        }
        let p = entry(&d).midpoint();
        let blank = Point::new(p.x, p.y - 7.);
        d.input(Input::Move(Point::new(p.x - 15., p.y)));
        d.settle();
        let rest = d.capture(None)?;
        d.input(Input::Move(p));
        d.settle();
        let hover = d.capture(None)?;
        d.input(Input::Down(p, Gesture::Left));
        d.settle();
        let press = d.capture(None)?;
        for image in [&rest, &hover, &press] {
            assert_eq!(d.pixel(image, blank), [0, 0, 0, 255]);
        }
        assert!(d.pixel(&rest, p)[0] < d.pixel(&hover, p)[0]);
        assert_eq!(d.stage.segments(&DOCK).last().unwrap().scale, 0.96);
        frames.extend([("after", rest), ("hover", hover), ("press", press)]);
        d.input(Input::Up(p));
        assert!(d.stage.more_open() && !d.stage.menu_open());
        for name in [
            "open-016", "open-032", "open-048", "open-064", "open-080", "open-096", "open-112",
            "open-128", "open-144", "open-160", "open-176", "open-192", "open-208", "open-224",
            "open-240", "open-256",
        ] {
            d.advance(Duration::from_millis(16));
            frames.push((name, d.capture(None)?));
        }
        d.settle();
        let first = d.blob(FIRST).contour.rect();
        let point = first.midpoint();
        assert_eq!(first.width, 168.);
        assert_eq!(first.height, 34.);
        assert_eq!(first.y - d.blob(DOCK).contour.rect().bottom(), 6.);
        let image = d.capture(None)?;
        let bridge = Point::new(p.x, first.y - 3.);
        assert_eq!(d.stage.frame().blobs.len(), 7);
        for i in 0..6 {
            let row = d.blob(BlobId::Anchor(Anchor::More(None, i))).contour.rect();
            let gap = Point::new(p.x, row.y - 3.);
            assert!(d.stage.frame().hit(gap).is_some());
            assert_eq!(d.pixel(&image, gap), [0, 0, 0, 255]);
            assert!(d.pixel(&image, Point::new(row.right() - 2., row.y - 3.))[3] < 255);
        }
        frames.push(("twenty", image));
        // 保持更多打开，验证换边后首行液桥的绘制和命中同步翻转。
        d.input(Input::DockPosition(DockPosition::BottomRight));
        d.settle();
        let up = Point::new(entry(&d).midpoint().x, d.blob(DOCK).contour.rect().y - 3.);
        let image = d.capture(None)?;
        assert_eq!(d.pixel(&image, up), [0, 0, 0, 255]);
        assert!(d.stage.frame().hit(up).is_some());
        frames.push(("bottom-right", image));
        assert_idle(&mut d)?;
        d.input(Input::DockPosition(DockPosition::TopCenter));
        d.settle();
        d.input(Input::Wheel { point, delta: -120 });
        d.advance(Duration::from_millis(80));
        frames.push(("turn", d.capture(None)?));
        d.settle();
        assert_eq!(
            d.blob(FIRST).owner,
            Some(Owner::Activity(ActivityId::new("test", names[2])))
        );
        frames.push(("turned", d.capture(None)?));
        d.input(Input::Wheel { point, delta: 120 });
        d.settle();
        frames.push(("first", d.capture(None)?));
        for _ in 0..13 {
            d.input(Input::Wheel { point, delta: -120 });
            d.advance(Duration::from_millis(150));
        }
        d.settle();
        let last = d.blob(BlobId::Anchor(Anchor::More(None, 5)));
        assert_eq!(
            last.owner,
            Some(Owner::Activity(ActivityId::new("test", names[19])))
        );
        frames.push(("last", d.capture(None)?));
        assert_idle(&mut d)?;
        click(&mut d, p);
        assert!(!d.stage.more_open());
        for name in [
            "close-016",
            "close-032",
            "close-048",
            "close-064",
            "close-080",
            "close-096",
            "close-112",
            "close-128",
        ] {
            d.advance(Duration::from_millis(16));
            let image = d.capture(None)?;
            frames.push((name, image));
        }
        d.settle();
        frames.push(("closed", d.capture(None)?));
        d.input(Input::ReducedMotion(true));
        d.settle();
        let dots = d.capture(None)?;
        assert_eq!(d.pixel(&dots, p), bgra(Color::TEXT_PRIMARY));
        assert_eq!(d.pixel(&dots, blank), bgra(Color::ISLAND_BG));
        frames.push(("dots-reduced", dots));
        click(&mut d, p);
        d.settle();
        let reduced = d.capture(None)?;
        assert!(d.stage.frame().hit(bridge).is_none());
        assert!(d.pixel(&reduced, bridge)[3] < 255);
        for i in 0..6 {
            let row = d.blob(BlobId::Anchor(Anchor::More(None, i))).contour.rect();
            assert!(d.pixel(&reduced, Point::new(row.midpoint().x, row.y - 3.))[3] < 255);
        }
        frames.push(("reduced", reduced));
        d.input(Input::ReducedMotion(false));
        let work = Rect::new(360., 0., 232., 512.);
        d.input(Input::Viewport(Viewport {
            monitor: work,
            work,
        }));
        d.settle();
        let narrow = d.blob(FIRST).contour.rect();
        assert!(narrow.x >= work.x + 8. && narrow.right() <= work.right() - 8.);
        assert_eq!(narrow.width, 168.);
        frames.push(("narrow", d.capture(None)?));
        d.activity(
            names[1],
            99,
            ActivityViews {
                compact_leading: Some(View::text("任务提醒与日常专注时间管理", TextStyle::Label)),
                compact_trailing: Some(View::text("25:00", TextStyle::Metric)),
                ..Default::default()
            },
        );
        d.settle();
        frames.push(("long-name", d.capture(None)?));
        d.input(Input::Key(NavigationKey::Escape));
        d.input(Input::Move(d.blob(DOCK).contour.center));
        d.restore(
            names[5..15]
                .iter()
                .map(|name| ActivityId::new("test", name))
                .collect(),
            0.5,
            0.5,
        );
        for name in &names[..6] {
            d.input(Input::Command(HostCommand::Upsert(Box::new(
                ActivitySnapshot {
                    id: ActivityId::new("resident", name),
                    channel: "default".into(),
                    priority: 1,
                    active: false,
                    views: ActivityViews {
                        compact_leading: Some(View::text(name, TextStyle::Label)),
                        minimal: Some(View::symbol("Clock")),
                        ..Default::default()
                    },
                    accent: None,
                },
            ))));
        }
        d.settle();
        let detached = BlobId::Anchor(
            d.stage
                .anchor_for(&ActivityId::new("test", names[5]))
                .unwrap(),
        );
        let more = |d: &Desktop, id| {
            let dots = d.stage.segments(&id).last().unwrap();
            assert!(matches!(dots.kind, SegmentKind::Overflow(_)));
            dots.rect.midpoint()
        };
        let dock_entry = more(&d, DOCK);
        let remote = more(&d, detached);
        click(&mut d, remote);
        // 独立分组展开时，Dock 的按需归还倒计时仍在，不能等它到期才截图。
        let return_at = Some(d.now + ON_DEMAND_LEAVE_DELAY);
        for _ in 0..400 {
            d.advance(Duration::from_millis(7));
            if d.stage.is_settled() && d.stage.next_deadline() == return_at {
                break;
            }
        }
        assert!(d.stage.is_settled());
        assert_eq!(d.stage.next_deadline(), return_at);
        assert!(d.stage.more_open_at(*detached.anchor()));
        assert!(!d.stage.more_open_at(Anchor::Dock));
        let row = d.blob(BlobId::Anchor(detached.anchor().row(0)));
        assert_eq!(d.stage.hit_test(row.contour.center).unwrap().blob, row.id);
        frames.push(("detached-open", d.capture(None)?));
        d.input(Input::OutsideDown);
        assert!(!d.stage.more_open());
        assert_eq!(d.stage.arbiter().next_deadline(), return_at);
        d.input(Input::Move(Point::new(dock_entry.x - 15., dock_entry.y)));
        assert_eq!(d.stage.arbiter().next_deadline(), None);
        d.settle();
        let folded = d.capture(None)?;
        for p in [dock_entry, remote] {
            for dx in [-6., 0., 6.] {
                assert!(d.pixel(&folded, Point::new(p.x + dx, p.y))[0] > 0);
            }
            assert_eq!(d.pixel(&folded, Point::new(p.x, p.y + 7.)), [0, 0, 0, 255]);
        }
        frames.push(("folded", folded));
        let parked = d.blob(detached).contour.rect();
        click(&mut d, dock_entry);
        for _ in 0..400 {
            if d.advance(Duration::from_millis(16)) {
                d.gpu.draw(&d.stage, None)?;
            } else if d.stage.is_settled() {
                break;
            }
        }
        assert!(d.stage.more_open());
        let bottom = d
            .blob(BlobId::Anchor(Anchor::More(None, 5)))
            .contour
            .rect()
            .bottom();
        assert!(d.blob(detached).contour.rect().y >= bottom + 16.);
        frames.push(("folded-open", d.capture(None)?));
        click(&mut d, dock_entry);
        d.settle();
        assert_eq!(d.blob(detached).contour.rect(), parked);
        click(&mut d, dock_entry);
        d.settle();
        let from = d.blob(FIRST).contour.center;
        let held = d.blob(FIRST).owner.clone();
        let to = Point::new(work.midpoint().x, work.bottom() - 72.);
        d.input(Input::Down(from, Gesture::Left));
        d.input(Input::Move(to));
        for _ in 0..16 {
            d.advance(Duration::from_millis(16));
            d.gpu.draw(&d.stage, None)?;
        }
        assert!(d.stage.capturing() && !d.stage.more_open());
        frames.push(("drag", d.capture(None)?));
        d.input(Input::Up(to));
        assert!(
            d.stage
                .frame()
                .blobs
                .iter()
                .any(|b| b.owner == held && matches!(b.id, BlobId::Anchor(Anchor::Detached(_))))
        );
        export_dpi("ISLAND_EXPORT_SELECTOR_FRAMES", scale, frames)?;
    }
    Ok(())
}
