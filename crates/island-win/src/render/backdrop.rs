//! 桌面取样只在宿主合成簇时进行。DXGI 的整屏表面不绑定给主题，也不映射到 CPU。
use super::{Renderer, created};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{E_POINTER, RECT},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, Result},
};

#[derive(Default)]
pub(super) struct Backdrop {
    window: Option<RECT>,
    now: Duration,
    retry: bool,
    slots: Vec<Option<Slot>>,
}

struct Slot {
    output: Rc<RefCell<Output>>,
    tile: Option<Tile>,
    used: Duration,
}

impl Renderer {
    pub(crate) fn begin_backdrop(&mut self, window: Option<RECT>, now: Duration) {
        self.backdrop.window = window;
        self.backdrop.now = now;
        self.backdrop.retry = false;
        if window.is_none() && !self.backdrop.slots.is_empty() {
            // 桌面内容也可能出现在历史帧中。隐藏、切换会话或自排除失败后不可复用。
            for s in &mut self.pool {
                s.reset_theme();
            }
            self.backdrop.slots.clear();
        }
    }

    pub(crate) fn finish_backdrop(&mut self) -> bool {
        // 表面池可能交换或移除槽位。未参与本次绘制的簇不再占用桌面复制会话。
        for slot in &mut self.backdrop.slots {
            if slot.as_ref().is_some_and(|s| s.used != self.backdrop.now) {
                *slot = None;
            }
        }
        self.backdrop.retry
    }

    pub(super) fn has_backdrop(&self) -> bool {
        #[cfg(any(test, debug_assertions, feature = "dev-tools"))]
        if self.capture {
            return false;
        }
        self.backdrop.window.is_some()
            && self.has_theme_shader()
            && self.pipeline.theme.as_ref().is_some_and(|t| t.backdrop)
    }

    pub(super) fn desktop_view(&mut self, i: usize) -> Option<ID3D11ShaderResourceView> {
        let s = &self.pool[i];
        if !self.has_backdrop() || s.members.is_empty() {
            return None;
        }
        let b = &mut self.backdrop;
        let (monitor, origin) = placement(b.window?, s.projection.clip, s.offset?)?;
        let (x, y, src) = crop(monitor, origin, s.size)?;
        if b.slots.len() <= i {
            b.slots.resize_with(i + 1, || None);
        }
        let slot = &mut b.slots[i];
        if slot
            .as_ref()
            .is_none_or(|s| s.output.borrow().monitor != monitor)
        {
            *slot = Some(Slot {
                output: Output::get(&self.pipeline.device, monitor),
                tile: None,
                used: b.now,
            });
        }
        let slot = slot.as_mut()?;
        slot.used = b.now;
        let mut output = slot.output.borrow_mut();
        output.acquire(b.now);
        b.retry |= output.retry;
        let Some(stamp) = output.updated else {
            slot.tile = None;
            return None;
        };
        // 超时只允许复用同一桌面帧的同一区域，移动、换屏或重建后不能显示旧位置的像素。
        if let Some(tile) = &slot.tile
            && tile.size == s.size
            && tile.origin == origin
            && tile.stamp == stamp
        {
            return Some(tile.view.clone());
        }
        let frame = output.frame.as_ref()?;
        if slot.tile.as_ref().is_none_or(|t| t.size != s.size) {
            slot.tile = Some(Tile::new(&self.pipeline.device, s.size).ok()?);
        }
        let tile = slot.tile.as_mut()?;
        let context = &self.pipeline.context;
        // SAFETY: 同一设备的单采样 BGRA 纹理。交集在两侧都未越界，源帧在提交复制期间仍由本线程持有。
        unsafe {
            if src.right - src.left != s.size.0 || src.bottom - src.top != s.size.1 {
                context.ClearRenderTargetView(&tile.target, &[0.; 4]);
            }
            context.CopySubresourceRegion(&tile.texture, 0, x, y, 0, frame, 0, Some(&src));
        }
        tile.origin = origin;
        tile.stamp = stamp;
        Some(tile.view.clone())
    }
}

// offset 已含各屏的投影平移。单屏和临时岛的绘制窗恰好覆盖目标屏，多屏则取 DComp 裁切。
fn placement(window: RECT, clip: Option<RECT>, offset: (f32, f32)) -> Option<(RECT, (i32, i32))> {
    let monitor = match clip {
        Some(c) => RECT {
            left: window.left.checked_add(c.left)?,
            top: window.top.checked_add(c.top)?,
            right: window.left.checked_add(c.right)?,
            bottom: window.top.checked_add(c.bottom)?,
        },
        None => window,
    };
    let x = window.left.checked_add(offset.0.round() as i32)?;
    let y = window.top.checked_add(offset.1.round() as i32)?;
    Some((monitor, (x, y)))
}

// 交换链含出血区和分桶余量；贴边时只复制本屏的交集，其余像素清为透明。
fn crop(m: RECT, (x, y): (i32, i32), size: (u32, u32)) -> Option<(u32, u32, D3D11_BOX)> {
    let left = x.max(m.left);
    let top = y.max(m.top);
    let right = x.checked_add_unsigned(size.0)?.min(m.right);
    let bottom = y.checked_add_unsigned(size.1)?.min(m.bottom);
    (left < right && top < bottom).then(|| {
        (
            x.abs_diff(left),
            y.abs_diff(top),
            D3D11_BOX {
                left: left.abs_diff(m.left),
                top: top.abs_diff(m.top),
                right: right.abs_diff(m.left),
                bottom: bottom.abs_diff(m.top),
                front: 0,
                back: 1,
            },
        )
    })
}

struct Tile {
    size: (u32, u32),
    origin: (i32, i32),
    stamp: Duration,
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    target: ID3D11RenderTargetView,
}

impl Tile {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
            ..Default::default()
        };
        // SAFETY: 当前绘制设备独占纹理和两个默认视图，首次取样前会覆盖全部像素。
        unsafe {
            let texture = created(|out| device.CreateTexture2D(&desc, None, Some(out)))?;
            Ok(Self {
                size,
                origin: (0, 0),
                stamp: Duration::ZERO,
                view: created(|out| device.CreateShaderResourceView(&texture, None, Some(out)))?,
                target: created(|out| device.CreateRenderTargetView(&texture, None, Some(out)))?,
                texture,
            })
        }
    }
}

struct Output {
    device: ID3D11Device,
    monitor: RECT,
    duplication: Option<IDXGIOutputDuplication>,
    frame: Option<ID3D11Texture2D>,
    sampled: Option<Duration>,
    updated: Option<Duration>,
    retry: bool,
}

impl Output {
    fn get(device: &ID3D11Device, monitor: RECT) -> Rc<RefCell<Self>> {
        // 每进程每屏只能有一个复制会话。主窗与临时岛在同一 UI 线程串行提交，
        // 仅同设备共享；弱引用不延长最后一个簇退出后的设备和桌面帧寿命。
        thread_local! {
            static OUTPUTS: RefCell<Vec<Weak<RefCell<Output>>>> = const { RefCell::new(Vec::new()) };
        }
        OUTPUTS.with_borrow_mut(|outputs| {
            outputs.retain(|w| w.strong_count() != 0);
            if let Some(output) = outputs.iter().filter_map(Weak::upgrade).find(|o| {
                let o = o.borrow();
                o.monitor == monitor && o.device == *device
            }) {
                return output;
            }
            let duplication = duplicate(device, monitor);
            #[cfg(test)]
            if let Err(error) = &duplication {
                eprintln!("DXGI 桌面复制创建失败，目标屏幕 {monitor:?}，{error:?}");
            }
            let output = Rc::new(RefCell::new(Self {
                device: device.clone(),
                monitor,
                duplication: duplication.ok(),
                frame: None,
                sampled: None,
                updated: None,
                retry: false,
            }));
            outputs.push(Rc::downgrade(&output));
            output
        })
    }

    fn release(&mut self) -> Result<()> {
        if self.frame.take().is_some()
            && let Some(dup) = &self.duplication
        {
            // SAFETY: 仅成功取得且仍持有的帧进入此分支，释放后不再访问原纹理。
            unsafe { dup.ReleaseFrame()? };
        }
        Ok(())
    }

    fn acquire(&mut self, now: Duration) {
        if self.sampled == Some(now) || self.duplication.is_none() {
            return;
        }
        let first = self.sampled.replace(now).is_none();
        self.retry = false;
        // 按 DXGI 的建议，到取下一帧前才归还上一帧，静止时系统无需逐次复制桌面更新。
        match self.release().and_then(|()| self.next_frame()) {
            Ok(texture) => {
                self.frame = Some(texture);
                self.updated = Some(now);
            }
            // 新建会话可能要等一次合成才有首帧。只借一次已有的合成器节拍，不启动轮询。
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => self.retry = first,
            Err(e) => {
                self.duplication = None;
                // 全屏接管也会使复制会话失效。只为曾成功的会话尝试一次重建，失败后等系统通知。
                if self.updated.take().is_some() && e.code() == DXGI_ERROR_ACCESS_LOST {
                    self.duplication = duplicate(&self.device, self.monitor).ok();
                    self.retry = self.duplication.is_some();
                }
            }
        }
    }

    fn next_frame(&self) -> Result<ID3D11Texture2D> {
        let dup = self.duplication.as_ref().expect("已创建桌面复制会话");
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: 输出参数在调用期间有效，超时为零；取得帧后即使接口转换失败也配对释放。
        unsafe {
            dup.AcquireNextFrame(0, &mut info, &mut resource)?;
            // DXGI 也会报告仅指针变化的帧；首张桌面图像到达前不能把它当作有效背景。
            if info.LastPresentTime == 0 && self.updated.is_none() {
                dup.ReleaseFrame()?;
                return Err(DXGI_ERROR_WAIT_TIMEOUT.into());
            }
            let result = resource
                .ok_or_else(|| Error::from(E_POINTER))
                .and_then(|r| r.cast());
            if result.is_err() {
                let _ = dup.ReleaseFrame();
            }
            result
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn duplicate(device: &ID3D11Device, monitor: RECT) -> Result<IDXGIOutputDuplication> {
    // SAFETY: 仅枚举绘制设备所属适配器；复制会话与后续区域复制使用同一个单线程设备。
    unsafe {
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let mut index = 0;
        loop {
            let output = adapter.EnumOutputs(index)?;
            index += 1;
            let desc = output.GetDesc()?;
            if desc.AttachedToDesktop.as_bool() && desc.DesktopCoordinates == monitor {
                let dup = output.cast::<IDXGIOutput1>()?.DuplicateOutput(device)?;
                let mode = dup.GetDesc();
                // DXGI 在旋转屏上返回未旋转纹理，不能直接按窗口位置裁切。
                if mode.Rotation != DXGI_MODE_ROTATION_IDENTITY
                    || mode.ModeDesc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                    || mode.ModeDesc.Width != monitor.left.abs_diff(monitor.right)
                    || mode.ModeDesc.Height != monitor.top.abs_diff(monitor.bottom)
                {
                    return Err(DXGI_ERROR_UNSUPPORTED.into());
                }
                return Ok(dup);
            }
        }
    }
}

#[cfg(test)]
impl Renderer {
    pub(super) fn waiting_for_desktop_frame(&self, i: usize) -> bool {
        let output = self.backdrop.slots[i].as_ref().unwrap().output.borrow();
        output.duplication.is_some() && output.updated.is_none()
    }

    // 只替代首帧的来源。沿用实际设备、簇位置和裁切路径，不创建桌面复制会话。
    pub(super) fn synthetic_desktop(
        &mut self,
        i: usize,
        size: (u32, u32),
        now: Duration,
    ) -> Result<()> {
        let monitor = RECT {
            right: size.0 as i32,
            bottom: size.1 as i32,
            ..Default::default()
        };
        self.begin_backdrop(Some(monitor), now);
        let device = &self.pipeline.device;
        let frame = Tile::new(device, size)?;
        // SAFETY: 仅向同设备新建的测试纹理填色。没有读取桌面像素。
        unsafe {
            self.pipeline
                .context
                .ClearRenderTargetView(&frame.target, &[1.; 4])
        };
        self.backdrop.slots.resize_with(i + 1, || None);
        self.backdrop.slots[i] = Some(Slot {
            output: Rc::new(RefCell::new(Output {
                device: device.clone(),
                monitor,
                duplication: None,
                frame: Some(frame.texture.clone()),
                sampled: Some(now),
                updated: Some(now),
                retry: false,
            })),
            tile: None,
            used: now,
        });
        assert!(self.desktop_view(i).is_some());
        let slot = self.backdrop.slots[i].as_ref().unwrap();
        // 先确认源仍是合成纹理，再检查贴顶簇屏幕外透明、屏幕内纯白。
        assert_eq!(slot.output.borrow().frame.as_ref(), Some(&frame.texture));
        let tile = slot.tile.as_ref().unwrap();
        assert!(tile.origin.1 < 0);
        let pixels = self.pipeline.readback(&tile.texture)?;
        let edge = tile.origin.1.unsigned_abs() as usize * pixels.width as usize * 4;
        assert!(edge < pixels.bgra.len());
        assert!(pixels.bgra[..edge].iter().all(|&v| v == 0));
        assert!(pixels.bgra[edge..].iter().all(|&v| v == 255));
        Ok(())
    }

    pub(super) fn assert_desktop_lifetime(&mut self, i: usize) {
        let view = self
            .desktop_view(i)
            .expect("未取得桌面纹理，请检查 DXGI 桌面复制权限及主屏实际连接的显卡");
        assert_eq!(self.desktop_view(i).as_ref(), Some(&view));
        drop(view);
        let slot = self.backdrop.slots[i].as_ref().unwrap();
        assert_eq!(slot.tile.as_ref().unwrap().size, self.pool[i].size);
        let output = Rc::downgrade(&slot.output);
        self.begin_backdrop(None, self.backdrop.now);
        assert!(self.desktop_view(i).is_none());
        // 仅返回 None 不足以证明隐藏后最后一个簇已释放复制会话。
        assert!(output.upgrade().is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_tile_clips_to_its_monitor_even_with_negative_origins() {
        let desktop = RECT {
            left: -1920,
            top: -200,
            right: 2560,
            bottom: 1440,
        };
        let clip = RECT {
            left: 1920,
            top: 200,
            right: 4480,
            bottom: 1640,
        };
        let (m, xy) = placement(desktop, Some(clip), (1904., 192.)).unwrap();
        assert_eq!(xy, (-16, -8));
        let (x, y, src) = crop(m, xy, (256, 128)).unwrap();
        assert_eq!(
            (x, y, src.left, src.top, src.right, src.bottom),
            (16, 8, 0, 0, 240, 120)
        );
        assert!(crop(m, (-256, 0), (256, 128)).is_none());
        let (x, y, src) = crop(m, (2500, 1400), (256, 128)).unwrap();
        assert_eq!((x, y, src.right, src.bottom), (0, 0, 2560, 1440));
        assert!(crop(m, (i32::MAX, 0), (1, 1)).is_none());
        assert_eq!(
            placement(desktop, None, (50., 10.)),
            Some((desktop, (-1870, -190)))
        );
    }
}
