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
static CHECK_UPDATE: AtomicBool = AtomicBool::new(false);
static EXIT: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
const TRAY_MESSAGE: u32 = WM_APP + 21;
const TRAY_ID: u32 = 1;
const SUBCLASS_ID: usize = 0x4c4d;
const BACKGROUND_TIMER: usize = 0x4c4d01;
const HIDDEN_REPAINT_TIMER: usize = 0x4c4d02;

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

fn window_identity(hwnd: HWND, preview: bool) -> Result<()> {
    use windows::core::{GUID, PROPVARIANT};
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
    };
    let exe = std::env::current_exe()?;
    let path = exe.to_string_lossy();
    // Give portable launches their own relaunch/icon information instead of
    // letting Explorer resolve an older installed shortcut with the same ID.
    let values = [
        (
            2,
            format!("\"{path}\"{}", if preview { " --preview" } else { "" }),
        ),
        (3, format!("{path},-101")),
        (4, format!("@{path},-100")),
        (
            5,
            if preview {
                "Local.RgMail.Preview"
            } else {
                APP_ID
            }
            .into(),
        ),
    ];
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
        for (pid, value) in values {
            store.SetValue(
                &PROPERTYKEY {
                    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
                    pid,
                },
                &PROPVARIANT::from(value.as_str()),
            )?;
        }
        store.Commit()?;
    }
    Ok(())
}

fn clear_window_identity(hwnd: HWND) {
    use windows::core::{GUID, PROPVARIANT};
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
    };
    unsafe {
        if let Ok(store) = SHGetPropertyStoreForWindow::<_, IPropertyStore>(hwnd) {
            for pid in [2, 3, 4, 5] {
                let _ = store.SetValue(
                    &PROPERTYKEY {
                        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
                        pid,
                    },
                    &PROPVARIANT::default(),
                );
            }
        }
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

pub fn outgoing_attachment_paths(frame: &eframe::Frame) -> Result<Vec<std::path::PathBuf>> {
    use windows::core::HRESULT;
    use windows::Win32::{Foundation::ERROR_CANCELLED, System::Com::CoTaskMemFree};
    let RawWindowHandle::Win32(handle) = frame.window_handle()?.as_raw() else {
        anyhow::bail!("Hộp thoại chọn tệp yêu cầu Windows");
    };
    let owner = HWND(handle.hwnd.get() as *mut _);
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(w!("Chọn tệp đính kèm"))?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_FILEMUSTEXIST
                | FOS_PATHMUSTEXIST
                | FOS_ALLOWMULTISELECT
                | FOS_NOCHANGEDIR,
        )?;
        if let Err(error) = dialog.Show(owner) {
            if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(Vec::new());
            }
            return Err(error.into());
        }
        let results = dialog.GetResults()?;
        let mut paths = Vec::new();
        for index in 0..results.GetCount()? {
            let raw = results
                .GetItemAt(index)?
                .GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = raw.to_string().map(std::path::PathBuf::from);
            CoTaskMemFree(Some(raw.0.cast()));
            paths.push(path?);
        }
        Ok(paths)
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
    let mut rgba = crate::branding::rgba(32);
    if count.is_some_and(|count| count > 0) {
        let label = badge_label(count.unwrap());
        let width = match label.len() {
            1 => 16,
            2 => 20,
            _ => 24,
        };
        let left = 32 - width;
        for y in 0..32usize {
            for x in 0..32usize {
                let dx = (x as f32 - (left as f32 + width as f32 / 2.0)).abs()
                    - (width as f32 / 2.0 - 7.0);
                let distance = dx.max(0.0).hypot(y as f32 - 24.0);
                if y >= 16 && distance <= 7.5 {
                    let color = if distance > 6.5 {
                        [255, 255, 255, 255]
                    } else {
                        [208, 43, 69, 255]
                    };
                    rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].copy_from_slice(&color);
                }
            }
        }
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
            [0, 2, 7, 2, 0],
        ];
        let text_width = label.len() * 8 - 2;
        let start = left + (width - text_width) / 2;
        for (index, digit) in label.bytes().enumerate() {
            let glyph = if digit == b'+' {
                &glyphs[10]
            } else {
                &glyphs[(digit - b'0') as usize]
            };
            for (y, row) in glyph.iter().enumerate() {
                for x in 0..3 {
                    if row & (1 << (2 - x)) != 0 {
                        for dy in 0..2 {
                            for dx in 0..2 {
                                let offset =
                                    ((19 + y * 2 + dy) * 32 + start + index * 8 + x * 2 + dx) * 4;
                                rgba[offset..offset + 4].copy_from_slice(&[255, 255, 255, 255]);
                            }
                        }
                    }
                }
            }
        }
    }
    rgba
}

fn badge_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

pub fn open_attachment(path: &std::path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        anyhow::bail!("Không mở được tệp bằng ứng dụng mặc định của Windows");
    }
    Ok(())
}

pub fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: crate::branding::rgba(128),
        width: 128,
        height: 128,
    }
}

fn icon(count: Option<usize>) -> Result<HICON> {
    icon_from_pixels(&pixels(count))
}

fn icon_from_pixels(rgba: &[u8]) -> Result<HICON> {
    let mut bgra = rgba.to_vec();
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
        let _ = ShowWindow(hwnd, SW_HIDE);
        return LRESULT(0);
    }
    if msg == WM_TIMER && wp.0 == HIDDEN_REPAINT_TIMER {
        // Winit requests WM_PAINT via invalidation, which Windows suppresses for
        // hidden windows. Keep UI-side mail events, tray state and popup actions
        // flowing while the actual IMAP polling remains on the worker thread.
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = PostMessageW(hwnd, WM_PAINT, WPARAM(0), LPARAM(0));
        }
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
                    let _ = AppendMenuW(menu, MF_STRING, 4, w!("Kiểm tra cập nhật"));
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
                        4 => CHECK_UPDATE.store(true, Ordering::Relaxed),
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
    last_visible: bool,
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
            window_identity(
                hwnd,
                std::env::args().any(|arg| arg.starts_with("--preview")),
            )?;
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
                last_visible: true,
            };
            shell.add_tray()?;
            if SetTimer(hwnd, HIDDEN_REPAINT_TIMER, 1000, None) == 0 {
                anyhow::bail!("Không khởi tạo được xử lý thư khi chạy ngầm");
            }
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
        let visible = !self.hidden();
        if self.last_count == Some(count) && self.last_visible == visible {
            return Ok(());
        }
        let overlay = if count > 0 {
            let mut dot = vec![0; 32 * 32 * 4];
            for y in 0..32usize {
                for x in 0..32usize {
                    if (x as f32 - 16.0).hypot(y as f32 - 16.0) <= 10.0 {
                        dot[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4]
                            .copy_from_slice(&[208, 43, 69, 255]);
                    }
                }
            }
            icon_from_pixels(&dot)?
        } else {
            HICON::default()
        };
        let text: Vec<u16> = format!("{count} thư chưa đọc\0").encode_utf16().collect();
        let result = if visible {
            unsafe {
                self.taskbar
                    .SetOverlayIcon(self.hwnd, overlay, PCWSTR(text.as_ptr()))
            }
        } else {
            Ok(())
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
        self.last_visible = visible;
        Ok(())
    }
    pub fn restore(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }
    pub fn hide_to_tray(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
    pub fn hidden(&self) -> bool {
        unsafe { !IsWindowVisible(self.hwnd).as_bool() }
    }
    pub fn notification_position(&self, scale: f32, size: egui::Vec2) -> Option<egui::Pos2> {
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            if !GetMonitorInfoW(
                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
            {
                return None;
            }
        }
        let scale = scale.max(0.5);
        Some(egui::pos2(
            (info.rcWork.right as f32 / scale - size.x - 16.0).max(info.rcWork.left as f32 / scale),
            (info.rcWork.bottom as f32 / scale - size.y - 16.0).max(info.rcWork.top as f32 / scale),
        ))
    }
    pub fn start_background(&self) -> Result<()> {
        // Queue a native message after the first paint/show. This also works
        // before egui's first redraw callback has been installed.
        unsafe {
            if SetTimer(self.hwnd, BACKGROUND_TIMER, 150, None) == 0 {
                anyhow::bail!("Không lên lịch chạy ngầm được");
            }
        }
        Ok(())
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        clear_window_identity(self.hwnd);
        unsafe {
            let _ = KillTimer(self.hwnd, BACKGROUND_TIMER);
            let _ = KillTimer(self.hwnd, HIDDEN_REPAINT_TIMER);
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = self
                .taskbar
                .SetOverlayIcon(self.hwnd, HICON::default(), PCWSTR::null());
            let _ = RemoveWindowSubclass(self.hwnd, Some(subclass), SUBCLASS_ID);
            let _ = DestroyIcon(self.tray_icon);
        }
    }
}

pub struct TrayActions {
    pub show: bool,
    pub sync: bool,
    pub check_update: bool,
    pub exit: bool,
}

pub fn actions() -> TrayActions {
    TrayActions {
        show: SHOW.swap(false, Ordering::Relaxed),
        sync: SYNC.swap(false, Ordering::Relaxed),
        check_update: CHECK_UPDATE.swap(false, Ordering::Relaxed),
        exit: EXIT.swap(false, Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_tray_counts_change_digits_and_preserve_the_mail_logo() {
        let base = crate::branding::rgba(32);
        assert_eq!(pixels(Some(0)), base);
        assert_ne!(pixels(Some(1)), pixels(Some(2)));
        for count in [1, 9, 10, 99, 100, usize::MAX] {
            let badge = pixels(Some(count));
            assert_eq!(&badge[..32 * 16 * 4], &base[..32 * 16 * 4]);
            assert_eq!(badge.len(), base.len());
        }
        assert_eq!(badge_label(1), "1");
        assert_eq!(badge_label(99), "99");
        assert_eq!(badge_label(100), "99+");
    }

    #[test]
    fn portable_window_identity_resolves_current_executable_and_embedded_icons() {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{BSTR, GUID};
        use windows::Win32::UI::Shell::PropertiesSystem::{
            IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY,
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // Hidden native window: this check does not focus a window or touch shortcuts.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("RgMail identity check"),
                WINDOW_STYLE::default(),
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            window_identity(hwnd, true).unwrap();
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).unwrap();
            let value = |pid| {
                let variant = store
                    .GetValue(&PROPERTYKEY {
                        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
                        pid,
                    })
                    .unwrap();
                BSTR::try_from(&variant).unwrap().to_string()
            };
            let exe = std::env::current_exe().unwrap();
            assert_eq!(value(3), format!("{},-101", exe.display()));
            assert_eq!(value(2), format!("\"{}\" --preview", exe.display()));
            assert_eq!(value(5), "Local.RgMail.Preview");
            let wide: Vec<_> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut big = HICON::default();
            let mut small = HICON::default();
            assert!(
                ExtractIconExW(
                    PCWSTR(wide.as_ptr()),
                    -101,
                    Some(&mut big),
                    Some(&mut small),
                    1
                ) > 0
            );
            assert!(!big.is_invalid() && !small.is_invalid());
            DestroyIcon(big).unwrap();
            DestroyIcon(small).unwrap();
            clear_window_identity(hwnd);
            DestroyWindow(hwnd).unwrap();
        }
    }
}
