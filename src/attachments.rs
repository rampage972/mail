//! Save attachment bytes to unique paths, preserving the downloaded-file zone.
use anyhow::{Context, Result};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

/// Leaves room for base64 expansion under common 25 MiB SMTP limits.
pub const OUTGOING_LIMIT: usize = 18 * 1024 * 1024;

pub fn add_outgoing(draft: &mut crate::mail::Draft, paths: &[PathBuf]) -> Result<()> {
    use std::io::Read;
    let mut remaining = OUTGOING_LIMIT.saturating_sub(
        draft
            .attachments
            .iter()
            .map(|a| a.data.len())
            .sum::<usize>(),
    );
    let mut added = Vec::new();
    for path in paths {
        let file = fs::File::open(path)
            .with_context(|| format!("Không đọc được tệp {}", path.display()))?;
        anyhow::ensure!(file.metadata()?.is_file(), "Hãy chọn tệp thông thường.");
        let mut data = Vec::new();
        file.take(remaining as u64 + 1).read_to_end(&mut data)?;
        anyhow::ensure!(
            data.len() <= remaining,
            "Tổng tệp đính kèm vượt quá 18 MiB. Hãy chọn ít tệp hơn."
        );
        remaining -= data.len();
        added.push(crate::mail::Attachment {
            name: path
                .file_name()
                .context("Tệp không có tên")?
                .to_string_lossy()
                .into_owned(),
            data,
        });
    }
    // Commit the whole selection only after every file was read successfully.
    draft.attachments.extend(added);
    Ok(())
}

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
    fn outgoing_selection_is_atomic_bounded_and_keeps_selected_bytes() {
        let directory =
            std::env::temp_dir().join(format!("rgmail-outgoing-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let small = directory.join("report.txt");
        let large = directory.join("large.bin");
        fs::write(&small, b"selected bytes").unwrap();
        fs::File::create(&large)
            .unwrap()
            .set_len(OUTGOING_LIMIT as u64 + 1)
            .unwrap();
        let mut draft = crate::mail::Draft::default();
        assert!(add_outgoing(&mut draft, &[small.clone(), large.clone()]).is_err());
        assert!(draft.attachments.is_empty());
        assert!(add_outgoing(&mut draft, &[small.clone(), directory.join("missing")]).is_err());
        assert!(draft.attachments.is_empty());
        add_outgoing(&mut draft, std::slice::from_ref(&small)).unwrap();
        fs::write(&small, b"changed").unwrap();
        assert_eq!(draft.attachments[0].data, b"selected bytes");
        assert_eq!(draft.attachments[0].name, "report.txt");
        add_outgoing(&mut draft, &[]).unwrap();
        assert_eq!(draft.attachments.len(), 1);
        fs::remove_file(small).unwrap();
        fs::remove_file(large).unwrap();
        fs::remove_dir(directory).unwrap();
    }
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
