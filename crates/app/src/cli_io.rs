//! `--help` / `--version` 的文本出口。
//!
//! release 是 windows 子系统（main.rs 顶部），进程本身没有控制台；但用户在
//! cmd/PowerShell 里敲 --version 时父进程有控制台。此前一律弹 MessageBox，
//! 终端里看起来就是卡死。这里按三档落地：
//! 1. 句柄是控制台 -> WriteConsoleW（UTF-16，中文帮助不乱码）；
//! 2. 句柄是管道/文件（PowerShell 重定向）-> WriteFile UTF-8；
//! 3. 都没有 -> 返回 false，调用方回退 MessageBox（资源管理器/无控制台启动）。

/// 文本出口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) enum Sink {
    Console,
    Redirected,
    Dialog,
}

/// 只做决策、不碰 FFI：测试钉住三档的真值表。
#[cfg_attr(not(all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) fn choose_sink(has_handle: bool, is_console: bool) -> Sink {
    match (has_handle, is_console) {
        (true, true) => Sink::Console,
        (true, false) => Sink::Redirected,
        (false, _) => Sink::Dialog,
    }
}

/// 控制台换行：\n -> \r\n，但已经是 \r\n 的不重复加 \r。
#[cfg_attr(not(all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) fn console_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if ch == '\n' && !out.ends_with('\r') {
            out.push('\r');
        }
        out.push(ch);
    }
    out
}

#[cfg(any(not(windows), debug_assertions))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn emit(text: &str) -> bool {
    println!("{text}");
    true
}

#[cfg(all(windows, not(debug_assertions)))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn emit(text: &str) -> bool {
    // SAFETY: 只调用 kernel32 的标准句柄/控制台 API；句柄来自 GetStdHandle，
    // 长度来自 Rust 切片，写失败一律返回 false 由调用方回退消息框。
    unsafe {
        let mut handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut attached = false;
        if is_invalid(handle) {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return false;
            }
            attached = true;
            handle = GetStdHandle(STD_OUTPUT_HANDLE);
        }
        if is_invalid(handle) {
            if attached {
                let _ = FreeConsole();
            }
            return false;
        }
        let mut mode = 0u32;
        let is_console = GetConsoleMode(handle, &mut mode) != 0;
        let ok = match choose_sink(true, is_console) {
            Sink::Console => write_console(handle, text),
            Sink::Redirected => write_file(handle, text.as_bytes()),
            Sink::Dialog => false,
        };
        if attached {
            let _ = FreeConsole();
        }
        ok
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn is_invalid(handle: win::Handle) -> bool {
    handle.is_null() || handle == win::INVALID_HANDLE_VALUE
}

#[cfg(all(windows, not(debug_assertions)))]
unsafe fn write_console(handle: win::Handle, text: &str) -> bool {
    let text = console_text(text);
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return true;
    }
    let mut written = 0u32;
    WriteConsoleW(
        handle,
        wide.as_ptr(),
        wide.len() as u32,
        &mut written,
        std::ptr::null_mut(),
    ) != 0
}

#[cfg(all(windows, not(debug_assertions)))]
unsafe fn write_file(handle: win::Handle, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        let mut written = 0u32;
        if WriteFile(
            handle,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        ) == 0
        {
            return false;
        }
        if written == 0 {
            return false;
        }
        bytes = &bytes[written as usize..];
    }
    true
}

#[cfg(all(windows, not(debug_assertions)))]
mod win {
    pub(super) type Handle = *mut core::ffi::c_void;

    /// STD_OUTPUT_HANDLE = (DWORD)-11。
    pub(super) const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    /// ATTACH_PARENT_PROCESS = (DWORD)-1。
    pub(super) const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    pub(super) const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn GetStdHandle(which: u32) -> Handle;
        pub(super) fn AttachConsole(pid: u32) -> i32;
        pub(super) fn FreeConsole() -> i32;
        pub(super) fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        pub(super) fn WriteConsoleW(
            handle: Handle,
            buf: *const u16,
            len: u32,
            written: *mut u32,
            reserved: *mut core::ffi::c_void,
        ) -> i32;
        pub(super) fn WriteFile(
            handle: Handle,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut core::ffi::c_void,
        ) -> i32;
    }
}

#[cfg(all(windows, not(debug_assertions)))]
use win::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_prefers_console_then_redirected_then_dialog() {
        assert_eq!(choose_sink(true, true), Sink::Console);
        assert_eq!(choose_sink(true, false), Sink::Redirected);
        assert_eq!(choose_sink(false, true), Sink::Dialog);
        assert_eq!(choose_sink(false, false), Sink::Dialog);
    }

    #[test]
    fn console_text_adds_cr_only_where_missing() {
        assert_eq!(console_text("a\nb"), "a\r\nb");
        assert_eq!(console_text("a\r\nb"), "a\r\nb");
        assert_eq!(console_text("a\rb"), "a\rb");
        assert_eq!(console_text(""), "");
    }
}
