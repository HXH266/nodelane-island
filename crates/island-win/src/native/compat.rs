use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::Dwm::DwmFlush,
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::INFINITE,
        },
    },
    core::{s, w},
};

type WaitForClock = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;

// 两个进程都静态导入 DCompositionCreateDevice，只有 Win11 才导出合成器时钟。
// 直接链接时钟会让 Win10 在进入 main 前就加载失败。
static CLOCK: LazyLock<Option<WaitForClock>> = LazyLock::new(|| {
    // SAFETY: dcomp.dll 随进程常驻；按 dcomp.h 的原型调用该具名导出。
    unsafe {
        let dll = GetModuleHandleW(w!("dcomp.dll")).ok()?;
        let wait = GetProcAddress(dll, s!("DCompositionWaitForCompositorClock"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            WaitForClock,
        >(wait))
    }
});

pub(crate) fn wait_for_frame(hz: u32) -> u32 {
    if let Some(wait) = *CLOCK {
        // SAFETY: 没有附加事件，沿用合成器原生的等待参数和返回状态。
        return unsafe { wait(0, std::ptr::null(), INFINITE) };
    }
    wait_for_flush(hz);
    0
}

pub(crate) fn wait_for_flush(hz: u32) {
    let start = Instant::now();
    // SAFETY: 在提交交换链的 UI 线程等待本进程的 DWM 更新。
    let flushed = unsafe { DwmFlush() };
    // 切换桌面或拔屏时 DWM 可能连续立即返回。只在活动帧补足节拍，避免忙转。
    let elapsed = start.elapsed();
    if flushed.is_err() || elapsed < Duration::from_millis(1) {
        // DEVMODE 的 0、1 表示驱动未报告刷新率。
        let hz = if hz <= 1 { 60 } else { hz };
        std::thread::sleep(Duration::from_secs_f64(1. / f64::from(hz)).saturating_sub(elapsed));
    }
}

pub struct SystemFonts {
    pub ui: &'static str,
    pub symbol: &'static str,
    pub mono: &'static str,
}

// 两套系统字体与合成器时钟的分界同为 Build 22000，桌面、预览和偏好共用一次探测。
// DirectWrite 按家族名选字体，系统字体集合里只有 Segoe UI Variable 的三个光学尺寸
// Display、Text、Small，排版族名 Segoe UI Variable 选不到。GPUI 选不到家族时会静默退到
// 内置回退栈，可能命中只含拉丁字形的用户字体，中文因此排成方块。
pub static FONTS: LazyLock<SystemFonts> = LazyLock::new(|| {
    if CLOCK.is_some() {
        SystemFonts {
            ui: "Segoe UI Variable Text",
            symbol: "Segoe Fluent Icons",
            mono: "Cascadia Mono",
        }
    } else {
        SystemFonts {
            ui: "Segoe UI",
            symbol: "Segoe MDL2 Assets",
            mono: "Consolas",
        }
    }
});

#[cfg(test)]
mod tests {
    use super::FONTS;
    use windows::{
        Win32::Graphics::DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory5,
        },
        core::HSTRING,
    };

    // 桌面、预览和偏好都按家族名在系统字体集合里选字体；选不到时 GPUI 不报错，
    // 直接退到内置回退栈。
    #[test]
    fn system_font_families_exist_in_the_system_font_collection() -> windows::core::Result<()> {
        // SAFETY: 共享工厂只在本测试线程使用，集合与字体集接口无 COM 线程依赖。
        unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut collection = None;
            factory.GetSystemFontCollection(false, &mut collection, false)?;
            let set = collection
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?
                .GetFontSet()?;
            for family in [FONTS.ui, FONTS.symbol, FONTS.mono] {
                let matched = set.GetMatchingFonts(
                    &HSTRING::from(family),
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )?;
                assert!(
                    matched.GetFontCount() > 0,
                    "系统字体集合里没有 {family} 家族"
                );
            }
        }
        Ok(())
    }
}
