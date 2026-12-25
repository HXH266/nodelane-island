mod cpu;
use crate::{
    Error,
    native::{Display, Window, init_desktop, wait_for_frame},
    region::InputRegion,
    render::{Measurements, Renderer, TextLayouts},
};
use island_core::{
    Stage,
    activity::*,
    geometry::Point,
    scene::{Anchor, BlobId},
    stage::Input,
    view::{TextStyle, View},
};
use std::time::{Duration, Instant};
use windows::{
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
    core::w,
};

const COUNT: usize = 16;
fn report(name: &str, samples: &[Duration]) -> Result<f64, Error> {
    if samples.is_empty() {
        return Err(Error::Check("empty cluster measurement"));
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let us = |p: usize| sorted[(sorted.len() * p).div_ceil(100) - 1].as_secs_f64() * 1e6;
    let (p50, p99) = (us(50), us(99));
    println!("{name}: n={} p50_us={p50:.3} p99_us={p99:.3}", sorted.len());
    Ok(p99)
}
fn dispatch() -> Result<(), Error> {
    let mut msg = MSG::default();
    // SAFETY: Process only this diagnostic thread's queue.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                return Err(Error::Check("cluster spike interrupted"));
            }
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

pub fn cluster_spike() -> Result<(), Error> {
    let _desktop = init_desktop()?;
    let d = Display::primary()?;
    let render = Window::new(
        w!("Island cluster spike"),
        WS_EX_LAYERED | WS_EX_TRANSPARENT,
        d.rect,
    )?;
    let input = Window::new(w!("Island cluster input"), WINDOW_EX_STYLE(0), d.work)?;
    let layouts = TextLayouts::new()?;
    let mut stage = Stage::new(d.viewport(), false, layouts.clone());
    let mut gpu = Renderer::new(render.0, d.scale, layouts, false)?;
    // 预热和正式采样共用统计表，避免计时器自身在平移帧扩容。
    gpu.measurements = Some(Measurements {
        offsets: Vec::with_capacity(4096),
        ..Default::default()
    });
    let mut region = InputRegion::default();
    let mut now = Duration::ZERO;
    let dt = Duration::from_secs_f64(1. / f64::from(d.hz));
    render.visible(true);
    let ids = std::array::from_fn::<_, COUNT, _>(|i| ActivityId::new("spike", &i.to_string()));
    for (i, id) in ids.iter().enumerate() {
        let fx = (i % 4) as f32 * 0.22 + 0.13;
        let fy = (i / 4) as f32 * 0.15 + 0.20;
        stage.handle(
            Input::Restore(DetachedGroup {
                members: vec![id.clone()],
                placement: Placement::clamped(fx, fy),
            }),
            now,
        );
        stage.handle(
            Input::Command(HostCommand::Upsert(Box::new(ActivitySnapshot {
                id: id.clone(),
                channel: "default".into(),
                priority: 1,
                active: false,
                prevent_auto_hide: false,
                accent: None,
                views: ActivityViews {
                    compact_leading: Some(View::text(
                        &format!("Activity {:02}", i + 1),
                        TextStyle::Label,
                    )),
                    compact_trailing: Some(View::ring((i + 1) as f32 / COUNT as f32, None)),
                    ..Default::default()
                },
            }))),
            now,
        );
    }
    for _ in 0..2000 {
        now += dt;
        if stage.advance(dt.as_secs_f32(), now) {
            gpu.draw(&stage, None)?;
            region.update(&input, d, stage.frame())?;
        }
        if stage.is_settled() && stage.next_deadline().is_none() {
            break;
        }
    }
    let centers = |stage: &Stage<TextLayouts>| -> Result<[Point; COUNT], Error> {
        let mut out = [Point::default(); COUNT];
        for (i, id) in ids.iter().enumerate() {
            out[i] = stage
                .frame()
                .blobs
                .iter()
                .find(|b| {
                    b.owner == Some(island_core::arbiter::Owner::Activity(id.clone()))
                        && matches!(b.id, BlobId::Anchor(Anchor::Detached(_)))
                })
                .ok_or(Error::Check("16 Detached Blobs required"))?
                .contour
                .center;
        }
        Ok(out)
    };
    let mut last = centers(&stage)?;
    input.visible(true);
    println!(
        "adapter={} monitor={}x{} dpi={:.0} hz={} detached={COUNT}",
        gpu.adapter()?,
        d.extent().0,
        d.extent().1,
        d.scale * 96.,
        d.hz
    );
    let mut samples = Vec::with_capacity(2048);
    let mut stages = Vec::with_capacity(2048);
    let mut renders = Vec::with_capacity(2048);
    let mut regions = Vec::with_capacity(2048);
    let mut occluded = false;
    let mut frames = 0;
    let detached_presents = |gpu: &Renderer| {
        gpu.cluster_presents()
            .filter(|(members, _)| matches!(members, [BlobId::Anchor(Anchor::Detached(_))]))
            .map(|(_, n)| n)
            .sum::<u64>()
    };
    let first_present = gpu.presents;
    let first_detached_present = detached_presents(&gpu);
    let trace = cpu::CpuTrace::start()?;
    let mut intervals = Vec::with_capacity(2048);
    for burst in 0..12 {
        let mut viewport = d.viewport();
        if burst % 2 == 0 {
            let shift = viewport.work.height * 0.12;
            viewport.work.y += shift;
            viewport.work.height -= shift;
        }
        for tick in 0..1000 {
            let status = wait_for_frame(d.hz);
            if status == STATUS_GRAPHICS_PRESENT_OCCLUDED.0 as u32 {
                occluded = true;
                std::thread::sleep(dt);
            } else if status != 0
                && !matches!(
                    NTSTATUS(status as i32),
                    STATUS_GRAPHICS_PRESENT_UNOCCLUDED | STATUS_GRAPHICS_PRESENT_MODE_CHANGED
                )
            {
                return Err(Error::Check("compositor clock failed during spike"));
            }
            let begin = cpu::counter()?;
            let start = Instant::now();
            dispatch()?;
            if tick == 0 {
                stage.handle(Input::Viewport(viewport), now);
            }
            now += dt;
            let changed = stage.advance(dt.as_secs_f32(), now);
            let stage_time = start.elapsed();
            if changed {
                gpu.draw(&stage, None)?;
            }
            let rendered = start.elapsed();
            if changed {
                region.update(&input, d, stage.frame())?;
                frames += 1;
            }
            let wall = start.elapsed();
            let end = cpu::counter()?;
            let current = centers(&stage)?;
            if current.iter().zip(last).all(|(a, b)| *a != b) {
                intervals.push((begin, end));
                stages.push(stage_time);
                renders.push(rendered - stage_time);
                regions.push(wall - rendered);
                samples.push(wall);
            }
            last = current;
            if stage.is_settled() {
                break;
            }
        }
    }
    if !stage.is_settled() || samples.len() < 100 {
        return Err(Error::Check(
            "insufficient simultaneous motion or unsettled spike",
        ));
    }
    let bound = report("16_moving_ui_wall", &samples)?;
    let cpu_p99 = if let Some(trace) = trace {
        report("16_moving_ui_scheduled_cpu", &trace.samples(&intervals)?)?
    } else {
        println!("CSwitch unavailable without profiling privileges; using wall-clock upper bound");
        bound
    };
    report("dispatch_and_stage", &stages)?;
    report("render", &renders)?;
    report("input_region", &regions)?;
    let detached_presents = detached_presents(&gpu) - first_detached_present;
    println!(
        "motion_frames={frames} presents={} detached_presents={detached_presents} occluded={occluded}",
        gpu.presents - first_present
    );
    let m = gpu
        .measurements
        .as_ref()
        .expect("spike enables measurements");
    report("create_chain_and_visual", &m.creates)?;
    report("resize_buffers", &m.resizes)?;
    report("set_offsets_and_commit", &m.offsets)?;
    let before = gpu.presents;
    let idle = Instant::now();
    let mut idle_frames = 0;
    while idle.elapsed() < Duration::from_secs(1) {
        let ms = Duration::from_secs(1)
            .saturating_sub(idle.elapsed())
            .as_millis() as u32
            + 1;
        // SAFETY: Idle waits for queued input with a single diagnostic end deadline.
        unsafe {
            MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        dispatch()?;
        if stage.advance(0., now + idle.elapsed()) {
            gpu.draw(&stage, None)?;
            idle_frames += 1;
        }
    }
    println!(
        "idle_ms={} idle_frame_delta={idle_frames} idle_present_delta={} ui_cpu_p99_upper_bound_ms={:.3}",
        idle.elapsed().as_millis(),
        gpu.presents - before,
        bound / 1000.
    );
    if idle_frames != 0 || gpu.presents != before || cpu_p99 >= 2000. {
        return Err(Error::Check("cluster spike exceeded Phase 1 budget"));
    }
    Ok(())
}
