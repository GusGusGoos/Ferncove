use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::paths::BundlePaths;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn spawn_server(
    bundle: &BundlePaths,
    config: &Path,
    world_dir: &Path,
    log: &Path,
) -> Result<Child> {
    let mut cmd = Command::new(&bundle.luanti_exe);
    cmd.current_dir(&bundle.luanti_root)
        .arg("--server")
        .arg("--config")
        .arg(config)
        .arg("--world")
        .arg(world_dir)
        .arg("--logfile")
        .arg(log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .with_context(|| format!("start {}", bundle.luanti_exe.display()))
}

pub fn spawn_client(
    bundle: &BundlePaths,
    config: &Path,
    port: u16,
    player: &str,
    log: &Path,
) -> Result<Child> {
    let mut cmd = Command::new(&bundle.luanti_exe);
    cmd.current_dir(&bundle.luanti_root)
        .arg("--config")
        .arg(config)
        .arg("--go")
        .arg("--address")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("--name")
        .arg(player)
        .arg("--logfile")
        .arg(log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .with_context(|| format!("start {}", bundle.luanti_exe.display()))
}

pub fn free_udp_port() -> Result<u16> {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let port = socket.local_addr()?.port();
    drop(socket);
    Ok(port)
}

pub fn tail(path: &Path, max_bytes: usize) -> String {
    match fs::File::open(path) {
        Ok(mut f) => {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            let start = len.saturating_sub(max_bytes as u64);
            if start > 0 {
                use std::io::Seek;
                let _ = f.seek(std::io::SeekFrom::Start(start));
            }
            let mut s = String::new();
            let _ = f.read_to_string(&mut s);
            s
        }
        Err(_) => String::new(),
    }
}

pub fn log_contains(path: &Path, needle: &str) -> bool {
    fs::read_to_string(path)
        .map(|s| s.contains(needle))
        .unwrap_or(false)
}

pub fn wait_for_log(
    path: &Path,
    needle: &str,
    timeout: Duration,
    mut alive: impl FnMut() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if log_contains(path, needle) {
            return Ok(());
        }
        if !alive() {
            anyhow::bail!("process exited before log line {needle:?}");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    anyhow::bail!("timed out waiting for log line {needle:?}")
}

pub fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            ok && code == STILL_ACTIVE
        }
    }
    #[cfg(not(windows))]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}

#[cfg(windows)]
pub fn process_image(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut size);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        buf.truncate(size as usize);
        Some(PathBuf::from(String::from_utf16_lossy(&buf)))
    }
}

pub fn is_our_luanti(pid: u32, bundle: &BundlePaths) -> bool {
    #[cfg(windows)]
    {
        let Some(image) = process_image(pid) else {
            return false;
        };
        let a = image.to_string_lossy().to_lowercase().replace('/', "\\");
        let b = bundle
            .luanti_exe
            .to_string_lossy()
            .to_lowercase()
            .replace('/', "\\");
        a == b
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, bundle);
        false
    }
}

#[cfg(windows)]
pub fn post_wm_close(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    struct Ctx {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut Ctx);
        let mut win_pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == ctx.pid && IsWindowVisible(hwnd) != 0 {
            let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            ctx.found = true;
        }
        1
    }
    let mut ctx = Ctx { pid, found: false };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut _ as LPARAM);
    }
    ctx.found
}

#[cfg(not(windows))]
pub fn post_wm_close(_pid: u32) -> bool {
    false
}

pub fn close_child(child: &mut Child, grace: Duration) {
    let _ = post_wm_close(child.id());
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn kill_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub fn terminate_pid(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if h.is_null() {
                return false;
            }
            let ok = TerminateProcess(h, 1) != 0;
            CloseHandle(h);
            ok
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

pub struct HotkeyHandle {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl HotkeyHandle {
    pub fn stop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(windows)]
pub fn start_hotkey() -> Option<(HotkeyHandle, mpsc::Receiver<()>)> {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_NOREPEAT, VK_F8};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    let (ready_tx, ready_rx) = mpsc::channel::<u32>();
    let (event_tx, event_rx) = mpsc::channel::<()>();
    let join = std::thread::Builder::new()
        .name("ferncove-hotkey".into())
        .spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            let ok = RegisterHotKey(std::ptr::null_mut(), 1, MOD_NOREPEAT, VK_F8 as u32);
            if ok == 0 {
                let _ = ready_tx.send(0);
                return;
            }
            let _ = ready_tx.send(tid);
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                if r <= 0 {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    let _ = event_tx.send(());
                }
            }
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
            UnregisterHotKey(std::ptr::null_mut(), 1);
        })
        .ok()?;
    let tid = ready_rx.recv_timeout(Duration::from_secs(2)).ok()?;
    if tid == 0 {
        let _ = join.join();
        return None;
    }
    Some((HotkeyHandle { thread_id: tid, join: Some(join) }, event_rx))
}

#[cfg(not(windows))]
pub fn start_hotkey() -> Option<(HotkeyHandle, mpsc::Receiver<()>)> {
    None
}
