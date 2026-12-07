use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::FOLDERID_Startup;

pub fn shortcut_path() -> Result<PathBuf> {
    Ok(crate::platform::known_folder(&FOLDERID_Startup)?.join("RgMail.lnk"))
}

pub fn is_enabled() -> Result<bool> {
    let path = shortcut_path()?;
    Ok(path.try_exists()? || path.with_file_name("LightMail.lnk").try_exists()?)
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let path = shortcut_path()?;
    set_enabled_at(&path, enabled)?;
    // The previous product name used this same app-owned Startup shortcut.
    set_enabled_at(&path.with_file_name("LightMail.lnk"), false)
}

fn set_enabled_at(path: &Path, enabled: bool) -> Result<()> {
    if enabled {
        crate::platform::write_shortcut(path, "--background")
            .context("Không bật được khởi động cùng Windows")
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).context("Không tắt được khởi động cùng Windows"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::{Interface, PCWSTR},
        Win32::{
            System::Com::{
                CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
                COINIT_APARTMENTTHREADED, STGM_READ,
            },
            UI::Shell::{IShellLinkW, ShellLink},
        },
    };

    #[test]
    fn startup_shortcut_round_trip_in_temporary_directory() {
        // Exercise real Windows COM without changing the user's Startup folder.
        let path =
            std::env::temp_dir().join(format!("rgmail-startup-test-{}.lnk", std::process::id()));
        set_enabled_at(&path, true).unwrap();
        let result = (|| -> Result<()> {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                let file: IPersistFile = link.cast()?;
                let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                file.Load(PCWSTR(wide.as_ptr()), STGM_READ)?;
                let mut arguments = [0u16; 256];
                link.GetArguments(&mut arguments)?;
                let length = arguments.iter().position(|c| *c == 0).unwrap();
                assert_eq!(
                    String::from_utf16_lossy(&arguments[..length]),
                    "--background"
                );
                let mut target = [0u16; 32768];
                link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
                let length = target.iter().position(|c| *c == 0).unwrap();
                assert_eq!(
                    PathBuf::from(String::from_utf16_lossy(&target[..length])),
                    std::env::current_exe()?
                );
            }
            Ok(())
        })();
        set_enabled_at(&path, false).unwrap();
        set_enabled_at(&path, false).unwrap();
        assert!(!path.exists());
        result.unwrap();
    }
}
