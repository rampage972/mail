//! Save attachment bytes to unique paths, preserving the downloaded-file zone.
use anyhow::{Context, Result};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

fn mark_downloaded(path: &Path) -> Result<()> {
    let mut zone = path.as_os_str().to_os_string();
    zone.push(":Zone.Identifier");
    fs::write(PathBuf::from(zone), b"[ZoneTransfer]\r\nZoneId=3\r\n")
        .context("Không đánh dấu nguồn tải của tệp")
}

pub fn save(path: &Path, data: &[u8]) -> Result<()> {
    fs::write(path, data).context("Không lưu được tệp đính kèm")?;
    mark_downloaded(path)
}

pub fn save_unique(directory: &Path, name: &str, data: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let safe = crate::mail::attachment_filename(name);
    let safe_path = Path::new(&safe);
    let stem = safe_path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = safe_path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    for index in 0..10_000 {
        let filename = if index == 0 {
            safe.clone()
        } else {
            format!("{stem} ({index}){extension}")
        };
        let path = directory.join(filename);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        file.write_all(data)?;
        drop(file);
        mark_downloaded(&path)?;
        return Ok(path);
    }
    anyhow::bail!("Không tìm được tên tệp trống trong thư mục tải xuống")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_downloads_preserve_original_bytes_and_stay_in_destination() {
        let directory = std::env::temp_dir().join(format!(
            "rgmail-attachment-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = save_unique(&directory, "../../report.csv", b"original").unwrap();
        let second = save_unique(&directory, "report.csv", b"new").unwrap();
        assert_eq!(first.parent(), Some(directory.as_path()));
        assert_eq!(second.file_name().unwrap(), "report (1).csv");
        assert_eq!(fs::read(&first).unwrap(), b"original");
        assert_eq!(fs::read(&second).unwrap(), b"new");
        let mut zone = second.as_os_str().to_os_string();
        zone.push(":Zone.Identifier");
        assert!(fs::read_to_string(PathBuf::from(zone))
            .unwrap()
            .contains("ZoneId=3"));
        fs::remove_file(first).unwrap();
        fs::remove_file(second).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
