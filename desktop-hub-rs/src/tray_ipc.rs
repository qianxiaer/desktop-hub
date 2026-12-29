use crate::win_sys::{get_autostart_state, to_wide};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    VK_SPACE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON,
    HMENU, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, MSG, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, WM_APP, WM_CLOSE, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WNDCLASSW,
};

#[derive(Debug, Clone)]
pub enum AppEvent {
    Activate,
    HotkeyToggle,
    HotkeyConflict(String),
    TrayToggle,
    TrayShow,
    TrayToggleTopDock,
    TrayToggleAutostart,
    TrayOpenSettings,
    TrayCheckUpdate,
    TrayOpenStorage,
    TrayQuit,
}

fn instance_tag() -> String {
    std::env::var("DESKTOPHUB_INSTANCE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("USERNAME").ok())
        .unwrap_or_else(|| "default".to_string())
}

fn pipe_name() -> String {
    format!(r"\\.\pipe\DesktopHub_IPC_{}", instance_tag())
}

fn mutex_name() -> String {
    format!("DesktopHub_Mutex_{}", instance_tag())
}

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub fn acquire_single_instance(tx: Sender<AppEvent>) -> Option<SingleInstanceGuard> {
    let w_mutex = to_wide(&mutex_name());
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(w_mutex.as_ptr())) }.ok()?;
    let err = unsafe { GetLastError() };
    if err == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        // 通知已有实例唤起
        let w_pipe = to_wide(&pipe_name());
        for _ in 0..5 {
            let h = unsafe {
                CreateFileW(
                    PCWSTR(w_pipe.as_ptr()),
                    FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    Default::default(),
                    None,
                )
            };
            if let Ok(pipe) = h {
                let mut written = 0u32;
                let msg = b"ACTIVATE\n";
                unsafe {
                    let _ = WriteFile(pipe, Some(msg), Some(&mut written), None);
                    let _ = CloseHandle(pipe);
                }
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        return None;
    }

    // 启动后台命名管道监听后续实例唤起信号
    std::thread::spawn(move || {
        let w_pipe = to_wide(&pipe_name());
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    PCWSTR(w_pipe.as_ptr()),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    4,
                    512,
                    512,
                    0,
                    None,
                )
            };
            if pipe.is_invalid() {
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok();
            if connected {
                let mut buf = [0u8; 64];
                let mut read = 0u32;
                if unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_ok() {
                    let s = String::from_utf8_lossy(&buf[..read as usize]);
                    if s.contains("ACTIVATE") {
                        let _ = tx.send(AppEvent::Activate);
                    }
                }
                unsafe {
                    let _ = DisconnectNamedPipe(pipe);
                }
            }
            unsafe {
                let _ = CloseHandle(pipe);
            }
        }
    });

    Some(SingleInstanceGuard { handle })
}

const WM_TRAY_CALLBACK: u32 = WM_APP + 101;
const WM_APPLY_HOTKEY: u32 = WM_APP + 102;
const HOTKEY_ID: i32 = 1;
const CMD_SHOW: usize = 1001;
const CMD_TOPDOCK: usize = 1006;
const CMD_AUTOSTART: usize = 1002;
const CMD_SETTINGS: usize = 1003;
const CMD_CHECK_UPDATE: usize = 1007;
const CMD_STORAGE: usize = 1004;
const CMD_QUIT: usize = 1005;

static TRAY_SENDER: std::sync::OnceLock<Sender<AppEvent>> = std::sync::OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TOP_DOCKED_FLAG: AtomicBool = AtomicBool::new(false);
static DESIRED_HOTKEY_CODE: AtomicU8 = AtomicU8::new(1);

pub fn set_tray_top_docked(docked: bool) {
    TOP_DOCKED_FLAG.store(docked, Ordering::SeqCst);
}

fn encode_hotkey(enabled: bool, preset: &str) -> u8 {
    if !enabled {
        return 0;
    }
    match preset {
        "alt_space" => 2,
        "ctrl_alt_h" => 3,
        _ => 1, // alt_q
    }
}

pub fn hotkey_label(preset: &str) -> &'static str {
    match preset {
        "alt_space" => "Alt + Space",
        "ctrl_alt_h" => "Ctrl + Alt + H",
        _ => "Alt + Q",
    }
}

fn hotkey_spec_from_code(code: u8) -> Option<(HOT_KEY_MODIFIERS, u32, &'static str)> {
    match code {
        1 => Some((MOD_ALT | MOD_NOREPEAT, b'Q' as u32, "Alt + Q")),
        2 => Some((MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32, "Alt + Space")),
        3 => Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'H' as u32, "Ctrl + Alt + H")),
        _ => None,
    }
}

pub fn update_global_hotkey(enabled: bool, preset: &str) {
    let code = encode_hotkey(enabled, preset);
    DESIRED_HOTKEY_CODE.store(code, Ordering::SeqCst);
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(raw as *mut _),
                WM_APPLY_HOTKEY,
                WPARAM(code as usize),
                LPARAM(0),
            );
        }
    }
}

unsafe fn apply_hotkey_on_tray_thread(hwnd: HWND, code: u8) {
    let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
    if let Some((mods, vk, label)) = hotkey_spec_from_code(code) {
        if RegisterHotKey(hwnd, HOTKEY_ID, mods, vk).is_err() {
            if let Some(tx) = TRAY_SENDER.get() {
                let _ = tx.send(AppEvent::HotkeyConflict(label.to_string()));
            }
        }
    }
}

pub fn remove_tray_icon() {
    let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
    if raw != 0 {
        let hwnd = HWND(raw as *mut _);
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAY_CALLBACK {
        let ev = (lparam.0 & 0xffff) as u32;
        if ev == WM_LBUTTONUP {
            if let Some(tx) = TRAY_SENDER.get() {
                let _ = tx.send(AppEvent::TrayToggle);
            }
            return LRESULT(0);
        } else if ev == WM_RBUTTONUP {
            show_tray_menu(hwnd);
            return LRESULT(0);
        }
    } else if msg == WM_HOTKEY && wparam.0 as i32 == HOTKEY_ID {
        if let Some(tx) = TRAY_SENDER.get() {
            let _ = tx.send(AppEvent::HotkeyToggle);
        }
        return LRESULT(0);
    } else if msg == WM_APPLY_HOTKEY {
        apply_hotkey_on_tray_thread(hwnd, (wparam.0 & 0xff) as u8);
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu): Result<HMENU, _> = CreatePopupMenu() else {
        return;
    };
    let w_show = to_wide("打开工作台");
    let w_dock = to_wide("吸顶自动隐藏");
    let w_auto = to_wide("开机自启动");
    let w_set = to_wide("系统与外观设置");
    let w_upd = to_wide("检查更新");
    let w_store = to_wide("打开物理收纳库");
    let w_quit = to_wide("退出软件");

    let dock_flag = if TOP_DOCKED_FLAG.load(Ordering::SeqCst) {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    let auto_flag = if get_autostart_state() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };

    let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW, PCWSTR(w_show.as_ptr()));
    let _ = AppendMenuW(menu, dock_flag, CMD_TOPDOCK, PCWSTR(w_dock.as_ptr()));
    let _ = AppendMenuW(menu, auto_flag, CMD_AUTOSTART, PCWSTR(w_auto.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, PCWSTR(w_set.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_CHECK_UPDATE, PCWSTR(w_upd.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_STORAGE, PCWSTR(w_store.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(w_quit.as_ptr()));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as usize;
    let _ = DestroyMenu(menu);

    if let Some(tx) = TRAY_SENDER.get() {
        match cmd {
            CMD_SHOW => {
                let _ = tx.send(AppEvent::TrayShow);
            }
            CMD_TOPDOCK => {
                let _ = tx.send(AppEvent::TrayToggleTopDock);
            }
            CMD_AUTOSTART => {
                let _ = tx.send(AppEvent::TrayToggleAutostart);
            }
            CMD_SETTINGS => {
                let _ = tx.send(AppEvent::TrayOpenSettings);
            }
            CMD_CHECK_UPDATE => {
                let _ = tx.send(AppEvent::TrayCheckUpdate);
            }
            CMD_STORAGE => {
                let _ = tx.send(AppEvent::TrayOpenStorage);
            }
            CMD_QUIT => {
                let _ = tx.send(AppEvent::TrayQuit);
            }
            _ => {}
        }
    }
}

pub fn spawn_tray_thread(tx: Sender<AppEvent>) {
    let _ = TRAY_SENDER.set(tx);
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name = to_wide("DesktopHubTrayClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let w_title = to_wide("DesktopHubTray");
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(w_title.as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        // winres 默认将可执行文件首个图标嵌入为资源 ID 1
        let hicon = LoadImageW(
            HINSTANCE::from(hinst),
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .map(|h| HICON(h.0))
        .or_else(|_| LoadIconW(hinst, PCWSTR(1usize as *const u16)))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default();

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: hicon,
            ..Default::default()
        };
        let tip = to_wide("DesktopHub - 桌面极简收纳盒");
        let n = tip.len().min(nid.szTip.len());
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        apply_hotkey_on_tray_thread(hwnd, DESIRED_HOTKEY_CODE.load(Ordering::SeqCst));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if TRAY_HWND.swap(0, Ordering::SeqCst) != 0 {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    });
}
