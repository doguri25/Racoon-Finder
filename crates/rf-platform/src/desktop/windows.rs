#![allow(
    unsafe_code,
    reason = "the calls that read the system's settings, and the one that colors a title bar"
)]

//! The system's settings that the theme follows: high contrast (설정 ▸ 접근성 ▸ 대비 테마; 고대비 of
//! older Windows), the effects of animation (설정 ▸ 접근성 ▸ 시각 효과), the battery saver and the
//! accent color (설정 ▸ 개인 설정 ▸ 색). And the colors of a window's title bar.

use std::ffi::c_void;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::{BOOL, w};

use super::signals::{colorref, rgb_of};
use crate::shell::{Owner, owner_window};

/// `SYSTEM_POWER_STATUS::SystemStatusFlag` while the battery saver is on.
const BATTERY_SAVER: u8 = 1;

/// Whether a contrast theme is on; `false` when the setting cannot be read.
pub fn high_contrast() -> bool {
    let mut setting = HIGHCONTRASTW {
        cbSize: u32::try_from(size_of::<HIGHCONTRASTW>()).unwrap_or(u32::MAX),
        ..HIGHCONTRASTW::default()
    };
    // SAFETY: `SPI_GETHIGHCONTRAST` writes one `HIGHCONTRASTW` to `pvparam`, whose size
    // `uiparam` and `cbSize` give; `setting` is one, alive and writable for the whole call, and
    // nothing else refers to it. The scheme name it may leave `lpszDefaultScheme` pointing at is
    // the system's and is never read.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            setting.cbSize,
            Some((&raw mut setting).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && setting.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// Whether the animations inside of windows are turned off; `false` when the setting cannot be
/// read.
pub fn reduced_motion() -> bool {
    let mut animates = BOOL::from(true);
    // SAFETY: `SPI_GETCLIENTAREAANIMATION` writes one `BOOL` to `pvparam` and reads no size;
    // `animates` is one, alive and writable for the whole call, and nothing else refers to it.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut animates).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !animates.as_bool()
}

/// Whether the battery saver is on; `false` when the system cannot tell.
pub fn saves_power() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: writes one `SYSTEM_POWER_STATUS` to `status`, which is alive for the whole call.
    let read = unsafe { GetSystemPowerStatus(&raw mut status) };
    read.is_ok() && status.SystemStatusFlag == BATTERY_SAVER
}

/// The accent color, which the window manager keeps in the user's registry.
pub fn accent_color() -> Option<[u8; 3]> {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: a value of the user's registry, read into a `u32` of the size it is told.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast::<c_void>()),
            Some(&raw mut size),
        )
    };
    (status == ERROR_SUCCESS).then(|| rgb_of(value))
}

/// See [`super::color_title_bar`].
pub fn color_title_bar(window: Owner, background: Option<[u8; 3]>, text: Option<[u8; 3]>) {
    let Some(window) = owner_window(window) else {
        return;
    };
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, background), (DWMWA_TEXT_COLOR, text)] {
        let color = color.map_or(DWMWA_COLOR_DEFAULT, colorref);
        // SAFETY: both attributes are a `COLORREF`, which is the `u32` at `color`, alive for the
        // whole call; a handle that names no window is refused. So are the attributes by a Windows
        // before 11, whose title bar stays as it is: nothing is lost with the error.
        let _ = unsafe {
            DwmSetWindowAttribute(window, attribute, (&raw const color).cast::<c_void>(), 4)
        };
    }
}
