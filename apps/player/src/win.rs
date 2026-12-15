//! Minimal raw Win32 bindings used by the injector.
//!
//! Deliberately no crates.io dependencies: window discovery, process lookup,
//! `PostMessageW`, `mouse_event`, and the console control handler are all
//! declared here.

#![allow(non_snake_case, non_camel_case_types)]

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::thread;
use std::time::{Duration, Instant};

pub type BOOL = i32;
pub type DWORD = u32;
pub type UINT = u32;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type HWND = isize;
pub type HANDLE = isize;

pub const WM_KEYDOWN: UINT = 0x0100;
pub const WM_KEYUP: UINT = 0x0101;
pub const WM_LBUTTONDOWN: UINT = 0x0201;
pub const WM_LBUTTONUP: UINT = 0x0202;
pub const WM_RBUTTONDOWN: UINT = 0x0204;
pub const WM_RBUTTONUP: UINT = 0x0205;
const MK_LBUTTON: WPARAM = 0x0001;
const MK_RBUTTON: WPARAM = 0x0002;

const MAPVK_VK_TO_VSC: UINT = 0;
const MAPVK_VK_TO_VSC_EX: UINT = 4;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
const TH32CS_SNAPPROCESS: DWORD = 0x0000_0002;
const INVALID_HANDLE_VALUE: HANDLE = -1isize;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;
const VK_MENU: u8 = 0x12;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const ALT_SCANCODE: u8 = 0x38;

pub const MOUSEEVENTF_MOVE: UINT = 0x0001;
pub const MOUSEEVENTF_LEFTDOWN: UINT = 0x0002;
pub const MOUSEEVENTF_LEFTUP: UINT = 0x0004;
pub const MOUSEEVENTF_RIGHTDOWN: UINT = 0x0008;
pub const MOUSEEVENTF_RIGHTUP: UINT = 0x0010;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RECT {
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub fn area(self) -> i64 {
        self.width().max(0) as i64 * self.height().max(0) as i64
    }
}

#[repr(C)]
struct PROCESSENTRY32W {
    dwSize: DWORD,
    cntUsage: DWORD,
    th32ProcessID: DWORD,
    th32DefaultHeapID: usize,
    th32ModuleID: DWORD,
    cntThreads: DWORD,
    th32ParentProcessID: DWORD,
    pcPriClassBase: i32,
    dwFlags: DWORD,
    szExeFile: [u16; 260],
}

impl Default for PROCESSENTRY32W {
    fn default() -> Self {
        Self {
            dwSize: size_of::<PROCESSENTRY32W>() as DWORD,
            cntUsage: 0,
            th32ProcessID: 0,
            th32DefaultHeapID: 0,
            th32ModuleID: 0,
            cntThreads: 0,
            th32ParentProcessID: 0,
            pcPriClassBase: 0,
            dwFlags: 0,
            szExeFile: [0; 260],
        }
    }
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(
        lpEnumFunc: Option<unsafe extern "system" fn(HWND, LPARAM) -> BOOL>,
        lParam: LPARAM,
    ) -> BOOL;
    fn GetWindowThreadProcessId(hwnd: HWND, lpdwndProcessId: *mut DWORD) -> DWORD;
    fn IsWindowVisible(hwnd: HWND) -> BOOL;
    fn IsWindow(hwnd: HWND) -> BOOL;
    fn IsIconic(hwnd: HWND) -> BOOL;
    fn GetWindowRect(hwnd: HWND, lprect: *mut RECT) -> BOOL;
    fn GetClientRect(hwnd: HWND, lprect: *mut RECT) -> BOOL;
    fn GetWindowTextW(hwnd: HWND, lpString: *mut u16, nMaxCount: i32) -> i32;
    fn PostMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> BOOL;
    fn MapVirtualKeyW(code: UINT, mapType: UINT) -> UINT;
    fn GetForegroundWindow() -> HWND;
    fn SetForegroundWindow(hwnd: HWND) -> BOOL;
    fn BringWindowToTop(hwnd: HWND) -> BOOL;
    fn ShowWindow(hwnd: HWND, nCmdShow: i32) -> BOOL;
    fn AttachThreadInput(idAttach: DWORD, idAttachTo: DWORD, fAttach: BOOL) -> BOOL;
    fn mouse_event(dwFlags: UINT, dx: i32, dy: i32, dwData: UINT, dwExtraInfo: usize);
    fn keybd_event(bVk: u8, bScan: u8, dwFlags: u32, dwExtraInfo: usize);
    fn SetCursorPos(x: i32, y: i32) -> BOOL;
    fn ClientToScreen(hwnd: HWND, lpPoint: *mut POINT) -> BOOL;
    fn SetProcessDpiAwarenessContext(value: isize) -> BOOL;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(dwFlags: DWORD, th32ProcessID: DWORD) -> HANDLE;
    fn Process32FirstW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn Process32NextW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> BOOL;
    fn CloseHandle(hObject: HANDLE) -> BOOL;
    fn GetCurrentThreadId() -> DWORD;
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(DWORD) -> BOOL>,
        add: BOOL,
    ) -> BOOL;
}

/// Opt into per-monitor DPI awareness so `GetClientRect`/`ClientToScreen` and
/// `SetCursorPos` use the same physical pixels as the client's formspec.
pub fn enable_dpi_awareness() -> bool {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 }
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: HWND,
    pub pid: DWORD,
    pub rect: RECT,
    pub title: String,
}

impl WindowInfo {
    pub fn area(&self) -> i64 {
        self.rect.area()
    }

    pub fn describe(&self) -> String {
        format!(
            "hwnd={} (0x{:X}) pid={} rect={}x{}+{},{} title=\"{}\"",
            self.hwnd,
            self.hwnd as usize,
            self.pid,
            self.rect.width(),
            self.rect.height(),
            self.rect.left,
            self.rect.top,
            self.title
        )
    }
}

struct EnumCtx {
    target_pid: DWORD,
    best: Option<WindowInfo>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumCtx);
    let mut pid: DWORD = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != ctx.target_pid {
        return 1;
    }
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect) == 0 {
        return 1;
    }
    if rect.width() <= 0 || rect.height() <= 0 {
        return 1;
    }
    let area = rect.area();
    if ctx.best.as_ref().map_or(true, |b| area > b.area()) {
        ctx.best = Some(WindowInfo {
            hwnd,
            pid,
            rect,
            title: window_title(hwnd),
        });
    }
    1
}

/// Find the largest visible top-level window owned by `pid`.
pub fn find_main_window(pid: DWORD) -> Option<WindowInfo> {
    let mut ctx = EnumCtx {
        target_pid: pid,
        best: None,
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut EnumCtx as LPARAM);
    }
    ctx.best
}

fn exe_name_matches(found: &str, wanted: &str) -> bool {
    if found.eq_ignore_ascii_case(wanted) {
        return true;
    }
    let wanted_lower = wanted.to_ascii_lowercase();
    if !wanted_lower.ends_with(".exe") {
        return found.eq_ignore_ascii_case(&format!("{wanted}.exe"));
    }
    false
}

/// Enumerate PIDs whose executable name matches `process_name`.
pub fn find_process_ids(process_name: &str) -> Result<Vec<DWORD>, String> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap == 0 {
        return Err(format!(
            "CreateToolhelp32Snapshot failed: {}",
            std::io::Error::last_os_error()
        ));
    }

    let mut out = Vec::new();
    let mut entry = PROCESSENTRY32W::default();
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = OsString::from_wide(&entry.szExeFile[..len])
            .to_string_lossy()
            .into_owned();
        if exe_name_matches(&name, process_name) {
            out.push(entry.th32ProcessID);
        }
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    unsafe {
        CloseHandle(snap);
    }
    Ok(out)
}

pub fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    let n = (n as usize).min(buf.len());
    OsString::from_wide(&buf[..n]).to_string_lossy().into_owned()
}

pub fn is_window(hwnd: HWND) -> bool {
    unsafe { IsWindow(hwnd) != 0 }
}

pub fn is_foreground(hwnd: HWND) -> bool {
    unsafe { GetForegroundWindow() == hwnd }
}

/// Try to bring the client window to the foreground. `mouse_event` look and
/// click fallback only work while the window is foreground.
pub fn focus_window(hwnd: HWND, timeout_ms: u64) -> bool {
    if !is_window(hwnd) {
        return false;
    }
    unsafe {
        // SW_RESTORE unmaximizes a maximized window; only restore if minimized.
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        BringWindowToTop(hwnd);
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut tried_alt = false;
    loop {
        unsafe {
            SetForegroundWindow(hwnd);
        }
        if is_foreground(hwnd) {
            return true;
        }

        // Windows blocks SetForegroundWindow from background processes in
        // many cases. Attaching to the current foreground thread is the
        // standard workaround.
        unsafe {
            let fg = GetForegroundWindow();
            if fg != 0 && fg != hwnd {
                let mut fg_pid: DWORD = 0;
                let fg_thread = GetWindowThreadProcessId(fg, &mut fg_pid);
                let our_thread = GetCurrentThreadId();
                if fg_thread != 0
                    && fg_thread != our_thread
                    && AttachThreadInput(our_thread, fg_thread, 1) != 0
                {
                    SetForegroundWindow(hwnd);
                    AttachThreadInput(our_thread, fg_thread, 0);
                }
            }
        }
        if is_foreground(hwnd) {
            return true;
        }

        // Last resort: a synthetic Alt tap releases the Windows foreground
        // lock. The tap happens while the old window still owns the
        // foreground, and Alt is released immediately, so it does not reach
        // the game as a held key.
        if !tried_alt {
            tried_alt = true;
            struct AltGuard;
            impl Drop for AltGuard {
                fn drop(&mut self) {
                    unsafe {
                        keybd_event(VK_MENU, ALT_SCANCODE, KEYEVENTF_KEYUP, 0);
                    }
                }
            }
            unsafe {
                keybd_event(VK_MENU, ALT_SCANCODE, 0, 0);
            }
            let guard = AltGuard;
            thread::sleep(Duration::from_millis(30));
            unsafe {
                SetForegroundWindow(hwnd);
            }
            drop(guard);
            if is_foreground(hwnd) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn client_rect(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    let ok = unsafe { GetClientRect(hwnd, &mut r) };
    if ok != 0 && r.width() > 0 && r.height() > 0 {
        Some(r)
    } else {
        None
    }
}

pub fn client_center(hwnd: HWND) -> Option<(i32, i32)> {
    client_rect(hwnd).map(|r| (r.width() / 2, r.height() / 2))
}

/// Extended keys that need bit 24 set in `WM_KEYUP`/`WM_KEYDOWN` lParam.
/// `MapVirtualKeyW(MAPVK_VK_TO_VSC_EX)` does not report the 0xE0 prefix on all
/// Windows versions, so also recognize the standard extended virtual keys.
fn is_extended_vk(vk: UINT) -> bool {
    matches!(
        vk,
        0x03 // Ctrl+Break
            | 0x21..=0x28 // PageUp, PageDown, End, Home, arrows
            | 0x2C // PrintScreen
            | 0x2D | 0x2E // Insert, Delete
            | 0x5B | 0x5C | 0x5D // Left/Right Windows, Applications
            | 0x6F // Numpad divide
            | 0x90 // NumLock
            | 0xA3 | 0xA5 // Right Ctrl, Right Alt
            | 0xAD..=0xB7 // media/browser keys
    )
}

fn key_lparam(vk: UINT, down: bool) -> LPARAM {
    let vsc = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
    let scancode = (vsc & 0xFF) as u32;
    let mut lp = 1u32 | (scancode << 16);
    if (vsc & 0xFF00) != 0 || is_extended_vk(vk) {
        lp |= 1u32 << 24; // extended key
    }
    if !down {
        lp |= 1u32 << 30; // previous key state
        lp |= 1u32 << 31; // transition state
    }
    lp as LPARAM
}

#[cfg(test)]
fn key_scancode(vk: u32) -> (u8, bool) {
    let vsc = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
    (
        (vsc & 0xFF) as u8,
        (vsc & 0xFF00) != 0 || is_extended_vk(vk),
    )
}

/// Post a key down/up to the client. wParam carries the virtual-key code and
/// lParam carries the hardware scancode, which is what SDL/Luanti uses for its
/// scancode-based keymap.
pub fn post_key(hwnd: HWND, vk: UINT, down: bool) -> bool {
    let msg = if down { WM_KEYDOWN } else { WM_KEYUP };
    let lp = key_lparam(vk, down);
    unsafe { PostMessageW(hwnd, msg, vk as WPARAM, lp) != 0 }
}

/// Post a mouse button down/up at the centre of the client area.
pub fn post_mouse_button(hwnd: HWND, right: bool, down: bool) -> bool {
    let Some((x, y)) = client_center(hwnd) else {
        return false;
    };
    let msg = match (right, down) {
        (false, true) => WM_LBUTTONDOWN,
        (false, false) => WM_LBUTTONUP,
        (true, true) => WM_RBUTTONDOWN,
        (true, false) => WM_RBUTTONUP,
    };
    let wparam = match (right, down) {
        (false, true) => MK_LBUTTON,
        (true, true) => MK_RBUTTON,
        _ => 0,
    };
    let lparam = (((y as u32) & 0xFFFF) << 16) | ((x as u32) & 0xFFFF);
    unsafe { PostMessageW(hwnd, msg, wparam, lparam as LPARAM) != 0 }
}

/// Inject relative mouse motion through the real input queue. This is the only
/// path that reaches Luanti's relative-mouse camera; it requires the client to
/// be foreground.
pub fn mouse_move(dx: i32, dy: i32) {
    unsafe {
        mouse_event(MOUSEEVENTF_MOVE, dx, dy, 0, 0);
    }
}

pub fn mouse_button_global(right: bool, down: bool) {
    let flag = match (right, down) {
        (false, true) => MOUSEEVENTF_LEFTDOWN,
        (false, false) => MOUSEEVENTF_LEFTUP,
        (true, true) => MOUSEEVENTF_RIGHTDOWN,
        (true, false) => MOUSEEVENTF_RIGHTUP,
    };
    unsafe {
        mouse_event(flag, 0, 0, 0, 0);
    }
}

/// Hold or release a key through the real input queue. Used for Shift during
/// a UI shift-click, which the GUI reads from SDL's keyboard state.
pub fn key_global(vk: u8, down: bool) {
    let scancode = (unsafe { MapVirtualKeyW(vk as UINT, MAPVK_VK_TO_VSC) } & 0xFF) as u8;
    let flags = if down { 0 } else { KEYEVENTF_KEYUP };
    unsafe {
        keybd_event(vk, scancode, flags, 0);
    }
}

/// Convert a client-area pixel coordinate to a desktop screen coordinate.
pub fn client_to_screen(hwnd: HWND, x: i32, y: i32) -> Option<(i32, i32)> {
    let mut p = POINT { x, y };
    let ok = unsafe { ClientToScreen(hwnd, &mut p) };
    if ok != 0 {
        Some((p.x, p.y))
    } else {
        None
    }
}

pub fn set_cursor_pos(x: i32, y: i32) -> bool {
    unsafe { SetCursorPos(x, y) != 0 }
}

/// Nudge the cursor by one pixel and back. `SetCursorPos` does not itself
/// generate a WM_MOUSEMOVE, and the Luanti GUI needs one to update the
/// inventory cursor position before the button event is delivered. Falls back
/// to a vertical nudge when the cursor is on the right screen edge.
pub fn nudge_cursor(x: i32, y: i32) -> bool {
    unsafe {
        let nudged = if SetCursorPos(x + 1, y) != 0 {
            true
        } else {
            SetCursorPos(x, y + 1) != 0
        };
        let restored = SetCursorPos(x, y) != 0;
        nudged && restored
    }
}

pub fn install_ctrl_handler(handler: unsafe extern "system" fn(DWORD) -> BOOL) -> bool {
    unsafe { SetConsoleCtrlHandler(Some(handler), 1) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_name_matches_with_and_without_extension() {
        assert!(exe_name_matches("luanti.exe", "luanti.exe"));
        assert!(exe_name_matches("LUANTI.EXE", "luanti.exe"));
        assert!(exe_name_matches("luanti.exe", "luanti"));
        assert!(exe_name_matches("Luanti", "luanti"));
        assert!(!exe_name_matches("luanti.exe", "luantiserver.exe"));
        assert!(!exe_name_matches("luantiserver.exe", "luanti.exe"));
        assert!(!exe_name_matches("luanti.exe", "C:\\Games\\luanti.exe"));
        assert!(!exe_name_matches("anything.exe", ""));
    }

    #[test]
    fn rect_area_handles_negative_dimensions() {
        let r = RECT {
            left: 10,
            top: 10,
            right: 5,
            bottom: 20,
        };
        assert_eq!(r.width(), -5);
        assert_eq!(r.area(), 0);
    }

    #[test]
    fn extended_keys_set_bit_24_in_lparam() {
        // VK_LEFT / VK_RIGHT are extended keys; W is not.
        let (scan_left, extended) = key_scancode(0x25);
        assert!(extended);
        assert_ne!(scan_left, 0);
        let down = key_lparam(0x25, true);
        assert_ne!(down & (1 << 24), 0);
        let up = key_lparam(0x25, false);
        assert_ne!(up & (1 << 24), 0);
        assert_ne!(up & (1 << 30), 0);
        assert_ne!(up & (1 << 31), 0);

        let (scan_w, extended_w) = key_scancode(0x57);
        assert_eq!(scan_w, 0x11);
        assert!(!extended_w);
        let w_down = key_lparam(0x57, true);
        assert_eq!(w_down & (1 << 24), 0);
        assert_eq!((w_down >> 16) & 0xff, 0x11);
    }
}
