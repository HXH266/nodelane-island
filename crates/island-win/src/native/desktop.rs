use super::*;
use windows::core::BOOL;

#[derive(PartialEq)]
struct Screen {
    id: u32,
    display: Display,
    view: Viewport,
}

#[derive(PartialEq)]
pub(crate) struct Desktop {
    screens: Vec<Screen>,
    pub rect: RECT,
    pub input: RECT,
}

/// 一个簇的 DIP 到窗口客户区物理像素变换。输入按相同变换反查像素中心。
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Projection {
    pub scale: f32,
    pub x: i32,
    pub y: i32,
    pub clip: Option<RECT>,
}

impl Projection {
    pub fn local(scale: f32) -> Self {
        Self {
            scale,
            x: 0,
            y: 0,
            clip: None,
        }
    }

    pub fn input(d: Display) -> Self {
        Self {
            x: d.rect.left - d.work.left,
            y: d.rect.top - d.work.top,
            ..Self::local(d.scale)
        }
    }

    pub fn point(self, x: i32, y: i32) -> Point {
        Point::new(
            ((x - self.x) as f32 + 0.5) / self.scale,
            ((y - self.y) as f32 + 0.5) / self.scale,
        )
    }
}

impl Desktop {
    pub fn attached_monitors() -> Result<Vec<HMONITOR>> {
        unsafe extern "system" fn collect(
            monitor: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            // SAFETY: 枚举同步回调，独占借用只在本次调用内有效。
            unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(monitor) };
            true.into()
        }
        let mut monitors = Vec::<HMONITOR>::new();
        // SAFETY: 回调返回前向量一直存活，枚举结束后才读取。
        unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM((&raw mut monitors) as isize),
            )
            .ok()?;
        }
        let primary = primary_monitor();
        monitors.sort_unstable_by_key(|&m| (m != primary, m.0));
        Ok(monitors)
    }

    pub fn load(target: HMONITOR, display: Display, scale: IslandScale) -> Result<Self> {
        let monitors = Self::attached_monitors()?;
        if !monitors.contains(&target) {
            return Err(Error::from_hresult(E_FAIL));
        }
        let mut screens = Vec::with_capacity(monitors.len());
        for monitor in monitors {
            if monitor == target {
                screens.push((monitor_id(monitor)?, display));
            } else if let Ok(d) = Display::on(monitor)
                && let Ok(id) = monitor_id(monitor)
            {
                // 副屏模式暂不可读时按离线处理，不阻断主屏启动，保留 Placement 等待恢复。
                screens.push((id, d.for_island(scale)));
            }
        }
        Ok(Self::new(screens))
    }

    pub fn new(displays: Vec<(u32, Display)>) -> Self {
        let first = displays[0].1;
        let mut rect = first.rect;
        let mut work = first.work;
        // 不同 DPI 下，直接缩放虚拟桌面坐标会让相邻屏重叠。每屏独占一段逻辑横轴，
        // 两端留出拖动抓取偏移；横轴原点取 96 和 100 的公倍数，缩放后仍落在整像素。
        let width = displays
            .iter()
            .map(|(_, d)| d.viewport().monitor.width)
            .fold(0., f32::max);
        let stride = (width * 2. / 2400.).ceil() * 2400.;
        let screens = displays
            .into_iter()
            .enumerate()
            .map(|(i, (id, display))| {
                for (bounds, r) in [(&mut rect, display.rect), (&mut work, display.work)] {
                    bounds.left = bounds.left.min(r.left);
                    bounds.top = bounds.top.min(r.top);
                    bounds.right = bounds.right.max(r.right);
                    bounds.bottom = bounds.bottom.max(r.bottom);
                }
                let mut view = display.viewport();
                view.monitor.x = stride * i as f32;
                view.work.x += view.monitor.x;
                Screen { id, display, view }
            })
            .collect();
        // HWND 只往可停靠边缘延伸；真正可点击的部分仍由工作区和胶囊轮廓裁切。
        work.top = rect.top;
        work.bottom = rect.bottom;
        Self {
            screens,
            rect,
            input: work,
        }
    }

    pub fn matches_top_bar(&self, bar: RECT) -> bool {
        self.screens.iter().any(|s| s.display.matches_top_bar(bar))
    }

    pub fn top_bars(&self, bars: impl IntoIterator<Item = RECT> + Clone) -> Vec<Rect> {
        self.screens
            .iter()
            .filter(|s| {
                bars.clone()
                    .into_iter()
                    .any(|r| s.display.matches_top_bar(r))
            })
            .map(|s| s.view.monitor)
            .collect()
    }

    pub fn monitors(&self) -> impl Iterator<Item = (u32, Viewport)> + '_ {
        self.screens.iter().map(|s| (s.id, s.view))
    }

    pub fn contains(&self, display: Display) -> bool {
        self.screens.iter().any(|s| s.display == display)
    }

    pub fn same_coordinates(&self, other: &Self) -> bool {
        let geometry = |s: &Screen| (s.id, s.display.rect, s.display.scale);
        self.screens
            .iter()
            .map(geometry)
            .eq(other.screens.iter().map(geometry))
    }

    pub fn dock(&self, d: Display) -> Viewport {
        self.screens
            .iter()
            .find(|s| s.display.rect == d.rect)
            .expect("枚举结果包含 Dock 目标屏")
            .view
    }

    pub fn taskbar(&self, bar: &crate::taskbar::Gaps) -> Option<island_core::geometry::Taskbar> {
        let r = bar.bounds;
        // 只接受与当前工作区吻合的底部任务栏。自动隐藏、竖排和过期的屏幕快照不占位。
        let s = self
            .screens
            .iter()
            .find(|s| r.top < r.bottom && r == s.display.taskbar_bounds())?;
        let v = s.view;
        let x = |px| v.monitor.x + (px - r.left) as f32 / s.display.scale;
        Some(island_core::geometry::Taskbar {
            bounds: Rect::new(
                v.monitor.x,
                v.work.bottom(),
                v.monitor.width,
                v.monitor.bottom() - v.work.bottom(),
            ),
            left: x(bar.left.start)..x(bar.left.end),
            right: x(bar.right.start)..x(bar.right.end),
        })
    }

    pub fn point(&self, p: POINT) -> Point {
        let s = self
            .screens
            .iter()
            .find(|s| {
                let r = s.display.rect;
                (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y)
            })
            .unwrap_or(&self.screens[0]);
        let mut point = s.display.point(p);
        point.x += s.view.monitor.x;
        point
    }

    pub fn project(&self, x: f32, input: bool) -> Projection {
        if !input && let [s] = self.screens.as_slice() {
            return Projection::local(s.display.scale);
        }
        // 拖动时中心可能已经越过屏幕边缘，仍按最近的逻辑工作区绘制。
        let s = self
            .screens
            .iter()
            .min_by(|a, b| {
                let distance = |v: Rect| (v.x - x).max(x - v.right()).max(0.);
                distance(a.view.monitor).total_cmp(&distance(b.view.monitor))
            })
            .expect("桌面至少有一个显示器");
        let d = s.display;
        let (origin, clip) = if input {
            (self.input, d.work)
        } else {
            (self.rect, d.rect)
        };
        Projection {
            scale: d.scale,
            x: d.rect.left - origin.left - (s.view.monitor.x * d.scale).round() as i32,
            y: d.rect.top - origin.top,
            clip: Some(RECT {
                left: clip.left - origin.left,
                top: clip.top - origin.top,
                right: clip.right - origin.left,
                bottom: clip.bottom - origin.top,
            }),
        }
    }
}

fn monitor_id(monitor: HMONITOR) -> Result<u32> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: 两个结构体均按 Win32 要求填入大小；设备名在第二次调用结束前有效。
    let interface = unsafe {
        GetMonitorInfoW(monitor, &mut info.monitorInfo).ok()?;
        EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
    };
    // HMONITOR 在重启后会变化。持久化接口路径的固定 FNV-1a 摘要，虚拟屏无路径时退回设备名。
    let name: &[u16] = if interface.as_bool() && device.DeviceID[0] != 0 {
        &device.DeviceID
    } else {
        &info.szDevice
    };
    Ok(name
        .iter()
        .take_while(|&&c| c != 0)
        .flat_map(|c| c.to_le_bytes())
        .fold(2166136261, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16777619)
        }))
}
