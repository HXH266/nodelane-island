use island_core::{stage::ThemeEnvironment, view::Color};
use windows::{
    Win32::{
        Graphics::{
            Dwm::DwmGetColorizationColor,
            Gdi::{COLOR_HIGHLIGHT, GetSysColor},
        },
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
        },
    },
    core::{BOOL, PCWSTR, Result, w},
};

pub(crate) fn high_contrast() -> Result<bool> {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as _,
        ..Default::default()
    };
    // SAFETY: 结构大小与输出缓冲区一致，不保留系统配色方案指针。
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            Default::default(),
        )?;
    }
    Ok(hc.dwFlags.contains(HCF_HIGHCONTRASTON))
}

fn dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: 键和值名均为以 NUL 结尾的静态字符串，只读取一个 DWORD。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (status.is_ok() && size == 4).then_some(value)
}

pub(crate) fn personalize(name: PCWSTR) -> Option<u32> {
    dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        name,
    )
}

fn accent(high_contrast: bool) -> Option<Color> {
    if high_contrast {
        // SAFETY: 只查询系统高亮色。COLORREF 的低字节为红色。
        let [r, g, b, _] = unsafe { GetSysColor(COLOR_HIGHLIGHT) }.to_le_bytes();
        return Some(Color::rgba(u32::from_be_bytes([r, g, b, 255])));
    }
    let mut argb = 0;
    let mut opaque = BOOL::default();
    // SAFETY: DWM 写入两个栈上输出值。只取 AARRGGBB 的 RGB，忽略窗口混合透明度。
    unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.ok()?;
    Some(Color::rgb(argb))
}

pub(crate) fn snapshot() -> ThemeEnvironment {
    let high_contrast = high_contrast().unwrap_or(false);
    ThemeEnvironment {
        // Windows 允许应用与任务栏分别选色；岛入槽后直接在任务栏上绘制。
        system_light: personalize(w!("SystemUsesLightTheme")) == Some(1),
        high_contrast,
        reduce_transparency: personalize(w!("EnableTransparency")) == Some(0),
        system_accent: accent(high_contrast),
        text_scale_percent: dword(
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
        )
        .unwrap_or(100),
    }
}
