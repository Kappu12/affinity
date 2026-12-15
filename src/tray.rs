//! A hidden top-level window receives Explorer's TaskbarCreated broadcast.
//! It forwards actions directly to GPUI's HWND even while the app is hidden.
use anyhow::{Context, Result, ensure};

use std::io;
use std::ptr::{null, null_mut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Show,
    Exit,
}

/// Clone this into GPUI's on_window_should_close callback.
#[derive(Clone)]
pub struct CloseHandler {
    hwnd: isize,
    exiting: Arc<AtomicBool>,
}

impl CloseHandler {
    pub fn should_close(&self) -> bool {
        if self.exiting.load(Ordering::Acquire) {
            return true;
        }
        self.hide();
        false
    }

    fn hide(&self) {
        unsafe {
            ShowWindowAsync(self.hwnd as HWND, SW_HIDE);
        }
    }

    fn show(&self) {
        let hwnd = self.hwnd as HWND;
        unsafe {
            let mode = if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            ShowWindowAsync(hwnd, mode);
            SetForegroundWindow(hwnd);
        }
    }

    fn exit(&self) {
        self.exiting.store(true, Ordering::Release);
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}

pub struct Tray {
    target: CloseHandler,
    window: isize,
    worker: Option<thread::JoinHandle<()>>,
}

impl Tray {
    /// Keep the tray alive only for the lifetime of the owning GPUI window.
    pub fn new(hwnd: isize) -> Result<Self> {
        ensure!(
            hwnd != 0 && unsafe { IsWindow(hwnd as HWND) } != 0,
            "Invalid application window"
        );
        let target = CloseHandler {
            hwnd,
            exiting: Arc::new(AtomicBool::new(false)),
        };
        let app = target.clone();
        let (ready, init) = mpsc::channel();
        let worker =
            thread::Builder::new()
                .name("tray".into())
                .spawn(move || match Window::create() {
                    Ok(window) => {
                        if ready.send(Ok(window.data.hWnd as isize)).is_ok() {
                            window.run(&app);
                        }
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                })?;
        let window = init.recv().context("Tray thread stopped")??;
        Ok(Self {
            target,
            window,
            worker: Some(worker),
        })
    }

    pub fn close_handler(&self) -> CloseHandler {
        self.target.clone()
    }
    pub fn show(&self) {
        self.target.show();
    }
    pub fn hide(&self) {
        self.target.hide();
    }
    pub fn minimize(&self) {
        unsafe {
            ShowWindowAsync(self.target.hwnd as HWND, SW_MINIMIZE);
        }
    }
    pub fn exit(&self) {
        self.target.exit();
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            self.target.exiting.store(true, Ordering::Release);
            PostMessageW(self.window as HWND, WM_CANCELMODE, 0, 0);
            PostMessageW(self.window as HWND, WM_CLOSE, 0, 0);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const CALLBACK: u32 = WM_APP + 1;
const CLICK: u32 = WM_APP + 2;
const RESTORE: u32 = WM_APP + 3;
const CLASS: *const u16 = w!("AffinityUI.TrayWindow");

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Defer handling to the outer loop, including synchronous broadcasts.
    unsafe {
        match msg {
            CALLBACK => {
                PostMessageW(hwnd, CLICK, w, l);
            }
            WM_CLOSE => {
                PostQuitMessage(0);
            }
            _ if msg >= 0xc000 && msg == RegisterWindowMessageW(w!("TaskbarCreated")) => {
                PostMessageW(hwnd, RESTORE, 0, 0);
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
    }
    0
}

struct Window {
    data: NOTIFYICONDATAW,
}

const SIDE: usize = 32;

/// Draw an antialiased infinity curve in #4285dd on transparent BGRA pixels.
fn infinity_icon() -> Vec<u8> {
    let path: Vec<_> = (0..256)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / 256.;
            (16. + 13. * t.sin(), 16. + 6.5 * (2. * t).sin())
        })
        .collect();
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let distance_squared = path
                .iter()
                .map(|(px, py)| {
                    let dx = x as f32 + 0.5 - px;
                    let dy = y as f32 + 0.5 - py;
                    dx * dx + dy * dy
                })
                .fold(f32::INFINITY, f32::min);
            let coverage = (2.65 - distance_squared.sqrt()).clamp(0., 1.);
            pixels.extend([0xdd, 0x85, 0x42, (coverage * 255.) as u8]);
        }
    }
    pixels
}

impl Window {
    fn create() -> Result<Self> {
        let icon = infinity_icon();
        let mask = [0u8; SIDE.div_ceil(16) * 2 * SIDE];
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error()).context("Registering tray window");
            }
            let mut window = Self {
                data: NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    uID: 1,
                    uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
                    uCallbackMessage: CALLBACK,
                    ..Default::default()
                },
            };
            let data = &mut window.data;
            data.hWnd = CreateWindowExW(
                0,
                CLASS,
                w!("Affinity"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if data.hWnd.is_null() {
                return Err(io::Error::last_os_error()).context("Creating tray window");
            }
            data.hIcon = CreateIcon(
                instance,
                SIDE as i32,
                SIDE as i32,
                1,
                32,
                mask.as_ptr(),
                icon.as_ptr(),
            );
            if data.hIcon.is_null() {
                return Err(io::Error::last_os_error()).context("Creating tray icon");
            }
            for (dest, c) in data.szTip.iter_mut().zip("Affinity".encode_utf16()) {
                *dest = c;
            }
            ensure!(
                Shell_NotifyIconW(NIM_ADD, data) != 0,
                "Explorer could not add the tray icon"
            );
            Ok(window)
        }
    }

    fn run(&self, app: &CloseHandler) {
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
            let action = match msg.message {
                CLICK => match msg.lParam as u32 {
                    WM_LBUTTONUP => Some(Action::Show),
                    WM_RBUTTONUP => self.menu(),
                    _ => None,
                },
                RESTORE => {
                    if unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) } == 0 {
                        Some(Action::Show)
                    } else {
                        None
                    }
                }
                _ => {
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    None
                }
            };
            match action {
                Some(Action::Show) => app.show(),
                Some(Action::Exit) => app.exit(),
                None => {}
            }
        }
        if !app.exiting.load(Ordering::Acquire) {
            app.show();
        }
    }

    fn menu(&self) -> Option<Action> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return Some(Action::Show);
            }
            AppendMenuW(menu, MF_STRING, 1, w!("Show Affinity"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 2, w!("Exit"));
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.data.hWnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.data.hWnd,
                null(),
            );
            PostMessageW(self.data.hWnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match choice {
                1 => Some(Action::Show),
                2 => Some(Action::Exit),
                _ => None,
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if !self.data.hWnd.is_null() {
                if !self.data.hIcon.is_null() {
                    Shell_NotifyIconW(NIM_DELETE, &self.data);
                    DestroyIcon(self.data.hIcon);
                }
                DestroyWindow(self.data.hWnd);
            }
            UnregisterClassW(CLASS, GetModuleHandleW(null()));
        }
    }
}

#[test]
#[ignore = "requires an interactive desktop with a running Explorer shell"]
fn tray_click_and_cleanup() {
    fn pump_until(condition: impl Fn() -> bool) {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(3);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "Window did not reach expected state"
            );
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    unsafe {
        // Exercise the real HWND lifecycle without displaying a second application.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Affinity test"),
            WS_POPUP,
            -32000,
            -32000,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        assert!(!hwnd.is_null());
        let tray = Tray::new(hwnd as isize).unwrap();
        let close = tray.close_handler();
        let handle = tray.window as HWND;
        tray.hide();
        assert_ne!(PostMessageW(handle, CALLBACK, 1, WM_LBUTTONUP as isize), 0);
        pump_until(|| IsWindowVisible(hwnd) != 0);
        tray.minimize();
        pump_until(|| IsIconic(hwnd) != 0);
        tray.show();
        pump_until(|| IsIconic(hwnd) == 0);
        assert!(!close.should_close());
        pump_until(|| IsWindowVisible(hwnd) == 0);
        tray.exit();
        assert!(close.should_close());
        pump_until(|| IsWindow(hwnd) == 0);
        drop(tray);
        assert_eq!(IsWindow(handle), 0);
    }
}

/// Reopen a hidden copy instead of leaving duplicate notification icons. Separate
/// installations (portable, installed, development) can still run independently.
pub fn activate_existing(minimized: bool) -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    let mut previous = null_mut();
    unsafe {
        loop {
            let target = FindWindowExW(null_mut(), previous, CLASS, null());
            if target.is_null() {
                return false;
            }
            previous = target;
            let mut pid = 0;
            GetWindowThreadProcessId(target, &mut pid);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                continue;
            }
            let mut buf = vec![0u16; 32768];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(process);
            if ok != 0
                && path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&String::from_utf16_lossy(&buf[..len as usize]))
            {
                if minimized {
                    return true;
                }
                AllowSetForegroundWindow(pid);
                return PostMessageW(target, CALLBACK, 0, WM_LBUTTONUP as isize) != 0;
            }
        }
    }
}
