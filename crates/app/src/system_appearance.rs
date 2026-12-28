//! 系统外观：跟随系统明暗、读取 Windows 高对比度配色与减少动画偏好，并在变化时通知应用。
//!
//! 明暗事件由 iced/winit 的真窗口事件送入；高对比度与减少动画没有对应
//! 窗口事件，Windows 上以低频后台轮询比较状态，只有变化才发消息，避免空拍重绘。

use iced::theme::Palette;
use iced::{Color, Theme};

/// Windows 高对比度当前使用的三组系统色，映射到 iced 调色板的底、字与主色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HighContrastColors {
    pub(crate) background: [u8; 3],
    pub(crate) text: [u8; 3],
    pub(crate) highlight: [u8; 3],
}

impl HighContrastColors {
    pub(crate) fn palette(&self) -> Palette {
        let rgb = |c: [u8; 3]| Color::from_rgb8(c[0], c[1], c[2]);
        Palette {
            background: rgb(self.background),
            text: rgb(self.text),
            primary: rgb(self.highlight),
            success: rgb(self.text),
            warning: rgb(self.text),
            danger: rgb(self.text),
        }
    }

    pub(crate) fn theme(&self) -> Theme {
        Theme::custom("Editpad High Contrast", self.palette())
    }
}

/// COLORREF 是 0x00BBGGRR；只取低 24 位。
fn colorref_rgb(value: u32) -> [u8; 3] {
    [
        (value & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        ((value >> 16) & 0xff) as u8,
    ]
}

/// 启动期的系统明暗兜底；Windows 直接读注册表，其他平台等 iced 事件更新。
pub(crate) fn initial_system_dark() -> bool {
    #[cfg(windows)]
    {
        !imp::apps_use_light_theme().unwrap_or(true)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 当前是否处于 Windows 高对比度模式；非 Windows 暂不读取。
pub(crate) fn current_high_contrast() -> Option<HighContrastColors> {
    #[cfg(windows)]
    {
        imp::high_contrast_colors()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Windows「在 Windows 中显示动画」关闭时返回 true。非 Windows 暂不读取，
/// 保持既定动效；使用者仍可通过其他系统设置控制平台层的动画。
pub(crate) fn current_reduce_motion() -> bool {
    #[cfg(windows)]
    {
        imp::reduce_motion_enabled().unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct AppearancePoll {
    pub(crate) interval_ms: u64,
}

pub(crate) const APPEARANCE_POLL: AppearancePoll = AppearancePoll { interval_ms: 2000 };

/// 外观变化流：每拍只比较高对比度与减少动画，值变化才发消息。
pub(crate) fn appearance_stream(
    key: &AppearancePoll,
) -> impl iced::futures::Stream<Item = crate::Message> + Send + 'static {
    let interval = std::time::Duration::from_millis(key.interval_ms);
    crate::stream::channel(
        1,
        move |mut output: iced::futures::channel::mpsc::Sender<crate::Message>| async move {
            std::thread::spawn(move || {
                let mut last = current_high_contrast();
                let mut last_motion = current_reduce_motion();
                loop {
                    std::thread::sleep(interval);
                    let now = current_high_contrast();
                    if now != last {
                        last = now;
                        loop {
                            let message = crate::Message::HighContrastChanged(now);
                            match output.try_send(message) {
                                Ok(()) => break,
                                Err(error) if error.is_full() => {
                                    std::thread::sleep(std::time::Duration::from_millis(20));
                                }
                                Err(_) => return,
                            }
                        }
                    }
                    let now_motion = current_reduce_motion();
                    if now_motion != last_motion {
                        last_motion = now_motion;
                        loop {
                            let message = crate::Message::ReduceMotionChanged(now_motion);
                            match output.try_send(message) {
                                Ok(()) => break,
                                Err(error) if error.is_full() => {
                                    std::thread::sleep(std::time::Duration::from_millis(20));
                                }
                                Err(_) => return,
                            }
                        }
                    }
                }
            });
            std::future::pending::<()>().await
        },
    )
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows_sys::Win32::Graphics::Gdi::{
        GetSysColor, COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    };
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    };

    pub(super) fn apps_use_light_theme() -> Option<bool> {
        let subkey: Vec<u16> =
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
                .encode_utf16()
                .collect();
        let value: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut data: u32 = 1;
        let mut size = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                &mut data as *mut u32 as *mut c_void,
                &mut size,
            )
        };
        (status == 0).then_some(data != 0)
    }

    pub(super) fn high_contrast_colors() -> Option<HighContrastColors> {
        let mut state = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                state.cbSize,
                &mut state as *mut HIGHCONTRASTW as *mut c_void,
                0,
            )
        };
        if ok == 0 || state.dwFlags & HCF_HIGHCONTRASTON == 0 {
            return None;
        }
        Some(HighContrastColors {
            background: colorref_rgb(unsafe { GetSysColor(COLOR_WINDOW) }),
            text: colorref_rgb(unsafe { GetSysColor(COLOR_WINDOWTEXT) }),
            highlight: colorref_rgb(unsafe { GetSysColor(COLOR_HIGHLIGHT) }),
        })
    }

    pub(super) fn reduce_motion_enabled() -> Option<bool> {
        let mut animations_enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                &mut animations_enabled as *mut i32 as *mut c_void,
                0,
            )
        };
        (ok != 0).then_some(animations_enabled == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorref_uses_bbggrr_byte_order() {
        assert_eq!(colorref_rgb(0x0033_2211), [0x11, 0x22, 0x33]);
    }

    #[test]
    fn high_contrast_palette_maps_system_colors_and_keeps_semantics_neutral() {
        let colors = HighContrastColors {
            background: [0, 0, 0],
            text: [255, 255, 0],
            highlight: [0, 255, 255],
        };
        let palette = colors.palette();
        assert_eq!(palette.background, Color::from_rgb8(0, 0, 0));
        assert_eq!(palette.text, Color::from_rgb8(255, 255, 0));
        assert_eq!(palette.primary, Color::from_rgb8(0, 255, 255));
        assert_eq!(palette.success, palette.text);
        assert_eq!(palette.warning, palette.text);
        assert_eq!(palette.danger, palette.text);
    }

    #[test]
    #[cfg(windows)]
    fn windows_animation_preference_is_readable_and_mapped() {
        let reduce_motion = imp::reduce_motion_enabled()
            .expect("Windows 应能读取客户端区域动画开关（SPI_GETCLIENTAREAANIMATION）");
        assert_eq!(
            current_reduce_motion(),
            reduce_motion,
            "关闭动画才映射为减少动效"
        );
    }
}
