//! Rust demo's desktop acceptance scenario.
use island_core::{
    arbiter::Owner,
    geometry::Point,
    layout::{Identity, NodeId, Paint},
    scene::{Anchor, BlobId, SceneBlob, Segment, SegmentKind},
    view::{Color, Rect},
};
use island_win::{DesktopProbe, Error, Pixels, Sample, export_frames, process_cpu};
use std::{path::PathBuf, time::Duration};

pub struct Smoke {
    pub directory: Option<PathBuf>,
    pub idle: Duration,
}

impl Default for Smoke {
    fn default() -> Self {
        Self {
            directory: None,
            idle: Duration::from_secs(1),
        }
    }
}

struct DemoFrame<'a>(Sample<'a>);

impl<'a> std::ops::Deref for DemoFrame<'a> {
    type Target = Sample<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DemoFrame<'_> {
    fn blob(&self, id: BlobId) -> Option<&SceneBlob> {
        self.stage().frame().blobs.iter().find(|b| b.id == id)
    }
    fn dock(&self) -> Result<&SceneBlob, Error> {
        self.blob(BlobId::Anchor(Anchor::Dock))
            .ok_or(Error::Check("missing Dock"))
    }
    fn expanded(&self) -> Option<&SceneBlob> {
        self.stage()
            .frame()
            .blobs
            .iter()
            .find(|b| matches!(b.id, BlobId::Expanded(_)) && b.interactive)
    }
    fn owner(&self) -> Option<&str> {
        match self.stage().arbiter().decision().dock.first()? {
            Owner::Activity(id) | Owner::Alert(id) => Some(&id.id),
            Owner::Overflow(_) => None,
        }
    }
    fn button(&self, key: &str) -> Result<(), Error> {
        let mut p = None;
        self.stage().draw_commands(|c| {
            if c.interactive
                && matches!(c.paint, Paint::Button(_))
                && matches!(c.node,NodeId::Stable(Identity::Key(k)) if &*k.0==key)
            {
                p = Some(c.rect.midpoint());
            }
        });
        self.click(p.ok_or(Error::Check("missing demo button"))?)
    }
    fn segment(&self, name: &str) -> Result<Segment<'_>, Error> {
        self.stage()
            .frame()
            .blobs
            .iter()
            .filter(|b| b.interactive)
            .flat_map(|b| self.stage().segments(&b.id))
            .find(
                |s| matches!(s.owner,Owner::Activity(id)|Owner::Alert(id) if id.id.as_ref()==name),
            )
            .ok_or(Error::Check("missing visible Segment"))
    }
    fn center(&self, name: &str) -> Result<Point, Error> {
        Ok(self.segment(name)?.rect.midpoint())
    }
    fn wheel(&self) -> Result<(), Error> {
        self.wheel_at(self.dock()?.contour.center, 120)
    }
    fn detached(&self) -> Option<&SceneBlob> {
        self.stage()
            .frame()
            .blobs
            .iter()
            .find(|b| matches!(b.id, BlobId::Anchor(Anchor::Detached(_))))
    }
    fn download_anchor(&self) -> Result<&SceneBlob, Error> {
        // 横排 peek 会占据首单元，按实际成员确认 download 所在的锚点。
        self.detached()
            .filter(|b| {
                self.stage()
                    .segments(&b.id)
                    .any(|s| matches!(s.owner, Owner::Activity(id) if id.id.as_ref() == "download"))
            })
            .ok_or(Error::Check("missing download Detached Blob"))
    }
    fn landing(&self) -> Point {
        let v = self.viewport();
        let dock = v.dock();
        Point::new(dock.x + v.work.width * 0.20, dock.y + v.work.height * 0.64)
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Compact,
    Hover,
    HoverSlide,
    AllResidents,
    HideDemand,
    Migration,
    Expanded,
    Reduced,
    ResumeMotion,
    Fade,
    Track,
    Playback,
    Lyrics,
    Queue,

    Timer,
    Digits,
    Reset,
    Solo,
    Absorbed,
    Wheel,
    DragBridge,
    Drag,
    Release,
    Download,
    Level,
    Console,
    Peek,
    AfterPeek,
    BannerConsole,
    Banner,
    FullscreenConsole,
    Hidden,
    Prominent,
    ReturnHidden,
    Restored,
    Fuse,
    Redock,
    Narrow,
    Widen(&'static str, Point),
    Overflow,
    DesktopFused,
    GroupMove,
    GroupParked,
    Split,
    Lift(u8),
    Park(u8),
    Three,
    Idle,
    Done,
}

pub(crate) struct Probe {
    options: Smoke,
    step: Step,
    timeout: Duration,
    migration_samples: usize,
    frames: Vec<(&'static str, Pixels)>,
    idle: Option<(Duration, u64, u64, Duration)>,
}
impl Probe {
    pub fn new(options: Smoke) -> Self {
        Self {
            options,
            step: Step::Compact,
            timeout: Duration::from_secs(30),
            migration_samples: 0,
            frames: Vec::new(),
            idle: None,
        }
    }
    fn save(&mut self, name: &'static str, s: &DemoFrame<'_>) -> Result<Pixels, Error> {
        let p = s.capture()?;
        if !p.bgra.as_chunks::<4>().0.iter().any(|v| v[3] == 255) {
            return Err(Error::Check("empty GPU readback"));
        }
        println!(
            "{name}: frame={} presents={} clusters={} blobs={} interval_ms={:.2} missed_periods={} display={:?}",
            s.stats.frame,
            s.presents(),
            s.stage().frame().clusters.len(),
            s.stage().frame().blobs.len(),
            s.stats.interval_ms,
            s.stats.dropped,
            s.stats.displayed
        );
        Ok(p)
    }
    fn record(&mut self, name: &'static str, p: Pixels) {
        if self.options.directory.is_some() {
            self.frames.push((name, p));
        }
    }
    fn capture(&mut self, name: &'static str, s: &DemoFrame<'_>) -> Result<(), Error> {
        let p = self.save(name, s)?;
        self.record(name, p);
        Ok(())
    }
}

impl DesktopProbe for Probe {
    fn observe(&mut self, s: Sample<'_>) -> Result<bool, Error> {
        use Step::*;
        let s = DemoFrame(s);
        let settled = s.stage().is_settled();
        if s.now >= self.timeout && !matches!(self.step, Idle) {
            eprintln!(
                "smoke stuck at {:?} owner={:?} settled={settled}",
                self.step,
                s.owner()
            );
            return Err(Error::Check("desktop scenario timed out"));
        }
        let active = |name: &str| {
            s.expanded().is_some_and(|b|matches!(&b.owner,Some(Owner::Activity(id)|Owner::Alert(id)) if id.id.as_ref()==name))
        };
        if matches!(self.step, Migration | Expanded) && active("music") {
            check_departing_ink(&s)?;
            self.migration_samples += 1;
        }
        let next = match self.step {
            Compact
                if settled
                    && s.owner() == Some("music")
                    && s.stage().arbiter().decision().dock.len() == 3
                    && s.stage().frame().blobs.len() == 1 =>
            {
                let p = self.save("Compact", &s)?;
                check_ink(&s, &p, &["image", "text", "canvas", "ring"])?;
                self.record("Compact", p);
                s.move_pointer(s.center("music")?, false)?;
                Hover
            }
            Hover if settled && s.segment("music")?.surface_alpha > 0.15 => {
                self.capture("Compact-Hover", &s)?;
                s.move_pointer(s.center("timer")?, false)?;
                HoverSlide
            }
            HoverSlide if (0.015..0.14).contains(&s.segment("timer")?.surface_alpha) => {
                let mut surfaces = 0;
                let mut center = 0.;
                s.stage().segment_surfaces(&s.dock()?.id, |r, _| {
                    surfaces += 1;
                    center = r.midpoint().x;
                });
                if surfaces != 1 || !(s.center("music")?.x..s.center("timer")?.x).contains(&center)
                {
                    return Err(Error::Check("hover surface did not slide between Segments"));
                }
                self.capture("Segment-Hover-Slide", &s)?;
                s.wheel()?;
                AllResidents
            }
            AllResidents if settled && s.stage().segments(&s.dock()?.id).count() == 4 => {
                self.capture("On-Demand", &s)?;
                s.wheel()?;
                HideDemand
            }
            HideDemand if settled && s.stage().segments(&s.dock()?.id).count() == 3 => {
                s.click(s.center("music")?)?;
                Migration
            }
            Migration if s.expanded().is_some_and(|b| b.contour.blob.height > 40.) => {
                let mut images = 0;
                s.stage()
                    .draw_commands(|c| images += usize::from(matches!(c.paint, Paint::Image(..))));
                if images != 1 {
                    return Err(Error::Check("duplicate migrating image"));
                }
                self.capture("Migration", &s)?;
                Expanded
            }
            Expanded if settled && active("music") => {
                let p = self.save("Expanded-M", &s)?;
                let a = s.dock()?.contour;
                let b = s.expanded().expect("expanded music").contour;
                let bridge = Point::new(b.center.x, (a.rect().bottom() + b.rect().y) * 0.5);
                if b.center.x != s.center("music")?.x
                    || s.stage().segments(&s.dock()?.id).count() != 3
                    || a.sdf(bridge) <= 0.
                    || b.sdf(bridge) <= 0.
                    || pixel_at(&p, s.scale(), bridge)[3] < 245
                {
                    return Err(Error::Check(
                        "attached expansion liquid bridge or anchor missing",
                    ));
                }
                check_ink(&s, &p, &["image", "text", "symbol", "canvas", "button"])?;
                println!(
                    "migration_samples={} sibling_overlaps=0",
                    self.migration_samples
                );
                self.record("Expanded-M", p);
                s.reduced_motion(true)?;
                Reduced
            }
            Reduced
                if settled
                    && active("music")
                    && s.stage()
                        .frame()
                        .clusters
                        .iter()
                        .all(|c| c.couplings().is_empty()) =>
            {
                let p = self.save("Reduced-Motion", &s)?;
                let a = s.dock()?.contour;
                let b = s.expanded().expect("expanded music").contour;
                let gap = Point::new(b.center.x, (a.rect().bottom() + b.rect().y) * 0.5);
                if pixel_at(&p, s.scale(), gap)[3] >= 245 {
                    return Err(Error::Check("Reduced Motion retained the liquid bridge"));
                }
                self.record("Reduced-Motion", p);
                s.reduced_motion(false)?;
                ResumeMotion
            }
            ResumeMotion
                if settled
                    && s.stage()
                        .frame()
                        .clusters
                        .iter()
                        .any(|c| !c.couplings().is_empty()) =>
            {
                s.button("next")?;
                Fade
            }
            Fade => {
                // 换曲时封面交叉淡化，标题只能有一层清晰墨迹。
                let mut titles = 0;
                let mut changing = false;
                s.stage().draw_commands(|c| {
                    if matches!(c.node,NodeId::Stable(Identity::Key(k)) if &*k.0=="title") {
                        titles += 1;
                        changing = c.blur == 0. && (0.73..0.98).contains(&c.opacity);
                    }
                });
                if titles != 1 || !changing {
                    return Ok(false);
                }
                let p = self.save("Fade", &s)?;
                let mut covers = [None; 2];
                let mut peak = 0;
                s.stage().draw_commands(|c| {
                    if let Paint::Image(src, _) = c.paint
                        && matches!(c.node, NodeId::Stable(Identity::Key(k)) if k.0.as_ref() == "cover")
                        && c.opacity > 0.
                    {
                        let px = pixel_at(&p, s.scale(), c.rect.midpoint());
                        if px[..3].iter().any(|&v| v >= 16) {
                            covers[usize::from(c.interactive)] = Some(src.source_hash);
                        }
                    }
                    if matches!(c.node,NodeId::Stable(Identity::Key(k)) if &*k.0=="title") {
                        for x in 0..c.rect.width as i32 {
                            for y in 0..c.rect.height as i32 {
                                let px = pixel_at(
                                    &p,
                                    s.scale(),
                                    Point::new(c.rect.x + x as f32, c.rect.y + y as f32),
                                );
                                peak = peak.max(px[0]);
                            }
                        }
                    }
                });
                if peak < 100 {
                    return Err(Error::Check("title disappeared from GPU readback"));
                }
                if !matches!(covers, [Some(old), Some(new)] if old != new) {
                    return Err(Error::Check(
                        "keyed cover did not crossfade on track change",
                    ));
                }
                self.record("Fade", p);
                Track
            }
            Track if settled => {
                s.button("expand")?;
                Playback
            }
            Playback | Lyrics | Queue if settled && active("music") => {
                let mut position = None;
                s.stage().draw_commands(|c| {
                    if matches!(c.paint, Paint::PageIndicator { count: 3, .. }) {
                        position = c.progress;
                    }
                });
                let (expected, name, next) = match self.step {
                    Playback => (0., "Pager-Playback", Lyrics),
                    Lyrics => (0.5, "Pager-Lyrics", Queue),
                    _ => (1., "Pager-Queue", Timer),
                };
                if position != Some(expected) {
                    return Ok(false);
                }
                self.capture(name, &s)?;
                let mid = s.expanded().expect("expanded music").contour.center;
                match self.step {
                    Playback => s.wheel_at(mid, -120)?,
                    Lyrics => {
                        let up = Point::new(mid.x, mid.y - 40.);
                        s.press(mid)?;
                        s.move_pointer(up, true)?;
                        s.release(up)?;
                    }
                    _ => s.click(s.center("timer")?)?,
                }
                next
            }
            Timer if settled && active("timer") => {
                self.capture("Segment-Switch", &s)?;
                s.button("start")?;
                Digits
            }
            Digits => {
                let mut digit = false;
                s.stage().draw_commands(|c| {
                    digit |=
                        c.digit_window.is_some() && c.blur == 0. && (0.3..0.7).contains(&c.opacity)
                });
                if !digit {
                    return Ok(false);
                }
                self.capture("Numeric", &s)?;
                s.button("reset")?;
                Reset
            }
            Reset if settled => {
                s.button("solo")?;
                Solo
            }
            Solo if settled
                && !active("timer")
                && s.owner() == Some("timer")
                && s.stage().arbiter().decision().dock.len() == 1 =>
            {
                s.click(s.dock()?.contour.center)?;
                Absorbed
            }
            Absorbed if settled && active("timer") => {
                if s.blob(BlobId::Anchor(Anchor::Dock)).is_some()
                    || (s.expanded().expect("timer Expanded").contour.rect().y
                        - s.viewport().work.y
                        - 8.)
                        .abs()
                        > 0.05
                {
                    return Err(Error::Check("sole timer anchor was not absorbed"));
                }
                self.capture("Timer-Absorbed", &s)?;
                s.button("all")?;
                Wheel
            }
            Wheel if settled && s.expanded().is_none() => {
                let start = s.center("download")?;
                s.press(start)?;
                s.move_pointer(Point::new(s.viewport().dock().x, start.y + 40.), true)?;
                DragBridge
            }
            DragBridge if settled && s.stage().capturing() => {
                let frame = s.stage().frame();
                let a = s.dock()?;
                let b = s.detached().ok_or(Error::Check("missing lifted Blob"))?;
                let linked = frame.clusters.iter().any(|c| {
                    c.couplings().iter().any(|e| {
                        let ids = [e.a, e.b].map(|i| &frame.blobs[c.blobs()[usize::from(i)]].id);
                        e.k > 0. && ids.contains(&&a.id) && ids.contains(&&b.id)
                    })
                });
                let p = self.save("Drag-Bridge", &s)?;
                let gap = Point::new(
                    (a.contour.center.x + b.contour.center.x) * 0.5,
                    (a.contour.rect().bottom() + b.contour.rect().y) * 0.5,
                );
                if !linked
                    || a.contour.sdf(gap) <= 0.
                    || b.contour.sdf(gap) <= 0.
                    || pixel_at(&p, s.scale(), gap)[3] < 245
                {
                    return Err(Error::Check(
                        "dragged contours lack a visible liquid bridge",
                    ));
                }
                self.record("Drag-Bridge", p);
                s.move_pointer(s.landing(), true)?;
                Drag
            }
            Drag if settled && s.stage().capturing() => {
                let p = s
                    .detached()
                    .ok_or(Error::Check("drag did not lift Activity"))?
                    .contour
                    .center;
                if p.distance(s.landing()) > 2. {
                    return Err(Error::Check("capture did not follow pointer"));
                }
                s.capture_lost()?;
                Release
            }
            Release if !s.stage().capturing() && settled => {
                self.capture("Detached", &s)?;
                s.click(
                    s.detached()
                        .ok_or(Error::Check("capture loss discarded Placement"))?
                        .contour
                        .center,
                )?;
                Download
            }
            Download if settled && active("download") => {
                let p = self.save("Detached-Expanded", &s)?;
                check_ink(&s, &p, &["ring", "progress", "symbol", "text"])?;
                self.record("Detached-Expanded", p);
                s.outside()?;
                Level
            }
            Level if settled && s.expanded().is_none() => {
                if let Ok(p) = s.center("level") {
                    s.click(p)?;
                    Console
                } else {
                    s.wheel()?;
                    return Ok(false);
                }
            }
            Console if settled && active("level") => {
                self.capture("Expanded-L", &s)?;
                s.button("charging")?;
                Peek
            }
            Peek if settled && s.segment("charging").is_ok() => {
                let anchor = s.download_anchor()?;
                if !matches!(&anchor.owner, Some(Owner::Alert(id)) if id.id.as_ref() == "charging")
                    || s.owner() == Some("charging")
                {
                    return Err(Error::Check("charging peek did not follow download"));
                }
                self.capture("Peek", &s)?;
                AfterPeek
            }
            AfterPeek if settled && s.segment("charging").is_err() && s.expanded().is_none() => {
                if let Ok(p) = s.center("level") {
                    s.click(p)?;
                    BannerConsole
                } else {
                    s.wheel()?;
                    return Ok(false);
                }
            }
            BannerConsole if settled && active("level") => {
                s.button("low")?;
                Banner
            }
            Banner if settled && active("low") => {
                let b = s.expanded().expect("low has expansion");
                if b.id.anchor() != s.download_anchor()?.id.anchor() {
                    return Err(Error::Check("low banner did not follow download"));
                }
                self.capture("Expanded-S", &s)?;
                s.button("dismiss")?;
                FullscreenConsole
            }
            FullscreenConsole if settled => {
                if active("level") {
                    s.button("fullscreen")?;
                    Hidden
                } else if s.expanded().is_none() {
                    if let Ok(p) = s.center("level") {
                        s.click(p)?;
                    } else {
                        s.wheel()?;
                    }
                    return Ok(false);
                } else {
                    return Ok(false);
                }
            }
            Hidden
                if settled
                    && s.stage().arbiter().hidden()
                    && s.stage().frame().blobs.is_empty() =>
            {
                println!("Hidden: no visible Blob");
                Prominent
            }
            Prominent if settled && active("critical") => {
                let p = self.save("Prominent-XL", &s)?;
                let b = s.expanded().expect("critical has expansion");
                // 全屏只允许 download 锚点及其展开体穿透，Dock 仍须隐藏。
                if !s.stage().arbiter().hidden()
                    || b.id.anchor() != s.download_anchor()?.id.anchor()
                    || s.stage().frame().blobs.len() != 2
                    || (b.contour.blob.height - 260.).abs() > 0.05
                {
                    return Err(Error::Check("fullscreen prominent exception"));
                }
                let r = b.contour.rect();
                let edge = Point::new(r.center().0 + r.width * 0.25, r.y + 0.5 / s.scale());
                let px = pixel_at(&p, s.scale(), edge);
                if px[2] < 90 || px[2] < px[0].saturating_mul(2) {
                    return Err(Error::Check("prominent accent hairline"));
                }
                self.record("Prominent-XL", p);
                s.button("dismiss")?;
                ReturnHidden
            }
            ReturnHidden if settled && s.stage().frame().blobs.is_empty() => Restored,
            Restored if settled && !s.stage().arbiter().hidden() && s.detached().is_some() => {
                self.capture("Restored", &s)?;
                let start = s.detached().expect("restored Detached Blob").contour.center;
                s.press(start)?;
                s.move_pointer(s.viewport().dock(), true)?;
                Fuse
            }
            Fuse if settled && s.stage().capturing() => {
                s.release(s.viewport().dock())?;
                Redock
            }
            Redock if settled && s.detached().is_none() && !s.stage().capturing() => {
                self.capture("Fused", &s)?;
                s.move_pointer(Point::new(0., 0.), false)?;
                s.work_width(Some(264))?;
                Narrow
            }
            Narrow
                if settled
                    && s.stage()
                        .segments(&s.dock()?.id)
                        .any(|x| x.kind == SegmentKind::Minimal) =>
            {
                let name = ["timer", "download", "music"]
                    .into_iter()
                    .find(|n| s.segment(n).is_ok_and(|x| x.kind == SegmentKind::Minimal))
                    .ok_or(Error::Check("missing compressed Activity"))?;
                self.capture("Minimal", &s)?;
                s.move_pointer(s.center(name)?, false)?;
                Widen(name, s.center(name)?)
            }
            Widen(name, p)
                if settled
                    && s.segment(name)?.kind == SegmentKind::Compact
                    && s.segment(name)?.surface_alpha > 0.15 =>
            {
                if !s.stage().hit_test(p).is_some_and(|h| {
                    h.owner.as_ref()
                        == Some(s.segment(name).expect("visible hovered Segment").owner)
                }) {
                    return Err(Error::Check(
                        "hovered Segment moved away from stationary pointer",
                    ));
                }
                self.capture("Minimal-Hover", &s)?;
                s.move_pointer(Point::new(0., 0.), false)?;
                s.work_width(Some(200))?;
                Overflow
            }
            Overflow
                if settled
                    && s.stage()
                        .segments(&s.dock()?.id)
                        .any(|s| matches!(s.kind, SegmentKind::Overflow(_))) =>
            {
                let dock = s.dock()?;
                let slot = s
                    .stage()
                    .segments(&dock.id)
                    .last()
                    .ok_or(Error::Check("missing overflow dots"))?;
                let center = slot.rect.midpoint();
                let mut centered = false;
                s.stage().draw_commands(|cmd| {
                    if *cmd.owner == Owner::Overflow(Anchor::Dock) {
                        centered = matches!(cmd.paint, Paint::Canvas(c) if c.ops.len() == 3)
                            && cmd.rect.midpoint().distance(center) < 0.05;
                    }
                });
                if !centered || (dock.contour.rect().right() - slot.rect.right() - 4.).abs() > 0.05
                {
                    return Err(Error::Check("overflow dots or end cap inset"));
                }
                let p = self.save("Overflow", &s)?;
                // 相邻正文也会有墨迹，按圆心单独核实三点已经合成到交换链。
                for dx in [-6., 0., 6.] {
                    let pixel = pixel_at(&p, s.scale(), Point::new(center.x + dx, center.y));
                    if pixel[3] != 255 || pixel[..3].iter().all(|&v| v <= 65) {
                        return Err(Error::Check("overflow dot missing from GPU readback"));
                    }
                }
                self.record("Overflow", p);
                s.work_width(None)?;
                Lift(0)
            }
            Lift(i) if settled => {
                let name = ["music", "timer", "download"][usize::from(i)];
                let mut p = s.landing();
                if i == 1 {
                    p.y += 39.;
                }
                if i == 2 {
                    p.x -= s.viewport().work.width * 0.35;
                }
                s.press(s.center(name)?)?;
                s.move_pointer(p, true)?;
                Park(i)
            }
            Park(i) if settled && s.stage().capturing() => {
                let drag = s
                    .stage()
                    .frame()
                    .blobs
                    .iter()
                    .find(|b| b.z.0 == 2)
                    .ok_or(Error::Check("missing lifted Activity"))?;
                if i == 1 {
                    let frame = s.stage().frame();
                    if !frame.clusters.iter().any(|c| {
                        c.couplings().iter().any(|edge| {
                            edge.k > 0.
                                && [edge.a, edge.b].into_iter().all(|slot| {
                                    matches!(
                                        frame.blobs[c.blobs()[usize::from(slot)]].id,
                                        BlobId::Anchor(Anchor::Detached(_))
                                    )
                                })
                        })
                    }) {
                        return Err(Error::Check("missing liquid bridge between Detached Blobs"));
                    }
                    self.capture("Desktop-Bridge", &s)?;
                }
                s.release(drag.contour.center)?;
                match i {
                    0 => Lift(1),
                    1 => DesktopFused,
                    _ => Three,
                }
            }
            DesktopFused
                if settled && !s.stage().capturing() && s.stage().frame().blobs.len() == 2 =>
            {
                let group = s.detached().ok_or(Error::Check("missing fused group"))?;
                if s.stage().segments(&group.id).count() != 2 {
                    return Err(Error::Check("missing grouped members"));
                }
                self.capture("Desktop-Fused", &s)?;
                let p = group.contour.center;
                s.right_press(p)?;
                s.move_pointer(Point::new(p.x, p.y + 80.), true)?;
                GroupMove
            }
            GroupMove if settled && s.stage().capturing() => {
                let group = s.detached().ok_or(Error::Check("missing moving group"))?;
                if s.stage().segments(&group.id).count() != 2 {
                    return Err(Error::Check("right drag split group"));
                }
                self.capture("Group-Move", &s)?;
                s.right_release(group.contour.center)?;
                GroupParked
            }
            GroupParked if settled && !s.stage().capturing() => {
                let p = s.center("timer")?;
                s.press(p)?;
                s.move_pointer(Point::new(p.x, p.y - 200.), true)?;
                Split
            }
            Split if settled && s.stage().capturing() => {
                s.release(s.center("timer")?)?;
                Lift(2)
            }
            Three if settled && !s.stage().capturing() && s.owner().is_none() => {
                if s.stage().frame().clusters.len() != 4
                    || s.stage().arbiter().detached().count() != 3
                {
                    return Err(Error::Check("three Detached Blobs and Idle Dock required"));
                }
                self.capture("Three-Detached", &s)?;
                self.idle = Some((s.now, s.stats.frame, s.presents(), process_cpu()?));
                Idle
            }
            Idle => {
                let (start, frame, presents, cpu) = self.idle.expect("idle baseline");
                let elapsed = s.now - start;
                if elapsed < self.options.idle {
                    return Ok(false);
                }
                let df = s.stats.frame - frame;
                let dp = s.presents() - presents;
                println!(
                    "idle_ms={} frames_before={frame} frames_after={} delta={df} present_delta={dp} cpu_one_core={:.4}%",
                    elapsed.as_millis(),
                    s.stats.frame,
                    (process_cpu()? - cpu).as_secs_f64() / elapsed.as_secs_f64() * 100.
                );
                if df != 0 || dp != 0 {
                    return Err(Error::Check("submitted a settled cluster"));
                }
                Done
            }
            _ => return Ok(false),
        };
        self.step = next;
        self.timeout = s.now + Duration::from_secs(20);
        Ok(matches!(next, Done))
    }
    fn deadline(&self) -> Option<Duration> {
        Some(
            self.idle
                .map_or(self.timeout, |(start, ..)| start + self.options.idle),
        )
    }
}

impl Probe {
    pub fn export(self) -> Result<(), Error> {
        if !matches!(self.step, Step::Done) {
            return Err(Error::Check("desktop scenario interrupted"));
        }
        if let Some(directory) = self.options.directory {
            export_frames(directory, self.frames)?;
        }
        Ok(())
    }
}

fn pixel_at(p: &Pixels, scale: f32, point: Point) -> [u8; 4] {
    let x = (point.x * scale).floor() as i32 - p.left;
    let y = (point.y * scale).floor() as i32 - p.top;
    if x < 0 || y < 0 || x >= p.width as i32 || y >= p.height as i32 {
        return [0; 4];
    }
    let i = (y as usize * p.width as usize + x as usize) * 4;
    p.bgra[i..i + 4].try_into().expect("BGRA pixel")
}

fn check_departing_ink(s: &DemoFrame<'_>) -> Result<(), Error> {
    let dock = s.dock()?;
    if s.stage()
        .segments(&dock.id)
        .any(|slot| slot.surface_alpha > 0.)
    {
        return Err(Error::Check("passive hover during Segment migration"));
    }
    let mut collision = false;
    s.stage().draw_commands(|departing| {
        if departing.migrating && matches!(departing.blob, BlobId::Expanded(Anchor::Dock)) {
            let a = departing.rect;
            s.stage().draw_commands(|resident| {
                let b = resident.rect;
                collision |= resident.blob == &dock.id
                    && resident.owner != departing.owner
                    && a.x < b.right()
                    && a.right() > b.x
                    && a.y < b.bottom()
                    && a.bottom() > b.y;
            });
        }
    });
    if collision {
        Err(Error::Check("migrating ink crossed a resident Segment"))
    } else {
        Ok(())
    }
}

fn check_ink(s: &DemoFrame<'_>, p: &Pixels, kinds: &[&str]) -> Result<(), Error> {
    for &kind in kinds {
        let mut found = false;
        s.stage().draw_commands(|c| {
            let name = match c.paint {
                Paint::Image(..) | Paint::Template(..) => "image",
                Paint::Surface(_) => "surface",
                Paint::Text(_) | Paint::ScrollText(_) => "text",
                Paint::Symbol(_) => "symbol",
                Paint::Progress(_) | Paint::ProgressBar(_) => "progress",
                Paint::Slider(_) => "slider",
                Paint::PageIndicator { .. } => "page_indicator",
                Paint::Toggle(_) => "toggle",
                Paint::Segmented(..) => "segmented",
                Paint::Choice(_) => "choice",
                Paint::Ring(_) => "ring",
                Paint::Spinner(_) => "spinner",
                Paint::Button(_) => "button",
                Paint::Canvas(_) => "canvas",
                Paint::Series(s) => match s.kind {
                    island_core::view::SeriesKind::Waveform => "waveform",
                    island_core::view::SeriesKind::Equalizer => "equalizer",
                    island_core::view::SeriesKind::Sparkline => "sparkline",
                },
            };
            if found || name != kind || !c.interactive {
                return;
            }
            let Rect {
                x,
                y,
                width,
                height,
            } = c.rect;
            for dy in 0..height.ceil() as i32 {
                for dx in 0..width.ceil() as i32 {
                    let px = pixel_at(
                        p,
                        s.scale(),
                        Point::new(x + dx as f32 + 0.5, y + dy as f32 + 0.5),
                    );
                    let threshold = if kind == "button" || kind == "ring" {
                        Color::SURFACE_SUBTLE.a / 2
                    } else {
                        65
                    };
                    if px[3] == 255 && px[..3].iter().any(|&v| v > threshold) {
                        found = true;
                        return;
                    }
                }
            }
        });
        if !found {
            eprintln!("missing {kind} pixels");
            return Err(Error::Check("View missing from GPU readback"));
        }
    }
    Ok(())
}
