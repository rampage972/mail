//! Windows shell integration. All HWND/COM operations run on the UI thread.
use anyhow::{Context, Result};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT,
            WPARAM,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            Threading::CreateMutexW,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub const APP_ID: &str = "Local.RgMail";
static REPAINT: OnceLock<egui::Context> = OnceLock::new();
static SHOW: AtomicBool = AtomicBool::new(false);
static SYNC: AtomicBool = AtomicBool::new(false);
static EXIT: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
const TRAY_MESSAGE: u32 = WM_APP + 21;
const TRAY_ID: u32 = 1;
const SUBCLASS_ID: usize = 0x4c4d;
const BACKGROUND_TIMER: usize = 0x4c4d01;

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire(activate_existing: bool, preview: bool) -> Result<Option<Self>> {
        unsafe {
            let handle = CreateMutexW(
                None,
                false,
                if preview {
                    w!("Local\\RgMail.PreviewInstance")
                } else {
                    // Keep the legacy mutex so an upgrade cannot start two
                    // IMAP clients while the previous app is still running.
                    w!("Local\\LightMail.SingleInstance")
                },
            )?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                if let Ok(window) = FindWindowW(
                    None,
                    if preview {
                        w!("RgMail Preview")
                    } else {
                        w!("RgMail")
                    },
                )
                .or_else(|error| {
                    if preview {
                        Err(error)
                    } else {
                        FindWindowW(None, w!("LightMail"))
                    }
                }) {
                    if activate_existing {
                        let _ = ShowWindow(window, SW_RESTORE);
                        let _ = SetForegroundWindow(window);
                    }
                }
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn initialize(preview: bool) {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(if preview {
            w!("Local.RgMail.Preview")
        } else {
            w!("Local.RgMail")
        });
    }
}

pub fn install_shortcut() -> Result<()> {
    let directory = known_folder(&FOLDERID_Programs)?;
    write_shortcut(&directory.join("RgMail.lnk"), "")?;
    match std::fs::remove_file(directory.join("LightMail.lnk")) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn known_folder(id: &windows::core::GUID) -> Result<std::path::PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let result = path.to_string().map(std::path::PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        Ok(result?)
    }
}

pub fn attachment_destination(
    frame: &eframe::Frame,
    name: &str,
) -> Result<Option<std::path::PathBuf>> {
    use windows::core::{HRESULT, HSTRING};
    use windows::Win32::{Foundation::ERROR_CANCELLED, System::Com::CoTaskMemFree};
    let RawWindowHandle::Win32(handle) = frame.window_handle()?.as_raw() else {
        anyhow::bail!("Hộp thoại lưu tệp yêu cầu Windows");
    };
    let owner = HWND(handle.hwnd.get() as *mut _);
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(w!("Lưu tệp đính kèm"))?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_OVERWRITEPROMPT
                | FOS_NOCHANGEDIR,
        )?;
        dialog.SetFileName(&HSTRING::from(crate::mail::attachment_filename(name)))?;
        if let Err(error) = dialog.Show(owner) {
            if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(error.into());
        }
        let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = raw.to_string().map(std::path::PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(Some(path?))
    }
}

pub fn write_shortcut(shortcut: &std::path::Path, arguments: &str) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, GUID, PROPVARIANT};
    use windows::Win32::System::Com::IPersistFile;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
    let exe = std::env::current_exe()?;
    std::fs::create_dir_all(shortcut.parent().context("Shortcut không có thư mục cha")?)?;
    let wide = |path: &std::path::Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    let target = wide(&exe);
    let directory = wide(exe.parent().unwrap());
    let destination = wide(shortcut);
    let arguments: Vec<u16> = arguments.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(target.as_ptr()))?;
        link.SetIconLocation(PCWSTR(target.as_ptr()), 0)?;
        link.SetWorkingDirectory(PCWSTR(directory.as_ptr()))?;
        link.SetArguments(PCWSTR(arguments.as_ptr()))?;
        link.SetDescription(w!("RgMail — IMAP mail client"))?;
        let store: IPropertyStore = link.cast()?;
        let key = PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 5,
        };
        store.SetValue(&key, &PROPVARIANT::from(APP_ID))?;
        store.Commit()?;
        let file: IPersistFile = link.cast()?;
        file.Save(PCWSTR(destination.as_ptr()), true)?;
    }
    Ok(())
}

fn pixels(count: Option<usize>) -> Vec<u8> {
    if count.is_none() {
        return crate::branding::rgba(32);
    }
    let mut rgba = vec![0; 32 * 32 * 4];
    for y in 2..30usize {
        for x in 2..30usize {
            let color = if count.is_some() {
                [208, 43, 69, 255]
            } else if (8..24).contains(&y) && (5..27).contains(&x) {
                [239, 246, 255, 255]
            } else {
                [44, 104, 218, 255]
            };
            rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].copy_from_slice(&color);
        }
    }
    if let Some(count) = count {
        // Bitmap numerals stay legible when Windows scales the 32px overlay to 16px.
        let glyphs = [
            [7, 5, 5, 5, 7],
            [2, 6, 2, 2, 7],
            [7, 1, 7, 4, 7],
            [7, 1, 7, 1, 7],
            [5, 5, 7, 1, 1],
            [7, 4, 7, 1, 7],
            [7, 4, 7, 5, 7],
            [7, 1, 1, 1, 1],
            [7, 5, 7, 5, 7],
            [7, 5, 7, 1, 7],
        ];
        let label = if count > 99 {
            "99".to_owned()
        } else {
            count.to_string()
        };
        let scale = if label.len() == 1 { 4 } else { 3 };
        let width = label.len() * 4 * scale - scale;
        let start = (32 - width) / 2;
        for (i, digit) in label.bytes().enumerate() {
            for (y, row) in glyphs[(digit - b'0') as usize].iter().enumerate() {
                for x in 0..3 {
                    if row & (1 << (2 - x)) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                let px = start + i * 4 * scale + x * scale + sx;
                                let py = (32 - 5 * scale) / 2 + y * scale + sy;
                                rgba[(py * 32 + px) * 4..(py * 32 + px) * 4 + 4]
                                    .copy_from_slice(&[255, 255, 255, 255]);
                            }
                        }
                    }
                }
            }
        }
    } else {
        for x in 6..26usize {
            let y = 9 + (x.min(31 - x) - 6) / 2;
            rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].copy_from_slice(&[44, 104, 218, 255]);
        }
    }
    rgba
}

pub fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: crate::branding::rgba(128),
        width: 128,
        height: 128,
    }
}

fn icon(count: Option<usize>) -> Result<HICON> {
    let rgba = pixels(count);
    let mut bgra = rgba.clone();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let mask = [0u8; 128];
    unsafe {
        CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), bgra.as_ptr())
            .context("Không tạo được icon Windows")
    }
}

fn copy_wide<const N: usize>(to: &mut [u16; N], text: &str) {
    for (dest, src) in to.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *dest = src;
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_TIMER && wp.0 == BACKGROUND_TIMER {
        let _ = KillTimer(hwnd, BACKGROUND_TIMER);
        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        return LRESULT(0);
    }
    if Some(&msg) == TASKBAR_CREATED.get() {
        RESTART.store(true, Ordering::Relaxed);
    }
    if msg == TRAY_MESSAGE {
        match lp.0 as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => {
                SHOW.store(true, Ordering::Relaxed);
            }
            WM_RBUTTONUP => {
                if let Ok(menu) = CreatePopupMenu() {
                    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Mở RgMail"));
                    let _ = AppendMenuW(menu, MF_STRING, 2, w!("Đồng bộ ngay"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(menu, MF_STRING, 3, w!("Thoát ứng dụng"));
                    let mut point = POINT::default();
                    let _ = GetCursorPos(&mut point);
                    let _ = SetForegroundWindow(hwnd);
                    let selected = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        point.x,
                        point.y,
                        0,
                        hwnd,
                        None,
                    )
                    .0;
                    match selected {
                        1 => SHOW.store(true, Ordering::Relaxed),
                        2 => SYNC.store(true, Ordering::Relaxed),
                        3 => EXIT.store(true, Ordering::Relaxed),
                        _ => {}
                    }
                    let _ = DestroyMenu(menu);
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                }
            }
            _ => {}
        }
    }
    if let Some(ctx) = REPAINT.get() {
        if msg == TRAY_MESSAGE || Some(&msg) == TASKBAR_CREATED.get() {
            ctx.request_repaint();
        }
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

pub struct Shell {
    hwnd: HWND,
    tray_icon: HICON,
    taskbar: ITaskbarList3,
    last_count: Option<usize>,
}

impl Shell {
    pub fn new(frame: &eframe::Frame, ctx: &egui::Context) -> Result<Self> {
        let handle = frame.window_handle()?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            anyhow::bail!("Ứng dụng yêu cầu Windows");
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        let _ = REPAINT.set(ctx.clone());
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let taskbar: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            taskbar.HrInit()?;
            TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
            if !SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, 0).as_bool() {
                anyhow::bail!("Không đăng ký được sự kiện khay hệ thống");
            }
            let shell = Self {
                hwnd,
                tray_icon: icon(None)?,
                taskbar,
                last_count: None,
            };
            shell.add_tray()?;
            Ok(shell)
        }
    }
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }
    fn add_tray(&self) -> Result<()> {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        data.hIcon = self.tray_icon;
        data.uCallbackMessage = TRAY_MESSAGE;
        copy_wide(&mut data.szTip, "RgMail — đang chạy");
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                anyhow::bail!("Không tạo được biểu tượng khay hệ thống");
            }
        }
        Ok(())
    }
    pub fn update(&mut self, count: usize) -> Result<()> {
        if RESTART.swap(false, Ordering::Relaxed) {
            self.add_tray()?;
            self.last_count = None;
        }
        if self.last_count == Some(count) {
            return Ok(());
        }
        let overlay = if count > 0 {
            icon(Some(count))?
        } else {
            HICON::default()
        };
        let text: Vec<u16> = format!("{count} thư chưa đọc\0").encode_utf16().collect();
        let result = unsafe {
            self.taskbar
                .SetOverlayIcon(self.hwnd, overlay, PCWSTR(text.as_ptr()))
        };
        if !overlay.is_invalid() {
            unsafe {
                let _ = DestroyIcon(overlay);
            }
        }
        result.context("Không cập nhật được bộ đếm taskbar")?;
        let next_icon = icon((count > 0).then_some(count))?;
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_TIP;
        data.hIcon = next_icon;
        copy_wide(&mut data.szTip, &format!("RgMail — {count} thư chưa đọc"));
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                let _ = DestroyIcon(next_icon);
                anyhow::bail!("Không cập nhật được khay hệ thống");
            }
            let _ = DestroyIcon(self.tray_icon);
        }
        self.tray_icon = next_icon;
        self.last_count = Some(count);
        Ok(())
    }
    pub fn notify(&self, title: &str, text: &str) -> Result<()> {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, text);
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                anyhow::bail!("Windows không nhận thông báo thư mới");
            }
        }
        Ok(())
    }
    pub fn restore(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }
    pub fn minimize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }
    pub fn start_minimized(&self) -> Result<()> {
        // Queue a native message after the first paint/show. This also works
        // before egui's first redraw callback has been installed.
        unsafe {
            if SetTimer(self.hwnd, BACKGROUND_TIMER, 150, None) == 0 {
                anyhow::bail!("Không lên lịch mở thu nhỏ được");
            }
        }
        Ok(())
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, BACKGROUND_TIMER);
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = self
                .taskbar
                .SetOverlayIcon(self.hwnd, HICON::default(), PCWSTR::null());
            let _ = RemoveWindowSubclass(self.hwnd, Some(subclass), SUBCLASS_ID);
            let _ = DestroyIcon(self.tray_icon);
        }
    }
}

pub fn actions() -> (bool, bool, bool) {
    (
        SHOW.swap(false, Ordering::Relaxed),
        SYNC.swap(false, Ordering::Relaxed),
        EXIT.swap(false, Ordering::Relaxed),
    )
}
