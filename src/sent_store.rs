//! Private, account-scoped retry journal for Sent copies. This never retries SMTP.
use crate::config::Settings;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub struct SentCopy {
    pub path: PathBuf,
    pub raw: Vec<u8>,
}

pub fn directory(settings: &Settings) -> Result<PathBuf> {
    let key = serde_json::to_vec(&(settings.login(), &settings.imap_host, settings.imap_port))?;
    Ok(directories::ProjectDirs::from("local", "RgMail", "RgMail")
        .context("Không tìm được thư mục dữ liệu riêng")?
        .data_local_dir()
        .join("sent-pending")
        .join(format!("{:x}", Sha256::digest(&key))))
}

pub fn stage_and_send(
    directory: &Path,
    message: &lettre::Message,
    send: impl FnOnce(&lettre::Message) -> Result<()>,
) -> Result<SentCopy> {
    fs::create_dir_all(directory)?;
    let raw = message.formatted();
    let path = directory.join(format!("{:x}.prepared.eml", Sha256::digest(&raw)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .context("Không tạo được bản sao thư gửi trên máy")?;
    file.write_all(&raw)?;
    file.sync_all()?;
    drop(file);
    if let Err(error) = send(message) {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    let mut copy = SentCopy { path, raw };
    // If renaming fails, keep the staged copy and retry only its archival in memory.
    let _ = copy.confirm_delivery();
    Ok(copy)
}

impl SentCopy {
    pub fn confirm_delivery(&mut self) -> Result<()> {
        if self.path.to_string_lossy().ends_with(".prepared.eml") {
            let name = self
                .path
                .file_name()
                .context("Thiếu tên bản sao thư")?
                .to_string_lossy()
                .replace(".prepared.eml", ".pending.eml");
            let pending = self.path.with_file_name(name);
            fs::rename(&self.path, &pending)?;
            self.path = pending;
        }
        Ok(())
    }

    pub fn finish(&self) -> Result<()> {
        fs::remove_file(&self.path).context("Chưa xoá được bản sao đã đồng bộ trên máy")
    }
}

pub fn load(directory: &Path) -> Result<Vec<SentCopy>> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut copies = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !entry
                .file_name()
                .to_string_lossy()
                .ends_with(".pending.eml")
        {
            continue;
        }
        let raw = fs::read(entry.path())?;
        copies.push(SentCopy {
            path: entry.path(),
            raw,
        });
    }
    Ok(copies)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirmed_sends_are_recovered_for_archive_retry() {
        let directory = std::env::temp_dir().join(format!(
            "rgmail-sent-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = Settings {
            email: "sender@example.com".into(),
            ..Default::default()
        };
        let draft = crate::mail::Draft {
            to: "recipient@example.com".into(),
            subject: "Synthetic Sent copy".into(),
            text: "Not a real email".into(),
            ..Default::default()
        };
        let message = crate::mail::outgoing_message(&settings, &draft).unwrap();
        let mut submissions = 0;
        let copy = stage_and_send(&directory, &message, |sent| {
            submissions += 1;
            assert_eq!(sent.formatted(), message.formatted());
            Ok(())
        })
        .unwrap();
        assert_eq!(submissions, 1);
        let recovered = load(&directory).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].raw, copy.raw);
        recovered[0].finish().unwrap();
        assert!(load(&directory).unwrap().is_empty());
        let other = crate::mail::outgoing_message(&settings, &draft).unwrap();
        assert!(
            stage_and_send(&directory, &other, |_| anyhow::bail!("fake SMTP rejection")).is_err()
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        fs::remove_dir(directory).unwrap();
    }
}
