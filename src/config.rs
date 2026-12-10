use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub email: String,
    pub username: String,
    pub display_name: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_starttls: bool,
    pub poll_seconds: u64,
    pub notifications: bool,
    pub close_to_background: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            email: String::new(),
            username: String::new(),
            display_name: String::new(),
            imap_host: String::new(),
            imap_port: 993,
            smtp_host: String::new(),
            smtp_port: 587,
            smtp_starttls: true,
            poll_seconds: 30,
            notifications: true,
            close_to_background: true,
        }
    }
}

impl Settings {
    pub fn apply_vnpt_preset(&mut self) -> bool {
        let domain = self
            .email
            .rsplit_once('@')
            .map(|(_, domain)| domain.trim().to_ascii_lowercase());
        if !matches!(domain.as_deref(), Some("vnpt" | "vnpt.vn")) {
            return false;
        }
        let mut changed = false;
        if self.imap_host.trim().is_empty() {
            self.imap_host = "email.vnpt.vn".into();
            self.imap_port = 993;
            changed = true;
        }
        if self.smtp_host.trim().is_empty() {
            self.smtp_host = "email.vnpt.vn".into();
            self.smtp_port = 587;
            self.smtp_starttls = true;
            changed = true;
        } else if self.smtp_host.eq_ignore_ascii_case("smtp.vnpt.vn") {
            self.smtp_host = "email.vnpt.vn".into();
            changed = true;
        }
        changed
    }
    pub fn login(&self) -> &str {
        if self.username.trim().is_empty() {
            self.email.trim()
        } else {
            self.username.trim()
        }
    }
    pub fn validate(&self) -> Result<()> {
        self.email
            .parse::<lettre::message::Mailbox>()
            .context("Địa chỉ email không hợp lệ")?;
        if self.imap_host.trim().is_empty() {
            bail!("Nhập máy chủ IMAP.");
        }
        for host in [&self.imap_host, &self.smtp_host] {
            if host.contains(['/', ':', ' ', '\r', '\n']) {
                bail!("Máy chủ chỉ gồm tên miền hoặc IP, không kèm giao thức/cổng.");
            }
        }
        if self.imap_port == 0 || self.smtp_port == 0 {
            bail!("Cổng phải lớn hơn 0.");
        }
        if !(15..=900).contains(&self.poll_seconds) {
            bail!("Chu kỳ kiểm tra phải từ 15 đến 900 giây.");
        }
        Ok(())
    }
    fn credential_for(&self, service: &str) -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(
            service,
            &format!("{}@{}:{}", self.login(), self.imap_host, self.imap_port),
        )?)
    }
    pub fn password(&self) -> Result<zeroize::Zeroizing<String>> {
        let password = self
            .credential_for("RgMail")?
            .get_password()
            .or_else(|error| {
                if matches!(error, keyring::Error::NoEntry) {
                    self.credential_for("LightMail")
                        .map_err(|_| error)?
                        .get_password()
                } else {
                    Err(error)
                }
            });
        Ok(zeroize::Zeroizing::new(password.context("Không đọc được mật khẩu từ Windows Credential Manager. Mở Cài đặt và lưu lại mật khẩu.")?))
    }
    pub fn save(&self, password: &str) -> Result<()> {
        self.validate()?;
        if !password.is_empty() {
            self.credential_for("RgMail")?
                .set_password(password)
                .context("Không lưu được mật khẩu vào Windows Credential Manager")?;
        }
        // Ensure the new account has a usable credential before switching configuration.
        let _ = self.password()?;
        self.persist()
    }
    pub fn persist(&self) -> Result<()> {
        self.validate()?;
        let path = config_path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
    pub fn load() -> Result<Option<Self>> {
        let preferred = config_path()?;
        let path = if preferred.exists() {
            preferred
        } else {
            legacy_config_path()?
        };
        if !path.exists() {
            return Ok(None);
        }
        let mut settings: Self =
            serde_json::from_slice(&fs::read(path)?).context("Tệp cấu hình bị lỗi")?;
        settings.apply_vnpt_preset();
        Ok(Some(settings))
    }
}

pub fn config_path() -> Result<PathBuf> {
    path_for("RgMail")
}

fn legacy_config_path() -> Result<PathBuf> {
    path_for("LightMail")
}

fn path_for(application: &str) -> Result<PathBuf> {
    Ok(
        directories::ProjectDirs::from("local", application, application)
            .context("Không tìm thấy thư mục dữ liệu người dùng")?
            .config_dir()
            .join("settings.json"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_urls_and_invalid_intervals() {
        let mut s = Settings {
            email: "me@example.com".into(),
            imap_host: "https://mail.example.com".into(),
            ..Settings::default()
        };
        assert!(s.validate().is_err());
        s.imap_host = "mail.example.com".into();
        assert!(s.validate().is_ok());
        s.poll_seconds = 0;
        assert!(s.validate().is_err());
    }
    #[test]
    fn legacy_vnpt_smtp_host_is_corrected_without_changing_transport() {
        let mut settings = Settings {
            email: "test@vnpt.vn".into(),
            imap_host: "email.vnpt.vn".into(),
            smtp_host: "smtp.vnpt.vn".into(),
            smtp_port: 465,
            smtp_starttls: false,
            ..Settings::default()
        };
        assert!(settings.apply_vnpt_preset());
        assert_eq!(settings.smtp_host, "email.vnpt.vn");
        assert_eq!(settings.smtp_port, 465);
        assert!(!settings.smtp_starttls);
        assert!(!settings.apply_vnpt_preset());
    }
    #[test]
    fn password_is_never_serialized() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!json.contains("password"));
    }
    #[test]
    fn vnpt_preset_handles_partial_domain_and_does_not_replace_manual_servers() {
        let mut s = Settings {
            email: "test@vnpt".into(),
            ..Settings::default()
        };
        assert!(s.apply_vnpt_preset());
        assert_eq!(s.imap_host, "email.vnpt.vn");
        assert_eq!(s.imap_port, 993);
        assert_eq!(s.smtp_host, "email.vnpt.vn");
        assert_eq!(s.smtp_port, 587);
        assert!(s.smtp_starttls);
        s.imap_host = "custom.example.com".into();
        s.smtp_port = 465;
        s.smtp_starttls = false;
        s.email = "test@VNPT.VN".into();
        assert!(!s.apply_vnpt_preset());
        assert_eq!(s.imap_host, "custom.example.com");
        assert_eq!(s.smtp_port, 465);
        assert!(!s.smtp_starttls);
        s = Settings {
            email: "test@vnpt.vn.evil.example".into(),
            ..Settings::default()
        };
        assert!(!s.apply_vnpt_preset());
    }
}
